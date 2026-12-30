//! Resolve one seat from a single global snapshot. Plans describe child processes only.
//! Commands, stores and environment values deliberately have no seat-level debug rendering.

mod headless;
mod request;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::config::{self, IdentityConfig, ResolvedCommand};
use crate::features::{self, Feature};
use crate::tool::{EffortSpec, ToolKind};
use crate::{catalog, launch_cmd, pairs, profile, words};

pub use headless::{HeadlessPlan, Output};
pub use request::SeatRequest;
pub(crate) use request::distinct_name;
use request::{Composition, Selection};

const EFFORT_ENV: &str = "CLAUDE_CODE_EFFORT_LEVEL";

/// The two invocation forms share the same command and account decision.
pub struct Seat {
    word: String,
    command: ResolvedCommand,
    tool: ToolKind,
    model: Option<String>,
    effort: Option<String>,
    assigns_effort: bool,
    limits: Option<Limits>,
    account: Option<PathBuf>,
    foreign: Vec<PathBuf>,
}

struct Limits {
    mcp_off: bool,
    skill_off: bool,
}

impl Seat {
    /// Canonical word, including the full native id for a composed seat.
    #[must_use]
    pub fn word(&self) -> &str {
        &self.word
    }

    /// The resolved account label, if any.
    #[must_use]
    pub fn client(&self) -> Option<&str> {
        self.command.client_label()
    }

    /// The requested model, when known.
    #[must_use]
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// The explicit effort, if any.
    #[must_use]
    pub fn effort(&self) -> Option<&str> {
        self.effort.as_deref()
    }

    /// Harness selected by the executable.
    #[must_use]
    pub fn tool(&self) -> ToolKind {
        self.tool
    }

    /// Whether this is a direct client and model request.
    #[must_use]
    pub fn is_composed(&self) -> bool {
        self.limits.is_some()
    }

    /// The pane command. Apply the inherited account and effort rules to its child.
    #[must_use]
    pub fn interactive(&self) -> &ResolvedCommand {
        &self.command
    }

    /// # Errors
    /// Refuses any preset whose meaning the unattended adapter cannot preserve.
    pub fn headless(&self) -> Result<HeadlessPlan, String> {
        headless::plan(self)
    }

    /// Remove these inherited variables before applying child assignments.
    #[must_use]
    pub fn unset_env(&self) -> &'static [&'static str] {
        match self.tool.adapter().effort {
            EffortSpec::Flag { env: Some(_), .. }
                if self.effort.is_some() || self.assigns_effort =>
            {
                &[EFFORT_ENV]
            }
            _ => &[],
        }
    }

    /// Remove only a known foreign client store, before applying this seat's environment.
    #[must_use]
    pub fn inherited_account_to_clear(&self, inherited: Option<&Path>) -> Option<&'static str> {
        let path = inherited?;
        if self.account.as_deref() != Some(path) && self.foreign.iter().any(|store| store == path) {
            self.tool.adapter().config_home_env
        } else {
            None
        }
    }
}

/// Read the global file once for the switch, identities and approvals.
///
/// # Errors
/// Refuses malformed requests, missing authority and unsupported combinations.
pub fn resolve(word: &str, global: &Path, home: Option<&Path>) -> Result<Seat, String> {
    let choice = request::read(word)?;
    let text = config::read_selected(global).map_err(|_| "cannot read global configuration")?;
    if matches!(choice, Selection::Composed(_)) && !features::on_in(global, &text, Feature::Compose)
    {
        return Err("compose is off. Run ae features compose on".into());
    }
    let cfg = config::parse_identity_in(global, &text)
        .map_err(|_| "invalid global identity configuration")?;
    let grants = pairs::parse_in(global, &text);
    let home = home.filter(|dir| dir.is_absolute());
    let (canonical, command, limits) = match choice {
        Selection::Preset(name, label) => {
            let command = preset(&cfg, &grants, name, label, home)?;
            (word.to_owned(), command, None)
        }
        Selection::Composed(spec) => compose(&cfg, &grants, &spec, home)?,
    };
    let parsed = launch_cmd::lex_simple_command(command.as_str())
        .map_err(|_| "expected one simple seat command")?;
    if limits.is_some() {
        headless::literal_words(command.as_str())?;
    }
    let tool = parsed.tool();
    let facts = profile::adapter(command.as_str(), tool);
    let override_key = match tool.adapter().effort {
        EffortSpec::Flag { env: Some(key), .. } if launch_cmd::prefix_mentions(&parsed, key) => {
            Some(key)
        }
        _ => None,
    };
    let effort = if let Some(key) = override_key {
        // Only a single literal prefix can prove the level of an override.
        assigned_effort(&parsed, tool, key)
    } else {
        facts.effort.known().cloned()
    };
    let account = command.client_label().and_then(|label| {
        let client = cfg.client(label)?;
        client.config_home.as_ref()?;
        config::client_store(label, client, home)
    });
    if let Some(path) = &account
        && !selects(&command, tool, path)
    {
        return Err("cannot verify seat account".into());
    }
    let foreign = cfg
        .clients
        .iter()
        .filter(|(_, row)| row.tool == tool && row.config_home.is_some())
        .filter_map(|(name, row)| config::client_store(name, row, home))
        .collect();
    Ok(Seat {
        word: canonical,
        command,
        tool,
        model: facts.model.known().cloned(),
        effort,
        assigns_effort: override_key.is_some(),
        limits,
        account,
        foreign,
    })
}

