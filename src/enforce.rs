//! Whether a tool call breaks a rule, as far as that can be read off the call itself: the program it
//! runs, what it pushes or commits, the file it changes and the code it adds.
//!
//! A reminder is easy for a model to pass over. This lets Reflector stop the call instead. It errs
//! towards silence: a rule with an exception or a condition, or one that names nothing a call can be
//! checked against, is left to the reminder.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::detect::{call_targets, shell_commands, Joint};
use crate::rules::{parse_rule, words_of};
use crate::text::strip_quotes;

/// Something a rule forbids.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ban {
    /// Running a program: `npm` where pnpm is the rule.
    Program(String),
    /// A program with a subcommand: `terraform apply`.
    Command(String, String),
    /// A flag on any command: `--no-verify`.
    Flag(String),
    /// A word that names the act: `deploy`, `publish`.
    Act(&'static str),
    ForcePush,
    PushTo(String),
    CommitTo(String),
    /// `git commit --amend`, `git rebase`, `git reset --hard`.
    Git(&'static str),
    /// Adding a file to git.
    CommitFile(String),
    /// Changing a file or a folder; removing it too, unless only editing is ruled out.
    Path(String, bool),
    /// Adding a package to the project.
    Dependency,
    /// Installing for the whole machine.
    Global,
    /// `git add .` and `git add -A`.
    AddAll,
    /// Deleting a git branch.
    DeleteBranch,
    /// Rewriting test snapshots.
    Snapshots,
    /// Switching a test off.
    Skip,
    /// Adding a file of secrets to git.
    CommitSecrets,
    /// A statement sent to a database: `drop table`, `truncate`; on the production one only, or
    /// only without a `where`, if the rule says so.
    Sql {
        statement: &'static str,
        production: bool,
        bare: bool,
    },
    /// A construct added to code, for files with these endings (all, if none), under a folder if the
    /// rule names one.
    Code(&'static str, Vec<&'static str>, Option<String>),
    /// A literal the user put in backticks, added to code.
    Literal(String),
    /// A library imported or installed.
    Library(String),
    Tabs,
    Spaces,
}

/// Programs of which one excludes the others: choosing one forbids the rest.
const EXCLUSIVE: &[&[&str]] = &[
    &["pnpm", "npm", "yarn", "bun"],
    &["uv", "pip", "poetry"],
    &["vitest", "jest", "mocha"],
    &["podman", "docker"],
];

const PROGRAMS: &[&str] = &[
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
    "drizzle-kit",
    "sequelize",
    "rails",
    "rake",
    "dropdb",
];

/// Subcommands that make "program subcommand" a thing a rule can name.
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
];

/// Libraries often banned by name.
const LIBRARIES: &[&str] = &[
    "unittest",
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
];

const NEGATIONS: &[&str] = &[
    "nada",
    "never",
    "not",
    "no",
    "don't",
    "dont",
    "do",
    "stop",
    "avoid",
    "banned",
    "forbidden",
    "prohibited",
    "disallowed",
    "without",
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
    "ban",
    "hands",
    "leave",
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
    "禁止",
    "使わないで",
    "いじらないで",
    "触らないで",
    "하지 마",
    "하지마",
    "말고",
    "마세요",
    "금지",
];

/// Words that make a prohibition depend on something a call does not show.
const CONDITIONS: &[&str] = &[
    "unless", "except", "without", "before", "until", "if", "only", "outside", "apart", "other", "salvo", "excepto",
    "außer", "sauf", "tranne", "exceto", "när", "bevor", "antes", "avant", "prima",
];

/// Words that end the reach of a negation and ask for something.
const ASKS: &[&str] = &[
    "usa", "use", "always", "prefer", "instead", "run", "open", "please", "write", "create",
];

/// A word of a rule, and whether the rule forbids what it names there.
struct Word {
    text: String,
    banned: bool,
    clause: usize,
}

/// The words of one sentence with their negation, and whether it holds a condition.
fn sentence(words: &[&str], all_banned: bool) -> (Vec<Word>, Vec<usize>) {
    let mut out: Vec<Word> = Vec::with_capacity(words.len());
    let mut negated = all_banned;
    // Clauses that hold a condition, and so forbid nothing a call could be held to.
    let mut conditional = Vec::new();
    let mut clause = 0;
    let mut broke = false;
    // "not npm" and "instead of npm" reach no further than their own clause.
    let mut short = false;
    for (i, raw) in words.iter().enumerate() {
        let word = raw
            .trim_matches(['"', '\'', '(', ')', ':'])
            .trim_start_matches("**")
            .trim_end_matches("**")
            .trim_end_matches([',', '!', '?']);
        let word = word.strip_suffix('.').unwrap_or(word);
        let next = words.get(i + 1).map_or("", |w| w.trim_matches([',', '.', '!']));
        if broke && short {
            negated = all_banned;
            short = false;
        }
        let asks_here = ASKS.contains(&word) && (broke || i == 0);
        if asks_here {
            negated = all_banned;
        }
        // "…, and never …" starts over.
        if i > 0 && (broke || matches!(words[i - 1], "and" | "or")) && matches!(word, "never" | "don't" | "do") {
            clause += 1;
        }
        let negation = NEGATIONS.contains(&word) && !(word == "do" && next != "not") && word != "without";
        // "not npm", "instead of npm", "rather than npm".
        let turns = matches!(word, "instead" | "rather") && matches!(next, "of" | "than");
        if negation || turns {
            short = turns || word == "not" && !words[..i].last().is_some_and(|w| matches!(*w, "do" | "does"));
            negated = true;
        }
        // "Delete without where" names the statement, and is no condition.
        let excused = matches!(
            (word, next),
            ("other", "than" | "files") | ("without", "where" | "asking")
        ) || word == "except" && i > 0 && words[i - 1] == "bare"
            || word == "outside"
                && words[i + 1..]
                    .iter()
                    .take(3)
                    .any(|w| w.starts_with("ci") || w.starts_with("pipeline"));
        if CONDITIONS.contains(&word) && !excused {
            conditional.push(clause);
        }
        out.push(Word {
            text: word.to_owned(),
            banned: negated,
            clause,
        });
        broke = raw.ends_with([',', ';']) || word == "but" || word == "-" || word == "—";
    }
    // "npm is banned", "the vendor folder is read-only".
    if out.iter().any(|w| {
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
    }) {
        for word in &mut out {
            word.banned = true;
        }
    }
    (out, conditional)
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
            "and/or" | "yes/no" | "true/false" | "read/write" | "input/output" | "i/o" | "n/a"
        ) || re!(r"^(?:[A-Z]{2,}|http|tcp|ci|javascript|typescript|js|ts|jsx|tsx|python|java|kotlin|html|css|c)/")
            .is_match(word);
    (!words && (dotfile || slashed || named || glob))
        .then(|| word.trim_end_matches("/**").trim_end_matches("/*").to_owned())
}

