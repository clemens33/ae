//! Evidence before Enter. Ordinary sends check the visible part of a fresh
//! paste. Automatic recovery below needs the entire payload.
//!
//! The watchdog's overview and its reseat continuation are pasted without a
//! person asking for them at that moment, so a person may be typing in the same
//! box. An Enter is allowed only while one capture shows the whole payload and
//! nothing else. Pure: it takes a capture and answers.
//!
//! Text is compared row by row. A payload newline starts a new row; a row also
//! ends where the harness soft-wraps, and a soft wrap is accepted only where
//! the next piece would not have fitted the box, so a row break a person made
//! inside a row is not one. Blanks at a row's end are never drawn, so nothing
//! can be proved about them.

use crate::event_text::{terminal_cell_width, terminal_cells};
use crate::tool::{InputModel, PasteChip};

use super::region;

/// Evidence scoped to one ordinary paste into a box just observed empty.
/// A clipped draft can authorize this key, never a later recovery.
pub(super) struct Draft<'a> {
    model: InputModel,
    chip: PasteChip,
    payload: &'a str,
    shown: Option<Shown>,
    turns: usize,
}

impl<'a> Draft<'a> {
    pub(super) fn new(model: InputModel, chip: PasteChip, payload: &'a str) -> Self {
        Self {
            model,
            chip,
            payload,
            shown: None,
            turns: 0,
        }
    }

    fn read(&self, frame: &str) -> Option<Shown> {
        if super::history_search(frame, self.model) {
            return None;
        }
        let (rows, extent) = region::visible_rows(frame, self.model)?;
        // Claude and Codex wrap a chip at its spaces. Restore one per
        // boundary. A blank row must survive the join because a person
        // may have added a line break.
        let joined = rows.join(" ");
        let single = rows.len() == 1;
        let token = if single { joined.trim() } else { &joined };
        let chip = match self.chip {
            // Muse draws the same scalar count as Codex on one row.
            PasteChip::None if single => PasteChip::Scalars,
            chip => chip,
        };
        if (single || extent == region::Extent::Full) && chip.stands_for(token, self.payload) {
            return Some(Shown::Chip(token.to_owned()));
        }
        let visible = draft_text(&joined);
        if visible.is_empty() {
            return None;
        }
        let fits = |text: &str| match extent {
            region::Extent::Suffix => text.ends_with(&visible),
            region::Extent::Clipped => text.contains(&visible),
            region::Extent::Full | region::Extent::LowerRuleOnly => text == visible,
        };
        // A complete Codex box showing only the head can still be
        // redrawing. Leave it to wait() and require a fresh proof on retry.
        if fits(&draft_text(self.payload)) {
            return Some(Shown::Text);
        }
        if extent == region::Extent::LowerRuleOnly {
            return None;
        }
        let rendered = rendered_paste(self.payload, self.chip == PasteChip::Breaks);
        fits(&rendered).then_some(Shown::Text)
    }

    /// Count only complete echoes led by a turn ornament above the live box.
    /// An equal message already in the transcript cannot prove this Enter.
    fn echoes(&self, frame: &str) -> usize {
        let Some(end) = region::live_prompt_line(frame, self.model) else {
            return 0;
        };
        let rows = super::printed_rows(frame);
        let rows = super::composer_text(&rows, self.model);
        let lines: Vec<_> = rows.lines().take(end).collect();
        // The transcript renders Markdown. Compare the words after Enter
        // only, and keep a literal comparison for symbol-only turns.
        let markdown = self.payload.chars().any(char::is_alphanumeric);
        let key = |text: &str| {
            if markdown {
                drawn(text).replace(['`', '*', '_', '#', '•', '-', '+', '>', '|', '~'], "")
            } else {
                drawn(text)
            }
        };
        let wanted = key(self.payload);
        let mut count = 0;
        for (index, line) in lines.iter().enumerate() {
            let Some(head) = line.trim_start().strip_prefix(['❯', '›']) else {
                continue;
            };
            let mut turn = String::new();
            for row in std::iter::once(head).chain(lines[index + 1..].iter().copied()) {
                turn.push_str(&key(row));
                if turn == wanted {
                    count += 1;
                    break;
                }
                if !wanted.starts_with(&turn) {
                    break;
                }
            }
        }
        count
    }

