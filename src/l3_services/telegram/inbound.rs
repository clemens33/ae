//! The inbound half: one `getUpdates` long poll, routed, then checkpointed.

use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::claim::{self, Claim};
use super::routing::{self, Inbound, Route, RunningSession, Target, World};
use super::{
    Api, ApiFailure, NotRegular, POLL_CONFLICT_FILE, SendFailure, append_private, backoff_delay,
    blocked, clear_other_poller, durable_write, read_regular_file,
};
use crate::json::Value;
use crate::time::Timestamp;

/// The machine-global directory the bridge keeps its state in, under `AE_HOME`.
pub const STATE_DIR: &str = "telegram";

/// The file the durable update offset lives in.
pub const OFFSET_FILE: &str = "tg_offset";

/// The file messages older than the cutoff are kept in, never read back.
pub const STALE_FILE: &str = "stale-inbound.jsonl";

/// How many updates one poll may ask for.
const UPDATES_LIMIT: u32 = 10;

/// How many updates the look past an owed one may ask for.
const LOOK_AHEAD_LIMIT: u32 = 100;

/// How old a restart order may be and still act, in seconds.
const ORDER_MAX_AGE_SECS: i64 = 600;

/// The tunables of one inbound loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Knobs {
    /// Updates per poll.
    pub limit: u32,
    /// How long Telegram may hold the connection before answering empty.
    pub long_poll: Duration,
    /// How many times a TRANSIENT refusal is retried before the give-up.
    pub retry_max: u32,
    /// The bound for a HARD refusal — a target whose pane is provably gone.
    pub hard_retry_max: u32,
    /// The cutoff, epoch seconds: a message sent before it is kept, not acted
    /// on. `i64::MIN` acts on every message.
    pub stale_before: i64,
}

impl Default for Knobs {
    fn default() -> Self {
        Self {
            limit: UPDATES_LIMIT,
            long_poll: Duration::from_secs(10),
            retry_max: crate::watchdog::SweepKnobs::default().retry_max,
            hard_retry_max: 2,
            stale_before: i64::MIN,
        }
    }
}

// ─── the durable offset ──────────────────────────────────────────────────

/// Why the update offset could not be read or written.
#[derive(Debug)]
#[non_exhaustive]
pub enum OffsetError {
    /// The file exists and is not an offset.
    Unrecognised,
    /// The path is not a regular file.
    NotRegular(PathBuf),
    /// Reading failed for a reason other than absence.
    Unreadable(io::Error),
    /// The write did not become durable.
    NotWritten(io::Error),
}

impl fmt::Display for OffsetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unrecognised => f.write_str("telegram offset: unrecognised contents"),
            Self::NotRegular(path) => {
                write!(
                    f,
                    "telegram offset: {} is not a regular file",
                    path.display()
                )
            }
            Self::Unreadable(source) => write!(f, "telegram offset: unreadable: {source}"),
            Self::NotWritten(source) => write!(f, "telegram offset: not written: {source}"),
        }
    }
}

impl std::error::Error for OffsetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unrecognised | Self::NotRegular(_) => None,
            Self::Unreadable(source) | Self::NotWritten(source) => Some(source),
        }
    }
}

/// The highest `update_id` this machine has routed.
///
/// # Errors
///
/// [`OffsetError`] for a file that exists and cannot be understood or read.
pub fn load_offset(path: &Path) -> Result<i64, OffsetError> {
    let (text, _) = match read_regular_file(path) {
        Ok(read) => read,
        Err(NotRegular::Absent) => return Ok(0),
        Err(NotRegular::Node) => return Err(OffsetError::NotRegular(path.to_owned())),
        Err(NotRegular::Unreadable(why)) => return Err(OffsetError::Unreadable(why)),
    };
    parse_offset(&text).ok_or(OffsetError::Unrecognised)
}

/// The one decimal line an offset is stored as.
#[must_use]
pub fn parse_offset(text: &str) -> Option<i64> {
    let line = text.trim();
    if line.is_empty() || !line.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    line.parse().ok()
}

/// Checkpoint the offset DURABLY, through the bridge's one durable write.
///
/// # Errors
///
/// [`OffsetError::NotWritten`]. A failure here means the update WAS routed and
/// the checkpoint was not — the single honest duplicate this module's contract
/// allows.
pub fn store_offset(path: &Path, update_id: i64) -> Result<(), OffsetError> {
    durable_write(path, &format!("{update_id}\n")).map_err(OffsetError::NotWritten)
}

// ─── hostile input, parsed ───────────────────────────────────────────────

/// One update, in the fields this bridge routes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// Its `update_id`.
    pub id: i64,
    /// Its `message`, when it carries one this bridge can read.
    pub message: Option<Message>,
}

/// One message, in the fields this bridge routes on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Message {
    /// `from.id`, as TEXT.
    pub from_id: String,
    /// `chat.id`, as text.
    pub chat_id: String,
    /// `chat.type` — only `private` is ever admitted.
    pub chat_type: String,
    /// `text`, or empty when there is none (a photo, a sticker, a join event).
    pub text: String,
    /// The text of the message this one replies to, when it is a reply. A reply to a message
    /// without text (a photo, a sticker) is `Some("")`: the reply is still there, and nothing
    /// can route it.
    pub reply_to: Option<String>,
    /// `date`, epoch seconds, or `0` when it is absent or not a number.
    pub date: i64,
    /// Whether it was forwarded or sent through a bot: not the sender's own
    /// words, typed here.
    pub relayed: bool,
}

/// The members that mark a message as forwarded or sent through a bot.
const RELAY_MARKS: [&str; 5] = [
    "forward_origin",
    "forward_date",
    "forward_from",
    "forward_from_chat",
    "via_bot",
];

impl Update {
    /// Read one element of `getUpdates`' `result` array.
    #[must_use]
    pub fn parse(value: &Value) -> Option<Self> {
        let id = match value.get("update_id")? {
            Value::Num(id) => *id,
            // EVERYTHING ELSE IS A REFUSAL, including [`Value::Raw`].
            _ => return None,
        };
        Some(Self {
            id,
            message: value.get("message").and_then(Message::parse),
        })
    }
}

impl Message {
    /// Read the `message` object.
    fn parse(value: &Value) -> Option<Self> {
        if !matches!(value, Value::Obj(_)) {
            return None;
        }
        let chat = value.get("chat");
        Some(Self {
            from_id: value
                .get("from")
                .and_then(|from| from.get("id"))
                .and_then(number_text)
                .unwrap_or_default(),
            chat_id: chat
                .and_then(|chat| chat.get("id"))
                .and_then(number_text)
                .unwrap_or_default(),
            chat_type: chat
                .and_then(|chat| chat.get_str("type"))
                .unwrap_or_default()
                .to_owned(),
            text: value.get_str("text").unwrap_or_default().to_owned(),
            reply_to: reply_text(value),
            date: match value.get("date") {
                Some(Value::Num(date)) => *date,
                _ => 0,
            },
            relayed: RELAY_MARKS.iter().any(|mark| {
                value
                    .get(mark)
                    .is_some_and(|marked| !matches!(marked, Value::Null))
            }),
        })
    }
}

/// The text of the message `message` replies to, `Some("")` when it replies to one that carries
/// none, and `None` when it is no reply. A reply to a message of ANOTHER chat (`external_reply`)
/// is a reply too, but its text is never read: only a message this chat forwarded can name a
/// session, so such a reply is one nothing can route. An explicit `null` is no reply.
fn reply_text(message: &Value) -> Option<String> {
    if let Some(replied) = message
        .get("reply_to_message")
        .filter(|replied| !matches!(replied, Value::Null))
    {
        return Some(replied.get_str("text").unwrap_or_default().to_owned());
    }
    message
        .get("external_reply")
        .filter(|replied| !matches!(replied, Value::Null))
        .map(|_| String::new())
}

/// A JSON NUMBER as the text it was written as.
fn number_text(value: &Value) -> Option<String> {
    match value {
        Value::Num(id) => Some(id.to_string()),
        Value::Raw(literal) => Some(literal.clone()),
        _ => None,
    }
}

// ─── who is allowed to drive ae from a chat ──────────────────────────────

/// The inbound trust predicate: which chat, and which senders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    chat_id: String,
    allowed: Vec<String>,
}

impl Policy {
    /// The configured control chat and its allow-list.
    #[must_use]
    pub fn new(chat_id: impl Into<String>, allowed: Vec<String>) -> Self {
        Self {
            chat_id: chat_id.into(),
            allowed,
        }
    }

    /// **Inbound exists ONLY with a non-empty allow-list.**
    #[must_use]
    pub fn enabled(&self) -> bool {
        !self.allowed.is_empty()
    }

    /// Whether this message may drive ae.
    #[must_use]
    pub fn admits(&self, message: &Message) -> bool {
        !message.from_id.is_empty()
            && message.from_id.bytes().all(|byte| byte.is_ascii_digit())
            && message.chat_type == "private"
            && message.chat_id == self.chat_id
            && self.allowed.contains(&message.from_id)
    }
}

// ─── the effects, behind seams ───────────────────────────────────────────

/// Which Telegram message an ask came from: what its request id is minted
/// from, so a replay of the same update names the same ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// Its `update_id`.
    pub update_id: i64,
    /// Its `date`, epoch seconds.
    pub date: i64,
    /// Its sender.
    pub from_id: String,
}

impl Origin {
    /// The request id the ask this message becomes is recorded under.
    #[must_use]
    pub fn request_id(&self) -> String {
        let (now, entropy) = self.minted();
        crate::tracked::request_id(crate::tracked::Kind::Ask.id_prefix(), now, entropy)
    }

    /// What [`Origin::request_id`] is minted from.
    #[must_use]
    pub fn minted(&self) -> (crate::time::Timestamp, u64) {
        let entropy = u64::from_ne_bytes(self.update_id.to_ne_bytes());
        (crate::time::Timestamp::from_epoch(self.date), entropy)
    }
}

/// Ask a session's shared chat.
pub trait Submit {
    /// Submit `text` to `target`'s chat as the ask `origin` mints.
    fn submit(&self, target: &Target, text: &str, origin: &Origin) -> Submitted;
}

/// What one submission produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Submitted {
    /// Delivered, under this request id, to this seat.
    Sent {
        id: String,
        seat: String,
        note: Option<String>,
    },
    /// Pasted, its submit not confirmed: never carried again.
    Unconfirmed { id: String, seat: String },
    /// The chat already records this ask: nothing was carried again.
    Replayed { id: String, seat: String },
    /// It did not land: which bound applies, and the reason as the delivery
    /// path said it (empty when it said nothing).
    No(Refusal, String),
}

/// The owner's authenticated order to restart the orchestrator seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restart {
    /// The request id of the update that gave the order.
    pub input_id: String,
}

/// What one restart order came to, as the phone is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restarted {
    /// Whether the seat runs again.
    pub done: bool,
    /// The one reply.
    pub text: String,
}

/// The lifecycle act behind the restart order. The shell hands it in: it lives
/// above this layer.
pub trait Recover: fmt::Debug + Send + Sync {
    /// Restart the orchestrator seat for `order`.
    fn restart(&self, order: &Restart) -> Restarted;
}

/// Why a delivery did not land — the two answers that earn different bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The target could not take it RIGHT NOW: busy, a human mid-keystroke, a
    /// lock held.
    Transient,
    /// The target cannot take it AT ALL: its pane is gone.
    Hard,
}

/// Say something back to the operator's chat.
pub trait Chat {
    /// Queue one message.
    fn say(&self, text: &str);

    /// Send one message and WAIT for the chat platform to accept it.
    fn say_confirmed(&self, text: &str) -> Accepted;
}

/// Whether the chat platform ACCEPTED a message — the gate on the give-up
/// checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accepted {
    /// The platform took it: 2xx and `ok:true`.
    Yes,
    /// It did not, or nothing said that it did.
    No,
}

// ─── one cycle ───────────────────────────────────────────────────────────

