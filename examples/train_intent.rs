//! Trains the model in `src/intent.bin` from `data/intent/train.tsv`, and reports how it does on
//! `data/intent/dev.tsv`: `cargo run --release --example train_intent`.
//!
//! The same input always gives the same model.

use std::fs;

use reflector::intent::{features, BUCKETS};

const EPOCHS: usize = 30;
const RATE: f32 = 0.6;
const DECAY: f32 = 2e-6;
/// An ordinary message saved as a rule does more harm than a rule missed.
const OTHER_WEIGHT: f32 = 1.3;

struct Example {
    features: Vec<u32>,
    standing: bool,
    lang: String,
    text: String,
}

/// Lines of `1` or `0` (a standing instruction or not), a tab, the message, and perhaps its language.
fn load(path: &str) -> Vec<Example> {
    fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (label, text) = (fields.next()?, fields.next()?);
            Some(Example {
                features: features(text),
                standing: label == "1",
                lang: fields.next().unwrap_or_default().to_owned(),
                text: text.to_owned(),
            })
        })
        .collect()
}

fn value(features: &[u32]) -> f32 {
    1.0 / (features.len().max(1) as f32).sqrt()
}

struct Weights {
    bias: f32,
    table: Vec<f32>,
}

impl Weights {
    fn score(&self, features: &[u32]) -> f32 {
        let sum: f32 = features.iter().map(|&f| self.table[f as usize]).sum();
        self.bias + sum * value(features)
    }
}

/// AdaGrad on the logistic loss, over the examples in a fixed pseudo-random order.
fn train(data: &[Example]) -> Weights {
    let mut weights = Weights {
        bias: 0.0,
        table: vec![0.0; BUCKETS],
    };
    let mut seen = vec![1e-6_f32; BUCKETS];
    let mut bias_seen = 1e-6_f32;
    let mut order: Vec<usize> = (0..data.len()).collect();
    let mut random = 0x2545_f491_4f6c_dd1d_u64;
    for _ in 0..EPOCHS {
        for i in (1..order.len()).rev() {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            order.swap(i, (random % (i as u64 + 1)) as usize);
        }
        for &i in &order {
            let example = &data[i];
            let score = weights.score(&example.features).clamp(-30.0, 30.0);
            let mut error = 1.0 / (1.0 + (-score).exp()) - f32::from(u8::from(example.standing));
            if !example.standing {
                error *= OTHER_WEIGHT;
            }
            bias_seen += error * error;
            weights.bias -= RATE * error / bias_seen.sqrt();
            let v = value(&example.features);
            for &f in &example.features {
                let f = f as usize;
                let slope = error * v + DECAY * weights.table[f];
                seen[f] += slope * slope;
                weights.table[f] -= RATE * slope / seen[f].sqrt();
            }
        }
    }
    weights
}

/// Rounded to a signed byte per bucket, as the program reads it.
fn pack(weights: &Weights) -> (Vec<u8>, Weights) {
    let mut sizes: Vec<f32> = weights.table.iter().map(|w| w.abs()).filter(|&w| w > 0.0).collect();
    sizes.sort_by(f32::total_cmp);
    // The rare largest weights are cut to the range, so that the many small ones keep their detail.
    let largest = sizes.get(sizes.len() * 999 / 1000).copied().unwrap_or(1.0);
    let step = largest / 127.0;
    let rounded: Vec<i8> = weights
        .table
        .iter()
        .map(|w| (w / step).round().clamp(-127.0, 127.0) as i8)
        .collect();
    let mut bytes = Vec::with_capacity(8 + BUCKETS);
    bytes.extend(weights.bias.to_le_bytes());
    bytes.extend(step.to_le_bytes());
    bytes.extend(rounded.iter().map(|&w| w as u8));
    let as_read = Weights {
        bias: weights.bias,
        table: rounded.iter().map(|&w| f32::from(w) * step).collect(),
    };
    (bytes, as_read)
}

fn report(name: &str, weights: &Weights, data: &[Example]) {
    println!("\n{name}: {} messages", data.len());
    println!("  above   precision   recall   ordinary messages taken");
    for cut in [-1.0, 0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 4.0] {
        let (mut hit, mut false_hit, mut standing, mut other) = (0, 0, 0, 0);
        for example in data {
            let said = weights.score(&example.features) > cut;
            standing += usize::from(example.standing);
            other += usize::from(!example.standing);
            hit += usize::from(said && example.standing);
            false_hit += usize::from(said && !example.standing);
        }
        println!(
            "  {cut:5.1}   {:8.1}%  {:6.1}%   {false_hit} of {other}",
            100.0 * hit as f32 / (hit + false_hit).max(1) as f32,
            100.0 * hit as f32 / standing.max(1) as f32,
        );
    }
}

fn by_language(weights: &Weights, data: &[Example], cut: f32) {
    let mut languages: Vec<&str> = data.iter().map(|e| e.lang.as_str()).collect();
    languages.sort_unstable();
    languages.dedup();
    println!("\nBy language, above {cut}: found of standing, taken of ordinary");
    for lang in languages {
        let of = |standing: bool| data.iter().filter(move |e| e.lang == lang && e.standing == standing);
        let said = |e: &&Example| weights.score(&e.features) > cut;
        println!(
            "  {lang}: {}/{}  {}/{}",
            of(true).filter(said).count(),
            of(true).count(),
            of(false).filter(said).count(),
            of(false).count(),
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = load("data/intent/train.tsv");
    let (bytes, weights) = pack(&train(&data));
    fs::write("src/intent.bin", &bytes).expect("cannot write src/intent.bin");
    println!("trained on {} messages; wrote {} bytes", data.len(), bytes.len());
    let scored = args.get(1).map_or("data/intent/dev.tsv", String::as_str);
    let held = load(scored);
    report(scored, &weights, &held);
    by_language(&weights, &held, 1.5);
    if args.iter().any(|a| a == "--mistakes") {
        for example in &held {
            let score = weights.score(&example.features);
            if (score > 1.5) != example.standing
                && (example.standing && score < 0.0 || !example.standing && score > 1.5)
            {
                println!("{:5.1} {} {}", score, u8::from(example.standing), example.text);
            }
        }
    }
}
