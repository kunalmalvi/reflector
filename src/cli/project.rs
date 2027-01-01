//! Commands that need no session: settings, project memory, project checks and rule packs.

use std::fs;
use std::io;

use serde_json::{json, Value};

use super::{mistake_type_list, to_int, Command, Output};
use crate::analytics;
use crate::json::Field;
use crate::memory::{forget_rule, project_root, remember_rule, try_load_memory, Remember, Remembered};
use crate::packs::{self, detect_repo_stack, RULE_PACKS};
use crate::selftest::selftest;
use crate::state::{unreadable_settings, Enforce, MemoryMode, MistakeType, Mode, Preflight, Store};
use crate::sync::{audit_workspace, extract_rules, resolve_target_file, verify_workspace};
use crate::text::{plural, redact};
use crate::VERSION;

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// Returns `None` for commands that act on a session.
pub(super) fn run(cmd: &Command) -> io::Result<Option<Output>> {
    let store = cmd.store;
    let output = match cmd.name.as_str() {
        "doctor" => doctor(cmd),
        "selftest" => {
            let (code, out) = selftest(if cmd.arg(0) == "codex" { "codex" } else { "claude" });
            Output { code, out }
        }
        "config" => {
            let json = pretty(&store.load_config().to_json());
            Output::ok(if cmd.flags.json {
                json
            } else {
                format!("{}\n{json}", store.config_path().display())
            })
        }
        "track" => track(cmd)?,
        "memory" if matches!(cmd.arg(0), "on" | "trusted" | "off") => {
            let (mode, said) = match cmd.arg(0) {
                "on" => (MemoryMode::Project, "Project memory is on (global). Every rule that stops a repeated mistake is kept per project and loaded into new sessions. See them with /reflector memory."),
                "off" => (MemoryMode::Off, "Project memory is off (global). Remembered rules are kept on disk but no longer loaded; delete them with /reflector forget all."),
                _ => (MemoryMode::Trusted, "Project memory is trusted (global), the default. Rules from a confirmed fix, your standing instructions and your own applied rules are kept per project."),
            };
            store.save_config(vec![("memory", mode.encode())])?;
            Output::ok(said)
        }
        "memory" if !cmd.arg(0).is_empty() => Output::usage("Usage: memory [trusted|on|off]"),
        "memory" => list_memory(cmd)?,
        "forget" => {
            let id = cmd.arg(0);
            if id.is_empty() {
                Output::usage("Usage: forget <kN|all>")
            } else {
                match forget_rule(store, &cmd.cwd(), &id.to_lowercase())? {
                    0 => Output::failed(format!("No remembered rule {id}. See /reflector memory.")),
                    n => Output::ok(format!("Forgot {n} remembered rule{} for this project.", plural(n))),
                }
            }
        }
        "type-threshold" => type_threshold(cmd)?,
        "preflight" => match cmd.arg(0) {
            "" => Output::ok(format!("Preflight: {}", store.load_config().preflight)),
            value => match Preflight::parse(value) {
                Some(mode) => {
                    store.save_config(vec![("preflight", mode.encode())])?;
                    Output::ok(format!("Preflight set to {mode} (global)."))
                }
                None => Output::usage("Usage: preflight <warn|block|off>"),
            },
        },
        "enforce" => match cmd.arg(0) {
            "" => Output::ok(format!("Enforce: {}", store.load_config().enforce)),
            value => match Enforce::parse(value) {
                Some(mode) => {
                    store.save_config(vec![("enforce", mode.encode())])?;
                    Output::ok(format!("Enforce set to {mode} (global)."))
                }
                None => Output::usage("Usage: enforce <block|warn|off>"),
            },
        },
        "smart" => match cmd.arg(0) {
            "" => Output::ok(format!(
                "Smart learning: {}",
                if store.load_config().smart { "on" } else { "off" }
            )),
            value @ ("on" | "off") => {
                store.save_config(vec![("smart", json!(value == "on"))])?;
                Output::ok(format!("Smart learning {value} (global)."))
            }
            _ => Output::usage("Usage: smart <on|off>"),
        },
        "confirm-risky" => match cmd.arg(0) {
            "" => Output::ok(format!(
                "Approval for risky rules: {}",
                if store.load_config().confirm_risky { "on" } else { "off" }
            )),
            value @ ("on" | "off") => {
                store.save_config(vec![("confirm_risky", json!(value == "on"))])?;
                Output::ok(format!("Approval for risky rules {value} (global)."))
            }
            _ => Output::usage("Usage: confirm-risky <on|off>"),
        },
        "stale-guard" => match cmd.arg(0) {
            "" => Output::ok(format!(
                "Stale-edit guard: {}",
                if store.load_config().stale_edit_guard {
                    "on"
                } else {
                    "off"
                }
            )),
            value @ ("on" | "off") => {
                store.save_config(vec![("stale_edit_guard", Value::Bool(value == "on"))])?;
                Output::ok(format!("Stale-edit guard set to {value} (global)."))
            }
            _ => Output::usage("Usage: stale-guard <on|off>"),
        },
        "thrash" => thrash(cmd)?,
        "audit" => audit(cmd)?,
        "verify" => verify(cmd)?,
        "packs" => list_packs(cmd),
        "analytics" => show_analytics(cmd)?,
        "pack" if cmd.arg(0) == "install" && cmd.flags.memory => install_to_memory(cmd)?,
        "import" if cmd.flags.memory => import_to_memory(cmd)?,
        _ => return Ok(None),
    };
    Ok(Some(output))
}

