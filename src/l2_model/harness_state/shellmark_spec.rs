//! Issue 6: the current vendor marker, independent of the turn classifier.

use super::{HarnessState, background_work, classify};
use crate::sgr::plain_text;
use crate::tool::ToolKind;

macro_rules! claude {
    ($name:literal) => {
        include_str!(concat!(
            "../../../tests/fixtures/harness-state/shellmark/",
            $name,
            ".esc"
        ))
    };
}

macro_rules! codex {
    ($name:literal) => {
        include_str!(concat!(
            "../../../tests/fixtures/codex-composer/",
            $name,
            ".esc"
        ))
    };
}

const CLAUDE_HINT: &str = claude!("shell1-hint-statusrow-classic-2.1.357-120x40");
const CLAUDE_ENDED: &str = claude!("shell-ended-fullscreen-2.1.357-80x24");
const CODEX_ENDED: &str = codex!("codex-background-ended-0.180.0-80x30");
const CLAUDE_CELL: &str = " · 1 shell · ↓ to manage";
const CODEX_ROW: &str = "  1 background terminal running · /ps to view · /stop to close";

#[test]
fn shellmark_claude_mode_rows_name_running_shells_even_without_a_status_line() {
    for (name, raw, marker) in [
        (
            "fullscreen, one",
            claude!("shell1-fullscreen-2.1.357-80x24"),
            "1 shell",
        ),
        (
            "classic, one",
            claude!("shell1-classic-2.1.357-120x40"),
            "1 shell",
        ),
        ("status-row hint", CLAUDE_HINT, "1 shell"),
        (
            "mode-row hint, no status line",
            claude!("shell1-hint-moderow-nostatusline-classic-2.1.357-120x40"),
            "1 shell",
        ),
        (
            "fullscreen, two",
            claude!("shell2-fullscreen-2.1.357-80x24"),
            "2 shells",
        ),
    ] {
        assert_eq!(
            background_work(&plain_text(raw), ToolKind::Claude).as_deref(),
            Some(marker),
            "{name}"
        );
    }
}

#[test]
fn shellmark_codex_rows_directly_above_the_box_name_running_terminals() {
    for (name, raw, marker) in [
        (
            "80 columns, one",
            codex!("codex-background-terminal-0.180.0-80x30"),
            "1 background terminal running",
        ),
        (
            "199 columns, one",
            codex!("codex-background-terminal-0.180.0-199x39"),
            "1 background terminal running",
        ),
        (
            "80 columns, two",
            codex!("codex-background-terminals2-0.180.0-80x30"),
            "2 background terminals running",
        ),
    ] {
        assert_eq!(
            background_work(&plain_text(raw), ToolKind::Codex).as_deref(),
            Some(marker),
            "{name}"
        );
    }
}

#[test]
fn shellmark_ended_frames_have_no_marker_and_are_still_idle() {
    for (tool, raw) in [
        (ToolKind::Claude, CLAUDE_ENDED),
        (
            ToolKind::Claude,
            claude!("shell-ended-classic-2.1.357-120x40"),
        ),
        (ToolKind::Codex, CODEX_ENDED),
        (
            ToolKind::Codex,
            codex!("codex-background-ended-0.180.0-199x39"),
        ),
    ] {
        let frame = plain_text(raw);
        assert_eq!(background_work(&frame, tool), None, "{frame}");
        assert_eq!(classify(&frame, tool), HarnessState::Idle, "{frame}");
    }
}

#[test]
fn shellmark_status_row_hint_is_idle_without_the_mode_row_cell() {
    let marked = plain_text(CLAUDE_HINT);
    assert!(marked.contains(CLAUDE_CELL));
    let ended = marked
        .replace(CLAUDE_CELL, "")
        .replace(" · 1 shell still running", "");
    assert!(ended.contains("new task? /clear to save 173.4k tokens"));
    assert_eq!(classify(&ended, ToolKind::Claude), HarnessState::Idle);
    assert_eq!(background_work(&ended, ToolKind::Claude), None);
    assert_eq!(
        background_work(&marked, ToolKind::Claude).as_deref(),
        Some("1 shell")
    );
}

#[test]
fn shellmark_transcript_draft_and_done_text_are_not_live_markers() {
    let claude = plain_text(CLAUDE_ENDED);
    let codex = plain_text(CODEX_ENDED);
    let done_only = plain_text(CLAUDE_HINT).replace(CLAUDE_CELL, "");
    assert!(done_only.contains(" · 1 shell still running"));
    let claude_draft = claude.replace(
        "❯\u{a0}",
        "❯ ⏵⏵ bypass permissions on · 1 shell · ↓ to manage",
    );
    let codex_draft = codex.replace(
        "› Ask Codex to do anything",
        &format!("› {}", CODEX_ROW.trim()),
    );
    assert_ne!(claude_draft, claude);
    assert_ne!(codex_draft, codex);
    for (tool, frame) in [
        (
            ToolKind::Claude,
            format!("  ⏵⏵ bypass permissions on{CLAUDE_CELL}\n\n{claude}"),
        ),
        (ToolKind::Claude, claude_draft),
        (ToolKind::Claude, done_only),
        (ToolKind::Codex, format!("{CODEX_ROW}\n\n{codex}")),
        (ToolKind::Codex, codex_draft),
    ] {
        assert_eq!(background_work(&frame, tool), None, "{frame}");
    }
}

#[test]
fn shellmark_existing_busy_shell_frames_still_read_busy() {
    for frame in [
        include_str!("../../../tests/fixtures/harness-state/claude-busy-280x40.txt"),
        include_str!("../../../tests/fixtures/harness-state/claude-busy-nbsp-tip-101x41.txt"),
    ] {
        assert_eq!(classify(frame, ToolKind::Claude), HarnessState::Busy);
    }
}
