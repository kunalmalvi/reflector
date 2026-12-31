//! Commands that read or change one session.

use std::io;

use serde_json::{json, Value};

use super::project::{importable, installed_message, Tally};
use super::{help, mistake_type_list, report, to_int, Command, Output};
use crate::detect::Detection;
use crate::engine::messages::build_rule_request;
use crate::engine::{
    active_rules, add_rule, dismiss_pattern, record_mistake, revise_rule, rule_index, set_rule_status, spoken,
    stopped_mistake, Event, RuleSource, Saved,
};
use crate::json::Field;
use crate::memory::{
    forget_kept, kept_as, note_removed, note_replaced, remember_rule, try_load_memory, update_memory, Remember,
    Remembered,
};
use crate::packs;
use crate::rules::{live, validate_rule};
use crate::state::{Config, MemoryMode, MistakeType, Mode, RuleStatus, Source, State};
use crate::sync::{sync_rules, SyncRequest};
use crate::text::{now_iso, redact, tokenize, truncate};

const COMMANDS: &[&str] = &[
    "add",
    "save-rule",
    "revise",
    "remove",
    "approve",
    "reject",
    "remember",
    "dismiss",
    "record",
    "mode",
    "enable",
    "disable",
    "import",
    "pack",
    "threshold",
];

pub(super) fn run(cmd: &Command, session_id: &str) -> io::Result<Output> {
    let meta = cmd.meta(session_id);
    let name = cmd.name.as_str();
    if matches!(
        name,
        "status" | "list" | "stats" | "log" | "export" | "report" | "validate" | "sync-md"
    ) {
        let state = cmd.store.try_load_state(session_id, &meta)?;
        let cfg = cmd.store.load_config().for_session(&state);
        return view(cmd, &state, &cfg);
    }
    if name == "clear" {
        cmd.store.delete_state(session_id)?;
        return Ok(Output::ok(report::cleared_message(session_id)));
    }
    if !COMMANDS.contains(&name) {
        return Ok(Output::usage(format!("Unknown command \"{name}\".\n\n{}", help())));
    }
    cmd.store.update_state(session_id, &meta, |state| {
        let cfg = cmd.store.load_config().for_session(state);
        change(cmd, state, &cfg)
    })?
}

/// `sync-md --memory` in a project where no session has run yet.
pub(super) fn run_without_session(cmd: &Command) -> io::Result<Output> {
    sync_markdown(cmd, &State::new("", &cmd.meta("")))
}

fn view(cmd: &Command, state: &State, cfg: &Config) -> io::Result<Output> {
    let name = cmd.name.as_str();
    if cmd.flags.json && !matches!(name, "validate" | "sync-md") {
        let mut json = state.encode();
        let mut settings = cfg.to_json();
        if let (Some(settings), Some(own)) = (
            settings.as_object_mut(),
            json.get("settings").and_then(Value::as_object),
        ) {
            // The session's own overrides are already part of the effective settings.
            settings.extend(
                own.iter()
                    .filter(|(_, v)| !v.is_null())
                    .map(|(k, v)| (k.clone(), v.clone())),
            );
        }
        json["settings"] = settings;
        return Ok(Output::ok(serde_json::to_string_pretty(&json).unwrap_or_default()));
    }
    Ok(match name {
        "status" => Output::ok(report::status(state, cfg)),
        "list" => {
            let rules: Vec<String> = state
                .rules
                .iter()
                .filter(|r| cmd.flags.all || matches!(r.status, RuleStatus::Active | RuleStatus::Proposed))
                .map(|r| report::rule_line(state, r))
                .collect();
            Output::ok(if rules.is_empty() {
                "No active rules in this session.".to_owned()
            } else {
                rules.join("\n")
            })
        }
        "stats" => Output::ok(report::stats(state, cfg)),
        "log" => Output::ok(report::log(state, cmd.flags.limit)),
        "export" => Output::ok(report::export(state, cmd.flags.proven)),
        "report" => Output::ok(report::report(state, cfg)),
        "sync-md" => sync_markdown(cmd, state)?,
        _ => {
            let res = validate_rule(&cmd.args.join(" "), &live(&state.rules), None);
            let (title, lines, prefix) = if res.ok() {
                ("Valid rule.", &res.warnings, "  warning: ")
            } else {
                ("Invalid rule:", &res.errors, "  - ")
            };
            let mut out = vec![title.to_owned()];
            out.extend(lines.iter().map(|l| format!("{prefix}{l}")));
            Output {
                code: i32::from(!res.ok()),
                out: out.join("\n"),
            }
        }
    })
}

