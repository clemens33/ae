//! The global Teams section and owner-held key and target files.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::config::{self, ConfigError, ConfigLine};
use crate::json::Value;
use crate::store::{
    Identity,
    private::{FileMode, read_owned_file},
};
use crate::telegram::{
    expand_home, parse_id_list,
    scope::{Mode, Selector},
};
use ureq::http::{HeaderValue, Uri};

const SECRET_CAP: u64 = 16 * 1024;
const KEYS: &[&str] = &[
    "enabled",
    "endpoint",
    "key_file",
    "target_file",
    "account_id",
    "allowed_user_ids",
    "call_tool",
    "tool_arg",
    "args_arg",
    "query_arg",
    "context_arg",
    "profile_tool",
    "list_tool",
    "send_tool",
    "self_marker",
    "poll_secs",
    "scope",
    "also",
];

/// Validated configuration. The target and transport settings can only be
/// constructed by the loader. No key material is retained here.
#[derive(Clone)]
pub struct Settings {
    enabled: bool,
    pub(super) endpoint: String,
    home: PathBuf,
    key_file: PathBuf,
    pub(super) account_id: String,
    pub(super) team: String,
    pub(super) channel: String,
    allowed_user_ids: Vec<String>,
    pub(super) call_tool: String,
    pub(super) tool_arg: String,
    pub(super) args_arg: String,
    pub(super) query_arg: Option<String>,
    pub(super) context_arg: Option<String>,
    pub(super) profile_tool: String,
    pub(super) list_tool: Option<String>,
    pub(super) send_tool: String,
    self_marker: Option<String>,
    poll_secs: u64,
    scope: Mode,
    also: Vec<Selector>,
}

impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Settings { configured }")
    }
}

impl Settings {
    /// Whether the global section opts in to the bridge.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Inbound exists only with a nonempty allow-list.
    #[must_use]
    pub fn allowed_user_ids(&self) -> &[String] {
        &self.allowed_user_ids
    }

    /// The expected profile id, for the worker's self filter.
    #[must_use]
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    /// The configured self-message marker, when present.
    #[must_use]
    pub fn self_marker(&self) -> Option<&str> {
        self.self_marker.as_deref()
    }

    /// Poll interval in seconds.
    #[must_use]
    pub const fn poll_secs(&self) -> u64 {
        self.poll_secs
    }

    /// Whether full chat from every session is admitted.
    #[must_use]
    pub fn scope_is_all(&self) -> bool {
        self.scope == Mode::All
    }

    /// Exact session names or canonical UUIDs in the additional scope list.
    pub fn also_sessions(&self) -> impl Iterator<Item = &str> {
        self.also.iter().map(|selector| match selector {
            Selector::Id(id) | Selector::Name(id) => id.as_str(),
        })
    }

    /// A binding over the four configured values, with an unambiguous JSON
    /// array encoding. The allow-list and key rotation do not change it.
    #[must_use]
    pub fn binding_digest(&self) -> String {
        let values = [&self.endpoint, &self.account_id, &self.team, &self.channel];
        crate::install::sha256_hex(
            Value::Arr(values.into_iter().map(Value::str).collect())
                .render()
                .as_bytes(),
        )
    }

    pub(super) fn key(&self) -> Option<Key> {
        read_key(&self.home, &self.key_file)
    }
}

/// The selected config file and line, with fixed diagnostic words only.
#[derive(Debug)]
pub struct SettingsError {
    path: PathBuf,
    line: usize,
    field: Option<&'static str>,
    reason: &'static str,
}

impl SettingsError {
    fn new(path: &Path, line: usize, field: Option<&'static str>, reason: &'static str) -> Self {
        Self {
            path: path.to_owned(),
            line,
            field,
            reason,
        }
    }
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: [teams]", self.path.display(), self.line)?;
        if let Some(field) = self.field {
            write!(f, " {field}")?;
        }
        write!(f, " {}", self.reason)
    }
}

impl std::error::Error for SettingsError {}

struct Fields<'a> {
    path: &'a Path,
    header: usize,
    values: BTreeMap<&'a str, (usize, String)>,
}

impl Fields<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(|(_, value)| value.as_str())
    }

    fn error(&self, key: &'static str, reason: &'static str) -> SettingsError {
        let line = self.values.get(key).map_or(self.header, |(line, _)| *line);
        SettingsError::new(self.path, line, Some(key), reason)
    }

    fn required(&self, key: &'static str) -> Result<String, SettingsError> {
        self.get(key)
            .filter(|value| !value.trim().is_empty() && !value.chars().any(char::is_control))
            .map(ToOwned::to_owned)
            .ok_or_else(|| self.error(key, "requires a nonempty value without control characters"))
    }

    fn optional(&self, key: &'static str) -> Result<Option<String>, SettingsError> {
        self.get(key).map(|_| self.required(key)).transpose()
    }
}

