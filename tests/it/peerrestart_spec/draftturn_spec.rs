//! FROZEN ACCEPTANCE (draftturn), the restart by a peer: install byte-identically as
//! `tests/it/peerrestart_spec/draftturn_spec.rs`, with `mod draftturn_spec;` at the end of
//! `tests/it/peerrestart_spec.rs`.
//!
//! While text stands in its box Claude offers no interrupt. A restart must still ask before it ends
//! the turn. The screens are recorded, see `tests/fixtures/draft-turn/README.md`.

use super::*;

const MODE: &str = "bypass permissions on";

/// The tool draws `frame`. `near` stands only on this one, directly above the box. The mode row is
/// the last one of each frame.
fn draws(rig: &Rig, frame: &str, near: &str) {
    shows(rig, frame, near);
    wait_for("the whole screen", || {
        screen(rig)
            .trim_end()
            .lines()
            .last()
            .is_some_and(|row| row.contains(MODE))
    });
}

#[test]
fn a_restart_asks_before_it_ends_a_turn_behind_typed_text() {
    let rig = plain("peer-text-turn");
    age_start(&rig, OLD);
    let before = facts(&rig);
    let mut command = Vec::new();
    for (why, frame, near) in [
        (
            "the spinner",
            include_str!("../../fixtures/draft-turn/text-80x24-2.1.358.esc"),
            "Mulling…",
        ),
        (
            "reduced motion",
            include_str!("../../fixtures/draft-turn/calm-80x24-2.1.358.txt"),
            "● Wandering…",
        ),
        (
            "a long task name",
            include_str!("../../fixtures/draft-turn/name-40x23-2.1.358.txt"),
            "ng every note that the person wrot…",
        ),
        (
            "the wait for the next try",
            include_str!("../../fixtures/draft-turn/retry-40x23-2.1.358.txt"),
            "attempt 3/10",
        ),
    ] {
        draws(&rig, frame, near);
        let out = restart(&rig, &rig.tool.pane, WHY);
        assert_eq!(out.0, Some(1), "{why}: refused: {}", words(&out));
        command = asks_for(&out, WHY, &["--interrupt"]);
        assert_eq!(facts(&rig), before, "{why}: nothing was stopped");
    }
    tool_lives(&rig, 1, "the refused restarts");
    succeeded(&repeat(&rig, &rig.tool.pane, &command));
    tool_lives(&rig, 2, "the repeated command");
}

/// The control: the same text at rest asks for nothing.
#[test]
fn a_restart_asks_nothing_about_typed_text_at_rest() {
    let rig = plain("peer-text-rest");
    for (count, (why, frame, near)) in (2..).zip([
        (
            "after the turn",
            include_str!("../../fixtures/draft-turn/tasks-done-40x23-2.1.358.txt"),
            "Write the summary",
        ),
        (
            "after the last failed try",
            include_str!("../../fixtures/draft-turn/gaveup-40x23-2.1.358.txt"),
            "If it persists",
        ),
    ]) {
        age_start(&rig, OLD);
        draws(&rig, frame, near);
        succeeded(&restart(&rig, &rig.tool.pane, WHY));
        tool_lives(&rig, count, why);
    }
}
