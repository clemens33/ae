//! The inbound engine of one configured Teams channel: it turns owner roots
//! into owner requests exactly once, answers routes with Teams roots under a
//! durable send protocol, and keeps every halt, hold and horizon across a
//! restart.

mod carried;
mod cycle;
mod live;
mod load;
mod reach;
mod scan;
mod send;
mod store;
mod texts;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

pub use carried::{Carried, Carry};
pub use live::{Live, journal_claimed, journal_replayed};
pub use reach::{LocalOutcome, ReachView, reach_line, read_reach};
pub(super) use store::outbound_history;
pub use store::{OwnerPlace, UnresolvedView, Verdict};
#[doc(hidden)]
pub use store::{
    parse_binding, parse_halt, parse_held, parse_intent, parse_nonce, parse_record, parse_scan,
    parse_seen, parse_selection, parse_sent_ids, render_binding, render_halt, render_held,
    render_intent, render_nonce, render_record, render_scan, render_seen, render_sent_ids,
};

use super::{Client, FailureKind, Halt};
use crate::telegram::inbound::{Refusal, Submit, Submitted};
use store::{
    Damage, HaltState, Intent, IntentState, LocalTarget, NonceState, Owner, Paths, Post, Record,
    ScanState, SentRow, read_with,
};

/// The inbound engine of one configured channel. Its `Debug` shows counts
/// only: ids, bodies and owed texts stay out of every log.
pub struct Worker {
    client: Client,
    paths: Paths,
    started: i64,
    inbound: bool,
    nonce: NonceState,
    intents: BTreeMap<u64, Intent>,
    sent: Vec<SentRow>,
    sent_ids: BTreeSet<String>,
    /// The nonce whose created id could not be written, and whether that
    /// was told.
    unwritten: Option<(String, bool)>,
    held: Vec<String>,
    scan: ScanState,
    seen: BTreeMap<String, i64>,
    records: BTreeMap<String, Record>,
    names: BTreeMap<String, String>,
    minted: BTreeSet<String>,
    halt: HaltState,
    clock_held: bool,
    dead: bool,
    /// The backoff after failed calls, in seconds: 0, or 1 to 60.
    backoff: u64,
    /// The time of a connectivity failure in this cycle, if one fell: the
    /// tick on which the local outage row moves.
    lost_at: Option<i64>,
    /// The step after which a test ends the process; always `None` outside
    /// the tests.
    crash: Option<Crash>,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worker")
            .field("client", &self.client)
            .field("inbound", &self.inbound)
            .field("unresolved", &self.unresolved().count())
            .field("records", &self.records.len())
            .field("seen", &self.seen.len())
            .field("held", &self.held.len())
            .field("dead", &self.dead)
            .finish_non_exhaustive()
    }
}

/// Why the bridge state cannot be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// The state is bound to another endpoint, account, team or channel.
    Bound,
    /// The binding names a provenance store that is not there.
    StoreMissing,
    /// Progress exists without a binding.
    Unbound,
    /// A state file is not what its writer writes.
    Damaged,
    /// A state file could not be written.
    Io,
}

/// The owner's local resolution of one unresolved send intent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// The post exists in Teams under this created id.
    Sent(String),
    /// The post does not exist.
    NotSent,
}

/// Why a resolution was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveError {
    /// No unresolved intent has this nonce.
    NotUnresolved,
    /// The id is already a known created id.
    KnownId,
    /// A created id of this nonce is durable: the bridge settles it, and no
    /// owner word may contradict it.
    Proved,
    /// The open scan holds a candidate for this nonce.
    OpenScanCandidate,
    /// Fewer consecutive clean complete windows than `--not-sent` needs.
    TooFewCleanScans { clean: u8 },
    /// The resolution could not be written.
    Io,
}

/// What one cycle did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cycle {
    /// Owner roots carried into a session's chat.
    pub asked: usize,
    /// Eligible roots held behind an unresolved send intent.
    pub held: usize,
    /// Teams roots created.
    pub posted: usize,
    /// Local notices, already appended to the alerts file.
    pub notices: Vec<Notice>,
    /// When the next cycle should run at the earliest.
    pub retry_after: Duration,
}

