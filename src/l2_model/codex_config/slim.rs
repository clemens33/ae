//! Slim launch policy. Only names and transport kinds cross the layer boundary.
use std::collections::BTreeMap;

use super::{Scan, Value};

pub(crate) const COMMON: &[(&str, &str)] = &[
    ("agents.enabled", "false"),
    ("features.apps", "false"),
    // Codex applies this legacy name after the current spelling.
    ("features.connectors", "false"),
    ("features.plugins", "false"),
    ("features.multi_agent_v2", "false"),
    ("skills.include_instructions", "false"),
];
pub(crate) const BARE: (&str, &str) = ("project_doc_max_bytes", "0");

fn feature(name: &str) -> bool {
    matches!(name, "apps" | "connectors" | "plugins" | "multi_agent_v2")
}

/// Name only the conflicting key, even when its value is a credential.
fn reserved(setting: &str) -> Option<String> {
    let (key, _) = setting.split_once('=')?;
    // The client splits CLI overrides on raw dots. A server name
    // such as @x is allowed there even though it is not a bare TOML key.
    let mut path = key.trim().split('.').map(str::trim);
    let first = path.next()?;
    match first {
        "features" => match path.next() {
            Some(name) if feature(name) => Some(format!("features.{name}")),
            Some(_) => None,
            None => Some("features".into()),
        },
        "skills"
        | "apps"
        | "plugins"
        | "agents"
        | "mcp_servers"
        | "project_doc_max_bytes"
        | "developer_instructions"
        | "model_instructions_file" => Some(first.to_owned()),
        _ => None,
    }
}

pub(crate) fn check(words: &[String]) -> Result<(), String> {
    let mut iter = words.iter();
    while let Some(word) = iter.next() {
        let refusal = |key: &str| format!("--slim conflicts with {key} in the Codex profile");
        let (flag, attached) = word
            .split_once('=')
            .map_or((word.as_str(), None), |(key, value)| (key, Some(value)));
        if matches!(flag, "--" | "--cd" | "--worktree" | "--remote") {
            return Err(refusal(flag));
        }
        if flag.starts_with("-C") {
            return Err(refusal("-C"));
        }
        let mut argument = || {
            attached
                .or_else(|| iter.next().map(String::as_str))
                .filter(|value| !value.starts_with('-'))
                .ok_or_else(|| refusal(flag))
        };
        if flag == "--enable" && feature(argument()?) {
            return Err(refusal("--enable"));
        }
        let setting = match flag {
            "-c" | "--config" => argument()?,
            _ => {
                let Some(rest) = word.strip_prefix("-c") else {
                    continue;
                };
                rest.strip_prefix('=').unwrap_or(rest)
            }
        };
        if let Some(key) = reserved(setting) {
            return Err(refusal(&key));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum Transport {
    Command,
    Url,
}

#[derive(Default)]
pub(crate) struct Layer {
    pub(crate) servers: BTreeMap<String, Option<Transport>>,
    pub(crate) profile: Option<String>,
    pub(crate) enforced: BTreeMap<String, bool>,
}

fn managed_conflict(path: &[String], value: &Value, bare: bool) -> Option<&'static str> {
    match path {
        [key] if key == "developer_instructions" => return Some("developer_instructions"),
        _ => {}
    }
    // A feature table may set enabled explicitly. Its header alone
    // carries no boolean, the following leaf decides.
    let key = match path {
        [group, name] if group == "features" && feature(name) && matches!(value, Value::Other) => {
            return None;
        }
        [group, name, field] if group == "features" && feature(name) && field == "enabled" => {
            format!("features.{name}")
        }
        _ => path.join("."),
    };
    COMMON
        .iter()
        .copied()
        .chain(bare.then_some(BARE))
        .find_map(|(name, required)| {
            (key == name && !matches!(value, Value::Bare(v) if v == required)).then_some(name)
        })
}

/// The managed layer overrides even the command line. Refuse any incompatible
/// setting there, including a server explicitly switched back on.
pub(crate) fn read(bytes: &[u8], managed: bool, bare: bool) -> Result<Layer, &'static str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "config")?;
    let mut layer = Layer::default();
    let mut conflict = None;
    Scan::new(text.trim_start_matches('\u{feff}'))
        .walk(
            &mut |path, value| {
                if managed {
                    conflict = conflict.or_else(|| managed_conflict(path, value, bare));
                }
                match (path, value) {
                    ([key], Value::Str(name)) if key == "profile" => {
                        layer.profile = Some(name.clone());
                    }
                    ([key, id, fields @ ..], _) if key == "mcp_servers" => {
                        let kind = layer.servers.entry(id.clone()).or_default();
                        match fields {
                            [field] if field == "command" => *kind = Some(Transport::Command),
                            [field] if field == "url" => *kind = Some(Transport::Url),
                            [field] if managed && field == "enabled" => match value {
                                Value::Bare(v) if matches!(v.as_str(), "true" | "false") => {
                                    layer.enforced.insert(id.clone(), v == "true");
                                }
                                _ => conflict = Some("mcp_servers.enabled"),
                            },
                            _ => {}
                        }
                    }
                    _ => {}
                }
            },
            true,
        )
        .map_err(|_| "config")?;
    match conflict {
        Some(key) => Err(key),
        None => Ok(layer),
    }
}
