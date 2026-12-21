//! The outbound pumps of the Teams bridge: one post per chat row of a running
//! session, and one post per DECIDE opening of the orchestrator's board.
//!
//! The pumps own what to send and where each row stands. The send path owns
//! the wire and the intent, and calls back into [`settle_row`] and
//! [`settle_decide`] once a post exists, so a row moves past its cursor only
//! when its post is durable.

mod echo;
mod files;
mod rows;
mod seam;
mod state;

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Settings, Worker, decide};
use crate::telegram::routing::{RunningSession, Seat, World};

pub(super) use files::{line_hash, read_text, write as write_text};
pub(super) use rows::cut;
pub(crate) use seam::{
    PostOutcome, PostRequest, RowOccurrence, RowSettled, RowSettlement, Settlement, settle_row,
};
pub(super) use state::{EnsureError, Target};

/// The Teams cursor file in every session meta directory.
pub const CURSOR_FILE: &str = "teams-outbound.cursor";
/// The DECIDE told set under the bridge state directory.
pub const TOLD_FILE: &str = decide::TOLD_NAME;

/// Why the outbound state cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundError {
    /// A state file exists and is not what its writer writes, or a rebaseline
    /// stopped half way.
    Damaged,
    /// A state file could not be read or written.
    Io,
}

/// What one outbound pass did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutboundPass {
    /// Rows posted.
    pub delivered: usize,
    /// DECIDE openings posted.
    pub decided: usize,
    /// Lines passed over: not a row a human reads, or already posted.
    pub skipped: usize,
    /// Lines older than the cutoff, kept and never posted.
    pub stale: usize,
    /// Rows and openings still owed.
    pub owed: usize,
    /// What the local operator should see.
    pub notices: Vec<OutboundNotice>,
    /// How long until the pumps have work again, when they know.
    pub next_due: Option<Duration>,
}

/// A local outbound notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboundNotice {
    /// A row waits for the unresolved post of an earlier try.
    RowWaiting { session: String },
    /// Equal log lines made a settled row impossible to tell apart.
    RowAmbiguous { session: String },
    /// A cursor is not this bridge's: nothing of the session is sent.
    CursorRefused { session: String },
    /// A carried ask could not be looked up: nothing of the session is judged.
    EchoUnreadable { session: String },
    /// A DECIDE opening stays silent for want of board history.
    DecideAmbiguous,
    /// The board changed with no audit record to explain it.
    DecideUnexplained,
}

/// The outbound counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OutboundStatus {
    /// Sessions whose next row waits for an unresolved post.
    pub waiting_rows: usize,
    /// Rows posted without proof they were not posted before.
    pub ambiguous_rows: usize,
    /// DECIDE openings posted.
    pub decide_told: usize,
    /// Boards that stayed silent for want of history.
    pub decide_ambiguous: usize,
    /// Boards that changed without a record.
    pub decide_unexplained: usize,
}

/// The row pumps and the DECIDE reader of one daemon.
#[derive(Debug)]
pub struct Pumps {
    state: PathBuf,
    digest: String,
    since: i64,
    scope_all: bool,
    also: Vec<String>,
    echoes: crate::telegram::Echoes,
    rows: rows::Memory,
    decide: decide::Memory,
    waiting: usize,
    /// The notices of the last pass, so a lasting condition is told once.
    reported: Vec<OutboundNotice>,
    ambiguous: u64,
    decide_ambiguous: usize,
    decide_unexplained: usize,
    told: usize,
}

impl Pumps {
    /// Build the pumps over the bridge state `state`, posting nothing older
    /// than `since`.
    ///
    /// # Errors
    /// [`OutboundError::Damaged`] when the state is not whole: an unfinished
    /// rebaseline, a missing or corrupt generation once progress exists, a
    /// told set of another generation or any unreadable counter.
    pub fn new(state: &Path, settings: &Settings, since: i64) -> Result<Self, OutboundError> {
        let digest = settings.binding_digest();
        let target = Target::new(state, &digest);
        if target.pending() {
            return Err(OutboundError::Damaged);
        }
        let told = decide::read_told(state, &digest).map_err(|_| OutboundError::Damaged)?;
        let generation = target
            .read_generation()
            .map_err(|_| OutboundError::Damaged)?;
        match (&told, generation) {
            (Some(_), None) => return Err(OutboundError::Damaged),
            (Some(told), Some(generation)) if told.generation != generation => {
                return Err(OutboundError::Damaged);
            }
            // No generation and no told set: an earlier row or DECIDE intent
            // still shows numbers were used, and none may be reused.
            (None, None) if super::worker::outbound_history(state, &digest) != Some(false) => {
                return Err(OutboundError::Damaged);
            }
            _ => {}
        }
        let ambiguous = state::read_ambiguous(state).map_err(|_| OutboundError::Damaged)?;
        Ok(Self {
            state: state.to_path_buf(),
            digest,
            since,
            scope_all: settings.scope_is_all(),
            also: settings.also_sessions().map(str::to_owned).collect(),
            echoes: crate::telegram::Echoes::default(),
            rows: rows::Memory::default(),
            decide: decide::Memory::default(),
            waiting: 0,
            reported: Vec::new(),
            ambiguous,
            decide_ambiguous: 0,
            decide_unexplained: 0,
            told: told.map_or(0, |told| told.keys.len()),
        })
    }

