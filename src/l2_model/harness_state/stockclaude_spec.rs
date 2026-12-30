//! FROZEN ACCEPTANCE (stockclaude), the vim keys: install byte-identically as
//! `src/l2_model/harness_state/stockclaude_spec.rs`, with `#[cfg(test)] mod stockclaude_spec;` in
//! `src/l2_model/harness_state.rs`.
//!
//! Before ae ends a seat it asks whether a turn runs and whether work runs behind the box. With vim
//! keys Claude writes `-- INSERT -- ` before the mode. There it offers no interrupt, and in a narrow
//! pane it leaves out the count of its shells.

use super::{background_work, running_turn, unread_claude};
use crate::tool::ToolKind;

macro_rules! stock {
    ($name:literal) => {
        include_str!(concat!(
            "../../../tests/fixtures/stock-claude/",
            $name,
            "-2.1.358.txt"
        ))
    };
}

const BYPASS: &str = "⏵⏵ bypass permissions on";
/// The same at 40 columns, behind the sign.
const CUT: &str = "⏵⏵ bypass permissions";

/// `screen` with `last` as its last row, in place of the mode row.
fn ending(screen: &str, last: &str) -> String {
    let Some((above, _)) = screen.trim_end().rsplit_once('\n') else {
        panic!("SETUP: a mode row: {screen}");
    };
    format!("{above}\n{last}")
}

/// A finished turn in a pane of `width` columns with `mode` behind the sign of INSERT.
fn insert_at(width: usize, mode: &str) -> String {
    let screen = stock!("insert-done-40x23").replace(&"─".repeat(40), &"─".repeat(width));
    ending(&screen, &format!("  -- INSERT -- {mode}"))
}

/// The box of `screen`, which is empty, with `text` in it.
fn typed(screen: &str, text: &str) -> String {
    let typed = screen.replace("❯\u{a0}\n", &format!("❯\u{a0}{text}\n"));
    assert_ne!(typed, screen, "SETUP: an empty box");
    typed
}

fn work(screen: &str) -> Option<String> {
    background_work(screen, ToolKind::Claude)
}

/// Measured with one shell at each width from 40 to 80 columns.
#[test]
fn anyclaude_a_shell_is_counted_behind_the_insert_sign() {
    let measured = stock!("insert-shell-80x24");
    assert_eq!(work(measured).as_deref(), Some("1 shell"), "{measured}");
    for (width, tail, count) in [
        (80, " · 1 shell · ← for agents", "1 shell"),
        (60, " · 1 shell", "1 shell"),
        (50, " · 1 shel", "1 shel"),
        (49, " · 1 she", "1 she"),
        (45, " · 1", "1"),
    ] {
        let screen = insert_at(width, &format!("{BYPASS}{tail}"));
        assert_eq!(work(&screen).as_deref(), Some(count), "{screen}");
    }
}

/// On each of these screens a shell ran. At 41 and 42 columns Claude draws the same row without a
/// shell, so there no row can prove that nothing runs.
#[test]
fn anyclaude_insert_without_room_for_the_count_can_hide_work() {
    let separator = format!("{BYPASS} ·");
    let mut screens = vec![stock!("insert-shell-40x23").to_owned()];
    for (width, mode) in [
        (40, CUT),
        (41, BYPASS),
        (42, BYPASS),
        (43, separator.as_str()),
        (44, separator.as_str()),
    ] {
        screens.push(insert_at(width, mode));
        screens.push(insert_at(width, &format!("{mode}  ")));
    }
    for screen in screens {
        let found = work(&screen);
        assert!(
            found.as_deref().is_some_and(|count| count.contains("cut")),
            "{found:?}\n{screen}"
        );
    }
}

