//! FROZEN ACCEPTANCE (nidle): ae reads the Claude Code of a person who has no status line, or one
//! of their own. Install byte-identically as `tests/it/stockclaude_spec.rs`, with
//! `mod stockclaude_spec;` in `tests/it/main.rs` and the folders `tests/fixtures/stock-claude/` and
//! `tests/fixtures/claude-bypass-consent/`, whose READMEs say how each screen was made.
//!
//! The reader took an input box for one only over a row that starts with `🧠`, which the private
//! status line of one person draws. For everybody else a finished Claude read as unknown: no idle
//! mark, no reminder, and messages to an orchestrator waited. The reader also knew a turn only by
//! its counter, which Claude draws after 10 to 30 seconds. The question for the Bypass Permissions
//! mode had no name, so a seat that waited for a person looked busy.
//!
//! The `anyclaude` tests (stockclaude) add the person with vim keys: Claude writes the state of the
//! keys before the mode, and ae read no such screen at all.
//!
//! One direction is worse than the other: in doubt a screen is unknown, never idle.

use std::fmt::Display;

use ae::dialog::{Reading, reading};
use ae::harness_state::{
    Dictation, HarnessIdentity, HarnessState, auto_continue_armed, classify,
    claude_limit_footer_live, current_identity, dictation, dictation_start_state, has_human_draft,
};
use ae::tool::ToolKind;
use ae::watchdog::human_prompt_class;

/// Named frames of a folder below `tests/fixtures/`, each with its name.
macro_rules! frames {
    ($folder:literal: $($name:literal),+ $(,)?) => {
        &[$((
            $name,
            include_str!(concat!("../fixtures/", $folder, "/", $name, "-2.1.358.txt")),
        )),+]
    };
}

type Frames = &'static [(&'static str, &'static str)];

/// A finished turn, with and without a status line, in both renderers. `shell-*` still runs a
/// background shell, and at 40 columns its done row wraps.
const FINISHED: Frames = frames!["stock-claude":
    "done-80x24",
    "done-40x23",
    "done-classic-40x23",
    "done-status-40x23",
    "done-odd-80x24",
    "done-plan-40x23",
    "shell-80x24",
    "shell-40x23",
    "shell-classic-40x23",
    "quoted-consent-80x40",
];

/// The first screen, before any turn.
const FIRST: Frames = frames!["stock-claude":
    "first-120x40",
    "first-80x24",
    "first-40x23",
    "first-classic-80x24",
    "first-classic-40x23",
    "first-consented-40x23",
    "first-mail-120x40",
    "first-mail-40x23",
    "first-plan-40x23",
    "first-status-120x40",
    "first-odd-80x24",
];

/// A running turn: `bare-*` in its first seconds, without a counter.
const TURNS: Frames = frames!["stock-claude":
    "bare-120x40",
    "bare-80x24",
    "bare-40x23",
    "bare-classic-40x23",
    "bare-tip-40x23",
    "bare-status-120x40",
    "bare-odd-80x24",
    "bare-plan-40x23",
    "turn-80x24",
    "turn-40x23",
];

/// Typed text in the box, at rest and during a turn. In `draft-box-*` the status line of the person
/// draws an empty box of its own below the real one.
const DRAFTS: Frames = frames!["stock-claude":
    "draft-80x24",
    "draft-40x23",
    "draft-box-80x24",
    "turn-draft-40x23",
    "turn-queued-40x23",
];

/// A running turn whose status wraps, because a hook of the person writes its message there.
const WRAPPED: Frames = frames!["stock-claude":
    "hook-40x23",
    "hook-tip-40x23",
    "hook-stop-40x23",
    "hook-long-40x23",
    "hook-wide-80x24",
];

/// A turn that a person stopped or refused, and one that was killed in a tool and then resumed.
const STOPPED: Frames = frames!["stock-claude":
    "stopped-text-80x24",
    "stopped-text-40x23",
    "stopped-text-classic-40x23",
    "stopped-tool-40x23",
    "stopped-tool-45x23",
    "stopped-resumed-80x24",
    "refused-80x24",
];

/// Screens on which nothing ends the turn. `unanswered` (resumed after a kill) and `failed` rest,
/// the others work. `stopping` is the moment of an Esc: its tool still runs, and neither a spinner
/// nor the mode row says so.
const UNENDED: Frames = frames!["stock-claude":
    "unanswered-40x23",
    "failed-40x23",
    "stopping-classic-40x23",
    "retry-80x24",
    "retry-40x23",
    "shellmode-40x23",
    "calm-80x24",
];

/// A question of Claude.
const QUESTIONS: Frames = frames!["stock-claude": "question-40x23"];

/// A person with vim keys, at rest in INSERT, where each box starts. Claude writes the sign before the
/// mode, and at 40 columns it cuts the last word of `bypass permissions on`.
const INSERT_RESTS: Frames = frames!["stock-claude":
    "insert-first-80x24",
    "insert-first-40x23",
    "insert-first-plan-40x23",
    "insert-done-status-80x24",
    "insert-done-40x23",
    "insert-done-plan-40x23",
    "insert-shell-80x24",
    "insert-shell-40x23",
];

/// The same in a turn. In INSERT the mode row offers no interrupt.
const INSERT_TURNS: Frames = frames!["stock-claude":
    "insert-turn-80x24",
    "insert-turn-40x23",
    "insert-turn-plan-40x23",
    "insert-turn-status-80x24",
];

/// The same with typed text, and with a queued message during a turn.
const INSERT_DRAFTS: Frames = frames!["stock-claude": "insert-draft-80x24", "insert-queued-80x24"];

