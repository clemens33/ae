//! INERT SCAFFOLD for the frozen T4 specification compile probe only. It makes
//! no call and writes nothing; the real outbound pump replaces it after the RED.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Settings, Worker};
use crate::telegram::routing::World;

/// The Teams cursor file in every session meta directory.
pub const CURSOR_FILE: &str = "teams-outbound.cursor";
/// The DECIDE told set under the bridge state directory.
pub const TOLD_FILE: &str = "decide-told";

/// Why the outbound state cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundError {
    Damaged,
    Io,
}

/// What one outbound pass did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutboundPass {
    pub delivered: usize,
    pub decided: usize,
    pub skipped: usize,
    pub stale: usize,
    pub owed: usize,
    pub notices: Vec<OutboundNotice>,
    pub next_due: Option<Duration>,
}

/// A local outbound notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutboundNotice {
    RowWaiting { session: String },
    RowAmbiguous { session: String },
    CursorRefused { session: String },
    EchoUnreadable { session: String },
    DecideAmbiguous,
    DecideUnexplained,
}

/// The outbound counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OutboundStatus {
    pub waiting_rows: usize,
    pub ambiguous_rows: usize,
    pub decide_told: usize,
    pub decide_ambiguous: usize,
    pub decide_unexplained: usize,
}

/// The row pumps and the DECIDE reader of one daemon.
#[derive(Debug)]
pub struct Pumps {
    _sessions: Vec<PathBuf>,
    _inert: (),
}

impl Pumps {
    /// Build the pumps.
    ///
    /// # Errors
    /// The told set or a cursor cannot be used.
    pub fn new(state: &Path, settings: &Settings, since: i64) -> Result<Self, OutboundError> {
        let _ = (state, settings.account_id().len(), since);
        Ok(Self {
            _sessions: Vec::new(),
            _inert: (),
        })
    }

    /// One outbound pass.
    pub fn pass(
        &mut self,
        worker: &mut Worker,
        now: i64,
        world: &dyn World,
        config: &Path,
    ) -> OutboundPass {
        let _ = (worker.status(), now, world.running().len(), config);
        OutboundPass::default()
    }

    /// The counters.
    #[must_use]
    pub fn status(&self) -> OutboundStatus {
        OutboundStatus::default()
    }
}

/// Rebaseline the Teams outbound state.
///
/// # Errors
/// The state cannot be rewritten.
pub fn rebaseline(
    state: &Path,
    digest: &str,
    session_dirs: &[PathBuf],
    orchestrator: Option<&Path>,
) -> Result<(), OutboundError> {
    let _ = (state, digest, session_dirs.len(), orchestrator);
    Ok(())
}

#[cfg(test)]
mod tests;
