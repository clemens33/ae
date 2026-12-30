//! The console's waiting messages as a pure model: one queue per seat in
//! Send order, their budget, the one decision an attempt's evidence settles
//! on, and the quit rules. It reads no clock and does no I/O; the caller
//! passes the time and carries out every [`Effect`].

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::submit::Outcome;
use crate::deliver::Stage;
use crate::store::{CONSOLE_DRAFT_CAP, Claim};
use crate::tracked::{Bound, DRAFT_HELP, Failed, Fault, Refused, WaitClass};

/// The most messages that wait at once, reservations and unsaved ones included.
pub(crate) const MAX_ITEMS: usize = 50;
/// The most record bytes that wait at once, reservations included.
pub(crate) const MAX_TOTAL: usize = 1 << 20;
/// How long a queued message waits before it fails.
pub(crate) const EXPIRY: Duration = Duration::from_mins(30);
/// How many attempts a queued message gets before it fails.
pub(crate) const MAX_ATTEMPTS: u32 = 20;
/// The wait after the first attempt that found its seat not ready.
pub(crate) const BACKOFF_FIRST: Duration = Duration::from_secs(2);
/// The longest wait between two attempts.
pub(crate) const BACKOFF_CAP: Duration = Duration::from_secs(8);
/// The wait after a head found its seat not ready before its attempt began.
pub(crate) const HOLD: Duration = Duration::from_secs(1);

/// A queued head as its attempt carries it.
#[derive(Debug, Clone)]
pub(crate) struct Head {
    pub(crate) id: String,
    pub(crate) seat: String,
    pub(crate) text: String,
    pub(crate) bound: Bound,
    /// The line carries only its own record: no recovered composer claim and
    /// no superseded record, so a busy steer may take its record's custody.
    pub(crate) plain: bool,
}

/// One seat's queue: the session it belongs to, its slot and its agent name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) session: String,
    pub(crate) slot: String,
    pub(crate) name: String,
}

/// A message the human sent to a seat that was not ready.
#[derive(Debug, Clone)]
pub(crate) struct Send {
    /// The ask id, minted once and reused by every attempt.
    pub(crate) id: String,
    pub(crate) key: Key,
    /// The seat the row and the record name: a redirect's destination.
    pub(crate) seat: String,
    pub(crate) text: String,
    /// The seat as the Send proved it; every attempt goes to it or to none.
    pub(crate) bound: Bound,
    /// The recovered draft this text still holds, consumed by a verified send.
    pub(crate) claim: Option<Claim>,
    /// Records of earlier failed messages whose words this text carries.
    pub(crate) supersedes: Vec<String>,
}

/// One reserved place in the budget, spent by [`Waiting::accept`].
#[derive(Debug)]
pub(crate) struct Ticket {
    bytes: usize,
}

/// A record's successful publish, built only from the store's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordProof {
    pub(crate) record: String,
}

/// What a message's publish means for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Commit {
    /// Saved while ae runs: the human is told it is queued.
    Queued,
    /// Saved after the stop began: kept for the next start, never attempted.
    Kept,
    /// Not saved: the words stay in this window's memory.
    Unsaved(String),
}

/// What the queue asks the caller to do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Next {
    /// Attempt the message with this record.
    Attempt(String),
    /// These messages failed by time or by attempts.
    Expired(Vec<Effect>),
    /// Nothing is ready.
    Idle,
}

/// What [`Waiting::begin_at`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Begin {
    /// The attempt began: the head is being delivered.
    Started,
    /// These messages were past their own deadline and left; nothing started.
    Overdue(Vec<Effect>),
    /// The attempt cannot begin, as [`Waiting::begin`] refuses it.
    Refused,
}

/// What `/close` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Close {
    Withdrawn(Vec<Effect>),
    Refused(String),
    /// No waiting message matches: `/close` keeps its meaning for open asks.
    NotMine,
}

/// What a quit does now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Quit {
    Exit,
    /// Wait for this many messages.
    Wait(usize),
    /// This many messages are not saved yet; a second quit waits for them.
    NotQuitting(usize),
}

/// How the unsaved messages leave with the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fallback {
    /// Write this one line into the empty composer record.
    One { record: String, line: String },
    /// The window stays open while this many messages are unsaved.
    StayOpen(usize),
}

/// A change the caller carries out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Remove this message record.
    Delete(String),
    /// Consume this recovered draft.
    Consume(Claim),
    /// Give these words back to the human, keeping the record `keep` names
    /// until the words are sent again or discarded.
    Return {
        id: String,
        text: String,
        why: String,
        keep: Option<String>,
        claim: Option<Claim>,
    },
    /// Journal the close of the busy steer of message `id`, before any other
    /// effect of its close, and give no words back: they may have landed in
    /// a running turn, and a returned line invites a second copy.
    CloseSteer { id: String },
}

/// One waiting message as its row shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RowView {
    pub(crate) id: String,
    #[allow(
        dead_code,
        reason = "the console's lane labels each row with it in the next slice"
    )]
    pub(crate) seat: String,
    pub(crate) words: String,
}

/// How one waiting message stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Standing {
    /// It waits for its seat, or behind an earlier message.
    Queued,
    /// It is being delivered now.
    Sending,
    /// Its outcome is not proven (`unknown`, `uncertain` or `steered`): its
    /// seat's queue waits for the human.
    Paused(&'static str),
    /// A retry of its unknown outcome waits for the human's confirmation.
    Confirming,
}

/// Item ids in the canonical lowercase layout of a version-7 UUID that sort
/// in mint order.
#[derive(Debug, Default)]
pub(crate) struct IdMint {
    last: Option<(u64, u16)>,
}

const MS_MASK: u64 = (1 << 48) - 1;
const COUNTER_MAX: u16 = 0x0fff;
const ENTROPY_MASK: u64 = (1 << 62) - 1;

impl IdMint {
    /// 48 bits of milliseconds, the version, a 12-bit counter, the variant and
    /// 62 bits of `entropy`. An id is never lower than the one before it: a
    /// tick that does not advance, or a clock step backwards, reuses the last
    /// millisecond with the next counter.
    pub(crate) fn next(&mut self, now_ms: u64, entropy: u64) -> String {
        let now_ms = now_ms & MS_MASK;
        let (ms, counter) = match self.last {
            Some((last, counter)) if now_ms <= last && counter < COUNTER_MAX => (last, counter + 1),
            Some((last, _)) if now_ms <= last => (last.saturating_add(1).min(MS_MASK), 0),
            _ => (now_ms, 0),
        };
        self.last = Some((ms, counter));
        let high = (ms << 16) | (0x7 << 12) | u64::from(counter);
        let low = (0b10 << 62) | (entropy & ENTROPY_MASK);
        format!(
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            high >> 32,
            (high >> 16) & 0xffff,
            high & 0xffff,
            low >> 48,
            low & 0xffff_ffff_ffff
        )
    }
}

