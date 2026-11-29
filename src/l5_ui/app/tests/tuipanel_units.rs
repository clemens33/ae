//! The full panel's topic columns past the frozen acceptance: when the
//! chat's cells move under a selection.

#![allow(
    clippy::expect_used,
    reason = "unit cases own their fixture app and frames"
)]

use super::o7app_units::orchestrated;
use super::orchhead_spec::{paint, row_text};
use super::*;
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
