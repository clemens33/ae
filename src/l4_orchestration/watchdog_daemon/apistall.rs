//! One stall per tool start and failing turn. Reservations, including ones
//! whose helper never returned, spend the seat's budget across starts.

use std::io::Write;

use super::{ACTOR, Acting, Cycle, Effect, Event, Timestamp, dialogwatch::Sight};
use crate::watchdog::{self, API_RETRY_ACTION, API_RETRY_TEXT};
use crate::{deliver, store};

const OPEN: &str = "api-stall";
const CLEAR: &str = "api-recovered";
const TRY: &str = "api-attempt";
const RAN: &str = "api-turn-seen";
const NOTICE: &str = "api-stall-notice";
const TOLD: &str = "api-stall-told";
const ACTIONS: [&str; 6] = [OPEN, CLEAR, TRY, RAN, NOTICE, API_RETRY_ACTION];

/// The rows are in append order, already restricted to this seat. A
/// reservation needs a matching result and echo or an observed running turn.
fn due(
    on: &Acting<'_>,
    session: &str,
    rows: &[Event],
    now: i64,
    failure: Option<&(u64, Option<String>)>,
    (free, running): (bool, bool),
    tried: bool,
) -> Option<(&'static str, String, String)> {
    let age = |row: &Event| on.seen.suspended.awake_secs(row.ts.epoch(), now);
    let start = on.seen.start.as_deref()?;
    let episode = rows
        .iter()
        .rposition(|e| matches!(e.action.as_str(), OPEN | CLEAR))
        .map_or(&[][..], |at| &rows[at..]);
    let first = episode.first().filter(|e| e.action == OPEN);
    let last = episode.iter().rfind(|e| e.action == TRY);
    let told = episode.iter().any(|e| e.action == NOTICE);
    let witnessed = last.is_some_and(|attempt| {
        episode
            .iter()
            .any(|e| e.action == RAN && e.reference == attempt.reference)
    });
    let Some((hash, echo)) = failure else {
        first?;
        if running && !told {
            let reference = last?.reference.as_ref()?;
            if witnessed || !reference.starts_with(&format!("{start}:")) {
                return None;
            }
            return Some((RAN, reference.clone(), "API retry ran".into()));
        }
        if !running && last.is_some() && !witnessed {
            return None;
        }
        return Some((CLEAR, start.into(), "API error no longer current".into()));
    };
    let cell = format!("{start}:{hash:x}");
    let Some(first) = first.filter(|row| {
        row.reference.as_deref().is_some_and(|key| {
            key == cell
                || (last.is_some() && key.rsplit_once(':').is_some_and(|(id, _)| id == start))
        })
    }) else {
        return Some((OPEN, cell, "API error at the end of the turn".into()));
    };
    let uncertain = last.filter(|_| !witnessed).is_some_and(|attempt| {
        let result = episode
            .iter()
            .rfind(|e| e.action == API_RETRY_ACTION && e.reference == attempt.reference);
        !result.is_some_and(|e| {
            e.outcome.as_deref() == Some("refused")
                || (watchdog::reach_landing(e)
                    && echo.is_some()
                    && e.reference.as_deref().and_then(|r| r.rsplit(':').next()) == echo.as_deref())
        })
    });
    let mut recent = rows
        .iter()
        .rev()
        .filter(|row| row.action == TRY && age(row) < 21_600);
    let count = recent.clone().count();
    if uncertain || count >= 3 || (!free && age(first) >= 1_800) {
        if told {
            return None;
        }
        let text = format!(
            "{session}/{} (pane {}) has had a connection error since {} after {count} tries. Check the connection and the input box before continuing.",
            on.agent, on.pane, first.ts
        );
        return Some((NOTICE, crate::launch::generate_uuid(), text));
    }
    if tried || !free || age(first) < 120 || recent.next().is_some_and(|row| age(row) < 1_200) {
        return None;
    }
    let id = crate::launch::generate_uuid();
    let tag = &id[24..];
    Some((
        TRY,
        format!("{cell}:{tag}"),
        format!("{API_RETRY_TEXT} [{tag}]"),
    ))
}

