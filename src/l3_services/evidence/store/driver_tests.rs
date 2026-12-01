//! Driver cases of the evidence store (P2a): the clock, the ledger and every publication boundary,
//! through the product's own transaction and serialization. Only the clock, the fetch, the file
//! sync, the directory sync and the rename are handed in.

#![allow(
    clippy::disallowed_methods,
    reason = "tests read back and damage what the store wrote in their own scratch roots"
)]
#![allow(
    clippy::unnecessary_wraps,
    reason = "every scripted answer has the one type the fetch returns"
)]

use std::cell::{Cell as Slot, RefCell};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::super::fetch::{Answer, Failure, Refused};
use super::super::modelsdev::{CELLS_MAX, Cell};
use super::{
    CAP, Clock, DAY, DIR, Damage, Disk, HOUR, Held, Io, LOCK, Outcome, RECORD, RESULT_CAP, Record,
    Refresh, SEND_LIMIT, Step, read, refresh_with, sync_dir,
};

const MATCH: &str = include_str!("../../../../tests/it/profsrc_p2a_spec/fixtures/match.json");
const URL: &str = "http://127.0.0.1:9/models.json";
const PRODUCTION: &str = "https://models.dev/models.json";
const V1: &str = "\"p2a-v1\"";
/// 2026-10-20T00:00:00Z.
const T: i64 = 1_792_454_400;

/// A scratch state root, removed at the end.
struct Root(PathBuf);

impl Root {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = PathBuf::from(format!(
            "/tmp/ae-p2a-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch");
        Self(dir)
    }

    fn dir(&self) -> PathBuf {
        self.0.join(DIR)
    }

    fn record(&self) -> PathBuf {
        self.dir().join(RECORD)
    }

    fn bytes(&self) -> Vec<u8> {
        fs::read(self.record()).expect("record bytes")
    }

    fn held(&self) -> Record {
        match read(&self.0) {
            Held::Record(record) => *record,
            other => panic!("{other:?}"),
        }
    }

    fn mark(&self, mode: u32) {
        fs::set_permissions(self.dir(), fs::Permissions::from_mode(mode)).expect("chmod");
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.dir(), fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.0);
    }
}

type Body = Result<Answer, Refused>;

fn ok(body: &str, etag: Option<&str>) -> Body {
    Ok(Answer::Body {
        body: body.as_bytes().to_vec(),
        etag: etag.map(str::to_owned),
    })
}

fn unchanged(etag: Option<&str>) -> Body {
    Ok(Answer::NotModified {
        etag: etag.map(str::to_owned),
    })
}

fn failed(failure: Failure) -> Body {
    Err(failure.into())
}

fn throttled(after: Option<&str>) -> Body {
    Err(Refused {
        failure: Failure::Throttled,
        retry_after: after.map(str::to_owned),
    })
}

/// What runs when the refresh reaches a step.
type Hook = (Step, Box<dyn Fn()>);

/// Which effect fails, and every effect in order.
#[derive(Default)]
struct Probe {
    /// The directory whose sync fails.
    no_sync: RefCell<Option<PathBuf>>,
    no_file_sync: Slot<bool>,
    no_rename: Slot<bool>,
    /// The reservation lands and every later rename fails.
    only_first_rename: Slot<bool>,
    renames: Slot<usize>,
    seen: RefCell<Vec<String>>,
    lengths: RefCell<Vec<u64>>,
    hook: RefCell<Option<Hook>>,
    /// Runs between a write and its rename, and after a rename, with the count of renames done.
    publishing: RefCell<Option<Publishing>>,
}

type Publishing = Box<dyn Fn(usize, bool)>;

impl Probe {
    fn publishing(&self, staged: bool) {
        if let Some(look) = self.publishing.borrow().as_ref() {
            look(self.renames.get(), staged);
        }
    }

    fn say(&self, what: impl Into<String>) {
        self.seen.borrow_mut().push(what.into());
    }

    fn hooked(step: Step, hook: impl Fn() + 'static) -> Self {
        let probe = Self::default();
        *probe.hook.borrow_mut() = Some((step, Box::new(hook)));
        probe
    }
}

impl Io for Probe {
    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        let name = if dir.ends_with(DIR) {
            "evidence"
        } else {
            "root"
        };
        if self.no_sync.borrow().as_deref() == Some(dir) {
            self.say(format!("sync {name} failed"));
            return Err(io::Error::other("sync refused"));
        }
        self.say(format!("sync {name}"));
        sync_dir(dir)
    }

    fn sync_file(&self, file: &File) -> io::Result<()> {
        self.lengths
            .borrow_mut()
            .push(file.metadata().expect("staged").len());
        if self.no_file_sync.get() {
            self.say("sync file failed");
            return Err(io::Error::other("file sync refused"));
        }
        self.say("sync file");
        file.sync_all()?;
        self.publishing(true);
        Ok(())
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.renames.set(self.renames.get() + 1);
        if self.no_rename.get() || (self.only_first_rename.get() && self.renames.get() > 1) {
            self.say("rename failed");
            return Err(io::Error::other("rename refused"));
        }
        self.say("rename");
        assert!(
            from.exists(),
            "the whole record is staged beside the held one"
        );
        self.publishing(true);
        fs::rename(from, to)?;
        self.publishing(false);
        Ok(())
    }

    fn at(&self, step: Step) {
        self.say(format!("{step:?}"));
        if let Some((at, hook)) = self.hook.borrow().as_ref()
            && *at == step
        {
            hook();
        }
    }
}

fn secs(at: i64) -> Duration {
    Duration::from_secs(at.unsigned_abs())
}

/// One refresh of `root` at `now`, whose GET takes `takes` seconds, and the validator of every GET.
fn ask_for(
    root: &Root,
    url: &str,
    io: &dyn Io,
    now: i64,
    takes: i64,
    answer: Body,
) -> (Refresh, Vec<Option<String>>) {
    asked_at(root, url, io, (secs(now), secs(now + takes)), answer)
}

/// [`ask_for`] by a clock finer than a second: its time before and after the GET.
fn asked_at(
    root: &Root,
    url: &str,
    io: &dyn Io,
    (from, until): (Duration, Duration),
    answer: Body,
) -> (Refresh, Vec<Option<String>>) {
    let at = Slot::new(from);
    let clock = Clock {
        wall: &|| at.get(),
        steady: &|| Duration::ZERO,
    };
    let sent = RefCell::new(Vec::new());
    let done = refresh_with(&root.0, url, io, &clock, |etag| {
        sent.borrow_mut().push(etag.map(str::to_owned));
        at.set(until);
        answer
    });
    (done, sent.into_inner())
}

/// [`ask_for`] of [`URL`] on the real disk: what happened, and whether a GET was made.
fn ask(root: &Root, now: i64, answer: Body) -> (Refresh, bool) {
    let (done, sent) = ask_for(root, URL, &Disk, now, 0, answer);
    (done, sent.len() == 1)
}

