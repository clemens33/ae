//! The `answered on the board` section of `desk check`: a DECIDE item that
//! still stands on the board although the owner chose one of its options.
//!
//! A pure fold over the orchestrator session's journal and the board record.
//! The display takes no lock. Solo approval holds the board writer through
//! dispatch. The display claims only what the journal proves:
//!
//! * `held`: the owner chose an option of this opening, nothing relayed it,
//!   and nothing replays it by itself.
//! * `sent`: one relay for this opening, citing that choice, reached the
//!   target. The receipt proves delivery to the target and nothing more. The
//!   target's reply, or its refusal, is a separate fact.
//! * `stop`: a relay for this opening has an unknown or a failed outcome, or
//!   two relays carry different answers. The orchestrator adjudicates; a
//!   second send may repeat an act.
//! * `unknown`: the evidence cannot be tied to the item as it stands.
//!
//! The board audit is the record of its openings. Every `desk set` journals
//! one `desk` event whose words are the ids it added (`+D1`), removed (`-D1`)
//! or changed (`~D1`). The newest event that adds an id opens its present
//! incarnation, so an id that the board reused is a new item and no relay,
//! choice or receipt of an earlier opening counts for it, whatever its text.
//! The audit is written after the record, not with it: a record that its
//! newest event does not explain, by time, was changed without one, and no
//! item is then tied to its history.
//!
//! A choice counts only as the owner's bare words `D<n> <k>`, read whole
//! from an ask the owner opened in this session, with `<k>` an option the
//! item's text offers. A tagged line is conversation. A choice counts for
//! the item only when its ask follows the item's newest addition or change:
//! an earlier one was made on other words, so it is evidence and no answer.
//! A relay counts only when it is bound to such an ask that precedes it,
//! comes after the item's newest addition or change, and quotes the item
//! exactly as it stands. Across the whole opening, a relay without a known
//! receipt stops the item before any sent relay is read.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::choice;
use crate::desk::{self as record, Desk, Id, Item, Section};
use crate::events::Event;
use crate::relay;
use crate::time::Timestamp;

/// How a board answer task begins: the words the charter prescribes.
const TASK: &str = "The owner answered decision ";

/// What the fold reads: the board, the session's journal and the owner's
/// choices found in it.
pub(super) struct Facts<'a> {
    /// The board record.
    pub(super) board: &'a Desk,
    /// The journal's records in order, or the readable ones.
    pub(super) events: &'a [Event],
    /// Why only part of the journal was read, when that is so.
    pub(super) lost: Option<&'a str>,
    /// The session's own canonical id; empty when its record names none.
    pub(super) uuid: &'a str,
    /// The owner's bare choices, from [`picks`].
    pub(super) picks: &'a [Pick],
}

/// One line of the section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Answered {
    pub(super) item: String,
    pub(super) word: &'static str,
    pub(super) detail: String,
}

/// One owner ask whose whole words are `D<n> <k>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pick {
    /// Where the ask's opening sits in the journal.
    at: usize,
    ts: Timestamp,
    ask: String,
    item: Id,
    choice: usize,
}

/// What one board audit event says of the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Audit {
    /// Where the event sits in the journal.
    pub(crate) at: usize,
    /// When it was written.
    pub(crate) ts: Timestamp,
    /// The ids it added (`+D1`).
    pub(crate) added: Vec<Id>,
    /// The ids it removed (`-D1`).
    pub(crate) removed: Vec<Id>,
    /// The ids it changed (`~D1`).
    pub(crate) changed: Vec<Id>,
}

/// What a relay of a board answer reads as.
enum Outcome {
    Sent,
    NotDelivered,
    /// No receipt, an uncertain one, or a claim that cannot be read.
    Uncertain,
}

/// One claimed relay whose task opens like a board answer.
struct Attempt {
    at: usize,
    ts: Timestamp,
    id: String,
    item: Id,
    task: String,
    /// The ask a bound relay cites.
    cited: Option<String>,
    target: String,
    outcome: Outcome,
}

/// `text` as the owner's bare choice `D<n> <k>`: the item and the option, and
/// nothing else in the words.
pub(crate) fn choice_of(text: &str) -> Option<(Id, usize)> {
    let (token, number) = text.split_once(' ')?;
    let item = record::parse_id(token).filter(|id| id.section == Section::Decide)?;
    let plain = !number.is_empty()
        && number.len() <= 2
        && !number.starts_with('0')
        && number.bytes().all(|byte| byte.is_ascii_digit());
    plain.then_some(())?;
    Some((item, number.parse().ok()?))
}

