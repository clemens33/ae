//! `_spawn` and `_retire`: adding an agent to a live workspace, and removing
//! one — decisions, state AND tmux effects, in one operation.
//!
//! Ported from `ae`'s `_cmd_spawn`, `_spawn_rollback`, `_cmd_retire` and the
//! `send_agent_cmd` launch path they share. The composition half (what the pane
//! is told to run) is [`crate::launch`]; this module is the ORDER, and the
//! order is the contract:
//!
//! 1. the SEAT is reserved in meta BEFORE the pane exists, so the roster is
//!    never racy and a concurrent spawn cannot take the same index;
//! 2. the window is created, its pane stamped and its window renamed;
//! 3. `workspace.md` is regenerated from the live panes;
//! 4. the slot's start marker is claimed and the pane command is pasted into
//!    the pane's shell, where the core composes the agent and becomes it;
//! 5. the BRIEF rides the launch turn on the `UserTurn` channel, else is
//!    delivered only after the TUI proves it will accept input.
//!
//! A failure before the pane can launch ROLLS BACK: the seat goes, the launch
//! artifacts go, and the pane is killed through the ownership guard. A brief
//! delivery failure is different: its pane is live, so it keeps the seat's
//! `spawn` record and appends a distinct `spawn-failed` diagnosis.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::deliver::{self, Shape};
use crate::events::{RETIRE_REQUEST, SessionKey};
use crate::identity::{ProvenSeat, RemovalRefusal};
use crate::inventory::ServerId;
use crate::launch;
use crate::meta::{self, Meta, ServerSelector};
use crate::request_verb::{other_ledger, same_opening};
use crate::requests::{self, Request, Status};
use crate::session_launch::capture;
use crate::state::{self, EXIT_FAILED, EXIT_USAGE};
use crate::store;
use crate::taskrec::{self, Role, Size};
use crate::time::Timestamp;
use crate::tool::ToolKind;
use crate::tracked::{self, EventFields};
use crate::transport;
use crate::watchdog_glue;

pub(crate) mod colead_drop;
mod pick;
pub(crate) mod setups;
mod worktree;

/// The usage line.
pub const SPAWN_USAGE: &str = "Usage: spawn <name> --using <profile[@client]|client:model[:effort]> [--dir <absolute path> | --worktree <branch> [--base <ref>]] [--role <role>] [--size <S|M|L>] [--fast|--no-fast] [--slim|--slim=bare] [--mcp NAME]... [--skill NAME]... [--] [prompt]\n       spawn <name> --role <role> --size <S|M|L> [--for AGENT] [--dry-run] [--dir <absolute path> | --worktree <branch> [--base <ref>]] [--fast|--no-fast] [--slim|--slim=bare] [--mcp NAME]... [--skill NAME]... [--] [prompt]";

/// The `retire` usage.
pub const RETIRE_USAGE: &str =
    "Usage: retire <agent-name|pane-id> [--keep-worktree] [--drop-owed] [reason]";

/// How long to wait for a new pane's shell before pasting.
const SHELL_SETTLE: Duration = Duration::from_millis(300);

/// How many polls the brief's readiness wait takes, at half a second each.
const BRIEF_READY_POLLS: u32 = 30;
/// What the terminal says during that wait.
const BRIEF_WAIT: &str = ", up to 15s: its input box is not ready for the brief";

/// How long to let a booting TUI swallow the Enter before looking for staged
/// text.
const LINGER_SETTLE: Duration = Duration::from_millis(1500);

/// How much of the brief the lingering check looks for on screen.
const LINGER_PREFIX: usize = 40;

/// The event action a completed spawn records.
const SPAWN_ACTION: &str = "spawn";

/// The event action a spawn whose brief never landed records.
pub(crate) const SPAWN_FAILED_ACTION: &str = "spawn-failed";

/// The event action a retire records.
const RETIRE_ACTION: &str = "retire";

/// Recognized only as the first word after the target:
/// retire despite a worktree veto, including an active git operation or
/// unmerged work, and record that the caller now owns its cleanup.
const KEEP_WORKTREE_FLAG: &str = "--keep-worktree";
const DROP_OWED_FLAG: &str = "--drop-owed";

// ---- argv -----------------------------------------------------------------

/// What a `_spawn` argv said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    preview: bool,
    against: Option<String>,
    automatic: bool,
    /// The new agent's name — REQUIRED, and its identity.
    pub name: String,
    /// The BARE `[profiles]` recipe to launch it with — never carries `@`.
    pub profile: String,
    /// The `[clients]` label of a `--using profile@client` selection: the
    /// account the profile runs on instead of its own. `None` is a bare spawn.
    pub client: Option<String>,
    /// The absolute directory the seat starts in (`--dir`), when one was named.
    pub dir: Option<String>,
    /// A new branch for a linked worktree and its starting revision.
    pub worktree: Option<String>,
    /// An optional revision for the new branch.
    pub base: Option<String>,
    /// The task's class (`--role`, `--size`), unclassified where no flag named
    /// it.
    pub role: Role,
    pub size: Size,
    /// The codex service tier `--fast` or `--no-fast` chose, with the flag as
    /// typed for the refusal; `None` when neither was given.
    pub tier: Option<(crate::meta::Tier, &'static str)>,
    /// The Claude launch form selected for this worker.
    pub slim: Option<meta::SlimSeat>,
    /// The task, as typed.
    pub prompt: String,
}

/// The role gate runs before parsing. A preview refusal must skip the audit write.
pub(crate) fn preview(tail: &[String]) -> bool {
    tail.iter()
        .skip(1)
        .take_while(|word| *word != "--")
        .any(|word| word == "--dry-run")
}

/// Only whole option words count. In particular, --roles and an argument
/// that contains a sentence about --role are both part of the task.
fn spawn_option(word: &str) -> bool {
    matches!(word, "--" | TIER_FAST | TIER_STANDARD)
        || matches!(
            word.split('=').next(),
            Some(
                "--using"
                    | "--for"
                    | "--dry-run"
                    | "--role"
                    | "--size"
                    | "--dir"
                    | "--worktree"
                    | "--base"
                    | "--mcp"
                    | "--skill"
                    | "--slim"
            )
        )
}

/// The class `value` names for `flag`, or the refusal that lists the admitted
/// words.
fn class_value<T>(
    flag: &str,
    value: Option<&str>,
    parse: fn(&str) -> Option<T>,
    admitted: &[&str],
) -> Result<T, String> {
    let admitted = admitted.join(", ");
    let Some(value) = value else {
        return Err(format!("Error: {flag} requires one of {admitted}."));
    };
    parse(value).ok_or_else(|| format!("Error: {flag} '{value}' is not one of {admitted}."))
}

fn spawn_profile(
    profile: &str,
    dir: Option<&str>,
    slim: Option<meta::Slim>,
    prompt: &str,
) -> Result<(String, Option<String>), String> {
    if profile.is_empty() {
        return Err(
            "Error: spawn needs --using <profile> (the profiles are listed in workspace.md)."
                .to_owned(),
        );
    }
    // The one grammar a launch `--seat` selection uses: one `@` splits the
    // profile from its client, so every later row carries the bare profile.
    if slim.is_some() {
        if profile.contains(':') {
            return Err("Error: --slim requires a named Claude or Codex profile.".to_owned());
        }
        if prompt.trim().is_empty() {
            return Err("Error: --slim requires a task after the options.".to_owned());
        }
    }
    if profile.contains(':') {
        crate::compose::SeatRequest::parse(profile)
            .map_err(|why| format!("global config: {profile}: {why}"))?;
    }
    let Some((profile, client)) = crate::session_launch::split_profile_client(profile) else {
        return Err(format!(
            "Error: --using '{profile}' is not <profile> or <profile>@<client> (e.g. --using opus56x@cc-work)."
        ));
    };
    if let Some(dir) = dir.filter(|dir| !Path::new(dir).is_absolute()) {
        return Err(format!(
            "Error: --dir '{dir}' is not an absolute path (an empty or relative one names no directory the seat could start in)."
        ));
    }
    Ok((profile, client))
}

fn slim_form(slim: Option<meta::Slim>, flag: &str) -> Result<meta::Slim, String> {
    if slim.is_some() {
        return Err("Error: choose only one of --slim and --slim=bare.".to_owned());
    }
    match flag {
        "--slim" => Ok(meta::Slim::On),
        "--slim=bare" => Ok(meta::Slim::Bare),
        _ => Err("Error: use --slim or --slim=bare.".to_owned()),
    }
}

fn check_agent_name(name: &str) -> Result<(), String> {
    if !crate::config::is_agent_name(name) {
        return Err(format!(
            "Error: invalid agent name '{}'. Names must match {}.",
            crate::terminal::inert(name),
            crate::config::AGENT_NAME_GRAMMAR
        ));
    }
    Ok(())
}

fn check_selection(
    automatic: bool,
    name: &str,
    role: Role,
    size: Size,
    against: Option<&str>,
    preview: bool,
) -> Result<(), String> {
    if automatic {
        check_agent_name(name)?;
        if role == Role::Unclassified || size == Size::Unclassified {
            return Err("Error: spawn needs --using or both --role and --size.".to_owned());
        }
        if role == Role::Review && against.is_none() {
            return Err("review needs --for AGENT or --using".to_owned());
        }
    } else if preview || against.is_some() {
        return Err("--using excludes --dry-run and --for".to_owned());
    }
    Ok(())
}

/// Parse a named profile or an automatic role and size, followed by the task.
///
/// # Errors
///
/// The usage line to print, when the name is missing or option-shaped, when
/// `--using` has no value, when the selection is incomplete, or when `--role`
/// or `--size` names no word of its set.
pub fn parse(tail: &[String]) -> Result<Parsed, String> {
    let [name, rest @ ..] = tail else {
        return Err(SPAWN_USAGE.to_owned());
    };
    if name.starts_with('-') {
        return Err(SPAWN_USAGE.to_owned());
    }
    let mut profile = String::new();
    let mut using = false;
    let mut against = None;
    let mut preview = false;
    let mut dir: Option<String> = None;
    let (mut worktree, mut base) = (None, None);
    let mut role = Role::Unclassified;
    let mut size = Size::Unclassified;
    let mut tier = None;
    let mut slim = None;
    let mut names = Vec::new();
    let mut words = rest.iter().map(String::as_str);
    let mut task = Vec::new();
    while let Some(word) = words.next() {
        if word == "--" {
            if !task.is_empty() {
                task.push(word);
            }
            task.extend(words);
            break;
        }
        let (flag, inline) = word
            .split_once('=')
            .map_or((word, None), |(key, val)| (key, Some(val)));
        let mut operand = || inline.or_else(|| words.next().filter(|next| !spawn_option(next)));
        match flag {
            "--dry-run" if inline.is_none() => preview = true,
            "--dry-run" => return Err("--dry-run takes no value".to_owned()),
            "--for" => {
                against = Some(
                    operand()
                        .filter(|v| !v.is_empty())
                        .ok_or("--for needs an agent")?
                        .to_owned(),
                );
            }
            "--using" => {
                using = true;
                operand()
                    .ok_or("Error: --using requires a profile name.")?
                    .clone_into(&mut profile);
            }
            "--role" => {
                role = class_value(flag, operand(), Role::parse, &Role::NAMED.map(Role::word))?;
            }
            "--size" => {
                size = class_value(flag, operand(), Size::parse, &Size::NAMED.map(Size::word))?;
            }
            "--dir" => {
                dir = Some(
                    operand()
                        .ok_or("Error: --dir requires an absolute directory path.")?
                        .to_owned(),
                );
            }
            "--worktree" => worktree = Some(worktree::value(flag, operand())?),
            "--base" => base = Some(worktree::value(flag, operand())?),
            "--mcp" => names.push(("mcp", operand().unwrap_or_default())),
            "--skill" => names.push(("skill", operand().unwrap_or_default())),
            "--slim" => slim = Some(slim_form(slim, word)?),
            TIER_FAST | TIER_STANDARD if inline.is_none() => tier = set_tier(tier, flag)?,
            _ => task.push(word),
        }
    }
    let prompt = task.join(" ");
    worktree::check(dir.as_deref(), worktree.as_deref(), base.as_deref())?;
    let automatic = !using;
    check_selection(automatic, name, role, size, against.as_deref(), preview)?;
    let spelling = if automatic { name } else { &profile };
    let (profile, client) = spawn_profile(spelling, dir.as_deref(), slim, &prompt)?;
    let slim = match slim {
        Some(form) => Some(meta::SlimSeat::new(form, &names)?),
        None if names.is_empty() => None,
        None => return Err("Error: --mcp and --skill require --slim or --slim=bare.".into()),
    };
    Ok(Parsed {
        automatic,
        preview,
        against,
        name: name.clone(),
        profile,
        client,
        dir,
        worktree,
        base,
        role,
        size,
        tier,
        slim,
        prompt,
    })
}

/// The flag that runs a codex seat in Fast mode (`tier.<slot>=fast`).
pub(crate) const TIER_FAST: &str = "--fast";
/// The flag that pins a codex seat to the standard tier (`tier.<slot>=standard`).
pub(crate) const TIER_STANDARD: &str = "--no-fast";

/// Take `flag` as the tier choice; the two flags together, in any order or
/// repeated contrary, refuse, because the last one winning would hide a typo
/// that changes what the seat spends.
///
/// # Errors
///
/// The refusal when `--fast` and `--no-fast` were both given.
pub(crate) fn set_tier(
    current: Option<(crate::meta::Tier, &'static str)>,
    flag: &str,
) -> Result<Option<(crate::meta::Tier, &'static str)>, String> {
    let next = if flag == TIER_FAST {
        (crate::meta::Tier::Fast, TIER_FAST)
    } else {
        (crate::meta::Tier::Standard, TIER_STANDARD)
    };
    match current {
        Some((tier, _)) if tier != next.0 => Err(format!(
            "Error: {TIER_FAST} and {TIER_STANDARD} contradict each other — give one."
        )),
        _ => Ok(Some(next)),
    }
}

/// The refusal a tier flag earns on a seat whose tool has no service-tier
/// switch in [`ToolKind::tier_argv`]: ae never drops the flag or passes it on.
pub(crate) fn tier_tool_refusal(flag: &str, profile: &str, tool: ToolKind) -> Option<String> {
    tool.tier_argv(crate::meta::Tier::Fast).is_none().then(|| {
        format!(
            "Error: {flag} sets a service tier, and profile '{profile}' runs {}, which has no tier switch ae knows (it has one for: {}) — choose such a profile or drop {flag}.",
            tool.as_str(),
            ToolKind::tier_clients()
        )
    })
}

// ---- the session's facts --------------------------------------------------

/// The session facts both operations read out of `meta`.
struct Facts {
    session: String,
    work_dir: String,
    origin: String,
    mode: String,
    main_pane: String,
    server: ServerId,
    /// The session's own config, when it still exists.
    global: Option<PathBuf>,
    /// The origin's `.ae/config`, which layers over it.
    local: Option<PathBuf>,
}

/// One `key=value` row's value, or empty.
fn row(bytes: &[u8], key: &str) -> String {
    meta::first_value(bytes, key)
        .map(|value| String::from_utf8_lossy(value).into_owned())
        .unwrap_or_default()
}

/// Read the six session facts, the target server and the config layering.
fn facts(dir: &Path) -> Result<Facts, String> {
    let bytes = meta::read_bytes(dir).map_err(|why| format!("cannot read the meta: {why}"))?;
    let session = row(&bytes, "session");
    if session.is_empty() {
        return Err("session not found in metadata".to_owned());
    }
    let origin = row(&bytes, "origin");
    let recorded = row(&bytes, "config");
    let global = (!recorded.is_empty()).then(|| PathBuf::from(&recorded));
    let local = (!origin.is_empty()).then(|| Path::new(&origin).join(".ae").join("config"));
    let server = match Meta::parse(&String::from_utf8_lossy(&bytes)).server_selector() {
        ServerSelector::Positive(selector) => ServerId::Selected(selector),
        _ => ServerId::Ambient,
    };
    Ok(Facts {
        session,
        work_dir: row(&bytes, "work_dir"),
        origin,
        mode: row(&bytes, "mode"),
        main_pane: row(&bytes, "main_pane"),
        server,
        global,
        local,
    })
}

impl Facts {
    /// The config files the renders read, in layering order.
    fn config_files(&self) -> Vec<PathBuf> {
        self.global
            .iter()
            .chain(self.local.iter())
            .cloned()
            .collect()
    }

    /// The layered `[profiles]`, with an ABSENT file read as absent.
    fn identity(&self) -> Result<crate::config::IdentityConfig, crate::config::ConfigError> {
        let mut global = self.global.as_deref();
        let mut local = self.local.as_deref();
        for _ in 0..2 {
            match crate::config::read_identity(global, local) {
                Err(crate::config::ConfigError::Unreadable(path)) => {
                    if local == Some(path.as_path()) {
                        local = None;
                    } else if global == Some(path.as_path()) {
                        global = None;
                    } else {
                        return Err(crate::config::ConfigError::Unreadable(path));
                    }
                }
                other => return other,
            }
        }
        crate::config::read_identity(global, local)
    }

    /// Rewrite `workspace.md` from the live panes.
    fn regenerate_manifest(&self, dir: &Path) {
        let files = self.config_files();
        let document = crate::render::manifest_document(
            dir,
            &self.session,
            &self.work_dir,
            &self.origin,
            &self.mode,
            &self.main_pane,
            &files,
        );
        // A failed write stays ignored here as it always was; with a spawn
        // policy in force the seat's `_run` refuses to start on a stale target.
        let _ = crate::render::write_manifest(&dir.join("workspace.md"), &document, &files);
    }
}

/// The one-line warning for `profile` when it has no auto-reseat exit off its
/// account, from the session's recorded global config (switch and map) and the
/// layered identity (profiles). A config the session no longer records, or one
/// that does not read, says nothing: the spawn has its own refusals for those.
///
/// A `profile@client` spawn passes the command its pair resolved to, and the
/// verdict judges the account THAT command selects.
fn cover_warning(
    session: &Facts,
    profile: &str,
    pair: Option<&crate::config::ResolvedCommand>,
) -> Option<String> {
    let cfg = session.identity().ok()?;
    let settings = crate::autoreseat::settings(session.global.as_deref());
    let home = crate::doors::home();
    match pair {
        None => crate::autoreseat::leg::cover_warning(&cfg, &settings, profile, home.as_deref()),
        Some(command) => crate::autoreseat::leg::cover_warning_through(
            &cfg,
            &settings,
            profile,
            command,
            home.as_deref(),
        ),
    }
}

// ---- spawn ----------------------------------------------------------------

/// `_spawn <meta-dir> <name> --using <profile> [--] [prompt]`.
///
/// # Errors
///
/// None for a refused write: `out` and `err` are best effort. Every refusal is
/// an exit code.
pub fn run_spawn(
    dir: &Path,
    tail: &[String],
    caller: &str,
    asker: Asker<'_>,
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let state_root = crate::doors::state_root(crate::shape::current());
    let invoker_cwd = crate::doors::cwd();
    run_spawn_routed(
        dir,
        tail,
        caller,
        Some(asker),
        now,
        out,
        err,
        None,
        state_root.as_deref(),
        &invoker_cwd,
    )
}

/// Where the spawning pane is routed: its slot and its tmux session, as the
/// pane identity reads them. Empty when the pane carries none.
#[derive(Debug, Clone, Copy, Default)]
pub struct Asker<'a> {
    /// The caller's routing slot.
    pub slot: &'a str,
    /// The caller's tmux session.
    pub session: &'a str,
}

/// The tracked request a spawn's brief opens: the spawner asks, the new seat
/// answers with the brief's reply command, and until then the seat owes it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Assignment {
    /// The request id the brief's reply command names.
    id: String,
    /// The spawner's display.
    asker: String,
    /// The spawner's routing slot.
    asker_slot: String,
    /// The spawner's session, which is this session.
    asker_session: String,
    /// The spawner's `launch_id.<slot>` row when the spawn began, the
    /// incarnation the locked seat write must still find in that slot.
    asker_seat: Option<String>,
    /// The spawner's launch id as a request opening records it.
    asker_launch: String,
    /// The class the spawn's flags named.
    role: Role,
    size: Size,
    /// The slot the journaled opening targets, once it is journaled.
    journaled: Option<String>,
    /// Step A proved the seat row it wrote removed, or never published.
    removed: bool,
}

/// The assignment a spawn opens, or `None` when nobody could receive a reply
/// in this slice: no task, no verified caller, a caller without a routing
/// slot, or a caller from another session (those keep the plain send line).
fn mint_assignment(
    dir: &Path,
    parsed: &Parsed,
    caller: &str,
    asker: Option<Asker<'_>>,
    now: Timestamp,
) -> Option<Assignment> {
    let asker = asker?;
    let routed = !parsed.prompt.is_empty()
        && !caller.is_empty()
        && requests::is_slot(asker.slot)
        && asker.session == session_name(dir);
    routed.then(|| Assignment {
        id: tracked::request_id(
            tracked::Kind::Ask.id_prefix(),
            now,
            crate::lifecycle::bound::entropy(),
        ),
        asker: caller.to_owned(),
        asker_slot: asker.slot.to_owned(),
        asker_session: asker.session.to_owned(),
        asker_seat: Meta::parse(&String::from_utf8_lossy(
            &meta::read_bytes(dir).unwrap_or_default(),
        ))
        .launch_id(asker.slot)
        .map(str::to_owned),
        asker_launch: tracked::launch_id_at(dir, asker.slot, &meta::session_id_in(dir)),
        role: parsed.role,
        size: parsed.size,
        journaled: None,
        removed: false,
    })
}

/// The session a meta directory holds: its own name.
fn session_name(dir: &Path) -> &str {
    dir.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

/// The `assign` record: the spawner as asker by its routing key, the new
/// seat's slot in this session as target, the task as summary.
fn assignment_line(
    dir: &Path,
    assignment: &Assignment,
    name: &str,
    slot: &str,
    launch: &str,
    prompt: &str,
    now: Timestamp,
) -> String {
    let session = session_name(dir);
    let session_id = meta::session_id_in(dir);
    let mut members = vec![(taskrec::ASSIGN_LAUNCH, launch)];
    if assignment.role != Role::Unclassified {
        members.push((taskrec::ASSIGN_ROLE, assignment.role.word()));
    }
    if assignment.size != Size::Unclassified {
        members.push((taskrec::ASSIGN_SIZE, assignment.size.word()));
    }
    tracked::opening_line(
        &EventFields {
            actor_session_id: &session_id,
            target_session_id: &session_id,
            ..EventFields::new(
                now,
                &assignment.asker,
                crate::events::ASSIGN,
                name,
                &assignment.id,
                &assignment.asker_slot,
                &assignment.asker_session,
                slot,
                session,
                prompt,
                "",
            )
        },
        &assignment.asker_launch,
        &members,
    )
}

/// Settle a journaled assignment after a spawn refused before its launch
/// command: withdrawn only when `removed` carries a PROOF that the seat row is
/// gone or was never published (a successful removal, a rollback that read
/// `Done`, a seat write refused before its publish), because a resume starts
/// roster seats only and nothing can then deliver the brief. Every other
/// outcome keeps it open: a kept or doubtful row can be repaired and handed
/// the same brief and its id, so the meta is never read for absence here. A pending assignment reserves its slot
/// ([`crate::identity`]), so no successor can make the row reappear first.
fn settle_assignment(
    dir: &Path,
    assignment: Option<&Assignment>,
    name: &str,
    removed: bool,
    now: Timestamp,
    err: &mut impl Write,
) -> io::Result<()> {
    let Some((assignment, slot)) =
        assignment.and_then(|a| a.journaled.as_deref().map(|slot| (a, slot)))
    else {
        return Ok(());
    };
    let id = &assignment.id;
    if !removed {
        return writeln!(
            err,
            "ae: assignment {id} stays open: the seat of '{name}' is kept; its reply, or 'retire {name} {DROP_OWED_FLAG} <reason>', closes it."
        );
    }
    let session = session_name(dir);
    let session_id = meta::session_id_in(dir);
    let summary = format!("spawn of {name} rolled back");
    let line = tracked::event_line(&EventFields {
        actor_session_id: &session_id,
        target_session_id: &session_id,
        ..EventFields::new(
            now,
            &assignment.asker,
            crate::session::CANCEL,
            name,
            id,
            &assignment.asker_slot,
            &assignment.asker_session,
            slot,
            session,
            &summary,
            "",
        )
    });
    match store::open(dir).append_event(&line) {
        Ok(()) => writeln!(
            err,
            "ae: assignment {id} withdrawn: the seat of '{name}' was removed."
        ),
        Err(why) => writeln!(
            err,
            "ae: assignment {id} stays open: its withdrawal could not be journaled ({why}); close it with: withdraw {id} '<reason>'"
        ),
    }
}

/// [`run_spawn_routed`] with no routed asker: no assignment is opened.
#[cfg(test)]
#[allow(
    clippy::too_many_arguments,
    reason = "the seam's typed inputs ride one signature"
)]
fn run_spawn_inner(
    dir: &Path,
    tail: &[String],
    caller: &str,
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
    target: Option<&Path>,
    state_root: Option<&Path>,
    invoker_cwd: &Path,
) -> io::Result<u8> {
    run_spawn_routed(
        dir,
        tail,
        caller,
        None,
        now,
        out,
        err,
        target,
        state_root,
        invoker_cwd,
    )
}

/// A stderr no spawn step depends on: a refused write is dropped, so it can
/// never end a spawn between a refusal and its rollback and settle, nor between
/// the launch command and the spawn record.
struct BestEffort<'a, W: Write>(&'a mut W);

impl<W: Write> Write for BestEffort<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let _ = self.0.write_all(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = self.0.flush();
        Ok(())
    }
}

