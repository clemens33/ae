//! The backlog in a session directory: what a set writes, journals and leaves
//! alone, and the words the helper speaks for each end of it.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "this test owns and inspects its scratch files"
)]

use std::fs;
use std::path::PathBuf;

use super::{
    BacklogOutcome, ReadError, SetError, read_backlog, render_backlog, render_set,
    set_backlog_with_sync, sync_dir,
};
use crate::desk::backlog::{self, Draft, Id};
use crate::events::Event;
use crate::time::Timestamp;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let id = format!(
            "ae-backlog-store-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        );
        let path = std::env::temp_dir().join(id);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).expect("private state directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn drafts(input: &str) -> Vec<Draft> {
    backlog::parse_input(input.as_bytes()).expect("fixture input")
}

fn set(dir: &Scratch, input: &str, epoch: i64) -> Result<BacklogOutcome, SetError> {
    set_backlog_with_sync(
        &dir.0,
        drafts(input),
        Timestamp::from_epoch(epoch),
        "boss",
        sync_dir,
    )
}

#[test]
fn a_change_journals_ids_only_and_an_identical_retry_journals_nothing() {
    let dir = Scratch::new();
    let ledger = dir.0.join("events.jsonl");
    let first = "BACKLOG\nB4 | (was D17) publish the eastern plan | https://example.test/a\n";
    assert!(matches!(
        set(&dir, first, 1_795_164_012),
        Ok(BacklogOutcome::Changed { total: 1, .. })
    ));
    let journal = fs::read_to_string(&ledger).expect("audit event");
    assert_eq!(journal.lines().count(), 1);
    let event = Event::parse_line(journal.lines().next().expect("line")).expect("event");
    assert_eq!(
        (event.action.as_str(), event.actor.as_str()),
        ("desk", "boss")
    );
    assert_eq!(event.summary.as_deref(), Some("backlog +B4 (1 item)"));
    for text in ["eastern plan", "example.test"] {
        assert!(!journal.contains(text), "audit exposes {text:?}");
    }
    let bytes = fs::read(dir.0.join("desk-backlog")).expect("stored backlog");
    assert!(matches!(
        set(&dir, first, 1_795_164_999),
        Ok(BacklogOutcome::Unchanged)
    ));
    assert_eq!(fs::read_to_string(&ledger).expect("journal"), journal);
    assert_eq!(fs::read(dir.0.join("desk-backlog")).expect("bytes"), bytes);
}

#[test]
fn a_kept_id_keeps_its_date_and_a_new_id_takes_the_clock() {
    let dir = Scratch::new();
    let first = 1_795_164_012;
    let later = first + 86_400;
    set(&dir, "BACKLOG\nB4 | (was D17) plan\n", first).expect("first set");
    let result = set(
        &dir,
        "BACKLOG\nB4 | (was D17) plan today\nB5 | new\n",
        later,
    );
    let Ok(BacklogOutcome::Changed { delta, total }) = result else {
        panic!("a changed backlog: {result:?}");
    };
    assert_eq!(total, 2);
    assert_eq!(delta.added, [Id { number: 5 }]);
    assert_eq!(delta.changed, [Id { number: 4 }]);
    assert!(delta.removed.is_empty());
    let kept = read_backlog(&dir.0).ok().flatten().expect("stored backlog");
    assert_eq!(kept.items[0].since, Timestamp::from_epoch(first));
    assert_eq!(kept.items[1].since, Timestamp::from_epoch(later));
}

#[test]
fn an_empty_backlog_is_stored_and_a_removed_id_that_returns_is_new_again() {
    let dir = Scratch::new();
    let first = 1_795_164_012;
    set(&dir, "BACKLOG\nB1 | a\n", first).expect("first set");
    assert!(matches!(
        set(&dir, "BACKLOG\n", first + 10),
        Ok(BacklogOutcome::Changed { total: 0, .. })
    ));
    let empty = read_backlog(&dir.0).ok().flatten().expect("stored backlog");
    assert!(empty.items.is_empty());
    set(&dir, "BACKLOG\nB1 | a\n", first + 20).expect("returns");
    let back = read_backlog(&dir.0).ok().flatten().expect("stored backlog");
    assert_eq!(back.items[0].since, Timestamp::from_epoch(first + 20));
}

