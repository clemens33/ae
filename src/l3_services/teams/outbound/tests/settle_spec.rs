//! The settlement of a row and of an opening, and the cursor writers, answered
//! directly: which state proves a row passed, which state proves nothing yet,
//! when a late row of a replaced log is recorded, and what a compare-under-lock
//! cursor write keeps.
//!
//! Oracle: the outbound design (a cursor moves only past the row it waits at,
//! on the log that is still there, with the bytes that were read; a settled
//! mark is recorded once and the newest sixteen are kept; a cursor write
//! replaces only the cursor it expected). All names and identifiers are
//! synthetic.

use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::PathBuf;

use crate::l3_services::teams::decide::{DecideSettled, settle_decide};
use crate::teams::CURSOR_FILE;

use super::super::state::{
    Cursor, CursorRead, MAX_SETTLED, Settled, parse_cursor, read_cursor, swap_cursor, write_cursor,
};
use super::super::{RowOccurrence, RowSettled, RowSettlement, Target, line_hash, settle_row};
use super::fixture::{ALPHA_SID, BASE_TIME, Scratch, append_chat, make_session};

const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// One session directory with a log of `count` chat rows.
struct Log {
    scratch: Scratch,
    dir: PathBuf,
    inode: u64,
    /// The start, the end and the hash of each raw line.
    rows: Vec<(u64, u64, String)>,
}

impl Log {
    fn new(tag: &str, count: i64) -> Self {
        let scratch = Scratch::new(tag);
        let session = make_session(&scratch.root, "alpha", ALPHA_SID, false);
        for n in 0..count {
            append_chat(&session.dir, BASE_TIME + n, "lead", &format!("row {n}"));
        }
        let log = session.dir.join(crate::store::EVENTS);
        let bytes = fs::read(&log).expect("read log");
        let mut rows = Vec::new();
        let mut start = 0;
        for (at, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' {
                let end = at + 1;
                rows.push((
                    u64::try_from(start).expect("start"),
                    u64::try_from(end).expect("end"),
                    line_hash(&bytes[start..end]),
                ));
                start = end;
            }
        }
        assert_eq!(rows.len(), usize::try_from(count).expect("count"));
        let inode = fs::metadata(&log).expect("log meta").ino();
        Self {
            dir: session.dir,
            scratch,
            inode,
            rows,
        }
    }

    fn cursor_path(&self) -> PathBuf {
        self.dir.join(CURSOR_FILE)
    }

    fn write_generation(&self, generation: u64) {
        let dir = self.scratch.state.join("targets").join(DIGEST);
        fs::create_dir_all(dir).expect("target directory");
        let target = Target::new(&self.scratch.state, DIGEST);
        assert!(target.set_generation(generation).is_ok(), "generation");
    }

    /// A cursor of this log at `offset`, generation one, nothing settled.
    fn cursor_at(&self, offset: u64) -> Cursor {
        Cursor {
            generation: 1,
            inode: self.inode,
            offset,
            anchor: None,
            settled: Vec::new(),
        }
    }

    fn put(&self, cursor: &Cursor) {
        write_cursor(&self.cursor_path(), DIGEST, cursor).expect("write cursor");
    }

    fn cursor_text(&self) -> String {
        fs::read_to_string(self.cursor_path()).unwrap_or_default()
    }

    /// The row `index` as the log holds it, made under generation one.
    fn row(&self, index: usize) -> RowSettlement {
        self.row_of(index, 1, self.inode)
    }

    fn row_of(&self, index: usize, generation: u64, inode: u64) -> RowSettlement {
        let (start, end, hash) = self.rows[index].clone();
        RowSettlement {
            occurrence: RowOccurrence {
                meta_dir: self.dir.clone(),
                session_id: ALPHA_SID.to_owned(),
                generation,
                inode,
                start,
                end,
            },
            line_hash: hash,
        }
    }

    fn settle(&self, row: &RowSettlement) -> RowSettled {
        settle_row(&self.scratch.state, DIGEST, row).expect("settle")
    }
}

fn settled_mark(n: u64) -> Settled {
    Settled {
        hash: line_hash(format!("old row {n}\n").as_bytes()),
        inode: 9,
        start: n,
    }
}

