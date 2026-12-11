//! Regression for the navigator's wip10 BLOCKER: a session id replaced in
//! place, in the same directory, under the same composer lock name, reopens
//! through the SAME [`Recovery`] (`nav-wip10-composer-incarnation.md`).
//!
//! Wired from `src/l5_ui/console.rs` as
//! `#[cfg(test)] #[path = "console/recovery_spec.rs"] mod recovery_spec;`.

use std::path::PathBuf;

use super::submit::Recovery;

const OLD: &str = "session_id=11111111-1111-4111-8111-111111111111\n";
const NEW: &str = "session_id=22222222-2222-4222-8222-222222222222\n";

fn scratch(tag: &str) -> PathBuf {
    let dir = PathBuf::from(format!("/tmp/ae-recovery-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(std::fs::create_dir_all(&dir).is_ok(), "fixture session");
    dir
}

/// The first record's caller Arc is dropped; only `session_id` changes, in
/// the directory that stays; the same process instance reopens it. Before
/// the fix the queue's registry still held the stale record, so the reopen
/// met this process's own lifetime lock.
#[test]
fn a_session_id_replaced_in_place_reopens_through_the_same_recovery() {
    let dir = scratch("in-place");
    assert!(std::fs::write(dir.join("meta"), OLD).is_ok(), "old meta");
    let mut recovery = Recovery::default();
    let first = recovery
        .record(&dir)
        .unwrap_or_else(|why| panic!("the first incarnation opens: {why}"));
    assert_eq!(
        first.is_current(),
        Some(true),
        "the first record is current"
    );
    drop(first);

    assert!(
        std::fs::write(dir.join("meta"), NEW).is_ok(),
        "new meta in place"
    );
    let second = recovery
        .record(&dir)
        .unwrap_or_else(|why| panic!("the same Recovery reopens the new incarnation: {why}"));
    assert_eq!(second.is_current(), Some(true), "the new record is current");
    assert!(
        second.publish(b"@lead new incarnation").is_ok(),
        "the new record passes the mutation-time incarnation proof"
    );
    let again = recovery
        .record(&dir)
        .unwrap_or_else(|why| panic!("a current record is reused: {why}"));
    assert!(
        std::sync::Arc::ptr_eq(&second, &again),
        "a current record is not reopened"
    );
    drop((second, again));
    drop(recovery);
    let _ = std::fs::remove_dir_all(&dir);
}
