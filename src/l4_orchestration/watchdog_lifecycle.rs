//! `watchdog start|stop|status` — the per-session daemon's LIFECYCLE.
//!
//! The daemon's body is [`crate::watchdog_daemon`] (`_watchdog-run`); this
//! module resolves a session and owns the pane, the pidfile, the start lock and
//! the meta flag around it.

use std::io::Write;
use std::ops::ControlFlow;
use std::path::Path;
use std::time::Duration;

use crate::inventory::ServerId;
use crate::session_tmux::{Op, Split, argv, interpret_pane_id};
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::{lifecycle, meta, session_launch, tmux, transport, watchdog_daemon, watchdog_glue};

/// The usage, both lines, plus the knob passthrough.
pub const USAGE: &str = "Usage: ae watchdog <start|stop|status> [session-name] [--pane <id>] [-- <knob flags>]\n  (If run inside an ae session, session-name is optional.)";

/// The hidden daemon's test-only flags that the forwarded knob tail refuses.
const STEP_CHANNEL_FLAG: &str = "--step-channel";
const EFFORT_LEG_FLAG: &str = "--effort-leg-secs";

/// The `@ae_agent` stamp the watchdog's pane carries.
const AGENT_STAMP: &str = "_watchdog";

/// The generated helper the pane runs, and its internal subcommand.
const HELPER: &str = "watchdog";

/// The pane title, so the monitor window's border names it.
const PANE_TITLE: &str = "ae watchdog";

/// The start lock's name under the session's meta dir.
const START_LOCK: &str = ".watchdog.start.lock";

/// The event actions a start/stop records, whatever its outcome.
const START_ACTION: &str = "watchdog-start";
const STOP_ACTION: &str = "watchdog-stop";

/// ae-driven restart actors: no caller stamp leaks into other ledgers.
pub(crate) const UPGRADE_ACTOR: &str = "ae:upgrade";
pub(crate) const RENAME_ACTOR: &str = "ae:rename";

/// How long a starter blocks on the start lock before DEFERRING.
pub(crate) const START_LOCK_WAIT: Duration = Duration::from_secs(15);

/// How long a rename or an upgrade blocks on it before it leaves the session
/// alone: longer than a start takes, and far shorter than a refresh.
pub(crate) const BRIEF_LOCK_WAIT: Duration = Duration::from_secs(2);

/// The held start lock of one session: nobody else adds or replaces its
/// watchdog. It stays held when the session's directory moves.
#[derive(Debug)]
pub(crate) struct Starts {
    lock: std::fs::File,
}

impl Starts {
    /// Whether the session directory `dir` is the one whose starts are held,
    /// wherever it moved: one that was removed and made again is not.
    pub(crate) fn cover(&self, dir: &Path) -> bool {
        crate::store::names_file(&dir.join(START_LOCK), &self.lock).unwrap_or(false)
    }
}

/// Refuse a stop or start whose held lock is not that of `dir`.
fn other_session(
    held: Option<&Starts>,
    session: &str,
    dir: &Path,
    err: &mut impl Write,
) -> std::io::Result<bool> {
    let other = held.is_some_and(|held| !held.cover(dir));
    if other {
        writeln!(
            err,
            "Error: session '{session}' was replaced by another of its name meanwhile; its watchdog was not touched."
        )?;
    }
    Ok(other)
}

/// How many polls the registration wait takes, and the pause between them.
const REGISTER_TRIES: u32 = 200;
const REGISTER_POLL: Duration = Duration::from_millis(50);

/// What the argv asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Start,
    Stop,
    Status,
}

impl Action {
    /// The action a word names, or `None` when it names none.
    fn parse(word: &str) -> Option<Self> {
        match word {
            "start" => Some(Self::Start),
            "stop" => Some(Self::Stop),
            "status" => Some(Self::Status),
            _ => None,
        }
    }
}

/// Whether a session's watchdog is running — and the third answer, which is the
/// point of the type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// A published pidfile, a live process, and this session's own tagged pane.
    Running(u32),
    /// Verified absent: no pidfile, or one whose daemon is provably gone.
    Stopped,
    /// The server could not be asked.
    Unknown,
}

/// `watchdog <start|stop|status> [session] [--pane <id>]`.
///
/// # Errors
///
/// Only writing to `out`/`err`; every refusal is an exit code, not an `Err`.
pub fn run(
    root: &Path,
    tail: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    run_inner(root, tail, (None, None), out, err)
}

/// [`run`] with an explicit audit actor.
#[cfg(test)]
fn run_with_actor(
    root: &Path,
    tail: &[String],
    actor: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    run_inner(root, tail, (Some(actor), None), out, err)
}

/// The ae-driven entry, with an explicit audit actor, for a caller that holds
/// the session's starts already: what it stops and starts is one step for
/// everybody else.
pub(crate) fn run_held(
    root: &Path,
    tail: &[String],
    (actor, held): (&str, &Starts),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    run_inner(root, tail, (Some(actor), Some(held)), out, err)
}

/// The server of the session at `dir`, `None` after a refusal: its record does
/// not name one, or `held` are the starts of another session.
///
/// FAIL CLOSED on a record that does not name one server: start, stop and
/// status all address the session BY NAME on this server, and the ambient
/// fallback would aim every one of them at whatever else answers to it.
fn addressed(
    held: Option<&Starts>,
    session: &str,
    dir: &Path,
    err: &mut impl Write,
) -> std::io::Result<Option<ServerId>> {
    let Some(server) = session_launch::recorded_server_resolved(dir) else {
        writeln!(
            err,
            "Error: session '{session}' {}. The watchdog was not touched.",
            session_launch::AMBIGUOUS_SERVER
        )?;
        return Ok(None);
    };
    Ok((!other_session(held, session, dir, err)?).then_some(server))
}

fn run_inner(
    root: &Path,
    tail: &[String],
    (actor, held): (Option<&str>, Option<&Starts>),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let mut action = None;
    let mut target = String::new();
    let mut pane = String::new();
    let mut knobs: Vec<String> = Vec::new();
    let mut rest = tail;
    while let [word, after @ ..] = rest {
        rest = after;
        if word == "--" {
            // Everything after `--` is the daemon's, not ours: a knob flag this
            // module does not model and must not validate.
            knobs = rest.to_vec();
            break;
        }
        if word == "--pane" {
            let Some((value, tail)) = rest.split_first() else {
                writeln!(err, "{USAGE}")?;
                return Ok(EXIT_USAGE);
            };
            value.clone_into(&mut pane);
            rest = tail;
            continue;
        }
        if action.is_none() {
            let Some(parsed) = Action::parse(word) else {
                writeln!(err, "{USAGE}")?;
                return Ok(EXIT_USAGE);
            };
            action = Some(parsed);
            continue;
        }
        if target.is_empty() {
            word.clone_into(&mut target);
            continue;
        }
        writeln!(
            err,
            "Error: unexpected extra argument '{word}' — ae watchdog takes one session name."
        )?;
        return Ok(EXIT_USAGE);
    }
    // Both test cadences belong only to the hidden daemon.
    let private = knobs
        .iter()
        .any(|word| matches!(word.as_str(), STEP_CHANNEL_FLAG | EFFORT_LEG_FLAG));
    let Some(action) = action.filter(|_| !private) else {
        writeln!(err, "{USAGE}")?;
        return Ok(EXIT_USAGE);
    };
    let caller_server = crate::doors::caller_server();
    if target.is_empty()
        && let Some(own) = lifecycle::recorded_caller_session(root, caller_server.as_ref(), &pane)
    {
        target = own;
    }
    if target.is_empty() {
        writeln!(
            err,
            "Error: no session name given and not inside an ae tmux session"
        )?;
        return Ok(EXIT_FAILED);
    }
    // The name is about to become a directory under the sessions root, so it is
    // checked against the grammar (or the already-a-directory arm) before
    // it is joined to anything.
    if !lifecycle::name_is_usable(root, &target) {
        writeln!(err, "Error: session '{target}' not found")?;
        return Ok(EXIT_FAILED);
    }
    let meta_dir = lifecycle::sessions_dir(root).join(&target);
    if !lifecycle::dir_exists(&meta_dir) {
        writeln!(err, "Error: session '{target}' not found")?;
        return Ok(EXIT_FAILED);
    }
    let Some(server) = addressed(held, &target, &meta_dir, err)? else {
        return Ok(EXIT_FAILED);
    };
    match action {
        Action::Status => status(&server, &target, &meta_dir, out),
        Action::Start => {
            let caller =
                match Caller::of(actor, START_ACTION, caller_server.as_ref(), &pane, &target) {
                    Ok(caller) => caller,
                    Err(why) => {
                        writeln!(err, "{why}")?;
                        return Ok(EXIT_FAILED);
                    }
                };
            let how = (knobs.as_slice(), held);
            start(&server, &target, &meta_dir, how, &caller, out, err)
        }
        Action::Stop => {
            let caller =
                match Caller::of(actor, STOP_ACTION, caller_server.as_ref(), &pane, &target) {
                    Ok(caller) => caller,
                    Err(why) => {
                        writeln!(err, "{why}")?;
                        return Ok(EXIT_FAILED);
                    }
                };
            let request = (&caller, held.is_some());
            stop(root, &server, &target, &meta_dir, request, out, err)
        }
    }
}

/// Who asked — the facts every audit record carries.
struct Caller<'a> {
    action: &'static str,
    actor: String,
    pane: &'a str,
}