/// Where the count has room, a row without one says that nothing runs.
#[test]
fn anyclaude_insert_with_room_for_the_count_proves_no_work() {
    let hinted = format!("{BYPASS} (shift+tab to cycle) · ← for agents");
    let blanks = format!("{BYPASS}    ");
    for (width, mode) in [
        (43, BYPASS),
        (43, blanks.as_str()),
        (44, BYPASS),
        (61, BYPASS),
        (80, hinted.as_str()),
        (40, "⏵⏵ accept edits on"),
        (40, "⏵⏵ auto mode on"),
        (40, "⏵⏵ don't ask on"),
        (40, "⏸ manual mode on"),
        (40, "⏸ plan mode on · ← for…"),
    ] {
        let screen = insert_at(width, mode);
        assert_eq!(work(&screen), None, "{screen}");
    }
    for screen in [stock!("insert-done-plan-40x23"), stock!("done-40x23")] {
        assert_eq!(work(screen), None, "{screen}");
    }
}

/// Below 25 columns Claude cuts the name of the mode, with the usual keys, and still counts behind
/// it. Measured with one shell and without one at each of these widths.
#[test]
fn anyclaude_a_shell_is_counted_behind_a_cut_mode() {
    for (width, count) in [(24, " · 1 "), (22, " · 1"), (21, " · "), (20, " ·")] {
        let rules = stock!("shell-40x23").replace(&"─".repeat(40), &"─".repeat(width));
        let shell = ending(&rules, &format!("  ⏵⏵ bypass     {count}"));
        assert!(work(&shell).is_some(), "{shell}");
        let rest = ending(&rules, "  ⏵⏵ bypass ");
        assert_eq!(work(&rest), None, "{rest}");
    }
}

/// Only the mode row counts work. The rows above it belong to the person.
#[test]
fn anyclaude_a_number_in_the_status_line_of_a_person_is_no_work() {
    for status in ["  ⏵⏵ my arrows · 3 files", "  ⏸ 2 songs · 3 left ·"] {
        for mode in [format!("  {BYPASS}"), format!("  -- INSERT -- {BYPASS}")] {
            let screen = ending(stock!("done-80x24"), &format!("{status}\n{mode}"));
            assert_eq!(work(&screen), None, "{screen}");
            let shell = format!("{screen} · 1 shell");
            assert_eq!(work(&shell).as_deref(), Some("1 shell"), "{shell}");
        }
    }
}

/// With text in the box the ordinary reader gives no answer, and the mode row offers no interrupt.
/// The spinner directly above the box still says that a restart would end a turn.
#[test]
fn anyclaude_a_turn_runs_behind_a_box_with_text() {
    let turn = stock!("insert-turn-40x23");
    let draft = typed(turn, "a thought for later");
    let selected = ending(&draft, &format!("  -- VISUAL -- {CUT}"));
    for screen in [
        turn,
        stock!("insert-turn-80x24"),
        stock!("insert-turn-plan-40x23"),
        stock!("insert-turn-status-80x24"),
        stock!("insert-queued-80x24"),
        &draft,
        &selected,
    ] {
        assert!(running_turn(screen, "claude"), "{screen}");
    }
}

/// A spinner that a person typed is no turn, in the first row of the box or in a later one.
#[test]
fn anyclaude_a_typed_spinner_is_no_running_turn() {
    let spinner = "✻ Ionizing… (2s · ↓ 4 tokens)";
    let done = stock!("insert-done-status-80x24");
    let first = typed(done, spinner);
    let later = typed(done, &format!("what does this say?\n  {spinner}"));
    for screen in [
        done,
        stock!("insert-first-40x23"),
        stock!("insert-draft-80x24"),
        &first,
        &later,
    ] {
        assert!(!running_turn(screen, "claude"), "{screen}");
    }
}

/// The overview shows work where Claude draws some. That a count would have no room is no such sign.
#[test]
fn anyclaude_missing_room_is_no_work_in_the_overview() {
    let unread = stock!("unanswered-40x23");
    let shown = |mode: &str| {
        let screen = ending(unread, &format!("  -- INSERT -- {mode}"));
        unread_claude(&screen, ToolKind::Claude)
    };
    for mode in [CUT, BYPASS, "⏸ plan mode on"] {
        assert!(shown(mode), "unknown: {mode}");
    }
    for mode in [
        "⏵⏵ bypass permissions on · 1 shell",
        "⏵⏵ bypass permissions on ·",
    ] {
        assert!(!shown(mode), "at work: {mode}");
    }
}
