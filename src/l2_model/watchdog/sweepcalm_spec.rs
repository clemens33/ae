//! Frozen acceptance (sweepcalm) for the overview cadence: a change that is
//! churn alone waits 1800 seconds after the last delivered overview, and every
//! other change, a failed delivery and an unacknowledged overview keep the
//! ordinary spacing. The bound is written as a number: it is the contract.

#![allow(
    clippy::expect_used,
    reason = "a disabled sweep branch in a cell is a broken cell"
)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{
    SweepAlert, SweepEffect, SweepKnobs, SweepObservation, SweepState, WedgeDetail, record_sweep,
    sweep_step,
};

/// Offsets count from the last delivered overview.
fn at(offset_secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000 + offset_secs)
}

fn knobs(sweep_secs: u64) -> SweepKnobs {
    SweepKnobs {
        sweep_secs,
        ..SweepKnobs::default()
    }
}

/// A changed overview at `now`. The last one landed at 0 and `done` at 5
/// acknowledged it. The checkpoint keeps its outstanding stamp, as the stored
/// one does: only the acknowledgement step of the cycle settles it.
fn changed(now: u64) -> SweepObservation {
    SweepObservation::new(at(now), Some(at(5))).with_overview(true, Some(at(0)), Some(at(0)))
}

fn churn(now: u64) -> SweepObservation {
    changed(now).with_churn_only(true)
}

/// The same churn with no acknowledgement of the overview at 0.
fn unacknowledged(now: u64) -> SweepObservation {
    SweepObservation::new(at(now), None)
        .with_overview(true, Some(at(0)), Some(at(0)))
        .with_churn_only(true)
}

fn fires(state: &SweepState, seen: &SweepObservation, k: &SweepKnobs) -> bool {
    sweep_step(state, seen, k)
        .expect("the sweep is on")
        .effects
        .contains(&SweepEffect::FireSweepNudge)
}

/// The daemon that delivered the overview at 0 and saw it acknowledged.
fn running() -> SweepState {
    SweepState {
        last_sweep: Some(at(0)),
        last_delivered: Some(at(0)),
        ..SweepState::default()
    }
}

#[test]
fn sweepcalm_c01_churn_alone_waits_for_the_churn_bound() {
    let k = knobs(300);
    for now in [299, 300, 301, 900, 1_799] {
        assert!(!fires(&running(), &churn(now), &k), "silent at {now}");
    }
    assert!(fires(&running(), &churn(1_800), &k), "due at the bound");
}

#[test]
fn sweepcalm_c04_any_other_change_keeps_the_ordinary_spacing() {
    let k = knobs(300);
    assert!(!fires(&running(), &changed(299), &k));
    assert!(fires(&running(), &changed(300), &k));
}

#[test]
fn sweepcalm_c05_a_needs_you_change_is_due_at_once_during_a_churn_wait() {
    let k = knobs(300);
    for now in [10, 100, 700, 1_799] {
        assert!(
            fires(&running(), &churn(now).with_needs_changed(true), &k),
            "due at {now}"
        );
    }
}

#[test]
fn sweepcalm_c07a_a_failed_churn_overview_retries_after_thirty_seconds() {
    let k = knobs(300);
    let mut state = running();
    assert!(record_sweep(&mut state, false, at(1_800), &k).is_empty());
    assert!(!fires(&state, &churn(1_829), &k));
    assert!(fires(&state, &churn(1_830), &k));
}

/// The change that was due is gone and churn alone remains: the seat did not
/// take a turn, so the probe and the owner's alert keep their pace.
#[test]
fn sweepcalm_c07b_churn_alone_does_not_defer_the_retries_or_the_alert() {
    let k = knobs(300);
    let mut state = running();
    let mut now = 400;
    for attempt in 1..=6 {
        assert!(
            record_sweep(&mut state, false, at(now), &k).is_empty(),
            "failure {attempt} escalates nothing"
        );
        assert!(!fires(&state, &churn(now + 29), &k), "retry {attempt}");
        now += 30;
        assert!(fires(&state, &churn(now), &k), "retry {attempt}");
    }
    assert_eq!(
        record_sweep(&mut state, false, at(now), &k),
        [SweepEffect::Alert(SweepAlert::RaiseUnreachable {
            undelivered: 7
        })],
        "the owner is told at 580 seconds, as without churn"
    );
}

#[test]
fn sweepcalm_c07c_after_the_alert_churn_alone_keeps_the_ordinary_attempts() {
    let k = knobs(300);
    let mut state = SweepState {
        last_sweep: Some(at(580)),
        fails: 7,
        unreachable_alerted: true,
        ..running()
    };
    assert!(!fires(&state, &churn(879), &k));
    assert!(fires(&state, &churn(880), &k));
    assert!(
        record_sweep(&mut state, false, at(880), &k).is_empty(),
        "one alert per run"
    );
    assert!(!fires(&state, &churn(1_179), &k));
    assert!(fires(&state, &churn(1_180), &k), "still every sweep");
    assert_eq!(
        record_sweep(&mut state, true, at(1_180), &k),
        [SweepEffect::Alert(SweepAlert::ClearUnreachable)]
    );
}

#[test]
fn sweepcalm_c08_a_restarted_daemon_counts_from_the_stored_delivery() {
    let k = knobs(300);
    let restarted = SweepState::default();
    for now in [300, 600, 1_799] {
        assert!(!fires(&restarted, &churn(now), &k), "silent at {now}");
    }
    assert!(fires(&restarted, &churn(1_800), &k));
}

