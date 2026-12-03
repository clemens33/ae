//! What the resume trim holds back from its cut: the state of every open
//! request and relay (#364).
//!
//! Pure: the lines go in, the marks come out. Openness is the readers' own
//! answer ([`crate::requests::states_in`], [`super::chatasks::open_asks`]) over
//! the lines that parse; a line that does not parse opens, closes and holds
//! nothing. Order is append order, never a timestamp.
//!
//! * An OPEN request holds its newest opening and every reply, cancel and
//!   accept after it. A relay is open while it has no result, or while the ask
//!   a bound claim cites is open here; it holds its claim and its result, and
//!   the cited ask is one unit with it, answered or not.
//! * A CLOSED request or relay is one unit: when one record its readers judge
//!   by lies in the window, the others are held, so the status reads as before
//!   the cut. A unit that lies whole in the dropped region may go.
//! * A retire that ends a held request is held with it.
//! * An opening that stays keeps every older opening of its id, so a reader
//!   that refuses a duplicated id still refuses it.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::chatasks::{admission, open_asks};
use super::{ACCEPT, CANCEL};
use crate::event_text::extract;
use crate::events::{Event, RETIRE_REQUEST, SessionKey};
use crate::relay::{ATTEMPT, RESULT};
use crate::requests::Status;
use crate::requests::ledger::{closes, dropped_by_retire, retired, retired_asker, withdrawn};
use crate::{reply, tracked};

/// What one trim holds back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    /// One flag per dropped line: held by this rule. Never set for a line
    /// another carve-out already keeps.
    pub marks: Vec<bool>,
    /// How many lines are marked.
    pub kept: usize,
    /// How many lines the cap took back.
    pub cut: usize,
}

impl Hold {
    /// The one line a published trim says of this hold; `None` when it held
    /// nothing back.
    #[must_use]
    pub fn notice(&self, cap: usize) -> Option<String> {
        let said = format!(
            "ae: resume kept {} record(s) of open requests and relays that the trim would have cut",
            self.kept
        );
        match (self.kept, self.cut) {
            (0, _) => None,
            (_, 0) => Some(said),
            (_, cut) => Some(format!(
                "{said}; the {cap}-record cap dropped {cut} older record(s)"
            )),
        }
    }
}

/// One record that would be held: what the cap may do with it.
#[derive(Debug, Default)]
struct Mark {
    /// A follow-up reply or a relay's delivery: the first to go.
    early: bool,
    /// The units it belongs to; it goes when the last of them goes.
    units: BTreeSet<usize>,
}

/// The records of one request id, as positions in the parsed events.
#[derive(Debug, Default)]
struct Thread {
    unit: usize,
    openings: Vec<usize>,
    /// Replies, cancels and accepts.
    rest: Vec<usize>,
}

impl Thread {
    /// What follows the opening at `newest`.
    fn after(&self, newest: usize) -> impl Iterator<Item = usize> {
        self.rest.iter().copied().filter(move |at| *at > newest)
    }
}

/// The records of one relay id.
#[derive(Debug, Default)]
struct Relay {
    attempts: Vec<usize>,
    results: Vec<usize>,
}

/// The parsed journal a trim is about to cut.
struct Journal<'a> {
    events: &'a [Event],
    /// How many of `events` the cut would drop.
    cut: usize,
    session: SessionKey<'a>,
    /// The ids of the requests a reader calls open.
    open: HashSet<&'a str>,
    /// Whether another rule keeps the event.
    spared: Vec<bool>,
    /// The retires the cut would drop.
    retires: Vec<usize>,
    held: BTreeMap<usize, Mark>,
    units: usize,
}

/// What to hold back of `dropped` when `window` stays: at most `cap` lines,
/// none of which `already` marks as kept by another rule.
#[must_use]
pub fn hold(
    dropped: &[&str],
    window: &[&str],
    already: &[bool],
    session: SessionKey<'_>,
    cap: usize,
) -> Hold {
    let mut events = Vec::new();
    let mut lines = Vec::new();
    let mut texts = Vec::new();
    for (at, line) in dropped.iter().chain(window).enumerate() {
        if let Ok(event) = Event::parse_line(line) {
            events.push(event);
            lines.push(at);
            texts.push(*line);
        }
    }
    let cut = lines.partition_point(|at| *at < dropped.len());
    let retires = events.iter().take(cut).enumerate();
    let mut journal = Journal {
        cut,
        retires: retires
            .filter(|(_, event)| event.action == "retire")
            .map(|(at, _)| at)
            .collect(),
        open: open_ids(&events, &texts, session),
        spared: lines
            .iter()
            .map(|line| already.get(*line).copied().unwrap_or(false))
            .collect(),
        events: &events,
        session,
        held: BTreeMap::new(),
        units: 0,
    };
    let threads = journal.hold_threads();
    journal.hold_relays(&threads);
    let mut held = journal.held;
    let candidates = held.len();
    shed(&mut held, cap);
    let mut marks = vec![false; dropped.len()];
    for at in held.keys() {
        if let Some(mark) = lines.get(*at).and_then(|line| marks.get_mut(*line)) {
            *mark = true;
        }
    }
    Hold {
        marks,
        kept: held.len(),
        cut: candidates - held.len(),
    }
}

