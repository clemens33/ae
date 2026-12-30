//! Acceptance of the slice joptions: words that a person types at a helper or a public command.
//!
//! ORACLE: the contract of the slice, `ae help` for the rows of a command, and the resolver's own
//! grammar for the example addresses. Never the output of the code under test.

use std::path::Path;
use std::process::{Output, Stdio};

use super::{Tracked, ae, boundary_fixture, byte_tree, scratch};

/// Exit code, stdout and stderr.
type Said = (Option<i32>, String, String);

fn said(out: std::io::Result<Output>) -> Said {
    let out = out.unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The memo helper of `dir`, from a shell outside every pane.
fn memo(dir: &Path, tail: &[&str]) -> Said {
    said(
        ae().env_remove("TMUX_PANE")
            .arg(ae::cli::MEMO)
            .arg(dir)
            .args(tail)
            .output(),
    )
}

/// The state helper of the session at `dir`, typed in `pane` of the fixture's server.
fn state(fx: &Tracked, dir: &Path, pane: &str, tail: &[&str]) -> Said {
    said(
        ae().env("TMUX", format!("{},0,0", fx.sock.display()))
            .env("TMUX_PANE", pane)
            .arg(ae::cli::STATE)
            .arg(dir)
            .args(tail)
            .output(),
    )
}

// ---- row 3: an option after the text ---------------------------------------------------------

#[test]
fn a_memo_confirms_its_topic_and_an_option_after_the_text_names_it() {
    let root = scratch("jo-memo");
    let [dir, empty] = ["m1", "m2"].map(|name| root.join("sessions").join(name));
    for dir in [&dir, &empty] {
        assert!(std::fs::create_dir_all(dir).is_ok(), "a session dir");
    }
    let saved = |topic: &str| (Some(0), format!("saved under {topic}\n"), String::new());
    let late = memo(&dir, &["add", "two: drop add()", "--topic", "decision"]);
    assert_eq!(late, saved("decision"));
    let shown = memo(&dir, &["show", "decision"]);
    assert!(shown.1.ends_with("\ntwo: drop add()\n\n"), "{shown:?}");
    assert_eq!(memo(&dir, &["add", "one"]), saved("general"));
    for tail in [
        &["add", "two", "--topic"][..],
        &["add", "two", "--topic", "--"],
    ] {
        let refused = memo(&empty, tail);
        assert_eq!((refused.0, refused.1.as_str()), (Some(2), ""), "{tail:?}");
        assert!(refused.2.starts_with("Usage: memo add"), "{refused:?}");
        assert!(byte_tree(&empty).is_empty(), "{tail:?} wrote");
    }
}

#[test]
fn a_quiet_time_after_the_reason_is_set() {
    let fx = Tracked::new("jountil");
    let tail = ["working", "the long gate", "--until", "30m"];
    let declared = fx.run(ae::cli::STATE, Some(&fx.main), &tail, &[]);
    assert_eq!(declared.0, Some(0), "{declared:?}");
    let read = fx.run(ae::cli::STATE, Some(&fx.main), &[], &[]);
    assert!(read.1.contains("quiet until "), "{read:?}");
    assert!(
        !read.1.contains("--until"),
        "not a part of the reason: {read:?}"
    );
}

// ---- row 13: the examples in the usage texts --------------------------------------------------

/// Every address in an example is one that the resolver can find: a plain seat name, or a session
/// and a seat name.
#[test]
fn every_example_address_names_a_seat() {
    let mut wrong = Vec::new();
    for (helper, usage) in [
        ("send", ae::send::USAGE),
        ("peek", ae::panes::PEEK_USAGE),
        ("focus", ae::panes::FOCUS_USAGE),
        ("interrupt", ae::interrupt::USAGE),
        ("resubmit", ae::resubmit::USAGE),
    ] {
        let mut examples = 0;
        for line in usage.lines().skip(1) {
            let line = line.trim_start();
            let line = line.strip_prefix("Examples: ").unwrap_or(line);
            let line = line.strip_prefix("Example: ").unwrap_or(line);
            let mut words = line.split_whitespace();
            if words.next() != Some(helper) {
                continue;
            }
            let Some(address) = words.find(|word| *word != "--cross-session") else {
                panic!("an example without an address: {line}");
            };
            examples += 1;
            let seat = match ae::tracked::lookup(address, "demo") {
                Ok(ae::tracked::Lookup::Named { target, .. }) => target,
                other => panic!("an address of a seat: {line}: {other:?}"),
            };
            if !ae::config::is_agent_name(&seat) || (!address.starts_with('@') && seat != address) {
                wrong.push(line.to_owned());
            }
        }
        assert!(examples > 0, "SETUP: {helper} has an example: {usage}");
    }
    assert!(wrong.is_empty(), "these examples find no seat: {wrong:#?}");
}

// ---- row 14: --help ---------------------------------------------------------------------------

/// The rows of `ae help` for `verb`: each row that starts with it, and the lines that belong to
/// that row.
fn help_rows(verb: &str) -> String {
    let mut found = String::new();
    let mut inside = false;
    for line in ae::entry::HELP.lines() {
        if let Some(row) = line.strip_prefix("  ae ") {
            let word = row.split_whitespace().next().unwrap_or_default();
            inside = word.split('|').any(|name| name == verb);
        } else if !line.starts_with("   ") {
            inside = false;
        }
        if inside {
            found.push_str(line);
            found.push('\n');
        }
    }
    found
}

/// `ae` with `tail`, without a home and a state root, so without a config. Its server is a socket
/// that nobody serves.
fn bare(tail: &[&str]) -> Said {
    let mut command = ae();
    command.env_remove("HOME").env_remove("AE_HOME");
    said(command.args(tail).stdin(Stdio::null()).output())
}

/// Every routed command answers `--help` with its rows of `ae help`. The list comes from the
/// router, so a new command joins this test by itself.
#[test]
fn every_public_command_answers_help_with_its_own_rows() {
    // These answer already, or they answer with a text of their own.
    let own = [
        "features",
        "help",
        "hub",
        "jump",
        "list",
        "ls",
        "next",
        "orchestrator",
        "stats",
        "status",
        "transfer",
        "version",
        "web",
    ];
    let mut wrong = Vec::new();
    let mut judge = |tail: &[&str], want: &str| {
        let got = bare(tail);
        if got != (Some(0), want.to_owned(), String::new()) {
            wrong.push(format!("{tail:?}: exit {:?}, {:?}", got.0, got.2));
        }
    };
    for &verb in ae::entry::ROUTED_VERBS {
        if own.contains(&verb) {
            continue;
        }
        let rows = help_rows(match verb {
            "console" => "chat",
            "loop" => "watchdog",
            other => other,
        });
        assert!(!rows.is_empty(), "SETUP: `ae help` has a row for {verb}");
        let want = format!("Usage:\n{rows}");
        judge(&[verb, "--help"], &want);
        judge(&[verb, "-h"], &want);
        judge(&[verb, "word", "--help"], &want);
    }
    judge(&["stats", "--help"], &format!("{}\n", ae::taskstats::USAGE));
    assert!(wrong.is_empty(), "no help on stdout: {wrong:#?}");
}

#[test]
fn the_help_of_web_is_its_own_usage() {
    let (code, stdout, stderr) = bare(&["web", "--help"]);
    assert_eq!((code, stderr.as_str()), (Some(0), ""), "{stdout}");
    let first = stdout.lines().next().unwrap_or_default();
    assert!(
        first
            .to_lowercase()
            .starts_with("usage: ae web [--port n] [--sign-out]"),
        "{stdout}"
    );
}

/// Behind another option, the word is a value or an error, as before: nothing that asks for work
/// may end with exit 0 and no work done.
#[test]
fn help_behind_another_option_is_not_a_help_request() {
    let root = scratch("jo-help");
    for (tail, answer) in [
        (
            &["stop", "nosuch", "--reason", "--help"][..],
            "Session 'nosuch' not found.",
        ),
        (&["fleet", "run", "--items", "--help"], "ae fleet: "),
        (
            &["usage", "--hourly", "--help"],
            "ae usage: unknown argument: --help",
        ),
        (&["stop", "--", "--help"], "Error: unknown flag '--'."),
    ] {
        let got = said(ae().env("AE_HOME", &root).args(tail).output());
        assert!(matches!(got.0, Some(1 | 2)), "{tail:?}: {got:?}");
        assert!(
            got.1.is_empty() && got.2.contains(answer),
            "{tail:?}: {got:?}"
        );
    }
}

// ---- row 15: small texts ----------------------------------------------------------------------

#[test]
fn requests_names_the_option_that_misses_its_value() {
    for (option, needs) in [("--limit", "a number"), ("--verify", "a request id")] {
        let argv = [ae::cli::REQUESTS, "/nonexistent/ae-session", option];
        let got = said(ae().args(argv).output());
        let text = format!("ae: requests {option} needs {needs}\n");
        assert_eq!(got, (Some(2), String::new(), text));
    }
    // A helper without its directory keeps its text.
    let got = said(ae().arg(ae::cli::REQUESTS).output());
    let text = "ae: _requests needs a session meta directory\n";
    assert_eq!(got, (Some(2), String::new(), text.to_owned()));
}

/// Another session's helper records nothing for a seat: a state counts only at home. The refusal
/// names the seat, the session that was addressed, and the way home.
#[test]
fn a_state_for_another_session_is_refused_and_written_nowhere() {
    let (fx, other, other_dir, _, _) = boundary_fixture("jostate");
    let declare = |tail: &[&str]| state(&fx, &other_dir, &fx.main, tail);
    let journaled = || {
        let journals = [&fx.dir, &other_dir].map(|dir| dir.join("events.jsonl"));
        journals.iter().any(|path| path.exists())
    };
    let role =
        "ae-orchestrator decides this; evidence .local/plan.md; I need the release answer now";
    let to_role = declare(&["waiting-agent", "--on", "@orchestrator", role]);
    assert_eq!(to_role.0, Some(1), "as before: {to_role:?}");
    assert!(
        to_role
            .2
            .contains("Run the state helper of your own session."),
        "as before: {to_role:?}"
    );
    let read = declare(&[]);
    assert_eq!((read.0, read.2.as_str()), (Some(0), ""), "as before");
    let refuse = |what: &str| {
        let got = declare(&["working", "x"]);
        assert_eq!((got.0, got.1.as_str()), (Some(1), ""), "{what}: {got:?}");
        for word in ["@trjostate:lead", other.as_str(), "ae @trjostate state"] {
            assert!(got.2.contains(word), "{what} names {word}: {got:?}");
        }
        assert!(!journaled(), "{what}: a journal has a row");
    };
    refuse("a stamped seat");
    let slot = ["set-option", "-p", "-u", "-t", &fx.main, "@ae_slot"];
    assert!(fx.tmux(&slot).0, "SETUP: the pane has no slot stamp");
    refuse("a seat without a slot stamp");
    let restore = ["set-option", "-p", "-t", &fx.main, "@ae_slot", "main"];
    assert!(fx.tmux(&restore).0, "SETUP: the stamp is back");
    let home = state(&fx, &fx.dir, &fx.main, &["working", "x"]);
    let marked = "Marked lead working: x\n".to_owned();
    assert_eq!(home, (Some(0), marked, String::new()), "as before");
}

/// The roster in the refusal of `send` holds names only. A session without a usable name keeps
/// the old text.
#[test]
fn a_failed_send_lists_only_usable_names() {
    let (fx, other, _, other_pane, _) = boundary_fixture("jonames");
    let stamp = |pane: &str, name: &str| {
        let set = ["set-option", "-p", "-t", pane, "@ae_agent", name];
        assert!(fx.tmux(&set).0, "SETUP: the stamp {name:?}");
    };
    let send = |target: &str| {
        let got = fx.run(ae::cli::SEND, Some(&fx.main), &[target, "x"], &[]);
        assert_eq!((got.0, got.1.as_str()), (Some(1), ""), "{got:?}");
        got.2.lines().next().unwrap_or_default().to_owned()
    };
    stamp(&other_pane, "two words");
    let plain = format!("Error: agent 'coled' not found in session '{other}'");
    assert_eq!(send(&format!("@{other}:coled")), plain, "no usable name");
    let plain = "Error: agent 'coled' not found in session 'trjonames'";
    assert_eq!(
        send("coled"),
        format!("{plain}; its roster is lead, worker")
    );
    stamp(&fx.worker, "two words");
    assert_eq!(send("coled"), format!("{plain}; its roster is lead"));
}

#[test]
fn a_stop_of_an_unknown_session_says_only_that() {
    let root = scratch("jo-stop");
    for verb in ["stop", "_stop"] {
        let got = said(ae().env("AE_HOME", &root).args([verb, "dmeo"]).output());
        let text = "Session 'dmeo' not found.\n".to_owned();
        assert_eq!(got, (Some(1), String::new(), text), "{verb}");
    }
}

/// A read of a topic without a record says so on stderr. The empty stdout and exit 0 stay.
#[test]
fn a_read_of_an_unknown_topic_says_so() {
    let root = scratch("jo-topic");
    let dir = root.join("sessions").join("m1");
    assert!(std::fs::create_dir_all(&dir).is_ok(), "a session dir");
    let quiet = (Some(0), String::new(), String::new());
    // Not one topic: silent, as before.
    for tail in [
        &["read"][..],
        &["list"],
        &["tail"],
        &["read", "--topic", ""],
    ] {
        assert_eq!(memo(&dir, tail), quiet, "{tail:?}");
    }
    let record = "2026-01-01T00:00:00Z\tlead\tdecision\tone\n";
    let missing = "no memo under 'desicion'; 'memo list' shows the topics\n";
    let mut wrong = Vec::new();
    for memos in ["", record] {
        assert!(std::fs::write(dir.join("memo.tsv"), memos).is_ok());
        for tail in [
            &["show", "desicion"][..],
            &["read", "--topic", "desicion"],
            &["read", "--all", "--topic", "desicion"],
        ] {
            let got = memo(&dir, tail);
            if got != (Some(0), String::new(), missing.to_owned()) {
                wrong.push(format!("{tail:?} over {memos:?}: {got:?}"));
            }
        }
    }
    let known = memo(&dir, &["show", "decision"]);
    assert_eq!((known.0, known.2.as_str()), (Some(0), ""), "{known:?}");
    assert!(wrong.is_empty(), "no note on stderr: {wrong:#?}");
}