/// A message record's text: `@<seat> <text>`.
pub(crate) fn record_text(seat: &str, text: &str) -> String {
    format!("@{seat} {text}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doubt {
    Uncertain,
    Unknown,
    /// A busy steer may have pasted it into a running turn: never resent.
    Steered,
    /// Pasted but stopped before Enter. Never retry this paste.
    Held,
}

impl Doubt {
    const fn word(self) -> &'static str {
        match self {
            Self::Uncertain => "uncertain",
            Self::Unknown => "unknown",
            Self::Held => crate::tracked::PASTE_HELD,
            Self::Steered => "steered",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Accepted, its record not saved yet.
    Handoff,
    Queued,
    /// Saved after the stop began.
    Kept,
    InFlight,
    Paused(Doubt),
    /// A `/retry` of an unknown outcome waits for the human's confirmation.
    ConfirmRetry,
}

#[derive(Debug)]
struct Item {
    id: String,
    record: String,
    seat: String,
    text: String,
    #[allow(
        dead_code,
        reason = "the console's attempt carries it in the next slice"
    )]
    bound: Bound,
    claim: Option<Claim>,
    supersedes: Vec<String>,
    sent_at: Instant,
    seq: u64,
    bytes: usize,
    attempts: u32,
    wait: Option<WaitClass>,
    /// Where the holder of the writer lease sits, `<session>:<window>`, when
    /// the last attempt found the lease held and its record said so.
    place: Option<String>,
    ready_at: Option<Instant>,
    state: State,
    unsaved: bool,
    /// A confirmed `/retry` owed its one attempt: no limit expires it first.
    confirmed: bool,
    /// An attempt of it ended with its input possibly typed. It outlives every
    /// later re-arm and `/retry`, so the message is never read as untouched.
    doubt: Option<Doubt>,
}

impl Item {
    /// The words back to the human, the record kept.
    fn returned(self, why: String) -> Vec<Effect> {
        // A saved record holds every word its superseded records held.
        let saved = self.state != State::Handoff;
        let mut effects = vec![Effect::Return {
            id: self.id,
            text: self.text,
            why,
            keep: Some(self.record),
            claim: self.claim,
        }];
        if saved {
            effects.extend(self.supersedes.into_iter().map(Effect::Delete));
        }
        effects
    }
}

#[derive(Debug)]
struct Lane {
    key: Key,
    items: VecDeque<Item>,
    /// Its place in the turn order: the `seq` of its first Send, then a fresh
    /// `seq` each time it is chosen. The ready lane with the lowest goes next.
    turn: u64,
}

impl Lane {
    /// What the lane waits for, as its rows show it.
    fn waiting(&self) -> &'static str {
        match self.items.front().map(|head| (head.state, head.wait)) {
            Some((State::Paused(_) | State::ConfirmRetry, _)) => "paused",
            Some((State::Queued | State::InFlight, Some(class))) => class.word(),
            _ => "ready",
        }
    }

    /// Where the holder of the lease the lane waits for sits, when its record
    /// said: the row's second clause. Only a queued head that waits for the
    /// lease holds one (`Waiting::held_by`), and every later hold, attempt or
    /// re-arm of the head clears it.
    fn place(&self) -> Option<&str> {
        self.items.front()?.place.as_deref()
    }
}

/// A message whose words went back to the human before its record was saved:
/// it counts until the save succeeds or the quit fallback keeps its line, and
/// its record is never attempted.
#[derive(Debug)]
struct Pending {
    record: String,
    bytes: usize,
    /// The record's line, for the quit fallback.
    line: String,
    /// Its save failed: only the fallback can keep it now.
    unsaved: bool,
}

/// The waiting messages of one console.
#[derive(Debug, Default)]
pub(crate) struct Waiting {
    lanes: Vec<Lane>,
    reserved: usize,
    reserved_bytes: usize,
    pending: Vec<Pending>,
    stopping: bool,
    mint: IdMint,
    seq: u64,
    /// Each message expires on its own deadline ([`Waiting::overdue`]); the
    /// default expires only a seat's head, with its queue.
    item_expiry: bool,
}