    pub(super) fn submitted(&self, frame: Option<&str>) -> bool {
        frame.is_some_and(|frame| self.echoes(frame) > self.turns)
    }

    /// After the redraw deadline a client can still show its idle box.
    /// This permits the first Enter only. A retry needs the paste itself.
    pub(super) fn permits(&mut self, frame: Option<&str>, stage: super::Stage) -> bool {
        let Some(frame) = frame else {
            return false;
        };
        match &self.shown {
            Some(shown) => self.read(frame).as_ref() == Some(shown),
            None if stage == super::Stage::Entered => {
                // A slow redraw can first show our paste after a swallowed
                // Enter. Bind subsequent retries to the same text or chip.
                self.shown = self.read(frame);
                self.shown.is_some()
            }
            None => {
                stage == super::Stage::Pasted
                    && !super::history_search(frame, self.model)
                    && region::occupancy(frame, self.model) == region::Occupancy::Idle
            }
        }
    }

    /// Reuse the prompt read on the fast path. Two identical incomplete
    /// frames are still a redraw until the existing proof deadline.
    pub(super) fn wait<'b>(
        &mut self,
        server: &super::ServerId,
        pane: &str,
        first: Option<&'b str>,
        gate: super::VoiceGate,
    ) -> Option<std::borrow::Cow<'b, str>> {
        use std::borrow::Cow;
        let start = std::time::Instant::now();
        let capture = || super::transport::capture_screen(server, pane, super::Styling::Escapes);
        let mut frame = match first {
            Some(frame) => Cow::Borrowed(frame),
            None if gate.enter_hold(None).is_some() => return None,
            None => Cow::Owned(capture()?),
        };
        loop {
            if gate.enter_hold(Some(&frame)).is_some() {
                return Some(frame);
            }
            self.shown = self.read(&frame);
            let left = super::NOTICE_FLOOR.saturating_sub(start.elapsed());
            if self.shown.is_some() || left.is_zero() {
                // Even when the box is still empty, an older equal turn
                // above it cannot prove that the next Enter landed.
                self.turns = self.echoes(&frame);
                return Some(frame);
            }
            std::thread::sleep(super::NOTICE_POLL.min(left));
            frame = Cow::Owned(capture()?);
        }
    }
}

/// Ignore spacing and format controls that disappear across wraps. Keep
/// combining marks, including the zero-cell ones. A mark can change a word.
fn draft_text(text: &str) -> String {
    text.chars().filter(|&ch| ink(ch)).collect()
}

fn ink(ch: char) -> bool {
    !ch.is_whitespace()
        && !matches!(
            ch,
            '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{e0000}'..='\u{e007f}'
        )
}

// Transcript echoes are a separate measurement after Enter.
fn drawn(text: &str) -> String {
    text.chars()
        .filter(|&ch| ink(ch) && terminal_cell_width(ch) != 0)
        .collect()
}

/// Only the directional compositions measured in Claude's composer.
/// Match adjacent scalars BEFORE removing spaces. Never fold the capture
/// or allow a partial match inside a composed letter at a scroll boundary.
fn rendered_paste(mut text: &str, compose: bool) -> String {
    let mut result = String::with_capacity(text.len());
    while let Some(ch) = text.chars().next() {
        if compose && let Some((source, painted)) = composition(text) {
            result.push(painted);
            text = &text[source.len()..];
        } else {
            // Both recorded clients print ESC in a log as ^[.
            if ch == '\x1b' {
                result.push_str("^[");
            } else if ink(ch) {
                result.push(ch);
            }
            text = &text[ch.len_utf8()..];
        }
    }
    result
}

