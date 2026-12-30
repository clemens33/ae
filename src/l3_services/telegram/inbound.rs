//! The inbound half: one `getUpdates` long poll, routed, then checkpointed.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use super::claim::{self, Claim};
use super::guard::{self, UNBOOKED};
use super::routing::{self, Inbound, Route, RunningSession, Target, World};
use super::{
    Api, ApiFailure, NotRegular, append_private, backoff_delay, blocked, durable_write,
    read_regular_file,
};
use crate::json::Value;

/// The machine-global directory the bridge keeps its state in, under `AE_HOME`.
pub const STATE_DIR: &str = "telegram";

/// The file the durable update offset lives in.
pub const OFFSET_FILE: &str = "tg_offset";

/// The file of old messages. A retry checks it before appending.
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
    /// An unambiguous original. Edits can never carry an action.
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
    /// The sender cannot claim these words as their own.
    pub foreign: bool,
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
        let id = match member(value, "update_id")? {
            Value::Num(id) => *id,
            // EVERYTHING ELSE IS A REFUSAL, including [`Value::Raw`].
            _ => return None,
        };
        Some(Self {
            id,
            message: envelope(value).and_then(|(original, _)| Message::parse(original)),
        })
    }
}

// A collision authorizes neither path. Only the first slot ever becomes
// Update.message, including in the restart scan and the album pass.
fn envelope(value: &Value) -> Option<(&Value, &Value)> {
    let original = member(value, "message")?;
    let edit = member(value, "edited_message")?;
    (original == &Value::Null || edit == &Value::Null).then_some((original, edit))
}

// Missing or null means absent. A repeated key proves neither absence nor a value.
pub(super) fn member<'a>(object: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Obj(fields) = object else {
        return None;
    };
    let mut hits = fields.iter().filter(|(name, _)| name == key);
    let first = hits.next().map_or(&Value::Null, |(_, value)| value);
    hits.next().is_none().then_some(first)
}

fn own_forward(message: &Value, id: &str) -> Option<bool> {
    let origin = member(message, "forward_origin")?;
    let sender = member(origin, "sender_user")?;
    let old = member(message, "forward_from")?;
    Some(
        member(origin, "type")?.as_str() == Some("user")
            && number_text(member(sender, "id")?)? == id
            && (old == &Value::Null || number_text(member(old, "id")?)? == id)
            && member(message, "forward_from_chat")? == &Value::Null
            && member(message, "via_bot")? == &Value::Null
            && matches!(
                member(message, "forward_date")?,
                Value::Null | Value::Num(_)
            ),
    )
}

impl Message {
    /// Read the `message` object.
    fn parse(value: &Value) -> Option<Self> {
        let from_id = number_text(member(member(value, "from")?, "id")?).unwrap_or_default();
        let relayed = RELAY_MARKS
            .iter()
            .any(|key| member(value, key) != Some(&Value::Null));
        let chat = member(value, "chat");
        Some(Self {
            foreign: relayed && own_forward(value, &from_id) != Some(true),
            from_id,
            chat_id: chat
                .and_then(|chat| member(chat, "id"))
                .and_then(number_text)
                .unwrap_or_default(),
            chat_type: chat
                .and_then(|chat| member(chat, "type"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            text: value.get_str("text").unwrap_or_default().to_owned(),
            reply_to: reply_text(value),
            date: match value.get("date") {
                Some(Value::Num(date)) => *date,
                _ => 0,
            },
            relayed,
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

    /// Only a chat that preserves the forward mark can accept these words.
    fn submit_forwarded(&self, _: &Target, _: &str, _: &Origin) -> Submitted {
        Submitted::No(Refusal::Hard, "cannot mark forwarded text".to_owned())
    }

    /// A swipe's display context travels separately from the owner's words.
    fn submit_reply(
        &self,
        target: &Target,
        text: &str,
        origin: &Origin,
        _quote: &str,
    ) -> (Submitted, Option<String>) {
        self.submit_with_draft(target, text, origin, false)
    }

    /// Also return the routed seat when a draft prevented this submission.
    fn submit_with_draft(
        &self,
        target: &Target,
        text: &str,
        origin: &Origin,
        forwarded: bool,
    ) -> (Submitted, Option<String>) {
        let result = if forwarded {
            self.submit_forwarded(target, text, origin)
        } else {
            self.submit(target, text, origin)
        };
        (result, None)
    }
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
    /// The pane holds the paste and ae pressed no Enter.
    Held { id: String, seat: String },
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
    /// Record one checkpoint in the bridge pane, independently of phone delivery.
    fn checkpoint(&self, _id: i64, _class: &'static str) {}

    /// Add the reason, decision id and option of a validated board command.
    fn decision_checkpoint(&self, id: i64, class: &'static str, _detail: &str) {
        self.checkpoint(id, class);
    }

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
}

impl fmt::Display for CycleFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(failure) => write!(f, "{failure}"),
            Self::Offset(why) => f.write_str(why),
            Self::Malformed => f.write_str("getUpdates: a result this reader cannot frame"),
            Self::Undelivered(what) => write!(f, "undelivered: {what}"),
        }
    }
}

/// What one update's handling produced.
enum Handled {
    /// The platform accepted a routing refusal.
    Refused,
    /// The update produced its effect: delivered, or answered.
    Routed,
    /// Dropped by policy, or carrying nothing to route.
    Dropped,
    /// Sent before the cutoff: kept, not acted on.
    Stale,
    /// The owner's restart order, still to be carried out.
    Order(Order),
    /// The ask landed, but the guard could not save it. Replay the same id.
    Unbooked,
    /// The update is still owed.
    Owed(Owing),
    /// A decision command carries only its validated fields to the checkpoint.
    Decision(&'static str, String),
    DecisionOwed(Owing, String),
}

impl Handled {
    fn decision(self, detail: String) -> Self {
        match self {
            Self::Owed(owing) => Self::DecisionOwed(owing, detail),
            Self::Refused => Self::Decision("refused", detail),
            Self::Routed => Self::Decision("routed", detail),
            other => other,
        }
    }

    /// Count a durable advance and log only the outcome and validated command fields.
    fn checkpoint(&self, chat: &dyn Chat, id: i64, cycle: &mut Cycle, gave_up: bool) {
        let class = match self {
            // An order and an unbooked ask have already been resolved here.
            Self::Routed | Self::Order(_) | Self::Unbooked => {
                cycle.routed += 1;
                "routed"
            }
            Self::Refused => {
                cycle.routed += 1;
                "refused"
            }
            Self::Stale | Self::Dropped => {
                cycle.dropped += 1;
                "ignored"
            }
            Self::Decision(class, _) => {
                cycle.routed += 1;
                class
            }
            Self::Owed(_) | Self::DecisionOwed(..) => {
                debug_assert!(gave_up, "an owed update was checkpointed inside its bound");
                cycle.undelivered += 1;
                "given-up"
            }
        };
        match self {
            Self::Decision(_, detail) | Self::DecisionOwed(_, detail) => {
                chat.decision_checkpoint(id, class, detail);
            }
            _ => chat.checkpoint(id, class),
        }
    }
}

/// Skip the route on the first line but keep a board card's decision title.
fn reply_context(message: &str) -> Option<String> {
    let (header, body) = message.split_once('\n').unwrap_or((message, ""));
    let text = match header.split_once("] ")?.1.split_once(" Decision ") {
        Some((_, id)) => format!("Decision {id} {body}"),
        None => body.to_owned(),
    };
    (!text.trim().is_empty()).then_some(text)
}

/// The order an update gives.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Order {
    /// The update that gives it.
    origin: Origin,
    /// Whether it was forwarded or sent through a bot.
    relayed: bool,
    foreign: bool,
    quote: Option<String>,
    receipt: Option<String>,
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
            foreign: message.foreign,
            quote: None,
            receipt: None,
        }
    }
}

/// An update that did not land, and everything a give-up notice would need.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Owing {
    /// What refused delivery, or the notice itself for content without text.
    target: String,
    /// Empty for a fixed handback, otherwise the message to return.
    text: String,
    /// Which bound applies.
    refusal: Refusal,
    /// What the delivery said of its refusal, for an ask a chat did not take.
    why: Option<Declined>,
    /// The session id of that chat, empty when what is owed is no ask.
    session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Declined {
    said: String,
    draft_seat: Option<String>,
}

/// Only the delivery's typed refusal can identify a blocked input box.
pub(super) fn draft_seat(wait: Option<crate::tracked::WaitClass>, seat: String) -> Option<String> {
    (wait == Some(crate::tracked::WaitClass::Draft)).then_some(seat)
}

/// How many times the CURRENTLY owed update has been attempted.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Attempts {
    id: i64,
    count: u32,
    draft_told: bool,
    /// The session id of the chat the update asks, empty when it asks none.
    session_id: String,
}

impl Attempts {
    /// One notice on the first occupied hold, even if an earlier attempt
    /// waited for a different reason. A final refusal has its own notice.
    fn tell_draft(&mut self, owing: &Owing, chat: &dyn Chat) {
        if !self.draft_told
            && let Some(seat) = owing.why.as_ref().and_then(|why| why.draft_seat.as_ref())
        {
            let help = crate::tracked::DRAFT_HELP;
            chat.say(&format!(
                "Message queued for {seat} in {} — {help}",
                owing.target
            ));
            self.draft_told = true;
        }
    }
}

