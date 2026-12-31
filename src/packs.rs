//! Starter rule packs and detection of the stacks in a repository.

use std::io;

use crate::engine::{active_rules, add_rule, RuleSource};
use crate::memory::{project_root, remember_rule, Remember, Remembered};
use crate::state::{Config, State, Store};

pub struct RulePack {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub summary: &'static str,
    pub rules: &'static [&'static str],
}

pub const RULE_PACKS: &[RulePack] = &[
    RulePack {
        id: "core-editing",
        name: "Core Agent Editing & Shell",
        category: "Universal",
        summary: "Prevents stale file edits, guessed paths, and blind command retries in any repository.",
        rules: &[
            "When editing an existing file with the Edit tool, always Read the current file contents first and copy old_string verbatim because stale edits fail with String to replace not found.",
            "When referencing an unfamiliar file path or symbol, always locate it with Glob or Grep first because guessed paths fail with ENOENT.",
            "When a Bash command fails with a non-zero exit code, always inspect the full error output before retrying because identical blind retries waste turns without fixing the root cause.",
        ],
    },
    RulePack {
        id: "node-ts",
        name: "Node.js & TypeScript",
        category: "JavaScript / TS",
        summary: "Protects package manager consistency, typechecks, and local dev-server port handling.",
        rules: &[
            "When finishing edits to TypeScript or JavaScript source files, always run the project lint or typecheck script because syntax and type errors break CI builds.",
            "When starting a local Node.js server fails with EADDRINUSE, always inspect the process holding the port before restarting because duplicate listeners fail to bind.",
            "When installing Node packages in a repository with a lockfile, always use the repository package manager instead of mixing npm, pnpm, yarn, or bun because mixed lockfiles cause dependency conflicts.",
        ],
    },
    RulePack {
        id: "python",
        name: "Python & Pytest",
        category: "Python",
        summary: "Prevents wrong working-directory imports, global pip mutations, and noisy test reruns.",
        rules: &[
            "When running `pytest` in a Python repository, always execute it from the project or package root inside the configured virtual environment because running outside the root causes ModuleNotFoundError.",
            "When adding or updating Python dependencies, always use the project virtual environment or lockfile tool instead of global pip because global installs break reproducibility.",
            "When refactoring Python module imports, always run `pytest -q` on the affected test module because circular or missing imports fail at runtime.",
        ],
    },
    RulePack {
        id: "git-safety",
        name: "Git & Branch Safety",
        category: "Version Control",
        summary: "Prevents non-fast-forward rejections, accidental secret staging, and unsafe history rewrites.",
        rules: &[
            "When pushing commits with `git push` to a shared branch, always pull with rebase first because stale local heads are rejected as non-fast-forward.",
            "When staging changes with `git add`, always inspect `git status` and `git diff` first because blind staging can commit temporary files or local environment configs.",
            "When working on shared git branches, always create a fresh feature branch or revert commit instead of rewriting published git history because amending shared commits breaks teammate checkouts.",
        ],
    },
    RulePack {
        id: "docker-db",
        name: "Docker & Databases",
        category: "Infrastructure",
        summary: "Guards against unstarted Docker daemons, blind container retries, and destructive schema resets.",
        rules: &[
            "When running `docker compose` or `docker build` fails to reach the daemon, always verify the Docker daemon is running before retrying because repeated CLI calls fail identically.",
            "When a containerized service fails health checks, always inspect `docker logs` before rebuilding the image because runtime configuration errors are visible in logs.",
            "When modifying database schemas or migrations, never drop tables or wipe volumes without explicit user confirmation because destructive resets cause irreversible data loss.",
        ],
    },
    RulePack {
        id: "go-rust",
        name: "Go & Rust Systems",
        category: "Compiled",
        summary: "Keeps Go and Rust builds, formatting, and test loops tight after struct or interface changes.",
        rules: &[
            "When modifying Go structs, interfaces, or package exports, always run `go test ./...` before finishing because compile and contract mismatches surface immediately in tests.",
            "When modifying Rust traits, lifetimes, or module boundaries, always run `cargo check` before running full test suites because borrow-checker errors fail faster under check.",
        ],
    },
];