fn assigned_effort(
    parsed: &launch_cmd::SimpleCommand,
    tool: ToolKind,
    variable: &str,
) -> Option<String> {
    if !parsed.runs_first() {
        return None;
    }
    let prefix = headless::literal_words(&parsed.assign_span).ok()?;
    let mut values = prefix.iter().filter_map(|word| {
        let (key, value) = word.value.split_once('=')?;
        (key == variable).then_some(value)
    });
    let value = values.next()?;
    let levels = tool.adapter().effort.vocabulary();
    (values.next().is_none() && levels.iter().any(|level| level.word() == value))
        .then(|| value.to_owned())
}

fn preset(
    cfg: &IdentityConfig,
    grants: &pairs::ApprovedPairs,
    name: &str,
    label: Option<&str>,
    home: Option<&Path>,
) -> Result<ResolvedCommand, String> {
    let Some(label) = label else {
        return cfg
            .command(name, home)
            .map_err(|_| "cannot resolve the profile account")?
            .ok_or_else(|| format!("unknown profile {name}"));
    };
    if grants.judge(name, label) != pairs::Verdict::Approved {
        return Err(format!("{name}@{label} needs approval in [client_pairs]"));
    }
    // The option reader checks the pair for conflicting stores and a shared known tool.
    // Keep the entire original command, including anything after a bare --.
    profile::option_command(cfg, name, Some(label), home)
        .ok_or("invalid account or harness for approved pair")?;
    cfg.command_with_client(name, label, home)
        .map(|resolved| resolved.command)
        .map_err(|_| "cannot resolve approved profile and client".into())
}

// A store grant must reach this exact account in the child. No inherited
// value can complete the proof or rescue a conflicting assignment.
fn selects(command: &ResolvedCommand, tool: ToolKind, path: &Path) -> bool {
    let store = launch_cmd::config_home_resolution(command, tool, &|_| None);
    store.explicit && matches!(store.home, launch_cmd::Resolved::Path(found) if found == path)
}

fn granted(
    cfg: &IdentityConfig,
    grants: &pairs::ApprovedPairs,
    label: &str,
    home: Option<&Path>,
) -> bool {
    let Some(client) = cfg.client(label) else {
        return false;
    };
    let Some(path) = config::client_store(label, client, home) else {
        return false;
    };
    cfg.profiles.iter().any(|(name, _)| {
        cfg.profile_client_label(name).as_deref() == Some(label)
            && cfg
                .command(name, home)
                .ok()
                .flatten()
                .is_some_and(|cmd| selects(&cmd, client.tool, &path))
    }) || grants.approved().any(|(name, clients)| {
        clients.iter().any(|id| id == label)
            && profile::option_command(cfg, name, Some(label), home)
                .is_some_and(|cmd| selects(&cmd, client.tool, &path))
    })
}

