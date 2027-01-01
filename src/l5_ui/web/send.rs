//! `POST /api/send`: one owner ask per draft id, waiting in this listener's
//! memory in post order per seat until its seat is ready, and carried by one
//! send worker through the console's own owner admission and the helpers'
//! tracked path. The owner chat's waiting model decides each attempt.
//!
//! A read worker never waits for a carry. It answers a draft id from the
//! waiting queue or the kept answers when it is there, from its durable claim
//! when one exists, and otherwise checks the nonce and the displayed route,
//! binds the seat and queues the draft. The send worker claims a draft
//! durably right before its first input, carries it, and settles the claim
//! with what became of it; a claim without an outcome is never carried again
//! by another listener, so a lost listener answers its retry "unknown", never
//! a second ask. A waiting draft lives only in this listener's memory: one
//! that stopped sends it never.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::auth;
use super::claim::{self, Claim, Claims, Lookup, Word};
use super::clock::Clock;
use super::http::{self, Response};
use super::nonce;
use super::state::{self, RouteFacts};
use crate::console::queue::{moved, seat_modelled, seat_not_ready, seat_steer};
use crate::console::submit::{self, Admission};
use crate::console::target::RoleRoute;
use crate::console::waiting::{
    self, Attempt, Begin, Close, Effect, Key, Next, RecordProof, Row, Settled, Standing, Waiting,
};
use crate::json::Value;
use crate::time::Timestamp;
use crate::tracked::{self, Bound, Kind, ReasonClass, Receipt, WaitClass};

/// The answer to a draft that may have landed and is never sent again.
pub const UNKNOWN: &str = "unknown: may have landed, not resent";
/// The answer to a nonce that is forged, expired or pruned.
pub const EXPIRED: &str = "expired draft id: send it as a new message";
/// The answer to a known draft id sent with other text or another route.
pub const MISMATCH: &str = "this draft id was sent with other text or route";
/// The answer to a route that is no longer the orchestrator's.
pub const CHANGED: &str = "the orchestrator changed, reload";
/// The answer to a decision answer whose item left the board or whose text
/// changed since the page showed it.
pub const DECISION_CHANGED: &str = "the decision changed, reload";
/// The stable `error` word of every 503 a draft gets before it is accepted: the
/// queue is full, admission is closed or the acceptor is full. Its `why` names
/// which.
pub const BUSY: &str = "busy, retry";
/// The `why` of a draft refused while admission is closed for a follow.
const CLOSED: &str = "ae web is switching to a new version";
/// The most Unicode scalar values of an answer to a decision.
pub const ANSWER_MAX: usize = 120;
/// The most drafts one listener holds at once: those that wait and those
/// whose answer it keeps after they left the queue without a claim. A draft
/// past it answers [`BUSY`].
pub const RETIRED_MAX: usize = 512;
/// The words of a pasted ask whose submit was not confirmed.
const UNCERTAIN: &str = "uncertain: pasted, its submit not confirmed; not resent";
/// What a draft whose busy steer may have landed in the running turn says.
const STEERED: &str =
    "held: may have landed in the running turn; not resent, check the orchestrator";

/// The doubt word of a draft paused after a busy steer
/// ([`Standing::Paused`]).
const STEERED_DOUBT: &str = "steered";

/// The doubt of a paused draft that Retry may send again, once confirmed.
const UNKNOWN_DOUBT: &str = "unknown";
/// The receipt words of a withdrawn draft.
const WITHDRAWN: &str = "withdrawn";
/// The refusal of a control for a draft id that does not wait here.
const NOT_WAITING: &str = "this draft id is not waiting";
/// What a retry of a paused draft asks before it may paste again.
const RETRY_ASK: &str = "retry may paste a second copy if the first landed — Confirm sends it again with the same id, Keep leaves it paused";
/// The body a seat proof is made with: the words are proven by every attempt.
const PROOF_BODY: &str = "a waiting web draft";
/// The most bytes of refusal words a claim keeps.
const WORDS_MAX: usize = 1024;
/// The longest wait of the send worker between two looks at the queue and
/// the stop flag.
const POLL: Duration = Duration::from_secs(1);
/// The listener seconds between two prunes of the claim store.
const PRUNE_EVERY: u64 = 60 * 60;
/// The listener seconds a draft that expired with no claim keeps its answer,
/// counted from its expiry.
const EXPIRED_KEPT: u64 = 30 * 60;
/// The drafts whose claim could not be written that wait to be told, the
/// oldest dropped first.
const FAILED_KEPT: usize = 8;

/// Where the send worker stops so a test can cut it there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Point {
    /// One look proved the draft can steer the busy seat's running turn, and
    /// its row says so; no claim, custody or input exists yet.
    Steering {
        /// The request id the steer will carry.
        id: String,
    },
    /// The claim is durable; nothing is carried yet.
    Claimed {
        /// The request id the claim names.
        id: String,
    },
    /// Admission proved the route and the launch expectation is captured; the
    /// tracked delivery is next.
    BeforeInput {
        /// The request id.
        id: String,
    },
    /// The input is done and no opening is recorded yet.
    Carried {
        /// The request id.
        id: String,
    },
    /// The opening is recorded and the claim has no outcome yet.
    Opened {
        /// The request id.
        id: String,
    },
    /// A steer sent its one Enter and has read no receipt yet.
    ReceiptWait {
        /// The request id.
        id: String,
    },
}

/// Whether the send worker goes on past a [`Point`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Go on.
    Go,
    /// End the attempt here and write nothing more, as a lost listener would:
    /// the draft pauses in memory, never read as sent.
    Halt,
}

/// What the send worker asks at each [`Point`], and how a listener replaces
/// itself with a new core.
pub trait Hooks: Send + Sync {
    /// The worker reached `point`.
    fn at(&self, point: Point) -> Flow {
        let _ = point;
        Flow::Go
    }

    /// Replace this process with `argv`; returns only when that failed.
    fn exec(&self, argv: &[String]) -> io::Error {
        let _ = argv;
        io::Error::other("no exec in this listener")
    }

    /// How long a carry to a seat whose input box ae cannot read may wait
    /// for it before it defers.
    fn defer(&self) -> Duration {
        crate::deliver::DEFAULT_DEFER
    }
}

/// The production hooks: no cut, the real exec, and the deferral the command
/// line was started with.
struct Live {
    defer: Duration,
}

impl Hooks for Live {
    fn exec(&self, argv: &[String]) -> io::Error {
        crate::run::exec_unchanged(argv)
    }

    fn defer(&self) -> Duration {
        self.defer
    }
}

/// How a listener sends: the state root whose orchestrator it sends to and
/// whose claims it keeps, and its hooks.
pub struct Sends {
    /// The state root.
    pub root: PathBuf,
    /// The hooks.
    pub hooks: Arc<dyn Hooks>,
}

impl Sends {
    /// The production sends of state root `root`, each carry deferring after
    /// the default [`crate::deliver::DEFAULT_DEFER`] on a busy seat.
    #[must_use]
    pub fn live(root: PathBuf) -> Self {
        Self::live_with(root, crate::deliver::DEFAULT_DEFER)
    }

    /// [`Sends::live`] deferring after `defer`, the command line's own
    /// setting, as the helpers do.
    #[must_use]
    pub fn live_with(root: PathBuf, defer: Duration) -> Self {
        Self {
            root,
            hooks: Arc::new(Live { defer }),
        }
    }
}

/// The listener's own second: its wall second at start plus the monotonic
/// time since, so a wall clock moved backward never makes a nonce younger.
#[derive(Clone)]
pub(crate) struct Epoch {
    clock: Arc<dyn Clock>,
    start: Instant,
    at_start: u64,
}

impl Epoch {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            start: clock.now(),
            at_start: u64::try_from(clock.epoch()).unwrap_or(0),
            clock,
        }
    }

    pub(crate) fn now(&self) -> u64 {
        let since = self.clock.now().saturating_duration_since(self.start);
        self.at_start.saturating_add(since.as_secs())
    }

    /// The monotonic now of the listener's clock: the admission deadlines of
    /// the waiting drafts read it, and nothing else in the queue does.
    pub(crate) fn instant(&self) -> Instant {
        self.clock.now()
    }
}

/// One accepted draft, by its waiting record.
#[derive(Debug, Clone)]
struct Entry {
    /// The claim name of its draft id.
    name: String,
    payload: String,
    route: String,
    /// The listener second its nonce was issued: its answer is kept until
    /// the nonce expires.
    issued_at: u64,
    /// The main seat's name, as receipts name it.
    seat: String,
    /// The orchestrator session's name.
    to: String,
    text: String,
    /// The decision this draft answers, proved again at every attempt.
    decide: Option<Decide>,
    /// The ask id every attempt carries, and the time and entropy it was
    /// minted from.
    id: String,
    minted: (Timestamp, u64),
    /// The seat as the post bound it: every attempt goes to it or to none.
    bound: Bound,
    /// The queue it waits in.
    key: Key,
    /// ae cannot read the seat's input box: one attended attempt, no wait.
    direct: bool,
    /// Its claim, once the first attempt wrote it: no later attempt writes
    /// another.
    claim: Option<Claim>,
    /// An earlier attempt may have landed: every later receipt but `sent`
    /// says so.
    doubt: bool,
}

/// The answer kept for a draft that left the queue without a claim, until
/// its nonce expires.
struct Retired {
    receipt: Claim,
    until: u64,
}

/// Admission, the waiting drafts and the answers kept for those that left,
/// under the one lock every post, control and attempt step takes.
struct Gate {
    open: bool,
    waiting: Waiting,
    /// Every accepted draft by its waiting record.
    entries: HashMap<String, Entry>,
    /// Each accepted draft's waiting record by its claim name.
    names: HashMap<String, String>,
    /// The kept answers by claim name.
    retired: HashMap<String, Retired>,
    /// The drafts whose claim the worker could not write, oldest first, at
    /// most [`FAILED_KEPT`]: each is told to its next retry once, and its
    /// name is fresh again after that.
    failed: VecDeque<Failed>,
}

impl Gate {
    fn new() -> Self {
        Self {
            open: true,
            waiting: Waiting::with_item_expiry(),
            entries: HashMap::new(),
            names: HashMap::new(),
            retired: HashMap::new(),
            failed: VecDeque::new(),
        }
    }

    /// Drop every kept answer whose nonce expired before listener second
    /// `now`.
    fn prune(&mut self, now: u64) {
        self.retired.retain(|_, retired| retired.until >= now);
    }

    /// The record of the accepted draft whose ask id is `id`.
    fn record_of(&self, id: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|(_, entry)| entry.id == id)
            .map(|(record, _)| record.clone())
    }
}

/// A draft whose claim could not be written, so nothing was carried.
struct Failed {
    name: String,
    payload: String,
    route: String,
    words: String,
}

/// The send half of one listener, shared by its read workers, its send
/// worker and its handle.
pub(crate) struct Sending {
    root: PathBuf,
    claims: Claims,
    hooks: Arc<dyn Hooks>,
    key: [u8; 32],
    epoch: Epoch,
    gate: Mutex<Gate>,
    /// Tells a drain that the queue emptied.
    idle: Condvar,
    /// Tells the send worker that a draft may go.
    wake: Condvar,
}

/// The decision a draft answers: a DECIDE item of the board and the bind the
/// page was given for the text it showed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Decide {
    /// The item's canonical id, `D67`.
    item: String,
    /// 64 lowercase hex.
    bind: String,
}

impl Decide {
    /// Exactly `item` and `bind`, each a string, no duplicate: the item a
    /// canonical DECIDE id and the bind 64 lowercase hex.
    fn parse(value: Value) -> Option<Self> {
        let Value::Obj(fields) = value else {
            return None;
        };
        let mut found: [Option<String>; 2] = [None, None];
        for (key, value) in fields {
            let at = ["item", "bind"].iter().position(|name| *name == key)?;
            let Value::Str(text) = value else { return None };
            let slot = found.get_mut(at)?;
            if slot.replace(text).is_some() {
                return None;
            }
        }
        let [Some(item), Some(bind)] = found else {
            return None;
        };
        let id = crate::desk::parse_id(&item)?;
        (id.section == crate::desk::Section::Decide
            && id.to_string() == item
            && auth::is_hex(&bind, 64))
        .then_some(Self { item, bind })
    }

    /// Whether `text` is this decision's line: the item, one space and an
    /// answer of 1 to [`ANSWER_MAX`] Unicode scalar values that holds no
    /// control character, no line or paragraph separator and no space at
    /// either end. The server never strips: the page sends the answer whole.
    fn line_ok(&self, text: &str) -> bool {
        let Some(answer) = text
            .strip_prefix(self.item.as_str())
            .and_then(|rest| rest.strip_prefix(' '))
        else {
            return false;
        };
        !answer.is_empty()
            && answer == answer.trim()
            && answer.chars().count() <= ANSWER_MAX
            && !answer
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
    }
}

/// The shape a hostile body reads as: its text and, for a decision, the item
/// and the bind. Only the shape check; the fuzz target holds it to its grammar.
#[must_use]
pub fn draft_shape(body: &[u8]) -> Option<(String, Option<(String, String)>)> {
    let draft = Draft::parse(body)?;
    Some((
        draft.text,
        draft.decide.map(|decide| (decide.item, decide.bind)),
    ))
}

/// A draft as a page posts it.
struct Draft {
    text: String,
    route: String,
    nonce: String,
    decide: Option<Decide>,
}

impl Draft {
    /// `text` (non-empty), `route` (64 lowercase hex) and `nonce`, each a
    /// string, and optionally `decide` naming the decision the text answers;
    /// anything else is no draft.
    fn parse(body: &[u8]) -> Option<Self> {
        let Ok(Value::Obj(fields)) = http::parse_json_body(body) else {
            return None;
        };
        let mut found: [Option<String>; 3] = [None, None, None];
        let mut decide: Option<Decide> = None;
        let mut named = false;
        for (key, value) in fields {
            if key == "decide" {
                if named {
                    return None;
                }
                named = true;
                decide = Some(Decide::parse(value)?);
                continue;
            }
            let at = ["text", "route", "nonce"]
                .iter()
                .position(|name| *name == key)?;
            let Value::Str(text) = value else { return None };
            let slot = found.get_mut(at)?;
            if slot.replace(text).is_some() {
                return None;
            }
        }
        let [Some(text), Some(route), Some(nonce)] = found else {
            return None;
        };
        if text.is_empty() || !auth::is_hex(&route, 64) {
            return None;
        }
        if decide.as_ref().is_some_and(|decide| !decide.line_ok(&text)) {
            return None;
        }
        Some(Self {
            text,
            route,
            nonce,
            decide,
        })
    }
}

