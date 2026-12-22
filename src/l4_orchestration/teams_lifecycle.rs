//! `teams start|stop|status|resolve` — the Teams bridge's LIFECYCLE.
//!
//! One daemon per state root: the owner lock `<ae-home>/teams/owner.lock`
//! decides it, whatever tmux server the daemon runs on. The daemon
//! (`_teams-run`, [`daemon`]) proves its own pane, opens the bridge state and
//! then writes the owner record ([`owner`]); `start` waits for that record as
//! its acknowledgement, and `stop` kills only the session that record proves.
//! Every doubt refuses: nothing is killed on an owner that does not prove.
//!
//! A start on a running daemon releases nothing: it reports the halts and the
//! remedy. Only a fresh start releases the Send, Target and Account halts.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::inventory::ServerId;
use crate::meta::Selector;
use crate::session_tmux::{Op, argv};
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::store;
use crate::teams::{Client, Halt, Settings, Worker, load_settings, read_halts};
use crate::telegram::bridge::Paths;
use crate::telegram_lifecycle::{Lifecycle, control_lock_for};
use crate::{tmux, transport};

mod daemon;
pub(crate) mod intent;
pub mod owner;
mod resolve;
pub mod source;

#[cfg(test)]
pub(crate) use crate::telegram_lifecycle::config_write_lock;
#[cfg(test)]
pub(crate) use daemon::Timers;
pub use daemon::daemon;

use intent::Intent;
use owner::{Owner, Record};
use source::{Source, SourceRead, Told};

/// The usage line, plus the two path and two server flags.
pub const USAGE: &str = "Usage: ae teams <start|stop|status|resolve <nonce> (--not-sent|--sent <created-id>)> [--config <file>] [--home <dir>] [--server-kind <kind>] [--server <value>]";

/// Why a resolve that cannot name its caller refuses.
const UNKNOWN_CALLER: &str = "Error: ae teams resolve could not name its caller; run it from your own ae pane or a plain shell";

/// The tmux session the bridge runs in.
pub const TMUX_SESSION: &str = "ae-teams";

/// The daemon body's internal verb; the CLI shell parses it from here.
pub const RUN_COMMAND: &str = "_teams-run";

/// The Teams bridge's lifecycle.
pub(crate) const TEAMS: Lifecycle = Lifecycle {
    tmux_session: TMUX_SESSION,
    state_dir: "teams",
    section: "teams",
    control_lock: "control.lock",
    run_command: RUN_COMMAND,
};

/// The owner lock's name inside the state directory.
const OWNER_LOCK: &str = "owner.lock";

/// How long `start`/`stop` wait for the control lock.
const CONTROL_WAIT: Duration = Duration::from_secs(5);

/// How long an intent write waits for the shared config-write lock.
const INTENT_WAIT: Duration = Duration::from_secs(2);

/// How long `start` waits for the daemon's owner record.
const ACK_WAIT: Duration = Duration::from_secs(10);

/// How long `stop` waits for the killed daemon to free the owner lock.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// How often a wait re-reads what it waits for.
const POLL: Duration = Duration::from_millis(50);

/// The halts a stop and a fresh start release.
const REMEDY: &str = "ae teams stop, then ae teams start releases Send, Target and Account halts";

/// The tmux option the daemon stamps on its own session.
const STAMP_OPTION: &str = "@ae_session_uuid";

/// What probing the owner lock said.
#[derive(Debug)]
pub(crate) enum OwnerLock {
    /// No lock file: no daemon ever ran here, or the state root is new.
    Absent,
    /// The lock was free; the handle holds it now.
    Free(std::fs::File),
    /// Another process holds it.
    Held,
    /// The lock path could not be probed.
    Unprobed,
}

/// Probe the owner lock in `state_dir` without creating anything.
pub(crate) fn probe_owner(state_dir: &Path) -> OwnerLock {
    // Nothing is opened through a state path that is not a real directory: a
    // link to another root would hand us that root's owner.
    if !matches!(
        store::source_presence(state_dir),
        store::SourcePresence::Absent
    ) && store::prove_real_directory(state_dir).is_err()
    {
        return OwnerLock::Unprobed;
    }
    let path = state_dir.join(OWNER_LOCK);
    match store::source_presence(&path) {
        store::SourcePresence::Absent => OwnerLock::Absent,
        store::SourcePresence::Irregular(_) => OwnerLock::Unprobed,
        store::SourcePresence::Regular => match store::lock(&path, Duration::ZERO) {
            Ok(file) => OwnerLock::Free(file),
            Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => OwnerLock::Held,
            Err(_) => OwnerLock::Unprobed,
        },
    }
}

/// What the owner lock and record say about the daemon.
enum Runtime {
    /// No daemon holds the owner lock.
    Stopped,
    /// The held lock's record proves this daemon.
    Running(Box<(Owner, tmux::SessionStamp)>),
    /// The lock is held (or unprobed) and nothing proves who holds it.
    Unknown(String),
}

/// The daemon's state, read only.
fn runtime(state_dir: &Path) -> Runtime {
    match probe_owner(state_dir) {
        OwnerLock::Absent | OwnerLock::Free(_) => Runtime::Stopped,
        OwnerLock::Unprobed => Runtime::Unknown("the owner lock could not be probed".to_owned()),
        OwnerLock::Held => match owner::read(state_dir) {
            Record::Parsed(record) => match prove(&record) {
                Ok(stamp) => Runtime::Running(Box::new((record, stamp))),
                Err(why) => Runtime::Unknown(why.to_owned()),
            },
            Record::Absent => {
                Runtime::Unknown("the owner lock is held and there is no owner record".to_owned())
            }
            Record::Damaged => Runtime::Unknown(
                "the owner lock is held and the owner record is damaged".to_owned(),
            ),
        },
    }
}

/// The tmux server a record names, by its physical socket.
fn record_server(record: &Owner) -> ServerId {
    ServerId::Selected(Selector::Socket(PathBuf::from(&record.socket)))
}

/// Prove `record` on its own server: the same server incarnation, an
/// `ae-teams` session carrying the record's stamp, one pane whose pid is the
/// record's, and that process's start identity.
fn prove(record: &Owner) -> Result<tmux::SessionStamp, &'static str> {
    let server = record_server(record);
    let identity = transport::observe_server_identity(&server)
        .ok_or("the recorded tmux server did not answer")?;
    if identity.pid != record.server_pid.to_string()
        || identity.start != record.server_start.to_string()
    {
        return Err("the recorded tmux server is another incarnation");
    }
    let stamp = transport::observe_session_stamp(&server, TMUX_SESSION)
        .ok_or("the recorded tmux server has no ae-teams session")?;
    if stamp.server != identity || stamp.uuid != record.stamp {
        return Err("the ae-teams session carries another stamp");
    }
    if !one_pane_is(&server, record.pid) {
        return Err("the ae-teams pane is another process");
    }
    if identity_of(record.pid).as_deref() != Some(record.identity.as_str()) {
        return Err("the recorded daemon process is another process");
    }
    Ok(stamp)
}

