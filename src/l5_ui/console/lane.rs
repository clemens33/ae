//! The console lane: what a session's lead pair said to, and needs from, the
//! human, folded from facts other owners already parsed.
//!
//! PURE — no clock, no I/O, no tmux. The journal arrives as parsed
//! [`Event`]s, the transcripts as [`board::Observation`] rows (already past the
//! board's one ae-turn filter, so a marked or harness-wrapped turn never
//! reaches here as a row). Bodies stay RAW: the view routes every field
//! through the board's terminal renderer, the one place a control byte is made
//! inert.

use std::collections::BTreeMap;

use crate::board::{self, Role};
use crate::config::RelayReplies;
use crate::events::{Event, RoutingMember};
use crate::session::chatasks::admission;
pub use crate::session::chatasks::open_asks;
use crate::watchdog::{self, HUMAN_BRIDGE_ACTORS, WATCHDOG_ACTOR};
use crate::{reply, reseat, send, tracked};

/// The asker's withdrawal of its own request.
pub(super) const CANCEL: &str = crate::session::CANCEL;

/// One seat of the session's lead pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seat {
    /// `main` / `worker.0`.
    pub slot: String,
    /// The seat's name.
    pub name: String,
    /// `profile.<slot>` as the roster records it now.
    pub profile: Option<String>,
}

/// What one lane item is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A human turn from a seat's transcript; `generation` > 0 is a predecessor.
    Pane { seat: String, generation: u8 },
    /// A model reply from a seat's transcript: with `--all` every one, else
    /// only an answer to a line the human typed in that seat's pane.
    Assistant { seat: String, generation: u8 },
    /// A chat-bridge message, from the journal, to whichever seat it names.
    Inbound { from: String, to: String },
    /// A reply to a chat-bridge message, from any replier: the journal keeps
    /// only a 600-character summary of its body.
    Reply { from: String, to: String },
    /// A `say` line: a lead-pair seat's name, or `ae` for ae's own notice.
    Said { who: String },
    /// A seat's CURRENT `waiting-user` declaration.
    Card { seat: String },
    /// A `waiting-user` declaration that no longer stands, whole and at its own
    /// journal position. It claims no answer and needs no one: the journal
    /// records no selection, so it says only that the declaration is closed.
    PastCard { seat: String },
    /// The watchdog's standing `human-prompt` verdict on a seat.
    NeedsYou { seat: String },
    /// The console's message `id`, whose busy steer stopped between its marker
    /// and its receipt: it may have been typed, so it is only shown, never
    /// offered or sent again. It stands until it is closed.
    Paused { id: String },
    /// The human's console ask `id` to `to`; `uncertain` when its submit was
    /// not confirmed. `gap` is why the row shows its journal summary instead of
    /// the stored whole text; `None` for the whole. `via` is where a relayed
    /// ask came from, resolved at this read; `None` for an ordinary ask.
    Asked {
        to: String,
        id: String,
        uncertain: bool,
        gap: Option<String>,
        via: Option<Via>,
    },
    /// A console ask ae gave up delivering.
    NotDelivered { to: String, id: String },
    /// The human closed console request `id`.
    Closed { id: String },
    /// An ADMITTED reply to console request `id`, named by the seat the ask
    /// reached: `follow_up` 0 is the answer, n the nth reply after it; `late`
    /// when the request was closed first; `gap` names why the body shown is the
    /// summary, not the stored whole; `speaker` is the seat's profile now when a
    /// reseat moved it after the ask.
    Answer {
        seat: String,
        id: String,
        follow_up: usize,
        late: bool,
        gap: Option<String>,
        speaker: Option<String>,
    },
    /// A reply to console request `id` that is NOT admitted as its answer.
    Unadmitted {
        from: String,
        id: String,
        why: String,
    },
    /// The seat console request `id` reached accepted it: the work is taken
    /// on and the answer still owed. Named by that seat, as [`Kind::Answer`] is.
    Accepted { seat: String, id: String },
    /// One session-level event of the fleet — a session was created, resumed,
    /// stopped, ended or renamed — in an orchestrator's chat only. Header
    /// only: `words` is the whole line after the time, and `id` the feed row's
    /// unique `ref`, which names this occurrence across re-reads and trims.
    Fleet { id: String, words: String },
}

impl Kind {
    /// Whether this is something an agent wrote whose whole text the lane
    /// holds, a decision card's parts included: what a surface may read as
    /// Markdown. A journal summary, a human's line and ae's own notice are
    /// not.
    pub(crate) fn agent_prose(&self) -> bool {
        match self {
            Self::Assistant { .. }
            | Self::Answer { gap: None, .. }
            | Self::Card { .. }
            | Self::PastCard { .. } => true,
            Self::Said { who } => who != "ae",
            _ => false,
        }
    }
}

/// Where a console ask's `relay_origin` points, as one read resolved it: audit
/// only, never authority, and never the origin's UUID itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Via {
    /// A relay of this core's own frame, the dispatcher's words rather than the
    /// human's: its row wears the dispatcher's name over what the origin
    /// resolved to.
    Dispatcher(Box<Via>),
    /// The one session whose meta `session_id` is the origin, by its name now.
    Named(String),
    /// A canonical origin that no single session records now.
    Unavailable,
    /// An origin that is not a canonical session id.
    Unreadable,
}

impl Via {
    /// What `origin` reads as with no session map at hand: its grammar alone.
    #[must_use]
    pub fn of_grammar(origin: &str) -> Self {
        if crate::events::is_session_id(origin) {
            Self::Unavailable
        } else {
            Self::Unreadable
        }
    }

    /// The words a row wears for it.
    #[must_use]
    pub fn badge(&self) -> String {
        match self {
            Self::Dispatcher(origin) => origin.badge(),
            Self::Named(name) => format!("via orchestrator {name}"),
            Self::Unavailable => "via orchestrator (name unavailable)".to_owned(),
            Self::Unreadable => "via orchestrator (origin unreadable)".to_owned(),
        }
    }
}

/// What the console could read of an admitted answer's stored body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// The whole body, as the seat wrote it.
    Whole(String),
    /// The record names no body file: an older core wrote it.
    OldCore,
    /// The named file is not there.
    Missing,
    /// Refused, and why: a name or node the console will not read.
    Refused(String),
    /// Over [`reply::CONSOLE_BODY_CAP`].
    Oversized,
    /// Not UTF-8.
    NotUtf8,
}

/// Why an ask shows its summary when its stored message is over the cap.
pub(crate) const ASK_OVER_GAP: &str = "full text not shown: stored message over 64 KiB";

/// Why a row of a record an older core wrote shows its summary.
pub(crate) const OLD_CORE_GAP: &str = "body missing (old core)";

/// Why a row shows its summary instead of `body`; `None` for the whole.
pub(crate) fn body_gap(body: &Body) -> Option<String> {
    Some(match body {
        Body::Whole(_) => return None,
        Body::OldCore => OLD_CORE_GAP.to_owned(),
        Body::Missing => "body missing".to_owned(),
        Body::Refused(why) => format!("body refused: {why}"),
        Body::Oversized => format!("body over {} bytes", reply::CONSOLE_BODY_CAP),
        Body::NotUtf8 => "body not UTF-8".to_owned(),
    })
}

/// Take the stored whole body of the record `what` names into `text`, or say in
/// `gaps` why its summary stays; the gap is the reason, `None` for the whole.
/// `over` words a body over the cap where the row has its own.
fn adopt(
    read: Body,
    text: &mut String,
    what: &str,
    gaps: &mut Vec<String>,
    over: Option<&str>,
) -> Option<String> {
    let gap = match (&read, over) {
        (Body::Oversized, Some(words)) => Some(words.to_owned()),
        _ => body_gap(&read),
    };
    if let Body::Whole(whole) = read {
        *text = whole;
    }
    if let Some(gap) = &gap {
        gaps.push(format!(
            "{what} — {gap}; its 600-character summary is shown"
        ));
    }
    gap
}

/// One lane row: epoch micros (a journal record's second widened), what it
/// is, and its raw body.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Item {
    pub micros: i64,
    pub kind: Kind,
    pub body: String,
    /// The journal position of a console or bridge record or the first declaration
    /// of a standing question, independent of the displayed timestamp.
    pub record: Option<usize>,
}

/// The lane: rows oldest first, and one `<actor> — <reason>` per gap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lane {
    pub items: Vec<Item>,
    pub coverage: Vec<String>,
}

impl Item {
    /// Only the console thread carries its own order for answer routing.
    pub(crate) fn in_thread(&self) -> bool {
        self.record.is_some() && !matches!(self.kind, Kind::Card { .. } | Kind::Inbound { .. })
    }
}

/// The fleet feed's lines as lane items, oldest first.
#[must_use]
pub fn fleet_items(rows: &[crate::fleetfeed::Row]) -> Vec<Item> {
    rows.iter()
        .map(|row| Item {
            micros: row.ts.epoch().saturating_mul(1_000_000),
            kind: Kind::Fleet {
                id: row.id.clone(),
                words: row.words(),
            },
            body: String::new(),
            record: None,
        })
        .collect()
}

