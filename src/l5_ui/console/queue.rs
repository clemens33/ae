//! The console's waiting messages at work: one queue per process over the
//! [`waiting`] model, a saver thread that writes every record and a carrier
//! thread that makes one attempt at a time. A Send binds its seat on the
//! caller's thread and returns at once; what became of it arrives later as an
//! [`Answer`].

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::lane;
use super::target::RoleRoute;
use super::waiting::{
    self, Close, Commit, Effect, Fallback, Key, Next, Quit, RecordProof, RowView, Settled, Waiting,
};
use crate::inventory::ServerId;
use crate::store;
use crate::time::Timestamp;
use crate::tracked::{self, Bound, WaitClass};

mod live;
pub(crate) use live::{Live, moved, seat_modelled, seat_not_ready, seat_steer};

/// An ask carried by a test instead of the tracked path: what it said.
#[cfg(test)]
pub(crate) type TestCarry = Arc<dyn Fn(super::term::Carry) -> String + Send + Sync>;

/// How long a first quit waits for the messages being saved or delivered.
const QUIT_DEADLINE: Duration = crate::deliver::QUEUED_ATTEMPT_BOUND;
/// How long the carrier sleeps when no head is ready and nothing wakes it.
const IDLE: Duration = Duration::from_millis(250);
/// How long a queue that ends waits for its saver to remove the records of
/// lines already settled. A removal is one unlink: this only bounds a stalled
/// disk, and a line whose record stays is offered again at the next start.
const RETIRE_BOUND: Duration = Duration::from_secs(2);

/// One Send's handle: what the queue says about it names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Hand(pub(crate) u64);

/// Where a line goes: the session, and a confirmed orchestrator redirect's
/// destination when it is one.
#[derive(Debug, Clone)]
pub(crate) struct Dest {
    pub(crate) dir: PathBuf,
    pub(crate) session: String,
    pub(crate) uuid: String,
    pub(crate) redirect: Option<RoleRoute>,
}

impl Dest {
    /// The console of the session the line is delivered into.
    pub(crate) fn console(&self) -> super::Console {
        self.redirect.as_ref().map_or_else(
            || super::Console::bound(self.session.clone(), self.dir.clone(), self.uuid.clone()),
            RoleRoute::console,
        )
    }
}

/// What an attempt re-proves about the window that sent the line: only a
/// revocation of that proof ends a waiting line.
#[derive(Clone)]
pub(crate) enum Owner {
    /// An `ae app`: the lead pair its writer proved, in its source session,
    /// and the holder record of its pane that its attempt writes into the
    /// writer lease it holds.
    App {
        pair: Vec<lane::Seat>,
        source: Dest,
        holder: Vec<u8>,
    },
    /// An owner chat: the lead pair, and the pane that owns the input.
    Chat {
        pair: Vec<lane::Seat>,
        source: Dest,
        server: Option<ServerId>,
        me: Option<String>,
    },
    #[cfg(test)]
    Fake(Arc<dyn Fn() -> Result<(), String> + Send + Sync>),
}

impl Owner {
    /// The session whose composer sent the line: a quit keeps an unsaved
    /// line in that composer's record.
    #[cfg_attr(
        not(test),
        expect(clippy::unnecessary_wraps, reason = "a test owner names no source")
    )]
    const fn source(&self) -> Option<&Dest> {
        match self {
            Self::App { source, .. } | Self::Chat { source, .. } => Some(source),
            #[cfg(test)]
            Self::Fake(_) => None,
        }
    }
}

/// The recovered draft and the kept records a composer's words carry.
#[derive(Debug, Clone, Default)]
pub(crate) struct Provenance {
    pub(crate) claim: Option<store::Claim>,
    pub(crate) supersedes: Vec<String>,
    /// The seat as the Enter bound it, or why it could not be, for a Send
    /// staged until a later frame: that Send never binds again.
    pub(crate) cut: Option<Result<Bind, String>>,
    /// The composer's bytes as a record restored them: unchanged, they are
    /// not lost when the window ends.
    pub(crate) kept: Option<Vec<u8>>,
}

/// One entered line, ready to Send.
#[derive(Clone)]
pub(crate) struct Line {
    pub(crate) raw: Vec<u8>,
    pub(crate) seat: String,
    pub(crate) body: String,
    pub(crate) dest: Dest,
    pub(crate) owner: Owner,
    pub(crate) provenance: Provenance,
}

/// A seat as a Send proved it.
#[derive(Debug, Clone)]
pub(crate) struct Bind {
    pub(crate) key: Key,
    pub(crate) bound: Bound,
    /// The seat's input box cannot be read: one direct attempt, no waiting.
    pub(crate) direct: bool,
}

/// One attempt's message.
#[derive(Clone)]
pub(crate) struct Carrying {
    pub(crate) id: String,
    pub(crate) record: String,
    pub(crate) seat: String,
    pub(crate) body: String,
    pub(crate) bound: Bound,
    pub(crate) dest: Dest,
    pub(crate) owner: Owner,
    pub(crate) direct: bool,
    /// The moment and entropy the ask id was minted from.
    pub(crate) minted: (Timestamp, u64),
    /// The line carries only its own record ([`super::waiting::Head::plain`]).
    pub(crate) plain: bool,
}

