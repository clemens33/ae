//! A background marker holds a due headroom episode once, then lets it move.

use super::super::auto_acts_with;
use super::{
    Frame, HoldReason, Room, Trigger, headroom, held, row, seat, settings, trigger, window,
};

#[test]
fn shellmark_background_headroom_hold_is_named_once_then_triggers_after_end() {
    let on = settings();
    let mut one = seat("spawned.1", "one");
    one.limited = false;
    one.room = Room::Crossed(window(96.0));
    one.pane.frame = Frame::Background;
    let events = [headroom(200, "one")];
    let mut named = Vec::new();
    assert_eq!(
        auto_acts_with(
            &on,
            (std::slice::from_ref(&one), &[]),
            &events,
            ("dev", false, false),
            300,
            &mut named
        ),
        [held(
            "spawned.1",
            "one",
            200,
            HoldReason::Background,
            Trigger::Headroom
        )]
    );
    assert_eq!(
        HoldReason::Background.record(),
        "background-task: held: background work of the seat still runs"
    );
    // No repeated hold row or trigger that could produce a refusal notice.
    for now in [330, 360, 390] {
        assert!(
            auto_acts_with(
                &on,
                (std::slice::from_ref(&one), &[]),
                &events,
                ("dev", false, false),
                now,
                &mut named
            )
            .is_empty()
        );
    }
    one.pane.frame = Frame::Clear;
    assert_eq!(
        auto_acts_with(
            &on,
            (&[one], &[]),
            &events,
            ("dev", false, false),
            420,
            &mut named
        ),
        [trigger("one")]
    );
}

#[test]
fn shellmark_limit_move_still_triggers_with_background_work() {
    let on = settings();
    let mut one = seat("spawned.1", "one");
    one.pane.frame = Frame::Background;
    let events = [row(100, "limit", "one", None, "")];
    assert_eq!(
        auto_acts_with(
            &on,
            (&[one], &[]),
            &events,
            ("dev", false, false),
            300,
            &mut Vec::new()
        ),
        [trigger("one")]
    );
}

#[test]
fn shellmark_limit_move_still_triggers_after_background_headroom_refusal() {
    let on = settings();
    let mut one = seat("spawned.1", "one");
    one.limited = false;
    one.room = Room::Crossed(window(96.0));
    let mut events = vec![headroom(200, "one")];
    let mut named = Vec::new();
    assert_eq!(
        auto_acts_with(
            &on,
            (std::slice::from_ref(&one), &[]),
            &events,
            ("dev", false, false),
            300,
            &mut named
        ),
        [trigger("one")]
    );
    // The marker arrives after admission, so the stop refuses the attempt.
    events.extend([
        row(300, "auto-reseat", "one", Some(200), ""),
        row(
            301,
            "auto-reseat-refused",
            "one",
            Some(200),
            "background-task: Error: background work still runs (1 shell) (headroom 96% weekly_all 7d)",
        ),
    ]);
    one.pane.frame = Frame::Background;
    assert!(
        auto_acts_with(
            &on,
            (std::slice::from_ref(&one), &[]),
            &events,
            ("dev", false, false),
            330,
            &mut named
        )
        .is_empty()
    );
    one.limited = true;
    events.push(row(340, "limit", "one", None, ""));
    assert_eq!(
        auto_acts_with(
            &on,
            (&[one], &[]),
            &events,
            ("dev", false, false),
            350,
            &mut named
        ),
        [trigger("one")]
    );
}
