//! Acceptance for the app's dedicated orchestrator entry and web control.
//! Oracles: the owner request and rulings in brief-apporch.md. The fixtures
//! supply fleet facts; input decoding and the drawn frame are the app's own.

#![allow(
    clippy::disallowed_methods,
    reason = "this spec proves its scratch root remains without a web directory"
)]

use super::orchhead_spec::{HEIGHT, Mix, ORCH, WIDE, bytes, paint};
use super::*;

/// The fixture's sidebar extends past column 39 at this frame width.
fn sidebar(cells: &Buffer, y: u16) -> String {
    (0..40).map(|x| cells[(x, y)].symbol()).collect()
}

fn entry_row(cells: &Buffer) -> u16 {
    (0..cells.area.height)
        .find(|&y| {
            sidebar(cells, y)
                .split_whitespace()
                .any(|word| word == ORCH)
        })
        .unwrap_or_else(|| panic!("no orchestrator entry in the sidebar:\n{}", text(cells)))
}

fn put_look(app: &mut App, icons: &str) {
    app.answer(Answer::Look {
        name: "api".to_owned(),
        look: Some(crate::theme::Look::read(icons, "darcula", "on", "off")),
        zone: None,
    });
}

fn click_at(app: &mut App, column: u16, row: u16) {
    for kind in [MouseKind::Click, MouseKind::Release] {
        let mouse = Key::Mouse(Mouse { kind, column, row });
        assert!(take_keys(app, vec![(mouse, Instant::now())]).is_some());
    }
}

fn shown(app: &App) -> bool {
    app.panel_area().is_some()
}

#[test]
fn the_sidebar_begins_with_one_diamond_entry_above_the_fleet_counts() {
    let (_root, mut app) = orchhead_spec::rig("apporch-first", Mix::Exact);
    bytes(&mut app, b"O");
    put_look(&mut app, "on");
    let cells = paint(&mut app, WIDE, HEIGHT);
    assert_eq!(entry_row(&cells), 0);
    assert!(sidebar(&cells, 0).contains('◆'));
    let counts = sidebar(&cells, 1);
    // The local api roster contributes three seats and one working seat.
    // The other ordinary sessions make these lower bounds. Three ordinary
    // sessions need the owner. The orchestrator contributes to none of these.
    for count in ["Agt 3+?", "Wrk 1+?", "Need 3"] {
        assert!(counts.contains(count), "expected {count:?} in {counts:?}");
    }
    assert_eq!(
        (0..cells.area.height)
            .filter(|&y| sidebar(&cells, y)
                .split_whitespace()
                .any(|word| word == ORCH))
            .count(),
        1,
        "the dedicated entry is the only sidebar occurrence"
    );
    bytes(&mut app, b"z");
    let cells = paint(&mut app, WIDE, HEIGHT);
    assert!(
        (1..cells.area.height).any(|y| sidebar(&cells, y).contains("Stopped (1)")),
        "only the ordinary stopped session belongs to the group"
    );
    assert!(
        (1..cells.area.height).any(|y| sidebar(&cells, y).contains("old")),
        "the ordinary stopped session can still be shown"
    );
    assert!(
        (1..cells.area.height).all(|y| !sidebar(&cells, y).contains(ORCH)),
        "opening the group must not introduce another orchestrator row"
    );
}

#[test]
fn the_entry_uses_the_ascii_fallback_and_its_own_needs_you_mark() {
    let (_root, mut app) = orchhead_spec::rig("apporch-mark", Mix::Quiet);
    bytes(&mut app, b"O");
    for (icons, symbol, need) in [("on", "◆", "⚠"), ("off", "O", "!")] {
        put_look(&mut app, icons);
        let held = app.needs.get(ORCH).cloned().expect("orchestrator need");
        let cells = paint(&mut app, WIDE, HEIGHT);
        let line = sidebar(&cells, entry_row(&cells));
        assert!(
            line.split_whitespace().any(|word| word == symbol),
            "{line:?}"
        );
        assert!(line.contains(need), "{line:?}");
        app.needs.remove(ORCH);
        let cells = paint(&mut app, WIDE, HEIGHT);
        let line = sidebar(&cells, entry_row(&cells));
        assert!(
            !line.contains(need),
            "the ordinary api need must not mark the entry"
        );
        app.needs.insert(ORCH.to_owned(), held);
    }
}

