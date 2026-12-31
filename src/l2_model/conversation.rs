//! Which conversation one tool start CHOSE: `_run` journals one record per
//! start before the exec, its `ref` the grammar
//! `<slot>:<launch_id>:<pid> <prior|-> <id|pending>`. A record is a decision,
//! never proof of context; [`current`] says whether it describes the running
//! start. The summary is display only and nothing here reads it.

use std::path::Path;

use crate::events::{Event, SessionKey};
use crate::launch::{PENDING, id_probeable, shell_quote};
use crate::launch_cmd::Resolved;
use crate::tool::ToolKind;

/// What the tool's own store says about a recorded id. `Unreadable` is never
/// proof of absence; `NoId` is an absent, empty, `pending` or ungrammatical
/// row; `Unprobed` a tool with no probe or a store that cannot be located.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    Taken,
    Found,
    NotFound,
    Unreadable,
    NoId,
    Unprobed,
}

/// Why a resume passed on its recorded conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    Taken,
    NoId,
    NotFound,
    Unreadable,
}

/// What one tool start chose: an exact resume the probe proved or could not
/// check, a first start, or a resume that started fresh instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Resumed,
    Unproven,
    New,
    Lost(Cause),
}

/// One decoded record: `start_key` is `<slot>:<launch_id>:<pid>`, `prior` the
/// id a loss passed over, `id` the one launched or `pending`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub start: Start,
    pub start_key: String,
    pub prior: Option<String>,
    pub id: String,
}

/// A record that names a conversation action but breaks its grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Damage;

/// Why [`current`] will not name the running start's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Unrecorded,
    Incomplete,
    Damaged,
    NoLiveStart,
    Stale,
    LaunchedMismatch,
    LaunchedDamaged,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Current(Record),
    Unknown(Why),
}

impl Cause {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Taken => "taken",
            Self::NoId => "no-id",
            Self::NotFound => "not-found",
            Self::Unreadable => "unreadable",
        }
    }
}

impl Start {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Resumed => "resumed",
            Self::Unproven => "unproven",
            Self::New => "new",
            Self::Lost(_) => "lost",
        }
    }
}

impl Verdict {
    /// The `ae list` cell: silence is a proven current resume and nothing else.
    #[must_use]
    pub fn cell(&self) -> Option<String> {
        let word = match self {
            Self::Current(record) => match record.start {
                Start::Resumed => return None,
                Start::Lost(cause) => format!("lost({})", cause.word()),
                start => start.word().to_owned(),
            },
            Self::Unknown(Why::Unrecorded) => "unrecorded".to_owned(),
            Self::Unknown(_) => "unknown".to_owned(),
        };
        Some(format!(" · conv:{word}"))
    }

    /// Why the running start's choice is unknown, `None` when it is current.
    #[must_use]
    pub const fn why(&self) -> Option<&'static str> {
        let Self::Unknown(why) = self else {
            return None;
        };
        Some(match why {
            Why::Unrecorded => "unrecorded",
            Why::Incomplete => "incomplete",
            Why::Damaged => "damaged",
            Why::NoLiveStart => "no-live-start",
            Why::Stale => "stale",
            Why::LaunchedMismatch => "launched-mismatch",
            Why::LaunchedDamaged => "launched-damaged",
            Why::Conflict => "conflict",
        })
    }
}

const ACTIONS: [(Start, &str); 7] = [
    (Start::Lost(Cause::Taken), "conversation-lost-taken"),
    (Start::Resumed, "conversation-resumed"),
    (Start::Unproven, "conversation-unproven"),
    (Start::New, "conversation-new"),
    (Start::Lost(Cause::NoId), "conversation-lost-no-id"),
    (Start::Lost(Cause::NotFound), "conversation-lost-not-found"),
    (
        Start::Lost(Cause::Unreadable),
        "conversation-lost-unreadable",
    ),
];

/// What a start chose from its store probe (`None` is a create) and the id
/// a loss passed over: the one table the journaled record and the seat's
/// notice share.
#[must_use]
pub fn chosen(probe: Option<Probe>, recorded: &str) -> (Start, Option<&str>) {
    match probe {
        None => (Start::New, None),
        Some(Probe::Taken) => (Start::Lost(Cause::Taken), Some(recorded)),
        Some(Probe::Found) => (Start::Resumed, None),
        Some(Probe::Unprobed) => (Start::Unproven, None),
        Some(Probe::NoId) => (Start::Lost(Cause::NoId), None),
        Some(Probe::NotFound) => (Start::Lost(Cause::NotFound), Some(recorded)),
        Some(Probe::Unreadable) => (Start::Lost(Cause::Unreadable), Some(recorded)),
    }
}