impl<'a> Caller<'a> {
    fn of(
        override_actor: Option<&str>,
        action: &'static str,
        caller_server: Option<&ServerId>,
        pane: &'a str,
        target: &str,
    ) -> Result<Self, &'static str> {
        if let Some(actor) = override_actor {
            return Ok(Self {
                action,
                actor: actor.to_owned(),
                pane: "",
            });
        }
        Ok(Self {
            action,
            actor: actor_of(caller_server, pane, target)?,
            pane,
        })
    }

    /// One audit record for a start/stop that REACHED its decision, through the
    /// one events writer. NO `target` (currency rule: this must not un-quiet
    /// anyone); an append failure warns and never fails the command.
    fn audit(&self, meta_dir: &Path, outcome: &str, err: &mut impl Write) {
        let summary = if self.pane.is_empty() {
            outcome.to_owned()
        } else {
            format!("{outcome} (pane {})", self.pane)
        };
        let now = crate::time::Timestamp::now();
        let (actor, action) = (self.actor.as_str(), self.action);
        let line = crate::tracked::event_line(&crate::tracked::EventFields::new(
            now, actor, action, "", "", "", "", "", "", &summary, "",
        ));
        if let Err(why) = crate::store::open(meta_dir).append_event(&line) {
            let _ = writeln!(err, "ae: watchdog audit failed: {why}");
        }
    }
}

/// The calling pane's ae stamp (bare at home, qualified abroad), or the
/// human spelling every other audit uses when no agent called.
fn actor_of(
    caller_server: Option<&ServerId>,
    pane: &str,
    target: &str,
) -> Result<String, &'static str> {
    // The explicit --pane remains the source of this existing read, even when
    // TMUX_PANE is absent (a tmux binding with an explicit pane argument).
    let Some(owner) =
        crate::CallerRead::observe(caller_server, Some(pane), transport::reask_pane_owner)
            .require()?
    else {
        return Ok("human".to_owned());
    };
    if owner.agent.is_empty() {
        return Ok("human".to_owned());
    }
    Ok(spell_caller(
        &owner.session,
        &owner.agent,
        owner.session == target,
    ))
}

/// Bare at home, routing-qualified abroad: a bare name always means own agent.
fn spell_caller(session: &str, agent: &str, same_session: bool) -> String {
    if same_session {
        agent.to_owned()
    } else {
        format!("{session}:{agent}")
    }
}

/// `watchdog status` — running, stopped, or the honest unknown.
fn status(
    server: &ServerId,
    session: &str,
    meta_dir: &Path,
    out: &mut impl Write,
) -> crate::error::Result<u8> {
    match observe(server, session, meta_dir) {
        Presence::Running(pid) => writeln!(out, "Watchdog is running (pid {pid}).")?,
        Presence::Stopped => writeln!(out, "Watchdog is not running.")?,
        // An unanswerable server is NOT absence: reporting "not running" about
        // a session tmux never spoke for would be a lie.
        Presence::Unknown => writeln!(
            out,
            "Watchdog state unknown — tmux did not answer, so a running watchdog cannot be ruled out."
        )?,
    }
    Ok(0)
}

/// Abort `start` with one `Error` line and one `refused:` audit. Both abort
/// branches share it; only the composed lines differ.
fn abort_start(
    meta_dir: &Path,
    caller: &Caller,
    err: &mut impl Write,
    err_line: &str,
    audit: &str,
) -> crate::error::Result<u8> {
    writeln!(err, "{err_line}")?;
    let reason = audit.strip_prefix("refused: ").unwrap_or(audit);
    caller.audit(meta_dir, &format!("refused: {reason}"), err);
    Ok(EXIT_FAILED)
}

/// Reap a pre-rename watchdog before the check-and-spawn. Breaks with the exit
/// when the reap found one it could not take; continues with whether it could
/// not list the panes, which the start must never spawn past.
fn abort_on_live_legacy(
    server: &ServerId,
    session: &str,
    meta_dir: &Path,
    caller: &Caller,
    err: &mut impl Write,
) -> crate::error::Result<ControlFlow<u8, bool>> {
    let scan = watchdog_glue::reap_legacy(server, session, meta_dir, err)?;
    match legacy_start(session, &scan) {
        LegacyStart::Proceed => Ok(ControlFlow::Continue(false)),
        LegacyStart::Unlisted => Ok(ControlFlow::Continue(true)),
        LegacyStart::Abort(refused) => {
            let (err_line, audit) = legacy_abort_lines(session, &refused);
            abort_start(meta_dir, caller, err, &err_line, &audit).map(ControlFlow::Break)
        }
    }
}

/// What `start` does after the legacy reap.
#[derive(Debug, PartialEq, Eq)]
enum LegacyStart {
    Proceed,
    /// The panes could not be listed: a legacy watchdog is ruled neither in
    /// nor out, so the start goes only as far as its own pidfile decides —
    /// never to a spawn beside one.
    Unlisted,
    /// This FOUND a live watchdog it could not take: starting beside it would
    /// run two side by side. Carries the refusal fragments.
    Abort(Vec<String>),
}

/// The legacy reap's verdict for `start`. Pure: pins without tmux.
fn legacy_start(session: &str, scan: &watchdog_glue::LegacyScan) -> LegacyStart {
    match scan {
        watchdog_glue::LegacyScan::Unlisted => LegacyStart::Unlisted,
        watchdog_glue::LegacyScan::Listed(found) => {
            let refused = legacy_refusals(session, found);
            if refused.is_empty() {
                LegacyStart::Proceed
            } else {
                LegacyStart::Abort(refused)
            }
        }
    }
}

/// The legacy-abort `Error` line plus its audit. Pure: pins without tmux.
fn legacy_abort_lines(session: &str, refused: &[String]) -> (String, String) {
    let joined = refused.join("; ");
    (
        format!(
            "Error: a legacy watchdog of '{session}' may still be running: {joined}. Start aborted; remove it by hand, then retry."
        ),
        format!("refused: {joined}"),
    )
}

/// Abort `start` when the fresh pane published nothing in bounds: tear the
/// pane down (a refused teardown may still run an unregistered watchdog) and
/// refuse.
fn abort_on_missing_registration(
    server: &ServerId,
    session: &str,
    meta_dir: &Path,
    caller: &Caller,
    (pane, hint): (&str, &mut bool),
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let kill = watchdog_glue::kill_created_pane(server, pane, session, AGENT_STAMP, err)?;
    *hint = kill == watchdog_glue::KillOutcome::Killed;
    let (err_line, audit) = registration_abort_lines(session, pane, &kill);
    abort_start(meta_dir, caller, err, &err_line, &audit)
}

/// The missing-registration abort `Error` line plus its audit: a refused
/// teardown names the pane that may still run an unregistered watchdog.
/// Pure: pins without tmux.
fn registration_abort_lines(
    session: &str,
    pane: &str,
    kill: &watchdog_glue::KillOutcome,
) -> (String, String) {
    let base = "watchdog did not publish a pidfile within the start bound";
    match watchdog_glue::refusal_short(kill, session, Some(AGENT_STAMP)) {
        Some(short) => (
            format!(
                "Error: {base}; its pane {pane} could not be removed ({short}) and may still run an unregistered watchdog. Start aborted."
            ),
            format!("refused: {base}; its pane {pane} could not be removed ({short})"),
        ),
        None => (
            format!("Error: {base}; start aborted."),
            format!("refused: {base}"),
        ),
    }
}

pub(crate) fn unstamped(panes: &[tmux::ObservedAgent]) -> bool {
    !panes.is_empty()
        && panes.iter().all(|p| {
            tmux::pane_id_is_valid(&p.pane)
                && p.agent != AGENT_STAMP
                && !watchdog_glue::legacy_stamp(&p.agent)
        })
}

fn recorded_on(dir: &Path, server: &ServerId) -> bool {
    let read = meta::read_bytes(dir);
    let Ok(bytes) = read else { return false };
    let key = meta::first_value(&bytes, "watchdog").map_or("loop", |_| "watchdog");
    meta::sole_value(&bytes, key).is_some_and(|value| value.eq_ignore_ascii_case(b"true"))
        && matches!(lifecycle::server_of(&bytes), meta::ServerSelector::Positive(id)
            if matches!(server, ServerId::Selected(current) if current == &id))
}

fn missing_pane(server: &ServerId, session: &str) -> bool {
    let short = transport::observe_agents(server, session);
    let rich = transport::observe_watch_panes(server, session);
    let census = short.zip(rich);
    let Some((a, b)) = census else { return false };
    // Only the independent seven-field reading proves a genuine empty stamp.
    unstamped(&a)
        && a.len() == b.len()
        && a.iter().zip(b).all(|(seat, row)| {
            seat.pane == row.pane_id
                && seat.agent == row.agent.unwrap_or_default()
                && row.pane_pid.is_some_and(|pid| pid > 0)
                && row.window.is_some()
                && !row.current_command.is_empty()
        })
}

fn notice(session: &str) -> String {
    format!("ae: '{session}' has no watchdog; run ae watchdog start {session}.")
}

// Stops can overlap one another, even while one is stuck at kill-pane.
fn stop_share(dir: &Path) -> std::io::Result<Starts> {
    let lock = crate::store::lock_file(&dir.join(START_LOCK))?;
    lock.try_lock_shared()?;
    let share = Starts { lock };
    let busy = std::io::ErrorKind::WouldBlock;
    share.cover(dir).then_some(share).ok_or_else(|| busy.into())
}

pub(crate) fn missing_notice(server: &ServerId, session: &str, dir: &Path) -> Option<String> {
    if !lifecycle::name_is_valid(session)
        || !recorded_on(dir, server)
        || !missing_pane(server, session)
    {
        return None;
    }
    let idle = match crate::store::open_regular(&dir.join(START_LOCK)) {
        Ok(lock) => lock.try_lock().is_ok() && (Starts { lock }).cover(dir),
        Err(why) => why.kind() == std::io::ErrorKind::NotFound,
    };
    (idle && recorded_on(dir, server)).then(|| notice(session))
}

