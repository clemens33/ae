//! The ONE judge of a seat's recorded `profile@client` pair: the adapter gate,
//! the recorded selection, the recorded-store re-take and the refusals they
//! speak. It sits in the services layer, so the seat runner (a snapshot-less
//! `_run`) and the orchestration callers (a resume, a relaunch, `--seat`, a
//! spawn and a reseat's admission) judge a pair by the same code without the
//! runner naming a higher layer (docs/reference/contract.md#layer-map).

use std::path::Path;

use crate::config::{self, IdentityConfig};
use crate::meta;
use crate::tool::ToolKind;

const CLAUDE_DIR: &str = "CLAUDE_CONFIG_DIR";

/// Follow only the environment prefix, in execution order. An unknown unset
/// can kill a previous writer. A later assignment starts a new proof.
fn pinned_folder(cmd: &crate::launch_cmd::SimpleCommand, home: Option<&Path>) -> Option<String> {
    use crate::launch_cmd::launch_binary;
    use crate::words::{is_assignment, split};
    let home = home.and_then(Path::to_str).filter(|p| p.starts_with('/'));
    let mut winner = None;
    let mut unset = false;
    let end = launch_binary(cmd).index;
    let prefix = cmd.words.get(1..end).unwrap_or_default();
    for raw in cmd.assignments.iter().chain(prefix) {
        let uncertain = std::cell::Cell::new(false);
        let expand = |key: &str| {
            if key == "HOME"
                && let Some(path) = home
            {
                return Some(path.to_owned());
            }
            uncertain.set(true);
            None
        };
        let word = split(raw, &expand).ok()?.pop()?;
        if unset {
            if uncertain.get() || word == CLAUDE_DIR {
                winner = None;
            }
            unset = false;
        } else if word == "-i" {
            winner = None;
        } else if word == "-u" {
            unset = true;
        } else if !is_assignment(&word)
            || raw.split_once('=').is_none_or(|(key, _)| key.contains('$'))
        {
            // env sees decoded keys, including "OTHER=$X". A lookup before
            // the separator could change the key itself, unlike a sibling RHS.
            winner = None;
        } else if let Some((CLAUDE_DIR, value)) = word.split_once('=') {
            winner = Some((raw, value.to_owned(), uncertain.get()));
        }
    }
    let (raw, value, uncertain) = winner?;
    // The decoded value must agree with the source. Inside double quotes
    // a leading single quote belongs to the folder, even on a quoted env word.
    if !value.starts_with('/') {
        return None;
    }
    if uncertain {
        let rhs = raw.split_once('=')?.1.trim_start_matches('"');
        let absolute = rhs.starts_with('/')
            || rhs.starts_with("'/")
            || (home.is_some()
                && (rhs.starts_with("${HOME}")
                    || rhs
                        .strip_prefix("$HOME")
                        .is_some_and(|tail| tail.starts_with(['/', '"', '$', '\'']))));
        return absolute.then(String::new);
    }
    if !crate::redact::redact_text(&value).1.is_empty() {
        return Some(String::new());
    }
    Some(format!(" (\"{}\")", value.escape_debug()))
}

#[derive(Debug)]
pub(crate) struct AccountConflict {
    pub(crate) reason: String,
    choices: [(String, Option<String>); 2],
}

impl AccountConflict {
    pub(crate) fn refusal(&self, prefix: &str, current: &str) -> String {
        use crate::words::shell_word;
        use std::fmt::Write as _;
        let mut line = self.reason.clone();
        let space = if prefix.ends_with('=') { "" } else { " " };
        for (wish, choice) in &self.choices {
            let _ = write!(line, "\n{wish}");
            let Some(choice) = choice else { continue };
            if choice.as_str() == current {
                let _ = write!(line, "\nThe seat already runs {choice}.");
            } else {
                let _ = write!(line, "\n{prefix}{space}{}", shell_word(choice));
            }
        }
        line
    }
}

/// A client requests the default account but the profile pins a folder.
/// An empty string proves the conflict while withholding the folder.
fn conflicting_folder(
    cfg: &IdentityConfig,
    label: &str,
    parsed: &crate::launch_cmd::SimpleCommand,
    home: Option<&Path>,
) -> Option<String> {
    if parsed.tool().adapter().config_home_env != Some(CLAUDE_DIR)
        || cfg.client(label)?.config_home.is_some()
    {
        return None;
    }
    pinned_folder(parsed, home)
}

/// Judge an approved pair on the picker's own resolution, before aliases fold.
pub(crate) fn automatic_account_refusal(
    cfg: &IdentityConfig,
    label: &str,
    command: &config::ResolvedCommand,
    home: Option<&Path>,
) -> Option<&'static str> {
    let Ok(parsed) = crate::launch_cmd::lex_simple_command(command.as_str()) else {
        return Some("pair command is not simple");
    };
    conflicting_folder(cfg, label, &parsed, home)?;
    Some("client requests the default Claude account but the profile sets CLAUDE_CONFIG_DIR")
}

