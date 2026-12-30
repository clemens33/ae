//! FROZEN ACCEPTANCE (newmodel), when a new Codex takes its first message: install byte-identically
//! as `src/l2_model/harness_state/codexready_spec.rs`, with `#[cfg(test)] mod codexready_spec;` in
//! `src/l2_model/harness_state.rs`.
//!
//! The first row with text under the empty box tells it: `? for shortcuts` alone while Codex starts,
//! any other text once it is ready. The box stands between two rules, or without rules over a blank
//! row. The recorded screens are in `tests/fixtures/codex-start/`.

use super::{codex_first_turn_ready, codex_starting};

macro_rules! screen {
    ($name:literal) => {
        (
            $name,
            crate::sgr::plain_text(include_str!(concat!(
                "../../../tests/fixtures/",
                $name,
                ".esc"
            ))),
        )
    };
}

const EMPTY: &str = "› Ask Codex to do anything";

/// What ae asks about once its own text stands in the box: the screen with the empty row instead.
fn emptied(screen: &str, text: &str) -> String {
    let filled = format!("› {text}");
    assert!(screen.contains(&filled), "setup: a filled box: {screen}");
    screen.replace(&filled, EMPTY)
}

/// The rows of `screen`, each as `drawn` answers for the row and its place under the empty box.
fn redrawn(screen: &str, drawn: impl Fn(usize, &str) -> bool) -> String {
    let rows: Vec<&str> = screen.lines().collect();
    let Some(prompt) = rows.iter().position(|row| row.starts_with(EMPTY)) else {
        panic!("setup: an empty box: {screen}");
    };
    let kept = rows.iter().enumerate().map(|(at, row)| {
        if at < prompt || drawn(at - prompt, row) {
            *row
        } else {
            ""
        }
    });
    kept.collect::<Vec<_>>().join("\n")
}

fn is_rule(row: &str) -> bool {
    !row.is_empty() && row.chars().all(|cell| cell == '─')
}

/// Kills: a wait for the name of a model that ae knows, and one for a box between two rules.
#[test]
fn codexready_any_status_under_the_empty_box_is_ready() {
    for (name, screen) in [
        screen!("codex-start/codex-ready-0.180.0-80x24"),
        screen!("codex-start/codex-ready-0.180.0-200x50"),
        screen!("codex-start/codex-ready-0.180.0-39x23"),
        screen!("codex-start/codex-ready-default-0.180.0-80x24"),
        screen!("codex-start/codex-ready-nova-0.180.0-200x50"),
        screen!("codex-start/codex-ready-nova-0.180.0-39x23"),
        screen!("codex-start/codex-ready-probe-0.180.0-80x24"),
        screen!("codex-start/codex-ready-folder-0.180.0-80x24"),
        screen!("codex-start/codex-ready-plain-0.180.0-200x50"),
        screen!("codex-start/codex-ready-shaded-0.180.0-200x50"),
        screen!("codex-start/codex-ready-shaded-nova-0.180.0-39x23"),
        screen!("codex-start/codex-ready-shaded-folder-0.180.0-200x50"),
        screen!("codex-start/codex-ready-shaded-plain-0.180.0-200x50"),
        // Older releases.
        screen!("codex-composer/codex-idle-0.156.1-200x40"),
        screen!("codex-composer/codex-idle-0.174.0-30x30"),
    ] {
        assert!(codex_first_turn_ready(&screen), "{name}: {screen}");
        assert!(!codex_starting(&screen), "{name}: {screen}");
    }
}

/// Kills: an Enter while Codex still starts, and one on its question.
#[test]
fn codexready_a_start_and_a_question_are_not_ready() {
    for (name, screen) in [
        screen!("codex-start/codex-start-0.180.0-80x24"),
        screen!("codex-start/codex-start-0.180.0-200x50"),
        screen!("codex-start/codex-start-0.180.0-39x23"),
        screen!("codex-start/codex-start-shaded-0.180.0-200x50"),
        screen!("codex-start/codex-start-shaded-0.180.0-39x23"),
        screen!("codex-trust/codex-trust-modal-0.180.0-80x24"),
        screen!("codex-trust/codex-trust-modal-0.180.0-200x50"),
        screen!("codex-trust/codex-trust-modal-0.180.0-39x23"),
    ] {
        assert!(!codex_first_turn_ready(&screen), "{name}: {screen}");
    }
    let asked = include_str!("../../../tests/fixtures/harness-state/codex-modal-112x40.txt");
    assert!(!codex_first_turn_ready(asked), "{asked}");
}

