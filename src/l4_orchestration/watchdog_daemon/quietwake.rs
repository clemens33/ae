//! The watchdog half of `state working --until` (#225 F6, ruling D87 A).
//!
//! [`crate::watchdog::quietbound`] folds the bound from the journal. This
//! module acts on it once per seat and cycle, after the seat's accounting and
//! before its booked effects apply:
//!
//! - While the bound stands, the routine idle nudge is withheld. Every other
//!   verdict, alert and notification stays as the accounting booked it, and
//!   pane motion and turns keep their clocks.
//! - In the first cycle at or after the bound, the cycle books ONE routed
//!   [`DUE_ACTION`] receipt under every verdict, a dead or missing seat
//!   included, and it takes that cycle's routine nudge slot. The receipt is
//!   written under the journal lock after the fold is read again there, so a
//!   declaration that landed after the cycle's snapshot authorizes nothing.
//! - A clear pane then gets the one guarded wake, through the one delivery
//!   site, with a zero defer budget. A held condition (dead, missing, human
//!   prompt, usage limit, throttle, failed capture, busy frame) is named in
//!   the receipt and spends the wake, and so does a helper refusal. The
//!   receipt stands before the paste, so a crash between them loses the
//!   paste and never repeats it.
//! - During the wake settle the receipt still lands. Only this daemon may
//!   release the held paste, on the first free cycle, after a fresh journal
//!   read proves the same declaration and the same receipt. A restarted
//!   daemon starts with no owed paste.

use std::io::Write;

use super::{
    Cycle, Effect, Event, Journal, Observation, PaneState, Throttle, Verdict, read_events,
};
use crate::events::SessionKey;
use crate::store;
use crate::time::Timestamp;
use crate::watchdog::quietbound::{
    DUE_ACTION, QuietBound, WAKE_ACTION, due_summary, quiet_bound, wake_text,
};

/// Why a due wake was not pasted. The receipt names it and the wake is spent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hold {
    /// The seat's process or pane is dead.
    Dead,
    /// The roster seat has no pane.
    Missing,
    /// A prompt only the human may answer is drawn.
    Prompt,
    /// The vendor's usage limit stands.
    Limit,
    /// Upstream throttles the seat.
    Throttle,
    /// The pane could not be captured this cycle.
    Capture,
    /// The pane shows a running turn.
    Busy,
}

impl Hold {
    /// The condition as the receipt names it.
    const fn word(self) -> &'static str {
        match self {
            Self::Dead => "dead",
            Self::Missing => "missing",
            Self::Prompt => "human prompt",
            Self::Limit => "usage limit",
            Self::Throttle => "throttled",
            Self::Capture => "capture failed",
            Self::Busy => "busy",
        }
    }
}

/// The condition that holds a due wake on a seat with a pane, from this
/// cycle's captured facts and the accounting's verdict and next state. The
/// first match wins.
pub(super) fn hold_of(seen: &Observation, verdict: Verdict, next: &PaneState) -> Option<Hold> {
    if seen.is_dead || next.dead_latched || verdict == Verdict::Dead {
        Some(Hold::Dead)
    } else if seen.human_prompt.is_some() || verdict == Verdict::HumanPrompt {
        Some(Hold::Prompt)
    } else if seen.throttle == Some(Throttle::LimitReached)
        || next.limit_since.is_some()
        || verdict == Verdict::Limit
    {
        Some(Hold::Limit)
    } else if seen.throttle.is_some() || verdict == Verdict::Throttled {
        Some(Hold::Throttle)
    } else if !seen.capture_ok {
        Some(Hold::Capture)
    } else if seen.harness.frame.is_busy() {
        Some(Hold::Busy)
    } else {
        None
    }
}

/// A wake the settle held: the seat, the declaration and receipt positions
/// that authorize it, and the reason it repeats. Memory only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Owed {
    slot: String,
    agent: String,
    declared: usize,
    receipt: usize,
    reason: String,
}

/// One seat as the quiet step reads it this cycle.
pub(super) struct Sight<'a> {
    /// The cycle's journal snapshot.
    pub events: &'a [Event],
    /// The session's routing key.
    pub key: SessionKey<'a>,
    /// The seat's slot.
    pub slot: &'a str,
    /// The seat's agent name.
    pub agent: &'a str,
    /// The cycle's wall clock, which stamps the receipt.
    pub now: i64,
    /// The condition that holds a due wake, if any.
    pub hold: Option<Hold>,
}

/// Remove the routine idle nudge from a seat's booked effects.
fn withhold_nudge(effects: &mut Vec<Effect>) {
    effects.retain(|effect| !matches!(effect, Effect::Nudge));
}

