//! The orchestrator's change pulse: the fleet facts that need its upkeep, the
//! set it was last told, and the block that tells it what changed since.
//!
//! An item is one fact the orchestrator keeps its topics, its desk and the
//! owner current about: a seat of another running session that declares
//! `waiting-user`, `blocked` or `done`, an internal wait past its ceiling, a
//! request a seat opened to the owner, or a request the owner opened to a seat.
//! The watchdog compares the set it reads now with the set it last surfaced,
//! the NET change (lead ruling ae-20261208T134715Z-f025b1cd): a fact that
//! came and went between two turns leaves nothing stale and is never told.
//!
//! An item is a short key of fields joined by [`SEP`]. The stored set is
//! hostile input: [`parse_item`] admits only the shapes [`seat`] and
//! [`request`] build, and the checkpoint reader keeps a set only when every
//! item parses. Nothing here reads a clock or a file.

use std::collections::{BTreeMap, BTreeSet};

/// The field separator inside one item key.
pub const SEP: char = '\u{1f}';

/// The longest item key, in bytes; a longer one is damaged.
pub const MAX_ITEM_BYTES: usize = 320;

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
}

impl SeatKind {
    const fn token(self) -> &'static str {
        match self {
            Self::WaitingUser => "waiting-user",
            Self::Blocked => "blocked",
            Self::Ceiling => "ceiling",
            Self::Done => "done",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        match token {
            "waiting-user" => Some(Self::WaitingUser),
            "blocked" => Some(Self::Blocked),
            "ceiling" => Some(Self::Ceiling),
            "done" => Some(Self::Done),
            _ => None,
        }
    }

    /// The declared state a seat holds for this kind, as a change line says it.
    const fn words(self) -> &'static str {
        match self {
            Self::WaitingUser => "waiting-user",
            Self::Blocked => "blocked",
            Self::Ceiling => "waiting-agent past its ceiling",
            Self::Done => "done",
        }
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
}

