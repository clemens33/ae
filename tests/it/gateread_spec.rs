//! FROZEN ACCEPTANCE (gateread): what the delivery gate and the watchdog read on measured screens
//! of Claude Code and Codex. Install byte-identically as `tests/it/gateread_spec.rs`, with
//! `mod gateread_spec;` in `tests/it/main.rs` and the folder `tests/fixtures/gateread/`, whose
//! README says how each screen was made.
//!
//! The gate took the lowest row that starts with a prompt glyph for the input box. So a draft whose
//! last row is a quote mark read as empty, and ae pasted into the words of a person. A side chat of
//! Codex read as the box of the agent, and the agent never saw the message. Other screens with an
//! empty box read as occupied or as a dictation, and no message got through.
//!
//! One direction is worse than the other: in doubt a box is occupied or unreadable, never empty.

use std::path::Path;

use ae::deliver::region::{self, Occupancy};
use ae::harness_state::{HarnessState, classify, dictation, has_human_draft};
use ae::tool::{InputModel, ToolKind};

macro_rules! frame {
    ($name:literal) => {
        include_str!(concat!("../fixtures/", $name))
    };
}

/// A draft of two rows. The second one is a quote mark alone.
const QUOTE: &str = frame!("gateread/claude-draft-quote-2.1.358-120x40.esc");
/// An empty box over a status line of the user that starts with `❯`.
const ARROW: &str = frame!("gateread/claude-status-arrow-2.1.358-120x40.esc");
/// An empty box over the row of a background agent, `Review the invoice export`.
const AGENT: &str = frame!("gateread/claude-agent-invoice-2.1.358-100x30.esc");
/// An empty box over a status line of the user that names the folder `invoice-service`.
const INVOICE: &str = frame!("gateread/claude-status-invoice-2.1.358-120x40.esc");
/// The main thread of Codex has the focus beside a side chat, and its box holds `half a thought`.
const BESIDE: &str = frame!("gateread/codex-side-main-draft-0.180.0-100x30.esc");

/// Every measured frame of Claude, Codex and Muse, and what ae 2026.12.135 reads on it: the frame,
/// the tool, the verdict of the gate with its content cells and their rows, the state the watchdog
/// reads, whether it sees a draft, and the dictation. `Dialog` stands for an occupied box whose cells
/// and rows may change: the screen shows a dialog and no input box, and the gate takes the marked
/// answer for a draft. The verdict stays (ruling F8), because ae names a dialog that opens after its
/// Enter only while the gate reads the box as occupied.
const READINGS: &str = frame!("gateread/readings.txt");

/// What the gate reads: the verdict, the content cells and their rows.
fn gate(tool: ToolKind, frame: &str) -> (Occupancy, usize, usize) {
    let model = if tool == ToolKind::Codex {
        InputModel::StyleDelimited
    } else {
        InputModel::BorderDelimited
    };
    let read = region::read(frame, model);
    (read.occupancy, read.cells, read.rows)
}

/// The rows that a plain capture prints of `frame`: the watchdog reads those.
fn printed(frame: &str) -> String {
    let mut rows: Vec<String> = Vec::new();
    for run in ae::sgr::parse(frame) {
        rows.resize(rows.len().max(run.line + 1), String::new());
        rows[run.line].push_str(&run.text);
    }
    let rows: Vec<&str> = rows.iter().map(|row| row.trim_end_matches(' ')).collect();
    rows.join("\n")
}

/// `frame` with `draft` typed into its empty box: the prompt row is the last one that starts with
/// the glyph of the tool in the first column. A new row starts two cells in, as both tools draw it.
fn typed(tool: ToolKind, frame: &str, draft: &str) -> String {
    let glyph = if tool == ToolKind::Codex {
        '›'
    } else {
        '❯'
    };
    let mut rows: Vec<String> = frame.split('\n').map(str::to_owned).collect();
    let prompt = rows.iter().rposition(|row| printed(row).starts_with(glyph));
    let Some(prompt) = prompt else {
        panic!("SETUP: a prompt row: {frame}");
    };
    let Some((before, _)) = rows[prompt].split_once(glyph) else {
        panic!("SETUP: the glyph: {frame}");
    };
    rows[prompt] = format!("{before}{glyph}\u{1b}[0m {}", draft.replace('\n', "\n  "));
    rows.join("\n")
}

/// What the gate must read of `draft`: its ink and its rows.
fn ink(draft: &str) -> (Occupancy, usize, usize) {
    let cells = draft.chars().filter(|glyph| !glyph.is_whitespace()).count();
    (Occupancy::Occupied, cells, draft.lines().count())
}