/// Step A then step B then the inherited tail, against typed seam inputs.
/// `None` target is the shipped path, byte for byte.
#[allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    reason = "the frozen order, kept in one place; the seam's typed inputs ride one signature"
)]
fn run_spawn_routed(
    dir: &Path,
    tail: &[String],
    caller: &str,
    asker: Option<Asker<'_>>,
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
    target: Option<&Path>,
    state_root: Option<&Path>,
    invoker_cwd: &Path,
) -> io::Result<u8> {
    // Every line below is a report: none of them may decide what a spawn does.
    let err = &mut BestEffort(err);
    let mut parsed = match parse(tail) {
        Ok(parsed) => parsed,
        Err(why) => {
            writeln!(err, "{why}")?;
            return Ok(EXIT_FAILED);
        }
    };
    if crate::config::is_reserved_actor(&parsed.name) {
        writeln!(
            err,
            "Error: agent name '{}' is reserved for ae's journal actors; pick another name.",
            parsed.name
        )?;
        return Ok(EXIT_USAGE);
    }
    let mut assignment = if parsed.preview {
        None
    } else {
        mint_assignment(dir, &parsed, caller, asker, now)
    };
    // Composition rewrites the manual selector for the seat. A retry needs the typed word.
    let manual = (!parsed.automatic).then(|| parsed.clone());
    let mut tree = None;
    let opening = stage(
        dir,
        &mut parsed,
        now,
        (target, state_root, invoker_cwd),
        assignment.as_mut(),
        &mut tree,
        (&mut *out, &mut *err),
    );
    let settle = |assignment: Option<&Assignment>, removed, err: &mut _| {
        if let Some(tree) = &tree {
            tree.report(dir, manual.as_ref().unwrap_or(&parsed), removed, err);
        }
        settle_assignment(dir, assignment, &parsed.name, removed, now, err)
    };
    let staged = match opening {
        Ok(Some(staged)) => staged,
        Ok(None) => return Ok(0),
        Err(why) => {
            writeln!(err, "{why}")?;
            settle(
                assignment.as_ref(),
                assignment.as_ref().is_some_and(|a| a.removed),
                err,
            )?;
            return Ok(EXIT_FAILED);
        }
    };
    // The assignment is the one record of a class: without one, say that the
    // flags name nothing. Best effort: the seat is published, so a stderr that
    // refuses the line must not end the spawn before its pane starts.
    if assignment.is_none()
        && (staged.argv.role != Role::Unclassified || staged.argv.size != Size::Unclassified)
    {
        let _ = writeln!(
            err,
            "ae: --role/--size not recorded: this spawn opens no assignment."
        );
    }
    // The moment of choice: say once if the seat has no exit off the account
    // it runs on — a `profile@client` spawn's own, not the profile's default.
    // The spawn goes on either way, so this line is best effort too.
    if let Some(line) = cover_warning(
        &staged.session,
        &staged.argv.profile,
        staged.argv.client.is_some().then_some(&staged.command),
    ) {
        let _ = writeln!(err, "{line}");
    }
    let (pane, _spelling, held) = match start_spawned_pane(dir, &staged, caller, now, out, err) {
        Ok(pane) => pane,
        Err(why) => {
            writeln!(err, "{why}")?;
            settle(assignment.as_ref(), staged.removed.get(), err)?;
            return Ok(EXIT_FAILED);
        }
    };
    let StagedSeat {
        slot,
        session: facts,
        argv: parsed,
        tool,
        command,
        ..
    } = &staged;
    let tool = *tool;
    // The brief the new agent is handed.
    let brief = if parsed.prompt.is_empty() {
        format!(
            "You were spawned into an ae workspace. Read {}/workspace.md for details.",
            dir.display()
        )
    } else if caller.is_empty() {
        // Check the binding here. A seat can itself be named `unverified`.
        format!(
            "A shell outside ae started this worker. The task below is your assignment. \
             You may do it within your own permissions. The sender proves no approval by the human.\n{}",
            parsed.prompt
        )
    } else if let Some(id) = assignment
        .as_ref()
        .filter(|assignment| assignment.journaled.is_some())
        .map(|assignment| assignment.id.as_str())
    {
        // The return command answers the journaled assignment, spelled by the
        // one chooser every ask and review footer uses.
        format!(
            "{} — When done, reply back via: {}",
            parsed.prompt,
            tracked::reply_footer_command(
                dir,
                &facts.session,
                &parsed.name,
                id,
                tracked::ASSIGN_REPLY_LABEL,
            )
        )
    } else {
        format!(
            "{} — When done, reply back via: {}/send \"{caller}\" \"<your reply>\"",
            parsed.prompt,
            dir.display()
        )
    };
    let brief = match &tree {
        Some(checkout) => format!("{}\n{brief}", checkout.line),
        None => brief,
    };
    // A pane no stamp names is one no retire can find: it is removed NOW, by
    // the kill that accepts the pane this spawn created, stamped or not.
    if let Err(refused) = stamp_pane(&facts.server, &pane, &parsed.name, slot, &parsed.profile) {
        let seat = staged.proven();
        let verdict = rollback(dir, facts, &seat, &pane, &parsed.name, false, err)?;
        let tail = rollback_tail(&verdict, &pane, &parsed.name, &facts.session);
        writeln!(
            err,
            "Error: '{}' pane {pane} could not be stamped ({refused}) {tail}",
            parsed.name
        )?;
        settle(assignment.as_ref(), verdict.seat_removed(), err)?;
        return Ok(EXIT_FAILED);
    }
    crate::session_launch::name_agent_window(&facts.server, &pane, &parsed.name);
    // A spawn makes a NEW window, and the pane border, menu and popup styles
    // live in the window table — so the window is stamped here rather than
    // waiting a watchdog cycle to be dressed.
    if let Some(look) = crate::session_launch::look_of(&facts.server, &facts.session) {
        crate::session_launch::stamp_window(&facts.server, &pane, &look);
    }
    facts.regenerate_manifest(dir);
    // Let the new pane's shell finish drawing its prompt before anything is
    // pasted into it.
    std::thread::sleep(SHELL_SETTLE);

    // Everything a launch command is made of — the context injection, the
    // session id, the create-vs-resume decision — is composed by `_run` IN the
    // pane, from this session's own state.
    if let Err(why) = crate::run::clear_slot(dir, slot) {
        let verdict = rollback(dir, facts, &staged.proven(), &pane, &parsed.name, true, err)?;
        let tail = rollback_tail(&verdict, &pane, &parsed.name, &facts.session);
        writeln!(
            err,
            "Error: '{}' could not claim slot {slot} ({why}) {tail}",
            parsed.name
        )?;
        settle(assignment.as_ref(), verdict.seat_removed(), err)?;
        return Ok(EXIT_FAILED);
    }
    // A slot being claimed again takes nothing from the seat that had it: a
    // retry record left by a PREVIOUS occupant would otherwise outlive it and
    // be weighed against this new seat's incarnation.
    //
    // AFTER the claim succeeded, never before: the arm above ROLLS BACK, and a
    // clear that failed leaves the previous occupant still holding the slot —
    // so removing its record first would destroy a brief that is still owed to
    // a seat that still exists.
    crate::brief_retry::remove(dir, slot);
    // Codex's workspace context rides `developer_instructions`; what is left for
    // the launch command is the seat's registration handshake, which travels
    // with the brief as the inline first message `_run` composes. That combined
    // turn is the BRIEF — the handshake rides under the brief marker, so the
    // task contract keeps the first line's authority (CORE).
    // The actor every brief marker names: the verified caller, or `unverified`
    // when no pane identity could be bound — never bare, because bare is the
    // human's signature.
    let actor = if caller.is_empty() {
        deliver::UNVERIFIED
    } else {
        caller
    };
    let initial = launch::initial_turn_with_brief(tool, dir, slot, actor, &brief);
    // Publish the recoverable text BEFORE anything can paste it.
    if !initial.is_empty() {
        let stored = deliver::store_body(dir, &format!("spawn-{slot}"), SPAWN_ACTION, &initial)
            .and_then(|_| crate::run::publish_prompt(dir, slot, &initial));
        if let Err(why) = stored {
            let verdict = rollback(dir, facts, &staged.proven(), &pane, &parsed.name, true, err)?;
            let tail = rollback_tail(&verdict, &pane, &parsed.name, &facts.session);
            writeln!(
                err,
                "Error: '{}' task body could not be stored ({why}) {tail}",
                parsed.name
            )?;
            settle(assignment.as_ref(), verdict.seat_removed(), err)?;
            return Ok(EXIT_FAILED);
        }
    }
    // The launch-turn branch: gate, verify against the B-held target, fold or
    // fall back. A refusal already ran its teardown; print its line and stop.
    let brief_rides_argv = match spawn_launch_turn_branch(
        dir,
        &staged,
        &held,
        &brief,
        actor,
        &pane,
        &parsed.name,
        out,
        err,
    )? {
        Err(failure) => {
            writeln!(err, "{}", failure.message)?;
            settle(assignment.as_ref(), staged.removed.get(), err)?;
            return Ok(EXIT_FAILED);
        }
        Ok(turned) => matches!(turned, BranchTurn::Folded(_full)),
    };
    // RESOLVED, never raw.
    let Some(core) = crate::shape::resolved_exe() else {
        let verdict = rollback(dir, facts, &staged.proven(), &pane, &parsed.name, true, err)?;
        let tail = rollback_tail(&verdict, &pane, &parsed.name, &facts.session);
        writeln!(err, "Error: the core could not name its own binary {tail}")?;
        settle(assignment.as_ref(), verdict.seat_removed(), err)?;
        return Ok(EXIT_FAILED);
    };
    // The pane command is pasted into a SHELL, which is the one delivery in ae
    // whose reader is meant to be a shell.
    let startup = crate::session_launch::Startup::before_exec(dir);
    let executable = crate::run::pane_head(&core);
    let mut line = crate::run::pane_line(&executable, dir, slot, Some(command.as_str()));
    if parsed.automatic {
        line.push_str(" --picked");
    }
    let _ = deliver::submit_shell_text(&facts.server, &pane, &line);
    // THE COMMIT: no rollback follows a dispatched launch, so this is the one
    // birth of this worker, whatever the tool and the brief go on to do. A lost
    // certificate is said and stops nothing; the `spawn` link shows the gap.
    let certificate = crate::birth::certificate_line(
        now,
        actor_of(caller),
        &crate::birth::Seat {
            name: &parsed.name,
            slot,
            session: &meta::session_id_in(dir),
            birth: &staged.launch_id,
        },
        &crate::birth::configured(command, tool, &parsed.profile),
    );
    // Journaled, then counted in the statistics store under the same journal
    // lock; a count that did not land never changes the spawn's outcome, and
    // this site says so in one line.
    match store::open(dir).append_event_counted(&certificate) {
        Err(why) => {
            let _ = writeln!(
                err,
                "ae: '{}' birth record not journaled ({why}); the spawn goes on.",
                parsed.name
            );
        }
        Ok(counted) => {
            if let Some(reason) = counted.reason() {
                let _ = writeln!(
                    err,
                    "ae: '{}' birth not counted in statistics yet ({reason}); ae app counts it from the journal.",
                    parsed.name
                );
            }
        }
    }
    let launched = executable
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default();
    crate::session_launch::wait_for_agent_start(&facts.server, &pane, tool, launched);
    // Preserve the post-exec lifecycle stamp separately from the pre-exec
    // capture floor, then start the detached capture.
    if tool.adapter().capture.is_needed() {
        let _ = meta::rewrite(
            dir,
            &format!("launch_time.{slot}"),
            Some(&crate::time::Timestamp::now().epoch().to_string()),
        );
        // The post-launch id capture, detached: it polls and scans for minutes,
        // so it cannot run inside the process the spawning agent waits on.
        capture::start(
            dir,
            &[capture::Target {
                slot: slot.clone(),
                tool,
                pane: pane.clone(),
            }],
        );
    }

    // BRIEF-DELIVERED, tracked apart from pane-created. The codex turn and
    // the folded turn are mutually exclusive: `initial` is non-empty only for
    // `RegisterSessionId`, which only codex declares, and codex is not a
    // UserTurn tool.
    let mut failure = if initial.is_empty() && !brief_rides_argv {
        deliver_brief(
            dir,
            facts,
            &pane,
            slot,
            (&parsed.name, &staged.launch_id, startup),
            &brief,
            actor,
            tool,
            err,
        )?
    } else {
        startup.wait_for_input(dir, &facts.server, &pane, slot, tool);
        None
    };
    let ended = startup
        .ended(dir, &facts.server, &pane, slot, tool)
        .then(|| crate::session_launch::startup_reason(&facts.server, &pane));
    if let Some(reason) = &ended {
        failure = Some(BriefRefusal {
            reason: format!("{} ended at its start: {reason}", tool.as_str()),
            recovery: BriefRecovery::Retire,
            blocker: None,
        });
    }
    if let Some(refusal) = failure {
        report_undelivered(
            &Undelivered {
                dir,
                name: &parsed.name,
                slot,
                pane: &pane,
                brief: &brief,
                actor,
                now,
            },
            &refusal,
            err,
        )?;
        record_spawn(dir, now, caller, staged.birth_of(), &parsed.prompt);
        if let Some(reason) = ended
            && crate::session_launch::watchdog_enabled_for_session(dir)
        {
            crate::watchdog_daemon::record_startup_alert(
                dir,
                &facts.session,
                (&parsed.name, slot),
                crate::watchdog_daemon::StartupAlert::Ended(&reason),
                err,
            );
        }
        let _ = store::open(dir).append_event(&tracked::event_line(&EventFields {
            ts: now,
            actor: actor_of(caller),
            action: SPAWN_FAILED_ACTION,
            target: &parsed.name,
            reference: "",
            actor_slot: "",
            actor_session: "",
            target_slot: "",
            target_session: "",
            actor_session_id: "",
            target_session_id: "",
            target_server: "",
            target_pane: "",
            target_session_uuid: "",
            caller_server: "",
            caller_pane: "",
            caller_session_uuid: "",
            identity_gap: "",
            summary: &format!("brief not delivered: {}", refusal.reason),
            body_file: "",
        }));
        // The outcome fact, stapled to this worker's birth. A lost fact is
        // said and changes nothing else about this spawn.
        let fact = crate::birth::fact_line(
            now,
            actor_of(caller),
            &crate::birth::Seat {
                name: &parsed.name,
                slot,
                session: &meta::session_id_in(dir),
                birth: &staged.launch_id,
            },
            crate::birth::FactKind::BriefFailed,
            None,
        );
        if let Err(why) = store::open(dir).append_event(&fact) {
            let _ = writeln!(
                err,
                "ae: '{}' could not journal worker-fact {} ({why}); the seat is kept.",
                parsed.name,
                crate::birth::FactKind::BriefFailed.word()
            );
        }
        return Ok(EXIT_FAILED);
    }
    record_spawn(dir, now, caller, staged.birth_of(), &parsed.prompt);
    // The seat is live and recorded. A failed stdout write cannot change its status.
    let _ = writeln!(out, "Spawned {} in pane {pane}", parsed.name);
    if let Some(checkout) = &tree {
        let _ = writeln!(out, "{}", checkout.line);
    }
    Ok(0)
}

/// A seat step A recorded and stamped, not yet backed by a pane.
struct StagedSeat {
    slot: String,
    session: Facts,
    argv: Parsed,
    tool: ToolKind,
    command: crate::config::ResolvedCommand,
    explicit: bool,
    /// The launch id this incarnation was born with, in the seat's own write.
    launch_id: String,
    /// Set once a cleanup PROVED this seat's rows removed: a successful
    /// [`release`] or a rollback that read [`RollbackVerdict::Done`].
    removed: std::cell::Cell<bool>,
}

impl StagedSeat {
    /// The name and birth id a `spawn` record carries.
    fn birth_of(&self) -> (&str, &str) {
        (&self.argv.name, &self.launch_id)
    }

    /// What a cleanup may remove: this incarnation, never a successor.
    fn proven(&self) -> ProvenSeat {
        ProvenSeat {
            slot: self.slot.clone(),
            launch_id: Some(self.launch_id.clone()),
        }
    }
}

/// What a spawn runs: the validated command and its one parse.
type Launchable = (
    crate::config::ResolvedCommand,
    crate::launch_cmd::SimpleCommand,
);

/// The bare profile's command, through the session's layered config, exactly
/// as a spawn always resolved it.
fn bare_command(facts: &Facts, parsed: &Parsed, home: Option<&Path>) -> Result<Launchable, String> {
    let cfg = match facts.identity() {
        Ok(cfg) => cfg,
        Err(why) => return Err(why.to_string()),
    };
    let command = match cfg.command(&parsed.profile, home) {
        Ok(command) => command,
        Err(why) => return Err(why.to_string()),
    };
    let Some(command) = command else {
        return Err(format!(
            "Error: profile '{}' not defined in [profiles] of {}",
            parsed.profile,
            facts
                .global
                .as_ref()
                .map_or_else(String::new, |path| path.display().to_string())
        ));
    };

    // THE SAME GRAMMAR AS A LAUNCH SEAT, before any effect. config.rs enforces the
    // one-simple-command lexer for the initial roster, and a profile selected at
    // spawn is held to the same one: a value like `bad = "touch m; tail -f
    // /dev/null"` is REFUSED rather than run.
    let lexed = match crate::launch_cmd::lex_simple_command(command.as_str()) {
        Ok(lexed) => lexed,
        Err(why) => {
            return Err(format!(
                "Error: profile '{}' refused — {why}. Nothing was spawned.",
                parsed.profile
            ));
        }
    };
    Ok((command, lexed))
}

/// A `profile@client` selection's command, or its refusal: the one gate
/// every new pair choice takes ([`crate::session_launch::approved_pair`]).
fn pair_command(
    facts: &Facts,
    parsed: &Parsed,
    label: &str,
    home: Option<&Path>,
) -> Result<crate::session_launch::ApprovedCommand, String> {
    crate::session_launch::approved_pair(
        facts.global.as_deref(),
        &parsed.name,
        &parsed.profile,
        label,
        home,
        "Nothing was spawned.",
        || {
            bare_command(facts, parsed, home)
                .ok()
                .map(|(cmd, _)| cmd.into_string())
        },
    )
}

/// [`record_spawned_seat_opening`] for a seat that opens no assignment.
#[cfg(test)]
fn record_spawned_seat(
    dir: &Path,
    tail: &[String],
    now: Timestamp,
    target: Option<&Path>,
    state_root: Option<&Path>,
    invoker_cwd: &Path,
) -> Result<StagedSeat, String> {
    record_spawned_seat_opening(
        dir,
        tail,
        now,
        (target, state_root, invoker_cwd),
        None,
        &mut None,
        &mut io::sink(),
    )
}

/// Step A: validate, record the seat and stamp the attempt — no pane yet.
/// A refusal is the `Err` for the inner to print.
/// `assignment`, when given, is journaled inside the seat write (see
/// [`crate::identity::add_seat_slot_core`]) and records its slot there.
#[cfg(test)]
fn record_spawned_seat_opening(
    dir: &Path,
    tail: &[String],
    now: Timestamp,
    destination: (Option<&Path>, Option<&Path>, &Path),
    assignment: Option<&mut Assignment>,
    tree: &mut Option<worktree::Tree>,
    err: &mut impl Write,
) -> Result<StagedSeat, String> {
    stage(
        dir,
        &mut parse(tail)?,
        now,
        destination,
        assignment,
        tree,
        (&mut io::sink(), err),
    )?
    .ok_or_else(|| "preview".to_owned())
}

#[allow(
    clippy::too_many_lines,
    reason = "step A owns the frozen order through the stamp"
)]
fn stage(
    dir: &Path,
    parsed: &mut Parsed,
    now: Timestamp,
    (target, state_root, invoker_cwd): (Option<&Path>, Option<&Path>, &Path),
    mut assignment: Option<&mut Assignment>,
    tree: &mut Option<worktree::Tree>,
    (out, err): (&mut impl Write, &mut impl Write),
) -> Result<Option<StagedSeat>, String> {
    // `--dir` rides the same typed target as the seam: one explicit-target
    // path, one set of refusals (absence, containment, mode), whichever way the
    // target arrived. The seam, when given, is the caller's and wins.
    let target = target.or_else(|| parsed.dir.as_deref().map(Path::new));
    // THE PEER BOUNDARY.
    check_agent_name(&parsed.name)?;
    // Previews and worktrees reject a taken name first. The locked write rechecks it.
    let snapshot = (parsed.preview || parsed.worktree.is_some())
        .then(|| crate::session::read_meta(dir))
        .transpose()
        .map_err(|why| why.to_string())?;
    if let Some(meta) = &snapshot
        && meta.roster().iter().any(|entry| entry.name == parsed.name)
    {
        return Err(format!(
            "Error: '{}' already holds a seat — under v2 the name IS the identity.",
            parsed.name
        ));
    }
    // A refused quota scope stops the ordinary spawn before its first meta read.
    let choice = if parsed.automatic {
        let choice = pick::choose(dir, parsed, now)?;
        choice.bind(&mut parsed.profile, &mut parsed.client)?;
        Some(choice)
    } else {
        None
    };
    if let Some(root) = state_root.filter(|_| !parsed.profile.contains(':')) {
        let global = crate::doors::config_file(crate::shape::current(), root);
        let local = crate::doors::local_config(invoker_cwd, Some(&global));
        if let Some(why) = crate::vendorblock::scope_refusal(
            root,
            &global,
            local.as_deref(),
            &parsed.profile,
            parsed.client.as_deref(),
            now.epoch(),
        ) {
            return Err(format!("Error: {why}"));
        }
    }
    meta::plan_spawn_target(target, state_root)?;
    let facts = match facts(dir) {
        Ok(facts) => facts,
        Err(why) => return Err(format!("Error: {why}")),
    };
    if !transport::session_exists(&facts.server, &facts.session) {
        return Err(format!("Error: session '{}' not running", facts.session));
    }
    let home = crate::doors::home();
    let mut account = None;
    let mut conflict = None;
    let (command, lexed) = if parsed.profile.contains(':') {
        if parsed.client.is_some() {
            return Err("global config: use CLIENT:MODEL without @".into());
        }
        let bytes = meta::read_bytes(dir).map_err(|why| why.to_string())?;
        let global = meta::sole_value(&bytes, "config")
            .and_then(|row| std::str::from_utf8(row).ok())
            .map(Path::new);
        let admitted = crate::run::composed::admit(&parsed.profile, global, home.as_deref())?;
        let request = admitted.request;
        request.word().clone_into(&mut parsed.profile);
        parsed.client = request.client().map(str::to_owned);
        if let (Some(root), Some(label)) = (state_root, parsed.client.as_deref()) {
            let scope = crate::vendorblock::Scope::new(label, request.tool(), None);
            if let Some(block) = crate::vendorblock::block(root, &scope, now.epoch()) {
                return Err(block.refusal());
            }
        }
        account = Some(admitted.store);
        let command = request.interactive().clone();
        let lexed = crate::launch_cmd::lex_simple_command(command.as_str())
            .map_err(|why| why.to_string())?;
        (command, lexed)
    } else {
        match parsed.client.as_deref() {
            None => bare_command(&facts, parsed, home.as_deref())?,
            Some(label) => {
                let (launch, refusal) = pair_command(&facts, parsed, label, home.as_deref())?;
                conflict = refusal;
                launch
            }
        }
    };
    // Tool and binary come from the one validated parse.
    let tool = lexed.tool();
    // Before any seat exists: a tier on another client is refused, never
    // dropped and never passed on.
    if let Some(why) = parsed
        .tier
        .and_then(|(_, flag)| tier_tool_refusal(flag, &parsed.profile, tool))
    {
        return Err(why);
    }
    let mut planned = None;
    if let Some(form) = &parsed.slim {
        let global = facts.global.as_deref().unwrap_or_else(|| Path::new(""));
        crate::features::require(global, crate::features::Feature::Slim)?;
        let lookup = pick::lookup(parsed.automatic);
        let store = crate::run::composed::account(&command, tool, &lookup);
        if tool.adapter().launch.slim == crate::tool::SlimSpec::Codex {
            planned = worktree::plan(snapshot.as_ref(), parsed, state_root, true)?;
        }
        let destination = match &planned {
            Some(plan) => crate::run::slim::Destination::Checkout {
                path: Path::new(&plan.path),
                main: Path::new(&plan.main),
                commit: &plan.commit,
            },
            None => target.unwrap_or_else(|| Path::new(&facts.work_dir)).into(),
        };
        let resolution = crate::launch_cmd::config_home_resolution(&command, tool, &lookup);
        crate::run::slim::admit(
            &lexed,
            form,
            store.as_ref(),
            destination,
            crate::run::slim::account_path(&resolution.base),
            "",
        )?;
        crate::run::slim::rules()?;
    }
    // Only read-only planning may precede admission. Add the exact commit we judged.
    if planned.is_none() {
        planned = worktree::plan(snapshot.as_ref(), parsed, state_root, false)?;
    }
    if let Some(reason) = conflict {
        let session = crate::words::shell_word(&facts.session);
        let name = crate::words::shell_word(&parsed.name);
        let prefix = format!("ae @{session} spawn {name} --using");
        return Err(reason.refusal(&prefix, "") + "\nNothing was spawned.");
    }
    if let Some(choice) = &choice {
        choice.confirm(dir, parsed, &command, &lexed, now)?;
        writeln!(out, "{}", choice.line).map_err(|why| why.to_string())?;
        if parsed.preview {
            return Ok(None);
        }
    }
    *tree = planned
        .map(|plan| worktree::create(plan, err))
        .transpose()?;
    let target = tree.as_ref().map(|tree| Path::new(&tree.path)).or(target);
    let binary = lexed.binary.clone();
    let session_id = if launch::takes_launch_session_id(tool) {
        launch::generate_uuid()
    } else {
        launch::PENDING.to_owned()
    };
    // Identity v2: the SEAT is the core's to allocate and write — the name
    // grammar, uniqueness and the lowest free index are decided under one hold
    // of the meta lock, BEFORE the pane exists, so the roster is never racy.
    let sid = (account.is_some() || session_id != launch::PENDING).then_some(session_id.as_str());
    // The target the seat records: none on the shipped path, the typed
    // explicit spelling through the seam.
    let spec = match target {
        Some(spelled) => crate::identity::TargetSpec::Explicit {
            target: spelled,
            state_root,
            invoker_cwd,
        },
        None => crate::identity::TargetSpec::None,
    };
    // The launch id guards observed-model writes for every seat. Capture tools
    // also use it to distinguish their own stores, but marker injection stays
    // gated by the adapter capability. It is BORN in the seat's own write, so
    // no seat is ever observable without the incarnation a cleanup proves.
    let launch_id = crate::session_launch::launch_token(tool, None);
    let new_seat = crate::identity::NewSeat {
        name: &parsed.name,
        profile: &parsed.profile,
        client: parsed.client.as_deref(),
        binary: &binary,
        sid,
        launch_id: Some(&launch_id),
        tier: parsed.tier.map(|(tier, _)| tier),
        slim: parsed.slim.as_ref(),
    };
    // The assignment's opening is journaled inside the seat write, before the
    // roster row is published: nothing that reads the roster can see this seat
    // without it.
    let mut journal_opening = |slot: &str, locked: &str, journal: &crate::store::EventsHold| {
        let Some(assignment) = assignment.as_deref_mut() else {
            return Ok(());
        };
        // The asker must still hold its seat, as the same incarnation, in the
        // meta this write holds: a retire (or a retire plus re-spawn under the
        // same name) between the caller check and this lock would otherwise
        // open a request from a seat that no longer exists.
        let held = Meta::parse(locked);
        let holds = held
            .roster()
            .iter()
            .any(|entry| entry.slot == assignment.asker_slot)
            && held.launch_id(&assignment.asker_slot) == assignment.asker_seat.as_deref();
        if !holds {
            return Err(format!(
                "the spawning seat {} no longer holds its seat (retired or replaced since the spawn began); nothing was spawned.",
                assignment.asker_slot
            ));
        }
        let line = assignment_line(
            dir,
            assignment,
            &parsed.name,
            slot,
            &launch_id,
            &parsed.prompt,
            now,
        );
        journal.append_event(&line).map_err(|why| {
            format!(
                "the assignment {} could not be journaled ({why}); nothing was spawned.",
                assignment.id
            )
        })?;
        assignment.journaled = Some(slot.to_owned());
        Ok(())
    };
    let slot = match crate::identity::add_seat_slot_core(
        dir,
        &new_seat,
        spec,
        account.as_ref().map(|store| (store, now.epoch())),
        choice.as_ref().and_then(|winner| winner.store.as_ref()),
        Some(&mut journal_opening),
    ) {
        Ok(slot) => slot,
        Err(refusal) => {
            // A refused seat write published no row unless its publish landed
            // unsynced: only then can a journaled opening still name a seat.
            if let Some(assignment) = assignment.as_deref_mut() {
                assignment.removed = !refusal.row_may_exist;
            }
            return Err(format!("Error: {}", refusal.why));
        }
    };
    let seat = ProvenSeat {
        slot: slot.clone(),
        launch_id: Some(launch_id.clone()),
    };
    // The capture lower bound is a BIRTH fact: publish it before the pane can
    // exec the tool. `launch_time` remains the post-exec lifecycle stamp.
    if account.is_none()
        && tool.adapter().capture.is_needed()
        && meta::rewrite(
            dir,
            &format!("capture_floor.{slot}"),
            Some(&now.epoch().to_string()),
        )
        .is_err()
    {
        let removed = crate::identity::remove_proven_slot(dir, &parsed.name, &seat, || {}).is_ok();
        if let Some(assignment) = assignment.as_deref_mut() {
            assignment.removed = removed;
        }
        return Err(format!(
            "Error: '{}' capture floor could not be recorded — nothing was spawned.",
            parsed.name
        ));
    }

    // THE LAUNCH-ATTEMPT STAMP, before the window this spawn is about to
    // create. A spawn is an ae launch into a tmux server exactly as a resume
    // is, so it owes the same evidence — see [`crate::store::LAUNCH_ATTEMPT`].
    // CHECKED: an unrecorded attempt would make a later reboot proof read this
    // session as untouched since the boot, so nothing is spawned instead.
    if let Err(why) = crate::store::open(dir).stamp_launch_attempt(now.epoch()) {
        let removed = crate::identity::remove_proven_slot(dir, &parsed.name, &seat, || {}).is_ok();
        if let Some(assignment) = assignment {
            assignment.removed = removed;
        }
        return Err(format!(
            "Error: '{}' launch attempt could not be recorded ({why}) — nothing was spawned.",
            parsed.name
        ));
    }
    let explicit = target.is_some();
    Ok(Some(StagedSeat {
        slot,
        session: facts,
        argv: parsed.clone(),
        tool,
        command,
        explicit,
        launch_id,
        removed: std::cell::Cell::new(false),
    }))
}

/// The retained-seat tail of a JIT refusal that kept its rows for repair.
fn retained_for_repair(name: &str) -> String {
    format!("seat '{name}' retained; repair the session meta first, then retire the seat.")
}

/// Release the seat step A staged — its incarnation, never a successor that a
/// concurrent retire plus re-spawn landed under the name.
fn release(dir: &Path, staged: &StagedSeat) -> Result<String, String> {
    let name = &staged.argv.name;
    crate::identity::remove_proven_slot(dir, name, &staged.proven(), || {})
        .inspect(|_| staged.removed.set(true))
        .map_err(|refusal| match refusal {
            RemovalRefusal::Refused(why) => why,
            RemovalRefusal::Moved { .. } | RemovalRefusal::Replaced { .. } => {
                format!("a new seat holds '{name}' now and was left untouched")
            }
        })
}

fn cleanup_outcome(released: &str, cleanup: &Result<String, String>) -> String {
    match cleanup {
        Ok(_) => released.to_owned(),
        Err(why) => format!(
            "Seat cleanup failed ({why}); the outcome is uncertain — inspect or repair the session meta before retrying or retiring."
        ),
    }
}

/// Whether the launch turn rides argv (fold) or today's paste path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FoldGate {
    Attempt,
    Skip,
}

pub(crate) fn fold_gate(raw_empty: bool, channel: crate::tool::ContextChannel) -> FoldGate {
    match (raw_empty, channel) {
        (false, crate::tool::ContextChannel::UserTurn { .. }) => FoldGate::Attempt,
        _ => FoldGate::Skip,
    }
}

/// What the branch decided: a folded argv turn, or today's paste path.
#[derive(Debug)]
pub(crate) enum BranchTurn {
    Folded(String),
    PasteFallback,
}

/// A refused branch: which teardown ran, and the line the caller prints.
#[derive(Debug)]
pub(crate) struct CtxFailure {
    pub(crate) mode: RollbackMode,
    pub(crate) message: String,
}

fn branch_failure(mode: RollbackMode, name: &str, slot: &str, why: &str) -> CtxFailure {
    CtxFailure {
        mode,
        message: format!("spawn of '{name}' ({slot}) refused: {why}"),
    }
}

/// Preserve refusals share one tail: the seat stays; repair the session
/// meta before retiring it. Read and raw failures use this ctor.
fn preserve_failure(name: &str, slot: &str, why: &str) -> CtxFailure {
    let head = why.strip_suffix('.').unwrap_or(why);
    let tail =
        format!("{head}. The seat is retained; repair the session meta first, before retiring it.");
    branch_failure(RollbackMode::Preserve, name, slot, &tail)
}

/// Which teardown a refusal ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RollbackMode {
    Full,
    Preserve,
}

/// The preserve refusal's pane clause: what the teardown could not remove.
/// Nothing on a clean kill or an unwritable err.
fn preserve_clause(
    outcome: Option<&watchdog_glue::KillOutcome>,
    pane: &str,
    name: &str,
    session: &str,
) -> Option<String> {
    let outcome = outcome?;
    watchdog_glue::refusal_short(outcome, session, Some(name))
        .map(|short| format!(" The pane {pane} could not be removed ({short})."))
}

fn preserve_teardown(
    dir: &Path,
    staged: &StagedSeat,
    pane: &str,
    err: &mut impl Write,
) -> Option<watchdog_glue::KillOutcome> {
    let drop = || drop_launch_artifacts(dir, &staged.slot);
    let _ = crate::identity::clean_proven_slot(dir, &staged.argv.name, &staged.proven(), drop);
    let server = &staged.session.server;
    let session = &staged.session.session;
    watchdog_glue::kill_owned_pane(server, pane, session, Some(&staged.argv.name), err).ok()
}

/// One snapshot: fresh dir + provenance + launch id, or a worded failure.
struct BranchPrep {
    dir: PathBuf,
    provenance: meta::SeatProvenance,
    launch_id: String,
}

fn derive_branch_prep(
    dir: &Path,
    staged: &StagedSeat,
    held: &meta::SeatTarget,
) -> Result<BranchPrep, CtxFailure> {
    let slot = &staged.slot;
    let name = &staged.argv.name;
    let bytes =
        meta::read_bytes(dir).map_err(|why| preserve_failure(name, slot, &why.to_string()))?;
    let work_dir_row =
        meta::raw_seat_work_dir(&bytes, slot).map_err(|why| preserve_failure(name, slot, &why))?;
    let parsed = Meta::parse(&String::from_utf8_lossy(&bytes));
    let (fresh, provenance) = if work_dir_row.is_some() {
        let start = meta::checked_explicit_pane_start_dir(&parsed, slot)
            .map_err(|why| branch_failure(RollbackMode::Full, name, slot, &why))?;
        (PathBuf::from(start), meta::SeatProvenance::Explicit)
    } else {
        let spelling = row(&bytes, "work_dir");
        meta::checked_pane_start_dir(&parsed, slot, &spelling, held.canonical.clone())
            .map_err(|why| branch_failure(RollbackMode::Full, name, slot, &why))?;
        (held.canonical.clone(), meta::SeatProvenance::Inherited)
    };
    let launch_id = meta::sole_value(&bytes, &format!("launch_id.{slot}"))
        .map(|value| String::from_utf8_lossy(value).into_owned())
        .unwrap_or_default();
    let prep = BranchPrep {
        dir: fresh,
        provenance,
        launch_id,
    };
    if prep.dir != held.canonical || prep.provenance != held.provenance {
        let why = format!(
            "seat target changed since staging (was {:?} {}, now {:?} {})",
            held.provenance,
            held.canonical.display(),
            prep.provenance,
            prep.dir.display()
        );
        return Err(branch_failure(RollbackMode::Full, name, slot, &why));
    }
    Ok(prep)
}

