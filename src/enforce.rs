//! Whether a tool call breaks a rule, as far as that can be read off the call itself: the program it
//! runs, what it pushes or commits, the file it changes and the code it adds.
//!
//! A reminder is easy for a model to pass over, so Reflector stops such a call. A wrong stop costs
//! more than a missed one, so this errs towards silence: a rule with an exception or a condition, or
//! one that names nothing a call can be checked against, is left to the reminder.
//!
//! A rule is read clause by clause. A "never" reaches to the end of its clause, and on into a bare
//! list ("never npm, yarn or bun"), but not into "…, we use pnpm".

mod call;

pub use call::Call;

use crate::rules::{parse_rule, words_of};

/// Something a rule forbids.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ban {
    /// Running a program: `npm` where pnpm is the rule.
    Program(String),
    /// A program with these words or flags: `terraform apply`, `rm -rf /`.
    Command(String, Vec<String>),
    /// A flag on any command: `--no-verify`.
    Flag(String),
    /// Deploying, publishing or running the end-to-end tests.
    Act(&'static str),
    /// Force-pushing, anywhere or to one branch.
    ForcePush(Option<String>),
    PushTo(String),
    CommitTo(String),
    Amend,
    Rebase,
    HardReset,
    /// `git add .` and `git add -A`.
    AddAll,
    DeleteBranch(Option<String>),
    /// Adding a file to git.
    CommitFile(String),
    CommitSecrets,
    /// Changing a file or a folder; removing it too, unless only editing is ruled out.
    Path(String, bool),
    /// A construct added to code, for files with these endings (all, if none), under a folder if the
    /// rule names one.
    Code(&'static str, Vec<&'static str>, Option<String>),
    /// A name the user put in backticks, added to code.
    Literal(String),
    /// A library imported or installed.
    Library(String),
    /// Indenting with tabs, in files with these endings.
    Tabs(Vec<&'static str>),
    Spaces(Vec<&'static str>),
    Dependency,
    /// Installing for the whole machine.
    Global,
    Snapshots,
    /// Switching a test off.
    Skip,
    /// A statement sent to a database; on the production one only, or only without a `where`, if the
    /// rule says so.
    Sql {
        statement: &'static str,
        production: bool,
        bare: bool,
    },
}

/// Programs of which one excludes the others: choosing one forbids the rest.
const EXCLUSIVE: &[&[&str]] = &[
    &["pnpm", "npm", "yarn", "bun"],
    &["uv", "pip", "poetry"],
    &["vitest", "jest", "mocha"],
    &["podman", "docker"],
    &["pytest", "unittest"],
];

const PROGRAMS: &[&str] = &[
    "git",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "npx",
    "pip",
    "pip3",
    "uv",
    "poetry",
    "conda",
    "jest",
    "vitest",
    "mocha",
    "pytest",
    "unittest",
    "docker",
    "podman",
    "make",
    "sudo",
    "terraform",
    "tofu",
    "kubectl",
    "helm",
    "curl",
    "wget",
    "brew",
    "apt",
    "apt-get",
    "rm",
    "prisma",
    "alembic",
    "cargo",
    "go",
    "mvn",
    "gradle",
    "gh",
    "aws",
    "gcloud",
    "az",
    "psql",
    "mysql",
    "redis-cli",
    "vercel",
    "netlify",
    "fly",
    "heroku",
    "ansible",
    "ssh",
    "scp",
    "rsync",
    "chmod",
    "chown",
    "kill",
    "pkill",
    "dd",
    "mkfs",
    "flyway",
    "liquibase",
    "rails",
    "rake",
    "dropdb",
];

/// Words after a program's name that are not part of a command.
const NOT_ARGUMENTS: &[&str] = &[
    "a", "an", "the", "or", "and", "nor", "for", "in", "on", "to", "from", "with", "without", "here", "at", "of",
    "directly", "manually", "yourself", "myself", "anymore", "ever", "again", "command", "commands", "please",
    "unless", "except", "but", "not", "instead", "rather", "than", "is", "are", "be", "this", "that", "these", "those",
    "my", "our", "your", "me", "us", "it", "them", "any", "all", "as", "because", "since", "so", "if", "when",
    "before", "after", "until", "only", "too", "either", "neither", "just", "also", "at-all", "period", "locally",
    "now",
];

/// Words that make "program word" a command a rule can name.
const SUBCOMMANDS: &[&str] = &[
    "apply",
    "destroy",
    "delete",
    "publish",
    "deploy",
    "push",
    "reset",
    "up",
    "down",
    "prune",
    "migrate",
    "upgrade",
    "install",
    "uninstall",
    "remove",
    "add",
    "update",
    "run",
    "exec",
    "drop",
    "rollback",
    "test",
    "build",
    "start",
    "restart",
    "stop",
    "login",
    "rm",
    "create",
    "release",
    "seed",
    "pr",
    "merge",
    "close",
    "mod",
    "tidy",
    "system",
    "volume",
    "stash",
    "clear",
    "db",
    "config",
    "set",
    "unset",
    "commit",
    "rebase",
    "branch",
    "force",
    "format",
    "generate",
    "init",
    "eval",
    "link",
    "serve",
    "dev",
    "ci",
    "clean",
    "global",
    "secret",
    "secrets",
    "repo",
    "scale",
    "drain",
    "cordon",
    "patch",
    "edit",
    "replace",
    "sync",
    "lock",
    "export",
    "import",
    "login",
    "logout",
];

/// Words that show a program or a library is meant to be run or used, and not merely talked of.
const USES: &[&str] = &[
    "",
    "use",
    "uses",
    "using",
    "run",
    "runs",
    "running",
    "ran",
    "call",
    "calling",
    "with",
    "via",
    "no",
    "never",
    "not",
    "don't",
    "dont",
    "avoid",
    "than",
    "of",
    "or",
    "and",
    "nor",
    "nunca",
    "usa",
    "usar",
    "uses",
    "nada",
    "de",
    "jamais",
    "pas",
    "nie",
    "niemals",
    "kein",
    "keine",
    "não",
    "nao",
    "import",
    "importing",
    "add",
    "adding",
    "install",
    "installing",
    "stop",
    "to",
    "ever",
    "directly",
    "plain",
    "bare",
    "raw",
    "any",
    "use:",
    "invoke",
    "execute",
    "start",
];

/// Libraries often banned by name.
const LIBRARIES: &[&str] = &[
    "moment",
    "lodash",
    "underscore",
    "jquery",
    "axios",
    "requests",
    "redux",
    "styled-components",
    "bootstrap",
    "moment-timezone",
    "momentjs",
    "request",
    "bluebird",
    "uuid",
    "classnames",
    "express",
    "mongoose",
    "sequelize",
    "typeorm",
    "urllib",
    "urllib3",
    "pandas",
    "numpy",
    "unittest",
];

const NEGATIONS: &[&str] = &[
    "leave",
    "never",
    "not",
    "no",
    "don't",
    "dont",
    "stop",
    "avoid",
    "banned",
    "forbidden",
    "prohibited",
    "disallowed",
    "mustn't",
    "can't",
    "cannot",
    "shouldn't",
    "won't",
    "nunca",
    "jamás",
    "jamas",
    "jamais",
    "nie",
    "niemals",
    "nicht",
    "kein",
    "keine",
    "nooit",
    "geen",
    "mai",
    "não",
    "nao",
    "нельзя",
    "не",
    "никогда",
    "quit",
    "nada",
    "hands",
    "off-limits",
    "untouched",
    "read-only",
    "prohibido",
    "proibido",
    "interdit",
    "verboten",
    "vietato",
];

/// Negations written without spaces: the sentence they are in forbids.
const UNSPACED: &[&str] = &[
    "不要",
    "禁止",
    "别",
    "不能",
    "不可以",
    "请勿",
    "勿",
    "しないで",
    "するな",
    "使わないで",
    "いじらないで",
    "触らないで",
    "하지 마",
    "하지마",
    "말고",
    "마세요",
    "금지",
];

/// A clause with one of these asks for something, whatever the clause before it forbade.
const STARTS_OVER: &[&str] = &[
    "we",
    "we're",
    "it",
    "it's",
    "this",
    "that",
    "they",
    "they're",
    "i",
    "you",
    "use",
    "uses",
    "edit",
    "patch",
    "run",
    "open",
    "write",
    "create",
    "prefer",
    "always",
    "instead",
    "please",
    "go",
    "call",
    "rely",
    "stick",
    "just",
    "then",
    "so",
    "which",
    "usa",
    "usar",
    "use:",
    "make",
    "keep",
    "put",
    "rebase",
    "squash",
    "merge",
    "the",
    "our",
    "everything",
];

/// Words that make a prohibition depend on something a call does not show.
const CONDITIONS: &[&str] = &[
    "unless",
    "except",
    "without",
    "before",
    "until",
    "if",
    "only",
    "outside",
    "salvo",
    "excepto",
    "außer",
    "sauf",
    "tranne",
    "exceto",
    "bevor",
    "antes",
    "avant",
    "prima",
    "published",
    "pushed",
    "merged",
    "unmerged",
    "aren't",
    "isn't",
];

/// A word of a rule, and whether the rule forbids what it names there.
struct Word {
    text: String,
    banned: bool,
}

/// Phrases that look like a "never" and ask for the thing instead.
fn positive(text: &str) -> String {
    let text = re!(r"(?:don't|do not|dont|never) (?:you )?(?:ever )?(?:forget to|stop|hesitate to|fail to)(?-u:\b)")
        .replace_all(text, "always");
    let text = re!(r"no need to (?:avoid|stop)(?-u:\b)").replace_all(&text, "always");
    let text = re!(r"(?:never|don't|do not|dont) use anything (?:but|other than|except)(?-u:\b)")
        .replace_all(&text, "always use");
    let text = re!(r"(?-u:\b)(?:nothing|anything) (?:but|other than)(?-u:\b)").replace_all(&text, "only");
    re!(r"(?-u:\b)not only(?-u:\b)").replace_all(&text, "also")
}

/// A word without the punctuation and marks around it.
fn bare(raw: &str) -> &str {
    let word = raw
        .trim_matches(['"', '\'', '(', ')', ':', '`'])
        .trim_start_matches("**")
        .trim_end_matches("**")
        .trim_end_matches([',', '!', '?', ':', '`', ')']);
    word.strip_suffix('.').unwrap_or(word)
}

/// The clauses of a sentence, each a list of words with their negation, and whether it is
/// conditional.
fn clauses(sentence: &str, all_banned: bool) -> Vec<(Vec<Word>, bool)> {
    let mut out: Vec<(Vec<Word>, bool)> = Vec::new();
    let mut carried = false;
    let mut opening_condition = false;
    for clause in re!(r",\s+|\s+-\s+|\s*—\s*|\s+but\s+|:\s+|，|、").split(sentence) {
        let raws: Vec<&str> = clause.split_whitespace().collect();
        if raws.is_empty() {
            continue;
        }
        // "never npm, yarn or bun": a bare list carries the "never" on.
        let list = (raws.len() <= 4 || matches!(bare(raws[0]), "or" | "nor"))
            && !raws.iter().any(|w| STARTS_OVER.contains(&bare(w)));
        let mut negated = all_banned || carried && list;
        let mut conditional = false;
        let mut words: Vec<Word> = Vec::with_capacity(raws.len());
        for (i, raw) in raws.iter().enumerate() {
            let word = bare(raw);
            let next = raws.get(i + 1).map_or("", |w| bare(w));
            let turns = matches!(word, "instead" | "rather") && matches!(next, "of" | "than");
            let asks = matches!(word, "do" | "always" | "use") && next == "not";
            if NEGATIONS.contains(&word) || turns || asks {
                negated = true;
            }
            // "Delete without where" names the statement, and "outside CI" excuses nothing here.
            let excused = word == "without" && matches!(next, "where" | "asking")
                || word == "outside"
                    && raws[i + 1..]
                        .iter()
                        .take(3)
                        .any(|w| w.starts_with("ci") || w.starts_with("pipeline"))
                || word == "except" && i > 0 && bare(raws[i - 1]) == "bare";
            // "When committing" says where a rule holds; "when tests fail" and "code that breaks the
            // build" are conditions.
            let depends = matches!(word, "when" | "while") && !next.ends_with("ing")
                || matches!(word, "that" | "which" | "who")
                    && (next.ends_with('s') && next.len() > 3
                        || matches!(next, "aren't" | "are" | "have" | "break" | "fail"));
            conditional |= (depends || CONDITIONS.contains(&word)) && !excused;
            words.push(Word {
                text: word.to_owned(),
                banned: negated,
            });
        }
        // "npm is banned", "the vendor folder is read-only".
        let banned_outright = words.iter().any(|w| {
            matches!(
                w.text.as_str(),
                "banned"
                    | "forbidden"
                    | "prohibited"
                    | "off-limits"
                    | "read-only"
                    | "disallowed"
                    | "verboten"
                    | "prohibido"
            )
        });
        if banned_outright {
            for word in &mut words {
                word.banned = true;
            }
        }
        let short = |w: &Word| matches!(w.text.as_str(), "not" | "instead" | "rather");
        carried =
            words.iter().any(|w| w.banned) && (carried || words.iter().find(|w| w.banned).is_some_and(|w| !short(w)));
        // "If the build is broken, never push": the condition reaches the rest of the sentence.
        if out.is_empty()
            && matches!(
                words[0].text.as_str(),
                "if" | "unless" | "when" | "while" | "before" | "until"
            )
        {
            opening_condition = true;
        }
        out.push((words, conditional || opening_condition));
    }
    // "…, except on hotfixes" takes the whole sentence back.
    if out
        .iter()
        .any(|(words, _)| words.iter().any(|w| matches!(w.text.as_str(), "unless" | "except")))
        && !sentence.contains("bare except")
    {
        for clause in &mut out {
            clause.1 = true;
        }
    }
    out
}

/// A file or folder a word names.
fn path_in(word: &str) -> Option<String> {
    let word = word
        .trim_matches(['`', '"', '\''])
        .trim_end_matches(['.', ',', ':', ';']);
    if word.is_empty() || word.contains("://") || word.starts_with('-') {
        return None;
    }
    let dotfile = word.starts_with('.') && word.len() > 2 && word[1..].starts_with(|c: char| c.is_ascii_alphabetic());
    let slashed = word.contains('/') && word.chars().any(|c| c.is_ascii_alphanumeric()) && !word.contains("//");
    let named = re!(r"^[\w*-]+(?:\.[\w-]+)*\.(?:json|ya?ml|toml|lock|env|pem|key|sql|prisma|proto|lockb|ini|cfg|conf|properties|xml)$")
        .is_match(word);
    let glob = word.contains('*') && word.contains(['.', '/']);
    // "src/gen" is a path; "and/or" and "HTTP/2" are not.
    let words =
        matches!(
            word,
            "and/or" | "yes/no" | "true/false" | "read/write" | "input/output" | "i/o" | "n/a" | "/"
        ) || re!(r"^(?:[A-Z]{2,}|http|tcp|ci|javascript|typescript|js|ts|jsx|tsx|python|java|kotlin|html|css|c)/")
            .is_match(word);
    (!words && (dotfile || slashed || named || glob))
        .then(|| word.trim_end_matches("/**").trim_end_matches("/*").to_owned())
}

/// The endings of the languages a rule names.
fn languages(lower: &str) -> Vec<&'static str> {
    const LANGUAGES: &[(&str, &[&str])] = &[
        ("typescript", &["ts", "tsx", "mts", "cts"]),
        ("javascript", &["js", "jsx", "mjs", "cjs", "ts", "tsx", "vue", "svelte"]),
        ("python", &["py"]),
        ("rust", &["rs"]),
        (" java ", &["java"]),
        ("kotlin", &["kt"]),
        ("golang", &["go"]),
        (" go ", &["go"]),
        ("gofmt", &["go"]),
        ("ruby", &["rb"]),
        ("php", &["php"]),
        ("c#", &["cs"]),
        ("swift", &["swift"]),
        ("yaml", &["yml", "yaml"]),
        (" css", &["css", "scss"]),
        (" ts ", &["ts", "tsx", "mts", "cts"]),
    ];
    let mut named: Vec<&'static str> = LANGUAGES
        .iter()
        .filter(|(name, _)| lower.contains(name))
        .flat_map(|(_, ends)| ends.iter().copied())
        .collect();
    named.dedup();
    named
}

fn endings(lower: &str, usual: &[&'static str]) -> Vec<&'static str> {
    let named = languages(lower);
    if named.is_empty() {
        usual.to_vec()
    } else {
        named
    }
}

const SCRIPT: &[&str] = &["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "vue", "svelte"];
const BRANCHES: &[&str] = &[
    "main",
    "master",
    "develop",
    "production",
    "prod",
    "release",
    "staging",
    "trunk",
];

fn push(bans: &mut Vec<Ban>, ban: Ban) {
    if !bans.contains(&ban) {
        bans.push(ban);
    }
}

/// One clause being read.
struct Clause<'a> {
    words: &'a [Word],
    /// The whole rule, lower case, with a space at each end.
    rule: &'a str,
}

impl Clause<'_> {
    fn at(&self, i: usize) -> &str {
        self.words.get(i).map_or("", |w| w.text.as_str())
    }

    fn before(&self, i: usize) -> &str {
        i.checked_sub(1).map_or("", |i| self.at(i))
    }

    fn around(&self, wanted: &[&str]) -> bool {
        self.words.iter().any(|w| wanted.contains(&w.text.as_str()))
    }

    /// Whether a word of the clause begins with one of `stems`. Chinese and Japanese run a verb into
    /// the words around it.
    fn about(&self, stems: &[&str]) -> bool {
        self.words.iter().any(|w| {
            stems.iter().any(|stem| w.text.starts_with(stem))
                || stems.contains(&"push") && (w.text.contains("推送") || w.text.contains("プッシュ"))
                || stems.contains(&"commit") && (w.text.contains("提交") || w.text.contains("コミット"))
        })
    }

    /// The branch named at `i`, if the word there is one and is meant as one.
    fn branch(&self, i: usize) -> Option<&str> {
        let word = self.at(i);
        let (prev, next) = (self.before(i), self.at(i + 1));
        // "the main build" is no branch.
        let noun = matches!(
            next,
            "build"
                | "module"
                | "function"
                | "file"
                | "method"
                | "entry"
                | "thread"
                | "loop"
                | "page"
                | "app"
                | "class"
        );
        let led = matches!(
            prev,
            "to" | "into"
                | "on"
                | "onto"
                | "directly"
                | "origin"
                | "the"
                | "den"
                | "dem"
                | "la"
                | "el"
                | "le"
                | "al"
                | "na"
                | "zu"
                | "auf"
                | "到"
                | "direkt"
                | "directamente"
                | "directement"
                | "diretamente"
                | "push"
        ) || prev.ends_with('到')
            || matches!(next, "branch" | "directly" | "branche" | "rama")
            || next.starts_with("分支")
            || next.starts_with("ブランチ");
        (BRANCHES.contains(&word) && led && !noun).then_some(word)
    }

    fn git(&self, i: usize, bans: &mut Vec<Ban>) {
        let (word, next) = (self.at(i), self.at(i + 1));
        let forced = matches!(word, "force-push" | "force-pushing" | "forcepush" | "force-pushes")
            || word == "force" && matches!(next, "push" | "pushing" | "pushes")
            || word == "push" && matches!(next, "--force" | "-f");
        let forces = self.about(&["force-push", "forcepush"])
            || self
                .words
                .windows(2)
                .any(|w| w[0].text == "force" && w[1].text.starts_with("push"))
            || self.around(&["--force"]) && self.about(&["push"]);
        if forced {
            let to = (0..self.words.len()).find_map(|j| self.branch(j));
            push(bans, Ban::ForcePush(to.map(str::to_owned)));
        }
        if let Some(branch) = self.branch(i).filter(|_| !forces) {
            if self.about(&["push"]) {
                push(bans, Ban::PushTo(branch.to_owned()));
            }
            if self.about(&["commit"]) {
                push(bans, Ban::CommitTo(branch.to_owned()));
            }
        }
        if matches!(word, "amend" | "amending" | "--amend") {
            push(bans, Ban::Amend);
        }
        if matches!(word, "rebase" | "rebasing" | "rebases") {
            push(bans, Ban::Rebase);
        }
        if word == "reset" && next == "--hard" {
            push(bans, Ban::HardReset);
        }
        if word == "add" && self.before(i) == "git" && matches!(next, "all" | "-a" | "--all") {
            push(bans, Ban::AddAll);
        }
        if matches!(word, "delete" | "deleting" | "remove")
            && self.words[i + 1..].iter().take(3).any(|w| w.text.starts_with("branch"))
        {
            let named = (i + 1..i + 4).find(|&j| BRANCHES.contains(&self.at(j)));
            push(bans, Ban::DeleteBranch(named.map(|j| self.at(j).to_owned())));
        }
        if word.starts_with("--") && word.len() > 3 && !PROGRAMS.iter().any(|p| self.around(&[*p])) {
            push(bans, Ban::Flag(word.to_owned()));
        }
        if matches!(word, "hooks" | "hook") && self.about(&["skip", "bypass"]) {
            push(bans, Ban::Flag("--no-verify".to_owned()));
        }
        if word == "admin" && matches!(next, "override" | "flag" | "merge") {
            push(bans, Ban::Flag("--admin".to_owned()));
        }
    }

    /// The words and flags after a program's name that belong to the command.
    fn arguments(&self, i: usize) -> Vec<String> {
        self.words[i + 1..]
            .iter()
            .map(|w| w.text.as_str())
            .take_while(|w| {
                // A flag, a number, a path or a subcommand: "delete" and not "anything".
                SUBCOMMANDS.contains(w)
                    || w.starts_with('-') && w.len() > 1 && w.is_ascii()
                    || !w.is_empty() && w.chars().all(|c| c.is_ascii_digit())
                    || w.starts_with('/')
                    || w.contains(':') && w.is_ascii()
            })
            .take(3)
            .map(str::to_owned)
            .collect()
    }

    fn program(&self, i: usize, bans: &mut Vec<Ban>) {
        let word = self.at(i);
        if !PROGRAMS.contains(&word) || word == "git" && self.arguments(i).is_empty() {
            return;
        }
        // "go" and "make" are words of their own.
        if word == "go" && !matches!(self.before(i), "run" | "use") && self.arguments(i).is_empty() {
            return;
        }
        if word == "make" && self.at(i + 1) != "commands" && self.arguments(i).is_empty() {
            return;
        }
        let arguments = self.arguments(i);
        if word == "git" {
            // The git commands with a ban of their own are read above.
            let own = ["push", "commit", "add", "rebase", "reset", "branch"];
            if arguments.first().is_some_and(|a| own.contains(&a.as_str())) {
                return;
            }
        }
        if arguments.is_empty() {
            if USES.contains(&self.before(i)) || i == 0 {
                push(bans, Ban::Program(word.to_owned()));
            }
            return;
        }
        // "chmod 777" is also not to be written into a script.
        if arguments
            .iter()
            .all(|a| a.starts_with('-') || a.chars().all(|c| c.is_ascii_digit()))
        {
            push(bans, Ban::Literal(format!("{word} {}", arguments.join(" "))));
        }
        push(bans, Ban::Command(word.to_owned(), arguments));
    }

    fn files(&self, i: usize, bans: &mut Vec<Ban>) {
        let (word, next) = (self.at(i), self.at(i + 1));
        let edits = self.about(&[
            "edit",
            "modif",
            "touch",
            "chang",
            "writ",
            "rewrit",
            "overwrit",
            "delet",
            "remov",
            "updat",
            "elimin",
            "borr",
            "supprim",
            "lösch",
            "änder",
            "bearbeit",
            "modific",
            "hand-edit",
        ]) || self.around(&[
            "alone",
            "read-only",
            "hands",
            "off-limits",
            "untouched",
            "generated",
            "manually",
            "by",
        ]);
        let removes = self.about(&[
            "delet", "remov", "touch", "elimin", "borr", "supprim", "lösch", "cancell", "apag", "удал",
        ]) || self.around(&["rm", "alone", "read-only", "hands", "off-limits", "untouched"]);
        let commits = self.about(&["commit"]) || self.around(&["stage", "check", "add"]);
        let protect = |bans: &mut Vec<Ban>, path: String| {
            if commits {
                push(bans, Ban::CommitFile(path.clone()));
            }
            if edits {
                push(bans, Ban::Path(path, removes));
            }
        };
        // "*.pem/*.key" names two.
        let parts: Vec<&str> = if word.starts_with('*') && word.contains("/*.") {
            word.split('/').collect()
        } else {
            vec![word]
        };
        for part in parts {
            if let Some(path) = path_in(part).filter(|p| !PROGRAMS.contains(&p.as_str())) {
                protect(bans, path);
            }
        }
        let plain = |w: &str| {
            !matches!(
                w,
                "the" | "a" | "this" | "that" | "same" | "build" | "la" | "el" | "de" | "any" | ""
            )
        };
        if matches!(next, "folder" | "directory" | "dir") && plain(word) {
            protect(bans, word.to_owned());
        }
        // "la carpeta migrations", "den Ordner vendor".
        if matches!(
            word,
            "carpeta"
                | "directorio"
                | "pasta"
                | "dossier"
                | "répertoire"
                | "cartella"
                | "ordner"
                | "verzeichnis"
                | "папку"
                | "папка"
        ) && plain(next)
        {
            protect(bans, next.to_owned());
        }
        if matches!(word, "migration" | "migrations") && edits {
            protect(bans, "migrations".to_owned());
        }
        if word == "lock" && matches!(next, "file" | "files") || matches!(word, "lockfile" | "lockfiles") {
            protect(bans, "*lock*".to_owned());
        }
        if word == "ci"
            && matches!(
                next,
                "config" | "configuration" | "workflow" | "workflows" | "pipeline" | "files"
            )
            && edits
        {
            push(bans, Ban::Path(".github/workflows".to_owned(), true));
            push(bans, Ban::Path(".gitlab-ci.yml".to_owned(), true));
        }
        if commits
            && matches!(
                word,
                "secret"
                    | "secrets"
                    | "credential"
                    | "credentials"
                    | "api-keys"
                    | "tokens"
                    | "passwords"
                    | "contraseñas"
            )
        {
            push(bans, Ban::CommitSecrets);
        }
    }

    fn statements(&self, i: usize, bans: &mut Vec<Ban>) {
        let (word, next) = (self.at(i), self.at(i + 1));
        let production = self.rule.contains(" prod");
        let mut sql = |statement: &'static str| {
            let bare = matches!(statement, "delete from" | "update ") && self.rule.contains("where");
            push(
                bans,
                Ban::Sql {
                    statement,
                    production,
                    bare,
                },
            );
        };
        match (word, next) {
            ("drop", "table" | "tables") => sql("drop table"),
            ("drop", "database" | "databases") => sql("drop database"),
            ("truncate", _) => sql("truncate"),
            ("delete", "from") => sql("delete from"),
            ("delete", "without") => sql("delete from"),
            ("destructive", "sql" | "queries" | "statements") => {
                for statement in [
                    "drop table",
                    "drop database",
                    "drop schema",
                    "truncate",
                    "delete from",
                    "update ",
                ] {
                    sql(statement);
                }
            }
            _ => {}
        }
    }

    fn code(&self, i: usize, bans: &mut Vec<Ban>) {
        let (word, prev, next) = (self.at(i), self.before(i), self.at(i + 1));
        let word = word.trim_end_matches("()");
        // "No console.log in src/".
        let within = self.words.windows(2).find_map(|pair| {
            matches!(pair[0].text.as_str(), "in" | "inside" | "under")
                .then(|| path_in(&pair[1].text))
                .flatten()
        });
        let mut code = |what: &'static str, usual: &[&'static str]| {
            push(bans, Ban::Code(what, endings(self.rule, usual), within.clone()));
        };
        match word {
            "console.log" | "console.logs" => code("console.log", SCRIPT),
            "debugger" => code("debugger", SCRIPT),
            "print" | "prints"
                if self.around(&[
                    "statement",
                    "statements",
                    "calls",
                    "use",
                    "debugging",
                    "logger",
                    "logging",
                    "no",
                ]) =>
            {
                code("print(", &["py"]);
            }
            "any"
                if matches!(next, "type" | "types")
                    || matches!(prev, "use" | "using" | "typescript") && self.rule.contains("typescript") =>
            {
                code("any", &["ts", "tsx", "mts", "cts"]);
            }
            "var"
                if self.around(&[
                    "use",
                    "using",
                    "declare",
                    "declarations",
                    "keyword",
                    "const",
                    "let",
                    "no",
                ]) =>
            {
                code("var", SCRIPT)
            }
            "default" if matches!(next, "export" | "exports") => code("export default", SCRIPT),
            "inline" if matches!(next, "style" | "styles") => code("style={", &["jsx", "tsx", "html", "vue", "svelte"]),
            "@ts-ignore" | "ts-ignore" => code("@ts-ignore", SCRIPT),
            "eslint-disable" => code("eslint-disable", SCRIPT),
            "unwrap" | ".unwrap" | "unwraps" => code(".unwrap()", &["rs"]),
            "eval" => code("eval(", &[]),
            "function" if prev == "new" => code("new Function(", SCRIPT),
            "bare" if matches!(next, "except" | "excepts") => code("except:", &["py"]),
            _ => {}
        }
        let library = word.trim_end_matches(".js");
        // "Don't bring in axios".
        let meant = (USES.contains(&prev) || prev == "in" && self.around(&["bring", "pull"]))
            && (next.is_empty()
                || NOT_ARGUMENTS.contains(&next)
                || matches!(next, "library" | "package" | "lib" | "anywhere"));
        if LIBRARIES.contains(&library) && meant {
            push(
                bans,
                Ban::Library(if library == "momentjs" { "moment" } else { library }.to_owned()),
            );
        }
    }

    fn other(&self, i: usize, bans: &mut Vec<Ban>) {
        let (word, prev, next) = (self.at(i), self.before(i), self.at(i + 1));
        if matches!(word, "deploy" | "deploying" | "deployments") {
            push(bans, Ban::Act("deploy"));
        }
        if matches!(word, "publish" | "publishing") {
            push(bans, Ban::Act("publish"));
        }
        if matches!(word, "e2e" | "end-to-end" | "integration")
            && matches!(next, "test" | "tests")
            && self.about(&["run"])
        {
            push(
                bans,
                Ban::Act(if word == "integration" { "integration" } else { "e2e" }),
            );
        }
        if matches!(word, "dependency" | "dependencies" | "packages" | "libraries" | "deps")
            && self.around(&["add", "adding", "new", "install", "installing"])
            && !self.about(&["updat", "upgrad", "remov"])
        {
            push(bans, Ban::Dependency);
        }
        if word == "global" && matches!(next, "install" | "installs" | "packages") || word == "globally" {
            push(bans, Ban::Global);
        }
        if matches!(word, "snapshot" | "snapshots") && self.about(&["updat", "regenerat", "overwrit"]) {
            push(bans, Ban::Snapshots);
        }
        if matches!(word, "skip" | "skipping" | "disable" | "disabling")
            && self.words[i + 1..].iter().take(3).any(|w| w.text.starts_with("test"))
        {
            push(bans, Ban::Skip);
        }
        if matches!(word, "tabs" | "tab") {
            push(bans, Ban::Tabs(languages(self.rule)));
        }
        if word == "spaces" && !matches!(prev, "trailing" | "extra") && !self.around(&["trailing"]) {
            push(bans, Ban::Spaces(languages(self.rule)));
        }
    }

    /// Choosing one of a kind forbids the others; "use spaces" forbids tabs.
    fn choice(&self, own_words: bool, bans: &mut Vec<Ban>) {
        // A model's rule about a command is not a choice of tool unless it says "use".
        if !own_words && !self.around(&["use"]) {
            return;
        }
        // "use npm there" and "the docs site uses npm" speak of one place.
        let one_place = self.around(&["there", "site", "folder", "directory", "script", "scripts"]);
        for group in EXCLUSIVE {
            let chosen: Vec<&str> = group
                .iter()
                .copied()
                .filter(|name| {
                    self.words.iter().enumerate().any(|(i, w)| {
                        // "the npm registry" talks of it; "use npm" chooses it.
                        let talked = matches!(
                            self.at(i + 1),
                            "registry"
                                | "scripts"
                                | "package"
                                | "token"
                                | "account"
                                | "cache"
                                | "lockfile"
                                | "config"
                                | "image"
                                | "hub"
                                | "file"
                                | "compose"
                        );
                        !w.banned && w.text == *name && !talked
                    })
                })
                .collect();
            if chosen.is_empty() || one_place {
                continue;
            }
            for other in group.iter().filter(|name| !chosen.contains(name)) {
                if !self.words.iter().any(|w| !w.banned && w.text == *other) {
                    push(bans, Ban::Program((*other).to_owned()));
                    if *other == "jest" {
                        push(bans, Ban::Library("@jest/globals".to_owned()));
                    }
                }
            }
        }
        let indents = self.words.iter().any(|w| w.text.starts_with("indent")) || self.around(&["use"]);
        let asks = |names: &[&str]| self.words.iter().any(|w| !w.banned && names.contains(&w.text.as_str()));
        if asks(&["spaces", "space"]) && (indents || self.around(&["spaces"])) {
            push(bans, Ban::Tabs(languages(self.rule)));
        }
        if asks(&["tabs", "tab"]) && indents {
            push(bans, Ban::Spaces(languages(self.rule)));
        }
    }
}