/// What one poll did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cycle {
    /// Updates routed AND checkpointed.
    pub routed: usize,
    /// Updates dropped by policy, and checkpointed — see the module docs on
    /// why a policy drop counts as handled.
    pub dropped: usize,
    /// Updates that reached the give-up bound: handed back to the chat and
    /// stepped over.
    pub undelivered: usize,
    /// What ended the cycle early, if anything did.
    pub failure: Option<CycleFailure>,
    /// How long to wait before polling again, given the failure streak.
    pub retry_after: Duration,
}

/// Why a cycle stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CycleFailure {
    /// The call itself failed, in one of the redacted classes.
    Api(ApiFailure),
    /// The offset could not be read, or a checkpoint could not be made durable.
    Offset(String),
    /// A response this reader cannot frame as updates.
    Malformed,
    /// An authorized update could not be routed.
    Undelivered(String),
    /// Another bridge long-polls this token; `first` at the start of an
    /// episode, which is the one time it is worth a log line.
    OtherPoller {
        /// Whether the episode starts here.
        first: bool,
    },
}

impl fmt::Display for CycleFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(failure) => write!(f, "{failure}"),
            Self::Offset(why) => f.write_str(why),
            Self::Malformed => f.write_str("getUpdates: a result this reader cannot frame"),
            Self::Undelivered(what) => write!(f, "undelivered: {what}"),
            Self::OtherPoller { .. } => {
                f.write_str("getUpdates: another bridge polls this token (409)")
            }
        }
    }
}

/// What one update's handling produced.
enum Handled {
    /// The update produced its effect: delivered, or answered.
    Routed,
    /// Dropped by policy, or carrying nothing to route.
    Dropped,
    /// Sent before the cutoff: kept, not acted on.
    Stale,
    /// The owner's restart order, still to be carried out.
    Order(Order),
    /// The update is still owed.
    Owed(Owing),
}

/// The restart order an update gives.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Order {
    /// The update that gives it.
    origin: Origin,
    /// Whether it was forwarded or sent through a bot.
    relayed: bool,
}

impl Order {
    /// The order update `id`'s `message` gives.
    fn of(id: i64, message: &Message) -> Self {
        Self {
            origin: Origin {
                update_id: id,
                date: message.date,
                from_id: message.from_id.clone(),
            },
            relayed: message.relayed,
        }
    }
}

/// An update that did not land, and everything a give-up notice would need.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Owing {
    /// What would not take it, as the notice names it.
    target: String,
    /// The text that did not land.
    text: String,
    /// Which bound applies.
    refusal: Refusal,
    /// What the delivery said of its refusal, for an ask a chat did not take.
    why: Option<String>,
    /// The session id of that chat, empty when what is owed is no ask.
    session_id: String,
}

/// How many times the CURRENTLY owed update has been attempted.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Attempts {
    id: i64,
    count: u32,
    /// The session id of the chat the update asks, empty when it asks none.
    session_id: String,
}

/// The inbound loop's state: the paths it works between, and its failure
/// streak.
#[derive(Debug)]
pub struct Inbox {
    state: PathBuf,
    quota: Option<(PathBuf, PathBuf, PathBuf)>,
    knobs: Knobs,
    failures: u32,
    attempts: Option<Attempts>,
    /// Whether the chat was told that messages before the cutoff are kept.
    stale_told: bool,
    /// The lifecycle act of the restart order; none wired refuses it.
    recovery: Option<Arc<dyn Recover>>,
    /// Restart orders answered while an earlier update was still owed.
    ahead: BTreeSet<i64>,
    /// The alarms the chat took, so a record that cannot be written down does
    /// not alarm twice.
    alarmed: BTreeSet<(String, String, i64)>,
    /// Whether another caller took the long poll since the last one that
    /// Telegram answered.
    contested: bool,
}

impl Inbox {
    /// Bind the lifecycle act behind the owner's restart order.
    #[must_use]
    pub fn with_recovery(mut self, recovery: Arc<dyn Recover>) -> Self {
        self.recovery = Some(recovery);
        self
    }

    /// Bind the operator home, selected config and state root for stored quota reads.
    #[must_use]
    pub fn with_quota(mut self, home: PathBuf, config: PathBuf, ae_home: PathBuf) -> Self {
        self.quota = Some((home, config, ae_home));
        self
    }

    /// Bind an inbox to the machine-global telegram state directory.
    #[must_use]
    pub fn new(state: impl Into<PathBuf>, knobs: Knobs) -> Self {
        Self {
            state: state.into(),
            quota: None,
            knobs,
            failures: 0,
            attempts: None,
            stale_told: false,
            recovery: None,
            ahead: BTreeSet::new(),
            alarmed: BTreeSet::new(),
            contested: false,
        }
    }

    /// Where the durable offset lives.
    #[must_use]
    pub fn offset_path(&self) -> PathBuf {
        self.state.join(OFFSET_FILE)
    }

    /// Where the sticky `/use` target lives.
    #[must_use]
    pub fn sticky_path(&self) -> PathBuf {
        self.state.join(routing::TARGET_FILE)
    }

    /// Poll once: fetch, route, checkpoint.
    pub fn poll(
        &mut self,
        api: &Api,
        policy: &Policy,
        world: &dyn World,
        send: &dyn Submit,
        chat: &dyn Chat,
        now: i64,
    ) -> Cycle {
        // With no allow-list there is no authorized sender, so there is nothing
        // to poll FOR.
        if !policy.enabled() {
            self.failures = 0;
            return Self::quiet();
        }
        let cycle = self.route_updates(api, policy, world, send, chat, now);
        // Whatever the cycle came to: a block outlives the update that met it.
        self.raise_alarms(chat, now);
        cycle
    }

    /// Fetch the owed updates, route them in order and checkpoint each.
    fn route_updates(
        &mut self,
        api: &Api,
        policy: &Policy,
        world: &dyn World,
        send: &dyn Submit,
        chat: &dyn Chat,
        now: i64,
    ) -> Cycle {
        let stored = match load_offset(&self.offset_path()) {
            Ok(stored) => stored,
            Err(why) => return self.failed(CycleFailure::Offset(why.to_string())),
        };
        // The lowest id this poll may legitimately be answered with.
        let mut expected = stored.saturating_add(1);
        let updates = match api.get_updates(expected, self.knobs.limit, self.knobs.long_poll) {
            Ok(updates) => updates,
            Err(failure) if failure.kind == SendFailure::OtherPoller => {
                return self.met_other_poller(now);
            }
            Err(failure) => {
                // Telegram's own wait, when it is longer than the backoff.
                let asked = match failure.kind {
                    SendFailure::RateLimited(seconds) | SendFailure::Held(seconds) => seconds,
                    _ => 0,
                };
                let mut cycle = self.failed(CycleFailure::Api(failure));
                cycle.retry_after = cycle.retry_after.max(Duration::from_secs(asked));
                return cycle;
            }
        };
        // This poller has the token again, or never lost it.
        self.contested = false;
        clear_other_poller(&self.state);

        let mut cycle = Cycle {
            routed: 0,
            dropped: 0,
            undelivered: 0,
            failure: None,
            retry_after: Duration::ZERO,
        };
        for value in &updates {
            let Some(update) = Update::parse(value) else {
                // An update whose id cannot be held cannot be checkpointed, and
                // an update after it cannot be checkpointed either without
                // silently stepping over this one.
                return self.failed_after(cycle, CycleFailure::Malformed);
            };
            // A REPLAYED OR REORDERED ID, which is the one hostile shape that
            // does not look malformed.
            if update.id < expected {
                return self.failed_after(cycle, CycleFailure::Malformed);
            }
            let handled = if self.ahead.remove(&update.id) {
                // Answered while an earlier update was still owed.
                Handled::Routed
            } else {
                match self.handle(&update, policy, world, send, chat, now) {
                    Handled::Order(order) => self.carry_out(&order, world, chat, now),
                    handled => handled,
                }
            };
            let mut gave_up = false;
            if let Handled::Owed(owing) = &handled {
                let attempts = self.attempt(update.id, &owing.session_id);
                let bound = match owing.refusal {
                    Refusal::Transient => self.knobs.retry_max,
                    Refusal::Hard => self.knobs.hard_retry_max,
                };
                if attempts < bound {
                    // INSIDE THE BOUND: hold the offset and retry on the short
                    // cadence.
                    self.look_ahead(&updates, api, policy, world, chat, (update.id, now));
                    return self
                        .failed_after(cycle, CycleFailure::Undelivered(owing.target.clone()));
                }
                // THE BOUND.
                if chat.say_confirmed(&give_up_notice(owing, attempts)) == Accepted::No {
                    // Nobody was told, so nothing is handed back and the offset
                    // does not move.
                    self.look_ahead(&updates, api, policy, world, chat, (update.id, now));
                    return self
                        .failed_after(cycle, CycleFailure::Undelivered(owing.target.clone()));
                }
                self.attempts = None;
                gave_up = true;
            }
            // THE ADVANCE IS THE CHECKPOINT, and it happens BEFORE the next
            // update is looked at.
            if let Err(why) = store_offset(&self.offset_path(), update.id) {
                return self.failed_after(cycle, CycleFailure::Offset(why.to_string()));
            }
            expected = update.id.saturating_add(1);
            match handled {
                Handled::Routed => cycle.routed += 1,
                Handled::Dropped => cycle.dropped += 1,
                Handled::Stale => {
                    cycle.dropped += 1;
                    if !self.stale_told {
                        self.stale_told = true;
                        chat.say(STALE_NOTICE);
                    }
                }
                // Reachable ONLY past the give-up bound: an owed update inside
                // its bound returned above with the offset untouched.
                Handled::Owed(_) => {
                    debug_assert!(gave_up, "an owed update was checkpointed inside its bound");
                    cycle.undelivered += 1;
                }
                // Carried out above, into `Routed` or `Owed`.
                Handled::Order(_) => {}
            }
        }
        self.failures = 0;
        cycle.retry_after = Duration::ZERO;
        cycle
    }

    /// Handle one authorized-or-not update.
    fn handle(
        &self,
        update: &Update,
        policy: &Policy,
        world: &dyn World,
        send: &dyn Submit,
        chat: &dyn Chat,
        now: i64,
    ) -> Handled {
        // Everything below is a POLICY DROP: handled, nothing owed, offset
        // advances.
        let Some(message) = update.message.as_ref() else {
            return Handled::Dropped;
        };
        if !policy.admits(message) || message.text.trim().is_empty() {
            return Handled::Dropped;
        }
        // Sent before the cutoff: kept where nothing reads it back, never
        // acted on.
        if message.date < self.knobs.stale_before {
            let kept = keep_stale(&self.state.join(STALE_FILE), update.id, message);
            return match kept {
                Ok(()) => Handled::Stale,
                Err(_) => Handled::Owed(Owing {
                    target: "the stale-message log (it could not be written)".to_owned(),
                    text: message.text.clone(),
                    refusal: Refusal::Transient,
                    why: None,
                    session_id: String::new(),
                }),
            };
        }
        let sessions = world.running();
        let sticky = routing::read_sticky(&self.sticky_path());
        let route = routing::decide(
            Inbound {
                text: &message.text,
                reply_to: message.reply_to.as_deref(),
            },
            &sessions,
            &sticky,
            &world.seat(),
            now,
        );
        let Order { origin, relayed } = Order::of(update.id, message);
        self.execute(route, &origin, relayed, send, chat, now)
    }

