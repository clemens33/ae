//! Task records: one per spawn assignment, joined to the producer seat's
//! configured launch facts, with the class the spawner gave it and the outcome
//! its first closure decides.
//!
//! Pure: parsed journal records in, records out, no IO and no clock. Inclusion
//! is decided by journal POSITION (append order); a timestamp only dates a
//! record. Segment 1 is the `worker-birth` whose `birth` is the opening's
//! [`ASSIGN_LAUNCH`]. A later segment is a [`SEAT_LAUNCH`] fact that chains from
//! the current launch of the same session and slot and that a start attempt
//! (`conversation-*`) of its new launch ACTIVATES inside the task window. The
//! facts are configured launch flags, never what a vendor served.
//!
//! The class is the opening's own [`ASSIGN_ROLE`] and [`ASSIGN_SIZE`]; nothing
//! guesses it. A served model comes only from an `observed` `worker-fact` of the
//! task's birth, inside the window, whose start key names the launch of the
//! segment in force at its position. A segment is in force until a start of
//! another launch, so after competing moves or a start no record names, later
//! facts count nowhere. The birth id outlives every reseat, so a fact without a
//! start key proves no launch and counts for no segment.
//!
//! The outcome is the first closure [`crate::requests::ledger::request_closures`]
//! reports: a reply is `done`, a withdrawal and an explicit `--drop-owed` are
//! `cancelled` with their reason, a bare retirement of either end is
//! `unfinished`. With no closure a registered session's task is `open`, and an
//! ended session's task is `unfinished` with no terminal time.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::archive::is_canonical_uuid;
use crate::events::{ASSIGN, Event, RETIRE_REQUEST, SessionKey};
use crate::json::Value;
use crate::time::Timestamp;

/// A reseat's durable fact about the launch it publishes.
pub const SEAT_LAUNCH: &str = "seat-launch";
/// The `assign` member naming the new seat's first launch id: the birth it
/// joins. Outside `events::KNOWN_KEYS`, so no request reader sees it.
pub const ASSIGN_LAUNCH: &str = "assign_launch";
/// The `assign` member naming the task's [`Role`], written only when the spawn
/// was given one. Outside `events::KNOWN_KEYS` like [`ASSIGN_LAUNCH`].
pub const ASSIGN_ROLE: &str = "assign_role";
/// The same for the task's [`Size`].
pub const ASSIGN_SIZE: &str = "assign_size";
/// Every member this module reads off an `assign`.
pub(crate) const ASSIGN_MEMBERS: [&str; 3] = [ASSIGN_LAUNCH, ASSIGN_ROLE, ASSIGN_SIZE];
/// The report word of an unnamed class. No flag and no journal member says it.
const UNCLASSIFIED: &str = "unclassified";

/// What a task asks of its seat, as the spawner said. Declared in report order,
/// the unclassified last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Build,
    Review,
    Navigate,
    Chore,
    Research,
    Judge,
    #[default]
    Unclassified,
}

impl Role {
    /// Every role a flag and the journal may name, in report order.
    pub const NAMED: [Self; 6] = [
        Self::Build,
        Self::Review,
        Self::Navigate,
        Self::Chore,
        Self::Research,
        Self::Judge,
    ];

    /// The role's report word.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Review => "review",
            Self::Navigate => "navigate",
            Self::Chore => "chore",
            Self::Research => "research",
            Self::Judge => "judge",
            Self::Unclassified => UNCLASSIFIED,
        }
    }

    /// The role `word` names, when it is one of [`Self::NAMED`], spelled so.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Self::NAMED.into_iter().find(|role| role.word() == word)
    }
}

/// How large the spawner said a task is. Declared in report order, the
/// unclassified last.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Size {
    S,
    M,
    L,
    #[default]
    Unclassified,
}

impl Size {
    /// Every size a flag and the journal may name, in report order.
    pub const NAMED: [Self; 3] = [Self::S, Self::M, Self::L];

    /// The size's report word.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::S => "S",
            Self::M => "M",
            Self::L => "L",
            Self::Unclassified => UNCLASSIFIED,
        }
    }

    /// The size `word` names, when it is one of [`Self::NAMED`], spelled so.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Self::NAMED.into_iter().find(|size| size.word() == word)
    }
}