/// Vim keys while text is selected, with an empty box and with a draft.
const SELECTIONS: Frames = frames!["stock-claude":
    "visual-first-80x24",
    "visual-done-40x23",
    "visual-draft-80x24",
    "visual-line-draft-80x24",
];

/// The question for the Bypass Permissions mode, with either answer selected.
const CONSENTS: Frames = frames!["claude-bypass-consent":
    "consent-120x40",
    "consent-80x24",
    "consent-40x23",
    "consent-39x12",
    "consent-yes-80x24",
    "consent-yes-40x23",
];

/// What Claude can print beside the box of a seat at rest: its effort, and the key that brings
/// deleted text back.
const NOTICES: [&str; 6] = [
    "○ low · /effort",
    "◐ medium · /effort",
    "● high · /effort",
    "◉ xhigh · /effort",
    "◈ max · /effort",
    "ctrl+y to paste deleted text",
];

/// The start of the mode row in each mode of Claude.
const MODES: [&str; 6] = [
    "⏵⏵ accept edits on",
    "⏵⏵ auto mode on",
    "⏵⏵ bypass permissions on",
    "⏵⏵ don't ask on",
    "⏸ manual mode on",
    "⏸ plan mode on",
];

/// A row that nobody measured.
const UNFAMILIAR: &str = "Unrecognized vendor state";

/// What ae reads on a frame: the state, whether the box holds a draft, and the dictation.
type Read = (HarnessState, bool, Dictation);
const IDLE: Read = (HarnessState::Idle, false, Dictation::Clear);
const BUSY: Read = (HarnessState::Busy, false, Dictation::Clear);
const DRAFT: Read = (HarnessState::Unknown, true, Dictation::Clear);

fn read(frame: &str) -> Read {
    let tool = ToolKind::Claude;
    (
        classify(frame, tool),
        has_human_draft(frame, tool),
        dictation(frame, tool),
    )
}

/// The rows that a plain capture prints of the styled `frame`.
fn printed(frame: &str) -> String {
    let mut rows: Vec<String> = Vec::new();
    for run in ae::sgr::parse(frame) {
        rows.resize(rows.len().max(run.line + 1), String::new());
        rows[run.line].push_str(&run.text);
    }
    let rows: Vec<&str> = rows.iter().map(|row| row.trim_end_matches(' ')).collect();
    rows.join("\n")
}

/// The frame `name` of `frames`.
fn frame(frames: Frames, name: &str) -> &'static str {
    let Some((_, frame)) = frames.iter().find(|(known, _)| *known == name) else {
        panic!("SETUP: a frame named {name}");
    };
    frame
}

/// `frame` with every row filled up to the width of the pane. `capture-pane -J` prints such blanks,
/// and the fixtures leave them out.
fn padded(frame: &str) -> String {
    let width = frame.lines().map(|row| row.chars().count()).max();
    let width = width.unwrap_or_default();
    let rows: Vec<String> = frame.lines().map(|row| format!("{row:<width$}")).collect();
    rows.join("\n")
}

/// Every frame reads as `want`, with and without the blanks of [`padded`], and a dictation starts
/// from the same state.
#[track_caller]
fn all_read<N: Display, F: AsRef<str>>(want: Read, frames: impl IntoIterator<Item = (N, F)>) {
    let mut wrong = Vec::new();
    let mut first = None;
    for (name, frame) in frames {
        let frame = frame.as_ref();
        for (how, frame) in [("as cut", frame.to_owned()), ("padded", padded(frame))] {
            let start = dictation_start_state(&frame, ToolKind::Claude);
            let read = read(&frame);
            if (read, start) != (want, want.0) {
                wrong.push(format!("{name}, {how}: {read:?}, a dictation: {start:?}"));
                first = first.or(Some(frame));
            }
        }
    }
    let first = first.unwrap_or_default();
    let list = wrong.join("\n");
    assert!(
        wrong.is_empty(),
        "want {want:?}\n{list}\nthe first of them:\n{first}"
    );
}

/// No frame proves a seat at rest, or anything else.
#[track_caller]
fn none_read<N: Display, F: AsRef<str>>(frames: impl IntoIterator<Item = (N, F)>) {
    for (name, frame) in frames {
        for frame in [frame.as_ref().to_owned(), padded(frame.as_ref())] {
            let state = classify(&frame, ToolKind::Claude);
            let start = dictation_start_state(&frame, ToolKind::Claude);
            let unknown = HarnessState::Unknown;
            assert_eq!((state, start), (unknown, unknown), "{name}\n{frame}");
        }
    }
}

/// Where a test puts a row into a frame of the default renderer, whose last row is the mode row.
#[derive(Debug, Clone, Copy)]
enum Place {
    /// Directly above the box.
    AboveBox,
    /// Directly below a box of one row, where Claude draws its limit rows.
    BelowBox,
    /// Between the box and the mode row, where the status line of a person stands.
    AboveMode,
    BelowMode,
}

/// The index of the upper rule of the box in `rows`.
fn upper(rows: &[&str]) -> usize {
    let Some(prompt) = rows.iter().rposition(|row| row.starts_with('❯')) else {
        panic!("SETUP: a prompt row: {rows:?}");
    };
    assert!(rows[prompt - 1].starts_with('─'), "SETUP: a box: {rows:?}");
    prompt - 1
}

