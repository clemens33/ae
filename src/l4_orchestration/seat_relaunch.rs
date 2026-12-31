//! `relaunch <agent>`: bring ONE provably dead seat back, in place.
//!
//! The pain this answers, measured 2026-09-18: a fixed seat's tool exited and
//! its pane sat at its shell. Nothing brought that ONE seat back. A fixed seat
//! cannot be retired, so its name stayed bound to a dead pane and the only
//! recovery was a human re-running the pane's launch line by hand.
//!
//! This is the single-slot half of a launch, by REUSE and never by fork: the
//! same `.launch-attempt` stamp, the same capture-floor rule, the same
//! `_run` line, the same launch-turn delivery. What it adds is PROOF. A launch
//! creates the pane it pastes into and so knows it is idle; this pastes into a
//! pane that already existed, so it must first prove the seat dead — and it
//! REFUSES, by name, whenever it cannot.
//!
//! The order is the contract:
//!
//! 1. the target resolves, and it must be a seat of the CALLER'S OWN session;
//! 2. under the session's lifecycle lock, the pane is proven to be a seat's
//!    pane sitting at an IDLE shell with the recorded tool gone;
//! 3. the shell's input line is cleared and the launch line pasted;
//! 4. the seat's OWN TOOL is observed running — not merely "something is",
//!    because `_run` itself in the foreground is not a started agent;
//! 5. only then does the launch turn go out, past the lock.
//!
//! Every refusal exits 1 with the reason and the next step, and nothing is
//! rolled back: a relaunch that pasted but never saw the tool leaves the pane
//! showing why, and a second relaunch refuses `running` if it came up after all.

use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use crate::deliver;
use crate::forkid::Opened;
use crate::inventory::ServerId;
use crate::procs::{self, Descendancy};
use crate::session_launch::{SeatWait, TurnOutcome};
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::time::Timestamp;
use crate::tmux::ObservedPaneProbe;
use crate::tracked::{self, EventFields};
use crate::transport;

/// The usage line.
pub const RELAUNCH_USAGE: &str = "Usage: relaunch <agent>";

/// The event action a relaunch records, whatever its outcome.
const RELAUNCH_ACTION: &str = "relaunch";

/// How many polls the tool-identity observation takes after the paste.
const IDENTITY_POLLS: u32 = 75;

/// The pause between those polls — 75 x 200ms is the 15s bound the docs state.
const IDENTITY_POLL: Duration = Duration::from_millis(200);

/// How often the identity poll spends a process-table snapshot. The pane's
/// foreground is a cheap tmux read; `ps` is not, and a tool whose launcher
/// keeps the foreground is only found by the walk.
const WALK_EVERY: u32 = 5;

// ---- the pure decisions ---------------------------------------------------

/// Is the SEAT'S OWN TOOL running in this pane?
///
/// Two arms, because one is not enough for every tool class: a tool that takes
/// the foreground is seen there, and a tool behind a launcher (node, bun) is
/// seen only as a descendant — which is exactly what the watchdog's latch
/// release already measures. `_run` in the foreground satisfies NEITHER, and
/// that is the point: the core composing the command, or refusing and
/// printing, is not a started agent.
#[must_use]
pub(crate) fn identity_proven(foreground: &str, agent_bin: &str, walk: Descendancy) -> bool {
    !agent_bin.is_empty()
        && (procs::name_matches(foreground, agent_bin) || matches!(walk, Descendancy::Present))
}

/// What a launch turn's outcome means for the caller: whether the relaunch
/// SUCCEEDED, and the word the line prints.
///
/// `Unconfirmed` is `send`'s own wording and reads as exit 0: the turn was
/// pasted and Enter pressed. Losing proof of life fails the relaunch even
/// after Enter, without inviting a duplicate.
#[must_use]
pub(crate) const fn turn_verdict(outcome: TurnOutcome) -> (bool, &'static str) {
    match outcome {
        TurnOutcome::Submitted => (true, "submitted"),
        TurnOutcome::Unconfirmed => (true, "unconfirmed"),
        TurnOutcome::Undelivered => (false, "undelivered"),
        TurnOutcome::Blocked => (false, "blocked"),
        TurnOutcome::Stopped => (false, "stopped"),
    }
}

const fn failed_turn_advice(turn: Option<TurnOutcome>) -> &'static str {
    match turn {
        Some(TurnOutcome::Stopped) => "inspect the pane",
        _ => {
            "the turn never landed or is unconfirmed; look at the pane first, \
             re-send it only if the text is not there"
        }
    }
}

/// Which conversation the seat came back on, read from the meta AFTER `_run`
/// decided: the recorded id survived its store probe, or the seat took the
/// fresh fallback.
#[must_use]
pub(crate) fn conversation_word(before: &str, after: &str) -> &'static str {
    if crate::launch::id_probeable(before) && before == after {
        "exact"
    } else {
        "fresh"
    }
}

/// WHICH gap left the seat unproven — never a bare "cannot tell".
///
/// The liveness owner answers Alive/Dead/Unproven and deliberately carries no
/// reason; the reason is these same readings, said out loud, so a human is told
/// what to fix rather than that ae gave up.
#[must_use]
pub(crate) fn unproven_gap(pid: Option<u32>, agent_bin: &str, table_read: bool) -> String {
    if pid.is_none() {
        return "tmux reported no pid for the pane".to_owned();
    }
    if !table_read {
        return "the process table could not be read".to_owned();
    }
    format!(
        "the recorded tool is '{agent_bin}', which ae reads as a shell — it cannot be told apart \
         from the pane's own shell"
    )
}

/// The gap of a pane whose walk is [`Descendancy::Obscured`]: tmux names its
/// shell, but its terminal is held by a process group the process table does
/// not list, as where the kernel hides processes from this reader.
pub(crate) const OBSCURED_GAP: &str =
    "the pane's foreground is a process the process table does not show";

/// [`unproven_gap`] for the readings of one proof, `walk` included.
#[must_use]
pub(crate) fn walk_gap(
    pid: Option<u32>,
    agent_bin: &str,
    table_read: bool,
    walk: Descendancy,
) -> String {
    if walk == Descendancy::Obscured {
        return OBSCURED_GAP.to_owned();
    }
    unproven_gap(pid, agent_bin, table_read)
}

// ---- the operation --------------------------------------------------------

/// WHICH verb a refusal names.
///
/// The dead proof and the paste are ONE owner serving two commands: `relaunch`
/// brings a seat back on its own profile, `reseat` moves it to another. Their
/// refusals are the same refusals and must stay so — what differs is the word
/// a human is told to re-run, so the word is a parameter and not a second copy
/// of the ladder.
#[derive(Clone, Copy)]
pub(crate) struct Verb {
    /// The imperative, as a human types it: `relaunch`, `reseat`.
    imperative: &'static str,
    /// Its past participle, for a sentence about what did not happen.
    past: &'static str,
}

/// `relaunch`'s own word.
pub(crate) const RELAUNCH_VERB: Verb = Verb {
    imperative: "relaunch",
    past: "relaunched",
};

/// `reseat`'s.
pub(crate) const RESEAT_VERB: Verb = Verb {
    imperative: "reseat",
    past: "reseated",
};

/// Who asked and when — the two facts every record carries, together so the
/// operation's own signatures stay about the SEAT.
#[derive(Clone, Copy)]
struct Actor<'a> {
    caller: &'a str,
    now: Timestamp,
}

/// The facts one relaunch works from, gathered before the lock.
pub(crate) struct Target {
    pub(crate) agent: String,
    pub(crate) slot: String,
    pub(crate) pane: String,
    pub(crate) server: ServerId,
}

