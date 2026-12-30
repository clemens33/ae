//! The `requests` read surface.
//!
//! Two things, kept apart: the request SENSOR ([`states`]) and the TABLE the
//! helper prints ([`render`]). ONE sensor, because two copies of this logic
//! drift — one checking both ends of a reply, the other only the actor end — so
//! the sensor is a public function here, not a private detail of the table.
//!
//! A reply and a cancel are both strict mirrors, and each carries ONE ruled arm
//! for the record ae's own verbs write:
//!
//! * **RULED (operational lead, 2026-08-27)** — a cancel carrying no routing
//!   member at all withdraws by the opener's display. The rule is
//!   [`crate::events::withdraws`], and it is what lets `ae compact
//!   --digest-only` withdraw its own handover ([`Opening::withdrawn_by`]).
//! * **RULED (operational lead, 2026-09-17)** — a reply closes a request whose
//!   EXTERNAL slotless asker ([`crate::tracked::is_external`]: the two chat
//!   bridges and ae's own `ae:` verbs) names no routing key, when the reply's
//!   target DISPLAY byte-equals the asker's display. `ae compact` and
//!   `ae reboot` open their checkpoint asks as `ae:seats:<uuid>` /
//!   `ae:reboot:<uuid>` with a session and no slot, which that same identity
//!   rule leaves matching nothing, and their own target's reply is the only
//!   record that can close them ([`Opening::answered_by`]). The rule lives in
//!   [`crate::events::answers_external_asker`], so this sensor and the
//!   watchdog's ledger reader cannot drift.
//!
//! An `accept` closes nothing. It ANNOTATES a pending row
//! ([`Request::accepted`]): the target took the work on and still owes the
//! reply. It is judged by the reply's own rule ([`Opening::answered_by`]) —
//! who may answer a request is who may accept it — and the FIRST valid one
//! after the newest opening counts, in append order.

use std::collections::HashMap;
use std::path::Path;

use crate::event_text::{
    Member, event_line, extract, member, pad_left_aligned, read_lines, reversed,
};
use crate::events::{Event, Identity, RoutingMember, SessionKey};
use crate::json::{self, Value};
use crate::time::Timestamp;
use crate::tmux::ObservedViewer;

pub(crate) mod ledger;
mod text;

pub(crate) use text::show;

/// The six lowercase hex of body file `name` of request `id`'s `action`: the
/// nonce that tells one stored body of a request from another.
pub(crate) fn body_nonce<'a>(id: &str, action: &str, name: &'a str) -> Option<&'a str> {
    let hex = name
        .strip_prefix(id)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_prefix(action))
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_suffix(".txt"));
    hex.filter(|hex| !id.is_empty() && is_body_nonce(hex))
}

/// Whether `text` is a body nonce: six lowercase hex.
pub(crate) fn is_body_nonce(text: &str) -> bool {
    let lower_hex = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    text.len() == 6 && text.bytes().all(lower_hex)
}

/// `requests [mine|inbox|all]` — signature, defaulting to `mine`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Requests this agent opened.
    #[default]
    Mine,
    /// Requests addressed to this agent.
    Inbox,
    /// Every request in the session.
    All,
}

impl Mode {
    /// The mode a token selects, or `None` for a token that is not one.
    ///
    /// `None` for the argument is `mine`.
    /// A token that is not one of the three is a USAGE ERROR and is not this
    /// type's to describe — see [`crate::cli::Request`], which carries it to the
    /// crate's one usage exit code.
    ///
    /// ```
    /// use ae::requests::Mode;
    ///
    /// assert_eq!(Mode::parse(None), Some(Mode::Mine));
    /// assert_eq!(Mode::parse(Some("all")), Some(Mode::All));
    /// assert_eq!(Mode::parse(Some("Mine")), None, "the tokens are exact");
    /// ```
    #[must_use]
    pub fn parse(token: Option<&str>) -> Option<Self> {
        match token.unwrap_or("mine") {
            "mine" => Some(Self::Mine),
            "inbox" => Some(Self::Inbox),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    /// Whether this mode needs to know who is asking.
    #[must_use]
    pub fn needs_identity(self) -> bool {
        self != Self::All
    }

    /// The token the helper takes for this mode, as the footer spells it.
    #[must_use]
    pub fn token(self) -> &'static str {
        match self {
            Self::Mine => "mine",
            Self::Inbox => "inbox",
            Self::All => "all",
        }
    }
}

/// Who is asking — the pane identity read from tmux.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Viewer {
    /// The routing key.
    pub slot: String,
    /// The tmux session (`#S`) the calling pane belongs to.
    pub session: String,
    /// The display `alias:name`.
    pub display: String,
    /// The meta `session_id` of `session`, empty when unknown.
    pub session_id: String,
}

impl Viewer {
    /// Whether an identity was detected at all.
    #[must_use]
    pub fn is_known(&self) -> bool {
        !self.display.is_empty()
    }

    /// The viewer a pane's readings make.
    #[must_use]
    pub fn from_pane(observed: &ObservedViewer, own_session: &str) -> Self {
        let (Some(agent), Some(session)) = (observed.agent.as_deref(), observed.session.as_deref())
        else {
            return Self::default();
        };
        let display = if session == own_session {
            agent.to_owned()
        } else {
            format!("@{session}:{agent}")
        };
        match observed.slot.as_deref() {
            Some(slot) if is_slot(slot) => Self {
                slot: slot.to_owned(),
                session: session.to_owned(),
                display,
                session_id: String::new(),
            },
            _ => Self {
                slot: String::new(),
                session: String::new(),
                display,
                session_id: String::new(),
            },
        }
    }

    /// This viewer, classified by the same rule the rows are.
    fn identity(&self) -> Identity<'_> {
        match (self.slot.is_empty(), self.session.is_empty()) {
            (false, false) => SessionKey::new(&self.session, &self.session_id).seat(&self.slot),
            (true, true) => Identity::Display(&self.display),
            _ => Identity::Unassociated,
        }
    }
}

/// The target incarnation recorded at OPEN — and the ONLY form in which those
/// three legs leave the sensor.
///
/// It can be built only from an [`Event`] that [`Event::parse_line`] already
/// accepted, so a fact scraped from a hostile invalid or duplicate-known-key
/// line can never become authoritative: there is no path from raw line bytes
/// to a recorded target that does not cross the parser. A valid line carrying
/// an incomplete triple is `None` too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecordedTarget {
    server: String,
    pane: String,
    session_uuid: String,
}

impl RecordedTarget {
    /// The ONE constructor. It takes a PARSED event, never raw bytes.
    fn from_event(event: &Event) -> Option<Self> {
        Some(Self {
            server: event.target_server.clone()?,
            pane: event.target_pane.clone()?,
            session_uuid: event.target_session_uuid.clone()?,
        })
    }

    /// The triple, complete by construction.
    fn triple(&self) -> crate::tracked::IdentityTriple {
        crate::tracked::IdentityTriple {
            server: self.server.clone(),
            pane: self.pane.clone(),
            session_uuid: self.session_uuid.clone(),
        }
    }
}

/// One request, as the sensor emits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// `pending`, `replied`, `cancelled` or `retired`.
    pub status: Status,
    /// `ask` or `review`, verbatim from the opening event.
    pub kind: Vec<u8>,
    /// The request id (`ref`).
    pub id: Vec<u8>,
    /// The opening event's `actor`.
    pub from: Vec<u8>,
    /// The opening event's `target`.
    pub to: Vec<u8>,
    /// The opening event's `ts`.
    pub at: Vec<u8>,
    /// The opening event's `body_file`.
    pub body_file: Vec<u8>,
    /// Routing key of the sender.
    pub from_slot: Key,
    /// Routing key of the target.
    pub to_slot: Key,
    /// Session of the sender's routing key.
    pub from_session: Key,
    /// Session of the target's routing key.
    pub to_session: Key,
    /// Session id of the sender's routing key.
    pub from_session_id: Key,
    /// Session id of the target's routing key.
    pub to_session_id: Key,
    /// The target incarnation recorded at open, authoritative only because the
    /// opening line parsed as a ledger event; `None` otherwise. The populated
    /// form is constructible only inside this module, from a parsed [`Event`].
    pub(crate) recorded: Option<RecordedTarget>,
    /// The DISPLAY summary: the request's own text while pending, the closing
    /// event's text once closed.
    pub summary: Vec<u8>,
    /// The `ts` the AGE cell counts from: the opening's while pending; once
    /// closed, that of the FIRST record that gave the row its status, so a
    /// follow-up reply or a second withdrawal does not restart the age.
    pub status_since: Vec<u8>,
    /// The target's acceptance, set only on a [`Status::Pending`] row: the
    /// FIRST valid `accept` after the newest opening. The row stays pending,
    /// because the reply is still owed.
    pub accepted: Option<Acceptance>,
    /// The `cancel` line that withdrew this row, byte for byte, set only on a
    /// [`Status::Cancelled`] row — what a cross-session withdrawal copies into
    /// the other participant's ledger.
    pub(crate) withdrawal: Option<Vec<u8>>,
    /// The opening's relay keys, read only from a line that parsed as a ledger
    /// event; empty otherwise.
    pub(crate) relay: RelayFacts,
    /// Opaque compatibility rows are displayed but cannot authorize a closure.
    pub(crate) ledger_valid: bool,
}

/// The relay keys of an opening, as written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RelayFacts {
    pub(crate) origin: Option<String>,
    pub(crate) mode: Option<String>,
}

impl RelayFacts {
    fn of(event: Option<&Event>) -> Self {
        event.map_or_else(Self::default, |event| Self {
            origin: event.relay_origin.clone(),
            mode: event.relay_mode.clone(),
        })
    }
}

/// A target's `accept` of a pending request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acceptance {
    /// The accept record's `ts`.
    pub at: Vec<u8>,
    /// The accept record's `actor`.
    pub by: Vec<u8>,
    /// The accept record's `summary`: the target's note.
    pub note: Vec<u8>,
    /// The accept line, byte for byte — what a cross-session acceptance copies
    /// into the other participant's ledger.
    pub(crate) line: Vec<u8>,
}

/// The four statuses a request can report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// No valid closing event.
    Pending,
    /// Closed by a full-mirror reply.
    Replied,
    /// Withdrawn by its own sender.
    Cancelled,
    /// Closed when either party's seat was retired, without a reply.
    Retired,
}

/// Reply admission's historical seat lifetime, independent of reply/cancel
/// status: a follow-up must not cross a retirement either.
pub(crate) enum Lifetime {
    Live,
    Retired(&'static str),
    Unproven,
}

impl Status {
    /// The token the table prints.
    #[must_use]
    pub fn token(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Replied => "replied",
            Self::Cancelled => "cancelled",
            Self::Retired => "retired",
        }
    }
}

impl Request {
    /// Judge only retire records AFTER this same newest opening, in ledger
    /// append order. The caller supplies the session owning this ledger.
    /// A non-strict newest opening refuses unless an older strict opening of
    /// the same id with equal kind/ts/actor/target precedes it (legacy unpinned
    /// only); the retire scan then starts at that older opening (superset window).
    pub(crate) fn lifetime_in(&self, container: &[u8], session: SessionKey<'_>) -> Lifetime {
        let events = ledger_events(container);
        let Some(at) = events.iter().rposition(|event| {
            crate::events::opens_request(&event.action)
                && event.reference.as_deref().map(str::as_bytes) == Some(self.id.as_slice())
        }) else {
            return Lifetime::Unproven;
        };
        let opening = &events[at];
        if opening.action.as_bytes() != self.kind
            || opening.ts.to_string().as_bytes() != self.at
            || opening.actor_identity() != self.asker_identity()
            || opening.target_identity() != Some(self.askee_identity())
        {
            return Lifetime::Unproven;
        }
        for retire in events[at + 1..]
            .iter()
            .filter(|event| event.action == "retire")
        {
            if ledger::retired(opening, retire, session) {
                let target_retired = retire.target_slot.value().is_some_and(|slot| {
                    opening
                        .target_identity()
                        .is_some_and(|target| target.matches(session.seat(slot)))
                });
                return Lifetime::Retired(if target_retired { "target" } else { "asker" });
            }
            if ledger::retired_asker(opening, retire, session) {
                return Lifetime::Retired("asker");
            }
        }
        Lifetime::Live
    }

    /// Whether `mode` shows this row to `viewer`.
    #[must_use]
    pub fn shown_to(&self, mode: Mode, viewer: &Viewer) -> bool {
        match mode {
            Mode::All => true,
            Mode::Mine => self.asker_identity().matches(viewer.identity()),
            Mode::Inbox => self.askee_identity().matches(viewer.identity()),
        }
    }

