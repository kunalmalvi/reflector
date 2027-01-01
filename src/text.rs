//! Text helpers shared by the detector, rule validator and CLI: regular expressions, redaction,
//! tokenising, error fingerprints, argument splitting, timestamps and hashing.
//!
//! All matching uses a linear-time engine, so no input can make a hook stall.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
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
    /// For short texts: compiled without the engines that only pay off over long ones, which takes
    /// a hook's process a fifth less time.
    short: OnceLock<Regex>,
    long: OnceLock<Regex>,
    /// Bytes searched so far: many short lines add up to a long text.
    searched: AtomicUsize,
}

/// Once a pattern has this much to search, it is searched with every engine.
const LONG_TEXT: usize = 16 * 1024;

impl Re {
    #[cfg(test)]
    pub(crate) fn pattern(&self) -> &str {
        &self.pattern
    }

    pub fn new(pattern: &str) -> Re {
        Re {
            pattern: pattern.into(),
            needs: crate::prefilter::required(pattern),
            short: OnceLock::new(),
            long: OnceLock::new(),
            searched: AtomicUsize::new(0),
        }
    }

    /// The compiled pattern, or `None` if it has not been needed yet and `s` cannot match it.
    fn on(&self, s: &str) -> Option<&Regex> {
        if let Some(compiled) = self.long.get() {
            return Some(compiled);
        }
        let long = self.searched.fetch_add(s.len(), Ordering::Relaxed) + s.len() > LONG_TEXT;
        if let Some(compiled) = self.short.get().filter(|_| !long) {
            return Some(compiled);
        }
        if self.short.get().is_none() {
            if let Some(needs) = &self.needs {
                if !crate::prefilter::may_match(needs, s) {
                    return None;
                }
            }
        }
        let slot = if long { &self.long } else { &self.short };
        // Patterns are literals in this crate and are exercised by the tests.
        Some(slot.get_or_init(|| {
            Regex::builder()
                .configure(Regex::config().onepass(long).hybrid(long))
                .build(&self.pattern)
                .unwrap_or_else(|e| panic!("invalid pattern {}: {e}", self.pattern))
        }))
    }

    pub fn is_match(&self, s: &str) -> bool {
        self.on(s).is_some_and(|re| re.is_match(s))
    }

    pub fn find<'a>(&self, s: &'a str) -> Option<&'a str> {
        self.on(s)?.find(s).map(|m| &s[m.range()])
    }

    pub fn find_all<'a>(&self, s: &'a str) -> Vec<&'a str> {
        self.find_iter(s).collect()
    }

    pub fn find_iter<'r, 'a: 'r>(&'r self, s: &'a str) -> impl Iterator<Item = &'a str> + 'r {
        self.on(s)
            .into_iter()
            .flat_map(move |re| re.find_iter(s))
            .map(|m| &s[m.range()])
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

/// How the user types a Reflector command. The Codex app rejects unknown `/` commands.
pub fn command_word(platform: &str) -> &'static str {
    if platform == "codex" {
        "$reflector"
    } else {
        "/reflector"
    }
}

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

/// Characters kept of each end of a very large tool output.
const HALF: usize = 20_000;

/// `clip(&redact(s))`, without scanning what is thrown away: megabytes of output cost no more than
/// kilobytes. Each end is redacted with as much again to spare, cut at a line or a space, so that no
/// credential is cut in two before it is recognised.
pub fn redact_clip(s: &str) -> String {
    // A private key is removed from its first line to its last, however far apart they are.
    if s.contains("PRIVATE KEY") {
        return clip(&redact(s));
    }
    let end = take_chars(s, HALF * 2).len();
    let start = s.len() - last_chars(s, HALF * 2).len();
    let gap = |c: char| c == '\n';
    let head = s[end..]
        .find(gap)
        .filter(|&i| i <= HALF)
        .or_else(|| s[end..].find(char::is_whitespace))
        .map_or(s.len(), |i| end + i);
    let tail = s[..start]
        .rfind(gap)
        .filter(|&i| start - i <= HALF)
        .or_else(|| s[..start].rfind(char::is_whitespace))
        .unwrap_or(0);
    if head >= tail {
        return clip(&redact(s));
    }
    format!(
        "{}\n{}",
        take_chars(&redact(&s[..head]), HALF),
        last_chars(&redact(&s[tail..]), HALF)
    )
}

