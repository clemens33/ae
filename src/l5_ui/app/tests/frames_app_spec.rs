//! Frozen phase F acceptance (plan-r3.md §3 F, invariant I1), through the
//! App: the frames a press is resolved against, in the main column and the
//! panel. A child of `app::tests`, driven by hand without tmux.
//!
//! The oracle is the requirement, never the code: a key or click acts on the
//! row its frame showed, and a click whose frame is gone is not taken, and the
//! hint row says so (docs/app.md:196-200, 502-506). Only a press is refused;
//! a wheel acts on the frame on screen. The frames are kept until no held key,
//! no unfinished escape sequence and no queued ask can refer to them, and
//! never more than eight (the earlier bound pins: `tests.rs`
//! `the_frames_kept_for_an_unfinished_click_are_bounded`, `o7app_units.rs`
//! `a_delayed_panel_press_acts_within_the_frame_bound_and_not_beyond`).
//! These cases name only what exists before and after phase F: `frame`,
//! `layout_at`, `forget`, `take_keys` and the hint row.

use super::o7app_units::{at, border_of, cell_of, opened};
use super::*;

const GONE: &str = "click not taken: its frame is gone";

fn refused(app: &App) -> bool {
    (app.flash.as_ref()).is_some_and(|(line, _)| line == GONE)
}

fn press(app: &mut App, kind: MouseKind, (column, row): (u16, u16), origin: Instant) {
    let mouse = Mouse { kind, column, row };
    assert!(take_keys(app, vec![(Key::Mouse(mouse), origin)]).is_some());
}

/// The cell where the current frame drew `name`'s sidebar row.
fn row_of(app: &App, name: &str) -> (u16, u16) {
    let mut cells = (0..45).flat_map(|row| (0..160).map(move |column| (column, row)));
    cells
        .find(|&(column, row)| {
            let mouse = Mouse {
                kind: MouseKind::Click,
                column,
                row,
            };
            matches!(app.layout.hit(mouse), Some(draw::Hit::Session(drawn)) if drawn == name)
        })
        .expect("the row is on screen")
}

#[test]
fn a_delayed_press_acts_on_the_row_its_own_frame_showed() {
    for late in [false, true] {
        let mut app = app(None);
        two(&mut app);
        let _ = framed(&mut app);
        assert_eq!(
            app.model.selected(),
            Some("web"),
            "control: web starts selected"
        );
        let cell = row_of(&app, "ops");
        let made = Instant::now();
        app.fleet.rows.reverse();
        let _ = framed(&mut app);
        assert_eq!(row_of(&app, "web"), cell, "control: web is drawn there now");
        assert_eq!(
            app.model.selected(),
            Some("web"),
            "control: the selection stays"
        );
        let origin = if late { Instant::now() } else { made };
        press(&mut app, MouseKind::Click, cell, origin);
        let want = if late { "web" } else { "ops" };
        assert_eq!(app.model.selected(), Some(want), "late {late}");
        assert!(!refused(&app), "late {late}");
    }
}

#[test]
fn a_wheel_acts_on_the_current_frame_while_a_press_on_a_dropped_frame_is_not_taken() {
    let bound = super::super::HISTORY;
    for (frames, kind, gone) in [
        (bound, MouseKind::Click, false),
        (bound + 1, MouseKind::Click, true),
        (bound + 1, MouseKind::WheelDown, false),
    ] {
        let mut app = app(None);
        two(&mut app);
        let _ = framed(&mut app);
        let cell = row_of(&app, "ops");
        let origin = Instant::now();
        for _ in 0..frames {
            let _ = framed(&mut app);
        }
        press(&mut app, kind, cell, origin);
        assert_eq!(refused(&app), gone, "{kind:?} {frames} frames back");
        if kind == MouseKind::Click {
            let want = if gone { "web" } else { "ops" };
            assert_eq!(app.model.selected(), Some(want), "{frames} frames back");
        }
    }
}

/// A wheel made on a frame still kept acts on the frame on screen now: the
/// zoom put the chat under a cell the sidebar held when the wheel was made,
/// and the chat scrolls exactly as far as a wheel made now scrolls it.
#[test]
fn a_wheel_made_on_a_kept_frame_scrolls_what_the_current_frame_shows() {
    let mut deltas = Vec::new();
    for late in [false, true] {
        let bodies: Vec<String> = (0..60).map(|turn| format!("turn {turn}")).collect();
        let mut app = turned(&bodies.iter().map(String::as_str).collect::<Vec<_>>());
        let _ = framed(&mut app);
        let made = Instant::now();
        assert!(take_keys(&mut app, vec![(Key::Text(b"X".to_vec()), made)]).is_some());
        let _ = framed(&mut app);
        assert!(app.model.zoom(), "control: the main column zoomed");
        let (column, row) = (10, 20);
        let wheel = Mouse {
            kind: MouseKind::WheelUp,
            column,
            row,
        };
        assert!(
            !app.layout_at(made).in_chat(wheel) && app.layout.in_chat(wheel),
            "control: the sidebar held the cell, the chat holds it now"
        );
        let before = app.model.scroll_rows(app.layout.page_rows);
        let origin = if late { Instant::now() } else { made };
        press(&mut app, MouseKind::WheelUp, (column, row), origin);
        let _ = framed(&mut app);
        assert!(!refused(&app), "late {late}");
        deltas.push(app.model.scroll_rows(app.layout.page_rows) - before);
    }
    assert!(deltas[1] > 0, "control: a wheel made now scrolls the chat");
    assert_eq!(deltas[0], deltas[1], "the kept frame's wheel scrolls alike");
}