    /// This row's sender, as an identity.
    #[must_use]
    fn asker_identity(&self) -> Identity<'_> {
        identity_of(
            &self.from_slot,
            &self.from_session,
            &self.from_session_id,
            &self.from,
        )
    }

    /// This row's target, as an identity.
    #[must_use]
    fn askee_identity(&self) -> Identity<'_> {
        identity_of(
            &self.to_slot,
            &self.to_session,
            &self.to_session_id,
            &self.to,
        )
    }

    /// Whether this row was sent TO the seat at `slot` of `session`.
    #[must_use]
    pub(crate) fn sent_to(&self, session: SessionKey<'_>, slot: &str) -> bool {
        self.askee_identity().matches(session.seat(slot))
    }

    /// Whether this row is an open, routed obligation of the proven seat.
    pub(crate) fn owed_by(&self, session: SessionKey<'_>, slot: &str) -> bool {
        self.ledger_valid && self.status == Status::Pending && self.sent_to(session, slot)
    }

    /// Whether this row was sent BY the seat at `slot` of `session`.
    #[must_use]
    pub(crate) fn sent_by(&self, session: SessionKey<'_>, slot: &str) -> bool {
        self.asker_identity().matches(session.seat(slot))
    }

    /// The target incarnation recorded at open, or `None` when the opening
    /// line did not parse as an Event or any leg is missing.
    #[must_use]
    pub fn recorded_target(&self) -> Option<crate::tracked::IdentityTriple> {
        self.recorded.as_ref().map(RecordedTarget::triple)
    }

    /// The STATUS cell: the status token, except that a pending row its
    /// target accepted reads `accepted` — still open, owned.
    #[must_use]
    pub fn status_cell(&self) -> &'static str {
        match (self.status, &self.accepted) {
            (Status::Pending, Some(_)) => "accepted",
            (status, _) => status.token(),
        }
    }

    /// The AGE cell at `now`: the time since [`Self::status_since`] through
    /// the ONE age spelling, `-` where that is no timestamp.
    fn age_cell(&self, now: Timestamp) -> String {
        let since = std::str::from_utf8(&self.status_since)
            .ok()
            .and_then(Timestamp::parse);
        crate::time::age(since.map(|since| since.seconds_until(now)))
    }

    /// Print this row and report whether the summary was cut. The identity cells
    /// render through the ONE display mapping; the row keeps the stored bytes.
    fn write_line(&self, out: &mut Vec<u8>, now: Timestamp, note: &str) -> bool {
        let mut summary = clip_summary(&self.summary);
        let cut = summary != self.summary;
        if !note.is_empty() {
            summary = [note.as_bytes(), b" ", &summary].concat();
        }
        write_row(
            out,
            [
                self.status_cell().as_bytes(),
                &self.kind,
                &self.id,
                self.age_cell(now).as_bytes(),
                &self.sender_cell(),
                displayed(&self.to),
            ],
            &summary,
        );
        cut
    }
}

impl Request {
    /// The sender cell as an agent reads it: a dispatcher's relay opening is
    /// `ae/orchestrator`, everything else the ONE display mapping.
    fn sender_cell(&self) -> Vec<u8> {
        let stored = std::str::from_utf8(&self.from).ok();
        match stored {
            Some(text) => crate::tracked::display_for(
                text,
                self.relay.origin.as_deref(),
                self.relay.mode.as_deref(),
            )
            .as_bytes()
            .to_vec(),
            None => self.from.clone(),
        }
    }
}

/// One identity cell as the agent reads it: exactly the stored console sink
/// renders as the human's display; anything else, invalid UTF-8 included,
/// passes through byte for byte.
fn displayed(stored: &[u8]) -> &[u8] {
    match std::str::from_utf8(stored) {
        Ok(text) => crate::tracked::display_sender(text).as_bytes(),
        Err(_) => stored,
    }
}

/// `printf "%-8s %-8s %-28s %-4s %-20s %-20s %s\n"` — the one format, used for
/// the header and every row, so the two can never drift apart. `cells` are
/// STATUS, TYPE, ID, AGE, FROM and TO.
fn write_row(out: &mut Vec<u8>, cells: [&[u8]; 6], summary: &[u8]) {
    for (field, width) in cells.into_iter().zip([8, 8, 28, 4, 20, 20]) {
        pad_left_aligned(out, field, width);
        out.push(b' ');
    }
    out.extend_from_slice(summary);
    out.push(b'\n');
}

/// Whether `text` is a routing slot: exactly `main`, `worker.<digits>` or
/// `spawned.<digits>` — anchored, so a tampered
/// `@ae_slot` such as `worker.0x` cannot route.
#[must_use]
pub fn is_slot(text: &str) -> bool {
    if text == "main" {
        return true;
    }
    ["worker.", "spawned."].iter().any(|prefix| {
        text.strip_prefix(prefix)
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// The refusal for `mine`/`inbox` when no identity could be detected.
pub const NO_IDENTITY: &str =
    "Error: could not detect current agent identity; outside an ae pane use:";

/// Closed rows shown when the caller names no `--limit`.
pub const DEFAULT_CLOSED_LIMIT: usize = 10;

/// Summary characters kept on a row; the cut is the ONE cutter's.
pub const SUMMARY_CHARS: usize = 160;

/// The exit status of the identity refusal.
pub const EXIT_NO_IDENTITY: u8 = 1;

/// The header line, byte for byte.
#[must_use]
pub fn header() -> Vec<u8> {
    let mut out = Vec::new();
    write_row(
        &mut out,
        [b"STATUS", b"TYPE", b"ID", b"AGE", b"FROM", b"TO"],
        b"SUMMARY",
    );
    out
}

/// The one footer: hidden count plus the runnable command showing it.
fn footer(dir: &Path, hidden: usize, earlier: usize, mode: Mode) -> Vec<u8> {
    let extra = if earlier == 0 {
        String::new()
    } else {
        format!(", and {earlier} of earlier seats in this slot")
    };
    format!(
        "{hidden} older closed requests hidden{extra}; all of them: {} {} --limit 0\n",
        crate::words::shell_quote(&dir.join("requests").display().to_string()),
        mode.token(),
    )
    .into_bytes()
}

/// A summary as the row prints it: [`SUMMARY_CHARS`] through the ONE cutter.
fn clip_summary(summary: &[u8]) -> Vec<u8> {
    if let Ok(text) = std::str::from_utf8(summary) {
        return crate::event_text::clip_head(text, SUMMARY_CHARS).into_bytes();
    }
    let mut out = summary[..summary.len().min(SUMMARY_CHARS)].to_vec();
    if summary.len() > SUMMARY_CHARS {
        out.extend_from_slice("…".as_bytes());
    }
    out
}

/// What the surface writes, and the status it exits with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The table.
    pub stdout: Vec<u8>,
    /// The refusal.
    pub stderr: Vec<u8>,
    /// `0` for a table, [`EXIT_NO_IDENTITY`] for the refusal.
    pub code: u8,
}

/// Render the surface over `dir` with ages as of `now`, bounded by `limit`
/// (`None` = default, `Some(0)` = all).
#[must_use]
pub fn render(
    dir: &Path,
    mode: Mode,
    viewer: &Viewer,
    limit: Option<usize>,
    now: Timestamp,
) -> Output {
    render_noted(
        dir,
        mode,
        viewer,
        limit,
        now,
        false,
        &mut crate::damage::Damage::default(),
    )
}

pub(crate) fn render_noted(
    dir: &Path,
    mode: Mode,
    viewer: &Viewer,
    limit: Option<usize>,
    now: Timestamp,
    installed: bool,
    damage: &mut crate::damage::Damage,
) -> Output {
    let session = dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if mode.needs_identity() && !viewer.is_known() {
        let helper = crate::tracked::helper_command(dir, session, "requests", installed);
        return Output {
            stdout: Vec::new(),
            stderr: format!("{NO_IDENTITY} {helper} all\n").into_bytes(),
            code: EXIT_NO_IDENTITY,
        };
    }
    let container = crate::store::open(dir).complete_records();
    let own_id = crate::meta::session_id_in(dir);
    let viewer = Viewer {
        session_id: crate::tracked::routing_id(dir, &viewer.slot, &viewer.session, session),
        ..viewer.clone()
    };
    let key = SessionKey::new(session, &own_id);
    let rows = noted_rows(&container, key, &viewer, damage);
    Output {
        stdout: table_in(Some(dir), rows, mode, &viewer, limit, now),
        stderr: Vec::new(),
        code: 0,
    }
}

/// The session-less compatibility table: pre-retire statuses and no bound,
/// having no session to name in a footer; session surfaces use [`render`].
#[must_use]
pub fn table(container: &[u8], mode: Mode, viewer: &Viewer, now: Timestamp) -> Vec<u8> {
    table_in(
        None,
        seat_rows(container, SessionKey::default(), viewer),
        mode,
        viewer,
        Some(0),
        now,
    )
}

/// The table for a known session: pending rows print, closed keep the newest
/// `limit` after the mode filter; `dir` is `None` only when unbounded.
fn table_in(
    dir: Option<&Path>,
    rows: impl Iterator<Item = SeatRow>,
    mode: Mode,
    viewer: &Viewer,
    limit: Option<usize>,
    now: Timestamp,
) -> Vec<u8> {
    let budget = limit.unwrap_or(DEFAULT_CLOSED_LIMIT);
    let mut earlier = 0;
    let mut closed = 0_usize;
    let mut shown = Vec::new();
    for row in rows {
        if !row.request.shown_to(mode, viewer) {
            continue;
        }
        if budget > 0 && row.request.status != Status::Pending {
            if row.earlier && mode != Mode::All {
                earlier += 1;
                continue;
            }
            closed += 1;
        }
        shown.push(row);
    }
    let hidden = closed.saturating_sub(budget);
    let mut out = header();
    let mut left = hidden;
    let mut cut = false;
    for row in shown {
        if row.request.status != Status::Pending && left > 0 {
            left -= 1;
            continue;
        }
        cut |= row.request.write_line(&mut out, now, row.note(mode));
    }
    if let Some(dir) = dir.filter(|_| cut) {
        let helper = crate::words::shell_quote(&dir.join("requests").display().to_string());
        out.extend_from_slice(format!("whole text: {helper} --show <ID>\n").as_bytes());
    }
    if let Some(dir) = dir.filter(|_| hidden > 0 || earlier > 0) {
        out.extend_from_slice(&footer(dir, hidden, earlier, mode));
    }
    out
}

/// THE session-less compatibility sensor — one definition, chronological, one
/// row per request.
///
/// It deliberately preserves pre-retire statuses because its callers have no
/// routing-key session; session-bound consumers must use [`states_in`].
#[must_use]
pub fn states(container: &[u8]) -> Vec<Request> {
    states_in(container, SessionKey::default())
}

/// The acceptance an open request carries: the first valid `accept` after its
/// newest opening at `opened_at`, from the target the opening named.
fn first_acceptance(
    opening: &Opening,
    opened_at: usize,
    candidates: &[(usize, Closing)],
) -> Option<Acceptance> {
    // Candidates are newest-first, so the LAST valid one after the opening is
    // the FIRST in append order: a later duplicate changes nothing.
    let (_, closing) = candidates
        .iter()
        .filter(|(at, _)| *at < opened_at)
        .rfind(|(_, candidate)| opening.answered_by(candidate))?;
    Some(Acceptance {
        at: closing.at.clone(),
        by: closing.actor.clone(),
        note: closing.summary.clone(),
        line: closing.line.clone()?,
    })
}

/// The newest and oldest valid closings, with the newest one's reverse scan position.
#[derive(Clone, Copy)]
struct Boundaries<'a> {
    position: usize,
    newest: &'a Closing,
    first: &'a Closing,
}

/// Of one id's `candidates`, newest first, the ones that close the opening at
/// scan ordinal `opened_at`: the NEWEST, whose words the row prints, and the
/// FIRST appended, which gave the row its status.
fn newest_and_first(
    candidates: &[(usize, Closing)],
    opened_at: usize,
    closes: impl Fn(&Closing) -> bool,
) -> Option<Boundaries<'_>> {
    // A terminal event terminates only the newest opening that PRECEDES it,
    // and validity is decided here, not during the scan: an invalid newer
    // record cannot bury a valid older one.
    let mut valid = candidates
        .iter()
        .filter(|(at, candidate)| *at < opened_at && closes(candidate));
    let (position, newest) = valid.next()?;
    Some(Boundaries {
        position: *position,
        newest,
        first: valid.next_back().map_or(newest, |(_, first)| first),
    })
}

/// What an opening's row reads, from the withdrawal and the reply that close
/// it ([`newest_and_first`]) and the ledger's own ending: its status, the words
/// it prints and the `ts` its AGE counts from.
fn row_state(
    opening: &Opening,
    cancel: Option<Boundaries<'_>>,
    reply: Option<Boundaries<'_>>,
    end: Option<&Event>,
) -> (Status, Vec<u8>, Vec<u8>) {
    // A valid withdrawal wins over any reply, however late: a straggler
    // answer must not reopen a request nobody is waiting on.
    match (cancel, reply, end) {
        (Some(Boundaries { newest, first, .. }), ..) => {
            (Status::Cancelled, newest.summary.clone(), first.at.clone())
        }
        (None, Some(Boundaries { newest, first, .. }), _) => {
            (Status::Replied, newest.summary.clone(), first.at.clone())
        }
        (None, None, Some(end)) if opening.ledger_valid => (
            Status::Retired,
            retired_summary(opening, end),
            end.ts.to_string().into_bytes(),
        ),
        (None, None, _) => (Status::Pending, opening.summary.clone(), opening.at.clone()),
    }
}

/// A closing record belongs only to the opening it actually closed.
#[must_use]
fn latest_endings<'a>(
    ledger: &'a [Event],
    session: SessionKey<'_>,
) -> HashMap<&'a [u8], &'a Event> {
    let latest = ledger
        .iter()
        .filter(|event| crate::events::opens_request(&event.action))
        .filter_map(|event| Some((event.reference.as_deref()?, event)))
        .collect::<HashMap<_, _>>();
    ledger::request_closures(ledger, session)
        .into_iter()
        .filter_map(|(at, request)| {
            let id = request.reference.as_deref()?;
            std::ptr::eq(request, *latest.get(id)?).then_some((id.as_bytes(), &ledger[at]))
        })
        .collect()
}

