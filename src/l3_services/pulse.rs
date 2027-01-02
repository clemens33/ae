//! The orchestrator's change pulse: the fleet facts that need its upkeep, the
//! set it was last told, and the block that tells it what changed since.
//!
//! An item is one fact the orchestrator keeps its topics, its desk and the
//! owner current about: a seat of another running session that declares
//! `waiting-user`, `blocked` or `done`, an internal wait past its ceiling, a
//! seat of the lead pair that waits on the orchestrator role, a request a seat
//! opened to the owner, a request the owner opened to a seat, a reply or
//! closure of a relay the orchestrator itself claimed, or a report a seat
//! recorded for it. A change line names seats and ids only, never a seat's own
//! words.
//! The watchdog compares the set it reads now with the set it last surfaced,
//! the NET change (lead ruling ae-20261208T134715Z-f025b1cd): a fact that
//! came and went between two turns leaves nothing stale and is never told.
//!
//! An item is a short key of fields joined by [`SEP`]. The stored set is
//! hostile input: [`parse_item`] admits only the shapes [`seat`], [`request`],
//! [`relay`], [`report`] and [`dialog`] build, and the checkpoint reader keeps a set
//! only when every item parses. Nothing here reads a clock or a file.

use std::collections::{BTreeMap, BTreeSet};

/// The field separator inside one item key.
pub const SEP: char = '\u{1f}';

/// The longest item key, in bytes; a longer one is damaged.
pub const MAX_ITEM_BYTES: usize = 320;

/// The longest `dialog` item key, in bytes: its ids are always whole.
pub const MAX_DIALOG_BYTES: usize = 512;

/// The most change lines one turn shows before its summary line.
pub const MAX_LINES: usize = 8;

/// The most sessions the summary line names before it sends the seat to the
/// whole fleet.
const MAX_NAMED: usize = 6;

/// The longest session or agent name an item carries.
const MAX_NAME_BYTES: usize = 128;

/// The longest request id an item carries.
const MAX_ID_BYTES: usize = 64;

/// The marker line's opening, directly after the watchdog's envelope line.
pub const TAG_OPEN: &str = "⟦ae:changes ";

/// The kind of seat fact an item records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SeatKind {
    /// The seat declares `waiting-user`.
    WaitingUser,
    /// The seat declares `blocked`.
    Blocked,
    /// The seat declares an internal `waiting-agent` past its ceiling.
    Ceiling,
    /// The seat declares `done`.
    Done,
    /// A seat of the lead pair waits on the orchestrator role, fresh or past
    /// its ceiling: the orchestrator is asked for a ruling.
    Orchestrator,
}

impl SeatKind {
    const fn token(self) -> &'static str {
        match self {
            Self::WaitingUser => "waiting-user",
            Self::Blocked => "blocked",
            Self::Ceiling => "ceiling",
            Self::Done => "done",
            Self::Orchestrator => "needs-orchestrator",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        match token {
            "waiting-user" => Some(Self::WaitingUser),
            "blocked" => Some(Self::Blocked),
            "ceiling" => Some(Self::Ceiling),
            "done" => Some(Self::Done),
            "needs-orchestrator" => Some(Self::Orchestrator),
            _ => None,
        }
    }

    /// Whether the item carries the digest of the seat's declared reason, so
    /// that a changed question on the same seat is a new fact.
    const fn has_detail(self) -> bool {
        matches!(self, Self::WaitingUser | Self::Blocked | Self::Orchestrator)
    }