/// Whether `body` is the whole posted draft of the line `name`.
pub(super) fn line_of(name: &str, body: &[u8]) -> bool {
    Draft::parse(body).is_some_and(|draft| {
        auth::is_hex(&draft.nonce, nonce::LEN) && nonce::claim_name(&draft.nonce) == name
    })
}

/// What a control names: exactly its `name`, hex of `len`, and a step when
/// `steps` lists the ones it takes.
fn control(
    body: &[u8],
    (name, len): (&str, usize),
    steps: &[&'static str],
) -> Option<(String, Option<&'static str>)> {
    let Ok(Value::Obj(fields)) = http::parse_json_body(body) else {
        return None;
    };
    let (mut named, mut step) = (None, None);
    for (key, value) in fields {
        let Value::Str(text) = value else { return None };
        let slot = match key.as_str() {
            found if found == name => &mut named,
            "step" if !steps.is_empty() => &mut step,
            _ => return None,
        };
        if slot.replace(text).is_some() {
            return None;
        }
    }
    let named = named.filter(|named| auth::is_hex(named, len))?;
    let step = match step {
        Some(step) => Some(*steps.iter().find(|known| **known == step)?),
        None if steps.is_empty() => None,
        None => return None,
    };
    Some((named, step))
}

/// How one attempt ended for the queue.
enum Step {
    /// Nothing was begun: the seat, a lock or the cap is not free; the draft
    /// waits for `class`.
    Hold(WaitClass),
    /// Nothing was begun: the writer lease is held, and its own refusal read a
    /// record that says its holder sits at this `<session>:<window>`. The
    /// draft waits `held`, and its rows name the place.
    Held(String),
    /// The draft was withdrawn before its attempt began, or the listener is
    /// stopping: nothing more.
    Gone,
    /// The attempt began and ended in this decision. A failed one carries
    /// its own receipt.
    Settled(Settled, Option<(Word, String)>),
    /// The attempt began and its claim could not be written: told once.
    Unrecorded(String),
}

impl Sending {
    /// The send half of a listener keyed `key` at `epoch`.
    pub(crate) fn new(sends: Sends, key: [u8; 32], epoch: Epoch) -> Arc<Self> {
        Arc::new(Self {
            claims: Claims::open(&sends.root),
            root: sends.root,
            hooks: sends.hooks,
            key,
            epoch,
            gate: Mutex::new(Gate::new()),
            idle: Condvar::new(),
            wake: Condvar::new(),
        })
    }

    fn gate(&self) -> MutexGuard<'_, Gate> {
        let mut gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        gate.prune(self.epoch.now());
        gate
    }

    /// `GET /api/nonce`: a fresh draft id, or 503 when no random bytes came.
    pub(crate) fn nonce(&self, random: Option<[u8; 16]>) -> Response {
        let Some(random) = random else {
            return Response::refusal(503, BUSY);
        };
        let minted = nonce::mint(&self.key, self.epoch.now(), random);
        Response::json(200, &Value::obj([("nonce", Value::str(minted))]))
    }

    /// `POST /api/send`: answer a known draft id from the queue, the kept
    /// answers or its claim, else check its nonce and route, bind its seat
    /// and queue it.
    pub(crate) fn post(&self, body: &[u8]) -> Response {
        let Some(draft) = Draft::parse(body) else {
            return Response::refusal(400, http::reason(400));
        };
        if !auth::is_hex(&draft.nonce, nonce::LEN) {
            return Response::refusal(400, http::reason(400));
        }
        let name = nonce::claim_name(&draft.nonce);
        let payload = crate::install::sha256_hex(draft.text.as_bytes());
        if let Some(answer) = held(&self.gate(), &name, &payload, &draft.route) {
            return answer;
        }
        if let Some(answer) = self.known(&name, &payload, &draft.route) {
            return answer;
        }
        let Ok(issued_at) = nonce::verify(&self.key, &draft.nonce, self.epoch.now()) else {
            return Response::refusal(410, EXPIRED);
        };
        let Some(facts) = self.proved(&draft.route) else {
            return Response::refusal(409, CHANGED);
        };
        // The seat as it stands now, read before the lock: tmux answers
        // slowly, and a post never waits for another.
        let bound = bind(&facts);
        let direct = bound
            .as_ref()
            .is_ok_and(|bound| !seat_modelled(&facts.dir, &facts.to, &facts.to, bound));
        let mut gate = self.gate();
        if let Some(answer) = held(&gate, &name, &payload, &draft.route) {
            return answer;
        }
        // Under the queue lock: a name leaves the queue only after its claim
        // settled, so a name neither queued, kept nor claimed now is truly
        // fresh. A claim on disk wins over any failure kept for its name.
        if !matches!(self.claims.lookup(&name), Lookup::Absent) {
            drop(gate);
            return self
                .known(&name, &payload, &draft.route)
                .unwrap_or_else(|| unknown(None));
        }
        if let Some(answer) = told(&mut gate, &name, &payload, &draft.route) {
            return answer;
        }
        if !gate.open {
            return busy(CLOSED);
        }
        // A point-in-time proof, as the route's is: the board still holds the
        // item with the text the page showed. A refusal here spent no draft id.
        if let Some(decide) = &draft.decide
            && !self.decision_stands(&facts.dir, decide)
        {
            return Response::refusal(409, DECISION_CHANGED);
        }
        // The bridge's rule: an answered decision takes no second tap. Read under
        // the lock, so no web answer leaves the queue past it.
        if let Some(decide) = &draft.decide
            && let Some(why) = answered(&facts.dir, decide, None)
        {
            return Response::refusal(409, &why);
        }
        if let Some(decide) = &draft.decide
            && (gate.entries.values())
                .any(|it| it.decide.as_ref().is_some_and(|it| it.item == decide.item))
        {
            let why = format!("{} has a waiting answer: withdraw it first", decide.item);
            return Response::refusal(409, &why);
        }
        // The seat cannot be named now: refused before it was accepted, with
        // nothing queued or kept; a retry of the same draft is checked afresh.
        let bound = match bound {
            Ok(bound) => bound,
            Err(why) => return refused_now(&why),
        };
        let minted = (Timestamp::now(), entropy());
        let id = tracked::request_id(Kind::Ask.id_prefix(), minted.0, minted.1);
        let entry = Entry {
            name,
            payload,
            route: draft.route,
            issued_at,
            key: Key {
                session: facts.uuid.clone(),
                slot: bound.slot.clone(),
                name: bound.name.clone(),
            },
            seat: facts.seat,
            to: facts.to,
            text: draft.text,
            decide: draft.decide,
            id,
            minted,
            bound,
            direct,
            claim: None,
            doubt: false,
        };
        self.accept(gate, entry, body)
    }

    /// Keep `body` and queue `entry`. The line is on disk before the page hears
    /// that it was accepted, so a reload or a restart of ae web loses no words.
    fn accept(&self, mut gate: MutexGuard<'_, Gate>, entry: Entry, body: &[u8]) -> Response {
        let name = entry.name.clone();
        if let Err(why) = self.claims.keep_line(&name, self.epoch.now(), body) {
            let why = format!("not sent: ae web could not keep this line: {why}");
            return Response::refusal(409, &words_of(&why));
        }
        match admit(&mut gate, entry, self.epoch.instant()) {
            Ok(record) => {
                let answer = waiting_answer(&gate, &record);
                drop(gate);
                self.wake.notify_all();
                answer
            }
            Err(refused) => {
                drop(self.claims.forget_line(&name));
                refused
            }
        }
    }

    /// The route the page showed as it stands now, `None` once it moved.
    fn proved(&self, route: &str) -> Option<RouteFacts> {
        state::current_route(&self.root).filter(|facts| state::route_id(&self.key, facts) == route)
    }

    /// Whether the board of the seat at `dir` holds `decide`'s item with the
    /// very text its bind was made for. An unreadable board, no board and a
    /// missing item all say no. The read is one lock-free file of at most
    /// `desk::STORED_CAP` bytes, so no board write waits behind it and it may
    /// run under the gate or the admission lock.
    fn decision_stands(&self, dir: &Path, decide: &Decide) -> bool {
        let Ok(Some(desk)) = crate::deskstore::read(dir) else {
            return false;
        };
        desk.items.iter().any(|item| {
            item.id.to_string() == decide.item
                && state::decide_bind_holds(&self.key, &decide.item, &item.text, &decide.bind)
        })
    }

    /// The answer a claim already gives `name`: `None` when there is none.
    /// An unsettled claim of a draft that still waits here answers from the
    /// queue; one whose name no longer waits is read once more: a name leaves
    /// the queue only after its claim settled, so a settlement that raced the
    /// first read is answered with its receipt, never "unknown".
    fn known(&self, name: &str, payload: &str, route: &str) -> Option<Response> {
        let claim = match self.claims.lookup(name) {
            Lookup::Absent => return None,
            Lookup::Unreadable => return Some(unknown(None)),
            Lookup::Known(claim) => claim,
        };
        if claim.payload != payload || claim.route != route {
            return Some(Response::refusal(409, MISMATCH));
        }
        if claim.outcome.is_some() {
            return Some(answer(&claim));
        }
        if let Some(answer) = held(&self.gate(), name, payload, route) {
            return Some(answer);
        }
        Some(reread(&claim, self.claims.lookup(name)))
    }

    /// `POST /api/withdraw`: take back a queued or paused draft. Its receipt
    /// is kept for every later post of its id.
    pub(crate) fn withdraw(&self, body: &[u8]) -> Response {
        let Some((nonce, _)) = control(body, ("nonce", nonce::LEN), &[]) else {
            return Response::refusal(400, http::reason(400));
        };
        let name = nonce::claim_name(&nonce);
        let mut gate = self.gate();
        if let Some(record) = gate.names.get(&name).cloned() {
            let id = gate
                .entries
                .get(&record)
                .map(|entry| entry.id.clone())
                .unwrap_or_default();
            match gate.waiting.close(Some(&id)) {
                Close::Withdrawn(_) => {
                    drop(self.claims.forget_line(&name));
                    // A draft an earlier attempt may have typed leaves unknown.
                    let receipt =
                        self.leave(&mut gate, &record, (Word::Refused, WITHDRAWN.to_owned()));
                    drop(gate);
                    self.idle.notify_all();
                    self.wake.notify_all();
                    return receipt.map_or_else(|| unknown(Some(&id)), |claim| answer(&claim));
                }
                Close::Refused(why) => return Response::refusal(409, &why),
                Close::NotMine => {}
            }
        }
        self.left(gate, &name)
    }

    /// The answer to a control for `name`, which no longer waits here: the
    /// receipt kept for it or its claim's, the same one its posts get.
    fn left(&self, gate: MutexGuard<'_, Gate>, name: &str) -> Response {
        if let Some(retired) = gate.retired.get(name) {
            return answer(&retired.receipt);
        }
        drop(gate);
        match self.claims.lookup(name) {
            Lookup::Known(claim) => answer(&claim),
            Lookup::Unreadable => unknown(None),
            Lookup::Absent => Response::refusal(409, NOT_WAITING),
        }
    }

    /// `GET /api/lines`: every line `ae web` keeps, with what is true of it now.
    pub(crate) fn lines(&self) -> Response {
        let kept = self.claims.lines(self.epoch.now());
        let gate = self.gate();
        let rows: Vec<Value> = kept
            .into_iter()
            .filter_map(|line| self.row(&gate, line))
            .collect();
        Response::json(200, &Value::obj([("lines", Value::Arr(rows))]))
    }

    /// One kept line as the page draws it; `None` once it is proven sent.
    fn row(&self, gate: &Gate, line: claim::Line) -> Option<Value> {
        let draft = line.body.as_deref().and_then(Draft::parse);
        let (state, words, retry) = match (gate.names.get(&line.name), &draft) {
            (_, None) => (
                "unreadable",
                "this kept line cannot be read".to_owned(),
                false,
            ),
            (Some(record), _) => stands(gate, record)?,
            (None, Some(draft)) => ("kept", self.left_words(gate, &line.name, draft)?, false),
        };
        let (nonce, text) = draft.map_or((String::new(), Value::Null), |draft| {
            let shown = super::chat::plain(&draft.text, super::chat::BODY_MAX);
            (draft.nonce, Value::str(shown))
        });
        Some(Value::obj([
            ("line", Value::str(line.name)),
            ("nonce", Value::str(nonce)),
            ("text", text),
            ("at", Value::Num(i64::try_from(line.at).unwrap_or(0))),
            ("state", Value::str(state)),
            ("retry", Value::Bool(retry)),
            ("words", Value::str(words)),
        ]))
    }

    /// What is true of a line that waits here no more, by its kept answer or its
    /// claim: only a claim that was never written proves it was never sent.
    fn left_words(&self, gate: &Gate, name: &str, draft: &Draft) -> Option<String> {
        let claim = match gate.retired.get(name) {
            Some(retired) => Some(retired.receipt.clone()),
            None => match self.claims.lookup(name) {
                Lookup::Absent => return Some("queued, never sent".to_owned()),
                Lookup::Known(claim) => Some(claim),
                Lookup::Unreadable => None,
            },
        };
        let payload = crate::install::sha256_hex(draft.text.as_bytes());
        let claim = claim.filter(|claim| claim.payload == payload && claim.route == draft.route);
        match claim.and_then(|claim| claim.outcome) {
            Some(outcome) if outcome.word == Word::Sent => {
                drop(self.claims.forget_line(name));
                None
            }
            Some(outcome) if outcome.word != Word::Unknown => {
                let why = match outcome.words.as_str() {
                    "" => CHANGED,
                    why => why.strip_prefix("not sent: ").unwrap_or(why),
                };
                Some(format!("not sent: {why}"))
            }
            _ => Some("may already have been sent".to_owned()),
        }
    }

    /// `POST /api/clear`: forget a kept line that does not wait here.
    pub(crate) fn clear(&self, body: &[u8]) -> Response {
        let Some((name, _)) = control(body, ("line", 64), &[]) else {
            return Response::refusal(400, http::reason(400));
        };
        if self.gate().names.contains_key(&name) {
            return Response::refusal(409, "this line is waiting: withdraw it first");
        }
        if let Err(why) = self.claims.forget_line(&name) {
            let why = format!("ae web could not remove this kept line: {why}");
            return Response::refusal(409, &words_of(&why));
        }
        Response::json(200, &Value::obj([("cleared", Value::Bool(true))]))
    }

    /// `POST /api/retry`: `ask` warns before a paused draft is pasted again,
    /// `confirm` queues it at its seat's head with the same id, `keep` leaves
    /// it paused. A draft that no longer waits answers its receipt, as a
    /// withdrawal does.
    pub(crate) fn retry(&self, body: &[u8]) -> Response {
        let steps = ["ask", "confirm", "keep"];
        let Some((nonce, Some(step))) = control(body, ("nonce", nonce::LEN), &steps) else {
            return Response::refusal(400, http::reason(400));
        };
        let name = nonce::claim_name(&nonce);
        let mut gate = self.gate();
        let Some(record) = gate.names.get(&name).cloned() else {
            return self.left(gate, &name);
        };
        let id = gate
            .entries
            .get(&record)
            .map(|entry| entry.id.clone())
            .unwrap_or_default();
        // A steer that may have landed is never sent again, nor asked to be.
        if gate.waiting.standing(&id) == Some(Standing::Paused(STEERED_DOUBT)) {
            return Response::refusal(409, STEERED);
        }
        let done = match step {
            "ask" if gate.waiting.standing(&id) == Some(Standing::Confirming) => Ok(()),
            "ask" => gate.waiting.retry(&id).map(drop),
            yes => gate.waiting.confirm(&id, yes == "confirm"),
        };
        if let Err(why) = done {
            return Response::refusal(409, &why);
        }
        if step == "ask" {
            return Response::json(
                200,
                &Value::obj([
                    ("state", Value::str("confirm")),
                    ("id", Value::str(id)),
                    ("words", Value::str(RETRY_ASK)),
                ]),
            );
        }
        let answer = waiting_answer(&gate, &record);
        drop(gate);
        self.wake.notify_all();
        answer
    }

    /// Close admission for the carry in flight and wait up to `wait` for it to
    /// end: whether nothing then waits, is paused or is carried. A draft that
    /// waits for its seat, is paused or awaits a confirmation can stay for its
    /// own 30 minutes, so with one of them this answers `false` at once and
    /// leaves admission open: closing it would answer every new post 503 for
    /// the whole wait, again and again, for as long as the seat stays busy.
    /// Past that check admission stays closed, whatever this answers, until
    /// [`Self::reopen`].
    pub(crate) fn drain(&self, wait: Duration) -> bool {
        let mut gate = self.gate();
        if gate.waiting.waiting() > 0 {
            return false;
        }
        gate.open = false;
        let (gate, _) = self
            .idle
            .wait_timeout_while(gate, wait, |gate| {
                gate.waiting.busy() && gate.waiting.waiting() == 0
            })
            .unwrap_or_else(PoisonError::into_inner);
        !gate.waiting.busy()
    }

    /// Admit sends again.
    pub(crate) fn reopen(&self) {
        self.gate().open = true;
    }

    /// Replace this process with `argv` through the hooks.
    pub(crate) fn exec(&self, argv: &[String]) -> io::Error {
        self.hooks.exec(argv)
    }

    /// The send worker: one attempt at a time until `stop`, the claim store
    /// pruned at start and once per [`PRUNE_EVERY`]. Once stopped it begins
    /// nothing: the drafts that wait leave with the listener.
    pub(crate) fn work(&self, stop: &AtomicBool) {
        let mut pruned: Option<u64> = None;
        loop {
            let now = self.epoch.now();
            if pruned.is_none_or(|at| now.saturating_sub(at) >= PRUNE_EVERY) {
                self.claims.prune(now);
                pruned = Some(now);
            }
            let mut gate = self.gate();
            if stop.load(Ordering::SeqCst) {
                gate.waiting.stop();
                return;
            }
            // The drafts past their own deadline leave first, each alone, so
            // no carry begins ahead of one.
            let late = gate.waiting.overdue(self.epoch.instant());
            if !late.is_empty() {
                self.returned_overdue(&mut gate, late);
            }
            match gate.waiting.next(Instant::now()) {
                Next::Attempt(record) => {
                    drop(gate);
                    self.attempt(&record, stop);
                }
                Next::Expired(effects) => {
                    self.returned(&mut gate, effects, None);
                    drop(gate);
                    self.idle.notify_all();
                }
                Next::Idle => {
                    drop(self.wake.wait_timeout(gate, POLL));
                }
            }
        }
    }

    /// One attempt of the queued head `record`, and what it means for the
    /// queue.
    fn attempt(&self, record: &str, stop: &AtomicBool) {
        let Some(entry) = self.gate().entries.get(record).cloned() else {
            return;
        };
        let begin = || {
            let mut gate = self.gate();
            if stop.load(Ordering::SeqCst) {
                gate.waiting.stop();
                return false;
            }
            match gate.waiting.begin_at(record, self.epoch.instant()) {
                Begin::Started => true,
                // A draft past its deadline leaves before this one starts,
                // under the lock that starts it; this attempt ends unbegun.
                Begin::Overdue(late) => {
                    self.returned_overdue(&mut gate, late);
                    false
                }
                Begin::Refused => false,
            }
        };
        let ended = if entry.direct {
            self.direct(record, &entry, &begin)
        } else {
            self.queued(record, &entry, &begin)
        };
        self.conclude(record, &entry, ended);
    }

    /// What the attempt of `record`, whose draft is `entry`, means for the
    /// queue once it ended in `step`.
    fn conclude(&self, record: &str, entry: &Entry, step: Step) {
        let mut gate = self.gate();
        let now = Instant::now();
        match step {
            Step::Hold(class) => gate.waiting.hold(record, class, now),
            Step::Held(place) => {
                gate.waiting.hold(record, WaitClass::Held, now);
                gate.waiting.held_by(record, place);
            }
            Step::Gone => {}
            Step::Unrecorded(words) => {
                keep(
                    &mut gate,
                    Failed {
                        name: entry.name.clone(),
                        payload: entry.payload.clone(),
                        route: entry.route.clone(),
                        words: words.clone(),
                    },
                );
                let effects = gate.waiting.settle(record, Settled::Failed(words), now);
                self.returned(&mut gate, effects, Some((&entry.id, None)));
            }
            Step::Settled(Settled::Sent, _) => {
                gate.waiting.settle(record, Settled::Sent, now);
                drop(self.leave(&mut gate, record, (Word::Sent, String::new())));
            }
            Step::Settled(Settled::Failed(why), receipt) => {
                let receipt = receipt.unwrap_or_else(|| (Word::Refused, words_of(&why)));
                let effects = gate.waiting.settle(record, Settled::Failed(why), now);
                self.returned(&mut gate, effects, Some((&entry.id, Some(receipt))));
            }
            Step::Settled(other, _) => {
                if matches!(
                    other,
                    Settled::Unknown(_) | Settled::Uncertain | Settled::Held | Settled::Steered
                ) && let Some(entry) = gate.entries.get_mut(record)
                {
                    entry.doubt = true;
                }
                drop(gate.waiting.settle(record, other, now));
            }
        }
        drop(gate);
        self.idle.notify_all();
    }

    /// End the attempt before any input with `receipt`, the queue behind it
    /// failing with it.
    fn failed(begin: &dyn Fn() -> bool, receipt: (Word, String)) -> Step {
        if !begin() {
            return Step::Gone;
        }
        let why = if receipt.1.is_empty() {
            CHANGED.to_owned()
        } else {
            receipt.1.clone()
        };
        Step::Settled(Settled::Failed(why), Some(receipt))
    }

    /// The route and the seat the post bound, proved again before any lock.
    fn reproved(&self, entry: &Entry) -> Result<RouteFacts, (Word, String)> {
        let Some(facts) = self.proved(&entry.route) else {
            return Err((Word::Changed, String::new()));
        };
        still_bound(entry, bind(&facts)).map(|()| facts)
    }

    /// The owner admission's own check, under its lock: the displayed route
    /// proved afresh, then its very pair bound as the app binds a confirmed
    /// redirect, whose pin the delivery checks; the decision proved again
    /// beside it. One roster read serves both.
    fn owns(
        &self,
        entry: &Entry,
        turned: &Cell<Turned>,
        admitted: &mut Option<(RouteFacts, RoleRoute)>,
    ) -> Result<(), String> {
        let bound = state::current_route_pair(&self.root)
            .filter(|(now, _)| state::route_id(&self.key, now) == entry.route)
            .and_then(|(now, pair)| {
                let proof = (now.uuid.clone(), now.server.clone());
                let role = RoleRoute::bind(&self.root, &now.to, &now.dir, proof, pair)?;
                Some((now, role))
            });
        let Some((now, role)) = bound else {
            turned.set(Turned::Route);
            return Err(CHANGED.to_owned());
        };
        if let Some(decide) = &entry.decide {
            if !self.decision_stands(&now.dir, decide) {
                turned.set(Turned::Decision);
                return Err(DECISION_CHANGED.to_owned());
            }
            // The last moment before input: another client may have answered it.
            answered(&now.dir, decide, Some(&entry.id)).map_or(Ok(()), Err)?;
        }
        *admitted = Some((now, role));
        Ok(())
    }

    /// A seat ae can read: the locks and the admission taken without
    /// waiting, one read of the seat, then the carry. Anything not free
    /// before the attempt began leaves the draft waiting.
    fn queued(&self, record: &str, entry: &Entry, begin: &dyn Fn() -> bool) -> Step {
        let facts = match self.reproved(entry) {
            Ok(facts) => facts,
            Err(receipt) => return Self::failed(begin, receipt),
        };
        let console =
            crate::console::Console::bound(facts.to.clone(), facts.dir.clone(), facts.uuid.clone());
        // Only a refusal by the writer lease itself names a holder, from the
        // one read its own words use: a refused admission and a record the
        // free lease keeps from a holder that is gone name nobody.
        let (_lease, lock) = match crate::console::term::send_locks_placed(&console) {
            Ok(locks) => locks,
            Err((why, place)) => {
                return match lock_refused(&why) {
                    Ok(class) => place.map_or(Step::Hold(class), Step::Held),
                    Err(receipt) => Self::failed(begin, receipt),
                };
            }
        };
        let mut held = crate::events::Held::default();
        let turned = Cell::new(Turned::Nothing);
        let mut admitted_route = None;
        let owns = || self.owns(entry, &turned, &mut admitted_route);
        let admitted = match submit::admit_external_locked(
            &mut held, &facts.dir, &facts.to, &entry.id, owns, lock,
        ) {
            Ok(Admission::Fresh(admitted)) => admitted,
            Ok(Admission::Recorded(outcome)) => return recorded(begin, &outcome, &entry.seat),
            Err(why) if why.starts_with("cap-full:") => return Step::Hold(WaitClass::CapFull),
            Err(why) => return Self::failed(begin, admission_refusal(turned.get(), &why)),
        };
        let Some((facts, role)) = admitted_route else {
            return Self::failed(begin, (Word::Changed, String::new()));
        };
        // One read of the seat before anything is typed. A busy seat is read
        // once more, for a steer of its running turn.
        let mut steers = false;
        if let Some(class) = seat_not_ready(&facts.dir, &facts.to, &facts.to, &entry.bound) {
            let line = (role.seat(), entry.id.as_str(), entry.text.as_str());
            match (class == WaitClass::Busy)
                .then(|| seat_steer((&facts.dir, &facts.to), &facts.to, &entry.bound, line))
                .flatten()
            {
                Some(WaitClass::Steer) => steers = true,
                Some(other) => return Step::Hold(other),
                None => return Step::Hold(class),
            }
        }
        if steers {
            // The row says it will steer before any claim or input.
            self.gate().waiting.steering(record);
            if self.hooks.at(Point::Steering {
                id: entry.id.clone(),
            }) == Flow::Halt
            {
                // As at every later cut, the stopped draft pauses in memory.
                if !begin() {
                    return Step::Gone;
                }
                return halted("before its claim");
            }
        }
        if !begin() {
            return Step::Gone;
        }
        if let Some(step) = self.claimed(record, entry) {
            return step;
        }
        let launch = main_launch(&facts);
        if self.hooks.at(Point::BeforeInput {
            id: entry.id.clone(),
        }) == Flow::Halt
        {
            return halted("before its input");
        }
        let halt = Cell::new(false);
        let (mut failure, mut before) = (None, None);
        let finished = admitted.finish_with_receipt(&mut held, &entry.id, || {
            self.run(
                entry,
                (&facts, &role),
                (&launch, steers),
                &halt,
                (&mut failure, &mut before),
            )
        });
        if halt.get() {
            return input_halted(failure.as_ref());
        }
        if self.hooks.at(Point::Opened {
            id: entry.id.clone(),
        }) == Flow::Halt
        {
            return halted("after its opening");
        }
        let attempt = Attempt {
            admission: waiting::Admission::Admitted,
            row: Row::of(&finished.outcome),
            before: before.as_deref(),
            failed: failure.as_ref(),
        };
        // An unknown outcome names what its delivery said, when it said any.
        let settled = match (waiting::settle(&attempt, &entry.seat), &finished.outcome) {
            (Settled::Unknown(_), submit::Outcome::Unknown(_, said)) if !said.trim().is_empty() => {
                Settled::Unknown(said.clone())
            }
            (settled, _) => settled,
        };
        Step::Settled(settled, None)
    }

    /// A seat ae cannot read: one attended attempt, as every web send was
    /// before drafts waited, settled as a receipt.
    fn direct(&self, record: &str, entry: &Entry, begin: &dyn Fn() -> bool) -> Step {
        let facts = match self.reproved(entry) {
            Ok(facts) => facts,
            Err(receipt) => return Self::failed(begin, receipt),
        };
        let console =
            crate::console::Console::bound(facts.to.clone(), facts.dir.clone(), facts.uuid.clone());
        let _lease = match crate::console::term::lease(&console) {
            Ok(lease) => lease,
            Err(why) => return Self::failed(begin, (Word::Refused, words_of(&why))),
        };
        let mut held = crate::events::Held::default();
        let turned = Cell::new(Turned::Nothing);
        let mut admitted_route = None;
        let owns = || self.owns(entry, &turned, &mut admitted_route);
        let admitted =
            match submit::admit_external(&mut held, &facts.dir, &facts.to, &entry.id, owns) {
                Ok(Admission::Fresh(admitted)) => admitted,
                Ok(Admission::Recorded(outcome)) => {
                    if !begin() {
                        return Step::Gone;
                    }
                    return receipt_step(settled(outcome, None, ""));
                }
                Err(why) => return Self::failed(begin, admission_refusal(turned.get(), &why)),
            };
        let Some((facts, role)) = admitted_route else {
            return Self::failed(begin, (Word::Changed, String::new()));
        };
        if !begin() {
            return Step::Gone;
        }
        if let Some(step) = self.claimed(record, entry) {
            return step;
        }
        let launch = main_launch(&facts);
        if self.hooks.at(Point::BeforeInput {
            id: entry.id.clone(),
        }) == Flow::Halt
        {
            return halted("before its input");
        }
        let halt = Cell::new(false);
        let mut kept: (String, Option<Receipt>) = (String::new(), None);
        let finished = admitted.finish_with_receipt(&mut held, &entry.id, || {
            let (mut failure, mut before) = (None, None);
            kept = self.run(
                entry,
                (&facts, &role),
                (&launch, false),
                &halt,
                (&mut failure, &mut before),
            );
            kept.clone()
        });
        if halt.get() {
            return halted("after its input");
        }
        if self.hooks.at(Point::Opened {
            id: entry.id.clone(),
        }) == Flow::Halt
        {
            return halted("after its opening");
        }
        receipt_step(settled(finished.outcome, kept.1, &kept.0))
    }

    /// Write the draft's claim at its first attempt, which has begun: `None`
    /// to go on, or the step that ends the attempt.
    fn claimed(&self, record: &str, entry: &Entry) -> Option<Step> {
        if entry.claim.is_some() {
            return None;
        }
        let claim = Claim {
            payload: entry.payload.clone(),
            route: entry.route.clone(),
            id: entry.id.clone(),
            created: self.epoch.now(),
            outcome: None,
        };
        // No durable claim, no carry: the next retry is told why, once, and
        // after that it is checked and queued afresh, nonce and route included.
        if let Err(why) = self.claims.create(&entry.name, &claim) {
            return Some(Step::Unrecorded(words_of(&format!(
                "not sent: its claim could not be written: {why}"
            ))));
        }
        if let Some(held) = self.gate().entries.get_mut(record) {
            held.claim = Some(claim);
        }
        (self.hooks.at(Point::Claimed {
            id: entry.id.clone(),
        }) == Flow::Halt)
            .then(|| halted("after its claim"))
    }

    /// The tracked delivery of `entry` to the proved main seat, pinned to the
    /// seat the post bound: what it said and what it did to the input. A seat
    /// ae can read is carried as a waiting ask, one it cannot read attended;
    /// a waiting ask the worker chose to steer (`steers`) steers the seat's
    /// running turn, and stops at [`Point::ReceiptWait`] when the hooks halt.
    fn run(
        &self,
        entry: &Entry,
        (facts, role): (&RouteFacts, &RoleRoute),
        (launch, steers): (&str, bool),
        halted: &Cell<bool>,
        (failed, before): (&mut Option<tracked::Failed>, &mut Option<String>),
    ) -> (String, Option<Receipt>) {
        let sender = tracked::Sender {
            display: tracked::CONSOLE_SINK.to_owned(),
            slot: String::new(),
            session: facts.to.clone(),
        };
        let tail = [role.seat().to_owned(), entry.text.clone()];
        let mut receipt = Some(Receipt::NotDelivered);
        let mut said = Vec::new();
        let mut step = || {
            if self.hooks.at(Point::Carried {
                id: entry.id.clone(),
            }) == Flow::Halt
            {
                halted.set(true);
                return Err(io::Error::other("the listener stopped after the carry"));
            }
            Ok(())
        };
        let extra = tracked::Extra {
            relay: None,
            receipt: Some(&mut receipt),
            failed: Some(failed),
            seat: None,
            role: Some(role.pin()),
            forwarded: false,
            telegram_quote: None,
            direct: false,
            origin: Some(tracked::WEB_ORIGIN),
            before: Some(before),
        };
        let mut waited = || {
            let go = self.hooks.at(Point::ReceiptWait {
                id: entry.id.clone(),
            }) == Flow::Go;
            if !go {
                halted.set(true);
            }
            go
        };
        let receipt_wait: &mut dyn FnMut() -> bool = &mut waited;
        let steering = steers.then(|| crate::deliver::steer::Steering {
            digest: crate::install::sha256_hex(entry.text.as_bytes()),
            origin: crate::deliver::steer::Origin::Web,
            receipt_wait: Some(receipt_wait),
        });
        let carried = tracked::Carried {
            expect: Ok(Some(("main", launch))),
            after_carry: Some(&mut step),
            queued: Some(&entry.bound),
            steering,
            exact: None,
        };
        let (now, entropy) = entry.minted;
        let run = if entry.direct {
            tracked::run_attended(
                Kind::Ask,
                &facts.dir,
                &tail,
                Some(&sender),
                &facts.to,
                now,
                entropy,
                self.hooks.defer(),
                extra,
                carried,
                &mut io::sink(),
                &mut said,
            )
        } else {
            tracked::run_carried(
                Kind::Ask,
                &facts.dir,
                &tail,
                Some(&sender),
                &facts.to,
                now,
                entropy,
                crate::deliver::QUEUED_DEFER,
                extra,
                carried,
                &mut io::sink(),
                &mut said,
            )
        };
        if let Err(why) = run {
            said.extend(why.to_string().bytes());
        }
        (String::from_utf8_lossy(&said).into_owned(), receipt)
    }

    /// The draft of `record` left the queue with `receipt`: its claim
    /// settles with it, or, with no claim, the answer is kept until its
    /// nonce expires. Called under the lock, so the name leaves the queue
    /// only after its claim settled. The receipt as a claim, `None` when the
    /// draft was not here.
    fn leave(&self, gate: &mut Gate, record: &str, receipt: (Word, String)) -> Option<Claim> {
        self.leave_kept(gate, record, receipt, 0)
    }

    /// [`Sending::leave`], the answer of a draft with no claim kept at least
    /// until listener second `floor`, past its nonce's life when that ends first.
    fn leave_kept(
        &self,
        gate: &mut Gate,
        record: &str,
        (word, words): (Word, String),
        floor: u64,
    ) -> Option<Claim> {
        let entry = gate.entries.remove(record)?;
        gate.names.remove(&entry.name);
        let (word, words) = if entry.doubt {
            landed(word, words)
        } else {
            (word, words)
        };
        if word == Word::Sent {
            drop(self.claims.forget_line(&entry.name));
        }
        let outcome = Some(claim::Outcome {
            word,
            seat: entry.seat,
            to: entry.to,
            words,
        });
        if let Some(mut claim) = entry.claim {
            claim.outcome = outcome;
            // A settle that fails leaves the claim without an outcome: its
            // retry is answered "unknown", never carried.
            drop(self.claims.settle(&entry.name, &claim));
            return Some(claim);
        }
        let receipt = Claim {
            payload: entry.payload,
            route: entry.route,
            id: entry.id,
            created: self.epoch.now(),
            outcome,
        };
        let until = entry.issued_at.saturating_add(nonce::LIFE).max(floor);
        gate.retired.insert(
            entry.name,
            Retired {
                receipt: receipt.clone(),
                until,
            },
        );
        Some(receipt)
    }

    /// The drafts a failed head or an expiry gave back: each leaves the
    /// queue refused with its words. `head` names the head whose own receipt
    /// is given, or that is told once and keeps none.
    fn returned(
        &self,
        gate: &mut Gate,
        effects: Vec<Effect>,
        head: Option<(&str, Option<(Word, String)>)>,
    ) {
        let mut head = head;
        for effect in effects {
            let Effect::Return { id, why, .. } = effect else {
                continue;
            };
            let Some(record) = gate.record_of(&id) else {
                continue;
            };
            let own = head.take_if(|(head, _)| *head == id);
            match own {
                Some((_, Some(receipt))) => drop(self.leave(gate, &record, receipt)),
                Some((_, None)) => {
                    if let Some(entry) = gate.entries.remove(&record) {
                        gate.names.remove(&entry.name);
                    }
                }
                None => drop(self.leave(gate, &record, (Word::Refused, words_of(&why)))),
            }
        }
    }

    /// The drafts the queue gave back for their own deadline: each leaves
    /// alone, refused with its words. A draft with no claim keeps that answer
    /// [`EXPIRED_KEPT`] seconds from now even when its nonce ends sooner, so
    /// the page that waited for it reads it and does not read an expired id.
    fn returned_overdue(&self, gate: &mut Gate, effects: Vec<Effect>) {
        let floor = self.epoch.now().saturating_add(EXPIRED_KEPT);
        for effect in effects {
            let Effect::Return { id, why, .. } = effect else {
                continue;
            };
            let Some(record) = gate.record_of(&id) else {
                continue;
            };
            drop(self.leave_kept(gate, &record, (Word::Refused, words_of(&why)), floor));
        }
        self.idle.notify_all();
    }
}