/// `_relaunch <meta-dir> <agent>`.
///
/// # Errors
///
/// Only a failure to write `out` or `err`. Every refusal is an exit code.
#[allow(clippy::too_many_lines, reason = "the frozen order, kept in one place")]
#[allow(
    clippy::too_many_arguments,
    reason = "the frozen helper's inputs, spelled out rather than bundled"
)]
pub(crate) fn run(
    root: &Path,
    dir: &Path,
    tail: &[String],
    caller: &str,
    own_session: &str,
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let [name] = tail else {
        writeln!(err, "{RELAUNCH_USAGE}")?;
        writeln!(err, "  Example: relaunch colead")?;
        return Ok(EXIT_USAGE);
    };
    let actor = Actor { caller, now };
    let target = match resolve(dir, name, own_session) {
        Ok(target) => target,
        Err(line) => {
            writeln!(err, "{line}")?;
            return Ok(EXIT_FAILED);
        }
    };
    // THE LOCK, taken the way every lifecycle writer takes it: the dead proof,
    // the stamp, the paste and the tool-start observation are one transaction,
    // so a second relaunch, a stop or a compact cannot interleave with them.
    let Ok(lifecycle) = crate::lifecycle::lock(root, own_session) else {
        writeln!(
            err,
            "Error: another lifecycle operation holds '{own_session}' — it waited and gave up. Try again once that finishes."
        )?;
        return Ok(EXIT_FAILED);
    };
    let Some(seat) = prove_dead(dir, &target, RELAUNCH_VERB, err)? else {
        return Ok(EXIT_FAILED);
    };
    let mut progress = SeatWait::new(&target.agent, &target.slot);
    let before = crate::session_launch::held(dir, &target.slot);
    let outcome = progress.during(": its tool has not started yet", || {
        start(dir, &target, &seat, now, RELAUNCH_VERB, err)
    })?;
    // PAST THE LOCK before any readiness wait: a gated turn blocks up to 45s,
    // and nothing else may be held out of the session's lifecycle for that.
    drop(lifecycle);
    match outcome {
        // Nothing reached the pane and the refusing site already printed its
        // reason: no second line contradicting it, and no event claiming a
        // paste. A record here would tell a later reader the seat was touched.
        Started::NotPasted => Ok(EXIT_FAILED),
        Started::NotSeen => {
            record(dir, actor, &target, "pasted, tool not seen");
            writeln!(
                err,
                "Error: '{}' line pasted, tool not seen yet: look at the pane; a second relaunch refuses `running` if it came up.",
                target.agent
            )?;
            Ok(EXIT_FAILED)
        }
        Started::Running { resuming_seat } => finish(
            dir,
            &target,
            &seat,
            (resuming_seat, &before),
            actor,
            &mut progress,
            (out, err),
        ),
    }
}

/// Resolve `name` to a seat of the CALLER'S OWN session.
fn resolve(dir: &Path, name: &str, own_session: &str) -> Result<Target, String> {
    let (resolved, server) = tracked::resolve_on(name, own_session, dir)
        .map_err(|why| {
            if let tracked::ResolveError::NotFound { session, target, .. } = &why
                && session == own_session
                && let Ok(bytes) = crate::meta::read_bytes(dir)
                && let Some(entry) = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes))
                    .roster().iter().find(|row| row.name == *target)
                && crate::meta::composed_held(&bytes, &entry.slot)
            {
                return match crate::meta::raw_composed_seat(&bytes, &entry.slot) {
                    Err(reason) => format!("Error: {reason}"),
                    Ok(_) => format!("Error: {target} is held without a pane. Stop {session}, restore authority and resume it, or retire {target} and spawn again."),
                };
            }
            tracked::recovery(dir, own_session, name, &why).unwrap_or_else(|| why.message())
        })?;
    // An EMPTY session is not another session: a raw `%pane` of a pane that is
    // gone, or of one ae never stamped, resolves with no stamps at all. Those
    // are the ladder's to name, and naming them "cross-session" would be false.
    if !resolved.session.is_empty() && resolved.session != own_session {
        return Err(format!(
            "Error: '{name}' is on session '{}', not '{own_session}'. relaunch works on the caller's own session only — run it from that session.",
            resolved.session
        ));
    }
    Ok(Target {
        agent: if resolved.agent.is_empty() {
            name.to_owned()
        } else {
            resolved.agent
        },
        slot: resolved.slot,
        pane: resolved.pane,
        server,
    })
}

/// What the dead proof yields when it passes: everything the paste needs.
pub(crate) struct Proven {
    pub(crate) seat: crate::run::Seat,
    pub(crate) agent_bin: String,
    pub(crate) work_dir: String,
    pub(crate) id_before: String,
}

/// Require both an idle pane and fresh authority before a relaunch.
pub(crate) fn prove_dead(
    dir: &Path,
    target: &Target,
    verb: Verb,
    err: &mut impl Write,
) -> io::Result<Option<Proven>> {
    let Some((agent_bin, work_dir, id_before)) = prove_idle(dir, target, verb, err)? else {
        return Ok(None);
    };
    // The ONE seat-command resolution, so `_run` is handed the same command the
    // launch would have composed and its own snapshot check can refuse a tool
    // that changed underneath the seat.
    let seat = match crate::run::read_seat(dir, &target.slot, None) {
        Ok(seat) => seat,
        Err(why) => {
            writeln!(err, "Error: {why}. Nothing was {}.", verb.past)?;
            return Ok(None);
        }
    };
    Ok(Some(Proven {
        seat,
        agent_bin,
        work_dir,
        id_before,
    }))
}

