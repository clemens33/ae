//! A journal cause stays owed across cycles and restarts. Only the helper's
//! proof of refusal permits another attempt. The original turn is never replayed.

use super::{ACTOR, Cycle, Event, QuotaDelivery, RosterEntry, deadnotice, in_lead_pair, told_of};
use crate::tracked::reserved_action;
use std::io::Write;

const BRIEF: &str = "brief-notice";
const LOSS: &str = "direct-loss-notice";
pub(super) const UPDATE: &str = "instructions-notice";
const UNCERTAIN: &str = "notice-uncertain";

pub(super) fn settles(row: &Event, action: &str) -> bool {
    reserved_action(row).0 == action
        || row.action == UNCERTAIN
            && row
                .summary
                .as_deref()
                .is_some_and(|text| text.starts_with(action))
}

pub(super) fn told(rows: &[Event], action: &str, reference: &str) -> bool {
    rows.iter().any(|row| {
        row.actor == ACTOR
            && row.reference.as_deref() == Some(reference)
            && (settles(row, action) || told_of(row).is_some())
    })
}

impl Cycle<'_> {
    /// All notices use the same proof, including a held paste which may
    /// already be in the box. A lost helper without a receipt needs a durable
    /// end as well.
    pub(super) fn pay_notice(
        &self,
        recipient: (&str, &str),
        line: &str,
        action: &str,
        reference: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<QuotaDelivery> {
        let (agent, slot) = recipient;
        if self.helper.asks(slot) {
            return Ok(QuotaDelivery::Retryable);
        }
        let refused = |rows: &[Event]| {
            crate::watchdog::refusal_recorded(rows, action, agent, reference, |_| true)
        };
        // A worker name can occur in several death episodes. Only a
        // receipt issued by this helper can explain an ambiguous result.
        let (prior, first_dead) = if action == deadnotice::ACTION {
            let rows = super::read_events(self.meta_dir);
            (rows.len(), !refused(&rows))
        } else {
            (0, false)
        };
        // Only the first dead notice waits for a draft to clear. The
        // refusal survives a restart, so a retry never pays that wait again.
        let extra: &[(&str, &str)] = if first_dead {
            &[]
        } else {
            &[("AE_SEND_DEFER_SEC", "0")]
        };
        let delivery = self.deliver_with(
            agent,
            line,
            (action, line),
            (Some(reference), None),
            Some(slot),
            extra,
        );
        let result = super::quota_delivery(&delivery);
        if result == QuotaDelivery::Retryable {
            // A missing pane, lock or identity can refuse before the sender
            // creates a delivery row. Keep that proof for restart too.
            let rows = super::read_events(self.meta_dir);
            if !refused(&rows) {
                self.journal().record_routed(
                    crate::tracked::ABANDONED_ACTION,
                    recipient,
                    reference,
                    &format!("refused: helper refused before submit; {line}"),
                    err,
                )?;
            }
        } else if result == QuotaDelivery::Uncertain
            && !matches!(
                action,
                crate::quota::action::CHECKPOINT | crate::quota::action::ADVISORY
            )
        {
            let rows = super::read_events(self.meta_dir);
            let current = rows.get(prior..).unwrap_or_default();
            if !told(current, action, reference) {
                self.journal().record_routed(
                    UNCERTAIN,
                    recipient,
                    reference,
                    &format!("{action} uncertain — inspect the pane before sending again"),
                    err,
                )?;
            }
        }
        Ok(result)
    }

    /// A named lead, or the owner where the seat has no mate.
    pub(super) fn update_notice(
        &self,
        rows: &[Event],
        (slot, agent): (&str, &str),
        row: &Event,
        reference: &str,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let spawner =
            || deadnotice::recipient_seat(rows, &self.roster, self.session, (slot, agent));
        let mate = self.roster.iter().find(|r| {
            r.slot != slot
                && in_lead_pair(slot, self.lead_pair)
                && in_lead_pair(&r.slot, self.lead_pair)
        });
        let kind = row.action.replace('-', " ");
        let line = format!(
            "@{}: {kind} for {agent} at {} unconfirmed. Check the pane before sending anything again.",
            self.session, row.ts
        );
        if let Some(to) = mate.or_else(spawner) {
            self.pay_notice(address(to), &line, UPDATE, reference, err)?;
        } else {
            self.journal().tell_if(reference, &line, err, |current| {
                !told(current, UPDATE, reference)
            })?;
        }
        Ok(())
    }

    pub(super) fn owed_notices(
        &self,
        rows: &[Event],
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        for (index, row) in rows.iter().enumerate().rev() {
            if !matches!(
                row.action.as_str(),
                crate::watchdog::INSTRUCTIONS_UPDATE_ACTION
                    | crate::brief_retry::GAVE_UP_ACTION
                    | "direct-cleanup"
            ) {
                continue;
            }
            let Some(agent) = row.target.as_deref() else {
                continue;
            };
            // A damaged record has no slot. The watchdog still records the
            // worker and the destination of the preserved brief.
            let Some(slot) = row.target_slot.value().or_else(|| {
                self.roster
                    .iter()
                    .find(|r| r.name == agent)
                    .map(|r| r.slot.as_str())
            }) else {
                continue;
            };
            let rest = &rows[index + 1..];
            let seat = (slot, agent);
            if !self
                .roster
                .iter()
                .any(|r| r.slot == slot && r.name == agent)
                || rest.iter().any(|next| {
                    next.target_slot.value() == Some(slot)
                        && (next.action == "spawn"
                            || next.action == "reseat" && row.action != "direct-cleanup")
                })
            {
                continue;
            }
            if row.action == "direct-cleanup" {
                let (Some(id), Some(reason)) = (row.outcome.as_deref(), row.reason.as_deref())
                else {
                    continue;
                };
                let reference = format!("lost-{id}");
                if row.actor == "ae"
                    && row.target_slot.value() == Some(slot)
                    && !told(rest, LOSS, &reference)
                    && row.target_session_id.value()
                        == Some(crate::meta::session_id_in(self.meta_dir).as_str())
                {
                    let line = crate::fleetfeed::clean(reason, 420);
                    self.pay_notice((agent, slot), &line, LOSS, &reference, err)?;
                }
                continue;
            }
            let reference = format!(
                "owed-{}-{}",
                row.ts.epoch(),
                row.reference.as_deref().unwrap_or_default()
            );
            let spawner = || deadnotice::recipient_seat(rows, &self.roster, self.session, seat);
            if row.action == crate::brief_retry::GAVE_UP_ACTION {
                if told(rest, BRIEF, &reference) {
                    continue;
                }
                let actor = self
                    .roster
                    .iter()
                    .find(|r| r.name == row.actor && r.slot != slot);
                if let Some(to) = actor.or_else(spawner) {
                    let line = format!(
                        "At {} ae gave up delivering the brief to {agent}. Read undelivered.{agent}.txt and check its pane.",
                        row.ts
                    );
                    self.pay_notice(address(to), &line, BRIEF, &reference, err)?;
                }
            } else if row.body_file.is_none()
                && row.actor == ACTOR
                && row
                    .summary
                    .as_deref()
                    .is_some_and(|s| s.starts_with("instructions update unconfirmed"))
                && !told(rest, UPDATE, &reference)
                && !rest
                    .iter()
                    .any(|next| next.action == row.action && next.target_slot.value() == Some(slot))
            {
                self.update_notice(rows, seat, row, &reference, err)?;
            }
        }
        Ok(())
    }
}

fn address(seat: &RosterEntry) -> (&str, &str) {
    (&seat.name, &seat.slot)
}