/// The project whose memory this session uses: where it started.
fn memory_cwd(cmd: &Command, state: &State) -> String {
    cmd.flags
        .cwd
        .clone()
        .or_else(|| Some(state.home.clone()).filter(|c| !c.is_empty()))
        .unwrap_or_else(|| project_cwd(cmd, state))
}

/// The directory project files of this session live in.
fn project_cwd(cmd: &Command, state: &State) -> String {
    cmd.flags
        .cwd
        .clone()
        .or_else(|| Some(state.cwd.clone()).filter(|c| !c.is_empty()))
        .unwrap_or_else(|| cmd.cwd())
}

fn sync_markdown(cmd: &Command, state: &State) -> io::Result<Output> {
    let cwd = project_cwd(cmd, state);
    let mut rules: Vec<String> = active_rules(state)
        .filter(|r| !cmd.flags.proven || stopped_mistake(state, r))
        .map(|r| r.text.clone())
        .collect();
    let memory = try_load_memory(cmd.store, &memory_cwd(cmd, state))?;
    if cmd.flags.memory {
        rules.extend(memory.rules.iter().map(|k| k.text.clone()));
    }
    // What was reworded or removed, now or in an earlier session, leaves the file too. Project
    // memory notes removals, and takes a note back when the rule is wanted again; without it, only
    // this session knows.
    let remembers = cmd.store.load_config().memory != MemoryMode::Off;
    let dropped = state
        .rules
        .iter()
        .filter(|r| !remembers && matches!(r.status, RuleStatus::Removed | RuleStatus::Rejected));
    // Whatever is in force stays, whichever rules this call was asked to write.
    let in_force: Vec<String> = active_rules(state)
        .map(|r| redact(&r.text))
        .chain(memory.rules.iter().map(|k| k.text.clone()))
        .collect();
    let superseded: Vec<String> = state
        .rules
        .iter()
        .flat_map(|r| r.history.iter().map(|h| h.text.clone()))
        .chain(dropped.map(|r| r.text.clone()))
        .chain(memory.removed)
        .filter(|text| !in_force.contains(&redact(text)))
        .collect();
    let request = SyncRequest {
        cwd: &cwd,
        file: cmd.arg(0),
        rules: &rules,
        superseded: &superseded,
        dry_run: cmd.flags.dry_run,
    };
    let res = match sync_rules(&request) {
        Ok(res) => res,
        Err(message) => return Ok(Output::failed(format!("Sync failed: {message}"))),
    };
    if rules.is_empty() && !res.changed {
        return Ok(Output::failed(if cmd.flags.proven {
            "No proven rules to sync yet."
        } else {
            "No active rules to sync."
        }));
    }
    if cmd.flags.json {
        let skipped: Vec<Value> = res
            .skipped
            .iter()
            .map(|(text, reasons)| json!({ "text": text, "reasons": reasons }))
            .collect();
        let json = json!({
            "root": res.root, "filePath": res.path, "relativePath": res.relative, "existed": res.existed,
            "changed": res.changed, "dryRun": cmd.flags.dry_run, "addedCount": res.added,
            "removedCount": res.removed, "syncedCount": res.synced.len(), "syncedRules": res.synced,
            "skipped": skipped, "block": res.block,
        });
        return Ok(Output::ok(serde_json::to_string_pretty(&json).unwrap_or_default()));
    }
    let skipped = res.skipped.len();
    if cmd.flags.dry_run {
        let note = if skipped > 0 {
            format!(" ({skipped} skipped as duplicates/invalid)")
        } else {
            String::new()
        };
        let header = format!(
            "Dry run — {} rule(s) ready for {}{note}:",
            res.synced.len(),
            res.relative
        );
        return Ok(Output::ok(format!("{header}\n\n{}", res.block)));
    }
    let unchanged = if res.changed { "" } else { " (already up to date)" };
    let note = if skipped > 0 {
        format!(" ({skipped} skipped)")
    } else {
        String::new()
    };
    let removed = match res.removed {
        0 => String::new(),
        n => format!(" and removed {n}"),
    };
    Ok(Output::ok(format!(
        "Synced {} rule(s) into {}{removed}{unchanged}{note}.",
        res.synced.len(),
        res.relative
    )))
}

