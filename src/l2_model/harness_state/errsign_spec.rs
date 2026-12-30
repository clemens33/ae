//! FROZEN ACCEPTANCE (errsign), the running turn: install byte-identically as
//! `src/l2_model/harness_state/errsign_spec.rs`, with `#[cfg(test)] mod errsign_spec;` in
//! `src/l2_model/harness_state.rs`.
//!
//! While Claude waits for its next try after an error, only the last row says that the turn runs, and
//! a pane of 40 columns cuts its words. A restart of the orchestrator and a move of a seat ask this
//! reader before they stop a seat.

use super::running_turn;

macro_rules! screen {
    ($name:literal) => {
        (
            $name,
            include_str!(concat!("../../../tests/fixtures/", $name, "-2.1.358.txt")),
        )
    };
}

#[test]
fn errsign_a_cut_offer_to_interrupt_is_a_running_turn() {
    for (name, screen) in [
        screen!("stock-claude/retry-80x24"),
        screen!("stock-claude/retry-40x23"),
        screen!("stock-claude/bare-40x23"),
    ] {
        assert!(running_turn(screen, "claude"), "{name}: {screen}");
    }
    for (name, screen) in [
        screen!("stock-claude/failed-40x23"),
        screen!("stock-claude/done-40x23"),
        screen!("claude-api-error/hint-send-40x23"),
    ] {
        assert!(!running_turn(screen, "claude"), "{name}: {screen}");
    }
}
