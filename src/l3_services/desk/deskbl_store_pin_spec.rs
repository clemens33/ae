//! `desk set` does not replace or require `desk-backlog`.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the fixture stats and reads the sibling file the product must leave alone"
)]

use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use super::set_with_sync;
use crate::desk::parse_input;
use crate::time::Timestamp;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from(format!("/tmp/ae-deskbl-{}-store-{n}", std::process::id()));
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

fn publish(dir: &Path) {
    fs::write(dir.join("events.jsonl"), b"desk\n").expect("journal");
    let items = parse_input(b"DECIDE\nD1 | urgent\n").expect("one decide item");
    let now = Timestamp::parse("2026-11-20T08:40:12Z").expect("stamp");
    set_with_sync(dir, items, now, "boss", |_| Ok(())).expect("desk set");
}

#[test]
fn desk_set_keeps_the_backlog_files_bytes_and_inode() {
    let dir = Scratch::new();
    let sidecar = dir.0.join("desk-backlog");
    fs::write(&sidecar, b"leave-me\n").expect("sidecar");
    let before = fs::metadata(&sidecar).expect("stat");
    let identity = (before.dev(), before.ino());
    publish(&dir.0);
    let after = fs::metadata(&sidecar).expect("stat after set");
    assert_eq!((after.dev(), after.ino()), identity);
    assert_eq!(fs::read(&sidecar).expect("bytes"), b"leave-me\n");
}

#[test]
fn desk_set_succeeds_when_desk_backlog_is_a_directory() {
    let dir = Scratch::new();
    fs::create_dir(dir.0.join("desk-backlog")).expect("sidecar directory");
    publish(&dir.0);
    assert!(dir.0.join("desk-record").is_file());
}
