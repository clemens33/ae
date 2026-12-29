//! FROZEN ACCEPTANCE (sidesplit): what ae reads in the main box of Codex beside an open side chat.
//!
//! From 100 columns on, `/side` opens a second conversation to the right of the main thread, behind
//! a divider. Every row of the pane then belongs to both. ae took the whole row for the main box, so
//! that box was never empty, and a seat with an open side chat got no message.
//!
//! The ruling: ae reads the main half alone, and only while the frame proves that the main box has
//! the focus and which cells are its own. The words and the rows of the side chat are never the
//! draft, the turn or a dialog of the main thread. Without that proof the box stays refused, and so
//! does a side chat with the focus. The gate, the proof before an Enter and the watchdog agree.
//!
//! The frames are recordings of codex-cli 0.180.0 (`tests/fixtures/sidesplit/README.md`). Codex draws
//! every dialog in the half that has the focus, also one that the other thread asks for. How a reader
//! finds the divider is left open.
//!
//! `deliver/ownenter_spec/sidesplit_spec.rs` sends real messages into these screens,
//! `src/l3_services/deliver/sidesplit_spec.rs` pins the strict proof of the watchdog's own notices,
//! and `reseat/shellmark_spec.rs` that a restart does not end an open side chat.
//!
//! RED on `05f459ae9`: `an_empty_*`, `a_turn_*`, `rows_*`, `a_draft_*`, `words_*`, `a_quoted_*`,
//! `a_table_*`, `letters_*` and `the_pointer_*`. The others are GREEN there. They hold the change back
//! from reading too much, and from taking the words of a pane without a side chat for one.

use ae::deliver::notice;
use ae::deliver::region::{self, Occupancy};
use ae::harness_state::{HarnessState, classify, has_human_draft};
use ae::tool::{InputModel, ToolKind};

macro_rules! frame {
    ($name:literal, $columns:literal) => {
        (
            concat!($name, " at ", $columns),
            include_str!(concat!(
                "../fixtures/sidesplit/codex-",
                $name,
                "-0.180.0-",
                $columns,
                "x30.esc"
            )),
        )
    };
}

/// A name for the failure, and the styled capture.
type Frame = (&'static str, &'static str);

const MAIN: Frame = frame!("main", "100");
const DRAFT: Frame = frame!("main-draft", "100");
const FOCUS: Frame = frame!("focus", "100");
/// The pane before `/side`.
const ALONE: Frame = frame!("alone", "100");

/// The main thread has the focus, its box is empty and no turn of it runs.
const EMPTY: [Frame; 12] = [
    MAIN,
    frame!("main", "120"),
    frame!("main", "200"),
    // Words of a person in the box of the side chat, on one row and on three.
    frame!("side-draft", "100"),
    frame!("side-draft-rows", "100"),
    frame!("side-draft-rows", "120"),
    frame!("side-draft-rows", "200"),
    // The paste of ae landed in the side chat, and the person went back to the main thread.
    frame!("side-own", "100"),
    // The message of ae is a turn of the main thread.
    frame!("own-sent", "100"),
    // Emoji and a table in both conversations. A terminal draws some emoji wider than others count.
    frame!("rich-main", "100"),
    frame!("rich-own-emoji-sent", "100"),
    // Codex hides the main thread below 100 columns, so here it is alone. This is read today.
    frame!("main", "80"),
];

/// The side chat has the focus. Below 100 columns it stands alone.
const FOCUSED: [Frame; 15] = [
    FOCUS,
    frame!("focus", "80"),
    frame!("focus", "120"),
    frame!("focus", "200"),
    frame!("focus-draft", "100"),
    frame!("focus-draft", "80"),
    // Words of a person, then the paste of ae in the main box. The person went on to the side chat.
    frame!("focus-main-draft", "100"),
    frame!("focus-own-plain", "100"),
    frame!("focus-own-plain", "120"),
    frame!("focus-own-plain", "200"),
    // The paste landed in the side chat.
    frame!("focus-side-own", "100"),
    frame!("focus-side-busy", "100"),
    // The main thread waits for an answer, and Codex shows that only once the focus is back.
    frame!("focus-dialog-of-main", "100"),
    frame!("focus-dialog", "100"),
    // `⌃c` in the side chat: Codex asks across both halves.
    frame!("focus-archive", "100"),
];

