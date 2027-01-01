//! Global switches. Each command reads the file again, without a project overlay.

use crate::config::{self, ConfigLine, ConfigSeen};
use std::collections::BTreeMap;
use std::path::Path;

/// A switch known to this release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Feature {
    /// Compose a seat at spawn.
    Compose,
    /// Start a Claude worker with a reduced context.
    Slim,
    /// Run a pool of workers.
    Fleet,
    /// Let seats choose how to divide the work.
    Lean,
    /// Create a branch and linked worktree at spawn.
    Worktree,
    /// Deliver agent messages directly to Codex or Claude Code.
    Direct,
    /// Compare transcript and pane verdicts for diagnostics.
    Filestate,
    /// Record the state of a Claude seat from the hooks of its client.
    Hookstate,
    /// Share a status card with other enrolled instances.
    Cards,
}

impl Feature {
    /// Display order.
    pub const ALL: [Self; 9] = [
        Self::Compose,
        Self::Fleet,
        Self::Lean,
        Self::Worktree,
        Self::Slim,
        Self::Direct,
        Self::Filestate,
        Self::Hookstate,
        Self::Cards,
    ];

    /// Global config key and command argument.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Compose => "compose",
            Self::Slim => "slim",
            Self::Direct => "direct",
            Self::Filestate => "filestate",
            Self::Hookstate => "hookstate",
            Self::Cards => "cards",
            Self::Fleet => "fleet",
            Self::Lean => "lean",
            Self::Worktree => "worktree",
        }
    }

    /// The behaviour of an installation without a setting.
    #[must_use]
    pub const fn default_on(self) -> bool {
        matches!(self, Self::Lean)
    }

    /// First release carrying the switch.
    #[must_use]
    pub const fn since(self) -> &'static str {
        match self {
            Self::Compose | Self::Fleet | Self::Lean => "2026.12.123",
            Self::Worktree => "2026.12.131",
            Self::Slim => "2026.12.137",
            Self::Direct => "2026.12.150",
            Self::Filestate => "2026.12.151",
            Self::Hookstate => "2027.1.1",
            Self::Cards => "2027.1.8",
        }
    }

    /// One line for the listing.
    #[must_use]
    pub const fn summary(self) -> &'static str {
        match self {
            Self::Compose => {
                "Choose a client, model, effort, MCP servers and skills for ae fleet run --using, spawn or manual reseat"
            }
            Self::Slim => "Start a Claude or Codex worker with spawn --slim or --slim=bare",
            Self::Fleet => "Run headless workers for a list of work items",
            Self::Worktree => "Create a branch and linked git worktree with spawn --worktree",
            Self::Lean => "Let seats choose when to delegate and when to work alone",
            Self::Cards => "Share instance cards on a private GitHub issue",
            Self::Direct => {
                "Deliver agent messages directly to Codex or Claude Code; a Codex seat started before the title pin is typed to"
            }
            Self::Filestate => {
                "Compare Claude and Codex session files with the screen in ae doctor"
            }
            Self::Hookstate => {
                "Record the state of each Claude seat through a mod, for ae list --json and ae doctor"
            }
        }
    }
}

pub(crate) fn find(name: &str) -> Option<Feature> {
    Feature::ALL.into_iter().find(|item| item.name() == name)
}

#[derive(Default)]
pub(crate) struct Switches {
    header: Option<usize>,
    rows: BTreeMap<String, (String, std::ops::Range<usize>)>,
    warnings: Vec<String>,
}

impl Switches {
    pub(crate) fn value(&self, feature: Feature) -> (bool, &'static str) {
        match self
            .rows
            .get(feature.name())
            .map(|(value, _)| value.as_str())
        {
            Some("on") => (true, "config"),
            Some("off") => (false, "config"),
            _ => (feature.default_on(), "default"),
        }
    }

    pub(crate) fn warnings(mut self, local: Option<&Path>) -> Vec<String> {
        if let Some(path) = local
            && load(path).is_ok_and(|settings| settings.header.is_some())
        {
            self.warnings.push(format!(
                "[features] in {} is ignored: only the global config declares switches",
                path.display()
            ));
        }
        self.warnings
    }
}

pub(crate) fn load(path: &Path) -> Result<Switches, String> {
    let text = config::read_present(path).map_err(|why| why.to_string())?;
    scan(path, text.as_deref().unwrap_or_default())
}