/// A fresh approval holds the board through dispatch. A retry rechecks the
/// owner and any later choice in journal order, without reading the board.
pub(crate) fn solo_option(
    seat: &relay::Dispatcher,
    id: &str,
    (item, k): (Id, usize),
    name: &str,
    uuid: &str,
) -> Result<Option<(crate::deskstore::DeskLock, String)>, String> {
    let held = crate::deskstore::lock_writer(&seat.dir)
        .map_err(|why| format!("{why}. Retry after the writer finishes"))?;
    let (_, events) = relay::strict_journal(&seat.dir)?;
    let taps = picks(&seat.dir, &events, &seat.uuid);
    let newest = taps
        .iter()
        .rfind(|p| p.item == item)
        .ok_or("no owner tap. Ask again")?;
    if newest.ask != id || newest.choice != k {
        return Err(format!(
            "a newer tap on {item} supersedes it. Check ask {}",
            newest.ask
        ));
    }
    let later = &events[newest.at + 1..];
    let owner = |e: &&Event| !e.forwarded && super::is_owner_opening(e, &seat.uuid);
    for e in later.iter().filter(owner) {
        let ask = e.reference.as_deref().ok_or("missing ask id. Ask again")?;
        relay::source_ask(&seat.dir, &events, ask, &seat.uuid)
            .map_err(|why| format!("{why}. Ask again"))?;
    }
    if later.iter().any(|e| {
        e.action == crate::tracked::SOLO_APPROVAL
            && e.actor == crate::tracked::ORCHESTRATOR_DISPLAY
            && e.actor_session_id.value() == Some(seat.uuid.as_str())
            && e.owner_input.as_deref() == Some(id)
            && e.target_session.value() == Some(name)
            && e.target_session_id.value() == Some(uuid)
            && e.target_session_uuid.as_deref() == Some(uuid)
    }) {
        return Ok(None);
    }
    let board = crate::deskstore::read(&seat.dir)
        .map_err(|why| format!("cannot read the board ({why}). Repair it and ask again"))?
        .ok_or("there is no board. Set it and ask again")?;
    let history = audits(&events);
    if board.updated >= newest.ts || history.iter().any(|row| row.at >= newest.at) {
        return Err("the board changed or shares the tap second. Act before you change the board or ask again".into());
    }
    let current = board.items.iter().find(|line| line.id == item);
    let line = current.ok_or_else(|| format!("{item} is absent. Offer it and ask again"))?;
    if let Some(why) = unexplained(&board, &history) {
        return Err(format!("{why}. Repair the board and ask again"));
    }
    let (opened, _) = lifetime(&history, item).map_err(|why| {
        format!("{item}: {why}. Remove the item, set it as a new one and ask again")
    })?;
    if !proved_changes(&events, history, opened, &board) {
        return Err("the board audit is incomplete. Repair it and ask again".into());
    }
    let option = choice::parse(&line.text)
        .and_then(|menu| menu.options.into_iter().nth(k - 1))
        .ok_or_else(|| format!("{item} has no option {k}. Offer it and ask again"))?;
    Ok(Some((held, option)))
}

/// Undo audited changes back to the selected opening. Older history can be
/// missing after journal rotation or a repair that reopened the whole board.
fn proved_changes(events: &[Event], history: Vec<Audit>, opened: usize, board: &Desk) -> bool {
    let mut ids: HashSet<_> = board.items.iter().map(|line| line.id).collect();
    for row in history.into_iter().rev().take_while(|row| row.at >= opened) {
        let delta = record::Delta {
            added: row.added,
            removed: row.removed,
            changed: row.changed,
        };
        let written = record::summary(&delta, ids.len());
        if events[row.at].summary.as_deref() != Some(written.as_str())
            || !delta.changed.iter().all(|id| ids.contains(id))
            || !delta.added.iter().all(|id| ids.remove(id))
            || !delta.removed.iter().all(|id| ids.insert(*id))
        {
            return false;
        }
    }
    let missing = |e: &Event| e.action == record::ACTION && e.summary.is_none();
    !events[opened..].iter().any(missing)
}