/// The frames of [`READINGS`]: the name, the tool, the reading and the frame itself.
#[allow(
    clippy::disallowed_methods,
    reason = "test code: it reads the named frames"
)]
fn measured() -> Vec<(&'static str, ToolKind, &'static str, String)> {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let measured = |line: &'static str| {
        let Some((name, rest)) = line.split_once(' ') else {
            panic!("SETUP: a name: {line}");
        };
        let Some((tool, was)) = rest.split_once(' ') else {
            panic!("SETUP: a tool: {line}");
        };
        let tool = match tool {
            "claude" => ToolKind::Claude,
            "codex" => ToolKind::Codex,
            _ => ToolKind::Muse,
        };
        let Ok(frame) = std::fs::read_to_string(fixtures.join(name)) else {
            panic!("SETUP: the frame {name}");
        };
        (name, tool, was, frame)
    };
    READINGS.lines().map(measured).collect()
}

#[test]
fn a_draft_that_ends_in_a_prompt_glyph_is_no_empty_box() {
    for glyph in ["❯", ">", "▌"] {
        let frame = QUOTE.replace("\n  >", &format!("\n  {glyph}"));
        let draft = format!("please keep this draft of mine\n{glyph}");
        assert_eq!(gate(ToolKind::Claude, &frame), ink(&draft), "{frame}");
        let whole = region::holds_pasted(&frame, InputModel::BorderDelimited, &draft);
        assert!(whole, "the box holds this text and nothing else: {frame}");
    }
    // A long draft scrolls in its box, and its last rows are a line and the glyph.
    let long = frame!("harness-state/claude-scrolled-above-2.1.337-80x24.esc");
    let frame = long.replace("fixture reply.", "fixture reply.\n  ────────\n  ❯");
    let whole = (Occupancy::Occupied, 363 + 9, 7 + 2);
    assert_eq!(gate(ToolKind::Claude, &frame), whole, "{frame}");
    for (name, tool, was, frame) in measured() {
        if tool == ToolKind::Claude && was.starts_with("Idle") {
            for last in ["❯", ">", "▌", "────────\n❯"] {
                let draft = format!("half a thought\n{last}");
                let frame = typed(tool, &frame, &draft);
                assert_eq!(gate(tool, &frame), ink(&draft), "{name}: {frame}");
            }
        }
    }
}

#[test]
fn a_draft_is_never_an_empty_box() {
    for (name, tool, was, frame) in measured() {
        if was.starts_with("Idle") {
            // The divider that Codex draws beside a side chat can also stand in a draft.
            for draft in ["half a thought", "│ half │ a thought", "│\n›"] {
                let frame = typed(tool, &frame, draft);
                assert_eq!(gate(tool, &frame), ink(draft), "{name}: {frame}");
            }
        }
    }
}

#[test]
fn an_empty_box_reads_as_empty_whatever_stands_beside_it() {
    let arrow = |glyph: &str| ARROW.replace("❯ work", &format!("{glyph} work"));
    let resumed = frame!("harness-state/claude-resumed-idle-149x37.txt");
    for frame in [
        arrow("❯"),
        arrow(">"),
        arrow("▌"),
        // A row of the transcript or of the status that is wider than the box.
        frame!("gateread/claude-hindi-line-2.1.358-80x40.esc").to_owned(),
        resumed.to_owned(),
    ] {
        let tool = ToolKind::Claude;
        assert_eq!(gate(tool, &frame), (Occupancy::Idle, 0, 0), "{frame}");
        assert!(!has_human_draft(&printed(&frame), tool), "{frame}");
        for draft in ["half a thought", "half a thought\n>"] {
            let frame = typed(tool, &frame, draft);
            assert_eq!(gate(tool, &frame), ink(draft), "{frame}");
        }
    }
}

