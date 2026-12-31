//! What the watchdog PANE does around the core daemon child.
//!
//! The pane execs `ae-core _watchdog-run`, so everything the pane owns AROUND
//! that child lives here — otherwise a session whose pane runs only the core
//! silently loses it. Five duties:
//!
//! * publish its pid ATOMICALLY, so a serialized starter can never read a
//!   half-written pidfile and spawn a duplicate;
//! * print the pane's banner;
//! * keep `@ae_branch_status` / `@ae_branch_name` fresh every cycle — a git
//!   read the daemon loop does not own;
//! * tick the two deferred concerns: pending tool-session-id recovery and the
//!   Telegram bridge revive. The recovery is IN-PROCESS — [`recover`] takes one
//!   look per pending seat through the core's own capture — and only the bridge
//!   revive runs a binary;
//! * on the lifecycle edges, reap a pre-rename (`_shepherd` / `_loop`) watchdog
//!   through an OWNERSHIP-CHECKED kill.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::inventory::ServerId;
use crate::tmux::{self, OptionScope};
use crate::transport;

/// The DISPLAY branch segment the status bar renders — `' <branch><dirty>'`,
/// trimmed.
pub const BRANCH_STATUS_OPTION: &str = "@ae_branch_status";

/// The display trim for a branch name.
pub const BRANCH_DISPLAY_MAX: usize = 24;

/// The pre-rename watchdog names a session can still carry, newest first.
pub const LEGACY_WATCHDOG_NAMES: [&str; 2] = ["shepherd", "loop"];

/// The daemon's pidfile, relative to the session's meta dir.
const PIDFILE_NAME: &str = ".watchdog.pid";

/// Flatten and trim `text` to `max` display characters.
#[must_use]
pub fn trim_display(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    if flat.chars().count() <= max {
        return flat;
    }
    let kept: String = flat.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}~")
}

/// The two branch facts the status segment publishes, from ONE git reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchReading {
    /// The FULL, untrimmed branch (or short sha on a detached HEAD), with no
    /// dirty marker — `@ae_branch_name`, the machine value `ae list --json`
    /// reads back.
    pub full: String,
    /// `' <branch><dirty>'` — the display segment, trimmed to
    /// [`BRANCH_DISPLAY_MAX`] and suffixed `*` when the work tree has tracked
    /// modifications.
    pub display: String,
}

/// Read the work tree's branch, or `None` when there is nothing to publish.
#[must_use]
pub fn branch_reading(work_dir: Option<&str>) -> Option<BranchReading> {
    let work_dir = work_dir.filter(|dir| !dir.is_empty())?;
    let full = crate::git::branch_head(work_dir.as_bytes())?;
    let branch = trim_display(&full, BRANCH_DISPLAY_MAX);
    if branch.is_empty() {
        return None;
    }
    let dirty = if crate::git::work_tree_dirty(work_dir.as_bytes()) {
        "*"
    } else {
        ""
    };
    Some(BranchReading {
        full,
        display: format!(" {branch}{dirty}"),
    })
}

/// Publish (or retract) the two branch options on `session_id`.
pub fn publish_branch(server: &ServerId, session_id: &str, reading: Option<&BranchReading>) {
    let _ = transport::publish_cycle(
        server,
        &tmux::CycleBatch {
            session: session_id.to_owned(),
            channel: None,
            ops: branch_ops(session_id, reading),
        },
    );
}

/// The two branch operations on `session_id`: both values, or the full name
/// unset and the status segment blanked. The verdict cycle sends them in its
/// own batch; [`publish_branch`] sends them alone.
#[must_use]
pub(crate) fn branch_ops(session_id: &str, reading: Option<&BranchReading>) -> Vec<tmux::CycleOp> {
    let set = |name: &str, value: &str| {
        tmux::CycleOp::Set(tmux::OptionWrite::new(
            OptionScope::Session,
            session_id,
            name,
            value,
        ))
    };
    match reading {
        Some(reading) => vec![
            set(tmux::BRANCH_OPTION, &reading.full),
            set(BRANCH_STATUS_OPTION, &reading.display),
        ],
        None => vec![
            tmux::CycleOp::Unset {
                scope: OptionScope::Session,
                target: session_id.to_owned(),
                name: tmux::BRANCH_OPTION.to_owned(),
            },
            set(BRANCH_STATUS_OPTION, ""),
        ],
    }
}

/// Retract both branch options — the exit half of
/// `_watchdog_clear_bar_options`, which unsets rather than blanking so the bar
/// falls back cleanly.
#[must_use]
pub fn clear_branch(server: &ServerId, session_id: &str) -> bool {
    let mut ok = true;
    for name in [BRANCH_STATUS_OPTION, tmux::BRANCH_OPTION] {
        ok &= transport::clear_option(server, OptionScope::Session, session_id, name);
    }
    ok
}

/// What a pane says about itself when asked who owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneOwner {
    /// `#{session_name}` — empty is IMPOSSIBLE here, because an empty reading
    /// is [`interpret_pane_owner`]'s refusal.
    pub session: String,
    /// `@ae_agent`, empty when the pane carries no stamp.
    pub agent: String,
}

/// `display-message -p -t <pane> '#{session_name} | #{@ae_agent}'`.
#[must_use]
pub fn pane_owner_args(server: &ServerId, pane: &str) -> Vec<String> {
    let mut args = tmux::server_args(server);
    args.extend(
        [
            "display-message",
            "-p",
            "-t",
            pane,
            "#{session_name} | #{@ae_agent}",
        ]
        .map(ToOwned::to_owned),
    );
    args
}

