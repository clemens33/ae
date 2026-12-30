//! FROZEN ACCEPTANCE (wrapproof): ae proves its own paste by the rows that the client draws for it.
//!
//! Before some Enters ae needs the proof that the box holds exactly the text it pasted. A whole text
//! must not be refused because of a row break. A text that differs in a sign, a drawn blank or a row
//! must not be accepted. The oracle is the recording: real boxes of Claude Code 2.1.358 and Codex
//! 0.180.0 in panes of 39 to 160 columns (`tests/fixtures/paste-proof/README.md`). This file knows no
//! wrap rule of its own.
//!
//! RED before the change: all but `a_changed_missing_or_added_sign_is_never_proven` and
//! `a_change_between_two_signs_of_a_drawn_row_is_never_proven`, which are guards.

use super::region;
use super::{Drawing, Shown, rows_needed, shown, spells};
use crate::event_text::terminal_cells;
use crate::tool::{InputModel, ToolKind};

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../../../../tests/fixtures/", $name))
    };
}

const CLAUDE: &str = fixture!("paste-proof/wraps-claude-2.1.358.txt");
const CODEX: &str = fixture!("paste-proof/wraps-codex-0.180.0.txt");
/// Boxes of Claude that an earlier slice recorded in panes of 39 to 80 columns.
const EARLIER: &str = fixture!("freebox/claude-2.1.358-boxes.txt");

/// A recorded box: its client, the columns of its pane, the text that was pasted, and the rows.
struct Shot {
    tool: ToolKind,
    columns: usize,
    /// Texts of one family differ in few places.
    family: &'static str,
    name: &'static str,
    text: String,
    rows: Vec<String>,
}

fn recorded(tool: ToolKind) -> Vec<Shot> {
    let recording = if tool == ToolKind::Claude {
        CLAUDE
    } else {
        CODEX
    };
    let mut shots: Vec<Shot> = Vec::new();
    for line in recording.lines() {
        if let Some(head) = line.strip_prefix("@ ") {
            let [columns, family, name] = head.split(' ').collect::<Vec<_>>()[..] else {
                panic!("the columns, the family and the name: {head}");
            };
            shots.push(Shot {
                tool,
                columns: columns.parse().expect("a number of columns"),
                family,
                name,
                text: String::new(),
                rows: Vec::new(),
            });
            continue;
        }
        let shot = shots.last_mut().expect("a head comes first");
        if let Some(text) = line.strip_prefix("> ") {
            let text = text.strip_suffix('|').expect("the end of the text");
            shot.text = text.replace("\\n", "\n");
        } else {
            let row = line.strip_prefix('|').expect("a row");
            shot.rows
                .push(row.strip_prefix(' ').unwrap_or(row).to_owned());
        }
    }
    assert!(shots.len() > 300, "the recording is read");
    shots
}

/// The earlier boxes, without those that hide rows.
fn earlier() -> Vec<Shot> {
    let mut shots = Vec::new();
    for block in EARLIER.split("\n@ ").skip(1) {
        let mut lines = block.lines();
        let (size, hidden) = lines
            .next()
            .and_then(|head| head.split_once(' '))
            .expect("the size and the hidden rows");
        let (columns, _) = size.split_once('x').expect("the columns and the rows");
        let text = lines.next().expect("the text");
        if hidden == "0" {
            shots.push(Shot {
                tool: ToolKind::Claude,
                columns: columns.parse().expect("a number of columns"),
                family: "earlier",
                name: size,
                text: text.to_owned(),
                rows: lines
                    .map(|row| row.strip_prefix("| ").expect("a row").to_owned())
                    .collect(),
            });
        }
    }
    assert!(shots.len() > 5, "the earlier recording is read");
    shots
}

/// The texts that ae and agents really send, in the narrow panes.
fn everyday() -> Vec<Shot> {
    [ToolKind::Claude, ToolKind::Codex]
        .into_iter()
        .flat_map(recorded)
        .filter(|shot| {
            let sent = shot.name.starts_with("pointer") || shot.name.starts_with("retry");
            shot.columns < 80 && (shot.family == "mix" || (shot.family == "real" && sent))
        })
        .collect()
}

impl Shot {
    fn label(&self) -> String {
        format!("{} {} {}", self.columns, self.family, self.name)
    }

    fn drawing(&self) -> Drawing {
        let input = self.tool.adapter().input;
        Drawing {
            model: input.model,
            chip: input.paste_chip,
            columns: Some(self.columns),
        }
    }

    /// The cells that a row of this box can hold.
    fn edge(&self) -> usize {
        self.columns - if self.tool == ToolKind::Claude { 4 } else { 3 }
    }

    /// Whether these rows prove `text`.
    fn prove(&self, text: &str) -> bool {
        spells(&self.rows, text, (self.drawing().model, Some(self.edge())))
    }