/// How an attempt starts its line: plainly, or as a busy steer whose class
/// the waiting model publishes before the line begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Start {
    Plain,
    Steer,
}

/// What one attempt came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// Nothing began: the seat, a lock or the cap was not free. Only a
    /// queued line holds: a direct line's attempt begins anyway and answers
    /// [`Settled::Rearm`], which fails it.
    Hold(WaitClass),
    Settled(Settled),
    /// [`Step::Settled`] by a delivery that journaled its own
    /// `delivery-abandoned` row: the outcome belongs beside that row.
    Abandoned(Settled),
    /// A direct attempt to an unreadable input box journaled its ask row.
    DirectUncertain,
    /// The attempt could not begin: the quit came first, or the line left.
    Stopped,
}

/// The queue's I/O: the seat proof, the records and the attempt.
pub(crate) trait Io: Send + Sync {
    /// Prove `seat` in `dest` now.
    ///
    /// # Errors
    ///
    /// Why the seat cannot take a line.
    fn bind(&self, dest: &Dest, seat: &str) -> Result<Bind, String>;
    /// Save `record` with `bytes`.
    ///
    /// # Errors
    ///
    /// Why it was not saved.
    fn publish(&self, dest: &Dest, record: &str, bytes: &[u8]) -> Result<RecordProof, String>;
    /// Remove `record`.
    ///
    /// # Errors
    ///
    /// Why it stays.
    fn delete(&self, dest: &Dest, record: &str) -> Result<(), String>;
    /// Consume a recovered draft.
    ///
    /// # Errors
    ///
    /// Why it stays.
    fn consume(&self, dest: &Dest, claim: &store::Claim) -> Result<(), String>;
    /// Keep `line` in the composer record, only when that record is empty.
    ///
    /// # Errors
    ///
    /// Why the line was not kept.
    fn fallback(&self, dest: &Dest, line: &str) -> Result<(), String>;
    /// Journal the close of message `id`'s busy steer in `dest`'s console.
    ///
    /// # Errors
    ///
    /// Why no close was journaled: the steer stays held.
    fn close_steer(&self, _dest: &Dest, _id: &str) -> Result<(), String> {
        Err("this queue journals no busy steer".to_owned())
    }
    /// Make one attempt; `begin` starts it and refuses once the quit began.
    /// A steering start names the steer in the line's rows before it begins.
    fn attempt(&self, item: &Carrying, begin: &mut dyn FnMut(Start) -> Result<(), String>) -> Step;
    /// The line `record` in `dest` still holds, while this process holds it.
    fn kept(&self, _dest: &Dest, _record: &str) -> Option<Vec<u8>> {
        None
    }
    /// Where the holder of the writer lease sits, `<session>:<window>`, when the
    /// lease's own refusal of `item`'s last attempt read a record that says;
    /// never a record read apart from that refusal.
    fn held_at(&self, _item: &Carrying) -> Option<String> {
        None
    }
}

/// What the queue tells the window that sent a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    /// Saved: it waits for its seat.
    Queued {
        hand: Hand,
        id: String,
        seat: String,
    },
    /// Saved, but it waits for the next start, never attempted here.
    Kept { hand: Hand, id: String },
    /// Not saved: its words are in this window's memory only.
    Unsaved { hand: Hand, id: String, why: String },
    /// A line whose outcome is unknown paused its seat's queue: `why` is
    /// what its delivery said, for a notice beside its paused row.
    Paused {
        hand: Hand,
        seat: String,
        why: String,
    },
    /// A claim this queue consumed: the composer of `dir` may offer its next
    /// kept line now.
    Consumed { dir: PathBuf },
    /// Lines that left the queue, in Send order.
    Settled(Vec<Done>),
}

/// One line that left the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Done {
    pub(crate) hand: Hand,
    pub(crate) id: String,
    pub(crate) seat: String,
    /// The orchestrator a redirected line went to, by its route name.
    pub(crate) via: Option<String>,
    pub(crate) words: String,
    /// Its words back to the composer that sent it.
    pub(crate) back: Option<Back>,
    /// Verified sent: its claim and superseded records are gone.
    pub(crate) sent: bool,
    /// Its delivery journaled its `delivery-abandoned` row, which shows the
    /// outcome.
    pub(crate) abandoned: bool,
}

/// A line's words given back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Back {
    pub(crate) raw: Vec<u8>,
    /// The record kept for them.
    pub(crate) keep: Option<String>,
    /// Whether that record's save answered: only then does it hold them.
    pub(crate) saved: bool,
    pub(crate) claim: Option<store::Claim>,
}

/// The words `backs` gives back to one composer, as one line: each raw line
/// in Send order, one blank line between, with every record and the first
/// claim they carry. `None` when nothing came back.
pub(crate) fn gathered(backs: impl IntoIterator<Item = Back>) -> Option<(Vec<u8>, Provenance)> {
    let backs: Vec<Back> = backs.into_iter().collect();
    if backs.is_empty() {
        return None;
    }
    let lines: Vec<&[u8]> = backs.iter().map(|back| back.raw.as_slice()).collect();
    let raw = lines.join(&b"\n\n"[..]);
    // On disk only when a saved record holds every line that came back.
    let kept = backs.iter().all(|back| back.saved).then(|| raw.clone());
    let mut carried = Provenance {
        kept,
        ..Provenance::default()
    };
    for back in backs {
        carried.supersedes.extend(back.keep);
        if carried.claim.is_none() {
            carried.claim = back.claim;
        }
    }
    Some((raw, carried))
}

