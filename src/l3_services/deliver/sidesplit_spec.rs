//! FROZEN ACCEPTANCE (sidesplit): the strict proof of a payload and the watchdog's look at the box,
//! beside an open side chat of Codex.
//!
//! ae pastes some notices without a person asking for them, such as the overview of the watchdog.
//! Their Enter needs the whole payload in the box and nothing else, and a soft wrap counts only where
//! the next word did not fit. Beside a side chat the box ends at the divider. The caller still gives
//! the columns of the pane.
//!
//! A restart ends whatever the client runs beside its turn. So it asks for that first, and an open side
//! chat counts. The last two tests pin these questions.
//!
//! `tests/it/sidesplit_spec.rs` pins the other readings of these screens, and
//! `tests/it/reseat/shellmark_spec.rs` the restart itself.
//!
//! RED on `05f459ae9`: `a_payload_*`, `the_watchdog_*` and `a_warning_*`. The other two are guards.

use super::payload::{Drawing, Shown, shown};
use super::region::Occupancy;
use crate::harness_state::{background_work, standing_limit};
use crate::sgr::plain_text;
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

// ---- what a restart asks ---------------------------------------------------------------------------

/// Codex draws its warning cell at the right end of the row that names the side chat, and a narrow half
/// keeps fewer hints before the name.
#[test]
fn a_warning_beside_the_footer_hides_no_open_side_chat() {
    let work = |frame: &str| background_work(&plain_text(frame), ToolKind::Codex);
    for frame in [
        screen!("main", "80"),
        screen!("main", "200"),
        // Only one blank is left between the name and the warning.
        screen!("warn-main", "72"),
        screen!("warn-main", "80"),
        screen!("warn-main", "100"),
        screen!("warn-main", "120"),
        screen!("warn-main", "200"),
        // With words in the box only the name of the side chat is left of the warning.
        screen!("warn-main-draft", "80"),
        screen!("warn-main-draft", "100"),
    ] {
        assert!(work(frame).is_some(), "{frame}");
    }
    // Here no side chat is open: a warning alone, and the same words in the transcript and in the box.
    let warned =
        include_str!("../../../tests/fixtures/codex-composer/codex-idle-wrapped-0.180.0-80x23.esc");
    assert_eq!(work(warned), None, "{warned}");
    let alone = plain_text(screen!("alone", "100"));
    for (row, words) in [
        ("• done.", "• The footer said ⌃/ for side"),
        ("› Ask Codex to do anything", "› what is ⌃/ for side"),
    ] {
        assert!(alone.contains(row), "SETUP: {row:?} in {alone}");
        let quoted = alone.replacen(row, words, 1);
        assert_eq!(work(&quoted), None, "{quoted}");
    }
}

/// A seat at its limit cannot answer, whatever else its frame shows. Codex draws the count of its
/// background terminals over the box and names the side chat under it.
#[test]
fn a_limit_stands_beside_a_background_terminal_and_a_side_chat() {
    const TERMINAL: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-background-terminal-0.180.0-80x30.esc"
    );
    let limit = [
        "■ You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to",
        "purchase more credits or try again at Sep 26th, 2026 10:11 AM.",
    ];
    // The person asked again once the limit was over, and Codex answered.
    let later = [limit[0], limit[1], "", "› go on", "", "• done."];
    let screen = |cells: &[&str], terminal: bool, side: bool| {
        let plain = plain_text(TERMINAL);
        let mut rows: Vec<String> = plain.lines().map(str::to_owned).collect();
        let find = |words: &str| rows.iter().position(|row| row.contains(words));
        let count = find("1 background terminal running").expect("SETUP: the terminal row");
        let hints = find("? for shortcuts").expect("SETUP: the row of the hints");
        let first = count - 1 - cells.len();
        for (row, cell) in rows[first..].iter_mut().zip(cells) {
            assert_eq!(row.trim(), "", "SETUP: a blank row: {plain}");
            *row = (*cell).to_owned();
        }
        if !terminal {
            rows[count].clear();
        }
        if side {
            rows[hints] = format!("{} · ⌃/ for side", rows[hints].trim_end());
        }
        rows.join("\n")
    };
    for (terminal, side) in [(true, false), (false, true), (true, true)] {
        let frame = screen(&limit, terminal, side);
        assert!(standing_limit(&frame, "codex"), "{frame}");
        let frame = screen(&later, terminal, side);
        assert!(!standing_limit(&frame, "codex"), "{frame}");
    }
}
