//! Either capture in the stop proof may show ongoing background work.

use super::background_stop;
use crate::harness_state::background_work;
use crate::sgr::plain_text;
use crate::tool::ToolKind;

#[test]
fn shellmark_clearhint_above_the_box_does_not_hide_a_running_shell_from_the_stop() {
    let frame = plain_text(include_str!(
        "../../../tests/fixtures/harness-state/clearhint/above-shell-running-fullscreen-2.1.354-80x24.esc"
    ));
    let tool = ToolKind::Claude;
    assert_eq!(background_work(&frame, tool).as_deref(), Some("1 shell"));
    assert_eq!(
        background_stop(Some(&frame), Some(&frame), tool).as_deref(),
        Some("1 shell")
    );
}

#[test]
fn shellmark_background_stop_refuses_a_marker_in_either_capture() {
    for (tool, marker, running, ended) in [
        (
            ToolKind::Claude,
            "1 shell",
            include_str!(
                "../../../tests/fixtures/harness-state/shellmark/shell1-fullscreen-2.1.357-80x24.esc"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/shellmark/shell-ended-fullscreen-2.1.357-80x24.esc"
            ),
        ),
        (
            ToolKind::Codex,
            "1 background terminal running",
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
        assert_eq!(
            background_stop(Some(&ended), Some(&running), tool).as_deref(),
            Some(marker)
        );
        assert_eq!(
            background_stop(Some(&running), Some(&ended), tool).as_deref(),
            Some(marker)
        );
        assert_eq!(background_stop(Some(&ended), Some(&ended), tool), None);
    }
}
