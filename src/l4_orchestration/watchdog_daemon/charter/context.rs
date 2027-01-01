//! The instructions update of a lead-role seat: one turn that hands a running
//! `main` seat, or the `worker.0` seat of a lead pair, its whole current render
//! when that render is not what its launch confirmed holding. It reuses the
//! charter step's frame checks, delivery and typed receipt, and keeps the
//! launch's confirmed stamp (`instructions.<slot>`) apart from its uncertain
//! record (`instructions_pending.<slot>`).

use super::{
    Cycle, Journal, Receipt, Seat, Sight, Turn, Write, admits, current_render, head_line,
    late_render, render_or_note, tmux,
};
use std::path::Path;

/// The first words of the turn, which the seat reads.
const HEAD: &str = "INSTRUCTIONS UPDATE (ae ";

/// The slots a lead-role seat runs in, in the order a cycle tries them.
const SLOTS: [&str; 2] = ["main", "worker.0"];

impl Cycle<'_> {
    /// Hand each lead-role seat of this session its current render once per
    /// change: when the seat is proved ([`Self::lead_seat`]), its tool's frame
    /// is one ae reads, the render works ([`super::render_or_note`] names a
    /// refused one), and the launch is owed the turn
    /// ([`crate::meta::instructions_owed`]). At most one turn is attempted per
    /// cycle, so one quiet-gate wait bounds the cycle. The orchestrator's
    /// session never takes this step: its charter step sends its render. A
    /// `settling` cycle attempts nothing. Returns whether a turn was attempted.
    ///
    /// # Errors
    ///
    /// Only a failure to write `err`.
    pub(in super::super) fn context_update(
        &self,
        observed: &[tmux::WatchPane],
        settling: bool,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        if settling || self.meta_agent {
            return Ok(false);
        }
        for slot in SLOTS {
            if self.helper.asks(slot) {
                continue;
            }
            let Some(seat) = self.lead_seat(observed, slot) else {
                continue;
            };
            let tool = crate::tool::ToolKind::from_binary_name(
                self.agent_bin(slot).as_deref().unwrap_or_default(),
            );
            if !crate::harness_state::observable(tool) {
                continue;
            }
            let sight = super::Live {
                meta_dir: self.meta_dir,
                session: self.session,
                server: self.server,
                seat: &seat,
                tool,
            };
            let journal = Journal {
                meta_dir: self.meta_dir,
                session: self.session,
            };
            let Some((first, _)) =
                render_or_note(self.meta_dir, slot, &sight, Turn::Instructions, err)?
            else {
                continue;
            };
            let attempted = attempt(
                &journal,
                &seat,
                &sight,
                primed(self.meta_dir, slot, first),
                |reference, compose, err| {
                    self.deliver_turn(
                        &seat,
                        crate::watchdog::INSTRUCTIONS_UPDATE_ACTION,
                        reference,
                        compose,
                        err,
                    )
                },
                err,
            )?;
            if attempted {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The lead-role seat in `slot` an instructions turn may reach: this is not
    /// the orchestrator's session, a fresh meta read classifies the slot as a
    /// lead ([`crate::render::seat_role`]: `main`, or `worker.0` of a lead pair
    /// with a leadership peer), this cycle observed exactly one pane in the
    /// slot, its agent is the one `seat.<slot>` the read records, and the
    /// cycle's launch snapshot names the launch that read records.
    fn lead_seat(&self, observed: &[tmux::WatchPane], slot: &'static str) -> Option<Seat> {
        if self.meta_agent {
            return None;
        }
        let bytes = crate::meta::read_bytes(self.meta_dir).ok()?;
        if crate::render::seat_role(&bytes, slot) != crate::render::SeatRole::Lead {
            return None;
        }
        let mut panes = observed
            .iter()
            .filter(|pane| pane.slot.as_deref() == Some(slot));
        let (Some(pane), None) = (panes.next(), panes.next()) else {
            return None;
        };
        let text = |key: &str| {
            crate::meta::sole_value(&bytes, key)
                .and_then(|value| std::str::from_utf8(value).ok())
                .map(str::to_owned)
        };
        let agent = pane.agent.as_deref().filter(|agent| !agent.is_empty())?;
        if text(&format!("seat.{slot}")).as_deref() != Some(agent) {
            return None;
        }
        let launch = self.snapshot_launch(slot, &text(&format!("launch_id.{slot}"))?)?;
        Some(Seat {
            slot,
            agent: agent.to_owned(),
            pane: pane.pane_id.clone(),
            launch,
            session_id: text("session_id").unwrap_or_default(),
        })
    }
}

/// A render closure for [`attempt`] that hands out `first`, the render
/// [`render_or_note`] already read, once, and reads [`current_render`] afresh
/// at every later call (the late gate).
fn primed<'a>(
    meta_dir: &'a Path,
    slot: &'static str,
    first: String,
) -> impl Fn() -> Option<String> + 'a {
    let first = std::cell::Cell::new(Some(first));
    move || first.take().or_else(|| current_render(meta_dir, slot))
}