/// Whether `ae-teams` on `server` has exactly one pane, and its pid is `pid`.
fn one_pane_is(server: &ServerId, pid: u32) -> bool {
    transport::observe_watch_panes(server, TMUX_SESSION)
        .is_some_and(|panes| matches!(panes.as_slice(), [pane] if pane.pane_pid == Some(pid)))
}

/// The start identity of `pid`, or `None` when `ps` could not say.
fn identity_of(pid: u32) -> Option<String> {
    match transport::run_ps_observed(&crate::procs::PsArgv::lstart_of(pid)) {
        Some((true, printed)) => crate::procs::start_identity(&printed),
        _ => None,
    }
}

/// The halts' display names, in the worker's order.
fn halt_names(halts: &[Halt]) -> String {
    let names: Vec<&str> = halts
        .iter()
        .map(|halt| match halt {
            Halt::Auth => "Auth",
            Halt::Send => "Send",
            Halt::Target => "Target",
            Halt::Account => "Account",
            Halt::Rate(_) => "Rate",
        })
        .collect();
    names.join(", ")
}

/// The `halts:` row and, when a stop and start would release one, the remedy.
fn write_halts(state_dir: &Path, out: &mut impl Write) -> crate::error::Result<()> {
    if matches!(
        store::source_presence(state_dir),
        store::SourcePresence::Absent
    ) {
        writeln!(out, "  halts:   none")?;
        return Ok(());
    }
    if store::prove_real_directory(state_dir).is_err() {
        writeln!(
            out,
            "  halts:   unreadable (the state directory is not a directory)"
        )?;
        return Ok(());
    }
    match read_halts(state_dir) {
        Ok(halts) if halts.is_empty() => writeln!(out, "  halts:   none")?,
        Ok(halts) => {
            writeln!(out, "  halts:   {}", halt_names(&halts))?;
            if halts
                .iter()
                .any(|halt| matches!(halt, Halt::Send | Halt::Target | Halt::Account))
            {
                writeln!(out, "  remedy:  {REMEDY}")?;
            }
        }
        Err(_) => writeln!(out, "  halts:   unreadable")?,
    }
    Ok(())
}

/// `teams <start|stop|status|resolve …> [--config <file>] [--home <dir>]
/// [--server-kind <kind>] [--server <value>]`. A `resolve` from here cannot
/// name its caller and refuses: the CLI enters through [`run_by`].
///
/// # Errors
///
/// Only writing to `out`/`err`; every refusal is an exit code, not an `Err`.
pub fn run(
    ae_home: &Path,
    tail: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let now = crate::time::Timestamp::now().epoch();
    run_inner(ae_home, tail, &|| Err(UNKNOWN_CALLER), now, out, err)
}

/// [`run`] for the CLI: `caller` names the actor of a `resolve`, and only
/// that verb reads it, so `start`, `stop` and `status` admit every caller
/// exactly as before.
///
/// # Errors
///
/// Only writing to `out`/`err`; every refusal is an exit code, not an `Err`.
pub fn run_by(
    ae_home: &Path,
    tail: &[String],
    caller: &dyn Fn() -> Result<String, &'static str>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let now = crate::time::Timestamp::now().epoch();
    run_inner(ae_home, tail, caller, now, out, err)
}

/// [`run`] with a fixed actor and clock, for the resolve specification.
#[cfg(test)]
pub(crate) fn run_with_actor(
    ae_home: &Path,
    tail: &[String],
    actor: &str,
    now: i64,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    run_inner(ae_home, tail, &|| Ok(actor.to_owned()), now, out, err)
}

fn run_inner(
    ae_home: &Path,
    tail: &[String],
    caller: &dyn Fn() -> Result<String, &'static str>,
    now: i64,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let mut typed = Typed::default();
    let mut action = None;
    // The words of a `resolve`, its `--sent` value kept beside its flag.
    let mut words: Vec<String> = Vec::new();
    let (mut kind, mut value) = (String::new(), String::new());
    let mut rest = tail;
    while let [word, after @ ..] = rest {
        rest = after;
        match word.as_str() {
            "--config" | "--home" | "--preamble-config" | "--server-kind" | "--server" => {
                let Some((given, tail)) = rest.split_first() else {
                    writeln!(err, "{USAGE}")?;
                    return Ok(EXIT_USAGE);
                };
                match word.as_str() {
                    // Absolute before the daemon runs in another directory.
                    "--config" => typed.config = Some(crate::doors::cwd().join(given)),
                    "--home" => typed.home = Some(crate::doors::cwd().join(given)),
                    "--preamble-config" => typed.preamble = Some(crate::doors::cwd().join(given)),
                    "--server-kind" => given.clone_into(&mut kind),
                    _ => given.clone_into(&mut value),
                }
                rest = tail;
            }
            "start" | "stop" | "status" | "resolve" if action.is_none() => {
                action = Some(word.clone());
            }
            _ if action.as_deref() == Some("resolve") => {
                words.push(word.clone());
                if word == "--sent" {
                    let Some((id, tail)) = rest.split_first() else {
                        writeln!(err, "{USAGE}")?;
                        return Ok(EXIT_USAGE);
                    };
                    words.push(id.clone());
                    rest = tail;
                }
            }
            _ => {
                writeln!(err, "{USAGE}")?;
                return Ok(EXIT_USAGE);
            }
        }
    }
    let server = match ServerId::from_typed_flags(&kind, &value) {
        Ok(server) => server,
        Err(line) => {
            writeln!(err, "{line}")?;
            return Ok(EXIT_USAGE);
        }
    };
    match action.as_deref().unwrap_or("status") {
        "start" => {
            if let Some(core) = own_core() {
                start_typed(ae_home, &typed, &server, &core, ACK_WAIT, out, err)
            } else {
                writeln!(err, "ae teams: this process cannot name its own binary")?;
                Ok(EXIT_FAILED)
            }
        }
        "stop" => stop(ae_home, &typed, out, err),
        "resolve" => {
            let Some(request) = resolve::parse(&words) else {
                writeln!(err, "{USAGE}")?;
                return Ok(EXIT_USAGE);
            };
            match caller() {
                Ok(actor) => resolve_typed(ae_home, &typed, &request, &actor, now, out, err),
                Err(why) => {
                    writeln!(err, "{why}")?;
                    Ok(EXIT_FAILED)
                }
            }
        }
        // A bare `ae teams` is `status`.
        _ => status_typed(ae_home, &typed, now, out, err),
    }
}