fn fields<'a>(path: &'a Path, text: &'a str) -> Result<Option<Fields<'a>>, SettingsError> {
    let mut section = None;
    let mut teams = false;
    for item in config::config_lines(path, text) {
        let item = item.map_err(|error| {
            let line = match error {
                ConfigError::InstructionBlock { line, .. }
                | ConfigError::UnterminatedInstructionBlock { line, .. } => line,
                _ => 1,
            };
            SettingsError::new(path, line, None, "invalid config block")
        })?;
        let ConfigLine::Plain(number, raw) = item else {
            continue;
        };
        let line = raw.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = config::section_header(line) {
            teams = name == "teams";
            if teams {
                if section.is_some() {
                    return Err(SettingsError::new(path, number, None, "duplicate section"));
                }
                section = Some(Fields {
                    path,
                    header: number,
                    values: BTreeMap::new(),
                });
            }
            continue;
        }
        if let Some(section) = section.as_mut().filter(|_| teams) {
            let (key, value) = config_row(line).ok_or_else(|| {
                SettingsError::new(path, number, None, "requires a key = value line")
            })?;
            if !KEYS.contains(&key) {
                return Err(SettingsError::new(path, number, None, "unknown key"));
            }
            if section.values.insert(key, (number, value)).is_some() {
                return Err(SettingsError::new(path, number, None, "duplicate key"));
            }
        }
    }
    Ok(section)
}

fn config_row(line: &str) -> Option<(&str, String)> {
    if let Some(entry) = config::parse_entry(line) {
        return Some(entry);
    }
    // The global grammar permits an empty allow-list or additional scope list.
    let (key, rhs) = line.split_once('=')?;
    let key = key.trim_end();
    let value = rhs.trim_start();
    (config::is_config_key(key) && (value.is_empty() || value.starts_with('#')))
        .then(|| (key, String::new()))
}

fn distinct(fields: &Fields<'_>, keys: &[&'static str]) -> Result<(), SettingsError> {
    let mut seen = BTreeSet::new();
    for key in keys.iter().copied() {
        if let Some(value) = fields.get(key)
            && !seen.insert(value)
        {
            return Err(fields.error(key, "collides with another configured name"));
        }
    }
    Ok(())
}

/// Parse a URI shared by the endpoint and cursor checks. Userinfo, fragments,
/// controls and relative paths are refused before the URI is used.
pub(super) fn absolute_uri(value: &str) -> Option<Uri> {
    if value.contains('#') || value.chars().any(char::is_control) {
        return None;
    }
    let uri: Uri = value.parse().ok()?;
    let authority = uri.authority()?;
    if authority.as_str().contains('@') || authority.host().is_empty() || uri.scheme().is_none() {
        return None;
    }
    Some(uri)
}

fn endpoint_allowed(value: &str) -> bool {
    let Some(uri) = absolute_uri(value) else {
        return false;
    };
    uri.scheme_str() == Some("https") || test_loopback(&uri)
}

#[cfg(test)]
fn test_loopback(uri: &Uri) -> bool {
    uri.scheme_str() == Some("http") && matches!(uri.host(), Some("127.0.0.1" | "[::1]"))
}

#[cfg(not(test))]
const fn test_loopback(_: &Uri) -> bool {
    false
}

/// A key snapshot has both the descriptor identity and the exact file bytes
/// (including its line ending). Debug never formats its credential.
#[derive(PartialEq, Eq)]
pub(super) struct Key {
    identity: Identity,
    bytes: Vec<u8>,
    pub(super) header: HeaderValue,
}

fn read_key(home: &Path, path: &Path) -> Option<Key> {
    let (bytes, identity) = read_owned_file(home, path, FileMode::Credential, SECRET_CAP).ok()?;
    let raw = std::str::from_utf8(&bytes).ok()?;
    let text = raw
        .strip_suffix("\r\n")
        .or_else(|| raw.strip_suffix('\n'))
        .unwrap_or(raw);
    if text.trim().is_empty() || text.chars().any(char::is_control) || text.trim() != text {
        return None;
    }
    let mut header = HeaderValue::from_str(text).ok()?;
    header.set_sensitive(true);
    Some(Key {
        identity,
        bytes,
        header,
    })
}