/// A local notice: never a Teams post and never a journal row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Halt(Halt),
    Failure(FailureKind),
    Stale,
    Foreign,
    Application,
    Malformed,
    Collision,
    MintUnreadable,
    CursorRestart,
    RootTooLarge {
        note: &'static str,
    },
    Growth {
        pages: usize,
    },
    Held {
        nonce: String,
        count: usize,
    },
    DuplicateNonce {
        nonce: String,
    },
    ClockBack,
    SentIdsUnwritten,
    PostSkipped,
    /// A connectivity episode open since `since` reached ten minutes.
    Outage {
        since: i64,
    },
    /// What became of the episode's local row, when it was not delivered.
    OutageDelivery(LocalOutcome),
    /// The local row was pasted once, stopped before Enter and retired.
    OutageHeld(&'static str),
}

/// The read-only projection of the bridge state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    /// Nonces of send intents whose outcome is unknown, oldest first.
    pub unresolved: Vec<String>,
    /// Roots the current scan holds.
    pub held: usize,
    /// Active durable halts.
    pub halts: Vec<Halt>,
    /// The rate hold, epoch seconds.
    pub not_before: Option<i64>,
    /// Whether the clock runs behind the persisted clock.
    pub clock_held: bool,
    /// The start of the open connectivity episode, epoch seconds.
    pub reach: Option<i64>,
    /// The last successful worker operation, epoch seconds.
    pub last_ok: Option<i64>,
}

/// The effects beside the wire.
pub trait Effects: Submit {
    /// Whether the journal holds the console ask `id` of incarnation `session_id`.
    ///
    /// # Errors
    /// The journal cannot be read strictly.
    fn replayed(&self, dir: &Path, session_id: &str, id: &str) -> Result<bool, Unreadable>;

    /// Whether any opening in the journal has reference `id`.
    ///
    /// # Errors
    /// The journal cannot be read strictly.
    fn claimed(&self, dir: &Path, id: &str) -> Result<bool, Unreadable>;

    /// The quota answer as rendered at `now`.
    fn quota(&self, now: i64) -> String;

    /// Deliver the local outage row `text` to `target`'s seat as a tracked
    /// `send` with the reference `id`. The default delivers nothing.
    fn notify(&self, _target: &LocalTarget, _text: &str, _id: &str) -> Submitted {
        Submitted::No(Refusal::Hard, String::new())
    }

    /// Whether `target`'s journal holds the strict `send` record `id` of its
    /// incarnation.
    ///
    /// # Errors
    /// The journal cannot be read strictly; the default never reads one.
    fn notified(&self, _target: &LocalTarget, _id: &str) -> Result<bool, Unreadable> {
        Err(Unreadable)
    }

    /// A fresh request id for the local row.
    fn mint(&self) -> String {
        crate::launch::generate_uuid()
    }
}

/// A journal that cannot be read strictly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// Why a step ended the rest of its cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// No further call this cycle: a failure, a halt or a hold.
    Calls,
    /// A durable write failed or a test crash point was reached: the worker
    /// does nothing more until it is opened again.
    Dead,
}

type Step<T = ()> = Result<T, Stop>;

const HALT_ORDER: [(&str, Halt); 4] = [
    ("auth", Halt::Auth),
    ("send", Halt::Send),
    ("target", Halt::Target),
    ("account", Halt::Account),
];