/// `teams resolve` for the typed paths, as `status` resolves them: it acts
/// on the recorded source, and a typed path that differs from it names no
/// bridge here.
fn resolve_typed(
    ae_home: &Path,
    typed: &Typed,
    request: &resolve::Request,
    actor: &str,
    now: i64,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    match typed.resolve(ae_home) {
        Resolved::Same(paths) => resolve::resolve(&paths, request, actor, now, out, err),
        Resolved::Damaged => {
            writeln!(
                err,
                "ae teams: the bridge source is unreadable ({}); nothing was resolved",
                ae_home
                    .join(TEAMS.state_dir)
                    .join(source::SOURCE_FILE)
                    .display()
            )?;
            Ok(EXIT_FAILED)
        }
        Resolved::Differs(recorded, _) => {
            writeln!(
                err,
                "ae teams: the bridge runs from {} (home {}); a different --config or --home names no bridge here; nothing was resolved",
                recorded.config.display(),
                recorded.home.display()
            )?;
            Ok(EXIT_FAILED)
        }
    }
}

/// This binary, as a start and a revive spawn it: the one self-resolution
/// site. The upgrade restart spawns the core it is handed instead.
fn own_core() -> Option<PathBuf> {
    crate::shape::resolved_exe()
}

/// The paths one command was handed: the typed `--config` and `--home`, and
/// the global config the CLI preamble passed (`--preamble-config`).
#[derive(Default)]
struct Typed {
    config: Option<PathBuf>,
    home: Option<PathBuf>,
    preamble: Option<PathBuf>,
}

/// The paths a command acts on.
enum Resolved {
    /// The recorded source, or with none recorded the typed flags, else the
    /// preamble, else the defaults.
    Same(Paths),
    /// A typed flag that differs from the recorded source (first), and the
    /// paths it names: a move for `start`, a refusal for `stop` and `status`.
    Differs(Source, Paths),
    /// The source file is there and unreadable.
    Damaged,
}

impl Typed {
    /// Both paths of `paths`, as if typed.
    #[cfg(test)]
    fn explicit(paths: &Paths) -> Self {
        Self {
            config: Some(paths.config.clone()),
            home: Some(paths.home.clone()),
            preamble: None,
        }
    }

    /// Resolve against the source recorded under `ae_home` now. The preamble
    /// never moves a recorded source: only a typed flag does. A start and a
    /// stop resolve again under the control lock, so a move that won the lock
    /// first is what they act on.
    fn resolve(&self, ae_home: &Path) -> Resolved {
        let mut paths = Paths::under(ae_home);
        match source::read(&paths.ae_home.join(TEAMS.state_dir)) {
            SourceRead::Damaged => Resolved::Damaged,
            SourceRead::Recorded(recorded) => {
                let differs = self.config.as_ref().is_some_and(|c| *c != recorded.config)
                    || self.home.as_ref().is_some_and(|h| *h != recorded.home);
                paths.config = self
                    .config
                    .clone()
                    .unwrap_or_else(|| recorded.config.clone());
                paths.home = self.home.clone().unwrap_or_else(|| recorded.home.clone());
                if differs {
                    Resolved::Differs(recorded, paths)
                } else {
                    Resolved::Same(paths)
                }
            }
            SourceRead::Absent => {
                if let Some(config) = self.config.clone().or_else(|| self.preamble.clone()) {
                    paths.config = config;
                }
                if let Some(home) = self.home.clone() {
                    paths.home = home;
                }
                Resolved::Same(paths)
            }
        }
    }

    /// The paths a `start` (a move allowed) or a `stop` acts on now, or
    /// `None` with the refusal written.
    fn admitted(
        &self,
        ae_home: &Path,
        moves: bool,
        err: &mut impl Write,
    ) -> crate::error::Result<Option<Paths>> {
        match self.resolve(ae_home) {
            Resolved::Damaged => {
                writeln!(
                    err,
                    "ae teams: the bridge source is unreadable ({}); nothing was changed",
                    ae_home
                        .join(TEAMS.state_dir)
                        .join(source::SOURCE_FILE)
                        .display()
                )?;
                Ok(None)
            }
            Resolved::Differs(recorded, _) if !moves => {
                writeln!(
                    err,
                    "ae teams: the bridge runs from {} (home {}); a different --config or --home would not stop it; nothing was stopped",
                    recorded.config.display(),
                    recorded.home.display()
                )?;
                Ok(None)
            }
            Resolved::Same(paths) | Resolved::Differs(_, paths) => Ok(Some(paths)),
        }
    }
}

/// Why a stamped seat cannot be named in an audit line.
const SEAT_UNNAMED: &str = "the calling seat names no session or agent";

/// The actor `ae teams resolve` audits for its caller: `human` for a shell
/// or a pane ae did not stamp, `<session>/<agent>` for a stamped seat.
///
/// # Errors
/// A stamped seat without both its session and its agent name.
pub fn actor(
    slot: Option<&str>,
    session: Option<&str>,
    agent: Option<&str>,
) -> Result<String, &'static str> {
    if slot.is_none_or(str::is_empty) {
        return Ok("human".to_owned());
    }
    let session = session.filter(|name| !name.is_empty());
    let agent = agent.filter(|name| !name.is_empty());
    match (session, agent) {
        (Some(session), Some(agent)) => Ok(format!("{session}/{agent}")),
        _ => Err(SEAT_UNNAMED),
    }
}

/// The state directory under `<ae-home>`.
fn state_dir(paths: &Paths) -> PathBuf {
    paths.ae_home.join(TEAMS.state_dir)
}

/// Whether the config holds a `[teams]` section; the refusal is written.
fn configured(paths: &Paths, err: &mut impl Write) -> crate::error::Result<bool> {
    match intent::read(&paths.config) {
        Ok(Intent::Section { .. }) => Ok(true),
        Ok(Intent::NoConfig | Intent::NoSection) => {
            writeln!(
                err,
                "ae teams: not configured (no [teams] section in {})",
                paths.config.display()
            )?;
            Ok(false)
        }
        Err(why) => {
            writeln!(
                err,
                "ae teams: cannot read the [teams] intent in {} ({why:?})",
                paths.config.display()
            )?;
            Ok(false)
        }
    }
}