/// Callers establish freshness, replay and write-once labels before admission.
pub(crate) fn account_conflict(
    cfg: &IdentityConfig,
    (profile, label): (&str, &str),
    command: &config::ResolvedCommand,
    parsed: &crate::launch_cmd::SimpleCommand,
    bare: Option<&str>,
    approvals: Option<&crate::pairs::ApprovedPairs>,
    (retained, home): (bool, Option<&Path>),
) -> Option<Box<AccountConflict>> {
    use std::fmt::Write as _;
    let folder = conflicting_folder(cfg, label, parsed, home)?;
    let reason = format!(
        "Error: client '{label}' requests the default Claude account, but profile '{profile}' sets {CLAUDE_DIR}{folder}."
    );
    let mut pinned_wish = String::from("For the profile account:");
    let mut default_wish = String::from("For the default account:");
    let pinned = (bare == Some(command.as_str())).then(|| profile.to_owned());
    if pinned.is_none() {
        pinned_wish.push_str(" First define an authorized [profiles] choice with the same executable, options and account.");
    }
    let default = if retained {
        default_wish.push_str(" Use a new session. A start cannot switch the recorded store.");
        None
    } else if let Some((name, _)) = cfg.profiles.iter().find(|(name, _)| {
        crate::launch_cmd::launch_binary(parsed).index == 0
            && resolve_client_override(cfg, "", name, label, home, "", "")
                .is_ok_and(|(clean, _)| clean.as_str().trim() == parsed.argv_span)
    }) {
        if let Some(list) = approvals {
            use crate::pairs::Verdict;
            match list.judge(name, label) {
                Verdict::Approved => {}
                Verdict::Unlisted { mut approved } => {
                    let action = if approved.is_empty() {
                        "define a row"
                    } else {
                        "replace the existing row"
                    };
                    approved.push(label.to_owned());
                    let _ = write!(
                        default_wish,
                        " First {action} in global [client_pairs]:\n{name} = {}",
                        approved.join(", ")
                    );
                }
                _ => default_wish
                    .push_str(" First repair global [client_pairs] and approve this pair."),
            }
        }
        Some(format!("{name}@{label}"))
    } else {
        let _ = write!(
            default_wish,
            " First define an equivalent profile without {CLAUDE_DIR} in [profiles] and select it with @{label}."
        );
        if approvals.is_some() {
            default_wish.push_str(" First define the pair in global [client_pairs].");
        }
        None
    };
    let choices = [(pinned_wish, pinned), (default_wish, default)];
    Some(Box::new(AccountConflict { reason, choices }))
}

/// One command-line seat override that could not be honored.
#[derive(Debug)]
pub(crate) enum SeatOverrideRefusal {
    /// The user named a profile or launch seat that does not exist, or asked a
    /// stopped conversation to cross harnesses.
    Usage(String),
    /// The selected config or profile command itself is not launchable.
    Failed(String),
}

/// Resolve one `profile@client` selection: both sides must exist, the pair
/// must substitute — and then the R1 gate: BOTH binaries must be the SAME
/// KNOWN harness. `Unknown` on either side refuses, because
/// `ToolKind::from_binary_name` is `from_known_binary_name(...).unwrap_or(Unknown)`
/// and any two unknowns would compare equal through it.
pub(crate) fn resolve_client_override(
    cfg: &IdentityConfig,
    agent: &str,
    profile: &str,
    label: &str,
    home: Option<&Path>,
    known_profiles: &str,
    known_clients: &str,
) -> Result<(config::ResolvedCommand, crate::launch_cmd::SimpleCommand), SeatOverrideRefusal> {
    let resolved = cfg
        .command_with_client(profile, label, home)
        .map_err(|why| match why {
            config::OverrideError::UnknownProfile => SeatOverrideRefusal::Usage(format!(
                "Error: unknown profile '{profile}' in --seat. Known profiles: {known_profiles}."
            )),
            config::OverrideError::UnknownClient => SeatOverrideRefusal::Usage(format!(
                "Error: unknown client '{label}' in --seat. Known clients: {known_clients}."
            )),
            config::OverrideError::ProfileNotSimple(why) => SeatOverrideRefusal::Failed(format!(
                "Error: [profiles] {profile} (seat '{agent}'): the launch command must be one simple command — it has {why}."
            )),
            config::OverrideError::Refused(why) => SeatOverrideRefusal::Failed(why.to_string()),
        })?;
    let parsed = crate::launch_cmd::lex_simple_command(resolved.command.as_str()).map_err(|why| {
        SeatOverrideRefusal::Failed(format!(
            "Error: [profiles] {profile} (seat '{agent}'): the launch command must be one simple command — it has {why}."
        ))
    })?;
    let original = ToolKind::from_known_binary_name(&resolved.original_binary);
    let switched = ToolKind::from_known_binary_name(&parsed.binary);
    if original.is_none() || switched.is_none() || original != switched {
        let from = match resolved.original_client.as_deref() {
            Some(client) => format!("profile '{profile}' (client '{client}')"),
            None => format!("profile '{profile}'"),
        };
        return Err(SeatOverrideRefusal::Usage(client_adapter_refusal(
            agent,
            profile,
            label,
            &from,
            (&resolved.original_binary, original),
            (&parsed.binary, switched),
        )));
    }
    Ok((resolved.command, parsed))
}

