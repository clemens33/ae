//! relaywake pulse acceptance. A relay item of the
//! orchestrator's own claims enters the pulse once, when its reply or closure
//! is unread; it stays told while the own journal still claims the relay, so
//! reading it moves neither the set nor the hash and never makes a turn due.

#![allow(
    clippy::expect_used,
    reason = "a fixture builds its own keys and states what it expects"
)]

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Direction, Item, MAX_LINES, OwnRelays, Sight, Sighting, parse_item, relay, request, seat,
};

const ID: &str = "ae-20261218T153422Z-33cf5abd";
const NONCE: &str = "a1b2c3";
const NONCE_2: &str = "d4e5f6";

fn key(id: &str, mark: &str) -> String {
    relay(id, mark).expect("a relay item")
}

fn keys(items: &[&String]) -> BTreeSet<String> {
    items.iter().copied().cloned().collect()
}

fn ids(items: &[&str]) -> BTreeSet<String> {
    items.iter().copied().map(str::to_owned).collect()
}

fn fresh(unread: &[&String], claimed: &[&str]) -> OwnRelays {
    OwnRelays::Fresh {
        unread: keys(unread),
        claimed: ids(claimed),
    }
}

/// One sighting with no other session in the fleet.
fn sight(told: &[&String], own: OwnRelays) -> Sighting {
    Sighting::read_with(Some(keys(told)), &BTreeMap::new(), true, own)
}

#[test]
fn rw_u2_a_relay_item_round_trips_and_names_no_session() {
    for mark in [NONCE, "cancelled", "retired"] {
        let built = key(ID, mark);
        assert_eq!(parse_item(&built), Some(Item::Relay { id: ID, mark }));
        assert_eq!(
            built.split('\u{1f}').count(),
            3,
            "relay, id and mark only: a target rename must not re-tell"
        );
    }
}

#[test]
fn rw_u2_relay_marks_ids_and_stored_keys_outside_the_shape_are_refused() {
    for mark in [
        "",
        "replied",
        "pending",
        "A1B2C3",
        "a1b2c",
        "a1b2c3d",
        "a1b2cg",
        "cancelled ",
    ] {
        assert_eq!(relay(ID, mark), None, "mark {mark:?}");
    }
    let long = "a".repeat(65);
    for id in ["", "ae 1", "ae-1\n", long.as_str()] {
        assert_eq!(relay(id, NONCE), None, "id {id:?}");
    }
    for stored in [
        "relay\u{1f}ae-1",
        "relay\u{1f}ae-1\u{1f}a1b2c3\u{1f}",
        "relay\u{1f}\u{1f}a1b2c3",
        "relay\u{1f}ae 1\u{1f}a1b2c3",
        "relay\u{1f}ae-1\u{1f}replied",
        "relay\u{1f}aedev\u{1f}ae-1\u{1f}a1b2c3",
    ] {
        assert_eq!(parse_item(stored), None, "{stored:?}");
    }
}

#[test]
fn rw_u2_an_unread_reply_enters_once_with_its_status_command() {
    let k = key(ID, NONCE);
    let first = sight(&[], fresh(&[&k], &[ID]));
    assert!(first.now.contains(&k));
    assert!(first.pending(), "an unread reply makes a turn due");
    let block = first.block().expect("a change block");
    assert!(block.starts_with("⟦ae:changes 1⟧"), "{block}");
    assert!(block.contains(ID), "{block}");
    assert!(
        block.contains(&format!("relay --status {ID}")),
        "the line names the read command: {block}"
    );
    // Told and still unread: nothing new.
    let again = sight(&[&k], fresh(&[&k], &[ID]));
    assert!(!again.pending());
    assert_eq!(again.block(), None);
}

#[test]
fn rw_u2_reading_a_told_reply_moves_neither_the_set_nor_the_hash() {
    let k = key(ID, NONCE);
    let plain = "0123456789abcdeffedcba9876543210";
    let unread = sight(&[&k], fresh(&[&k], &[ID]));
    let read = sight(&[&k], fresh(&[], &[ID]));
    assert_eq!(read.now, unread.now, "a told relay stays while claimed");
    assert!(read.now.contains(&k));
    assert!(!read.pending(), "a read never makes a turn due");
    assert_eq!(read.block(), None, "a read never draws a change line");
    assert_eq!(read.pulse_hash(plain), unread.pulse_hash(plain));
    assert_eq!(read.plain_hash(plain), unread.plain_hash(plain));
}

