//! Frozen needsorchb pulse unit specs (design sections 4.1, 6, 10 tests 10, 11,
//! 16, lead R1 and navigator critique). Names no `SeatKind::Orchestrator` so
//! the patch compiles cleanly on base `34e2ca50` and fails RED at runtime.

#![allow(
    clippy::expect_used,
    reason = "acceptance builds stored keys and states its preconditions"
)]

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Direction, Item, SEP, SeatKind, Sight, Sighting, block, parse_item, relay, request, seat,
};

fn orch_key(session: &str, agent: &str, digest: &str) -> String {
    format!("seat{SEP}{session}{SEP}{agent}{SEP}needs-orchestrator{SEP}{digest}")
}

#[test]
fn needs_orchestrator_key_round_trips_and_preserves_older_parser_semantics() {
    let valid = orch_key("aedev", "lead", "0123456789abcdef");
    assert!(
        matches!(
            parse_item(&valid),
            Some(Item::Seat {
                session: "aedev",
                agent: "lead",
                detail: "0123456789abcdef",
                ..
            })
        ),
        "valid needs-orchestrator key must parse: {valid:?}"
    );
    for malformed in [
        orch_key("aedev", "lead", ""),
        orch_key("aedev", "lead", "0123456789abcde"),
        orch_key("aedev", "lead", "0123456789abcdef0"),
        orch_key("aedev", "lead", "0123456789abcdeg"),
        orch_key("bad name", "lead", "0123456789abcdef"),
        orch_key("aedev", "lead\nfake", "0123456789abcdef"),
        format!("{valid}{SEP}extra"),
        format!("seat{SEP}aedev{SEP}lead{SEP}working{SEP}"),
    ] {
        assert_eq!(parse_item(&malformed), None, "must refuse {malformed:?}");
    }

    // Controls: older parser semantics stay intact.
    let waiting = seat("aedev", "lead", SeatKind::WaitingUser, "q").expect("waiting-user");
    let blocked = seat("aedev", "lead", SeatKind::Blocked, "b").expect("blocked");
    let ceiling = seat("aedev", "w1", SeatKind::Ceiling, "").expect("ceiling");
    let done = seat("aedev", "w2", SeatKind::Done, "").expect("done");
    let req = request("aedev", "ae-1", Direction::ToOwner).expect("request");
    let rel = relay("ae-2", "a1b2c3").expect("relay");
    for key in [&waiting, &blocked, &ceiling, &done, &req, &rel] {
        assert!(parse_item(key).is_some(), "older key stays valid: {key:?}");
    }
}

#[test]
fn needs_orchestrator_lines_and_ranks_avoid_charter_phrase_on_leave() {
    let key = orch_key("aedev", "lead", "0123456789abcdef");
    let set = BTreeSet::from([key.clone()]);

    let entered = block(None, &set).expect("entered block");
    assert_eq!(
        entered,
        "⟦ae:changes 1⟧\naedev:lead needs an orchestrator ruling: run ae brief aedev"
    );

    let left = block(Some(&set), &BTreeSet::new()).expect("left block");
    assert_eq!(
        left,
        "⟦ae:changes 1⟧\naedev:lead orchestrator wait changed or ended"
    );
    assert!(
        !left.contains("needs an orchestrator ruling"),
        "leaving line must never carry the charter phrase: {left}"
    );

    let before = BTreeSet::from([
        orch_key("zeta", "lead", "1111111111111111"),
        request("zeta", "ae-closed", Direction::FromOwner).expect("closed req"),
        seat("zeta", "w1", SeatKind::Done, "").expect("done"),
    ]);
    let now = BTreeSet::from([
        orch_key("alpha", "lead", "2222222222222222"),
        request("alpha", "ae-to", Direction::ToOwner).expect("to-owner"),
        request("alpha", "ae-from", Direction::FromOwner).expect("from-owner"),
    ]);
    let ordered = block(Some(&before), &now).expect("ranked block");
    let lines: Vec<&str> = ordered.lines().collect();
    assert_eq!(lines.len(), 7, "{ordered}");
    assert_eq!(
        lines[1],
        "alpha:lead needs an orchestrator ruling: run ae brief alpha"
    );
    assert!(lines[2].contains("ae-to"), "{ordered}");
    assert!(lines[3].contains("ae-from"), "{ordered}");
    assert_eq!(
        lines[4], "zeta:lead orchestrator wait changed or ended",
        "{ordered}"
    );
    assert!(lines[5].contains("ae-closed"), "{ordered}");
    assert!(lines[6].contains("zeta:w1 left done"), "{ordered}");
}

#[test]
fn needs_orchestrator_carry_keeps_item_and_gone_retires_without_line() {
    let kept = orch_key("kept", "lead", "aaaaaaaaaaaaaaaa");
    let gone = orch_key("gone", "lead", "bbbbbbbbbbbbbbbb");
    let told = BTreeSet::from([kept.clone(), gone.clone()]);
    let sights = BTreeMap::from([
        ("kept".to_owned(), Sight::Carry),
        ("gone".to_owned(), Sight::Gone),
    ]);
    let sighting = Sighting::read(Some(told), &sights, true);
    assert_eq!(sighting.now, BTreeSet::from([kept]));
    assert_eq!(sighting.retired, BTreeSet::from([gone]));
    assert!(sighting.pending(), "retirement moves stored set");
    assert_eq!(sighting.block(), None, "retirement emits no change line");
}