/// The 503 of a draft the listener cannot take now: the stable [`BUSY`] as its
/// `error` and `why`, the words that name the cause.
fn busy(why: &str) -> Response {
    Response::json(
        503,
        &Value::obj([("error", Value::str(BUSY)), ("why", Value::str(why))]),
    )
}

/// Accept `entry` at the tail of its seat's queue: its record, or the
/// answer that refused it. A seat ae cannot read never waits behind another
/// draft, and every accepted draft holds a place of [`RETIRED_MAX`].
fn admit(gate: &mut Gate, entry: Entry, now: Instant) -> Result<String, Response> {
    if gate.entries.len() + gate.retired.len() >= RETIRED_MAX {
        return Err(busy(&format!(
            "{RETIRED_MAX} drafts and kept answers fill ae web, wait for room"
        )));
    }
    if entry.direct && gate.waiting.direct_allowed(&entry.key).is_err() {
        return Err(busy(&format!(
            "an earlier message to {0} waits and ae cannot read {0}, withdraw it first",
            entry.seat
        )));
    }
    let bytes = waiting::record_text(&entry.seat, &entry.text).len();
    let ticket = gate
        .waiting
        .reserve(bytes)
        .map_err(|why| busy(why.strip_prefix("not queued: ").unwrap_or(&why)))?;
    let record = gate.waiting.accept(
        ticket,
        waiting::Send {
            id: entry.id.clone(),
            key: entry.key.clone(),
            seat: entry.seat.clone(),
            text: entry.text.clone(),
            bound: entry.bound.clone(),
            claim: None,
            supersedes: Vec::new(),
        },
        now,
        wall_ms(),
        entropy(),
    );
    // A web draft has no record to save: the page holds its text.
    gate.waiting.commit(
        &record,
        Ok(RecordProof {
            record: record.clone(),
        }),
    );
    gate.names.insert(entry.name.clone(), record.clone());
    gate.entries.insert(record.clone(), entry);
    Ok(record)
}

