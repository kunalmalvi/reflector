//! Compiling a pattern costs far more than searching a hook's text with it, and most texts cannot
//! match most patterns. So [`crate::text::Re`] compiles a pattern only once it meets a text holding
//! one of the literal strings that every match of the pattern contains. Results are unchanged.
//!
//! The reader below knows the part of the syntax this crate uses. At anything else it gives up, and
//! the pattern is compiled as usual.

use std::iter::Peekable;
use std::str::Chars;

/// Literals of which a match contains at least one, ignoring the case of ASCII letters.
type Needs = Option<Vec<String>>;

/// Longer texts are not looked through: compiling then costs little in comparison.
const LONGEST_SCANNED: usize = 16 * 1024;

/// The literals one of which every match of `pattern` contains, if there are any to be found.
pub(crate) fn required(pattern: &str) -> Needs {
    // Ignoring case folds the letters of every script, which a search for bytes does not: in such a
    // pattern only ASCII counts as literal.
    let folds = pattern.match_indices("(?").any(|(at, _)| {
        let flags = pattern[at + 2..].chars();
        flags
            .take_while(|c| c.is_ascii_alphabetic() || *c == '-')
            .any(|c| c == 'i')
    });
    let read: String = pattern
        .chars()
        .map(|c| if folds && !c.is_ascii() { '.' } else { c })
        .collect();
    let mut chars = read.chars().peekable();
    let needs = alternation(&mut chars).ok()?;
    chars.next().is_none().then_some(needs)?
}

/// Whether `text` may hold a match of a pattern that needs one of `literals`.
pub(crate) fn may_match(literals: &[String], text: &str) -> bool {
    // Ignoring case, these two letters also match `s` and `k`.
    text.len() > LONGEST_SCANNED
        || text.contains(['\u{17f}', '\u{212a}'])
        || literals
            .iter()
            .any(|l| contains_ignoring_case(text.as_bytes(), l.as_bytes()))
}

fn contains_ignoring_case(text: &[u8], literal: &[u8]) -> bool {
    let Some((&first, rest)) = literal.split_first() else {
        return true;
    };
    let upper = first.to_ascii_uppercase();
    text.windows(literal.len())
        .any(|w| (w[0] == first || w[0] == upper) && w[1..].eq_ignore_ascii_case(rest))
}

/// Syntax this reader does not know.
struct Unread;

enum Atom {
    Literal(char),
    Group(Needs),
    /// A class or an assertion.
    Other,
    /// `(?i)` and the like, which match nothing.
    Flags,
}

fn alternation(chars: &mut Peekable<Chars>) -> Result<Needs, Unread> {
    let mut any = concatenation(chars)?;
    while chars.next_if_eq(&'|').is_some() {
        let branch = concatenation(chars)?;
        // Every branch must need something, or the whole needs nothing.
        any = any.zip(branch).map(|(mut all, more)| {
            all.extend(more);
            all
        });
    }
    Ok(any)
}

/// The more selective of two requirements that both hold.
fn better(a: Needs, b: Needs) -> Needs {
    let worth = |n: &Vec<String>| (n.iter().map(String::len).min(), std::cmp::Reverse(n.len()));
    match (a, b) {
        (Some(a), Some(b)) => Some(if worth(&b) > worth(&a) { b } else { a }),
        (a, b) => a.or(b),
    }
}

fn concatenation(chars: &mut Peekable<Chars>) -> Result<Needs, Unread> {
    let mut best = None;
    // Literals that follow one another in every match.
    let mut run = String::new();
    let flush = |run: &mut String, best: &mut Needs| {
        if !run.is_empty() {
            *best = better(best.take(), Some(vec![std::mem::take(run)]));
        }
    };
    while !matches!(chars.peek(), None | Some('|' | ')')) {
        let atom = atom(chars)?;
        if matches!(atom, Atom::Flags) {
            continue;
        }
        let (least, once) = repetition(chars)?;
        match atom {
            Atom::Literal(c) if least > 0 => {
                run.push(c.to_ascii_lowercase());
                if !once {
                    flush(&mut run, &mut best);
                }
            }
            Atom::Group(needs) if least > 0 => {
                flush(&mut run, &mut best);
                best = better(best, needs);
            }
            _ => flush(&mut run, &mut best),
        }
    }
    flush(&mut run, &mut best);
    Ok(best)
}

