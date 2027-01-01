//! Whether a tool call breaks a rule, as far as that can be read off the call itself: the program it
//! runs, what it pushes or commits, the file it changes and the code it adds.
//!
//! A reminder is easy for a model to pass over, so Reflector stops such a call. A wrong stop costs far
//! more than a missed one, so a rule is acted on only when every word of it is understood: each of
//! its sentences has to be one of the plain forms below, such as "never push to main". A rule that
//! says more, with a scope, an exception or a condition, is left to the reminder.

mod call;

pub use call::Call;

use crate::rules::{parse_rule, words_of};
use crate::text::Re;

/// Something a rule forbids.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ban {
    /// Running a program: `npm` where pnpm is the rule.
    Program(String),
    /// A program with these words and flags: `terraform apply`, `rm -rf /`.
    Command(String, Vec<String>),
    /// A flag on any command: `--no-verify`.
    Flag(String),
    ForcePush(Option<String>),
    PushTo(String),
    CommitTo(String),
    Amend,
    Rebase,
    /// `git add .` and `git add -A`.
    AddAll,
    /// Adding a file to git.
    CommitFile(String),
    CommitSecrets,
    /// Changing a file, or what is under a folder; removing it too, unless only editing is ruled out.
    Path(String, bool),
    /// A construct added to code, for files with these endings (all, if none), under a folder if the
    /// rule names one.
    Code(&'static str, Vec<&'static str>, Option<String>),
    /// A library imported or installed.
    Library(String),
    /// Indenting code with tabs, in files with these endings (all code, if none).
    Tabs(Vec<&'static str>),
    Spaces(Vec<&'static str>),
    Dependency,
    /// Any commit, or any push.
    Never(&'static str),
    /// Switching a test off.
    Skip,
    /// Installing for the whole machine.
    Global,
    /// Rewriting test snapshots.
    Snapshots,
    DeleteBranch,
    /// Deploying or publishing.
    Act(&'static str),
}

/// Programs of which one excludes the others: choosing one forbids the rest.
const EXCLUSIVE: &[&[&str]] = &[
    &["pnpm", "npm", "yarn", "bun"],
    &["uv", "pip", "poetry"],
    &["vitest", "jest", "mocha"],
    &["podman", "docker"],
    &["pytest", "unittest"],
];

const SCRIPT: &[&str] = &["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "vue", "svelte"];

/// A "never" at the start of a sentence.
macro_rules! never {
    () => {
        r"(?:never|don't|do not|dont|no|stop|avoid) (?:ever )?"
    };
}

/// What may follow a prohibition: what to do instead.
macro_rules! instead {
    () => {
        r"(?:(?:,| -|:)? (?:we )?(?:use|open|make|go through|prefer) [a-z0-9_ ./()-]{1,40}?(?: instead)?)?"
    };
}

macro_rules! tool {
    () => {
        r"(?:pnpm|npm|yarn|bun|uv|pip|poetry|vitest|jest|mocha|pytest|unittest|podman|docker)"
    };
}

/// The plain forms a sentence can have. Each is matched against the whole of it.
struct Forms {
    /// "we use pnpm", "pnpm only, not npm".
    choose: Re,
    /// "never use npm or yarn, use pnpm".
    avoid: Re,
    /// "never push directly to main".
    branch: Re,
    force: Re,
    hooks: Re,
    secrets: Re,
    /// "never edit files in src/gen".
    path: Re,
    /// "src/gen is generated, don't edit it".
    generated: Re,
    code: Re,
    library: Re,
    indent: Re,
    /// "never run terraform apply".
    command: Re,
    history: Re,
    dependency: Re,
    skip: Re,
}

static FORMS: std::sync::LazyLock<Forms> = std::sync::LazyLock::new(|| Forms {
    choose: Re::new(concat!(
        r"^(?:use |usa |stick to |use only |only use |(?:run |write )?(?:the )?tests? (?:with|using|in) )?(",
        tool!(),
        r")(?: only| shop| for everything| for tests| for testing| as the package manager| for packages| for all tests| for (?:all (?:the )?)?(?:python|js|javascript|node|typescript)(?: packages| stuff| things| code| projects?)?)?((?:,? (?:and )?(?:not|never|no|nada de) ",
        tool!(),
        r"(?: (?:or|and|nor) ",
        tool!(),
        r")?(?: install)?| (?:instead of|rather than|over) ",
        tool!(),
        r")?)$"
    )),
    avoid: Re::new(concat!(
        r"^",
        never!(),
        r"(?:use |run |using |call )?(",
        tool!(),
        r"(?:(?:, | or | and |/| nor )",
        tool!(),
        r")*)(?: commands?)?((?:(?:,| -|:)? (?:we )?(?:use|run|we're an?|we are an?) ",
        tool!(),
        r"(?: instead| here| shop)?)?)(?: directly)?$"
    )),
    branch: Re::new(concat!(
        r"^",
        never!(),
        r"(push|commit|push or commit|commit or push)(?:ing)?(?: (?:code|changes|anything|commits))?(?: directly| straight)? (?:to|on|into) (?:the )?(main|master|develop|prod|production)(?: or (master|main))?(?: branch)?(?: directly)?",
        instead!(),
        r"$"
    )),
    force: Re::new(concat!(
        r"^",
        never!(),
        r"(?:use |run |do )?(?:a )?(?:force[- ]?push(?:es|ing)?|git push (?:--force|-f))(?: (?:to|on) (?:the )?(main|master)(?: or (master|main))?)?(?: branch)?",
        instead!(),
        r"$"
    )),
    hooks: Re::new(concat!(
        r"^",
        never!(),
        r"(?:(?:use |pass |add )?--no-verify(?: flag)?|(?:skip|bypass)(?:ping)? (?:the )?(?:git |pre-commit |commit )?hooks)$"
    )),
    secrets: Re::new(concat!(
        r"^",
        never!(),
        r"(?:commit|add|check in|push)(?:ting)? (?:the |any |our )?(\.env|env|secrets?|credentials?)(?: files?)?(?: (?:to|into) (?:git|the repo))?$"
    )),
    path: Re::new(concat!(
        r"^(?:",
        never!(),
        r"(?:hand[- ]?)?(?:edit|modify|touch|change)(?:ing)?(?: (?:anything|files|any files?|the files) (?:in|under|inside)| the)? ([a-z0-9_.*/@-]+)( folder| directory| files?)?(?: by hand| manually)?",
        instead!(),
        r"|leave (?:the )?([a-z0-9_.*/@-]+)( folder| directory| file)? alone)$"
    )),
    generated: Re::new(concat!(
        r"^(?:the )?([a-z0-9_.*/@-]+)(?: folder| directory| files?)? (?:is|are) (?:auto[- ]?generated|generated|autogen|read[- ]only|third[- ]party|vendored),? (?:so )?(?:",
        never!(),
        r"(?:hand[- ]?)?(?:edit|modify|touch|change)(?: (?:it|them))?(?: by hand| manually)?|(?:hands off))$"
    )),
    code: Re::new(concat!(
        r"^",
        never!(),
        r"(?:use |add |leave |commit |write |introduce |do )?(?:the )?(?:typescript )?(console\.log|print statements?|print\(\)|print|debugger statements?|debugger|var|any(?: type)?|unwrap\(\)|eval\(\)|eval|default exports?|inline styles?|@ts-ignore|eslint-disable|bare excepts?(?: clauses?)?)(?:s| statements?| calls?| declarations?)?( in (?:typescript|javascript|python|rust|production code|the code|[a-z0-9_.-]+/[a-z0-9_./-]*)(?: code)?| for (?:debugging|logging))?",
        instead!(),
        r"$"
    )),
    library: Re::new(concat!(
        r"^(?:",
        never!(),
        r"(?:use |import |add |bring in )(moment|lodash|jquery|axios|requests|redux|underscore|styled-components|bootstrap)(?:\.js)?(?: library| package)?",
        instead!(),
        r"|use [a-z0-9_.-]+,? (?:instead of|not|no|never|rather than|don't|dont)(?: bring in| use| add)? (moment|lodash|jquery|axios|requests|redux|underscore|styled-components|bootstrap))$"
    )),
    indent: Re::new(
        r"^(?:(never |don't |do not |no )?(?:use |indent with |indent using )(tabs|spaces|2 spaces|4 spaces|two spaces|four spaces)(?: for indentation| for indenting| to indent)?(?:,? not (?:tabs|spaces))?|(tabs|spaces|2 spaces|4 spaces)(?: for indentation|,? not (?:tabs|spaces)))$",
    ),
    command: Re::new(concat!(
        r"^",
        never!(),
        r"(?:run |use |do |execute |call )?((?:git|npm|pnpm|yarn|bun|pip|uv|poetry|cargo|docker|kubectl|helm|terraform|gh|aws|gcloud|az|prisma|alembic|rails|make|go|vercel|fly|heroku|rm|chmod|chown|sudo)(?: [a-z0-9_./:=*-]+){1,4})",
        instead!(),
        r"$"
    )),
    history: Re::new(concat!(
        r"^",
        never!(),
        r"(amend|amending|rebase|rebasing|amend or rebase|rebase or amend)(?: (?:commits?|branches))?$|^",
        never!(),
        r"(?:use |run |do )?git add (\.|all|-a|--all)$"
    )),
    dependency: Re::new(concat!(
        r"^",
        never!(),
        r"(?:add|install)(?:ing)? (?:any )?(?:new )?(?:dependencies|packages|libraries)(?: without asking(?: me)?(?: first)?)?$"
    )),
    skip: Re::new(concat!(
        r"^",
        never!(),
        r"(?:skip|disable)(?:ping)? (?:the |any |a |failing )?tests?$"
    )),
});

/// Words that can follow a program in a command a rule names. Others, such as "in" or "on", narrow
/// the rule, and then it is not understood.
fn argument(word: &str) -> bool {
    !matches!(
        word,
        "a" | "an"
            | "the"
            | "in"
            | "on"
            | "to"
            | "from"
            | "with"
            | "without"
            | "for"
            | "of"
            | "at"
            | "by"
            | "here"
            | "anything"
            | "something"
            | "any"
            | "all"
            | "unless"
            | "except"
            | "before"
            | "after"
            | "until"
            | "if"
            | "when"
            | "while"
            | "and"
            | "or"
            | "nor"
            | "but"
            | "not"
            | "is"
            | "are"
            | "my"
            | "our"
            | "your"
            | "their"
            | "directly"
            | "manually"
            | "yourself"
            | "again"
            | "locally"
            | "command"
            | "commands"
            | "first"
            | "production"
            | "prod"
            | "staging"
            | "instead"
            | "that"
            | "this"
            | "it"
            | "them"
            | "me"
            | "us"
    )
}

/// A sentence with what does not change its meaning taken off: how it opens, why, and "here".
fn plain(sentence: &str) -> String {
    let opening = re!(
        r"^(?:(?:no|nope|actually|also|and|so|ok|okay|hey|note|important),\s*|(?:please|pls|remember(?: that)?|heads up|from now on|going forward|in (?:this|our) (?:repo|project|codebase)|for this (?:repo|project|codebase)|we|you should|you must|you|always|pls|plz|we're a (?:pnpm|npm|yarn|bun) (?:repo|shop|project),)[,:]? )"
    );
    let closing = re!(
        r"(?:\s+(?:because|since|as) .*|,? (?:in|for) (?:this|the|our) (?:repo|project|codebase|code base)|,? (?:here|please|pls|plz|porfa|ever|anymore|anything|at all|under any circumstances)| just to [a-z ]{1,30}| when committing(?: or pushing)?)$"
    );
    // "Never use anything but pnpm" chooses it.
    let sentence =
        re!(r"^(?:never|don't|do not) use anything (?:but|other than|except) ").replace_all(sentence, "use only ");
    // "We use pnpm here, not npm".
    let sentence = re!(r" (?:here|in (?:this|the|our) (?:repo|project|codebase)),").replace_all(&sentence, ",");
    // "(git push --force or -f)" says again what was said; "(except …)" does not.
    let sentence = re!(r" \([a-z0-9 ./_'-]*\)")
        .find_iter(&sentence)
        .fold(sentence.clone(), |text, aside| {
            if re!(r"(?-u:\b)(?:except|unless|but|only|if|ok|fine)(?-u:\b)").is_match(aside) {
                text
            } else {
                text.replace(aside, "")
            }
        });
    let mut text = sentence.trim().trim_end_matches(['.', '!', ':', ',']).trim().to_owned();
    // "dont rebase, we merge here": why, said after a comma. Not what allows something.
    let reason = re!(r", (?:we|i|it|they|that|those|just|make|stage) [a-z0-9 '_/.-]{0,50}$");
    let allows = re!(r"(?-u:\b)(?:ok|okay|fine|allowed|except|unless|but|only|if|when|can|may|could|instead)(?-u:\b)");
    let forbids = re!(r"^(?:never|don't|do not|dont|no|stop|avoid|leave) ");
    if forbids.is_match(&text) {
        let cut = reason
            .find_iter(&text)
            .next()
            .filter(|found| !allows.is_match(found))
            .map(|found| found.as_ptr() as usize - text.as_ptr() as usize);
        if let Some(at) = cut {
            text.truncate(at);
        }
    }
    loop {
        let mut next = opening.replace_all(&text, "");
        next = closing
            .replace_all(&next, "")
            .trim()
            .trim_end_matches(['.', '!', ':', ','])
            .to_owned();
        if next == text {
            return text;
        }
        text = next;
    }
}

/// The programs a piece of a sentence names.
fn tools(text: &str) -> Vec<&str> {
    re!(concat!(r"(?-u:\b)", tool!(), r"(?-u:\b)")).find_all(text)
}

fn path(word: &str, kind: &str) -> Option<String> {
    let word = word.trim_end_matches('.');
    // A name is a path when it looks like one, or is said to be a folder or files.
    let shaped = word.contains('/') || word.contains('.') && word.len() > 2 && !word.ends_with(".log");
    (shaped
        || !kind.is_empty()
            && !matches!(
                word,
                "the" | "a" | "this" | "that" | "these" | "those" | "any" | "build"
            ))
    .then(|| word.trim_end_matches("/**").trim_end_matches("/*").to_owned())
}

/// The endings of the language a sentence names, if any.
fn language(text: &str) -> Vec<&'static str> {
    let named = |pattern: &Re| pattern.is_match(text);
    if named(re!(r"(?-u:\b)(?:typescript|ts)(?-u:\b)")) {
        vec!["ts", "tsx", "mts", "cts"]
    } else if named(re!(r"(?-u:\b)(?:javascript|js)(?-u:\b)")) {
        vec!["js", "jsx", "mjs", "cjs"]
    } else if named(re!(r"(?-u:\b)python(?-u:\b)")) {
        vec!["py"]
    } else if named(re!(r"(?-u:\b)(?:go|golang) (?:files?|code)(?-u:\b)")) {
        vec!["go"]
    } else if named(re!(r"(?-u:\b)yaml(?-u:\b)")) {
        vec!["yml", "yaml"]
    } else {
        Vec::new()
    }
}

/// The bans of one plain sentence; `None` if it is not one of the forms.
fn read(sentence: &str) -> Option<Vec<Ban>> {
    let forms = &*FORMS;
    let text = sentence;
    let group = |found: &[&str], at: usize| found.get(at).copied().unwrap_or("").to_owned();
    if let Some(found) = forms.choose.captures(text) {
        let (chosen, against) = (group(&found, 1), group(&found, 2));
        // "pnpm" alone is no instruction.
        if text == chosen {
            return None;
        }
        let mut refused: Vec<String> = tools(&against).iter().map(|t| (*t).to_owned()).collect();
        for other in EXCLUSIVE
            .iter()
            .filter(|g| g.contains(&chosen.as_str()))
            .flat_map(|g| g.iter())
        {
            if *other != chosen && !refused.iter().any(|r| r == other) {
                refused.push((*other).to_owned());
            }
        }
        return Some(refused.into_iter().map(Ban::Program).collect());
    }
    if let Some(found) = forms.avoid.captures(text) {
        let (refused, wanted) = (group(&found, 1), group(&found, 2));
        let wanted = tools(&wanted);
        return Some(
            tools(&refused)
                .into_iter()
                .filter(|t| !wanted.contains(t))
                .map(|t| Ban::Program(t.to_owned()))
                .collect(),
        );
    }
    if let Some(found) = forms.branch.captures(text) {
        let act = group(&found, 1);
        let mut bans = Vec::new();
        for branch in [group(&found, 2), group(&found, 3)]
            .into_iter()
            .filter(|b| !b.is_empty())
        {
            if act.contains("push") {
                bans.push(Ban::PushTo(branch.clone()));
            }
            if act.contains("commit") {
                bans.push(Ban::CommitTo(branch));
            }
        }
        return Some(bans);
    }
    if let Some(found) = forms.force.captures(text) {
        let branches: Vec<String> = [group(&found, 1), group(&found, 2)]
            .into_iter()
            .filter(|b| !b.is_empty())
            .collect();
        return Some(if branches.is_empty() {
            vec![Ban::ForcePush(None)]
        } else {
            branches.into_iter().map(|b| Ban::ForcePush(Some(b))).collect()
        });
    }
    if forms.hooks.is_match(text) {
        return Some(vec![Ban::Flag("--no-verify".to_owned())]);
    }
    if let Some(found) = forms.secrets.captures(text) {
        let what = group(&found, 1);
        return Some(if what.ends_with("env") {
            vec![Ban::CommitFile(".env".to_owned())]
        } else {
            vec![Ban::CommitSecrets]
        });
    }
    for form in [&forms.path, &forms.generated] {
        if let Some(found) = form.captures(text) {
            let (name, kind) = (group(&found, 1), group(&found, 2));
            let (name, kind) = if name.is_empty() {
                (group(&found, 3), group(&found, 4))
            } else {
                (name, kind)
            };
            let folder = re!(r"(?:in|under|inside) [a-z0-9_.*/@-]+").is_match(text);
            let removes = re!(r"(?-u:\b)(?:touch|delete|alone|hands off)(?-u:\b)").is_match(text);
            return path(&name, if folder { "folder" } else { &kind }).map(|p| vec![Ban::Path(p, removes)]);
        }
    }
    if let Some(found) = forms.code.captures(text) {
        let (what, scope) = (group(&found, 1), group(&found, 2));
        let scope = scope.trim().trim_start_matches("in ").trim_end_matches(" code");
        let (what, usual): (&'static str, &[&'static str]) = match what.as_str() {
            "print" => ("print(", &["py"]),
            "bare except" | "bare excepts" | "bare except clause" | "bare except clauses" => ("except:", &["py"]),
            "console.log" => ("console.log", SCRIPT),
            "print()" | "print statement" | "print statements" => ("print(", &["py"]),
            "debugger" | "debugger statement" | "debugger statements" => ("debugger", SCRIPT),
            "var" => ("var", SCRIPT),
            "any" | "any type" => ("any", &["ts", "tsx", "mts", "cts"]),
            "unwrap()" => (".unwrap()", &["rs"]),
            "eval()" | "eval" => ("eval(", &[]),
            "default export" | "default exports" => ("export default", SCRIPT),
            "inline style" | "inline styles" => ("style={", &["jsx", "tsx"]),
            "@ts-ignore" => ("@ts-ignore", SCRIPT),
            _ => ("eslint-disable", SCRIPT),
        };
        let ends = match scope {
            "typescript" => vec!["ts", "tsx", "mts", "cts"],
            "python" => vec!["py"],
            "rust" => vec!["rs"],
            _ => usual.to_vec(),
        };
        let within = scope.contains('/').then(|| scope.to_owned());
        return Some(vec![Ban::Code(what, ends, within)]);
    }
    if let Some(found) = forms.library.captures(text) {
        let name = [group(&found, 1), group(&found, 2)]
            .into_iter()
            .find(|n| !n.is_empty())?;
        return Some(vec![Ban::Library(name)]);
    }
    if let Some(found) = forms.indent.captures(text) {
        let never = !group(&found, 1).is_empty();
        let what = [group(&found, 2), group(&found, 3)]
            .into_iter()
            .find(|w| !w.is_empty())?;
        // "Use tabs" forbids spaces; "never use tabs" forbids tabs.
        return Some(vec![if what.ends_with("tabs") == never {
            Ban::Tabs(language(text))
        } else {
            Ban::Spaces(language(text))
        }]);
    }
    // How many spaces, or tabs, said the casual way.
    if re!(r"^(?:yaml files use )?(?:[248]|two|four) spaces? indent(?:ation)?(?: in [a-z]+ files)?$|^(?:indent with )?[248] spaces$|^[a-z]+ is [248] spaces,? no tabs$").is_match(text) {
        return Some(vec![Ban::Tabs(language(text))]);
    }
    if re!(r"^[a-z]+ code is indented with tabs$").is_match(text) {
        return Some(vec![Ban::Spaces(language(text))]);
    }
    // A ban with its reason, or what to do instead, after a comma.
    let head = re!(r", (?:always |just |fix |use the |we use )[a-z0-9 _./'-]{1,40}$").replace_all(text, "");
    if head != text {
        if let Some(found) = read(&head) {
            return Some(found);
        }
    }
    // "X is off limits", "everything in X is autogenerated, don't edit it".
    let folder = re!(
        r"^([a-z0-9_.*/@-]+) is off[- ]limits$|^everything in ([a-z0-9_.*/@-]+) is (?:auto)?generated,? (?:don't|do not|never) (?:edit|touch) it$|^([a-z0-9_.*/@-]+) files are generated,? leave them alone$|^(?:don't|do not|never) (?:modify|edit|touch) my (\.env)$"
    );
    if let Some(found) = folder.captures(text) {
        let name = [1, 2, 3, 4].iter().map(|&i| group(&found, i)).find(|n| !n.is_empty())?;
        let removes = re!(r"(?-u:\b)(?:touch|alone|off[- ]limits)(?-u:\b)").is_match(text);
        return path(&name, "folder").map(|p| vec![Ban::Path(p, removes)]);
    }
    if re!(r"^use rg (?:instead of|not|rather than) grep$").is_match(text) {
        return Some(vec![Ban::Program("grep".to_owned())]);
    }
    if re!(r"^(?:we merge here,? )?(?:don't|do not|never) rebase$").is_match(text) {
        return Some(vec![Ban::Rebase]);
    }
    if re!(r"^(?:don't|do not|never) (?:commit|push) anything$").is_match(text) {
        let branch = if text.contains("push") { "push" } else { "commit" };
        return Some(vec![Ban::Never(branch)]);
    }
    if re!(r"^use [a-z0-9_-]+,? never the (requests) library$").is_match(text) {
        return Some(vec![Ban::Library("requests".to_owned())]);
    }
    // "2 space indent for ts files", "4 spaces in python, no tabs", "go files are tab indented".
    if re!(r"^(?:[248]|two|four)[- ]spaces? indent(?:ation)?(?: for [a-z]+(?: files)?)?$|^(?:[248] )?spaces in [a-z]+,? no tabs$").is_match(text) {
        return Some(vec![Ban::Tabs(language(text))]);
    }
    if re!(r"^(?:[a-z]+ files are )?tab[- ]indented(?:, keep it that way)?$").is_match(text) {
        return Some(vec![Ban::Spaces(language(text))]);
    }
    // A few short prohibitions with a meaning of their own.
    if re!(r"^(?:never|don't|do not|dont|no) (?:use )?sudo$").is_match(text) {
        return Some(vec![Ban::Program("sudo".to_owned())]);
    }
    if re!(r"^(?:no global installs?|(?:never|don't|do not|dont) install (?:anything |packages )?globally)$")
        .is_match(text)
    {
        return Some(vec![Ban::Global]);
    }
    if re!(r"^(?:never|don't|do not|dont) update snapshots(?: without asking(?: me)?)?$").is_match(text) {
        return Some(vec![Ban::Snapshots]);
    }
    if re!(r"^(?:never|don't|do not|dont) delete (?:any )?(?:git )?branches$").is_match(text) {
        return Some(vec![Ban::DeleteBranch]);
    }
    if re!(r"^(?:never|don't|do not|dont) (?:change|edit|modify|touch) the ci (?:config|configuration|workflows?|pipeline|files)$").is_match(text) {
        return Some(vec![
            Ban::Path(".github/workflows".to_owned(), false),
            Ban::Path(".gitlab-ci.yml".to_owned(), false),
        ]);
    }
    if let Some(found) =
        re!(r"^(?:never|don't|do not|dont|no) (deploy|publish)(?: (?:it|the (?:app|package)))?$").captures(text)
    {
        return Some(vec![Ban::Act(if group(&found, 1) == "deploy" {
            "deploy"
        } else {
            "publish"
        })]);
    }
    if let Some(found) =
        re!(r"^use (?:cargo|npm|pnpm|yarn|go) [a-z-]+,? not ((?:cargo|npm|pnpm|yarn|go)) ([a-z-]+)$").captures(text)
    {
        return Some(vec![Ban::Command(group(&found, 1), vec![group(&found, 2)])]);
    }
    if let Some(found) = forms.history.captures(text) {
        let what = group(&found, 1);
        let mut bans = Vec::new();
        if what.contains("amend") {
            bans.push(Ban::Amend);
        }
        if what.contains("rebas") {
            bans.push(Ban::Rebase);
        }
        if what.is_empty() {
            bans.push(Ban::AddAll);
        }
        return Some(bans);
    }
    if forms.dependency.is_match(text) {
        return Some(vec![Ban::Dependency]);
    }
    if forms.skip.is_match(text) {
        return Some(vec![Ban::Skip]);
    }
    if let Some(found) = forms.command.captures(text) {
        let mut words = group(&found, 1);
        words.truncate(words.trim_end_matches('.').len());
        let mut words = words.split_whitespace().map(str::to_owned);
        let program = words.next()?;
        let rest: Vec<String> = words.collect();
        return rest
            .iter()
            .all(|w| argument(w))
            .then(|| vec![Ban::Command(program, rest)]);
    }
    None
}

/// What a rule forbids: nothing unless all of it is understood.
fn bans(rule: &str) -> Vec<Ban> {
    let text = match (words_of(rule), parse_rule(rule)) {
        (Some(words), _) => words.to_owned(),
        // A model's rule counts where it says it applies everywhere, not "in the docs site".
        (None, Some(parsed)) => {
            let anywhere = re!(
                r"(?i)^(?:working(?: in this (?:project|repo|codebase))?|writing code|editing code|committing(?: changes| code)?|pushing(?: code| changes)?|running commands|installing(?: packages| dependencies)?)(?: (?:in|for) this (?:project|repo|codebase))?$"
            );
            if !anywhere.is_match(parsed.situation.trim()) {
                return Vec::new();
            }
            let never = parsed.polarity == "never";
            format!("{}{}", if never { "never " } else { "" }, parsed.guidance)
        }
        (None, None) => rule.to_owned(),
    };
    let text = text
        .to_lowercase()
        .replace(['’', '‘'], "'")
        .replace(['`', '"'], "")
        .replace("**", "");
    let text = text.replace("git add .", "git add all");
    let mut all = Vec::new();
    let mut unread: Vec<String> = Vec::new();
    let mut understood = String::new();
    for sentence in re!(r"[.!?;](?:\s+|$)|\n").split(&text) {
        if sentence.trim().is_empty() {
            continue;
        }
        let sentence = plain(sentence);
        // "use pnpm, not npm, and vitest, not jest": two rules in one sentence.
        let found = read(&sentence).or_else(|| {
            let parts: Vec<&str> = re!(r",? and ").split(&sentence);
            let each: Option<Vec<Vec<Ban>>> = parts.iter().map(|p| read(&plain(p))).collect();
            each.filter(|_| parts.len() > 1).map(|bans| bans.concat())
        });
        match found {
            Some(found) => {
                understood.push(' ');
                understood.push_str(&sentence);
                all.extend(found);
            }
            // A sentence that is not understood may narrow or take back the others. An explanation,
            // such as "All changes go through a pull request.", does neither.
            None if re!(r"(?-u:\b)(?:unless|except|but|only|if|when|whenever|while|however|although|though|allowed|may|can|could|other than|outside|instead|otherwise|sometimes|exception)(?-u:\b)")
                .is_match(&sentence) =>
            {
                return Vec::new()
            }
            None => unread.push(sentence),
        }
    }
    // "--force-with-lease is ok" allows a kind of what was forbidden.
    let allows = re!(r"(?-u:\b)(?:ok|okay|fine)(?-u:\b)");
    let shares = |sentence: &str| {
        sentence
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word.len() > 3 && understood.contains(word))
    };
    if unread
        .iter()
        .any(|sentence| allows.is_match(sentence) && shares(sentence))
    {
        return Vec::new();
    }
    all.dedup();
    all
}

#[cfg(test)]
mod tests;