/// The quoted handover command for the human relaunch report.
pub(crate) fn seat_brief(session: &str, agent: &str) -> Option<String> {
    seat_brief_with("ae", session, agent)
}

fn seat_brief_with(head: &str, session: &str, agent: &str) -> Option<String> {
    (crate::config::is_agent_name(agent) && !session.chars().any(char::is_control)).then(|| {
        format!(
            "{head} brief {} --seat {}",
            shell_quote(session),
            shell_quote(agent)
        )
    })
}

/// Who a loss is told to: a seat, pointed at its own brief, or the
/// orchestrator's main seat, pointed at the fleet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told<'a> {
    Seat { session: &'a str, agent: &'a str },
    Orchestrator,
}

/// The line a seat's context ends with when its start passed over its
/// conversation, `None` for every other choice. A session name carrying a
/// control character gets no command, an unusable agent name no `--seat`.
#[must_use]
pub fn told(
    start: Start,
    prior: Option<&str>,
    taken: Option<&str>,
    who: Told<'_>,
) -> Option<String> {
    told_with("ae", start, prior, taken, who)
}

/// The launch supplies the command the agent can run in its own session.
pub(crate) fn told_with(
    head: &str,
    start: Start,
    prior: Option<&str>,
    taken: Option<&str>,
    who: Told<'_>,
) -> Option<String> {
    let Start::Lost(cause) = start else {
        return None;
    };
    let reason = match cause {
        Cause::NoId => "no id was recorded for it".to_owned(),
        Cause::NotFound => "it was not found in its store".to_owned(),
        Cause::Unreadable => "its store could not be read".to_owned(),
        Cause::Taken => taken
            .filter(|name| {
                name.split_once('/').is_some_and(|(session, agent)| {
                    crate::config::is_session_name(session) && crate::config::is_agent_name(agent)
                })
            })
            .map_or_else(
                || "another seat records it now".to_owned(),
                |holder| format!("the seat {holder} records it now"),
            ),
    };
    let recover = match who {
        Told::Orchestrator => {
            format!(
                " Before any other work re-read the fleet state ({head} list, {head} brief --all) and tell the owner."
            )
        }
        Told::Seat { session, .. } if session.chars().any(char::is_control) => String::new(),
        Told::Seat { session, agent } => {
            if let Some(command) = seat_brief_with(head, session, agent) {
                format!(
                    " Before any other work run: {command} — it holds your notes and your open requests; do not repeat what it shows as done."
                )
            } else {
                format!(" Recover state with: {head} brief {}", shell_quote(session))
            }
        }
    };
    let id = prior.map_or_else(String::new, |id| format!(" {}", short(id)));
    Some(format!(
        "CONVERSATION: your previous conversation{id} was not resumed: {reason}. This start opened a fresh one.{recover}"
    ))
}

/// The tool's own store probe: [`crate::run::probe_in`], the one owner.
#[must_use]
pub fn probe(tool: ToolKind, id: &str, config_home: &Resolved, work_dir: Option<&Path>) -> Probe {
    crate::run::probe_in(tool, id, config_home, work_dir)
}

#[must_use]
pub fn action(start: Start) -> &'static str {
    ACTIONS
        .iter()
        .find(|(kind, _)| *kind == start)
        .map_or("", |(_, action)| action)
}

#[must_use]
pub fn reference(record: &Record) -> String {
    let prior = record.prior.as_deref().unwrap_or("-");
    format!("{} {prior} {}", record.start_key, record.id)
}

