//! Acceptance of what a chat window says about itself (slice `bcrash`): `draft` while it holds
//! unsent text. A stop then names the chat, and a rename leaves it alone.
//!
//! The expected words come from the contract, never from a run. The red test names the line of the
//! base `9e5865630` that makes it fail. The other test pins what must not change.

use std::time::Instant;

use super::{Rig, Shape};
use crate::support::{PANE_WAIT, observe};

/// What the person types and does not send.
const WORDS: &str = "look at the second log";

/// A live session with its chat, which waits for the person.
fn chat(session: &str) -> (Rig, String) {
    let rig = Rig::new(session, Shape::Solo, Some("on"));
    rig.launch(session);
    let pane = rig.chat(session);
    shows(&rig, &pane, "to lead>");
    (rig, pane)
}

/// Wait until `row` is the last row of the chat. The chat publishes its word before it draws.
fn shows(rig: &Rig, pane: &str, row: &str) {
    observe(
        |args| (true, rig.tmux(args)),
        &["capture-pane", "-p", "-t", pane],
        Instant::now() + PANE_WAIT,
        |screen| screen.trim_end().lines().last() == Some(row),
    );
}

/// Type the words into the chat, and do not send them.
fn type_words(rig: &Rig, pane: &str) {
    rig.tmux(&["send-keys", "-t", pane, "-l", "--", WORDS]);
    shows(rig, pane, &format!("to lead> {WORDS}"));
}

/// Run a command of the person to its end, and give its stderr.
fn stderr(rig: &Rig, argv: &[&str]) -> String {
    let out = rig
        .command()
        .args(argv)
        .output()
        .unwrap_or_else(|why| panic!("{argv:?}: {why}"));
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{argv:?}: {err}");
    err
}

/// Red at `toggle.rs:230`: `no` stands for unsent text and for a busy queue, so it proves nothing.
#[test]
fn a_chat_says_that_it_holds_unsent_text_and_a_stop_names_it() {
    let (rig, pane) = chat("bcword");
    let word = || rig.tmux(&["show-options", "-pqv", "-t", &pane, "@ae_chat_idle"]);
    type_words(&rig, &pane);
    let typed = word();
    rig.tmux(&["send-keys", "-t", &pane, "C-u"]);
    shows(&rig, &pane, "to lead>");
    let cleared = word();
    type_words(&rig, &pane);
    let err = stderr(&rig, &["stop", "bcword"]);
    assert!(!err.contains(WORDS), "the typed words stand in {err}");
    let lines: Vec<&str> = err
        .lines()
        .filter(|line| line.contains("unsent text"))
        .collect();
    let line = "Warning: stopping 'bcword' drops unsent text in: chat window";
    assert_eq!(
        (typed.trim(), cleared.trim(), lines),
        ("draft", "yes", vec![line])
    );
}

/// A rename restarts only a chat without unsent text. This one keeps its process and its text, and
/// the person reads how to go on.
#[test]
fn a_rename_leaves_a_chat_with_unsent_text_alone() {
    let (rig, pane) = chat("bcname");
    let process = || {
        let what = "#{pane_dead} #{pane_pid}";
        rig.tmux(&["display-message", "-p", "-t", &pane, what])
    };
    let before = process();
    type_words(&rig, &pane);
    let err = stderr(&rig, &["rename", "bcname", "bcother"]);
    let hint = format!(
        "The chat window {pane} still shows 'bcname'. Send or clear your draft first. Then close and reopen the window to refresh the name."
    );
    assert!(err.lines().any(|line| line == hint), "{err}");
    assert_eq!(process(), before);
    shows(&rig, &pane, &format!("to lead> {WORDS}"));
}