/// `--global` settings need no session.
pub(super) fn global_setting(cmd: &Command) -> io::Result<Option<Output>> {
    if !cmd.flags.global {
        return Ok(None);
    }
    let (key, value, label) = match cmd.name.as_str() {
        "threshold" => match to_int(cmd.arg(0)).filter(|n| (2..=20).contains(n)) {
            Some(n) => ("threshold", json!(n), format!("Threshold set to {n}")),
            None => return Ok(Some(Output::usage("Threshold must be an integer from 2 to 20."))),
        },
        "mode" | "enable" | "disable" => {
            let wanted = match cmd.name.as_str() {
                "enable" => "auto",
                "disable" => "off",
                _ => cmd.arg(0),
            };
            match Mode::parse(wanted) {
                Some(mode) => ("mode", mode.encode(), format!("Mode set to {mode}")),
                None => return Ok(Some(Output::usage("Mode must be one of: auto, confirm, off"))),
            }
        }
        _ => return Ok(None),
    };
    cmd.store.save_config(vec![(key, value)])?;
    Ok(Some(Output::ok(format!("{label} (global default)."))))
}

fn doctor(cmd: &Command) -> Output {
    let store: &Store = cmd.store;
    let mut lines = vec![format!(
        "ok   reflector {VERSION} ({} {})",
        std::env::consts::OS,
        std::env::consts::ARCH
    )];
    let dir = store.dir.display();
    let probe = store.dir.join(format!(".write-test-{}", std::process::id()));
    match fs::create_dir_all(&store.dir).and_then(|()| fs::write(&probe, b"")) {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            lines.push(format!("ok   state directory writable: {dir}"));
        }
        Err(e) => lines.push(format!(
            "FAIL state directory not writable: {dir} ({e}). Set REFLECTOR_DATA_DIR."
        )),
    }
    let cwd = cmd.flags.cwd.clone().unwrap_or_else(crate::state::current_dir);
    lines.push(match cmd.resolve_session(&cwd, false) {
        Some(id) => format!("ok   session: {id}{}", if store.session_exists(&id) { "" } else { " (no state yet)" }),
        None => "warn no session found for this folder yet: hooks have not run here. Check the plugin is enabled (and trusted in /hooks on Codex).".to_owned(),
    });
    let config = store.config_path();
    let stored = config.exists();
    match crate::state::read_if_present(&config) {
        Err(e) => lines.push(format!(
            "FAIL {e}. Hooks change nothing until the settings can be read."
        )),
        Ok(Some(raw)) if unreadable_settings(&raw) => lines.push(format!(
            "FAIL config is not valid JSON, so no rule is written and nothing is pruned until it is fixed: {}",
            config.display()
        )),
        Ok(_) => {}
    }
    let cfg = store.load_config();
    let source = if stored {
        config.display().to_string()
    } else {
        "defaults".to_owned()
    };
    lines.push(format!(
        "ok   config: mode {}, threshold {} ({source})",
        cfg.mode, cfg.threshold
    ));
    if let Ok(exe) = std::env::current_exe() {
        lines.push(format!("ok   binary: {}", exe.display()));
    }
    Output {
        code: i32::from(lines.iter().any(|l| l.starts_with("FAIL"))),
        out: lines.join("\n"),
    }
}

