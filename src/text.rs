//! Text helpers shared by the detector, rule validator and CLI: regular expressions, redaction,
//! tokenising, error fingerprints, argument splitting, timestamps and hashing.
//!
//! All matching uses a linear-time engine, so no input can make a hook stall.

use std::collections::HashSet;
use std::sync::{LazyLock, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use regex_automata::meta::Regex;
use regex_automata::util::captures::Captures;
use regex_automata::Input;

/// A pattern, compiled when a text first calls for it. Use the [`re!`] macro to declare one.
pub struct Re {
    pattern: Box<str>,
    /// Literals one of which every match holds (see `prefilter`).
    needs: Option<Vec<String>>,
    compiled: OnceLock<Regex>,
}

impl Re {
    pub fn new(pattern: &str) -> Re {
        Re {
            pattern: pattern.into(),
            needs: crate::prefilter::required(pattern),
            compiled: OnceLock::new(),
        }
    }

    /// The compiled pattern, or `None` if it has not been needed yet and `s` cannot match it.
    fn on(&self, s: &str) -> Option<&Regex> {
        if self.compiled.get().is_none() {
            if let Some(needs) = &self.needs {
                if !crate::prefilter::may_match(needs, s) {
                    return None;
                }
            }
        }
        // Patterns are literals in this crate and are exercised by the tests.
        Some(self.compiled.get_or_init(|| {
            Regex::new(&self.pattern).unwrap_or_else(|e| panic!("invalid pattern {}: {e}", self.pattern))
        }))
    }

    pub fn is_match(&self, s: &str) -> bool {
        self.on(s).is_some_and(|re| re.is_match(s))
    }

    pub fn find<'a>(&self, s: &'a str) -> Option<&'a str> {
        self.on(s)?.find(s).map(|m| &s[m.range()])
    }

    pub fn find_all<'a>(&self, s: &'a str) -> Vec<&'a str> {
        let Some(re) = self.on(s) else { return Vec::new() };
        re.find_iter(s).map(|m| &s[m.range()]).collect()
    }

    /// Groups of the first match; index 0 is the whole match.
    pub fn captures<'a>(&self, s: &'a str) -> Option<Vec<&'a str>> {
        let re = self.on(s)?;
        let mut caps = re.create_captures();
        re.captures(s, &mut caps);
        caps.is_match().then(|| groups(&caps, s))
    }

    pub fn captures_all<'a>(&self, s: &'a str) -> Vec<Vec<&'a str>> {
        let Some(re) = self.on(s) else { return Vec::new() };
        re.captures_iter(s).map(|c| groups(&c, s)).collect()
    }

    pub fn split<'a>(&self, s: &'a str) -> Vec<&'a str> {
        let Some(re) = self.on(s) else { return vec![s] };
        re.split(s).map(|span| &s[span.start..span.end]).collect()
    }

    /// Replaces every match; `$1` and `${1}` in `replacement` refer to groups.
    pub fn replace_all(&self, s: &str, replacement: &str) -> String {
        let Some(re) = self.on(s) else { return s.to_owned() };
        let mut out = String::with_capacity(s.len());
        let mut last = 0;
        for caps in re.captures_iter(s) {
            let Some(m) = caps.get_match() else { continue };
            out.push_str(&s[last..m.start()]);
            out.push_str(&caps.interpolate_string(s, replacement));
            last = m.end();
        }
        out.push_str(&s[last..]);
        out
    }

    /// Replaces the matches `decide` accepts. After a rejected match the search resumes behind group 1
    /// (the name or option before the value), so that a later match overlapping the value is still
    /// found. Resuming one character later instead would take quadratic time on long names.
    fn replace_if(&self, s: &str, mut decide: impl FnMut(&[&str], usize) -> Option<String>) -> String {
        let Some(re) = self.on(s) else { return s.to_owned() };
        let mut out = String::with_capacity(s.len());
        let mut caps = re.create_captures();
        let (mut copied, mut from) = (0, 0);
        while from <= s.len() {
            re.search_captures(&Input::new(s).span(from..s.len()), &mut caps);
            let Some(m) = caps.get_match() else { break };
            let value_start = caps.get_group(caps.group_len() - 1).map_or(m.end(), |g| g.start);
            match decide(&groups(&caps, s), value_start) {
                Some(replacement) => {
                    out.push_str(&s[copied..m.start()]);
                    out.push_str(&replacement);
                    copied = m.end();
                    from = m.end().max(m.start() + 1);
                }
                None => from = caps.get_group(1).map_or(m.end(), |g| g.end).max(m.start() + 1),
            }
            while from < s.len() && !s.is_char_boundary(from) {
                from += 1;
            }
        }
        out.push_str(&s[copied..]);
        out
    }
}

