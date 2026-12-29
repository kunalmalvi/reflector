//! Changes to the JSON settings a harness shares with the user. Each adds Reflector's entries, or
//! with `install` false removes them, and touches nothing else.

use std::collections::HashMap;

use serde_json::Value;

use super::doc::{Member, Node};
use super::own::{contains_hook, is_hook};

fn not_a(what: &str, kind: &str) -> String {
    format!("`{what}` is not {kind}")
}

/// Removes Reflector's hooks from a list of entries, and the groups that leaves empty. Returns where
/// the first one was.
fn strip_list(entries: &mut Vec<Node>, platform: &str) -> Option<usize> {
    let mut first = None;
    let mut i = 0;
    while i < entries.len() {
        let mut gone = is_hook(&entries[i], platform);
        let mut removed = gone;
        if !gone {
            if let Some(inner) = entries[i].get_mut("hooks").and_then(Node::items_mut) {
                let count = inner.len();
                inner.retain(|hook| !is_hook(hook, platform));
                removed = inner.len() < count;
                gone = removed && inner.is_empty();
            }
        }
        if removed {
            first.get_or_insert(i);
        }
        if gone {
            entries.remove(i);
        } else {
            i += 1;
        }
    }
    first
}

/// `events` is `{event: [entry, ...]}`. Reflector's entries become those of `added`, in the places
/// the old ones had. Returns whether this removed any.
fn edit_events(events: &mut Vec<Member>, added: Vec<(String, Vec<Node>)>, platform: &str) -> Result<bool, String> {
    let mut places = HashMap::new();
    let mut emptied = Vec::new();
    for member in events.iter_mut() {
        if let Some(entries) = member.value.items_mut() {
            if let Some(first) = strip_list(entries, platform) {
                places.insert(member.key.clone(), first);
                if entries.is_empty() {
                    emptied.push(member.key.clone());
                }
            }
        }
    }
    for (event, entries) in added {
        match events.iter_mut().rev().find(|m| m.key == event) {
            Some(member) => {
                let list = member.value.items_mut().ok_or_else(|| not_a(&event, "a list"))?;
                let at = places.get(&event).map_or(list.len(), |&at| at.min(list.len()));
                list.splice(at..at, entries);
                emptied.retain(|e| *e != event);
            }
            None => events.push(Member::new(&event, Node::Array(entries))),
        }
    }
    events.retain(|m| !(emptied.contains(&m.key) && m.value.items().is_some_and(Vec::is_empty)));
    Ok(!places.is_empty())
}

/// The events and entries in `{event: [entry, ...]}`.
fn entries_of(events: Option<&Value>) -> Vec<(String, Vec<Node>)> {
    events
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(event, entries)| {
            let entries = entries.as_array().into_iter().flatten();
            (event.clone(), entries.map(Node::from_value).collect())
        })
        .collect()
}

/// Edits `root[key]`, an object of events, creating it to add to and dropping it when emptied.
fn edit_under(root: &mut Node, key: &str, added: Vec<(String, Vec<Node>)>, platform: &str) -> Result<(), String> {
    let adding = !added.is_empty();
    let Some(members) = root.members_mut() else {
        return Ok(());
    };
    let null = |node: &Node| matches!(node, Node::Scalar(s) if s == "null");
    match members.iter().rposition(|m| m.key == key) {
        None if adding => members.push(Member::new(key, Node::Object(Vec::new()))),
        None => return Ok(()),
        Some(at) if adding && null(&members[at].value) => members[at].value = Node::Object(Vec::new()),
        Some(_) => {}
    }
    let Some(at) = members.iter().rposition(|m| m.key == key) else {
        return Ok(());
    };
    let Some(events) = members[at].value.members_mut() else {
        return if adding { Err(not_a(key, "an object")) } else { Ok(()) };
    };
    let removed = edit_events(events, added, platform)?;
    if removed && events.is_empty() {
        members.remove(at);
    }
    Ok(())
}

/// `{"hooks": {event: [...]}}`, as most harnesses have it.
pub fn hooks(root: &mut Node, addition: &Value, install: bool, platform: &str) -> Result<(), String> {
    let added = entries_of(addition.get("hooks").filter(|_| install));
    edit_under(root, "hooks", added, platform)
}

/// The events at the top level, as OpenHands and Droid also read them.
pub fn flat_hooks(root: &mut Node, addition: &Value, install: bool, platform: &str) -> Result<(), String> {
    let mut added = entries_of(addition.get("hooks").filter(|_| install));
    let Some(events) = root.members_mut() else {
        return Ok(());
    };
    for (event, _) in &mut added {
        // The file may spell an event `pre_tool_use`; having both spellings is an error.
        let snake = snake_case(event);
        if events.iter().any(|m| m.key == snake) {
            *event = snake;
        }
    }
    edit_events(events, added, platform).map(drop)
}

fn snake_case(event: &str) -> String {
    let mut snake = String::new();
    for c in event.chars() {
        if c.is_ascii_uppercase() && !snake.is_empty() {
            snake.push('_');
        }
        snake.push(c.to_ascii_lowercase());
    }
    snake
}