impl Worker {
    /// Open the bridge state for `client`'s channel, deciding before any call
    /// whether the state is this channel's, and recovering every interrupted
    /// send and selection.
    ///
    /// # Errors
    /// The state is bound elsewhere, has progress without a binding, misses
    /// its provenance store, is damaged, or cannot be written.
    pub fn open(client: Client, state: &Path, started: i64) -> Result<Self, OpenError> {
        let digest = client.settings().binding_digest();
        let paths = Paths::new(state, &digest);
        store::make_dir(state).map_err(|_| OpenError::Io)?;
        // Every state directory is a real one or absent, checked from the
        // root down so each status read stands on a proven parent: a link is
        // never followed.
        let dirs = [
            paths.root.join("targets"),
            paths.store.clone(),
            paths.store_file("intents"),
            paths.ingress_dir(),
        ];
        if !store::is_dir(state) || !dirs.iter().all(|dir| store::absent_or_dir(dir)) {
            return Err(OpenError::Damaged);
        }
        let unbound = Self::bind(&paths, &digest)?;
        let inbound = !client.settings().allowed_user_ids().is_empty();
        let mut worker = Self {
            client,
            paths,
            started,
            inbound,
            nonce: NonceState::fresh(),
            intents: BTreeMap::new(),
            sent: Vec::new(),
            sent_ids: BTreeSet::new(),
            unwritten: None,
            held: Vec::new(),
            scan: ScanState::default(),
            seen: BTreeMap::new(),
            records: BTreeMap::new(),
            names: BTreeMap::new(),
            minted: BTreeSet::new(),
            halt: HaltState::default(),
            clock_held: false,
            dead: false,
            backoff: 0,
            lost_at: None,
            crash: None,
        };
        // A store without a scan file numbers its scans from 0 again.
        let scanless = !store::occupied(&worker.paths.file("scan"));
        worker.load().map_err(|Damage| OpenError::Damaged)?;
        // An intent written before the clean count existed counts from the
        // first window that may still count, as if dispatched now.
        let next = worker.first_countable();
        for intent in worker.intents.values_mut() {
            if intent.state == IntentState::Dispatched && intent.clean.is_none() {
                intent.clean = Some(store::Clean { count: 0, next });
            }
        }
        // Without its scan file (a store taken back after a rebaseline, or a
        // bound one whose file is gone) the clean evidence of every
        // unresolved intent names windows of numbers that start again: it is
        // void and re-arms durably before the binding names the store, so a
        // crash between the writes repeats the reset.
        if scanless {
            let seqs: Vec<u64> = worker
                .intents
                .iter()
                .filter(|(_, intent)| intent.state == IntentState::Dispatched)
                .map(|(seq, _)| *seq)
                .collect();
            for seq in seqs {
                if let Some(intent) = worker.intents.get_mut(&seq) {
                    intent.clean = Some(store::Clean { count: 0, next });
                }
                worker.save_intent(seq).map_err(|_| OpenError::Io)?;
            }
        }
        // A store is bound only after it loaded whole.
        if unbound {
            store::write(&worker.paths.file("binding"), &render_binding(&digest))
                .map_err(|_| OpenError::Io)?;
        }
        worker.recover().map_err(|_| OpenError::Io)?;
        Ok(worker)
    }

    /// The four ordered binding cases. `Ok(true)` when the state is not bound yet and the store for `digest`
    /// is there, newly built or reused: the caller binds it once it loaded.
    fn bind(paths: &Paths, digest: &str) -> Result<bool, OpenError> {
        let binding = read_with(&paths.file("binding"), parse_binding)
            .map_err(|Damage| OpenError::Damaged)?;
        let store_there = store::is_dir(&paths.store);
        match binding {
            Some(bound) if bound != digest => Err(OpenError::Bound),
            Some(_) if !store_there => Err(OpenError::StoreMissing),
            Some(_) => Ok(false),
            None => {
                let progress = ["scan", "seen", "halt", "current_target", "ingress"]
                    .iter()
                    .any(|name| store::occupied(&paths.file(name)));
                if progress {
                    return Err(OpenError::Unbound);
                }
                if !store_there {
                    Self::bootstrap(paths, digest).map_err(|_| OpenError::Io)?;
                }
                Ok(true)
            }
        }
    }

    /// Build a provenance store whole beside its final name, then rename it.
    fn bootstrap(paths: &Paths, digest: &str) -> std::io::Result<()> {
        let targets = paths.root.join("targets");
        store::make_dir(&targets)?;
        let staging = targets.join(format!(".new-{digest}-{}", std::process::id()));
        if store::occupied(&staging) {
            std::fs::remove_dir_all(&staging)?;
        }
        store::make_dir(&staging.join("intents"))?;
        store::write(&staging.join("nonce"), &render_nonce(&NonceState::fresh()))?;
        store::write(&staging.join("sent-ids"), "")?;
        store::write(&staging.join("held"), "")?;
        store::sync_dir(&staging.join("intents"))?;
        store::sync_dir(&staging)?;
        std::fs::rename(&staging, &paths.store)?;
        store::sync_dir(&targets)
    }

