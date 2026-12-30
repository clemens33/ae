//! The steps of one refresh, in their order, and what each one leaves behind.

use super::seat::{self, Seat};
use super::site::Site;
use super::{Ask, EXIT_FAILED};
use crate::error::Result as Answer;
use crate::forkid::Verdict;
use crate::inventory::ServerId;
use crate::policy::files::{self, OnDisk};
use crate::policy::{NotRefreshed, Proof};
use crate::refresh_facts::{
    self as facts, Baseline, Facts, Failed, Fault, Phase, Refusal, Refused, Run,
};
use crate::reseat::Restarted;
use crate::seatcompact::Observation;
use crate::seatcompact_run::{ACTOR_PREFIX, OneSeat};
use crate::time::Timestamp;
use crate::tracked::Resolved;
use crate::{meta, store};
use std::cell::RefCell;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

/// The gap between two readings of the seat.
const LOOK_GAP: Duration = Duration::from_millis(500);
/// How many looks the resumed start gets to show what it chose.
const RESUME_LOOKS: u32 = 30;
/// How many looks the resumed seat gets to draw an input box.
const READY_LOOKS: u32 = 120;
/// How many looks the turn that answered the checkpoint gets to end.
const REST_LOOKS: u32 = 120;
/// How many looks the vendor's record gets after the seat's idle frame.
const RECORD_LOOKS: u32 = 30;

/// How a run ended, short of a proved and recorded refresh.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// Nothing was stopped.
    Refused(Refused),
    /// The seat's start was ended, or was about to be.
    Failed(Failed, After),
    /// The seat is refreshed, and the journal has no row that says so.
    Unrecorded {
        why: String,
        /// What the report of a recorded refresh would add.
        note: String,
    },
}

/// Where a failure leaves the seat, as far as ae can prove it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// The start that ran before still runs.
    Untouched,
    /// The tool was ended and does not run.
    Shell,
    /// The start that ae proved to have resumed the conversation runs.
    Resumed,
    /// That start runs, and its new proof stands without a proven sync.
    Unsynced,
    /// A start runs that ae did not prove to hold the conversation.
    Unproved,
    /// ae cannot say what the pane runs.
    Unknown,
}

impl After {
    fn told(self, seat: &Seat) -> String {
        let (session, agent) = (&seat.session, &seat.target.agent);
        match self {
            Self::Untouched => format!("Nothing was stopped: '{agent}' keeps its start."),
            Self::Shell => format!(
                "'{agent}' was stopped and does not run. Its conversation is kept; {}/relaunch {agent} starts it again.",
                seat.dir.display()
            ),
            Self::Resumed => format!(
                "'{agent}' runs its conversation again, but ae does not count its instructions as current. Read ae brief {session} before you decide on another refresh."
            ),
            Self::Unsynced => format!(
                "'{agent}' runs its conversation again and its new proof is in place, but ae cannot say that the proof survives a crash. Read ae brief {session} before you decide on another refresh."
            ),
            Self::Unproved => format!(
                "A start of '{agent}' runs, and ae did not prove that it holds the conversation. Read its pane before you do anything else."
            ),
            Self::Unknown => format!(
                "ae cannot say what the pane of '{agent}' runs now. Its conversation is kept. Read its pane before you do anything else."
            ),
        }
    }
}

impl From<Refused> for End {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}

/// The start that a refresh resumed, as it was right after its resume.
struct Live {
    start: String,
    proof: Proof,
    /// What update turns had left in the records then.
    turns: [Option<String>; 2],
    /// The helper that would start the session's watchdog, as the admission
    /// proved it.
    helper: Option<crate::store::NodeId>,
}

impl Live {
    /// What every row about this start says.
    fn row(&self) -> Facts<'_> {
        Facts {
            start: Some(&self.start),
            handed: self.proof.handed().render.as_deref(),
            reason: None,
        }
    }
}