fn track(cmd: &Command) -> io::Result<Output> {
    let (Some(kind), value @ ("on" | "off")) = (MistakeType::parse(cmd.arg(0)), cmd.arg(1)) else {
        return Ok(Output::usage(format!(
            "Usage: track <{}> <on|off>",
            mistake_type_list()
        )));
    };
    let mut track = cmd.store.load_config().track;
    track.insert(kind.as_str().to_owned(), value == "on");
    cmd.store.save_config(vec![("track", track.encode())])?;
    Ok(Output::ok(format!("Tracking of {kind} is now {value} (global).")))
}

fn type_threshold(cmd: &Command) -> io::Result<Output> {
    let value = cmd.arg(1);
    let Some(kind) = MistakeType::parse(cmd.arg(0)).filter(|_| !value.is_empty()) else {
        return Ok(Output::usage(format!(
            "Usage: type-threshold <{}> <N|default>",
            mistake_type_list()
        )));
    };
    let cfg = cmd.store.load_config();
    let mut thresholds = cfg.thresholds.clone();
    if value == "default" {
        thresholds.remove(kind.as_str());
    } else {
        let Some(n) = to_int(value).filter(|n| (2..=20).contains(n)) else {
            return Ok(Output::usage("Threshold must be an integer from 2 to 20."));
        };
        thresholds.insert(kind.as_str().to_owned(), n);
    }
    cmd.store.save_config(vec![("thresholds", thresholds.encode())])?;
    let shown = thresholds
        .get(kind.as_str())
        .map_or_else(|| format!("{} (default)", cfg.threshold), ToString::to_string);
    Ok(Output::ok(format!("Threshold for {kind}: {shown} (global).")))
}

fn thrash(cmd: &Command) -> io::Result<Output> {
    let value = cmd.arg(0);
    if value.is_empty() {
        let n = cmd.store.load_config().thrash_threshold;
        let shown = if n == 0 { "off".to_owned() } else { n.to_string() };
        return Ok(Output::ok(format!("Thrash breaker threshold: {shown}")));
    }
    if value == "off" || value == "0" {
        cmd.store.save_config(vec![("thrash_threshold", json!(0))])?;
        return Ok(Output::ok("Thrash circuit breaker turned off (global)."));
    }
    let Some(n) = to_int(value).filter(|n| (2..=10).contains(n)) else {
        return Ok(Output::usage("Usage: thrash <2..10|off>"));
    };
    cmd.store.save_config(vec![("thrash_threshold", json!(n))])?;
    Ok(Output::ok(format!(
        "Thrash circuit breaker threshold set to {n} consecutive failures (global)."
    )))
}

fn list_memory(cmd: &Command) -> io::Result<Output> {
    let cwd = cmd.cwd();
    let memory = try_load_memory(cmd.store, &cwd)?;
    let mode = cmd.store.load_config().memory;
    let mut lines = vec![format!(
        "Project memory: {} · project {} · {} rule{}",
        match mode {
            MemoryMode::Off => "off",
            MemoryMode::Trusted => "trusted",
            MemoryMode::Project => "on",
        },
        project_root(&cwd).display(),
        memory.rules.len(),
        plural(memory.rules.len())
    )];
    for k in &memory.rules {
        let last = if k.last_applied_at.is_empty() {
            &k.created_at
        } else {
            &k.last_applied_at
        };
        lines.push(format!("  {}  {}", k.id, k.text));
        lines.push(format!(
            "      used in {} session(s) · recurred {}x · strikes {}/2 · last applied {}",
            k.sessions,
            k.recurrences,
            k.strikes,
            last.get(..10).unwrap_or(last)
        ));
    }
    if memory.rules.is_empty() {
        lines.push(
            match mode {
                MemoryMode::Off => "  Turn it on with: /reflector memory trusted",
                MemoryMode::Trusted => {
                    "  Nothing yet. Rules from a confirmed fix or your standing instruction are kept."
                }
                MemoryMode::Project => "  Nothing yet. Rules are kept once they stop a repeated mistake.",
            }
            .to_owned(),
        );
    }
    Ok(Output::ok(lines.join("\n")))
}

