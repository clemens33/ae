//! The seat-level unreachable booking (audit F9): the cycle's witness of a
//! seat's refused deliveries and the one locked `alert` it books.
//!
//! The cycle lists the panes (each window's `window_activity` second `A`)
//! BEFORE it reads its journal snapshot, so a refusal appended between the
//! two reads is not covered by `A`. The booking is therefore judged only from
//! the PREVIOUS cycle's snapshot, the [`Witness`]: every row in it was in the
//! journal before this cycle's listing. This cycle's snapshot and the fresh
//! read under the journal lock may only veto. A fresh carry only witnesses,
//! and a restarted daemon reads a booked row that still stands from the
//! journal ([`crate::watchdog::reach_stand`]) and books nothing.

use std::io::Write;

use crate::events::{Event, SessionKey};
use crate::store;
use crate::time::Timestamp;
use crate::tmux::WindowActivity;
use crate::watchdog::{
    REACH_WINDOW_SECS, ReachRefusal, quiet_hash, reach_cut, reach_refusals, reach_stand,
    reach_summary,
};

use super::{Cycle, Journal, PaneState};

/// The counted refusals of one seat's current run as one journal snapshot
/// showed them, under the start key they were read against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Witness {
    /// The current start key `<slot>:<launch>:<pid>`.
    start: String,
    /// Each counted refusal and the hash of its record's raw fields.
    rows: Vec<(ReachRefusal, u64)>,
}

impl Witness {
    fn refusals(&self) -> Vec<ReachRefusal> {
        self.rows
            .iter()
            .map(|(refusal, _)| refusal.clone())
            .collect()
    }

    /// Whether `current` still begins with every witnessed row, each the
    /// same record at the same position.
    fn prefix_of(&self, current: &Self) -> bool {
        self.start == current.start
            && current.rows.len() >= self.rows.len()
            && self
                .rows
                .iter()
                .zip(&current.rows)
                .all(|(old, new)| old == new)
    }
}

/// What one journal read says about one seat: the run under the current start
/// key, and whether a booked row stands. `None` when no current incarnation
/// is proven: no start key, a damaged one, or one whose launch the meta no
/// longer records.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    witness: Witness,
    standing: bool,
}

/// The seat a reading is taken for.
#[derive(Debug, Clone, Copy)]
pub(super) struct Seat<'a> {
    pub(super) key: SessionKey<'a>,
    pub(super) slot: &'a str,
    pub(super) agent: &'a str,
}

/// The hash of the whole parsed record: a row rewritten in place at the same
/// position, or another attempt in the same second with the same clause, is
/// a different row.
fn line(event: &Event) -> u64 {
    quiet_hash(&format!("{event:?}"))
}

fn read(
    events: &[Event],
    seat: Seat<'_>,
    started: Option<i64>,
    launch: Option<&str>,
) -> Option<Reading> {
    let cut = reach_cut(events, seat.key, seat.slot, seat.agent)?;
    let start = cut.current(launch)?.to_owned();
    let rows = reach_refusals(events, seat.key, seat.slot, seat.agent, started, launch)
        .into_iter()
        .map(|refusal| {
            let hash = line(&events[refusal.pos]);
            (refusal, hash)
        })
        .collect();
    let standing = reach_stand(events, seat.key, seat.slot, seat.agent, launch).is_some();
    Some(Reading {
        witness: Witness { start, rows },
        standing,
    })
}

/// The activity second a booking may judge silence by: only a window that
/// holds the seat's pane alone. A shared window, or no readable stamp, books
/// nothing.
fn silence(window: Option<WindowActivity>) -> Option<i64> {
    window
        .filter(|window| window.panes == 1)
        .map(|window| window.at)
}

/// One seat's sight for the step.
pub(super) struct Sight<'a> {
    pub(super) seat: Seat<'a>,
    /// This cycle's journal snapshot, read after the listing.
    pub(super) events: &'a [Event],
    /// The listing's window reading of the seat's pane.
    pub(super) window: Option<WindowActivity>,
    /// The process table's proven start of the seat now.
    pub(super) start: Option<&'a str>,
    /// The meta's launch id of the slot this cycle.
    pub(super) launch: Option<&'a str>,
    /// Whether the pane reads dead this cycle, or its dead latch stands.
    pub(super) dead: bool,
    /// The wake settle: nothing is booked while it holds.
    pub(super) settling: bool,
    pub(super) now: i64,
}