#[track_caller]
fn asked(root: &Root, now: i64, answer: Body) -> Outcome {
    match ask(root, now, answer) {
        (
            Refresh::Asked {
                outcome,
                kept: true,
                ..
            },
            true,
        ) => outcome,
        other => panic!("{other:?}"),
    }
}

/// One second before `due` is refused without a write; `due` itself is asked.
#[track_caller]
fn first_due(root: &Root, due: i64) {
    let before = root.bytes();
    let (early, sent) = ask(root, due - 1, ok(MATCH, None));
    assert_eq!((early, sent), (Refresh::NotDue(due), false));
    assert_eq!(root.bytes(), before, "not due writes nothing");
    let (_, sent) = ask(root, due, failed(Failure::Transport));
    assert!(sent, "due at {due}");
}

/// A root with the good [`MATCH`] result fetched at [`T`].
fn good(tag: &str) -> Root {
    let root = Root::new(tag);
    assert_eq!(asked(&root, T, ok(MATCH, Some(V1))), Outcome::Ok);
    root
}

/// A whole body of one model whose one cell is named `name`.
fn one(name: &str) -> String {
    format!(
        r#"{{"anthropic/claude-opus-5-5":{{"benchmarks":[{{"name":"{name}","score":1,"variant":"xhigh","source":"https://x.test/"}}]}}}}"#
    )
}

#[test]
fn p2a_the_success_ttl_is_exact_and_a_304_renews_the_same_result() {
    let root = good("ttl");
    let first = root.held();
    let kept = first.good.clone().expect("result");
    assert_eq!(
        kept.sha256,
        "0d07b0352e4d90b238601fd9e46898c295b8145f712bba9483e0168a83ba9a7d"
    );
    let before = root.bytes();
    let (early, sent) = ask(&root, T + DAY - 1, ok(&one("Never"), None));
    assert_eq!((early, sent), (Refresh::NotDue(T + DAY), false));
    assert_eq!(root.bytes(), before);
    let (_, sent) = ask_for(
        &root,
        URL,
        &Disk,
        T + DAY,
        0,
        unchanged(Some("W/\"p2a-v1\"")),
    );
    assert_eq!(sent, [Some(V1.to_owned())]);
    let renewed = root.held();
    let again = renewed.good.clone().expect("result");
    assert_eq!(renewed.outcome, Outcome::NotModified);
    assert_eq!(again.fetched_at, T + DAY);
    assert_eq!(
        (again.cells, again.sha256, again.etag),
        (kept.cells, kept.sha256, kept.etag)
    );
    first_due(&root, T + 2 * DAY);
}

#[test]
fn p2a_a_304_with_nothing_to_renew_is_a_failed_attempt() {
    let root = Root::new("cold304");
    assert_eq!(
        asked(&root, T, unchanged(Some(V1))),
        Outcome::Failed(Failure::Status(304))
    );
    assert_eq!(root.held().good, None);
    first_due(&root, T + 6 * HOUR);
    let untagged = Root::new("untagged304");
    asked(&untagged, T, ok(MATCH, None));
    assert_eq!(
        asked(&untagged, T + DAY, unchanged(None)),
        Outcome::Failed(Failure::Status(304))
    );
    assert_eq!(untagged.held().good.expect("kept").fetched_at, T);
    let other = good("other304");
    assert_eq!(
        asked(&other, T + DAY, unchanged(Some("\"else\""))),
        Outcome::Failed(Failure::Malformed)
    );
    assert_eq!(other.held().good.expect("kept").fetched_at, T);
}

#[test]
fn p2a_a_result_of_zero_cells_still_authorizes_its_304() {
    let root = Root::new("zero");
    assert_eq!(asked(&root, T, ok("{}", Some(V1))), Outcome::Ok);
    let (_, sent) = ask_for(&root, URL, &Disk, T + DAY, 0, unchanged(Some(V1)));
    assert_eq!(sent, [Some(V1.to_owned())]);
    let held = root.held();
    assert_eq!(
        (held.outcome, held.good.expect("result").fetched_at),
        (Outcome::NotModified, T + DAY)
    );
}

