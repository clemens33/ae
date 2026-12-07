//! The watchdog half of the orchestrator's scheduled wake turns
//! (`[orchestrator_wake]`, [`crate::watchdog::schedwake`]).
//!
//! Only the orchestrator session's watchdog acts, and only on its main seat:
//!
//! - Once per cycle it reads the global config's schedule. A refused row is
//!   written to the log once per daemon. With no row, nothing else happens:
//!   no zone is read.
//! - It reads the local zone offset the tmux server's clock has now. An
//!   unreadable or malformed answer delivers nothing and opens an episode with
//!   ONE [`ZONE_UNKNOWN_ACTION`] record; the first good read after it writes
//!   one [`ZONE_KNOWN_ACTION`]. The journal is the episode's record, so a
//!   restarted daemon inside it writes nothing more.
//! - For each row, the newest slot due at the local clock is the candidate;
//!   a slot the journal already spent is done. The main seat gets at most
//!   ONE wake turn per cycle, because a delivered turn makes the pane busy
//!   before a second helper call could see it.
//! - A seat that a quiet-wake condition holds (dead, missing, prompt, usage
//!   limit, throttle, failed capture, busy), or the wake settle, defers the
//!   slot without a record, and so does a cycle whose turn a quiet wake
//!   took. When the row's next slot comes due first, ONE [`SKIP_ACTION`]
//!   record names the condition and spends the deferred slot.
//!   The deferral is memory only: after downtime only the newest due slot can
//!   fire, and no record is written for the slots the downtime passed over.
//! - A clear seat gets the slot: a [`DUE_ACTION`] record is appended under
//!   the journal lock after the fold proves the slot unspent, BEFORE the
//!   paste, so a crash or a helper refusal spends it and nothing retries. The
//!   turn is the marker line `⟦ae:wake <row>⟧` and the row's prompt, through
//!   the one guarded delivery site with a zero defer budget.

use std::io::Write;
use std::path::{Path, PathBuf};

use super::quietwake::Hold;
use super::{Cycle, Event, Journal};
use crate::store;
use crate::watchdog::schedwake::{
    self as model, DUE_ACTION, Row, SKIP_ACTION, WAKE_ACTION, ZONE_KNOWN_ACTION,
    ZONE_UNKNOWN_ACTION,
};

/// What a cycle reads the schedule from: the global config file and the
/// local zone question, asked only when a row applies.
pub(super) struct Inputs<'a> {
    /// The global config file, if ae can name one.
    pub config: Option<&'a Path>,
    /// The local zone offset as the tmux server answers it now.
    pub zone: &'a dyn Fn() -> Option<String>,
}

/// A slot a hold deferred: the row, the slot's reference and the condition.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Deferred {
    row: String,
    reference: String,
    condition: &'static str,
}

/// What the daemon keeps between cycles. Memory only.
#[derive(Debug, Default)]
pub(super) struct Carry {
    /// The global config file the schedule is read from, which the daemon
    /// sets before each cycle (a server move resets the rest of the carry).
    pub(super) config: Option<PathBuf>,
    /// The slots a hold deferred, one per row at most.
    deferred: Vec<Deferred>,
    /// The refused-row warnings this daemon already wrote.
    warned: Vec<String>,
}

/// The cycle's schedule: the rows that apply and the zone offset in seconds.
pub(super) struct Plan {
    rows: Vec<Row>,
    offset: i64,
}

/// The condition a settling cycle defers a slot for.
const SETTLING: &str = "wake settle after a host suspension";

/// The condition a row defers for when another wake turn (a quiet wake or
/// another row's) took the cycle.
const ANOTHER: &str = "another wake turn took the cycle";

