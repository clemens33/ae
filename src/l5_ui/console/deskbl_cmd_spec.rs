//! `/board` operands other than `backlog` keep the old refusal and name backlog.

use super::BOARD_OPERAND;

#[test]
fn the_board_operand_refusal_names_backlog_and_keeps_the_old_words() {
    assert!(BOARD_OPERAND.contains("/board takes no argument"));
    assert!(
        BOARD_OPERAND.contains("backlog"),
        "the refusal must name backlog: {BOARD_OPERAND}"
    );
}