/// What a quit does now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Leave {
    Stay(String),
    Exit(String),
}

/// What the queue keeps about one record beyond the model.
#[derive(Clone)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts of one line: bound direct, left, record kept, save answered"
)]
struct Meta {
    hand: Hand,
    id: String,
    seat: String,
    raw: Vec<u8>,
    dest: Dest,
    owner: Owner,
    key: Key,
    direct: bool,
    minted: (Timestamp, u64),
    /// The line left the queue with its words.
    left: bool,
    /// Its record stays after it left: the address is kept.
    kept: bool,
    /// A save of its record answered: only then does the record hold it.
    saved: bool,
}

impl Meta {
    /// The orchestrator's route name when the line was redirected.
    fn via(&self) -> Option<String> {
        self.dest.redirect.as_ref().map(|route| route.name.clone())
    }
}

enum Job {
    /// A record write; `tries` counts the failed writes before it.
    Publish {
        record: String,
        bytes: Vec<u8>,
        tries: u32,
    },
    Delete {
        dest: Dest,
        record: String,
    },
    Consume {
        dest: Dest,
        claim: store::Claim,
    },
    Fallback {
        record: String,
        line: String,
    },
}

struct Quitting {
    at: Instant,
    second: bool,
    /// The first deadline passed with lines unsaved: only a second quit leaves.
    latched: bool,
    /// The record whose line the fallback is keeping now.
    falling: Option<String>,
    /// Why the fallback could not keep a line.
    fell: Option<String>,
}

#[derive(Default)]
struct State {
    model: Waiting,
    meta: HashMap<String, Meta>,
    jobs: VecDeque<Job>,
    answers: VecDeque<Answer>,
    hands: u64,
    quit: Option<Quitting>,
    /// Each key's one record of a direct line whose delivery is uncertain.
    uncertain: HashMap<Key, (Dest, String)>,
    /// Record writes that failed, each due again after its backoff.
    later: Vec<(Instant, Job)>,
    /// Where each record lives whose line left the queue while the record
    /// stays: a returned line's, until a later Send or close removes it.
    addresses: HashMap<String, Dest>,
    /// The saver is removing a record or consuming a claim now.
    retiring: bool,
    /// The record the saver is writing now.
    saving: Option<String>,
    /// The queue ends: the carrier starts nothing, the saver finishes the
    /// removals already asked for.
    closing: bool,
    closed: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    io: Arc<dyn Io>,
    /// The carrier saw the queue end and returned.
    #[cfg(test)]
    carrier_left: std::sync::atomic::AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(
        &self,
        state: MutexGuard<'a, State>,
        for_at_most: Duration,
    ) -> MutexGuard<'a, State> {
        self.wake
            .wait_timeout(state, for_at_most)
            .map_or_else(|poisoned| poisoned.into_inner().0, |(state, _)| state)
    }
}

/// The waiting messages of one process.
pub(crate) struct Queue {
    shared: Arc<Shared>,
}

/// What a test sees of a queue, and how it ends one.
#[cfg(test)]
pub(crate) struct Watch {
    shared: Arc<Shared>,
}

#[cfg(test)]
impl Watch {
    /// The queue ends as `Drop` begins it, without `Drop`: closing, not closed,
    /// with no removal to wait for and no deadline running.
    pub(crate) fn end(&self) {
        self.shared.lock().closing = true;
        self.shared.wake.notify_all();
    }

    /// The carrier thread saw the queue end and returned: it says so itself
    /// as it leaves.
    pub(crate) fn carrier_left(&self) -> bool {
        self.shared
            .carrier_left
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for Queue {
    /// A sent or withdrawn line's record is removed before the window leaves,
    /// for at most [`RETIRE_BOUND`]: an attempt still running is not waited
    /// for, and its record stays.
    fn drop(&mut self) {
        let until = Instant::now() + RETIRE_BOUND;
        let mut state = self.shared.lock();
        state.closing = true;
        self.shared.wake.notify_all();
        while !state.closed && state.removing() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = self.shared.wait(state, left);
        }
        state.closed = true;
        drop(state);
        self.shared.wake.notify_all();
    }
}

impl Queue {
    /// A watch on this queue, before its threads have ended.
    #[cfg(test)]
    pub(crate) fn watch(&self) -> Watch {
        Watch {
            shared: Arc::clone(&self.shared),
        }
    }