/// Keeps the start and end of very large tool output; that is where errors are reported.
pub fn clip(s: &str) -> String {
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

const MARK: &str = "[redacted]";
const KEY_MARK: &str = "[redacted private key]";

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
        r"(?-u:\b)ya29\.[A-Za-z0-9_-]{20,}",
        r"(?-u:\b)dckr_(?:pat|oat)_[A-Za-z0-9_-]{20,}",
        r"(?-u:\b)shp(?:at|ca|pa|ss)_[A-Za-z0-9]{20,}",
        r"(?-u:\b)(?:gsk_|xai-)[A-Za-z0-9]{20,}",
        r"(?-u:\b)GOCSPX-[A-Za-z0-9_-]{20,}",
        r"(?-u:\b)xapp-[A-Za-z0-9-]{10,}",
        r"(?-u:\b)ATATT3[A-Za-z0-9_=-]{20,}",
        r"(?-u:\b)(?:glptt-|gldt-|glrt-|lin_api_|NRAK-)[A-Za-z0-9_-]{16,}",
        r"(?-u:\b)(?:r8_[A-Za-z0-9]{30,}|dop_v1_[0-9a-f]{40,}|hvs\.[A-Za-z0-9_-]{20,})",
        // Databricks, Doppler, Notion, Supabase, Figma, Postman, Grafana and Airtable.
        r"(?-u:\b)dapi[0-9a-f]{32}(?-u:\b)",
        r"(?-u:\b)dp\.(?:pt|st|ct|sa|scim|audit)\.[A-Za-z0-9]{30,}",
        r"(?-u:\b)ntn_[0-9][A-Za-z0-9]{35,}(?-u:\b)",
        r"(?-u:\b)sbp_[0-9a-f]{40,}(?-u:\b)",
        r"(?-u:\b)figd_[A-Za-z0-9_-]{40,}",
        r"(?-u:\b)PMAK-[A-Za-z0-9-]{50,}",
        r"(?-u:\b)glsa_[A-Za-z0-9]{32}_[0-9a-f]{8}(?-u:\b)",
        r"(?-u:\b)glc_eyJ[A-Za-z0-9+/=_-]{20,}",
        r"(?-u:\b)pat[A-Za-z0-9]{14}\.[0-9a-f]{64}(?-u:\b)",
        // Perplexity, age and Square.
        r"(?-u:\b)pplx-[A-Za-z0-9]{32,}(?-u:\b)",
        r"(?-u:\b)AGE-SECRET-KEY-1[0-9A-Za-z]{40,}",
        r"(?-u:\b)sq0(?:atp|csp)-[A-Za-z0-9_-]{22,}",
        // Twilio and Mailgun keys.
        r"(?-u:\b)(?:SK|key-)[0-9a-f]{32}(?-u:\b)",
        // Telegram bots: the id, a colon and the key, often written straight after `bot` in a URL.
        r"[0-9]{8,12}:AA[A-Za-z0-9_-]{30,}",
    ]
    .iter()
    .map(|p| Re::new(p))
    .collect()
});

/// A secret-looking value has a digit (or a symbol); plain prose such as "required" does not.
fn has_digit(value: &str) -> bool {
    value.chars().take(201).any(|c| c.is_ascii_digit())
}

/// Looks generated rather than written: a digit, base64 characters or case changes in a long run.
fn looks_generated(value: &str) -> bool {
    let value = value.trim_end_matches(['.', '-', '/']);
    has_digit(value)
        || value.contains('+')
        || value.ends_with('=')
        || (value.len() >= 16 && re!(r"[a-z][A-Z]").is_match(value))
}