/// Reattach already holds the lifecycle lock. Never wait for maintenance
/// or reap anything here. Prove the gap again after excluding every starter.
pub(crate) fn repair(server: &ServerId, session: &str, dir: &Path, err: &mut impl Write) {
    if !lifecycle::name_is_valid(session) || !recorded_on(dir, server) {
        return;
    }
    let lock = hold_starts(dir, Duration::ZERO);
    let Ok(held) = lock else { return };
    if !held.cover(dir) || !missing_pane(server, session) || !recorded_on(dir, server) {
        return;
    }
    // A recycled pid must not count as registration of the new pane.
    if let Some(pid) = watchdog_glue::read_pid(dir) {
        let _ = watchdog_glue::clear_pid(dir, pid);
    }
    let caller = Caller::of(Some("ae:reattach"), START_ACTION, None, "", session);
    let Ok(caller) = caller else { return };
    let mut hint = true;
    let how = (None, Some(&held), &mut hint);
    let mut out = std::io::sink();
    let result = spawn(server, session, dir, how, &caller, &mut out, err);
    if hint && !matches!(result, Ok(0)) && recorded_on(dir, server) {
        let _ = writeln!(err, "{}", notice(session));
    }
}

/// `watchdog start` — reap, serialize, spawn the pane, wait for registration.
fn start(
    server: &ServerId,
    session: &str,
    meta_dir: &Path,
    (knobs, held): (&[String], Option<&Starts>),
    caller: &Caller,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    // A pre-rename watchdog can outlive a `doctor --refresh` (helpers are
    // rewritten, a running daemon is not restarted), so it is reaped before the
    // check-and-spawn — never two watchdogs side by side.
    let unlisted = match abort_on_live_legacy(server, session, meta_dir, caller, err)? {
        ControlFlow::Break(exit) => return Ok(exit),
        ControlFlow::Continue(unlisted) => unlisted,
    };
    // SINGLE-STARTER MUTUAL EXCLUSION, taken here unless the caller holds it.
    let own = held.map_or_else(
        || hold_starts(meta_dir, START_LOCK_WAIT).map(Some),
        |_| Ok(None),
    );
    let Ok(own) = own else {
        writeln!(err, "Watchdog start deferred. Retry when the lock is free.")?;
        caller.audit(meta_dir, "refused: start lock unavailable", err);
        return Ok(0);
    };
    let held = held.or(own.as_ref());
    match presence(server, session, meta_dir) {
        seen @ Presence::Running(pid) => {
            let pane = stamped_pane(server, session, AGENT_STAMP);
            if !matches!(&pane, PaneLook::Present(id) if same_process(server, session, id, seen)) {
                let why = retry_pane(&pane, session, "start");
                return abort_start(meta_dir, caller, err, &why, &why);
            }
            // Idempotent: confirm the meta flag and leave the live daemon's
            // status-right indicator alone.
            writeln!(out, "Watchdog is already running (pid {pid}).")?;
            let outcome = format!("already running (pid {pid})");
            caller.audit(meta_dir, &outcome, err);
            let _ = meta::rewrite(meta_dir, "watchdog", Some("true"));
            return Ok(0);
        }
        Presence::Unknown => {
            writeln!(
                err,
                "Watchdog start skipped — tmux did not answer, so a running watchdog cannot be ruled out."
            )?;
            let outcome = "refused: tmux did not answer";
            caller.audit(meta_dir, outcome, err);
            return Ok(0);
        }
        // No CURRENT daemon is proven here, and a failed listing cannot rule
        // out a LEGACY one a spawn could land beside: refuse, naming the gap.
        Presence::Stopped if unlisted => {
            let gap = watchdog_glue::LEGACY_UNLISTED;
            let err_line = format!("Error: {gap}; start aborted.");
            return abort_start(meta_dir, caller, err, &err_line, &format!("refused: {gap}"));
        }
        Presence::Stopped => {}
    }
    // Launch releases Starts before registration. A stamp reserves the slot.
    if !missing_pane(server, session) {
        let pane = stamped_pane(server, session, AGENT_STAMP);
        let why = retry_pane(&pane, session, "start");
        return abort_start(meta_dir, caller, err, &why, &why);
    }
    let mut hint = false;
    let how = (Some(knobs), held, &mut hint);
    spawn(server, session, meta_dir, how, caller, out, err)
}

fn spawn(
    server: &ServerId,
    session: &str,
    meta_dir: &Path,
    (explicit, held, hint): (Option<&[String]>, Option<&Starts>, &mut bool),
    caller: &Caller,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    if other_session(held, session, meta_dir, err)? {
        return Ok(EXIT_FAILED);
    }
    // The ae-monitor window with the `_events` pane must exist first: the
    // watchdog pane is split ABOVE it, so the visual order stays
    // watchdog-on-top / events-below.
    let Some(anchor) = session_launch::ensure_events_pane(server, session, meta_dir) else {
        writeln!(err, "Error: could not create watchdog pane")?;
        let outcome = "refused: could not create watchdog pane";
        caller.audit(meta_dir, outcome, err);
        return Ok(EXIT_FAILED);
    };
    let Some(command) = daemon_command(meta_dir, explicit.unwrap_or_default()) else {
        writeln!(
            err,
            "Error: no watchdog helper in the session and this process cannot name itself; nothing to run."
        )?;
        let outcome = "refused: no watchdog helper and the core cannot name itself";
        caller.audit(meta_dir, outcome, err);
        return Ok(EXIT_FAILED);
    };
    if other_session(held, session, meta_dir, err)? {
        return Ok(EXIT_FAILED);
    }
    let (succeeded, stdout) = transport::run_tmux_op(&argv(
        server,
        &Op::SplitWindow {
            target: &anchor,
            work_dir: "",
            split: Split::VerticalBefore,
            command: &command,
        },
    ));
    let Some(pane) = interpret_pane_id(succeeded, &stdout) else {
        writeln!(err, "Error: could not create watchdog pane")?;
        let outcome = "refused: could not create watchdog pane";
        caller.audit(meta_dir, outcome, err);
        return Ok(EXIT_FAILED);
    };
    *hint = false; // A failed teardown needs the pane id, not a second start.
    // The stamp goes on BEFORE the daemon publishes its pidfile, so whenever a
    // pidfile exists its pane is already findable — which is what makes
    // [`Presence`]'s pane requirement safe against a starting watchdog.
    for (option, value) in [
        ("@ae_agent", AGENT_STAMP.to_owned()),
        (
            crate::theme::AGENT_LABEL_OPTION,
            crate::theme::agent_label(AGENT_STAMP),
        ),
    ] {
        let _ = transport::publish_option(server, tmux::OptionScope::Pane, &pane, option, &value);
    }
    let _ = transport::set_pane_title(server, &pane, PANE_TITLE);
    let _ = transport::run_tmux_op(&argv(server, &Op::DisablePane { pane: &pane }));
    // REGISTRATION, by the same criteria the NEXT starter will apply.
    let Some(pid) = await_running(server, session, meta_dir)
        .filter(|&pid| same_process(server, session, &pane, Presence::Running(pid)))
    else {
        // Nothing live-but-unregistered may be left for the next starter to
        // duplicate, and the lock is still held while we tear our own pane down.
        let own = (pane.as_str(), hint);
        return abort_on_missing_registration(server, session, meta_dir, caller, own, err);
    };
    if explicit.is_some() {
        let _ = meta::rewrite(meta_dir, "watchdog", Some("true"));
    } else if !meta::lock(meta_dir).is_ok_and(|_lock| recorded_on(meta_dir, server)) {
        let why = format!("refused: repair intent unconfirmed. Attempting to remove pane {pane}.");
        let _ = writeln!(err, "ae: {why}");
        caller.audit(meta_dir, &why, err);
        let killed = watchdog_glue::kill_created_pane(server, &pane, session, AGENT_STAMP, err)?;
        let listed = transport::observe_watch_panes(server, session);
        let other = |r: &tmux::WatchPane| r.pane_id != pane && tmux::pane_id_is_valid(&r.pane_id);
        let gone = listed.is_some_and(|rows| !rows.is_empty() && rows.iter().all(other));
        if killed != watchdog_glue::KillOutcome::Killed && !gone {
            writeln!(err, "ae: check repair pane {pane}; removal unconfirmed.")?;
            return Ok(EXIT_FAILED);
        }
        let _ = watchdog_glue::clear_pid(meta_dir, pid);
        let _ = watchdog_daemon::clear_published(server, session);
        if let Some(root) = meta_dir.parent().and_then(Path::parent) {
            let _ = watchdog_daemon::seed_unwatched(server, session, root);
        }
        return Ok(EXIT_FAILED);
    }
    writeln!(
        out,
        "Watchdog started in hidden ae-monitor window. Use 'peek _watchdog' or 'peek _events' to inspect."
    )?;
    caller.audit(meta_dir, "started", err);
    Ok(0)
}

/// Wait for the watchdog pane to publish a pidfile that names its live
/// process. Rename uses the same registration proof as a normal start.
pub(crate) fn await_running(server: &ServerId, session: &str, meta_dir: &Path) -> Option<u32> {
    for _ in 0..REGISTER_TRIES {
        if let Presence::Running(pid) = observe(server, session, meta_dir) {
            return Some(pid);
        }
        std::thread::sleep(REGISTER_POLL);
    }
    None
}