fn groups<'a>(caps: &Captures, s: &'a str) -> Vec<&'a str> {
    (0..caps.group_len())
        .map(|i| caps.get_group(i).map_or("", |g| &s[g.start..g.end]))
        .collect()
}

macro_rules! re {
    ($pattern:expr) => {{
        static RE: std::sync::LazyLock<$crate::text::Re> = std::sync::LazyLock::new(|| $crate::text::Re::new($pattern));
        &*RE
    }};
}

// ---------------------------------------------------------------- basics

/// Cuts to at most `max` characters, ending with an ellipsis when something was removed.
pub fn truncate(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        None => s.to_owned(),
        Some(_) => {
            let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
            out.push('…');
            out
        }
    }
}

pub fn take_chars(s: &str, max: usize) -> &str {
    s.char_indices().nth(max).map_or(s, |(i, _)| &s[..i])
}

pub fn last_chars(s: &str, max: usize) -> &str {
    if max == 0 {
        return "";
    }
    s.char_indices().rev().nth(max - 1).map_or(s, |(i, _)| &s[i..])
}

pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Keeps the start and end of very large tool output; that is where errors are reported.
pub fn clip(s: &str) -> String {
    const HALF: usize = 20_000;
    if s.len() <= HALF * 2 || s.chars().count() <= HALF * 2 {
        return s.to_owned();
    }
    format!("{}\n{}", take_chars(s, HALF), last_chars(s, HALF))
}

pub fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// Order-preserving de-duplication.
pub fn unique<T: Clone + Eq + std::hash::Hash>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut seen = HashSet::new();
    items.into_iter().filter(|x| seen.insert(x.clone())).collect()
}

// ---------------------------------------------------------------- redaction

/// Credentials recognised by their own shape.
static TOKEN_PATTERNS: LazyLock<Vec<Re>> = LazyLock::new(|| {
    [
        r"(?-u:\b)sk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{16,}(?-u:\b)",
        r"(?-u:\b)(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}(?-u:\b)",
        r"(?-u:\b)whsec_[A-Za-z0-9]{16,}(?-u:\b)",
        r"(?-u:\b)(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})(?-u:\b)",
        r"(?-u:\b)glpat-[A-Za-z0-9_-]{16,}",
        r"(?-u:\b)hf_[A-Za-z0-9]{30,}(?-u:\b)",
        r"(?-u:\b)SG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}",
        r"(?-u:\b)(?:AKIA|ASIA)[0-9A-Z]{16}(?-u:\b)",
        r"(?-u:\b)AIza[0-9A-Za-z_-]{35}(?-u:\b)",
        r"(?-u:\b)(?:npm_|pypi[_-])[A-Za-z0-9_-]{20,}(?-u:\b)",
        r"(?-u:\b)xox[abprs]-[A-Za-z0-9-]{10,}(?-u:\b)",
        r"(?-u:\b)eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}(?-u:\b)",
    ]
    .iter()
    .map(|p| Re::new(p))
    .collect()
});

/// A secret-looking value has a digit (or a symbol); plain prose such as "required" does not.
fn has_digit(value: &str) -> bool {
    value.chars().take(201).any(|c| c.is_ascii_digit())
}

/// Whether an identifier such as `AWS_SECRET_ACCESS_KEY` names a credential.
/// `author` and `authorization` do not; authorization headers have their own rule.
fn names_credential(identifier: &str) -> bool {
    let lower = identifier.to_lowercase();
    if re!(r"password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret")
        .is_match(&lower)
    {
        return true;
    }
    lower
        .match_indices("auth")
        .any(|(i, _)| !re!(r"^(?:ors?|ori[sz]ation)(?:$|[^a-z0-9_])").is_match(&lower[i + 4..]))
}