/// The bridge settings, or `None` with the refusal written: no `[teams]`
/// section, an unreadable intent or settings the bridge would refuse.
fn settings_of(paths: &Paths, err: &mut impl Write) -> crate::error::Result<Option<Settings>> {
    if !configured(paths, err)? {
        return Ok(None);
    }
    match load_settings(&paths.config, &paths.home) {
        Ok(Some(settings)) => Ok(Some(settings)),
        Ok(None) => {
            writeln!(err, "ae teams: not configured")?;
            Ok(None)
        }
        Err(why) => {
            writeln!(err, "Error: {why}")?;
            Ok(None)
        }
    }
}

/// Record `enabled = true`; `false` with the refusal written when the write
/// failed or the `[teams]` section is gone.
fn record_enabled(paths: &Paths, err: &mut impl Write) -> crate::error::Result<bool> {
    match intent::persist(&paths.config, true, INTENT_WAIT) {
        Ok(Intent::Section { enabled: true }) => Ok(true),
        Ok(_) => {
            writeln!(
                err,
                "ae teams: not configured (the [teams] section is gone); nothing was started"
            )?;
            Ok(false)
        }
        Err(why) => {
            writeln!(err, "ae teams: could not record teams.enabled ({why:?})")?;
            Ok(false)
        }
    }
}

/// The start path with the core and the acknowledgement bound named, for
/// `paths` as if both were typed: a move when they differ from the record.
///
/// # Errors
///
/// Only writing to `out`/`err`.
#[cfg(test)]
pub(crate) fn start_with(
    paths: &Paths,
    server: &ServerId,
    core: &Path,
    ack_wait: Duration,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    start_typed(
        &paths.ae_home,
        &Typed::explicit(paths),
        server,
        core,
        ack_wait,
        out,
        err,
    )
}

/// The source a start of `paths` records.
fn wanted_of(paths: &Paths) -> Source {
    Source {
        config: paths.config.clone(),
        home: paths.home.clone(),
    }
}

/// Every check a start makes before it may create anything, and again under
/// the control lock: the settings load, the source would record and the state
/// path is a real directory or absent. `None` with the refusal written.
fn start_checks(paths: &Paths, err: &mut impl Write) -> crate::error::Result<Option<Settings>> {
    let Some(settings) = settings_of(paths, err)? else {
        return Ok(None);
    };
    if source::render(&wanted_of(paths)).is_none() {
        writeln!(
            err,
            "ae teams: could not record the bridge source (a path is not absolute UTF-8 of at most 1024 bytes without control characters); nothing was changed"
        )?;
        return Ok(None);
    }
    let state = state_dir(paths);
    if !matches!(
        store::source_presence(&state),
        store::SourcePresence::Absent
    ) && store::prove_real_directory(&state).is_err()
    {
        writeln!(
            err,
            "ae teams: state unknown ({} is not a real directory); nothing was started",
            state.display()
        )?;
        return Ok(None);
    }
    Ok(Some(settings))
}

/// `teams start`: the typed paths resolved before the control lock and again
/// under it.
#[allow(
    clippy::too_many_lines,
    reason = "the start order of docs/reference/teams.md, one step per paragraph"
)]
fn start_typed(
    ae_home: &Path,
    typed: &Typed,
    server: &ServerId,
    core: &Path,
    ack_wait: Duration,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    // BEFORE the lock: a start that cannot work leaves nothing behind.
    let Some(paths) = typed.admitted(ae_home, true, err)? else {
        return Ok(EXIT_FAILED);
    };
    if start_checks(&paths, err)?.is_none() {
        return Ok(EXIT_FAILED);
    }
    let Ok(_control) = control_lock_for(&TEAMS, ae_home, CONTROL_WAIT) else {
        writeln!(err, "ae teams: busy (start/stop in progress) — try again")?;
        return Ok(EXIT_FAILED);
    };
    // Again under the lock: a move or a config edit may have won it first.
    let Some(paths) = typed.admitted(ae_home, true, err)? else {
        return Ok(EXIT_FAILED);
    };
    let paths = &paths;
    let Some(settings) = start_checks(paths, err)? else {
        return Ok(EXIT_FAILED);
    };
    let state = state_dir(paths);
    let wanted = wanted_of(paths);
    let recorded = match source::read(&state) {
        SourceRead::Damaged => {
            writeln!(
                err,
                "ae teams: the bridge source is unreadable; nothing was started"
            )?;
            return Ok(EXIT_FAILED);
        }
        SourceRead::Absent => None,
        SourceRead::Recorded(recorded) => Some(recorded),
    };
    let same_source = recorded.as_ref() == Some(&wanted);
    let lock = match probe_owner(&state) {
        OwnerLock::Held if same_source => return held_start(paths, &state, out, err),
        OwnerLock::Held => {
            writeln!(
                err,
                "ae teams: state unknown (the owner lock is held and the bridge may run from {}); run ae teams stop first; nothing was started",
                recorded.as_ref().map_or_else(
                    || "unrecorded paths".to_owned(),
                    |recorded| recorded.config.display().to_string()
                )
            )?;
            return Ok(EXIT_FAILED);
        }
        OwnerLock::Unprobed => {
            writeln!(
                err,
                "ae teams: state unknown (the owner lock could not be probed); run ae teams stop first; nothing was started"
            )?;
            return Ok(EXIT_FAILED);
        }
        OwnerLock::Free(file) => file,
        OwnerLock::Absent => {
            let Ok(file) = store::lock(&state.join(OWNER_LOCK), Duration::ZERO) else {
                writeln!(
                    err,
                    "ae teams: state unknown (the owner lock could not be taken); nothing was started"
                )?;
                return Ok(EXIT_FAILED);
            };
            file
        }
    };
    // Recorded under the held owner lock, before the state opens: autostart,
    // revive and the upgrade restart only ever act on this record.
    // The same source is synced again: a retry after a rename whose sync
    // failed makes that record durable before anything starts.
    let recorded = if same_source {
        source::sync_dir(&state).map_err(source::WriteFailed::Unsynced)
    } else {
        source::write(&state, &wanted)
    };
    match recorded {
        Ok(()) => {}
        Err(source::WriteFailed::Unwritten(why)) => {
            writeln!(
                err,
                "ae teams: could not record the bridge source ({why}); nothing was changed"
            )?;
            return Ok(EXIT_FAILED);
        }
        // The rename may stand after a crash: say so, and start nothing on a
        // record that is not durable.
        Err(unsynced @ source::WriteFailed::Unsynced(_)) => {
            writeln!(
                err,
                "ae teams: {unsynced}; the new source may or may not be recorded; nothing was enabled or started"
            )?;
            return Ok(EXIT_FAILED);
        }
    }
    let now = crate::time::Timestamp::now().epoch();
    let released = Worker::open(Client::new(settings), &state, now)
        .map_err(|why| format!("cannot open the bridge state ({why:?})"))
        .and_then(|mut worker| {
            worker
                .release_halts()
                .map_err(|why| format!("could not release halts ({why:?})"))
        });
    match released {
        Ok(halts) if halts.is_empty() => {}
        Ok(halts) => writeln!(out, "ae teams: released halts: {}", halt_names(&halts))?,
        Err(why) => {
            writeln!(
                err,
                "ae teams: the source was recorded; {why}; nothing was enabled or started"
            )?;
            return Ok(EXIT_FAILED);
        }
    }
    match intent::persist(&paths.config, true, INTENT_WAIT) {
        Ok(Intent::Section { enabled: true }) => {}
        Ok(_) => {
            writeln!(
                err,
                "ae teams: the source was recorded, the intent was not written (the [teams] section is gone); nothing started"
            )?;
            return Ok(EXIT_FAILED);
        }
        Err(why) => {
            writeln!(
                err,
                "ae teams: the source was recorded, the intent was not written (could not record teams.enabled: {why:?}); nothing started"
            )?;
            return Ok(EXIT_FAILED);
        }
    }
    drop(lock);
    spawn_and_wait(paths, server, core, ack_wait, out, err)
}