/// What `stop` does with its readings. Pure: every arm pins without tmux.
///
/// `Presence::Unknown` never reaches the fold: `stop` keeps its existing early
/// return. `second`/`main` are `None` when stopped; under a running daemon the
/// caller always looks up and, on `Present`, always attempts the kill — the
/// `None`s there are unreachable and fail closed.
#[derive(Debug, PartialEq, Eq)]
struct StopDecision {
    /// The main daemon is proven gone: clear its pidfile and retract its bars.
    main_gone: bool,
    /// Zero refusals anywhere: seed unwatched, write meta false, report stopped.
    settle: bool,
    /// Exit code.
    exit: u8,
    /// The stdout line, if any.
    out: Option<String>,
    /// The stderr lines, in order.
    err: Vec<String>,
    /// The audit outcome.
    audit: String,
}

/// Every refused legacy pane as `pane %N could not be killed (…)` fragments,
/// in reap order. Start and the stop fold share it.
fn legacy_refusals(session: &str, legacy: &[watchdog_glue::LegacyReap]) -> Vec<String> {
    legacy
        .iter()
        .filter_map(|reap| {
            let stamp = format!("_{}", reap.name);
            watchdog_glue::refusal_short(&reap.outcome, session, Some(&stamp))
                .map(|short| format!("pane {} could not be killed ({short})", reap.pane))
        })
        .collect()
}

/// One refused stop: the `Error` line plus its audit, naming every refused
/// pane. `pid_kept` says whether the main pidfile survived (it did exactly
/// when the main kill was refused or never answered).
fn refused_decision(
    session: &str,
    err_frags: &[String],
    audit_frags: &[String],
    pid_kept: bool,
    main_gone: bool,
) -> StopDecision {
    let mut line = format!(
        "Error: the watchdog of '{session}' may still be running: {}",
        err_frags.join("; ")
    );
    if pid_kept {
        line.push_str(". The pidfile was kept");
    }
    line.push_str("; retry 'ae watchdog stop ");
    line.push_str(session);
    line.push_str("'.");
    StopDecision {
        main_gone,
        settle: false,
        exit: EXIT_FAILED,
        out: None,
        err: vec![line],
        audit: format!("refused: {}", audit_frags.join("; ")),
    }
}

/// The main daemon is gone (killed, or its pane already was): its own
/// registration follows its own verdict, while the session facts wait for
/// zero refusals anywhere.
fn main_gone_decision(session: &str, err_frags: &[String], audit_frags: &[String]) -> StopDecision {
    if err_frags.is_empty() {
        StopDecision {
            main_gone: true,
            settle: true,
            exit: 0,
            out: Some("Watchdog stopped.".to_owned()),
            err: vec![],
            audit: "stopped".to_owned(),
        }
    } else {
        refused_decision(session, err_frags, audit_frags, false, true)
    }
}

/// Fold `stop`'s readings into one decision: the legacy verdicts, whether the
/// main daemon runs, the second lookup and the main kill's outcome.
fn stop_decision(
    session: &str,
    scan: &watchdog_glue::LegacyScan,
    main_running: bool,
    second: Option<&PaneLook>,
    main: Option<&watchdog_glue::KillOutcome>,
) -> StopDecision {
    let legacy = match scan {
        watchdog_glue::LegacyScan::Listed(found) => found.as_slice(),
        watchdog_glue::LegacyScan::Unlisted => &[],
    };
    // Every refused pane, legacy first in reap order. The pane fragments read
    // the same on err and in the audit; the server-silence fragment does not.
    let mut pane_frags = legacy_refusals(session, legacy);
    if *scan == watchdog_glue::LegacyScan::Unlisted {
        pane_frags.push(watchdog_glue::LEGACY_UNLISTED.to_owned());
    }
    let mut err_frags = pane_frags.clone();
    let mut audit_frags = pane_frags;
    if !main_running {
        return if err_frags.is_empty() {
            let stopped = !legacy.is_empty();
            StopDecision {
                main_gone: false,
                settle: true,
                exit: 0,
                out: Some(
                    if stopped {
                        "Watchdog stopped."
                    } else {
                        "Watchdog is not running."
                    }
                    .to_owned(),
                ),
                err: vec![],
                audit: (if stopped { "stopped" } else { "not running" }).to_owned(),
            }
        } else {
            refused_decision(session, &err_frags, &audit_frags, false, false)
        };
    }
    match second {
        Some(PaneLook::Present(pane)) => {
            let short = main.and_then(|outcome| {
                watchdog_glue::refusal_short(outcome, session, Some(AGENT_STAMP))
            });
            match (main, short) {
                (Some(_), Some(short)) => {
                    let frag = format!("pane {pane} could not be killed ({short})");
                    err_frags.push(frag.clone());
                    audit_frags.push(frag);
                    refused_decision(session, &err_frags, &audit_frags, true, false)
                }
                (Some(_), None) => main_gone_decision(session, &err_frags, &audit_frags),
                // Unreachable: the caller always attempts the kill on
                // Present. Fail closed.
                (None, _) => {
                    let frag = format!("pane {pane} could not be confirmed killed");
                    err_frags.push(frag.clone());
                    audit_frags.push(frag);
                    refused_decision(session, &err_frags, &audit_frags, true, false)
                }
            }
        }
        Some(PaneLook::Absent) => {
            let mut decision = main_gone_decision(session, &err_frags, &audit_frags);
            decision.err.insert(
                0,
                format!(
                    "ae: the watchdog pane of '{session}' was already gone; stopping what remains."
                ),
            );
            decision
        }
        // A lookup that never answered, or (unreachable) never ran: one
        // arm, fail closed.
        Some(PaneLook::Unanswered) | None => {
            err_frags
                .push("its server stopped answering before the pane could be killed".to_owned());
            audit_frags.push("server stopped answering before the pane could be killed".to_owned());
            refused_decision(session, &err_frags, &audit_frags, true, false)
        }
    }
}

/// A rename moves the session directory along with the closed admission lock.
/// The old daemon must refuse sends from the vanished path too, even to a
/// different session. Other lock faults leave the delivery unprotected.
pub(crate) fn hold_delivery(
    dir: &Path,
    session: &str,
    agent: &str,
) -> Result<Option<std::fs::File>, ()> {
    use std::io::ErrorKind::{NotFound, WouldBlock};

    let target = format!("{session}:{agent}");
    let admission = crate::store::watchdog_delivery(dir, &target);
    if crate::store::binding::watching()
        && let Err(why) = crate::store::binding::check()
    {
        let _ = writeln!(
            std::io::stderr(),
            "ae: watchdog: delivery to {target} refused before input because {why}, so the watchdog typed nothing"
        );
        return Err(());
    }
    match admission {
        Ok(held) => Ok(Some(held)),
        Err(why) if matches!(why.kind(), WouldBlock | NotFound) => Err(()),
        Err(why) => {
            let _ = writeln!(
                std::io::stderr(),
                "ae: watchdog: delivery to {target} is unprotected ({why})"
            );
            Ok(None)
        }
    }
}

/// Hold admission through the pane kill or respawn. Older daemons never take
/// the delivery lock, so their first upgrade proceeds without a drain.
pub(crate) fn drain_delivery(
    dir: &Path,
    session: &str,
) -> std::io::Result<(std::fs::File, Option<String>)> {
    let (closed, pending) = crate::store::drain_watchdog(dir, crate::deliver::WATCHDOG_GRACE)?;
    let warning = pending.map(|target| {
        format!(
            "WARNING: watchdog of {session}: delivery to {target} may have been cut. Inspect the composer before sending again."
        )
    });
    Ok((closed, warning))
}

fn retry_pane(pane: &PaneLook, session: &str, verb: &str) -> String {
    match pane {
        PaneLook::Present(id) => format!(
            "Registration unresolved. Retry after startup. Run ae @{session} peek _watchdog to inspect pane {id}. If stale, close it and run ae watchdog {verb} {session}."
        ),
        _ => "Could not verify watchdog panes. Check tmux and retry.".to_owned(),
    }
}

fn unregistered(
    server: &ServerId,
    session: &str,
    seen: Presence,
    guarded: bool,
    busy: bool,
) -> Result<Option<String>, String> {
    if seen == Presence::Unknown {
        return Err("refused: tmux did not answer. Check the watchdog and retry.".into());
    }
    if seen == Presence::Stopped {
        let pane = stamped_pane(server, session, AGENT_STAMP);
        if let PaneLook::Present(ref id) = pane {
            if guarded && transport::observe_pane_dead(server, id) == Some(true) {
                return Ok(Some(id.clone()));
            }
            return Err(retry_pane(&pane, session, "stop"));
        }
        if busy {
            return Err("Watchdog busy. Retry ae watchdog stop when free.".into());
        }
    }
    Ok(None)
}

fn same_process(server: &ServerId, session: &str, pane: &str, seen: Presence) -> bool {
    let read = transport::observe_watch_panes(server, session);
    let Some(rows) = read else { return false };
    let Presence::Running(pid) = seen else {
        return false;
    };
    let tagged = |r: &tmux::WatchPane| r.pane_id == pane && r.agent.as_deref() == Some(AGENT_STAMP);
    let root = rows.iter().find(|r| tagged(r)).and_then(|r| r.pane_pid);
    let Some(root) = root else { return false };
    if root == pid {
        return true;
    }
    let tty = |id| transport::run_ps(&crate::procs::PsArgv::tty_of(id));
    let (ok, terminal) = tty(root);
    let (live, child) = tty(pid);
    ok && live
        && !matches!(terminal.trim(), "" | "?" | "??" | "-")
        && terminal.split_whitespace().count() == 1
        && terminal.trim() == child.trim()
        && crate::procs::starts().is_some_and(|table| {
            use crate::procs::Place::Inside;
            matches!(table.of(Some(root), root), Inside(_))
                && matches!(table.of(Some(root), pid), Inside(_))
        })
        && transport::observe_pane_probe(server, pane).and_then(|p| p.pid) == Some(root)
}

