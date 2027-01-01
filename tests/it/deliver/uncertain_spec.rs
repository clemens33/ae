//! #213. Exercise the installed helper paths through the real delivery rig.
//! The last line has to be usable even when the caller ignores earlier diagnostics.

use super::{HUMAN_CLAUDE, HUMAN_REQUEST, RelayCaller, Rig, ae, notice_body};
use ae::cli::{ASK, REPLY, REVIEW, SEND};
use std::fs;

const MAYBE: &str = "It may have landed. ae will not retry it. Do not resend.";
const BEFORE: &str = "Nothing pasted. ae queued nothing.";
const WAIT: (&str, &str) = ("AE_SEND_DEFER_SEC", "1");
const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");

fn verdict(stderr: &str) -> &str {
    assert_eq!(stderr.matches(MAYBE).count(), 1, "{stderr}");
    assert_eq!(stderr.matches("Do not resend.").count(), 1, "{stderr}");
    for forbidden in [
        "only if the text is not there",
        "nothing was sent",
        "nothing pasted",
        "ae queued nothing",
        "ae will retry it",
    ] {
        assert!(!stderr.to_lowercase().contains(forbidden), "{stderr}");
    }
    let line = stderr.lines().last().unwrap_or_default();
    assert!(line.contains(MAYBE), "last line: {stderr}");
    assert_eq!(
        stderr.matches(" peek ").count() + stderr.matches(" requests ").count(),
        1,
        "{stderr}"
    );
    line
}

// Accept single or double quotes on safe operands. Match whole shell words, so
// that naming the right agent in prose cannot rescue a command aimed elsewhere.
fn check(line: &str, session: &str, helper: &str, operand: &str) {
    let at = format!("@{session}");
    let local = format!("@{session}:{operand}");
    let (_, advice) = line.split_once(MAYBE).unwrap_or_default();
    let Some((_, command)) = advice.split_once("ae ") else {
        panic!("no command: {line}")
    };
    let words = ae::words::split(command.trim_end_matches('.'), &|_| None).unwrap_or_default();
    let quoted = |word: &str| {
        command.contains(&format!("'{word}'")) || command.contains(&format!("\"{word}\""))
    };
    assert!(quoted(&at) || quoted(session), "quote the session: {line}");
    match words.as_slice() {
        [home, verb, name, count] if helper == "peek" => {
            assert_eq!(home, &at, "{line}");
            assert_eq!(verb, helper, "{line}");
            assert!(
                (name == operand || (!operand.starts_with('@') && name == &local)) && quoted(name),
                "quote the actual target: {line}"
            );
            assert_eq!(count, "40", "{line}");
        }
        [home, verb, side] if helper == "requests" => {
            assert_eq!(home, &at, "{line}");
            assert_eq!(verb, helper, "{line}");
            assert_eq!(side, operand, "{line}");
        }
        _ => panic!("one runnable {helper} command, no placeholders or extra arguments: {line}"),
    }
}

fn send_check(rig: &Rig, stderr: &str) {
    let line = verdict(stderr);
    assert!(
        line.split_once(MAYBE)
            .is_some_and(|(prefix, _)| prefix.contains("send")),
        "{line}"
    );
    check(line, &rig.session, "peek", "tui");
}

fn tracked_check(rig: &Rig, action: &str, id: &str, stderr: &str) {
    let line = verdict(stderr);
    let side = if action == "reply" { "inbox" } else { "mine" };
    assert!(ae::tracked::is_request_id(id), "{id}: {stderr}");
    assert!(
        line.split_once(MAYBE)
            .is_some_and(|(prefix, _)| prefix.contains(&format!("{action} {id}"))),
        "{line}"
    );
    check(line, &rig.session, "requests", side);
}