#[test]
fn the_main_thread_of_codex_is_read_beside_an_open_side_chat() {
    let tool = ToolKind::Codex;
    // Every row also shows the side chat. Slice sidesplit reads the main half of a proven screen alone
    // (`sidesplit_spec`), where ae refused this box before. A restart would end the side chat of a
    // person, so it has a guard of its own (`reseat/shellmark_spec`).
    for (frame, state) in [
        (
            frame!("codex-composer/codex-side-main-0.177.4-100x30.esc"),
            HarnessState::Busy,
        ),
        (
            frame!("gateread/codex-side-main-0.180.0-120x40.esc"),
            HarnessState::Idle,
        ),
        (
            frame!("gateread/codex-side-main-0.180.0-200x30.esc"),
            HarnessState::Idle,
        ),
    ] {
        assert_eq!(gate(tool, frame), (Occupancy::Idle, 0, 0), "{frame}");
        assert_eq!(classify(&printed(frame), tool), state, "{frame}");
    }
    let row = BESIDE.replace("half a thought  ", "│ half a thought");
    for (frame, draft) in [
        (BESIDE, "half a thought"),
        (row.as_str(), "│ half a thought"),
        (
            frame!("gateread/codex-side-main-table-0.180.0-100x30.esc"),
            "│ half a thought │ in a table\n─────│\n›",
        ),
    ] {
        assert_eq!(gate(tool, frame), ink(draft), "{frame}");
        let state = classify(&printed(frame), tool);
        assert_ne!(state, HarnessState::Idle, "{frame}");
    }
    // A narrow pane shows one thread at a time, so this box is read.
    let alone = frame!("gateread/codex-side-main-0.180.0-40x30.esc");
    let plain = printed(alone);
    assert_eq!(gate(tool, alone), (Occupancy::Idle, 0, 0), "{alone}");
    assert_eq!(classify(&plain, tool), HarnessState::Idle, "{plain}");
    assert!(!has_human_draft(&plain, tool), "{plain}");
}

#[test]
fn a_side_chat_with_the_focus_is_never_the_empty_box_of_the_agent() {
    for frame in [
        frame!("gateread/codex-side-focused-0.180.0-80x24.esc"),
        // Up to 50 columns no row says `Side from main thread`, and the first message also changes
        // the name of the tab.
        frame!("gateread/codex-side-focused-0.180.0-40x30.esc"),
        frame!("gateread/codex-side-used-0.180.0-40x30.esc"),
        // Below 27 columns Codex also cuts the hint in the box.
        frame!("gateread/codex-side-focused-0.180.0-24x30.esc"),
        // These two show both threads. They were not read before.
        frame!("gateread/codex-side-focused-0.180.0-200x30.esc"),
        frame!("codex-composer/codex-side-focused-0.177.4-100x30.esc"),
    ] {
        let (read, ..) = gate(ToolKind::Codex, frame);
        assert_ne!(read, Occupancy::Idle, "{frame}");
    }
    // The same pane before `/side`. The hint in the box of the agent is cut there as well.
    let own = frame!("gateread/codex-main-0.180.0-24x30.esc");
    assert_eq!(gate(ToolKind::Codex, own), (Occupancy::Idle, 0, 0), "{own}");
}

#[test]
fn a_word_outside_the_mode_row_is_no_dictation() {
    let tool = ToolKind::Claude;
    // Each of these contains a word that Claude could use for a dictation.
    for word in [
        "invoice",
        "recorder",
        "speaker",
        "listener",
        "microphone",
        "dictation",
        "holding",
        "transcribe",
        "REC",
    ] {
        for frame in [AGENT, INVOICE].map(|frame| frame.replace("invoice", word)) {
            let plain = printed(&frame);
            assert!(!dictation(&frame, tool).active(), "{frame}");
            assert!(!dictation(&plain, tool).active(), "{plain}");
            assert_ne!(classify(&plain, tool), HarnessState::Busy, "{plain}");
        }
    }
}

#[test]
fn a_dictation_in_the_mode_row_still_stops_every_key() {
    let mode = "⏵⏵ bypass permissions on";
    for voice in ["listening…", "voice ready", "REC 0:03", "Transcribing…"] {
        // Claude Code 2.1.358 draws the second one in manual mode, the third one with vim keys.
        for row in [
            mode,
            "⏸ manual mode on",
            "-- INSERT -- ⏵⏵ bypass permissions on",
        ] {
            let row = format!("{row} · {voice}");
            for frame in [AGENT, INVOICE].map(|frame| printed(frame).replace(mode, &row)) {
                assert!(dictation(&frame, ToolKind::Claude).active(), "{frame}");
            }
        }
    }
}

#[test]
fn every_other_measured_frame_keeps_its_reading() {
    let mut moved = Vec::new();
    for (name, tool, was, frame) in measured() {
        let (read, cells, rows) = gate(tool, &frame);
        let gate = if was.starts_with("Dialog") && read == Occupancy::Occupied {
            "Dialog".to_owned()
        } else {
            format!("{read:?} {cells} {rows}")
        };
        let styled = frame.contains('\u{1b}');
        let plain = if styled {
            printed(&frame)
        } else {
            frame.clone()
        };
        let draft = if has_human_draft(&plain, tool) {
            "draft"
        } else {
            "-"
        };
        let state = classify(&plain, tool);
        let now = format!("{gate} {state:?} {draft} {:?}", dictation(&frame, tool));
        if now != was {
            moved.push(format!("{name}\n  was {was}\n  now {now}"));
        }
    }
    assert!(moved.is_empty(), "{}", moved.join("\n"));
}
