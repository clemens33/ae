//! The console's input: which console may take it, and one ask carried to a
//! seat. Each act holds the console admission lock, taken before the
//! journal's, from its ownership read through its read-back.

use std::path::Path;
use std::sync::Arc;

use super::lane;
use crate::events::Event;
use crate::relay::Reason;
use crate::session::chatasks;
use crate::store::{self, Oversized, SourceRead};
use crate::tmux::WindowPane;
use crate::tracked;
use crate::tracked::ReasonClass;

pub use crate::session::chatasks::{OPEN_CAP, RELAY_CAP};

/// The first pane stamped with console `uuid` that is `live` (or dead), by
/// window index then pane index — the order the session shows, never tmux's
/// listing order. A live one is the console that owns the session's input.
#[must_use]
pub fn first_console<'a>(
    panes: &'a [WindowPane],
    uuid: &str,
    live: bool,
) -> Option<&'a WindowPane> {
    panes
        .iter()
        .filter(|pane| pane.console.as_deref() == Some(uuid) && pane.dead != live)
        .min_by_key(|pane| (pane.window_index, pane.pane_index))
}

/// Whether the console in pane `me` takes input for the session tmux stamps
/// `stamp` and its meta records as `bound`.
///
/// # Errors
///
/// Why this console is read-only, naming the owner where there is one.
pub fn owner(
    panes: &[WindowPane],
    me: Option<&str>,
    stamp: &str,
    bound: &str,
) -> Result<(), String> {
    let Some(me) = me else {
        return Err("this chat cannot name its own pane, so it takes no input".to_owned());
    };
    if bound.is_empty() || bound != stamp {
        let why =
            "the session id in its meta is not the one tmux carries, so this chat takes no input";
        return Err(why.to_owned());
    }
    match first_console(panes, stamp, true) {
        None => Err("no live chat window holds this session".to_owned()),
        Some(owner) if owner.pane_id == me => Ok(()),
        Some(owner) => Err(format!("input owned by window {}", owner.window_id)),
    }
}

/// What became of one submitted ask, by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Delivered; the draft is cleared, or why it could not be.
    Sent(String, Option<String>),
    /// Pasted, its submit not confirmed.
    Uncertain(String),
    /// ae gave up delivering it.
    NotDelivered(String),
    /// No record of it, and what was said instead — it may have been delivered.
    Unknown(String, String),
    /// A busy steer may have pasted it into a running turn, and nothing
    /// proves where it landed: it is never sent again.
    Steered(String),
    /// Pasted into this request, stopped before the first Enter.
    Held(String),
}

/// The console's own record of ask `id` as an outcome; `said` is what the
/// delivery wrote to stderr, kept for when there is none.
#[must_use]
pub fn read_back(events: &[Event], id: &str, said: &str) -> Outcome {
    let own = events.iter().rev().find(|event| {
        let actions = [tracked::Kind::Ask.action(), tracked::ABANDONED_ACTION];
        event.actor == tracked::CONSOLE_SINK
            && event.reference.as_deref() == Some(id)
            && actions.contains(&event.action.as_str())
    });
    let id = id.to_owned();
    match own {
        None => Outcome::Unknown(id, said.trim_end().to_owned()),
        Some(event) if event.action == tracked::ABANDONED_ACTION => Outcome::NotDelivered(id),
        Some(event) if event.unverifiable.as_deref() == Some(tracked::PASTE_HELD) => {
            Outcome::Held(id)
        }
        Some(event) if uncertain(event) => Outcome::Uncertain(id),
        Some(_) => Outcome::Sent(id, None),
    }
}

/// Whether ae can prove that `claim`'s line was queued and no byte of it
/// typed. Each doubt answers no.
pub(crate) fn never_typed(claim: &store::Claim) -> bool {
    store::queued_proof(&claim.record)
        .is_some_and(|proof| proof == crate::install::sha256_hex(&claim.bytes).into_bytes())
}

/// Whether a waiting record whose bytes are `bytes` may be offered or kept in
/// the composer of session `dir`: the journal, read fresh, holds no busy steer
/// of those bytes ([`tracked::SteerStates::holds`]). An unreadable journal, or
/// no `dir`, offers nothing.
fn unsteered(dir: Option<&Path>, bytes: &[u8]) -> bool {
    dir.is_some_and(|dir| {
        super::steers_in(dir).is_ok_and(|steers| !steers.holds(&crate::install::sha256_hex(bytes)))
    })
}

/// What the busy steers of request `id`, by either origin, in the journal
/// `held` last read strictly as `events` say of it: [`Outcome::Steered`] for a
/// live, closed or conflicting steer; [`Outcome::Sent`] for one that its own
/// origin's verified opening ended, from that same fold, whatever later row of
/// another origin names the id; `None` for an id no steer stands for. The
/// admission and the read-back after a carry both answer from it.
///
/// # Errors
///
/// A steer marker that names no request or whose origin is malformed, or a
/// read whose origins do not pair with its events: no id can be told apart
/// from it.
fn steer_outcome(
    held: &crate::events::Held,
    events: &[Event],
    id: &str,
) -> Result<Option<Outcome>, String> {
    use tracked::{SteerOrigin, SteerPhase};
    // Both folds are read, and either one's damage refuses, before any answer.
    let mut folds = Vec::with_capacity(2);
    for origin in [SteerOrigin::Console, SteerOrigin::Web] {
        let steers = super::steers_of(held, events, origin)
            .map_err(|why| format!("held: the busy steer state is unreadable ({why})"))?;
        if steers.damaged {
            return Err(
                "held: a busy steer in the journal names no request, so nothing is carried"
                    .to_owned(),
            );
        }
        folds.push(steers);
    }
    let mut verified = false;
    for steers in &folds {
        match steers.states.get(id).map(|state| &state.phase) {
            None | Some(SteerPhase::None | SteerPhase::Withdrawn) => {}
            Some(SteerPhase::Sent) => verified = true,
            Some(SteerPhase::Live(_) | SteerPhase::Closed | SteerPhase::Conflict) => {
                return Ok(Some(Outcome::Steered(id.to_owned())));
            }
        }
    }
    Ok(verified.then(|| Outcome::Sent(id.to_owned(), None)))
}

/// [`read_back`] after a carry, under the busy steers of both origins from the
/// same read ([`steer_outcome`]). A steer state that cannot be read holds the
/// id as steered: what the carry did cannot be told apart, so nothing is sent
/// or offered again.
fn steered_back(held: &crate::events::Held, events: &[Event], id: &str, said: &str) -> Outcome {
    match steer_outcome(held, events, id) {
        Ok(Some(outcome)) => outcome,
        Ok(None) => read_back(events, id, said),
        Err(_) => Outcome::Steered(id.to_owned()),
    }
}

/// Journal the close of the console's paused busy steer `id` in the session
/// whose state directory is `dir`: one strict read and the close row, under
/// one journal lock taken without waiting, so the row lands only after the
/// complete records that read proved. The close row goes only after a console
/// steer of `id` that still pauses; one that read proves closed or sent is
/// already ended, and needs no row.
///
/// # Errors
///
/// Why no close was journaled and the line stays paused: the journal is busy,
/// cannot be read strictly (an unfinished record included), holds damaged
/// steer evidence, or holds no console steer of `id` that pauses or ended;
/// or the append failed.
pub(crate) fn close_steer(dir: &Path, id: &str) -> Result<(), String> {
    use tracked::SteerPhase;
    let line = tracked::steer_line(tracked::STEER_CLOSED_ACTION, id, "steer", "", false);
    store::open(dir)
        .append_event_checked(&line, || {
            let mut held = crate::events::Held::default();
            let events = super::snapshot_in(&mut held, dir)?;
            // Damaged evidence of either origin refuses, as the admission does.
            steer_outcome(&held, &events, id)?;
            let steers = super::steers_of(&held, &events, tracked::SteerOrigin::Console)?;
            match steers.states.get(id).map(|state| &state.phase) {
                Some(SteerPhase::Live(_) | SteerPhase::Conflict) => Ok(true),
                Some(SteerPhase::Closed | SteerPhase::Sent) => Ok(false),
                Some(SteerPhase::None | SteerPhase::Withdrawn) | None => Err(format!(
                    "the journal holds no paused steer of {id} from this console"
                )),
            }
        })
        .map(drop)
}

/// The shared receipt doubt used by both submission and durable lane rows.
pub(super) fn uncertain(event: &Event) -> bool {
    event.unverifiable.is_some() || tracked::summary_is_unconfirmed(event.summary.as_deref())
}

/// The kept draft as promotion finds it: never acted on, only shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Draft {
    Nothing,
    Kept(Vec<u8>),
    /// Exclusively claimed from an earlier instance; consent fills only.
    Offer(Vec<u8>),
    /// Why the kept draft is not put back.
    Refused(String),
}

/// The session's kept draft, by the store's bounded read: a plain read, no
/// lock, so a submit still in flight can leave a line that is already sent.
#[must_use]
pub fn restore(dir: &Path) -> Draft {
    restored(store::open(dir).console_draft(), false)
}

/// What `record` recovers for its composer, never a line a busy steer may
/// have typed ([`unsteered`]).
pub(crate) fn recover(record: &store::DraftRecord) -> Draft {
    let dir = record.dir();
    let (read, offered) = record.recover_where(&|bytes: &[u8]| unsteered(dir.as_deref(), bytes));
    restored(read, offered)
}

/// What a composer finds when it takes the input: this process's own kept
/// line, else the oldest orphan, claimed for an offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    Claimed(store::Claim),
    /// A modern composer file with no seat prefix never entered delivery.
    Unsent(store::Claim),
    Draft(Draft),
    /// A line this process returned whose own record stays: the record it
    /// is kept in, and the line.
    Own(String, Vec<u8>),
    /// This record's own line, restored with a claim of its own, so the
    /// verified Send that carries it removes it.
    Restored(store::Claim),
}

