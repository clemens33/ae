//! enterrest acceptance (issue #224), the compact paste: no Enter of the guarded
//! operation goes into a question that only a human may answer, and a compact
//! that was held there says that it did not start.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures build real files beside the assertions"
)]

use std::path::Path;
use std::time::Duration;

use ae::deliver;
use ae::inventory::ServerId;
use ae::meta::Selector;
use ae::tool::InputModel;

use super::{Rig, ae, prove_lock};
use crate::enter_shim as shim;

const CLAUDE_TRUST: &str = include_str!("../../fixtures/claude-trust/claude-trust-modal-80x24.txt");
const CODEX_CLEAR: &str = include_str!("../../fixtures/codex-start/codex-ready-0.180.0-80x24.esc");
const CODEX_TRUST: &str =
    include_str!("../../fixtures/codex-trust/codex-trust-modal-0.180.0-80x24.esc");
/// Only the pasted command carries it, never the checkpoint ask before it.
const COMMAND: &str = "/compact checkpoint";
const CLAUDE_MARK: &str = "Quick safety check:";

/// A question the detector as it stands names.
fn assert_names(screen: &str, tool: &str) {
    assert!(
        ae::watchdog::human_prompt_class(screen, tool).is_some(),
        "setup: the detector names this question"
    );
}

/// The shim's arms for the `ae compact` run: the command's paste is the delivery
/// under test, and `act` follows it, or follows its first Enter once the fake
/// has cleared the box (`when`: `ES_PASTE` or `ES_ENTER`).
fn compact_arms(
    rig: &Rig,
    (when, act): (&str, &str),
    frame: &str,
    proof: &str,
) -> Vec<(String, String)> {
    let file = rig.scratch.join("es.frame");
    std::fs::write(&file, frame).expect("setup: frame");
    let file = file.display().to_string();
    shim::envs(
        &rig.scratch,
        &[
            ("ES_MARK", COMMAND),
            ("ES_SHOWN", COMMAND),
            ("ES_GONE", COMMAND),
            (when, act),
            ("ES_FRAME", file.as_str()),
            ("ES_PROOF", proof),
        ],
    )
}

/// Run `ae compact` through its checkpoint to the record of its dispatch.
fn compacted(rig: &Rig, envs: &[(String, String)]) -> (super::super::cli::OwnedChild, String) {
    let mut command = ae();
    command.env_remove("TMUX").env_remove("TMUX_PANE");
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = rig.compact_with(command);
    let ask = rig.await_event(&mut child, "\"action\":\"ask\"");
    rig.answer(&ask);
    let record = rig.await_event(&mut child, "\"action\":\"seat-compact\"");
    (child, record)
}

/// The compact was stopped before its Enter: the only Enter the seat received is
/// the checkpoint ask's, the run says `not dispatched` and fails, and no record
/// books a dispatch. Answers what the run printed.
fn assert_not_started(rig: &Rig, child: super::super::cli::OwnedChild, record: &str) -> String {
    let trace = shim::trace(&rig.scratch);
    assert!(
        !trace.iter().any(|line| line == "enter"),
        "no Enter for the command: {trace:?} {record}"
    );
    assert!(
        !record.contains("\"summary\":\"dispatched"),
        "booked as sent: {record}"
    );
    let (code, stdout) = super::finished(child);
    assert!(
        stdout.starts_with("not dispatched ("),
        "a compact that did not start says so: {stdout}"
    );
    assert_eq!(code, Some(1), "{stdout}");
    assert_eq!(rig.enter_count(), 1, "the checkpoint ask's Enter only");
    stdout
}

#[test]
fn a_claude_folder_trust_drawn_at_the_compact_paste_gets_no_enter() {
    assert_names(CLAUDE_TRUST, "claude");
    let rig = Rig::compact("es-ctrust");
    let envs = compact_arms(&rig, ("ES_PASTE", "paint"), CLAUDE_TRUST, CLAUDE_MARK);
    let (child, record) = compacted(&rig, &envs);
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: the question drew: {trace:?}"
    );
    let stdout = assert_not_started(&rig, child, &record);
    // The next step: the pane holds a question, so it is looked at before any
    // key, and no advice to use one stands ahead of that.
    let said = stdout.to_lowercase();
    let at = ["look at the pane first", "check the pane first"]
        .iter()
        .filter_map(|phrase| said.find(phrase))
        .min()
        .unwrap_or_else(|| panic!("look at the pane first: {stdout}"));
    let before = said[..at].replace(" the ", " ").replace(" an ", " ");
    for advice in ["press enter", "hit enter", "send enter", "type enter"] {
        assert!(!before.contains(advice), "{advice} stands first: {stdout}");
    }
    assert!(!said.contains("press enter"), "{stdout}");
}

#[test]
fn a_claude_screen_ae_cannot_read_at_the_compact_paste_gets_no_enter() {
    let rig = Rig::compact("es-cblind");
    let envs = compact_arms(&rig, ("ES_PASTE", "blind"), "", "");
    let (child, record) = compacted(&rig, &envs);
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "blind"),
        "ae must try to read the screen before the Enter: {trace:?}"
    );
    assert_not_started(&rig, child, &record);
}