/// `frame` with `added` as rows of their own at `place`.
fn with(frame: &str, place: Place, added: &str) -> String {
    let mut rows: Vec<&str> = frame.lines().collect();
    let last = rows.len() - 1;
    assert!(MODES.iter().any(|mode| rows[last].contains(mode)), "SETUP");
    let at = match place {
        Place::AboveBox => upper(&rows),
        Place::BelowBox => upper(&rows) + 3,
        Place::AboveMode => last,
        Place::BelowMode => last + 1,
    };
    rows.insert(at, added);
    rows.join("\n")
}

/// `text` as Claude draws it at the right edge of the pane of `frame`, two cells short of it.
fn right_aligned(frame: &str, text: &str) -> String {
    let rows: Vec<&str> = frame.lines().collect();
    let width = rows[upper(&rows)].chars().count() - 2;
    format!("{text:>width$}")
}

/// `frame` with `text` in the slot of the context counter, on the row directly above the box.
fn in_slot(frame: &str, text: &str) -> String {
    let text = right_aligned(frame, text);
    let mut rows: Vec<&str> = frame.lines().collect();
    let slot = upper(&rows) - 1;
    rows[slot] = &text;
    rows.join("\n")
}

/// `frame` with `row` as its last row, in place of the mode row.
fn closed_by(frame: &str, row: &str) -> String {
    let rows: Vec<&str> = frame.lines().collect();
    let kept = rows[..rows.len() - 1].join("\n");
    format!("{kept}\n{row}")
}

/// `frame` with `mode` behind the sign of INSERT as its last row.
fn inserting(frame: &str, mode: &str) -> String {
    closed_by(frame, &format!("  -- INSERT -- {mode}"))
}

/// The frames of seats at rest that the tests below change.
fn at_rest() -> [(&'static str, &'static str); 4] {
    [
        ("done-80x24", frame(FINISHED, "done-80x24")),
        ("done-40x23", frame(FINISHED, "done-40x23")),
        ("first-80x24", frame(FIRST, "first-80x24")),
        ("first-40x23", frame(FIRST, "first-40x23")),
    ]
}

/// The same for running turns.
fn in_a_turn() -> [(&'static str, &'static str); 2] {
    [
        ("bare-80x24", frame(TURNS, "bare-80x24")),
        ("bare-40x23", frame(TURNS, "bare-40x23")),
    ]
}

/// The same for drafts.
fn with_a_draft() -> [(&'static str, &'static str); 2] {
    [
        ("draft-80x24", frame(DRAFTS, "draft-80x24")),
        ("draft-40x23", frame(DRAFTS, "draft-40x23")),
    ]
}

/// Every one of `frames` after `change`, for each of `rows`. The name says both.
fn each<const N: usize>(
    frames: [(&'static str, &'static str); N],
    rows: &[&str],
    change: impl Fn(&str, &str) -> String,
) -> Vec<(String, String)> {
    let mut changed = Vec::new();
    for (name, frame) in frames {
        for row in rows {
            changed.push((format!("{name} with {row:?}"), change(frame, row)));
        }
    }
    changed
}

#[test]
fn nidle_a_finished_stock_claude_reads_idle() {
    all_read(IDLE, FINISHED.iter().copied());
}

#[test]
fn nidle_the_first_screen_reads_idle_before_any_turn() {
    all_read(IDLE, FIRST.iter().copied());
}

#[test]
fn nidle_a_turn_reads_busy_from_its_first_second() {
    all_read(BUSY, TURNS.iter().copied());
    let glyphs = ["✻", "✽", "✶", "✳", "✢", "·"].map(|glyph| format!("{glyph} Computing…"));
    let glyphs = glyphs.each_ref().map(String::as_str);
    let above = |frame: &str, row: &str| with(frame, Place::AboveBox, row);
    all_read(BUSY, each(at_rest(), &glyphs, above));
}

#[test]
fn nidle_typed_text_on_a_stock_frame_is_a_draft() {
    all_read(DRAFT, DRAFTS.iter().copied());
}

/// The notice stands directly above the box, or as the last row in the classic renderer.
#[test]
fn nidle_the_measured_notices_beside_the_box_say_nothing() {
    all_read(IDLE, each(at_rest(), &NOTICES, in_slot));
    all_read(BUSY, each(in_a_turn(), &NOTICES, in_slot));
    all_read(DRAFT, each(with_a_draft(), &NOTICES, in_slot));
    let last = |frame: &str, row: &str| with(frame, Place::BelowMode, &right_aligned(frame, row));
    let done = [
        ("done-80x24", frame(FINISHED, "done-80x24")),
        ("done-40x23", frame(FINISHED, "done-40x23")),
    ];
    let turns = [
        ("turn-80x24", frame(TURNS, "turn-80x24")),
        ("turn-40x23", frame(TURNS, "turn-40x23")),
    ];
    all_read(IDLE, each(done, &NOTICES, last));
    all_read(BUSY, each(turns, &NOTICES, last));
}

#[test]
fn nidle_a_notice_counts_only_word_for_word_in_its_slot() {
    let near = [
        "◐ low · /effort",
        "○ high · /effort",
        "○ ultra · /effort",
        "○ low · /effort now",
        "○ low",
        "ctrl+y to paste",
        "ctrl+z to paste deleted text",
        UNFAMILIAR,
    ];
    none_read(each(at_rest(), &near, in_slot));
    let last = |frame: &str, row: &str| with(frame, Place::BelowMode, &right_aligned(frame, row));
    none_read(each(at_rest(), &near, last));
    // The right words in a place where Claude does not draw them.
    let left = |frame: &str, row: &str| with(frame, Place::AboveBox, row);
    none_read(each(at_rest(), &NOTICES, left));
    let twice = |frame: &str, row: &str| {
        let row = right_aligned(frame, row);
        with(frame, Place::AboveBox, &format!("{row}\n{row}"))
    };
    none_read(each(at_rest(), &NOTICES, twice));
}

