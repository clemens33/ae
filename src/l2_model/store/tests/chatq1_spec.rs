//! The real store keeps each draft recoverable and owns its lifetime lock.
#![allow(
    clippy::unwrap_used,
    reason = "fixture and positive-control failures stop the test"
)]

use std::path::Path;

use super::scratch;
use crate::store::{Consumed, DraftRecord};

const A: &str = "00000000-0064-7000-8000-000000000001";
const B: &str = "00000000-0064-7001-8000-000000000001";
const C: &str = "00000000-0064-7002-8000-000000000001";
const WRITER: &str = "00000000-0065-7000-8000-000000000001";
const OTHER_WRITER: &str = "00000000-0065-7001-8000-000000000001";

fn assert_retired(dir: &Path, id: &str) {
    assert!(
        !dir.join(format!("console.draft.{id}")).exists(),
        "draft {id} remains"
    );
    assert!(
        !dir.join(format!("console.draft.{id}.lock")).exists(),
        "lifetime lock for {id} remains"
    );
}

#[test]
fn each_offer_preserves_its_seat_and_skips_live_records_and_other_sessions() {
    let dir = scratch("chatq1-recovery");
    let foreign = dir.join("different-session");
    std::fs::create_dir(&foreign).unwrap();
    DraftRecord::open(&foreign, A)
        .unwrap()
        .publish(b"@elsewhere foreign")
        .unwrap();
    let first = DraftRecord::open(&dir, A).unwrap();
    first.publish(b"@lead first").unwrap();
    DraftRecord::open(&dir, B)
        .unwrap()
        .publish(b"@redirect second")
        .unwrap();
    DraftRecord::open(&dir, C)
        .unwrap()
        .publish(b"@lead third")
        .unwrap();
    let writer = DraftRecord::open(&dir, WRITER).unwrap();

    let claim = writer.claim_next().unwrap().unwrap();
    assert_eq!(claim.bytes, b"@redirect second");
    assert_retired(&dir, B);
    assert!(
        writer.claim_next().unwrap().is_none(),
        "one offer while its bytes remain"
    );
    assert_eq!(writer.consume(&claim).unwrap(), Consumed::Done);

    drop(first);
    let first = writer.claim_next().unwrap().unwrap();
    assert_eq!(first.bytes, b"@lead first");
    assert_retired(&dir, A);
    assert_eq!(writer.consume(&first).unwrap(), Consumed::Done);
    let third = writer.claim_next().unwrap().unwrap();
    assert_eq!(third.bytes, b"@lead third");
    assert_retired(&dir, C);
    assert_eq!(writer.consume(&third).unwrap(), Consumed::Done);
    assert!(writer.claim_next().unwrap().is_none());
    writer.retire().unwrap();
    assert_retired(&dir, WRITER);
    assert_eq!(
        std::fs::read(foreign.join(format!("console.draft.{A}"))).unwrap(),
        b"@elsewhere foreign"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_claim_can_consume_only_its_destination_generation_and_bytes() {
    let dir = scratch("chatq1-claim-identity");
    let line = b"@lead equal bytes";
    for id in [A, B] {
        DraftRecord::open(&dir, id).unwrap().publish(line).unwrap();
    }
    let composer = DraftRecord::open(&dir, WRITER).unwrap();
    let at_first = composer.claim_next().unwrap().unwrap();
    assert_eq!(composer.consume(&at_first).unwrap(), Consumed::Done);
    let at_second = composer.claim_next().unwrap().unwrap();
    assert_eq!(at_first.bytes, at_second.bytes);
    assert_ne!(at_first.generation, at_second.generation);
    assert_eq!(composer.consume(&at_first).unwrap(), Consumed::Stale);
    assert_eq!(std::fs::read(&at_second.record).unwrap(), line);

    let another = DraftRecord::open(&dir, OTHER_WRITER).unwrap();
    another.publish(line).unwrap();
    assert_eq!(another.consume(&at_second).unwrap(), Consumed::Stale);
    assert_eq!(
        std::fs::read(dir.join(format!("console.draft.{OTHER_WRITER}"))).unwrap(),
        line
    );

    composer.publish(b"@other human edit").unwrap();
    assert_eq!(composer.consume(&at_second).unwrap(), Consumed::Stale);
    assert_eq!(
        std::fs::read(&at_second.record).unwrap(),
        b"@other human edit"
    );
    composer.retire().unwrap();
    another.retire().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_publish_and_delete_cuts_define_which_line_survives_a_window_exit() {
    for (tag, published, deleted, recovered) in [
        ("before-publish", false, false, false),
        ("after-publish", true, false, true),
        ("after-submit-before-delete", true, false, true),
        ("after-delete", true, true, false),
    ] {
        let dir = scratch(tag);
        let item = DraftRecord::open(&dir, A).unwrap();
        if published {
            item.publish(b"@lead the accepted line").unwrap();
        }
        if deleted {
            item.retire().unwrap();
        } else {
            drop(item);
        }
        let new_window = DraftRecord::open(&dir, WRITER).unwrap();
        let offer = new_window.claim_next().unwrap();
        assert_eq!(
            offer.as_ref().map(|claim| claim.bytes.as_slice()),
            recovered.then_some(b"@lead the accepted line".as_slice()),
            "{tag}"
        );
        new_window.retire().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn repeated_verified_send_and_discard_leave_no_per_item_lock_files() {
    let dir = scratch("chatq1-lock-custody");
    DraftRecord::open(&dir, WRITER).unwrap().retire().unwrap();
    let entries = || std::fs::read_dir(&dir).unwrap().count();
    let baseline = entries();
    for number in 0..75 {
        let id = format!("00000000-0064-7000-8000-{number:012x}");
        let item = DraftRecord::open(&dir, &id).unwrap();
        item.publish(b"@lead a saved line").unwrap();
        // Once, not in each cycle: an open waits for a held lock before it refuses.
        if number == 0 {
            assert!(
                DraftRecord::open(&dir, &id).is_err(),
                "one holder owns the live lock"
            );
        }
        if number % 2 == 0 {
            item.retire().unwrap();
        } else {
            drop(item);
            let writer = DraftRecord::open(&dir, WRITER).unwrap();
            let claim = writer.claim_next().unwrap().unwrap();
            assert_eq!(writer.consume(&claim).unwrap(), Consumed::Done);
            writer.retire().unwrap();
        }
        assert_retired(&dir, &id);
        assert_eq!(entries(), baseline, "cycle {number}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