/// A body whose one result renders to exactly `size` record bytes after a refresh.
fn sized(root_tag: &str, size: usize) -> (Root, Body) {
    let rows = |fill: usize, last: usize| {
        let mut rows: Vec<String> = (0..fill)
            .map(|at| {
                let pad = "\u{7f}".repeat(160);
                format!(r#"{{"name":"{at:05}{pad}","score":1,"source":"https://x.test/"}}"#)
            })
            .collect();
        for at in 0..8 {
            let share = last / 8 + usize::from(at < last % 8);
            let pad = "p".repeat(share);
            rows.push(format!(
                r#"{{"name":"t{at}{pad}","score":1,"source":"https://x.test/"}}"#
            ));
        }
        format!(r#"{{"a/b":{{"benchmarks":[{}]}}}}"#, rows.join(","))
    };
    let length = |body: &str| {
        let probe = Root::new(&format!("{root_tag}-probe"));
        let io = Probe::default();
        let _ = ask_for(&probe, URL, &io, T, 0, ok(body, Some(V1)));
        usize::try_from(*io.lengths.borrow().last().expect("a write")).expect("size")
    };
    // Fill to within one row of the target, then pad plain bytes: one wire byte is one stored byte.
    let base = length(&rows(0, 0));
    let each = length(&rows(1, 0)) - base;
    let fill = (size - base) / each;
    let rest = size - length(&rows(fill, 0));
    (Root::new(root_tag), ok(&rows(fill, rest), Some(V1)))
}

#[test]
fn p2a_the_result_limit_is_exact_and_a_result_at_it_stays_reservable() {
    let (root, body) = sized("at", RESULT_CAP);
    assert_eq!(asked(&root, T, body), Outcome::Ok);
    assert_eq!(root.bytes().len(), RESULT_CAP);
    let io = Probe::default();
    let (_, sent) = ask_for(&root, URL, &io, T + DAY, 0, failed(Failure::Timeout));
    assert!(sent.len() == 1, "a result at the limit stays reservable");
    let reserved = io.lengths.borrow()[0];
    assert!(reserved <= CAP as u64, "{reserved}");
    assert!(root.held().good.is_some());

    let (_, over) = sized("over", RESULT_CAP + 1);
    let kept = good("over-kept");
    let before = kept.held().good;
    assert_eq!(
        asked(&kept, T + DAY, over),
        Outcome::Failed(Failure::TooLarge)
    );
    assert_eq!(kept.held().good, before);
    assert!(kept.bytes().len() < RESULT_CAP);
}

/// A root whose held record, a dead reservation, is reserved again in exactly `size` bytes: the
/// second attempt adds its eleven ledger bytes to it.
fn reserving(tag: &str, size: usize) -> Root {
    let root = good(tag);
    let mut held = root.held();
    let grown = ",1792454460".len();
    (held.attempt_at, held.completed_at) = (T + DAY, None);
    (held.outcome, held.attempts) = (Outcome::Reserved, vec![T + DAY + 60]);
    let cell = |name: String| Cell {
        name,
        ..held.good.as_ref().expect("result").cells[0].clone()
    };
    let wide = cell("p".repeat(500));
    let length = |cells: Vec<Cell>| {
        let mut record = held.clone();
        record.good.as_mut().expect("result").cells = cells;
        (record.render().len(), record)
    };
    let one = length(vec![wide.clone()]).0;
    let each = length(vec![wide.clone(), wide.clone()]).0 - one;
    let fill = (size - grown - one) / each;
    let mut cells = vec![wide; fill];
    cells.push(cell("p".to_owned()));
    cells.push(cell("p".to_owned()));
    let rest = size - grown - length(cells.clone()).0;
    for (at, cell) in cells.iter_mut().rev().take(2).enumerate() {
        cell.name = "p".repeat(1 + rest / 2 + at * (rest % 2));
    }
    let (len, record) = length(cells);
    assert_eq!(len, size - grown);
    fs::write(root.record(), record.render()).expect("held");
    assert_eq!(root.held(), record, "a record the reader takes");
    root
}

#[test]
fn p2a_a_serialized_reservation_at_the_cap_is_asked_and_one_byte_over_is_not() {
    let due = T + DAY + 6 * HOUR;
    let root = reserving("reserve-at", CAP);
    let io = Probe::default();
    let (done, sent) = ask_for(&root, URL, &io, due, 0, failed(Failure::Timeout));
    assert!(matches!(done, Refresh::Asked { .. }) && sent.len() == 1);
    assert_eq!(io.lengths.borrow()[0], 2_097_152);

    let root = reserving("reserve-over", CAP + 1);
    let before = root.bytes();
    let io = Probe::default();
    let (done, sent) = ask_for(&root, URL, &io, due, 0, ok(MATCH, None));
    assert_eq!(
        (done, sent),
        (
            Refresh::Refused("the attempt could not be reserved in evidence/"),
            Vec::new()
        )
    );
    assert!(io.lengths.borrow().is_empty(), "no staged file");
    assert_eq!(root.bytes(), before);
}

#[test]
fn p2a_the_serialized_cap_holds_on_reads() {
    let mut padded = good("cap-read").bytes();
    padded.resize(CAP, b' ');
    let reader = Root::new("cap-reader");
    let _ = ask(&reader, T, failed(Failure::Transport));
    fs::write(reader.record(), &padded).expect("at the read cap");
    assert!(matches!(read(&reader.0), Held::Record(_)));
    padded.push(b' ');
    fs::write(reader.record(), &padded).expect("over the read cap");
    assert_eq!(
        read(&reader.0),
        Held::Refused("evidence/models.dev.json is over its size limit")
    );
    let (done, sent) = ask(&reader, T + 9 * DAY, ok(MATCH, None));
    assert!(matches!(done, Refresh::Refused(_)) && !sent);
    assert_eq!(reader.bytes(), padded);
}

#[test]
fn p2a_every_failure_keeps_the_good_result_and_waits_six_hours_from_its_end() {
    for (tag, answer, outcome) in [
        (
            "f-transport",
            failed(Failure::Transport),
            Failure::Transport,
        ),
        (
            "f-status",
            failed(Failure::Status(503)),
            Failure::Status(503),
        ),
        ("f-timeout", failed(Failure::Timeout), Failure::Timeout),
        (
            "f-redirect",
            failed(Failure::Redirected),
            Failure::Redirected,
        ),
        ("f-body", ok("[]", Some("\"new\"")), Failure::Malformed),
    ] {
        let root = good(tag);
        let before = root.held().good;
        let (done, _) = ask_for(&root, URL, &Disk, T + DAY, 17, answer);
        assert!(
            matches!(done, Refresh::Asked { kept: true, .. }),
            "{done:?}"
        );
        let held = root.held();
        assert_eq!(held.outcome, Outcome::Failed(outcome));
        assert_eq!((held.good, held.attempt_at), (before, T + DAY));
        first_due(&root, T + DAY + 17 + 6 * HOUR);
    }
}

#[test]
fn p2a_the_ttl_runs_from_the_answer_and_not_from_the_reservation() {
    let root = Root::new("slow");
    let (done, _) = ask_for(&root, URL, &Disk, T, 19, ok(MATCH, None));
    assert!(matches!(done, Refresh::Asked { next_due, .. } if next_due == T + 19 + DAY));
    let held = root.held();
    assert_eq!(held.good.as_ref().map(|good| good.fetched_at), Some(T + 19));
    assert_eq!((held.attempt_at, held.attempts), (T, vec![T + 19]));
    first_due(&root, T + 19 + DAY);
    // A clock that went back during the GET ends the attempt when it began.
    let back = Root::new("back");
    let _ = ask_for(&back, URL, &Disk, T, -100, ok(MATCH, None));
    assert_eq!(back.held().completed_at, Some(T));
}

#[test]
fn p2a_a_reserved_attempt_is_spent_and_the_old_cells_stay_usable() {
    let root = good("died");
    let old = root.held().good;
    let clock = Clock {
        wall: &|| secs(T + DAY),
        steady: &|| Duration::ZERO,
    };
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        refresh_with(&root.0, URL, &Disk, &clock, |_| {
            panic!("the worker dies in its GET")
        })
    }));
    assert!(died.is_err());
    let held = root.held();
    assert_eq!((held.outcome, held.completed_at), (Outcome::Reserved, None));
    assert_eq!(held.good, old);
    first_due(&root, T + DAY + 6 * HOUR);
}

#[test]
fn p2a_a_429_waits_between_six_and_forty_eight_hours() {
    for (tag, after, hours) in [
        ("r-60", Some("60"), 6),
        ("r-8h", Some("28800"), 8),
        ("r-72h", Some("259200"), 48),
        ("r-none", None, 6),
        ("r-bad", Some("soon"), 6),
        ("r-bad-day", Some("Xyz, 20 Oct 2026 08:00:00 GMT"), 6),
        ("r-date", Some("Tue, 20 Oct 2026 08:00:00 GMT"), 8),
        ("r-past", Some("Mon, 19 Oct 2026 08:00:00 GMT"), 6),
    ] {
        let root = Root::new(tag);
        assert_eq!(
            asked(&root, T, throttled(after)),
            Outcome::Failed(Failure::Throttled)
        );
        first_due(&root, T + hours * HOUR);
    }
    let slow = Root::new("r-slow");
    let _ = ask_for(&slow, URL, &Disk, T, 20, throttled(Some("28800")));
    first_due(&slow, T + 20 + 8 * HOUR);
    let dated = Root::new("r-slow-date");
    let at = "Tue, 20 Oct 2026 08:00:00 GMT";
    let _ = ask_for(&dated, URL, &Disk, T, 20, throttled(Some(at)));
    first_due(&dated, T + 8 * HOUR);
}