/// What one side of an `@` pair runs, for the refusal's two values.
fn adapter_word(binary: &str, known: Option<ToolKind>) -> String {
    match known {
        Some(kind) => kind.as_str().to_owned(),
        None => format!("an unrecognized binary '{binary}'"),
    }
}

fn client_adapter_refusal(
    agent: &str,
    profile: &str,
    label: &str,
    from: &str,
    original: (&str, Option<ToolKind>),
    switched: (&str, Option<ToolKind>),
) -> String {
    format!(
        "Error: cannot launch seat '{agent}' as '{profile}@{label}': {from} runs {} but client '{label}' runs {} — \
         a client override may change the account, never the harness adapter ('@' needs the same known harness on both sides). \
         Use a duplicate profile to cross harnesses.",
        adapter_word(original.0, original.1),
        adapter_word(switched.0, switched.1)
    )
}

/// A recorded `client.<slot>` row resolved against the CURRENT config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordedSelection {
    /// No row: no override was recorded for this seat.
    Missing,
    /// Exactly this label was recorded, and it still names a client.
    Label(String),
}

/// A recorded row no launch may interpret: empty, duplicated or malformed.
pub(crate) fn invalid_client_refusal(session: &str, agent: &str, slot: &str) -> String {
    format!(
        "Error: session '{session}' seat '{agent}' records an unusable client (client.{slot} is empty, duplicated or malformed) — \
         fix the meta row, or end the session (ae end {session} --keep-history)."
    )
}

/// A recorded label that selects a different client than this launch.
pub(crate) fn different_label_refusal(
    session: &str,
    agent: &str,
    profile: &str,
    known: &str,
    label: &str,
) -> String {
    format!(
        "Error: session '{session}' seat '{agent}' recorded client override '{known}' but this launch selects '{label}' — \
         a recorded client is write-once. Resume with '{profile}@{known}', restore the '{known}' client, or end the session (ae end {session} --keep-history)."
    )
}

/// Resolve one recorded seat's client row, or refuse with its remedy.
///
/// Shape-Invalid and config-absent are BOTH unusable, but only the absent
/// label has a cheap remedy: restoring the removed or renamed `[clients]` row
/// is safe, because the row then reads `Label` again with its identity
/// unchanged. A malformed row must be fixed by hand. Either way `ae end` is
/// the last resort, never a silent fallback.
pub(crate) fn recorded_selection(
    session: &str,
    cfg: &IdentityConfig,
    entry: &meta::RosterEntry,
) -> Result<RecordedSelection, String> {
    match &entry.client {
        crate::meta::RecordedClient::Missing => Ok(RecordedSelection::Missing),
        // A direct worker records a label for identity. Its global grant and
        // account are checked per worker so missing authority can hold that seat.
        crate::meta::RecordedClient::Label(label)
            if cfg.client(label).is_some()
                || entry.slot.starts_with("spawned.")
                    && entry
                        .profile
                        .as_deref()
                        .is_some_and(|word| word.contains(':')) =>
        {
            Ok(RecordedSelection::Label(label.clone()))
        }
        crate::meta::RecordedClient::Label(label) => Err(format!(
            "Error: session '{session}' seat '{}' recorded client override '{label}' but no [clients] row names it now — \
             restore the '{label}' client, or end the session (ae end {session} --keep-history).",
            entry.name
        )),
        crate::meta::RecordedClient::Invalid => {
            Err(invalid_client_refusal(session, &entry.name, &entry.slot))
        }
    }
}