/// The class `member` of the opening names: exactly one spelling of a word
/// `parse` admits, else unclassified. A bad member costs its own axis only.
fn class_of<T: Default>(opening: &Event, member: &str, parse: fn(&str) -> Option<T>) -> T {
    opening
        .birth
        .as_ref()
        .and_then(|raw| raw.text(member).ok().flatten())
        .and_then(|word| parse(&word))
        .unwrap_or_default()
}

/// The fact's own version member.
const SEAT_VERSION: &str = "seat_v";
/// The fact version this core reads and writes.
pub const SEAT_V: i64 = 1;
/// The new launch id.
const LAUNCH: &str = "seat_launch";
/// The replaced launch id.
const PRIOR: &str = "seat_prior_launch";
const MODEL: &str = "seat_model";
const MODEL_UNPROVED: &str = "seat_model_unproved";
const EFFORT: &str = "seat_effort";
const EFFORT_UNPROVED: &str = "seat_effort_unproved";
/// Every member a [`SEAT_LAUNCH`] fact carries besides its envelope.
pub(crate) const SEAT_MEMBERS: [&str; 10] = [
    SEAT_VERSION,
    LAUNCH,
    PRIOR,
    "seat_tool",
    "seat_client",
    "seat_profile",
    MODEL,
    MODEL_UNPROVED,
    EFFORT,
    EFFORT_UNPROVED,
];

/// One configured launch flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flag {
    /// The value as written: an alias stays an alias.
    Value(String),
    /// A closed reason word: the command proves neither a value nor absence.
    Unproved(String),
    /// The command carries no such flag.
    Absent,
    /// No readable fact.
    Unknown,
}

impl Flag {
    /// The value, when the flag has one.
    #[must_use]
    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Value(value) => Some(value),
            _ => None,
        }
    }

    /// The flag's state word for a report.
    #[must_use]
    pub const fn state(&self) -> &'static str {
        match self {
            Self::Value(_) => "value",
            Self::Unproved(_) => "unproved",
            Self::Absent => "absent",
            Self::Unknown => "unknown",
        }
    }

    fn of(value: Result<Option<String>, ()>, unproved: Result<Option<String>, ()>) -> Self {
        match (value, unproved) {
            (Ok(Some(value)), Ok(None)) => Self::Value(value),
            (Ok(None), Ok(Some(word))) if crate::birth::UNPROVED_WORDS.contains(&word.as_str()) => {
                Self::Unproved(word)
            }
            (Ok(None), Ok(None)) => Self::Absent,
            _ => Self::Unknown,
        }
    }
}

/// What an `observed` fact says one launch served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    pub model: String,
    /// The writer's word for where it saw the model, when it says.
    pub source: Option<String>,
}

/// The configured facts of one launch of the producer seat, and what was
/// observed of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// The launch id, when known.
    pub launch: Option<String>,
    pub profile: Option<String>,
    pub tool: Option<String>,
    pub model: Flag,
    pub effort: Flag,
    /// The latest observation that counts for this launch.
    pub served: Option<Served>,
}

impl Segment {
    const fn unknown(launch: Option<String>) -> Self {
        Self {
            launch,
            profile: None,
            tool: None,
            model: Flag::Unknown,
            effort: Flag::Unknown,
            served: None,
        }
    }
}

/// How a task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Done,
    Cancelled,
    Unfinished,
    Open,
}

impl Outcome {
    /// The outcome's report word.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Cancelled => "cancelled",
            Self::Unfinished => "unfinished",
            Self::Open => "open",
        }
    }
}

/// What ended an unfinished task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The producer seat was retired without a reply.
    Producer,
    /// The spawner seat was retired.
    Spawner,
    /// The session ended with the task still open.
    Session,
}

impl Ended {
    /// The report word.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Producer => "producer-retired",
            Self::Spawner => "spawner-retired",
            Self::Session => "session-ended",
        }
    }
}

