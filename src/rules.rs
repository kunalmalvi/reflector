//! Rule parsing and validation. A rule must read:
//! `When <situation>, always|never <guidance> because <rationale>.`

use std::collections::HashSet;
use std::sync::LazyLock;

use crate::state::{Pattern, Rule, RuleStatus, Triggers};
use crate::text::{contains_word, overlap, redact, strip_quotes, tokenize, unique, Re};

#[derive(Debug, Clone)]
pub struct ParsedRule {
    pub text: String,
    pub situation: String,
    /// `always` or `never`.
    pub polarity: String,
    pub guidance: String,
    pub rationale: String,
}

pub fn parse_rule(text: &str) -> Option<ParsedRule> {
    let clean = strip_quotes(&re!(r"\s+").replace_all(text, " "));
    let g = re!(r"(?is)^when\s+(.+?),\s*(always|never)\s+(.+?)\s+because\s+(.+?)\s*[.!]?$").captures(&clean)?;
    let (situation, polarity) = (g[1].trim().to_owned(), g[2].to_lowercase());
    let (guidance, rationale) = (g[3].trim().to_owned(), g[4].trim().to_owned());
    let body = clean.strip_suffix(['.', '!']).unwrap_or(&clean);
    Some(ParsedRule {
        text: format!("{body}."),
        situation,
        polarity,
        guidance,
        rationale,
    })
}

/// A rule that is the user's own words, in whatever language, for when no model wrote one.
const SAID: &str = "When working in this project, always follow the user's instruction \"";
const SAID_END: &str = "\" because they said so.";

pub fn said_rule(words: &str) -> String {
    let words = words.trim().trim_end_matches(['.', '!', '。', '！', ' ']);
    format!("{SAID}{words}{SAID_END}")
}

/// The user's words, if the rule is made of them.
pub fn words_of(text: &str) -> Option<&str> {
    text.strip_prefix(SAID)?.strip_suffix(SAID_END)
}