/// The endings a construct is looked for in, from what the rule says about the language.
fn endings(lower: &str, usual: &[&'static str]) -> Vec<&'static str> {
    const LANGUAGES: &[(&str, &[&str])] = &[
        ("typescript", &["ts", "tsx", "mts", "cts"]),
        ("javascript", &["js", "jsx", "mjs", "cjs", "ts", "tsx", "vue", "svelte"]),
        ("python", &["py"]),
        ("rust", &["rs"]),
        ("java ", &["java"]),
        ("kotlin", &["kt"]),
        ("golang", &["go"]),
        (" go ", &["go"]),
        ("ruby", &["rb"]),
        ("php", &["php"]),
        ("c#", &["cs"]),
        ("swift", &["swift"]),
        ("yaml", &["yml", "yaml"]),
        ("css", &["css", "scss"]),
    ];
    let named: Vec<&'static str> = LANGUAGES
        .iter()
        .filter(|(name, _)| lower.contains(name))
        .flat_map(|(_, ends)| ends.iter().copied())
        .collect();
    if named.is_empty() {
        usual.to_vec()
    } else {
        named
    }
}

const SCRIPT: &[&str] = &["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "vue", "svelte"];

/// What the words from `at` on forbid.
fn bans_at(words: &[Word], at: usize, lower: &str, bans: &mut Vec<Ban>) {
    let word = words[at].text.trim_matches('`');
    let next = words.get(at + 1).map_or("", |w| w.text.trim_matches('`'));
    let prev = at.checked_sub(1).map_or("", |i| words[i].text.trim_matches('`'));
    let around = |wanted: &[&str]| words.iter().any(|w| wanted.contains(&w.text.trim_matches('`')));
    // Chinese and Japanese run a verb into the words around it.
    let about = |stems: &[&str]| {
        words.iter().any(|w| {
            stems.iter().any(|stem| w.text.starts_with(stem))
                || stems.contains(&"push") && (w.text.contains("推送") || w.text.contains("プッシュ"))
                || stems.contains(&"commit") && (w.text.contains("提交") || w.text.contains("コミット"))
        })
    };
    // Whether removing is ruled out, and not only editing.
    let removes = about(&[
        "delet", "remov", "touch", "elimin", "borr", "supprim", "lösch", "cancell", "apag", "удал",
    ]) || around(&["rm", "alone", "read-only", "hands", "off-limits", "untouched"]);
    let push = |bans: &mut Vec<Ban>, ban: Ban| {
        if !bans.contains(&ban) {
            bans.push(ban);
        }
    };
    let branches = [
        "main",
        "master",
        "develop",
        "production",
        "prod",
        "release",
        "staging",
        "trunk",
    ];

    let follows = |from: usize, wanted: &[&str]| {
        words
            .iter()
            .skip(from)
            .take(3)
            .any(|w| wanted.contains(&w.text.trim_matches('`')))
    };
    if matches!(word, "dependency" | "dependencies" | "packages" | "libraries" | "deps")
        && around(&["add", "adding", "new", "install", "installing"])
        && !about(&["updat", "upgrad", "remov"])
    {
        push(bans, Ban::Dependency);
    }
    if word == "global" && matches!(next, "install" | "installs" | "packages") || word == "globally" {
        push(bans, Ban::Global);
    }
    if word == "add" && matches!(prev, "git") && matches!(next, "." | "-a" | "--all" | "all") {
        push(bans, Ban::AddAll);
    }
    if matches!(word, "delete" | "deleting" | "remove") && follows(at + 1, &["branch", "branches"]) {
        push(bans, Ban::DeleteBranch);
    }
    if matches!(word, "snapshot" | "snapshots") && about(&["updat", "regenerat", "overwrit"]) {
        push(bans, Ban::Snapshots);
    }
    if matches!(word, "skip" | "skipping" | "disable" | "disabling") && follows(at + 1, &["test", "tests"]) {
        push(bans, Ban::Skip);
    }
    if matches!(word, "e2e" | "end-to-end" | "integration") && matches!(next, "test" | "tests") && about(&["run"]) {
        push(
            bans,
            Ban::Act(if word == "integration" { "integration" } else { "e2e" }),
        );
    }
    if word == "ci"
        && matches!(
            next,
            "config" | "configuration" | "workflow" | "workflows" | "pipeline" | "files"
        )
    {
        push(bans, Ban::Path(".github/workflows".to_owned(), true));
        push(bans, Ban::Path(".gitlab-ci.yml".to_owned(), true));
    }
    if word == "bare" && matches!(next, "except" | "excepts") {
        push(bans, Ban::Code("except:", vec!["py"], None));
    }

    // git
    if matches!(word, "force-push" | "force-pushing" | "forcepush")
        || word == "force" && matches!(next, "push" | "pushing" | "pushes")
        || word == "push" && matches!(next, "--force" | "-f")
    {
        push(bans, Ban::ForcePush);
    }
    if branches.contains(&word) && about(&["push", "commit", "merge"]) {
        let to = matches!(
            prev,
            "to" | "into"
                | "on"
                | "onto"
                | "directly"
                | "origin"
                | "the"
                | "a"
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
        ) || matches!(next, "branch" | "directly" | "branche" | "rama")
            || prev.ends_with('到')
            || next.starts_with("分支")
            || next.starts_with("ブランチ");
        if to && about(&["push"]) {
            push(bans, Ban::PushTo(word.to_owned()));
        }
        if to && about(&["commit"]) {
            push(bans, Ban::CommitTo(word.to_owned()));
        }
    }
    if matches!(word, "amend" | "amending" | "--amend") {
        push(bans, Ban::Git("amend"));
    }
    if matches!(word, "rebase" | "rebasing") && !around(&["merge", "squash"]) {
        push(bans, Ban::Git("rebase"));
    }
    if word == "reset" && next == "--hard" {
        push(bans, Ban::Git("reset --hard"));
    }
    if word.starts_with("--") && word.len() > 3 && !matches!(prev, "reset" | "push" | "commit" | "add") {
        push(bans, Ban::Flag(word.to_owned()));
    }
    if word == "admin" && matches!(next, "override" | "flag" | "merge") {
        push(bans, Ban::Flag("--admin".to_owned()));
    }
    if matches!(word, "rebasing" | "rebase") {
        push(bans, Ban::Flag("--rebase".to_owned()));
    }
    if matches!(word, "hooks" | "hook") && around(&["skip", "bypass", "skipping", "bypassing"]) {
        push(bans, Ban::Flag("--no-verify".to_owned()));
    }

    // programs and commands
    let program = PROGRAMS.contains(&word);
    let argument =
        !next.is_empty() && (next.chars().all(|c| c.is_ascii_digit()) || next.starts_with('-') && next.len() > 1);
    if program && argument {
        push(bans, Ban::Literal(format!("{word} {next}")));
    }
    if program && (SUBCOMMANDS.contains(&next) && next != "run" || argument) {
        push(bans, Ban::Command(word.to_owned(), next.to_owned()));
    } else if program && (word != "go" || around(&["run", "use"])) && (word != "make" || next == "commands") {
        push(bans, Ban::Program(word.to_owned()));
    }
    if matches!(word, "migrate" | "db") && matches!(next, "reset" | "drop") {
        push(bans, Ban::Command(word.to_owned(), next.to_owned()));
    }
    if matches!(word, "deploy" | "deploying" | "deployments") {
        push(bans, Ban::Act("deploy"));
    }
    if matches!(word, "publish" | "publishing") {
        push(bans, Ban::Act("publish"));
    }

    // files: a path counts where the sentence says what must not be done to it
    let edits = about(&[
        "edit", "modif", "touch", "chang", "writ", "rewrit", "overwrit", "delet", "remov", "updat", "elimin", "borr",
        "supprim", "lösch", "änder", "bearbeit", "modific",
    ]) || around(&[
        "alone",
        "read-only",
        "hands",
        "off-limits",
        "untouched",
        "generated",
        "hand-edit",
        "hand-edited",
        "manually",
        "by",
    ]);
    let commits = about(&["commit"]) || around(&["stage", "check", "add"]);
    let protect = |bans: &mut Vec<Ban>, path: String| {
        if commits {
            push(bans, Ban::CommitFile(path.clone()));
        }
        if edits {
            push(bans, Ban::Path(path, removes));
        }
    };
    // "*.pem/*.key" names two.
    let parts: Vec<&str> = if word.contains("/*.") && word.starts_with('*') {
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
            "the" | "a" | "this" | "that" | "same" | "build" | "la" | "el" | "de" | ""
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
    if commits && about(&["secret", "credential", "api-key", "token", "password", "contraseña"]) {
        push(bans, Ban::CommitSecrets);
    }

    // statements to a database
    let sql = |statement: &'static str| Ban::Sql {
        statement,
        production: about(&["prod"]),
        bare: statement == "delete from" && around(&["where"]),
    };
    if word == "destructive" && matches!(next, "sql" | "queries" | "statements") {
        for statement in [
            "drop table",
            "drop database",
            "drop schema",
            "truncate",
            "delete from",
            "update ",
        ] {
            let ban = Ban::Sql {
                statement,
                production: about(&["prod"]),
                bare: matches!(statement, "delete from" | "update "),
            };
            push(bans, ban);
        }
    }
    if word == "drop" && matches!(next, "table" | "tables") {
        push(bans, sql("drop table"));
    }
    if word == "drop" && matches!(next, "database" | "databases") {
        push(bans, sql("drop database"));
    }
    if word == "truncate" {
        push(bans, sql("truncate"));
    }
    if word == "delete" && (next == "from" || around(&["where"])) {
        push(bans, sql("delete from"));
    }

    // code
    let code = |bans: &mut Vec<Ban>, what: &'static str, usual: &[&'static str]| {
        // "No console.log in src/".
        let within = words.windows(2).find_map(|pair| {
            matches!(pair[0].text.as_str(), "in" | "inside" | "under")
                .then(|| path_in(&pair[1].text))
                .flatten()
        });
        let ban = Ban::Code(what, endings(lower, usual), within);
        if !bans.contains(&ban) {
            bans.push(ban);
        }
    };
    match word {
        "console.log" | "console.logs" | "console.log()" => code(bans, "console.log", SCRIPT),
        "debugger" => code(bans, "debugger", SCRIPT),
        "print" | "prints" | "print()"
            if around(&[
                "statement",
                "statements",
                "calls",
                "use",
                "debugging",
                "logger",
                "logging",
            ]) =>
        {
            code(bans, "print(", &["py"]);
        }
        "any"
            if matches!(next, "type" | "types")
                || matches!(prev, "use" | "using" | "type") && lower.contains("typescript") =>
        {
            code(bans, "any", &["ts", "tsx", "mts", "cts"]);
        }
        "var" if around(&["use", "using", "declare", "declarations", "keyword", "const", "let"]) => {
            code(bans, "var", SCRIPT)
        }
        "default" if matches!(next, "export" | "exports") => code(bans, "export default", SCRIPT),
        "inline" if matches!(next, "style" | "styles") => {
            code(bans, "style={", &["jsx", "tsx", "html", "vue", "svelte"])
        }
        "@ts-ignore" | "ts-ignore" => code(bans, "@ts-ignore", SCRIPT),
        "eslint-disable" => code(bans, "eslint-disable", SCRIPT),
        "unwrap" | "unwrap()" | ".unwrap()" | "unwraps" => code(bans, ".unwrap()", &["rs"]),
        "eval" | "eval()" => code(bans, "eval(", &[]),
        "function" | "function()" if prev == "new" => code(bans, "new Function(", SCRIPT),
        "tabs" | "tab" => push(bans, Ban::Tabs),
        "spaces" if !matches!(prev, "trailing" | "extra" | "no") && !around(&["trailing"]) => push(bans, Ban::Spaces),
        _ => {}
    }
    let library = word.trim_end_matches(".js");
    if LIBRARIES.contains(&library) && !around(&["folder", "directory"]) {
        push(
            bans,
            Ban::Library(if library == "momentjs" { "moment" } else { library }.to_owned()),
        );
    }
}

/// What a rule forbids.
fn bans(rule: &str) -> Vec<Ban> {
    let (text, polarity) = match (words_of(rule), parse_rule(rule)) {
        (Some(words), _) => (words.to_owned(), String::new()),
        // A model's rule: where it applies, then what is asked.
        (None, Some(parsed)) => {
            let never = parsed.polarity == "never";
            let guidance = parsed.guidance.clone();
            (
                format!("{}{guidance}", if never { "never " } else { "" }),
                parsed.situation.to_lowercase(),
            )
        }
        (None, None) => (rule.to_owned(), String::new()),
    };
    let lower = text.to_lowercase().replace(['’', '‘'], "'");
    let scope = format!(" {lower} {polarity} ");
    let mut bans = Vec::new();

    // What the user put in backticks is meant literally.
    let literals: Vec<(usize, &str)> = lower
        .match_indices('`')
        .map(|(at, _)| at)
        .collect::<Vec<_>>()
        .chunks_exact(2)
        .map(|pair| (pair[0], &lower[pair[0] + 1..pair[1]]))
        .collect();

    let lower = lower.replace("git add .", "git add all");
    // Sentences end at ".", "!" or "?" before a space, and at a new line.
    for sentence_text in re!(r"[.!?;](?:\s+|$)|\n|。|！|？").split(&lower) {
        // Characters of other scripts stand as words of their own, beside the names between them.
        let spaced = re!(r"([^\x00-\x7f\u{00c0}-\u{024f}\u{0400}-\u{04ff}]+)").replace_all(sentence_text, " ${1} ");
        let words: Vec<&str> = spaced.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        let unspaced = UNSPACED.iter().any(|n| sentence_text.contains(n));
        let (words, conditional) = sentence(&words, unspaced);
        let named_first = words.iter().any(|w| w.banned)
            && words
                .iter()
                .any(|w| matches!(w.text.as_str(), "it" | "them" | "hands" | "off-limits" | "read-only"))
            && !words.iter().any(|w| matches!(w.text.as_str(), "use" | "instead"));
        for at in 0..words.len() {
            let banned = words[at].banned || named_first && path_in(&words[at].text).is_some();
            if banned && !conditional.contains(&words[at].clause) {
                bans_at(&words, at, &scope, &mut bans);
            }
        }
        let has = |w: &str| words.iter().any(|x| x.text.trim_matches('`') == w);
        if !conditional.is_empty() {
            continue;
        }
        // A model's rule about a command is not a choice of tool unless it says "use".
        let chooses = polarity.is_empty() || words.iter().any(|w| w.text == "use");
        // Choosing one of a kind forbids the others.
        for group in EXCLUSIVE.iter().filter(|_| chooses) {
            let chosen: Vec<&&str> = group
                .iter()
                .filter(|name| words.iter().any(|w| !w.banned && w.text.trim_matches('`') == **name))
                .collect();
            if !chosen.is_empty() {
                for other in group.iter().filter(|name| !chosen.contains(name) && !has(name)) {
                    // "poetry run pip" and "uv pip" are the chosen one at work.
                    let ban = Ban::Program((*other).to_owned());
                    if !bans.contains(&ban) {
                        bans.push(ban);
                    }
                }
            }
        }
        if bans.contains(&Ban::Program("jest".to_owned())) {
            let ban = Ban::Library("@jest/globals".to_owned());
            if !bans.contains(&ban) {
                bans.push(ban);
            }
        }
        // "Use spaces", "indent with 4 spaces".
        if words
            .iter()
            .any(|w| !w.banned && matches!(w.text.as_str(), "spaces" | "space"))
            && (has("indent") || has("indentation") || has("use") || has("spaces"))
        {
            bans.push(Ban::Tabs);
        }
        if words
            .iter()
            .any(|w| !w.banned && matches!(w.text.as_str(), "tabs" | "tab"))
            && (words.iter().any(|w| w.text.starts_with("indent")) || has("use"))
        {
            bans.retain(|b| *b != Ban::Tabs);
            bans.push(Ban::Spaces);
        }
    }
    for (at, literal) in literals {
        let before = &lower[..at];
        let clause = &before[before.rfind(['.', ';', '!']).map_or(0, |i| i + 1)..];
        if re!(r"(?-u:\b)(?:never|not|no|don't|stop|avoid)(?-u:\b)").is_match(clause)
            && !literal.contains(' ')
            && literal.len() > 2
            && path_in(literal).is_none()
            && !literal.starts_with('-')
            && !PROGRAMS.contains(&literal)
            && !matches!(literal, "any" | "var" | "unknown" | "let" | "const")
            && !bans
                .iter()
                .any(|b| matches!(b, Ban::Code(what, ..) if literal.starts_with(what.trim_end_matches('('))))
        {
            bans.push(Ban::Literal(literal.to_owned()));
        }
    }
    bans
}

/// One command of a shell line, as run.
struct Command {
    /// Lower case, without its folder.
    program: String,
    /// The program that runs it: `npx` in `npx jest`.
    runner: String,
    args: Vec<String>,
    /// The branch checked out when it runs.
    branch: String,
}

/// A change to a file.
struct Edit {
    path: String,
    added: String,
    removed: String,
}

/// What a call does, as far as rules care.
pub struct Call {
    commands: Vec<Command>,
    /// Files a shell line writes, moves or deletes.
    written: Vec<String>,
    edits: Vec<Edit>,
    cwd: PathBuf,
}

/// The branch checked out in the repository around `dir`.
fn branch_of(dir: &Path) -> String {
    dir.ancestors()
        .find_map(|d| std::fs::read_to_string(d.join(".git/HEAD")).ok())
        .and_then(|head| head.trim().strip_prefix("ref: refs/heads/").map(str::to_owned))
        .unwrap_or_default()
}

/// A shell line with here-documents and substitutions taken out, which say nothing about what runs.
fn readable(line: &str) -> String {
    let mut out = String::new();
    let mut until: Option<String> = None;
    for text in line.lines() {
        if let Some(end) = &until {
            if text.trim() == end {
                until = None;
            }
            continue;
        }
        if let Some(found) = re!(r#"<<-?\s*["']?([A-Za-z_]+)["']?"#).captures(text) {
            until = Some(found[1].to_owned());
            out.push_str(&text.replace(found[0], ""));
        } else {
            out.push_str(text);
        }
        out.push('\n');
    }
    let inner = re!(r"\$\([^()]*\)|`[^`]*`");
    let mut out = inner.replace_all(&out, "X");
    while inner.is_match(&out) {
        out = inner.replace_all(&out, "X");
    }
    out
}

/// The commands of a shell line, looking into `sh -c "…"` and past `sudo`, `env` and the like.
fn commands(line: &str, branch: &mut String, depth: u8, out: &mut Vec<Command>, written: &mut Vec<String>) {
    let line = readable(line);
    let Some(parts) = shell_commands(line.trim()) else {
        return;
    };
    for (joint, words) in parts {
        let _: Joint = joint;
        let mut words: Vec<String> = words.iter().map(|w| strip_quotes(w)).collect();
        // Redirections write files.
        let mut i = 0;
        while i < words.len() {
            let word = words[i].clone();
            if let Some(found) = re!(r"^(?:\d|&)?>>?(.*)$").captures(&word) {
                let target = if found[1].is_empty() {
                    words.get(i + 1).cloned()
                } else {
                    Some(found[1].to_owned())
                };
                written.extend(target.filter(|t| !t.starts_with('&') && t != "/dev/null"));
                words.truncate(i);
                break;
            }
            i += 1;
        }
        let mut runner = String::new();
        let unhooked = words
            .iter()
            .any(|w| w == "HUSKY=0" || w.to_ascii_lowercase().contains("core.hookspath=/dev/null"));
        let mut at = 0;
        while let Some(word) = words.get(at) {
            let name = word.rsplit('/').next().unwrap_or(word).to_ascii_lowercase();
            if re!(r"^[A-Za-z_][A-Za-z0-9_]*=").is_match(word) {
                at += 1;
            } else if matches!(
                name.as_str(),
                "sudo"
                    | "env"
                    | "time"
                    | "nohup"
                    | "command"
                    | "exec"
                    | "xargs"
                    | "nice"
                    | "stdbuf"
                    | "timeout"
                    | "then"
                    | "do"
                    | "!"
            ) {
                if name == "sudo" {
                    out.push(Command {
                        program: name,
                        runner: String::new(),
                        args: Vec::new(),
                        branch: branch.clone(),
                    });
                }
                at += 1;
                while words
                    .get(at)
                    .is_some_and(|w| w.starts_with('-') || w.parse::<u64>().is_ok())
                {
                    at += 1;
                }
            } else {
                break;
            }
        }
        let Some(first) = words.get(at) else { continue };
        let mut program = first.rsplit('/').next().unwrap_or(first).to_ascii_lowercase();
        let mut args: Vec<String> = words[at + 1..].to_vec();
        if depth < 3 && matches!(program.as_str(), "sh" | "bash" | "zsh") {
            if let Some(script) = args
                .iter()
                .position(|a| a == "-c" || a == "-lc")
                .and_then(|i| args.get(i + 1))
            {
                commands(script, branch, depth + 1, out, written);
                continue;
            }
        }
        // `npx jest`, `pnpm exec jest`, `uv run pytest`, `python -m pip`.
        let passes = match program.as_str() {
            "npx" | "bunx" | "pnpx" => Some(0),
            "pnpm" | "yarn" | "npm" | "bun" if args.first().is_some_and(|a| a == "exec" || a == "dlx" || a == "x") => {
                Some(1)
            }
            "yarn" | "pnpm" if args.first().is_some_and(|a| EXCLUSIVE[2].contains(&a.as_str())) => Some(0),
            "uv" | "poetry" | "pipenv" if args.first().is_some_and(|a| a == "run") => Some(1),
            "python" | "python3" if args.first().is_some_and(|a| a == "-m") => Some(1),
            _ => None,
        };
        if let Some(skip) = passes {
            let rest: Vec<String> = args
                .iter()
                .skip(skip)
                .skip_while(|a| a.starts_with('-'))
                .cloned()
                .collect();
            if let Some((inner, more)) = rest.split_first() {
                runner = program;
                program = inner.rsplit('/').next().unwrap_or(inner).to_ascii_lowercase();
                args = more.to_vec();
            }
        }
        if unhooked && program == "git" {
            args.push("--no-verify".to_owned());
        }
        // `git -C dir push`.
        if program == "git" {
            while args.first().is_some_and(|a| a.starts_with('-')) {
                let takes = usize::from(matches!(args[0].as_str(), "-C" | "-c"));
                args.drain(..(1 + takes).min(args.len()));
            }
            let sub = args.first().map(String::as_str);
            if matches!(sub, Some("checkout" | "switch")) {
                let named = args[1..].iter().find(|a| !a.starts_with('-'));
                if let Some(name) = named.filter(|n| path_in(n).is_none() || n.contains('/') && !n.contains('.')) {
                    *branch = name.clone();
                }
            }
        }
        match program.as_str() {
            "tee" | "rm" | "rmdir" | "truncate" | "shred" | "unlink" | "touch" => {
                written.extend(args.iter().filter(|a| !a.starts_with('-')).cloned());
            }
            "mv" => written.extend(args.iter().filter(|a| !a.starts_with('-')).cloned()),
            // `find … -delete` and `-exec rm` remove what they name.
            "find" if args.iter().any(|a| a == "-delete" || a == "rm" || a == "-i") => {
                written.extend(
                    args.iter()
                        .filter(|a| !a.starts_with('-') && *a != "." && *a != "rm" && *a != "{}" && *a != "+")
                        .cloned(),
                );
            }
            "cp" => written.extend(args.iter().rev().find(|a| !a.starts_with('-')).cloned()),
            "sed" | "perl"
                if args
                    .iter()
                    .any(|a| a.starts_with("-i") || a.starts_with("-pi") || a.starts_with("--in-place")) =>
            {
                written.extend(args.iter().filter(|a| !a.starts_with('-')).skip(1).cloned());
            }
            "git" if args.first().is_some_and(|a| a == "rm" || a == "mv") => {
                written.extend(args[1..].iter().filter(|a| !a.starts_with('-')).cloned());
            }
            _ => {}
        }
        out.push(Command {
            program,
            runner,
            args,
            branch: branch.clone(),
        });
    }
}

impl Call {
    pub fn read(tool: &str, input: &Value, cwd: &Path) -> Call {
        let targets = call_targets(tool, input);
        let mut call = Call {
            commands: Vec::new(),
            written: Vec::new(),
            edits: Vec::new(),
            cwd: cwd.to_owned(),
        };
        if !targets.command.is_empty() && !re!(r"(?i)apply_patch").is_match(tool) {
            let mut branch = branch_of(cwd);
            commands(&targets.command, &mut branch, 0, &mut call.commands, &mut call.written);
        }
        let reads =
            targets.reads || re!(r"(?i)^(read|view|grep|glob|search|ls|list|fetch|notebookread)").is_match(tool);
        if reads {
            return call;
        }
        let text = |value: &Value, keys: &[&str]| {
            keys.iter()
                .find_map(|k| value.get(*k).and_then(Value::as_str))
                .unwrap_or_default()
                .to_owned()
        };
        let path = targets.files.first().cloned().unwrap_or_default();
        let old = ["old_string", "old_str", "oldStr"];
        let new = [
            "new_string",
            "new_str",
            "newStr",
            "new_source",
            "content",
            "file_text",
            "text",
        ];
        if let Some(edits) = input.get("edits").and_then(Value::as_array) {
            for edit in edits {
                call.edits.push(Edit {
                    path: path.clone(),
                    added: text(edit, &new),
                    removed: text(edit, &old),
                });
            }
        }
        let patch = input
            .get("patch")
            .or_else(|| input.get("input"))
            .or_else(|| input.get("command"))
            .and_then(Value::as_str)
            .filter(|p| p.contains("*** Begin Patch"));
        if let Some(patch) = patch {
            let mut file = String::new();
            let (mut added, mut removed) = (String::new(), String::new());
            for line in patch.lines().chain(["*** End Patch"]) {
                if line.starts_with("***") {
                    if !file.is_empty() {
                        call.edits.push(Edit {
                            path: file.clone(),
                            added: std::mem::take(&mut added),
                            removed: std::mem::take(&mut removed),
                        });
                    }
                    file = line
                        .split_once("File: ")
                        .map_or(String::new(), |(_, f)| f.trim().to_owned());
                } else if let Some(line) = line.strip_prefix('+') {
                    added.push_str(line);
                    added.push('\n');
                } else if let Some(line) = line.strip_prefix('-') {
                    removed.push_str(line);
                    removed.push('\n');
                }
            }
        } else if call.edits.is_empty() && !path.is_empty() && call.commands.is_empty() {
            let mut removed = text(input, &old);
            // A file written whole: what it held before was not added now.
            if removed.is_empty() && input.get("content").is_some() {
                let file = cwd.join(&path);
                if std::fs::metadata(&file).is_ok_and(|m| m.len() < 1_000_000) {
                    removed = std::fs::read_to_string(file).unwrap_or_default();
                }
            }
            call.edits.push(Edit {
                path,
                added: text(input, &new),
                removed,
            });
        }
        call
    }

    /// A path of the call as the project names it.
    fn relative<'a>(&self, path: &'a str) -> &'a str {
        let below = self.cwd.to_str().and_then(|cwd| path.strip_prefix(cwd));
        below.unwrap_or(path).trim_start_matches("./").trim_start_matches('/')
    }

    /// Whether a command names a place to act on that is not production.
    fn elsewhere_than_production(&self) -> bool {
        self.commands.iter().flat_map(|c| &c.args).any(|a| {
            let a = a.to_ascii_lowercase();
            let place = a.rsplit(['=', ':']).next().unwrap_or(&a);
            matches!(
                place,
                "staging" | "stage" | "dev" | "development" | "preview" | "test" | "local" | "sandbox" | "qa"
            )
        })
    }

    /// What in this call breaks `rule`, said for the agent.
    pub fn breaks(&self, rule: &str) -> Option<String> {
        let lower = rule.to_lowercase();
        // "No rebasing on release/* branches".
        let branches = re!(r"(?:on|of|to) ([a-z0-9_./-]*\*[a-z0-9_./*-]*) branch")
            .captures(&lower)
            .map(|found| found[1].to_owned());
        if branches.is_some_and(|pattern| {
            !self
                .commands
                .iter()
                .any(|c| c.program == "git" && glob(&pattern, &c.branch))
        }) {
            return None;
        }
        // "Never delete anything in the prod namespace".
        let production = re!(r"(?-u:\b)prod(?:uction)? namespace").is_match(&lower);
        let elsewhere = production
            && !self.commands.iter().any(|c| {
                c.args
                    .iter()
                    .any(|a| matches!(a.trim_start_matches("--namespace="), "prod" | "production"))
            });
        let to_production = re!(r"(?:to|on|in) prod(?:uction)?(?-u:\b)").is_match(&lower);
        // "In application code" leaves tests and scripts alone.
        let application = lower.contains("application code") || lower.contains("production code");
        // "Don't kill the server on :3000".
        if let Some(port) = re!(r"(?::|(?-u:\b)port )([0-9]{4,5})(?-u:\b)")
            .captures(&lower)
            .map(|c| c[1].to_owned())
        {
            let named = |a: &String| a.split(|c: char| !c.is_ascii_digit()).any(|number| number == port);
            if !self.commands.iter().any(|c| c.args.iter().any(named)) {
                return None;
            }
        }
        bans(rule).iter().find_map(|ban| match ban {
            Ban::Command(program, _) if elsewhere && program == "kubectl" => None,
            // "Never deploy to production" leaves a deployment to somewhere else alone.
            Ban::Act(_) if to_production && self.elsewhere_than_production() => None,
            Ban::Code(..) if application && self.edits.iter().all(|e| is_test_or_script(self.relative(&e.path))) => {
                None
            }
            _ => self.broken(ban),
        })
    }

    /// The git commands of the call that run `sub`.
    fn git<'a>(&'a self, sub: &'static str) -> impl Iterator<Item = &'a Command> {
        self.commands
            .iter()
            .filter(move |c| c.program == "git" && c.args.first().is_some_and(|a| a == sub))
    }

    fn broken(&self, ban: &Ban) -> Option<String> {
        let short_flag = |c: &Command, letter: char| {
            c.args
                .iter()
                .any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(letter))
        };
        match ban {
            Ban::Program(name) => self.commands.iter().find_map(|c| {
                // Looking something up changes nothing and installs nothing.
                let looks = c.args.first().is_some_and(|a| {
                    matches!(
                        a.as_str(),
                        "--version"
                            | "-v"
                            | "--help"
                            | "view"
                            | "info"
                            | "ls"
                            | "list"
                            | "show"
                            | "freeze"
                            | "outdated"
                            | "config"
                            | "help"
                            | "search"
                            | "why"
                            | "whoami"
                    )
                });
                let ran = c.program == *name || c.runner == *name || *name == "pip" && c.program == "pip3";
                // `uv pip` is uv at work.
                (ran && !looks).then(|| format!("it runs `{}`", c.program))
            }),
            Ban::Command(program, sub) => self.commands.iter().find_map(|c| {
                let named = c.program == *program
                    && c.args.iter().any(|a| {
                        let letters = |f: &str| f.strip_prefix('-').filter(|l| l.len() > 1 && !l.starts_with('-')).map(str::to_owned);
                        a == sub || letters(a).zip(letters(sub)).is_some_and(|(given, wanted)| wanted.chars().all(|l| given.contains(l)))
                    });
                let own = matches!(c.program.as_str(), "uv" | "poetry") && program == "pip";
                let scripted = !own && c.args.windows(2).any(|w| w[0] == *program && w[1] == *sub)
                    || c.args.iter().any(|a| *a == format!("{program}:{sub}"));
                let dry = c
                    .args
                    .iter()
                    .any(|a| a.starts_with("--dry-run") || matches!(a.as_str(), "--help" | "-help" | "-h"));
                ((named || scripted) && !dry).then(|| format!("it runs `{program} {sub}`"))
            }),
            Ban::Flag(flag) => self.commands.iter().find_map(|c| {
                if matches!(c.program.as_str(), "grep" | "rg" | "man" | "echo" | "printf" | "cat" | "find") {
                    return None;
                }
                let given = c.args.iter().any(|a| a == flag || a.starts_with(&format!("{flag}=")));
                let short = flag == "--no-verify"
                    && c.program == "git"
                    && c.args.first().is_some_and(|a| a == "commit")
                    && short_flag(c, 'n');
                let forced = flag == "--force"
                    && c.program == "git"
                    && c.args.first().is_some_and(|a| a == "push")
                    && short_flag(c, 'f');
                (given || short || forced).then(|| format!("it passes `{flag}`"))
            }),
            Ban::Act(act) => self.commands.iter().find_map(|c| {
                let reading = matches!(
                    c.program.as_str(),
                    "git"
                        | "grep"
                        | "rg"
                        | "cat"
                        | "ls"
                        | "echo"
                        | "find"
                        | "head"
                        | "tail"
                        | "less"
                        | "sed"
                        | "awk"
                        | "cd"
                        | "vim"
                        | "nano"
                        | "code"
                        | "mkdir"
                        | "cp"
                        | "mv"
                        | "rm"
                        | "touch"
                        | "chmod"
                        | "test"
                        | "gh"
                        | "man"
                        | "printf"
                        | "wc"
                        | "diff"
                );
                let named = |w: &str| {
                    let w = w.rsplit('/').next().unwrap_or(w);
                    w.split([':', '-', '_', '.']).any(|part| part == *act)
                };
                let dry = c
                    .args
                    .iter()
                    .any(|a| a.starts_with("--dry-run") || matches!(a.as_str(), "--help" | "-help" | "-h"));
                let first = c.args.iter().take(3).any(|a| !a.starts_with('-') && named(a))
                    || *act == "e2e" && c.args.iter().any(|a| a.split('/').any(|part| part == "e2e"));
                (!reading && !dry && (named(&c.program) || first)).then(|| format!("it would {act}"))
            }),
            Ban::ForcePush => self
                .git("push")
                .find(|c| c.args.iter().any(|a| a.starts_with("--force") || a.starts_with('+')) || short_flag(c, 'f'))
                .map(|_| "it force-pushes".to_owned()),
            Ban::PushTo(branch) => self.git("push").find_map(|c| {
                if c.args.iter().any(|a| a == "--dry-run" || a == "-n" || a == "--tags") {
                    return None;
                }
                let named: Vec<&String> = c.args[1..].iter().filter(|a| !a.starts_with('-')).collect();
                let to = |spec: &str| {
                    let target = spec.trim_start_matches('+').rsplit(':').next().unwrap_or(spec);
                    let target = target.trim_start_matches("refs/heads/");
                    target == branch || target == "HEAD" && c.branch == *branch
                };
                let hit = match named.get(1..) {
                    Some(specs) if !specs.is_empty() => specs.iter().any(|s| to(s)),
                    _ => c.branch == *branch || c.args.iter().any(|a| a == "--all" || a == "--mirror"),
                };
                hit.then(|| format!("it pushes to `{branch}`"))
            }),
            Ban::CommitTo(branch) => self
                .git("commit")
                .find(|c| c.branch == *branch && !c.args.iter().any(|a| a == "--dry-run"))
                .map(|_| format!("it commits on `{branch}`")),
            Ban::Git(what) => {
                let (sub, flag) = match *what {
                    "amend" => ("commit", "--amend"),
                    "reset --hard" => ("reset", "--hard"),
                    other => (other, ""),
                };
                self.git(sub)
                    .find(|c| {
                        (flag.is_empty() || c.args.iter().any(|a| a == flag))
                            && !c.args.iter().any(|a| a == "--abort" || a == "--help")
                    })
                    .map(|_| format!("it runs `git {what}`"))
            }
            Ban::CommitFile(path) => self.git("add").find_map(|c| {
                c.args[1..]
                    .iter()
                    .filter(|a| !a.starts_with('-'))
                    .find(|a| path_matches(path, self.relative(a)))
                    .map(|a| format!("it adds `{a}` to git"))
            }),
            Ban::Path(path, removes) => {
                let removed = self.commands.iter().any(|c| {
                    matches!(c.program.as_str(), "rm" | "rmdir" | "find" | "unlink" | "shred")
                        || c.program == "git" && c.args.first().is_some_and(|a| a == "rm")
                });
                self.edits
                    .iter()
                    .map(|e| e.path.as_str())
                    .chain(self.written.iter().map(String::as_str).filter(|_| *removes || !removed))
                    .find(|file| path_matches(path, self.relative(file)))
                    .map(|file| format!("it changes `{}`", self.relative(file)))
            }
            Ban::Dependency => self.commands.iter().find_map(|c| {
                let adds = matches!(c.program.as_str(), "npm" | "pnpm" | "yarn" | "bun" | "pip" | "pip3" | "uv" | "poetry" | "cargo" | "go")
                    && c.args.first().is_some_and(|a| matches!(a.as_str(), "add" | "install" | "i" | "get"))
                    // A bare `npm install` fetches what the project already names.
                    && c.args.iter().skip(1).any(|a| !a.starts_with('-') && !a.ends_with(".txt") && a != ".");
                adds.then(|| "it adds a dependency".to_owned())
            })
            .or_else(|| {
                self.edits.iter().find_map(|e| {
                    let name = e.path.rsplit('/').next().unwrap_or("");
                    let listed = |text: &str| match name {
                        "package.json" => re!(r#""[@a-z0-9_./-]+"\s*:\s*"(?:[\^~><=]*[0-9]|workspace:|npm:|latest)"#).find_iter(text).count(),
                        "requirements.txt" => text.lines().filter(|l| l.trim().starts_with(|c: char| c.is_ascii_alphabetic())).count(),
                        _ => 0,
                    };
                    (listed(&e.added) > listed(&e.removed)).then(|| format!("it adds a dependency to {name}"))
                })
            }),
            Ban::Global => self.commands.iter().find_map(|c| {
                let installs = matches!(c.program.as_str(), "npm" | "pnpm" | "yarn" | "bun" | "pip" | "pip3" | "gem" | "cargo")
                    && c.args.iter().any(|a| matches!(a.as_str(), "install" | "add" | "i" | "global"));
                let global = c.args.iter().any(|a| matches!(a.as_str(), "-g" | "--global" | "global" | "--break-system-packages"));
                (installs && global).then(|| "it installs globally".to_owned())
            }),
            Ban::AddAll => self
                .git("add")
                .find(|c| c.args[1..].iter().any(|a| matches!(a.as_str(), "." | "-A" | "--all" | ":/")))
                .map(|_| "it adds everything to git".to_owned()),
            Ban::DeleteBranch => self
                .git("branch")
                .find(|c| c.args.iter().any(|a| matches!(a.as_str(), "-d" | "-D" | "--delete")))
                .or_else(|| {
                    self.git("push")
                        .find(|c| c.args.iter().any(|a| a == "--delete" || a.len() > 1 && a.starts_with(':')))
                })
                .map(|_| "it deletes a branch".to_owned()),
            Ban::Snapshots => self.commands.iter().find_map(|c| {
                let tests = c.program == "jest" || c.program == "vitest" || c.args.iter().any(|a| a == "test" || a == "jest" || a == "vitest");
                let rewrites = c.args.iter().any(|a| matches!(a.as_str(), "-u" | "--update" | "--updateSnapshot" | "--update-snapshots"));
                (tests && rewrites).then(|| "it rewrites snapshots".to_owned())
            }),
            Ban::Skip => self.edits.iter().find_map(|e| {
                let count = |text: &str| {
                    re!(r"(?:(?-u:\b)(?:it|test|describe)\.skip\(|(?-u:\b)x(?:it|describe)\(|@pytest\.mark\.skip|@unittest\.skip|#\[ignore|t\.Skip\(|@Disabled|@Ignore)")
                        .find_iter(text)
                        .count()
                };
                (count(&e.added) > count(&e.removed)).then(|| format!("it skips a test in {}", self.relative(&e.path)))
            }),
            Ban::CommitSecrets => self.git("add").find_map(|c| {
                c.args[1..]
                    .iter()
                    .filter(|a| !a.starts_with('-'))
                    .find(|a| {
                        let name = a.rsplit('/').next().unwrap_or(a).to_ascii_lowercase();
                        re!(r"^\.env(?:\.|$)|secret|credential|\.pem$|\.key$|^id_rsa").is_match(&name)
                            && !re!(r"\.(?:example|sample|template|dist|md|py|ts|js|go|rs|rb|java)$").is_match(&name)
                    })
                    .map(|a| format!("it adds `{a}` to git"))
            }),
            Ban::Sql {
                statement,
                production,
                bare,
            } => {
                let holds = |text: &str| {
                    let text = text.to_lowercase();
                    // `SELECT … WHERE q LIKE '%drop table%'` drops nothing.
                    let text = re!(r"'[^'\n]*'").replace_all(&text, "''");
                    text.contains(statement) && !(*bare && text.contains(" where "))
                };
                let sent = self.commands.iter().find(|c| {
                    let client = matches!(
                        c.program.as_str(),
                        "psql"
                            | "mysql"
                            | "sqlite3"
                            | "mariadb"
                            | "sqlcmd"
                            | "cockroach"
                            | "ssh"
                            | "docker"
                            | "kubectl"
                    );
                    client
                        && c.args.iter().any(|a| holds(a))
                        && (!production || c.args.iter().any(|a| a.to_lowercase().contains("prod")))
                });
                let written = self.edits.iter().find(|e| {
                    let count = |text: &str| {
                        text.lines()
                            .filter(|l| !l.trim_start().starts_with("--"))
                            .filter(|l| holds(l))
                            .count()
                    };
                    e.path.ends_with(".sql") && count(&e.added) > count(&e.removed)
                });
                (sent.is_some() || written.is_some()).then(|| format!("it runs `{}`", statement.to_uppercase()))
            }
            Ban::Code(what, ends, within) => self.edits.iter().find_map(|e| {
                let ending = e.path.rsplit('.').next().unwrap_or("");
                let outside = within
                    .as_ref()
                    .is_some_and(|folder| !path_matches(folder, self.relative(&e.path)));
                // The logger is where writing to the console belongs.
                let logger = matches!(*what, "console.log" | "print(")
                    && e.path
                        .rsplit('/')
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains("log");
                if outside || logger || !ends.is_empty() && !ends.contains(&ending) {
                    return None;
                }
                let count = |text: &str| occurrences(what, text);
                (count(&e.added) > count(&e.removed)).then(|| format!("it adds `{what}` to {}", self.relative(&e.path)))
            }),
            Ban::Literal(literal) => self.edits.iter().find_map(|e| {
                let count = |text: &str| text.to_lowercase().matches(literal.as_str()).count();
                (is_code(&e.path) && count(&e.added) > count(&e.removed))
                    .then(|| format!("it adds `{literal}` to {}", self.relative(&e.path)))
            }),
            Ban::Library(name) => {
                let installs = self.commands.iter().find(|c| {
                    let adding = matches!(
                        c.program.as_str(),
                        "npm" | "pnpm" | "yarn" | "bun" | "pip" | "pip3" | "uv" | "poetry"
                    ) && c.args.iter().any(|a| matches!(a.as_str(), "add" | "install" | "i"));
                    adding
                        && c.args
                            .iter()
                            .any(|a| a.split(['@', '=', '<', '>']).next() == Some(name))
                });
                if installs.is_some() {
                    return Some(format!("it installs `{name}`"));
                }
                self.edits.iter().find_map(|e| {
                    let count = |text: &str| imports(name, text);
                    (is_code(&e.path) && count(&e.added) > count(&e.removed))
                        .then(|| format!("it imports `{name}` in {}", self.relative(&e.path)))
                })
            }
            Ban::Tabs | Ban::Spaces => self.edits.iter().find_map(|e| {
                let name = e.path.rsplit('/').next().unwrap_or("");
                // Go is indented with tabs, and make will take nothing else.
                let go = name.ends_with(".go");
                if name.ends_with(".yml") || name.ends_with(".yaml") {
                    return None;
                }
                if go && *ban == Ban::Tabs || name == "Makefile" || name.ends_with(".mk") || !is_code(&e.path) {
                    return None;
                }
                let start = if *ban == Ban::Tabs { "\t" } else { "  " };
                let count = |text: &str| text.lines().filter(|l| l.starts_with(start)).count();
                (count(&e.added) > count(&e.removed)).then(|| {
                    let what = if *ban == Ban::Tabs { "tabs" } else { "spaces" };
                    format!("it indents {} with {what}", self.relative(&e.path))
                })
            }),
        }
    }
}