fn saved(result: Result<Saved, Vec<String>>, verb: &str) -> Output {
    match result {
        Err(errors) => {
            let mut lines = vec!["Rule not saved:".to_owned()];
            lines.extend(errors.iter().map(|e| format!("  - {e}")));
            Output::failed(lines.join("\n"))
        }
        Ok(res) => {
            let mut lines = vec![format!(
                "{verb} {} ({}): {}",
                res.rule.id, res.rule.status, res.rule.text
            )];
            lines.extend(res.warnings.iter().map(|w| format!("  warning: {w}")));
            if let Some(id) = res.retired {
                lines.push(format!("  retired {id} to stay within max_rules"));
            }
            if res.rule.status == RuleStatus::Proposed {
                lines.push(format!("  Approve with: /reflector approve {}", res.rule.id));
            }
            Output::ok(lines.join("\n"))
        }
    }
}

fn change(cmd: &Command, state: &mut State, cfg: &Config) -> io::Result<Output> {
    let first = cmd.arg(0).to_owned();
    let rest = cmd.args.iter().skip(1).cloned().collect::<Vec<_>>().join(" ");
    let before: Vec<String> = active_rules(state).map(|r| redact(&r.text)).collect();
    let output = match cmd.name.as_str() {
        "add" => {
            let text = cmd.args.join(" ");
            if text.is_empty() {
                Output::usage("Usage: add \"When <situation>, always <guidance> because <rationale>.\"")
            } else {
                saved(add_rule(state, &text, None, RuleSource::User, cfg), "Added")
            }
        }
        "save-rule" => {
            if !re!(r"(?i)^p\d+$").is_match(&first) || rest.is_empty() {
                Output::usage("Usage: save-rule <pN> \"<rule>\"")
            } else {
                saved(
                    add_rule(state, &rest, Some(&first.to_lowercase()), RuleSource::Auto, cfg),
                    "Saved",
                )
            }
        }
        "revise" => {
            if first.is_empty() || rest.is_empty() {
                Output::usage("Usage: revise <rN> \"<rule>\"")
            } else {
                let result = revise_rule(state, &first, &rest);
                let id = result.as_ref().ok().map(|res| res.rule.id.clone());
                let mut output = saved(result, "Revised");
                if let Some(id) = id {
                    output.out.push_str(&reword_kept(cmd, state, &id)?);
                }
                output
            }
        }
        "remove" => remove(cmd, state, &first)?,
        "approve" => {
            let (mut output, revised) = approve(state, &first);
            for id in revised {
                output.out.push_str(&reword_kept(cmd, state, &id)?);
            }
            output
        }
        "reject" => reject(state, &first),
        "remember" if first.is_empty() => Output::usage("Usage: remember <rN>"),
        "dismiss" if first.is_empty() => Output::usage("Usage: dismiss <pN>"),
        "remember" => remember(cmd, state, &first)?,
        "dismiss" => match dismiss_pattern(state, &first) {
            Some(i) => {
                // A rule that went with it must not come back from project memory.
                let cwd = memory_cwd(cmd, state);
                let removed = state.rules.iter().filter(|r| {
                    r.status == RuleStatus::Removed && r.pattern_id.as_ref() == Some(&state.patterns[i].id)
                });
                for rule in removed.filter(|r| r.memory_id.is_some()) {
                    forget_kept(cmd.store, &cwd, rule)?;
                }
                let texts: Vec<String> = state
                    .rules
                    .iter()
                    .filter(|r| r.status == RuleStatus::Removed && r.pattern_id.as_ref() == Some(&state.patterns[i].id))
                    .map(|r| r.text.clone())
                    .collect();
                for text in texts {
                    keep_out(cmd, &cwd, &text)?;
                }
                let p = &state.patterns[i];
                Output::ok(format!(
                    "Dismissed {} ({}/{}); similar events will be ignored this session.",
                    p.id, p.kind, p.subtype
                ))
            }
            None => Output::failed(format!("No pattern {first}. See /reflector stats.")),
        },
        "record" => record(cmd, state, cfg),
        "mode" | "enable" | "disable" => mode(cmd, state, cfg)?,
        "import" => import(cmd, state, cfg),
        "pack" => {
            let id = cmd.arg(1);
            if first != "install" || id.is_empty() {
                Output::usage("Usage: pack install <id|detected> [--memory]")
            } else {
                match packs::select_packs(id, &project_cwd(cmd, state)) {
                    Ok(selected) => {
                        let result = packs::install_into_session(state, &selected, cfg);
                        Output::ok(installed_message(&selected, &result, "session"))
                    }
                    Err(message) => Output::usage(message),
                }
            }
        }
        _ => threshold(cmd, state, cfg)?,
    };
    // Only what the user puts back: an agent saving a rule does not undo the user's removal.
    if matches!(cmd.name.as_str(), "add" | "revise" | "approve" | "import" | "pack") {
        wanted_again(cmd, state, &before)?;
    }
    Ok(output)
}