/// Spawn the daemon on `server` and wait for its owner record.
fn spawn_and_wait(
    paths: &Paths,
    server: &ServerId,
    core: &Path,
    ack_wait: Duration,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let stamp = crate::launch::generate_uuid();
    if !spawn(paths, server, core, &stamp) {
        writeln!(
            err,
            "ae teams: start not acknowledged (tmux could not start session {TMUX_SESSION})"
        )?;
        return Ok(EXIT_FAILED);
    }
    if acknowledged(&state_dir(paths), server, &stamp, ack_wait) {
        writeln!(out, "ae teams: started (tmux session {TMUX_SESSION})")?;
        return Ok(0);
    }
    writeln!(
        err,
        "ae teams: start not acknowledged within {} ms (tmux session {TMUX_SESSION}); nothing was killed",
        ack_wait.as_millis()
    )?;
    Ok(EXIT_FAILED)
}

/// A start that found the owner lock held: report a proven daemon and its
/// halts, refuse anything else.
fn held_start(
    paths: &Paths,
    state: &Path,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    match runtime(state) {
        Runtime::Running(proven) => {
            let (record, _) = *proven;
            if !record_enabled(paths, err)? {
                return Ok(EXIT_FAILED);
            }
            writeln!(
                out,
                "ae teams: already running (pid {}) in tmux session {TMUX_SESSION} on {}",
                record.pid, record.socket
            )?;
            write_halts(state, out)?;
            Ok(0)
        }
        Runtime::Stopped => {
            writeln!(
                err,
                "ae teams: busy (the owner lock changed hands) — try again"
            )?;
            Ok(EXIT_FAILED)
        }
        Runtime::Unknown(why) => {
            writeln!(err, "ae teams: state unknown ({why}); nothing was started")?;
            Ok(EXIT_FAILED)
        }
    }
}

/// Start `_teams-run` in its own session on `server`, with the stamp it must
/// prove and the server flags that name where it runs.
fn spawn(paths: &Paths, server: &ServerId, core: &Path, stamp: &str) -> bool {
    let mut command = vec![
        core.display().to_string(),
        TEAMS.run_command.to_owned(),
        paths.ae_home.display().to_string(),
        "--config".to_owned(),
        paths.config.display().to_string(),
        "--home".to_owned(),
        paths.home.display().to_string(),
    ];
    if let ServerId::Selected(selector) = server {
        let (kind, value) = match selector {
            Selector::Socket(path) => ("socket", path.display().to_string()),
            Selector::Name(name) => ("name", name.clone()),
        };
        command.extend([
            "--server-kind".to_owned(),
            kind.to_owned(),
            "--server".to_owned(),
            value,
        ]);
    }
    command.extend(["--stamp".to_owned(), stamp.to_owned()]);
    let work_dir = paths.home.display().to_string();
    transport::run_tmux_op(&argv(
        server,
        &Op::NewDaemonSession {
            name: TMUX_SESSION,
            work_dir: &work_dir,
            command: &command,
        },
    ))
    .0
}