fn composition(text: &str) -> Option<(&'static str, char)> {
    const PAIRS: &[(&str, char)] = &[
        ("u\u{308}", 'ü'),
        ("U\u{308}", 'Ü'),
        ("a\u{308}", 'ä'),
        ("e\u{301}", 'é'),
        ("\u{1f71}", 'ά'),
        ("\u{1f79}", 'ό'),
        ("\u{2126}", 'Ω'),
        ("\u{fa19}", '神'),
        ("\u{fa1b}", '福'),
        ("ا\u{654}", 'أ'),
        ("ا\u{655}", 'إ'),
        ("ا\u{653}", 'آ'),
        ("و\u{654}", 'ؤ'),
        ("ي\u{654}", 'ئ'),
        ("カ\u{3099}", 'ガ'),
        ("ト\u{3099}", 'ド'),
        ("ハ\u{3099}", 'バ'),
        ("フ\u{309a}", 'プ'),
        ("た\u{3099}", 'だ'),
        ("\u{1112}\u{1161}\u{11ab}", '한'),
        ("\u{1100}\u{116e}\u{11a8}", '국'),
        ("\u{110b}\u{1165}", '어'),
        ("\u{1111}\u{1161}", '파'),
        ("\u{110b}\u{1175}\u{11af}", '일'),
        ("\u{110b}\u{1175}", '이'),
        ("\u{1105}\u{1173}\u{11b7}", '름'),
    ];
    PAIRS
        .iter()
        .copied()
        .find(|&(source, _)| text.starts_with(source))
}

/// What a capture proved the composer shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Shown {
    /// The payload itself.
    Text,
    /// The harness's lone chip, with one space restored at each row break.
    Chip(String),
}

/// How a composer draws the payload: its grammar, its chip form, and the
/// pane's columns, without which no soft wrap is accepted.
#[derive(Debug, Clone, Copy)]
pub(super) struct Drawing {
    pub(super) model: InputModel,
    pub(super) chip: PasteChip,
    pub(super) columns: Option<usize>,
}

/// What `region`'s live composer proves about `payload`, or `None`.
pub(super) fn shown(region: &str, drawing: Drawing, payload: &str) -> Option<Shown> {
    let (column, rows, width) = region::box_rows(region, drawing.model)?;
    if let [row] = rows.as_slice()
        && drawing.chip.stands_for(row, payload)
    {
        return Some(Shown::Chip(row.clone()));
    }
    let edge = width
        .or(drawing.columns)
        .and_then(|columns| columns.checked_sub(column + spare_columns(drawing.model)));
    spells(&rows, payload, (drawing.model, edge)).then_some(Shown::Text)
}

/// The columns right of the text a harness never fills, measured at 120
/// columns: claude 2.1.332 keeps two, codex 0.172.0 one.
const fn spare_columns(model: InputModel) -> usize {
    match model {
        InputModel::StyleDelimited => 1,
        InputModel::BorderDelimited | InputModel::Unmodelled => 2,
    }
}

/// Whether `rows` are `payload`'s lines in order, each on one row or on the
/// rows a soft wrap at `wrap`'s edge makes of it, and nothing more.
fn spells(rows: &[String], payload: &str, wrap: (InputModel, Option<usize>)) -> bool {
    let mut rows = rows.iter();
    for line in payload.split('\n') {
        let mut rest = line;
        loop {
            let Some((row, after)) = rows
                .next()
                .and_then(|row| Some((row, rest.strip_prefix(row.as_str())?)))
            else {
                return false;
            };
            let next = after.trim_start_matches(' ');
            if next.is_empty() {
                break;
            }
            if row.is_empty() || !soft_wraps(row, after.len() - next.len(), next, wrap) {
                return false;
            }
            rest = next;
        }
    }
    rows.next().is_none()
}

/// Whether the harness ends `row` here by itself, `blanks` dropped, because
/// what comes next does not fit beside it.
fn soft_wraps(
    row: &str,
    blanks: usize,
    next: &str,
    (model, edge): (InputModel, Option<usize>),
) -> bool {
    let Some(edge) = edge else {
        return false;
    };
    let used = terminal_cells(row);
    let overflows = |cells: usize| used + blanks + cells > edge;
    if blanks > 0 {
        return overflows(terminal_cells(piece(next, model)));
    }
    // Inside a word: the row is full, or codex broke after a hyphen, a slash
    // or an em dash because the next piece did not fit.
    next.chars()
        .next()
        .is_some_and(|first| overflows(terminal_cell_width(first)))
        || (breaks_after(model, row.chars().next_back())
            && overflows(terminal_cells(piece(next, model))))
}