/// Under a text the hints are gone: a ready Codex keeps its status, a starting one shows no row.
///
/// Kills: an Enter after an answered question while Codex starts again, and one on the draft of a
/// person.
#[test]
fn codexready_our_own_text_in_the_box_hides_only_the_hints() {
    for (name, filled) in [
        screen!("codex-start/codex-draft-plain-0.180.0-200x50"),
        screen!("codex-start/codex-draft-shaded-plain-0.180.0-200x50"),
    ] {
        assert!(!codex_first_turn_ready(&filled), "{name}: {filled}");
        let screen = emptied(&filled, "half a thought");
        assert!(codex_first_turn_ready(&screen), "{name}: {screen}");
    }
    for (name, start) in [
        screen!("codex-start/codex-start-0.180.0-200x50"),
        screen!("codex-start/codex-start-shaded-0.180.0-200x50"),
    ] {
        let screen = redrawn(&start, |_, row| !row.contains("? for shortcuts"));
        assert_ne!(screen, start, "setup: {name}");
        assert!(!codex_first_turn_ready(&screen), "{name}: {screen}");
        assert!(!codex_starting(&screen), "{name}: {screen}");
    }
}

/// Codex holds a turn that came too early. It says so under the box, or under its model row.
///
/// Kills: a read of the first row alone.
#[test]
fn codexready_a_held_turn_is_not_ready() {
    for (name, held) in [
        screen!("codex-composer/codex-held-startup-draft-0.174.0-80x30"),
        screen!("codex-composer/codex-held-startup-0.174.0-80x30"),
    ] {
        let ruled = emptied(&held, "delivery during startup");
        let shaded: Vec<&str> = ruled
            .lines()
            .map(|row| if is_rule(row) { "" } else { row })
            .collect();
        for screen in [ruled.clone(), shaded.join("\n")] {
            assert!(!codex_first_turn_ready(&screen), "{name}: {screen}");
            assert!(!codex_starting(&screen), "{name}: {screen}");
        }
    }
}

/// Kills: a paste into a screen that Codex has drawn only in part.
#[test]
fn codexready_half_a_frame_is_not_ready() {
    let (_, whole) = screen!("codex-start/codex-ready-0.180.0-80x24");
    assert!(codex_first_turn_ready(&redrawn(&whole, |_, _| true)));
    let no_lower_rule = redrawn(&whole, |_, row| !is_rule(row));
    let no_first_row = redrawn(&whole, |under, _| under != 2);
    for screen in [no_lower_rule, no_first_row] {
        assert_ne!(screen.trim_end(), whole.trim_end(), "setup: a row is gone");
        assert!(!codex_first_turn_ready(&screen), "{screen}");
        assert!(!codex_starting(&screen), "{screen}");
    }
}

/// Kills: a read of a box that is only a copy in the text above the live one.
#[test]
fn codexready_only_the_last_box_counts() {
    for (name, start, ready) in [
        (
            "between rules",
            screen!("codex-start/codex-start-0.180.0-200x50").1,
            screen!("codex-start/codex-ready-0.180.0-200x50").1,
        ),
        (
            "without rules",
            screen!("codex-start/codex-start-shaded-0.180.0-200x50").1,
            screen!("codex-start/codex-ready-shaded-0.180.0-200x50").1,
        ),
    ] {
        let starts = format!("{ready}\n{start}");
        assert!(!codex_first_turn_ready(&starts), "{name}: {starts}");
        assert!(codex_starting(&starts), "{name}: {starts}");
        let answers = format!("{start}\n{ready}");
        assert!(codex_first_turn_ready(&answers), "{name}: {answers}");
        assert!(!codex_starting(&answers), "{name}: {answers}");
    }
}