/// Refresh the seat `ask` names for `actor`, who must bind it by uuid when
/// `bound`.
pub(super) fn refresh(
    root: &Path,
    ask: &Ask,
    (actor, bound): (&str, bool),
    began: Timestamp,
    progress: &mut impl Write,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Answer<u8> {
    let place = || seat::place(root, ask, bound);
    // Read again: the first reading may name the conversation before a copy.
    let placed = place().and_then(|seat| {
        let at = &seat.target;
        let works = crate::forkid::settle_pane(&seat.dir, &at.server, &at.pane, &at.slot);
        // The stop looks again and judges an unknown one, after every other check;
        // one of them names a seat that records no conversation.
        let judged = works != Verdict::Unknown && crate::launch::id_probeable(&seat.conversation);
        match works.unproven().filter(|_| judged) {
            Some(why) => Err(Refused::new(Refusal::Seat, why)),
            None => place(),
        }
    });
    let seat = match placed {
        Ok(seat) => seat,
        Err(refused) => return super::refuse(&refused, err),
    };
    let ended = steps(root, &seat, &seat.run(actor), began, progress);
    report(&seat, ended, out, err)
}

fn report(
    seat: &Seat,
    ended: Result<String, End>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Answer<u8> {
    let (session, agent) = (&seat.session, &seat.target.agent);
    match ended {
        Ok(note) => {
            writeln!(
                out,
                "refreshed {session}:{agent} — resumed with the current instructions and compacted{note}"
            )?;
            return Ok(0);
        }
        Err(End::Refused(refused)) => return super::refuse(&refused, err),
        Err(End::Failed(failed, after)) => writeln!(
            err,
            "ae refresh: failed ({}). {}{}",
            failed.reason(),
            after.told(seat),
            if failed.unsent && after != After::Shell {
                " Its input box may still hold unsent text of ae. Check and clear the box in its pane before you send to it or refresh it again."
            } else {
                ""
            }
        )?,
        Err(End::Unrecorded { why, note }) => writeln!(
            err,
            "ae refresh: refreshed, but the journal is incomplete: {why}. '{agent}' resumed with the current instructions and compacted{note}. Do not repeat the refresh."
        )?,
    }
    Ok(EXIT_FAILED)
}

/// Every step after the seat was placed. The value of a proved refresh is what
/// its report adds.
fn steps(
    root: &Path,
    site: &impl Site,
    run: &Run,
    began: Timestamp,
    err: &mut impl Write,
) -> Result<String, End> {
    let seat = site.seat();
    let old = site.endable()?;
    let _held = seat.hold()?;
    let events = store::open(&seat.dir).complete_records();
    if let Some((id, phase)) = facts::unfinished(&events, &seat.target.slot) {
        // A note only: a lost one changes no step.
        let _ = writeln!(
            err,
            "ae refresh: note: run {id} of this seat ended after '{phase}' without a result; it is not continued."
        );
    }
    let (live, preflight) = restarted(root, site, run, &old, began)?;
    let agent = &seat.target.agent;
    let _ = writeln!(
        err,
        "ae refresh: '{agent}' was stopped and runs its conversation again. It saves its state next (up to 5 minutes)."
    )
    .and_then(|()| err.flush());
    let mut checkpoint = None;
    let ended = compacted(root, site, run, &live, &preflight, err, &mut checkpoint)
        .map_err(|failed| (failed, false))
        .and_then(|before| publish(root, site, &live, &before));
    let note = ended.map_err(|(mut failed, in_place)| {
        if let Some(prior) = checkpoint
            && let Err(why) = withdraw(seat, &prior, &mut failed)
        {
            failed.detail = format!(
                "{}; the journal is incomplete, its row 'cancel' was not written: {why}",
                failed.detail
            );
        }
        let after = match standing(site, &old, Some(&live.start)) {
            After::Resumed if in_place => After::Unsynced,
            after => after,
        };
        End::Failed(
            ended_with(site, run, Phase::Failed, live.row(), failed),
            after,
        )
    })?;
    match site.log(run, Phase::Done, live.row()) {
        Ok(()) => Ok(note),
        Err(why) => Err(End::Unrecorded { why, note }),
    }
}

fn journal(source: store::SourceRead) -> Result<Vec<u8>, String> {
    match source.complete() {
        store::SourceRead::Ready(bytes) => Ok(bytes),
        store::SourceRead::Absent => Ok(Vec::new()),
        store::SourceRead::Invalid(why) | store::SourceRead::Unreadable(why) => Err(why),
    }
}

/// The compact lock admits just one checkpoint writer. Only an ask it opened
/// during this call belongs to us. Check for an answer and withdraw under the
/// same journal lock, so a concurrent reply can never be overwritten.
fn withdraw(seat: &Seat, prior: &[u8], failed: &mut Failed) -> Result<(), String> {
    let storage = store::open(&seat.dir);
    let held = storage.hold_events();
    // Even when the lock times out, a complete row can warn of a paste.
    // Only the locked reading can authorize the write below.
    let bytes = journal(match &held {
        Ok(lock) => lock.read(),
        Err(_) => storage.events_source(),
    })?;
    let added = bytes
        .strip_prefix(prior)
        .ok_or("the journal changed before ae could identify its request")?;
    let actor = format!("{ACTOR_PREFIX}{}", seat.uuid);
    let key = crate::events::SessionKey::new(&seat.session, &seat.uuid);
    let mut asks = crate::events::EventLog::parse_bytes(added, crate::events::Cursor::default())
        .events
        .into_iter()
        .filter(|row| row.action == "ask" && row.actor == actor)
        .filter(|row| row.target_slot.value() == Some(seat.target.slot.as_str()));
    let Some(ask) = asks.next() else {
        return Ok(());
    };
    if asks.next().is_some() {
        return Err("more than one checkpoint request appeared".to_owned());
    }
    let reference = ask.reference.ok_or("the checkpoint request has no id")?;
    if !crate::requests::states_in(&bytes, key).iter().any(|req| {
        req.id == reference.as_bytes()
            && req.kind == b"ask"
            && req.from == actor.as_bytes()
            && req.owed_by(key, &seat.target.slot)
    }) {
        return Ok(());
    }
    failed.unsent |= ask.unverifiable.as_deref() == Some(crate::tracked::PASTE_HELD)
        || crate::tracked::summary_is_unconfirmed(ask.summary.as_deref());
    let lock = held.map_err(|why| why.to_string())?;
    lock.append_event(&crate::state::event_line(
        crate::time::Timestamp::now(),
        &actor,
        "cancel",
        &reference,
        &format!("withdrawn: ae refresh failed ({})", failed.reason()),
    ))
    .map_err(|why| why.to_string())
}

/// Write the end row of `failed`, whose report names a row that was lost.
fn ended_with(
    site: &impl Site,
    run: &Run,
    phase: Phase,
    facts: Facts<'_>,
    mut failed: Failed,
) -> Failed {
    let reason = failed.reason();
    let facts = Facts {
        reason: Some(&reason),
        ..facts
    };
    if let Err(why) = site.log(run, phase, facts) {
        failed.detail = format!(
            "{}; the journal is incomplete, its row '{}' was not written: {why}",
            failed.detail,
            phase.word()
        );
    }
    failed
}

/// What ae can prove of the seat now. `old` is the start before the stop and
/// `live` the one that ae proved to have resumed the conversation.
fn standing(site: &impl Site, old: &str, live: Option<&str>) -> After {
    // A pane or a record that is no longer this seat's says nothing about it.
    if site.placed().is_err() {
        return After::Unknown;
    }
    match site.start().as_deref() {
        Some(now) if now == old => After::Untouched,
        Some(now) if Some(now) == live => After::Resumed,
        Some(_) => After::Unproved,
        None if site.at_shell() => After::Shell,
        None => After::Unknown,
    }
}

/// Admit the seat, end its start `old` and start its conversation again, all
/// under the lifecycle lock. Returns the new start and the conversation file
/// from before the stop.
fn restarted(
    root: &Path,
    site: &impl Site,
    run: &Run,
    old: &str,
    began: Timestamp,
) -> Result<(Live, Baseline), End> {
    let seat = site.seat();
    let _lifecycle = crate::lifecycle::lock(root, &seat.session).map_err(|why| {
        Refused::new(
            Refusal::Busy,
            format!("another lifecycle operation holds the session ({why})"),
        )
    })?;
    let helper = site
        .watchdog_keeps_away()
        .map_err(|why| Refused::new(Refusal::Watchdog, why))?;
    let preflight = site.admit()?;
    site.quiet()?;
    let mut word = LastWord {
        site,
        run,
        old,
        began,
        preflight: &preflight,
        staged: None,
        end: None,
    };
    let mut said = Vec::new();
    let restarted = site.restart(&mut || word.speak(), &mut said);
    let LastWord { staged, end, .. } = word;
    if let Some(end) = end {
        return Err(end);
    }
    let said = String::from_utf8_lossy(&said).into_owned();
    let dead = |failed: Failed| {
        let failed = ended_with(site, run, Phase::ResumeFailed, Facts::default(), failed);
        End::Failed(failed, standing(site, old, None))
    };
    match restarted {
        Ok(Restarted::Started) => {}
        Ok(Restarted::Kept(class)) => return Err(kept(class, &said).into()),
        Ok(Restarted::NotRespawned) => {
            let mut failed = Failed::new(Fault::RespawnRefused, "tmux would not end the tool");
            // The record keeps every later start exact, so only a proven old
            // start gives it up.
            if site.still(old).is_err() {
                return Err(dead(failed));
            }
            if let Some(Err(why)) = staged.map(|(strict, _)| strict.restore(&seat.dir)) {
                failed.detail = format!("{}; {why}", failed.detail);
            }
            let facts = Facts {
                start: Some(old),
                ..Facts::default()
            };
            let failed = ended_with(site, run, Phase::Refused, facts, failed);
            return Err(End::Failed(failed, After::Untouched));
        }
        Ok(Restarted::NotStarted) => return Err(dead(Failed::new(Fault::StartRefused, said))),
        Err(why) => return Err(dead(Failed::new(Fault::StartRefused, why.to_string()))),
    }
    let since = staged.map_or(usize::MAX, |(_, since)| since);
    let live = resumed(site, old, since, helper).map_err(|(new, failed)| {
        let facts = Facts {
            start: new.as_deref(),
            ..Facts::default()
        };
        let failed = ended_with(site, run, Phase::Failed, facts, failed);
        End::Failed(failed, standing(site, old, None))
    })?;
    if let Err(why) = site.log(run, Phase::Resumed, live.row()) {
        let detail = format!("the row 'resumed' was not written: {why}");
        let failed = Failed::new(Fault::Journal, detail);
        let failed = ended_with(site, run, Phase::Failed, live.row(), failed);
        return Err(End::Failed(failed, standing(site, old, Some(&live.start))));
    }
    Ok((live, preflight))
}

/// Why the stop kept the tool, in the words of a refusal.
fn kept(class: crate::autoreseat::CauseClass, said: &str) -> Refused {
    use crate::autoreseat::CauseClass;
    match class {
        CauseClass::Busy => Refused::new(Refusal::Busy, "a turn started while ae looked"),
        CauseClass::Lock => Refused::new(Refusal::Busy, "a message is being delivered to it"),
        CauseClass::BackgroundTask => {
            Refused::new(Refusal::Background, "a background task of the seat runs")
        }
        CauseClass::UnknownFrame => Refused::new(
            Refusal::UnknownFrame,
            "ae cannot prove from the frame that the seat is idle",
        ),
        _ => Refused::new(Refusal::Seat, said),
    }
}

/// The last reading before the stop, under the lifecycle lock and the pane's
/// send-lock, and the two durable records the stop needs.
struct LastWord<'a, S> {
    site: &'a S,
    run: &'a Run,
    old: &'a str,
    began: Timestamp,
    /// The conversation file as the admission read it.
    preflight: &'a Baseline,
    /// The strict record, and the length of the journal before the stop.
    staged: Option<(Strict, usize)>,
    end: Option<End>,
}

impl<S: Site> LastWord<'_, S> {
    /// Whether the start may be ended now.
    fn speak(&mut self) -> bool {
        match self.judge() {
            Ok(staged) => {
                self.staged = Some(staged);
                true
            }
            Err(end) => {
                self.end = Some(end);
                false
            }
        }
    }

    fn judge(&self) -> Result<(Strict, usize), End> {
        let (site, seat) = (self.site, self.site.seat());
        for _ in 0..2 {
            site.quiet()?;
            site.pause(LOOK_GAP);
        }
        site.still(self.old)
            .map_err(|why| Refused::new(Refusal::Seat, why))?;
        seat.undeclared()?;
        conversation(site, self.preflight).map_err(|why| Refused::new(Refusal::Store, why))?;
        site.quiet()?;
        site.untouched(self.began)?;
        let facts = Facts {
            start: Some(self.old),
            ..Facts::default()
        };
        site.log(self.run, Phase::Stopping, facts).map_err(|why| {
            Refused::new(
                Refusal::Journal,
                format!("the row 'stopping' was not written: {why}"),
            )
        })?;
        let since = store::open(&seat.dir).complete_records().len();
        let line = format!("{} {}", seat.conversation, seat.launch);
        match Strict::stage(&seat.dir, &seat.target.slot, &line) {
            Ok(strict) => Ok((strict, since)),
            Err(why) => {
                let failed = Failed::new(Fault::StrictRecord, why);
                let failed = ended_with(site, self.run, Phase::Refused, facts, failed);
                Err(End::Failed(failed, After::Untouched))
            }
        }
    }
}

