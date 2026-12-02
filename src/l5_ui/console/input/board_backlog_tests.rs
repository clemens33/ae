//! `/board backlog` on the chat's composer: the owner and a read-only console
//! both get the one effect, and any other operand keeps its refusal.

use std::time::{Duration, Instant};

use super::{BOARD_OPERAND, Command, Effect, Input, Reading, command_to};

fn pair() -> Vec<String> {
    vec!["lead".to_owned(), "colead".to_owned()]
}

fn at(base: Instant, ms: u64) -> Instant {
    base + Duration::from_millis(ms)
}

#[test]
fn the_command_reader_knows_the_board_forms_and_nothing_else_after_the_slash_word() {
    let read = |line: &[u8]| command_to(line, &pair(), "lead");
    assert!(matches!(read(b"/board"), Command::Board));
    assert!(matches!(read(b"/board backlog"), Command::BoardBacklog));
    for operand in [
        &b"/board more"[..],
        b"/board Backlog",
        b"/board backlog extra",
        b"/board backlog backlog",
    ] {
        assert!(
            matches!(read(operand), Command::BoardOperand),
            "{}",
            String::from_utf8_lossy(operand)
        );
    }
}

#[test]
fn an_owner_asks_for_the_backlog_with_one_effect_and_an_operand_is_told_off() {
    let base = Instant::now();
    let mut input = Input::new(pair());
    let _ = input.tick(Reading::Owner, base);
    assert_eq!(
        input.chunk(b"/board backlog\r", at(base, 1)),
        [Effect::BoardBacklog]
    );
    assert_eq!(input.chunk(b"/board\r", at(base, 2)), [Effect::Board]);
    assert_eq!(
        input.chunk(b"/board more\r", at(base, 3)),
        [Effect::Print(BOARD_OPERAND.to_owned())]
    );
}

#[test]
fn a_read_only_console_may_read_the_backlog_as_it_may_read_the_board() {
    let base = Instant::now();
    let mut input = Input::new(pair());
    let _ = input.tick(Reading::NotOwner("elsewhere".to_owned()), base);
    assert_eq!(
        input.chunk(b"/board backlog\r", at(base, 1)),
        [Effect::BoardBacklog]
    );
    assert_eq!(input.chunk(b"/board\r", at(base, 2)), [Effect::Board]);
    assert_eq!(
        input.chunk(b"/board more\r", at(base, 3)),
        [Effect::Print(BOARD_OPERAND.to_owned())]
    );
}
