//! Where `ae app` draws the steer-off line beyond the frozen acceptance, which
//! reads the full orchestrator panel: the main column, one copy beside a side
//! panel, the panel hidden by the main column's zoom, the wrap, and no line
//! under a composer that cannot write. A child of `app::tests`, driven by hand
//! without tmux.

use super::o7app_units::{at, orchestrated};
use super::*;

const LINE: &str = "codex busy steer is off: x; messages wait until the turn ends";

/// A lane read of session `name` at `seq`, its steer line `steer`.
fn read(name: &str, seq: u64, steer: Option<&str>) -> Answer {
    Answer::View(ViewRead {
        name: name.to_owned(),
        id: ID.to_owned(),
        seq,
        lane: Lane {
            items: vec![said("TURN", 0)],
            coverage: Vec::new(),
        },
        needs: None,
        roster: None,
        steer: steer.map(str::to_owned),
    })
}

fn drawn(app: &mut App, width: u16, height: u16) -> String {
    text(&at(width, height, app))
}

fn row_of(shown: &str, needle: &str) -> usize {
    shown
        .lines()
        .position(|row| row.contains(needle))
        .unwrap_or_else(|| panic!("no {needle:?} in:\n{shown}"))
}

/// Give the main column the orchestrator's own incarnation too: the fleet
/// never lists the proved holder, so the row is put in the list by hand.
fn select_orchestrator(app: &mut App) {
    let orch = crate::orchestrator::ORCHESTRATOR_SESSION;
    app.focus_column(false);
    let at = app.fleet.rows.len();
    app.fleet.rows.push(row(orch, at + 1, false));
    let _ = app.model.select_at(&app.fleet, at);
    app.show();
    assert_eq!(
        app.model.selected(),
        Some(orch),
        "SETUP: the orchestrator row"
    );
}

#[test]
fn the_main_column_draws_the_standing_line_above_its_composer_until_a_read_has_none() {
    let root = Root::new("steer-main");
    let (mut app, _reader) = housed(&root);
    app.answer(read("api", 1, Some(LINE)));
    let shown = drawn(&mut app, 160, 45);
    assert_eq!(shown.matches(LINE).count(), 1, "{shown}");
    let at_line = row_of(&shown, LINE);
    assert!(row_of(&shown, "TURN") < at_line, "below the lane:\n{shown}");
    let next = shown.lines().nth(at_line + 1).unwrap_or_default();
    assert!(next.contains('─'), "above the composer's rule:\n{shown}");

    app.answer(read("api", 2, None));
    let shown = drawn(&mut app, 160, 45);
    assert!(!shown.contains("codex busy steer"), "{shown}");
}

#[test]
fn a_composer_that_cannot_write_draws_no_line() {
    let root = Root::new("steer-stopped");
    let (mut app, reader) = housed(&root);
    refold(&mut app, &reader, &root, &[("api", Status::Stopped)]);
    app.answer(read("api", 1, Some(LINE)));
    let shown = drawn(&mut app, 160, 45);
    assert!(shown.contains("is stopped"), "SETUP: read-only:\n{shown}");
    assert!(!shown.contains("codex busy steer"), "{shown}");
}

#[test]
fn a_narrow_column_wraps_the_line_and_cuts_no_word() {
    let root = Root::new("steer-wrap");
    let (mut app, _reader) = housed(&root);
    let long = format!(
        "codex busy steer is off: {} ENDWORD",
        "a very long reason ".repeat(8).trim_end()
    );
    app.answer(read("api", 1, Some(&long)));
    let shown = drawn(&mut app, 100, 45);
    let first = row_of(&shown, "codex busy steer is off:");
    let last = row_of(&shown, "ENDWORD");
    assert!(last > first, "wrapped, not cut:\n{shown}");
}

/// The longest reason a measured install writes today.
const LONG: &str = "codex busy steer is off: codex 0.179.0 is not measured \
                    (measured: 0.177.4, 0.178.0); messages wait until the turn ends";

/// The rows of `shown`, their ends trimmed, joined by one space: where a line
/// wrapped on spaces reads whole again.
fn joined(shown: &str) -> String {
    shown.lines().map(str::trim).collect::<Vec<_>>().join(" ")
}

#[test]
fn the_smallest_frame_draws_the_whole_line_above_its_composer() {
    let root = Root::new("steer-floor");
    let (mut app, _reader) = housed(&root);
    app.answer(read("api", 1, Some(LONG)));
    let shown = drawn(&mut app, 40, 8);
    assert!(joined(&shown).contains(LONG), "{shown}");
    assert!(shown.contains("to api"), "the composer stands:\n{shown}");
    // Two rows more and the line starts under the sidebar's warning, which stays.
    let shown = drawn(&mut app, 40, 10);
    assert!(joined(&shown).contains(LONG), "{shown}");
    assert!(
        shown.contains("sidebar needs"),
        "the warning stays:\n{shown}"
    );
}

/// The line for a codex release word `release`.
fn unmeasured(release: &str) -> String {
    assert!(
        crate::toolversion::is_release(release),
        "SETUP: an accepted release word"
    );
    format!(
        "codex busy steer is off: codex {release} is not measured (measured: 0.177.4, 0.178.0); \
         messages wait until the turn ends"
    )
}

