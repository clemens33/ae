//! The launch-bound continuation of a carried or kept automatic reseat.

use super::cycle_apply::DeskClaim;
use super::left_overview;
use super::{ACTOR, Accounting, Acting, Cycle, Effect, Event, Journal, Observation, PaneState};
use crate::autoreseat::{Fate, NOTICE_ACTION, leg};
use crate::meta::{
    self, ContinuationFate, ContinuationPhase, ContinuationStep, ReseatContinuation,
};
use crate::watchdog::MAIN_SLOT;
use std::io::Write;

/// The message words of the recovery's helper call, which reads none of them.
const RECOVER_PLACEHOLDER: &str = "the recovery reads its text from the stored body";

fn copy_reference(launch: &str) -> String {
    format!("reseat-copy-held:{launch}")
}

/// Once named, a held copy competes for no turn. A claimed paste must still
/// be reconciled in the ordinary order, even after an earlier copy notice.
pub(super) fn named_copy(events: &[Event], owed: &ReseatContinuation, requested: bool) -> bool {
    !requested
        && owed.phase == ContinuationPhase::Owed
        && owed.fate == ContinuationFate::Carried
        && told(events, &copy_reference(&owed.launch))
}

/// The last attempt or result for this launch. Individual keys prove neither.
fn copy_report<'a>(events: &'a [Event], launch: &str) -> Option<&'a Event> {
    use crate::deliver::trust::{COPY_DONE, COPY_FAILED, COPY_RESERVED};
    let prefix = format!("{MAIN_SLOT}:{launch}:");
    let mut reports = events.iter().rev().filter(|event| {
        event.actor == ACTOR
            && matches!(
                event.action.as_str(),
                COPY_RESERVED | COPY_FAILED | COPY_DONE
            )
            && event.target_slot.value() == Some(MAIN_SLOT)
            && event
                .reference
                .as_deref()
                .is_some_and(|id| id.starts_with(&prefix))
    });
    let last = reports.next()?;
    (last.action == COPY_RESERVED
        || reports.any(|event| {
            event.action == COPY_RESERVED
                && event.reference == last.reference
                && event.target_pane == last.target_pane
        }))
    .then_some(last)
}

/// The normal sweep still decides if an overview is due. The continuation
/// owns its own delivery gate and uses the same turn when both are due.
#[cfg(test)]
pub(super) fn book(
    booked: &mut Accounting,
    seen: &Observation,
    owed: ReseatContinuation,
    settling: bool,
) {
    book_from(booked, seen, (owed, false), settling);
}

/// [`book`], with the obligation's origin read from the same meta bytes
/// ([`Cycle::read_reseat_obligation`]): it rides on the booked effect.
pub(super) fn book_from(
    booked: &mut Accounting,
    seen: &Observation,
    (owed, requested): (ReseatContinuation, bool),
    settling: bool,
) {
    let mut overview = false;
    if owed.phase == ContinuationPhase::Owed {
        // Only a changed overview rides in the continuation. A desk-stale
        // tick waits for a later free cycle, its change still unconsumed.
        overview = booked.effects.contains(&Effect::SweepNudge)
            && seen
                .sweep
                .as_ref()
                .is_some_and(|sweep| sweep.overview_changed);
        booked
            .effects
            .retain(|effect| *effect != Effect::SweepNudge);
        if settling
            || !seen.capture_ok
            || seen.human_prompt.as_ref().is_some_and(|prompt| {
                requested
                    || owed.fate != ContinuationFate::Carried
                    || prompt.kind != crate::watchdog::DialogKind::AccountSession
            })
            || seen.is_dead
            || booked.next.dead_latched
            || seen.harness.frame.is_busy()
            || seen.harness.human_draft
        {
            booked.next.copy_unproven = None;
            return;
        }
        // When the sweep cadence is disabled, the ordinary ladder can book
        // another turn. This cycle's eligible continuation owns the paste.
        booked
            .effects
            .retain(|effect| !effect.held_while_settling());
    }
    booked.effects.push(Effect::ReseatContinuation {
        owed,
        overview,
        requested,
    });
}