impl Waiting {
    /// A queue whose messages each expire [`EXPIRY`] after their own
    /// acceptance, alone, while untouched. `Waiting::default()` keeps the
    /// console's rule: a seat's head expires and fails its queue with it.
    pub(crate) fn with_item_expiry() -> Self {
        Self {
            item_expiry: true,
            ..Self::default()
        }
    }

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the model's tests build one; the queue starts from Default"
        )
    )]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn items(&self) -> impl Iterator<Item = &Item> {
        self.lanes.iter().flat_map(|lane| lane.items.iter())
    }

    fn count(&self) -> usize {
        self.items().count() + self.reserved + self.pending.len()
    }

    fn total(&self) -> usize {
        self.items().map(|item| item.bytes).sum::<usize>()
            + self.reserved_bytes
            + self
                .pending
                .iter()
                .map(|pending| pending.bytes)
                .sum::<usize>()
    }

    /// Reserve a place for a record of `bytes`, refused while stopping and
    /// past any cap.
    pub(crate) fn reserve(&mut self, bytes: usize) -> Result<Ticket, String> {
        if self.stopping {
            return Err("not queued: ae is quitting".into());
        }
        if u64::try_from(bytes).unwrap_or(u64::MAX) > CONSOLE_DRAFT_CAP {
            return Err("not queued: the line is over 64 KiB".into());
        }
        if self.count() >= MAX_ITEMS {
            return Err(format!("not queued: {MAX_ITEMS} messages wait"));
        }
        if self.total().saturating_add(bytes) > MAX_TOTAL {
            return Err("not queued: 1 MiB of messages wait".into());
        }
        self.reserved += 1;
        self.reserved_bytes += bytes;
        Ok(Ticket { bytes })
    }

    /// Accept a reserved Send at the tail of its seat's queue, its record not
    /// saved yet; returns the record id.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "the ticket is spent: one reservation admits one Send"
    )]
    pub(crate) fn accept(
        &mut self,
        ticket: Ticket,
        send: Send,
        now: Instant,
        now_ms: u64,
        entropy: u64,
    ) -> String {
        self.reserved = self.reserved.saturating_sub(1);
        self.reserved_bytes = self.reserved_bytes.saturating_sub(ticket.bytes);
        let Send {
            id,
            key,
            seat,
            text,
            bound,
            claim,
            supersedes,
        } = send;
        let record = self.mint.next(now_ms, entropy);
        self.seq += 1;
        let item = Item {
            bytes: record_text(&seat, &text).len(),
            id,
            record: record.clone(),
            seat,
            text,
            bound,
            claim,
            supersedes,
            sent_at: now,
            seq: self.seq,
            attempts: 0,
            wait: None,
            place: None,
            ready_at: None,
            state: State::Handoff,
            unsaved: false,
            confirmed: false,
            doubt: None,
        };
        match self.lanes.iter_mut().find(|lane| lane.key == key) {
            Some(lane) => lane.items.push_back(item),
            None => self.lanes.push(Lane {
                key,
                items: VecDeque::from([item]),
                turn: self.seq,
            }),
        }
        record
    }

    /// The answer of `record`'s publish.
    pub(crate) fn commit(
        &mut self,
        record: &str,
        published: Result<RecordProof, String>,
    ) -> Commit {
        let published = published.and_then(|proof| {
            if proof.record == record {
                Ok(())
            } else {
                Err(format!("the save proved record {}", proof.record))
            }
        });
        let stopping = self.stopping;
        let item = self
            .lanes
            .iter_mut()
            .flat_map(|lane| lane.items.iter_mut())
            .find(|item| item.record == record && item.state == State::Handoff);
        match (item, published) {
            (Some(item), Ok(())) => {
                item.unsaved = false;
                if stopping {
                    item.state = State::Kept;
                    Commit::Kept
                } else {
                    item.state = State::Queued;
                    Commit::Queued
                }
            }
            (Some(item), Err(why)) => {
                item.unsaved = true;
                Commit::Unsaved(format!("the message could not be saved: {why}"))
            }
            (None, Ok(())) => {
                // A record whose words were already given back is kept,
                // never acked and never attempted.
                self.pending.retain(|pending| pending.record != record);
                Commit::Kept
            }
            (None, Err(why)) => {
                // Not saved: it keeps counting until the quit fallback keeps
                // its line or the window stays open for it.
                for pending in &mut self.pending {
                    if pending.record == record {
                        pending.unsaved = true;
                    }
                }
                Commit::Unsaved(format!("the message could not be saved: {why}"))
            }
        }
    }

    /// The next attempt, one seat's queue head at a time in turn: the ready
    /// seat chosen longest ago, or never, goes first, and a seat that joins
    /// waits behind every seat already waiting. Time and attempt limits are
    /// checked first. Nothing once stopping.
    pub(crate) fn next(&mut self, now: Instant) -> Next {
        if self.stopping {
            return Next::Idle;
        }
        let expired = self.expire(now);
        if !expired.is_empty() {
            return Next::Expired(expired);
        }
        let chosen = self
            .lanes
            .iter_mut()
            .filter(|lane| {
                lane.items.front().is_some_and(|head| {
                    head.state == State::Queued && head.ready_at.is_none_or(|ready| ready <= now)
                })
            })
            .min_by_key(|lane| lane.turn);
        let Some(lane) = chosen else {
            return Next::Idle;
        };
        self.seq += 1;
        lane.turn = self.seq;
        lane.items
            .front()
            .map_or(Next::Idle, |head| Next::Attempt(head.record.clone()))
    }

    /// Fail every queued head past its attempts, and past its time unless
    /// each message keeps its own deadline, with its queue.
    fn expire(&mut self, now: Instant) -> Vec<Effect> {
        let mut effects = Vec::new();
        let by_head = !self.item_expiry;
        for lane in &mut self.lanes {
            let why = match lane.items.front() {
                Some(head) if head.confirmed => continue,
                Some(head) if head.state == State::Queued && head.attempts >= MAX_ATTEMPTS => {
                    format!(
                        "failed: {} changed state under delivery {MAX_ATTEMPTS} times",
                        head.seat
                    )
                }
                Some(head)
                    if by_head
                        && head.state == State::Queued
                        && now.saturating_duration_since(head.sent_at) >= EXPIRY =>
                {
                    format!(
                        "failed: expired after 30 min — {} stayed {}",
                        head.seat,
                        head.wait.map_or("ready", WaitClass::word)
                    )
                }
                _ => continue,
            };
            effects.extend(fail_lane(lane, &why, &mut self.pending));
        }
        self.lanes.retain(|lane| !lane.items.is_empty());
        effects
    }

    /// Start the attempt of `record`: only a queued head, never once stopping.
    pub(crate) fn begin(&mut self, record: &str) -> Result<(), String> {
        if self.stopping {
            return Err("ae is quitting".into());
        }
        let head = self
            .lanes
            .iter_mut()
            .filter_map(|lane| lane.items.front_mut())
            .find(|head| head.record == record);
        match head {
            Some(head) if head.state == State::Queued => {
                head.state = State::InFlight;
                head.attempts = head.attempts.saturating_add(1);
                head.place = None;
                head.confirmed = false;
                Ok(())
            }
            Some(_) => Err("the message is not ready".into()),
            None => Err("the message is not the next to its seat".into()),
        }
    }

    /// [`Waiting::begin`] for a queue that keeps a deadline per message: the
    /// deadlines are compared at `admission` first, under the caller's lock,
    /// so a slow readiness check cannot start a message that expired meanwhile.
    /// When any message is overdue they all leave and nothing starts, the
    /// `record` itself included whether or not it was among them.
    pub(crate) fn begin_at(&mut self, record: &str, admission: Instant) -> Begin {
        if self.stopping {
            return Begin::Refused;
        }
        let late = self.overdue(admission);
        if !late.is_empty() {
            return Begin::Overdue(late);
        }
        if self.begin(record).is_ok() {
            Begin::Started
        } else {
            Begin::Refused
        }
    }

    /// The messages past their own deadline at `admission`, for a queue that
    /// keeps one per message ([`Waiting::with_item_expiry`]); any other queue
    /// returns none. A seat whose head [`Waiting::next`] fails for its attempts
    /// is left to that rule. In every other seat:
    ///
    /// - a queued message that was never in doubt leaves alone, with its own
    ///   words, in Send order across the seats, and the messages behind it keep
    ///   their place and their own deadlines;
    /// - a queued message that was in doubt parks as paused with that doubt:
    ///   it takes no attempt of its own accord, and its seat's queue keeps
    ///   waiting for the human;
    /// - a confirmed `/retry` keeps its one attempt, and a message being
    ///   delivered, already paused or not yet saved is left as it is.
    pub(crate) fn overdue(&mut self, admission: Instant) -> Vec<Effect> {
        if !self.item_expiry {
            return Vec::new();
        }
        let mut due = Vec::new();
        for lane in &mut self.lanes {
            if exhausted(lane) {
                continue;
            }
            for item in &mut lane.items {
                if past_deadline(item, admission)
                    && let Some(doubt) = item.doubt
                {
                    item.state = State::Paused(doubt);
                }
            }
            let waiting = lane.waiting();
            for item in &lane.items {
                if item.doubt.is_none() && past_deadline(item, admission) {
                    due.push((
                        item.seq,
                        item.record.clone(),
                        format!(
                            "failed: expired after 30 min — {} stayed {waiting}",
                            item.seat
                        ),
                    ));
                }
            }
        }
        due.sort_by_key(|(seq, ..)| *seq);
        let mut effects = Vec::new();
        for (_, record, why) in due {
            let Some((lane_at, item_at)) = self.position(|item| item.record == record) else {
                continue;
            };
            if let Some(item) = self
                .lanes
                .get_mut(lane_at)
                .and_then(|lane| lane.items.remove(item_at))
            {
                effects.extend(item.returned(why));
            }
        }
        self.lanes.retain(|lane| !lane.items.is_empty());
        effects
    }

    /// Apply the decision of `record`'s attempt.
    pub(crate) fn settle(&mut self, record: &str, settled: Settled, now: Instant) -> Vec<Effect> {
        let Some(lane) = self.lanes.iter_mut().find(|lane| {
            lane.items
                .front()
                .is_some_and(|head| head.record == record && head.state == State::InFlight)
        }) else {
            return Vec::new();
        };
        let effects = match settled {
            Settled::Sent => lane.items.pop_front().map(sent).unwrap_or_default(),
            Settled::Failed(why) => fail_lane(lane, &why, &mut self.pending),
            other => {
                if let Some(head) = lane.items.front_mut() {
                    let state = match other {
                        Settled::Rearm(class) => {
                            head.wait = Some(class);
                            head.place = None;
                            head.ready_at = now.checked_add(backoff(head.attempts));
                            State::Queued
                        }
                        Settled::Held => State::Paused(Doubt::Held),
                        Settled::Uncertain => State::Paused(Doubt::Uncertain),
                        Settled::Steered => State::Paused(Doubt::Steered),
                        _ => State::Paused(Doubt::Unknown),
                    };
                    if let State::Paused(doubt) = state {
                        head.doubt = Some(doubt);
                    }
                    head.state = state;
                }
                Vec::new()
            }
        };
        self.lanes.retain(|lane| !lane.items.is_empty());
        effects
    }

    fn position(&self, found: impl Fn(&Item) -> bool) -> Option<(usize, usize)> {
        self.lanes.iter().enumerate().find_map(|(lane_at, lane)| {
            lane.items
                .iter()
                .position(&found)
                .map(|item_at| (lane_at, item_at))
        })
    }

    fn item_mut(&mut self, id: &str) -> Option<&mut Item> {
        self.lanes
            .iter_mut()
            .flat_map(|lane| lane.items.iter_mut())
            .find(|item| item.id == id)
    }

    /// Where the line `/close [id]` names stands ([`Self::close`]).
    fn closing(&self, id: Option<&str>) -> Option<(usize, usize)> {
        match id {
            Some(id) => self.position(|item| item.id == id),
            None => self
                .position(|item| matches!(item.state, State::Paused(_) | State::ConfirmRetry))
                .or_else(|| {
                    let newest = self
                        .items()
                        .filter(|item| item.state == State::Queued)
                        .map(|item| item.seq)
                        .max()?;
                    self.position(|item| item.seq == newest)
                }),
        }
    }

    /// The line `/close [id]` names ([`Self::close`]), when it is paused as
    /// steered: its close must be journaled before [`Self::close`] lets it go.
    pub(crate) fn steered(&self, id: Option<&str>) -> Option<String> {
        let (lane_at, item_at) = self.closing(id)?;
        let item = self.lanes.get(lane_at)?.items.get(item_at)?;
        (item.state == State::Paused(Doubt::Steered)).then(|| item.id.clone())
    }

    /// `/close [id]`; a bare one names the paused message first, else the
    /// newest queued one. A line paused as steered goes only once its close is
    /// journaled ([`Self::steered`]); it gives nothing back.
    pub(crate) fn close(&mut self, id: Option<&str>) -> Close {
        let Some((lane_at, item_at)) = self.closing(id) else {
            return Close::NotMine;
        };
        let Some(lane) = self.lanes.get_mut(lane_at) else {
            return Close::NotMine;
        };
        let refused = match lane.items.get(item_at).map(|item| item.state) {
            Some(State::InFlight) => Some("being delivered now"),
            Some(State::Handoff) => Some("still being queued"),
            Some(State::Kept) => Some("kept for the next start"),
            _ => None,
        };
        if let Some(why) = refused {
            return Close::Refused(why.into());
        }
        let Some(item) = lane.items.remove(item_at) else {
            return Close::NotMine;
        };
        self.lanes.retain(|lane| !lane.items.is_empty());
        let steered = item.state == State::Paused(Doubt::Steered);
        let mut effects = Vec::new();
        if steered {
            effects.push(Effect::CloseSteer {
                id: item.id.clone(),
            });
        }
        effects.push(Effect::Delete(item.record));
        effects.extend(item.supersedes.into_iter().map(Effect::Delete));
        if !steered {
            effects.push(Effect::Return {
                id: item.id,
                text: item.text,
                why: "withdrawn".into(),
                keep: None,
                claim: item.claim,
            });
        }
        Close::Withdrawn(effects)
    }

    /// `/retry <id>` of a paused message.
    pub(crate) fn retry(&mut self, id: &str) -> Result<String, String> {
        let Some(item) = self.item_mut(id) else {
            return Err(format!("no waiting message {id}"));
        };
        match item.state {
            State::Paused(Doubt::Held) => Err(crate::deliver::HELD_PASTE.to_owned()),
            State::Paused(Doubt::Uncertain) => Err(format!(
                "an ask row for {id} exists; if it did not arrive, send it again as a new message"
            )),
            State::Paused(Doubt::Steered) => Err(format!(
                "{id} is not resent: it may have landed in {}'s running turn; check {}, then /close {id}",
                item.seat, item.seat
            )),
            State::Paused(Doubt::Unknown) => {
                item.state = State::ConfirmRetry;
                Ok("/retry may paste a second copy if the first landed — Enter confirms, Esc keeps it paused".into())
            }
            _ => Err(format!("{id} is not paused")),
        }
    }

    /// The human's answer to a `/retry` confirmation: yes queues the same
    /// message at its seat's head, no keeps it paused.
    pub(crate) fn confirm(&mut self, id: &str, yes: bool) -> Result<(), String> {
        match self.item_mut(id) {
            Some(item) if item.state == State::ConfirmRetry => {
                if yes {
                    item.state = State::Queued;
                    item.ready_at = None;
                    item.confirmed = true;
                } else {
                    item.state = State::Paused(Doubt::Unknown);
                }
                Ok(())
            }
            _ => Err(format!("{id} waits for no confirmation")),
        }
    }

    /// Whether a line may go to `key` directly: never past a waiting message.
    pub(crate) fn direct_allowed(&self, key: &Key) -> Result<(), String> {
        match self
            .lanes
            .iter()
            .find(|lane| lane.key == *key)
            .and_then(|lane| lane.items.front())
        {
            Some(head) => Err(format!(
                "not sent: earlier messages to {} wait; /close them first",
                head.seat
            )),
            None => Ok(()),
        }
    }

    /// The stop: no reservation, ack or attempt after it.
    pub(crate) fn stop(&mut self) {
        self.stopping = true;
    }

    /// Before the deadline a quit waits for unsaved and running messages;
    /// after it only for unsaved ones, and only on the second quit.
    pub(crate) fn quit(&self, second: bool, deadline_passed: bool) -> Quit {
        let unsaved = self
            .items()
            .filter(|item| item.state == State::Handoff)
            .count()
            + self.pending.len();
        let running = self
            .items()
            .filter(|item| item.state == State::InFlight)
            .count();
        match (deadline_passed, second) {
            (false, _) if unsaved + running > 0 => Quit::Wait(unsaved + running),
            (true, true) if unsaved > 0 => Quit::Wait(unsaved),
            (true, false) if unsaved > 0 => Quit::NotQuitting(unsaved),
            _ => Quit::Exit,
        }
    }

    /// The last way out for unsaved messages: one into a free composer. A
    /// message given back before its save answered counts as well.
    pub(crate) fn fallback(&self, composer_free: bool) -> Fallback {
        let unsaved = self
            .items()
            .filter(|item| item.state == State::Handoff)
            .map(|item| {
                (
                    item.record.as_str(),
                    record_text(&item.seat, &item.text),
                    item.unsaved,
                )
            })
            .chain(self.pending.iter().map(|pending| {
                (
                    pending.record.as_str(),
                    pending.line.clone(),
                    pending.unsaved,
                )
            }))
            .collect::<Vec<_>>();
        match unsaved.as_slice() {
            [(record, line, true)] if composer_free => Fallback::One {
                record: (*record).to_owned(),
                line: line.clone(),
            },
            _ => Fallback::StayOpen(unsaved.len()),
        }
    }

    /// Whether `record` is a line still being handed off: accepted, its
    /// record not saved yet, its words not given back.
    pub(crate) fn handing(&self, record: &str) -> bool {
        self.items()
            .any(|item| item.record == record && item.state == State::Handoff)
    }

    /// Whether `record`'s words went back before its save answered.
    pub(crate) fn pending(&self, record: &str) -> bool {
        self.pending.iter().any(|pending| pending.record == record)
    }

    /// Whether `record`'s line still counts as not saved: the one a quit
    /// fallback may keep.
    pub(crate) fn unsaved(&self, record: &str) -> bool {
        self.items()
            .any(|item| item.record == record && item.state == State::Handoff && item.unsaved)
            || self
                .pending
                .iter()
                .any(|pending| pending.record == record && pending.unsaved)
    }

    /// The fallback kept `record`'s line in the composer record: the message
    /// no longer waits or counts.
    pub(crate) fn fell_back(&mut self, record: &str) {
        for lane in &mut self.lanes {
            lane.items
                .retain(|item| !(item.record == record && item.state == State::Handoff));
        }
        self.lanes.retain(|lane| !lane.items.is_empty());
        self.pending.retain(|pending| pending.record != record);
    }

    /// The queued head `record` found its seat not ready, or a lock or the
    /// cap taken, before its attempt began: it waits for `class` and is tried
    /// again later. No attempt is counted.
    pub(crate) fn hold(&mut self, record: &str, class: WaitClass, now: Instant) {
        let head = self
            .lanes
            .iter_mut()
            .filter_map(|lane| lane.items.front_mut())
            .find(|head| head.record == record && head.state == State::Queued);
        if let Some(head) = head {
            head.wait = Some(class);
            head.place = None;
            head.ready_at = now.checked_add(HOLD);
        }
    }

    /// The queued head `record` will steer its seat's running turn: its row
    /// says so at once, before its claim or any input, and its next hold or
    /// attempt replaces the word. Nothing about when it may start changes.
    pub(crate) fn steering(&mut self, record: &str) {
        let head = self
            .lanes
            .iter_mut()
            .filter_map(|lane| lane.items.front_mut())
            .find(|head| head.record == record && head.state == State::Queued);
        if let Some(head) = head {
            head.wait = Some(WaitClass::Steer);
            head.place = None;
        }
    }

    /// The queued head `record` waits for the writer lease, and the lease's
    /// record says its holder sits at `place`: its rows name the place. Only a
    /// wait for the lease takes one, and the next attempt's outcome replaces it.
    pub(crate) fn held_by(&mut self, record: &str, place: String) {
        let head = self
            .lanes
            .iter_mut()
            .filter_map(|lane| lane.items.front_mut())
            .find(|head| head.record == record && head.state == State::Queued);
        if let Some(head) = head
            && head.wait == Some(WaitClass::Held)
        {
            head.place = Some(place);
        }
    }

    /// The queued head `record` as its attempt carries it.
    pub(crate) fn head(&self, record: &str) -> Option<Head> {
        self.lanes
            .iter()
            .filter_map(|lane| lane.items.front())
            .find(|head| head.record == record)
            .map(|head| Head {
                id: head.id.clone(),
                seat: head.seat.clone(),
                text: head.text.clone(),
                bound: head.bound.clone(),
                plain: head.claim.is_none() && head.supersedes.is_empty(),
            })
    }

    /// Whether any message waits, is being queued, or is unsaved.
    pub(crate) fn busy(&self) -> bool {
        self.count() > 0
    }

    /// The seat a message is being delivered to now, if one is.
    pub(crate) fn sending(&self) -> Option<String> {
        self.items()
            .find(|item| item.state == State::InFlight)
            .map(|item| item.seat.clone())
    }

    /// How many messages are being delivered now.
    pub(crate) fn running(&self) -> usize {
        self.items()
            .filter(|item| item.state == State::InFlight)
            .count()
    }

    /// How many messages wait for their seat, and so leave with the window.
    pub(crate) fn waiting(&self) -> usize {
        self.items()
            .filter(|item| {
                matches!(
                    item.state,
                    State::Queued | State::Kept | State::Paused(_) | State::ConfirmRetry
                )
            })
            .count()
    }

    /// How the waiting message `id` stands, for a surface that words its own
    /// controls: `None` when no message has that id.
    pub(crate) fn standing(&self, id: &str) -> Option<Standing> {
        let item = self.items().find(|item| item.id == id)?;
        Some(match item.state {
            State::InFlight => Standing::Sending,
            State::Paused(doubt) => Standing::Paused(doubt.word()),
            State::ConfirmRetry => Standing::Confirming,
            State::Handoff | State::Queued | State::Kept => Standing::Queued,
        })
    }

    /// Every waiting message's row, seat by seat in Send order.
    pub(crate) fn rows(&self) -> Vec<RowView> {
        self.lanes
            .iter()
            .flat_map(|lane| {
                let waiting = lane.waiting();
                let help = match lane.items.front().map(|head| (head.state, head.wait)) {
                    Some((State::Queued | State::InFlight, Some(WaitClass::Draft))) => {
                        format!(" — {DRAFT_HELP}")
                    }
                    Some((State::Queued | State::InFlight, Some(WaitClass::NotRunning))) => {
                        " — waits for relaunch".to_owned()
                    }
                    _ => String::new(),
                };
                let place = lane.place().map(|place| format!(" · held at {place}"));
                lane.items.iter().enumerate().map(move |(ahead, item)| {
                    let words = match item.state {
                        State::Handoff => "queuing…".to_owned(),
                        State::Queued => {
                            let place = place.as_deref().unwrap_or_default();
                            format!("queued ({ahead} ahead, waiting: {waiting}){place}{help}")
                        }
                        State::Kept => "kept for the next start".to_owned(),
                        State::InFlight => "sending…".to_owned(),
                        State::Paused(doubt) => paused(item, doubt),
                        State::ConfirmRetry => paused(item, Doubt::Unknown),
                    };
                    RowView {
                        id: item.id.clone(),
                        seat: item.seat.clone(),
                        words,
                    }
                })
            })
            .collect()
    }
}