impl Cycle<'_> {
    /// The quiet step of one seat with a pane, between its accounting and the
    /// application of `effects`: release a paste an earlier settle held,
    /// withhold the routine nudge while a bound stands, and book a due bound.
    pub(super) fn quiet_step(
        &self,
        sight: &Sight<'_>,
        effects: &mut Vec<Effect>,
        (settling, owed): (bool, &mut Vec<Owed>),
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if !settling
            && let Some(at) = owed
                .iter()
                .position(|held| held.slot == sight.slot && held.agent == sight.agent)
        {
            let held = owed.swap_remove(at);
            self.release(&held, sight.key, err)?;
        }
        let Some(bound) = quiet_bound(sight.events, sight.key, sight.slot, sight.agent) else {
            return Ok(());
        };
        if bound.holds(sight.now) {
            withhold_nudge(effects);
            return Ok(());
        }
        if !bound.due(sight.now) {
            return Ok(());
        }
        // The expiry owns this cycle's routine nudge slot.
        withhold_nudge(effects);
        let Some(receipt) = self.book_due(sight, &bound, err)? else {
            return Ok(());
        };
        if sight.hold.is_some() {
            return Ok(());
        }
        let wake = Owed {
            slot: sight.slot.to_owned(),
            agent: sight.agent.to_owned(),
            declared: bound.declared,
            receipt,
            reason: bound.reason.to_owned(),
        };
        if settling {
            owed.push(wake);
            return Ok(());
        }
        self.wake(&wake, err)
    }

    /// Book the due receipt of every roster seat with no pane: the wake is
    /// held as missing and spent.
    pub(super) fn quiet_missing(
        &self,
        live: &[String],
        (events, key): (&[Event], SessionKey<'_>),
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        for entry in &self.roster {
            if live.contains(&entry.reference()) {
                continue;
            }
            let sight = Sight {
                events,
                key,
                slot: &entry.slot,
                agent: &entry.name,
                now,
                hold: Some(Hold::Missing),
            };
            if let Some(bound) = quiet_bound(events, key, &entry.slot, &entry.name)
                && bound.due(now)
            {
                self.book_due(&sight, &bound, err)?;
            }
        }
        Ok(())
    }

    /// Append the routed receipt for `bound`, after reading the fold again
    /// under the journal lock: it must still name the same declaration, due
    /// and unspent. The receipt's position, or `None` when nothing was
    /// appended.
    fn book_due(
        &self,
        sight: &Sight<'_>,
        bound: &QuietBound<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<Option<usize>> {
        let summary = due_summary(bound.reason, sight.hold.map(Hold::word));
        let journal = Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        };
        let line = journal.referring_line_at(
            Timestamp::from_epoch(sight.now),
            DUE_ACTION,
            (sight.agent, sight.slot),
            "",
            &summary,
            &[],
        );
        let mut position = None;
        let decided = store::open(self.meta_dir).append_event_decided(|journal| {
            let rows = match &journal {
                store::SourceRead::Ready(bytes) => bytes.as_slice(),
                store::SourceRead::Absent => &[],
                store::SourceRead::Invalid(why) | store::SourceRead::Unreadable(why) => {
                    return Err(Some(why.clone()));
                }
            };
            let events: Vec<Event> = crate::event_text::read_lines(rows)
                .into_iter()
                .filter_map(|row| Event::parse_line(&String::from_utf8_lossy(row)).ok())
                .collect();
            let current = quiet_bound(&events, sight.key, sight.slot, sight.agent);
            if current.is_some_and(|now| now.declared == bound.declared && now.due(sight.now)) {
                position = Some(events.len());
                Ok(line)
            } else {
                Err(None)
            }
        });
        let why = match decided {
            Ok(Ok(())) => return Ok(position),
            Ok(Err(None)) => return Ok(None),
            Ok(Err(Some(why))) => why,
            Err(why) => why.to_string(),
        };
        writeln!(
            err,
            "ae: watchdog: quiet period receipt for {} not recorded: {why}",
            sight.agent
        )?;
        Ok(None)
    }

    /// Release a wake the settle held, once, when a fresh journal read still
    /// names the same declaration and the same receipt.
    fn release(
        &self,
        held: &Owed,
        key: SessionKey<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let events = read_events(self.meta_dir);
        let current = quiet_bound(&events, key, &held.slot, &held.agent);
        if current
            .is_some_and(|now| now.declared == held.declared && now.receipt == Some(held.receipt))
        {
            self.wake(held, err)?;
        }
        Ok(())
    }

    /// The one guarded wake attempt. A refusal spends it: the receipt
    /// already stands, and nothing retries.
    fn wake(&self, wake: &Owed, err: &mut impl Write) -> crate::error::Result<()> {
        let text = wake_text(&wake.reason);
        let summary = format!("quiet period over: {}", wake.reason);
        let delivery = self.deliver_with(
            &wake.agent,
            &text,
            (WAKE_ACTION, &summary),
            (None, None),
            Some(&wake.slot),
            &[("AE_SEND_DEFER_SEC", "0")],
        );
        if delivery.code != Some(0) {
            writeln!(
                err,
                "ae: watchdog: quiet wake of {} refused; its receipt spent the one attempt",
                wake.agent
            )?;
        }
        Ok(())
    }
}
