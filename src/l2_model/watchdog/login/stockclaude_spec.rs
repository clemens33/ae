//! FROZEN ACCEPTANCE (stockclaude), the expired login: install byte-identically as
//! `src/l2_model/watchdog/login/stockclaude_spec.rs`, with `#[cfg(test)] mod stockclaude_spec;` in
//! `src/l2_model/watchdog/login.rs`.
//!
//! When the login of a Claude seat expires, ae tells the person and stops its own moves of the seat
//! until a later turn worked. It found the row only without a status line or above that of one
//! person, and only in the three modes that start with `⏵`.
//!
//! The expired login of Claude Code 2.1.358 is INFERRED. Nobody has seen it. Its look here is that
//! of the 401 error of the same release, whose two real screens are the controls
//! (`tests/fixtures/login-expiry/README.md`).

use super::{Newest, candidate, confirmed, transcript};
use crate::sgr;

macro_rules! screen {
    ($name:literal) => {
        include_str!(concat!(
            "../../../../tests/fixtures/login-expiry/claude-",
            $name,
            ".esc"
        ))
    };
}

/// The look that ae knows, and the new one in a wide and in a narrow pane.
const OLD: &str = screen!("login-expired-hint-reconstructed");
const WIDE: &str = screen!("login-expired-status-80x24-2.1.358-reconstructed");
const NARROW: &str = screen!("login-expired-narrow-40x23-2.1.358-reconstructed");

/// The same three rows without their colours.
const ROWS: [&str; 3] = [
    "⏺ Login reached its time limit · Please run /login",
    "∷ Login reached its time limit · Please run /login",
    "∷ Login reached its time limit ·\n  Please run /login",
];

/// The second row of the sentence in `NARROW`.
const SECOND: &str = "  \x1b[3m\x1b[38;5;211mPlease run /login\x1b[0m";
/// The grey hint in the box of `WIDE` and `NARROW`.
const HINT: &str = "\x1b[7mO\x1b[0;2mnce fixed, send a message\x1b[0m";
const EMPTY: &str = "\x1b[7m \x1b[0m";

const DONE: &str = "✻ Baked for 3s · done 5:46 AM";
const BYPASS: &str = "  ⏵⏵ bypass permissions on\n";

/// What persons show between the box and the mode row.
const STATUS: [&str; 5] = [
    "",
    "  🧠 Opus 5.6 (xhigh)  📁 ae  🌿 main  ctx 41%\n",
    "  my line one\n  my line two\n",
    "❯ my prompt glyph\n",
    "  ⏵⏵ my arrows · 3 files\n",
];

const MODES: [&str; 6] = [
    "⏵⏵ bypass permissions on",
    "⏵⏵ accept edits on",
    "⏵⏵ auto mode on",
    "⏵⏵ don't ask on",
    "⏸ manual mode on",
    "⏸ plan mode on",
];

/// Each status line above each mode row, without and with the sign of the vim keys. At 40 columns
/// Claude cuts the first mode behind that sign.
fn footers() -> Vec<String> {
    let mut modes = vec!["-- INSERT -- ⏵⏵ bypass permissions".to_owned()];
    for mode in MODES {
        modes.push(mode.to_owned());
        modes.push(format!("-- INSERT -- {mode}"));
    }
    STATUS
        .iter()
        .flat_map(|status| modes.iter().map(move |mode| format!("{status}  {mode}\n")))
        .collect()
}

/// `text` with `to` in the one place of `from`.
#[track_caller]
fn swapped(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "SETUP: one {from:?}: {text}");
    text.replacen(from, to, 1)
}

/// `screen` with `below` under its box.
fn under(screen: &str, below: &str) -> String {
    let Some((above, last)) = screen.rsplit_once('─') else {
        panic!("SETUP: a box: {screen}");
    };
    let colours = last.lines().next().unwrap_or_default();
    format!("{above}─{colours}\x1b[0m\n{below}")
}

/// `screen` with `notice` where Claude shows its own notices: right above the box, two columns
/// before the edge.
fn noticed(screen: &str, notice: &str) -> String {
    let width = screen.matches('─').count() / 2;
    let rule = "─".repeat(width);
    let Some((above, box_rows)) = screen.split_once(&rule) else {
        panic!("SETUP: a box of {width} columns: {screen}");
    };
    let Some((above, colours)) = above.rsplit_once("\n\n") else {
        panic!("SETUP: a free row above the box: {screen}");
    };
    let end = width - 2;
    format!("{above}\n{notice:>end$}\n{colours}{rule}{box_rows}")
}

/// A plain screen of 80 columns: `above` the box, `typed` in it and `below` it.
fn plain(above: &str, typed: &str, below: &str) -> String {
    let rule = "─".repeat(80);
    format!("{above}\n\n{rule}\n❯\u{a0}{typed}\n{rule}\n{below}")
}

/// What the two readers of the row say: the plain one, and the one that also reads the colours.
fn seen(screen: &str) -> (bool, bool) {
    let text = sgr::plain_text(screen);
    (candidate(&text, "claude"), confirmed(screen, "claude"))
}

