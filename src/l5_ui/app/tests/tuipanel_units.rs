//! The full panel's topic columns past the frozen acceptance: when the
//! chat's cells move under a selection, a frame too small for a topic column
//! never gives it the keys, a press on the chat takes them back, and `D`
//! away from a full panel folds nothing.

#![allow(
    clippy::expect_used,
    reason = "unit cases own their fixture app and frames"
)]

use super::o7app_units::orchestrated;
use super::orchhead_spec::{paint, row_text};
use super::*;
use crate::app::model::Side;
use crate::app::topics::TopicRead;
use crate::orchestrator::ORCHESTRATOR_SESSION as ORCH;
use crate::topic::{Card, Group};
use crate::web::topics::Column;

/// A read of the panel's own seat that lists one moving topic.
fn one_topic() -> TopicRead {
    let mut column = Column {
        groups: (Group::ALL.iter())
            .map(|group| (*group, Vec::new()))
            .collect(),
        ..Column::default()
    };
    if let Some((_, cards)) = (column.groups.iter_mut()).find(|(group, _)| *group == Group::Moving)
    {
        cards.push(Card::bare("release"));
    }
    TopicRead {
        column,
        seat: Some(ID.to_owned()),
    }
}

/// An orchestrator panel over the whole frame that holds the keys, bound to
/// its seat, drawn once in a frame of 160 by 32 before any topic read.
fn bound(tag: &str) -> (Root, App) {
    let root = Root::new(tag);
    let (mut app, _) = orchestrated(&root, true);
    app.answer(view(ORCH, ID, 100, "PANEL_CHAT"));
    app.focus();
    let _ = paint(&mut app, 160, 32);
    (root, app)
}

/// Whether `act` moved the chat's cells: a selection they drew then ends.
fn moves(app: &mut App, act: impl FnOnce(&mut App)) -> bool {
    let before = app.model.epoch();
    act(app);
    app.model.epoch() != before
}

/// An orchestrator panel as [`bound`], with [`one_topic`] read: both topic
/// columns stand in a frame of 160 by 32.
fn listed(tag: &str) -> (Root, App) {
    let (root, mut app) = bound(tag);
    app.answer(Answer::Topics(Box::new(one_topic())));
    let frame = paint(&mut app, 160, 32);
    assert!(
        row_text(&frame, 0).contains("Topics 1"),
        "the fixture stands the list: {}",
        row_text(&frame, 0)
    );
    (root, app)
}

fn press(app: &mut App, key: Key) {
    assert!(take_keys(app, vec![(key, Instant::now())]).is_some());
}

fn click(app: &mut App, (column, row): (u16, u16)) {
    for kind in [MouseKind::Click, MouseKind::Release] {
        let key = Key::Mouse(Mouse { kind, column, row });
        assert!(take_keys(app, vec![(key, Instant::now())]).is_some());
    }
}

#[test]
fn tab_and_enter_reach_no_topic_column_in_a_frame_too_small_for_it() {
    for (width, height) in [(91, 30), (136, 19)] {
        let (_root, mut app) = listed("tpu-small");
        let _ = paint(&mut app, width, height);
        press(&mut app, Key::Tab);
        assert_eq!(app.orch.topics.focus, None, "{width}x{height}");
        press(&mut app, Key::Enter);
        assert!(app.composing(), "Enter is the chat's at {width}x{height}");
    }
}

#[test]
fn a_topic_column_gives_the_keys_back_when_the_frame_shrinks_below_it() {
    let (_root, mut app) = listed("tpu-shrink");
    press(&mut app, Key::Tab);
    assert_eq!(app.orch.topics.focus, Some(Side::List));
    let _ = paint(&mut app, 120, 30);
    assert_eq!(
        app.orch.topics.focus,
        Some(Side::List),
        "one slot still has it"
    );
    let _ = paint(&mut app, 91, 30);
    assert_eq!(app.orch.topics.focus, None);
    let _ = paint(&mut app, 160, 32);
    assert_eq!(
        app.orch.topics.focus, None,
        "a wider frame gives nothing back"
    );
    press(&mut app, Key::Enter);
    assert!(app.composing(), "Enter is the chat's again");
}

#[test]
fn a_press_on_the_chat_takes_the_keys_back_from_a_topic_column() {
    let (_root, mut app) = listed("tpu-chat");
    press(&mut app, Key::Tab);
    press(&mut app, Key::Tab);
    assert_eq!(app.orch.topics.focus, Some(Side::Detail));
    // The chat stands between the list's 32 cells and the detail's 44.
    click(&mut app, (80, 10));
    assert_eq!(app.orch.topics.focus, None);
    assert_eq!(
        app.orch.topics.slot,
        Side::Detail,
        "the slot keeps its side"
    );
}

#[test]
fn d_away_from_a_full_panel_folds_no_topic_column() {
    let (_root, mut app) = listed("tpu-d-side");
    press(&mut app, Key::Text(b"F".to_vec()));
    let _ = paint(&mut app, 160, 32);
    assert!(!app.topics_bound(), "F stands the panel at the side");
    press(&mut app, Key::Text(b"D".to_vec()));
    assert!(!app.orch.topics.folded.detail, "D on a side panel");
    press(&mut app, Key::Text(b"F".to_vec()));
    let _ = paint(&mut app, 160, 32);
    assert!(
        app.topics_bound(),
        "F stands the panel over the whole frame"
    );
    assert!(
        app.stands(Side::Detail),
        "the detail stands as it did before the side panel"
    );
}