/// The request ids the sensor reads pending, and the chat's own open asks.
///
/// The sensor keys a request by the bytes its record spells, the events by the
/// id those bytes decode to. Only a record that spells its id as it decodes is
/// shown to the sensor, so the two keys are one and no id leans on another's
/// record; ae writes no other spelling, and the sensor reads such an opening
/// retired.
fn open_ids<'a>(events: &'a [Event], texts: &[&str], session: SessionKey<'_>) -> HashSet<&'a str> {
    let mut container = Vec::new();
    for (event, text) in events.iter().zip(texts) {
        let id = event.reference.as_deref().unwrap_or_default();
        if event.action == "retire" || extract(text.as_bytes(), "ref") == id.as_bytes() {
            container.extend_from_slice(text.as_bytes());
            container.push(b'\n');
        }
    }
    let pending: HashSet<Vec<u8>> = crate::requests::states_in(&container, session)
        .into_iter()
        .filter(|row| row.status == Status::Pending)
        .map(|row| row.id)
        .collect();
    events
        .iter()
        .filter_map(|event| event.reference.as_deref())
        .filter(|id| pending.contains(id.as_bytes()))
        .chain(open_asks(events, session.name))
        .collect()
}

/// Take `held` down to `cap`: follow-ups and deliveries first, oldest first,
/// then whole units by their oldest held record.
///
/// What is left is stable: the hold of the published journal is this set, so
/// no recount is owed. Only a cited ask decides another record, and it is one
/// unit with the relay that cites it.
fn shed(held: &mut BTreeMap<usize, Mark>, cap: usize) {
    let early: Vec<usize> = held
        .iter()
        .filter(|(_, mark)| mark.early)
        .map(|(at, _)| *at)
        .take(held.len().saturating_sub(cap))
        .collect();
    for at in early {
        held.remove(&at);
    }
    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (at, mark) in held.iter() {
        for unit in &mark.units {
            members.entry(*unit).or_default().push(*at);
        }
    }
    while held.len() > cap {
        let oldest = held
            .first_key_value()
            .and_then(|(_, mark)| mark.units.first().copied());
        let Some(unit) = oldest else { break };
        for at in members.remove(&unit).unwrap_or_default() {
            if let Some(mark) = held.get_mut(&at) {
                mark.units.remove(&unit);
                if mark.units.is_empty() {
                    held.remove(&at);
                }
            }
        }
    }
}