/// Removes obvious credentials. Mistake logs quote prompts and error output, so this runs before
/// anything touches disk.
pub fn redact(input: &str) -> String {
    let mut s = input.to_owned();
    for pattern in TOKEN_PATTERNS.iter() {
        s = pattern.replace_all(&s, "[redacted]");
    }
    s = re!(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)")
        .replace_all(&s, "[redacted private key]");
    s = re!(r"(?i)(hooks\.slack\.com/services/|discord(?:app)?\.com/api/webhooks/)[A-Za-z0-9_/-]{10,}")
        .replace_all(&s, "${1}[redacted]");
    s = re!(r#"(?i)(?-u:\b)((?:set-)?cookie:[ \t]*(?-u:[\w.-])+=)[^\s;"']{8,}"#).replace_all(&s, "${1}[redacted]");
    s = re!(r#"(?i)(?-u:\b)(authorization["']?[ \t]*[:=][ \t]*["']?(?:(?:bearer|basic|token|apikey|bot)[ \t]+)?)([^\s"',;]{8,})"#)
        .replace_if(&s, |g, _| has_digit(g[2]).then(|| format!("{}[redacted]", g[1])));
    s = re!(r"(?i)(?-u:\b)(bearer|basic)\s+[A-Za-z0-9._~+/=-]{12,}").replace_all(&s, "${1} [redacted]");
    s = re!(r#"(?i)(--(?:password|passwd|token|secret|api-?key|access-?key|client-secret|auth-token)[ \t]+)("[^"]*"|'[^']*'|[^\s"'$<-][^\s"']{3,})"#)
        .replace_if(&s, |g, _| {
            let quoted = g[2].starts_with(['"', '\'']);
            let secret = quoted || g[2].chars().take(201).any(|c| c.is_ascii_digit() || "!@#$%^&*".contains(c));
            secret.then(|| format!("{}[redacted]", g[1]))
        });
    let source = s.clone();
    s = re!(r#"(?i)(?-u:\b)((?-u:[\w-])*?(?:password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret|auth)(?-u:[\w-])*)(["']?\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s,;]+)"#)
        .replace_if(&source, |g, value_start| {
            let already = re!(r"(?i)^(?:(?:bearer|basic|token|apikey|bot)[ \t]+)?\[redacted\]")
                .is_match(&source[value_start..]);
            (!already && names_credential(g[1])).then(|| format!("{}{}[redacted]", g[1], g[2]))
        });
    re!(r"(?i)(?-u:\b)([a-z][a-z0-9+.-]*://[^\s:/@]*:)[^\s@/]+@").replace_all(&s, "${1}[redacted]@")
}

// ---------------------------------------------------------------- tokens

static STOPWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "a about above after again against all already also always am an and any are as at be because been before being
below between both but by can could did do does doing done dont don't down during each else even ever every few
for from further get got had has have having he her here hers him his how i i'd i'll i'm i've if in into is isn't
it it's its itself just let like ll me more most much must my myself need no nor not now of off on once only or
other our ours out over own please really re same say said says she should so some still such than that that's
the their them then there these they this those through to too try under until up use used using very want was
we were what what's when where which while who why will with would yes yet you you're your yours yourself
thing things stuff one ok okay sure uses using used thanks thank told tell telling mention mentioned mentioning earlier before
again actually wrong incorrect right correct time times first second third fourth fifth nth umpteenth already
asked ask asking specifically explicitly clearly literally keep keeps kept forgot forget forgetting ignored ignore
ignoring remember recall didn't doesn't don't isn't wasn't aren't won't can't cannot instead just make made
work works working broken bug bugs error errors fail fails failed failing fix fixed still nope nah yeah hey"
        .split_whitespace()
        .collect()
});

fn synonym(word: &str) -> Option<&'static str> {
    Some(match word {
        "py" | "python3" => "python",
        "js" => "javascript",
        "ts" => "typescript",
        "rb" => "ruby",
        "golang" => "go",
        "rs" => "rust",
        "yml" => "yaml",
        "k8s" => "kubernetes",
        "pg" | "postgresql" | "psql" => "postgres",
        "db" => "database",
        "repo" => "repository",
        "dir" | "folder" => "directory",
        "func" | "fn" => "function",
        "env" => "environment",
        "config" | "cfg" | "conf" => "configuration",
        "deps" | "dep" | "dependencies" => "dependency",
        "pkg" => "package",
        "msg" => "message",
        "impl" => "implementation",
        "param" | "params" => "parameter",
        "arg" | "args" => "argument",
        "tests" | "testing" => "test",
        "specs" => "spec",
        _ => return None,
    })
}

/// Light suffix stripping so "editing", "edited" and "edits" all compare as "edit".
pub fn stem(word: &str) -> String {
    if let Some(s) = synonym(word) {
        return s.to_owned();
    }
    let n = word.len();
    if word.contains(['.', '_', '/', '-']) {
        return word.to_owned();
    }
    if word.ends_with("ies") && n > 5 {
        return format!("{}y", &word[..n - 3]);
    }
    let ends = |suffixes: &[&str], w: &str| suffixes.iter().any(|s| w.ends_with(s));
    if ends(&["ss", "us", "is"], word) || n <= 3 {
        return word.to_owned();
    }
    let keeps_e = |w: &str| ends(&["ee", "ie", "ue"], w);
    if n <= 4 {
        return match word.strip_suffix('e') {
            Some(cut) if !keeps_e(word) => cut.to_owned(),
            _ => word.to_owned(),
        };
    }
    let mut w = if word.ends_with("ing") && n > 5 {
        &word[..n - 3]
    } else if ends(&["ed", "sses", "shes", "ches", "xes", "zes"], word) {
        &word[..n - 2]
    } else {
        word.strip_suffix('s').unwrap_or(word)
    }
    .to_owned();
    let bytes = w.as_bytes();
    if let [.., a, b] = bytes {
        if a == b && b"bcdfghjklmnpqrstvwxyz".contains(a) && !ends(&["ll", "ss", "zz"], &w) {
            w.pop();
        }
    }
    if let Some(s) = synonym(&w) {
        return s.to_owned();
    }
    // Drop a final "e" so "change", "changed" and "changing" meet at "chang".
    if w.len() >= 4 && w.ends_with('e') && !keeps_e(&w) {
        w.pop();
    }
    w
}

/// Content words used to decide whether two corrections are about the same situation.
pub fn tokenize(input: &str, limit: usize) -> Vec<String> {
    let lower = input.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for raw in re!(r"[a-z0-9][a-z0-9_./-]*[a-z0-9]|[a-z0-9]").find_all(&lower) {
        let tok = raw.trim_matches(['.', '/', '-']);
        let short_ok = matches!(
            tok,
            "go" | "js" | "ts" | "py" | "rb" | "c#" | "ui" | "db" | "ci" | "ai" | "vm" | "os"
        );
        if (tok.len() < 3 && !short_ok) || STOPWORDS.contains(tok) || tok.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let tok = stem(tok);
        if STOPWORDS.contains(tok.as_str()) || out.contains(&tok) {
            continue;
        }
        out.push(tok);
        if out.len() >= limit {
            break;
        }
    }
    out
}

pub struct Overlap {
    pub shared: usize,
    pub coef: f64,
    pub jaccard: f64,
}

pub fn overlap(a: &[String], b: &[String]) -> Overlap {
    let sa: HashSet<&String> = a.iter().collect();
    let sb: HashSet<&String> = b.iter().collect();
    if sa.is_empty() || sb.is_empty() {
        return Overlap {
            shared: 0,
            coef: 0.0,
            jaccard: 0.0,
        };
    }
    let shared = sa.intersection(&sb).count();
    Overlap {
        shared,
        coef: shared as f64 / sa.len().min(sb.len()) as f64,
        jaccard: shared as f64 / sa.union(&sb).count() as f64,
    }
}

// ---------------------------------------------------------------- errors

fn error_lines(text: &str) -> Vec<String> {
    re!(r"</?tool_use_error>")
        .replace_all(text, "")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !re!(r"(?i)^exit (code|status):?\s*\d+$").is_match(l))
        .map(str::to_owned)
        .collect()
}