/// `None` for any other action; `Damage` for a conversation action whose
/// `ref` breaks the grammar or its kind's rules.
#[must_use]
pub fn decode(event: &Event) -> Option<Result<Record, Damage>> {
    let (start, _) = ACTIONS.iter().find(|(_, action)| *action == event.action)?;
    let reference = event.reference.as_deref().unwrap_or_default();
    let Ok([key, prior, id]) = <[&str; 3]>::try_from(reference.split(' ').collect::<Vec<_>>())
    else {
        return Some(Err(Damage));
    };
    let prior = (prior != "-").then_some(prior);
    let rules = match start {
        Start::Resumed | Start::Unproven => prior.is_none() && id != PENDING,
        Start::New | Start::Lost(Cause::NoId) => prior.is_none(),
        Start::Lost(_) => prior.is_some(),
    };
    let grammar =
        start_key(key) && prior.is_none_or(id_probeable) && (id == PENDING || id_probeable(id));
    let record = Record {
        start: *start,
        start_key: key.to_owned(),
        prior: prior.map(ToOwned::to_owned),
        id: id.to_owned(),
    };
    Some(if rules && grammar {
        Ok(record)
    } else {
        Err(Damage)
    })
}

/// Whether `events` hold a conversation record, damaged or not, whose ref
/// begins with a start of `slot`'s `launch_id`: what makes a process read worth
/// taking.
#[must_use]
pub fn attributable(events: &[Event], slot: &str, launch_id: &str) -> bool {
    let prefix = format!("{slot}:{launch_id}:");
    events.iter().any(|event| {
        decode(event).is_some()
            && event
                .reference
                .as_deref()
                .is_some_and(|raw| raw.starts_with(&prefix))
    })
}

/// `main|worker.N|spawned.N`, a lowercase uuid and a pid with no sign, no
/// leading zero and not 0.
pub(crate) fn start_key(key: &str) -> bool {
    let Ok([slot, launch, pid]) = <[&str; 3]>::try_from(key.split(':').collect::<Vec<_>>()) else {
        return false;
    };
    let numbered = |prefix: &str| {
        slot.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    (slot == "main" || numbered("worker.") || numbered("spawned."))
        && crate::session_launch::capture::is_lowercase_uuid(launch)
        && !pid.starts_with('0')
        && pid.bytes().all(|b| b.is_ascii_digit())
        && pid.parse::<u32>().is_ok()
}

/// The choice of the start running now in `slot`'s `launch_id`. `complete` is
/// false when the journal was not read whole; `launched` is the meta
/// `launched.<slot>` start (`Err` damaged); `live` the start the process table
/// shows. Damage vetoes only a start it could belong to: one naming the live
/// start, or an unparseable start of this seat newer than the newest valid
/// record of the live start.
#[must_use]
pub fn current(
    events: &[Event],
    complete: bool,
    slot: &str,
    launch_id: &str,
    launched: Option<Result<&str, ()>>,
    live: Option<&str>,
) -> Verdict {
    if !complete {
        return Verdict::Unknown(Why::Incomplete);
    }
    let prefix = format!("{slot}:{launch_id}:");
    let (mut valid, mut unplaced, mut live_damage) = (Vec::new(), Vec::new(), false);
    for (at, event) in events.iter().enumerate() {
        match decode(event) {
            Some(Ok(record)) if record.start_key.starts_with(&prefix) => valid.push((at, record)),
            Some(Err(Damage)) => {
                let raw = event.reference.as_deref().unwrap_or_default();
                let key = raw.split(' ').next().unwrap_or_default();
                if start_key(key) {
                    live_damage |= Some(key) == live && key.starts_with(&prefix);
                } else if raw.starts_with(&prefix) {
                    unplaced.push(at);
                }
            }
            _ => {}
        }
    }
    if valid.is_empty() {
        let damaged = live_damage || !unplaced.is_empty();
        return Verdict::Unknown(if damaged {
            Why::Damaged
        } else {
            Why::Unrecorded
        });
    }
    let Some(live) = live else {
        return Verdict::Unknown(Why::NoLiveStart);
    };
    let mine: Vec<_> = valid.iter().filter(|(_, r)| r.start_key == live).collect();
    let Some((newest, record)) = mine.last() else {
        return Verdict::Unknown(if live_damage {
            Why::Damaged
        } else {
            Why::Stale
        });
    };
    let why = if live_damage || unplaced.iter().any(|at| at > newest) {
        Why::Damaged
    } else if mine.iter().any(|(_, other)| other != record) {
        Why::Conflict
    } else {
        match launched {
            Some(Err(())) => Why::LaunchedDamaged,
            Some(Ok(start)) if start != live => Why::LaunchedMismatch,
            _ => return Verdict::Current(record.clone()),
        }
    };
    Verdict::Unknown(why)
}

pub(crate) fn claim(dir: &Path) -> std::io::Result<std::fs::File> {
    let path = dir.parent().unwrap_or(dir).join(".conversation-claim.lock");
    crate::store::lock(&path, crate::store::LOCK_WAIT)
}

/// Only present records count, even across tools and stopped sessions.
pub(crate) fn others(dir: &Path, slot: &str) -> std::collections::BTreeMap<String, String> {
    let mut records = std::collections::BTreeMap::new();
    let root = dir.parent().unwrap_or(dir);
    let Ok(entries) = crate::inventory::listing(root) else {
        return records;
    };
    let own = crate::meta::session_id_in(dir);
    for path in entries.flatten() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !crate::config::is_session_name(&name) {
            continue;
        }
        let Ok(bytes) = crate::meta::read_bytes(&path) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let parsed = crate::meta::Meta::parse(text);
        let same = path == dir || parsed.session_id() == Some(own.as_str());
        for seat in parsed.roster() {
            if let Some(id) = seat.harness_session.as_deref()
                && (!same || seat.slot != slot)
                && id_probeable(id)
            {
                records.insert(id.to_owned(), format!("{name}/{}", seat.name));
            }
        }
    }
    records
}