    /// Resolve one unresolved intent by the owner's word.
    ///
    /// # Errors
    /// The nonce is not unresolved, a created id of it is durable, the id is
    /// already known, or the resolution could not be written.
    pub fn resolve(&mut self, nonce: &str, resolution: Resolution) -> Result<(), ResolveError> {
        let seq = self.unproved(nonce)?;
        let done = match resolution {
            Resolution::Sent(id) => {
                if id.is_empty() || self.sent_ids.contains(&id) {
                    return Err(ResolveError::KnownId);
                }
                self.created(seq, id).map(drop)
            }
            Resolution::NotSent => self.close_intent(seq, IntentState::NotSent),
        };
        done.map_err(|_| ResolveError::Io)
    }

    /// Whether a durable write failed: a dead worker makes no further call,
    /// and its daemon exits so the next revive reopens the state.
    #[must_use]
    pub const fn is_dead(&self) -> bool {
        self.dead
    }

    /// Resolve one unresolved intent by the owner's word, under the limits
    /// of `ae teams resolve`: a durable proof first, then for `NotSent` no
    /// candidate in the open scan and two consecutive clean complete windows.
    ///
    /// # Errors
    /// As [`Worker::resolve`], plus the open-scan candidate and the count.
    pub fn resolve_checked(
        &mut self,
        nonce: &str,
        resolution: Resolution,
    ) -> Result<(), ResolveError> {
        let seq = self.unproved(nonce)?;
        if resolution == Resolution::NotSent {
            let fresh = self
                .scan
                .candidates
                .iter()
                .filter(|(candidate, _)| candidate == nonce)
                .flat_map(|(_, ids)| ids.iter())
                .any(|id| !self.sent_ids.contains(id));
            if fresh {
                return Err(ResolveError::OpenScanCandidate);
            }
            let clean = self
                .intents
                .get(&seq)
                .and_then(|intent| intent.clean)
                .map_or(0, |clean| clean.count);
            if clean < store::CLEAN_NEEDED {
                return Err(ResolveError::TooFewCleanScans { clean });
            }
        }
        self.resolve(nonce, resolution)
    }

    /// The seq of the unresolved intent `nonce` that no durable created id
    /// proves. A created id the bridge already holds is written and settled
    /// first; one that stays unsettled refuses every owner word.
    fn unproved(&mut self, nonce: &str) -> Result<u64, ResolveError> {
        if self.dead {
            return Err(ResolveError::Io);
        }
        if self.unwritten.is_some() && self.flush_unwritten().is_err() {
            return Err(ResolveError::Io);
        }
        let seq = self
            .intents
            .iter()
            .find(|(_, intent)| intent.nonce == nonce && intent.state == IntentState::Dispatched)
            .map(|(seq, _)| *seq)
            .ok_or(ResolveError::NotUnresolved)?;
        if self.sent.iter().any(|row| row.nonce == nonce) {
            return Err(ResolveError::Proved);
        }
        Ok(seq)
    }

    /// Append one line to the alerts file, durably for the caller: unlike a
    /// notice, an owner's audit line reports its failure.
    ///
    /// # Errors
    /// The line could not be appended.
    pub fn append_alert(&self, line: &str) -> std::io::Result<()> {
        store::append_log(&self.paths.file("alerts"), line)
    }

    /// The read-only projection of the bridge state.
    #[must_use]
    pub fn status(&self) -> Status {
        Status {
            unresolved: self.unresolved().map(|(_, nonce)| nonce).collect(),
            held: self.held.len(),
            halts: HALT_ORDER
                .iter()
                .filter(|(kind, _)| self.halted(kind))
                .map(|(_, halt)| *halt)
                .collect(),
            not_before: self.halt.not_before,
            clock_held: self.clock_held,
            reach: self.halt.reach.as_ref().map(|reach| reach.start),
            last_ok: self.halt.last_ok,
        }
    }

    /// The asks this bridge carried, or may have carried, into a session's
    /// chat, oldest root first.
    #[must_use]
    pub fn carried(&self) -> Vec<Carried> {
        carried::project(self.records.values())
    }