/// Values that name or describe a secret instead of being one, wherever they stand: variables,
/// placeholders, masks and the words used where an example goes.
fn stands_in(value: &str) -> bool {
    if value.len() > 100 {
        return false;
    }
    let v = value.trim_matches(|c: char| "\"'`\\()[]{}.,;:!?&|".contains(c));
    v.is_empty()
        || v.starts_with('<')
        || v.starts_with("[redacted")
        // Shell, PowerShell, Windows and CI variables, and masks. A variable's name is all one
        // case or says what it holds; `$uperSecret1` is a password.
        || re!(r"\A(?:\$\z|\$[({]|\$(?:env:)?(?:[A-Z_]+|[a-z_]+|[A-Za-z_]*(?:[Pp]assword|[Tt]oken|[Kk]ey|[Ss]ecret|[Pp]ass|[Pp]wd))\z|\$[A-Z_][A-Z0-9_]*(?:\z|[:/}])|%[A-Za-z_]+%?\z|\*+\z|[xX]{3,}\z)")
            .is_match(v)
        // Types, literals, words used where an example goes and words an error message puts after a
        // program's name (`mkpasswd: command not found`).
        || re!(r"(?i)\A(?:str|string|number|int|integer|bool|boolean|bytes|any|object|true|false|yes|no|on|off|null|nil|none|undefined|nan|required|optional|empty|missing|unset|invalid|incorrect|expired|value|example|placeholder|redacted|hidden|secret|password|passwd|token|api[_-]?key|changeme|bearer|basic|oauth2?|jwt|digest|inherit|read|write|header|authentication|authorization|credentials?|command|permission|file|directory|unknown|unrecognized|error|cannot|syntax|line|await|new|(?:your|my)[-_](?:[a-z]+[-_])*(?:token|key|password|secret|pass)(?:[-_]here)?)\z")
            .is_match(v)
        || STOPWORDS.contains(v.to_lowercase().as_str())
        // `{GITHUB_TOKEN}` in a format string.
        || re!(r#"\A["'`]?\{[A-Za-z_][A-Za-z0-9_.]*\}["'`]?\z"#).is_match(value)
}

/// A piece of code that yields a value, unquoted: `os.getenv("X")`, `config.token`,
/// `Option<String>`, `f"user:{id}"`. A password that merely looks a little like code is not.
fn is_code(value: &str) -> bool {
    // A call on something (`jwt.sign(`, `Hash::make(`, `$request->input(`) is code however it goes on.
    if re!(r#"\A\$?[A-Za-z_]\w*(?:(?:\?\.|\.|::|->)[A-Za-z_]\w*)+[(\[](?:[)\]]|[\{\[\$"'A-Za-z_0-9]|\z)"#).is_match(value)
        // `str(uuid.uuid4())`, and the parameters of a function: `(ctx) => …`.
        || re!(r"\A[A-Za-z_]\w*\([A-Za-z_]\w*(?:\.[A-Za-z_]\w*)+\(|\A\([A-Za-z_]*[,)]").is_match(value)
    {
        return true;
    }
    // A template that fills in names.
    if re!(r#"\Af["'][^"']*\{[A-Za-z_][\w.]*\}"#).is_match(value) {
        return true;
    }
    if value.len() > 100 {
        return false;
    }
    let value = value.trim_end_matches(['.', ',', ';', ':', '?', '!', '}', '&', '|', ')']);
    // A call or a lookup of one name, with nothing but names, quoted names and indexes inside.
    let call = re!(
        r#"\A[A-Za-z_]\w*(?:\((?:[A-Za-z_][\w.]*|["'][A-Za-z_][\w.-]*["']?)?|\[(?:(?:[A-Za-z_][\w.]*)?(?:[+-]?[0-9]{1,3})?|["'][A-Za-z_][\w.-]*["']?)\]?)\z"#
    );
    // A generic type.
    let generic = re!(r"\A[A-Z][A-Za-z]*<(?:[A-Z&\[]|u8|i32|str|string|number|boolean)[\w.<>\[\], &]*\z");
    // An attribute of the environment, of the settings, or one that is named for what it holds.
    let path = re!(r"\A[A-Za-z_]+(?:\??\.[A-Za-z_]+)+\z").is_match(value)
        && (re!(r"\A(?:process|import|os|ENV|env|config|settings|self|this|options|args|req|request)\??\.")
            .is_match(value)
            || value.rsplit('.').next().is_some_and(names_credential));
    let environment = re!(r"\A(?:process\.env|import\.meta\.env|os\.environ)\.[A-Z][A-Z0-9_]*\z").is_match(value);
    // `headers["token"]`, `tokens[i+1]`
    let lookup =
        re!(r#"\A[A-Za-z_][\w.]*\[(?:[A-Za-z_][\w.]*(?:[+-][0-9]{1,3})?|["'][A-Za-z_][\w.-]*["']?|[0-9]{1,3})\]?\z"#)
            .is_match(value);
    path || environment || lookup || call.is_match(value) || generic.is_match(value)
}

/// Whether an identifier such as `AWS_SECRET_ACCESS_KEY` names a credential.
/// `author` and `authorization` do not; authorization headers have their own rule.
fn names_credential(identifier: &str) -> bool {
    let lower = identifier.to_lowercase();
    // `auth_mode`, `token_url` and `secret_name` say how or where, not what.
    if re!(r"[_-](?:mode|type|method|provider|strategy|url|uri|host|endpoint|enabled|disabled|required|scope|flow|field|name|label|prompt|policy|length|expiry|expires_in|ttl|env|var|variable)$")
        .is_match(&lower)
    {
        return false;
    }
    // `max_tokens`, `tokenizer` and `token_count` are about counting words.
    if re!(r"tokeni[sz]|(?:max|min|num|total|input|output|prompt|completion)[_-]?tokens|token[_-]?(?:count|limit|length|budget|usage)")
        .is_match(&lower)
    {
        return false;
    }
    if re!(r"password|passwd|pwd|passphrase|(?:[_-]|ssh|smtp|db|mysql|redis|ftp|proxy)pass(?:$|[_-])|secret|token|api[_-]?key|access[_-]?key|account[_-]?key|private[_-]?key|client[_-]?secret|(?:master|encryption|signing|session|cookie|jwt|app|hmac|subscription)[_-]?key|client-key-data")
        .is_match(&lower)
    {
        return true;
    }
    lower
        .match_indices("auth")
        .any(|(i, _)| !re!(r"^(?:ors?|ori[sz]ation|orit(?:y|ies|ative))(?:$|[^a-z0-9_])").is_match(&lower[i + 4..]))
}

/// Replaces what follows each name, option or scheme that `head` finds (its group 1) with a marker,
/// when `hide` accepts the value. `value` must be anchored with `\A`. `hide` judges from a short look,
/// so a rejected name costs the same however long the text behind it is; the whole value is read only
/// to be replaced. That keeps the work linear.
fn redact_after(s: &str, head: &Re, value: &Re, hide: impl Fn(&[&str], &str) -> bool) -> String {
    const LOOK: usize = 200;
    let Some(regex) = head.on(s) else { return s.to_owned() };
    let mut out = String::with_capacity(s.len());
    let mut caps = regex.create_captures();
    let (mut copied, mut from) = (0, 0);
    while from <= s.len() {
        regex.search_captures(&Input::new(s).span(from..s.len()), &mut caps);
        let Some(m) = caps.get_match() else { break };
        let rest = &s[m.end()..];
        let hidden = value
            .find(take_chars(rest, LOOK))
            .filter(|look| !look.starts_with("[redacted") && hide(&groups(&caps, s), look))
            .and_then(|_| value.find(rest));
        from = match hidden {
            Some(v) => {
                out.push_str(&s[copied..m.end()]);
                out.push_str(MARK);
                copied = m.end() + v.len();
                copied
            }
            // Resume behind the name, so that a name inside the value is still found.
            None => caps.get_group(1).map_or(m.end(), |g| g.end),
        }
        .max(m.start() + 1);
        while from < s.len() && !s.is_char_boundary(from) {
            from += 1;
        }
    }
    out.push_str(&s[copied..]);
    out
}

/// The first of `positions`, which ascend, at or after `from`.
fn first_from(positions: &[usize], from: usize) -> Option<usize> {
    positions.get(positions.partition_point(|&p| p < from)).copied()
}

/// `scheme://user:password@host`. A password may hold `/` or `@` itself, so it runs to the last `@`
/// before any query that does not open a path segment (as in `/@scope/pkg`).
fn redact_url_passwords(s: &str) -> String {
    let head = re!(r#"(?i)(?-u:\b)[a-z][a-z0-9+.-]*://[^\s:/@\[\]?#"'<>]*:"#);
    let Some(regex) = head.on(s) else { return s.to_owned() };
    let mut out = String::with_capacity(s.len());
    let mut caps = regex.create_captures();
    let (mut copied, mut from) = (0, 0);
    // Where each `@`, each `@` that does not open a path segment, and each `?` or `#` are in the run
    // of text being read. They are found once per run, however many URLs start in it.
    let (mut token_end, mut ats, mut ends, mut queries) = (0, Vec::new(), Vec::new(), Vec::new());
    while from <= s.len() {
        regex.search_captures(&Input::new(s).span(from..s.len()), &mut caps);
        let Some(m) = caps.get_match() else { break };
        from = m.end();
        let start = m.end();
        if token_end <= start {
            let rest = &s[start..];
            let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '`'));
            token_end = start + end.unwrap_or(rest.len());
            (ats, ends, queries) = (Vec::new(), Vec::new(), Vec::new());
            let mut previous = ':';
            for (i, c) in s[start..token_end].char_indices() {
                match c {
                    '@' => {
                        ats.push(start + i);
                        if previous != '/' {
                            ends.push(start + i);
                        }
                    }
                    '?' | '#' => queries.push(start + i),
                    _ => {}
                }
                previous = c;
            }
        }
        let Some(first) = first_from(&ats, start) else {
            continue;
        };
        // `localhost:5173/@vite` holds a port, not a password. `2024#x@host` holds no port.
        if re!(r#"\A[0-9]{1,5}(?:[/"'<>\s]|\z|[?#](?:/|[\w.%-]+=|\z))"#).is_match(&s[start..token_end]) {
            continue;
        }
        let query = first_from(&queries, first).unwrap_or(token_end);
        let at = ends
            .get(..ends.partition_point(|&p| p < query))
            .and_then(<[usize]>::last)
            .copied()
            .filter(|&p| p >= start)
            .unwrap_or(first);
        if at == start || stands_in(&s[start..at]) {
            continue;
        }
        out.push_str(&s[copied..start]);
        out.push_str(MARK);
        copied = at;
        from = at;
    }
    out.push_str(&s[copied..]);
    out
}

/// Passwords given to particular programs and files, where only the place says what they are.
fn redact_program_passwords(input: &str) -> String {
    let mut s = input.to_owned();
    let word = re!(r#"\A[^\s"']+"#);
    if s.contains("curl") {
        let head = re!(
            r#"(?-u:\b)(curl(?:(?:[ \t]|\\\r?\n)+[^\s|;&][^\s|;]*)*?(?:[ \t]|\\\r?\n)+(?:-[a-zA-Z]*[uU]|--user|--proxy-user))(?:[ \t]+|=)?\\*["']?([^\s"':\\]*):"#
        );
        s = redact_after(&s, head, word, |g, v| {
            let ids = |x: &str| x.bytes().all(|b| b.is_ascii_digit());
            !(stands_in(v) || ids(g[2]) && ids(v))
        });
    }
    if s.contains("mysql") || s.contains("mariadb") {
        // Only the attached form: `-p 8080` asks for the password and names a database.
        // The program being run, not a directory of that name.
        let head = re!(
            r#"(?:\A|[\s;&|("'`]|bin/)((?:mysql|mariadb)[a-z-]*(?:(?:[ \t]|\\\r?\n)+[^\s|;&]+)*?(?:[ \t]|\\\r?\n)+-p)\\*["']?"#
        );
        s = redact_after(&s, head, word, |_, v| {
            // `find -name mysql -print` passes no password.
            let option = matches!(v, "rint" | "rint0" | "rintf" | "rune" | "ath" | "erm" | "arallel");
            !option && !stands_in(v) && !re!(r"\A(?:[\d.]*:)?\d+:\d+").is_match(v)
        });
    }
    if s.contains("sshpass") {
        let head = re!(r#"(?-u:\b)(sshpass(?:[ \t]+-[a-oq-zA-Z]+)*[ \t]+-p)[ \t]*\\*["']?"#);
        s = redact_after(&s, head, word, |_, v| !stands_in(v));
    }
    let given: &[(&str, &Re)] = &[
        (
            "login",
            re!(
                r#"(?-u:\b)((?:docker|podman|nerdctl|registry|az)[ \t]+login(?:[ \t]+[^\s|;&]+)*?[ \t]+-p)(?:[ \t]+|=)\\*["']?"#
            ),
        ),
        (
            "redis-cli",
            re!(r#"(?-u:\b)(redis-cli(?:[ \t]+[^\s|;&]+)*?[ \t]+-a)[ \t]+\\*["']?"#),
        ),
        // `npm config set …:_authToken X`, `aws configure set aws_secret_access_key X`.
        (
            "set",
            re!(
                r#"(?i)(?-u:\b)(config(?:ure)?[ \t]+set[ \t]+[^\s=]*(?:token|secret|password|_auth|access_key)[^\s=]*)[ \t]+\\*["']?"#
            ),
        ),
        (
            "openssl",
            re!(r#"(?-u:\b)(openssl[ \t]+enc(?:[ \t]+[^\s|;&]+)*?[ \t]+-k)[ \t]+\\*["']?"#),
        ),
        (
            "ldap",
            re!(
                r#"(?-u:\b)(ldap(?:search|add|modify|delete|whoami|passwd)(?:[ \t]+[^\s|;&]+)*?[ \t]+-w)[ \t]+\\*["']?"#
            ),
        ),
        ("--with-token", re!(r#"(--with-token[ \t]*<<<)[ \t]*\\*["']?"#)),
        (
            "http",
            re!(r#"(?-u:\b)(https?(?:[ \t]+[^\s|;&]+)*?[ \t]+(?:-a|--auth))(?:[ \t]+|=)\\*["']?[^\s"':|;&]+:"#),
        ),
        (
            "curl",
            re!(r#"(?-u:\b)(curl(?:[ \t]+[^\s|;&][^\s|;]*)*?[ \t]+(?:-b|--cookie))[ \t]+\\*["']?[\w.-]+="#),
        ),
        (
            "secret",
            re!(r#"(?-u:\b)(gh[ \t]+secret[ \t]+set(?:[ \t]+[^\s|;&]+)*?[ \t]+(?:--body|-b))(?:[ \t]+|=)\\*["']?"#),
        ),
    ];
    for (needs, head) in given {
        if s.contains(needs) {
            s = redact_after(&s, head, word, |_, v| !stands_in(v) && !v.starts_with('-'));
        }
    }
    if s.contains("pass") {
        // `openssl -passin pass:X`.
        s = re!(r#"(-pass(?:in|out)?[ \t]+["']?pass:)[^\s"'$<\[]+"#).replace_all(&s, "${1}[redacted]");
    }
    if s.contains("zip") {
        s = re!(r#"(?-u:\b)((?:un)?zip(?:[ \t]+-[a-zA-Z]+)*[ \t]+-P[ \t]+["']?)[^\s"'$<\[]+"#)
            .replace_all(&s, "${1}[redacted]");
    }
    if s.contains("smbclient") {
        // `smbclient -U user%password`.
        s = re!(r#"(?-u:\b)(smbclient[^\n|;&]*?[ \t]-U[ \t]*["']?[^\s"'%]+%)[^\s"'$<\[]+"#)
            .replace_all(&s, "${1}[redacted]");
    }
    if s.contains("set") {
        // `setx NAME value` and fish's `set -x NAME value`.
        s = re!(r#"(?i)(?-u:\b)((?:setx|set[ \t]+-[a-z]*x)[ \t]+(?-u:\w)*(?:token|secret|password|passwd|api_?key)(?-u:\w)*[ \t]+["']?)[^\s"'$<%\[-][^\s"']*"#)
            .replace_all(&s, "${1}[redacted]");
    }
    if s.contains("</") {
        s = re!(r"(?i)(<(?:password|secret|token|api[_-]?key)>)[^<>$\[{\n]+(</)").replace_all(&s, "${1}[redacted]${2}");
    }
    if s.contains("sudo") || s.contains("-stdin") || s.contains("--with-token") {
        // A word piped into `sudo -S` or `--password-stdin` is the password, when it looks like one.
        s = re!(r#"(?-u:\b)(echo[ \t]+["']?)[^\s"'|$<\[]*[0-9!@#%^&*][^\s"'|]*(["']?[ \t]*\|[ \t]*(?:sudo[ \t]+(?:-[a-zA-Z]+[ \t]+)*-[a-zA-Z]*S|[^|;&\n]*--(?:(?:password|token)-stdin|with-token)))"#)
            .replace_all(&s, "${1}[redacted]${2}");
    }
    // "the password is X", typed by a person.
    s = re!(r"(?i)(?-u:\b)((?:password|passwd|token|secret|api[_ -]?key) is:? )[^\s,;\[<$]*[0-9][^\s,;]{3,}")
        .replace_all(&s, "${1}[redacted]");
    // A password set down at the end of a clause, as in "the password is hunter2, use it".
    s = re!(r"(?i)(?-u:\b)((?:password|passwd|pwd) is:? +[\x22']?)[a-z]{2,}[0-9!@#$%^&*][^\s,;\x22'\[<$]*([\x22']?(?:[.,;!?)](?:\s|$)|$))")
        .replace_all(&s, "${1}[redacted]${2}");
    // Resend and Facebook keys begin like ordinary names, so the rest has to look generated.
    let mixed = |v: &str| v.chars().any(|c| c.is_ascii_digit()) && v.chars().any(|c| c.is_ascii_lowercase());
    if s.contains("re_") {
        let value = re!(r"\A[A-Za-z0-9]{8}_[A-Za-z0-9]{20,}");
        s = redact_after(&s, re!(r"(?-u:\b)(re_)"), value, |_, v| mixed(v));
    }
    if s.contains("EAA") {
        let value = re!(r"\A[A-Za-z0-9]{60,}");
        s = redact_after(&s, re!(r#"(?m)(?:^|[\s"'=:(])(EAA)"#), value, |_, v| {
            mixed(v) && v.chars().any(|c| c.is_ascii_uppercase())
        });
    }
    // "API key: X", and a row of a table that pairs the name of a secret with its value. A variable,
    // a path or a piece of code only says where the value is.
    let generated = |v: &str| {
        !stands_in(v)
            && !is_code(v)
            && !v.starts_with(['~', '/', '.', '`'])
            && !v.contains("env.")
            && v.chars().any(|c| c.is_ascii_digit())
            // Long, or mixed as generated keys are: `base64url_encoded` is neither.
            && (v.len() >= 24 || v.chars().any(|c| c.is_ascii_uppercase()) && v.chars().any(|c| c.is_ascii_lowercase()))
            && !v
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    };
    let word = re!(r"\A[^\s,;\[<$|]{8,}");
    s = redact_after(
        &s,
        re!(r"(?i)(?-u:\b)(api key|access token|secret key|access key|client secret)[ \t]*:[ \t]+"),
        word,
        |_, v| generated(v),
    );
    if s.contains('|') {
        let cell = re!(
            r"(?i)\|[ \t]*(password|passwd|token|secret|api[_ -]?key|access[_ -]?key|client[_ -]?secret)[ \t]*\|[ \t]*"
        );
        s = redact_after(&s, cell, word, |_, v| generated(v));
    }
    // SQL: `PASSWORD 'x'` and `IDENTIFIED BY 'x'`.
    s = re!(r"(?i)(?-u:\b)((?:(?:with|encrypted|unencrypted|(?:user|role)[ \t]+[^ \t\n']+)[ \t]+password|identified[ \t]+by)[ \t]+)'[^'\n<$%{\[][^'\n]*'")
        .replace_all(&s, "${1}'[redacted]'");
    if s.contains("password") {
        // netrc: `machine host login me password X`, on one line or several.
        let entry = re!(
            r"(?-u:\b)((?:machine[ \t\r\n]+(?:[^\s]*[.:][^\s]*|localhost)[ \t\r\n]+(?:(?:login|account)[ \t\r\n]+[^\s]+[ \t\r\n]+){0,2}|default[ \t\r\n]+login[ \t\r\n]+[^\s]+[ \t\r\n]+)password)[ \t\r\n]+"
        );
        s = redact_after(&s, entry, word, |_, v| !stands_in(v));
        let login = re!(r"(?-u:\b)(login[ \t\r\n]+[^\s]+[ \t\r\n]+password)[ \t\r\n]+");
        let generated = |v: &str| !stands_in(v) && v.chars().any(|c| c.is_ascii_digit() || "!@#$%^&*".contains(c));
        s = redact_after(&s, login, word, |_, v| generated(v));
        let own_line = re!(r"(?m)^[ \t]*(password)[ \t]+");
        s = redact_after(&s, own_line, re!(r"(?m)\A[^\s]{4,}[ \t\r]*$"), |_, v| {
            generated(v.trim_end())
        });
    }
    s
}

/// Every value in a `Cookie:` or `Set-Cookie:` header, not only the first.
fn redact_cookies(s: &str) -> String {
    let header = re!(r#"(?i)(?-u:\b)(?:set-)?cookie:[^\r\n"']+"#);
    let pair = re!(r#"([ :;\t])((?-u:[\w.-])+=)[^\s;"'\[]{8,}"#);
    let (mut out, mut copied) = (String::with_capacity(s.len()), 0);
    for found in header.find_iter(s) {
        let at = found.as_ptr() as usize - s.as_ptr() as usize;
        out.push_str(&s[copied..at]);
        let mut rest = 0;
        for g in pair.captures_all(found) {
            let start = g[0].as_ptr() as usize - found.as_ptr() as usize;
            // Attributes of the cookie, not its value.
            let attribute = matches!(
                g[2].to_ascii_lowercase().as_str(),
                "path=" | "domain=" | "expires=" | "max-age=" | "samesite=" | "priority="
            );
            if !attribute {
                out.push_str(&found[rest..start]);
                out.push_str(g[1]);
                out.push_str(g[2]);
                out.push_str(MARK);
                rest = start + g[0].len();
            }
        }
        out.push_str(&found[rest..]);
        copied = at + found.len();
    }
    out.push_str(&s[copied..]);
    out
}

/// Removes obvious credentials. Mistake logs quote prompts and error output, so this runs before
/// anything touches disk. Takes time in proportion to the length of the text.
pub fn redact(input: &str) -> String {
    let mut s = input.to_owned();
    for pattern in TOKEN_PATTERNS.iter() {
        s = pattern.replace_all(&s, MARK);
    }
    s = re!(r"-----BEGIN [A-Z ]*PRIVATE KEY(?: BLOCK)?-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY(?: BLOCK)?-----|$)")
        .replace_all(&s, KEY_MARK);
    s = re!(r"(?i)(hooks\.slack\.com/services/|discord(?:app)?\.com/api/webhooks/|hooks\.zapier\.com/hooks/catch/|\.office\.com/webhook/)[A-Za-z0-9_/@.-]{10,}")
        .replace_all(&s, "${1}[redacted]");
    // `https://TOKEN@host`: a token where the user name goes.
    s = re!(r"(?i)(https?://)[0-9a-f]{32,}@").replace_all(&s, "${1}[redacted]@");
    s = redact_cookies(&s);
    s = redact_after(
        &s,
        re!(r#"(?i)(?-u:\b)(authorization)\\*["']?[ \t]*[:=][ \t]*\\*["']?(?:(bearer|basic|token|apikey|bot)[ \t]+)?"#),
        re!(r#"\A[^\s"',;\\]{8,}"#),
        |g, v| !stands_in(v) && (!g[2].is_empty() || has_digit(v) && !is_code(v)),
    );
    s = redact_after(
        &s,
        re!(r"(?i)(?-u:\b)(bearer|basic)[ \t]+"),
        re!(r"\A[A-Za-z0-9._~+/=-]{12,}"),
        |_, v| looks_generated(v),
    );
    if s.contains("--") {
        s = redact_after(
            &s,
            re!(
                r"(?i)(--(?:[a-z0-9]+-)*(?:password|passwd|pass|passphrase|token|secret|api-?key|access-?key|private-key))[ \t]+"
            ),
            re!(r#"\A(?:"[^"]*"|'[^']*'|"[^\n]*|'[^\n]*|[^\s"'$<-][^\s"']{3,})"#),
            |_, v| {
                let quoted = v.starts_with(['"', '\'']);
                let secret = quoted || v.chars().any(|c| c.is_ascii_digit() || "!@#$%^&*".contains(c));
                secret && !stands_in(v)
            },
        );
    }
    s = redact_program_passwords(&s);
    if s.contains('=') && s.contains(['?', '&']) {
        // Query parameters end at `&`, and some are credentials only there.
        s = redact_after(
            &s,
            re!(
                r"(?i)(?:[?&]|&amp;)(key|sig|pass|(?-u:[\w-])*(?:signature|token|secret|password|passwd|api[_-]?key))="
            ),
            re!(r#"\A[^&\s#"'`<>\\]+"#),
            |_, v| !stands_in(v) && (v.len() >= 8 || has_digit(v)),
        );
    }
    if s.contains("://") {
        s = redact_url_passwords(&s);
    }
    // `name = value`, in the spellings of shells, config files, JSON (also escaped) and code.
    redact_after(
        &s,
        re!(
            r#"(?i)(?-u:\b)((?-u:[\w-])*?(?:password|passwd|pwd|passphrase|pass|secret|token|api[_-]?key|access[_-]?key|account[_-]?key|private[_-]?key|client[_-]?secret|(?:master|encryption|signing|session|cookie|jwt|app|hmac|subscription)[_-]?key|client-key-data|auth)(?-u:[\w-])*)\\*["']?\]?\s*(?:(?::[ \t]*|[ \t]+)(?:string|str|&str)[ \t]*=|===|!==|==|!=|:=|=>|=|:)\s*"#
        ),
        re!(
            r#"\A(?:\\+"(?:[^"\\]|\\+[^"\\])*\\+"|\\+'(?:[^'\\]|\\+[^'\\])*\\+'|"[^"]*"|'[^']*'|"[^\n]*|'[^\n]*|\\+["'][^\n]*|[^\s,;]+)"#
        ),
        |g, v| {
            let name = g[1].to_ascii_lowercase();
            let path = v.trim_start_matches(['"', '\'']);
            let is_path = path.starts_with('/') || path.starts_with("./") || path.starts_with("~/");
            // `PWD=/home/x` and `token_file=/run/x` say where, not what.
            let location =
                (matches!(name.as_str(), "pwd" | "oldpwd") || re!(r"(?:file|path|dir)$").is_match(&name)) && is_path;
            // `cached_tokens: 12` and `auth_count = 0` are tallies.
            let tally = (name.ends_with("tokens") || name.ends_with("count"))
                && v.trim_end_matches([',', '}', ']', ')'])
                    .bytes()
                    .all(|b| b.is_ascii_digit());
            // A value ending in a colon is the next name, not a secret.
            let next_name = v.len() < 80 && v.ends_with(':');
            let password = ["password", "passwd", "pwd", "secret", "passphrase"]
                .iter()
                .any(|word| name.contains(word))
                || re!(r"pass(?:$|[_-])").is_match(&name);
            let unquoted = !v.starts_with(['"', '\'', '\\']);
            // `auth::tests`, `npm run auth:check` and `token:user:1` are names, and
            // `auth: AuthConfig` names a type.
            let namespace = v.starts_with(':')
                || (!password
                    && unquoted
                    && ((g[0].ends_with(':') && re!(r"\A[A-Za-z][A-Za-z_-]*(?::[A-Za-z0-9_*-]+)*\z").is_match(v))
                        || (name.ends_with("auth") && re!(r"\A(?:[A-Z][a-z]+){2,}\z").is_match(v))));
            // `SESSION_KEY = 'cart'` names a place to look; a key itself looks generated.
            let plain_key = re!(r"(?:master|encryption|signing|session|cookie|jwt|app|hmac|subscription)[_-]?key")
                .is_match(&name)
                && !password
                && !looks_generated(v.trim_matches(['"', '\'', ';', ',']));
            let code = unquoted && is_code(v);
            !location
                && !tally
                && !next_name
                && !namespace
                && !code
                && !plain_key
                && !stands_in(v)
                && names_credential(g[1])
        },
    )
}

/// Redacts the start of a long text, for places that keep only a short excerpt of it. The cut falls
/// on white space well past `max` characters, so a credential across the excerpt's end is seen whole.
pub fn redact_start(input: &str, max: usize) -> String {
    const MARGIN: usize = 4_000;
    let cut = input
        .char_indices()
        .nth(max.saturating_add(MARGIN))
        .and_then(|(i, _)| input[i..].find(char::is_whitespace).map(|j| i + j));
    redact(cut.map_or(input, |i| &input[..i]))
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
    // What was redacted says nothing about the situation.
    let lower = input.to_lowercase().replace(KEY_MARK, " ").replace(MARK, " ");
    let mut out: Vec<String> = Vec::new();
    for raw in re!(r"[a-z0-9][a-z0-9_./-]*[a-z0-9]|[a-z0-9]").find_iter(&lower) {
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

/// `==== FAILURES ====`, `____ test_x ____` or a bare rule: decoration of a report, not a reason.
fn is_banner(line: &str) -> bool {
    let rule = |c: char| "=_*~!#-─━═⎯".contains(c);
    let titled =
        line.chars().take_while(|&c| rule(c)).count() >= 4 && line.chars().rev().take_while(|&c| rule(c)).count() >= 4;
    // Or nothing but the rule itself, and the carets under a traceback line.
    titled || (line.chars().count() >= 3 && line.chars().all(|c| rule(c) || c == '^' || c == ' '))
}

/// Totals and headings that say something failed without saying what.
fn is_summary(line: &str) -> bool {
    re!(r"^(?:Tests?:|Test Suites:|Test Files |test result:|collected [0-9]+ items?|error: test failed, to rerun|failures:|FAIL(?:\s+\S+(?:\s+(?:\([0-9.]+ ?m?s\)|[0-9.]+m?s|\[[^\]]*\]))?)?$|[0-9]+ (?:failed|passed|errors?)(?-u:\b)[^:]* in [0-9.]+m?s|● (?:Test suite failed to run|Console)|# )")
        .is_match(line)
}

/// The line of an error message that says what went wrong.
pub fn first_error_line(text: &str) -> String {
    let all = error_lines(text);
    let lines: Vec<&String> = all.iter().filter(|l| !is_banner(l)).collect();
    let find = |re: &Re| lines.iter().find(|l| re.is_match(l) && !is_summary(l)).copied();
    let error_line = re!(
        r"(?i)(error|exception|traceback|fatal|failed|failure|not found|no such|denied|cannot|can't|unable|invalid|unknown|unrecognized|illegal|missing|undefined|refused|timed? ?out|panicked|syntax|^\S+\.[a-z]+:[0-9]+:[0-9]+: )"
    );
    // A Python traceback ends with the exception.
    let raised = || {
        let traced = lines.iter().any(|l| l.starts_with("Traceback (most recent call last)"));
        traced
            .then(|| {
                let cause = re!(r"^[\w.]*(?:Error|Exception|Exit|Interrupt)(?::|$)");
                lines.iter().rev().find(|l| cause.is_match(l)).copied()
            })
            .flatten()
    };
    let holds = |marks: &[&str]| marks.iter().any(|m| text.contains(m));
    // Test runners name what failed on lines of their own: pytest's summary and `E` lines, then
    // go, cargo, vitest and jest.
    holds(&["::"])
        .then(|| find(re!(r"^(?:FAILED|ERROR) \S+::")))
        .flatten()
        .or_else(|| {
            holds(&["E "])
                .then(|| {
                    find(re!(
                        r"^E\s+(?:[A-Za-z0-9_.]*(?:Error|Exception|Exit|Interrupt|Warning)(?-u:\b)|Failed:|fixture )"
                    ))
                })
                .flatten()
        })
        .or_else(|| {
            holds(&["FAIL", "●"])
                .then(|| find(re!(r"^(?:--- FAIL: |test .+ \.\.\. FAILED$|FAIL +\S+ +> |● )")))
                .flatten()
        })
        .or_else(raised)
        .or_else(|| find(error_line))
        .or_else(|| lines.iter().find(|l| error_line.is_match(l)).copied())
        .or_else(|| find(re!(r"^E\s{2,}")))
        .or_else(|| lines.first().copied())
        .or_else(|| all.first())
        .cloned()
        .unwrap_or_default()
}

/// The first failing test a runner names (pytest, go, cargo, vitest, jest).
fn failing_test(text: &str) -> Option<String> {
    if !["FAIL", "::", "●", "___", "stdout ----"]
        .iter()
        .any(|mark| text.contains(mark))
    {
        return None;
    }
    let lines = error_lines(text);
    let first = |re: &Re| lines.iter().find_map(|l| re.captures(l).map(|g| g[1].to_owned()));
    let named = first(re!(r"^(?:FAILED|ERROR) (\S+::.+?)(?: - .*)?$"))
        .or_else(|| first(re!(r"^(\S+::\S+) (?:FAILED|ERROR)(?-u:\b)")))
        .or_else(|| first(re!(r"^test (.+?) \.\.\. FAILED$")))
        .or_else(|| first(re!(r"^---- (\S+) stdout ----$")))
        .or_else(|| first(re!(r"^FAIL +(\S+(?: +> +.+?)+)(?: +\d+ ?m?s)?$")));
    if named.is_some() {
        return named;
    }
    let go = re!(r"^--- FAIL: (\S+)");
    if let Some(mut test) = first(go) {
        // A parent is reported before the subtest that failed.
        for line in &lines {
            if let Some(g) = go.captures(line) {
                if g[1].strip_prefix(test.as_str()).is_some_and(|sub| sub.starts_with('/')) {
                    test = g[1].to_owned();
                }
            }
        }
        return Some(test);
    }
    // Jest names the file and the test on separate lines.
    let jest = lines
        .iter()
        .any(|l| re!(r"^(?:FAIL |Tests: |Test Suites: )").is_match(l));
    if jest {
        let other = re!(r"^● (?:Console|Test suite failed to run|Validation|Deprecation)");
        let test = lines
            .iter()
            .filter(|l| !other.is_match(l))
            .find_map(|l| l.strip_prefix("● "));
        if let Some(test) = test {
            let file = first(re!(r"^FAIL +(\S+)")).unwrap_or_default();
            return Some(format!("{file} {test}"));
        }
    }
    // Pytest without its summary: the heading over the traceback.
    first(re!(r"^_{3,} ((?:(?-u:\w)+\.)*test(?-u:\w)*(?:\[.*\])?) _{3,}$"))
}

/// Replaces the parts of an error line that differ between retries.
pub fn normalize_error(line: &str) -> String {
    let mut s = take_chars(line, 600).to_lowercase();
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

/// Reduces an error message to a stable fingerprint so the "same" error is recognised across
/// retries even when paths, line numbers, ids or quoted values differ.
pub fn fingerprint_error(text: &str) -> String {
    let Some(test) = failing_test(text) else {
        return normalize_error(&first_error_line(text));
    };
    // The test is what failed: two tests are two mistakes, whatever their assertions print. One word,
    // so that two names which share words do not count as similar.
    let test = re!(r" \(line \d+\)").replace_all(&test, "").to_lowercase();
    let readable: String = test
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_./-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("failed::{}_{}", fnv1a_hex(&test), last_chars(&readable, 80))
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
    // The length of `s` without closing punctuation. It is kept between rounds, because measuring it
    // in each one takes quadratic time on a long run of quotes and dots.
    let bare_len = |s: &str| s.trim_end_matches(['.', '!']).len();
    let mut bare = bare_len(s);
    while let Some((open, close)) = PAIRS.iter().find(|(open, _)| s.starts_with(open)) {
        s = &s[open.len()..];
        bare = bare.saturating_sub(open.len());
        if let Some(inner) = s.strip_suffix(close).or_else(|| s[..bare].strip_suffix(close)) {
            s = inner.trim_end();
            bare = bare_len(s);
        }
        let trimmed = s.trim_start();
        bare = bare.saturating_sub(s.len() - trimmed.len());
        s = trimmed;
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