/// Whether, within `wait`, the owner lock is held by another process both
/// before and after the owner record names `stamp`, names the socket `server`
/// answers on, and proves.
fn acknowledged(state: &Path, server: &ServerId, stamp: &str, wait: Duration) -> bool {
    let started = Instant::now();
    loop {
        // The record with OUR stamp first: only the daemon this start spawned
        // writes it, under the owner lock, so a probe before it could take a
        // free lock out from under a daemon still coming up.
        if let Record::Parsed(record) = owner::read(state)
            && record.stamp == stamp
            && matches!(probe_owner(state), OwnerLock::Held)
            && transport::observe_socket_path(server).as_deref() == Some(record.socket.as_str())
            && prove(&record).is_ok()
            && matches!(probe_owner(state), OwnerLock::Held)
        {
            return true;
        }
        if started.elapsed() >= wait {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

/// `teams stop` — disable first, then kill the proven daemon only. The typed
/// paths resolve before the control lock and again under it, so a move that
/// won the lock first is the bridge this stop disables and kills.
fn stop(
    ae_home: &Path,
    typed: &Typed,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let Some(paths) = typed.admitted(ae_home, false, err)? else {
        return Ok(EXIT_FAILED);
    };
    let state = state_dir(&paths);
    match intent::read(&paths.config) {
        Err(why) => {
            writeln!(
                err,
                "ae teams: cannot read the [teams] intent in {} ({why:?}); nothing was stopped",
                paths.config.display()
            )?;
            return Ok(EXIT_FAILED);
        }
        // Default off: no section and no state directory at all.
        Ok(Intent::NoConfig | Intent::NoSection)
            if matches!(
                store::source_presence(&state),
                store::SourcePresence::Absent
            ) =>
        {
            writeln!(out, "ae teams: was not running")?;
            return Ok(0);
        }
        Ok(_) => {}
    }
    if !matches!(
        store::source_presence(&state),
        store::SourcePresence::Absent
    ) && store::prove_real_directory(&state).is_err()
    {
        writeln!(
            err,
            "ae teams: no kill: {} is not a real directory; nothing was stopped",
            state.display()
        )?;
        return Ok(EXIT_FAILED);
    }
    let Ok(_control) = control_lock_for(&TEAMS, ae_home, CONTROL_WAIT) else {
        writeln!(err, "ae teams: busy (start/stop in progress) — try again")?;
        return Ok(EXIT_FAILED);
    };
    let Some(paths) = typed.admitted(ae_home, false, err)? else {
        return Ok(EXIT_FAILED);
    };
    if let Err(why) = intent::persist(&paths.config, false, INTENT_WAIT) {
        writeln!(
            err,
            "ae teams: could not record teams.enabled ({why:?}); nothing was stopped"
        )?;
        return Ok(EXIT_FAILED);
    }
    match runtime(&state) {
        Runtime::Stopped => {
            writeln!(out, "ae teams: was not running")?;
            Ok(0)
        }
        Runtime::Unknown(why) => {
            writeln!(err, "ae teams: no kill: {why}")?;
            Ok(EXIT_FAILED)
        }
        Runtime::Running(proven) => {
            let (record, stamp) = *proven;
            let _ = transport::stop_views_fenced(&record_server(&record), &stamp);
            if let Err(why) = owner_freed(&state, record.pid) {
                writeln!(err, "ae teams: stop sent, but {why}")?;
                return Ok(EXIT_FAILED);
            }
            writeln!(out, "ae teams: stopped")?;
            Ok(0)
        }
    }
}

/// Wait up to [`STOP_WAIT`] for the killed daemon `pid` to free the owner
/// lock: only a lock that is free (or gone) proves the daemon ended.
fn owner_freed(state: &Path, pid: u32) -> Result<(), String> {
    let started = Instant::now();
    loop {
        match probe_owner(state) {
            OwnerLock::Absent | OwnerLock::Free(_) => return Ok(()),
            OwnerLock::Unprobed => {
                return Err(format!(
                    "the owner lock could not be probed; pid {pid} may still run"
                ));
            }
            OwnerLock::Held if started.elapsed() >= STOP_WAIT => {
                return Err(format!("pid {pid} still holds the owner lock"));
            }
            OwnerLock::Held => std::thread::sleep(POLL),
        }
    }
}

/// `teams status` for the typed paths: a typed path that differs from the
/// recorded source is refused, since it names a bridge that does not run; a
/// damaged source shows the runtime with the intent unknown.
fn status_typed(
    ae_home: &Path,
    typed: &Typed,
    now: i64,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    match typed.resolve(ae_home) {
        Resolved::Same(paths) => status(&paths, true, now, out),
        Resolved::Damaged => status(&Paths::under(ae_home), false, now, out),
        Resolved::Differs(recorded, _) => {
            writeln!(
                err,
                "ae teams: the bridge runs from {} (home {}); a different --config or --home names no bridge here; nothing was read",
                recorded.config.display(),
                recorded.home.display()
            )?;
            Ok(EXIT_FAILED)
        }
    }
}

/// `teams status` — intent, runtime, halts and the unresolved posts; it
/// writes and creates nothing. Without a readable source (`sourced` false)
/// the intent is unknown: the default paths say nothing about the bridge.
fn status(
    paths: &Paths,
    sourced: bool,
    now: i64,
    out: &mut impl Write,
) -> crate::error::Result<u8> {
    let state = state_dir(paths);
    writeln!(out, "ae teams:")?;
    let intent = sourced.then(|| intent::read(&paths.config));
    match &intent {
        None => writeln!(out, "  intent:  unknown (the bridge source is unreadable)")?,
        Some(Ok(Intent::Section { enabled })) => writeln!(
            out,
            "  intent:  enabled={enabled} (in {})",
            paths.config.display()
        )?,
        Some(Ok(Intent::NoConfig | Intent::NoSection)) => writeln!(
            out,
            "  intent:  not configured (no [teams] section in {})",
            paths.config.display()
        )?,
        Some(Err(why)) => writeln!(
            out,
            "  intent:  unreadable ({why:?} in {})",
            paths.config.display()
        )?,
    }
    // The daemon's own loader: a status that says OK is a start that will not
    // refuse on settings.
    let mut digest = None;
    if matches!(intent, Some(Ok(Intent::Section { .. }))) {
        match load_settings(&paths.config, &paths.home) {
            Ok(Some(settings)) => {
                writeln!(out, "  config:  OK")?;
                digest = Some(settings.binding_digest());
            }
            Ok(None) => {}
            Err(why) => writeln!(out, "  config:  ERROR — {why}")?,
        }
    }
    match runtime(&state) {
        Runtime::Stopped => writeln!(out, "  runtime: stopped")?,
        Runtime::Running(proven) => writeln!(
            out,
            "  runtime: daemon running (pid {}) in tmux session {TMUX_SESSION} on {}",
            proven.0.pid, proven.0.socket
        )?,
        Runtime::Unknown(why) => writeln!(out, "  runtime: unknown ({why})")?,
    }
    match source::read(&state) {
        SourceRead::Recorded(recorded) => writeln!(
            out,
            "  source:  {} (home {})",
            recorded.config.display(),
            recorded.home.display()
        )?,
        SourceRead::Absent => writeln!(out, "  source:  none recorded")?,
        SourceRead::Damaged => writeln!(out, "  source:  unreadable")?,
    }
    write_halts(&state, out)?;
    writeln!(out, "  {}", reach_text(&state))?;
    resolve::write_status(paths, digest.as_deref(), now, out)?;
    writeln!(out, "  alerts:  {}", state.join("alerts").display())?;
    Ok(0)
}

/// What one autostart or revive did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Autostart {
    /// `AE_NO_AUTOSTART=1` or the launch's `--no-autostart`.
    Suppressed,
    /// No recorded source: no human ever started the bridge here (Q8).
    NoSource,
    /// The source file is there and unreadable.
    SourceDamaged,
    /// The recorded config has no `[teams]` section, or it is disabled.
    Off,
    /// The recorded config's `[teams]` intent cannot be read (told once).
    IntentUnreadable,
    /// The state path exists and is not a real directory.
    Irregular,
    /// A start, stop or another revive holds the control lock.
    Busy,
    /// The owner lock is held, or a revive spawned a daemon moments ago: a
    /// daemon is up or coming up.
    Held,
    /// The owner lock could not be probed (told once).
    Unprobed,
    /// The recorded settings do not load (told once).
    Refused(Told),
    /// The daemon session was started; nothing waits for its record.
    Spawned,
    /// tmux could not start the session, or no binary could be named (told
    /// once).
    SpawnFailed,
}

impl Autostart {
    /// What a launch tells its human about this verdict, or `None` when it
    /// needs no word. Only the launch reports here: the revive's lasting
    /// refusals are told once in the alerts file, and a source or a state
    /// path that cannot be used is shown by `ae teams status` and doctor.
    pub(crate) const fn problem(&self) -> Option<&'static str> {
        match self {
            Self::SourceDamaged => Some("the bridge source is unreadable; see ae teams status"),
            Self::IntentUnreadable => Some("the recorded config's [teams] intent cannot be read"),
            Self::Irregular => Some("the teams state path is not a real directory"),
            Self::Unprobed => Some("the owner lock could not be probed"),
            Self::Refused(_) => Some("the recorded settings do not load; see ae teams status"),
            Self::SpawnFailed => Some("the bridge session could not be started"),
            Self::Suppressed
            | Self::NoSource
            | Self::Off
            | Self::Busy
            | Self::Held
            | Self::Spawned => None,
        }
    }
}

/// How long a revive's spawn holds off another revive while its daemon takes
/// the owner lock. A reservation from the future (a clock set back) holds
/// nothing, so it can never hold the bridge off for longer than this.
const SPAWN_RESERVE_SECS: i64 = 10;

/// The recorded source's paths under `root`, or the verdict that ends an
/// autostart: no source, a damaged one, or a state path that is not a real
/// directory. It reads only.
fn recorded_source(root: &Path) -> Result<Paths, Autostart> {
    let mut paths = Paths::under(root);
    let state = state_dir(&paths);
    match store::source_presence(&state) {
        store::SourcePresence::Absent => return Err(Autostart::NoSource),
        _ if store::prove_real_directory(&state).is_err() => return Err(Autostart::Irregular),
        _ => {}
    }
    match source::read(&state) {
        SourceRead::Absent => Err(Autostart::NoSource),
        SourceRead::Damaged => Err(Autostart::SourceDamaged),
        SourceRead::Recorded(recorded) => {
            paths.config = recorded.config;
            paths.home = recorded.home;
            Ok(paths)
        }
    }
}

/// The recorded source's paths when its config enables the bridge; `Off`
/// for no section or a disabled one, `IntentUnreadable` when the intent
/// cannot be read.
fn recorded_paths(root: &Path) -> Result<Paths, Autostart> {
    let paths = recorded_source(root)?;
    match intent::read(&paths.config) {
        Ok(Intent::Section { enabled: true }) => Ok(paths),
        Ok(_) => Err(Autostart::Off),
        Err(_) => Err(Autostart::IntentUnreadable),
    }
}

/// Launch and revive entry: start the bridge on `server` with `core` from the
/// recorded source when it is enabled and no daemon owns the state root.
///
/// It never performs a first activation, never waits on the control lock,
/// never waits for the daemon's record and never releases a halt. A lasting
/// refusal is told once, in the alerts file, until a proven daemon runs.
pub(crate) fn autostart_on(
    root: &Path,
    server: &ServerId,
    core: &Path,
    no_autostart: bool,
) -> Autostart {
    if no_autostart {
        return Autostart::Suppressed;
    }
    // Before any lock and with no filesystem effect: no source, a damaged
    // one, an irregular state path or an intent that is off ends here. An
    // unreadable intent goes on to the lock, to be told.
    match recorded_paths(root) {
        Ok(_) | Err(Autostart::IntentUnreadable) => {}
        Err(verdict) => return verdict,
    }
    let Ok(_control) = control_lock_for(&TEAMS, root, Duration::ZERO) else {
        return Autostart::Busy;
    };
    // Again under the lock: a start or stop may have changed both.
    let paths = match recorded_paths(root) {
        Ok(paths) => paths,
        Err(Autostart::IntentUnreadable) => {
            tell_once(&root.join(TEAMS.state_dir), Told::Intent);
            return Autostart::IntentUnreadable;
        }
        Err(verdict) => return verdict,
    };
    let state = state_dir(&paths);
    match probe_owner(&state) {
        OwnerLock::Held => {
            let told = !source::read_told(&state).is_empty();
            if told && matches!(runtime(&state), Runtime::Running(_)) {
                let _ = source::write_told(&state, &[]);
            }
            return Autostart::Held;
        }
        OwnerLock::Unprobed => {
            tell_once(&state, Told::Unprobed);
            return Autostart::Unprobed;
        }
        // The probe's handle drops here: the daemon takes the lock itself.
        OwnerLock::Free(_) | OwnerLock::Absent => {}
    }
    // The control lock ends with this call, before the spawned daemon can
    // take the owner lock: the reservation closes that window for the next
    // revive, on any server.
    let now = crate::time::Timestamp::now().epoch();
    if source::read_spawning(&state)
        .is_some_and(|at| (0..SPAWN_RESERVE_SECS).contains(&now.saturating_sub(at)))
    {
        return Autostart::Held;
    }
    match load_settings(&paths.config, &paths.home) {
        Ok(Some(settings)) if settings.enabled() => {}
        Ok(_) => return Autostart::Off,
        Err(_) => {
            tell_once(&state, Told::Settings);
            return Autostart::Refused(Told::Settings);
        }
    }
    // The reservation and the recorded source are durable before the spawn.
    if source::write_spawning(&state, now).is_ok()
        && source::sync_dir(&state).is_ok()
        && spawn(&paths, server, core, &crate::launch::generate_uuid())
    {
        return Autostart::Spawned;
    }
    tell_once(&state, Told::Spawn);
    Autostart::SpawnFailed
}

/// Write `told`'s one alert line and then record it in the revive dedupe,
/// unless it was told already: a line that could not be appended is not
/// marked told, so the next tick tries again. Called only under the control
/// lock, in the real state directory.
fn tell_once(state: &Path, told: Told) {
    let mut already = source::read_told(state);
    if already.contains(&told) {
        return;
    }
    let line = format!(
        "{} ReviveRefused({told:?}): the teams bridge was not started; see ae teams status\n",
        crate::time::Timestamp::now()
    );
    if crate::telegram::append_private(&state.join("alerts"), &line).is_err() {
        return;
    }
    already.push(told);
    let _ = source::write_told(state, &already);
}

/// [`autostart_on`] with this binary as the core.
pub(crate) fn autostart(root: &Path, server: &ServerId, no_autostart: bool) -> Autostart {
    if no_autostart {
        return Autostart::Suppressed;
    }
    match own_core() {
        Some(core) => autostart_on(root, server, &core, no_autostart),
        None => Autostart::SpawnFailed,
    }
}

/// What every upgrade note that did not restart the bridge starts with.
const NO_RESTART: &str = "teams: did not restart the teams bridge";

/// The upgrade note for a state root with no recorded source (Q8).
const NO_SOURCE_NOTE: &str =
    "teams: no recorded bridge source; run ae teams stop, then ae teams start once to record it";

/// Why the upgrade restart did nothing, as its note: `None` when there is
/// nothing to say.
fn restart_refusal(verdict: &Autostart, never: bool) -> Option<String> {
    match verdict {
        Autostart::NoSource if never => None,
        Autostart::NoSource => Some(NO_SOURCE_NOTE.to_owned()),
        Autostart::SourceDamaged => Some(format!("{NO_RESTART}: the bridge source is unreadable")),
        Autostart::IntentUnreadable => Some(format!(
            "{NO_RESTART}: the recorded config's [teams] intent cannot be read"
        )),
        Autostart::Irregular => Some(format!(
            "{NO_RESTART}: the state path is not a real directory"
        )),
        _ => None,
    }
}

/// The upgrade restart, once per state root after the session sweep: a
/// proven daemon of an enabled, recorded bridge is replaced by one on `core`,
/// on its recorded server, from the recorded source. Halts stay. Recorded
/// settings that do not load keep the running bridge: its replacement could
/// not start.
///
/// `None` when there was nothing to do and nothing to say.
#[must_use]
pub fn restart_on(root: &Path, core: &Path) -> Option<String> {
    let state = root.join(TEAMS.state_dir);
    // Every check before the control lock, which creates the state directory.
    let never = store::source_presence(&state) == store::SourcePresence::Absent;
    if let Err(verdict) = recorded_paths(root) {
        return restart_refusal(&verdict, never);
    }
    let Ok(_control) = control_lock_for(&TEAMS, root, CONTROL_WAIT) else {
        return Some(format!("{NO_RESTART}: a start or stop is in progress"));
    };
    let paths = match recorded_paths(root) {
        Ok(paths) => paths,
        Err(verdict) => return restart_refusal(&verdict, false),
    };
    match runtime(&state) {
        Runtime::Stopped => None,
        Runtime::Unknown(why) => Some(format!("{NO_RESTART}: {why}")),
        Runtime::Running(proven) => {
            match load_settings(&paths.config, &paths.home) {
                Ok(Some(settings)) if settings.enabled() => {}
                Ok(_) => return Some(format!("{NO_RESTART}: the recorded config disables it")),
                Err(why) => {
                    return Some(format!(
                        "{NO_RESTART}: the recorded settings do not load ({why}); the running bridge stays"
                    ));
                }
            }
            // The recorded source must be durable before the running bridge
            // is stopped: a revive of the replacement reads it.
            if let Err(why) = source::sync_dir(&state) {
                return Some(format!(
                    "{NO_RESTART}: the recorded source cannot be synced ({why}); the running bridge stays"
                ));
            }
            let (record, stamp) = *proven;
            let server = record_server(&record);
            let _ = transport::stop_views_fenced(&server, &stamp);
            if let Err(why) = owner_freed(&state, record.pid) {
                return Some(format!("{NO_RESTART}: {why}"));
            }
            let stamp = crate::launch::generate_uuid();
            Some(if !spawn(&paths, &server, core, &stamp) {
                "teams: stopped the teams bridge; tmux could not start it again, the next revive retries"
                    .to_owned()
            } else if acknowledged(&state, &server, &stamp, ACK_WAIT) {
                "teams: restarted the teams bridge on the new core".to_owned()
            } else {
                "teams: restarted the teams bridge; it did not acknowledge in time".to_owned()
            })
        }
    }
}

/// The doctor's one `teams:` row: runtime, source, halts and reach. It reads
/// only and creates nothing.
#[cfg(test)]
pub(crate) fn doctor_row(root: &Path) -> String {
    doctor_verdict(root).1
}

/// The doctor's `teams:` row and whether it warns. The warning comes from the
/// state read, never from the row's words: a state path that is not a real
/// directory, a missing or damaged source beside existing state, an
/// unreadable intent, a runtime that does not prove, a stopped bridge whose
/// intent is enabled, or halts that cannot be read.
pub(crate) fn doctor_verdict(root: &Path) -> (bool, String) {
    let paths = Paths::under(root);
    let state = state_dir(&paths);
    if store::source_presence(&state) == store::SourcePresence::Absent {
        return (false, "teams: off (never started here)".to_owned());
    }
    if store::prove_real_directory(&state).is_err() {
        return (
            true,
            format!(
                "teams: unknown ({} is not a real directory)",
                state.display()
            ),
        );
    }
    // The intent of the recorded config: `Some(enabled)`, `None` unreadable.
    let (source, intent, mut warns) = match source::read(&state) {
        SourceRead::Recorded(recorded) => {
            // An unreadable intent warns whatever the runtime: a running
            // daemon does not make it healthy.
            match intent::read(&recorded.config) {
                Ok(Intent::Section { enabled }) => (
                    format!("source {}", recorded.config.display()),
                    Some(enabled),
                    false,
                ),
                Ok(Intent::NoConfig | Intent::NoSection) => (
                    format!("source {}", recorded.config.display()),
                    Some(false),
                    false,
                ),
                Err(_) => (
                    format!("source {} (intent unreadable)", recorded.config.display()),
                    None,
                    true,
                ),
            }
        }
        SourceRead::Absent => (
            "source none (run ae teams stop, then ae teams start)".to_owned(),
            Some(false),
            true,
        ),
        SourceRead::Damaged => ("source unreadable".to_owned(), None, true),
    };
    let runtime = match (runtime(&state), intent) {
        (Runtime::Running(proven), _) => {
            format!("running (pid {} on {})", proven.0.pid, proven.0.socket)
        }
        (Runtime::Stopped, Some(true)) => {
            warns = true;
            "stopped while enabled".to_owned()
        }
        (Runtime::Stopped, Some(false)) => "off".to_owned(),
        // The source or its intent is unreadable: already a warning.
        (Runtime::Stopped, None) => "stopped".to_owned(),
        (Runtime::Unknown(why), _) => {
            warns = true;
            format!("unknown ({why})")
        }
    };
    let halts = match read_halts(&state) {
        Ok(halts) if halts.is_empty() => "none".to_owned(),
        Ok(halts) => halt_names(&halts),
        Err(_) => {
            warns = true;
            "unreadable".to_owned()
        }
    };
    (
        warns,
        format!(
            "teams: {runtime}; {source}; halts {halts}; {}",
            reach_text(&state)
        ),
    )
}

/// The reach row's text for the state directory.
fn reach_text(state: &Path) -> String {
    crate::teams::reach_line(&crate::teams::read_reach(state))
}

#[cfg(test)]
mod tests;
