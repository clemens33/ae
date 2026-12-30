//! Frozen acceptance: one saved session starts under one name only.
//!
//! On a volume that folds letter case, `ae PARK` and `ae park` reach one directory. A start by
//! the other spelling refuses before any effect and names the session. Where the volume keeps
//! the names apart, `PARK` stays a separate session. Each case test measures its own scratch
//! volume, so neither branch depends on the operating system.
//!
//! An old name after `ae rename` names the session that had it, only with proof from the
//! present files. A link at the old name is no proof: the log of its target must hold the
//! rename row. Without a link, one uuid over all completed rename records must be held by
//! exactly one session. Without proof every outcome stays as it was, and nobody is named.
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::process::Stdio;
use std::time::{Duration, Instant};

use super::{CEILING, ID, Rig, assert_alias_points_at};

const OTHER: &str = "0199c0de-2222-4890-abcd-ef0123456789";
const KEEPER: &str = "0199c0de-3333-4890-abcd-ef0123456789";

/// The public starts by the other spelling of `park`.
const STARTS: [&[&str]; 3] = [
    &["PARK", "--no-attach"],
    &["PARK", "--resume", "--no-attach"],
    &["--local", "PARK", "--no-attach"],
];

type Said = (Option<i32>, String, String);

/// The rig with shell seats and a server that outlives every session under test.
fn base(tag: &str) -> Rig {
    let rig = Rig::new(tag);
    let _ = rig.create("keeper", KEEPER);
    rig.use_sh();
    rig
}

/// A real start of a new session. Answers its uuid.
fn started(rig: &Rig, name: &str) -> String {
    want(&rig.launch(name), 0, &[], &format!("start {name}"));
    let uuid = rig.session_of(name);
    assert!(!uuid.is_empty(), "{name} records its uuid");
    uuid
}

/// A running session of the rig. Its meta gets the present shape first, because every stop
/// writes that shape and the tests compare bytes.
fn made(rig: &Rig, name: &str) {
    let _ = rig.create(name, ID);
    let _ = ae::migrate::session_noted(&rig.dir(name), name);
}

