//! Driver tests at the bounds the T3 acceptance leaves open in the cycle and
//! the send gate: a future `not_before` holds a pump post and sets the wait of
//! a cycle, and a target halt holds the cycle before the auth check.

use std::fs;
use std::time::Duration;

use crate::teams::Worker;
use crate::teams::outbound::{PostOutcome, PostRequest, Settlement};

use super::super::store::{HaltRow, HaltState, parse_halt, render_halt};

use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FakeEffects, FakeGateway, FakeWorld, Scratch, reply_profile,
    reply_send,
};

const NOW: i64 = BASE_TIME + 5;

fn open(scratch: &Scratch, gateway: &FakeGateway) -> Worker {
    Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME).expect("open worker")
}

fn write_halt(scratch: &Scratch, state: &HaltState) -> String {
    let text = render_halt(state);
    assert_eq!(parse_halt(&text).as_ref(), Some(state), "canonical halt");
    fs::write(scratch.state.join("halt"), &text).expect("write halt");
    text
}

fn gateway() -> FakeGateway {
    FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![reply_send("sent-gate-bounds")],
    )
}

#[test]
fn a_pump_post_waits_out_a_future_not_before_and_reports_the_time_left() {
    let scratch = Scratch::new("gate-not-before");
    let gateway = gateway();
    let mut worker = open(&scratch, &gateway);
    write_halt(
        &scratch,
        &HaltState {
            not_before: Some(NOW + 300),
            ..HaltState::default()
        },
    );
    let request = PostRequest {
        text: "an opening".to_owned(),
        settlement: Settlement::Decide {
            key: "0a1b-2c:D1:1700000000:0123456789abcdef:0".to_owned(),
            generation: 1,
        },
    };
    assert_eq!(
        worker.post(NOW, request),
        PostOutcome::Blocked {
            retry_in: Some(300)
        }
    );
    assert!(gateway.requests().is_empty(), "no call before not_before");
}

#[test]
fn a_cycle_under_a_future_not_before_waits_exactly_the_time_left() {
    let scratch = Scratch::new("gate-rate-wait");
    let gateway = gateway();
    let mut worker = open(&scratch, &gateway);
    // Seven seconds is neither the backoff nor the 60 s poll interval.
    write_halt(
        &scratch,
        &HaltState {
            not_before: Some(NOW + 7),
            ..HaltState::default()
        },
    );
    let cycle = worker.cycle(
        NOW,
        &FakeWorld::with_orch(&scratch.root),
        &FakeEffects::new(),
    );
    assert_eq!(cycle.retry_after, Duration::from_secs(7));
    assert!(gateway.requests().is_empty());
}

#[test]
fn a_target_halt_alone_holds_the_cycle_before_the_auth_check() {
    let scratch = Scratch::new("gate-target-auth");
    let gateway = gateway();
    let mut worker = open(&scratch, &gateway);
    // The auth row is due for its check, so only the target halt holds it.
    let halt = write_halt(
        &scratch,
        &HaltState {
            halts: vec![
                HaltRow {
                    kind: "auth".to_owned(),
                    at: NOW - 3600,
                    checked: NOW - 3600,
                },
                HaltRow {
                    kind: "target".to_owned(),
                    at: NOW - 60,
                    checked: NOW - 60,
                },
            ],
            ..HaltState::default()
        },
    );
    let _ = worker.cycle(
        NOW,
        &FakeWorld::with_orch(&scratch.root),
        &FakeEffects::new(),
    );
    assert_eq!(
        fs::read_to_string(scratch.state.join("halt")).expect("halt"),
        halt,
        "the held cycle neither checks nor rewrites the auth halt"
    );
    assert!(gateway.requests().is_empty());
}
