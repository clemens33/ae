//! A lead's input box blocked a delivery. Journal only changes of observation,
//! never the contents of the box. The first sighting and the owner's receipt
//! must both outlive a watchdog restart.

use super::dialogwatch::Sight;
use super::{ACTOR, Cycle, Event, Timestamp, told_of, tracked};
use crate::deliver;
use crate::deliver::region::Occupancy;
use crate::events::SessionKey;
use crate::watchdog::{
    BOX_FREE as FREE, BOX_OCCUPIED as HELD, BOX_UNREADABLE as GAP, event_is_addressed_to_in,
    reach_cut, reach_landing,
};
use std::hash::{BuildHasher, RandomState};
use std::io::Write;

struct Blockage<'a> {
    first: &'a Event,
    visible: bool,
    refused: bool,
    told: bool,
}

/// Append order distinguishes even two blockages in the same second.
fn blockage<'a>(
    events: &'a [Event],
    key: SessionKey<'_>,
    slot: &str,
    agent: &str,
    interval_secs: u64,
) -> Option<Blockage<'a>> {
    let start = reach_cut(events, key, slot, agent).map_or(0, |cut| cut.pos + 1);
    let mut open: Option<Blockage<'_>> = None;
    // The delivery can time out before the next cycle, even between
    // the cycle's journal read and its first recorded sighting.
    let mut prior = None;
    for row in &events[start..] {
        if let Some(reference) = told_of(row) {
            if let Some(active) = &mut open
                && active.first.reference.as_deref() == Some(reference)
            {
                active.told = true;
            }
            continue;
        }
        if !event_is_addressed_to_in(row, key, slot, agent) {
            continue;
        }
        if (row.actor == ACTOR && row.action == FREE) || reach_landing(row) {
            open = None;
            prior = None;
            continue;
        }
        match (row.actor.as_str(), row.action.as_str(), &mut open) {
            (ACTOR, HELD, None) if row.reference.is_some() => {
                open = Some(Blockage {
                    first: row,
                    visible: true,
                    refused: prior.is_some_and(|at| row.ts.epoch().abs_diff(at) <= interval_secs),
                    told: false,
                });
            }
            (ACTOR, HELD, Some(active)) => active.visible = true,
            (ACTOR, GAP, Some(active)) => active.visible = false,
            (_, _, Some(active)) if deliver::draft_refusal(row) => active.refused = true,
            (_, _, None) if deliver::draft_refusal(row) => prior = Some(row.ts.epoch()),
            _ => {}
        }
    }
    open
}

/// The two durable reachability readings share one owner notice. A receipt
/// for the same occupied box covers this alert even if the draft later clears.
fn standing_alert(
    rows: &[Event],
    sight: &Sight<'_>,
    launch: Option<&str>,
    started: Option<i64>,
    lead_pair: bool,
) -> Option<usize> {
    let (key, slot, agent) = (sight.key, sight.slot, sight.agent);
    let alerts = crate::session::alerts_since_in(rows, key.name, slot, agent, started);
    let booked = crate::watchdog::reach_stand(rows, key, slot, agent, launch);
    let failed = alerts.failure.filter(|&at| {
        let start = rows[at].reference.as_deref().filter(|id| !id.is_empty());
        sight.start.is_none() || start.is_none() || start == sight.start
    });
    owner_alert(slot, lead_pair, failed, booked)
}

/// Which seats may put a standing failure on the owner's phone. The brief
/// also shows a worker's seat-level failure to the human.
fn owner_alert(
    slot: &str,
    lead_pair: bool,
    failure: Option<usize>,
    booked: Option<usize>,
) -> Option<usize> {
    if !super::in_lead_pair(slot, lead_pair) {
        return None;
    }
    failure.into_iter().chain(booked).min()
}

/// The notice covers unsent text until the next empty box or delivery.
/// An unreadable sighting cannot prove that the box is free.
fn same_draft(rows: &[Event], key: SessionKey<'_>, slot: &str, agent: &str) -> bool {
    !rows.iter().any(|row| {
        event_is_addressed_to_in(row, key, slot, agent)
            && ((row.actor == ACTOR && row.action == FREE) || reach_landing(row))
    })
}

