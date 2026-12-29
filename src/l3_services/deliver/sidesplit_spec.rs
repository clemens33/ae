//! FROZEN ACCEPTANCE (sidesplit): the strict proof of a payload and the watchdog's look at the box,
//! beside an open side chat of Codex.
//!
//! ae pastes some notices without a person asking for them, such as the overview of the watchdog.
//! Their Enter needs the whole payload in the box and nothing else, and a soft wrap counts only where
//! the next word did not fit. Beside a side chat the box ends at the divider. The caller still gives
//! the columns of the pane.
//!
//! `tests/it/sidesplit_spec.rs` pins the other readings of these screens.
//!
//! RED on `05f459ae9`: the first and the third test. The second one is a guard.

use super::payload::{Drawing, Shown, shown};
use super::region::Occupancy;
use crate::tool::ToolKind;

macro_rules! screen {
    ($name:literal, $columns:literal) => {
        include_str!(concat!(
            "../../../tests/fixtures/sidesplit/codex-",
            $name,
            "-0.180.0-",
            $columns,
            "x30.esc"
        ))
    };
}

const PLAIN: &str = include_str!("../../../tests/fixtures/own-enter/plain.txt");
const WRAPPED: &str = include_str!("../../../tests/fixtures/own-enter/wrapped.txt");
const LONG: &str = include_str!("../../../tests/fixtures/own-enter/long.txt");

/// What the box of Codex proves of `payload` in a pane of `columns`.
fn proven(frame: &str, columns: usize, payload: &str) -> Option<Shown> {
    let input = ToolKind::Codex.adapter().input;
    let drawing = Drawing {
        model: input.model,
        chip: input.paste_chip,
        columns: Some(columns),
    };
    shown(frame, drawing, payload)
}

#[test]
fn a_payload_is_proven_whole_beside_a_side_chat() {
    for (frame, columns, payload) in [
        (screen!("own-plain", "80"), 80, PLAIN),
        (screen!("own-plain", "100"), 100, PLAIN),
        (screen!("own-plain", "120"), 120, PLAIN),
        (screen!("own-plain", "200"), 200, PLAIN),
        // The words wrap where the main half ends.
        (screen!("own-wrapped", "100"), 100, WRAPPED),
        (screen!("own-wrapped", "120"), 120, WRAPPED),
        (screen!("own-wrapped", "200"), 200, WRAPPED),
        // Words of a person in the side chat, and a turn of it.
        (screen!("side-draft-own", "100"), 100, PLAIN),
        (screen!("side-busy-own", "100"), 100, PLAIN),
    ] {
        assert_eq!(
            proven(frame, columns, payload),
            Some(Shown::Text),
            "{frame}"
        );
        let other = payload.replacen("own paste", "own pasta", 1);
        let other = other.replacen("please review", "please revise", 1);
        assert_ne!(other, payload, "SETUP: another text");
        assert_eq!(proven(frame, columns, &other), None, "{frame}");
    }
    let chip = screen!("own-long", "100");
    let seen = proven(chip, 100, LONG);
    assert!(matches!(seen, Some(Shown::Chip(_))), "{seen:?} {chip}");
}

#[test]
fn nothing_is_proven_without_the_focus_or_beside_other_words() {
    for (frame, columns) in [
        (screen!("focus-own-plain", "100"), 100),
        (screen!("focus-own-plain", "120"), 120),
        (screen!("focus-own-plain", "200"), 200),
        (screen!("focus-side-own", "100"), 100),
        (screen!("side-own", "100"), 100),
        (screen!("main-draft", "100"), 100),
        (screen!("main-dialog", "100"), 100),
        (screen!("side-dialog", "100"), 100),
    ] {
        assert_eq!(proven(frame, columns, PLAIN), None, "{frame}");
    }
    // A person broke the row, although the next word fits beside it.
    let frame = screen!("own-plain", "100");
    let one = PLAIN.replace('\n', " ");
    assert_eq!(proven(frame, 100, &one), None, "{frame}");
}

#[test]
fn the_watchdog_tells_a_free_main_box_from_unsent_text() {
    let look = |frame| super::box_occupancy(frame, ToolKind::Codex);
    for frame in [
        screen!("main", "100"),
        screen!("main", "120"),
        screen!("main", "200"),
        // The words stand in the side chat, and no message waits for them.
        screen!("side-draft", "100"),
        screen!("side-draft-rows", "120"),
        screen!("side-own", "100"),
        screen!("side-busy", "100"),
    ] {
        assert_eq!(look(frame), Occupancy::Idle, "{frame}");
    }
    let draft = screen!("main-draft", "100");
    assert_eq!(look(draft), Occupancy::Occupied, "{draft}");
    for frame in [
        screen!("focus", "80"),
        screen!("focus", "100"),
        screen!("focus-own-plain", "100"),
        screen!("focus-dialog", "100"),
        screen!("main-dialog", "100"),
        screen!("side-dialog", "100"),
    ] {
        assert_ne!(look(frame), Occupancy::Idle, "{frame}");
    }
}