/// The unbreakable piece `text` starts with: up to a blank, or, where the
/// harness breaks inside words, up to and with the character it breaks after.
fn piece(text: &str, model: InputModel) -> &str {
    let word = text.split(' ').next().unwrap_or_default();
    word.char_indices()
        .find(|(_, ch)| breaks_after(model, Some(*ch)))
        .map_or(word, |(at, ch)| &word[..at + ch.len_utf8()])
}

/// The rows `payload` takes in `model`'s box `edge` columns wide, by the wrap
/// [`spells`] proves: every line on its own rows, a soft wrap before each
/// piece that no longer fits beside the row, and a piece wider than the box cut
/// at its edge. An estimate a fit check reads, never a proof.
pub(super) fn rows_needed(payload: &str, model: InputModel, edge: usize) -> usize {
    let edge = edge.max(1);
    payload
        .split('\n')
        .map(|line| {
            let (mut rows, mut used, mut rest) = (1, 0, line);
            loop {
                let next = rest.trim_start_matches(' ');
                if next.is_empty() {
                    break rows;
                }
                let blanks = rest.len() - next.len();
                let piece = piece(next, model);
                let cells = terminal_cells(piece);
                if used > 0 && used + blanks + cells > edge {
                    rows += 1;
                    used = cells;
                } else {
                    used += blanks + cells;
                }
                rows += used.saturating_sub(1) / edge;
                used = used.saturating_sub(1) % edge + 1;
                rest = &next[piece.len()..];
            }
        })
        .sum()
}

/// Whether `model`'s harness ends a row after `ch` inside a word. Measured on
/// codex 0.172.0: a hyphen, a slash and an em dash. claude 2.1.332 breaks at
/// blanks only.
fn breaks_after(model: InputModel, ch: Option<char>) -> bool {
    model == InputModel::StyleDelimited && matches!(ch, Some('-' | '/' | '—'))
}

#[cfg(test)]
mod wrapproof_spec;

#[cfg(test)]
mod tests {
    use super::{Draft, Drawing, Shown, shown, spells};
    use crate::tool::{InputModel, PasteChip};

    #[test]
    fn unknownframe_a_measured_double_cell_symbol_changes_the_payload_wrap() {
        let model = InputModel::BorderDelimited;
        // Six ASCII cells, a blank and the two-cell check mark need nine cells.
        let rows = ["abcdef".to_owned(), "✅".to_owned()];
        assert!(spells(&rows, "abcdef ✅", (model, Some(8))));
        assert!(!spells(&rows, "abcdef ✅", (model, Some(9))));
        assert_eq!(super::rows_needed("abcdef ✅", model, 8), 2);
        assert_eq!(super::rows_needed("abcdef ✅", model, 9), 1);
    }

    const CLAUDE: Drawing = Drawing {
        model: InputModel::BorderDelimited,
        chip: PasteChip::Breaks,
        columns: Some(120),
    };
    const CODEX: Drawing = Drawing {
        model: InputModel::StyleDelimited,
        chip: PasteChip::Scalars,
        columns: Some(120),
    };

    macro_rules! recorded {
        ($name:literal) => {
            (
                $name,
                include_str!(concat!(
                    "../../../tests/fixtures/paste-proof/",
                    $name,
                    ".esc"
                )),
                include_str!(concat!(
                    "../../../tests/fixtures/paste-proof/",
                    $name,
                    ".txt"
                )),
            )
        };
    }