/// [`Found`] in `record`'s session: a claim only while `record` holds no
/// line of its own, so one offer stands at a time. Every arm passes the same
/// [`unsteered`] check, which reads the journal once per candidate after its
/// hold, so no line a busy steer may have typed is claimed, offered or kept.
pub(crate) fn find(record: &store::DraftRecord) -> Found {
    let dir = record.dir();
    let keep = |bytes: &[u8]| unsteered(dir.as_deref(), bytes);
    match next_offer(record) {
        Ok(Some(found)) => found,
        Ok(None) => match record.claim_own_where(&keep) {
            Ok(Some(own)) => Found::Restored(own),
            _ => Found::Draft(recover(record)),
        },
        // A kept draft that cannot be claimed names its own fault when the
        // recovery read sees one (over the cap, not a regular file).
        Err(why) => match recover(record) {
            refused @ Draft::Refused(_) => Found::Draft(refused),
            _ => Found::Draft(Draft::Refused(format!(
                "the kept draft could not be claimed ({why}) and was not restored"
            ))),
        },
    }
}

/// The oldest orphan of `record`'s session claimed for a later offer, past
/// every line a busy steer may have typed ([`unsteered`]).
///
/// # Errors
///
/// As [`store::DraftRecord::claim_next`].
pub(crate) fn next_offer(record: &store::DraftRecord) -> std::io::Result<Option<Found>> {
    let dir = record.dir();
    let claim = record.claim_next_where(&|bytes| unsteered(dir.as_deref(), bytes))?;
    Ok(claim.map(|(claim, legacy)| {
        if legacy || claim.bytes.starts_with(b"@") {
            Found::Claimed(claim)
        } else {
            Found::Unsent(claim)
        }
    }))
}

fn restored(read: Result<SourceRead, Oversized>, offered: bool) -> Draft {
    let no = |what: String| Draft::Refused(format!("the kept draft {what} and was not restored"));
    match read {
        Ok(SourceRead::Absent) => Draft::Nothing,
        Ok(SourceRead::Ready(bytes)) if bytes.is_empty() => Draft::Nothing,
        Ok(SourceRead::Ready(bytes)) if offered => Draft::Offer(bytes),
        Ok(SourceRead::Ready(bytes)) => Draft::Kept(bytes),
        Ok(SourceRead::Invalid(what)) => no(format!("is not a regular file ({what})")),
        Ok(SourceRead::Unreadable(why)) => no(format!("could not be read ({why})")),
        Err(Oversized) => no(format!("is over {} bytes", store::CONSOLE_DRAFT_CAP)),
    }
}

/// One process identity, with one lifetime hold per touched session incarnation.
/// Browsing keeps these holds until a replacement is positively proven. An
/// exec/restart mints a new identity, so the old process's durable records become
/// orphans subject to the normal offer. The process's waiting messages live
/// here too: one queue per process, started at its first Send.
pub(crate) struct Recovery {
    instance: String,
    records: std::collections::BTreeMap<std::path::PathBuf, Arc<store::DraftRecord>>,
    /// The waiting messages' records and this process's composer records.
    live: Arc<super::queue::Live>,
    queue: Option<super::queue::Queue>,
    /// A chat that a launch opened takes no kept line until someone looks.
    pub(crate) parked: bool,
}

impl Default for Recovery {
    fn default() -> Self {
        Self::new(crate::launch::generate_uuid())
    }
}

impl Recovery {
    /// A chat's own: `parked` when a launch opened it and nobody looked yet.
    pub(crate) fn chat(parked: bool) -> Self {
        Self {
            parked,
            ..Self::default()
        }
    }

    /// Only the app moves a claimed unsent text to its own checkpoint.
    /// Chat keeps a plain offer on its writer, so it keeps the unsent
    /// classification. A chat killed over a legacy offer loses that warning.
    pub(crate) fn app() -> Self {
        Self::new(store::DraftRecord::writer_instance(
            crate::launch::generate_uuid(),
        ))
    }

    fn new(instance: String) -> Self {
        Self {
            instance,
            records: std::collections::BTreeMap::default(),
            live: super::queue::Live::new(),
            queue: None,
            parked: false,
        }
    }

    /// Save a composer in the records it already carries. Look up only
    /// established holds. Opening another one could delay a takeover.
    pub(crate) fn checkpoint(
        &self,
        file: &store::DraftRecord,
        input: &mut super::input::Input,
        wait: std::time::Duration,
    ) -> Result<bool, String> {
        let dir = file.dir().ok_or("no draft directory")?;
        let bytes = input.saved_bytes();
        let carried = input.draft_provenance();
        let offered = if let Some(claim) = &mut carried.claim {
            let writer = self.records.get(&dir).ok_or("the offered record is gone")?;
            Some((writer.as_ref(), claim))
        } else {
            None
        };
        self.live.with_returned(&dir, &carried.supersedes, |held| {
            let own = offered.is_none() && held.is_empty() && !bytes.is_empty();
            file.checkpoint(bytes, offered, held, wait)
                .map(|()| own)
                .map_err(|why| why.to_string())
        })
    }

    /// This process's waiting messages, started now if they were not yet.
    pub(crate) fn queue(&mut self) -> &super::queue::Queue {
        let live = &self.live;
        self.queue
            .get_or_insert_with(|| super::queue::Queue::start(Arc::clone(live) as _))
    }

    /// What an empty composer of session `record` takes: a line this process
    /// returned there first, else [`find`]'s choice.
    pub(crate) fn find(&self, record: &store::DraftRecord) -> Found {
        let dir = record.dir();
        let own = self
            .queue
            .as_ref()
            .zip(dir)
            .and_then(|(queue, dir)| queue.kept(&dir));
        match own {
            Some((kept, line)) => Found::Own(kept, line),
            None => find(record),
        }
    }

    /// Carry every waiting line's ask through `carry` instead of the tracked
    /// path: the app's test seam.
    #[cfg(test)]
    pub(crate) fn carry_with(&self, carry: super::queue::TestCarry) {
        self.live.carry_with(carry);
    }

    /// This process's waiting messages, once a Send started them.
    pub(crate) fn queued(&self) -> Option<&super::queue::Queue> {
        self.queue.as_ref()
    }

    pub(crate) fn record(&mut self, dir: &Path) -> Result<Arc<store::DraftRecord>, String> {
        let stale = self
            .records
            .get(dir)
            .filter(|record| record.is_current() == Some(false))
            .cloned();
        if let Some(stale) = stale {
            // Drop every Arc this process keeps of the stale record before
            // reopening the same instance: the last one holds its lifetime
            // lock. Unknown identity keeps its cached hold and fails the
            // mutation-time proof.
            self.records.remove(dir);
            self.live.evict(&stale);
        }
        if let Some(record) = self.records.get(dir) {
            return Ok(Arc::clone(record));
        }
        let record = match self.moved_record(dir)? {
            Some(moved) => moved,
            None => Arc::new(
                store::DraftRecord::open(dir, &self.instance).map_err(|why| why.to_string())?,
            ),
        };
        self.live.adopt(&record);
        self.records.insert(dir.to_owned(), Arc::clone(&record));
        Ok(record)
    }

    /// A rename moves the lock with the directory. Reopen would contend
    /// with our own hold. If a delivery still borrows it, retry on next use.
    fn moved_record(&mut self, dir: &Path) -> Result<Option<Arc<store::DraftRecord>>, String> {
        let now = store::DraftIncarnation::read(dir).map_err(|why| why.to_string())?;
        let prior = self
            .records
            .iter()
            .find_map(|(path, record)| (record.incarnation() == &now).then(|| path.clone()));
        let Some((old, mut record)) = prior.and_then(|path| self.records.remove_entry(&path))
        else {
            return Ok(None);
        };
        self.live.evict(&record);
        if Arc::get_mut(&mut record).is_some_and(|held| held.follow(dir)) {
            return Ok(Some(record));
        }
        self.live.adopt(&record);
        self.records.insert(old, record);
        Err("the draft is still moving, retry the send".to_owned())
    }
}

/// Carry `raw`, the composer's literal bytes kept as the draft, to a seat as
/// console ask `id`; only [`Outcome::Sent`] clears the draft.
///
/// # Errors
///
/// Why nothing was delivered.
pub fn submit(
    dir: &Path,
    session: &str,
    raw: &[u8],
    id: &str,
    owns: impl FnOnce() -> Result<(), String>,
    deliver: impl FnOnce() -> String,
) -> Result<Outcome, String> {
    submit_held(
        &mut crate::events::Held::default(),
        dir,
        session,
        raw,
        id,
        owns,
        deliver,
    )
}

pub(crate) fn submit_held(
    held: &mut crate::events::Held,
    dir: &Path,
    session: &str,
    raw: &[u8],
    id: &str,
    owns: impl FnOnce() -> Result<(), String>,
    deliver: impl FnOnce() -> String,
) -> Result<Outcome, String> {
    let admitted = admit(held, dir, session, raw, owns)?;
    Ok(admitted.finish(held, id, deliver))
}

/// A submit past its admission: the console admission lock is held, the
/// ownership proven, the draft kept and the open-ask cap passed. Dropping it
/// lets the lock go; only [`Admitted::finish`] carries the ask.
pub(crate) struct Admitted {
    dir: std::path::PathBuf,
    /// The exact record this admission kept; its lifetime travels with Flight.
    draft: Option<Kept>,
    _lock: std::fs::File,
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the waiting queue keeps each line in a record of its own; the admission tests still keep drafts in one"
    )
)]
enum Kept {
    Legacy(store::SessionStore),
    Instance(Arc<store::DraftRecord>),
    Redirect(Arc<store::DraftRecord>),
}

impl Kept {
    fn publish(&self, raw: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Legacy(store) => store.publish_console_draft(raw),
            Self::Instance(record) | Self::Redirect(record) => record.publish(raw),
        }
    }

    fn clear(&self) -> std::io::Result<()> {
        match self {
            Self::Legacy(store) => store.clear_console_draft(),
            Self::Instance(record) | Self::Redirect(record) => record.clear(),
        }
    }
}