/// A question of either thread takes the place of the main box.
const DIALOGS: [Frame; 7] = [
    frame!("main-dialog", "80"),
    frame!("main-dialog", "100"),
    frame!("main-dialog", "120"),
    frame!("main-dialog", "200"),
    frame!("side-dialog", "100"),
    frame!("side-dialog", "120"),
    frame!("side-dialog", "200"),
];

const CODEX: InputModel = InputModel::StyleDelimited;
const HALF: &str = "half a thought";
/// What ae pastes for `send`, and the pointer it pastes for a long body.
const OWN: &str = include_str!("../fixtures/own-enter/plain.txt");
const POINTER: &str = "⟦ae:msg from tui⟧[-] LONG BODY 9100 B in your session dir: messages/send.tui.8f2c.txt — read it first ⟧-⟧";

/// What the gate reads: the verdict, the content cells and their rows.
fn gate(frame: &str) -> (Occupancy, usize, usize) {
    let read = region::read(frame, CODEX);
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

/// What the watchdog reads: the state, and whether it sees a draft.
fn watchdog(frame: &str) -> (HarnessState, bool) {
    let plain = printed(frame);
    let tool = ToolKind::Codex;
    (classify(&plain, tool), has_human_draft(&plain, tool))
}

/// The box is empty, and `state` is what the main thread does.
fn reads_empty(name: &str, frame: &str, state: HarnessState) {
    assert_eq!(gate(frame), (Occupancy::Idle, 0, 0), "{name}: {frame}");
    assert_eq!(watchdog(frame), (state, false), "{name}: {frame}");
}

/// The box holds `draft` and nothing else, on as many rows as it was drawn.
fn reads(name: &str, frame: &str, draft: &str, rows: usize) {
    let ink = |text: &str| text.split_whitespace().collect::<String>();
    let cells = ink(draft).chars().count();
    let whole = (Occupancy::Occupied, cells, rows);
    assert_eq!(gate(frame), whole, "{name}: {frame}");
    let content = region::content(frame, CODEX).unwrap_or_default();
    assert_eq!(ink(&content), ink(draft), "{name}: {frame}");
    assert!(region::holds_pasted(frame, CODEX, draft), "{name}: {frame}");
    let (state, drafted) = watchdog(frame);
    assert_ne!(state, HarnessState::Idle, "{name}: {frame}");
    assert!(drafted, "{name}: {frame}");
}

/// Neither reader takes the main box for a free one, and nobody finds the paste of ae in it.
fn refused(name: &str, frame: &str) {
    assert_ne!(gate(frame).0, Occupancy::Idle, "{name}: {frame}");
    assert_ne!(watchdog(frame).0, HarnessState::Idle, "{name}: {frame}");
    for own in [POINTER, OWN] {
        assert!(!notice::prove(CODEX, frame, own), "{name}: {frame}");
    }
}

/// `frame` with `words` written into the side chat, from the row `first` on.
fn beside(frame: &str, first: usize, words: &[&str]) -> String {
    let mut rows: Vec<String> = frame.split('\n').map(str::to_owned).collect();
    for (row, words) in rows[first..].iter_mut().zip(words) {
        let Some((main, _)) = row.rsplit_once('│') else {
            panic!("SETUP: a divider: {row:?}");
        };
        *row = format!("{main}│\u{1b}[0m{words}");
    }
    rows.join("\n")
}

/// `frame` with `words` on every row of the side chat over its first prompt.
pub(crate) fn filled(frame: &str, words: &str) -> String {
    let plain = printed(frame);
    let prompt = plain.lines().skip(2).position(|row| {
        row.rsplit_once('│')
            .is_some_and(|(_, side)| side.starts_with('›'))
    });
    let Some(prompt) = prompt else {
        panic!("SETUP: a prompt of the side chat: {frame}");
    };
    beside(frame, 1, &vec![words; prompt + 1])
}

/// The row of `frame` that holds its prompt, and those of the two rules around the box.
fn fence(frame: &str) -> (usize, usize, usize) {
    let plain = printed(frame);
    let rows: Vec<&str> = plain.lines().collect();
    let rule = |row: &&str| row.starts_with('─');
    let (Some(upper), Some(lower)) = (rows.iter().position(rule), rows.iter().rposition(rule))
    else {
        panic!("SETUP: two rules: {frame}");
    };
    assert!(upper < lower, "SETUP: a box between two rules: {frame}");
    (upper, upper + 1, lower)
}

/// `frame` with the row `at` changed.
fn with_row(frame: &str, at: usize, change: impl Fn(&str) -> String) -> String {
    let mut rows: Vec<String> = frame.split('\n').map(str::to_owned).collect();
    let changed = change(&rows[at]);
    assert_ne!(changed, rows[at], "SETUP: the row {at} changes: {frame}");
    rows[at] = changed;
    rows.join("\n")
}

#[test]
fn an_empty_main_box_beside_a_side_chat_reads_empty() {
    for (name, frame) in EMPTY {
        reads_empty(name, frame, HarnessState::Idle);
    }
}

#[test]
fn a_turn_of_the_side_chat_is_no_turn_of_the_main_thread() {
    for (name, frame) in [
        frame!("side-busy", "100"),
        frame!("side-busy", "120"),
        frame!("side-busy", "200"),
    ] {
        reads_empty(name, frame, HarnessState::Idle);
    }
    for (name, frame) in [
        frame!("main-busy", "100"),
        frame!("main-busy", "120"),
        frame!("main-busy", "200"),
    ] {
        reads_empty(name, frame, HarnessState::Busy);
    }
}

/// The watchdog also captures up to 40 rows of scrollback. The shell wrote them before Codex took the
/// pane, so no divider stands in them.
#[test]
fn rows_of_the_shell_above_the_screen_change_nothing_for_the_watchdog() {
    let shell = "~/work $ ls\nnotes.txt │ a row with a bar\n\n~/work $ codex\n";
    for ((name, frame), state, draft) in [
        (MAIN, HarnessState::Idle, false),
        (frame!("side-draft-rows", "200"), HarnessState::Idle, false),
        (frame!("side-busy", "120"), HarnessState::Idle, false),
        (frame!("main-busy", "100"), HarnessState::Busy, false),
        (DRAFT, HarnessState::Unknown, true),
        (FOCUS, HarnessState::Unknown, false),
    ] {
        let capture = format!("{shell}{}", printed(frame));
        let read = classify(&capture, ToolKind::Codex);
        let drafted = has_human_draft(&capture, ToolKind::Codex);
        assert_eq!((read, drafted), (state, draft), "{name}: {capture}");
    }
}

#[test]
fn a_draft_in_the_main_box_is_read_whole_and_without_the_side_chat() {
    let wrapped = include_str!("../fixtures/own-enter/wrapped.txt");
    let table = include_str!("../fixtures/own-enter/table.txt");
    for ((name, frame), draft, rows) in [
        (DRAFT, HALF, 1),
        (frame!("main-draft", "80"), HALF, 1),
        (frame!("main-draft", "120"), HALF, 1),
        (frame!("main-draft", "200"), HALF, 1),
        // The side chat holds words too.
        (frame!("side-draft-own", "100"), OWN, 2),
        (frame!("own-plain", "120"), OWN, 2),
        (frame!("own-wrapped", "100"), wrapped, 7),
        (frame!("own-wrapped", "200"), wrapped, 4),
        (frame!("own-table", "100"), table, 3),
        (frame!("own-note", "100"), POINTER, 2),
    ] {
        reads(name, frame, draft, rows);
    }
    let (name, chip) = frame!("own-long", "100");
    assert!(region::staged_paste(chip, CODEX), "{name}: {chip}");
    // The first rows of a tall draft are out of sight, so the box is taken and proves no whole text.
    let (name, tall) = frame!("own-rows", "100");
    assert_eq!(gate(tall), (Occupancy::Occupied, 378, 18), "{name}: {tall}");
}

#[test]
fn a_side_chat_with_the_focus_stays_refused() {
    for (name, frame) in FOCUSED {
        refused(name, frame);
    }
}

#[test]
fn a_dialog_in_either_half_is_no_free_box() {
    for (name, frame) in DIALOGS {
        refused(name, frame);
    }
}

#[test]
fn words_of_the_side_chat_are_never_a_dialog_a_turn_or_a_draft_of_the_main_thread() {
    let (_, prompt, _) = fence(MAIN.1);
    let quotes: [&[&str]; 4] = [
        &[
            "  Would you like to run the",
            "  following command?",
            "",
            "› 1. Yes, proceed (y)",
            "  2. No (esc)",
            "",
            "  Press enter to confirm or esc to",
            "  cancel",
        ],
        &["• Working (5s • esc to interrupt)", "", "› half a thought"],
        &["│ a │ b │", "├───┼───┤", "│ c │ d │", "───────────", "› x"],
        &["› Ask Codex to do anything", "───────────", "❯", "› "],
    ];
    for words in quotes {
        // Far above the box, and down to the row over its upper rule.
        for first in [2, prompt - 1 - words.len()] {
            let frame = beside(MAIN.1, first, words);
            reads_empty("beside an empty box", &frame, HarnessState::Idle);
            reads("beside a draft", &beside(DRAFT.1, first, words), HALF, 1);
        }
    }
}

#[test]
fn a_divider_or_a_rule_that_does_not_fit_proves_no_main_box() {
    let (upper, prompt, lower) = fence(MAIN.1);
    let blank = |row: &str| row.replace('│', " ");
    let short = |row: &str| row.replacen("──\u{1b}", "  \u{1b}", 1);
    for (what, frame) in [
        (
            "no divider beside the prompt",
            with_row(MAIN.1, prompt, blank),
        ),
        ("no divider beside a rule", with_row(MAIN.1, lower, blank)),
        ("a shorter upper rule", with_row(MAIN.1, upper, short)),
        ("a shorter lower rule", with_row(MAIN.1, lower, short)),
        (
            "a divider one cell to the left",
            with_row(MAIN.1, prompt, |row| {
                row.replacen(" \u{1b}[2m│", "\u{1b}[2m│ ", 1)
            }),
        ),
        (
            "no upper rule",
            with_row(MAIN.1, upper, |row| row.replace('─', " ")),
        ),
        (
            "no lower rule",
            with_row(MAIN.1, lower, |row| row.replace('─', " ")),
        ),
    ] {
        refused(what, &frame);
    }
    // The box is drawn, and its prompt is that of a half without the focus. Only the gate sees a style.
    let frame = with_row(MAIN.1, prompt, |row| row.replacen("1m›", "1;2m›", 1));
    assert_ne!(gate(&frame).0, Occupancy::Idle, "a dim prompt: {frame}");
}

#[test]
fn a_half_drawn_change_of_the_focus_is_refused() {
    let (upper, _, lower) = fence(MAIN.1);
    let rows = |(_, frame): Frame| frame.split('\n').collect::<Vec<_>>();
    let (main, side) = (rows(MAIN), rows(FOCUS));
    assert_eq!(main.len(), side.len(), "SETUP: the same pane");
    // Codex draws from the top. The box is whole once its lower rule is drawn, and its upper rule is
    // the first row that goes.
    for drawn in 0..=lower {
        let frame = [&main[..drawn], &side[drawn..]].concat().join("\n");
        refused(&format!("back to the main thread, {drawn} rows"), &frame);
    }
    for drawn in upper + 1..=main.len() {
        let frame = [&side[..drawn], &main[drawn..]].concat().join("\n");
        refused(&format!("on to the side chat, {drawn} rows"), &frame);
    }
}

#[test]
fn a_pane_without_a_side_chat_keeps_every_cell_of_a_draft_that_quotes_one() {
    let (name, frame) = ALONE;
    reads_empty(name, frame, HarnessState::Idle);
    let (_, prompt, _) = fence(frame);
    let quote = "───────│\n› Ask Codex │›\n───────│\n  a status │  another";
    let frame = with_row(frame, prompt, |row| {
        let (before, _) = row.split_once('›').unwrap_or_default();
        format!("{before}›\u{1b}[0m {}", quote.replace('\n', "\n  "))
    });
    reads("a quoted split", &frame, quote, 4);
}

/// Rows that a person or an agent can write, and that look like the tab bar over a side chat or like a
/// rule beside its divider.
const LIKE_A_SPLIT: [&str; 4] = [
    "  │ Side chat  ×                 +  ›",
    "  a │ b × c +  ›",
    "────────│────────",
    "────────────────│───────────  +  ›",
];

#[test]
fn a_transcript_that_quotes_a_split_opens_no_side_chat() {
    let (name, frame) = frame!("quote-clear", "100");
    let (upper, _, _) = fence(frame);
    for quote in LIKE_A_SPLIT {
        // As the last row of an answer, and far above the box.
        for at in [upper - 1, upper - 3, 12] {
            let frame = with_row(frame, at, |_| format!("\u{1b}[0m{quote}"));
            reads_empty(&format!("{name}: {quote}"), &frame, HarnessState::Idle);
        }
    }
    // A message of ae with such rows, in the box and then as a turn.
    let quote = include_str!("../fixtures/sidesplit/quote.txt");
    let (name, frame) = frame!("quote-own", "100");
    reads(name, frame, quote, 5);
    let (name, frame) = frame!("quote-sent", "100");
    reads_empty(name, frame, HarnessState::Idle);
}

/// The scrollback that the watchdog captures can hold such rows too, and an older screen of Codex.
#[test]
fn a_scrollback_that_quotes_a_split_opens_no_side_chat() {
    let older = printed(MAIN.1);
    for above in LIKE_A_SPLIT.into_iter().chain([older.as_str()]) {
        for (name, frame) in [ALONE, frame!("quote-sent", "100"), frame!("main", "80")] {
            let capture = format!("{above}\n{}", printed(frame));
            let read = classify(&capture, ToolKind::Codex);
            assert_eq!(read, HarnessState::Idle, "{name}: {capture}");
        }
    }
}

#[test]
fn a_quoted_tab_bar_hides_no_main_box_beside_a_side_chat() {
    for ((name, frame), state) in [
        (MAIN, HarnessState::Idle),
        (frame!("side-busy", "120"), HarnessState::Idle),
        (frame!("main-busy", "200"), HarnessState::Busy),
    ] {
        let (upper, _, _) = fence(frame);
        let plain = printed(frame);
        // The first blank row of the main thread under its first turn.
        let blank = plain.lines().enumerate().skip(upper / 2).find(|(_, row)| {
            row.split_once('│')
                .is_some_and(|(main, _)| main.trim().is_empty())
        });
        let Some((at, _)) = blank else {
            panic!("SETUP: a blank row of the main thread: {frame}");
        };
        for quote in LIKE_A_SPLIT {
            let cells = " ".repeat(quote.chars().count());
            let main = with_row(frame, at, |row| row.replacen(&cells, quote, 1));
            reads_empty(&format!("{name}: main, {quote}"), &main, state);
            let side = beside(frame, at, &[quote]);
            reads_empty(&format!("{name}: side, {quote}"), &side, state);
            let capture = format!("{quote}\n{plain}");
            let read = classify(&capture, ToolKind::Codex);
            assert_eq!(read, state, "{name}: above, {capture}");
        }
    }
}

/// A table or a directory tree of the side chat has bars of its own. They stand close behind the divider,
/// beside bullets, brackets and emoji of the main thread.
#[test]
fn a_table_in_the_side_chat_hides_no_main_box() {
    for words in ["  │ a │ b │", "  │   ├── src"] {
        for ((name, frame), state) in [
            (MAIN, HarnessState::Idle),
            (frame!("own-sent", "100"), HarnessState::Idle),
            (frame!("own-sent", "200"), HarnessState::Idle),
            (frame!("rich-main", "100"), HarnessState::Idle),
            (frame!("main-busy", "120"), HarnessState::Busy),
        ] {
            reads_empty(name, &filled(frame, words), state);
        }
    }
}

/// A terminal draws a flag and the letters of Hindi in fewer cells than a count of their characters
/// says. The rows of these messages stand in the transcript of the main thread.
#[test]
fn letters_of_another_width_hide_no_main_box_beside_a_side_chat() {
    for (name, frame) in [
        frame!("own-flags-sent", "100"),
        frame!("own-hindi-sent", "100"),
    ] {
        reads_empty(name, frame, HarnessState::Idle);
    }
}

/// Hindi counts more cells than the terminal draws. On such a row a bar of the side chat is as good a
/// divider as the real one. The rows of the box still show which cells are its own.
const TABLES: [&str; 2] = ["  │ a │ b │", "  │   ├── src"];

/// `frame` with the main half of its row `at` taken from the recorded turn in Hindi.
fn with_hindi(frame: &str, at: usize) -> String {
    let (_, turn) = frame!("own-hindi-sent", "100");
    let row = turn.split('\n').find(|row| row.contains('ह'));
    let Some((main, _)) = row.and_then(|row| row.rsplit_once('│')) else {
        panic!("SETUP: a row of Hindi beside the divider: {turn}");
    };
    with_row(frame, at, |row| {
        let side = row.rsplit_once('│').map_or("", |(_, side)| side);
        format!("{main}│{side}")
    })
}

#[test]
fn a_table_beside_a_wide_count_in_the_transcript_hides_no_main_box() {
    for words in TABLES {
        for (name, frame) in [
            frame!("own-hindi-sent", "100"),
            frame!("own-flags-sent", "100"),
        ] {
            reads_empty(name, &filled(frame, words), HarnessState::Idle);
        }
    }
}

#[test]
fn a_turn_beside_hindi_and_a_table_is_still_read() {
    let (name, frame) = frame!("main-busy", "100");
    let turn = with_hindi(frame, 17);
    reads_empty(name, &turn, HarnessState::Busy);
    for words in TABLES {
        reads_empty(name, &beside(&turn, 17, &[words]), HarnessState::Busy);
    }
}

#[test]
fn hindi_and_a_table_free_no_box_while_the_side_chat_has_the_focus() {
    let (name, frame) = FOCUS;
    for words in TABLES {
        refused(name, &beside(&with_hindi(frame, 17), 17, &[words]));
    }
}

/// Here both bars stand in a row of the box, and the row alone cannot say which of them is the divider.
/// To take the first is to lose the end of the draft, and to press Enter on more than was pasted.
#[test]
fn a_hindi_draft_with_two_possible_dividers_is_refused() {
    let (name, frame) = frame!("own-hindi", "100");
    let payload = include_str!("../fixtures/own-enter/hindi.txt");
    let at = frame.split('\n').position(|row| row.contains('ह'));
    let Some(at) = at else {
        panic!("SETUP: a row of Hindi in the box: {frame}");
    };
    // A side draft of two rows puts its prompt one row higher, beside a row with one bar. That row
    // proves the side chat, so only the two bars under it can refuse the box.
    let higher = beside(frame, at - 1, &["› a draft of", "  two rows"]);
    for (name, frame) in [(name, frame), ("a side draft of two rows", &higher)] {
        assert!(
            region::holds_pasted(frame, CODEX, payload),
            "{name}: {frame}"
        );
        // Four blank cells at the end of the draft become text that looks like the side prompt.
        let longer = with_row(frame, at, |row| {
            row.replacen("    \u{1b}[2m│", "│› x\u{1b}[2m│", 1)
        });
        assert!(
            printed(&longer).contains("│› x│"),
            "SETUP: the text ends the draft at the divider: {longer}"
        );
        // To pick either bar reads an occupied box, so only this verdict says that none was picked.
        assert_eq!(
            gate(&longer),
            (Occupancy::Unreadable, 0, 0),
            "{name}: {longer}"
        );
        refused(name, &longer);
        assert!(
            !region::holds_pasted(&longer, CODEX, payload),
            "{name}: {longer}"
        );
    }
}

#[test]
fn the_pointer_to_a_long_message_is_proven_beside_a_side_chat() {
    for (name, frame) in [
        frame!("own-note", "80"),
        frame!("own-note", "100"),
        frame!("own-note", "120"),
        frame!("own-note", "200"),
    ] {
        assert!(notice::prove(CODEX, frame, POINTER), "{name}: {frame}");
        let other = POINTER.replace("9100", "9101");
        assert!(!notice::prove(CODEX, frame, &other), "{name}: {frame}");
    }
}

#[test]
fn a_pointer_in_a_box_without_the_focus_proves_nothing() {
    for (name, frame) in [
        frame!("focus-own-note", "80"),
        frame!("focus-own-note", "100"),
        frame!("focus-own-note", "120"),
        frame!("focus-own-note", "200"),
    ] {
        refused(name, frame);
    }
}