impl Lane {
    /// Like the attention reader, count prompts from the launch second on.
    /// A declaration can still need an answer across a resume.
    pub(super) fn keep_current_prompts(&mut self, meta: Option<&crate::meta::Meta>) {
        let Some(meta) = meta else { return };
        if let Some(start) = meta.started_epoch().or_else(|| meta.latest_launch_epoch()) {
            let boundary = start.saturating_mul(1_000_000);
            self.items.retain(|item| {
                !matches!(item.kind, Kind::NeedsYou { .. }) || item.micros >= boundary
            });
        }
    }

    /// This lane with the fleet feed's lines among its rows, each before the
    /// first row that is later than it, and the feed's own gaps in its
    /// coverage. The rows already here keep their order, the console's own
    /// thread included.
    #[must_use]
    pub fn with_fleet(mut self, items: Vec<Item>, skipped: usize, unreadable: bool) -> Self {
        let mut fleet = items.into_iter().peekable();
        let mut merged = Vec::with_capacity(self.items.len() + fleet.len());
        for item in std::mem::take(&mut self.items) {
            merged.extend(std::iter::from_fn(|| {
                fleet.next_if(|line| line.micros < item.micros)
            }));
            merged.push(item);
        }
        merged.extend(fleet);
        self.items = merged;
        if unreadable {
            self.coverage.push("fleet — feed unreadable".to_owned());
        } else if skipped > 0 {
            let plural = if skipped == 1 { "" } else { "s" };
            self.coverage
                .push(format!("fleet — {skipped} unreadable line{plural} skipped"));
        }
        self
    }
}

/// The row of the interrupted steer whose marker is `marker`, typed toward
/// `seat`: the words a waiting row pauses in, then `said`, the start of its
/// text, when that could be read.
pub(super) fn paused_item(marker: &Event, seat: &str, said: &str) -> Item {
    let id = marker.reference.clone().unwrap_or_default();
    let mut body = format!(
        "paused: the message may have landed in {seat}'s running turn (steered), so it is not resent — check {seat}; /close {id}"
    );
    if !said.is_empty() {
        body.push('\n');
        body.push_str(said);
    }
    item(Kind::Paused { id }, micros(marker), &body)
}

fn item(kind: Kind, micros: i64, body: &str) -> Item {
    Item {
        micros,
        kind,
        body: body.to_owned(),
        record: None,
    }
}

/// A journal record's time in micros: its stamp has second precision.
fn micros(event: &Event) -> i64 {
    event.ts.epoch().saturating_mul(1_000_000)
}

fn bridge(name: &str) -> bool {
    HUMAN_BRIDGE_ACTORS
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// Whose chat a lane is, for the two journal shapes only an orchestrator's own
/// chat holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chat {
    /// An ordinary session's: every journal row is drawn as it is written.
    Ordinary,
    /// An orchestrator's: a seat's own `say` row, written with its slot and no
    /// session key ([`says_as`]), is that seat's; and the raw relay answer echo
    /// is drawn only under [`RelayReplies::Shown`].
    Orchestrator(RelayReplies),
}

/// Fold one session's lead-pair facts into the lane, as an ordinary chat
/// ([`Chat::Ordinary`]); an orchestrator's chat goes through [`fold_via`].
///
/// The journal half is the human-facing record: a chat-bridge thread in FULL
/// (whichever seat it names), `say` lines from the lead pair and ae's own
/// notices, and a worker's `say` only COUNTED — never shown, never silent.
/// Cards and prompts belong to the lead pair alone.
/// A prompt shows only while its verdict stands; a declaration shows as the
/// standing card while it stands, and after it as a past card at its own
/// journal position.
#[must_use]
pub fn fold(
    session: &str,
    seats: &[Seat],
    events: &[Event],
    observation: &board::Observation,
    skipped: usize,
    body: &dyn Fn(&Event) -> Body,
) -> Lane {
    fold_via(
        session,
        seats,
        events,
        observation,
        skipped,
        body,
        &Via::of_grammar,
        Chat::Ordinary,
    )
}

/// The one coverage row that names the raw relay answer echoes a lane hid. It
/// carries no count: a followed chat prints a coverage row once, so a row that
/// changed with every echo would print again with every echo.
pub(crate) const RELAY_HIDDEN: &str =
    "relay — answer echoes hidden (relay --status <id>, or relay_replies = on)";

/// [`fold`], with each relayed ask's origin resolved by `via`, for the chat `chat`.
/// An orchestrator's chat hides the raw relay answer echo unless its setting is
/// [`RelayReplies::Shown`], and counts the hidden ones in one stable coverage row.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the lane's facts and the two readers a view supplies, plus the one switch"
)]
pub fn fold_via(
    session: &str,
    seats: &[Seat],
    events: &[Event],
    observation: &board::Observation,
    skipped: usize,
    body: &dyn Fn(&Event) -> Body,
    via: &dyn Fn(&str) -> Via,
    chat: Chat,
) -> Lane {
    let (mut items, other_say, echoes) = journal_items(session, seats, events, chat);
    items.extend(standing_items(session, seats, events));
    let mut body_gaps = Vec::new();
    let console = console_items(session, seats, events, body, via, &mut body_gaps);
    let prefix = format!("{session}:");
    for row in &observation.rows {
        let name = row.actor.strip_prefix(&prefix);
        let Some(seat) = name.filter(|name| seats.iter().any(|seat| seat.name == *name)) else {
            continue;
        };
        let (seat, generation) = (seat.to_owned(), row.generation);
        let kind = match row.role {
            Role::Human => Kind::Pane { seat, generation },
            Role::Assistant => Kind::Assistant { seat, generation },
            // Neither reaches a caller: the central filter consumes both.
            Role::Boundary | Role::Dispatch => continue,
        };
        items.push(item(kind, row.ts, &row.body));
    }
    items.sort_by_key(|item| item.micros);
    // The console's own thread keeps journal order, whatever its stamps say.
    let mut rest = std::mem::take(&mut items).into_iter().peekable();
    for row in console {
        items.extend(std::iter::from_fn(|| {
            rest.next_if(|item| item.micros <= row.micros)
        }));
        items.push(row);
    }
    items.extend(rest);
    let mut coverage: Vec<String> = observation
        .coverage
        .iter()
        .map(|gap| format!("{} — {}", gap.actor, gap.reason))
        .collect();
    for (who, count, noun, tail) in [
        ("journal", skipped, "unreadable line", "skipped"),
        ("say", other_say, "line", "from other seats not shown"),
    ] {
        let plural = if count == 1 { "" } else { "s" };
        if count > 0 {
            coverage.push(format!("{who} — {count} {noun}{plural} {tail}"));
        }
    }
    if echoes > 0 {
        coverage.push(RELAY_HIDDEN.to_owned());
    }
    coverage.extend(body_gaps);
    Lane { items, coverage }
}

/// What one journal record is to the console's thread, by its kind alone.
/// The first test that holds decides, in this order, so a retire or a moved
/// reseat is that whoever wrote it, and the console's own actor draws only
/// what it wrote itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Record {
    /// A retire: it may end the asks its seat held.
    Retire,
    /// A reseat that moved a seat to another profile.
    Reseat,
    /// The console's own ask.
    Ask,
    /// The console gave up delivering an ask.
    Abandoned,
    /// The console withdrew an ask.
    Cancel,
    /// A seat took on a console ask.
    Accept,
    /// A reply addressed to the console.
    Reply,
    /// Nothing the console's thread tracks or draws.
    Other,
}

impl Record {
    fn of(event: &Event) -> Self {
        let action = event.action.as_str();
        if action == "retire" {
            return Self::Retire;
        }
        if action == reseat::RESEAT_ACTION
            && event.summary.as_deref().is_some_and(reseat::moved_seat)
        {
            return Self::Reseat;
        }
        if event.actor == tracked::CONSOLE_SINK {
            return match action {
                ask if ask == tracked::Kind::Ask.action() => Self::Ask,
                tracked::ABANDONED_ACTION => Self::Abandoned,
                CANCEL => Self::Cancel,
                _ => Self::Other,
            };
        }
        if event.target.as_deref() != Some(tracked::CONSOLE_SINK) {
            return Self::Other;
        }
        match action {
            crate::session::ACCEPT => Self::Accept,
            reply::ACTION => Self::Reply,
            _ => Self::Other,
        }
    }
}

/// What the fold knows of one console request so far.
struct Thread<'a> {
    ask: &'a Event,
    /// A console cancel came before now.
    closed: bool,
    /// How many admitted replies came before now.
    replies: usize,
    /// A reseat moved the asked seat after the ask.
    moved: bool,
    /// Whether an acceptance may still draw its one row.
    acceptance: AcceptRow,
}

/// What an admitted reply is in its thread, counted by position.
#[derive(Debug, PartialEq, Eq)]
struct Reached {
    /// The seat the ask reached.
    seat: String,
    /// 0 for the answer, n the nth admitted reply after it.
    follow_up: usize,
    /// The ask was closed before the reply.
    late: bool,
    /// The profile the seat records now, when a reseat moved it.
    speaker: Option<String>,
}

/// What a reply to the console is in the thread of its request, when the
/// journal has one: why it is no answer, or its place in the thread.
fn reached(
    thread: Option<&mut Thread<'_>>,
    reply: &Event,
    seats: &[Seat],
) -> Result<Reached, String> {
    match thread {
        None => Err("no chat ask with this id in the journal".to_owned()),
        Some(thread) => thread.replied(reply, seats),
    }
}

