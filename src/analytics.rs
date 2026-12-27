//! Read-only rollup across one project's stored sessions and project memory.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;

use serde_json::Value;

use crate::engine::{verdict, Verdict};
use crate::json::Field;
use crate::memory::{load_memory, project_root, same_project};
use crate::state::{RuleStatus, Source, State, Store};

fn project_sessions(store: &Store, cwd: &str) -> Vec<State> {
    let Ok(entries) = fs::read_dir(store.sessions_dir()) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|p| State::decode(&serde_json::from_slice::<Value>(&fs::read(p).ok()?).ok()?))
        .filter(|s| !s.session_id.is_empty() && same_project(&s.cwd, cwd))
        .collect()
}

#[derive(Default)]
pub struct Totals {
    pub sessions: usize,
    pub turns: i64,
    pub tool_calls: i64,
    pub failed_calls: usize,
    pub mistakes: usize,
    pub active_rules: usize,
    pub proposed_rules: usize,
    pub proven_rules: usize,
    pub needs_revision: usize,
    pub learned_fixes: usize,
    pub reminders_fired: i64,
    pub thrash_alerts: i64,
    pub remembered_rules: usize,
}

impl Totals {
    pub fn failure_rate(&self) -> i64 {
        percent(self.failed_calls as i64, self.tool_calls).unwrap_or(0)
    }

    pub fn effectiveness_rate(&self) -> Option<i64> {
        percent(
            self.proven_rules as i64,
            (self.proven_rules + self.needs_revision) as i64,
        )
    }
}

pub fn percent(part: i64, whole: i64) -> Option<i64> {
    (whole > 0).then(|| (part * 200 + whole) / (whole * 2))
}

pub struct Hotspot {
    pub label: String,
    pub kind: String,
    pub count: usize,
    pub session_count: usize,
}

pub struct Candidate {
    pub session_id: String,
    pub rule_id: String,
    pub applied: i64,
    pub text: String,
}

pub struct Analytics {
    pub root: String,
    pub totals: Totals,
    pub by_type: BTreeMap<String, usize>,
    pub hotspots: Vec<Hotspot>,
    pub promotion_candidates: Vec<Candidate>,
}

pub fn compute(store: &Store, cwd: &str) -> Analytics {
    let sessions = project_sessions(store, cwd);
    let memory = load_memory(store, cwd);
    let remembered: HashSet<String> = memory.rules.iter().map(|k| k.text.to_lowercase()).collect();
    let mut totals = Totals {
        sessions: sessions.len(),
        remembered_rules: memory.rules.len(),
        ..Totals::default()
    };
    let mut by_type = BTreeMap::new();
    let mut hotspots: BTreeMap<String, (String, usize, BTreeSet<&str>)> = BTreeMap::new();
    let mut candidates = Vec::new();

    for s in &sessions {
        totals.turns += s.clock.turn;
        totals.tool_calls += s.clock.tool_calls;
        totals.failed_calls += s.mistakes.iter().filter(|m| m.source == Source::Tool).count();
        totals.mistakes += s.mistakes.len();
        totals.thrash_alerts += s.thrash_alerts;
        totals.learned_fixes += s.patterns.iter().map(|p| p.fixes.len()).sum::<usize>();
        for m in &s.mistakes {
            *by_type.entry(m.kind.as_str().to_owned()).or_insert(0) += 1;
            let tool = s
                .patterns
                .iter()
                .find(|p| p.id == m.pattern_id)
                .map_or("", |p| p.tool.as_str());
            let label = if tool.is_empty() {
                format!("{}/{}", m.kind, m.subtype)
            } else {
                format!("{tool} · {}", m.subtype)
            };
            let spot = hotspots
                .entry(label)
                .or_insert_with(|| (m.kind.as_str().to_owned(), 0, BTreeSet::new()));
            spot.1 += 1;
            spot.2.insert(&s.session_id);
        }
        for r in &s.rules {
            totals.reminders_fired += r.applied;
            totals.proposed_rules += usize::from(r.status == RuleStatus::Proposed);
            if r.status != RuleStatus::Active {
                continue;
            }
            totals.active_rules += 1;
            if verdict(s, r) == Verdict::Worked {
                totals.proven_rules += 1;
                if r.memory_id.is_none() && !remembered.contains(&r.text.to_lowercase()) {
                    candidates.push(Candidate {
                        session_id: s.session_id.clone(),
                        rule_id: r.id.clone(),
                        applied: r.applied,
                        text: r.text.clone(),
                    });
                }
            }
            totals.needs_revision += usize::from(r.needs_revision);
        }
    }

    let mut hotspots: Vec<Hotspot> = hotspots
        .into_iter()
        .map(|(label, (kind, count, sessions))| Hotspot {
            label,
            kind,
            count,
            session_count: sessions.len(),
        })
        .collect();
    hotspots.sort_by_key(|h| std::cmp::Reverse(h.count));
    hotspots.truncate(6);
    candidates.truncate(8);
    Analytics {
        root: project_root(cwd).display().to_string(),
        totals,
        by_type,
        hotspots,
        promotion_candidates: candidates,
    }
}