/// Parse the two target-file keys exactly once. Values are single path
/// components; no shell expansion or environment syntax is interpreted.
#[doc(hidden)]
#[must_use]
pub fn parse_target(text: &str) -> Option<(String, String)> {
    let (mut team, mut channel) = (None, None);
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=')?;
        let slot = match key {
            "TEAMS_TEAM_ID" => &mut team,
            "TEAMS_CHANNEL_ID" => &mut channel,
            _ => return None,
        };
        if slot.is_some() || !target_component(value) {
            return None;
        }
        *slot = Some(value.to_owned());
    }
    Some((team?, channel?))
}

fn target_component(value: &str) -> bool {
    !value.is_empty()
        && !matches!(value, "." | "..")
        && !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '/' | '\\' | '?' | '#'))
}

fn parse_switch(fields: &Fields<'_>) -> Result<bool, SettingsError> {
    match fields.get("enabled") {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        _ => Err(fields.error("enabled", "must be true or false")),
    }
}

fn poll_interval(fields: &Fields<'_>) -> Result<u64, SettingsError> {
    fields
        .get("poll_secs")
        .unwrap_or("60")
        .parse::<u64>()
        .ok()
        .filter(|secs| (30..=300).contains(secs))
        .ok_or_else(|| fields.error("poll_secs", "must be an integer from 30 through 300"))
}

fn build_settings(fields: &Fields<'_>, home: &Path) -> Result<Settings, SettingsError> {
    let enabled = parse_switch(fields)?;
    let endpoint = fields.required("endpoint")?;
    if !endpoint_allowed(&endpoint) {
        return Err(fields.error(
            "endpoint",
            "must be an absolute HTTPS URL without userinfo or a fragment",
        ));
    }
    distinct(
        fields,
        &["tool_arg", "args_arg", "query_arg", "context_arg"],
    )?;
    distinct(
        fields,
        &["call_tool", "profile_tool", "list_tool", "send_tool"],
    )?;
    let allowed_user_ids = parse_id_list(fields.get("allowed_user_ids").unwrap_or_default());
    let list_tool = fields.optional("list_tool")?;
    let self_marker = fields.optional("self_marker")?;
    if !allowed_user_ids.is_empty() {
        if list_tool.is_none() {
            return Err(fields.error("list_tool", "is required for inbound"));
        }
        if self_marker.is_none() {
            return Err(fields.error("self_marker", "is required for inbound"));
        }
    }
    let poll_secs = poll_interval(fields)?;
    let scope = Mode::parse(fields.get("scope").unwrap_or("orchestrator"))
        .ok_or_else(|| fields.error("scope", "must be orchestrator or all"))?;
    let also = Selector::list(fields.get("also").unwrap_or_default())
        .ok_or_else(|| fields.error("also", "must contain exact session names or full UUIDs"))?;
    let key_file = expand_home(&fields.required("key_file")?, home);
    let target_file = expand_home(&fields.required("target_file")?, home);
    read_key(home, &key_file).ok_or_else(|| {
        fields.error(
            "key_file",
            "requires a regular owner-held 0400 or 0600 file with one opaque key",
        )
    })?;
    let (target, _) = read_owned_file(home, &target_file, FileMode::ReadWrite, SECRET_CAP)
        .map_err(|_| fields.error("target_file", "requires a regular owner-held 0600 file"))?;
    let (team, channel) = std::str::from_utf8(&target)
        .ok()
        .and_then(parse_target)
        .ok_or_else(|| fields.error("target_file", "requires exactly the two target keys"))?;
    Ok(Settings {
        enabled,
        endpoint,
        home: home.to_owned(),
        key_file,
        team,
        channel,
        account_id: fields.required("account_id")?,
        allowed_user_ids,
        call_tool: fields.required("call_tool")?,
        tool_arg: fields.required("tool_arg")?,
        args_arg: fields.required("args_arg")?,
        query_arg: fields.optional("query_arg")?,
        context_arg: fields.optional("context_arg")?,
        profile_tool: fields.required("profile_tool")?,
        send_tool: fields.required("send_tool")?,
        list_tool,
        self_marker,
        poll_secs,
        scope,
        also,
    })
}

/// Load the global `[teams]` section. An absent section is disabled.
///
/// # Errors
/// Invalid configuration or a target or key that fails custody or parsing.
pub fn load_settings(config: &Path, home: &Path) -> Result<Option<Settings>, SettingsError> {
    let text = config::read_selected(config)
        .map_err(|_| SettingsError::new(config, 1, None, "config is unreadable"))?;
    fields(config, &text)?
        .map(|fields| build_settings(&fields, home))
        .transpose()
}

#[cfg(test)]
mod tests;