/// None means the failure needs a notice now. Otherwise the result says
/// whether to suppress a separate box notice. A failed challenge can book an
/// alert while the owner types. An empty box gives no evidence of a blocker.
fn draft_coverage(
    events: &[Event],
    at: usize,
    (key, slot, agent): (SessionKey<'_>, &str, &str),
    interval: u64,
    draft: Occupancy,
    typing: bool,
    local: impl FnOnce() -> bool,
) -> Option<bool> {
    if draft == Occupancy::Idle {
        return Some(false);
    }
    if draft == Occupancy::Occupied && typing {
        return Some(true);
    }
    // A visible draft after a gap also proves the same open box.
    let prior = blockage(&events[..=at], key, slot, agent, interval)
        .filter(|active| active.told && (active.visible || draft == Occupancy::Occupied))
        .and_then(|active| active.first.reference.as_deref())?;
    if events[..=at]
        .iter()
        .any(|row| row.action == "owner-receipt" && told_of(row) == Some(prior))
        || local()
    {
        return Some(same_draft(&events[at..], key, slot, agent));
    }
    None
}

/// Two unknown starts may agree. A known start never pairs with an unknown one.
pub(super) type Free = (String, Option<String>, usize, Timestamp);

#[derive(PartialEq, Eq)]
enum Attempt {
    Refused,
    Unconfirmed,
    Unknown,
}

/// A watchdog challenge refused before paste can carry the unconfirmed
/// prefix too. A peer can quote that marker in the body of a real paste.
fn turn(row: &Event) -> Attempt {
    let summary = row.summary.as_deref();
    if row.actor == ACTOR
        && summary.is_some_and(|text| text.contains(crate::watchdog::PRE_PASTE_MARKER))
    {
        Attempt::Refused
    } else if tracked::summary_is_unconfirmed(summary) {
        Attempt::Unconfirmed
    } else {
        Attempt::Unknown
    }
}

/// Only a proven refusal lets a free box end the alert. A later paste
/// without a receipt still needs a real landing, even after the booking.
fn last_attempt(rows: &[Event], sight: &Sight<'_>, at: usize) -> Attempt {
    let own = |row: &&Event| event_is_addressed_to_in(row, sight.key, sight.slot, sight.agent);
    for row in rows[at + 1..].iter().rev().filter(own) {
        if row.action == tracked::HELD_ACTION {
            return Attempt::Unknown;
        }
        if crate::events::pasted_turn(row) {
            match turn(row) {
                // A refusal paints nothing and cannot settle an earlier paste.
                // A quiet wake can quote the marker and is outside pasted_turn.
                Attempt::Refused
                    if crate::watchdog::reach::PRE_PASTE_ACTIONS.contains(&row.action.as_str())
                        && row.body_file.as_deref().is_none_or(str::is_empty)
                        && row.unverifiable.is_none() =>
                {
                    continue;
                }
                Attempt::Unconfirmed => return Attempt::Unconfirmed,
                _ => {}
            }
        }
        if row.unverifiable.is_some() || tracked::summary_is_unconfirmed(row.summary.as_deref()) {
            return Attempt::Unknown;
        }
    }
    for row in rows[..at].iter().rev().filter(own) {
        if crate::watchdog::refused_notice(row) {
            continue;
        }
        if row.action == tracked::ABANDONED_ACTION {
            if row.unverifiable.is_none()
                && row.summary.as_deref().is_some_and(|summary| {
                    summary.starts_with("refused: target stayed busy (")
                        && !tracked::summary_is_unconfirmed(Some(summary))
                })
            {
                return Attempt::Refused;
            }
            return Attempt::Unknown;
        }
        if row.action == tracked::HELD_ACTION {
            return Attempt::Unknown;
        }
        if crate::events::pasted_turn(row) || reach_landing(row) {
            return turn(row);
        }
    }
    Attempt::Unknown
}

impl Cycle<'_> {
    /// A lead's nudge failure and any seat's peer failure share the proof.
    /// A clear also releases the failed nudge budget for the next cycle.
    pub(super) fn check_free(
        &self,
        sight: &Sight<'_>,
        launch: Option<&str>,
        dead: bool,
        (before, now): (&[Free], &mut Vec<Free>),
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let events = sight.events;
        let failure = crate::session::alerts_since_in(
            events,
            self.session,
            sight.slot,
            sight.agent,
            self.started,
        )
        .failure;
        let peer = crate::watchdog::reach_stand(events, sight.key, sight.slot, sight.agent, launch);
        let Some(at) = failure.into_iter().chain(peer).max() else {
            return Ok(false);
        };
        let alert = &events[at];
        let reference = alert.reference.as_deref().unwrap_or_default();
        // The delivery check can prove the box empty even on an unknown
        // frame. A running turn vetoes that proof.
        if (!reference.is_empty() && sight.start.is_some_and(|start| start != reference))
            || sight.frame.is_busy()
            || last_attempt(events, sight, at) != Attempt::Refused
            || self.box_occupancy(sight, dead).0 != Occupancy::Idle
        {
            return Ok(false);
        }
        let proof = (
            sight.slot.to_owned(),
            sight.start.map(str::to_owned),
            at,
            alert.ts,
        );
        if before.contains(&proof) {
            self.journal().record_routed(
                "alert-cleared",
                (sight.agent, sight.slot),
                reference,
                crate::events::BOX_FREE_AGAIN,
                err,
            )?;
            return Ok(true);
        }
        now.push(proof);
        Ok(false)
    }

    /// Reconcile a standing alert, including one the previous installation
    /// booked. An older clear, landing or receipt can settle only its own run.
    fn tell_unreachable(
        &self,
        sight: &Sight<'_>,
        launch: Option<&str>,
        (draft, cause): (Occupancy, &str),
        typing: bool,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let events = sight.events;
        let standing =
            |rows: &[Event]| standing_alert(rows, sight, launch, self.started, self.lead_pair);
        let Some(at) = standing(events) else {
            return Ok(false);
        };
        let alert = &events[at];
        let key = format!("unreachable:{}:{}", sight.slot, alert.ts);
        let covered = format!("{key}:draft");
        let receipt = |row: &Event| told_of(row).is_some_and(|id| id == key || id == covered);
        if let Some(pos) = events[at..].iter().position(receipt) {
            let from = at + pos;
            return Ok(told_of(&events[from]) == Some(covered.as_str())
                && same_draft(&events[from..], sight.key, sight.slot, sight.agent));
        }
        let since = alert.ts;
        let (session, agent) = (self.session, sight.agent);
        let mut cause = cause;
        if draft == Occupancy::Idle {
            if last_attempt(events, sight, at) != Attempt::Unconfirmed {
                return Ok(false);
            }
            cause = "ae could not confirm submission. Check the pane before sending again.";
        } else if let Some(result) = draft_coverage(
            events,
            at,
            (sight.key, sight.slot, agent),
            self.knobs.interval_secs,
            draft,
            typing,
            || self.journal().owner_target().is_none(),
        ) {
            return Ok(result);
        }
        let occupied = draft == Occupancy::Occupied;
        let reference = if occupied { &covered } else { &key };
        let age = finding_age(since);
        let message =
            format!("@{session}:{agent} is unreachable since {since} ({age} ago). {cause}");
        self.journal().tell_if(reference, &message, err, |rows| {
            standing(rows) == Some(at) && rows[at] == *alert && !rows[at..].iter().any(receipt)
        })?;
        Ok(occupied)
    }

    /// The history has no styles. The gate needs the visible, styled pane
    /// for live prompts and hints, including Claude's queue placeholder.
    fn box_occupancy(&self, sight: &Sight<'_>, dead: bool) -> (Occupancy, &'static str) {
        const UNKNOWN: (Occupancy, &str) = (
            Occupancy::Unreadable,
            "The input box is unreadable. Check the pane and restore the tool.",
        );
        if dead {
            return (
                Occupancy::Unreadable,
                "Its tool is dead. Check the pane and relaunch the seat.",
            );
        }
        let Some(history) = sight.capture else {
            return UNKNOWN;
        };
        if crate::watchdog::human_prompt_class(history, sight.bin).is_some() {
            return (
                Occupancy::Unreadable,
                "A dialog needs an answer. Check the pane and answer it.",
            );
        }
        if !sight.tool.input_model().is_modelled() {
            return UNKNOWN;
        }
        let Some(frame) = crate::transport::capture_screen(
            self.server,
            sight.pane,
            crate::tmux::Styling::Escapes,
        ) else {
            return UNKNOWN;
        };
        match deliver::box_occupancy(&frame, sight.tool) {
            Occupancy::Occupied => (
                Occupancy::Occupied,
                "Its input box holds unsent text. Check the pane and send or clear that text.",
            ),
            Occupancy::Idle => (Occupancy::Idle, ""),
            Occupancy::Unreadable => UNKNOWN,
        }
    }

    pub(super) fn box_alert(
        &self,
        sight: &Sight<'_>,
        dead: bool,
        typing: bool,
        launch: Option<&str>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let journal = self.journal();
        let (draft, cause) = self.box_occupancy(sight, dead);
        let covered = self.tell_unreachable(sight, launch, (draft, cause), typing, err)?;
        let seat = (sight.agent, sight.slot);
        let Some(active) = blockage(
            sight.events,
            sight.key,
            sight.slot,
            sight.agent,
            self.knobs.interval_secs,
        ) else {
            if draft == Occupancy::Occupied {
                let entropy = RandomState::new().hash_one(seat);
                let id = tracked::request_id("box", Timestamp::now(), entropy);
                journal.record_routed(HELD, seat, &id, "input box occupied", err)?;
            }
            return Ok(());
        };
        let Some(id) = active.first.reference.as_deref() else {
            return Ok(());
        };
        match draft {
            Occupancy::Idle => journal.record_routed(FREE, seat, id, "input box empty", err),
            Occupancy::Unreadable if active.visible => {
                journal.record_routed(GAP, seat, id, "input box unreadable", err)
            }
            Occupancy::Occupied if !active.visible => {
                journal.record_routed(HELD, seat, id, "input box occupied", err)
            }
            // A seat that asks gets no box alert until the question is over. The rows go on,
            // so a delivery refused meanwhile is still told then.
            Occupancy::Occupied
                if !active.told
                    && active.refused
                    && !typing
                    && !covered
                    && !self.helper.asks(sight.slot) =>
            {
                let message = active.notice(self.session, sight.agent);
                journal.tell_once(id, &message, err)
            }
            _ => Ok(()),
        }
    }
}