    /// The unresolved intents, oldest first.
    fn unresolved(&self) -> impl Iterator<Item = (u64, String)> + '_ {
        self.intents
            .iter()
            .filter(|(_, intent)| intent.state == IntentState::Dispatched)
            .map(|(seq, intent)| (*seq, intent.nonce.clone()))
    }

    fn halted(&self, kind: &str) -> bool {
        self.halt.halts.iter().any(|row| row.kind == kind)
    }

    /// Persist `text` at `path`, or end the worker.
    fn persist(&mut self, path: &Path, text: &str) -> Step {
        store::write(path, text).map_err(|_| self.die())
    }

    fn die(&mut self) -> Stop {
        self.dead = true;
        Stop::Dead
    }

    fn save_halt(&mut self) -> Step {
        let text = render_halt(&self.halt);
        let path = self.paths.file("halt");
        self.persist(&path, &text)
    }

    fn save_scan(&mut self) -> Step {
        let text = render_scan(&self.scan);
        let path = self.paths.file("scan");
        self.persist(&path, &text)
    }

    fn save_nonce(&mut self) -> Step {
        let text = render_nonce(&self.nonce);
        let path = self.paths.store_file("nonce");
        self.persist(&path, &text)
    }

    fn save_record(&mut self, id: &str) -> Step {
        let Some(record) = self.records.get(id) else {
            return Ok(());
        };
        let text = render_record(record);
        let dir = self.paths.ingress_dir();
        if !store::is_dir(&dir) && store::make_one_dir(&dir).is_err() {
            return Err(self.die());
        }
        let path = self.paths.record(id);
        self.persist(&path, &text)
    }

    fn save_intent(&mut self, seq: u64) -> Step {
        let Some(intent) = self.intents.get(&seq) else {
            return Ok(());
        };
        let text = render_intent(intent);
        let path = self.paths.intent(&intent.nonce);
        self.persist(&path, &text)
    }

    /// Whether a local episode or notice key was already told.
    fn told(&self, key: &str) -> bool {
        self.halt.told.iter().any(|told| told == key)
    }

    /// Mark `key` told; true when it was not told before.
    fn tell(&mut self, key: &str) -> bool {
        if self.told(key) {
            return false;
        }
        self.halt.told.push(key.to_owned());
        true
    }

    fn untell(&mut self, key: &str) -> bool {
        let before = self.halt.told.len();
        self.halt.told.retain(|told| told != key);
        before != self.halt.told.len()
    }

    /// Emit one local notice: the alerts file and the cycle report.
    fn notice(&self, notice: Notice, now: i64, out: &mut Cycle) {
        let line = format!("{} {notice:?}\n", crate::time::Timestamp::from_epoch(now));
        let _ = store::append_log(&self.paths.file("alerts"), &line);
        out.notices.push(notice);
    }

    /// Owner kind of a post.
    fn owner_post(&mut self, owner: &Owner) -> Option<&mut Post> {
        match owner {
            Owner::Ledger(id) => self.records.get_mut(id).map(|record| &mut record.post),
            Owner::Row { .. } | Owner::Decide { .. } => None,
            Owner::Episode(key) => self
                .halt
                .episodes
                .iter_mut()
                .find(|episode| &episode.key == key)
                .map(|episode| &mut episode.post),
        }
    }

    fn save_owner(&mut self, owner: &Owner) -> Step {
        match owner {
            Owner::Ledger(id) => self.save_record(&id.clone()),
            Owner::Episode(_) => self.save_halt(),
            Owner::Row { .. } | Owner::Decide { .. } => Ok(()),
        }
    }

    /// Test only: simulate a dead process right after `point` is durable.
    #[cfg(test)]
    pub(crate) fn crash_at(&mut self, point: Crash) {
        self.crash = Some(point);
    }

    /// After a durable step: a test may end the process here.
    fn at(&mut self, point: Crash) -> Step {
        if self.crash == Some(point) {
            return Err(self.die());
        }
        Ok(())
    }
}