    /// The kind a declared state stands for, when it is one the pulse tracks.
    #[must_use]
    pub fn of_state(state: &str) -> Option<Self> {
        match state {
            "waiting-user" => Some(Self::WaitingUser),
            "blocked" => Some(Self::Blocked),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

/// Which way a request runs between a seat and the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Direction {
    /// A seat asked the owner (a human sink).
    ToOwner,
    /// The owner asked a seat from the chat.
    FromOwner,
}

impl Direction {
    const fn token(self) -> &'static str {
        match self {
            Self::ToOwner => "to-owner",
            Self::FromOwner => "from-owner",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        match token {
            "to-owner" => Some(Self::ToOwner),
            "from-owner" => Some(Self::FromOwner),
            _ => None,
        }
    }
}

/// One parsed item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item<'a> {
    /// A seat fact; `detail` is the digest of the declared reason, or empty.
    Seat {
        session: &'a str,
        agent: &'a str,
        kind: SeatKind,
        detail: &'a str,
    },
    /// An unread relay answer or closure.
    Relay { id: &'a str, mark: &'a str },
    /// An open request between a seat and the owner.
    Request {
        session: &'a str,
        id: &'a str,
        direction: Direction,
    },
    /// A report a seat recorded for the orchestrator.
    Report {
        session: &'a str,
        agent: &'a str,
        id: &'a str,
    },
    /// An open dialog-stuck episode of a seat: its metadata alone, never
    /// the pane's text. `profile` is the [`crate::dialog::Profile`] token.
    Dialog {
        session: &'a str,
        agent: &'a str,
        pane: &'a str,
        profile: &'a str,
        cause: &'a str,
        frame: &'a str,
        episode: &'a str,
    },
}

impl<'a> Item<'a> {
    /// The session the item belongs to; a relay item names none.
    #[must_use]
    pub const fn session(&self) -> &'a str {
        match self {
            Self::Seat { session, .. }
            | Self::Request { session, .. }
            | Self::Report { session, .. }
            | Self::Dialog { session, .. } => session,
            Self::Relay { .. } => "",
        }
    }
}

fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A request or relay id safe to name in a change line.
pub(crate) fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn detail_ok(detail: &str) -> bool {
    detail.is_empty() || (detail.len() == 16 && detail.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The item of a seat fact, or `None` when a name is not of a shape a change
/// line may carry. `reason` is the seat's declared reason: a changed question
/// on the same seat is a new fact. A `done` seat carries no reason.
#[must_use]
pub fn seat(session: &str, agent: &str, kind: SeatKind, reason: &str) -> Option<String> {
    if !name_ok(session) || !name_ok(agent) {
        return None;
    }
    let detail = if kind.has_detail() {
        format!("{:016x}", fnv(reason.as_bytes()))
    } else {
        String::new()
    };
    Some(format!(
        "seat{SEP}{session}{SEP}{agent}{SEP}{}{SEP}{detail}",
        kind.token()
    ))
}

/// The item of an open request, or `None` when the session name or the id is
/// not of a shape a change line may carry.
#[must_use]
pub fn request(session: &str, id: &str, direction: Direction) -> Option<String> {
    if !name_ok(session) || !id_ok(id) {
        return None;
    }
    Some(format!(
        "req{SEP}{session}{SEP}{id}{SEP}{}",
        direction.token()
    ))
}

/// The item of a report, or `None` when a name is not of a shape a change
/// line may carry or `id` is not a report id
/// ([`crate::tracked::report_id_ok`]). At most
/// `6 + 3 + 2 * MAX_NAME_BYTES + 32` bytes, inside [`MAX_ITEM_BYTES`].
#[must_use]
pub fn report(session: &str, agent: &str, id: &str) -> Option<String> {
    (name_ok(session) && name_ok(agent) && crate::tracked::report_id_ok(id))
        .then(|| format!("report{SEP}{session}{SEP}{agent}{SEP}{id}"))
}

/// The told report items of `session` whose id is still a report row of its
/// journal: a report stays told while its row stands, so one that leaves the
/// window read now moves nothing and buys no turn.
#[must_use]
pub fn kept_reports(
    told: Option<&BTreeSet<String>>,
    session: &str,
    standing: &BTreeSet<&str>,
) -> BTreeSet<String> {
    told.into_iter()
        .flatten()
        .filter(|key| {
            matches!(
                parse_item(key),
                Some(Item::Report { session: of, id, .. }) if of == session && standing.contains(id)
            )
        })
        .cloned()
        .collect()
}

/// A relay reply or closure item.
#[must_use]
pub fn relay(id: &str, mark: &str) -> Option<String> {
    (id_ok(id) && relay_mark_ok(mark)).then(|| format!("relay{SEP}{id}{SEP}{mark}"))
}

fn relay_mark_ok(mark: &str) -> bool {
    matches!(mark, "cancelled" | "retired") || reply_mark(mark)
}

fn reply_mark(mark: &str) -> bool {
    mark.len() == 6 && mark.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The item `key` names, or `None` for any key [`seat`], [`request`],
/// [`relay`], [`report`] and [`dialog`] do not build.
#[must_use]
pub fn parse_item(key: &str) -> Option<Item<'_>> {
    if key.len() > MAX_DIALOG_BYTES {
        return None;
    }
    let fields: Vec<&str> = key.split(SEP).collect();
    if let [
        "dialog",
        session,
        agent,
        pane,
        profile,
        cause,
        frame,
        episode,
    ] = fields.as_slice()
    {
        return dialog_ok(session, agent, pane, profile, cause, frame, episode).then_some(
            Item::Dialog {
                session,
                agent,
                pane,
                profile,
                cause,
                frame,
                episode,
            },
        );
    }
    if key.len() > MAX_ITEM_BYTES {
        return None;
    }
    match fields.as_slice() {
        ["seat", session, agent, kind, detail] => {
            let kind = SeatKind::from_token(kind)?;
            let detail_shape = if kind.has_detail() {
                detail.len() == 16
            } else {
                detail.is_empty()
            };
            (name_ok(session) && name_ok(agent) && detail_ok(detail) && detail_shape).then_some(
                Item::Seat {
                    session,
                    agent,
                    kind,
                    detail,
                },
            )
        }
        ["req", session, id, direction] => {
            let direction = Direction::from_token(direction)?;
            (name_ok(session) && id_ok(id)).then_some(Item::Request {
                session,
                id,
                direction,
            })
        }
        ["relay", id, mark] => {
            (id_ok(id) && relay_mark_ok(mark)).then_some(Item::Relay { id, mark })
        }
        ["report", session, agent, id] => {
            (name_ok(session) && name_ok(agent) && crate::tracked::report_id_ok(id))
                .then_some(Item::Report { session, agent, id })
        }
        _ => None,
    }
}

/// What one session contributes to the set read now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sight {
    /// Read whole: these are its items now.
    Fresh(BTreeSet<String>),
    /// Its evidence is lost or partial: it keeps the items last surfaced.
    Carry,
    /// It is known to have stopped or ended: it has no items.
    Gone,
}

/// The set read now: each session's fresh items, the stored items of every
/// session whose evidence this read lost, and, when the inventory itself is
/// partial, the stored items of every session it did not list.
#[must_use]
pub fn current(
    stored: Option<&BTreeSet<String>>,
    sights: &BTreeMap<String, Sight>,
    inventory_complete: bool,
) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for sight in sights.values() {
        if let Sight::Fresh(items) = sight {
            set.extend(items.iter().cloned());
        }
    }
    for key in stored.into_iter().flatten() {
        let Some(item) = parse_item(key) else {
            continue;
        };
        if matches!(item, Item::Relay { .. }) {
            continue;
        }
        let keep = match sights.get(item.session()) {
            Some(Sight::Carry) => true,
            Some(Sight::Fresh(_) | Sight::Gone) => false,
            None => !inventory_complete,
        };
        if keep {
            set.insert(key.clone());
        }
    }
    set
}

