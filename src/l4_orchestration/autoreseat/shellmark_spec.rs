//! A quiet proof must see the background marker too.

use super::quiet_pair;
use crate::sgr::plain_text;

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
