//! Resolve names once per start, against the account that will actually run.
//! Only the client needs server definitions. Keep names and paths alone here.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::json::Value;
use crate::meta::SlimSeat;

#[derive(Default)]
pub(super) struct Tools {
    pub(super) servers: BTreeSet<String>,
    skills: BTreeMap<String, PathBuf>,
    record: Option<PathBuf>,
    denied: Vec<String>,
    pub(super) words: String,
}

pub(super) fn selectable(name: &str) -> bool {
    name != "none" && crate::config::is_agent_name(name)
}

#[derive(Default)]
struct Record {
    servers: Vec<String>,
    synced: Option<String>,
}

fn record(bytes: &[u8]) -> Option<Record> {
    let root = crate::json::parse(std::str::from_utf8(bytes).ok()?).ok()?;
    let servers = match root.get("mcpServers") {
        Some(Value::Obj(entries)) => entries
            .iter()
            .filter(|(key, _)| !key.is_empty())
            .map(|(key, _)| key.clone())
            .collect(),
        _ => Vec::new(),
    };
    let synced = root.get("oauthAccount").and_then(|login| {
        let org = login.get_str("organizationUuid")?;
        let user = login.get_str("accountUuid")?;
        (crate::archive::is_canonical_uuid(org) && crate::archive::is_canonical_uuid(user))
            .then(|| format!("{org}_{user}"))
    });
    Some(Record { servers, synced })
}

// Follow an account link as the quota reader does. Still give the client
// its own path, so the launch and the client's other settings agree.
fn read_record(path: &Path) -> Option<Record> {
    let crate::launch_cmd::Resolved::Path(file) =
        crate::run::canonical_config_home(&crate::launch_cmd::Resolved::Path(path.to_owned()))
            .ok()?
    else {
        return None;
    };
    let crate::store::SourceRead::Ready(bytes) =
        crate::store::read_capped(&file, 4 * 1024 * 1024).ok()?
    else {
        return None;
    };
    record(&bytes)
}

pub(crate) fn exercise_record(bytes: &[u8]) {
    let _ = std::hint::black_box(record(bytes));
}

impl Tools {
    fn skills_in(&mut self, root: &Path) {
        let Ok(entries) = crate::store::stream_entries(root) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !selectable(&name) || self.skills.contains_key(&name) {
                continue;
            }
            let file = entry.path().join("SKILL.md");
            if crate::archive::regular_file(&file)
                && file.to_str().is_some_and(|s| !s.contains(['\n', '\r']))
            {
                self.skills.insert(name, file);
            }
        }
    }

    pub(super) fn claude(
        &mut self,
        seat: &SlimSeat,
        account: &Path,
        explicit: Option<&Path>,
        home: &Path,
    ) {
        if seat.mcp.is_empty() && seat.skill.is_empty() {
            return;
        }
        let path = explicit.unwrap_or(home).join(".claude.json");
        let data = read_record(&path).unwrap_or_default();
        self.record = Some(path);
        for name in data.servers {
            if selectable(&name) {
                self.servers.insert(name.clone());
            }
            if !seat.mcp.contains(&name) {
                // Even names outside the request grammar have to be denied.
                self.denied.push(name);
            }
        }
        if !seat.skill.is_empty() {
            let skills = account.join("skills");
            self.skills_in(&skills);
            if let Some(pair) = data.synced {
                self.skills_in(&skills.join("synced").join(pair));
            }
        }
    }

    pub(super) fn codex_skills(&mut self, account: &Path, home: Option<&Path>) {
        let own = account.join("skills");
        self.skills_in(&own);
        if let Some(base) = home {
            self.skills_in(&base.join(".agents/skills"));
        }
        self.skills_in(&own.join(".system"));
    }

    pub(super) fn mcp_config(
        &self,
        seat: &SlimSeat,
        fields: &mut Vec<(String, Value)>,
    ) -> Result<String, String> {
        let mut allowed = seat
            .mcp
            .iter()
            .filter(|name| self.servers.contains(*name))
            .peekable();
        if allowed.peek().is_none() {
            return Ok(r#"'{"mcpServers":{}}'"#.into());
        }
        let entry = |name: &String| Value::obj([("serverName", Value::str(name))]);
        fields.push((
            "allowedMcpServers".into(),
            Value::Arr(allowed.map(entry).collect()),
        ));
        fields.push((
            "deniedMcpServers".into(),
            Value::Arr(self.denied.iter().map(entry).collect()),
        ));
        let path = self
            .record
            .as_ref()
            .and_then(|p| p.to_str())
            .ok_or("--slim needs a UTF-8 Claude record path")?;
        Ok(crate::words::shell_quote(path))
    }

    pub(super) fn require(&self, seat: &SlimSeat, explicit: Option<&Path>) -> Result<(), String> {
        let mut errors = Vec::new();
        for name in &seat.mcp {
            if self.servers.contains(name) {
                continue;
            }
            let known = self
                .servers
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            let mut reason = format!("Unknown --mcp {name}. Known MCP servers: [{known}].");
            if self.record.is_some() && self.servers.is_empty() {
                let prefix = explicit.map_or_else(String::new, |path| {
                    format!(
                        "CLAUDE_CONFIG_DIR={} ",
                        crate::words::shell_quote(&path.to_string_lossy())
                    )
                });
                let _ = write!(
                    reason,
                    " Check .claude.json or run {prefix}claude mcp add --scope user {name} …"
                );
            }
            errors.push(reason);
        }
        for name in &seat.skill {
            if !self.skills.contains_key(name) {
                let known = self
                    .skills
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                errors.push(format!("Unknown --skill {name}. Known skills: [{known}]."));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join(" "))
        }
    }

    pub(super) fn describe(&self, seat: &SlimSeat) -> (String, Vec<String>) {
        let mut text = String::new();
        let mut missing = Vec::new();
        for name in &seat.mcp {
            if self.servers.contains(name) {
                let _ = write!(
                    text,
                    "\nMCP server for this task: {name}. Its tools can take a few seconds to appear. Tell your owner if they remain unavailable."
                );
            } else {
                missing.push(format!("MCP server {name}"));
            }
        }
        for name in &seat.skill {
            if let Some(file) = self.skills.get(name) {
                let _ = write!(
                    text,
                    "\nSkill for this task: {name}. Read {} before you start.",
                    file.display()
                );
            } else {
                missing.push(format!("Skill {name}"));
            }
        }
        for item in &missing {
            let _ = write!(
                text,
                "\n{item} is not available in this account. Tell your owner."
            );
        }
        (text, missing)
    }
}