/// What an acceptance of one console ask may still draw.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AcceptRow {
    /// Nothing has drawn or barred it yet.
    Due,
    /// Its one row is drawn.
    Drawn,
    /// A retire closed the ask first.
    Retired,
}

impl<'a> Thread<'a> {
    /// The thread an ask opens: nothing has happened to it yet.
    const fn opened(ask: &'a Event) -> Self {
        Self {
            ask,
            closed: false,
            replies: 0,
            moved: false,
            acceptance: AcceptRow::Due,
        }
    }

    /// The row `accept` draws in this thread, if any: from the seat the ask
    /// reached, before any answer, close or retire, and only the first.
    fn accepted(&mut self, accept: &Event, id: String) -> Option<Kind> {
        let ended = self.closed || self.replies > 0;
        if ended || self.acceptance != AcceptRow::Due || admission(self.ask, accept).is_err() {
            return None;
        }
        self.acceptance = AcceptRow::Drawn;
        let seat = self.ask.target.clone().unwrap_or_default();
        Some(Kind::Accepted { seat, id })
    }

    /// A retire in `session` that closes this ask bars its acceptance row.
    fn retire(&mut self, retire: &Event, session: &str) {
        let key = crate::events::SessionKey::named(session);
        if crate::session::retired(self.ask, retire, key) {
            self.acceptance = AcceptRow::Retired;
        }
    }

    /// `reply` as this ask's answer or a follow-up: why it is neither, or what
    /// it is by position. Only an admitted reply takes a place in the count.
    fn replied(&mut self, reply: &Event, seats: &[Seat]) -> Result<Reached, String> {
        admission(self.ask, reply)?;
        let (late, follow_up) = (self.closed, self.replies);
        self.replies += 1;
        Ok(Reached {
            seat: self.ask.target.clone().unwrap_or_default(),
            follow_up,
            late,
            speaker: self.speaker(seats),
        })
    }

    /// A reseat that moved a seat: when it is the slot this ask reached, every
    /// reply after it is labelled. A slot neither side names matches nothing.
    fn moved_by(&mut self, reseat: &Event) {
        let (moved, asked) = (reseat.target_slot.value(), self.ask.target_slot.value());
        self.moved |= moved.is_some_and(|slot| asked == Some(slot));
    }

    /// Who a reply speaks as: the profile the roster records now for the slot
    /// the ask reached, once a reseat moved it; `None` while it never moved.
    fn speaker(&self, seats: &[Seat]) -> Option<String> {
        let asked = self.ask.target_slot.value();
        self.moved.then(|| {
            let seat = seats.iter().find(|seat| Some(seat.slot.as_str()) == asked);
            let profile = seat.and_then(|seat| seat.profile.clone());
            profile.unwrap_or_else(|| "unrecorded".to_owned())
        })
    }
}

/// The threads of the console's asks, by request id.
type Threads<'a> = BTreeMap<&'a str, Thread<'a>>;

/// A row that reads nothing past its record: the journal's summary is its body.
fn plain(kind: Kind, event: &Event) -> (Kind, String) {
    (kind, event.summary.clone().unwrap_or_default())
}

/// The console's ask: it opens its thread, and its row shows the stored whole
/// text where that reads, else the summary and the gap that names why.
fn ask_row<'a>(
    threads: &mut Threads<'a>,
    ask: &'a Event,
    body: &dyn Fn(&Event) -> Body,
    via: &dyn Fn(&str) -> Via,
    gaps: &mut Vec<String>,
) -> (Kind, String) {
    let key = ask.reference.as_deref().unwrap_or("");
    let to = ask.target.clone().unwrap_or_default();
    let mut text = ask.summary.clone().unwrap_or_default();
    let mut gap = Some(OLD_CORE_GAP.to_owned());
    if !key.is_empty() {
        threads.insert(key, Thread::opened(ask));
        // An ask an older core recorded has no body to read.
        if ask.body_file.is_some() {
            let what = format!("ask to {to}");
            gap = adopt(body(ask), &mut text, &what, gaps, Some(ASK_OVER_GAP));
        }
    }
    let kind = Kind::Asked {
        to,
        id: key.to_owned(),
        uncertain: super::submit::uncertain(ask),
        gap,
        via: ask.relay_origin.as_deref().map(|origin| {
            let resolved = via(origin);
            let shown =
                crate::tracked::display_for(&ask.actor, Some(origin), ask.relay_mode.as_deref());
            if shown == crate::tracked::ORCHESTRATOR_DISPLAY {
                Via::Dispatcher(Box::new(resolved))
            } else {
                resolved
            }
        }),
    };
    // The stored body keeps each attachment's path; the row shows its label.
    (kind, crate::token::collapse(&text))
}

/// A reply to the console: the answer or a follow-up when its thread admits it,
/// with the stored whole body where that reads, else the row that says why not.
fn reply_row(
    thread: Option<&mut Thread<'_>>,
    reply: &Event,
    seats: &[Seat],
    body: &dyn Fn(&Event) -> Body,
    gaps: &mut Vec<String>,
) -> (Kind, String) {
    let id = reply.reference.clone().unwrap_or_default();
    let mut text = reply.summary.clone().unwrap_or_default();
    let kind = match reached(thread, reply, seats) {
        Ok(Reached {
            seat,
            follow_up,
            late,
            speaker,
        }) => {
            let what = format!("reply from {seat}");
            let gap = adopt(body(reply), &mut text, &what, gaps, None);
            Kind::Answer {
                seat,
                id,
                follow_up,
                late,
                gap,
                speaker,
            }
        }
        Err(why) => Kind::Unadmitted {
            from: reply.actor.clone(),
            id,
            why,
        },
    };
    (kind, text)
}

/// The console's own thread: its asks and what became of them, and every
/// reply sent to it — the ANSWER only from the complete identity the ask
/// reached, with the stored whole body where it reads, else the summary and a
/// named gap. Follow-ups, lateness and a reseat are by position, so a re-read
/// of the same journal draws the same rows.
///
/// An acceptance draws ONE row, and only while it means something: from the
/// seat the ask reached (the reply's own admission), before any answer, close
/// or retire of `session`'s that ends the ask, and only the first. Any other
/// accept draws nothing.
fn console_items(
    session: &str,
    seats: &[Seat],
    events: &[Event],
    body: &dyn Fn(&Event) -> Body,
    via: &dyn Fn(&str) -> Via,
    gaps: &mut Vec<String>,
) -> Vec<Item> {
    let mut threads = Threads::new();
    let mut items = Vec::new();
    for (record, event) in events.iter().enumerate() {
        let key = event.reference.as_deref().unwrap_or("");
        let (kind, text) = match Record::of(event) {
            Record::Retire => {
                for thread in threads.values_mut() {
                    thread.retire(event, session);
                }
                continue;
            }
            Record::Reseat => {
                for thread in threads.values_mut() {
                    thread.moved_by(event);
                }
                continue;
            }
            Record::Ask => ask_row(&mut threads, event, body, via, gaps),
            Record::Abandoned => {
                let to = event.target.clone().unwrap_or_default();
                plain(
                    Kind::NotDelivered {
                        to,
                        id: key.to_owned(),
                    },
                    event,
                )
            }
            Record::Cancel => {
                if let Some(thread) = threads.get_mut(key) {
                    thread.closed = true;
                }
                plain(Kind::Closed { id: key.to_owned() }, event)
            }
            Record::Accept => {
                let accepted = threads.get_mut(key);
                let accepted = accepted.and_then(|thread| thread.accepted(event, key.to_owned()));
                let Some(kind) = accepted else { continue };
                plain(kind, event)
            }
            Record::Reply => reply_row(threads.get_mut(key), event, seats, body, gaps),
            Record::Other => continue,
        };
        items.push(Item {
            record: Some(record),
            ..item(kind, micros(event), &text)
        });
    }
    items
}

/// The console's thread rows of `events` alone — its asks, the answers, closes
/// and give-ups — with no body read: what a writer with no lane of its own
/// hands the plain-line router.
#[must_use]
pub(crate) fn thread_items(events: &[Event]) -> Vec<Item> {
    let gaps = &mut Vec::new();
    console_items("", &[], events, &|_| Body::OldCore, &Via::of_grammar, gaps)
}

/// Every admitted answer in one fold, with its request id and journal
/// position. A fleet reader can index this once instead of folding a target
/// lane separately for each relay.
pub(crate) fn answer_records(
    session: &str,
    events: &[Event],
) -> impl Iterator<Item = (String, usize, String)> {
    let gaps = &mut Vec::new();
    let items = console_items(
        session,
        &[],
        events,
        &|_| Body::OldCore,
        &Via::of_grammar,
        gaps,
    );
    items.into_iter().filter_map(|item| match item.kind {
        Kind::Answer { seat, id, .. } => item.record.map(|at| (id, at, seat)),
        _ => None,
    })
}

/// The console acceptance spec's view of admitted answers to one request.
#[cfg(test)]
pub(crate) fn answers(session: &str, events: &[Event], id: &str) -> Vec<(usize, String)> {
    answer_records(session, events)
        .filter_map(|(answered, at, seat)| (answered == id).then_some((at, seat)))
        .collect()
}