/// The strict resume record ([`crate::run::must_resume_marker`]) with `line` of
/// this seat added, and what stood there before. Every change holds the meta
/// lock, under which a copy adds its line too.
struct Strict {
    path: std::path::PathBuf,
    slot: String,
    line: String,
    before: Vec<u8>,
}

impl Strict {
    fn stage(dir: &Path, slot: &str, line: &str) -> Result<Self, String> {
        let path = crate::run::must_resume_marker(dir, slot);
        let held = meta::lock(dir).map_err(|why| format!("the meta lock is held: {why}"))?;
        let before = facts::strict_record(dir, slot)?;
        let staged = facts::with_line(&before, line);
        if u64::try_from(staged.len()).unwrap_or(u64::MAX) > crate::run::MUST_RESUME_CAP {
            return Err(format!("{} has no room for one line more", path.display()));
        }
        let strict = Self {
            path,
            slot: slot.to_owned(),
            line: line.to_owned(),
            before,
        };
        let put = strict.put(dir, &staged);
        drop(held);
        match put {
            Ok(()) => Ok(strict),
            Err(why) => Err(match strict.restore(dir) {
                Ok(()) => why.to_string(),
                Err(also) => format!("{why}; {also}"),
            }),
        }
    }

    fn put(&self, dir: &Path, bytes: &[u8]) -> std::io::Result<()> {
        match bytes {
            [] => match std::fs::remove_file(&self.path) {
                Err(why) if why.kind() != std::io::ErrorKind::NotFound => return Err(why),
                _ => {}
            },
            bytes => store::publish_private(&self.path, bytes)?,
        }
        crate::reseat::sync_dir(dir)
    }