// A contended stop can leave its registration and verdicts behind. An idle
// session without that witness may already have an adopted fleet strip.
fn retire_stale(
    server: &ServerId,
    session: &str,
    root: &Path,
    dir: &Path,
    original: impl Fn() -> bool,
) -> bool {
    let watchdog_glue::Registered::Pid(pid) = watchdog_glue::registered(dir) else {
        return false;
    };
    let owned = transport::observe_session_ownership(server, session)
        .is_some_and(|owner| !owner.marker.is_empty() && Path::new(&owner.home) == root);
    owned && original() && watchdog_glue::clear_pid(dir, pid)
}

// Starts excludes publishers. After an unguarded kill even a new share
// needs the pinned generation check before either publication.
fn settle_stop(dir: &Path, safe: impl Fn() -> bool) -> Option<()> {
    let _lock = meta::lock(dir).ok()?;
    let text = String::from_utf8(meta::read_bytes(dir).ok()?).ok()?;
    if !safe() {
        return None;
    }
    let text = meta::rewritten(&text, "watchdog", Some("false"));
    let saved = meta::publish_locked(dir, &text);
    (!matches!(saved, Err(meta::RewriteError::NotWritten(_)))).then_some(())
}

/// `watchdog stop` — reap, kill the pane, retract the registration and the bar.
fn stop(
    root: &Path,
    server: &ServerId,
    session: &str,
    meta_dir: &Path,
    (caller, held): (&Caller, bool),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let acquire = || stop_share(meta_dir).or_else(|_| hold_starts(meta_dir, BRIEF_LOCK_WAIT));
    let guard = (!held).then(acquire).transpose();
    let legacy = watchdog_glue::reap_legacy(server, session, meta_dir, err)?
        .unless_unregistered(watchdog_glue::legacy_registered(meta_dir));
    let guarded = guard.is_ok();
    let contended = |e: &std::io::Error| e.kind() == std::io::ErrorKind::WouldBlock;
    // Pin the inode, including across unlink and numeric PID reuse.
    let path = watchdog_glue::pidfile(meta_dir);
    let old = crate::store::open_regular(&path).ok();
    let holds = |f| crate::store::names_file(&path, f).unwrap_or(false);
    let original = || old.as_ref().is_some_and(holds);
    let seen = observe(server, session, meta_dir);
    let busy = guard.as_ref().is_err_and(contended);
    let owner = unregistered(server, session, seen, guarded, busy);
    let dead = match owner {
        Ok(id) => id,
        Err(why) => return abort_start(meta_dir, caller, err, &why, &why),
    };
    let running = dead.is_some() || matches!(seen, Presence::Running(_));
    // The main stop is always attempted: each registration follows its own
    // verdict, and the fold assembles the session facts only when no refusal
    // stands anywhere. The daemon is the pane's process: killing the pane
    // kills it.
    let mut warning = None;
    let (second, main) = if running {
        let second = stamped_pane(server, session, AGENT_STAMP);
        let main = match &second {
            PaneLook::Present(pane) => {
                let _closed = match drain_delivery(meta_dir, session) {
                    Ok((closed, note)) => {
                        warning = note;
                        Some(closed)
                    }
                    Err(why) => {
                        warning = Some(format!(
                            "WARNING: could not drain the watchdog of {session} ({why}). A delivery may have been cut."
                        ));
                        None
                    }
                };
                let still_dead = dead.as_ref() == Some(pane)
                    && transport::observe_pane_dead(server, pane) == Some(true);
                if !(guarded || original())
                    || !(still_dead || same_process(server, session, pane, seen))
                {
                    let why = retry_pane(&second, session, "stop");
                    return abort_start(meta_dir, caller, err, &why, &why);
                }
                Some(watchdog_glue::kill_owned_pane(
                    server,
                    pane,
                    session,
                    Some(AGENT_STAMP),
                    err,
                )?)
            }
            PaneLook::Absent | PaneLook::Unanswered => None,
        };
        (Some(second), main)
    } else {
        (None, None)
    };
    let mut decision = stop_decision(session, &legacy, running, second.as_ref(), main.as_ref());
    if let Some(line) = warning {
        decision.audit.push_str("; ");
        decision.audit.push_str(&line);
        decision.err.push(line);
    }
    for line in &decision.err {
        writeln!(err, "{line}")?;
    }
    if decision.main_gone
        && guarded
        && let Presence::Running(pid) = seen
    {
        let _ = watchdog_glue::clear_pid(meta_dir, pid);
    }
    let late = (!guarded).then(|| stop_share(meta_dir)).transpose();
    if late.as_ref().is_err_and(contended) {
        let why = if decision.main_gone {
            "Main pane gone. Flag and bar pending. Retry ae watchdog stop when the operation ends."
        } else {
            "Watchdog state unresolved. Retry ae watchdog stop when the operation finishes."
        };
        return abort_start(meta_dir, caller, err, why, why);
    }
    let nobody = || watchdog_glue::registered(meta_dir) == watchdog_glue::Registered::Nobody;
    let safe = || guarded || original() || nobody();
    let saved = !decision.settle || settle_stop(meta_dir, safe).is_some();
    let retry = || late.is_ok() && retire_stale(server, session, root, meta_dir, original);
    if (decision.main_gone || (decision.settle && retry())) && safe() {
        let _ = watchdog_daemon::clear_published(server, session);
    }
    if decision.settle && safe() {
        let _ = watchdog_daemon::seed_unwatched(server, session, root);
    }
    if !saved {
        let why = "Watchdog suppression unconfirmed. Check registration and meta. Retry ae watchdog stop.";
        return abort_start(meta_dir, caller, err, why, why);
    }
    if let Some(line) = &decision.out {
        writeln!(out, "{line}")?;
    }
    caller.audit(meta_dir, &decision.audit, err);
    Ok(decision.exit)
}

/// The argv the watchdog pane runs.
fn daemon_command(meta_dir: &Path, knobs: &[String]) -> Option<Vec<String>> {
    let helper = meta_dir.join(HELPER);
    if lifecycle::path_exists(&helper) {
        // The core-written shim is `exec <core> _watchdog-run <meta> "$@"`: the
        // entry and the meta dir are already inside it, so ONLY the knobs
        // follow — an extra word arrives as an unknown argument and the daemon
        // dies before it publishes a pidfile (measured, glue cut 3).
        let mut command = vec![helper.display().to_string()];
        command.extend(knobs.iter().cloned());
        return Some(command);
    }
    // RESOLVED, never raw: this is the daemon's own command word, and an
    // unresolved macOS answer would name whichever link started it.
    let core = crate::shape::resolved_exe()?;
    let mut command = vec![
        core.display().to_string(),
        crate::cli::WATCHDOG_RUN.to_owned(),
        meta_dir.display().to_string(),
    ];
    command.extend(knobs.iter().cloned());
    Some(command)
}

/// [`observe`], plus the stale-pidfile cleanup.
#[must_use]
pub fn presence(server: &ServerId, session: &str, meta_dir: &Path) -> Presence {
    let prior = watchdog_glue::read_pid(meta_dir);
    let seen = observe(server, session, meta_dir);
    if seen == Presence::Stopped
        && let Some(pid) = prior
    {
        let _ = watchdog_glue::clear_pid(meta_dir, pid);
    }
    seen
}

/// Read the three facts a registration rests on, and change NOTHING.
#[must_use]
pub fn observe(server: &ServerId, session: &str, meta_dir: &Path) -> Presence {
    let Some(pid) = watchdog_glue::read_pid(meta_dir) else {
        return Presence::Stopped;
    };
    // A stale pidfile can name a RECYCLED, unrelated process, so the pid alone
    // is never the answer: this session's own tagged pane must be live too.
    match stamped_pane(server, session, AGENT_STAMP) {
        PaneLook::Present(_) => {}
        PaneLook::Absent => return Presence::Stopped,
        PaneLook::Unanswered => return Presence::Unknown,
    }
    // A pid `ps` did not list is gone.
    if pid_alive(pid) == Some(false) {
        Presence::Stopped
    } else {
        Presence::Running(pid)
    }
}

/// Hold the watchdog starts of the session at `meta_dir`, waiting for them at
/// most `wait`. An `ae watchdog start`, a launch, a rename and an upgrade take
/// this lock before they add or replace a watchdog.
pub(crate) fn hold_starts(meta_dir: &Path, wait: Duration) -> std::io::Result<Starts> {
    crate::store::lock(&meta_dir.join(START_LOCK), wait).map(|lock| Starts { lock })
}

