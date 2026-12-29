//! The one way files are changed: all of a harness's changes are worked out and checked first, then
//! made together, and undone if one of them fails. A write goes through symbolic links, keeps the
//! file's mode and backs up a file that holds something of the user's.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// What becomes of one file.
pub enum Edit {
    Write {
        text: String,
        /// Keep a copy of what is there now, unless there already is one.
        backup: bool,
    },
    Remove,
}

pub struct Action {
    pub path: PathBuf,
    /// Shared with the user, rather than Reflector's alone.
    pub shared: bool,
    pub edit: Edit,
}

impl Action {
    pub fn verb(&self) -> &'static str {
        match self.edit {
            Edit::Remove => "remove",
            Edit::Write { .. } if self.path.exists() => "change",
            Edit::Write { .. } => "create",
        }
    }
}

fn explain(path: &Path, what: &str) -> io::Error {
    io::Error::other(format!("{} {what}. It was left unchanged.", path.display()))
}

/// The text of a file, or `None` if there is none.
pub fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
    }
}

/// The file a path leads to, following symbolic links, also to a file that does not exist yet.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..40 {
        match fs::symlink_metadata(&path) {
            Ok(found) if found.file_type().is_symlink() => {
                let to = fs::read_link(&path)?;
                path = path.parent().map_or_else(|| to.clone(), |dir| dir.join(&to));
            }
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
        }
    }
    Err(explain(&path, "is a loop of symbolic links"))
}

/// Fails now if the change could not be made later.
pub fn check(action: &Action) -> io::Result<()> {
    let path = match action.edit {
        Edit::Write { .. } => resolve(&action.path)?,
        Edit::Remove => action.path.clone(),
    };
    if let (Edit::Write { .. }, Ok(found)) = (&action.edit, fs::metadata(&path)) {
        if found.is_dir() {
            return Err(explain(&action.path, "is a directory"));
        }
        // The mode as well as the attempt: root may open what is meant to stay as it is.
        if found.permissions().readonly() || OpenOptions::new().append(true).open(&path).is_err() {
            return Err(explain(&action.path, "is read-only"));
        }
    }
    let parent = path.ancestors().skip(1).find(|dir| dir.exists());
    match parent.map(fs::metadata).transpose()? {
        Some(found) if !found.is_dir() => Err(explain(&action.path, "is under a file, not a directory")),
        // Windows marks ordinary folders read-only, and still writes to them.
        Some(found) if cfg!(unix) && found.permissions().readonly() => {
            Err(explain(&action.path, "is in a read-only directory"))
        }
        _ => Ok(()),
    }
}

/// Replaces a file in one step. With `mode`, nobody else can read it before it has that mode.
fn put(path: &Path, bytes: &[u8], mode: Option<Permissions>) -> io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".reflector-tmp");
    let temp = PathBuf::from(temp);
    // Left by a run that was stopped. `create_new` then refuses to write through a link.
    let _ = fs::remove_file(&temp);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if mode.is_some() {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&temp).and_then(|mut file| {
        file.write_all(bytes)?;
        match mode {
            Some(mode) => file.set_permissions(mode),
            None => Ok(()),
        }
    });
    written.and_then(|()| fs::rename(&temp, path)).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

/// What was at a path, to put it back.
enum Before {
    Nothing,
    File(Vec<u8>, Permissions),
    Link(PathBuf),
}

fn snapshot(path: &Path) -> io::Result<Before> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.file_type().is_symlink() => Ok(Before::Link(fs::read_link(path)?)),
        Ok(found) => Ok(Before::File(fs::read(path)?, found.permissions())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Before::Nothing),
        Err(e) => Err(e),
    }
}

fn restore(path: &Path, before: Before) {
    let _ = match before {
        Before::Nothing => fs::remove_file(path),
        Before::File(bytes, mode) => put(path, &bytes, Some(mode)),
        #[cfg(unix)]
        Before::Link(to) => std::os::unix::fs::symlink(to, path),
        #[cfg(windows)]
        Before::Link(to) => std::os::windows::fs::symlink_file(to, path),
    };
}

fn make_parents(path: &Path, made: &mut Vec<PathBuf>) -> io::Result<()> {
    let Some(dir) = path.parent() else {
        return Ok(());
    };
    let missing: Vec<&Path> = dir.ancestors().take_while(|d| !d.exists()).collect();
    fs::create_dir_all(dir)?;
    made.extend(missing.into_iter().rev().map(Path::to_path_buf));
    Ok(())
}

fn perform(action: &Action, undo: &mut Vec<(PathBuf, Before)>, made: &mut Vec<PathBuf>) -> io::Result<()> {
    match &action.edit {
        Edit::Remove => {
            let before = snapshot(&action.path)?;
            fs::remove_file(&action.path)?;
            undo.push((action.path.clone(), before));
        }
        Edit::Write { text, backup } => {
            let path = resolve(&action.path)?;
            make_parents(&path, made)?;
            let before = snapshot(&path)?;
            let mode = match &before {
                Before::File(bytes, mode) => {
                    let mut copy = action.path.as_os_str().to_owned();
                    copy.push(".reflector-backup");
                    let copy = PathBuf::from(copy);
                    if *backup && fs::symlink_metadata(&copy).is_err() {
                        put(&copy, bytes, Some(mode.clone()))?;
                        undo.push((copy, Before::Nothing));
                    }
                    Some(mode.clone())
                }
                _ => None,
            };
            put(&path, text.as_bytes(), mode)?;
            undo.push((path, before));
        }
    }
    Ok(())
}

/// Makes every change or none. Returns the directories that had to be created.
pub fn execute(actions: &[Action]) -> io::Result<Vec<PathBuf>> {
    let mut undo = Vec::new();
    let mut made = Vec::new();
    for action in actions {
        if let Err(e) = perform(action, &mut undo, &mut made) {
            for (path, before) in undo.into_iter().rev() {
                restore(&path, before);
            }
            for dir in made.iter().rev() {
                let _ = fs::remove_dir(dir);
            }
            return Err(io::Error::new(e.kind(), format!("{}: {e}", action.path.display())));
        }
    }
    Ok(made)
}

/// What `install` created, so that `uninstall` removes that and nothing the user had.
#[derive(Default)]
pub struct Record {
    pub files: BTreeSet<String>,
    pub dirs: BTreeSet<String>,
}

impl Record {
    pub fn load(path: &Path) -> Record {
        let stored: Value = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let set = |key: &str| {
            stored[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        };
        Record {
            files: set("files"),
            dirs: set("dirs"),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if self.files.is_empty() && self.dirs.is_empty() {
            return match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        make_parents(path, &mut Vec::new())?;
        let text = json!({ "files": self.files, "dirs": self.dirs }).to_string();
        put(path, text.as_bytes(), None)
    }

    pub fn has_file(&self, path: &Path) -> bool {
        path.to_str().is_some_and(|p| self.files.contains(p))
    }

    /// Removes the directories above `path` that Reflector made and that are now empty.
    pub fn prune(&mut self, path: &Path) {
        for dir in path.ancestors().skip(1) {
            let Some(name) = dir.to_str().filter(|d| self.dirs.contains(*d)) else {
                break;
            };
            if dir.exists() && fs::remove_dir(dir).is_err() {
                break;
            }
            self.dirs.remove(name);
        }
    }
}