/// The answer the queue or the kept answers give `name`: `None` when it is
/// in neither. Other text or another route is 409.
fn held(gate: &Gate, name: &str, payload: &str, route: &str) -> Option<Response> {
    if let Some(record) = gate.names.get(name) {
        let entry = gate.entries.get(record)?;
        if entry.payload != payload || entry.route != route {
            return Some(Response::refusal(409, MISMATCH));
        }
        return Some(waiting_answer(gate, record));
    }
    let retired = gate.retired.get(name)?;
    if retired.receipt.payload != payload || retired.receipt.route != route {
        return Some(Response::refusal(409, MISMATCH));
    }
    Some(answer(&retired.receipt))
}

/// The refusal of `decide` once the journal of the seat at `dir` proves a choice.
/// A journal that already holds the ask `own` proves nothing against that ask.
fn answered(dir: &Path, decide: &Decide, own: Option<&str>) -> Option<String> {
    let board = crate::deskstore::read(dir).ok()??;
    let item = (board.items.iter()).find(|item| item.id.to_string() == decide.item)?;
    let events = super::topics::journal(dir).1;
    if own.is_some_and(|own| events.iter().any(|it| it.reference.as_deref() == Some(own))) {
        return None;
    }
    let ((n, label), _, _) = super::topics::proved(dir, &board, item, &events)?;
    Some(crate::deskcheck::answered::answered_words(
        item.id, n, &label,
    ))
}

/// How the waiting draft of `record` stands: 202 with its state, its id and
/// the words its row shows.
fn waiting_answer(gate: &Gate, record: &str) -> Response {
    let Some((state, words, retry)) = stands(gate, record) else {
        return Response::json(202, &Value::obj([("state", Value::str("queued"))]));
    };
    let id = gate
        .entries
        .get(record)
        .map_or("", |entry| entry.id.as_str());
    Response::json(
        202,
        &Value::obj([
            ("state", Value::str(state)),
            ("id", Value::str(id)),
            ("words", Value::str(words)),
            ("retry", Value::Bool(retry)),
        ]),
    )
}