/// The stored items of every session known to have ended: one this read saw
/// stopped, or, when the inventory is complete, one it no longer lists. They
/// leave the set without a change line (R4-3).
#[must_use]
pub fn retired(
    stored: Option<&BTreeSet<String>>,
    sights: &BTreeMap<String, Sight>,
    inventory_complete: bool,
) -> BTreeSet<String> {
    stored
        .into_iter()
        .flatten()
        .filter(|key| {
            parse_item(key).is_some_and(|item| {
                if matches!(item, Item::Relay { .. }) {
                    return false;
                }
                match sights.get(item.session()) {
                    Some(Sight::Gone) => true,
                    Some(Sight::Fresh(_) | Sight::Carry) => false,
                    None => inventory_complete,
                }
            })
        })
        .cloned()
        .collect()
}

/// The orchestrator's own relay evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnRelays {
    /// A complete own journal, with the unread keys it proves now and the
    /// ids it still claims. A told key stays while its id is claimed, even
    /// after the answer was read or the target disappeared.
    Fresh {
        /// Newly observed unread reply and closure keys.
        unread: BTreeSet<String>,
        /// Every relay id whose own attempt remains in the journal.
        claimed: BTreeSet<String>,
    },
    /// The own journal was lost.
    Carry,
    /// No relay evidence supplied.
    None,
}

/// What one cycle read of the pulse: the set last told, as the observation
/// read it, the set read now and the told items whose session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sighting {
    /// The set last told; `None` when none was ever told.
    pub told: Option<BTreeSet<String>>,
    /// The set read now.
    pub now: BTreeSet<String>,
    /// The told items of sessions known to have ended ([`retired`]).
    pub retired: BTreeSet<String>,
}

impl Sighting {
    /// One cycle's sighting over the stored set and each session's sight.
    #[must_use]
    pub fn read(
        told: Option<BTreeSet<String>>,
        sights: &BTreeMap<String, Sight>,
        inventory_complete: bool,
    ) -> Self {
        Self::read_with(told, sights, inventory_complete, OwnRelays::None)
    }

    /// One cycle's sighting, including own relay evidence.
    #[must_use]
    pub fn read_with(
        told: Option<BTreeSet<String>>,
        sights: &BTreeMap<String, Sight>,
        inventory_complete: bool,
        own: OwnRelays,
    ) -> Self {
        let mut now = current(told.as_ref(), sights, inventory_complete);
        let mut retired = retired(told.as_ref(), sights, inventory_complete);
        for key in told.iter().flatten() {
            let Some(Item::Relay { id, .. }) = parse_item(key) else {
                continue;
            };
            let keep = match &own {
                OwnRelays::Fresh { claimed, .. } => claimed.contains(id),
                OwnRelays::Carry => true,
                OwnRelays::None => false,
            };
            if keep {
                now.insert(key.clone());
            } else {
                retired.insert(key.clone());
            }
        }
        if let OwnRelays::Fresh { unread, .. } = own {
            now.extend(unread);
        }
        Self { told, now, retired }
    }

    /// The told set a change line is measured from: the retired items left
    /// out, so an ended session drops silently.
    fn shown(&self) -> BTreeSet<String> {
        self.told
            .iter()
            .flatten()
            .filter(|key| !self.retired.contains(*key))
            .cloned()
            .collect()
    }

    /// Whether the stored set must move: the set read now differs from the
    /// told set, retired items aside, or an ended session still holds items
    /// there. A retirement alone moves it under a turn without a change line,
    /// so a fact that later comes back is told again. An empty first read has
    /// nothing to tell.
    #[must_use]
    pub fn pending(&self) -> bool {
        !self.retired.is_empty() || self.shown() != self.now
    }

    /// A reply the orchestrator has yet to hear about. Closing a relay can wait.
    #[must_use]
    pub fn fresh_reply(&self) -> bool {
        self.now.iter().any(|key| {
            self.told.as_ref().is_none_or(|told| !told.contains(key))
                && matches!(parse_item(key), Some(Item::Relay { mark, .. }) if reply_mark(mark))
        })
    }

    /// The change block for this sighting, when anything changed.
    #[must_use]
    pub fn block(&self) -> Option<String> {
        self.page().block
    }

