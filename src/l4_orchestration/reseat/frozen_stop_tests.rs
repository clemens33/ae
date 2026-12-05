//! Driver-owned unit tests of the frozen-witness decision a manual
//! `--stop-unknown` takes on a codex seat that reads Busy twice: every gap,
//! in the order `frozen_stop` judges them, and the one way through.
use super::{
    FROZEN_WITNESS_MAX_AGE_SECS, FrozenGap, FrozenSeat, ToolKind, frozen_stop, start_held,
};

const FRAME: &str = include_str!("../../../tests/fixtures/harness-state/codex-busy-280x40.txt");
const STREAM: &str =
    include_str!("../../../tests/fixtures/harness-state/codex-stream-ruled-0.174.0-80w.txt");
const PANE: &str = "%7";
const START: &str = "worker.1:33333333-3333-4333-8333-333333333333:4242";
const NOW: i64 = 1_800_000_000;

fn witness(frame: &str, pane: &str, start: &str, observed: i64) -> String {
    format!(
        "frozen1 {pane} {start} {:016x} {observed}",
        crate::watchdog::capture_digest(frame)
    )
}

fn seat(start: Option<&str>) -> FrozenSeat<'_> {
    FrozenSeat {
        pane: PANE,
        start,
        now: NOW,
    }
}

fn judge(raw: &str, start: Option<&str>, first: &str, second: &str) -> Result<(), FrozenGap> {
    frozen_stop(
        raw,
        seat(start),
        [Some((first, true)), Some((second, true))],
        ToolKind::Codex,
    )
}

#[test]
fn a_fresh_exact_witness_over_two_identical_counted_reads_lets_the_stop_through() {
    let raw = witness(FRAME, PANE, START, NOW - 60);
    assert_eq!(judge(&raw, Some(START), FRAME, FRAME), Ok(()));
    let edge = witness(FRAME, PANE, START, NOW - FROZEN_WITNESS_MAX_AGE_SECS);
    assert_eq!(
        judge(&edge, Some(START), FRAME, FRAME),
        Ok(()),
        "the bound is inclusive"
    );
    let now = witness(FRAME, PANE, START, NOW);
    assert_eq!(
        judge(&now, Some(START), FRAME, FRAME),
        Ok(()),
        "age zero is fresh"
    );
}

#[test]
fn every_gap_refuses_by_its_own_name() {
    let raw = witness(FRAME, PANE, START, NOW - 60);
    let moved = FRAME.replacen("5m 03s", "5m 04s", 1);
    assert_ne!(moved, FRAME, "premise: the fixture shows the counter");
    assert_eq!(
        judge("", Some(START), FRAME, FRAME),
        Err(FrozenGap::NoWitness)
    );
    assert_eq!(
        judge("unknown", Some(START), FRAME, FRAME),
        Err(FrozenGap::NoWitness)
    );
    assert_eq!(
        judge(&format!("{raw}\n"), Some(START), FRAME, FRAME),
        Err(FrozenGap::NoWitness),
        "an embedded newline is no witness"
    );
    assert_eq!(
        judge(&raw, Some(START), STREAM, STREAM),
        Err(FrozenGap::NotCounted)
    );
    assert_eq!(
        frozen_stop(
            &raw,
            seat(Some(START)),
            [Some((FRAME, true)), None],
            ToolKind::Codex
        ),
        Err(FrozenGap::NotCounted),
        "a failed capture"
    );
    assert_eq!(
        frozen_stop(
            &raw,
            seat(Some(START)),
            [Some((FRAME, true)); 2],
            ToolKind::Claude
        ),
        Err(FrozenGap::NotCounted),
        "codex only"
    );
    assert_eq!(
        frozen_stop(
            &raw,
            seat(Some(START)),
            [Some((FRAME, true)), Some((FRAME, false))],
            ToolKind::Codex
        ),
        Err(FrozenGap::NotStrict)
    );
    assert_eq!(
        judge(&raw, Some(START), FRAME, &moved),
        Err(FrozenGap::Moved)
    );
    assert_eq!(
        judge(
            &witness(&moved, PANE, START, NOW),
            Some(START),
            FRAME,
            FRAME
        ),
        Err(FrozenGap::OtherFrame)
    );
    assert_eq!(
        judge(&witness(FRAME, "%8", START, NOW), Some(START), FRAME, FRAME),
        Err(FrozenGap::OtherPane)
    );
    assert_eq!(judge(&raw, None, FRAME, FRAME), Err(FrozenGap::NoStart));
    assert_eq!(
        judge(
            &raw,
            Some("worker.1:33333333-3333-4333-8333-333333333333:4243"),
            FRAME,
            FRAME
        ),
        Err(FrozenGap::OtherStart)
    );
    assert_eq!(
        judge(
            &witness(FRAME, PANE, START, NOW + 1),
            Some(START),
            FRAME,
            FRAME
        ),
        Err(FrozenGap::Future)
    );
    assert_eq!(
        judge(
            &witness(FRAME, PANE, START, NOW - FROZEN_WITNESS_MAX_AGE_SECS - 1),
            Some(START),
            FRAME,
            FRAME
        ),
        Err(FrozenGap::Stale)
    );
}

#[test]
fn the_screen_moving_between_the_reads_refuses_before_the_witness_is_judged_further() {
    // The first read is the witnessed frame, the second moved: the pair alone
    // refuses, whatever else the witness names.
    let moved = FRAME.replacen("5m 03s", "5m 04s", 1);
    let raw = witness(FRAME, PANE, START, NOW);
    assert_eq!(
        judge(&raw, Some(START), FRAME, &moved),
        Err(FrozenGap::Moved)
    );
    assert_eq!(judge(&raw, None, FRAME, &moved), Err(FrozenGap::Moved));
}

#[test]
fn a_start_holds_only_when_proved_on_both_sides_and_equal() {
    let other = "worker.1:33333333-3333-4333-8333-333333333333:4243";
    assert!(start_held(Some(START), Some(START)));
    assert!(!start_held(Some(START), Some(other)), "another tool start");
    assert!(!start_held(Some(START), None), "start lost after the reads");
    assert!(!start_held(None, Some(START)), "no start before the reads");
    assert!(!start_held(None, None), "nothing proved is no start");
}
