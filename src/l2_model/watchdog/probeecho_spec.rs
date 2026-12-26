//! Acceptance spec of ruling G5 of slice wakeprobe: a usage limit is a fresh one
//! only when its row stands below the echo of ae's own probe on the same screen.
//! The rows of a limited turn are measured; the transcript around them is composed.

use crate::watchdog::{LIMIT_PROBE_TEXT, limit_after_probe, limit_notice};

/// A limited turn of Claude 2.1.317: its echo, the limit cell and the empty box.
const LIMITED: &str =
    include_str!("../../../tests/fixtures/harness-state/claude-limit-echo-2.1.317.txt");
/// The first input row that the send helper puts above the text.
const FROM: &str = "⟦ae:msg from watchdog⟧";
const ANSWER: &str = "⏺ I read the overview.\n\n✻ Baked for 3s · done 11:30 AM";

/// The limit cell with the rows that Claude draws after it, as captured.
fn cell() -> String {
    let (from, to) = (at("  ⎿"), at("✻ "));
    let rows: Vec<&str> = LIMITED.lines().collect();
    rows[from..=to].join("\n")
}

/// The captured box and its footer.
fn input() -> String {
    let rows: Vec<&str> = LIMITED.lines().collect();
    rows[at("──")..].join("\n")
}

fn at(start: &str) -> usize {
    LIMITED
        .lines()
        .position(|row| row.starts_with(start))
        .expect("a captured row")
}

/// The echo of `text` in a pane of `width` cells: the first row has the prompt
/// glyph and every other row two blanks.
fn echo(text: &str, width: usize) -> String {
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut row = String::new();
        for word in line.split(' ') {
            if !row.is_empty() && row.chars().count() + word.chars().count() + 3 > width {
                rows.push(std::mem::take(&mut row));
            }
            if !row.is_empty() {
                row.push(' ');
            }
            row.push_str(word);
        }
        rows.push(row);
    }
    format!("❯ {}", rows.join("\n  "))
}

/// The probe as the send helper types it.
fn probe(width: usize) -> String {
    echo(&format!("{FROM}\n{LIMIT_PROBE_TEXT}"), width)
}

fn screen(blocks: &[&str]) -> String {
    format!("{}\n\n\n{}", blocks.join("\n\n"), input())
}

fn turn(echo: &str) -> String {
    format!("{echo}\n{}", cell())
}

#[test]
fn a_limit_row_below_the_echo_of_the_probe_is_a_fresh_refusal() {
    let person = turn("❯ go on");
    let bare = echo(LIMIT_PROBE_TEXT, 180);
    for (what, blocks) in [
        ("the only turn", vec![turn(&probe(180))]),
        ("under the old row", vec![person.clone(), turn(&probe(180))]),
        (
            "without the first input row",
            vec![person.clone(), turn(&bare)],
        ),
        ("a wrapped echo", vec![person.clone(), turn(&probe(60))]),
    ] {
        let blocks: Vec<&str> = blocks.iter().map(String::as_str).collect();
        let drawn = screen(&blocks);
        assert!(limit_notice(&drawn, "claude").is_some(), "SETUP: {drawn}");
        assert!(limit_after_probe(&drawn, "claude"), "{what}: {drawn}");
    }
}

#[test]
fn every_other_limit_row_proves_nothing() {
    let (old, sent) = (turn("❯ go on"), probe(180));
    let answered = format!("{sent}\n\n{ANSWER}");
    let refused = turn(&sent);
    let quoted = turn("❯ what does \"an old usage limit line\" mean?");
    let (old, sent, answered) = (old.as_str(), sent.as_str(), answered.as_str());
    let (refused, quoted) = (refused.as_str(), quoted.as_str());
    let cases: [(&str, &[&str]); 6] = [
        ("the old row alone", &[old]),
        ("the old row above a probe without an answer", &[old, sent]),
        ("the old row above an answered probe", &[old, answered]),
        ("a refusal of the words of a person", &[quoted]),
        ("a refused probe above a new one", &[refused, sent]),
        (
            "a refused probe above later work",
            &[refused, "❯ go on", ANSWER],
        ),
    ];
    for (what, blocks) in cases {
        let drawn = screen(blocks);
        assert!(!limit_after_probe(&drawn, "claude"), "{what}: {drawn}");
    }
    let fresh = screen(&[refused]);
    assert!(
        !limit_after_probe(&fresh, "codex"),
        "Claude alone is measured"
    );
    assert!(!limit_after_probe("", "claude"));
}