    /// Put back what stood there, or take only this run's line out of a record
    /// that somebody else changed since.
    fn restore(&self, dir: &Path) -> Result<(), String> {
        let staged = facts::with_line(&self.before, &self.line);
        if self.before == staged {
            return Ok(());
        }
        let not = |why: String| format!("{} was not put back: {why}", self.path.display());
        let _held = meta::lock(dir).map_err(|why| not(why.to_string()))?;
        let held = facts::strict_record(dir, &self.slot).map_err(not)?;
        let next = if held == staged {
            self.before.clone()
        } else {
            facts::without_line(&held, &self.line)
        };
        self.put(dir, &next).map_err(|why| not(why.to_string()))
    }
}

/// Wait for the start that follows `old` and the proof it left past the first
/// `since` bytes of the journal.
fn resumed(
    site: &impl Site,
    old: &str,
    since: usize,
    helper: Option<crate::store::NodeId>,
) -> Result<Live, (Option<String>, Failed)> {
    let seat = site.seat();
    let not = |why: &str| Failed::new(Fault::NotResumed, why);
    let mut last = (None, not("ae cannot name the new start"));
    for look in 0..RESUME_LOOKS {
        if look > 0 {
            site.pause(LOOK_GAP);
        }
        let Some(start) = site.start().filter(|new| new != old) else {
            continue;
        };
        let left = site
            .still(&start)
            .map_err(|why| not(&why))
            .and_then(|()| seat.left_proof(&start, since))
            .and_then(|proof| match seat.turns() {
                Some(turns) => Ok((proof, turns)),
                None => Err(not("an update of its instructions is still open")),
            });
        match left {
            Ok((proof, turns)) => {
                return Ok(Live {
                    start,
                    proof,
                    turns,
                    helper,
                });
            }
            Err(failed) => {
                let exposed = failed.why == Fault::Exposed;
                last = (Some(start), failed);
                if exposed {
                    break;
                }
            }
        }
    }
    Err(last)
}