fn scan(path: &Path, text: &str) -> Result<Switches, String> {
    let mut switches = Switches::default();
    let mut active = false;
    for item in config::config_spans(path, text) {
        let (ConfigLine::Plain(_, raw), span) = item.map_err(|why| why.to_string())? else {
            continue;
        };
        let row = raw.trim();
        if let Some(section) = config::section_header(row) {
            active = section == "features";
            if active {
                switches.header = Some(span.end);
            }
        } else if active && let Some(key) = config::key_claim(row) {
            let Some((token, at)) = config::entry_token(row) else {
                continue;
            };
            let offset = span.start + (raw.len() - raw.trim_start().len()) + at;
            switches.rows.insert(
                key.to_owned(),
                (token.to_owned(), offset..offset + token.len()),
            );
        }
    }
    for (key, (value, _)) in &switches.rows {
        if key == "store" {
            switches
                .warnings
                .push("[features] store is retired".to_owned());
        } else if find(key).is_none() {
            switches
                .warnings
                .push(format!("unknown [features] key {key:?}"));
        } else if !matches!(value.as_str(), "on" | "off") {
            switches
                .warnings
                .push(format!("[features] {key} = {value:?} needs on or off"));
        }
    }
    Ok(switches)
}

/// Read the selected global file for this command.
#[must_use]
pub fn on(global: &Path, feature: Feature) -> bool {
    config::read_selected(global).is_ok_and(|text| on_in(global, &text, feature))
}

/// Read the global snapshot the command already holds.
#[must_use]
pub fn on_in(global: &Path, text: &str, feature: Feature) -> bool {
    scan(global, text).is_ok_and(|flags| flags.value(feature).0)
}

/// Gate a command at entry.
///
/// # Errors
/// Returns the exact enabling command when the feature is off.
pub fn require(global: &Path, feature: Feature) -> Result<(), String> {
    if on(global, feature) {
        return Ok(());
    }
    let name = feature.name();
    Err(format!("{name} is off. Run ae features {name} on"))
}

pub(crate) fn switch(path: &Path, feature: Feature, enable: bool) -> Result<Switches, String> {
    if matches!(
        crate::store::source_presence(path),
        crate::store::SourcePresence::Absent
    ) {
        return Err("run ae init to create the global config".to_owned());
    }
    let _held = config::config_write_lock(path, config::CONFIG_WRITE_WAIT)
        .map_err(|why| why.to_string())?;
    let seen = config::read_config_seen(path).map_err(|why| why.to_string())?;
    edit(path, &seen, feature, enable)
}

/// Change only this global setting. The caller must hold the config writer lock
/// from the snapshot read through this call.
///
/// # Errors
/// Refuses a stale snapshot, an unplaceable edit or an unsuccessful publication.
pub fn set(path: &Path, seen: &ConfigSeen, feature: Feature, enable: bool) -> Result<(), String> {
    edit(path, seen, feature, enable).map(|_| ())
}

fn edit(
    path: &Path,
    seen: &ConfigSeen,
    feature: Feature,
    enable: bool,
) -> Result<Switches, String> {
    let mut text = seen.text().to_owned();
    let flags = scan(path, seen.text())?;
    let name = feature.name();
    let word = if enable { "on" } else { "off" };
    if let Some((_, span)) = flags.rows.get(name) {
        text.replace_range(span.clone(), word);
    } else {
        let at = flags.header.unwrap_or(text.len());
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let gap = if at > 0 && !text[..at].ends_with('\n') {
            newline
        } else {
            ""
        };
        let section = if flags.header.is_none() {
            format!("[features]{newline}")
        } else {
            String::new()
        };
        text.insert_str(at, &format!("{gap}{section}{name} = {word}{newline}"));
    }
    if text.len() as u64 > config::CONFIG_MAX_BYTES {
        return Err("the updated config exceeds the size limit".to_owned());
    }
    let after = scan(path, &text)?;
    if after.value(feature) != (enable, "config") {
        return Err(format!("cannot place {name} in the global config"));
    }
    config::publish_switch(path, seen, &text).map_err(|why| why.to_string())?;
    Ok(Switches {
        warnings: after.warnings,
        ..flags
    })
}
