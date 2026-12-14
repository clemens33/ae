//! The implementation's own cases for the sidebar's orchestrator entry, beside
//! the frozen acceptance in `apporch_spec`.

use super::o7app_units::rule_of;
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
    let full = "ae orchestrator stopped; O starts it";
    let short = "ae orchestrator  O starts it";
    let label = "ae orchestrator";
    for rule in 31..=48 {
        app.model.resize(Edge::Sidebar, rule);
        let cells = paint(&mut app, WIDE, HEIGHT);
        let drawn: String = (0..rule).map(|x| cells[(x, 0)].symbol()).collect();
        // The glyph at cell 2, the words from cell 4, two cells of margin.
        let fits = |words: &str| usize::from(rule) >= 4 + words.len() + 2;
        let words = [full, short].into_iter().find(|words| fits(words));
        let words = words.unwrap_or(label);
        assert_eq!(
            drawn.trim_end(),
            format!("  \u{25c6} {words}"),
            "rule {rule}"
        );
    }
}

// -----------------------------------------------------------------------
// The gap under the entry: the entry on row 0, one blank row, the summary on
// row 2 and the first session on row 3. Oracles: the owner's words ("some gap
// between ae orchestrator and the ae sessions") and the lead's rulings, and
// the drawn frame, never the geometry's own constants.
// -----------------------------------------------------------------------

/// A closed panel and the frame at `width` x `height`, the look read with
/// icons on.
fn closed_frame(tag: &str, width: u16, height: u16) -> (Root, App, Buffer) {
    let (root, mut app) = rig(tag, Mix::Exact);
    app.answer(Answer::Look {
        name: "api".to_owned(),
        look: Some(crate::theme::Look::read("on", "darcula", "on", "off")),
        zone: None,
    });
    bytes(&mut app, b"O");
    let cells = paint(&mut app, width, height);
    assert!(app.orch.panel.is_none());
    (root, app, cells)
}

/// The sidebar's cells of row `y`, up to its rule at column `rule`.
fn side(cells: &Buffer, rule: u16, y: u16) -> String {
    (0..rule).map(|x| cells[(x, y)].symbol()).collect()
}

fn click(row: u16) -> Mouse {
    Mouse {
        kind: MouseKind::Click,
        column: 5,
        row,
    }
}

/// The sessions the frame drew, first row first.
fn drawn(app: &App) -> Vec<String> {
    (app.layout.sessions()).map(str::to_owned).collect()
}

#[test]
fn the_entry_stands_over_one_blank_row_the_summary_and_the_first_session() {
    for (width, height) in [(WIDE, HEIGHT), (90, 20)] {
        let (_root, app, cells) = closed_frame("apporch-gap", width, height);
        let rule = rule_of(&cells);
        let at = |y| side(&cells, rule, y);
        let here = format!("{width}x{height}");
        assert!(
            at(0).starts_with("  \u{25c6} ae orchestrator"),
            "{here}: {:?}",
            at(0)
        );
        assert!(at(1).chars().all(|cell| cell == ' '), "{here}: {:?}", at(1));
        assert!(at(2).contains("3+?"), "{here}: the summary: {:?}", at(2));
        let first = drawn(&app).remove(0);
        assert!(at(3).contains(&first), "{here}: {:?}", at(3));
        assert_eq!(app.layout.card_at(&first).map(|card| card.y), Some(3));
    }
}

#[test]
fn every_row_of_the_head_hits_what_it_shows_and_the_blank_row_hits_nothing() {
    let (_root, app, cells) = closed_frame("apporch-hit", WIDE, HEIGHT);
    let rule = rule_of(&cells);
    let hit = |row| app.layout.hit(click(row));
    assert!(matches!(hit(0), Some(draw::Hit::Orchestrator)));
    assert!(hit(1).is_none(), "the blank row is no target");
    assert!(hit(2).is_none(), "the summary is no target");
    let sessions = drawn(&app);
    assert!(matches!(hit(3), Some(draw::Hit::Session(ref name)) if *name == sessions[0]));
    for name in &sessions {
        let y = app.layout.card_at(name).expect("a drawn card").y;
        assert!(side(&cells, rule, y).contains(name.as_str()), "{y}");
        assert!(matches!(hit(y), Some(draw::Hit::Session(ref at)) if at == name));
    }
    let toggle = (0..HEIGHT).find(|&y| side(&cells, rule, y).contains("Stopped ("));
    let toggle = toggle.expect("the stopped group's line");
    assert!(matches!(hit(toggle), Some(draw::Hit::Stopped)));
}

