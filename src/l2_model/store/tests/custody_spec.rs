//! The driver's custody tests for the slice's store additions:
//! [`DraftRecord::dir`], [`DraftRecord::publish_if_empty`] and
//! [`DraftRecord::claim_own`], each from its documented contract. They answer
//! survivors of the slice's mutation run.
//!
//! Wired from `src/l2_model/store.rs` as
//! `#[cfg(test)] #[path = "store/tests/custody_spec.rs"] mod custody_spec;`.

use std::path::{Path, PathBuf};

use super::{CONSOLE_DRAFT_CAP, Consumed, DraftRecord, SourceRead};

const ME: &str = "00000000-0070-7000-8000-000000000001";

fn session(tag: &str) -> PathBuf {
    let dir = PathBuf::from(format!("/tmp/ae-custody-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(std::fs::create_dir_all(&dir).is_ok(), "fixture session");
    dir
}

fn opened(dir: &Path) -> DraftRecord {
    DraftRecord::open(dir, ME).unwrap_or_else(|why| panic!("open the own record: {why}"))
}

/// The own record's bytes; an absent record reads as none.
fn own(record: &DraftRecord) -> Vec<u8> {
    match record.own() {
        Ok(SourceRead::Ready(bytes)) => bytes,
        Ok(SourceRead::Absent) => Vec::new(),
        other => panic!("own read: {other:?}"),
    }
}

#[test]
fn a_record_names_the_session_directory_it_lives_in() {
    let dir = session("dir");
    let record = opened(&dir);
    assert_eq!(record.dir(), Some(dir.clone()));
    drop(record);
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Publish `bytes` only while this instance's own record is absent or empty":
/// a held line is never overwritten.
#[test]
fn publish_if_empty_fills_only_an_absent_or_empty_record() {
    let dir = session("if-empty");
    let record = opened(&dir);
    assert!(
        matches!(record.publish_if_empty(b"first"), Ok(true)),
        "absent"
    );
    assert_eq!(own(&record), b"first");
    assert!(
        matches!(record.publish_if_empty(b"second"), Ok(false)),
        "a held line"
    );
    assert_eq!(own(&record), b"first", "the held line stays");
    assert!(record.publish(b"").is_ok(), "an empty record");
    assert!(
        matches!(record.publish_if_empty(b"third"), Ok(true)),
        "empty"
    );
    assert_eq!(own(&record), b"third");
    drop(record);
    let _ = std::fs::remove_dir_all(&dir);
}

/// "A draft over the cap" is refused: the cap itself still fits.
#[test]
fn publish_if_empty_takes_the_cap_and_refuses_one_byte_over() {
    let dir = session("if-empty-cap");
    let record = opened(&dir);
    let cap = usize::try_from(CONSOLE_DRAFT_CAP).unwrap_or(usize::MAX);
    let at_cap = vec![b'a'; cap];
    assert!(
        matches!(record.publish_if_empty(&at_cap), Ok(true)),
        "a draft of exactly the cap"
    );
    assert_eq!(own(&record).len(), cap);
    assert!(record.clear().is_ok(), "clear");
    let over = vec![b'a'; cap + 1];
    match record.publish_if_empty(&over) {
        Err(why) => assert_eq!(why.kind(), std::io::ErrorKind::InvalidInput),
        Ok(published) => panic!("a draft over the cap was taken: {published}"),
    }
    assert!(own(&record).is_empty(), "nothing over the cap is written");
    drop(record);
    let _ = std::fs::remove_dir_all(&dir);
}

/// "`None` while it holds no line"; "its latest claim is kept; a record with
/// none gets a fresh one". Generation 0 is no claim (a consume resets to it),
/// so a fresh claim is never 0, and a spent claim never consumes a later one
/// of equal bytes ("two claims of equal bytes differ").
#[test]
fn claim_own_claims_only_a_held_line_keeps_its_claim_and_a_spent_one_stays_spent() {
    let dir = session("claim-own");
    let record = opened(&dir);
    assert!(matches!(record.claim_own(), Ok(None)), "absent");
    assert!(record.publish(b"").is_ok(), "an empty record");
    assert!(matches!(record.claim_own(), Ok(None)), "empty");

    let line = b"@lead kept line".to_vec();
    assert!(record.publish(&line).is_ok(), "a held line");
    let first = match record.claim_own() {
        Ok(Some(claim)) => claim,
        other => panic!("a held line is claimed: {other:?}"),
    };
    assert_eq!(first.bytes, line);
    assert_ne!(first.generation, 0, "a fresh claim is a claim");
    assert!(
        matches!(record.claim_own(), Ok(Some(ref again)) if *again == first),
        "the latest claim is kept"
    );
    assert!(matches!(record.consume(&first), Ok(Consumed::Done)));
    assert!(own(&record).is_empty(), "the consumed line is gone");

    assert!(record.publish(&line).is_ok(), "the same bytes again");
    let second = match record.claim_own() {
        Ok(Some(claim)) => claim,
        other => panic!("the new line is claimed: {other:?}"),
    };
    assert_ne!(second, first, "two claims of equal bytes differ");
    assert!(
        matches!(record.consume(&first), Ok(Consumed::Stale)),
        "a spent claim consumes nothing"
    );
    assert_eq!(own(&record), line, "the new line stays");
    assert!(matches!(record.consume(&second), Ok(Consumed::Done)));
    drop(record);
    let _ = std::fs::remove_dir_all(&dir);
}
