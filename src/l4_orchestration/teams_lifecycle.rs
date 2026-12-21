//! `teams start|stop|status` — the Teams bridge's LIFECYCLE.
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

#[cfg(test)]
pub(crate) use crate::telegram_lifecycle::config_write_lock;
#[cfg(test)]
pub(crate) use daemon::Timers;
pub use daemon::daemon;

use intent::Intent;
use owner::{Owner, Record};

/// The usage line, plus the two path and two server flags.
pub const USAGE: &str = "Usage: ae teams <start|stop|status> [--config <file>] [--home <dir>] [--server-kind <kind>] [--server <value>]";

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

/// `teams <start|stop|status> [--config <file>] [--home <dir>] [--server-kind
/// <kind>] [--server <value>]`.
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
    let mut paths = Paths::under(ae_home);
    let mut action = None;
    let (mut kind, mut value) = (String::new(), String::new());
    let mut rest = tail;
    while let [word, after @ ..] = rest {
        rest = after;
        match word.as_str() {
            "--config" | "--home" | "--server-kind" | "--server" => {
                let Some((given, tail)) = rest.split_first() else {
                    writeln!(err, "{USAGE}")?;
                    return Ok(EXIT_USAGE);
                };
                match word.as_str() {
                    // Absolute before the daemon runs in another directory.
                    "--config" => paths.config = crate::doors::cwd().join(given),
                    "--home" => paths.home = crate::doors::cwd().join(given),
                    "--server-kind" => given.clone_into(&mut kind),
                    _ => given.clone_into(&mut value),
                }
                rest = tail;
            }
            "start" | "stop" | "status" if action.is_none() => action = Some(word.clone()),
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
    match action.as_deref() {
        Some("start") => {
            if let Some(core) = crate::shape::resolved_exe() {
                start_with(&paths, &server, &core, ACK_WAIT, out, err)
            } else {
                writeln!(err, "ae teams: this process cannot name its own binary")?;
                Ok(EXIT_FAILED)
            }
        }
        Some("stop") => stop(&paths, out, err),
        // A bare `ae teams` is `status`.
        _ => status(&paths, out),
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

/// The start path with the core and the acknowledgement bound named.
///
/// # Errors
///
/// Only writing to `out`/`err`.
pub(crate) fn start_with(
    paths: &Paths,
    server: &ServerId,
    core: &Path,
    ack_wait: Duration,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    // BEFORE the lock: a start that cannot work leaves nothing behind.
    if settings_of(paths, err)?.is_none() {
        return Ok(EXIT_FAILED);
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
        return Ok(EXIT_FAILED);
    }
    let Ok(_control) = control_lock_for(&TEAMS, &paths.ae_home, CONTROL_WAIT) else {
        writeln!(err, "ae teams: busy (start/stop in progress) — try again")?;
        return Ok(EXIT_FAILED);
    };
    // Again under the lock: the config may have changed while it waited.
    let Some(settings) = settings_of(paths, err)? else {
        return Ok(EXIT_FAILED);
    };
    let lock = match probe_owner(&state) {
        OwnerLock::Held => return held_start(paths, &state, out, err),
        OwnerLock::Unprobed => {
            writeln!(
                err,
                "ae teams: state unknown (the owner lock could not be probed); nothing was started"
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
            writeln!(err, "ae teams: {why}; nothing was started")?;
            return Ok(EXIT_FAILED);
        }
    }
    if !record_enabled(paths, err)? {
        return Ok(EXIT_FAILED);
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

/// `teams stop` — disable first, then kill the proven daemon only.
fn stop(paths: &Paths, out: &mut impl Write, err: &mut impl Write) -> crate::error::Result<u8> {
    let state = state_dir(paths);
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
    let Ok(_control) = control_lock_for(&TEAMS, &paths.ae_home, CONTROL_WAIT) else {
        writeln!(err, "ae teams: busy (start/stop in progress) — try again")?;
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
            // Only a lock that is free (or gone) proves the daemon ended.
            let started = Instant::now();
            loop {
                match probe_owner(&state) {
                    OwnerLock::Absent | OwnerLock::Free(_) => break,
                    OwnerLock::Unprobed => {
                        writeln!(
                            err,
                            "ae teams: stop sent, but the owner lock could not be probed; pid {} may still run",
                            record.pid
                        )?;
                        return Ok(EXIT_FAILED);
                    }
                    OwnerLock::Held if started.elapsed() >= STOP_WAIT => {
                        writeln!(
                            err,
                            "ae teams: stop sent, but pid {} still holds the owner lock",
                            record.pid
                        )?;
                        return Ok(EXIT_FAILED);
                    }
                    OwnerLock::Held => std::thread::sleep(POLL),
                }
            }
            writeln!(out, "ae teams: stopped")?;
            Ok(0)
        }
    }
}

/// `teams status` — intent, runtime and halts; it writes and creates nothing.
fn status(paths: &Paths, out: &mut impl Write) -> crate::error::Result<u8> {
    let state = state_dir(paths);
    writeln!(out, "ae teams:")?;
    let intent = intent::read(&paths.config);
    match intent {
        Ok(Intent::Section { enabled }) => writeln!(
            out,
            "  intent:  enabled={enabled} (in {})",
            paths.config.display()
        )?,
        Ok(Intent::NoConfig | Intent::NoSection) => writeln!(
            out,
            "  intent:  not configured (no [teams] section in {})",
            paths.config.display()
        )?,
        Err(why) => writeln!(
            out,
            "  intent:  unreadable ({why:?} in {})",
            paths.config.display()
        )?,
    }
    // The daemon's own loader: a status that says OK is a start that will not
    // refuse on settings.
    if matches!(intent, Ok(Intent::Section { .. })) {
        match load_settings(&paths.config, &paths.home) {
            Ok(Some(_)) => writeln!(out, "  config:  OK")?,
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
    write_halts(&state, out)?;
    writeln!(out, "  alerts:  {}", state.join("alerts").display())?;
    Ok(0)
}

#[cfg(test)]
mod tests;