/// Whether no watchdog runs for the session at `meta_dir`, or the one that runs
/// takes a seat's turn lock before it hands the seat an instructions update. It
/// speaks of now, so a caller that relies on it holds [`hold_starts`].
///
/// A launch or a rename of an ae from before they took that lock can still be
/// about to open the watchdog's pane. It opens it by the session's own helper,
/// which it wrote before its lifecycle lock was free, so the helper has to be
/// this core or absent. The answer is that helper's node, `None` without one: a
/// caller that asks twice sees by it whether an older ae, which takes no lock,
/// wrote the helper in between.
///
/// # Errors
///
/// Why an update could still reach a seat whose turn lock is held.
pub(crate) fn knows_turn_lock(
    server: &ServerId,
    session: &str,
    meta_dir: &Path,
) -> Result<Option<crate::store::NodeId>, String> {
    let panes = transport::observe_agents(server, session);
    let watchers = panes.as_deref().map(|panes| Watchers {
        current: panes
            .iter()
            .filter(|pane| pane.agent == AGENT_STAMP)
            .map(|pane| transport::observe_pane_probe(server, &pane.pane).and_then(|seen| seen.pid))
            .collect(),
        legacy: panes
            .iter()
            .any(|pane| watchdog_glue::legacy_stamp(&pane.agent))
            || watchdog_glue::legacy_registered(meta_dir),
    });
    let registered = watchdog_glue::registered(meta_dir);
    let starts = crate::procs::starts();
    turn_lock_known(watchers, registered, starts.as_ref(), |process| {
        crate::policy::files::takes_turn_locks(meta_dir, process)
    })
    .and_then(|()| {
        crate::shape::resolved_exe()
            .ok_or(TurnLockGap::Helper)
            .and_then(|core| opens_core(meta_dir, &core))
    })
    .map_err(|why| match why {
        TurnLockGap::Older => format!(
            "the watchdog runs an older ae; run ae watchdog stop {session} and ae watchdog start {session}"
        ),
        TurnLockGap::Damaged => format!(
            "the file that names the watchdog's process is damaged; run ae watchdog stop {session} and ae watchdog start {session}"
        ),
        TurnLockGap::NoAnswer => "tmux did not say whether a watchdog runs".to_owned(),
        TurnLockGap::NoPid => format!(
            "The watchdog pane process is not the registered one, or ae cannot verify its identity. {}",
            retry_pane(&stamped_pane(server, session, AGENT_STAMP), session, "start")
        ),
        TurnLockGap::Several => format!(
            "the session has more than one watchdog pane; run ae watchdog stop {session} until none is left, then ae watchdog start {session}"
        ),
        TurnLockGap::Helper => {
            "the session's helpers are not those of this ae, so a watchdog that starts late may be an older one; run ae upgrade".to_owned()
        }
        TurnLockGap::NoTable => "ae cannot read whether the watchdog runs".to_owned(),
    })
}

/// Why ae cannot say that the watchdog keeps away from a held turn lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnLockGap {
    NoAnswer,
    /// The one pane's own process is not proved to be the registered one.
    NoPid,
    Several,
    Damaged,
    NoTable,
    /// The session's helper would start another core than this one.
    Helper,
    /// It runs, and it did not stamp that it takes the lock.
    Older,
}

/// The watchdogs that a session's panes and files speak of.
#[derive(Debug, Clone)]
struct Watchers {
    /// Every pane stamped as today's watchdog, by its root process when tmux
    /// named it.
    current: Vec<Option<u32>>,
    /// A pane or a file of a watchdog from before its rename.
    legacy: bool,
}

/// The helper in `meta_dir` when the watchdog it starts is `core`, `None` when
/// there is no helper to start one.
fn opens_core(meta_dir: &Path, core: &Path) -> Result<Option<crate::store::NodeId>, TurnLockGap> {
    let helper = meta_dir.join(HELPER);
    if crate::store::source_presence(&helper) == crate::store::SourcePresence::Absent {
        return Ok(None);
    }
    let node = crate::store::node_id(&helper);
    let same = crate::doors::same_path(&helper, core);
    if node.is_some() && same && crate::store::node_id(&helper) == node {
        Ok(node)
    } else {
        Err(TurnLockGap::Helper)
    }
}

/// PURE: [`knows_turn_lock`] of what was read.
fn turn_lock_known(
    watchers: Option<Watchers>,
    registered: watchdog_glue::Registered,
    starts: Option<&crate::procs::Starts>,
    stamped: impl FnOnce(&str) -> bool,
) -> Result<(), TurnLockGap> {
    use crate::procs::Place;
    use watchdog_glue::Registered;
    let watchers = watchers.ok_or(TurnLockGap::NoAnswer)?;
    if watchers.legacy {
        return Err(TurnLockGap::Older);
    }
    let pane = match watchers.current.as_slice() {
        [] => None,
        [root] => Some(*root),
        _ => return Err(TurnLockGap::Several),
    };
    let pid = match (registered, pane) {
        (Registered::Damaged, _) => return Err(TurnLockGap::Damaged),
        (Registered::Nobody, Some(_)) => return Err(TurnLockGap::NoPid),
        (Registered::Nobody, None) => return Ok(()),
        (Registered::Pid(pid), _) => pid,
    };
    // The registration has to name the process that runs in the pane: a daemon
    // that could not write its file leaves an earlier one's there. A daemon
    // without its pane answers for itself.
    let root = pane.unwrap_or(Some(pid));
    match starts.ok_or(TurnLockGap::NoTable)?.of(root, pid) {
        Place::Inside(identity) if stamped(&format!("{pid}:{identity}")) => Ok(()),
        Place::Inside(_) => Err(TurnLockGap::Older),
        Place::Gone if pane.is_none() => Ok(()),
        Place::Gone | Place::Unknown => Err(TurnLockGap::NoPid),
    }
}

/// Whether `pid` is in the process table — `None` when there is no table.
fn pid_alive(pid: u32) -> Option<bool> {
    let table = crate::procs::snapshot()?;
    Some(table.iter().any(|proc| proc.pid == pid))
}

/// What one look for a stamped pane found.
enum PaneLook {
    /// The pane is there, and this is its id.
    Present(String),
    /// The server answered, and no pane carries the stamp.
    Absent,
    /// The server did not answer at all — not the same thing as `Absent`.
    Unanswered,
}

/// Look for the pane of `session` stamped `agent`.
fn stamped_pane(server: &ServerId, session: &str, agent: &str) -> PaneLook {
    let Some(observed) = transport::observe_agents(server, session) else {
        return PaneLook::Unanswered;
    };
    observed
        .into_iter()
        .find(|pane| pane.agent == agent)
        .map_or(PaneLook::Absent, |pane| PaneLook::Present(pane.pane))
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "tests read back what the door wrote; the boundary is on product code — see clippy.toml"
)]
mod tests {
    use super::{
        Action, Caller, LegacyStart, PaneLook, Presence, START_ACTION, StopDecision, USAGE,
        actor_of, legacy_abort_lines, legacy_start, registration_abort_lines, run_with_actor,
        spell_caller, stop_decision,
    };
    use super::{TurnLockGap, turn_lock_known};

    #[test]
    fn a_refresh_trusts_only_a_watchdog_that_is_gone_or_stamped_the_lock() {
        use super::{Watchers, watchdog_glue::Registered};
        // Pane 10 runs the daemon 11, pane 20 another program.
        let printed = "10 1 Tue Dec 22 10:00:00 2026\n11 10 Tue Dec 22 10:00:01 2026\n\
                       20 1 Tue Dec 22 10:00:02 2026\n";
        let table = crate::procs::Starts::parse(printed).expect("a process table");
        let seen = |current: &[Option<u32>]| Watchers {
            current: current.to_vec(),
            legacy: false,
        };
        let known = |watchers: Watchers, registered, stamped: bool| {
            turn_lock_known(Some(watchers), registered, Some(&table), |process| {
                assert!(process.starts_with("11:"), "{process}");
                stamped
            })
        };

        let (daemon, dead) = (Registered::Pid(11), Registered::Pid(99));
        for (watchers, registered) in [
            (seen(&[]), Registered::Nobody),
            (seen(&[]), dead),
            (seen(&[]), daemon),
            (seen(&[Some(10)]), daemon),
            (seen(&[Some(11)]), daemon),
        ] {
            assert_eq!(known(watchers, registered, true), Ok(()));
        }
        for (watchers, registered, stamped, gap) in [
            (
                seen(&[Some(10)]),
                Registered::Nobody,
                true,
                TurnLockGap::NoPid,
            ),
            // The pane's daemon could not replace an earlier one's file.
            (seen(&[Some(10)]), dead, true, TurnLockGap::NoPid),
            (seen(&[Some(20)]), daemon, true, TurnLockGap::NoPid),
            (seen(&[None]), daemon, true, TurnLockGap::NoPid),
            (
                seen(&[Some(10), Some(20)]),
                daemon,
                true,
                TurnLockGap::Several,
            ),
            (seen(&[]), Registered::Damaged, true, TurnLockGap::Damaged),
            (
                seen(&[Some(10)]),
                Registered::Damaged,
                true,
                TurnLockGap::Damaged,
            ),
            (seen(&[Some(10)]), daemon, false, TurnLockGap::Older),
            // A daemon whose pane lost its stamp, or is gone.
            (seen(&[]), daemon, false, TurnLockGap::Older),
        ] {
            assert_eq!(known(watchers, registered, stamped), Err(gap));
        }
        let legacy = Watchers {
            legacy: true,
            ..seen(&[Some(10)])
        };
        assert_eq!(known(legacy, daemon, true), Err(TurnLockGap::Older));
        let none = turn_lock_known(None, daemon, Some(&table), |_| true);
        assert_eq!(none, Err(TurnLockGap::NoAnswer));
        let blind = turn_lock_known(Some(seen(&[Some(10)])), daemon, None, |_| true);
        assert_eq!(blind, Err(TurnLockGap::NoTable));
    }