fn compose_folded_full(
    dir: &Path,
    staged: &StagedSeat,
    prep: &BranchPrep,
    brief: &str,
    actor: &str,
) -> (String, String) {
    let local = crate::config::local_overlay(dir, &staged.session.origin);
    let config_files =
        crate::config::ctx_config_files(staged.session.global.as_deref(), local.as_deref());
    let ctx = crate::render::seat_context_document(
        dir,
        &staged.session.session,
        &prep.dir.to_string_lossy(),
        &staged.slot,
        &config_files,
        prep.provenance,
    );
    let framed = crate::provenance::first_line(&crate::provenance::brief(actor), brief);
    let full = launch::user_turn_text(
        &ctx,
        staged.tool.adapter().launch_marker,
        &prep.launch_id,
        &staged.slot,
        Some(&framed),
    );
    (framed, full)
}

fn store_brief_or_fallback(
    dir: &Path,
    staged: &StagedSeat,
    pane: &str,
    framed: &str,
    full: String,
    err: &mut impl Write,
) -> io::Result<Result<BranchTurn, CtxFailure>> {
    if launch::folded_turn_fits(&full) {
        let reference = format!("spawn-{}", staged.slot);
        let stored = deliver::store_body(dir, &reference, SPAWN_ACTION, framed)
            .and_then(|_| crate::run::publish_prompt(dir, &staged.slot, framed));
        if let Err(why) = stored {
            let verdict = rollback(
                dir,
                &staged.session,
                &staged.proven(),
                pane,
                &staged.argv.name,
                true,
                err,
            )?;
            staged.removed.set(verdict.seat_removed());
            let tail = rollback_tail(&verdict, pane, &staged.argv.name, &staged.session.session);
            return Ok(Err(CtxFailure {
                mode: RollbackMode::Full,
                message: format!(
                    "Error: '{}' task body could not be stored ({why}) {tail}",
                    staged.argv.name
                ),
            }));
        }
        Ok(Ok(BranchTurn::Folded(full)))
    } else {
        // Best effort: the pane is open and its launch command is still owed,
        // so a stderr that refuses the line must not end the spawn here.
        let _ = writeln!(
            err,
            "ae: spawn '{}': folded launch turn {} bytes exceeds {} — briefing by paste instead.",
            staged.argv.name,
            launch::quoted_turn_len(&full),
            launch::MAX_FOLDED_TURN_BYTES
        );
        Ok(Ok(BranchTurn::PasteFallback))
    }
}

#[allow(clippy::too_many_arguments, reason = "B step owns 9 launch inputs")]
/// The spawn launch-turn branch: verify the snapshot against the B-held
/// target, then gate, fold or fall back. Owns dispatch and teardown; the
/// caller prints the line.
fn spawn_launch_turn_branch(
    dir: &Path,
    staged: &StagedSeat,
    held: &meta::SeatTarget,
    brief: &str,
    actor: &str,
    pane: &str,
    name: &str,
    _out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Result<BranchTurn, CtxFailure>> {
    // The gate is pure and may be computed early, but it must never bypass
    // validation: the one snapshot (read, raw row, provenance, launch id)
    // derives BEFORE any Skip return, so a Skip over a mutated snapshot
    // still refuses, with its teardown, instead of pasting over the drift.
    let gate = fold_gate(
        staged.argv.prompt.is_empty(),
        staged.tool.adapter().launch.context,
    );
    let prep = match derive_branch_prep(dir, staged, held) {
        Ok(prep) => prep,
        Err(mut failure) => {
            if failure.mode == RollbackMode::Full {
                let verdict = rollback(
                    dir,
                    &staged.session,
                    &staged.proven(),
                    pane,
                    name,
                    true,
                    err,
                )?;
                staged.removed.set(verdict.seat_removed());
                if !verdict.seat_removed() {
                    let tail = rollback_tail(&verdict, pane, name, &staged.session.session);
                    failure.message.push(' ');
                    failure.message.push_str(&tail);
                }
            } else {
                let outcome = preserve_teardown(dir, staged, pane, err);
                if let Some(clause) =
                    preserve_clause(outcome.as_ref(), pane, name, &staged.session.session)
                {
                    failure.message.push_str(&clause);
                }
            }
            return Ok(Err(failure));
        }
    };
    if gate == FoldGate::Skip {
        return Ok(Ok(BranchTurn::PasteFallback));
    }
    let (framed, full) = compose_folded_full(dir, staged, &prep, brief, actor);
    store_brief_or_fallback(dir, staged, pane, &framed, full, err)
}

fn prepare_spawn_target(
    dir: &Path,
    staged: &StagedSeat,
) -> Result<(String, String, meta::SeatTarget), String> {
    let name = &staged.argv.name;
    let kept = retained_for_repair(name);
    let bytes =
        meta::read_bytes(dir).map_err(|why| format!("cannot read the meta: {why} — {kept}"))?;
    let row_state =
        meta::raw_seat_work_dir(&bytes, &staged.slot).map_err(|why| format!("{why} — {kept}"))?;
    if row_state.is_some() {
        let cleanup = release(dir, staged);
        return Err(format!(
            "a work_dir.{} row appeared after staging; the staged inherited target no longer holds. {}",
            staged.slot,
            cleanup_outcome(
                "The staged seat was released; remove the unexpected row and spawn again.",
                &cleanup
            )
        ));
    }
    let spelling = row(&bytes, "work_dir");
    let canonical = crate::doors::canonical_strict_dir(Path::new(&spelling)).map_err(|error| {
        let stem = meta::inherited_dir_cause(&spelling, &error);
        let cleanup = release(dir, staged);
        format!(
            "{stem}. {}",
            cleanup_outcome(
                "The staged seat was released; restore the directory, then spawn again.",
                &cleanup
            )
        )
    })?;
    let held = meta::select_seat_target(None, canonical);
    Ok((spelling.clone(), spelling, held))
}

/// Step B: prove the staged seat's start directory and open its pane.
/// Only the JIT and the window creation live here; the inner owns the tail.
/// Unreadable meta and byte-gate refusals preserve exact bytes and name the
/// retained seat; parsed-path failures clean up, surfacing a failed cleanup.
fn start_spawned_pane(
    dir: &Path,
    staged: &StagedSeat,
    _caller: &str,
    _now: Timestamp,
    _out: &mut impl Write,
    _err: &mut impl Write,
) -> Result<(String, String, meta::SeatTarget), String> {
    // Hostile/read preserve: unreadable meta and byte-gate refusals return
    // before cleanup; parsed-path failures clean, surfacing a failed cleanup.
    let (start_dir, spelling, held) = if staged.explicit {
        let bytes = match meta::read_bytes(dir) {
            Ok(bytes) => bytes,
            Err(why) => {
                return Err(format!(
                    "cannot read the meta: {why} — {}",
                    retained_for_repair(&staged.argv.name)
                ));
            }
        };
        if let Err(why) = meta::raw_seat_work_dir(&bytes, &staged.slot) {
            return Err(format!(
                "{why} — {}",
                retained_for_repair(&staged.argv.name)
            ));
        }
        let parsed = Meta::parse(&String::from_utf8_lossy(&bytes));
        match meta::checked_explicit_pane_start_dir(&parsed, &staged.slot) {
            Ok(start) => {
                let held = meta::SeatTarget {
                    canonical: PathBuf::from(start.as_str()),
                    provenance: meta::SeatProvenance::Explicit,
                };
                (start.clone(), start, held)
            }
            Err(jit) => {
                let cleanup = release(dir, staged);
                return Err(format!(
                    "{jit} {}",
                    cleanup_outcome(
                        "The staged seat was released; restore the recorded target, then spawn again.",
                        &cleanup
                    )
                ));
            }
        }
    } else {
        prepare_spawn_target(dir, staged)?
    };
    // New window per spawned agent: the main window keeps the lead layout
    // untouched and N parallel workers stay usable.
    let Some(pane) =
        transport::new_window(&staged.session.server, &staged.session.session, &start_dir)
    else {
        let cleanup = release(dir, staged);
        return Err(format!(
            "Error: could not create a pane for '{}'. {}",
            staged.argv.name,
            cleanup_outcome("The staged seat was released; spawn again.", &cleanup)
        ));
    };
    Ok((pane, spelling, held))
}

/// Record the seat a live pane opened, whether its first brief landed or not,
/// linked to its birth so a lost certificate reads apart from a legacy spawn.
fn record_spawn(
    dir: &Path,
    now: Timestamp,
    caller: &str,
    (name, birth): (&str, &str),
    prompt: &str,
) {
    let fields = EventFields {
        ts: now,
        actor: actor_of(caller),
        action: SPAWN_ACTION,
        target: name,
        reference: "",
        actor_slot: "",
        actor_session: "",
        target_slot: "",
        target_session: "",
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: "",
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: prompt,
        body_file: "",
    };
    let line = tracked::event_line_with(&fields, "", &[("birth", birth)]);
    // Counted like the certificate, silently: the journal stays authoritative.
    let _ = store::open(dir).append_event_counted(&line);
}

/// The event's actor: the caller's stamp, or the human.
fn actor_of(caller: &str) -> &str {
    if caller.is_empty() { "human" } else { caller }
}

/// Label the pane. Its new window is named separately, so this function stays
/// correct if pane stamping is ever reused for a split. `Err` names the
/// IDENTITY stamps tmux refused: every lookup, kill and route matches on them,
/// while the title, label and profile are display only.
fn stamp_pane(
    server: &ServerId,
    pane: &str,
    name: &str,
    slot: &str,
    profile: &str,
) -> Result<(), String> {
    let _ = transport::set_pane_title(server, pane, &format!("ae:{name}"));
    // The IDENTITY, verbatim; the label beside it is the same name as DRAWN,
    // with everything a drawer would read as a style taken out.
    let agent = transport::publish_option(
        server,
        crate::tmux::OptionScope::Pane,
        pane,
        "@ae_agent",
        name,
    );
    let _ = transport::publish_option(
        server,
        crate::tmux::OptionScope::Pane,
        pane,
        crate::theme::AGENT_LABEL_OPTION,
        &crate::theme::agent_label(name),
    );
    let routed = transport::publish_option(
        server,
        crate::tmux::OptionScope::Pane,
        pane,
        "@ae_slot",
        slot,
    );
    let _ = transport::publish_option(
        server,
        crate::tmux::OptionScope::Pane,
        pane,
        crate::theme::PROFILE_OPTION,
        // SANITISED at the sink: a profile name comes back off a hand-editable
        // meta, and the drawer reads `#[…]` out of an option value, so a
        // profile carrying one would restyle the pane border it names.
        &crate::theme::bar_text(profile, crate::theme::PROFILE_WIDTH),
    );
    let refused: Vec<&str> = [("@ae_agent", agent), ("@ae_slot", routed)]
        .iter()
        .filter(|(_, stamped)| !stamped)
        .map(|(option, _)| *option)
        .collect();
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused.join(", "))
    }
}

/// A brief that did not land, and the recovery its failure kind has.
struct BriefRefusal {
    reason: String,
    recovery: BriefRecovery,
    /// What the pane showed when the brief was refused: a named dialog, a
    /// vendor dialog only the human answers, or a quoted question. It
    /// qualifies any send advice: a send does not wait for a composed box, so
    /// it would land in the dialog.
    blocker: Option<deliver::PaneBlocker>,
}

/// What a failed brief's recovery is, per failure kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BriefRecovery {
    /// The seat looks like a live agent that did not take the brief: re-send.
    Resend,
    /// The agent is PROVEN gone (its pane is a shell): a `send` would be
    /// refused by the dead-pane guard; retire and spawn again.
    Retire,
    /// The pane was NOT proven live or dead. Ordinary delivery fails OPEN on
    /// an unproven pane, so a send could execute the brief in a shell: do NOT
    /// send, inspect the seat first.
    Inspect,
    /// The brief may already be staged or submitted. Inspect without retrying.
    InspectKept,
    /// The seat this spawn created is no longer current: no retry is armed.
    Superseded,
}

/// The brief refusal a dead seat gets, quoted by the reason and the recovery.
const BRIEF_REFUSED_DEAD: &str = "brief REFUSED — the pane is a shell, not a running agent (it died before or during delivery); NOTHING was pasted";

/// Never give this advice after a failed liveness check.
const CHECK_BRIEF: &str = "Look at the pane. If the agent already received the order, do nothing. If the live agent's box holds only the exact unsent order or its verified notice, press Enter there. If that box is empty and you confirm the order never arrived, send it once by hand from the preserved file.";

/// The reason and recovery of a brief refused before its paste because its
/// pane was not proven a live agent (`DeadPane`, `Obscured`, `Unproven`): a
/// proven death retires the seat, an unproven or obscured pane is inspected.
/// A body is named only when the failure carries one.
fn liveness_refusal(failure: &deliver::Failure) -> (String, BriefRecovery) {
    let body = match failure.body_file() {
        "" => String::new(),
        body_file => format!(". Body preserved at {body_file}"),
    };
    match failure {
        deliver::Failure::DeadPane => (BRIEF_REFUSED_DEAD.to_owned(), BriefRecovery::Retire),
        deliver::Failure::Obscured => (
            format!(
                "brief REFUSED — the pane's foreground is a process the process table does not show, so it could not be proven a live agent; NOTHING was pasted{body}"
            ),
            BriefRecovery::Inspect,
        ),
        _ => (
            format!(
                "brief REFUSED — the pane could not be proven a live agent at delivery time; NOTHING was pasted{body}"
            ),
            BriefRecovery::Inspect,
        ),
    }
}

/// The recovery for a failure that PROVES NOTHING about the pane: re-observe
/// it through the one liveness owner and choose from that, so a send is never
/// advised on a guess. Ordinary delivery fails OPEN on an unproven pane, so a
/// `send` following a wrong guess can execute the brief in a shell.
fn unproved_recovery(facts: &Facts, dir: &Path, pane: &str, slot: &str) -> BriefRecovery {
    match deliver::observe_pane_liveness(&facts.server, dir, pane, slot) {
        deliver::PaneLiveness::Alive => BriefRecovery::Resend,
        deliver::PaneLiveness::Dead => BriefRecovery::Retire,
        deliver::PaneLiveness::Unproven | deliver::PaneLiveness::Obscured => BriefRecovery::Inspect,
    }
}

/// How many polls one brief readiness chunk takes while `auto_trust` may
/// answer a trust block between chunks.
const TRUST_CHUNK_POLLS: u32 = 4;

/// The brief's readiness wait, [`BRIEF_READY_POLLS`] in all. With `auto_trust`
/// on it runs in chunks, and a measured trust block drawn for this seat between
/// them is answered inside the wait, until an answer is tried that is not a
/// "not yet". A tool whose process we watch gets a liveness check between
/// chunks even when trust is off.
fn brief_ready(
    dir: &Path,
    server: &ServerId,
    pane: &str,
    slot: &str,
    (kind, gate, startup): (ToolKind, deliver::VoiceGate, crate::session_launch::Startup),
    err: &mut impl Write,
) -> bool {
    let input = kind.adapter().input;
    let mut trying = crate::autotrust::on(dir);
    // An unmodelled pane seeds the comparison once per chunk. Count only
    // the intervals, so extra liveness checks cost no readiness time.
    let seed = u32::from(!input.model.is_modelled());
    let mut left = BRIEF_READY_POLLS - seed;
    while left > 0 {
        let chunk = if trying || input.wait_for_process {
            left.min(TRUST_CHUNK_POLLS)
        } else {
            left
        };
        if deliver::wait_input_ready(
            server,
            pane,
            (input.model, input.composed),
            gate,
            chunk + seed,
        ) {
            return true;
        }
        if startup.ended(dir, server, pane, slot, kind) {
            return false;
        }
        left -= chunk;
        trying = trying
            && crate::autotrust::in_wait(dir, server, slot, pane, err)
                == crate::autotrust::InWait::Again;
    }
    false
}

/// Deliver the brief by paste: every claude/opencode spawn, and the `UserTurn`
/// spawns the fold does not take (no prompt, or past the bound).
#[allow(
    clippy::too_many_arguments,
    reason = "one call site; every argument is a fact about it"
)]
fn deliver_brief(
    dir: &Path,
    facts: &Facts,
    pane: &str,
    slot: &str,
    (name, launch, startup): (&str, &str, crate::session_launch::Startup),
    brief: &str,
    actor: &str,
    kind: ToolKind,
    err: &mut impl Write,
) -> io::Result<Option<BriefRefusal>> {
    // The tool is the CONFIGURED one, not the pane's live command: a wrapper, an
    // interpreter or a `.exe` launcher makes the live command say something
    // else while the box on screen is still the tool's.
    let composed = kind.adapter().input.composed;
    // DO NOT paste into a state we could not confirm idle.
    let gate = deliver::VoiceGate::of(dir, slot, Some(kind));
    let mut progress = crate::session_launch::SeatWait::new(name, slot);
    let ready = || brief_ready(dir, &facts.server, pane, slot, (kind, gate, startup), err);
    if !progress.during(BRIEF_WAIT, ready) {
        // The refusal is decided; one more capture only says what the pane
        // shows now.
        let blocker = deliver::pane_blocker(&facts.server, pane, kind);
        return Ok(Some(BriefRefusal {
            reason: deliver::unready_reason(blocker.as_ref()),
            // Readiness never ran, or ran and never settled: it proves nothing
            // about liveness, so the recovery comes from a fresh observation.
            recovery: unproved_recovery(facts, dir, pane, slot),
            blocker,
        }));
    }
    let request = deliver::Request {
        dir,
        server: &facts.server,
        pane,
        logged_target: name,
        target_session: &facts.session,
        pane_slot: slot,
        own_session: &facts.session,
        action: SPAWN_ACTION,
        reference: &format!("spawn-{slot}"),
        actor,
        body: brief,
        shape: Shape::Launch,
        defer: deliver::DEFAULT_DEFER,
        composed,
    };
    // Bound to the incarnation this spawn CREATED, captured before readiness.
    let Some(guard) = tracked::admit_leg(&request, (slot, launch), err)? else {
        return Ok(Some(superseded(deliver::Stage::BeforeInput, "")));
    };
    let outcome = deliver::deliver_checked(&request, Some(&guard), false, err)?;
    let body_file = match &outcome {
        Ok(delivered) => delivered.body_file.clone(),
        Err(failure) => failure.body_file().to_owned(),
    };
    // What a submitted brief could be proven to have done, read before the
    // failure arm consumes the outcome.
    let unverified = outcome
        .as_ref()
        .ok()
        .and_then(|delivered| delivered.verification.unverifiable_marker());
    if let Err(failure) = outcome {
        // The lock-time refusal carries the dialog its own capture showed.
        let blocker = failure.blocker().map(deliver::PaneBlocker::Named);
        let (reason, recovery) = match &failure {
            // A pre-paste refusal did not stage anything, so it must not
            // borrow the submit uncertainty wording.
            deliver::Failure::NotComposed {
                blocker: Some(dialog),
                ..
            } => (
                format!(
                    "brief REFUSED — {dialog} was open in the pane when delivery reached it; NOTHING was pasted. Body preserved at {body_file}"
                ),
                BriefRecovery::Resend,
            ),
            deliver::Failure::NotComposed { blocker: None, .. } => (
                format!(
                    "brief REFUSED — the pane was not composed when delivery reached it; NOTHING was pasted. Body preserved at {body_file}"
                ),
                BriefRecovery::Resend,
            ),
            deliver::Failure::Unproven { .. }
            | deliver::Failure::Obscured
            | deliver::Failure::DeadPane => liveness_refusal(&failure),
            deliver::Failure::Refused { stage, .. } => {
                return Ok(Some(superseded(*stage, &body_file)));
            }
            deliver::Failure::Gone {
                stage, liveness, ..
            } => return Ok(Some(gone_refusal(*liveness, *stage, &body_file))),
            // Even a failed notice proof follows the paste. A failed paste
            // command cannot prove that the pane received nothing either.
            deliver::Failure::Unconfirmed { .. }
            | deliver::Failure::Paste { .. }
            | deliver::Failure::Unstaged { .. }
            | deliver::Failure::Held { .. }
            | deliver::Failure::Unproved { .. }
            | deliver::Failure::Steered { .. } => (
                format!("brief delivery UNCONFIRMED ({body_file}). {CHECK_BRIEF}"),
                BriefRecovery::InspectKept,
            ),
            // Only pre-paste failures may use liveness to decide a retry.
            deliver::Failure::Lock
            | deliver::Failure::Storage
            | deliver::Failure::NoticeRefused { .. }
            | deliver::Failure::Abandoned { .. } => (
                format!(
                    "brief delivery FAILED ({failure:?}) — the failure does not establish the pane's current liveness"
                ),
                unproved_recovery(facts, dir, pane, slot),
            ),
        };
        return Ok(Some(BriefRefusal {
            reason,
            recovery,
            blocker,
        }));
    }
    finish_brief(
        dir,
        facts,
        (pane, slot, kind),
        (brief, &body_file),
        (&guard, unverified, name),
        err,
    )
}

/// After a delivered brief: the linger Enter, then the last read of this
/// spawn, whatever the linger did and whether it held its lock. That read sends
/// nothing, and it can only turn a success into a refusal.
fn finish_brief(
    dir: &Path,
    facts: &Facts,
    (pane, slot, kind): (&str, &str, ToolKind),
    (brief, body_file): (&str, &str),
    (guard, unverified, name): (&tracked::AddressGuard<'_>, Option<&str>, &str),
    err: &mut impl Write,
) -> io::Result<Option<BriefRefusal>> {
    // A booting TUI can swallow the post-paste Enter, leaving the brief staged
    // in the input box.
    std::thread::sleep(LINGER_SETTLE);
    let lingered = linger_enter(
        dir,
        facts,
        (pane, slot, kind),
        (brief, body_file),
        guard,
        err,
    )?;
    if lingered.is_some() {
        return Ok(lingered);
    }
    if !guard.check_at(deliver::Stage::Entered, err)? {
        return Ok(Some(superseded(deliver::Stage::Entered, body_file)));
    }
    let refusal = late_refusal(
        deliver::observe_pane_liveness(&facts.server, dir, pane, slot),
        deliver::Stage::Entered,
        body_file,
    );
    // A submit ae cannot verify is a success only in so far as the agent is
    // alive: say so beside the `Spawned` line, never as a proof of receipt.
    if refusal.is_none()
        && let Some(marker) = unverified
    {
        writeln!(
            err,
            "ae: the brief for {name} was pasted and Enter was sent, but ae cannot verify that it was submitted ({marker}); look at the seat."
        )?;
    }
    Ok(refusal)
}

/// The refusal for a brief whose seat is not provably alive after its text
/// reached the pane; `None` for a live one.
fn late_refusal(
    liveness: deliver::PaneLiveness,
    stage: deliver::Stage,
    body_file: &str,
) -> Option<BriefRefusal> {
    (liveness != deliver::PaneLiveness::Alive).then(|| gone_refusal(liveness, stage, body_file))
}

/// [`late_refusal`]'s refusal, for a liveness that is not `Alive`.
fn gone_refusal(
    liveness: deliver::PaneLiveness,
    stage: deliver::Stage,
    body_file: &str,
) -> BriefRefusal {
    let (seen, recovery) = match liveness {
        deliver::PaneLiveness::Dead => (
            "the pane is a shell, not a running agent",
            BriefRecovery::Retire,
        ),
        deliver::PaneLiveness::Alive
        | deliver::PaneLiveness::Unproven
        | deliver::PaneLiveness::Obscured => (
            "the pane could not be proven a live agent",
            BriefRecovery::InspectKept,
        ),
    };
    let clause = stage.clause();
    BriefRefusal {
        reason: format!(
            "brief UNCERTAIN — {seen} after delivery reached it; {clause}. A shell in that pane may hold or have run part of the brief, so do not press Enter there and do not send. Body preserved at {body_file}"
        ),
        recovery,
        blocker: None,
    }
}

/// The Enter a staged brief gets after [`LINGER_SETTLE`]. It is a delivery
/// effect like any other: under the pane's send lock, taken without waiting,
/// after the address re-proof, and through a recording gate computed now and
/// read on the frame the brief's head is sought in.
fn linger_enter(
    dir: &Path,
    facts: &Facts,
    (pane, slot, kind): (&str, &str, ToolKind),
    (brief, body_file): (&str, &str),
    guard: &tracked::AddressGuard<'_>,
    err: &mut impl Write,
) -> io::Result<Option<BriefRefusal>> {
    let Some(_send) = deliver::lock_target(dir, pane, Duration::ZERO) else {
        writeln!(
            err,
            "ae: brief linger check skipped for pane {pane} — another delivery holds the target lock; no Enter was sent"
        )?;
        return Ok(None);
    };
    if !guard.check_at(deliver::Stage::Entered, err)? {
        return Ok(Some(superseded(deliver::Stage::Entered, body_file)));
    }
    let gate = deliver::VoiceGate::of(dir, slot, Some(kind));
    let head: String = brief.chars().take(LINGER_PREFIX).collect();
    let screen = transport::capture_pane(&facts.server, pane);
    let decision = screen.as_deref().map(|frame| linger(frame, &head, gate));
    let hold = match decision {
        Some(Linger::Leave) => return Ok(None),
        Some(Linger::Held(voice)) => Some(deliver::DeferHeld::of_voice(voice).halves().to_owned()),
        Some(Linger::Enter) | None => deliver::prompt_at_enter(Some(kind), screen.as_deref()),
    };
    if let Some(why) = hold {
        writeln!(
            err,
            "ae: brief linger Enter HELD for pane {pane} — {why}; no Enter was sent, so the brief is unconfirmed. Body preserved at {body_file}"
        )?;
    } else if screen.is_some() {
        let liveness = deliver::observe_pane_liveness(&facts.server, dir, pane, slot);
        if let Some(refusal) = late_refusal(liveness, deliver::Stage::Entered, body_file) {
            return Ok(Some(refusal));
        }
        let _ = transport::send_key(&facts.server, pane, crate::tmux::Key::Enter);
    }
    Ok(None)
}

/// What the linger read decides on one frame of the spawned pane.
#[derive(Debug, PartialEq, Eq)]
enum Linger {
    /// The brief's head is not in the frame's last rows: nothing to press.
    Leave,
    /// The head lingers and no dictation holds the pane: press Enter.
    Enter,
    /// The head lingers, and the recording gate holds the pane.
    Held(crate::harness_state::Dictation),
}

/// [`Linger`] for `screen`: the head among its last six rows, and the gate's
/// verdict on the SAME frame. Pure.
fn linger(screen: &str, head: &str, gate: deliver::VoiceGate) -> Linger {
    if !screen.lines().rev().take(6).any(|line| line.contains(head)) {
        return Linger::Leave;
    }
    gate.held_by(Some(screen))
        .map_or(Linger::Enter, Linger::Held)
}

/// The refusal for a brief whose created seat stopped being current.
fn superseded(stage: deliver::Stage, body_file: &str) -> BriefRefusal {
    BriefRefusal {
        reason: format!(
            "brief REFUSED — the seat this spawn created is no longer current; {}. Body preserved at {body_file}",
            stage.clause()
        ),
        recovery: BriefRecovery::Superseded,
        blocker: None,
    }
}

/// One undelivered brief, and everything its record would need.
struct Undelivered<'a> {
    dir: &'a Path,
    name: &'a str,
    slot: &'a str,
    pane: &'a str,
    brief: &'a str,
    actor: &'a str,
    now: Timestamp,
}

/// Record the brief for a later retry, when a retry could ever work.
///
/// A PROVEN-DEAD seat gets none: its pane is a shell, so the retry's liveness
/// gate could never pass, and a record there would buy nothing but a give-up
/// half an hour later. The two live-ish recoveries get one, because the gate
/// decides fail-closed at delivery time and an unproven pane may well be fine.
///
/// Returns the refusal when a record was NOT written, so the advice can say the
/// true thing in every case rather than promising a retry nobody will make.
fn record_for_retry(undelivered: &Undelivered<'_>, recovery: BriefRecovery) -> Option<String> {
    if recovery == BriefRecovery::Retire {
        return Some("the seat is gone".to_owned());
    }
    // A record would read the CURRENT launch and hand this brief to a successor.
    if recovery == BriefRecovery::Superseded {
        return Some("its seat is no longer the one this spawn created".to_owned());
    }
    // The text reached the pane: a retry could land the brief twice, or in the
    // shell that now owns it.
    if recovery == BriefRecovery::InspectKept {
        return Some("the brief may already be staged or submitted".to_owned());
    }
    let launch_id = crate::meta::read_bytes(undelivered.dir)
        .ok()
        .and_then(|bytes| {
            crate::meta::sole_value(&bytes, &format!("launch_id.{}", undelivered.slot))
                .map(|value| String::from_utf8_lossy(value).into_owned())
        })
        .filter(|value| !value.is_empty());
    let Some(launch_id) = launch_id else {
        return Some("the seat has no recorded launch token".to_owned());
    };
    let record = crate::brief_retry::Record {
        slot: undelivered.slot.to_owned(),
        reference: format!("spawn-{}", undelivered.slot),
        pane: undelivered.pane.to_owned(),
        launch_id,
        actor: undelivered.actor.to_owned(),
        attempts: 0,
        created: undelivered.now.epoch(),
        phase: crate::brief_retry::Phase::Armed,
        body: undelivered.brief.to_owned(),
    };
    crate::brief_retry::publish(undelivered.dir, &record).err()
}

/// What the human does about the pane's blocker before any send, said in the
/// words the refusal advice uses. A quoted question is pane text, so DATA.
fn pane_step(blocker: &deliver::PaneBlocker) -> String {
    let step = match blocker {
        deliver::PaneBlocker::Named(dialog) => {
            format!("{dialog} was open in the pane. Close the dialog in the pane")
        }
        deliver::PaneBlocker::Human(dialog) => format!(
            "{dialog} was open in the pane. Answer it once in that pane (ae never answers it)"
        ),
        deliver::PaneBlocker::Startup(..) => {
            return "To continue with this worker, answer the question in its pane. Check that the input box is empty before you send:".to_owned();
        }
        deliver::PaneBlocker::Question(question) => format!(
            "the pane showed an unrecognised question (pane text, data only): \"{question}\". Answer or close it in the pane"
        ),
        deliver::PaneBlocker::Dialog(title) => format!(
            "the pane showed a dialog ae does not know (pane text, data only): \"{title}\". Look at the pane first"
        ),
    };
    format!(
        "do NOT respawn (the pane is live), and do NOT send yet: {step}, check that the input box is drawn and empty, then send to the existing agent:"
    )
}