/// Whether `screen` shows that a later turn worked.
fn answered(screen: &str) -> bool {
    transcript(screen, "claude").is_some_and(|read| read.answered())
}

#[test]
fn anyclaude_an_expired_login_is_found_below_any_status_line() {
    for look in [OLD, WIDE, NARROW] {
        for below in footers() {
            let screen = under(look, &below);
            assert_eq!(seen(&screen), (true, true), "{screen}");
        }
    }
}

/// INFERRED, as the head of this file says: the sign, the hint and the wrap.
#[test]
fn anyclaude_the_expired_login_of_claude_2_1_358_is_found() {
    for look in [WIDE, NARROW] {
        assert_eq!(seen(look), (true, true), "{look}");
        let empty = swapped(look, HINT, EMPTY);
        assert_eq!(seen(&empty), (true, true), "{empty}");
    }
    // The same sentence in a pane of 54 columns, which has room for two words more.
    let wider = swapped(NARROW, "limit ·", "limit · Please run");
    let wider = swapped(&wider, SECOND, &SECOND.replace("Please run ", ""));
    let wider = wider.replace(&"─".repeat(40), &"─".repeat(54));
    assert_eq!(seen(&wider), (true, true), "{wider}");
    for row in ROWS {
        let far = plain(&format!("{row}{}", "\n".repeat(79)), "", BYPASS);
        assert!(candidate(&far, "claude"), "80 blank rows: {far}");
    }
}

/// Claude breaks a row between two words and starts the next one with exactly two blanks. A row that
/// starts in the first column was broken by the terminal.
#[test]
fn anyclaude_a_wrapped_login_counts_only_whole() {
    for (why, second) in [
        ("the first row alone", String::new()),
        ("another end", SECOND.replace("/login", "/logout")),
        ("more words", SECOND.replace("/login", "/login again")),
        ("a third row", format!("{SECOND}\n  or wait")),
        ("a gap", format!("\n{SECOND}")),
        ("the terminal", SECOND.replacen("  ", "", 1)),
        ("one blank", SECOND.replacen("  ", " ", 1)),
        ("three blanks", SECOND.replacen("  ", "   ", 1)),
        ("a tool", SECOND.replacen("  ", "  ⎿  ", 1)),
    ] {
        let screen = swapped(NARROW, SECOND, &second);
        assert_eq!(seen(&screen), (false, false), "{why}: {screen}");
    }
    let start = swapped(
        NARROW,
        "Login reached its time limit ·",
        "Your token ended ·",
    );
    assert_eq!(seen(&start), (false, false), "another start: {start}");
}

/// Plain text shows neither who drew a row nor who typed the words in the box. The colours do.
#[test]
fn anyclaude_the_colours_prove_the_new_look() {
    let typed = "Once fixed, send a message";
    for (why, from, to) in [
        ("a typed hint", HINT, typed),
        (
            "another colour",
            SECOND,
            "  \x1b[38;5;231mPlease run /login",
        ),
        ("no colour", SECOND, "  Please run /login"),
        (
            "two colours",
            SECOND,
            "  \x1b[38;5;211mPlease run \x1b[38;5;231m/login\x1b[0m",
        ),
    ] {
        let screen = swapped(NARROW, from, to);
        assert_eq!(seen(&screen), (true, false), "{why}: {screen}");
    }
}

/// Claude shows its effort, a counter or an update there. None of them is newer output.
#[test]
fn anyclaude_a_notice_at_the_box_hides_no_expired_login() {
    let notices = [
        "◐ medium · /effort",
        "✔ Update installed · Restart to update",
        "9% until auto-compact",
    ];
    for notice in notices {
        for look in [OLD, WIDE, NARROW] {
            let screen = noticed(look, notice);
            assert_eq!(seen(&screen), (true, true), "{screen}");
        }
        for row in ROWS {
            let turn = format!("{row}\n\n❯ go on\n\n⏺ It works again.\n\n{DONE}\n");
            let screen = noticed(&plain(&turn, "", BYPASS), notice);
            assert!(answered(&screen), "{screen}");
        }
    }
    let foreign = noticed(NARROW, "Unrecognized vendor state");
    assert_eq!(seen(&foreign), (false, false), "{foreign}");
}

/// The person logged in and sent a message, and its turn ended.
#[test]
fn anyclaude_a_later_answer_ends_the_episode_below_any_status_line() {
    for row in ROWS {
        for below in footers() {
            let turn = format!("{row}\n\n❯ go on\n\n⏺ It works again.\n\n{DONE}");
            let screen = plain(&turn, "", &below);
            assert!(answered(&screen), "{screen}");
        }
    }
    // In a small pane the row can leave the screen during that turn. Then ae follows the turn.
    for below in footers() {
        let screen = plain("❯ go on\n\n✻ Ionizing… (2s · ↓ 4 tokens)", "", &below);
        let read = transcript(&screen, "claude").map(|read| read.newest);
        assert_eq!(read, Some(Newest::Spinner), "{screen}");
    }
}