/// Everything a submit proves before anything is delivered: the admission
/// lock, `owns`, the kept draft and the open-ask cap, in that order.
///
/// # Errors
///
/// Why nothing may be delivered.
pub(crate) fn admit(
    held: &mut crate::events::Held,
    dir: &Path,
    session: &str,
    raw: &[u8],
    owns: impl FnOnce() -> Result<(), String>,
) -> Result<Admitted, String> {
    let lock = admission(dir)?;
    admit_kept(
        held,
        dir,
        session,
        raw,
        owns,
        Kept::Legacy(store::open(dir)),
        lock,
    )
}

/// A submit kept in `record` under an admission lock the caller already
/// holds. The waiting queue keeps each line in a record of its own, so only
/// the admission's own tests still keep a draft this way.
#[cfg(test)]
pub(crate) fn admit_record_locked(
    held: &mut crate::events::Held,
    dir: &Path,
    session: &str,
    raw: &[u8],
    owns: impl FnOnce() -> Result<(), String>,
    (record, redirect): (Arc<store::DraftRecord>, bool),
    lock: std::fs::File,
) -> Result<Admitted, String> {
    let kept = if redirect {
        Kept::Redirect(record)
    } else {
        Kept::Instance(record)
    };
    admit_kept(held, dir, session, raw, owns, kept, lock)
}

/// The ONE cap: below `limit` console asks open and not yet accepted in
/// `session`'s journal, or a refusal naming that count, the limit, how many
/// open asks their seat accepted, and every counted id, oldest first. An ask
/// counts until its seat sends a proving `accept`
/// ([`crate::session::chatasks::accepted_asks`]). The owner's limit is
/// [`OPEN_CAP`], a relay's [`RELAY_CAP`] over the same count.
fn cap(events: &[Event], session: &str, limit: usize) -> Result<(), String> {
    let (counted, accepted) = chatasks::blocking_asks(events, session);
    if counted.len() < limit {
        return Ok(());
    }
    let relay = if limit < OPEN_CAP {
        "; relay leaves one owner slot"
    } else {
        ""
    };
    Err(format!(
        "cap-full: {}/{limit} console asks open, {} accepted; open ids: {}{relay}; owner /close can withdraw an ask",
        counted.len(),
        accepted,
        counted.join(", ")
    ))
}

/// A relay's admission, under the writer lease and admission lock its caller
/// holds: `owns` re-proves, then the relay cap. It keeps no draft. A full cap
/// that refuses the owner's words to `owner` is recorded for that lead.
///
/// # Errors
///
/// Why nothing may be delivered: `owns`'s own reason, a journal that does not
/// read as `journal`, a full cap as `cap-full` with its sentence whole.
pub(crate) fn admit_relay(
    held: &mut crate::events::Held,
    dir: &Path,
    session: &str,
    owner: Option<&lane::Seat>,
    owns: impl FnOnce() -> Result<(), Reason>,
) -> Result<(), Reason> {
    owns()?;
    let events =
        super::snapshot_in(held, dir).map_err(|why| Reason::new(ReasonClass::Journal, why))?;
    // The cap's sentence already begins `cap-full: `; the class is the arm,
    // the sentence stays the arm's own.
    cap(&events, session, RELAY_CAP).map_err(|mut why| {
        if let Some(seat) = owner
            && let Err(gap) =
                chatasks::record_refusal(dir, session, (&seat.slot, &seat.name), &events)
        {
            why = format!("{why}; {} gets no notice: {gap}", seat.name);
        }
        Reason::new(ReasonClass::CapFull, why)
    })
}

fn admit_kept(
    held: &mut crate::events::Held,
    dir: &Path,
    session: &str,
    raw: &[u8],
    owns: impl FnOnce() -> Result<(), String>,
    draft: Kept,
    lock: std::fs::File,
) -> Result<Admitted, String> {
    owns()?;
    let publish = || {
        draft
            .publish(raw)
            .map_err(|why| format!("the draft could not be kept ({why})"))
    };
    // A refused redirect goes back to its source, so only a successful
    // admission can leave a recovery draft at the destination.
    let sending_elsewhere = matches!(draft, Kept::Redirect(_));
    if !sending_elsewhere {
        publish()?;
    }
    let events = super::snapshot_in(held, dir)?;
    cap(&events, session, OPEN_CAP)?;
    if sending_elsewhere {
        publish()?;
    }
    Ok(Admitted {
        dir: dir.to_owned(),
        draft: Some(draft),
        _lock: lock,
    })
}

/// What an external writer's admission found: the ask still to carry, or the
/// one this journal already records under the same request id.
pub(crate) enum Admission {
    Fresh(Admitted),
    Recorded(Outcome),
}

/// The admission of an external writer's ask `id` — one with no composer and
/// so no draft: the admission lock and `owns` as [`admit`] proves them, then
/// an ask this journal already records under `id` is answered from that record
/// BEFORE the open-ask cap, so a replay of the same ask never carries it twice.
/// A record that is only `delivery-abandoned` is carried again.
///
/// # Errors
///
/// Why nothing may be delivered.
pub(crate) fn admit_external(
    held: &mut crate::events::Held,
    dir: &Path,
    session: &str,
    id: &str,
    owns: impl FnOnce() -> Result<(), String>,
) -> Result<Admission, String> {
    let lock = admission(dir)?;
    admit_external_locked(held, dir, session, id, owns, lock)
}

/// [`admit_external`] under the admission lock `lock` the caller already
/// holds: a queued attempt takes it without waiting.
///
/// # Errors
///
/// Why nothing may be delivered; a full cap says `cap-full:` first.
pub(crate) fn admit_external_locked(
    held: &mut crate::events::Held,
    dir: &Path,
    session: &str,
    id: &str,
    owns: impl FnOnce() -> Result<(), String>,
    lock: std::fs::File,
) -> Result<Admission, String> {
    owns()?;
    let events = super::snapshot_in(held, dir)?;
    // A busy steer of the id, by either origin and from this same read, is
    // never carried again: whatever its rows say, a paste may have landed.
    if let Some(outcome) = steer_outcome(held, &events, id)? {
        return Ok(Admission::Recorded(outcome));
    }
    let recorded = events.iter().any(|event| {
        event.actor == tracked::CONSOLE_SINK
            && event.action == tracked::Kind::Ask.action()
            && event.reference.as_deref() == Some(id)
    });
    if recorded {
        return Ok(Admission::Recorded(read_back(&events, id, "")));
    }
    cap(&events, session, OPEN_CAP)?;
    Ok(Admission::Fresh(Admitted {
        dir: dir.to_owned(),
        draft: None,
        _lock: lock,
    }))
}

impl Admitted {
    /// Deliver the ask `id` and read back what became of it, under the lock
    /// taken at admission. A confirmed send clears the draft this admission kept.
    pub(crate) fn finish(
        self,
        held: &mut crate::events::Held,
        id: &str,
        deliver: impl FnOnce() -> String,
    ) -> Outcome {
        self.finish_with_receipt(held, id, || (deliver(), None))
            .outcome
    }

    /// A definite delivery refusal may be returned to the originating
    /// composer once the destination has released its recovery copy.
    pub(crate) fn finish_with_receipt(
        self,
        held: &mut crate::events::Held,
        id: &str,
        deliver: impl FnOnce() -> (String, Option<tracked::Receipt>),
    ) -> Finished {
        let (said, receipt) = deliver();
        let outcome = match super::complete_in(held, &self.dir) {
            Ok((events, unfinished)) => match steered_back(held, &events, id, &said) {
                // No committed record: the unfinished line may be it.
                Outcome::Unknown(id, _) if unfinished => {
                    Outcome::Unknown(id, super::PARTIAL_RECORD.to_owned())
                }
                found => found,
            },
            Err(why) => Outcome::Unknown(id.to_owned(), why),
        };
        let definitive = receipt.map_or_else(
            || matches!(outcome, Outcome::NotDelivered(_)),
            |receipt| receipt == tracked::Receipt::NotDelivered,
        );
        let (outcome, refusal) = match (outcome, self.draft) {
            (Outcome::Sent(id, None), Some(draft)) => {
                let kept = draft
                    .clear()
                    .err()
                    .map(|why| format!("the draft is kept ({why})"));
                (Outcome::Sent(id, kept), None)
            }
            (Outcome::NotDelivered(id), Some(Kept::Redirect(_)))
                if receipt == Some(tracked::Receipt::Uncertain) =>
            {
                (Outcome::Uncertain(id), None)
            }
            (Outcome::Unknown(..) | Outcome::NotDelivered(_), Some(draft @ Kept::Redirect(_)))
                if definitive =>
            {
                match draft.clear() {
                    Ok(()) => {
                        let why = if said.trim().is_empty() {
                            "nothing was delivered"
                        } else {
                            said.trim()
                        };
                        (Outcome::NotDelivered(id.to_owned()), Some(why.to_owned()))
                    }
                    Err(why) => (
                        Outcome::Unknown(
                            id.to_owned(),
                            format!("the draft is kept at the destination ({why})"),
                        ),
                        None,
                    ),
                }
            }
            (outcome, _) => (outcome, None),
        };
        Finished { outcome, refusal }
    }
}

pub(crate) struct Finished {
    pub(crate) outcome: Outcome,
    /// A redirect's definite refusal, given back to its origin.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "only a kept redirect draft refuses; the admission tests still keep one"
        )
    )]
    pub(crate) refusal: Option<String>,
}

/// `/close [id]` under the same admission and ownership as a submit.
///
/// # Errors
///
/// Why nothing was closed.
pub fn close_owned(
    dir: &Path,
    session: &str,
    which: Option<&str>,
    owns: impl FnOnce() -> Result<(), String>,
) -> Result<super::Closed, String> {
    close_owned_held(
        &mut crate::events::Held::default(),
        dir,
        session,
        which,
        owns,
    )
}

pub(crate) fn close_owned_held(
    held: &mut crate::events::Held,
    dir: &Path,
    session: &str,
    which: Option<&str>,
    owns: impl FnOnce() -> Result<(), String>,
) -> Result<super::Closed, String> {
    let lock = admission(dir)?;
    close_owned_locked(held, dir, session, which, owns, lock)
}