/// What a completed ownership probe means.
///
/// The line splits at its LAST separator. No agent name ae stamps holds one,
/// but a session name can: a foreign session on the same server, or a retained
/// pre-grammar name. Split at the first, `ae1 | x` would read as session `ae1`.
#[must_use]
pub fn interpret_pane_owner(succeeded: bool, stdout: &str) -> Option<PaneOwner> {
    if !succeeded {
        return None;
    }
    let line = stdout.lines().next().unwrap_or_default();
    // With no separator, BOTH halves are the whole string: such a reading is
    // kept faithfully rather than reinterpreted here.
    let (session, agent) = line
        .rsplit_once(tmux::FIELD_SEPARATOR)
        .unwrap_or((line, line));
    if session.is_empty() {
        return None;
    }
    Some(PaneOwner {
        session: session.to_owned(),
        agent: agent.to_owned(),
    })
}

/// `kill-pane -t <pane>`.
#[must_use]
pub fn kill_pane_args(server: &ServerId, pane: &str) -> Vec<String> {
    let mut args = tmux::server_args(server);
    args.extend(["kill-pane", "-t", pane].map(ToOwned::to_owned));
    args
}

/// What [`kill_owned_pane`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KillOutcome {
    /// Nothing to do: an empty pane id.
    Nothing,
    /// The probe named no owner.
    Unreadable,
    /// The pane belongs to a different session.
    WrongSession(String),
    /// The pane carries a different `@ae_agent` stamp.
    WrongAgent(String),
    /// `kill-pane` failed after a positive probe, and the pane could not be
    /// proven gone; carries the short reason. A refusal, never success.
    KillFailed(String),
    /// A positive match on every fact the caller named, and the pane is gone:
    /// `kill-pane` succeeded, or it failed and a re-enumeration proved the
    /// pane absent.
    Killed,
}

/// The refusal's short why-phrase, or `None` when there was no refusal.
///
/// Every lifecycle caller folds its message through this one function, so a
/// refused kill reads the same everywhere it is reported.
#[must_use]
pub fn refusal_short(
    outcome: &KillOutcome,
    want_session: &str,
    want_agent: Option<&str>,
) -> Option<String> {
    match outcome {
        KillOutcome::Nothing | KillOutcome::Killed => None,
        KillOutcome::Unreadable => Some("its owner could not be read".to_owned()),
        KillOutcome::WrongSession(have) => {
            let wanted = if want_session.is_empty() {
                "<unknown>"
            } else {
                want_session
            };
            Some(format!("it belongs to session '{have}', not '{wanted}'"))
        }
        KillOutcome::WrongAgent(have) => {
            let stamped = if have.is_empty() { "<unstamped>" } else { have };
            let wanted = want_agent.unwrap_or_default();
            Some(format!("it is stamped '{stamped}', not '{wanted}'"))
        }
        KillOutcome::KillFailed(why) => Some(format!("kill-pane failed and {why}")),
    }
}

/// What a failed `kill-pane` means, from a fresh enumeration of the session.
///
/// Pure: the listing is the caller's reading, so each arm pins without tmux.
/// Absence is positive (the same reading `stamped_pane` trusts); a listing
/// that still holds the pane, or no listing at all, is a refusal.
#[must_use]
pub fn after_failed_kill(
    listing: Option<&[crate::tmux::ObservedAgent]>,
    pane: &str,
) -> KillOutcome {
    match listing {
        Some(rows) if !rows.iter().any(|row| row.pane == pane) => KillOutcome::Killed,
        Some(_) => KillOutcome::KillFailed("the pane is still listed".to_owned()),
        None => KillOutcome::KillFailed("its session could not be enumerated".to_owned()),
    }
}

/// Kill `pane` ONLY if it is still the pane the caller means.
///
/// # Errors
///
/// Only writing the refusal diagnostic to `err`.
pub fn kill_owned_pane(
    server: &ServerId,
    pane: &str,
    want_session: &str,
    want_agent: Option<&str>,
    err: &mut impl Write,
) -> crate::error::Result<KillOutcome> {
    kill_matching(server, pane, want_session, want_agent, false, err)
}

/// [`kill_owned_pane`] for the pane the caller just CREATED, whose `@ae_agent`
/// stamp may have failed: an EMPTY stamp passes beside `want_agent`, and
/// every other reading refuses exactly as there.
///
/// # Errors
///
/// Only writing the refusal diagnostic to `err`.
pub fn kill_created_pane(
    server: &ServerId,
    pane: &str,
    want_session: &str,
    want_agent: &str,
    err: &mut impl Write,
) -> crate::error::Result<KillOutcome> {
    kill_matching(server, pane, want_session, Some(want_agent), true, err)
}

