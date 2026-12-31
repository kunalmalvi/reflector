//! Text views of one session: status, list, stats, log, export and report.

use crate::engine::guard::is_real_fix;
use crate::engine::{
    active_rules, latest_mistake, pending_patterns, recurrences_after, stopped_mistake, verdict, Verdict,
};
use crate::state::{Config, MistakeType, Mode, Pattern, PatternStatus, Rule, RuleStatus, Source, State};
use crate::text::{plural, truncate};

fn short_id(id: &str) -> String {
    if id.chars().count() > 12 {
        format!("{}…", id.chars().take(8).collect::<String>())
    } else {
        id.to_owned()
    }
}

pub(super) fn cleared_message(session_id: &str) -> String {
    format!("Cleared all mistakes and rules for session {}.", short_id(session_id))
}

pub(super) fn rule_line(state: &State, r: &Rule) -> String {
    let since = (state.clock.tool_calls - r.created_call).max(0);
    let mut bits = Vec::new();
    if r.status != RuleStatus::Active {
        bits.push(r.status.to_string());
    }
    match (r.source.as_str(), &r.memory_id, &r.pattern_id) {
        ("user", ..) => bits.push("added by you".to_owned()),
        ("memory", Some(k), _) => bits.push(format!("remembered ({k})")),
        (_, _, Some(p)) => bits.push(format!("from {p}")),
        _ => {}
    }
    if let Some(k) = r.memory_id.as_ref().filter(|_| r.source != "memory") {
        bits.push(format!("kept for project as {k}"));
    }
    bits.push(format!("applied {}x", r.applied));
    let s = plural(since.try_into().unwrap_or(0));
    bits.push(format!(
        "recurred {}x in {since} tool call{s} since added",
        r.recurrences
    ));
    if r.needs_revision {
        bits.push("NEEDS REVISION".to_owned());
    }
    let revision = r.pending_revision.as_ref().map_or_else(String::new, |text| {
        format!("\n      proposed revision (approve or reject {}): {text}", r.id)
    });
    format!("  {}  {}\n      {}{revision}", r.id, r.text, bits.join(" · "))
}

fn count_of(state: &State, kind: MistakeType) -> usize {
    state.mistakes.iter().filter(|m| m.kind == kind).count()
}

fn description<'a>(state: &'a State, p: &Pattern) -> &'a str {
    latest_mistake(state, p).map_or("", |m| &m.description)
}

pub(super) fn status(state: &State, cfg: &Config) -> String {
    let overrides = if cfg.thresholds.is_empty() {
        String::new()
    } else {
        let list: Vec<String> = cfg.thresholds.iter().map(|(t, n)| format!("{t} {n}")).collect();
        format!(" ({})", list.join(", "))
    };
    let counts: Vec<String> = MistakeType::ALL
        .iter()
        .map(|&t| format!("{t} {}", count_of(state, t)))
        .collect();
    let active: Vec<&Rule> = active_rules(state).collect();
    let mut out = vec![
        format!(
            "Reflector: session {} ({}), mode {}, threshold {}{overrides}, turn {}",
            short_id(&state.session_id),
            state.platform,
            cfg.mode,
            cfg.threshold,
            state.clock.turn
        ),
        format!("Mistakes logged: {} ({})", state.mistakes.len(), counts.join(", ")),
        String::new(),
        if active.is_empty() {
            "Active rules: none yet.".to_owned()
        } else {
            format!("Active rules ({}):", active.len())
        },
    ];
    out.extend(active.iter().map(|r| rule_line(state, r)));
    let proposed: Vec<&Rule> = state
        .rules
        .iter()
        .filter(|r| r.status == RuleStatus::Proposed)
        .collect();
    if !proposed.is_empty() {
        out.push(String::new());
        out.push(format!("Proposed rules waiting for approval ({}):", proposed.len()));
        out.extend(proposed.iter().map(|r| rule_line(state, r)));
        out.push("  Approve with: /reflector approve <id>  ·  discard with: /reflector reject <id>".to_owned());
    }
    let pending: Vec<String> = pending_patterns(state)
        .map(|i| {
            let p = &state.patterns[i];
            format!("{} ({}/{}, {}x)", p.id, p.kind, p.subtype, p.count)
        })
        .collect();
    if !pending.is_empty() {
        out.push(String::new());
        out.push(format!("Rule requested from the agent for: {}", pending.join(", ")));
    }
    let mut near: Vec<&Pattern> = state
        .patterns
        .iter()
        .filter(|p| p.status == PatternStatus::Tracking && p.count > 0)
        .collect();
    near.sort_by_key(|p| std::cmp::Reverse(p.count));
    if !near.is_empty() {
        out.push(String::new());
        out.push("Patterns being tracked:".to_owned());
        out.extend(near.iter().take(5).map(|p| {
            format!(
                "  {}  {}/{}  {}/{}  {}",
                p.id,
                p.kind,
                p.subtype,
                p.count,
                cfg.threshold_for(p.kind),
                truncate(description(state, p), 90)
            )
        }));
    }
    if cfg.mode == Mode::Off {
        out.push(String::new());
        out.push("Rule generation is off. Turn it on with: /reflector enable".to_owned());
    }
    out.join("\n")
}