/// Refuse an override the recorded seat cannot honor.
///
/// A recorded client is write-once: only its exact label is accepted, any
/// different label refuses whatever its facts (config is mutable, so an
/// equality proof cannot cross a config edit), and a bare profile cannot drop
/// it. Whatever the labels say, the recorded STORE triple is re-taken against
/// the current resolution, which catches a label whose definition moved. The
/// `bool` answers whether that re-take PROVED the pairing — `false` under an
/// `Unknown` current resolution, which honors the seat but records nothing.
#[allow(
    clippy::too_many_arguments,
    reason = "one refusal site for one override against one recorded seat"
)]
pub(crate) fn refuse_recorded_client_conflict(
    session: &str,
    agent: &str,
    profile: &str,
    client: Option<&str>,
    entry: &meta::RosterEntry,
    cfg: &IdentityConfig,
    command: &config::ResolvedCommand,
    tool: ToolKind,
    home: Option<&Path>,
) -> Result<bool, SeatOverrideRefusal> {
    let recorded = recorded_selection(session, cfg, entry).map_err(SeatOverrideRefusal::Failed)?;
    match (recorded, client) {
        // No recorded override and none selected: the legacy path, untouched.
        (RecordedSelection::Missing, None) => Ok(true),
        // First override for this seat: the recorded store still rules.
        (RecordedSelection::Missing, Some(label)) => refuse_store_conflict(
            session,
            agent,
            &format!("{profile}@{label}"),
            entry,
            command,
            tool,
            home,
        ),
        // A bare profile names no label, so it cannot satisfy write-once.
        (RecordedSelection::Label(known), None) => Err(SeatOverrideRefusal::Usage(format!(
            "Error: session '{session}' seat '{agent}' recorded client override '{known}' — \
             re-pair with '{profile}@{known}' to keep it, or end the session (ae end {session} --keep-history). \
             A bare profile cannot drop a recorded client."
        ))),
        // The exact label, re-proved against the current store below.
        (RecordedSelection::Label(known), Some(label)) if known == label => refuse_store_conflict(
            session,
            agent,
            &format!("{profile}@{label}"),
            entry,
            command,
            tool,
            home,
        ),
        // Any different label refuses, whatever its facts today.
        (RecordedSelection::Label(known), Some(label)) => Err(SeatOverrideRefusal::Usage(
            different_label_refusal(session, agent, profile, &known, label),
        )),
    }
}

/// One side of the R4 identity comparison, as the refusal names it.
fn recorded_store_shown(
    home: &crate::meta::RecordedConfigHome,
    base: &crate::meta::RecordedConfigHomeBase,
) -> String {
    match home {
        crate::meta::RecordedConfigHome::Path(path) => {
            format!("{} (explicit)", path.display())
        }
        crate::meta::RecordedConfigHome::Implicit(path) => match base {
            crate::meta::RecordedConfigHomeBase::Path(home) => {
                format!("{} (implicit, base {})", path.display(), home.display())
            }
            _ => format!("{} (implicit)", path.display()),
        },
        crate::meta::RecordedConfigHome::Absent => "absent".to_owned(),
        crate::meta::RecordedConfigHome::Unknown
        | crate::meta::RecordedConfigHome::Invalid
        | crate::meta::RecordedConfigHome::Missing => "unusable".to_owned(),
    }
}

/// F6: an override whose current resolution is `Unknown` on a seat with no
/// retained store refuses — proceeding would ignore an explicit flag while
/// recording nothing recoverable, and a first start strands nothing.
pub(crate) fn unknown_store_refusal(
    agent: &str,
    spelling: &str,
    reason: &str,
) -> SeatOverrideRefusal {
    SeatOverrideRefusal::Usage(format!(
        "Error: cannot launch seat '{agent}' as '{spelling}': the override resolves to an unknown conversation store ({reason}) — \
         the launcher cannot verify where this conversation would live. Make the account path absolute, then retry."
    ))
}