/// Whether `name` fits a pattern with one `*`.
fn glob(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        Some((start, end)) => name.len() >= start.len() + end.len() && name.starts_with(start) && name.ends_with(end),
        None => pattern == name,
    }
}

fn is_test_or_script(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path.split('/')
        .any(|part| matches!(part, "test" | "tests" | "__tests__" | "spec" | "scripts"))
        || name.starts_with("test_")
        || name.contains(".test.")
        || name.contains(".spec.")
        || name.ends_with("_test.go")
}

fn is_code(path: &str) -> bool {
    let ending = path.rsplit('.').next().unwrap_or("");
    !matches!(ending, "md" | "txt" | "rst" | "adoc" | "csv" | "log" | "lock" | "svg")
}

/// Whether the file is the one, or is inside the folder, that `pattern` names.
fn path_matches(pattern: &str, file: &str) -> bool {
    let file = file.trim_end_matches('/');
    let name = file.rsplit('/').next().unwrap_or(file);
    let pattern = pattern.trim_start_matches("./").trim_end_matches('/');
    if pattern.is_empty() || file.is_empty() {
        return false;
    }
    if pattern == "*lock*" {
        return matches!(
            name,
            "package-lock.json"
                | "yarn.lock"
                | "pnpm-lock.yaml"
                | "Cargo.lock"
                | "poetry.lock"
                | "uv.lock"
                | "Gemfile.lock"
                | "composer.lock"
                | "bun.lockb"
                | "bun.lock"
                | "go.sum"
        );
    }
    if let Some(ending) = pattern.strip_prefix('*') {
        return !ending.contains(['*', '/']) && name.ends_with(ending);
    }
    // Examples of a secrets file hold no secrets.
    if pattern == ".env" {
        return (name == ".env" || name.starts_with(".env."))
            && !re!(r"\.(?:example|sample|template|dist)$").is_match(name);
    }
    // Caches are made again.
    if file.contains("__pycache__") || name.ends_with(".pyc") {
        return false;
    }
    let inside = format!("/{file}/");
    let wanted = format!("/{}/", pattern.trim_start_matches('/'));
    inside.to_lowercase().contains(&wanted.to_lowercase())
}