    /// This box in the screen that was captured around another text.
    fn screen(&self) -> String {
        let (captured, prompt) = if self.tool == ToolKind::Claude {
            (
                fixture!("paste-proof/claude-pointer-old-2.1.358-40x23.esc"),
                "\x1b[39m❯\u{a0}",
            )
        } else {
            (
                fixture!("paste-proof/codex-pointer-lead-0.180.0-39x23.esc"),
                "\x1b[1m\x1b[39m›\x1b[0m ",
            )
        };
        let lines: Vec<&str> = captured.split('\n').collect();
        let rules: Vec<usize> = (0..lines.len())
            .filter(|&at| lines[at].ends_with("────────"))
            .collect();
        let [top, bottom] = rules[..] else {
            panic!("a captured screen has two rules");
        };
        let rule = format!("\x1b[38;5;244m{}", "─".repeat(self.columns));
        let mut screen = lines[..top].join("\n");
        for (at, row) in self.rows.iter().enumerate() {
            let indent = match (at, row.is_empty()) {
                (0, _) => format!("\n{rule}\n{prompt}"),
                (_, true) => "\n".to_owned(),
                (_, false) => "\n  ".to_owned(),
            };
            screen.extend([indent.as_str(), row]);
        }
        screen.extend(["\n", &rule, "\n", &lines[bottom + 1..].join("\n")]);
        screen
    }

    /// For each row the places of its signs in the text.
    fn places(&self) -> Vec<Vec<usize>> {
        let mut text = self.text.chars().enumerate();
        let mut place = |sign: char| {
            let (at, _) = text
                .find(|&(_, ch)| ch == sign)
                .expect("a sign of the text");
            at
        };
        self.rows
            .iter()
            .map(|row| row.chars().map(&mut place).collect())
            .collect()
    }
}

/// The recorded texts that their own box does not prove.
fn refused(shots: &[Shot]) -> Vec<String> {
    shots
        .iter()
        .filter(|shot| shown(&shot.screen(), shot.drawing(), &shot.text) != Some(Shown::Text))
        .map(Shot::label)
        .collect()
}

#[test]
fn claude_proves_every_recorded_text() {
    let refused = refused(&recorded(ToolKind::Claude));
    assert!(refused.is_empty(), "{} refused: {refused:?}", refused.len());
}

#[test]
fn claude_proves_the_boxes_of_the_earlier_recording() {
    let refused = refused(&earlier());
    assert!(refused.is_empty(), "{} refused: {refused:?}", refused.len());
}

/// Among them: a row that is full at the end of a line, and indented code lines.
#[test]
fn codex_proves_every_recorded_text() {
    let refused = refused(&recorded(ToolKind::Codex));
    assert!(refused.is_empty(), "{} refused: {refused:?}", refused.len());
}

/// The four screens are the captured bytes. They also hold `Shot::screen` to the real box.
#[test]
fn the_captured_screens_of_four_texts_prove_them() {
    for (screen, tool, columns, name) in [
        (
            fixture!("paste-proof/claude-pointer-old-2.1.358-40x23.esc"),
            ToolKind::Claude,
            40,
            "pointer-old",
        ),
        (
            fixture!("paste-proof/claude-pointer-lead-2.1.358-39x23.esc"),
            ToolKind::Claude,
            39,
            "pointer-lead",
        ),
        (
            fixture!("paste-proof/codex-pointer-lead-0.180.0-39x23.esc"),
            ToolKind::Codex,
            39,
            "pointer-lead",
        ),
        (
            fixture!("paste-proof/codex-probe-line-0.180.0-39x80.esc"),
            ToolKind::Codex,
            39,
            "probe-line",
        ),
    ] {
        let shots = recorded(tool);
        let shot = shots
            .iter()
            .find(|shot| (shot.columns, shot.family, shot.name) == (columns, "real", name))
            .expect("the text of the screen");
        let read = |screen: &str| region::box_rows(screen, shot.drawing().model);
        assert_eq!(read(screen), read(&shot.screen()), "SETUP: {name}");
        assert_eq!(
            shown(screen, shot.drawing(), &shot.text),
            Some(Shown::Text),
            "{tool:?} {columns} {name}"
        );
    }
}

/// A line break in place of a blank at the end of a row can draw the same rows. Then nobody can tell
/// the two texts apart. As soon as one row differs, the text is another one.
#[test]
fn two_texts_prove_each_other_exactly_when_the_client_draws_the_same_rows() {
    let mut wrong = Vec::new();
    let mut alike = 0;
    for shots in [ToolKind::Claude, ToolKind::Codex].map(recorded) {
        for shot in &shots {
            for other in &shots {
                if (shot.columns, shot.family) != (other.columns, other.family) {
                    continue;
                }
                let same = shot.rows == other.rows;
                alike += usize::from(same && shot.text != other.text);
                if shot.prove(&other.text) != same {
                    wrong.push(format!("{}, text of {}", shot.label(), other.name));
                }
            }
        }
    }
    assert!(alike > 20, "SETUP: {alike} pairs draw the same rows");
    assert!(wrong.is_empty(), "{} wrong: {wrong:?}", wrong.len());
}

