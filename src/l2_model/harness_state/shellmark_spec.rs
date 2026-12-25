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
/// The mode row of a 37-column pane: `⏵⏵ bypass permissions on · 1 shel`.
const CLAUDE_CUT: &str = claude!("shell1-fullscreen-2.1.357-37x24");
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

/// Measured: the whole capture of a 37-column pane.
#[test]
fn shellmark_claude_shell_cell_cut_at_37_columns_is_running_work() {
    assert_eq!(
        background_work(&plain_text(CLAUDE_CUT), ToolKind::Claude).as_deref(),
        Some("1 shel")
    );
}

/// Measured: ten shells in a 39-column pane lose only the plural `s`.
#[test]
fn shellmark_claude_ten_shells_at_39_columns_are_running_work() {
    let frame = plain_text(claude!("shell10-fullscreen-2.1.357-39x24"));
    assert_eq!(
        background_work(&frame, ToolKind::Claude).as_deref(),
        Some("10 shell")
    );
}

/// The 37-column capture with its mode row cut at each column down to the end
/// of the mode. A measured row is what 2.1.357 draws at the named widths; a
/// derived row is a cut that no measured width shows.
#[test]
fn shellmark_claude_shell_cells_cut_at_each_column_are_running_work() {
    let narrow = plain_text(CLAUDE_CUT);
    assert_eq!(narrow.matches(" on · 1 shel").count(), 1, "{narrow}");
    let cut = |rest: &str| {
        let frame = narrow.replace(" on · 1 shel", &format!(" on{rest}"));
        background_work(&frame, ToolKind::Claude)
    };
    for (name, rest, cell) in [
        ("measured, 41 and 40 columns", " · 1 shell ·", "1 shell"),
        ("measured, 36 columns", " · 1 she", "1 she"),
        ("derived", " · 1 sh", "1 sh"),
        ("derived", " · 1 s", "1 s"),
        ("measured, 35 to 32 columns", " · 1", "1"),
    ] {
        assert_eq!(cut(rest).as_deref(), Some(cell), "{name}: {rest}");
    }
    // Measured, 31 and 30 columns: no count is left to name.
    let gone = cut(" ·");
    assert!(
        gone.as_deref().is_some_and(|text| text.contains("cut")),
        "{gone:?}"
    );
    // Measured, 29 and 28 columns: the row ends with the mode, as an idle seat's
    // does. The row decides, never the width of the pane.
    assert_eq!(cut(""), None);
}

/// Measured: at 39 columns an idle seat's mode row ends with the mode.
#[test]
fn shellmark_claude_idle_row_of_a_narrow_pane_is_no_running_work() {
    let idle = plain_text(claude!("shell-none-fullscreen-2.1.357-39x24"));
    let mode = "⏵⏵ bypass permissions on";
    assert_eq!(idle.matches(mode).count(), 1, "{idle}");
    assert_eq!(background_work(&idle, ToolKind::Claude), None);
    // Measured, 52 and 51 columns: a fresh seat's `← for agents` hint is cut to
    // its separator, and the key hint before it is no shell cell.
    let fresh = idle.replace(mode, &format!("{mode} (shift+tab to cycle) ·"));
    assert_eq!(background_work(&fresh, ToolKind::Claude), None);
}

macro_rules! taskcell {
    ($name:literal) => {
        include_str!(concat!(
            "../../../tests/fixtures/harness-state/taskcell/",
            $name,
            ".esc"
        ))
    };
}

#[test]
fn taskcell_claude_names_the_drawn_count_even_when_an_agent_block_follows() {
    for (raw, cell) in [
        (taskcell!("monitor-2.1.358-120x40"), "1 monitor"),
        (taskcell!("monitor-2.1.358-38x40"), "1 monit"),
        (
            taskcell!("shell-monitor-2.1.358-120x40"),
            "1 shell, 1 monitor",
        ),
        (taskcell!("shell-monitor-2.1.358-47x40"), "1 shell, 1 monit"),
        (
            taskcell!("agent-shell-2.1.358-120x40"),
            "2 background tasks",
        ),
        (taskcell!("agent-shell-2.1.358-38x40"), "2 backg"),
    ] {
        let frame = plain_text(raw);
        assert_eq!(
            background_work(&frame, ToolKind::Claude).as_deref(),
            Some(cell),
            "{frame}"
        );
    }
}

#[test]
fn taskcell_claude_finished_turn_with_a_monitor_still_accepts_messages() {
    for raw in [
        taskcell!("monitor-2.1.358-120x40"),
        taskcell!("shell-monitor-2.1.358-120x40"),
    ] {
        let frame = plain_text(raw);
        assert_eq!(
            classify(&frame, ToolKind::Claude),
            HarnessState::Idle,
            "{frame}"
        );
    }
}