#[test]
fn the_entry_click_and_the_original_controls_open_and_hide_the_same_panel() {
    let (_root, mut app) = orchhead_spec::rig("apporch-click", Mix::Quiet);
    put_look(&mut app, "on");
    bytes(&mut app, b"O");
    assert!(!shown(&app));
    for open in [true, false] {
        let cells = paint(&mut app, WIDE, HEIGHT);
        let y = entry_row(&cells);
        let line = sidebar(&cells, y);
        let x = line.find(ORCH).expect("entry label");
        let x = u16::try_from(line[..x].chars().count()).expect("short sidebar");
        click_at(&mut app, x, y);
        assert_eq!(shown(&app), open);
        assert_eq!(app.model.selected(), Some("api"));
    }
    let cells = paint(&mut app, WIDE, HEIGHT);
    let footer = cells.area.height - 1;
    let x = (0..cells.area.width)
        .find(|&x| cells[(x, footer)].symbol() == "◆")
        .expect("hint button");
    click_at(&mut app, x, footer);
    assert!(shown(&app), "the hint button opens the same panel");
    bytes(&mut app, b"O");
    assert!(!shown(&app), "O still hides it");
}

#[test]
fn arrows_and_vim_keys_reach_the_entry_without_adding_a_numbered_session() {
    let (_root, mut app) = orchhead_spec::rig("apporch-nav", Mix::Exact);
    bytes(&mut app, b"O");
    let _ = paint(&mut app, WIDE, HEIGHT);
    bytes(&mut app, b"2");
    let second = app.model.selected().expect("second session").to_owned();
    assert_ne!(second, "api");
    assert_ne!(second, ORCH);
    bytes(&mut app, b"k");
    assert_eq!(app.model.selected(), Some("api"));
    bytes(&mut app, b"j");
    assert_eq!(app.model.selected(), Some(second.as_str()));
    bytes(&mut app, b"\x1b[A");
    assert_eq!(app.model.selected(), Some("api"));

    let before = paint(&mut app, WIDE, HEIGHT);
    bytes(&mut app, b"\x1b[A");
    let after = paint(&mut app, WIDE, HEIGHT);
    let y = entry_row(&after);
    assert!(
        (0..40).any(|x| before[(x, y)] != after[(x, y)]),
        "the keyboard cursor is visible on the entry"
    );
    bytes(&mut app, b"\r");
    assert!(shown(&app), "Enter on the entry opens the panel");
    assert_eq!(app.model.selected(), Some("api"));
    bytes(&mut app, b"\r");
    assert!(!shown(&app), "Enter on the entry again hides the panel");
    bytes(&mut app, b"\x1b[B");
    assert_eq!(app.model.selected(), Some("api"));
    bytes(&mut app, b"j");
    assert_eq!(app.model.selected(), Some(second.as_str()));

    bytes(&mut app, b"1k");
    assert!(take_keys(&mut app, vec![(Key::Escape, Instant::now())]).is_some());
    bytes(&mut app, b"\x1b[B");
    assert_eq!(
        app.model.selected(),
        Some(second.as_str()),
        "Esc left the entry"
    );
    bytes(&mut app, b"1k2");
    assert_eq!(
        app.model.selected(),
        Some(second.as_str()),
        "a digit left the entry"
    );
    bytes(&mut app, b"j");
    let third = app.model.selected().expect("third session").to_owned();
    assert_ne!(
        third, "api",
        "a displaced cursor must not return to the first row"
    );
    assert_ne!(third, second, "Down after a digit reaches the third row");

    bytes(&mut app, b"1k");
    let _ = paint(&mut app, WIDE, HEIGHT);
    click_at(&mut app, 10, 2);
    bytes(&mut app, b"j");
    assert_eq!(
        app.model.selected(),
        Some(second.as_str()),
        "clicking the first ordinary session also leaves the entry"
    );
}