    /// The page this sighting shows: its change block and the set a turn that
    /// carries it claims as told.
    #[must_use]
    pub fn page(&self) -> Page {
        page_from(
            Some(&self.shown()),
            &self.now,
            &episodes(self.told.iter().flatten()),
        )
    }

    /// The set a turn that carries this pulse claims as told: the set read
    /// now, less the entered dialog items the page had no line for.
    #[must_use]
    pub fn claim(&self) -> BTreeSet<String> {
        self.page().claim
    }

    /// The hash a turn that carries this pulse is booked under: the claim,
    /// so two pages of one capped set hash apart.
    #[must_use]
    pub fn pulse_hash(&self, plain: &str) -> String {
        turn_hash(plain, &self.claim())
    }

    /// The hash a turn without the block is booked under: it reflects the
    /// set already told.
    #[must_use]
    pub fn plain_hash(&self, plain: &str) -> String {
        turn_hash(plain, self.told.as_ref().unwrap_or(&BTreeSet::new()))
    }
}

/// The `done` items of the lead-pair seats among `seats` (slot, name) of
/// `session`: the only `done` whose entry is news for the orchestrator.
#[must_use]
pub fn pair_done(session: &str, seats: &[(&str, &str)], lead_pair: bool) -> BTreeSet<String> {
    seats
        .iter()
        .filter(|(slot, _)| crate::roster::in_lead_pair(slot, lead_pair))
        .filter_map(|(_, name)| seat(session, name, SeatKind::Done, ""))
        .collect()
}

/// Whether every change line of this sighting is churn: a `done` that entered
/// or left, except the entry of a `done` item in `pair_done`. A sighting
/// without a change line is churn.
#[must_use]
pub fn churn_only(sighting: &Sighting, pair_done: &BTreeSet<String>) -> bool {
    let before = sighting.shown();
    let told = episodes(sighting.told.iter().flatten());
    visible_changes(&before, &sighting.now, &told).all(|(key, item, entered)| {
        let Item::Seat {
            kind: SeatKind::Done,
            ..
        } = item
        else {
            return false;
        };
        !entered || !pair_done.contains(key)
    })
}

/// Whether this sighting has change lines and each one only says that a seat
/// outside `pair_done` left `done`. Nobody acts on that, so it waits for a turn
/// that another change makes due.
#[must_use]
pub fn left_done_only(sighting: &Sighting, pair_done: &BTreeSet<String>) -> bool {
    let before = sighting.shown();
    let told = episodes(sighting.told.iter().flatten());
    churn_only(sighting, pair_done)
        && visible_changes(&before, &sighting.now, &told)
            .next()
            .is_some()
        && visible_changes(&before, &sighting.now, &told)
            .all(|(key, _, entered)| !entered && !pair_done.contains(key))
}

/// One pulse page: the change block and the set it claims as told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// The change block, when anything changed.
    pub block: Option<String>,
    /// The set this page claims as told.
    pub claim: BTreeSet<String>,
}

/// The item of an open dialog-stuck episode, or `None` when a field is not of
/// a shape a change line may carry. `profile` is the recorded profile or its
/// [`crate::dialog::Profile`] token; a key too long or unreadable is named so.
#[must_use]
pub fn dialog(
    session: &str,
    agent: &str,
    pane: &str,
    profile: &str,
    cause: &str,
    frame: &str,
    episode: &str,
) -> Option<String> {
    let profile = crate::dialog::Profile::of(Some(profile));
    let profile = profile.token();
    dialog_ok(session, agent, pane, profile, cause, frame, episode).then(|| {
        [
            "dialog", session, agent, pane, profile, cause, frame, episode,
        ]
        .join(&SEP.to_string())
    })
}