/// One task record. No task or reply text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// The assignment id.
    pub id: String,
    /// The spawner's display name.
    pub spawner: String,
    /// The producer seat's display name and slot.
    pub producer: String,
    pub slot: String,
    /// The class the opening names.
    pub role: Role,
    pub size: Size,
    pub opened: Timestamp,
    /// The closing record's time; `None` while open or when censored.
    pub terminal: Option<Timestamp>,
    pub outcome: Outcome,
    /// The withdrawal or drop reason, flattened and capped.
    pub reason: Option<String>,
    pub ended: Option<Ended>,
    /// Segment 1 first; never empty.
    pub segments: Vec<Segment>,
    /// A chained fact went unactivated or ambiguous, or an unmatched start
    /// attempt of the producer fell inside the window.
    pub incomplete: bool,
}

impl Task {
    /// The whole seconds from opening to closure, when the closure has a time
    /// that is not before the opening.
    #[must_use]
    pub fn duration(&self) -> Option<i64> {
        let end = self.terminal?;
        let seconds = self.opened.seconds_until(end);
        (seconds >= 0).then_some(seconds)
    }

    /// Whether the closure time lies before the opening.
    #[must_use]
    pub fn clock_skewed(&self) -> bool {
        self.terminal
            .is_some_and(|end| self.opened.seconds_until(end) < 0)
    }
}

/// Whether the journal the records came from belongs to an ended session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A registered session, running or stopped.
    Registered,
    /// A proved ended archive.
    Ended,
}

/// One decoded seat-launch fact.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Move {
    session: String,
    slot: String,
    prior: String,
    segment: Segment,
}

/// The launch id `event` names as its [`ASSIGN_LAUNCH`], when exactly one
/// spelling passes the id grammar.
#[must_use]
pub fn assign_launch(event: &Event) -> Option<String> {
    if event.action != ASSIGN {
        return None;
    }
    event
        .birth
        .as_ref()?
        .text(ASSIGN_LAUNCH)
        .ok()
        .flatten()
        .filter(|id| is_canonical_uuid(id))
}

fn decode_move(event: &Event) -> Option<Move> {
    if event.action != SEAT_LAUNCH {
        return None;
    }
    let raw = event.birth.as_ref()?;
    let id = |key: &str| {
        raw.text(key)
            .ok()
            .flatten()
            .filter(|id| is_canonical_uuid(id))
    };
    let session = event
        .target_session_id
        .value()
        .filter(|id| crate::events::is_session_id(id))?;
    let slot = event.target_slot.value().filter(|slot| !slot.is_empty())?;
    let (launch, prior) = (id(LAUNCH)?, id(PRIOR)?);
    let supported = raw.int(SEAT_VERSION) == Some(SEAT_V);
    let text = |key: &str| {
        if supported {
            raw.text(key).ok().flatten()
        } else {
            None
        }
    };
    let flag = |value: &str, unproved: &str| {
        if supported {
            Flag::of(raw.text(value), raw.text(unproved))
        } else {
            Flag::Unknown
        }
    };
    Some(Move {
        session: session.to_owned(),
        slot: slot.to_owned(),
        prior,
        segment: Segment {
            launch: Some(launch),
            profile: text("seat_profile"),
            tool: text("seat_tool"),
            model: flag(MODEL, MODEL_UNPROVED),
            effort: flag(EFFORT, EFFORT_UNPROVED),
            served: None,
        },
    })
}

/// A start attempt whose route is whole: the session's name and id and the
/// slot are on the record, and the slot is the one its start key names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Attempt {
    session: String,
    slot: String,
    launch: String,
}

fn start_attempt(event: &Event) -> Option<Attempt> {
    let record = crate::conversation::decode(event)?.ok()?;
    let session = event.target_session_id.value()?;
    let slot = event.target_slot.value()?;
    event.target_session.value()?;
    let mut key = record.start_key.split(':');
    let (named, launch) = (key.next()?, key.next()?);
    (named == slot).then(|| Attempt {
        session: session.to_owned(),
        slot: slot.to_owned(),
        launch: launch.to_owned(),
    })
}

/// One observation of a launch: the launch its start key proves it saw, and
/// what it saw.
struct Sighting {
    launch: String,
    served: Served,
}