/// What the journal says of an attempt that may have reached the seat, by its
/// typed receipt. A refusal before submit is journaled by nobody: it pasted
/// nothing and released its claim.
const fn summary(receipt: Receipt) -> &'static str {
    match receipt {
        Receipt::Landed => "instructions update delivered",
        Receipt::BeforeSubmit => "instructions update refused before submit; a later cycle retries",
        Receipt::Unconfirmed => "instructions update unconfirmed; not sent again for this render",
    }
}

/// The first payload line of the turn, for the running core's release.
fn head() -> String {
    update_head(&format!("{} ", crate::render::ORCHESTRATOR_DUTY))
}

/// [`head`] after `duty`, the words that only a lead reads.
pub(crate) fn update_head(duty: &str) -> String {
    head_line(
        HEAD,
        &format!("{duty}your session instructions changed since this launch."),
        "The text below replaces your session instructions; an OWNER STANDING RULES block you hold stays in force.",
    )
}

/// A matching confirmed resubmit closes this render's claim. Keep the
/// exposure and stamp the proof only for the process whose turn it was.
fn instructions_due(
    dir: &Path,
    seat: &Seat,
    wanted: &str,
    rendered: &str,
    err: &mut impl Write,
) -> std::io::Result<bool> {
    let Ok(meta) = crate::meta::read_bytes(dir) else {
        return Ok(false);
    };
    let target = (seat.slot, seat.launch.as_str());
    if crate::meta::instructions_unsettled(&meta, seat.slot, &seat.launch, wanted) {
        let start = crate::policy::files::proved_start(dir, seat.slot);
        if super::super::recovery::submitted(
            dir,
            crate::watchdog::INSTRUCTIONS_UPDATE_ACTION,
            target,
            &format!("{}\n\n{rendered}", head()),
        ) && let Err(why) =
            crate::meta::settle_pasted(dir, target, wanted, start.as_deref(), true)
                .map_err(|why| std::io::Error::other(why.cause().to_string()))
                .flatten()
        {
            writeln!(
                err,
                "ae: watchdog: could not settle the resubmitted instructions update for {} ({why}); will retry settlement",
                seat.slot
            )?;
        }
        return Ok(false);
    }
    Ok(crate::meta::instructions_owed(
        &meta,
        seat.slot,
        &seat.launch,
        wanted,
    ))
}