    /// Perform one decided route.
    fn execute(
        &self,
        route: Route,
        origin: &Origin,
        relayed: bool,
        send: &dyn Submit,
        chat: &dyn Chat,
        now: i64,
    ) -> Handled {
        match route {
            Route::Restart => Handled::Order(Order {
                origin: origin.clone(),
                relayed,
            }),
            Route::Quota => {
                let text = self.quota.as_ref().map_or_else(
                    || "quota: unavailable".to_owned(),
                    |(home, config, ae_home)| {
                        let sessions = ae_home.join("sessions");
                        let inputs = crate::quota::Inputs {
                            home: Some(home),
                            global: Some(config),
                            local: None,
                            sessions: Some(&sessions),
                            now,
                        };
                        routing::render_quota(&crate::quota::view_stored(&inputs))
                    },
                );
                chat.say(&text);
                Handled::Routed
            }
            Route::Answer(text) => {
                chat.say(&text);
                Handled::Routed
            }
            // The operator must be TOLD, and the update stays owed until the platform accepted
            // the notice: a notice that is lost with the offset advanced is a silent drop.
            Route::Refused { notice, text } => {
                if chat.say_confirmed(&notice) == Accepted::Yes {
                    Handled::Routed
                } else {
                    Handled::Owed(Owing {
                        target: "the notice that no orchestrator could take it".to_owned(),
                        text,
                        refusal: Refusal::Transient,
                        why: None,
                        session_id: String::new(),
                    })
                }
            }
            Route::Use { session, agent } => {
                if durable_write(
                    &self.sticky_path(),
                    &routing::render_sticky(&session, &agent),
                )
                .is_err()
                {
                    // The command did not take effect, so it is still owed.
                    return Handled::Owed(Owing {
                        target: "the /use target (it could not be saved)".to_owned(),
                        text: format!("/use {session} {agent}"),
                        refusal: Refusal::Transient,
                        why: None,
                        session_id: String::new(),
                    });
                }
                let seat = if agent == routing::ANY_SEAT {
                    String::new()
                } else {
                    format!(", seat {agent}")
                };
                chat.say(&format!(
                    "Selected: {session}{seat}. Plain messages ask its chat until /use clear."
                ));
                Handled::Routed
            }
            Route::Unuse => {
                if clear_sticky(&self.sticky_path()).is_err() {
                    return Handled::Owed(Owing {
                        target: "the /use target (it could not be cleared)".to_owned(),
                        text: "/use clear".to_owned(),
                        refusal: Refusal::Transient,
                        why: None,
                        session_id: String::new(),
                    });
                }
                chat.say("Selection cleared — plain messages ask the orchestrator again.");
                Handled::Routed
            }
            Route::Chat { target, text, .. } => self.ask(target, text, origin, (send, chat), now),
        }
    }

    /// Ask `target` for `text`, and keep its blocked episode.
    fn ask(
        &self,
        target: Target,
        text: String,
        origin: &Origin,
        (send, chat): (&dyn Submit, &dyn Chat),
        now: i64,
    ) -> Handled {
        let session = target.session.clone();
        let seat = target.seat.clone().unwrap_or_default();
        let said = match send.submit(&target, &text, origin) {
            Submitted::Sent { id, seat, note } => {
                let note = note.map(|note| format!(" — {note}")).unwrap_or_default();
                format!("→ asked {seat} in {session} ({id}){note}")
            }
            Submitted::Unconfirmed { id, seat } => {
                format!("→ pasted to {seat} in {session} ({id}), submit not confirmed")
            }
            Submitted::Replayed { id, seat } => {
                format!("→ already asked {seat} in {session} ({id})")
            }
            // Owed, and retried on the short cadence until the bound.
            Submitted::No(refusal, why) => {
                // A record that cannot be written costs the alarm, never the ask.
                let _ = blocked::refused(
                    &self.state,
                    blocked::Episode {
                        session: session.clone(),
                        session_id: target.session_id.clone(),
                        seat,
                        since: now,
                        last: now,
                        reason: why.clone(),
                        told: false,
                    },
                );
                return Handled::Owed(Owing {
                    target: format!("the chat of {session}"),
                    text,
                    refusal,
                    why: Some(why),
                    session_id: target.session_id,
                });
            }
        };
        let _ = blocked::took(&self.state, &target.session_id, &seat);
        chat.say(&said);
        Handled::Routed
    }

    /// While `owed` is not delivered, carry out the restart orders queued behind it: a restart
    /// is what may unblock it. The offset does not move.
    fn look_ahead(
        &mut self,
        fetched: &[Value],
        api: &Api,
        policy: &Policy,
        world: &dyn World,
        chat: &dyn Chat,
        (owed, now): (i64, i64),
    ) {
        self.answer_orders(fetched, policy, world, chat, (owed, now));
        // A full batch may have more behind it.
        let full = u32::try_from(fetched.len()).is_ok_and(|count| count >= self.knobs.limit);
        if full && let Ok(more) = api.get_updates(owed, LOOK_AHEAD_LIMIT, Duration::ZERO) {
            self.answer_orders(&more, policy, world, chat, (owed, now));
        }
    }

    /// Carry out each of the owner's restart orders in `updates` past `owed`, once.
    fn answer_orders(
        &mut self,
        updates: &[Value],
        policy: &Policy,
        world: &dyn World,
        chat: &dyn Chat,
        (owed, now): (i64, i64),
    ) {
        for update in updates.iter().filter_map(Update::parse) {
            let Some(message) = update.message.as_ref() else {
                continue;
            };
            let ordered = update.id > owed
                && !self.ahead.contains(&update.id)
                && policy.admits(message)
                && message.date >= self.knobs.stale_before
                && routing::is_restart(&message.text);
            if !ordered {
                continue;
            }
            let order = Order::of(update.id, message);
            if matches!(self.carry_out(&order, world, chat, now), Handled::Routed) {
                self.ahead.insert(update.id);
            }
        }
    }

    /// Carry out the owner's restart order and answer it. The update stays owed until the chat
    /// takes the answer.
    fn carry_out(
        &mut self,
        order: &Order,
        world: &dyn World,
        chat: &dyn Chat,
        now: i64,
    ) -> Handled {
        let answer = self.answer(order, world, now);
        if chat.say_confirmed(&answer) == Accepted::Yes {
            return Handled::Routed;
        }
        Handled::Owed(Owing {
            target: "the answer to your restart order".to_owned(),
            text: answer,
            refusal: Refusal::Transient,
            why: None,
            session_id: String::new(),
        })
    }

    /// What `order` comes to. It is claimed durably before anything acts, so a replay of its
    /// update says what the first act came to and never acts again.
    fn answer(&mut self, order: &Order, world: &dyn World, now: i64) -> String {
        if order.relayed {
            return restart_refused(
                "it was forwarded or sent through a bot. Send /orchestrator restart yourself",
            );
        }
        let input_id = order.origin.request_id();
        let claimed = match claim::claim(&self.state, &input_id) {
            Ok(Claim::Fresh(claimed)) => claimed,
            Ok(Claim::Used(Some(answer))) => return answer,
            Ok(Claim::Used(None)) => {
                return format!(
                    "ae cannot say what the restart order {input_id} came to: its claim is \
                     incomplete or unreadable, so it is not run again. Check the orchestrator, \
                     and send /orchestrator restart again if it is still stuck."
                );
            }
            Err(why) => {
                return restart_refused(&format!("the order could not be claimed ({why})"));
            }
        };
        let minutes = now.saturating_sub(order.origin.date) / 60;
        let answer = if now.saturating_sub(order.origin.date) > ORDER_MAX_AGE_SECS {
            restart_refused(&format!(
                "this order is {minutes} min old. Send /orchestrator restart again"
            ))
        } else if let Some(recovery) = self.recovery.clone() {
            let restarted = recovery.restart(&Restart { input_id });
            if restarted.done {
                self.recovered(world);
            }
            restarted.text
        } else {
            restart_refused("this bridge has no restart wired")
        };
        // A claim left without its outcome still never acts again.
        let _ = claimed.record(&answer);
        answer
    }

    /// The orchestrator seat runs anew: what its session blocked is no longer blocked, and an
    /// owed ask of that session starts its bound again. Every other owed update keeps its count.
    fn recovered(&mut self, world: &dyn World) {
        let routing::Seat::Held { dir, .. } = world.seat() else {
            return;
        };
        let running = world.running();
        let Some(seat) = running.iter().find(|session| session.dir == dir) else {
            return;
        };
        if self
            .attempts
            .as_ref()
            .is_some_and(|owed| owed.session_id == seat.session_id)
        {
            self.attempts = None;
        }
        let _ = blocked::restarted(&self.state, &seat.session_id);
    }

    /// Tell the owner, once, of each target that has refused a message for too long.
    fn raise_alarms(&mut self, chat: &dyn Chat, now: i64) {
        for episode in blocked::due(&self.state, now) {
            let key = (
                episode.session_id.clone(),
                episode.seat.clone(),
                episode.since,
            );
            if !self.alarmed.contains(&key) {
                if chat.say_confirmed(&blocked::alarm(&episode, now)) == Accepted::No {
                    continue;
                }
                self.alarmed.insert(key);
            }
            let _ = blocked::told(&self.state, &episode);
        }
    }

    /// Count one attempt at `id`, RESETTING when a different update is owed.
    fn attempt(&mut self, id: i64, session_id: &str) -> u32 {
        let count = match &self.attempts {
            Some(prior) if prior.id == id => prior.count.saturating_add(1),
            _ => 1,
        };
        self.attempts = Some(Attempts {
            id,
            count,
            session_id: session_id.to_owned(),
        });
        count
    }

    /// A cycle that did nothing because there was nothing to do.
    fn quiet() -> Cycle {
        Cycle {
            routed: 0,
            dropped: 0,
            undelivered: 0,
            failure: None,
            retry_after: Duration::ZERO,
        }
    }

    /// Another caller long-polls this token. The first such answer of an
    /// episode is marked for `ae telegram status`.
    fn met_other_poller(&mut self, now: i64) -> Cycle {
        let first = !self.contested;
        self.contested = true;
        if first {
            let since = format!("{}\n", Timestamp::from_epoch(now));
            // A status line only: no poll fails for it, and the log names the
            // conflict either way.
            let _ = durable_write(&self.state.join(POLL_CONFLICT_FILE), &since);
        }
        self.failed(CycleFailure::OtherPoller { first })
    }

    /// A cycle that failed before any update was read.
    fn failed(&mut self, failure: CycleFailure) -> Cycle {
        self.failed_after(
            Cycle {
                routed: 0,
                dropped: 0,
                undelivered: 0,
                failure: None,
                retry_after: Duration::ZERO,
            },
            failure,
        )
    }

    /// A cycle that failed after some of its updates had already been
    /// checkpointed — those stay reported, because they really did happen.
    fn failed_after(&mut self, mut cycle: Cycle, failure: CycleFailure) -> Cycle {
        self.failures = self.failures.saturating_add(1);
        cycle.failure = Some(failure);
        cycle.retry_after = backoff_delay(self.failures);
        cycle
    }
}

/// What the chat is told, once, of messages sent before the cutoff.
const STALE_NOTICE: &str = "Messages sent while the bridge was down were not acted on; \
     resend what you still want.";

/// Keep message `id` sent before the cutoff, one JSON line, where nothing
/// reads it back.
fn keep_stale(path: &Path, id: i64, message: &Message) -> io::Result<()> {
    let kept = Value::obj([
        ("update_id", Value::Num(id)),
        ("date", Value::Num(message.date)),
        ("from_id", Value::str(message.from_id.clone())),
        ("text", Value::str(message.text.clone())),
    ]);
    append_private(path, &format!("{}\n", kept.render()))
}

/// The reply to a restart order nothing was done for.
fn restart_refused(why: &str) -> String {
    format!("ae: restart REFUSED — {why}. Nothing was changed.")
}

/// The ONE notice a give-up sends.
fn give_up_notice(owing: &Owing, attempts: u32) -> String {
    let why = match owing.refusal {
        Refusal::Transient => "it would not accept the message",
        Refusal::Hard => "its pane is gone",
    };
    let refusal = owing.why.as_deref().map_or_else(String::new, |said| {
        let said = if said.is_empty() {
            "no reason was given"
        } else {
            said
        };
        format!("\nLast refusal: {said}\n{}", routing::RECOVERY_HINT)
    });
    format!(
        "Could not deliver to {} after {attempts} attempts ({why}).{refusal}\nGiving up on it so \
         later messages are not blocked — your message is NOT lost, here it is:\n\n{}",
        owing.target, owing.text
    )
}