#[test]
fn p2a_four_attempts_fit_any_half_open_day_and_a_future_attempt_is_not_due() {
    let future = Root::new("future");
    let _ = ask(&future, T + HOUR, failed(Failure::Transport));
    let (done, sent) = ask(&future, T, ok(MATCH, None));
    assert_eq!((done, sent), (Refresh::NotDue(T + 7 * HOUR), false));

    let root = Root::new("budget");
    for step in 0..4 {
        let _ = asked(&root, T + step * 6 * HOUR, failed(Failure::Status(500)));
    }
    assert_eq!(root.held().attempts.len(), 4);
    let (fifth, sent) = ask(&root, T + DAY - 1, ok(MATCH, None));
    assert_eq!((fifth, sent), (Refresh::NotDue(T + DAY), false));
    let _ = asked(&root, T + DAY, failed(Failure::Status(500)));
    let held = root.held();
    assert_eq!(
        held.attempts,
        (1..5).map(|step| T + step * 6 * HOUR).collect::<Vec<_>>()
    );

    // The ledger alone holds the window, where the 6 h wait would not.
    let tight = Record {
        attempts: vec![T, T + 1, T + 2, T + 3],
        attempt_at: T + 3,
        completed_at: Some(T + 3),
        ..held
    };
    assert_eq!(tight.next_due(), T + DAY);
}

#[test]
fn p2a_another_endpoint_shares_the_ledger_and_lends_no_result() {
    let root = good("endpoint");
    assert_eq!(
        root.held().good_of(URL).map(|good| good.cells.len()),
        Some(6)
    );
    assert_eq!(
        root.held().good_of(PRODUCTION),
        None,
        "an installed core shows none of them"
    );
    let (early, sent) = ask_for(&root, PRODUCTION, &Disk, T + DAY - 1, 0, ok(MATCH, None));
    assert_eq!(
        (early, sent),
        (Refresh::NotDue(T + DAY), Vec::new()),
        "one ledger"
    );
    let (_, sent) = ask_for(
        &root,
        PRODUCTION,
        &Disk,
        T + DAY,
        0,
        failed(Failure::Timeout),
    );
    assert_eq!(sent, [None], "no validator of another endpoint");
    assert!(root.held().good_of(URL).is_some(), "kept, not deleted");
    let due = T + DAY + 6 * HOUR;
    let (_, sent) = ask_for(
        &root,
        PRODUCTION,
        &Disk,
        due,
        0,
        ok(&one("Other"), Some("\"v2\"")),
    );
    assert_eq!(sent, [None]);
    assert_eq!(root.held().good_of(URL), None);
    assert_eq!(
        root.held().good_of(PRODUCTION).map(|good| good.cells.len()),
        Some(1)
    );
}

#[test]
fn p2a_the_whole_order_of_a_first_refresh() {
    let root = Root::new("order");
    let io = Probe::default();
    let (done, sent) = ask_for(&root, URL, &io, T, 0, ok(MATCH, None));
    assert!(matches!(done, Refresh::Asked { kept: true, .. }) && (sent.len() == 1));
    assert_eq!(
        *io.seen.borrow(),
        [
            "Missing",
            "Created",
            "LooksDue",
            "sync root",
            "RootSynced",
            "Locked",
            "sync file",
            "rename",
            "sync evidence",
            "Reserved",
            "Answered",
            "sync file",
            "rename",
        ]
    );
    let mode = |path: &Path| {
        fs::symlink_metadata(path)
            .expect("node")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!((mode(&root.dir()), mode(&root.record())), (0o700, 0o600));
    let mut names: Vec<String> = fs::read_dir(root.dir())
        .expect("entries")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(names, [LOCK, RECORD]);
}

#[test]
fn p2a_no_get_before_the_state_root_is_synced_created_or_seen() {
    let root = Root::new("creation");
    let io = Probe::default();
    *io.no_sync.borrow_mut() = Some(root.0.clone());
    let refused = Refresh::Refused("the state root could not be synced");
    for _ in 0..2 {
        let (done, sent) = ask_for(&root, URL, &io, T, 0, ok(MATCH, None));
        assert_eq!((done, sent), (refused.clone(), Vec::new()));
        assert!(root.dir().is_dir() && !root.record().exists());
    }
    assert!(!io.seen.borrow().iter().any(|step| step == "Locked"));
    assert_eq!(asked(&root, T, ok(MATCH, None)), Outcome::Ok);

    // A second client that sees the directory while its creator has not synced the parent.
    let overlap = std::rc::Rc::new(Root::new("overlap"));
    let second = std::rc::Rc::clone(&overlap);
    let creator = Probe::hooked(Step::Created, move || {
        let io = Probe::default();
        *io.no_sync.borrow_mut() = Some(second.0.clone());
        let (done, sent) = ask_for(&second, URL, &io, T, 0, ok(MATCH, None));
        assert!(sent.is_empty(), "{done:?}");
    });
    let (_, sent) = ask_for(&overlap, URL, &creator, T, 0, ok(MATCH, None));
    assert_eq!(sent.len(), 1);
}

#[test]
fn p2a_the_lock_node_and_the_directory_are_proved_before_a_reservation() {
    for tag in ["lock-link", "lock-dir"] {
        let root = Root::new(tag);
        fs::create_dir(root.dir()).expect("dir");
        root.mark(0o700);
        let target = root.0.join("target");
        fs::write(&target, b"sentinel").expect("target");
        if tag == "lock-link" {
            symlink(&target, root.dir().join(LOCK)).expect("link");
        } else {
            fs::create_dir(root.dir().join(LOCK)).expect("lock dir");
        }
        let (done, sent) = ask(&root, T, ok(MATCH, None));
        assert_eq!(
            (done, sent),
            (
                Refresh::Refused("the evidence lock could not be taken"),
                false
            )
        );
        assert_eq!(fs::read(&target).expect("target"), b"sentinel");
        assert!(!root.record().exists());
    }
    let mode = |root: &Root, mode: u32| {
        let dir = root.dir();
        Probe::hooked(Step::Locked, move || {
            fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).expect("chmod");
        })
    };
    for (tag, bits) in [("opened", 0o755), ("sealed", 0o500)] {
        let root = Root::new(tag);
        let (done, sent) = ask_for(&root, URL, &mode(&root, bits), T, 0, ok(MATCH, None));
        assert!(
            matches!(done, Refresh::Refused(_)) && sent.is_empty(),
            "{done:?}"
        );
        root.mark(0o700);
        assert!(!root.record().exists());
        assert_eq!(asked(&root, T, ok(MATCH, None)), Outcome::Ok);
    }
    for bits in [0o755, 0o711, 0o500] {
        let root = good("bits");
        root.mark(bits);
        let (done, sent) = ask(&root, T + DAY, ok(MATCH, None));
        assert_eq!((done, sent), (Refresh::Refused(super::NOT_PRIVATE), false));
        assert_eq!(read(&root.0), Held::Refused(super::NOT_PRIVATE));
        let now = fs::symlink_metadata(root.dir())
            .expect("dir")
            .permissions()
            .mode();
        assert_eq!(now & 0o777, bits, "no chmod");
    }
}