fn recorded(rig: &Rig, action: &str, stdout: &str, stderr: &str) {
    let line = verdict(stderr);
    let events = rig.events();
    assert_eq!(
        events.matches(&format!("\"action\":\"{action}\"")).count(),
        1,
        "{events}"
    );
    match action {
        "send" | "reply" => {
            assert_eq!(
                stdout,
                format!("{action} to tui (pane {}): outcome: uncertain\n", rig.pane)
            );
            if action == "send" {
                send_check(rig, stderr);
            } else {
                tracked_check(rig, action, HUMAN_REQUEST, stderr);
            }
        }
        _ => {
            let id = stdout.trim();
            assert_eq!(stdout, format!("{id}\n"));
            assert!(events.contains(&format!("\"ref\":\"{id}\"")), "{events}");
            tracked_check(rig, action, id, stderr);
        }
    }
    if events.contains("[unconfirmed]") {
        let status = if action == "send" {
            "recorded as unconfirmed"
        } else {
            "recorded as pending"
        };
        assert!(
            line.split_once(MAYBE)
                .is_some_and(|(prefix, _)| prefix.contains(status)),
            "{line}"
        );
    } else {
        assert!(events.contains("\"unverifiable\":"), "{events}");
        assert!(
            line.split_once(MAYBE).is_some_and(
                |(prefix, _)| prefix.contains("recorded") && !prefix.contains("not recorded")
            ),
            "{line}"
        );
    }
}

fn run_fault(rig: &Rig, action: &str, mode: &str) -> (Option<i32>, String, String) {
    let env = rig.capture_fault_env(mode);
    super::enterprompt_spec::run(rig, action, &["tui", "one attempt"], &env)
}

#[test]
fn uncertain_receipts_keep_the_stdout_contract_and_identify_the_check() {
    for (action, tool) in [
        ("send", "claude"),
        ("ask", "claude"),
        ("review", "claude"),
        ("reply", "claude"),
        ("send", "gemini"),
        ("ask", "gemini"),
        ("review", "gemini"),
        ("reply", "gemini"),
    ] {
        let rig = Rig::with_mode(&format!("uc-{action}-{tool}"), tool, 0, "swallow");
        let (verb, target) = match action {
            "ask" => (ASK, "tui"),
            "review" => (REVIEW, "tui"),
            "reply" => {
                rig.seed_human_request();
                (REPLY, HUMAN_REQUEST)
            }
            _ => (SEND, "tui"),
        };
        let (code, stdout, stderr) = rig.run_said(verb, &[target, "stays in the box"], &[]);
        assert_eq!(code, Some(0), "{action}/{tool}: {stderr}");
        assert!(
            super::await_evidence(super::WITNESS_WAIT, || (rig.enter_count() > 0)
                .then_some(()))
            .is_some(),
            "{action}/{tool}: {stderr}"
        );
        assert!(
            fs::read(&rig.received).is_ok_and(|bytes| bytes.is_empty()),
            "{action}/{tool}: {stderr}"
        );
        if tool == "claude" {
            assert!(stderr.contains("submit UNCONFIRMED"), "{stderr}");
            assert!(rig.events().contains("[unconfirmed]"), "{}", rig.events());
        } else {
            assert!(
                rig.events().contains("unmodelled-input"),
                "{}",
                rig.events()
            );
            assert_eq!(rig.enter_count(), 1);
        }
        recorded(&rig, action, &stdout, &stderr);
    }
}

#[test]
fn a_capture_lost_after_enter_keeps_the_only_ask_id() {
    let rig = Rig::new("uc-blind", "claude", 0);
    let envs = super::enterprompt_spec::blind_on(&rig, "enter");
    let (code, stdout, stderr) =
        super::enterprompt_spec::run(&rig, ASK, &["tui", "one attempt"], &envs);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        rig.events().contains("unreadable-capture"),
        "{}",
        rig.events()
    );
    assert_eq!(rig.enter_count(), 1);
    recorded(&rig, "ask", &stdout, &stderr);
}