fn retired_summary(opening: &Opening, end: &Event) -> Vec<u8> {
    end.summary
        .as_deref()
        .filter(|_| end.action == crate::events::RETIRE_REQUEST)
        .map_or_else(
            || opening.summary.clone(),
            |text| fold_newlines(text.as_bytes().to_vec()),
        )
}

/// THE request sensor for a known session.
#[must_use]
pub(crate) fn states_in(container: &[u8], session: SessionKey<'_>) -> Vec<Request> {
    history(
        container,
        session,
        None,
        &mut crate::damage::Damage::default(),
        |_, _, _, _| {},
    )
    .0
}

/// A request in a personal view. The audience check still decides which end
/// the viewer holds. Only the history of that end changes on slot reuse.
#[derive(Clone)]
pub(crate) struct SeatRow {
    pub(crate) request: Request,
    pub(crate) earlier: bool,
}

impl SeatRow {
    /// The table and the memory pack give the same warning on inherited work.
    pub(crate) fn note(&self, mode: Mode) -> &'static str {
        match (self.earlier, mode) {
            (true, Mode::Mine) => "[sent by an earlier seat of this slot]",
            (true, Mode::Inbox) => "[sent to an earlier seat of this slot]",
            _ => "",
        }
    }
}

/// A foreign journal cannot prove that the reader's seat retired.
pub(crate) fn seat_rows(
    container: &[u8],
    session: SessionKey<'_>,
    viewer: &Viewer,
) -> impl ExactSizeIterator<Item = SeatRow> {
    noted_rows(
        container,
        session,
        viewer,
        &mut crate::damage::Damage::default(),
    )
}

fn noted_rows(
    container: &[u8],
    session: SessionKey<'_>,
    viewer: &Viewer,
    damage: &mut crate::damage::Damage,
) -> impl ExactSizeIterator<Item = SeatRow> + use<> {
    let slot = session
        .holds(viewer.identity())
        .then_some(viewer.slot.as_str());
    let (rows, earlier) = history(container, session, slot, damage, |_, _, _, _| {});
    rows.into_iter()
        .enumerate()
        .map(move |(at, request)| SeatRow {
            request,
            earlier: at < earlier,
        })
}

/// Return the rows and the length of the prefix opened before the last local
/// retirement. Count the newest opening of each id, even an opaque one.
/// Give the detail reader the exact opening and winning closing lines before
/// the table folds the text and discards the reply's file name.
fn history(
    container: &[u8],
    session: SessionKey<'_>,
    slot: Option<&str>,
    damage: &mut crate::damage::Damage,
    mut inspect: impl FnMut(&[u8], &[u8], Option<&[u8]>, Option<&Event>),
) -> (Vec<Request>, usize) {
    let (ledger, cut) = session_ledger(container, session, slot, damage);
    let ended = latest_endings(&ledger, session);
    let stream = reversed(container);
    // Every retained record carries its SCAN ORDINAL — its position in the
    // container, i.e. LEDGER ORDER, which is APPEND ORDER and NEVER `ts`
    // (colead ruling, 2026-08-24).
    let mut opened: HashMap<Vec<u8>, (usize, Opening)> = HashMap::new();
    let mut replies: HashMap<Vec<u8>, Vec<(usize, Closing)>> = HashMap::new();
    let mut cancels: HashMap<Vec<u8>, Vec<(usize, Closing)>> = HashMap::new();
    let mut accepts: HashMap<Vec<u8>, Vec<(usize, Closing)>> = HashMap::new();
    // Newest first, because that is the order they are met in.
    let mut refs: Vec<Vec<u8>> = Vec::new();
    let lines = read_lines(&stream);

    let mut current = None;
    for (scan, &line) in lines.iter().enumerate() {
        if Some(scan) == cut {
            current = Some(refs.len());
        }
        let Some(line) = event_line(line) else {
            continue;
        };
        let reference = extract(line, "ref");
        if reference.is_empty() {
            continue;
        }
        match extract(line, "action").as_slice() {
            action if crate::events::opens_request_bytes(action) => {
                // First seen in a newest-first scan is the NEWEST opening.
                if opened.contains_key(&reference) {
                    continue;
                }
                opened.insert(reference.clone(), (scan, Opening::read(line, action)));
                refs.push(reference);
            }
            b"reply" => replies
                .entry(reference)
                .or_default()
                .push((scan, Closing::read(line))),
            b"cancel" => cancels
                .entry(reference)
                .or_default()
                .push((scan, Closing::kept(line))),
            b"accept" => accepts
                .entry(reference)
                .or_default()
                .push((scan, Closing::kept(line))),
            _ => {}
        }
    }

    // Reversing the newest-first encounter order gives chronological output.
    refs.reverse();
    let earlier = current.map_or(0, |count| refs.len() - count);
    let rows = refs
        .into_iter()
        .filter_map(|reference| {
            let (opened_at, opening) = opened.remove(&reference)?;
            let no_candidates = Vec::new();
            let cancelled = cancels.get(&reference).unwrap_or(&no_candidates);
            let answered = replies.get(&reference).unwrap_or(&no_candidates);
            let cancel = newest_and_first(cancelled, opened_at, |candidate| {
                opening.withdrawn_by(candidate)
            });
            let reply = newest_and_first(answered, opened_at, |candidate| {
                opening.answered_by(candidate)
            });
            let end = ended.get(reference.as_slice()).copied();
            let (status, summary, status_since) = row_state(&opening, cancel, reply, end);
            let closing = cancel.or(reply).map(|winner| lines[winner.position]);
            inspect(&reference, lines[opened_at], closing, end);
            let withdrawal = cancel
                .filter(|_| status == Status::Cancelled)
                .and_then(|winner| winner.newest.line.clone());
            let accepted = accepts
                .get(&reference)
                .filter(|_| status == Status::Pending)
                .and_then(|candidates| first_acceptance(&opening, opened_at, candidates));
            Some(Request {
                relay: opening.relay,
                status,
                kind: opening.kind,
                id: reference,
                from: opening.from,
                to: opening.to,
                at: opening.at,
                body_file: opening.body_file,
                from_slot: opening.from_slot,
                to_slot: opening.to_slot,
                from_session: opening.from_session,
                to_session: opening.to_session,
                from_session_id: opening.from_session_id,
                to_session_id: opening.to_session_id,
                recorded: opening.recorded,
                summary,
                status_since,
                accepted,
                withdrawal,
                ledger_valid: opening.ledger_valid,
            })
        })
        .collect();
    (rows, earlier)
}

/// Prove one unique, byte-equivalent opening in both participant ledgers.
/// A repair may remove only its exact original closing line before checking
/// Pending; every other close or retirement still refuses.
///
/// # Errors
/// A missing, duplicate, malformed, divergent, unbound or closed opening.
pub fn bound_opening(
    ledgers: [&[u8]; 2],
    id: &str,
    repair: Option<&[u8]>,
) -> Result<Event, &'static str> {
    let mut proven = None;
    for (side, bytes) in ledgers.into_iter().enumerate() {
        let mut opens = read_lines(bytes).into_iter().filter(|line| {
            extract(line, "ref") == id.as_bytes()
                && crate::events::opens_request_bytes(&extract(line, "action"))
        });
        let line = opens.next().ok_or("missing opening")?;
        if opens.next().is_some() {
            return Err("duplicate opening");
        }
        let event = std::str::from_utf8(line)
            .ok()
            .and_then(|s| Event::parse_line(s).ok())
            .ok_or("malformed opening")?;
        let fields = [
            &event.actor_slot,
            &event.actor_session,
            &event.actor_session_id,
            &event.actor_launch_id,
            &event.target_slot,
            &event.target_session,
            &event.target_session_id,
            &event.target_launch_id,
        ];
        if fields
            .iter()
            .any(|field| field.value().is_none_or(str::is_empty))
        {
            return Err(
                "legacy or incomplete seat binding; report through your own lead and ask again",
            );
        }
        if proven.as_ref().is_some_and(|first| first != &event) {
            return Err("divergent opening");
        }
        let (name, uuid) = if side == 0 {
            (&event.actor_session, &event.actor_session_id)
        } else {
            (&event.target_session, &event.target_session_id)
        };
        let mut pending = Vec::new();
        for line in read_lines(bytes)
            .into_iter()
            .filter(|line| Some(*line) != repair)
        {
            pending.extend_from_slice(line);
            pending.push(b'\n');
        }
        let key = SessionKey::new(
            name.value().unwrap_or_default(),
            uuid.value().unwrap_or_default(),
        );
        if !states_in(&pending, key)
            .iter()
            .any(|row| row.id == id.as_bytes() && row.status == Status::Pending)
        {
            return Err("opening is no longer Pending");
        }
        proven = Some(event);
    }
    proven.ok_or("missing opening")
}

/// One routing member, owned — [`Member`]'s three states, kept past the life of
/// the line they were read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// The key is not in the record.
    Absent,
    /// The key is present and resolves to nothing.
    Empty,
    /// The key carries a value.
    Value(Vec<u8>),
}

impl Key {
    /// The value, or `None` when the key is absent; `Empty` answers `Some(&[])`.
    #[must_use]
    pub fn value(&self) -> Option<&[u8]> {
        match self {
            Self::Absent => None,
            Self::Empty => Some(&[]),
            Self::Value(bytes) => Some(bytes),
        }
    }

    /// Read one routing member off an event line.
    fn read(line: &[u8], name: &str) -> Self {
        match member(line, name) {
            Member::Absent => Self::Absent,
            Member::Empty => Self::Empty,
            Member::Value(bytes) => Self::Value(bytes.into_owned()),
        }
    }

    /// This member read as a session id.
    pub(crate) fn pin(&self) -> Pin<'_> {
        match self {
            Self::Absent => Pin::None,
            Self::Empty => Pin::Unusable,
            Self::Value(bytes) => std::str::from_utf8(bytes)
                .ok()
                .filter(|id| crate::events::is_session_id(id))
                .map_or(Pin::Unusable, Pin::Id),
        }
    }
}

/// One line as the JSON parser reads it, and the event the strict schema takes
/// from that same value — [`Event::parse_line`] in two steps; `None` where
/// either refuses.
fn strict(line: &[u8]) -> (Option<Value>, Option<Event>) {
    let value = std::str::from_utf8(line)
        .ok()
        .and_then(|text| json::parse(text).ok());
    let event = value
        .as_ref()
        .and_then(|value| Event::from_json(value).ok());
    (value, event)
}

/// A record's `actor_session_id` and `target_session_id`, read by the STRICT
/// event parser and never scraped: a scrape reads a wrong type or a spaced
/// member as absent and a duplicate as its first value, and would close by the
/// legacy name. When the schema refuses the line, an id key the decoded JSON
/// object names — however escaped — makes both ids unusable; a line naming
/// neither, or no JSON object at all, keeps the legacy "absent".
pub(crate) fn session_ids(line: &[u8]) -> [Key; 2] {
    let (value, event) = strict(line);
    ids_of(value.as_ref(), event.as_ref())
}

/// [`session_ids`] for a line already read by [`strict`].
fn ids_of(value: Option<&Value>, event: Option<&Event>) -> [Key; 2] {
    let key = |member: &RoutingMember| match member {
        RoutingMember::Absent => Key::Absent,
        RoutingMember::Invalid => Key::Empty,
        RoutingMember::Value(text) => Key::Value(text.as_bytes().to_vec()),
    };
    if let Some(event) = event {
        return [key(&event.actor_session_id), key(&event.target_session_id)];
    }
    let named = matches!(value, Some(Value::Obj(fields))
        if fields.iter().any(|(name, _)| name == "actor_session_id" || name == "target_session_id"));
    if named {
        [Key::Empty, Key::Empty]
    } else {
        [Key::Absent, Key::Absent]
    }
}

/// A session id member, as every request reader judges it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pin<'a> {
    /// No id recorded: the session name decides.
    None,
    /// A canonical id.
    Id(&'a str),
    /// Present and unusable: names nobody.
    Unusable,
}

/// Whether two ends' session halves — a name and its id member — are one
/// session: [`Identity::matches`]'s rule on scraped members.
pub(crate) fn same_session(left: (&str, &Key), right: (&str, &Key)) -> bool {
    match (left.1.pin(), right.1.pin()) {
        (Pin::Unusable, _) | (_, Pin::Unusable) => false,
        (Pin::Id(left), Pin::Id(right)) => left == right,
        _ => left.0 == right.0,
    }
}

/// This side's participant, as [`Identity`] names one — or `Unassociated` when
/// the bytes cannot be one: the event reader's rule, on scraped members.
fn identity_of<'a>(
    slot: &'a Key,
    session: &'a Key,
    id: &'a Key,
    display: &'a [u8],
) -> Identity<'a> {
    let text = |bytes: &'a [u8]| std::str::from_utf8(bytes).ok();
    match (slot, session) {
        (Key::Value(slot), Key::Value(session)) => match (text(slot), text(session), id.pin()) {
            (Some(slot), Some(session), Pin::None) => Identity::Routed { slot, session },
            (Some(slot), Some(session), Pin::Id(id)) => Identity::Stable { slot, session, id },
            _ => Identity::Unassociated,
        },
        (Key::Absent, Key::Absent) if *id == Key::Absent => match text(display) {
            Some(display) => Identity::Display(display),
            None => Identity::Unassociated,
        },
        _ => Identity::Unassociated,
    }
}