/// Checkpoint and compact the resumed start `live`, and prove the compaction
/// from the vendor's own record. Returns the conversation file from right
/// before it, which has to be the one of `preflight`.
fn compacted(
    root: &Path,
    site: &impl Site,
    run: &Run,
    live: &Live,
    preflight: &Baseline,
    err: &mut impl Write,
    checkpoint: &mut Option<Vec<u8>>,
) -> Result<Baseline, Failed> {
    ready(site)?;
    let gap: RefCell<Option<Failed>> = RefCell::new(None);
    let before: RefCell<Option<Baseline>> = RefCell::new(None);
    let target = &site.seat().target;
    let exact = |server: &ServerId, found: &Resolved| {
        let own =
            (server, &found.pane, &found.slot) == (&target.server, &target.pane, &target.slot);
        let proved = if own {
            site.still(&live.start)
        } else {
            Err("its name leads to another pane".to_owned())
        };
        proved.inspect_err(|why| {
            gap.replace(Some(Failed::new(Fault::Drift, why.as_str())));
        })
    };
    let mut last_word = || {
        let judged = dispatchable(site, live, preflight).and_then(|baseline| {
            site.log(run, Phase::Compacting, live.row())
                .map_err(|why| Failed::new(Fault::Journal, why))?;
            Ok(baseline)
        });
        match judged {
            Ok(baseline) => {
                before.replace(Some(baseline));
                true
            }
            Err(failed) => {
                gap.replace(Some(failed));
                false
            }
        }
    };
    let mut rest = || {
        let agent = &site.seat().target.agent;
        let _ = writeln!(
            err,
            "ae refresh: '{agent}' saved its state. It compacts next (up to 10 minutes)."
        )
        .and_then(|()| err.flush());
        rested(site, live)
            .map_err(|failed| gap.replace(Some(failed)))
            .is_ok()
    };
    let mut scan = None;
    let mut probe = || {
        let before = before.borrow();
        let fresh =
            |before: &Baseline| recorded(site, before, scan.get_or_insert_with(|| before.clone()));
        before.as_ref().is_some_and(fresh)
    };
    *checkpoint = Some(
        journal(store::open(&site.seat().dir).events_source())
            .map_err(|why| Failed::new(Fault::Journal, why))?,
    );
    let ended = site.compact(root, &run.id, &exact, &mut rest, &mut last_word, &mut probe);
    let before = before.take();
    if let Some(failed) = gap.take() {
        return Err(failed);
    }
    match ended.map_err(|why| Failed::new(Fault::Journal, why.to_string()))? {
        OneSeat::NoCheckpoint => Err(Failed::new(
            Fault::CheckpointTimeout,
            "the seat did not save its state and answer in time; nothing was compacted",
        )),
        OneSeat::NotDispatched(why) => Err(Failed::new(Fault::NotDispatched, why)),
        OneSeat::UnsentCommand { reason, lost } => {
            let mut failed = match lost {
                Some(why) => Failed::new(Fault::Journal, why),
                None => Failed::new(Fault::NotDispatched, reason),
            };
            failed.unsent = true;
            Err(failed)
        }
        OneSeat::Watched(Observation::Idle) => {
            let before = before.ok_or_else(|| {
                Failed::new(
                    Fault::NoCompactionRecord,
                    "ae has no reading from before it",
                )
            })?;
            for _ in 0..RECORD_LOOKS {
                if holds_record(site, &before)? {
                    return Ok(before);
                }
                site.pause(LOOK_GAP);
            }
            Err(no_record())
        }
        OneSeat::Watched(seen) => Err(unrested(site, before.as_ref(), seen.word())),
    }
}

