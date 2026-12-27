//! enterrest acceptance (issue #224), the spawn's linger Enter: the second Enter
//! a staged brief may get goes into no question that only a human may answer.
//!
//! The question is the frozen home-folder trust block, painted onto the seat's
//! terminal between the delivery's own screen read and the linger's. The brief
//! starts with one of that block's rows, so the linger finds its head there.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures build real files beside the assertions"
)]

use super::Rig;
use crate::enter_shim as shim;

const TRUST: &str = include_str!("../fixtures/claude-trust/claude-home-trust-2.1.358-80x24.txt");
const PROOF: &str = "enter to confirm \u{b7} esc to cancel";
const HEAD: &str = "Files here can run code";
const BRIEF: &str = "Files here can run code without asking. Learn more about that sentence.";

/// The clear composer rows of claude, holding the brief as a swallowed Enter
/// leaves it.
fn staged() -> String {
    let bar = "\u{2500}".repeat(80);
    format!(
        "\u{23fa} waiting for a turn\n{bar}\n\u{276f}\u{a0}{BRIEF}\n{bar}\n  \u{23f5}\u{23f5} bypass permissions on"
    )
}

/// The profile passes its own `--settings`, so ae adds no voice settings and
/// proves none. A proved seat's recording gate already holds on a screen with
/// no box; an unproved one has only the prompt detector.
fn own_settings(rig: &Rig) {
    let config = rig.scratch.join("config");
    let text = std::fs::read_to_string(&config).expect("setup: config");
    let bin = rig.scratch.join("claude").display().to_string();
    let own = text.replacen(
        &format!("fake = \"{bin}\""),
        &format!(
            "fake = \"{bin} --settings={}\"",
            rig.scratch.join("own.json").display()
        ),
        1,
    );
    assert_ne!(own, text, "setup: the profile");
    std::fs::write(&config, own).expect("setup: config");
}

/// Spawn a claude seat, `act` applied before the linger's screen read with
/// `frame`. Answers the rig, the exit code, stderr and the shim's trace.
fn spawned(
    tag: &str,
    act: &str,
    frame: &str,
    proof: &str,
) -> (Rig, Option<i32>, String, Vec<String>) {
    let rig = Rig::new(tag);
    own_settings(&rig);
    let file = rig.scratch.join("es.frame");
    std::fs::write(&file, frame).expect("setup: frame");
    let file = file.display().to_string();
    let envs = shim::envs(
        &rig.scratch,
        &[
            ("ES_MARK", HEAD),
            ("ES_SHOWN", HEAD),
            ("ES_GONE", HEAD),
            ("ES_CAPTURE", act),
            ("ES_FRAME", file.as_str()),
            ("ES_PROOF", proof),
        ],
    );
    let vars: Vec<_> = envs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let (code, stdout, stderr) = rig.run_with_env(
        ae::cli::SPAWN,
        &["scout", "--using", "fake", "--", BRIEF],
        &vars,
    );
    let trace = shim::trace(&rig.scratch);
    assert!(
        trace.iter().any(|line| line == "enter"),
        "setup: the brief was submitted: {trace:?} {stdout} {stderr}"
    );
    (rig, code, stderr, trace)
}

fn enters(trace: &[String]) -> usize {
    trace.iter().filter(|line| *line == "enter").count()
}

fn no_retry_record(rig: &Rig) {
    let records: Vec<_> = std::fs::read_dir(&rig.dir)
        .expect("setup: the session directory")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("brief-retry."))
        .collect();
    assert_eq!(
        records,
        Vec::<String>::new(),
        "nothing retries it by itself"
    );
}

/// The held Enter is told, the brief's body is kept and named, and no record
/// retries it.
fn assert_told_held(rig: &Rig, stderr: &str) {
    assert!(
        shim::says_unsubmitted(stderr) || stderr.to_lowercase().contains("unconfirmed"),
        "the held Enter is told: {stderr}"
    );
    let path = stderr
        .split("preserved at ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .map(|path| path.trim_end_matches(['.', ';', ',', ')']))
        .unwrap_or_else(|| panic!("no body path: {stderr}"));
    assert!(
        std::fs::read_to_string(path)
            .expect("the preserved body")
            .contains(BRIEF),
        "{stderr}"
    );
    no_retry_record(rig);
}

#[test]
fn a_folder_trust_drawn_before_the_linger_enter_gets_none() {
    assert!(
        ae::watchdog::human_prompt_class(TRUST, "claude").is_some(),
        "setup: the detector names this question"
    );
    let (rig, _, stderr, trace) = spawned("es-linger", "paint", TRUST, PROOF);
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: the question drew: {trace:?}"
    );
    assert_eq!(enters(&trace), 1, "no linger Enter: {trace:?} {stderr}");
    assert_told_held(&rig, &stderr);
}

/// Control: on a clear box that still holds the brief the linger Enter goes out,
/// after one screen read.
#[test]
fn a_brief_lingering_in_a_clear_box_still_gets_its_enter() {
    let (_rig, code, stderr, trace) =
        spawned("es-lclear", "paint", &staged(), "waiting for a turn");
    assert!(
        trace.iter().any(|line| line == "painted"),
        "setup: {trace:?}"
    );
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(enters(&trace), 2, "the linger Enter: {trace:?} {stderr}");
    // The linger's one frame is its history read: nothing else is read for its
    // Enter.
    let last = trace.iter().rposition(|line| line == "enter").unwrap_or(0);
    let history = trace[..last]
        .iter()
        .rposition(|line| line == "history")
        .unwrap_or_else(|| panic!("no linger read: {trace:?}"));
    assert!(
        trace[history + 1..last].is_empty(),
        "one read for the linger Enter: {trace:?}"
    );
    assert_eq!(
        trace.iter().filter(|line| *line == "history").count(),
        1,
        "{trace:?}"
    );
}

/// Control: the same question quoted above that box stops nothing.
#[test]
fn a_question_quoted_above_a_lingering_brief_still_gets_its_enter() {
    let quoted = format!(
        "Quoted historical modal:\n{}\n{}",
        TRUST.trim_end(),
        staged()
    );
    assert!(
        ae::watchdog::human_prompt_class(&quoted, "claude").is_none(),
        "setup: a quote above the box is not live"
    );
    let (_rig, code, stderr, trace) = spawned("es-lquote", "paint", &quoted, "waiting for a turn");
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(enters(&trace), 2, "the linger Enter: {trace:?} {stderr}");
}

/// A screen the linger cannot read gets no Enter, and ae says so.
#[test]
fn a_screen_the_linger_cannot_read_gets_no_enter_and_is_told() {
    let (rig, _, stderr, trace) = spawned("es-lblind", "blind", "", "");
    assert!(
        trace.iter().any(|line| line == "blind"),
        "setup: the linger read: {trace:?}"
    );
    assert_eq!(enters(&trace), 1, "no linger Enter: {trace:?} {stderr}");
    assert_told_held(&rig, &stderr);
}