/// Re-take the R4 identity check for one override: the recorded store triple
/// (MODE + PATH + BASE — never path alone, an implicit and an explicit row
/// over one path are different accounts) against the CURRENT resolution of
/// the command this launch would exec.
///
/// The lookup is controlled, not ambient: `HOME` is the launch home, every
/// other variable unset. An explicit client assigns its own variable, so its
/// resolution never consults the environment at all; an implicit one needs
/// exactly `HOME`. A CURRENT resolution of `Unknown` (a pane-only `$VAR` the
/// launcher cannot see) proves no conflict — `_run` retains the recorded
/// store with a notice, so the seat stays safe without this gate refusing —
/// but it proves no pairing either, and the `false` carries exactly that: the
/// caller honors the seat and records no new label fact. That mercy belongs
/// to a RESUME — a seat with a retained store to proceed on. A first start
/// (no recorded store) that resolves `Unknown` refuses outright instead: F6,
/// because proceeding would ignore an explicit flag and strand nothing.
pub(crate) fn refuse_store_conflict(
    session: &str,
    agent: &str,
    spelling: &str,
    entry: &meta::RosterEntry,
    command: &config::ResolvedCommand,
    tool: ToolKind,
    home: Option<&Path>,
) -> Result<bool, SeatOverrideRefusal> {
    if entry.config_home == crate::meta::RecordedConfigHome::Invalid {
        return Err(SeatOverrideRefusal::Failed(format!(
            "Error: cannot resume seat '{agent}' as '{spelling}': seat '{}' has malformed or duplicate config_home metadata — \
             fix the meta row, or end the session (ae end {session} --keep-history).",
            entry.slot
        )));
    }
    if entry.config_home == crate::meta::RecordedConfigHome::Unknown {
        return Err(SeatOverrideRefusal::Failed(format!(
            "Error: cannot resume seat '{agent}' as '{spelling}': the recorded conversation store (config_home.{}) is unknown — \
             end the session and start over (ae end {session} --keep-history).",
            entry.slot
        )));
    }
    let home_value = home.map(|path| path.display().to_string());
    let resolution = crate::launch_cmd::config_home_resolution(command, tool, &|name| {
        if name == "HOME" {
            home_value.clone()
        } else {
            None
        }
    });
    if entry.config_home == crate::meta::RecordedConfigHome::Missing {
        // First start for this seat: the override participates in the one
        // resolution and is recorded normally. But an `Unknown` resolution
        // refuses — F6: nothing retained means nothing stranded, and
        // proceeding would silently ignore the explicit flag.
        if let crate::launch_cmd::Resolved::Unknown(reason) = &resolution.home {
            return Err(unknown_store_refusal(agent, spelling, reason));
        }
        return Ok(true);
    }
    let current =
        crate::run::canonical_config_home(&resolution.home).map_err(SeatOverrideRefusal::Failed)?;
    let current_base =
        crate::run::canonical_config_home(&resolution.base).map_err(SeatOverrideRefusal::Failed)?;
    if matches!(current, crate::launch_cmd::Resolved::Unknown(_)) {
        return Ok(false);
    }
    let matches = match (&entry.config_home, &current) {
        (crate::meta::RecordedConfigHome::Absent, crate::launch_cmd::Resolved::Absent) => true,
        (
            crate::meta::RecordedConfigHome::Path(recorded),
            crate::launch_cmd::Resolved::Path(now),
        ) => resolution.explicit && recorded == now,
        (
            crate::meta::RecordedConfigHome::Implicit(recorded),
            crate::launch_cmd::Resolved::Path(now),
        ) => {
            !resolution.explicit
                && recorded == now
                && matches!(
                    (&entry.config_home_base, &current_base),
                    (
                        crate::meta::RecordedConfigHomeBase::Path(recorded),
                        crate::launch_cmd::Resolved::Path(now)
                    ) if recorded == now
                )
        }
        _ => false,
    };
    if matches {
        return Ok(true);
    }
    let now = match (&current, resolution.explicit) {
        (crate::launch_cmd::Resolved::Path(path), true) => {
            format!("{} (explicit)", path.display())
        }
        (crate::launch_cmd::Resolved::Path(path), false) => match &current_base {
            crate::launch_cmd::Resolved::Path(base) => {
                format!("{} (implicit, base {})", path.display(), base.display())
            }
            _ => format!("{} (implicit)", path.display()),
        },
        (crate::launch_cmd::Resolved::Absent, _) => "absent".to_owned(),
        (crate::launch_cmd::Resolved::Unknown(_), _) => "unresolvable".to_owned(),
    };
    // A store the pane selects through an exported account variable reads
    // exactly like a mode flip here: the launcher cannot see pane-only
    // environment, so the refusal names the escape — pinning the store in the
    // row makes the resolution observable and the refusal exact again.
    let exported_hint = if !resolution.explicit
        && matches!(entry.config_home, crate::meta::RecordedConfigHome::Path(_))
    {
        " If this seat's store is selected by an exported account variable the launcher cannot see, \
         pin it in the [clients] row as config_home=<path> instead."
    } else {
        ""
    };
    Err(SeatOverrideRefusal::Usage(format!(
        "Error: cannot resume seat '{agent}' as '{spelling}': the recorded conversation lives in {}, \
         but this launch resolves to {now} — a client override cannot move a retained conversation. \
         End the session to adopt the new account (ae end {session} --keep-history).{exported_hint}",
        recorded_store_shown(&entry.config_home, &entry.config_home_base)
    )))
}

/// A resumed seat whose command now launches another tool than it recorded.
pub(crate) fn cross_tool_refusal(agent: &str, old: ToolKind, new: ToolKind) -> String {
    format!(
        "Error: cannot change agent '{agent}' from {} to {} on resume — its recorded conversation cannot cross tool kinds.",
        old.as_str(),
        new.as_str()
    )
}

/// Validate every explicit seat profile before the launch's first write.
/// Comma list of known names for a refusal, or `<none>` when empty.
pub(crate) fn known_list(names: &[&str]) -> String {
    if names.is_empty() {
        "<none>".to_owned()
    } else {
        names.join(", ")
    }
}

/// Whether `entry` is a LABELED spawned seat: a `spawned.<n>` row that records
/// a well-formed `client.<slot>` label. The one predicate every start of such
/// a seat asks — the resume, a relaunch, a snapshot-less `_run` and a reseat's
/// admission of it — before it judges the pair on the global config alone.
pub(crate) fn is_labeled_spawned(entry: &meta::RosterEntry) -> bool {
    entry.slot.starts_with("spawned.")
        && matches!(entry.client, crate::meta::RecordedClient::Label(_))
}