/// The claude folder trust as history above a box that holds the command.
fn quoted_above_the_box() -> String {
    let bar = "\u{2500}".repeat(80);
    let quoted = format!(
        "Quoted historical modal:\n{}\n\u{23fa} that was the screen.\n{bar}\n\u{276f}\u{a0}{COMMAND}\n{bar}\n",
        CLAUDE_TRUST.trim_end()
    );
    assert!(
        ae::watchdog::human_prompt_class(&quoted, "claude").is_none(),
        "setup: a quote above the box is not live"
    );
    quoted
}

/// Control: the question quoted in the history above a clear box does not stop
/// the Enter, and the frame the recording gate already read is the one read.
#[test]
fn a_question_quoted_above_the_compact_box_still_gets_its_enter_on_one_read() {
    let quoted = quoted_above_the_box();
    let rig = Rig::compact("es-cquote");
    let envs = compact_arms(
        &rig,
        ("ES_PASTE", "paint"),
        &quoted,
        "Quoted historical modal:",
    );
    let (child, record) = compacted(&rig, &envs);

    assert!(
        record.contains("\"summary\":\"dispatched main\""),
        "{record}"
    );
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: {trace:?}"
    );
    assert_eq!(
        shim::reads_before_each_enter(&trace).first(),
        Some(&1),
        "one read ahead of the Enter: {trace:?}"
    );
    drop(child);
}

/// The trust block reads as a box with text in it (its selected row starts with
/// the ornament), so the verification calls the command still staged and comes
/// to the retry.
#[test]
fn a_claude_folder_trust_drawn_after_the_compact_enter_gets_no_second_enter() {
    assert_names(CLAUDE_TRUST, "claude");
    let rig = Rig::compact("es-cafter");
    let envs = compact_arms(&rig, ("ES_ENTER", "paint"), CLAUDE_TRUST, CLAUDE_MARK);
    let (child, record) = compacted(&rig, &envs);

    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: the question drew: {trace:?}"
    );
    assert_eq!(
        shim::reads_before_each_enter(&trace),
        [1],
        "one Enter for the command, after one read: {trace:?} {record}"
    );
    assert!(
        !record.contains("\"summary\":\"dispatched"),
        "a turn that is not proven is not booked as started: {record}"
    );
    let (code, stdout) = super::finished(child);
    assert!(stdout.starts_with("not dispatched ("), "{stdout}");
    assert_eq!(code, Some(1), "{stdout}");
    assert_eq!(
        rig.enter_count(),
        2,
        "the ask's Enter and the command's one"
    );
}

/// Control: a box that still holds the command under that quoted history gets
/// its retry, on one read for each Enter.
#[test]
fn a_compact_still_staged_under_a_quoted_question_gets_its_retry_on_one_read() {
    let quoted = quoted_above_the_box();
    let rig = Rig::compact("es-cretry");
    let envs = compact_arms(
        &rig,
        ("ES_ENTER", "paint"),
        &quoted,
        "Quoted historical modal:",
    );
    let (child, record) = compacted(&rig, &envs);

    assert!(
        record.contains("\"summary\":\"dispatched main\""),
        "{record}"
    );
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: {trace:?}"
    );
    assert_eq!(
        shim::reads_before_each_enter(&trace),
        [1, 1],
        "one read ahead of each Enter: {trace:?}"
    );
    drop(child);
}

// ---- codex: the guarded operation itself, whose gate reads nothing ------------

/// The variable that turns a test of this file into its own sender: the shim
/// stands on a `PATH` only a child process can have.
const CHILD: &str = "AE_ES_CHILD_DIR";

fn child_delivery(dir: &Path) {
    let scratch = dir
        .parent()
        .and_then(Path::parent)
        .expect("setup: scratch")
        .to_owned();
    let session = dir
        .file_name()
        .and_then(|name| name.to_str())
        .expect("setup: session");
    let server = ServerId::Selected(Selector::Socket(scratch.join("sock")));
    let pane = std::env::var("AE_ES_CHILD_PANE").expect("setup: pane");
    let request = deliver::GuardedRequest {
        dir,
        server: &server,
        pane: &pane,
        pane_slot: "main",
        target_session: session,
        own_session: session,
        model: InputModel::StyleDelimited,
        text: "/compact",
        defer: Duration::from_secs(5),
    };
    let lifecycle = scratch
        .join("sessions")
        .join(format!(".lifecycle.{session}.lock"));
    let done = deliver::deliver_guarded(&request, || prove_lock(&lifecycle, Duration::ZERO));
    std::fs::write(scratch.join("child.result"), format!("{done:?}")).expect("setup: result");
}

