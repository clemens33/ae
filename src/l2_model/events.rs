//! The event record, and the generation-aware reader it needs.
//!
//! Every event carries `ts`, `actor` and `action`; a line missing one is not an
//! event. `target` / `ref` / `summary` never appear empty, and are modelled as
//! [`Option`] so the empty string is unrepresentable rather than merely
//! unwritten. `ref` is polysemous and the action decides its meaning, which is
//! [`RefMeaning`] here so a caller cannot read a memo topic as a request id.
//!
//! A KNOWN key appearing twice makes the whole record malformed: nothing defines
//! precedence, so choosing a winner would be fabrication. A duplicated UNKNOWN
//! key stays inert, and an unknown key is data this reader steps over.
//!
//! PRESENCE of a routing member is decided BEFORE any empty-string
//! normalization. Structurally absent members permit the display
//! fallback; any present member that does not fully and freshly match — stale,
//! partial, or empty — is [`Identity::Unassociated`], which matches nothing.
//!
//! The reader is generation-aware: append-only WITHIN a generation, a reader
//! drains a stable opened generation before advancing, and the cursor persists
//! generation + offset. So [`Cursor`] is a pair, [`Drain`] reports whether the
//! generation it read is finished, and advancing is a separate explicit step
//! that only a drained generation permits. There is deliberately no naming
//! convention for generation files here: [`EventLog::discover`] maps today's
//! single container to generation 0, and multi-generation behaviour is
//! exercised through [`EventLog::from_sources`].

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::attention::Reason;
use crate::json::{self, Value};
use crate::time::Timestamp;

/// One record from the event log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// ISO 8601 UTC, second precision.
    pub ts: Timestamp,
    /// `alias:name` of the emitter, or `watchdog` / `human`.
    pub actor: String,
    /// The event type.
    pub action: String,
    /// The recipient, when applicable.
    pub target: Option<String>,
    /// The correlation value, whose meaning the action decides.
    pub reference: Option<String>,
    /// A truncated preview of the payload.
    pub summary: Option<String>,
    /// Why submit could not be verified; presence, even empty, preserves doubt.
    pub unverifiable: Option<String>,
    /// The emitting orchestrator session's `session_id`, as written. Alone it
    /// is audit data; with `relay_mode` it names the opening an orchestrator
    /// relayed, and `owner_input` binds it to an ask the human opened. Presence,
    /// even empty, is kept as written.
    pub relay_origin: Option<String>,
    /// The ask id of the human-opened ask a bound relay copied, as written.
    pub owner_input: Option<String>,
    /// How a relay's opening named its owner section: `bound`, `attested` or
    /// `interim`, as written; a later core may write another word. Presence,
    /// even empty, is kept as written.
    pub relay_mode: Option<String>,
    /// A relay result's transport outcome, as written; its grammar is the
    /// consumer's. Presence, even empty, is kept as written.
    pub outcome: Option<String>,
    /// A not-delivered relay result's reason, `{class}: {text}` as written;
    /// its grammar is the consumer's. Presence, even empty, is kept as written.
    pub reason: Option<String>,
    /// The sender's slot.
    pub actor_slot: RoutingMember,
    /// The sender's session.
    pub actor_session: RoutingMember,
    /// The recipient's slot.
    pub target_slot: RoutingMember,
    /// The recipient's session.
    pub target_session: RoutingMember,
    /// The sender's session `session_id`: the half of its key a rename keeps.
    pub actor_session_id: RoutingMember,
    /// The recipient's session `session_id`.
    pub target_session_id: RoutingMember,
    /// The opening sender's seat incarnation, absent on legacy records.
    pub actor_launch_id: RoutingMember,
    /// The opening recipient's seat incarnation, absent on legacy records.
    pub target_launch_id: RoutingMember,
    /// Whether this event was mirrored across two ae sessions.
    pub cross_session: bool,
    /// Canonical socket path of the admitted target server.
    pub target_server: Option<String>,
    /// Pane id of the admitted target.
    pub target_pane: Option<String>,
    /// Canonical UUID of the admitted target session.
    pub target_session_uuid: Option<String>,
    /// Canonical socket path of the calling pane's server.
    pub caller_server: Option<String>,
    /// Calling pane id.
    pub caller_pane: Option<String>,
    /// Canonical UUID of the calling pane's session.
    pub caller_session_uuid: Option<String>,
    /// Named failed identity leg, when the triple was not correlated.
    pub identity_gap: Option<String>,
    /// Where the writer stored the delivered text, when it stored one.
    pub body_file: Option<String>,
    /// A `waiting-agent` state's typed target, exactly as declared. LENIENT,
    /// so outside [`KNOWN_KEYS`]: a missing, empty, non-string, repeated or
    /// ungrammatical one, or one on any other record, reads as `None` and
    /// never costs the record.
    pub wait_on: Option<String>,
    /// The worker birth family's members, and the task record members of an
    /// `assign` or `seat-launch`, repeats included. LENIENT like `wait_on`, so
    /// outside [`KNOWN_KEYS`]: no value costs the record, and
    /// [`crate::birth::decode`] and [`crate::taskrec`] are its readers.
    pub birth: Option<crate::birth::Raw>,
    /// The ingress label an `ae web` opening carries, exactly
    /// [`crate::tracked::WEB_ORIGIN`]. LENIENT like `wait_on`, so outside
    /// [`KNOWN_KEYS`]: a missing, repeated, non-string or other value reads as
    /// `None` and never costs the record. A label only: no authority reads it.
    pub origin: Option<String>,
    /// Presence alone withholds owner authority, even for damaged or repeated marks.
    pub forwarded: bool,
    /// The key of the fleet overview a delivery carried ([`overview_hash`]).
    /// LENIENT like `wait_on`, so outside [`KNOWN_KEYS`]: a missing, repeated,
    /// non-string or ungrammatical one reads as `None` and never costs the
    /// record.
    pub overview: Option<String>,
    /// The login source a `login-suspected` record was booked under, as a
    /// versioned digest ([`crate::watchdog::login::SOURCE_KEY`]). LENIENT like
    /// `wait_on`, so outside [`KNOWN_KEYS`]: a missing, repeated, non-string,
    /// ungrammatical or later-version one, or one on any other record, reads as
    /// `None` and never costs the record.
    pub login_source: Option<String>,
    /// A `working` state's absolute quiet deadline (`state working --until`).
    /// LENIENT like `wait_on`, so outside [`KNOWN_KEYS`]: a missing, repeated,
    /// non-string or unparseable one, one not later than `ts`, one more than
    /// four hours after `ts`, or one on any other record reads as `None` and
    /// never costs the record.
    pub quiet_until: Option<Timestamp>,
    /// What a [`crate::tracked::RECEIPT_ACTION`] row recorded about one paste
    /// ae did not see submitted ([`PasteReceipt`]). LENIENT like `wait_on`, so
    /// outside [`KNOWN_KEYS`]: a missing, repeated, non-string or ungrammatical
    /// member, or any member on another record, reads as `None` and never costs
    /// the record.
    pub paste: Option<PasteReceipt>,
    /// Only a single opening verb on a `direct-pending` row proves the message
    /// opened its request. Older rows and plain mentions can carry the same `ref`.
    pub direct_opener: bool,
}

/// The facts of one paste whose submit ae did not see, as its own row records
/// them: where it went, which tool start took it, and the exact bytes pasted.
/// Read whole or not at all. It is a fact about the past: whether the pane
/// still holds those bytes is the reader's question to ask of the live pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteReceipt {
    /// The pane pasted into, `%<n>`.
    pub pane: String,
    /// That pane's `#{socket_path}` at the paste.
    pub server: String,
    /// That pane's `@ae_session_uuid` at the paste.
    pub session_uuid: String,
    /// `<slot>:<launch_id>:<tool pid>`, the seat's `launched.<slot>` row.
    pub start: String,
    /// The letters and digits of `ps -o lstart=` for that pid.
    pub identity: String,
    /// The file name of the stored body.
    pub body: String,
    /// The SHA-256 of the framed body ae held when it pasted.
    pub sha256: String,
    /// The delivery's own action.
    pub action: String,
    /// The exact pointer pasted in the body's place, for an oversize body.
    pub pointer: Option<String>,
    /// The SHA-256 of that pointer as ae held it when it pasted.
    pub pointer_sha256: Option<String>,
    /// The mark ae made for this paste into the pane, replaced by its next one.
    pub mark: String,
}

/// The longest value any receipt member but the server path may hold.
const RECEIPT_MEMBER_MAX: usize = 1024;

impl PasteReceipt {
    /// The slot, launch id and pid [`Self::start`] names.
    #[must_use]
    pub fn started(&self) -> Option<(&str, &str, u32)> {
        let mut parts = self.start.split(':');
        let (slot, launch, pid) = (parts.next()?, parts.next()?, parts.next()?);
        let digits = !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit());
        (parts.next().is_none() && !slot.is_empty() && !launch.is_empty() && digits)
            .then(|| pid.parse().ok().map(|pid| (slot, launch, pid)))
            .flatten()
    }

    /// Whether every member has the shape its writer gives it.
    #[must_use]
    pub(crate) fn well_formed(&self) -> bool {
        let named = |text: &str| {
            !text.is_empty()
                && text.len() <= RECEIPT_MEMBER_MAX
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        };
        let pane = self.pane.strip_prefix('%').is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        });
        let digest = |text: &str| {
            text.len() == 64
                && text
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        };
        pane && !self.server.is_empty()
            && crate::archive::is_canonical_uuid(&self.session_uuid)
            && self.started().is_some()
            && (1..=crate::procs::START_IDENTITY_MAX).contains(&self.identity.len())
            && self
                .identity
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric())
            && named(&self.body)
            && std::path::Path::new(&self.body)
                .extension()
                .is_some_and(|ext| ext == "txt")
            && digest(&self.sha256)
            && named(&self.action)
            && named(&self.mark)
            && self.pointer.is_some() == self.pointer_sha256.is_some()
            && self.pointer_sha256.as_deref().is_none_or(digest)
            && self
                .pointer
                .as_deref()
                .is_none_or(|text| !text.is_empty() && text.len() <= RECEIPT_MEMBER_MAX)
    }

    /// The members a receipt row carries, in the order they are written.
    #[must_use]
    pub(crate) fn members(&self) -> Vec<(&'static str, &str)> {
        let mut members = vec![
            ("paste_pane", self.pane.as_str()),
            ("paste_server", self.server.as_str()),
            ("paste_session_uuid", self.session_uuid.as_str()),
            ("paste_start", self.start.as_str()),
            ("paste_identity", self.identity.as_str()),
            ("paste_body", self.body.as_str()),
            ("paste_sha256", self.sha256.as_str()),
            ("paste_action", self.action.as_str()),
            ("paste_mark", self.mark.as_str()),
        ];
        if let Some(pointer) = &self.pointer {
            members.push(("paste_pointer", pointer.as_str()));
        }
        if let Some(digest) = &self.pointer_sha256 {
            members.push(("paste_pointer_sha256", digest.as_str()));
        }
        members
    }
}

/// The receipt a record's members spell, when every required one is there
/// exactly once as a string and all of them are well formed.
fn paste_of(fields: &[(String, Value)]) -> Option<PasteReceipt> {
    let sole = |key: &str| {
        let mut named = fields.iter().filter(|(name, _)| name == key);
        match (named.next(), named.next()) {
            (None, _) => Some(None),
            (Some((_, Value::Str(text))), None) => Some(Some(text.clone())),
            _ => None,
        }
    };
    let required = |key: &str| sole(key)?;
    let receipt = PasteReceipt {
        pane: required("paste_pane")?,
        server: required("paste_server")?,
        session_uuid: required("paste_session_uuid")?,
        start: required("paste_start")?,
        identity: required("paste_identity")?,
        body: required("paste_body")?,
        sha256: required("paste_sha256")?,
        action: required("paste_action")?,
        pointer: sole("paste_pointer")?,
        pointer_sha256: sole("paste_pointer_sha256")?,
        mark: required("paste_mark")?,
    };
    receipt.well_formed().then_some(receipt)
}

/// One half of a routing key, exactly as the record carries it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RoutingMember {
    /// The key is not in the record.
    #[default]
    Absent,
    /// The key is present and empty: the writer meant to route and did not say
    /// where.
    Invalid,
    /// The key carries a value.
    Value(String),
}

impl RoutingMember {
    /// Read one routing key off a record.
    ///
    /// # Errors
    ///
    /// [`EventError::WrongType`] when the key is present and not a string —
    /// the same rule every other known key follows.
    fn read(value: &Value, key: &'static str) -> Result<Self, EventError> {
        match value.get(key) {
            None => Ok(Self::Absent),
            Some(Value::Str(text)) if text.is_empty() => Ok(Self::Invalid),
            Some(Value::Str(text)) => Ok(Self::Value(text.clone())),
            Some(_) => Err(EventError::WrongType(key)),
        }
    }

    /// The value, when this member carries one.
    #[must_use]
    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Value(text) => Some(text),
            Self::Absent | Self::Invalid => None,
        }
    }

    /// Whether the record carries this key at all, in any state.
    #[must_use]
    pub const fn is_present(&self) -> bool {
        !matches!(self, Self::Absent)
    }
}

