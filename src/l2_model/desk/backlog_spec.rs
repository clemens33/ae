//! Acceptance for the `desk-backlog` grammar and stamps.
//!
//! Frozen by deskbl-spec. These calls compile once `super::backlog` exports the
//! API named in spec.md. On the base they do not compile.

#![allow(
    clippy::expect_used,
    reason = "failed acceptance fixtures need a label"
)]

use super::backlog::{self, Backlog, Id, Item};
use crate::time::Timestamp;

fn item(number: u8, since: &str, text: &str) -> Item {
    Item {
        id: Id { number },
        since: Timestamp::parse(since).expect("stamp"),
        text: text.to_owned(),
        links: Vec::new(),
    }
}

#[test]
fn backlog_input_round_trips_without_a_date_and_stores_the_stamp() {
    let drafts =
        backlog::parse_input(b"BACKLOG\nB4 | (was D17) Ship later | https://example.test/parked\n")
            .expect("backlog input");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].id.to_string(), "B4");
    assert_eq!(drafts[0].text, "(was D17) Ship later");
    let shown = backlog::render_input(&drafts);
    assert!(shown.contains("B4 | (was D17) Ship later | https://example.test/parked\n"));
    assert!(!shown.contains("2026-"));
    assert_eq!(
        backlog::parse_input(shown.as_bytes()).expect("show then set"),
        drafts
    );
    let now = Timestamp::parse("2026-11-20T08:40:12Z").expect("now");
    let stamped = backlog::stamp(None, &drafts, now);
    assert_eq!(stamped[0].since, now);
    let stored = backlog::encode(&Backlog {
        items: stamped.clone(),
    });
    let text = String::from_utf8(stored.clone()).expect("utf-8");
    assert!(text.starts_with("ae-desk-backlog 1\n"));
    assert!(
        text.contains(
            "B4\t2026-11-20T08:40:12Z\t(was D17) Ship later\thttps://example.test/parked\n"
        )
    );
    assert_eq!(backlog::parse(&stored).expect("stored").items, stamped);
}

#[test]
fn a_kept_id_keeps_its_stamp_and_a_returning_id_gets_a_new_one() {
    let now = Timestamp::parse("2026-11-20T08:40:12Z").expect("now");
    let later = Timestamp::parse("2026-12-01T00:00:00Z").expect("later");
    let original = backlog::parse_input(b"BACKLOG\nB4 | (was D17) Ship later\n").expect("first");
    let first = backlog::stamp(None, &original, now);
    let record = Backlog { items: first };
    let edited = backlog::parse_input(b"BACKLOG\nB4 | (was D17) Ship later today\n").expect("edit");
    let kept = backlog::stamp(Some(&record), &edited, later);
    assert_eq!(kept[0].since, now);
    assert_eq!(kept[0].text, "(was D17) Ship later today");
    let again = backlog::stamp(Some(&Backlog { items: Vec::new() }), &original, later);
    assert_eq!(again[0].since, later);
    let mut shifted = kept.clone();
    shifted[0].since = later;
    assert!(backlog::diff(&kept, &shifted).is_empty());
}

#[test]
fn the_backlog_holds_30_items_and_8192_input_bytes() {
    use std::fmt::Write as _;
    let mut body = String::from("BACKLOG\n");
    for number in 1..=30 {
        writeln!(body, "B{number} | a").expect("item");
    }
    assert!(backlog::parse_input(body.as_bytes()).is_ok(), "30 items");
    body.push_str("B31 | a\n");
    let err = backlog::parse_input(body.as_bytes()).expect_err("item 31");
    assert_eq!(err.why, "BACKLOG holds more than 30 items");
    assert_eq!(err.line, 32);
    let mut over = b"BACKLOG\n".to_vec();
    over.resize(8193, b'x');
    let err = backlog::parse_input(&over).expect_err("8193 bytes");
    assert_eq!(err.line, 0);
    assert_eq!(err.why, "the input is longer than 8192 bytes");
}

#[test]
fn bad_backlog_ids_are_refused() {
    for data in [
        "BACKLOG\nB01 | x\n",
        "BACKLOG\nB0 | x\n",
        "BACKLOG\nB100 | x\n",
        "BACKLOG\nD1 | x\n",
    ] {
        let err = backlog::parse_input(data.as_bytes()).expect_err(data);
        assert_eq!(err.line, 2, "{data}");
        assert_eq!(err.why, "neither a heading nor an item id", "{data}");
    }
}

#[test]
fn the_journal_summary_names_ids_and_not_the_stamp() {
    let old = vec![
        item(1, "2026-11-02T00:00:00Z", "stay"),
        item(2, "2026-11-02T00:00:00Z", "gone"),
    ];
    let new = vec![
        item(1, "2026-11-02T00:00:00Z", "stay edited"),
        item(4, "2026-12-01T00:00:00Z", "added"),
    ];
    let summary = backlog::summary(&old, &new);
    assert_eq!(summary, "backlog +B4 -B2 ~B1 (2 items)");
    assert!(!summary.contains("2026"));
}