/// The line of an error message that says what went wrong.
pub fn first_error_line(text: &str) -> String {
    let lines = error_lines(text);
    let error_line = re!(
        r"(?i)(error|exception|traceback|fatal|failed|failure|not found|no such|denied|cannot|can't|unable|invalid|unknown|unrecognized|illegal|missing|undefined|refused|timed? ?out|panicked|syntax)"
    );
    lines
        .iter()
        .find(|l| error_line.is_match(l))
        .or_else(|| lines.first())
        .cloned()
        .unwrap_or_default()
}

/// Reduces an error message to a stable fingerprint so the "same" error is recognised across
/// retries even when paths, line numbers, ids or quoted values differ.
pub fn fingerprint_error(text: &str) -> String {
    let line = first_error_line(text);
    let mut s = take_chars(&line, 600).to_lowercase();
    for (pattern, replacement) in [
        (re!(r#""[^"]*"|'[^']*'|`[^`]*`"#), "<v>"),
        (re!(r"(?:[a-z]:)?[~.]?[\\/][^\s:,)]+"), "<path>"),
        (
            re!(
                r"(?-u:\b)(?-u:[\w.-])+\.(?:m?[jt]sx?|py|rb|go|rs|java|kt|cs|cpp|c|h|json|ya?ml|toml|md|txt|lock|sh)(?-u:\b)"
            ),
            "<file>",
        ),
        (
            re!(r"(?-u:\b)0x[0-9a-f]+(?-u:\b)|(?-u:\b)[0-9a-f]{8,}(?-u:\b)"),
            "<hex>",
        ),
        (re!(r"(?-u:\d)+"), "<n>"),
        (re!(r"\s+"), " "),
    ] {
        s = pattern.replace_all(&s, replacement);
    }
    take_chars(s.trim(), 120).to_owned()
}

// ---------------------------------------------------------------- arguments

/// Minimal shell-style word splitter (quotes and backslash escapes). Used to parse
/// `/reflector add '...'` typed into a prompt without ever invoking a shell.
pub fn split_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    let mut has = false;
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else if ch == '\\' && q == '"' {
                cur.push(chars.next().unwrap_or(ch));
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            has = true;
        } else if ch.is_whitespace() {
            if has || !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            has = false;
        } else if ch == '\\' {
            cur.push(chars.next().unwrap_or(ch));
            has = true;
        } else {
            cur.push(ch);
            has = true;
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Removes quotes or emphasis wrapped around a rule. Only matching pairs go, so a rule that ends in
/// `` `dist` `` or `__init__` keeps its ending.
pub fn strip_quotes(s: &str) -> String {
    const PAIRS: [(&str, &str); 8] = [
        ("**", "**"),
        ("*", "*"),
        ("_", "_"),
        ("`", "`"),
        ("\"", "\""),
        ("'", "'"),
        ("“", "”"),
        ("‘", "’"),
    ];
    let mut s = s.trim();
    while let Some((open, close)) = PAIRS.iter().find(|(open, _)| s.starts_with(open)) {
        s = &s[open.len()..];
        let unpunctuated = s.trim_end_matches(['.', '!']);
        s = s
            .strip_suffix(close)
            .or_else(|| unpunctuated.strip_suffix(close))
            .unwrap_or(s)
            .trim();
    }
    s.to_owned()
}

/// ASCII word-boundary search, equivalent to `\bword\b`.
pub fn contains_word(haystack: &str, word: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    haystack.match_indices(word).any(|(i, _)| {
        !haystack[..i].chars().next_back().is_some_and(is_word)
            && !haystack[i + word.len()..].chars().next().is_some_and(is_word)
    })
}

// ---------------------------------------------------------------- time

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

const DAY_MS: i64 = 86_400_000;

/// Formats milliseconds since the epoch as `2026-01-31T12:00:00.000Z`.
pub fn iso_from_ms(ms: i64) -> String {
    let days = ms.div_euclid(DAY_MS);
    let rest = ms.rem_euclid(DAY_MS);
    // Civil-from-days (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

/// Reads the timestamps [`iso_from_ms`] writes.
pub fn ms_from_iso(s: &str) -> Option<i64> {
    let g = re!(r"^(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)(?:\.(\d{1,3}))?Z?$").captures(s)?;
    let n = |i: usize| g[i].parse::<i64>().unwrap_or(0);
    let (year, month, day) = (n(1), n(2), n(3));
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let millis = format!("{:0<3}", g[7]).parse::<i64>().unwrap_or(0);
    Some(days * DAY_MS + n(4) * 3_600_000 + n(5) * 60_000 + n(6) * 1000 + millis)
}

pub fn now_iso() -> String {
    iso_from_ms(now_ms())
}

// ---------------------------------------------------------------- hashing

/// 32-bit FNV-1a over UTF-16 code units, as hex.
pub fn fnv1a_hex(s: &str) -> String {
    let h = s.encode_utf16().fold(0x811c_9dc5_u32, |h, unit| {
        (h ^ u32::from(unit)).wrapping_mul(0x0100_0193)
    });
    format!("{h:x}")
}

/// SHA-256 (FIPS 180-4). Project memory files are named after the hash of the project path.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let [a, b, c, d, e, f, g, hh] = v;
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            v = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
        }
        for (x, y) in h.iter_mut().zip(v) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_published_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn timestamps_round_trip() {
        assert_eq!(iso_from_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_from_ms(951_827_696_789), "2000-02-29T12:34:56.789Z");
        for ms in [0, 951_827_696_789, 1_798_000_000_001, 4_102_444_799_999] {
            assert_eq!(ms_from_iso(&iso_from_ms(ms)), Some(ms));
        }
        assert_eq!(ms_from_iso("yesterday"), None);
    }
}