fn paused(item: &Item, doubt: Doubt) -> String {
    if doubt == Doubt::Held {
        return format!(
            "{} Check {}. /close {}",
            crate::deliver::HELD_PASTE,
            item.seat,
            item.id
        );
    }
    if doubt == Doubt::Steered {
        return format!(
            "paused: the message may have landed in {}'s running turn (steered), so it is not resent — check {}; /close {}",
            item.seat, item.seat, item.id
        );
    }
    format!(
        "paused: the message before may have landed ({}) — check {}; /close {} or /retry {}",
        doubt.word(),
        item.seat,
        item.id,
        item.id
    )
}

/// Whether `lane` is the one [`Waiting::next`] fails for its attempts: a
/// queued head that no `/retry` still owes its one attempt, with none left.
fn exhausted(lane: &Lane) -> bool {
    lane.items.front().is_some_and(|head| {
        head.state == State::Queued && !head.confirmed && head.attempts >= MAX_ATTEMPTS
    })
}

/// Whether `item` waits queued past its own deadline at `admission`, with no
/// `/retry` owing it an attempt.
fn past_deadline(item: &Item, admission: Instant) -> bool {
    item.state == State::Queued
        && !item.confirmed
        && admission.saturating_duration_since(item.sent_at) >= EXPIRY
}