fn audit(cmd: &Command) -> io::Result<Output> {
    let cwd = cmd.cwd();
    let state = cmd
        .resolve_session(&cwd, true)
        .map(|id| cmd.store.try_load_state(&id, &cmd.meta(&id)))
        .transpose()?;
    try_load_memory(cmd.store, &cwd)?;
    let report = audit_workspace(cmd.store, &cwd, state.as_ref(), &cmd.store.load_config());
    if cmd.flags.json {
        let docs: serde_json::Map<String, Value> = report
            .docs
            .iter()
            .map(|d| {
                let doc = json!({ "exists": d.exists, "hasManagedBlock": d.has_block, "ruleCount": d.rule_count });
                (d.name.to_owned(), doc)
            })
            .collect();
        let checks: Vec<Value> = report
            .checks
            .iter()
            .map(|c| json!({ "name": c.name, "status": if c.ok { "ok" } else { "warn" }, "detail": c.detail }))
            .collect();
        return Ok(Output::ok(pretty(&json!({
            "root": report.root,
            "docs": docs,
            "memory": { "enabled": report.memory_enabled, "count": report.remembered, "struck": report.struck },
            "checks": checks,
        }))));
    }
    let mut lines = vec![format!("Reflector workspace audit ({}):", report.root)];
    lines.extend(
        report
            .checks
            .iter()
            .map(|c| format!("  {:<4} {}: {}", if c.ok { "ok" } else { "warn" }, c.name, c.detail)),
    );
    for doc in &report.docs {
        let state = if doc.exists {
            let managed = if doc.has_block { ", Reflector managed block" } else { "" };
            format!("present ({} rules{managed})", doc.rule_count)
        } else {
            "not found".to_owned()
        };
        lines.push(format!("  docs {}: {state}", doc.name));
    }
    Ok(Output::ok(lines.join("\n")))
}

fn verify(cmd: &Command) -> io::Result<Output> {
    try_load_memory(cmd.store, &cmd.cwd())?;
    let res = verify_workspace(cmd.store, &cmd.cwd());
    let errors = res.errors();
    let warnings = res.issues.len() - errors;
    let code = i32::from(errors > 0);
    if cmd.flags.json {
        let sources: Vec<Value> = res
            .sources
            .iter()
            .map(|(name, count)| json!({ "name": name, "count": count }))
            .collect();
        let issues: Vec<Value> = res
            .issues
            .iter()
            .map(|i| {
                let severity = if i.error { "error" } else { "warn" };
                json!({ "severity": severity, "source": i.source, "rule_ref": i.rule_ref, "reason": i.reason, "text": i.text })
            })
            .collect();
        let out = pretty(&json!({
            "ok": errors == 0,
            "root": res.root,
            "sources_checked": sources,
            "total_rules": res.total,
            "valid_rules": res.valid,
            "error_count": errors,
            "warning_count": warnings,
            "issues": issues,
        }));
        return Ok(Output { code, out });
    }
    let mut lines = vec![
        format!(
            "Reflector rule verification ({}): {}",
            res.root,
            if errors == 0 { "PASS" } else { "FAIL" }
        ),
        format!(
            "  checked {} rule(s) across {} source(s) · {} valid · {errors} error(s) · {warnings} warning(s)",
            res.total,
            res.sources.len(),
            res.valid
        ),
    ];
    for i in &res.issues {
        lines.push(format!(
            "  [{}] {}: {}",
            if i.error { "ERROR" } else { "WARN" },
            i.rule_ref,
            i.reason
        ));
    }
    if res.total == 0 {
        lines.push("  No rules found in CLAUDE.md, AGENTS.md, or Project Memory yet.".to_owned());
    }
    Ok(Output {
        code,
        out: lines.join("\n"),
    })
}