#[test]
fn nidle_each_mode_of_claude_closes_a_frame() {
    let mode = |frame: &str, mode: &str| frame.replace("⏵⏵ bypass permissions on", mode);
    all_read(IDLE, each(at_rest(), &MODES, mode));
    all_read(BUSY, each(in_a_turn(), &MODES, mode));
    all_read(DRAFT, each(with_a_draft(), &MODES, mode));
}

/// The one sign of a turn whose spinner is out of view. A narrow pane cuts the last cell.
#[test]
fn nidle_a_mode_row_that_offers_to_interrupt_is_never_idle() {
    for mode in MODES {
        let offers = [
            " · esc to interrupt",
            " (shift+tab to cycle) · esc to interrupt · ← for agents",
            " · esc to interrupt · ← for ag…",
            " · esc to interrupt ·…",
            " · esc to interr…",
            " · esc to i…",
        ]
        .map(|offer| format!("  {mode}{offer}"));
        let offers = offers.each_ref().map(String::as_str);
        none_read(each(at_rest(), &offers, closed_by));
    }
}

/// Without its own mode row a box can be a quote, or the vendor changed the screen.
#[test]
fn nidle_a_box_without_the_mode_row_of_claude_is_not_read() {
    let others = [
        "",
        "  ⏵⏵ my arrows",
        "  ⏵⏵",
        "  ⏸ my pause",
        "  my status line, bypass permissions on",
    ];
    let odd = [
        ("done-odd-80x24", frame(FINISHED, "done-odd-80x24")),
        ("done-status-40x23", frame(FINISHED, "done-status-40x23")),
        ("first-odd-80x24", frame(FIRST, "first-odd-80x24")),
        ("bare-odd-80x24", frame(TURNS, "bare-odd-80x24")),
    ];
    let frames = [
        each(at_rest(), &others, closed_by),
        each(in_a_turn(), &others, closed_by),
        each(odd, &others, closed_by),
    ];
    for (name, frame) in frames.concat() {
        let state = classify(&frame, ToolKind::Claude);
        let voice = dictation(&frame, ToolKind::Claude);
        let want = (HarnessState::Unknown, Dictation::Unread);
        assert_eq!((state, voice), want, "{name}\n{frame}");
    }
}

/// The rows between the box and the mode row belong to the person, whatever they print, and also
/// without the indent that Claude gives them.
#[test]
fn nidle_the_status_line_of_a_person_proves_nothing() {
    let status = [
        "❯ my prompt glyph",
        "⏵⏵ my arrows",
        "⏵⏵ my voice recorder",
        "✻ Baked for 3s · done 2:00 AM",
        "✻ Enchanting… (12s · esc to interrupt)",
        "esc to interrupt is a key",
        "recording · listening… · voice",
        "⏺ REC · tap to send",
        "enter to confirm · esc to cancel",
        UNFAMILIAR,
    ];
    let indented = |frame: &str, row: &str| with(frame, Place::AboveMode, &format!("  {row}"));
    let flush = |frame: &str, row: &str| with(frame, Place::AboveMode, row);
    for frames in [
        each(at_rest(), &status, indented),
        each(at_rest(), &status, flush),
    ] {
        all_read(IDLE, frames);
    }
    for frames in [
        each(in_a_turn(), &status, indented),
        each(in_a_turn(), &status, flush),
    ] {
        all_read(BUSY, frames);
    }
    for frames in [
        each(with_a_draft(), &status, indented),
        each(with_a_draft(), &status, flush),
    ] {
        all_read(DRAFT, frames);
    }
}

/// Claude draws the rows of a usage limit itself, directly below the box.
#[test]
fn nidle_the_limit_rows_of_claude_are_read_on_a_stock_frame() {
    let rows = "  ⚠ Usage limit reached · limit resets 12am\n    \
                Continuing automatically at 12am · Esc to cancel";
    for name in ["done-80x24", "done-40x23", "done-odd-80x24"] {
        let frame = frame(FINISHED, name);
        for (place, want) in [(Place::BelowBox, true), (Place::AboveBox, false)] {
            let screen = with(frame, place, rows);
            let read = (
                claude_limit_footer_live(&screen, ToolKind::Claude),
                auto_continue_armed(&screen, ToolKind::Claude),
            );
            assert_eq!(read, (want, want), "{name}, {place:?}\n{screen}");
        }
    }
}

/// ae shows no model and no effort of a seat whose status line it does not know.
#[test]
fn nidle_a_foreign_status_line_names_no_model() {
    for (name, frame) in [FIRST, FINISHED, TURNS].concat() {
        let identity = current_identity(frame, ToolKind::Claude);
        assert_eq!(identity, HarnessIdentity::default(), "{name}");
    }
}