/// What a rule forbids.
fn bans(rule: &str) -> Vec<Ban> {
    let (text, own_words) = match (words_of(rule), parse_rule(rule)) {
        (Some(words), _) => (words.to_owned(), true),
        // A model's rule: what is asked, after where it applies.
        (None, Some(parsed)) if parsed.polarity == "never" => (format!("never {}", parsed.guidance), false),
        (None, Some(parsed)) => (parsed.guidance.clone(), false),
        (None, None) => (rule.to_owned(), true),
    };
    let lower = text
        .to_lowercase()
        .replace(['’', '‘'], "'")
        .replace("git add .", "git add all");
    let lower = positive(&lower);
    let scope = format!(" {lower} ");
    let mut bans = Vec::new();

    // Sentences end at ".", "!" or "?" before a space, and at a new line.
    for sentence in re!(r"[.!?;](?:\s+|$)|\n|。|！|？").split(&lower) {
        // Characters of other scripts stand as words of their own, beside the names between them.
        let spaced = re!(r"([^\x00-\x7f\u{00c0}-\u{024f}\u{0400}-\u{04ff}]+)").replace_all(sentence, " ${1} ");
        let unspaced = UNSPACED.iter().any(|n| sentence.contains(n));
        let clauses = clauses(&spaced, unspaced);
        // "*.pb.go is generated, don't edit it": what a sentence forbids may be named before.
        let points_back = clauses.iter().any(|(words, _)| {
            words
                .iter()
                .any(|w| w.banned && matches!(w.text.as_str(), "it" | "them" | "hands" | "off-limits" | "read-only"))
        });
        let any_condition = clauses.iter().any(|c| c.1);
        let named: Vec<String> = clauses
            .iter()
            .filter(|_| points_back && !any_condition)
            .flat_map(|(words, _)| words.iter().filter(|w| !w.banned).filter_map(|w| path_in(&w.text)))
            .collect();
        for path in named {
            push(&mut bans, Ban::Path(path, true));
        }
        for (words, conditional) in &clauses {
            if *conditional {
                continue;
            }
            let clause = Clause { words, rule: &scope };
            for (i, named) in words.iter().enumerate() {
                let backticked = lower.contains(&format!("`{}`", named.text));
                if !named.banned {
                    continue;
                }
                clause.git(i, &mut bans);
                clause.program(i, &mut bans);
                clause.files(i, &mut bans);
                clause.statements(i, &mut bans);
                clause.code(i, &mut bans);
                clause.other(i, &mut bans);
                // What the user put in backticks is meant literally.
                let word = named.text.as_str();
                if backticked
                    && word.len() > 2
                    && path_in(word).is_none()
                    && !word.starts_with('-')
                    && !PROGRAMS.contains(&word)
                    && !matches!(word, "any" | "var" | "unknown" | "let" | "const")
                    && !bans
                        .iter()
                        .any(|b| matches!(b, Ban::Code(what, ..) if word.starts_with(what.trim_end_matches('('))))
                {
                    push(&mut bans, Ban::Literal(word.to_owned()));
                }
            }
            if !any_condition {
                clause.choice(own_words, &mut bans);
            }
        }
    }
    bans
}

#[cfg(test)]
mod tests;