/// A durable step after which a test simulates a dead process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Crash {
    Seq,
    Prepared,
    Bound,
    Dispatched,
    SentId,
    Settled,
    ChatPinned,
    ChatOutcome,
    SelectionPinned,
    SelectionWritten,
    Answered,
    PageDisposed,
    PageCheckpointed,
    /// An outage close told its local diagnostic and wrote nothing yet.
    OutageTold,
}

/// The durable halts of the state directory `state`, in status order, read
/// without opening the worker; none when nothing was ever halted.
///
/// # Errors
/// The halt file is there and cannot be read or parsed strictly.
pub fn read_halts(state: &Path) -> Result<Vec<Halt>, Unreadable> {
    let halt = read_with(&state.join("halt"), store::parse_halt).map_err(|Damage| Unreadable)?;
    let rows = halt.map(|halt| halt.halts).unwrap_or_default();
    Ok(HALT_ORDER
        .iter()
        .filter(|(kind, _)| rows.iter().any(|row| row.kind == *kind))
        .map(|(_, halt)| *halt)
        .collect())
}

/// The unresolved intents and the held root count of the bridge state
/// `state`, read only: `None` when nothing was ever bound and no progress
/// exists. Binding follows [`Worker::open`]'s four cases, and every other
/// shape is damage: no link is followed and nothing is created.
///
/// # Errors
/// The state, its binding or its bound store cannot be read strictly.
pub fn read_unresolved(
    state: &Path,
    digest: Option<&str>,
) -> Result<Option<(Vec<UnresolvedView>, usize)>, Unreadable> {
    if !store::absent_or_dir(state) {
        return Err(Unreadable);
    }
    if !store::is_dir(state) {
        return Ok(None);
    }
    let root = Paths::new(state, "");
    let binding =
        read_with(&root.file("binding"), store::parse_binding).map_err(|Damage| Unreadable)?;
    let Some(bound) = binding else {
        let progress = ["scan", "seen", "halt", "current_target", "ingress"]
            .iter()
            .any(|name| store::occupied(&root.file(name)));
        return if progress { Err(Unreadable) } else { Ok(None) };
    };
    if digest.is_some_and(|digest| digest != bound) {
        return Err(Unreadable);
    }
    let paths = Paths::new(state, &bound);
    let dirs = [
        paths.root.join("targets"),
        paths.store.clone(),
        paths.store_file("intents"),
        paths.ingress_dir(),
    ];
    if !store::is_dir(&paths.store) || !dirs.iter().all(|dir| store::absent_or_dir(dir)) {
        return Err(Unreadable);
    }
    store::unresolved_view(state, &bound)
        .map(Some)
        .map_err(|Damage| Unreadable)
}

/// The halts an owner's `ae teams start` releases: everything but `Auth`,
/// which the worker re-checks by itself, and the rate hold, which is time.
const RELEASABLE: [Halt; 3] = [Halt::Send, Halt::Target, Halt::Account];

impl Worker {
    /// Release the `Send`, `Target` and `Account` halts by the owner's word,
    /// with no gateway call: the rows go durably, `Auth` and the rate hold
    /// stay, and each released halt leaves one local line in the alerts file.
    /// Returns the released halts in status order.
    ///
    /// # Errors
    /// The worker is dead, or the halt file could not be written.
    pub fn release_halts(&mut self) -> Result<Vec<Halt>, ResolveError> {
        if self.dead {
            return Err(ResolveError::Io);
        }
        let released: Vec<(&str, Halt)> = HALT_ORDER
            .iter()
            .filter(|(kind, halt)| RELEASABLE.contains(halt) && self.halted(kind))
            .copied()
            .collect();
        if released.is_empty() {
            return Ok(Vec::new());
        }
        self.halt
            .halts
            .retain(|row| !released.iter().any(|(kind, _)| row.kind == *kind));
        self.save_halt().map_err(|_| ResolveError::Io)?;
        let now = crate::time::Timestamp::now();
        for (_, halt) in &released {
            let line = format!("{now} Released({halt:?})\n");
            let _ = store::append_log(&self.paths.file("alerts"), &line);
        }
        Ok(released.into_iter().map(|(_, halt)| halt).collect())
    }
}

#[cfg(test)]
mod tests;