#[test]
fn nidle_an_active_dictation_is_seen_over_any_status_line() {
    let frames = [
        ("done-80x24", frame(FINISHED, "done-80x24")),
        ("done-status-40x23", frame(FINISHED, "done-status-40x23")),
        ("done-odd-80x24", frame(FINISHED, "done-odd-80x24")),
        ("first-odd-80x24", frame(FIRST, "first-odd-80x24")),
        ("first-80x24", frame(FIRST, "first-80x24")),
    ];
    for (name, frame) in frames {
        let mode = "  ⏵⏵ bypass permissions on (shift+tab to cycle) · keep holding…";
        let bar = |frame: String| frame.replace("❯\u{a0}\n", "❯\u{a0}▁\n");
        for (screen, want) in [
            (closed_by(frame, mode), Dictation::Warming),
            (bar(in_slot(frame, "listening…")), Dictation::Holding),
            (in_slot(frame, "⏺ REC · tap to send"), Dictation::Tapping),
            (in_slot(frame, "Transcribing…"), Dictation::Transcribing),
        ] {
            let read = (
                classify(&screen, ToolKind::Claude),
                dictation(&screen, ToolKind::Claude),
            );
            assert_eq!(read, (HarnessState::Busy, want), "{name}\n{screen}");
        }
    }
}

#[test]
fn nidle_an_unfamiliar_row_beside_the_box_keeps_a_frame_unknown() {
    let indented = format!("  {UNFAMILIAR}");
    let output = format!("⏺ {UNFAMILIAR}");
    let list = format!("  · {UNFAMILIAR}…");
    let rows = [UNFAMILIAR, &indented, &output, &list];
    let above = |frame: &str, row: &str| with(frame, Place::AboveBox, row);
    let below = |frame: &str, row: &str| with(frame, Place::BelowMode, row);
    let shells = [("shell-40x23", frame(FINISHED, "shell-40x23"))];
    for change in [&above as &dyn Fn(&str, &str) -> String, &below] {
        none_read(each(at_rest(), &rows, change));
        none_read(each(in_a_turn(), &rows, change));
        none_read(each(shells, &rows, change));
    }
}

/// `done-40x23` with `row` in place of its newest done row.
fn with_done(row: &str) -> (String, String) {
    let frame = frame(FINISHED, "done-40x23");
    let done = "✻ Churned for 0s · done 2:42 AM";
    assert_eq!(frame.matches(done).count(), 1, "SETUP: {frame}");
    (format!("{row:?}"), frame.replace(done, row))
}

/// A row that wraps ends in the rest of the same sentence. Any other row below it is output.
#[test]
fn nidle_a_done_row_may_wrap_but_has_to_be_whole() {
    let whole = [
        "✻ Worked for 0s · done 2:42 AM · 1 shell\n  still running",
        "✻ Churned for 0s · done 2:42 AM · 1\n  shell still running",
        "✻ Churned for 0s · done 2:42 AM · 12\n  shells still running",
        "✻ Sautéed for 0s · done 3:36 PM · 1\n  monitor still running",
        "✻ Cogitated for 0s · done 3:36 PM · 1\n  shell, 1 monitor still running",
        "✻ Cogitated for 1h 12m 34s · done 10:31\n  PM",
        "✻ Cogitated for 1h 12m 34s · done\n  Tuesday 10:31 PM",
    ];
    all_read(IDLE, whole.map(with_done));
    let more = [
        "✻ Worked for 0s · done 2:42 AM\n  more output",
        "✻ Worked for 0s · done 2:42 AM · 1 shell\n  and some output",
        "✻ Worked for 0s · done 2:42 AM · 1 shell\nstill running",
        "✻ Worked for 0s · done 2:42 AM · 1 shell\n     still running",
        "✻ Worked for 0s · done 2:42 AM · 1 shell\n\n  still running",
        "✻ Worked for 0s · done 2:42 AM · 1 shell\n  still running\n  and more",
        "✻ Cogitated for 1h 12m 34s · done 10:31\n  PM and more",
        "⏺ Worked for 0s · done 2:42 AM · 1 shell\n  still running",
    ];
    none_read(more.map(with_done));
}

/// The shell of the person, or the rest of the question that the person just answered.
#[test]
fn nidle_the_rows_above_the_banner_say_nothing() {
    let rows = [
        UNFAMILIAR,
        "❯ claude",
        "────────────────────────────────────────\n  Bypass Permissions mode",
        "✻ Worked for 2s · done 9:10 PM",
        "⏺ An older answer.",
    ];
    let above = |frame: &str, row: &str| format!("{row}\n{frame}");
    let screens = [
        ("first-80x24", frame(FIRST, "first-80x24")),
        ("first-40x23", frame(FIRST, "first-40x23")),
        ("first-mail-40x23", frame(FIRST, "first-mail-40x23")),
    ];
    all_read(IDLE, each(screens, &rows, above));
    let versions = ["v2.1.332", "v2.2.0", "v3.0.12"];
    let version = |frame: &str, version: &str| frame.replace("v2.1.358", version);
    all_read(IDLE, each(screens, &versions, version));
}

#[test]
fn nidle_the_first_screen_needs_its_whole_banner() {
    for name in ["first-80x24", "first-40x23", "first-mail-40x23"] {
        let frame = frame(FIRST, name);
        let rows: Vec<&str> = frame.lines().collect();
        let banner: Vec<usize> = (0..8)
            .filter(|&at| rows[at].contains("Claude Code v") || rows[at].contains(['▛', '█', '▝']))
            .collect();
        let count = if name == "first-80x24" { 3 } else { 4 };
        assert_eq!(banner.len(), count, "SETUP: the banner of {name}\n{frame}");
        for pair in banner.windows(2) {
            let mut gone = rows.clone();
            gone.remove(pair[0]);
            let mut other = rows.clone();
            other[pair[0]] = UNFAMILIAR;
            let mut swapped = rows.clone();
            swapped.swap(pair[0], pair[1]);
            let mut split = rows.clone();
            split.insert(pair[1], UNFAMILIAR);
            none_read(
                [gone, other, swapped, split]
                    .map(|rows| (format!("{name}, {pair:?}"), rows.join("\n"))),
            );
        }
    }
    // One word of the notice of a letter is another notice.
    let mail = frame(FIRST, "first-mail-40x23");
    let other = mail.replace("/letter to open", "/letter to answer");
    assert_ne!(other, mail, "SETUP");
    none_read([("another notice", other)]);
}