/// The one ownership-checked kill both entries share.
fn kill_matching(
    server: &ServerId,
    pane: &str,
    want_session: &str,
    want_agent: Option<&str>,
    unstamped_ok: bool,
    err: &mut impl Write,
) -> crate::error::Result<KillOutcome> {
    if pane.is_empty() {
        return Ok(KillOutcome::Nothing);
    }
    let Some(have) = transport::observe_pane_owner(server, pane) else {
        writeln!(
            err,
            "ae: refusing to kill pane {pane}: its owner could not be read (the pane is gone \
             or its server did not answer).",
        )?;
        return Ok(KillOutcome::Unreadable);
    };
    if want_session.is_empty() || have.session != want_session {
        let outcome = KillOutcome::WrongSession(have.session);
        if let Some(short) = refusal_short(&outcome, want_session, want_agent) {
            writeln!(
                err,
                "ae: refusing to kill pane {pane}: {short} (stale pane id)."
            )?;
        }
        return Ok(outcome);
    }
    if let Some(want_agent) = want_agent.filter(|name| !name.is_empty())
        && have.agent != want_agent
        && !(unstamped_ok && have.agent.is_empty())
    {
        let outcome = KillOutcome::WrongAgent(have.agent);
        if let Some(short) = refusal_short(&outcome, want_session, Some(want_agent)) {
            writeln!(
                err,
                "ae: refusing to kill pane {pane}: {short} (stale pane id)."
            )?;
        }
        return Ok(outcome);
    }
    if transport::kill_pane(server, pane) {
        return Ok(KillOutcome::Killed);
    }
    // Measured on tmux 3.7b: `kill-pane` answers rc 1 with "can't find pane"
    // for a pane that vanished — but a child that never ran answers false too
    // with the pane untouched, so a bare false must not read as Killed. Only
    // on this path, re-enumerate and let the listing decide.
    let listing = transport::observe_agents(server, want_session);
    let outcome = after_failed_kill(listing.as_deref(), pane);
    if let Some(short) = refusal_short(&outcome, want_session, want_agent) {
        writeln!(
            err,
            "ae: refusing to report pane {pane} killed: {short}; it may still be running.",
        )?;
    }
    Ok(outcome)
}

/// One legacy watchdog the reap found: which name, which pane, and what the
/// ownership-checked kill decided. A found pane that was NOT killed must not
/// read as reaped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyReap {
    /// Which pre-rename name was found.
    pub name: &'static str,
    /// The pane it was found on.
    pub pane: String,
    /// What [`kill_owned_pane`] decided for it.
    pub outcome: KillOutcome,
}

/// What the legacy reap could see — an enumeration that never answered is
/// NOT "no legacy pane", so it is its own answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyScan {
    /// The panes were listed; these are the legacy watchdogs found there.
    Listed(Vec<LegacyReap>),
    /// The panes could not be listed: a legacy watchdog cannot be ruled out.
    Unlisted,
}

/// Reap any pre-rename watchdog still running under legacy artifacts.
///
/// # Errors
///
/// Only writing a refusal diagnostic to `err`.
pub fn reap_legacy(
    server: &ServerId,
    session: &str,
    meta_dir: &Path,
    err: &mut impl Write,
) -> crate::error::Result<LegacyScan> {
    // ONE enumeration for both names: two `list-panes` runs could disagree.
    // A FAILED enumeration is not evidence that anything is gone, so the
    // artifacts stay and the gap is named — as they stay for a refused kill.
    let Some(observed) = transport::observe_agents(server, session) else {
        writeln!(
            err,
            "ae: could not list the panes of '{session}' — a legacy watchdog cannot be ruled \
             out; the legacy pidfile and status are kept."
        )?;
        return Ok(LegacyScan::Unlisted);
    };
    let mut found = Vec::new();
    for name in LEGACY_WATCHDOG_NAMES {
        let stamp = format!("_{name}");
        let pane = observed
            .iter()
            .find(|seen| seen.agent == stamp)
            .map(|seen| seen.pane.clone());
        // Only a name whose watchdog is gone loses its artifacts: none was
        // listed, or the kill took it.
        let mut gone = true;
        if let Some(pane) = pane {
            // The recorded pid is deliberately NOT signalled here: the
            // pre-rename daemon IS the process in that pane, so the ownership-checked
            // `kill-pane` takes it with the pane, and a bare kill of a recorded
            // pid is the stranger-kill this module exists to refuse.
            if crate::store::binding::watching() {
                crate::store::binding::check()?;
            }
            let outcome = kill_owned_pane(server, &pane, session, Some(&stamp), err)?;
            gone = matches!(outcome, KillOutcome::Killed | KillOutcome::Nothing);
            found.push(LegacyReap {
                name,
                pane,
                outcome,
            });
        }
        if gone {
            let (real, _publication) = crate::store::binding::local(meta_dir)?;
            for artifact in legacy_artifacts(&real, name) {
                let _ = std::fs::remove_file(artifact);
            }
        }
    }
    Ok(LegacyScan::Listed(found))
}

/// The files a pre-rename watchdog registered itself by: its pidfile and its
/// status. The ONE list: the reap removes them and the stop reads them.
fn legacy_artifacts(meta_dir: &Path, name: &str) -> [PathBuf; 2] {
    [
        meta_dir.join(format!(".{name}.pid")),
        meta_dir.join(format!(".{name}.status")),
    ]
}

/// Whether a pre-rename watchdog left any registration in `meta_dir`, by
/// metadata alone. Only a node proven absent is none, so an invalid or
/// unreadable one counts.
#[must_use]
pub fn legacy_registered(meta_dir: &Path) -> bool {
    LEGACY_WATCHDOG_NAMES
        .iter()
        .flat_map(|name| legacy_artifacts(meta_dir, name))
        .any(|artifact| {
            crate::store::source_presence(&artifact) != crate::store::SourcePresence::Absent
        })
}

impl LegacyScan {
    /// The scan `stop` decides on: an unlisted scan where no legacy watchdog
    /// is registered reads as nothing found, as the main daemon reads as not
    /// running without its pidfile. `start` never asks: a listing that failed
    /// must not reach a spawn. Pure.
    #[must_use]
    pub fn unless_unregistered(self, registered: bool) -> Self {
        match self {
            Self::Unlisted if !registered => Self::Listed(Vec::new()),
            scan => scan,
        }
    }
}