/// A supported `observed` fact that names its session and a model and carries a
/// start key of its own slot: the producer route, the birth and the sighting.
fn sighting(event: &Event) -> Option<(Route, String, Sighting)> {
    let Some(Ok(crate::birth::Record::Fact(fact))) = crate::birth::decode(event) else {
        return None;
    };
    if fact.kind != crate::birth::OBSERVED {
        return None;
    }
    let slot = event.target_slot.value()?;
    let start = fact
        .start
        .filter(|key| crate::conversation::start_key(key))?;
    let mut key = start.split(':');
    let (named, launch) = (key.next()?, key.next()?);
    if named != slot {
        return None;
    }
    let seen = Sighting {
        launch: launch.to_owned(),
        served: Served {
            model: fact.observed_model?,
            source: fact.observed_source,
        },
    };
    Some(((fact.session?, slot.to_owned()), fact.birth, seen))
}

/// Every birth certificate of `events`, keyed by its session id and birth id,
/// in one pass; the first certificate of a key is the one a task joins.
fn birth_index(events: &[Event]) -> HashMap<(String, String), Segment> {
    let mut births = HashMap::new();
    for event in events {
        let Some(Ok(crate::birth::Record::Birth(birth))) = crate::birth::decode(event) else {
            continue;
        };
        let Some(session) = birth.session.clone() else {
            continue;
        };
        let flag = |value: Option<String>, unproved: Option<String>| match (value, unproved) {
            (Some(value), None) => Flag::Value(value),
            (None, Some(word)) => Flag::Unproved(word),
            (None, None) => Flag::Absent,
            (Some(_), Some(_)) => Flag::Unknown,
        };
        births
            .entry((session, birth.birth.clone()))
            .or_insert_with(|| Segment {
                launch: Some(birth.birth),
                profile: birth.profile,
                tool: birth.tool,
                model: flag(birth.model, birth.model_unproved),
                effort: flag(birth.effort, birth.effort_unproved),
                served: None,
            });
    }
    births
}

/// The positions of one task's records: what makes its unit whole for the
/// resume trim.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unit {
    /// The opening.
    pub opening: usize,
    /// The first closing record, when there is one.
    pub closing: Option<usize>,
    /// The start attempts that activate its later segments.
    pub activations: Vec<usize>,
    /// Every start attempt of the producer's route inside the window: the
    /// activations and each unmatched or competing one, the first launch's
    /// own starts included, the records the
    /// attribution was judged by. The trim keeps them with the task, so a
    /// task it read as incomplete never turns complete for lack of them.
    pub witnesses: Vec<usize>,
}

/// One task with the positions it was read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub task: Task,
    pub unit: Unit,
}

/// One producer route: a session id and a slot.
type Route = (String, String);

/// The reseat facts, start attempts and observations of one producer route,
/// indexed once, every list in append order.
#[derive(Default)]
struct RouteIndex {
    /// The facts, by the launch each replaces.
    facts: HashMap<String, Vec<(usize, Move)>>,
    /// The start attempts' positions, by the launch each starts.
    launches: HashMap<String, Vec<usize>>,
    /// Every start attempt and the launch it starts.
    starts: Vec<(usize, String)>,
    /// The observations, by the birth each names.
    sightings: HashMap<String, Vec<(usize, Sighting)>>,
}

/// Every assignment of `events` as a task, in opening order. `session` keys
/// the request closures; `source` decides what an unclosed task is.
///
/// One pass indexes the birth certificates, and the reseat facts, start
/// attempts and observations by producer route and launch or birth, so a task
/// reads only its own route inside its own window, and each chain step is a
/// lookup.
#[must_use]
pub fn fold(events: &[Event], session: SessionKey<'_>, source: Source) -> Vec<Read> {
    let position: HashMap<*const Event, usize> = events
        .iter()
        .enumerate()
        .map(|(at, event)| (std::ptr::from_ref(event), at))
        .collect();
    let mut closes: HashMap<usize, usize> = HashMap::new();
    for (at, opening) in crate::requests::ledger::request_closures(events, session) {
        if let Some(opened) = position.get(&std::ptr::from_ref(opening)) {
            closes.entry(*opened).or_insert(at);
        }
    }
    // The newest opening of an id is the request; an older one is replaced.
    let mut newest: BTreeMap<&str, usize> = BTreeMap::new();
    let mut routes: HashMap<Route, RouteIndex> = HashMap::new();
    for (at, event) in events.iter().enumerate() {
        if event.action == ASSIGN
            && let Some(id) = event.reference.as_deref()
        {
            newest.insert(id, at);
        } else if let Some(fact) = decode_move(event) {
            let route = routes
                .entry((fact.session.clone(), fact.slot.clone()))
                .or_default();
            route
                .facts
                .entry(fact.prior.clone())
                .or_default()
                .push((at, fact));
        } else if let Some(attempt) = start_attempt(event) {
            let route = routes.entry((attempt.session, attempt.slot)).or_default();
            route
                .launches
                .entry(attempt.launch.clone())
                .or_default()
                .push(at);
            route.starts.push((at, attempt.launch));
        } else if let Some((route, birth, seen)) = sighting(event) {
            let route = routes.entry(route).or_default();
            route.sightings.entry(birth).or_default().push((at, seen));
        }
    }
    let births = birth_index(events);
    let none = RouteIndex::default();
    let mut openings: Vec<usize> = newest.into_values().collect();
    openings.sort_unstable();
    openings
        .into_iter()
        .filter_map(|at| {
            let opening = events.get(at)?;
            let route = (
                opening
                    .target_session_id
                    .value()
                    .unwrap_or_default()
                    .to_owned(),
                opening.target_slot.value().unwrap_or_default().to_owned(),
            );
            let window = Window {
                opening: at,
                end: closes.get(&at).copied().unwrap_or(events.len()),
                route: routes.get(&route).unwrap_or(&none),
            };
            read_one(events, &window, &births, source)
        })
        .collect()
}