/// Remove the sticky target.
fn clear_sticky(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(why) => Err(why),
    }
}

/// A world with no sessions in it — what a machine with nothing running looks
/// like to routing.
impl World for Vec<RunningSession> {
    fn running(&self) -> Vec<RunningSession> {
        self.clone()
    }

    fn seat(&self) -> routing::Seat {
        routing::Seat::Vacant
    }
}

#[cfg(test)]
#[path = "../../../tests/it/tgquota_spec.rs"]
mod tgquota_spec;

#[cfg(test)]
#[path = "../../../tests/it/tgdefault_spec.rs"]
mod tgdefault_spec;

#[cfg(test)]
#[path = "../../../tests/it/phonerecover_alarm_spec.rs"]
mod phonerecover_alarm_spec;

#[cfg(test)]
#[path = "../../../tests/it/phonerecover_inbox_spec.rs"]
mod phonerecover_inbox_spec;

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "fixtures build and inspect real files; the boundary is about what PRODUCT \
                  code may reach"
    )]

    use super::{
        Accepted, Chat, Cycle, CycleFailure, Inbox, Knobs, Message, Origin, Policy, Refusal,
        Submit, Submitted, Update, durable_write, load_offset, parse_offset, store_offset,
    };
    use crate::json::{self, Value};
    use crate::telegram::routing::{self, RunningSession, Target};
    use crate::telegram::tests::{CHAT, Fake, Reply, with_unwritable_dir};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    const NOW: i64 = 1_800_000_000;
    /// The fake Telegram's chat, so the policy under test and the updates the
    /// server sends cannot drift apart into a test that passes for the wrong
    /// reason.
    const CHAT_ID: &str = CHAT;
    const SENDER: &str = "42";

    pub(super) fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ae-tg-inbound-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // Plain text asks only a selected session.
        durable_write(&dir.join(routing::TARGET_FILE), "work\t*\n").unwrap();
        dir
    }

    pub(super) fn policy() -> Policy {
        Policy::new(CHAT_ID, vec![SENDER.to_owned()])
    }

    pub(super) fn message(text: &str) -> Message {
        Message {
            from_id: SENDER.to_owned(),
            chat_id: CHAT_ID.to_owned(),
            chat_type: "private".to_owned(),
            text: text.to_owned(),
            reply_to: None,
            date: NOW,
            relayed: false,
        }
    }

    pub(super) struct Recorder {
        /// Each ask: the chat's directory, the seat named (empty for the
        /// chat's router), the text and the request id.
        pub(super) delivered: Mutex<Vec<(PathBuf, String, String, String)>>,
        pub(super) said: Mutex<Vec<String>>,
        /// `None` delivers; `Some(refusal)` refuses with that classification.
        refuse: Option<Refusal>,
        /// What the chat platform answers for a CONFIRMED message.
        confirm: Accepted,
    }

    /// Written out rather than derived, because `Accepted` deliberately has NO
    /// `Default`: a fail-safe type whose default is `Yes` would let a caller
    /// that forgot to set it advance a durable offset, which is the exact bug
    /// the type exists to prevent.
    impl Default for Recorder {
        fn default() -> Self {
            Self {
                delivered: Mutex::default(),
                said: Mutex::default(),
                refuse: None,
                confirm: Accepted::Yes,
            }
        }
    }

    impl Recorder {
        fn refusing(refusal: Refusal) -> Self {
            Self {
                refuse: Some(refusal),
                ..Self::default()
            }
        }

        /// Refuses delivery AND has the chat platform reject the notice.
        fn refusing_unheard(refusal: Refusal) -> Self {
            Self {
                confirm: Accepted::No,
                ..Self::refusing(refusal)
            }
        }
    }

    impl Submit for Recorder {
        fn submit(&self, target: &Target, text: &str, origin: &Origin) -> Submitted {
            let id = origin.request_id();
            self.delivered.lock().unwrap().push((
                target.dir.clone(),
                target.seat.clone().unwrap_or_default(),
                text.to_owned(),
                id.clone(),
            ));
            match self.refuse {
                Some(refusal) => Submitted::No(refusal, "the fixture refused".to_owned()),
                None => Submitted::Sent {
                    id,
                    seat: target.seat.clone().unwrap_or_else(|| "lead".to_owned()),
                    note: None,
                },
            }
        }
    }

    impl Chat for Recorder {
        fn say(&self, text: &str) {
            self.said.lock().unwrap().push(text.to_owned());
        }

        fn say_confirmed(&self, text: &str) -> Accepted {
            self.said.lock().unwrap().push(text.to_owned());
            self.confirm
        }
    }

    fn world() -> Vec<RunningSession> {
        vec![RunningSession {
            name: "work".to_owned(),
            dir: PathBuf::from("/sessions/work"),
            session_id: "abc123".to_owned(),
            meta_agent: true,
            main: Some("claude:lead".to_owned()),
            agents: vec!["claude:lead".to_owned(), "codex:dev".to_owned()],
            pair: vec!["lead".to_owned()],
            last_active: Some(NOW),
        }]
    }

    #[test]
    fn tgsend_c_the_poll_cycle_waits_for_retry_after_and_preserves_the_offset() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::Duration;

        let dir = temp("retry-after-poll");
        let clock = Arc::new(AtomicU64::new(0));
        let quiet = Reply::json(200, r#"{"ok":true,"result":[]}"#);
        let fake = Fake::start(vec![
            Reply::json(
                429,
                r#"{"ok":false,"error_code":429,"parameters":{"retry_after":120}}"#,
            ),
            quiet,
        ]);
        let api = crate::telegram::tests::clocked_api(&fake, &clock);
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());
        store_offset(&inbox.offset_path(), 42).unwrap();

        let limited = cycle(&mut inbox, &api, &recorder);
        let held = cycle(&mut inbox, &api, &recorder);
        let held_offset = load_offset(&inbox.offset_path()).unwrap();
        let early_requests = requested_offsets(&fake);
        clock.store(120_000, Ordering::Relaxed);
        let released = cycle(&mut inbox, &api, &recorder);
        let final_offset = load_offset(&inbox.offset_path()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(limited.retry_after, Duration::from_secs(120));
        assert!(
            held.retry_after >= Duration::from_secs(120),
            "a held poll must wait for release"
        );
        assert!(
            held.failure.is_some(),
            "a suppressed attempt is not a successful poll"
        );
        assert_eq!(early_requests, [43]);
        assert_eq!(held_offset, 42);
        assert_eq!(released.failure, None);
        assert_eq!(requested_offsets(&fake), [43, 43]);
        assert_eq!(final_offset, 42);
    }

    #[test]
    fn tgsend_c_only_a_second_poller_publishes_an_episode_until_poll_recovers() {
        let dir = temp("poll-conflict-episode");
        let conflict = Reply::json(
            409,
            r#"{"ok":false,"error_code":409,"description":"Conflict: terminated by other getUpdates request; make sure that only one bot instance is running"}"#,
        );
        let fake = Fake::start(vec![
            conflict.clone(),
            Reply::json(500, r#"{"ok":false}"#),
            conflict.clone(),
            Reply::json(200, r#"{"ok":true,"result":[]}"#),
            Reply::json(
                409,
                r#"{"ok":false,"error_code":409,"description":"Conflict: can't use getUpdates method while webhook is active"}"#,
            ),
            Reply::json(
                409,
                r#"{"ok":false,"error_code":409,"description":"Conflict: unknown case"}"#,
            ),
            Reply::json(409, "unreadable"),
            conflict,
        ]);
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());
        store_offset(&inbox.offset_path(), 42).unwrap();
        let marker = dir.join("poll-conflict");
        let polls = (0_i64..8)
            .map(|step| {
                let cycle = inbox.poll(&api, &policy(), &world(), &recorder, &recorder, NOW + step);
                let failure = cycle.failure.as_ref().map(ToString::to_string);
                (failure, std::fs::read_to_string(&marker).ok())
            })
            .collect::<Vec<_>>();
        let offset = load_offset(&inbox.offset_path()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        let named = "another bridge polls this token";
        assert!(polls[0].0.as_deref().unwrap().contains(named));
        let since = polls[0]
            .1
            .as_deref()
            .expect("a conflict must publish status");
        assert_eq!(
            since.trim(),
            crate::time::Timestamp::from_epoch(NOW).to_string()
        );
        assert_eq!(
            polls[1].1.as_deref(),
            Some(since),
            "a 500 must not end the episode"
        );
        assert_eq!(
            polls[2].1.as_deref(),
            Some(since),
            "a repeat keeps the original since time"
        );
        assert_eq!(
            polls[3],
            (None, None),
            "a successful poll clears the episode"
        );
        for (failure, status) in &polls[4..7] {
            assert!(!failure.as_deref().unwrap().contains(named));
            assert_eq!(
                status, &None,
                "other 409 causes must not publish the conflict"
            );
        }
        assert!(polls[7].0.as_deref().unwrap().contains(named));
        let since_again = polls[7]
            .1
            .as_deref()
            .expect("a new conflict must publish status");
        assert_eq!(
            since_again.trim(),
            crate::time::Timestamp::from_epoch(NOW + 7).to_string()
        );
        assert_eq!(offset, 42, "a conflict must never checkpoint an update");
    }

    #[test]
    fn tgsend_c_a_successful_poll_clears_a_previous_incarnations_conflict() {
        let dir = temp("old-poll-conflict");
        let marker = dir.join("poll-conflict");
        std::fs::write(&marker, "2026-01-02T03:04:05Z\n").unwrap();
        let fake = Fake::one(Reply::json(200, r#"{"ok":true,"result":[]}"#));
        let mut inbox = Inbox::new(&dir, Knobs::default());

        let result = cycle(&mut inbox, &fake.api(), &Recorder::default());
        let remained = marker.exists();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(result.failure, None);
        assert!(
            !remained,
            "a prior daemon's conflict must not outlive a good poll"
        );
    }

    // ─── the fake getUpdates server ──────────────────────────────────────
    //
    // THE PRODUCT GATE. Everything above this line tests a decision; what
    // follows drives the real client against a real socket, because the
    // properties at stake — that the offset does not move, that a body is
    // capped while it streams, that a restart re-delivers nothing — are
    // properties of the whole cycle and cannot be asserted on a pure function.

    /// A `getUpdates` envelope carrying these update objects.
    fn result(updates: &[String]) -> String {
        format!(r#"{{"ok":true,"result":[{}]}}"#, updates.join(","))
    }

    /// One update, as Telegram frames it.
    fn from(id: i64, text: &str, sender: &str) -> String {
        format!(
            r#"{{"update_id":{id},"message":{{"text":{},"from":{{"id":{sender}}},
               "chat":{{"id":{CHAT},"type":"private"}}}}}}"#,
            Value::str(text).render()
        )
    }

    /// Poll once against `api`, recording what happened.
    fn cycle(inbox: &mut Inbox, api: &crate::telegram::Api, recorder: &Recorder) -> Cycle {
        inbox.poll(api, &policy(), &world(), recorder, recorder, NOW)
    }

    fn full_batch_with_an_owed_update() -> Reply {
        Reply::json(
            200,
            &result(&[
                from(43, "discard this", "99"),
                from(44, "keep this", SENDER),
            ]),
        )
    }

    #[test]
    fn tgsend_c_look_ahead_names_the_conflict_without_advancing_the_owed_update() {
        for retry_max in [1, 2] {
            let dir = temp("look-ahead-conflict");
            let conflict = Reply::json(
                409,
                r#"{"ok":false,"error_code":409,"description":"Conflict: terminated by other getUpdates request"}"#,
            );
            let fake = Fake::start(vec![
                full_batch_with_an_owed_update(),
                conflict.clone(),
                conflict,
                Reply::json(200, &result(&[])),
            ]);
            let api = fake.api();
            let recorder = Recorder::refusing_unheard(Refusal::Transient);
            let mut inbox = Inbox::new(
                &dir,
                Knobs {
                    limit: 2,
                    retry_max,
                    ..Knobs::default()
                },
            );
            store_offset(&inbox.offset_path(), 42).unwrap();
            let marker = dir.join("poll-conflict");

            let first = cycle(&mut inbox, &api, &recorder);
            let first_marker = std::fs::read_to_string(&marker).ok();
            assert_eq!(requested_offsets(&fake), [43, 44]);
            assert_eq!(load_offset(&inbox.offset_path()).unwrap(), 43);
            let repeated = inbox.poll(&api, &policy(), &world(), &recorder, &recorder, NOW + 1);
            let repeated_marker = std::fs::read_to_string(&marker).ok();
            let recovered = cycle(&mut inbox, &api, &recorder);
            let marker_cleared = !marker.exists();
            let offset = load_offset(&inbox.offset_path()).unwrap();
            std::fs::remove_dir_all(&dir).unwrap();

            assert_eq!(first.dropped, 1, "retain the prior checkpointed update");
            assert_eq!(
                first.failure,
                Some(CycleFailure::OtherPoller { first: true })
            );
            let since = format!("{}\n", crate::time::Timestamp::from_epoch(NOW));
            assert_eq!(first_marker.as_deref(), Some(since.as_str()));
            assert_eq!(
                repeated.failure,
                Some(CycleFailure::OtherPoller { first: false })
            );
            assert_eq!(repeated_marker, first_marker);
            assert_eq!(recovered.failure, None);
            assert!(marker_cleared);
            assert_eq!(offset, 43);
            assert_eq!(requested_offsets(&fake), [43, 44, 44, 44]);
        }
    }

    #[test]
    fn tgsend_c_look_ahead_reports_the_429_wait_in_the_same_cycle() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::Duration;

        for retry_max in [1, 2] {
            let dir = temp("look-ahead-limited");
            let fake = Fake::start(vec![
                full_batch_with_an_owed_update(),
                Reply::json(
                    429,
                    r#"{"ok":false,"error_code":429,"parameters":{"retry_after":120}}"#,
                ),
                Reply::json(200, &result(&[])),
            ]);
            let clock = Arc::new(AtomicU64::new(0));
            let api = crate::telegram::tests::clocked_api(&fake, &clock);
            let recorder = Recorder::refusing_unheard(Refusal::Transient);
            let mut inbox = Inbox::new(
                &dir,
                Knobs {
                    limit: 2,
                    retry_max,
                    ..Knobs::default()
                },
            );
            store_offset(&inbox.offset_path(), 42).unwrap();

            let limited = cycle(&mut inbox, &api, &recorder);
            let marker_present = dir.join("poll-conflict").exists();
            let held = cycle(&mut inbox, &api, &recorder);
            let early_requests = requested_offsets(&fake);
            clock.store(120_000, Ordering::Relaxed);
            let released = cycle(&mut inbox, &api, &recorder);
            let offset = load_offset(&inbox.offset_path()).unwrap();
            std::fs::remove_dir_all(&dir).unwrap();

            assert!(!marker_present, "a rate limit is not a poller conflict");
            assert!(matches!(
                limited.failure,
                Some(CycleFailure::Undelivered(_))
            ));
            assert_eq!(limited.dropped, 1);
            assert_eq!(limited.retry_after, Duration::from_secs(120));
            assert!(held.failure.is_some());
            assert_eq!(early_requests, [43, 44]);
            assert_eq!(released.failure, None);
            assert_eq!(requested_offsets(&fake), [43, 44, 44]);
            assert_eq!(offset, 43);
        }
    }

    #[test]
    fn a_message_sent_before_the_cutoff_is_kept_and_told_once_while_a_fresh_one_is_asked() {
        // The reconnect rule: a phone message older than the bridge's cutoff
        // is never acted on, is kept where nothing reads it back, and the chat
        // hears ONE notice; a fresh message in the same poll still lands.
        use std::os::unix::fs::PermissionsExt as _;
        let dated = |id: i64, text: &str, date: i64| {
            format!(
                r#"{{"update_id":{id},"message":{{"text":{},"date":{date},"from":{{"id":{SENDER}}},
                   "chat":{{"id":{CHAT},"type":"private"}}}}}}"#,
                Value::str(text).render()
            )
        };
        let dir = temp("cycle-stale");
        let fake = Fake::start(vec![Reply::json(
            200,
            &result(&[
                dated(5, "OLD_PHONE_A", NOW - 3600),
                dated(6, "OLD_PHONE_B", NOW - 601),
                dated(7, "FRESH_PHONE", NOW),
            ]),
        )]);
        let recorder = Recorder::default();
        let knobs = Knobs {
            stale_before: NOW - 600,
            ..Knobs::default()
        };
        let mut inbox = Inbox::new(&dir, knobs);
        let polled = cycle(&mut inbox, &fake.api(), &recorder);
        assert!(polled.failure.is_none(), "{polled:?}");
        let delivered = recorder.delivered.lock().unwrap().clone();
        let texts: Vec<&str> = delivered.iter().map(|ask| ask.2.as_str()).collect();
        assert_eq!(texts, ["FRESH_PHONE"]);
        let said = recorder.said.lock().unwrap().clone();
        let notices = said
            .iter()
            .filter(|line| line.contains("not acted on"))
            .count();
        assert_eq!(notices, 1, "{said:?}");
        let kept_path = dir.join(super::STALE_FILE);
        let kept = std::fs::read_to_string(&kept_path).unwrap();
        assert_eq!(kept.lines().count(), 2, "{kept}");
        assert!(kept.contains("OLD_PHONE_A") && kept.contains("OLD_PHONE_B"));
        let mode = std::fs::metadata(&kept_path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(load_offset(&inbox.offset_path()).unwrap(), 7);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_routed_update_advances_the_offset_and_a_restart_re_delivers_nothing() {
        let dir = temp("cycle-normal");
        let fake = Fake::start(vec![
            Reply::json(200, &result(&[from(7, "do the thing", SENDER)])),
            Reply::json(200, &result(&[])),
        ]);
        let api = fake.api();
        let recorder = Recorder::default();

        let mut inbox = Inbox::new(&dir, Knobs::default());
        let first = cycle(&mut inbox, &api, &recorder);
        assert_eq!((first.routed, first.dropped), (1, 0), "{first:?}");
        assert!(first.failure.is_none(), "{first:?}");
        assert_eq!(
            recorder.delivered.lock().unwrap().first().unwrap().1,
            "",
            "a plain message asks the selected session's chat, naming no seat"
        );
        assert_eq!(
            load_offset(&inbox.offset_path()).unwrap(),
            7,
            "the offset must be durable the moment the update is routed"
        );

        // A RESTART: a fresh inbox over the same directory, exactly as the
        // daemon comes back after being killed.
        let mut restarted = Inbox::new(&dir, Knobs::default());
        let second = cycle(&mut restarted, &api, &recorder);
        assert_eq!(second.routed, 0);
        assert_eq!(
            recorder.delivered.lock().unwrap().len(),
            1,
            "a normal restart re-delivered something it had already routed"
        );
        let asked = fake.requests();
        assert!(
            asked[1].body.contains(r#""offset":8"#),
            "the restart did not resume past the routed update: {}",
            asked[1].body
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_fault_between_the_route_and_the_checkpoint_replays_exactly_one_update() {
        // THE CRASH WINDOW, made real: the update is routed, the checkpoint
        // cannot be written, and the contract says exactly that one update
        // comes back — never nothing, never everything.
        let dir = temp("cycle-crash");
        let fake = Fake::one(Reply::json(200, &result(&[from(11, "once", SENDER)])));
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());

        let held = with_unwritable_dir(&dir, || cycle(&mut inbox, &api, &recorder));
        assert!(
            matches!(held.failure, Some(CycleFailure::Offset(_))),
            "{held:?}"
        );
        assert_eq!(
            recorder.delivered.lock().unwrap().len(),
            1,
            "the update WAS routed — that is what makes this a duplicate rather than a loss"
        );
        assert_eq!(
            load_offset(&inbox.offset_path()).unwrap(),
            0,
            "the offset moved despite the checkpoint failing"
        );

        // Telegram re-sends it, because nothing ever acknowledged it.
        let recovered = cycle(&mut inbox, &api, &recorder);
        assert!(recovered.failure.is_none(), "{recovered:?}");
        assert_eq!(
            recorder.delivered.lock().unwrap().len(),
            2,
            "exactly ONE honest duplicate per routed-before-offset crash window"
        );
        assert_eq!(load_offset(&inbox.offset_path()).unwrap(), 11);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_update_that_cannot_be_routed_holds_the_offset_and_is_retried() {
        // The deliberate hold.
        let dir = temp("cycle-hold");
        let fake = Fake::one(Reply::json(200, &result(&[from(3, "urgent", SENDER)])));
        let api = fake.api();
        let recorder = Recorder::refusing(Refusal::Transient);
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let held = cycle(&mut inbox, &api, &recorder);
        assert!(
            matches!(held.failure, Some(CycleFailure::Undelivered(_))),
            "{held:?}"
        );
        assert_eq!(load_offset(&inbox.offset_path()).unwrap(), 0);
        assert!(
            !held.retry_after.is_zero(),
            "a hold must ask for a backoff, or it becomes a spin"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The `offset` each `getUpdates` asked for, in order.
    fn requested_offsets(fake: &Fake) -> Vec<i64> {
        fake.requests()
            .iter()
            .filter(|seen| seen.path.contains("getUpdates"))
            .filter_map(|seen| {
                let value = json::parse(&seen.body).ok()?;
                match value.get("offset")? {
                    Value::Num(offset) => Some(*offset),
                    _ => None,
                }
            })
            .collect()
    }

    /// Poll `n` times against a server that answers every poll with the same
    /// one update — which is exactly what Telegram does while the offset is
    /// held.
    fn poll_repeatedly(
        tag: &str,
        refusal: Refusal,
        text: &str,
        polls: usize,
    ) -> (PathBuf, Recorder, Vec<Cycle>, i64) {
        let dir = temp(tag);
        let held = from(3, text, SENDER);
        let mut script: Vec<Reply> = (0..polls)
            .map(|_| Reply::json(200, &result(std::slice::from_ref(&held))))
            .collect();
        // What the queue looks like once it is free again: the /use that the
        // deadlock argument says an operator must be able to get through.
        script.push(Reply::json(
            200,
            &result(&[from(4, "/use work codex:dev", SENDER)]),
        ));
        let fake = Fake::start(script);
        let api = fake.api();
        let recorder = Recorder::refusing(refusal);
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let cycles = (0..polls)
            .map(|_| cycle(&mut inbox, &api, &recorder))
            .collect();
        let offset = load_offset(&inbox.offset_path()).unwrap();
        (dir, recorder, cycles, offset)
    }

    #[test]
    fn a_target_that_will_not_take_it_gives_up_at_the_bound_and_hands_the_message_back() {
        // RULING A, end to end.
        let bound = Knobs::default().retry_max as usize;
        let (dir, recorder, cycles, offset) =
            poll_repeatedly("give-up", Refusal::Transient, "urgent thing", bound);

        // Every cycle BEFORE the bound holds, silently.
        for (n, held) in cycles.iter().take(bound - 1).enumerate() {
            assert!(
                matches!(held.failure, Some(CycleFailure::Undelivered(_))),
                "poll {n} should still be holding: {held:?}"
            );
            assert!(!held.retry_after.is_zero(), "a hold must ask for a backoff");
        }
        assert_eq!(
            recorder.delivered.lock().unwrap().len(),
            bound,
            "the bound counts ATTEMPTS, and every one of them must be a real attempt"
        );

        // The bound itself: one notice, the offset advanced, the queue live.
        let gave_up = cycles.last().unwrap();
        assert!(
            gave_up.failure.is_none(),
            "a give-up ENDS the failure — the cycle succeeded in handing the message back: {gave_up:?}"
        );
        assert_eq!(
            (gave_up.routed, gave_up.dropped, gave_up.undelivered),
            (0, 0, 1),
            "a give-up is neither a delivery nor a policy drop"
        );
        assert_eq!(
            offset, 3,
            "the give-up must ADVANCE the offset, or nothing later runs"
        );

        let said = recorder.said.lock().unwrap().clone();
        assert_eq!(said.len(), 1, "exactly ONE notice, at the bound: {said:?}");
        assert!(
            said[0].contains("chat of work"),
            "the notice must NAME the target that would not take it: {said:?}"
        );
        assert!(
            said[0].contains("urgent thing"),
            "the notice must QUOTE THE MESSAGE BACK — that is what makes this a hand-back \
             rather than a silent loss: {said:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_give_up_notice_the_platform_refused_does_not_advance_the_offset() {
        // THE HAND-BACK IS THE CHECKPOINT'S PRECONDITION.
        let bound = Knobs::default().retry_max as usize;
        {
            let tag = "giveup-refused";
            let refused = Accepted::No;
            let dir = temp(tag);
            let held = from(3, "unheard", SENDER);
            let fake = Fake::start(
                (0..bound)
                    .map(|_| Reply::json(200, &result(std::slice::from_ref(&held))))
                    .collect(),
            );
            let api = fake.api();
            let recorder = Recorder {
                confirm: refused,
                ..Recorder::refusing(Refusal::Transient)
            };
            let mut inbox = Inbox::new(&dir, Knobs::default());
            let cycles: Vec<Cycle> = (0..bound)
                .map(|_| cycle(&mut inbox, &api, &recorder))
                .collect();

            let at_bound = cycles.last().unwrap();
            assert!(
                matches!(at_bound.failure, Some(CycleFailure::Undelivered(_))),
                "{tag}: an unheard give-up must leave the update owed: {at_bound:?}"
            );
            assert_eq!(
                at_bound.undelivered, 0,
                "{tag}: nothing was handed back, so nothing may be counted as handed back"
            );
            assert_eq!(
                load_offset(&inbox.offset_path()).unwrap(),
                0,
                "{tag}: THE OFFSET MUST NOT MOVE — this is the invariant"
            );
            assert!(
                !at_bound.retry_after.is_zero(),
                "{tag}: a still-owed update must back off rather than spin"
            );
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn the_give_up_retries_until_the_notice_is_accepted_and_advances_only_then() {
        // The other half of the same rule, and the reason a rejection is a HOLD
        // and not a drop: once the platform takes the notice, the give-up
        // completes and the queue moves.
        let bound = Knobs::default().retry_max as usize;
        let dir = temp("giveup-eventually");
        let held = from(3, "heard at last", SENDER);
        let fake = Fake::start(
            (0..=bound)
                .map(|_| Reply::json(200, &result(std::slice::from_ref(&held))))
                .collect(),
        );
        let api = fake.api();
        let mut inbox = Inbox::new(&dir, Knobs::default());

        // The platform is refusing: the bound is reached, and held.
        let unheard = Recorder::refusing_unheard(Refusal::Transient);
        for _ in 0..bound {
            cycle(&mut inbox, &api, &unheard);
        }
        assert_eq!(load_offset(&inbox.offset_path()).unwrap(), 0);
        let said = unheard.said.lock().unwrap().len();
        assert!(said >= 1, "the notice was attempted");

        // The platform recovers.
        let heard = Recorder::refusing(Refusal::Transient);
        let freed = cycle(&mut inbox, &api, &heard);
        assert!(freed.failure.is_none(), "{freed:?}");
        assert_eq!((freed.routed, freed.dropped, freed.undelivered), (0, 0, 1));
        assert_eq!(
            load_offset(&inbox.offset_path()).unwrap(),
            3,
            "an ACCEPTED notice is what releases the checkpoint"
        );
        let notice = heard.said.lock().unwrap().clone();
        assert!(
            notice.last().unwrap().contains("heard at last"),
            "the accepted notice still quotes the message back: {notice:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_give_up_frees_the_queue_for_the_command_that_redirects_away_from_the_stuck_target() {
        // The deadlock argument, as a test — and the reason hold-forever was
        // rejected.
        let bound = Knobs::default().retry_max as usize;
        let dir = temp("give-up-frees");
        let held = from(3, "stuck", SENDER);
        let mut script: Vec<Reply> = (0..bound)
            .map(|_| Reply::json(200, &result(std::slice::from_ref(&held))))
            .collect();
        script.push(Reply::json(
            200,
            &result(&[from(4, "/use work claude:lead", SENDER)]),
        ));
        let fake = Fake::start(script);
        let api = fake.api();
        // Delivery is refused throughout: the pane never recovers, which is the
        // case hold-forever could not get out of.
        let recorder = Recorder::refusing(Refusal::Transient);
        let mut inbox = Inbox::new(&dir, Knobs::default());
        for _ in 0..bound {
            cycle(&mut inbox, &api, &recorder);
        }
        assert_eq!(
            routing::read_sticky(&inbox.sticky_path()),
            routing::Sticky::Set {
                session: "work".to_owned(),
                agent: routing::ANY_SEAT.to_owned(),
            },
            "nothing has redirected anything yet"
        );

        // THE RELEASE, at the only place it is really observable: the offset
        // this client now ASKS Telegram for.
        let asked = requested_offsets(&fake);
        assert_eq!(
            asked.first().copied(),
            Some(1),
            "the first poll asks from the start: {asked:?}"
        );
        assert!(
            asked.iter().take(bound).all(|offset| *offset == 1),
            "while the update is owed, every poll must re-request IT: {asked:?}"
        );
        assert_eq!(
            *asked.last().unwrap(),
            1,
            "the give-up happens during the last of those polls: {asked:?}"
        );

        let freed = cycle(&mut inbox, &api, &recorder);
        let asked = requested_offsets(&fake);
        assert_eq!(
            *asked.last().unwrap(),
            4,
            "after the give-up the client must ask PAST the stuck update, or the queue is \
             still deadlocked: {asked:?}"
        );
        assert!(freed.failure.is_none(), "{freed:?}");
        assert_eq!(
            routing::read_sticky(&inbox.sticky_path()),
            routing::Sticky::Set {
                session: "work".to_owned(),
                agent: "lead".to_owned(),
            },
            "the /use behind the stuck update must be reachable once the bound released it"
        );
        assert_eq!(load_offset(&inbox.offset_path()).unwrap(), 4);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_hard_refusal_reaches_the_give_up_sooner_than_a_transient_one() {
        // Two refusals are not the same fact.
        let knobs = Knobs::default();
        assert!(
            knobs.hard_retry_max < knobs.retry_max,
            "a hard refusal must not wait as long as a transient one"
        );
        let (dir, recorder, cycles, offset) = poll_repeatedly(
            "give-up-hard",
            Refusal::Hard,
            "to a dead pane",
            knobs.hard_retry_max as usize,
        );
        let gave_up = cycles.last().unwrap();
        assert_eq!(
            (gave_up.routed, gave_up.dropped, gave_up.undelivered),
            (0, 0, 1),
            "the hard bound must have been reached: {gave_up:?}"
        );
        assert_eq!(offset, 3);
        let said = recorder.said.lock().unwrap().clone();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains("pane is gone"),
            "the notice must say WHY it gave up early: {said:?}"
        );
        assert!(
            said[0].contains("to a dead pane"),
            "a hard give-up hands the message back too: {said:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_blocked_episode_belongs_to_one_target_and_ends_with_it_or_after_twelve_quiet_hours() {
        use crate::telegram::blocked;

        let state = temp("blocked-episodes");
        let refusal = |session_id: &str, seat: &str| blocked::Episode {
            session: session_id.to_owned(),
            session_id: session_id.to_owned(),
            seat: seat.to_owned(),
            ..blocked::Episode::default()
        };
        let pair = |session_id: &str, seat: &str| (session_id.to_owned(), seat.to_owned());
        let named = |episodes: Vec<blocked::Episode>| -> Vec<(String, String)> {
            episodes
                .into_iter()
                .map(|episode| (episode.session_id, episode.seat))
                .collect()
        };
        let kept = || {
            let text = std::fs::read_to_string(state.join(blocked::FILE)).unwrap();
            named(blocked::parse_blocked(&text))
        };

        // Each session and seat is its own target; a repeat joins its episode.
        for (session_id, seat) in [("one", "a"), ("one", "b"), ("two", "a"), ("one", "a")] {
            blocked::refused(&state, refusal(session_id, seat)).unwrap();
        }
        assert_eq!(
            kept(),
            [pair("one", "a"), pair("one", "b"), pair("two", "a")]
        );
        // An alarm the chat accepted is told for that target only.
        blocked::told(&state, &refusal("one", "a")).unwrap();
        assert_eq!(
            named(blocked::due(&state, 180)),
            [pair("one", "b"), pair("two", "a")]
        );
        blocked::took(&state, "one", "b").unwrap();
        assert_eq!(kept(), [pair("one", "a"), pair("two", "a")]);
        blocked::restarted(&state, "one").unwrap();
        assert_eq!(kept(), [pair("two", "a")]);
        // Twelve hours after its last refusal the episode still runs; a second
        // later it has ended.
        assert_eq!(named(blocked::due(&state, 12 * 3600)), [pair("two", "a")]);
        assert_eq!(named(blocked::due(&state, 12 * 3600 + 1)), []);
        assert_eq!(kept(), []);
        let _ = std::fs::remove_dir_all(&state);
    }

    /// One owner update dated `date`.
    fn dated(id: i64, text: &str, date: i64) -> String {
        format!(
            r#"{{"update_id":{id},"message":{{"text":{},"date":{date},"from":{{"id":{SENDER}}},
               "chat":{{"id":{CHAT},"type":"private"}}}}}}"#,
            Value::str(text).render()
        )
    }

    /// A lifecycle that records each order and says the seat runs again.
    #[derive(Debug, Default)]
    struct Runs(Mutex<Vec<String>>);

    impl super::Recover for Runs {
        fn restart(&self, order: &super::Restart) -> super::Restarted {
            self.0.lock().unwrap().push(order.input_id.clone());
            super::Restarted {
                done: true,
                text: "runs again".to_owned(),
            }
        }
    }

    /// Two running sessions, `work` the proven orchestrator seat and not first.
    struct Seated;

    impl routing::World for Seated {
        fn running(&self) -> Vec<RunningSession> {
            let work = world().remove(0);
            let other = RunningSession {
                name: "other".to_owned(),
                dir: PathBuf::from("/sessions/other"),
                session_id: "zzz999".to_owned(),
                ..work.clone()
            };
            vec![other, work]
        }

        fn seat(&self) -> routing::Seat {
            routing::Seat::Held {
                name: "work".to_owned(),
                dir: PathBuf::from("/sessions/work"),
            }
        }
    }

    #[test]
    fn a_restart_behind_an_owed_ask_of_the_seat_rearms_that_ask_and_ends_its_episodes_alone() {
        use crate::telegram::blocked;

        let dir = temp("order-rearms");
        let other = blocked::Episode {
            session: "other".to_owned(),
            session_id: "zzz999".to_owned(),
            since: NOW,
            last: NOW,
            ..blocked::Episode::default()
        };
        blocked::refused(&dir, other).unwrap();
        let fake = Fake::start(vec![Reply::json(
            200,
            &result(&[
                dated(7, "do the thing", NOW),
                dated(8, "/orchestrator restart", NOW),
            ]),
        )]);
        let runs = Arc::new(Runs::default());
        let mut inbox = Inbox::new(&dir, Knobs::default()).with_recovery(runs.clone());
        let recorder = Recorder::refusing(Refusal::Transient);
        inbox.poll(&fake.api(), &policy(), &Seated, &recorder, &recorder, NOW);
        assert_eq!(runs.0.lock().unwrap().len(), 1);
        assert!(inbox.attempts.is_none(), "{:?}", inbox.attempts);
        let text = std::fs::read_to_string(dir.join(blocked::FILE)).unwrap();
        let kept = blocked::parse_blocked(&text);
        let ids: Vec<&str> = kept.iter().map(|e| e.session_id.as_str()).collect();
        assert_eq!(ids, ["zzz999"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_unheard_answer_to_an_order_is_offered_once_a_cycle_and_never_acts_twice() {
        let dir = temp("order-unheard");
        let fake = Fake::start(vec![Reply::json(
            200,
            &result(&[dated(8, "/orchestrator restart", NOW)]),
        )]);
        let runs = Arc::new(Runs::default());
        let mut inbox = Inbox::new(&dir, Knobs::default()).with_recovery(runs.clone());
        let recorder = Recorder {
            confirm: Accepted::No,
            ..Recorder::default()
        };
        cycle(&mut inbox, &fake.api(), &recorder);
        assert_eq!(*recorder.said.lock().unwrap(), ["runs again"]);
        assert_eq!(runs.0.lock().unwrap().len(), 1);
        assert_eq!(load_offset(&inbox.offset_path()).unwrap(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_order_acts_up_to_ten_minutes_old_and_past_that_is_refused_with_its_age() {
        let dir = temp("order-age");
        let order = |id, age| result(&[dated(id, "/orchestrator restart", NOW - age)]);
        let fake = Fake::start(vec![
            Reply::json(200, &order(8, 600)),
            Reply::json(200, &order(9, 601)),
            Reply::json(200, &result(&[dated(10, "/orchestrator stop", NOW)])),
        ]);
        let runs = Arc::new(Runs::default());
        let knobs = Knobs {
            stale_before: NOW - 3600,
            ..Knobs::default()
        };
        let mut inbox = Inbox::new(&dir, knobs).with_recovery(runs.clone());
        let recorder = Recorder::default();
        for _ in 0..3 {
            cycle(&mut inbox, &fake.api(), &recorder);
        }
        assert_eq!(runs.0.lock().unwrap().len(), 1);
        let said = recorder.said.lock().unwrap().clone();
        assert_eq!(said.len(), 3, "{said:?}");
        assert_eq!(said[0], "runs again");
        assert_eq!(
            said[1],
            "ae: restart REFUSED — this order is 10 min old. Send /orchestrator restart again. \
             Nothing was changed."
        );
        assert!(
            said[2].starts_with("Usage: /orchestrator restart"),
            "{said:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_attempt_count_belongs_to_one_update_and_resets_when_another_owes() {
        // The counter is keyed by update id.
        let mut inbox = Inbox::new(temp("attempts"), Knobs::default());
        assert_eq!(inbox.attempt(7, "s"), 1);
        assert_eq!(inbox.attempt(7, "s"), 2);
        assert_eq!(inbox.attempt(9, "s"), 1, "a different update starts over");
        assert_eq!(inbox.attempt(9, "s"), 2);
    }

    #[test]
    fn an_unauthorized_update_is_stepped_over_rather_than_held() {
        // The mirror image of the test above, and the reason the two rules are
        // not one: holding on an unauthorized update would let any stranger who
        // finds the bot wedge the bridge forever.
        let dir = temp("cycle-stranger");
        let fake = Fake::start(vec![
            Reply::json(200, &result(&[from(5, "/list", "999")])),
            Reply::json(200, &result(&[])),
        ]);
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let cycled = cycle(&mut inbox, &api, &recorder);
        assert!(cycled.failure.is_none(), "{cycled:?}");
        assert_eq!(
            (cycled.routed, cycled.dropped),
            (0, 1),
            "a policy drop must be counted as a drop and never as a routed message"
        );
        assert_eq!(load_offset(&inbox.offset_path()).unwrap(), 5);
        assert!(recorder.delivered.lock().unwrap().is_empty());
        assert!(
            recorder.said.lock().unwrap().is_empty(),
            "an unauthorized sender must learn nothing about ae"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Poll one hostile response with a known offset already on disk, and hand
    /// back what the cycle did plus where the offset ended up.
    fn hostile(tag: &str, reply: Reply) -> (Cycle, i64) {
        let dir = temp(tag);
        let fake = Fake::one(reply);
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());
        store_offset(&inbox.offset_path(), 5).unwrap();
        let cycled = cycle(&mut inbox, &api, &recorder);
        let offset = load_offset(&inbox.offset_path()).unwrap();
        assert!(
            recorder.delivered.lock().unwrap().is_empty(),
            "a hostile response delivered something"
        );
        std::fs::remove_dir_all(&dir).ok();
        (cycled, offset)
    }

    #[test]
    fn no_hostile_response_advances_the_offset() {
        // The whole "no state advancement on a bad response" rule, one row per
        // shape a public network can produce.
        let deep = format!(
            r#"{{"ok":true,"result":[{}{}]}}"#,
            "[".repeat(70),
            "]".repeat(70)
        );
        let cases = vec![
            ("malformed", Reply::json(200, r#"{"ok":true,"result":"#)),
            ("not-json", Reply::json(200, "<html>nope</html>")),
            ("server-error", Reply::json(500, r#"{"ok":false}"#)),
            ("client-error", Reply::json(400, r#"{"ok":false}"#)),
            (
                "ok-false",
                Reply::json(200, r#"{"ok":false,"description":"no"}"#),
            ),
            (
                "no-result-array",
                Reply::json(200, r#"{"ok":true,"result":{}}"#),
            ),
            ("nested-past-max-depth", Reply::json(200, &deep)),
            (
                "replayed-id",
                Reply::json(
                    200,
                    r#"{"ok":true,"result":[{"update_id":5,"message":{}}]}"#,
                ),
            ),
            (
                "id-below-the-one-we-asked-from",
                Reply::json(
                    200,
                    r#"{"ok":true,"result":[{"update_id":1,"message":{}}]}"#,
                ),
            ),
            (
                "id-too-large-for-i64",
                Reply::json(
                    200,
                    r#"{"ok":true,"result":[{"update_id":99999999999999999999999}]}"#,
                ),
            ),
        ];
        for (index, (label, reply)) in cases.into_iter().enumerate() {
            let (cycled, offset) = hostile(&format!("hostile-{index}"), reply);
            assert!(cycled.failure.is_some(), "{label} was not a failure");
            assert_eq!(offset, 5, "{label} moved the offset");
            assert!(
                !cycled.retry_after.is_zero(),
                "{label} did not ask for a backoff"
            );
        }
    }

    #[test]
    fn the_very_next_update_is_accepted_which_is_the_only_case_that_happens_normally() {
        // THE STEADY STATE, and the one the reversal guard could break without
        // any other test noticing: an id EXACTLY one past the stored offset is
        // what every consecutive Telegram update looks like.
        let dir = temp("steady-state");
        let fake = Fake::one(Reply::json(200, &result(&[from(6, "next", SENDER)])));
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());
        store_offset(&inbox.offset_path(), 5).unwrap();

        let cycled = cycle(&mut inbox, &api, &recorder);
        assert!(cycled.failure.is_none(), "{cycled:?}");
        assert_eq!(cycled.routed, 1);
        assert_eq!(load_offset(&inbox.offset_path()).unwrap(), 6);
        assert!(
            fake.requests()[0].body.contains(r#""offset":6"#),
            "the poll must ask from one past what it stored: {}",
            fake.requests()[0].body
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_id_too_large_for_i64_is_kept_verbatim_rather_than_overflowed() {
        // The design's requirement, on the fields where `Value::Raw` is
        // REACHABLE: a chat or sender id past `i64` survives as the text it was
        // written as, is compared as text, and simply fails to match.
        let huge = "99999999999999999999999";
        let update = json::parse(&format!(
            r#"{{"update_id":4,"message":{{"text":"hi","from":{{"id":{huge}}},
               "chat":{{"id":{huge},"type":"private"}}}}}}"#
        ))
        .unwrap();
        let message = Update::parse(&update).unwrap().message.unwrap();
        assert_eq!(message.from_id, huge, "the id was not kept verbatim");
        assert_eq!(message.chat_id, huge);
        assert!(!policy().admits(&message));
        // And an allow-list that literally names it still fails the chat check,
        // so a verbatim id is not a way in.
        let permissive = Policy::new(CHAT_ID, vec![huge.to_owned()]);
        assert!(!permissive.admits(&message));
    }

    #[test]
    fn a_command_whose_effect_cannot_be_written_is_held_rather_than_reported_done() {
        // `/use clear` that cannot remove the file has NOT cleared anything.
        let dir = temp("clear-fails");
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let recorder = Recorder::default();
        durable_write(&inbox.sticky_path(), "work\tcodex:dev\n").unwrap();

        let handled = with_unwritable_dir(&dir, || {
            run(&mut inbox, &[&update("/use clear")], &recorder)
        });
        assert!(
            matches!(handled[0], super::Handled::Owed(_)),
            "a clear that did not happen must stay owed"
        );
        assert!(inbox.sticky_path().is_file(), "the override is still there");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_offset_errors_say_which_step_failed_and_keep_their_cause() {
        use super::OffsetError;
        use std::error::Error as _;

        let unrecognised = OffsetError::Unrecognised;
        assert_eq!(
            unrecognised.to_string(),
            "telegram offset: unrecognised contents"
        );
        assert!(unrecognised.source().is_none());
        let not_regular = OffsetError::NotRegular(PathBuf::from("/x/tg_offset"));
        assert!(
            not_regular.to_string().contains("/x/tg_offset")
                && not_regular.to_string().contains("not a regular file"),
            "{not_regular}"
        );
        let unwritten =
            OffsetError::NotWritten(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(
            unwritten
                .to_string()
                .starts_with("telegram offset: not written: ")
        );
        assert!(
            unwritten.source().is_some(),
            "a wrapped io error must stay reachable, or the cause is lost"
        );
        let unreadable =
            OffsetError::Unreadable(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(
            unreadable
                .to_string()
                .starts_with("telegram offset: unreadable: ")
        );
        assert!(unreadable.source().is_some());
    }

    #[test]
    fn a_batch_that_goes_backwards_stops_at_the_reversal_and_keeps_what_it_earned() {
        // The mixed case the single-update table cannot show: the first update
        // is genuinely new and IS routed and checkpointed; the second replays
        // an id below it.
        let dir = temp("reversal");
        let fake = Fake::one(Reply::json(
            200,
            &result(&[from(9, "first", SENDER), from(7, "backwards", SENDER)]),
        ));
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let cycled = cycle(&mut inbox, &api, &recorder);
        assert_eq!(cycled.failure, Some(CycleFailure::Malformed), "{cycled:?}");
        assert_eq!(cycled.routed, 1, "the legitimate update must still count");
        assert_eq!(
            recorder.delivered.lock().unwrap().len(),
            1,
            "the reversed update must not be delivered"
        );
        assert_eq!(
            load_offset(&inbox.offset_path()).unwrap(),
            9,
            "the offset must keep what it earned and never move backwards"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_oversized_body_is_capped_while_it_streams_and_the_offset_stays_put() {
        // Two shapes, and the difference is the point: one declares nothing and
        // streams forever, the other declares a length far past the cap.
        let endless = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (cycled, offset) = hostile(
            "oversized-chunked",
            Reply::Chunked {
                chunk: "x".repeat(8 * 1024),
                chunks: 4_096,
                written: std::sync::Arc::clone(&endless),
            },
        );
        assert!(cycled.failure.is_some(), "{cycled:?}");
        assert_eq!(offset, 5);

        let streamed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (declared, offset) = hostile(
            "oversized-declared",
            Reply::Oversized {
                declared: 64 * 1024 * 1024,
                written: std::sync::Arc::clone(&streamed),
            },
        );
        assert!(declared.failure.is_some(), "{declared:?}");
        assert_eq!(offset, 5);
        assert!(
            streamed.load(std::sync::atomic::Ordering::Relaxed) < 64 * 1024 * 1024,
            "the whole declared body was streamed before the cap fired"
        );
    }

    #[test]
    fn the_token_is_in_the_url_and_in_nothing_this_cycle_can_print() {
        // The proof has to show both halves: that the secret really IS in the
        // request path (so the assertion below is about something), and that no
        // rendering of any failure this cycle produces carries it.
        let dir = temp("token");
        let fake = Fake::one(Reply::json(500, r#"{"ok":false}"#));
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let cycled = cycle(&mut inbox, &api, &recorder);
        let asked = fake.requests();
        assert!(
            asked[0].path.contains(crate::telegram::tests::FAKE_TOKEN),
            "the fake never saw the token; this test is not testing anything"
        );
        assert!(asked[0].path.ends_with("/getUpdates"), "{}", asked[0].path);
        let shown = cycled.failure.map(|failure| failure.to_string()).unwrap();
        assert!(
            !shown.contains(crate::telegram::tests::FAKE_TOKEN),
            "{shown}"
        );
        assert!(!shown.contains("http"), "{shown}");
        assert!(shown.starts_with("POST getUpdates: "), "{shown}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_long_poll_never_asks_telegram_to_outlast_the_agents_own_ceiling() {
        // The relationship, not the number: a wait longer than the agent's
        // receive timeout would end every quiet poll as our own timeout, and the
        // loop would back off on its most normal outcome.
        let dir = temp("long-poll");
        let fake = Fake::one(Reply::json(200, &result(&[])));
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(
            &dir,
            Knobs {
                long_poll: std::time::Duration::from_mins(10),
                ..Knobs::default()
            },
        );
        cycle(&mut inbox, &api, &recorder);
        assert!(
            fake.requests()[0].body.contains(r#""timeout":10"#),
            "the long poll was not clamped: {}",
            fake.requests()[0].body
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_poll_asks_only_for_messages_and_a_bounded_number_of_them() {
        let dir = temp("shape");
        let fake = Fake::one(Reply::json(200, &result(&[])));
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());
        cycle(&mut inbox, &api, &recorder);
        let asked = fake.requests();
        assert_eq!(asked[0].method, "POST");
        assert_eq!(
            asked[0].content_type.as_deref(),
            Some("application/json"),
            "{:?}",
            asked[0].content_type
        );
        for expected in [
            r#""limit":10"#,
            r#""allowed_updates":["message"]"#,
            r#""offset":1"#,
        ] {
            assert!(asked[0].body.contains(expected), "{}", asked[0].body);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_empty_allow_list_never_reaches_the_network_at_all() {
        // The allow-list as a WIRE fact, not only a predicate: an outbound-only
        // bridge must not be long-polling.
        let dir = temp("outbound-only");
        let fake = Fake::one(Reply::json(200, &result(&[from(1, "hi", SENDER)])));
        let api = fake.api();
        let recorder = Recorder::default();
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let cycled = inbox.poll(
            &api,
            &Policy::new(CHAT_ID, Vec::new()),
            &world(),
            &recorder,
            &recorder,
            NOW,
        );
        assert!(cycled.failure.is_none());
        assert!(
            fake.requests().is_empty(),
            "an outbound-only bridge polled anyway"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_offset_round_trips_and_an_absent_one_is_zero_rather_than_an_error() {
        let dir = temp("offset");
        let path = dir.join("tg_offset");
        assert_eq!(load_offset(&path).unwrap(), 0, "absence is a fresh start");
        store_offset(&path, 4_242).unwrap();
        assert_eq!(load_offset(&path).unwrap(), 4_242);
        // One decimal line, so a file written by an older bridge is inherited
        // rather than ignored.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "4242\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_damaged_offset_is_refused_rather_than_read_as_zero() {
        // Falling back to 0 would ask Telegram for its whole retained backlog
        // — a wholesale replay, which is exactly the bound this module promises
        // not to break.
        for junk in ["", "  ", "-1\n", "12x\n", "nine\n", "1 2\n"] {
            assert_eq!(parse_offset(junk), None, "{junk:?}");
        }
        assert_eq!(parse_offset(" 77\n"), Some(77));
        let dir = temp("damaged");
        let path = dir.join("tg_offset");
        std::fs::write(&path, "not-a-number\n").unwrap();
        assert!(load_offset(&path).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_update_id_too_large_for_this_machine_refuses_the_update_without_panicking() {
        // `crate::json` keeps the literal verbatim rather than overflowing it,
        // which is what makes a refusal possible instead of a wrapped number
        // being checkpointed as a position.
        let huge = json::parse(r#"{"update_id":99999999999999999999999}"#).unwrap();
        assert!(matches!(huge.get("update_id"), Some(Value::Raw(_))));
        assert_eq!(Update::parse(&huge), None);
        // i64::MAX itself is holdable, and the offset arithmetic saturates.
        let max = json::parse(r#"{"update_id":9223372036854775807}"#).unwrap();
        assert_eq!(Update::parse(&max).unwrap().id, i64::MAX);
        assert_eq!(i64::MAX.saturating_add(1), i64::MAX);
    }

    #[test]
    fn a_string_id_is_not_a_number_and_never_matches_the_allow_list() {
        let update = json::parse(
            r#"{"update_id":1,"message":{"text":"hi","from":{"id":"42"},
                "chat":{"id":"-1001234567890","type":"private"}}}"#,
        )
        .unwrap();
        let parsed = Update::parse(&update).unwrap();
        let message = parsed.message.unwrap();
        assert_eq!(message.from_id, "", "a quoted id must not become an id");
        assert!(!policy().admits(&message));
    }

    #[test]
    fn the_trust_predicate_needs_all_four_of_its_conditions() {
        // Each of these is one door, and each must close alone.
        let good = message("hello");
        assert!(policy().admits(&good));
        let mut wrong_chat = good.clone();
        wrong_chat.chat_id = "-100999".to_owned();
        let mut group = good.clone();
        group.chat_type = "group".to_owned();
        let mut stranger = good.clone();
        stranger.from_id = "7".to_owned();
        let mut not_numeric = good.clone();
        not_numeric.from_id = "4 2".to_owned();
        let mut nameless = good.clone();
        nameless.from_id = String::new();
        for (label, bad) in [
            ("wrong chat", wrong_chat),
            ("group chat", group),
            ("sender not on the allow-list", stranger),
            ("non-numeric sender", not_numeric),
            ("no sender", nameless),
        ] {
            assert!(!policy().admits(&bad), "{label} was admitted");
        }
    }

    #[test]
    fn an_empty_allow_list_is_an_outbound_only_bridge_and_not_a_permissive_one() {
        // The allow-list gate.
        let off = Policy::new(CHAT_ID, Vec::new());
        assert!(!off.enabled());
        assert!(!off.admits(&message("hello")));
    }

    fn run(inbox: &mut Inbox, updates: &[&str], recorder: &Recorder) -> Vec<super::Handled> {
        let world = world();
        updates
            .iter()
            .map(|raw| {
                let value = json::parse(raw).unwrap();
                let update = Update::parse(&value).unwrap();
                inbox.handle(&update, &policy(), &world, recorder, recorder, NOW)
            })
            .collect()
    }

    fn update(text: &str) -> String {
        format!(
            r#"{{"update_id":1,"message":{{"text":{},"date":{NOW},"from":{{"id":42}},
               "chat":{{"id":-1001234567890,"type":"private"}}}}}}"#,
            Value::str(text).render()
        )
    }

    #[test]
    fn an_authorized_plain_message_asks_the_selected_sessions_shared_chat() {
        let dir = temp("route");
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let recorder = Recorder::default();
        let handled = run(&mut inbox, &[&update("do the thing")], &recorder);
        assert!(matches!(handled[0], super::Handled::Routed));
        let id = Origin {
            update_id: 1,
            date: NOW,
            from_id: SENDER.to_owned(),
        }
        .request_id();
        let delivered = recorder.delivered.lock().unwrap().clone();
        assert_eq!(
            delivered,
            vec![(
                PathBuf::from("/sessions/work"),
                String::new(),
                "do the thing".to_owned(),
                id,
            )]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_refused_delivery_leaves_the_update_owed_and_the_chat_is_told_nothing_yet() {
        // Inside the bound a refusal is LOGGED, not announced: the
        // cycle carries the failure and the chat stays quiet, because a bridge
        // that narrates every retry of a wedged pane is a chat nobody reads.
        let dir = temp("owed");
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let recorder = Recorder::refusing(Refusal::Transient);
        let handled = run(&mut inbox, &[&update("hello")], &recorder);
        assert!(
            matches!(handled[0], super::Handled::Owed(_)),
            "a refused delivery must stay owed, not be reported and dropped"
        );
        assert!(
            recorder.said.lock().unwrap().is_empty(),
            "a refusal inside the bound must not announce itself"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn both_session_verbs_ask_the_named_lead_pair_seat_in_the_shared_chat() {
        // `/session <ref> send|ask <seat> <msg>` keeps its spelling, and both
        // are one tracked chat ask: the answer is the route back to the chat.
        let dir = temp("verb");
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let recorder = Recorder::default();
        let handled = run(
            &mut inbox,
            &[
                &update("/session work ask lead please review"),
                &update("/session work send claude:lead just telling you"),
            ],
            &recorder,
        );
        assert!(matches!(handled[0], super::Handled::Routed));
        let delivered = recorder.delivered.lock().unwrap().clone();
        let seats: Vec<&str> = delivered.iter().map(|ask| ask.1.as_str()).collect();
        assert_eq!(seats, ["lead", "lead"]);
        let said = recorder.said.lock().unwrap().clone();
        assert!(
            said[0].contains("asked lead in work"),
            "the acknowledgement names the seat and the session: {said:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_unauthorized_update_is_dropped_silently_and_owes_nothing() {
        let dir = temp("stranger");
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let recorder = Recorder::default();
        let hostile = r#"{"update_id":9,"message":{"text":"/list","from":{"id":666},
            "chat":{"id":-1001234567890,"type":"private"}}}"#;
        let handled = run(&mut inbox, &[hostile], &recorder);
        assert!(
            matches!(handled[0], super::Handled::Dropped),
            "a policy drop must be REPORTED as a drop, not counted as a routed message"
        );
        assert!(
            recorder.said.lock().unwrap().is_empty(),
            "an unauthorized sender must learn nothing"
        );
        assert!(recorder.delivered.lock().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn use_writes_the_override_and_clear_removes_it() {
        // Through the real files.
        let dir = temp("use");
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let recorder = Recorder::default();
        run(&mut inbox, &[&update("/use work claude:lead")], &recorder);
        assert_eq!(
            std::fs::read_to_string(inbox.sticky_path()).unwrap(),
            "work\tlead\n",
            "the override must record the seat's bare name"
        );
        // And it takes effect.
        run(&mut inbox, &[&update("ping")], &recorder);
        let delivered = recorder.delivered.lock().unwrap().clone();
        assert_eq!(delivered.last().unwrap().1, "lead");

        run(&mut inbox, &[&update("/use clear")], &recorder);
        assert!(!inbox.sticky_path().is_file());
        run(&mut inbox, &[&update("ping again")], &recorder);
        assert_eq!(
            recorder.delivered.lock().unwrap().len(),
            1,
            "with no seat to default to a plain message asks no chat"
        );
        let said = recorder.said.lock().unwrap().clone();
        assert!(
            said.last()
                .unwrap()
                .to_lowercase()
                .contains("no orchestrator seat is recorded"),
            "{said:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clearing_an_override_that_is_not_there_is_success_and_not_a_hold() {
        let dir = temp("clear-absent");
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let recorder = Recorder::default();
        let handled = run(&mut inbox, &[&update("/use clear")], &recorder);
        assert!(matches!(handled[0], super::Handled::Routed));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_cycle_reports_its_own_backoff_and_a_quiet_one_asks_for_none() {
        let dir = temp("backoff");
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let first = inbox.failed(CycleFailure::Malformed);
        assert_eq!(first.retry_after, crate::telegram::backoff_delay(1));
        let second = inbox.failed(CycleFailure::Malformed);
        assert_eq!(second.retry_after, crate::telegram::backoff_delay(2));
        assert_eq!(
            Inbox::quiet(),
            Cycle {
                routed: 0,
                dropped: 0,
                undelivered: 0,
                failure: None,
                retry_after: std::time::Duration::ZERO,
            }
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