#[test]
fn nidle_a_question_is_never_idle() {
    none_read(QUESTIONS.iter().copied());
    none_read(CONSENTS.iter().copied());
    for (name, frame) in [QUESTIONS, CONSENTS].concat() {
        assert!(!has_human_draft(frame, ToolKind::Claude), "{name}\n{frame}");
    }
}

/// The block that Claude draws below its mode row while an agent runs.
#[test]
fn nidle_an_agent_block_is_never_idle() {
    let agent = "◯ general-purpose  Review the invoice export  3s · ↑ 8 tokens";
    let block = format!("\n  ⏺ main\n  {agent}");
    let below = |frame: &str, row: &str| with(frame, Place::BelowMode, row);
    none_read(each(at_rest(), &[&block], below));
    let alone = format!("\n  {agent}");
    none_read(each(at_rest(), &[&alone], below));
}

/// The status in the brackets goes on, row by row, until its bracket closes.
#[test]
fn nidle_a_spinner_whose_status_wraps_is_a_running_turn() {
    all_read(BUSY, WRAPPED.iter().copied());
    let frame = frame(WRAPPED, "hook-stop-40x23");
    let last = "↓ 22 tokens)";
    none_read([
        ("no bracket", changed(frame, last, "↓ 22 tokens")),
        ("another row", changed(frame, last, UNFAMILIAR)),
        (
            "a row after it",
            changed(frame, last, &format!("{last}\n{UNFAMILIAR}")),
        ),
        (
            "a blank row in it",
            changed(frame, last, &format!("\n{last}")),
        ),
        ("no spinner", changed(frame, "✶ Fermenting", "⏺ Fermenting")),
    ]);
}

/// Claude writes that it waits, as it does after a finished turn. ae reads a stopped Codex alike.
#[test]
fn nidle_a_stopped_turn_is_at_rest() {
    all_read(IDLE, STOPPED.iter().copied());
}

/// The line stands in the first column after text, where it wraps. Below a tool it is cut in the
/// last cell of a narrow pane.
#[test]
fn nidle_only_the_whole_line_of_claude_ends_a_stopped_turn() {
    let line = "Interrupted · What should Claude do instead?";
    let cut = "Interrupted · What should Claude d…";
    let text = frame(STOPPED, "stopped-text-80x24");
    let wrapped = frame(STOPPED, "stopped-text-40x23");
    let tool = frame(STOPPED, "stopped-resumed-80x24");
    let narrow = frame(STOPPED, "stopped-tool-40x23");
    let below = format!("{line}\n  {UNFAMILIAR}");
    none_read([
        ("an answer", changed(text, "∷ Int", "⏺ Int")),
        ("no glyph", changed(text, "∷ Int", "Int")),
        ("indented", changed(text, "∷ Int", "  ∷ Int")),
        ("one word", changed(text, line, "Interrupted")),
        ("other words", changed(text, "Claude do", "I do")),
        ("more words", changed(text, "instead?", "instead? Go on.")),
        ("a row below it", changed(text, line, &below)),
        ("half of it", changed(wrapped, "  instead?", "")),
        ("another half", changed(wrapped, "  instead?", "  next?")),
        ("no tool", changed(tool, "⎿ \u{a0}Int", "Int")),
        ("a row below a tool", changed(tool, line, &below)),
        ("cut before the edge", changed(tool, line, cut)),
        (
            "cut in other words",
            changed(narrow, "Claude d…", "Claude x…"),
        ),
        (
            "cut without a sign",
            changed(narrow, "Claude d…", "Claude do"),
        ),
    ]);
    for (name, frame) in STOPPED {
        let running = "  ⏵⏵ bypass permissions on · esc to interrupt";
        none_read([(name, closed_by(frame, running))]);
    }
}

/// That no sign of work is in sight proves no rest.
#[test]
fn nidle_a_screen_without_the_end_of_a_turn_is_unknown() {
    none_read(UNENDED.iter().copied());
}

/// With nothing at all above the box there is no row that ae could fail to know.
#[test]
fn nidle_a_box_below_an_empty_screen_is_at_rest() {
    let empty = |frame: &str| {
        let rows: Vec<&str> = frame.lines().collect();
        let above = upper(&rows);
        let mut kept = vec![""; above];
        kept.extend_from_slice(&rows[above..]);
        kept.join("\n")
    };
    all_read(IDLE, at_rest().map(|(name, frame)| (name, empty(frame))));
    let running = "  ⏵⏵ bypass permissions on · esc to interrupt";
    let offered = |frame: &str| closed_by(&empty(frame), running);
    none_read(at_rest().map(|(name, frame)| (name, offered(frame))));
}

/// The verbose mode of Claude counts tokens in the place of the notices.
#[test]
fn nidle_the_token_count_of_a_verbose_claude_says_nothing() {
    let verbose = frames!["stock-claude": "verbose-80x24", "verbose-40x23"];
    all_read(IDLE, verbose.iter().copied());
    let counts = ["909 tokens", "123465 tokens"];
    all_read(IDLE, each(at_rest(), &counts, in_slot));
    all_read(BUSY, each(in_a_turn(), &counts, in_slot));
    all_read(DRAFT, each(with_a_draft(), &counts, in_slot));
    let last = |frame: &str, row: &str| with(frame, Place::BelowMode, &right_aligned(frame, row));
    let done = [("done-40x23", frame(FINISHED, "done-40x23"))];
    let turn = [("turn-40x23", frame(TURNS, "turn-40x23"))];
    all_read(IDLE, each(done, &counts, last));
    all_read(BUSY, each(turn, &counts, last));
    let near = ["909 token", "tokens", "909 tokens left", "about 909 tokens"];
    none_read(each(at_rest(), &near, in_slot));
    let left = |frame: &str, row: &str| with(frame, Place::AboveBox, row);
    none_read(each(at_rest(), &counts, left));
}