/// Pane and process evidence only. A replacement can discard a dead source
/// without obtaining a command or a conversation from its broken authority.
#[allow(
    clippy::too_many_lines,
    reason = "the refusal ladder, kept in one place"
)]
pub(crate) fn prove_idle(
    dir: &Path,
    target: &Target,
    verb: Verb,
    err: &mut impl Write,
) -> io::Result<Option<(String, String, String)>> {
    // DOES THE PANE EXIST? This read answers that and nothing else answers it:
    // measured 2026-09-18, `display-message -p -t %<missing>` EXITS 0 and
    // renders every field EMPTY, so the pane probe below cannot tell a pane
    // that is gone from one it read badly. `pane_dead` is `0` or `1` for a
    // pane that exists and unreadable for one that does not, so an unreadable
    // answer here IS the missing pane — named as such, before anything else.
    let Some(pane_is_dead) = transport::observe_pane_dead(&target.server, &target.pane) else {
        writeln!(
            err,
            "Error: pane {} of '{}' is gone — ae does not recreate a seat's pane. Stop and resume the session instead.",
            target.pane, target.agent
        )?;
        return Ok(None);
    };
    if pane_is_dead {
        writeln!(
            err,
            "Error: pane {} of '{}' is DEAD — its shell exited and tmux is holding the pane. Stop and resume the session.",
            target.pane, target.agent
        )?;
        return Ok(None);
    }
    // ONE probe and ONE process-table snapshot feed every step below, so no two
    // steps can disagree about the same instant.
    let Some(probe) = transport::observe_pane_probe(&target.server, &target.pane) else {
        writeln!(
            err,
            "Error: pane {} of '{}' could not be read. Nothing was {}.",
            target.pane, target.agent, verb.past
        )?;
        return Ok(None);
    };
    if target.slot.is_empty() {
        writeln!(
            err,
            "Error: pane {} carries no ae slot — it is not a seat's pane (a monitor pane, or one ae never stamped).",
            target.pane
        )?;
        return Ok(None);
    }
    // The recorded binary is the seat's IDENTITY, read once and used by both
    // the refusal below and the liveness decision.
    let agent_bin = deliver::recorded_binary(dir, &target.slot);
    if agent_bin.is_empty() {
        writeln!(
            err,
            "Error: no recorded tool for '{}' (agent_bin.{} is missing) — re-run the pane line by hand, or stop and resume the session.",
            target.agent, target.slot
        )?;
        return Ok(None);
    }
    let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    let work_dir = match seat_work_dir(&bytes, &target.slot) {
        Ok(work_dir) => work_dir,
        Err(line) => {
            writeln!(err, "{line}")?;
            return Ok(None);
        }
    };

    let table = procs::snapshot();
    let walk = match probe.pid {
        Some(pid) => {
            procs::observed_descendancy(table.as_deref(), (pid, agent_bin.as_str()), &probe.command)
        }
        None => Descendancy::Unknown,
    };
    if identity_proven(&probe.command, &agent_bin, walk) {
        writeln!(
            err,
            "Error: '{}' is running (pane {}) — nothing to {}.",
            target.agent, target.pane, verb.imperative
        )?;
        return Ok(None);
    }
    let recorded = Recorded {
        binary: &agent_bin,
        profile: &crate::lifecycle::meta_value(&bytes, &format!("profile.{}", target.slot)),
    };
    let observed = procs::observed_harness(&probe.command, probe.pid, table.as_deref());
    if let Some(line) = mismatch_refusal(&observed, &probe.command, &recorded, target, verb) {
        writeln!(err, "{line}")?;
        return Ok(None);
    }
    if let Some(line) = busy_refusal(&probe, table.as_deref(), target, verb) {
        writeln!(err, "{line}")?;
        return Ok(None);
    }
    // THE ONE DEAD OWNER, fed the readings taken above.
    let binary_known = !crate::watchdog::command_is_shell(&agent_bin);
    let shell_in_foreground = crate::watchdog::command_is_shell(&probe.command);
    if deliver::observed_liveness(shell_in_foreground, binary_known, probe.pid, walk)
        != deliver::PaneLiveness::Dead
    {
        writeln!(
            err,
            "Error: cannot prove '{}' dead (pane {}): {}. Nothing was {}.",
            target.agent,
            target.pane,
            walk_gap(probe.pid, &agent_bin, table.is_some(), walk),
            verb.past
        )?;
        return Ok(None);
    }
    let id_before =
        crate::lifecycle::meta_value(&bytes, &format!("harness_session.{}", target.slot));
    Ok(Some((agent_bin, work_dir, id_before)))
}

/// Use the same directory proof as _run, before a stop or a project lookup.
/// Check the raw row first: a duplicate or invalid UTF-8 must never turn into
/// an absent row and send the tool to the session's project.
pub(crate) fn seat_work_dir(bytes: &[u8], slot: &str) -> Result<String, String> {
    let error = |why: String| format!("Error: {why}");
    crate::meta::raw_seat_work_dir(bytes, slot).map_err(error)?;
    let session = usable_work_dir(bytes)?;
    let canonical = crate::doors::canonical_strict_dir(Path::new(&session))
        .map_err(|why| error(crate::meta::inherited_dir_refusal(&session, &why)))?;
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(bytes));
    crate::meta::checked_pane_start_dir(&meta, slot, &session, canonical).map_err(error)
}

/// The session's recorded working copy, or the ONE refusal that names it gone.
///
/// Shared with `reseat`'s stop, which needs the same answer BEFORE it kills
/// anything: the directory is what the respawned shell is started in, and
/// killing a tool only to refuse on a durable fact the records already carried
/// would be the worst order this verb could take.
pub(crate) fn usable_work_dir(bytes: &[u8]) -> Result<String, String> {
    let work_dir = crate::lifecycle::meta_value(bytes, "work_dir");
    if work_dir.is_empty() || !crate::lifecycle::dir_exists(Path::new(&work_dir)) {
        let name = crate::lifecycle::meta_value(bytes, "session");
        let remedy = if matches!(
            crate::lifecycle::meta_value(bytes, "mode").as_str(),
            "local" | ""
        ) {
            format!("restore it, or end the session (ae end {name} --keep-history)")
        } else {
            "restore that folder, then retry. ae end refuses too while it is gone".to_owned()
        };
        return Err(format!(
            "Error: '{name}' records its working copy at {} but it is gone — {remedy}.",
            if work_dir.is_empty() {
                "nothing"
            } else {
                &work_dir
            }
        ));
    }
    Ok(work_dir)
}

/// The seat's records, as a refusal names them.
pub(crate) struct Recorded<'a> {
    /// `agent_bin.<slot>`.
    pub(crate) binary: &'a str,
    /// `profile.<slot>`, empty when the seat records none.
    pub(crate) profile: &'a str,
}

/// THE MISMATCH REFUSAL: the pane runs a KNOWN harness that is not the one the
/// seat records.
///
/// Measured in the field (2026-09-20): the records said codex while Claude
/// ran, the stop skipped the unproven tool — rightly — and the seat was then
/// refused as BUSY with "let it finish", which names nothing that can finish.
/// This says what disagrees and what repairs it. It never authorises a stop:
/// the observed tool is DIAGNOSIS, and only the recorded one is ever ended.
#[must_use]
pub(crate) fn mismatch_refusal(
    observed: &procs::Observed,
    foreground: &str,
    recorded: &Recorded<'_>,
    target: &Target,
    verb: Verb,
) -> Option<String> {
    let procs::Observed::Harness(tools) = observed else {
        return None;
    };
    if tools
        .iter()
        .any(|tool| procs::name_matches(recorded.binary, tool.as_str()))
    {
        return None;
    }
    let names = tools
        .iter()
        .map(|tool| tool.as_str())
        .collect::<Vec<_>>()
        .join(" and ");
    // The foreground is quoted only when it says something the tool's name
    // does not — the version word Claude's native install shows is the case.
    let shown = if foreground.is_empty()
        || tools
            .iter()
            .any(|tool| procs::name_matches(foreground, tool.as_str()))
    {
        String::new()
    } else {
        format!(" ('{foreground}' holds its foreground)")
    };
    let profile = if recorded.profile.is_empty() {
        "no profile".to_owned()
    } else {
        format!("profile '{}'", recorded.profile)
    };
    Some(format!(
        "Error: pane {} of '{}' runs {names}{shown}, but its records say {} ({profile}) — ae \
         stops and replaces only the tool a seat records, so it did not stop {names} and nothing \
         was {}. Quit {names} in that pane until its shell is back, then re-run the {} — it \
         does not bring along any conversation held by {names}, which stays in the account of \
         the tool holding it; `ae doctor` names every seat whose pane disagrees with its record.",
        target.pane, target.agent, recorded.binary, verb.past, verb.imperative
    ))
}

/// The BUSY refusals — a pane whose shell is not idle, in the two shapes that
/// are not the seat's own tool. A human's editor or a running script is not a
/// dead seat, and ae never clears a line it did not put there.
fn busy_refusal(
    probe: &ObservedPaneProbe,
    table: Option<&[procs::Proc]>,
    target: &Target,
    verb: Verb,
) -> Option<String> {
    let (agent, pane) = (&target.agent, &target.pane);
    let word = verb.imperative;
    if !crate::watchdog::command_is_shell(&probe.command) {
        return Some(format!(
            "Error: pane {pane} of '{agent}' is BUSY — '{}' holds its foreground, not a shell. Let it finish, then {word}.",
            probe.command
        ));
    }
    if table.is_some_and(|table| procs::has_any_descendant(table, probe.pid)) {
        return Some(format!(
            "Error: pane {pane} of '{agent}' is BUSY — a process runs under its shell. Let it finish, then {word}."
        ));
    }
    None
}

