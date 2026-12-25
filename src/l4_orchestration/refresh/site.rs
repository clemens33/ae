//! What the steps read of the world around a seat, and what they do to it.

use super::seat::{Admitted, Seat};
use crate::error::Result as Answer;
use crate::policy::{Proof, files};
use crate::refresh_facts::{self as facts, Baseline, Facts, Failed, Fault, Phase, Run};
use crate::render::SeatTexts;
use crate::reseat::{Restarted, StopPolicy};
use crate::seatcompact_run::{One, OneSeat};
use crate::time::Timestamp;
use crate::tracked::Exact;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The seat of a refresh as its steps meet it. Every method answers from the
/// real seat; a test puts its own answer in the place of the ones that need a
/// pane, a process or a failing disk, and leaves the order of the steps, their
/// journal, their locks and their files alone.
pub(super) trait Site {
    fn seat(&self) -> &Seat;

    /// Append one row of `run`, durable when this returns.
    fn log(&self, run: &Run, phase: Phase, facts: Facts<'_>) -> Result<(), String> {
        self.seat().log(run, phase, facts)
    }

    /// The start that a refresh may end.
    fn endable(&self) -> Admitted<String> {
        self.seat().endable()
    }

    /// Whether the seat is owed a refresh and can be resumed exactly, with its
    /// conversation file as it is now.
    fn admit(&self) -> Admitted<Baseline> {
        let seat = self.seat();
        seat.owes()?;
        let before = seat.resumable()?;
        seat.undeclared()?;
        Ok(before)
    }

    fn watchdog_keeps_away(&self) -> Result<Option<crate::store::NodeId>, String> {
        self.seat().watchdog_keeps_away()
    }

    fn start(&self) -> Option<String> {
        self.seat().start()
    }

    fn still(&self, start: &str) -> Result<(), String> {
        self.seat().still(start)
    }

    fn placed(&self) -> Result<(), String> {
        self.seat().placed()
    }

    fn at_shell(&self) -> bool {
        self.seat().at_shell()
    }

    fn quiet(&self) -> Admitted<()> {
        self.seat().quiet()
    }

    fn untouched(&self, began: Timestamp) -> Admitted<()> {
        self.seat().untouched(began)
    }

    /// Whether a checkpoint request can go into the seat's input box.
    fn input_ready(&self) -> Result<(), String> {
        match self.seat().look().as_ref().map(facts::input_ready) {
            Some(ready) => ready.map_err(|refused| refused.detail),
            None => Err("ae could not read the pane".to_owned()),
        }
    }

    fn conversation_file(&self) -> Result<PathBuf, String> {
        self.seat().store_file()
    }

    /// End the tool, once `last_word` allows it, and start the seat again on
    /// its own records.
    fn restart(
        &self,
        last_word: &mut dyn FnMut() -> bool,
        said: &mut Vec<u8>,
    ) -> std::io::Result<Restarted> {
        let Seat {
            dir,
            session,
            target,
            ..
        } = self.seat();
        crate::reseat::restart_locked(dir, session, target, StopPolicy::Idle, last_word, said)
    }

    /// Checkpoint and compact the seat for the refresh `run`.
    fn compact(
        &self,
        root: &Path,
        run: &str,
        exact: Exact<'_>,
        rest: &mut dyn FnMut() -> bool,
        last_word: &mut dyn FnMut() -> bool,
        _recorded: &mut dyn FnMut() -> bool,
    ) -> Answer<OneSeat> {
        let seat = self.seat();
        let one = One {
            slot: &seat.target.slot,
            launch: &seat.launch,
            exact,
            rest,
            last_word,
        };
        crate::seatcompact_run::run_one(
            root,
            &seat.session,
            run,
            one,
            &mut || false,
            &mut std::io::sink(),
        )
    }

    /// The texts a start would hand the seat now.
    fn texts(&self) -> Result<SeatTexts, Failed> {
        let seat = self.seat();
        crate::run::current_texts(&seat.dir, &seat.target.slot)
            .map_err(|why| Failed::new(Fault::ConfigChanged, why))
    }

    fn write_proof(&self, proof: &Proof) -> std::io::Result<()> {
        let seat = self.seat();
        files::write_proof(&seat.dir, &seat.target.slot, proof)
    }

    /// Let the seat go on for `gap`.
    fn pause(&self, gap: Duration) {
        std::thread::sleep(gap);
    }
}

impl Site for Seat {
    fn seat(&self) -> &Seat {
        self
    }
}
