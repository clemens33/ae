//! An identical backlog set syncs before it answers, and it does not touch desk-record.
//!
//! Frozen by deskbl-spec. Compiles once `set_backlog_with_sync` and `render_backlog` exist.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the fixture stats the main record and injects the directory sync"
)]

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::PathBuf;

use super::{render_backlog, set_backlog_with_sync};
use crate::desk::backlog;
use crate::time::Timestamp;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from(format!("/tmp/ae-deskbl-{}-blog-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).expect("scratch");
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_identical_backlog_set_syncs_once_and_a_failed_sync_is_unconfirmed() {
    let dir = Scratch::new();
    let main = dir.0.join("desk-record");
    fs::write(
        &main,
        b"ae-desk 1\nupdated 2026-11-20T08:40:12Z\nD1\turgent\n",
    )
    .expect("main");
    fs::write(dir.0.join("events.jsonl"), b"desk\n").expect("journal");
    let before = fs::metadata(&main).expect("stat");
    let identity = (before.dev(), before.ino());
    let drafts = backlog::parse_input(b"BACKLOG\nB4 | (was D17) Ship later\n").expect("drafts");
    let now = Timestamp::parse("2026-11-20T08:40:12Z").expect("now");
    let mut calls = 0_u8;
    set_backlog_with_sync(&dir.0, drafts.clone(), now, "boss", |_| {
        calls += 1;
        Ok(())
    })
    .expect("first publish");
    assert_eq!(calls, 1);
    let mut calls = 0_u8;
    let again = set_backlog_with_sync(&dir.0, drafts.clone(), now, "boss", |_| {
        calls += 1;
        Ok(())
    });
    assert_eq!(calls, 1, "an identical retry syncs once");
    let outcome = render_backlog(&again, 1);
    assert_eq!(outcome.code, 0);
    assert!(
        !outcome.stderr.contains("UNCONFIRMED"),
        "{}",
        outcome.stderr
    );
    let mut calls = 0_u8;
    let result = set_backlog_with_sync(&dir.0, drafts, now, "boss", |_| {
        calls += 1;
        Err(io::Error::other("fixture directory sync failed"))
    });
    assert_eq!(calls, 1, "an identical set still syncs");
    let outcome = render_backlog(&result, 1);
    assert_eq!(outcome.code, 2);
    assert!(outcome.stdout.is_empty());
    assert!(
        outcome.stderr.starts_with("desk backlog set UNCONFIRMED:"),
        "{}",
        outcome.stderr
    );
    let after = fs::metadata(&main).expect("stat after");
    assert_eq!((after.dev(), after.ino()), identity);
    assert_eq!(
        fs::read(&main).expect("main bytes"),
        b"ae-desk 1\nupdated 2026-11-20T08:40:12Z\nD1\turgent\n"
    );
}

#[test]
fn backlog_set_succeeds_when_desk_record_is_a_directory() {
    let dir = Scratch::new();
    fs::create_dir(dir.0.join("desk-record")).expect("main directory");
    let drafts = backlog::parse_input(b"BACKLOG\nB1 | (was D2) parked\n").expect("drafts");
    let now = Timestamp::parse("2026-11-20T08:40:12Z").expect("now");
    set_backlog_with_sync(&dir.0, drafts, now, "boss", |_| Ok(())).expect("backlog set");
    assert!(dir.0.join("desk-record").is_dir());
}