#[test]
fn a_press_on_a_panel_reopened_since_is_not_taken() {
    for reopened in [false, true] {
        let mut app = app(None);
        two(&mut app);
        opened(&mut app, false);
        let buf = at(160, 45, &mut app);
        let x = cell_of(&buf, "F full", 0, border_of(&buf)).expect("the mode label");
        let origin = Instant::now();
        if reopened {
            app.close_panel();
            opened(&mut app, false);
        }
        let _ = at(160, 45, &mut app);
        press(&mut app, MouseKind::Click, (x, 0), origin);
        let full = app.orch.panel.as_ref().is_some_and(|panel| panel.full);
        assert_eq!(full, !reopened, "reopened {reopened}");
        assert_eq!(refused(&app), reopened, "reopened {reopened}");
    }
}

/// `layout_at` for each of the three origins: `Some(i)` names the kept layout
/// (the same `i` for the same layout), `None` the current one.
fn resolved(app: &App, origins: &[Instant; 3]) -> [Option<usize>; 3] {
    let current = std::ptr::from_ref(&app.layout);
    let mut seen: Vec<*const draw::Layout> = Vec::new();
    origins.map(|origin| {
        let layout = std::ptr::from_ref(app.layout_at(origin));
        (layout != current).then(|| {
            (seen.iter().position(|kept| *kept == layout)).unwrap_or_else(|| {
                seen.push(layout);
                seen.len() - 1
            })
        })
    })
}

/// Three frames after the first, each drawn after its origin.
fn three(asked: bool) -> (App, [Instant; 3]) {
    let mut app = app(None);
    two(&mut app);
    let _ = framed(&mut app);
    let mut origins = [Instant::now(); 3];
    for origin in &mut origins {
        *origin = Instant::now();
        let _ = framed(&mut app);
    }
    if asked {
        app.queued.push(super::super::Queued {
            key: ("web".to_owned(), ID.to_owned()),
            entry: 0,
            raw: b"hi".to_vec(),
            provenance: crate::console::queue::Provenance::default(),
            seat: "lead".to_owned(),
            body: "hi".to_owned(),
            about: "web".to_owned(),
            note: None,
            redirect: None,
        });
    }
    (app, origins)
}

#[test]
fn forget_keeps_the_frames_from_the_decoder_start_or_the_oldest_held_key_and_all_while_an_ask_waits()
 {
    let all = [Some(0), Some(1), Some(2)];
    let held = |app: &mut App, at: Instant| app.deferred.push((Key::Text(b"j".to_vec()), at));

    let (app, origins) = three(false);
    assert_eq!(
        resolved(&app, &origins),
        all,
        "control: three distinct kept frames"
    );

    let (mut app, origins) = three(false);
    app.forget(None);
    assert_eq!(
        resolved(&app, &origins),
        [None; 3],
        "no held key, no decoder, no ask"
    );

    let (mut app, origins) = three(false);
    app.forget(Some(origins[1]));
    let from_second = [Some(0), Some(0), Some(1)];
    assert_eq!(
        resolved(&app, &origins),
        from_second,
        "a decoder started at the second"
    );

    let (mut app, origins) = three(false);
    held(&mut app, origins[1]);
    app.forget(None);
    assert_eq!(
        resolved(&app, &origins),
        from_second,
        "a key held from the second"
    );

    let (mut app, origins) = three(false);
    held(&mut app, origins[2]);
    app.forget(Some(origins[1]));
    assert_eq!(
        resolved(&app, &origins),
        from_second,
        "a decoder older than the held key"
    );

    let (mut app, origins) = three(false);
    held(&mut app, origins[1]);
    app.forget(Some(origins[2]));
    assert_eq!(
        resolved(&app, &origins),
        from_second,
        "a held key older than the decoder"
    );

    let (mut app, origins) = three(false);
    held(&mut app, origins[1]);
    held(&mut app, origins[2]);
    app.forget(None);
    assert_eq!(
        resolved(&app, &origins),
        from_second,
        "the oldest of two held keys"
    );

    let (mut app, origins) = three(true);
    app.forget(None);
    assert_eq!(resolved(&app, &origins), all, "an ask waits");
    app.forget(Some(origins[2]));
    assert_eq!(resolved(&app, &origins), all, "an ask waits, a decoder too");
}