/// [`close_owned_held`] under an admission lock the caller already holds.
pub(crate) fn close_owned_locked(
    held: &mut crate::events::Held,
    dir: &Path,
    session: &str,
    which: Option<&str>,
    owns: impl FnOnce() -> Result<(), String>,
    _lock: std::fs::File,
) -> Result<super::Closed, String> {
    owns()?;
    super::close_held(held, dir, session, which)
}

fn admission(dir: &Path) -> Result<std::fs::File, String> {
    let held = store::open(dir).console_admission();
    held.map_err(|why| format!("the chat admission lock is not free ({why})"))
}

#[cfg(test)]
pub(in crate::l5_ui::console) mod tests {
    use super::{Draft, Outcome, close_owned, owner, restore, submit};
    use crate::store::{self, SourceRead};
    use crate::tmux::WindowPane;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use std::time::Duration;

    const U: &str = "0199c0de-bbbb-4890-abcd-ef0123456789";
    const NEW: &str = "ae-20260930T060500Z-000000ff";

    /// A pane whose indexes are its ids' numbers: `%3` in `@2` is (2, 3).
    pub(in crate::l5_ui::console) fn pane(
        id: &str,
        window: &str,
        console: Option<&str>,
        dead: bool,
    ) -> WindowPane {
        WindowPane {
            pane_id: id.to_owned(),
            window_id: window.to_owned(),
            theme: String::new(),
            reader_src: None,
            console: console.map(str::to_owned),
            dead,
            window_index: window[1..].parse().unwrap(),
            pane_index: id[1..].parse().unwrap(),
            agent: None,
        }
    }