pub(crate) fn holder(dir: &Path, slot: &str, id: &str) -> Option<String> {
    if !id_probeable(id) {
        return None;
    }
    others(dir, slot).remove(id)
}

/// The chat lane's line for a loss, `None` for every other choice.
#[must_use]
pub fn said(record: &Record, who: &str) -> Option<String> {
    let Start::Lost(cause) = record.start else {
        return None;
    };
    let what = record.prior.as_deref().map_or_else(
        || "no conversation id was recorded".to_owned(),
        |prior| format!("{} was not resumed", short(prior)),
    );
    Some(format!(
        "{who} start chose a fresh conversation; {what} ({})",
        cause.word()
    ))
}

/// The journal row of a turn that a stop or a restart cut, written as the watchdog about the seat.
pub const TURN_CUT: &str = "turn-cut";

pub const CUT_WORDS: &str =
    "was cut in a turn by the last stop; check what its command already did, then ask it to go on";

/// The words of a cut that no `ae stop` saw: a restart or a crash ended the run.
pub const RESTART_CUT_WORDS: &str = "was cut in a turn by a restart or crash; check what its command already did, then ask it to go on";

/// The words of a cut row: one of the two sentences of ae, never the row's own text.
pub(crate) fn cut_words(event: &Event) -> &'static str {
    if event.summary.as_deref() == Some(RESTART_CUT_WORDS) {
        RESTART_CUT_WORDS
    } else {
        CUT_WORDS
    }
}

/// Whether `words` say that a turn was cut.
pub(crate) fn is_cut_words(words: &str) -> bool {
    words == CUT_WORDS || words == RESTART_CUT_WORDS
}

/// Whether `action` is the action of a start row.
pub(crate) fn is_start_action(action: &[u8]) -> bool {
    ACTIONS.iter().any(|(_, known)| known.as_bytes() == action)
}

/// Whether `event` is a start row of this seat, which `_run` journals before it execs the tool:
/// what the seat did before it belongs to an earlier run.
pub(crate) fn start_row(event: &Event, session: SessionKey<'_>, slot: &str, agent: &str) -> bool {
    is_start_action(event.action.as_bytes())
        && event.actor == crate::watchdog::WATCHDOG_ACTOR
        && crate::watchdog::event_is_addressed_to_in(event, session, slot, agent)
}

/// Whether the seat `(slot, agent)` started again after `record`, a row of `events` itself.
pub(crate) fn started_since(
    events: &[Event],
    record: &Event,
    session: SessionKey<'_>,
    (slot, agent): (&str, &str),
) -> bool {
    (events.iter().rev())
        .take_while(|later| !std::ptr::eq(*later, record))
        .any(|later| start_row(later, session, slot, agent))
}

/// Whether `event` is ae's own cut row for this seat; the session id decides, so a rename keeps it.
pub(crate) fn cut_row(event: &Event, session: SessionKey<'_>, slot: &str, agent: &str) -> bool {
    event.action == TURN_CUT
        && event.actor == crate::watchdog::WATCHDOG_ACTOR
        && event.target.as_deref() == Some(agent)
        && event.target_slot.value() == Some(slot)
        && event.target_session_id.value() == session.id
        && crate::watchdog::event_is_addressed_to_in(event, session, slot, agent)
}