#[test]
fn taskcell_claude_keeps_unknown_counts_and_ignores_them_outside_the_mode_row() {
    let idle = plain_text(claude!("shell-none-fullscreen-2.1.357-39x24"));
    let mode = "⏵⏵ bypass permissions on";
    for cell in ["2 tasks", "4 background tasks", "1 m", "2 b"] {
        let row = format!("{mode} · {cell}");
        let marked = idle.replace(mode, &row);
        assert_eq!(
            background_work(&marked, ToolKind::Claude).as_deref(),
            Some(cell),
            "{row}"
        );
        assert_eq!(
            background_work(&format!("{row}\n{idle}"), ToolKind::Claude),
            None
        );
    }
}

#[test]
fn taskcell_claude_lone_agent_needs_the_live_block_below_the_mode_row() {
    for raw in [
        taskcell!("agent-2.1.358-120x40"),
        taskcell!("agent-2.1.358-38x40"),
        taskcell!("agent-custom-2.1.358-120x40"),
    ] {
        let frame = plain_text(raw);
        assert_eq!(
            classify(&frame, ToolKind::Claude),
            HarnessState::Unknown,
            "{frame}"
        );
        assert_eq!(
            background_work(&frame, ToolKind::Claude).as_deref(),
            Some("background agent"),
            "{frame}"
        );
        for missing in ["⏺ main", "◯ "] {
            assert!(frame.contains(missing));
            let incomplete = frame.replace(missing, "");
            assert_eq!(
                background_work(&incomplete, ToolKind::Claude),
                None,
                "{incomplete}"
            );
        }
    }
}

#[test]
fn taskcell_claude_chooser_and_open_agent_keep_the_hold_until_return_to_main() {
    for raw in [
        taskcell!("agent-cursor-main-2.1.358-120x40"),
        taskcell!("agent-cursor-child-2.1.358-120x40"),
        taskcell!("agent-open-2.1.358-120x40"),
        taskcell!("agent-open-ended-2.1.358-120x40"),
    ] {
        let frame = plain_text(raw);
        assert_eq!(
            background_work(&frame, ToolKind::Claude).as_deref(),
            Some("background agent"),
            "{frame}"
        );
    }
    let returned = plain_text(taskcell!("agent-return-main-2.1.358-120x40"));
    assert_eq!(background_work(&returned, ToolKind::Claude), None);
}

#[test]
fn taskcell_claude_one_of_two_agents_finishing_keeps_the_hold() {
    for raw in [
        taskcell!("agents-two-2.1.358-120x40"),
        taskcell!("agents-one-ended-2.1.358-120x40"),
    ] {
        let frame = plain_text(raw);
        assert_eq!(
            background_work(&frame, ToolKind::Claude).as_deref(),
            Some("background agent"),
            "{frame}"
        );
    }
}

/// At 31 columns a finished agent's hint looks exactly like a cut work cell.
#[test]
fn taskcell_claude_bare_separator_after_the_mode_holds_even_after_completion() {
    let frame = plain_text(taskcell!("agent-ended-2.1.358-31x40"));
    let marker = background_work(&frame, ToolKind::Claude);
    assert!(
        marker.as_deref().is_some_and(|text| text.contains("cut")),
        "{frame}"
    );
}

#[test]
fn taskcell_claude_finished_agent_leaves_only_a_hint_even_when_cut() {
    for raw in [
        taskcell!("agent-ended-2.1.358-120x40"),
        taskcell!("agent-ended-2.1.358-62x40"),
        taskcell!("agent-ended-2.1.358-51x40"),
    ] {
        let frame = plain_text(raw);
        assert_eq!(background_work(&frame, ToolKind::Claude), None, "{frame}");
        assert_eq!(
            classify(&frame, ToolKind::Claude),
            HarnessState::Idle,
            "{frame}"
        );
    }
    let ellipsis = plain_text(taskcell!("agent-ended-2.1.358-32x40"));
    assert_eq!(background_work(&ellipsis, ToolKind::Claude), None);
    let ended = plain_text(taskcell!("agent-ended-2.1.358-120x40"));
    let transcript = format!("  ⏺ main\n  ◯ claude  Wait for timer  6s\n{ended}");
    assert_eq!(background_work(&transcript, ToolKind::Claude), None);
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
    // Derived: prose in the place of the measured row. Only a count is a marker.
    let codex_prose = plain_text(codex!("codex-background-terminal-0.180.0-80x30"))
        .replace(CODEX_ROW.trim(), "The background terminal has ended.");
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
        (ToolKind::Codex, codex_prose),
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
