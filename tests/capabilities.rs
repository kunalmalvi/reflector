//! `docs/capabilities.md` is written from the code, so that it cannot say something else.
//! After a change to a harness, run `UPDATE_DOCS=1 cargo test --test capabilities`.

use std::fs;
use std::path::Path;

use reflector::harness::{Harness, ALL};

/// Built from their documentation: these need paid accounts, and nobody has run them.
const UNTRIED: &[&str] = &["cursor", "devin", "augment", "amp", "droid"];

fn yes(flag: bool) -> &'static str {
    if flag {
        "yes"
    } else {
        "no"
    }
}

fn before_a_call(h: Harness) -> &'static str {
    if h.can_inject("pre-tool") {
        "yes"
    } else if h.refuses_to_inject() {
        "by refusing it once"
    } else {
        "no, after it"
    }
}

fn table() -> String {
    let mut out = String::from(
        "# What each tool lets Reflector do\n\n\
         Written from `src/harness.rs` by `tests/capabilities.rs`. Do not edit by hand.\n\n\
         | Tool | Run with the real program | Sees your messages | Adds text with your message | Adds text before a tool call | Learns from a confirmed fix | Reads the whole turn | Holds a turn to ask for a rule | Shows you a \"saved\" notice |\n\
         |---|---|---|---|---|---|---|---|---|\n",
    );
    for &h in ALL {
        let row = [
            h.title,
            yes(!UNTRIED.contains(&h.name)),
            yes(h.hears_user()),
            yes(h.can_inject("user-prompt")),
            before_a_call(h),
            yes(h.reports_success()),
            if h.whole_turn { "yes" } else { "last reply only" },
            yes(h.continues),
            yes(h.shows_notices()),
        ];
        out.push_str(&format!("| {} |\n", row.join(" | ")));
    }
    out.push_str(
        "\n- Claude Code and Codex CLI are plugins. The others are set up with `reflector install <name>`.\n\
         - \"Run with the real program\" means CI installs Reflector into the tool and checks that a rule is asked for, saved, applied and given to the next session. A scripted stand-in plays the AI model.\n\
         - Kiro was run as the CLI with engine V3, not as the IDE or Kiro Web.\n\
         - Where a column says no, Reflector uses the next event the tool does accept, or leaves that feature out.\n",
    );
    out
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn the_capability_table_matches_the_code() {
    let file = root().join("docs/capabilities.md");
    let wanted = table();
    if std::env::var_os("UPDATE_DOCS").is_some() {
        fs::write(&file, &wanted).unwrap();
    }
    let written = fs::read_to_string(&file).unwrap_or_default().replace("\r\n", "\n");
    assert!(written == wanted, "run: UPDATE_DOCS=1 cargo test --test capabilities");
}

#[test]
fn every_tool_said_to_have_run_is_one_ci_installs() {
    let plan = fs::read_to_string(root().join(".github/plan.py")).unwrap();
    for h in ALL {
        let plugin = matches!(h.name, "claude" | "codex");
        if !plugin && !UNTRIED.contains(&h.name) {
            assert!(plan.contains(&format!("\"{}\"", h.name)), "{}", h.name);
        }
    }
}
