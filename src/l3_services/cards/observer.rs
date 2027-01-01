//! The turn of a session watchdog. It keeps the card fresh and never sends a line.
use super::{Paths, Pump, Setup, turn};
use std::path::Path;

/// The detached process that makes one turn: `_cards-publish`.
pub const COMMAND: &str = "_cards-publish";

pub(super) fn publish(p: &Paths, now: i64) {
    let _ = turn(p, now, None);
}

/// `_cards-publish`. Both switches are read again here: the start can be old.
pub(crate) fn run(root: &Path, tail: &[String]) -> u8 {
    if !tail.is_empty() {
        return crate::state::EXIT_USAGE;
    }
    if !crate::doors::no_autostart() {
        publish(&Paths::under(root), crate::time::Timestamp::now().epoch());
    }
    0
}

impl Pump {
    /// Start one turn as a process of its own, and wait for nothing. It outlives a stop of this
    /// watchdog, so it keeps the lock to its end and bounds its own calls.
    pub(crate) fn publish(&mut self, dir: &Path) {
        if !self.start(crate::time::Timestamp::now().epoch()) || crate::doors::no_autostart() {
            return;
        }
        // Only a session below the state root of this core may speak for that root.
        let root = crate::doors::state_root(crate::shape::current());
        let root = root.filter(|own| crate::inventory::Roots::home_of(dir) == Some(own.as_path()));
        if root.is_some_and(|root| matches!(Setup::load(&Paths::under(root)), Some(Ok(_))))
            && let Some(core) = crate::shape::resolved_exe()
        {
            crate::transport::run_cards_detached(&core, COMMAND);
        }
    }
}