/// A rule the user puts back takes back its earlier removal, or a later `sync-md` would still take
/// it out of the project's files. Only what this command put in force counts.
fn wanted_again(cmd: &Command, state: &State, before: &[String]) -> io::Result<()> {
    let added: Vec<String> = active_rules(state)
        .map(|r| redact(&r.text))
        .filter(|text| !before.contains(text))
        .collect();
    if added.is_empty() {
        return Ok(());
    }
    let cwd = memory_cwd(cmd, state);
    let noted = try_load_memory(cmd.store, &cwd)?.removed;
    if noted.iter().any(|gone| added.contains(gone)) {
        update_memory(cmd.store, &cwd, |data| {
            data.removed.retain(|gone| !added.contains(gone))
        })?;
    }
    Ok(())
}

/// With memory off nothing is written for the project, this note included.
fn keep_out(cmd: &Command, cwd: &str, text: &str) -> io::Result<()> {
    if cmd.store.load_config().memory != MemoryMode::Off {
        note_removed(cmd.store, cwd, text)?;
    }
    Ok(())
}

/// A removed rule is gone: the copy kept for the project goes too, or it would be back next time.
fn remove(cmd: &Command, state: &mut State, id: &str) -> io::Result<Output> {
    if id.is_empty() {
        return Ok(Output::usage("Usage: remove <rN|all>"));
    }
    let cwd = memory_cwd(cmd, state);
    if id == "all" {
        let live: Vec<usize> = (0..state.rules.len())
            .filter(|&i| matches!(state.rules[i].status, RuleStatus::Active | RuleStatus::Proposed))
            .collect();
        for &i in &live {
            set_rule_status(state, i, RuleStatus::Removed);
            if state.rules[i].memory_id.is_some() {
                forget_kept(cmd.store, &cwd, &state.rules[i])?;
                state.rules[i].memory_id = None;
            }
            keep_out(cmd, &cwd, &state.rules[i].text)?;
        }
        let ids: Vec<&str> = live.iter().map(|&i| state.rules[i].id.as_str()).collect();
        return Ok(Output::ok(if ids.is_empty() {
            "No rules to remove.".to_owned()
        } else {
            format!("Removed {}.", ids.join(", "))
        }));
    }
    let Some(i) = rule_index(state, id).filter(|&i| state.rules[i].status != RuleStatus::Removed) else {
        return Ok(Output::failed(format!("No rule {id}. See /reflector list.")));
    };
    set_rule_status(state, i, RuleStatus::Removed);
    let mut hint = String::new();
    if state.rules[i].memory_id.is_some() {
        if let Some(k) = forget_kept(cmd.store, &cwd, &state.rules[i])? {
            hint = format!("\n  Also removed from project memory ({k}).");
        }
        state.rules[i].memory_id = None;
    }
    let rule = &state.rules[i];
    keep_out(cmd, &cwd, &rule.text)?;
    Ok(Output::ok(format!("Removed {}: {}{hint}", rule.id, rule.text)))
}

/// A rule the user rewords is kept for the project in its new words at once: the session may have
/// ended, and then nothing else would carry them over.
fn reword_kept(cmd: &Command, state: &mut State, id: &str) -> io::Result<String> {
    let Some(i) = rule_index(state, id).filter(|&i| state.rules[i].status == RuleStatus::Active) else {
        return Ok(String::new());
    };
    if state.rules[i].memory_id.is_none() {
        return Ok(String::new());
    }
    let own = &state.rules[i];
    let found = update_memory(cmd.store, &memory_cwd(cmd, state), |data| {
        let at = kept_as(data, own)?;
        let rule = &mut data.rules[at];
        let replaced = std::mem::replace(&mut rule.text, redact(&own.text));
        rule.strikes = 0;
        rule.updated_at = now_iso();
        let (kept, new) = (rule.id.clone(), rule.text.clone());
        if replaced != new {
            note_replaced(&mut data.removed, replaced, &new);
        }
        Some(kept)
    })?;
    let Some(kept) = found else {
        return Ok(String::new());
    };
    state.rules[i].memory_id = Some(kept.clone());
    state.rules[i].revised_text_pending = false;
    Ok(format!("\n  Updated in project memory ({kept}) too."))
}