impl<'a> Item<'a> {
    /// The session the item belongs to.
    #[must_use]
    pub const fn session(&self) -> &'a str {
        match self {
            Self::Seat { session, .. } | Self::Request { session, .. } => session,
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

fn id_ok(id: &str) -> bool {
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
    let detail = match kind {
        SeatKind::WaitingUser | SeatKind::Blocked => format!("{:016x}", fnv(reason.as_bytes())),
        SeatKind::Ceiling | SeatKind::Done => String::new(),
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

/// A relay reply or closure item.
#[must_use]
pub fn relay(_id: &str, _mark: &str) -> Option<String> {
    None
}

/// The item `key` names, or `None` for any key [`seat`] and [`request`] do
/// not build.
#[must_use]
pub fn parse_item(key: &str) -> Option<Item<'_>> {
    if key.len() > MAX_ITEM_BYTES {
        return None;
    }
    let fields: Vec<&str> = key.split(SEP).collect();
    match fields.as_slice() {
        ["seat", session, agent, kind, detail] => {
            let kind = SeatKind::from_token(kind)?;
            let detail_shape = match kind {
                SeatKind::WaitingUser | SeatKind::Blocked => detail.len() == 16,
                SeatKind::Ceiling | SeatKind::Done => detail.is_empty(),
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
            parse_item(key).is_some_and(|item| match sights.get(item.session()) {
                Some(Sight::Gone) => true,
                Some(Sight::Fresh(_) | Sight::Carry) => false,
                None => inventory_complete,
            })
        })
        .cloned()
        .collect()
}

/// The orchestrator's own relay evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnRelays {
    /// A complete own journal.
    Fresh {
        unread: BTreeSet<String>,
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
        Self {
            now: current(told.as_ref(), sights, inventory_complete),
            retired: retired(told.as_ref(), sights, inventory_complete),
            told,
        }
    }

    /// One cycle's sighting, including own relay evidence.
    #[must_use]
    pub fn read_with(
        told: Option<BTreeSet<String>>,
        sights: &BTreeMap<String, Sight>,
        inventory_complete: bool,
        _own: OwnRelays,
    ) -> Self {
        Self::read(told, sights, inventory_complete)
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

    /// The change block for this sighting, when anything changed.
    #[must_use]
    pub fn block(&self) -> Option<String> {
        block(Some(&self.shown()), &self.now)
    }

    /// The hash a turn that carries this pulse is booked under.
    #[must_use]
    pub fn pulse_hash(&self, plain: &str) -> String {
        turn_hash(plain, &self.now)
    }

    /// The hash a turn without the block is booked under: it reflects the
    /// set already told.
    #[must_use]
    pub fn plain_hash(&self, plain: &str) -> String {
        turn_hash(plain, self.told.as_ref().unwrap_or(&BTreeSet::new()))
    }
}

/// One change line's order: what needs the owner first, the `done` churn last.
fn rank(item: &Item<'_>, entered: bool) -> u8 {
    match (item, entered) {
        (Item::Relay { .. }, _) => 2,
        (
            Item::Seat {
                kind: SeatKind::WaitingUser | SeatKind::Blocked | SeatKind::Ceiling,
                ..
            },
            true,
        ) => 0,
        (
            Item::Request {
                direction: Direction::ToOwner,
                ..
            },
            true,
        ) => 1,
        (
            Item::Request {
                direction: Direction::FromOwner,
                ..
            },
            true,
        ) => 2,
        (
            Item::Seat {
                kind: SeatKind::WaitingUser | SeatKind::Blocked | SeatKind::Ceiling,
                ..
            },
            false,
        ) => 3,
        (Item::Request { .. }, false) => 4,
        (
            Item::Seat {
                kind: SeatKind::Done,
                ..
            },
            _,
        ) => 5,
    }
}

fn line(item: &Item<'_>, entered: bool) -> String {
    match item {
        Item::Relay { .. } => String::new(),
        Item::Seat {
            session,
            agent,
            kind,
            ..
        } => {
            let verb = if entered { "entered" } else { "left" };
            format!("{session}:{agent} {verb} {}", kind.words())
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
    }
}

/// The change block a turn carries for the move from `surfaced` (the set last
/// told, `None` when none was ever told) to `now`: the marker line, at most
/// [`MAX_LINES`] change lines in their order and one summary line for the
/// rest. `None` when nothing changed. A first turn tells every item as entered.
#[must_use]
pub fn block(surfaced: Option<&BTreeSet<String>>, now: &BTreeSet<String>) -> Option<String> {
    let empty = BTreeSet::new();
    let before = surfaced.unwrap_or(&empty);
    let mut changes: Vec<(u8, &str, String, String)> = Vec::new();
    for (set, other, entered) in [(now, before, true), (before, now, false)] {
        for key in set.difference(other) {
            let Some(item) = parse_item(key) else {
                continue;
            };
            changes.push((
                rank(&item, entered),
                item.session(),
                key.clone(),
                line(&item, entered),
            ));
        }
    }
    if changes.is_empty() {
        return None;
    }
    changes.sort();
    let total = changes.len();
    let mut lines = vec![format!("{TAG_OPEN}{total}⟧")];
    lines.extend(
        changes
            .iter()
            .take(MAX_LINES)
            .map(|(_, _, _, text)| text.clone()),
    );
    let rest = &changes[MAX_LINES.min(total)..];
    if !rest.is_empty() {
        let sessions: BTreeSet<&str> = rest.iter().map(|(_, session, _, _)| *session).collect();
        let named: Vec<&str> = sessions.iter().take(MAX_NAMED).copied().collect();
        let others = sessions.len() - named.len();
        lines.push(if others == 0 {
            format!(
                "+{} more in {}: run `ae brief <session>` for each and reconcile",
                rest.len(),
                named.join(", ")
            )
        } else {
            format!(
                "+{} more in {} and {others} other sessions: run `ae brief --all` and reconcile",
                rest.len(),
                named.join(", ")
            )
        });
    }
    Some(lines.join("\n"))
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
#[path = "pulse/relaywake_pulse_spec.rs"]
mod relaywake_pulse_spec;

#[cfg(test)]
#[path = "pulse/pulse_tests.rs"]
mod tests;