/// The lock proves itself apart from the early due read: the second contender read "due" first.
#[test]
fn p2a_two_due_contenders_make_one_get() {
    let root = std::rc::Rc::new(good("contend"));
    let second = std::rc::Rc::clone(&root);
    let first = Probe::hooked(Step::Locked, move || {
        let (done, sent) = ask(&second, T + DAY, ok(&one("Second"), None));
        assert_eq!((done, sent), (Refresh::Busy, false));
    });
    let (done, sent) = ask_for(&root, URL, &first, T + DAY, 0, failed(Failure::Timeout));
    assert!(matches!(done, Refresh::Asked { .. }) && (sent.len() == 1));

    let root = std::rc::Rc::new(good("contend-late"));
    let winner = std::rc::Rc::clone(&root);
    let late = Probe::hooked(Step::LooksDue, move || {
        assert_eq!(
            asked(&winner, T + DAY, failed(Failure::Timeout)),
            Outcome::Failed(Failure::Timeout)
        );
    });
    let (done, sent) = ask_for(&root, URL, &late, T + DAY, 0, ok(&one("Late"), None));
    assert_eq!(
        (done, sent),
        (Refresh::NotDue(T + DAY + 6 * HOUR), Vec::new())
    );
}

#[test]
fn p2a_a_failed_reservation_authorizes_no_get() {
    let arm = |tag: &str, set: &dyn Fn(&Probe, &Root)| {
        let root = good(tag);
        let before = (root.bytes(), root.held().good);
        let io = Probe::default();
        set(&io, &root);
        let (done, sent) = ask_for(&root, URL, &io, T + DAY, 0, ok(&one("Never"), None));
        assert!(
            matches!(done, Refresh::Refused(_)) && sent.is_empty(),
            "{tag}: {done:?}"
        );
        assert_eq!(root.held().good, before.1, "{tag}");
        (root, before.0, io)
    };
    let (root, before, io) = arm("w-sync", &|io, _| io.no_file_sync.set(true));
    assert_eq!(root.bytes(), before);
    assert_eq!(
        io.seen.borrow().last().map(String::as_str),
        Some("sync file failed")
    );
    let (root, before, io) = arm("w-rename", &|io, _| io.no_rename.set(true));
    assert_eq!(root.bytes(), before);
    assert_eq!(
        io.seen.borrow().last().map(String::as_str),
        Some("rename failed")
    );
    // The rename landed and its directory did not sync: the visible reservation counts.
    let (root, _, io) = arm("w-dir", &|io, root| {
        *io.no_sync.borrow_mut() = Some(root.dir());
    });
    assert_eq!(
        io.seen.borrow().last().map(String::as_str),
        Some("sync evidence failed")
    );
    assert_eq!(root.held().outcome, Outcome::Reserved);
    first_due(&root, T + DAY + 6 * HOUR);
    // A taken staging name, the real open failure.
    let root = good("w-open");
    let taken = root
        .dir()
        .join(format!("{RECORD}.tmp.{}", std::process::id()));
    fs::write(&taken, b"theirs").expect("taken");
    let before = root.bytes();
    let (done, sent) = ask(&root, T + DAY, ok(MATCH, None));
    assert!(matches!(done, Refresh::Refused(_)) && !sent, "{done:?}");
    assert_eq!(
        (root.bytes(), fs::read(&taken).expect("taken")),
        (before, b"theirs".to_vec())
    );
}

#[test]
fn p2a_a_result_that_cannot_be_published_leaves_the_reservation_and_the_old_cells() {
    let root = good("late-fault");
    let old = root.held().good;
    let io = Probe::default();
    io.only_first_rename.set(true);
    let (done, sent) = ask_for(&root, URL, &io, T + DAY, 0, ok(&one("Candidate"), None));
    assert!(
        matches!(done, Refresh::Asked { kept: false, .. }) && (sent.len() == 1),
        "{done:?}"
    );
    let held = root.held();
    assert_eq!((held.outcome, held.good), (Outcome::Reserved, old));
    assert!(!String::from_utf8_lossy(&root.bytes()).contains("Candidate"));
    first_due(&root, T + DAY + 6 * HOUR);
}

/// While a record is staged a reader sees the earlier whole one, and after its rename the new one.
#[test]
fn p2a_a_reader_sees_the_earlier_or_the_new_whole_record_of_each_publication() {
    let root = std::rc::Rc::new(good("whole"));
    let earlier = root.held();
    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
    let io = Probe::default();
    let (reader, into) = (std::rc::Rc::clone(&root), std::rc::Rc::clone(&seen));
    *io.publishing.borrow_mut() = Some(Box::new(move |renames, staged| {
        into.borrow_mut().push((renames, staged, reader.held()));
    }));
    let (_, sent) = ask_for(&root, URL, &io, T + DAY, 0, ok(&one("Fresh"), None));
    assert_eq!(sent.len(), 1);
    let landed = root.held();
    let reserved = Record {
        attempt_at: T + DAY,
        completed_at: None,
        outcome: Outcome::Reserved,
        attempts: vec![T + DAY + 60],
        ..earlier.clone()
    };
    assert_eq!(
        landed.good.as_ref().map(|good| good.cells[0].name.as_str()),
        Some("Fresh")
    );
    assert_eq!(
        *seen.borrow(),
        [
            // The reservation: its file synced, right before its rename, after it.
            (0, true, earlier.clone()),
            (1, true, earlier),
            (1, false, reserved.clone()),
            // The result.
            (1, true, reserved.clone()),
            (2, true, reserved),
            (2, false, landed),
        ]
    );
}

