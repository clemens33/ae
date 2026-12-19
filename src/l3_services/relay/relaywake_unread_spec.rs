//! relaywake overview-line acceptance: the overview line of the orchestrator's
//! unread relays. N counts unread replies and closures; the ids are distinct,
//! in entry order, at most five, then `+M more`. Nothing unread from a whole
//! read prints no line; nothing proved unread from an incomplete read says so.

#![allow(
    clippy::expect_used,
    reason = "a fixture builds its own entries and states what it expects"
)]

use std::collections::BTreeSet;

use super::{UnreadEntry, UnreadRelays};

fn entry(id: &str, mark: &str) -> UnreadEntry {
    UnreadEntry {
        id: id.to_owned(),
        session: "target".to_owned(),
        mark: mark.to_owned(),
    }
}

fn unread(entries: Vec<UnreadEntry>, incomplete: bool) -> UnreadRelays {
    let claimed_ids: BTreeSet<String> = entries.iter().map(|entry| entry.id.clone()).collect();
    UnreadRelays {
        entries,
        claimed_ids,
        incomplete,
    }
}

#[test]
fn rw_o1_nothing_unread_prints_no_line_only_when_the_read_was_whole() {
    assert_eq!(unread(Vec::new(), false).line(), None);
    assert_eq!(
        unread(Vec::new(), true).line().as_deref(),
        Some("relay replies unread: unknown (incomplete relay evidence)")
    );
}

#[test]
fn rw_o1_one_unread_reply_names_its_id() {
    assert_eq!(
        unread(vec![entry("ae-1", "a1b2c3")], false)
            .line()
            .as_deref(),
        Some("relay replies unread: 1 (ae-1)")
    );
    assert_eq!(
        unread(vec![entry("ae-1", "cancelled")], false)
            .line()
            .as_deref(),
        Some("relay replies unread: 1 (ae-1)")
    );
}

#[test]
fn rw_o1_two_replies_to_one_relay_count_twice_and_name_it_once() {
    let two = unread(
        vec![entry("ae-1", "a1b2c3"), entry("ae-1", "d4e5f6")],
        false,
    );
    assert_eq!(
        two.line().as_deref(),
        Some("relay replies unread: 2 (ae-1)")
    );
}

#[test]
fn rw_o1_more_than_five_ids_fold_into_a_count() {
    let ids = ["ae-1", "ae-2", "ae-3", "ae-4", "ae-5", "ae-6", "ae-7"];
    let entries = ids.iter().map(|id| entry(id, "a1b2c3")).collect();
    assert_eq!(
        unread(entries, false).line().as_deref(),
        Some("relay replies unread: 7 (ae-1, ae-2, ae-3, ae-4, ae-5, +2 more)")
    );
}

#[test]
fn rw_o1_an_incomplete_read_marks_its_count_as_a_lower_bound() {
    assert_eq!(
        unread(vec![entry("ae-1", "a1b2c3")], true)
            .line()
            .as_deref(),
        Some("relay replies unread: 1+? (ae-1)")
    );
}