#[test]
fn a_row_at_the_cursor_moves_it_past_the_row_and_keeps_the_rest() {
    let log = Log::new("settle-advance", 2);
    log.write_generation(1);
    let mut cursor = log.cursor_at(0);
    cursor.settled = vec![settled_mark(1)];
    log.put(&cursor);

    assert_eq!(log.settle(&log.row(0)), RowSettled::Advanced);
    cursor.offset = log.rows[0].1;
    cursor.anchor = Some(log.rows[0].2.clone());
    assert_eq!(
        read_cursor(&log.cursor_path(), DIGEST),
        CursorRead::Valid(cursor.clone())
    );

    assert_eq!(log.settle(&log.row(1)), RowSettled::Advanced);
    cursor.offset = log.rows[1].1;
    cursor.anchor = Some(log.rows[1].2.clone());
    assert_eq!(
        read_cursor(&log.cursor_path(), DIGEST),
        CursorRead::Valid(cursor)
    );
}

#[test]
fn a_row_the_cursor_is_already_past_is_done_and_the_cursor_stays() {
    let log = Log::new("settle-past", 2);
    log.write_generation(1);
    for offset in [log.rows[0].1, log.rows[1].1] {
        log.put(&log.cursor_at(offset));
        let before = log.cursor_text();
        assert_eq!(log.settle(&log.row(0)), RowSettled::Done, "offset {offset}");
        assert_eq!(log.cursor_text(), before, "the cursor stays");
    }
}

#[test]
fn a_cursor_of_another_log_never_proves_a_row_passed() {
    let log = Log::new("settle-other-log", 2);
    log.write_generation(1);
    let mut cursor = log.cursor_at(log.rows[1].1);
    cursor.inode = log.inode + 1;
    log.put(&cursor);
    let before = log.cursor_text();

    // The log is still the row's log, so the cursor of another log waits.
    assert_eq!(log.settle(&log.row(0)), RowSettled::Retry);
    assert_eq!(log.cursor_text(), before, "the cursor stays");
}

#[test]
fn a_cursor_not_at_the_row_never_moves() {
    let log = Log::new("settle-not-at-row", 2);
    log.write_generation(1);
    log.put(&log.cursor_at(0));
    let before = log.cursor_text();

    assert_eq!(
        log.settle(&log.row(1)),
        RowSettled::Retry,
        "row two, cursor at one"
    );
    assert_eq!(log.cursor_text(), before, "the cursor stays");
}

#[test]
fn a_row_whose_bytes_changed_is_done_and_the_cursor_stays() {
    let log = Log::new("settle-changed", 1);
    log.write_generation(1);
    log.put(&log.cursor_at(0));
    let before = log.cursor_text();
    let mut row = log.row(0);
    row.line_hash = line_hash(b"another line\n");

    assert_eq!(log.settle(&row), RowSettled::Done);
    assert_eq!(log.cursor_text(), before, "the cursor stays");
}

#[test]
fn a_row_span_past_the_end_of_the_log_is_never_a_short_read() {
    let log = Log::new("settle-span", 1);
    log.write_generation(1);
    log.put(&log.cursor_at(0));
    let before = log.cursor_text();
    // The hash is the one of the bytes the log does hold, but the span asks for
    // more bytes than the log has: those bytes are not the row.
    let mut row = log.row(0);
    row.occurrence.end += 16;

    assert_eq!(log.settle(&row), RowSettled::Done);
    assert_eq!(log.cursor_text(), before, "the cursor stays");
}

#[test]
fn a_session_directory_that_is_gone_has_nothing_left_to_settle() {
    let log = Log::new("settle-gone", 1);
    log.write_generation(1);
    let mut row = log.row(0);
    row.occurrence.meta_dir = log.scratch.root.join("vanished");

    assert_eq!(log.settle(&row), RowSettled::Done);
}

#[test]
fn a_session_directory_that_cannot_be_looked_at_is_tried_again() {
    let log = Log::new("settle-unlooked", 1);
    log.write_generation(1);
    // A path below a regular file fails with an error that is not "not found".
    let mut row = log.row(0);
    row.occurrence.meta_dir = log.dir.join(crate::store::EVENTS).join("below");

    assert_eq!(log.settle(&row), RowSettled::Retry);
}

