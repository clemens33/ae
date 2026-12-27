//! `ae @<session> <helper> …`, black-box: the short spelling of a helper link.
//!
//! The subject is a route, so every test here runs the shipped binary. What is
//! being proven is that the marked spelling reaches the SAME helper, against
//! the session it names and no other, while carrying none of the things a
//! session directory cannot grant: not a launch, not a path out of the
//! sessions root, and above all not an identity.
//!
//! No tmux: the runner is pinned to a socket in a directory that does not
//! exist, so a route that fell through to a launch could not hide it.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixtures build and inspect real directories; the capability boundary is \
              about what PRODUCT code may reach"
)]

use std::fs;
use std::path::{Path, PathBuf};

use super::cli::{ae, helper};

/// A scratch state root with its `sessions/` directory, per test.
fn scratch(tag: &str) -> PathBuf {
    let dir = super::cli::OwnedScratch::root("sh", tag).keep();
    assert!(
        fs::create_dir_all(dir.join("sessions")).is_ok(),
        "a scratch state root"
    );
    dir
}

/// One session directory, the way a launch leaves it on disk.
fn plant(root: &Path, name: &str) -> PathBuf {
    let dir = root.join("sessions").join(name);
    assert!(fs::create_dir_all(&dir).is_ok(), "the session dir");
    dir
}

/// One helper LINK in `dir`, the way a launch publishes it.
fn link(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let _ = fs::remove_file(&path);
    assert!(
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), &path).is_ok(),
        "a {name} link"
    );
    path
}

