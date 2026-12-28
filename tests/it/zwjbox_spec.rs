//! FROZEN ACCEPTANCE (zwjbox): a joined emoji on the screen does not make an empty input box of
//! Claude look occupied. Install byte-identically as `tests/it/zwjbox_spec.rs`, with
//! `mod zwjbox_spec;` in `tests/it/main.rs`, and `tests/fixtures/zwjbox/readings.txt`.
//!
//! The lower rule of the box counts as such only when no row of the screen is wider. The reader
//! counted characters, and a joined emoji is three characters in two cells. In a full row it makes
//! the rule look too short, so the rows under the box read as a draft and every delivery is
//! refused.
//!
//! The other direction is worse: ae would paste into the words of a person. So a draft stays a
//! draft here whatever it holds, and no other measured frame changes its reading.

use std::path::Path;

use ae::deliver::region::{self, Occupancy};
use ae::tool::InputModel;

/// Claude Code 2.1.354 on 160 columns: the box is empty, the title in its upper rule has the emoji.
const REAL: &str = include_str!(
    "../fixtures/harness-state/unknownframe/zwj-sequence-fullscreen-2.1.354-160x40.txt"
);

const EMOJI: &str = "👩\u{200d}💻";

/// The frames that showed a box to the delivery gate of 2026.12.133, and what it read there:
/// frame, model, verdict, content cells and their rows. Three of them hold an empty box whose rule
/// is narrower than another row: such a rule proves nothing, so they stay occupied.
const READINGS: &str = include_str!("../fixtures/zwjbox/readings.txt");

/// What the reader says about a Claude `frame`: the verdict, the content cells and their rows.
fn claude(frame: &str) -> (Occupancy, usize, usize) {
    let read = region::read(frame, InputModel::BorderDelimited);
    (read.occupancy, read.cells, read.rows)
}

/// The real frame on `width` columns, with `draft` in its box.
fn pane(width: usize, draft: &str) -> String {
    let cut = "─".repeat(160 - width);
    let drawn = |row: &str| match row.strip_prefix(cut.as_str()) {
        Some(rule) if row.starts_with('─') => rule.to_owned(),
        // Three cells are left for the wide symbols of the status row.
        _ => row.chars().take(width - 3).collect(),
    };
    let rows: Vec<String> = REAL.lines().map(drawn).collect();
    rows.join("\n").replace("❯\u{a0}", &format!("❯ {draft}"))
}

#[test]
fn an_empty_box_reads_as_empty_under_a_joined_emoji() {
    let empty = (Occupancy::Idle, 0, 0);
    assert_eq!(claude(REAL), empty);
    for width in [80, 40] {
        assert_eq!(claude(&pane(width, "")), empty, "{width} columns");
    }
    // The emoji in a full row of the transcript, and none in the title.
    let half = "x".repeat(79);
    let below = pane(160, "").replace(EMOJI, "xx");
    assert_eq!(claude(&format!("{half}{EMOJI}{half}\n{below}")), empty);
}

#[test]
fn a_draft_under_a_joined_emoji_reads_without_the_rows_below_the_box() {
    for width in [160, 40] {
        for (draft, cells, rows) in [
            ("half a thought", 12, 1),
            ("half a thought\n  and the rest", 22, 2),
        ] {
            assert_eq!(
                claude(&pane(width, draft)),
                (Occupancy::Occupied, cells, rows),
                "{width} columns: {draft}"
            );
        }
    }
}

#[test]
fn a_draft_under_a_joined_emoji_never_reads_as_empty() {
    for width in [160, 40] {
        let wide = "漢".repeat(width / 2 - 1);
        let after_rule = |cells: usize| format!("\n{}\n  half a thought", "─".repeat(cells));
        for draft in [
            EMOJI.to_owned(),
            format!("{wide}\n  {wide}"),
            format!("{}\n  half a thought", "x".repeat(width - 2)),
            "\n  half a thought".to_owned(),
            // A rule that belongs to the draft: as Claude draws it, and from the first column.
            format!("\n  {}", "─".repeat(width - 2)),
            after_rule(8),
            after_rule(width - 2),
            after_rule(width - 1),
        ] {
            assert_eq!(
                claude(&pane(width, &draft)).0,
                Occupancy::Occupied,
                "{width} columns: {draft}"
            );
        }
    }
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "test code: it reads the named frames"
)]
fn every_other_measured_frame_keeps_its_reading() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut moved = Vec::new();
    for was in READINGS.lines() {
        let words: Vec<&str> = was.split(' ').collect();
        let model = if words[1] == "codex" {
            InputModel::StyleDelimited
        } else {
            InputModel::BorderDelimited
        };
        let frame = std::fs::read_to_string(fixtures.join(words[0])).expect(words[0]);
        let read = region::read(&frame, model);
        let now = format!(
            "{} {} {:?} {} {}",
            words[0], words[1], read.occupancy, read.cells, read.rows
        );
        if now != was {
            moved.push(format!("was {was}\nnow {now}"));
        }
    }
    assert!(moved.is_empty(), "{}", moved.join("\n"));
}