impl Cycle<'_> {
    /// The cycle's schedule, read once before the seats: `None` when this is
    /// not the orchestrator session, no row applies or the zone is unknown.
    pub(super) fn schedule_plan(
        &self,
        inputs: &Inputs<'_>,
        events: &[Event],
        carry: &mut Carry,
        err: &mut impl Write,
    ) -> crate::error::Result<Option<Plan>> {
        if !self.meta_agent {
            return Ok(None);
        }
        let text = inputs
            .config
            .and_then(|file| crate::config::read_global_text(file).ok().flatten())
            .unwrap_or_default();
        let schedule = model::parse(&text);
        let warnings: Vec<String> = schedule
            .refused
            .iter()
            .map(model::Refusal::warning)
            .collect();
        for warning in &warnings {
            if !carry.warned.contains(warning) {
                writeln!(err, "ae: watchdog: global config {warning}")?;
            }
        }
        carry.warned = warnings;
        if schedule.rows.is_empty() {
            carry.deferred.clear();
            return Ok(None);
        }
        let journal = Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        };
        let open = model::zone_episode(events).is_some();
        match model::zone_offset((inputs.zone)().as_deref()) {
            Err(reason) => {
                if !open {
                    let summary = model::zone_unknown_summary(&reason);
                    journal.record(ZONE_UNKNOWN_ACTION, "", &summary, err)?;
                }
                Ok(None)
            }
            Ok(offset) => {
                if open {
                    journal.record(ZONE_KNOWN_ACTION, "", "the local zone reads again", err)?;
                }
                Ok(Some(Plan {
                    rows: schedule.rows,
                    offset,
                }))
            }
        }
    }

    /// The scheduled step of the orchestrator's main seat: spend a deferred
    /// slot the row's next slot overtook, defer the due slots a condition
    /// holds, and deliver at most one. `took` says a quiet wake already took
    /// this cycle's turn of the seat: every due slot then waits for the next
    /// cycle unclaimed. Whether a turn was delivered.
    pub(super) fn schedule_step(
        &self,
        plan: &Plan,
        (events, agent): (&[Event], &str),
        (now, hold, settling, took): (i64, Option<Hold>, bool, bool),
        carry: &mut Carry,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let slot = crate::watchdog::MAIN_SLOT;
        carry
            .deferred
            .retain(|kept| plan.rows.iter().any(|row| row.id == kept.row));
        let mut attempted = took;
        let mut delivered = false;
        for row in &plan.rows {
            let reference = model::due_reference(row, now, plan.offset);
            let earlier = carry.deferred.iter().position(|kept| kept.row == row.id);
            if let Some(at) = earlier
                && carry.deferred[at].reference != reference
            {
                let overtaken = carry.deferred.swap_remove(at);
                if !model::spent(events, &overtaken.reference) {
                    let summary = format!(
                        "{} slot not delivered before the next one: {}",
                        row.id, overtaken.condition
                    );
                    let words = (overtaken.reference.as_str(), summary.as_str());
                    self.book(SKIP_ACTION, words, (agent, slot), now, err)?;
                }
            }
            if model::spent(events, &reference) {
                carry.deferred.retain(|kept| kept.row != row.id);
                continue;
            }
            let condition = if attempted {
                Some(ANOTHER)
            } else if let Some(hold) = hold {
                Some(hold.word())
            } else if settling {
                Some(SETTLING)
            } else {
                None
            };
            carry.deferred.retain(|kept| kept.row != row.id);
            if let Some(condition) = condition {
                carry.deferred.push(Deferred {
                    row: row.id.clone(),
                    reference,
                    condition,
                });
                continue;
            }
            attempted = true;
            let summary = format!("{} slot {} wake turn", row.id, slot_clock(&reference));
            let words = (reference.as_str(), summary.as_str());
            if !self.book(DUE_ACTION, words, (agent, slot), now, err)? {
                continue;
            }
            delivered = self.wake_turn(row, (agent, slot), words, err)?;
        }
        Ok(delivered)
    }

    /// Append the routed record `action` for the slot `reference`, after the
    /// fold read again under the journal lock proves the slot unspent.
    /// Whether it was appended.
    fn book(
        &self,
        action: &str,
        (reference, summary): (&str, &str),
        (agent, slot): (&str, &str),
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let line = self.routed_line(now, action, (agent, slot), (reference, summary));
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
            if model::spent(&events, reference) {
                Err(None)
            } else {
                Ok(line)
            }
        });
        let why = match decided {
            Ok(Ok(())) => return Ok(true),
            Ok(Err(None)) => return Ok(false),
            Ok(Err(Some(why))) => why,
            Err(why) => why.to_string(),
        };
        writeln!(
            err,
            "ae: watchdog: {action} for {reference} not recorded: {why}"
        )?;
        Ok(false)
    }

    /// The one guarded wake turn of a claimed slot: whether it was delivered.
    /// A refusal spends the slot: its claim already stands.
    fn wake_turn(
        &self,
        row: &Row,
        (agent, slot): (&str, &str),
        (reference, summary): (&str, &str),
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let delivery = self.deliver_with(
            agent,
            &model::turn_text(row),
            (WAKE_ACTION, summary),
            (Some(reference), None),
            Some(slot),
            &[("AE_SEND_DEFER_SEC", "0")],
        );
        let delivered = delivery.code == Some(0);
        if !delivered {
            writeln!(
                err,
                "ae: watchdog: scheduled wake {reference} refused; its claim spent the slot"
            )?;
        }
        Ok(delivered)
    }
}

/// The `YYYY-MM-DDTHH:MM` half of a slot reference.
fn slot_clock(reference: &str) -> &str {
    reference
        .rsplit_once('@')
        .map_or(reference, |(_, clock)| clock)
}

#[cfg(test)]
mod tests {
    use crate::watchdog::schedwake as model;

    /// The turn as the send helper frames it for the pane (the real
    /// `Shape::Send` framing the delivery uses): the watchdog's peer envelope,
    /// the row tag, the prompt. At the longest name and prompt the grammar
    /// accepts it stays far below the inline limit, so it is never turned into
    /// a pointer notice.
    #[test]
    fn the_pane_gets_the_watchdog_envelope_the_row_tag_and_the_prompt() {
        let schedule = model::parse(
            "[orchestrator_wake]\nrounds = every 30m 08:00-18:00 | Run the fleet pass.\n",
        );
        let [row] = schedule.rows.as_slice() else {
            panic!("one row: {schedule:?}");
        };
        let framed = crate::deliver::framed_send(super::super::ACTOR, &model::turn_text(row));
        assert_eq!(
            framed.lines().collect::<Vec<_>>(),
            [
                "⟦ae:msg from watchdog⟧",
                "⟦ae:wake rounds⟧",
                "Run the fleet pass."
            ]
        );
        assert!(crate::provenance::is_ae_turn(
            framed.lines().next().unwrap_or_default()
        ));
        let name = "n".repeat(model::MAX_NAME);
        let prompt = "\u{2026}".repeat(model::MAX_PROMPT / 3);
        let widest = model::parse(&format!(
            "[orchestrator_wake]\n{name} = daily 07:20 | {prompt}\n"
        ));
        let [row] = widest.rows.as_slice() else {
            panic!("one row at both caps: {widest:?}");
        };
        let framed = crate::deliver::framed_send(super::super::ACTOR, &model::turn_text(row));
        assert!(
            u64::try_from(framed.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(4)
                < crate::deliver::notice::LIMIT,
            "{} bytes",
            framed.len()
        );
    }
}