#[test]
fn rw_u2_a_reply_read_before_it_was_told_never_enters() {
    let quiet = sight(&[], fresh(&[], &[ID]));
    assert!(quiet.now.is_empty());
    assert!(!quiet.pending());
    assert_eq!(quiet.block(), None);
}

#[test]
fn rw_u2_a_follow_up_reply_is_one_new_line() {
    let (k1, k2) = (key(ID, NONCE), key(ID, NONCE_2));
    let next = sight(&[&k1], fresh(&[&k2], &[ID]));
    assert_eq!(next.now, keys(&[&k1, &k2]));
    assert!(next.pending());
    let block = next.block().expect("a change block");
    assert!(block.starts_with("⟦ae:changes 1⟧"), "{block}");
}

#[test]
fn rw_u2_a_closure_enters_like_a_reply() {
    let k = key(ID, "cancelled");
    let closed = sight(&[], fresh(&[&k], &[ID]));
    let block = closed.block().expect("a change block");
    assert!(block.contains("cancelled"), "{block}");
    assert!(block.contains(&format!("relay --status {ID}")), "{block}");
}

#[test]
fn rw_u2_a_relay_whose_claim_left_the_own_journal_leaves_without_a_line() {
    let k = key(ID, NONCE);
    let trimmed = sight(&[&k], fresh(&[], &[]));
    assert!(!trimmed.now.contains(&k));
    assert_eq!(trimmed.block(), None, "a departure never draws a line");
}

#[test]
fn rw_u2_a_lost_own_journal_carries_every_told_relay_and_adds_none() {
    let k = key(ID, NONCE);
    let carried = sight(&[&k], OwnRelays::Carry);
    assert_eq!(carried.now, keys(&[&k]));
    assert!(!carried.pending());
    assert_eq!(carried.block(), None);
    let empty = sight(&[], OwnRelays::Carry);
    assert!(empty.now.is_empty());
}

#[test]
fn rw_u2_without_own_relays_the_pulse_is_todays() {
    let blocked = seat("alpha", "lead", super::SeatKind::Blocked, "why").expect("seat");
    let opened = request("alpha", "ae-1", Direction::ToOwner).expect("request");
    let told: BTreeSet<String> = [blocked.clone()].into_iter().collect();
    let sights: BTreeMap<String, Sight> = [(
        "alpha".to_owned(),
        Sight::Fresh([blocked, opened].into_iter().collect()),
    )]
    .into_iter()
    .collect();
    for complete in [true, false] {
        assert_eq!(
            Sighting::read_with(Some(told.clone()), &sights, complete, OwnRelays::None),
            Sighting::read(Some(told.clone()), &sights, complete),
        );
    }
}

#[test]
fn rw_u2_a_relay_line_ranks_after_to_owner_and_before_from_owner() {
    let k = key(ID, NONCE);
    let to_owner = request("alpha", "ae-2", Direction::ToOwner).expect("request");
    let from_owner = request("alpha", "ae-3", Direction::FromOwner).expect("request");
    let sights: BTreeMap<String, Sight> = [(
        "alpha".to_owned(),
        Sight::Fresh([to_owner, from_owner].into_iter().collect()),
    )]
    .into_iter()
    .collect();
    let sighting = Sighting::read_with(Some(BTreeSet::new()), &sights, true, fresh(&[&k], &[ID]));
    let block = sighting.block().expect("a change block");
    let lines: Vec<&str> = block.lines().collect();
    assert_eq!(lines.len(), 4, "{block}");
    assert!(lines[1].contains("ae-2"), "{block}");
    assert!(lines[2].contains(ID), "{block}");
    assert!(lines[3].contains("ae-3"), "{block}");
}

#[test]
fn rw_u2_relay_lines_past_the_cap_fold_into_one_summary_line() {
    let marks: Vec<String> = (0..MAX_LINES + 2).map(|n| format!("00000{n:x}")).collect();
    let built: Vec<String> = marks.iter().map(|mark| key(ID, mark)).collect();
    let unread: Vec<&String> = built.iter().collect();
    let sighting = sight(&[], fresh(&unread, &[ID]));
    let block = sighting.block().expect("a change block");
    let lines: Vec<&str> = block.lines().collect();
    assert_eq!(lines.len(), MAX_LINES + 2, "{block}");
    let summary = lines[MAX_LINES + 1];
    assert!(summary.starts_with("+2 more"), "{summary}");
    assert!(
        !summary.contains(" in :") && !summary.contains(" in ,") && !summary.contains(", ,"),
        "a relay item names no empty session: {summary}"
    );
}