/// What a `ref` means, per the COMPLETE action table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefMeaning<'a> {
    /// `ask` / `review` / `reply` / `cancel` / `accept` — the request id
    /// pairing the five. A withdrawal names the request it takes back, and an
    /// acceptance the one it takes on, exactly as a reply names the one it
    /// answers.
    RequestId(&'a str),
    /// `memo` — the topic the memo was filed under.
    MemoTopic(&'a str),
    /// `recover` — the captured tool session id.
    CapturedSessionId(&'a str),
    /// `done-challenge` — the seat incarnation challenged.
    /// `wait-challenge` — the seat incarnation challenged.
    /// `wait-held` — the seat incarnation whose due wait challenge is held.
    LaunchId(&'a str),
    /// `state` — the declared work state (`working` / `waiting-user` /
    /// `waiting-agent` / `blocked` / `done`). The reader does not gate the
    /// value: a state the vocabulary does not know still renders truthfully
    /// where it is shown, and only the classifiers act on the known words.
    DeclaredState(&'a str),
    /// Any other action, where `ref` is *usually* absent — never categorically
    /// absent — so a value that turns up carries no meaning the
    /// table defines, which is not the same as carrying none at all.
    Undefined,
}

/// What one event says about the watchdog's standing verdict on an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertMeaning {
    /// The watchdog says this agent needs a human, for this reason.
    Raised(Reason),
    /// The watchdog says the condition it alerted on is over.
    Cleared,
    /// Not a watchdog verdict at all.
    Undefined,
}

/// How a reader names a participant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Identity<'a> {
    /// The routing key: slot + session, which survives a display-name change.
    Routed {
        /// `main` / `worker.<n>` / `spawned.<n>`.
        slot: &'a str,
        /// The session the slot belongs to.
        session: &'a str,
    },
    /// The routing key whose session half is also the stable `session_id`
    /// meta keeps across a rename: compared by that id against another
    /// `Stable`, by the session NAME against a [`Identity::Routed`].
    Stable {
        /// `main` / `worker.<n>` / `spawned.<n>`.
        slot: &'a str,
        /// The session name the record or reader spelled.
        session: &'a str,
        /// The canonical session id.
        id: &'a str,
    },
    /// The display name — all a pre-routing-key event carries.
    Display(&'a str),
    /// Half a routing key: routed, but to nowhere nameable.
    Unassociated,
}

impl<'a> Identity<'a> {
    /// Whether two identities name the same participant.
    ///
    /// **This lives on the type because the type's own doc already asserts the
    /// rule** — "`Unassociated` matches nothing, including another
    /// `Unassociated`" — and a rule stated beside a type but implemented in
    /// another module is a rule with two homes. The request sensor makes the
    /// same point: it is ONE definition because two copies of it drift, one
    /// checking both ends of a reply and the other only the actor end.
    ///
    /// Routing keys compare to routing keys — that is the whole point of a
    /// churn-proof key. When NEITHER side carries one, the display name is all
    /// there is, and own fallback applies.
    ///
    /// Everything else is false, and the two ways that happens are worth naming
    /// separately because both are loud-direction rulings:
    ///
    /// * a MIXED pair — one side routed, the other display-only — has nothing in
    ///   common to compare;
    /// * an [`Identity::Unassociated`] side is half a routing key, and matches
    ///   nothing INCLUDING another `Unassociated`. Two events that each failed to
    ///   say where they came from have not thereby said the same thing.
    ///
    /// ```
    /// use ae::events::Identity;
    /// let routed = Identity::Routed { slot: "main", session: "s" };
    /// assert!(routed.matches(Identity::Routed { slot: "main", session: "s" }));
    /// assert!(!routed.matches(Identity::Routed { slot: "main", session: "other" }));
    /// // A mixed pair has nothing in common to compare.
    /// assert!(!routed.matches(Identity::Display("alias:name")));
    /// // And half a key matches nothing, including its own kind.
    /// assert!(!Identity::Unassociated.matches(Identity::Unassociated));
    /// ```
    #[must_use]
    pub fn matches(self, other: Self) -> bool {
        match (self.routing(), other.routing()) {
            // Both pinned, the id decides: a renamed session still matches and
            // a reused name never does. One side unpinned: the name is all the
            // two share.
            (Some((left, left_session, left_id)), Some((right, right_session, right_id))) => {
                left == right
                    && match (left_id, right_id) {
                        (Some(left_id), Some(right_id)) => left_id == right_id,
                        _ => left_session == right_session,
                    }
            }
            _ => {
                matches!((self, other), (Self::Display(left), Self::Display(right)) if left == right)
            }
        }
    }

    /// A routing key's slot, session name and id, when this is one.
    const fn routing(self) -> Option<(&'a str, &'a str, Option<&'a str>)> {
        match self {
            Self::Routed { slot, session } => Some((slot, session, None)),
            Self::Stable { slot, session, id } => Some((slot, session, Some(id))),
            Self::Display(_) | Self::Unassociated => None,
        }
    }
}

/// A reader's own session, as the session half of a routing key: the NAME it
/// is called now, and the stable `session_id` its meta records when that row
/// is usable. A record pinned by id is judged by the id, a legacy record by
/// the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionKey<'a> {
    /// The session name.
    pub name: &'a str,
    /// The canonical `session_id`, when known.
    pub id: Option<&'a str>,
}

/// A reasoned closure of one request by retirement of its target seat.
pub(crate) const RETIRE_REQUEST: &str = "retire-request";

/// The opening of a spawn's brief: the spawner is the asker, the new seat
/// the target, and the seat's first reply answers it.
pub const ASSIGN: &str = "assign";

/// Whether a record with `action` OPENS a tracked request: an `ask`, a
/// `review`, or a spawn's [`ASSIGN`]. The one list every reader of the
/// request ledger uses.
///
/// ```
/// use ae::events::opens_request;
///
/// assert!(opens_request("ask") && opens_request("review") && opens_request("assign"));
/// assert!(!opens_request("reply") && !opens_request("spawn") && !opens_request("Assign"));
/// ```
#[must_use]
pub fn opens_request(action: &str) -> bool {
    opens_request_bytes(action.as_bytes())
}

/// [`opens_request`] over raw bytes, for the scanners that read a line
/// without parsing it.
#[must_use]
pub fn opens_request_bytes(action: &[u8]) -> bool {
    matches!(action, b"ask" | b"review") || action == ASSIGN.as_bytes()
}

impl<'a> SessionKey<'a> {
    /// A key that knows only the name: every id-pinned record is judged by
    /// the name it spelled.
    #[must_use]
    pub const fn named(name: &'a str) -> Self {
        Self { name, id: None }
    }

    /// The key a reader takes from its session's name and meta `session_id`
    /// row; an unusable row is no id.
    #[must_use]
    pub fn new(name: &'a str, id: &'a str) -> Self {
        Self {
            name,
            id: is_session_id(id).then_some(id),
        }
    }

    /// The seat at `slot` in this session.
    #[must_use]
    pub fn seat(self, slot: &'a str) -> Identity<'a> {
        match self.id {
            Some(id) => Identity::Stable {
                slot,
                session: self.name,
                id,
            },
            None => Identity::Routed {
                slot,
                session: self.name,
            },
        }
    }

    /// Whether `identity` is some seat of this session.
    #[must_use]
    pub fn holds(self, identity: Identity<'_>) -> bool {
        match identity {
            Identity::Routed { slot, .. } | Identity::Stable { slot, .. } => {
                identity.matches(self.seat(slot))
            }
            Identity::Display(_) | Identity::Unassociated => false,
        }
    }
}

/// The party that OPENED a request, as a request reader describes it.
pub(crate) struct Asker<'a> {
    /// How the reader names the opener.
    pub identity: Identity<'a>,
    /// The display name exactly as the opening record carries it.
    pub display: &'a [u8],
    /// Slot ABSENT and session PRESENT — the opener meant to route and gave
    /// only half a key. Not the same as [`Identity::Unassociated`], which a
    /// present-but-empty slot also produces.
    pub slotless: bool,
}

/// A candidate withdrawal, described the same way.
pub(crate) struct Withdrawal<'a> {
    /// How the reader names the canceller. In the display-name arm below this
    /// IS the name compared, so the record's raw actor bytes are not needed
    /// separately: a cancel that reaches that arm carries no routing member,
    /// and its identity is exactly its display name.
    pub identity: Identity<'a>,
    /// NO routing member at all — all FOUR absent. A cancel carrying a target
    /// slot or session is carrying routing data, so an actor-pair check alone
    /// is not this question.
    pub unrouted: bool,
}

/// Whether `cancel` is AUTHORIZED to withdraw a request opened by `asker`.
///
/// Routing keys against routing keys, with ONE exception: a cancel that carries
/// no routing member at all is a pre-routing-key record, and may match an
/// opener that does carry one by display name. That exception is what lets
/// `compact --digest-only` withdraw its own handover, which it opens with a
/// session and no slot and cancels with neither.
///
/// This answers WHO may withdraw, and only that. Whether a given cancel is a
/// candidate for a given opening at all — the same ref, and after it — is the
/// caller's, because each reader scans in its own direction.
#[must_use]
pub(crate) fn withdraws(asker: &Asker<'_>, cancel: &Withdrawal<'_>) -> bool {
    match cancel.identity {
        Identity::Display(actor)
            if cancel.unrouted
                && (matches!(asker.identity, Identity::Routed { .. }) || asker.slotless) =>
        {
            !actor.is_empty() && asker.display == actor.as_bytes()
        }
        identity => asker.identity.matches(identity),
    }
}

/// Whether a reply's TARGET names an EXTERNAL slotless asker — the ONE arm
/// that closes a request the strict mirror leaves pending.
///
/// **RULED (operational lead, 2026-09-17).** `ae compact` opens its seat
/// checkpoints and `ae reboot` its handover as `ae:seats:<uuid>` /
/// `ae:reboot:<uuid>` with a session and no slot: `Identity::Unassociated` by
/// the same routing-key rule [`withdraws`] answers WHO for. The strict mirror
/// leaves such a request PENDING, because its own target's reply carries no
/// routing key the asker could match — and this arm closes it. The seat's
/// reply names that sender by DISPLAY, and the arm accepts exactly that: the
/// asker unassociated AND displayed in an external namespace
/// ([`crate::tracked::is_external`] — the two chat bridges and ae's own `ae:`
/// verbs), with `reply_target` byte-equal to the asker's display.
///
/// Everything else is the strict mirror's: an ordinary unassociated display
/// closes nothing, and a reply that names another display never closes this
/// request. ONE owner, because two readers (the view's sensor and the
/// watchdog's ledger pass) judge the same ledger.
#[must_use]
pub(crate) fn answers_external_asker(
    asker: Identity<'_>,
    asker_display: &[u8],
    reply_target: &[u8],
) -> bool {
    matches!(asker, Identity::Unassociated)
        && std::str::from_utf8(asker_display).is_ok_and(crate::tracked::is_external)
        && reply_target == asker_display
}

/// Why a line is not an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventError {
    /// The line is not JSON at all.
    NotJson(json::ParseError),
    /// The line is JSON, but not an object.
    NotAnObject,
    /// A required key is missing or empty.
    MissingKey(&'static str),
    /// `ts` is present but not the documented spelling.
    UnreadableTimestamp(String),
    /// A key the schema DOES define, appearing more than once in one record.
    DuplicateKey(&'static str),
    /// A key the schema DOES define, carrying a value of the wrong JSON type —
    /// `"ref": 7`, a numeric `target`, an object `summary`.
    WrongType(&'static str),
}

impl std::fmt::Display for EventError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotJson(source) => write!(f, "{source}"),
            Self::NotAnObject => write!(f, "not a json object"),
            Self::MissingKey(key) => write!(f, "missing required key: {key}"),
            Self::UnreadableTimestamp(text) => write!(f, "unreadable ts: {text}"),
            Self::WrongType(key) => write!(f, "wrong json type for key: {key}"),
            Self::DuplicateKey(key) => write!(f, "duplicate key: {key}"),
        }
    }
}

impl std::error::Error for EventError {}

impl Event {
    /// Read one event from a JSON line.
    ///
    /// # Errors
    ///
    /// Returns [`EventError`] when the line is not JSON, is not an object, or
    /// is missing one of three required keys.
    ///
    /// ```
    /// let e = ae::events::Event::parse_line(
    ///     r#"{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"done"}"#,
    /// )?;
    /// assert_eq!(e.action, "done");
    /// assert_eq!(e.summary, None);
    /// # Ok::<(), ae::events::EventError>(())
    /// ```
    pub fn parse_line(line: &str) -> Result<Self, EventError> {
        let value = json::parse(line).map_err(EventError::NotJson)?;
        Self::from_json(&value)
    }

    /// [`Event::parse_line`] with the record's strict [`OriginMember`], read
    /// from the same parsed value.
    ///
    /// # Errors
    ///
    /// As [`Event::parse_line`].
    pub fn parse_line_with_origin(line: &str) -> Result<(Self, OriginMember), EventError> {
        let value = json::parse(line).map_err(EventError::NotJson)?;
        Ok((Self::from_json(&value)?, origin_member(&value)))
    }

    /// Read one event from an already-parsed JSON value.
    ///
    /// # Errors
    ///
    /// As [`Event::parse_line`], minus the JSON syntax case.
    pub fn from_json(value: &Value) -> Result<Self, EventError> {
        let Value::Obj(fields) = value else {
            return Err(EventError::NotAnObject);
        };
        reject_duplicate_known_keys(fields)?;
        let ts_text = required(value, "ts")?;
        let ts = Timestamp::parse(ts_text)
            .ok_or_else(|| EventError::UnreadableTimestamp(ts_text.to_owned()))?;
        let mut event = Self {
            ts,
            actor: required(value, "actor")?.to_owned(),
            action: required(value, "action")?.to_owned(),
            target: optional(value, "target")?,
            reference: optional(value, "ref")?,
            summary: optional(value, "summary")?,
            unverifiable: match value.get("unverifiable") {
                None => None,
                Some(Value::Str(reason)) => Some(reason.clone()),
                Some(_) => return Err(EventError::WrongType("unverifiable")),
            },
            relay_origin: match value.get("relay_origin") {
                None => None,
                Some(Value::Str(origin)) => Some(origin.clone()),
                Some(_) => return Err(EventError::WrongType("relay_origin")),
            },
            owner_input: match value.get("owner_input") {
                None => None,
                Some(Value::Str(id)) => Some(id.clone()),
                Some(_) => return Err(EventError::WrongType("owner_input")),
            },
            relay_mode: match value.get("relay_mode") {
                None => None,
                Some(Value::Str(mode)) => Some(mode.clone()),
                Some(_) => return Err(EventError::WrongType("relay_mode")),
            },
            outcome: match value.get("outcome") {
                None => None,
                Some(Value::Str(outcome)) => Some(outcome.clone()),
                Some(_) => return Err(EventError::WrongType("outcome")),
            },
            reason: match value.get("reason") {
                None => None,
                Some(Value::Str(reason)) => Some(reason.clone()),
                Some(_) => return Err(EventError::WrongType("reason")),
            },
            actor_slot: RoutingMember::read(value, "actor_slot")?,
            actor_session: RoutingMember::read(value, "actor_session")?,
            target_slot: RoutingMember::read(value, "target_slot")?,
            target_session: RoutingMember::read(value, "target_session")?,
            actor_session_id: RoutingMember::read(value, "actor_session_id")?,
            target_session_id: RoutingMember::read(value, "target_session_id")?,
            actor_launch_id: RoutingMember::read(value, "actor_launch_id")?,
            target_launch_id: RoutingMember::read(value, "target_launch_id")?,
            cross_session: optional_bool(value, "cross_session")?,
            target_server: optional(value, "target_server")?,
            target_pane: optional(value, "target_pane")?,
            target_session_uuid: optional(value, "target_session_uuid")?,
            caller_server: optional(value, "caller_server")?,
            caller_pane: optional(value, "caller_pane")?,
            caller_session_uuid: optional(value, "caller_session_uuid")?,
            identity_gap: optional(value, "identity_gap")?,
            body_file: optional(value, "body_file")?,
            wait_on: None,
            birth: None,
            forwarded: value.get("forwarded").is_some(),
            origin: None,
            overview: None,
            login_source: None,
            quiet_until: None,
            paste: None,
            direct_opener: false,
        };
        if event.action == "direct-pending" {
            let mut verbs = fields.iter().filter(|(key, _)| key == "direct_action");
            event.direct_opener = matches!(
                (verbs.next(), verbs.next()),
                (Some((_, Value::Str(verb))), None) if matches!(verb.as_str(), "ask" | "review")
            );
        }
        if event.action == "state" && event.reference.as_deref() == Some("waiting-agent") {
            event.wait_on = wait_on_of(fields);
        }
        if event.action == "state" && event.reference.as_deref() == Some("working") {
            event.quiet_until = quiet_until_of(fields, event.ts);
        }
        event.birth = crate::birth::Raw::of(&event.action, fields);
        event.origin = origin_of(fields);
        event.overview = overview_of(fields);
        if event.action == crate::watchdog::login::SUSPECTED_ACTION {
            event.login_source = login_source_of(fields);
        }
        if event.action == crate::tracked::RECEIPT_ACTION {
            event.paste = paste_of(fields);
        }
        Ok(event)
    }

