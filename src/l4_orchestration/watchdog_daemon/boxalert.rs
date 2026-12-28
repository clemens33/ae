//! A lead's input box blocked a delivery. Journal only changes of observation,
//! never the contents of the box. The first sighting and the owner's receipt
//! must both outlive a watchdog restart.

use super::dialogwatch::Sight;
use super::{ACTOR, Cycle, Event, Timestamp, told_of, tracked};
use crate::deliver::DeferHeld;
use crate::events::SessionKey;
use crate::watchdog::{event_is_addressed_to_in, reach_cut};
use std::hash::{BuildHasher, RandomState};
use std::io::Write;

const HELD: &str = "box-occupied";
const GAP: &str = "box-unreadable";
const FREE: &str = "box-free";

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
) -> Option<Blockage<'a>> {
    let start = reach_cut(events, key, slot, agent).map_or(0, |cut| cut.pos + 1);
    let mut open: Option<Blockage<'_>> = None;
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
        match (row.actor.as_str(), row.action.as_str(), &mut open) {
            (ACTOR, FREE, _) => open = None,
            (ACTOR, HELD, None) if row.reference.is_some() => {
                open = Some(Blockage {
                    first: row,
                    visible: true,
                    refused: false,
                    told: false,
                });
            }
            (ACTOR, HELD, Some(active)) => active.visible = true,
            (ACTOR, GAP, Some(active)) => active.visible = false,
            (_, _, Some(active)) if draft_refusal(row) => active.refused = true,
            _ => {}
        }
    }
    open
}

impl Cycle<'_> {
    pub(super) fn box_alert(
        &self,
        sight: &Sight<'_>,
        dead: bool,
        typing: bool,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let journal = self.journal();
        let draft = sight
            .capture
            .filter(|_| !dead)
            .and_then(|screen| crate::harness_state::human_draft(screen, sight.tool));
        let seat = (sight.agent, sight.slot);
        let Some(active) = blockage(sight.events, sight.key, sight.slot, sight.agent) else {
            if draft == Some(true) {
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
            Some(false) => journal.record_routed(FREE, seat, id, "input box empty", err),
            _ if active.told => Ok(()),
            None if active.visible => {
                journal.record_routed(GAP, seat, id, "input box unreadable", err)
            }
            Some(true) if !active.visible => {
                journal.record_routed(HELD, seat, id, "input box occupied", err)
            }
            Some(true) if active.refused && !typing => {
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

    #[test]
    fn boxalert_since_is_the_first_sighting_even_after_a_gap() {
        let row = |minute: i64, actor: &str, action: &str, summary: &str| {
            let ts = Timestamp::from_epoch(minute * 60);
            Event::parse_line(&format!(
                r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}","target":"lead","ref":"box-1","summary":"{summary}"}}"#
            ))
            .expect("box observation")
        };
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
        let active = blockage(&events, SessionKey::named("port"), "main", "lead")
            .expect("the same blockage");
        assert!(active.visible && active.refused);
        let notice = active.notice("port", "lead");
        assert!(notice.contains("since 1970-01-01T00:10:00Z"), "{notice}");
    }
}