/// Whether every field of a `dialog` item is of its one shape.
fn dialog_ok(
    session: &str,
    agent: &str,
    pane: &str,
    profile: &str,
    cause: &str,
    frame: &str,
    episode: &str,
) -> bool {
    name_ok(session)
        && name_ok(agent)
        && crate::dialog::pane_ok(pane)
        && crate::dialog::Profile::parse(profile).is_some()
        && crate::dialog::Cause::parse(cause).is_some()
        && crate::dialog::frame_ok(frame)
        && crate::dialog::episode_ok(episode)
}

/// One change line's order: a seat nobody can read first, then what needs the
/// owner, the `done` churn last.
fn rank(item: &Item<'_>, entered: bool) -> u8 {
    match (item, entered) {
        (Item::Dialog { .. }, _) => 0,
        (Item::Relay { .. } | Item::Report { .. }, _) => 3,
        (
            Item::Seat {
                kind:
                    SeatKind::WaitingUser
                    | SeatKind::Blocked
                    | SeatKind::Ceiling
                    | SeatKind::Orchestrator,
                ..
            },
            true,
        ) => 1,
        (
            Item::Request {
                direction: Direction::ToOwner,
                ..
            },
            true,
        ) => 2,
        (
            Item::Request {
                direction: Direction::FromOwner,
                ..
            },
            true,
        ) => 4,
        (
            Item::Seat {
                kind:
                    SeatKind::WaitingUser
                    | SeatKind::Blocked
                    | SeatKind::Ceiling
                    | SeatKind::Orchestrator,
                ..
            },
            false,
        ) => 5,
        (Item::Request { .. }, false) => 6,
        (
            Item::Seat {
                kind: SeatKind::Done,
                ..
            },
            _,
        ) => 7,
    }
}

fn line(item: &Item<'_>, entered: bool) -> String {
    match item {
        // The names and the fresh id alone, never the text: it is the seat's
        // own. A report never leaves with a line, so only this one is built.
        Item::Report { session, agent, id } => {
            format!("{session}:{agent} reported {id}: run ae brief {session}")
        }
        Item::Relay { id, mark } => {
            let what = match *mark {
                "cancelled" | "retired" => format!("closed {mark}"),
                _ => "reply".to_owned(),
            };
            format!("relay {id} {what} unread: run relay --status {id}")
        }
        // The names alone, never the reason: the reason is the seat's own
        // text. Only the entered role line carries the words the charter
        // answers; the left one is true whether the wait ended or changed.
        Item::Seat {
            session,
            agent,
            kind,
            ..
        } => {
            let words = match kind {
                SeatKind::WaitingUser => "waiting-user",
                SeatKind::Blocked => "blocked",
                SeatKind::Ceiling => "waiting-agent past its ceiling",
                SeatKind::Done => "done",
                SeatKind::Orchestrator if entered => {
                    return format!(
                        "{session}:{agent} needs an orchestrator ruling: run ae brief {session}"
                    );
                }
                SeatKind::Orchestrator => {
                    return format!("{session}:{agent} orchestrator wait changed or ended");
                }
            };
            let verb = if entered { "entered" } else { "left" };
            format!("{session}:{agent} {verb} {words}")
        }
        Item::Request {
            session,
            id,
            direction,
        } => {
            let fate = if entered { "opened" } else { "closed" };
            match direction {
                Direction::ToOwner => format!("request {id} from {session} to the owner {fate}"),
                Direction::FromOwner => format!("request {id} from the owner to {session} {fate}"),
            }
        }
        // The metadata alone, never the pane's text, and only on entry: a
        // closed episode has no line.
        Item::Dialog {
            session,
            agent,
            pane,
            profile,
            cause,
            frame,
            episode,
        } => {
            let profile = crate::dialog::Profile::of(Some(profile));
            format!(
                "dialog: {session}:{agent} pane {pane} profile {} cause {cause} frame {frame} episode {episode} — inspect: ae @{session} peek {agent}; hand it to the owner",
                profile.words()
            )
        }
    }
}

