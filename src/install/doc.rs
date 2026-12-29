//! JSON that is edited and written back as the user had it: keys in their order, numbers and strings
//! as written, the same indentation, line endings and byte order mark. serde_json alone would sort
//! the keys and round large integers.

use serde_json::Value;

pub const BOM: char = '\u{feff}';

#[derive(Clone, PartialEq)]
pub enum Node {
    Object(Vec<Member>),
    Array(Vec<Node>),
    /// A string, number, boolean or null, as written.
    Scalar(String),
}

#[derive(Clone, PartialEq)]
pub struct Member {
    /// The key as written, with its quotes.
    written: String,
    pub key: String,
    pub value: Node,
}

impl Member {
    pub fn new(key: &str, value: Node) -> Member {
        Member {
            written: Value::from(key).to_string(),
            key: key.to_owned(),
            value,
        }
    }
}

impl Node {
    /// `None` unless the text is one JSON value.
    pub fn parse(text: &str) -> Option<Node> {
        // serde_json checks the syntax and bounds the nesting, so reading it again cannot go wrong.
        serde_json::from_str::<Value>(text).ok()?;
        Some(read(text, &mut 0))
    }

    pub fn from_value(value: &Value) -> Node {
        read(&value.to_string(), &mut 0)
    }

    pub fn members(&self) -> Option<&Vec<Member>> {
        match self {
            Node::Object(members) => Some(members),
            _ => None,
        }
    }

    pub fn members_mut(&mut self) -> Option<&mut Vec<Member>> {
        match self {
            Node::Object(members) => Some(members),
            _ => None,
        }
    }

    pub fn items(&self) -> Option<&Vec<Node>> {
        match self {
            Node::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn items_mut(&mut self) -> Option<&mut Vec<Node>> {
        match self {
            Node::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The last member of that name, which is the one a parser keeps.
    pub fn get(&self, key: &str) -> Option<&Node> {
        self.members()?.iter().rev().find(|m| m.key == key).map(|m| &m.value)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Node> {
        self.members_mut()?
            .iter_mut()
            .rev()
            .find(|m| m.key == key)
            .map(|m| &mut m.value)
    }

    /// The text of a string.
    pub fn text(&self) -> Option<String> {
        match self {
            Node::Scalar(written) => serde_json::from_str(written).ok(),
            _ => None,
        }
    }

    fn write(&self, out: &mut String, indent: &str, depth: usize) {
        let line = |out: &mut String, depth: usize| {
            out.push('\n');
            out.push_str(&indent.repeat(depth));
        };
        match self {
            Node::Scalar(written) => out.push_str(written),
            Node::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, depth + 1);
                    item.write(out, indent, depth + 1);
                }
                if !items.is_empty() {
                    line(out, depth);
                }
                out.push(']');
            }
            Node::Object(members) => {
                out.push('{');
                for (i, member) in members.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    line(out, depth + 1);
                    out.push_str(&member.written);
                    out.push_str(": ");
                    member.value.write(out, indent, depth + 1);
                }
                if !members.is_empty() {
                    line(out, depth);
                }
                out.push('}');
            }
        }
    }
}

/// The end of the string that starts at `at`, after its closing quote.
fn string_end(bytes: &[u8], mut at: usize) -> usize {
    at += 1;
    while at < bytes.len() && bytes[at] != b'"' {
        at += if bytes[at] == b'\\' { 2 } else { 1 };
    }
    (at + 1).min(bytes.len())
}

/// Reads the value at `at` of text already known to be valid.
fn read(text: &str, at: &mut usize) -> Node {
    let bytes = text.as_bytes();
    let skip = |at: &mut usize| {
        while bytes.get(*at).is_some_and(|b| b" \t\r\n,:".contains(b)) {
            *at += 1;
        }
    };
    skip(at);
    let start = *at;
    match bytes.get(start) {
        Some(b'{') => {
            *at += 1;
            let mut members = Vec::new();
            loop {
                skip(at);
                if bytes.get(*at) != Some(&b'"') {
                    break;
                }
                let end = string_end(bytes, *at);
                let written = text[*at..end].to_owned();
                *at = end;
                members.push(Member {
                    key: serde_json::from_str(&written).unwrap_or_default(),
                    written,
                    value: read(text, at),
                });
            }
            *at += 1;
            Node::Object(members)
        }
        Some(b'[') => {
            *at += 1;
            let mut items = Vec::new();
            loop {
                skip(at);
                if bytes.get(*at).is_none_or(|&b| b == b']') {
                    break;
                }
                items.push(read(text, at));
            }
            *at += 1;
            Node::Array(items)
        }
        Some(b'"') => {
            *at = string_end(bytes, start);
            Node::Scalar(text[start..*at].to_owned())
        }
        _ => {
            while bytes.get(*at).is_some_and(|b| !b" \t\r\n,]}".contains(b)) {
                *at += 1;
            }
            Node::Scalar(text[start..*at].to_owned())
        }
    }
}

/// How a file was laid out.
pub struct Style {
    bom: bool,
    indent: String,
    crlf: bool,
    last_newline: bool,
}

impl Style {
    /// The style of `text`, which may be empty.
    pub fn of(text: &str) -> Style {
        let body = text.strip_prefix(BOM).unwrap_or(text);
        let indent = body
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| &line[..line.len() - line.trim_start_matches([' ', '\t']).len()])
            .find(|indent| !indent.is_empty())
            .unwrap_or("  ");
        Style {
            bom: text.starts_with(BOM),
            indent: indent.to_owned(),
            crlf: body.contains("\r\n"),
            last_newline: body.trim().is_empty() || body.ends_with('\n'),
        }
    }

    pub fn render(&self, node: &Node) -> String {
        let mut out = String::new();
        node.write(&mut out, &self.indent, 0);
        if self.last_newline {
            out.push('\n');
        }
        // A JSON string holds no line break, so every one here is layout.
        if self.crlf {
            out = out.replace('\n', "\r\n");
        }
        if self.bom {
            out.insert(0, BOM);
        }
        out
    }
}