    #[test]
    fn what_the_panes_and_the_files_say_of_a_watchdog_reaches_a_refresh() {
        let rig = crate::transport::quietwd_spec::Rig::new("turnlock");
        let dir = rig.path("meta");
        std::fs::create_dir(&dir).expect("a session directory");
        let known = || super::knows_turn_lock(&rig.server, "current", &dir);
        let refused = |why: &str| {
            let said = known().expect_err(why);
            assert!(said.contains(why), "{said}");
        };
        let stamp = |agent: &str| {
            rig.must(&["set-option", "-p", "-t", &rig.pane, "@ae_agent", agent]);
        };
        assert_eq!(known(), Ok(None), "the pane of a seat is no watchdog");
        let old = dir.join(".shepherd.pid");
        std::fs::write(&old, "1\n").expect("an old registration");
        refused("runs an older ae");
        std::fs::remove_file(&old).expect("the registration");
        assert_eq!(known(), Ok(None));
        stamp("_shepherd");
        refused("runs an older ae");
        stamp("_watchdog");
        refused("is not the registered one");
    }

    #[test]
    fn a_helper_of_another_core_can_still_start_an_older_watchdog() {
        use super::{HELPER, TurnLockGap, opens_core};
        let dir = std::env::temp_dir().join(format!("ae-latestart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a session directory");
        let (own, old) = (dir.join("own-core"), dir.join("old-core"));
        std::fs::write(&own, "own").expect("a core");
        std::fs::write(&old, "old").expect("a core");
        assert_eq!(opens_core(&dir, &own), Ok(None), "it starts nothing");
        let link = |target: &std::path::Path| {
            let temp = dir.join("temp");
            std::os::unix::fs::symlink(target, &temp).expect("a helper");
            std::fs::rename(&temp, dir.join(HELPER)).expect("its publication");
            opens_core(&dir, &own)
        };
        let first = link(&own);
        assert!(matches!(first, Ok(Some(_))));
        assert_eq!(opens_core(&dir, &own), first, "nobody wrote it");
        assert_eq!(link(&old), Err(TurnLockGap::Helper));
        assert_eq!(link(&dir.join("gone")), Err(TurnLockGap::Helper));
        let back = link(&own);
        assert!(matches!(back, Ok(Some(_))));
        assert_ne!(back, first, "away and back is another helper");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_drained_watchdog_cannot_send_to_another_session_after_the_directory_moves() {
        let root = scratch("drain");
        let dir = root.join("old");
        std::fs::create_dir(&dir).expect("a session directory");
        let (_closed, _) = super::drain_delivery(&dir, "old").expect("an idle watchdog");
        std::fs::rename(&dir, root.join("new")).expect("a move");
        assert!(super::hold_delivery(&dir, "other", "lead").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_held_start_has_one_holder_also_when_its_directory_moves() {
        use super::{Starts, hold_starts};
        let root = std::env::temp_dir().join(format!("ae-starts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("sessions").join("s");
        std::fs::create_dir_all(&dir).expect("a session directory");
        let none = std::time::Duration::ZERO;
        let held: Starts = hold_starts(&dir, none).expect("a free lock");
        assert!(hold_starts(&dir, none).is_err(), "one holder");
        // A move of the directory, as a rename does it, keeps the hold.
        let moved = root.join("sessions").join("t");
        std::fs::rename(&dir, &moved).expect("a move");
        assert!(hold_starts(&moved, none).is_err(), "the lock moved along");
        assert!(held.cover(&moved) && !held.cover(&dir));
        // A session made again under the old name has starts of its own.
        std::fs::create_dir_all(&dir).expect("another session directory");
        assert!(!held.cover(&dir), "no lock file");
        let other = hold_starts(&dir, none).expect("its own lock");
        assert!(other.cover(&dir) && !held.cover(&dir) && !other.cover(&moved));
        // It names no one server, so nothing here gets as far as tmux.
        std::fs::write(
            dir.join("meta"),
            "session=s\ntmux_server=/s\ntmux_server_kind=\n",
        )
        .expect("a meta");
        let mut err = Vec::new();
        assert!(super::other_session(Some(&held), "s", &dir, &mut err).expect("a buffer"));
        assert!(!super::other_session(Some(&other), "s", &dir, &mut err).expect("a buffer"));
        assert!(!super::other_session(None, "s", &dir, &mut err).expect("a buffer"));
        let said = String::from_utf8_lossy(&err).into_owned();
        assert_eq!(said.matches("was not touched").count(), 1, "{said}");
        drop(held);
        assert!(hold_starts(&moved, none).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_pidfile_is_not_an_absent_one() {
        use super::watchdog_glue::{Registered, legacy_stamp, pidfile, registered};
        let dir = std::env::temp_dir().join(format!("ae-registered-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a session directory");
        assert_eq!(registered(&dir), Registered::Nobody);
        for (text, read) in [
            ("7\n", Registered::Pid(7)),
            ("", Registered::Damaged),
            ("seven", Registered::Damaged),
        ] {
            std::fs::write(pidfile(&dir), text).expect("a pidfile");
            assert_eq!(registered(&dir), read, "{text:?}");
        }
        std::fs::remove_file(pidfile(&dir)).expect("the pidfile");
        std::fs::create_dir(pidfile(&dir)).expect("a directory");
        assert_eq!(registered(&dir), Registered::Damaged);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(legacy_stamp("_loop") && legacy_stamp("_shepherd"));
        assert!(!legacy_stamp("_watchdog") && !legacy_stamp("loop"));
    }

    #[test]
    fn the_three_subcommands_are_the_whole_grammar() {
        assert_eq!(Action::parse("start"), Some(Action::Start));
        assert_eq!(Action::parse("stop"), Some(Action::Stop));
        assert_eq!(Action::parse("status"), Some(Action::Status));
        // No abbreviation, no `restart`, and no `_run`: the pane's internal
        // subcommand is the helper's, never a word a human may type here.
        for word in ["", "sta", "restart", "_run", "_ensure-monitor", "START"] {
            assert_eq!(Action::parse(word), None, "'{word}' is not an action");
        }
    }

    #[test]
    fn the_usage_names_both_the_actions_and_the_optional_name() {
        assert!(USAGE.contains("start|stop|status"));
        assert!(USAGE.contains("[session-name]"));
        assert!(USAGE.contains("session-name is optional"));
    }

    #[test]
    fn the_forwarded_knob_tail_refuses_the_step_channel_before_it_reads_anything() {
        // A root that does not exist: the refusal must come before any read.
        let root = std::path::Path::new("/nonexistent/ae-wdlife-step");
        let tail: Vec<String> = ["start", "s", "--", "--interval", "1", "--step-channel", "x"]
            .iter()
            .map(|word| (*word).to_owned())
            .collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let got = run_with_actor(root, &tail, "human", &mut out, &mut err).expect("buffers write");
        assert_eq!(got, super::EXIT_USAGE);
        assert_eq!(String::from_utf8_lossy(&err), format!("{USAGE}\n"));
        assert!(out.is_empty());
    }

    #[test]
    fn a_forwarded_knob_tail_without_the_step_channel_passes_on_to_the_session_lookup() {
        // A root that does not exist: past the refusal, the lookup says the
        // session is not found, before any tmux call.
        let root = std::path::Path::new("/nonexistent/ae-wdlife-step");
        let tail: Vec<String> = ["start", "s", "--", "--interval", "1"]
            .iter()
            .map(|word| (*word).to_owned())
            .collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let got = run_with_actor(root, &tail, "human", &mut out, &mut err).expect("buffers write");
        assert_eq!(got, super::EXIT_FAILED);
        assert_eq!(
            String::from_utf8_lossy(&err),
            "Error: session 's' not found\n"
        );
        assert!(out.is_empty());
    }

    #[test]
    fn unknown_is_neither_running_nor_stopped() {
        // The type's whole reason for existing: an unanswerable probe must not
        // compare equal to a verified absence, because `start` acts on absence.
        assert_ne!(Presence::Unknown, Presence::Stopped);
        assert_ne!(Presence::Unknown, Presence::Running(1));
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::path::PathBuf::from(format!("/tmp/ae-wdlife-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch meta dir");
        dir
    }

    #[test]
    fn an_unstamped_caller_is_the_human() {
        assert!(
            ["", "%9"]
                .iter()
                .all(|pane| actor_of(None, pane, "s").as_deref() == Ok("human"))
        );
    }

    #[test]
    fn a_caller_spells_bare_at_home_and_qualified_abroad() {
        assert_eq!(spell_caller("aedev", "lead", true), "lead");
        assert_eq!(spell_caller("aedev", "lead", false), "aedev:lead");
    }

    #[test]
    fn an_explicit_actor_overrides_the_caller_on_both_verbs() {
        let root = scratch("override");
        let dir = root.join("sessions").join("s");
        std::fs::create_dir_all(&dir).expect("a session meta dir");
        let meta = "mode=local\nsession=s\ntmux_server_kind=socket\ntmux_server=/nonexistent\n";
        std::fs::write(dir.join("meta"), meta).expect("the record");
        std::fs::write(dir.join(".watchdog.pid"), "424242\n").expect("a pidfile");
        for (verb, code) in [("stop", 1), ("start", 0)] {
            let tail = [verb.to_owned(), "s".to_owned()];
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let got = run_with_actor(&root, &tail, "ae:upgrade", &mut out, &mut err)
                .expect("buffers write");
            assert_eq!(got, code, "{verb}");
        }
        let body = std::fs::read_to_string(dir.join("events.jsonl")).expect("the audit lines");
        assert_eq!(body.lines().count(), 2, "one record per verb: {body}");
        assert_eq!(body.matches("ae:upgrade").count(), 2, "{body}");
        assert_eq!(body.matches("\"action\":\"watchdog").count(), 2);
    }

    #[test]
    fn hostile_actor_bytes_cannot_escape_the_writers_json() {
        let dir = scratch("hostile");
        let caller = Caller {
            action: START_ACTION,
            actor: "a\"b\nc\x07".to_owned(),
            pane: "%1",
        };
        caller.audit(&dir, "refused: x\"y", &mut Vec::new());
        let body = std::fs::read_to_string(dir.join("events.jsonl")).expect("the audit line");
        assert_eq!(body.lines().count(), 1, "still one line: {body:?}");
        assert!(body.contains("(pane %1)"), "{body}");
        crate::events::Event::parse_line(body.trim_end()).expect("the hostile line parses");
    }

    fn reap(
        name: &'static str,
        pane: &str,
        outcome: crate::watchdog_glue::KillOutcome,
    ) -> crate::watchdog_glue::LegacyReap {
        crate::watchdog_glue::LegacyReap {
            name,
            pane: pane.to_owned(),
            outcome,
        }
    }

    fn decided(
        main_gone: bool,
        settle: bool,
        exit: u8,
        out: Option<&str>,
        err: &[&str],
        audit: &str,
    ) -> StopDecision {
        StopDecision {
            main_gone,
            settle,
            exit,
            out: out.map(str::to_owned),
            err: err.iter().map(|line| (*line).to_owned()).collect(),
            audit: audit.to_owned(),
        }
    }

    struct StopRow {
        label: &'static str,
        legacy: Vec<crate::watchdog_glue::LegacyReap>,
        running: bool,
        second: Option<PaneLook>,
        main: Option<crate::watchdog_glue::KillOutcome>,
        want: StopDecision,
    }

    /// The refused `Error` line plus its audit for `frags`, byte for byte.
    fn refused_lines(frags: &[&str], kept: bool) -> (Vec<String>, String) {
        const HEAD: &str = "Error: the watchdog of 'ours' may still be running: ";
        const TAIL: &str = "; retry 'ae watchdog stop ours'.";
        let mut line = format!("{HEAD}{}", frags.join("; "));
        if kept {
            line.push_str(". The pidfile was kept");
        }
        line.push_str(TAIL);
        (vec![line], format!("refused: {}", frags.join("; ")))
    }

    fn check_stop_rows(rows: Vec<StopRow>) {
        for row in rows {
            let got = stop_decision(
                "ours",
                &crate::watchdog_glue::LegacyScan::Listed(row.legacy),
                row.running,
                row.second.as_ref(),
                row.main.as_ref(),
            );
            assert_eq!(got, row.want, "row {}", row.label);
        }
    }

    // A reap whose listing never answered is a refusal, never "not running":
    // the stop exits 1 and settles nothing, main daemon killed or not.
    #[test]
    fn an_unlisted_legacy_scan_refuses_the_stop_and_settles_nothing() {
        use crate::watchdog_glue::{KillOutcome::Killed, LegacyScan::Unlisted};
        let (err, audit) = refused_lines(
            &["the panes could not be listed, so a legacy watchdog cannot be ruled out"],
            false,
        );
        let refused = |main_gone| StopDecision {
            main_gone,
            settle: false,
            exit: crate::state::EXIT_FAILED,
            out: None,
            err: err.clone(),
            audit: audit.clone(),
        };
        assert_eq!(
            stop_decision("ours", &Unlisted, false, None, None),
            refused(false)
        );
        let present = PaneLook::Present("%5".to_owned());
        let killed = stop_decision("ours", &Unlisted, true, Some(&present), Some(&Killed));
        assert_eq!(killed, refused(true));
    }

    // An unlisted reap never reaches a spawn; a listing with nothing refused
    // proceeds; a refused kill aborts, naming its pane.
    #[test]
    fn the_legacy_reap_decides_the_start() {
        use crate::watchdog_glue::KillOutcome::{KillFailed, Killed};
        use crate::watchdog_glue::LegacyScan::{Listed, Unlisted};
        let failed = KillFailed("the pane is still listed".to_owned());
        let rows = [
            (Unlisted, LegacyStart::Unlisted),
            (Listed(Vec::new()), LegacyStart::Proceed),
            (
                Listed(vec![reap("loop", "%3", Killed)]),
                LegacyStart::Proceed,
            ),
            (
                Listed(vec![reap("shepherd", "%7", failed)]),
                LegacyStart::Abort(vec![
                    "pane %7 could not be killed (kill-pane failed and the pane is still listed)"
                        .to_owned(),
                ]),
            ),
        ];
        for (scan, want) in rows {
            assert_eq!(legacy_start("ours", &scan), want, "{scan:?}");
        }
    }

    #[test]
    fn the_stop_fold_refuses_per_arm() {
        use crate::watchdog_glue::KillOutcome::{Killed, WrongAgent, WrongSession};
        const LEGACY: &str =
            "pane %7 could not be killed (it belongs to session 'theirs', not 'ours')";
        const MAIN: &str = "pane %5 could not be killed (it is stamped 'lead', not '_watchdog')";
        const SILENT_ERR: &str = "its server stopped answering before the pane could be killed";
        const SILENT_AUDIT: &str = "server stopped answering before the pane could be killed";
        let (legacy_err, legacy_audit) = refused_lines(&[LEGACY], false);
        let (main_err, main_audit) = refused_lines(&[MAIN], true);
        let (silent_err, _) = refused_lines(&[SILENT_ERR], true);
        let (combo_err, combo_audit) = refused_lines(&[LEGACY], false);
        check_stop_rows(vec![
            StopRow {
                label: "legacy-refused",
                legacy: vec![reap("shepherd", "%7", WrongSession("theirs".to_owned()))],
                running: false,
                second: None,
                main: None,
                want: StopDecision {
                    main_gone: false,
                    settle: false,
                    exit: 1,
                    out: None,
                    err: legacy_err,
                    audit: legacy_audit,
                },
            },
            StopRow {
                label: "main-refused",
                legacy: vec![],
                running: true,
                second: Some(PaneLook::Present("%5".to_owned())),
                main: Some(WrongAgent("lead".to_owned())),
                want: StopDecision {
                    main_gone: false,
                    settle: false,
                    exit: 1,
                    out: None,
                    err: main_err,
                    audit: main_audit,
                },
            },
            StopRow {
                label: "unanswered",
                legacy: vec![],
                running: true,
                second: Some(PaneLook::Unanswered),
                main: None,
                want: StopDecision {
                    main_gone: false,
                    settle: false,
                    exit: 1,
                    out: None,
                    err: silent_err,
                    audit: format!("refused: {SILENT_AUDIT}"),
                },
            },
            // u-1: the main daemon died (cleared + retracted) while a legacy
            // pane survived: exit 1, and the line must NOT say the pidfile
            // was kept.
            StopRow {
                label: "legacy-refused-main-killed",
                legacy: vec![reap("shepherd", "%7", WrongSession("theirs".to_owned()))],
                running: true,
                second: Some(PaneLook::Present("%5".to_owned())),
                main: Some(Killed),
                want: StopDecision {
                    main_gone: true,
                    settle: false,
                    exit: 1,
                    out: None,
                    err: combo_err,
                    audit: combo_audit,
                },
            },
        ]);
    }

    #[test]
    fn the_stop_fold_settles_per_arm() {
        use crate::watchdog_glue::KillOutcome::Killed;
        const NOTE: &str =
            "ae: the watchdog pane of 'ours' was already gone; stopping what remains.";
        check_stop_rows(vec![
            StopRow {
                label: "main-killed",
                legacy: vec![],
                running: true,
                second: Some(PaneLook::Present("%5".to_owned())),
                main: Some(Killed),
                want: decided(true, true, 0, Some("Watchdog stopped."), &[], "stopped"),
            },
            StopRow {
                label: "absent",
                legacy: vec![],
                running: true,
                second: Some(PaneLook::Absent),
                main: None,
                want: decided(true, true, 0, Some("Watchdog stopped."), &[NOTE], "stopped"),
            },
            StopRow {
                label: "stopped-clean-legacy",
                legacy: vec![reap("loop", "%8", Killed)],
                running: false,
                second: None,
                main: None,
                want: decided(false, true, 0, Some("Watchdog stopped."), &[], "stopped"),
            },
            StopRow {
                label: "stopped-bare",
                legacy: vec![],
                running: false,
                second: None,
                main: None,
                want: decided(
                    false,
                    true,
                    0,
                    Some("Watchdog is not running."),
                    &[],
                    "not running",
                ),
            },
        ]);
    }

    #[test]
    fn the_start_aborts_name_the_pane_they_could_not_take() {
        let frag =
            "pane %7 could not be killed (it belongs to session 'theirs', not 'ours')".to_owned();
        let (err_line, audit) = legacy_abort_lines("ours", std::slice::from_ref(&frag));
        assert_eq!(
            err_line,
            format!(
                "Error: a legacy watchdog of 'ours' may still be running: {frag}. Start aborted; remove it by hand, then retry."
            ),
            "row legacy-abort"
        );
        assert_eq!(audit, format!("refused: {frag}"), "row legacy-abort");
        let kill = crate::watchdog_glue::KillOutcome::WrongAgent("lead".to_owned());
        let (err_line, audit) = registration_abort_lines("ours", "%5", &kill);
        let short = "it is stamped 'lead', not '_watchdog'";
        assert_eq!(
            err_line,
            format!(
                "Error: watchdog did not publish a pidfile within the start bound; its pane %5 could not be removed ({short}) and may still run an unregistered watchdog. Start aborted."
            ),
            "row registration-refused"
        );
        assert_eq!(
            audit,
            format!(
                "refused: watchdog did not publish a pidfile within the start bound; its pane %5 could not be removed ({short})"
            ),
            "row registration-refused"
        );
    }
}