/// A meta value as an owned lossy string, empty when the key is absent: the
/// reading `lifecycle::meta_value` gives, kept here because the services layer
/// may not name `lifecycle`.
fn meta_text(bytes: &[u8], key: &str) -> String {
    meta::first_value(bytes, key).map_or_else(String::new, |value| {
        String::from_utf8_lossy(value).into_owned()
    })
}

/// The session's recorded GLOBAL identity, read from the meta `bytes` alone: the
/// only config a labeled spawned seat's pair was approved by, never an overlay.
///
/// # Errors
///
/// Why there is none to judge in: no `config` row, or a file that cannot be used.
pub(crate) fn global_authority(bytes: &[u8]) -> Result<IdentityConfig, String> {
    let global = meta_text(bytes, "config");
    if global.is_empty() {
        return Err("the session records no global config".to_owned());
    }
    config::read_identity(Some(Path::new(&global)), None)
        .map_err(|why| format!("its global config {global} cannot be used ({why})"))
}

/// The known profile and client names of `cfg`, as the adapter gate words them.
pub(crate) fn known_names(cfg: &IdentityConfig) -> (String, String) {
    let profiles: Vec<&str> = cfg.profiles.iter().map(|(name, _)| name.as_str()).collect();
    let clients: Vec<&str> = cfg.clients.iter().map(|(name, _)| name.as_str()).collect();
    (known_list(&profiles), known_list(&clients))
}

/// One labeled seat's judgement: the label it records and the command its pair
/// runs, `None` when the judging config defines no such profile.
#[derive(Debug, Clone)]
pub(crate) struct JudgedLabel {
    pub(crate) label: String,
    pub(crate) command: Option<config::ResolvedCommand>,
}

/// Judge ONE labeled spawned seat against `cfg`, the session's recorded GLOBAL
/// identity: the recorded client must still be a global `[clients]` row (else
/// the removed-client refusal, ahead of any missing profile); a profile the
/// global config lacks judges `command: None`; any other pair passes the
/// launch's adapter gate, the recorded store re-take and the recorded harness.
/// `None` for a seat that records no label, else its label and the judged
/// command. The resume keys its own restore identity off the label.
pub(crate) fn judge_spawned_label(
    session: &str,
    cfg: &IdentityConfig,
    entry: &meta::RosterEntry,
    home: Option<&Path>,
    (known_profiles, known_clients): &(String, String),
) -> Result<Option<JudgedLabel>, SeatOverrideRefusal> {
    let RecordedSelection::Label(label) =
        recorded_selection(session, cfg, entry).map_err(SeatOverrideRefusal::Failed)?
    else {
        return Ok(None);
    };
    let profile = entry.profile.as_deref().unwrap_or_default();
    let command = if cfg.profile(profile).is_none() {
        None
    } else {
        let (command, lexed) = resolve_client_override(
            cfg,
            &entry.name,
            profile,
            &label,
            home,
            known_profiles,
            known_clients,
        )?;
        refuse_recorded_client_conflict(
            session,
            &entry.name,
            profile,
            Some(&label),
            entry,
            cfg,
            &command,
            lexed.tool(),
            home,
        )?;
        let recorded = ToolKind::from_binary_name(entry.binary.as_deref().unwrap_or_default());
        if recorded != lexed.tool() {
            return Err(SeatOverrideRefusal::Usage(cross_tool_refusal(
                &entry.name,
                recorded,
                lexed.tool(),
            )));
        }
        Some(command)
    };
    Ok(Some(JudgedLabel { label, command }))
}

/// The `[profile_successors]` table of the session's recorded GLOBAL config
/// (the `config` meta row), judged against `cfg`. A session that records no
/// global config, or one ae cannot read, declares nothing.
#[must_use]
pub(crate) fn recorded_successors(
    bytes: &[u8],
    cfg: &IdentityConfig,
    home: Option<&Path>,
) -> crate::successors::Successors {
    let global = meta_text(bytes, "config");
    if global.is_empty() {
        return crate::successors::Successors::default();
    }
    crate::successors::read_global(Path::new(&global), cfg, home)
}