/// The public `ae` over `root`, with NO pane identity at all.
fn run(root: &Path, argv: &[&str]) -> (Option<i32>, String, String) {
    let out = ae()
        .env("HOME", root)
        .env("AE_HOME", root)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args(argv)
        .output()
        .expect("the ae binary should run");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The same tail through the session's own LINK — the spelling the short form
/// is a second spelling of.
fn through_link(root: &Path, path: &Path, argv: &[&str]) -> (Option<i32>, String, String) {
    let out = helper(path)
        .env("HOME", root)
        .env("AE_HOME", root)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args(argv)
        .output()
        .expect("the helper link should run");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The names under `<root>/sessions`, sorted — the sweep every refusal owes.
fn sessions(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root.join("sessions"))
        .expect("the sessions root")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn every_helper_answers_help_before_session_work() {
    let root = scratch("help");
    let dir = plant(&root, "demo");
    fs::write(dir.join("meta"), "invalid session metadata\n").expect("hostile meta");
    fs::write(dir.join("events.jsonl"), "").expect("empty journal");
    for helper in ae::shim::HELPERS {
        link(&dir, helper.name);
    }
    let snapshot = || {
        let mut names: Vec<_> = fs::read_dir(&dir)
            .expect("session contents")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        names.sort();
        (
            names,
            fs::read(dir.join("meta")).expect("meta bytes"),
            fs::read(dir.join("events.jsonl")).expect("journal bytes"),
        )
    };
    let before = snapshot();
    for helper in ae::shim::HELPERS {
        for flag in ["--help", "-h"] {
            let got = through_link(&root, &dir.join(helper.name), &[flag, "ignored"]);
            assert_eq!(got.0, Some(0), "{} {flag}: {got:?}", helper.name);
            assert!(
                got.1.starts_with(&format!("Usage: {}", helper.name)),
                "{got:?}"
            );
            assert!(got.1.lines().count() >= 2, "usage and purpose: {got:?}");
            assert!(got.2.is_empty(), "{got:?}");
            assert_eq!(snapshot(), before, "{} {flag} wrote state", helper.name);
            assert_eq!(run(&root, &["@demo", helper.name, flag]), got);
        }
    }
    assert_eq!(snapshot(), before, "short help wrote state");
}

#[test]
fn short_helper_help_needs_no_session_directory() {
    let root = scratch("help-absent");
    for flag in ["--help", "-h"] {
        let got = run(&root, &["@missing", "relaunch", flag]);
        assert_eq!(got.0, Some(0), "{got:?}");
        assert!(got.1.starts_with("Usage: relaunch"), "{got:?}");
        assert!(got.2.is_empty(), "{got:?}");
        assert!(sessions(&root).is_empty(), "help created a session");
    }
}

#[test]
fn the_short_form_runs_the_named_sessions_own_helper() {
    let root = scratch("round-trip");
    let demo = plant(&root, "demo");
    let other = plant(&root, "other");

    let (code, _, stderr) = run(&root, &["@demo", "memo", "add", "--topic", "t", "hello"]);
    assert_eq!(code, Some(0), "{stderr}");
    let (code, stdout, stderr) = run(&root, &["@demo", "memo", "read"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(stdout.contains("hello"), "the memo reads back: {stdout}");

    // The TRANSLATED directory is the one that was named, and only it.
    assert!(demo.join("memo.tsv").exists(), "the memo landed in 'demo'");
    assert!(
        !other.join("memo.tsv").exists(),
        "a second session was written to"
    );
    // And the tail reached the helper untouched: the topic is a helper flag,
    // never a word the route ate.
    let (_, stdout, _) = run(&root, &["@demo", "memo", "read", "--topic", "t"]);
    assert!(stdout.contains("hello"), "the tail survived: {stdout}");
}

#[test]
fn the_short_form_and_the_link_are_one_helper() {
    let root = scratch("equivalence");
    let demo = plant(&root, "demo");
    let send = link(&demo, "send");
    let memo = link(&demo, "memo");

    // A read, and a write whose target does not resolve: both spellings answer
    // byte for byte, because there is one helper behind them.
    assert_eq!(
        run(&root, &["@demo", "memo", "read"]),
        through_link(&root, &memo, &["read"]),
        "memo read"
    );
    assert_eq!(
        run(&root, &["@demo", "send", "nobody", "hi"]),
        through_link(&root, &send, &["nobody", "hi"]),
        "send to an unresolvable target"
    );
}

/// `list` and `show <topic>` are words of the ONE memo helper, so the link and
/// the short form answer both as the read they name. A topic that looks like
/// help is still a topic: only a leading flag asks for help.
#[test]
fn memo_list_and_show_answer_alike_through_the_link_and_the_short_form() {
    let root = scratch("memo-alias");
    let demo = plant(&root, "demo");
    let memo = link(&demo, "memo");
    let filed = "t0\tlead\ttwo words\told\nt1\tlead\ttwo words\tnew\nt2\tlead\t--help\tflag\n";
    fs::write(demo.join("memo.tsv"), filed).expect("a memo to read");

    let mut seen = std::collections::BTreeSet::new();
    let mut wrong = Vec::new();
    for (alias, read) in [
        (vec!["list"], vec!["read"]),
        (
            vec!["show", "two words"],
            vec!["read", "--topic", "two words"],
        ),
        (vec!["show", ""], vec!["read", "--topic", ""]),
        (vec!["show", "--help"], vec!["read", "--topic", "--help"]),
    ] {
        let expected = through_link(&root, &memo, &read);
        assert_eq!((expected.0, expected.2.as_str()), (Some(0), ""), "{read:?}");
        let short = [vec!["@demo", "memo"], alias.clone()].concat();
        for (route, answer) in [
            ("link", through_link(&root, &memo, &alias)),
            ("short form", run(&root, &short)),
        ] {
            if answer != expected {
                wrong.push(format!(
                    "{alias:?} by the {route}: exit {:?}, {:?}",
                    answer.0, answer.2
                ));
            }
        }
        assert!(
            seen.insert(expected.1),
            "CONTROL: {read:?} is no new answer"
        );
    }
    assert_eq!(
        fs::read_to_string(demo.join("memo.tsv")).expect("the memo"),
        filed,
        "a read changed the memo"
    );
    assert!(!demo.join("events.jsonl").exists(), "a read was announced");
    assert!(wrong.is_empty(), "not the read's answer: {wrong:#?}");
}

/// The help and the usage error both name the two words, so a caller who
/// guessed another one finds them. Only the words are pinned, `show` with an
/// operand; the "shows" of the prose is not the verb.
#[test]
fn memo_help_and_usage_error_both_name_list_and_show() {
    let root = scratch("memo-words");
    let memo = link(&plant(&root, "demo"), "memo");
    let (helped, help, _) = through_link(&root, &memo, &["--help"]);
    let (refused, _, usage) = through_link(&root, &memo, &["nosuch"]);
    assert_eq!((helped, refused), (Some(0), Some(2)), "{help}{usage}");

    let mut wrong = Vec::new();
    for (place, text) in [("help", help), ("usage error", usage)] {
        let mut words = text.split(|c: char| !c.is_alphanumeric());
        if !words.any(|word| word == "list") || !text.contains("show <") {
            wrong.push(format!("{place}: {text}"));
        }
    }
    assert!(wrong.is_empty(), "`list` or `show <…>` missing: {wrong:#?}");
}

#[test]
fn the_short_form_shares_the_one_translation_table() {
    let root = scratch("aliases");
    plant(&root, "demo");

    // `mark-done` is `state done <reason>` — a FIXED PREFIX, and the only way
    // the short form has it is by reading the one table. Bare `state` is the
    // read and exits 0; `mark-done` with no reason is a DECLARATION, which
    // needs a caller identity this shell does not have.
    let (read, _, _) = run(&root, &["@demo", "state"]);
    assert_eq!(read, Some(0), "bare state is the read");
    let (declared, _, stderr) = run(&root, &["@demo", "mark-done"]);
    assert_eq!(
        declared,
        Some(1),
        "mark-done carries its 'done' prefix into a declaration: {stderr}"
    );
    assert!(stderr.contains(ae::state::NO_IDENTITY), "{stderr}");

    // And an alias answers exactly as the name it aliases.
    assert_eq!(
        run(&root, &["@demo", "peak", "lead", "5"]),
        run(&root, &["@demo", "peek", "lead", "5"]),
        "peak IS peek"
    );
}

#[test]
fn every_helper_name_is_reachable_through_the_marker() {
    let root = scratch("catalog");
    plant(&root, "demo");
    // The whole table is pinned purely in `shim`; this is the black-box
    // sample that proves the pure pin is about the shipped route.
    //
    // A helper's OWN usage error and the marker's are both exit 2, so the code
    // discriminates nothing: the text does. A known name must be answered by
    // the helper it names, never by the route.
    for name in ["memo", "state", "requests", "mark-done", "peak"] {
        let (_, _, stderr) = run(&root, &["@demo", name, "--help-is-not-a-thing"]);
        assert!(
            !stderr.contains("ae @<session> <helper>"),
            "'{name}' is a helper, so the marker never refuses it: {stderr}"
        );
    }
    let (code, stdout, stderr) = run(&root, &["@demo", "nosuch", "x"]);
    assert_eq!(code, Some(2), "an unknown helper is a usage error");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("ae @<session> <helper>"), "{stderr}");
}

#[test]
fn a_malformed_marked_argv_is_a_usage_error_that_reads_nothing() {
    let root = scratch("usage");
    plant(&root, "demo");
    for argv in [
        vec!["@"],
        vec!["@", "memo", "read"],
        vec!["@demo"],
        vec!["@demo", "nosuch"],
        vec!["@..", "memo", "read"],
        vec!["@../escape", "memo", "read"],
        vec!["@demo/../other", "memo", "read"],
        vec!["@-lead", "memo", "read"],
        vec!["@.hidden", "memo", "read"],
    ] {
        let (code, stdout, stderr) = run(&root, &argv);
        assert_eq!(code, Some(2), "{argv:?}: {stdout}{stderr}");
        assert!(stdout.is_empty(), "{argv:?} wrote to stdout: {stdout}");
        assert!(
            stderr.contains("Usage: ae @<session> <helper>"),
            "{argv:?} must name the accepted spelling: {stderr}"
        );
    }
    assert_eq!(sessions(&root), ["demo"], "a usage error created a session");
}

#[test]
fn a_target_that_is_not_a_plain_session_directory_refuses_before_the_helper() {
    let root = scratch("targets");
    let demo = plant(&root, "demo");
    let elsewhere = root.join("elsewhere");
    assert!(
        fs::create_dir_all(&elsewhere).is_ok(),
        "an outside directory"
    );

    assert!(
        fs::write(root.join("sessions").join("afile"), "not a session").is_ok(),
        "a regular file where a session would be"
    );
    assert!(
        std::os::unix::fs::symlink(&elsewhere, root.join("sessions").join("alink")).is_ok(),
        "a symlink to a real directory"
    );
    assert!(
        std::os::unix::fs::symlink(root.join("nothing"), root.join("sessions").join("adangle"))
            .is_ok(),
        "a dangling symlink"
    );

    // ABSENT: exit 1, and it says where it looked.
    let (code, stdout, stderr) = run(&root, &["@missing", "memo", "read"]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("no session 'missing'"), "{stderr}");

    // PRESENT BUT NOT A PLAIN DIRECTORY: exit 1, unfollowed, every kind.
    for name in ["afile", "alink", "adangle"] {
        let (code, stdout, stderr) = run(&root, &[&format!("@{name}"), "memo", "add", "leak"]);
        assert_eq!(code, Some(1), "{name}: {stdout}{stderr}");
        assert!(stdout.is_empty(), "{name}: {stdout}");
        assert!(
            stderr.contains("is not a plain directory"),
            "{name}: {stderr}"
        );
    }
    // Nothing was followed and nothing was created on the way.
    assert!(
        !elsewhere.join("memo.tsv").exists(),
        "the symlink was followed"
    );
    assert!(!root.join("nothing").exists(), "the dangle was created");
    assert!(
        !demo.join("memo.tsv").exists(),
        "an unrelated session wrote"
    );
    assert_eq!(
        fs::read_to_string(root.join("sessions").join("afile")).unwrap_or_default(),
        "not a session",
        "the regular file was written through"
    );
}

/// A session RETAINED from before the current name grammar is still addressed
/// by every other consumer (`lib.rs::session_name_usable`), but the marker asks
/// the grammar alone. So it is reachable by its LINK and refused by the short
/// form — and the refusal has to hand over the spelling that works, or the
/// session reads as unreachable.
#[test]
fn a_pre_grammar_session_is_link_only_and_the_refusal_says_so() {
    let root = scratch("legacy");
    // A name the grammar refuses, on disk as a real direct-child directory:
    // exactly what the migration rule keeps working.
    let legacy = plant(&root, "old.session");
    let memo = link(&legacy, "memo");

    let (code, stdout, stderr) = run(&root, &["@old.session", "memo", "add", "kept"]);
    assert_eq!(code, Some(2), "the marker takes canonical names only");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(
        stderr.contains("'old.session' is not a session name"),
        "the refusal names the cause: {stderr}"
    );
    assert!(
        stderr.contains("the session's own link stays valid"),
        "the refusal must hand over the spelling that works: {stderr}"
    );
    assert!(
        !legacy.join("memo.tsv").exists(),
        "a refused call wrote to the legacy session"
    );

    // And that spelling really is the one that works.
    let (code, _, stderr) = through_link(&root, &memo, &["add", "kept"]);
    assert_eq!(code, Some(0), "the link still serves it: {stderr}");
    assert!(legacy.join("memo.tsv").exists(), "the link wrote");
}

#[test]
fn the_marker_grants_no_caller_identity() {
    let root = scratch("identity");
    let demo = plant(&root, "demo");
    let state = link(&demo, "state");

    // `state` is a WRITER that needs to know who is declaring. Naming the
    // session in the argv answers a different question, so it refuses — and it
    // refuses exactly as the link does.
    let short = run(&root, &["@demo", "state", "working", "nothing should land"]);
    let path = through_link(&root, &state, &["working", "nothing should land"]);
    assert_eq!(short.0, Some(1), "{short:?}");
    assert_eq!(
        short.2,
        format!("{}\n", ae::state::NO_IDENTITY),
        "{short:?}"
    );
    assert_eq!(short, path, "the typed session is not an identity");
    assert!(
        !demo.join("events.jsonl").exists(),
        "a refused declaration opened a ledger"
    );

    // A FOREIGN pane is still foreign: a pane id on a server that cannot
    // answer proves no identity, and the marker does not supply one.
    let foreign = |argv: &[&str]| {
        let out = ae()
            .env("HOME", &root)
            .env("AE_HOME", &root)
            .env(
                "TMUX",
                format!("{},0,0", root.join("no-server.sock").display()),
            )
            .env("TMUX_PANE", "%99")
            .args(argv)
            .output()
            .expect("the ae binary should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let short = foreign(&["@demo", "state", "working", "still nothing"]);
    assert_eq!(short.0, Some(1), "{short:?}");
    assert!(
        !demo.join("events.jsonl").exists(),
        "a foreign pane declared through the marker"
    );
}

#[test]
fn a_helper_word_without_the_marker_is_not_the_short_form() {
    let root = scratch("unmarked");
    let demo = plant(&root, "demo");
    assert!(
        fs::write(
            demo.join("memo.tsv"),
            "1970-01-01T00:00:00Z\thuman\tt\tsecret\n"
        )
        .is_ok(),
        "a memo to read"
    );
    // Marked, it reads.
    let (code, stdout, stderr) = run(&root, &["@demo", "memo", "read"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(stdout.contains("secret"), "{stdout}");

    // Unmarked, `memo` is a word for the ordinary route — never this session's
    // helper, and never a new session either.
    for argv in [vec!["memo", "read"], vec!["demo", "memo", "read"]] {
        let (code, stdout, stderr) = run(&root, &argv);
        assert_ne!(code, Some(0), "{argv:?}: {stdout}{stderr}");
        assert!(
            !stdout.contains("secret"),
            "{argv:?} entered helper dispatch: {stdout}"
        );
    }
    assert_eq!(
        sessions(&root),
        ["demo"],
        "the unmarked route created state"
    );
}

#[test]
fn a_marked_word_never_becomes_a_launch() {
    let root = scratch("never-launch");
    plant(&root, "demo");
    // Every refusal class, over a name no session holds: none of them may fall
    // through to the route that would create one.
    for argv in [
        vec!["@fresh"],
        vec!["@fresh", "nosuch"],
        vec!["@fresh", "memo", "read"],
        vec!["@fresh", "spawn", "worker", "--using", "cl"],
    ] {
        let (code, stdout, stderr) = run(&root, &argv);
        assert!(
            matches!(code, Some(1 | 2)),
            "{argv:?}: {code:?} {stdout}{stderr}"
        );
        assert!(
            !root.join("sessions").join("fresh").exists(),
            "{argv:?} created a session"
        );
    }
    assert_eq!(sessions(&root), ["demo"]);
    for residue in [".lifecycle.fresh.lock", "fresh"] {
        assert!(
            !root.join(residue).exists() && !root.join("sessions").join(residue).exists(),
            "{residue} was left behind"
        );
    }
}

/// A tmux server recorded as `demo`'s own, which answers and holds no
/// Telegram bridge: the one state in which `say` can PROVE a bridge is
/// stopped. `rows` are further meta rows; the returned closure runs tmux on
/// that server.
fn server_without_a_bridge(root: &Path, demo: &Path, rows: &str) -> impl Fn(&[&str]) -> bool {
    assert!(
        super::phase2::tmux_present(root),
        "tmux is not runnable here, so the stopped/running split cannot be proven"
    );
    let socket = root.join("s.sock");
    let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(socket.clone()));
    let meta = format!(
        "session=demo\ntmux_server_kind=socket\ntmux_server={}\n{rows}",
        socket.display()
    );
    assert!(
        fs::write(demo.join("meta"), meta).is_ok(),
        "a recorded server"
    );
    let root = root.to_path_buf();
    let tmux = move |args: &[&str]| {
        let mut argv = ae::tmux::server_args(&server);
        argv.extend(args.iter().map(|arg| String::from(*arg)));
        super::phase2::run_tmux(&argv, &root).0
    };
    assert!(
        tmux(&["new-session", "-d", "-s", "elsewhere"]),
        "the fixture server must start"
    );
    tmux
}

/// The config an `AE_HOME` of `root` reads.
fn configure(path: &Path, body: &str) {
    assert!(
        fs::write(path, body).is_ok(),
        "a config at {}",
        path.display()
    );
}

const TELEGRAM_ON: &str = "[telegram]\nenabled = true\n";
const LEAD_PAIR: &str =
    "schema=2\nlayout=lead-pair\nseat.main=lead\nseat.worker.0=colead\nseat.spawned.0=scout\n";

/// Observe a pane in the fixture server, with an explicit seat stamp.
fn say_caller(
    root: &Path,
    tmux: &impl Fn(&[&str]) -> bool,
) -> impl Fn(&str, &str, &str) -> (Option<i32>, String, String) {
    assert!(tmux(&["rename-session", "-t", "elsewhere", "demo"]));
    let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(root.join("s.sock")));
    let mut argv = ae::tmux::server_args(&server);
    argv.extend(["display-message", "-p", "-t", "demo:", "#{pane_id}"].map(String::from));
    let (ok, pane) = super::phase2::run_tmux(&argv, root);
    assert!(ok && pane.trim().starts_with('%'), "{pane:?}");
    let root = root.to_path_buf();
    move |slot, name, text| {
        assert!(tmux(&[
            "set-option",
            "-p",
            "-t",
            pane.trim(),
            "@ae_slot",
            slot
        ]));
        assert!(tmux(&[
            "set-option",
            "-p",
            "-t",
            pane.trim(),
            "@ae_agent",
            name
        ]));
        let out = ae()
            .env("HOME", &root)
            .env("AE_HOME", &root)
            .env("TMUX", format!("{},0,0", root.join("s.sock").display()))
            .env("TMUX_PANE", pane.trim())
            .args(["@demo", "say", text])
            .output()
            .expect("the seat's say should run");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

/// A real worker's say is recorded, but only counted in the session's chat.
/// The receipt must direct the worker to a lead seat to reach the human.
#[test]
fn a_worker_say_reports_that_its_text_is_hidden() {
    let root = scratch("say-worker");
    let demo = plant(&root, "demo");
    let tmux = server_without_a_bridge(
        &root,
        &demo,
        "schema=2\nlayout=lead-pair\nseat.main=lead\nseat.worker.0=colead\nseat.spawned.0=scout\n",
    );
    assert!(tmux(&["rename-session", "-t", "elsewhere", "demo"]));
    assert!(tmux(&[
        "set-option",
        "-p",
        "-t",
        "demo:",
        "@ae_slot",
        "spawned.0"
    ]));
    assert!(tmux(&[
        "set-option",
        "-p",
        "-t",
        "demo:",
        "@ae_agent",
        "scout"
    ]));
    let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(root.join("s.sock")));
    let mut argv = ae::tmux::server_args(&server);
    argv.extend(["display-message", "-p", "-t", "demo:", "#{pane_id}"].map(String::from));
    let (ok, pane) = super::phase2::run_tmux(&argv, &root);
    assert!(ok && pane.trim().starts_with('%'), "{pane:?}");

    let mut outcomes = Vec::new();
    for config in ["", TELEGRAM_ON] {
        configure(&root.join("config"), config);
        let out = ae()
            .env("HOME", &root)
            .env("AE_HOME", &root)
            .env("TMUX", format!("{},0,0", root.join("s.sock").display()))
            .env("TMUX_PANE", pane.trim())
            .args(["@demo", "say", "hello"])
            .output()
            .expect("the worker's say should run");
        outcomes.push(out);
    }
    let ledger = fs::read_to_string(demo.join("events.jsonl")).expect("the say lines");
    assert!(tmux(&["kill-server"]), "the fixture server must go");
    let _ = fs::remove_dir_all(&root);

    assert_eq!(ledger.matches("\"actor\":\"scout\"").count(), 2, "{ledger}");
    assert_eq!(
        ledger.matches("\"actor_slot\":\"spawned.0\"").count(),
        2,
        "{ledger}"
    );
    for out in outcomes {
        assert_eq!(out.status.code(), Some(0), "{:?}", out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("Counted in ae chat; text not shown"),
            "{stdout}"
        );
        assert!(stdout.contains("send"), "{stdout}");
        assert!(stdout.contains("lead"), "{stdout}");
        assert!(!stdout.contains("Queued for Telegram"), "{stdout}");
    }
}

/// #161: `say` reports what happened — the line was QUEUED — and, with Telegram
/// configured, names a bridge it can PROVE is stopped. A record naming no
/// server is unknown, and unknown adds nothing: only a real `ae-telegram`
/// session on this session's own recorded server reads as running.
#[test]
fn say_reports_a_queued_line_and_a_bridge_it_can_prove_stopped() {
    let root = scratch("say-queued");
    let demo = plant(&root, "demo");
    configure(&root.join("config"), TELEGRAM_ON);
    let queued =
        "Counted in ae chat; text not shown: hello\nQueued for Telegram bridge (chat): hello\n";
    let tmux = server_without_a_bridge(&root, &demo, LEAD_PAIR);
    let say = say_caller(&root, &tmux);
    let meta = fs::read_to_string(demo.join("meta")).expect("recorded server");

    // No recorded server: nothing can be said about the bridge.
    assert!(fs::write(demo.join("meta"), format!("session=demo\n{LEAD_PAIR}")).is_ok());
    let (code, stdout, stderr) = say("main", "lead", "hello");
    assert_eq!((code, stdout.as_str()), (Some(0), queued), "{stderr}");
    assert!(fs::write(demo.join("meta"), meta).is_ok());

    // A server that answers and holds no bridge: the line says so.
    let (code, stdout, stderr) = say("main", "lead", "hello");
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        format!(
            "{queued}The Telegram bridge is not running \
         (tmux session ae-telegram) — nothing goes to Telegram until it starts; start it with \
         `ae telegram start`.\n"
        )
    );

    // The bridge's own session, and the same line reports the queue alone.
    assert!(
        tmux(&["new-session", "-d", "-s", "ae-telegram"]),
        "the bridge session must start"
    );
    let (code, stdout, stderr) = say("main", "lead", "hello");
    assert_eq!((code, stdout.as_str()), (Some(0), queued), "{stderr}");

    // The 60-character cliff, on the queued line itself.
    for (len, tail) in [(60, ""), (61, "…")] {
        let text = "x".repeat(len);
        let (_, stdout, _) = say("main", "lead", text.as_str());
        assert_eq!(
            stdout,
            format!(
                "Counted in ae chat; text not shown: {head}{tail}\nQueued for Telegram bridge (chat): {head}{tail}\n",
                head = "x".repeat(60)
            )
        );
    }

    assert!(tmux(&["kill-server"]), "the fixture server must go");
    let _ = fs::remove_dir_all(&root);
}

/// Without a `[telegram]` section that says `enabled = true` nothing goes to
/// Telegram: `say` names the views that show the line, ae web and ae chat, and
/// never a bridge or its start command — even over a server that answers and
/// holds no bridge.
#[test]
fn say_names_ae_web_and_chat_alone_without_a_configured_telegram() {
    let root = scratch("say-local");
    let demo = plant(&root, "demo");
    let config = root.join("config");
    let rows = format!(
        "{LEAD_PAIR}meta_agent=true\nlocal_config={}\n",
        root.join("orchestrator.config").display()
    );
    let tmux = server_without_a_bridge(&root, &demo, &rows);
    let say = say_caller(&root, &tmux);

    for body in [
        None,
        Some("[workspace]\nchat = on\n"),
        Some("[telegram]\nenabled = false\n"),
        Some("[telegram]\nchat_id = 1\n"),
        Some("[other]\nenabled = true\n"),
    ] {
        if let Some(body) = body {
            configure(&config, body);
        }
        let (code, stdout, stderr) = say("main", "lead", "hello");
        assert_eq!(
            (code, stdout.as_str()),
            (Some(0), "Recorded for ae web and ae chat: hello\n"),
            "{body:?}: {stderr}"
        );
    }

    // The 60-character cliff holds on this line too.
    for (len, tail) in [(60, ""), (61, "…")] {
        let text = "x".repeat(len);
        let (_, stdout, _) = say("worker.0", "colead", text.as_str());
        assert_eq!(
            stdout,
            format!(
                "Recorded for ae web and ae chat: {}{tail}\n",
                "x".repeat(60)
            )
        );
    }

    let (code, stdout, stderr) = say("spawned.0", "scout", "hello");
    assert_eq!(
        (code, stdout.as_str()),
        (
            Some(0),
            "Counted in ae web and ae chat; text not shown: hello\nUse send or ask to reach your lead.\n"
        ),
        "{stderr}"
    );

    // worker.0 is a lead-pair seat only in that layout.
    let vertical = fs::read_to_string(demo.join("meta"))
        .expect("the orchestrator meta")
        .replace("layout=lead-pair", "layout=vertical");
    assert!(fs::write(demo.join("meta"), vertical).is_ok());
    let (code, stdout, stderr) = say("worker.0", "colead", "hello");
    assert_eq!(
        (code, stdout.as_str()),
        (
            Some(0),
            "Counted in ae web and ae chat; text not shown: hello\nUse send or ask to reach your lead.\n"
        ),
        "{stderr}"
    );

    assert!(tmux(&["kill-server"]), "the fixture server must go");
    let _ = fs::remove_dir_all(&root);
}

/// The `[telegram]` section read is the one the bridge is revived from: the
/// config this session's launch recorded, over the state root's own.
#[test]
fn say_reads_the_telegram_intent_from_the_recorded_config() {
    let root = scratch("say-config");
    let demo = plant(&root, "demo");
    let recorded = root.join("recorded.config");
    let tmux = server_without_a_bridge(&root, &demo, LEAD_PAIR);
    let say = say_caller(&root, &tmux);
    let meta = format!("session=demo\n{LEAD_PAIR}config={}\n", recorded.display());
    assert!(fs::write(demo.join("meta"), meta).is_ok(), "a meta");

    for (in_recorded, in_root, expected) in [
        (
            TELEGRAM_ON,
            "",
            "Counted in ae chat; text not shown: hello\nQueued for Telegram bridge (chat): hello\n",
        ),
        (
            "",
            TELEGRAM_ON,
            "Counted in ae chat; text not shown: hello\n",
        ),
    ] {
        configure(&recorded, in_recorded);
        configure(&root.join("config"), in_root);
        let (code, stdout, stderr) = say("worker.0", "colead", "hello");
        assert_eq!(
            (code, stdout.as_str()),
            (Some(0), expected),
            "recorded {in_recorded:?}, root {in_root:?}: {stderr}"
        );
    }
    // A name without a slot is an older display-only identity, which an
    // ordinary chat still matches by its lead-pair name.
    let (code, stdout, stderr) = say("", "colead", "hello");
    assert_eq!(
        (code, stdout.as_str()),
        (Some(0), "Recorded for ae chat: hello\n"),
        "{stderr}"
    );
    assert!(tmux(&["kill-server"]), "the fixture server must go");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_say_from_outside_a_seat_reports_an_unidentified_record() {
    let root = scratch("say-outside");
    let demo = plant(&root, "demo");
    configure(&root.join("config"), TELEGRAM_ON);
    let (code, stdout, stderr) = run(&root, &["@demo", "say", "hello"]);
    let ledger = fs::read_to_string(demo.join("events.jsonl")).expect("the say row");
    let _ = fs::remove_dir_all(&root);
    assert_eq!(
        (code, stdout.as_str()),
        (
            Some(0),
            "Recorded in the journal without a seat identity; no chat or Telegram delivery: hello\n"
        ),
        "{stderr}"
    );
    assert!(ledger.contains("\"actor\":\"\""), "{ledger}");
}

#[test]
fn say_help_and_empty_text_usage_name_the_same_destinations() {
    let root = scratch("say-help");
    plant(&root, "demo");
    let (code, help, stderr) = run(&root, &["@demo", "say", "--help"]);
    assert_eq!(code, Some(0), "{stderr}");
    let (code, stdout, usage) = run(&root, &["@demo", "say", " "]);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(
        (code, stdout.as_str(), usage.as_str()),
        (Some(2), "", help.as_str())
    );
    for phrase in [
        "ae web",
        "ae chat",
        "chat coverage",
        "[telegram] enabled",
        "lead-pair",
        "Workers",
    ] {
        assert!(help.contains(phrase), "{help}");
    }
}

/// #161: a spool that FAILED is exit 1 with the reason, and nothing on stdout
/// claims a line was queued.
#[test]
fn a_failed_spool_is_reported_and_claims_nothing_on_stdout() {
    let root = scratch("say-failed");
    let demo = plant(&root, "demo");
    // The events container is a DIRECTORY, so the append cannot open it.
    assert!(
        fs::create_dir_all(demo.join("events.jsonl")).is_ok(),
        "a blocked container"
    );
    let (code, stdout, stderr) = run(&root, &["@demo", "say", "hello"]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(
        stdout.is_empty(),
        "a failed spool wrote to stdout: {stdout}"
    );
    assert!(stderr.contains("the line was not queued"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}