fn finding_age(since: Timestamp) -> String {
    crate::time::age(Some(Timestamp::now().epoch().saturating_sub(since.epoch())))
}

impl Blockage<'_> {
    fn notice(&self, session: &str, agent: &str) -> String {
        let since = self.first.ts;
        let age = finding_age(since);
        format!(
            "@{session}:{agent} — its input box holds unsent text since {since} ({age} ago). Check the pane and send or clear that text."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workers_standing_seat_alert_stays_off_the_phone() {
        let booked = Some(3);
        assert_eq!(owner_alert("main", false, None, booked), booked);
        assert_eq!(owner_alert("worker.0", true, None, booked), booked);
        assert_eq!(owner_alert("worker.0", false, None, booked), None);
        assert_eq!(owner_alert("spawned.0", true, None, booked), None);
    }

    fn row(minute: i64, actor: &str, action: &str, summary: &str) -> Event {
        let ts = Timestamp::from_epoch(minute * 60);
        Event::parse_line(&format!(
            r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}","target":"lead","ref":"box-1","summary":"{summary}"}}"#
        ))
        .expect("box observation")
    }

    #[test]
    fn a_told_failure_stops_covering_text_after_an_empty_box() {
        let key = SessionKey::named("port");
        let gap = row(10, ACTOR, GAP, "unreadable");
        let clear = row(11, ACTOR, FREE, "empty");
        let next = row(12, ACTOR, HELD, "occupied");
        assert!(same_draft(
            &[gap.clone(), next.clone()],
            key,
            "main",
            "lead"
        ));
        assert!(!same_draft(&[gap, clear, next], key, "main", "lead"));
    }

    #[test]
    fn a_told_box_before_a_standing_alert_claims_only_its_original_text() {
        let session = SessionKey::named("port");
        let seat = ("main", "lead");
        let mut receipt = row(10, ACTOR, "owner-receipt", "owner told");
        receipt.target = None;
        let events = [
            row(9, ACTOR, HELD, "occupied"),
            receipt,
            row(11, ACTOR, "alert", "nudge unreachable/occupied"),
            row(12, ACTOR, FREE, "empty"),
            row(13, ACTOR, HELD, "occupied"),
        ];
        let decision = |rows: &[Event], draft, typing| {
            draft_coverage(
                rows,
                2,
                (session, seat.0, seat.1),
                60,
                draft,
                typing,
                || false,
            )
        };
        assert_eq!(
            decision(&events[..3], Occupancy::Occupied, false),
            Some(true)
        );
        assert_eq!(decision(&events, Occupancy::Occupied, false), Some(false));
        let untold = &events[2..];
        let pending = |draft, typing| {
            draft_coverage(
                untold,
                0,
                (session, seat.0, seat.1),
                60,
                draft,
                typing,
                || false,
            )
        };
        assert_eq!(pending(Occupancy::Occupied, true), Some(true));
        assert_eq!(pending(Occupancy::Idle, false), Some(false));
        assert_eq!(pending(Occupancy::Occupied, false), None);
        assert_eq!(pending(Occupancy::Unreadable, false), None);
    }

    #[test]
    fn boxalert_a_refusal_can_precede_the_first_sighting_by_one_interval() {
        let refusal = row(
            9,
            "peer",
            tracked::ABANDONED_ACTION,
            "refused: target stayed busy (composer occupied); ask",
        );
        let first = row(10, ACTOR, HELD, "occupied");
        let refused = |events: &[Event], interval| {
            blockage(events, SessionKey::named("port"), "main", "lead", interval)
                .expect("open blockage")
                .refused
        };
        let pair = [refusal, first];
        assert!(refused(&pair, 60));
        assert!(!refused(&pair, 59));
        for reset in [
            row(9, ACTOR, FREE, "empty"),
            row(9, "peer", "send", "landed"),
            row(9, "peer", "spawn", "new seat"),
        ] {
            assert!(!refused(&[pair[0].clone(), reset, pair[1].clone()], 60));
        }
    }

    #[test]
    fn d7_boxalert_names_a_draft_after_a_viewer_once() {
        let mut events = vec![
            row(9, ACTOR, tracked::ABANDONED_ACTION, "refused: viewer; ask"),
            row(10, ACTOR, HELD, "occupied"),
        ];
        let owes = |rows: &[Event]| {
            let active = blockage(rows, SessionKey::named("port"), "main", "lead", 60)
                .expect("the same box");
            active.refused && !active.told
        };
        assert!(!owes(&events));
        events.push(row(
            11,
            ACTOR,
            tracked::ABANDONED_ACTION,
            "refused: target stayed busy (composer occupied); ask",
        ));
        assert!(owes(&events));
        let mut receipt = row(12, ACTOR, "owner-receipt", "owner told");
        receipt.target = None;
        events.push(receipt);
        assert!(!owes(&events));
    }

    #[test]
    fn boxalert_a_landed_delivery_ends_an_open_blockage() {
        let events = [
            row(10, ACTOR, HELD, "occupied"),
            row(
                11,
                "peer",
                tracked::ABANDONED_ACTION,
                "refused: target stayed busy (composer occupied); ask",
            ),
            row(12, "peer", "send", "landed"),
        ];
        assert!(blockage(&events, SessionKey::named("port"), "main", "lead", 60).is_none());
    }

    #[test]
    fn boxalert_since_is_the_first_sighting_even_after_a_gap() {
        let events = [
            row(10, ACTOR, HELD, "occupied"),
            row(
                12,
                "peer",
                tracked::ABANDONED_ACTION,
                "refused: target stayed busy (composer occupied); ask",
            ),
            row(13, ACTOR, GAP, "unreadable"),
            row(15, ACTOR, HELD, "occupied"),
        ];
        let active = blockage(&events, SessionKey::named("port"), "main", "lead", 60)
            .expect("the same blockage");
        assert!(active.visible && active.refused);
        let notice = active.notice("port", "lead");
        assert!(notice.contains("since 1970-01-01T00:10:00Z"), "{notice}");
    }
}