impl Cycle<'_> {
    pub(super) fn read_reseat_continuation(&self) -> Option<ReseatContinuation> {
        self.read_reseat_obligation().map(|(owed, _)| owed)
    }

    /// The obligation and its origin, from ONE read of the meta: whether the
    /// move that started its launch was the orchestrator's own request (the
    /// launch-bound row the same publication wrote). The origin travels with
    /// the obligation through Claim and Confirm; it is never read again.
    pub(super) fn read_reseat_obligation(&self) -> Option<(ReseatContinuation, bool)> {
        if !self.meta_agent {
            return None;
        }
        let launch = super::launch_id_for(&self.launch_ids, MAIN_SLOT)?;
        let bytes = meta::read_bytes(self.meta_dir).ok()?;
        let owed = meta::reseat_continuation(&bytes).filter(|row| row.launch == launch)?;
        let requested = meta::requested_continuation(&bytes, &owed.launch);
        Some((owed, requested))
    }

    pub(super) fn reseat_continuation(
        &self,
        owed: &ReseatContinuation,
        overview: bool,
        requested: bool,
        on: &Acting<'_>,
        state: &mut PaneState,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        // The row was written before the tool started, so it names no check.
        let kept = owed.fate == ContinuationFate::Kept;
        let (mut body, summary) = continuation_text(Fate::Unchecked { kept }, requested);
        if owed.phase == ContinuationPhase::Claimed {
            return self.settle_claimed(owed, &summary, on, err);
        }
        if self.turn_waits(owed, requested, on, state, err)? {
            return Ok(());
        }
        if !requested {
            let seat = (self.session, on.slot, on.agent);
            leg::push_open_exchanges(&mut body, self.meta_dir, seat, &owed.launch, on.events);
        }
        // A joined overview never carries the change pulse: it is booked under
        // the set already told, so a pending pulse stays due for its own turn.
        // One pasted before and left to the human is booked, and never joined.
        let joined = on
            .overview
            .filter(|_| overview)
            .map(|it| it.joinable(on.events, state.pulse.as_ref()));
        let mut overview = None;
        match &joined {
            Some(Ok(plain)) => overview = Some(plain),
            Some(Err(left)) => self.record_overview(on, state, left, true, err)?,
            None => {}
        }
        if !self.advance_continuation(owed, ContinuationStep::Claim, err)? {
            return Ok(());
        }
        // A due desk-stale line rides only with a changed overview, claimed
        // after the continuation's own claim and settled by the same outcome.
        // A tick or overview landed since the observation holds the joined
        // overview; the continuation still goes with its own text.
        let desk = match (overview, state.desk.take()) {
            (Some(_), Some(booking)) => match self.claim_desk(booking, on.slot, err)? {
                DeskClaim::Claimed(previous, claim, line) => Some((previous, claim, line)),
                DeskClaim::Skipped => None,
                DeskClaim::Held => {
                    overview = None;
                    None
                }
            },
            _ => None,
        };
        // A joined overview without a desk claim rechecks the shared spacing
        // it was booked under; the continuation goes either way.
        if overview.is_some() && desk.is_none() && !self.spacing_unmoved(on, err)? {
            overview = None;
        }
        push_tail(
            &mut body,
            overview,
            desk.as_ref().map(|(_, _, line)| line.as_str()),
            on.overview.and_then(|it| it.standing.as_deref()),
        );
        let mut claimed = owed.clone();
        claimed.phase = ContinuationPhase::Claimed;
        let key = overview.map(left_overview::mint);
        let delivery = self.deliver_keyed(
            on.agent,
            &body,
            (NOTICE_ACTION, &summary),
            (Some(&claimed.launch), key.as_deref()),
            Some(on.slot),
        );
        let Some(events) = self.delivery_events() else {
            return Ok(());
        };
        if let Some((previous, claim, _)) = &desk {
            self.settle_desk(previous, claim, &delivery, err)?;
        }
        let new_events = events.get(on.events.len()..).unwrap_or_default();
        let delivered =
            delivery.code == Some(0) && confirmed(new_events, on.agent, &claimed.launch, &summary);
        // A proved paste left in the composer is judged by the next cycle,
        // which submits exactly that text or tells the human. One that failed
        // its proof is the human's from here on.
        let left_staged = !delivered && staged(new_events, on.agent, &claimed.launch, &summary);
        let unproved = unproved(new_events, on.agent, &claimed.launch);
        let refused_before_paste = !delivered
            && delivery.code.is_some_and(|code| code != 0)
            && delivery
                .stdout
                .lines()
                .any(|line| line == crate::send::RETRYABLE_MARKER);
        if delivered {
            self.advance_continuation(&claimed, ContinuationStep::Confirm, err)?;
        } else if refused_before_paste
            && self.advance_continuation(&claimed, ContinuationStep::Reopen, err)?
        {
            let previous = state.continuation_refused.replace(owed.launch.clone());
            if previous.as_ref() == Some(&owed.launch) {
                let reason = refusal_reason(new_events, on.agent, &owed.launch, &summary);
                self.tell_continuation(
                        owed,
                        on,
                        &format!("reseat-continuation-held:{}", owed.launch),
                        &format!(
                            "{} is still waiting for its automatic reseat continuation. The send helper reports {reason}. Check the pane. The watchdog will retry.",
                            on.agent
                        ),
                        err,
                    )?;
            }
        }
        // A joined overview the helper refused before its paste was never
        // attempted: it stays due, unbooked, and rides the retried
        // continuation instead of waiting out a failed overview's retry. One
        // left in the composer was, and no second paste carries it.
        if let Some(overview) = overview.filter(|_| !refused_before_paste) {
            let pasted = delivered || left_staged || unproved;
            self.record_overview(on, state, overview, pasted, err)?;
        }
        // After the booking: a stop in between leaves the warning to the next
        // cycle, which reads the claim ([`Self::settle_claimed`]).
        if !(delivered || refused_before_paste || left_staged) {
            self.tell_unknown_continuation(&claimed, on, err)?;
        }
        Ok(())
    }

    /// Whether the turn of an owed continuation waits. A carried copy is checked
    /// first, which names a held one and answers consent; then the hold judges.
    fn turn_waits(
        &self,
        owed: &ReseatContinuation,
        requested: bool,
        on: &Acting<'_>,
        state: &mut PaneState,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let carried = owed.fate != ContinuationFate::Kept && !requested;
        Ok(
            carried && !self.carried_ready(owed, on, state, err)?
                || self.helper.holds_work(on.slot),
        )
    }

    /// Only a still-held account copy shares the continuation's owner line.
    /// Keep the ordinary line if the continuation cannot name this seat.
    pub(super) fn held_copy_notice(&self, on: &Acting<'_>) -> bool {
        let seen = on.seen;
        if !self.meta_agent
            || on.slot != MAIN_SLOT
            || seen
                .human_prompt
                .as_ref()
                .is_none_or(|prompt| prompt.kind != crate::watchdog::DialogKind::AccountSession)
        {
            return false;
        }
        let Some(launch) = super::launch_id_for(&self.launch_ids, MAIN_SLOT) else {
            return false;
        };
        let Some(report) = copy_report(on.events, launch) else {
            return false;
        };
        if report.action == crate::deliver::trust::COPY_DONE
            || report.target_pane.as_deref() != Some(on.pane)
        {
            return false;
        }
        let Ok(bytes) = meta::read_bytes(self.meta_dir) else {
            return false;
        };
        meta::reseat_continuation(&bytes).is_some_and(|owed| {
            owed.launch == launch
                && owed.phase == ContinuationPhase::Owed
                && owed.fate == ContinuationFate::Carried
                && !meta::requested_continuation(&bytes, launch)
        }) && (told(on.events, &copy_reference(launch))
            || (seen.sweep.is_some()
                && seen.capture_ok
                && !seen.is_dead
                && !seen.harness.frame.is_busy()
                && !seen.harness.human_draft))
    }

    /// Only an account question can reach this point through a prompt.
    /// Its answer never authorizes a turn on that observation.
    fn carried_ready(
        &self,
        owed: &ReseatContinuation,
        on: &Acting<'_>,
        state: &mut PaneState,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        use crate::seat_relaunch::{CarriedTurn, carried_turn};
        let tool = self.agent_bin(on.slot).unwrap_or_default();
        let seat = self.trust_seat(on.slot, on.pane, &tool);
        let prompt = on.seen.human_prompt.as_ref();
        let frame = prompt.is_none().then_some(on.seen.harness.frame);
        let prior = state.copy_unproven.take();
        match carried_turn(
            &seat,
            on.agent,
            owed,
            on.seen.start.as_deref(),
            frame,
            on.events,
            named_copy(on.events, owed, false),
        ) {
            CarriedTurn::Ready => Ok(prompt.is_none()),
            // A proof that arrived after the snapshot waits for the next
            // cycle to record the completion before the turn.
            CarriedTurn::Copied => Ok(!leg::copy_completion_due(
                on.events,
                (self.session, on.slot, on.agent),
                &owed.launch,
            )),
            CarriedTurn::Wait => Ok(false),
            CarriedTurn::Held(reason) => {
                state.copy_unproven = Some(owed.launch.clone());
                if prior.as_ref() != Some(&owed.launch) {
                    return Ok(false);
                }
                let reference = copy_reference(&owed.launch);
                let message = format!(
                    "{} (pane {}) is waiting after its move because {reason}. Check the login and conversation in that pane before continuing.",
                    on.agent, on.pane
                );
                self.tell_continuation(owed, on, &reference, &message, err)?;
                Ok(false)
            }
        }
    }

    /// Finish a leg held at consent before the cycle reads its journal.
    /// The new login may already show a limit instead of an idle composer.
    pub(super) fn finish_copy(
        &self,
        observed: &[crate::tmux::WatchPane],
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        use crate::autoreseat::{DONE_ACTION, lock_path};
        use std::time::Duration;
        let Some((owed, false)) = self.read_reseat_obligation() else {
            return Ok(());
        };
        if owed.phase != ContinuationPhase::Owed || owed.fate != ContinuationFate::Carried {
            return Ok(());
        }
        let mut mains = observed
            .iter()
            .filter(|pane| pane.slot.as_deref() == Some(MAIN_SLOT));
        let (Some(pane), None) = (mains.next(), mains.next()) else {
            return Ok(());
        };
        let Some(agent) = pane.agent.as_deref().filter(|name| !name.is_empty()) else {
            return Ok(());
        };
        let lock = lock_path(self.meta_dir, MAIN_SLOT);
        let Ok(_held) = crate::store::binding::watch_lock(&lock, Duration::ZERO) else {
            return Ok(());
        };
        let Some(_send) = crate::deliver::lock_target(self.meta_dir, &pane.pane_id, Duration::ZERO)
        else {
            return Ok(());
        };
        let Ok(events) = leg::orchestrator_ledger(self.meta_dir) else {
            return Ok(());
        };
        if !leg::copy_completion_due(&events, (self.session, MAIN_SLOT, agent), &owed.launch) {
            return Ok(());
        }
        let tool = self.agent_bin(MAIN_SLOT).unwrap_or_default();
        let seat = self.trust_seat(MAIN_SLOT, &pane.pane_id, &tool);
        let Some(copy) = crate::seat_relaunch::proven_copy(&seat, &owed, &events) else {
            return Ok(());
        };
        let Ok(bytes) = meta::read_bytes(self.meta_dir) else {
            return Ok(());
        };
        if meta::requested_continuation(&bytes, &owed.launch)
            || !meta::continuation_record(&bytes).is_some_and(|(current, binding)| {
                current == owed && binding.as_ref() == Some(&copy)
            })
        {
            return Ok(());
        }
        let journal = Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        };
        if let Err(why) = journal.append_referring(
            DONE_ACTION,
            (agent, MAIN_SLOT),
            &copy.left,
            "carried, copy confirmed after account consent",
        ) {
            writeln!(
                err,
                "ae: watchdog: {DONE_ACTION} for {agent} not recorded: {why}"
            )?;
        }
        Ok(())
    }

    // A copied claim and even a copied delivery row are no evidence
    // about this child. Never recover, reopen or confirm from them.
    pub(super) fn delivery_events(&self) -> Option<Vec<Event>> {
        let (real, _publication) = crate::store::binding::local(self.meta_dir).ok()?;
        Some(super::read_events(&real))
    }

    /// A claimed continuation no row confirms: submit the exact text it left
    /// in the composer, once, or tell the human once.
    fn settle_claimed(
        &self,
        owed: &ReseatContinuation,
        summary: &str,
        on: &Acting<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if confirmed(on.events, on.agent, &owed.launch, summary) {
            self.advance_continuation(owed, ContinuationStep::Confirm, err)?;
            return Ok(());
        }
        if staged(on.events, on.agent, &owed.launch, summary)
            && !told(on.events, &unknown_reference(owed))
        {
            if self.helper.holds_work(on.slot) {
                return Ok(());
            }
            let delivery = self.deliver(
                on.agent,
                RECOVER_PLACEHOLDER,
                crate::watchdog::AUTO_RESEAT_RECOVER_ACTION,
                summary,
                Some(&owed.launch),
                Some(on.slot),
            );
            let Some(events) = self.delivery_events() else {
                return Ok(());
            };
            if confirmed(&events, on.agent, &owed.launch, summary) {
                self.advance_continuation(owed, ContinuationStep::Confirm, err)?;
                return Ok(());
            }
            if delivery.stdout.lines().any(|line| {
                matches!(
                    line,
                    crate::send::RECOVERY_HELD_MARKER | crate::send::RETRYABLE_MARKER
                )
            }) {
                return Ok(());
            }
        }
        self.tell_unknown_continuation(owed, on, err)
    }

    fn advance_continuation(
        &self,
        expected: &ReseatContinuation,
        step: ContinuationStep,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        match meta::advance_reseat_continuation(self.meta_dir, expected, step) {
            Ok(changed) => Ok(changed),
            Err(why) => {
                writeln!(
                    err,
                    "ae: watchdog: automatic reseat continuation: {}",
                    why.cause()
                )?;
                Ok(false)
            }
        }
    }

    fn tell_unknown_continuation(
        &self,
        owed: &ReseatContinuation,
        on: &Acting<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        self.tell_continuation(
            owed,
            on,
            &unknown_reference(owed),
            &format!(
                "{} (pane {}) may have received its automatic reseat continuation. Check the pane first. Resolve any question before you submit or clear the draft.",
                on.agent, on.pane
            ),
            err,
        )
    }

    fn tell_continuation(
        &self,
        owed: &ReseatContinuation,
        on: &Acting<'_>,
        reference: &str,
        message: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if !told(on.events, reference) && self.read_reseat_continuation().as_ref() == Some(owed) {
            Journal {
                meta_dir: self.meta_dir,
                session: self.session,
            }
            .tell_once(reference, message, err)?;
        }
        Ok(())
    }
}