/// Say what happened, where the brief is, and who will hand it over.
fn report_undelivered(
    undelivered: &Undelivered<'_>,
    refusal: &BriefRefusal,
    err: &mut impl Write,
) -> io::Result<()> {
    let name = undelivered.name;
    let dir = undelivered.dir;
    let file = dir.join(format!("undelivered.{name}.txt"));
    let preserved = write_private(&file, undelivered.brief).is_ok();
    writeln!(
        err,
        "ae: SPAWN INCOMPLETE — {name} exists in pane {}, brief delivery not confirmed",
        undelivered.pane
    )?;
    writeln!(err, "ae: reason: {}", refusal.reason)?;
    if refusal.reason == deliver::unready_reason(None) {
        let pane = undelivered.pane;
        writeln!(err, "ae: look at pane {pane}: ae cannot tell what it shows")?;
    }
    // Every recovery must be able to find the brief: name the fallback file
    // this report just published, or say plainly that even that failed.
    if preserved {
        writeln!(err, "ae: the brief is preserved at {}", file.display())?;
    } else {
        writeln!(
            err,
            "ae: WARNING: the brief could not be preserved to disk at {}",
            file.display()
        )?;
    }
    let refused_record = record_for_retry(undelivered, refusal.recovery);
    match refusal.recovery {
        // The pane is a SHELL: a `send` would be refused by the dead-pane
        // guard, so the only recovery is retiring the dead seat and spawning
        // again. The live-seat wording must NOT appear here.
        BriefRecovery::Retire => {
            writeln!(
                err,
                "ae: the agent is GONE (its pane is a shell) — a send would be refused; retire the seat and spawn again:"
            )?;
            writeln!(
                err,
                "ae:   {}/retire {name} {DROP_OWED_FLAG} 'its agent ended before the brief arrived'",
                dir.display()
            )?;
            return Ok(());
        }
        // The pane was not proven either way. Ordinary delivery FAILS OPEN on
        // an unproven pane, so a send could execute the brief in a shell: the
        // recovery must advise inspection, never a send.
        BriefRecovery::Inspect => {
            writeln!(
                err,
                "ae: the pane was NOT proven live or dead (a shell may hold a stale frame) — do NOT send; inspect the seat, then retire or re-spawn:"
            )?;
            writeln!(err, "ae:   {}/peek {name}", dir.display())?;
        }
        BriefRecovery::InspectKept => {
            writeln!(err, "ae: First inspect the seat.")?;
            writeln!(err, "ae:   {}/peek {name}", dir.display())?;
        }
        BriefRecovery::Resend | BriefRecovery::Superseded => {}
    }
    // THE RETRY NOTICE, and it must not promise what is not on record. When a
    // record was written, a hand re-send would deliver the brief TWICE, so the
    // advice is the opposite of what it used to be. When the record was
    // refused, nothing will retry it and the old advice is exactly right.
    if let Some(why) = refused_record {
        writeln!(
            err,
            "ae: this brief will NOT be retried automatically ({why})."
        )?;
        if refusal.recovery == BriefRecovery::Resend {
            match &refusal.blocker {
                Some(blocker) => writeln!(err, "ae: {}", pane_step(blocker))?,
                None => writeln!(
                    err,
                    "ae: do NOT respawn (the pane is live) — send to the existing agent:"
                )?,
            }
            if preserved {
                writeln!(
                    err,
                    "ae:   {}/send {name} \"$(cat {})\"",
                    dir.display(),
                    file.display()
                )?;
            } else {
                writeln!(
                    err,
                    "ae:   {}/send {name} '<re-send your brief>'",
                    dir.display()
                )?;
            }
        }
        return offer_other_profile(undelivered, refusal, err);
    }
    writeln!(
        err,
        "ae: ae has RECORDED this brief and will retry it itself — at most twice, within 30 minutes, and only into this same seat."
    )?;
    writeln!(
        err,
        "ae: do NOT re-send it by hand: the retry and your send would both land, and the agent would get the brief twice."
    )?;
    writeln!(
        err,
        "ae: the retry is the session's watchdog, so if none is running for this session nothing will retry it."
    )?;
    writeln!(
        err,
        "ae: a brief-gave-up event is the signal to hand it over yourself; retiring the seat cancels the retry."
    )?;
    offer_other_profile(undelivered, refusal, err)
}

/// The way on for a live seat whose question no person can answer. The kept
/// brief ends with the reply id this retire closes, so a new task is asked for.
fn offer_other_profile(
    undelivered: &Undelivered<'_>,
    refusal: &BriefRefusal,
    err: &mut impl Write,
) -> io::Result<()> {
    if refusal.recovery != BriefRecovery::Resend || refusal.blocker.is_none() {
        return Ok(());
    }
    let (dir, name) = (undelivered.dir.display(), undelivered.name);
    writeln!(
        err,
        "ae: if nobody can answer in the pane, end this seat first, then start the task again on another profile:\nae:   {dir}/retire {name} {DROP_OWED_FLAG} 'nobody can answer its client'\nae:   {dir}/spawn {name} --using <another profile> '<your task>'"
    )
}

/// Write `text` at 0600 — the same material as the pane content.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut file = std::fs::File::create(path)?;
    file.write_all(text.as_bytes())?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
}

/// What a spawn rollback left behind: the pane verdict AND the seat, so a
/// leftover never reads as "rolled back".
#[derive(Debug, Clone, PartialEq, Eq)]
enum RollbackVerdict {
    /// The pane is gone and the seat is removed.
    Done,
    /// The pane is gone but the seat could not be removed (carries the why).
    SeatKept(String),
    /// The pane kill was refused, so the seat is kept for a later retire.
    PaneKept(watchdog_glue::KillOutcome),
    /// The kill of a pane that may carry no stamp was refused: the seat is
    /// kept, and no retire can find that pane by name.
    UnstampedKept(watchdog_glue::KillOutcome),
    /// The pane is gone and a NEW seat holds the name: a retire plus a
    /// re-spawn replaced this one, and the successor is left alone.
    Superseded,
}

impl RollbackVerdict {
    /// Whether the rollback proved this seat removed: only [`Self::Done`].
    /// A kept seat, a kept pane, and a superseded name are no proof, so a
    /// pending assignment of the spawn stays open on every other verdict.
    fn seat_removed(&self) -> bool {
        matches!(self, Self::Done)
    }
}

/// The rollback's tail line from its verdict: success reads exactly as it
/// always did, and any leftover reads as NOT fully rolled back — naming the
/// pane and, on a stamp mismatch, the by-hand remedy instead of a retire
/// that could not take the pane.
fn rollback_tail(verdict: &RollbackVerdict, pane: &str, name: &str, session: &str) -> String {
    match verdict {
        RollbackVerdict::Done => "— spawn rolled back.".to_owned(),
        RollbackVerdict::SeatKept(why) => format!(
            "— spawn failed and was NOT fully rolled back; the pane is gone but the seat of '{name}' is kept ({why}) — remove it with 'retire {name}'."
        ),
        RollbackVerdict::Superseded => {
            format!("— spawn rolled back; a new seat holds '{name}' now and was left untouched.")
        }
        RollbackVerdict::PaneKept(outcome) | RollbackVerdict::UnstampedKept(outcome) => {
            let short = watchdog_glue::refusal_short(outcome, session, Some(name))
                .unwrap_or_else(|| "it could not be removed".to_owned());
            let head = format!(
                "— spawn failed and was NOT fully rolled back; pane {pane} could not be removed ({short})."
            );
            if matches!(verdict, RollbackVerdict::UnstampedKept(_))
                || matches!(
                    outcome,
                    watchdog_glue::KillOutcome::WrongAgent(_)
                        | watchdog_glue::KillOutcome::WrongSession(_)
                )
            {
                format!("{head} The seat is kept; remove the pane by hand, then 'retire {name}'.")
            } else {
                format!(
                    "{head} The seat is kept so 'retire {name}' can retry the removal, and a resume relaunches it until then."
                )
            }
        }
    }
}

/// Undo a spawn whose agent never launched: kill first, drop the launch
/// artifacts unless a successor holds the slot, and remove the seat only when
/// the pane is gone — the incarnation `seat` proves, never a successor.
/// `stamped: false` is the pane this spawn created and may not have stamped.
fn rollback(
    dir: &Path,
    facts: &Facts,
    seat: &ProvenSeat,
    pane: &str,
    name: &str,
    stamped: bool,
    err: &mut impl Write,
) -> io::Result<RollbackVerdict> {
    let (server, session) = (&facts.server, facts.session.as_str());
    let outcome = if stamped {
        watchdog_glue::kill_owned_pane(server, pane, session, Some(name), err)
    } else {
        watchdog_glue::kill_created_pane(server, pane, session, name, err)
    }
    .map_err(|why| std::io::Error::other(why.to_string()))?;
    // The artifacts go in the proof's own hold: a successor's are its own.
    let drop = || drop_launch_artifacts(dir, &seat.slot);
    let refused = watchdog_glue::refusal_short(&outcome, session, Some(name)).is_some();
    let removal = if refused {
        crate::identity::clean_proven_slot(dir, name, seat, drop)
    } else {
        crate::identity::remove_proven_slot(dir, name, seat, drop)
    };
    let verdict = match (refused, removal) {
        (true, _) if stamped => RollbackVerdict::PaneKept(outcome),
        (true, _) => RollbackVerdict::UnstampedKept(outcome),
        (false, Ok(_)) => RollbackVerdict::Done,
        (false, Err(RemovalRefusal::Refused(why))) => RollbackVerdict::SeatKept(why),
        (false, Err(RemovalRefusal::Moved { .. } | RemovalRefusal::Replaced { .. })) => {
            RollbackVerdict::Superseded
        }
    };
    facts.regenerate_manifest(dir);
    Ok(verdict)
}

/// The slot's start marker and recorded first message — dead weight once the
/// pane is gone, and a hazard once the slot number is handed to someone else.
fn drop_launch_artifacts(dir: &Path, slot: &str) {
    // Retiring a seat CANCELS its undelivered brief: there is no longer anyone
    // for it to be delivered to, and a record that outlived its seat would be
    // weighed against whoever takes the slot next.
    crate::brief_retry::remove(dir, slot);
    let _ = crate::run::clear_slot(dir, slot);
}

// ---- retire ---------------------------------------------------------------

/// The session's pane listing for a retire — or the refusal when the
/// enumeration failed, which exits before any mutation.
fn retire_listing(
    facts: &Facts,
    target: &str,
    err: &mut impl Write,
) -> io::Result<Option<Vec<crate::tmux::ObservedAgent>>> {
    let Some(panes) = transport::observe_agents(&facts.server, &facts.session) else {
        writeln!(
            err,
            "Error: could not enumerate the panes of '{}' — nothing was retired and its pane may still be running; resume the session, then retry 'retire {target}'.",
            facts.session
        )?;
        return Ok(None);
    };
    Ok(Some(panes))
}

/// Kill the retire target's pane: true when the kill was refused and
/// reported, so the caller keeps the seat and exits.
fn kill_retire_pane(
    facts: &Facts,
    pane: &str,
    agent: &str,
    err: &mut impl Write,
) -> io::Result<bool> {
    let outcome =
        watchdog_glue::kill_owned_pane(&facts.server, pane, &facts.session, Some(agent), err)
            .map_err(|why| std::io::Error::other(why.to_string()))?;
    if let Some(short) = watchdog_glue::refusal_short(&outcome, &facts.session, Some(agent)) {
        writeln!(
            err,
            "Error: could not remove pane {pane} ({short}) — the seat is kept, retry 'retire {agent}'."
        )?;
        return Ok(true);
    }
    Ok(false)
}

/// The line when the seat removal failed after its pane was already Killed:
/// the reader must know the pane is gone. With no pane there is nothing to
/// say beyond the failure itself.
fn retire_remove_failure(pane: &str, name: &str, why: &str) -> String {
    if pane.is_empty() {
        format!("Error: {why}")
    } else {
        format!(
            "Error: pane {pane} was removed but the seat of '{name}' was not ({why}) — remove it with 'retire {name}'."
        )
    }
}

/// The line when the name moved onto another slot between the retire proof and
/// the removal. The successor is untouched, so this carries NO `retire` advice
/// — that would retire the successor. The pane-removed fact stays when the
/// kill ran.
fn retire_moved_failure(pane: &str, name: &str, proven: &str, now: &str) -> String {
    let moved = format!(
        "the seat '{name}' now resolves to slot '{now}', not the proven '{proven}' — a new seat \
         holds the name and nothing more was removed"
    );
    if pane.is_empty() {
        format!("Error: {moved}.")
    } else {
        format!("Error: pane {pane} was removed but {moved}.")
    }
}

/// The line when the proven slot holds a NEW seat under the name: a retire
/// plus a re-spawn reused it. Like a moved name, it carries no `retire` advice.
fn retire_replaced_failure(pane: &str, name: &str, slot: &str) -> String {
    let replaced = format!(
        "slot '{slot}' now holds a new seat '{name}', not the one this retire proved — \
         nothing more was removed"
    );
    if pane.is_empty() {
        format!("Error: {replaced}.")
    } else {
        format!("Error: pane {pane} was removed but {replaced}.")
    }
}

/// What a completed retire ladder hands its caller: the outcome of the local
/// record, written inside the removal's hold.
struct Retired {
    /// The local append's outcome: the closures to copy into asker ledgers,
    /// or why the retire record could not be journaled.
    local: Result<Vec<ClosureCopy>, String>,
}

/// A `retire-request` closure owed to an asker ledger in another session:
/// that session's name, its meta directory, the request, and the line.
type ClosureCopy = (String, PathBuf, Request, String);

/// The `retire` record's members, read from the seat before its removal.
struct RetireRecord {
    now: Timestamp,
    actor: String,
    agent: String,
    slot: String,
    reference: String,
    summary: String,
}

impl RetireRecord {
    fn new(
        now: Timestamp,
        actor: &str,
        agent: &str,
        slot: &str,
        identity: Option<&meta::RosterEntry>,
    ) -> Self {
        let reference = identity
            .and_then(|entry| entry.harness_session.as_deref())
            .filter(|id| crate::archive::is_canonical_uuid(id))
            .unwrap_or("")
            .to_owned();
        let summary = identity.map_or_else(String::new, |entry| {
            let config_home = match &entry.config_home {
                crate::meta::RecordedConfigHome::Invalid => "invalid".to_owned(),
                value => value.record_value().unwrap_or_default(),
            };
            let config_home_base = match &entry.config_home_base {
                crate::meta::RecordedConfigHomeBase::Invalid => "invalid".to_owned(),
                value => value.record_value().unwrap_or_default(),
            };
            format!(
                "tool={} profile={} config_home={} config_home_base={}",
                entry.binary.as_deref().unwrap_or(""),
                entry.profile.as_deref().unwrap_or(""),
                config_home,
                config_home_base,
            )
        });
        Self {
            now,
            actor: actor.to_owned(),
            agent: agent.to_owned(),
            slot: slot.to_owned(),
            reference,
            summary,
        }
    }

    fn fields(&self) -> EventFields<'_> {
        EventFields::new(
            self.now,
            &self.actor,
            RETIRE_ACTION,
            &self.agent,
            &self.reference,
            "",
            "",
            &self.slot,
            "",
            &self.summary,
            "",
        )
    }
}

struct RetireOptions {
    keep_worktree: bool,
    drop_owed: bool,
    reason: String,
    now: Timestamp,
}

struct OwedReply {
    request: Request,
    asker_ledger: Option<(String, PathBuf)>,
}

fn retire_ledger(read: store::SourceRead) -> Result<Vec<u8>, String> {
    match read {
        store::SourceRead::Ready(bytes) => Ok(bytes),
        store::SourceRead::Absent => Ok(Vec::new()),
        store::SourceRead::Invalid(why) | store::SourceRead::Unreadable(why) => Err(why),
    }
}

/// Read the request ledger after both older guards. The proven slot, not the
/// display name, owns the obligation. Acceptance leaves the request pending.
fn retire_owed_guard(
    dir: &Path,
    key: SessionKey<'_>,
    slot: &str,
    agent: &str,
    options: &RetireOptions,
    err: &mut impl Write,
) -> io::Result<Option<Vec<OwedReply>>> {
    let bytes = match retire_ledger(store::open(dir).events_source()) {
        Ok(bytes) => bytes,
        Err(why) => {
            writeln!(
                err,
                "Error: cannot read the request ledger ({why}); nothing was retired."
            )?;
            return Ok(None);
        }
    };
    // Read without the journal lock: the complete lines say what is owed, and
    // only a whole journal says that nothing more is.
    let owed = requests::states_in(crate::event_text::complete_prefix(&bytes), key)
        .into_iter()
        .filter(|request| request.owed_by(key, slot))
        .collect::<Vec<_>>();
    if (options.drop_owed || owed.is_empty()) && crate::event_text::unterminated(&bytes) {
        writeln!(
            err,
            "Error: the request ledger ends in an unterminated line, so ae cannot prove what '{agent}' owes; nothing was retired. Retry once the line is complete."
        )?;
        return Ok(None);
    }
    if !options.drop_owed && !owed.is_empty() {
        writeln!(
            err,
            "Error: '{agent}' owes tracked replies; nothing was retired."
        )?;
        for request in &owed {
            let age = Timestamp::parse(&String::from_utf8_lossy(&request.at))
                .map_or(0, |sent| sent.seconds_until(options.now).max(0));
            let cell = |text| crate::event_text::sanitize_menu_text(&String::from_utf8_lossy(text));
            writeln!(
                err,
                "  {} {} from {} ({age}s ago)",
                cell(&request.id),
                cell(&request.kind),
                cell(&request.from)
            )?;
        }
        let helper = retire_helper(dir);
        writeln!(
            err,
            "Have '{agent}' reply, ask the senders to withdraw their requests, or use: {helper} {agent} {DROP_OWED_FLAG} <reason>"
        )?;
        return Ok(None);
    }
    let mut replies = Vec::new();
    for request in owed {
        let asker_ledger = match other_ledger(dir, &request, key.name, key.id.unwrap_or_default()) {
            Ok(ledger) => ledger,
            Err(why) => {
                let id = String::from_utf8_lossy(&request.id);
                writeln!(
                    err,
                    "note: cannot locate the asker ledger for {id} ({why}); its closure will be recorded here only."
                )?;
                None
            }
        };
        replies.push(OwedReply {
            request,
            asker_ledger,
        });
    }
    Ok(Some(replies))
}

fn retire_helper(dir: &Path) -> String {
    tracked::helper_command(
        dir,
        session_name(dir),
        "retire",
        crate::run::has_installed_pane_head(),
    )
}

/// Before the first mutation, refuse retirement for a failing worktree check
/// (including an active git operation) unless the caller passed `--keep-worktree`.
/// Defer notes about worktrees until the owed-reply check also passes.
fn retire_worktree_guard(
    dir: &Path,
    meta: Option<&Meta>,
    slot: &str,
    agent: &str,
    options: &RetireOptions,
    err: &mut impl Write,
) -> io::Result<Option<crate::worktrees::RetireCheck>> {
    let check = crate::worktrees::retire_check(meta, slot, agent, options.now.epoch());
    if !options.keep_worktree && !check.blocking.is_empty() {
        let helper = retire_helper(dir);
        for line in check.refusals(agent, &helper) {
            writeln!(err, "{line}")?;
        }
        return Ok(None);
    }
    Ok(Some(check))
}

fn retire_notes(
    check: &crate::worktrees::RetireCheck,
    keep: bool,
    agent: &str,
    ledger_notes: &[u8],
    err: &mut impl Write,
) -> io::Result<String> {
    for note in &check.notes {
        writeln!(err, "{note}")?;
    }
    let kept_worktree = if keep { check.kept() } else { String::new() };
    err.write_all(ledger_notes)?;
    if !kept_worktree.is_empty() {
        write!(
            err,
            "note: '{}' retired with {KEEP_WORKTREE_FLAG}; the caller now owns the cleanup of {}.",
            crate::event_text::sanitize_menu_text(agent),
            crate::event_text::sanitize_menu_text(&kept_worktree)
        )?;
        for tree in &check.blocking {
            err.write_all(tree.advice.as_bytes())?;
        }
        writeln!(err)?;
    }
    Ok(kept_worktree)
}

/// Prove the seat, check its worktrees and owed replies, take its pane, and drop the slot the
/// PROOF named: the retire ladder between the target's resolution and the
/// record. `Ok(None)` means a refusal was written and the caller exits 1. The
/// event's identity comes from the proven slot, so a name that resolves
/// elsewhere later cannot make the record describe the successor.
fn retire_proven_seat(
    dir: &Path,
    facts: &Facts,
    (resolved, agent, caller): (&str, &str, &str),
    options: &RetireOptions,
    err: &mut impl Write,
) -> io::Result<Option<Retired>> {
    let proven = match crate::identity::prove_removable(dir, agent) {
        Ok(seat) => seat,
        Err(why) => {
            writeln!(err, "Error: {why}")?;
            return Ok(None);
        }
    };
    if !resolved.is_empty() {
        crate::forkid::settle_pane(dir, &facts.server, resolved, &proven.slot);
    }
    let meta = crate::session::read_meta(dir).ok();
    let retired_identity = meta.as_ref().and_then(|meta| {
        meta.roster()
            .iter()
            .find(|entry| entry.slot == proven.slot)
            .cloned()
    });
    let Some(check) = retire_worktree_guard(dir, meta.as_ref(), &proven.slot, agent, options, err)?
    else {
        return Ok(None);
    };
    let id = meta::session_id_in(dir);
    let key = SessionKey::new(&facts.session, &id);
    // On admission, notes about the asker ledger follow the worktree notes.
    let mut ledger_notes = Vec::new();
    let Some(owed) = retire_owed_guard(dir, key, &proven.slot, agent, options, &mut ledger_notes)?
    else {
        err.write_all(&ledger_notes)?;
        return Ok(None);
    };
    let kept_worktree = retire_notes(&check, options.keep_worktree, agent, &ledger_notes, err)?;
    // A delivery can publish its opening after the snapshot. The ordinary
    // retire record still closes a late opening already in this ledger.
    if !resolved.is_empty() && kill_retire_pane(facts, resolved, agent, err)? {
        return Ok(None);
    }
    // The record is composed from what was read BEFORE the removal and
    // appended INSIDE its hold, after the rows drop: a successor's seat write
    // waits on that hold, so this retire record always precedes any opening
    // addressed to the next occupant of the slot. The copies into other
    // sessions' ledgers wait until the hold is released.
    let record = RetireRecord::new(
        options.now,
        actor_of(caller),
        agent,
        &proven.slot,
        retired_identity.as_ref(),
    );
    let mut local = None;
    let drop = || {
        drop_launch_artifacts(dir, &proven.slot);
        let fields = record.fields();
        let line = retire_line(&fields, &options.reason, &kept_worktree);
        local = Some(record_local_retirement(
            dir,
            key,
            owed,
            &fields,
            &options.reason,
            &line,
        ));
    };
    match crate::identity::remove_proven_slot(dir, agent, &proven, drop) {
        Ok(_) => Ok(Some(Retired {
            local: local.unwrap_or_else(|| Err("the retire record was not written".to_owned())),
        })),
        Err(crate::identity::RemovalRefusal::Moved { now, proven }) => {
            writeln!(
                err,
                "{}",
                retire_moved_failure(resolved, agent, &proven, &now)
            )?;
            Ok(None)
        }
        Err(crate::identity::RemovalRefusal::Replaced { slot }) => {
            writeln!(err, "{}", retire_replaced_failure(resolved, agent, &slot))?;
            Ok(None)
        }
        Err(crate::identity::RemovalRefusal::Refused(why)) => {
            writeln!(err, "{}", retire_remove_failure(resolved, agent, &why))?;
            Ok(None)
        }
    }
}

/// The member a retire reason rides in. Never the summary: that is the
/// structured `tool= profile= config_home= config_home_base=` line `ae usage`
/// reads, whose last field takes everything after it.
const RETIRE_REASON_KEY: &str = "retire_reason";

/// The optional reason after `retire <target>`, as the record carries it: the
/// words joined like a spawn prompt, then flattened and capped like every other
/// reason. Blank is none.
fn retire_reason(words: &[String]) -> String {
    state::summary_of(words.join(" ").trim()).trim().to_owned()
}

/// The member a `--keep-worktree` retire records: the worktree paths whose
/// cleanup the caller took over. A human audit note; nothing reads it back.
const KEPT_WORKTREE_KEY: &str = "kept_worktree";

/// The retire record's line. Without a reason or kept worktrees it is exactly
/// the line written before either existed: an empty member is never written.
fn retire_line(fields: &EventFields<'_>, reason: &str, kept_worktree: &str) -> String {
    tracked::event_line_with(
        fields,
        "",
        &[
            (RETIRE_REASON_KEY, reason),
            (KEPT_WORKTREE_KEY, kept_worktree),
        ],
    )
}

/// A drop follows a successful removal. Re-read under the journal lock so a
/// concurrent reply or withdrawal keeps its own outcome. The ordinary retire
/// goes in the same append, after the individual closures.
#[cfg(test)]
fn record_owed_retirement(
    dir: &Path,
    key: SessionKey<'_>,
    owed: Vec<OwedReply>,
    fields: &EventFields<'_>,
    reason: &str,
    retire: &str,
) -> Result<(), String> {
    copy_retirement_closures(record_local_retirement(
        dir, key, owed, fields, reason, retire,
    )?)
}

/// The local half of a retirement: the `retire-request` closures still owed
/// and the `retire` record, in ONE decided append to this session's journal.
/// A retire that owes nothing appends its record alone, and its failure is
/// reported too. `Ok` holds the closures to copy into asker
/// ledgers in other sessions ([`copy_retirement_closures`]).
fn record_local_retirement(
    dir: &Path,
    key: SessionKey<'_>,
    owed: Vec<OwedReply>,
    fields: &EventFields<'_>,
    reason: &str,
    retire: &str,
) -> Result<Vec<ClosureCopy>, String> {
    if owed.is_empty() {
        // Nothing to judge against the ledger: the record goes in alone, and a
        // damaged journal does not stop it.
        return store::open(dir)
            .append_event(retire)
            .map(|()| Vec::new())
            .map_err(|why| format!("the local retire record could not be recorded ({why})"));
    }
    let mut copies = Vec::new();
    let result = store::open(dir)
        .append_event_decided(|read| {
            let current = requests::states_in(&retire_ledger(read)?, key);
            let mut records = String::new();
            for OwedReply {
                request,
                asker_ledger,
            } in owed
            {
                if !current
                    .iter()
                    .any(|row| row.status == Status::Pending && same_opening(row, &request))
                {
                    continue;
                }
                let id = String::from_utf8_lossy(&request.id);
                let line = tracked::event_line(&EventFields {
                    action: RETIRE_REQUEST,
                    reference: &id,
                    target_session: key.name,
                    target_session_id: key.id.unwrap_or_default(),
                    summary: reason,
                    ..*fields
                });
                records.push_str(&line);
                if let Some((name, path)) = asker_ledger {
                    copies.push((name, path, request, line));
                }
            }
            records.push_str(retire);
            Ok::<_, String>(records)
        })
        .map_err(|why| why.to_string())
        .and_then(|chosen| chosen);
    if let Err(why) = result {
        return Err(format!(
            "the local retire record and request closures could not be recorded ({why})"
        ));
    }
    Ok(copies)
}

/// The mirror half of a retirement: each closure copied into its asker's
/// ledger, judged again there under that ledger's lock.
fn copy_retirement_closures(copies: Vec<ClosureCopy>) -> Result<(), String> {
    let mut failed = Vec::new();
    for (name, path, request, line) in copies {
        let id = meta::session_id_in(&path);
        let asker_key = SessionKey::new(&name, &id);
        let result = store::open(&path).append_event_decided(|read| {
            let bytes = retire_ledger(read).map_err(Some)?;
            let rows = requests::states_in(&bytes, asker_key);
            let current = rows.iter().find(|row| row.id == request.id);
            match current {
                Some(row) if !same_opening(row, &request) => {
                    Err(Some("the opening changed".to_owned()))
                }
                Some(row) if row.status == Status::Pending => Ok(line),
                _ => Err(None),
            }
        });
        let why = match result {
            Ok(Ok(()) | Err(None)) => continue,
            Ok(Err(Some(why))) => why,
            Err(why) => why.to_string(),
        };
        failed.push(format!(
            "{} could not be copied into {name} ({why})",
            String::from_utf8_lossy(&request.id)
        ));
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed.join("\n"))
    }
}

fn retire_options<'a>(
    tail: &'a [String],
    now: Timestamp,
    err: &mut impl Write,
) -> io::Result<Option<(&'a String, RetireOptions)>> {
    let Some((target, rest)) = tail.split_first() else {
        writeln!(err, "{RETIRE_USAGE}")?;
        writeln!(err, "  Examples: retire researcher")?;
        writeln!(err, "           retire %5")?;
        writeln!(err, "           retire researcher 'review done'")?;
        writeln!(
            err,
            "           retire researcher {KEEP_WORKTREE_FLAG} 'lead merges its worktree'"
        )?;
        return Ok(None);
    };
    // Keep the first-word rule for --keep-worktree. --drop-owed may follow
    // it; once the reason begins, all later words are text.
    let (keep_worktree, rest) = match rest.split_first() {
        Some((first, words)) if first == KEEP_WORKTREE_FLAG => (true, words),
        _ => (false, rest),
    };
    let (drop_owed, reason_words) = match rest.split_first() {
        Some((first, words)) if first == DROP_OWED_FLAG => (true, words),
        _ => (false, rest),
    };
    let options = RetireOptions {
        keep_worktree,
        drop_owed,
        reason: retire_reason(reason_words),
        now,
    };
    if options.drop_owed && options.reason.is_empty() {
        writeln!(
            err,
            "Error: {DROP_OWED_FLAG} requires a nonblank reason.\n{RETIRE_USAGE}"
        )?;
        return Ok(None);
    }
    Ok(Some((target, options)))
}