/// At 40 columns the notice of a finished compaction wraps. A running one has a spinner that counts.
#[test]
fn nidle_a_compaction_is_read_in_a_narrow_pane() {
    let frames = frames!["stock-claude": "compacted-40x23", "compacting-40x23"];
    let compacted = frame(frames, "compacted-40x23");
    all_read(IDLE, [("compacted", compacted)]);
    all_read(BUSY, [("compacting", frame(frames, "compacting-40x23"))]);
    let last = "     summary)";
    none_read([
        ("half of it", changed(compacted, last, "")),
        ("another half", changed(compacted, last, "     history)")),
        (
            "a row below it",
            changed(compacted, last, &format!("{last}\n     and more")),
        ),
    ]);
}

/// The frames of the owner around a compaction, without their status line.
#[test]
fn nidle_a_finished_compaction_is_idle_and_a_running_one_is_unknown() {
    let bare = |frame: &str| -> String {
        let rows: Vec<&str> = frame.lines().filter(|row| !row.contains('🧠')).collect();
        assert_eq!(rows.len() + 1, frame.lines().count(), "SETUP: {frame}");
        rows.join("\n")
    };
    let compacted = include_str!("../fixtures/harness-state/claude-compacted-2.1.280.txt");
    let restored = include_str!("../fixtures/harness-state/claude-compactrows-few-80.txt");
    all_read(
        IDLE,
        [
            ("compacted", bare(compacted)),
            ("files restored", bare(restored)),
        ],
    );
    let compacting = include_str!("../fixtures/harness-state/claude-compacting-2.1.280.txt");
    none_read([("compacting", bare(compacting))]);
}

/// The sign of the vim keys stands before the mode and changes nothing else.
#[test]
fn anyclaude_vim_keys_change_no_reading() {
    all_read(IDLE, INSERT_RESTS.iter().copied());
    all_read(BUSY, INSERT_TURNS.iter().copied());
    all_read(DRAFT, INSERT_DRAFTS.iter().copied());
}

#[test]
fn anyclaude_each_mode_counts_behind_the_insert_sign() {
    all_read(IDLE, each(at_rest(), &MODES, inserting));
    all_read(BUSY, each(in_a_turn(), &MODES, inserting));
    all_read(DRAFT, each(with_a_draft(), &MODES, inserting));
    let hinted = |frame: &str, mode: &str| {
        inserting(frame, &format!("{mode} (shift+tab to cycle) · ← for ag…"))
    };
    all_read(IDLE, each(at_rest(), &MODES, hinted));
}

/// A message to a box with a selection lands in it, but the Enter after it does not send it. So a
/// selection stays unread, like each row that nobody measured. Only the sign explains a cut mode.
#[test]
fn anyclaude_only_a_known_mode_counts_behind_the_insert_sign() {
    none_read(SELECTIONS.iter().copied());
    let others = [
        "  -- INSERT --",
        "  -- INSERT -- my own words",
        "  -- INSERT -- ⏵⏵ my arrows",
        "  -- INSERT -- ⏵⏵ bypass",
        "  -- INSERT -- bypass permissions on",
        "  -- INSERT -- -- INSERT -- ⏵⏵ bypass permissions on",
        "  -- REPLACE -- ⏵⏵ bypass permissions on",
        "  -- VISUAL -- ⏵⏵ bypass permissions on",
        "  -- VISUAL LINE -- ⏵⏵ bypass permissions on",
        "  ⏵⏵ bypass permissions",
    ];
    none_read(each(at_rest(), &others, closed_by));
}

/// In INSERT only a spinner says that a turn runs. A screen with neither a spinner nor the end of a
/// turn is unknown, such as the wait for the next try after an error.
#[test]
fn anyclaude_insert_alone_proves_no_rest() {
    let retry = frames!["stock-claude": "insert-retry-80x24"];
    none_read(retry.iter().copied());
    for mode in ["⏵⏵ bypass permissions", "⏵⏵ bypass permissions on"] {
        let unended = UNENDED.iter();
        none_read(unended.map(|(name, frame)| (name, inserting(frame, mode))));
    }
}

/// The rows of a usage limit hold a restart and a refresh, also of a person with vim keys.
#[test]
fn anyclaude_the_limit_rows_are_read_in_insert() {
    let rows = "  ⚠ Usage limit reached · limit resets 12am\n    \
                Continuing automatically at 12am · Esc to cancel";
    for name in ["insert-done-status-80x24", "insert-done-plan-40x23"] {
        let screen = with(frame(INSERT_RESTS, name), Place::BelowBox, rows);
        let read = (
            claude_limit_footer_live(&screen, ToolKind::Claude),
            auto_continue_armed(&screen, ToolKind::Claude),
        );
        assert_eq!(read, (true, true), "{name}\n{screen}");
    }
}