/// A requested move's continuation says it was the seat's own request.
fn continuation_text(fate: Fate, requested: bool) -> (String, String) {
    if requested {
        crate::reseat::request::continuation(fate)
    } else {
        leg::orchestrator_continuation(fate)
    }
}

/// Appends what a continuation carries after its own text to `body`: the
/// joined overview, with the claimed desk line when there is one, or else the
/// standing line alone. A joined overview already names the seats that wait on
/// the role; without one (unchanged, left to the human or dropped late) the
/// reseated seat still learns of them, once.
fn push_tail(
    body: &mut String,
    overview: Option<&super::OverviewReading>,
    desk_line: Option<&str>,
    standing: Option<&str>,
) {
    let tail = match (overview, desk_line) {
        (Some(overview), Some(line)) => overview.body_with(line),
        (Some(overview), None) => overview.body(),
        (None, _) => match standing {
            Some(line) => line.to_owned(),
            None => return,
        },
    };
    body.push_str("\n\n");
    body.push_str(&tail);
}

/// The `ref` of the one warning about a continuation ae cannot account for.
fn unknown_reference(owed: &ReseatContinuation) -> String {
    format!("reseat-continuation:{}", owed.launch)
}

/// Whether the human was already told under `reference`.
fn told(events: &[Event], reference: &str) -> bool {
    events
        .iter()
        .any(|event| super::told_of(event) == Some(reference))
}