    /// What this event's `ref` means.
    ///
    /// ```
    /// let memo = ae::events::Event::parse_line(
    ///     r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"memo","ref":"design"}"#,
    /// )?;
    /// assert_eq!(memo.ref_meaning(), ae::events::RefMeaning::MemoTopic("design"));
    /// # Ok::<(), ae::events::EventError>(())
    /// ```
    #[must_use]
    pub fn ref_meaning(&self) -> RefMeaning<'_> {
        let Some(value) = self.reference.as_deref() else {
            return RefMeaning::Undefined;
        };
        match self.action.as_str() {
            "ask" | "review" | ASSIGN | "reply" | "cancel" | "accept" | RETIRE_REQUEST => {
                RefMeaning::RequestId(value)
            }
            "memo" => RefMeaning::MemoTopic(value),
            "recover" => RefMeaning::CapturedSessionId(value),
            "done-challenge" | "wait-challenge" | "wait-held" => RefMeaning::LaunchId(value),
            "state" => RefMeaning::DeclaredState(value),
            _ => RefMeaning::Undefined,
        }
    }

    /// The work state this record DECLARES, if any.
    #[must_use]
    pub fn declared_state(&self) -> Option<&str> {
        match self.ref_meaning() {
            RefMeaning::DeclaredState(state) => Some(state),
            _ if self.action == "done" => Some("done"),
            _ => None,
        }
    }

    /// The watchdog's `wait-held` record (#225), typed: the held wait state,
    /// the hold reason and, for a target hold, the waited-on agent. `None`
    /// for any other actor or action and for a summary that is not exactly
    /// [`crate::watchdog::wait_held_summary`]'s grammar.
    #[must_use]
    pub fn wait_held(
        &self,
    ) -> Option<(
        crate::watchdog::WaitState,
        crate::watchdog::HoldReason,
        Option<&str>,
    )> {
        use crate::watchdog::{HoldReason, WaitState};
        if self.actor != crate::watchdog::WATCHDOG_ACTOR
            || self.action != crate::watchdog::WAIT_HELD_ACTION
        {
            return None;
        }
        let (word, rest) = self.summary.as_deref()?.split_once(" held: ")?;
        let state = [WaitState::WaitingAgent, WaitState::Blocked]
            .into_iter()
            .find(|state| state.as_str() == word)?;
        if rest == HoldReason::Unchanged.word() {
            return Some((state, HoldReason::Unchanged, None));
        }
        let agent = rest
            .strip_prefix(HoldReason::Target.word())?
            .strip_prefix(" on ")?;
        (state == WaitState::WaitingAgent && crate::config::is_agent_name(agent)).then_some((
            state,
            HoldReason::Target,
            Some(agent),
        ))
    }

    /// How to name this event's actor, preferring the routing key.
    #[must_use]
    pub fn actor_identity(&self) -> Identity<'_> {
        identity(
            &self.actor_slot,
            &self.actor_session,
            &self.actor_session_id,
            &self.actor,
        )
    }

    /// How to name this event's target, or `None` when it has none.
    #[must_use]
    pub fn target_identity(&self) -> Option<Identity<'_>> {
        let display = self.target.as_deref()?;
        Some(identity(
            &self.target_slot,
            &self.target_session,
            &self.target_session_id,
            display,
        ))
    }

    /// The watchdog verdict this event carries — alert-derived half.
    #[must_use]
    pub fn alert_meaning(&self) -> AlertMeaning {
        match self.action.as_str() {
            "alert" => AlertMeaning::Raised(alert_class(self.summary.as_deref())),
            // The watchdog's own retractions. The ACTION decides, never the
            // summary: a `dead-cleared` that quotes the dead alert it retracts
            // is still a retraction.
            "alert-cleared" | "throttle-cleared" | "dead-cleared" | "human-prompt-cleared" => {
                AlertMeaning::Cleared
            }
            // A CARRIER, and the ACTION is the whole discrimination: an owner
            // plus an active contribution is wanted, `target` names the owner,
            // and `throttled` names the contribution outright.
            "throttled" => AlertMeaning::Raised(Reason::Throttled),
            // The vendor's usage limit, a rank-3 sibling of `blocked`.
            "limit" => AlertMeaning::Raised(Reason::Limit),
            // A prompt only the human may answer reuses the EXISTING `Blocked`
            // reason: the seven-reason contract is frozen, and a seat waiting
            // on a modal IS blocked on a human. The event summary and the
            // Notify line carry which seat and what to press.
            "human-prompt" => AlertMeaning::Raised(Reason::Blocked),
            // The watchdog lifecycle's own audit (`watchdog-start` /
            // `watchdog-stop`) falls through here: who turned it off or on
            // carries no verdict about any agent. Pinned below.
            _ => AlertMeaning::Undefined,
        }
    }
}

/// The `working` state member that carries a `state working --until` deadline.
pub const QUIET_UNTIL: &str = "quiet_until";

/// The longest quiet period a [`QUIET_UNTIL`] deadline may name, in seconds:
/// four hours after the record's `ts`.
pub const QUIET_CAP_SECS: u32 = 14_400;

/// The summary a usage-limit `limit` record opens with.
pub const LIMIT_USAGE: &str = "vendor usage limit reached";
/// The summary a billing-refusal `limit` record opens with.
pub const LIMIT_BILLING: &str = "vendor billing blocked";
/// The summary a spent-subscription `limit` record opens with.
pub const LIMIT_ACCOUNT: &str = "vendor account blocked";

/// The head a `limit` record's summary opens with for a block of `kind`.
#[must_use]
pub const fn limit_head(kind: crate::vendorblock::Kind) -> &'static str {
    match kind {
        crate::vendorblock::Kind::Billing => LIMIT_BILLING,
        crate::vendorblock::Kind::Account => LIMIT_ACCOUNT,
    }
}

/// What a `limit` record says the vendor refused, when it is an account block
/// and not a usage limit: the one reading of the heads above.
#[must_use]
pub fn limit_block_kind(event: &Event) -> Option<crate::vendorblock::Kind> {
    if event.action != "limit" {
        return None;
    }
    let summary = event.summary.as_deref()?;
    [
        crate::vendorblock::Kind::Billing,
        crate::vendorblock::Kind::Account,
    ]
    .into_iter()
    .find(|kind| summary.starts_with(limit_head(*kind)))
}

/// The summary an unreachable failure's one `alert` opens with.
pub const UNREACHABLE: &str = "nudge unreachable/occupied";
/// The summary the `alert-cleared` that ends it opens with.
pub const REACHABLE_AGAIN: &str = "reachable again";
/// An idle box settles a refusal without claiming a turn reached it.
pub(crate) const BOX_FREE_AGAIN: &str = "reachable again — the box is free again";

pub(crate) fn box_recovered(event: &Event) -> bool {
    event.actor == "watchdog"
        && event.action == "alert-cleared"
        && event.summary.as_deref() == Some(BOX_FREE_AGAIN)
}

/// The summary the seat-level unreachable `alert` opens with (audit F9).
pub const SEAT_UNREACHABLE: &str = "seat unreachable";

/// Whether `event` is the unreachable failure's `alert` or the `alert-cleared`
/// that ends it: the one reading of both words.
pub(crate) fn unreachable_word(event: &Event) -> bool {
    let summary = event.summary.as_deref().unwrap_or_default();
    match event.action.as_str() {
        "alert" => summary.starts_with(UNREACHABLE),
        "alert-cleared" => summary.starts_with(REACHABLE_AGAIN),
        _ => false,
    }
}

/// Whether `event` is a pasted turn whose submit was confirmed: the delivery
/// that ends an unreachable failure.
pub(crate) fn landed(event: &Event) -> bool {
    pasted_turn(event)
        && event.unverifiable.as_deref() != Some(crate::tracked::PASTE_HELD)
        && !crate::tracked::summary_is_unconfirmed(event.summary.as_deref())
}

/// Whether `event` is the record of a turn pasted into its target, whatever it
/// says of the submit. An `interrupt` is one only with its message body; a bare
/// one sent keys alone.
pub(crate) fn pasted_turn(event: &Event) -> bool {
    match event.action.as_str() {
        "send" | "ask" | "review" | "reply" | "relay" | "nudge" | "done-challenge"
        | "wait-challenge" | "target-moved" | "limit-wake" => true,
        crate::watchdog::LIMIT_PROBE_ACTION | crate::watchdog::API_RETRY_ACTION => {
            event.outcome.as_deref() != Some("refused")
        }
        "interrupt" => event
            .body_file
            .as_deref()
            .is_some_and(|file| !file.is_empty()),
        _ => false,
    }
}

/// The reason an incumbent alert `summary` names.
fn alert_class(summary: Option<&str>) -> Reason {
    let summary = summary.unwrap_or_default();
    if summary.contains("not sweeping") {
        return Reason::Stale;
    }
    // Both spellings, because the incumbent matches both and the match is
    // case-SENSITIVE in every implementation of it.
    if ["dead", "dropped", "missing", "MISSING"]
        .iter()
        .any(|mark| summary.contains(mark))
    {
        return Reason::Dead;
    }
    if summary.contains("throttl") {
        return Reason::Throttled;
    }
    // "max nudges reached (...)", and every alert shape not yet enumerated.
    Reason::Stale
}

/// The identity rule in one sentence: BOTH halves present and valid route —
/// by the session id when the record carries a canonical one, by the session
/// name when it carries none — NOTHING present falls back to the display name,
/// and everything between, a present but unusable id included, identifies
/// nobody.
fn identity<'a>(
    slot: &'a RoutingMember,
    session: &'a RoutingMember,
    id: &'a RoutingMember,
    display: &'a str,
) -> Identity<'a> {
    match (slot, session, id) {
        (RoutingMember::Value(slot), RoutingMember::Value(session), RoutingMember::Absent) => {
            Identity::Routed { slot, session }
        }
        (RoutingMember::Value(slot), RoutingMember::Value(session), RoutingMember::Value(id))
            if is_session_id(id) =>
        {
            Identity::Stable { slot, session, id }
        }
        (RoutingMember::Absent, RoutingMember::Absent, RoutingMember::Absent) => {
            Identity::Display(display)
        }
        _ => Identity::Unassociated,
    }
}

/// Whether `text` is a usable routing session id: the canonical lowercase
/// UUID spelling meta's `session_id` row carries, and nothing else.
#[must_use]
pub(crate) fn is_session_id(text: &str) -> bool {
    crate::archive::is_canonical_uuid(text)
}

/// The journal schema a record was written under, read off its
/// `schema_version` member. Descriptive metadata only: no reader routes on it,
/// and the member is not part of [`Event`], so it never changes a record's
/// meaning or its equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaVersion {
    /// A readable version. An absent member, and `0`, are `V(0)`: a record
    /// written before the field existed. ae writes `1`.
    V(u32),
    /// Present but not one integer in `0..=u32::MAX`: a wrong type, a float, a
    /// negative or too large number, the key twice, or not an object at all.
    Unreadable,
}

/// Read the schema version of one record. Never an error: a record is not
/// refused for what this says.
///
/// ```
/// use ae::events::{SchemaVersion, schema_version};
///
/// let v = |text| schema_version(&ae::json::parse(text).unwrap());
/// assert_eq!(v(r#"{"ts":"t"}"#), SchemaVersion::V(0));
/// assert_eq!(v(r#"{"schema_version":1}"#), SchemaVersion::V(1));
/// assert_eq!(v(r#"{"schema_version":"1"}"#), SchemaVersion::Unreadable);
/// ```
#[must_use]
pub fn schema_version(record: &Value) -> SchemaVersion {
    let Value::Obj(fields) = record else {
        return SchemaVersion::Unreadable;
    };
    let mut members = fields.iter().filter(|(key, _)| key == "schema_version");
    match (members.next(), members.next()) {
        (None, _) => SchemaVersion::V(0),
        (Some((_, Value::Num(n))), None) => {
            u32::try_from(*n).map_or(SchemaVersion::Unreadable, SchemaVersion::V)
        }
        _ => SchemaVersion::Unreadable,
    }
}

/// Every key this schema defines.
const KNOWN_KEYS: [&str; 29] = [
    "ts",
    "actor",
    "action",
    "target",
    "ref",
    "summary",
    "unverifiable",
    "relay_origin",
    "owner_input",
    "relay_mode",
    "outcome",
    "reason",
    "actor_slot",
    "actor_session",
    "target_slot",
    "target_session",
    "actor_session_id",
    "target_session_id",
    "cross_session",
    "target_server",
    "target_pane",
    "target_session_uuid",
    "caller_server",
    "caller_pane",
    "caller_session_uuid",
    "identity_gap",
    "body_file",
    "actor_launch_id",
    "target_launch_id",
];

/// Refuse a record that names any KNOWN key twice.
fn reject_duplicate_known_keys(fields: &[(String, Value)]) -> Result<(), EventError> {
    for known in KNOWN_KEYS {
        if fields.iter().filter(|(key, _)| key == known).count() > 1 {
            return Err(EventError::DuplicateKey(known));
        }
    }
    Ok(())
}

/// The one `wait_on` string a record carries, when it carries exactly one
/// that the target grammar admits.
fn wait_on_of(fields: &[(String, Value)]) -> Option<String> {
    let mut named = fields.iter().filter(|(key, _)| key == "wait_on");
    let (_, Value::Str(text)) = named.next()? else {
        return None;
    };
    if named.next().is_some() {
        return None;
    }
    crate::wait_on::Target::parse(text, "").map(|_| text.clone())
}

/// The record's one [`QUIET_UNTIL`] deadline, when it is exactly one string
/// timestamp later than `ts` and at most [`QUIET_CAP_SECS`]
/// after it.
fn quiet_until_of(fields: &[(String, Value)], ts: Timestamp) -> Option<Timestamp> {
    let mut named = fields.iter().filter(|(key, _)| key == QUIET_UNTIL);
    let (_, Value::Str(text)) = named.next()? else {
        return None;
    };
    if named.next().is_some() {
        return None;
    }
    let until = Timestamp::parse(text)?;
    let cap = ts.epoch().saturating_add(i64::from(QUIET_CAP_SECS));
    (until.epoch() > ts.epoch() && until.epoch() <= cap).then_some(until)
}

/// What a record's `origin` member strictly is ([`origin_member`]).
/// [`Event::origin`] is a lenient label that reads a damaged member as none;
/// a reader that decides whose record a row is keeps the two apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginMember {
    /// No `origin` member.
    Absent,
    /// Exactly one member, exactly [`crate::tracked::WEB_ORIGIN`].
    Web,
    /// A repeated member, another type or another value.
    Malformed,
}

/// The strict [`OriginMember`] of one parsed record; anything but an object
/// is [`OriginMember::Malformed`].
#[must_use]
pub fn origin_member(value: &Value) -> OriginMember {
    let Value::Obj(fields) = value else {
        return OriginMember::Malformed;
    };
    let mut named = fields.iter().filter(|(key, _)| key == "origin");
    match (named.next(), named.next()) {
        (None, _) => OriginMember::Absent,
        (Some((_, Value::Str(text))), None) if text == crate::tracked::WEB_ORIGIN => {
            OriginMember::Web
        }
        _ => OriginMember::Malformed,
    }
}

/// The record's one `origin` member when it is exactly the web label: any
/// other value, a repeat or another type reads as no label.
fn origin_of(fields: &[(String, Value)]) -> Option<String> {
    let mut named = fields.iter().filter(|(key, _)| key == "origin");
    let (_, Value::Str(text)) = named.next()? else {
        return None;
    };
    (named.next().is_none() && text == crate::tracked::WEB_ORIGIN).then(|| text.clone())
}

/// The record's one `overview` member, when it is exactly one readable key.
fn overview_of(fields: &[(String, Value)]) -> Option<String> {
    let mut named = fields.iter().filter(|(key, _)| key == "overview");
    let (_, Value::Str(text)) = named.next()? else {
        return None;
    };
    (named.next().is_none() && overview_hash(text).is_some()).then(|| text.clone())
}

/// The record's one `login_source` member, when it is exactly one value this
/// core can compare.
fn login_source_of(fields: &[(String, Value)]) -> Option<String> {
    let mut named = fields
        .iter()
        .filter(|(key, _)| key == crate::watchdog::login::SOURCE_KEY);
    let (_, Value::Str(text)) = named.next()? else {
        return None;
    };
    (named.next().is_none() && crate::watchdog::login::is_source(text)).then(|| text.clone())
}

/// The semantic hash an overview key names: 32 lowercase hex digits, a colon,
/// and the occurrence of its paste, at most 40 letters, digits and hyphens.
pub(crate) fn overview_hash(key: &str) -> Option<&str> {
    let (hash, occurrence) = key.split_once(':')?;
    let hex = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    let named = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
    (hash.len() == 32
        && hash.bytes().all(hex)
        && (1..=40).contains(&occurrence.len())
        && occurrence.bytes().all(named))
    .then_some(hash)
}

/// A required string key.
fn required<'a>(value: &'a Value, key: &'static str) -> Result<&'a str, EventError> {
    match value.get(key) {
        Some(Value::Str(text)) if !text.is_empty() => Ok(text),
        None | Some(Value::Str(_)) => Err(EventError::MissingKey(key)),
        Some(_) => Err(EventError::WrongType(key)),
    }
}