/// Cursor's file also states a version. An empty list of hooks is kept rather than none.
pub fn cursor(root: &mut Node, addition: &Value, install: bool) -> Result<(), String> {
    let before = root.clone();
    hooks(root, addition, install, "cursor")?;
    if !install && *root == before {
        return Ok(());
    }
    if let Some(members) = root.members_mut() {
        for (key, value) in [
            ("version", Node::Scalar("1".to_owned())),
            ("hooks", Node::Object(Vec::new())),
        ] {
            if !members.iter().any(|m| m.key == key) {
                members.push(Member::new(key, value));
            }
        }
    }
    Ok(())
}

/// Antigravity's file is keyed by hook name, and each holds its own events. Reflector's is
/// `reflector`; one of that name that does not run Reflector is the user's.
pub fn antigravity(root: &mut Node, addition: &Value, install: bool) -> Result<(), String> {
    let theirs = root
        .get("reflector")
        .is_some_and(|entry| !contains_hook(entry, "antigravity"));
    if theirs {
        return if install {
            Err("It has a hook of your own named `reflector`; rename that one".to_owned())
        } else {
            Ok(())
        };
    }
    let added = entries_of(addition.get("reflector").filter(|_| install));
    edit_under(root, "reflector", added, "antigravity")?;
    // Nothing but the switch that turned it off.
    if let Some(members) = root.members_mut() {
        members.retain(|m| {
            m.key != "reflector"
                || install
                || !m
                    .value
                    .members()
                    .is_some_and(|inner| inner.iter().all(|m| m.key == "enabled"))
        });
    }
    Ok(())
}

fn object_at<'a>(members: &'a mut Vec<Member>, key: &str) -> Result<&'a mut Vec<Member>, String> {
    let at = match members.iter().rposition(|m| m.key == key) {
        Some(at) => at,
        None => {
            members.push(Member::new(key, Node::Object(Vec::new())));
            members.len() - 1
        }
    };
    members[at].value.members_mut().ok_or_else(|| not_a(key, "an object"))
}

/// Sets every setting in `from`, and keeps the others.
fn fill(members: &mut Vec<Member>, from: &Value) -> Result<(), String> {
    for (key, value) in from.as_object().into_iter().flatten() {
        if value.is_object() {
            fill(object_at(members, key)?, value)?;
        } else {
            match members.iter_mut().rev().find(|m| m.key == *key) {
                Some(member) => member.value = Node::from_value(value),
                None => members.push(Member::new(key, Node::from_value(value))),
            }
        }
    }
    Ok(())
}

/// Whether `openclaw.json` enables a plugin named `reflector` the way `install` does.
pub fn openclaw_entry(root: &Node) -> bool {
    root.get("plugins")
        .and_then(|p| p.get("entries"))
        .and_then(|e| e.get("reflector"))
        .and_then(|r| r.get("hooks"))
        .is_some_and(|h| h.get("allowConversationAccess").is_some())
}

/// OpenClaw's settings name the plugins that may run. Reflector adds its own entry, and joins the
/// allow list only if the user already keeps one, since creating it would restrict other plugins.
/// Returns a remark for the user.
pub fn openclaw(root: &mut Node, entry: &Value, install: bool) -> Result<Option<String>, String> {
    let listed = Node::from_value(&Value::from("reflector"));
    let Some(members) = root.members_mut() else {
        return Ok(None);
    };
    if install {
        let plugins = object_at(members, "plugins")?;
        let entries = object_at(plugins, "entries")?;
        // What else the user set for the plugin stays.
        fill(object_at(entries, "reflector")?, entry)?;
        if let Some(allow) = plugins.iter_mut().rev().find(|m| m.key == "allow") {
            let allow = allow
                .value
                .items_mut()
                .ok_or_else(|| not_a("plugins.allow", "a list"))?;
            if !allow.is_empty() && !allow.contains(&listed) {
                allow.push(listed);
            }
        }
        return Ok(None);
    }
    let Some(at) = members.iter().rposition(|m| m.key == "plugins") else {
        return Ok(None);
    };
    let Some(plugins) = members[at].value.members_mut() else {
        return Ok(None);
    };
    let mut removed = false;
    if let Some(e) = plugins.iter().rposition(|m| m.key == "entries") {
        if let Some(entries) = plugins[e].value.members_mut() {
            let count = entries.len();
            entries.retain(|m| m.key != "reflector");
            removed = entries.len() < count;
            if removed && entries.is_empty() {
                plugins.remove(e);
            }
        }
    }
    let mut remark = None;
    if removed {
        if let Some(allow) = plugins
            .iter_mut()
            .rev()
            .find(|m| m.key == "allow")
            .and_then(|m| m.value.items_mut())
        {
            if !allow.is_empty() && allow.iter().all(|name| *name == listed) {
                remark = Some("kept `reflector` in plugins.allow: an empty list would let every plugin run".to_owned());
            } else {
                allow.retain(|name| *name != listed);
            }
        }
    }
    if removed && plugins.is_empty() {
        members.remove(at);
    }
    Ok(remark)
}