    /// The queue and its two threads over `io`.
    pub(crate) fn start(io: Arc<dyn Io>) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            io,
            #[cfg(test)]
            carrier_left: std::sync::atomic::AtomicBool::new(false),
        });
        for (name, run) in [
            ("ae-queue-save", save as fn(&Shared)),
            ("ae-queue-carry", carry as fn(&Shared)),
        ] {
            let worker = Arc::clone(&shared);
            let started = std::thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || run(&worker));
            if started.is_err() {
                shared.lock().closed = true;
            }
        }
        Self { shared }
    }

    /// Send `line`: its seat is proven here, on the caller's thread, and the
    /// line is accepted at the tail of that seat's queue while its record is
    /// saved. Refused with its words while quitting, past a cap, for a seat
    /// that cannot be proven, and for a direct line behind waiting ones.
    ///
    /// # Errors
    ///
    /// The words that say why nothing was accepted.
    pub(crate) fn send(&self, line: Line, now: Instant) -> Result<Hand, String> {
        if self.shared.lock().quit.is_some() {
            return Err("not queued: ae is quitting".to_owned());
        }
        let bind = match line.provenance.cut.clone() {
            Some(cut) => cut?,
            None => self.bind(&line.dest, &line.seat)?,
        };
        let Line {
            raw,
            seat,
            body,
            dest,
            owner,
            provenance,
        } = line;
        let mut state = self.shared.lock();
        if bind.direct {
            state.model.direct_allowed(&bind.key)?;
        }
        // A kept line that is sent again may be typed from here on.
        let claimed = provenance.claim.iter().map(|claim| claim.record.clone());
        let returned = provenance.supersedes.iter().map(|record| {
            let at = state.addresses.get(record).map_or(&dest.dir, |at| &at.dir);
            store::draft_path(at, record)
        });
        for record in claimed.chain(returned) {
            store::drop_queued_mark(&record).map_err(|why| {
                format!("not queued: the queued mark of the kept line stays ({why})")
            })?;
        }
        let bytes = waiting::record_text(&seat, &body).into_bytes();
        let ticket = state.model.reserve(bytes.len())?;
        let minted = (Timestamp::now(), crate::lifecycle::bound::entropy());
        let id = tracked::request_id(tracked::Kind::Ask.id_prefix(), minted.0, minted.1);
        let record = state.model.accept(
            ticket,
            waiting::Send {
                id: id.clone(),
                key: bind.key.clone(),
                seat: seat.clone(),
                text: body,
                bound: bind.bound,
                claim: provenance.claim,
                supersedes: provenance.supersedes,
            },
            now,
            wall_ms(),
            crate::lifecycle::bound::entropy(),
        );
        state.hands += 1;
        let hand = Hand(state.hands);
        state.meta.insert(
            record.clone(),
            Meta {
                hand,
                id,
                seat,
                raw,
                dest,
                owner,
                key: bind.key,
                direct: bind.direct,
                minted,
                left: false,
                kept: false,
                saved: false,
            },
        );
        state.jobs.push_back(Job::Publish {
            record,
            bytes,
            tries: 0,
        });
        drop(state);
        self.shared.wake.notify_all();
        Ok(hand)
    }

    /// `seat` in `dest` as a Send proves it now: the Send cut of a line whose
    /// acceptance waits for a later frame.
    ///
    /// # Errors
    ///
    /// The refusal's words, for a seat that cannot be proven.
    pub(crate) fn bind(&self, dest: &Dest, seat: &str) -> Result<Bind, String> {
        self.shared
            .io
            .bind(dest, seat)
            .map_err(|why| format!("refused: {why}"))
    }

    /// Every answer not taken yet.
    pub(crate) fn answers(&self) -> Vec<Answer> {
        self.shared.lock().answers.drain(..).collect()
    }

    /// The next answer, waiting for one until `until`.
    pub(crate) fn wait_answer(&self, until: Instant) -> Option<Answer> {
        let mut state = self.shared.lock();
        loop {
            if let Some(answer) = state.answers.pop_front() {
                return Some(answer);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            state = self.shared.wait(state, left);
        }
    }

    /// The newest line this process returned in session `dir` whose record
    /// stays, as `(record, line)`: an empty composer of that session takes it
    /// back, and its next Send removes the record.
    pub(crate) fn kept(&self, dir: &Path) -> Option<(String, Vec<u8>)> {
        let mut candidates: Vec<(String, Dest)> = {
            let state = self.shared.lock();
            let here = state.addresses.iter().filter(|(_, dest)| dest.dir == dir);
            here.map(|(record, dest)| (record.clone(), dest.clone()))
                .collect()
        };
        // Newest first: a record already removed gives way to an older one.
        candidates.sort_by(|(a, _), (b, _)| b.cmp(a));
        candidates.into_iter().find_map(|(record, dest)| {
            let line = self.shared.io.kept(&dest, &record)?;
            Some((record, line))
        })
    }

    /// Every waiting line's row, seat by seat in Send order.
    pub(crate) fn rows(&self) -> Vec<RowView> {
        self.shared.lock().model.rows()
    }

    /// The session whose composer sent each waiting line, by its row id.
    pub(crate) fn row_sessions(&self) -> std::collections::BTreeMap<String, String> {
        let state = self.shared.lock();
        (state.meta.values())
            .map(|meta| {
                let source = meta.owner.source().unwrap_or(&meta.dest);
                (meta.id.clone(), source.session.clone())
            })
            .collect()
    }

    /// The seat a line is being delivered to now, if one is.
    pub(crate) fn sending(&self) -> Option<String> {
        self.shared.lock().model.sending()
    }

    /// A bare `/close` while a line is being delivered and none waits: it
    /// waits for that line, so it never closes an older ask instead.
    pub(crate) fn close_waits(&self) -> Option<String> {
        let seat = self.sending()?;
        Some(format!(
            "refused: the ask to {seat} is still being delivered; /close waits for it"
        ))
    }

    /// Whether any line waits, is being saved, or is unsaved.
    pub(crate) fn busy(&self) -> bool {
        self.shared.lock().model.busy()
    }

    /// `/close [id]` of a waiting line: its record goes and its words come
    /// back as a [`Done`]. [`Close::NotMine`] leaves `/close` to open asks.
    pub(crate) fn close(&self, id: Option<&str>) -> Close {
        let mut state = self.shared.lock();
        // A line a busy steer may have typed goes only once its close is in
        // its session's journal: until then it stays paused, its record
        // stays, and its seat's lane stays held behind it.
        let steered = state.model.steered(id);
        if let Some(steered) = &steered {
            let dest = state.meta.values().find(|meta| meta.id == *steered);
            let Some(dest) = dest.map(|meta| meta.dest.clone()) else {
                return Close::Refused(format!("{steered} stays paused: its session is not known"));
            };
            drop(state);
            if let Err(why) = self.shared.io.close_steer(&dest, steered) {
                return Close::Refused(format!(
                    "{steered} stays paused: its close could not be journaled ({why})"
                ));
            }
            state = self.shared.lock();
            if state.model.steered(Some(steered)).is_none() {
                return Close::Refused(format!("{steered} changed while it was being closed"));
            }
        }
        let closed = state.model.close(steered.as_deref().or(id));
        let Close::Withdrawn(effects) = closed else {
            return closed;
        };
        let done = state.apply(effects, None);
        if !done.is_empty() {
            state.answers.push_back(Answer::Settled(done));
        }
        drop(state);
        self.shared.wake.notify_all();
        Close::Withdrawn(Vec::new())
    }

    /// `/retry <id>` of a paused line.
    ///
    /// # Errors
    ///
    /// Why it cannot be retried.
    pub(crate) fn retry(&self, id: &str) -> Result<String, String> {
        self.shared.lock().model.retry(id)
    }

    /// The human's answer to a `/retry` confirmation.
    ///
    /// # Errors
    ///
    /// No confirmation waits for `id`.
    pub(crate) fn confirm(&self, id: &str, yes: bool) -> Result<(), String> {
        let confirmed = self.shared.lock().model.confirm(id, yes);
        self.shared.wake.notify_all();
        confirmed
    }

    /// The human asked to quit: the first press stops every acceptance,
    /// acknowledgment and attempt start; a later one is the second quit.
    pub(crate) fn quit_pressed(&self, now: Instant) {
        let mut state = self.shared.lock();
        if let Some(quitting) = &mut state.quit {
            quitting.second = true;
        } else {
            state.model.stop();
            state.quit = Some(Quitting {
                at: now,
                second: false,
                latched: false,
                falling: None,
                fell: None,
            });
        }
        drop(state);
        self.shared.wake.notify_all();
    }

    /// What the quit does at `now`; `None` while nobody asked to quit.
    /// `composer_free` says the composer record may take one unsaved line.
    pub(crate) fn leaving(&self, now: Instant, composer_free: bool) -> Option<Leave> {
        let mut state = self.shared.lock();
        let state = &mut *state;
        let quitting = state.quit.as_mut()?;
        let passed = now.saturating_duration_since(quitting.at) >= QUIT_DEADLINE;
        let leave = match state.model.quit(quitting.second, passed) {
            Quit::Exit if quitting.latched && !quitting.second => {
                Leave::Stay("not quitting: quit again to exit".to_owned())
            }
            Quit::Exit => Leave::Exit(exit_words(state.model.waiting(), state.model.running())),
            Quit::NotQuitting(n) => {
                quitting.latched = true;
                let lines = counted(n, "sent line");
                let (are, they_are) = if n == 1 {
                    ("is", "it is")
                } else {
                    ("are", "they are")
                };
                Leave::Stay(format!(
                    "not quitting: {lines} {are} not saved yet; quit again to exit once {they_are} saved"
                ))
            }
            Quit::Wait(n) if !(passed && quitting.second) => {
                Leave::Stay(format!("quitting: waiting for {}", counted(n, "message")))
            }
            Quit::Wait(n) => {
                if let Some(why) = &quitting.fell {
                    Leave::Stay(cannot_save(n, why))
                } else if quitting.falling.is_some() {
                    Leave::Stay("quitting: keeping the unsaved line as the draft".to_owned())
                } else {
                    match state.model.fallback(composer_free) {
                        Fallback::One { record, line } => {
                            quitting.falling = Some(record.clone());
                            state.jobs.push_back(Job::Fallback { record, line });
                            self.shared.wake.notify_all();
                            Leave::Stay(
                                "quitting: keeping the unsaved line as the draft".to_owned(),
                            )
                        }
                        Fallback::StayOpen(n) => {
                            let why = if !composer_free {
                                "the composer holds a line"
                            } else if n == 1 {
                                "its record could not be written"
                            } else {
                                "their records could not be written"
                            };
                            Leave::Stay(cannot_save(n, why))
                        }
                    }
                }
            }
        };
        Some(leave)
    }
}