/// The row whose list cells, left of the list's rule, show `text`.
fn list_row(frame: &ratatui_core::buffer::Buffer, text: &str) -> u16 {
    (0..frame.area.height)
        .find(|y| {
            let cells: String = row_text(frame, *y).chars().take(31).collect();
            cells.contains(text)
        })
        .expect("the list draws the row")
}

#[test]
fn a_topic_column_that_stops_standing_holds_no_keys_before_the_next_frame() {
    let (_root, mut app) = listed("tpu-foreign");
    press(&mut app, Key::Tab);
    assert_eq!(app.orch.topics.focus, Some(Side::List));
    let foreign = TopicRead {
        seat: Some("another-incarnation".to_owned()),
        ..one_topic()
    };
    app.answer(Answer::Topics(Box::new(foreign)));
    press(&mut app, Key::Enter);
    assert!(
        app.composing(),
        "no column stands for a read of another seat, so Enter is the chat's"
    );
}

#[test]
fn folding_the_other_topic_column_leaves_the_keys_where_they_are() {
    for (tabs, fold, kept) in [(2, b'T', Side::Detail), (1, b'D', Side::List)] {
        let (_root, mut app) = listed("tpu-other-fold");
        for _ in 0..tabs {
            press(&mut app, Key::Tab);
        }
        assert_eq!(app.orch.topics.focus, Some(kept));
        press(&mut app, Key::Text(vec![fold]));
        let _ = paint(&mut app, 160, 32);
        assert_eq!(
            app.orch.topics.focus,
            Some(kept),
            "{} folds the other column",
            char::from(fold)
        );
    }
}

#[test]
fn enter_on_the_list_with_the_detail_folded_keeps_the_keys_on_the_list() {
    let (_root, mut app) = listed("tpu-enter-folded");
    press(&mut app, Key::Text(b"D".to_vec()));
    press(&mut app, Key::Tab);
    assert_eq!(app.orch.topics.focus, Some(Side::List));
    press(&mut app, Key::Enter);
    let _ = paint(&mut app, 160, 32);
    assert_eq!(
        app.orch.topics.focus,
        Some(Side::List),
        "a folded detail does not stand, so Enter gives it nothing"
    );
    assert!(!app.composing(), "Enter is the list's");
}

#[test]
fn a_click_on_a_topic_row_selects_it_and_gives_the_list_the_keys() {
    let (_root, mut app) = listed("tpu-click");
    let frame = paint(&mut app, 160, 32);
    click(&mut app, (2, list_row(&frame, "release")));
    assert_eq!(app.orch.topics.selected.as_deref(), Some("release"));
    assert_eq!(app.orch.topics.focus, Some(Side::List));
}

#[test]
fn a_click_on_a_topic_row_while_writing_selects_it_and_keeps_the_keys_with_the_draft() {
    let (_root, mut app) = listed("tpu-click-writing");
    let frame = paint(&mut app, 160, 32);
    press(&mut app, Key::Enter);
    assert!(app.composing(), "Enter writes in the chat");
    click(&mut app, (2, list_row(&frame, "release")));
    assert_eq!(app.orch.topics.selected.as_deref(), Some("release"));
    press(&mut app, Key::Escape);
    assert!(!app.composing(), "Esc ends the writing");
    press(&mut app, Key::Enter);
    assert!(
        app.composing(),
        "the keys stayed with the chat, so Enter writes again"
    );
}

#[test]
fn the_detail_alone_in_a_frame_under_136_stands_in_the_left_slot() {
    let (_root, mut app) = listed("tpu-detail-slot");
    press(&mut app, Key::Text(b"T".to_vec()));
    let frame = paint(&mut app, 120, 30);
    let in_slot = (0..frame.area.height).any(|y| {
        let cells: String = row_text(&frame, y).chars().take(31).collect();
        cells.contains("Decisions")
    });
    assert!(in_slot, "the folded list leaves the detail the left slot");
}

#[test]
fn a_read_or_a_fold_moves_the_chat_cells_only_when_the_list_comes_or_goes() {
    let (_root, mut app) = bound("tpu-epoch");
    let fold = |app: &mut App| {
        app.fold_topics();
    };
    let land = |app: &mut App| app.topics_landed(one_topic());
    assert!(!moves(&mut app, fold), "no list stood to fold");
    assert!(!moves(&mut app, fold), "no list stands to show");
    assert!(moves(&mut app, land), "the list came");
    assert!(!moves(&mut app, land), "the list stayed");
    assert!(moves(&mut app, fold), "the list went");
    assert!(!moves(&mut app, land), "a folded list stays away");
    assert!(moves(&mut app, fold), "the list came back");
    let frame = paint(&mut app, 160, 32);
    assert!(
        row_text(&frame, 0).contains("Topics 1"),
        "the fixture stands the list: {}",
        row_text(&frame, 0)
    );
}
