//! The `desk backlog` verbs: their argv, their show, and the order in which a
//! set proves the caller before it touches any input.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "this unit test owns and inspects its scratch files"
)]

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::{input_up_to, parse, run};
use crate::desk::backlog;
use crate::deskstore::set_backlog_with_sync;
use crate::time::Timestamp;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let id = format!("ae-desk-backlog-cmd-{tag}-{}", std::process::id());
        let path = std::env::temp_dir().join(id);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).expect("private scratch directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| (*word).to_owned()).collect()
}

/// A standard input that fails the test when anything reads it.
struct Untouched;

impl Read for Untouched {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("the helper read standard input before it proved the caller");
    }
}

fn helper(dir: &Path, list: &[&str]) -> (u8, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        dir,
        &words(list),
        &mut || None,
        Timestamp::from_epoch(1_795_164_012),
        &mut Untouched,
        &mut out,
        &mut err,
    )
    .expect("writes to memory");
    (
        code,
        String::from_utf8(out).expect("utf-8"),
        String::from_utf8(err).expect("utf-8"),
    )
}

#[test]
fn the_backlog_argv_is_show_or_set_and_anything_else_is_a_usage_error() {
    let parsed = |list: &[&str]| parse(&words(list)).map(|command| format!("{command:?}"));
    assert_eq!(parsed(&["backlog"]).as_deref(), Some("BacklogShow"));
    assert_eq!(parsed(&["backlog", "show"]).as_deref(), Some("BacklogShow"));
    assert_eq!(
        parsed(&["backlog", "set"]).as_deref(),
        Some("BacklogSet(None)")
    );
    assert_eq!(
        parsed(&["backlog", "set", "-"]).as_deref(),
        Some("BacklogSet(None)")
    );
    assert_eq!(
        parsed(&["backlog", "set", "b.txt"]).as_deref(),
        Some("BacklogSet(Some(\"b.txt\"))")
    );
    for refused in [
        &["backlog", "x"][..],
        &["backlog", "show", "x"],
        &["backlog", "set", "a", "b"],
        &["backlog", "set", "-", "x"],
        &["Backlog"],
    ] {
        assert_eq!(parse(&words(refused)), None, "{refused:?}");
    }
}

#[test]
fn the_usage_names_both_backlog_verbs_and_the_order_of_the_move() {
    let dir = Scratch::new("usage");
    let (code, out, err) = helper(&dir.0, &["backlog", "x"]);
    assert_eq!((code, out.as_str()), (2, ""));
    for part in [
        "desk backlog show",
        "desk backlog set [<file>|-]",
        "run `desk set` without it only after that command exits 0",
    ] {
        assert!(err.contains(part), "{err}");
    }
}

#[test]
fn show_prints_no_backlog_set_then_the_input_form_without_dates_and_names_a_damaged_record() {
    let dir = Scratch::new("show");
    assert_eq!(
        helper(&dir.0, &["backlog", "show"]),
        (0, "no backlog set\n".to_owned(), String::new())
    );
    let drafts =
        backlog::parse_input(b"BACKLOG\nB4 | (was D17) Ship later | https://example.test/a\n")
            .expect("input");
    set_backlog_with_sync(
        &dir.0,
        drafts,
        Timestamp::from_epoch(1_795_164_012),
        "boss",
        |_| Ok(()),
    )
    .expect("set");
    let shown = (
        0,
        "BACKLOG\nB4 | (was D17) Ship later | https://example.test/a\n".to_owned(),
        String::new(),
    );
    assert_eq!(helper(&dir.0, &["backlog", "show"]), shown);
    assert_eq!(helper(&dir.0, &["backlog"]), shown);
    assert_eq!(
        helper(&dir.0, &["show"]),
        (0, "no board set\n".to_owned(), String::new()),
        "a stored backlog alone does not show on the board"
    );
    fs::write(dir.0.join("desk-backlog"), "not a record\n").expect("damage it");
    let (code, out, err) = helper(&dir.0, &["backlog", "show"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(
        err.starts_with("desk backlog show: the backlog record is damaged"),
        "{err}"
    );
}

#[test]
fn a_backlog_set_proves_the_caller_before_it_reads_any_input() {
    let dir = Scratch::new("order");
    let (code, out, err) = helper(&dir.0, &["backlog", "set", "-"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.starts_with("desk backlog set REFUSED: "), "{err}");
    assert!(!dir.0.join("desk-backlog").exists());
    assert!(!dir.0.join("desk-record.lock").exists());
}

#[test]
fn the_backlog_input_is_read_to_its_own_cap_and_one_byte_past_it() {
    let dir = Scratch::new("file");
    let path = dir.0.join("backlog.txt");
    let name = path.to_str().expect("path");
    fs::write(&path, vec![b' '; backlog::INPUT_CAP + 1]).expect("one byte over");
    assert_eq!(
        input_up_to(Some(name), &mut Untouched, backlog::INPUT_CAP).map(|bytes| bytes.len()),
        Ok(backlog::INPUT_CAP + 1),
        "the grammar refuses it by name"
    );
    fs::write(&path, vec![b' '; backlog::INPUT_CAP + 2]).expect("two bytes over");
    let long = input_up_to(Some(name), &mut Untouched, backlog::INPUT_CAP)
        .expect_err("over the read bound");
    assert!(long.ends_with("is longer than 8192 bytes"), "{long}");
    let mut endless = io::repeat(b'x');
    let bytes = input_up_to(None, &mut endless, backlog::INPUT_CAP).expect("bounded");
    assert_eq!(bytes.len(), backlog::INPUT_CAP + 1);
}