#[test]
fn bang_keeps_the_orchestrator_and_ordinary_needy_session_in_one_ring() {
    let (_root, mut app) = orchhead_spec::rig("apporch-ring", Mix::Quiet);
    bytes(&mut app, b"O");
    let _ = paint(&mut app, WIDE, HEIGHT);
    assert_eq!(app.model.selected(), Some("api"));
    bytes(&mut app, b"k!");
    assert!(shown(&app));
    assert!(
        app.panel_focused(),
        "the orchestrator follows api in the needs ring"
    );
    bytes(&mut app, b"!");
    assert!(
        !app.panel_focused(),
        "the next needy row takes the main column"
    );
    assert_eq!(app.model.selected(), Some("api"));
    bytes(&mut app, b"!");
    assert!(
        app.panel_focused(),
        "the ring wraps back to the orchestrator"
    );
}

#[test]
fn the_absent_entry_names_itself_and_tells_the_owner_how_to_start_it() {
    let root = Root::new("apporch-absent");
    let (mut app, _) = housed(&root);
    app.answer(Answer::Orchestrator(loader::Proof::Absent));
    let wide = paint(&mut app, WIDE, HEIGHT);
    let line = sidebar(&wide, entry_row(&wide));
    assert!(
        line.contains("orchestrator stopped; O starts it"),
        "{line:?}"
    );
    let narrow = paint(&mut app, 120, HEIGHT);
    let line: String = (0..34).map(|x| narrow[(x, 0)].symbol()).collect();
    assert!(
        line.contains(ORCH) && line.contains("O starts it"),
        "{line:?}"
    );
}

#[test]
fn the_absent_entry_opens_the_panel_and_asks_for_the_orchestrator_seat() {
    for keyboard in [false, true] {
        let root = Root::new("ao-absent-open");
        let (mut app, _) = housed(&root);
        app.answer(Answer::Orchestrator(loader::Proof::Absent));
        let (tx, rx) = std::sync::mpsc::channel();
        app.ask = Some(tx);
        let cells = paint(&mut app, WIDE, HEIGHT);
        if keyboard {
            bytes(&mut app, b"k\r");
        } else {
            click_at(&mut app, 10, entry_row(&cells));
        }
        assert!(shown(&app), "the absent entry opens the same panel as O");
        assert_eq!(
            rx.try_iter()
                .filter(|request| matches!(request, loader::Request::Seat(_)))
                .count(),
            1,
            "opening the absent entry asks to start or resume the seat"
        );
    }
}

#[test]
fn keyboard_navigation_does_not_reach_an_entry_without_a_sidebar() {
    for width in [89, WIDE] {
        let (_root, mut app) = orchhead_spec::rig("ao-no-sidebar", Mix::Quiet);
        bytes(&mut app, b"O");
        let _ = paint(&mut app, WIDE, HEIGHT);
        if width == WIDE {
            bytes(&mut app, b"X");
        }
        let _ = paint(&mut app, width, HEIGHT);
        bytes(&mut app, b"k\r");
        assert!(!shown(&app), "an invisible entry cannot take Enter");
    }
}

fn web_asks(rx: &std::sync::mpsc::Receiver<loader::Request>) -> usize {
    rx.try_iter()
        .filter(|request| matches!(request, loader::Request::OpenWeb))
        .count()
}

