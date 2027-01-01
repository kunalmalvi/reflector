//! Whether a message says how work is to be done from now on, in any language.
//!
//! A small linear model over letter and word sequences, trained by `examples/train_intent.rs` from
//! `data/intent/`. It runs in microseconds, needs no network, and gives the same answer whatever AI
//! model the harness runs: saving a correction must not depend on how good that model is.

use std::sync::LazyLock;

/// The size of the weight table: features are hashed into it.
pub const BUCKETS: usize = 1 << 19;
/// A message scoring above this is taken as a standing instruction.
pub const SAVE: f32 = 1.2;
/// Above this there is so little doubt that the user's own words are kept for the project, though
/// they say nothing such as "always".
pub const KEEP: f32 = 2.6;
/// A rule the model draws from a message scoring below this waits for the user: it reads like a
/// request for this task only.
pub const DOUBT: f32 = -3.0;
/// A message worded as an order ("never …", "from now on …") counts above this.
const ORDERED: f32 = -2.0;

/// More of a message than this says nothing further about what kind of message it is.
const READ: usize = 300;

static MODEL: LazyLock<Model> = LazyLock::new(|| Model::read(include_bytes!("intent.bin")));

/// The trained weights: a bias, the size of one step, and a signed byte for each bucket.
pub struct Model {
    bias: f32,
    step: f32,
    weights: &'static [u8],
}

impl Model {
    fn read(bytes: &'static [u8]) -> Model {
        let number = |at: usize| {
            bytes
                .get(at..at + 4)
                .and_then(|b| b.try_into().ok())
                .map_or(0.0, f32::from_le_bytes)
        };
        Model {
            bias: number(0),
            step: number(4),
            weights: bytes.get(8..).unwrap_or_default(),
        }
    }

    fn score(&self, features: &[u32]) -> f32 {
        let sum: i64 = features
            .iter()
            .map(|&f| i64::from(self.weights.get(f as usize).map_or(0, |&b| b as i8)))
            .sum();
        #[allow(clippy::cast_precision_loss)]
        let (sum, count) = (sum as f32, features.len().max(1) as f32);
        self.bias + sum * self.step / count.sqrt()
    }
}

/// Lower case, one space between words, one kind of apostrophe, and every number alike.
fn normal(text: &str) -> Vec<char> {
    let mut out = vec![' '];
    for c in text.trim().chars().take(READ).flat_map(char::to_lowercase) {
        let c = match c {
            '’' | '‘' => '\'',
            c if c.is_whitespace() => ' ',
            c if c.is_numeric() => '0',
            c => c,
        };
        let repeated = out.last() == Some(&c) && matches!(c, ' ' | '0');
        if !repeated {
            out.push(c);
        }
    }
    out.push(' ');
    out
}

/// FNV-1a over a kind of feature and its letters.
fn bucket(kind: u8, parts: &[&[char]]) -> u32 {
    let mut hash = 0x811c_9dc5_u32;
    let mut add = |byte: u8| hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    add(kind);
    for part in parts {
        for &c in *part {
            for byte in u32::from(c).to_le_bytes() {
                add(byte);
            }
        }
        add(0);
    }
    hash % (BUCKETS as u32)
}

/// The features of a message, each once.
pub fn features(text: &str) -> Vec<u32> {
    let chars = normal(text);
    let mut out = Vec::with_capacity(chars.len() * 6);
    for n in 1..=4 {
        out.extend(chars.windows(n).map(|gram| bucket(n as u8, &[gram])));
    }
    let words: Vec<&[char]> = chars
        .split(|c| !(c.is_alphanumeric() || *c == '\''))
        .filter(|w| !w.is_empty())
        .collect();
    out.extend(words.iter().map(|w| bucket(10, &[w])));
    out.extend(words.windows(2).map(|pair| bucket(11, pair)));
    // How a message opens and ends says much about whether it asks, orders or states.
    if let Some(first) = words.first() {
        out.push(bucket(12, &[first]));
        if let Some(second) = words.get(1) {
            out.push(bucket(13, &[first, second]));
        }
    }
    if let Some(last) = words.last() {
        out.push(bucket(14, &[last]));
    }
    // Words a few apart ("never … without"), and how each sentence opens.
    out.extend(words.windows(3).map(|w| bucket(21, &[w[0], w[2]])));
    out.extend(words.windows(4).map(|w| bucket(22, &[w[0], w[3]])));
    for sentence in chars.split(|c| matches!(c, '.' | '!' | ';' | ',' | '。' | '，' | '、')) {
        let mut opening = sentence
            .split(|c| !(c.is_alphanumeric() || *c == '\''))
            .filter(|w| !w.is_empty());
        if let Some(first) = opening.next() {
            out.push(bucket(23, &[first]));
            if let Some(second) = opening.next() {
                out.push(bucket(24, &[first, second]));
            }
        }
    }
    let end = chars.len().saturating_sub(4);
    out.push(bucket(15, &[&chars[end..]]));
    let asks = chars.iter().rev().take(3).any(|c| matches!(c, '?' | '？' | '؟'));
    if asks {
        out.push(bucket(16, &[]));
    }
    let length = match chars.len() {
        0..=14 => 0,
        15..=40 => 1,
        41..=100 => 2,
        _ => 3,
    };
    out.push(bucket(17 + length, &[]));
    out.sort_unstable();
    out.dedup();
    out
}

/// How strongly a message reads as a standing instruction: above 0 is more likely than not.
pub fn score(text: &str) -> f32 {
    MODEL.score(&features(text))
}

/// Whether a message is a standing instruction. A question never is one. `ordered` says that it is
/// worded as an order for every time, which lowers what the model has to be sure of.
pub fn standing(text: &str, ordered: bool) -> bool {
    !text.trim_end().ends_with(['?', '？', '؟']) && score(text) > if ordered { ORDERED } else { SAVE }
}

/// The score of the sentence that reads most like a standing instruction: a message can ask for a
/// task and say how all tasks are to be done.
pub fn best_score(text: &str) -> f32 {
    text.split(['.', '!', ';', '\n', '。', '！', '；'])
        .filter(|sentence| !sentence.trim().is_empty())
        .map(score)
        .fold(score(text), f32::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn features_do_not_depend_on_case_spacing_or_numbers() {
        assert_eq!(features("Use  Port 8080 here"), features("use port 42 here"));
    }

    #[test]
    fn odd_input_is_read_without_a_panic() {
        for text in ["", " ", "?", "é", "日", "\u{0}", &"a".repeat(100_000), "İİİİ"] {
            assert!(score(text).is_finite(), "{text:?}");
        }
    }
}
