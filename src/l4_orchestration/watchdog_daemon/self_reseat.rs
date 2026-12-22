//! The orchestrator's queued reseat, as the watchdog's cycle sees its pane:
//! ONE turn at an idle frame, the owed refusal notice first, else the claim
//! of a pending request ([`crate::reseat::request`]).

use super::accounting::Accounting;
use super::{Acting, Cycle, Effect, Event, Observation};
use crate::harness_state::HarnessState;
use crate::reseat::request;
use std::io::Write;
use std::path::Path;

/// The message text the claim's private send carries; the trigger reads none.
const PLACEHOLDER: &str = "self-reseat";

/// Why the cycle held the self-reseat: one variant per blocker, each with
/// its exact words ([`Hold::why`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hold {
    Settling,
    Continuation,
    CaptureUnavailable,
    HumanPrompt,
    Dead,
    Busy,
    FrameUnknown,
    HumanDraft,
    OwedNotice,
    AutoInFlight,
}

impl Hold {
    /// The blocker's words, as an expired request's refusal names it.
    pub(super) const fn why(self) -> &'static str {
        match self {
            Self::Settling => "the wake is settling",
            Self::Continuation => "the launch's continuation turn is owed",
            Self::CaptureUnavailable => "the main pane capture is unavailable",
            Self::HumanPrompt => "a prompt only the human answers is on screen",
            Self::Dead => "the seat is dead or its death is latched",
            Self::Busy => "the harness frame is busy",
            Self::FrameUnknown => "the harness frame is unknown",
            Self::HumanDraft => "the pane contains a human draft",
            Self::OwedNotice => "an earlier reseat notice is owed",
            Self::AutoInFlight => "an automatic move of the seat is in flight",
        }
    }
}

/// Book the seat's one self-reseat turn this cycle, or nothing: only at a
/// positively idle frame with no draft, no prompt and no death, never while
/// the wake settles, and never while a continuation is owed to this launch.
/// The booked turn owns the cycle's paste: nothing else is pasted with it.
/// Return the cycle's hold, if any, for an expired request's refusal.
/// The daemon books through [`book_typed`]; this string form is what the
/// hold tests read.
#[cfg(test)]
pub(super) fn book(
    booked: &mut Accounting,
    seen: &Observation,
    events: &[Event],
    at: (&Path, (&str, &str)),
    gates: (bool, bool),
) -> Option<&'static str> {
    book_typed(booked, seen, events, at, gates).map(Hold::why)
}

/// [`book`] with the typed hold, in the same order: the frame is judged
/// before the draft, so a caller that needs "unknown and no draft" checks the
/// draft itself.
pub(super) fn book_typed(
    booked: &mut Accounting,
    seen: &Observation,
    events: &[Event],
    (dir, seat): (&Path, (&str, &str)),
    (settling, continuation): (bool, bool),
) -> Option<Hold> {
    if settling {
        return Some(Hold::Settling);
    }
    if continuation {
        return Some(Hold::Continuation);
    }
    if !seen.capture_ok {
        return Some(Hold::CaptureUnavailable);
    }
    if seen.human_prompt.is_some() {
        return Some(Hold::HumanPrompt);
    }
    if seen.is_dead || booked.next.dead_latched {
        return Some(Hold::Dead);
    }
    match seen.harness.frame {
        HarnessState::Busy | HarnessState::CodexServiceWait => return Some(Hold::Busy),
        HarnessState::Unknown => return Some(Hold::FrameUnknown),
        HarnessState::Idle => {}
    }
    if seen.harness.human_draft {
        return Some(Hold::HumanDraft);
    }
    let (effect, hold) = if let Some(ending) = request::owed_notice(events, seat) {
        (
            Effect::SelfReseatNotice {
                reference: ending.reference.clone().unwrap_or_default(),
                text: request::notice_text(&ending, seat),
            },
            Some(Hold::OwedNotice),
        )
    } else if !request::pending(dir) {
        return None;
    } else if request::auto_in_flight(events, seat) {
        return Some(Hold::AutoInFlight);
    } else {
        (Effect::SelfReseatClaim, None)
    };
    booked
        .effects
        .retain(|effect| !effect.held_while_settling());
    booked.effects.push(effect);
    hold
}

impl Cycle<'_> {
    /// Hand the pending request to the trigger through the one exec site.
    pub(super) fn self_reseat_claim(
        &self,
        on: &Acting<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let delivery = self.deliver(
            on.agent,
            PLACEHOLDER,
            request::ATTEMPT_ACTION,
            "",
            None,
            None,
        );
        if delivery.code != Some(0) {
            writeln!(
                err,
                "ae: watchdog: self reseat of {} not started this cycle",
                on.agent
            )?;
        }
        Ok(())
    }

    /// Deliver the owed refusal or failure as the seat's turn, bound to its
    /// launch. The helper's own record under [`request::NOTICE_ACTION`] and
    /// `reference` is the receipt; a refused delivery stays owed.
    pub(super) fn self_reseat_notice(
        &self,
        on: &Acting<'_>,
        (reference, text): (&str, &str),
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let summary = format!("told {} how its requested reseat ended", on.agent);
        let delivery = self.deliver(
            on.agent,
            text,
            request::NOTICE_ACTION,
            &summary,
            Some(reference),
            Some(on.slot),
        );
        if delivery.code != Some(0) {
            writeln!(
                err,
                "ae: watchdog: the self reseat notice to {} is still owed",
                on.agent
            )?;
        }
        Ok(())
    }
}