/// The profile a STOPPED seat resumes on under `table`: the successor of its
/// recorded profile, only when that successor proves usable for THIS seat.
///
/// The ONE per-seat eligibility a resume applies and `ae list` shows. The
/// successor must not be a scope its vendor refused (`state_root` holds those
/// records, `None` skips the check only for a caller with no state root). A
/// seat with a recorded `client.<slot>` label must pass the label judgement a
/// resume gives that seat ([`judge_spawned_label`]) with the successor in
/// place of its profile; an unlabeled seat must record its harness
/// (`agent_bin.<slot>`) and resolve the successor to one simple command of that
/// harness that keeps its recorded store. Any doubt answers `None`: the seat
/// keeps its recorded profile.
#[must_use]
pub(crate) fn seat_successor(
    session: &str,
    cfg: &IdentityConfig,
    table: &crate::successors::Successors,
    entry: &meta::RosterEntry,
    home: Option<&Path>,
    state_root: Option<&Path>,
) -> Option<String> {
    let profile = entry.profile.as_deref().filter(|name| !name.is_empty())?;
    let target = table.target(profile)?;
    let label = match &entry.client {
        meta::RecordedClient::Invalid => return None,
        meta::RecordedClient::Label(label) => Some(label.as_str()),
        meta::RecordedClient::Missing => None,
    };
    if let Some(root) = state_root
        && crate::vendorblock::scope_refusal_in(
            cfg,
            root,
            target,
            label,
            crate::time::Timestamp::now().epoch(),
        )
        .is_some()
    {
        return None;
    }
    let mut moved = entry.clone();
    moved.profile = Some(target.to_owned());
    if label.is_some() {
        return match judge_spawned_label(session, cfg, &moved, home, &known_names(cfg)) {
            Ok(Some(JudgedLabel {
                command: Some(_), ..
            })) => Some(target.to_owned()),
            _ => None,
        };
    }
    let binary = entry.binary.as_deref().filter(|bin| !bin.is_empty())?;
    let command = cfg.command(target, home).ok()??;
    let lexed = crate::launch_cmd::lex_simple_command(command.as_str()).ok()?;
    if ToolKind::from_binary_name(binary) != lexed.tool() {
        return None;
    }
    refuse_recorded_client_conflict(
        session,
        &entry.name,
        target,
        None,
        &moved,
        cfg,
        &command,
        lexed.tool(),
        home,
    )
    .ok()?;
    Some(target.to_owned())
}

/// The identities a caller already holds for [`recorded_seat_successors`]:
/// each `None` is read from the session's recorded files instead.
#[derive(Clone, Copy, Default)]
pub(crate) struct HeldIdentity<'a> {
    /// The identity the resume launches its seats with.
    pub(crate) launch: Option<&'a IdentityConfig>,
    /// The recorded GLOBAL identity a labeled spawned seat is judged by.
    pub(crate) authority: Option<&'a IdentityConfig>,
}

/// Every seat of the STOPPED session at `dir` (meta `bytes`) that its resume
/// moves to a `[profile_successors]` successor, as `(slot, successor)`.
///
/// The table is the session's recorded GLOBAL config; every proof of a row and
/// of a seat is taken on ONE identity, the one the seat's command resolves
/// from. A spawned seat that records a client label is judged against the
/// recorded global config alone, the authority its pair was admitted by; every
/// other seat against the identity its resume launches with: the global config
/// plus the session's project overlay, never the dedicated orchestrator
/// overlay ([`crate::run::identity_config_pair`]), which contributes no
/// identity row. A caller that already holds
/// either identity passes it in `held`, so the move and the command it runs
/// come from the same read. The resume and `ae list` both read this. A session
/// that declares no row, or whose configs do not read, moves nothing.
#[must_use]
pub(crate) fn recorded_seat_successors(
    dir: &Path,
    bytes: &[u8],
    session: &str,
    home: Option<&Path>,
    held: HeldIdentity<'_>,
) -> Vec<(String, String)> {
    let global_row = meta_text(bytes, "config");
    if global_row.is_empty() {
        return Vec::new();
    }
    let global = Path::new(&global_row);
    let Ok(text) = config::read_selected(global) else {
        return Vec::new();
    };
    if crate::successors::parse_in(global, &text).is_empty() {
        return Vec::new();
    }
    let judged = |cfg: Option<IdentityConfig>| {
        cfg.map(|cfg| {
            let table = crate::successors::judged_in(global, &text, &cfg, home);
            (cfg, table)
        })
    };
    let authority = judged(
        held.authority
            .cloned()
            .or_else(|| config::parse_identity_in(global, &text).ok()),
    );
    let overlay = config::local_overlay(dir, &meta_text(bytes, "origin"));
    let (pair_global, pair_local) =
        crate::run::identity_config_pair(dir, overlay.as_deref(), &global_row);
    let launch = judged(
        held.launch
            .cloned()
            .or_else(|| config::read_identity(pair_global.as_deref(), pair_local.as_deref()).ok()),
    );
    let state_root = dir.parent().and_then(Path::parent);
    let parsed = meta::Meta::parse(&String::from_utf8_lossy(bytes));
    parsed
        .roster()
        .iter()
        .filter_map(|entry| {
            if !matches!(meta::raw_composed_seat(bytes, &entry.slot), Ok(None)) {
                return None;
            }
            let held = if is_labeled_spawned(entry) {
                authority.as_ref()
            } else {
                launch.as_ref()
            };
            let (cfg, table) = held?;
            seat_successor(session, cfg, table, entry, home, state_root)
                .map(|target| (entry.slot.clone(), target))
        })
        .collect()
}

