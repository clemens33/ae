//! FROZEN ACCEPTANCE (errsign): ae knows a turn of Claude that ended on an error, as Claude Code
//! 2.1.358 draws it. Install byte-identically as `tests/it/errsign_spec.rs`, with
//! `mod errsign_spec;` in `tests/it/main.rs` and the folder `tests/fixtures/claude-api-error/`,
//! whose README says how each screen was made. `tests/it/deliver/errhint_spec.rs` sends real
//! messages to such a seat.
//!
//! Claude writes grey words into its empty box after a failed turn. Version 2.1.358 has new words,
//! and ae took them for typed text: no message, reminder or nudge reached the seat until a person
//! typed into its pane.

use ae::deliver::region::{self, Occupancy};
use ae::harness_state::has_human_draft;
use ae::tool::{InputModel, ToolKind};

/// Named screens: the styled one, which a delivery reads before it types, and the plain one, which
/// the watchdog reads.
macro_rules! screens {
    ($($name:literal),+ $(,)?) => {
        &[$((
            $name,
            include_str!(concat!("../fixtures/claude-api-error/", $name, "-2.1.358.esc")),
            include_str!(concat!("../fixtures/claude-api-error/", $name, "-2.1.358.txt")),
        )),+]
    };
}

type Screens = &'static [(&'static str, &'static str, &'static str)];

/// An empty box after a failed turn, with either grey hint of Claude in it.
const HINTED: Screens = screens![
    "hint-send-80x24",
    "hint-send-40x23",
    "hint-fixed-80x24",
    "hint-fixed-40x23",
];

/// The words of the first hint, typed by a person. The cursor stands behind them or on the first
/// letter, where Claude draws it in its own hint too.
const TYPED: Screens = screens![
    "typed-end-80x24",
    "typed-end-40x23",
    "typed-home-80x24",
    "typed-home-40x23",
];

const SEND: &str = "Send a message to try again";
const FIXED: &str = "Once fixed, send a message";

/// What the box of a styled screen holds: its occupancy, and the cells and rows of its text.
fn held(styled: &str) -> (Occupancy, usize, usize) {
    let read = region::read(styled, InputModel::BorderDelimited);
    (read.occupancy, read.cells, read.rows)
}

/// `screen` with `new` in place of `old`, which it shows once.
fn swapped(screen: &str, old: &str, new: &str) -> String {
    assert_eq!(screen.matches(old).count(), 1, "SETUP: {old} in {screen}");
    screen.replace(old, new)
}

/// The box is empty for a delivery and for the watchdog, with and without a status line.
#[test]
fn errsign_the_grey_words_in_an_empty_box_are_no_typed_text() {
    for &(name, styled, plain) in HINTED {
        assert_eq!(held(styled), (Occupancy::Idle, 0, 0), "{name}");
        let status = swapped(plain, "  ⏵⏵", "  🧠 Opus 5.6 (high)  📁 work\n  ⏵⏵");
        for (screen, why) in [
            (plain, "as captured"),
            (status.as_str(), "over a status line"),
        ] {
            assert!(
                !has_human_draft(screen, ToolKind::Claude),
                "{name}, {why}: {screen}"
            );
        }
    }
}

/// Claude draws its own words faint, and typed text never. So the same words stay the draft of the
/// person who typed them, and so does a hint that nobody measured.
#[test]
fn errsign_the_same_words_typed_by_a_person_stay_a_draft() {
    let typed = (Occupancy::Occupied, 22, 1);
    for &(name, styled, _) in TYPED {
        assert_eq!(held(styled), typed, "{name}");
    }
    for &(name, styled, _) in &TYPED[..2] {
        assert_eq!(
            held(&swapped(styled, SEND, FIXED)),
            typed,
            "{name}: {FIXED}"
        );
    }
    let (_, hint, _) = HINTED[0];
    for (why, row) in [
        (
            "one more word",
            "\u{1b}[7mS\u{1b}[0;2mend a message to try again now",
        ),
        (
            "one word that is not faint",
            "\u{1b}[7mS\u{1b}[0;2mend a \u{1b}[0mmessage\u{1b}[2m to try again",
        ),
        (
            "a first letter without the cursor",
            "S\u{1b}[2mend a message to try again",
        ),
    ] {
        let screen = swapped(hint, "\u{1b}[7mS\u{1b}[0;2mend a message to try again", row);
        assert_eq!(held(&screen).0, Occupancy::Occupied, "{why}");
    }
}
