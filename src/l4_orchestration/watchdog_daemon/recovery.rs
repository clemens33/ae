//! One automatic resubmit of a watchdog update. A receipt is necessary
//! even when the box contains the exact words of an older release.

use super::{ACTOR, Cycle, Event, launch_id_for, owed};
use crate::deliver::notice;
use crate::resubmit::{self, Recovery};
use crate::tmux;
use crate::tracked::{RECEIPT_ACTION, RESUBMIT_ACTION, Resolved};
use std::io::Write;

impl Cycle<'_> {
    pub(super) fn recover_updates(
        &self,
        rows: &[Event],
        observed: &[tmux::WatchPane],
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        for (index, row) in rows.iter().enumerate().rev() {
            if !crate::watchdog::pending_update(row) {
                continue;
            }
            let (Some(slot), Some(agent), Some(file)) = (
                row.target_slot.value(),
                row.target.as_deref(),
                row.body_file.as_deref(),
            ) else {
                continue;
            };
            let later = &rows[index + 1..];
            let Some(name) = std::path::Path::new(file)
                .file_name()
                .and_then(|part| part.to_str())
            else {
                continue;
            };
            let reference = format!("box-{name}");
            if owed::told(later, owed::UPDATE, &reference)
                || later.iter().any(|next| {
                    next.target_slot.value() == Some(slot)
                        && ((crate::watchdog::context_update(&next.action)
                            && next.body_file.is_some())
                            || matches!(next.action.as_str(), "spawn" | "reseat" | RECEIPT_ACTION))
                })
            {
                continue;
            }
            let Some(paste) = rows[..index]
                .iter()
                .rev()
                .find(|r| {
                    r.action == RECEIPT_ACTION
                        && r.actor == ACTOR
                        && r.body_file.as_deref() == Some(file)
                })
                .and_then(|r| r.paste.as_ref())
            else {
                continue;
            };
            let Some((original, launch, _)) = paste.started() else {
                continue;
            };
            if slot != original
                || launch_id_for(&self.launch_ids, slot) != Some(launch)
                || !observed.iter().any(|p| {
                    p.slot.as_deref() == Some(slot)
                        && p.agent.as_deref() == Some(agent)
                        && p.pane_id == paste.pane
                })
            {
                continue;
            }
            let result = later
                .iter()
                .rev()
                .find(|r| r.action == RESUBMIT_ACTION && r.body_file.as_deref() == Some(file));
            if let Some(result) = result {
                if result.outcome.as_deref() == Some("submitted") {
                    continue;
                }
            } else {
                // The Enter submits a turn: it waits while the seat asks.
                if self.helper.asks(slot) {
                    continue;
                }
                let target = Resolved {
                    pane: paste.pane.clone(),
                    agent: agent.to_owned(),
                    slot: slot.to_owned(),
                    session: self.session.to_owned(),
                };
                let Ok(_delivery) = self.hold_delivery(agent) else {
                    continue;
                };
                match resubmit::update(self.meta_dir, self.server, &target, launch, row, err)? {
                    Recovery::Wait | Recovery::Submitted => continue,
                    Recovery::Stopped => {}
                }
            }
            self.update_notice(rows, (slot, agent), row, &reference, err)?;
        }
        Ok(())
    }
}

/// Match a successful manual or automatic Enter to the exact render that
/// is still claimed. A changed render or another launch owes its own turn.
pub(super) fn submitted(
    dir: &std::path::Path,
    action: &str,
    (slot, launch): (&str, &str),
    body: &str,
) -> bool {
    let (events, complete) = super::facts::event_snapshot(dir);
    if !complete {
        return false;
    }
    let Some(index) = events.iter().rposition(|row| {
        row.actor == ACTOR && row.action == action && row.target_slot.value() == Some(slot)
    }) else {
        return false;
    };
    let row = &events[index];
    let Some(path) = row.body_file.as_deref() else {
        return false;
    };
    if !crate::watchdog::pending_update(row)
        || !events[index + 1..].iter().any(|next| {
            next.action == RESUBMIT_ACTION
                && next.body_file.as_deref() == Some(path)
                && next.outcome.as_deref() == Some("submitted")
        })
    {
        return false;
    }
    let framed = crate::provenance::first_line(&crate::provenance::ctx(), body);
    events[..index].iter().rev().any(|receipt| {
        receipt.actor == ACTOR
            && receipt.action == RECEIPT_ACTION
            && receipt.body_file.as_deref() == Some(path)
            && receipt.paste.as_ref().is_some_and(|paste| {
                paste.action == action
                    && paste
                        .started()
                        .is_some_and(|(key, id, _)| key == slot && id == launch)
                    && paste
                        .pointer
                        .as_deref()
                        .and_then(notice::update_release)
                        .is_some_and(|release| {
                            let delivered = notice::at_release(&framed, release);
                            paste.sha256 == crate::install::sha256_hex(delivered.as_bytes())
                        })
            })
    })
}