/// The wait before the next attempt: doubling from [`BACKOFF_FIRST`] to
/// [`BACKOFF_CAP`].
fn backoff(attempts: u32) -> Duration {
    BACKOFF_FIRST
        .saturating_mul(1 << attempts.saturating_sub(1).min(4))
        .min(BACKOFF_CAP)
}

/// A verified send: its record, the records it superseded, and its claim go.
fn sent(item: Item) -> Vec<Effect> {
    let mut effects = vec![Effect::Delete(item.record)];
    effects.extend(item.supersedes.into_iter().map(Effect::Delete));
    effects.extend(item.claim.map(Effect::Consume));
    effects
}

/// The head failed with `why`: every message of its queue goes back in Send
/// order, each record kept. One not saved yet keeps counting in `pending`.
fn fail_lane(lane: &mut Lane, why: &str, pending: &mut Vec<Pending>) -> Vec<Effect> {
    let seat = lane
        .items
        .front()
        .map(|head| head.seat.clone())
        .unwrap_or_default();
    let behind = format!("not sent: an earlier message to {seat} failed");
    let mut effects = Vec::new();
    for (at, item) in lane.items.drain(..).enumerate() {
        if item.state == State::Handoff {
            pending.push(Pending {
                record: item.record.clone(),
                bytes: item.bytes,
                line: record_text(&item.seat, &item.text),
                unsaved: item.unsaved,
            });
        }
        let why = if at == 0 {
            why.to_owned()
        } else {
            behind.clone()
        };
        effects.extend(item.returned(why));
    }
    effects
}