fn atom(chars: &mut Peekable<Chars>) -> Result<Atom, Unread> {
    Ok(match chars.next().ok_or(Unread)? {
        '\\' => match chars.next().ok_or(Unread)? {
            'b' | 'B' | 'A' | 'z' | 's' | 'S' | 'd' | 'D' | 'w' | 'W' | 'n' | 't' | 'r' => Atom::Other,
            // `\<` and `\>` are word boundaries, not the characters.
            c if c.is_ascii_punctuation() && c != '<' && c != '>' => Atom::Literal(c),
            _ => return Err(Unread),
        },
        '[' => {
            chars.next_if_eq(&'^');
            chars.next_if_eq(&']');
            loop {
                match chars.next().ok_or(Unread)? {
                    ']' => break Atom::Other,
                    '\\' => {
                        chars.next();
                    }
                    '[' => return Err(Unread),
                    _ => {}
                }
            }
        }
        '(' => {
            if chars.next_if_eq(&'?').is_some() {
                loop {
                    match chars.next().ok_or(Unread)? {
                        ':' => break,
                        ')' => return Ok(Atom::Flags),
                        'i' | 'm' | 's' | 'R' | 'U' | 'u' | '-' => {}
                        _ => return Err(Unread),
                    }
                }
            }
            let needs = alternation(chars)?;
            chars.next_if_eq(&')').ok_or(Unread)?;
            Atom::Group(needs)
        }
        '.' | '^' | '$' => Atom::Other,
        '*' | '+' | '?' | '{' => return Err(Unread),
        c => Atom::Literal(c),
    })
}