fn list_packs(cmd: &Command) -> Output {
    let stack = detect_repo_stack(&cmd.cwd());
    let recommended = stack.recommended();
    let evidence = |id: &str| {
        stack
            .signals
            .iter()
            .find(|s| s.pack_id == id)
            .map(|s| s.evidence.clone())
            .unwrap_or_default()
    };
    if cmd.flags.json {
        let signals: Vec<Value> = stack
            .signals
            .iter()
            .map(|s| json!({ "pack_id": s.pack_id, "label": s.label, "evidence": s.evidence }))
            .collect();
        let list: Vec<Value> = RULE_PACKS
            .iter()
            .map(|p| {
                json!({
                    "id": p.id, "name": p.name, "category": p.category, "summary": p.summary, "rules": p.rules,
                    "detected": recommended.contains(&p.id), "evidence": evidence(p.id), "rule_count": p.rules.len(),
                })
            })
            .collect();
        return Output::ok(pretty(&json!({
            "root": stack.root, "recommended_ids": recommended, "signals": signals, "packs": list,
        })));
    }
    let mut lines = vec![
        format!("Starter rule packs ({}):", stack.root),
        format!("  auto-detected: {}", recommended.join(", ")),
        String::new(),
    ];
    lines.extend(RULE_PACKS.iter().map(|p| {
        let tag = if recommended.contains(&p.id) {
            "[detected]"
        } else {
            "          "
        };
        format!(
            "  {:<14} {:>2} rules  {tag}  {} — {}",
            p.id,
            p.rules.len(),
            p.name,
            p.summary
        )
    }));
    lines.push(String::new());
    lines.push("Install with: /reflector pack install <id|detected> [--memory]".to_owned());
    Output::ok(lines.join("\n"))
}

fn import_to_memory(cmd: &Command) -> io::Result<Output> {
    let file = cmd.arg(0);
    let cwd = cmd.cwd();
    let candidates = match importable(&cwd, file) {
        Ok(candidates) => candidates,
        Err(output) => return Ok(output),
    };
    let cfg = cmd.store.load_config();
    let session_id = cmd.resolve_session(&cwd, false).unwrap_or_default();
    let mut tally = Tally::default();
    for text in &candidates {
        let rule = Remember {
            text,
            memory_id: None,
            session_id: &session_id,
            reason: "import",
            spoken: true,
        };
        let stored = matches!(remember_rule(cmd.store, &cwd, &rule, &cfg)?, Remembered::Created(_));
        tally.count(stored, text);
    }
    Ok(tally.said(file, "project memory"))
}

/// The rules in a file to import, or what to say instead.
pub(super) fn importable(cwd: &str, file: &str) -> Result<Vec<String>, Output> {
    if file.is_empty() {
        return Err(Output::usage("Usage: import <file> [--memory]"));
    }
    let target = resolve_target_file(cwd, file).map_err(Output::failed)?;
    if !target.path.is_file() {
        return Err(Output::failed(format!("File not found: {file}")));
    }
    let raw = fs::read(&target.path).map_err(|e| Output::failed(format!("Cannot read {file}: {e}")))?;
    let candidates = extract_rules(&String::from_utf8_lossy(&raw));
    if candidates.is_empty() {
        return Err(Output::failed(format!("No valid Reflector rules found in {file}.")));
    }
    Ok(candidates)
}

/// What became of the rules of an imported file.
#[derive(Default)]
pub(super) struct Tally {
    added: usize,
    skipped: usize,
    secret: usize,
}

impl Tally {
    pub(super) fn count(&mut self, stored: bool, text: &str) {
        if stored {
            self.added += 1;
        } else if redact(text) != text || text.contains("[redacted") {
            self.secret += 1;
        } else {
            self.skipped += 1;
        }
    }

    pub(super) fn said(&self, file: &str, target: &str) -> Output {
        let mut note = if self.skipped > 0 {
            format!(" ({} skipped as duplicates/invalid)", self.skipped)
        } else {
            String::new()
        };
        if self.secret > 0 {
            note.push_str(&format!(
                " ({} refused because they contain a secret; name an environment variable instead of the value)",
                self.secret
            ));
        }
        Output::ok(format!(
            "Imported {} rule(s) from {file} into {target}{note}.",
            self.added
        ))
    }
}