/// Marker files that indicate a stack, per pack.
const STACKS: &[(&str, &str, &[&str])] = &[
    (
        "node-ts",
        "Node.js / TypeScript",
        &[
            "package.json",
            "tsconfig.json",
            "pnpm-lock.yaml",
            "yarn.lock",
            "bun.lock",
            "bun.lockb",
        ],
    ),
    (
        "python",
        "Python",
        &[
            "pyproject.toml",
            "requirements.txt",
            "setup.py",
            "pytest.ini",
            "Pipfile",
            "uv.lock",
        ],
    ),
    ("git-safety", "Git Repository", &[".git", ".github"]),
    (
        "docker-db",
        "Docker / Containers",
        &[
            "Dockerfile",
            "docker-compose.yml",
            "docker-compose.yaml",
            "compose.yml",
            "compose.yaml",
        ],
    ),
    ("go-rust", "Go / Rust", &["go.mod", "Cargo.toml"]),
];

pub struct Signal {
    pub pack_id: &'static str,
    pub label: &'static str,
    pub evidence: Vec<&'static str>,
}

pub struct RepoStack {
    pub root: String,
    /// The universal pack first, then one per detected stack.
    pub signals: Vec<Signal>,
}

impl RepoStack {
    pub fn recommended(&self) -> Vec<&'static str> {
        self.signals.iter().map(|s| s.pack_id).collect()
    }
}

pub fn detect_repo_stack(cwd: &str) -> RepoStack {
    let root = project_root(cwd);
    let mut signals = vec![Signal {
        pack_id: "core-editing",
        label: "Core Editing",
        evidence: vec!["Universal"],
    }];
    for (pack_id, label, markers) in STACKS {
        let evidence: Vec<&str> = markers.iter().copied().filter(|m| root.join(m).exists()).collect();
        if !evidence.is_empty() {
            signals.push(Signal {
                pack_id,
                label,
                evidence,
            });
        }
    }
    RepoStack {
        root: root.to_string_lossy().into_owned(),
        signals,
    }
}

pub fn find_pack(id: &str) -> Option<&'static RulePack> {
    let id = id.trim().to_lowercase();
    RULE_PACKS.iter().find(|p| p.id == id)
}

/// The packs named by `id`, where `detected` means every pack matching the repository.
pub fn select_packs(id: &str, cwd: &str) -> Result<Vec<&'static RulePack>, String> {
    let selected: Vec<&RulePack> = if id.trim().eq_ignore_ascii_case("detected") {
        detect_repo_stack(cwd)
            .recommended()
            .into_iter()
            .filter_map(find_pack)
            .collect()
    } else {
        find_pack(id).into_iter().collect()
    };
    if selected.is_empty() {
        let known: Vec<&str> = RULE_PACKS.iter().map(|p| p.id).collect();
        return Err(format!(
            "Unknown rule pack \"{id}\". Available packs: {}, detected.",
            known.join(", ")
        ));
    }
    Ok(selected)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub added: usize,
    /// Already present.
    pub skipped: usize,
    /// Left out: the session already holds `max_rules`.
    pub full: usize,
}

pub fn install_into_session(state: &mut State, packs: &[&RulePack], cfg: &Config) -> Installed {
    let mut result = Installed::default();
    for text in packs.iter().flat_map(|p| p.rules) {
        if active_rules(state).count() as i64 >= cfg.max_rules {
            result.full += 1;
            continue;
        }
        match add_rule(state, text, None, RuleSource::User, cfg) {
            Ok(_) => result.added += 1,
            Err(_) => result.skipped += 1,
        }
    }
    result
}

pub fn install_into_memory(store: &Store, cwd: &str, packs: &[&RulePack]) -> io::Result<Installed> {
    let cfg = store.load_config();
    let mut result = Installed::default();
    for pack in packs {
        let reason = format!("pack:{}", pack.id);
        for text in pack.rules {
            let rule = Remember {
                text,
                memory_id: None,
                session_id: "",
                reason: &reason,
                spoken: true,
            };
            match remember_rule(store, cwd, &rule, &cfg)? {
                Remembered::Created(_) => result.added += 1,
                _ => result.skipped += 1,
            }
        }
    }
    Ok(result)
}