/// One task's window: the positions strictly between its opening and its
/// first closure (the journal's end while open), over its producer route.
struct Window<'a> {
    opening: usize,
    end: usize,
    route: &'a RouteIndex,
}

/// The later segments a window admits, and what it saw on the way.
#[derive(Default)]
struct Chain {
    segments: Vec<Segment>,
    activations: Vec<usize>,
    /// Every launch id the chain admitted or a candidate named.
    known: HashSet<String>,
    incomplete: bool,
}

/// The part of `records` (in append order) strictly after `after` and before
/// `end`.
fn between<T>(records: &[(usize, T)], after: usize, end: usize) -> &[(usize, T)] {
    let low = records.partition_point(|(pos, _)| *pos <= after);
    let high = records.partition_point(|(pos, _)| *pos < end);
    records.get(low..high.max(low)).unwrap_or_default()
}

/// The first of `positions` (in append order) strictly after `after` and
/// before `end`.
fn first_between(positions: &[usize], after: usize, end: usize) -> Option<usize> {
    let low = positions.partition_point(|pos| *pos <= after);
    positions.get(low).copied().filter(|pos| *pos < end)
}

impl Window<'_> {
    /// The route's start attempts inside the window.
    fn starts(&self) -> &[(usize, String)] {
        between(&self.route.starts, self.opening, self.end)
    }

    /// Give each segment the latest observation of `birth` that names its
    /// launch while that launch is in force: from where the segment begins
    /// (the opening, then `activations`) until a start attempt of any other
    /// launch. That start is the next segment's, or one after which the
    /// running launch is unknown.
    fn observe(&self, birth: Option<&str>, activations: &[usize], segments: &mut [Segment]) {
        let Some(sightings) = birth.and_then(|birth| self.route.sightings.get(birth)) else {
            return;
        };
        let begins = std::iter::once(self.opening).chain(activations.iter().copied());
        for (segment, begin) in segments.iter_mut().zip(begins) {
            let Some(launch) = segment.launch.as_deref() else {
                continue;
            };
            let end = between(&self.route.starts, begin, self.end)
                .iter()
                .find(|(_, started)| started != launch)
                .map_or(self.end, |(at, _)| *at);
            segment.served = between(sightings, begin, end)
                .iter()
                .rev()
                .find(|(_, seen)| seen.launch == launch)
                .map(|(_, seen)| seen.served.clone());
        }
    }

    /// Follow the launch chain from `first`. Each step takes the facts that
    /// replace the current launch, appended after the previous activation; the
    /// one a later start attempt activates is the next segment. None activated
    /// while one exists, several activated, or a launch id the chain already
    /// admitted: incomplete, and nothing more is guessed. Positions only grow,
    /// so the walk ends.
    fn chain(&self, first: Option<&str>) -> Chain {
        let mut chain = Chain::default();
        let Some(first) = first else {
            return chain;
        };
        chain.known.insert(first.to_owned());
        let mut admitted = HashSet::from([first.to_owned()]);
        let mut after = self.opening;
        let mut current = first.to_owned();
        loop {
            let facts = self
                .route
                .facts
                .get(&current)
                .map_or(&[][..], Vec::as_slice);
            let candidates = between(facts, after, self.end);
            if candidates.is_empty() {
                return chain;
            }
            for (_, fact) in candidates {
                chain.known.extend(fact.segment.launch.clone());
            }
            let activated: Vec<(&Move, usize)> = candidates
                .iter()
                .filter_map(|(pos, fact)| {
                    let next = fact.segment.launch.as_deref()?;
                    let starts = self.route.launches.get(next)?;
                    first_between(starts, *pos, self.end).map(|start| (fact, start))
                })
                .collect();
            let [(fact, start)] = activated.as_slice() else {
                chain.incomplete = true;
                return chain;
            };
            let Some(next) = fact.segment.launch.clone() else {
                chain.incomplete = true;
                return chain;
            };
            if !admitted.insert(next.clone()) {
                chain.incomplete = true;
                return chain;
            }
            chain.activations.push(*start);
            chain.segments.push(fact.segment.clone());
            after = *start;
            current = next;
        }
    }
}

