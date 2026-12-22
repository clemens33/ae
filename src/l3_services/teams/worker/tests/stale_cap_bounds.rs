//! Driver tests at the bounds the stale growth acceptance leaves open: a file
//! of exactly the cap is within it and stays, one byte more is not, and an
//! older scan file of a fresh window keeps its candidates.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use crate::json::Value;
use crate::teams::parse_scan;

use super::super::store::append_capped;
use super::fixture::Scratch;

const CAP: u64 = 16;

fn line(bytes: usize) -> String {
    format!("{}\n", "x".repeat(bytes - 1))
}

#[test]
fn a_line_of_exactly_the_cap_is_written_and_one_byte_more_is_not() {
    let scratch = Scratch::new("cap-line");
    let log = scratch.root.join("log");
    append_capped(&log, &line(16), CAP).expect("append");
    assert_eq!(fs::read_to_string(&log).expect("log"), line(16));
    let other = scratch.root.join("other");
    append_capped(&other, &line(17), CAP).expect("skip");
    assert!(!other.exists(), "a line over the cap is not written");
}

#[test]
fn an_archive_of_exactly_the_cap_stays_and_one_byte_more_is_removed() {
    let scratch = Scratch::new("cap-archive");
    let log = scratch.root.join("log");
    let archive = scratch.root.join("log.1");
    fs::write(&archive, line(16)).expect("full archive");
    append_capped(&log, "a\n", CAP).expect("append");
    assert_eq!(fs::read_to_string(&archive).expect("kept"), line(16));
    fs::write(&archive, line(17)).expect("oversized archive");
    append_capped(&log, "b\n", CAP).expect("append");
    assert!(!archive.exists(), "an archive over the cap is removed");
    assert_eq!(fs::read_to_string(&log).expect("log"), "a\nb\n");
}

#[test]
fn an_over_cap_line_still_removes_oversized_regular_logs() {
    let scratch = Scratch::new("cap-clean");
    let log = scratch.root.join("log");
    let archive = scratch.root.join("log.1");
    fs::write(&log, line(20)).expect("oversized log");
    fs::write(&archive, line(20)).expect("oversized archive");
    append_capped(&log, &line(17), CAP).expect("skip");
    assert!(!log.exists(), "an oversized log is removed");
    assert!(!archive.exists(), "an oversized archive is removed");
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[test]
fn a_linked_log_or_archive_is_never_moved_counted_or_written() {
    let scratch = Scratch::new("cap-links");
    let outside = scratch.root.join("outside");
    fs::write(&outside, "r\n").expect("referent");
    // The link itself is longer than the cap: its own length is no log size.
    let log = scratch.root.join("linked-log");
    symlink(&outside, &log).expect("log link");
    assert!(append_capped(&log, &line(10), CAP).is_err());
    assert!(is_link(&log), "the linked log stays where it is");
    assert!(!scratch.root.join("linked-log.1").exists());

    let log = scratch.root.join("log");
    let archive = scratch.root.join("log.1");
    fs::write(&log, line(10)).expect("log");
    symlink(&outside, &archive).expect("archive link");
    assert!(append_capped(&log, &line(10), CAP).is_err());
    assert!(is_link(&archive), "the linked archive is not replaced");
    assert_eq!(fs::read_to_string(&log).expect("log"), line(10));
    assert_eq!(fs::read_to_string(&outside).expect("referent"), "r\n");
}

#[test]
fn an_archive_that_cannot_be_classified_refuses_the_append() {
    let scratch = Scratch::new("cap-name");
    // The log has the longest name a directory entry may have, so its
    // archive name is too long for lstat: an error other than absence.
    let log = scratch.root.join("x".repeat(255));
    assert!(append_capped(&log, "a\n", CAP).is_err());
    assert!(
        !log.exists(),
        "nothing is written beside an unclassified archive"
    );
}

#[test]
fn an_older_scan_file_of_a_fresh_window_keeps_its_candidates() {
    let candidate = Value::obj([
        ("nonce", Value::str("abcdefgh-b")),
        ("ids", Value::Arr(vec![Value::str("root-1")])),
    ]);
    let fresh = Value::obj([
        ("scan", Value::Num(3)),
        ("cursor", Value::Null),
        ("pages", Value::Num(0)),
        ("restart_used", Value::Bool(false)),
        ("candidates", Value::Arr(vec![candidate])),
        ("horizon", Value::Num(0)),
        ("last_now", Value::Num(0)),
        ("inflight", Value::Arr(vec![])),
        ("classes", Value::Arr(vec![])),
    ]);
    let text = format!("{}\n", fresh.render());
    let state = parse_scan(&text).expect("v2026.12.93 fresh window");
    assert_eq!(state.candidates.len(), 1, "a fresh window is not restarted");
    assert_eq!(state.pages, 0);
}