/// One instructions attempt for the lead-role `seat`. The current render must
/// be readable (`render`; a refused render sends nothing and claims nothing)
/// and owed to the launch ([`crate::meta::instructions_owed`], read without a
/// lock or a capture first). The seat must [`admits`] the turn at this early
/// read. Then the render-scoped claim is taken, and `deliver` composes the turn
/// through a closure that reads the render and `sight` again (the late gate):
/// the render must still match and the frame must still be idle, regardless
/// of the seat's declaration. The receipt settles the claim: a landed
/// turn becomes the confirmed stamp and closes the launch's older uncertainty,
/// an unconfirmed one keeps its claim, and a refusal before submit releases it
/// and records nothing. A delivery that fails settles as an unconfirmed one
/// before its error is returned. Returns whether a turn reached the delivery.
pub(super) fn attempt<W: Write>(
    journal: &Journal<'_>,
    seat: &Seat,
    sight: &impl Sight,
    render: impl Fn() -> Option<String>,
    deliver: impl FnOnce(&str, &dyn Fn() -> Option<String>, &mut W) -> crate::error::Result<Receipt>,
    err: &mut W,
) -> crate::error::Result<bool> {
    let Some(rendered) = render() else {
        return Ok(false);
    };
    let wanted = crate::run::instructions_fingerprint(&rendered);
    let owed = instructions_due(journal.meta_dir, seat, &wanted, &rendered, err)?;
    if !owed
        || !admits(sight, Turn::Instructions)
        || crate::session_notice::holds_update(journal.meta_dir, journal.session, seat.slot)
    {
        return Ok(false);
    }
    // Held until the claim is settled: a refresh of the seat holds it from
    // before its stop, and no text may reach the seat then. A later cycle asks
    // again.
    let Ok(_turns) = crate::policy::files::turn_lock(journal.meta_dir, seat.slot) else {
        return Ok(false);
    };
    // A resume keeps the launch id, so the claim alone cannot name the process:
    // the start the proof names is read before the claim and compared just before the paste.
    let start = crate::policy::files::proved_start(journal.meta_dir, seat.slot);
    let attempt = attempt_id();
    let owner = (attempt.as_str(), start.as_deref());
    let claimed =
        crate::meta::claim_exposed(journal.meta_dir, (seat.slot, &seat.launch), &wanted, owner);
    match claimed {
        Ok(true) => {}
        Ok(false) => return Ok(false),
        Err(why) => {
            writeln!(
                err,
                "ae: watchdog: could not claim the {} instructions update ({}) — not sent",
                seat.slot,
                why.cause()
            )?;
            return Ok(false);
        }
    }
    let reference = format!(
        "context-{}-{}",
        crate::time::Timestamp::now().epoch(),
        seat.launch
    );
    let text = format!("{}\n\n{rendered}", head());
    let compose = || {
        (crate::policy::files::proved_start(journal.meta_dir, seat.slot) == start)
            .then(|| late_render(&render, &wanted, sight, Turn::Instructions, &text))
            .flatten()
    };
    let delivered = deliver(&reference, &compose, err);
    // A delivery also fails when it cannot say on `err` what it could not
    // confirm, which is after the paste: without a receipt the text may be read.
    let receipt = *delivered.as_ref().unwrap_or(&Receipt::Unconfirmed);
    let settled = settle_exposed(journal.meta_dir, seat, &wanted, owner, receipt);
    let fault = settled.err().map(|why| {
        let mut fault = format!(
            "{}, but its claim could not be settled ({why}): render {wanted}, claimed for start {}",
            summary(receipt),
            start.as_deref().unwrap_or("none")
        );
        if receipt != Receipt::BeforeSubmit {
            fault.push_str("; a start that took the seat meanwhile may read current although its conversation saw this render");
        }
        fault
    });
    // The journal comes before `err`, which may be what failed.
    if let Some(fault) = &fault {
        journal.record_routed(
            crate::watchdog::INSTRUCTIONS_PROOF_ACTION,
            (&seat.agent, seat.slot),
            &reference,
            fault,
            err,
        )?;
    }
    if receipt != Receipt::BeforeSubmit {
        journal.record_routed(
            crate::watchdog::INSTRUCTIONS_UPDATE_ACTION,
            (&seat.agent, seat.slot),
            &reference,
            summary(receipt),
            err,
        )?;
    }
    if let Some(fault) = fault {
        writeln!(err, "ae: watchdog: {}: {fault}", seat.agent)?;
    }
    delivered.map(|_| true)
}

/// A name no other attempt of this or another watchdog has: the owner of the
/// exposure it adds.
pub(crate) fn attempt_id() -> String {
    static NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "{}.{}.{}",
        std::process::id(),
        crate::time::Timestamp::now().epoch(),
        NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// [`super::settle`] for a seat with a proof: a refusal that provably came before the
/// paste takes back this attempt's exposure with its claim; every other
/// receipt keeps it for good, first, because the text may have been read. An
/// unconfirmed turn keeps its claim too. A landed one never clears the seat's
/// debt.
fn settle_exposed(
    meta_dir: &Path,
    seat: &Seat,
    wanted: &str,
    attempt: (&str, Option<&str>),
    receipt: Receipt,
) -> std::io::Result<()> {
    let cause = |why: crate::meta::RewriteError| std::io::Error::other(why.cause().to_string());
    if receipt == Receipt::BeforeSubmit {
        return crate::meta::release_exposed(meta_dir, (seat.slot, &seat.launch), wanted, attempt)
            .map_err(cause)?;
    }
    let landed = receipt == Receipt::Landed;
    let (_, start) = attempt;
    crate::meta::settle_pasted(meta_dir, (seat.slot, &seat.launch), wanted, start, landed)
        .map_err(cause)?
}

#[cfg(test)]
#[path = "context_spec.rs"]
#[allow(
    clippy::too_many_lines,
    reason = "the frozen ctxpush acceptance drives the settling cycle and its free control in one test"
)]
mod context_spec;
