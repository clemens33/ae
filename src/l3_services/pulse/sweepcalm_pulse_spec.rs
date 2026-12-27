//! Frozen acceptance (sweepcalm) for the churn reading of a pulse: only `done`
//! that enters or leaves is churn, and the entry of a lead-pair seat is not.

#![allow(
    clippy::expect_used,
    reason = "a fixture builds its own keys and states what it expects"
)]

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Direction, MAX_LINES, OwnRelays, SeatKind, Sight, Sighting, churn_only, dialog, pair_done,
    relay, report, request, seat,
};

const ID: &str = "ae-20261218T153422Z-33cf5abd";
const REPORT: &str = "report-20261218T153422Z-33cf5abd";
const FRAME: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn done(agent: &str) -> String {
    seat("work", agent, SeatKind::Done, "").expect("a done item")
}

fn keys(items: &[&String]) -> BTreeSet<String> {
    items.iter().copied().cloned().collect()
}

/// The sighting of one running session `work` that moved from `told` to `now`.
fn moved(told: &[&String], now: &[&String]) -> Sighting {
    let sights = BTreeMap::from([("work".to_owned(), Sight::Fresh(keys(now)))]);
    Sighting::read(Some(keys(told)), &sights, true)
}

/// The lead pair of `work`, as the frozen contract names its items.
fn pair() -> BTreeSet<String> {
    keys(&[&done("lead"), &done("colead")])
}

#[test]
fn sweepcalm_c01_a_sighting_without_a_change_line_is_churn() {
    let worker = done("w1");
    assert!(churn_only(&moved(&[&worker], &[&worker]), &pair()));

    // A report row that left the journal moves the set and has no line.
    let gone = report("work", "lead", REPORT).expect("a report item");
    let trimmed = moved(&[&gone], &[]);
    assert!(trimmed.pending() && trimmed.block().is_none());
    assert!(churn_only(&trimmed, &pair()));

    // An ended session retires its items without a line.
    let ended = Sighting::read(Some(keys(&[&worker])), &BTreeMap::new(), true);
    assert!(ended.pending() && ended.block().is_none());
    assert!(churn_only(&ended, &pair()));
}

#[test]
fn sweepcalm_c02_a_worker_that_enters_or_leaves_done_is_churn() {
    let (first, second) = (done("w1"), done("w2"));
    assert!(churn_only(&moved(&[], &[&first]), &pair()), "entered");
    assert!(churn_only(&moved(&[&first], &[]), &pair()), "left");
    assert!(churn_only(&moved(&[&first], &[&second]), &pair()), "both");

    let many: Vec<String> = (0..=MAX_LINES).map(|n| done(&format!("w{n}"))).collect();
    let all: Vec<&String> = many.iter().collect();
    assert!(
        churn_only(&moved(&[], &all), &pair()),
        "more changes than lines"
    );
}

#[test]
fn sweepcalm_c02_a_seat_named_like_a_lead_elsewhere_is_churn() {
    let other = seat("other", "lead", SeatKind::Done, "").expect("a done item");
    let sights = BTreeMap::from([("other".to_owned(), Sight::Fresh(keys(&[&other])))]);
    let seen = Sighting::read(Some(BTreeSet::new()), &sights, true);
    assert!(
        churn_only(&seen, &pair()),
        "the pair is held by item, not by name"
    );
}

#[test]
fn sweepcalm_c03a_a_lead_pair_seat_that_enters_done_is_no_churn() {
    let worker = done("w1");
    for agent in ["lead", "colead"] {
        let item = done(agent);
        assert!(!churn_only(&moved(&[], &[&item]), &pair()), "{agent}");
        assert!(
            !churn_only(&moved(&[&worker], &[&item]), &pair()),
            "{agent} beside a worker"
        );
    }
}

#[test]
fn sweepcalm_c03b_a_lead_pair_seat_that_leaves_done_is_churn() {
    for agent in ["lead", "colead"] {
        let item = done(agent);
        assert!(churn_only(&moved(&[&item], &[]), &pair()), "{agent}");
        assert!(
            churn_only(&moved(&[&item], &[&done("w1")]), &pair()),
            "{agent} beside a worker"
        );
    }
}

#[test]
fn sweepcalm_c03c_the_lead_pair_is_read_by_slot() {
    let seats = [
        ("main", "first"),
        ("worker.0", "second"),
        ("worker.1", "third"),
        ("spawned.1", "lead"),
    ];
    assert_eq!(
        pair_done("work", &seats, true),
        keys(&[&done("first"), &done("second")]),
        "a lead-pair layout holds main and worker.0"
    );
    assert_eq!(
        pair_done("work", &seats, false),
        keys(&[&done("first")]),
        "any other layout holds main alone"
    );
}

/// Every other fact on its own and beside a worker's `done`, as it enters and,
/// where it has a line then, as it leaves.
#[test]
fn sweepcalm_c04_every_other_change_line_is_no_churn() {
    let seat_of = |kind| seat("work", "w1", kind, "a reason").expect("a seat item");
    let ask = |way| request("work", ID, way).expect("a request item");
    let two_way = [
        seat_of(SeatKind::WaitingUser),
        seat_of(SeatKind::Blocked),
        seat_of(SeatKind::Ceiling),
        seat_of(SeatKind::Orchestrator),
        ask(Direction::ToOwner),
        ask(Direction::FromOwner),
    ];
    let entry_only = [
        report("work", "w1", REPORT).expect("a report item"),
        dialog(
            "work",
            "w1",
            "%1",
            "profile",
            "unknown-3",
            FRAME,
            "dg-20261222T060000Z-00000001",
        )
        .expect("a dialog item"),
    ];
    let worker = done("w2");
    for item in two_way.iter().chain(&entry_only) {
        assert!(!churn_only(&moved(&[], &[item]), &pair()), "{item:?}");
        assert!(
            !churn_only(&moved(&[], &[item, &worker]), &pair()),
            "{item:?} beside a done"
        );
    }
    for item in &two_way {
        assert!(!churn_only(&moved(&[item], &[]), &pair()), "{item:?} left");
        assert!(
            !churn_only(&moved(&[item], &[&worker]), &pair()),
            "{item:?} left beside a done"
        );
    }

    let answer = relay(ID, "a1b2c3").expect("a relay item");
    let unread = OwnRelays::Fresh {
        unread: keys(&[&answer]),
        claimed: BTreeSet::from([ID.to_owned()]),
    };
    let seen = Sighting::read_with(Some(BTreeSet::new()), &BTreeMap::new(), true, unread);
    assert!(!churn_only(&seen, &pair()), "an unread relay reply");
}