/// What the paste-and-observe half concluded.
pub(crate) enum Started {
    /// The seat's own tool is running. `resuming_seat` was read BEFORE the
    /// paste, because `_run` publishes the start marker pre-exec on a create
    /// and a later read would call a fresh seat a resumed one.
    Running { resuming_seat: bool },
    /// The line went in and the tool never appeared within the bound.
    NotSeen,
    /// Refused BEFORE the paste. The pane was never written to, the refusing
    /// site has already said why, and nothing past here may claim otherwise.
    NotPasted,
}

/// Clear the shell's input line, paste the launch line, and watch for the
/// seat's own tool. Runs UNDER the lock.
pub(crate) fn start(
    dir: &Path,
    target: &Target,
    proven: &Proven,
    now: Timestamp,
    verb: Verb,
    err: &mut impl Write,
) -> io::Result<Started> {
    // The launch-attempt stamp, before the write it is about, exactly as a
    // launch, a resume and a spawn owe it — a reboot's boot-time proof reads
    // this session as untouched since the boot without it. CHECKED.
    if let Err(why) = crate::store::open(dir).stamp_launch_attempt(now.epoch()) {
        writeln!(
            err,
            "Error: '{}' launch attempt could not be recorded ({why}) — nothing was {}.",
            target.agent, verb.past
        )?;
        return Ok(Started::NotPasted);
    }
    // THE CAPTURE FLOOR, by the same rule the launch's meta document applies:
    // a retained exact conversation keeps the floor it was born under, and a
    // seat whose id cannot be probed gets a fresh one BEFORE the tool starts.
    if proven.seat.tool.adapter().capture.is_needed()
        && !crate::launch::id_probeable(&proven.id_before)
    {
        let _ = crate::meta::rewrite(
            dir,
            &format!("capture_floor.{}", target.slot),
            Some(&now.epoch().to_string()),
        );
    }
    let resuming_seat =
        crate::lifecycle::path_exists(&crate::run::started_marker(dir, &target.slot));
    // A shell prompt is not a modelled composer: nothing here can be verified,
    // and a half-typed line the paste would CONCATENATE with the launch line
    // is the harm worth spending an unverifiable key on. `C-u` alone kills only
    // to the line start, so the cursor goes to the end first.
    for key in [crate::tmux::Key::LineEnd, crate::tmux::Key::ClearLine] {
        if !transport::send_key(&target.server, &target.pane, key) {
            writeln!(
                err,
                "Error: could not clear the shell input line of pane {} — nothing was pasted.",
                target.pane
            )?;
            return Ok(Started::NotPasted);
        }
    }
    // `pane_line`'s directory is the STATE dir and `_run` never chdirs, so the
    // seat's recorded working copy is restored here or a shell that wandered
    // would resume the agent somewhere else entirely.
    let Some(core) = crate::shape::resolved_exe() else {
        writeln!(
            err,
            "Error: the core could not name its own binary — nothing was {}.",
            verb.past
        )?;
        return Ok(Started::NotPasted);
    };
    let line = format!(
        "cd {} && {}",
        crate::launch::shell_quote(&proven.work_dir),
        crate::run::pane_line(
            &crate::run::pane_head(&core),
            dir,
            &target.slot,
            Some(proven.seat.command.as_str()),
        )
    );
    // Fire and forget, as a launch does: the reader IS a shell, and the tool
    // observation below is the truth about whether it took.
    let _ = deliver::submit_shell_text(&target.server, &target.pane, &line);
    for poll in 0..IDENTITY_POLLS {
        std::thread::sleep(IDENTITY_POLL);
        if observe_identity(target, &proven.agent_bin, poll % WALK_EVERY == 0) {
            // The POST-EXEC lifecycle stamp, and only once the exec is proven:
            // writing it for a tool that never started would date a launch that
            // did not happen.
            if proven.seat.tool.adapter().capture.is_needed() {
                let _ = crate::meta::rewrite(
                    dir,
                    &format!("launch_time.{}", target.slot),
                    Some(&Timestamp::now().epoch().to_string()),
                );
            }
            return Ok(Started::Running { resuming_seat });
        }
    }
    Ok(Started::NotSeen)
}

/// One identity observation: the pane's foreground always, the process walk
/// only when the caller is spending a snapshot on this round.
pub(crate) fn observe_identity(target: &Target, agent_bin: &str, walk_now: bool) -> bool {
    let Some(probe) = transport::observe_pane_probe(&target.server, &target.pane) else {
        return false;
    };
    let walk = match (walk_now, probe.pid) {
        (true, Some(pid)) => procs::descendancy(procs::snapshot().as_deref(), pid, agent_bin),
        _ => Descendancy::Unknown,
    };
    identity_proven(&probe.command, agent_bin, walk)
}

/// What a start that stopped at the account-consent dialog says, in its report,
/// its journal record and the overviews.
pub(crate) use crate::watchdog::CONSENT_STOP;

/// What a start whose pane no read could capture says, in its report and its
/// journal record. It names no dialog, because ae saw none.
pub(crate) const UNVERIFIED_START: &str = "unverified start";

/// Whether `text` reports a start ae made and then held for the human: at the
/// account-consent dialog, or unverified.
pub(crate) fn names_held_start(text: &str) -> bool {
    text.contains(CONSENT_STOP) || text.contains(UNVERIFIED_START)
}

/// Rounds of the read a started seat gets for the account-consent dialog. A
/// pane that draws the same idle frame on two reads in a row, or any other human
/// prompt, ends it early; Claude 2.1.354 drew the dialog before its first
/// composer in every capture, and 2.1.358 half a second after the start of a
/// conversation of 50 MB. The rest is for a machine under load.
const CONSENT_READS: u32 = 20;
/// Looks at what an idle tool opened, after [`consent_drawn`] waited for it.
const OPENED_READS: u32 = 8;
const CONSENT_POLL: Duration = Duration::from_millis(250);

/// Whether the just-started seat in `target` drew the account-consent dialog:
/// the bounded read after a move ae made, before any turn is delivered. Only
/// Claude draws the dialog; a steady idle frame — the same capture, read by
/// the frame grammar as waiting at an empty input box, on two reads in a row —
/// ends the read early. `None` when every read failed to capture the pane, so
/// ae never saw the start.
pub(crate) fn consent_drawn(target: &Target, tool: crate::tool::ToolKind) -> Option<bool> {
    if !crate::watchdog::draws_account_prompt(tool) || !deliver::prompt_row(Some(tool)) {
        return Some(false);
    }
    let input = tool.adapter().input;
    let mut composer: Option<String> = None;
    let mut captured = false;
    for round in 0..CONSENT_READS {
        let (capture, read) =
            deliver::prompt_hold(&target.server, &target.pane, input.model, Some(tool));
        if let deliver::PromptRead::Drawn(prompt) = read {
            return Some(prompt.kind == crate::watchdog::DialogKind::AccountSession);
        }
        captured |= capture.is_some();
        let drawn = capture.filter(|frame| {
            crate::harness_state::classify(&deliver::printed_rows(frame), tool)
                == crate::harness_state::HarnessState::Idle
        });
        if drawn.is_some() && drawn == composer {
            return Some(false);
        }
        composer = drawn;
        if round + 1 < CONSENT_READS {
            std::thread::sleep(CONSENT_POLL);
        }
    }
    captured.then_some(false)
}

