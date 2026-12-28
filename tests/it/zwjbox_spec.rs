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

/// What the title or a transcript row may hold in two cells, with more characters than cells: the
/// emoji of the real frame, three joined parts, a skin tone, a variation selector, and an umlaut
/// that is spelled with a combining mark, as macOS spells file names. The real gate of 2026.12.133
/// refused an empty box under each of them.
const NARROW: [&str; 5] = [
    EMOJI,
    "👨\u{200d}👩\u{200d}👧",
    "👩\u{1f3fd}\u{200d}💻",
    "🤷\u{200d}♂\u{fe0f}",
    "u\u{308}x",
];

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

/// The real frame on `width` columns with `draft` in its box, for each of [`NARROW`]: once in the
/// title, where the emoji was drawn, and once in a full row of the transcript instead.
fn panes(width: usize, draft: &str) -> Vec<String> {
    let cut = "─".repeat(160 - width);
    let drawn = |row: &str| match row.strip_prefix(cut.as_str()) {
        Some(rule) if row.starts_with('─') => rule.to_owned(),
        // Three cells are left for the wide symbols of the status row.
        _ => row.chars().take(width - 3).collect(),
    };
    let rows: Vec<String> = REAL.lines().map(drawn).collect();
    let titled = |text: &str| rows.join("\n").replace(EMOJI, text);
    let half = "x".repeat(width / 2 - 1);
    NARROW
        .iter()
        .flat_map(|text| {
            [
                titled(text),
                format!("{half}{text}{half}\n{}", titled("xx")),
            ]
        })
        .map(|frame| frame.replace("❯\u{a0}", &format!("❯ {draft}")))
        .collect()
}

#[test]
fn an_empty_box_reads_as_empty_under_a_joined_emoji() {
    let empty = (Occupancy::Idle, 0, 0);
    assert_eq!(claude(REAL), empty);
    for width in [160, 80, 40] {
        for frame in panes(width, "") {
            assert_eq!(claude(&frame), empty, "{frame}");
        }
    }
}

#[test]
fn a_draft_under_a_joined_emoji_reads_without_the_rows_below_the_box() {
    for width in [160, 40] {
        let wrapped = format!("{}\n  half a thought", "x".repeat(width - 4));
        for (draft, cells, rows) in [("half a thought", 12, 1), (wrapped.as_str(), width + 8, 2)] {
            for frame in panes(width, draft) {
                let whole = (Occupancy::Occupied, cells, rows);
                assert_eq!(claude(&frame), whole, "{frame}");
            }
        }
    }
}

#[test]
fn a_draft_under_a_joined_emoji_never_reads_as_empty() {
    for width in [160, 40] {
        // The widest text of one row. Claude starts every further row of a draft two cells in and
        // keeps two columns free: all 86 such rows of the 16 measured frames show it, a word longer
        // than a row included (`paste-proof/claude-longtoken.esc`). So a pasted rule never starts
        // in the first column and is never as wide as the box, and that form is not asked here.
        let text = width - 4;
        let wide = "漢".repeat(text / 2);
        let after = |rule: &str| format!("\n{rule}\n  half a thought");
        for draft in [
            NARROW.concat(),
            format!("{wide}\n  {wide}"),
            "\n  half a thought".to_owned(),
            after(&format!("  {}", "─".repeat(text))),
            // Claude draws none of these three. They keep a rule that nearly fits from closing
            // the box.
            after(&"─".repeat(8)),
            after(&"─".repeat(width - 2)),
            after(&"─".repeat(width - 1)),
        ] {
            for frame in panes(width, &draft) {
                assert_eq!(claude(&frame).0, Occupancy::Occupied, "{frame}");
            }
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