fn read_one(
    events: &[Event],
    window: &Window<'_>,
    births: &HashMap<(String, String), Segment>,
    source: Source,
) -> Option<Read> {
    let at = window.opening;
    let opening = events.get(at)?;
    let id = opening.reference.clone()?;
    let slot = opening.target_slot.value().unwrap_or_default().to_owned();
    let session = opening.target_session_id.value().unwrap_or_default();
    let launch = assign_launch(opening);
    let first = launch
        .as_ref()
        .and_then(|launch| births.get(&(session.to_owned(), launch.clone())))
        .cloned()
        .unwrap_or_else(|| Segment::unknown(launch.clone()));
    let closing = (window.end < events.len()).then_some(window.end);
    let mut chain = window.chain(launch.as_deref());
    let mut segments = vec![first];
    segments.append(&mut chain.segments);
    let unmatched = window
        .starts()
        .iter()
        .any(|(_, launch)| !chain.known.contains(launch));
    let incomplete = chain.incomplete || unmatched;
    let activations = chain.activations;
    window.observe(launch.as_deref(), &activations, &mut segments);
    let witnesses = window.starts().iter().map(|(start, _)| *start).collect();
    let (outcome, terminal, reason, ended) = match closing.and_then(|pos| events.get(pos)) {
        Some(close) => {
            let reason = close.summary.as_deref().map(crate::state::summary_of);
            match close.action.as_str() {
                "reply" => (Outcome::Done, Some(close.ts), None, None),
                "cancel" | RETIRE_REQUEST => (Outcome::Cancelled, Some(close.ts), reason, None),
                _ => {
                    let by = if close.target_slot.value() == Some(slot.as_str()) {
                        Ended::Producer
                    } else {
                        Ended::Spawner
                    };
                    (Outcome::Unfinished, Some(close.ts), None, Some(by))
                }
            }
        }
        None => match source {
            Source::Registered => (Outcome::Open, None, None, None),
            Source::Ended => (Outcome::Unfinished, None, None, Some(Ended::Session)),
        },
    };
    Some(Read {
        task: Task {
            id,
            spawner: opening.actor.clone(),
            producer: opening.target.clone().unwrap_or_default(),
            slot,
            role: class_of(opening, ASSIGN_ROLE, Role::parse),
            size: class_of(opening, ASSIGN_SIZE, Size::parse),
            opened: opening.ts,
            terminal,
            outcome,
            reason: reason.filter(|text| !text.is_empty()),
            ended,
            segments,
            incomplete,
        },
        unit: Unit {
            opening: at,
            closing,
            activations,
            witnesses,
        },
    })
}

/// The seat a [`SEAT_LAUNCH`] fact names.
pub(crate) struct Seat<'a> {
    pub(crate) name: &'a str,
    pub(crate) slot: &'a str,
    /// The session's name.
    pub(crate) session: &'a str,
    /// The durable session id, empty when the meta records none.
    pub(crate) session_id: &'a str,
}