/// An optional string key of the trio — `target`, `ref`, `summary`.
///
/// # Errors
///
/// [`EventError::WrongType`] when the key is present and not a string.
fn optional(value: &Value, key: &'static str) -> Result<Option<String>, EventError> {
    match value.get(key) {
        None => Ok(None),
        Some(Value::Str(text)) if text.is_empty() => Ok(None),
        Some(Value::Str(text)) => Ok(Some(text.clone())),
        Some(_) => Err(EventError::WrongType(key)),
    }
}

/// An optional boolean key, absent meaning false.
fn optional_bool(value: &Value, key: &'static str) -> Result<bool, EventError> {
    match value.get(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(EventError::WrongType(key)),
    }
}

/// A position in the event stream: which generation, and how far into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cursor {
    /// Which generation this offset counts into.
    pub generation: u64,
    /// Bytes consumed, always landing just past a complete record.
    pub offset: u64,
}

/// Complete journal bytes and their parsed records, kept by one reader.
/// An exact prefix comparison proves append; identity is the replacement
/// cost policy, not a substitute for the byte proof.
#[derive(Debug, Default)]
pub struct Held {
    bytes: Vec<u8>,
    /// The strict origin member of each held event, from the same parse.
    origins: Vec<OriginMember>,
    key: Option<(u64, u64)>,
    drain: Option<Drain>,
    clean: bool,
    /// How often the held prefix was thrown away. With the cursor it names the
    /// bytes this reader has proven.
    resets: u64,
}

impl Held {
    /// An answer about the held bytes is keyed on this too: after a reset the
    /// cursor alone can read as before.
    pub(crate) const fn resets(&self) -> u64 {
        self.resets
    }

    fn discard(&mut self) {
        *self = Self {
            resets: self.resets.wrapping_add(1),
            ..Self::default()
        };
    }

    /// The file key last supplied to the proof.
    pub(crate) const fn key(&self) -> Option<(u64, u64)> {
        self.key
    }

    /// The strict [`OriginMember`] of each held event, in order, read from the
    /// same parse as the event; a reader pairs it with [`Self::events`].
    pub(crate) fn origins(&self) -> &[OriginMember] {
        &self.origins
    }

    /// Prove the complete prefix or discard it. Pure, shared by both reads.
    pub(crate) fn prefix(&mut self, bytes: &[u8], key: Option<(u64, u64)>) -> usize {
        // A pure strict read has no file key. Its first runtime observation
        // may adopt one after the exact byte proof; a known key never changes
        // without discarding the prefix.
        if (self.key.is_some() && self.key != key) || !bytes.starts_with(&self.bytes) {
            self.discard();
        }
        self.key = key;
        self.bytes.len()
    }

    pub(crate) fn strict_prefix(&mut self, bytes: &[u8], key: Option<(u64, u64)>) -> usize {
        let start = self.prefix(bytes, key);
        if !self.clean {
            self.bytes.clear();
            self.origins.clear();
            self.drain = None;
            return 0;
        }
        start
    }

    pub(crate) fn events(&self) -> Vec<Event> {
        self.drain
            .as_ref()
            .map(|read| read.events.clone())
            .unwrap_or_default()
    }

    pub(crate) fn lines(&self) -> usize {
        self.bytes
            .split(|byte| *byte == b'\n')
            .count()
            .saturating_sub(1)
    }

    /// Lenient follow: a torn last record is retained for the next read.
    #[doc(hidden)]
    pub fn read_bytes(&mut self, mut bytes: Vec<u8>, key: Option<(u64, u64)>) -> &Drain {
        let start = self.prefix(&bytes, key);
        let (tail, origins) = EventLog::parse_with_origins(
            &bytes[start..],
            Cursor {
                generation: 0,
                offset: start as u64,
            },
        );
        self.origins.extend(origins);
        let read = self.drain.get_or_insert_with(|| Drain {
            events: Vec::new(),
            cursor: Cursor::default(),
            skipped: Vec::new(),
            drained: true,
        });
        read.events.extend(tail.events);
        read.skipped.extend(tail.skipped);
        read.cursor = tail.cursor;
        read.drained = tail.drained;
        let complete = crate::event_text::complete_prefix(&bytes).len();
        bytes.truncate(complete);
        self.clean = read.skipped.is_empty() && !bytes.contains(&b'\r');
        self.bytes = bytes;
        read
    }

    pub(crate) fn keep_strict(
        &mut self,
        bytes: Vec<u8>,
        events: Vec<Event>,
        origins: Vec<OriginMember>,
    ) {
        self.origins = origins;
        self.drain = Some(Drain {
            events,
            cursor: Cursor {
                generation: 0,
                offset: bytes.len() as u64,
            },
            skipped: Vec::new(),
            drained: true,
        });
        self.bytes = bytes;
        self.clean = true;
    }

    /// Read the opened file once; its fd supplies the identity for the proof.
    pub(crate) fn open(&mut self, dir: &Path) -> io::Result<&Drain> {
        let log = EventLog::discover(dir);
        let (bytes, identity) = match log.read_bytes(Cursor::default()) {
            Ok(read) => read,
            Err(why) => {
                self.discard();
                return Err(why);
            }
        };
        Ok(self.read_bytes(bytes, identity.map(crate::store::Identity::file_key)))
    }

    pub(crate) fn session(&mut self, dir: &Path) -> io::Result<crate::session::SessionRead> {
        let read = self.open(dir)?;
        let name = dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let id = crate::meta::session_id_in(dir);
        Ok(crate::session::SessionRead::from_drain_in(
            read,
            SessionKey::new(name, &id),
        ))
    }
}

impl Cursor {
    /// The start of `generation`.
    #[must_use]
    pub const fn start_of(generation: u64) -> Self {
        Self {
            generation,
            offset: 0,
        }
    }
}

/// A line that was read but was not an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedLine {
    /// Which generation it came from.
    pub generation: u64,
    /// Byte offset of the line's first byte within that generation.
    pub offset: u64,
    /// Why it was skipped.
    pub reason: EventError,
}

/// The result of draining one generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drain {
    /// The events read, in file order.
    pub events: Vec<Event>,
    /// Where to resume.
    pub cursor: Cursor,
    /// Lines that were not events.
    pub skipped: Vec<SkippedLine>,
    /// Whether this generation was read to a stable end — nothing but a
    /// possible partial record remains.
    pub drained: bool,
}

/// One generation's backing file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationSource {
    /// The generation number.
    pub generation: u64,
    /// Where its records live.
    pub path: PathBuf,
}

/// The bytes [`EventLog::drain`] hands its parser are counted by tests alone.
#[cfg(not(test))]
fn count_parsed(_: usize) {}

/// A session's event stream, as an ordered set of generations.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EventLog {
    sources: Vec<GenerationSource>,
}

impl EventLog {
    /// The generations of the session directory at `dir`.
    #[must_use]
    pub fn discover(dir: &Path) -> Self {
        Self {
            sources: vec![GenerationSource {
                generation: 0,
                path: dir.join(crate::store::EVENTS),
            }],
        }
    }

    /// Build a log over the generations given, ordered by generation number.
    #[must_use]
    pub fn from_sources<I: IntoIterator<Item = GenerationSource>>(sources: I) -> Self {
        let mut sources: Vec<_> = sources.into_iter().collect();
        sources.sort_by_key(|source| source.generation);
        Self { sources }
    }

    /// The generations this log spans, lowest first.
    #[must_use]
    pub fn sources(&self) -> &[GenerationSource] {
        &self.sources
    }

    /// Read one generation from `cursor`, consuming only complete records.
    ///
    /// # Errors
    ///
    /// Returns the underlying [`io::Error`] when the generation's file exists
    /// and cannot be opened or read, and [`io::ErrorKind::InvalidData`] when
    /// `cursor.offset` is past the file's end — a container truncated, rotated
    /// or replaced beneath the reader.
    pub fn drain(&self, cursor: Cursor) -> io::Result<Drain> {
        let (bytes, _) = self.read_bytes(cursor)?;
        Ok(Self::parse_bytes(&bytes, cursor))
    }

    fn read_bytes(&self, cursor: Cursor) -> io::Result<(Vec<u8>, Option<crate::store::Identity>)> {
        let Some(source) = self
            .sources
            .iter()
            .find(|source| source.generation == cursor.generation)
        else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no generation {}", cursor.generation),
            ));
        };

        // ONE case is blessed: a fresh session that has not written its first
        // event.
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the event-log read — see clippy.toml"
        )]
        let mut file = match File::open(&source.path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound && cursor == Cursor::default() => {
                return Ok((Vec::new(), None));
            }
            Err(err) => return Err(err),
        };

        // The same evidence, the other way round: an offset past the end means
        // the container was truncated, rotated or replaced under the reader.
        let meta = file.metadata()?;
        let length = meta.len();
        if cursor.offset > length {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "generation {} cursor at {} is past its {length}-byte end: history was lost",
                    cursor.generation, cursor.offset
                ),
            ));
        }

        file.seek(SeekFrom::Start(cursor.offset))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok((bytes, crate::store::Identity::from_meta(&meta)))
    }

    /// The existing lenient parser, independent of a backing file.
    #[doc(hidden)]
    #[must_use]
    pub fn parse_bytes(bytes: &[u8], cursor: Cursor) -> Drain {
        Self::parse_records(bytes, cursor, (None, None))
    }

    /// Source positions let doctor compare the last start with the last skip.
    pub(crate) fn positioned(bytes: &[u8]) -> (Drain, Vec<Cursor>) {
        let mut ends = Vec::new();
        let drain = Self::parse_records(bytes, Cursor::default(), (Some(&mut ends), None));
        (drain, ends)
    }

    /// [`EventLog::parse_bytes`] with the strict [`OriginMember`] of each
    /// event, read from the same parse.
    fn parse_with_origins(bytes: &[u8], cursor: Cursor) -> (Drain, Vec<OriginMember>) {
        let mut origins = Vec::new();
        let drain = Self::parse_records(bytes, cursor, (None, Some(&mut origins)));
        (drain, origins)
    }

    /// [`EventLog::parse_bytes`], pushing the cursor just past each event's
    /// record onto `ends` when the caller asked for positions, and each
    /// event's strict origin member onto `origins` when it asked for them.
    fn parse_records(
        bytes: &[u8],
        cursor: Cursor,
        (mut ends, mut origins): (Option<&mut Vec<Cursor>>, Option<&mut Vec<OriginMember>>),
    ) -> Drain {
        count_parsed(bytes.len());

        let mut events = Vec::new();
        let mut skipped = Vec::new();
        let mut consumed: u64 = 0;
        for record in bytes.split_inclusive(|byte| *byte == b'\n') {
            if record.last() != Some(&b'\n') {
                // A partial trailing record.
                break;
            }
            let offset = cursor.offset.saturating_add(consumed);
            consumed = consumed.saturating_add(record.len() as u64);
            let Ok(text) = std::str::from_utf8(record) else {
                // Not text, so not a JSON object either.
                skipped.push(SkippedLine {
                    generation: cursor.generation,
                    offset,
                    reason: EventError::NotAnObject,
                });
                continue;
            };
            let line = text.trim_end_matches(['\n', '\r']);
            if line.trim().is_empty() {
                continue;
            }
            let parsed = match json::parse(line) {
                Ok(value) => Event::from_json(&value).map(|event| (event, origin_member(&value))),
                Err(why) => Err(EventError::NotJson(why)),
            };
            match parsed {
                Ok((event, origin)) => {
                    events.push(event);
                    if let Some(origins) = origins.as_deref_mut() {
                        origins.push(origin);
                    }
                    if let Some(ends) = ends.as_deref_mut() {
                        ends.push(Cursor {
                            generation: cursor.generation,
                            offset: cursor.offset.saturating_add(consumed),
                        });
                    }
                }
                Err(reason) => skipped.push(SkippedLine {
                    generation: cursor.generation,
                    offset,
                    reason,
                }),
            }
        }

        let partial = consumed < bytes.len() as u64;
        Drain {
            events,
            cursor: Cursor {
                generation: cursor.generation,
                offset: cursor.offset.saturating_add(consumed),
            },
            skipped,
            drained: !partial,
        }
    }

    /// The cursor that follows `drain`'s, advancing a generation when — and
    /// only when — the current one is finished and a later one exists.
    #[must_use]
    pub fn next_cursor(&self, drain: &Drain) -> Cursor {
        if !drain.drained {
            return drain.cursor;
        }
        self.sources
            .iter()
            .find(|source| source.generation > drain.cursor.generation)
            .map_or(drain.cursor, |next| Cursor::start_of(next.generation))
    }

    /// Read every generation from `cursor` to the end of the stream.
    ///
    /// # Errors
    ///
    /// As [`EventLog::drain`].
    pub fn drain_all(&self, cursor: Cursor) -> io::Result<Drain> {
        self.drain_observed(cursor, |_, _| {})
    }

    /// Inspect skipped rows while their source bytes still belong to this read.
    pub(crate) fn drain_observed(
        &self,
        cursor: Cursor,
        mut observe: impl FnMut(&[u8], &Drain),
    ) -> io::Result<Drain> {
        let plan = self.traversal_from(cursor.generation)?;

        let mut events = Vec::new();
        let mut skipped = Vec::new();
        let mut last = cursor;
        let mut drained = true;

        for (step, generation) in plan.iter().enumerate() {
            // The caller's cursor addresses the FIRST generation only; every
            // later one is read from its start.
            let at = if step == 0 {
                cursor
            } else {
                Cursor::start_of(*generation)
            };
            let (bytes, _) = self.read_bytes(at)?;
            let mut drain = Self::parse_bytes(&bytes, at);
            if !drain.skipped.is_empty() {
                observe(&bytes, &drain);
            }
            events.append(&mut drain.events);
            skipped.append(&mut drain.skipped);
            last = drain.cursor;
            drained = drain.drained;
            // The binding condition: never advance past a generation that is
            // still being written to.
            if !drained {
                break;
            }
        }

        Ok(Drain {
            events,
            cursor: last,
            skipped,
            drained,
        })
    }

    /// [`EventLog::drain_all`] from the start, with each event's real source
    /// position: the cursor just past its record, in the same order as the
    /// events. One read of each generation, so an append cannot shift a
    /// position against the record it names.
    ///
    /// # Errors
    ///
    /// As [`EventLog::drain_all`].
    pub fn drain_all_positioned(&self) -> io::Result<(Drain, Vec<Cursor>)> {
        let first = self.sources.first().map_or(0, |source| source.generation);
        let mut ends = Vec::new();
        let mut events = Vec::new();
        let mut skipped = Vec::new();
        let mut last = Cursor::start_of(first);
        let mut drained = true;
        for generation in self.traversal_from(first)? {
            let start = Cursor::start_of(generation);
            let (bytes, _) = self.read_bytes(start)?;
            let mut drain = Self::parse_records(&bytes, start, (Some(&mut ends), None));
            events.append(&mut drain.events);
            skipped.append(&mut drain.skipped);
            last = drain.cursor;
            drained = drain.drained;
            if !drained {
                break;
            }
        }
        let drain = Drain {
            events,
            cursor: last,
            skipped,
            drained,
        };
        Ok((drain, ends))
    }

    /// The generations [`EventLog::drain_all`] will visit, in order, starting at
    /// `generation`.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::NotFound`] when `generation` is not in the set — the
    /// same answer, with the same message, that draining it directly gives.
    fn traversal_from(&self, generation: u64) -> io::Result<Vec<u64>> {
        let start = self
            .sources
            .iter()
            .position(|source| source.generation == generation)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("no generation {generation}"),
                )
            })?;

        let mut plan: Vec<u64> = Vec::new();
        for source in &self.sources[start..] {
            if plan.last() != Some(&source.generation) {
                plan.push(source.generation);
            }
        }
        Ok(plan)
    }
}