fn found_nothing(how: Start) -> bool {
    matches!(how, Start::Lost(Cause::NoId | Cause::NotFound))
}

/// Whether the start that wrote `record` opened a conversation for a seat with no earlier use on
/// record.
#[must_use]
pub fn never_used(dir: &Path, (session, slot, agent): (&str, &str, &str), record: &Record) -> bool {
    if !found_nothing(record.start) {
        return record.start == Start::New;
    }
    let Ok(events) = crate::watchdog::login::ledger(crate::store::open(dir).events_source()) else {
        return false;
    };
    let events = crate::watchdog::since_retirement(&events, slot, agent);
    let pinned = crate::meta::session_id_in(dir);
    let key = SessionKey::new(session, &pinned);
    // Only what the journal held when this start chose counts.
    let chose = |event: &Event| matches!(decode(event), Some(Ok(row)) if row == *record);
    let Some(events) = events.iter().rposition(chose).map(|at| &events[..at]) else {
        return false;
    };
    let recorded = record.prior.as_deref().unwrap_or(PENDING);
    unused(events, key, slot, agent).is_some_and(|id| id == recorded)
}

/// Whether the journal holds starts of this seat and no use of it: it never had a turn on record.
/// A journal that cannot be read proves nothing.
#[must_use]
pub fn no_use(dir: &Path, (session, slot, agent): (&str, &str, &str)) -> bool {
    let Ok(events) = crate::watchdog::login::ledger(crate::store::open(dir).events_source()) else {
        return false;
    };
    let events = crate::watchdog::since_retirement(&events, slot, agent);
    let pinned = crate::meta::session_id_in(dir);
    unused(events, SessionKey::new(session, &pinned), slot, agent).is_some()
}

/// The id of the last start of a seat with no use in `events`: every start opened new or found
/// nothing, the first one new, and no act, cut turn, delivery or spawn prompt of the seat is there.
fn unused(events: &[Event], key: SessionKey<'_>, slot: &str, agent: &str) -> Option<String> {
    let to = |event: &&Event| crate::watchdog::event_is_addressed_to_in(event, key, slot, agent);
    let used = events.iter().any(|event| {
        crate::watchdog::event_is_actor_in(event, key, slot, agent)
            || cut_row(event, key, slot, agent)
            || (to(&event)
                && crate::events::landed(event)
                && event.unverifiable.as_deref() != Some("queued"))
            // The brief retry writes half a routing key, so its row goes by name.
            || (event.action == "brief-delivered" && event.target.as_deref() == Some(agent))
    });
    let spawns = |event: &&Event| to(event) && matches!(&*event.action, "spawn" | "spawn-failed");
    let spawn = events.iter().rfind(spawns);
    let briefed = spawn.is_some_and(|row| row.action == "spawn" && row.summary.is_some());
    let starts = events.iter().filter(to).filter_map(decode);
    let starts = starts.collect::<Result<Vec<_>, _>>().ok()?;
    let fresh = starts.first().is_some_and(|row| row.start == Start::New)
        && starts
            .iter()
            .all(|row| row.start == Start::New || found_nothing(row.start));
    let last = starts.last()?;
    (!used && !briefed && fresh).then(|| last.id.clone())
}

/// What `_run` says on stderr about a loss; a launched id is the
/// `--session-id` the fresh start was handed.
#[must_use]
pub fn notice(slot: &str, record: &Record, tool: &str) -> Option<String> {
    let Start::Lost(cause) = record.start else {
        return None;
    };
    let why = match (cause, &record.prior) {
        (Cause::NotFound, Some(prior)) => format!("{} not found in its store", short(prior)),
        (Cause::Taken, _) => "another seat records it".to_owned(),
        (Cause::Unreadable, _) => "its store is unreadable".to_owned(),
        _ => "no conversation id was recorded".to_owned(),
    };
    let mint = (record.id != PENDING).then(|| format!(" (--session-id {})", record.id));
    Some(format!(
        "ae: seat {slot}: no proven {tool} conversation ({why}) — starting a fresh {tool} conversation{}",
        mint.unwrap_or_default()
    ))
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}