/// The `ask`/`review` that opened a request.
struct Opening {
    kind: Vec<u8>,
    from: Vec<u8>,
    to: Vec<u8>,
    at: Vec<u8>,
    body_file: Vec<u8>,
    /// Kept as KEYS rather than bytes: the ruled identity rule needs absent and
    /// present-but-empty told apart, and bytes cannot.
    from_slot: Key,
    to_slot: Key,
    from_session: Key,
    to_session: Key,
    from_session_id: Key,
    to_session_id: Key,
    /// The recorded target, built ONLY from a parsed Event — see
    /// [`RecordedTarget`]. The scraped bytes never reach a caller.
    recorded: Option<RecordedTarget>,
    summary: Vec<u8>,
    /// The closure owner can judge this opening only if it parsed as a ledger
    /// record. Opaque compatibility rows remain pending when no owner can see
    /// them, rather than being fabricated as retire-closed.
    ledger_valid: bool,
    relay: RelayFacts,
}

/// A candidate `reply`, `cancel` or `accept`.
struct Closing {
    at: Vec<u8>,
    actor: Vec<u8>,
    target: Vec<u8>,
    actor_slot: Key,
    target_slot: Key,
    actor_session: Key,
    target_session: Key,
    actor_session_id: Key,
    target_session_id: Key,
    summary: Vec<u8>,
    /// The line itself, kept only for a `cancel` or an `accept`
    /// ([`Closing::kept`]): a reply's line is never copied anywhere.
    line: Option<Vec<u8>>,
}

impl Opening {
    fn read(line: &[u8], action: &[u8]) -> Self {
        // ONE parse decides both facts: whether the record is a valid ledger
        // event at all, and whether it may carry an authoritative target.
        // There is no second, weaker reading of the same line.
        let (value, event) = strict(line);
        let [from_session_id, to_session_id] = ids_of(value.as_ref(), event.as_ref());
        Self {
            kind: action.to_vec(),
            from: extract(line, "actor"),
            to: extract(line, "target"),
            at: extract(line, "ts"),
            body_file: extract(line, "body_file"),
            from_slot: Key::read(line, "actor_slot"),
            to_slot: Key::read(line, "target_slot"),
            from_session: Key::read(line, "actor_session"),
            to_session: Key::read(line, "target_session"),
            from_session_id,
            to_session_id,
            recorded: event.as_ref().and_then(RecordedTarget::from_event),
            summary: fold_newlines(extract(line, "summary")),
            ledger_valid: event.is_some(),
            relay: RelayFacts::of(event.as_ref()),
        }
    }

    /// This request's SENDER.
    fn asker(&self) -> Identity<'_> {
        identity_of(
            &self.from_slot,
            &self.from_session,
            &self.from_session_id,
            &self.from,
        )
    }

    /// This request's TARGET.
    fn askee(&self) -> Identity<'_> {
        identity_of(
            &self.to_slot,
            &self.to_session,
            &self.to_session_id,
            &self.to,
        )
    }

    /// **Strict** — the full mirror: the reply's actor is this request's TARGET
    /// and the reply's target is this request's SENDER, with both comparisons
    /// made by [`Identity::matches`].
    ///
    /// **RULED (operational lead, 2026-09-17)** — see the module docs: beside
    /// the mirror, a reply whose target DISPLAY byte-equals an external
    /// slotless asker's display answers it, on the strict actor end unchanged.
    fn answered_by(&self, reply: &Closing) -> bool {
        self.askee().matches(reply.actor_identity())
            && (self.asker().matches(reply.target_identity())
                || crate::events::answers_external_asker(self.asker(), &self.from, &reply.target))
    }

    /// **RULED (operational lead, 2026-08-27)** — see the module docs.
    fn withdrawn_by(&self, cancel: &Closing) -> bool {
        crate::events::withdraws(
            &crate::events::Asker {
                identity: self.asker(),
                display: &self.from,
                slotless: matches!(self.from_slot, Key::Absent)
                    && !matches!(self.from_session, Key::Absent),
            },
            &crate::events::Withdrawal {
                identity: cancel.actor_identity(),
                unrouted: matches!(cancel.actor_slot, Key::Absent)
                    && matches!(cancel.actor_session, Key::Absent)
                    && matches!(cancel.target_slot, Key::Absent)
                    && matches!(cancel.target_session, Key::Absent),
            },
        )
    }
}

/// The parsed ledger records the session reader judges. Invalid or partial
/// lines stay outside the ledger, exactly as they do in [`crate::session`].
fn ledger_events(container: &[u8]) -> Vec<Event> {
    session_ledger(
        container,
        SessionKey::default(),
        None,
        &mut crate::damage::Damage::default(),
    )
    .0
}

/// A local retire normally carries only the slot. A recorded route must
/// identify this session, even when another session has reused its name.
fn retires_slot(event: &Event, session: SessionKey<'_>, slot: &str) -> bool {
    let bare = !event.target_session.is_present() && !event.target_session_id.is_present();
    event.action == "retire"
        && event.target_slot.value() == Some(slot)
        && (bare
            || event
                .target_identity()
                .is_some_and(|target| session.holds(target)))
}

/// Keep the reverse line number of the latest retirement alongside the strict
/// ledger. A retire needs no request id. Count all lines to agree with the
/// table scan even where the strict reader has skipped a damaged record.
fn session_ledger(
    container: &[u8],
    session: SessionKey<'_>,
    slot: Option<&str>,
    damage: &mut crate::damage::Damage,
) -> (Vec<Event>, Option<usize>) {
    let lines = read_lines(container);
    let mut cut = None;
    let mut ledger = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let Ok(text) = std::str::from_utf8(line) else {
            damage.unreadable(at + 1);
            continue;
        };
        let Ok(event) = Event::parse_line(text) else {
            if !text.trim().is_empty() {
                damage.unreadable(at + 1);
            }
            continue;
        };
        if slot.is_some_and(|slot| retires_slot(&event, session, slot)) {
            cut = Some(lines.len() - at - 1);
        }
        ledger.push(event);
    }
    (ledger, cut)
}

impl Closing {
    fn actor_identity(&self) -> Identity<'_> {
        identity_of(
            &self.actor_slot,
            &self.actor_session,
            &self.actor_session_id,
            &self.actor,
        )
    }

    fn target_identity(&self) -> Identity<'_> {
        identity_of(
            &self.target_slot,
            &self.target_session,
            &self.target_session_id,
            &self.target,
        )
    }

    fn read(line: &[u8]) -> Self {
        let [actor_session_id, target_session_id] = session_ids(line);
        Self {
            at: extract(line, "ts"),
            actor: extract(line, "actor"),
            target: extract(line, "target"),
            actor_slot: Key::read(line, "actor_slot"),
            target_slot: Key::read(line, "target_slot"),
            actor_session: Key::read(line, "actor_session"),
            target_session: Key::read(line, "target_session"),
            actor_session_id,
            target_session_id,
            summary: fold_newlines(extract(line, "summary")),
            line: None,
        }
    }

    /// [`Closing::read`], keeping the line's bytes.
    fn kept(line: &[u8]) -> Self {
        Self {
            line: Some(line.to_vec()),
            ..Self::read(line)
        }
    }
}