/// Wait for a box that a checkpoint request can go into.
fn ready(site: &impl Site) -> Result<(), Failed> {
    let mut last = String::new();
    for _ in 0..READY_LOOKS {
        match site.input_ready() {
            Ok(()) => return Ok(()),
            Err(why) => last = why,
        }
        site.pause(LOOK_GAP);
    }
    Err(Failed::new(Fault::NotReady, last))
}

/// Wait for the end of the turn in which the seat answered the checkpoint.
fn rested(site: &impl Site, live: &Live) -> Result<(), Failed> {
    let mut last = String::new();
    for _ in 0..REST_LOOKS {
        site.still(&live.start)
            .map_err(|why| Failed::new(Fault::Drift, why))?;
        match site.quiet() {
            Ok(()) => return Ok(()),
            Err(refused) => last = refused.detail,
        }
        site.pause(LOOK_GAP);
    }
    Err(Failed::new(Fault::NotIdle, last))
}

/// Whether the compaction may go in now, and the conversation file as it is
/// before it.
fn dispatchable(site: &impl Site, live: &Live, preflight: &Baseline) -> Result<Baseline, Failed> {
    site.still(&live.start)
        .map_err(|why| Failed::new(Fault::Drift, why))?;
    site.quiet()
        .map_err(|refused| Failed::new(Fault::NotIdle, refused.detail))?;
    conversation(site, preflight).map_err(|why| Failed::new(Fault::Store, why))
}