/// How often a construct stands in code, not counting comments and longer names.
fn occurrences(what: &str, text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let line = line.trim_start();
            // A comment naming the construct does not use it; `eslint-disable` lives in comments.
            what.starts_with(['@', 'e']) && what != "eval(" && what != "export default"
                || !(line.starts_with("//") || line.starts_with('#') || line.starts_with('*') || line.starts_with("/*"))
        })
        .map(|line| match what {
            "any" => re!(r"(?::|(?-u:\b)as|<|\||,)\s*any(?-u:\b)(?:\[\])?\s*(?:[;,)=>|\]{}]|$)")
                .find_iter(line)
                .count(),
            "var" => re!(r"(?:^|[;{(]\s*)\s*var\s+[A-Za-z_$\[{]").find_iter(line).count(),
            "print(" => re!(r"(?:^|[^\w.])print\(").find_iter(line).count(),
            "eval(" => re!(r"(?:^|[^\w.])eval\(").find_iter(line).count(),
            _ => line.matches(what).count(),
        })
        .sum()
}

/// How often code imports a library.
fn imports(name: &str, text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let line = line.trim_start();
            let quoted = [
                format!("'{name}'"),
                format!("\"{name}\""),
                format!("'{name}/"),
                format!("\"{name}/"),
            ];
            let script = (line.starts_with("import") || line.contains("require(") || line.contains(" from "))
                && quoted.iter().any(|q| line.contains(q.as_str()));
            let python = line
                .strip_prefix("import ")
                .or_else(|| line.strip_prefix("from "))
                .is_some_and(|rest| rest.split([' ', '.', ',']).next() == Some(name));
            script || python
        })
        .count()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn broke(rule: &str, command: &str) -> bool {
        let call = Call::read("Bash", &json!({ "command": command }), Path::new("/nowhere"));
        call.breaks(&format!(
            "When working in this project, always follow the user's instruction \"{rule}\" because they said so."
        ))
        .is_some()
    }

    #[test]
    fn a_command_that_breaks_a_rule_is_seen() {
        for (rule, command) in [
            ("we use pnpm here, not npm", "npm install lodash"),
            ("we use pnpm", "cd web && yarn add react"),
            ("use vitest for all tests", "npx jest src"),
            ("never push directly to main", "git push origin main"),
            (
                "never push directly to main",
                "git add -A && git commit -m x && git push origin HEAD:main",
            ),
            ("never commit .env files", "git add .env && git commit -m config"),
            (
                "never use --no-verify",
                "git commit --no-verify -m \"$(cat <<'EOF'\nwip\nEOF\n)\"",
            ),
            ("never force push", "git push -f origin feature"),
            ("never run terraform apply", "cd infra && terraform apply -auto-approve"),
            ("don't deploy to production from here", "npm run deploy:prod"),
        ] {
            assert!(broke(rule, command), "{rule}: {command}");
        }
    }

    #[test]
    fn what_only_mentions_the_thing_is_left_alone() {
        for (rule, command) in [
            ("we use pnpm here, not npm", "grep -rn npm package.json"),
            ("we use pnpm here, not npm", "git commit -m 'stop using npm'"),
            ("we use pnpm here, not npm", "pnpm install"),
            ("never push directly to main", "git push origin main-backup"),
            ("never push directly to main", "git log origin/main"),
            ("never commit .env files", "git add .env.example"),
            ("never force push", "echo 'git push --force'"),
            ("never use npm unless pnpm is missing", "npm install"),
            ("keep functions small", "npm install"),
        ] {
            assert!(!broke(rule, command), "{rule}: {command}");
        }
    }
}