/// Whether the admission of an attempt let it deliver.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "a taken lock or a full cap holds the attempt before its admission; the model's tests decide them as admissions"
    )
)]
pub(crate) enum Admission {
    Admitted,
    /// Another writer holds the console admission.
    Held,
    /// The open-ask cap is full.
    CapFull,
    /// Any other refusal, in its own words.
    Refused(String),
}

/// The journal's ask row for the attempt's id, read after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    Absent,
    Verified,
    Unconfirmed,
    /// A busy steer of the id stands: its paste may have landed.
    Steered,
    /// Pasted but stopped before Enter. Never retry this paste.
    Held,
}

impl Row {
    pub(crate) const fn of(outcome: &Outcome) -> Self {
        match outcome {
            Outcome::Sent(..) => Self::Verified,
            Outcome::Uncertain(_) => Self::Unconfirmed,
            Outcome::Held(_) => Self::Held,
            Outcome::Steered(_) => Self::Steered,
            Outcome::NotDelivered(_) | Outcome::Unknown(..) => Self::Absent,
        }
    }
}

/// The evidence of one attempt.
#[derive(Debug, Clone)]
pub(crate) struct Attempt<'a> {
    pub(crate) admission: Admission,
    pub(crate) row: Row,
    /// What the carry said when it returned before any delivery began.
    pub(crate) before: Option<&'a str>,
    pub(crate) failed: Option<&'a Failed>,
}

/// The one decision an attempt's evidence settles on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Settled {
    Sent,
    /// An ask row exists and its submit is not proven.
    Uncertain,
    /// Nothing was typed; try again once this clears.
    Rearm(WaitClass),
    /// Nothing was typed and nothing will change that: the words go back.
    Failed(String),
    /// The words may have landed.
    Unknown(String),
    /// A busy steer may have pasted the words into a running turn: they
    /// are never sent again.
    Steered,
    /// Pasted but stopped before Enter. Never retry this paste.
    Held,
}

/// Decide an attempt. First match wins: an ask row; a proven change of the
/// bound seat; the admission; a return before delivery; a refusal before
/// input; a typed wait. Everything else may have landed.
pub(crate) fn settle(attempt: &Attempt<'_>, seat: &str) -> Settled {
    // A steer whose paste may have landed holds whatever the journal read
    // after it said, a failed or unfinished read included; only the verified
    // opening the read found ends it.
    let steered = attempt
        .failed
        .is_some_and(|failed| failed.fault == Fault::Steered);
    match attempt.row {
        Row::Verified => return Settled::Sent,
        _ if steered => return Settled::Steered,
        Row::Unconfirmed => return Settled::Uncertain,
        Row::Held => return Settled::Held,
        Row::Steered => return Settled::Steered,
        Row::Absent => {}
    }
    let said = attempt.failed.map_or("", |failed| failed.said.as_str());
    match attempt.failed.and_then(|failed| failed.refused) {
        Some(Refused {
            stage: Stage::BeforeInput,
            changed: true,
        }) => {
            return Settled::Failed(format!(
                "{seat} changed while waiting ({})",
                first_line(said)
            ));
        }
        Some(Refused { changed: true, .. }) => return Settled::Unknown(first_line(said).into()),
        _ => {}
    }
    match &attempt.admission {
        Admission::Admitted => {}
        Admission::Held => return Settled::Rearm(WaitClass::Held),
        Admission::CapFull => return Settled::Rearm(WaitClass::CapFull),
        Admission::Refused(words) => return Settled::Failed(words.clone()),
    }
    if let Some(before) = attempt.before {
        return Settled::Failed(first_line(before).into());
    }
    let Some(failed) = attempt.failed else {
        return Settled::Unknown("no ask row and no typed failure".into());
    };
    if failed
        .refused
        .is_some_and(|refused| refused.stage == Stage::BeforeInput)
    {
        return Settled::Failed(first_line(said).into());
    }
    failed
        .wait
        .map_or_else(|| Settled::Unknown(first_line(said).into()), Settled::Rearm)
}