fn web_control(app: &App, cells: &Buffer) -> (u16, u16) {
    let panel = app.layout.panel.expect("the visible orchestrator panel");
    let header: String = (panel.x..panel.right())
        .map(|x| cells[(x, panel.y)].symbol())
        .collect();
    let at = header.find("ae web").expect("the panel header web control");
    let x = panel.x + u16::try_from(header[..at].chars().count()).expect("header width");
    (x, panel.y)
}

#[test]
fn the_header_click_and_w_each_ask_once_and_w_is_idle_with_the_panel_closed() {
    let (_root, mut app) = orchhead_spec::rig("apporch-web", Mix::Quiet);
    let (tx, rx) = std::sync::mpsc::channel();
    app.ask = Some(tx);
    let cells = paint(&mut app, WIDE, HEIGHT);
    let (x, y) = web_control(&app, &cells);
    click_at(&mut app, x, y);
    assert_eq!(web_asks(&rx), 1, "the visible control has one live hit");
    bytes(&mut app, b"W");
    assert_eq!(web_asks(&rx), 1, "W has the same action");
    bytes(&mut app, b"O");
    let _ = paint(&mut app, WIDE, HEIGHT);
    bytes(&mut app, b"W");
    assert_eq!(web_asks(&rx), 0, "a closed panel owns no shortcut");
}

#[test]
fn a_narrow_unbound_panel_can_open_web_while_the_seat_starts() {
    let root = Root::new("ao-unbound-web");
    let (mut app, _) = housed(&root);
    app.answer(Answer::Orchestrator(loader::Proof::Absent));
    let (tx, rx) = std::sync::mpsc::channel();
    app.ask = Some(tx);
    bytes(&mut app, b"O");
    let cells = paint(&mut app, 120, HEIGHT);
    let (x, y) = web_control(&app, &cells);
    click_at(&mut app, x, y);
    assert_eq!(web_asks(&rx), 1);
    bytes(&mut app, b"W");
    assert_eq!(web_asks(&rx), 1);
}

#[test]
fn typing_w_in_the_composer_keeps_it_as_draft_text() {
    let root = Root::new("ao-draft-w");
    let (mut app, _) = housed(&root);
    app.answer(Answer::Orchestrator(loader::Proof::Absent));
    let (tx, rx) = std::sync::mpsc::channel();
    app.ask = Some(tx);
    bytes(&mut app, b"O");
    let _ = paint(&mut app, WIDE, HEIGHT);
    let _ = writing(&mut app);
    bytes(&mut app, b"W");
    assert_eq!(drafted(&app), "W");
    assert_eq!(web_asks(&rx), 0);
}

#[test]
fn no_web_listener_names_the_start_command_without_opening_or_starting_anything() {
    use crate::web::local_link::{self, Failure};

    let (root, mut app) = orchhead_spec::rig("apporch-web-off", Mix::Quiet);
    let (tx, rx) = std::sync::mpsc::channel();
    app.ask = Some(tx);
    let _ = paint(&mut app, WIDE, HEIGHT);
    bytes(&mut app, b"W");
    let requests = rx.try_iter().collect::<Vec<_>>();
    assert_eq!(
        requests
            .iter()
            .filter(|r| matches!(r, loader::Request::OpenWeb))
            .count(),
        1
    );
    assert!(
        !requests
            .iter()
            .any(|r| matches!(r, loader::Request::Seat(_)))
    );
    let failure = local_link::open_with(&root.0, |_, _, _| panic!("no opener without a listener"))
        .expect_err("a scratch root with no listener");
    assert_eq!(failure, Failure::NotRunning);
    assert!(
        !root.0.join("web").exists(),
        "the request does not start a listener"
    );
    app.answer(Answer::Web {
        line: failure.to_string(),
    });
    let screen = text(&paint(&mut app, WIDE, HEIGHT));
    assert!(screen.contains("ae web is not running"), "{screen}");
    assert!(screen.contains("start it with `ae web`"), "{screen}");
}