#[test]
fn a_generation_that_differs_settles_nothing() {
    let log = Log::new("settle-generation", 1);
    log.write_generation(2);
    let mut cursor = log.cursor_at(0);
    cursor.generation = 2;
    log.put(&cursor);
    let before = log.cursor_text();

    // The row was made under generation one: nothing is left to settle.
    assert_eq!(log.settle(&log.row(0)), RowSettled::Done);
    assert_eq!(log.cursor_text(), before);

    // The row is of the current generation, the cursor is of an older one: the
    // state cannot prove anything yet.
    let current = log.row_of(0, 2, log.inode);
    let mut stale = log.cursor_at(0);
    stale.generation = 1;
    log.put(&stale);
    let before = log.cursor_text();
    assert_eq!(log.settle(&current), RowSettled::Retry);
    assert_eq!(log.cursor_text(), before);
}

#[test]
fn a_late_row_of_a_replaced_log_is_recorded_once() {
    let log = Log::new("settle-recorded", 1);
    log.write_generation(1);
    let mut cursor = log.cursor_at(0);
    let late = log.row_of(0, 1, log.inode + 1000);
    log.put(&cursor);

    assert_eq!(log.settle(&late), RowSettled::Recorded);
    cursor.settled = vec![Settled {
        hash: late.line_hash.clone(),
        inode: log.inode + 1000,
        start: late.occurrence.start,
    }];
    assert_eq!(
        read_cursor(&log.cursor_path(), DIGEST),
        CursorRead::Valid(cursor)
    );
    let before = log.cursor_text();

    assert_eq!(log.settle(&late), RowSettled::Done, "recorded once");
    assert_eq!(log.cursor_text(), before);
}

#[test]
fn the_settled_marks_keep_the_newest_sixteen() {
    let log = Log::new("settle-sixteen", 1);
    log.write_generation(1);
    let late = log.row_of(0, 1, log.inode + 1000);
    let newest = Settled {
        hash: late.line_hash.clone(),
        inode: log.inode + 1000,
        start: late.occurrence.start,
    };
    let kept = u64::try_from(MAX_SETTLED).expect("limit");

    // Fifteen marks and one more make sixteen: none is dropped.
    let mut cursor = log.cursor_at(0);
    cursor.settled = (1..kept).map(settled_mark).collect();
    log.put(&cursor);
    assert_eq!(log.settle(&late), RowSettled::Recorded);
    let mut expected = cursor.settled.clone();
    expected.push(newest.clone());
    cursor.settled = expected;
    assert_eq!(
        read_cursor(&log.cursor_path(), DIGEST),
        CursorRead::Valid(cursor)
    );

    // Sixteen marks and one more: the oldest goes, the newest is last.
    let mut cursor = log.cursor_at(0);
    cursor.settled = (1..=kept).map(settled_mark).collect();
    log.put(&cursor);
    assert_eq!(log.settle(&late), RowSettled::Recorded);
    let mut expected: Vec<Settled> = cursor.settled.iter().skip(1).cloned().collect();
    expected.push(newest);
    cursor.settled = expected;
    assert_eq!(
        read_cursor(&log.cursor_path(), DIGEST),
        CursorRead::Valid(cursor)
    );
}

#[test]
fn a_cursor_text_with_a_bad_anchor_or_settled_line_is_refused() {
    let hash = "ab".repeat(32);
    let text = |anchor: &str, settled: &str| {
        format!("ae-teams-outbound-v1 {DIGEST} 1 5 7 {anchor}\n{settled}")
    };
    let line = format!("settled {hash} 9:3\n");

    let good = parse_cursor(&text(&hash, &line), DIGEST).expect("a sound cursor parses");
    assert_eq!(
        (good.anchor.as_deref(), good.settled.len()),
        (Some(hash.as_str()), 1)
    );
    assert!(
        parse_cursor(&text("-", ""), DIGEST).is_some(),
        "no anchor is sound"
    );

    let upper = "AB".repeat(32);
    let short = &hash[..63];
    for (what, anchor) in [
        ("a short anchor", short),
        ("an upper-case anchor", upper.as_str()),
        ("a word", "not-a-digest"),
    ] {
        assert_eq!(parse_cursor(&text(anchor, ""), DIGEST), None, "{what}");
    }
    let bad_lines = [
        ("a short hash", format!("settled {short} 9:3\n")),
        ("an upper-case hash", format!("settled {upper} 9:3\n")),
        ("an extra word", format!("settled {hash} 9:3 more\n")),
        (
            "a short hash and an extra word",
            format!("settled {short} 9:3 more\n"),
        ),
    ];
    for (what, bad) in bad_lines {
        assert_eq!(parse_cursor(&text("-", &bad), DIGEST), None, "{what}");
    }
}

