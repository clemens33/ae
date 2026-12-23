//! A quiet proof must see the background marker too.

use super::{Frame, marked_frame, quiet_pair, urgent_frame};
use crate::sgr::plain_text;
use crate::tool::ToolKind;

#[test]
fn shellmark_identical_captures_are_quiet_only_after_background_work_ends() {
    for (bin, running, ended) in [
        (
            "claude",
            include_str!(
                "../../../tests/fixtures/harness-state/shellmark/shell1-fullscreen-2.1.357-80x24.esc"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/shellmark/shell-ended-fullscreen-2.1.357-80x24.esc"
            ),
        ),
        (
            "codex",
            include_str!(
                "../../../tests/fixtures/codex-composer/codex-background-terminal-0.180.0-80x30.esc"
            ),
            include_str!(
                "../../../tests/fixtures/codex-composer/codex-background-ended-0.180.0-80x30.esc"
            ),
        ),
    ] {
        let running = plain_text(running);
        let ended = plain_text(ended);
        assert!(quiet_pair(Some(&ended), Some(&ended), bin), "{bin}");
        assert!(!quiet_pair(Some(&running), Some(&running), bin), "{bin}");
    }
}

#[test]
fn shellmark_marks_only_clear_or_unproven_frames_with_background_work() {
    let running = plain_text(include_str!(
        "../../../tests/fixtures/harness-state/shellmark/shell1-fullscreen-2.1.357-80x24.esc"
    ));
    let ended = plain_text(include_str!(
        "../../../tests/fixtures/harness-state/shellmark/shell-ended-fullscreen-2.1.357-80x24.esc"
    ));
    for (frame, expected) in [
        (Frame::Clear, Frame::Background),
        (Frame::Unproven, Frame::Background),
        (Frame::Busy, Frame::Busy),
        (Frame::Draft, Frame::Draft),
        (Frame::Unread, Frame::Unread),
    ] {
        assert_eq!(marked_frame(frame, &running, ToolKind::Claude), expected);
    }
    assert_eq!(
        marked_frame(Frame::Clear, &ended, ToolKind::Claude),
        Frame::Clear
    );
    assert_eq!(urgent_frame(Frame::Background, true), Frame::Background);
}
