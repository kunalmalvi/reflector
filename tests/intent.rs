//! How well standing instructions are told from other messages, on messages written apart from the
//! ones the detector learned from. `cargo test --release --test intent -- --nocapture` prints the
//! figures. The floors are what the README states, less a little room.

use std::collections::BTreeMap;
use std::fs;

use reflector::detect::{detect_correction, for_good};

struct Score {
    standing: usize,
    other: usize,
    found: usize,
    wrong: usize,
    kept: usize,
    wrongly_kept: usize,
}

/// What the hooks decide for each message of a file of `label<TAB>message<TAB>language` lines.
fn decide(name: &str) -> Score {
    let data = fs::read_to_string(format!("{}/data/intent/{name}.tsv", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let mut all = Score {
        standing: 0,
        other: 0,
        found: 0,
        wrong: 0,
        kept: 0,
        wrongly_kept: 0,
    };
    let mut languages: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for line in data.lines() {
        let mut fields = line.split('\t');
        let (standing, text) = (fields.next() == Some("1"), fields.next().unwrap());
        let language = fields.next().unwrap_or("");
        let saved = detect_correction(text).is_some_and(|d| d.instruction && d.typed);
        let kept = saved && for_good(text);
        if standing {
            all.standing += 1;
            all.found += usize::from(saved);
            all.kept += usize::from(kept);
            let found = languages.entry(language).or_default();
            found.0 += usize::from(saved);
            found.1 += 1;
        } else {
            all.other += 1;
            all.wrong += usize::from(saved);
            all.wrongly_kept += usize::from(kept);
        }
    }
    let part = |n: usize, of: usize| 100.0 * n as f64 / of.max(1) as f64;
    println!(
        "{name}: {} instructions, {} other messages, {} languages",
        all.standing,
        all.other,
        languages.len()
    );
    println!(
        "  saved: {:.1}% of instructions, {:.1}% of other messages; precision {:.1}%",
        part(all.found, all.standing),
        part(all.wrong, all.other),
        part(all.found, all.found + all.wrong),
    );
    println!(
        "  kept for the project: {:.1}% of instructions, {:.1}% of other messages",
        part(all.kept, all.standing),
        part(all.wrongly_kept, all.other),
    );
    let by_language: Vec<String> = languages.iter().map(|(l, (f, n))| format!("{l} {f}/{n}")).collect();
    println!("  found by language: {}", by_language.join(", "));
    all
}

/// How many messages of a file would be kept for the project without any model.
fn decide_kept(name: &str) -> usize {
    let data = fs::read_to_string(format!("{}/data/intent/{name}.tsv", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let messages = data.lines().filter_map(|line| line.split('\t').nth(1));
    let kept: Vec<&str> = messages
        .filter(|text| detect_correction(text).is_some_and(|d| d.instruction && d.typed) && for_good(text))
        .collect();
    let saved = |text: &&str| detect_correction(text).is_some_and(|d| d.instruction && d.typed);
    let all = data.lines().filter_map(|line| line.split('\t').nth(1));
    println!(
        "{name}: {} saved for the session, {} kept for the project: {kept:?}",
        all.filter(saved).count(),
        kept.len()
    );
    kept.len()
}

fn hold_to(name: &str, least_found: usize, most_wrong: usize) {
    let all = decide(name);
    assert!(
        all.found * 100 >= all.standing * least_found,
        "{name}: found {} of {}",
        all.found,
        all.standing
    );
    assert!(
        all.wrong * 1000 <= all.other * most_wrong,
        "{name}: saved {} of {} other messages",
        all.wrong,
        all.other
    );
}

#[test]
fn instructions_are_told_from_other_messages() {
    // Percent of instructions found, and other messages saved per thousand, at the least and most.
    hold_to("dev", 86, 25);
    hold_to("test", 85, 25);
    hold_to("test-more", 80, 25);
    // Limits on the task in hand, which must not become rules for later ones.
    let task = decide_kept("task-only");
    assert_eq!(task, 0, "a limit on one task was kept for the project");
}