    /// A scratch session directory holding console asks `1..=open`.
    fn session(tag: &str, open: u32) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ae-submit-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        (1..=open).for_each(|n| append(&dir, &ask(&id(n), "q")));
        dir
    }

    fn id(n: u32) -> String {
        format!("ae-20260930T060000Z-{n:08x}")
    }

    /// The console's ask `id` to `lead` in `main`, pane `%1`.
    fn ask(id: &str, summary: &str) -> String {
        format!(
            r#"{{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"{id}","target_slot":"main","target_session":"s","target_server":"/t","target_pane":"%1","target_session_uuid":"{U}","summary":"{summary}"}}
"#
        )
    }

    /// `lead`'s reply to `id` from pane `%9`, which the ask did not reach.
    fn stale(id: &str) -> String {
        format!(
            r#"{{"ts":"2026-09-30T06:01:00Z","actor":"lead","action":"reply","target":"console:local","ref":"{id}","actor_slot":"main","actor_session":"s","caller_server":"/t","caller_pane":"%9","caller_session_uuid":"{U}"}}
"#
        )
    }

    fn append(dir: &Path, line: &str) {
        store::open(dir).append_event(line).unwrap();
    }

    fn draft(dir: &Path) -> SourceRead {
        store::open(dir).console_draft().unwrap()
    }

    fn journal(dir: &Path) -> Vec<u8> {
        store::open(dir).container()
    }

    /// A submit of ask `NEW` by the console that owns the input.
    fn run(dir: &Path, raw: &[u8], deliver: impl FnOnce() -> String) -> Result<Outcome, String> {
        submit(dir, "s", raw, NEW, || Ok(()), deliver)
    }

    /// A delivery that lands `records` and says `said`.
    fn lands<'a>(dir: &'a Path, records: &'a str, said: &'a str) -> impl FnOnce() -> String + 'a {
        move || {
            append(dir, records);
            said.to_owned()
        }
    }

    fn never() -> String {
        panic!("nothing is delivered past a refusal")
    }

    #[test]
    fn redirect_recovery_returns_only_a_definitely_unsent_draft() {
        let dir = session("redirect-receipt", 0);
        let record = super::Recovery::default().record(&dir).unwrap();
        let mut held = crate::events::Held::default();
        let draft = b"@lead choose D44";
        let admit = |held: &mut crate::events::Held| {
            let lock = store::open(&dir).console_admission().unwrap();
            super::admit_record_locked(
                held,
                &dir,
                "s",
                draft,
                || Ok(()),
                (std::sync::Arc::clone(&record), true),
                lock,
            )
            .unwrap()
        };
        let receipt = crate::tracked::Receipt::Uncertain;
        let finished = admit(&mut held).finish_with_receipt(&mut held, NEW, || {
            ("submit unconfirmed".into(), Some(receipt))
        });
        assert_eq!(finished.refusal, None);
        assert!(matches!(finished.outcome, Outcome::Unknown(..)));
        assert_eq!(super::recover(&record), Draft::Kept(draft.to_vec()));

        let abandoned = ask(NEW, "notice left in input")
            .replace(r#""action":"ask""#, r#""action":"delivery-abandoned""#);
        let finished = admit(&mut held).finish_with_receipt(&mut held, NEW, || {
            append(&dir, &abandoned);
            ("notice submit unconfirmed".into(), Some(receipt))
        });
        assert_eq!(finished.refusal, None);
        assert_eq!(finished.outcome, Outcome::Uncertain(NEW.into()));
        assert_eq!(super::recover(&record), Draft::Kept(draft.to_vec()));

        let receipt = crate::tracked::Receipt::NotDelivered;
        let finished = admit(&mut held)
            .finish_with_receipt(&mut held, NEW, || ("role changed".into(), Some(receipt)));
        assert_eq!(finished.refusal.as_deref(), Some("role changed"));
        assert_eq!(finished.outcome, Outcome::NotDelivered(NEW.into()));
        assert_eq!(super::recover(&record), Draft::Nothing);
        drop(record);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kept_draft_comes_back_whole_or_as_a_named_refusal_and_never_changes() {
        let dir = session("restore", 0);
        let path = dir.join(store::CONSOLE_DRAFT);
        let no = |what: &str| Draft::Refused(format!("the kept draft {what} and was not restored"));
        assert_eq!(restore(&dir), Draft::Nothing, "none kept");
        fs::write(&path, b"").unwrap();
        assert_eq!(restore(&dir), Draft::Nothing, "an empty file");
        fs::write(&path, b"@colead a\nb").unwrap();
        assert_eq!(restore(&dir), Draft::Kept(b"@colead a\nb".to_vec()));
        let cap = usize::try_from(store::CONSOLE_DRAFT_CAP).unwrap();
        fs::write(&path, vec![b'x'; cap]).unwrap();
        assert!(matches!(restore(&dir), Draft::Kept(bytes) if bytes.len() == cap));
        fs::write(&path, vec![b'x'; cap + 1]).unwrap();
        assert_eq!(restore(&dir), no("is over 65536 bytes"));
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_eq!(restore(&dir), no("is not a regular file (a directory)"));
        fs::remove_dir(&path).unwrap();
        fs::write(&path, b"kept").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o0)).unwrap();
        let got = restore(&dir);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            matches!(&got, Draft::Refused(why) if why.starts_with("the kept draft could not be read (")),
            "{got:?}"
        );
        assert_eq!(
            draft(&dir),
            SourceRead::Ready(b"kept".to_vec()),
            "a read changes nothing"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_first_live_console_takes_input_and_every_other_says_why_not() {
        let (lead, late) = (
            pane("%1", "@0", None, false),
            pane("%7", "@5", Some(U), false),
        );
        let (first, dead) = (
            pane("%3", "@2", Some(U), false),
            pane("%2", "@1", Some(U), true),
        );
        let foreign = pane("%4", "@0", Some("other"), false);
        let panes = [lead.clone(), late.clone(), first, dead.clone(), foreign];
        let refused = |why: &str| Err(why.to_owned());
        let owned = refused("input owned by window @2");
        assert_eq!(owner(&panes, Some("%3"), U, U), Ok(()));
        assert_eq!(owner(&panes, Some("%7"), U, U), owned);
        assert_eq!(
            owner(&panes, Some("%1"), U, U),
            owned,
            "an unstamped console"
        );
        assert_eq!(owner(&[lead.clone(), late, dead], Some("%7"), U, U), Ok(()));
        let unnamed = "this chat cannot name its own pane, so it takes no input";
        assert_eq!(owner(&panes, None, U, U), refused(unnamed));
        let gap =
            "the session id in its meta is not the one tmux carries, so this chat takes no input";
        for (stamp, bound) in [(U, ""), (U, "other"), ("", U)] {
            assert_eq!(
                owner(&panes, Some("%3"), stamp, bound),
                refused(gap),
                "{stamp:?} {bound:?}"
            );
        }
        let none = refused("no live chat window holds this session");
        assert_eq!(owner(&[lead], Some("%1"), U, U), none);
    }

    #[test]
    fn an_eleventh_ask_is_refused_naming_the_ten_open_and_every_refusal_keeps_the_raw_draft() {
        let dir = session("eleventh", 10);
        append(&dir, &stale(&id(1)));
        let (raw, before) = (b"@colead first line\nsecond line".as_slice(), journal(&dir));
        let full = run(&dir, raw, never).expect_err("a stale reply is not the answer");
        assert!(full.contains("cap-full: 10/10"), "{full}");
        for n in 1..=10 {
            assert!(full.contains(&id(n)), "missing open id {}: {full}", id(n));
        }
        let kept = (before.clone(), SourceRead::Ready(raw.to_vec()));
        assert_eq!((journal(&dir), draft(&dir)), kept);
        let owned = || Err("input owned by window @2".to_owned());
        assert_eq!(
            submit(&dir, "s", b"newer", NEW, owned, never).map(drop),
            owned()
        );
        assert_eq!(
            close_owned(&dir, "s", Some(&id(2)), owned).map(drop),
            owned()
        );
        assert_eq!(
            (journal(&dir), draft(&dir)),
            kept,
            "a read-only console changes nothing"
        );
        let events = dir.join("events.jsonl");
        let strict: [(&[u8], &str, u32); 3] = [
            (b"{\"ts\"", "the journal ends in a partial record", 0o600),
            (b"{not json\n", "journal line 1 is not a record", 0o600),
            (b"{}\n", "the journal is unreadable", 0),
        ];
        for (bytes, why, mode) in strict {
            fs::write(&events, bytes).unwrap();
            fs::set_permissions(&events, fs::Permissions::from_mode(mode)).unwrap();
            let got = run(&dir, bytes, never);
            fs::set_permissions(&events, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(
                got.as_ref().is_err_and(|got| got.starts_with(why)),
                "{got:?}"
            );
            assert_eq!(draft(&dir), SourceRead::Ready(bytes.to_vec()), "{why}");
        }
        fs::write(&events, &before).unwrap();
        let closed = close_owned(&dir, "s", Some(&id(2)), || Ok(()));
        assert_eq!(
            closed.map(|closed| (closed.id, closed.summary)),
            Ok((id(2), "q".to_owned()))
        );
        let sent = run(&dir, raw, lands(&dir, &ask(NEW, "q"), ""));
        assert_eq!(
            sent,
            Ok(Outcome::Sent(NEW.to_owned(), None)),
            "a close frees a slot"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// What the delivery helpers journal themselves for an ask that never
    /// landed — a deferral abandoned, a notice never proven on screen — reads
    /// back as NOT delivered with the draft kept: the writer's action is the
    /// reader's, and neither is spelled here.
    #[test]
    fn what_the_helpers_journal_for_an_undelivered_ask_reads_back_as_not_delivered() {
        use crate::deliver::{DeferHeld, Failure};
        let failures = [
            Failure::Abandoned {
                held: DeferHeld::ComposerOccupied,
            },
            Failure::Unconfirmed {
                body_file: "/m/notice.txt".to_owned(),
                framed: "framed".to_owned(),
                notice: true,
            },
        ];
        for failure in failures {
            let dir = session("undelivered", 0);
            let got = run(&dir, b"kept", || {
                let fields = crate::tracked::EventFields {
                    ts: crate::time::Timestamp::parse("2026-09-30T06:05:00Z").unwrap(),
                    actor: crate::tracked::CONSOLE_SINK,
                    action: "ask",
                    target: "lead",
                    reference: NEW,
                    actor_slot: "",
                    actor_session: "s",
                    target_slot: "main",
                    target_session: "s",
                    actor_session_id: "",
                    target_session_id: "",
                    target_server: "/t",
                    target_pane: "%1",
                    target_session_uuid: U,
                    caller_server: "",
                    caller_pane: "",
                    caller_session_uuid: "",
                    identity_gap: "",
                    summary: "q",
                    body_file: "",
                };
                let mut said = Vec::new();
                crate::tracked::record_tracked_delivery(
                    &dir,
                    &fields,
                    Err(failure),
                    None,
                    &mut said,
                )
                .unwrap();
                String::from_utf8(said).unwrap()
            });
            assert_eq!(got, Ok(Outcome::NotDelivered(NEW.to_owned())));
            assert_eq!(draft(&dir), SourceRead::Ready(b"kept".to_vec()));
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn writer_receipts_keep_unverifiable_asks_uncertain_and_recoverable() {
        use crate::deliver::{DeliveryVerification, Unverifiable};
        use crate::events::Event;
        use crate::tracked::{EventFields, delivery_event_line};

        let fields = EventFields::new(
            crate::time::Timestamp::parse("2026-09-30T06:00:00Z").unwrap(),
            "console:local",
            "ask",
            "lead",
            NEW,
            "",
            "s",
            "main",
            "s",
            "q",
            "",
        );
        let cases = [
            (
                DeliveryVerification::Verified,
                Outcome::Sent(NEW.to_owned(), None),
            ),
            (
                DeliveryVerification::Unverifiable(Unverifiable::Unmodelled),
                Outcome::Uncertain(NEW.to_owned()),
            ),
            (
                DeliveryVerification::Unverifiable(Unverifiable::CaptureUnreadable),
                Outcome::Uncertain(NEW.to_owned()),
            ),
            (
                DeliveryVerification::Unverifiable(Unverifiable::PaneUnparseable),
                Outcome::Uncertain(NEW.to_owned()),
            ),
            (
                DeliveryVerification::Unverifiable(Unverifiable::Unconfirmed),
                Outcome::Uncertain(NEW.to_owned()),
            ),
        ];
        for (n, (verification, want)) in cases.into_iter().enumerate() {
            let line = delivery_event_line(&fields, verification, false);
            let event = Event::parse_line(&line).unwrap();
            assert_eq!(
                super::read_back(std::slice::from_ref(&event), NEW, ""),
                want
            );
            let items = super::lane::thread_items(&[event]);
            assert!(
                matches!(items[0].kind, super::lane::Kind::Asked { uncertain, .. }
                if uncertain == (n != 0))
            );
            let dir = session(&format!("writer-{n}"), 0);
            let got = run(&dir, b"recovery bytes", lands(&dir, &line, "")).unwrap();
            assert_eq!(got, want);
            assert_eq!(
                draft(&dir),
                if n == 0 {
                    SourceRead::Absent
                } else {
                    SourceRead::Ready(b"recovery bytes".to_vec())
                }
            );
            let cue = crate::console::input::outcome_line(&got, "lead");
            assert_eq!(
                cue,
                if n == 0 {
                    "sent"
                } else {
                    "uncertain: check lead pane (prefix H)"
                }
            );
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn damaged_unverifiable_receipts_never_claim_sent_or_clear_the_draft() {
        let dir = session("damaged-receipt", 0);
        for marker in [
            "null",
            "7",
            "true",
            "[]",
            "{}",
            "\"",
            "\"\"",
            "\"new-reason\"",
            "\"unmodelled-input\",\"unverifiable\":\"other\"",
        ] {
            let line = ask(NEW, "q").replacen('{', &format!("{{\"unverifiable\":{marker},"), 1);
            fs::write(dir.join("events.jsonl"), "").unwrap();
            let got = run(&dir, b"keep me", lands(&dir, &line, "")).unwrap();
            assert!(
                matches!(got, Outcome::Uncertain(_) | Outcome::Unknown(..)),
                "{marker}: {got:?}"
            );
            assert_eq!(draft(&dir), SourceRead::Ready(b"keep me".to_vec()));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_submit_holds_admission_through_delivery_and_clears_the_draft_only_when_sent() {
        let dir = session("guard", 4);
        let (mut admission, mut journal_free) = (None, false);
        let sent = run(&dir, b"raw", || {
            let held = store::lock(&dir.join(".console-admission.lock"), Duration::ZERO);
            admission = held.err().map(|why| why.kind());
            let events = store::lock_path(&store::open(&dir).events_path());
            journal_free = store::lock(&events, Duration::ZERO).is_ok();
            lands(&dir, &ask(NEW, "q"), "")()
        });
        assert_eq!(sent, Ok(Outcome::Sent(NEW.to_owned(), None)));
        let held = (Some(std::io::ErrorKind::WouldBlock), true);
        assert_eq!(
            (admission, journal_free),
            held,
            "admission held, journal free"
        );
        assert_eq!(draft(&dir), SourceRead::Absent);
        let abandoned =
            ask(NEW, "q").replace(r#""action":"ask""#, r#""action":"delivery-abandoned""#);
        let other = ask(&id(9), "q") + &ask(NEW, "q").replace("console:local", "lead");
        let unknown = |why: &str| Outcome::Unknown(NEW.to_owned(), why.to_owned());
        let cases = [
            (
                ask(NEW, "[unconfirmed] q"),
                "",
                Outcome::Uncertain(NEW.to_owned()),
            ),
            (abandoned, "", Outcome::NotDelivered(NEW.to_owned())),
            (other, "ae: boom\n", unknown("ae: boom")),
            (
                "{\"ts\"".to_owned(),
                "",
                unknown("the journal ends in a partial record"),
            ),
        ];
        for (records, said, want) in cases {
            fs::write(dir.join("events.jsonl"), "").unwrap();
            assert_eq!(run(&dir, b"kept", lands(&dir, &records, said)), Ok(want));
            assert_eq!(draft(&dir), SourceRead::Ready(b"kept".to_vec()));
        }
        fs::write(dir.join("events.jsonl"), "").unwrap();
        let path = dir.join(store::CONSOLE_DRAFT);
        let got = run(&dir, b"kept", || {
            fs::remove_file(&path).unwrap();
            fs::create_dir_all(path.join("in")).unwrap();
            lands(&dir, &ask(NEW, "q"), "")()
        });
        let kept = matches!(&got, Ok(Outcome::Sent(_, Some(why))) if why.starts_with("the draft is kept ("));
        assert!(kept, "{got:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A console on its own thread submitting ask `n`; `first` runs as it delivers.
    fn racer(
        dir: &Path,
        n: u32,
        first: impl FnOnce() + Send + 'static,
    ) -> JoinHandle<Result<Outcome, String>> {
        let dir = dir.to_owned();
        std::thread::spawn(move || {
            submit(
                &dir,
                "s",
                b"raw",
                &id(n),
                || Ok(()),
                || {
                    first();
                    lands(&dir, &ask(&id(n), "q"), "")()
                },
            )
        })
    }

    #[test]
    fn two_consoles_racing_for_the_tenth_slot_deliver_exactly_one() {
        let dir = session("race", 9);
        let ((a_in, a_seen), (go, a_go), (b_in, b_seen)) =
            (mpsc::channel(), mpsc::channel(), mpsc::channel());
        let a = racer(&dir, 10, move || {
            a_in.send(()).unwrap();
            a_go.recv_timeout(Duration::from_secs(30)).unwrap();
        });
        a_seen.recv_timeout(Duration::from_secs(30)).unwrap();
        let b = racer(&dir, 11, move || b_in.send(()).unwrap());
        let early = b_seen.recv_timeout(Duration::from_millis(500));
        assert!(
            early.is_err(),
            "the second delivered while the first held the tenth slot"
        );
        go.send(()).unwrap();
        assert_eq!(a.join().unwrap(), Ok(Outcome::Sent(id(10), None)));
        let b = b.join().unwrap();
        assert!(
            b.as_ref().is_err_and(|why| why.starts_with("cap-full:")),
            "{b:?}"
        );
        assert!(b_seen.try_recv().is_err(), "the second never delivered");
        let _ = fs::remove_dir_all(&dir);
    }

    // Frozen independent acceptance: tgchat-nav, OpenAI GPT-6.1-Sol.
    // Install byte-identically inside src/l5_ui/console/submit.rs::tests.
    #[test]
    fn nav_external_shared_admission_preserves_interactive_draft_even_after_sent() {
        let dir = session("nav-external-draft", 0);
        let kept = b"unfinished app composer text";
        store::open(&dir).publish_console_draft(kept).unwrap();
        let mut held = crate::events::Held::default();
        let admitted = super::admit_external(&mut held, &dir, "s", NEW, || Ok(())).unwrap();
        assert_eq!(draft(&dir), SourceRead::Ready(kept.to_vec()));
        let super::Admission::Fresh(admitted) = admitted else {
            panic!("new external ask was treated as replay");
        };
        let outcome = admitted.finish(&mut held, NEW, || {
            append(&dir, &ask(NEW, "phone question"));
            String::new()
        });
        assert!(matches!(outcome, Outcome::Sent(ref id, _) if id == NEW));
        assert_eq!(
            draft(&dir),
            SourceRead::Ready(kept.to_vec()),
            "external success cleared another composer draft"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nav_recorded_external_ask_replays_without_new_admission_even_at_open_cap() {
        let dir = session(
            "nav-external-replay-cap",
            u32::try_from(super::OPEN_CAP).unwrap(),
        );
        let before = journal(&dir);
        let mut held = crate::events::Held::default();
        let replay = super::admit_external(&mut held, &dir, "s", &id(1), || Ok(())).unwrap();
        assert!(
            matches!(replay, super::Admission::Recorded(_)),
            "recorded ask was admitted for a second delivery"
        );
        assert_eq!(journal(&dir), before, "replay changed shared chat journal");
        let fresh = super::admit_external(&mut held, &dir, "s", NEW, || Ok(()));
        assert!(
            fresh.is_err(),
            "fresh external ask bypassed shared open-ask cap"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nav_external_replay_still_requires_current_ownership_and_preserves_draft() {
        let dir = session("nav-external-refused-owner", 1);
        store::open(&dir)
            .publish_console_draft(b"kept draft")
            .unwrap();
        let before = journal(&dir);
        let mut held = crate::events::Held::default();
        let refused = super::admit_external(&mut held, &dir, "s", &id(1), || {
            Err("session replaced".to_owned())
        });
        assert!(
            matches!(refused, Err(ref why) if why == "session replaced"),
            "recorded request bypassed current ownership"
        );
        assert_eq!(journal(&dir), before);
        assert_eq!(draft(&dir), SourceRead::Ready(b"kept draft".to_vec()));
        fs::remove_dir_all(dir).unwrap();
    }

    /// One console steer row of `id`, as the carry writes it.
    fn steer(action: &str, id: &str, summary: &str) -> String {
        crate::tracked::steer_line(action, id, summary, "", false)
    }

    /// The marker of a busy steer of `id` carrying the record `bytes`.
    fn marker(id: &str, bytes: &[u8]) -> String {
        let digest = crate::install::sha256_hex(bytes);
        let summary = format!("steer 0badc0de {digest}");
        steer(crate::tracked::STEER_INPUT_ACTION, id, &summary)
    }

    #[test]
    fn the_admission_never_carries_an_id_whose_steer_may_have_landed() {
        use crate::tracked::{STEER_CLOSED_ACTION, STEER_WITHDRAWN_ACTION};
        let dir = session("steer-admission", 0);
        let mut held = crate::events::Held::default();
        let mut admit = |id: &str| super::admit_external(&mut held, &dir, "s", id, || Ok(()));
        let steered = |admitted: &Result<super::Admission, String>, id: &str| {
            let Ok(super::Admission::Recorded(Outcome::Steered(got))) = admitted else {
                return false;
            };
            got == id
        };

        append(&dir, &marker(&id(1), b"@lead one"));
        assert!(steered(&admit(&id(1)), &id(1)), "a live marker");
        append(
            &dir,
            &steer(STEER_WITHDRAWN_ACTION, &id(1), "steer 0badc0de"),
        );
        let again = admit(&id(1));
        assert!(
            matches!(again, Ok(super::Admission::Fresh(_))),
            "withdrawn before its paste"
        );
        drop(again);

        append(&dir, &marker(&id(2), b"@lead two"));
        append(&dir, &steer(STEER_CLOSED_ACTION, &id(2), "steer"));
        assert!(steered(&admit(&id(2)), &id(2)), "a closed steer");

        append(&dir, &marker(&id(3), b"@lead three"));
        append(&dir, &marker(&id(3), b"@lead three again"));
        assert!(steered(&admit(&id(3)), &id(3)), "two attempts conflict");

        let web = crate::tracked::steer_line(
            crate::tracked::STEER_INPUT_ACTION,
            &id(4),
            &format!("steer 0badc0de {}", crate::install::sha256_hex(b"web")),
            "",
            true,
        );
        append(&dir, &web);
        assert!(steered(&admit(&id(4)), &id(4)), "a web steer");

        append(&dir, &marker(&id(5), b"@lead five"));
        append(&dir, &ask(&id(5), "q"));
        let sent = admit(&id(5));
        assert!(
            matches!(sent, Ok(super::Admission::Recorded(Outcome::Sent(..)))),
            "its verified opening"
        );

        append(
            &dir,
            &steer(crate::tracked::STEER_INPUT_ACTION, "", "steer 0badc0de"),
        );
        let damaged = admit(NEW);
        assert!(
            matches!(&damaged, Err(why) if why.contains("names no request")),
            "a marker of no request holds every id"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_carry_that_left_its_marker_reads_back_as_steered() {
        let dir = session("steer-read-back", 0);
        let mut held = crate::events::Held::default();
        let admitted = super::admit_external(&mut held, &dir, "s", NEW, || Ok(())).unwrap();
        let super::Admission::Fresh(admitted) = admitted else {
            panic!("a fresh id");
        };
        let outcome = admitted.finish(&mut held, NEW, || {
            append(&dir, &marker(NEW, b"@lead busy"));
            "the paste may have landed".to_owned()
        });
        assert_eq!(outcome, Outcome::Steered(NEW.to_owned()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_line_a_busy_steer_may_have_typed_is_offered_or_claimed() {
        const STEERED: &str = "00000000-0064-7000-8000-000000000001";
        const OTHER: &str = "00000000-0064-7001-8000-000000000001";
        const WRITER: &str = "00000000-0065-7000-8000-000000000001";
        let dir = session("steer-find", 0);
        let orphan = |instance: &str, bytes: &[u8]| {
            let record = store::DraftRecord::open(&dir, instance).unwrap();
            record.publish(bytes).unwrap();
        };
        orphan(STEERED, b"@lead steered words");
        append(&dir, &marker(&id(1), b"@lead steered words"));
        let writer = store::DraftRecord::open(&dir, WRITER).unwrap();
        assert_eq!(super::find(&writer), super::Found::Draft(Draft::Nothing));
        assert!(super::next_offer(&writer).unwrap().is_none());

        orphan(OTHER, b"@lead other words");
        let found = super::find(&writer);
        assert!(
            matches!(&found, super::Found::Claimed(claim) if claim.bytes == b"@lead other words"),
            "{found:?}"
        );
        let left = store::DraftRecord::open(&dir, STEERED).unwrap();
        assert_eq!(
            left.own(),
            Ok(SourceRead::Ready(b"@lead steered words".to_vec())),
            "the steered orphan stays where it is"
        );
        left.retire().unwrap();

        let own = store::DraftRecord::open(&dir, "00000000-0066-7000-8000-000000000001").unwrap();
        own.publish(b"@lead steered words").unwrap();
        let refused = super::find(&own);
        assert!(
            matches!(&refused, super::Found::Draft(Draft::Refused(why)) if why.contains("may have landed")),
            "{refused:?}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_marker_written_after_the_scan_listed_its_record_still_holds_it() {
        const STEERED: &str = "00000000-0064-7000-8000-000000000001";
        const WRITER: &str = "00000000-0065-7000-8000-000000000001";
        let dir = session("steer-late-marker", 0);
        // The sender holds its record's lifetime lock while it runs.
        let sender = store::DraftRecord::open(&dir, STEERED).unwrap();
        sender.publish(b"@lead late").unwrap();
        let writer = store::DraftRecord::open(&dir, WRITER).unwrap();
        // This console lists the record; the sender, still holding it,
        // appends its marker, then dies before its delete, which releases the
        // hold; only then does this console take the hold.
        let (journal, line) = (dir.clone(), marker(&id(1), b"@lead late"));
        let released = std::rc::Rc::new(std::cell::Cell::new(false));
        let mut sender = Some(sender);
        let seen = std::rc::Rc::clone(&released);
        let claimed = store::with_before_hold(
            move |source: &Path| {
                if source.to_string_lossy().ends_with(STEERED)
                    && let Some(sender) = sender.take()
                {
                    append(&journal, &line);
                    drop(sender);
                    seen.set(true);
                }
            },
            || super::next_offer(&writer),
        );
        assert!(released.get(), "the sender held its record until the seam");
        assert!(
            claimed.unwrap().is_none(),
            "the keep read the journal after the hold"
        );
        let left = store::DraftRecord::open(&dir, STEERED).unwrap();
        assert_eq!(left.own(), Ok(SourceRead::Ready(b"@lead late".to_vec())));
        fs::remove_dir_all(dir).unwrap();
    }

    /// One console record of `action` for `id` whose origin member is
    /// `origin` (`None` leaves it out).
    fn row_of(action: &str, id: &str, origin: Option<&str>) -> String {
        let origin = origin.map_or_else(String::new, |origin| format!(r#","origin":{origin}"#));
        format!(
            r#"{{"ts":"2026-09-30T06:00:01Z","actor":"console:local","action":"{action}","target":"lead","ref":"{id}","summary":"q"{origin}}}
"#
        )
    }

    /// Each record of `dir`'s journal as `action:origin`, from one strict
    /// read: what the fixture rows parse as, every one complete.
    fn parsed_rows(dir: &Path) -> Vec<String> {
        let mut held = crate::events::Held::default();
        let (events, unfinished) = super::super::complete_in(&mut held, dir).unwrap();
        assert!(!unfinished, "every fixture row is a complete record");
        assert_eq!(held.origins().len(), events.len());
        events
            .iter()
            .zip(held.origins())
            .map(|(event, origin)| format!("{}:{origin:?}", event.action))
            .collect()
    }

    /// The later rows of another origin, and of a malformed one, that name an
    /// id its own origin's verified opening ended.
    fn foreign(id: &str) -> [String; 3] {
        let web = format!("{:?}", crate::tracked::WEB_ORIGIN);
        let abandoned = crate::tracked::ABANDONED_ACTION;
        let unconfirmed = format!(
            r#"{{"ts":"2026-09-30T06:00:02Z","actor":"console:local","action":"ask","target":"lead","ref":"{id}","summary":"{}","origin":7}}
"#,
            crate::tracked::unconfirmed_summary("q")
        );
        [
            row_of(abandoned, id, Some(&web)),
            row_of(abandoned, id, Some("[1]")),
            unconfirmed,
        ]
    }

    #[test]
    fn a_steer_its_own_opening_ended_stays_sent_whatever_another_origin_says_later() {
        let dir = session("steer-strict-sent", 0);
        let mut held = crate::events::Held::default();
        append(&dir, &marker(&id(1), b"@lead one"));
        append(&dir, &ask(&id(1), "q"));
        for row in foreign(&id(1)) {
            append(&dir, &row);
        }
        let opened = [
            "steer-input:Absent",
            "ask:Absent",
            "delivery-abandoned:Web",
            "delivery-abandoned:Malformed",
            "ask:Malformed",
        ];
        assert_eq!(parsed_rows(&dir), opened, "the setup's own rows");
        let admitted = super::admit_external(&mut held, &dir, "s", &id(1), || Ok(()));
        let Ok(super::Admission::Recorded(Outcome::Sent(sent, None))) = admitted else {
            panic!("the admission reads the verified fold");
        };
        assert_eq!(sent, id(1));

        let admitted = super::admit_external(&mut held, &dir, "s", NEW, || Ok(())).unwrap();
        let super::Admission::Fresh(admitted) = admitted else {
            panic!("a fresh id");
        };
        let outcome = admitted.finish(&mut held, NEW, || {
            append(&dir, &marker(NEW, b"@lead two"));
            append(&dir, &ask(NEW, "q"));
            for row in foreign(NEW) {
                append(&dir, &row);
            }
            String::new()
        });
        assert_eq!(parsed_rows(&dir), [opened, opened].concat());
        assert_eq!(
            outcome,
            Outcome::Sent(NEW.to_owned(), None),
            "the read-back too"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_closed_steer_reads_back_held_and_an_unreadable_one_never_reads_back_free() {
        let dir = session("steer-closed-back", 0);
        let mut held = crate::events::Held::default();
        let admitted = super::admit_external(&mut held, &dir, "s", NEW, || Ok(())).unwrap();
        let super::Admission::Fresh(admitted) = admitted else {
            panic!("a fresh id");
        };
        let outcome = admitted.finish(&mut held, NEW, || {
            append(&dir, &marker(NEW, b"@lead closed"));
            append(
                &dir,
                &steer(crate::tracked::STEER_CLOSED_ACTION, NEW, "steer"),
            );
            String::new()
        });
        assert_eq!(outcome, Outcome::Steered(NEW.to_owned()));

        let dir = session("steer-damaged-back", 0);
        let mut held = crate::events::Held::default();
        let admitted = super::admit_external(&mut held, &dir, "s", NEW, || Ok(())).unwrap();
        let super::Admission::Fresh(admitted) = admitted else {
            panic!("a fresh id");
        };
        let outcome = admitted.finish(&mut held, NEW, || {
            append(
                &dir,
                &steer(crate::tracked::STEER_INPUT_ACTION, "", "steer 0badc0de"),
            );
            append(&dir, &ask(NEW, "q"));
            String::new()
        });
        assert_eq!(
            outcome,
            Outcome::Steered(NEW.to_owned()),
            "a damaged read holds"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// The steer read takes each row's strict origin from the held parse, a
    /// lenient follow's or a strict read's alike: an appended read parses only
    /// the append and answers as a cold read of the whole journal does.
    #[test]
    fn an_appended_steer_read_takes_its_origins_from_the_held_parse() {
        use crate::tracked::SteerOrigin;
        let dir = session("steer-held", 3);
        let web = format!("{:?}", crate::tracked::WEB_ORIGIN);
        let marked = crate::install::sha256_hex(b"web");
        let summary = format!("steer 0badc0de {marked}");
        append(
            &dir,
            &crate::tracked::steer_line(
                crate::tracked::STEER_INPUT_ACTION,
                &id(4),
                &summary,
                "",
                true,
            ),
        );
        append(&dir, &row_of("ask", &id(5), Some(&web)));
        let mut held = crate::events::Held::default();
        held.open(&dir).unwrap();
        let before = journal(&dir).len();
        append(&dir, &marker(&id(6), b"@lead six"));
        let grown = u64::try_from(journal(&dir).len() - before).unwrap();
        let (read, cost) =
            super::super::chatperf_spec::parsed(|| super::super::complete_in(&mut held, &dir));
        let (events, unfinished) = read.unwrap();
        assert!(!unfinished);
        assert_eq!(cost, grown, "the append parses its own bytes, no others");
        let mut cold = crate::events::Held::default();
        let (whole, _) = super::super::complete_in(&mut cold, &dir).unwrap();
        for origin in [SteerOrigin::Console, SteerOrigin::Web] {
            let appended = super::super::steers_of(&held, &events, origin).unwrap();
            let fresh = super::super::steers_of(&cold, &whole, origin).unwrap();
            assert_eq!(appended, fresh, "{origin:?}");
        }
        let console = super::super::steers_of(&held, &events, SteerOrigin::Console).unwrap();
        let web = super::super::steers_of(&held, &events, SteerOrigin::Web).unwrap();
        assert!(console.states.contains_key(&id(6)) && !console.states.contains_key(&id(4)));
        assert!(web.states.contains_key(&id(4)) && !web.states.contains_key(&id(6)));
        let rows = [
            "ask:Absent",
            "ask:Absent",
            "ask:Absent",
            "steer-input:Web",
            "ask:Web",
            "steer-input:Absent",
        ];
        assert_eq!(parsed_rows(&dir), rows, "the setup's own rows");
        fs::remove_dir_all(dir).unwrap();
    }

    /// The console steer of `id` in the complete records of `bytes`: an
    /// unfinished last line is left out, as no strict read proves it.
    fn console_steer(bytes: &[u8], id: &str) -> crate::tracked::SteerState {
        let text = std::str::from_utf8(bytes).unwrap();
        let complete = text.rsplit_once('\n').map_or("", |(done, _)| done);
        let rows: Vec<_> = complete
            .lines()
            .map(|line| crate::events::Event::parse_line_with_origin(line).unwrap())
            .collect();
        let read = crate::tracked::steer_states(&rows, crate::tracked::SteerOrigin::Console);
        read.states.get(id).cloned().unwrap_or_default()
    }

    /// A close row lands only behind records a strict read proved complete,
    /// under a journal lock it never waits for; a refused close leaves every
    /// byte and the paused steer as they were.
    #[test]
    fn a_steer_close_never_lands_on_an_unfinished_record_or_waits_for_the_journal() {
        use crate::tracked::{STEER_CLOSED_ACTION, SteerPhase};
        let dir = session("steer-close-torn", 0);
        append(&dir, &marker(&id(1), b"@lead torn"));
        append(&dir, r#"{"ts":"2026-09-30T06:00:03Z","actor":"#);
        let torn = journal(&dir);
        assert!(
            !torn.ends_with(b"\n"),
            "the fixture leaves an unfinished record"
        );
        let refused = super::close_steer(&dir, &id(1)).unwrap_err();
        assert!(refused.contains(super::super::PARTIAL_RECORD), "{refused}");
        assert_eq!(journal(&dir), torn, "not one byte appended");
        assert!(
            console_steer(&torn, &id(1)).pauses(),
            "the steer stays paused"
        );
        fs::remove_dir_all(dir).unwrap();

        let dir = session("steer-close-lock", 0);
        append(&dir, &marker(&id(1), b"@lead held"));
        let marked = journal(&dir);
        let path = store::lock_path(&store::open(&dir).events_path());
        let held = store::lock(&path, Duration::ZERO).unwrap();
        let asked = std::time::Instant::now();
        let refused = super::close_steer(&dir, &id(1)).unwrap_err();
        assert!(
            asked.elapsed() < Duration::from_secs(1),
            "the input path never waits for the journal lock"
        );
        assert!(refused.contains("busy"), "{refused}");
        assert_eq!(journal(&dir), marked);
        drop(held);

        super::close_steer(&dir, &id(1)).unwrap();
        let closed = journal(&dir);
        let row = &closed[marked.len()..];
        let (event, _) = crate::events::Event::parse_line_with_origin(
            std::str::from_utf8(row).unwrap().trim_end(),
        )
        .unwrap();
        assert!(row.ends_with(b"\n"), "one complete row");
        assert_eq!(event.action, STEER_CLOSED_ACTION);
        assert_eq!(event.reference.as_deref(), Some(id(1).as_str()));
        assert_eq!(console_steer(&closed, &id(1)).phase, SteerPhase::Closed);
        super::close_steer(&dir, &id(1)).unwrap();
        assert_eq!(journal(&dir), closed, "a closed steer needs no second row");
        fs::remove_dir_all(dir).unwrap();
    }

    /// A close journals nothing and refuses when the journal shows no console
    /// steer of the id that pauses or ended: none at all, a free one, one of
    /// the web only, or damaged steer evidence. A sent one is already ended.
    #[test]
    fn a_steer_close_without_a_standing_console_steer_refuses_and_writes_nothing() {
        use crate::tracked::{STEER_INPUT_ACTION, STEER_WITHDRAWN_ACTION};
        let dir = session("steer-close-missing", 0);
        assert_eq!(store::open(&dir).events_source(), SourceRead::Absent);
        let refused = super::close_steer(&dir, &id(1)).unwrap_err();
        assert!(refused.contains("no paused steer"), "{refused}");
        assert_eq!(
            store::open(&dir).events_source(),
            SourceRead::Absent,
            "no journal is written"
        );
        fs::remove_dir_all(dir).unwrap();

        let web = crate::tracked::steer_line(
            STEER_INPUT_ACTION,
            &id(1),
            &format!("steer 0badc0de {}", crate::install::sha256_hex(b"web")),
            "",
            true,
        );
        let cases = [
            ("steer-close-free", vec![ask(&id(1), "q")]),
            (
                "steer-close-withdrawn",
                vec![
                    marker(&id(1), b"@lead gone"),
                    steer(STEER_WITHDRAWN_ACTION, &id(1), "steer 0badc0de"),
                ],
            ),
            ("steer-close-web", vec![web]),
            (
                "steer-close-web-unnamed",
                vec![
                    marker(&id(1), b"@lead named"),
                    crate::tracked::steer_line(
                        STEER_INPUT_ACTION,
                        "",
                        &format!("steer 0badc0de {}", crate::install::sha256_hex(b"web")),
                        "",
                        true,
                    ),
                ],
            ),
            (
                "steer-close-unnamed",
                vec![
                    marker(&id(1), b"@lead named"),
                    steer(STEER_INPUT_ACTION, "", "steer 0badc0de"),
                ],
            ),
            (
                "steer-close-malformed",
                vec![
                    marker(&id(1), b"@lead named"),
                    row_of(STEER_INPUT_ACTION, &id(2), Some("[1]")),
                ],
            ),
        ];
        for (tag, rows) in cases {
            let dir = session(tag, 0);
            for row in &rows {
                append(&dir, row);
            }
            let before = journal(&dir);
            assert!(before.ends_with(b"\n"), "{tag}: complete rows");
            assert!(super::close_steer(&dir, &id(1)).is_err(), "{tag}");
            assert_eq!(journal(&dir), before, "{tag}: not one byte appended");
            fs::remove_dir_all(dir).unwrap();
        }

        let dir = session("steer-close-sent", 0);
        append(&dir, &marker(&id(1), b"@lead sent"));
        append(&dir, &ask(&id(1), "q"));
        let sent = journal(&dir);
        super::close_steer(&dir, &id(1)).unwrap();
        assert_eq!(journal(&dir), sent, "a sent steer is already ended");
        fs::remove_dir_all(dir).unwrap();
    }
}

// Paste this module at the bottom of `src/l5_ui/console/submit.rs`.
// RED when run: `cap` still counts an accepted ask, and the refusal text has
// no accepted count. Calls one existing function: `super::cap` (private `cap`
// in this file). Does not call `open_asks` or `snapshot_in`. `cap` already
// calls `lane::open_asks`. The it race test reaches `snapshot_in` through
// public `submit`.
#[cfg(test)]
mod relaycap_cap {
    use crate::events::Event;

    const UUID: &str = "11111111-1111-4111-8111-111111111111";

    fn id(n: u32) -> String {
        format!("ae-20260930T060000Z-{n:08x}")
    }

    fn line(body: &str) -> Event {
        match Event::parse_line(body) {
            Ok(event) => event,
            Err(why) => panic!("fixture: {why}: {body}"),
        }
    }

    fn ask(n: u32) -> Event {
        line(&format!(
            concat!(
                r#"{{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"ask","#,
                r#""target":"lead","ref":"{id}","target_slot":"main","target_session":"s","#,
                r#""target_server":"/t","target_pane":"%1","target_session_uuid":"{uuid}","#,
                r#""summary":"q"}}"#
            ),
            id = id(n),
            uuid = UUID,
        ))
    }

    fn accept(n: u32, pane: &str) -> Event {
        line(&format!(
            concat!(
                r#"{{"ts":"2026-09-30T06:02:00Z","actor":"lead","action":"accept","#,
                r#""target":"console:local","ref":"{id}","actor_slot":"main","#,
                r#""actor_session":"s","caller_server":"/t","caller_pane":"{pane}","#,
                r#""caller_session_uuid":"{uuid}","summary":"on it"}}"#
            ),
            id = id(n),
            pane = pane,
            uuid = UUID,
        ))
    }

    fn cancel(n: u32) -> Event {
        line(&format!(
            concat!(
                r#"{{"ts":"2026-09-30T06:01:00Z","actor":"console:local","action":"cancel","#,
                r#""target":"lead","ref":"{id}","summary":"withdrawn"}}"#
            ),
            id = id(n),
        ))
    }

    fn reply(n: u32) -> Event {
        line(&format!(
            concat!(
                r#"{{"ts":"2026-09-30T06:03:00Z","actor":"lead","action":"reply","#,
                r#""target":"console:local","ref":"{id}","actor_slot":"main","#,
                r#""actor_session":"s","caller_server":"/t","caller_pane":"%1","#,
                r#""caller_session_uuid":"{uuid}","summary":"done"}}"#
            ),
            id = id(n),
            uuid = UUID,
        ))
    }

    fn refuse(events: &[Event], limit: usize) -> String {
        match super::cap(events, "s", limit) {
            Err(why) => why,
            Ok(()) => panic!("limit {limit} accepted a full set: {events:?}"),
        }
    }

    #[test]
    fn relay_limit_ignores_proving_accepts_and_names_both_counts() {
        let mut open: Vec<_> = (1..=10).map(ask).collect();
        open.extend([accept(1, "%1"), accept(2, "%1")]);
        assert!(
            super::cap(&open, "s", super::RELAY_CAP).is_ok(),
            "eight unaccepted asks were refused"
        );
        open.push(ask(11));
        let why = refuse(&open, super::RELAY_CAP);
        assert!(
            why.contains("cap-full: 9/9 console asks open, 2 accepted;"),
            "relay cap still counts accepted asks or hides the counts: {why}"
        );
        for n in 3..=11 {
            assert!(why.contains(&id(n)), "missing open id {n}: {why}");
        }
        assert!(
            !why.contains(&id(1)) && !why.contains(&id(2)),
            "an accepted id was listed as open: {why}"
        );
        assert!(
            why.contains("; relay leaves one owner slot;"),
            "the relay clause moved: {why}"
        );
        let nine_accepted: Vec<_> = (1..=9).flat_map(|n| [ask(n), accept(n, "%1")]).collect();
        assert!(
            super::cap(&nine_accepted, "s", super::RELAY_CAP).is_ok(),
            "nine accepted asks filled the relay cap"
        );
    }

    #[test]
    fn owner_limit_uses_the_same_exclusion() {
        let mut rows = Vec::new();
        for n in 1..=10 {
            rows.push(ask(n));
        }
        rows.push(accept(10, "%1"));
        assert!(
            super::cap(&rows, "s", super::OPEN_CAP).is_ok(),
            "the owner cap counted an accepted ask"
        );
        let why = refuse(&rows[..10], super::OPEN_CAP);
        assert!(
            why.contains("cap-full: 10/10 console asks open, 0 accepted;"),
            "owner refusal omitted the accepted count: {why}"
        );
        assert!(
            !why.contains("relay leaves one owner slot"),
            "the owner cap grew the relay clause: {why}"
        );
    }

    #[test]
    fn closed_and_non_proving_accepts_do_not_change_the_count() {
        let mut rows = vec![ask(1), cancel(1), ask(2), reply(2), ask(3), accept(3, "%9")];
        rows.extend((4..=12).map(ask));
        let why = refuse(&rows, super::RELAY_CAP);
        assert!(
            why.contains("cap-full: 10/9 console asks open, 0 accepted;"),
            "a cancel, an admitted reply, or a foreign accept changed the counts: {why}"
        );
        for n in 3..=12 {
            assert!(why.contains(&id(n)), "missing {n}: {why}");
        }
        assert!(!why.contains(&id(1)) && !why.contains(&id(2)), "{why}");
    }

    fn retire(slot: &str) -> Event {
        line(&format!(
            concat!(
                r#"{{"ts":"2026-09-30T06:04:00Z","actor":"ae","action":"retire","#,
                r#""target":"lead","target_slot":"{slot}"}}"#
            ),
            slot = slot,
        ))
    }

    #[test]
    fn an_accept_before_a_newer_ask_of_the_same_id_does_not_free_it() {
        // chatasks.rs:33-36 keeps the newest ask. The accept is before that ask.
        let mut rows = vec![ask(1), accept(1, "%1"), ask(1)];
        rows.extend((2..=9).map(ask));
        let why = refuse(&rows, super::RELAY_CAP);
        assert!(
            why.contains("cap-full: 9/9 console asks open, 0 accepted;"),
            "an accept before the newest ask of that id changed the count: {why}"
        );
        assert!(why.contains(&id(1)), "the newer ask was dropped: {why}");
    }

    #[test]
    fn a_retire_of_the_asked_seat_closes_and_a_foreign_slot_does_not() {
        let mut asked = Vec::new();
        for n in 1..=10 {
            asked.push(ask(n));
        }
        asked.push(retire("main"));
        assert!(
            super::cap(&asked, "s", super::RELAY_CAP).is_ok(),
            "retiring main left those asks in the relay cap"
        );
        let mut foreign = Vec::new();
        for n in 1..=10 {
            foreign.push(ask(n));
        }
        foreign.push(retire("worker.0"));
        let why = refuse(&foreign, super::RELAY_CAP);
        assert!(
            why.contains("cap-full: 10/9 console asks open, 0 accepted;"),
            "a retire of another slot changed the count, or the text has no accepted count: {why}"
        );
    }
}