/// What the just-started tool opened instead of or as `expected`, once it is
/// idle; `None` for a tool that keeps no record of its running process.
pub(crate) fn opened(
    dir: &Path,
    target: &Target,
    tool: crate::tool::ToolKind,
    expected: Option<&str>,
) -> Option<Opened> {
    let expected = expected.filter(|_| crate::watchdog::draws_account_prompt(tool))?;
    let model = tool.adapter().input.model;
    let mut last = Opened::Unchecked;
    for round in 0..OPENED_READS {
        if round > 0 {
            std::thread::sleep(CONSENT_POLL);
        }
        let (capture, read) = deliver::prompt_hold(&target.server, &target.pane, model, Some(tool));
        let idle = |frame: &String| {
            crate::harness_state::classify(&deliver::printed_rows(frame), tool)
                == crate::harness_state::HarnessState::Idle
        };
        if matches!(read, deliver::PromptRead::Drawn(_)) || !capture.as_ref().is_some_and(idle) {
            continue;
        }
        last =
            crate::forkid::opened_in(dir, &target.server, (&target.pane, &target.slot), expected);
        if matches!(last, Opened::Expected | Opened::Copied(_)) {
            break;
        }
    }
    Some(last)
}

/// `word`, what became of a conversation, with what ae saw the tool open.
pub(crate) fn spoken(word: &str, opened: Option<&Opened>) -> String {
    match opened {
        None | Some(Opened::Expected) => word.to_owned(),
        Some(Opened::Copied(id)) => format!("{word}, goes on as its copy {id}"),
        Some(Opened::Elsewhere(id)) => {
            format!("not resumed, works in conversation {id} and not in the one it was to resume")
        }
        Some(Opened::Unchecked) => {
            format!("{word}, ae could not check which conversation it opened")
        }
    }
}

/// The store a recorded `config_home.<slot>` row names, without its
/// `implicit:` grammar; empty when none is recorded.
pub(crate) fn recorded_store(row: &str) -> &str {
    row.strip_prefix("implicit:").unwrap_or(row)
}

/// The hold a start that stopped at the account-consent dialog reports: the
/// seat, the store it came from (the seat's records, never the dialog's text)
/// and the profile it runs now. No account identity.
pub(crate) fn consent_hold(target: &Target, from_store: &str, to: &str) -> String {
    let from = if from_store.is_empty() {
        "an unknown store"
    } else {
        from_store
    };
    format!(
        "{CONSENT_STOP}: {} (pane {}, slot {}) from {from} to {to}; answer it in pane {}, \
         or undo the move",
        target.agent, target.pane, target.slot, target.pane
    )
}

/// What the read after a start ae made concluded about the account-consent
/// dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Consent {
    /// No account-consent dialog was drawn.
    Clear,
    /// The dialog, or a start ae could not see, holds for the human: the
    /// report line.
    Held(String),
    /// The allow-listed copy answered it: the note the success line carries.
    Copied(String),
}

/// One GLOBAL `[clients]` row: its label, its tool and its canonical store,
/// `None` where ae cannot name one.
pub(crate) type GlobalClient = (String, crate::tool::ToolKind, Option<std::path::PathBuf>);

/// The global client of `tool` a recorded store row belongs to: the one
/// GLOBAL `[clients]` row, of any tool, whose store is the same canonical
/// path, and that row's tool is `tool`. A store no row declares, one two rows
/// share, or one another tool's row owns has no client. A project overlay
/// never takes part, so it cannot rebind an allowed name to another store.
pub(crate) fn global_client(
    clients: &[GlobalClient],
    row: &str,
    tool: crate::tool::ToolKind,
) -> Option<String> {
    let store = canonical(Path::new(recorded_store(row)))?;
    let mut owners = clients
        .iter()
        .filter(|(_, _, path)| path.as_ref() == Some(&store));
    let (label, owner, _) = owners.next()?;
    (owners.next().is_none() && *owner == tool).then(|| label.clone())
}

pub(crate) fn canonical(path: &Path) -> Option<std::path::PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    match crate::run::canonical_config_home(&crate::launch_cmd::Resolved::Path(path.to_path_buf()))
    {
        Ok(crate::launch_cmd::Resolved::Path(path)) => Some(path),
        _ => None,
    }
}

/// The source and target client names an allow-listed copy is between, or
/// why the dialog holds: the global allow-list must list two DIFFERENT global
/// clients, matched by the stores the seat's records name (the source before
/// the move, the target the successor runs under), never by the dialog.
fn copy_clients(
    dir: &Path,
    (from_row, to_row): (&str, &str),
    tool: crate::tool::ToolKind,
) -> (Option<String>, Result<(String, String), String>) {
    let global = crate::config::global_config_of(dir);
    let clients = global_clients(global.as_deref());
    let from = global_client(&clients, from_row, tool);
    let policy = crate::config::global_account_copy(global.as_deref());
    let decided = allowed(&policy, from.clone(), global_client(&clients, to_row, tool));
    (from, decided)
}

/// Every GLOBAL `[clients]` row.
pub(crate) fn global_clients(global: Option<&Path>) -> Vec<GlobalClient> {
    match crate::config::read_identity(global, None) {
        Ok(config) => client_stores(&config.clients),
        Err(_) => Vec::new(),
    }
}

/// Canonical stores for the global client rows from one config read.
pub(crate) fn client_stores(clients: &[(String, crate::config::Client)]) -> Vec<GlobalClient> {
    let home = crate::doors::home();
    clients
        .iter()
        .map(|(label, client)| {
            let store = crate::config::client_store(label, client, home.as_deref());
            let store = store.and_then(|store| canonical(&store));
            (label.clone(), client.tool, store)
        })
        .collect()
}

/// The allow-list's verdict on a source and a target client.
pub(crate) fn allowed(
    policy: &crate::config::AccountCopy,
    from: Option<String>,
    to: Option<String>,
) -> Result<(String, String), String> {
    if policy.listed.is_empty() {
        return Err("account_copy lists no client".to_owned());
    }
    let source = from.ok_or("the source client is unknown")?;
    let target = to.ok_or("the target client is unknown")?;
    if source == target {
        return Err(format!("the client stayed {source}"));
    }
    if !policy.lists(&source) || !policy.lists(&target) {
        return Err(format!(
            "account_copy does not list both {source} and {target}"
        ));
    }
    Ok((source, target))
}