/// What to say, and the rules whose wording changed.
fn approve(state: &mut State, id: &str) -> (Output, Vec<String>) {
    let all = id.is_empty() || id == "all";
    let wanted = rule_index(state, id);
    let mut done = Vec::new();
    let mut revisions = Vec::new();
    for (i, r) in state.rules.iter_mut().enumerate() {
        if !(all || wanted == Some(i)) {
            continue;
        }
        if r.status == RuleStatus::Proposed {
            r.status = RuleStatus::Active;
            done.push(format!("Activated {}: {}", r.id, r.text));
        } else if r.status == RuleStatus::Active {
            revisions.extend(r.pending_revision.take().map(|text| (r.id.clone(), text)));
        }
    }
    let mut revised = Vec::new();
    for (rule, text) in revisions {
        match revise_rule(state, &rule, &text) {
            Ok(res) => {
                done.push(format!("Revised {rule}: {}", res.rule.text));
                revised.push(rule);
            }
            Err(errors) => done.push(format!("Revision of {rule} not applied: {}", errors.join(" "))),
        }
    }
    if done.is_empty() {
        let said = if id.is_empty() {
            "No proposed rules.".to_owned()
        } else {
            format!("No proposed rule {id}.")
        };
        return (Output::failed(said), revised);
    }
    (Output::ok(done.join("\n")), revised)
}

fn reject(state: &mut State, id: &str) -> Output {
    let Some(i) = rule_index(state, id) else {
        return Output::failed(format!("No proposed rule {id}."));
    };
    if state.rules[i].status == RuleStatus::Proposed {
        set_rule_status(state, i, RuleStatus::Rejected);
        return Output::ok(format!("Rejected {}.", state.rules[i].id));
    }
    match state.rules[i].pending_revision.take() {
        Some(_) => Output::ok(format!(
            "Rejected the revision of {}; the rule is unchanged.",
            state.rules[i].id
        )),
        None => Output::failed(format!("No proposed rule {id}.")),
    }
}

fn remember(cmd: &Command, state: &mut State, id: &str) -> io::Result<Output> {
    let Some(i) = rule_index(state, id).filter(|&i| state.rules[i].status == RuleStatus::Active) else {
        return Ok(Output::failed(format!("No active rule {id}. See /reflector list.")));
    };
    let rule = &state.rules[i];
    let cwd = memory_cwd(cmd, state);
    if rule.memory_id.is_some() {
        // It may have been forgotten since.
        let found = update_memory(cmd.store, &cwd, |data| {
            let at = kept_as(data, rule)?;
            let kept = &mut data.rules[at];
            if kept.text != redact(&rule.text) {
                kept.text = redact(&rule.text);
                kept.strikes = 0;
            }
            Some(kept.id.clone())
        })?;
        if let Some(k) = found {
            let said = format!("{} is already kept for this project as {k}.", rule.id);
            state.rules[i].memory_id = Some(k);
            state.rules[i].model_revised = false;
            state.rules[i].remember = true;
            return Ok(Output::ok(said));
        }
    }
    let cfg = cmd.store.load_config();
    let candidate = Remember {
        text: &rule.text,
        memory_id: None,
        session_id: &state.session_id,
        reason: "manual",
        spoken: spoken(rule),
    };
    let kept = match remember_rule(cmd.store, &cwd, &candidate, &cfg)? {
        Remembered::Created(k) | Remembered::Kept(k) => k,
        Remembered::Rejected(errors) => return Ok(Output::failed(format!("Not kept: {}", errors.join(" ")))),
    };
    state.rules[i].memory_id = Some(kept.id.clone());
    state.rules[i].remember = true;
    state.rules[i].model_revised = false;
    let off = if cfg.memory == MemoryMode::Off {
        "\n  Project memory is off, so it will not load into new sessions until you run: /reflector memory trusted"
    } else {
        ""
    };
    Ok(Output::ok(format!(
        "Kept {} for this project as {}.{off}",
        state.rules[i].id, kept.id
    )))
}