/// The whole-call ceiling fits between the last hand-over and the end of the window, so a GET
/// starts at most 60 s after its reservation, by the wall and by the steady clock.
#[test]
fn p2a_a_delayed_reservation_is_spent_and_not_sent() {
    for (tag, wall, steady, sends) in [
        ("prompt", 0, 0, true),
        ("wall-at", 40_000, 0, true),
        ("wall-late", 40_001, 0, false),
        ("steady-at", 0, 40_000, true),
        ("steady-late", 0, 40_001, false),
        ("set-back", -3_600_000, 40_001, false),
        ("set-back-prompt", -3_600_000, 1, true),
    ] {
        assert_eq!(SEND_LIMIT, Duration::from_secs(40));
        let root = good(tag);
        let old = root.held().good;
        let late = std::rc::Rc::new(Slot::new(false));
        let slow = std::rc::Rc::clone(&late);
        let io = Probe::hooked(Step::Reserved, move || slow.set(true));
        let clock = Clock {
            wall: &|| {
                let millis = (T + DAY) * 1000 + if late.get() { wall } else { 0 };
                Duration::from_millis(millis.unsigned_abs())
            },
            steady: &|| Duration::from_millis(7000 + if late.get() { steady } else { 0 }),
        };
        let gets = Slot::new(0);
        let done = refresh_with(&root.0, URL, &io, &clock, |_| {
            gets.set(gets.get() + 1);
            failed(Failure::Timeout)
        });
        let held = root.held();
        if sends {
            assert!(matches!(done, Refresh::Asked { .. }), "{tag}: {done:?}");
            assert_eq!(gets.get(), 1, "{tag}");
            assert_eq!(held.attempts, [T + DAY + wall.max(0) / 1000], "{tag}");
        } else {
            assert_eq!(done, Refresh::Late(T + DAY + 6 * HOUR), "{tag}");
            assert_eq!((gets.get(), held.outcome), (0, Outcome::Reserved), "{tag}");
            assert_eq!(held.attempts, [T + DAY + 60], "{tag}");
            first_due(&root, T + DAY + 6 * HOUR);
        }
        assert_eq!(held.good, old, "{tag}");
    }
}

/// A worker that sends as late as it may and dies leaves a ledger that still bounds the requests:
/// the fifth GET is a whole day after the first one, not after its reservation.
#[test]
fn p2a_a_late_get_of_a_dead_worker_counts_from_the_latest_second_it_can_have_started() {
    let root = Root::new("late-death");
    let at = Slot::new(T);
    let io = Probe::default();
    let first = Slot::new(0);
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let reads = Slot::new(0);
        let clock = Clock {
            // The unlocked look, the reservation, then the send check 40 s later.
            wall: &|| {
                reads.set(reads.get() + 1);
                at.set(if reads.get() > 2 { T + 40 } else { T });
                secs(at.get())
            },
            steady: &|| Duration::ZERO,
        };
        refresh_with(&root.0, URL, &io, &clock, |_| {
            first.set(at.get());
            panic!("the worker dies in its GET")
        })
    }));
    assert!(died.is_err());
    assert_eq!((first.get(), root.held().attempts), (T + 40, vec![T + 60]));
    for step in 1..4 {
        let _ = asked(&root, T + step * 6 * HOUR, failed(Failure::Status(500)));
    }
    // A day after the reservation is less than a day after the GET it may have made.
    for early in [T + DAY, T + DAY + 59] {
        let (done, sent) = ask(&root, early, ok(MATCH, None));
        assert_eq!((done, sent), (Refresh::NotDue(T + DAY + 60), false));
    }
    first_due(&root, T + DAY + 60);
}

/// Every time of the ledger is rounded up, so no GET ages out a fraction of a second early; a
/// whole second stays itself.
#[test]
fn p2a_a_fraction_of_a_second_is_rounded_up_in_the_ledger_and_every_wait() {
    let ms = |at: i64, millis: u64| secs(at) + Duration::from_millis(millis);
    let nano = Duration::from_nanos(1);
    let at_end = |end: Duration, answer: Body| {
        let root = Root::new("fraction");
        let (done, sent) = asked_at(&root, URL, &Disk, (ms(T, 0), end), answer);
        assert!(matches!(done, Refresh::Asked { kept: true, .. }) && sent.len() == 1);
        root
    };
    for (end, up) in [
        (ms(T, 0), T),
        (ms(T, 0) + nano, T + 1),
        (ms(T, 700), T + 1),
        (ms(T + 1, 0), T + 1),
    ] {
        let landed = at_end(end, ok(MATCH, None));
        let held = landed.held();
        assert_eq!(held.attempts, [up]);
        assert_eq!(held.good.expect("result").fetched_at, second_of(end));
        first_due(&landed, up + DAY);
        first_due(&at_end(end, failed(Failure::Timeout)), up + 6 * HOUR);
        first_due(&at_end(end, throttled(Some("28800"))), up + 8 * HOUR);
        let dated = throttled(Some("Tue, 20 Oct 2026 08:00:00 GMT"));
        first_due(&at_end(end, dated), T + 8 * HOUR);
    }
    // The reserved attempt too, and the clock that asks: it is read down.
    let root = Root::new("fraction-reserved");
    let io = Probe::default();
    io.only_first_rename.set(true);
    let _ = asked_at(
        &root,
        URL,
        &io,
        (ms(T, 1), ms(T, 1)),
        failed(Failure::Timeout),
    );
    assert_eq!(root.held().attempts, [T + 61]);
    let due = T + 1 + 6 * HOUR;
    let early = (ms(due - 1, 999), ms(due - 1, 999));
    let (done, sent) = asked_at(&root, URL, &Disk, early, ok(MATCH, None));
    assert_eq!((done, sent), (Refresh::NotDue(due), Vec::new()));
    first_due(&root, due);
}

/// Four GETs whose first one started inside a second: the fifth waits for that second's end.
#[test]
fn p2a_the_budget_holds_at_the_exact_day_in_both_directions() {
    for (millis, due) in [(0, T + DAY), (700, T + DAY + 1)] {
        let root = Root::new("exact-day");
        let first = secs(T) + Duration::from_millis(millis);
        let _ = asked_at(&root, URL, &Disk, (first, first), failed(Failure::Timeout));
        // Each later one as early as it may, so the fifth is bound by the ledger alone.
        for _ in 0..3 {
            let _ = asked(&root, root.held().next_due(), failed(Failure::Timeout));
        }
        let mut held = root.held();
        assert_eq!(held.attempts.len(), 4);
        let last = due - DAY + 17 * HOUR;
        (held.attempt_at, held.completed_at) = (last, Some(last));
        held.attempts[3] = last;
        fs::write(root.record(), held.render()).expect("a fourth whose own wait is over");
        assert_eq!(root.held(), held);
        first_due(&root, due);
    }
}

fn second_of(at: Duration) -> i64 {
    i64::try_from(at.as_secs()).expect("seconds")
}