    /// Each recorded composer, and the payload that was pasted into it.
    fn inline() -> Vec<(Drawing, (&'static str, &'static str, &'static str))> {
        let claude = [
            recorded!("claude-words"),
            recorded!("claude-longtoken"),
            recorded!("claude-blank"),
            recorded!("claude-exact"),
            recorded!("claude-lead"),
        ];
        let codex = [
            recorded!("codex-words"),
            recorded!("codex-longtoken"),
            recorded!("codex-blank"),
            recorded!("codex-exact"),
            recorded!("codex-lead"),
            recorded!("codex-hyphen"),
            recorded!("codex-slash"),
            recorded!("codex-wide"),
            recorded!("codex-dbl"),
        ];
        let claude = claude.into_iter().map(|frame| (CLAUDE, frame));
        claude
            .chain(codex.into_iter().map(|frame| (CODEX, frame)))
            .collect()
    }

    #[test]
    fn only_a_readable_empty_box_can_take_the_first_enter_without_a_drawn_paste() {
        use super::super::Stage;
        let idle = include_str!("../../../tests/fixtures/own-enter/claude-clear.esc");
        let question = include_str!("../../../tests/fixtures/own-enter/claude-question.esc");
        let search = include_str!("../../../tests/fixtures/own-enter/codex-search.esc");
        let mut codex = Draft::new(CODEX.model, CODEX.chip, "the notice");
        assert!(!codex.permits(Some(search), Stage::Pasted));
        let (_, own, text) = recorded!("claude-lead");
        let mut draft = Draft::new(CLAUDE.model, CLAUDE.chip, "the notice");
        assert!(draft.permits(Some(idle), Stage::Pasted));
        assert!(!draft.permits(Some(idle), Stage::Entered));
        let mut late = Draft::new(CLAUDE.model, CLAUDE.chip, text);
        assert!(late.permits(Some(own), Stage::Entered));
        assert!(!draft.permits(Some(own), Stage::Entered));
        for frame in [None, Some(""), Some(own), Some(question)] {
            assert!(!draft.permits(frame, Stage::Pasted));
        }
    }

    #[test]
    fn a_live_prompt_with_only_a_closing_rule_needs_the_entire_text() {
        let draft = Draft::new(CLAUDE.model, CLAUDE.chip, "the notice\nsecond row");
        let pane = "\x1b[1m❯\x1b[0m the notice\n  second row\n────────────────────────────────────────\n  model";
        assert_eq!(draft.read(pane), Some(Shown::Text));
        for other in [
            pane.replace("second row", "second"),
            pane.replace("second row", "second row and more"),
            pane.replace("\x1b[1m", ""),
            format!(" {pane}"),
            format!("{pane}\n  ❯ 1. Yes"),
        ] {
            assert_eq!(draft.read(&other), None, "{other:?}");
        }
        let token = "[Pasted text #1 +1 lines]";
        let chip = pane.replace("the notice\n  second row", token);
        assert_eq!(draft.read(&chip), Some(Shown::Chip(token.to_owned())));
        assert_eq!(draft.read(&chip.replace("+1", "+2")), None);
        let marks = Draft::new(CLAUDE.model, CLAUDE.chip, "the notice\nseco\u{308}nd row");
        assert_eq!(marks.read(&pane.replace("second", "secönd")), None);
    }

    #[test]
    fn a_fresh_paste_matches_every_recorded_inline_draft() {
        for (drawing, (name, frame, payload)) in inline() {
            let draft = Draft::new(drawing.model, drawing.chip, payload);
            assert_eq!(draft.read(frame), Some(Shown::Text), "{name}");
        }
    }

    #[test]
    fn every_recorded_composer_proves_its_payload_and_no_other_text() {
        for (drawing, (name, frame, payload)) in inline() {
            assert_eq!(shown(frame, drawing, payload), Some(Shown::Text), "{name}");
            let (head, tail) = payload.split_once('\n').expect("a second line");
            for (edit, other) in [
                ("cut short", payload[..payload.len() - 1].to_owned()),
                ("a character more", format!("{payload}.")),
                ("a line more", format!("{payload}\n")),
                ("a character before", format!("I{payload}")),
                ("a line before", format!("\n{payload}")),
                ("a blank line between", format!("{head}\n\n{tail}")),
                ("no text", String::new()),
            ] {
                assert_eq!(shown(frame, drawing, &other), None, "{name}: {edit}");
            }
            // A long first word would wrap there by itself.
            let word = tail.split(' ').next().unwrap_or_default();
            let joined = format!("{head} {tail}");
            if word.chars().count() < 60 {
                assert_eq!(shown(frame, drawing, &joined), None, "{name}: one line");
            }
            let unmodelled = Drawing {
                model: InputModel::Unmodelled,
                ..drawing
            };
            assert_eq!(shown(frame, unmodelled, payload), None, "{name}");
        }
    }

    #[test]
    fn a_soft_wrap_needs_the_panes_columns_and_a_piece_that_does_not_fit() {
        for (drawing, (name, frame, payload)) in inline() {
            for columns in [None, Some(0), Some(200)] {
                let wide = Drawing { columns, ..drawing };
                let unwrapped = ["blank", "lead"].iter().any(|kind| name.ends_with(kind));
                let seen = shown(frame, wide, payload);
                assert_eq!(seen.is_some(), unwrapped, "{name} at {columns:?}");
            }
        }
    }

    #[test]
    fn a_row_break_is_a_wrap_only_where_the_harness_makes_one() {
        let rows = |rows: &[&str]| rows.iter().map(|row| (*row).to_owned()).collect::<Vec<_>>();
        let codex = (InputModel::StyleDelimited, Some(10));
        let claude = (InputModel::BorderDelimited, Some(10));
        for (drawn, payload, by_codex, by_claude) in [
            // The edge is ten cells: a word that fits makes the break a newline.
            (&["aaaa bbbb", "cc"][..], "aaaa bbbb cc", true, true),
            (&["aaaa bb", "cc"][..], "aaaa bb cc", false, false),
            (&["aaaa bb", "ccc"][..], "aaaa bb ccc", true, true),
            (&["aaaa bbb", "c"][..], "aaaa bbb c", false, false),
            (&["aaaa bbbbb", "c"][..], "aaaa bbbbb c", true, true),
            // Blanks at the break are not drawn, at a row's start they are.
            (&["aaaa bbbb", "cc"][..], "aaaa bbbb  cc", true, true),
            (&["aaaa bbbb", " cc"][..], "aaaa bbbb  cc", false, false),
            // A word longer than a row is cut at its edge only.
            (&["aaaaaaaaaa", "aa"][..], "aaaaaaaaaaaa", true, true),
            (&["aaaaaaaaa", "aaa"][..], "aaaaaaaaaaaa", false, false),
            // Codex breaks inside a word after a hyphen or a slash.
            (&["aaaa bbb-", "ccc dd"][..], "aaaa bbb-ccc dd", true, false),
            (&["aaaa bbb/", "c/d"][..], "aaaa bbb/c/d", true, false),
            (&["aaaa b-", "cc-d"][..], "aaaa b-cc-d", false, false),
            (&["aaaa bbb.", "ccc"][..], "aaaa bbb.ccc", false, false),
            (&["aaaa", "bb-ccccc"][..], "aaaa bb-ccccc", false, true),
            // Two cells do not fit into the last one.
            (&["aaaaaaaaa", "日"][..], "aaaaaaaaa日", true, true),
            (&["aaaaaaaa", "日"][..], "aaaaaaaa日", false, false),
            (&["", "aa"][..], " aa", false, false),
        ] {
            let drawn = rows(drawn);
            assert_eq!(spells(&drawn, payload, codex), by_codex, "codex {drawn:?}");
            assert_eq!(
                spells(&drawn, payload, claude),
                by_claude,
                "claude {drawn:?}"
            );
            assert!(!spells(&drawn, payload, (InputModel::StyleDelimited, None)));
            assert!(spells(
                &drawn,
                &drawn.join("\n"),
                (InputModel::StyleDelimited, None)
            ));
        }
    }

    #[test]
    fn a_lone_chip_stands_for_the_payload_its_harness_counts() {
        let (_, codex, pasted) = recorded!("codex-limit");
        let chip = format!("[Pasted Content {} chars]", pasted.chars().count());
        assert_eq!(shown(codex, CODEX, pasted), Some(Shown::Chip(chip)));
        assert_eq!(shown(codex, CODEX, &format!("{pasted}x")), None);
        let claude = include_str!(
            "../../../tests/fixtures/harness-state/claude-voice-paste-hint-2.1.332-199x38.esc"
        );
        let pasted = vec!["line"; 26].join("\n");
        let drawing = Drawing {
            columns: Some(199),
            ..CLAUDE
        };
        let chip = "[Pasted text #8 +25 lines]".to_owned();
        assert_eq!(shown(claude, drawing, &pasted), Some(Shown::Chip(chip)));
        assert_eq!(shown(claude, drawing, &format!("{pasted}\n")), None);
        // Without a measured chip form a chip proves nothing.
        for (frame, drawing) in [(codex, CODEX), (claude, drawing)] {
            for payload in [pasted.as_str(), recorded!("codex-limit").2] {
                let strict = Drawing {
                    chip: PasteChip::None,
                    ..drawing
                };
                assert_eq!(shown(frame, strict, payload), None);
            }
        }
    }

    #[test]
    fn a_client_can_compose_a_symbol_in_text_that_quotes_a_chip() {
        let (_, frame, pasted) = recorded!("claude-lead");
        for text in ["10 k\u{2126}", "quote [Pasted text #1] 10 k\u{2126}"] {
            let payload = pasted.replace("indented row", text);
            let visible = frame.replace("indented row", &text.replace('\u{2126}', "\u{3a9}"));
            let draft = Draft::new(CLAUDE.model, CLAUDE.chip, &payload);
            assert_eq!(draft.read(&visible), Some(Shown::Text));
        }
    }

    #[test]
    fn composing_an_accent_cannot_excuse_words_beside_a_chip() {
        let (_, frame, pasted) = recorded!("codex-limit");
        let text = format!("{pasted}\u{301}");
        let draft = Draft::new(CODEX.model, CODEX.chip, &text);
        let token = format!("[Pasted Content {} chars]", text.chars().count());
        let old = format!("[Pasted Content {} chars]", pasted.chars().count());
        let own = frame.replace(&old, &token);
        assert!(matches!(draft.read(&own), Some(Shown::Chip(_))));
        for foreign in [
            format!("{token} later"),
            format!("{token}\n  later"),
            format!("earlier {token}"),
        ] {
            assert_eq!(draft.read(&own.replace(&token, &foreign)), None);
        }
    }

    #[test]
    fn a_chip_beside_anything_else_proves_nothing() {
        let (_, frame, pasted) = recorded!("codex-limit");
        let chip = format!("[Pasted Content {} chars]", pasted.chars().count());
        assert!(frame.contains(&chip));
        for beside in [
            format!("I h{chip}"),
            format!("{chip}it"),
            format!("{chip} {chip}"),
            format!("{chip}{chip}"),
            format!("{chip}\n  and a second line"),
        ] {
            let mixed = frame.replacen(&chip, &beside, 1);
            assert_eq!(shown(&mixed, CODEX, pasted), None, "{beside}");
        }
    }

    /// A recorded box, and the payload of every `long` one of them. Provenance:
    /// tests/fixtures/own-enter/README.md.
    macro_rules! own_enter {
        ($name:literal) => {
            include_str!(concat!("../../../tests/fixtures/own-enter/", $name, ".esc"))
        };
    }
    const LONG: &str = include_str!("../../../tests/fixtures/own-enter/long.txt");

    /// In a narrow pane a client breaks its chip at its blanks, on as many rows
    /// as it needs. All rows together are the one chip.
    #[test]
    fn a_chip_on_several_rows_is_the_own_paste_only_alone_and_with_its_count() {
        let claude = (CLAUDE, ("+30", "+29"));
        let codex = (CODEX, ("2207", "2206"));
        for ((drawing, (count, other)), frame) in [
            (claude, own_enter!("claude-long-narrow")),
            (claude, own_enter!("claude-long-slim")),
            (codex, own_enter!("codex-long-narrow")),
            (codex, own_enter!("codex-long-slim")),
        ] {
            let draft = Draft::new(drawing.model, drawing.chip, LONG);
            assert!(matches!(draft.read(frame), Some(Shown::Chip(_))), "{frame}");
            let foreign = frame.replace(count, other);
            assert_ne!(foreign, frame, "setup: another count");
            assert_eq!(draft.read(&foreign), None, "{foreign}");
            // A client redraws an accent, so such a text may differ from the
            // box. The chip of another paste is no such text, even where a row
            // ends inside its first words.
            let accent = Draft::new(drawing.model, drawing.chip, "cafe\u{301}\nand a row");
            assert_eq!(accent.read(frame), None, "{frame}");
            // The proof of a later recovery stays stricter.
            assert_eq!(shown(frame, drawing, LONG), None, "{frame}");
        }
        // A person typed a word, pasted a second text or typed a line break.
        for (drawing, frame) in [
            (CLAUDE, own_enter!("claude-long-narrow-words")),
            (CLAUDE, own_enter!("claude-long-narrow-two")),
            (CLAUDE, own_enter!("claude-long-narrow-break")),
            (CODEX, own_enter!("codex-long-narrow-words")),
            (CODEX, own_enter!("codex-long-narrow-two")),
            (CODEX, own_enter!("codex-long-narrow-break")),
        ] {
            let draft = Draft::new(drawing.model, drawing.chip, LONG);
            assert_eq!(draft.read(frame), None, "{frame}");
        }
    }

    /// Nobody has measured how Muse breaks its chip. It counts on one row only.
    #[test]
    fn a_muse_chip_on_several_rows_proves_nothing() {
        let muse = Draft::new(CLAUDE.model, PasteChip::None, LONG);
        let wrapped = own_enter!("claude-long-narrow")
            .replace("text #1 +30", "Content 2207")
            .replace("lines]", "chars]");
        let row = wrapped.replace("2207\n  chars]", "2207 chars]");
        assert_ne!(row, wrapped, "setup: the chip stands on two rows");
        assert!(matches!(muse.read(&row), Some(Shown::Chip(_))), "{row}");
        assert_eq!(muse.read(&wrapped), None, "{wrapped}");
    }

    /// codex-cli 0.174.0 between its two rules: one typed line codex wrapped at
    /// two widths, and one paste it drew as a chip. Provenance:
    /// tests/fixtures/codex-composer/README.md.
    #[test]
    fn a_payload_between_the_rules_of_a_codex_box_is_proved_and_nothing_else_is() {
        let typed = "please review the composer detector in the delivery path and report every \
                     row it counts as content, including the footer rows below the box, before \
                     you change anything in the parser or its fixtures so that the cause is shown \
                     on a recorded frame first";
        let pasted = "x register this payload and then wait ".repeat(40);
        let wrapped = |columns, frame| {
            let drawing = Drawing {
                columns: Some(columns),
                ..CODEX
            };
            assert_eq!(shown(frame, drawing, typed), Some(Shown::Text), "{columns}");
            assert_eq!(
                shown(frame, drawing, &format!("{typed}.")),
                None,
                "{columns}"
            );
        };
        wrapped(
            80,
            include_str!(
                "../../../tests/fixtures/codex-composer/codex-typed-wrapped-0.174.0-80x30.esc"
            ),
        );
        wrapped(
            52,
            include_str!(
                "../../../tests/fixtures/codex-composer/codex-typed-wrapped-0.174.0-52x30.esc"
            ),
        );
        let chip = include_str!(
            "../../../tests/fixtures/codex-composer/codex-working-draft-0.174.0-80x30.esc"
        );
        assert_eq!(
            shown(chip, CODEX, &pasted),
            Some(Shown::Chip("[Pasted Content 1520 chars]".to_owned()))
        );
        assert_eq!(shown(chip, CODEX, &format!("{pasted}x")), None);
    }

    /// Hand-counted rows: a word that no longer fits beside the row wraps,
    /// a word wider than the box is cut at its edge, a line break starts a
    /// row, and a box under one column counts as one.
    #[test]
    fn the_rows_a_payload_needs_wrap_at_blanks_and_cut_long_words() {
        let long = "a".repeat(25);
        for (payload, edge, rows) in [
            ("", 10, 1),
            ("abc def", 10, 1),
            ("abcd fghij", 10, 2),
            ("abcde fghij", 10, 2),
            ("a\nb", 10, 2),
            (long.as_str(), 10, 3),
            ("ab", 0, 3),
        ] {
            assert_eq!(
                super::rows_needed(payload, InputModel::StyleDelimited, edge),
                rows,
                "{payload:?} at {edge}"
            );
        }
    }
}