#[test]
fn a_changed_missing_or_added_sign_is_never_proven() {
    for shot in everyday() {
        for (at, sign) in shot.text.char_indices() {
            if sign.is_whitespace() {
                continue;
            }
            let (head, tail) = (&shot.text[..at], &shot.text[at + sign.len_utf8()..]);
            let other = if sign == 'x' { 'y' } else { 'x' };
            for changed in [
                format!("{head}{other}{tail}"),
                format!("{head}{tail}"),
                format!("{head}{sign}{other}{tail}"),
            ] {
                assert!(!shot.prove(&changed), "{}: {changed}", shot.label());
            }
        }
    }
}

/// Inside a drawn row a line break is not the client's own, and a blank is drawn.
#[test]
fn a_change_between_two_signs_of_a_drawn_row_is_never_proven() {
    for shot in everyday() {
        let text: Vec<char> = shot.text.chars().collect();
        for places in shot.places() {
            for pair in places.windows(2) {
                // A drawn blank is replaced, between two other signs something is added.
                let (end, changes) = if text[pair[0]] == ' ' {
                    (pair[0], &["\n", "", "  "][..])
                } else {
                    (pair[1], &["\n", " "][..])
                };
                let [head, tail] =
                    [&text[..end], &text[pair[1]..]].map(|part| part.iter().collect::<String>());
                for change in changes {
                    let other = format!("{head}{change}{tail}");
                    assert!(!shot.prove(&other), "{}: {other}", shot.label());
                }
            }
        }
    }
}

/// The fit check of a steered line counts by the same rule as the proof.
#[test]
fn the_rows_that_codex_needs_are_the_rows_it_draws() {
    let wrong: Vec<String> = recorded(ToolKind::Codex)
        .iter()
        .filter(|shot| {
            rows_needed(&shot.text, InputModel::StyleDelimited, shot.edge()) != shot.rows.len()
        })
        .map(Shot::label)
        .collect();
    assert!(wrong.is_empty(), "{} wrong: {wrong:?}", wrong.len());
}

/// Each line of the table: the cells left in the row, the letters around the sign `¤`, what stays in
/// the row, and the signs for which Codex drew this.
#[test]
fn codex_ends_a_row_beside_a_sign_only_where_it_was_recorded() {
    const EDGE: usize = 37;
    let codex = (InputModel::StyleDelimited, Some(EDGE));
    let mut wrong = Vec::new();
    let mut probes = 0;
    for line in fixture!("paste-proof/breaks-codex-0.180.0.txt").lines() {
        let [room, probe, kept, signs] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("four columns: {line}");
        };
        let room: usize = room.parse().expect("a number of cells");
        let filler = "z".repeat(EDGE - 1 - room);
        for sign in signs.chars() {
            let [probe, kept] = [probe, kept].map(|part| part.replace('¤', &sign.to_string()));
            let text = format!("{filler} {probe} ab");
            probes += 1;
            // Every row that the cells allow. A blank at its end would not be seen.
            for (at, _) in probe.char_indices() {
                let (head, tail) = probe.split_at(at);
                if head.ends_with(' ') || terminal_cells(head) > room {
                    continue;
                }
                let rows = [
                    format!("{filler} {head}").trim_end().to_owned(),
                    format!("{tail} ab").trim_start().to_owned(),
                ];
                if spells(&rows, &text, codex) != (head == kept) {
                    wrong.push(format!("{head}|{tail}"));
                }
            }
        }
    }
    assert!(probes > 3000, "SETUP: {probes} probes are read");
    assert!(wrong.is_empty(), "{} wrong: {wrong:?}", wrong.len());
}

/// Nobody measured `※`. In Codex the sign decides where a row can end, so ae cannot know the rows.
/// Then it says no, and a steered line waits. A short line needs no such place.
#[test]
fn a_sign_that_nobody_measured_is_proven_in_codex_only_on_one_row() {
    let text = format!("{} ※ {}", "a".repeat(20), "b".repeat(20));
    let (head, tail) = text.split_at(text.find(" b").expect("a blank"));
    let (one, two) = ([text.clone()], [head.to_owned(), tail.trim().to_owned()]);
    for (model, narrow) in [
        (InputModel::StyleDelimited, false),
        (InputModel::BorderDelimited, true),
    ] {
        assert!(spells(&one, &text, (model, Some(77))), "{model:?}");
        assert_eq!(spells(&two, &text, (model, Some(36))), narrow, "{model:?}");
    }
    assert_eq!(rows_needed(&text, InputModel::StyleDelimited, 77), 1);
    assert_eq!(
        rows_needed(&text, InputModel::StyleDelimited, 36),
        usize::MAX
    );
}