/// The account-consent read after a start ae made, and the allow-listed copy
/// when the global policy names both clients: `from` is the profile and the
/// store row the seat recorded before the move, `to` the profile it runs now,
/// and `carried` the conversation the move carried and the launch generation
/// it minted, which the copy is bound to. A move that carried none (a
/// relaunch, or one that kept or seeded its conversation) never copies: its
/// dialog holds. A start no read could see holds too, before any key or turn.
pub(crate) fn after_start(
    dir: &Path,
    target: &Target,
    tool: crate::tool::ToolKind,
    (from_profile, from_row): (&str, &str),
    to: &str,
    actor: &str,
    carried: Option<(&str, &str)>,
) -> Consent {
    match consent_drawn(target, tool) {
        Some(true) => {}
        Some(false) => return Consent::Clear,
        None => {
            return Consent::Held(format!(
                "{UNVERIFIED_START}: {} (pane {}, slot {}); ae could not read the pane after \
                 the start and sent it nothing more; look at pane {}",
                target.agent, target.pane, target.slot, target.pane
            ));
        }
    }
    let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    let row = |key: &str| crate::lifecycle::meta_value(&bytes, &format!("{key}.{}", target.slot));
    let to_row = row("config_home");
    let (source, decided) = copy_clients(dir, (from_row, &to_row), tool);
    let store = recorded_store(from_row);
    let from = match (&source, store.is_empty()) {
        (Some(label), false) => format!("{from_profile} (client {label}, store {store})"),
        (Some(label), true) => format!("{from_profile} (client {label})"),
        (None, false) => format!("{from_profile} (an unknown client, store {store})"),
        (None, true) => format!("{from_profile} (an unknown client)"),
    };
    let hold = |why: Option<&str>| {
        let line = consent_hold(target, &from, to);
        Consent::Held(match why {
            Some(why) => format!("{line} ({why})"),
            None => line,
        })
    };
    let Ok((source, destination)) = decided else {
        return hold(None);
    };
    let Some((conversation, launch)) = carried else {
        return hold(Some("this move carried no conversation to copy"));
    };
    let binary = row("agent_bin");
    let session = crate::meta::first_value(&bytes, "session")
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .or_else(|| {
            dir.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let seat = crate::deliver::trust::CopySeat {
        dir,
        server: &target.server,
        session: &session,
        conversation,
        launch,
        store: &to_row,
        pane: &target.pane,
        agent: &target.agent,
        slot: &target.slot,
        tool: &binary,
        actor,
        from: &source,
        to: &destination,
    };
    let automatic = actor == crate::watchdog::WATCHDOG_ACTOR
        && target.slot == crate::watchdog::MAIN_SLOT
        && crate::meta::meta_agent_role(&bytes) != crate::meta::MetaAgentRole::Absent
        && !crate::meta::requested_continuation(&bytes, launch);
    match deliver::trust::answer_copy(&seat, &|_| copy_allowed(&seat, from_row, automatic)) {
        crate::deliver::trust::CopyAnswer::Copied => {
            Consent::Copied(format!(", conversation copied ({source} -> {destination})"))
        }
        crate::deliver::trust::CopyAnswer::Held(why)
        | crate::deliver::trust::CopyAnswer::Failed(why) => hold(Some(&why)),
    }
}

/// Re-resolve both stores against the global file before the reservation
/// and each key. Both the initial check and a late watchdog answer of an
/// automatic main move also need the same unclaimed continuation.
fn copy_allowed(seat: &deliver::trust::CopySeat<'_>, from: &str, automatic: bool) -> bool {
    let tool = crate::tool::ToolKind::from_binary_name(seat.tool);
    if automatic {
        let global = crate::config::global_config_of(seat.dir);
        let Ok(bytes) = crate::meta::read_bytes(seat.dir) else {
            return false;
        };
        let Some((owed, Some(copy))) = crate::meta::continuation_record(&bytes) else {
            return false;
        };
        if !crate::config::global_auto_trust(global.as_deref()).answers()
            || crate::meta::requested_continuation(&bytes, seat.launch)
            || owed.phase != crate::meta::ContinuationPhase::Owed
            || owed.launch != seat.launch
            || recorded_store(&copy.from) != recorded_store(from)
            || copy.to != seat.store
            || copy.conversation != seat.conversation
        {
            return false;
        }
    }
    copy_clients(seat.dir, (from, seat.store), tool)
        .1
        .is_ok_and(|(source, target)| source == seat.from && target == seat.to)
}

/// What the watchdog may do with the continuation after a carried move.
pub(crate) enum CarriedTurn {
    Ready,
    /// The live fork is proven. Its move may still need a completion record.
    Copied,
    Wait,
    Held(&'static str),
}

/// A reservation spends the answer for this move even if the tool restarts.
/// Only one result for the reservation's start, slot and pane ends the
/// attempt. The live tool can have a new pid by the time it proves the fork. A
/// failed result permits a later fork proof, never another answer. A bare
/// reservation has no such result and cannot release the turn.
/// A key or failure without a reservation is also a reason to hold.
fn copy_spent(
    events: &[crate::events::Event],
    seat: &crate::autotrust::Seat<'_>,
    launch: &str,
) -> Result<bool, &'static str> {
    use deliver::trust::{COPY_DONE, COPY_FAILED, COPY_KEY, COPY_RESERVED};
    const UNPROVED: &str = "the account copy was reserved but its result is unproven";
    let prefix = format!("{}:{launch}:", seat.slot);
    let mut reserved = None;
    let mut ended = false;
    for event in events.iter().filter(|event| {
        matches!(
            event.action.as_str(),
            COPY_RESERVED | COPY_KEY | COPY_FAILED | COPY_DONE
        ) && event
            .reference
            .as_deref()
            .is_some_and(|id| id.starts_with(&prefix))
    }) {
        let start = event.reference.as_deref().ok_or(UNPROVED)?;
        if event.actor != crate::watchdog::WATCHDOG_ACTOR
            || reserved.is_some_and(|original| original != start)
            || event.target_slot.value() != Some(seat.slot)
            || event.target_pane.as_deref() != Some(seat.pane)
            || ended
        {
            return Err(UNPROVED);
        }
        match event.action.as_str() {
            COPY_RESERVED if reserved.is_none() => {
                let pid = start.strip_prefix(&prefix).ok_or(UNPROVED)?;
                if !pid
                    .parse::<u32>()
                    .is_ok_and(|id| id > 0 && id.to_string() == pid)
                {
                    return Err(UNPROVED);
                }
                reserved = Some(start);
            }
            COPY_KEY if reserved.is_some() => {}
            COPY_DONE | COPY_FAILED if reserved.is_some() => ended = true,
            _ => return Err(UNPROVED),
        }
    }
    if reserved.is_some() && !ended {
        return Err(UNPROVED);
    }
    Ok(ended)
}

/// The launch row, never the current profile, supplies the source of a late
/// answer. Re-read it with the policy even between two steps of the dialog.
fn late_copy(
    seat: &crate::autotrust::Seat<'_>,
    agent: &str,
    owed: &crate::meta::ReseatContinuation,
    copy: &crate::meta::ContinuationCopy,
    start: &str,
) {
    let tool = crate::tool::ToolKind::from_binary_name(seat.tool);
    let (_, Ok((from, to))) = copy_clients(seat.dir, (&copy.from, &copy.to), tool) else {
        return;
    };
    let target = deliver::trust::CopySeat {
        dir: seat.dir,
        server: seat.server,
        session: seat.session,
        pane: seat.pane,
        agent,
        slot: seat.slot,
        tool: seat.tool,
        actor: crate::watchdog::WATCHDOG_ACTOR,
        from: &from,
        to: &to,
        conversation: &copy.conversation,
        launch: &owed.launch,
        store: &copy.to,
    };
    let authorized = |episode: &str| episode == start && copy_allowed(&target, &copy.from, true);
    if authorized(start) {
        // Even success owes a fresh cycle: the next frame may be trust.
        // A spent answer is reconciled from the journal, also after a crash.
        let _ = deliver::trust::answer_copy(&target, &authorized);
    }
}

/// The caller holds the pane lock. Prove a copy without answering a dialog
/// or requiring a free composer. A bare reservation still proves nothing.
pub(crate) fn proven_copy(
    seat: &crate::autotrust::Seat<'_>,
    owed: &crate::meta::ReseatContinuation,
    events: &[crate::events::Event],
) -> Option<crate::meta::ContinuationCopy> {
    let bytes = crate::meta::read_bytes(seat.dir).ok()?;
    let (row, binding) = crate::meta::continuation_record(&bytes)?;
    let copy = binding?;
    if row != *owed
        || crate::meta::requested_continuation(&bytes, &owed.launch)
        || crate::meta::sole_value(&bytes, "config_home.main") != Some(copy.to.as_bytes())
    {
        return None;
    }
    copy_spent(events, seat, &owed.launch).ok()?;
    let at = (seat.pane, seat.slot);
    let opened = crate::forkid::opened_in(seat.dir, seat.server, at, &copy.conversation);
    matches!(opened, Opened::Copied(_)).then_some(copy)
}

/// Reconcile a carried launch before its owed turn. A missing `frame` means
/// the cycle saw an account question and cannot send a turn. The send-lock keeps a
/// copy still answering from looking like a crash. Drop it before calling
/// the answerer, which takes that lock and reserves under the journal lock.
pub(crate) fn carried_turn(
    seat: &crate::autotrust::Seat<'_>,
    agent: &str,
    owed: &crate::meta::ReseatContinuation,
    start: Option<&str>,
    frame: Option<crate::harness_state::HarnessState>,
    events: &[crate::events::Event],
    after_notice: bool,
) -> CarriedTurn {
    use CarriedTurn::{Held, Ready, Wait};
    let Ok(bytes) = crate::meta::read_bytes(seat.dir) else {
        return Wait;
    };
    let Some((_, binding)) =
        crate::meta::continuation_record(&bytes).filter(|(row, _)| row == owed)
    else {
        return Wait;
    };
    let at = (seat.pane, seat.slot);
    let Some(copy) = binding else {
        // A legacy row can still deliver its ordinary turn, never a copy.
        match copy_spent(events, seat, &owed.launch) {
            Ok(false) if !after_notice && frame.is_some() => {}
            Ok(false) => return Wait,
            Ok(true) => return Held("the recorded copy has no original conversation to check"),
            Err(reason) => return Held(reason),
        }
        if let Some(recorded) = crate::meta::sole_value(&bytes, "harness_session.main")
            .and_then(|id| std::str::from_utf8(id).ok())
            && let Opened::Elsewhere(_) =
                crate::forkid::opened_in(seat.dir, seat.server, at, recorded)
        {
            return Held("the tool opened a different conversation");
        }
        return Ready;
    };
    let Some(lock) = deliver::lock_target(seat.dir, seat.pane, Duration::ZERO) else {
        return Wait;
    };
    let journal = crate::store::open(seat.dir).events_source().complete();
    let Ok(records) = crate::autotrust::ledger(journal) else {
        return Held("the account copy journal cannot be read");
    };
    let spent = match copy_spent(&records, seat, &owed.launch) {
        Ok(false) if after_notice => return Wait,
        Ok(done) => done,
        Err(reason) => return Held(reason),
    };
    if crate::meta::sole_value(&bytes, "config_home.main") != Some(copy.to.as_bytes()) {
        return Held("the destination store changed");
    }
    let Some(frame) = frame else {
        drop(lock);
        if spent {
            return Held("the account copy still needs confirmation");
        }
        if let Some(start) = start {
            late_copy(seat, agent, owed, &copy, start);
        }
        return Wait;
    };
    if frame != crate::harness_state::HarnessState::Idle {
        return Wait;
    }
    let opened = crate::forkid::opened_in(seat.dir, seat.server, at, &copy.conversation);
    match (spent, opened) {
        (_, Opened::Copied(_)) => CarriedTurn::Copied,
        (false, Opened::Expected) => Ready,
        (_, Opened::Elsewhere(_)) => Held("the tool opened a different conversation"),
        (true, _) => Held("the tool cannot prove the recorded copy"),
        (false, Opened::Unchecked) => {
            if crate::meta::sole_value(&bytes, "harness_session.main")
                == Some(copy.conversation.as_bytes())
            {
                Ready
            } else {
                Held("the recorded conversation changed")
            }
        }
    }
}

/// Everything past the lock: the launch turn, the conversation the seat came
/// back on, the post-launch capture, and the last word.
fn finish(
    dir: &Path,
    target: &Target,
    proven: &Proven,
    (resuming_seat, held): (bool, &(Option<String>, String)),
    actor: Actor<'_>,
    progress: &mut SeatWait<'_>,
    (out, err): (&mut impl Write, &mut impl Write),
) -> io::Result<u8> {
    let tool = proven.seat.tool;
    // The account-consent dialog ae's own restart drew holds for the human
    // BEFORE any turn: no byte reaches the dialog, and the seat stays up.
    let consent = {
        let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
        let row =
            |key: &str| crate::lifecycle::meta_value(&bytes, &format!("{key}.{}", target.slot));
        let who = if actor.caller.is_empty() {
            "human"
        } else {
            actor.caller
        };
        let profile = row("profile");
        after_start(
            dir,
            target,
            tool,
            (&profile, &row("config_home")),
            &profile,
            who,
            None,
        )
    };
    if let Consent::Held(line) = &consent {
        record(dir, actor, target, line);
        writeln!(err, "{line}")?;
        return Ok(crate::orchestrator_autostart::NEEDS_HUMAN);
    }
    // Asked before any turn: a running turn shows no idle box.
    let before = proven.id_before.as_str();
    let expected = crate::launch::id_probeable(before).then_some(before);
    let opened = opened(dir, target, tool, expected);
    let seat = (&*proven.seat.session, &*target.slot, &*target.agent);
    let carried = (resuming_seat && tool.proves_instructions())
        .then(|| crate::session_launch::LaunchTurn::resumed(dir, seat, tool, held))
        .flatten();
    let turn = match &carried {
        None => None,
        Some(carried) => Some(progress.turn(|| {
            crate::session_launch::deliver_launch_turn(
                dir,
                &target.server,
                &target.slot,
                &target.pane,
                tool,
                &carried.text,
                crate::session_launch::OnHumanPrompt::FailFast,
                err,
            )
        })?),
    };
    if let Some((carried, outcome)) = carried.zip(turn) {
        carried.settle(dir, &target.slot, outcome);
    }
    // Re-read, because `_run` decided: a recorded id that failed its store
    // probe has been moved to the predecessor chain and the current row cleared.
    let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    let id_after =
        crate::lifecycle::meta_value(&bytes, &format!("harness_session.{}", target.slot));
    let copied = crate::forkid::copy_recorded(dir, &target.slot);
    let word = conversation_word(before, if copied { before } else { &id_after });
    let conversation = spoken(word, opened.filter(|_| word == "exact").as_ref());
    // Only a slot that reads `pending` NOW needs capturing: `_run`'s own
    // in-pane fallback may have cleared it after the pre-exec read.
    if tool.adapter().capture.is_needed() && id_after == crate::launch::PENDING {
        crate::session_launch::capture::start(
            dir,
            &[crate::session_launch::capture::Target {
                slot: target.slot.clone(),
                tool,
                pane: target.pane.clone(),
            }],
        );
    }
    // LAST: the tool may have died again while the turn was being delivered,
    // and exit 0 means the seat is up NOW.
    if !observe_identity(target, &proven.agent_bin, true) {
        record(dir, actor, target, "tool stopped after the relaunch");
        writeln!(
            err,
            "Error: '{}' started and is gone again (pane {}) — look at the pane.",
            target.agent, target.pane
        )?;
        return Ok(EXIT_FAILED);
    }
    let (ok, word) = turn.map_or((true, ""), turn_verdict);
    let turn_note = turn.map_or_else(String::new, |_| format!(", turn {word}"));
    let copied = match &consent {
        Consent::Copied(note) => note.as_str(),
        Consent::Clear | Consent::Held(_) => "",
    };
    let line = format!(
        "relaunched {} (pane {}, slot {}): {conversation}{turn_note}{copied}",
        target.agent, target.pane, target.slot
    );
    record(dir, actor, target, &line);
    if !ok {
        let advice = failed_turn_advice(turn);
        writeln!(err, "Error: {line} — {advice}.")?;
        return Ok(EXIT_FAILED);
    }
    writeln!(out, "{line}")?;
    // The brief belongs to the spawner (rule 9), and ae does not re-deliver it:
    // a seat that came back on a FRESH conversation has never seen it.
    if conversation == "fresh"
        && crate::lifecycle::path_exists(&crate::run::prompt_file(dir, &target.slot))
    {
        writeln!(out, "{}", lost_brief(&proven.seat.session, &target.agent))?;
    }
    Ok(0)
}

fn lost_brief(session: &str, agent: &str) -> String {
    let notice = "  conversation gone — brief NOT re-delivered, its spawner re-sends it";
    if let Some(command) = crate::conversation::seat_brief(session, agent) {
        format!("{notice} — recover state with: {command}")
    } else {
        notice.to_owned()
    }
}

/// One `relaunch` record for every attempt that REACHED the pane — the seat's
/// history is the only place a later reader can see that its conversation was
/// restarted, and the only place that must not claim a paste that never was.
fn record(dir: &Path, actor: Actor<'_>, target: &Target, summary: &str) {
    let _ = crate::store::open(dir).append_event(&tracked::event_line(&EventFields {
        ts: actor.now,
        actor: if actor.caller.is_empty() {
            "human"
        } else {
            actor.caller
        },
        action: RELAUNCH_ACTION,
        target: &target.agent,
        reference: "",
        actor_slot: "",
        actor_session: "",
        target_slot: &target.slot,
        target_session: "",
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: &target.pane,
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary,
        body_file: "",
    }));
}

#[cfg(test)]
mod tests {
    use super::{
        Descendancy, OBSCURED_GAP, TurnOutcome, conversation_word, identity_proven, turn_verdict,
        unproven_gap, walk_gap,
    };

    #[test]
    fn the_seats_own_tool_is_proven_by_the_foreground_or_by_the_walk_and_by_nothing_else() {
        // The launcher case: a tool behind node/bun keeps its launcher in the
        // foreground, and only the walk finds it.
        assert!(identity_proven("node", "claude", Descendancy::Present));
        // The plain case: the tool IS the foreground.
        assert!(identity_proven("claude", "claude", Descendancy::Absent));
        assert!(
            identity_proven("/opt/tools/claude", "claude", Descendancy::Unknown),
            "the foreground is compared by BASENAME, as the recorded binary is"
        );
        // THE MUTATION THIS PIN EXISTS FOR. `_run` is the core composing the
        // seat's command: a real process, not a shell, and not a started agent.
        // A check that asked only "is something alive here" would pass it.
        assert!(
            !identity_proven("ae", "claude", Descendancy::Absent),
            "the core in the foreground is NOT the seat's tool"
        );
        assert!(
            !identity_proven("sh", "claude", Descendancy::Absent),
            "a bare shell is not a started agent"
        );
        assert!(
            !identity_proven("claude", "", Descendancy::Present),
            "with no recorded binary there is no identity to prove"
        );
        assert!(
            !identity_proven("node", "claude", Descendancy::Unknown),
            "an unreadable process table proves nothing"
        );
    }

    #[test]
    fn only_a_turn_that_never_landed_fails_the_relaunch_and_each_prints_its_own_word() {
        assert_eq!(turn_verdict(TurnOutcome::Submitted), (true, "submitted"));
        // THE MUTATION THIS PIN EXISTS FOR: an unproven submit must not be
        // reported as a proven one. It is exit 0 — the turn was pasted and
        // Enter pressed — but the WORD is never "submitted".
        assert_eq!(
            turn_verdict(TurnOutcome::Unconfirmed),
            (true, "unconfirmed")
        );
        assert_eq!(
            turn_verdict(TurnOutcome::Undelivered),
            (false, "undelivered")
        );
        assert_eq!(turn_verdict(TurnOutcome::Blocked), (false, "blocked"));
    }

    #[test]
    fn the_conversation_is_exact_only_when_a_probeable_id_survived_the_run() {
        assert_eq!(conversation_word("abc-123", "abc-123"), "exact");
        assert_eq!(
            conversation_word("abc-123", "pending"),
            "fresh",
            "a recorded id that failed its store probe took the fallback"
        );
        assert_eq!(conversation_word("abc-123", "def-456"), "fresh");
        assert_eq!(
            conversation_word("pending", "pending"),
            "fresh",
            "an id that was never probeable cannot have been resumed exactly"
        );
        assert_eq!(conversation_word("", ""), "fresh");
    }

    #[test]
    fn an_unproven_seat_is_told_which_gap_left_it_unproven() {
        assert_eq!(
            unproven_gap(None, "claude", true),
            "tmux reported no pid for the pane"
        );
        assert_eq!(
            unproven_gap(Some(7), "claude", false),
            "the process table could not be read"
        );
        assert!(
            unproven_gap(Some(7), "bash", true).contains("'bash'"),
            "the gap NAMES the recorded tool it could not tell from a shell"
        );
        assert_eq!(
            walk_gap(Some(7), "claude", true, Descendancy::Obscured),
            OBSCURED_GAP,
            "a foreground the table hides is named as such"
        );
        for walk in [
            Descendancy::Absent,
            Descendancy::Present,
            Descendancy::Unknown,
        ] {
            assert_eq!(
                walk_gap(Some(7), "claude", false, walk),
                unproven_gap(Some(7), "claude", false),
                "{walk:?}"
            );
        }
    }

    #[test]
    fn a_pane_running_another_harness_is_refused_by_name_and_never_as_busy() {
        use super::{RELAUNCH_VERB, RESEAT_VERB, Recorded, Target, mismatch_refusal};
        use crate::procs::Observed;
        use crate::tool::ToolKind;
        let target = Target {
            agent: "colead".to_owned(),
            slot: "main".to_owned(),
            pane: "%68".to_owned(),
            server: crate::inventory::ServerId::Ambient,
        };
        let codex = Recorded {
            binary: "codex",
            profile: "opus5x",
        };
        let claude = Observed::Harness(vec![ToolKind::Claude]);
        // THE INCIDENT, byte for byte where it matters.
        let line =
            mismatch_refusal(&claude, "2.1.274", &codex, &target, RESEAT_VERB).unwrap_or_default();
        for part in [
            "Error: pane %68 of 'colead' runs claude ('2.1.274' holds its foreground)",
            "but its records say codex (profile 'opus5x')",
            "so it did not stop claude and nothing was reseated",
            "Quit claude in that pane until its shell is back, then re-run the reseat",
            "it does not bring along any conversation held by claude, which stays in the account of the tool holding it",
            "ae doctor",
        ] {
            assert!(line.contains(part), "{part:?} missing: {line}");
        }
        assert!(!line.contains("Let it finish"), "{line}");
        // A foreground that already IS the tool's name is not repeated, a seat
        // with no profile says so, and the verb is the caller's.
        let bare = Recorded {
            binary: "codex",
            profile: "",
        };
        let two = Observed::Harness(vec![ToolKind::Claude, ToolKind::Gemini]);
        let line =
            mismatch_refusal(&two, "claude", &bare, &target, RELAUNCH_VERB).unwrap_or_default();
        for part in [
            "runs claude and gemini, but its records say codex (no profile)",
            "nothing was relaunched",
            "re-run the relaunch — it does not bring along any conversation held by claude and gemini, which stays in the account of the tool holding it",
        ] {
            assert!(line.contains(part), "{part:?} missing: {line}");
        }
        // Every other reading is someone else's refusal to make.
        let own = Recorded {
            binary: "claude",
            profile: "fable",
        };
        assert_eq!(
            mismatch_refusal(&claude, "2.1.280", &own, &target, RESEAT_VERB),
            None,
            "the recorded tool among them is the running refusal's, not this one"
        );
        for other in [
            Observed::Shell,
            Observed::Unknown,
            Observed::Unrecognised("vim".to_owned()),
        ] {
            assert_eq!(
                mismatch_refusal(&other, "vim", &codex, &target, RESEAT_VERB),
                None,
                "{other:?}"
            );
        }
    }
}