fn compose(
    cfg: &IdentityConfig,
    grants: &pairs::ApprovedPairs,
    spec: &Composition<'_>,
    home: Option<&Path>,
) -> Result<(String, ResolvedCommand, Option<Limits>), String> {
    let label = spec.label;
    let client = cfg
        .client(label)
        .ok_or_else(|| format!("unknown client {label} in [clients]"))?;
    let row = client.tool.adapter().seat().ok_or_else(|| {
        format!(
            "unsupported harness for client {label}. Only Claude and Codex support composed seats. \
             Use a configured profile for this client."
        )
    })?;
    let command = cfg
        .client_command(label, home)
        .map_err(|_| "cannot resolve client config_home")?
        .ok_or("missing client")?;
    if client.config_home.is_some() && !granted(cfg, grants, label, home) {
        return Err(format!(
            "grant {label} in [profiles] or [client_pairs] for the same harness"
        ));
    }
    let model = native_model(row.namespace, row.model_prefix, spec.model)?;
    let mut word = format!("{label}:{}", model.id);
    let mut text = command.as_str().to_owned();
    for (key, values) in [("mcp", &spec.mcp), ("skill", &spec.skill)] {
        if values.is_empty() {
            continue;
        }
        if !row.supports_limits || values.as_slice() != ["none"] {
            return Err(format!("client {label} cannot limit {key} as requested"));
        }
    }
    let limits = Limits {
        mcp_off: !spec.mcp.is_empty(),
        skill_off: !spec.skill.is_empty(),
    };
    if let Some(level) = spec.effort {
        if !model.efforts.contains(&level) {
            return Err(format!("effort {level} unavailable for {}", model.id));
        }
        word.push(':');
        word.push_str(level);
        let _ = match client.tool.adapter().effort {
            EffortSpec::Flag { .. } => write!(text, " --effort {level}"),
            EffortSpec::ConfigPair { key, .. } => write!(text, " -c {key}={level}"),
            EffortSpec::Unsupported => return Err("unsupported effort".into()),
        };
        if !launch_cmd::effort_flag(&text, client.tool).is_ok_and(|found| found.word() == level) {
            return Err(format!("unsupported effort {level} for client {label}"));
        }
    }
    if limits.mcp_off {
        word.push_str("+mcp=none");
        text = format!(
            "ENABLE_CLAUDEAI_MCP_SERVERS=false CLAUDE_CODE_DISABLE_ARTIFACT=1 {text} --strict-mcp-config --mcp-config '{{\"mcpServers\":{{}}}}' --no-chrome"
        );
    }
    if limits.skill_off {
        word.push_str("+skill=none");
    }
    if limits.skill_off || limits.mcp_off {
        let denied = match (limits.skill_off, limits.mcp_off) {
            (true, true) => "Skill,Workflow,mcp__*",
            (true, false) => "Skill,Workflow",
            _ => "mcp__*",
        };
        let _ = write!(text, " --disallowedTools {}", words::shell_quote(denied));
    }
    // A scalar option terminates Claude's variadic lists before any prompt.
    let _ = write!(text, " --model {}", model.id);
    if word.len() > 256 {
        return Err("canonical seat exceeds 256 bytes".into());
    }
    Ok((word, command.with_text(text), Some(limits)))
}

fn native_model(
    namespace: &str,
    prefix: &str,
    name: &str,
) -> Result<&'static catalog::Model, String> {
    // Exact spellings win over any longer hyphen-delimited candidates.
    let mut candidates = Vec::new();
    let mut known = Vec::new();
    for row in catalog::native(namespace) {
        let Some(short) = row.id.strip_prefix(prefix) else {
            continue;
        };
        if row.id == name || short == name {
            return Ok(row);
        }
        known.push(row.id);
        if short
            .strip_prefix(name)
            .is_some_and(|suffix| suffix.starts_with('-'))
        {
            candidates.push(row);
        }
    }
    match candidates.as_slice() {
        [one] => Ok(one),
        [] => {
            let near: Vec<_> = known
                .iter()
                .copied()
                .filter(|id| id.contains(name))
                .collect();
            let ids = if near.is_empty() { known } else { near }.join(", ");
            Err(format!(
                "unknown model {name} for {namespace}, choose one of {ids}"
            ))
        }
        _ => {
            let ids = candidates
                .iter()
                .map(|row| row.id)
                .collect::<Vec<_>>()
                .join(", ");
            Err(format!("ambiguous model, choose one of {ids}"))
        }
    }
}