/// The least number of times the atom just read occurs, and whether it occurs exactly once.
fn repetition(chars: &mut Peekable<Chars>) -> Result<(u32, bool), Unread> {
    let found = match chars.peek() {
        Some('*' | '?') => (0, false),
        Some('+') => (1, false),
        Some('{') => {
            chars.next();
            let mut digits = String::new();
            while let Some(d) = chars.next_if(char::is_ascii_digit) {
                digits.push(d);
            }
            let least = digits.parse().map_err(|_| Unread)?;
            let range = chars.next_if_eq(&',').is_some();
            while chars.next_if(char::is_ascii_digit).is_some() {}
            if chars.peek() != Some(&'}') {
                return Err(Unread);
            }
            (least, least == 1 && !range)
        }
        _ => return Ok((1, true)),
    };
    chars.next();
    // Lazy repetition.
    chars.next_if_eq(&'?');
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use regex_automata::meta::Regex;

    use super::*;

    fn needs(pattern: &str) -> Vec<String> {
        required(pattern).unwrap_or_default()
    }

    #[test]
    fn literals_are_those_every_match_has() {
        assert_eq!(needs(r"(?i)^\s*[/$]reflector(?:-ai-agent)?"), ["reflector"]);
        assert_eq!(needs(r"(?-u:\b)(?:gh[pousr]_x|github_pat_y)"), ["gh", "github_pat_y"]);
        assert_eq!(needs(r"ab+cd"), ["ab"]);
        assert_eq!(needs(r"abc?de"), ["ab"]);
        assert_eq!(needs(r"ab{2,}c(xyz)*"), ["ab"]);
        assert_eq!(needs(r"\.(exe|cmd)$"), ["exe", "cmd"]);
        for none in [r"a|\d+", r"(?:abc)?", r"\s+", r"[a-z]+", r"(?x) a b", r"\p{L}abc"] {
            assert_eq!(required(none), None, "{none}");
        }
    }

    /// Every pattern written in the sources.
    fn patterns() -> Vec<String> {
        fn visit(dir: &Path, out: &mut Vec<String>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, out);
                    continue;
                }
                // Not this file: the syntax above is not meant to compile. Nor what is not source.
                if path.ends_with("prefilter.rs") || path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                // Every raw string literal; those that are not patterns do no harm here.
                let source = fs::read_to_string(&path).unwrap();
                for (hashes, close) in [("r\"", "\""), ("r#\"", "\"#")] {
                    for (at, _) in source.match_indices(hashes) {
                        let body = &source[at + hashes.len()..];
                        if let Some(end) = body.find(close) {
                            out.push(body[..end].to_owned());
                        }
                    }
                }
            }
        }
        let mut out = Vec::new();
        visit(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
        out
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    /// A string that is likely to match: independent of the reader above, and checked against the
    /// real engine, so that a mistake here only loses coverage.
    fn sample(p: &[char], at: &mut usize, random: &mut Random) -> String {
        let mut branches = vec![String::new()];
        while *at < p.len() && p[*at] != ')' {
            let c = p[*at];
            *at += 1;
            let piece_start = *at - 1;
            let mut piece = match c {
                '|' => {
                    branches.push(String::new());
                    continue;
                }
                '\\' => {
                    *at += 1;
                    match p.get(*at - 1) {
                        Some('s') => " ".to_owned(),
                        Some('n') => "\n".to_owned(),
                        Some('d') => "7".to_owned(),
                        Some('w') => "q".to_owned(),
                        Some('S') => "z".to_owned(),
                        Some('b' | 'B' | 'A' | 'z') | None => String::new(),
                        Some(other) => other.to_string(),
                    }
                }
                '[' => {
                    let negated = p.get(*at) == Some(&'^');
                    *at += usize::from(negated);
                    let from = *at;
                    *at += 1;
                    while *at < p.len() && p[*at] != ']' {
                        *at += if p[*at] == '\\' { 2 } else { 1 };
                    }
                    let members: Vec<char> = p[from..(*at).min(p.len())]
                        .iter()
                        .copied()
                        .filter(|c| !"\\-".contains(*c))
                        .collect();
                    *at += 1;
                    let pool: Vec<char> = if negated {
                        "aZ3_ .:/\"'x=".chars().filter(|c| !members.contains(c)).collect()
                    } else {
                        members
                    };
                    pool.get(random.below(pool.len().max(1)))
                        .map_or_else(String::new, char::to_string)
                }
                '(' => {
                    if p.get(*at) == Some(&'?') {
                        while *at < p.len() && p[*at] != ':' && p[*at] != ')' {
                            *at += 1;
                        }
                        *at += 1;
                        if p.get(*at - 1) == Some(&')') {
                            continue;
                        }
                    }
                    let inner = sample(p, at, random);
                    *at += 1;
                    inner
                }
                '.' => "a".to_owned(),
                '^' | '$' => String::new(),
                c => c.to_string(),
            };
            let times = match p.get(*at) {
                Some('?') => random.below(2),
                Some('*') => random.below(3),
                Some('+') => 1 + random.below(2),
                Some('{') => {
                    let least: String = p[*at + 1..].iter().take_while(|c| c.is_ascii_digit()).collect();
                    while *at < p.len() && p[*at] != '}' {
                        *at += 1;
                    }
                    least.parse().unwrap_or(1) + random.below(2)
                }
                _ => {
                    branches.last_mut().unwrap().push_str(&piece);
                    continue;
                }
            };
            *at += 1;
            *at += usize::from(p.get(*at) == Some(&'?'));
            // Repeated groups and classes are drawn anew each time.
            let mut repeated = String::new();
            for _ in 0..times {
                repeated.push_str(&piece);
                if matches!(c, '(' | '[') {
                    let mut again = piece_start;
                    let end = *at;
                    let one: Vec<char> = p[..end].to_vec();
                    piece = sample_one(&one, &mut again, random);
                }
            }
            branches.last_mut().unwrap().push_str(&repeated);
        }
        branches.swap_remove(random.below(branches.len()))
    }

    /// The group or class starting at `at`, without what follows it.
    fn sample_one(p: &[char], at: &mut usize, random: &mut Random) -> String {
        let mut depth = 0;
        let start = *at;
        let mut end = start;
        let mut class = false;
        while end < p.len() {
            match p[end] {
                '\\' => end += 1,
                '[' => class = true,
                ']' if class => class = false,
                '(' if !class => depth += 1,
                ')' if !class => depth -= 1,
                _ => {}
            }
            end += 1;
            if depth == 0 && !class {
                break;
            }
        }
        sample(&p[start..end.min(p.len())], &mut 0, random)
    }

    #[test]
    fn no_match_is_missed() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let patterns = patterns();
        let (mut filtered, mut checked) = (0, 0);
        for pattern in &patterns {
            let (Some(literals), Ok(regex)) = (required(pattern), Regex::new(pattern)) else {
                continue;
            };
            filtered += 1;
            let chars: Vec<char> = pattern.chars().collect();
            for i in 0..600 {
                let mut text = sample(&chars, &mut 0, &mut random);
                if i % 3 == 1 {
                    text = text.to_uppercase();
                }
                if i % 2 == 1 {
                    text = format!("x. {text} .y");
                }
                if regex.is_match(&text) {
                    checked += 1;
                    assert!(may_match(&literals, &text), "{pattern}\n{literals:?}\n{text:?}");
                }
            }
        }
        // The sampler has to reach the patterns for the above to mean anything.
        assert!(filtered > 100, "{filtered} patterns filtered");
        assert!(checked > filtered * 100, "{checked} matches from {filtered} patterns");
    }

    #[test]
    fn other_scripts_count_unless_case_is_ignored() {
        assert_eq!(needs("всегда|必ず"), ["всегда", "必ず"]);
        assert_eq!(required("(?i)всегда|必ず"), None);
        assert!(may_match(&needs("siempre|必ず"), "テストを必ず書く"));
        assert!(!may_match(&needs("siempre|必ず"), "add a settings page"));
    }

    #[test]
    fn folded_letters_are_not_filtered_out() {
        let literals = needs("(?i)task");
        for text in ["TASK", "ta\u{17f}k", "tas\u{212a}"] {
            assert!(may_match(&literals, text) && Regex::new("(?i)task").unwrap().is_match(text));
        }
        assert!(!may_match(&literals, "tsk"));
    }
}