#[test]
fn a_prompt_or_dictation_after_paste_is_held_and_never_says_it_may_have_landed() {
    let warmup = IDLE.replace(" · ← for agents", " · keep holding…");
    for (tag, frame, mark, reason) in [
        ("prompt", HUMAN_CLAUDE, "Quick safety check:", "human"),
        ("voice", warmup.as_str(), "keep holding…", "dictation"),
    ] {
        let rig = Rig::with_frame(&format!("uc-{tag}"), "claude", IDLE);
        let envs = super::enterprompt_spec::on_paste(&rig, frame, mark);
        let (code, stdout, stderr) =
            super::enterprompt_spec::run(&rig, SEND, &["tui", "hold this"], &envs);
        assert!(code.is_some_and(|code| code != 0), "{tag}: {stderr}");
        assert_eq!(rig.transitions(), "onpaste\n");
        assert_eq!(rig.enter_count(), 0);
        assert!(stderr.to_lowercase().contains(reason), "{stderr}");
        assert_eq!(
            stderr.matches(super::ownenter_spec::HELD).count(),
            1,
            "{stderr}"
        );
        assert!(!stderr.contains(MAYBE), "no Enter went out: {stderr}");
        assert!(!stdout.contains("outcome: uncertain"), "{stdout}");
        assert!(!rig.events().contains("[unconfirmed]"), "{}", rig.events());
    }
}

#[test]
fn the_three_unrecorded_paste_failures_are_distinct_from_a_refusal_before_input() {
    for mode in ["lose-paste-ack", "notice", "ledger"] {
        let behaviour = if mode == "notice" { "stall6000" } else { "" };
        let rig = Rig::with_mode(&format!("uc-{mode}"), "claude", 0, behaviour);
        let (code, stdout, stderr) = match mode {
            "lose-paste-ack" => run_fault(&rig, SEND, mode),
            "notice" => rig.run_said(SEND, &["tui", &notice_body()], &[WAIT]),
            _ => {
                assert!(fs::create_dir(rig.dir.join("events.jsonl")).is_ok());
                rig.run_said(SEND, &["tui", "cannot log this"], &[])
            }
        };
        assert_eq!((code, stdout.as_str()), (Some(1), ""), "{mode}: {stderr}");
        match mode {
            "lose-paste-ack" => {
                assert!(rig.capture_fault_trace().contains("pasted-without-ack"));
                assert!(stderr.contains("paste FAILED"), "{stderr}");
                assert_eq!(rig.enter_count(), 0);
            }
            "notice" => {
                assert!(stderr.contains("Nothing was submitted"), "{stderr}");
                assert!(
                    rig.events().contains("delivery-abandoned"),
                    "{}",
                    rig.events()
                );
                assert_eq!(rig.enter_count(), 0);
            }
            _ => {
                assert!(stderr.contains("event was not emitted"), "{stderr}");
                assert!(rig.enter_count() > 0);
            }
        }
        assert!(!rig.events().contains("\"action\":\"send\""));
        let line = verdict(&stderr);
        let prefix = line.split_once(MAYBE).unwrap_or_default().0.to_lowercase();
        assert!(!prefix.contains("recorded as"), "{line}");
        assert!(
            [
                "not recorded",
                "no record",
                "not logged",
                "no delivery",
                "not emitted",
                "unrecorded",
                "no send",
                "no event",
                "no journal",
                "not delivered"
            ]
            .iter()
            .any(|phrase| prefix.contains(phrase)),
            "name the missing receipt: {line}"
        );
        send_check(&rig, &stderr);
    }
}

#[test]
fn a_tracked_append_failure_names_the_attempt_even_when_stdout_is_empty() {
    let rig = Rig::new("uc-nojournal", "claude", 0);
    assert!(fs::create_dir(rig.dir.join("events.jsonl")).is_ok());
    let (code, stdout, stderr) = rig.run_said(ASK, &["tui", "lost row"], &[]);
    assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
    assert!(stderr.contains("event was not emitted"), "{stderr}");
    let received = rig.submitted();
    let id = received
        .split_whitespace()
        .find(|text| ae::tracked::is_request_id(text))
        .unwrap_or_default();
    assert!(stderr.contains("No answer can be matched."), "{stderr}");
    assert!(stderr.contains("Do not ask again."), "{stderr}");
    assert!(
        !verdict(&stderr).contains("recorded as pending"),
        "{stderr}"
    );
    tracked_check(&rig, "ask", id, &stderr);
}