/// One public call from the scratch folder, which a new session takes as its work folder.
fn said(rig: &Rig, args: &[&str]) -> Said {
    let mut command = rig.command(None);
    let out = command
        .current_dir(&rig.scratch)
        .args(args)
        .output()
        .unwrap_or_else(|why| panic!("ae {args:?}: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn want(said: &Said, code: i32, words: &[&str], what: &str) {
    assert_eq!(said.0, Some(code), "{what}: {said:?}");
    for word in words {
        assert!(said.2.contains(word), "{what}: no {word:?} in {said:?}");
    }
}

/// Whether either stream has one of `names` as a whole word: a claim, a command or a path.
fn named(said: &Said, names: &[&str]) -> bool {
    [&said.1, &said.2]
        .into_iter()
        .flat_map(|stream| stream.split(|letter: char| !letter.is_ascii_alphanumeric()))
        .any(|word| names.contains(&word))
}

fn text(rig: &Rig, name: &str, file: &str) -> String {
    fs::read_to_string(rig.dir(name).join(file)).unwrap_or_default()
}

/// Every pane of the private server: its session, its id and its process.
fn server(rig: &Rig) -> String {
    let row = "#{session_name} #{pane_id} #{pane_pid}";
    rig.tmux(&["list-panes", "-a", "-F", row])
}

/// The panes of the running session `name`. Empty when it does not run.
fn panes(rig: &Rig, name: &str) -> Vec<String> {
    server(rig)
        .lines()
        .filter(|row| row.starts_with(&format!("{name} ")))
        .map(str::to_owned)
        .collect()
}

/// Everything a refusal must leave alone: each entry with its link target or its meta bytes,
/// and each pane with its process. A lock file is no effect.
fn seen(rig: &Rig) -> Vec<String> {
    let sessions = rig.root.join("sessions");
    let mut all: Vec<String> = fs::read_dir(&sessions)
        .unwrap_or_else(|why| panic!("the sessions: {why}"))
        .flatten()
        .filter(|entry| {
            !entry
                .file_name()
                .to_string_lossy()
                .starts_with(".lifecycle.")
        })
        .map(|entry| {
            let path = entry.path();
            let holds = fs::read_link(&path).map_or_else(
                |_| fs::read_to_string(path.join("meta")).unwrap_or_default(),
                |to| format!("-> {}", to.display()),
            );
            format!("{} {holds}", entry.file_name().to_string_lossy())
        })
        .collect();
    all.sort();
    all.push(server(rig));
    all
}

/// Whether the volume of the sessions folds letter case, measured there and shown in the output.
fn folds(rig: &Rig) -> bool {
    let sessions = rig.root.join("sessions");
    let probe = sessions.join(".bcase-probe");
    fs::write(&probe, "probe").unwrap_or_else(|why| panic!("the probe: {why}"));
    let node = |name: &str| {
        let found = fs::symlink_metadata(sessions.join(name)).ok()?;
        Some((found.dev(), found.ino()))
    };
    let same = node(".BCASE-PROBE").is_some_and(|there| node(".bcase-probe") == Some(there));
    fs::remove_file(&probe).unwrap_or_else(|why| panic!("the probe goes: {why}"));
    println!("bcase: volume folds case: {same}");
    same
}

/// Every start by the other spelling: refused and unchanged where the volume folds case, a
/// separate session where it does not. Answers whether the volume folds.
fn other_spelling(rig: &Rig) -> bool {
    let uuid = rig.session_of("park");
    if !folds(rig) {
        let meta = text(rig, "park", "meta");
        let absent = "found no session named 'PARK'";
        want(&said(rig, STARTS[1]), 2, &[absent], "no session PARK");
        want(&said(rig, STARTS[0]), 0, &[], "a separate PARK");
        assert_ne!(rig.session_of("PARK"), uuid, "PARK has its own uuid");
        assert_eq!(text(rig, "park", "meta"), meta, "park keeps its record");
        return false;
    }
    let before = seen(rig);
    for form in STARTS {
        let what = format!("ae {form:?}");
        want(&said(rig, form), 2, &["'park'", "ae park"], &what);
        assert_eq!(seen(rig), before, "{what} changed nothing");
    }
    true
}

#[test]
fn bcase_another_spelling_of_a_stopped_session_is_refused_and_named() {
    let rig = base("bcase-stopped");
    started(&rig, "park");
    rig.stop_tmux("park");
    assert!(panes(&rig, "park").is_empty(), "the premise: park stopped");
    other_spelling(&rig);
}

#[test]
fn bcase_another_spelling_of_a_running_session_changes_nothing() {
    let rig = base("bcase-running");
    started(&rig, "park");
    let running = panes(&rig, "park");
    assert!(!running.is_empty(), "the premise: park runs");
    let folded = other_spelling(&rig);
    let before = seen(&rig);
    let stop = said(&rig, &["stop", "PARK"]);
    if folded {
        want(&stop, 1, &["'park'", "ae stop park"], "ae stop PARK");
        assert_eq!(seen(&rig), before, "a stop by the other spelling");
    } else {
        want(&stop, 0, &[], "the separate PARK stops");
    }
    assert_eq!(panes(&rig, "park"), running, "park kept its panes");
}

/// `park` appears after the start of `PARK` looked and before it owns the name.
#[test]
fn bcase_a_create_that_waited_refuses_the_other_spelling() {
    waited("bcase-waited", "--local");
}

/// The working copy is an effect too. One left at the other spelling would also stop the next
/// start of the stopped `park`, because ae would take it for a copy of `park`.
#[test]
fn bcase_a_copy_that_waited_leaves_nothing_behind() {
    waited("bcase-late-copy", "--copy");
}

/// A start of `PARK` that sees no session before its lock, and `park` once it has the lock.
fn waited(tag: &str, mode: &str) {
    let rig = base(tag);
    let copies = mode == "--copy";
    let (mut from, mut uuid) = (rig.scratch.to_path_buf(), ID.to_owned());
    if copies {
        uuid = started(&rig, "park");
        rig.stop_tmux("park");
        from.push("project");
        fs::create_dir(&from).unwrap_or_else(|why| panic!("the project: {why}"));
    } else {
        made(&rig, "park");
    }
    let folded = folds(&rig);
    let aside = rig.root.join("park-aside");
    fs::rename(rig.dir("park"), &aside).unwrap_or_else(|why| panic!("park goes: {why}"));
    let lock = rig.root.join("sessions/.lifecycle.PARK.lock");
    let held = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&lock)
        .unwrap_or_else(|why| panic!("the lock opens: {why}"));
    held.try_lock()
        .unwrap_or_else(|why| panic!("the fixture holds the lock: {why}"));

    let mut command = rig.command(None);
    command
        .current_dir(&from)
        .args([ae::cli::LAUNCH, "--home"])
        .arg(&rig.root)
        .arg("--cwd")
        .arg(&from)
        .arg("--global")
        .arg(&rig.config)
        .args(["--server-kind", "socket", "--server"])
        .arg(&rig.socket)
        .args(["--no-attach", "--test-pre-lock-marker", "--"])
        .args([mode, "PARK"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Dropped before `held`: a failed premise kills and reaps it while the lock still stands.
    let mut child = command
        .spawn()
        .unwrap_or_else(|why| panic!("the start of PARK: {why}"));
    let marker = rig.root.join(ae::session_launch::TEST_PRE_LOCK_MARKER);
    let deadline = Instant::now() + CEILING;
    while !marker.is_file() {
        assert!(Instant::now() < deadline, "the start never got to its lock");
        std::thread::sleep(Duration::from_millis(10));
    }
    // The lock comes before the copy, so none may show while the start cannot have the lock.
    // A product that copies first shows it in this time. A right one never does.
    let stands = || fs::symlink_metadata(rig.root.join("worktrees/PARK")).is_ok();
    let watched = Instant::now() + Duration::from_secs(3);
    while copies && !stands() && Instant::now() < watched {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!stands(), "a copy before the lock");
    assert!(matches!(child.try_wait(), Ok(None)), "the start waits");
    fs::rename(&aside, rig.dir("park")).unwrap_or_else(|why| panic!("park is back: {why}"));
    let before = seen(&rig);
    let meta = text(&rig, "park", "meta");
    drop(held);

    let out = child
        .wait_with_output()
        .unwrap_or_else(|why| panic!("the start of PARK ends: {why}"));
    let got = (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    );
    if folded {
        want(&got, 2, &["'park'", "ae park"], "the start that waited");
        assert_eq!(seen(&rig), before, "the start that waited changed nothing");
        assert!(!got.1.contains("Creating full copy"), "it began: {got:?}");
    } else {
        want(&got, 0, &[], "a separate PARK");
        assert_ne!(rig.session_of("PARK"), uuid, "PARK has its own uuid");
        assert_eq!(text(&rig, "park", "meta"), meta, "park keeps its record");
        assert_eq!(got.1.contains("Creating full copy"), copies, "{got:?}");
    }
    if copies {
        want(&said(&rig, &["park", "--no-attach"]), 0, &[], "park starts");
        assert_eq!(rig.session_of("park"), uuid, "park is the same session");
    }
}

/// An older ae could start both names on one directory. The way back must stay open.
#[test]
fn bcase_a_twin_of_an_older_ae_can_still_be_stopped() {
    let rig = base("bcase-twin");
    started(&rig, "park");
    let running = panes(&rig, "park");
    rig.tmux(&["new-session", "-d", "-s", "PARK", "exec sleep 600"]);
    let uuid = rig.session_of("park");
    rig.tmux(&["set-option", "-t", "PARK", "@ae_session_uuid", &uuid]);
    assert_eq!(panes(&rig, "PARK").len(), 1, "the premise: the twin runs");
    let stop = said(&rig, &["stop", "PARK"]);
    if folds(&rig) {
        want(&stop, 0, &[], "ae stop PARK");
        assert!(panes(&rig, "PARK").is_empty(), "the twin is gone");
    } else {
        want(
            &stop,
            1,
            &["Session 'PARK' not found."],
            "no record of PARK",
        );
    }
    assert_eq!(panes(&rig, "park"), running, "park kept its panes");
}

#[test]
fn bcase_an_old_name_after_a_live_rename_names_the_new_one() {
    let rig = base("bcase-live");
    made(&rig, "toy");
    want(&rig.rename("toy", "zoo"), 0, &[], "the live rename");
    assert_alias_points_at(&rig, "toy", "zoo");
    let before = seen(&rig);
    let now = "a session named 'toy' was renamed; that session is now 'zoo'";
    let forms: [(&[&str], i32, &str); 4] = [
        (&["toy", "--no-attach"], 2, "ae zoo"),
        (&["toy", "--resume", "--no-attach"], 2, "ae zoo"),
        (&["@toy", "memo", "add", "leak"], 1, "ae @zoo"),
        (&["stop", "toy"], 1, "ae stop zoo"),
    ];
    for (form, code, command) in forms {
        let got = said(&rig, form);
        want(&got, code, &[now, command], &format!("ae {form:?}"));
        assert!(!got.2.contains("'toy' is now"), "history only: {got:?}");
        assert_eq!(seen(&rig), before, "ae {form:?} changed nothing");
    }
    assert_eq!(text(&rig, "zoo", "memo.tsv"), "", "`ae @toy` ran nothing");
    // The other spelling folds to the link. It must not take the link away.
    if folds(&rig) {
        want(
            &said(&rig, &["TOY", "--no-attach"]),
            2,
            &["'toy'"],
            "ae TOY",
        );
        assert_eq!(seen(&rig), before, "ae TOY changed nothing");
    }
}

#[test]
fn bcase_an_old_name_after_a_stopped_rename_names_the_new_one() {
    let rig = base("bcase-carried");
    let uuid = started(&rig, "zoo");
    rig.stop_tmux("zoo");
    want(&rig.rename("zoo", "park"), 0, &[], "the stopped rename");
    assert_carrier(&rig, "park", &uuid);
    let old = |now: &str| {
        let before = seen(&rig);
        let got = said(&rig, &["zoo", "--no-attach"]);
        let moved = format!("a session named 'zoo' was renamed; that session is now '{now}'");
        want(&got, 2, &[&moved, &format!("ae {now}")], "ae zoo");
        assert!(!got.2.contains("'zoo' is now"), "history only: {got:?}");
        assert_eq!(seen(&rig), before, "ae zoo changed nothing");
    };
    old("park");
    // The record still says `park`. The uuid finds the session under its later name.
    want(
        &said(&rig, &["park", "--no-attach"]),
        0,
        &[],
        "park resumes",
    );
    want(&rig.rename("park", "dock"), 0, &[], "the live rename");
    assert_alias_points_at(&rig, "park", "dock");
    assert_eq!(rig.session_of("dock"), uuid, "dock is the same session");
    old("dock");
}

/// The completed record of the stopped rename from `zoo` holds `uuid`, and `zoo` is free.
fn assert_carrier(rig: &Rig, new: &str, uuid: &str) {
    let file = format!("sessions/.rename.zoo.{new}.intent");
    let record = fs::read_to_string(rig.root.join(file)).unwrap_or_default();
    for row in ["phase=complete".to_owned(), format!("session_id={uuid}")] {
        assert!(record.lines().any(|line| line == row), "{row}: {record}");
    }
    assert!(fs::symlink_metadata(rig.dir("zoo")).is_err(), "zoo is free");
}

/// `old` has no proof: the refusals keep their codes and texts, and none of the sessions
/// `others`, which a wrong reader could take for the successor, is named or suggested.
fn unproved(rig: &Rig, old: &str, others: &[&str], what: &str) {
    let link = fs::symlink_metadata(rig.dir(old)).is_ok();
    let absent = format!("found no session named '{old}'");
    let (at, stop) = if link {
        let stop = format!("Session '{old}' is not running.");
        ("is not a plain directory".to_owned(), stop)
    } else {
        let stop = format!("Session '{old}' not found.");
        (format!("no session '{old}'"), stop)
    };
    let before = seen(rig);
    let short = format!("@{old}");
    let forms: [(&[&str], i32, &str); 3] = [
        (&[old, "--resume", "--no-attach"], 2, &absent),
        (&[&short, "memo", "read"], 1, &at),
        (&["stop", old], 1, &stop),
    ];
    for (form, code, word) in forms {
        let got = said(rig, form);
        want(&got, code, &[word], &format!("{what}: ae {form:?}"));
        for claim in ["was renamed", "session is now"] {
            let told = got.1.contains(claim) || got.2.contains(claim);
            assert!(!told, "{what}: a claim in {got:?}");
        }
        assert!(!named(&got, others), "{what}: {others:?} in {got:?}");
        assert_eq!(seen(rig), before, "{what}: ae {form:?} changed nothing");
    }
}

/// The check itself: a bare suggestion after the old text counts, in either stream.
#[test]
fn bcase_the_name_check_sees_a_bare_suggestion() {
    let hears = |out: &str, err: &str| {
        let said = (Some(1), out.to_owned(), err.to_owned());
        named(&said, &["park", "dock"])
    };
    let old = "Session 'zoo' not found.";
    assert!(!hears("", old), "the old text alone");
    assert!(!hears("", "/tmp/parked/dock2"), "other words");
    assert!(hears("", &format!("{old} Try ae stop dock.")), "stderr");
    assert!(hears("Try ae @park memo read", old), "stdout");
}

/// The rename row alone: each time the uuid is held by one session and the link is good.
#[test]
fn bcase_a_link_without_its_rename_row_names_nobody() {
    let rig = base("bcase-row");
    made(&rig, "toy");
    want(&rig.rename("toy", "zoo"), 0, &[], "the live rename");
    let log = rig.dir("zoo").join("events.jsonl");
    let rows = text(&rig, "zoo", "events.jsonl");
    let (renames, rest): (Vec<&str>, Vec<&str>) = rows
        .lines()
        .partition(|row| row.contains(r#""action":"rename""#));
    assert!(
        matches!(renames[..], [row] if row.contains("toy -> zoo")),
        "the premise, one rename row: {rows}"
    );
    let write = |rows: &[&str]| {
        let body: String = rows.iter().flat_map(|row| [*row, "\n"]).collect();
        fs::write(&log, body).unwrap_or_else(|why| panic!("the log of zoo: {why}"));
        assert_alias_points_at(&rig, "toy", "zoo");
        assert_eq!(rig.session_of("zoo"), ID, "the uuid did not change");
    };
    write(&rest);
    unproved(&rig, "toy", &["zoo"], "no rename row");

    // A row that names a target uuid must name the uuid of this session.
    let member = format!(r#""target_session_id":"{OTHER}","action""#);
    let foreign = renames[0].replacen(r#""action""#, &member, 1);
    let parsed = ae::events::Event::parse_line(&foreign);
    let id = ae::events::RoutingMember::Value(OTHER.to_owned());
    assert!(
        parsed.is_ok_and(|row| row.action == "rename" && row.target_session_id == id),
        "the premise, a readable row: {foreign}"
    );
    let mut bound = rest;
    bound.push(&foreign);
    write(&bound);
    unproved(&rig, "toy", &["zoo"], "the row of another uuid");

    // The directory went by hand and the link stayed. The start that takes the free name
    // removes it. An older ae did not, so the same link comes back after the start.
    rig.stop_tmux("zoo");
    fs::remove_dir_all(rig.dir("zoo")).unwrap_or_else(|why| panic!("zoo goes: {why}"));
    let link = rig.readlink("toy");
    let uuid = started(&rig, "zoo");
    assert_ne!(uuid, ID, "the premise: another session");
    let gone = fs::symlink_metadata(rig.dir("toy")).map_err(|why| why.kind());
    assert_eq!(gone.err(), Some(std::io::ErrorKind::NotFound), "toy goes");
    std::os::unix::fs::symlink(link, rig.dir("toy")).unwrap_or_else(|why| panic!("toy: {why}"));
    assert_alias_points_at(&rig, "toy", "zoo");
    assert!(!text(&rig, "zoo", "events.jsonl").contains("toy -> "));
    unproved(&rig, "toy", &["zoo"], "a new session behind the link");

    // Without proof a plain start still creates.
    let meta = text(&rig, "zoo", "meta");
    let got = said(&rig, &["toy", "--no-attach"]);
    want(&got, 0, &[], "ae toy");
    assert!(!named(&got, &["zoo"]), "no successor: {got:?}");
    assert!(fs::read_link(rig.dir("toy")).is_err(), "toy is no link now");
    let toy = rig.session_of("toy");
    assert!(
        ![ID, uuid.as_str(), ""].contains(&toy.as_str()),
        "a new toy"
    );
    assert_eq!(text(&rig, "zoo", "meta"), meta, "zoo keeps its record");
}

/// The uuid alone: the record is complete, or the link and the row are good.
#[test]
fn bcase_a_trace_without_its_one_uuid_names_nobody() {
    let end = ["end", "park", "-f", "--keep-history"];
    let stopped = |rig: &Rig, new: &str| {
        let uuid = started(rig, "zoo");
        rig.stop_tmux("zoo");
        want(&rig.rename("zoo", new), 0, &[], "the stopped rename");
        assert_carrier(rig, new, &uuid);
        uuid
    };

    // The recorded new name fits, but another session has it now.
    let rig = base("bcase-changed");
    let first = stopped(&rig, "park");
    want(&said(&rig, &end), 0, &[], "park ends");
    assert_ne!(started(&rig, "park"), first, "the premise: a changed uuid");
    assert_carrier(&rig, "park", &first);
    unproved(&rig, "zoo", &["park"], "a changed uuid");

    // The link and the row are good, but two directories hold the uuid.
    let rig = base("bcase-copied");
    made(&rig, "toy");
    want(&rig.rename("toy", "zoo"), 0, &[], "the live rename");
    let copy = rig.dir("zoo2");
    fs::create_dir(&copy).unwrap_or_else(|why| panic!("the copy: {why}"));
    for file in ["meta", "events.jsonl"] {
        fs::copy(rig.dir("zoo").join(file), copy.join(file))
            .unwrap_or_else(|why| panic!("the copy of {file}: {why}"));
    }
    assert!(text(&rig, "zoo", "events.jsonl").contains("toy -> zoo"));
    assert_eq!(["zoo", "zoo2"].map(|name| rig.session_of(name)), [ID, ID]);
    unproved(&rig, "toy", &["zoo", "zoo2"], "a copied uuid");

    // The name was used again. The later session is itself, never the earlier one.
    let rig = base("bcase-reused");
    let first = stopped(&rig, "park");
    let meta = text(&rig, "park", "meta");
    let second = started(&rig, "zoo");
    let got = said(&rig, &["zoo", "--no-attach"]);
    want(&got, 0, &[], "the later zoo opens");
    assert!(!named(&got, &["park", "renamed"]), "no old story: {got:?}");
    assert_eq!(rig.session_of("zoo"), second, "the later zoo is itself");
    assert_eq!(text(&rig, "park", "meta"), meta, "park keeps its record");
    rig.stop_tmux("zoo");
    want(&rig.rename("zoo", "dock"), 0, &[], "the second rename");
    assert_carrier(&rig, "park", &first);
    assert_carrier(&rig, "dock", &second);
    unproved(&rig, "zoo", &["park", "dock"], "two sessions had it");
    want(&said(&rig, &end), 0, &[], "park ends");
    unproved(&rig, "zoo", &["park", "dock"], "one of the two ended");
}