/// Whether `/close` may withdraw console request `id`: the console's own ask
/// in this journal, not answered by an admitted reply and not closed — read
/// from the same fold that draws the thread.
///
/// # Errors
///
/// Why not, by name.
pub fn may_close(events: &[Event], id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("a close needs a request id".to_owned());
    }
    let mut open = None;
    let gaps = &mut Vec::new();
    for item in console_items("", &[], events, &|_| Body::OldCore, &Via::of_grammar, gaps) {
        let still_open = open == Some(Ok(()));
        match item.kind {
            Kind::Asked { id: asked, .. } if asked == id => open = Some(Ok(())),
            Kind::Answer { id: answered, .. } if answered == id && still_open => {
                open = Some(Err("that ask is already answered".to_owned()));
            }
            Kind::Closed { id: closed } if closed == id && still_open => {
                open = Some(Err("that ask is already closed".to_owned()));
            }
            _ => {}
        }
    }
    open.unwrap_or_else(|| Err("no chat ask with that id in this journal".to_owned()))
}

/// Whether `event` is `seat`'s own `say` as `say` writes it: a `chat` row whose
/// actor is the seat's name, whose `actor_slot` is the seat's slot, and which
/// carries no `actor_session` and no `actor_session_id` (`chat_line`, the one
/// writer). The lane's own matcher rejects that half key, so a real `say` of an
/// orchestrator's seat would count as another seat's; only an orchestrator's
/// chat reads it so.
fn says_as(event: &Event, seat: &Seat) -> bool {
    event.actor == seat.name
        && event.actor_slot.value() == Some(seat.slot.as_str())
        && event.actor_session == RoutingMember::Absent
        && event.actor_session_id == RoutingMember::Absent
}

/// The chat-bridge thread and the `say` lines, plus how many worker `say`
/// lines and how many raw relay answer echoes were left out.
fn journal_items(
    session: &str,
    seats: &[Seat],
    events: &[Event],
    chat: Chat,
) -> (Vec<Item>, usize, usize) {
    let (hide, orchestrator) = match chat {
        Chat::Ordinary => (false, false),
        Chat::Orchestrator(relay) => (relay == RelayReplies::Hidden, true),
    };
    let (mut items, mut other_say, mut echoes) = (Vec::new(), 0, 0);
    let mut past = past_runs(session, seats, events).into_iter().peekable();
    for (at, event) in events.iter().enumerate() {
        // A declaration that stopped standing draws where the journal put it,
        // so a same-second neighbour keeps its order around it.
        while let Some((_, seat, text)) = past.next_if(|(first, ..)| *first == at) {
            items.push(item(Kind::PastCard { seat }, micros(event), text));
        }
        // The raw answer echo of a relayed ask: the journal keeps its excerpt,
        // `relay --status` prints the whole answer; the lane draws the echo only
        // when asked to.
        if hide && crate::relay::is_status_echo(event) {
            echoes += 1;
            continue;
        }

        let (actor, action) = (event.actor.clone(), event.action.as_str());
        let to = event.target.clone().unwrap_or_default();
        let asks = [
            send::ACTION,
            tracked::Kind::Ask.action(),
            tracked::Kind::Review.action(),
        ];
        let kind = if bridge(&actor) && asks.contains(&action) {
            Kind::Inbound { from: actor, to }
        } else if action == reply::ACTION && bridge(&to) {
            Kind::Reply { from: actor, to }
        } else if action == "chat" {
            let seat = seats.iter().find(|seat| {
                watchdog::event_is_actor(event, session, &seat.slot, &seat.name)
                    || (orchestrator && says_as(event, seat))
            });
            if let Some(seat) = seat {
                Kind::Said {
                    who: seat.name.clone(),
                }
            } else if actor == WATCHDOG_ACTOR || actor.starts_with("ae:") {
                Kind::Said {
                    who: "ae".to_owned(),
                }
            } else {
                other_say += 1;
                continue;
            }
        } else if let Some(Ok(record)) = crate::conversation::decode(event) {
            // A lost conversation, from the decoded record and never its
            // summary: history, so it stays where it happened.
            let slot = record.start_key.split(':').next().unwrap_or_default();
            let named = seats
                .iter()
                .find(|seat| seat.slot == slot)
                .map_or(to.as_str(), |seat| seat.name.as_str());
            if let Some(said) = crate::conversation::said(&record, named) {
                let who = "ae".to_owned();
                items.push(item(Kind::Said { who }, micros(event), &said));
            }
            continue;
        } else {
            continue;
        };
        let mut row = item(kind, micros(event), event.summary.as_deref().unwrap_or(""));
        if matches!(row.kind, Kind::Inbound { .. }) {
            row.record = Some(at);
        }
        items.push(row);
    }
    (items, other_say, echoes)
}

/// The declaration `seat` still stands on: its CURRENT `waiting-user`, as the
/// one standing read judges it. A human's next message, a crossed challenge or
/// the seat's own newer declaration ends it.
fn standing_card<'a>(session: &str, seat: &Seat, events: &'a [Event]) -> Option<&'a Event> {
    watchdog::latest_relevant_event(events, session, &seat.slot, &seat.name)
        .filter(watchdog::declaration_current)
        .map(|relevant| relevant.event)
        .filter(|event| event.declared_state() == Some("waiting-user"))
}

/// The `waiting-user` declarations of the lead pair that no longer stand, as
/// `(journal position of the first, seat, text)` in journal order. One entry
/// per RUN: consecutive own declarations with byte-identical text (a watchdog
/// challenge forces the same words again), any other declared state
/// ending the run. A contentless text is dropped before the runs are built: it
/// makes no entry and breaks no run. The run the standing read holds is the
/// standing [`Kind::Card`]; every other run is past, so a card ended by a
/// message with no new declaration is past as well.
fn past_runs<'a>(
    session: &str,
    seats: &[Seat],
    events: &'a [Event],
) -> Vec<(usize, String, &'a str)> {
    let mut runs = Vec::new();
    for seat in seats {
        let standing = standing_card(session, seat, events);
        // The open run: where it began, its text, whether it holds the standing card.
        let mut open: Option<(usize, &str, bool)> = None;
        let mut close = |run: Option<(usize, &'a str, bool)>| {
            if let Some((first, text, _)) = run.filter(|(.., holds)| !holds) {
                runs.push((first, seat.name.clone(), text));
            }
        };
        for (at, event) in events.iter().enumerate() {
            let Some(state) = event.declared_state() else {
                continue;
            };
            if !watchdog::event_is_actor(event, session, &seat.slot, &seat.name) {
                continue;
            }
            let text = event.summary.as_deref().unwrap_or("");
            if state != "waiting-user" {
                close(open.take());
                continue;
            }
            if text.trim().is_empty() {
                continue;
            }
            let is_standing = standing.is_some_and(|card| std::ptr::eq(card, event));
            match &mut open {
                Some((_, first, holds)) if *first == text => *holds |= is_standing,
                _ => {
                    close(open.replace((at, text, is_standing)));
                }
            }
        }
        close(open.take());
    }
    runs.sort_by_key(|(first, ..)| *first);
    runs
}

/// The latest declaration dates the card. The first in this uninterrupted
/// run identifies it across polls, even if a human answered in the same second.
fn card_start(session: &str, seat: &Seat, events: &[Event], card: &Event) -> Option<usize> {
    let mut first = None;
    let run = watchdog::since_retirement(events, &seat.slot, &seat.name);
    for (at, event) in run.iter().enumerate().rev() {
        let own = watchdog::event_is_actor(event, session, &seat.slot, &seat.name);
        if own && event.declared_state() == Some("waiting-user") && event.summary == card.summary {
            first = Some(events.len() - run.len() + at);
        } else if (own || watchdog::event_is_addressed_to(event, session, &seat.slot, &seat.name))
            && watchdog::ends_quiet("waiting-user", event, own, &[])
        {
            break;
        }
    }
    first
}

/// What a lead-pair seat still asks of the human: its CURRENT `waiting-user`
/// declaration, and the watchdog's uncleared `human-prompt`.
fn standing_items(session: &str, seats: &[Seat], events: &[Event]) -> Vec<Item> {
    let mut items = Vec::new();
    for seat in seats {
        let seat_name = seat.name.clone();
        let card = standing_card(session, seat, events);
        let prompt = events
            .iter()
            .rev()
            .find(|event| {
                event.actor == WATCHDOG_ACTOR
                    && ["human-prompt", "human-prompt-cleared"].contains(&event.action.as_str())
                    && watchdog::event_is_addressed_to(event, session, &seat.slot, &seat.name)
            })
            .filter(|event| event.action == "human-prompt");
        let card = card.map(|event| {
            (
                event,
                Kind::Card {
                    seat: seat_name.clone(),
                },
            )
        });
        let prompt = prompt.map(|event| (event, Kind::NeedsYou { seat: seat_name }));
        for (event, kind) in card.into_iter().chain(prompt) {
            let mut row = item(kind, micros(event), event.summary.as_deref().unwrap_or(""));
            if matches!(row.kind, Kind::Card { .. }) {
                row.record = card_start(session, seat, events, event);
            }
            items.push(row);
        }
    }
    items
}

#[cfg(test)]
#[path = "consoleitems_spec.rs"]
mod consoleitems_spec;

#[cfg(test)]
mod fleet_tests {
    use super::{Item, Kind, Lane, fleet_items};
    use crate::fleetfeed::{Row, What};
    use crate::time::Timestamp;