/// The inbound loop's state: the paths it works between, and its failure
/// streak.
#[derive(Debug)]
pub struct Inbox {
    pub(super) board: Option<(PathBuf, super::scope::Scope)>,
    state: PathBuf,
    quota: Option<(PathBuf, PathBuf, PathBuf)>,
    knobs: Knobs,
    /// The actual batch size also decides when to look past a held update.
    primary_limit: u32,
    unread_since: Option<i64>,
    outage_told: bool,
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
            board: None,
            primary_limit: knobs.limit,
            knobs,
            unread_since: None,
            outage_told: false,
            failures: 0,
            attempts: None,
            stale_told: false,
            recovery: None,
            ahead: BTreeSet::new(),
            alarmed: BTreeSet::new(),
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
        if let Some(since) = self.unread_since {
            if !self.outage_told && now.saturating_sub(since) >= 600 {
                self.outage_told = chat.say_confirmed(READ_ALARM) == Accepted::Yes;
            }
        } else {
            // Restore only AFTER lookahead has seen the actual primary limit.
            self.primary_limit = self.knobs.limit;
            self.outage_told = false;
        }
        // Whatever the cycle came to: a block outlives the update that met it.
        self.raise_alarms(chat, now);
        cycle
    }

    /// Frame the entire primary response before a held delivery can hide a bad tail.
    /// A valid prefix still earns its checkpoints, but never proves recovery alone.
    fn primary(&self, api: &Api) -> Result<(Vec<Value>, Vec<Update>), CycleFailure> {
        let mut previous = load_offset(&self.offset_path())
            .map_err(|why| CycleFailure::Offset(why.to_string()))?;
        let rows = api
            .get_updates(
                previous.saturating_add(1),
                self.primary_limit,
                self.knobs.long_poll,
            )
            .map_err(CycleFailure::Api)?;
        let prefix = rows
            .iter()
            .map_while(|row| {
                let update = Update::parse(row)?;
                if update.id <= previous {
                    return None;
                }
                previous = update.id;
                Some(update)
            })
            .collect();
        Ok((rows, prefix))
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
        let (rows, prefix) = match self.primary(api) {
            Ok(batch) => batch,
            Err(failure) => {
                if let CycleFailure::Api(why) = &failure
                    && why.kind == super::SendFailure::TooLarge
                {
                    self.primary_limit = 1;
                }
                self.unread_since.get_or_insert(now);
                return self.failed(failure);
            }
        };
        let malformed = prefix.len() != rows.len();
        if malformed {
            self.unread_since.get_or_insert(now);
        } else {
            // Even an empty response or a still-owed delivery proves we can read.
            self.unread_since = None;
        }
        let updates = &rows[..prefix.len()];

        let mut cycle = Self::quiet();
        let notices = media_notices(updates, policy);
        for (index, (value, update)) in updates.iter().zip(prefix).enumerate() {
            let handled = if self.ahead.remove(&update.id) {
                // Answered while an earlier update was still owed.
                Handled::Routed
            } else if let Some((_, edit)) = envelope(value)
                && ["text", "caption"]
                    .iter()
                    .any(|key| member(edit, key).and_then(Value::as_str).is_some())
                && let Some(message) = Message::parse(edit)
                && policy.admits(&message)
            {
                // Bypass the old-message archive, including for edits of old originals.
                confirm_refusal(chat, EDIT_NOTICE, String::new())
            } else if let Some(&(kind, caption)) = notices.get(&index) {
                confirm_notice(chat, &media_line(kind, caption), String::new())
            } else {
                match self.handle(&update, policy, world, send, chat, now) {
                    Handled::Stale if !self.stale_told => {
                        let text = update.message.map_or_else(String::new, |m| m.text);
                        let result = confirm_notice(chat, STALE_NOTICE, text);
                        self.stale_told = matches!(result, Handled::Stale);
                        result
                    }
                    Handled::Order(order) => self.carry_out(&order, world, chat, now),
                    Handled::Unbooked => {
                        let tries = self.attempt(update.id, "");
                        let limit = self.knobs.retry_max.max(1);
                        if tries < limit {
                            self.look_ahead(updates, api, policy, world, chat, (update.id, now));
                            let failure = CycleFailure::Offset(UNBOOKED.to_owned());
                            return self.failed_after(cycle, failure);
                        }
                        if tries == limit && chat.say_confirmed(UNBOOKED) == Accepted::No {
                            api.unbooked.fetch_add(1, Relaxed);
                        }
                        Handled::Routed
                    }
                    handled => handled,
                }
            };
            let mut gave_up = false;
            if let Handled::Owed(owing) | Handled::DecisionOwed(owing, _) = &handled {
                if !self.hand_back(owing, update.id, chat) {
                    self.look_ahead(updates, api, policy, world, chat, (update.id, now));
                    return self
                        .failed_after(cycle, CycleFailure::Undelivered(owing.target.clone()));
                }
                gave_up = true;
            }
            // THE ADVANCE IS THE CHECKPOINT, and it happens BEFORE the next
            // update is looked at.
            if let Err(why) = store_offset(&self.offset_path(), update.id) {
                return self.failed_after(cycle, CycleFailure::Offset(why.to_string()));
            }
            handled.checkpoint(chat, update.id, &mut cycle, gave_up);
        }
        if malformed {
            return self.failed_after(cycle, CycleFailure::Malformed);
        }
        self.failures = 0;
        cycle.retry_after = Duration::ZERO;
        cycle
    }

    /// Advance only once the seat has exhausted its retries and the owner has the message back.
    fn hand_back(&mut self, owing: &Owing, id: i64, chat: &dyn Chat) -> bool {
        let attempts = self.attempt(id, &owing.session_id);
        let bound = match owing.refusal {
            Refusal::Transient => self.knobs.retry_max,
            Refusal::Hard => self.knobs.hard_retry_max,
        };
        if attempts < bound {
            if let Some(attempt) = &mut self.attempts {
                attempt.tell_draft(owing, chat);
            }
            return false;
        }
        if chat.say_confirmed(&give_up_notice(owing, attempts)) == Accepted::No {
            return false;
        }
        self.attempts = None;
        true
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
        // Keep old text before telling the owner. Never act on it.
        if message.date < self.knobs.stale_before {
            let kept = keep_stale(&self.state.join(STALE_FILE), update.id, message);
            return match kept {
                Ok(()) => Handled::Stale,
                Err(_) => Handled::Owed(Owing {
                    target: "the stale-message log (it could not be read or written)".to_owned(),
                    text: message.text.clone(),
                    refusal: Refusal::Transient,
                    why: None,
                    session_id: String::new(),
                }),
            };
        }
        let sessions = world.running();
        let sticky = routing::read_sticky(&self.sticky_path());
        let holder = world.seat();
        let mut order = Order::of(update.id, message);
        let tap = super::decide::route(message, &sessions, &holder, &order.origin);
        if let Some(tap) = tap {
            order.receipt = tap.receipt;
            return self
                .execute(tap.route, order, (&holder, &sessions), send, chat, now)
                .decision(tap.detail);
        }
        let route = if message.foreign && !routing::is_restart(&message.text) {
            routing::sticky_route(&message.text, &sessions, &sticky, &holder)
        } else {
            let input = Inbound {
                text: &message.text,
                reply_to: message.reply_to.as_deref(),
            };
            routing::decide(input, &sessions, &sticky, &holder, now)
        };
        let reply = matches!(route, Route::Chat { chosen, .. } if chosen == routing::Chosen::Reply);
        if reply && !order.relayed {
            order.quote = message.reply_to.as_deref().and_then(reply_context);
        }
        self.execute(route, order, (&holder, &sessions), send, chat, now)
    }

    /// Perform one decided route.
    fn execute(
        &self,
        route: Route,
        order: Order,
        (holder, sessions): (&routing::Seat, &[RunningSession]),
        send: &dyn Submit,
        chat: &dyn Chat,
        now: i64,
    ) -> Handled {
        match route {
            Route::Restart => Handled::Order(order),
            Route::Board { backlog } => {
                let rows =
                    super::bridge::board_reply(self.board.as_ref(), holder, sessions, backlog, now);
                answer_board(
                    chat,
                    rows.unwrap_or_else(|why| vec![why.to_owned()]),
                    backlog,
                )
            }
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
            Route::Refused { notice, text } => confirm_refusal(chat, &notice, text),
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
            Route::Chat { target, text, .. } => {
                let role = matches!(holder, routing::Seat::Held { dir, .. } if *dir == target.dir);
                self.ask(target, text, &order, role, (send, chat), now)
            }
        }
    }

    /// Ask `target` for `text`, and keep its blocked episode.
    fn ask(
        &self,
        target: Target,
        text: String,
        order: &Order,
        role: bool,
        (send, chat): (&dyn Submit, &dyn Chat),
        now: i64,
    ) -> Handled {
        let session = target.session.clone();
        let seat = target.seat.clone().unwrap_or_default();
        let (submitted, draft_seat) = match &order.quote {
            Some(quote) => send.submit_reply(&target, &text, &order.origin, quote),
            None => send.submit_with_draft(&target, &text, &order.origin, order.foreign),
        };
        if let Submitted::Sent { id, seat: to, .. }
        | Submitted::Held { id, seat: to }
        | Submitted::Unconfirmed { id, seat: to }
        | Submitted::Replayed { id, seat: to } = &submitted
        {
            let _ = blocked::took(&self.state, &target.session_id, &seat);
            if role
                && target.pair.first() == Some(to)
                && guard::book(&self.state, &target.session_id, id, guard::clock()).is_err()
            {
                return Handled::Unbooked;
            }
        }
        if let Some(choice) = &order.receipt {
            let result = match &submitted {
                Submitted::Sent { .. } => Some(("sent", "Sent")),
                Submitted::Held { .. } => Some(("held", crate::deliver::HELD_PASTE)),
                Submitted::Unconfirmed { .. } => Some(("unconfirmed", "Submit not confirmed.")),
                Submitted::Replayed { .. } => {
                    Some(("replayed", "You already asked. ae skipped the duplicate."))
                }
                Submitted::No(..) => None,
            };
            if let Some((status, line)) = result {
                chat.say(&format!("{line} {choice}"));
                return Handled::Decision("routed", format!("{status} {text}"));
            }
        }
        let said = match submitted {
            Submitted::Sent { id, seat, note } => {
                let note = note.map(|note| format!(" — {note}")).unwrap_or_default();
                format!("→ asked {seat} in {session} ({id}){note}")
            }
            Submitted::Held { id, seat } => {
                format!(
                    "→ {seat} in {session} ({id}): {}",
                    crate::deliver::HELD_PASTE
                )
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
                    why: Some(Declined {
                        said: why,
                        draft_seat,
                    }),
                    session_id: target.session_id,
                });
            }
        };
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
        let full = u32::try_from(fetched.len()).is_ok_and(|count| count >= self.primary_limit);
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
        let (count, draft_told) = match &self.attempts {
            Some(prior) if prior.id == id => (prior.count.saturating_add(1), prior.draft_told),
            _ => (1, false),
        };
        self.attempts = Some(Attempts {
            id,
            count,
            draft_told,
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

/// An album owes a notice at its first admitted update, even if a later item has the caption.
fn media_notices(updates: &[Value], policy: &Policy) -> BTreeMap<usize, (&'static str, bool)> {
    let mut albums = BTreeMap::new();
    let mut notices = BTreeMap::new();
    for (index, value) in updates.iter().enumerate() {
        let Some((raw, _)) = envelope(value).filter(|(v, _)| v.get("text").is_none()) else {
            continue;
        };
        if !Message::parse(raw).is_some_and(|message| policy.admits(&message)) {
            continue;
        }
        // An animation also carries a document.
        let kinds = "photo voice audio video video_note animation document sticker location contact \
                     poll dice story checklist rich_message paid_media game invoice";
        let mut keys = kinds.split_ascii_whitespace();
        let Some(kind) = keys.find(|key| raw.get(key).is_some()) else {
            continue;
        };
        let first = raw
            .get_str("media_group_id")
            .map_or(index, |group| *albums.entry(group).or_insert(index));
        let (_, caption) = notices.entry(first).or_insert((kind, false));
        *caption |= raw.get_str("caption").is_some();
    }
    notices
}

fn media_line(kind: &str, caption: bool) -> String {
    let what = if caption {
        "and its caption were"
    } else {
        "was"
    };
    let name = kind.replace('_', " ");
    format!("Your message ({name}) {what} not passed on. Please send it as text.")
}

const READ_ALARM: &str = "The bridge has been unable to read phone updates for ten minutes. \
    Check the bridge pane for errors and check that only one bridge uses this bot.";

const EDIT_NOTICE: &str =
    "An edit never reaches a session or runs a command. Please send a new message.";

fn confirm_refusal(chat: &dyn Chat, notice: &str, text: String) -> Handled {
    // Only the default and decision paths return the original message.
    let target = if text.is_empty() {
        "Please send a new message or use /help."
    } else {
        "the notice that no orchestrator could take it"
    };
    confirm(chat, notice, target, text, Handled::Refused)
}

fn confirm_notice(chat: &dyn Chat, notice: &str, text: String) -> Handled {
    let (target, accepted) = if text.is_empty() {
        (notice, Handled::Routed)
    } else {
        ("the notice about old messages", Handled::Stale)
    };
    confirm(chat, notice, target, text, accepted)
}

fn confirm(
    chat: &dyn Chat,
    notice: &str,
    target: &str,
    text: String,
    accepted: Handled,
) -> Handled {
    if chat.say_confirmed(notice) == Accepted::Yes {
        return accepted;
    }
    Handled::Owed(Owing {
        target: target.to_owned(),
        text,
        refusal: Refusal::Transient,
        why: None,
        session_id: String::new(),
    })
}

/// What the chat is told, once, of messages sent before the cutoff.
const STALE_NOTICE: &str = "Messages sent while the bridge was down were not acted on; \
     resend what you still want.";

/// A refused notice can replay this update even across a restart.
fn keep_stale(path: &Path, id: i64, message: &Message) -> io::Result<()> {
    let kept = Value::obj([
        ("update_id", Value::Num(id)),
        ("date", Value::Num(message.date)),
        ("from_id", Value::str(message.from_id.clone())),
        ("text", Value::str(message.text.clone())),
    ]);
    let row = kept.render();
    let mut prefix = "";
    match super::open_regular(path) {
        Ok((file, _)) => {
            use io::BufRead as _;
            let mut reader = io::BufReader::new(file);
            let mut line = Vec::new();
            while reader.read_until(b'\n', &mut line)? > 0 {
                if line.strip_suffix(b"\n").unwrap_or(&line) == row.as_bytes() {
                    return Ok(());
                }
                if !line.ends_with(b"\n") {
                    prefix = "\n";
                }
                line.clear();
            }
        }
        Err(NotRegular::Absent) => {}
        Err(_) => return Err(io::Error::other("cannot read the stale-message log")),
    }
    append_private(path, &format!("{prefix}{row}\n"))
}

/// The reply to a restart order nothing was done for.
fn restart_refused(why: &str) -> String {
    format!("ae: restart REFUSED — {why}. Nothing was changed.")
}

/// Keep each item and its links together. A failed page keeps the offset for
/// the normal retry or confirmed give-up, so a replay can repeat an accepted prefix.
fn answer_board(chat: &dyn Chat, blocks: Vec<String>, backlog: bool) -> Handled {
    let mut pages = Vec::new();
    let mut page = String::new();
    let mut used = 0;
    for block in blocks {
        let size = block.encode_utf16().count();
        if used + size >= super::MAX_TEXT_CHARS && used > 0 {
            pages.push(std::mem::take(&mut page));
            used = 0;
        }
        // Items fit by record grammar. Even a damaged live row must fit the wire.
        for ch in block.chars().chain(std::iter::once('\n')) {
            if used + ch.len_utf16() > super::MAX_TEXT_CHARS {
                pages.push(std::mem::take(&mut page));
                used = 0;
            }
            page.push(ch);
            used += ch.len_utf16();
        }
    }
    if !page.trim().is_empty() {
        pages.push(page);
    }
    for (index, page) in pages.iter().enumerate() {
        if chat.say_confirmed(page) == Accepted::No {
            return Handled::Owed(Owing {
                target: format!("page {} of the board reply on Telegram", index + 1),
                text: if backlog { "/board backlog" } else { "/board" }.to_owned(),
                refusal: Refusal::Transient,
                why: None,
                session_id: String::new(),
            });
        }
    }
    Handled::Routed
}

/// The ONE notice a give-up sends.
fn give_up_notice(owing: &Owing, attempts: u32) -> String {
    if owing.text.is_empty() {
        return format!("Giving up. {}", owing.target);
    }
    let why = match owing.refusal {
        Refusal::Transient => "it would not accept the message",
        Refusal::Hard => "its pane is gone",
    };
    let refusal = owing.why.as_ref().map_or_else(String::new, |reason| {
        if let Some(seat) = &reason.draft_seat {
            return format!("\n{seat} — {}", crate::tracked::DRAFT_HELP);
        }
        let said = reason.said.as_str();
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

    mod quotafirst_spec;

    const NOW: i64 = 1_800_000_000;
    /// The fake Telegram's chat, so the policy under test and the updates the
    /// server sends cannot drift apart into a test that passes for the wrong
    /// reason.
    const CHAT_ID: &str = CHAT;
    const SENDER: &str = "42";

    #[test]
    fn boxalert_an_open_dialog_keeps_the_phone_refusal_without_draft_advice() {
        let held = crate::deliver::DeferHeld::HumanPrompt;
        let owing = super::Owing {
            target: "the chat of work".to_owned(),
            text: "status".to_owned(),
            refusal: Refusal::Transient,
            why: Some(super::Declined {
                said: held.describe(),
                draft_seat: super::draft_seat(held.waitable(), "lead".to_owned()),
            }),
            session_id: "abc123".to_owned(),
        };
        let mut attempt = super::Attempts {
            id: 1,
            count: 1,
            draft_told: false,
            session_id: owing.session_id.clone(),
        };
        let phone = Recorder::default();
        attempt.tell_draft(&owing, &phone);
        assert!(phone.said.lock().unwrap().is_empty());
        let notice = super::give_up_notice(&owing, 3);
        assert!(notice.contains(&held.describe()), "{notice}");
        assert!(!notice.contains("unsent text"), "{notice}");
    }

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
            foreign: false,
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
    fn the_poll_asks_only_for_messages_and_edits_and_a_bounded_number_of_them() {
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
        for expected in [r#""limit":10"#, r#""offset":1"#] {
            assert!(asked[0].body.contains(expected), "{}", asked[0].body);
        }
        // An edit is asked for so that the owner hears that ae does not read it.
        let body = json::parse(&asked[0].body).unwrap();
        let mut kinds: Vec<&str> = match body.get("allowed_updates") {
            Some(Value::Arr(kinds)) => kinds.iter().filter_map(Value::as_str).collect(),
            other => panic!("allowed_updates: {other:?}"),
        };
        kinds.sort_unstable();
        assert_eq!(kinds, ["edited_message", "message"]);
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

    // ─── phoneloss: no message of the owner is lost without a word ───────
    //
    // The frozen acceptance of the slice `phoneloss`. What is expected comes from the rulings of
    // the slice and from the Telegram Bot API page (`Message`, `Update`), not from the code.

    /// No line has these words: a phone that takes only them takes nothing.
    const NOTHING: &str = "no line has these words";
    const PHOTO: &str = r#""photo":[{"file_id":"f","file_unique_id":"u","width":90,"height":90}]"#;
    const DOCUMENT: &str = r#""document":{"file_id":"f","file_unique_id":"u"}"#;

    /// Each kind of content that ae cannot pass on: its name in the line to the owner, and the
    /// members of such a message, each with the fields that the page calls required.
    const KINDS: [(&str, &str); 20] = [
        ("photo", PHOTO),
        (
            "voice",
            r#""voice":{"file_id":"f","file_unique_id":"u","duration":2}"#,
        ),
        (
            "audio",
            r#""audio":{"file_id":"f","file_unique_id":"u","duration":2}"#,
        ),
        (
            "video",
            r#""video":{"file_id":"f","file_unique_id":"u","width":90,"height":90,"duration":2}"#,
        ),
        (
            "video note",
            r#""video_note":{"file_id":"f","file_unique_id":"u","length":90,"duration":2}"#,
        ),
        ("document", DOCUMENT),
        (
            "sticker",
            r#""sticker":{"file_id":"f","file_unique_id":"u","type":"regular","width":90,
               "height":90,"is_animated":false,"is_video":false}"#,
        ),
        (
            "location",
            r#""location":{"latitude":48.25,"longitude":-16.5}"#,
        ),
        (
            "contact",
            r#""contact":{"phone_number":"1","first_name":"C"}"#,
        ),
        (
            "poll",
            r#""poll":{"id":"1","question":"Q","options":[{"persistent_id":"o","text":"A",
               "voter_count":0}],"total_voter_count":0,"is_closed":false,"is_anonymous":true,"type":"regular",
               "allows_multiple_answers":false,"allows_revoting":false,"members_only":false}"#,
        ),
        // Telegram sets `document` too.
        (
            "animation",
            r#""document":{"file_id":"f","file_unique_id":"u"},
               "animation":{"file_id":"f","file_unique_id":"u","width":90,"height":90,
               "duration":2}"#,
        ),
        ("dice", r#""dice":{"emoji":"🎯","value":3}"#),
        (
            "story",
            r#""story":{"chat":{"id":1,"type":"private"},"id":1}"#,
        ),
        (
            "checklist",
            r#""checklist":{"title":"T","tasks":[{"id":1,"text":"X"}]}"#,
        ),
        ("rich message", r#""rich_message":{"blocks":[]}"#),
        (
            "paid media",
            r#""paid_media":{"star_count":1,"paid_media":[]}"#,
        ),
        (
            "game",
            r#""game":{"title":"T","description":"D","photo":[]}"#,
        ),
        (
            "invoice",
            r#""invoice":{"title":"T","description":"D","start_parameter":"s","currency":"EUR",
               "total_amount":100}"#,
        ),
        // Telegram sets `photo` with a live photo, and `location` with a venue.
        (
            "photo",
            r#""live_photo":{"file_id":"f","file_unique_id":"u","width":90,"height":90,
               "duration":2},
               "photo":[{"file_id":"f","file_unique_id":"u","width":90,"height":90}]"#,
        ),
        (
            "location",
            r#""venue":{"location":{"latitude":48.25,"longitude":-16.5},"title":"T",
               "address":"A"},
               "location":{"latitude":48.25,"longitude":-16.5}"#,
        ),
    ];

    /// The line to the owner about a message of the kind `name`, in the words of ruling 9.
    fn line(name: &str, caption: bool) -> String {
        let what = if caption {
            "and its caption were"
        } else {
            "was"
        };
        format!("Your message ({name}) {what} not passed on. Please send it as text.")
    }

    /// The phone of the owner. It takes a line only when the line contains `takes`.
    struct Phone {
        takes: &'static str,
        heard: Mutex<Vec<String>>,
        refused: Mutex<Vec<String>>,
        /// The state directory of the bridge.
        state: PathBuf,
        /// What was on disk when each line came: the offset, and how often message 5 was set
        /// aside. A crash at that moment leaves exactly this.
        found: Mutex<Vec<(i64, usize)>>,
    }

    impl Phone {
        fn taking(takes: &'static str, state: &std::path::Path) -> Self {
            Self {
                takes,
                heard: Mutex::default(),
                refused: Mutex::default(),
                state: state.to_owned(),
                found: Mutex::default(),
            }
        }

        fn heard(&self) -> Vec<String> {
            self.heard.lock().unwrap().clone()
        }

        fn refused(&self) -> Vec<String> {
            self.refused.lock().unwrap().clone()
        }

        fn found(&self) -> Vec<(i64, usize)> {
            self.found.lock().unwrap().clone()
        }

        /// The lines heard that contain `words`.
        fn heard_with(&self, words: &str) -> Vec<String> {
            let mut some = self.heard();
            some.retain(|line| line.contains(words));
            some
        }
    }

    impl Chat for Phone {
        fn say(&self, text: &str) {
            // The caller never learns what became of such a line.
            let _ = self.say_confirmed(text);
        }

        fn say_confirmed(&self, text: &str) -> Accepted {
            let offset = load_offset(&self.state.join(super::OFFSET_FILE)).unwrap();
            let kept = set_aside(&self.state, 5);
            self.found.lock().unwrap().push((offset, kept));
            let (list, verdict) = if text.contains(self.takes) {
                (&self.heard, Accepted::Yes)
            } else {
                (&self.refused, Accepted::No)
            };
            list.lock().unwrap().push(text.to_owned());
            verdict
        }
    }

    /// Update `id`: at `date`, `sender` sends a message with the members `content` in the private
    /// chat of the bridge.
    fn sends(id: i64, sender: &str, date: i64, content: &str) -> (i64, String) {
        let update = format!(
            r#"{{"update_id":{id},"message":{{"message_id":{id},"date":{date},
               "from":{{"id":{sender},"is_bot":false,"first_name":"P"}},
               "chat":{{"id":{CHAT},"type":"private"}},{content}}}}}"#
        );
        (id, update)
    }

    /// Telegram with `updates` in its queue. A poll gets those from the offset it asks for.
    fn queue(updates: Vec<(i64, String)>) -> Fake {
        let answer = move |_: &str, body: &str| {
            let first = match json::parse(body).unwrap().get("offset") {
                Some(Value::Num(offset)) => *offset,
                _ => 0,
            };
            let due: Vec<String> = updates
                .iter()
                .filter(|(id, _)| *id >= first)
                .map(|(_, update)| update.clone())
                .collect();
            Reply::json(200, &result(&due))
        };
        Fake::one(Reply::Judged(crate::telegram::tests::Judge(Arc::new(
            answer,
        ))))
    }

    /// One poll of `inbox`, with the session behind `recorder` and the owner at `phone`.
    fn poll(inbox: &mut Inbox, fake: &Fake, recorder: &Recorder, phone: &Phone) -> Cycle {
        inbox.poll(&fake.api(), &policy(), &world(), recorder, phone, NOW)
    }

    /// The last update that the bridge will not ask for again.
    fn passed(inbox: &Inbox) -> i64 {
        load_offset(&inbox.offset_path()).unwrap()
    }

    /// The words that went to a session.
    fn went(recorder: &Recorder) -> Vec<String> {
        let asks = recorder.delivered.lock().unwrap();
        asks.iter().map(|ask| ask.2.clone()).collect()
    }

    /// How often the set-aside file under `state` has the message `id`.
    fn set_aside(state: &std::path::Path, id: i64) -> usize {
        std::fs::read_to_string(state.join(super::STALE_FILE))
            .unwrap_or_default()
            .lines()
            .map(|kept| json::parse(kept).unwrap())
            .filter(|kept| kept.get("update_id") == Some(&Value::Num(id)))
            .count()
    }

    #[test]
    fn phoneloss_each_kind_that_ae_cannot_pass_on_gets_one_line_that_names_it() {
        // Rulings 2, 7 and 9.
        for (at, (name, content)) in KINDS.into_iter().enumerate() {
            let dir = temp(&format!("phoneloss-kind-{at}"));
            let fake = queue(vec![sends(5, SENDER, NOW, content)]);
            let (recorder, phone) = (Recorder::default(), Phone::taking("", &dir));
            let mut inbox = Inbox::new(&dir, Knobs::default());
            let polled = poll(&mut inbox, &fake, &recorder, &phone);
            assert_eq!(phone.heard(), [line(name, false)], "{name}");
            assert!(polled.failure.is_none(), "{name}: {polled:?}");
            assert_eq!(passed(&inbox), 5, "{name}: the owner knows it");
            assert!(went(&recorder).is_empty(), "{name}: no session gets it");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn phoneloss_a_caption_is_named_and_neither_passed_on_nor_carried_out() {
        // Rulings 2 and 9. The caption is a command: `/use clear` removes the selected session.
        let dir = temp("phoneloss-caption");
        let content = format!(r#"{PHOTO},"caption":"/use clear""#);
        let fake = queue(vec![sends(5, SENDER, NOW, &content)]);
        let (recorder, phone) = (Recorder::default(), Phone::taking("", &dir));
        let mut inbox = Inbox::new(&dir, Knobs::default());
        poll(&mut inbox, &fake, &recorder, &phone);
        assert_eq!(phone.heard(), [line("photo", true)]);
        assert!(went(&recorder).is_empty(), "no session gets the caption");
        assert!(inbox.sticky_path().exists(), "the caption is no command");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn phoneloss_a_service_message_or_a_kind_that_nobody_listed_gets_no_word() {
        // Rulings 3 and 7. The pinned message is itself a photo with a caption.
        let dir = temp("phoneloss-silent");
        let pin = format!(
            r#""pinned_message":{{"message_id":3,"date":{NOW},
               "chat":{{"id":{CHAT},"type":"private"}},{PHOTO},"caption":"look"}}"#
        );
        let chat_photo = PHOTO.replace("photo", "new_chat_photo");
        let silent = [
            pin.as_str(),
            r#""new_chat_members":[{"id":7,"is_bot":false,"first_name":"N"}]"#,
            r#""left_chat_member":{"id":7,"is_bot":false,"first_name":"N"}"#,
            r#""new_chat_title":"T""#,
            chat_photo.as_str(),
            r#""delete_chat_photo":true"#,
            r#""giveaway":{"chats":[],"winners_selection_date":1,"winner_count":1}"#,
            // A kind that the page does not have.
            r#""hologram":{"file_id":"f","file_unique_id":"u"},"caption":"look""#,
        ];
        let updates = (5..).zip(silent);
        let fake = queue(
            updates
                .map(|(id, content)| sends(id, SENDER, NOW, content))
                .collect(),
        );
        let (recorder, phone) = (Recorder::default(), Phone::taking("", &dir));
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let polled = poll(&mut inbox, &fake, &recorder, &phone);
        assert!(polled.failure.is_none(), "{polled:?}");
        assert_eq!(phone.heard(), Vec::<String>::new());
        assert!(went(&recorder).is_empty());
        assert_eq!(passed(&inbox), 12, "none of the eight is owed");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn phoneloss_a_sender_who_is_not_admitted_gets_no_word_and_leaves_no_trace() {
        // Ruling 3, second sentence.
        let dir = temp("phoneloss-stranger");
        let content = format!(r#"{PHOTO},"caption":"look","media_group_id":"g""#);
        let of_owner = |id: i64| sends(id, SENDER, NOW, &content).1;
        let fake = queue(vec![
            sends(5, "43", NOW, &content),
            sends(6, "43", NOW - 3600, r#""text":"old words""#),
            // The owner, but in a group and in another private chat.
            (7, of_owner(7).replace(r#""private""#, r#""group""#)),
            (8, of_owner(8).replace(CHAT, "-5")),
        ]);
        let (recorder, phone) = (Recorder::default(), Phone::taking("", &dir));
        let knobs = Knobs {
            stale_before: NOW - 600,
            ..Knobs::default()
        };
        let mut inbox = Inbox::new(&dir, knobs);
        let polled = poll(&mut inbox, &fake, &recorder, &phone);
        assert!(polled.failure.is_none(), "{polled:?}");
        assert_eq!(phone.heard(), Vec::<String>::new());
        assert!(went(&recorder).is_empty());
        assert!(!dir.join(super::STALE_FILE).exists(), "nothing is kept");
        assert_eq!(passed(&inbox), 8, "none of the four is owed");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn phoneloss_an_album_gets_one_line_that_names_a_caption_on_any_of_its_pictures() {
        // Rulings 4 and 8. Two albums arrive interleaved, and the caption is on a later picture.
        // The two single photos have no group, so they are no album.
        let dir = temp("phoneloss-album");
        let part = |id: i64, group: &str, content: &str| {
            let content = format!(r#"{content},"media_group_id":"{group}""#);
            sends(id, SENDER, NOW, &content)
        };
        let fake = queue(vec![
            part(5, "a", PHOTO),
            part(6, "b", DOCUMENT),
            part(7, "a", &format!(r#"{PHOTO},"caption":"look""#)),
            sends(8, SENDER, NOW, PHOTO),
            part(9, "b", DOCUMENT),
            sends(10, SENDER, NOW, PHOTO),
        ]);
        let (recorder, phone) = (Recorder::default(), Phone::taking("", &dir));
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let polled = poll(&mut inbox, &fake, &recorder, &phone);
        let mut heard = phone.heard();
        let mut wanted = [
            line("photo", true),
            line("document", false),
            line("photo", false),
            line("photo", false),
        ];
        // No ruling states an order.
        heard.sort();
        wanted.sort();
        assert_eq!(heard, wanted);
        assert!(polled.failure.is_none(), "{polled:?}");
        assert_eq!(passed(&inbox), 10);
        assert!(went(&recorder).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn phoneloss_a_refused_line_holds_the_offset_and_the_next_poll_tells_it_again() {
        // Rulings 4 and 5: one refused line for the album, and one again.
        let dir = temp("phoneloss-again");
        let album = format!(r#"{PHOTO},"media_group_id":"g""#);
        let fake = queue(vec![
            sends(5, SENDER, NOW, &album),
            sends(6, SENDER, NOW, &album),
            sends(7, SENDER, NOW, r#""text":"go on""#),
        ]);
        let (recorder, deaf) = (Recorder::default(), Phone::taking(NOTHING, &dir));
        let mut inbox = Inbox::new(&dir, Knobs::default());
        let owed = poll(&mut inbox, &fake, &recorder, &deaf);
        assert_eq!(passed(&inbox), 0, "the owner knows nothing yet: {owed:?}");
        assert_eq!(deaf.refused(), [line("photo", false)]);
        assert_eq!(deaf.found()[0].0, 0, "the offset when the line came");
        assert!(owed.failure.is_some(), "{owed:?}");
        assert!(!owed.retry_after.is_zero(), "a hold without a wait spins");
        assert!(went(&recorder).is_empty(), "a later message waits");

        let phone = Phone::taking("", &dir);
        let freed = poll(&mut inbox, &fake, &recorder, &phone);
        assert!(freed.failure.is_none(), "{freed:?}");
        let told = phone.heard_with("Please send it as text.");
        assert_eq!(told, [line("photo", false)]);
        assert_eq!(passed(&inbox), 7);
        assert_eq!(went(&recorder), ["go on"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn phoneloss_a_line_that_telegram_never_takes_holds_the_queue_only_up_to_the_give_up() {
        // Rulings 1 and 5 with the present rules: a line that Telegram refuses gets `retry_max`
        // tries. Then the give-up is told, and only a give-up that Telegram takes frees the queue.
        let knobs = Knobs {
            stale_before: NOW - 600,
            retry_max: 4,
            ..Knobs::default()
        };
        for (name, date, content) in [
            ("photo", NOW, PHOTO),
            ("old text", NOW - 3600, r#""text":"old words""#),
        ] {
            let dir = temp(&format!("phoneloss-bound-{date}"));
            let fake = queue(vec![
                sends(5, SENDER, date, content),
                sends(6, SENDER, NOW, r#""text":"go on""#),
            ]);
            let (recorder, deaf) = (Recorder::default(), Phone::taking(NOTHING, &dir));
            let mut inbox = Inbox::new(&dir, knobs);
            for turn in 1..=5 {
                poll(&mut inbox, &fake, &recorder, &deaf);
                let when = format!("{name}, poll {turn}");
                let refused = deaf.refused();
                let gave_up = refused.iter().any(|line| line.contains("Giving up"));
                assert_eq!(passed(&inbox), 0, "{when}: nobody was told");
                assert_eq!(gave_up, turn >= 4, "{when}: {refused:?}");
                assert!(went(&recorder).is_empty(), "{when}: a later message waits");
            }

            let phone = Phone::taking("Giving up", &dir);
            let freed = poll(&mut inbox, &fake, &recorder, &phone);
            assert!(freed.failure.is_none(), "{name}: {freed:?}");
            let heard = phone.heard();
            assert_eq!(heard.len(), 1, "{name}: one give-up, not {heard:?}");
            if name == "photo" {
                let low = heard[0].to_lowercase();
                assert!(low.contains(name), "it says what is lost: {heard:?}");
            }
            assert_eq!(went(&recorder), ["go on"], "{name}: the queue is free");
            assert_eq!(passed(&inbox), 6, "{name}");
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn phoneloss_a_refused_start_notice_holds_the_offset_and_keeps_each_message_once() {
        // Rulings 1 and 8. Two old messages have the same words: a message is its update.
        let dir = temp("phoneloss-start");
        let fake = queue(vec![
            sends(5, SENDER, NOW - 3600, r#""text":"do it""#),
            sends(6, SENDER, NOW - 3500, r#""text":"do it""#),
            sends(7, SENDER, NOW, r#""text":"fresh""#),
        ]);
        let knobs = Knobs {
            stale_before: NOW - 600,
            ..Knobs::default()
        };
        let (recorder, deaf) = (Recorder::default(), Phone::taking(NOTHING, &dir));
        for start in 1..=2 {
            // A bridge that starts again knows only what is on disk.
            let mut inbox = Inbox::new(&dir, knobs);
            for turn in 1..=2 {
                let owed = poll(&mut inbox, &fake, &recorder, &deaf);
                let when = format!("start {start}, poll {turn}");
                assert_eq!(passed(&inbox), 0, "{when}: nobody was told: {owed:?}");
                assert!(owed.failure.is_some(), "{when}: {owed:?}");
                assert!(!owed.retry_after.is_zero(), "{when}: a hold must wait");
            }
        }
        // Each poll told it once. At that moment the message was still owed, and in the file once.
        assert_eq!(deaf.found(), [(0_i64, 1_usize); 4]);
        assert!(went(&recorder).is_empty(), "a later message waits");

        let phone = Phone::taking("", &dir);
        let mut inbox = Inbox::new(&dir, knobs);
        let freed = poll(&mut inbox, &fake, &recorder, &phone);
        assert!(freed.failure.is_none(), "{freed:?}");
        assert_eq!(phone.heard_with("not acted on").len(), 1, "one notice");
        assert_eq!(passed(&inbox), 7);
        for id in [5, 6] {
            assert_eq!(set_aside(&dir, id), 1, "message {id}");
        }
        assert_eq!(went(&recorder), ["fresh"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn phoneloss_a_photo_from_before_the_start_gets_its_line_too() {
        // Ruling 2 makes no exception for an old message.
        let dir = temp("phoneloss-old-photo");
        let fake = queue(vec![sends(5, SENDER, NOW - 3600, PHOTO)]);
        let (recorder, phone) = (Recorder::default(), Phone::taking("", &dir));
        let knobs = Knobs {
            stale_before: NOW - 600,
            ..Knobs::default()
        };
        let mut inbox = Inbox::new(&dir, knobs);
        poll(&mut inbox, &fake, &recorder, &phone);
        let told = phone.heard_with("Please send it as text.");
        assert_eq!(told, [line("photo", false)], "{:?}", phone.heard());
        assert_eq!(passed(&inbox), 5);
        std::fs::remove_dir_all(&dir).ok();
    }

    // ─── phonerest: a refusal, an edit and a dead line reach the owner ───
    //
    // The frozen acceptance of C2, C3 and C4 of the slice `phonerest`, from its plan and rulings.

    /// The phone of the owner. Telegram refuses the first `refusals` confirmed lines. A line that
    /// nobody waits for is kept apart.
    struct Wire {
        refusals: std::cell::Cell<usize>,
        offered: std::cell::RefCell<Vec<String>>,
        loose: std::cell::RefCell<Vec<String>>,
    }

    impl Wire {
        fn refusing(refusals: usize) -> Self {
            Self {
                refusals: refusals.into(),
                offered: Vec::new().into(),
                loose: Vec::new().into(),
            }
        }

        /// Each confirmed line, a refused one too.
        fn offered(&self) -> Vec<String> {
            self.offered.borrow().clone()
        }

        fn loose(&self) -> Vec<String> {
            self.loose.borrow().clone()
        }
    }

    impl Chat for Wire {
        fn say(&self, text: &str) {
            self.loose.borrow_mut().push(text.to_owned());
        }

        fn say_confirmed(&self, text: &str) -> Accepted {
            self.offered.borrow_mut().push(text.to_owned());
            let left = self.refusals.get();
            self.refusals.set(left.saturating_sub(1));
            if left == 0 {
                Accepted::Yes
            } else {
                Accepted::No
            }
        }
    }

    /// A bridge, the sessions `work`, `twin` and `bare`, and the restart of the orchestrator.
    /// `abc` names two of the sessions, and `bare` has no lead pair.
    struct Rig {
        dir: PathBuf,
        knobs: Knobs,
        inbox: Inbox,
        recorder: Recorder,
        runs: Arc<Runs>,
    }

    impl Rig {
        fn new(tag: &str, knobs: Knobs) -> Self {
            let dir = temp(&format!("phonerest-{tag}"));
            let runs = Arc::new(Runs::default());
            Self {
                inbox: Inbox::new(&dir, knobs).with_recovery(runs.clone()),
                recorder: Recorder::default(),
                dir,
                knobs,
                runs,
            }
        }

        /// A bridge that starts again knows only what is on disk.
        fn start_again(&mut self) {
            self.inbox = Inbox::new(&self.dir, self.knobs).with_recovery(self.runs.clone());
        }

        fn poll(&mut self, fake: &Fake, wire: &Wire, now: i64) -> Cycle {
            let mut sessions = world();
            for (name, id, pair) in [
                ("twin", "abc999", vec!["lead".to_owned()]),
                ("bare", "b", vec![]),
            ] {
                sessions.push(RunningSession {
                    name: name.to_owned(),
                    dir: PathBuf::from("/sessions").join(name),
                    session_id: id.to_owned(),
                    pair,
                    ..sessions[0].clone()
                });
            }
            let api = fake.api();
            self.inbox
                .poll(&api, &policy(), &sessions, &self.recorder, wire, now)
        }

        fn orders(&self) -> Vec<String> {
            self.runs.0.lock().unwrap().clone()
        }

        fn selection(&self) -> String {
            std::fs::read_to_string(self.inbox.sticky_path()).unwrap()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    const PICKED: &str = "work\t*\n";

    fn says(text: &str) -> String {
        format!(r#""text":{}"#, Value::str(text).render())
    }

    /// Update `id`: the owner edits a message of `date`, which now has the members `content`.
    fn edits(id: i64, date: i64, content: &str) -> (i64, String) {
        let (_, sent) = sends(id, SENDER, date, content);
        let edited = format!(r#""edited_message":{{"edit_date":{NOW},"#);
        (id, sent.replacen(r#""message":{"#, &edited, 1))
    }

    /// Update `id` with the members of each of `parts`.
    fn joined(id: i64, parts: &[&str]) -> (i64, String) {
        let members = parts.iter().map(|part| {
            let (_, member) = part.split_once(',').unwrap();
            member.strip_suffix('}').unwrap()
        });
        let members: Vec<&str> = members.collect();
        (id, format!(r#"{{"update_id":{id},{}}}"#, members.join(",")))
    }

    /// The line tells the owner what to do: ask for help, or send it again.
    fn has_a_remedy(line: &str) -> bool {
        let low = line.to_lowercase();
        ["/help", "send", "new message"]
            .iter()
            .any(|way| low.contains(way))
    }

    #[test]
    fn phonerest_a_refused_destination_is_owed_until_the_phone_has_the_refusal() {
        // The text, its other members, the stored selection, and what the refusal names.
        let unreadable = r#","reply_to_message":{"message_id":3,"photo":[]}"#;
        let stopped = r#","reply_to_message":{"message_id":3,"text":"[gone] lead\nhi"}"#;
        let cases = [
            ("/nosuch now", "", PICKED, "/nosuch"),
            ("@nosuch look", "", PICKED, "nosuch"),
            ("@abc look", "", PICKED, "abc"),
            ("@work:nobody look", "", PICKED, "nobody"),
            ("@bare look", "", PICKED, "bare"),
            ("@:lead look", "", PICKED, ""),
            ("@work", "", PICKED, ""),
            ("/session work ask lead", "", PICKED, ""),
            ("/session work tell lead look", "", PICKED, "tell"),
            ("/session nosuch ask lead look", "", PICKED, "nosuch"),
            ("/use nosuch", "", PICKED, "nosuch"),
            ("/use work nobody", "", PICKED, "nobody"),
            ("look", unreadable, PICKED, ""),
            ("look", stopped, PICKED, "gone"),
            ("look", "", "damaged", ""),
            ("look", "", "gone\t*\n", "gone"),
            ("look", "", "work\tnobody\n", "nobody"),
            ("look", r#","forward_date":1"#, "gone\t*\n", "gone"),
            ("/orchestrator stop", "", PICKED, ""),
        ];
        for (at, (text, extra, selection, named)) in cases.into_iter().enumerate() {
            let label = format!("case {at}, {text}");
            let mut rig = Rig::new(&format!("refused-{at}"), Knobs::default());
            std::fs::write(rig.inbox.sticky_path(), selection).unwrap();
            let fake = queue(vec![
                sends(5, SENDER, NOW, &format!("{}{extra}", says(text))),
                sends(6, SENDER, NOW, &says("@work go on")),
            ]);
            let wire = Wire::refusing(1);
            let owed = rig.poll(&fake, &wire, NOW);
            assert_eq!(passed(&rig.inbox), 0, "{label}: nobody was told");
            assert!(
                owed.failure.is_some() && !owed.retry_after.is_zero(),
                "{label}: {owed:?}"
            );
            assert!(
                went(&rig.recorder).is_empty(),
                "{label}: a later message waits"
            );

            rig.poll(&fake, &wire, NOW);
            let offered = wire.offered();
            assert_eq!(offered.len(), 2, "{label}: {offered:?}");
            assert_eq!(offered[0], offered[1], "{label}: the same refusal");
            assert!(offered[0].contains(named), "{label}: {offered:?}");
            assert_eq!(
                wire.loose().len(),
                1,
                "{label}: only the later ask is confirmed so"
            );
            assert_eq!(went(&rig.recorder), ["go on"], "{label}");
            assert_eq!(passed(&rig.inbox), 6, "{label}");
            assert_eq!(rig.selection(), selection, "{label}");
        }
    }

    #[test]
    fn phonerest_an_answer_that_refuses_nothing_never_holds_the_queue() {
        for (at, (text, selection)) in [
            ("/help", PICKED),
            ("/list", PICKED),
            ("/quota", PICKED),
            ("/use", PICKED),
            // A status that starts with the words of a refusal.
            ("/use", "damaged"),
            ("/use twin", PICKED),
            ("/use clear", PICKED),
            ("look", PICKED),
        ]
        .into_iter()
        .enumerate()
        {
            let mut rig = Rig::new(&format!("answer-{at}"), Knobs::default());
            std::fs::write(rig.inbox.sticky_path(), selection).unwrap();
            let fake = queue(vec![sends(5, SENDER, NOW, &says(text))]);
            let wire = Wire::refusing(usize::MAX);
            let polled = rig.poll(&fake, &wire, NOW);
            assert!(polled.failure.is_none(), "{text}: {polled:?}");
            assert_eq!(passed(&rig.inbox), 5, "{text}");
            assert_eq!(wire.offered(), Vec::<String>::new(), "{text}");
            assert_eq!(wire.loose().len(), 1, "{text}: {:?}", wire.loose());
        }
    }

    /// The handback for `update` 5 when Telegram takes neither its notice nor the first handback.
    fn handback(tag: &str, update: (i64, String)) -> String {
        let knobs = Knobs {
            retry_max: 3,
            ..Knobs::default()
        };
        let mut rig = Rig::new(tag, knobs);
        let fake = queue(vec![update, sends(6, SENDER, NOW, &says("go on"))]);
        let wire = Wire::refusing(5);
        for (turn, lines) in [(1, 1), (2, 2), (3, 4)] {
            rig.poll(&fake, &wire, NOW);
            assert_eq!(passed(&rig.inbox), 0, "{tag}, poll {turn}: nobody was told");
            assert_eq!(wire.offered().len(), lines, "{tag}, poll {turn}");
        }
        rig.poll(&fake, &wire, NOW);
        let offered = wire.offered();
        assert_eq!(offered.len(), 6, "{tag}: {offered:?}");
        for again in [1, 2, 4] {
            assert_eq!(offered[again], offered[0], "{tag}: line {again}");
        }
        assert_ne!(offered[3], offered[0], "{tag}: the first handback");
        assert_eq!(passed(&rig.inbox), 6, "{tag}: the queue is free");
        assert_eq!(went(&rig.recorder), ["go on"], "{tag}");
        let last = offered[5].clone();
        assert_ne!(last, offered[0], "{tag}: the last line is a handback");
        for word in ["secret", "nosuch", "orchestrator"] {
            assert!(!last.contains(word), "{tag}: {last}");
        }
        assert!(has_a_remedy(&last), "{tag}: {last}");
        last
    }

    #[test]
    fn phonerest_a_notice_that_never_lands_ends_in_one_fixed_handback() {
        let swipe = r#","reply_to_message":{"message_id":3,"photo":[]}"#;
        let caption = format!(r#"{PHOTO},"caption":"secret four""#);
        let sent = |content: &str| sends(5, SENDER, NOW, content);
        let unknown = handback("back-unknown", sent(&says("@nosuch secret one")));
        let reply = handback(
            "back-reply",
            sent(&format!("{}{swipe}", says("secret two"))),
        );
        assert_eq!(unknown, reply, "it names no cause");
        let words = handback("back-edit", edits(5, NOW, &says("secret three")));
        let photo = handback("back-photo", edits(5, NOW, &caption));
        assert_eq!(words, photo, "it names no content");
    }

    #[test]
    fn phonerest_a_notice_lands_after_a_refused_handback_and_an_order_behind_it_acts_once() {
        let knobs = Knobs {
            retry_max: 1,
            ..Knobs::default()
        };
        let mut rig = Rig::new("order", knobs);
        let fake = queue(vec![
            sends(5, SENDER, NOW, &says("@nosuch look")),
            sends(6, SENDER, NOW, &says("/orchestrator restart")),
        ]);
        let wire = Wire::refusing(2);
        rig.poll(&fake, &wire, NOW);
        assert_eq!(passed(&rig.inbox), 0, "neither line landed");
        assert_eq!(rig.orders().len(), 1, "the order does not wait");
        rig.poll(&fake, &wire, NOW);
        let offered = wire.offered();
        assert_eq!(offered.len(), 4, "{offered:?}");
        assert_eq!(offered[2], "runs again");
        assert_eq!(offered[3], offered[0], "the refusal itself lands");
        assert_eq!(passed(&rig.inbox), 6);
        assert_eq!(rig.orders().len(), 1, "the order acts once");
    }

    #[test]
    fn phonerest_an_edit_gets_one_fixed_line_and_never_acts() {
        let knobs = Knobs {
            stale_before: NOW - 600,
            ..Knobs::default()
        };
        let mut lines = std::collections::BTreeSet::new();
        for (at, content) in [
            says("secret words"),
            says("/use twin"),
            says("/orchestrator restart"),
            says("/send_d33_2_0123456789"),
            format!(r#"{PHOTO},"caption":"/use twin""#),
        ]
        .iter()
        .enumerate()
        {
            for (age, date) in [("new", NOW), ("old", NOW - 3600)] {
                let label = format!("{age} {content}");
                let mut rig = Rig::new(&format!("edit-{age}-{at}"), knobs);
                let fake = queue(vec![
                    edits(5, date, content),
                    edits(6, date, content),
                    sends(7, SENDER, NOW, &says("go on")),
                ]);
                let wire = Wire::refusing(1);
                rig.poll(&fake, &wire, NOW);
                assert_eq!(passed(&rig.inbox), 0, "{label}: nobody was told");
                rig.start_again();
                rig.poll(&fake, &wire, NOW);
                let offered = wire.offered();
                assert_eq!(offered.len(), 3, "{label}: one line for each edit");
                lines.extend(offered);
                assert_eq!(went(&rig.recorder), ["go on"], "{label}");
                assert_eq!(wire.loose().len(), 1, "{label}: {:?}", wire.loose());
                assert_eq!(passed(&rig.inbox), 7, "{label}");
                assert_eq!(rig.selection(), PICKED, "{label}");
                assert!(rig.orders().is_empty(), "{label}");
                for trace in [super::STALE_FILE, "recovery"] {
                    assert!(!rig.dir.join(trace).exists(), "{label}: {trace}");
                }
            }
        }
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = lines.pop_first().unwrap();
        for word in ["secret", "twin", "restart", "d33", "photo"] {
            assert!(!line.contains(word), "{line}");
        }
        assert!(has_a_remedy(&line), "{line}");
    }

    /// `update` 5 comes to a phone that refuses each line: it is done without a word or an act.
    fn assert_silent(tag: &str, update: (i64, String)) {
        let label = format!("{tag}: {}", update.1);
        let mut rig = Rig::new(tag, Knobs::default());
        let wire = Wire::refusing(usize::MAX);
        let polled = rig.poll(&queue(vec![update]), &wire, NOW);
        assert!(went(&rig.recorder).is_empty(), "{label}");
        assert_eq!(wire.offered(), Vec::<String>::new(), "{label}");
        assert_eq!(wire.loose(), Vec::<String>::new(), "{label}");
        assert!(rig.orders().is_empty(), "{label}");
        assert_eq!(rig.selection(), PICKED, "{label}");
        assert!(polled.failure.is_none(), "{label}: {polled:?}");
        assert_eq!(passed(&rig.inbox), 5, "{label}");
    }

    #[test]
    fn phonerest_an_edit_without_authority_is_silent() {
        let (_, edit) = edits(5, NOW, &says("/orchestrator restart"));
        let from = format!(r#""from":{{"id":{SENDER},"is_bot":false,"first_name":"P"}},"#);
        for (at, (old, new)) in [
            (from.as_str(), ""),
            (r#""id":42,"#, r#""id":43,"#),
            (r#""id":42,"#, r#""id":"42","#),
            (r#""private""#, r#""group""#),
            (CHAT, "-5"),
        ]
        .into_iter()
        .enumerate()
        {
            let other = edit.replace(old, new);
            assert_ne!(other, edit, "the fixture changes {old}");
            assert_silent(&format!("edit-of-other-{at}"), (5, other));
        }
        assert_silent("edit-twice", joined(5, &[&edit, &edit]));
    }

    #[test]
    fn phonerest_a_message_with_an_edit_beside_it_never_acts() {
        for (at, content) in [
            says("go"),
            says("/use twin"),
            says("/orchestrator restart"),
            says("/send_d33_2_0123456789"),
            format!(r#"{PHOTO},"caption":"look""#),
        ]
        .iter()
        .enumerate()
        {
            let ((_, sent), (_, edit)) = (sends(5, SENDER, NOW, content), edits(5, NOW, content));
            assert_silent(&format!("mixed-{at}"), joined(5, &[&sent, &edit]));
            assert_silent(&format!("turned-{at}"), joined(5, &[&edit, &sent]));
            assert_silent(&format!("sent-twice-{at}"), joined(5, &[&sent, &sent]));
        }
        let mut rig = Rig::new("null-edit", Knobs::default());
        let (_, sent) = sends(5, SENDER, NOW, &says("go"));
        let fake = queue(vec![joined(
            5,
            &[&sent, r#"{"update_id":5,"edited_message":null}"#],
        )]);
        rig.poll(&fake, &Wire::refusing(0), NOW);
        assert_eq!(went(&rig.recorder), ["go"], "null is no edit");
    }

    /// The orders that act while an ask is owed, with `update` 6 and an order of the owner behind it.
    fn acted_behind_an_owed_ask(tag: &str, update: (i64, String)) -> Vec<String> {
        let mut rig = Rig::new(tag, Knobs::default());
        rig.recorder = Recorder::refusing(Refusal::Transient);
        let order = sends(7, SENDER, NOW, &says("/orchestrator restart"));
        let fake = queue(vec![sends(5, SENDER, NOW, &says("look")), update, order]);
        let wire = Wire::refusing(0);
        rig.poll(&fake, &wire, NOW);
        assert_eq!(passed(&rig.inbox), 0, "{tag}: the ask is owed");
        rig.orders()
    }

    /// The request id of an order that update `id` of the owner gives.
    fn order_of(id: i64) -> String {
        let origin = Origin {
            update_id: id,
            date: NOW,
            from_id: SENDER.to_owned(),
        };
        origin.request_id()
    }

    #[test]
    fn phonerest_an_edited_order_behind_an_owed_ask_never_acts() {
        let edit = edits(6, NOW, &says("/orchestrator restart"));
        assert_eq!(acted_behind_an_owed_ask("ahead-edit", edit), [order_of(7)]);
    }

    #[test]
    fn phonerest_a_mixed_order_behind_an_owed_ask_never_acts() {
        let content = says("/orchestrator restart");
        let ((_, sent), (_, edit)) = (sends(6, SENDER, NOW, &content), edits(6, NOW, &content));
        let mixed = joined(6, &[&sent, &edit]);
        assert_eq!(
            acted_behind_an_owed_ask("ahead-mixed", mixed),
            [order_of(7)]
        );
    }

    /// An answer that is larger than the bridge reads, with an update that is due.
    fn oversized() -> Reply {
        Reply::json(200, &result(&[from(8, &"x".repeat(70_000), SENDER)]))
    }

    fn down() -> Reply {
        Reply::json(500, r#"{"ok":false}"#)
    }

    /// The `offset` and the `limit` of each `getUpdates`, in order.
    fn requested(fake: &Fake) -> Vec<(i64, i64)> {
        let number = |body: &Value, key: &str| match body.get(key) {
            Some(Value::Num(number)) => *number,
            other => panic!("{key}: {other:?}"),
        };
        let requests = fake.requests();
        let bodies = requests.iter().map(|seen| json::parse(&seen.body).unwrap());
        bodies
            .map(|body| (number(&body, "offset"), number(&body, "limit")))
            .collect()
    }

    #[test]
    fn phonerest_an_oversized_batch_is_read_one_by_one_from_the_same_offset() {
        let bad = || Reply::json(200, &result(&[r#"{"update_id":"x"}"#.to_owned()]));
        let script = vec![
            oversized(),
            oversized(),
            down(),
            Reply::json(200, r#"{"ok":true}"#),
            bad(),
            Reply::json(200, &result(&[from(8, "small", SENDER)])),
            Reply::json(200, &result(&[])),
            down(),
            bad(),
            Reply::json(200, &result(&[])),
        ];
        let polls = script.len();
        let fake = Fake::start(script);
        let mut rig = Rig::new("oversized", Knobs::default());
        store_offset(&rig.inbox.offset_path(), 7).unwrap();
        for _ in 0..polls {
            rig.poll(&fake, &Wire::refusing(0), NOW);
        }
        let small = [(8_i64, 1_i64); 5];
        let whole = [(9_i64, 10_i64); 4];
        assert_eq!(requested(&fake), [&[(8, 10)][..], &small, &whole].concat());
        assert_eq!(went(&rig.recorder), ["small"]);
        assert_eq!(passed(&rig.inbox), 8);
    }

    #[test]
    fn phonerest_a_reduced_batch_still_looks_ahead_and_the_look_changes_no_limit() {
        let looks = std::sync::atomic::AtomicUsize::new(0);
        let answer = move |_: &str, body: &str| {
            let ask = from(5, "look", SENDER);
            let (_, order) = sends(6, SENDER, NOW, &says("/orchestrator restart"));
            match json::parse(body).unwrap().get("limit") {
                Some(Value::Num(10)) => oversized(),
                Some(Value::Num(1)) => Reply::json(200, &result(&[ask])),
                _ if looks.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 => {
                    Reply::json(200, &result(&[ask, order]))
                }
                _ => oversized(),
            }
        };
        let judge = crate::telegram::tests::Judge(Arc::new(answer));
        let fake = Fake::one(Reply::Judged(judge));
        let mut rig = Rig::new("reduced", Knobs::default());
        rig.recorder = Recorder::refusing(Refusal::Transient);
        for _ in 0..5 {
            rig.poll(&fake, &Wire::refusing(0), NOW);
        }
        let round = [(1_i64, 10_i64), (1, 1), (5, 100)];
        assert_eq!(requested(&fake), [&round[..], &round, &[(1, 10)]].concat());
        assert_eq!(rig.orders(), [order_of(6)]);
        assert_eq!(passed(&rig.inbox), 0);
    }

    #[test]
    fn phonerest_each_kind_of_failed_read_tells_the_owner_the_same_once() {
        let batch = |update: &str| Reply::json(200, &result(&[update.to_owned()]));
        let twice = from(8, "go", SENDER).replacen(':', r#":8,"update_id":"#, 1);
        let mut lines = std::collections::BTreeSet::new();
        for (tag, stored, reply) in [
            ("status", "7\n", down()),
            ("size", "7\n", oversized()),
            ("not-ok", "7\n", Reply::json(200, r#"{"ok":false}"#)),
            ("no-result", "7\n", Reply::json(200, r#"{"ok":true}"#)),
            ("no-id", "7\n", batch("{}")),
            ("text-id", "7\n", batch(r#"{"update_id":"8"}"#)),
            ("two-ids", "7\n", batch(&twice)),
            ("old-id", "7\n", batch(&from(3, "go", SENDER))),
            ("offset", "damaged", Reply::json(200, &result(&[]))),
        ] {
            let mut rig = Rig::new(&format!("down-{tag}"), Knobs::default());
            std::fs::write(rig.inbox.offset_path(), stored).unwrap();
            let (fake, wire) = (Fake::one(reply), Wire::refusing(0));
            for (after, told) in [(0, 0), (599, 0), (600, 1), (601, 1), (5000, 1)] {
                let polled = rig.poll(&fake, &wire, NOW + after);
                assert!(polled.failure.is_some(), "{tag} at {after}");
                assert_eq!(wire.offered().len(), told, "{tag} at {after}");
            }
            lines.extend(wire.offered());
            assert_eq!(wire.loose(), Vec::<String>::new(), "{tag}");
            assert!(went(&rig.recorder).is_empty(), "{tag}");
            let kept = std::fs::read_to_string(rig.inbox.offset_path()).unwrap();
            assert_eq!(kept, stored, "{tag}: no id is guessed");
        }
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = lines.pop_first().unwrap();
        assert!(line.chars().count() <= 400, "{line}");
        for part in [crate::telegram::tests::FAKE_TOKEN, CHAT, "http"] {
            assert!(!line.contains(part), "{line}");
        }
    }

    #[test]
    fn phonerest_a_read_ends_the_ten_minutes_and_a_look_ahead_does_not_count() {
        let empty = || Reply::json(200, &result(&[]));
        let mut rig = Rig::new("episode", Knobs::default());
        let (fake, wire) = (Fake::one(empty()), Wire::refusing(0));
        for (after, reply, told) in [
            (0, down(), 0),
            (600, empty(), 0),
            (601, down(), 0),
            (1200, down(), 0),
            (1201, down(), 1),
        ] {
            fake.script(vec![reply]);
            rig.poll(&fake, &wire, NOW + after);
            assert_eq!(wire.offered().len(), told, "at {after}");
        }
        let line = wire.offered().remove(0);

        // Each poll that reads owes its ask, and then the look past that ask fails.
        let knobs = Knobs {
            limit: 1,
            ..Knobs::default()
        };
        let mut rig = Rig::new("episode-held", knobs);
        rig.recorder = Recorder::refusing(Refusal::Transient);
        let wire = Wire::refusing(0);
        for (after, reads, told) in [
            (0, false, 0),
            (300, true, 0),
            (600, false, 0),
            (1199, false, 0),
            (1200, false, 1),
            (1300, true, 1),
            (2000, true, 1),
            (2700, true, 1),
        ] {
            let held = Reply::json(200, &result(&[from(5, "look", SENDER)]));
            fake.script(if reads {
                vec![held, down()]
            } else {
                vec![down()]
            });
            rig.poll(&fake, &wire, NOW + after);
            let heard = wire.offered().iter().filter(|said| **said == line).count();
            assert_eq!(heard, told, "held, at {after}");
        }

        // A good update before a bad one is done, and the read has still failed.
        let mut rig = Rig::new("episode-prefix", Knobs::default());
        let wire = Wire::refusing(0);
        let bad = || r#"{"update_id":"x"}"#.to_owned();
        for (after, batch, told) in [
            (0, vec![from(8, "go", SENDER), bad()], 0),
            (600, vec![bad()], 1),
        ] {
            fake.script(vec![Reply::json(200, &result(&batch))]);
            rig.poll(&fake, &wire, NOW + after);
            assert_eq!(
                wire.offered().len(),
                told,
                "behind a good update, at {after}"
            );
            assert_eq!(passed(&rig.inbox), 8);
        }
    }

    #[test]
    fn phonerest_a_bridge_that_never_reads_never_says_that_reading_is_down() {
        let mut rig = Rig::new("disabled", Knobs::default());
        let (fake, wire) = (Fake::one(down()), Wire::refusing(0));
        let nobody = Policy::new(CHAT_ID, Vec::new());
        for after in [0, 600, 1200] {
            let api = fake.api();
            rig.inbox
                .poll(&api, &nobody, &world(), &rig.recorder, &wire, NOW + after);
        }
        assert!(fake.requests().is_empty());
        assert_eq!(wire.offered(), Vec::<String>::new());
    }
}