/// Newlines folded to spaces on every summary the sensor stores.
fn fold_newlines(mut value: Vec<u8>) -> Vec<u8> {
    for byte in &mut value {
        if *byte == b'\n' {
            *byte = b' ';
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::{
        EXIT_NO_IDENTITY, Key, Mode, NO_IDENTITY, Status, Viewer, header, is_slot, render, states,
        states_in, table,
    };
    use crate::events::SessionKey;
    use crate::time::Timestamp;
    use std::fs;
    use std::path::PathBuf;

    /// The clock for the tests whose subject is not the AGE column.
    const NOW: Timestamp = Timestamp::from_epoch(0);

    /// One session's events, as a `\n`-joined container.
    fn container(lines: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for line in lines {
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
        }
        out
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).expect("test fixtures are utf-8")
    }

    const ASK: &str = r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","summary":"the question"}"#;
    /// A ROUTED opening whose actor is a reserved name — the shape the ruling
    /// named literally.
    const ROUTED_ASK: &str = r#"{"ts":"t1","actor":"ae:compact:u1","action":"ask","target":"a:lead","ref":"r1","actor_slot":"main","actor_session":"s","target_slot":"main","target_session":"s","summary":"handover"}"#;
    /// `ae compact`'s handover ask as BOTH writers emit it from a pane (live
    /// capture, 2026-08-27): the reserved override as the actor, the pane's
    /// session, and NO actor slot — "external senders have none".
    const HALFKEY_ASK: &str = r#"{"ts":"t1","actor":"ae:compact:u1","action":"ask","target":"a:lead","ref":"r1","actor_session":"s","target_slot":"main","target_session":"s","summary":"handover"}"#;
    /// Not a shape any writer emits: an EMPTY actor (the emitter falls back to
    /// `human`).
    const EMPTYACTOR_ASK: &str = r#"{"ts":"t1","actor":"","action":"ask","target":"a:lead","ref":"r1","actor_slot":"main","actor_session":"s","target_slot":"main","target_session":"s","summary":"corrupt"}"#;
    /// A PRESENT-but-empty actor slot is a writer bug, and stays half a key.
    const EMPTYSLOT_ASK: &str = r#"{"ts":"t1","actor":"ae:compact:u1","action":"ask","target":"a:lead","ref":"r1","actor_slot":"","actor_session":"s","target_slot":"main","target_session":"s","summary":"handover"}"#;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("ae-requests-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("scratch");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_header_is_the_frozen_bytes() {
        assert_eq!(
            text(&header()),
            "STATUS   TYPE     ID                           AGE  FROM                 TO                   SUMMARY\n"
        );
    }

    #[test]
    fn a_row_ages_from_its_opening_while_pending_and_from_its_close_once_closed() {
        // Each row has other records whose time a wrong rule would count from:
        // the opening of a closed row, an earlier opening of a reused id, a
        // closing record nobody may write, a follow-up, a second withdrawal
        // and an acceptance.
        let scratch = Scratch::new("ages");
        let dir = scratch.0.join("live");
        fs::create_dir_all(&dir).expect("session directory");
        fs::write(
            dir.join("events.jsonl"),
            container(&[
                r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:worker","ref":"q-undated","summary":"undated"}"#,
                r#"{"ts":"2026-09-28T12:00:00Z","actor":"lead","action":"ask","target":"gone","ref":"q-retired","actor_slot":"main","actor_session":"live","target_slot":"spawned.3","target_session":"live","summary":"about to leave"}"#,
                r#"{"ts":"2026-09-29T11:00:00Z","actor":"lead","action":"retire","target":"gone","ref":"0199c0de-1234-4890-abcd-ef0123456789","target_slot":"spawned.3"}"#,
                r#"{"ts":"2026-10-01T01:00:00Z","actor":"lead","action":"ask","target":"worker","ref":"q-replied","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"first round"}"#,
                r#"{"ts":"2026-10-01T02:00:00Z","actor":"worker","action":"reply","target":"lead","ref":"q-replied","actor_slot":"worker.0","actor_session":"live","target_slot":"main","target_session":"live","summary":"stale answer"}"#,
                r#"{"ts":"2026-10-01T06:00:00Z","actor":"lead","action":"ask","target":"worker","ref":"q-replied","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"second round"}"#,
                r#"{"ts":"2026-10-01T07:00:00Z","actor":"other","action":"reply","target":"lead","ref":"q-replied","actor_slot":"spawned.9","actor_session":"live","target_slot":"main","target_session":"live","summary":"not mine"}"#,
                r#"{"ts":"2026-10-01T09:00:00Z","actor":"worker","action":"reply","target":"lead","ref":"q-replied","actor_slot":"worker.0","actor_session":"live","target_slot":"main","target_session":"live","summary":"first answer"}"#,
                r#"{"ts":"2026-10-01T07:00:00Z","actor":"lead","action":"review","target":"worker","ref":"q-withdrawn","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"please review"}"#,
                r#"{"ts":"2026-10-01T08:00:00Z","actor":"worker","action":"cancel","target":"lead","ref":"q-withdrawn","actor_slot":"worker.0","actor_session":"live","target_slot":"main","target_session":"live","summary":"not the asker"}"#,
                r#"{"ts":"2026-10-01T11:48:00Z","actor":"lead","action":"ask","target":"worker","ref":"q-pending","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"open question"}"#,
                r#"{"ts":"2026-10-01T11:55:00Z","actor":"worker","action":"accept","target":"lead","ref":"q-pending","actor_slot":"worker.0","actor_session":"live","target_slot":"main","target_session":"live","summary":"on it"}"#,
                r#"{"ts":"2026-10-01T11:59:00Z","actor":"worker","action":"reply","target":"lead","ref":"q-replied","actor_slot":"worker.0","actor_session":"live","target_slot":"main","target_session":"live","summary":"follow-up"}"#,
                r#"{"ts":"2026-10-01T11:59:15Z","actor":"lead","action":"cancel","target":"worker","ref":"q-withdrawn","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"withdrawn"}"#,
                r#"{"ts":"2026-10-01T11:59:50Z","actor":"lead","action":"cancel","target":"worker","ref":"q-withdrawn","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"withdrawn again"}"#,
            ]),
        )
        .expect("write ledger");
        let now = Timestamp::parse("2026-10-01T12:00:00Z").expect("the fixed clock");

        let view = text(&render(&dir, Mode::All, &Viewer::default(), None, now).stdout);

        assert_eq!(
            view,
            "STATUS   TYPE     ID                           AGE  FROM                 TO                   SUMMARY\n\
             pending  ask      q-undated                    -    a:lead               a:worker             undated\n\
             retired  ask      q-retired                    2d   lead                 gone                 about to leave\n\
             replied  ask      q-replied                    3h   lead                 worker               follow-up\n\
             cancelled review   q-withdrawn                  45s  lead                 worker               withdrawn again\n\
             accepted ask      q-pending                    12m  lead                 worker               open question\n"
        );
    }

    #[test]
    fn an_unreadable_reopening_stays_pending_after_the_earlier_openings_retire() {
        // The ledger closes the id's last READABLE opening. The newer one it
        // cannot read is not that request, so the retire neither closes it nor
        // gives it an age.
        let body = container(&[
            r#"{"ts":"2026-10-01T06:00:00Z","actor":"lead","action":"ask","target":"worker","ref":"r1","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"first"}"#,
            r#"{"ts":"2026-10-01T07:00:00Z","actor":"lead","action":"retire","target":"worker","ref":"0199c0de-1234-4890-abcd-ef0123456789","target_slot":"worker.0"}"#,
            r#"{"ts":"t1","actor":"lead","action":"ask","target":"worker","ref":"r1","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"again"}"#,
        ]);
        let rows = states_in(&body, SessionKey::named("live"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, Status::Pending);
        assert_eq!(rows[0].status_since, b"t1");
    }

    #[test]
    fn a_twice_withdrawn_row_keeps_the_newest_cancel_line() {
        const AGAIN: &str =
            r#"{"ts":"t3","actor":"a:lead","action":"cancel","ref":"r1","summary":"again"}"#;
        let body = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:lead","action":"cancel","ref":"r1","summary":"withdrawn"}"#,
            AGAIN,
        ]);
        let rows = states(&body);
        assert_eq!(rows[0].status, Status::Cancelled);
        assert_eq!(rows[0].withdrawal.as_deref(), Some(AGAIN.as_bytes()));
    }

    #[test]
    fn an_empty_container_is_the_header_alone() {
        assert_eq!(table(b"", Mode::All, &Viewer::default(), NOW), header());
    }

    #[test]
    fn a_missing_container_is_quiet_and_succeeds() {
        let scratch = Scratch::new("absent");
        let out = render(&scratch.0, Mode::All, &Viewer::default(), None, NOW);
        assert_eq!(out.stdout, header());
        assert!(out.stderr.is_empty(), "absent is quiet, not degraded");
        assert_eq!(out.code, 0);
    }

    #[test]
    fn mine_and_inbox_refuse_before_the_header_when_no_identity_was_detected() {
        let scratch = Scratch::new("noid");
        fs::write(scratch.0.join("events.jsonl"), container(&[ASK])).expect("write");
        for mode in [Mode::Mine, Mode::Inbox] {
            let out = render(&scratch.0, mode, &Viewer::default(), None, NOW);
            assert!(
                out.stdout.is_empty(),
                "{mode:?}: the refusal precedes the header"
            );
            let helper =
                crate::words::shell_word(&scratch.0.join("requests").display().to_string());
            assert_eq!(
                text(&out.stderr),
                format!("{NO_IDENTITY} {helper} all\n"),
                "{mode:?}"
            );
            assert_eq!(out.code, EXIT_NO_IDENTITY, "{mode:?}");
            assert_ne!(out.code, 2, "{mode:?}: pinned to 1, not the usage code");
        }
    }

    #[test]
    fn all_needs_no_identity() {
        let scratch = Scratch::new("all-noid");
        fs::write(scratch.0.join("events.jsonl"), container(&[ASK])).expect("write");
        let out = render(&scratch.0, Mode::All, &Viewer::default(), None, NOW);
        assert_eq!(out.code, 0);
        assert!(text(&out.stdout).contains("the question"));
    }

    #[test]
    fn a_console_ask_folds_into_the_table_reading_as_the_human() {
        let shown = text(&table(
            &container(&[
                r#"{"ts":"t1","actor":"console:local","action":"ask","target":"a:lead","ref":"r1","summary":"the question"}"#,
            ]),
            Mode::All,
            &Viewer::default(),
            NOW,
        ));
        assert!(shown.contains("human:chat"), "{shown}");
        assert!(shown.contains("the question"), "{shown}");
        assert!(!shown.contains("console:local"), "{shown}");
    }

    #[test]
    fn identity_cells_pass_everything_but_the_exact_sink_through() {
        use super::displayed;
        assert_eq!(displayed(b"console:local"), b"human:chat".as_slice());
        for passthrough in [
            b"console:".as_slice(),
            b"console:localx".as_slice(),
            b"lead".as_slice(),
            b"\xff\xfe".as_slice(),
        ] {
            assert_eq!(displayed(passthrough), passthrough, "{passthrough:?}");
        }
    }

    #[test]
    fn a_target_retired_in_its_session_is_reported_retired_not_pending() {
        let scratch = Scratch::new("target-retired");
        let dir = scratch.0.join("live");
        fs::create_dir_all(&dir).expect("session directory");
        fs::write(
            dir.join("events.jsonl"),
            container(&[
                r#"{"ts":"2026-09-13T10:00:00Z","actor":"lead","action":"ask","target":"worker","ref":"r1","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"question"}"#,
                r#"{"ts":"2026-09-13T10:01:00Z","actor":"lead","action":"retire","target":"worker","ref":"0199c0de-1234-4890-abcd-ef0123456789","target_slot":"worker.0"}"#,
            ]),
        )
        .expect("write ledger");

        let view = text(&render(&dir, Mode::All, &Viewer::default(), None, NOW).stdout);
        assert!(view.contains("retired"), "{view}");
        assert!(!view.contains("pending"), "{view}");
    }

    #[test]
    fn an_asker_retired_in_its_session_is_reported_retired_not_pending() {
        let scratch = Scratch::new("asker-retired");
        let dir = scratch.0.join("live");
        fs::create_dir_all(&dir).expect("session directory");
        fs::write(
            dir.join("events.jsonl"),
            container(&[
                r#"{"ts":"2026-09-13T10:00:00Z","actor":"worker","action":"review","target":"lead","ref":"r1","actor_slot":"spawned.1","actor_session":"live","target_slot":"main","target_session":"live","summary":"question"}"#,
                r#"{"ts":"2026-09-13T10:01:00Z","actor":"lead","action":"retire","target":"worker","ref":"0199c0de-1234-4890-abcd-ef0123456789","target_slot":"spawned.1"}"#,
            ]),
        )
        .expect("write ledger");

        let view = text(&render(&dir, Mode::All, &Viewer::default(), None, NOW).stdout);
        assert!(view.contains("retired"), "{view}");
        assert!(!view.contains("pending"), "{view}");
    }

    #[test]
    fn a_request_with_no_retire_stays_pending() {
        let scratch = Scratch::new("no-retire");
        let dir = scratch.0.join("live");
        fs::create_dir_all(&dir).expect("session directory");
        fs::write(
            dir.join("events.jsonl"),
            container(&[
                r#"{"ts":"2026-09-13T10:00:00Z","actor":"lead","action":"ask","target":"worker","ref":"r1","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"question"}"#,
            ]),
        )
        .expect("write ledger");

        let view = text(&render(&dir, Mode::All, &Viewer::default(), None, NOW).stdout);
        assert!(view.contains("pending"), "{view}");
        assert!(!view.contains("retired"), "{view}");
    }

    #[test]
    fn a_retired_request_is_distinguishable_from_a_replied_request() {
        let scratch = Scratch::new("retired-and-replied");
        let dir = scratch.0.join("live");
        fs::create_dir_all(&dir).expect("session directory");
        fs::write(
            dir.join("events.jsonl"),
            container(&[
                r#"{"ts":"2026-09-13T10:00:00Z","actor":"lead","action":"ask","target":"worker","ref":"retired-request","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"question"}"#,
                r#"{"ts":"2026-09-13T10:01:00Z","actor":"lead","action":"retire","target":"worker","ref":"0199c0de-1234-4890-abcd-ef0123456789","target_slot":"worker.0"}"#,
                r#"{"ts":"2026-09-13T10:02:00Z","actor":"lead","action":"ask","target":"worker","ref":"replied-request","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"question"}"#,
                r#"{"ts":"2026-09-13T10:03:00Z","actor":"worker","action":"reply","target":"lead","ref":"replied-request","actor_slot":"worker.0","actor_session":"live","target_slot":"main","target_session":"live","summary":"answer"}"#,
            ]),
        )
        .expect("write ledger");

        let view = text(&render(&dir, Mode::All, &Viewer::default(), None, NOW).stdout);
        let retired = view
            .lines()
            .find(|line| line.contains("retired-request"))
            .expect("retired row");
        let replied = view
            .lines()
            .find(|line| line.contains("replied-request"))
            .expect("replied row");
        assert!(retired.starts_with("retired "), "{retired}");
        assert!(replied.starts_with("replied "), "{replied}");
    }

    #[test]
    fn ledger_consultation_preserves_both_request_traversal_contracts() {
        let reply_before_opening = container(&[
            r#"{"ts":"2026-09-13T10:00:00Z","actor":"worker","action":"reply","target":"lead","ref":"r1","actor_slot":"worker.0","actor_session":"live","target_slot":"main","target_session":"live","summary":"early answer"}"#,
            r#"{"ts":"2026-09-13T10:01:00Z","actor":"lead","action":"ask","target":"worker","ref":"r1","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"question"}"#,
        ]);
        assert_eq!(
            states_in(&reply_before_opening, SessionKey::named("live"))[0].status,
            Status::Pending,
            "a reply before its opening closes nothing"
        );

        let re_opened = container(&[
            r#"{"ts":"2026-09-13T10:00:00Z","actor":"lead","action":"ask","target":"worker","ref":"r1","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"first"}"#,
            r#"{"ts":"2026-09-13T10:01:00Z","actor":"worker","action":"reply","target":"lead","ref":"r1","actor_slot":"worker.0","actor_session":"live","target_slot":"main","target_session":"live","summary":"answer"}"#,
            r#"{"ts":"2026-09-13T10:02:00Z","actor":"lead","action":"ask","target":"worker","ref":"r1","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live","summary":"reopened"}"#,
        ]);
        let rows = states_in(&re_opened, SessionKey::named("live"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, Status::Pending);
        assert_eq!(rows[0].summary, b"reopened");
    }

    #[test]
    fn sc_518_a_full_mirror_reply_closes_and_carries_its_own_text() {
        let body = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"the answer"}"#,
        ]);
        let rows = states(&body);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, Status::Replied);
        assert_eq!(rows[0].summary, b"the answer", "the DISPLAY summary closes");
    }

    #[test]
    fn sc_518_a_reply_addressed_elsewhere_leaves_the_request_pending() {
        // Both halves of the mirror, one at a time.
        let wrong_target = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:third","ref":"r1","summary":"misaddressed"}"#,
        ]);
        let wrong_actor = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:third","action":"reply","target":"a:lead","ref":"r1","summary":"stranger"}"#,
        ]);
        for (body, why) in [(wrong_target, "target end"), (wrong_actor, "actor end")] {
            let rows = states(&body);
            assert_eq!(rows[0].status, Status::Pending, "{why}");
            assert_eq!(rows[0].summary, b"the question", "{why}");
        }
    }

    #[test]
    fn sc_518_routing_keys_decide_when_both_sides_carry_them() {
        // Same display names on both sides, opposed routing keys: the mirror
        // must fail on the keys, which name-matching alone would pass.
        let body = container(&[
            r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","actor_slot":"main","actor_session":"s","target_slot":"worker.0","target_session":"s","summary":"q"}"#,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","actor_slot":"spawned.3","actor_session":"s","target_slot":"main","target_session":"s","summary":"wrong slot"}"#,
        ]);
        assert_eq!(states(&body)[0].status, Status::Pending);

        let session_mismatch = container(&[
            r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","actor_slot":"main","actor_session":"s","target_slot":"worker.0","target_session":"s","summary":"q"}"#,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","actor_slot":"worker.0","actor_session":"other","target_slot":"main","target_session":"s","summary":"wrong session"}"#,
        ]);
        assert_eq!(states(&session_mismatch)[0].status, Status::Pending);
    }

    #[test]
    fn sc_518_a_keyless_request_is_not_closed_by_a_routed_reply() {
        // GAP 1, THE ASYMMETRIC DIRECTION — the shape the corpus does not have.
        let body = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","actor_slot":"worker.0","actor_session":"s","target_slot":"main","target_session":"s","summary":"routed reply"}"#,
        ]);
        let rows = states(&body);
        assert_eq!(rows[0].status, Status::Pending);
        assert_eq!(
            rows[0].summary, b"the question",
            "and it keeps the opening's own text"
        );

        // The control that makes the assertion mean something: the SAME opening
        // closed by a keyless reply, which is Display to Display and DOES
        // close.
        let both_keyless = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"keyless reply"}"#,
        ]);
        assert_eq!(states(&both_keyless)[0].status, Status::Replied);
    }

    #[test]
    fn sc_518_an_empty_routing_member_is_not_an_absent_one() {
        // GAP 5 (lexec's): the ONE shape where Empty and Absent diverge, and the
        // one a reader who thinks they are the same gets wrong while passing
        // every byte the corpus owns.
        let keyless_reply = r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"absent keys"}"#;
        let empty_reply = r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","actor_slot":"","actor_session":"","target_slot":"","target_session":"","summary":"empty keys"}"#;

        // ASK is keyless, so the opening is a Display identity.
        assert_eq!(
            states(&container(&[ASK, keyless_reply]))[0].status,
            Status::Replied,
            "absent on both sides is the display fallback"
        );
        assert_eq!(
            states(&container(&[ASK, empty_reply]))[0].status,
            Status::Pending,
            "present-and-empty is Unassociated, and matches nothing"
        );

        // And the pair that shows why the corpus could not tell them apart: a
        // routed opening refuses both, so every captured shape agrees.
        let routed_ask = r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","actor_slot":"main","actor_session":"s","target_slot":"worker.0","target_session":"s","summary":"q"}"#;
        for reply in [keyless_reply, empty_reply] {
            assert_eq!(
                states(&container(&[routed_ask, reply]))[0].status,
                Status::Pending,
                "a routed opening refuses both, which is why no capture separates them"
            );
        }
    }

    #[test]
    fn sc_518_half_a_routing_key_names_nobody_even_beside_a_display_opening() {
        // THE THIRD SHAPE IN THE Unassociated FAMILY, and the corpus cannot see
        // it either.
        let half_keyed_reply = r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","actor_slot":"worker.0","target_slot":"main","summary":"half a key"}"#;
        // ASK is keyless, so its participants are Display identities.
        assert_eq!(
            states(&container(&[ASK, half_keyed_reply]))[0].status,
            Status::Pending,
            "a slot with no session names nobody, and does not become its display name"
        );
        // The control, on the same opening: a fully keyless reply DOES close it,
        // so the assertion above is about the half key and not about the reply.
        let keyless_reply = r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"no keys"}"#;
        assert_eq!(
            states(&container(&[ASK, keyless_reply]))[0].status,
            Status::Replied
        );
        // And the other half of the pair, for completeness: a session with no
        // slot is the same species.
        let session_only_reply = r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","actor_session":"s","target_session":"s","summary":"the other half"}"#;
        assert_eq!(
            states(&container(&[ASK, session_only_reply]))[0].status,
            Status::Pending
        );
    }

    #[test]
    fn an_identity_that_is_not_valid_utf8_names_nobody() {
        // THE UTF-8 GATE, as a test rather than as a paragraph.
        let mut ask = Vec::from(
            &br#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","actor_slot":"main","actor_session":"s","target_slot":""#[..],
        );
        ask.extend_from_slice(&[0xFF, 0xFE]);
        ask.extend_from_slice(br#"","target_session":"s","summary":"q"}"#);
        let mut reply = Vec::from(
            &br#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","actor_slot":""#[..],
        );
        reply.extend_from_slice(&[0xFF, 0xFE]);
        reply.extend_from_slice(
            br#"","actor_session":"s","target_slot":"main","target_session":"s","summary":"a"}"#,
        );
        let mut body = ask;
        body.push(b'\n');
        body.extend_from_slice(&reply);
        body.push(b'\n');

        let rows = states(&body);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].status,
            Status::Pending,
            "identical undecodable slots are still not an identity"
        );
        // The member was READ — this is a gate on the comparison, not on the
        // extraction, and the published row still carries the bytes verbatim.
        assert_eq!(rows[0].to_slot, Key::Value(vec![0xFF, 0xFE]));
    }

    #[test]
    fn sc_518a_a_terminal_that_precedes_its_opening_closes_nothing() {
        // The ORDER rule alone, with identity deliberately PERFECT so a failure
        // can only be about ordering.
        let reply_first = container(&[
            r#"{"ts":"t1","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"answered before it was asked"}"#,
            ASK,
        ]);
        let rows = states(&reply_first);
        assert_eq!(rows[0].status, Status::Pending);
        assert_eq!(rows[0].summary, b"the question");

        // The control, and it is what makes the assertion about ORDER: the same
        // two records the other way round DO close.
        let ask_first = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"answered after it was asked"}"#,
        ]);
        assert_eq!(states(&ask_first)[0].status, Status::Replied);
    }

    #[test]
    fn sc_518a_a_re_ask_opens_a_new_lifecycle_that_the_old_terminal_cannot_close() {
        // GAP 2.
        let body = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"the first answer"}"#,
            r#"{"ts":"t3","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","summary":"asked again"}"#,
        ]);
        let rows = states(&body);
        assert_eq!(rows.len(), 1, "one row per ref");
        assert_eq!(
            rows[0].status,
            Status::Pending,
            "the new lifecycle is not born closed by the old lifecycle's reply"
        );
        assert_eq!(rows[0].summary, b"asked again");

        // And the earlier terminal is not merely ignored — a reply AFTER the
        // re-ask closes the new lifecycle, so the rule is about reach and not
        // about discarding replies.
        let answered_again = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"the first answer"}"#,
            r#"{"ts":"t3","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","summary":"asked again"}"#,
            r#"{"ts":"t4","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"the second answer"}"#,
        ]);
        let rows = states(&answered_again);
        assert_eq!(rows[0].status, Status::Replied);
        assert_eq!(rows[0].summary, b"the second answer");
    }

    #[test]
    fn sc_518a_a_cancel_before_its_opening_has_no_effect_whatever_authorization_says() {
        // GAP 3, AND OUTCOME-NEUTRAL BY CONSTRUCTION.
        let re_ask = r#"{"ts":"t3","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","summary":"asked again"}"#;
        let own =
            r#"{"ts":"t2","actor":"a:lead","action":"cancel","ref":"r1","summary":"withdrawn"}"#;
        let stranger =
            r#"{"ts":"t2","actor":"a:stranger","action":"cancel","ref":"r1","summary":"not mine"}"#;
        let anonymous = r#"{"ts":"t2","action":"cancel","ref":"r1","summary":"nobody"}"#;

        let without = states(&container(&[ASK]));
        for cancel in [own, stranger, anonymous] {
            // The cancel precedes the opening.
            let with = states(&container(&[cancel, ASK]));
            assert_eq!(
                with, without,
                "a pre-opening cancel changed the row: {cancel}"
            );
        }

        // The same rule from the re-ask side: an earlier lifecycle's cancel
        // cannot reach forward, so the re-asked row is identical to the row of
        // a container holding only the re-ask.
        let only_re_ask = states(&container(&[re_ask]));
        for cancel in [own, stranger, anonymous] {
            let re_asked = states(&container(&[ASK, cancel, re_ask]));
            assert_eq!(
                re_asked, only_re_ask,
                "an earlier lifecycle's cancel reached the re-ask: {cancel}"
            );
        }
    }

    /// **NON-GATING DIAGNOSTIC** — a `cancel` AND a `reply` both attached to
    /// one opening.
    #[test]
    #[ignore = "records unratified two-terminal precedence behavior; not a gate"]
    fn diagnostic_two_terminals_on_one_opening() {
        let cancel_then_reply = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:lead","action":"cancel","ref":"r1","summary":"never mind"}"#,
            r#"{"ts":"t3","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"too late"}"#,
        ]);
        let reply_then_cancel = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"answered"}"#,
            r#"{"ts":"t3","actor":"a:lead","action":"cancel","ref":"r1","summary":"withdrawn anyway"}"#,
        ]);
        // IS, not contract, and BOTH orders are recorded rather than related:
        // this build resolves by KIND (cancellation wins) rather than by
        // recency, so the two agree — but that agreement is a property of the
        // current resolver and not of anything ruled.
        assert_eq!(states(&cancel_then_reply)[0].status, Status::Cancelled);
        assert_eq!(states(&reply_then_cancel)[0].status, Status::Cancelled);
    }

    /// The ruling's strict half, gated: the request's own sender withdraws it —
    /// a stranger and an unattributed cancel do not.
    #[test]
    fn the_request_s_own_sender_withdraws_it_and_nobody_else_does() {
        let after = |actor: &str, summary: &str| {
            let cancel = format!(
                r#"{{"ts":"t2",{actor}"action":"cancel","ref":"r1","summary":"{summary}"}}"#
            );
            states(&container(&[ASK, &cancel]))[0].status
        };
        assert_eq!(
            after(r#""actor":"a:lead","#, "withdrawn"),
            Status::Cancelled
        );
        assert_eq!(
            after(r#""actor":"a:stranger","#, "not mine"),
            Status::Pending
        );
        assert_eq!(after("", "nobody"), Status::Pending);
    }

    #[test]
    fn an_invalid_newer_reply_cannot_bury_a_valid_older_one() {
        // The retain-then-validate shape exists to prevent this: keeping only
        // the newest RAW candidate and validating it afterwards renders this
        // `pending`.
        let replies = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"valid answer"}"#,
            r#"{"ts":"t3","actor":"a:stranger","action":"reply","target":"a:lead","ref":"r1","summary":"stranger answer"}"#,
        ]);
        let rows = states(&replies);
        assert_eq!(rows[0].status, Status::Replied);
        assert_eq!(rows[0].summary, b"valid answer");
    }

    /// The cancel half of retain-then-validate, gated now that cancel
    /// authorization is ruled: an invalid newer cancel cannot bury a valid
    /// older one.
    #[test]
    fn an_invalid_newer_cancel_cannot_bury_a_valid_older_one() {
        let body = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:lead","action":"cancel","ref":"r1","summary":"valid withdrawal"}"#,
            r#"{"ts":"t3","actor":"a:stranger","action":"cancel","ref":"r1","summary":"stranger cancel"}"#,
        ]);
        let rows = states(&body);
        assert_eq!(rows[0].status, Status::Cancelled);
        assert_eq!(rows[0].summary, b"valid withdrawal");
    }

    /// The ruled arm, gated: a SLOTLESS cancel withdraws a ROUTED or a
    /// SLOTLESS-SENDER request on exact, non-empty actor bytes — `ae compact
    /// --digest-only`'s shape — and on nothing looser.
    #[test]
    fn a_slotless_cancel_withdraws_on_exact_actor_bytes_only() {
        let after = |opening: &str, actor_member: &str| {
            let cancel = format!(
                r#"{{"ts":"t2",{actor_member}"action":"cancel","ref":"r1","summary":"withdrawn"}}"#
            );
            states(&container(&[opening, &cancel]))[0].status
        };
        for opening in [ROUTED_ASK, HALFKEY_ASK] {
            assert_eq!(
                after(opening, r#""actor":"ae:compact:u1","#),
                Status::Cancelled,
                "exact bytes, no slot data: {opening}"
            );
            assert_eq!(
                after(opening, r#""actor":"ae:compact:u2","#),
                Status::Pending,
                "another actor"
            );
            assert_eq!(
                after(opening, r#""actor":"AE:COMPACT:U1","#),
                Status::Pending,
                "bytes, not a case-fold"
            );
            assert_eq!(
                after(opening, r#""actor":"ae:compact:u1 ","#),
                Status::Pending,
                "bytes, not a trim"
            );
            assert_eq!(
                after(opening, r#""actor":"","#),
                Status::Pending,
                "an empty actor names nobody"
            );
            assert_eq!(after(opening, ""), Status::Pending, "no actor names nobody");
        }
        assert_eq!(
            after(EMPTYSLOT_ASK, r#""actor":"ae:compact:u1","#),
            Status::Pending,
            "a present-but-empty opening slot is half a key, not the slotless-sender shape"
        );
        // Equal bytes alone would close this: the guard is what keeps two
        // empty actors from naming the same nobody.
        assert_eq!(
            after(EMPTYACTOR_ASK, r#""actor":"","#),
            Status::Pending,
            "empty equals empty is not an identity"
        );
    }

    /// Slot data on the cancel, right or wrong, is judged by slot + session
    /// alone, exactly as a reply's is: equal actor bytes do not rescue a
    /// mismatched key, a matching key does not need them, and half a key
    /// names nobody even beside equal bytes.
    #[test]
    fn a_stamped_cancel_stays_under_strict_slot_and_session_matching() {
        let after = |members: &str| {
            let cancel = format!(
                r#"{{"ts":"t2","action":"cancel","ref":"r1",{members}"summary":"withdrawn"}}"#
            );
            states(&container(&[ROUTED_ASK, &cancel]))[0].status
        };
        assert_eq!(
            after(r#""actor":"ae:compact:u1","actor_slot":"worker.0","actor_session":"s","#),
            Status::Pending,
            "same bytes, another slot"
        );
        assert_eq!(
            after(r#""actor":"ae:compact:u1","actor_slot":"main","actor_session":"other","#),
            Status::Pending,
            "same bytes, another session"
        );
        assert_eq!(
            after(r#""actor":"renamed:lead","actor_slot":"main","actor_session":"s","#),
            Status::Cancelled,
            "the key matches; the display need not"
        );
        assert_eq!(
            after(r#""actor":"ae:compact:u1","actor_slot":"","actor_session":"","#),
            Status::Pending,
            "present-and-empty is half a key"
        );
        assert_eq!(
            after(r#""actor":"ae:compact:u1","actor_slot":"main","#),
            Status::Pending,
            "one member of two is half a key"
        );
    }

    /// "No routing member at all" is all four: a cancel whose ACTOR side is
    /// bare but which carries a target slot or session — a value or a
    /// present-but-empty one — is carrying routing data, and stays under the
    /// strict rule on both opening shapes.
    #[test]
    fn a_cancel_carrying_a_target_member_is_not_slotless() {
        let after = |opening: &str, members: &str| {
            let cancel = format!(
                r#"{{"ts":"t2","actor":"ae:compact:u1","action":"cancel","ref":"r1",{members}"summary":"withdrawn"}}"#
            );
            states(&container(&[opening, &cancel]))[0].status
        };
        for opening in [ROUTED_ASK, HALFKEY_ASK] {
            assert_eq!(
                after(opening, ""),
                Status::Cancelled,
                "the bare shape: {opening}"
            );
            for members in [
                r#""target_slot":"main","#,
                r#""target_session":"s","#,
                r#""target_slot":"main","target_session":"s","#,
                r#""target_slot":"","#,
                r#""target_session":"","#,
                r#""target_slot":"","target_session":"","#,
            ] {
                assert_eq!(
                    after(opening, members),
                    Status::Pending,
                    "a target member is routing data: {members} on {opening}"
                );
            }
        }
    }

    /// Order rule under the ruled arm, in the positive: it withdraws
    /// only the opening it FOLLOWS, and a re-ask opens a lifecycle an earlier
    /// withdrawal cannot reach.
    #[test]
    fn the_slotless_arm_obeys_causality_and_a_re_ask() {
        let own = r#"{"ts":"t2","actor":"ae:compact:u1","action":"cancel","ref":"r1","summary":"withdrawn"}"#;
        let re_ask = r#"{"ts":"t3","actor":"ae:compact:u1","action":"ask","target":"a:lead","ref":"r1","actor_session":"s","target_slot":"main","target_session":"s","summary":"asked again"}"#;
        for opening in [ROUTED_ASK, HALFKEY_ASK] {
            assert_eq!(
                states(&container(&[opening, own]))[0].status,
                Status::Cancelled
            );
            assert_eq!(
                states(&container(&[own, opening])),
                states(&container(&[opening])),
                "before its opening: no effect"
            );
            let re_asked = states(&container(&[opening, own, re_ask]));
            assert_eq!(
                re_asked,
                states(&container(&[re_ask])),
                "an earlier lifecycle's withdrawal cannot reach the re-ask"
            );
            assert_eq!(re_asked[0].status, Status::Pending);
        }
    }

    #[test]
    fn the_newest_valid_candidate_of_a_kind_is_the_one_that_counts() {
        let body = container(&[
            ASK,
            r#"{"ts":"t2","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"older answer"}"#,
            r#"{"ts":"t3","actor":"a:worker","action":"reply","target":"a:lead","ref":"r1","summary":"newer answer"}"#,
        ]);
        assert_eq!(states(&body)[0].summary, b"newer answer");
    }

    #[test]
    fn one_row_per_ref_ordered_by_the_opening_that_survived() {
        let body = container(&[
            r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:w","ref":"r1","summary":"first"}"#,
            r#"{"ts":"t2","actor":"a:lead","action":"review","target":"a:w","ref":"r2","summary":"second"}"#,
            r#"{"ts":"t3","actor":"a:lead","action":"ask","target":"a:w","ref":"r1","summary":"reopened"}"#,
        ]);
        let rows = states(&body);
        assert_eq!(rows.len(), 2, "one row per ref");
        assert_eq!(rows[0].kind, b"review", "review opens a request too");
        assert_eq!(rows[1].kind, b"ask");
        // THE ORDER IS BY THE SURVIVING OPENING, NOT BY THE FIRST ONE. r1 was
        // asked at t1 and re-asked at t3; the row keeps the t3 opening, and its
        // POSITION follows t3 too — so r2 (t2) precedes r1 (t3) even though r1's
        // earliest ask is the oldest event in the container. Ordinary logs never
        // show this, because a ref is opened once and the ordering collapses to
        // chronological.
        assert_eq!(rows[0].id, b"r2");
        assert_eq!(rows[1].id, b"r1");
        assert_eq!(
            rows[1].summary, b"reopened",
            "the newest opening for a ref wins"
        );
    }

    #[test]
    fn a_line_without_a_ref_or_a_brace_is_not_a_request() {
        let body = container(&[
            r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:w","summary":"no ref"}"#,
            r"not json at all",
            r#" {"ts":"t2","actor":"a:lead","action":"ask","ref":"r9","summary":"leading space"}"#,
            r#"{"ts":"t3","actor":"a:lead","action":"state","ref":"working","summary":"not a request"}"#,
        ]);
        assert!(states(&body).is_empty());
    }

    #[test]
    fn an_unterminated_tail_is_glued_to_the_line_before_it_and_not_dropped() {
        // The measured `tail -r` framing, at this surface: the remainder runs
        // into the previous line, so BOTH are lost as separate records — the
        // request that was on the previous line disappears.
        let mut body = container(&[
            r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:w","ref":"r1","summary":"survives"}"#,
            r#"{"ts":"t2","actor":"a:lead","action":"ask","target":"a:w","ref":"r2","summary":"eaten"}"#,
        ]);
        body.extend_from_slice(br#"{"ts":"t3","actor":"a:lead","action":"as"#);
        let rows = states(&body);
        assert_eq!(rows.len(), 1, "r2 was consumed by the glue: {rows:?}");
        assert_eq!(rows[0].id, b"r1");
    }

    #[test]
    fn mine_and_inbox_select_opposite_sides_of_the_same_row() {
        let body = container(&[
            r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","actor_slot":"main","actor_session":"s","target_slot":"worker.0","target_session":"s","summary":"q"}"#,
        ]);
        let lead = Viewer {
            slot: "main".to_owned(),
            session: "s".to_owned(),
            display: "someone-else".to_owned(),
            session_id: String::new(),
        };
        let worker = Viewer {
            slot: "worker.0".to_owned(),
            session: "s".to_owned(),
            display: "someone-else".to_owned(),
            session_id: String::new(),
        };
        assert!(text(&table(&body, Mode::Mine, &lead, NOW)).contains("r1"));
        assert_eq!(table(&body, Mode::Inbox, &lead, NOW), header());
        assert!(text(&table(&body, Mode::Inbox, &worker, NOW)).contains("r1"));
        assert_eq!(table(&body, Mode::Mine, &worker, NOW), header());
        // The routing keys decide even though the display ref matches neither.
        assert!(text(&table(&body, Mode::All, &Viewer::default(), NOW)).contains("r1"));
    }

    #[test]
    fn the_filter_uses_the_same_identity_rule_as_closure() {
        // A CHOICE, not a ruling — see `Request::shown_to`.
        let keyless = container(&[ASK]);
        // A keyless ROW is a Display identity; a ROUTED viewer is not it, even
        // though the display names agree.
        let routed_viewer = Viewer {
            slot: "main".to_owned(),
            session: "s".to_owned(),
            display: "a:lead".to_owned(),
            session_id: String::new(),
        };
        assert_eq!(
            table(&keyless, Mode::Mine, &routed_viewer, NOW),
            header(),
            "mixed identity does not select a row either"
        );
        // A viewer with no routing keys IS a Display identity, and matches.
        let display_viewer = Viewer {
            slot: String::new(),
            session: String::new(),
            display: "a:lead".to_owned(),
            session_id: String::new(),
        };
        assert!(text(&table(&keyless, Mode::Mine, &display_viewer, NOW)).contains("r1"));
        // And the same viewer does not collect somebody else's row.
        let stranger = Viewer {
            slot: String::new(),
            session: String::new(),
            display: "a:third".to_owned(),
            session_id: String::new(),
        };
        assert_eq!(table(&keyless, Mode::Mine, &stranger, NOW), header());
    }

    #[test]
    fn a_pane_s_readings_become_a_viewer_by_the_frozen_rules() {
        use crate::tmux::ObservedViewer;
        let stamped = ObservedViewer {
            slot: Some("worker.2".to_owned()),
            session: Some("s".to_owned()),
            agent: Some("cl:w".to_owned()),
            ..ObservedViewer::default()
        };
        assert_eq!(
            Viewer::from_pane(&stamped, "s"),
            Viewer {
                slot: "worker.2".to_owned(),
                session: "s".to_owned(),
                display: "cl:w".to_owned(),
                session_id: String::new(),
            }
        );
        // Cross-session: the display ref carries the helper's @session: prefix,
        // and the routing half is the pane's own session.
        assert_eq!(
            Viewer::from_pane(&stamped, "other").display,
            "@s:cl:w".to_owned()
        );
        assert_eq!(Viewer::from_pane(&stamped, "other").session, "s".to_owned());
        // An unstamped pane, and a tampered slot, are display identities.
        for slot in [None, Some("worker.0x".to_owned()), Some("boss".to_owned())] {
            let unstamped = ObservedViewer {
                slot,
                session: Some("s".to_owned()),
                agent: Some("cl:w".to_owned()),
                ..ObservedViewer::default()
            };
            let viewer = Viewer::from_pane(&unstamped, "s");
            assert!(viewer.is_known());
            assert_eq!((viewer.slot.as_str(), viewer.session.as_str()), ("", ""));
            assert_eq!(viewer.display, "cl:w");
        }
        // No agent is no identity, whatever else was read.
        let anonymous = ObservedViewer {
            slot: Some("main".to_owned()),
            session: Some("s".to_owned()),
            agent: None,
            ..ObservedViewer::default()
        };
        assert!(!Viewer::from_pane(&anonymous, "s").is_known());
        assert_eq!(Viewer::from_pane(&anonymous, "s"), Viewer::default());
        // No session is no identity: a real pane always has one, and reading
        // its absence as "own session" would drop the cross-session prefix.
        let sessionless = ObservedViewer {
            slot: Some("main".to_owned()),
            session: None,
            agent: Some("cl:lead".to_owned()),
            ..ObservedViewer::default()
        };
        assert_eq!(Viewer::from_pane(&sessionless, "s"), Viewer::default());
        assert!(!Viewer::from_pane(&sessionless, "s").is_known());
    }

    #[test]
    fn a_slot_is_the_closed_grammar_and_nothing_near_it() {
        for good in ["main", "worker.0", "worker.12", "spawned.3"] {
            assert!(is_slot(good), "{good}");
        }
        for bad in [
            "",
            "Main",
            "worker",
            "worker.",
            "worker.0x",
            "spawned.-1",
            "main2",
            " main",
        ] {
            assert!(!is_slot(bad), "{bad}");
        }
    }

    #[test]
    fn the_summary_never_carries_a_newline_into_the_row() {
        let body = container(&[
            r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:w","ref":"r1","summary":"one\ntwo"}"#,
        ]);
        let rendered = table(&body, Mode::All, &Viewer::default(), NOW);
        assert_eq!(
            text(&rendered).lines().count(),
            2,
            "header plus exactly one row: {}",
            text(&rendered)
        );
        assert!(text(&rendered).contains("one two"));
    }

    #[test]
    fn a_byte_summary_no_utf8_reading_takes_is_cut_raw_and_kept_whole() {
        use super::clip_summary;
        let invalid = vec![0xff; 200];
        let clipped = clip_summary(&invalid);
        assert_eq!(&clipped[..160], [0xff; 160].as_slice());
        assert!(clipped.ends_with("…".as_bytes()));
        let short = vec![0xff; 10];
        assert_eq!(clip_summary(&short), short);
    }

    #[test]
    fn an_over_long_field_overflows_its_column_instead_of_truncating() {
        let body = container(&[
            r#"{"ts":"t1","actor":"a:lead","action":"review","target":"a:w","ref":"review-20260820T161305Z-dc302d09","summary":"s"}"#,
        ]);
        assert!(
            text(&table(&body, Mode::All, &Viewer::default(), NOW))
                .contains("review-20260820T161305Z-dc302d09 -    a:lead"),
            "one space after an over-wide id, as the A6 capture shows"
        );
    }

    #[test]
    fn mode_tokens_are_exactly_the_three() {
        assert_eq!(Mode::parse(None), Some(Mode::Mine));
        assert_eq!(Mode::parse(Some("mine")), Some(Mode::Mine));
        assert_eq!(Mode::parse(Some("inbox")), Some(Mode::Inbox));
        assert_eq!(Mode::parse(Some("all")), Some(Mode::All));
        for token in ["", "MINE", "al", "alll", "--json", "-a"] {
            assert_eq!(Mode::parse(Some(token)), None, "{token}");
        }
        assert!(Mode::Mine.needs_identity());
        assert!(Mode::Inbox.needs_identity());
        assert!(!Mode::All.needs_identity());
    }

    #[test]
    fn every_status_has_its_own_token() {
        assert_eq!(Status::Pending.token(), "pending");
        assert_eq!(Status::Replied.token(), "replied");
        assert_eq!(Status::Cancelled.token(), "cancelled");
        assert_eq!(Status::Retired.token(), "retired");
    }

    #[test]
    fn the_opening_fields_the_sensor_carries_are_all_read() {
        // The sensor's row is wider than the table.
        let body = container(&[
            r#"{"ts":"2026-08-20T16:12:55Z","actor":"a:lead","action":"ask","target":"a:w","ref":"r1","body_file":"/m/r1.ask.txt","actor_slot":"main","target_slot":"worker.0","actor_session":"s","target_session":"s","summary":"q"}"#,
        ]);
        let row = &states(&body)[0];
        assert_eq!(row.at, b"2026-08-20T16:12:55Z");
        assert_eq!(row.body_file, b"/m/r1.ask.txt");
        assert_eq!(row.from_slot, Key::Value(b"main".to_vec()));
        assert_eq!(row.to_slot, Key::Value(b"worker.0".to_vec()));
        assert_eq!(row.from_session, Key::Value(b"s".to_vec()));
        assert_eq!(row.to_session, Key::Value(b"s".to_vec()));
        assert!(
            row.recorded_target().is_none(),
            "old openings carry no triple"
        );
        let with_triple = container(&[concat!(
            r#"{"ts":"2026-08-20T16:12:55Z","actor":"a:lead","action":"ask","target":"a:w","ref":"r3","#,
            r#""actor_slot":"main","target_slot":"worker.0","actor_session":"s","target_session":"s","#,
            r#""target_server":"/tmp/ae","target_pane":"%9","target_session_uuid":"1b4e28ba-2fa1-11d2-883f-0016d3cc4321","summary":"q"}"#,
        )]);
        let recorded = states(&with_triple)[0]
            .recorded_target()
            .expect("the opening triple is exact");
        assert_eq!(recorded.server, "/tmp/ae");
        assert_eq!(recorded.pane, "%9");
        assert_eq!(
            recorded.session_uuid,
            "1b4e28ba-2fa1-11d2-883f-0016d3cc4321"
        );
        assert!(
            !crate::tracked::caller_matches_recorded_target(
                &crate::tracked::IdentityTriple {
                    server: "/tmp/other".to_owned(),
                    pane: "%9".to_owned(),
                    session_uuid: recorded.session_uuid.clone(),
                },
                &recorded
            ),
            "an uncorrelated caller cannot match the recorded target"
        );
        // And the three states are told apart on a published row, which is the
        // whole reason these are Keys and not bytes.
        let mixed = container(&[
            r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:w","ref":"r2","actor_slot":"","summary":"q"}"#,
        ]);
        let row = &states(&mixed)[0];
        assert_eq!(row.from_slot, Key::Empty, "present and empty");
        assert_eq!(row.from_session, Key::Absent, "not in the record at all");
        assert_eq!(row.from_slot.value(), Some(b"".as_slice()));
        assert_eq!(row.from_session.value(), None);
    }

    #[test]
    fn a_fact_scraped_from_an_unparsed_opening_is_never_authoritative() {
        let uuid = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";
        // Invalid JSON that still carries every member the old byte-scrape
        // would have read, so only the parse can refuse it.
        let invalid = format!(
            r#"{{"ts":"2026-08-20T16:12:55Z","actor":"a:lead","action":"ask","target":"a:w","ref":"bad","target_server":"/tmp/aut","target_pane":"%9","target_session_uuid":"{uuid}","summary":"q""#
        );
        // A KNOWN key named twice: the record does not say one thing.
        let duplicate = format!(
            r#"{{"ts":"2026-08-20T16:12:55Z","actor":"a:lead","action":"ask","target":"a:w","ref":"dup","target_server":"/tmp/aut","target_server":"/tmp/other","target_pane":"%9","target_session_uuid":"{uuid}","summary":"q"}}"#
        );
        let hostile = container(&[invalid.as_str(), duplicate.as_str()]);
        let rows = states(&hostile);
        let bad = rows
            .iter()
            .find(|row| row.id.as_slice() == b"bad")
            .expect("an invalid opening is still scanned");
        assert!(
            bad.recorded_target().is_none(),
            "a fact scraped from an unparsed line is not authoritative"
        );
        let dup = rows
            .iter()
            .find(|row| row.id.as_slice() == b"dup")
            .expect("a duplicate-known-key opening is still scanned");
        assert!(
            dup.recorded_target().is_none(),
            "a duplicate-known-key record is not authoritative either"
        );
        // The SAME members on a valid line DO expose the triple, so the pin is
        // parse validity and not the members being absent.
        let valid = format!(
            r#"{{"ts":"2026-08-20T16:12:55Z","actor":"a:lead","action":"ask","target":"a:w","ref":"ok","target_server":"/tmp/aut","target_pane":"%9","target_session_uuid":"{uuid}","summary":"q"}}"#
        );
        let recorded = states(&container(&[valid.as_str()]))[0]
            .recorded_target()
            .expect("a parsed opening exposes its triple");
        assert_eq!(recorded.server, "/tmp/aut");
        assert_eq!(recorded.pane, "%9");
        assert_eq!(recorded.session_uuid, uuid);
    }

    /// `ae compact`'s R13 actor as `tracked::run` writes it from a pane: the
    /// reserved actor, the pane's session, and NO actor slot.
    const SEATS_ASK: &str = r#"{"ts":"t1","actor":"ae:seats:u1","action":"ask","target":"a:lead","ref":"r1","actor_session":"s","target_slot":"main","target_session":"s","summary":"checkpoint"}"#;
    /// The same shape names the `ae reboot` handover actor.
    const REBOOT_ASK: &str = r#"{"ts":"t1","actor":"ae:reboot:u1","action":"ask","target":"a:lead","ref":"r1","actor_session":"s","target_slot":"main","target_session":"s","summary":"handover"}"#;

    /// The seat's `reply` as the helper writes it for a slotless asker: the
    /// asker's own session rides as `target_session`, the TARGET is the ae
    /// display, and the actor is the seat's routing key.
    fn seat_reply(slot: &str, target: &str) -> String {
        format!(
            r#"{{"ts":"t2","actor":"a:lead","action":"reply","target":"{target}","ref":"r1","actor_slot":"{slot}","actor_session":"s","target_session":"s","summary":"the answer"}}"#
        )
    }

    /// **RULED (operational lead, 2026-09-17)** — an external slotless asker
    /// closes on its target's reply to the asker's DISPLAY: the live
    /// `ae:seats:`/`ae:reboot:` writers and the legacy `ae:compact:` opener.
    #[test]
    fn an_external_slotless_asker_reads_replied_on_its_own_target_s_reply() {
        for (opening, actor) in [
            (SEATS_ASK, "ae:seats:u1"),
            (REBOOT_ASK, "ae:reboot:u1"),
            (HALFKEY_ASK, "ae:compact:u1"),
        ] {
            let rows = states(&container(&[opening, &seat_reply("main", actor)]));
            assert_eq!(rows[0].status, Status::Replied, "{actor}");
            assert_eq!(rows[0].summary, b"the answer", "{actor}");
        }
    }

    /// The ruled arm loosens NOTHING else: the actor end stays the strict
    /// mirror's, and the target display is byte-exact.
    #[test]
    fn the_external_asker_arm_keeps_the_actor_end_strict_and_the_display_exact() {
        // Another slot's reply never reaches the arm.
        assert_eq!(
            states(&container(&[
                SEATS_ASK,
                &seat_reply("worker.0", "ae:seats:u1")
            ]))[0]
                .status,
            Status::Pending,
            "the actor end is unchanged"
        );
        // A reply naming another display never closes it.
        assert_eq!(
            states(&container(&[SEATS_ASK, &seat_reply("main", "ae:seats:u2")]))[0].status,
            Status::Pending,
            "another target display is another asker"
        );
    }

    /// **DROP THE `is_external` GUARD AND THIS PIN FLIPS**: an ordinary
    /// unassociated display still closes nothing.
    #[test]
    fn an_ordinary_unassociated_asker_still_closes_nothing_by_display() {
        let ordinary_ask = r#"{"ts":"t1","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1","actor_session":"s","target_slot":"worker.0","target_session":"s","summary":"q"}"#;
        let rows = states(&container(&[
            ordinary_ask,
            &seat_reply("worker.0", "a:lead"),
        ]));
        assert_eq!(rows[0].status, Status::Pending, "{:?}", rows[0]);
    }

    /// `identity_of` doc + the `sc_518` rule: an id with no slot and no session is
    /// half a routing key — it names nobody, and never becomes its display.
    #[test]
    fn an_id_without_slot_or_session_names_nobody_not_its_display() {
        let id = "11111111-2222-3333-4444-555555555555";
        let ask = |ids: &str| {
            format!(
                r#"{{"ts":"2026-10-10T12:00:00Z","actor":"a:lead","action":"ask","target":"a:worker","ref":"r1"{ids},"summary":"q"}}"#
            )
        };
        let viewer = Viewer {
            display: "a:lead".to_owned(),
            ..Viewer::default()
        };
        let keyless = states(&container(&[&ask("")]));
        assert!(
            keyless[0].shown_to(Mode::Mine, &viewer),
            "control: a keyless display row"
        );
        let half = states(&container(&[&ask(&format!(
            r#","actor_session_id":"{id}""#
        ))]));
        assert_eq!(
            half[0].from_session_id,
            Key::Value(id.as_bytes().to_vec()),
            "read"
        );
        assert!(
            !half[0].shown_to(Mode::Mine, &viewer),
            "half a key is not a:lead"
        );
    }

    /// Frozen #218 2a addendum: each non-`Live` arm of [`Request::lifetime_in`] and the mutant it kills.
    mod lifetime_tests {
        use crate::events::SessionKey;
        use crate::requests::{Lifetime, Status, states_in};

        const OPEN: &str = r#"{"ts":"2026-10-24T10:00:00Z","actor":"lead","action":"ask","target":"w","ref":"r1","actor_slot":"main","actor_session":"s","target_slot":"spawned.0","target_session":"s","summary":"q"}"#;

        /// The listed row's status, and how `lifetime_in` judges it against `ledger`.
        fn judged(opening: &str, ledger: &str) -> (Status, &'static str) {
            let key = SessionKey::named("s");
            let rows = states_in(format!("{opening}\n").as_bytes(), key);
            let row = rows.first().expect("fixture: one listed request");
            let judged = match row.lifetime_in(format!("{ledger}\n").as_bytes(), key) {
                Lifetime::Live => "live",
                Lifetime::Retired(end) => end,
                Lifetime::Unproven => "unproven",
            };
            (row.status, judged)
        }

        #[test]
        fn only_the_same_strict_opening_is_ever_judged_live() {
            assert_eq!(judged(OPEN, OPEN), (Status::Pending, "live"), "control");
            // Kills `else { return Lifetime::Live }` on the opening lookup.
            let other = OPEN.replace("\"r1\"", "\"r2\"");
            assert_eq!(judged(OPEN, &other).1, "unproven", "other ref trusted");
            // Each kills deleting its own operand of the four-fact comparison.
            for (fact, from, to) in [
                ("kind", "\"ask\"", "\"review\""),
                ("ts", "10:00:00Z", "10:00:01Z"),
                ("actor", "\"main\"", "\"spawned.1\""),
                ("target", "\"spawned.0\"", "\"spawned.1\""),
            ] {
                let copy = OPEN.replace(from, to);
                assert_ne!(copy, OPEN, "fixture: {fact} unchanged");
                assert_eq!(judged(OPEN, &copy).1, "unproven", "{fact} mismatch trusted");
            }
            // Lead ruling I1: an opening that is not a strict event is listed but never trusted.
            let loose = OPEN.replace("2026-10-24T10:00:00Z", "2026-10-24 10:00:00");
            assert_eq!(judged(&loose, &loose), (Status::Pending, "unproven"));
        }
    }
    #[test]
    fn a_bound_opening_is_unique_pending_in_both_ledgers_and_repairs_only_its_own_close() {
        let opening = concat!(
            r#"{"ts":"2026-10-24T00:00:00Z","actor":"boss","action":"ask","ref":"q","target":"wkr","summary":"why","actor_slot":"main","actor_session":"role","actor_session_id":"11111111-1111-4111-8111-111111111111","actor_launch_id":"r1","target_slot":"main","target_session":"work","target_session_id":"22222222-2222-4222-8222-222222222222","target_launch_id":"w1"}"#,
            "\n"
        );
        let close = br#"{"ts":"2026-10-24T00:00:01Z","actor":"wkr","action":"reply","ref":"q","target":"boss","actor_slot":"main","actor_session":"work","actor_session_id":"22222222-2222-4222-8222-222222222222","target_slot":"main","target_session":"role","target_session_id":"11111111-1111-4111-8111-111111111111"}"#;
        let accepted = String::from_utf8_lossy(close).replace("reply", "accept");
        let cancelled = String::from_utf8_lossy(close)
            .replace("reply", "cancel")
            .replace("wkr", "TEMP")
            .replace("boss", "wkr")
            .replace("TEMP", "boss")
            .replace("work", "TEMP")
            .replace("role", "work")
            .replace("TEMP", "role")
            .replace("22222222-2222-4222-8222-222222222222", "TEMP")
            .replace(
                "11111111-1111-4111-8111-111111111111",
                "22222222-2222-4222-8222-222222222222",
            )
            .replace("TEMP", "11111111-1111-4111-8111-111111111111");
        let retired = r#"{"ts":"2026-10-24T00:00:01Z","actor":"ae","action":"retire","target":"wkr","target_slot":"main","target_session":"work","target_session_id":"22222222-2222-4222-8222-222222222222"}"#;
        let good = opening.as_bytes();
        assert!(super::bound_opening([good, good], "q", None).is_ok());
        for side in 0..2 {
            for (label, bad) in [
                ("missing", String::new()),
                ("duplicate", opening.repeat(2)),
                (
                    "closed",
                    format!("{opening}{}\n", String::from_utf8_lossy(close)),
                ),
                ("cancelled", format!("{opening}{cancelled}\n")),
                ("retired", format!("{opening}{retired}\n")),
                ("payload", opening.replace("why", "other")),
                (
                    "unbound",
                    opening.replace(",\"actor_launch_id\":\"r1\"", ""),
                ),
            ] {
                // A retirement closes only its containing participant's seat.
                if label == "retired" && side == 0 {
                    continue;
                }
                let mut pair = [good, good];
                pair[side] = bad.as_bytes();
                assert!(
                    super::bound_opening(pair, "q", None).is_err(),
                    "{label} side{side}"
                );
            }
        }
        let accepted_log = format!("{opening}{accepted}\n");
        assert!(super::bound_opening([good, accepted_log.as_bytes()], "q", None).is_ok());
        for original in [close, cancelled.as_bytes()] {
            let closed = format!("{opening}{}\n", String::from_utf8_lossy(original));
            let pair = [closed.as_bytes(), good];
            assert!(
                super::bound_opening(pair, "q", Some(original)).is_ok(),
                "exact repair"
            );
            assert!(
                super::bound_opening(pair, "q", Some(b"other")).is_err(),
                "foreign repair"
            );
        }
    }
}