#[test]
fn the_check_follows_the_real_remote_target_and_the_callers_ledger() {
    for (action, verb) in [("send", SEND), ("ask", ASK)] {
        let rig = Rig::with_mode(&format!("uc-remote-{action}"), "claude", 0, "swallow");
        let caller = RelayCaller::new(&rig, action, false);
        let remote = format!("@{}:tui", rig.session);
        let out = ae()
            .env("TMUX", format!("{},0,0", caller.sock.display()))
            .env("TMUX_PANE", &caller.pane)
            .arg(verb)
            .arg(&caller.dir)
            .args(["--cross-session", &remote, "qualified"])
            .output()
            .unwrap_or_else(|why| panic!("the cross-session helper: {why}"));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{stderr}");
        assert!(rig.enter_count() > 0);
        let line = verdict(&stderr);
        if action == "send" {
            check(line, &caller.session, "peek", &remote);
        } else {
            let opened = String::from_utf8_lossy(&out.stdout);
            let id = opened.trim();
            assert!(
                ae::tracked::is_request_id(id) && caller.events().contains(id),
                "{opened}"
            );
            assert!(line.contains(id), "{stderr}");
            check(line, &caller.session, "requests", "mine");
        }
    }
}

#[test]
fn a_pre_paste_refusal_names_the_missing_input_and_keeps_the_cause() {
    for (action, verb) in [
        ("send", SEND),
        ("ask", ASK),
        ("review", REVIEW),
        ("reply", REPLY),
    ] {
        let rig = Rig::new(&format!("uc-pre-{action}"), "claude", 0);
        let target = if verb == REPLY {
            rig.seed_human_request();
            HUMAN_REQUEST
        } else {
            "tui"
        };
        assert!(fs::write(rig.dir.join("messages"), "not a directory").is_ok());
        let before = rig.events();
        let (code, stdout, stderr) = rig.run_said(verb, &[target, "before input"], &[]);
        assert_eq!((code, stdout.as_str()), (Some(1), ""), "{action}: {stderr}");
        assert!(stderr.contains("body storage failed"), "{stderr}");
        assert_eq!(rig.events(), before);
        assert_eq!(rig.enter_count(), 0);
        assert!(
            stderr.contains(BEFORE) && !stderr.contains(MAYBE),
            "{action}: {stderr}"
        );
    }
}

#[test]
fn a_failed_load_is_safe_even_though_a_failed_paste_is_not() {
    let rig = Rig::new("uc-load", "claude", 0);
    let (code, stdout, stderr) = run_fault(&rig, SEND, "load");
    assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
    assert!(rig.capture_fault_trace().contains("load-failed"));
    assert!(stderr.contains("paste transport FAILED"), "{stderr}");
    assert!(
        stderr.contains(BEFORE) && !stderr.contains(MAYBE),
        "{stderr}"
    );
}

#[test]
fn human_prompt_refusals_keep_the_fix_before_input() {
    let rig = Rig::with_frame("uc-before", "claude", HUMAN_CLAUDE);
    let (code, stdout, stderr) = rig.run_said(ASK, &["tui", "no keys"], &[WAIT]);
    assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
    assert!(rig.wire().is_empty());
    assert!(
        stderr.contains("Quick safety check:") && stderr.contains(BEFORE),
        "{stderr}"
    );
    assert!(!stderr.contains(MAYBE));
}

#[test]
fn an_unreadable_box_after_enter_has_one_check() {
    let rig = Rig::with_frame("uc-box", "claude", IDLE);
    let envs = super::enterprompt_spec::on_enter(&rig, "repainting\n", "repainting");
    let (code, stdout, stderr) =
        super::enterprompt_spec::run(&rig, SEND, &["tui", "original"], &envs);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(rig.transitions(), "onenter\n");
    assert_eq!(rig.enter_count(), 1);
    assert!(
        rig.events().contains("unparseable-input"),
        "{}",
        rig.events()
    );
    recorded(&rig, "send", &stdout, &stderr);
}

#[test]
fn an_occupied_composer_keeps_the_retry_instruction_and_says_nothing_was_pasted() {
    let other = IDLE.replace("❯\u{a0}", "❯\u{a0}different draft");
    assert_ne!(other, IDLE);
    let rig = Rig::with_frame("uc-busy", "claude", &other);
    let (code, stdout, stderr) = rig.run_said(SEND, &["tui", "leave the draft"], &[WAIT]);
    assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
    assert!(rig.wire().is_empty());
    assert!(
        stderr.contains("ABANDONED") && stderr.contains("composer occupied"),
        "{stderr}"
    );
    assert!(
        stderr.contains(" before you re-send.") && stderr.contains(BEFORE),
        "{stderr}"
    );
    assert!(!stderr.contains(MAYBE), "{stderr}");
}