#[test]
fn a_pre_release_reads_whole_at_the_floor_and_the_longest_word_three_rows_up() {
    let root = Root::new("steer-release");
    let (mut app, _reader) = housed(&root);
    let pre = unmeasured("0.179.0-alpha.12");
    app.answer(read("api", 1, Some(&pre)));
    let shown = drawn(&mut app, 40, 8);
    assert!(joined(&shown).contains(&pre), "{shown}");

    let longest = format!("{0}.{0}.{0}.{0}-{1}", "9".repeat(9), "a".repeat(32));
    let longest = unmeasured(&longest);
    app.answer(read("api", 2, Some(&longest)));
    let shown = drawn(&mut app, 40, 11);
    // The word is wider than the column, so its rows join without a space.
    let squashed = |text: &str| text.split_whitespace().collect::<String>();
    assert!(squashed(&shown).contains(&squashed(&longest)), "{shown}");
}

#[test]
fn a_full_draft_gives_the_line_its_rows_and_the_lane_keeps_its_floor() {
    let root = Root::new("steer-draft");
    let (mut app, _reader) = housed(&root);
    let started = writing(&mut app);
    for _ in 0..30 {
        assert_eq!(app.compose(Key::Newline, started), Some(()));
    }
    app.answer(read("api", 1, Some(LONG)));
    let shown = drawn(&mut app, 40, 20);
    assert!(joined(&shown).contains(LONG), "{shown}");
    let line = row_of(&shown, "codex busy steer is off:");
    assert!(row_of(&shown, "TURN") < line, "a lane row stands:\n{shown}");
    assert!(
        shown.contains("lines above"),
        "the draft is windowed:\n{shown}"
    );
}

#[test]
fn a_full_draft_in_a_side_panel_leaves_the_line_whole() {
    let root = Root::new("steer-panel-draft");
    let (mut app, _reader) = orchestrated(&root, false);
    app.answer(read(
        crate::orchestrator::ORCHESTRATOR_SESSION,
        1,
        Some(LONG),
    ));
    assert!(take_keys(&mut app, vec![(Key::Enter, Instant::now())]).is_some());
    let started = Instant::now();
    for _ in 0..30 {
        assert_eq!(app.compose(Key::Newline, started), Some(()));
    }
    let shown = drawn(&mut app, 120, 20);
    let panel = app.panel_area().expect("SETUP: a side panel");
    let column = shown.lines().fold(String::new(), |mut column, row| {
        column.extend(row.chars().skip(usize::from(panel.x) + 1));
        column.push('\n');
        column
    });
    assert!(joined(&column).contains(LONG), "{shown}");
    assert!(
        column.contains("lines above"),
        "SETUP: a full draft:\n{shown}"
    );
}

#[test]
fn a_side_panel_and_the_main_column_on_one_orchestrator_draw_one_line() {
    let root = Root::new("steer-side");
    let (mut app, _reader) = orchestrated(&root, false);
    select_orchestrator(&mut app);
    app.focus_column(true);
    app.answer(read(
        crate::orchestrator::ORCHESTRATOR_SESSION,
        1,
        Some(LINE),
    ));
    let shown = drawn(&mut app, 200, 45);
    assert_eq!(shown.matches(LINE).count(), 1, "{shown}");
}

#[test]
fn a_panel_hidden_behind_the_zoomed_main_column_leaves_it_the_line() {
    let root = Root::new("steer-zoom");
    let (mut app, _reader) = orchestrated(&root, false);
    select_orchestrator(&mut app);
    assert!(app.flip_zoom(), "SETUP: zoom the main column");
    app.answer(read(
        crate::orchestrator::ORCHESTRATOR_SESSION,
        1,
        Some(LINE),
    ));
    let shown = drawn(&mut app, 200, 45);
    assert!(app.panel_area().is_none(), "SETUP: the panel is covered");
    assert_eq!(shown.matches(LINE).count(), 1, "{shown}");
}

#[test]
fn the_panel_alone_draws_its_seats_line_beside_another_session() {
    let root = Root::new("steer-panel");
    let (mut app, _reader) = orchestrated(&root, false);
    app.answer(read(
        crate::orchestrator::ORCHESTRATOR_SESSION,
        1,
        Some(LINE),
    ));
    app.answer(read("api", 2, None));
    assert_eq!(app.model.selected(), Some("api"), "SETUP: home selected");
    let shown = drawn(&mut app, 200, 45);
    assert_eq!(shown.matches(LINE).count(), 1, "{shown}");
}

#[test]
fn a_side_panel_leaves_the_main_column_another_sessions_line() {
    let root = Root::new("steer-both");
    let (mut app, _reader) = orchestrated(&root, false);
    let other = "codex busy steer is off: y; messages wait until the turn ends";
    app.answer(read(
        crate::orchestrator::ORCHESTRATOR_SESSION,
        1,
        Some(LINE),
    ));
    app.answer(read("api", 2, Some(other)));
    let shown = drawn(&mut app, 200, 45);
    assert_eq!(shown.matches(LINE).count(), 1, "{shown}");
    assert_eq!(shown.matches(other).count(), 1, "{shown}");
}
