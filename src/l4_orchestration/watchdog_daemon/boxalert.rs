//! A lead's input box blocked a delivery. Journal only changes of observation,
//! never the contents of the box. The first sighting and the owner's receipt
//! must both outlive a watchdog restart.

use super::dialogwatch::Sight;
use super::{ACTOR, Cycle, Event, Timestamp, told_of, tracked};
use crate::deliver::region::Occupancy;
use crate::deliver::{self, DeferHeld};
use crate::events::SessionKey;
use crate::watchdog::{
    BOX_FREE as FREE, BOX_OCCUPIED as HELD, BOX_UNREADABLE as GAP, event_is_addressed_to_in,
    reach_cut, reach_landing,
};
use std::hash::{BuildHasher, RandomState};
use std::io::Write;

/// Only the delivery's own clause counts. The sender's words after it
/// can name any refusal, including one for a different seat.
fn draft_refusal(row: &Event) -> bool {
    if row.action != tracked::ABANDONED_ACTION
        || row.actor == tracked::CONSOLE_SINK
        || row.unverifiable.is_some()
    {
        return false;
    }
    let Some((head, _)) = row.summary.as_deref().and_then(|s| s.split_once("; ")) else {
        return false;
    };
    [DeferHeld::ComposerOccupied, DeferHeld::OccupiedAndViewed]
        .iter()
        .any(|held| head == format!("refused: {}", held.describe()))
}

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
            (_, _, Some(active)) if draft_refusal(row) => active.refused = true,
            (_, _, None) if draft_refusal(row) => prior = Some(row.ts.epoch()),
            _ => {}
        }
    }
    open
}

impl Cycle<'_> {
    /// The history has no styles. The gate needs the visible, styled pane
    /// for live prompts and hints, including Claude's queue placeholder.
    fn box_occupancy(&self, sight: &Sight<'_>, dead: bool) -> Occupancy {
        let model = sight.tool.input_model();
        let Some(history) = sight.capture else {
            return Occupancy::Unreadable;
        };
        if dead
            || !model.is_modelled()
            || crate::watchdog::human_prompt_class(history, sight.bin).is_some()
        {
            return Occupancy::Unreadable;
        }
        let Some(frame) = crate::transport::capture_screen(
            self.server,
            sight.pane,
            crate::tmux::Styling::Escapes,
        ) else {
            return Occupancy::Unreadable;
        };
        deliver::box_occupancy(&frame, sight.tool)
    }

    pub(super) fn box_alert(
        &self,
        sight: &Sight<'_>,
        dead: bool,
        typing: bool,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let journal = self.journal();
        let draft = self.box_occupancy(sight, dead);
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
            _ if active.told => Ok(()),
            Occupancy::Unreadable if active.visible => {
                journal.record_routed(GAP, seat, id, "input box unreadable", err)
            }
            Occupancy::Occupied if !active.visible => {
                journal.record_routed(HELD, seat, id, "input box occupied", err)
            }
            Occupancy::Occupied if active.refused && !typing => {
                let message = active.notice(self.session, sight.agent);
                journal.tell_once(id, &message, err)
            }
            _ => Ok(()),
        }
    }
}

impl Blockage<'_> {
    fn notice(&self, session: &str, agent: &str) -> String {
        let since = self.first.ts;
        format!(
            "@{session}:{agent} — its input box holds unsent text since {since}. Check the pane and send or clear that text."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(minute: i64, actor: &str, action: &str, summary: &str) -> Event {
        let ts = Timestamp::from_epoch(minute * 60);
        Event::parse_line(&format!(
            r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}","target":"lead","ref":"box-1","summary":"{summary}"}}"#
        ))
        .expect("box observation")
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
