//! Frozen phase F acceptance (plan-r3.md §3 F, invariant I1): one column's
//! replaced layouts, on their own type.
//!
//! The oracle is the requirement, never the type under test: a key or click
//! acts on the row its frame showed, and a click whose frame is gone is not
//! taken (docs/app.md:196-200, 502-506). The bound of eight frames is the one
//! the earlier acceptance pins (`tests.rs`
//! `the_frames_kept_for_an_unfinished_click_are_bounded`, `o7app_units.rs`
//! `a_delayed_panel_press_acts_within_the_frame_bound_and_not_beyond`). The
//! frame a press acts on is the one on screen when it was made: the layout a
//! frame replaced at `t` was on screen up to and including `t`. A layout is
//! told apart by its `page_rows`.

#![allow(clippy::expect_used, reason = "bounded acceptance fixtures")]

use std::time::{Duration, Instant};

use super::draw::Layout;
use super::frames::Frames;

/// The layout on screen now, after every replacement.
const CURRENT: usize = 100;

fn layout(id: usize) -> Layout {
    let mut layout = Layout::default();
    layout.page_rows = id;
    layout
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn us(n: u64) -> Duration {
    Duration::from_micros(n)
}

/// One microsecond before `at`.
fn before(at: Instant) -> Instant {
    at.checked_sub(us(1))
        .expect("an instant one microsecond earlier")
}

/// `t1..=t9`, a millisecond apart; `t[0]` is `t1`.
fn instants() -> Vec<Instant> {
    let base = Instant::now();
    (1..=9).map(|k| base + ms(k)).collect()
}

/// `L1..=Ln` pushed at `t1..=tn`: `Lk` is the layout a frame replaced at `tk`.
fn pushed(n: usize, t: &[Instant]) -> Frames {
    let mut frames = Frames::default();
    for (k, at) in (1..=n).zip(t) {
        frames.push(layout(k), *at);
    }
    frames
}

/// What a press made at `origin` meets: `None` when its frame is gone, else
/// the id of the layout it acts on.
fn met(frames: &Frames, current: &Layout, origin: Instant) -> Option<usize> {
    (!frames.gone(origin)).then(|| frames.at(current, origin).page_rows)
}

#[test]
fn the_bound_keeps_exactly_the_eight_newest_in_order_with_their_instants() {
    let t = instants();
    let frames = pushed(9, &t);
    let current = layout(CURRENT);
    assert_eq!(met(&frames, &current, t[0]), None, "L1 at t1 was dropped");
    for k in 2..=9 {
        let (before, at) = (t[k - 2], t[k - 1]);
        assert_eq!(met(&frames, &current, at), Some(k), "L{k} at t{k}");
        assert_eq!(
            met(&frames, &current, before + us(1)),
            Some(k),
            "just after t{}, L{k} is on screen",
            k - 1
        );
    }
    assert_eq!(met(&frames, &current, t[8] + us(1)), Some(CURRENT));
}

#[test]
fn a_press_resolves_at_each_boundary() {
    let t = instants();
    let frames = pushed(9, &t);
    let current = layout(CURRENT);
    let cases = [
        ("before t1", before(t[0]), None),
        ("at t1, the dropped frame's last instant", t[0], None),
        ("just after t1", t[0] + us(1), Some(2)),
        ("at t2", t[1], Some(2)),
        ("at t9", t[8], Some(9)),
        ("after t9", t[8] + us(1), Some(CURRENT)),
    ];
    for (what, origin, want) in cases {
        assert_eq!(met(&frames, &current, origin), want, "{what}");
    }
}

#[test]
fn nothing_is_gone_until_the_bound_drops_a_frame() {
    let t = instants();
    let frames = pushed(8, &t);
    let current = layout(CURRENT);
    assert_eq!(met(&frames, &current, before(t[0])), Some(1));
    assert_eq!(met(&frames, &current, t[0]), Some(1));
    assert_eq!(met(&frames, &current, t[7]), Some(8));
    let empty = Frames::default();
    assert_eq!(met(&empty, &current, t[0]), Some(CURRENT));
}

#[test]
fn a_layout_lent_for_a_press_comes_back_in_its_place() {
    let t = instants();
    let mut frames = pushed(9, &t);
    let current = layout(CURRENT);
    let at = frames.seen(t[3]).expect("L4 is kept");
    assert_eq!(
        frames.seen(t[8] + us(1)),
        None,
        "a press on the current frame"
    );
    let lent = frames.take(at);
    assert_eq!(lent.page_rows, 4, "the layout on screen at t4");
    frames.put(at, lent);
    assert_eq!(met(&frames, &current, t[3]), Some(4));
    assert_eq!(met(&frames, &current, t[2] + us(1)), Some(4));
    assert_eq!(met(&frames, &current, t[4]), Some(5));
}

#[test]
fn forget_keeps_the_layouts_replaced_from_the_floor_on_and_none_without_one() {
    let t = instants();
    let current = layout(CURRENT);

    let mut frames = pushed(5, &t);
    frames.forget(Some(t[2]));
    assert_eq!(
        met(&frames, &current, t[2]),
        Some(3),
        "L3 at the floor is kept"
    );
    assert_eq!(met(&frames, &current, t[4]), Some(5));
    assert_eq!(
        met(&frames, &current, t[1]),
        Some(3),
        "L2, replaced before the floor, is no longer kept"
    );

    let mut frames = pushed(5, &t);
    frames.forget(Some(t[2] + us(1)));
    assert_eq!(
        met(&frames, &current, t[2]),
        Some(4),
        "L3 just before the floor"
    );

    let mut frames = pushed(5, &t);
    frames.forget(None);
    assert_eq!(met(&frames, &current, t[0]), Some(CURRENT), "all dropped");
}