/// Every owner ask of the session whose whole words are a bare choice, in
/// journal order. An ask whose words cannot be read whole is no choice.
pub(super) fn picks(dir: &Path, events: &[Event], uuid: &str) -> Vec<Pick> {
    if uuid.is_empty() {
        return Vec::new();
    }
    events
        .iter()
        .enumerate()
        .filter(|(_, event)| super::is_owner_opening(event, uuid))
        .filter_map(|(at, event)| {
            let ask = event.reference.as_deref()?;
            let words = relay::source_ask(dir, events, ask, uuid).ok()?;
            let (item, choice) = choice_of(&words.text)?;
            Some(Pick {
                at,
                ts: event.ts,
                ask: ask.to_owned(),
                item,
                choice,
            })
        })
        .collect()
}

/// The board audit events in journal order. A backlog change is no board
/// change.
pub(crate) fn audits(events: &[Event]) -> Vec<Audit> {
    events
        .iter()
        .enumerate()
        .filter(|(_, event)| event.action == record::ACTION)
        .filter_map(|(at, event)| {
            let summary = event.summary.as_deref()?;
            if summary.starts_with("backlog") {
                return None;
            }
            let mut audit = Audit {
                at,
                ts: event.ts,
                added: Vec::new(),
                removed: Vec::new(),
                changed: Vec::new(),
            };
            for word in summary.split_whitespace() {
                let mut chars = word.chars();
                let (Some(sign), Some(id)) = (chars.next(), record::parse_id(chars.as_str()))
                else {
                    continue;
                };
                match sign {
                    '+' => audit.added.push(id),
                    '-' => audit.removed.push(id),
                    '~' => audit.changed.push(id),
                    _ => {}
                }
            }
            Some(audit)
        })
        .collect()
}

/// Why the newest board audit event does not explain the record, when it does
/// not: the record is stamped the event's second, or the next.
pub(crate) fn unexplained(board: &Desk, audits: &[Audit]) -> Option<&'static str> {
    let Some(newest) = audits.last() else {
        return Some("the journal holds no board audit event");
    };
    let behind = board.updated.epoch().saturating_sub(newest.ts.epoch());
    (!(0..=1).contains(&behind))
        .then_some("the board changed without an audit event, so no item is tied to its history")
}

/// The audit that opens the present incarnation of `id`: the newest that adds
/// it. A later removal or change does not move it; a caller that needs the
/// item to stand reads those itself.
#[must_use]
pub(crate) fn opening(audits: &[Audit], id: Id) -> Option<&Audit> {
    audits.iter().rev().find(|audit| audit.added.contains(&id))
}