#[test]
fn a_cursor_write_is_durable_and_reads_back() {
    let log = Log::new("write-cursor", 1);
    let mut cursor = log.cursor_at(7);
    cursor.anchor = Some(log.rows[0].2.clone());
    cursor.settled = vec![settled_mark(3)];

    assert_eq!(read_cursor(&log.cursor_path(), DIGEST), CursorRead::Absent);
    log.put(&cursor);
    let (anchor, mark) = (&log.rows[0].2, settled_mark(3));
    let text = format!(
        "ae-teams-outbound-v1 {DIGEST} 1 {} 7 {anchor}\nsettled {} 9:3\n",
        log.inode, mark.hash
    );
    assert_eq!(log.cursor_text(), text, "the tagged cursor text");
    assert_eq!(
        read_cursor(&log.cursor_path(), DIGEST),
        CursorRead::Valid(cursor)
    );
}

#[test]
fn a_swap_replaces_only_the_cursor_it_expected() {
    let log = Log::new("swap-cursor", 1);
    let path = log.cursor_path();
    let (first, second, third) = (log.cursor_at(1), log.cursor_at(2), log.cursor_at(3));

    // Nothing there and nothing expected: written. Something expected: not made.
    assert!(!swap_cursor(&path, DIGEST, Some(&first), &second).expect("swap"));
    assert_eq!(
        read_cursor(&path, DIGEST),
        CursorRead::Absent,
        "no cursor made"
    );
    assert!(swap_cursor(&path, DIGEST, None, &first).expect("swap"));
    assert_eq!(read_cursor(&path, DIGEST), CursorRead::Valid(first.clone()));

    // A cursor is there and none was expected: it stays.
    assert!(!swap_cursor(&path, DIGEST, None, &second).expect("swap"));
    assert_eq!(read_cursor(&path, DIGEST), CursorRead::Valid(first.clone()));

    // Another cursor is there: it stays. The expected one is there: replaced.
    assert!(!swap_cursor(&path, DIGEST, Some(&second), &third).expect("swap"));
    assert_eq!(read_cursor(&path, DIGEST), CursorRead::Valid(first.clone()));
    assert!(swap_cursor(&path, DIGEST, Some(&first), &second).expect("swap"));
    assert_eq!(read_cursor(&path, DIGEST), CursorRead::Valid(second));
}

#[test]
fn an_opening_joins_the_told_set_once_and_only_while_the_state_proves_it() {
    let scratch = Scratch::new("settle-decide");
    let state = scratch.state.clone();
    let key = format!("{ALPHA_SID}:D1:{BASE_TIME}:0123456789abcdef:1");
    let told = state.join(crate::teams::TOLD_FILE);
    fs::create_dir_all(state.join("targets").join(DIGEST)).expect("target directory");
    let target = Target::new(&state, DIGEST);

    // No generation file once progress exists: nothing is proved.
    let settle = |generation: u64| settle_decide(&state, DIGEST, &key, generation).expect("settle");
    assert_eq!(settle(1), DecideSettled::Retry);
    assert!(!told.exists(), "nothing told");

    // An opening of another generation has nothing left to settle.
    assert!(target.set_generation(3).is_ok());
    assert_eq!(settle(2), DecideSettled::Done);
    assert!(!told.exists(), "nothing told");

    // The current generation: told once.
    assert_eq!(settle(3), DecideSettled::Told);
    let text = fs::read_to_string(&told).expect("told set");
    assert!(text.lines().any(|line| line == key));
    assert_eq!(settle(3), DecideSettled::Done, "told once");
    assert_eq!(fs::read_to_string(&told).expect("told set"), text);

    // A told set of an older generation is not this generation's.
    assert!(target.set_generation(4).is_ok());
    assert_eq!(settle(4), DecideSettled::Retry);
    assert_eq!(fs::read_to_string(&told).expect("told set"), text);

    // A damaged told set proves nothing either.
    assert!(target.set_generation(3).is_ok());
    fs::write(&told, "not a told set\n").expect("damage");
    assert_eq!(settle(3), DecideSettled::Retry);
}