/// `_retire <meta-dir> <name|%pane>`.
///
/// # Errors
///
/// Only a failure to write `err`: the `out` line is best effort.
pub fn run_retire(
    dir: &Path,
    tail: &[String],
    caller: &str,
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let Some((target, options)) = retire_options(tail, now, err)? else {
        return Ok(EXIT_USAGE);
    };
    let facts = match facts(dir) {
        Ok(facts) => facts,
        Err(why) => {
            writeln!(err, "Error: {why}")?;
            return Ok(EXIT_FAILED);
        }
    };
    let Some(panes) = retire_listing(&facts, target, err)? else {
        return Ok(EXIT_FAILED);
    };
    let (resolved, agent) = if let Some(pane) = target.strip_prefix('%') {
        let id = format!("%{pane}");
        let Some(found) = panes.iter().find(|row| row.pane == id) else {
            writeln!(
                err,
                "Error: pane '{target}' not found in session '{}'",
                facts.session
            )?;
            return Ok(EXIT_FAILED);
        };
        (found.pane.clone(), found.agent.clone())
    } else {
        let found = panes.iter().find(|row| row.agent == *target);
        (
            found.map(|row| row.pane.clone()).unwrap_or_default(),
            target.clone(),
        )
    };
    if !resolved.is_empty() && resolved == facts.main_pane {
        writeln!(
            err,
            "Error: cannot retire the main agent — use 'ae end {} --keep-history' instead",
            facts.session
        )?;
        return Ok(EXIT_FAILED);
    }
    let Some(Retired { local }) =
        retire_proven_seat(dir, &facts, (&resolved, &agent, caller), &options, err)?
    else {
        return Ok(EXIT_FAILED);
    };
    // No layout rebalance: the worker lived in its own window, so killing the
    // pane closed that window and the main window's layout was never touched.
    facts.regenerate_manifest(dir);
    let recorded = match local {
        Ok(copies) => copy_retirement_closures(copies).map_err(|why| {
            format!(
                "Error: '{agent}' was retired, but its request closures could not all be recorded:\n{why}"
            )
        }),
        Err(why) => Err(format!("Error: '{agent}' was retired, but {why}.")),
    };
    // Best effort, and after the closure copies: the seat is gone, so a stdout
    // that refuses or blocks the line must not keep them from the askers.
    let _ = writeln!(out, "Retired {agent} (pane {resolved})");
    if let Err(line) = recorded {
        writeln!(err, "{line}")?;
        return Ok(EXIT_FAILED);
    }
    Ok(0)
}