/// A missing-profile start refusal already says "ae orchestrator:": the entry
/// shows it once, never "ae ae orchestrator".
#[test]
fn a_refusal_that_names_the_label_shows_it_once() {
    let (_root, mut app, _cells) = closed_frame("apporch-twice", WIDE, HEIGHT);
    app.answer(Answer::Orchestrator(loader::Proof::Absent));
    bytes(&mut app, b"O");
    // The real refusal does not fit the entry's row: the label stands alone.
    let long = "ae orchestrator: no profile for the seat — add \"orchestrator = <profile>\"";
    app.seated(1, loader::Said::Waiting(Some(long.to_owned())));
    let cells = paint(&mut app, WIDE, HEIGHT);
    let entry = side(&cells, rule_of(&cells), 0);
    assert!(entry.trim_end().ends_with("ae orchestrator"), "{entry:?}");
    assert!(!entry.contains("ae ae"), "{entry:?}");
    // A refusal that fits shows its words, the label once.
    let why = "ae orchestrator: no profile";
    app.seated(1, loader::Said::Waiting(Some(why.to_owned())));
    let cells = paint(&mut app, WIDE, HEIGHT);
    let entry = side(&cells, rule_of(&cells), 0);
    assert!(entry.contains(why), "{entry:?}");
    assert!(!entry.contains("ae ae"), "{entry:?}");
}

/// The panel opened while no orchestrator runs waits for the seat and says so:
/// the entry says it with the label, wherever the session's name stands.
#[test]
fn an_awaiting_panels_entry_wears_the_label() {
    let (_root, mut app, _cells) = closed_frame("apporch-await", WIDE, HEIGHT);
    app.answer(Answer::Orchestrator(loader::Proof::Absent));
    bytes(&mut app, b"O");
    assert!(app.orch.panel.is_some());
    let cells = paint(&mut app, WIDE, HEIGHT);
    let rule = rule_of(&cells);
    let entry = side(&cells, rule, 0);
    assert!(entry.contains("ae orchestrator"), "{entry:?}");
    assert_eq!(
        entry.matches("orchestrator").count(),
        entry.matches("ae orchestrator").count(),
        "no bare name beside the label: {entry:?}"
    );
}

#[test]
fn a_press_on_the_blank_row_or_the_summary_changes_nothing_and_a_session_row_selects() {
    let (_root, mut app, _cells) = closed_frame("apporch-press", WIDE, HEIGHT);
    let sessions = drawn(&app);
    let state = |app: &App| {
        (
            app.model.selected().map(str::to_owned),
            app.orch.panel.is_some(),
        )
    };
    let before = state(&app);
    for row in [1, 2] {
        press(&mut app, Key::Mouse(click(row)));
        press(
            &mut app,
            Key::Mouse(Mouse {
                kind: MouseKind::Release,
                ..click(row)
            }),
        );
        assert_eq!(state(&app), before, "row {row}");
    }
    press(&mut app, Key::Mouse(click(4)));
    assert_eq!(app.model.selected(), Some(sessions[1].as_str()), "row 4");
    press(&mut app, Key::Mouse(click(3)));
    assert_eq!(app.model.selected(), Some(sessions[0].as_str()), "row 3");
    press(&mut app, Key::Mouse(click(0)));
    assert!(app.orch.panel.is_some(), "row 0 opens the panel");
}

#[test]
fn the_lift_stands_on_the_row_the_cursor_is_on() {
    let (_root, mut app) = closed_on_the_entry("apporch-lift");
    app.answer(Answer::Look {
        name: "api".to_owned(),
        look: Some(crate::theme::Look::read("on", "darcula", "on", "off")),
        zone: None,
    });
    // The ground of rows 0..=3 at one cell inside the lift.
    let grounds = |app: &mut App| {
        let cells = paint(app, WIDE, HEIGHT);
        (0..=3).map(|y| cells[(5, y)].bg).collect::<Vec<_>>()
    };
    let on_entry = grounds(&mut app);
    assert_ne!(on_entry[0], on_entry[1], "the entry is lifted");
    assert_eq!((on_entry[1], on_entry[2]), (on_entry[2], on_entry[3]));
    typed(&mut app, b'j');
    assert!(!app.orch.on_entry);
    let on_first = grounds(&mut app);
    assert_ne!(on_first[3], on_first[2], "the first session is lifted");
    assert_eq!((on_first[0], on_first[1]), (on_first[1], on_first[2]));
}

/// A press on the list's rule and a drag of `by` rows moves the rule by those
/// rows: the drag reads the list from the row it is drawn on.
#[test]
fn a_dragged_list_rule_follows_the_pointer_under_the_entry() {
    let rule_row = |cells: &Buffer| (0..cells.area.height).find(|&y| cells[(0, y)].symbol() == "─");
    for by in [3_i32, -1, -2] {
        let (_root, mut app, cells) = closed_frame("apporch-drag", WIDE, HEIGHT);
        let from = rule_row(&cells).expect("the list rule");
        let to = u16::try_from(i32::from(from) + by).expect("a row");
        for (kind, row) in [
            (MouseKind::Click, from),
            (MouseKind::Drag, to),
            (MouseKind::Release, to),
        ] {
            press(
                &mut app,
                Key::Mouse(Mouse {
                    kind,
                    column: 5,
                    row,
                }),
            );
        }
        let moved = rule_row(&paint(&mut app, WIDE, HEIGHT));
        assert_eq!(moved, Some(to), "dragged {by} rows from {from}");
    }
}