/// Why an unlisted legacy reap settles nothing, in the words the stop's
/// refusal and the daemon's journal share.
pub const LEGACY_UNLISTED: &str =
    "the panes could not be listed, so a legacy watchdog cannot be ruled out";

/// The journal note a legacy reap leaves, when it has one: a listing that
/// never answered, or every legacy pane it found, taken or not. A launch or a
/// resume starts the daemon with no caller to refuse to, so this is where
/// their reap is recorded.
#[must_use]
pub fn legacy_reap_note(session: &str, scan: &LegacyScan) -> Option<String> {
    let found = match scan {
        LegacyScan::Unlisted => return Some(LEGACY_UNLISTED.to_owned()),
        LegacyScan::Listed(found) if found.is_empty() => return None,
        LegacyScan::Listed(found) => found,
    };
    let panes: Vec<String> = found
        .iter()
        .map(|reap| {
            let stamp = format!("_{}", reap.name);
            match refusal_short(&reap.outcome, session, Some(&stamp)) {
                Some(short) => format!(
                    "legacy {stamp} pane {} could not be killed ({short})",
                    reap.pane
                ),
                None => format!("legacy {stamp} pane {} reaped", reap.pane),
            }
        })
        .collect();
    Some(panes.join("; "))
}

/// Say that this watchdog takes the turn lock of a seat before it hands the
/// seat an instructions update.
///
/// # Errors
///
/// `ps` could not name this process, or the failed write.
pub(crate) fn stamp_turn_locks(meta_dir: &Path) -> std::io::Result<()> {
    let own = process_of(std::process::id())
        .ok_or_else(|| std::io::Error::other("ps could not name this process"))?;
    let (real, _publication) = crate::store::binding::local(meta_dir)?;
    crate::policy::files::stamp_turn_locks(&real, &own)
}

/// `pid` with its start identity, `None` when `ps` shows no such process.
pub(crate) fn process_of(pid: u32) -> Option<String> {
    let starts = crate::procs::starts()?;
    match starts.of(Some(pid), pid) {
        crate::procs::Place::Inside(identity) => Some(format!("{pid}:{identity}")),
        crate::procs::Place::Gone | crate::procs::Place::Unknown => None,
    }
}

/// The daemon's published pid, and the ownership rule for taking it back.
#[derive(Debug, Clone)]
pub struct PidFile {
    path: PathBuf,
    pid: u32,
}

impl PidFile {
    /// Publish this process's pid ATOMICALLY (temp + rename).
    ///
    /// # Errors
    ///
    /// The write or the rename failing — the caller reports and keeps watching,
    /// because a watchdog that exits over its own bookkeeping stops watching a
    /// live session.
    pub fn publish(meta_dir: &Path) -> std::io::Result<Self> {
        let pid = std::process::id();
        let path = meta_dir.join(PIDFILE_NAME);
        let (real, _publication) = crate::store::binding::local(meta_dir)?;
        let staged = real.join(format!("{PIDFILE_NAME}.tmp.{pid}"));
        std::fs::write(&staged, format!("{pid}\n"))?;
        std::fs::rename(&staged, real.join(PIDFILE_NAME))?;
        Ok(Self { path, pid })
    }

    /// The published path, for a caller that wants to name it in a diagnostic.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Remove the pidfile, but ONLY while it still names this process.
    #[must_use]
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the pidfile read that decides whether this daemon still owns its own \
                  registration — see clippy.toml"
    )]
    pub fn release(&self) -> bool {
        let Some(dir) = self.path.parent() else {
            return false;
        };
        let Ok((real, _publication)) = crate::store::binding::local(dir) else {
            return false;
        };
        let path = real.join(PIDFILE_NAME);
        let owner = std::fs::read_to_string(&path).unwrap_or_default();
        if owner.trim() != self.pid.to_string() {
            return false;
        }
        std::fs::remove_file(path).is_ok()
    }
}

/// RAII: the registration dies with the value that published it.
impl Drop for PidFile {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

/// The pane banner the watchdog pane prints at startup.
#[must_use]
pub fn banner(session: &str, interval_secs: u64, stale_secs: u64, max_nudges: u32) -> String {
    let stale_min = stale_secs / 60;
    format!(
        "\u{1b}[1;36m\
         ╭─ ae watchdog — session: {session} ─────────────────────────╮\n\
         │ interval: {interval_secs}s   stale: {stale_min}m   max nudges: {max_nudges}\n\
         │ read-only pane (input disabled). use peek _watchdog or stop with `watchdog stop`.\n\
         ╰────────────────────────────────────────────────────────╯\n\
         \u{1b}[0m\n"
    )
}

/// One recovered tool session id — a seat that was `pending` and is not any
/// more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovered {
    /// The agent's display reference — the event's target.
    pub agent: String,
    /// The tool kind whose id was captured (`codex`, `gemini`, `opencode`).
    pub tool: String,
    /// The captured session id — the event's reference.
    pub captured: String,
}

/// One recovery pass over a session's roster: a single look at every seat whose
/// id is still pending, and the rows worth an event.
#[must_use]
pub fn recover(dir: &Path, roster: &[crate::meta::RosterEntry]) -> Vec<Recovered> {
    let mut rows = Vec::new();
    for seat in crate::session_launch::capture::pending_seats(roster) {
        let Some(captured) = crate::session_launch::capture::attempt(dir, &seat) else {
            continue;
        };
        // The launch witness is rechecked under the same meta lock as the
        // write. A slot retired and reused since this roster
        // snapshot was read is therefore not writable by this recovery.
        if !crate::session_launch::capture::commit(dir, &seat.slot, &captured) {
            continue;
        }
        rows.push(Recovered {
            agent: seat.agent,
            tool: seat.tool.as_str().to_owned(),
            captured: captured.id().to_owned(),
        });
    }
    rows
}