    /// One outbound pass: every row of every session with a lead pair, then
    /// the DECIDE openings of a held orchestrator seat.
    pub fn pass(
        &mut self,
        worker: &mut Worker,
        now: i64,
        world: &dyn World,
        config: &Path,
    ) -> OutboundPass {
        if !worker.serves(&self.state, &self.digest) {
            return OutboundPass::default();
        }
        let target = Target::new(&self.state, &self.digest);
        let running = world.running();
        let mut paired: Vec<_> = running
            .iter()
            .filter(|session| !session.pair.is_empty())
            .collect();
        paired.sort_by(|left, right| left.name.cmp(&right.name));
        // Any trace of an earlier run means a missing generation is damage,
        // never a fresh start: its numbers could be reused.
        let dirs: Vec<PathBuf> = paired.iter().map(|session| session.dir.clone()).collect();
        let progress = match target.read_generation() {
            Ok(Some(_)) => false,
            Ok(None) => match history(&self.state, &self.digest, &dirs) {
                Ok(seen) => seen,
                Err(_) => return OutboundPass::default(),
            },
            Err(_) => return OutboundPass::default(),
        };
        let Ok(generation) = target.ensure(progress) else {
            return OutboundPass::default();
        };
        let hold = worker
            .status()
            .not_before
            .filter(|until| *until > now)
            .and_then(|until| u64::try_from(until - now).ok());
        let seat = world.seat();
        let admission = echo::Admission::of(self.scope_all, &self.also, &seat, &running);
        let shared = rows::Shared {
            digest: &self.digest,
            generation,
            since: self.since,
            now,
            replies: crate::config::global_relay_replies(Some(config)),
            echoes: &self.echoes,
            send: hold.is_none(),
        };
        let reading = shared.reading();
        let mut tally = rows::Tally::default();
        for session in paired {
            let replies_only = admission.replies_only(&session.dir);
            // A blocked pass still counts what every later session owes.
            let at = if tally.stopped { &reading } else { &shared };
            rows::pump(
                &mut self.rows,
                session,
                replies_only,
                worker,
                at,
                &mut tally,
            );
        }
        self.waiting = tally.waiting;
        if tally.ambiguous > 0 {
            self.ambiguous = self.ambiguous.saturating_add(tally.ambiguous);
            let _ = state::write_ambiguous(&self.state, self.ambiguous);
        }
        let mut pass = OutboundPass {
            delivered: tally.delivered,
            skipped: tally.skipped,
            stale: tally.stale,
            owed: tally.owed,
            notices: tally.notices,
            ..OutboundPass::default()
        };
        let mut due = tally.next_due;
        if let Some(seconds) = hold {
            due = Some(due.map_or(seconds, |old| old.min(seconds)));
        }
        if hold.is_none() && !tally.stopped {
            let turn = (generation, now);
            if let Some(seconds) =
                self.decide_pass(worker, turn, (&seat, running.as_slice()), &mut pass)
            {
                due = Some(due.map_or(seconds, |old| old.min(seconds)));
            }
        }
        pass.next_due = due.map(Duration::from_secs);
        pass
    }

    /// The DECIDE openings of one pass: counted into `pass`, and the seconds
    /// until the reader has work again, when it knows.
    fn decide_pass(
        &mut self,
        worker: &mut Worker,
        (generation, now): (u64, i64),
        (seat, running): (&Seat, &[RunningSession]),
        pass: &mut OutboundPass,
    ) -> Option<u64> {
        let context = decide::Context {
            state: &self.state,
            digest: &self.digest,
            generation,
            now,
            seat,
            running,
        };
        let report = decide::pass(&mut self.decide, worker, &context);
        pass.decided = report.decided;
        pass.owed += report.owed;
        pass.notices.extend(report.notices);
        self.decide_ambiguous += usize::try_from(report.ambiguous).unwrap_or(0);
        self.decide_unexplained += usize::try_from(report.unexplained).unwrap_or(0);
        if let Ok(Some(told)) = decide::read_told(&self.state, &self.digest) {
            self.told = told.keys.len();
        }
        report.next_due
    }

