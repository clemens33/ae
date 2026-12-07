//! The implementation's own cases for the sidebar's orchestrator entry, beside
//! the frozen acceptance in `apporch_spec`.

use super::orchhead_spec::{HEIGHT, Mix, WIDE, bytes, paint, rig, row_text};
use super::*;

/// An open side panel that holds the keys, the cursor on the entry.
fn on_the_entry(tag: &str) -> (Root, App) {
    let (root, mut app) = rig(tag, Mix::Exact);
    let _ = paint(&mut app, WIDE, HEIGHT);
    assert!(app.panel_area().is_some() && app.panel_focused());
    bytes(&mut app, b"1k");
    assert!(
        app.orch.on_entry,
        "k on the first session reaches the entry"
    );
    let _ = paint(&mut app, WIDE, HEIGHT);
    (root, app)
}

fn press(app: &mut App, key: Key) -> bool {
    take_keys(app, vec![(key, Instant::now())]).expect("the app stays")
}

#[test]
fn the_first_esc_on_the_entry_only_leaves_it_while_the_panel_holds_the_keys() {
    let (_root, mut app) = on_the_entry("apporch-esc");
    assert!(press(&mut app, Key::Escape), "the left entry is redrawn");
    assert!(!app.orch.on_entry);
    let _ = paint(&mut app, WIDE, HEIGHT);
    assert!(app.panel_area().is_some(), "the first Esc leaves the panel");
    press(&mut app, Key::Escape);
    let _ = paint(&mut app, WIDE, HEIGHT);
    assert!(app.panel_area().is_none(), "the next Esc hides it");
}

#[test]
fn a_key_for_the_panels_chat_that_leaves_the_entry_still_owes_a_redraw() {
    let (_root, mut app) = on_the_entry("apporch-panel-key");
    assert!(press(&mut app, Key::Right), "the left entry is redrawn");
    assert!(!app.orch.on_entry);
    assert!(!press(&mut app, Key::Right), "nothing left to redraw");
}

#[test]
fn a_key_that_is_no_step_leaves_the_entry_and_owes_one_redraw() {
    let (_root, mut app) = on_the_entry("apporch-leave");
    // The panel is closed, so the key has nothing else to do.
    bytes(&mut app, b"O1k");
    assert!(app.orch.on_entry && app.orch.panel.is_none());
    assert!(press(&mut app, Key::Right), "the left entry is redrawn");
    assert!(!app.orch.on_entry);
    assert!(!press(&mut app, Key::Right), "nothing left to redraw");
}

/// A closed panel, the cursor on the entry.
fn closed_on_the_entry(tag: &str) -> (Root, App) {
    let (root, mut app) = rig(tag, Mix::Exact);
    bytes(&mut app, b"O");
    let _ = paint(&mut app, WIDE, HEIGHT);
    bytes(&mut app, b"1k");
    assert!(app.orch.panel.is_none() && app.orch.on_entry);
    let _ = paint(&mut app, WIDE, HEIGHT);
    (root, app)
}

fn typed(app: &mut App, byte: u8) -> bool {
    press(app, Key::Text(vec![byte]))
}

#[test]
fn j_on_the_entry_goes_to_the_first_session_and_no_further() {
    let (_root, mut app) = closed_on_the_entry("apporch-j");
    let first = app.model.selected().map(str::to_owned);
    typed(&mut app, b'j');
    assert!(!app.orch.on_entry);
    assert_eq!(app.model.selected().map(str::to_owned), first);
    typed(&mut app, b'j');
    assert_ne!(app.model.selected().map(str::to_owned), first);
}

#[test]
fn up_on_the_entry_stays_there_when_the_selected_row_has_moved_down() {
    let (_root, mut app) = closed_on_the_entry("apporch-stay");
    // As a later read that sorts a session above the selected one leaves it.
    let first = app.model.selected().map(str::to_owned);
    let _ = app.model.select_at(&app.fleet, 1);
    let selected = app.model.selected().map(str::to_owned);
    assert_ne!(selected, first);
    typed(&mut app, b'k');
    assert!(app.orch.on_entry);
    assert_eq!(app.model.selected().map(str::to_owned), selected);
    // `Down` from the entry goes to the first row, wherever the cursor was.
    typed(&mut app, b'j');
    assert!(!app.orch.on_entry);
    assert_eq!(app.model.selected().map(str::to_owned), first);
}

#[test]
fn a_letter_with_nothing_else_to_do_leaves_the_entry_and_owes_one_redraw() {
    let (_root, mut app) = closed_on_the_entry("apporch-letter");
    assert!(typed(&mut app, b'u'), "the left entry is redrawn");
    assert!(!app.orch.on_entry);
    assert!(!typed(&mut app, b'u'), "nothing left to redraw");
}

#[test]
fn the_web_key_over_an_open_panel_owes_a_redraw() {
    let (_root, mut app) = rig("apporch-w", Mix::Exact);
    let _ = paint(&mut app, WIDE, HEIGHT);
    assert!(app.orch.panel.is_some());
    assert!(typed(&mut app, b'W'));
}

fn mouse(app: &mut App, kind: MouseKind) -> bool {
    // A blank cell of the sidebar, below the rows.
    let (column, row) = (5, HEIGHT - 6);
    press(app, Key::Mouse(Mouse { kind, column, row }))
}

#[test]
fn only_a_press_leaves_the_entry_and_it_owes_a_redraw() {
    let (_root, mut app) = closed_on_the_entry("apporch-mouse");
    mouse(&mut app, MouseKind::Release);
    assert!(app.orch.on_entry, "a release is no press");
    for kind in [MouseKind::Click, MouseKind::Menu] {
        assert!(mouse(&mut app, kind), "the left entry is redrawn");
        assert!(!app.orch.on_entry);
        assert!(!mouse(&mut app, kind), "nothing left to redraw");
        mouse(&mut app, MouseKind::Release);
        bytes(&mut app, b"1k");
        assert!(app.orch.on_entry);
        let _ = paint(&mut app, WIDE, HEIGHT);
    }
}

#[test]
fn the_web_control_stands_down_to_where_only_the_title_precedes_it() {
    let (_root, mut app) = rig("apporch-head", Mix::Exact);
    let mut narrowest = String::new();
    for width in (40..80).rev() {
        let head = row_text(&paint(&mut app, width, HEIGHT), 0);
        if !head.contains("ae web") {
            break;
        }
        narrowest = head;
    }
    assert!(narrowest.contains("orchestrator  ae web"), "{narrowest:?}");
}

#[test]
fn the_entry_takes_the_fullest_words_that_fit_before_its_margin() {
    let (_root, mut app) = rig("apporch-fit", Mix::Quiet);
    bytes(&mut app, b"O");
    app.answer(Answer::Orchestrator(loader::Proof::Absent));
    let full = "orchestrator stopped; O starts it";
    let short = "orchestrator  O starts it";
    for rule in 31..=48 {
        app.model.resize(Edge::Sidebar, rule);
        let cells = paint(&mut app, WIDE, HEIGHT);
        let drawn: String = (0..rule).map(|x| cells[(x, 0)].symbol()).collect();
        // The glyph at cell 2, the words from cell 4, two cells of margin.
        let fits = usize::from(rule) >= 4 + full.len() + 2;
        let words = if fits { full } else { short };
        assert_eq!(
            drawn.trim_end(),
            format!("  \u{25c6} {words}"),
            "rule {rule}"
        );
    }
}