/// The event summary a recovery is recorded with.
#[must_use]
pub fn recovered_summary(row: &Recovered) -> String {
    let short: String = row.captured.chars().take(8).collect();
    format!("captured {} session id ({short})", row.tool)
}

/// Whether a supervise tick is due.
#[must_use]
pub fn supervise_due(every_secs: u64, last: Option<SystemTime>, now: SystemTime) -> bool {
    if every_secs == 0 {
        return false;
    }
    let Some(last) = last else {
        return true;
    };
    now.duration_since(last).unwrap_or(Duration::ZERO).as_secs() >= every_secs
}

/// The one deferred concern the cycle still owns: the Telegram bridge revive,
/// and the Teams bridge revive from its recorded source.
#[derive(Debug, Clone)]
pub struct Deferred {
    /// The ae home this session's state lives under, and the config the
    /// `[telegram]` section is read from — `None` when neither could be
    /// derived, in which case the tick is a no-op.
    paths: Option<crate::telegram::bridge::Paths>,
    /// This session's own directory — where a refusal's event mirror lands.
    dir: PathBuf,
    /// Seconds between supervise ticks; `0` disables.
    every_secs: u64,
    last: Option<SystemTime>,
    /// `AE_NO_AUTOSTART=1` for this watchdog: no Teams revive.
    teams_suppressed: bool,
}

impl Deferred {
    /// Build the tick from this session's own directory and its recorded config.
    #[must_use]
    pub fn new(meta_dir: &Path, recorded_config: Option<&str>, every_secs: u64) -> Self {
        let paths = meta_dir.parent().and_then(Path::parent).map(|ae_home| {
            let mut paths = crate::telegram::bridge::Paths::under(ae_home);
            if let Some(config) = recorded_config.filter(|value| !value.is_empty()) {
                paths.config = PathBuf::from(config);
            }
            paths
        });
        Self {
            paths,
            dir: meta_dir.to_path_buf(),
            every_secs,
            last: None,
            teams_suppressed: false,
        }
    }

    /// Suppress the Teams revive (`AE_NO_AUTOSTART=1`).
    #[must_use]
    pub const fn teams_suppressed(mut self, yes: bool) -> Self {
        self.teams_suppressed = yes;
        self
    }

    /// Revive the Telegram and the Teams bridge if the throttle allows it
    /// this cycle.
    pub fn supervise(
        &mut self,
        server: &crate::inventory::ServerId,
        session: &str,
        now: SystemTime,
    ) -> bool {
        let Some(paths) = self.paths.as_ref() else {
            return false;
        };
        if !supervise_due(self.every_secs, self.last, now) {
            return false;
        }
        self.last = Some(now);
        let _ = crate::telegram_lifecycle::autostart(
            paths,
            server,
            session,
            &self.dir,
            &mut std::io::sink(),
        );
        // No human watches this tick: a lasting refusal is told once in the
        // bridge's alerts file, and a source or state path that cannot be
        // used shows in ae teams status, doctor and the next launch.
        let _ = crate::teams_lifecycle::autostart(&paths.ae_home, server, self.teams_suppressed);
        true
    }
}

/// The daemon's pidfile path under `meta_dir` — `.watchdog.pid`.
#[must_use]
pub fn pidfile(meta_dir: &Path) -> PathBuf {
    meta_dir.join(PIDFILE_NAME)
}

/// When the daemon's pidfile was last written.
///
/// A heartbeat: the daemon exists only while its session does, so this is one
/// of the facts [`crate::inventory::last_live`] weighs against the host's boot
/// time. Non-following, like every other read of this file — and a pidfile that
/// is there but is not a readable regular file is DAMAGE, never absence.
#[must_use]
pub fn pidfile_modified(meta_dir: &Path) -> crate::tmux::Evidence {
    use crate::tmux::Evidence;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the pidfile's mtime is a live session's heartbeat — `symlink_metadata`, so a planted link cannot answer for it"
    )]
    let probe = std::fs::symlink_metadata(pidfile(meta_dir));
    let meta = match probe {
        Ok(meta) => meta,
        // No daemon ever ran here, which every stopped session looks like.
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Evidence::Silent,
        Err(_) => return Evidence::Unreadable,
    };
    if !meta.is_file() {
        return Evidence::Unreadable;
    }
    Evidence::at_mtime(meta.modified())
}

/// The heartbeat: an EMPTY file whose mtime is all it says. Only the daemon
/// writes it, each cycle its session is proven present; a crash freezes it.
const BEAT_NAME: &str = ".watchdog-beat";

/// The beat's path under `meta_dir`.
#[must_use]
pub fn beat_path(meta_dir: &Path) -> PathBuf {
    meta_dir.join(BEAT_NAME)
}

/// Refresh the beat: an empty temp, created EXCLUSIVELY (a planted link is
/// refused, never truncated; a taken name is not ours to remove), renamed over
/// it (a link at the beat is replaced, not followed). No `fsync`.
///
/// # Errors
///
/// The temp name taken, or the create or the rename failing.
pub fn touch_beat(meta_dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let (real, _publication) = crate::store::binding::local(meta_dir)?;
    let meta_dir = real.as_path();
    let staged = meta_dir.join(format!("{BEAT_NAME}.tmp.{}", std::process::id()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)?;
    std::fs::rename(&staged, beat_path(meta_dir)).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })
}