/// The change block a turn carries for the move from `surfaced` (the set last
/// told, `None` when none was ever told) to `now`: the marker line, at most
/// [`MAX_LINES`] change lines in their order and one summary line for the
/// rest. `None` when nothing changed. A first turn tells every item as entered.
#[must_use]
#[cfg(test)]
pub fn block(surfaced: Option<&BTreeSet<String>>, now: &BTreeSet<String>) -> Option<String> {
    page(surfaced, now).block
}

/// The page a turn carries for the move from `surfaced` to `now`: the
/// change block and the set the turn claims as told. Every item but an entered
/// `dialog` item without a line is claimed, so a capped dialog stays owed
/// and the next pulse names it whole.
#[must_use]
#[cfg(test)]
pub fn page(surfaced: Option<&BTreeSet<String>>, now: &BTreeSet<String>) -> Page {
    page_from(surfaced, now, &episodes(surfaced.into_iter().flatten()))
}

/// The episode ids of the dialog items among `keys`.
fn episodes<'a>(keys: impl IntoIterator<Item = &'a String>) -> BTreeSet<&'a str> {
    keys.into_iter()
        .filter_map(|key| match parse_item(key) {
            Some(Item::Dialog { episode, .. }) => Some(episode),
            _ => None,
        })
        .collect()
}

/// The same visible changes drive spacing and rendering, before the line cap.
fn visible_changes<'a>(
    before: &'a BTreeSet<String>,
    now: &'a BTreeSet<String>,
    told: &'a BTreeSet<&str>,
) -> impl Iterator<Item = (&'a String, Item<'a>, bool)> {
    [(now, before, true), (before, now, false)]
        .into_iter()
        .flat_map(move |(set, other, entered)| {
            set.difference(other).filter_map(move |key| {
                let item = parse_item(key)?;
                match item {
                    Item::Dialog { .. } | Item::Relay { .. } | Item::Report { .. } if !entered => {
                        None
                    }
                    Item::Dialog { episode, .. } if told.contains(episode) => None,
                    _ => Some((key, item, entered)),
                }
            })
        })
}

/// The page for the move from `surfaced` to `now`, where a dialog item whose
/// episode is among `told` (the whole told set, an ended session's items
/// included) enters with no line: the same episode under a renamed session's
/// key is told once.
fn page_from(
    surfaced: Option<&BTreeSet<String>>,
    now: &BTreeSet<String>,
    told: &BTreeSet<&str>,
) -> Page {
    let empty = BTreeSet::new();
    let before = surfaced.unwrap_or(&empty);
    let mut changes = Vec::new();
    for (key, item, entered) in visible_changes(before, now, told) {
        changes.push((
            rank(&item, entered),
            item.session(),
            key.clone(),
            line(&item, entered),
            matches!(item, Item::Dialog { .. }),
        ));
    }
    let mut claim = now.clone();
    if changes.is_empty() {
        return Page { block: None, claim };
    }
    changes.sort();
    for (_, _, key, _, owed) in changes.iter().skip(MAX_LINES) {
        if *owed {
            claim.remove(key);
        }
    }
    Page {
        block: Some(render(&changes)),
        claim,
    }
}

/// The marker line, the shown change lines and the summary of the rest.
fn render(changes: &[(u8, &str, String, String, bool)]) -> String {
    let total = changes.len();
    let mut lines = vec![format!("{TAG_OPEN}{total}⟧")];
    lines.extend(
        changes
            .iter()
            .take(MAX_LINES)
            .map(|(_, _, _, text, _)| text.clone()),
    );
    let rest = &changes[MAX_LINES.min(total)..];
    if !rest.is_empty() {
        let sessions: BTreeSet<&str> = rest.iter().map(|(_, session, _, _, _)| *session).collect();
        let relays = sessions.contains("");
        let named: Vec<&str> = sessions
            .iter()
            .filter(|s| !s.is_empty())
            .take(MAX_NAMED)
            .copied()
            .collect();
        let others = sessions.len() - usize::from(relays) - named.len();
        let summary = if named.is_empty() {
            format!("+{} more: run `ae brief` for unread relays", rest.len())
        } else {
            let relay_remedy = if relays {
                "; run `ae brief` for unread relays"
            } else {
                ""
            };
            if others == 0 {
                format!(
                    "+{} more in {}: run `ae brief <session>` for each and reconcile{relay_remedy}",
                    rest.len(),
                    named.join(", ")
                )
            } else {
                format!(
                    "+{} more in {} and {others} other sessions: run `ae brief --all` and reconcile{relay_remedy}",
                    rest.len(),
                    named.join(", ")
                )
            }
        };
        lines.push(summary);
    }
    lines.join("\n")
}