fn install_to_memory(cmd: &Command) -> io::Result<Output> {
    let id = cmd.arg(1);
    if id.is_empty() {
        return Ok(Output::usage("Usage: pack install <id|detected> [--memory]"));
    }
    let cwd = cmd.cwd();
    let selected = match packs::select_packs(id, &cwd) {
        Ok(selected) => selected,
        Err(message) => return Ok(Output::usage(message)),
    };
    let result = packs::install_into_memory(cmd.store, &cwd, &selected)?;
    Ok(Output::ok(installed_message(&selected, &result, "project memory")))
}

pub(super) fn installed_message(selected: &[&packs::RulePack], result: &packs::Installed, target: &str) -> String {
    let ids: Vec<&str> = selected.iter().map(|p| p.id).collect();
    let skipped = if result.skipped > 0 {
        format!(" ({} skipped as duplicates)", result.skipped)
    } else {
        String::new()
    };
    let skipped = match result.full {
        0 => skipped,
        n => format!("{skipped}; {n} left out, as the session holds as many as max_rules allows"),
    };
    format!(
        "Installed {} rule(s) from {} into {target}{skipped}.",
        result.added,
        ids.join(", ")
    )
}

fn show_analytics(cmd: &Command) -> io::Result<Output> {
    try_load_memory(cmd.store, &cmd.cwd())?;
    let data = analytics::compute(cmd.store, &cmd.cwd());
    let t = &data.totals;
    if cmd.flags.json {
        let hotspots: Vec<Value> = data
            .hotspots
            .iter()
            .map(|h| json!({ "label": h.label, "type": h.kind, "count": h.count, "session_count": h.session_count }))
            .collect();
        let candidates: Vec<Value> = data
            .promotion_candidates
            .iter()
            .map(|c| json!({ "session_id": c.session_id, "rule_id": c.rule_id, "applied": c.applied, "text": c.text }))
            .collect();
        return Ok(Output::ok(pretty(&json!({
            "root": data.root,
            "memory_enabled": cmd.store.load_config().memory != MemoryMode::Off,
            "totals": {
                "sessions": t.sessions, "turns": t.turns, "tool_calls": t.tool_calls, "failed_calls": t.failed_calls,
                "mistakes": t.mistakes, "active_rules": t.active_rules, "proposed_rules": t.proposed_rules,
                "proven_rules": t.proven_rules, "needs_revision": t.needs_revision, "learned_fixes": t.learned_fixes,
                "reminders_fired": t.reminders_fired, "thrash_alerts": t.thrash_alerts,
                "remembered_rules": t.remembered_rules, "failure_rate": t.failure_rate(),
                "effectiveness_rate": t.effectiveness_rate(),
            },
            "by_type": data.by_type,
            "hotspots": hotspots,
            "promotion_candidates": candidates,
        }))));
    }
    let effectiveness = t
        .effectiveness_rate()
        .map_or_else(|| "not enough evaluated rules yet".to_owned(), |r| format!("{r}%"));
    let mut lines = vec![
        format!("Reflector cross-session analytics ({}):", data.root),
        format!(
            "  sessions {} · turns {} · tool calls {} ({}% failed) · mistakes {}",
            t.sessions,
            t.turns,
            t.tool_calls,
            t.failure_rate(),
            t.mistakes
        ),
        format!(
            "  active rules {} · proven {} · reminders {} · thrash pauses {} · learned fixes {}",
            t.active_rules, t.proven_rules, t.reminders_fired, t.thrash_alerts, t.learned_fixes
        ),
        format!(
            "  effectiveness: {effectiveness} · project memory: {} rule(s)",
            t.remembered_rules
        ),
    ];
    if !data.hotspots.is_empty() {
        lines.push(String::new());
        lines.push("Top failure hotspots:".to_owned());
        lines.extend(data.hotspots.iter().map(|h| {
            format!(
                "  {:>3}x  {} ({} session{})",
                h.count,
                h.label,
                h.session_count,
                plural(h.session_count)
            )
        }));
    }
    if !data.promotion_candidates.is_empty() {
        lines.push(String::new());
        lines.push(format!(
            "Promotion candidates ({} proven rule(s) not yet in Project Memory):",
            data.promotion_candidates.len()
        ));
        lines.extend(
            data.promotion_candidates
                .iter()
                .take(5)
                .map(|c| format!("  [{}/{}] {}", c.session_id, c.rule_id, c.text)),
        );
    }
    Ok(Output::ok(lines.join("\n")))
}