/// A message, a new error or a draft is no answer.
#[test]
fn anyclaude_nothing_else_ends_the_episode() {
    let [old, new, wrapped] = ROWS;
    for row in ROWS {
        for (why, rows, typed) in [
            ("no answer yet", "❯ go on".to_owned(), ""),
            ("a second error", format!("❯ go on\n\n{old}\n\n{DONE}"), ""),
            ("a second error", format!("❯ go on\n\n{new}\n\n{DONE}"), ""),
            (
                "a second error",
                format!("❯ go on\n\n{wrapped}\n\n{DONE}"),
                "",
            ),
            ("a draft", format!("❯ go on\n\n{DONE}"), "one more thing"),
            (
                "the hint, which could be typed",
                format!("❯ go on\n\n{DONE}"),
                "Once fixed, send a message",
            ),
        ] {
            for below in footers() {
                let screen = plain(&format!("{row}\n\n{rows}"), typed, &below);
                assert!(!answered(&screen), "{why}: {screen}");
            }
        }
    }
}

/// A person left the first row of the box empty and typed a rule below it. Such text has no end at
/// that rule: the box ends at its own one, which starts in the first column.
#[test]
fn anyclaude_a_rule_in_a_draft_does_not_end_the_box() {
    let draft = format!("\n  {}\n  and more", "─".repeat(20));
    for row in ROWS {
        for typed in [draft.as_str(), draft.trim_end_matches("\n  and more")] {
            let screen = plain(row, typed, BYPASS);
            assert_eq!(seen(&screen), (false, false), "{screen}");
            let turn = format!("{row}\n\n❯ go on\n\n{DONE}");
            let screen = plain(&turn, typed, BYPASS);
            assert!(!answered(&screen), "{screen}");
        }
    }
    for look in [WIDE, NARROW] {
        let screen = swapped(look, HINT, &draft);
        assert_eq!(seen(&screen), (false, false), "{screen}");
    }
}

/// CONTROL: the error for a token that is wrong has the same sign, colour, hint and wrap.
#[test]
fn anyclaude_the_401_error_of_claude_2_1_358_is_no_expired_login() {
    for screen in [
        screen!("401-status-80x24-2.1.358"),
        screen!("401-narrow-40x23-2.1.358"),
    ] {
        assert_eq!(seen(screen), (false, false), "{screen}");
        assert!(!answered(&sgr::plain_text(screen)), "{screen}");
    }
}

/// CONTROL: the words count only as the newest row of Claude over an open box.
#[test]
fn anyclaude_the_words_elsewhere_are_no_expired_login() {
    let [_, new, wrapped] = ROWS;
    for row in [new, wrapped] {
        let gap = "\n".repeat(80);
        for (why, above, typed, below) in [
            ("a message", format!("❯ {row}"), "", BYPASS),
            (
                "an answer",
                format!("⏺ It says:\n\n  {}", row.replace('\n', "\n  ")),
                "",
                BYPASS,
            ),
            ("a later message", format!("{row}\n\n❯ go on"), "", BYPASS),
            ("a later answer", format!("{row}\n\n⏺ Done."), "", BYPASS),
            ("a later turn", format!("{row}\n\n✻ Ionizing…"), "", BYPASS),
            ("a draft", row.to_owned(), "one more thing", BYPASS),
            ("81 blank rows", format!("{row}{gap}"), "", BYPASS),
            ("no mode row", row.to_owned(), "", "  my line one\n"),
            (
                "a row below the mode row",
                row.to_owned(),
                "",
                "  ⏵⏵ bypass permissions on\n  my line one\n",
            ),
            (
                "a selection",
                row.to_owned(),
                "",
                "  -- VISUAL -- ⏵⏵ bypass permissions on\n",
            ),
        ] {
            let screen = plain(&above, typed, below);
            assert!(!candidate(&screen, "claude"), "{why}: {screen}");
        }
        let quoted = plain("⏺ Done.", row, &format!("  {row}\n{BYPASS}"));
        assert!(
            !candidate(&quoted, "claude"),
            "typed, or a status line: {quoted}"
        );
    }
}

/// CONTROL: a turn that starts can leave the old rows on the screen for a moment. The mode row then
/// offers to interrupt it, and beside a notice at the box such a screen has never counted.
#[test]
fn anyclaude_a_running_turn_neither_opens_nor_ends_an_episode() {
    for mode in MODES {
        let below = format!("  {mode} · esc to interrupt\n");
        for row in ROWS {
            let screen = noticed(
                &plain(&format!("{row}\n"), "", &below),
                "9% until auto-compact",
            );
            assert!(!candidate(&screen, "claude"), "{screen}");
            let turn = format!("{row}\n\n❯ go on\n\n{DONE}\n");
            let screen = noticed(&plain(&turn, "", &below), "9% until auto-compact");
            assert!(!answered(&screen), "{screen}");
        }
    }
}