impl Cycle<'_> {
    pub(super) fn api_stall(
        &self,
        on: &Acting<'_>,
        sight: &Sight<'_>,
        (now, tried): (i64, &mut bool),
        effects: &mut Vec<Effect>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let ours = |e: &Event| {
            e.actor == ACTOR
                && ACTIONS.contains(&e.action.as_str())
                && watchdog::event_is_addressed_to_in(e, sight.key, on.slot, on.agent)
        };
        if let Some(row) = on
            .events
            .iter()
            .rfind(|row| ours(row) && matches!(row.action.as_str(), OPEN | CLEAR | NOTICE))
            && row.action == NOTICE
        {
            self.follow_notice(on, row, err)?;
        }
        let Some(buf) = sight.capture else {
            return Ok(());
        };
        let failure = watchdog::api_observation(buf, sight.bin);
        let pending = on.events.iter().rfind(|e| ours(e));
        if failure.is_none()
            && (pending.is_none_or(|e| e.action == CLEAR) || on.seen.human_prompt.is_some())
        {
            return Ok(());
        }
        if failure.is_some() {
            effects.retain(|e| {
                !matches!(
                    e,
                    Effect::Nudge
                        | Effect::SweepNudge
                        | Effect::DoneChallenge { .. }
                        | Effect::WaitChallenge { .. }
                        | Effect::TargetMoved { .. }
                )
            });
        }
        let running = failure.is_none() && crate::harness_state::running_turn(buf, sight.bin);
        let free = !running
            && on.seen.human_prompt.is_none()
            && deliver::input_ready_gated(
                self.server,
                on.pane,
                sight.tool.input_model(),
                deliver::VoiceGate::of(self.meta_dir, on.slot, Some(sight.tool)),
            );
        if failure.is_none() && !running && (!free || sight.frame != super::HarnessState::Idle) {
            return Ok(());
        }
        let journal = self.journal();
        let seat = (on.agent, on.slot);
        let store = store::open(self.meta_dir);
        let Ok(held) = store.hold_events() else {
            return Ok(());
        };
        let mut rows = match held.read() {
            store::SourceRead::Absent => Vec::new(),
            source => match crate::autotrust::ledger(source) {
                Ok(events) => events,
                Err(_) => return Ok(()),
            },
        };
        rows.retain(ours);
        let Some((action, reference, text)) = due(
            on,
            self.session,
            &rows,
            now,
            failure.as_ref(),
            (free, running),
            *tried,
        ) else {
            return Ok(());
        };
        // A held retry is not booked; the next cycle looks again.
        if action == TRY && self.helper.holds_work(on.slot) {
            return Ok(());
        }
        let at = Timestamp::from_epoch(now);
        let line = journal.referring_line_at(at, action, seat, &reference, &text, &[]);
        if let Err(why) = held.append_event(&line) {
            writeln!(err, "ae: {action} for {} not recorded: {why}", on.agent)?;
            return Ok(());
        }
        drop(held);
        if action == TRY {
            *tried = true;
            self.retry_api(on, at, (&reference, &text), err)?;
        } else if action == NOTICE {
            if super::in_lead_pair(on.slot, self.lead_pair) {
                journal.tell_once(&reference, &text, err)?;
            }
            self.tell_peers(on, TOLD, (&text, &reference), err);
        }
        Ok(())
    }

    /// While an API notice stands, its copies that waited are paid, and the
    /// owner delivery of one a prior cycle booked is repaired.
    fn follow_notice(
        &self,
        on: &Acting<'_>,
        row: &Event,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let Some(key) = row.reference.as_deref() else {
            return Ok(());
        };
        self.pay_waiting(on, TOLD, key, err);
        if super::in_lead_pair(on.slot, self.lead_pair)
            && let Some(text) = row.summary.as_deref()
            && !on
                .events
                .iter()
                .any(|event| super::told_of(event) == Some(key))
        {
            self.journal().tell_once(key, text, err)?;
        }
        Ok(())
    }

    fn retry_api(
        &self,
        on: &Acting<'_>,
        at: Timestamp,
        (reference, text): (&str, &str),
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let sent = self.deliver_with(
            on.agent,
            text,
            (API_RETRY_ACTION, text),
            (Some(reference), None),
            Some(on.slot),
            &[("AE_SEND_DEFER_SEC", "0")],
        );
        if super::quota_delivery(&sent) == super::QuotaDelivery::Retryable {
            let refused = self.journal().referring_line_at(
                at,
                API_RETRY_ACTION,
                (on.agent, on.slot),
                reference,
                "API retry refused before input",
                &[("outcome", "refused")],
            );
            if let Err(why) = store::open(self.meta_dir).append_event(&refused) {
                writeln!(err, "ae: API refusal not recorded: {why}")?;
            }
        }
        Ok(())
    }
}