/// The conversation file as it is now, when it still is the one file of the
/// conversation, the one of `earlier`, and only grew since.
fn conversation(site: &impl Site, earlier: &Baseline) -> Result<Baseline, String> {
    let seat = site.seat();
    let path = site.conversation_file()?;
    let now = earlier.advanced(seat.tool, &seat.conversation, &path)?;
    if site.conversation_file()? == path {
        Ok(now)
    } else {
        Err("the conversation file moved".to_owned())
    }
}

/// Whether the conversation file still is the one of `before` and holds the
/// vendor's record of a compaction past it.
fn holds_record(site: &impl Site, before: &Baseline) -> Result<bool, Failed> {
    let seat = site.seat();
    site.conversation_file()
        .and_then(|path| before.compacted(seat.tool, &seat.conversation, &path))
        .map_err(|why| Failed::new(Fault::NoCompactionRecord, why))
}

/// Whether the vendor's record is among the whole rows that the file got since
/// `scan`, which then moves past them. A no is no proof: the watch just goes on.
fn recorded(site: &impl Site, before: &Baseline, scan: &mut Baseline) -> bool {
    let (tool, id) = (site.seat().tool, &site.seat().conversation);
    let mut ask = || -> Result<bool, String> {
        let path = site.conversation_file()?;
        let next = scan.advanced(tool, id, &path)?;
        let found = next != *scan && before.reads_to(&next) && scan.compacted(tool, id, &path)?;
        if !found {
            *scan = next;
        }
        Ok(found)
    };
    ask().unwrap_or(false)
}