#[test]
fn nidle_no_other_tool_reads_a_frame_of_claude() {
    let frames = [FINISHED, FIRST, TURNS, DRAFTS, QUESTIONS, CONSENTS, STOPPED];
    for (name, frame) in frames.concat() {
        for tool in [
            ToolKind::Codex,
            ToolKind::Gemini,
            ToolKind::Agy,
            ToolKind::Grok,
            ToolKind::Muse,
            ToolKind::OpenCode,
            ToolKind::Unknown,
        ] {
            let read = (
                classify(frame, tool),
                has_human_draft(frame, tool),
                dictation(frame, tool),
            );
            let nothing = (HarnessState::Unknown, false, Dictation::Unread);
            assert_eq!(read, nothing, "{name} as {tool:?}\n{frame}");
        }
    }
}

/// The question for the Bypass Permissions mode is named, and no key of ae follows.
#[track_caller]
fn named(name: &str, frame: &str) {
    for frame in [frame.to_owned(), padded(frame)] {
        let Some(prompt) = human_prompt_class(&frame, "claude") else {
            panic!("{name}: the question has no name\n{frame}");
        };
        let words = (
            prompt.question.as_str(),
            prompt.keys.as_str(),
            prompt.kind.label(),
            prompt.kind.action(),
        );
        let want = (
            "WARNING: Claude Code running in Bypass Permissions mode",
            "enter to confirm · esc to cancel",
            "Bypass Permissions consent",
            "attach to review and answer",
        );
        assert_eq!(words, want, "{name}\n{frame}");
        assert!(prompt.warnings.is_empty(), "{name}: {:?}", prompt.warnings);
        assert_eq!(prompt.differs, None, "{name}");
        assert!(prompt.trust.is_none(), "{name}: no key answers it");
        assert!(!prompt.dismiss, "{name}: no key closes it");
        let state = classify(&frame, ToolKind::Claude);
        let read = reading(Some(&frame), state, "claude");
        assert_eq!(read, Reading::Dialog, "{name}: a screen that ae knows");
    }
}

#[test]
fn nidle_the_consent_for_bypass_permissions_is_named_for_a_person() {
    for (name, frame) in CONSENTS {
        named(name, frame);
    }
    // The vendor may write its warning in other words.
    for name in ["consent-80x24", "consent-40x23"] {
        let frame = frame(CONSENTS, name);
        let other = frame.replace("dangerous", "risky");
        assert_ne!(other, frame, "SETUP: {name}");
        named(name, &other);
    }
}

/// `frame` with `from` replaced, which it holds.
fn changed(frame: &str, from: &str, to: &str) -> String {
    let changed = frame.replacen(from, to, 1);
    assert_ne!(changed, frame, "SETUP: {from:?}\n{frame}");
    changed
}

#[test]
fn nidle_only_the_live_consent_of_claude_is_named() {
    let composer = frame(FINISHED, "done-80x24");
    for name in ["consent-80x24", "consent-40x23"] {
        let frame = frame(CONSENTS, name);
        let Some(rule) = frame.lines().find(|row| row.starts_with('─')) else {
            panic!("SETUP: a rule: {frame}");
        };
        let quoted: Vec<String> = frame.lines().map(|row| format!("> {row}")).collect();
        let title = "WARNING: Claude Code running in";
        for (why, screen) in [
            ("above a live box", format!("{frame}\n{composer}")),
            ("later output", format!("{frame}\n⏺ Later output.\n")),
            ("quoted", quoted.join("\n")),
            ("no rule", changed(frame, rule, "")),
            ("a short rule", changed(frame, rule, "────────────")),
            ("another title", changed(frame, title, "Pick a mode")),
            (
                "another hint",
                changed(frame, "esc to cancel", "esc to close"),
            ),
            (
                "no hint",
                changed(frame, "enter to confirm · esc to cancel", ""),
            ),
            (
                "nothing selected",
                changed(frame, "❯ No, exit", "  No, exit"),
            ),
            (
                "both selected",
                changed(frame, "  Yes, I accept", "❯ Yes, I accept"),
            ),
            (
                "another option",
                changed(frame, "Yes, I accept", "Yes, always"),
            ),
            ("one option", changed(frame, "    Yes, I accept", "")),
            (
                "a third option",
                changed(frame, "Yes, I accept", "Yes, I accept\n    Ask me later"),
            ),
        ] {
            let read = human_prompt_class(&screen, "claude");
            assert_eq!(read, None, "{name}, {why}\n{screen}");
        }
        for bin in [
            "codex",
            "agy",
            "muse",
            "grok",
            "opencode",
            "claude-other",
            "",
        ] {
            assert_eq!(human_prompt_class(frame, bin), None, "{name} as {bin:?}");
        }
    }
    // The rest of the question above the banner, and an answer that quotes the whole question.
    for (name, frame) in [FIRST, FINISHED].concat() {
        assert_eq!(human_prompt_class(frame, "claude"), None, "{name}\n{frame}");
    }
}

/// A pane of 23 rows shows the question without its title. The hint alone is no question.
#[test]
fn nidle_the_hint_of_the_consent_alone_proves_nothing() {
    let screen = include_str!("../fixtures/claude-bypass-consent/consent-40x23-2.1.358.esc");
    let screen = printed(screen);
    assert!(screen.contains("❯ No, exit"), "SETUP: {screen}");
    assert!(!screen.contains("WARNING:"), "SETUP: {screen}");
    let hint = "output\n\n  enter to confirm · esc to cancel";
    for frame in [screen.as_str(), hint] {
        assert_eq!(human_prompt_class(frame, "claude"), None, "{frame}");
    }
    none_read([("a short pane", screen.as_str()), ("the hint", hint)]);
}