/// Run `test` again as the sender against a codex seat, the shim armed with
/// `act` after the paste. Answers the rig, the operation's result and the bytes
/// typed after the paste.
fn codex_guarded(test: &str, tag: &str, act: &str) -> Option<(Rig, String, String)> {
    if let Some(dir) = std::env::var_os(CHILD) {
        child_delivery(Path::new(&dir));
        return None;
    }
    let rig = Rig::with_frame(tag, "codex", CODEX_CLEAR);
    let staged = CODEX_CLEAR.replace("\x1b[2mAsk Codex to do anything\x1b[0m", "/compact");
    assert_ne!(staged, CODEX_CLEAR, "setup: the staged command");
    rig.arm_frame("onpaste", &staged);
    rig.arm_frame("onenter", CODEX_CLEAR);
    let file = rig.scratch.join("es.frame");
    std::fs::write(&file, CODEX_TRUST).expect("setup: frame");
    let file = file.display().to_string();
    let envs = shim::envs(
        &rig.scratch,
        &[
            ("ES_MARK", "/compact"),
            ("ES_SHOWN", "/compact"),
            ("ES_GONE", "/compact"),
            ("ES_PASTE", act),
            ("ES_FRAME", file.as_str()),
            ("ES_PROOF", "Trust this folder?"),
        ],
    );
    let executable = std::env::current_exe().expect("setup: the test executable");
    let mut child = super::super::cli::helper(&executable);
    child
        .args(["--exact", test])
        .env(CHILD, &rig.dir)
        .env("AE_ES_CHILD_PANE", &rig.pane);
    for (key, value) in &envs {
        child.env(key, value);
    }
    let output = child.output().expect("setup: the child");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "setup: the child: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let result = std::fs::read_to_string(rig.scratch.join("child.result")).expect("setup: result");
    let wire = String::from_utf8_lossy(&rig.wire()).into_owned();
    let typed = wire
        .split_once("\x1b[201~")
        .unwrap_or_else(|| panic!("setup: one paste: {wire:?} {result}"))
        .1
        .to_owned();
    Some((rig, result, typed))
}

#[test]
fn a_codex_folder_trust_drawn_at_the_compact_paste_gets_no_enter() {
    let Some((rig, result, typed)) = codex_guarded(
        "deliver::enterrest_spec::a_codex_folder_trust_drawn_at_the_compact_paste_gets_no_enter",
        "es-cxtrust",
        "paint",
    ) else {
        return;
    };
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: the question drew: {trace:?}"
    );
    assert!(
        !trace.iter().any(|line| line == "enter"),
        "no Enter into the question: {trace:?} {result}"
    );
    assert_eq!(typed, "", "no Enter into the question: {result}");
    assert!(
        !result.contains("Submitted") && !result.contains("Unknown"),
        "not a verdict that reads as dispatched: {result}"
    );
}

#[test]
fn a_codex_screen_ae_cannot_read_at_the_compact_paste_gets_no_enter() {
    let Some((rig, result, typed)) = codex_guarded(
        "deliver::enterrest_spec::a_codex_screen_ae_cannot_read_at_the_compact_paste_gets_no_enter",
        "es-cxblind",
        "blind",
    ) else {
        return;
    };
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "blind"),
        "ae must try to read the screen before the Enter: {trace:?}"
    );
    assert!(
        !trace.iter().any(|line| line == "enter"),
        "no Enter on an unread screen: {trace:?} {result}"
    );
    assert_eq!(typed, "", "no Enter on an unread screen: {result}");
    assert!(
        !result.contains("Submitted") && !result.contains("Unknown"),
        "not a verdict that reads as dispatched: {result}"
    );
}

/// The codex gate reads no screen of its own, so the Enter's read is new. One frame can show both
/// that no question stands there and that the box holds the command. A second one is allowed.
#[test]
fn a_codex_compact_reads_the_screen_ahead_of_its_enter() {
    let Some((rig, result, typed)) = codex_guarded(
        "deliver::enterrest_spec::a_codex_compact_reads_the_screen_ahead_of_its_enter",
        "es-cxread",
        "",
    ) else {
        return;
    };
    let trace = shim::trace(&rig.scratch);
    assert_eq!(typed, "\r", "a clear screen keeps its Enter: {result}");
    assert!(
        matches!(shim::reads_before_each_enter(&trace).as_slice(), [1] | [2]),
        "a read ahead of the Enter, at most two: {trace:?}"
    );
}

/// A delivery that proves its payload reads the screen to see it drawn and once
/// more for the Enter. That second frame is the prompt check's too.
#[test]
fn a_proved_codex_delivery_reads_no_further_screen_for_its_first_enter() {
    const TEXT: &str = "enterrest proved turn";
    let rig = Rig::with_mode("es-cxproved", "codex", 0, "chipfold");
    let envs = shim::envs(&rig.scratch, &[("ES_MARK", TEXT), ("ES_SHOWN", TEXT)]);
    let mut vars = vec![("_AE_EVENT_ACTION", "sweep-nudge")];
    vars.extend(
        envs.iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    );
    let (code, stderr) = rig.run(ae::cli::SEND, &["tui", TEXT], &vars);

    assert_eq!(code, Some(0), "{stderr}");
    let trace = shim::trace(&rig.scratch);
    assert_eq!(
        shim::reads_before_each_enter(&trace),
        [2],
        "the proof's read and the one before the Enter: {trace:?} {stderr}"
    );
}