/// The claimed relays whose task opens as a board answer, in journal order.
fn attempts(events: &[Event], uuid: &str) -> Vec<Attempt> {
    let mut of_relay: HashMap<&str, Vec<Event>> = HashMap::new();
    for event in events {
        if (event.action == relay::ATTEMPT || event.action == relay::RESULT)
            && let Some(id) = event.reference.as_deref().filter(|id| !id.is_empty())
        {
            of_relay.entry(id).or_default().push(event.clone());
        }
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut found = Vec::new();
    for (at, event) in events.iter().enumerate() {
        let (Some(id), Some(task)) = (event.reference.as_deref(), event.summary.as_deref()) else {
            continue;
        };
        if event.action != relay::ATTEMPT || !seen.insert(id) {
            continue;
        }
        let Some(item) = task
            .strip_prefix(TASK)
            .and_then(|rest| rest.split_once(" ("))
            .and_then(|(token, _)| record::parse_id(token))
            .filter(|id| id.section == Section::Decide)
        else {
            continue;
        };
        let records = of_relay.get(id).map_or(&[][..], Vec::as_slice);
        let (outcome, target) = relay::claimed(records, id, uuid).map_or_else(
            |_| (Outcome::Uncertain, "an unreadable target".to_owned()),
            |claim| {
                let outcome = match claim.outcome {
                    Some("sent") => Outcome::Sent,
                    Some("not-delivered") => Outcome::NotDelivered,
                    _ => Outcome::Uncertain,
                };
                (
                    outcome,
                    format!("{}:{}", claim.target_session, claim.target_slot),
                )
            },
        );
        let cited = (event.relay_mode.as_deref() == Some("bound"))
            .then(|| event.owner_input.clone())
            .flatten()
            .filter(|cited| !cited.is_empty());
        found.push(Attempt {
            at,
            ts: event.ts,
            id: id.to_owned(),
            item,
            task: task.to_owned(),
            cited,
            target,
            outcome,
        });
    }
    found
}

/// The answer a task names: the words between its last `) with ` and its
/// closing full stop.
fn answer_of(task: &str) -> &str {
    task.rsplit_once(") with ")
        .and_then(|(_, answer)| answer.strip_suffix('.'))
        .unwrap_or("?")
}

fn ids(attempts: &[&Attempt]) -> String {
    attempts
        .iter()
        .map(|attempt| attempt.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn row(item: Id, word: &'static str, detail: String) -> Answered {
    Answered {
        item: item.to_string(),
        word,
        detail,
    }
}

/// The lines of the section: one for each DECIDE item on the board that the
/// journal ties to an owner choice or a relay of one, in board order.
pub(super) fn fold(facts: &Facts<'_>) -> Vec<Answered> {
    let audits = audits(facts.events);
    let attempts = attempts(facts.events, facts.uuid);
    let broken = unexplained(facts.board, &audits);
    let mut rows = Vec::new();
    for item in &facts.board.items {
        if item.id.section != Section::Decide {
            continue;
        }
        let touched = facts.picks.iter().any(|pick| pick.item == item.id)
            || attempts.iter().any(|attempt| attempt.item == item.id);
        if !touched {
            continue;
        }
        if let Some(line) = judge(facts, item, &audits, &attempts, broken) {
            rows.push(line);
        }
    }
    rows
}

/// The line of one touched item, or none when only an earlier opening of its
/// id was answered.
fn judge(
    facts: &Facts<'_>,
    item: &Item,
    audits: &[Audit],
    attempts: &[Attempt],
    broken: Option<&str>,
) -> Option<Answered> {
    let id = item.id;
    let unknown = |why: String| Some(row(id, "unknown", why));
    if facts.uuid.is_empty() {
        return unknown("the session's own id cannot be read".to_owned());
    }
    if let Some(why) = facts.lost {
        return unknown(format!(
            "the journal is not whole ({why}); a choice or a relay may sit in the lost part"
        ));
    }
    if let Some(why) = broken {
        return unknown(why.to_owned());
    }
    let (opened, changed) = match lifetime(audits, id) {
        Ok(times) => times,
        Err(why) => return unknown(why.to_owned()),
    };
    let offered = choice::parse(&item.text).map_or(0, |choices| choices.options.len());
    let picks: Vec<&Pick> = facts
        .picks
        .iter()
        .filter(|pick| pick.item == id && pick.at > opened)
        .filter(|pick| (1..=offered).contains(&pick.choice))
        .collect();
    let relays: Vec<&Attempt> = attempts
        .iter()
        .filter(|attempt| attempt.item == id && attempt.at > opened)
        .collect();
    if relays.is_empty() {
        // A choice made before the item's newest change was made on other
        // words: the options may differ.
        let current: Vec<&Pick> = picks
            .iter()
            .copied()
            .filter(|pick| pick.at > changed)
            .collect();
        let Some(newest) = current.last() else {
            let before = picks.last()?;
            return unknown(format!(
                "the item changed after the owner's choice (ask {}), which was made on other words",
                before.ask
            ));
        };
        let earlier = current
            .iter()
            .filter(|pick| pick.choice != newest.choice)
            .count();
        let also = if earlier == 0 {
            String::new()
        } else {
            format!("; {earlier} earlier choice(s) differ")
        };
        return Some(row(
            id,
            "held",
            format!(
                "owner chose {} at {} (ask {}); nothing routes it; unresolved, no automatic replay{also}",
                newest.choice, newest.ts, newest.ask
            ),
        ));
    }
    Some(relayed(item, &relays, &picks, changed))
}

fn lifetime(audits: &[Audit], id: Id) -> Result<(usize, usize), &'static str> {
    let opened = opening(audits, id)
        .ok_or("no board audit event opens it")?
        .at;
    let mut changed = opened;
    for row in audits.iter().filter(|row| row.at > opened) {
        if row.removed.contains(&id) {
            return Err("the audit removed it, yet the board holds it");
        }
        if row.changed.contains(&id) {
            changed = row.at;
        }
    }
    Ok((opened, changed))
}

/// Since when `id` waits: the newest audit that added it, whatever its text became. Nothing
/// when the journal does not explain the board or removed the item later.
pub(crate) fn waits_since(board: &Desk, events: &[Event], id: Id) -> Option<Timestamp> {
    let audits = audits(events);
    if unexplained(board, &audits).is_some() {
        return None;
    }
    lifetime(&audits, id).ok()?;
    opening(&audits, id).map(|audit| audit.ts)
}

/// The refusal of a second tap on an answered decision, for every surface.
pub(crate) fn answered_words(id: Id, n: usize, label: &str) -> String {
    format!("{id} is answered: {n}) {label}. Type {id} <other number> to change it.")
}

/// Only a proved choice blocks another choice from the phone.
pub(crate) fn answer(dir: &Path, board: &Desk, item: &Item, events: &[Event]) -> Option<usize> {
    chosen(dir, board, item, events).map(|(choice, _)| choice)
}

/// The option of `item` the journal proves the owner chose, and the console ask
/// whose line carried it.
pub(crate) fn chosen(
    dir: &Path,
    board: &Desk,
    item: &Item,
    events: &[Event],
) -> Option<(usize, String)> {
    let history = audits(events);
    if unexplained(board, &history).is_some() {
        return None;
    }
    let id = item.id;
    let (_, changed) = lifetime(&history, id).ok()?;
    let offered = choice::parse(&item.text)?.options.len();
    picks(dir, events, &crate::meta::session_id_in(dir))
        .iter()
        .rev()
        .find(|p| p.item == id && p.at > changed && (1..=offered).contains(&p.choice))
        .map(|p| (p.choice, p.ask.clone()))
}

/// The line of an item with at least one relay for its present opening.
fn relayed(item: &Item, relays: &[&Attempt], picks: &[&Pick], changed: usize) -> Answered {
    let id = item.id;
    let unsure: Vec<&Attempt> = relays
        .iter()
        .copied()
        .filter(|attempt| matches!(attempt.outcome, Outcome::Uncertain))
        .collect();
    if !unsure.is_empty() {
        return row(
            id,
            "stop",
            format!(
                "relay {} uncertain, do not send again; the orchestrator adjudicates",
                ids(&unsure)
            ),
        );
    }
    let sent: Vec<&Attempt> = relays
        .iter()
        .copied()
        .filter(|attempt| matches!(attempt.outcome, Outcome::Sent))
        .collect();
    let Some(newest) = sent.last() else {
        return row(
            id,
            "stop",
            format!(
                "relay {} not delivered; a retry needs the orchestrator's adjudication",
                ids(relays)
            ),
        );
    };
    let answers: HashSet<&str> = sent
        .iter()
        .map(|attempt| answer_of(&attempt.task))
        .collect();
    if answers.len() > 1 {
        return row(
            id,
            "stop",
            format!("conflicting answers sent by relays {}", ids(&sent)),
        );
    }
    let unproved = |why: String| row(id, "unknown", why);
    let Some(cited) = newest.cited.as_deref() else {
        return unproved(format!("relay {} cites no owner ask", newest.id));
    };
    let Some(pick) = picks.iter().find(|pick| pick.ask == cited) else {
        return unproved(format!(
            "relay {} cites ask {cited}, which is no bare choice of this opening",
            newest.id
        ));
    };
    if newest.at <= changed {
        return unproved(format!("the item changed after relay {}", newest.id));
    }
    if pick.at <= changed {
        return unproved(format!(
            "ask {cited} was made before the item last changed, on other words"
        ));
    }
    if pick.at >= newest.at {
        return unproved(format!("ask {cited} does not precede relay {}", newest.id));
    }
    let quote = format!("{TASK}{id} ({}) with {}.", item.text, pick.choice);
    if newest.task != quote {
        return unproved(format!(
            "relay {} does not quote the item as it stands",
            newest.id
        ));
    }
    row(
        id,
        "sent",
        format!(
            "owner chose {} at {} (ask {}); sent to {} at {} (relay {}); still on the board",
            pick.choice, pick.ts, pick.ask, newest.target, newest.ts, newest.id
        ),
    )
}

#[cfg(test)]
#[path = "answered_tests.rs"]
mod tests;