/// Remove the beat, which spoke for an earlier launch: a resume that then fails or dies has
/// none, so no restore takes its session.
///
/// # Errors
///
/// The beat is there and cannot be removed.
pub(crate) fn drop_beat(meta_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(beat_path(meta_dir)) {
        Err(why) if why.kind() != std::io::ErrorKind::NotFound => Err(why),
        _ => Ok(()),
    }
}

/// When the beat was last refreshed; a link or other non-file is DAMAGE.
#[must_use]
pub fn beat_modified(meta_dir: &Path) -> crate::tmux::Evidence {
    use crate::tmux::Evidence;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the beat's mtime is the restore predicate's heartbeat — `symlink_metadata`, so a planted link cannot answer for it"
    )]
    let probe = std::fs::symlink_metadata(beat_path(meta_dir));
    match probe {
        Ok(meta) if meta.is_file() => Evidence::at_mtime(meta.modified()),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Evidence::Silent,
        _ => Evidence::Unreadable,
    }
}

/// The pid a session's pidfile names, or `None` when it names nothing usable.
#[must_use]
#[allow(
    clippy::disallowed_methods,
    reason = "a door: the pidfile read the start/stop/status decisions rest on — see clippy.toml"
)]
pub fn read_pid(meta_dir: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(pidfile(meta_dir)).ok()?;
    text.trim().parse::<u32>().ok()
}

/// What a session's pidfile says, with damage told apart from absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Registered {
    Nobody,
    Pid(u32),
    /// It is there and names nobody that ae can read.
    Damaged,
}

pub(crate) fn registered(meta_dir: &Path) -> Registered {
    /// More than any pid takes.
    const CAP: u64 = 64;
    match crate::store::read_nofollow_capped(&pidfile(meta_dir), CAP) {
        Ok(crate::store::SourceRead::Absent) => Registered::Nobody,
        Ok(crate::store::SourceRead::Ready(bytes)) => std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .map_or(Registered::Damaged, Registered::Pid),
        _ => Registered::Damaged,
    }
}

/// Whether the pane stamp `agent` is one of a pre-rename watchdog.
pub(crate) fn legacy_stamp(agent: &str) -> bool {
    agent
        .strip_prefix('_')
        .is_some_and(|name| LEGACY_WATCHDOG_NAMES.contains(&name))
}

