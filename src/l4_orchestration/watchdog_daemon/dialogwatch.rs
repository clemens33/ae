//! The watchdog's dialog-stuck pass over its seats.
//!
//! RED stub: the predicate returns its neutral value.

use super::self_reseat::Hold;

/// Whether the cycle's self-reseat hold arms the early dialog trigger.
/// RED stub: never.
#[cfg_attr(not(test), allow(dead_code, reason = "RED stub, wired later"))]
pub(super) fn held_unknown(_hold: Option<Hold>, _human_draft: bool) -> bool {
    false
}