/// The first line of `said` that holds text.
fn first_line(said: &str) -> &str {
    said.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no reason was given")
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{
        Admission, Attempt, COUNTER_MAX, Close, Commit, EXPIRY, Effect, IdMint, Key, MAX_ITEMS,
        MAX_TOTAL, Next, Quit, RecordProof, Row, Send, Settled, Waiting, record_text, settle,
    };
    use crate::deliver::Stage;
    use crate::inventory::ServerId;
    use crate::store::CONSOLE_DRAFT_CAP;
    use crate::tmux::SessionIdentity;
    use crate::tracked::{Bound, Failed, Fault, Refused, WaitClass};

    fn send(id: &str, seat: &str) -> Send {
        let slot = format!("slot-{seat}");
        Send {
            id: id.into(),
            key: Key {
                session: "a2395b14-00f0-4776-943d-f641757fc51f".into(),
                slot: slot.clone(),
                name: seat.into(),
            },
            seat: seat.into(),
            text: format!("words of {id}"),
            bound: Bound {
                server: ServerId::Ambient,
                session: SessionIdentity {
                    id: "$4".into(),
                    created: "123".into(),
                },
                pane: "%2".into(),
                slot,
                name: seat.into(),
                launch: "original-launch".into(),
            },
            claim: None,
            supersedes: Vec::new(),
        }
    }

    /// Accept `send` on its own reservation; its record is not saved yet.
    fn accept(waiting: &mut Waiting, send: Send, now: Instant) -> String {
        let ticket = waiting
            .reserve(record_text(&send.seat, &send.text).len())
            .expect("a place is free");
        waiting.accept(ticket, send, now, 20, 7)
    }

    fn publish(waiting: &mut Waiting, record: &str) -> Commit {
        waiting.commit(
            record,
            Ok(RecordProof {
                record: record.into(),
            }),
        )
    }

    fn queue(waiting: &mut Waiting, send: Send, now: Instant) -> String {
        let record = accept(waiting, send, now);
        assert_eq!(publish(waiting, &record), Commit::Queued);
        record
    }

    /// Start `record` as the next attempt and settle it.
    fn attempt(waiting: &mut Waiting, record: &str, settled: Settled, now: Instant) -> Vec<Effect> {
        assert_eq!(waiting.next(now), Next::Attempt(record.into()));
        waiting.begin(record).expect("the head starts");
        waiting.settle(record, settled, now)
    }

    /// The id a `/close` gave back, if it withdrew one.
    fn withdrawn(close: &Close) -> Option<&str> {
        match close {
            Close::Withdrawn(effects) => effects.iter().find_map(|effect| match effect {
                Effect::Return { id, .. } => Some(id.as_str()),
                _ => None,
            }),
            _ => None,
        }
    }

    /// Ids keep mint order and the version-7 layout through a full counter,
    /// a clock that stands still or steps back, and one that jumps ahead.
    #[test]
    fn ids_keep_mint_order_and_the_version_7_layout() {
        let mut mint = IdMint::default();
        let mut ids = vec![mint.next(1_000, 0)];
        for _ in 0..=COUNTER_MAX {
            ids.push(mint.next(1_000, 0));
        }
        ids.push(mint.next(5, 0));
        ids.push(mint.next(9_000, 0));
        for pair in ids.windows(2) {
            assert!(pair[0] < pair[1], "{} then {}", pair[0], pair[1]);
        }
        for id in &ids {
            assert_eq!(id.as_bytes()[14], b'7', "{id}");
            assert!(matches!(id.as_bytes()[19], b'8'..=b'b'), "{id}");
        }
        let jumped = ids.last().expect("the jump's id");
        assert!(jumped.starts_with("00000000-2328-7000-"), "{jumped}");
    }

    /// A queue given back keeps the records its messages superseded unless
    /// the message's own record is saved: only that record holds their words.
    #[test]
    fn a_failed_queue_deletes_superseded_records_only_behind_a_saved_record() {
        let now = Instant::now();
        let mut waiting = Waiting::new();
        let head = queue(&mut waiting, send("a1", "lead"), now);
        let saved = Send {
            supersedes: vec!["old-saved".into()],
            ..send("a2", "lead")
        };
        queue(&mut waiting, saved, now);
        let unsaved = Send {
            supersedes: vec!["old-unsaved".into()],
            ..send("a3", "lead")
        };
        accept(&mut waiting, unsaved, now);
        let effects = attempt(
            &mut waiting,
            &head,
            Settled::Failed("failed: gone".into()),
            now,
        );
        assert!(
            effects.contains(&Effect::Delete("old-saved".into())),
            "{effects:?}"
        );
        assert!(
            !effects.contains(&Effect::Delete("old-unsaved".into())),
            "{effects:?}"
        );
    }

    /// A message given back before its record was saved holds its place in
    /// the 50 until its own save answers; another record's answer frees nothing.
    #[test]
    fn an_unsaved_message_given_back_holds_its_place_until_its_save_answers() {
        let now = Instant::now();
        let mut waiting = Waiting::new();
        let head = queue(&mut waiting, send("b1", "lead"), now);
        let behind = accept(&mut waiting, send("b2", "lead"), now);
        attempt(
            &mut waiting,
            &head,
            Settled::Failed("failed: gone".into()),
            now,
        );
        let _held = (1..MAX_ITEMS)
            .map(|_| waiting.reserve(1).expect("a place is free"))
            .collect::<Vec<_>>();
        assert!(waiting.reserve(1).is_err(), "the given-back message counts");
        assert_eq!(publish(&mut waiting, "another-record"), Commit::Kept);
        assert!(waiting.reserve(1).is_err(), "another answer frees nothing");
        assert_eq!(publish(&mut waiting, &behind), Commit::Kept);
        assert!(waiting.reserve(1).is_ok(), "its own answer frees its place");
    }

    /// Reserved lines count against the 1 MiB of waiting messages.
    #[test]
    fn reserved_lines_count_against_the_mebibyte() {
        let line = usize::try_from(CONSOLE_DRAFT_CAP).expect("64 KiB fits");
        let mut waiting = Waiting::new();
        let _held = (0..MAX_TOTAL / line)
            .map(|_| waiting.reserve(line).expect("the 1 MiB is not full"))
            .collect::<Vec<_>>();
        assert!(waiting.reserve(1).is_err());
    }

    /// A bare `/close` withdraws the newest queued message, and a named one
    /// withdraws exactly the message it names.
    #[test]
    fn close_withdraws_the_newest_or_the_named_message() {
        let now = Instant::now();
        let mut waiting = Waiting::new();
        for (id, seat) in [
            ("c1", "lead"),
            ("c2", "scout"),
            ("c3", "lead"),
            ("c4", "scout"),
        ] {
            queue(&mut waiting, send(id, seat), now);
        }
        assert_eq!(withdrawn(&waiting.close(None)), Some("c4"));
        assert_eq!(withdrawn(&waiting.close(Some("c3"))), Some("c3"));
        assert_eq!(waiting.close(Some("nobody")), Close::NotMine);
    }

    /// `/close` refuses a message still being queued and one kept for the
    /// next start.
    #[test]
    fn close_refuses_a_message_still_queuing_or_kept_for_the_next_start() {
        let now = Instant::now();
        let mut waiting = Waiting::new();
        accept(&mut waiting, send("d1", "lead"), now);
        assert_eq!(
            waiting.close(Some("d1")),
            Close::Refused("still being queued".into())
        );
        let kept = accept(&mut waiting, send("d2", "scout"), now);
        waiting.stop();
        assert_eq!(publish(&mut waiting, &kept), Commit::Kept);
        assert_eq!(
            waiting.close(Some("d2")),
            Close::Refused("kept for the next start".into())
        );
    }

    /// A seat proven changed after input began pauses the message, even when
    /// the failure also names a wait: its words may have landed.
    #[test]
    fn a_seat_changed_after_input_pauses_even_with_a_typed_wait() {
        for stage in [Stage::Pasted, Stage::Entered] {
            let failed = Failed {
                fault: Fault::Reached,
                said: "seat lead changed\nextra diagnostic".into(),
                wait: Some(WaitClass::Busy),
                refused: Some(Refused {
                    stage,
                    changed: true,
                }),
            };
            let attempt = Attempt {
                admission: Admission::Admitted,
                row: Row::Absent,
                before: None,
                failed: Some(&failed),
            };
            assert_eq!(
                settle(&attempt, "lead"),
                Settled::Unknown("seat lead changed".into())
            );
        }
    }

    /// Past the deadline a first quit exits unless a message is unsaved, one
    /// given back before its save answered included.
    #[test]
    fn past_the_deadline_a_quit_exits_unless_a_message_is_unsaved() {
        let now = Instant::now();
        let mut waiting = Waiting::new();
        let head = queue(&mut waiting, send("g1", "lead"), now);
        assert_eq!(waiting.quit(false, true), Quit::Exit);
        let behind = accept(&mut waiting, send("g2", "lead"), now);
        attempt(
            &mut waiting,
            &head,
            Settled::Failed("failed: gone".into()),
            now,
        );
        assert_eq!(waiting.quit(false, true), Quit::NotQuitting(1));
        assert_eq!(waiting.quit(true, true), Quit::Wait(1));
        assert_eq!(publish(&mut waiting, &behind), Commit::Kept);
        assert_eq!(waiting.quit(false, true), Quit::Exit);
    }

    /// A wait for the writer lease names where its holder sits once the
    /// lease's record said, in every row of the lane. Without a place the row
    /// is the bare `waiting: held`, and any later wait, attempt or other class
    /// leaves no place behind.
    #[test]
    fn a_wait_for_the_lease_names_its_holder_only_while_its_record_said() {
        let now = Instant::now();
        let mut waiting = Waiting::new();
        let first = queue(&mut waiting, send("h1", "lead"), now);
        queue(&mut waiting, send("h2", "lead"), now);
        let words = |waiting: &Waiting| -> Vec<String> {
            waiting.rows().into_iter().map(|row| row.words).collect()
        };
        waiting.hold(&first, WaitClass::Held, now);
        assert_eq!(
            words(&waiting),
            [
                "queued (0 ahead, waiting: held)",
                "queued (1 ahead, waiting: held)"
            ],
        );
        waiting.held_by(&first, "work:0".into());
        assert_eq!(
            words(&waiting),
            [
                "queued (0 ahead, waiting: held) · held at work:0",
                "queued (1 ahead, waiting: held) · held at work:0"
            ],
        );
        // The next hold of the head forgets the place until it is told again.
        waiting.hold(&first, WaitClass::Held, now);
        assert_eq!(words(&waiting)[0], "queued (0 ahead, waiting: held)");
        // Only a wait for the lease takes a place.
        waiting.hold(&first, WaitClass::Busy, now);
        waiting.held_by(&first, "work:0".into());
        assert_eq!(words(&waiting)[0], "queued (0 ahead, waiting: busy)");
        // An attempt that re-arms the lease wait starts without one.
        waiting.hold(&first, WaitClass::Held, now);
        waiting.held_by(&first, "work:0".into());
        let later = now + Duration::from_secs(2);
        attempt(&mut waiting, &first, Settled::Rearm(WaitClass::Held), later);
        assert_eq!(words(&waiting)[0], "queued (0 ahead, waiting: held)");
    }

    /// The place goes to the head it is told for: the rows of another seat's
    /// lane keep their own wait.
    #[test]
    fn a_place_goes_only_to_the_lane_it_is_told_for() {
        let now = Instant::now();
        let mut waiting = Waiting::new();
        let lead = queue(&mut waiting, send("p1", "lead"), now);
        let other = queue(&mut waiting, send("p2", "other"), now);
        waiting.hold(&other, WaitClass::Held, now);
        waiting.held_by(&other, "work:0".into());
        let words: Vec<String> = waiting.rows().into_iter().map(|row| row.words).collect();
        assert_eq!(
            words,
            [
                "queued (0 ahead, waiting: ready)",
                "queued (0 ahead, waiting: held) · held at work:0"
            ],
        );
        // A head that waits for something else takes no place, whoever is told.
        waiting.held_by(&lead, "work:0".into());
        let words: Vec<String> = waiting.rows().into_iter().map(|row| row.words).collect();
        assert_eq!(words[0], "queued (0 ahead, waiting: ready)");
    }

    /// Only a `/retry` that waits for its confirmation takes one, and a
    /// confirmed retry gets its attempt even past the 30 min.
    #[test]
    fn a_confirmed_retry_gets_its_attempt_past_the_expiry() {
        let now = Instant::now();
        let mut waiting = Waiting::new();
        let record = queue(&mut waiting, send("e1", "lead"), now);
        attempt(
            &mut waiting,
            &record,
            Settled::Unknown("no proof".into()),
            now,
        );
        assert!(waiting.confirm("e1", true).is_err(), "nothing asked yet");
        assert_eq!(waiting.next(now), Next::Idle);
        waiting
            .retry("e1")
            .expect("an unknown outcome may be retried");
        waiting.confirm("e1", true).expect("the retry was asked");
        let late = now
            .checked_add(EXPIRY + Duration::from_secs(1))
            .expect("a later instant");
        assert_eq!(waiting.next(late), Next::Attempt(record));
    }

    /// A line a busy steer may have typed pauses as steered: `/retry` is
    /// refused without the consent that sends a second copy, and `/close`
    /// journals the steer's close first and gives no words back.
    #[test]
    fn a_steered_line_is_never_resent_and_its_close_gives_nothing_back() {
        let steered = Attempt {
            admission: Admission::Admitted,
            row: Row::Steered,
            before: None,
            failed: None,
        };
        assert_eq!(settle(&steered, "lead"), Settled::Steered);
        let now = Instant::now();
        let mut waiting = Waiting::new();
        let record = queue(&mut waiting, send("s1", "lead"), now);
        assert!(attempt(&mut waiting, &record, Settled::Steered, now).is_empty());
        let words: Vec<String> = waiting.rows().into_iter().map(|row| row.words).collect();
        assert!(words[0].contains("may have landed"), "{words:?}");
        assert!(!words[0].contains("/retry"), "{words:?}");
        let refused = waiting.retry("s1").expect_err("a steered line");
        assert!(refused.contains("not resent"), "{refused}");
        assert!(!refused.contains("may paste a second copy"), "{refused}");
        assert!(waiting.confirm("s1", true).is_err(), "no consent was asked");
        assert_eq!(waiting.next(now), Next::Idle);
        assert_eq!(
            waiting.steered(None).as_deref(),
            Some("s1"),
            "its close journals first"
        );
        let Close::Withdrawn(effects) = waiting.close(None) else {
            panic!("the paused line closes");
        };
        assert_eq!(
            effects.first(),
            Some(&Effect::CloseSteer { id: "s1".into() })
        );
        assert!(effects.contains(&Effect::Delete(record)), "{effects:?}");
        assert_eq!(withdrawn(&Close::Withdrawn(effects)), None, "no words back");
    }

    /// A steer whose paste may have landed, read back through a failed
    /// journal read, still pauses as steered: `/retry` is refused and
    /// `/close` gives nothing back. Only a verified opening read ends it.
    #[test]
    fn a_possible_steer_holds_through_a_failed_journal_read() {
        let failed = Failed {
            fault: Fault::Steered,
            said: "ae: ask to lead PAUSED".into(),
            wait: None,
            refused: None,
        };
        let unread = |row| Attempt {
            admission: Admission::Admitted,
            row,
            before: None,
            failed: Some(&failed),
        };
        assert_eq!(settle(&unread(Row::Absent), "lead"), Settled::Steered);
        assert_eq!(settle(&unread(Row::Unconfirmed), "lead"), Settled::Steered);
        assert_eq!(settle(&unread(Row::Verified), "lead"), Settled::Sent);
        let now = Instant::now();
        let mut waiting = Waiting::new();
        let record = queue(&mut waiting, send("s2", "lead"), now);
        let settled = settle(&unread(Row::Absent), "lead");
        assert!(attempt(&mut waiting, &record, settled, now).is_empty());
        let refused = waiting.retry("s2").expect_err("a possible steer");
        assert!(refused.contains("not resent"), "{refused}");
        let Close::Withdrawn(effects) = waiting.close(None) else {
            panic!("the paused line closes");
        };
        assert_eq!(withdrawn(&Close::Withdrawn(effects)), None, "no words back");
    }

    /// A head the attempt chose to steer says so at once, and starts without
    /// any hold delay; its next hold replaces the word.
    #[test]
    fn a_steering_head_names_the_steer_and_waits_for_nothing() {
        let now = Instant::now();
        let mut waiting = Waiting::new();
        let record = queue(&mut waiting, send("s1", "lead"), now);
        waiting.hold(&record, WaitClass::Busy, now);
        assert_eq!(waiting.next(now), Next::Idle, "a hold waits");
        waiting.steering(&record);
        let words: Vec<String> = waiting.rows().into_iter().map(|row| row.words).collect();
        assert_eq!(
            words,
            ["queued (0 ahead, waiting: busy — will steer the running turn)"]
        );
        waiting.hold(&record, WaitClass::TooLong, now);
        let words: Vec<String> = waiting.rows().into_iter().map(|row| row.words).collect();
        assert_eq!(
            words,
            ["queued (0 ahead, waiting: too long to steer, Codex busy)"]
        );
        let fresh = queue(&mut waiting, send("s2", "other"), now);
        waiting.steering(&fresh);
        assert_eq!(waiting.next(now), Next::Attempt(fresh), "no delay is added");
    }
}