/// The most seats the standing line names before it counts the rest.
const MAX_STANDING: usize = 5;

/// One seat that waits on the orchestrator role now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waiting<'a> {
    /// The seat's session.
    pub session: &'a str,
    /// The seat's agent name.
    pub agent: &'a str,
    /// How long ago it declared the wait; `None` when unknown.
    pub age_secs: Option<i64>,
}

/// The line an overview carries while seats wait on the orchestrator:
/// `waiting on you: <session>:<agent> <age>, …`, the longest wait first and an
/// unknown age last, ties by name, at most [`MAX_STANDING`] seats and then
/// ` and <n> more`. Names only, each of the shape a change line may carry;
/// `None` when no seat waits.
#[must_use]
pub fn standing(waits: &[Waiting<'_>]) -> Option<String> {
    let mut named: Vec<&Waiting<'_>> = waits
        .iter()
        .filter(|wait| name_ok(wait.session) && name_ok(wait.agent))
        .collect();
    if named.is_empty() {
        return None;
    }
    named.sort_by_key(|wait| {
        (
            wait.age_secs.is_none(),
            std::cmp::Reverse(wait.age_secs),
            wait.session,
            wait.agent,
        )
    });
    let shown: Vec<String> = named
        .iter()
        .take(MAX_STANDING)
        .map(|wait| {
            format!(
                "{}:{} {}",
                wait.session,
                wait.agent,
                crate::time::age(wait.age_secs)
            )
        })
        .collect();
    let rest = named.len() - shown.len();
    let more = if rest > 0 {
        format!(" and {rest} more")
    } else {
        String::new()
    };
    Some(format!("waiting on you: {}{more}", shown.join(", ")))
}

/// The digest of a whole set, independent of how it was built.
#[must_use]
pub fn digest(set: &BTreeSet<String>) -> u64 {
    let mut joined = Vec::new();
    for key in set {
        joined.extend_from_slice(key.as_bytes());
        joined.push(0x1e);
    }
    fnv(&joined)
}

/// The overview hash a turn is booked under: the overview's own semantic hash
/// with the digest of the set its body reflects folded into its fleet half.
/// The `NEEDS YOU` half stays, so [`crate::watchdog::needs_changed`] reads the
/// same set. A hash shorter than one digest is returned as it is.
#[must_use]
pub fn turn_hash(plain: &str, reflects: &BTreeSet<String>) -> String {
    let (Some(fleet), Some(needs)) = (plain.get(..16), plain.get(16..)) else {
        return plain.to_owned();
    };
    let mixed = fnv(format!("{fleet}{SEP}{:016x}", digest(reflects)).as_bytes());
    format!("{mixed:016x}{needs}")
}

/// FNV-1a 64 over `bytes`.
fn fnv(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[cfg(test)]
#[path = "pulse/needsorchb_pulse_spec.rs"]
mod needsorchb_pulse_spec;

#[cfg(test)]
#[path = "pulse/relaywake_pulse_spec.rs"]
mod relaywake_pulse_spec;

#[cfg(test)]
#[path = "pulse/sweepcalm_pulse_spec.rs"]
mod sweepcalm_pulse_spec;

#[cfg(test)]
#[path = "pulse/pulse_tests.rs"]
mod tests;