/// A record or a lock node swapped in after it was classified is not followed and not read.
#[test]
fn p2a_a_record_swapped_for_a_link_before_its_open_is_refused() {
    let root = good("swap");
    let target = root.0.join("target");
    fs::rename(root.record(), &target).expect("move");
    fs::write(root.record(), b"{}").expect("decoy");
    let bytes = fs::read(&target).expect("target");
    let (path, to) = (root.record(), target.clone());
    crate::store::classified_hook::arm(&root.record(), move || {
        fs::remove_file(&path).expect("decoy");
        symlink(&to, &path).expect("link");
    });
    assert_eq!(
        read(&root.0),
        Held::Refused("evidence/models.dev.json is unreadable")
    );
    assert_eq!(fs::read(&target).expect("target"), bytes);
    let (done, sent) = ask(&root, T + DAY, ok(MATCH, None));
    assert!(matches!(done, Refresh::Refused(_)) && !sent, "{done:?}");
}

/// Histories no refresh writes.
#[test]
fn p2a_a_result_newer_than_its_attempt_and_an_untagged_renewal_are_damage() {
    let parses = |record: &Record| Record::parse(record.render().as_bytes()) == Ok(record.clone());
    let root = good("history");
    let _ = asked(&root, T + DAY, failed(Failure::Timeout));
    let held = root.held();
    assert!(parses(&held));
    let fetched = |record: &Record, at: i64| {
        let mut record = record.clone();
        record.good.as_mut().expect("result").fetched_at = at;
        record
    };
    let mut reserved = held.clone();
    (reserved.completed_at, reserved.outcome) = (None, Outcome::Reserved);
    reserved.attempts = vec![T + DAY + 60];
    for record in [&held, &reserved] {
        assert!(parses(&fetched(record, T)));
        for never in [T + 1, T + DAY, T + DAY + 1] {
            assert!(!parses(&fetched(record, never)), "{never}");
        }
    }
    let renewed = good("renewed");
    let _ = asked(&renewed, T + DAY, unchanged(None));
    let held = renewed.held();
    assert!(parses(&held));
    let mut untagged = held;
    untagged.good.as_mut().expect("result").etag = None;
    assert!(!parses(&untagged), "a 304 renews a tagged result");
    // The same damage in the file: neither the picture's read nor a refresh takes it.
    fs::write(renewed.record(), untagged.render()).expect("damage");
    let bytes = renewed.bytes();
    let damaged = Refresh::Refused("evidence/models.dev.json is damaged");
    assert!(matches!(read(&renewed.0), Held::Refused(_)));
    let (done, sent) = ask(&renewed, T + 9 * DAY, ok(MATCH, None));
    assert_eq!((done, sent), (damaged, false));
    assert_eq!(renewed.bytes(), bytes);
    // A reservation's ledger entry is the end of its window, an ended one's its end.
    for last in [T + DAY, T + DAY + 59, T + DAY + 62] {
        let mut early = reserved.clone();
        early.attempts = vec![last];
        assert!(!parses(&early), "{last}");
    }
    reserved.attempts = vec![T + DAY + 61];
    assert!(parses(&reserved), "reserved inside a second");
    // An empty ledger charges nothing, at the epoch too.
    let empty = Record {
        attempt_at: 0,
        completed_at: Some(0),
        outcome: Outcome::Failed(Failure::Timeout),
        not_before: None,
        attempts: Vec::new(),
        good: None,
    };
    assert!(!parses(&empty));
    let charged = Record {
        attempts: vec![0],
        ..empty
    };
    assert!(parses(&charged));
}

/// The record states one history: a field that contradicts another is damage.
#[test]
fn p2a_a_record_that_contradicts_itself_is_damaged() {
    let parses = |record: &Record| Record::parse(record.render().as_bytes()) == Ok(record.clone());
    let root = Root::new("coherent");
    let _ = asked(&root, T, throttled(Some("28800")));
    let held = root.held();
    assert!(parses(&held));
    let at = |not_before| Record {
        not_before,
        ..held.clone()
    };
    for (wait, fits) in [
        (6 * HOUR - 1, false),
        (6 * HOUR, true),
        (48 * HOUR, true),
        (48 * HOUR + 1, false),
    ] {
        assert_eq!(parses(&at(Some(T + wait))), fits, "{wait}");
    }
    assert!(!parses(&at(None)));
    let failed = Record {
        outcome: Outcome::Failed(Failure::Timeout),
        ..held.clone()
    };
    assert!(!parses(&failed), "only a 429 names a wait");
    let failed = Record {
        not_before: None,
        ..failed
    };
    assert!(parses(&failed));
    let early = Record {
        completed_at: Some(T - 1),
        ..failed
    };
    assert!(!parses(&early), "an attempt ends after it began");
}

#[test]
fn p2a_the_caps_are_the_published_ones() {
    assert_eq!((CAP, RESULT_CAP), (2_097_152, 2_093_056));
}

#[test]
fn p2a_the_real_syncs_report_their_failure() {
    let root = Root::new("real-sync");
    assert!(Disk.sync_dir(&root.0).is_ok());
    assert!(Disk.sync_dir(&root.0.join("absent")).is_err());
    let (end, _other) = std::os::unix::net::UnixStream::pair().expect("pair");
    let file = File::from(std::os::fd::OwnedFd::from(end));
    assert!(Disk.sync_file(&file).is_err(), "a socket takes no fsync");
}

#[test]
fn p2a_the_directory_is_made_once_or_refused() {
    let root = Root::new("made");
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o500)).expect("seal");
    let (done, sent) = ask(&root, T, ok(MATCH, None));
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).expect("open");
    assert_eq!(
        (done, sent),
        (Refresh::Refused("evidence/ could not be made"), false)
    );
    // Another client makes it between this one's look and its own create.
    let dir = root.dir();
    let raced = Probe::hooked(Step::Missing, move || {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .expect("the other client");
    });
    let (_, sent) = ask_for(&root, URL, &raced, T, 0, ok(MATCH, None));
    assert_eq!(sent.len(), 1);
    // A root that is no directory is unreadable, not absent.
    let file = root.0.join("file");
    fs::write(&file, b"x").expect("file");
    assert_eq!(read(&file), Held::Refused("evidence/ is unreadable"));
}

/// `text` of a real record with one change; the record is otherwise valid and due.
fn damage(from: &str, to: &str) -> (Root, Vec<u8>) {
    let root = good("damage");
    let text = String::from_utf8(root.bytes()).expect("text");
    assert!(text.contains(from), "{from} is not in {text}");
    let changed = text.replacen(from, to, 1);
    fs::write(root.record(), &changed).expect("damage");
    (root, changed.into_bytes())
}