/// "1 turn", "2 turns".
fn counted(n: i64, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

pub(super) fn stats(state: &State, cfg: &Config) -> String {
    let mut out = vec![format!(
        "Mistakes by type (session {}, {}, {}):",
        short_id(&state.session_id),
        counted(state.clock.turn, "turn"),
        counted(state.clock.tool_calls, "tool call")
    )];
    for &t in MistakeType::ALL {
        let ignored = if cfg.tracks(t) { "" } else { "  (not tracked)" };
        out.push(format!("  {t:<11} {:>3}{ignored}", count_of(state, t)));
    }
    out.push(String::new());
    out.push(
        if state.patterns.is_empty() {
            "Patterns: none yet."
        } else {
            "Patterns:"
        }
        .to_owned(),
    );
    for p in &state.patterns {
        let rule = p.rule_id.as_ref().map_or_else(String::new, |r| format!("rule {r}  "));
        out.push(format!(
            "  {:<4} {:<28} {:>2}x  {:<9} {rule}{}",
            p.id,
            format!("{}/{}", p.kind, p.subtype),
            p.count,
            p.status,
            truncate(description(state, p), 70)
        ));
    }
    let rules: Vec<&Rule> = state.rules.iter().filter(|r| r.status != RuleStatus::Removed).collect();
    if !rules.is_empty() {
        out.push(String::new());
        out.push("Rule effectiveness (recurrences of the same pattern after the rule was added):".to_owned());
        for r in rules {
            let before = if r.pattern_id.is_some() {
                format!("{}x", r.baseline)
            } else {
                "n/a".to_owned()
            };
            let revised = if r.history.is_empty() {
                String::new()
            } else {
                format!("  revisions: {} ({}x since last)", r.history.len(), r.recurrences)
            };
            out.push(format!(
                "  {:<4} {:<8} before: {before}  after: {}x  reminders: {}{revised}",
                r.id,
                r.status,
                recurrences_after(r),
                r.applied
            ));
        }
    }
    out.join("\n")
}

pub(super) fn log(state: &State, limit: usize) -> String {
    if state.mistakes.is_empty() {
        return "No mistakes logged in this session.".to_owned();
    }
    state.mistakes[state.mistakes.len().saturating_sub(limit)..]
        .iter()
        .map(|m| {
            format!(
                "  {:<5} turn {:>3}  {:<28} {:<4} {}",
                m.id,
                m.turn,
                format!("{}/{}", m.kind, m.subtype),
                m.pattern_id,
                truncate(&m.description, 110)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn worked(state: &State) -> Vec<&Rule> {
    active_rules(state).filter(|r| stopped_mistake(state, r)).collect()
}

pub(super) fn export(state: &State, proven: bool) -> String {
    let rules = if proven {
        worked(state)
    } else {
        active_rules(state).collect()
    };
    if rules.is_empty() {
        return if proven {
            "No rules have proven themselves yet."
        } else {
            "No active rules to export."
        }
        .to_owned();
    }
    let mut out = vec!["## Rules learned by Reflector".to_owned(), String::new()];
    out.extend(rules.iter().map(|r| format!("- {}", r.text)));
    out.join("\n")
}

pub(super) fn report(state: &State, cfg: &Config) -> String {
    let counts: Vec<String> = MistakeType::ALL
        .iter()
        .filter(|&&t| count_of(state, t) > 0)
        .map(|&t| format!("{t} {}", count_of(state, t)))
        .collect();
    let counts = if counts.is_empty() {
        "none".to_owned()
    } else {
        counts.join(", ")
    };
    let failed = state.mistakes.iter().filter(|m| m.source == Source::Tool).count();
    let mut out = vec![
        "# Reflector session report".to_owned(),
        String::new(),
        format!(
            "Session {} ({}): {}, {}, {} ({counts}).",
            short_id(&state.session_id),
            state.platform,
            counted(state.clock.turn, "turn"),
            counted(state.clock.tool_calls, "tool call"),
            counted(state.mistakes.len() as i64, "mistake")
        ),
    ];
    if failed > 0 {
        let share = crate::analytics::percent(failed as i64, state.clock.tool_calls.max(1)).unwrap_or(0);
        let s = plural(failed);
        out.push(format!("{failed} tool call{s} failed ({share}% of all calls)."));
    }
    if state.thrash_alerts > 0 {
        out.push(format!(
            "Thrash circuit-breaker intervened {} time{} to pause consecutive failure spirals.",
            state.thrash_alerts,
            plural(state.thrash_alerts as usize)
        ));
    }
    let rules: Vec<&Rule> = state
        .rules
        .iter()
        .filter(|r| {
            matches!(
                r.status,
                RuleStatus::Active | RuleStatus::Proposed | RuleStatus::Retired
            )
        })
        .collect();
    if !rules.is_empty() {
        out.extend(
            [
                "",
                "## Rules",
                "",
                "| Rule | Before | After | Reminders | Verdict |",
                "|---|---|---|---|---|",
            ]
            .map(str::to_owned),
        );
        for r in rules {
            let before = if r.pattern_id.is_some() {
                r.baseline.to_string()
            } else {
                "-".to_owned()
            };
            let outcome = if r.status != RuleStatus::Active {
                r.status.as_str()
            } else {
                match verdict(state, r) {
                    // With no mistake behind it there is nothing it can be said to have stopped.
                    Verdict::Worked if r.pattern_id.is_none() => "no repeat seen",
                    Verdict::Worked => "worked",
                    Verdict::Unproven => "not tested yet",
                    Verdict::Partly => "recurred",
                    Verdict::Failing => "not working",
                }
            };
            out.push(format!(
                "| {}: {} | {before} | {} | {} | {outcome} |",
                r.id,
                r.text.replace('|', "\\|"),
                recurrences_after(r),
                r.applied
            ));
        }
    }
    let mut open: Vec<&Pattern> = state
        .patterns
        .iter()
        .filter(|p| matches!(p.status, PatternStatus::Tracking | PatternStatus::Pending) && p.count >= 2)
        .collect();
    open.sort_by_key(|p| std::cmp::Reverse(p.count));
    if !open.is_empty() {
        out.extend(["", "## Repeated mistakes without a rule", ""].map(str::to_owned));
        out.extend(open.iter().map(|p| {
            format!(
                "- {} {}/{}, {}x: {}",
                p.id,
                p.kind,
                p.subtype,
                p.count,
                truncate(description(state, p), 120)
            )
        }));
    }
    let fixes: Vec<_> = state
        .patterns
        .iter()
        .flat_map(|p| p.fixes.iter().filter(|f| is_real_fix(p, f)).map(move |f| (p, f)))
        .collect();
    if !fixes.is_empty() {
        out.extend(["", "## Fixes learned", ""].map(str::to_owned));
        for (p, f) in &fixes[fixes.len().saturating_sub(8)..] {
            let after = if f.between.is_empty() {
                String::new()
            } else {
                let steps: Vec<String> = f.between.iter().map(|b| format!("`{}`", truncate(b, 50))).collect();
                format!(" (after {})", steps.join(", "))
            };
            out.push(format!(
                "- {}: `{}` failed, `{}` worked{after}",
                p.id,
                truncate(&f.failed, 70),
                truncate(&f.worked, 70)
            ));
        }
    }
    out.extend(["", "## Worth keeping permanently", ""].map(str::to_owned));
    let keep = worked(state);
    if keep.is_empty() {
        out.push("None yet.".to_owned());
    } else {
        out.push("These rules stopped their mistake. To keep them beyond this session, add them to CLAUDE.md or AGENTS.md (`/reflector export --proven`).".to_owned());
        out.push(String::new());
        out.extend(keep.iter().map(|r| format!("- {}", r.text)));
    }
    if cfg.mode == Mode::Off {
        out.extend(["", "Rule generation is off for this session."].map(str::to_owned));
    }
    out.join("\n")
}
