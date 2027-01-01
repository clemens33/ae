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
//!   written under the journal lock after the fold is read again there and
//!   still names the same declaration (position, ts, deadline and reason), so
//!   a declaration that landed or was rewritten after the cycle's snapshot
//!   authorizes nothing.
//! - A clear pane then gets the one guarded wake, through the one delivery
//!   site, with a zero defer budget. A held condition (dead pane, pane missing,
//!   human-only prompt, usage limit, throttle, failed capture, busy frame) is
//!   named in the receipt and spends the wake, and so does a helper refusal.
//!   The receipt stands before the paste, so a crash between them loses the
//!   paste and never repeats it. A delivered wake re-arms the measured Idle
//!   cadence; the legacy path for an unmeasured frame keeps its own clocks.
//! - During the wake settle the receipt still lands. Only this daemon may
//!   release the held paste, on the first free cycle, after a fresh journal
//!   read proves the same declaration and the same clear receipt, at the same
//!   position with the same ref and summary. The release judges
//!   the seat as it is then: a condition that holds it is written as one
//!   [`HELD_ACTION`] record and spends the wake. Either way the release takes
//!   that cycle's nudge slot. A restarted daemon starts with no owed paste.

use std::io::Write;

use super::{
    Cycle, Effect, Event, Journal, Observation, PaneState, Throttle, Verdict, read_events,
};
use crate::events::SessionKey;
use crate::store;
use crate::time::Timestamp;
use crate::watchdog::quietbound::{
    DUE_ACTION, HELD_ACTION, WAKE_ACTION, Witness, due_summary, held_summary, quiet_bound,
    wake_text,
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
    /// The condition as the records name it.
    pub(super) const fn word(self) -> &'static str {
        match self {
            Self::Dead => "dead pane",
            Self::Missing => "pane missing",
            Self::Prompt => "human-only prompt",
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

/// A wake the settle held: the seat, the declaration that authorizes it, and
/// the receipt position this daemon's own append produced. Memory only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Owed {
    slot: String,
    agent: String,
    witness: Witness,
    receipt: usize,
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
pub(super) fn withhold_nudge(effects: &mut Vec<Effect>) {
    effects.retain(|effect| !matches!(effect, Effect::Nudge));
}

/// The `ref` and summary of the receipt for the declaration `witness` names,
/// with the condition that held its wake, if any.
fn receipt_words(witness: &Witness, hold: Option<Hold>) -> (String, String) {
    (
        format!("{}/{}", witness.declared_ts, witness.until),
        due_summary(witness.until, &witness.reason, hold.map(Hold::word)),
    )
}

/// A delivered wake re-arms the seat's nudge cadence as a fresh start: the
/// nudge budget is whole again and, on a measured Idle frame, the idle clock
/// restarts now. The legacy path for an unmeasured frame judges pane motion
/// and the seat's own records, which a wake does not change, so it resumes
/// on its own clocks (plan r3 disposition, quietwork batch 3).
pub(super) fn rearm(state: &mut PaneState, now: i64) {
    if state.idle_since_epoch.is_some() {
        state.idle_since_epoch = Some(now);
    }
    state.nudge_count = 0;
    state.undelivered_streak = 0;
}

impl Cycle<'_> {
    /// The quiet step of one seat with a pane, between its accounting and the
    /// application of `effects`: release a paste an earlier settle held,
    /// withhold the routine nudge while a bound stands, and book a due bound.
    /// `state` is the seat's next pane state, which a delivered wake re-arms.
    /// Whether a wake took this cycle's turn of the seat: a release or a due
    /// wake was decided, so no other wake turn may follow it this cycle.
    pub(super) fn quiet_step(
        &self,
        sight: &Sight<'_>,
        (effects, state): (&mut Vec<Effect>, &mut PaneState),
        (settling, owed): (bool, &mut Vec<Owed>),
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        // A held seat keeps its wake: nothing is released, and no bound is spent.
        if self.helper.holds_work(sight.slot) {
            return Ok(false);
        }
        let mut took = false;
        if !settling
            && let Some(at) = owed
                .iter()
                .position(|held| held.slot == sight.slot && held.agent == sight.agent)
        {
            let held = owed.swap_remove(at);
            if let Some(delivered) = self.release(&held, (sight.key, sight.hold, sight.now), err)? {
                took = true;
                // The released wake owns this cycle's routine nudge slot.
                withhold_nudge(effects);
                if delivered {
                    rearm(state, sight.now);
                }
            }
        }
        let Some(bound) = quiet_bound(sight.events, sight.key, sight.slot, sight.agent) else {
            return Ok(took);
        };
        if bound.holds(sight.now) {
            withhold_nudge(effects);
            return Ok(took);
        }
        if !bound.due(sight.now) {
            return Ok(took);
        }
        // The expiry owns this cycle's routine nudge slot.
        withhold_nudge(effects);
        let witness = bound.witness();
        let Some(receipt) = self.book_due(sight, &witness, err)? else {
            return Ok(took);
        };
        if sight.hold.is_some() {
            return Ok(took);
        }
        let wake = Owed {
            slot: sight.slot.to_owned(),
            agent: sight.agent.to_owned(),
            witness,
            receipt,
        };
        if settling {
            owed.push(wake);
        } else {
            took = true;
            if self.wake(&wake, err)? {
                rearm(state, sight.now);
            }
        }
        Ok(took)
    }

    /// Book the due receipt of every roster seat with no pane: the wake is
    /// held as missing and spent. A wake an earlier settle held for a seat
    /// whose pane has gone since is refused as missing, on the record.
    pub(super) fn quiet_missing(
        &self,
        live: &[String],
        (events, key): (&[Event], SessionKey<'_>),
        now: i64,
        (settling, owed): (bool, &mut Vec<Owed>),
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        for entry in &self.roster {
            if live.contains(&entry.reference()) {
                continue;
            }
            if !settling
                && let Some(at) = owed
                    .iter()
                    .position(|held| held.slot == entry.slot && held.agent == entry.name)
            {
                let held = owed.swap_remove(at);
                self.release(&held, (key, Some(Hold::Missing), now), err)?;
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
                self.book_due(&sight, &bound.witness(), err)?;
            }
        }
        Ok(())
    }

    /// One routed watchdog line addressed to the seat, stamped `now`. The
    /// route is read fresh at write time.
    pub(super) fn routed_line(
        &self,
        now: i64,
        action: &str,
        (agent, slot): (&str, &str),
        (reference, summary): (&str, &str),
    ) -> String {
        Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        }
        .referring_line_at(
            Timestamp::from_epoch(now),
            action,
            (agent, slot),
            reference,
            summary,
            &[],
        )
    }

    /// Append the routed receipt for the declaration `witness` names, after
    /// reading the fold again under the journal lock: it must still be that
    /// declaration, due and unspent. The receipt's position, or `None` when
    /// nothing was appended.
    fn book_due(
        &self,
        sight: &Sight<'_>,
        witness: &Witness,
        err: &mut impl Write,
    ) -> crate::error::Result<Option<usize>> {
        let (reference, summary) = receipt_words(witness, sight.hold);
        let line = self.routed_line(
            sight.now,
            DUE_ACTION,
            (sight.agent, sight.slot),
            (&reference, &summary),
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
            if current.is_some_and(|now| now.is(witness) && now.due(sight.now)) {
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
    /// names the same declaration and the same clear receipt (position, ref
    /// and summary): the wake goes when
    /// the seat is clear NOW, and a condition that holds it now is written as
    /// the one named [`HELD_ACTION`] record instead. `None` when the owed wake
    /// is no longer valid; otherwise whether the wake was delivered. A valid
    /// owed wake owns the seat's nudge slot of this cycle either way.
    fn release(
        &self,
        held: &Owed,
        (key, condition, now): (SessionKey<'_>, Option<Hold>, i64),
        err: &mut impl Write,
    ) -> crate::error::Result<Option<bool>> {
        let events = read_events(self.meta_dir);
        let current = quiet_bound(&events, key, &held.slot, &held.agent);
        let same_bound = current
            .is_some_and(|bound| bound.is(&held.witness) && bound.receipt == Some(held.receipt));
        // The receipt this daemon appended was a clear one: its ref and
        // summary must still read so, or an edit at the same position has
        // turned it into a refusal that already spent the wake.
        let (reference, clear) = receipt_words(&held.witness, None);
        let same_receipt = events.get(held.receipt).is_some_and(|receipt| {
            receipt.reference.as_deref() == Some(reference.as_str())
                && receipt.summary.as_deref() == Some(clear.as_str())
        });
        if !(same_bound && same_receipt) {
            return Ok(None);
        }
        let Some(condition) = condition else {
            return self.wake(held, err).map(Some);
        };
        let summary = held_summary(held.witness.until, &held.witness.reason, condition.word());
        let reference = format!("{}/{}", held.witness.declared_ts, held.witness.until);
        let line = self.routed_line(
            now,
            HELD_ACTION,
            (&held.agent, &held.slot),
            (&reference, &summary),
        );
        if let Err(why) = store::open(self.meta_dir).append_event(&line) {
            writeln!(
                err,
                "ae: watchdog: held quiet wake of {} not recorded: {why}",
                held.agent
            )?;
        }
        Ok(Some(false))
    }

    /// The one guarded wake attempt: whether it was delivered. A refusal
    /// spends it: the receipt already stands, and nothing retries.
    fn wake(&self, wake: &Owed, err: &mut impl Write) -> crate::error::Result<bool> {
        let text = wake_text(wake.witness.until, &wake.witness.reason);
        let summary = due_summary(wake.witness.until, &wake.witness.reason, None);
        let delivery = self.deliver_with(
            &wake.agent,
            &text,
            (WAKE_ACTION, &summary),
            (None, None),
            Some(&wake.slot),
            &[("AE_SEND_DEFER_SEC", "0")],
        );
        let delivered = delivery.code == Some(0);
        if !delivered {
            writeln!(
                err,
                "ae: watchdog: quiet wake of {} refused; its receipt spent the one attempt",
                wake.agent
            )?;
        }
        Ok(delivered)
    }
}