#[cfg(test)]
pub(crate) use tests::{count_parsed, parsed_bytes};

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "fixtures build and inspect real directories; the boundary is about \
                  what PRODUCT code may reach"
    )]

    use super::{
        AlertMeaning, Cursor, Event, EventError, EventLog, GenerationSource, Identity, KNOWN_KEYS,
        RefMeaning, RoutingMember, SessionKey, alert_class,
    };
    use crate::attention::Reason;
    use crate::time::Timestamp;
    use std::fs;
    use std::path::PathBuf;

    // Exactly ask, review and assign open a request, as text and as bytes;
    // a reply, another action or another spelling does not.
    #[test]
    fn only_ask_review_and_assign_open_a_request() {
        for action in ["ask", "review", "assign"] {
            assert!(super::opens_request(action), "{action}");
            assert!(super::opens_request_bytes(action.as_bytes()), "{action}");
        }
        for action in ["reply", "cancel", "spawn", "Assign", "assignx", ""] {
            assert!(!super::opens_request(action), "{action}");
            assert!(!super::opens_request_bytes(action.as_bytes()), "{action}");
        }
    }

    /// The `quiet_until` reader reads only a `state` record whose `ref` is
    /// `working`: the same member on another state, or on another action
    /// with the `ref` `working`, reads as `None` in the parsed record itself.
    #[test]
    fn quiet_until_rides_only_a_working_state_record() {
        let line = |action: &str, reference: &str| {
            Event::parse_line(&format!(
                r#"{{"ts":"2026-08-26T12:00:00Z","actor":"lead","action":"{action}","ref":"{reference}","quiet_until":"2026-08-26T13:30:00Z"}}"#
            ))
            .expect("the record parses")
            .quiet_until
        };
        assert_eq!(
            line("state", "working"),
            Some(Timestamp::parse("2026-08-26T13:30:00Z").expect("ts"))
        );
        for (action, reference) in [
            ("state", "done"),
            ("state", "blocked"),
            ("send", "working"),
            ("memo", "working"),
        ] {
            assert_eq!(line(action, reference), None, "{action}/{reference}");
        }
    }

    thread_local! {
        static PARSED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// Add `bytes` to this thread's count of bytes handed to the event parser.
    pub(crate) fn count_parsed(bytes: usize) {
        PARSED.with(|total| total.set(total.get().saturating_add(bytes as u64)));
    }

    /// Bytes [`super::EventLog::drain`] has handed its parser on this thread,
    /// partial trailing records included.
    pub(crate) fn parsed_bytes() -> u64 {
        PARSED.with(std::cell::Cell::get)
    }

    const DONE: &str = r#"{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"done"}"#;

    /// A scratch directory that removes itself.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ae-events-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("a scratch dir");
            Self(dir)
        }

        fn write(&self, name: &str, contents: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, contents).expect("writing a fixture");
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sc_510a_the_three_required_keys_are_required() {
        let event = Event::parse_line(DONE).expect("the required trio is enough");
        assert_eq!(event.ts, Timestamp::from_epoch(1_779_175_785));
        assert_eq!(event.actor, "claude:lead");
        assert_eq!(event.action, "done");

        for (line, missing) in [
            (r#"{"actor":"a","action":"done"}"#, "ts"),
            (r#"{"ts":"2026-05-19T07:29:45Z","action":"done"}"#, "actor"),
            (r#"{"ts":"2026-05-19T07:29:45Z","actor":"a"}"#, "action"),
        ] {
            assert_eq!(
                Event::parse_line(line),
                Err(EventError::MissingKey(missing)),
                "{line}"
            );
        }
    }

    #[test]
    fn sc_510a_a_ts_that_is_not_the_documented_spelling_is_not_an_event() {
        let line = r#"{"ts":"19 May 2026","actor":"a","action":"done"}"#;
        assert_eq!(
            Event::parse_line(line),
            Err(EventError::UnreadableTimestamp("19 May 2026".to_owned()))
        );
    }

    #[test]
    fn sc_510b_an_empty_optional_key_is_the_same_absence_as_no_key() {
        // The row: target/ref/summary never appear as empty strings.
        let with_empties = concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"done","#,
            r#""target":"","ref":"","summary":""}"#
        );
        let event = Event::parse_line(with_empties).expect("empties are absences, not errors");
        assert_eq!(event.target, None);
        assert_eq!(event.reference, None);
        assert_eq!(event.summary, None);
        assert_eq!(Event::parse_line(DONE).expect("parses"), event);
    }

    #[test]
    fn sc_510a_a_required_key_present_but_empty_is_missing() {
        let line = r#"{"ts":"2026-05-19T07:29:45Z","actor":"","action":"done"}"#;
        assert_eq!(
            Event::parse_line(line),
            Err(EventError::MissingKey("actor"))
        );
    }

    #[test]
    fn sc_510c_ref_means_what_the_action_says_it_means() {
        let cases = [
            ("ask", RefMeaning::RequestId("r-1")),
            ("review", RefMeaning::RequestId("r-1")),
            ("reply", RefMeaning::RequestId("r-1")),
            ("cancel", RefMeaning::RequestId("r-1")),
            ("memo", RefMeaning::MemoTopic("r-1")),
            ("recover", RefMeaning::CapturedSessionId("r-1")),
            ("done-challenge", RefMeaning::LaunchId("r-1")),
            ("wait-challenge", RefMeaning::LaunchId("r-1")),
            ("wait-held", RefMeaning::LaunchId("r-1")),
            // `state` carries the declared work state.
            ("state", RefMeaning::DeclaredState("r-1")),
            // "Other actions — USUALLY absent"; a value that turns up anyway
            // has no meaning the table defines, so neither do we.
            ("nudge", RefMeaning::Undefined),
            ("sweep-nudge", RefMeaning::Undefined),
        ];
        for (action, expected) in cases {
            let line = format!(
                r#"{{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"{action}","ref":"r-1"}}"#
            );
            let event = Event::parse_line(&line).expect("parses");
            assert_eq!(event.ref_meaning(), expected, "{action}");
        }
    }

    #[test]
    fn sc_510c_no_ref_means_no_meaning_even_for_an_action_that_could_carry_one() {
        let line = r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"ask"}"#;
        let event = Event::parse_line(line).expect("parses");
        assert_eq!(event.ref_meaning(), RefMeaning::Undefined);
    }

    #[test]
    fn sc_511b_falls_back_to_the_display_name_when_the_key_is_absent() {
        // "An event without those fields ... pairing falls back to the display
        // name" — every pre-routing-key event in an existing log looks like this.
        let event = Event::parse_line(DONE).expect("parses");
        assert_eq!(event.actor_identity(), Identity::Display("claude:lead"));
        assert_eq!(event.target_identity(), None);
    }

    #[test]
    fn cross_session_is_false_when_absent_and_preserves_a_boolean_value() {
        let absent = Event::parse_line(DONE).expect("parses");
        assert!(!absent.cross_session);
        for (value, expected) in [("true", true), ("false", false)] {
            let line = format!(
                r#"{{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"send","cross_session":{value}}}"#
            );
            assert_eq!(
                Event::parse_line(&line).expect("parses").cross_session,
                expected
            );
        }
    }

    #[test]
    fn sc_405j_half_a_routing_key_is_unassociated_not_a_display_name() {
        // This test previously asserted Display, which is the bug it was named
        // for: an event that says "I am routed" and then fails to say where
        // must not be answerable by a name a display-only counterpart also
        // carries. Either half alone, on either side.
        for keys in [r#""actor_slot":"main""#, r#""actor_session":"my-feature""#] {
            let line = format!(
                r#"{{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"send","target":"codex:coworker",{keys}}}"#
            );
            let event = Event::parse_line(&line).expect("parses");
            assert_eq!(event.actor_identity(), Identity::Unassociated, "{keys}");
        }

        for keys in [
            r#""target_slot":"worker.0""#,
            r#""target_session":"my-feature""#,
        ] {
            let line = format!(
                r#"{{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"send","target":"codex:coworker",{keys}}}"#
            );
            let event = Event::parse_line(&line).expect("parses");
            assert_eq!(
                event.target_identity(),
                Some(Identity::Unassociated),
                "{keys}"
            );
        }
    }

    #[test]
    fn sc_405j_an_empty_routing_member_is_present_but_invalid_not_absent() {
        // The three states, told apart.
        let event = Event::parse_line(concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"send","#,
            r#""target":"codex:coworker","actor_slot":"","target_session":"live"}"#
        ))
        .expect("an empty routing key is not a parse failure");

        assert_eq!(event.actor_slot, RoutingMember::Invalid);
        assert_eq!(event.actor_session, RoutingMember::Absent);
        assert_eq!(
            event.target_session,
            RoutingMember::Value("live".to_owned())
        );
        assert!(event.actor_slot.is_present(), "empty is still PRESENT");
        assert_eq!(event.actor_slot.value(), None, "but it carries no value");

        // ...and the identity carrying it names nobody, rather than falling
        // back to the display name a pairing partner might also carry.
        assert_eq!(event.actor_identity(), Identity::Unassociated);
        assert_eq!(event.target_identity(), Some(Identity::Unassociated));
    }

    #[test]
    fn a_routing_member_answers_both_of_its_questions_in_both_directions() {
        // Each accessor asserted BOTH ways.
        let carried = RoutingMember::Value("worker.0".to_owned());
        assert_eq!(carried.value(), Some("worker.0"));
        assert!(carried.is_present());

        assert_eq!(RoutingMember::Invalid.value(), None);
        assert!(
            RoutingMember::Invalid.is_present(),
            "empty is present — that is the whole point of the state"
        );

        assert_eq!(RoutingMember::Absent.value(), None);
        assert!(
            !RoutingMember::Absent.is_present(),
            "and absent is the ONLY state that is not present"
        );

        assert_eq!(RoutingMember::default(), RoutingMember::Absent);
    }

    #[test]
    fn a_routing_member_read_off_a_record_carries_its_value_through() {
        let event = Event::parse_line(concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"send","target":"b","#,
            r#""actor_slot":"main","actor_session":"live","#,
            r#""target_slot":"worker.0","target_session":"live"}"#
        ))
        .expect("parses");
        assert_eq!(event.actor_slot.value(), Some("main"));
        assert_eq!(event.actor_session.value(), Some("live"));
        assert_eq!(event.target_slot.value(), Some("worker.0"));
        assert_eq!(event.target_session.value(), Some("live"));
        assert_eq!(
            event.actor_identity(),
            Identity::Routed {
                slot: "main",
                session: "live"
            }
        );
    }

    #[test]
    fn sc_405j_the_three_way_presence_discriminator() {
        // The discriminator the amended row requires, in one place: keys ABSENT
        // / ONE present-empty member / ALL routing members present-empty.
        let base = r#""ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"send","target":"codex:coworker""#;

        // 1. Structurally ABSENT: the display fallback a record with no routing
        // key needs.
        let absent = Event::parse_line(&format!("{{{base}}}")).expect("parses");
        assert_eq!(absent.actor_slot, RoutingMember::Absent);
        assert_eq!(absent.actor_identity(), Identity::Display("claude:lead"));
        assert_eq!(
            absent.target_identity(),
            Some(Identity::Display("codex:coworker"))
        );

        // 2.
        let one_empty =
            Event::parse_line(&format!(r#"{{{base},"actor_slot":"","target_slot":""}}"#))
                .expect("parses");
        assert_eq!(one_empty.actor_slot, RoutingMember::Invalid);
        assert_eq!(one_empty.actor_session, RoutingMember::Absent);
        assert_eq!(one_empty.actor_identity(), Identity::Unassociated);
        assert_eq!(one_empty.target_identity(), Some(Identity::Unassociated));

        // 3.
        let all_empty = Event::parse_line(&format!(
            r#"{{{base},"actor_slot":"","actor_session":"","target_slot":"","target_session":""}}"#
        ))
        .expect("parses");
        for member in [
            &all_empty.actor_slot,
            &all_empty.actor_session,
            &all_empty.target_slot,
            &all_empty.target_session,
        ] {
            assert_eq!(*member, RoutingMember::Invalid);
            assert!(member.is_present(), "present, whatever the value");
        }
        assert_eq!(all_empty.actor_identity(), Identity::Unassociated);
        assert_eq!(all_empty.target_identity(), Some(Identity::Unassociated));

        // And the three shapes are genuinely three, not two wearing a disguise.
        assert_ne!(absent.actor_identity(), one_empty.actor_identity());
        assert_eq!(one_empty.actor_identity(), all_empty.actor_identity());
        assert_ne!(absent.actor_slot, one_empty.actor_slot);
    }

    #[test]
    fn sc_405j_an_empty_member_is_not_a_record_error() {
        // The ruling is explicit: do NOT record-skip.
        let event = Event::parse_line(concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"ask","#,
            r#""target":"codex:coworker","ref":"ae-1","actor_slot":"","actor_session":""}"#
        ))
        .expect("still an event");
        assert_eq!(event.action, "ask");
        assert_eq!(event.ref_meaning(), RefMeaning::RequestId("ae-1"));
        assert_eq!(event.actor_identity(), Identity::Unassociated);
    }

    #[test]
    fn sc_510b_and_sc_405j_diverge_on_an_empty_value() {
        // The spillover guard.
        let event = Event::parse_line(concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"send","#,
            r#""target":"","ref":"","summary":"","actor_slot":"","actor_session":""}"#
        ))
        .expect("parses");

        // Trio: empty reads as the absence the row describes.
        assert_eq!(event.target, None);
        assert_eq!(event.reference, None);
        assert_eq!(event.summary, None);

        // Routing keys: empty is present-but-invalid, and stays distinguishable.
        assert_eq!(event.actor_slot, RoutingMember::Invalid);
        assert_eq!(event.actor_session, RoutingMember::Invalid);
        assert_ne!(
            event.actor_slot,
            RoutingMember::Absent,
            "empty must not collapse into absent for a routing key"
        );
        assert_eq!(event.actor_identity(), Identity::Unassociated);
    }

    #[test]
    fn sc_405j_unassociated_is_not_even_equal_to_the_absence_of_a_target() {
        // A target that is present but unroutable is not the same fact as no
        // target at all, and the two must stay distinguishable.
        let unroutable = Event::parse_line(concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"send","#,
            r#""target":"b","target_slot":"worker.0"}"#
        ))
        .expect("parses");
        assert_eq!(unroutable.target_identity(), Some(Identity::Unassociated));

        let targetless =
            Event::parse_line(r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"done"}"#)
                .expect("parses");
        assert_eq!(targetless.target_identity(), None);
    }

    #[test]
    fn sc_509b_a_known_key_of_the_wrong_type_is_loss_not_absence() {
        // `"ref": 7` is a writer saying something the reader cannot take.
        for (line, key) in [
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"ask","ref":7}"#,
                "ref",
            ),
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"send","target":12}"#,
                "target",
            ),
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"chat","summary":{"a":1}}"#,
                "summary",
            ),
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"send","actor_slot":0}"#,
                "actor_slot",
            ),
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"send","actor_session":[1]}"#,
                "actor_session",
            ),
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"send","target_slot":true}"#,
                "target_slot",
            ),
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"send","target_session":null}"#,
                "target_session",
            ),
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"send","cross_session":"true"}"#,
                "cross_session",
            ),
        ] {
            assert_eq!(
                Event::parse_line(line),
                Err(EventError::WrongType(key)),
                "{line}"
            );
        }
    }

    #[test]
    fn sc_509b_a_required_key_of_the_wrong_type_is_loss_too() {
        for (line, key) in [
            (r#"{"ts":7,"actor":"a","action":"done"}"#, "ts"),
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":[],"action":"done"}"#,
                "actor",
            ),
            (
                r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":{}}"#,
                "action",
            ),
        ] {
            assert_eq!(
                Event::parse_line(line),
                Err(EventError::WrongType(key)),
                "{line}"
            );
        }
    }

    #[test]
    fn sc_510e_a_duplicated_known_key_makes_the_whole_record_malformed() {
        // Two actors, and no row says which one the writer meant.
        let line = concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"done","#,
            r#""actor":"codex:coworker"}"#
        );
        assert_eq!(
            Event::parse_line(line),
            Err(EventError::DuplicateKey("actor"))
        );
    }

    #[test]
    fn chatlag_an_overview_key_is_read_whole_or_not_at_all() {
        let hash = "0123456789abcdef0123456789abcdef";
        let good = format!("{hash}:ov-20261129T010203Z-0a1b2c3d");
        assert_eq!(super::overview_hash(&good), Some(hash));
        let read = |members: &str| {
            let line = format!(
                r#"{{"ts":"2026-05-19T07:29:45Z","actor":"watchdog","action":"sweep-nudge"{members}}}"#
            );
            Event::parse_line(&line)
                .expect("never costs the record")
                .overview
        };
        assert_eq!(
            read(&format!(r#","overview":"{good}""#)),
            Some(good.clone())
        );
        for bad in [
            String::new(),
            r#","overview":5"#.to_owned(),
            format!(r#","overview":"{good}","overview":"{good}""#),
            format!(r#","overview":"{hash}""#),
            format!(r#","overview":"{hash}:""#),
            format!(r#","overview":"{hash}:a b""#),
            format!(r#","overview":"{hash}:{}""#, "a".repeat(41)),
            format!(r#","overview":"{}:ov-1""#, hash.to_uppercase()),
            format!(r#","overview":"{}:ov-1""#, &hash[1..]),
        ] {
            assert_eq!(read(&bad), None, "{bad}");
        }
        let longest = format!("{hash}:{}", "a".repeat(40));
        assert_eq!(super::overview_hash(&longest), Some(hash));
    }

    #[test]
    fn a_duplicated_key_is_refused_before_its_type_is_judged() {
        // A valid actor followed by a wrong-typed one.
        let line = concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"claude:lead","action":"done","#,
            r#""actor":7}"#
        );
        assert_eq!(
            Event::parse_line(line),
            Err(EventError::DuplicateKey("actor"))
        );
    }

    #[test]
    fn a_duplicated_key_gives_the_same_answer_whichever_order_it_arrives_in() {
        // The order-reversal pin: this is the property first-wins lacked.
        let forward = r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"done","actor":"b"}"#;
        let reverse = r#"{"ts":"2026-05-19T07:29:45Z","actor":"b","action":"done","actor":"a"}"#;
        assert_eq!(Event::parse_line(forward), Event::parse_line(reverse));
        assert_eq!(
            Event::parse_line(forward),
            Err(EventError::DuplicateKey("actor"))
        );
    }

    /// A duplicate is inert because origin stays outside `KNOWN_KEYS`.
    #[test]
    fn web_origin_is_a_lenient_event_member() {
        let opening = r#"{"ts":"2026-05-19T07:29:45Z","actor":"console:local","action":"ask""#;
        for (member, expected) in [
            ("", None),
            (r#","origin":"telegram:x""#, None),
            (r#","origin":5"#, None),
            (r#","origin":"web:local","origin":"web:local""#, None),
            (r#","origin":"web:local","origin":5"#, None),
            (r#","origin":5,"origin":"web:local""#, None),
            (r#","origin":"web:local""#, Some("web:local")),
        ] {
            let event = Event::parse_line(&format!("{opening}{member}}}"))
                .expect("the optional label must never cost the record");
            assert_eq!(event.actor, "console:local");
            assert_eq!(event.action, "ask");
            assert_eq!(event.origin.as_deref(), expected, "{member}");
        }
    }

    #[test]
    fn only_a_single_opening_command_on_a_pending_message_allows_closure() {
        let opens = |action: &str, extra: &str| {
            let line = format!(
                r#"{{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"{action}"{extra}}}"#
            );
            Event::parse_line(&line)
                .expect("keep the row")
                .direct_opener
        };
        let ask = r#","direct_action":"ask""#;
        assert!(opens("direct-pending", ask));
        assert!(opens("direct-pending", r#","direct_action":"review""#));
        assert!(!opens("send", ask));
        assert!(!opens("direct-pending", ""));
        assert!(!opens("direct-pending", &format!("{ask}{ask}")));
        for value in [r#""send""#, r#""ASK""#, "7", "null"] {
            let member = format!(r#","direct_action":{value}"#);
            assert!(!opens("direct-pending", &member));
            assert!(!opens("direct-pending", &format!("{ask}{member}")));
        }
    }

    /// The documented key names, written out here
    /// INDEPENDENTLY of the production list.
    const DOCUMENTED_EVENT_KEYS: [&str; 29] = [
        "ts",
        "actor",
        "action",
        "target",
        "ref",
        "summary",
        "unverifiable",
        "relay_origin",
        "owner_input",
        "relay_mode",
        "outcome",
        "reason",
        "actor_slot",
        "actor_session",
        "target_slot",
        "target_session",
        "actor_session_id",
        "target_session_id",
        "cross_session",
        "target_server",
        "target_pane",
        "target_session_uuid",
        "caller_server",
        "caller_pane",
        "caller_session_uuid",
        "identity_gap",
        "body_file",
        "actor_launch_id",
        "target_launch_id",
    ];

    #[test]
    fn relay_outcome_is_retained_as_a_string_with_grammar_left_to_its_consumer() {
        let base = r#"{"ts":"2026-10-25T13:00:00Z","actor":"boss","action":"relay-result""#;
        let legacy = Event::parse_line(&format!("{base}}}")).expect("old schema");
        for word in ["sent", "uncertain", "not-delivered", "", "future-outcome"] {
            let event = Event::parse_line(&format!("{base},\"outcome\":\"{word}\"}}"))
                .expect("string grammar belongs to consumer");
            assert_ne!(
                event, legacy,
                "present outcome {word:?} must survive parsing"
            );
        }
        for bad in ["null", "5", "true", "[]", "{}"] {
            assert_eq!(
                Event::parse_line(&format!("{base},\"outcome\":{bad}}}")),
                Err(EventError::WrongType("outcome"))
            );
        }
    }

    #[test]
    fn a_relay_reason_is_a_string_key_kept_as_written_and_absent_on_old_records() {
        let base = r#"{"ts":"2026-12-01T00:00:01Z","actor":"boss","action":"relay-result""#;
        let legacy = Event::parse_line(&format!("{base}}}")).expect("old schema");
        assert_eq!(legacy.reason, None, "an old result invents no reason");
        for member in ["cap-full: cap-full: 4/4", "held:", "", "future: words"] {
            let event = Event::parse_line(&format!("{base},\"reason\":\"{member}\"}}"))
                .expect("string grammar belongs to the consumer");
            assert_eq!(event.reason.as_deref(), Some(member));
        }
        for bad in ["null", "5", "true", "[]", "{}"] {
            assert_eq!(
                Event::parse_line(&format!("{base},\"reason\":{bad}}}")),
                Err(EventError::WrongType("reason"))
            );
        }
        assert_eq!(
            Event::parse_line(&format!("{base},\"reason\":\"a\",\"reason\":\"b\"}}")),
            Err(EventError::DuplicateKey("reason"))
        );
    }

    #[test]
    fn a_body_file_is_a_string_key_or_the_record_is_malformed() {
        let line = |value: &str| {
            format!(
                r#"{{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"reply","body_file":{value}}}"#
            )
        };
        for value in ["1", "true", "null", "[]"] {
            assert_eq!(
                Event::parse_line(&line(value)),
                Err(EventError::WrongType("body_file")),
                "{value}"
            );
        }
    }

    #[test]
    fn the_policed_key_set_is_exactly_the_documented_one() {
        let mut production = KNOWN_KEYS.to_vec();
        production.sort_unstable();
        let mut documented = DOCUMENTED_EVENT_KEYS.to_vec();
        documented.sort_unstable();
        assert_eq!(
            production, documented,
            "KNOWN_KEYS has drifted from the documented key set"
        );
    }

    #[test]
    fn every_key_the_schema_documents_is_policed_for_duplicates() {
        // Driven from the DOCUMENTED literal, never from the production list:
        // a key the schema defines but production forgot must fail HERE, and it
        // can only do that if the loop knows about it independently.
        for key in DOCUMENTED_EVENT_KEYS {
            let line = format!(
                r#"{{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"done","{key}":"x","{key}":"y"}}"#
            );
            assert_eq!(
                Event::parse_line(&line),
                Err(EventError::DuplicateKey(key)),
                "{key} is documented but not policed"
            );
        }
    }

    #[test]
    fn sc_510f_a_duplicated_unknown_key_stays_inert() {
        // The other side of the line.
        let line = concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"done","#,
            r#""invented":1,"invented":2,"invented":{"deep":true}}"#
        );
        let event = Event::parse_line(line).expect("an unknown key is not this reader's business");
        assert_eq!(event.actor, "a");
    }

    #[test]
    fn sc_510f_inertness_survives_the_order_reversal_too() {
        // Order carries no discriminator: the same duplicate pair with its
        // members swapped must give the same answer.
        let forward =
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"done","x":1,"x":"two"}"#;
        let reverse =
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"done","x":"two","x":1}"#;
        assert_eq!(Event::parse_line(forward), Event::parse_line(reverse));
        assert!(Event::parse_line(forward).is_ok());
    }

    #[test]
    fn additive_identity_keys_are_optional_and_older_events_still_parse() {
        let old = Event::parse_line(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"ask","target":"b","ref":"r1"}"#,
        )
        .expect("an older event without identity facts remains an event");
        assert_eq!(old.target_server, None);
        assert_eq!(old.caller_pane, None);
        let new = Event::parse_line(concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"ask","target":"b","ref":"r1","#,
            r#""target_server":"/tmp/ae","target_pane":"%1","target_session_uuid":"1b4e28ba-2fa1-11d2-883f-0016d3cc4321","#,
            r#""caller_server":"/tmp/ae","caller_pane":"%2","caller_session_uuid":"1b4e28ba-2fa1-11d2-883f-0016d3cc4321"}"#,
        ))
        .expect("additive identity keys parse");
        assert_eq!(new.target_server.as_deref(), Some("/tmp/ae"));
        assert_eq!(new.target_pane.as_deref(), Some("%1"));
        assert_eq!(new.caller_pane.as_deref(), Some("%2"));
    }

    #[test]
    fn sc_520_a_duplicated_known_key_degrades_through_the_skipped_path() {
        // End to end: the malformed record is skipped, counted with its
        // position, and the good records around it still arrive.
        let scratch = Scratch::new("dupkey");
        let duplicated = r#"{"ts":"2026-05-19T07:29:46Z","actor":"a","action":"done","actor":"b"}"#;
        scratch.write("events.jsonl", &format!("{DONE}\n{duplicated}\n{DONE}\n"));
        let drain = EventLog::discover(&scratch.0)
            .drain(Cursor::default())
            .expect("reads");
        assert_eq!(drain.events.len(), 2);
        assert_eq!(drain.skipped.len(), 1);
        assert_eq!(drain.skipped[0].reason, EventError::DuplicateKey("actor"));
        assert_eq!(drain.skipped[0].offset, DONE.len() as u64 + 1);
    }

    #[test]
    fn sc_511b_an_unknown_key_of_any_type_is_still_ignored() {
        // The distinction the rows draw: a key the schema DEFINES must be the
        // right type, a key it does not define is none of the reader's business.
        let line = concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"done","#,
            r#""invented":7,"also":{"deep":[1]},"third":null}"#
        );
        assert!(Event::parse_line(line).is_ok());
    }

    #[test]
    fn sc_511c_an_unknown_key_is_data_to_step_over() {
        let line = concat!(
            r#"{"ts":"2026-05-19T07:29:45Z","actor":"a","action":"done","#,
            r#""invented_later":{"deep":[1,2]},"also_new":7}"#
        );
        let event = Event::parse_line(line).expect("an additive key is not an error");
        assert_eq!(event.action, "done");
    }

    #[test]
    fn every_rejection_says_which_line_problem_it_found() {
        // SkippedLine carries these to a human; a Display that returned nothing
        // would turn "malformed at byte 12" into silence.
        let missing =
            Event::parse_line(r#"{"actor":"a","action":"done"}"#).expect_err("ts is required");
        assert_eq!(missing.to_string(), "missing required key: ts");

        let bad_ts = Event::parse_line(r#"{"ts":"nope","actor":"a","action":"done"}"#)
            .expect_err("ts must be the documented spelling");
        assert_eq!(bad_ts.to_string(), "unreadable ts: nope");

        assert_eq!(
            Event::parse_line("[1]")
                .expect_err("not an object")
                .to_string(),
            "not a json object"
        );
        assert!(
            Event::parse_line("{oops")
                .expect_err("not json")
                .to_string()
                .contains("invalid json"),
            "a syntax error keeps the parser's own message"
        );
    }

    #[test]
    fn a_json_line_that_is_not_an_object_is_not_an_event() {
        assert_eq!(Event::parse_line("[1,2,3]"), Err(EventError::NotAnObject));
        assert!(matches!(
            Event::parse_line("{not json"),
            Err(EventError::NotJson(_))
        ));
    }

    #[test]
    fn dr_001_a_drain_reads_the_legacy_container_as_generation_zero() {
        let scratch = Scratch::new("gen0");
        scratch.write("events.jsonl", &format!("{DONE}\n{DONE}\n"));
        let log = EventLog::discover(&scratch.0);
        assert_eq!(log.sources().len(), 1);
        assert_eq!(log.sources()[0].generation, 0);

        let drain = log.drain(Cursor::default()).expect("the container reads");
        assert_eq!(drain.events.len(), 2);
        assert!(drain.drained, "a file read to EOF is drained");
        assert_eq!(drain.cursor.generation, 0);
        assert_eq!(drain.cursor.offset, (DONE.len() as u64 + 1) * 2);
    }

    #[test]
    fn dr_001_a_cursor_resumes_where_it_left_off_and_reads_only_what_is_new() {
        let scratch = Scratch::new("resume");
        let path = scratch.write("events.jsonl", &format!("{DONE}\n"));
        let log = EventLog::discover(&scratch.0);

        let first = log.drain(Cursor::default()).expect("first read");
        assert_eq!(first.events.len(), 1);

        // Append, as a writer does within a generation.
        fs::write(&path, format!("{DONE}\n{DONE}\n")).expect("append");
        let second = log.drain(first.cursor).expect("second read");
        assert_eq!(second.events.len(), 1, "only the new record");
        assert_eq!(second.cursor.offset, (DONE.len() as u64 + 1) * 2);
    }

    #[test]
    fn a_positioned_drain_names_the_end_of_each_events_own_record() {
        let scratch = Scratch::new("positioned");
        let record = DONE.len() as u64 + 1;
        scratch.write(
            "events.jsonl",
            &format!("{DONE}\nnot json\n\n{DONE}\n{{\"ts\":"),
        );
        let log = EventLog::discover(&scratch.0);

        let (drain, ends) = log.drain_all_positioned().expect("positioned read");
        let plain = log.drain_all(Cursor::default()).expect("plain read");
        assert_eq!(drain, plain, "the same drain as the plain reader");
        let offsets: Vec<u64> = ends.iter().map(|end| end.offset).collect();
        assert_eq!(
            offsets,
            [record, record * 2 + "not json\n".len() as u64 + 1]
        );
        assert_eq!(drain.cursor, *ends.last().expect("two events"));
    }

    #[test]
    fn a_positioned_drain_walks_every_generation_and_stops_at_an_unfinished_one() {
        let record = DONE.len() as u64 + 1;
        for (tag, partial, walked) in [
            ("positioned-all", None, vec![0, 3, 5]),
            ("positioned-stop", Some(3), vec![0, 3]),
        ] {
            let (_scratch, log) = multi_generation(tag, &[0, 3, 5], partial);
            let (drain, ends) = log.drain_all_positioned().expect("positioned read");
            let plain = log.drain_all(Cursor::default()).expect("plain read");
            assert_eq!(drain, plain, "{tag}: the same drain as the plain reader");
            assert_eq!(drain.drained, partial.is_none(), "{tag}");
            let positions: Vec<(u64, u64)> = ends
                .iter()
                .map(|end| (end.generation, end.offset))
                .collect();
            let expected: Vec<(u64, u64)> = walked.iter().map(|g| (*g, record)).collect();
            assert_eq!(positions, expected, "{tag}: one end per generation read");
        }
    }

    #[test]
    fn dr_001_a_partial_trailing_record_is_not_consumed() {
        // The cursor must never land mid-record: that is what generation+offset
        // exists to prevent.
        let scratch = Scratch::new("partial");
        let path = scratch.write("events.jsonl", &format!("{DONE}\n{{\"ts\":\"2026"));
        let log = EventLog::discover(&scratch.0);

        let drain = log.drain(Cursor::default()).expect("reads");
        assert_eq!(drain.events.len(), 1);
        assert!(
            drain.skipped.is_empty(),
            "an unfinished write is not an error"
        );
        assert_eq!(drain.cursor.offset, DONE.len() as u64 + 1);
        assert!(
            !drain.drained,
            "a partial tail means the generation is not done"
        );

        // When the writer finishes the line, the same cursor picks it up whole.
        fs::write(&path, format!("{DONE}\n{DONE}\n")).expect("complete the record");
        let rest = log.drain(drain.cursor).expect("reads");
        assert_eq!(rest.events.len(), 1);
        assert!(rest.drained);
    }

    #[test]
    fn dr_001_advancing_requires_a_drained_generation() {
        let scratch = Scratch::new("advance");
        let g0 = scratch.write("g0", &format!("{DONE}\n{{\"partial"));
        let g1 = scratch.write("g1", &format!("{DONE}\n"));
        let log = EventLog::from_sources([
            GenerationSource {
                generation: 1,
                path: g1,
            },
            GenerationSource {
                generation: 0,
                path: g0.clone(),
            },
        ]);
        assert_eq!(
            log.sources()
                .iter()
                .map(|s| s.generation)
                .collect::<Vec<_>>(),
            vec![0, 1],
            "generations are ordered numerically, not by insertion"
        );

        let drain = log.drain(Cursor::default()).expect("reads generation 0");
        assert!(!drain.drained);
        assert_eq!(
            log.next_cursor(&drain),
            drain.cursor,
            "an undrained generation is not left behind"
        );

        fs::write(&g0, format!("{DONE}\n")).expect("the writer finishes generation 0");
        let drain = log.drain(Cursor::default()).expect("reads generation 0");
        assert!(drain.drained);
        assert_eq!(log.next_cursor(&drain), Cursor::start_of(1));
    }

    #[test]
    fn dr_001_the_last_generation_does_not_advance_past_itself() {
        let scratch = Scratch::new("last");
        let path = scratch.write("g0", &format!("{DONE}\n"));
        let log = EventLog::from_sources([GenerationSource {
            generation: 0,
            path,
        }]);
        let drain = log.drain(Cursor::default()).expect("reads");
        assert!(drain.drained);
        assert_eq!(
            log.next_cursor(&drain),
            drain.cursor,
            "there is nowhere to advance to, and the cursor stays resumable"
        );
    }

    /// Build a log of `generations`, each holding one `done` event, plus an
    /// optional unfinished tail on the generation named by `partial`.
    fn multi_generation(
        tag: &str,
        generations: &[u64],
        partial: Option<u64>,
    ) -> (Scratch, EventLog) {
        let scratch = Scratch::new(tag);
        let sources = generations
            .iter()
            .map(|generation| {
                let body = if partial == Some(*generation) {
                    format!("{DONE}\n{{\"ts\":\"2026")
                } else {
                    format!("{DONE}\n")
                };
                GenerationSource {
                    generation: *generation,
                    path: scratch.write(&format!("g{generation}"), &body),
                }
            })
            .collect::<Vec<_>>();
        let log = EventLog::from_sources(sources);
        (scratch, log)
    }

    #[test]
    fn dr_001_the_traversal_plan_never_assumes_consecutive_generation_ids() {
        // Retention drops the middle of a range, so the set is sparse.
        let (_scratch, log) = multi_generation("sparse", &[0, 7, 41], None);
        assert_eq!(log.traversal_from(0).expect("plan"), vec![0, 7, 41]);

        let drain = log.drain_all(Cursor::default()).expect("reads all three");
        assert_eq!(drain.events.len(), 3);
        assert_eq!(drain.cursor.generation, 41);
        assert!(drain.drained);
    }

    #[test]
    fn dr_001_a_start_cursor_inside_a_later_generation_starts_there() {
        let (_scratch, log) = multi_generation("startlater", &[0, 7, 41], None);
        assert_eq!(log.traversal_from(7).expect("plan"), vec![7, 41]);

        let drain = log
            .drain_all(Cursor::start_of(7))
            .expect("reads from the middle onward");
        assert_eq!(drain.events.len(), 2, "generation 0 is behind the cursor");
        assert_eq!(drain.cursor.generation, 41);

        // And the last generation is a plan of one.
        assert_eq!(log.traversal_from(41).expect("plan"), vec![41]);
        assert_eq!(
            log.drain_all(Cursor::start_of(41))
                .expect("reads")
                .events
                .len(),
            1
        );
    }

    #[test]
    fn dr_001_an_unfinished_middle_generation_stops_the_traversal_dead() {
        // The binding condition, at the hardest point: the generation still
        // being written is in the MIDDLE, so a reader that advanced past it
        // would look correct on the totals while silently reordering history.
        let (_scratch, log) = multi_generation("middlepartial", &[0, 7, 41], Some(7));
        assert_eq!(
            log.traversal_from(0).expect("plan"),
            vec![0, 7, 41],
            "the PLAN still spans the set"
        );

        let drain = log.drain_all(Cursor::default()).expect("reads");
        assert_eq!(
            drain.events.len(),
            2,
            "generation 0 whole, generation 7's complete record, nothing from 41"
        );
        assert!(!drain.drained, "it stopped on an unfinished generation");
        assert_eq!(
            drain.cursor.generation, 7,
            "and the cursor stays in the generation it must come back to"
        );
    }

    #[test]
    fn dr_001_traversal_terminates_on_a_singleton_and_refuses_an_empty_set() {
        let (_scratch, single) = multi_generation("singleton", &[3], None);
        assert_eq!(single.traversal_from(3).expect("plan"), vec![3]);
        let drain = single.drain_all(Cursor::start_of(3)).expect("reads");
        assert_eq!(drain.events.len(), 1);
        assert!(drain.drained);

        // An empty log has no generation to start from, and says so rather than
        // looping over nothing or answering a serene empty.
        let empty = EventLog::from_sources([]);
        let err = empty.traversal_from(0).expect_err("nothing to traverse");
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(
            empty.drain_all(Cursor::default()).expect_err("same").kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn dr_001_every_generation_is_visited_at_most_once() {
        // The bounded-call-count pin.
        let (_scratch, log) = multi_generation("atmostonce", &[0, 7, 41], None);
        let plan = log.traversal_from(0).expect("plan");
        let mut unique = plan.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(plan.len(), unique.len(), "no generation appears twice");
        assert_eq!(plan.len(), 3, "and the count is bounded by the set");

        // End to end: a source read twice would duplicate its event.
        let drain = log.drain_all(Cursor::default()).expect("reads");
        assert_eq!(drain.events.len(), 3);
    }

    #[test]
    fn dr_001_duplicate_generation_ids_collapse_to_one_visit_as_they_always_did() {
        // Guarding the STOP CONDITION on this rewrite: `drain` has always
        // resolved a generation to its FIRST matching source, so a duplicate id
        // was never read.
        let scratch = Scratch::new("dupgen");
        let first = scratch.write("g0-first", &format!("{DONE}\n"));
        let second = scratch.write("g0-second", &format!("{DONE}\n{DONE}\n"));
        let log = EventLog::from_sources([
            GenerationSource {
                generation: 0,
                path: first,
            },
            GenerationSource {
                generation: 0,
                path: second,
            },
        ]);
        assert_eq!(log.traversal_from(0).expect("plan"), vec![0], "one visit");
        let drain = log.drain_all(Cursor::default()).expect("reads");
        assert_eq!(
            drain.events.len(),
            1,
            "the second source for the same id is not read, exactly as before"
        );
    }

    #[test]
    fn drain_all_walks_every_generation_in_order() {
        let scratch = Scratch::new("all");
        let g0 = scratch.write("g0", &format!("{DONE}\n"));
        let g1 = scratch.write(
            "g1",
            &format!(
                "{}\n",
                DONE.replace("\"action\":\"done\"", "\"action\":\"spawn\"")
            ),
        );
        let log = EventLog::from_sources([
            GenerationSource {
                generation: 0,
                path: g0,
            },
            GenerationSource {
                generation: 1,
                path: g1,
            },
        ]);
        let drain = log.drain_all(Cursor::default()).expect("reads both");
        assert_eq!(
            drain
                .events
                .iter()
                .map(|e| e.action.as_str())
                .collect::<Vec<_>>(),
            vec!["done", "spawn"]
        );
        assert_eq!(drain.cursor.generation, 1);
    }

    #[test]
    fn a_malformed_line_is_skipped_with_its_position_rather_than_dropped() {
        let scratch = Scratch::new("malformed");
        scratch.write(
            "events.jsonl",
            &format!("{DONE}\nnot json at all\n{DONE}\n"),
        );
        let log = EventLog::discover(&scratch.0);
        let drain = log.drain(Cursor::default()).expect("reads");
        assert_eq!(drain.events.len(), 2, "the good records still arrive");
        assert_eq!(drain.skipped.len(), 1);
        assert_eq!(drain.skipped[0].offset, DONE.len() as u64 + 1);
        assert!(drain.drained);
    }

    #[test]
    fn a_blank_line_is_neither_an_event_nor_a_complaint() {
        let scratch = Scratch::new("blank");
        scratch.write("events.jsonl", &format!("{DONE}\n\n   \n{DONE}\n"));
        let log = EventLog::discover(&scratch.0);
        let drain = log.drain(Cursor::default()).expect("reads");
        assert_eq!(drain.events.len(), 2);
        assert!(drain.skipped.is_empty());
    }

    #[test]
    fn an_empty_container_is_a_quiet_session_not_a_broken_one() {
        // A session that has been created but has emitted nothing yet.
        let scratch = Scratch::new("empty");
        scratch.write("events.jsonl", "");
        let log = EventLog::discover(&scratch.0);
        let drain = log.drain(Cursor::default()).expect("an empty file reads");
        assert!(drain.events.is_empty());
        assert!(drain.skipped.is_empty());
        assert!(drain.drained);
        assert_eq!(drain.cursor, Cursor::default());
    }

    #[test]
    fn sc_519_a_missing_container_is_the_same_quiet_stream_as_an_empty_one() {
        // The seat ruling that reversed this reader's first answer: a session
        // may have no events file until its first write, so ENOENT is quiet,
        // not loss.
        let scratch = Scratch::new("absent");
        let log = EventLog::discover(&scratch.0);
        let drain = log.drain(Cursor::default()).expect("ENOENT is tolerated");
        assert!(drain.events.is_empty());
        assert!(drain.skipped.is_empty());
        assert!(drain.drained);
        assert_eq!(drain.cursor, Cursor::default());

        scratch.write("events.jsonl", "");
        let empty = log.drain(Cursor::default()).expect("an empty file reads");
        assert_eq!(drain, empty, "missing and empty are the same answer");
    }

    #[test]
    fn dr_001_a_vanished_container_under_a_used_cursor_is_loud_not_quiet() {
        // Tolerance is for a FRESH read.
        let scratch = Scratch::new("vanished");
        let path = scratch.write("events.jsonl", &format!("{DONE}\n"));
        let log = EventLog::discover(&scratch.0);
        let first = log.drain(Cursor::default()).expect("reads");
        assert_eq!(first.events.len(), 1);

        fs::remove_file(&path).expect("the container goes away");
        let err = log
            .drain(first.cursor)
            .expect_err("a used cursor over a missing file is loss");
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);

        // ...and the fresh-read tolerance is untouched.
        assert!(log.drain(Cursor::default()).is_ok());
    }

    #[test]
    fn dr_001_an_offset_past_the_end_is_loud_rather_than_serenely_empty() {
        // Truncated, rotated or replaced under the reader.
        let scratch = Scratch::new("truncated");
        let path = scratch.write("events.jsonl", &format!("{DONE}\n{DONE}\n"));
        let log = EventLog::discover(&scratch.0);
        let full = log.drain(Cursor::default()).expect("reads");
        assert_eq!(full.events.len(), 2);

        fs::write(&path, format!("{DONE}\n")).expect("the container shrinks");
        let err = log
            .drain(full.cursor)
            .expect_err("an offset past the end is loss");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("history was lost"),
            "the message must say what happened: {err}"
        );
    }

    #[test]
    fn dr_001_an_offset_exactly_at_the_end_is_the_ordinary_caught_up_case() {
        // The boundary next door to the one above: nothing new is NOT loss.
        let scratch = Scratch::new("caughtup");
        scratch.write("events.jsonl", &format!("{DONE}\n"));
        let log = EventLog::discover(&scratch.0);
        let first = log.drain(Cursor::default()).expect("reads");
        let again = log.drain(first.cursor).expect("caught up is not an error");
        assert!(again.events.is_empty());
        assert!(again.drained);
        assert_eq!(again.cursor, first.cursor);
    }

    #[test]
    fn sc_519_a_container_that_exists_but_will_not_open_is_still_an_error() {
        // A directory where the container should be: the open fails with
        // something other than NotFound, which must reach the
        // digest as loss.
        let scratch = Scratch::new("unreadable");
        fs::create_dir_all(scratch.0.join("events.jsonl")).expect("a directory in its place");
        let log = EventLog::discover(&scratch.0);
        let err = log
            .drain(Cursor::default())
            .expect_err("not a readable file");
        assert_ne!(err.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn a_cursor_into_a_generation_that_does_not_exist_is_an_error() {
        let scratch = Scratch::new("nogen");
        scratch.write("events.jsonl", &format!("{DONE}\n"));
        let log = EventLog::discover(&scratch.0);
        let err = log.drain(Cursor::start_of(7)).expect_err("no generation 7");
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    /// Every alert summary the watchdog can actually emit.
    const INCUMBENT_ALERT_SUMMARIES: [(&str, Reason); 7] = [
        ("agent process dead — dropped to shell", Reason::Dead),
        (
            "pane missing — agent no longer visible in session",
            Reason::Dead,
        ),
        (
            "max nudges reached (no recent events), needs attention",
            Reason::Stale,
        ),
        ("throttled for 10s — may need attention", Reason::Throttled),
        (
            "meta-agent not sweeping — heartbeat stopped (may be stuck)",
            Reason::Stale,
        ),
        (
            "meta-agent unreachable — 3 sweep nudges undelivered (not sweeping)",
            Reason::Stale,
        ),
        (
            "nudge unreachable/occupied — 2 undelivered attempts (idle 900s)",
            Reason::Stale,
        ),
    ];

    #[test]
    fn sc_980_every_incumbent_alert_summary_names_its_class() {
        for (summary, want) in INCUMBENT_ALERT_SUMMARIES {
            assert_eq!(alert_class(Some(summary)), want, "{summary:?}");
        }
    }

    #[test]
    fn sc_980_an_unreadable_alert_is_stale_and_never_silent() {
        // `alert` MEANS attention is required, so a class this cascade cannot
        // read is an alert of unknown class — not a non-event.
        for summary in [
            None,
            Some(""),
            Some("something the watchdog has not emitted yet"),
        ] {
            assert_eq!(alert_class(summary), Reason::Stale, "{summary:?}");
        }
    }

    #[test]
    fn sc_980_the_wedge_alert_is_stale_even_when_its_text_names_another_class() {
        // The one place the cascade's ORDER is load-bearing.
        assert_eq!(
            alert_class(Some("meta-agent not sweeping — throttled upstream")),
            Reason::Stale,
        );
        assert_eq!(
            alert_class(Some("meta-agent not sweeping — pane looks dead")),
            Reason::Stale,
        );
    }

    #[test]
    fn sc_980_the_missing_marker_is_matched_in_both_spellings() {
        // The incumbent lists `missing` AND `MISSING` and its match is
        // case-sensitive.
        assert_eq!(alert_class(Some("pane is MISSING")), Reason::Dead);
        assert_eq!(alert_class(Some("pane is missing")), Reason::Dead);
    }

    fn event(action: &str, summary: Option<&str>) -> Event {
        let summary = summary.map_or_else(String::new, |text| format!(r#","summary":"{text}""#));
        let line = format!(
            r#"{{"ts":"2026-08-20T15:00:19Z","actor":"_watchdog","action":"{action}","target":"fake:probe"{summary}}}"#
        );
        Event::parse_line(&line).expect("a well-formed watchdog record")
    }

    #[test]
    fn sc_509c_an_alert_raises_the_class_its_summary_names() {
        assert_eq!(
            event("alert", Some("agent process dead — dropped to shell")).alert_meaning(),
            AlertMeaning::Raised(Reason::Dead),
        );
        assert_eq!(
            event("alert", Some("max nudges reached, needs attention")).alert_meaning(),
            AlertMeaning::Raised(Reason::Stale),
        );
    }

    #[test]
    fn sc_509c_a_watchdog_clear_retracts_rather_than_deciding_nothing() {
        // Cleared and Undefined are different answers: a clear ENDS the scan,
        // an undefined record lets it look further back.
        for action in ["alert-cleared", "throttle-cleared", "dead-cleared"] {
            assert_eq!(
                event(action, Some("recovered")).alert_meaning(),
                AlertMeaning::Cleared,
                "{action}"
            );
        }
        // The ACTION retracts, not the summary's wording: a clear naming the
        // alert it retracts may not read as a fresh raise.
        assert_eq!(
            event(
                "dead-cleared",
                Some("agent process dead — dropped to shell")
            )
            .alert_meaning(),
            AlertMeaning::Cleared,
        );
    }

    #[test]
    fn sc_509c_an_ordinary_record_carries_no_watchdog_verdict() {
        // `nudge` is the load-bearing entry: the watchdog writes it, it names
        // the agent as TARGET, and it is what PRECEDES an alert — so a reader
        // that let it carry a verdict would answer from the question instead of
        // from the answer.
        // `reseat` and `relaunch` join that list: both name an agent as TARGET
        // and both record an outcome in prose, so a reader that classified
        // summaries by action would read a seat move as a verdict about it.
        for action in [
            "state",
            "send",
            "nudge",
            "sweep-nudge",
            "ask",
            "reply",
            "memo",
            "recover",
            "reseat",
            "relaunch",
        ] {
            assert_eq!(
                event(action, Some("agent process dead — dropped to shell")).alert_meaning(),
                AlertMeaning::Undefined,
                "{action}: only `alert` may classify a summary"
            );
        }
    }

    #[test]
    fn the_watchdog_lifecycle_audit_carries_no_watchdog_verdict() {
        for action in ["watchdog-start", "watchdog-stop"] {
            assert_eq!(
                event(action, Some("agent process dead — dropped to shell")).alert_meaning(),
                AlertMeaning::Undefined,
                "{action}: who turned it off or on is not a verdict"
            );
        }
    }

    #[test]
    fn sc_509c_a_throttled_action_is_a_carrier_on_its_action_alone() {
        // The ruled evidence class: `target` names the owner and the ACTION
        // names the contribution, so no summary is consulted. `limit` is the
        // same carrier shape, one rank-3 reason over.
        for summary in [
            Some("upstream throttling detected — pausing nudges"),
            Some("the process looks dead"),
            None,
        ] {
            assert_eq!(
                event("throttled", summary).alert_meaning(),
                AlertMeaning::Raised(Reason::Throttled),
                "{summary:?}: the action decides, and the summary may not narrow it"
            );
            assert_eq!(
                event("limit", summary).alert_meaning(),
                AlertMeaning::Raised(Reason::Limit)
            );
        }
    }

    /// #147: the whole `alert_meaning` mapping as ONE table — a row for each
    /// arm, each retraction and the watchdog actions pinned so far — so
    /// deleting any arm leaves rows holding a verdict the deleted arm used to
    /// spell, and the suite turns red. The rows keep passing only while every
    /// arm exists. The table is not exhaustive: some watchdog actions (for
    /// example `desk-tick` and `target-moved`) have no row yet.
    #[test]
    fn sc_147_every_watchdog_action_carries_its_pinned_alert_meaning() {
        use crate::brief_retry::{DELIVERED_ACTION, GAVE_UP_ACTION, RETRY_ACTION};
        use crate::quota::action::{
            ADVISORY, ADVISORY_DROPPED, CHECKPOINT, CHECKPOINT_CANCELLED, CHECKPOINT_DROPPED,
        };
        use crate::tracked::ABANDONED_ACTION;
        use crate::watchdog::{
            DONE_CHALLENGE_ACTION, DONE_HELD_ACTION, HOST_SUSPENDED_ACTION, LIMIT_WAKE_ACTION,
            SWEEP_NUDGE_ACTION, WAIT_CHALLENGE_ACTION, WAIT_HELD_ACTION,
        };
        // Actions with an owner constant are spelled by that constant, never a
        // second literal copy. The `alert_meaning` arm actions and `recover`
        // have no constant anywhere, and `nudge`, `watchdog-start` and
        // `watchdog-stop` are private to their modules: there a literal, as
        // production itself spells them.
        const DEAD: &str = "agent process dead — dropped to shell";
        const TABLE: &[(&str, Option<&str>, AlertMeaning)] = &[
            // The `alert` arm classifies BY SUMMARY.
            ("alert", Some(DEAD), AlertMeaning::Raised(Reason::Dead)),
            (
                "alert",
                Some("meta-agent not sweeping — heartbeat stopped (may be stuck)"),
                AlertMeaning::Raised(Reason::Stale),
            ),
            (
                "alert",
                Some("throttled for 10s — may need attention"),
                AlertMeaning::Raised(Reason::Throttled),
            ),
            // Each retraction: the ACTION decides, never the summary — every
            // row quotes the dead alert it retracts and must still read
            // Cleared.
            ("alert-cleared", Some(DEAD), AlertMeaning::Cleared),
            ("throttle-cleared", Some(DEAD), AlertMeaning::Cleared),
            ("dead-cleared", Some(DEAD), AlertMeaning::Cleared),
            ("human-prompt-cleared", Some(DEAD), AlertMeaning::Cleared),
            // Carriers: the action alone, no summary consulted.
            ("throttled", None, AlertMeaning::Raised(Reason::Throttled)),
            ("limit", None, AlertMeaning::Raised(Reason::Limit)),
            ("human-prompt", None, AlertMeaning::Raised(Reason::Blocked)),
            // Verdict-less actions the watchdog records: a verdict-shaped
            // summary never classifies them.
            (GAVE_UP_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (RETRY_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (DELIVERED_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (ABANDONED_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (SWEEP_NUDGE_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (DONE_CHALLENGE_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (WAIT_CHALLENGE_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (DONE_HELD_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (WAIT_HELD_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (LIMIT_WAKE_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (HOST_SUSPENDED_ACTION, Some(DEAD), AlertMeaning::Undefined),
            (ADVISORY, Some(DEAD), AlertMeaning::Undefined),
            (ADVISORY_DROPPED, Some(DEAD), AlertMeaning::Undefined),
            (CHECKPOINT, Some(DEAD), AlertMeaning::Undefined),
            (CHECKPOINT_DROPPED, Some(DEAD), AlertMeaning::Undefined),
            (CHECKPOINT_CANCELLED, Some(DEAD), AlertMeaning::Undefined),
            ("recover", Some(DEAD), AlertMeaning::Undefined),
            ("nudge", Some(DEAD), AlertMeaning::Undefined),
            ("watchdog-start", Some(DEAD), AlertMeaning::Undefined),
            ("watchdog-stop", Some(DEAD), AlertMeaning::Undefined),
        ];
        // The reverse direction: every row names an action that production
        // source spells as a literal (a constant's value or a bare action)
        // outside this module. A reader's literal counts as well as a booking
        // site's, so this proves the name is real, not that it is still
        // booked. The forward direction stays one-way: no single source lists
        // every booked action, so a new action without a row is not caught.
        let booked = booked_source();
        for (action, summary, want) in TABLE {
            assert_eq!(
                event(action, *summary).alert_meaning(),
                *want,
                "{action}: an arm of `alert_meaning` changed under it"
            );
            assert!(
                booked.contains(&format!("\"{action}\"")),
                "{action}: no production source outside events.rs spells it, so the row names \
                 no action ae books or reads"
            );
        }
    }

    /// The production text of every source file outside this module: the
    /// test-only files (`*_spec.rs`, `*_tests.rs`, `tests.rs`, `*_fixture.rs`)
    /// are skipped and each other file is cut at its inline `mod tests {`.
    /// This file is left out whole, because the arms of `alert_meaning` spell
    /// every action they classify and would vouch for themselves. A miss can
    /// only make the check greener, never red.
    fn booked_source() -> String {
        fn walk(dir: &std::path::Path, text: &mut String) {
            let mut paths: Vec<PathBuf> = fs::read_dir(dir)
                .expect("the source tree reads")
                .map(|entry| entry.expect("a directory entry").path())
                .collect();
            paths.sort();
            for path in paths {
                let name = path.to_string_lossy();
                if path.is_dir() {
                    walk(&path, text);
                } else if name.ends_with(".rs")
                    && !["_spec.rs", "_tests.rs", "/tests.rs", "_fixture.rs"]
                        .iter()
                        .any(|suffix| name.ends_with(suffix))
                    && !name.ends_with("l2_model/events.rs")
                {
                    let source = fs::read_to_string(&path).expect("a source file reads");
                    let cut = source
                        .match_indices("\n#[cfg(test)]\n")
                        .find(|(at, marker)| {
                            source[at + marker.len()..]
                                .lines()
                                .next()
                                .is_some_and(|line| line.ends_with("mod tests {"))
                        })
                        .map_or(source.len(), |(at, _)| at);
                    text.push_str(&source[..cut]);
                }
            }
        }
        let mut text = String::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut text,
        );
        // Non-vacuity: the walk reached the watchdog's production half, and
        // neither this module nor an inline test module (`mod tests {` and
        // `pub(crate) mod tests {`) leaked in.
        assert!(text.contains("pub const WATCHDOG_ACTOR: &str = \"watchdog\";"));
        for test in [
            "fn sc_147_every_watchdog_action_carries_its_pinned_alert_meaning",
            "fn the_hash_is_stable_over_identical_content_and_moves_on_real_output",
            "fn a_chat_folds_only_with_a_terminal_both_ways",
        ] {
            assert!(
                !text.contains(test),
                "{test}: test code leaked into the scan"
            );
        }
        text
    }

    #[test]
    fn sc_510c_an_alert_ref_is_not_pressed_into_service_as_a_typed_reason() {
        // Typed key is unnamed by any row, so `ref` on an alert stays
        // Undefined.
        let line = concat!(
            r#"{"ts":"2026-08-20T15:00:19Z","actor":"_watchdog","action":"alert","#,
            r#""target":"fake:probe","ref":"throttled","summary":"agent process dead"}"#
        );
        let event = Event::parse_line(line).expect("a well-formed record");
        assert_eq!(event.ref_meaning(), RefMeaning::Undefined);
        assert_eq!(event.alert_meaning(), AlertMeaning::Raised(Reason::Dead));
    }

    #[test]
    fn sc_511b_a_routing_key_needs_both_halves_to_match() {
        // Added after moving this comparison onto the type: mutating the routed
        // arm to compare the SLOT ONLY survived the nextest lane, because the
        // only assertion covering it was the doctest — and nextest does not run
        // doctests. `just rust-check` caught it, the fast lane did not. Same
        // slot in another session is another agent, and that is the whole point
        // of a churn-proof key.
        let here = Identity::Routed {
            slot: "main",
            session: "s",
        };
        assert!(here.matches(Identity::Routed {
            slot: "main",
            session: "s"
        }));
        assert!(!here.matches(Identity::Routed {
            slot: "main",
            session: "other"
        }));
        assert!(!here.matches(Identity::Routed {
            slot: "worker.0",
            session: "s"
        }));
    }

    const ID_A: &str = "0199c0de-1111-4890-abcd-ef0123456789";
    const ID_B: &str = "0199c0de-2222-4890-abcd-ef0123456789";

    #[test]
    fn a_pinned_key_matches_by_id_across_names_and_never_by_a_reused_name() {
        let pinned = |session, id| Identity::Stable {
            slot: "main",
            session,
            id,
        };
        // Renamed: the id survives the name.
        assert!(pinned("old", ID_A).matches(pinned("new", ID_A)));
        // Reused: the name survives the id, and that is not the same session.
        assert!(!pinned("old", ID_A).matches(pinned("old", ID_B)));
        assert!(!pinned("old", ID_A).matches(Identity::Stable {
            slot: "worker.0",
            session: "old",
            id: ID_A
        }));
        // Against a legacy record the name is all the two share.
        let legacy = Identity::Routed {
            slot: "main",
            session: "old",
        };
        assert!(pinned("old", ID_A).matches(legacy));
        assert!(legacy.matches(pinned("old", ID_A)));
        assert!(!pinned("new", ID_A).matches(legacy));
        assert!(!pinned("old", ID_A).matches(Identity::Display("old")));
    }

    #[test]
    fn a_session_id_routes_only_in_its_canonical_spelling_and_beside_both_halves() {
        let side = |extra: &str| {
            let line =
                format!(r#"{{"ts":"2026-10-10T10:00:00Z","actor":"lead","action":"ask"{extra}}}"#);
            Event::parse_line(&line).expect("an event")
        };
        let routed = r#","actor_slot":"main","actor_session":"s""#;
        let valid = side(&format!(r#"{routed},"actor_session_id":"{ID_A}""#));
        assert!(matches!(
            valid.actor_identity(),
            Identity::Stable { id, session: "s", slot: "main" } if id == ID_A
        ));
        for bad in [
            ID_A.to_ascii_uppercase(),
            format!("{ID_A}-x"),
            "x".to_owned(),
        ] {
            let event = side(&format!(r#"{routed},"actor_session_id":"{bad}""#));
            assert_eq!(event.actor_identity(), Identity::Unassociated, "{bad}");
        }
        // An id alone is half a key; with no id the legacy rule stands.
        let alone = side(&format!(r#","actor_session_id":"{ID_A}""#));
        assert_eq!(alone.actor_identity(), Identity::Unassociated);
        assert!(matches!(
            side(routed).actor_identity(),
            Identity::Routed { .. }
        ));
        assert_eq!(side("").actor_identity(), Identity::Display("lead"));
    }

    #[test]
    fn a_session_key_carries_only_a_usable_id_and_holds_its_own_seats() {
        assert_eq!(SessionKey::new("s", "not-an-id").id, None);
        assert_eq!(SessionKey::new("s", "").id, None);
        let key = SessionKey::new("new", ID_A);
        assert_eq!(key.id, Some(ID_A));
        assert!(key.holds(Identity::Stable {
            slot: "worker.0",
            session: "old",
            id: ID_A
        }));
        assert!(!key.holds(Identity::Stable {
            slot: "worker.0",
            session: "new",
            id: ID_B
        }));
        assert!(!key.holds(Identity::Routed {
            slot: "worker.0",
            session: "old"
        }));
        assert!(key.holds(Identity::Routed {
            slot: "worker.0",
            session: "new"
        }));
        assert!(!key.holds(Identity::Display("new")));
        assert!(!SessionKey::named("new").holds(Identity::Unassociated));
    }
}