/// `n` and what it counts, `noun` naming one of them: `1 message`,
/// `2 messages`.
fn counted(n: usize, noun: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{s}")
}

/// What a window that stays says about `n` lines it cannot keep.
fn cannot_save(n: usize, why: &str) -> String {
    let lines = counted(n, "line");
    format!("not quitting: {lines} cannot be saved: {why}")
}

/// What a window that leaves says about its waiting lines.
fn exit_words(waiting: usize, running: usize) -> String {
    let left = waiting + running;
    if left == 0 {
        return String::new();
    }
    let messages = counted(left, "waiting message");
    let words = format!("{messages} not sent; kept for the next start");
    if running == 0 {
        words
    } else {
        format!("{words}; {running} may already have been sent")
    }
}

/// How long a record write that failed `tries` times before waits: one
/// second, doubling, at most sixteen.
fn backoff(tries: u32) -> Duration {
    Duration::from_secs(1 << tries.min(4))
}

/// Milliseconds since the epoch, for record ids that sort in mint order.
fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

impl State {
    /// Every failed write whose backoff ended by `now` is written again. A
    /// quit drops them: the quit's fallback keeps what stays unsaved.
    fn due(&mut self, now: Instant) {
        if self.quit.is_some() || self.closing {
            self.later.clear();
            return;
        }
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.later)
            .into_iter()
            .partition(|(at, _)| *at <= now);
        self.later = later;
        self.jobs.extend(due.into_iter().map(|(_, job)| job));
    }

    /// Whether a record removal or a claim's consume is asked for or runs.
    fn removing(&self) -> bool {
        self.retiring
            || self
                .jobs
                .iter()
                .any(|job| matches!(job, Job::Delete { .. } | Job::Consume { .. }))
    }

    /// Carry out the model's `effects` for the line `of`, if any; the lines
    /// they give back. A returned line keeps only its record's address.
    fn apply(&mut self, effects: Vec<Effect>, of: Option<&Meta>) -> Vec<Done> {
        let mut done = Vec::new();
        let mut returned = Vec::new();
        for effect in effects {
            match effect {
                Effect::Delete(record) => {
                    let known = self.meta.get(&record).map(|meta| meta.dest.clone());
                    let addressed = self.addresses.remove(&record);
                    let dest = known
                        .or(addressed)
                        .or_else(|| of.map(|meta| meta.dest.clone()));
                    if let Some(dest) = dest {
                        self.jobs.push_back(Job::Delete { dest, record });
                    }
                }
                Effect::Consume(claim) => {
                    if let Some(meta) = of {
                        self.jobs.push_back(Job::Consume {
                            dest: meta.dest.clone(),
                            claim,
                        });
                    }
                }
                Effect::CloseSteer { id } => {
                    let found = self.meta.iter_mut().find(|(_, meta)| meta.id == id);
                    let Some((record, meta)) = found else {
                        continue;
                    };
                    meta.left = true;
                    meta.kept = false;
                    returned.push(record.clone());
                    let seat = meta.seat.clone();
                    done.push(Done {
                        hand: meta.hand,
                        id,
                        words: format!(
                            "closed, not resent: it may have landed in {seat}'s running turn"
                        ),
                        seat,
                        via: meta.via(),
                        back: None,
                        sent: false,
                        abandoned: false,
                    });
                }
                Effect::Return {
                    id,
                    text: _,
                    why,
                    keep,
                    claim,
                } => {
                    let found = self.meta.iter_mut().find(|(_, meta)| meta.id == id);
                    let Some((record, meta)) = found else {
                        continue;
                    };
                    meta.left = true;
                    meta.kept = keep.as_ref() == Some(record);
                    returned.push(record.clone());
                    done.push(Done {
                        hand: meta.hand,
                        id,
                        seat: meta.seat.clone(),
                        via: meta.via(),
                        words: why,
                        back: Some(Back {
                            raw: meta.raw.clone(),
                            saved: keep.is_some() && meta.saved,
                            keep,
                            claim,
                        }),
                        sent: false,
                        abandoned: false,
                    });
                }
            }
        }
        for record in returned {
            self.forget(&record);
        }
        done
    }

    /// A line that left the queue with its words: its metadata goes once no
    /// save of it is pending or running, and a record that stays keeps only
    /// its address, for the removal a later Send or close asks for.
    fn forget(&mut self, record: &str) {
        let saving = self.saving.as_deref() == Some(record)
            || self.model.pending(record)
            || self
                .jobs
                .iter()
                .chain(self.later.iter().map(|(_, job)| job))
                .any(|job| matches!(job, Job::Publish { record: queued, .. } if queued == record));
        if saving || !self.meta.get(record).is_some_and(|meta| meta.left) {
            return;
        }
        if let Some(meta) = self.meta.remove(record)
            && meta.kept
        {
            self.addresses.insert(record.to_owned(), meta.dest);
        }
    }

    /// The head `record` as its attempt carries it.
    fn carrying(&self, record: &str) -> Option<Carrying> {
        let head = self.model.head(record)?;
        let meta = self.meta.get(record)?;
        Some(Carrying {
            id: head.id,
            record: record.to_owned(),
            seat: head.seat,
            body: head.text,
            bound: head.bound,
            dest: meta.dest.clone(),
            owner: meta.owner.clone(),
            direct: meta.direct,
            minted: meta.minted,
            plain: head.plain,
        })
    }

    /// Apply what the attempt of `item` came to.
    fn after(&mut self, item: &Carrying, step: Step, now: Instant) {
        let abandoned = matches!(step, Step::Abandoned(_));
        let Some(meta) = self.meta.get(&item.record).cloned() else {
            return;
        };
        let settled = match step {
            Step::Hold(class) => {
                self.model.hold(&item.record, class, now);
                return;
            }
            Step::Stopped => Settled::Unknown("the delivery ended without an answer".to_owned()),
            Step::DirectUncertain => {
                // Settled as sent: its own record stays as the key's one
                // uncertain record, and nothing it carries is consumed.
                if self
                    .model
                    .settle(&item.record, Settled::Sent, now)
                    .is_empty()
                {
                    return;
                }
                let kept = (meta.dest.clone(), item.record.clone());
                if let Some((dest, record)) = self.uncertain.insert(meta.key.clone(), kept) {
                    self.jobs.push_back(Job::Delete { dest, record });
                }
                // The key's uncertain record keeps its own address.
                self.meta.remove(&item.record);
                let words = format!(
                    "uncertain: check {} pane (Agents: n/p, oo opens a seat)",
                    meta.seat
                );
                self.answers.push_back(Answer::Settled(vec![Done {
                    hand: meta.hand,
                    via: meta.via(),
                    id: meta.id,
                    seat: meta.seat,
                    words,
                    back: None,
                    sent: false,
                    abandoned: false,
                }]));
                return;
            }
            Step::Settled(settled) | Step::Abandoned(settled) => settled,
        };
        let settled = match settled {
            Settled::Rearm(WaitClass::Draft) if item.direct => Settled::Failed(format!(
                "not delivered to {} — {}",
                meta.seat,
                tracked::DRAFT_HELP
            )),
            Settled::Rearm(class) if item.direct => Settled::Failed(format!(
                "not delivered: {} stayed {}",
                meta.seat,
                class.word()
            )),
            settled => settled,
        };
        let sent = settled == Settled::Sent;
        let unknown = match &settled {
            Settled::Unknown(why) => Some(why.clone()),
            _ => None,
        };
        let effects = self.model.settle(&item.record, settled, now);
        // The row says the line paused; what its delivery said is a notice.
        if let Some(why) = unknown {
            self.answers.push_back(Answer::Paused {
                hand: meta.hand,
                seat: meta.seat.clone(),
                why,
            });
        }
        if effects.is_empty() {
            return;
        }
        let mut done = self.apply(effects, Some(&meta));
        // Only this attempt's own line stands beside its abandonment row.
        if abandoned {
            let own = done.iter_mut().find(|done| done.hand == meta.hand);
            if let Some(own) = own {
                own.abandoned = true;
            }
        }
        if sent {
            done.insert(
                0,
                Done {
                    hand: meta.hand,
                    via: meta.via(),
                    id: meta.id,
                    seat: meta.seat,
                    words: "sent".to_owned(),
                    back: None,
                    sent: true,
                    abandoned: false,
                },
            );
            self.meta.remove(&item.record);
        }
        if !done.is_empty() {
            self.answers.push_back(Answer::Settled(done));
        }
    }
}