/// Remove the pidfile, but ONLY while it still names `pid`.
#[must_use]
pub fn clear_pid(meta_dir: &Path, pid: u32) -> bool {
    if read_pid(meta_dir) != Some(pid) {
        return false;
    }
    std::fs::remove_file(pidfile(meta_dir)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::{
        BRANCH_DISPLAY_MAX, Deferred, KillOutcome, PaneOwner, Recovered, after_failed_kill,
        interpret_pane_owner, kill_pane_args, pane_owner_args, recover, recovered_summary,
        refusal_short, supervise_due, trim_display,
    };
    use crate::inventory::ServerId;
    use crate::meta::Selector;
    use std::time::{Duration, SystemTime};

    fn named(name: &str) -> ServerId {
        ServerId::Selected(Selector::Name(name.to_owned()))
    }

    fn owner(session: &str, agent: &str) -> PaneOwner {
        PaneOwner {
            session: session.to_owned(),
            agent: agent.to_owned(),
        }
    }

    // Only an unlisted scan with no legacy registration reads as nothing
    // found; a registration or a listing keeps the scan as it is.
    #[test]
    fn an_unlisted_scan_counts_only_where_a_legacy_watchdog_registered() {
        use super::{LegacyReap, LegacyScan};
        let found = LegacyScan::Listed(vec![LegacyReap {
            name: "loop",
            pane: "%9".to_owned(),
            outcome: KillOutcome::Killed,
        }]);
        let rows = [
            (LegacyScan::Unlisted, false, LegacyScan::Listed(Vec::new())),
            (LegacyScan::Unlisted, true, LegacyScan::Unlisted),
            (found.clone(), false, found.clone()),
            (found.clone(), true, found),
        ];
        for (scan, registered, want) in rows {
            assert_eq!(scan.unless_unregistered(registered), want, "{registered}");
        }
    }

    // An empty listing leaves no note; an unlisted one and every found pane,
    // taken or refused, are named.
    #[test]
    fn a_legacy_reap_note_names_what_the_reap_found_or_could_not_list() {
        use super::{LegacyReap, LegacyScan, legacy_reap_note};
        let reap = |name: &'static str, pane: &str, outcome| LegacyReap {
            name,
            pane: pane.to_owned(),
            outcome,
        };
        let found = LegacyScan::Listed(vec![
            reap(
                "shepherd",
                "%7",
                KillOutcome::WrongSession("theirs".to_owned()),
            ),
            reap("loop", "%9", KillOutcome::Killed),
        ]);
        let notes = [
            legacy_reap_note("ours", &LegacyScan::Listed(Vec::new())),
            legacy_reap_note("ours", &LegacyScan::Unlisted),
            legacy_reap_note("ours", &found),
        ];
        assert_eq!(
            notes,
            [
                None,
                Some("the panes could not be listed, so a legacy watchdog cannot be ruled out".to_owned()),
                Some("legacy _shepherd pane %7 could not be killed (it belongs to session 'theirs', not 'ours'); legacy _loop pane %9 reaped".to_owned()),
            ]
        );
    }

    #[test]
    fn a_branch_at_the_cap_is_kept_whole_and_one_over_it_is_marked() {
        let exact = "a".repeat(BRANCH_DISPLAY_MAX);
        assert_eq!(trim_display(&exact, BRANCH_DISPLAY_MAX), exact);
        let over = "b".repeat(BRANCH_DISPLAY_MAX + 1);
        let trimmed = trim_display(&over, BRANCH_DISPLAY_MAX);
        assert_eq!(trimmed.chars().count(), BRANCH_DISPLAY_MAX);
        assert!(trimmed.ends_with('~'), "the trim marker: {trimmed}");
    }

    #[test]
    fn a_newline_in_a_branch_never_reaches_the_option() {
        // A status option carrying a newline breaks the bar rather than
        // wrapping it, so the flatten happens BEFORE the cap.
        assert_eq!(trim_display("we\nird", 24), "we ird");
        assert_eq!(trim_display("we\r\nird", 24), "we  ird");
    }

    #[test]
    fn the_ownership_probe_refuses_every_reading_that_names_no_owner() {
        // Measured 2026-09-25 on tmux 3.4 and 3.7b: an unknown pane answers
        // rc 0 with " | ", an unknown server rc 1.
        assert_eq!(interpret_pane_owner(false, "demo | _watchdog\n"), None);
        assert_eq!(interpret_pane_owner(true, " | "), None);
        assert_eq!(interpret_pane_owner(true, ""), None);
        assert_eq!(
            interpret_pane_owner(true, "demo | _watchdog\n"),
            Some(owner("demo", "_watchdog"))
        );
        assert_eq!(
            interpret_pane_owner(true, "demo | \n"),
            Some(owner("demo", "")),
            "an unstamped pane still names its session"
        );
    }

    #[test]
    fn a_session_name_holding_the_separator_comes_back_whole() {
        // A foreign `ae1 | x` must not read as the ae session `ae1`.
        assert_eq!(
            interpret_pane_owner(true, "ae1 | x | \n"),
            Some(owner("ae1 | x", ""))
        );
        assert_eq!(
            interpret_pane_owner(true, "old | name | a\n"),
            Some(owner("old | name", "a"))
        );
        // What a client tmux did not judge UTF-8 got before #187: no
        // separator, so the caller refuses it as a session naming the answer.
        assert_eq!(
            interpret_pane_owner(true, "s__watchdog\n"),
            Some(owner("s__watchdog", "s__watchdog"))
        );
    }

    #[test]
    fn the_probe_and_the_kill_address_the_recorded_server() {
        let server = named("work");
        assert_eq!(
            pane_owner_args(&server, "%3"),
            vec![
                "-L".to_owned(),
                "work".to_owned(),
                "display-message".to_owned(),
                "-p".to_owned(),
                "-t".to_owned(),
                "%3".to_owned(),
                "#{session_name} | #{@ae_agent}".to_owned(),
            ]
        );
        assert_eq!(
            kill_pane_args(&server, "%3"),
            vec![
                "-L".to_owned(),
                "work".to_owned(),
                "kill-pane".to_owned(),
                "-t".to_owned(),
                "%3".to_owned(),
            ]
        );
    }

    #[test]
    fn a_recovery_is_summarised_by_the_tool_and_the_head_of_its_id() {
        let row = Recovered {
            agent: "w3".to_owned(),
            tool: "codex".to_owned(),
            captured: "0191aaaa-bbbb".to_owned(),
        };
        assert_eq!(
            recovered_summary(&row),
            "captured codex session id (0191aaaa)"
        );
        // An id shorter than the abbreviation is quoted whole rather than
        // padded.
        let short = Recovered {
            captured: "abc".to_owned(),
            ..row
        };
        assert_eq!(recovered_summary(&short), "captured codex session id (abc)");
    }

    #[test]
    fn the_supervise_throttle_fires_first_and_then_waits() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert!(
            supervise_due(120, None, now),
            "the frozen last=0 makes the first cycle due"
        );
        assert!(!supervise_due(0, None, now), "zero disables it outright");
        assert!(!supervise_due(120, Some(now), now));
        assert!(!supervise_due(
            120,
            Some(now),
            now + Duration::from_secs(119)
        ));
        assert!(supervise_due(120, Some(now), now + Duration::from_mins(2)));
    }

    #[test]
    fn a_session_directory_with_no_derivable_home_supervises_nothing() {
        // A meta directory with no grandparent names no ae home, so there is no
        // config to read intent from — and the throttle must not record a tick
        // that never ran, or the first real one would be delayed by a no-op.
        let mut deferred = Deferred::new(std::path::Path::new("meta"), None, 120);
        let server = named("nothing");
        assert!(!deferred.supervise(&server, "demo", SystemTime::UNIX_EPOCH));
        assert!(!deferred.supervise(&server, "demo", SystemTime::UNIX_EPOCH));
    }

    #[test]
    fn the_recorded_config_row_overrides_the_ae_home_default() {
        // `<ae-home>/sessions/<name>` is the one layout the core creates, so the
        // home is two parents up; the config is meta's own row when it has one.
        let dir = std::path::Path::new("/srv/.ae/sessions/demo");
        let default = Deferred::new(dir, None, 120);
        assert_eq!(
            default.paths.as_ref().map(|paths| paths.config.clone()),
            Some("/srv/.ae/config".into())
        );
        let recorded = Deferred::new(dir, Some("/etc/ae.conf"), 120);
        assert_eq!(
            recorded.paths.as_ref().map(|paths| paths.config.clone()),
            Some("/etc/ae.conf".into())
        );
        // An EMPTY row is not a config: it leaves the derived default standing.
        let empty = Deferred::new(dir, Some(""), 120);
        assert_eq!(
            empty.paths.as_ref().map(|paths| paths.config.clone()),
            Some("/srv/.ae/config".into())
        );
    }

    #[test]
    fn a_legacy_v1_meta_gives_the_watchdog_no_seats_to_recover() {
        // The daemon hands `recover` the roster it read this cycle. A meta this
        // ae does not serve parses to an EMPTY roster, so the cycle finds no
        // pending seat, does no work, and does not panic — the same answer as a
        // session with no roster at all, which is what the digest's `degraded`
        // flag exists to tell apart.
        let dir = std::env::temp_dir().join(format!("ae-wdglue-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let legacy = crate::meta::Meta::parse("mode=local\nagent.main=claude:lead:pending\n");
        assert!(legacy.roster().is_empty(), "no seat comes from a v1 row");
        assert!(
            recover(&dir, legacy.roster()).is_empty(),
            "and so there is nothing to recover"
        );
        let none = crate::meta::Meta::parse("mode=local\n");
        assert!(recover(&dir, none.roster()).is_empty(), "the control");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test fixture builds and inspects a session meta directory"
    )]
    fn a_recovery_snapshot_cannot_publish_for_a_reoccupied_slot() {
        let dir = std::env::temp_dir().join(format!("ae-wdglue-reoccupied-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config_home = dir.join("codex-home");
        let project = dir.join("project");
        std::fs::create_dir_all(&project).expect("a project dir");
        let old = crate::meta::Meta::parse(
            "schema=2\nseat.spawned.0=retired\nprofile.spawned.0=p\n\
             agent_bin.spawned.0=codex\nharness_session.spawned.0=pending\n",
        );
        std::fs::create_dir_all(&dir).expect("a session dir");
        std::fs::write(
            dir.join("meta"),
            format!(
                "schema=2\nwork_dir={}\nseat.spawned.0=current\nprofile.spawned.0=p\n\
                 agent_bin.spawned.0=codex\nharness_session.spawned.0=pending\n\
                 config_home.spawned.0={}\ncapture_floor.spawned.0=0\n\
                 launch_id.spawned.0=current-token\n",
                project.display(),
                config_home.display()
            ),
        )
        .expect("current occupant meta");
        let day = crate::time::Timestamp::now().to_string()[..10].replace('-', "/");
        let logs = config_home.join("sessions").join(day);
        std::fs::create_dir_all(&logs).expect("a codex day directory");
        std::fs::write(
            logs.join("rollout-current.jsonl"),
            format!(
                "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"bbbb2222-cccc-4ddd-8eee-ffffffffffff\",\"cwd\":\"{}\"}}}}\n\
                 {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID=current-token\"}}]}}}}\n",
                project.display()
            ),
        )
        .expect("current occupant rollout");

        assert!(
            recover(&dir, old.roster()).is_empty(),
            "a stale roster snapshot must not recover the current occupant under the retired name"
        );
        let meta = std::fs::read_to_string(dir.join("meta")).expect("the meta remains");
        assert!(
            meta.contains("harness_session.spawned.0=pending"),
            "a stale recovery wrote through slot reuse: {meta}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_refusal_folds_to_one_short_phrase_and_success_to_none() {
        let rows: &[(&str, KillOutcome, Option<&str>)] = &[
            ("nothing", KillOutcome::Nothing, None),
            ("killed", KillOutcome::Killed, None),
            (
                "unreadable",
                KillOutcome::Unreadable,
                Some("its owner could not be read"),
            ),
            (
                "wrong-session",
                KillOutcome::WrongSession("theirs".to_owned()),
                Some("it belongs to session 'theirs', not 'ours'"),
            ),
            (
                "wrong-agent",
                KillOutcome::WrongAgent("lead".to_owned()),
                Some("it is stamped 'lead', not '_watchdog'"),
            ),
            (
                "unstamped",
                KillOutcome::WrongAgent(String::new()),
                Some("it is stamped '<unstamped>', not '_watchdog'"),
            ),
            (
                "kill-failed",
                KillOutcome::KillFailed("the pane is still listed".to_owned()),
                Some("kill-pane failed and the pane is still listed"),
            ),
        ];
        for (label, outcome, want) in rows {
            assert_eq!(
                refusal_short(outcome, "ours", Some("_watchdog")).as_deref(),
                *want,
                "row {label}"
            );
        }
    }

    #[test]
    fn a_failed_kill_reads_the_fresh_listing_and_nothing_else() {
        let seen = |pane: &str, agent: &str| crate::tmux::ObservedAgent {
            pane: pane.to_owned(),
            agent: agent.to_owned(),
        };
        let without = [seen("%6", "lead")];
        let with = [seen("%5", "_watchdog"), seen("%6", "lead")];
        let rows: &[(&str, Option<&[crate::tmux::ObservedAgent]>, KillOutcome)] = &[
            ("absent", Some(&without[..]), KillOutcome::Killed),
            (
                "listed",
                Some(&with[..]),
                KillOutcome::KillFailed("the pane is still listed".to_owned()),
            ),
            (
                "no-listing",
                None,
                KillOutcome::KillFailed("its session could not be enumerated".to_owned()),
            ),
        ];
        for (label, listing, want) in rows {
            assert_eq!(&after_failed_kill(*listing, "%5"), want, "row {label}");
        }
    }
}
