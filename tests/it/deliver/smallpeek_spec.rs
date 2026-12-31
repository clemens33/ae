//! Acceptance of two parts of the slice smalls152: `peek NAME N` counts lines with a text, and a
//! message says that a question of Claude Code keeps it out.
//!
//! ORACLE: the contract of the slice, and the rows that the test itself puts on the screen of a real
//! pane. Without a number, real `tmux capture-pane` is the reference.

use super::Rig;

/// A pane of 40 rows shows this and leaves the rest blank. The last row holds blanks only, and the
/// code behind them keeps the fake client from dropping it.
const SHORT: &str = "first\n\nsecond\nthird\n        \u{1b}[m";

/// Two real questions of Claude Code 2.1.354 before a command, each with a selected answer.
const PERMISSIONS: [&str; 2] = [
    include_str!("../../fixtures/dialoganswer-false-stuck/permission.txt"),
    include_str!("../../fixtures/dialoganswer-false-stuck/permission-bgshell.txt"),
];

/// What `peek` prints, with an optional number of lines.
#[track_caller]
fn peek(rig: &Rig, count: Option<&str>) -> String {
    let words: Vec<&str> = ["tui"].into_iter().chain(count).collect();
    let (code, out, err) = rig.run_said(ae::cli::PEEK, &words, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "peek {count:?}");
    out
}

/// RED on 9fbbc56e4: 40 rows for each number, and all but four of them blank.
///
/// Kills: blank rows below the text that count or are printed, a lost blank row between two texts,
/// and a row of blanks that counts as a text.
#[test]
fn smalls_a_number_counts_from_the_last_text_of_a_mostly_empty_screen() {
    let rig = Rig::with_frame("sm-short", "claude", SHORT);
    for (count, expected) in [
        ("1", "third\n"),
        ("2", "second\nthird\n"),
        ("3", "\nsecond\nthird\n"),
        ("4", "first\n\nsecond\nthird\n"),
        ("12", "first\n\nsecond\nthird\n"),
    ] {
        assert_eq!(peek(&rig, Some(count)), expected, "peek tui {count}");
    }
}

/// RED on 9fbbc56e4: the whole screen follows, however small the number is.
///
/// Kills: a number that reaches only the history or only the screen.
#[test]
fn smalls_a_number_reaches_from_the_screen_into_the_history() {
    let rows: Vec<String> = (1..=70).map(|row| format!("row {row}")).collect();
    let rig = Rig::with_frame("sm-long", "claude", &rows.join("\n"));
    for count in [3, 50] {
        let expected = format!("{}\n", rows[rows.len() - count..].join("\n"));
        assert_eq!(peek(&rig, Some(&count.to_string())), expected, "{count}");
    }
}

/// Control, GREEN on 9fbbc56e4: without a number nothing changes, and blank rows stay.
///
/// Kills: a cut that also meets the plain `peek`.
#[test]
fn smalls_without_a_number_peek_prints_what_tmux_captures() {
    let rig = Rig::with_frame("sm-plain", "claude", SHORT);
    let pane = rig.pane.as_str();
    let capture = [
        "capture-pane",
        "-p",
        "-J",
        "-S",
        "-80",
        "-E",
        "-",
        "-t",
        pane,
    ];
    let (read, expected) = rig.tmux(&capture);
    assert!(read && expected.ends_with("\n\n\n"), "SETUP: {expected:?}");
    assert_eq!(peek(&rig, None), expected);
}

/// On 30 December 2026 three messages to a new worker were refused with `composer occupied: 61
/// content cells on 3 rows`. Its box was empty: Claude Code asked about a command for 116 seconds.
///
/// RED on 9fbbc56e4: `target stayed busy (composer occupied: 91 content cells on 3 rows)`.
///
/// Kills: answers of a question that are counted as a draft, so that the sender waits for a person
/// who types nothing.
#[test]
fn smalls_a_message_names_the_question_that_keeps_it_out() {
    for (at, frame) in PERMISSIONS.into_iter().enumerate() {
        let rig = Rig::with_frame(&format!("sm-ask-{at}"), "claude", frame);
        for verb in [ae::cli::SEND, ae::cli::ASK] {
            let (code, said) = rig.run(verb, &["tui", "a note"], &[("AE_SEND_DEFER_SEC", "0")]);
            assert_eq!(code, Some(1), "{verb}: {said}");
            Rig::human_refusal(&said, "Do you want to proceed?");
            for wrong in ["composer occupied", "content cell"] {
                assert!(!said.contains(wrong), "{verb}: {wrong:?} in {said}");
            }
        }
        assert_eq!(rig.wire(), b"", "no byte and no key reached the question");
    }
}