#[test]
fn p2a_a_damaged_unreadable_or_newer_record_is_refused_and_never_replaced() {
    let long = "x".repeat(513);
    for (from, to) in [
        ("{\"schema\":1", "{\"schema\":2"),
        ("{\"schema\":1", "{\"schema\":0"),
        ("{\"schema\":1", "{\"schema\":\"1\""),
        ("{\"schema\":1", "{\"schema\":1,\"later\":1"),
        ("{\"schema\":1", "{\"schema\":1,\"schem\\u0061\":1"),
        ("\"outcome\":\"ok\"", "\"outcome\":\"fine\""),
        ("\"outcome\":\"ok\"", "\"outcome\":\"reserved\""),
        ("\"outcome\":\"ok\"", "\"outcome\":\"throttled\""),
        ("\"source\":\"models.dev\"", "\"source\":\"epoch\""),
        ("\"licence\":\"quoted\"", "\"licence\":\"open\""),
        ("\"attempts\":[", "\"attempts\":[9e9,"),
        ("\"attempts\":[", "\"attempts\":[-1,"),
        ("\"attempts\":[", "\"attempts\":[9999999999,"),
        ("\"attempts\":[", "\"attempts\":[1,2,3,4,"),
        ("\"attempts\":[", "\"attempts\":[1792454400,"),
        ("\"attempts\":[", "\"attempts\":[],\"x\":["),
        ("\"completed_at\":", "\"completed_at\":1,\"y\":"),
        ("\"completed_at\":", "\"not_before\":1,\"completed_at\":"),
        ("\"fetched_at\":", "\"fetched_at\":1,\"z\":"),
        ("\"sha256\":\"0d", "\"sha256\":\"0D"),
        (URL, "https://evil.example/models.json"),
        ("\\\"p2a-v1\\\"", "p2a-v1"),
        ("\"value\":\"17.250\"", "\"value\":\"17,250\""),
        ("\"value\":\"17.250\"", "\"value\":\" 17.250\""),
        ("\"effort\":\"xhigh\"", "\"effort\":\"promax\""),
        ("\"measured\":\"2026-10-15\"", "\"measured\":\"soon\""),
        ("\"name\":\"Caliper-P2\"", "\"name\":\"\""),
        ("\"name\":\"Caliper-P2\"", "\"name\":\"Caliper-AA\""),
        ("\"name\":\"Caliper-P2\"", &format!("\"name\":\"{long}\"")),
        (
            "https://evidence.example/records/p2",
            "http://evidence.example/records/p2",
        ),
        (
            "https://evidence.example/records/p2",
            "https://www.artificialanalysis.ai/p",
        ),
        (
            "https://evidence.example/records/p2",
            "https://%61rtificialanalysis.ai/p",
        ),
        (
            "https://evidence.example/records/p2",
            "https://u@evidence.example/p",
        ),
        ("\"conditions\":[\"no fallback\"]", "\"conditions\":[7]"),
        (
            "\"conditions\":[\"no fallback\"]",
            "\"conditions\":\"no fallback\"",
        ),
        ("\"model\":\"anthropic/", "\"model\":\"anthropic"),
    ] {
        let (root, bytes) = damage(from, to);
        assert!(matches!(read(&root.0), Held::Refused(_)), "{to}");
        let (done, sent) = ask(&root, T + 9 * DAY, ok(MATCH, None));
        assert!(
            matches!(done, Refresh::Refused(_)) && !sent,
            "{to}: {done:?}"
        );
        assert_eq!(root.bytes(), bytes, "{to}");
    }
    for (schema, why) in [("2", Damage::Newer), ("0", Damage::Malformed)] {
        let other = damage("{\"schema\":1", &format!("{{\"schema\":{schema}")).1;
        assert_eq!(Record::parse(&other), Err(why), "{schema}");
    }
    let root = good("unreadable");
    fs::set_permissions(root.record(), fs::Permissions::from_mode(0o000)).expect("chmod");
    let refused = "evidence/models.dev.json is unreadable";
    assert_eq!(read(&root.0), Held::Refused(refused));
    assert_eq!(
        ask(&root, T + DAY, ok(MATCH, None)),
        (Refresh::Refused(refused), false)
    );
}

/// A display string may hold any text: it is escaped where it is shown, not refused here.
#[test]
fn p2a_a_hostile_display_string_is_kept_and_round_trips() {
    for (from, hostile) in [
        (
            "Caliper-P2",
            "Caliper\\n[admission]\\nx = roles=build\\u001b]8;;\\u202e",
        ),
        ("\"no fallback\"", "\"no\\r\\u009b fallback\""),
        ("fixture harness", "rig\\u200b\\u2028"),
    ] {
        let (root, _) = damage(from, hostile);
        let held = root.held();
        assert_eq!(Record::parse(held.render().as_bytes()).as_ref(), Ok(&held));
    }
}

#[test]
fn p2a_a_record_holds_at_most_the_record_cap() {
    let rows: Vec<String> = (0..CELLS_MAX)
        .map(|at| format!(r#"{{"name":"{at:04x}","score":1,"source":"https://x.test"}}"#))
        .collect();
    let most = format!(r#"{{"a/b":{{"benchmarks":[{}]}}}}"#, rows.join(","));
    let root = Root::new("cells");
    assert_eq!(asked(&root, T, ok(&most, None)), Outcome::Ok);
    let text = String::from_utf8(root.bytes()).expect("text");
    let held = Record::parse(text.as_bytes()).expect("at the cap");
    assert_eq!(
        held.good.as_ref().map(|good| good.cells.len()),
        Some(CELLS_MAX)
    );
    let cells = "\"cells\":[";
    let one = r#"{"model":"a/b","name":"over","value":"1","source":"https://x.test"},"#;
    let over = text.replacen(cells, &format!("{cells}{one}"), 1);
    assert!(over.len() > text.len() && over.len() < CAP);
    assert_eq!(Record::parse(over.as_bytes()), Err(Damage::Malformed));
    let same = text.replacen(&one_of(&text), one, 1);
    assert!(
        Record::parse(same.as_bytes()).is_ok(),
        "the added cell itself is valid"
    );
}

/// The first cell of a record's text, with its comma.
fn one_of(text: &str) -> String {
    let start = text.find("\"cells\":[").expect("cells") + "\"cells\":[".len();
    let end = start + text[start..].find("},").expect("a cell") + 2;
    text[start..end].to_owned()
}

#[test]
fn p2a_every_outcome_word_reads_back() {
    for outcome in [
        Outcome::Reserved,
        Outcome::Ok,
        Outcome::NotModified,
        Outcome::Failed(Failure::Throttled),
        Outcome::Failed(Failure::Status(304)),
        Outcome::Failed(Failure::Status(99)),
        Outcome::Failed(Failure::Timeout),
        Outcome::Failed(Failure::Redirected),
        Outcome::Failed(Failure::Transport),
        Outcome::Failed(Failure::TooLarge),
        Outcome::Failed(Failure::Malformed),
    ] {
        assert_eq!(Outcome::parse(&outcome.slug()), Some(outcome));
    }
    for none in [
        "",
        "status-",
        "status-5",
        "status-5000",
        "status-abc",
        "status-+12",
        "OK",
    ] {
        assert_eq!(Outcome::parse(none), None, "{none}");
    }
}
