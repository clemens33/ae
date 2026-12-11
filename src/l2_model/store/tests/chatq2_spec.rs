#![allow(clippy::unwrap_used, reason = "a failed store fixture stops the test")]

use super::scratch;
use crate::store::{CONSOLE_DRAFT, Consumed, DraftRecord, with_before_rename};

#[test]
fn a_lost_legacy_rename_finishes_this_claim_without_using_the_next_record() {
    let dir = scratch("chatq2-lost-rename");
    let orphan = "00000000-0064-7000-8000-000000000001";
    let writer = "00000000-0065-7000-8000-000000000001";
    let own = dir.join(format!("{CONSOLE_DRAFT}.{writer}"));
    let legacy = dir.join(CONSOLE_DRAFT);
    let next = dir.join(format!("{CONSOLE_DRAFT}.{orphan}"));
    std::fs::write(&legacy, b"earlier legacy line").unwrap();
    DraftRecord::open(&dir, orphan)
        .unwrap()
        .publish(b"@colead next line")
        .unwrap();
    let record = DraftRecord::open(&dir, writer).unwrap();

    let removed = legacy.clone();
    let destination = own.clone();
    let outcome = with_before_rename(
        move |src, dst| {
            assert_eq!(src, removed);
            assert_eq!(dst, destination);
            std::fs::remove_file(src).unwrap();
        },
        || record.claim_next(),
    );
    let own_absent = !own.exists();
    let next_bytes = std::fs::read(&next);
    let claimed = record.claim_next().unwrap();
    if let Some(claim) = &claimed {
        assert_eq!(record.consume(claim).unwrap(), Consumed::Done);
    }
    record.retire().unwrap();
    std::fs::remove_dir_all(dir).unwrap();

    assert!(matches!(outcome, Ok(None)), "{outcome:?}");
    assert!(own_absent, "claimant must not recreate the lost source");
    assert_eq!(next_bytes.unwrap(), b"@colead next line");
    assert_eq!(claimed.unwrap().bytes, b"@colead next line");
}