/// Whether `events` hold a paste of the continuation that failed its proof.
fn unproved(events: &[Event], agent: &str, launch: &str) -> bool {
    let prefix = crate::tracked::unconfirmed_summary(crate::tracked::UNPROVED_SUMMARY_PREFIX);
    events.iter().any(|event| {
        event.actor == ACTOR
            && event.action == NOTICE_ACTION
            && event.target.as_deref() == Some(agent)
            && event.reference.as_deref() == Some(launch)
            && (event.summary.as_deref()).is_some_and(|summary| summary.starts_with(&prefix))
    })
}

/// Whether `events` hold an unconfirmed paste of the continuation whose proof
/// held and whose body is stored: the only one a later cycle may submit.
fn staged(events: &[Event], agent: &str, launch: &str, summary: &str) -> bool {
    let unconfirmed = crate::tracked::unconfirmed_summary(summary);
    events.iter().any(|event| {
        event.actor == ACTOR
            && event.action == NOTICE_ACTION
            && event.target.as_deref() == Some(agent)
            && event.reference.as_deref() == Some(launch)
            && event.summary.as_deref() == Some(unconfirmed.as_str())
            && event.body_file.is_some()
    })
}

fn confirmed(events: &[Event], agent: &str, launch: &str, summary: &str) -> bool {
    events.iter().any(|event| {
        event.actor == ACTOR
            && event.action == NOTICE_ACTION
            && event.target.as_deref() == Some(agent)
            && event.reference.as_deref() == Some(launch)
            && event.summary.as_deref() == Some(summary)
            && event.unverifiable.is_none()
    })
}

/// An abandoned helper turn records what held it. The typed refusal marker
/// also covers failures that write no reason to the journal.
fn refusal_reason(events: &[Event], agent: &str, launch: &str, summary: &str) -> String {
    let reason = events
        .iter()
        .rev()
        .filter(|event| {
            event.actor == ACTOR
                && event.action == crate::tracked::ABANDONED_ACTION
                && event.target.as_deref() == Some(agent)
                && event.reference.as_deref() == Some(launch)
        })
        .find_map(|event| {
            let text = event.summary.as_deref()?.strip_prefix("refused: ")?;
            let (reason, sent) = text.rsplit_once("; ")?;
            (sent == summary).then_some(reason)
        })
        .unwrap_or("a refusal before paste");
    crate::board::terminal_text(reason)
}