/// The state, the words and whether Retry is offered of the waiting draft of
/// `record`.
fn stands(gate: &Gate, record: &str) -> Option<(&'static str, String, bool)> {
    let entry = gate.entries.get(record)?;
    // Only a paused draft that may be sent again offers Retry: the page shows
    // the control from `retry`, never from the words.
    let retry = match gate.waiting.standing(&entry.id) {
        Some(Standing::Confirming) => true,
        Some(Standing::Paused(doubt)) => doubt == UNKNOWN_DOUBT,
        _ => false,
    };
    let (state, words) = match gate.waiting.standing(&entry.id) {
        Some(Standing::Sending) => ("sending", "sending…".to_owned()),
        // A steer's paste may have landed in the running turn: nothing offers
        // it again, so the words name no Retry.
        Some(Standing::Paused(tracked::PASTE_HELD)) => {
            ("paused", crate::deliver::HELD_PASTE.to_owned())
        }
        Some(Standing::Paused(STEERED_DOUBT)) => (
            "paused",
            format!(
                "paused: the message may have landed in the running turn ({STEERED_DOUBT}) — check {}; Withdraw",
                entry.seat
            ),
        ),
        // An uncertain pause has an ask row: Retry is refused, so only
        // Withdraw is named.
        Some(Standing::Paused(doubt)) => (
            "paused",
            format!(
                "paused: the message before may have landed ({doubt}) — check {}; {}",
                entry.seat,
                if retry {
                    "Withdraw or Retry"
                } else {
                    "Withdraw"
                }
            ),
        ),
        Some(Standing::Confirming) => (
            "paused",
            format!(
                "paused: the message before may have landed (unknown) — check {}; Withdraw or Retry",
                entry.seat
            ),
        ),
        _ => (
            "queued",
            gate.waiting
                .rows()
                .into_iter()
                .find(|row| row.id == entry.id)
                .map_or_else(|| "queued".to_owned(), |row| row.words),
        ),
    };
    Some((state, words, retry))
}

/// The seat the route names, bound as the helpers bind an ask to it.
fn bind(facts: &RouteFacts) -> Result<Bound, String> {
    let sender = tracked::Sender {
        display: tracked::CONSOLE_SINK.to_owned(),
        slot: String::new(),
        session: facts.to.clone(),
    };
    let tail = [facts.seat.clone(), PROOF_BODY.to_owned()];
    tracked::bind_ask(&facts.dir, &facts.to, &sender, &tail)
}

/// The main seat's launch id in `facts`: empty when it records none.
fn main_launch(facts: &RouteFacts) -> String {
    facts
        .seats
        .first()
        .map(|(_, _, launch)| launch.clone())
        .unwrap_or_default()
}

/// The listener stopped the attempt at `point`: nothing more is written, and
/// the draft pauses, never read as sent.
fn halted(point: &str) -> Step {
    Step::Settled(
        Settled::Unknown(format!("the listener stopped {point}")),
        None,
    )
}

/// The listener stopped a queued attempt after its input. A steer whose
/// Enter may have landed keeps its typed outcome, so the draft offers no
/// Retry; any other cut pauses as unknown.
fn input_halted(failed: Option<&tracked::Failed>) -> Step {
    if failed.is_some_and(|failed| failed.fault == tracked::Fault::Steered) {
        return Step::Settled(Settled::Steered, None);
    }
    halted("after its input")
}

/// An attempt whose ask row already exists: that row decides, nothing is
/// typed.
fn recorded(begin: &dyn Fn() -> bool, outcome: &submit::Outcome, seat: &str) -> Step {
    if !begin() {
        return Step::Gone;
    }
    let attempt = Attempt {
        admission: waiting::Admission::Admitted,
        row: Row::of(outcome),
        before: None,
        failed: None,
    };
    Step::Settled(waiting::settle(&attempt, seat), None)
}

/// A direct attempt's receipt as the queue takes it: a sent draft leaves
/// it, any other receipt fails it with its own words.
fn receipt_step((word, words): (Word, String)) -> Step {
    if word == Word::Sent {
        return Step::Settled(Settled::Sent, None);
    }
    Step::Settled(Settled::Failed(words.clone()), Some((word, words)))
}

/// The milliseconds of the wall clock, for the queue's record ids.
fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The first line of `said` that holds text.
fn first_line(said: &str) -> &str {
    said.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("it can no longer be proven")
}

/// The random part of a request id, as the other request minters take it.
fn entropy() -> u64 {
    use std::hash::{BuildHasher as _, RandomState};
    RandomState::new().hash_one((std::process::id(), Timestamp::now().epoch()))
}

/// Keep `failed` in place of any earlier failure of its name, dropping the
/// oldest past [`FAILED_KEPT`].
fn keep(gate: &mut Gate, failed: Failed) {
    gate.failed.retain(|kept| kept.name != failed.name);
    if gate.failed.len() >= FAILED_KEPT {
        gate.failed.pop_front();
    }
    gate.failed.push_back(failed);
}

/// The receipt of a draft an earlier attempt may have typed: anything but
/// `sent` is `unknown`, and says it was not sent again.
fn landed(word: Word, words: String) -> (Word, String) {
    match word {
        Word::Sent | Word::Unknown => (word, words),
        Word::Refused | Word::Changed => {
            let what = if words.is_empty() {
                CHANGED.to_owned()
            } else {
                words
            };
            (
                Word::Unknown,
                format!("{what}: it may have landed, not resent"),
            )
        }
    }
}

/// What a refused send lock means for a waiting draft: another holder has
/// it, so the draft waits `held`; any other refusal ends the attempt before
/// any input, with its words.
fn lock_refused(why: &crate::relay::Reason) -> Result<WaitClass, (Word, String)> {
    if why.class == ReasonClass::Held {
        Ok(WaitClass::Held)
    } else {
        Err((Word::Refused, words_of(&why.text)))
    }
}

/// Whether `now`, the seat as it stands, is still the one `entry`'s post
/// bound: the same server, tmux session, pane, slot, name and launch. A
/// route that proves the same role facts on another pane is not.
fn still_bound(entry: &Entry, now: Result<Bound, String>) -> Result<(), (Word, String)> {
    match now {
        Ok(now) if now == entry.bound => Ok(()),
        Ok(now) => Err((
            Word::Refused,
            format!(
                "{} changed while waiting ({})",
                entry.seat,
                moved(&entry.bound, &now)
            ),
        )),
        Err(why) => Err((
            Word::Refused,
            words_of(&format!(
                "{} changed while waiting ({})",
                entry.seat,
                first_line(&why)
            )),
        )),
    }
}

/// A draft refused before it was accepted: nothing was queued, kept or
/// carried, so it names no ask, seat or session.
fn refused_now(why: &str) -> Response {
    Response::json(
        200,
        &Value::obj([
            ("id", Value::Null),
            ("seat", Value::Null),
            ("to", Value::Null),
            ("outcome", Value::str(Word::Refused.word())),
            ("words", Value::str(words_of(why))),
        ]),
    )
}

/// The failure kept for `name`, told once: a definite refusal, since nothing
/// was carried without a claim. Other text or another route is 409.
fn told(gate: &mut Gate, name: &str, payload: &str, route: &str) -> Option<Response> {
    let at = gate.failed.iter().position(|failed| failed.name == name)?;
    let failed = gate.failed.get(at)?;
    if failed.payload != payload || failed.route != route {
        return Some(Response::refusal(409, MISMATCH));
    }
    let failed = gate.failed.remove(at)?;
    Some(Response::json(
        200,
        &Value::obj([
            ("id", Value::Null),
            ("seat", Value::Null),
            ("to", Value::Null),
            ("outcome", Value::str(Word::Refused.word())),
            ("words", Value::str(failed.words)),
        ]),
    ))
}

/// The answer to a claim with no outcome, or to a file that is no claim.
fn unknown(id: Option<&str>) -> Response {
    Response::json(
        200,
        &Value::obj([
            ("id", id.map_or(Value::Null, Value::str)),
            ("seat", Value::Null),
            ("to", Value::Null),
            ("outcome", Value::str(Word::Unknown.word())),
            ("words", Value::str(UNKNOWN)),
        ]),
    )
}

/// The answer a settled claim gives, the same on every retry and restart.
fn answer(claim: &Claim) -> Response {
    let Some(outcome) = &claim.outcome else {
        return unknown(Some(&claim.id));
    };
    if outcome.word == Word::Changed {
        // A moved route settles with no words; a moved decision with its own.
        let words = if outcome.words.is_empty() {
            CHANGED
        } else {
            outcome.words.as_str()
        };
        return Response::refusal(409, words);
    }
    Response::json(
        200,
        &Value::obj([
            ("id", Value::str(claim.id.as_str())),
            ("seat", Value::str(outcome.seat.as_str())),
            ("to", Value::str(outcome.to.as_str())),
            ("outcome", Value::str(outcome.word.word())),
            ("words", Value::str(outcome.words.as_str())),
        ]),
    )
}

/// The answer of `again`, the second read of `claim`, which was unsettled at
/// the first read and no longer waits here: the receipt once that same claim
/// settled, unknown with the first read's id otherwise, so a receipt never
/// answers for another claim.
fn reread(claim: &Claim, again: Lookup) -> Response {
    match again {
        Lookup::Known(again) if again.outcome.is_some() && again.id == claim.id => answer(&again),
        _ => unknown(Some(&claim.id)),
    }
}

/// What the admission lock found moved since the draft was queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turned {
    /// Nothing proved moved: a refusal is the admission's own.
    Nothing,
    /// The route no longer names the seat the draft was bound to.
    Route,
    /// The decision's item left the board or its text changed.
    Decision,
}

/// What a refused admission settles as: changed with no words when the route
/// moved under the admission lock, changed with the decision's words when the
/// board moved, so nothing is carried and the page asks for a reload; refused
/// with what the admission said otherwise.
fn admission_refusal(turned: Turned, why: &str) -> (Word, String) {
    match turned {
        Turned::Route => (Word::Changed, String::new()),
        Turned::Decision => (Word::Changed, words_of(DECISION_CHANGED)),
        Turned::Nothing => (Word::Refused, words_of(why)),
    }
}

/// A console outcome as a claim's: a confirmed send, a refusal with what the
/// delivery said, or unknown when input may have reached the seat.
fn settled(outcome: submit::Outcome, receipt: Option<Receipt>, said: &str) -> (Word, String) {
    match outcome {
        submit::Outcome::Sent(..) => (Word::Sent, String::new()),
        submit::Outcome::Uncertain(_) => (Word::Unknown, UNCERTAIN.to_owned()),
        submit::Outcome::Held(_) => (Word::Unknown, crate::deliver::HELD_PASTE.to_owned()),
        submit::Outcome::Steered(_) => (Word::Unknown, STEERED.to_owned()),
        // As the app's redirect keeps it: a typed receipt that input may
        // have reached the seat outranks the journal's abandonment.
        submit::Outcome::NotDelivered(_) if receipt == Some(Receipt::Uncertain) => {
            (Word::Unknown, UNCERTAIN.to_owned())
        }
        submit::Outcome::NotDelivered(_) => (Word::Refused, words_of(said)),
        submit::Outcome::Unknown(_, why) => match receipt {
            None | Some(Receipt::NotDelivered) => {
                let why = if said.trim().is_empty() {
                    why.as_str()
                } else {
                    said
                };
                (Word::Refused, words_of(why))
            }
            Some(Receipt::Sent | Receipt::Queued | Receipt::Held | Receipt::Uncertain) => {
                (Word::Unknown, UNKNOWN.to_owned())
            }
        },
    }
}

/// `text` as one claim line: every control character a space, runs of
/// spaces one, trimmed, at most [`WORDS_MAX`] bytes; never empty.
fn words_of(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(WORDS_MAX));
    for word in text.split(|c: char| c.is_control() || c == ' ') {
        if word.is_empty() {
            continue;
        }
        if out.len() + word.len() + 1 > WORDS_MAX {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        "nothing was delivered".to_owned()
    } else {
        out
    }
}

/// The send worker's thread body, for the server to spawn.
pub(crate) fn worker(
    sending: Arc<Sending>,
    stop: Arc<AtomicBool>,
) -> impl FnOnce() + Send + 'static {
    move || sending.work(&stop)
}