impl<'a> Journal<'a> {
    /// The record at `at`.
    fn event(&self, at: usize) -> Option<&'a Event> {
        self.events.get(at)
    }

    /// A fresh unit.
    const fn unit(&mut self) -> usize {
        self.units += 1;
        self.units
    }

    /// Hold the record at `at` in `unit`, if the cut would drop it.
    fn keep(&mut self, unit: usize, at: usize, early: bool) {
        if at < self.cut && !self.spared.get(at).copied().unwrap_or(false) {
            let mark = self.held.entry(at).or_default();
            mark.early = early;
            mark.units.insert(unit);
        }
    }

    /// Whether one of `ats` lies on each side of the cut.
    fn split(&self, ats: &[usize]) -> bool {
        ats.iter().any(|at| *at < self.cut) && ats.iter().any(|at| *at >= self.cut)
    }

    /// Hold what the requests need.
    fn hold_threads(&mut self) -> BTreeMap<&'a str, Thread> {
        let mut threads: BTreeMap<&'a str, Thread> = BTreeMap::new();
        for (at, event) in self.events.iter().enumerate() {
            let Some(id) = event.reference.as_deref().filter(|id| !id.is_empty()) else {
                continue;
            };
            match event.action.as_str() {
                action if crate::events::opens_request(action) => {
                    threads.entry(id).or_default().openings.push(at);
                }
                reply::ACTION | CANCEL | ACCEPT | RETIRE_REQUEST => {
                    threads.entry(id).or_default().rest.push(at);
                }
                _ => {}
            }
        }
        for (id, thread) in &mut threads {
            thread.unit = self.unit();
            let Some(newest) = thread.openings.last().copied() else {
                continue;
            };
            let unit = thread.unit;
            if self.open.contains(id) {
                let witnesses = self.witnesses(id, newest, thread);
                for at in thread.after(newest) {
                    let follow = self.action(at) == reply::ACTION && !witnesses.contains(&at);
                    self.keep(unit, at, follow);
                }
                self.hold_state(unit, id, thread);
            } else if newest >= self.cut || self.split(&self.witnesses(id, newest, thread)) {
                self.hold_state(unit, id, thread);
            }
        }
        threads
    }

    /// Hold in `unit` what the status of the request `id` is read from, the
    /// openings that make a reader refuse it and the retires that end it
    /// included.
    fn hold_state(&mut self, unit: usize, id: &str, thread: &Thread) {
        let Some(newest) = thread.openings.last().copied() else {
            return;
        };
        let mut state = self.witnesses(id, newest, thread);
        state.extend(&thread.openings);
        state.extend(self.ends(newest));
        for at in state {
            self.keep(unit, at, false);
        }
    }

    /// The records that the readers of `id` judge it by, in the thread its
    /// `newest` opening began: that opening; the first terminal, else
    /// the first accept; the first reply; the first that the request sensor
    /// admits as its answer or its withdrawal; and the first the chat admits as
    /// its answer.
    fn witnesses(&self, id: &str, newest: usize, thread: &Thread) -> Vec<usize> {
        let Some(opening) = self.event(newest) else {
            return Vec::new();
        };
        let first = |judge: &dyn Fn(&Event) -> bool| {
            thread
                .after(newest)
                .find(|at| self.event(*at).is_some_and(judge))
        };
        let console = opening.actor == tracked::CONSOLE_SINK;
        let chat = |event: &Event| event.target.as_deref() == Some(tracked::CONSOLE_SINK);
        [
            Some(newest),
            first(&|event| event.action != ACCEPT).or_else(|| first(&|_| true)),
            first(&|event| event.action == reply::ACTION),
            first(&|event| event.action == reply::ACTION && closes(opening, event, id)),
            first(&|event| event.action == CANCEL && withdrawn(opening, event, id)),
            first(&|event| event.action == RETIRE_REQUEST && dropped_by_retire(opening, event)),
            first(&|event| {
                console
                    && event.action == reply::ACTION
                    && chat(event)
                    && admission(opening, event).is_ok()
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The retires in the dropped region that end the request `newest` opened:
    /// the first by each reading a reader of it makes. The ledger and `reply`
    /// judge by the session's id, the chat by its name alone.
    fn ends(&self, newest: usize) -> Vec<usize> {
        let Some(opening) = self.event(newest) else {
            return Vec::new();
        };
        let named = SessionKey::named(self.session.name);
        let first = |judge: &dyn Fn(&Event) -> bool| {
            self.retires
                .iter()
                .copied()
                .find(|at| *at > newest && self.event(*at).is_some_and(judge))
        };
        [
            first(&|retire| retired(opening, retire, self.session)),
            first(&|retire| retired_asker(opening, retire, self.session)),
            first(&|retire| retired(opening, retire, named)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The action of the record at `at`.
    fn action(&self, at: usize) -> &'a str {
        self.event(at).map_or("", |event| event.action.as_str())
    }

    /// Hold what the relays need.
    fn hold_relays(&mut self, threads: &BTreeMap<&'a str, Thread>) {
        let mut relays: BTreeMap<&'a str, Relay> = BTreeMap::new();
        for (at, event) in self.events.iter().enumerate() {
            let Some(id) = event.reference.as_deref().filter(|id| !id.is_empty()) else {
                continue;
            };
            match event.action.as_str() {
                ATTEMPT => relays.entry(id).or_default().attempts.push(at),
                RESULT => relays.entry(id).or_default().results.push(at),
                _ => {}
            }
        }
        for relay in relays.into_values().filter(|r| !r.attempts.is_empty()) {
            let cited: Vec<&str> = relay
                .attempts
                .iter()
                .filter_map(|at| self.event(*at))
                .filter(|claim| claim.relay_mode.as_deref() == Some("bound"))
                .filter_map(|claim| claim.owner_input.as_deref())
                .collect();
            let open = cited.iter().any(|cited| self.open.contains(cited));
            let both = [relay.attempts.as_slice(), relay.results.as_slice()].concat();
            if !(relay.results.is_empty() || open || self.split(&both)) {
                continue;
            }
            // While the relay is open, the asks it cites go with it: its proof
            // is whole or gone.
            let mut asks = Vec::new();
            if relay.results.is_empty() || open {
                asks.extend(cited.iter().filter_map(|id| Some((*id, threads.get(id)?))));
                asks.retain(|(id, _)| relay.results.is_empty() || self.open.contains(id));
            }
            let unit = match asks.first() {
                Some((_, ask)) => ask.unit,
                None => self.unit(),
            };
            for (id, ask) in asks {
                self.hold_state(unit, id, ask);
            }
            for at in relay.attempts {
                self.keep(unit, at, false);
            }
            for at in relay.results {
                self.keep(unit, at, true);
            }
        }
    }
}

#[cfg(test)]
mod tests;