/// The [`SEAT_LAUNCH`] line, LF included: the seat, the new and the replaced
/// launch id, and the configured facts of the new launch. No summary, no
/// command, no path.
pub(crate) fn seat_launch_line(
    ts: Timestamp,
    actor: &str,
    seat: &Seat<'_>,
    (launch, prior): (&str, &str),
    configured: &crate::birth::Configured,
) -> String {
    let mut members = vec![
        ("ts", Value::Str(ts.to_string())),
        ("actor", Value::str(actor)),
        ("action", Value::str(SEAT_LAUNCH)),
        ("target", Value::str(seat.name)),
        ("target_slot", Value::str(seat.slot)),
    ];
    if !seat.session.is_empty() {
        members.push(("target_session", Value::str(seat.session)));
    }
    if !seat.session_id.is_empty() {
        members.push(("target_session_id", Value::str(seat.session_id)));
    }
    members.push((SEAT_VERSION, Value::Num(SEAT_V)));
    members.push((LAUNCH, Value::str(launch)));
    if !prior.is_empty() {
        members.push((PRIOR, Value::str(prior)));
    }
    members.push(("seat_tool", Value::str(configured.tool.as_str())));
    if let Some(client) = &configured.client {
        members.push(("seat_client", Value::str(client.as_str())));
    }
    members.push(("seat_profile", Value::str(configured.profile.as_str())));
    for (key, value) in [(MODEL, &configured.model), (EFFORT, &configured.effort)] {
        if let Some(value) = value {
            members.push((key, Value::str(value.as_str())));
        }
    }
    for (key, word) in [
        (MODEL_UNPROVED, configured.model_unproved),
        (EFFORT_UNPROVED, configured.effort_unproved),
    ] {
        if let Some(word) = word {
            members.push((key, Value::str(word)));
        }
    }
    let mut line = Value::obj(members).render();
    line.push('\n');
    line
}

/// The resume trim's analytic pass: which of `dropped` to keep for task
/// history, given what every other rule already keeps (`kept`, one flag per
/// dropped line) and the room the operational hold left (`budget` lines).
///
/// First the start-attempt witnesses ([`Unit::witnesses`]) of every task whose
/// opening survives, a task at a time, newest first; then whole closed tasks
/// the cut would lose, with their witnesses, newest first. A task is added only
/// whole, and nothing already kept is ever unmarked. Without room for a task's
/// witnesses the cut takes them, and a task they made incomplete may then read
/// complete: no other record marks that gap.
#[must_use]
pub fn hold(
    dropped: &[&str],
    window: &[&str],
    kept: &[bool],
    session: SessionKey<'_>,
    budget: usize,
) -> Vec<bool> {
    let mut marks = vec![false; dropped.len()];
    if budget == 0 {
        return marks;
    }
    let mut events = Vec::new();
    let mut lines = Vec::new();
    for (at, line) in dropped.iter().chain(window).enumerate() {
        if let Ok(event) = Event::parse_line(line) {
            events.push(event);
            lines.push(at);
        }
    }
    let survives = |line: usize| line >= dropped.len() || kept.get(line).copied().unwrap_or(false);
    let reads = fold(&events, session, Source::Registered);
    let mut room = budget;
    let mut take = |members: Vec<usize>, marks: &mut Vec<bool>| {
        let wanted: Vec<usize> = members
            .into_iter()
            .filter_map(|at| lines.get(at).copied())
            .filter(|line| *line < dropped.len() && !survives(*line) && !marks[*line])
            .collect();
        if wanted.len() <= room {
            room -= wanted.len();
            for line in wanted {
                marks[line] = true;
            }
        }
    };
    for read in reads.iter().rev() {
        let opened = lines.get(read.unit.opening).copied();
        if opened.is_some_and(survives) {
            take(read.unit.witnesses.clone(), &mut marks);
        }
    }
    for read in reads.iter().rev() {
        let unit = &read.unit;
        let opened = lines.get(unit.opening).copied();
        if unit.closing.is_none() || opened.is_none_or(|line| survives(line) || marks[line]) {
            continue;
        }
        let mut members = vec![unit.opening];
        members.extend(unit.closing);
        members.extend(unit.witnesses.iter().copied());
        take(members, &mut marks);
    }
    marks
}

#[cfg(test)]
#[path = "taskrec/tests.rs"]
mod tests;