#[test]
fn sweepcalm_c09a_a_sweep_above_the_bound_wins() {
    let k = knobs(3_600);
    for now in [1_800, 3_599] {
        assert!(!fires(&running(), &churn(now), &k), "silent at {now}");
    }
    assert!(fires(&running(), &churn(3_600), &k));
}

#[test]
fn sweepcalm_c09b_a_short_sweep_does_not_shorten_the_bound() {
    let k = knobs(60);
    assert!(fires(&running(), &changed(60), &k), "the control is due");
    for now in [60, 300, 1_799] {
        assert!(!fires(&running(), &churn(now), &k), "silent at {now}");
    }
    assert!(fires(&running(), &churn(1_800), &k));
}

#[test]
fn sweepcalm_c09c_a_zero_sweep_stays_off() {
    for now in [300, 1_800, 90_000] {
        assert_eq!(sweep_step(&running(), &churn(now), &knobs(0)), None);
    }
}

#[test]
fn sweepcalm_c11a_an_unacknowledged_overview_keeps_the_ordinary_spacing() {
    let k = knobs(300);
    let outstanding = SweepState {
        outstanding_since: Some(at(0)),
        unacknowledged_deliveries: 1,
        ..running()
    };
    for state in [outstanding, SweepState::default()] {
        assert!(!fires(&state, &unacknowledged(299), &k));
        assert!(fires(&state, &unacknowledged(300), &k), "{state:?}");
    }
}

/// The stored outstanding stamp outlives the acknowledgement, and the daemon
/// may meet the acknowledgement in this very cycle.
#[test]
fn sweepcalm_c11b_an_acknowledged_overview_lets_churn_wait() {
    let k = knobs(300);
    let outstanding = SweepState {
        outstanding_since: Some(at(0)),
        unacknowledged_deliveries: 1,
        ..running()
    };
    for state in [outstanding, SweepState::default()] {
        for now in [300, 1_799] {
            let idle = SweepObservation {
                turn_for: Some(at(0)),
                ..unacknowledged(now)
            };
            for seen in [churn(now), idle] {
                let booked = sweep_step(&state, &seen, &k).expect("the sweep is on");
                assert_eq!(booked.next.outstanding_since, None, "acknowledged");
                assert!(
                    !booked.effects.contains(&SweepEffect::FireSweepNudge),
                    "silent at {now}: {seen:?}"
                );
            }
        }
    }
}

/// A churn overview lands at 1800 on a stuck seat: the next probe and the
/// wedge alert follow the sweep, not the churn bound.
#[test]
fn sweepcalm_c12_the_wedge_clock_stays_on_the_sweep() {
    let k = knobs(300);
    assert_eq!(k.wedge_secs(), 660);
    let mut state = running();
    assert!(record_sweep(&mut state, true, at(1_800), &k).is_empty());
    let stuck = |now| {
        SweepObservation::new(at(now), Some(at(5)))
            .with_overview(true, Some(at(1_800)), Some(at(1_800)))
            .with_churn_only(true)
    };
    assert!(!fires(&state, &stuck(2_099), &k));
    assert!(fires(&state, &stuck(2_100), &k), "the probe repeats");
    let wedge = SweepEffect::Alert(SweepAlert::RaiseWedge(WedgeDetail::Stalled {
        age_secs: 661,
    }));
    let grace = sweep_step(&state, &stuck(2_460), &k).expect("the sweep is on");
    assert!(
        !grace
            .effects
            .iter()
            .any(|effect| matches!(effect, SweepEffect::Alert(SweepAlert::RaiseWedge(_)))),
        "the grace is still open"
    );
    let over = sweep_step(&state, &stuck(2_461), &k).expect("the sweep is on");
    assert!(over.effects.contains(&wedge), "{:?}", over.effects);
}

#[test]
fn sweepcalm_c13_churn_that_reverts_before_the_bound_is_never_told() {
    let k = knobs(300);
    let mut state = running();
    for (now, differs) in [(400, true), (1_200, true), (1_260, false), (1_800, false)] {
        let seen = SweepObservation {
            overview_changed: differs,
            ..churn(now)
        };
        let booked = sweep_step(&state, &seen, &k).expect("the sweep is on");
        assert!(
            !booked.effects.contains(&SweepEffect::FireSweepNudge),
            "silent at {now}"
        );
        state = booked.next;
    }
}

#[test]
fn sweepcalm_c14_a_running_turn_or_declared_work_holds_due_churn() {
    let k = knobs(300);
    let state = running();
    for held in [
        churn(1_800).with_turn_running(true),
        churn(1_800).with_working_since(Some(at(1_700))),
    ] {
        let booked = sweep_step(&state, &held, &k).expect("the sweep is on");
        assert!(!booked.effects.contains(&SweepEffect::FireSweepNudge));
        assert_eq!(booked.next.last_sweep, state.last_sweep, "nothing booked");
        assert!(fires(&booked.next, &churn(1_860), &k), "due when it ends");
    }
}

#[test]
fn sweepcalm_c15_the_first_overview_is_due_at_once() {
    let first = SweepObservation::new(at(0), None).with_churn_only(true);
    assert!(fires(&SweepState::default(), &first, &knobs(300)));
}