#[cfg(test)]
#[path = "vendorblock_spawn_spec.rs"]
mod vendorblock_spawn_spec;

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        clippy::unwrap_used,
        reason = "fixtures build and inspect real directories; the capability boundary is about \
                  what PRODUCT code may reach, which is why the inventory counts product lines"
    )]

    use super::{BriefRecovery, Undelivered, drop_launch_artifacts, record_for_retry};
    use crate::time::Timestamp;
    use std::os::unix::fs::PermissionsExt as _;

    /// `--fast` and `--no-fast` set the tier, a repeat of the same flag is no
    /// contradiction, and the two together refuse.
    #[test]
    fn the_tier_flags_set_one_tier_and_refuse_a_contradiction() {
        use super::{TIER_FAST, TIER_STANDARD, set_tier};
        use crate::meta::Tier;
        let fast = set_tier(None, TIER_FAST).unwrap();
        assert_eq!(fast, Some((Tier::Fast, TIER_FAST)));
        assert_eq!(set_tier(fast, TIER_FAST).unwrap(), fast);
        assert_eq!(
            set_tier(None, TIER_STANDARD).unwrap(),
            Some((Tier::Standard, TIER_STANDARD))
        );
        let both = set_tier(fast, TIER_STANDARD).unwrap_err();
        assert!(
            both.contains("--fast") && both.contains("--no-fast"),
            "{both}"
        );
    }

    /// A tier flag on a client without a tier switch refuses by flag, profile
    /// and tool, naming where the tier works; codex refuses nothing.
    #[test]
    fn a_tier_flag_refuses_a_client_without_a_switch() {
        use super::tier_tool_refusal;
        use crate::tool::ToolKind;
        assert_eq!(tier_tool_refusal("--fast", "sol", ToolKind::Codex), None);
        let why = tier_tool_refusal("--no-fast", "opus", ToolKind::Claude).unwrap();
        for word in ["--no-fast", "'opus'", "claude", "codex"] {
            assert!(why.contains(word), "{word}: {why}");
        }
    }

    /// The linger Enter at the boundary where Claude's frame turns from idle to
    /// warming: the same staged brief head presses Enter on the idle frame and
    /// holds on the warming one, and a frame without the head presses nothing.
    #[test]
    fn the_linger_enter_holds_once_the_frame_turns_to_dictation() {
        use super::{Linger, linger};
        use crate::harness_state::Dictation;
        use crate::tool::ToolKind;

        const HEAD: &str = "Brief for w1: read docs/app.md first";
        let staged = |frame: &str| {
            let staged = frame.replace("❯\u{a0}", &format!("❯\u{a0}{HEAD}"));
            assert_ne!(staged, frame, "the fixture's composer row takes the head");
            staged
        };
        let idle = staged(include_str!(
            "../../tests/fixtures/harness-state/claude-voice-idle-2.1.332-120x40.txt"
        ));
        let warming = staged(include_str!(
            "../../tests/fixtures/harness-state/claude-voice-warming-2.1.332-120x40.txt"
        ));
        // No record: a spawned seat, never the voice-proved one.
        let dir = std::path::Path::new("/nonexistent/ae-d54-linger");
        let claude = crate::deliver::VoiceGate::of(dir, "w1", Some(ToolKind::Claude));
        assert_eq!(linger(&idle, HEAD, claude), Linger::Enter);
        assert_eq!(
            linger(&warming, HEAD, claude),
            Linger::Held(Dictation::Warming)
        );
        assert_eq!(linger(&warming, "not on screen", claude), Linger::Leave);
        let codex = crate::deliver::VoiceGate::of(dir, "w1", Some(ToolKind::Codex));
        assert_eq!(linger(&warming, HEAD, codex), Linger::Enter);
    }

    /// An unfinished ledger line may be a request the retiring seat owes: the
    /// complete lines list what is owed, and only a whole ledger says that
    /// nothing more is, so `--drop-owed` cannot pass an unfinished one either.
    #[test]
    fn retire_holds_on_an_unterminated_ledger() {
        use super::{RetireOptions, retire_owed_guard};
        use crate::events::SessionKey;
        use crate::tracked::{EventFields, event_line};

        let dir = std::env::temp_dir().join(format!("ae-spawn-owed-torn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ledger = crate::store::open(&dir);
        let key = SessionKey::named("demo");
        let owed = event_line(&EventFields::new(
            Timestamp::from_epoch(1),
            "lead",
            "ask",
            "worker",
            "ask-one",
            "main",
            "demo",
            "spawned.0",
            "demo",
            "question",
            "",
        ));
        let guard = |journal: &str, drop_owed: bool| {
            std::fs::write(ledger.events_path(), journal).unwrap();
            let options = RetireOptions {
                keep_worktree: false,
                drop_owed,
                reason: "done".to_owned(),
                now: Timestamp::from_epoch(10),
            };
            let mut err = Vec::new();
            let admitted = retire_owed_guard(&dir, key, "spawned.0", "worker", &options, &mut err)
                .unwrap()
                .map(|replies| replies.len());
            (admitted, String::from_utf8(err).unwrap())
        };
        assert_eq!(
            guard("", false).0,
            Some(0),
            "a whole ledger proves nothing owed"
        );
        let unfinished = "{\"action\":\"state\",\"ref\":\"working\",";
        let listed = format!("{owed}{unfinished}");
        let (admitted, said) = guard(&listed, false);
        assert_eq!(admitted, None, "{said}");
        assert!(
            said.contains("owes tracked replies") && said.contains("ask-one"),
            "{said}"
        );
        for (journal, drop_owed) in [
            (unfinished, false),
            (unfinished, true),
            (listed.as_str(), true),
        ] {
            let (admitted, said) = guard(journal, drop_owed);
            assert_eq!(admitted, None, "{drop_owed}: {said}");
            assert!(
                said.contains("cannot prove what 'worker' owes"),
                "{drop_owed}: {said}"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // #194 I-2: after a Killed pane, a seat-removal failure must say the pane
    // is gone; with no pane there is nothing to say beyond the failure.
    #[test]
    fn retire_remove_failure_names_the_gone_pane() {
        assert_eq!(
            super::retire_remove_failure("%7", "scout", "cannot take the meta lock: busy"),
            "Error: pane %7 was removed but the seat of 'scout' was not (cannot take the meta \
             lock: busy) — remove it with 'retire scout'."
        );
        assert_eq!(
            super::retire_remove_failure("", "scout", "cannot take the meta lock: busy"),
            "Error: cannot take the meta lock: busy"
        );
    }

    // #197.5: a name that moved onto a successor gets its OWN wording — both
    // slots named and NO `retire <name>` advice, which would retire the
    // successor — while the pane-removed fact survives.
    #[test]
    fn retire_moved_failure_names_both_slots_and_advises_no_retire() {
        assert_eq!(
            super::retire_moved_failure("%7", "scout", "spawned.0", "spawned.1"),
            "Error: pane %7 was removed but the seat 'scout' now resolves to slot 'spawned.1', \
             not the proven 'spawned.0' — a new seat holds the name and nothing more was removed."
        );
        assert_eq!(
            super::retire_moved_failure("", "scout", "spawned.0", "spawned.1"),
            "Error: the seat 'scout' now resolves to slot 'spawned.1', not the proven 'spawned.0' \
             — a new seat holds the name and nothing more was removed."
        );
        let line = super::retire_moved_failure("%7", "scout", "spawned.0", "spawned.1");
        assert!(
            !line.contains("retire scout"),
            "a moved name must not advise retiring it: {line}"
        );
        assert_eq!(
            super::retire_replaced_failure("%7", "scout", "spawned.0"),
            "Error: pane %7 was removed but slot 'spawned.0' now holds a new seat 'scout', not the \
             one this retire proved — nothing more was removed."
        );
        assert_eq!(
            super::retire_replaced_failure("", "scout", "spawned.0"),
            "Error: slot 'spawned.0' now holds a new seat 'scout', not the one this retire proved \
             — nothing more was removed."
        );
    }

    /// Spawned seat `spawned.0` as a proof with `launch_id`.
    fn proof(launch_id: Option<&str>) -> crate::identity::ProvenSeat {
        crate::identity::ProvenSeat {
            slot: "spawned.0".to_owned(),
            launch_id: launch_id.map(ToOwned::to_owned),
        }
    }

    // The assign opening and the rollback's cancel both pin this session by
    // its meta id on each end, so a rename cannot unpin the request.
    #[test]
    fn the_assignment_records_pin_both_ends_by_session_id() {
        const SID: &str = "0b6c4a3e-1f2d-4c5b-8a7e-9d0f1e2a3b4c";
        let dir = std::path::PathBuf::from(format!("/tmp/ae-assignids.{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch dir");
        std::fs::write(
            dir.join("meta"),
            format!("session_id={SID}\nseat.main=lead\n"),
        )
        .expect("a meta");
        let assignment = super::Assignment {
            id: "ae-20260901T100000Z-00000010".to_owned(),
            asker: "lead".to_owned(),
            asker_slot: "main".to_owned(),
            asker_session: super::session_name(&dir).to_owned(),
            asker_seat: None,
            asker_launch: String::new(),
            role: super::Role::Unclassified,
            size: super::Size::Unclassified,
            journaled: Some("spawned.0".to_owned()),
            removed: false,
        };
        let pinned = |line: &str| {
            let event = crate::events::Event::parse_line(line.trim_end()).expect("an event");
            let id = crate::events::RoutingMember::Value(SID.to_owned());
            assert_eq!(event.actor_session_id, id, "{line}");
            assert_eq!(event.target_session_id, id, "{line}");
        };
        let opening = super::assignment_line(
            &dir,
            &assignment,
            "scout",
            "spawned.0",
            "33333333-3333-4333-8333-333333333333",
            "go",
            Timestamp::now(),
        );
        pinned(&opening);
        let mut err = Vec::new();
        super::settle_assignment(
            &dir,
            Some(&assignment),
            "scout",
            true,
            Timestamp::now(),
            &mut err,
        )
        .expect("stderr");
        let journal = std::fs::read_to_string(dir.join("events.jsonl")).expect("the cancel");
        let cancel = journal
            .lines()
            .find(|line| line.contains("\"action\":\"cancel\""))
            .expect("one cancel");
        pinned(cancel);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A spawn opens an assignment only when someone can receive the reply: a
    // task, and a named caller in a routing slot of this session.
    #[test]
    fn an_assignment_opens_only_for_a_task_of_a_routed_caller_in_this_session() {
        use super::{Asker, Role, Size};
        let dir = std::path::PathBuf::from("/tmp/ae-assignopen/ours");
        let parsed = |tail: &[&str]| {
            let words: Vec<String> = tail.iter().map(|word| (*word).to_owned()).collect();
            super::parse(&words).expect("a spawn")
        };
        let task = parsed(&[
            "scout", "--using", "fake", "--role", "review", "--size", "L", "go",
        ]);
        let idle = parsed(&["scout", "--using", "fake"]);
        let here = Asker {
            slot: "main",
            session: "ours",
        };
        let mint = |parsed, caller, asker| {
            super::mint_assignment(&dir, parsed, caller, asker, Timestamp::now())
        };
        let opened = mint(&task, "lead", Some(here)).expect("an assignment");
        assert_eq!(
            (opened.asker.as_str(), opened.asker_slot.as_str()),
            ("lead", "main")
        );
        assert_eq!((opened.role, opened.size), (Role::Review, Size::L));
        assert_eq!(mint(&idle, "lead", Some(here)), None, "no task");
        assert_eq!(mint(&task, "", Some(here)), None, "no caller");
        assert_eq!(mint(&task, "lead", None), None, "no pane");
        let unslotted = Asker { slot: "", ..here };
        assert_eq!(mint(&task, "lead", Some(unslotted)), None, "no slot");
        let foreign = Asker {
            session: "theirs",
            ..here
        };
        assert_eq!(mint(&task, "lead", Some(foreign)), None, "another session");
    }

    // The assign record writes a class member only for a word a flag named.
    #[test]
    fn the_assignment_record_names_each_class_member_only_when_a_flag_did() {
        let dir = std::path::PathBuf::from("/tmp/ae-assignclass/ours");
        let record = |flag: &str, word: &str| {
            let words: Vec<String> = ["scout", "--using", "fake", flag, word, "go"]
                .iter()
                .map(|word| (*word).to_owned())
                .collect();
            let parsed = super::parse(&words).expect("a classed spawn");
            let here = super::Asker {
                slot: "main",
                session: "ours",
            };
            let opened =
                super::mint_assignment(&dir, &parsed, "lead", Some(here), Timestamp::now())
                    .expect("an assignment");
            super::assignment_line(
                &dir,
                &opened,
                "scout",
                "spawned.0",
                "33333333-3333-4333-8333-333333333333",
                "go",
                Timestamp::now(),
            )
        };
        let role = record("--role", "review");
        assert!(role.contains(r#""assign_role":"review""#), "{role}");
        assert!(!role.contains("assign_size"), "{role}");
        let size = record("--size", "M");
        assert!(size.contains(r#""assign_size":"M""#), "{size}");
        assert!(!size.contains("assign_role"), "{size}");
    }

    // Only a Done rollback proves the seat removed; every kept or superseded
    // verdict leaves a spawn's assignment open.
    #[test]
    fn only_a_done_rollback_proves_the_seat_removed() {
        use super::RollbackVerdict;
        use crate::watchdog_glue::KillOutcome;
        assert!(RollbackVerdict::Done.seat_removed());
        for kept in [
            RollbackVerdict::SeatKept("meta locked".to_owned()),
            RollbackVerdict::PaneKept(KillOutcome::Unreadable),
            RollbackVerdict::UnstampedKept(KillOutcome::KillFailed("busy".to_owned())),
            RollbackVerdict::Superseded,
        ] {
            assert!(!kept.seat_removed(), "{kept:?}");
        }
    }

    // #194 T4: a rollback over a refused kill keeps the seat but still drops
    // the launch artifacts; the tail names the pane. A dead socket reads
    // Unreadable with no tmux.
    #[test]
    fn rollback_over_a_refused_kill_keeps_the_seat_and_drops_artifacts() {
        let dir =
            std::path::PathBuf::from(format!("/tmp/ae-rollbackref.{}.t4", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch dir");
        std::fs::write(dir.join("meta"), "seat.spawned.0=scout\n").expect("a meta");
        std::fs::write(dir.join("brief-retry.spawned.0.rec"), "held").expect("a retry record");
        crate::run::publish_prompt(&dir, "spawned.0", "held brief").expect("a prompt file");
        let facts = super::Facts {
            session: "ours".to_owned(),
            work_dir: String::new(),
            origin: String::new(),
            mode: String::new(),
            main_pane: String::new(),
            server: crate::inventory::ServerId::Selected(crate::meta::Selector::Socket(
                dir.join("no-such-socket"),
            )),
            global: None,
            local: None,
        };
        let mut err = Vec::new();
        let verdict = super::rollback(&dir, &facts, &proof(None), "%99", "scout", true, &mut err)
            .expect("a verdict");
        assert!(
            matches!(verdict, super::RollbackVerdict::PaneKept(_)),
            "{verdict:?}"
        );
        let meta = std::fs::read_to_string(dir.join("meta")).unwrap_or_default();
        assert!(meta.contains("seat.spawned.0=scout"), "{meta}");
        assert!(
            !crate::run::prompt_file(&dir, "spawned.0").exists(),
            "the prompt file is dropped"
        );
        assert!(
            !dir.join("brief-retry.spawned.0.rec").exists(),
            "the retry record is dropped"
        );
        let tail = super::rollback_tail(&verdict, "%99", "scout", "ours");
        assert!(
            tail.contains("%99") && tail.contains("NOT fully rolled back"),
            "{tail}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A rollback removes the seat THIS spawn created, never a successor that a
    // concurrent retire plus re-spawn landed on the same slot under the name.
    #[test]
    fn rollback_leaves_a_successor_on_the_same_slot_alone() {
        let dir = std::path::PathBuf::from(format!("/tmp/ae-rollbacksucc.{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch dir");
        let successor = "seat.spawned.0=scout\nlaunch_id.spawned.0=second\n";
        std::fs::write(dir.join("meta"), successor).expect("a meta");
        let artifacts = [
            crate::run::started_marker(&dir, "spawned.0"),
            crate::run::prompt_file(&dir, "spawned.0"),
            dir.join("brief-retry.spawned.0.rec"),
        ];
        for artifact in &artifacts {
            std::fs::write(artifact, "the successor's").expect("an artifact");
        }
        let facts = super::Facts {
            session: "ours".to_owned(),
            work_dir: String::new(),
            origin: String::new(),
            mode: String::new(),
            main_pane: String::new(),
            server: crate::inventory::ServerId::Selected(crate::meta::Selector::Socket(
                dir.join("no-such-socket"),
            )),
            global: None,
            local: None,
        };
        let (mut err, seat) = (Vec::new(), proof(Some("first")));
        let verdict = super::rollback(&dir, &facts, &seat, "", "scout", true, &mut err);
        let meta = std::fs::read_to_string(dir.join("meta")).unwrap_or_default();
        let kept = artifacts.iter().all(|artifact| artifact.exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(meta, successor, "{verdict:?}");
        assert!(kept, "the successor's artifacts are its own");
        assert!(
            matches!(verdict, Ok(super::RollbackVerdict::Superseded)),
            "{verdict:?}"
        );
    }

    // #194 I4 + N-2: the tail names what the rollback left behind — never
    // "rolled back" over a leftover, and no retire promise on a stamp
    // mismatch (an unstamped pane is not retire's to take).
    #[test]
    fn rollback_tail_names_what_the_rollback_left_behind() {
        use super::RollbackVerdict;
        use crate::watchdog_glue::KillOutcome;
        let tail = |verdict: &RollbackVerdict| super::rollback_tail(verdict, "%9", "scout", "ours");
        assert_eq!(tail(&RollbackVerdict::Done), "— spawn rolled back.");
        for (label, verdict, needles, banned) in [
            (
                "seat",
                RollbackVerdict::SeatKept("locked".to_owned()),
                vec![
                    "NOT fully rolled back",
                    "pane is gone",
                    "seat of 'scout' is kept",
                    "locked",
                    "'retire scout'",
                ],
                vec![],
            ),
            (
                "unreadable",
                RollbackVerdict::PaneKept(KillOutcome::Unreadable),
                vec![
                    "NOT fully rolled back",
                    "%9",
                    "its owner could not be read",
                    "retry the removal",
                ],
                vec![],
            ),
            (
                "session",
                RollbackVerdict::PaneKept(KillOutcome::WrongSession("theirs".to_owned())),
                vec!["theirs", "not 'ours'", "by hand"],
                vec!["retry the removal"],
            ),
            (
                "agent",
                RollbackVerdict::PaneKept(KillOutcome::WrongAgent(String::new())),
                vec!["<unstamped>", "by hand"],
                vec!["retry the removal"],
            ),
            (
                "unstamped",
                RollbackVerdict::UnstampedKept(KillOutcome::Unreadable),
                vec!["NOT fully rolled back", "%9", "by hand"],
                vec!["retry the removal"],
            ),
            (
                "superseded",
                RollbackVerdict::Superseded,
                vec!["rolled back", "new seat holds 'scout'", "untouched"],
                vec!["NOT", "'retire scout'"],
            ),
        ] {
            let tail = tail(&verdict);
            for needle in needles {
                assert!(tail.contains(needle), "{label}: {tail}");
            }
            for ban in banned {
                assert!(!tail.contains(ban), "{label}: {tail}");
            }
        }
    }

    // #194 N-3: a preserve teardown over a refused kill appends the pane
    // clause; a clean kill appends nothing.
    #[test]
    fn preserve_clause_names_a_refused_pane_only() {
        use crate::watchdog_glue::KillOutcome;
        assert_eq!(
            super::preserve_clause(Some(&KillOutcome::Unreadable), "%9", "scout", "ours"),
            Some(" The pane %9 could not be removed (its owner could not be read).".to_owned())
        );
        assert_eq!(
            super::preserve_clause(Some(&KillOutcome::Killed), "%9", "scout", "ours"),
            None
        );
        assert_eq!(super::preserve_clause(None, "%9", "scout", "ours"), None);
    }

    /// A scratch session dir whose meta carries `token` as the slot's launch
    /// id, or no token row at all when it is empty.
    fn seat(tag: &str, token: &str) -> std::path::PathBuf {
        let dir =
            std::path::PathBuf::from(format!("/tmp/ae-spawnrec.{}.{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok(), "a scratch dir");
        let meta = match token {
            "" => "mode=local\n".to_owned(),
            token => format!("launch_id.spawned.1={token}\n"),
        };
        assert!(std::fs::write(dir.join("meta"), meta).is_ok(), "a meta");
        dir
    }

    fn undelivered<'a>(dir: &'a std::path::Path, actor: &'a str) -> Undelivered<'a> {
        Undelivered {
            dir,
            name: "scribe",
            slot: "spawned.1",
            pane: "%105",
            brief: "build the thing",
            actor,
            now: Timestamp::from_epoch(1_789_100_000),
        }
    }

    fn refused_brief(tag: &str, token: &str, recovery: BriefRecovery, blocked: bool) -> String {
        let dir = seat(tag, token);
        let refusal = super::BriefRefusal {
            reason: "brief refused".to_owned(),
            recovery,
            blocker: blocked.then(|| crate::deliver::PaneBlocker::Question("Continue?".to_owned())),
        };
        let mut err = Vec::new();
        super::report_undelivered(&undelivered(&dir, "lead"), &refusal, &mut err).expect("report");
        let text = String::from_utf8(err).expect("text");
        let _ = std::fs::remove_dir_all(&dir);
        text.replace(&dir.display().to_string(), "/session")
    }

    fn another_profile(text: &str) {
        let (before, commands) = text
            .split_once("/session/retire scribe ")
            .unwrap_or_else(|| panic!("{text}"));
        let condition = before.to_ascii_lowercase();
        assert!(
            condition.lines().any(|line| line.contains("if ")
                && line.contains("answer")
                && [
                    "nobody",
                    "no one",
                    "cannot",
                    "can't",
                    "no person",
                    "no human"
                ]
                .iter()
                .any(|word| line.contains(*word))),
            "{text}"
        );
        let (retire, spawn) = commands
            .split_once("/session/spawn scribe --using ")
            .unwrap_or_else(|| panic!("{text}"));
        let args = crate::words::split(retire.lines().next().expect("retire arguments"), &|_| None)
            .expect("words");
        assert!(
            matches!(args.as_slice(), [flag, reason] if flag == "--drop-owed" && !reason.trim().is_empty()),
            "{text}"
        );
        let command = spawn
            .lines()
            .next()
            .expect("profile and task")
            .to_ascii_lowercase();
        assert!(
            command.contains("task") || command.contains("brief"),
            "{text}"
        );
        assert!(
            command.contains("profile") && !command.contains("undelivered."),
            "{text}"
        );
        assert!(
            !spawn.contains("undelivered.") && !spawn.contains("$(cat") && !spawn.contains("$(<"),
            "{text}"
        );
    }

    #[test]
    fn leftovers203_a_recorded_question_offers_a_way_out_when_nobody_can_answer() {
        let text = refused_brief("owed-question", "tok-1", BriefRecovery::Resend, true);
        assert!(
            text.contains("RECORDED") && text.contains("brief-gave-up"),
            "{text}"
        );
        another_profile(&text);
    }

    #[test]
    fn leftovers203_an_unrecorded_question_keeps_the_pane_step_and_offers_a_way_out() {
        let text = refused_brief("bare-question", "", BriefRecovery::Resend, true);
        assert!(
            text.contains("will NOT be retried") && text.contains("Answer or close it in the pane"),
            "{text}"
        );
        assert!(text.contains("/session/send scribe"), "{text}");
        another_profile(&text);
    }

    #[test]
    fn leftovers203_only_a_blocked_resend_can_suggest_another_profile() {
        let gone = refused_brief("gone-question", "tok-1", BriefRecovery::Retire, true);
        assert!(
            !gone.contains("--using") && !gone.contains("/spawn "),
            "{gone}"
        );
        for (recovery, blocked) in [
            (BriefRecovery::Inspect, true),
            (BriefRecovery::InspectKept, true),
            (BriefRecovery::Superseded, true),
            (BriefRecovery::Resend, false),
        ] {
            for token in ["tok-1", ""] {
                let text = refused_brief("no-change", token, recovery, blocked);
                assert!(
                    !text.contains("/retire ")
                        && !text.contains("/spawn ")
                        && !text.contains("--using"),
                    "{text}"
                );
            }
        }
    }

    /// A record is written only where a retry could ever work, and the reason
    /// is RETURNED whenever one was not — so the advice printed beside it says
    /// the true thing instead of promising a retry nobody will make.
    #[test]
    fn a_record_is_written_only_when_a_retry_could_work_and_says_so_when_it_is_not() {
        let refuses = |tag: &str, token: &str, recovery, reason: &str| {
            let dir = seat(tag, token);
            assert_eq!(
                record_for_retry(&undelivered(&dir, "lead"), recovery),
                Some(reason.to_owned())
            );
            assert!(crate::brief_retry::read(&dir, "spawned.1").is_none());
            let _ = std::fs::remove_dir_all(&dir);
        };
        // A PROVEN-DEAD seat: its pane is a shell, so no gate could ever pass.
        refuses("gone", "tok-1", BriefRecovery::Retire, "the seat is gone");
        // Text that reached an unproven pane may be staged or submitted there.
        let kept = "the brief may already be staged or submitted";
        refuses("kept", "tok-1", BriefRecovery::InspectKept, kept);
        // NO LAUNCH TOKEN is no incarnation key, and a record without one could
        // be weighed against whoever holds the slot later.
        let tokenless = "the seat has no recorded launch token";
        refuses("tokenless", "", BriefRecovery::Resend, tokenless);

        // A LIVE-ISH recovery gets one, and it reads back — for an agent actor
        // and for the unverified spelling alike, since both reach a marker.
        for actor in ["lead", crate::deliver::UNVERIFIED] {
            let dir = seat(actor, "tok-1");
            let refusal = record_for_retry(&undelivered(&dir, actor), BriefRecovery::Resend);
            assert_eq!(refusal, None, "a record should have been published");
            let record = crate::brief_retry::read(&dir, "spawned.1")
                .expect("a record")
                .expect("a readable record");
            assert_eq!(record.actor, actor);
            assert_eq!(record.launch_id, "tok-1");
            assert_eq!(record.attempts, 0);
            assert_eq!(record.reference, "spawn-spawned.1");
            // THE MARKER IS NOT STORED: the body is the brief alone, and
            // `deliver` stamps `brief(<actor>)` from the actor above.
            assert_eq!(record.body, "build the thing");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A brief refused before its paste for its pane's liveness: a proven
    /// death retires the seat; an unproven or obscured pane is inspected,
    /// never retired. The reason names a body only when the refusal stored
    /// one, so a refusal before the store names no empty path.
    #[test]
    fn a_pre_paste_liveness_refusal_retires_only_a_proven_death_and_names_only_a_stored_body() {
        use super::{BRIEF_REFUSED_DEAD, liveness_refusal};
        use crate::deliver::Failure;
        assert_eq!(
            liveness_refusal(&Failure::DeadPane),
            (BRIEF_REFUSED_DEAD.to_owned(), BriefRecovery::Retire)
        );
        let (reason, recovery) = liveness_refusal(&Failure::Obscured);
        assert_eq!(recovery, BriefRecovery::Inspect);
        assert!(reason.contains("process table does not show"), "{reason}");
        assert!(reason.contains("NOTHING was pasted"), "{reason}");
        assert!(!reason.contains("Body preserved"), "{reason}");
        let (reason, recovery) = liveness_refusal(&Failure::Unproven {
            body_file: "/m/body.txt".to_owned(),
        });
        assert_eq!(recovery, BriefRecovery::Inspect);
        assert!(
            reason.ends_with("Body preserved at /m/body.txt"),
            "{reason}"
        );
        let (reason, _) = liveness_refusal(&Failure::Unproven {
            body_file: String::new(),
        });
        assert!(!reason.contains("Body preserved"), "{reason}");
    }

    /// A seat that died or lost its proof after its brief reached it: the reason
    /// names the pane's stage and body, warns about the shell, and neither
    /// claims nothing was pasted nor advises to send it again.
    #[test]
    fn a_late_liveness_refusal_advises_retirement_or_inspection_and_no_send() {
        use super::{gone_refusal, late_refusal, report_undelivered};
        use crate::deliver::{PaneLiveness, Stage};
        assert!(late_refusal(PaneLiveness::Alive, Stage::Entered, "/b").is_none());
        for (liveness, stage, recovery, advice) in [
            (
                PaneLiveness::Dead,
                Stage::Pasted,
                BriefRecovery::Retire,
                "the agent is GONE",
            ),
            (
                PaneLiveness::Unproven,
                Stage::Entered,
                BriefRecovery::InspectKept,
                "inspect the seat",
            ),
            (
                PaneLiveness::Obscured,
                Stage::Entered,
                BriefRecovery::InspectKept,
                "inspect the seat",
            ),
        ] {
            let refusal = late_refusal(liveness, stage, "/m/body.txt").expect("a refusal");
            assert_eq!(refusal.recovery, recovery);
            assert_eq!(
                refusal.reason,
                gone_refusal(liveness, stage, "/m/body.txt").reason
            );
            assert!(
                refusal.reason.contains(stage.clause()),
                "{}",
                refusal.reason
            );
            assert!(refusal.reason.contains("/m/body.txt"), "{}", refusal.reason);
            let dir = seat("late", "tok-1");
            let mut err = Vec::new();
            report_undelivered(&undelivered(&dir, "lead"), &refusal, &mut err).expect("the report");
            let report = String::from_utf8(err).expect("text");
            assert!(report.contains(advice), "{report}");
            let lower = report.to_lowercase();
            // chipmark K5: a brief that may stand in the pane is not sent again.
            if recovery == BriefRecovery::InspectKept {
                assert!(refusal.reason.contains("do not send"), "{}", refusal.reason);
            }
            assert!(!lower.contains("nothing was pasted"), "{report}");
            assert!(!lower.contains("re-send"), "{report}");
            assert!(!lower.contains("send to the existing agent"), "{report}");
            assert!(crate::brief_retry::read(&dir, "spawned.1").is_none());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Retiring a seat CANCELS its undelivered brief: there is nobody left for
    /// it to be delivered to, and a record that outlived its seat would be
    /// weighed against whoever takes the slot next.
    #[test]
    fn retiring_a_seat_cancels_the_brief_it_never_received() {
        let dir = seat("retire", "tok-1");
        assert_eq!(
            record_for_retry(&undelivered(&dir, "lead"), BriefRecovery::Resend),
            None
        );
        assert!(crate::brief_retry::read(&dir, "spawned.1").is_some());

        drop_launch_artifacts(&dir, "spawned.1");
        assert!(
            crate::brief_retry::read(&dir, "spawned.1").is_none(),
            "a retired seat's record must be gone"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A live private tmux server (socket-pinned, never ambient) plus a
    /// session dir shaped for the spawn seam. First in-module tmux rig:
    /// every server round-trip goes through the existing transport door,
    /// so no new process site is added.
    struct TmuxRig {
        scratch: std::path::PathBuf,
        dir: std::path::PathBuf,
        sock: std::path::PathBuf,
        session: String,
    }

    impl TmuxRig {
        fn server(&self) -> crate::inventory::ServerId {
            crate::inventory::ServerId::Selected(crate::meta::Selector::Socket(self.sock.clone()))
        }

        fn new(tag: &str, session: &str, fake_bin: &str) -> Self {
            use std::os::unix::fs::PermissionsExt as _;
            use std::sync::atomic::{AtomicUsize, Ordering};
            static N: AtomicUsize = AtomicUsize::new(0);
            let scratch = std::env::temp_dir().join(format!(
                "ae-spawn-tmux-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&scratch);
            std::fs::create_dir_all(&scratch).expect("scratch");
            let dir = scratch.join("sess");
            std::fs::create_dir(&dir).expect("session dir");
            let sock = scratch.join("tmux.sock");
            let rig = Self {
                scratch,
                dir,
                sock,
                session: session.to_owned(),
            };
            let argv = crate::session_tmux::argv(
                &rig.server(),
                &crate::session_tmux::Op::NewSession {
                    name: session,
                    work_dir: rig.scratch.to_str().unwrap(),
                },
            );
            let (ok, pane) = crate::transport::run_tmux_op(&argv);
            assert!(ok, "a live private server");
            let main_pane = pane.trim().to_owned();
            assert!(!main_pane.is_empty(), "a main pane id");
            let bin = rig.scratch.join("bin");
            std::fs::create_dir(&bin).expect("bin");
            let fake = bin.join(fake_bin);
            std::fs::write(&fake, "#!/bin/sh\nexit 0\n").expect("fake tool");
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("exec");
            let config = rig.scratch.join("config");
            std::fs::write(&config, format!("[profiles]\nfake = {}\n", fake.display()))
                .expect("config");
            std::fs::write(
                rig.dir.join("meta"),
                format!(
                    "session={session}\nwork_dir={}\nmode=local\nconfig={}\nmain_pane={main_pane}\n\
                     tmux_server_kind=socket\ntmux_server={}\nschema=2\nseat.main=lead\n\
                     profile.main=fake\n",
                    rig.scratch.display(),
                    config.display(),
                    rig.sock.display(),
                ),
            )
            .expect("a v2 meta");
            rig
        }

        fn meta(&self) -> String {
            std::fs::read_to_string(self.dir.join("meta")).expect("meta")
        }

        fn pane_cwd(&self, pane: &str) -> String {
            use std::time::{Duration, Instant};

            // The bound of the shell witness. A passing run spends almost none
            // of it, and a slow exec must not be a new way to fail.
            const SHELL_WAIT: Duration = Duration::from_mins(1);

            // Opening a window returns before its child has exec'd, and tmux 3.6
            // puts a systemd round trip (StartTransientUnit, up to 1 s) ahead of
            // the child's chdir and exec. Until then the pane reads `tmux` in
            // the SERVER's directory: a real, non-empty cwd, and the wrong one.
            // Wait for the witness, never for the expected path: chdir precedes
            // exec, so once the probe reads a shell the cwd is settled, and the
            // caller still rejects a wrong cwd at once. The names are written
            // out because the product's classifier also calls an empty command
            // a shell.
            let server = self.server();
            let deadline = Instant::now() + SHELL_WAIT;
            loop {
                let probe = crate::transport::observe_pane_probe(&server, pane);
                let settled = probe.as_ref().is_some_and(|probe| {
                    probe.pid.is_some()
                        && matches!(
                            probe.command.trim(),
                            "sh" | "bash" | "dash" | "zsh" | "fish"
                        )
                });
                if settled
                    && let Some(cwd) = crate::transport::observe_pane_current_path(&server, pane)
                {
                    return cwd;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    let pid = probe.as_ref().and_then(|probe| probe.pid);
                    let command = probe.as_ref().map(|probe| probe.command.as_str());
                    let dead = crate::transport::observe_pane_dead(&server, pane);
                    let path = crate::transport::observe_pane_current_path(&server, pane);
                    panic!(
                        "pane cwd unsettled after {SHELL_WAIT:?}: pane={pane} path={path:?} \
                         pane_probe_observed={} pane_pid={pid:?} pane_dead={dead:?} \
                         pane_current_command={command:?}",
                        probe.is_some()
                    );
                }
                std::thread::sleep(Duration::from_millis(20).min(remaining));
            }
        }
    }

    impl Drop for TmuxRig {
        fn drop(&mut self) {
            let server = self.server();
            if let Some(id) = crate::transport::observe_session_id(&server, &self.session) {
                let _ = crate::transport::kill_session(&server, &id);
            }
            let _ = std::fs::remove_dir_all(&self.scratch);
        }
    }

    // B2-spawn I1: omitted-None runs lifecycle-to-stamped-pane; no
    // work_dir row. The prompt rides argv (grok is UserTurn AND
    // capture-free, so no paste is owed, no fake TUI is needed, and no
    // capture child or vendor-store read can escape the rig). This proves
    // the seam's own stamp, not a harness launch — tests/it/spawn owns
    // actual core/tool launch.
    #[test]
    fn tmux_omitted_none_spawns_without_a_target_row() {
        let rig = TmuxRig::new("none", "ae-tmux-none", "grok");
        let tail = ["scout", "--using", "fake", "do the thing"]
            .iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let rc = super::run_spawn_inner(
            &rig.dir,
            &tail,
            "",
            Timestamp::now(),
            &mut out,
            &mut err,
            None,
            None,
            &rig.scratch,
        )
        .expect("spawn runs");
        assert_eq!(rc, 0, "stderr: {}", String::from_utf8_lossy(&err));
        let meta = rig.meta();
        assert!(meta.contains("seat.spawned.0=scout\n"), "{meta}");
        assert!(!meta.contains("work_dir."), "{meta}");
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert!(
            slots
                .iter()
                .any(|seen| seen.slot == "spawned.0" && seen.agent == "scout"),
            "a live pane stamped spawned.0/scout: {slots:?}"
        );
    }

    // B2-spawn I2: the spawned pane starts at the recorded target. The
    // cwd is read directly through the test-only pane observer.
    #[test]
    fn tmux_spawned_pane_starts_at_the_recorded_target() {
        let rig = TmuxRig::new("target", "ae-tmux-target", "grok");
        let target = rig.scratch.join("repo");
        std::fs::create_dir(&target).unwrap();
        let canon = std::fs::canonicalize(&target).unwrap();
        let state = rig.scratch.join("state");
        std::fs::create_dir(&state).unwrap();
        let tail: Vec<String> = ["scout", "--using", "fake", "go"]
            .iter()
            .map(|w| (*w).to_owned())
            .collect();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let rc = super::run_spawn_inner(
            &rig.dir,
            &tail,
            "",
            Timestamp::now(),
            &mut out,
            &mut err,
            Some(target.as_path()),
            Some(state.as_path()),
            &rig.scratch,
        )
        .expect("spawn runs");
        assert_eq!(rc, 0, "stderr: {}", String::from_utf8_lossy(&err));
        let meta = rig.meta();
        assert!(
            meta.contains(&format!("work_dir.spawned.0={}\n", canon.display())),
            "{meta}"
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        let pane = slots
            .iter()
            .find(|seen| seen.slot == "spawned.0")
            .expect("pane")
            .pane
            .clone();
        // The pane's cwd, read directly once its shell is up; unsettled after
        // the shell-witness bound hard-fails.
        let cwd = rig.pane_cwd(&pane);
        assert_eq!(cwd, canon.to_str().unwrap());
    }

    #[test]
    fn worktree_options_end_at_the_prompt_and_require_a_branch() {
        let parse =
            |args: &[&str]| super::parse(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        let Ok(parsed) = parse(&[
            "scout",
            "--using=fake",
            "--worktree",
            "old",
            "--worktree=topic",
            "--base",
            "main",
            "--base=HEAD~1",
            "--",
            "--worktree",
            "task",
        ]) else {
            panic!("valid worktree options");
        };
        assert_eq!(parsed.worktree.as_deref(), Some("topic"));
        assert_eq!(parsed.base.as_deref(), Some("HEAD~1"));
        assert_eq!(parsed.prompt, "--worktree task");
        for bad in [
            &["--worktree"][..],
            &["--worktree="],
            &["--base", "main"],
            &["--worktree=b", "--base", "--"],
            &["--worktree=b", "--dir=/tmp"],
        ] {
            assert!(parse(&[&["scout", "--using=fake"][..], bad].concat()).is_err());
        }
    }

    /// Every option may also follow the prompt: the same words in another order are the same
    /// request or the same refusal, and the last option of a kind wins. Every row is judged, so
    /// one run names each wrong one.
    #[test]
    fn options_after_the_prompt_mean_what_they_mean_before_it() {
        type Parts<'a> = &'a [&'a [&'a str]];
        let parse =
            |args: &[&str]| super::parse(&args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        let class = ["--role", "judge", "--size=L", "--dir", "/w/repo", "--fast"];
        let tree = ["--worktree", "topic", "--base=main"];
        let slim = ["--slim", "--mcp", "notes", "--skill=plan"];
        let son = ["--using", "son"];
        let rows: [(Parts<'_>, Parts<'_>); 9] = [
            (&[&["Read a.md"], &son], &[&son, &["Read a.md"]]),
            (
                &[&["Read", "--using=son", "a.md"]],
                &[&son, &["Read", "a.md"]],
            ),
            (&[&["--using", "old", "go"], &son], &[&son, &["go"]]),
            (&[&["go"], &class, &son], &[&class, &son, &["go"]]),
            (&[&["go"], &tree, &son], &[&tree, &son, &["go"]]),
            (&[&["go"], &slim, &son], &[&slim, &son, &["go"]]),
            (&[&["go", "--using"]], &[&["--using"]]),
            (
                &[&["go"], &son, &["--role", "x"]],
                &[&son, &["--role", "x"]],
            ),
            (
                &[&["go"], &son, &["--fast", "--no-fast"]],
                &[&son, &["--fast", "--no-fast"]],
            ),
        ];
        let mut wrong = Vec::new();
        for (after, before) in rows {
            let [got, want] =
                [after, before].map(|parts| parse(&[&["docs"][..], &parts.concat()].concat()));
            if got != want {
                wrong.push((after, got, want));
            }
        }
        assert!(wrong.is_empty(), "(argv, got, want): {wrong:#?}");
    }

    /// Behind a `--` nothing is an option, also when it stands inside the prompt.
    #[test]
    fn a_double_dash_inside_the_prompt_keeps_what_follows_as_text() {
        let tail = ["docs", "--using", "son", "go", "--", "--role", "judge"];
        let parsed = super::parse(&tail.map(str::to_owned)).expect("a prompt with a double dash");
        assert_eq!(parsed.prompt, "go -- --role judge");
        assert_eq!(parsed.role, super::Role::Unclassified);
    }

    /// `--dir <absolute path>` is one more option of the same grammar as
    /// `--using`: either spelling, any order before `--`, and never read out of
    /// the prompt.
    #[test]
    fn the_dir_flag_parses_in_either_spelling_and_wants_an_absolute_path() {
        let words = |items: &[&str]| -> Vec<String> {
            items.iter().map(|item| (*item).to_owned()).collect()
        };
        let parsed = super::parse(&words(&[
            "scout", "--using", "fake", "--dir", "/w/repo", "go", "now",
        ]))
        .expect("a spaced --dir");
        assert_eq!(parsed.dir.as_deref(), Some("/w/repo"));
        assert_eq!(
            parsed.prompt, "go now",
            "the flag is not part of the prompt"
        );
        let parsed = super::parse(&words(&["scout", "--dir=/w/repo", "--using=fake", "go"]))
            .expect("the joined spelling, in the other order");
        assert_eq!(parsed.dir.as_deref(), Some("/w/repo"));
        assert_eq!(parsed.profile, "fake");
        assert_eq!(parsed.prompt, "go");
        let parsed = super::parse(&words(&["scout", "--using", "fake", "go"])).expect("no --dir");
        assert_eq!(
            parsed.dir, None,
            "a spawn without --dir inherits, as before"
        );
        let parsed = super::parse(&words(&[
            "scout", "--using", "fake", "--", "--dir", "/x", "now",
        ]))
        .expect("after --");
        assert_eq!(parsed.dir, None, "after `--` the words are the prompt");
        assert_eq!(parsed.prompt, "--dir /x now");

        for (tail, why) in [
            (
                &["scout", "--using", "fake", "--dir", "repo"][..],
                "not an absolute path",
            ),
            (
                &["scout", "--using", "fake", "--dir=./repo"][..],
                "absolute",
            ),
            (&["scout", "--using", "fake", "--dir="][..], "absolute"),
            (&["scout", "--using", "fake", "--dir"][..], "--dir requires"),
        ] {
            let refused = super::parse(&words(tail)).expect_err("a bad --dir refuses");
            assert!(refused.contains(why), "{tail:?}: {refused}");
        }
    }

    /// `--role` and `--size` are two more options of that grammar: either
    /// spelling, any order before `--`, every occurrence validated and the last
    /// one kept.
    #[test]
    fn the_class_flags_parse_in_either_spelling_and_admit_their_sets_only() {
        use super::{Role, Size};
        let words = |items: &[&str]| -> Vec<String> {
            items.iter().map(|item| (*item).to_owned()).collect()
        };
        let parse = |tail: &[&str]| super::parse(&words(tail));
        let class = |tail: &[&str]| {
            let parsed = parse(tail).expect("a classed spawn");
            (parsed.role, parsed.size, parsed.prompt)
        };
        assert_eq!(
            class(&["scout", "--using", "fake", "go"]),
            (Role::Unclassified, Size::Unclassified, "go".to_owned())
        );
        assert_eq!(
            class(&[
                "scout",
                "--role",
                "navigate",
                "--using=fake",
                "--size=L",
                "go",
                "now"
            ]),
            (Role::Navigate, Size::L, "go now".to_owned())
        );
        assert_eq!(
            class(&[
                "scout",
                "--role=build",
                "--size",
                "S",
                "--using",
                "fake",
                "--role",
                "chore",
            ]),
            (Role::Chore, Size::S, String::new())
        );
        assert_eq!(
            class(&[
                "scout", "--using", "fake", "--", "--role", "judge", "--size", "XL"
            ]),
            (
                Role::Unclassified,
                Size::Unclassified,
                "--role judge --size XL".to_owned()
            )
        );
        assert_eq!(
            class(&["scout", "--using", "fake", "go --role judge"]).2,
            "go --role judge"
        );

        let roles = "build, review, navigate, chore, research, judge";
        let sizes = "S, M, L";
        for (tail, refusal) in [
            (
                &["--role", "triage"][..],
                format!("Error: --role 'triage' is not one of {roles}."),
            ),
            (
                &["--role=Build"][..],
                format!("Error: --role 'Build' is not one of {roles}."),
            ),
            (
                &["--role", "unclassified"][..],
                format!("Error: --role 'unclassified' is not one of {roles}."),
            ),
            (
                &["--role="][..],
                format!("Error: --role '' is not one of {roles}."),
            ),
            (
                &["--role"][..],
                format!("Error: --role requires one of {roles}."),
            ),
            (
                &["--size", "m"][..],
                format!("Error: --size 'm' is not one of {sizes}."),
            ),
            (
                &["--size"][..],
                format!("Error: --size requires one of {sizes}."),
            ),
            (
                &["--size", "XL", "--size", "S"][..],
                format!("Error: --size 'XL' is not one of {sizes}."),
            ),
        ] {
            let mut argv = vec!["scout", "--using", "fake"];
            argv.extend_from_slice(tail);
            assert_eq!(parse(&argv), Err(refusal), "{tail:?}");
        }
        // A word that only begins like a flag is the start of the prompt.
        assert_eq!(
            class(&["scout", "--using", "fake", "--roles", "x"]).2,
            "--roles x"
        );
    }

    // A class flag on a spawn that opens no assignment is recorded nowhere, and
    // the spawn says so once; without the flags it stays silent.
    #[test]
    fn tmux_a_class_flag_without_an_assignment_says_it_is_not_recorded() {
        const LINE: &str = "ae: --role/--size not recorded: this spawn opens no assignment.";
        let rig = TmuxRig::new("noclass", "ae-tmux-noclass", "grok");
        let spawn = |tail: &[&str]| {
            let tail: Vec<String> = tail.iter().map(|word| (*word).to_owned()).collect();
            let mut out = Vec::new();
            let mut err = Vec::new();
            let rc = super::run_spawn_inner(
                &rig.dir,
                &tail,
                "",
                Timestamp::now(),
                &mut out,
                &mut err,
                None,
                None,
                &rig.scratch,
            )
            .expect("spawn runs");
            let err = String::from_utf8_lossy(&err).into_owned();
            assert_eq!(rc, 0, "stderr: {err}");
            err
        };
        let said = spawn(&["scout", "--using", "fake", "--size", "S", "go"]);
        assert_eq!(
            said.lines().filter(|line| *line == LINE).count(),
            1,
            "{said}"
        );
        let silent = spawn(&["second", "--using", "fake", "go"]);
        assert!(!silent.contains(LINE), "{silent}");
        let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
        assert!(!events.contains("assign_"), "{events}");
    }

    // The advisory comes after the seat is published: a stderr that refuses it
    // must not end the spawn before the pane starts.
    #[test]
    fn tmux_a_refused_class_advisory_never_stops_the_spawn() {
        struct Closed;
        impl std::io::Write for Closed {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let rig = TmuxRig::new("noadvice", "ae-tmux-noadvice", "grok");
        let tail = ["scout", "--using", "fake", "--role", "build", "go"]
            .map(str::to_owned)
            .to_vec();
        let mut out = Vec::new();
        let rc = super::run_spawn_inner(
            &rig.dir,
            &tail,
            "",
            Timestamp::now(),
            &mut out,
            &mut Closed,
            None,
            None,
            &rig.scratch,
        );
        assert_eq!(rc.map_err(|why| why.kind()), Ok(0), "{}", rig.meta());
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert!(
            slots
                .iter()
                .any(|seen| seen.slot == "spawned.0" && seen.agent == "scout"),
            "a live pane stamped spawned.0/scout: {slots:?}"
        );
    }

    // The no-exit warning comes after the seat and its assignment are
    // published: a stderr that refuses it must still leave the assignment with
    // a pane that was handed its launch command.
    #[test]
    fn tmux_a_refused_cover_warning_never_strands_the_assignment() {
        let rig = TmuxRig::new("nocover", "ae-tmux-nocover", "grok");
        let config = rig.scratch.join("config");
        let mut body = std::fs::read_to_string(&config).expect("config");
        body.push_str("[workspace]\nauto_reseat = on\n");
        std::fs::write(&config, body).expect("auto reseat on");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let asker = super::Asker {
            slot: "main",
            session: super::session_name(&rig.dir),
        };
        let mut out = Vec::new();
        let mut err = Refusing::default();
        let rc = super::run_spawn_routed(
            &rig.dir,
            &tail,
            "lead",
            Some(asker),
            Timestamp::now(),
            &mut out,
            &mut err,
            None,
            None,
            &rig.scratch,
        );
        let said = String::from_utf8_lossy(&err.0).into_owned();
        assert!(
            said.contains("has no auto-reseat exit"),
            "the warning was written: {said:?}"
        );
        assert_eq!(rc.map_err(|why| why.kind()), Ok(0), "{}", rig.meta());
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert!(
            slots
                .iter()
                .any(|seen| seen.slot == "spawned.0" && seen.agent == "scout"),
            "a live pane stamped spawned.0/scout: {slots:?}"
        );
        let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
        for action in [crate::events::ASSIGN, crate::birth::BIRTH] {
            assert!(
                events.contains(&format!("\"action\":\"{action}\"")),
                "{action}: {events}"
            );
        }
    }

    /// One routed spawn of `scout` for `lead`, with a stderr that refuses every
    /// write: the exit status, what it tried to say, and the journal.
    fn refused_stderr_spawn(rig: &TmuxRig) -> (Result<u8, std::io::ErrorKind>, String, String) {
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let asker = super::Asker {
            slot: "main",
            session: super::session_name(&rig.dir),
        };
        let mut out = Vec::new();
        let mut err = Refusing::default();
        let rc = super::run_spawn_routed(
            &rig.dir,
            &tail,
            "lead",
            Some(asker),
            Timestamp::now(),
            &mut out,
            &mut err,
            None,
            None,
            &rig.scratch,
        );
        let said = String::from_utf8_lossy(&err.0).into_owned();
        let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
        (rc.map_err(|why| why.kind()), said, events)
    }

    fn journals(events: &str, action: &str) -> bool {
        events.contains(&format!("\"action\":\"{action}\""))
    }

    // The refusal line of a spawn that got no pane is written before the
    // assignment is settled.
    #[test]
    fn tmux_a_refused_pane_refusal_still_withdraws_the_assignment() {
        let rig = TmuxRig::new("nopanesaid", "ae-tmux-nopanesaid", "grok");
        let gone = rig.meta().replace(
            &format!("work_dir={}\n", rig.scratch.display()),
            &format!("work_dir={}\n", rig.scratch.join("gone").display()),
        );
        std::fs::write(rig.dir.join("meta"), gone).expect("a vanished work dir");
        let (rc, said, events) = refused_stderr_spawn(&rig);
        assert_eq!(rc, Ok(crate::state::EXIT_FAILED), "{said}");
        assert!(said.contains("The staged seat was released"), "{said}");
        assert!(!rig.meta().contains("spawned.0="), "{}", rig.meta());
        assert!(journals(&events, crate::events::ASSIGN), "{events}");
        assert!(journals(&events, crate::session::CANCEL), "{events}");
    }

    // The launch-turn branch rolls back, then its line is written before the
    // assignment is settled.
    #[test]
    fn tmux_a_refused_launch_turn_refusal_still_withdraws_the_assignment() {
        let rig = TmuxRig::new("noturnsaid", "ae-tmux-noturnsaid", "grok");
        std::fs::write(rig.dir.join("messages"), "not a directory").expect("the blocker");
        let (rc, said, events) = refused_stderr_spawn(&rig);
        assert_eq!(rc, Ok(crate::state::EXIT_FAILED), "{said}");
        assert!(said.contains("task body could not be stored"), "{said}");
        assert!(!rig.meta().contains("spawned.0="), "{}", rig.meta());
        assert!(journals(&events, crate::session::CANCEL), "{events}");
    }

    // A rollback whose pane kill is refused writes from inside the kill helper,
    // before it cleans the seat or the spawn settles. The hook renames the
    // session as the window opens, so the kill reads a foreign owner.
    #[test]
    fn tmux_a_refused_kill_diagnostic_never_stops_the_rollback() {
        let rig = TmuxRig::new("nokillsaid", "ae-tmux-nokillsaid", "grok");
        std::fs::write(rig.dir.join("messages"), "not a directory").expect("the blocker");
        let server = rig.server();
        assert!(
            crate::transport::publish_option(
                &server,
                crate::tmux::OptionScope::Session,
                &rig.session,
                "after-new-window[0]",
                &format!("rename-session -t ={} ae-tmux-moved", rig.session),
            ),
            "the hook is set"
        );
        let (rc, said, events) = refused_stderr_spawn(&rig);
        let (back, why) = crate::transport::run_tmux_op(&crate::session_tmux::argv(
            &server,
            &crate::session_tmux::Op::RenameSession {
                target: "ae-tmux-moved",
                name: &rig.session,
            },
        ));
        assert!(back, "the hook renamed the session: {why} {said}");
        assert_eq!(rc, Ok(crate::state::EXIT_FAILED), "{said}");
        assert!(said.contains("refusing to kill pane"), "{said}");
        assert!(said.contains("NOT fully rolled back"), "{said}");
        assert!(
            said.contains("stays open"),
            "the assignment settled: {said}"
        );
        assert!(
            rig.meta().contains("seat.spawned.0=scout"),
            "{}",
            rig.meta()
        );
        assert!(!journals(&events, crate::session::CANCEL), "{events}");
    }

    // The launch command is dispatched, so the spawn is owed its record however
    // the report of an undelivered brief fares. The rig dispatches the test
    // binary, not the fake tool, so the pane never reaches a composed box.
    #[test]
    fn tmux_a_refused_undelivered_report_still_records_the_spawn() {
        let rig = TmuxRig::new("nobriefsaid", "ae-tmux-nobriefsaid", "claude");
        let (rc, said, events) = refused_stderr_spawn(&rig);
        assert_eq!(rc, Ok(crate::state::EXIT_FAILED), "{said}");
        assert!(said.contains("SPAWN INCOMPLETE"), "{said}");
        for action in [
            crate::events::ASSIGN,
            super::SPAWN_ACTION,
            super::SPAWN_FAILED_ACTION,
        ] {
            assert!(journals(&events, action), "{action}: {events}");
        }
    }

    // The seat is live and the launch dispatched before the success line: a
    // stdout that refuses it still leaves the spawn recorded, and exits 0.
    #[test]
    fn tmux_a_refused_success_line_still_records_the_spawn() {
        let rig = TmuxRig::new("noyes", "ae-tmux-noyes", "grok");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let mut out = Refusing::default();
        let mut err = Vec::new();
        let rc = super::run_spawn_inner(
            &rig.dir,
            &tail,
            "",
            Timestamp::now(),
            &mut out,
            &mut err,
            None,
            None,
            &rig.scratch,
        );
        let said = String::from_utf8_lossy(&out.0).into_owned();
        assert!(said.starts_with("Spawned "), "the line was tried: {said:?}");
        assert_eq!(rc.map_err(|why| why.kind()), Ok(0), "{}", rig.meta());
        let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
        assert!(journals(&events, super::SPAWN_ACTION), "{events}");
    }

    // The seat is gone before retire's success line: a stdout that refuses it
    // still lets the closure reach the asker's ledger, and exits 0.
    #[test]
    fn tmux_a_refused_success_line_still_copies_the_retirement_closure() {
        use crate::tracked::{EventFields, event_line};

        let rig = TmuxRig::new("noyesretire", "ae-tmux-noyesretire", "grok");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let rc = super::run_spawn_inner(
            &rig.dir,
            &tail,
            "",
            Timestamp::now(),
            &mut out,
            &mut err,
            None,
            None,
            &rig.scratch,
        )
        .expect("spawn runs");
        assert_eq!(rc, 0, "{}", String::from_utf8_lossy(&err));
        let peer = rig.scratch.join("peer");
        std::fs::create_dir(&peer).expect("the asker's session dir");
        std::fs::write(peer.join("meta"), "session=peer\nschema=2\n").expect("its meta");
        let opening = event_line(&EventFields::new(
            Timestamp::from_epoch(1),
            "asker",
            "ask",
            "scout",
            "ask-peer",
            "main",
            "peer",
            "spawned.0",
            &rig.session,
            "question",
            "",
        ));
        for dir in [&rig.dir, &peer] {
            crate::store::open(dir)
                .append_event(&opening)
                .expect("the opening");
        }
        let tail = ["scout", super::DROP_OWED_FLAG, "gone"]
            .map(str::to_owned)
            .to_vec();
        let mut out = RefusingBeside::new(peer.join("events.jsonl"));
        let mut err = Vec::new();
        let rc = super::run_retire(&rig.dir, &tail, "", Timestamp::now(), &mut out, &mut err);
        let said = String::from_utf8_lossy(&out.said).into_owned();
        assert!(said.starts_with("Retired "), "the line was tried: {said:?}");
        assert_eq!(
            rc.map_err(|why| why.kind()),
            Ok(0),
            "{}",
            String::from_utf8_lossy(&err)
        );
        assert!(!rig.meta().contains("spawned.0="), "{}", rig.meta());
        // A confirmation that blocks must find the closures already copied.
        let copied = out.journal_then;
        assert!(journals(&copied, super::RETIRE_REQUEST), "{copied}");
    }

    /// A stdout that refuses every write, and keeps what `journal` held when it
    /// was first asked to write.
    struct RefusingBeside {
        journal: std::path::PathBuf,
        journal_then: String,
        said: Vec<u8>,
    }

    impl RefusingBeside {
        fn new(journal: std::path::PathBuf) -> Self {
            Self {
                journal,
                journal_then: String::new(),
                said: Vec::new(),
            }
        }
    }

    impl std::io::Write for RefusingBeside {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.said.is_empty() {
                self.journal_then = std::fs::read_to_string(&self.journal).unwrap_or_default();
            }
            self.said.extend_from_slice(bytes);
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A stdout that takes every write and fails every flush with an error that
    /// is not a gone reader: a full disk under a buffered line.
    #[derive(Default)]
    struct Unflushable(Vec<u8>);

    impl std::io::Write for Unflushable {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::StorageFull.into())
        }
    }

    // The dispatch flushes stdout after the verb: for a spawn or a retire whose
    // effect is made, that flush changes no status. Every other verb still
    // reports it.
    #[test]
    fn tmux_a_failed_final_flush_keeps_the_status_of_a_spawn_and_a_retire() {
        let rig = TmuxRig::new("noflush", "ae-tmux-noflush", "grok");
        let dir = rig.dir.display().to_string();
        let dispatch = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            let mut out = Unflushable::default();
            let mut err = Vec::new();
            let rc = crate::run(&args, &mut out, &mut err).map_err(|why| why.to_string());
            let said = String::from_utf8_lossy(&out.0).into_owned();
            (rc, said, String::from_utf8_lossy(&err).into_owned())
        };
        let (rc, said, err) = dispatch(&["_spawn", &dir, "scout", "--using", "fake", "go"]);
        assert!(said.starts_with("Spawned scout "), "{said:?} {err}");
        assert_eq!(rc, Ok(0), "{err}");
        let (rc, said, err) = dispatch(&["_retire", &dir, "scout", super::DROP_OWED_FLAG, "gone"]);
        assert!(said.starts_with("Retired scout "), "{said:?} {err}");
        assert_eq!(rc, Ok(0), "{err}");
        let (rc, said, err) = dispatch(&["_retire", &dir, "nobody"]);
        assert_eq!(rc, Ok(crate::state::EXIT_FAILED), "{said:?} {err}");
        let (rc, said, _) = dispatch(&["--version"]);
        assert!(
            rc.is_err(),
            "another verb reports its flush: {said:?} {rc:?}"
        );
    }

    // The flag drives the same explicit-target path the seam does: the seat
    // records `work_dir.<slot>`, the pane starts there, and a directory that
    // is not there refuses before any seat or pane exists.
    #[test]
    fn tmux_the_dir_flag_starts_the_pane_in_that_directory() {
        let rig = TmuxRig::new("dirflag", "ae-tmux-dirflag", "grok");
        let target = rig.scratch.join("worktree");
        std::fs::create_dir(&target).unwrap();
        let canon = std::fs::canonicalize(&target).unwrap();
        let state = rig.scratch.join("state");
        std::fs::create_dir(&state).unwrap();
        let words = |items: &[&str]| -> Vec<String> {
            items.iter().map(|item| (*item).to_owned()).collect()
        };
        let spawn = |tail: &[String]| {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let rc = super::run_spawn_inner(
                &rig.dir,
                tail,
                "",
                Timestamp::now(),
                &mut out,
                &mut err,
                None,
                Some(state.as_path()),
                &rig.scratch,
            )
            .expect("spawn runs");
            (rc, String::from_utf8_lossy(&err).into_owned())
        };

        let tail = words(&[
            "scout",
            "--using",
            "fake",
            "--dir",
            canon.to_str().unwrap(),
            "go",
        ]);
        let (rc, err) = spawn(&tail);
        assert_eq!(rc, 0, "stderr: {err}");
        let meta = rig.meta();
        assert!(
            meta.contains(&format!("work_dir.spawned.0={}\n", canon.display())),
            "the directory is the seat's recorded target: {meta}"
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        let pane = slots
            .iter()
            .find(|seen| seen.slot == "spawned.0")
            .expect("pane")
            .pane
            .clone();
        assert_eq!(rig.pane_cwd(&pane), canon.to_str().unwrap());

        // A directory that is not there: refused, nothing seated, no new pane.
        let before = crate::transport::observe_slots(&rig.server(), &rig.session)
            .expect("slots")
            .len();
        let ghost = rig.scratch.join("no-such-worktree");
        let tail = words(&[
            "ghost",
            "--using",
            "fake",
            "--dir",
            ghost.to_str().unwrap(),
            "go",
        ]);
        let (rc, err) = spawn(&tail);
        assert_eq!(rc, 1, "a missing directory refuses: {err}");
        assert!(err.contains("is not there"), "{err}");
        let meta = rig.meta();
        assert!(!meta.contains("=ghost"), "no seat was recorded: {meta}");
        assert!(!meta.contains("spawned.1"), "no slot was taken: {meta}");
        assert_eq!(
            crate::transport::observe_slots(&rig.server(), &rig.session)
                .expect("slots")
                .len(),
            before,
            "no pane was opened"
        );
    }

    #[test]
    fn a_retire_reason_is_the_words_after_the_target_flattened_and_capped() {
        let words = |items: &[&str]| -> Vec<String> {
            items.iter().map(|item| (*item).to_owned()).collect()
        };
        assert_eq!(super::retire_reason(&[]), "", "no reason is none");
        assert_eq!(
            super::retire_reason(&words(&["  ", "\t"])),
            "",
            "blank is none"
        );
        assert_eq!(
            super::retire_reason(&words(&["review", "done,", "merged"])),
            "review done, merged",
            "unquoted words join like a spawn prompt"
        );
        assert_eq!(
            super::retire_reason(&words(&["one\ntwo\tthree "])),
            "one two three",
            "newlines and tabs are spaces, the ends are trimmed"
        );
        let long = "x".repeat(crate::state::REASON_MAX + 50);
        assert_eq!(
            super::retire_reason(&words(&[&long])).chars().count(),
            crate::state::REASON_MAX,
            "a reason is capped like every other one"
        );
    }

    #[test]
    fn a_request_withdrawn_after_the_retire_snapshot_keeps_its_withdrawal() {
        use super::{OwedReply, record_owed_retirement};
        use crate::events::SessionKey;
        use crate::requests::{Status, states_in};
        use crate::tracked::{EventFields, event_line};

        let rig = TmuxRig::new("owed-cut", "demo", "fake");
        let ledger = crate::store::open(&rig.dir);
        let key = SessionKey::named("demo");
        let opened = EventFields::new(
            Timestamp::from_epoch(1),
            "lead",
            "ask",
            "worker",
            "ask-one",
            "main",
            "demo",
            "spawned.0",
            "demo",
            "question",
            "",
        );
        ledger.append_event(&event_line(&opened)).unwrap();
        let request = states_in(&ledger.container(), key).pop().unwrap();
        assert_eq!(request.status, Status::Pending);
        ledger
            .append_event(&event_line(&EventFields {
                action: "cancel",
                summary: "already handled",
                ..opened
            }))
            .unwrap();
        let retired = EventFields {
            action: "retire",
            reference: "",
            ..opened
        };
        record_owed_retirement(
            &rig.dir,
            key,
            vec![OwedReply {
                request,
                asker_ledger: None,
            }],
            &retired,
            "retirement reason",
            &event_line(&retired),
        )
        .unwrap();

        let bytes = ledger.container();
        let journal = String::from_utf8_lossy(&bytes);
        assert!(journal.contains(r#""action":"retire""#), "{journal}");
        assert_eq!(states_in(&bytes, key)[0].status, Status::Cancelled);
        assert!(
            !journal.contains(r#""action":"retire-request""#),
            "{journal}"
        );
    }

    // The reason rides as its OWN member: `usage` reads the retire summary and
    // takes everything after `config_home_base=` as the base, so a reason
    // appended there would corrupt a seat's attribution.
    #[test]
    fn a_retire_record_carries_its_reason_beside_an_untouched_summary() {
        let fields = crate::tracked::EventFields::new(
            Timestamp::parse("2026-11-11T10:00:00Z").unwrap(),
            "lead",
            "retire",
            "scout",
            "",
            "",
            "",
            "spawned.0",
            "",
            "tool=claude profile=p config_home=/h config_home_base=",
            "",
        );
        let bare = super::retire_line(&fields, "", "");
        assert_eq!(
            bare,
            crate::tracked::event_line(&fields),
            "no reason writes the record exactly as before"
        );
        assert!(!bare.contains("retire_reason"), "{bare}");
        assert!(!bare.contains("kept_worktree"), "{bare}");
        let kept = super::retire_line(&fields, "", "/w/a, /w/b");
        assert!(
            kept.contains(r#""kept_worktree":"/w/a, /w/b""#) && !kept.contains("retire_reason"),
            "{kept}"
        );
        let reasoned = super::retire_line(&fields, "review done; \"merged\"", "");
        let event = crate::events::Event::parse_line(&reasoned).expect("still an event");
        assert_eq!(event.action, "retire");
        assert_eq!(event.target.as_deref(), Some("scout"));
        assert_eq!(
            event.summary.as_deref(),
            Some("tool=claude profile=p config_home=/h config_home_base="),
            "the structured summary is untouched"
        );
        assert!(
            reasoned.contains(r#""retire_reason":"review done; \"merged\"""#),
            "{reasoned}"
        );
    }

    // B2-spawn I3: removing the recorded node (meta untouched) makes step B
    // refuse via the JIT arm with full cleanup and a retained stamp.
    #[test]
    fn tmux_jit_refusal_cleans_the_staged_seat() {
        let rig = TmuxRig::new("jit", "ae-tmux-jit", "codex");
        let target = rig.scratch.join("repo");
        let state = rig.scratch.join("state");
        std::fs::create_dir(&target).unwrap();
        std::fs::create_dir(&state).unwrap();
        let tail: Vec<String> = ["scout", "--using", "fake", "go"]
            .iter()
            .map(|w| (*w).to_owned())
            .collect();
        let snap = |name: &str| std::fs::read(rig.dir.join(name)).ok();
        let before = [
            snap("workspace.md"),
            snap("events.jsonl"),
            snap("brief-retry.spawned.0.rec"),
        ];
        let mut err = Vec::new();
        let staged = super::record_spawned_seat(
            &rig.dir,
            &tail,
            Timestamp::now(),
            Some(target.as_path()),
            Some(state.as_path()),
            &rig.scratch,
        )
        .expect("staged");
        // Sandbox pin: even an unexpected step-B launch scans here, never $HOME.
        let cxhome = rig.scratch.join("cxhome");
        std::fs::create_dir(&cxhome).unwrap();
        let pinned = cxhome.to_str().unwrap().to_owned();
        crate::meta::rewrite(&rig.dir, "config_home.spawned.0", Some(&pinned))
            .expect("sandbox pin");
        let staged_meta = rig.meta();
        for row in [
            "seat.spawned.0=scout",
            "profile.spawned.0=fake",
            "agent_bin.spawned.0=",
            "work_dir.spawned.0=",
            "launch_id.spawned.0=",
            "capture_floor.spawned.0=",
            "config_home.spawned.0=",
        ] {
            assert!(staged_meta.contains(row), "{staged_meta}");
        }
        std::fs::remove_dir(&target).unwrap();
        let mut out = Vec::new();
        let why =
            super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
                .expect_err("JIT refuses");
        assert!(why.contains("recorded target gone"), "{why}");
        let meta = rig.meta();
        for key in [
            "seat.",
            "work_dir.",
            "launch_id.",
            "capture_floor.",
            "profile.",
            "agent_bin.",
            "harness_session.",
            "config_home.",
        ] {
            assert!(!meta.contains(&format!("{key}spawned.0=")), "{meta}");
        }
        assert!(meta.contains("seat.main=lead\n"), "{meta}");
        assert!(meta.contains("profile.main=fake\n"), "{meta}");
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp retained"
        );
        assert_eq!(
            [
                snap("workspace.md"),
                snap("events.jsonl"),
                snap("brief-retry.spawned.0.rec")
            ],
            before
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert_eq!(slots.len(), 1, "no new pane, still the main one: {slots:?}");
        assert_eq!(staged.slot, "spawned.0");
    }

    // B2-spawn I4: server killed after A; new_window fails, arm cleans, stamp stays.
    #[test]
    fn tmux_server_kill_drives_the_pane_failure_arm() {
        let rig = TmuxRig::new("kill", "ae-tmux-kill", "codex");
        let target = rig.scratch.join("repo");
        let state = rig.scratch.join("state");
        std::fs::create_dir(&target).unwrap();
        std::fs::create_dir(&state).unwrap();
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let snap = |name: &str| std::fs::read(rig.dir.join(name)).ok();
        let before = [snap("workspace.md"), snap("events.jsonl")];
        let mut err = Vec::new();
        let staged = super::record_spawned_seat(
            &rig.dir,
            &tail,
            Timestamp::now(),
            Some(target.as_path()),
            Some(state.as_path()),
            &rig.scratch,
        )
        .expect("staged");
        let id = crate::transport::observe_session_id(&rig.server(), &rig.session).expect("id");
        let _ = crate::transport::kill_session(&rig.server(), &id);
        let mut out = Vec::new();
        let why =
            super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
                .expect_err("no server, no pane");
        assert!(why.contains("could not create a pane"), "{why}");
        assert!(!rig.meta().contains("spawned.0="), "{}", rig.meta());
        let stamp = rig.dir.join(crate::store::LAUNCH_ATTEMPT);
        assert!(stamp.is_file(), "stamp retained");
        assert_eq!([snap("workspace.md"), snap("events.jsonl")], before);
        assert!(!rig.dir.join("brief-retry.spawned.0.rec").exists());
    }

    // B2-spawn I5: messages-as-FILE fails the pre-event body store after a
    // live pane; the rollback removes seat, rows, artifacts, and the pane.
    // Driven through the full inner (owner re-rule): the narrow step helper
    // owns JIT plus pane creation only, so the post-pane rollback property
    // is pinned where it lives — on the inner path.
    #[test]
    fn tmux_body_store_failure_rolls_back_the_live_spawn() {
        let rig = TmuxRig::new("rollback", "ae-tmux-rollback", "grok");
        let target = rig.scratch.join("repo");
        let state = rig.scratch.join("state");
        std::fs::create_dir(&target).unwrap();
        std::fs::create_dir(&state).unwrap();
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        std::fs::write(rig.dir.join("messages"), "not a directory").expect("the blocker");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let rc = super::run_spawn_inner(
            &rig.dir,
            &tail,
            "",
            Timestamp::now(),
            &mut out,
            &mut err,
            Some(target.as_path()),
            Some(state.as_path()),
            &rig.scratch,
        )
        .expect("spawn runs");
        assert_eq!(
            rc,
            crate::state::EXIT_FAILED,
            "stderr: {}",
            String::from_utf8_lossy(&err)
        );
        let text = String::from_utf8_lossy(&err);
        let line = text
            .lines()
            .find(|line| line.starts_with("Error: 'scout' task body could not be stored ("))
            .expect("the store line");
        assert!(line.ends_with(") — spawn rolled back."), "{line}");
        assert!(!rig.meta().contains("spawned.0="), "{}", rig.meta());
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        let seat_removed = slots.iter().all(|seen| seen.slot != "spawned.0");
        assert!(seat_removed, "{slots:?}");
        let stamp = rig.dir.join(crate::store::LAUNCH_ATTEMPT);
        assert!(stamp.is_file(), "stamp retained");
        let manifest = std::fs::read_to_string(rig.dir.join("workspace.md")).expect("manifest");
        let clean = !manifest.contains("scout") && !manifest.contains("spawned.0");
        assert!(clean, "{manifest}");
        assert!(!rig.dir.join("events.jsonl").exists(), "no pre-event rows");
        assert!(!rig.dir.join("brief-retry.spawned.0.rec").exists());
    }

    // B2-spawn pin 17 (BLOCKER reg): an invalid-UTF8 work_dir row whose lossy
    // U+FFFD spelling names a REAL directory refuses BEFORE the lossy parse.
    #[test]
    fn tmux_invalid_row_bytes_refuse_before_the_lossy_parse() {
        let rig = TmuxRig::new("rawjit", "ae-tmux-rawjit", "grok");
        let target = rig.scratch.join("repo");
        let state = rig.scratch.join("state");
        std::fs::create_dir(&target).unwrap();
        std::fs::create_dir(&state).unwrap();
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let snap = |name: &str| std::fs::read(rig.dir.join(name)).ok();
        let before = [snap("workspace.md"), snap("events.jsonl")];
        let mut err = Vec::new();
        let staged = super::record_spawned_seat(
            &rig.dir,
            &tail,
            Timestamp::now(),
            Some(target.as_path()),
            Some(state.as_path()),
            &rig.scratch,
        )
        .expect("staged");
        let scratch = std::fs::canonicalize(&rig.scratch).unwrap();
        std::fs::create_dir(scratch.join("\u{fffd}")).unwrap();
        let canon = std::fs::canonicalize(&target).unwrap();
        let needle = format!("work_dir.spawned.0={}\n", canon.display());
        let raw = std::fs::read(rig.dir.join("meta")).unwrap();
        let is_row = |w: &[u8]| w == needle.as_bytes();
        let at = raw.windows(needle.len()).position(is_row).expect("row");
        let mut evil = format!("work_dir.spawned.0={}", scratch.display()).into_bytes();
        evil.extend_from_slice(b"/\xff\n");
        let mut corrupted = raw.clone();
        corrupted.splice(at..at + needle.len(), evil);
        std::fs::write(rig.dir.join("meta"), corrupted).unwrap();
        let frozen = std::fs::read(rig.dir.join("meta")).unwrap();
        assert!(frozen.contains(&0xff), "row actually corrupted");
        let mut out = Vec::new();
        let why =
            super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
                .expect_err("raw refuses");
        assert!(why.contains("present but unusable (not UTF-8)"), "{why}");
        assert!(
            why.contains("retained; repair the session meta first"),
            "{why}"
        );
        let after = std::fs::read(rig.dir.join("meta")).unwrap();
        assert_eq!(after, frozen, "raw-invalid rows stay for repair");
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp retained"
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert_eq!(slots.len(), 1, "no new pane: {slots:?}");
        assert_eq!([snap("workspace.md"), snap("events.jsonl")], before);
        assert!(!rig.dir.join("brief-retry.spawned.0.rec").exists());
    }

    // B2-spawn pin 18: a duplicate valid-UTF8 work_dir row refuses on the
    // raw gate BEFORE any cleanup — bytes stay identical where a rebuild
    // would otherwise succeed.
    #[test]
    fn tmux_duplicate_row_refuses_without_rebuild() {
        let rig = TmuxRig::new("dupjit", "ae-tmux-dupjit", "grok");
        let target = rig.scratch.join("repo");
        let state = rig.scratch.join("state");
        std::fs::create_dir(&target).unwrap();
        std::fs::create_dir(&state).unwrap();
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let snap = |name: &str| std::fs::read(rig.dir.join(name)).ok();
        let before = [snap("workspace.md"), snap("events.jsonl")];
        let mut err = Vec::new();
        let staged = super::record_spawned_seat(
            &rig.dir,
            &tail,
            Timestamp::now(),
            Some(target.as_path()),
            Some(state.as_path()),
            &rig.scratch,
        )
        .expect("staged");
        let other = rig.scratch.join("other");
        std::fs::create_dir(&other).unwrap();
        let meta_path = rig.dir.join("meta");
        let mut dup = std::fs::read(&meta_path).unwrap();
        dup.extend_from_slice(format!("work_dir.spawned.0={}\n", other.display()).as_bytes());
        std::fs::write(&meta_path, &dup).unwrap();
        let frozen = dup;
        let mut out = Vec::new();
        let why =
            super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
                .expect_err("raw refuses");
        assert!(why.contains("named more than once"), "{why}");
        assert!(
            why.contains("retained; repair the session meta first"),
            "{why}"
        );
        let after = std::fs::read(&meta_path).unwrap();
        assert_eq!(after, frozen, "duplicate rows stay for repair");
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp retained"
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert_eq!(slots.len(), 1, "no new pane: {slots:?}");
        assert_eq!([snap("workspace.md"), snap("events.jsonl")], before);
        assert!(!rig.dir.join("brief-retry.spawned.0.rec").exists());
    }

    // A spawner retired or replaced between its caller check and the seat
    // write opens nothing: the locked roster no longer holds the incarnation
    // the assignment snapshot names, so the write refuses before any row or
    // opening. The same spawn from the live incarnation journals its opening.
    #[test]
    fn tmux_a_stale_asker_opens_no_assignment_and_takes_no_seat() {
        let rig = TmuxRig::new("staleask", "ae-tmux-staleask", "grok");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let live = crate::meta::Meta::parse(&rig.meta())
            .launch_id("main")
            .map(str::to_owned);
        let assignment = |seat: Option<String>| super::Assignment {
            id: "ae-20260901T100000Z-0000000f".to_owned(),
            asker: "lead".to_owned(),
            asker_slot: "main".to_owned(),
            asker_session: super::session_name(&rig.dir).to_owned(),
            asker_seat: seat,
            asker_launch: String::new(),
            role: super::Role::Unclassified,
            size: super::Size::Unclassified,
            journaled: None,
            removed: false,
        };
        let mut stale = assignment(Some("an-earlier-incarnation".to_owned()));
        let refused = super::record_spawned_seat_opening(
            &rig.dir,
            &tail,
            Timestamp::now(),
            (None, None, &rig.scratch),
            Some(&mut stale),
            &mut None,
            &mut std::io::sink(),
        );
        let Err(why) = refused else {
            panic!("a stale asker must refuse: {}", rig.meta());
        };
        assert!(why.contains("no longer holds its seat"), "{why}");
        assert_eq!(stale.journaled, None);
        assert!(!rig.meta().contains("seat.spawned."), "{}", rig.meta());
        let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
        assert!(!events.contains("\"action\":\"assign\""), "{events}");

        let mut current = assignment(live);
        let staged = super::record_spawned_seat_opening(
            &rig.dir,
            &tail,
            Timestamp::now(),
            (None, None, &rig.scratch),
            Some(&mut current),
            &mut None,
            &mut std::io::sink(),
        );
        assert!(staged.is_ok(), "the live asker spawns: {}", rig.meta());
        assert_eq!(current.journaled.as_deref(), Some("spawned.0"));
        let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
        assert!(events.contains("\"action\":\"assign\""), "{events}");
    }

    // A seat publish whose rename landed but whose directory sync failed may
    // have left the row: the journaled assignment is no proof of removal, so
    // settling it keeps both the seat row and the pending assignment.
    #[test]
    fn tmux_an_unsynced_seat_publish_keeps_the_assignment_open() {
        let rig = TmuxRig::new("unsynced", "ae-tmux-unsynced", "grok");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let live = crate::meta::Meta::parse(&rig.meta())
            .launch_id("main")
            .map(str::to_owned);
        let mut assignment = super::Assignment {
            id: "ae-20260901T100000Z-00000011".to_owned(),
            asker: "lead".to_owned(),
            asker_slot: "main".to_owned(),
            asker_session: super::session_name(&rig.dir).to_owned(),
            asker_seat: live,
            asker_launch: String::new(),
            role: super::Role::Unclassified,
            size: super::Size::Unclassified,
            journaled: None,
            removed: false,
        };
        let before = std::fs::metadata(&rig.dir)
            .expect("the session dir")
            .permissions();
        let mode = |bits| std::fs::set_permissions(&rig.dir, std::fs::Permissions::from_mode(bits));
        mode(0o300).expect("write and search only");
        if std::fs::read_dir(&rig.dir).is_ok() {
            std::fs::set_permissions(&rig.dir, before).expect("restore");
            eprintln!("SKIP: an unreadable directory is readable on this host");
            return;
        }
        let refused = super::record_spawned_seat_opening(
            &rig.dir,
            &tail,
            Timestamp::now(),
            (None, None, &rig.scratch),
            Some(&mut assignment),
            &mut None,
            &mut std::io::sink(),
        );
        std::fs::set_permissions(&rig.dir, before).expect("restore");
        let Err(why) = refused else {
            panic!("an unsynced publish must refuse: {}", rig.meta());
        };
        assert!(why.contains("IS published"), "{why}");
        assert_eq!(assignment.journaled.as_deref(), Some("spawned.0"));
        assert!(!assignment.removed, "an unsynced publish proved a removal");
        let mut err = Vec::new();
        super::settle_assignment(
            &rig.dir,
            Some(&assignment),
            "scout",
            assignment.removed,
            Timestamp::now(),
            &mut err,
        )
        .expect("stderr");
        assert!(
            rig.meta().contains("seat.spawned.0=scout"),
            "{}",
            rig.meta()
        );
        let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
        assert!(events.contains("\"action\":\"assign\""), "{events}");
        assert!(!events.contains("\"action\":\"cancel\""), "{events}");
    }

    // E10-T1: inherited staging + malformed row + invalid session dir refuses
    // on the raw gate BEFORE lossy scalar/FS/remove/new_window; hostile bytes stay.
    #[test]
    fn tmux_inherited_malformed_row_and_invalid_session_refuse_before_any_effect() {
        let rig = TmuxRig::new("e10t1", "ae-tmux-e10t1", "grok");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let snap = |name: &str| std::fs::read(rig.dir.join(name)).ok();
        let mut err = Vec::new();
        let staged =
            super::record_spawned_seat(&rig.dir, &tail, Timestamp::now(), None, None, &rig.scratch)
                .expect("staged");
        std::fs::write(rig.dir.join("workspace.md"), b"e10t1-manifest\n").expect("manifest");
        std::fs::write(rig.dir.join("events.jsonl"), b"e10t1-events\n").expect("events");
        // A->B: hostile row + session dir repointed at nothing.
        let gone = rig.scratch.join("gone");
        assert!(!gone.exists(), "missing premise");
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        assert!(!meta.contains("work_dir.spawned.0="), "{meta}");
        let repointed = meta.replacen(
            &format!("work_dir={}", rig.scratch.display()),
            &format!("work_dir={}", gone.display()),
            1,
        );
        let mut hostile = repointed.into_bytes();
        hostile.extend_from_slice(b"work_dir.spawned.0=/\xff\n");
        std::fs::write(rig.dir.join("meta"), &hostile).expect("hostile meta");
        let frozen = hostile;
        assert!(frozen.contains(&0xff), "row actually malformed");
        let before = [
            snap("workspace.md"),
            snap("events.jsonl"),
            snap("brief-retry.spawned.0.rec"),
            snap("launch.spawned.0.prompt"),
        ];
        let mut out = Vec::new();
        let why =
            super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
                .expect_err("raw gate refuses");
        assert!(why.contains("present but unusable (not UTF-8)"), "{why}");
        assert_eq!(
            why,
            format!(
                "work_dir.{} is present but unusable (not UTF-8) — restore the recorded path or retire the seat. — seat 'scout' retained; repair the session meta first, then retire the seat.",
                staged.slot
            )
        );
        assert!(!why.contains("session directory"), "{why}");
        assert!(
            why.contains("retained; repair the session meta first"),
            "{why}"
        );
        assert_eq!(
            std::fs::read(rig.dir.join("meta")).expect("post"),
            frozen,
            "hostile bytes stay for repair"
        );
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp kept"
        );
        assert_eq!(
            [
                snap("workspace.md"),
                snap("events.jsonl"),
                snap("brief-retry.spawned.0.rec"),
                snap("launch.spawned.0.prompt"),
            ],
            before
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert_eq!(slots.len(), 1, "no new pane: {slots:?}");
    }

    // E10-T2: staged Inherited + valid canon-equal row is a provenance flip and
    // Full-refuses BEFORE the pane: seat released, rows gone, no window.
    #[test]
    fn tmux_inherited_valid_new_row_refuses_before_the_pane() {
        let rig = TmuxRig::new("e10t2", "ae-tmux-e10t2", "grok");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let snap = |name: &str| std::fs::read(rig.dir.join(name)).ok();
        let mut err = Vec::new();
        let staged =
            super::record_spawned_seat(&rig.dir, &tail, Timestamp::now(), None, None, &rig.scratch)
                .expect("staged");
        std::fs::write(rig.dir.join("workspace.md"), b"e10t2-manifest\n").expect("manifest");
        std::fs::write(rig.dir.join("events.jsonl"), b"e10t2-events\n").expect("events");
        // A->B: a valid row appears under a staged-Inherited seat — even
        // canon-equal, the provenance contract no longer holds.
        let canon = std::fs::canonicalize(&rig.scratch).expect("canon");
        let scalar = super::row(
            &std::fs::read(rig.dir.join("meta")).expect("meta"),
            "work_dir",
        );
        assert_eq!(
            std::fs::canonicalize(&scalar).expect("session canon"),
            canon,
            "appended row is canon-equal to the session target"
        );
        let mut meta = std::fs::read(rig.dir.join("meta")).expect("meta");
        meta.extend_from_slice(
            format!("work_dir.{}={}\n", staged.slot, canon.display()).as_bytes(),
        );
        std::fs::write(rig.dir.join("meta"), &meta).expect("new row");
        let before = [
            snap("workspace.md"),
            snap("events.jsonl"),
            snap("brief-retry.spawned.0.rec"),
            snap("launch.spawned.0.prompt"),
        ];
        let mut out = Vec::new();
        let why =
            super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
                .expect_err("drift refuses");
        assert_eq!(
            why,
            format!(
                "a work_dir.{} row appeared after staging; the staged inherited target no longer holds. The staged seat was released; remove the unexpected row and spawn again.",
                staged.slot
            )
        );
        let after = rig.meta();
        for key in [
            "seat.",
            "profile.",
            "agent_bin.",
            "work_dir.",
            "launch_id.",
            "capture_floor.",
            "config_home.",
            "harness_session.",
        ] {
            assert!(
                !after.contains(&format!("{key}{}=", staged.slot)),
                "{after}"
            );
        }
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp kept"
        );
        assert_eq!(
            [
                snap("workspace.md"),
                snap("events.jsonl"),
                snap("brief-retry.spawned.0.rec"),
                snap("launch.spawned.0.prompt"),
            ],
            before
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert_eq!(slots.len(), 1, "no new pane: {slots:?}");
    }

    // E10-T3: explicit JIT arm + failed cleanup reports uncertain, never retained.
    // The RAII guard installs BEFORE chmod/probe; the skip path restores + discloses.
    #[test]
    #[allow(clippy::items_after_statements, reason = "leg-local RAII guard")]
    fn tmux_explicit_cleanup_failure_reports_uncertain_never_retained() {
        let rig = TmuxRig::new("e10t3", "ae-tmux-e10t3", "grok");
        let target = rig.scratch.join("repo");
        let state = rig.scratch.join("state");
        std::fs::create_dir(&target).unwrap();
        std::fs::create_dir(&state).unwrap();
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let snap = |name: &str| std::fs::read(rig.dir.join(name)).ok();
        let mut err = Vec::new();
        let staged = super::record_spawned_seat(
            &rig.dir,
            &tail,
            Timestamp::now(),
            Some(target.as_path()),
            Some(state.as_path()),
            &rig.scratch,
        )
        .expect("staged");
        std::fs::write(rig.dir.join("workspace.md"), b"e10t3-manifest\n").expect("manifest");
        std::fs::write(rig.dir.join("events.jsonl"), b"e10t3-events\n").expect("events");
        std::fs::remove_dir(&target).expect("gone premise");
        let frozen = std::fs::read(rig.dir.join("meta")).expect("pre bytes");
        let before = [
            snap("workspace.md"),
            snap("events.jsonl"),
            snap("brief-retry.spawned.0.rec"),
            snap("launch.spawned.0.prompt"),
        ];
        let dir_meta = std::fs::metadata(&rig.dir).expect("mode");
        let orig = std::os::unix::fs::MetadataExt::mode(&dir_meta) & 0o777;
        struct DenyRestore<'a> {
            dir: &'a std::path::Path,
            mode: u32,
        }
        impl Drop for DenyRestore<'_> {
            fn drop(&mut self) {
                let _ =
                    std::fs::set_permissions(self.dir, std::fs::Permissions::from_mode(self.mode));
            }
        }
        let guard = DenyRestore {
            dir: &rig.dir,
            mode: orig,
        };
        std::fs::set_permissions(&rig.dir, std::fs::Permissions::from_mode(0o555)).expect("deny");
        let denied = match std::fs::write(rig.dir.join("e10t3-deny-probe"), "x") {
            Err(why) if why.kind() == std::io::ErrorKind::PermissionDenied => why.to_string(),
            Err(why) => panic!("denial premise broken: {why:?}"),
            Ok(()) => {
                drop(guard);
                eprintln!("E10-T3 SKIP: denial unobserved; RED unclaimed on this host");
                return;
            }
        };
        let mut out = Vec::new();
        let why =
            super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
                .expect_err("cleanup fails");
        assert_eq!(
            why,
            format!(
                "work_dir.{} is present but unusable (recorded target gone) — restore the recorded path or retire the seat. Seat cleanup failed (the meta was not published, and nothing changed: {denied}); the outcome is uncertain — inspect or repair the session meta before retrying or retiring.",
                staged.slot
            )
        );
        assert!(!why.contains("retained"), "{why}");
        drop(guard);
        assert_eq!(
            std::fs::read(rig.dir.join("meta")).expect("post"),
            frozen,
            "denied cleanup changes nothing"
        );
        assert!(
            rig.meta().contains(&format!("seat.{}=scout", staged.slot)),
            "seat row kept"
        );
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp kept"
        );
        assert_eq!(
            [
                snap("workspace.md"),
                snap("events.jsonl"),
                snap("brief-retry.spawned.0.rec"),
                snap("launch.spawned.0.prompt"),
            ],
            before
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert_eq!(slots.len(), 1, "no new pane: {slots:?}");
        let dir_meta = std::fs::metadata(&rig.dir).expect("mode");
        let restored = std::os::unix::fs::MetadataExt::mode(&dir_meta) & 0o777;
        assert_eq!(restored, orig);
    }

    #[test]
    fn b2a_t5a_empty_prompt_never_attempts_fold() {
        use crate::tool::ContextChannel;
        for channel in [
            ContextChannel::SystemPromptFlag("--x"),
            ContextChannel::DeveloperInstructions,
            ContextChannel::UserTurn { flag: None },
            ContextChannel::UserTurn { flag: Some("--x") },
            ContextChannel::ConfigFile,
            ContextChannel::None,
        ] {
            assert_eq!(
                super::fold_gate(true, channel),
                super::FoldGate::Skip,
                "{channel:?}"
            );
        }
        assert_eq!(
            super::fold_gate(false, ContextChannel::UserTurn { flag: None }),
            super::FoldGate::Attempt
        );
    }

    #[test]
    fn b2a_t5b_only_user_turn_attempts_fold() {
        use crate::tool::ContextChannel;
        for channel in [
            ContextChannel::SystemPromptFlag("--x"),
            ContextChannel::DeveloperInstructions,
            ContextChannel::ConfigFile,
            ContextChannel::None,
        ] {
            assert_eq!(
                super::fold_gate(false, channel),
                super::FoldGate::Skip,
                "{channel:?}"
            );
        }
        for channel in [
            ContextChannel::UserTurn { flag: None },
            ContextChannel::UserTurn { flag: Some("--x") },
        ] {
            assert_eq!(
                super::fold_gate(false, channel),
                super::FoldGate::Attempt,
                "{channel:?}"
            );
        }
    }

    /// A stream that refuses every write and keeps what it was asked to say.
    #[derive(Default)]
    struct Refusing(Vec<u8>);

    impl std::io::Write for Refusing {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.extend_from_slice(bytes);
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    // The paste fallback line is advisory and comes after the pane exists but
    // before the launch command: a stderr that refuses it must not end the
    // spawn there.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "T5i stages a valid seat plus oversized brief for the branch"
    )]
    fn b2a_t5i_oversized_fold_with_failing_writer_still_falls_back_to_paste() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t5i-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let meta = format!(
            "session=t5i\nwork_dir={}\nseat.spawned.0=scout\n",
            dir.display()
        );
        std::fs::write(dir.join("meta"), meta).expect("a meta");
        let facts = super::facts(&dir).expect("facts");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let argv = super::parse(&tail).expect("argv");
        let staged = super::StagedSeat {
            slot: "spawned.0".to_owned(),
            session: facts,
            argv,
            tool: crate::tool::ToolKind::Grok,
            command: crate::config::IdentityConfig::resolved_snapshot("grok"),
            explicit: false,
            launch_id: String::new(),
            removed: std::cell::Cell::new(false),
        };
        let held = crate::meta::SeatTarget {
            canonical: std::fs::canonicalize(&dir).expect("canon"),
            provenance: crate::meta::SeatProvenance::Inherited,
        };
        let brief = "x".repeat(crate::launch::MAX_FOLDED_TURN_BYTES + 1);
        let mut out = Vec::new();
        let mut err = Refusing::default();
        let turned = super::spawn_launch_turn_branch(
            &dir, &staged, &held, &brief, "actor", "%9", "scout", &mut out, &mut err,
        );
        assert!(
            err.0.starts_with(b"ae: spawn '"),
            "the fallback line was written: {:?}",
            String::from_utf8_lossy(&err.0)
        );
        let turned = turned.expect("a refused advisory is no io error");
        assert!(
            matches!(turned, Ok(super::BranchTurn::PasteFallback)),
            "{turned:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn b2a_branch_rig(
        tag: &str,
        session: &str,
        target: Option<&std::path::Path>,
        state: &std::path::Path,
    ) -> (TmuxRig, super::StagedSeat, crate::meta::SeatTarget, String) {
        let rig = TmuxRig::new(tag, session, "grok");
        let tail = ["scout", "--using", "fake", "go"]
            .iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let staged = super::record_spawned_seat(
            &rig.dir,
            &tail,
            Timestamp::now(),
            target,
            Some(state),
            state,
        )
        .expect("staged");
        let (pane, _spelling, held) =
            super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
                .expect("pane starts");
        // Spawn stamps before the branch; the rig must too, or the kill-first
        // teardown refuses a pane that was never stamped.
        super::stamp_pane(
            &rig.server(),
            &pane,
            "scout",
            &staged.slot,
            &staged.argv.profile,
        )
        .expect("stamped");
        (rig, staged, held, pane)
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "T5c stages an explicit target plus state root for the branch"
    )]
    fn tmux_b2a_t5c_explicit_branch_folds_identical_spellings() {
        let root = std::env::temp_dir().join(format!("ae-b2a-t5c-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let target = root.join("target");
        let state = root.join("state");
        std::fs::create_dir_all(&target).expect("a target");
        std::fs::create_dir_all(&state).expect("a state root");
        let row_canon = std::fs::canonicalize(&target).expect("row canon");
        let (rig, staged, held, pane) = b2a_branch_rig("t5c", "ae-tmux-t5c", Some(&target), &state);
        assert_eq!(held.canonical, row_canon, "held is the row canon");
        assert_eq!(held.provenance, crate::meta::SeatProvenance::Explicit);
        let cwd = rig.pane_cwd(&pane);
        assert_eq!(
            std::fs::canonicalize(&cwd).expect("cwd canon"),
            row_canon,
            "pane cwd == held == row"
        );
        let brief = "do the thing";
        let mut out = Vec::new();
        let mut err = Vec::new();
        let turned = super::spawn_launch_turn_branch(
            &rig.dir, &staged, &held, brief, "actor", &pane, "scout", &mut out, &mut err,
        )
        .expect("branch io");
        let Ok(super::BranchTurn::Folded(full)) = turned else {
            panic!("expected Folded");
        };
        let framed = crate::provenance::first_line(&crate::provenance::brief("actor"), brief);
        let stored = std::fs::read_to_string(crate::run::prompt_file(&rig.dir, &staged.slot))
            .expect("stored prompt");
        assert_eq!(stored, framed, "stored prompt is the exact framed brief");
        assert!(
            !stored.contains("Directory:"),
            "context absent from stored prompt"
        );
        assert!(full.contains(&format!("Directory: {}.", row_canon.display())));
        assert!(full.contains("caller-prepared"));
        assert!(!full.contains("WORKING TREE"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "T5d retargets a session alias between B and branch"
    )]
    fn tmux_b2a_t5d_alias_retarget_takes_full() {
        let root = std::env::temp_dir().join(format!("ae-b2a-t5d-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a root");
        let (rig, staged, held, pane) = b2a_branch_rig("t5d", "ae-tmux-t5d", None, &root);
        let dir_b = root.join("b");
        std::fs::create_dir_all(&dir_b).expect("a second dir");
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&held.canonical, &alias).expect("an alias");
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let repointed = meta.replacen(
            &format!("work_dir={}", rig.scratch.display()),
            &format!("work_dir={}", alias.display()),
            1,
        );
        assert_ne!(repointed, meta, "alias entered the meta");
        std::fs::write(rig.dir.join("meta"), &repointed).expect("repointed meta");
        std::fs::remove_file(&alias).expect("unlink");
        std::os::unix::fs::symlink(&dir_b, &alias).expect("retargeted alias");
        let manifest_path = rig.dir.join("workspace.md");
        std::fs::write(&manifest_path, "scout-stale-sentinel\n").expect("planted sentinel");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let turned = super::spawn_launch_turn_branch(
            &rig.dir, &staged, &held, "go", "actor", &pane, "scout", &mut out, &mut err,
        )
        .expect("branch io");
        let failure = match turned {
            Err(failure) => failure,
            other => panic!("expected Full failure, got {other:?}"),
        };
        assert_eq!(failure.mode, super::RollbackMode::Full);
        assert!(failure.message.contains("spawned.0"), "{}", failure.message);
        assert!(
            !failure.message.contains("rolled back"),
            "Done appends no tail: {}",
            failure.message
        );
        assert!(!rig.meta().contains("spawned.0="), "seat removed");
        assert!(
            !rig.dir.join("brief-retry.spawned.0.rec").exists(),
            "no retry"
        );
        assert!(
            !crate::run::prompt_file(&rig.dir, &staged.slot).exists(),
            "no prompt stored"
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert!(
            slots.iter().all(|seen| seen.slot != "spawned.0"),
            "{slots:?}"
        );
        let manifest = std::fs::read_to_string(rig.dir.join("workspace.md")).expect("manifest");
        assert!(!manifest.contains("scout"), "regen sans seat: {manifest}");
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp kept"
        );
        assert!(held.canonical.is_dir(), "old canonical still present");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The exact Preserve line for the 0x07-poisoned row: T5e and the T5f
    /// Preserve arm poison identically, so both pin this one literal.
    const PRESERVE_POISON_LINE: &str = "spawn of 'scout' (spawned.0) refused: work_dir.spawned.0 is present but unusable (control characters) — restore the recorded path or retire the seat. The seat is retained; repair the session meta first, before retiring it.";

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "T5e corrupts the row bytes between B and branch"
    )]
    fn tmux_b2a_t5e_raw_row_mutation_takes_preserve() {
        let root = std::env::temp_dir().join(format!("ae-b2a-t5e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let target = root.join("target");
        let state = root.join("state");
        std::fs::create_dir_all(&target).expect("a target");
        std::fs::create_dir_all(&state).expect("a state root");
        let (rig, staged, held, pane) = b2a_branch_rig("t5e", "ae-tmux-t5e", Some(&target), &state);
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let row = format!("work_dir.{}=", staged.slot);
        let start = meta.find(&row).expect("the row") + row.len();
        let end = meta[start..].find('\n').expect("eol") + start;
        let mut poisoned = meta.into_bytes();
        poisoned[end - 1] = 0x07;
        std::fs::write(rig.dir.join("meta"), &poisoned).expect("poisoned meta");
        let manifest_path = rig.dir.join("workspace.md");
        std::fs::write(&manifest_path, "t5e-unique-sentinel\n").expect("planted sentinel");
        let manifest_before = std::fs::read_to_string(&manifest_path).expect("manifest");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let turned = super::spawn_launch_turn_branch(
            &rig.dir, &staged, &held, "go", "actor", &pane, "scout", &mut out, &mut err,
        )
        .expect("branch io");
        let failure = match turned {
            Err(failure) => failure,
            other => panic!("expected Preserve failure, got {other:?}"),
        };
        assert_eq!(failure.mode, super::RollbackMode::Preserve);
        assert_eq!(failure.message, PRESERVE_POISON_LINE);
        assert_eq!(
            std::fs::read(rig.dir.join("meta")).expect("post bytes"),
            poisoned,
            "meta byte-identical"
        );
        assert_eq!(
            std::fs::read_to_string(rig.dir.join("workspace.md")).expect("manifest"),
            manifest_before,
            "manifest untouched"
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert!(
            slots.iter().all(|seen| seen.slot != "spawned.0"),
            "{slots:?}"
        );
        assert!(
            !rig.dir.join("brief-retry.spawned.0.rec").exists(),
            "no retry"
        );
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp kept"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "T5f mutates meta between B and branch in both arms"
    )]
    fn tmux_b2a_t5f_refusal_wording_names_seat_in_both_modes() {
        let root = std::env::temp_dir().join(format!("ae-b2a-t5f-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a root");
        // FULL arm: T5d alias-retarget shape; wording asserted, residue per T5d.
        let (rig, staged, held, pane) = b2a_branch_rig("t5f-full", "ae-tmux-t5f-full", None, &root);
        let dir_b = root.join("b");
        std::fs::create_dir_all(&dir_b).expect("a second dir");
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&held.canonical, &alias).expect("an alias");
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let repointed = meta.replacen(
            &format!("work_dir={}", rig.scratch.display()),
            &format!("work_dir={}", alias.display()),
            1,
        );
        std::fs::write(rig.dir.join("meta"), &repointed).expect("repointed meta");
        std::fs::remove_file(&alias).expect("unlink");
        std::os::unix::fs::symlink(&dir_b, &alias).expect("retargeted alias");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let turned = super::spawn_launch_turn_branch(
            &rig.dir, &staged, &held, "go", "actor", &pane, "scout", &mut out, &mut err,
        )
        .expect("branch io");
        let full = match turned {
            Err(failure) => failure,
            other => panic!("expected Full failure, got {other:?}"),
        };
        assert_eq!(full.mode, super::RollbackMode::Full);
        assert!(full.message.contains("spawned.0"), "{}", full.message);
        assert!(full.message.contains("scout"), "{}", full.message);
        // PRESERVE arm: T5e raw-poison shape; wording asserted, residue per T5e.
        let target = root.join("target");
        let state = root.join("state");
        std::fs::create_dir_all(&target).expect("a target");
        std::fs::create_dir_all(&state).expect("a state root");
        let (rig, staged, held, pane) =
            b2a_branch_rig("t5f-pres", "ae-tmux-t5f-pres", Some(&target), &state);
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let row = format!("work_dir.{}=", staged.slot);
        let start = meta.find(&row).expect("the row") + row.len();
        let end = meta[start..].find('\n').expect("eol") + start;
        let mut poisoned = meta.into_bytes();
        poisoned[end - 1] = 0x07;
        std::fs::write(rig.dir.join("meta"), &poisoned).expect("poisoned meta");
        let turned = super::spawn_launch_turn_branch(
            &rig.dir, &staged, &held, "go", "actor", &pane, "scout", &mut out, &mut err,
        )
        .expect("branch io");
        let preserve = match turned {
            Err(failure) => failure,
            other => panic!("expected Preserve failure, got {other:?}"),
        };
        assert_eq!(preserve.mode, super::RollbackMode::Preserve);
        assert_eq!(preserve.message, PRESERVE_POISON_LINE);
        assert!(preserve.message.contains("scout"), "{}", preserve.message);
        assert_ne!(full.message, preserve.message, "mode-distinct diagnostics");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        clippy::too_many_lines,
        clippy::items_after_statements,
        reason = "T5g: 3 legs share one rig; meta mutated A-to-B; leg-local RAII guard"
    )]
    fn tmux_b2a_t5g_inherited_spelling_mutation_refuses_before_new_window() {
        let root = std::env::temp_dir().join(format!("ae-b2a-t5g-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a root");
        let rig = TmuxRig::new("t5g", "ae-tmux-t5g", "grok");
        let file = root.join("file");
        std::fs::write(&file, "not a directory\n").expect("a file");
        let manifest = b"t5g-manifest-sentinel\n".to_vec();
        std::fs::write(rig.dir.join("workspace.md"), &manifest).expect("manifest");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let panes = || {
            crate::transport::observe_panes(&rig.server(), &rig.session)
                .expect("panes")
                .len()
        };
        let run_b = |staged: &super::StagedSeat, out: &mut Vec<u8>, err: &mut Vec<u8>| {
            super::start_spawned_pane(&rig.dir, staged, "", Timestamp::now(), out, err)
        };
        let stamp = rig.dir.join(crate::store::LAUNCH_ATTEMPT);
        let before = panes();
        // MISSING leg: A stages, spelling repointed at nothing, B refuses.
        let staged =
            super::record_spawned_seat(&rig.dir, &tail, Timestamp::now(), None, Some(&root), &root)
                .expect("staged");
        let gone = root.join("gone");
        assert!(!gone.exists(), "missing premise");
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let repointed = meta.replacen(
            &format!("work_dir={}", rig.scratch.display()),
            &format!("work_dir={}", gone.display()),
            1,
        );
        std::fs::write(rig.dir.join("meta"), &repointed).expect("repointed meta");
        let refusal = run_b(&staged, &mut out, &mut err).expect_err("B refuses a missing dir");
        assert_eq!(
            refusal,
            format!(
                "the session directory '{gone}' is gone. The staged seat was released; restore the directory, then spawn again.",
                gone = gone.display()
            )
        );
        assert!(!rig.meta().contains("spawned.0="), "rows removed");
        assert!(stamp.is_file(), "stamp kept");
        assert_eq!(
            std::fs::read(rig.dir.join("workspace.md")).expect("m"),
            manifest
        );
        assert_eq!(panes(), before, "no new window");
        // FILE leg: restore, A stages again, spelling repointed at a file.
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let restored = meta.replacen(
            &format!("work_dir={}", gone.display()),
            &format!("work_dir={}", rig.scratch.display()),
            1,
        );
        std::fs::write(rig.dir.join("meta"), &restored).expect("restored meta");
        let staged =
            super::record_spawned_seat(&rig.dir, &tail, Timestamp::now(), None, Some(&root), &root)
                .expect("staged");
        assert!(file.is_file(), "file premise");
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let repointed = meta.replacen(
            &format!("work_dir={}", rig.scratch.display()),
            &format!("work_dir={}", file.display()),
            1,
        );
        std::fs::write(rig.dir.join("meta"), &repointed).expect("repointed meta");
        super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
            .expect_err("B refuses a file");
        assert!(!rig.meta().contains("spawned.0="), "rows removed");
        assert!(stamp.is_file(), "stamp kept");
        assert_eq!(
            std::fs::read(rig.dir.join("workspace.md")).expect("m"),
            manifest
        );
        assert_eq!(panes(), before, "no new window");
        // DENIED leg: unwritable session dir, cleanup fails, seat stays, line stays uncertain.
        let staged =
            super::record_spawned_seat(&rig.dir, &tail, Timestamp::now(), None, Some(&root), &root)
                .expect("staged");
        let pre_bytes = std::fs::read(rig.dir.join("meta")).expect("pre bytes");
        let events_before = std::fs::read(rig.dir.join("events.jsonl")).ok();
        let dir_meta = std::fs::metadata(&rig.dir).expect("mode");
        let orig = std::os::unix::fs::MetadataExt::mode(&dir_meta) & 0o777;
        struct DenyRestore<'a> {
            dir: &'a std::path::Path,
            mode: u32,
        }
        impl Drop for DenyRestore<'_> {
            fn drop(&mut self) {
                let _ =
                    std::fs::set_permissions(self.dir, std::fs::Permissions::from_mode(self.mode));
            }
        }
        let guard = DenyRestore {
            dir: &rig.dir,
            mode: orig,
        };
        std::fs::set_permissions(&rig.dir, std::fs::Permissions::from_mode(0o555)).expect("deny");
        let denied = match std::fs::write(rig.dir.join("t5g-deny-probe"), "x") {
            Err(why) if why.kind() == std::io::ErrorKind::PermissionDenied => why.to_string(),
            Err(why) => panic!("denial premise broken: {why:?}"),
            Ok(()) => {
                drop(guard);
                let _ = std::fs::remove_dir_all(&root);
                return;
            }
        };
        let refusal = run_b(&staged, &mut out, &mut err).expect_err("B refuses a denied dir");
        assert_eq!(
            refusal,
            format!(
                "the session directory '{file}' is not a directory. Seat cleanup failed (the meta was not published, and nothing changed: {denied}); the outcome is uncertain — inspect or repair the session meta before retrying or retiring.",
                file = file.display()
            )
        );
        drop(guard);
        assert_eq!(
            std::fs::read(rig.dir.join("meta")).expect("post"),
            pre_bytes
        );
        let row = format!("seat.{}=scout", staged.slot);
        assert!(rig.meta().contains(&row), "row kept");
        assert!(stamp.is_file(), "stamp kept");
        assert_eq!(
            std::fs::read(rig.dir.join("workspace.md")).expect("m"),
            manifest
        );
        assert_eq!(panes(), before, "no new window");
        let dir_meta = std::fs::metadata(&rig.dir).expect("mode");
        let restored = std::os::unix::fs::MetadataExt::mode(&dir_meta) & 0o777;
        assert_eq!(restored, orig);
        let events_now = std::fs::read(rig.dir.join("events.jsonl")).ok();
        assert_eq!(events_now, events_before);
        let retry = rig.dir.join(format!("brief-retry.{}.rec", staged.slot));
        assert!(!retry.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "T5h plants a symlinked spelling before production A"
    )]
    fn tmux_b2a_t5h_symlinked_spelling_threads_to_window_unresolved() {
        let root = std::env::temp_dir().join(format!("ae-b2a-t5h-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a root");
        let rig = TmuxRig::new("t5h", "ae-tmux-t5h", "grok");
        let (real, link) = (root.join("real"), root.join("link"));
        std::fs::create_dir(&real).expect("a real dir");
        std::os::unix::fs::symlink(&real, &link).expect("a symlink");
        let link_spelling = link.display().to_string();
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let repointed = meta.replacen(
            &format!("work_dir={}", rig.scratch.display()),
            &format!("work_dir={}", link.display()),
            1,
        );
        std::fs::write(rig.dir.join("meta"), &repointed).expect("repointed meta");
        let tail = ["scout", "--using", "fake", "go"]
            .map(str::to_owned)
            .to_vec();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let staged =
            super::record_spawned_seat(&rig.dir, &tail, Timestamp::now(), None, Some(&root), &root)
                .expect("staged");
        assert!(!rig.meta().contains("work_dir.spawned.0="), "no seat row");
        assert_eq!(staged.session.work_dir, link_spelling, "A keeps link");
        let before = crate::transport::observe_panes(&rig.server(), &rig.session).expect("panes");
        let (pane, spelling, held) =
            super::start_spawned_pane(&rig.dir, &staged, "", Timestamp::now(), &mut out, &mut err)
                .expect("B opens");
        let real_canon = std::fs::canonicalize(&real).expect("real canon");
        assert_eq!(held.canonical, real_canon, "held is the real canon");
        assert_eq!(held.provenance, crate::meta::SeatProvenance::Inherited);
        assert_eq!(spelling, staged.session.work_dir, "B returns its spelling");
        let cwd = rig.pane_cwd(&pane);
        assert_eq!(cwd, real_canon.display().to_string(), "cwd physical");
        let after = crate::transport::observe_panes(&rig.server(), &rig.session).expect("panes");
        assert_eq!((before.len(), after.len()), (1, 2), "exactly one window");
        let retry = rig.dir.join("brief-retry.spawned.0.rec");
        let prompt = crate::run::prompt_file(&rig.dir, &staged.slot);
        assert!(!retry.exists() && !prompt.exists(), "no B artifacts");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "T5j rewrites session scalar and drops the row post-B"
    )]
    fn tmux_b2a_t5j_provenance_flip_takes_full() {
        let root = std::env::temp_dir().join(format!("ae-b2a-t5j-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let target = root.join("target");
        let state = root.join("state");
        std::fs::create_dir_all(&target).expect("a target");
        std::fs::create_dir_all(&state).expect("a state root");
        let (rig, staged, held, pane) = b2a_branch_rig("t5j", "ae-tmux-t5j", Some(&target), &state);
        assert_eq!(held.provenance, crate::meta::SeatProvenance::Explicit);
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let row_canon = std::fs::canonicalize(&target).expect("row canon");
        let body = meta
            .replacen(
                &format!("work_dir={}", rig.scratch.display()),
                &format!("work_dir={}", row_canon.display()),
                1,
            )
            .replacen(
                &format!("work_dir.{}={}\n", staged.slot, row_canon.display()),
                "",
                1,
            );
        std::fs::write(rig.dir.join("meta"), &body).expect("surgery");
        assert_eq!(
            crate::meta::raw_seat_work_dir(body.as_bytes(), &staged.slot),
            Ok(None)
        );
        let spelling = body
            .lines()
            .find(|line| line.starts_with("work_dir="))
            .expect("row");
        assert_eq!(
            std::fs::canonicalize(spelling.strip_prefix("work_dir=").expect("v")).expect("canon"),
            held.canonical
        );
        let manifest_path = rig.dir.join("workspace.md");
        std::fs::write(&manifest_path, "scout-stale-sentinel\n").expect("planted sentinel");
        let events = rig.dir.join("events.jsonl");
        let events_before = std::fs::read(&events).ok();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let turned = super::spawn_launch_turn_branch(
            &rig.dir, &staged, &held, "go", "actor", &pane, "scout", &mut out, &mut err,
        )
        .expect("branch io");
        let failure = match turned {
            Err(failure) => failure,
            other => panic!("expected Full failure, got {other:?}"),
        };
        assert_eq!(failure.mode, super::RollbackMode::Full);
        assert!(failure.message.contains("spawned.0"), "{}", failure.message);
        assert!(!rig.meta().contains("spawned.0="), "seat removed");
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert!(
            slots.iter().all(|seen| seen.slot != "spawned.0"),
            "{slots:?}"
        );
        assert!(
            !rig.dir.join("brief-retry.spawned.0.rec").exists(),
            "no retry"
        );
        assert!(
            !crate::run::prompt_file(&rig.dir, &staged.slot).exists(),
            "no prompt stored"
        );
        let manifest = std::fs::read_to_string(&manifest_path).expect("manifest");
        assert!(
            !manifest.contains("scout"),
            "regen sans sentinel: {manifest}"
        );
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp kept"
        );
        assert_eq!(
            std::fs::read(&events).ok(),
            events_before,
            "events unchanged"
        );
        assert!(held.canonical.is_dir(), "old canonical still alive");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "T5k poisons the row, then Skips the fold over it"
    )]
    fn tmux_b2a_t5k_skip_malformed_snapshot_takes_preserve() {
        let root = std::env::temp_dir().join(format!("ae-b2a-t5k-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let target = root.join("target");
        let state = root.join("state");
        std::fs::create_dir_all(&target).expect("a target");
        std::fs::create_dir_all(&state).expect("a state root");
        let (rig, mut staged, held, pane) =
            b2a_branch_rig("t5k", "ae-tmux-t5k", Some(&target), &state);
        // Skip the fold: an empty prompt gates Skip on every channel, so a
        // PasteFallback here would prove validation was bypassed.
        staged.argv.prompt.clear();
        let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
        let row = format!("work_dir.{}=", staged.slot);
        let start = meta.find(&row).expect("the row") + row.len();
        let end = meta[start..].find('\n').expect("eol") + start;
        let mut poisoned = meta.into_bytes();
        poisoned[end - 1] = 0x07;
        std::fs::write(rig.dir.join("meta"), &poisoned).expect("poisoned meta");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let turned = super::spawn_launch_turn_branch(
            &rig.dir, &staged, &held, "go", "actor", &pane, "scout", &mut out, &mut err,
        )
        .expect("branch io");
        let failure = match turned {
            Err(failure) => failure,
            other => panic!("expected Preserve failure, got {other:?}"),
        };
        assert_eq!(failure.mode, super::RollbackMode::Preserve);
        assert_eq!(failure.message, PRESERVE_POISON_LINE);
        assert_eq!(
            std::fs::read(rig.dir.join("meta")).expect("post bytes"),
            poisoned,
            "meta byte-identical"
        );
        let slots = crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
        assert!(
            slots.iter().all(|seen| seen.slot != "spawned.0"),
            "{slots:?}"
        );
        assert!(
            !rig.dir.join("brief-retry.spawned.0.rec").exists(),
            "no retry"
        );
        assert!(
            rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
            "stamp kept"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "T5l plants a canon-equal row staging never saw, both gates"
    )]
    fn tmux_b2a_t5l_skip_canon_equal_new_row_takes_full() {
        use std::fmt::Write as _;
        let root = std::env::temp_dir().join(format!("ae-b2a-t5l-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let legs = [
            ("t5l-skip", "ae-tmux-t5l-skip", true),
            ("t5l-try", "ae-tmux-t5l-try", false),
        ];
        for (tag, session, skip) in legs {
            let (rig, mut staged, held, pane) = b2a_branch_rig(tag, session, None, &root);
            if skip {
                staged.argv.prompt.clear();
            }
            // A VALID row staging never saw, canon-equal to held: only the
            // presence-vs-staged check can refuse it, on either gate.
            let mut body = rig.meta();
            if !body.ends_with('\n') {
                body.push('\n');
            }
            let disp = held.canonical.display();
            writeln!(body, "work_dir.{}={}", staged.slot, disp).expect("row");
            std::fs::write(rig.dir.join("meta"), &body).expect("new row");
            let mut out = Vec::new();
            let mut err = Vec::new();
            let turned = super::spawn_launch_turn_branch(
                &rig.dir, &staged, &held, "go", "actor", &pane, "scout", &mut out, &mut err,
            )
            .expect("branch io");
            let failure = match turned {
                Err(failure) => failure,
                other => panic!("expected Full failure, got {other:?}"),
            };
            assert_eq!(failure.mode, super::RollbackMode::Full);
            assert!(
                failure.message.contains("changed since staging"),
                "presence mismatch, not a row refusal: {}",
                failure.message
            );
            if skip {
                assert!(!rig.meta().contains("spawned.0="), "seat removed");
                let slots =
                    crate::transport::observe_slots(&rig.server(), &rig.session).expect("slots");
                assert!(
                    slots.iter().all(|seen| seen.slot != "spawned.0"),
                    "{slots:?}"
                );
                assert!(
                    !rig.dir.join("brief-retry.spawned.0.rec").exists(),
                    "no retry"
                );
                assert!(
                    !crate::run::prompt_file(&rig.dir, &staged.slot).exists(),
                    "no prompt stored"
                );
                assert!(
                    rig.dir.join(crate::store::LAUNCH_ATTEMPT).is_file(),
                    "stamp kept"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