fn unchanged(stderr: &str) {
    assert!(
        !stderr.contains(MAYBE) && !stderr.contains(BEFORE),
        "{stderr}"
    );
}

#[test]
fn name_resolution_keeps_the_exact_target_in_the_correction() {
    for verb in [SEND, ASK] {
        let rig = Rig::new(&format!("uc-name-{verb}"), "claude", 0);
        let (code, stdout, stderr) = rig.run_said(verb, &["nobody", "never routes"], &[]);
        assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
        assert!(
            stderr.contains(&format!(
                "Error: agent 'nobody' not found in session '{}'",
                rig.session
            )),
            "{stderr}"
        );
        assert!(rig.events().is_empty());
        assert!(
            stderr.contains(BEFORE) && !stderr.contains(MAYBE),
            "{stderr}"
        );
    }
}

#[test]
fn usage_and_event_only_targets_never_describe_a_paste() {
    let rig = Rig::new("uc-sink", "claude", 0);
    let (code, stdout, stderr) = rig.run_said(SEND, &[], &[]);
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (Some(2), "", ae::send::USAGE)
    );

    let sink = ["telegram:42", "record only"];
    let (code, stdout, stderr) = rig.run_said(SEND, &sink, &[]);
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (Some(0), "send to telegram:42: outcome: recorded\n", "")
    );
    let journal = rig.dir.join("events.jsonl");
    assert!(fs::rename(&journal, rig.dir.join("saved")).is_ok());
    assert!(fs::create_dir(journal).is_ok());
    let (code, stdout, stderr) = rig.run_said(SEND, &sink, &[]);
    assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
    assert!(
        stderr.starts_with("ae: send to telegram:42 not recorded: "),
        "{stderr}"
    );
    assert_eq!(stderr.lines().count(), 1);
    unchanged(&stderr);
}

#[test]
fn diagnostic_append_failure_does_not_get_a_delivery_receipt() {
    let rig = Rig::with_frame("uc-audit", "claude", HUMAN_CLAUDE);
    assert!(fs::create_dir(rig.dir.join("events.jsonl")).is_ok());
    let (code, stdout, stderr) = rig.run_said(SEND, &["tui", "refused"], &[WAIT]);
    assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
    assert!(rig.wire().is_empty());
    assert!(
        stderr.lines().last().is_some_and(|last| last
            .starts_with("ae: send to tui abandoned but its refusal event was not emitted: ")),
        "{stderr}"
    );
    unchanged(&stderr);
}

#[test]
fn a_gone_pane_keeps_the_stage_specific_refusal() {
    let rig = Rig::with_mode("uc-gone", "claude", 0, "vanish");
    let (code, stdout, stderr) = rig.run_said(SEND, &["tui", "gone"], &[]);
    assert_eq!((code, stdout.as_str()), (Some(1), ""), "{stderr}");
    assert!(
        stderr.contains("REFUSED") && stderr.contains("no Enter was sent"),
        "{stderr}"
    );
    unchanged(&stderr);
}

#[test]
fn the_watchdog_keeps_both_machine_markers_and_its_own_advice() {
    let held = Rig::with_frame("uc-auto", "claude", HUMAN_CLAUDE);
    let (code, stdout, stderr) = held.run_said(
        SEND,
        &["tui", "retry"],
        &[WAIT, ("_AE_EVENT_ACTION", "quota-advisory")],
    );
    assert_eq!(
        (code, stdout.as_str()),
        (Some(1), "ae-send: retryable-before-submit\n"),
        "{stderr}"
    );
    unchanged(&stderr);

    let fold = Rig::with_mode("uc-chip", "muse", 0, "chipfold");
    let (code, stdout, stderr) = fold.run_said(
        SEND,
        &["tui", &"word ".repeat(65)],
        &[WAIT, ("_AE_EVENT_ACTION", "sweep-nudge")],
    );
    assert_eq!(
        (code, stdout.as_str()),
        (Some(0), "ae-send: left-in-composer\n"),
        "{stderr}"
    );
    unchanged(&stderr);
}