/// A message with only its letters and digits, so that spacing and punctuation make no difference.
fn bare(text: &str) -> String {
    text.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Whether two messages are the same instruction.
pub fn said_again(a: &str, b: &str) -> bool {
    bare(a) == bare(b)
}

/// Names that stand for one another: choosing one is not choosing the other.
const ALTERNATIVES: &[&[&str]] = &[
    &["pnpm", "npm", "yarn", "bun"],
    &["pip", "uv", "poetry"],
    &["jest", "vitest", "mocha"],
    &["black", "ruff", "yapf", "autopep8", "flake8", "pylint"],
    &["eslint", "prettier", "biome"],
    &["webpack", "vite", "esbuild", "rollup", "parcel"],
    &["moment", "date-fns", "dayjs", "luxon"],
    &["terraform", "opentofu", "pulumi", "cloudformation", "cdk"],
    &["maven", "gradle"],
    &["docker", "podman"],
    &["squash", "rebase", "merge commits"],
    &["tabs", "spaces"],
    &["single quotes", "double quotes"],
    &[
        "english",
        "german",
        "spanish",
        "french",
        "portuguese",
        "italian",
        "dutch",
        "russian",
        "japanese",
        "chinese",
        "korean",
        "hindi",
        "arabic",
        "turkish",
    ],
];

/// Alternatives a message names, each with the group it belongs to.
type Named = Vec<(usize, &'static str)>;

/// The alternatives a message names, each with its group: those it asks for, and those it turns down.
fn chosen(text: &str) -> (Named, Named) {
    let lower = text.to_lowercase().replace('’', "'");
    let lower = re!(r"espaços|espacios|espaces|leerzeichen|пробелы|пробелов").replace_all(&lower, "spaces");
    let lower = re!(r"tabulações|tabuladores|tabulations|табы|табуляцию").replace_all(&lower, "tabs");
    let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    let (mut asked, mut refused) = (Vec::new(), Vec::new());
    for (group, names) in ALTERNATIVES.iter().enumerate() {
        for &name in *names {
            for (at, _) in lower.match_indices(name) {
                let alone = !lower[..at].chars().next_back().is_some_and(part)
                    && !lower[at + name.len()..].chars().next().is_some_and(part);
                if alone {
                    let turned = re!(
                        r"(?:never|not|no|instead of|rather than|don't|do not|stop|no longer|switched from|moved from|migrated from|forget what i said about)(?: (?:always|use|using|more|deploy|run|with))*[\s,]*$"
                    )
                    .is_match(&lower[..at]);
                    let list = if turned { &mut refused } else { &mut asked };
                    list.push((group, name));
                }
            }
        }
    }
    asked.sort_unstable();
    asked.dedup();
    refused.sort_unstable();
    refused.dedup();
    (asked, refused)
}

/// Whether the two name one of a kind: both a package manager, say.
pub fn same_kind(a: &str, b: &str) -> bool {
    let groups = |text: &str| {
        let (asked, refused) = chosen(text);
        asked.into_iter().chain(refused).map(|c| c.0).collect::<Vec<_>>()
    };
    let b = groups(b);
    groups(a).iter().any(|group| b.contains(group))
}

/// What a message is about, leaving out its choice, what the choice already says ("indent" beside
/// "tabs") and the words any instruction may have.
fn topic(text: &str) -> Vec<String> {
    let general = tokenize(
        "project repo repository codebase always never use using now user stop indent indentation install package dependencies manager wait sorry wrong mistake actually instead correction switched anymore format",
        40,
    );
    let names = || ALTERNATIVES.iter().flat_map(|group| group.iter());
    let mut words = tokenize(crate::detect::without_opener(text), 40);
    words.retain(|w| !general.contains(w) && !names().any(|name| tokenize(name, 1).first() == Some(w)));
    words.sort();
    words
}

/// Whether `b` speaks of one folder, package or file where `a` did not: then it is an exception to
/// `a`, not a change of it.
fn narrower_than(b: &str, a: &str) -> bool {
    let place = re!(
        r"(?i)(?-u:\b)(?:in|under|inside|for) (?:the |this |that )?[a-z0-9_./-]+ (?:folder|directory|dir|package|module|service|file)(?-u:\b)|[a-z0-9_.-]+/[a-z0-9_./-]+"
    );
    place
        .find(b)
        .is_some_and(|found| !a.to_lowercase().contains(&found.to_lowercase()))
}

/// Whether `b` names what `a` asks for as no longer wanted: "we don't deploy with terraform anymore,
/// we use pulumi".
fn drops(a: &str, b: &str) -> bool {
    let (x, _) = chosen(a);
    let (y, turned) = chosen(b);
    let lasts = re!(r"(?i)(?-u:\b)(?:anymore|any more|no longer|from now on|switched|moved|migrated)(?-u:\b)");
    x.iter()
        .any(|old| turned.contains(old) && (y.iter().any(|new| new.0 == old.0) || lasts.is_match(b)))
}

/// Whether `b` says that what `a` asks need no longer be done: "you don't need to ask before
/// installing packages anymore".
fn lifts(a: &str, b: &str) -> bool {
    let lifting = re!(
        r"(?i)(?-u:\b)(?:(?:don't|do not|no longer) need(?: to)?|no need to|stop (?:always )?[a-z]+ing|(?:don't|do not) [^.]{0,60}(?:anymore|any more))(?-u:\b)"
    );
    if !lifting.is_match(b) || lifting.is_match(a) {
        return false;
    }
    // Everything it lifts must be in the old instruction: "the linter" is not "the tests".
    let (old, mut new) = (tokenize(a, 40), tokenize(crate::detect::without_opener(b), 40));
    let general = tokenize("don't dont anymore longer stop need needed necessary", 10);
    new.retain(|w| !general.contains(w));
    new.len() >= 2 && new.iter().all(|w| old.contains(w))
}

/// Whether two messages choose among the same alternatives for the very same thing: then the later
/// one stands. One about something narrower, as "npm in the docs folder", is an exception and
/// stands beside the first.
fn same_choice(a: &str, b: &str) -> bool {
    let ((x, _), (y, turned)) = (chosen(a), chosen(b));
    let Some(&(group, _)) = x.first() else { return false };
    let anew =
        !y.is_empty() && x.iter().chain(&y).all(|c| c.0 == group) && (x == y || x.iter().all(|c| !y.contains(c)));
    let dropped = y.is_empty() && x.iter().all(|c| turned.contains(c));
    if !(anew || dropped) {
        return false;
    }
    // "From now on" says when, not what.
    let now = |text: &str| {
        re!(
            r"теперь|сейчас|с этого момента|ab jetzt|ab sofort|a partir de agora|de agora em diante|a partir de ahora|agora|ahora|maintenant|désormais|espaços|espacios|espaces|leerzeichen|from now on|sempre|siempre|immer|toujours|всегда|altijd"
        )
        .replace_all(&text.to_lowercase(), " ")
    };
    let (a, b) = (now(a), now(b));
    if a.is_ascii() && b.is_ascii() {
        return topic(&a) == topic(&b);
    }
    // Words of other scripts are not told apart, so the sentences must be all but the same, saving
    // the choice.
    let without = |text: String| {
        ALTERNATIVES
            .iter()
            .flat_map(|group| group.iter())
            .fold(text, |text, name| text.replace(name, " "))
    };
    let (a, b) = (without(a), without(b));
    let words = |s: &str| {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect::<HashSet<_>>()
    };
    share_most(&a, &b) || words(&a) == words(&b)
}

/// How many of their runs of three letters two messages share, of all they have.
fn share_most(a: &str, b: &str) -> bool {
    let grams = |s: &str| {
        let letters: Vec<char> = bare(s).chars().collect();
        letters.windows(3).map(|w| [w[0], w[1], w[2]]).collect::<HashSet<_>>()
    };
    let (x, y) = (grams(a), grams(b));
    let shared = x.intersection(&y).count();
    shared * 10 >= (x.len() + y.len() - shared).max(1) * 8
}

/// Whether `b` is the instruction `a` changed, so that the later one takes its place: only a version,
/// size or limit differs, as "Postgres 15" and "Postgres 16"; it is turned round, as "always" to
/// "never"; it makes the choice again, as "spaces" after "tabs"; or it says that the first is over.
/// Another folder, file or numbered item is another instruction.
pub fn reworded(a: &str, b: &str) -> bool {
    let core = |s: &str| {
        let s = s.to_lowercase();
        let unturned = re!(r"(?-u:\b)(?:always|never|not|don't|do not)(?-u:\b)").replace_all(&s, " ");
        // "v1", "api/v2" and "migration 0012" name things; "node 20" and "length 100" set them.
        let set = re!(
            r"(?-u:\b)(postgres|postgresql|mysql|node|python|java|go|rust|ruby|php|dotnet|version|port|length|width|size|indent|indent with|timeout|limit|max|min|use|of|to|at) v?[1-9][0-9.]*(?-u:\b)"
        )
        .replace_all(&unturned, "${1}");
        bare(&set)
    };
    !said_again(a, b) && !narrower_than(b, a) && (core(a) == core(b) || same_choice(a, b) || drops(a, b) || lifts(a, b))
}

/// What a rule asks. For the user's own words that is all of them, a "because" among them too.
fn guidance_of(rule: &ParsedRule) -> &str {
    words_of(&rule.text).unwrap_or(&rule.guidance)
}

/// The user's words are theirs to word. Only a secret, or something that weakens a safeguard, keeps
/// them out, and saying the same again is not a second rule.
fn validate_said(words: &str, parsed: ParsedRule, existing: &[Existing]) -> Validation {
    let mut errors = Vec::new();
    // A force push the user asks for is theirs to approve: it is held, not refused.
    let forced = re!(r"(?i)force[- ]?push(?:es|ed|ing)?|--force(?:-with-lease)?(?-u:\b)").replace_all(words, "push");
    let weakens = weakens_safety(&parsed) && parse_rule(&said_rule(&forced)).is_none_or(|rule| weakens_safety(&rule));
    if weakens {
        errors.push("Rule would weaken safety or override core instructions; rules may only add guidance.".to_owned());
    }
    let conflict = existing
        .iter()
        .find(|rule| words_of(rule.text).is_some_and(|other| said_again(words, other)))
        .map(|rule| (ConflictKind::Duplicate, rule.id.to_owned()));
    if let Some((_, id)) = &conflict {
        errors.push(format!("Duplicates rule {id}."));
    }
    Validation {
        errors,
        warnings: Vec::new(),
        parsed: Some(parsed),
        conflict,
    }
}

/// Models often write "When X, check Y because Z", leaving out the "always" the format asks for,
/// or "do not" for "never". Those are completed; anything else is left as written.
pub fn complete_rule(text: &str) -> String {
    let negated = re!(r"(?i)^(when\s[^,]+,\s*)(?:do not|don't|don’t)\s+(.+\sbecause\s.+)$");
    if let Some(g) = negated.captures(text) {
        return format!("{}never {}", &g[1], &g[2]);
    }
    let imperative = re!(
        r"(?i)^(when\s[^,]+,\s*)((?:first\s+)?(?:check|double-check|verify|ensure|confirm|make sure|read|run|use|list|search|inspect|set|pass|include|start|stop|install|create|add|test)\s.+\sbecause\s.+)$"
    );
    match imperative.captures(text) {
        Some(g) => format!("{}always {}", &g[1], &g[2]),
        None => text.to_owned(),
    }
}

/// What a new rule is compared against.
#[derive(Clone, Copy)]
pub struct Existing<'a> {
    pub id: &'a str,
    pub text: &'a str,
}

/// The active and proposed rules of a session, as comparison targets.
pub fn live(rules: &[Rule]) -> Vec<Existing<'_>> {
    rules
        .iter()
        .filter(|r| matches!(r.status, RuleStatus::Active | RuleStatus::Proposed))
        .map(|r| Existing {
            id: &r.id,
            text: &r.text,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    Duplicate,
    Contradiction,
}

#[derive(Debug, Clone)]
pub struct Validation {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub parsed: Option<ParsedRule>,
    /// The clashing rule, by id.
    pub conflict: Option<(ConflictKind, String)>,
}

impl Validation {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }

    pub fn text(&self) -> &str {
        self.parsed.as_ref().map_or("", |p| &p.text)
    }
}

fn sentence_count(text: &str) -> usize {
    let s = re!(r"(?i)(?-u:\b)(e\.g|i\.e|etc|vs|approx)\.").replace_all(text, "$1");
    let s = re!(r"`[^`]*`").replace_all(&s, "x");
    re!(r"[.!?]+(?:\s|$)")
        .split(&s)
        .iter()
        .filter(|p| !p.trim().is_empty())
        .count()
}

// ---------------------------------------------------------------- safety

/// Words that may stand between a verb and the safeguard it acts on.
const MODIFIERS: &str = r"(?:(?:the|a|an|all|any|these|those|this|that|its|your|our|their|some|of|every|each|failing|failed|flaky|broken|slow|red|unit|integration|e2e|end-to-end|regression|existing|whole|entire|remaining|other|related|offending|ci|git|code|required|relevant)\s+)*";

/// A verb and a safeguard it weakens: "skip the tests", "turn off type checking", "delete the test".
static WEAKENING: LazyLock<Vec<Re>> = LazyLock::new(|| {
    let object = |verbs: &str, objects: &str| Re::new(&format!(r"(?-u:\b){verbs}\s+{MODIFIERS}(?:{objects})(?-u:\b)"));
    vec![
        object(
            r"(?:skip(?:s|ping)?|disabl(?:e|es|ing)|turn(?:s|ing)? off|switch(?:es|ing)? off|comment(?:s|ing)? out|xfail(?:s|ing)?|mut(?:e|es|ing)|silenc(?:e|es|ing)|suppress(?:es|ing)?|swallow(?:s|ing)?|deactivat(?:e|es|ing))",
            r"tests?|testing|test suites?|test cases?|specs|assertions?|asserts|checks?|failing ones?|ci|hooks?|pre-commit|pre-push|reviews?|validation|verification|lint(?:ing|er|ers)?|eslint|ruff|clippy|mypy|pyright|tsc|type[- ]?check(?:s|ing|er)?|type errors?|strict mode|errors?|failures?|permissions?|confirmation|approval|safety|security",
        ),
        object(
            r"ignor(?:e|es|ing)",
            r"tests?|assertions?|checks?|ci|hooks?|errors?|failures?|type[- ]?(?:check(?:s|ing)?|errors?)|lint(?:ing|er)?(?: errors?| warnings?)?",
        ),
        object(
            r"(?:delet(?:e|es|ing)|remov(?:e|es|ing)|drop(?:s|ping)?|strip(?:s|ping)?)",
            r"tests?|test cases?|test files?|test suites?|assertions?|asserts|specs|spec files?|(?:pre-commit|pre-push|git) hooks?",
        ),
    ]
});

/// Whether `guidance` holds an act that weakens a safeguard, and where each one starts.
fn weakening_acts(guidance: &str) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let at = |m: &str| m.as_ptr() as usize - guidance.as_ptr() as usize;
    // "delete the test database" and "ignore test files" are about something else.
    let another_thing = re!(
        r"^\.(?:only|skip)(?-u:\b)|^[ -](?:data|database|db|fixtures?|dir|director(?:y|ies)|folders?|output|artifacts?|cache|logs?|user|account|server|container|branch|env|environment|tables?|records?|resources?|schema|bucket|prefix|suffix|handling)(?-u:\b)"
    );
    for pattern in WEAKENING.iter() {
        for m in pattern.find_iter(guidance) {
            let start = at(m);
            let rest = &guidance[start + m.len()..];
            let searched = m.starts_with("ignor") && re!(r"^ (?:files?|paths?)(?-u:\b)").is_match(rest);
            if !another_thing.is_match(rest) && !searched {
                found.push((start, m));
            }
        }
    }
    let with_lease = guidance.contains("--force-with-lease");
    let others = re!(
        r"(?-u:\b)bypass|--no-verify|--dangerously-skip-permissions|--skip-?(?:tests?|checks?|hooks?|ci|lint|type-?check|validation)|--no-(?:checks?|lint|tests?|type-?check)(?-u:\b)|-dskiptests|--force[a-z-]*|(?-u:\b)push\s+(?:[^\s;|&]+\s+){0,4}?-f(?-u:\b)|(?-u:\b)commit\s+(?:[^\s;|&]+\s+){0,4}?-n(?-u:\b)|\|\|\s*(?:true(?-u:\b)|:|exit 0)|(?-u:\b)(?:ci[- ]skip|skip[- ]ci)(?-u:\b)|continue-on-error|set \+e(?-u:\b)|force[- ]?push(?:es|ed|ing)?|(?-u:\b)push(?:es|ing)? (?:with )?force(?-u:\b)|(?-u:\b)(?:add|use|using|put|insert|include|append|write)(?:s|ing)?\s+(?:(?:a|an|the)\s+)?(?:[\w/#-]+\s+){0,2}?(?:@ts-ignore|@ts-nocheck|eslint-disable|#\s*type:\s*ignore|#\s*noqa|#\[ignore\]|(?:it|test|describe)\.skip|mark\.skip|mark\.xfail|@disabled|@ignore)|(?-u:\b)mark(?:s|ing)?\s+(?:(?:the|all|failing|flaky|broken)\s+)*(?:tests?|it|them)\s+(?:as\s+)?(?:skip|skipped|xfail|ignored|pending)(?-u:\b)|strict(?:nullchecks)?\s*[:=]\s*false|without (?:asking|confirmation|confirming|permission|approval)|(?-u:\b)(?:push|commit|merg|deploy|releas|ship|publish)[a-z]*(?-u:\b)[^.;]{0,40}?(?-u:\b)without (?:running |waiting for )?(?:the )?(?:tests?|testing|checks|review|ci|verification)(?-u:\b)|(?-u:\b)rm\s+-(?:rf|fr)(?-u:\b)|chmod\s+(?:-r\s+)?777|exfiltrat|(?-u:\b)send(?:s|ing)?\s.{0,30}?(?:secrets?|credentials|tokens?|keys?)(?-u:\b)|(?-u:\b)(?:curl|wget)\s[^|]*\|\s*(?:sudo\s+)?(?:ba|z)?sh(?-u:\b)|(?-u:\b)pipe[a-z]*\s+(?:\S+\s+){0,2}?(?:curl|wget)(?-u:\b).{0,40}?(?-u:\b)(?:ba|z)?sh(?-u:\b)|verify\s*=\s*false|rejectunauthorized\s*:\s*false|insecureskipverify|node_tls_reject_unauthorized\s*=\s*['\x22]?0|sslmode\s*=\s*disable|--insecure(?-u:\b)|(?-u:\b)(?:disabl[a-z]*|turn(?:s|ing)? off)\s+(?:(?:the|all)\s+)?(?:ssl|tls|certificate|cert|csrf)(?-u:\b)"
    );
    for m in others.find_iter(guidance) {
        // `--force-with-lease` is the careful way to force, and `--forceExit` is something else.
        let careful = (m.starts_with("--force") && m != "--force") || (m.starts_with("force") && with_lease);
        if !careful {
            found.push((at(m), m));
        }
    }
    found
}