impl Cycle<'_> {
    /// Book the seat-level unreachable `alert` when the PREVIOUS cycle's
    /// witness is due against this cycle's silence, then keep this cycle's
    /// reading as the next witness.
    pub(super) fn reach_step(
        &self,
        sight: &Sight<'_>,
        carried: &mut PaneState,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let previous = carried.reach_witness.take();
        let current = read(sight.events, sight.seat, self.started, sight.launch);
        carried.reach_witness = current.as_ref().map(|reading| reading.witness.clone());
        let (Some(previous), Some(current)) = (previous, current) else {
            return Ok(());
        };
        if sight.settling
            || sight.dead
            || current.standing
            || sight.start != Some(current.witness.start.as_str())
            || !previous.prefix_of(&current.witness)
        {
            return Ok(());
        }
        let Some((count, newest)) = super::reach_admit(
            &previous.refusals(),
            &current.witness.refusals(),
            silence(sight.window),
        ) else {
            return Ok(());
        };
        self.book_reach(sight, &previous, (count, &newest), err)
    }

    /// Append the booked row after the fresh read under the journal lock
    /// still shows the witnessed run under the same start, with the meta's
    /// launch read again and nothing standing; then tell the human.
    fn book_reach(
        &self,
        sight: &Sight<'_>,
        witness: &Witness,
        (count, newest): (u32, &str),
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let summary = reach_summary(count, newest);
        let line = Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        }
        .referring_line_at(
            Timestamp::from_epoch(sight.now),
            "alert",
            (sight.seat.agent, sight.seat.slot),
            &witness.start,
            &summary,
            &[],
        );
        let decided = store::open(self.meta_dir).append_event_decided(|journal| {
            let rows = match &journal {
                store::SourceRead::Ready(bytes) => bytes.as_slice(),
                store::SourceRead::Absent => return Err(None),
                store::SourceRead::Invalid(why) | store::SourceRead::Unreadable(why) => {
                    return Err(Some(why.clone()));
                }
            };
            let events: Vec<Event> = crate::event_text::read_lines(rows)
                .into_iter()
                .filter_map(|row| Event::parse_line(&String::from_utf8_lossy(row)).ok())
                .collect();
            let launch = crate::session::read_meta(self.meta_dir)
                .ok()
                .and_then(|meta| meta.launch_id(sight.seat.slot).map(ToOwned::to_owned));
            let fresh = read(&events, sight.seat, self.started, launch.as_deref());
            if fresh.is_some_and(|fresh| !fresh.standing && witness.prefix_of(&fresh.witness)) {
                Ok(line)
            } else {
                Err(None)
            }
        });
        let why = match decided {
            Ok(Ok(())) => {
                self.notify(
                    sight.seat.agent,
                    &format!(
                        "unreachable — 3 deliveries refused within {}m ({newest})",
                        REACH_WINDOW_SECS / 60
                    ),
                );
                return Ok(());
            }
            Ok(Err(None)) => return Ok(()),
            Ok(Err(Some(why))) => why,
            Err(why) => why.to_string(),
        };
        writeln!(
            err,
            "ae: watchdog: seat unreachable alert for {} not recorded: {why}",
            sight.seat.agent
        )?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "reach_step_tests.rs"]
mod step_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(actor_slot: &str) -> Event {
        Event::parse_line(&format!(
            r#"{{"ts":"2026-12-02T19:00:00Z","actor":"worker","actor_slot":"{actor_slot}","action":"delivery-abandoned","target":"lead","target_slot":"main","summary":"refused: dead pane"}}"#
        ))
        .expect("a fixture line")
    }

    #[test]
    fn two_rows_that_differ_in_one_field_hash_apart() {
        assert_eq!(line(&parsed("spawned.1")), line(&parsed("spawned.1")));
        assert_ne!(line(&parsed("spawned.1")), line(&parsed("spawned.2")));
    }
}