/// A watch that ended for `why` and not at rest, with what the file says.
fn unrested(site: &impl Site, before: Option<&Baseline>, why: String) -> Failed {
    match before.map(|before| holds_record(site, before)) {
        Some(Ok(true)) => Failed::new(
            Fault::NotIdle,
            format!(
                "the conversation file has a new compaction record, but ae did not see the seat at rest ({why})"
            ),
        ),
        Some(Err(gap)) => Failed::new(gap.why, format!("{why}; {}", gap.detail)),
        Some(Ok(false)) | None => Failed::new(Fault::NoCompactionRecord, why),
    }
}

fn no_record() -> Failed {
    Failed::new(
        Fault::NoCompactionRecord,
        "the conversation file has no new compaction record",
    )
}

/// Make the seat of `live` current, when everything that the refresh proved
/// still holds under the two locks that every other writer takes. Returns what
/// the report adds; a failure says too whether the new proof is in place.
fn publish(
    root: &Path,
    site: &impl Site,
    live: &Live,
    before: &Baseline,
) -> Result<String, (Failed, bool)> {
    let seat = site.seat();
    let fail = |why, detail: String| (Failed::new(why, detail), false);
    let drift = |why: String| fail(Fault::Drift, why);
    let _lifecycle = crate::lifecycle::lock(root, &seat.session)
        .map_err(|why| fail(Fault::ProofWrite, why.to_string()))?;
    if site.watchdog_keeps_away().map_err(drift)? != live.helper {
        return Err(drift(
            "the session's helpers were written again, so an older watchdog may have run"
                .to_owned(),
        ));
    }
    let _meta = meta::lock(&seat.dir).map_err(|why| fail(Fault::ProofWrite, why.to_string()))?;
    site.still(&live.start).map_err(drift)?;
    let slot = seat.target.slot.as_str();
    let OnDisk::Proof(proof) = files::read_proof(&seat.dir, slot) else {
        return Err(drift("the proof of its instructions is gone".to_owned()));
    };
    if !seat.binds(&proof, &live.start) {
        return Err(drift(
            "its records name another session, store or start than its proof".to_owned(),
        ));
    }
    if seat.turns().as_ref() != Some(&live.turns) {
        return Err(fail(
            Fault::Exposed,
            "an update of its instructions may have reached it since it resumed".to_owned(),
        ));
    }
    if !holds_record(site, before).map_err(|failed| (failed, false))? {
        return Err((no_record(), false));
    }
    let texts = site.texts().map_err(|failed| (failed, false))?;
    let render = crate::run::instructions_fingerprint(&texts.context);
    let next = proof
        .refreshed(&live.proof, &render)
        .map_err(|why| match why {
            NotRefreshed::Drift => drift("the proof of its instructions changed".to_owned()),
            NotRefreshed::Exposed => fail(
                Fault::Exposed,
                "another instructions text may have reached it since it resumed".to_owned(),
            ),
            NotRefreshed::ConfigChanged => fail(
                Fault::ConfigChanged,
                "its instructions changed again after it resumed".to_owned(),
            ),
        })?;
    if let Err(why) = site.write_proof(&next) {
        // The write can fail after its rename, so the file says what stands.
        let in_place =
            matches!(files::read_proof(&seat.dir, slot), OnDisk::Proof(held) if held == next);
        let failed = Failed::new(Fault::ProofWrite, why.to_string());
        return Err((failed, in_place));
    }
    let spend = texts.spend_digest();
    Ok(if !texts.worker || spend.is_none() {
        String::new()
    } else if spend == next.handed().spend {
        "; its spend policy pointer is not verified".to_owned()
    } else {
        "; render refreshed, spend policy changed since, pointer not verified".to_owned()
    })
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture owns its scratch session directory"
)]
mod tests;