#[test]
fn a_damaged_backlog_is_replaced_and_a_node_that_is_no_file_blocks_the_set() {
    let dir = Scratch::new();
    let path = dir.0.join("desk-backlog");
    fs::write(&path, "ae-desk-backlog 1\nB1\tnot a stamp\ta\n").expect("damaged record");
    assert!(matches!(read_backlog(&dir.0), Err(ReadError::Parse(_))));
    set(&dir, "BACKLOG\nB1 | a\n", 1_795_164_012).expect("a damaged backlog is replaced");
    assert!(read_backlog(&dir.0).ok().flatten().is_some());
    // One byte over 9216, from a literal: the bound is read from the file, not
    // from the constant under test.
    fs::write(&path, vec![b'x'; 9217]).expect("oversize record");
    let Err(ReadError::Parse(why)) = read_backlog(&dir.0) else {
        panic!("an oversize record is no record");
    };
    assert_eq!(why.why, "the record is longer than the stored cap");
    set(&dir, "BACKLOG\nB1 | a\n", 1_795_164_013).expect("an oversize backlog is replaced");
    fs::remove_file(&path).expect("remove the record");
    fs::create_dir(&path).expect("a directory");
    let blocked = set(&dir, "BACKLOG\nB1 | a\n", 1_795_164_014);
    assert!(matches!(
        blocked,
        Err(SetError::Blocked(ReadError::NotRegular))
    ));
    let words = render_backlog(&blocked, 1);
    assert_eq!(words.code, 1);
    assert!(words.stdout.is_empty());
    assert!(
        words
            .stderr
            .starts_with("desk backlog set REFUSED: the stored backlog cannot be replaced:"),
        "{}",
        words.stderr
    );
}

#[test]
fn the_helper_speaks_the_same_words_for_both_records_and_each_names_its_own() {
    let unsynced = Err(SetError::Unsynced("disk".to_owned()));
    let board = render_set(&unsynced.clone().map(|()| super::SetOutcome::Unchanged), 2);
    assert_eq!(
        board.stderr,
        "desk set UNCONFIRMED: the board was replaced (2 items) but its directory entry could not be synced, so it may not survive a crash, and no journal event was written: disk\n"
    );
    let parked = render_backlog(&unsynced.map(|()| BacklogOutcome::Unchanged), 2);
    assert_eq!(parked.code, 2);
    assert_eq!(
        parked.stderr,
        "desk backlog set UNCONFIRMED: the backlog is stored (2 items) but its directory entry could not be synced, so it may not survive a crash, and no journal event was written: disk\n"
    );
    let event = Err(SetError::Event("full".to_owned()));
    let words = render_backlog(&event.map(|()| BacklogOutcome::Unchanged), 3);
    assert_eq!(words.code, 2);
    assert!(
        words
            .stderr
            .starts_with("desk backlog set FAILED AFTER WRITE: the backlog was replaced (3 items)"),
        "{}",
        words.stderr
    );
    let locked = Err(SetError::Lock("held".to_owned()));
    let words = render_backlog(&locked.map(|()| BacklogOutcome::Unchanged), 0);
    assert_eq!(words.code, 1);
    assert_eq!(
        words.stderr,
        "desk backlog set REFUSED: the backlog is locked by another writer: held\n"
    );
}

#[test]
fn the_success_words_name_the_ids_and_the_count() {
    let dir = Scratch::new();
    let written = render_backlog(&set(&dir, "BACKLOG\nB1 | a\nB2 | b\n", 1_795_164_012), 2);
    assert_eq!(written.code, 0);
    assert_eq!(
        written.stdout,
        "desk backlog set: 2 items written (+B1 +B2)\n"
    );
    let same = render_backlog(&set(&dir, "BACKLOG\nB1 | a\nB2 | b\n", 1_795_164_013), 2);
    assert_eq!(same.code, 0);
    assert_eq!(same.stdout, "desk backlog set: unchanged (2 items)\n");
}