    fn at(micros: i64, what: &str) -> Item {
        Item {
            micros,
            kind: Kind::Said {
                who: what.to_owned(),
            },
            body: what.to_owned(),
            record: None,
        }
    }

    fn row(n: u32, epoch: i64) -> Row {
        Row {
            ts: Timestamp::from_epoch(epoch),
            id: format!("00000000-0000-4000-8000-{n:012}"),
            what: What::Ended,
            session: format!("s{n}"),
            actor: "owner".to_owned(),
            note: String::new(),
        }
    }

    #[test]
    fn fleet_items_carry_the_row_identity_and_words_and_no_body() {
        let items = fleet_items(&[row(1, 100)]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].micros, 100_000_000);
        assert_eq!(
            items[0].kind,
            Kind::Fleet {
                id: "00000000-0000-4000-8000-000000000001".to_owned(),
                words: "s1 ended by owner".to_owned()
            }
        );
        assert!(items[0].body.is_empty() && items[0].record.is_none());
    }

    #[test]
    fn the_fleet_lines_merge_by_time_and_keep_the_lane_order() {
        let lane = Lane {
            items: vec![
                at(10_000_000, "a"),
                at(30_000_000, "b"),
                at(30_000_000, "c"),
                at(50_000_000, "d"),
            ],
            coverage: Vec::new(),
        };
        let merged = lane.with_fleet(
            fleet_items(&[row(1, 20), row(2, 30), row(3, 40), row(4, 60)]),
            0,
            false,
        );
        let order: Vec<String> = merged
            .items
            .iter()
            .map(|item| match &item.kind {
                Kind::Fleet { words, .. } => words.clone(),
                _ => item.body.clone(),
            })
            .collect();
        // A fleet line sorts before the first lane row that is strictly later:
        // at an equal time the lane's own rows come first.
        assert_eq!(
            order,
            [
                "a",
                "s1 ended by owner",
                "b",
                "c",
                "s2 ended by owner",
                "s3 ended by owner",
                "d",
                "s4 ended by owner"
            ]
        );
        assert!(merged.coverage.is_empty());
    }

    #[test]
    fn the_feeds_gaps_become_coverage_rows() {
        let empty = || Lane {
            items: Vec::new(),
            coverage: vec!["x".to_owned()],
        };
        assert_eq!(empty().with_fleet(Vec::new(), 0, false).coverage, ["x"]);
        assert_eq!(
            empty().with_fleet(Vec::new(), 1, false).coverage,
            ["x", "fleet — 1 unreadable line skipped"]
        );
        assert_eq!(
            empty().with_fleet(Vec::new(), 3, false).coverage,
            ["x", "fleet — 3 unreadable lines skipped"]
        );
        assert_eq!(
            empty().with_fleet(Vec::new(), 3, true).coverage,
            ["x", "fleet — feed unreadable"]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{Body, Chat, Kind, Lane, Seat, Via, fold, fold_via};
    use crate::board::{Coverage, Observation, Role, Row};
    use crate::config::RelayReplies;
    use crate::console::view::{Printed, tag};
    use crate::events::Event;
    use crate::tool::ToolKind;
    use std::fmt::Write as _;

    const S: &str = "aedev";
    const T0: &str = "2026-09-30T06:00:00Z";
    const T1: &str = "2026-09-30T06:01:00Z";
    const T2: &str = "2026-09-30T06:02:00Z";
    const MICROS_T1: i64 = 1_790_748_060_000_000;

    fn ev(ts: &str, actor: &str, action: &str, to: &str, text: &str) -> Event {
        let mut line = format!(r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}""#);
        let reference = if action == "state" { text } else { "r-1" };
        for (key, value) in [("target", to), ("ref", reference), ("summary", text)] {
            let _ = write!(line, r#","{key}":"{value}""#);
        }
        Event::parse_line(&format!("{line}}}")).unwrap()
    }

    fn row(actor: &str, role: Role, generation: u8, ts: i64, body: &str) -> Row {
        Row {
            ts,
            actor: format!("{S}:{actor}"),
            role,
            body: body.to_owned(),
            source: ToolKind::Claude,
            file: "f".to_owned(),
            offset: u64::try_from(ts).unwrap(),
            generation,
        }
    }

    fn pair() -> [Seat; 2] {
        [("main", "lead"), ("worker.0", "colead")].map(|(slot, name)| Seat {
            slot: slot.to_owned(),
            name: name.to_owned(),
            profile: None,
        })
    }

    /// Each item as `kind body`, in lane order.
    fn shown(events: &[Event], rows: Vec<Row>) -> Vec<String> {
        shown_as(events, rows, Chat::Ordinary)
    }

    /// [`shown`] for the chat `chat`.
    fn shown_as(events: &[Event], rows: Vec<Row>, chat: Chat) -> Vec<String> {
        let observation = Observation {
            rows,
            ..Observation::default()
        };
        let lane = fold_via(
            S,
            &pair(),
            events,
            &observation,
            0,
            &|_| Body::OldCore,
            &Via::of_grammar,
            chat,
        );
        lane.items
            .iter()
            .map(|item| {
                let tag = match &item.kind {
                    Kind::Pane { seat, generation } => format!("pane {seat}#{generation}"),
                    Kind::Assistant { seat, generation } => format!("asst {seat}#{generation}"),
                    Kind::Inbound { from, to } => format!("in {from}>{to}"),
                    Kind::Reply { from, to } => format!("reply {from}>{to}"),
                    Kind::Said { who } => format!("said {who}"),
                    Kind::Card { seat } => format!("card {seat}"),
                    Kind::PastCard { seat } => format!("past {seat}"),
                    Kind::NeedsYou { seat } => format!("needs {seat}"),
                    other => format!("{other:?}"),
                };
                format!("{tag}: {}", item.body)
            })
            .collect()
    }

    #[test]
    fn transcript_rows_of_the_lead_pair_are_pane_and_assistant_items_and_others_never() {
        let rows = vec![
            row("lead", Role::Human, 0, MICROS_T1, "typed in lead"),
            row(
                "colead",
                Role::Assistant,
                2,
                MICROS_T1 + 1,
                "colead answers",
            ),
            row(
                "scout",
                Role::Human,
                0,
                MICROS_T1 + 2,
                "a worker is not mirrored",
            ),
        ];
        assert_eq!(
            shown(&[], rows),
            [
                "pane lead#0: typed in lead",
                "asst colead#2: colead answers"
            ]
        );
    }

    #[test]
    fn a_bridge_thread_is_shown_whole_and_only_the_human_facing_journal_rows_are() {
        let events = [
            ev(T0, "telegram:42", "send", "lead", "ship it?"),
            ev(T0, "discord:7", "ask", "scout", "worker thread too"),
            ev(T1, "lead", "reply", "telegram:42", "yes, shipped"),
            ev(T1, "scout", "reply", "discord:7", "worker answers"),
            ev(T1, "lead", "send", "colead", "peer chatter"),
            ev(T2, "lead", "reply", "ae:compact:u", "not the human"),
        ];
        assert_eq!(
            shown(&events, Vec::new()),
            [
                "in telegram:42>lead: ship it?",
                "in discord:7>scout: worker thread too",
                "reply lead>telegram:42: yes, shipped",
                "reply scout>discord:7: worker answers",
            ]
        );
    }

    #[test]
    fn say_lines_are_the_lead_pairs_and_ae_own_and_a_workers_are_counted_not_shown() {
        let events = [
            ev(T0, "colead", "chat", "", "announcing"),
            ev(T0, "watchdog", "chat", "", "moved lead to another profile"),
            ev(T1, "scout", "chat", "", "a worker says"),
            ev(T1, "scout", "chat", "", "and again"),
        ];
        let observation = Observation::default();
        let lane = fold(S, &pair(), &events, &observation, 0, &|_| Body::OldCore);
        assert_eq!(lane.coverage, ["say — 2 lines from other seats not shown"]);
        assert_eq!(
            shown(&events, Vec::new()),
            [
                "said colead: announcing",
                "said ae: moved lead to another profile"
            ]
        );
    }

    #[test]
    fn an_orchestrator_chat_hides_a_relay_answer_echo_and_counts_it_in_one_row() {
        let events = [
            ev(
                T0,
                "ae:relay",
                "chat",
                "",
                "routed to home: ask (sent), request r-1",
            ),
            ev(
                T0,
                "ae:relay",
                "chat",
                "",
                "reply fd5bf0 from lead: Found one: ECHO-ONE",
            ),
            ev(T1, "colead", "chat", "", "orchestrator says"),
            ev(
                T1,
                "ae:relay",
                "chat",
                "",
                "reply 0a1b2c from lead: ECHO-TWO",
            ),
            // Not an answer echo: another writer, or a summary with no nonce.
            ev(
                T2,
                "watchdog",
                "chat",
                "",
                "reply fd5bf0 from lead: a watchdog's words",
            ),
            ev(
                T2,
                "ae:relay",
                "chat",
                "",
                "reply not-a-nonce from lead: odd",
            ),
        ];
        let observation = Observation::default();
        let hidden = Chat::Orchestrator(RelayReplies::Hidden);
        let via = |events: &[Event], chat: Chat| {
            fold_via(
                S,
                &pair(),
                events,
                &observation,
                0,
                &|_| Body::OldCore,
                &Via::of_grammar,
                chat,
            )
        };
        // One stable row whatever the count: a followed chat prints a row once,
        // so a row that named a count would print again with every echo.
        let note = "relay — answer echoes hidden (relay --status <id>, or relay_replies = on)";
        assert_eq!(via(&events, hidden).coverage, [note]);
        let first = via(&events[..2], hidden);
        assert_eq!(first.coverage, [note], "one echo hidden: the same row");
        // `fold` is the ordinary chat's: the echoes stay, with no coverage row.
        let plain = fold(S, &pair(), &events, &observation, 0, &|_| Body::OldCore);
        assert!(plain.coverage.is_empty(), "{:?}", plain.coverage);
        assert!(
            plain
                .items
                .iter()
                .any(|item| item.body.contains("ECHO-ONE"))
        );
        // Drawn as written under the setting `on`, and in an ordinary chat.
        for chat in [Chat::Orchestrator(RelayReplies::Shown), Chat::Ordinary] {
            let all = shown_as(&events, Vec::new(), chat);
            assert!(all.iter().any(|row| row.contains("ECHO-ONE")), "{chat:?}");
            assert!(all.iter().any(|row| row.contains("ECHO-TWO")), "{chat:?}");
            assert!(via(&events, chat).coverage.is_empty(), "{chat:?}");
        }
        assert_eq!(
            shown_as(&events, Vec::new(), hidden),
            [
                "said ae: routed to home: ask (sent), request r-1",
                "said colead: orchestrator says",
                "said ae: reply fd5bf0 from lead: a watchdog's words",
                "said ae: reply not-a-nonce from lead: odd",
            ]
        );
    }

    #[test]
    fn an_orchestrators_real_say_is_its_seats_and_an_ordinary_chat_keeps_the_old_rule() {
        // The one writer's shape: the actor's name and slot, no session key.
        let said = |actor: &str, slot: &str, text: &str| {
            let line = crate::chat_line(crate::time::Timestamp::now(), actor, slot, text);
            Event::parse_line(&line).unwrap()
        };
        let events = [
            said("lead", "main", "main says"),
            said("colead", "worker.0", "colead says"),
            // Another seat's name on the main slot, a worker, a stranger.
            said("colead", "main", "wrong slot"),
            said("scout", "worker.1", "a worker says"),
        ];
        let observation = Observation::default();
        let bodies = |chat: Chat| -> (Vec<String>, Vec<String>) {
            let lane = fold_via(
                S,
                &pair(),
                &events,
                &observation,
                0,
                &|_| Body::OldCore,
                &Via::of_grammar,
                chat,
            );
            let bodies = lane.items.into_iter().map(|item| item.body).collect();
            (bodies, lane.coverage)
        };
        for relay in [RelayReplies::Hidden, RelayReplies::Shown] {
            let (shown, coverage) = bodies(Chat::Orchestrator(relay));
            assert_eq!(shown, ["main says", "colead says"], "{relay:?}");
            assert_eq!(coverage, ["say — 2 lines from other seats not shown"]);
        }
        let (shown, coverage) = bodies(Chat::Ordinary);
        assert!(shown.is_empty(), "{shown:?}");
        assert_eq!(coverage, ["say — 4 lines from other seats not shown"]);
    }

    #[test]
    fn a_waiting_user_declaration_is_a_standing_card_only_while_it_is_current() {
        let waiting = |ts: &str, actor: &str, state: &str| ev(ts, actor, "state", "", state);
        let asks = waiting(T0, "lead", "waiting-user");
        assert_eq!(
            shown(std::slice::from_ref(&asks), Vec::new()),
            ["card lead: waiting-user"]
        );
        // Superseded declarations stay as one past entry per run (dechist);
        // only other states and other seats stay out of the lane.
        for later in ["working", "done"] {
            let events = [asks.clone(), waiting(T1, "lead", later)];
            assert_eq!(
                shown(&events, Vec::new()),
                ["past lead: waiting-user"],
                "{later}"
            );
        }
        assert!(shown(&[waiting(T0, "lead", "waiting-agent")], Vec::new()).is_empty());
        assert!(shown(&[waiting(T0, "scout", "waiting-user")], Vec::new()).is_empty());
    }

    #[test]
    fn a_human_prompt_is_a_needs_you_item_until_the_watchdog_clears_it() {
        let raised = ev(
            T0,
            "watchdog",
            "human-prompt",
            "colead",
            "Trust this folder?",
        );
        let cleared = ev(T1, "watchdog", "human-prompt-cleared", "colead", "gone");
        assert_eq!(
            shown(std::slice::from_ref(&raised), Vec::new()),
            ["needs colead: Trust this folder?"]
        );
        assert!(shown(&[raised, cleared], Vec::new()).is_empty());
    }

    #[test]
    fn items_merge_in_time_order_and_every_gap_is_a_coverage_row() {
        let events = [ev(T2, "colead", "chat", "", "later")];
        let observation = Observation {
            rows: vec![row("lead", Role::Human, 0, MICROS_T1, "earlier")],
            coverage: vec![Coverage {
                actor: format!("{S}:lead"),
                reason: "torn last record".to_owned(),
            }],
            ..Observation::default()
        };
        let lane: Lane = fold(S, &pair(), &events, &observation, 1, &|_| Body::OldCore);
        let bodies: Vec<&str> = lane.items.iter().map(|item| item.body.as_str()).collect();
        assert_eq!(bodies, ["earlier", "later"]);
        assert_eq!(
            lane.coverage,
            [
                "aedev:lead — torn last record",
                "journal — 1 unreadable line skipped"
            ]
        );
    }

    const ID: &str = "ae-20260930T060000Z-0000abcd";
    const UUID: &str = "1b4e28ba-2fa1-11d2-883f-0016d3cc4321";

    /// A record about console request `ID`; `extra` is appended verbatim.
    fn about(ts: &str, actor: &str, action: &str, extra: &str) -> Event {
        let line =
            format!(r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}","ref":"{ID}"{extra}}}"#);
        Event::parse_line(&line).unwrap()
    }

    /// The console's ask to `lead`, whose identity the ask proved: `main`, `%1`.
    fn asked(summary: &str) -> Event {
        let target = format!(
            r#","target":"lead","target_slot":"main","target_session":"{S}","target_server":"/tmp/ae","target_pane":"%1","target_session_uuid":"{UUID}","summary":"{summary}""#
        );
        about(T0, "console:local", "ask", &target)
    }

    /// The caller fields of `slot` in pane `pane` of session `uuid`.
    fn caller(slot: &str, pane: &str, uuid: &str) -> String {
        format!(
            r#","actor_slot":"{slot}","actor_session":"{S}","caller_server":"/tmp/ae","caller_pane":"{pane}","caller_session_uuid":"{uuid}""#
        )
    }

    /// `lead`'s reply to the console, stamped with `fields`.
    fn answered(ts: &str, fields: &str, summary: &str) -> Event {
        let extra = format!(r#","target":"console:local"{fields},"summary":"{summary}""#);
        about(ts, "lead", "reply", &extra)
    }

    fn whole(event: &Event) -> Body {
        Body::Whole(format!("WHOLE {}", event.summary.as_deref().unwrap_or("")))
    }

    /// The lane as the view tags it, and its coverage.
    fn thread(events: &[Event], body: &dyn Fn(&Event) -> Body) -> (Vec<String>, Vec<String>) {
        let lane = fold(S, &pair(), events, &Observation::default(), 0, body);
        let rows = lane
            .items
            .iter()
            .map(|item| format!("{}: {}", tag(&item.kind), item.body));
        (rows.collect(), lane.coverage)
    }

    fn refused(why: &str) -> String {
        format!("lead reply · not admitted: {why} · preview (600-char summary): x")
    }

    #[test]
    fn an_admitted_answer_is_the_whole_body_and_each_later_admitted_reply_a_follow_up() {
        let me = caller("main", "%1", UUID);
        let events = [
            asked("q"),
            answered(T1, &caller("main", "%2", UUID), "x"),
            answered(T1, &me, "a1"),
            answered(T1, &me, "a1"),
            answered(T2, &me, "a2"),
        ];
        assert_eq!(
            thread(&events, &whole).0,
            [
                "you → lead: q".to_owned(),
                refused("stale pane"),
                "lead answers: WHOLE a1".to_owned(),
                "lead answers · follow-up 1: WHOLE a1".to_owned(),
                "lead answers · follow-up 2: WHOLE a2".to_owned(),
            ],
            "an unadmitted reply takes no place in the count"
        );
    }

    #[test]
    fn a_reply_is_admitted_only_from_the_whole_identity_the_ask_reached() {
        let (me, other) = (
            caller("main", "%1", UUID),
            "0199c0de-1234-4890-abcd-ef0123456789",
        );
        let (bare, gap) = (
            format!(r#","actor_slot":"main","actor_session":"{S}""#),
            format!(r#"{me},"identity_gap":"vacant""#),
        );
        let cases = [
            (caller("main", "%1", other), "stale session uuid"),
            (caller("worker.0", "%1", UUID), "stale slot"),
            (me.replace("/tmp/ae", "/tmp/other"), "stale server"),
            (me.replace(S, "elsewhere"), "stale session"),
            (caller("spawned.0", "%1", UUID), "spawned seat"),
            (bare, "unproven server"),
            (gap, "unproven identity (vacant)"),
        ];
        for (fields, why) in cases {
            let events = [asked("q"), answered(T1, &fields, "x")];
            assert_eq!(thread(&events, &whole).0[1], refused(why), "{why}");
        }
        let partial = r#","target":"lead","target_slot":"main","target_session":"aedev","target_server":"/tmp/ae""#;
        let unproven_ask = about(T0, "console:local", "ask", partial);
        let events = [unproven_ask, answered(T1, &me, "x")];
        assert_eq!(thread(&events, &whole).0[1], refused("unproven pane"));
        // No request id on either side is no join, however whole both identities are.
        let (mut bare_ask, mut bare_reply) = (asked("q"), answered(T1, &me, "x"));
        (bare_ask.reference, bare_reply.reference) = (None, None);
        let rows = thread(&[bare_ask, bare_reply], &whole).0;
        assert!(rows[1].contains("not admitted: no chat ask"), "{rows:?}");
        let orphan = [answered(T1, &me, "x")];
        assert_eq!(
            thread(&orphan, &whole).0,
            [refused("no chat ask with this id in the journal")]
        );
    }

    #[test]
    fn an_uncertain_ask_an_abandoned_one_a_close_and_a_late_answer_each_show() {
        let me = caller("main", "%1", UUID);
        let (lost, closed) = (
            r#","target":"lead","summary":"refused: busy""#,
            r#","summary":"by you""#,
        );
        let events = [
            asked("[unconfirmed] q"),
            about(T0, "console:local", "delivery-abandoned", lost),
            answered(T1, &me, "before"),
            about(T1, "lead", "cancel", r#","summary":"not the asker""#),
            about(T2, "console:local", "cancel", closed),
            answered(T2, &me, "after"),
        ];
        assert_eq!(
            thread(&events, &whole).0,
            [
                "you → lead · uncertain: check the lead pane: [unconfirmed] q".to_owned(),
                "you → lead · not delivered: refused: busy".to_owned(),
                "lead answers: WHOLE before".to_owned(),
                "you closed an ask: by you".to_owned(),
                "lead answers · follow-up 1 · late (closed): WHOLE after".to_owned(),
            ]
        );
    }

    /// A reseat labels the replies after it, each by its own place, with the
    /// profile the roster records now for the slot the ask reached.
    #[test]
    fn a_reseat_labels_only_the_replies_after_it_with_the_asked_slots_profile() {
        let me = caller("main", "%1", UUID);
        let reseat = r#","target":"lead","target_slot":"main","summary":"reseated lead to m1""#;
        let events = [
            asked("q"),
            answered(T1, &me, "before"),
            about(T1, "human", "reseat", reseat),
            answered(T2, &me, "after"),
        ];
        let seats =
            [("main", "lead", "m1"), ("worker.0", "colead", "w1")].map(|(slot, name, p)| {
                let (slot, name, profile) = (slot.to_owned(), name.to_owned(), Some(p.to_owned()));
                Seat {
                    slot,
                    name,
                    profile,
                }
            });
        let lane = fold(S, &seats, &events, &Observation::default(), 0, &whole);
        let tags: Vec<String> = lane.items.iter().map(|item| tag(&item.kind)).collect();
        let answer = "lead answers".to_owned();
        let expected = [
            "you → lead".to_owned(),
            answer.clone(),
            format!("{answer} · follow-up 1 · speaker lead now m1"),
        ];
        assert_eq!(tags, expected);
    }

    #[test]
    fn a_close_needs_the_consoles_own_ask_unanswered_and_unclosed() {
        let me = caller("main", "%1", UUID);
        let stale = caller("main", "%2", UUID);
        let lead_asks = about(T0, "lead", "ask", r#","target":"colead""#);
        let cancel = |actor| about(T1, actor, "cancel", "");
        let mut elsewhere = cancel("console:local");
        elsewhere.reference = Some("ae-other".to_owned());
        let (none, answered_, closed) = (
            "no chat ask with that id in this journal".to_owned(),
            "that ask is already answered".to_owned(),
            "that ask is already closed".to_owned(),
        );
        let cases = [
            (vec![asked("q")], Ok(())),
            (vec![], Err(none.clone())),
            (vec![lead_asks], Err(none)),
            (vec![asked("q"), answered(T1, &stale, "a")], Ok(())),
            (vec![asked("q"), cancel("lead")], Ok(())),
            (vec![asked("q"), elsewhere], Ok(())),
            (vec![asked("q"), answered(T1, &me, "a")], Err(answered_)),
            (
                vec![asked("q"), cancel("console:local")],
                Err(closed.clone()),
            ),
            (
                vec![asked("q"), cancel("console:local"), answered(T2, &me, "a")],
                Err(closed),
            ),
            (
                vec![asked("q"), answered(T1, &me, "a"), asked("again")],
                Ok(()),
            ),
        ];
        for (events, verdict) in cases {
            assert_eq!(super::may_close(&events, ID), verdict, "{events:?}");
        }
        let other = super::may_close(&[asked("q")], "ae-other");
        let none = Err("no chat ask with that id in this journal".to_owned());
        assert_eq!(other, none);
        let refless = r#"{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"ask"}"#;
        let refless = Event::parse_line(refless).unwrap();
        let empty = super::may_close(&[refless], "");
        assert_eq!(empty, Err("a close needs a request id".to_owned()));
    }

    #[test]
    fn an_ask_stays_open_until_its_answer_its_close_or_its_seats_retire() {
        let (me, stale) = (caller("main", "%1", UUID), caller("main", "%2", UUID));
        let unproven = format!(r#"{me},"identity_gap":"vacant""#);
        let to_colead = format!(r#","target":"colead"{me},"summary":"a""#);
        let not_to_me = about(T1, "lead", "reply", &to_colead);
        let spawned = caller("spawned.0", "%1", UUID);
        let retire =
            |slot: &str| about(T1, "lead", "retire", &format!(r#","target_slot":"{slot}""#));
        let mut refless = asked("q");
        refless.reference = Some(String::new());
        let cases = [
            (vec![asked("q")], S, 1),
            (vec![asked("[unconfirmed] q")], S, 1),
            (vec![refless], S, 0),
            (
                vec![about(T0, "console:local", "delivery-abandoned", "")],
                S,
                0,
            ),
            (vec![asked("q"), answered(T1, &me, "a")], S, 0),
            (vec![answered(T0, &me, "a"), asked("q")], S, 1),
            (vec![asked("q"), answered(T1, &stale, "a")], S, 1),
            (vec![asked("q"), not_to_me], S, 1),
            (vec![asked("q"), answered(T1, &unproven, "a")], S, 1),
            (vec![asked("q"), answered(T1, &spawned, "a")], S, 1),
            (
                vec![asked("q"), about(T1, "console:local", "cancel", "")],
                S,
                0,
            ),
            (vec![asked("q"), about(T1, "lead", "cancel", "")], S, 1),
            (vec![asked("q"), retire("main")], S, 0),
            (vec![asked("q"), retire("main")], "elsewhere", 1),
            (vec![asked("q"), retire("worker.0")], S, 1),
            (
                vec![asked("q"), answered(T1, &me, "a"), asked("again")],
                S,
                1,
            ),
        ];
        for (events, session, want) in cases {
            let open = super::open_asks(&events, session);
            assert_eq!(open.len(), want, "{session} {events:?}");
        }
        let mut other = asked("other");
        other.reference = Some("ae-other".to_owned());
        let events = [asked("q"), other, answered(T1, &me, "a")];
        assert_eq!(super::open_asks(&events, S), ["ae-other"]);
    }

    #[test]
    fn an_answer_whose_body_cannot_be_read_names_why_and_keeps_its_summary() {
        let cases = [
            (Body::OldCore, "body missing (old core)"),
            (Body::Missing, "body missing"),
            (Body::Refused("x".to_owned()), "body refused: x"),
            (Body::Oversized, "body over 65536 bytes"),
            (Body::NotUtf8, "body not UTF-8"),
        ];
        let events = [
            asked("q"),
            answered(T1, &caller("main", "%1", UUID), "short"),
        ];
        for (body, gap) in cases {
            let (rows, coverage) = thread(&events, &|_| body.clone());
            let row = format!("lead answers · {gap} · preview (600-char summary): short");
            let named = format!("reply from lead — {gap}; its 600-character summary is shown");
            assert_eq!((rows[1].as_str(), coverage), (row.as_str(), vec![named]));
        }
    }

    #[test]
    fn an_ask_whose_stored_text_cannot_be_read_names_why_and_keeps_its_summary() {
        let mut stored = asked("q");
        stored.body_file = Some("/m/messages/x.txt".to_owned());
        let over = "full text not shown: stored message over 64 KiB";
        let cases = [
            (Body::Missing, "body missing"),
            (Body::Refused("odd".to_owned()), "body refused: odd"),
            (Body::NotUtf8, "body not UTF-8"),
            (Body::Oversized, over),
        ];
        for (body, gap) in cases {
            let (rows, coverage) = thread(&[stored.clone()], &|_| body.clone());
            let named = format!("ask to lead — {gap}; its 600-character summary is shown");
            assert_eq!(rows, [format!("you → lead · {gap}: q")]);
            assert_eq!(coverage, [named]);
        }
        let (rows, coverage) = thread(&[stored.clone()], &whole);
        assert_eq!(
            (rows, coverage),
            (vec!["you → lead: WHOLE q".to_owned()], vec![])
        );
        // A record of an older core has no body to read: nothing to name.
        let (rows, coverage) = thread(&[asked("q")], &|_| Body::Missing);
        assert_eq!((rows, coverage), (vec!["you → lead: q".to_owned()], vec![]));
    }

    /// A console row is its record's place in the read: two identical records
    /// are two rows, and a re-read prints neither again, whatever its stamp or
    /// body read says.
    #[test]
    fn a_console_row_is_its_record_printed_once_however_its_body_reads_later() {
        let me = caller("main", "%1", UUID);
        let events = |ts| [asked("q"), answered(ts, &me, "a"), answered(ts, &me, "a")];
        let observed = Observation::default();
        let (first, later) = (events(T1), events(T2));
        let mut printed = Printed::default();
        let lane = fold(S, &pair(), &first, &observed, 0, &|_| Body::Missing);
        let shown = printed.step(&lane, 0, true);
        assert_eq!(shown.matches("lead answers").count(), 2, "{shown}");
        let lane = fold(S, &pair(), &later, &observed, 0, &whole);
        let shown = printed.step(&lane, 0, true);
        assert_eq!(shown, "", "the same records, restamped and read whole");
    }

    /// The console's thread keeps journal order: a reply stamped earlier than
    /// the one appended before it still follows it.
    #[test]
    fn the_console_thread_keeps_journal_order_whatever_its_stamps_say() {
        let me = caller("main", "%1", UUID);
        let events = [asked("q"), answered(T2, &me, "1"), answered(T1, &me, "2")];
        let rows = vec![row("lead", Role::Human, 0, MICROS_T1 + 30_000_000, "typed")];
        let observed = Observation {
            rows,
            ..Observation::default()
        };
        let lane = fold(S, &pair(), &events, &observed, 0, &whole);
        let shown: Vec<String> = lane.items.iter().map(|item| tag(&item.kind)).collect();
        let answer = "lead answers".to_owned();
        let expected = [
            "you → lead".to_owned(),
            "lead pane (transcript)".to_owned(),
            answer.clone(),
            format!("{answer} · follow-up 1"),
        ];
        assert_eq!(shown, expected);
    }

    /// A record's kind is judged in a fixed order: a retire and a reseat that
    /// moved a seat are that whoever wrote them, and the console's own actor
    /// draws only what it wrote itself, never a reply or an accept.
    #[test]
    fn a_record_is_judged_by_its_kind_in_a_fixed_order() {
        use super::Record::{Abandoned, Accept, Ask, Cancel, Other, Reply, Reseat, Retire};
        let to_console = r#","target":"console:local""#.to_owned();
        let to_colead = r#","target":"colead""#.to_owned();
        let said = |text: &str| format!(r#","summary":"{text}""#);
        let none = String::new;
        let cases = [
            ("lead", "retire", none(), Retire),
            ("console:local", "retire", to_console.clone(), Retire),
            ("human", "reseat", said("reseated lead to m1"), Reseat),
            ("human", "reseat", said("pasted, tool not seen"), Reseat),
            (
                "human",
                "reseat",
                said("tool stopped after the reseat"),
                Reseat,
            ),
            (
                "console:local",
                "reseat",
                said("reseated lead to m1"),
                Reseat,
            ),
            ("human", "reseat", said("start failed"), Other),
            ("human", "reseat", said("the seat was reseated"), Other),
            ("human", "reseat", none(), Other),
            ("console:local", "reseat", said("start failed"), Other),
            ("console:local", "ask", none(), Ask),
            ("console:local", "delivery-abandoned", none(), Abandoned),
            ("console:local", "cancel", none(), Cancel),
            ("console:local", "accept", to_console.clone(), Other),
            ("console:local", "reply", to_console.clone(), Other),
            ("console:local", "send", to_console.clone(), Other),
            ("lead", "ask", to_console.clone(), Other),
            ("lead", "delivery-abandoned", to_console.clone(), Other),
            ("lead", "cancel", to_console.clone(), Other),
            ("lead", "accept", to_console.clone(), Accept),
            ("lead", "reply", to_console.clone(), Reply),
            ("lead", "accept", to_colead.clone(), Other),
            ("lead", "reply", to_colead, Other),
            ("lead", "reply", none(), Other),
            ("lead", "send", to_console, Other),
        ];
        for (actor, action, extra, want) in cases {
            let event = about(T0, actor, action, &extra);
            assert_eq!(super::Record::of(&event), want, "{actor} {action} {extra}");
        }
    }

    /// A reseat moves a thread only when it moved the slot the ask reached; a
    /// slot neither names matches nothing, and a moved thread stays moved.
    #[test]
    fn a_reseat_moves_only_the_thread_whose_slot_it_moved() {
        let reseat = |slot: &str| {
            let extra = format!(r#","target_slot":"{slot}","summary":"reseated lead to m1""#);
            about(T1, "human", "reseat", &extra)
        };
        let slotless = about(T1, "human", "reseat", r#","summary":"reseated lead to m1""#);
        let ask = asked("q");
        let mut thread = super::Thread::opened(&ask);
        thread.moved_by(&reseat("worker.0"));
        assert!(!thread.moved, "another slot");
        thread.moved_by(&slotless);
        assert!(!thread.moved, "a reseat that names no slot");
        thread.moved_by(&reseat("main"));
        assert!(thread.moved, "the slot the ask reached");
        thread.moved_by(&reseat("worker.0"));
        assert!(
            thread.moved,
            "a later reseat of another slot unmoves nothing"
        );
        let unrouted = about(T0, "console:local", "ask", r#","target":"lead""#);
        let mut thread = super::Thread::opened(&unrouted);
        thread.moved_by(&slotless);
        assert!(!thread.moved, "two missing slots are not equal");
    }

    /// Once a reseat moved the seat, a reply speaks as the profile the roster
    /// records now for the slot the ask reached; none recorded says so.
    #[test]
    fn a_moved_threads_speaker_is_the_roster_profile_or_unrecorded() {
        let seat = |slot: &str, profile: Option<&str>| Seat {
            slot: slot.to_owned(),
            name: "seat".to_owned(),
            profile: profile.map(str::to_owned),
        };
        let ask = asked("q");
        let mut thread = super::Thread::opened(&ask);
        let roster = [seat("worker.0", Some("w1")), seat("main", Some("m1"))];
        assert_eq!(thread.speaker(&roster), None, "never moved");
        thread.moved = true;
        assert_eq!(thread.speaker(&roster), Some("m1".to_owned()));
        let no_profile = [seat("worker.0", Some("w1")), seat("main", None)];
        assert_eq!(thread.speaker(&no_profile), Some("unrecorded".to_owned()));
        let other_seat = [seat("worker.0", Some("w1"))];
        assert_eq!(thread.speaker(&other_seat), Some("unrecorded".to_owned()));
        assert_eq!(thread.speaker(&[]), Some("unrecorded".to_owned()));
        let unrouted = about(T0, "console:local", "ask", r#","target":"lead""#);
        let mut thread = super::Thread::opened(&unrouted);
        thread.moved = true;
        assert_eq!(thread.speaker(&roster), Some("unrecorded".to_owned()));
    }

    /// A reply takes its place in the thread by position, and only an admitted
    /// one takes a place: the answer is 0, each admitted reply after it the
    /// next follow-up, late once the ask was closed, labelled once moved.
    #[test]
    fn only_an_admitted_reply_takes_a_place_in_its_thread() {
        use super::Reached;
        let (me, stale) = (caller("main", "%1", UUID), caller("main", "%2", UUID));
        let ask = asked("q");
        let seats = pair();
        let mut thread = super::Thread::opened(&ask);
        let reached = |thread: &mut super::Thread<'_>, fields: &str| {
            thread.replied(&answered(T1, fields, "x"), &seats)
        };
        let place = |follow_up, late, speaker: Option<&str>| {
            Ok(Reached {
                seat: "lead".to_owned(),
                follow_up,
                late,
                speaker: speaker.map(str::to_owned),
            })
        };
        assert_eq!(reached(&mut thread, &me), place(0, false, None));
        assert_eq!(
            reached(&mut thread, &stale),
            Err("stale pane".to_owned()),
            "not admitted"
        );
        assert_eq!(thread.replies, 1, "an unadmitted reply takes no place");
        thread.closed = true;
        assert_eq!(reached(&mut thread, &me), place(1, true, None));
        thread.moved = true;
        assert_eq!(
            reached(&mut thread, &me),
            place(2, true, Some("unrecorded"))
        );
        assert_eq!(thread.replies, 3);
    }

    /// A reply to a request the journal never opened is no answer, by name.
    #[test]
    fn a_reply_with_no_thread_is_no_answer() {
        let me = caller("main", "%1", UUID);
        let reply = answered(T1, &me, "x");
        let why = "no chat ask with this id in the journal";
        assert_eq!(super::reached(None, &reply, &pair()), Err(why.to_owned()));
        let ask = asked("q");
        let mut thread = super::Thread::opened(&ask);
        let reached = super::reached(Some(&mut thread), &reply, &pair());
        assert_eq!(reached.map(|reached| reached.follow_up), Ok(0));
    }
}