fn record(cmd: &Command, state: &mut State, cfg: &Config) -> Output {
    let text = cmd.args.iter().skip(1).cloned().collect::<Vec<_>>().join(" ");
    let Some(kind) = MistakeType::parse(cmd.arg(0)).filter(|_| cmd.args.len() > 1) else {
        return Output::usage(format!(
            "Usage: record <{}> \"<what went wrong>\" [--key K]",
            mistake_type_list()
        ));
    };
    let description = truncate(&redact(&crate::text::one_line(&text)), 220);
    let key = cmd.flags.key.as_deref().filter(|k| !k.is_empty()).map(redact);
    let det = Detection {
        source: Source::Agent,
        kind,
        subtype: "self_reported".to_owned(),
        key: key.as_ref().map_or_else(String::new, |k| format!("agent|{k}")),
        keywords: tokenize(&format!("{} {description}", key.as_deref().unwrap_or("")), 12),
        evidence: description.clone(),
        description,
        ..Detection::default()
    };
    let outcome = record_mistake(state, &det, cfg);
    let Some(i) = outcome.pattern else {
        return Output::ok(format!("Not recorded: tracking of {kind} is off."));
    };
    let p = &state.patterns[i];
    if outcome.event == Event::Dismissed {
        return Output::ok(format!("Ignored: pattern {} was dismissed.", p.id));
    }
    let mut lines = vec![format!(
        "Recorded under {} ({}/{}).",
        p.id,
        p.count,
        cfg.threshold_for(p.kind)
    )];
    if outcome.event == Event::Threshold {
        lines.push(String::new());
        lines.push(build_rule_request(state, p, cfg));
    }
    Output::ok(lines.join("\n"))
}

fn mode(cmd: &Command, state: &mut State, cfg: &Config) -> io::Result<Output> {
    let value = match cmd.name.as_str() {
        "enable" => Mode::Auto.to_string(),
        "disable" => Mode::Off.to_string(),
        _ => cmd.arg(0).to_owned(),
    };
    if value.is_empty() {
        let scope = if state.settings.mode.is_some() {
            " (session override)"
        } else {
            ""
        };
        return Ok(Output::ok(format!("Mode: {}{scope}", cfg.mode)));
    }
    let Some(mode) = Mode::parse(&value) else {
        let all: Vec<&str> = Mode::ALL.iter().map(|m| m.as_str()).collect();
        return Ok(Output::usage(format!("Mode must be one of: {}", all.join(", "))));
    };
    if cmd.flags.global {
        // First the file: if it cannot be changed, the session keeps its own setting.
        cmd.store.save_config(vec![("mode", mode.encode())])?;
        state.settings.mode = None;
        return Ok(Output::ok(format!(
            "Mode set to {mode} (global default; current session overrides cleared)."
        )));
    }
    state.settings.mode = Some(mode);
    let note = if mode == Mode::Off {
        " Mistakes are still tracked; no rules are generated."
    } else {
        ""
    };
    Ok(Output::ok(format!("Mode for this session: {mode}.{note}")))
}

fn threshold(cmd: &Command, state: &mut State, cfg: &Config) -> io::Result<Output> {
    if cmd.arg(0).is_empty() {
        return Ok(Output::ok(format!("Threshold: {}", cfg.threshold)));
    }
    let Some(n) = to_int(cmd.arg(0)).filter(|n| (2..=20).contains(n)) else {
        return Ok(Output::usage("Threshold must be an integer from 2 to 20."));
    };
    if cmd.flags.global {
        cmd.store.save_config(vec![("threshold", json!(n))])?;
        state.settings.threshold = None;
        return Ok(Output::ok(format!(
            "Threshold set to {n} (global default; current session overrides cleared)."
        )));
    }
    state.settings.threshold = Some(n);
    Ok(Output::ok(format!("Threshold for this session: {n}.")))
}

fn import(cmd: &Command, state: &mut State, cfg: &Config) -> Output {
    let file = cmd.arg(0);
    let candidates = match importable(&project_cwd(cmd, state), file) {
        Ok(candidates) => candidates,
        Err(output) => return output,
    };
    let mut tally = Tally::default();
    for text in &candidates {
        tally.count(add_rule(state, text, None, RuleSource::User, cfg).is_ok(), text);
    }
    tally.said(file, "session")
}