/// The command a LABELED spawned seat ([`is_labeled_spawned`]) may run when it
/// starts outside a resume — a relaunch, a `_run` with no command snapshot — and
/// the command a reseat's admission judges its source by: the resume's own
/// judgement ([`judge_spawned_label`]) on the session's recorded GLOBAL config
/// alone, never a project overlay. A profile that config lacks refuses here,
/// because only a resume can keep a seat unstarted.
///
/// # Errors
///
/// One clause (no `Error:` lead, no final period, for the caller's own frame)
/// naming the seat, its client, the judge's reason and both remedies.
pub(crate) fn labeled_spawned_command(
    bytes: &[u8],
    entry: &meta::RosterEntry,
    home: Option<&Path>,
) -> Result<config::ResolvedCommand, String> {
    let session = meta_text(bytes, "session");
    let label = match &entry.client {
        crate::meta::RecordedClient::Label(label) => label.as_str(),
        _ => "",
    };
    let refuse = |why: &str| {
        let why = why.trim();
        let why = why
            .strip_prefix("Error: ")
            .unwrap_or(why)
            .trim_end_matches('.');
        format!(
            "seat '{}' ({}) records client '{label}', which the session's global config no longer \
             runs: {why} — restore the global [clients] row or the recorded store, or retire the \
             seat and spawn it again",
            entry.name, entry.slot
        )
    };
    let refusal = |why: SeatOverrideRefusal| match why {
        SeatOverrideRefusal::Usage(line) | SeatOverrideRefusal::Failed(line) => refuse(&line),
    };
    let cfg = global_authority(bytes).map_err(|why| refuse(&why))?;
    match judge_spawned_label(&session, &cfg, entry, home, &known_names(&cfg)) {
        Ok(Some(JudgedLabel {
            command: Some(command),
            ..
        })) => Ok(command),
        Ok(Some(JudgedLabel { command: None, .. })) => Err(refuse(&format!(
            "its global config defines no profile '{}'",
            entry.profile.as_deref().unwrap_or_default()
        ))),
        Ok(None) => Err(refuse("it records no client label")),
        Err(why) => Err(refusal(why)),
    }
}

#[cfg(test)]
mod tests {
    use super::recorded_seat_successors;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let root = std::env::temp_dir().join(format!(
            "ae-pairjudge-unit-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch root");
        root
    }

    const PROFILES: &str = "[clients]\nprimary = codex\n[profiles]\n\
        legacy = \"primary -m old\"\nnext = \"primary -m new\"\n\
        helper-old = \"claude --model old\"\nhelper-new = \"claude --model new\"\n";

    fn moves(tag: &str, config: &str, main_bin: &str) -> Vec<(String, String)> {
        let root = scratch(tag);
        let global = root.join("config");
        std::fs::write(&global, config).expect("global config");
        let meta = format!(
            "schema=2\nconfig={}\nseat.main=lead\nprofile.main=legacy\nagent_bin.main={main_bin}\n\
             seat.spawned.0=helper\nprofile.spawned.0=helper-old\nagent_bin.spawned.0=claude\n",
            global.display()
        );
        let moved = recorded_seat_successors(
            &root,
            meta.as_bytes(),
            "s",
            None,
            super::HeldIdentity::default(),
        );
        let _ = std::fs::remove_dir_all(&root);
        moved
    }

    #[test]
    fn every_seat_with_a_usable_successor_moves_and_nothing_else() {
        let config =
            format!("{PROFILES}[profile_successors]\nlegacy = next\nhelper-old = helper-new\n");
        assert_eq!(
            moves("both", &config, "codex"),
            vec![
                ("main".to_owned(), "next".to_owned()),
                ("spawned.0".to_owned(), "helper-new".to_owned())
            ]
        );
    }

    #[test]
    fn no_section_moves_nothing() {
        assert!(moves("none", PROFILES, "codex").is_empty());
    }

    #[test]
    fn a_seat_on_another_harness_than_its_successor_keeps_its_profile() {
        let config = format!("{PROFILES}[profile_successors]\nlegacy = next\n");
        assert!(moves("tool", &config, "claude").is_empty());
    }

    #[test]
    fn a_session_without_a_recorded_global_config_moves_nothing() {
        let root = scratch("noglobal");
        let meta = "schema=2\nseat.main=lead\nprofile.main=legacy\nagent_bin.main=codex\n";
        assert!(
            recorded_seat_successors(
                &root,
                meta.as_bytes(),
                "s",
                None,
                super::HeldIdentity::default()
            )
            .is_empty()
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