/// The saver: every record write, one at a time, in the order asked.
fn save(shared: &Shared) {
    loop {
        let job = {
            let mut state = shared.lock();
            loop {
                if state.closed {
                    return;
                }
                state.due(Instant::now());
                if let Some(job) = state.jobs.pop_front() {
                    state.retiring = matches!(job, Job::Delete { .. } | Job::Consume { .. });
                    state.saving = match &job {
                        Job::Publish { record, .. } => Some(record.clone()),
                        _ => None,
                    };
                    break job;
                }
                state = shared.wait(state, IDLE);
            }
        };
        match job {
            Job::Publish {
                record,
                bytes,
                tries,
            } => {
                let dest = {
                    let state = shared.lock();
                    let known = state.meta.get(&record).map(|meta| meta.dest.clone());
                    known.or_else(|| state.addresses.get(&record).cloned())
                };
                let Some(dest) = dest else {
                    continue;
                };
                let published = shared.io.publish(&dest, &record, &bytes);
                let mut state = shared.lock();
                let commit = state.model.commit(&record, published);
                let failed = matches!(commit, Commit::Unsaved(_));
                if let Some(meta) = state.meta.get_mut(&record) {
                    meta.saved |= !failed;
                    let (hand, id) = (meta.hand, meta.id.clone());
                    let answer = match commit {
                        Commit::Queued => Some(Answer::Queued {
                            hand,
                            id,
                            seat: meta.seat.clone(),
                        }),
                        Commit::Kept => Some(Answer::Kept { hand, id }),
                        // A retry that fails again says nothing new.
                        Commit::Unsaved(why) => {
                            (tries == 0).then_some(Answer::Unsaved { hand, id, why })
                        }
                    };
                    state.answers.extend(answer);
                }
                // A line still being handed off is written again after its
                // backoff: a disk or permission that recovers lets it go on.
                if failed && state.quit.is_none() && state.model.handing(&record) {
                    let at = Instant::now() + backoff(tries);
                    let tries = tries.saturating_add(1);
                    let job = Job::Publish {
                        record,
                        bytes,
                        tries,
                    };
                    state.later.push((at, job));
                } else {
                    // A line that left the queue while this save ran is
                    // forgotten once the save answered.
                    state.saving = None;
                    state.forget(&record);
                }
            }
            Job::Delete { dest, record } => {
                let _ = shared.io.delete(&dest, &record);
            }
            Job::Consume { dest, claim } => {
                // The composer that held the claim may offer its next line
                // only once the claim is gone.
                let source = claim.record.parent().map(Path::to_path_buf);
                if shared.io.consume(&dest, &claim).is_ok()
                    && let Some(dir) = source
                {
                    shared.lock().answers.push_back(Answer::Consumed { dir });
                }
            }
            Job::Fallback { record, line } => fall_back(shared, &record, &line),
        }
        {
            let mut state = shared.lock();
            state.retiring = false;
            state.saving = None;
        }
        shared.wake.notify_all();
    }
}