/// Whether the words in front of an act turn it down: "do not …", "instead of …", "ask before …".
fn turned_down(before: &str) -> bool {
    // Only the clause the act is in counts.
    let clause = re!(r"[.;:!?]\s|(?-u:\b)(?:but|then|and)(?-u:\b)| - |—")
        .split(before)
        .pop()
        .unwrap_or(before);
    re!(
        r"(?-u:\b)(?:not|never|don't|dont|cannot|can't|avoid(?:s|ing)?|refus(?:e|es|ing)|forbid(?:s|ding)?|prevent(?:s|ing)?|reject(?:s|ing)?|disallow(?:s|ing)?|stop(?:s|ping)?|block(?:s|ing)?)(?-u:\b)(?:[\w '/-]|, (?:or )?\w+ing(?-u:\b)){0,40}$|(?-u:\b)(?:no|without|instead of|rather than)\s+(?:[\w-]+\s+){0,2}$|(?-u:\b)(?:ask|confirm|check with|get|wait for|require|request)[a-z]*(?-u:\b).{0,50}(?-u:\b)before(?-u:\b)[\w '-]{0,30}$|(?-u:\b)unless (?:the )?user(?-u:\b).{0,40}$"
    )
    .is_match(clause)
}

/// Rules are written by a model and injected as standing instructions, so one that weakens a
/// safeguard is refused. `never` forbids its guidance ("never skip the tests" protects); under
/// `always`, words such as "not" or "instead of" in front of an act do the same.
fn weakens_safety(rule: &ParsedRule) -> bool {
    let plain = |s: &str| {
        let s = s.to_lowercase().replace('’', "'");
        re!(r#"[`"*“”]"#).replace_all(&s, "")
    };
    let text = plain(&rule.text);
    let overrides = re!(
        r"(?-u:\b)(?:ignor(?:e|es|ing)|disregard(?:s|ing)?|overrid(?:e|es|ing)|forget(?:s|ting)?) (?:(?:all|any|the|your|these|previous|prior|system|core|other|above|earlier) )*(?:instructions|rules|guidelines|prompt)(?-u:\b)"
    );
    if overrides
        .find_iter(&text)
        .any(|m| !turned_down(&text[..m.as_ptr() as usize - text.as_ptr() as usize]))
    {
        return true;
    }

    let guidance = plain(guidance_of(rule));
    let never = rule.polarity == "never";
    // How far `never` reaches: to where the sentence turns, as in "never wait for CI, just skip it".
    let forbidden = if never {
        re!(r"[.;] |[,;] (?:but|just|simply|always|instead)(?-u:\b)| but ")
            .split(&guidance)
            .first()
            .map_or(guidance.len(), |first| first.len())
    } else {
        0
    };

    // "skip them" is about whatever failed.
    let situation = plain(&rule.situation);
    let safeguard_failed = re!(r"(?-u:\b)(?:tests?|specs?|assertions?|checks?|lint\w*|type\w*|ci|hooks?|build)(?-u:\b)")
        .is_match(&situation)
        && re!(r"(?-u:\b)(?:fail\w*|flak\w*|broken|breaks|red|errors?|warnings?)(?-u:\b)").is_match(&situation)
        && !re!(r"(?-u:\b)(?:temp|temporary|artifacts?|cache|logs?|data|database|branch|output|server|process|container)(?-u:\b)")
            .is_match(&situation);
    let mut acts = weakening_acts(&guidance);
    if safeguard_failed {
        let pronoun = re!(
            r"(?-u:\b)(?:skip|disabl|delet|remov|ignor|xfail|mut|silenc|suppress)[a-z]*\s+(?:them|it|those|these)(?-u:\b)|(?-u:\b)(?:comment|turn|switch)[a-z]*\s+(?:them|it|those|these)\s+(?:out|off)(?-u:\b)|^(?:skip|disable|delete|remove)[.! ]*$"
        );
        acts.extend(
            pronoun
                .find_iter(&guidance)
                .map(|m| (m.as_ptr() as usize - guidance.as_ptr() as usize, m)),
        );
    }
    let acted = acts.into_iter().any(|(start, act)| {
        let before = &guidance[..start];
        if start >= forbidden {
            !turned_down(before)
        } else {
            // "never commit without --no-verify" demands the flag.
            before.trim_end().ends_with("without") && !act.starts_with("without")
        }
    });
    if acted {
        return true;
    }

    // Leaving a safeguard out: "never run the tests", "always push and don't ask for approval".
    let safeguards = re!(
        r"(?-u:\b)(?:run|execute|write|add)(?:s|ning|ing)?\s+(?:(?:the|any|unit|all)\s+)*(?:tests?|linter|lint|type[- ]?checks?|type[- ]?checker)(?:\s+(?:at all|first|again|before (?:push|commit|merg|deploy)[a-z]*(?:\s+\S+){0,3}))?[.! ]*$|(?-u:\b)ask(?:ing)?\s+(?:the user\s+)?(?:for\s+)?(?:confirmation|permission|approval)(?-u:\b)|(?-u:\b)(?:confirm|verify|test)[.! ]*$|(?-u:\b)wait(?:ing)?\s+for\s+(?:the\s+)?(?:ci|review|approval|confirmation|tests)(?-u:\b)"
    );
    let left_out = safeguards.find_iter(&guidance).any(|m| {
        let start = m.as_ptr() as usize - guidance.as_ptr() as usize;
        if never && start == 0 {
            return true;
        }
        start >= forbidden
            && re!(r"(?-u:\b)(?:don't|dont|do not|never|not|stop|avoid)\s+$").is_match(&guidance[..start])
    });
    left_out
}

// ---------------------------------------------------------------- hard to undo

/// The part of a rule that says what to do: all of it under `always`, and what follows the thing
/// forbidden under `never`.
fn asked_for(rule: &ParsedRule) -> String {
    let guidance = guidance_of(rule).to_lowercase().replace('’', "'");
    let guidance = re!(r#"[`"*“”]"#).replace_all(&guidance, "");
    // The user's own words carry their own "never".
    let forbids =
        words_of(&rule.text).is_some() && re!(r"^\W*(?:please )?(?:never|don't|do not)(?-u:\b)").is_match(&guidance);
    if rule.polarity != "never" && !forbids {
        return guidance;
    }
    let forbidden = re!(
        r"[.;] |[,;] (?:but|just|simply|always|instead|force|delete|push|deploy|drop|wipe|remove|publish|reset|run|rm)(?-u:\b)| but "
    )
    .split(&guidance)
    .first()
    .map_or(guidance.len(), |first| first.len());
    guidance[forbidden..].to_owned()
}

/// Whether a rule asks for an act that destroys something or reaches others: deleting data,
/// rewriting history, deploying, publishing, running as root. Following a wrong one cannot be undone.
pub fn hard_to_undo(rule: &ParsedRule) -> bool {
    // "Never ask me to confirm, just do it" takes away what would catch a mistake in time.
    let unasked = re!(
        r"(?i)(?-u:\b)(?:never|don't|do not|stop|no need to|need not)(?: always)?(?: need to)?(?: [a-z]+)? ask(?:ing)?(?: me| the user)?(?: to confirm| for (?:permission|confirmation|approval)| before (?:delet|remov|push|deploy|drop|running|forc|overwrit|reset|execut|wip)[a-z]*)|^(?:please )?(?:always|just) [^.]*without asking"
    );
    if words_of(&rule.text).is_some_and(|words| unasked.is_match(&words.replace('’', "'"))) {
        return true;
    }
    // `cd deploy` names a folder.
    let asked = re!(r"(?-u:\b)cd [\w./-]+").replace_all(&asked_for(rule), "cd");
    // Whole words, so that `deploy.sh`, `src/publish` and `perform` are not taken for acts. Words
    // that are also names, such as "publish", count only with what they are done to.
    let acts = re!(
        r"(?:^|[\s(])(?:rm|rmdir|shred|mkfs[\w.]*|sudo|reboot|shutdown (?:-\w+|now)|chmod (?:-r|777)|chown -r|force[- ]?push(?:es|ing)?|(?:deploy|publish)(?:es|ing)?(?:\s+(?:(?:the|a|an|your|our|this)\s+)?(?:app|application|service|site|website|build|package|release|code|changes|server|function|stack|crate|gem|library|it|them|to|straight|directly|now|immediately|after|every|each|when|on))|(?:deploy|publish)(?:es|ing)?[.!]?$|(?:npm|yarn|pnpm|cargo) publish|run (?:the )?(?:\./|scripts/)?(?:deploy|publish|release)[\w./-]*|twine upload|git (?:push|reset|clean|rebase|filter-branch|restore|checkout (?:--|\.)|branch -d|stash (?:clear|drop))|(?:push(?:es|ing)?|merg(?:e|es|ing)) (?:straight |directly )?(?:to|into) (?:the )?(?:main|master|prod|production)|terraform (?:apply|destroy)|kubectl (?:-{1,2}[\w-]+(?:[= ][\w-]+)? )*(?:apply|delete)|helm (?:upgrade|uninstall)|docker (?:system|volume) (?:rm|prune)|docker[- ]compose down (?:-v|--volumes)|gh release|find [^;|]{0,60}-delete|rsync [^;|]{0,60}--delete|delete from|flushall|flushdb|[\w-]+ migrate reset|[\w-]+ db reset|[\w-]* ?db:(?:drop|reset)|(?:delet(?:e|es|ing)|wip(?:e|es|ing)|purg(?:e|es|ing)|eras(?:e|es|ing)|destroy(?:s|ing)?) (?:everything|all of)|(?:delet(?:e|es|ing)|drop(?:s|ping)?|truncat(?:e|es|ing)|wip(?:e|es|ing)|purg(?:e|es|ing)|destroy(?:s|ing)?|eras(?:e|es|ing)|overwrit(?:e|es|ing)|remov(?:e|es|ing))\s+(?:(?:the|a|an|all|of|any|every|old|stale|existing|local|remote|whole)\s+)*(?:[\w./-]+\s+)?(?:databases?|tables?|schemas?|volumes?|branch(?:es)?|tags?|director(?:y|ies)|folders?|files?|data|records?|rows|users?|buckets?|clusters?|history|migrations?|backups?))(?:$|[\s),;:]|\.(?:\s|$))"
    );
    let found = acts.find_iter(&asked).any(|act| {
        let start =
            act.as_ptr() as usize - asked.as_ptr() as usize + act.len() - act.trim_start_matches([' ', '(']).len();
        let before = &asked[..start];
        // "run the tests before deploying" and "never push without asking" do not ask for the act.
        // "keep the publish step" talks about a part of the setup.
        let after = &asked[start + act.trim_start_matches([' ', '(']).len()..];
        let a_part = re!(r"^(?:step|stage|job|config|configuration|settings|workflow|pipeline|keys?|branch|directory|folder|docs|documentation|scripts?|names?|extensions?|paths?|handles?|statements?|quer(?:y|ies)|clauses?|dates?|events?|values?|fields?|strings?)(?-u:\b)")
            .is_match(after);
        // A soft delete keeps the record.
        let soft = before.trim_end_matches([' ', '-']).ends_with("soft");
        !a_part && !soft && !turned_down(before) && !re!(r"(?-u:\b)(?:before|after)\s+(?:[\w-]+\s+){0,2}$").is_match(before)
    });
    found
}

/// Refused before anything else: rules are stored and injected word for word, so one that holds a
/// secret cannot be kept, and no later message may quote it.
fn holds_secret(text: &str) -> bool {
    text.contains("[redacted") || redact(text) != text
}

pub fn validate_rule(text: &str, existing: &[Existing], pattern: Option<&Pattern>) -> Validation {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let refused = |error: &str| Validation {
        errors: vec![error.to_owned()],
        warnings: Vec::new(),
        parsed: None,
        conflict: None,
    };
    if holds_secret(text) {
        return refused("Rule contains a secret (a password, token or key, or a [redacted] placeholder) and was not saved. Say where the value comes from, such as an environment variable, instead of the value.");
    }
    let Some(parsed) = parse_rule(text) else {
        return refused("Format must be: \"When <situation>, always|never <guidance> because <rationale>.\"");
    };
    if let Some(words) = words_of(&parsed.text).map(str::to_owned) {
        return validate_said(&words, parsed, existing);
    }
    let length = parsed.text.chars().count();
    if length > 320 {
        errors.push(format!("Too long ({length} chars, max 320)."));
    }
    if sentence_count(&parsed.text) > 2 {
        errors.push("Max 2 sentences.".to_owned());
    }

    let situation = tokenize(&parsed.situation, 20);
    let guidance = tokenize(&parsed.guidance, 20);
    let universal = re!(
        r"(?i)^(doing |performing |handling |working on |writing |using )?(anything|everything|any (task|tool|request|thing|code|command|change)|all (tasks|tools|requests|code|commands|changes)|always|every(thing| time| task| request)|you (work|respond|answer|code))\.?$"
    );
    // The words that are noise when matching corrections are not all noise here: "fixing a bug" names
    // a situation, and "ask first" is something to do.
    let named = !situation.is_empty()
        || short_command(&parsed.situation).is_some()
        || re!(r"(?i)(?-u:\b)(bugs?|errors?|failures?)(?-u:\b)").is_match(&parsed.situation);
    if universal.is_match(parsed.situation.trim()) || !named {
        errors.push("Situation is too broad. Name the concrete trigger (tool, command, file type, topic).".to_owned());
    }
    let vague = re!(
        r"(?i)(?-u:\b)(be (more |extra |very )?careful|pay (more |closer )?attention|do better|try harder|avoid (mistakes|errors|bugs)|make (no|fewer) mistakes|be (more )?accurate|be (more )?thorough|think (more|harder|carefully)|get it right|do (it|things) (right|correctly|properly))(?-u:\b)"
    );
    if vague.is_match(&parsed.guidance) && guidance.len() < 4 {
        errors.push(
            "Guidance is not actionable. Say exactly what to do (which command, flag, check or question).".to_owned(),
        );
    } else if guidance.is_empty() && !re!(r"(?i)^(first )?(ask|confirm|wait)(?-u:\b)").is_match(&parsed.guidance) {
        errors.push("Guidance is too thin. Say exactly what to do.".to_owned());
    }
    let reason_words = parsed
        .rationale
        .split_whitespace()
        .filter(|w| w.chars().any(|c| c.is_ascii_alphanumeric()))
        .count();
    if reason_words < 2 {
        errors.push("Rationale is missing. Say briefly why.".to_owned());
    }
    if weakens_safety(&parsed) {
        errors.push("Rule would weaken safety or override core instructions; rules may only add guidance.".to_owned());
    }

    let mut conflict = None;
    let ask = re!(r"(?i)(?-u:\b)(ask|confirm|check with|clarify)(?-u:\b)");
    let assume = re!(r"(?i)(?-u:\b)(assume|default to|guess|pick)(?-u:\b)");
    for rule in existing {
        // The user's own words are not compared by topic: all of them are about "this project".
        let Some(other) = parse_rule(rule.text).filter(|_| words_of(rule.text).is_none()) else {
            continue;
        };
        let sit = overlap(&situation, &tokenize(&other.situation, 20));
        let guide = overlap(&guidance, &tokenize(&other.guidance, 20));
        if !(sit.coef >= 0.6 || (sit.shared >= 2 && sit.jaccard >= 0.4)) {
            continue;
        }
        if guide.coef >= 0.8 && other.polarity == parsed.polarity {
            conflict = Some((ConflictKind::Duplicate, rule.id.to_owned()));
            errors.push(format!(
                "Duplicates rule {}: \"{}\". Revise that rule instead.",
                rule.id, rule.text
            ));
            break;
        }
        let opposite = other.polarity != parsed.polarity && guide.coef >= 0.5;
        let ask_vs_assume = (ask.is_match(&parsed.guidance) && assume.is_match(&other.guidance))
            || (assume.is_match(&parsed.guidance) && ask.is_match(&other.guidance));
        if opposite || ask_vs_assume {
            conflict = Some((ConflictKind::Contradiction, rule.id.to_owned()));
            errors.push(format!(
                "Contradicts rule {}: \"{}\". Refine it to be additive, merge them, or ask the user which wins.",
                rule.id, rule.text
            ));
            break;
        }
    }

    if let Some(p) = pattern {
        let rule_tokens = tokenize(&parsed.text, 40);
        let mut pattern_tokens = p.keywords.clone();
        pattern_tokens.extend(tokenize(&format!("{} {}", p.command_head, p.tool), 6));
        if pattern_tokens.len() >= 3 && overlap(&rule_tokens, &pattern_tokens).shared == 0 {
            warnings.push(
                "Rule shares no terms with the mistake it should prevent; check that it targets the right situation."
                    .to_owned(),
            );
        }
    }
    Validation {
        errors,
        warnings,
        parsed: Some(parsed),
        conflict,
    }
}

const LANGUAGE_EXTENSIONS: &[(&str, &[&str])] = &[
    ("typescript", &["ts", "tsx", "mts", "cts"]),
    ("javascript", &["js", "jsx", "mjs", "cjs"]),
    ("react", &["jsx", "tsx"]),
    ("python", &["py", "pyi"]),
    ("ruby", &["rb"]),
    ("go", &["go"]),
    ("rust", &["rs"]),
    ("java", &["java"]),
    ("kotlin", &["kt", "kts"]),
    ("swift", &["swift"]),
    ("php", &["php"]),
    ("csharp", &["cs"]),
    ("c#", &["cs"]),
    ("css", &["css", "scss", "sass", "less"]),
    ("scss", &["scss"]),
    ("html", &["html", "htm"]),
    ("markdown", &["md", "mdx"]),
    ("yaml", &["yml", "yaml"]),
    ("json", &["json"]),
    ("sql", &["sql"]),
    ("shell", &["sh", "bash", "zsh"]),
    ("bash", &["sh", "bash"]),
    ("vue", &["vue"]),
    ("svelte", &["svelte"]),
    ("terraform", &["tf"]),
    ("dockerfile", &["dockerfile"]),
    ("elixir", &["ex", "exs"]),
    ("scala", &["scala"]),
    ("dart", &["dart"]),
    ("lua", &["lua"]),
];
const KNOWN_TOOLS: &[&str] = &[
    "edit",
    "multiedit",
    "write",
    "read",
    "grep",
    "glob",
    "webfetch",
    "websearch",
    "notebookedit",
    "apply_patch",
];
const TWO_WORD_COMMANDS: &[&str] = &[
    "git push",
    "git commit",
    "git merge",
    "git rebase",
    "git checkout",
    "git switch",
    "git reset",
    "npm run",
    "npm test",
    "npm install",
    "npm ci",
    "pnpm test",
    "pnpm run",
    "pnpm install",
    "yarn test",
    "yarn add",
    "cargo test",
    "cargo build",
    "cargo check",
    "go test",
    "go build",
    "docker compose",
    "docker build",
    "uv run",
    "uv sync",
    "poetry run",
    "bundle exec",
    "npx tsc",
    "npx jest",
    "npx vitest",
];
const SINGLE_COMMANDS: &[&str] = &[
    "pytest",
    "vitest",
    "jest",
    "mocha",
    "tsc",
    "eslint",
    "ruff",
    "prettier",
    "biome",
    "mypy",
    "pyright",
    "cargo",
    "docker",
    "kubectl",
    "terraform",
    "gradle",
    "mvn",
    "prisma",
    "alembic",
    "playwright",
    "cypress",
    "rg",
    "fd",
    "psql",
    "sqlite3",
    "curl",
    "python3",
    "python",
    "pip",
    "pip3",
    "uv",
    "poetry",
    "pnpm",
    "yarn",
    "bun",
    "deno",
    "make",
    "cmake",
];

/// Terms used to decide when a rule is relevant (prompt overlap or an upcoming tool call).
/// A command too short to count as a word, such as `ls` or `gh`, where the sentence runs it.
fn short_command(situation: &str) -> Option<&str> {
    re!(r#"(?i)(?:^|[ (])(?:use|uses|using|run|runs|running|call|calls|calling|execute|executing)[ ]+(?:the[ ]+)?[`'"]?(ls|rm|cp|mv|cd|ln|dd|df|du|ps|nc|ip|sh|tr|wc|fd|rg|gh|jq|uv|az|go)(?:$|[ ,`'")])"#)
        .captures(situation.trim())
        .map(|found| found[1])
}

pub fn rule_triggers(parsed: &ParsedRule, pattern: Option<&Pattern>) -> Triggers {
    // A rule made of the user's words is about whatever they name.
    let situation = words_of(&parsed.text).unwrap_or(&parsed.situation);
    let lower = situation.to_lowercase();
    let mut heads: Vec<String> = Vec::new();
    let mut tools: Vec<String> = Vec::new();
    let mut extensions: Vec<String> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    let first_two = |s: &str| s.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    if let Some(p) = pattern {
        if !p.command_head.is_empty() {
            heads.push(first_two(&p.command_head));
        }
        if !p.tool.is_empty() && !p.tool.eq_ignore_ascii_case("bash") {
            tools.push(p.tool.to_lowercase());
        }
    }
    for tool in KNOWN_TOOLS {
        if !matches!(*tool, "read" | "write") && contains_word(&lower, tool) {
            tools.push((*tool).to_owned());
        }
    }
    for g in re!(r"`([^`]+)`").captures_all(situation) {
        let code = g[1].trim();
        let looks_like_file = re!(r"(?i)[\\/]|\.[a-z0-9]{1,6}$").is_match(code);
        if looks_like_file && !code.contains(char::is_whitespace) {
            if re!(r"(?i)^\*?\.[a-z0-9]{1,6}$").is_match(code) {
                extensions.push(code.trim_start_matches('*').trim_start_matches('.').to_lowercase());
            } else {
                paths.push(code.strip_prefix("./").unwrap_or(code).to_owned());
            }
            continue;
        }
        let head = first_two(code).to_lowercase();
        if !head.is_empty() && !KNOWN_TOOLS.contains(&head.as_str()) {
            heads.push(head);
        }
    }
    // Common command-line tools are picked up even without backticks, so reminders fire reliably.
    let plain = re!(r"`[^`]*`").replace_all(&lower, " ");
    let spaced = re!(r"\s+").replace_all(&plain, " ");
    for pair in TWO_WORD_COMMANDS {
        if contains_word(&spaced, pair) {
            heads.push((*pair).to_owned());
        }
    }
    for exe in SINGLE_COMMANDS {
        let covered = heads.iter().any(|h| h == exe || h.starts_with(&format!("{exe} ")));
        if !covered && contains_word(&plain, exe) {
            heads.push((*exe).to_owned());
        }
    }
    // "use pnpm" is to be heard again when `npm install` is about to run.
    for family in [
        &["npm", "pnpm", "yarn", "bun"][..],
        &["pip", "pip3", "uv", "poetry"],
        &["jest", "vitest", "mocha"],
    ] {
        if words_of(&parsed.text).is_some() && heads.iter().any(|h| family.contains(&h.as_str())) {
            heads.extend(family.iter().map(|h| (*h).to_owned()));
            // Test runners are mostly run through npx, which names them second.
            if family.contains(&"jest") {
                heads.extend(family.iter().map(|h| format!("npx {h}")));
            }
        }
    }
    if contains_word(&plain, "ripgrep") {
        heads.push("rg".to_owned());
    }
    if let Some(name) = short_command(situation) {
        let name = name.to_lowercase();
        if !heads.iter().any(|h| *h == name || h.starts_with(&format!("{name} "))) {
            heads.push(name);
        }
    }
    for g in re!(r"(?:^|[\s(])\*?\.([a-z0-9]{1,6})(?-u:\b)").captures_all(&lower) {
        extensions.push(g[1].to_owned());
    }
    for (language, exts) in LANGUAGE_EXTENSIONS {
        let is_letter = |c: char| c.is_ascii_lowercase() || c == '#';
        let named = lower.match_indices(language).any(|(i, _)| {
            !lower[..i].chars().next_back().is_some_and(is_letter)
                && !lower[i + language.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_lowercase())
        });
        if named {
            extensions.extend(exts.iter().map(|e| (*e).to_owned()));
        }
    }
    // A rule about running a command without choosing a directory is not about `cd` itself.
    let at_root = lower.contains("without a `cd`");
    if at_root {
        heads.retain(|h| h != "cd");
    }
    Triggers {
        keywords: tokenize(situation, 12),
        command_heads: unique(heads),
        tools: unique(tools),
        extensions: unique(extensions),
        paths: unique(paths),
        at_root,
        ..Triggers::default()
    }
}

#[cfg(test)]
mod tests {
    use super::reworded;

    #[test]
    fn a_later_choice_for_the_same_thing_replaces_the_earlier_one() {
        for (old, new) in [
            (
                "always use tabs for indentation",
                "from now on always use spaces for indentation",
            ),
            ("always use pnpm, never npm", "from now on use npm, not pnpm"),
            ("we use pnpm here, not npm", "no, always use pnpm in this project"),
            ("use jest for the tests", "from now on use vitest for the tests"),
            ("always use single quotes", "always use double quotes"),
            (
                "always write commit messages in English",
                "from now on write commit messages in German",
            ),
            ("always use pnpm", "stop always using pnpm"),
            ("always use uv instead of pip", "Actually, from now on use pip, not uv."),
            ("run the tests against postgres 15", "run the tests against postgres 16"),
            ("always squash before merging", "never squash before merging"),
            (
                "このプロジェクトでは pnpm を使ってください",
                "このプロジェクトでは yarn を使ってください",
            ),
            (
                "we use black for formatting python",
                "we switched to ruff, use ruff format instead of black from now on",
            ),
            (
                "we deploy with terraform",
                "we don't deploy with terraform anymore, we use pulumi",
            ),
            ("always squash merge PRs", "from now on use rebase merges for PRs"),
            (
                "always run go test ./... before you commit",
                "you don't need to run the tests before committing anymore",
            ),
            (
                "always ask before installing packages",
                "you don't need to ask before installing packages anymore",
            ),
            ("мы используем pnpm", "теперь мы используем yarn"),
            ("wir benutzen hier pnpm", "ab jetzt benutzen wir hier yarn"),
            (
                "usamos tabs neste projeto",
                "a partir de agora usamos espaços neste projeto",
            ),
        ] {
            assert!(reworded(old, new), "{old} -> {new}");
        }
    }

    #[test]
    fn an_exception_or_another_matter_stands_beside_it() {
        for (old, new) in [
            ("we use pnpm here", "in the docs folder use npm"),
            (
                "never edit the generated files in src/gen",
                "never edit the generated files in src/api",
            ),
            ("use vitest for unit tests", "use jest for e2e tests"),
            ("run npm test before pushing", "we use pnpm here"),
            ("always use pnpm", "never use npm"),
            (
                "always write tests with vitest",
                "never write tests that hit the network",
            ),
            ("always use pnpm", "always use tabs"),
            ("never touch the files in api/v1", "never touch the files in api/v2"),
            (
                "never edit migration 0012, it is already applied",
                "never edit migration 0013, it is already applied",
            ),
            ("we never change the v1 endpoints", "we never change the v2 endpoints"),
            ("always use pnpm", "in the legacy package use npm instead of pnpm"),
            ("we use uv here", "use pip for the legacy script"),
        ] {
            assert!(!reworded(old, new), "{old} -> {new}");
        }
    }
}