    /// The notices of a pass that the pass before did not carry: a condition
    /// that lasts across polls is told when it starts, and again after it
    /// ended and came back.
    pub fn fresh(&mut self, notices: &[OutboundNotice]) -> Vec<OutboundNotice> {
        let new = notices
            .iter()
            .filter(|notice| !self.reported.contains(notice))
            .cloned()
            .collect();
        self.reported = notices.to_vec();
        new
    }

    /// The counters.
    #[must_use]
    pub fn status(&self) -> OutboundStatus {
        OutboundStatus {
            waiting_rows: self.waiting,
            ambiguous_rows: usize::try_from(self.ambiguous).unwrap_or(usize::MAX),
            decide_told: self.told,
            decide_ambiguous: self.decide_ambiguous,
            decide_unexplained: self.decide_unexplained,
        }
    }
}

/// Start the Teams outbound state anew: a new generation, every given session
/// cursor at the end of its journal, and the told set of the DECIDE openings
/// the orchestrator's board shows now.
///
/// A marker naming the new generation is durable before the generation moves
/// and stays until the whole state is written, so an interrupted rebaseline is
/// refused rather than half used, and a retry resumes at the generation the
/// marker names. A late settlement of the old generation changes nothing.
///
/// # Errors
/// [`OutboundError::Io`] when any file cannot be read or written;
/// [`OutboundError::Damaged`] when the generation file is not what it should be.
pub fn rebaseline(
    state: &Path,
    digest: &str,
    session_dirs: &[PathBuf],
    orchestrator: Option<&Path>,
) -> Result<(), OutboundError> {
    let target = Target::new(state, digest);
    let current = target
        .read_generation()
        .map_err(|_| OutboundError::Damaged)?;
    let pending = target.read_pending().map_err(|_| OutboundError::Damaged)?;
    if pending.is_none() && target.pending() {
        return Err(OutboundError::Damaged);
    }
    let seen = if current.is_none() {
        history(state, digest, session_dirs)?
    } else {
        false
    };
    let generation = match (pending, current) {
        // An interrupted rebaseline resumes at the generation it named, and
        // the marker was written before the generation moved.
        (Some(named), Some(now)) if now == named || now.checked_add(1) == Some(named) => named,
        (Some(named), None) if named == 1 && !seen => named,
        (Some(_), _) => return Err(OutboundError::Damaged),
        (None, Some(now)) => now.checked_add(1).ok_or(OutboundError::Damaged)?,
        // No generation file and any trace of an earlier run: its numbers
        // could be reused, so the store is not whole.
        (None, None) if seen => return Err(OutboundError::Damaged),
        (None, None) => 1,
    };
    target.mark_pending(generation).map_err(io)?;
    if current != Some(generation) {
        target.set_generation(generation).map_err(|why| match why {
            EnsureError::Damaged => OutboundError::Damaged,
            EnsureError::Io => OutboundError::Io,
        })?;
    }
    for dir in session_dirs {
        let log = dir.join(crate::store::EVENTS);
        let Some((inode, length, anchor)) = rows::journal_end(&log)? else {
            continue;
        };
        let cursor = state::Cursor {
            generation,
            inode,
            offset: length,
            anchor,
            settled: Vec::new(),
        };
        state::write_cursor(&dir.join(CURSOR_FILE), digest, &cursor).map_err(io)?;
    }
    let keys = match orchestrator {
        None => std::collections::BTreeSet::new(),
        Some(dir) => decide::standing_keys(dir, &crate::meta::session_id_in(dir)).map_err(io)?,
    };
    decide::write_told(state, digest, &decide::Told { generation, keys }).map_err(io)?;
    target.clear_pending().map_err(io)
}

fn io<E>(_: E) -> OutboundError {
    OutboundError::Io
}

/// Whether any trace of an earlier outbound run exists: a row or DECIDE
/// intent, closed or open, a told set, or a cursor of this target in a given
/// session directory.
///
/// # Errors
/// [`OutboundError::Damaged`] when the intent records cannot be read through.
fn history(state: &Path, digest: &str, session_dirs: &[PathBuf]) -> Result<bool, OutboundError> {
    let outbound = super::worker::outbound_history(state, digest).ok_or(OutboundError::Damaged)?;
    Ok(outbound
        || files::occupied(&state.join(TOLD_FILE))
        || session_dirs
            .iter()
            .any(|dir| state::cursor_is_ours(&dir.join(CURSOR_FILE), digest)))
}

#[cfg(test)]
mod tests;