/// The quit's fallback for `record`: its unsaved `line` kept in its source
/// composer's record, or why it could not be.
fn fall_back(shared: &Shared, record: &str, line: &str) {
    let dest = {
        let state = shared.lock();
        let meta = state.meta.get(record);
        // A line saved since the fallback was chosen is kept by its record:
        // the composer is not written twice.
        let saved = !state.model.unsaved(record);
        meta.map(|meta| (meta.owner.source().unwrap_or(&meta.dest).clone(), saved))
    };
    let kept = match dest {
        Some((_, true)) => None,
        Some((dest, false)) => Some(shared.io.fallback(&dest, line)),
        None => Some(Err("the line's session is not known".to_owned())),
    };
    let mut state = shared.lock();
    match kept {
        Some(Ok(())) => {
            state.model.fell_back(record);
            state.meta.remove(record);
        }
        Some(Err(why)) => {
            if let Some(quitting) = &mut state.quit {
                quitting.fell = Some(why);
            }
        }
        None => {}
    }
    if let Some(quitting) = &mut state.quit {
        quitting.falling = None;
    }
}

/// The carrier: the next ready head, one attempt at a time.
fn carry(shared: &Shared) {
    loop {
        let item = {
            let mut state = shared.lock();
            loop {
                if state.closed || state.closing {
                    #[cfg(test)]
                    {
                        shared
                            .carrier_left
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    return;
                }
                let now = Instant::now();
                match state.model.next(now) {
                    Next::Attempt(record) => {
                        if let Some(item) = state.carrying(&record) {
                            break item;
                        }
                        state.model.hold(&record, WaitClass::NotRunning, now);
                    }
                    Next::Expired(effects) => {
                        let done = state.apply(effects, None);
                        if !done.is_empty() {
                            state.answers.push_back(Answer::Settled(done));
                        }
                        shared.wake.notify_all();
                    }
                    Next::Idle => state = shared.wait(state, IDLE),
                }
            }
        };
        let started = std::cell::Cell::new(None);
        let mut begin = |start: Start| {
            let mut state = shared.lock();
            if start == Start::Steer {
                state.model.steering(&item.record);
            }
            let begun = state.model.begin(&item.record);
            if begun.is_ok() {
                started.set(Some(start));
            }
            begun
        };
        // An attempt that dies ends without an answer: its line pauses with
        // its record, and the carrier goes on with the next seat. A steer that
        // began may have pasted before it died, so it pauses steered: nothing
        // gives its words back or offers them again.
        let attempt = std::panic::AssertUnwindSafe(|| shared.io.attempt(&item, &mut begin));
        let step = std::panic::catch_unwind(attempt).unwrap_or_else(|_| died(started.get()));
        // A line that waits for the writer lease names its holder's place.
        let held = matches!(
            step,
            Step::Hold(WaitClass::Held) | Step::Settled(Settled::Rearm(WaitClass::Held))
        );
        let place = if held && !item.direct {
            shared.io.held_at(&item)
        } else {
            None
        };
        let mut state = shared.lock();
        state.after(&item, step, Instant::now());
        if let Some(place) = place {
            state.model.held_by(&item.record, place);
        }
        drop(state);
        shared.wake.notify_all();
    }
}

/// The step of an attempt that died after it began as `started`: a steer
/// holds as steered, anything else ends without an answer.
fn died(started: Option<Start>) -> Step {
    if started == Some(Start::Steer) {
        Step::Settled(Settled::Steered)
    } else {
        Step::Stopped
    }
}

/// Whether the direct line `id`'s attempt journaled its ask row as an
/// unreadable input box's: the newest console row for `id`, an ask or an
/// abandonment, is an ask whose submit is unverifiable for exactly that cause.
pub(crate) fn direct_uncertain(events: &[crate::events::Event], id: &str, direct: bool) -> bool {
    if !direct {
        return false;
    }
    let newest = events.iter().rev().find(|event| {
        event.actor == tracked::CONSOLE_SINK
            && event.reference.as_deref() == Some(id)
            && [tracked::Kind::Ask.action(), tracked::ABANDONED_ACTION]
                .contains(&event.action.as_str())
    });
    newest.is_some_and(|event| {
        event.action == tracked::Kind::Ask.action()
            && event.unverifiable.as_deref()
                == Some(crate::deliver::Unverifiable::Unmodelled.event_marker())
    })
}