#[cfg(test)]
mod queue_tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::super::claim::{Claim, Outcome, Word};
    use super::super::clock::ManualClock;
    use super::super::nonce;
    use super::{
        BUSY, Entry, Epoch, Gate, MISMATCH, RETIRED_MAX, Retired, Sending, Sends, Step, admit,
        held, input_halted, landed, lock_refused, receipt_step, recorded, still_bound,
        waiting_answer,
    };
    use crate::console::submit;
    use crate::console::waiting::{Key, Settled};
    use crate::inventory::ServerId;
    use crate::relay::Reason;
    use crate::time::Timestamp;
    use crate::tmux::SessionIdentity;
    use crate::tracked::{Bound, ReasonClass, WaitClass};

    /// A draft for the main seat `tui` named `name`, accepted against a seat
    /// ae can read or, `direct`, one it cannot.
    pub(super) fn entry(name: &str, direct: bool) -> Entry {
        Entry {
            name: name.to_owned(),
            payload: "a".repeat(64),
            route: "b".repeat(64),
            issued_at: 1_700_000_000,
            seat: "tui".to_owned(),
            to: "sample".to_owned(),
            text: format!("words of {}", &name[..8]),
            decide: None,
            id: format!("ae-20261211T090000Z-{}", &name[..8]),
            minted: (Timestamp::now(), 1),
            bound: Bound {
                server: ServerId::Ambient,
                session: SessionIdentity {
                    id: "$1".to_owned(),
                    created: "1".to_owned(),
                },
                pane: "%1".to_owned(),
                slot: "main".to_owned(),
                name: "tui".to_owned(),
                launch: String::new(),
            },
            key: Key {
                session: "a2395b14-00f0-4776-943d-f641757fc51f".to_owned(),
                slot: "main".to_owned(),
                name: "tui".to_owned(),
            },
            direct,
            claim: None,
            doubt: false,
        }
    }

    fn name(n: usize) -> String {
        format!("{n:064x}")
    }

    /// What `admit` answered: the record, or the refusal's status and body.
    fn admitted(gate: &mut Gate, entry: Entry) -> Result<String, (u16, String)> {
        admit(gate, entry, Instant::now()).map_err(|refused| {
            (
                refused.status,
                String::from_utf8_lossy(&refused.body).into_owned(),
            )
        })
    }

    /// The 503 of a draft the listener cannot take now: the stable `error`
    /// word and `why`, the words that name the cause.
    fn busy(why: &str) -> (u16, String) {
        (503, format!(r#"{{"error":"{BUSY}","why":"{why}"}}"#))
    }

    /// After an attempt that may have typed the draft, no later receipt says
    /// it was not sent: a withdrawal, a failure or a change before a retried
    /// input all leave it `unknown`, and only `sent` stays.
    #[test]
    fn a_draft_an_earlier_attempt_may_have_typed_never_leaves_refused() {
        let landed = |word, words: &str| landed(word, words.to_owned());
        assert_eq!(
            landed(Word::Refused, "withdrawn"),
            (
                Word::Unknown,
                "withdrawn: it may have landed, not resent".to_owned()
            )
        );
        assert_eq!(
            landed(Word::Refused, "tui changed while waiting (relaunched)"),
            (
                Word::Unknown,
                "tui changed while waiting (relaunched): it may have landed, not resent".to_owned()
            )
        );
        assert_eq!(
            landed(Word::Changed, ""),
            (
                Word::Unknown,
                "the orchestrator changed, reload: it may have landed, not resent".to_owned()
            )
        );
        assert_eq!(landed(Word::Sent, ""), (Word::Sent, String::new()));
        assert_eq!(
            landed(Word::Unknown, "the listener stopped"),
            (Word::Unknown, "the listener stopped".to_owned())
        );
    }

    /// A draft id posted again with other text or another route is refused,
    /// whether its draft still waits or only its answer is kept; the same
    /// post gets its own answer, and an unknown id is left to the store.
    #[test]
    fn a_repost_with_other_text_or_another_route_is_a_mismatch() {
        let mut gate = Gate::new();
        let waiting = entry(&name(1), false);
        let (payload, route) = (waiting.payload.clone(), waiting.route.clone());
        assert!(admitted(&mut gate, waiting).is_ok());
        let receipt = Claim {
            payload: payload.clone(),
            route: route.clone(),
            id: "ae-20261211T090000Z-00000002".to_owned(),
            created: 1,
            outcome: Some(Outcome {
                word: Word::Refused,
                seat: "tui".to_owned(),
                to: "sample".to_owned(),
                words: "withdrawn".to_owned(),
            }),
        };
        gate.retired.insert(
            name(2),
            Retired {
                receipt,
                until: u64::MAX,
            },
        );
        let mismatch = (409, format!(r#"{{"error":"{MISMATCH}"}}"#));
        for n in [name(1), name(2)] {
            let answer = |payload: &str, route: &str| {
                held(&gate, &n, payload, route).map(|answer| {
                    (
                        answer.status,
                        String::from_utf8_lossy(&answer.body).into_owned(),
                    )
                })
            };
            assert_eq!(answer(&"c".repeat(64), &route), Some(mismatch.clone()));
            assert_eq!(answer(&payload, &"d".repeat(64)), Some(mismatch.clone()));
            let same = answer(&payload, &route);
            assert!(
                same.as_ref()
                    .is_some_and(|same| same.0 == 200 || same.0 == 202),
                "{same:?}"
            );
        }
        assert!(held(&gate, &name(3), &payload, &route).is_none());
    }

    /// An attempt that finds its ask row already written begins and lets that
    /// row decide, typing nothing: a verified row is sent, an unconfirmed one
    /// uncertain. A draft withdrawn or stopping before it began gets nothing.
    #[test]
    fn an_ask_row_that_already_exists_decides_a_begun_attempt() {
        let sent = submit::Outcome::Sent("ae-20261211T090000Z-00000001".to_owned(), None);
        let pasted = submit::Outcome::Uncertain("ae-20261211T090000Z-00000001".to_owned());
        assert!(matches!(
            recorded(&|| true, &sent, "tui"),
            Step::Settled(Settled::Sent, None)
        ));
        assert!(matches!(
            recorded(&|| true, &pasted, "tui"),
            Step::Settled(Settled::Uncertain, None)
        ));
        assert!(matches!(recorded(&|| false, &sent, "tui"), Step::Gone));
    }

    /// A direct attempt's receipt decides its draft: `sent` leaves the queue
    /// as sent; any other word fails the draft with its own receipt.
    #[test]
    fn a_direct_receipt_leaves_the_queue_as_its_word_says() {
        assert!(matches!(
            receipt_step((Word::Sent, String::new())),
            Step::Settled(Settled::Sent, None)
        ));
        for word in [Word::Refused, Word::Unknown, Word::Changed] {
            let Step::Settled(Settled::Failed(why), Some(receipt)) =
                receipt_step((word, "not delivered: the pane is busy".to_owned()))
            else {
                panic!("a {word:?} receipt fails the draft with itself");
            };
            assert_eq!(why, "not delivered: the pane is busy");
            assert_eq!(receipt, (word, why.clone()));
        }
    }

    /// A send lock another holder has keeps the draft waiting `held`; any
    /// other lock refusal, such as a lock file that cannot be opened, ends
    /// the attempt before any input with its words.
    #[test]
    fn only_a_held_send_lock_keeps_the_draft_waiting() {
        assert_eq!(
            lock_refused(&Reason::new(ReasonClass::Held, "the writer lease is held")),
            Ok(WaitClass::Held)
        );
        for class in [
            ReasonClass::Other,
            ReasonClass::TargetMissing,
            ReasonClass::CapFull,
        ] {
            assert_eq!(
                lock_refused(&Reason::new(
                    class,
                    "cannot open the writer lock: Is a directory"
                )),
                Err((
                    Word::Refused,
                    "cannot open the writer lock: Is a directory".to_owned()
                )),
                "{class:?}"
            );
        }
    }

    /// Every attempt goes to the very seat the post bound: the same role
    /// facts on another pane, tmux session or launch refuse the draft before
    /// any lock, naming what moved, and an unreadable seat refuses with its
    /// first line.
    #[test]
    fn a_seat_moved_to_another_pane_refuses_the_waiting_draft() {
        let draft = entry(&"d".repeat(64), false);
        assert_eq!(still_bound(&draft, Ok(draft.bound.clone())), Ok(()));
        let mut pane = draft.bound.clone();
        pane.pane = "%2".to_owned();
        assert_eq!(
            still_bound(&draft, Ok(pane)),
            Err((Word::Refused, "tui changed while waiting (pane)".to_owned()))
        );
        let mut session = draft.bound.clone();
        session.session.created = "2".to_owned();
        assert_eq!(
            still_bound(&draft, Ok(session)),
            Err((
                Word::Refused,
                "tui changed while waiting (tmux session)".to_owned()
            ))
        );
        let mut launch = draft.bound.clone();
        launch.launch = "relaunched".to_owned();
        assert_eq!(
            still_bound(&draft, Ok(launch)),
            Err((
                Word::Refused,
                "tui changed while waiting (launch)".to_owned()
            ))
        );
        assert_eq!(
            still_bound(&draft, Err("no pane %1\nmore".to_owned())),
            Err((
                Word::Refused,
                "tui changed while waiting (no pane %1)".to_owned()
            ))
        );
    }

    /// A `Sending` over a scratch root with no send worker: a draft accepted
    /// into it stays in the state the test gives it.
    fn undriven(tag: &str) -> Arc<Sending> {
        let root = std::env::temp_dir().join(format!("ae-web-{tag}-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&root));
        std::fs::create_dir_all(&root).unwrap_or_else(|error| panic!("scratch: {error}"));
        let epoch = Epoch::new(Arc::new(ManualClock::new(1_700_000_000)));
        Sending::new(Sends::live(root), [7; 32], epoch)
    }

    /// Accept one draft at the main seat, begin its carry when `carried`, and
    /// settle that carry with `settled` when one is given. Gives its record.
    fn taken(sending: &Sending, carried: bool, settled: Option<Settled>) -> String {
        let mut gate = sending.gate();
        let record = admit(&mut gate, entry(&"a".repeat(64), false), Instant::now())
            .unwrap_or_else(|refused| panic!("admit returned {}", refused.status));
        if carried {
            gate.waiting
                .begin(&record)
                .unwrap_or_else(|why| panic!("begin: {why}"));
        }
        if let Some(settled) = settled {
            drop(gate.waiting.settle(&record, settled, Instant::now()));
        }
        record
    }

    /// A draft that waits for its seat or is paused can stay for its own 30
    /// minutes: a drain with one answers false at once and never closes
    /// admission, checked on the gate itself before any `reopen`.
    #[test]
    fn a_drain_with_a_draft_that_waits_or_is_paused_leaves_admission_open() {
        let queued = undriven("drain-queued");
        taken(&queued, false, None);
        assert!(!queued.drain(Duration::ZERO));
        assert!(queued.gate().open, "a queued draft keeps admission open");

        let paused = undriven("drain-paused");
        taken(
            &paused,
            true,
            Some(Settled::Unknown("no answer".to_owned())),
        );
        assert!(!paused.drain(Duration::ZERO));
        assert!(paused.gate().open, "a paused draft keeps admission open");
    }

    /// With nothing but a carry in flight, a drain closes admission for it, and
    /// with nothing at all it closes admission and says so.
    #[test]
    fn a_drain_closes_admission_only_for_a_carry_in_flight_or_an_idle_queue() {
        let carrying = undriven("drain-carrying");
        taken(&carrying, true, None);
        assert!(!carrying.drain(Duration::ZERO), "the carry did not end");
        assert!(!carrying.gate().open, "admission is closed for the carry");
        carrying.reopen();
        assert!(carrying.gate().open);

        let idle = undriven("drain-idle");
        assert!(idle.drain(Duration::ZERO), "nothing queued or carried");
        assert!(!idle.gate().open, "admission stays closed for the exec");
    }

    /// The wait for the carry in flight ends the moment the carry pauses: a
    /// paused draft can stay, so the drain gives up at once instead of holding
    /// admission closed for the whole wait.
    #[test]
    fn a_drain_stops_waiting_when_the_carry_in_flight_pauses() {
        let sending = undriven("drain-pauses");
        let record = taken(&sending, true, None);
        let (done, answered) = std::sync::mpsc::channel();
        let draining = Arc::clone(&sending);
        let waiter = std::thread::spawn(move || {
            let _ = done.send(draining.drain(Duration::from_mins(1)));
        });
        // Admission closes before the wait begins, and the lock is free once
        // the waiter waits: the carry may now end.
        for _ in 0..1000 {
            if !sending.gate().open {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut gate = sending.gate();
        assert!(!gate.open, "the drain closed admission for the carry");
        drop(gate.waiting.settle(
            &record,
            Settled::Unknown("no answer".to_owned()),
            Instant::now(),
        ));
        drop(gate);
        sending.idle.notify_all();
        assert_eq!(
            answered.recv_timeout(Duration::from_secs(10)),
            Ok(false),
            "the drain answered at once that a paused draft stays"
        );
        waiter.join().unwrap_or_else(|_| panic!("drain thread"));
    }

    /// While a retry waits for its confirmation, asking again repeats the same
    /// warning; Confirm then queues the draft again with its id, once.
    #[test]
    fn asking_again_while_a_retry_waits_for_confirmation_repeats_the_warning() {
        let root = std::env::temp_dir().join(format!("ae-web-retry-ask-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&root));
        std::fs::create_dir_all(&root).unwrap_or_else(|error| panic!("scratch: {error}"));
        let epoch = Epoch::new(Arc::new(ManualClock::new(1_700_000_000)));
        let sending = Sending::new(Sends::live(root.clone()), [7; 32], epoch);
        let nonce = "a".repeat(nonce::LEN);
        let draft = entry(&nonce::claim_name(&nonce), false);
        let id = draft.id.clone();
        {
            let mut gate = sending.gate();
            let record = admit(&mut gate, draft, Instant::now())
                .unwrap_or_else(|refused| panic!("admit returned {}", refused.status));
            gate.waiting
                .begin(&record)
                .unwrap_or_else(|why| panic!("begin: {why}"));
            drop(gate.waiting.settle(
                &record,
                Settled::Unknown("no answer".to_owned()),
                Instant::now(),
            ));
        }
        let step = |step: &str| {
            let body = format!(r#"{{"nonce":"{nonce}","step":"{step}"}}"#);
            let answer = sending.retry(body.as_bytes());
            (
                answer.status,
                String::from_utf8_lossy(&answer.body).into_owned(),
            )
        };
        let first = step("ask");
        assert_eq!(first.0, 200, "{first:?}");
        assert!(
            first.1.contains(r#""state":"confirm""#) && first.1.contains(&id),
            "{first:?}"
        );
        assert_eq!(step("ask"), first, "a second ask repeats the warning");
        let confirmed = step("confirm");
        assert_eq!(confirmed.0, 202, "{confirmed:?}");
        assert!(confirmed.1.contains(&id), "{confirmed:?}");
        assert_eq!(step("confirm").0, 409, "a confirmation is answered once");
        drop(std::fs::remove_dir_all(&root));
    }

    /// A draft whose busy steer may have landed is named as steered, offers
    /// no Retry, and refuses every retry step with the words that send the
    /// human to the orchestrator.
    #[test]
    fn a_steered_draft_offers_no_retry_and_refuses_every_retry_step() {
        let root = std::env::temp_dir().join(format!("ae-web-steered-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&root));
        std::fs::create_dir_all(&root).unwrap_or_else(|error| panic!("scratch: {error}"));
        let epoch = Epoch::new(Arc::new(ManualClock::new(1_700_000_000)));
        let sending = Sending::new(Sends::live(root.clone()), [7; 32], epoch);
        let nonce = "b".repeat(nonce::LEN);
        let draft = entry(&nonce::claim_name(&nonce), false);
        let record = {
            let mut gate = sending.gate();
            let record = admit(&mut gate, draft, Instant::now())
                .unwrap_or_else(|refused| panic!("admit returned {}", refused.status));
            gate.waiting.steering(&record);
            let words = String::from_utf8_lossy(&waiting_answer(&gate, &record).body).into_owned();
            assert!(words.contains(r#""retry":false"#), "{words}");
            assert!(
                words.contains("waiting: busy — will steer the running turn"),
                "{words}"
            );
            gate.waiting
                .begin(&record)
                .unwrap_or_else(|why| panic!("begin: {why}"));
            drop(
                gate.waiting
                    .settle(&record, Settled::Steered, Instant::now()),
            );
            record
        };
        let paused =
            String::from_utf8_lossy(&waiting_answer(&sending.gate(), &record).body).into_owned();
        assert!(
            paused.contains(r#""state":"paused""#)
                && paused.contains("may have landed in the running turn (steered)")
                && !paused.contains("Retry")
                && paused.contains(r#""retry":false"#),
            "{paused}"
        );
        for step in ["ask", "confirm", "keep"] {
            let body = format!(r#"{{"nonce":"{nonce}","step":"{step}"}}"#);
            let answer = sending.retry(body.as_bytes());
            let text = String::from_utf8_lossy(&answer.body).into_owned();
            assert_eq!(answer.status, 409, "{step}: {text}");
            assert!(text.contains("check the orchestrator"), "{step}: {text}");
        }
        drop(std::fs::remove_dir_all(&root));
    }

    /// An ordinary paused draft offers Retry by name, and a steered one never.
    #[test]
    fn only_a_paused_draft_that_may_be_sent_again_offers_retry() {
        let sending = undriven("retry-offer");
        let unknown = taken(&sending, true, Some(Settled::Unknown("no answer".into())));
        let gate = sending.gate();
        let body = String::from_utf8_lossy(&waiting_answer(&gate, &unknown).body).into_owned();
        assert!(
            body.contains(r#""state":"paused""#)
                && body.contains("Withdraw or Retry")
                && body.contains(r#""retry":true"#),
            "{body}"
        );
        drop(gate);
        let uncertain = undriven("retry-uncertain");
        let record = taken(&uncertain, true, Some(Settled::Uncertain));
        let gate = uncertain.gate();
        let body = String::from_utf8_lossy(&waiting_answer(&gate, &record).body).into_owned();
        assert!(
            body.contains(r#""state":"paused""#)
                && body.contains("(uncertain)")
                && !body.contains("Retry")
                && body.contains(r#""retry":false"#),
            "{body}"
        );
        drop(gate);
        let steered = undriven("retry-steered");
        let record = taken(&steered, true, Some(Settled::Steered));
        let gate = steered.gate();
        let body = String::from_utf8_lossy(&waiting_answer(&gate, &record).body).into_owned();
        assert!(
            body.contains(r#""state":"paused""#) && body.contains(r#""retry":false"#),
            "{body}"
        );
    }

    /// A queued steer the listener stopped after its Enter keeps its typed
    /// outcome; every other cut after the input pauses as unknown.
    #[test]
    fn a_steer_stopped_after_its_input_stays_steered() {
        let failed = |fault| crate::tracked::Failed {
            fault,
            said: String::new(),
            wait: None,
            refused: None,
        };
        let steered = failed(crate::tracked::Fault::Steered);
        assert!(matches!(
            input_halted(Some(&steered)),
            Step::Settled(Settled::Steered, None)
        ));
        let reached = failed(crate::tracked::Fault::Reached);
        for step in [input_halted(None), input_halted(Some(&reached))] {
            assert!(
                matches!(
                    &step,
                    Step::Settled(Settled::Unknown(why), None)
                        if why == "the listener stopped after its input"
                ),
                "a cut that is no steer pauses as unknown"
            );
        }
    }

    /// A seat ae cannot read gets one attempt and never waits, so a draft to
    /// it never passes or joins a draft that waits for the same seat: it is
    /// busy until that queue is empty, as a direct line in the chat is.
    #[test]
    fn a_seat_ae_cannot_read_never_waits_behind_a_draft() {
        let mut gate = Gate::new();
        assert!(admitted(&mut gate, entry(&name(1), false)).is_ok());
        assert_eq!(
            admitted(&mut gate, entry(&name(2), true)),
            Err(busy(
                "an earlier message to tui waits and ae cannot read tui, withdraw it first"
            ))
        );
        assert!(
            !gate.names.contains_key(&name(2)),
            "a refused draft holds no place"
        );
        // A draft to a seat ae can read still waits behind it.
        assert!(admitted(&mut gate, entry(&name(3), false)).is_ok());

        let mut empty = Gate::new();
        assert!(
            admitted(&mut empty, entry(&name(4), true)).is_ok(),
            "an empty queue takes a draft to a seat ae cannot read"
        );
        assert_eq!(
            admitted(&mut empty, entry(&name(5), true)),
            Err(busy(
                "an earlier message to tui waits and ae cannot read tui, withdraw it first"
            )),
            "and it is the only one"
        );
    }

    /// A draft past a cap of the queue is busy, and its 503 names that cap in
    /// the words the queue gives it, without the console's `not queued:`.
    #[test]
    fn a_draft_past_a_cap_of_the_queue_names_that_cap() {
        let mut full = Gate::new();
        for n in 0..50 {
            assert!(admitted(&mut full, entry(&name(n), false)).is_ok(), "{n}");
        }
        assert_eq!(
            admitted(&mut full, entry(&name(50), false)),
            Err(busy("50 messages wait"))
        );

        let mut heavy = Gate::new();
        for n in 0..16 {
            let mut big = entry(&name(n), false);
            big.text = "x".repeat(65_000);
            assert!(admitted(&mut heavy, big).is_ok(), "{n}");
        }
        let mut over = entry(&name(16), false);
        over.text = "x".repeat(65_000);
        assert_eq!(
            admitted(&mut heavy, over),
            Err(busy("1 MiB of messages wait"))
        );

        let mut long = entry(&name(1), false);
        long.text = "x".repeat(70_000);
        assert_eq!(
            admitted(&mut Gate::new(), long),
            Err(busy("the line is over 64 KiB"))
        );

        let mut quitting = Gate::new();
        quitting.waiting.stop();
        assert_eq!(
            admitted(&mut quitting, entry(&name(1), false)),
            Err(busy("ae is quitting"))
        );
    }

    /// Every waiting draft and every answer kept for one that left holds a
    /// place of [`RETIRED_MAX`]: the draft past it is busy, nothing kept is
    /// dropped to make room, and a kept answer leaves only once its nonce
    /// expired.
    #[test]
    fn waiting_and_kept_drafts_together_stay_within_the_bound() {
        let mut gate = Gate::new();
        let kept = |until| Retired {
            receipt: Claim {
                payload: "a".repeat(64),
                route: "b".repeat(64),
                id: "ae-20261211T090000Z-00000000".to_owned(),
                created: 1,
                outcome: Some(Outcome {
                    word: Word::Refused,
                    seat: "tui".to_owned(),
                    to: "sample".to_owned(),
                    words: "withdrawn".to_owned(),
                }),
            },
            until,
        };
        for n in 0..RETIRED_MAX - 2 {
            gate.retired.insert(name(1000 + n), kept(u64::MAX));
        }
        gate.retired.insert(name(1), kept(100));
        assert!(admitted(&mut gate, entry(&name(2), false)).is_ok());
        assert_eq!(gate.entries.len() + gate.retired.len(), RETIRED_MAX);
        assert_eq!(
            admitted(&mut gate, entry(&name(3), false)),
            Err(busy(
                "512 drafts and kept answers fill ae web, wait for room"
            ))
        );
        assert_eq!(
            gate.retired.len(),
            RETIRED_MAX - 1,
            "nothing kept was dropped"
        );

        gate.prune(100);
        assert!(
            gate.retired.contains_key(&name(1)),
            "kept through the last second of its nonce"
        );
        assert_eq!(
            admitted(&mut gate, entry(&name(3), false)),
            Err(busy(
                "512 drafts and kept answers fill ae web, wait for room"
            ))
        );
        gate.prune(101);
        assert!(!gate.retired.contains_key(&name(1)));
        assert!(
            admitted(&mut gate, entry(&name(3), false)).is_ok(),
            "an expired answer makes room"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, PoisonError};
    use std::time::{Duration, Instant};

    use super::super::claim::{KEEP, Outcome, Word};
    use super::super::clock::{Clock, ManualClock};
    use super::queue_tests::entry;
    use super::{
        Claim, Draft, Epoch, FAILED_KEPT, Failed, Gate, Hooks, Lookup, POLL, Receipt, Sending,
        Sends, Turned, admission_refusal, admit, draft_shape, keep, reread, settled, told,
        words_of, worker,
    };

    #[test]
    fn a_draft_is_exactly_three_strings_with_text_and_a_route() {
        let route = "a".repeat(64);
        let good = format!(r#"{{"text":"hi","route":"{route}","nonce":"n"}}"#);
        assert!(Draft::parse(good.as_bytes()).is_some());
        for bad in [
            format!(r#"{{"text":"","route":"{route}","nonce":"n"}}"#),
            format!(
                r#"{{"text":"hi","route":"{}","nonce":"n"}}"#,
                "A".repeat(64)
            ),
            format!(r#"{{"text":"hi","route":"{route}"}}"#),
            format!(r#"{{"text":"hi","route":"{route}","nonce":"n","more":"x"}}"#),
            format!(r#"{{"text":"hi","text":"hi","route":"{route}","nonce":"n"}}"#),
            format!(r#"{{"text":1,"route":"{route}","nonce":"n"}}"#),
        ] {
            assert!(Draft::parse(bad.as_bytes()).is_none(), "{bad}");
        }
    }

    /// The fuzz target reads a body as its text and, for a decision, its item
    /// and bind; a body that is no draft has no shape.
    #[test]
    fn the_fuzz_shape_of_a_draft_is_its_text_and_decision() {
        let route = "a".repeat(64);
        let bind = "b".repeat(64);
        let plain = format!(r#"{{"text":"hi","route":"{route}","nonce":"n"}}"#);
        assert_eq!(draft_shape(plain.as_bytes()), Some(("hi".to_owned(), None)));
        let answer = format!(
            r#"{{"text":"D67 1","route":"{route}","nonce":"n","decide":{{"item":"D67","bind":"{bind}"}}}}"#
        );
        assert_eq!(
            draft_shape(answer.as_bytes()),
            Some(("D67 1".to_owned(), Some(("D67".to_owned(), bind.clone()))))
        );
        assert_eq!(draft_shape(b"{}"), None);
    }

    /// A draft that names a decision: exactly `item` and `bind` beside the
    /// three strings, the text the item, one space and an answer of 1 to 120
    /// scalar values that is its own trim and holds no control, line or
    /// paragraph break.
    #[test]
    fn a_decision_draft_is_the_item_one_space_and_a_bounded_answer() {
        let route = "a".repeat(64);
        let bind = "b".repeat(64);
        let body = |text: &str, decide: &str| {
            format!(
                r#"{{"text":{},"route":"{route}","nonce":"n","decide":{decide}}}"#,
                crate::json::Value::str(text).render()
            )
        };
        let named = |item: &str, bind: &str| format!(r#"{{"item":"{item}","bind":"{bind}"}}"#);
        let good = named("D67", &bind);
        let parsed = Draft::parse(body("D67 1", &good).as_bytes());
        assert_eq!(
            parsed.and_then(|draft| draft.decide),
            Some(super::Decide {
                item: "D67".to_owned(),
                bind: bind.clone()
            })
        );
        let edge = "\u{1f9ed}".repeat(super::ANSWER_MAX);
        for text in [
            format!("D67 {edge}"),
            "D67 \u{feff}one\u{feff}".to_owned(),
            "D67 one\u{a0}two".to_owned(),
            "D67 a | #b".to_owned(),
        ] {
            assert!(
                Draft::parse(body(&text, &good).as_bytes()).is_some(),
                "{text:?}"
            );
        }
        let long = "\u{1f9ed}".repeat(super::ANSWER_MAX + 1);
        for text in [
            format!("D67 {long}"),
            "D67 ".to_owned(),
            "D67".to_owned(),
            "D67  1".to_owned(),
            "D67 1 ".to_owned(),
            "D67 \u{3000}1".to_owned(),
            " D67 1".to_owned(),
            "D68 1".to_owned(),
            "D670 1".to_owned(),
            "D67 one\ntwo".to_owned(),
            "D67 one\u{1}two".to_owned(),
            "D67 one\u{7f}two".to_owned(),
            "D67 one\u{85}two".to_owned(),
            "D67 one\u{2028}two".to_owned(),
            "D67 one\u{2029}two".to_owned(),
        ] {
            assert!(
                Draft::parse(body(&text, &good).as_bytes()).is_none(),
                "{text:?}"
            );
        }
        for decide in [
            named("D067", &bind),
            named("C1", &bind),
            named("D100", &bind),
            named("d67", &bind),
            named("D67", &"B".repeat(64)),
            named("D67", &"b".repeat(63)),
            r#"{"item":"D67"}"#.to_owned(),
            format!(r#"{{"item":"D67","bind":"{bind}","more":"x"}}"#),
            format!(r#"{{"item":"D67","item":"D67","bind":"{bind}"}}"#),
            r#"{"item":"D67","bind":1}"#.to_owned(),
            "null".to_owned(),
            r#""D67""#.to_owned(),
            "[]".to_owned(),
        ] {
            assert!(
                Draft::parse(body("D67 1", &decide).as_bytes()).is_none(),
                "{decide}"
            );
        }
        let twice = format!(
            r#"{{"text":"D67 1","route":"{route}","nonce":"n","decide":{good},"decide":{good}}}"#
        );
        assert!(Draft::parse(twice.as_bytes()).is_none());
    }

    #[test]
    fn refusal_words_become_one_bounded_line() {
        assert_eq!(words_of("  a\tb\n\nc  "), "a b c");
        assert_eq!(words_of("\n"), "nothing was delivered");
        assert!(words_of(&"x ".repeat(4000)).len() <= super::WORDS_MAX);
    }

    #[test]
    fn words_fill_the_cap_exactly_and_never_split_a_word() {
        let full = format!("{} {}", "a".repeat(511), "b".repeat(512));
        assert_eq!(full.len(), super::WORDS_MAX);
        assert_eq!(words_of(&full), full, "a line of exactly the cap is whole");
        let over = format!("{} {}", "a".repeat(512), "b".repeat(512));
        assert_eq!(
            words_of(&over),
            "a".repeat(512),
            "the word that would pass the cap is dropped whole"
        );
    }

    struct NoCut;

    impl Hooks for NoCut {}

    /// A scratch directory this test created itself, so its cleanup removes
    /// nothing it did not make.
    fn scratch(tag: &str) -> std::path::PathBuf {
        let base = std::env::temp_dir();
        for at in 0..64 {
            let root = base.join(format!("ae-web-{tag}-{}-{at}", std::process::id()));
            if std::fs::create_dir(&root).is_ok() {
                return root;
            }
        }
        panic!("no unused scratch directory under {}", base.display());
    }

    /// The worker keeps why it could not write a claim. `post` tells that
    /// refusal to a retry only after the store answers no claim for the name
    /// and the nonce and the route still pass; this test reaches the store
    /// step and the gate directly, not the nonce and route checks.
    #[test]
    fn a_claim_the_worker_cannot_write_leaves_its_refusal_for_a_retry_past_the_store() {
        let root = scratch("unrecorded");
        // `web` is a file, so the claim directory cannot be made.
        std::fs::write(root.join("web"), b"").unwrap_or_else(|error| panic!("web: {error}"));
        let sends = Sends {
            root: root.clone(),
            hooks: Arc::new(NoCut),
        };
        let epoch = Epoch::new(Arc::new(ManualClock::new(1_700_000_000)));
        let sending = Sending::new(sends, [7; 32], epoch);
        let draft = entry(&"c".repeat(64), false);
        let record = {
            let mut gate = sending.gate();
            let record = admit(&mut gate, draft.clone(), Instant::now())
                .unwrap_or_else(|refused| panic!("admit returned {}", refused.status));
            gate.waiting
                .begin(&record)
                .unwrap_or_else(|why| panic!("begin: {why}"));
            record
        };
        let step = sending
            .claimed(&record, &draft)
            .unwrap_or_else(|| panic!("writing a claim into a file succeeded"));
        sending.conclude(&record, &draft, step);
        // The store is readable again and holds no claim under the name.
        std::fs::remove_file(root.join("web")).unwrap_or_else(|error| panic!("web: {error}"));
        let stored = sending
            .known(&draft.name, &draft.payload, &draft.route)
            .map(|answer| answer.status);
        let answer = told(
            &mut sending.gate(),
            &draft.name,
            &draft.payload,
            &draft.route,
        )
        .map(|answer| {
            (
                answer.status,
                String::from_utf8_lossy(&answer.body).into_owned(),
            )
        });
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(stored, None, "no claim was written");
        let (status, body) = answer.unwrap_or_else(|| panic!("the next retry is told nothing"));
        assert_eq!(status, 200);
        assert!(
            body.starts_with(
                r#"{"id":null,"seat":null,"to":null,"outcome":"refused","words":"not sent: its claim could not be written: "#
            ),
            "{body}"
        );
    }

    fn failed(name: &str) -> Failed {
        Failed {
            name: name.to_owned(),
            payload: "p".to_owned(),
            route: "r".to_owned(),
            words: format!("not sent: {name}"),
        }
    }

    #[test]
    fn an_unwritten_claim_is_told_once_and_the_kept_failures_are_bounded() {
        let mut gate = Gate::new();
        for at in 0..=FAILED_KEPT {
            keep(&mut gate, failed(&at.to_string()));
        }
        keep(&mut gate, failed("3"));
        assert_eq!(gate.failed.len(), FAILED_KEPT, "the oldest is dropped");
        assert!(
            told(&mut gate, "0", "p", "r").is_none(),
            "the oldest is gone"
        );
        let mismatch = told(&mut gate, "3", "other", "r").map(|answer| answer.status);
        assert_eq!(mismatch, Some(409), "other text is a mismatch");
        let answer = told(&mut gate, "3", "p", "r").map(|answer| answer.body);
        let body = answer.as_deref().map(String::from_utf8_lossy);
        assert_eq!(
            body.as_deref(),
            Some(r#"{"id":null,"seat":null,"to":null,"outcome":"refused","words":"not sent: 3"}"#),
            "a definite refusal with the kept words"
        );
        assert!(told(&mut gate, "3", "p", "r").is_none(), "told only once");
        assert_eq!(gate.failed.len(), FAILED_KEPT - 1);
    }

    /// The worker prunes the claim store when it starts and then once an hour
    /// of listener time, never sooner: a claim that expires one second after
    /// the first prune is kept at 59:59 and gone at 60:00.
    #[test]
    fn the_worker_prunes_the_claim_store_once_an_hour_of_listener_time() {
        const START: u64 = 1_700_000_000;
        let root = scratch("prune");
        let (read, reads) = mpsc::channel();
        let clock = Arc::new(Reads {
            clock: ManualClock::new(1_700_000_000),
            read,
        });
        let sends = Sends {
            root: root.clone(),
            hooks: Arc::new(NoCut),
        };
        let sending = Sending::new(sends, [7; 32], Epoch::new(clock.clone()));
        // Its age at START is exactly KEEP, so only a later prune removes it.
        let expiring = "e".repeat(64);
        let expired = "d".repeat(64);
        let create = |name, created| {
            sending.claims.create(
                name,
                &Claim {
                    payload: "a".repeat(64),
                    route: "b".repeat(64),
                    id: "ae-20261122T200000Z-0000000a".to_owned(),
                    created,
                    outcome: None,
                },
            )
        };
        let made = create(&expiring, START - KEEP);
        let older = create(&expired, START - KEEP - 1);
        let _ = reads.try_iter().count();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn(worker(Arc::clone(&sending), Arc::clone(&stop)));
        let started = read_poll(&reads, clock.clock.now());
        let at_start = sending.claims.lookup(&expired);
        clock.clock.advance(Duration::from_secs(3599));
        let early = read_poll(&reads, clock.clock.now());
        let at_hour_less_a_second = sending.claims.lookup(&expiring);
        clock.clock.advance(Duration::from_secs(1));
        let late = read_poll(&reads, clock.clock.now());
        let at_hour = sending.claims.lookup(&expiring);
        stop.store(true, Ordering::SeqCst);
        let joined = thread.join().is_ok();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(made.map_err(|error| error.kind()), Ok(()));
        assert_eq!(older.map_err(|error| error.kind()), Ok(()));
        assert!(
            started && early && late && joined,
            "the worker polled at each fixture time and stopped"
        );
        assert_eq!(at_start, Lookup::Absent, "the worker prunes at startup");
        assert!(
            matches!(at_hour_less_a_second, Lookup::Known(_)),
            "no prune before the hour: {at_hour_less_a_second:?}"
        );
        assert_eq!(at_hour, Lookup::Absent, "the prune at the hour removes it");
    }

    /// A manual clock that says so each time its monotonic now is read.
    struct Reads {
        clock: ManualClock,
        read: Sender<Instant>,
    }

    impl Clock for Reads {
        fn now(&self) -> Instant {
            let now = self.clock.now();
            let _ = self.read.send(now);
            now
        }

        fn epoch(&self) -> i64 {
            self.clock.epoch()
        }
    }

    /// Two reads per idle turn bracket the prune check. Three readings at
    /// the new time prove a full unblocked check at that time even when the
    /// advance falls between the two reads of an older turn.
    fn read_poll(reads: &Receiver<Instant>, at: Instant) -> bool {
        let deadline = Instant::now() + POLL * 20;
        let mut seen = 0;
        while let Ok(now) = reads.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            if now >= at {
                seen += 1;
                if seen == 3 {
                    return true;
                }
            }
        }
        false
    }

    /// The worker waits for jobs until it is stopped: a job handed to it after
    /// a poll that timed out with no job is still carried.
    #[test]
    fn the_worker_takes_a_job_after_an_idle_poll() {
        let root = scratch("idle");
        let sends = Sends {
            root: root.clone(),
            hooks: Arc::new(NoCut),
        };
        let (read, reads) = mpsc::channel();
        let clock = Arc::new(Reads {
            clock: ManualClock::new(1_700_000_000),
            read,
        });
        let sending = Sending::new(sends, [7; 32], Epoch::new(clock.clone()));
        // Discard the epoch setup read. Three reads from the idle worker
        // witness a poll that timed out before we submit the draft.
        let _ = reads.try_iter().count();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn(worker(Arc::clone(&sending), Arc::clone(&stop)));
        let idled = read_poll(&reads, clock.clock.now());
        let draft = entry(&"c".repeat(64), false);
        let accepted = admit(&mut sending.gate(), draft.clone(), Instant::now()).is_ok();
        sending.wake.notify_all();
        // The scratch has no route. Attempting the draft retires it as
        // changed with its own id, without needing a tmux pane for this test.
        let taken_after_idle = std::iter::from_fn(|| reads.recv_timeout(POLL * 10).ok())
            .take(20)
            .any(|_| {
                let gate = sending.gate.lock().unwrap_or_else(PoisonError::into_inner);
                gate.retired.get(&draft.name).is_some_and(|retired| {
                    retired.receipt.id == draft.id
                        && retired
                            .receipt
                            .outcome
                            .as_ref()
                            .is_some_and(|outcome| outcome.word == Word::Changed)
                })
            });
        stop.store(true, Ordering::SeqCst);
        let joined = thread.join().is_ok();
        let _ = std::fs::remove_dir_all(&root);
        assert!(idled, "the worker polled once with no job and went on");
        assert!(accepted, "the test draft was accepted after the idle poll");
        assert!(
            taken_after_idle,
            "the worker attempted the draft handed after an idle poll"
        );
        assert!(joined, "the worker ends once it is stopped");
    }

    /// Hooks that do not say otherwise defer a busy seat after the helpers'
    /// default; the listener's test hooks rely on it. A contract pin.
    #[test]
    fn hooks_that_do_not_say_otherwise_defer_like_the_helpers() {
        assert_eq!(NoCut.defer(), crate::deliver::DEFAULT_DEFER);
    }

    /// The production sends defer a busy seat after the command line's own
    /// setting, and after the helpers' default without one.
    #[test]
    fn the_live_sends_defer_after_the_command_lines_setting() {
        let root = std::path::PathBuf::from("unused");
        let set = Duration::from_secs(7);
        assert_eq!(Sends::live_with(root.clone(), set).hooks.defer(), set);
        assert_eq!(
            Sends::live(root).hooks.defer(),
            crate::deliver::DEFAULT_DEFER
        );
    }

    /// The second read of a claim that was unsettled and is no longer
    /// pending: the receipt once that same claim settled, unknown with the
    /// first read's id for anything else, so a receipt never answers for
    /// another claim.
    #[test]
    fn a_second_read_answers_only_the_same_claim_settled() {
        const FIRST: &str = "ae-20261122T200000Z-0000000a";
        const OTHER: &str = "ae-20261122T200001Z-0000000b";
        let claim = |id: &str, word: Option<Word>| Claim {
            payload: "a".repeat(64),
            route: "b".repeat(64),
            id: id.to_owned(),
            created: 1,
            outcome: word.map(|word| Outcome {
                word,
                seat: "tui".to_owned(),
                to: "sample".to_owned(),
                words: String::new(),
            }),
        };
        let unknown_first = format!(
            r#"{{"id":"{FIRST}","seat":null,"to":null,"outcome":"unknown","words":"unknown: may have landed, not resent"}}"#
        );
        let cases = [
            (
                "the same claim settled",
                Lookup::Known(claim(FIRST, Some(Word::Sent))),
                format!(
                    r#"{{"id":"{FIRST}","seat":"tui","to":"sample","outcome":"sent","words":""}}"#
                ),
            ),
            (
                "another claim settled",
                Lookup::Known(claim(OTHER, Some(Word::Sent))),
                unknown_first.clone(),
            ),
            (
                "another claim unsettled",
                Lookup::Known(claim(OTHER, None)),
                unknown_first.clone(),
            ),
            (
                "the same claim unsettled",
                Lookup::Known(claim(FIRST, None)),
                unknown_first.clone(),
            ),
            ("no claim", Lookup::Absent, unknown_first.clone()),
            ("no readable claim", Lookup::Unreadable, unknown_first),
        ];
        let first = claim(FIRST, None);
        for (case, again, body) in cases {
            let answer = reread(&first, again);
            assert_eq!(
                (
                    answer.status,
                    String::from_utf8_lossy(&answer.body).into_owned()
                ),
                (200, body),
                "{case}"
            );
        }
    }

    /// A journal that gave the ask up is refused with what the delivery said,
    /// unless the delivery's own receipt says input may have reached the seat:
    /// that outranks the abandonment and settles as uncertain, never resent.
    #[test]
    fn an_uncertain_receipt_outranks_an_abandoned_delivery() {
        let abandoned = || super::submit::Outcome::NotDelivered("gave up".to_owned());
        assert_eq!(
            settled(abandoned(), Some(Receipt::Uncertain), "said"),
            (
                Word::Unknown,
                "uncertain: pasted, its submit not confirmed; not resent".to_owned()
            )
        );
        for receipt in [None, Some(Receipt::NotDelivered), Some(Receipt::Sent)] {
            assert_eq!(
                settled(abandoned(), receipt, "the seat is gone"),
                (Word::Refused, "the seat is gone".to_owned()),
                "{receipt:?}"
            );
        }
    }

    /// A refused admission: a route that moved under the admission lock answers
    /// changed with no words, a board that moved answers changed with the
    /// decision's words, so nothing is carried and the page asks for a reload;
    /// any other refusal answers refused with the admission's words.
    #[test]
    fn a_route_that_moved_under_the_admission_lock_answers_changed() {
        assert_eq!(
            admission_refusal(Turned::Route, "the orchestrator changed, reload"),
            (Word::Changed, String::new())
        );
        assert_eq!(
            admission_refusal(Turned::Decision, super::DECISION_CHANGED),
            (Word::Changed, super::DECISION_CHANGED.to_owned())
        );
        assert_eq!(
            admission_refusal(Turned::Nothing, "five asks are open: answer one first"),
            (
                Word::Refused,
                "five asks are open: answer one first".to_owned()
            )
        );
    }
}
