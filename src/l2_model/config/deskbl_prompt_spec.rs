//! The seeded Board section teaches the two-step move and the caps.

#![allow(
    clippy::expect_used,
    reason = "failed acceptance fixtures need a label"
)]

use super::{SEAT_TEMPLATE, prompt_rows};
const CAPS: &str = "At most 16 items in all, and at most 12 DECIDE, 6 COMING, 6 RUNNING, 6 WAITING ON OTHERS, 4 LINKS";
const FORWARD: &str = "Add the item with desk backlog set, text starting (was D<n>), and only after that command exits 0 run desk set without the item.";
const REVERSE: &str = "Add the DECIDE item with desk set, and drop the B item only after desk set exits 0 with written, or after desk show shows the item and an identical desk backlog set that still holds the B item exits 0.";
const UNCONFIRMED: &str = "After desk backlog set prints UNCONFIRMED, run that identical desk backlog set again until it exits 0. Do not retry a desk set that prints UNCONFIRMED.";
const FAILED: &str = "After desk backlog set prints FAILED AFTER WRITE, run desk backlog show, then that identical desk backlog set once more, and remove the source item only after that retry exits 0. Do not retry a desk set that prints FAILED AFTER WRITE.";
const IDENTITY: &str = "A different item takes a fresh B id, and a kept id keeps its parked date.";
const PIN: &str = "The Telegram pin never shows the backlog.";

fn board_section() -> String {
    let prompt = prompt_rows(SEAT_TEMPLATE)
        .pop()
        .expect("the instructions that a seat launch uses")
        .value;
    let board = prompt
        .split_once("\n## Board\n")
        .expect("the board guidance")
        .1;
    board
        .split_once("\n## Topics, tags and decisions\n")
        .expect("the board guidance ends at the topics section")
        .0
        .to_owned()
}

#[test]
fn the_seeded_prompt_teaches_the_backlog_verb_both_moves_and_the_caps() {
    let board = board_section();
    for sentence in [CAPS, FORWARD, REVERSE, UNCONFIRMED, FAILED, IDENTITY, PIN] {
        assert!(
            board.contains(sentence),
            "missing from the board guidance: {sentence}"
        );
    }
    assert!(board.contains("desk backlog show"));
    assert!(board.contains("desk backlog set"));
    assert!(board.contains("B1"));
    assert!(board.contains("30"));
    assert!(board.contains("8192"));
}

#[test]
fn recovery_removes_the_source_only_after_the_backlog_retry_exits_0() {
    let board = board_section();
    assert!(
        board.contains(FAILED),
        "missing the backlog recovery sentence: {FAILED}"
    );
    assert!(FAILED.contains("desk backlog set"));
    assert!(FAILED.contains("only after that retry exits 0"));
    assert!(board.contains("Do not retry a desk set that prints FAILED AFTER WRITE."));
}
