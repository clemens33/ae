//! The input-region sensor: what is in a TUI's input box right now.
//!
//! Ported from `ae`'s `_sgr_parse`, `_input_region_prompt_seg`,
//! `_input_region_content_end`, `_input_region_is_border` and
//! `_input_region_occupied` — the pane-reading half of the delivery path, and
//! the half where every shipped delivery bug lived. Nothing here runs tmux:
//! it takes a capture and answers a question about it, so the whole model is
//! unit-testable against recorded frames.

use std::borrow::Cow;
use std::collections::BTreeSet;

pub(crate) use crate::harness_state::is_braille;
use crate::harness_state::{CLAUDE_HINTS, Hint, composer_segments, ruled_end};
use crate::tool::{Composed, ComposerAnchor, DialogFooter, DialogSig, InputModel, NamedDialog};

use crate::sgr::plain_rows;
pub(crate) use crate::sgr::plain_text;
pub use crate::sgr::{Fg, Segment, parse};

/// What the sensor read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occupancy {
    /// Real typed or staged content sits in the input box.
    Occupied,
    /// A bare ornament, a dim placeholder suggestion only, or one of claude's
    /// measured placeholders alone ([`claude_hint`]), drawn as claude draws it.
    Idle,
    /// No live prompt in view, or nothing to read.
    Unreadable,
}

/// Where the input box ENDS, and how that row is recognised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopAt {
    /// claude: the box's bottom border — a row whose printable content is
    /// ENTIRELY U+2500 and which spans the full width of the region.
    Border,
    /// codex, whose footer follows the box: the lower rule of a ruled box
    /// ([`ruled_end`], 0.174.0), else the LAST blank row below the prompt (the
    /// separator above the model/path footer).
    Footer,
}

/// The live prompt found in a parsed region.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Prompt {
    /// Index into the segments.
    index: usize,
    /// That segment's text from the ornament onward.
    tail: String,
    /// Which ornament matched, so a multi-ornament tool strips its own anchor.
    ornament: &'static str,
}

/// Prefer column zero for Claude and Muse: an indented ornament can be a
/// continuation row or status line. Keep the indented fallback for selection
/// panels: after Enter their text must still trigger the human prompt check.
/// Codex draws a styled ornament at the first non-blank run.
///
/// Search from the bottom: a transcript echo of an already-submitted turn
/// sits ABOVE the live box on every captured frame. Take the lowest match
/// within each pass. `prompt` (the occupancy read) and
/// `notice::reconstruct` (the notice proof) both select through this one rule,
/// so selection can no longer drift between two loops. `live_only` stays a
/// per-caller strictness choice — the occupancy read asks for its styling
/// filter, the notice proof does not (see `reconstruct`'s comment) — so on a
/// frame where a styled echo sits above a differently-styled composer they may
/// name different ROWS, by that documented choice and never by disagreement
/// about the rule. Returns the row's line index and the matched ornament.
pub(super) fn composer_row(
    segments: &[Segment],
    live_only: bool,
    ornaments: &[&'static str],
) -> Option<(usize, &'static str)> {
    find_ornament(segments, live_only, ornaments, true)
        .or_else(|| find_ornament(segments, live_only, ornaments, false))
}

/// An SGR change can put the indent in a separate run.
fn at_margin(segments: &[Segment], index: usize) -> bool {
    let run = &segments[index];
    !run.text.starts_with(is_space) && (index == 0 || segments[index - 1].line != run.line)
}

fn find_ornament(
    segments: &[Segment],
    live_only: bool,
    ornaments: &[&'static str],
    margin_only: bool,
) -> Option<(usize, &'static str)> {
    let last = segments.last()?;
    for line in (0..=last.line).rev() {
        let Some(index) = segments
            .iter()
            .position(|seg| seg.line == line && !is_blank(&seg.text))
        else {
            continue;
        };
        let run = &segments[index];
        let tail = run.text.trim_start_matches(is_space);
        for ornament in ornaments {
            if !tail.starts_with(ornament) {
                continue;
            }
            if margin_only && *ornament != "›" && !at_margin(segments, index) {
                continue;
            }
            if live_only && (!run.bold || run.dim) {
                continue;
            }
            return Some((line, *ornament));
        }
    }
    None
}

/// Find the live input prompt — `_input_region_prompt_seg`.
fn prompt(segments: &[Segment], live_only: bool, ornaments: &[&'static str]) -> Option<Prompt> {
    let (line, ornament) = composer_row(segments, live_only, ornaments)?;
    let index = segments
        .iter()
        .position(|seg| seg.line == line && !is_blank(&seg.text))?;
    Some(Prompt {
        index,
        tail: segments[index].text.trim_start_matches(is_space).to_owned(),
        ornament,
    })
}

/// A row can disprove a rule's span by its cell starts alone. Count a wide
/// glyph once, as before. Marks, skin tones and joined emoji parts share
/// their base cell. A stray joiner must never hide ordinary ASCII text.
fn cell_starts(row: &str) -> usize {
    let mut starts = 0;
    let mut joined = false;
    for ch in row.chars() {
        if ch == '\u{200d}' {
            joined = true;
        } else if crate::event_text::terminal_cell_width(ch) != 0
            && !matches!(ch, '\u{1f3fb}'..='\u{1f3ff}')
        {
            if !joined || ch.is_ascii() {
                starts += 1;
            }
            joined = false;
        }
    }
    starts
}

/// Claude indents continuation rows. A plain rule in column zero matching the
/// one immediately above the prompt therefore closes the box even if a Hindi
/// line or a status row elsewhere looks wider. A wrapped border occupies
/// several adjacent rows in a non-joined capture. Treat the last run as one
/// border only when its height matches the one above the prompt.
/// Without a pair, keep the screen-wide veto.
fn drawn_border(rows: &[String], prompt_line: usize) -> Option<usize> {
    let rule = rows
        .iter()
        .filter(|row| !row.is_empty() && row.chars().all(|ch| ch == '─'))
        .max_by_key(|row| row.len())?;
    if prompt_line > 0 && &rows[prompt_line - 1] == rule {
        let last = rows.iter().rposition(|row| row == rule)?;
        let height = |end: usize| {
            rows[..end]
                .iter()
                .rev()
                .take_while(|row| *row == rule)
                .count()
        };
        let lower = height(last + 1);
        return (last > prompt_line).then_some(if lower == height(prompt_line) {
            last + 1 - lower
        } else {
            last
        });
    }
    let width = rule.chars().count();
    let mut overcounted = false;
    for row in rows {
        if row.chars().count() > width {
            if cell_starts(row) > width {
                return None;
            }
            overcounted = true;
        }
    }
    let mut lower = rows
        .iter()
        .enumerate()
        .skip(prompt_line + 1)
        .filter_map(|(line, row)| (row == rule).then_some(line));
    // When the scalar count overflows the rule, only the LAST matching rule
    // can close the box. A pasted rule could precede more unsent text.
    if overcounted {
        lower.next_back()
    } else {
        lower.next()
    }
}

/// Where the input box ends — `_input_region_content_end`.
fn content_end(segments: &[Segment], prompt_line: usize, stop_at: StopAt) -> usize {
    let Some(last) = segments.last() else {
        return 0;
    };
    let mut end = last.line + 1;
    // A border must be judged on the WHOLE row, never on its first cell.
    let mut rows: Vec<String> = vec![String::new(); end];
    for seg in segments {
        if let Some(row) = rows.get_mut(seg.line) {
            row.push_str(&seg.text);
        }
    }
    let border = drawn_border(&rows, prompt_line);
    let mut nonblank = vec![false; end];
    for seg in segments {
        if seg.line <= prompt_line || seg.line >= end {
            continue;
        }
        // A row of braille dots alone is furniture — codex's idle starfield
        // paints its blank separator above the footer — so it still ends the
        // box.
        if is_furniture(&seg.text) {
            continue;
        }
        if let Some(flag) = nonblank.get_mut(seg.line) {
            *flag = true;
        }
        if stop_at == StopAt::Border
            && (border == Some(seg.line)
                || crate::harness_state::claude_scroll_border(trim_posix(&rows[seg.line]), '↓'))
        {
            end = seg.line;
        }
    }
    if stop_at == StopAt::Footer {
        // A ruled box has no blank row under it, and a blank row inside it is a
        // row of the draft. Voice mode moves the upper rule above its strip.
        if let Some(lower) =
            ruled_end(&rows, prompt_line).or_else(|| voice_ruled_end(&rows, prompt_line))
        {
            return lower;
        }
        // The LAST blank row below the prompt — codex's separator above the
        // footer.
        for line in ((prompt_line + 1)..end).rev() {
            if !nonblank[line] {
                end = line;
                break;
            }
        }
    }
    end
}

/// The lower rule of a ruled codex box whose VOICE strip sits between its
/// upper rule and the prompt. While voice is on, codex draws, inside the box,
/// the strip's status row, its meter row when animations are on, and one blank
/// row before the textarea (`tui/src/bottom_pane/voice_strip.rs`,
/// `chat_composer/composer_layout.rs` at `rust-v0.174.0`), so the upper rule is
/// no longer the row on the prompt and [`ruled_end`] alone would lose the box,
/// reading the lower rule and the footer as a draft. The strip is at most two
/// rows high and its status row is the anchor: a row between the status row and
/// the blank is the meter row by position, whatever it says or where it starts.
/// The strip rows are read above the prompt only and are never content; the box
/// ends at the rule [`ruled_end`] pairs with the upper rule, which must lie
/// under the prompt. `None` without the whole block.
fn voice_ruled_end(rows: &[String], prompt_line: usize) -> Option<usize> {
    let blank = prompt_line.checked_sub(1)?;
    if !is_furniture(rows.get(blank)?) {
        return None;
    }
    let mut line = blank.checked_sub(1)?;
    if !voice_status_row(rows.get(line)?) {
        if is_furniture(rows.get(line)?) {
            return None;
        }
        line = line.checked_sub(1)?;
        if !voice_status_row(rows.get(line)?) {
            return None;
        }
    }
    ruled_end(rows, line).filter(|&lower| lower > prompt_line)
}

/// The voice strip's status row: the word `voice` at column 1, the strip's
/// one-column inset, whatever marker, activity and controls follow it or the
/// width dropped of them. A restored image label starts at column 2.
fn voice_status_row(row: &str) -> bool {
    row.strip_prefix(" voice")
        .is_some_and(|rest| rest.starts_with(is_space))
}

/// What the live composer holds.
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts of one box read, each set where it is proved: boxed, fenced, queued, clipped"
)]
struct Gathered {
    /// The box's content, its placeholder excluded.
    text: String,
    /// The rows content cells sit on.
    rows: BTreeSet<usize>,
    /// Whether the row is inside a DRAWN box: codex's live style proves it;
    /// claude and muse need a rule directly above the row and the bottom
    /// border below it, which a transcript echo of the same text never has.
    boxed: bool,
    /// The first half of `boxed`: the live prompt row sits directly under a
    /// rule (codex's live style proves it outright).
    fenced: bool,
    /// The row the box ENDS at ([`content_end`]): codex's footer sits below it.
    end: usize,
    /// The box holds claude's queued-messages hint and nothing else
    /// ([`claude_hint`]): the turn ae sent is in claude's queue, not a draft.
    queued: bool,
    /// The box is scrolled past its first row ([`scrolled_above`]) or its last
    /// (a lower [`scroll_row`]): what it shows is a clipped part of a draft, so
    /// it is occupied whatever shows, and no reader may take its text for the
    /// whole box.
    clipped: bool,
}

impl Gathered {
    fn push(&mut self, text: &str, line: usize) {
        if !squeezed(text).is_empty() {
            self.rows.insert(line);
        }
        self.text.push_str(text);
    }
}

/// Narrow Codex side chats lose their footer label and clip the hint.
/// The hint survives a tab rename. The main thread also starts with "› Ask".
fn codex_side_chat(screen: &str, composer: usize, end: usize, empty: bool) -> bool {
    let hint = screen.lines().nth(composer).unwrap_or_default();
    (empty && hint.starts_with("› Ask a ") && "› Ask a follow-up question".starts_with(hint))
        || screen
            .lines()
            .skip(end)
            .any(|row| row.contains("Side from main thread"))
}

/// After a crash a selection panel can replace the bottom rule of an old
/// empty box. Claude also draws an indented arrow in a custom status line,
/// above its mode row.
fn selection_below(segments: &[Segment], end: usize) -> bool {
    let screen = plain_rows(segments);
    let footer = screen.trim_end().lines().next_back().unwrap_or_default();
    let mode = footer.trim_start();
    if mode.starts_with(['⏵', '⏸']) || mode.starts_with("-- ") {
        return false;
    }
    screen
        .lines()
        .skip(end + 1)
        .any(|row| row.starts_with(' ') && row.trim_start().starts_with('❯'))
}

/// Gather everything the LIVE composer holds, or `None` when the frame names no
/// live prompt ae can read. The ONE owner of "what the box contains": occupancy,
/// the staged-chip question and the pasted-text proof all read it, so a later
/// change to what counts as content cannot make one of them drift.
fn gather(segments: &[Segment], model: InputModel) -> Option<Gathered> {
    match model {
        InputModel::StyleDelimited => {
            let screen = plain_rows(segments);
            if crate::harness_state::codex_service_wait(&screen) {
                return None;
            }
            // The live prompt is the bottom-most row whose first non-blank cell
            // is `›` in BOLD-and-NOT-DIM state; a submitted transcript echo is
            // the same ornament bold AND dim.
            let found = prompt(segments, true, &["›"])?;
            let composer = segments[found.index].line;
            let end = content_end(segments, composer, StopAt::Footer);
            // Content is everything after the ANCHOR ornament only.
            let mut gathered = Gathered {
                text: String::new(),
                rows: BTreeSet::new(),
                boxed: true,
                fenced: true,
                end,
                queued: false,
                clipped: false,
            };
            gathered.push(&after_first(&found.tail, '›'), composer);
            for seg in &segments[found.index + 1..] {
                if seg.line >= end {
                    break;
                }
                if seg.dim {
                    continue; // the placeholder suggestion, not user content
                }
                gathered.push(&seg.text, seg.line);
            }
            if codex_side_chat(&screen, composer, end, gathered.rows.is_empty()) {
                return None;
            }
            Some(gathered)
        }
        InputModel::BorderDelimited => {
            // STRUCTURE, because styling cannot identify claude's live prompt:
            // the submitted echo, the idle prompt and the mid-generation prompt
            // differ in colour and NONE of them is SGR-dim.
            if let Some(clipped) = scrolled_above(segments) {
                return Some(clipped);
            }
            let found = prompt(segments, false, &["❯", ">", "▌"])?;
            let composer = segments[found.index].line;
            let end = content_end(segments, composer, StopAt::Border);
            // The placeholder a border-delimited TUI shows in an EMPTY composer
            // is chrome, not a draft: Muse paints its rotating tip in the SAME
            // foreground as the box's own rule (live capture 2026-09-16:
            // truecolour 103;108;116), while typed text is the primary
            // foreground and a staged chip is BOLD. The rule is the reference,
            // read from THIS frame, so a theme change moves both together.
            let chrome = segments
                .iter()
                .find(|seg| seg.line == end && !is_blank(&seg.text))
                .and_then(|seg| seg.fg);
            let fenced = composer.checked_sub(1).is_some_and(|above| {
                let drawn = row_text(segments, above);
                let row = trim_posix(&drawn);
                (row.starts_with('─') && row.ends_with('─')) || titled(segments, above)
            });
            let mut gathered = Gathered {
                text: String::new(),
                rows: BTreeSet::new(),
                boxed: fenced && segments.last().is_some_and(|last| end <= last.line),
                fenced,
                end,
                queued: false,
                clipped: scroll_row(segments, end, '↓'),
            };
            gathered.push(
                found
                    .tail
                    .strip_prefix(found.ornament)
                    .unwrap_or(&found.tail),
                composer,
            );
            // Continuation rows of a multiline draft sit BELOW the prompt row,
            // including below the edit cursor, and are real unsent input. Only
            // the composer row itself can carry a placeholder.
            for seg in &segments[found.index + 1..] {
                if seg.line >= end {
                    break;
                }
                if seg.line == composer && !seg.bold && seg.fg.is_some() && seg.fg == chrome {
                    continue;
                }
                gathered.push(&seg.text, seg.line);
            }
            // claude's own hint in an EMPTY box is chrome, never a draft.
            if let Some(hint) = claude_hint(segments, &found, end) {
                gathered.text.clear();
                gathered.rows.clear();
                gathered.queued = hint.queued;
            }
            // An indented selection can prove text, never an empty box.
            if gathered.rows.is_empty()
                && (!at_margin(segments, found.index) || selection_below(segments, end))
            {
                return None;
            }
            Some(gathered)
        }
        // No grammar for this box: ae read NOTHING, so it claims nothing. Idle
        // would be a claim it cannot honour. The callers that decide whether a
        // paste may proceed short-circuit unmodelled BEFORE this
        // (`input_busy`, `still_staged`), and the one caller left
        // (`prove_notice`'s occupancy read) fails closed on the unreadable
        // verdict.
        InputModel::Unmodelled => None,
    }
}

/// A Claude box scrolled past its first row (Claude Code 2.1.336 and 2.1.337,
/// measured): the `❯` row is hidden above the `─── ↑ N more ───` border, so the
/// rows below that border are a clipped draft. They read as content, so the box
/// is occupied; the box is never `boxed` or `fenced`, so no proof can claim an
/// exact payload from the rows it shows. `None` when no such border sits below
/// the last `❯` row.
fn scrolled_above(segments: &[Segment]) -> Option<Gathered> {
    let last = segments.last()?.line;
    let border = (0..=last)
        .rev()
        .find(|&line| scroll_row(segments, line, '↑'))?;
    // Only a `❯` row a plain rule fences is a live prompt below the border: a
    // draft row that starts with `❯` keeps the box clipped.
    let fenced = |line: usize| {
        line.checked_sub(1).is_some_and(|above| {
            crate::harness_state::claude_border(trim_posix(&row_text(segments, above)))
                || titled(segments, above)
        })
    };
    if find_ornament(segments, false, &["❯"], true)
        .is_some_and(|(line, _)| line > border && fenced(line))
    {
        return None;
    }
    let end = content_end(segments, border, StopAt::Border);
    let mut gathered = Gathered {
        text: String::new(),
        rows: BTreeSet::new(),
        boxed: false,
        fenced: false,
        end,
        queued: false,
        clipped: true,
    };
    for seg in segments
        .iter()
        .filter(|seg| seg.line > border && seg.line < end)
    {
        gathered.push(&seg.text, seg.line);
    }
    Some(gathered)
}

/// Whether row `above` of `segments` is the titled upper rule of the Claude box
/// under it ([`crate::harness_state::claude_title_rule`]). The lower rule is the
/// next plain one, even when a wider status row hides it from [`content_end`].
fn titled(segments: &[Segment], above: usize) -> bool {
    let last = segments.last().map_or(0, |seg| seg.line);
    (above + 1..=last)
        .map(|line| row_text(segments, line))
        .find(|row| crate::harness_state::claude_border(trim_posix(row)))
        .is_some_and(|lower| {
            crate::harness_state::claude_title_rule(&row_text(segments, above), &lower)
        })
}

/// Whether the live Claude box in `segments` shows only a clipped part of its
/// draft ([`Gathered::clipped`]): the refusal every exact-payload proof shares,
/// because the rows a scrolled box hides may hold more than the rows it shows.
pub(crate) fn clipped(segments: &[Segment]) -> bool {
    gather(segments, InputModel::BorderDelimited).is_some_and(|found| found.clipped)
}

/// Whether row `line` of `segments` is claude's scrolled box border with
/// `arrow` ([`crate::harness_state::claude_scroll_border`]).
fn scroll_row(segments: &[Segment], line: usize, arrow: char) -> bool {
    crate::harness_state::claude_scroll_border(trim_posix(&row_text(segments, line)), arrow)
}

/// The text of row `line` of `segments`, its runs joined.
fn row_text(segments: &[Segment], line: usize) -> String {
    segments
        .iter()
        .filter(|seg| seg.line == line)
        .map(|seg| seg.text.as_str())
        .collect()
}

/// Whether the box holds claude's own placeholder and nothing else: the ONE
/// definition of "the hint is chrome, not a draft".
///
/// Both halves must hold. The row's text is exactly one measured string, and
/// its cells carry the measured rendering: claude paints the cursor cell over
/// the first character (inverse, or dim when no cursor is drawn) and every
/// cell after it in SGR 2. Typed text is never dim, so the same words a person
/// typed fail the second half and stay a draft, however the cursor sits. The
/// hint sits on the prompt row alone: a second row, or anything beside it, is
/// a draft too. Wrapped hints on a very narrow pane stay unread as hints.
fn claude_hint(segments: &[Segment], found: &Prompt, end: usize) -> Option<&'static Hint> {
    let line = segments.get(found.index)?.line;
    let mut text = String::new();
    // One entry per cell that is not a space, in reading order.
    let mut inked: Vec<&Segment> = Vec::new();
    for (offset, seg) in segments[found.index..].iter().enumerate() {
        if seg.line >= end {
            break;
        }
        let part = if offset == 0 {
            found
                .tail
                .strip_prefix(found.ornament)
                .unwrap_or(&found.tail)
        } else {
            seg.text.as_str()
        };
        if seg.line != line && !squeezed(part).is_empty() {
            return None;
        }
        for ch in part.chars() {
            if is_space(ch) || ch == '\u{a0}' {
                text.push(' ');
            } else {
                text.push(ch);
                inked.push(seg);
            }
        }
    }
    let hint = CLAUDE_HINTS
        .iter()
        .find(|hint| hint.text == text.trim_matches(' '))?;
    let (cursor, rest) = inked.split_first()?;
    let drawn = !cursor.bold && (cursor.dim || cursor.inverse);
    let dimmed = rest.iter().all(|seg| seg.dim && !seg.bold);
    (drawn && dimmed).then_some(hint)
}

/// One reading of the input box: the verdict, and how much content decided it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// What the box holds.
    pub occupancy: Occupancy,
    /// Content cells: every cell but blanks and braille.
    pub cells: usize,
    /// The rows those cells sit on.
    pub rows: usize,
}

/// Read `region` as `tool`'s input box — `_input_region_occupied`.
#[must_use]
pub fn read(region: &str, model: InputModel) -> Reading {
    let found = if region.is_empty() {
        None
    } else {
        gather(&composer_segments(region, model).0, model)
    };
    match found {
        Some(found) => {
            let cells = squeezed(&found.text).chars().count();
            Reading {
                occupancy: if cells == 0 && !found.clipped {
                    Occupancy::Idle
                } else {
                    Occupancy::Occupied
                },
                cells,
                rows: found.rows.len(),
            }
        }
        None => Reading {
            occupancy: Occupancy::Unreadable,
            cells: 0,
            rows: 0,
        },
    }
}

/// The text `region`'s input box holds, its placeholder excluded, or `None`
/// when no box can be read or the box shows only a clipped part of its draft
/// ([`scrolled_above`]): the same box [`read`] judges. Two equal answers in a
/// row say that the box has stopped changing.
#[must_use]
pub fn content(region: &str, model: InputModel) -> Option<String> {
    if region.is_empty() {
        return None;
    }
    gather(&composer_segments(region, model).0, model)
        .filter(|found| !found.clipped)
        .map(|found| found.text)
}

/// The verdict alone of [`read`].
#[must_use]
pub fn occupancy(region: &str, model: InputModel) -> Occupancy {
    read(region, model).occupancy
}

/// The rows of the LIVE composer exactly as drawn, from its prompt row to the
/// row before its end: the prompt row without its ornament and the blank beside
/// it, every later row without the same text indent. Also the column the text
/// starts at. `None` when no drawn box can be read, when it holds claude's
/// queued hint, when it shows only a clipped part of its draft, or when a row
/// breaks the indent: such a row is no row of one draft.
pub(super) fn box_rows(
    region: &str,
    model: InputModel,
) -> Option<(usize, Vec<String>, Option<usize>)> {
    let (segments, width) = composer_segments(region, model);
    let found =
        gather(&segments, model).filter(|found| found.boxed && !found.queued && !found.clipped)?;
    let live = match model {
        InputModel::StyleDelimited => prompt(&segments, true, &["›"]),
        InputModel::BorderDelimited => prompt(&segments, false, &["❯", ">", "▌"]),
        InputModel::Unmodelled => None,
    }?;
    let first = segments.get(live.index)?.line;
    let printed = plain_rows(&segments);
    let mut drawn = printed.split('\n').skip(first);
    let row = drawn.next()?;
    let text = row.trim_start_matches(' ');
    let column = row.len() - text.len() + 2;
    let text = text.strip_prefix(live.ornament)?;
    let mut rows = vec![match text.strip_prefix([' ', '\u{a0}']) {
        Some(text) => text.to_owned(),
        None if text.is_empty() => String::new(),
        None => return None,
    }];
    let indent = " ".repeat(column);
    for _ in first + 1..found.end {
        let row = drawn.next().unwrap_or_default();
        rows.push(match row.strip_prefix(indent.as_str()) {
            Some(text) => text.to_owned(),
            None if row.is_empty() => String::new(),
            None => return None,
        });
    }
    Some((column, rows, width))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Extent {
    Full,
    /// Claude shows the end of the draft. Only earlier rows are hidden.
    Suffix,
    Clipped,
    /// The upper rule is missing. Require the complete paste verbatim
    /// apart from blanks and invisible cells.
    LowerRuleOnly,
}

/// In the measured Codex redraw a spacing or combining sign takes no
/// extra tmux column. Count it for placement ONLY. The sign itself must
/// still be in the paste, even inside a dim run (notably Burmese).
fn joined_sign(ch: char) -> bool {
    matches!(ch,
        '\u{93e}'..='\u{940}' | '\u{942}' | '\u{94d}'
        | '\u{982}' | '\u{9bc}' | '\u{9be}' | '\u{9bf}' | '\u{9c7}' | '\u{9cd}'
        | '\u{a3c}' | '\u{a3e}'..='\u{a40}' | '\u{a70}' | '\u{a71}'
        | '\u{a82}' | '\u{abe}' | '\u{ac0}' | '\u{ac1}' | '\u{ac7}' | '\u{acb}' | '\u{acd}'
        | '\u{bbe}' | '\u{bbf}' | '\u{bc6}' | '\u{bca}' | '\u{bcd}'
        | '\u{c02}' | '\u{c3e}' | '\u{c3f}' | '\u{c41}' | '\u{c46}' | '\u{c4b}' | '\u{c4d}'
        | '\u{cbe}' | '\u{cbf}' | '\u{cc1}' | '\u{cc6}' | '\u{ccd}'
        | '\u{d02}' | '\u{d3e}' | '\u{d3f}' | '\u{d4d}'
        | '\u{d82}' | '\u{dca}' | '\u{dcf}' | '\u{dd2}' | '\u{dd9}'
        | '\u{f72}' | '\u{f7f}' | '\u{102c}' | '\u{102f}' | '\u{1031}' | '\u{1032}'
        | '\u{1038}' | '\u{103a}'..='\u{103c}' | '\u{103e}'
        | '\u{17b6}' | '\u{17c2}' | '\u{17d2}' | '\u{a9b4}' | '\u{a9ba}')
}

/// Read the first body row from the same projected segments as the box.
/// Codex can leave part of its hint behind joined glyphs. One mark can
/// expose at most one cell. Advance even for a leftover, including spaces.
/// Once the column is uncertain keep everything from there on.
fn codex_body(segments: &[Segment], line: usize) -> String {
    const HINT: &[u8] = b"  Ask Codex to do anything";
    let mut row = String::new();
    let mut column = 0;
    let mut spare = 0usize;
    let mut beside = false;
    for run in segments.iter().filter(|run| run.line == line) {
        for ch in run.text.chars() {
            if (3..HINT.len()).contains(&column) && joined_sign(ch) && !row.ends_with(' ') {
                spare = spare.saturating_add(1);
                beside = true;
            } else if let Some(&hint) = HINT.get(column) {
                if run.dim
                    && !run.bold
                    && !run.inverse
                    && run.fg.is_none()
                    && beside
                    && spare > 0
                    && ch == char::from(hint)
                {
                    spare -= 1;
                    column += 1;
                    continue;
                }
                beside = false;
                // Only count single cells of the measured scripts and
                // the pane's padding. No estimate for emoji or wide text.
                if ch == ' ' || (column >= 2 && script_base(ch)) {
                    column += 1;
                } else {
                    column = HINT.len();
                }
            }
            row.push(ch);
        }
    }
    row
}

fn script_base(ch: char) -> bool {
    matches!(ch,
        '\u{915}'..='\u{939}' | '\u{995}'..='\u{9b9}' | '\u{a06}' | '\u{a15}'..='\u{a39}'
        | '\u{a95}'..='\u{ab9}' | '\u{b95}'..='\u{bb9}' | '\u{c15}'..='\u{c39}'
        | '\u{c95}'..='\u{cb9}' | '\u{d15}'..='\u{d3a}' | '\u{d7a}'..='\u{d7f}'
        | '\u{d9a}'..='\u{dc6}' | '\u{f00}' | '\u{f0b}' | '\u{f40}'..='\u{f6c}'
        | '\u{1000}'..='\u{1021}' | '\u{1780}'..='\u{17a2}' | '\u{a984}'..='\u{a9b2}')
}

/// The visible draft and what bounds it. A clipped Claude
/// box can witness part of a turn during this paste only. It cannot support
/// the whole-box proof used by recovery.
pub(super) fn visible_rows(frame: &str, model: InputModel) -> Option<(Vec<String>, Extent)> {
    let (segments, _) = composer_segments(frame, model);
    let found = gather(&segments, model)?;
    if found.queued
        || found.rows.is_empty()
        || (model == InputModel::BorderDelimited && found.end > segments.last()?.line)
    {
        return None;
    }
    // A border-delimited box must already have its closing rule. A
    // style-delimited one can show its first row before its footer.
    let first = if found.clipped && model == InputModel::BorderDelimited {
        (0..found.end)
            .rev()
            .find(|&at| scroll_row(&segments, at, '↑'))
            .map(|at| (at + 1, None))
    } else {
        None
    };
    let lower_only = model == InputModel::BorderDelimited && !found.fenced && !found.clipped;
    let (start, ornament) = first.or_else(|| {
        let prompt = match model {
            InputModel::StyleDelimited => prompt(&segments, true, &["›"]),
            InputModel::BorderDelimited => prompt(&segments, false, &["❯", ">", "▌"]),
            InputModel::Unmodelled => None,
        }?;
        // The transcript above a question can echo the entire turn.
        // Without an upper rule require a live prompt at the margin.
        let run = segments.get(prompt.index)?;
        if lower_only
            && (!run.bold
                || run.dim
                || !at_margin(&segments, prompt.index)
                || selection_below(&segments, found.end))
        {
            return None;
        }
        Some((run.line, Some(prompt.ornament)))
    })?;
    let mut rows = Vec::new();
    let mut clipped = found.clipped;
    for at in start..found.end {
        let mut row = if model == InputModel::StyleDelimited && at == start + 1 {
            codex_body(&segments, at)
        } else {
            row_text(&segments, at)
        };
        // Codex marks the top of a scrolled box with a dim arrow
        // in its own run. An arrow in the text is part of the paste.
        if at == start
            && model == InputModel::StyleDelimited
            && segments
                .iter()
                .rev()
                .find(|seg| seg.line == at)
                .is_some_and(|seg| seg.dim && seg.text == "↑")
        {
            row.pop();
            clipped = true;
        }
        let text = if at == start
            && let Some(prefix) = ornament
        {
            let tail = row.trim_start_matches(' ').strip_prefix(prefix)?;
            tail.strip_prefix([' ', '\u{a0}']).unwrap_or(tail)
        } else {
            row.strip_prefix("  ").unwrap_or(&row)
        };
        rows.push(text.trim_end_matches(' ').to_owned());
    }
    let extent = if first.is_some() && !scroll_row(&segments, found.end, '↓') {
        Extent::Suffix
    } else if clipped {
        Extent::Clipped
    } else if lower_only {
        Extent::LowerRuleOnly
    } else {
        Extent::Full
    };
    Some((rows, extent))
}

/// The row, counting from 0, of the LIVE prompt [`box_rows`] reads: for a
/// style-delimited box the bottom-most `›` drawn bold and not dim.
pub(super) fn live_prompt_line(region: &str, model: InputModel) -> Option<usize> {
    let (segments, _) = composer_segments(region, model);
    let live = match model {
        InputModel::StyleDelimited => prompt(&segments, true, &["›"]),
        InputModel::BorderDelimited => prompt(&segments, false, &["❯", ">", "▌"]),
        InputModel::Unmodelled => None,
    }?;
    Some(segments.get(live.index)?.line)
}

/// Whether codex's LIVE box holds its dim `placeholder` and nothing else: on
/// the prompt row `›`, blanks and one dim run that is exactly `placeholder`,
/// and no other ink up to the box's end. A draft of blanks hides the
/// placeholder, so a box that [`occupancy`] reads idle need not be empty
/// (measured: `Ask Codex to do anything`, `codex-working-0.177.4-80x30`).
pub(super) fn placeholder_only(region: &str, placeholder: &str) -> bool {
    let (segments, _) = composer_segments(region, InputModel::StyleDelimited);
    let Some(found) = gather(&segments, InputModel::StyleDelimited) else {
        return false;
    };
    let Some(live) = prompt(&segments, true, &["›"]) else {
        return false;
    };
    let Some(row) = segments.get(live.index).map(|seg| seg.line) else {
        return false;
    };
    let mut dim = Vec::new();
    for seg in segments.iter().skip(live.index + 1) {
        if seg.line >= found.end {
            break;
        }
        if seg.dim {
            dim.push(seg);
        } else if !is_blank(&seg.text) {
            return false;
        }
    }
    is_blank(&after_first(&live.tail, '›'))
        && matches!(dim.as_slice(), [only] if only.line == row && only.text == placeholder)
}

/// The hint claude 2.1.332 draws right-aligned on the row above its box while
/// the box holds a long draft, and not over an empty one (measured, fixtures
/// `tests/fixtures/paste-proof/claude-*.esc`).
const CLAUDE_DRAFT_HINT: &str = "ctrl+g to edit in ";

/// The plain screen of `region` as it reads once the LIVE box is empty: the rows
/// of the box [`box_rows`] reads replaced by `rest`, the one row the harness
/// draws there at rest, and claude's draft hint above the box left out. What the
/// rest of the screen says is unchanged. `None` where [`box_rows`] reads none.
pub(super) fn emptied(region: &str, model: InputModel, rest: &str) -> Option<String> {
    box_rows(region, model)?;
    let (segments, _) = composer_segments(region, model);
    let end = gather(&segments, model)?.end;
    let live = match model {
        InputModel::StyleDelimited => prompt(&segments, true, &["›"]),
        InputModel::BorderDelimited => prompt(&segments, false, &["❯", ">", "▌"]),
        InputModel::Unmodelled => None,
    }?;
    let first = segments.get(live.index)?.line;
    let printed = plain_rows(&segments);
    let rows: Vec<&str> = printed.split('\n').collect();
    // The row above the box's top rule.
    let hint = (model == InputModel::BorderDelimited)
        .then(|| first.checked_sub(2))
        .flatten()
        .filter(|at| {
            rows.get(*at).is_some_and(|row| {
                row.starts_with("  ") && row.trim_start().starts_with(CLAUDE_DRAFT_HINT)
            })
        });
    let above = rows
        .get(..first)?
        .iter()
        .enumerate()
        .filter(|(at, _)| Some(*at) != hint)
        .map(|(_, row)| *row);
    let below = rows.get(end..)?.iter().copied();
    Some(
        above
            .chain(std::iter::once(rest))
            .chain(below)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Does the LIVE composer POSITIVELY hold `pasted` — ae's own paste, unsent?
///
/// The row must sit inside a drawn box (see `Gathered::boxed`), so a
/// transcript echo of the same text is never it, and hold `pasted` cell for
/// cell once blanks and braille are dropped — a wrap only moves cells — or a
/// lone staged chip standing in for it.
#[must_use]
pub fn holds_pasted(region: &str, model: InputModel, pasted: &str) -> bool {
    gather(&composer_segments(region, model).0, model).is_some_and(|found| {
        found.boxed
            && !found.clipped
            && (chip_count(&found.text).is_some() || squeezed(&found.text) == squeezed(pasted))
    })
}

/// Does the composer hold nothing but a staged bracketed-paste chip?
///
/// Muse and codex both spell it `[Pasted Content N chars]`, one BOLD, one
/// unstyled — ae's only way to tell "our paste is sitting unsent" from "a human
/// has a draft". A token plus ANY other text is not this shape.
#[must_use]
pub fn staged_paste(region: &str, model: InputModel) -> bool {
    staged_count(region, model).is_some()
}

pub(super) fn staged_count(region: &str, model: InputModel) -> Option<String> {
    chip_count(&content(region, model)?)
}

/// The count actually drawn, only for a lone bracketed-paste chip.
fn chip_count(text: &str) -> Option<String> {
    // The separator is a regular space in Muse's capture, an NBSP in claude's;
    // a braille dot beside the chip is furniture.
    let normalized: String = text
        .replace('\u{a0}', " ")
        .chars()
        .filter(|ch| !is_braille(*ch))
        .collect();
    let count = trim_posix(&normalized)
        .strip_prefix("[Pasted Content ")?
        .strip_suffix(" chars]")?;
    crate::tmux::is_decimal(count).then(|| count.to_owned())
}

/// Whether a LIVE composer is drawn in `capture` — the guard that keeps a
/// human-only prompt from being read out of a transcript that quotes one.
///
/// A modelled composer answers through its own grammar: the live prompt row
/// found the way occupancy finds it, fenced (`Gathered::fenced`). Not
/// `boxed`: that also wants a matching border below, which can be clipped. An
/// unmodelled composer answers through its composed markers ([`composed_ui`]).
#[must_use]
pub(crate) fn composer_drawn(capture: &str, model: InputModel, composed: Composed) -> bool {
    if model.is_modelled() {
        gather(&composer_segments(capture, model).0, model).is_some_and(|found| found.fenced)
    } else {
        composed_ui(capture, composed)
    }
}

/// Does `capture` show a COMPOSED input carrying one of the bundled markers?
///
/// The BOTTOM-MOST structure owns the answer — a transcript echo or a modal
/// higher on the screen is not the input, the same bottom-most-owner rule
/// [`composer_row`] enforces for the modelled tools. The structure is the
/// spec's [`ComposerAnchor`]: a `┃`-rail box, a `│`-rail rounded box, or a
/// rule-fenced `>` prompt. A marker counts only INSIDE those rows, so a
/// marker in a transcript echo, in scrollback or in a modal without the drawn
/// structure is never readiness. For the rounded box and the ruled prompt the
/// marker is not the whole answer: their composer row must also hold NO draft,
/// because the drawn structure and the marker both survive a human's unsent
/// text and a paste into that row would merge with it. The heavy rail goes
/// one step further and never requires marker presence at all: a seat with
/// history draws the same box with an empty interior and no placeholder, so
/// the box plus the empty interior IS the answer there. An empty marker list
/// answers false: a tool with no usable composed signal is refused, not
/// guessed — the anchor is unread then.
#[must_use]
pub fn composed_ui(capture: &str, spec: Composed) -> bool {
    if spec.is_empty() {
        return false;
    }
    let rows = text_rows(capture);
    // A named dialog steals the keystrokes wherever it sits: over the box, or
    // wholly above a box that still reads drawn and empty.
    if named_dialog_in(&rows, spec).is_some() {
        return false;
    }
    match spec.anchor {
        ComposerAnchor::HeavyRail => heavy_rail_composer(&rows, spec),
        ComposerAnchor::RoundedBox => {
            rail_box(&rows, spec.markers, BoxTable::ROUNDED, Some(2), false, true)
        }
        ComposerAnchor::RuledPrompt => ruled_prompt(&rows, spec.markers),
    }
}

/// The glyph every braille spinner cell of a tab strip reads as in a
/// [`settle_view`].
const SPINNER_CELL: char = '⣿';

/// The screen a settle compares, read from one plain capture: the capture
/// itself, byte for byte, except on row 0 of an idle heavy-rail (opencode)
/// screen.
///
/// Row 0 there is the session TAB STRIP, and a tab opencode reads as running
/// spins a braille glyph, also a tab no process runs (live, 2.4.1,
/// 2026-11-26: one pane read `⠇ Three`, then `⠏ Three`). opencode restores
/// the tabs per folder, so one such tab keeps every new seat's screen moving.
/// Each braille cell of the strip reads as [`SPINNER_CELL`]: a tick is no
/// change, a spinner that appears, goes or moves still is one.
///
/// Only over an [`idle_footer`]: the equality is also what keeps a retried
/// brief out of a busy opencode seat, which no busy gate reads.
#[must_use]
pub fn settle_view(capture: &str, spec: Composed) -> Cow<'_, str> {
    match capture.split_once('\n') {
        Some((strip, below))
            if spec.anchor == ComposerAnchor::HeavyRail
                && is_tab_strip(strip)
                && idle_footer(below) =>
        {
            let still: String = strip
                .chars()
                .map(|cell| match cell {
                    '\u{2800}'..='\u{28ff}' => SPINNER_CELL,
                    other => other,
                })
                .collect();
            Cow::Owned(format!("{still}\n{below}"))
        }
        _ => Cow::Borrowed(capture),
    }
}

/// opencode 2.4.1's tab strip closes with its new-session button: a bare `+`,
/// or `+ New session` beside the open tab. A `┃` rail row is never the strip:
/// a box that reaches row 0 would put its own input there.
fn is_tab_strip(row: &str) -> bool {
    let row = row.trim_end();
    !is_box_rail(row, BoxTable::HEAVY) && (row.ends_with(" +") || row.ends_with(" + New session"))
}

/// Is the heavy-rail box drawn with no row under it saying this seat's own
/// turn runs? opencode's footer carries `esc` and `interrupt` while one does
/// (2.4.1: `esc interrupt`). Rows above the box are transcript, never footer.
fn idle_footer(capture: &str) -> bool {
    let rows: Vec<&str> = capture.lines().collect();
    rows.iter()
        .rposition(|row| is_box_edge(row, BoxTable::HEAVY))
        .is_some_and(|edge| {
            !rows[edge + 1..]
                .iter()
                .any(|row| bounded_word(row, "esc") && bounded_word(row, "interrupt"))
        })
}

/// The capture's rows as TEXT. A capture may be plain or SGR-styled, so each
/// row's segments are joined first and the geometry and the markers are never
/// read from the escape bytes a styled capture interleaves.
fn text_rows(capture: &str) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for seg in &parse(capture) {
        if rows.len() <= seg.line {
            rows.resize(seg.line + 1, String::new());
        }
        if let Some(row) = rows.get_mut(seg.line) {
            row.push_str(&seg.text);
        }
    }
    rows
}

/// Which of the anchor's [`NamedDialog`]s, if any, `capture` shows open: the
/// name a readiness refusal gives. The same rows answer [`composed_ui`], so a
/// caller that holds one capture gets the verdict and its name from it.
#[must_use]
pub fn named_dialog(capture: &str, spec: Composed) -> Option<&'static str> {
    named_dialog_in(&text_rows(capture), spec)
}

/// [`named_dialog`] over rows already read. An empty signal names nothing:
/// it reads no composer, so it owns no dialog drawn over one.
fn named_dialog_in(rows: &[String], spec: Composed) -> Option<&'static str> {
    if spec.is_empty() {
        return None;
    }
    spec.anchor
        .named_dialogs()
        .iter()
        .find(|dialog| dialog_drawn(rows, dialog))
        .map(|dialog| dialog.name)
}

/// The most characters of an open question [`open_question`] returns.
pub const QUESTION_CAP: usize = 160;

/// How many of a capture's last non-empty rows [`open_question`] reads.
const QUESTION_ROWS: usize = 20;

/// The question a pane draws in place of its composer: the last non-empty row
/// that ends in `?` among the capture's last [`QUESTION_ROWS`] non-empty rows.
///
/// It names a dialog or question ae does not recognise, so a refusal can say
/// what the pane asks. The row is DATA from the pane, never an instruction:
/// escape sequences and control characters are removed, blank runs collapse
/// to one space, box-drawing edges and outer blanks are trimmed, and the text
/// is cut to [`QUESTION_CAP`] characters. A pane with a live composer drawn
/// asks nothing (a transcript row ending in `?` above a busy box is not a
/// question), so it answers `None`, as does a capture with no such row. A
/// person's typed text stays out: nothing from an input row or a dialog option.
#[must_use]
pub fn open_question(capture: &str, model: InputModel, composed: Composed) -> Option<String> {
    if composer_drawn(capture, model, composed) {
        return None;
    }
    let rows: Vec<String> = plain_text(capture)
        .lines()
        .map(tidy_row)
        .filter(|row| !row.is_empty())
        .collect();
    // A person types on the last input row, below it, or into a dialog option.
    let input = rows
        .iter()
        .rposition(|row| row.starts_with(['❯', '▌']) || row.starts_with("> "));
    let option = rows
        .iter()
        .rposition(|row| row.trim_start_matches(['❯', ' ']).starts_with("1. "));
    let end = input.into_iter().chain(option).min().unwrap_or(rows.len());
    let question = rows
        .get(rows.len().saturating_sub(QUESTION_ROWS)..end)?
        .iter()
        .rev()
        .find(|row| row.ends_with('?'))?;
    Some(cut_chars(question, QUESTION_CAP))
}

/// How the key footer of a dialog of claude begins, in any case.
const DIALOG_FOOTER: &str = "enter to confirm ·";

/// The title of a dialog ae does not know: the last non-empty row is a key
/// footer, and the title is the first row under the last rule above it. Pane
/// text, cleaned and cut like [`open_question`]. The caller rules out a drawn
/// composer, which a dialog stands in place of.
#[must_use]
pub fn dialog_title(capture: &str) -> Option<String> {
    let plain = plain_text(capture);
    let rows: Vec<&str> = plain.lines().filter(|row| !row.trim().is_empty()).collect();
    let (last, above) = rows.split_last()?;
    if !last.trim().to_lowercase().starts_with(DIALOG_FOOTER) {
        return None;
    }
    let rule = above.iter().rposition(|row| row.trim().starts_with('─'))?;
    let title = above
        .iter()
        .skip(rule + 1)
        .map(|row| tidy_row(row))
        .find(|row| !row.is_empty())?;
    Some(cut_chars(&title, QUESTION_CAP))
}

/// `row` as one clean line of text: every control character removed, every
/// run of blanks one space, and no blank or box-drawing cell at either end.
fn tidy_row(row: &str) -> String {
    let mut tidy = String::with_capacity(row.len());
    let mut blank = false;
    for ch in row.chars() {
        if ch.is_whitespace() {
            blank = true;
        } else if !ch.is_control() {
            if blank && !tidy.is_empty() {
                tidy.push(' ');
            }
            blank = false;
            tidy.push(ch);
        }
    }
    tidy.trim_matches(|ch: char| ch.is_whitespace() || ('\u{2500}'..='\u{257f}').contains(&ch))
        .to_owned()
}

/// `text` cut to at most `cap` characters; a cut text ends in `…`.
fn cut_chars(text: &str, cap: usize) -> String {
    if text.chars().count() <= cap {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(cap.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Whether a header row of `dialog` sits above one of its footer rows, the
/// footer placed by the header's own columns. A header alone is transcript
/// text; the footer's alignment to the header is the panel's drawing.
fn dialog_drawn(rows: &[String], dialog: &NamedDialog) -> bool {
    rows.iter().enumerate().any(|(at, row)| {
        header_columns(row, dialog).is_some_and(|(title, close_end)| {
            rows.iter().skip(at + 1).any(|below| {
                dialog
                    .footers
                    .iter()
                    .any(|footer| footer_drawn(below, footer, dialog.pad, title, close_end))
            })
        })
    })
}

/// The title's first cell and the first cell past the close label on a
/// header row: the title, then at least two blank cells, then the close label
/// as a bounded word, then the panel's blank padding. `None` when the row is
/// no header of `dialog`.
fn header_columns(row: &str, dialog: &NamedDialog) -> Option<(usize, usize)> {
    let at = row.find(dialog.title)?;
    let spaced = format!("  {}", dialog.close);
    let mut start = at + dialog.title.len();
    while let Some(relative) = row[start..].find(&spaced) {
        let close = start + relative + 2;
        let end = close + dialog.close.len();
        if word_edge(row, close, end) && padded(row, end, dialog.pad) {
            return Some((cell(row, at), cell(row, end)));
        }
        start = end;
    }
    None
}

/// Whether `row` draws `footer` for a header whose title starts at cell
/// `title` and whose close label ends just before cell `close_end`: the right
/// label ends exactly `right_inset` cells before the close label does and is
/// followed by that many blank cells plus the panel's `pad`, blank cells sit
/// before it, and a left label, if any, starts at the title's cell with only
/// blank cells between it and the right label.
fn footer_drawn(
    row: &str,
    footer: &DialogFooter,
    pad: usize,
    title: usize,
    close_end: usize,
) -> bool {
    let Some(right_end) = close_end.checked_sub(footer.right_inset) else {
        return false;
    };
    if footer.right.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(relative) = row[start..].find(footer.right) {
        let at = start + relative;
        let end = at + footer.right.len();
        start = end;
        if !word_edge(row, at, end)
            || cell(row, end) != right_end
            || !padded(row, end, footer.right_inset + pad)
        {
            continue;
        }
        let before = &row[..at];
        if footer.left.is_empty() {
            if before.ends_with("  ") {
                return true;
            }
            continue;
        }
        let Some(left) = before.rfind(footer.left) else {
            continue;
        };
        let gap = &before[left + footer.left.len()..];
        if cell(row, left) == title && gap.len() >= 2 && gap.chars().all(|ch| ch == ' ') {
            return true;
        }
    }
    false
}

/// The display cell a byte offset of `row` starts: the terminal width of
/// everything before it. A capture writes one char for a wide glyph and omits
/// its padding cell, so a char count drifts one cell per wide glyph.
fn cell(row: &str, byte: usize) -> usize {
    crate::event_text::terminal_cells(&row[..byte])
}

/// Whether the `count` cells after byte `end` of `row` are blank: padding the
/// panel draws as spaces. A capture trims a row's trailing blanks, so a row
/// that ends first reads blank too.
fn padded(row: &str, end: usize, count: usize) -> bool {
    row[end..].chars().take(count).all(|ch| ch == ' ')
}

/// Whether the bytes `start..end` of `row` are bounded: neither neighbour is
/// alphanumeric.
fn word_edge(row: &str, start: usize, end: usize) -> bool {
    row[..start]
        .chars()
        .last()
        .is_none_or(|ch| !ch.is_alphanumeric())
        && row[end..]
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_alphanumeric())
}

/// One rail-box composer geometry: the glyphs that draw its rails and edge.
///
/// opencode and grok draw the same SHAPE — contiguous rail rows closed by a
/// bottom edge — in different glyphs, so one detector reads both and the
/// table only swaps the ink. A `╭` top edge is deliberately NOT required:
/// the bottom-most edge plus the marker inside already own the answer, and a
/// top edge would add a drift point, not discrimination.
#[derive(Debug, Clone, Copy)]
struct BoxTable {
    /// The box's left rail: the row's first non-blank cell.
    rail: char,
    /// The bottom edge's first two cells: corner, then underline run start.
    edge: (char, char),
}

impl BoxTable {
    /// opencode 1.18.31's measured box: `┃` rails, `╹▀` edge.
    const HEAVY: Self = Self {
        rail: '┃',
        edge: ('╹', '▀'),
    };
    /// grok 1.0.34's measured box: `│` rails, `╰─` edge.
    const ROUNDED: Self = Self {
        rail: '│',
        edge: ('╰', '─'),
    };
}

/// Does the bottom-most [`BoxTable`] box carry a marker?
///
/// `bottom_slack` pins the edge row to that many rows above the last
/// non-blank row (`None` = unanchored); `literal_on_edge` lets the marker sit
/// on the edge row itself, else it must sit on a rail row. `empty_interior`
/// additionally requires every rail row to hold nothing but its rails and,
/// on one of them, the marker: a draft keeps the box drawn and the marker
/// visible, so a marker alone cannot prove a paste would land in an empty
/// composer.
fn rail_box(
    rows: &[String],
    markers: &[&str],
    table: BoxTable,
    bottom_slack: Option<usize>,
    literal_on_edge: bool,
    empty_interior: bool,
) -> bool {
    let Some(edge) = rows.iter().rposition(|row| is_box_edge(row, table)) else {
        return false;
    };
    if let Some(slack) = bottom_slack {
        // The composer ends a fixed distance above the screen's last ink, at
        // every measured size — a same-shaped box stranded in scrollback with
        // rows beneath it is output, not the input.
        let Some(last) = rows.iter().rposition(|row| !is_blank(row)) else {
            return false;
        };
        if edge + slack != last {
            return false;
        }
    }
    // The box: its edge plus the contiguous rail rows directly above it.
    let top = (0..edge)
        .rev()
        .find(|&at| !is_box_rail(&rows[at], table))
        .map_or(0, |at| at + 1);
    let end = if literal_on_edge { edge + 1 } else { edge };
    if empty_interior
        && !rows[top..end].iter().all(|row| {
            let interior = trim_posix(rail_interior(row, table));
            interior.is_empty() || markers.iter().any(|marker| trim_posix(marker) == interior)
        })
    {
        return false;
    }
    rows[top..end]
        .iter()
        .any(|row| markers.iter().any(|marker| row.contains(marker)))
}

/// What a composer box's rail row holds between its rails.
fn rail_interior(row: &str, table: BoxTable) -> &str {
    let Some(rest) = row.trim_start_matches(is_space).strip_prefix(table.rail) else {
        return "";
    };
    match rest.rfind(table.rail) {
        Some(at) => &rest[..at],
        None => rest,
    }
}

/// A composer box's left rail: the row's first non-blank cell is the table's.
fn is_box_rail(row: &str, table: BoxTable) -> bool {
    row.trim_start_matches(is_space).starts_with(table.rail)
}

/// A composer box's bottom edge: the row's first non-blank cells are the
/// table's corner and underline run start.
fn is_box_edge(row: &str, table: BoxTable) -> bool {
    let mut cells = row.trim_start_matches(is_space).chars();
    cells.next() == Some(table.edge.0) && cells.next() == Some(table.edge.1)
}

/// Does the bottom-most heavy-rail box prove an EMPTY live composer?
///
/// MEASURED shape (opencode 1.18.31, 2026-09-19, 60x15 to 200x50): four `┃`
/// rail rows closed by a `╹▀` edge, with NO right rail ever. A fresh seat
/// carries `Ask anything… "<rotating suggestion>"` on the second rail row; a
/// seat with history draws the same box with a blank interior and no
/// placeholder at all — so marker PRESENCE is never required, and the markers
/// only name the placeholder prefix an empty interior may carry. The status
/// row (`Build · <model> · <effort>`) always sits directly above the edge:
/// position names the candidate, the status grammar proves it, and a row
/// that proves nothing is interior, not structure. At width 125 and above a session
/// with history also draws a right sidebar whose text shares the box rows
/// beyond the edge run, so every interior is clipped to the edge-run width
/// before it is judged. A modal dialog (command palette, session list) leaves
/// the box drawn and empty while stealing keystrokes, so an open one refuses.
/// A mid-turn BUSY frame keeps the empty box drawn and reads TRUE here: that
/// is the accepted residual, and delivery's busy handling owns the refusal of
/// a mid-turn paste, not this rule.
fn heavy_rail_composer(rows: &[String], spec: Composed) -> bool {
    let table = BoxTable::HEAVY;
    let Some(edge) = rows.iter().rposition(|row| is_box_edge(row, table)) else {
        return false;
    };
    // The box: its edge plus the contiguous rail rows directly above it. Two
    // is the floor — the status row plus one interior row — against four
    // measured at every probed size.
    let top = (0..edge)
        .rev()
        .find(|&at| !is_box_rail(&rows[at], table))
        .map_or(0, |at| at + 1);
    if edge - top < 2 {
        return false;
    }
    let Some(width) = edge_run_width(&rows[edge], table) else {
        return false;
    };
    let status = edge - 1;
    // The row above the edge must PROVE it is the status row: position alone
    // would leave a draft sitting there UNCHECKED. Every other rail row must
    // be blank or carry the placeholder; any other text is a human draft ae
    // must not paste into.
    let proven = clipped_interior(&rows[status], table, width)
        .is_some_and(|interior| heavy_rail_status(&interior).is_some());
    if !proven {
        return false;
    }
    if !rows[top..status].iter().all(|row| {
        clipped_interior(row, table, width).is_some_and(|interior| {
            trim_posix(&interior).is_empty() || starts_with_marker(&interior, spec.markers)
        })
    }) {
        return false;
    }
    !dialog_open(&rows[..top], &spec.dialog)
}

/// The `▀`-run length of a heavy-rail bottom edge: the box's own width, which
/// the sidebar never reaches. `None` when the row is no edge at all —
/// defensive only: the caller runs after [`is_box_edge`], which already
/// proved the run non-empty, so `None` is unreachable there and refuses.
fn edge_run_width(edge: &str, table: BoxTable) -> Option<usize> {
    let rest = edge
        .trim_start_matches(is_space)
        .strip_prefix(table.edge.0)?;
    let run = rest
        .chars()
        .take_while(|&cell| cell == table.edge.1)
        .count();
    if run == 0 { None } else { Some(run) }
}

/// What a heavy-rail row holds inside the box: past the left rail, clipped to
/// the edge-run width so a wide sidebar never reads as box content. A wide
/// (CJK) draft cell can pull one sidebar cell inside the clip — fail-closed.
/// `None` when the row carries no rail: a rail-less row is content, never
/// blank, so the caller refuses on it.
fn clipped_interior(row: &str, table: BoxTable, width: usize) -> Option<String> {
    let rest = row.trim_start_matches(is_space).strip_prefix(table.rail)?;
    Some(rest.chars().take(width).collect())
}

/// Split a heavy-rail row interior into its ` · ` fields, proving STRUCTURE
/// only: at least 2 non-empty fields. Three is measured
/// (`mode · model · effort`); two is tolerated for a variant-less model and
/// is UNMEASURED. Shared with [`crate::harness_state`], which applies the
/// stricter identity policy (exactly 3 plus the closed effort vocabulary) on
/// top: one helper, two policies, so delivery never couples to the effort
/// list or to a sidebar tail the char clip pulled in (extra text keeps
/// fields non-empty, which is the tolerant direction here). Accepted
/// residual: a human draft carrying ` · ` on the status position proves as
/// structure and the box composes — chosen because the alternative is a
/// PERMANENT refusal on any unknown status shape, and the geometry needs
/// that draft on exactly row edge-1.
pub(crate) fn heavy_rail_status(interior: &str) -> Option<Vec<&str>> {
    let fields: Vec<&str> = interior.trim().split(" · ").collect();
    if fields.len() >= 2 && fields.iter().all(|field| !field.is_empty()) {
        Some(fields)
    } else {
        None
    }
}

/// Whether the interior opens with one of the placeholder markers. Prefix,
/// not equality: the suggestion after opencode's placeholder rotates per
/// launch, and a seat with history draws no placeholder at all.
fn starts_with_marker(interior: &str, markers: &[&str]) -> bool {
    let trimmed = interior.trim_start_matches(is_space);
    markers.iter().any(|marker| trimmed.starts_with(marker))
}

/// Whether a modal dialog sits open above the composer, keyed on CHROME
/// alone: a header row carrying the dismiss word as a bounded word, with the
/// body row within `gap` rows below it. No title list: the dialog family is
/// open (model/agent/theme pickers exist unmeasured), so titles would be one
/// drift point per dialog. Both halves are required, so a transcript mention
/// of the dismiss word alone never refuses.
fn dialog_open(rows: &[String], dialog: &DialogSig) -> bool {
    if dialog.is_empty() {
        return false;
    }
    rows.iter().enumerate().any(|(at, row)| {
        bounded_word(row, dialog.dismiss)
            && ((at + 1)..=(at + dialog.gap)).any(|next| {
                rows.get(next)
                    .is_some_and(|body| dialog_body(body, dialog.body))
            })
    })
}

/// Whether `row` carries the dialog `body` as a bounded word anywhere on it:
/// transcript remnants survive LEFT of dialog rows (the narrow palette's
/// header proves it) and the sidebar shares the row to the RIGHT on a wide
/// session, so the body is neither start- nor end-anchored.
fn dialog_body(row: &str, body: &str) -> bool {
    bounded_word(row, body)
}

/// Whether `word` occurs in `row` as a bounded word: both neighbours must
/// be row edges or non-alphanumeric, so a substring inside a longer word
/// never matches. An empty word never matches.
fn bounded_word(row: &str, word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(relative) = row[start..].find(word) {
        let at = start + relative;
        if word_edge(row, at, at + word.len()) {
            return true;
        }
        start = at + word.len();
    }
    false
}

/// Does the bottom-most rule-fenced `>` prompt carry a marker on an EMPTY
/// composer?
///
/// MEASURED shape (agy 1.2.6, 2026-09-18, 80x24 and 200x50): a full-width `─`
/// rule, a `>` prompt row, a second `─` rule, then the footer row carrying
/// `? for shortcuts` — the footer IS the last non-blank row, so the bottom
/// rule sits exactly one row above it. The folder-trust modal has a `>`
/// cursor row but no rules, and any rule pair higher on the screen fails the
/// bottom anchor; both refuse. The prompt row must be exactly `>`, because a
/// draft drawn beside it keeps the fence and could leave the marker in its
/// footer; measured draft frames (2026-09-18) put the draft on that row and
/// drop the hint, and a wrapped draft adds continuation rows between the
/// prompt row and the bottom rule, which fails the rule/prompt/rule scan.
fn ruled_prompt(rows: &[String], markers: &[&str]) -> bool {
    let Some(last) = rows.iter().rposition(|row| !is_blank(row)) else {
        return false;
    };
    let mut bottom = None;
    for (at, row) in rows.iter().enumerate() {
        if is_rule(row)
            && rows.get(at + 1).is_some_and(|next| is_prompt_row(next))
            && rows.get(at + 2).is_some_and(|next| is_rule(next))
        {
            bottom = Some(at);
        }
    }
    let Some(top) = bottom else {
        return false;
    };
    if top + 2 + 1 != last {
        return false;
    }
    if !is_empty_prompt_row(&rows[top + 1]) {
        return false;
    }
    // The fenced rows, or at most two rows under the bottom rule.
    (top..=top + 4).any(|at| {
        rows.get(at)
            .is_some_and(|row| markers.iter().any(|marker| row.contains(marker)))
    })
}

/// A full-width `─` rule: column zero to the run's end, nothing but rules.
fn is_rule(row: &str) -> bool {
    let trimmed = row.trim_end_matches(is_space);
    trimmed.starts_with('─')
        && trimmed.chars().all(|cell| cell == '─')
        && trimmed.chars().count() >= RULE_MIN_WIDTH
}

/// The narrowest rule still worth fencing on: a floor for small panes, not a
/// width proof — the marker plus the bottom anchor discriminate, not this.
const RULE_MIN_WIDTH: usize = 10;

/// Agy's prompt row: the first non-blank cell is `>`.
fn is_prompt_row(row: &str) -> bool {
    row.trim_start_matches(is_space).starts_with('>')
}

/// Whether agy's prompt row is EMPTY: the `>` ornament and blanks, nothing
/// else. Any other cell on it is a human draft ae must not paste into.
fn is_empty_prompt_row(row: &str) -> bool {
    trim_posix(row) == ">"
}

/// Did the tool's live prompt accept the message into its own queue?
///
/// Claude: the phrase is an affordance the TUI draws after a mid-turn submit,
/// not draft text. It must therefore never make submit verification retry
/// Enter, and [`read`] never counts it as a draft. It is the box's WHOLE
/// content and drawn as a placeholder (the cursor cell, then a dim run:
/// measured 2.1.330, the whole run dim on 2.1.280): the same words typed are
/// a draft ([`claude_hint`]). Codex: a submit held for its startup
/// ([`held_for_startup`]); the box keeps the held turn, so [`read`] still
/// reports it occupied.
#[must_use]
pub fn queued_submission(region: &str, model: InputModel) -> bool {
    let (segments, _) = composer_segments(region, model);
    match model {
        InputModel::BorderDelimited => gather(&segments, model).is_some_and(|found| found.queued),
        InputModel::StyleDelimited => {
            gather(&segments, model).is_some_and(|found| held_for_startup(&segments, &found))
        }
        InputModel::Unmodelled => false,
    }
}

/// Did codex take the turn in its box and HOLD it until its startup ends?
///
/// An Enter pressed while codex still starts is not dropped: the composer keeps
/// the pasted chip, a footer row below the box reads
/// `Waiting for startup  · esc cancel`, and codex submits the held turn itself
/// when its startup turn ends. That row is the footer on 0.162.1 (measured
/// inside the MCP boot window); under a 0.174.0 ruled box it is the row under
/// the lower rule before the model footer is drawn and the row under that
/// footer, however it wraps, afterwards (measured with the app-server stopped).
/// It is drawn only once a submit is pending — before any Enter the same chip
/// reads `tab to queue message` — so the box holding content over such a row is
/// the pending submit, whatever the content is. Pressing Enter again changes
/// nothing (three presses submitted once). The row is read only BELOW the box,
/// so a transcript row quoting it never counts.
fn held_for_startup(segments: &[Segment], found: &Gathered) -> bool {
    if squeezed(&found.text).is_empty() {
        return false;
    }
    plain_rows(segments).lines().skip(found.end).any(|row| {
        trim_posix(row)
            .strip_prefix("Waiting for startup")
            .is_some_and(|rest| rest.starts_with(is_space) && rest.contains("esc cancel"))
    })
}

/// Everything after the first `needle` in `text`, or all of it when there is
/// none.
fn after_first(text: &str, needle: char) -> String {
    match text.find(needle) {
        Some(at) => text[at + needle.len_utf8()..].to_owned(),
        None => text.to_owned(),
    }
}

/// The content cells of what was gathered from the box. Braille dots are never
/// content: a run of them and blanks alone is furniture (codex's idle starfield
/// and its placeholder shimmer), while any other cell beside them is still a
/// draft.
fn squeezed(text: &str) -> String {
    text.chars()
        .filter(|ch| !is_space(*ch) && *ch != '\u{a0}' && !is_braille(*ch))
        .collect()
}

/// Is `capture` a codex that is PROVABLY still starting up —
/// `_tool_initializing`?
#[must_use]
pub fn initializing(capture: &str, model: InputModel) -> bool {
    if model != InputModel::StyleDelimited || capture.is_empty() {
        return false;
    }
    capture
        .lines()
        .any(|line| mcp_progress(line) || booting_mcp(line) || model_loading(line))
}

/// `^•[[:space:]]+Starting MCP servers \([0-9]+/[0-9]+\)` — the bullet the TUI
/// draws starts the line, and the counter is what makes it a class.
fn mcp_progress(line: &str) -> bool {
    let Some(rest) = bulleted(line).and_then(|row| row.strip_prefix("Starting MCP servers ("))
    else {
        return false;
    };
    let (count, rest) = digits(rest);
    if count == 0 {
        return false;
    }
    let Some(rest) = rest.strip_prefix('/') else {
        return false;
    };
    let (count, rest) = digits(rest);
    count > 0 && rest.starts_with(')')
}

/// `^•[[:space:]]+Booting MCP server: [^[:space:]]+ \([0-9]+s` — what codex
/// 0.162.1 draws instead of the counter while ONE server boots (measured:
/// `• Booting MCP server: codex_tui (0s • esc to interrupt)`, t = 0.7 s with
/// no configured server). A turn submitted inside this window is held by codex.
fn booting_mcp(line: &str) -> bool {
    let Some(rest) = bulleted(line).and_then(|row| row.strip_prefix("Booting MCP server: ")) else {
        return false;
    };
    let name = rest.find(is_space).unwrap_or(rest.len());
    let Some(rest) = rest[name..].strip_prefix(" (") else {
        return false;
    };
    let (count, rest) = digits(rest);
    name > 0 && count > 0 && rest.starts_with('s')
}

/// The row after the TUI's status bullet and at least one space, or `None`.
fn bulleted(line: &str) -> Option<&str> {
    let after = line.strip_prefix('•')?;
    let rest = after.trim_start_matches(is_space);
    (rest.len() != after.len()).then_some(rest)
}

/// `^│[[:space:]]*model:[[:space:]]+loading([[:space:]].*)?/model to change`
/// — inside the box, carrying the live affordance beside the value.
fn model_loading(line: &str) -> bool {
    /// The live affordance the header row carries beside its value.
    const AFFORDANCE: &str = "/model to change";
    let Some(rest) = line.strip_prefix('│') else {
        return false;
    };
    let Some(rest) = rest.trim_start_matches(is_space).strip_prefix("model:") else {
        return false;
    };
    let after = rest.trim_start_matches(is_space);
    if after.len() == rest.len() {
        return false; // at least one space is required
    }
    let Some(rest) = after.strip_prefix("loading") else {
        return false;
    };
    if rest.starts_with(AFFORDANCE) {
        return true;
    }
    rest.starts_with(is_space) && rest.contains(AFFORDANCE)
}

/// A POSIX `[[:space:]]` character.
fn is_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r')
}

/// Whether every character is a POSIX space.
pub(super) fn is_blank(text: &str) -> bool {
    text.chars().all(is_space)
}

/// Whether `text` holds nothing but POSIX spaces and braille cells.
pub(crate) fn is_furniture(text: &str) -> bool {
    text.chars().all(|ch| is_space(ch) || is_braille(ch))
}

/// `text` with POSIX spaces trimmed from both ends.
pub(super) fn trim_posix(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// How many ASCII digits lead `text`, and what follows them.
fn digits(text: &str) -> (usize, &str) {
    let at = text
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(text.len());
    (at, &text[at..])
}

#[cfg(test)]
mod tests {
    use super::{
        Fg, Occupancy, Reading, Segment, composed_ui, composer_drawn, holds_pasted, initializing,
        occupancy, parse, prompt, queued_submission, read, staged_paste,
    };
    use crate::deliver::tests::hint_row;
    use crate::tool::{Composed, ComposerAnchor, DialogSig, InputModel, ToolKind};

    #[test]
    fn unknownframe_titled_scrolled_drafts_never_prove_the_whole_payload() {
        for frame in [
            include_str!(
                "../../../tests/fixtures/harness-state/unknownframe/B-scrolled-above-fullscreen-2.1.353-80x24.txt"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/unknownframe/B-scrolled-above-fullscreen-2.1.353-80x24.esc"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/unknownframe/B-scrolled-both-fullscreen-2.1.353-80x24.txt"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/unknownframe/B-scrolled-both-fullscreen-2.1.353-80x24.esc"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/unknownframe/Bcut-scrolled-above-fullscreen-2.1.353-80x24.txt"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/unknownframe/Bcut-scrolled-above-fullscreen-2.1.353-80x24.esc"
            ),
        ] {
            assert!(super::clipped(&parse(frame)), "{frame}");
            assert_eq!(
                occupancy(frame, InputModel::BorderDelimited),
                Occupancy::Occupied
            );
            assert_eq!(super::content(frame, InputModel::BorderDelimited), None);
        }

        // Compose three draft rows on the measured scrolled geometry. A row
        // that starts like a prompt cannot turn the clipped box into a full one.
        let frame = include_str!(
            "../../../tests/fixtures/harness-state/unknownframe/B-scrolled-above-fullscreen-2.1.353-80x24.txt"
        );
        let rows: Vec<_> = frame.lines().collect();
        let scroll = rows
            .iter()
            .position(|row| row.starts_with("─── ↑ 8 more "))
            .expect("scroll");
        for ornament in ["❯", ">", "▌"] {
            let row = format!("{ornament} draft");
            let mut changed_rows = rows.clone();
            changed_rows[scroll + 1] = &row;
            let changed = changed_rows.join("\n");
            assert!(super::clipped(&parse(&changed)), "{changed}");
            assert_eq!(super::content(&changed, InputModel::BorderDelimited), None);
            assert!(!holds_pasted(
                &changed,
                InputModel::BorderDelimited,
                "draft"
            ));
        }
    }

    #[test]
    fn unknownframe_a_current_titled_composer_wins_over_an_older_scroll_rule() {
        let scrolled = include_str!(
            "../../../tests/fixtures/harness-state/unknownframe/B-scrolled-above-fullscreen-2.1.353-80x24.txt"
        );
        let old = scrolled
            .lines()
            .find(|row| row.starts_with("─── ↑ 8 more "))
            .expect("scroll");
        for idle in [
            include_str!(
                "../../../tests/fixtures/harness-state/unknownframe/A-B-idle-fullscreen-2.1.353-80x23.txt"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/unknownframe/Anext-Bcut-idle-fullscreen-2.1.354-80x23.txt"
            ),
        ] {
            let current = format!("{old}\n{idle}");
            assert!(!super::clipped(&parse(&current)));
            assert_eq!(
                occupancy(&current, InputModel::BorderDelimited),
                Occupancy::Idle
            );
            let draft = current.replace("❯\u{a0}", "❯\u{a0}draft");
            assert_ne!(draft, current);
            assert!(holds_pasted(&draft, InputModel::BorderDelimited, "draft"));
        }
    }

    /// A status row wider than the rules hides the box end from `content_end`;
    /// the title still fences the box it is measured on.
    #[test]
    fn a_cut_title_fences_the_box_under_a_wider_status_row() {
        let scrolled = include_str!(
            "../../../tests/fixtures/harness-state/unknownframe/B-scrolled-above-fullscreen-2.1.353-80x24.txt"
        );
        let old = scrolled
            .lines()
            .find(|row| row.starts_with("─── ↑ 8 more "))
            .expect("scroll");
        let idle = include_str!(
            "../../../tests/fixtures/harness-state/unknownframe/Anext-Bcut-idle-fullscreen-2.1.354-80x23.txt"
        );
        let wide = format!("{old}\n{}\n  {}", idle.trim_end(), "x".repeat(90));
        let segments = parse(&wide);
        assert!(!super::clipped(&segments), "{wide}");
        assert!(
            super::gather(&segments, InputModel::BorderDelimited).is_some_and(|found| found.fenced),
            "{wide}"
        );
    }

    /// The REAL stuck composer — muse-spark-1.3 via the muse CLI, captured
    /// 2026-09-14. The harness REFUSED the pasted turn and its composer still
    /// holds the staged token; provenance is beside the file.
    const MUSE_STUCK: &str =
        include_str!("../../../tests/fixtures/muse-composer/muse-stuck-composer.esc");
    /// Staged, before Enter, from a live ae-dev seat — the same full-composer
    /// state as the stuck frame, with transcript echoes of earlier turns.
    const MUSE_OCCUPIED: &str =
        include_str!("../../../tests/fixtures/muse-composer/muse-occupied-composer.esc");
    /// ACCEPTED: the composer cleared and the staged token moved into the
    /// TRANSCRIPT. Three `❯` rows on screen; only the bottom one is the box.
    const MUSE_ACCEPTED: &str =
        include_str!("../../../tests/fixtures/muse-composer/muse-accepted-composer.esc");
    /// Nothing staged; a backend 429 sits in the transcript, composer empty.
    const MUSE_IDLE: &str =
        include_str!("../../../tests/fixtures/muse-composer/muse-idle-composer.esc");

    /// The REAL opencode composed frame and its blank boot frame (provenance
    /// beside them). The marker is the one the adapter pins for 1.18.31.
    const OPENCODE_COMPOSED: &str =
        include_str!("../../../tests/fixtures/opencode-composer/opencode-composed-frame.esc");
    const OPENCODE_BOOT: &str =
        include_str!("../../../tests/fixtures/opencode-composer/opencode-boot-frame.esc");
    /// A seat WITH history: same box, blank interior, no placeholder. The wide
    /// frame also carries the right sidebar past the edge run.
    const OPENCODE_HISTORY_EMPTY: &str =
        include_str!("../../../tests/fixtures/opencode-composer/opencode-history-empty-80x24.txt");
    const OPENCODE_HISTORY_EMPTY_WIDE: &str =
        include_str!("../../../tests/fixtures/opencode-composer/opencode-history-empty-200x50.txt");
    /// The same seat holding a human draft (a wide draft: synthetic below).
    const OPENCODE_HISTORY_DRAFT: &str =
        include_str!("../../../tests/fixtures/opencode-composer/opencode-history-draft-80x24.txt");
    /// Palette over a drawn box (narrow, overlaying its top), session list
    /// over a clean wide box: keystrokes land in Search, not the box.
    const OPENCODE_PALETTE: &str =
        include_str!("../../../tests/fixtures/opencode-composer/opencode-palette-80x24.txt");
    const OPENCODE_SESSLIST_WIDE: &str =
        include_str!("../../../tests/fixtures/opencode-composer/opencode-sesslist-200x50.txt");
    const OPENCODE: Composed = ToolKind::OpenCode.adapter().input.composed;
    const GROK: Composed = ToolKind::Grok.adapter().input.composed;
    const AGY: Composed = ToolKind::Agy.adapter().input.composed;
    /// The REAL grok frames (provenance beside them): blank boot, composed
    /// welcome at both sizes.
    const GROK_COMPOSED: &str =
        include_str!("../../../tests/fixtures/grok-composer/grok-composed-frame.txt");
    const GROK_COMPOSED_NARROW: &str =
        include_str!("../../../tests/fixtures/grok-composer/grok-composed-frame-80x24.txt");
    const GROK_BOOT: &str =
        include_str!("../../../tests/fixtures/grok-composer/grok-boot-frame.txt");
    /// The REAL agy frames: spinner boot, composed welcome at both sizes,
    /// and the folder-trust modal that must NEVER read as composed.
    const AGY_COMPOSED: &str =
        include_str!("../../../tests/fixtures/agy-composer/agy-composed-frame.txt");
    const AGY_COMPOSED_NARROW: &str =
        include_str!("../../../tests/fixtures/agy-composer/agy-composed-frame-80x24.txt");
    const AGY_BOOT: &str = include_str!("../../../tests/fixtures/agy-composer/agy-boot-frame.txt");
    const AGY_MODAL: &str =
        include_str!("../../../tests/fixtures/agy-composer/agy-trust-modal-frame.txt");
    /// The REAL agy draft frames (2026-09-18, 80x24): a single-line draft on
    /// the prompt row, and a wrapped one with a continuation row. Provenance
    /// beside them.
    const AGY_DRAFT: &str =
        include_str!("../../../tests/fixtures/agy-composer/agy-draft-frame-80x24.txt");
    const AGY_WRAPPED_DRAFT: &str =
        include_str!("../../../tests/fixtures/agy-composer/agy-wrapped-draft-frame-80x24.txt");
    /// The REAL grok draft frames (2026-09-18, 80x24): the box and `❯` stay
    /// drawn while the input row carries text, and a wrapped draft adds
    /// continuation rail rows. Provenance beside them.
    const GROK_DRAFT: &str =
        include_str!("../../../tests/fixtures/grok-composer/grok-draft-frame-80x24.txt");
    const GROK_WRAPPED_DRAFT: &str =
        include_str!("../../../tests/fixtures/grok-composer/grok-wrapped-draft-frame-80x24.txt");

    /// A row as `capture-pane -e` renders it: the styling matters, and it is
    /// spelled the way tmux legally spells it rather than one canonical way.
    fn seg(bold: bool, dim: bool, text: &str, line: usize) -> Segment {
        Segment {
            bold,
            dim,
            inverse: false,
            fg: None,
            text: text.to_owned(),
            line,
        }
    }

    #[test]
    fn sgr_state_is_parsed_not_matched_and_a_segment_never_spans_a_row() {
        // The SAME visual state, three legal serialisations.
        for spelling in ["\u{1b}[1m›", "\u{1b}[0;1m›", "\u{1b}[2m…\u{1b}[0;1m›"] {
            let parsed = parse(spelling);
            let last = parsed.last().expect("a segment");
            assert_eq!(
                (last.bold, last.dim, last.text.as_str()),
                (true, false, "›"),
                "{spelling:?}"
            );
        }
        // …and one that leaves DIM active, which is the opposite meaning.
        let echo = parse("\u{1b}[2m…\u{1b}[1m›");
        let last = echo.last().expect("a segment");
        assert_eq!(
            (last.bold, last.dim),
            (true, true),
            "bold AND dim is an echo"
        );
        assert_eq!(
            parse("a\nb\nc"),
            vec![
                seg(false, false, "a", 0),
                seg(false, false, "b", 1),
                seg(false, false, "c", 2)
            ],
            "a run split at every newline, one row each"
        );
    }

    #[test]
    fn an_extended_colour_introducer_does_not_leak_a_bold_or_dim_parameter() {
        let parsed = parse("\u{1b}[38;5;1mx");
        assert_eq!(
            (parsed[0].bold, parsed[0].dim),
            (false, false),
            "38;5;N — the 1 is a colour index, not bold"
        );
        let truecolour = parse("\u{1b}[38;2;1;2;3mx");
        assert_eq!((truecolour[0].bold, truecolour[0].dim), (false, false));
        let after = parse("\u{1b}[38;5;1;1mx");
        assert!(
            after[0].bold,
            "a real 1 AFTER the skipped arguments still counts"
        );
    }

    #[test]
    fn inverse_video_is_tracked_and_reset_by_the_parameters_that_mean_it() {
        let inverse =
            |capture: &str| -> Vec<bool> { parse(capture).iter().map(|seg| seg.inverse).collect() };
        assert_eq!(
            inverse("\u{1b}[7ma\u{1b}[27mb\u{1b}[7mc\u{1b}[0md\u{1b}[7me\u{1b}[mf"),
            [true, false, true, false, true, false]
        );
        // A 7 inside an extended colour is a colour index, not inverse.
        assert_eq!(inverse("\u{1b}[38;5;7mx\u{1b}[48;5;7my"), [false, false]);
        assert_eq!(inverse("\u{1b}[0;2mx"), [false]);
    }

    #[test]
    fn terminal_control_that_is_not_sgr_is_consumed_rather_than_read_as_text() {
        // An OSC hyperlink is zero-width control data; leaving it in would
        // inflate a row until the border looked like occupied content.
        assert_eq!(
            parse("\u{1b}]8;;http://x\u{7}link"),
            vec![seg(false, false, "link", 0)]
        );
        assert_eq!(
            parse("\u{1b}]8;;http://x\u{1b}\\link"),
            vec![seg(false, false, "link", 0)]
        );
        // An UNTERMINATED OSC must not eat the next row.
        assert_eq!(
            parse("\u{1b}]8;;open\nnext"),
            vec![seg(false, false, "next", 1)],
            "the row boundary ends it, and the counter advances"
        );
        // A charset designator's FINAL byte must not leak into a text run: a
        // stray `B` reads as content, and a false OCCUPIED is the duplication
        // class.
        assert_eq!(parse("\u{1b}(Bx"), vec![seg(false, false, "x", 0)]);
        // A non-SGR CSI is consumed with no state change.
        assert_eq!(parse("\u{1b}[2Kx"), vec![seg(false, false, "x", 0)]);
    }

    /// A claude frame: transcript, the prompt row, the box's bottom border,
    /// then the status rows below it.
    fn claude_frame(input: &str) -> String {
        let border = "─".repeat(60);
        format!("transcript row\n\u{1b}[1m❯\u{1b}[0m\u{a0}{input}\n{border}\n  model  ~/x\n")
    }

    #[test]
    fn claude_is_idle_on_a_bare_ornament_and_occupied_on_anything_else() {
        assert_eq!(
            occupancy(&claude_frame(""), InputModel::BorderDelimited),
            Occupancy::Idle
        );
        assert_eq!(
            occupancy(
                &claude_frame("[Pasted text #1 +40 lines]"),
                InputModel::BorderDelimited
            ),
            Occupancy::Occupied,
            "the staging token is just content — the CLASS is the rule, not the text"
        );
        assert_eq!(
            occupancy(&claude_frame("half a que"), InputModel::BorderDelimited),
            Occupancy::Occupied
        );
        assert_eq!(
            occupancy("nothing but transcript\n", InputModel::BorderDelimited),
            Occupancy::Unreadable,
            "no live prompt in view is INDETERMINATE, never idle"
        );
        assert_eq!(
            occupancy("", InputModel::BorderDelimited),
            Occupancy::Unreadable
        );
    }

    #[test]
    fn a_multiline_draft_below_the_prompt_row_is_still_input() {
        let border = "─".repeat(60);
        let region =
            format!("transcript\n\u{1b}[1m❯\u{1b}[0m\u{a0}\nstill unsent\n{border}\n  model\n");
        assert_eq!(
            occupancy(&region, InputModel::BorderDelimited),
            Occupancy::Occupied,
            "a draft whose first row is blank keeps its real rows BELOW the prompt"
        );
    }

    #[test]
    fn a_full_rule_before_unsent_text_stays_inside_the_box_under_a_joined_emoji() {
        let rule = "─".repeat(40);
        let half = "x".repeat(19);
        let frame = format!(
            "{half}👩\u{200d}💻{half}\n{rule}\n❯ \n{rule}\n  unsent text\n{rule}\n  model\n"
        );
        assert_eq!(
            occupancy(&frame, InputModel::BorderDelimited),
            Occupancy::Occupied
        );
    }

    #[test]
    fn a_draft_row_that_merely_starts_with_the_border_glyph_does_not_truncate_the_box() {
        // The shipped clobber: a user pastes `─ heading` into a draft, a
        // first-cell test truncates the region there, and the unsent body
        // below it reads IDLE.
        let border = "─".repeat(60);
        let region = format!(
            "transcript\n\u{1b}[1m❯\u{1b}[0m\u{a0}\n─ user-pasted heading\nreal unsent text\n{border}\n  model\n"
        );
        assert_eq!(
            occupancy(&region, InputModel::BorderDelimited),
            Occupancy::Occupied,
            "morphology AND width, together: that row is neither"
        );
    }

    /// A codex frame: the live prompt is BOLD-and-not-dim, the box ends at a
    /// BLANK row, and the footer sits under it.
    fn codex_frame(prompt: &str, input: &str) -> String {
        format!("\u{1b}[1;2m› \u{1b}[0man earlier, submitted line\n{prompt}{input}\n\n  gpt  ~/x\n")
    }

    #[test]
    fn codex_reads_its_live_prompt_by_style_and_ignores_its_submitted_echo() {
        assert_eq!(
            occupancy(
                &codex_frame("\u{1b}[1m›\u{1b}[0m ", ""),
                InputModel::StyleDelimited
            ),
            Occupancy::Idle
        );
        assert_eq!(
            occupancy(
                &codex_frame("\u{1b}[1m›\u{1b}[0m ", "[Pasted Content 1469 chars]"),
                InputModel::StyleDelimited
            ),
            Occupancy::Occupied,
            "the unstyled staging token is content — the read that once said clear"
        );
        assert_eq!(
            occupancy(
                &codex_frame(
                    "\u{1b}[1m›\u{1b}[0m ",
                    "\u{1b}[2mtry \"explain this\"\u{1b}[0m"
                ),
                InputModel::StyleDelimited
            ),
            Occupancy::Idle,
            "a DIM placeholder suggestion is not user content"
        );
        assert_eq!(
            occupancy(
                "\u{1b}[1;2m› \u{1b}[0mjust a submitted echo\n\n  gpt\n",
                InputModel::StyleDelimited
            ),
            Occupancy::Unreadable,
            "bold AND dim is an echo, not a live prompt"
        );
        assert_eq!(
            occupancy(
                &codex_frame("\u{1b}[1m›\u{1b}[0m ", "a › typed by the user"),
                InputModel::StyleDelimited
            ),
            Occupancy::Occupied,
            "only the ANCHOR ornament is stripped; a typed one is content"
        );
    }

    #[test]
    fn an_unmodelled_tool_reads_unreadable_and_is_kept_unblocked_by_its_callers() {
        assert_eq!(
            occupancy(&claude_frame("busy"), InputModel::Unmodelled),
            Occupancy::Unreadable,
            "a box ae cannot read is never a claim of Idle"
        );
        assert!(!InputModel::Unmodelled.is_modelled() && InputModel::BorderDelimited.is_modelled());
    }

    #[test]
    fn the_start_up_markers_are_rows_the_tui_draws_not_text_on_the_screen() {
        let progress = "• Starting MCP servers (0/7): assistant-all-tools\n";
        let header = "│ model:       loading   /model to change │\n";
        assert!(initializing(progress, InputModel::StyleDelimited));
        assert!(initializing(header, InputModel::StyleDelimited));
        assert!(initializing(
            &format!("chrome\n{progress}box\n"),
            InputModel::StyleDelimited
        ));
        // A QUOTED frame is indented, and that is the whole difference: these
        // strings are in this project's own docs, so a substring scan reads
        // "initializing" forever in the pane of an agent reading them.
        assert!(!initializing(
            &format!("  {progress}"),
            InputModel::StyleDelimited
        ));
        assert!(!initializing(
            &format!("  {header}"),
            InputModel::StyleDelimited
        ));
        // An ASCII pipe is a markdown table row, not the TUI's box.
        assert!(!initializing(
            "| model:       loading   /model to change |\n",
            InputModel::StyleDelimited
        ));
        // The counter is what makes the progress row a CLASS.
        assert!(!initializing(
            "• Starting MCP servers (): x\n",
            InputModel::StyleDelimited
        ));
        assert!(!initializing(
            "•Starting MCP servers (0/7): x\n",
            InputModel::StyleDelimited
        ));
        // Settled: the value is a model, not `loading`.
        assert!(!initializing(
            "│ model:       gpt-5.6 xhigh   /model to change │\n",
            InputModel::StyleDelimited
        ));
        // And the markers are CODEX's.
        assert!(!initializing(progress, InputModel::BorderDelimited));
        assert!(!initializing(progress, InputModel::Unmodelled));
        assert!(!initializing("", InputModel::StyleDelimited));
    }

    #[test]
    fn a_transcript_echo_of_a_submitted_turn_does_not_read_as_still_staged() {
        // `❯` is NOT unique on screen: the accepted and occupied frames each
        // carry three ornament rows, and one transcript echo still carries the
        // staged token. Only the composer — the bottom-most ornament row,
        // bounded downward by the box's rule — is the input box. A containment
        // test would read the ACCEPTED turn as staged and duplicate it.
        assert!(MUSE_ACCEPTED.matches('❯').count() >= 3);
        assert!(MUSE_ACCEPTED.contains("[Pasted Content 1766 chars]"));
        assert_eq!(
            occupancy(MUSE_ACCEPTED, InputModel::BorderDelimited),
            Occupancy::Idle,
            "the token in the TRANSCRIPT is not staged content"
        );
        assert_eq!(
            occupancy(MUSE_OCCUPIED, InputModel::BorderDelimited),
            Occupancy::Occupied
        );
        assert_eq!(
            occupancy(MUSE_IDLE, InputModel::BorderDelimited),
            Occupancy::Idle,
            "a backend error in the transcript does not keep the box occupied"
        );
        assert!(!queued_submission(
            MUSE_ACCEPTED,
            InputModel::BorderDelimited
        ));
        assert!(!queued_submission(
            MUSE_OCCUPIED,
            InputModel::BorderDelimited
        ));
        assert!(!queued_submission(MUSE_IDLE, InputModel::BorderDelimited));
    }

    #[test]
    fn a_turn_claude_queued_while_busy_is_submitted_when_the_row_is_drawn_as_the_hint() {
        // Measured: `❯` NBSP, then the phrase in its OWN dim segment (2.1.280),
        // or its first cell as the cursor and the rest dim (2.1.330).
        const QUEUED: &str =
            include_str!("../../../tests/fixtures/claude-composer/claude-queued-busy.esc");
        assert!(queued_submission(QUEUED, InputModel::BorderDelimited));
        assert!(queued_submission(
            CLAUDE_QUEUED_330,
            InputModel::BorderDelimited
        ));
        assert!(queued_submission(
            &claude_row(&hint_row("Press up to edit queued messages")),
            InputModel::BorderDelimited
        ));
        // The same words typed, or with a draft beside them, are no hint.
        assert!(!queued_submission(
            &claude_frame("Press up to edit queued messages"),
            InputModel::BorderDelimited
        ));
        assert!(!queued_submission(
            &claude_frame("Press up to edit queued messages, then this draft"),
            InputModel::BorderDelimited
        ));
        assert!(!queued_submission(QUEUED, InputModel::StyleDelimited));
    }

    #[test]
    fn a_bare_queued_affordance_is_no_draft_and_anything_beside_it_is_one() {
        const QUEUED: &str =
            include_str!("../../../tests/fixtures/claude-composer/claude-queued-busy.esc");
        let border = InputModel::BorderDelimited;
        let idle = Reading {
            occupancy: Occupancy::Idle,
            cells: 0,
            rows: 0,
        };
        assert_eq!(read(QUEUED, border), idle);
        assert_eq!(
            read(
                &claude_row(&hint_row("Press up to edit queued messages")),
                border
            ),
            idle
        );
        // Typed, it is a draft: 27 cells, whatever the words say.
        assert_eq!(
            read(&claude_frame("Press up to edit queued messages"), border),
            Reading {
                occupancy: Occupancy::Occupied,
                cells: 27,
                rows: 1,
            }
        );
        assert_eq!(
            read(
                &claude_frame("Press up to edit queued messages, then this draft"),
                border
            ),
            Reading {
                occupancy: Occupancy::Occupied,
                cells: 41,
                rows: 1,
            }
        );
        // The phrase is claude's alone: in a codex box it is typed text.
        assert_eq!(
            occupancy(
                &codex_frame("\u{1b}[1m›\u{1b}[0m ", "Press up to edit queued messages"),
                InputModel::StyleDelimited
            ),
            Occupancy::Occupied
        );
    }

    /// The REAL claude 2.1.330 frames behind the "sleep, then every send
    /// abandons" bug (provenance: tests/fixtures/claude-composer/README.md):
    /// the box row of an EMPTY composer after a failed turn, the queue hint
    /// beside the cursor, and the same words TYPED as a draft.
    const CLAUDE_TRY_AGAIN: &str =
        include_str!("../../../tests/fixtures/claude-composer/claude-resend-try-again-2.1.330.esc");
    const CLAUDE_ONCE_FIXED: &str = include_str!(
        "../../../tests/fixtures/claude-composer/claude-once-fixed-resend-2.1.330.esc"
    );
    const CLAUDE_REWIND: &str =
        include_str!("../../../tests/fixtures/claude-composer/claude-rewind-hint-2.1.330.esc");
    const CLAUDE_QUEUED_330: &str =
        include_str!("../../../tests/fixtures/claude-composer/claude-queued-busy-2.1.330.esc");
    const CLAUDE_IDLE_330: &str =
        include_str!("../../../tests/fixtures/claude-composer/claude-idle-2.1.330.esc");
    const CLAUDE_TYPED_END: &str = include_str!(
        "../../../tests/fixtures/claude-composer/claude-typed-resend-cursor-end-2.1.330.esc"
    );
    const CLAUDE_TYPED_HOME: &str = include_str!(
        "../../../tests/fixtures/claude-composer/claude-typed-resend-cursor-home-2.1.330.esc"
    );
    /// Every placeholder string measured on 2.1.330 (the strings, not frames).
    const MEASURED_HINTS: [&str; 4] = [
        "Press up to edit queued messages",
        "Resend your message to try again",
        "Once fixed, resend your message",
        "Run /rewind to go back",
    ];

    /// A claude frame whose box row is `row`, spelled exactly by the caller
    /// after the measured `❯` NBSP lead-in.
    fn claude_row(row: &str) -> String {
        let rule = "─".repeat(60);
        format!("transcript row\n{rule}\n\u{1b}[39m❯\u{a0}{row}\n{rule}\n  ⏵⏵ auto mode on\n")
    }

    #[test]
    fn a_claude_hint_drawn_as_the_measured_placeholder_is_an_empty_composer() {
        let border = InputModel::BorderDelimited;
        let empty = Reading {
            occupancy: Occupancy::Idle,
            cells: 0,
            rows: 0,
        };
        for (name, frame) in [
            ("resend", CLAUDE_TRY_AGAIN),
            ("once fixed", CLAUDE_ONCE_FIXED),
            ("rewind", CLAUDE_REWIND),
            ("queued 2.1.330", CLAUDE_QUEUED_330),
            ("cursor only", CLAUDE_IDLE_330),
        ] {
            assert_eq!(read(frame, border), empty, "{name}");
            assert!(!holds_pasted(frame, border, "a pasted turn"), "{name}");
            assert!(!staged_paste(frame, border), "{name}");
        }
        // Only the queue hint says "claude took my turn into its queue"; an
        // error hint after a submit means the box cleared, never "queued".
        assert!(queued_submission(CLAUDE_QUEUED_330, border));
        for frame in [CLAUDE_TRY_AGAIN, CLAUDE_ONCE_FIXED, CLAUDE_REWIND] {
            assert!(!queued_submission(frame, border));
        }
        // The first claude capture drew the whole hint dim, no cursor cell.
        assert_eq!(
            read(
                &claude_row("\u{1b}[2mPress up to edit queued messages\u{1b}[0m"),
                border
            ),
            empty
        );
    }

    #[test]
    fn the_same_words_typed_as_a_draft_stay_occupied() {
        let border = InputModel::BorderDelimited;
        let draft = Reading {
            occupancy: Occupancy::Occupied,
            cells: 27,
            rows: 1,
        };
        // Real captures: the cursor at the end, and at the start.
        assert_eq!(read(CLAUDE_TYPED_END, border), draft);
        assert_eq!(read(CLAUDE_TYPED_HOME, border), draft);
        assert!(!queued_submission(CLAUDE_TYPED_END, border));
        assert!(!queued_submission(CLAUDE_TYPED_HOME, border));
        // Every measured hint typed by a human reads as the draft it is,
        // however the cursor sits.
        for text in MEASURED_HINTS {
            let typed_end = claude_row(&format!("{text}\u{1b}[7m \u{1b}[0m"));
            let typed_home = claude_row(&format!("\u{1b}[7m{}\u{1b}[0m{}", &text[..1], &text[1..]));
            let plain = claude_row(text);
            for frame in [typed_end, typed_home, plain] {
                assert_eq!(occupancy(&frame, border), Occupancy::Occupied, "{text}");
                assert!(!queued_submission(&frame, border), "{text}");
            }
        }
    }

    #[test]
    fn a_hint_whose_text_or_rendering_is_not_the_measured_one_is_never_empty() {
        let border = InputModel::BorderDelimited;
        let occupied = |row: &str| occupancy(&claude_row(row), border) == Occupancy::Occupied;
        // The text matches; ONE word of it is not dim.
        assert!(occupied(
            "\u{1b}[7mR\u{1b}[0;2mesend your \u{1b}[0mmessage\u{1b}[2m to try again\u{1b}[0m"
        ));
        // The first cell is neither the cursor nor dim.
        assert!(occupied(
            "R\u{1b}[2mesend your message to try again\u{1b}[0m"
        ));
        // Bold, or grey without dim: not the measured rendering.
        assert!(occupied(
            "\u{1b}[1;2mResend your message to try again\u{1b}[0m"
        ));
        assert!(occupied(
            "\u{1b}[1;7mR\u{1b}[0;2mesend your message to try again\u{1b}[0m"
        ));
        assert!(occupied(
            "\u{1b}[7mR\u{1b}[0;1;2mesend your message to try again\u{1b}[0m"
        ));
        assert!(occupied(
            "\u{1b}[38;5;246mResend your message to try again\u{1b}[0m"
        ));
        // Dim and cursor-led, but not a measured string: an unmeasured
        // sibling hint, a case change, one word more, claude's other ghost
        // text.
        for text in [
            "Resend your message to try again now",
            "resend your message to try again",
            "Press up to edit queued messages, Enter to send them now",
            "Press up to select a queued message, then Enter to edit it",
            "Taking your message back…",
            "Try \"fix lint errors\"",
        ] {
            assert!(occupied(&hint_row(text)), "{text}");
        }
        // The cursor styling covers ONE cell: a longer inverse prefix is not it.
        assert!(occupied(
            "\u{1b}[7mRe\u{1b}[0;2msend your message to try again\u{1b}[0m"
        ));
        // The hint wrapped over two rows: its cells all read as the hint's text
        // once joined, but the box holds more than the one measured row.
        assert!(occupied(
            "\u{1b}[7mR\u{1b}[0;2mesend your message to \ntry again\u{1b}[0m"
        ));
        // The hint on its row with a second row of typed text under it.
        let rule = "─".repeat(60);
        let two_rows = format!(
            "t\n{rule}\n\u{1b}[39m❯\u{a0}{}\nmore typed text\n{rule}\n",
            hint_row("Resend your message to try again")
        );
        assert_eq!(occupancy(&two_rows, border), Occupancy::Occupied);
        // A row of blanks under the hint holds nothing: still the empty box.
        let blank_row = format!(
            "t\n{rule}\n\u{1b}[39m❯\u{a0}{}\n   \n{rule}\n",
            hint_row("Resend your message to try again")
        );
        assert_eq!(occupancy(&blank_row, border), Occupancy::Idle);
        // …and a typed word beside it on the same row.
        assert!(occupied(&format!(
            "{}\u{1b}[0m typed",
            hint_row("Resend your message to try again")
        )));
    }

    #[test]
    fn a_compact_dispatch_claude_queued_is_queued_and_never_held() {
        use crate::deliver::tests::{COMPACT_DISPATCH, COMPACT_STAGED, compact_queued};
        let border = InputModel::BorderDelimited;
        let queued = compact_queued();
        assert!(holds_pasted(COMPACT_STAGED, border, COMPACT_DISPATCH));
        assert!(!queued_submission(COMPACT_STAGED, border));
        assert!(queued_submission(&queued, border));
        assert!(!holds_pasted(&queued, border, COMPACT_DISPATCH));
    }

    #[test]
    fn a_muse_composer_that_refused_the_turn_still_reads_occupied() {
        // The real refusal: the box did NOT clear, so the EXISTING retry loop
        // (still_staged -> StillStaged -> another Enter) is what answers the
        // harness's own "try again" — no vendor string is matched.
        assert_eq!(
            occupancy(MUSE_STUCK, InputModel::BorderDelimited),
            Occupancy::Occupied
        );
        assert!(
            !queued_submission(MUSE_STUCK, InputModel::BorderDelimited),
            "claude's queue affordance is inert on muse"
        );
    }

    #[test]
    fn the_muse_prompt_is_the_composer_row_and_its_bottom_rule_bounds_the_box() {
        let segments = parse(MUSE_STUCK);
        let found = prompt(&segments, false, &["❯", ">", "▌"]).expect("the live composer");
        let composer_line = segments[found.index].line;
        assert!(found.tail.starts_with('❯'));
        assert!(
            segments
                .iter()
                .any(|seg| seg.line == composer_line
                    && seg.text.contains("[Pasted Content 1494 chars]")),
            "the found prompt row is the COMPOSER row: line {composer_line}"
        );

        // A transcript echo carrying the SAME ornament must not capture the
        // read: prompt() scans bottom-up, and the composer sits below every
        // transcript row. (The captured frame itself carries one `❯`.)
        let with_echo = format!("❯ a transcript echo\n{MUSE_STUCK}");
        let echoed = parse(&with_echo);
        let picked = prompt(&echoed, false, &["❯", ">", "▌"]).expect("still the live composer");
        let picked_line = echoed[picked.index].line;
        assert!(
            echoed
                .iter()
                .any(|seg| seg.line == picked_line
                    && seg.text.contains("[Pasted Content 1494 chars]")),
            "the echo above does not capture the read; picked line {picked_line}"
        );
        assert!(picked_line > 0, "the echo really is above the composer");

        // The same captured frame with the staged token removed. It reads Idle
        // only if content_end stops at muse's bottom rule — otherwise the
        // footer BELOW the box would read as content. The real ACCEPTED frame
        // proves the cleared leg; this isolates the geometry.
        let cleared = MUSE_STUCK.replace("[Pasted Content 1494 chars]", "");
        assert_eq!(
            occupancy(&cleared, InputModel::BorderDelimited),
            Occupancy::Idle
        );
    }

    #[test]
    fn sgr_foregrounds_are_tracked_and_reset_by_the_parameters_that_mean_it() {
        let fg = |spelling: &str| parse(spelling)[0].fg;
        assert_eq!(
            fg("\u{1b}[38;2;103;108;116mx"),
            Some(Fg::Rgb(103, 108, 116))
        );
        assert_eq!(fg("\u{1b}[38;5;240mx"), Some(Fg::Indexed(240)));
        assert_eq!(
            fg("\u{1b}[31m\u{1b}[39mx"),
            None,
            "39 resets the foreground"
        );
        assert_eq!(
            fg("\u{1b}[31m\u{1b}[22mx"),
            Some(Fg::Named(31)),
            "22 is an intensity reset, never a colour one"
        );
        assert_eq!(
            fg("\u{1b}[48;2;1;2;3mx"),
            None,
            "a background is no foreground"
        );
        assert_eq!(fg("\u{1b}[38;2;1;2;3;42mx"), Some(Fg::Rgb(1, 2, 3)));
    }

    /// A Muse composer frame in the LIVE capture's spelling (2026-09-16,
    /// `.local/live-tip.esc`): chrome is `SGR 2` + truecolour `103;108;116`,
    /// the ornament is amber, and `composer` follows it.
    fn muse_frame(composer: &str) -> String {
        let rule = "\u{1b}[2m\u{1b}[38;2;103;108;116m";
        let border = "─".repeat(80);
        format!(
            "◆ lead ready. Workspace read, session museprobe. Awaiting task.\n\n\
             {rule}── \u{1b}[0m\u{1b}[38;2;138;144;152mVoice input (⌥ + v to start){rule} ────────\n\
             \u{1b}[0m\u{1b}[38;2;251;191;36m❯ {composer}\n\
             {rule}{border}\n"
        )
    }

    #[test]
    fn a_muse_placeholder_tip_is_the_boxes_own_chrome_and_never_a_draft() {
        const TIP: &str = "/goal pins a session objective with a progress bar";
        let occ = |frame: &str| occupancy(frame, InputModel::BorderDelimited);
        let tip = muse_frame(&format!("\u{1b}[38;2;103;108;116m{TIP}\u{1b}[39m"));
        assert_eq!(
            occ(&tip),
            Occupancy::Idle,
            "the tip wears the box's rule colour: chrome, not content"
        );
        // The same WORDS in the primary foreground are a draft; so is a bright
        // run beside a tip — the mutations this kills.
        let typed = muse_frame(&format!("\u{1b}[38;2;204;211;219m{TIP}\u{1b}[39m"));
        assert_eq!(occ(&typed), Occupancy::Occupied, "BRIGHT is a draft");
        let mixed = muse_frame(&format!(
            "\u{1b}[38;2;103;108;116m{TIP}\u{1b}[38;2;204;211;219m and half a sentence"
        ));
        assert_eq!(occ(&mixed), Occupancy::Occupied);
        // An UNSTYLED rule names no chrome, so nothing is presumed chrome and
        // the run stays content — the fail-safe half.
        let border = "─".repeat(60);
        let uncoloured = format!("❯ \u{1b}[38;2;103;108;116m{TIP}\u{1b}[39m\n{border}\n");
        assert_eq!(occ(&uncoloured), Occupancy::Occupied);
    }

    #[test]
    fn a_staged_chip_is_content_and_only_a_chip_alone_is_ae_own_paste() {
        // The REAL stuck frame: Muse paints the chip BOLD mid-grey, and it is
        // the composer's WHOLE content — the shape an unsent ae paste makes.
        assert_eq!(
            occupancy(MUSE_STUCK, InputModel::BorderDelimited),
            Occupancy::Occupied
        );
        assert!(staged_paste(MUSE_STUCK, InputModel::BorderDelimited));
        assert!(staged_paste(MUSE_OCCUPIED, InputModel::BorderDelimited));
        assert!(
            !staged_paste(MUSE_ACCEPTED, InputModel::BorderDelimited),
            "the echoed token in the TRANSCRIPT is not the box"
        );
        assert!(!staged_paste(MUSE_IDLE, InputModel::BorderDelimited));
        // codex spells the chip unstyled; a chip plus ANY other text is not
        // a chip, and never ours to submit.
        let codex = |input: &str| codex_frame("\u{1b}[1m›\u{1b}[0m ", input);
        assert!(staged_paste(
            &codex("[Pasted Content 1469 chars]"),
            InputModel::StyleDelimited
        ));
        assert!(!staged_paste(
            &codex("[Pasted Content 1469 chars] and then some"),
            InputModel::StyleDelimited
        ));
        // A tip is not a chip, whatever its styling.
        let tip = muse_frame("\u{1b}[38;2;103;108;116m/goal pins a session objective\u{1b}[39m");
        assert!(!staged_paste(&tip, InputModel::BorderDelimited));
        assert!(!staged_paste("", InputModel::BorderDelimited));
        assert!(!staged_paste(MUSE_STUCK, InputModel::Unmodelled));
    }

    #[test]
    fn a_composed_marker_counts_only_inside_the_bottom_composer_box() {
        // The real frames: the fresh box carries the placeholder, and the
        // blank boot frame has no box at all.
        assert!(composed_ui(OPENCODE_COMPOSED, OPENCODE));
        assert!(!composed_ui(OPENCODE_BOOT, OPENCODE));

        // A transcript echo carrying the marker with NO composer drawn is not
        // readiness — the whole-capture `contains` this replaces said it was.
        let echoed = "❯ Ask anything… quoted from an earlier turn\nplain transcript\n";
        assert!(!composed_ui(echoed, OPENCODE));
        // Transcript rails WITHOUT an edge are not the composer either.
        let quoted = "  ┃\n  ┃  reply with the single word ok\n  ┃\nplain transcript\n";
        assert!(!composed_ui(quoted, OPENCODE));

        // Main's ORIGINAL two-rail box: `write here` sits directly above the
        // edge, where the status row would be — but it parses as no status
        // grammar, so it is interior and the box refuses.
        let original = "❯ Ask anything… quoted from an earlier turn\n\n   ┃\n   ┃  write here\n   ╹▀▀▀▀▀\n   tab agents\n";
        assert!(!composed_ui(original, OPENCODE));

        // A marker visible ABOVE a drawn box does not grant readiness, and a
        // marker NAMING the box's own draft text does not either: the empty
        // interior owns the answer now, not marker presence. (`write here`
        // sits above the status row, so it is interior, not structure.)
        let boxed = "❯ Ask anything… quoted from an earlier turn\n\n   ┃\n   ┃  write here\n   ┃  Build · m · max\n   ╹▀▀▀▀▀\n   tab agents\n";
        assert!(!composed_ui(boxed, OPENCODE));
        assert!(
            !composed_ui(
                boxed,
                Composed {
                    anchor: ComposerAnchor::HeavyRail,
                    markers: &["write here"],
                    dialog: DialogSig::NONE,
                }
            ),
            "a draft is a draft whatever the markers name"
        );

        // Markers that do not cover the placeholder read it as a draft: the
        // fresh box refuses under foreign markers, fail-closed.
        assert!(
            !composed_ui(
                OPENCODE_COMPOSED,
                Composed {
                    anchor: ComposerAnchor::HeavyRail,
                    markers: &["Build", "ctrl+p commands"],
                    dialog: DialogSig::NONE,
                },
            ),
            "the placeholder is content to markers that do not name it"
        );

        // A tool with no usable composed signal never composes anything.
        assert!(!composed_ui(OPENCODE_COMPOSED, Composed::NONE));
    }

    #[test]
    fn a_rounded_box_composes_only_with_its_marker_on_a_rail_row() {
        assert!(GROK_COMPOSED.contains('╰'), "the edge is load-bearing");
        assert!(GROK_COMPOSED.contains("❯"), "the marker is load-bearing");
        assert!(composed_ui(GROK_COMPOSED, GROK));
        assert!(composed_ui(GROK_COMPOSED_NARROW, GROK), "narrow too");
        assert!(!composed_ui(GROK_BOOT, GROK));
        // Marker in scrollback above a marker-less box: the box owns it.
        let boxed = "❯ echo\n\n  ╭─╮\n  │ hi │\n  ╰─╯\n\nv\n";
        assert!(!composed_ui(boxed, GROK));
        assert!(composed_ui(&boxed.replace("hi", "❯"), GROK));
        // Marker on the EDGE row only: the ruling says rail rows.
        let edged = "  ╭─╮\n  │   │\n  ╰─❯─╯\n\nv\n";
        assert!(!composed_ui(edged, GROK));
        // `❯` survives the human's draft, so the marker alone is not
        // readiness: the REAL draft frames keep the box and the glyph with
        // text on the input row, and the wrapped one adds rail rows.
        assert!(!composed_ui(GROK_DRAFT, GROK));
        assert!(!composed_ui(GROK_WRAPPED_DRAFT, GROK));
        // Synthetic, anchored and marked: blanks only are ready.
        let empty = "  ╭─╮\n  │ ❯      │\n  ╰─╯\n\nv\n";
        let drafted = "  ╭─╮\n  │ ❯ half │\n  ╰─╯\n\nv\n";
        assert!(composed_ui(empty, GROK));
        assert!(!composed_ui(drafted, GROK));
        // A narrow clip may lose the right rail; the interior still reads.
        let clipped = "  ╭─╮\n  │ ❯\n  ╰─╯\n\nv\n";
        assert!(composed_ui(clipped, GROK));
        assert!(
            !composed_ui(&clipped.replace("❯\n", "❯ draft\n"), GROK),
            "a clipped rail row with a draft still refuses"
        );
    }

    #[test]
    fn a_rounded_box_in_output_is_not_the_composer() {
        // Same-shaped box WITH the marker, stranded above later rows.
        let output = "  ╭─╮\n  │ ❯ │\n  ╰─╯\ntranscript\nmore\nstill more\n";
        assert!(!composed_ui(output, GROK), "the bottom anchor refuses it");
    }

    #[test]
    fn a_ruled_prompt_composes_only_fenced_and_footed() {
        assert!(
            AGY_COMPOSED.contains("? for shortcuts"),
            "marker load-bearing"
        );
        assert!(composed_ui(AGY_COMPOSED, AGY));
        assert!(composed_ui(AGY_COMPOSED_NARROW, AGY), "narrow too");
        assert!(!composed_ui(AGY_BOOT, AGY));
        // The trust modal: stable, carries the model label and a `>` cursor,
        // but no rules and no footer — never composed.
        assert!(AGY_MODAL.contains("Do you trust"), "modal load-bearing");
        assert!(
            AGY_MODAL.contains("Gemini 3.8 Flash · high"),
            "label trap load-bearing"
        );
        assert!(!composed_ui(AGY_MODAL, AGY));
        assert!(!composed_ui("? for shortcuts quoted above\nplain\n", AGY));
        // The REAL draft frames: the fence stays drawn and the prompt row
        // holds the human's text — the wrapped one breaks the rule pair too.
        assert!(!composed_ui(AGY_DRAFT, AGY));
        assert!(!composed_ui(AGY_WRAPPED_DRAFT, AGY));
        // Synthetic, marker still drawn under the bottom rule: the prompt row
        // alone decides, and blanks only are ready.
        let rules = "─".repeat(40);
        let clean = format!("{rules}\n>\n{rules}\n? for shortcuts\n");
        let padded = format!("{rules}\n>   \n{rules}\n? for shortcuts\n");
        let drafted = format!("{rules}\n> half a draft\n{rules}\n? for shortcuts\n");
        assert!(composed_ui(&clean, AGY));
        assert!(composed_ui(&padded, AGY), "trailing blanks are empty");
        assert!(!composed_ui(&drafted, AGY));
    }

    #[test]
    fn an_indented_ornament_alone_cannot_prove_an_empty_box() {
        let border = InputModel::BorderDelimited;
        assert_eq!(occupancy("  ❯\n────────", border), Occupancy::Unreadable);
    }

    #[test]
    fn a_codex_side_chat_footer_still_blocks_a_box_without_its_hint() {
        let side =
            include_str!("../../../tests/fixtures/gateread/codex-side-focused-0.180.0-80x24.esc");
        let blank = side.replace("Ask a follow-up question", "                        ");
        assert_ne!(blank, side);
        assert_eq!(
            occupancy(&blank, InputModel::StyleDelimited),
            Occupancy::Unreadable
        );
    }

    /// The REAL claude folder-trust modal, escapes included as delivery reads
    /// it, at both measured sizes (provenance beside the files).
    const CLAUDE_TRUST: &str =
        include_str!("../../../tests/fixtures/claude-trust/claude-trust-modal-80x24.esc");
    const CLAUDE_TRUST_WIDE: &str =
        include_str!("../../../tests/fixtures/claude-trust/claude-trust-modal-200x50.esc");
    /// A REAL idle claude composer whose status row (98 cells) outgrows its
    /// 80-cell rule, so the width-bound `boxed` reads it as no box.
    const CLAUDE_IDLE_WIDE_STATUS: &str =
        include_str!("../../../tests/fixtures/harness-state/claude-resumed-idle-149x37.txt");

    #[test]
    fn a_selection_over_the_bottom_of_an_old_box_never_reads_idle() {
        let rule = "─".repeat(80);
        // Claude restarted in the same pane. Old status cells spoil the title.
        let frame = format!(
            "{rule}\n❯\u{a0} \n{rule}\n Trustuthisofolder?shift+tab to cycle)\n\n ❯ No, exit\n   Yes, I trust this folder\n\n enter to confirm · esc to cancel\n"
        );
        assert_ne!(
            occupancy(&frame, InputModel::BorderDelimited),
            Occupancy::Idle
        );
    }

    /// The modal's `❯ No, exit` is the bottom-most ornament row, so the box
    /// reading finds TEXT there — never an idle composer to paste into — and
    /// no rule sits over it, so no composer is DRAWN either: the human-prompt
    /// guard lets the modal through. A real composer is drawn whatever its
    /// status row's width; codex's is proven by its live style, agy's by its
    /// composed markers.
    #[test]
    fn the_claude_trust_modal_is_never_an_idle_composer_nor_a_drawn_one() {
        let border = InputModel::BorderDelimited;
        for modal in [CLAUDE_TRUST, CLAUDE_TRUST_WIDE] {
            assert!(modal.contains("Accessing"), "modal load-bearing");
            assert_eq!(occupancy(modal, border), Occupancy::Occupied);
            assert!(!composer_drawn(modal, border, Composed::NONE));
        }
        assert!(composer_drawn(
            CLAUDE_IDLE_WIDE_STATUS,
            border,
            Composed::NONE
        ));
        let style = InputModel::StyleDelimited;
        let live = codex_frame("\u{1b}[1m›\u{1b}[0m ", "");
        assert!(composer_drawn(&live, style, Composed::NONE));
        let echo_only = "\u{1b}[1;2m› \u{1b}[0man earlier, submitted line\n";
        assert!(!composer_drawn(echo_only, style, Composed::NONE));
        assert!(composer_drawn(AGY_COMPOSED, InputModel::Unmodelled, AGY));
        assert!(!composer_drawn(AGY_MODAL, InputModel::Unmodelled, AGY));
    }

    #[test]
    fn rules_in_output_above_a_modal_are_not_the_composer() {
        let rules = "─".repeat(40);
        let output = format!(
            "{rules}\n> quoted ? for shortcuts\n{rules}\nDo you trust this folder?\n> Yes\n  No, exit\n"
        );
        assert!(!composed_ui(&output, AGY), "the bottom anchor refuses it");
    }

    #[test]
    fn an_opencode_seat_with_history_composes_on_an_empty_box_at_both_sizes() {
        for frame in [OPENCODE_HISTORY_EMPTY, OPENCODE_HISTORY_EMPTY_WIDE] {
            assert!(
                !frame.contains("Ask anything"),
                "the missing placeholder is load-bearing"
            );
            assert!(frame.contains('╹'), "the edge is load-bearing");
            assert!(composed_ui(frame, OPENCODE));
        }
    }

    #[test]
    fn an_opencode_draft_in_a_box_with_history_refuses() {
        assert!(
            OPENCODE_HISTORY_DRAFT.contains("half a draft here"),
            "the draft is load-bearing"
        );
        assert!(!composed_ui(OPENCODE_HISTORY_DRAFT, OPENCODE));
    }

    #[test]
    fn a_wide_sidebar_beyond_the_edge_run_is_not_box_content() {
        // A 20-wide box; the sidebar starts past the run end.
        let edge = format!("  ╹{}", "▀".repeat(20));
        let sidebar = format!("  ┃{} /sb/path", " ".repeat(22));
        let clean = format!("  ┃\n{sidebar}\n  ┃  Build · m · max\n{edge}\n");
        assert!(composed_ui(&clean, OPENCODE));
        // The same tail with a draft INSIDE the run still refuses.
        let drafted = format!(
            "  ┃\n  ┃  half a draft{} /sb/path\n  ┃  Build · m · max\n{edge}\n",
            " ".repeat(9)
        );
        assert!(!composed_ui(&drafted, OPENCODE));
    }

    // Source-derived v2.3.2 dialog over a session composer. See the fixture README.
    const OPENCODE_HIGHLIGHTS_SESSION: &str = include_str!(
        "../../../tests/fixtures/opencode-composer/opencode-highlights-session-80x24.txt"
    );

    #[test]
    fn an_opencode_highlights_quotation_with_trailing_prose_is_not_a_modal() {
        let ready = [
            ("esc\n", "esc to close\n"),
            ("ok enter\n", "ok enter to confirm\n"),
        ]
        .map(|(label, prose)| {
            let quoted = OPENCODE_HIGHLIGHTS_SESSION.replacen(label, prose, 1);
            assert_ne!(
                quoted, OPENCODE_HIGHLIGHTS_SESSION,
                "add prose after {label:?}"
            );
            composed_ui(&quoted, OPENCODE)
        });
        assert_eq!(
            ready,
            [true, true],
            "prose after the header or footer takes the dialog's blank padding"
        );
    }

    #[test]
    fn an_opencode_highlights_dialog_keeps_alignment_with_a_double_width_backdrop_glyph() {
        // Replace two ASCII cells with one double-width glyph before the title.
        let frame = OPENCODE_HIGHLIGHTS_SESSION.replacen("Bu   What's", "界   What's", 1);
        assert_ne!(
            frame, OPENCODE_HIGHLIGHTS_SESSION,
            "change the header backdrop"
        );
        assert!(
            super::named_dialog(&frame, OPENCODE).is_some() && !composed_ui(&frame, OPENCODE),
            "the modal still has the renderer's exact alignment: {frame}"
        );
    }

    #[test]
    fn an_opencode_highlights_dialog_is_only_named_for_a_composed_signal_that_owns_it() {
        let frame = OPENCODE_HIGHLIGHTS_SESSION;
        assert!(super::named_dialog(frame, OPENCODE).is_some());
        assert_eq!(super::named_dialog(frame, Composed::NONE), None);
    }

    #[test]
    fn an_open_dialog_refuses_despite_a_drawn_and_empty_box() {
        // The narrow palette overlays an interior row, so it refuses on the
        // interior rule too; the dialog-only refusal is pinned synthetically
        // above and by the clean wide session list below.
        assert!(
            OPENCODE_PALETTE.contains("Commands"),
            "the palette is load-bearing"
        );
        assert!(!composed_ui(OPENCODE_PALETTE, OPENCODE));
        assert!(
            OPENCODE_SESSLIST_WIDE.contains("Sessions"),
            "the session list is load-bearing"
        );
        assert!(!composed_ui(OPENCODE_SESSLIST_WIDE, OPENCODE));
    }

    #[test]
    fn an_opencode_highlights_footer_must_follow_its_header() {
        let mut rows: Vec<_> = OPENCODE_HIGHLIGHTS_SESSION.lines().collect();
        let header = rows
            .iter()
            .position(|row| row.contains("What's new in "))
            .expect("the frame has a highlights header");
        let footer = rows
            .iter()
            .position(|row| row.trim() == "ok enter")
            .expect("the frame has a highlights footer");
        // Exchange the footer with the blank transcript row above the title.
        assert!(rows[header - 1].is_empty());
        rows.swap(header - 1, footer);
        let frame = format!("{}\n", rows.join("\n"));
        assert!(
            composed_ui(&frame, OPENCODE),
            "a footer above the header must leave the empty composer ready"
        );
    }

    #[test]
    fn an_opencode_highlights_footer_right_label_must_align() {
        // Shift the complete, padded label right by one cell.
        let frame = OPENCODE_HIGHLIGHTS_SESSION.replacen("ok enter\n", " ok enter\n", 1);
        assert_ne!(frame, OPENCODE_HIGHLIGHTS_SESSION);
        assert!(
            composed_ui(&frame, OPENCODE),
            "a right label outside its column must leave the empty composer ready"
        );
    }

    // Source-derived legacy footer. The home panel overlaps the composer,
    // so these cases check the name the readiness consumer would report.
    const OPENCODE_HIGHLIGHTS_HOME: &str = include_str!(
        "../../../tests/fixtures/opencode-composer/opencode-highlights-home-80x24.txt"
    );

    #[test]
    fn an_opencode_highlights_legacy_footer_scroll_label_must_align() {
        let frame = OPENCODE_HIGHLIGHTS_HOME;
        assert!(super::named_dialog(frame, OPENCODE).is_some());
        // Move one space across the label, leaving the right label in place.
        let shifted = frame.replacen("   scroll ↑/↓ ", "    scroll ↑/↓", 1);
        assert_ne!(shifted, frame);
        assert_eq!(
            super::named_dialog(&shifted, OPENCODE),
            None,
            "the legacy scroll label must start in the header title column"
        );
    }

    #[test]
    fn an_opencode_highlights_legacy_footer_gap_must_be_blank() {
        let frame = OPENCODE_HIGHLIGHTS_HOME;
        assert!(super::named_dialog(frame, OPENCODE).is_some());
        // Change one cell between the labels, preserving both columns.
        let interrupted = frame.replacen("scroll ↑/↓  ", "scroll ↑/↓ x", 1);
        assert_ne!(interrupted, frame);
        assert_eq!(
            super::named_dialog(&interrupted, OPENCODE),
            None,
            "prose between aligned legacy labels breaks the panel footer"
        );
    }

    #[test]
    fn a_dialog_refusal_needs_the_header_and_the_body_together() {
        // One drawn, empty box; the dialog rows above it vary.
        let frame = |dialog: &str| {
            format!("{dialog}  ┃\n  ┃\n  ┃  Build · m · max\n  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀\n")
        };
        let header = "     Commands                                         esc\n";
        assert!(
            composed_ui(&frame(header), OPENCODE),
            "a header without its body is transcript mention, not a dialog"
        );
        assert!(
            composed_ui(&frame("     Search\n"), OPENCODE),
            "a body without its header is just a word"
        );
        assert!(
            composed_ui(&frame(&format!("{header}\n\n\n     Search\n")), OPENCODE),
            "a body past the gap is not this dialog"
        );
        assert!(
            composed_ui(
                &frame("     Commands describe the workflow\n\n     Search\n"),
                OPENCODE
            ),
            "the dismiss word inside a longer word is not the affordance"
        );
        assert!(
            !composed_ui(&frame(&format!("{header}\n     Search\n")), OPENCODE),
            "header plus body within the gap refuses"
        );
        assert!(
            !composed_ui(&frame(&format!("{header}\n▣  Bu    Search\n")), OPENCODE),
            "transcript remnants left of the body do not hide the dialog"
        );
    }

    #[test]
    fn a_dialog_refusal_requires_both_edges_of_each_chrome_word() {
        let frame = |dismiss, body| {
            format!(
                "     Commands                         {dismiss}\n     {body}\n  ┃\n  ┃\n  ┃  Build · m · max\n  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀\n"
            )
        };
        assert!(
            !composed_ui(&frame("esc", "Search"), OPENCODE),
            "a bounded dismiss word and body still refuse"
        );
        // Leave the other word and the empty composer intact in each case.
        for (dismiss, body) in [
            ("escape", "Search"),
            ("desc", "Search"),
            ("esc", "Searchable"),
            ("esc", "WebSearch"),
        ] {
            assert!(
                composed_ui(&frame(dismiss, body), OPENCODE),
                "a longer word must leave the composer ready: {dismiss:?}, {body:?}"
            );
        }
    }

    #[test]
    fn an_unmeasured_dialog_is_refused_on_chrome_alone() {
        // A 150-wide clean box, modelling the wide case where a dialog never
        // touches the box; the picker title is one ae never measured.
        let edge = format!("  ╹{}", "▀".repeat(150));
        let picker = format!(
            "     Models                                   esc\n\n     Search\n\n  ┃\n  ┃\n  ┃  Build · m · max\n{edge}\n"
        );
        assert!(!composed_ui(&picker, OPENCODE));
        // But a bare `esc` mention with no Search body within the gap is
        // transcript talk, not a dialog.
        let mention = format!(
            "press esc to cancel\nplain transcript\nmore\nstill more\n  ┃\n  ┃\n  ┃  Build · m · max\n{edge}\n"
        );
        assert!(composed_ui(&mention, OPENCODE));
    }

    #[test]
    fn a_draft_carrying_the_separator_on_the_status_position_composes() {
        // `note · reminder` proves as structure: two non-empty fields. Accepted
        // residual, like the busy frame below — the alternative is a PERMANENT
        // refusal on any unknown status shape, and the geometry needs that
        // draft on exactly the row above the edge.
        let draft = "  ┃\n  ┃\n  ┃  note · reminder\n  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀\n";
        assert!(composed_ui(draft, OPENCODE));
    }

    #[test]
    fn a_busy_frame_keeps_the_empty_box_and_reads_composed() {
        // The `esc interrupt` row below the edge; the box itself is empty.
        // Accepted residual: delivery's busy handling owns the refusal of a
        // mid-turn paste, not this rule.
        let busy =
            "  ┃\n  ┃\n  ┃  Build · m · max\n  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀\n  ⬝⬝⬝⬝⬝⬝⬝⬝  esc interrupt\n";
        assert!(composed_ui(busy, OPENCODE));
    }

    #[test]
    fn a_status_row_with_an_unmeasured_shape_still_composes() {
        // Delivery couples to STRUCTURE, never to the effort vocabulary: an
        // unknown effort word, or a variant-less two-field row, still proves
        // the row above the edge is structure rather than a draft. (The
        // picker cell stays unobserved for both — pinned in harness_state.)
        let frame = |status: &str| format!("  ┃\n  ┃\n  ┃  {status}\n  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀\n");
        assert!(composed_ui(&frame("Build · m · reasoning"), OPENCODE));
        assert!(composed_ui(&frame("Build · m"), OPENCODE));
    }

    #[test]
    fn a_wrapped_draft_adding_rail_rows_refuses() {
        // The placeholder survives on its own row; the continuation row is
        // still a draft ae must not paste into.
        let wrapped = "  ┃\n  ┃  Ask anything… \"sugg\"\n  ┃  wrapped continuation\n  ┃  Build · m · max\n  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀\n";
        assert!(!composed_ui(wrapped, OPENCODE));
    }

    #[test]
    fn the_placeholder_prefix_with_a_rotating_suggestion_is_empty() {
        // Prefix, not equality: the suggestion rotates per launch.
        let other = "  ┃\n  ┃  Ask anything… \"Another task\"\n  ┃\n  ┃  Build · m · max\n  ╹▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀\n";
        assert!(composed_ui(other, OPENCODE));
    }

    /// Codex's idle starfield (provenance beside the fixture): braille dots on
    /// the row above the composer, on the composer row, and on the blank
    /// separator above the NON-dim footer. Beside it, the measured idle frames
    /// it must agree with.
    const CODEX_STARFIELD: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-starfield-216.esc");
    const CODEX_IDLE_155: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-idle-0.155.1-200x40.esc");
    const CODEX_IDLE_156: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-idle-0.156.1-200x40.esc");
    /// codex 0.162.1, ae's turn pasted and Enter pressed during startup: the
    /// chip stays in the composer, the footer reads `Waiting for startup`.
    const CODEX_HELD: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-held-startup-0.162.1-200x40.esc"
    );
    /// The same chip pasted mid-turn, BEFORE any Enter: footer `tab to queue
    /// message`. Genuinely staged, unsent.
    const CODEX_DRAFT: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-working-draft-0.162.1-200x40.esc"
    );
    /// codex 0.174.0 draws its box between two rules and no blank row below it.
    /// Idle at three widths, the footer wrapped over two rows at 80 and 52
    /// columns. Provenance: tests/fixtures/codex-composer/README.md.
    const CODEX_174_IDLE_80: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
    const CODEX_174_IDLE_88: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-idle-0.174.0-88x30.esc");
    const CODEX_174_IDLE_52: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-idle-0.174.0-52x30.esc");
    /// A running turn over the same empty box.
    const CODEX_174_WORKING: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-working-0.174.0-80x30.esc");
    /// Unsent drafts: one short row, one long line codex wrapped, and one with
    /// empty lines and a typed rule between two words.
    const CODEX_174_SHORT: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-typed-short-0.174.0-80x30.esc");
    const CODEX_174_WRAPPED_80: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-typed-wrapped-0.174.0-80x30.esc"
    );
    const CODEX_174_WRAPPED_52: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-typed-wrapped-0.174.0-52x30.esc"
    );
    const CODEX_174_MULTILINE: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-typed-multiline-0.174.0-80x30.esc"
    );
    /// A paste chip staged mid-turn, before any Enter.
    const CODEX_174_CHIP: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-working-draft-0.174.0-80x30.esc"
    );

    /// An occupied box holding `text`, whose blanks are no cells, on `rows`.
    fn typed(text: &str, rows: usize) -> Reading {
        Reading {
            occupancy: Occupancy::Occupied,
            cells: text.chars().filter(|ch| !ch.is_whitespace()).count(),
            rows,
        }
    }

    const EMPTY_BOX: Reading = Reading {
        occupancy: Occupancy::Idle,
        cells: 0,
        rows: 0,
    };

    #[test]
    fn an_empty_codex_box_between_two_rules_is_idle_whatever_is_drawn_under_it() {
        for (frame, name) in [
            (CODEX_174_IDLE_80, "idle 80"),
            (CODEX_174_IDLE_88, "idle 88"),
            (CODEX_174_IDLE_52, "idle 52"),
            (CODEX_174_WORKING, "working 80"),
        ] {
            assert_eq!(read(frame, InputModel::StyleDelimited), EMPTY_BOX, "{name}");
        }
    }

    #[test]
    fn a_draft_between_the_rules_is_counted_by_its_own_cells_and_nothing_under_the_box() {
        let style = InputModel::StyleDelimited;
        let line = "please review the composer detector in the delivery path and report every \
                    row it counts as content, including the footer rows below the box, before \
                    you change anything in the parser or its fixtures so that the cause is shown \
                    on a recorded frame first";
        assert_eq!(read(CODEX_174_SHORT, style), typed("fix the bug", 1));
        // The row counts are codex's own wrap at each width.
        for (frame, rows) in [(CODEX_174_WRAPPED_80, 4), (CODEX_174_WRAPPED_52, 6)] {
            assert_eq!(read(frame, style), typed(line, rows));
            assert!(holds_pasted(frame, style, line));
        }
        // Typed: `alpha`, an empty line, 90 rules codex wraps over two rows, an
        // empty line, `bravo`. The typed rule sits under the `›` indent.
        let multiline = format!("alpha{}bravo", "─".repeat(90));
        assert_eq!(read(CODEX_174_MULTILINE, style), typed(&multiline, 4));
    }

    #[test]
    fn a_paste_chip_between_the_rules_is_ae_own_staged_paste_and_not_yet_submitted() {
        let style = InputModel::StyleDelimited;
        assert_eq!(
            read(CODEX_174_CHIP, style),
            typed("[Pasted Content 1520 chars]", 1)
        );
        assert!(staged_paste(CODEX_174_CHIP, style));
        assert!(!queued_submission(CODEX_174_CHIP, style));
    }

    #[test]
    fn a_blank_row_between_the_rules_is_a_row_of_the_draft() {
        // Synthetic: the 0.174.0 layout around a draft whose first line is empty.
        let rule = "─".repeat(40);
        let frame = format!("{rule}\n\u{1b}[1m›\u{1b}[0m\n\n  bravo\n{rule}\n  model · ~/x\n");
        assert_eq!(read(&frame, InputModel::StyleDelimited), typed("bravo", 1));
    }

    #[test]
    fn only_an_equal_rule_from_column_zero_closes_the_codex_box_a_rule_opens() {
        let style = InputModel::StyleDelimited;
        let rule = "─".repeat(40);
        let boxed = |upper: &str, under: &str| {
            format!("t\n{upper}\n\u{1b}[1m›\u{1b}[0m\n{under}\n  footer\n")
        };
        assert_eq!(read(&boxed(&rule, &rule), style), EMPTY_BOX);
        // A braille dot standing on a rule cell is furniture, as everywhere.
        let dotted = format!("{}⠁{}", "─".repeat(10), "─".repeat(29));
        assert_eq!(read(&boxed(&rule, &dotted), style), EMPTY_BOX);
        assert_eq!(read(&boxed(&dotted, &rule), style), EMPTY_BOX);
        // Typed rows sit under the indent, however long the rule in them.
        let indented = format!("  {}\n{rule}", "─".repeat(38));
        assert_eq!(
            read(&boxed(&rule, &indented), style),
            typed(&"─".repeat(38), 1)
        );
        // A rule of another width, one with a word on it, or one whose first
        // cell is not drawn, closes nothing: the footer stays counted.
        for under in [
            "─".repeat(39),
            "─".repeat(41),
            format!("{} x {}", "─".repeat(20), "─".repeat(17)),
            format!("⠁{}", "─".repeat(39)),
        ] {
            let counted = typed(&format!("{under}footer").replace('⠁', ""), 2);
            assert_eq!(read(&boxed(&rule, &under), style), counted, "{under}");
        }
        // No rule over the prompt: no ruled box, and a rule under it is content.
        assert_eq!(
            read(&boxed("", &rule), style),
            typed(&format!("{rule}footer"), 2)
        );
        // The older layout under a transcript rule: its blank row still ends it.
        assert_eq!(read(&boxed(&rule, ""), style), EMPTY_BOX, "blank separator");
    }

    #[test]
    fn a_codex_turn_held_for_its_startup_reads_as_queued_and_an_unsent_one_does_not() {
        let style = InputModel::StyleDelimited;
        assert!(queued_submission(CODEX_HELD, style));
        // The box still holds the chip for the quiet gate: queued is a verdict
        // on the submit, never a claim the box is empty.
        assert_eq!(occupancy(CODEX_HELD, style), Occupancy::Occupied);
        assert!(!queued_submission(CODEX_DRAFT, style));
        for idle in [CODEX_IDLE_155, CODEX_IDLE_156, CODEX_STARFIELD] {
            assert!(!queued_submission(idle, style));
        }
        // The hold is codex's, and only a drawn footer below the box names it.
        assert!(!queued_submission(CODEX_HELD, InputModel::BorderDelimited));
        let footer = CODEX_HELD.lines().last().unwrap_or_default();
        let held_text = CODEX_HELD.replace(footer, "  model gpt-6 · ~/x");
        assert!(!queued_submission(&held_text, style));
        // Plain text carries the verdict too, whatever the footer's styling,
        // and the footer is read only BELOW the box.
        let held = |above: &str, footer: &str| {
            format!("{above}\u{1b}[1m›\u{1b}[0m [Pasted Content 70 chars]\n\n  {footer}\n")
        };
        assert!(queued_submission(
            &held("", "Waiting for startup  · esc cancel"),
            style
        ));
        assert!(!queued_submission(
            &held("  Waiting for startup  · esc cancel\n", "100% context left"),
            style
        ));
        assert!(!queued_submission(
            &held("", "Waiting for startups  · esc cancel"),
            style
        ));
        assert!(!queued_submission(&held("", "Waiting for startup"), style));
    }

    /// codex 0.174.0 holds a turn submitted during startup and names the hold on
    /// its hint row: directly under the box before the model footer is drawn,
    /// and under that footer once it is.
    const CODEX_174_HELD: &str =
        include_str!("../../../tests/fixtures/codex-composer/codex-held-startup-0.174.0-80x30.esc");
    const CODEX_174_HELD_BEFORE_THE_MODEL: &str = include_str!(
        "../../../tests/fixtures/codex-composer/codex-held-startup-draft-0.174.0-80x30.esc"
    );

    #[test]
    fn a_codex_0_174_startup_hold_is_read_under_the_model_footer_too() {
        let style = InputModel::StyleDelimited;
        for held in [CODEX_174_HELD, CODEX_174_HELD_BEFORE_THE_MODEL] {
            assert!(queued_submission(held, style), "{held}");
            assert_eq!(occupancy(held, style), Occupancy::Occupied, "{held}");
        }
        let (rule, hint) = ("─".repeat(40), "Waiting for startup  · esc cancel");
        let boxed = |above: &str, input: &str, footer: &str| {
            format!("{above}\n{rule}\n\u{1b}[1m›\u{1b}[0m {input}\n{rule}\n{footer}\n")
        };
        let wrapped = format!("  GPT-6.2-Sol high · ~/\n  w · main\n  {hint}");
        assert!(queued_submission(&boxed("t", "held", &wrapped), style));
        // The same footer without the hint, the hint over the box, and the hint
        // under an empty box hold nothing.
        let unsent = "  GPT-6.2-Sol high · ~/w\n  tab to queue message";
        assert!(!queued_submission(&boxed("t", "held", unsent), style));
        assert!(!queued_submission(&boxed(hint, "held", unsent), style));
        assert!(!queued_submission(&boxed("t", hint, unsent), style));
        assert!(!queued_submission(&boxed("t", "", &wrapped), style));
    }

    #[test]
    fn codex_booting_one_mcp_server_is_a_start_up_row_like_the_progress_counter() {
        let style = InputModel::StyleDelimited;
        // Measured on 0.162.1 with no configured server, t = 0.7 s.
        let boot = "• Booting MCP server: codex_tui (0s • esc to interrupt)\n";
        assert!(initializing(boot, style));
        assert!(initializing(&format!("chrome\n{boot}box\n"), style));
        // Measured with three slow servers: the counter spelling still holds.
        assert!(initializing(
            "• Starting MCP servers (1/4): slowa, slowb, slowc (4s • esc to interrupt)\n",
            style
        ));
        // Once the turn runs the row says `Working`, and quoted frames are
        // indented, exactly as for the counter.
        assert!(!initializing("• Working (3s • esc to interrupt)\n", style));
        assert!(!initializing(&format!("  {boot}"), style));
        assert!(!initializing("•Booting MCP server: x (0s)\n", style));
        assert!(!initializing("• Booting MCP server:\n", style));
        assert!(!initializing(boot, InputModel::BorderDelimited));
    }

    #[test]
    fn a_codex_starfield_is_furniture_and_its_footer_stays_outside_the_box() {
        for frame in [CODEX_STARFIELD, CODEX_IDLE_155, CODEX_IDLE_156] {
            assert_eq!(
                occupancy(frame, InputModel::StyleDelimited),
                Occupancy::Idle
            );
        }
        // Every styling a dot may carry, on every row the field paints.
        let footer = "\u{1b}[38;2;246;226;183mgpt-6-astra xhigh\u{1b}[39m · ~/x";
        for dot in [
            "⠁",
            "\u{1b}[1m⢀\u{1b}[0m",
            "\u{1b}[2m⠐\u{1b}[0m",
            "\u{1b}[38;2;165;165;165m⡀\u{1b}[39m",
        ] {
            let frame = |composer: &str| {
                format!("  ⠈ {dot}\n\u{1b}[1m›\u{1b}[0m{composer}\n {dot}   ⠂\n  {footer}\n")
            };
            let idle = frame(&format!(
                "{dot}\u{1b}[2mAsk Codex to do anything\u{1b}[0m {dot}"
            ));
            assert_eq!(
                occupancy(&idle, InputModel::StyleDelimited),
                Occupancy::Idle
            );
            // The letter shimmer: one placeholder cell swapped for a bright dot.
            let shimmer = frame(&format!(
                " \u{1b}[2mAsk Codex to do a\u{1b}[0m{dot}\u{1b}[2mything\u{1b}[0m"
            ));
            assert_eq!(
                occupancy(&shimmer, InputModel::StyleDelimited),
                Occupancy::Idle
            );
            let draft = frame(&format!(" fix the bug {dot}"));
            assert_eq!(
                occupancy(&draft, InputModel::StyleDelimited),
                Occupancy::Occupied,
                "a dot beside real text never hides the text"
            );
            let chip = frame(&format!(" [Pasted Content 1469 chars] {dot}"));
            assert!(staged_paste(&chip, InputModel::StyleDelimited));
        }
    }

    #[test]
    fn a_braille_only_box_is_empty_on_every_modelled_composer() {
        // The accepted residual: a run of braille and blanks alone is never
        // typed text, whoever drew it.
        assert_eq!(
            occupancy(&claude_frame("⠁ ⠈  ⢀"), InputModel::BorderDelimited),
            Occupancy::Idle
        );
        assert_eq!(
            occupancy(&claude_frame("⠁ half a que ⠈"), InputModel::BorderDelimited),
            Occupancy::Occupied
        );
        assert_eq!(
            occupancy(
                &codex_frame("\u{1b}[1m›\u{1b}[0m ", "⠁  ⠈"),
                InputModel::StyleDelimited
            ),
            Occupancy::Idle
        );
    }

    #[test]
    fn a_reading_counts_content_cells_and_their_rows_never_the_furniture() {
        let rule = "─".repeat(60);
        let draft = format!("t\n\u{1b}[1m❯\u{1b}[0m\u{a0}ab ⠁\n  c\u{a0}d\n{rule}\n  m\n");
        let reading = |occupancy, cells, rows| Reading {
            occupancy,
            cells,
            rows,
        };
        assert_eq!(
            read(&draft, InputModel::BorderDelimited),
            reading(Occupancy::Occupied, 4, 2)
        );
        assert_eq!(
            read(&claude_frame("⠁ ⠈"), InputModel::BorderDelimited),
            reading(Occupancy::Idle, 0, 0)
        );
        assert_eq!(
            read("", InputModel::BorderDelimited),
            reading(Occupancy::Unreadable, 0, 0)
        );
    }

    #[test]
    fn only_a_drawn_box_positively_holds_the_pasted_text() {
        let text = "/compact checkpoint ae-x saved; compact now, then re-read `ae brief`";
        let rule = "─".repeat(100);
        let border = InputModel::BorderDelimited;
        let boxed = |body: &str| {
            format!("transcript\n{rule}\n\u{1b}[1m❯\u{1b}[0m\u{a0}{body}\n{rule}\n  model\n")
        };
        assert!(holds_pasted(&boxed(text), border, text));
        // Wrapped at a word boundary, as claude draws it (probe 2026-09-23).
        let wrapped =
            boxed("/compact checkpoint ae-x saved; compact now, then re-read `ae\n  brief`");
        assert!(holds_pasted(&wrapped, border, text));
        assert!(!holds_pasted(&boxed(""), border, text));
        assert!(!holds_pasted(&boxed("a human draft"), border, text));
        assert!(!holds_pasted(
            &boxed(&format!("{text} and more")),
            border,
            text
        ));
        // The transcript echo of the SAME text with no box drawn around it —
        // compaction chrome below, or a blank row above — is never the box.
        let echo = format!("\u{1b}[1m❯\u{1b}[0m {text}\n\n✳ Compacting conversation…\n  ▱▱▱ 0%\n");
        assert!(!holds_pasted(&echo, border, text));
        let unfenced = format!("t\n\n\u{1b}[1m❯\u{1b}[0m {text}\n{rule}\n  model\n");
        assert!(!holds_pasted(&unfenced, border, text));
        // A rule only on one side of the row above is a heading, not the box.
        let heading = format!("t\n──── notes\n\u{1b}[1m❯\u{1b}[0m {text}\n{rule}\n  model\n");
        assert!(!holds_pasted(&heading, border, text));
        // Muse fences its box with a TITLED rule; a lone chip stands in.
        assert!(holds_pasted(MUSE_OCCUPIED, border, text));
        assert!(!holds_pasted(
            MUSE_ACCEPTED,
            border,
            "[Pasted Content 1766 chars]"
        ));
        // codex: the live style is the box.
        let codex = |input: &str| codex_frame("\u{1b}[1m›\u{1b}[0m ", input);
        let style = InputModel::StyleDelimited;
        assert!(holds_pasted(&codex(text), style, text));
        assert!(holds_pasted(
            &codex("[Pasted Content 70 chars] ⠁"),
            style,
            text
        ));
        assert!(!holds_pasted(&codex(""), style, text));
        assert!(!holds_pasted(&boxed(text), InputModel::Unmodelled, text));
    }

    #[test]
    fn an_emptied_box_keeps_the_screen_and_drops_the_draft_and_claudes_hint() {
        let frame = include_str!("../../../tests/fixtures/paste-proof/claude-words.esc");
        let all = |frame: &str| {
            let printed = super::plain_text(frame);
            printed
                .split('\n')
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        };
        let printed = all(frame);
        // The hint, the top rule, six rows of draft, then the bottom rule.
        assert!(printed[30].trim_start().starts_with("ctrl+g to edit in "));
        assert!(printed[32].starts_with('❯') && printed[37].contains("end of it"));
        let emptied = |frame: &str| {
            let screen = super::emptied(frame, InputModel::BorderDelimited, "❯").expect("a box");
            screen
                .split('\n')
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        };
        let rest = ["❯".to_owned()];
        let expected = [&printed[..30], &printed[31..32], &rest, &printed[38..]].concat();
        assert_eq!(emptied(frame), expected);
        // Another indented row above the box is the screen's own, and stays.
        let other = frame.replace("ctrl+g to edit in ", "press up to edit in ");
        let printed = all(&other);
        let expected = [&printed[..32], &rest, &printed[38..]].concat();
        assert_eq!(emptied(&other), expected);
        assert_eq!(super::emptied(frame, InputModel::Unmodelled, "❯"), None);
        assert_eq!(
            super::emptied("no box", InputModel::BorderDelimited, "❯"),
            None
        );
    }

    /// The reply body the `claude-scrolled-*` frames were captured with.
    fn scrolled_payload() -> String {
        let words = (1..=13)
            .map(|n| format!("The quick brown fox jumps over the lazy dog {n:02}. "))
            .collect::<Vec<_>>()
            .concat();
        format!(
            "⟦ae:msg from @fixture:lead⟧\n[ae-20261205T160044Z-0000feed] {words}End of the fixture reply."
        )
    }

    /// A claude 2.1.336 box scrolled past its `❯` row holds a draft: it reads
    /// Occupied on the rows it shows, never Idle or Unreadable, and never
    /// proves the paste, which the same draft unscrolled at 110x35 does.
    #[test]
    fn a_scrolled_claude_box_is_occupied_and_proves_no_paste() {
        let border = InputModel::BorderDelimited;
        let payload = scrolled_payload();
        for frame in [
            include_str!(
                "../../../tests/fixtures/harness-state/claude-scrolled-above-2.1.336-80x24.esc"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/claude-scrolled-above-2.1.337-80x24.esc"
            ),
            include_str!(
                "../../../tests/fixtures/harness-state/claude-scrolled-both-2.1.337-80x24.esc"
            ),
        ] {
            let reading = read(frame, border);
            assert_eq!(reading.occupancy, Occupancy::Occupied);
            assert_eq!(reading.rows, 7, "the seven visible draft rows, no footer");
            assert!(!holds_pasted(frame, border, &payload));
            assert!(!staged_paste(frame, border));
            assert_eq!(super::content(frame, border), None);
        }
        let tall = include_str!(
            "../../../tests/fixtures/harness-state/claude-tall-draft-2.1.336-110x35.esc"
        );
        let below = include_str!(
            "../../../tests/fixtures/harness-state/claude-scrolled-below-2.1.337-80x24.esc"
        );
        let reading = read(below, border);
        assert_eq!(reading.occupancy, Occupancy::Occupied);
        assert_eq!(reading.rows, 7, "the prompt row and six more, no footer");
        assert!(!holds_pasted(below, border, &payload));
        assert_eq!(super::content(below, border), None);
        assert_eq!(super::box_rows(below, border), None);
        assert_eq!(occupancy(tall, border), Occupancy::Occupied);
        assert!(
            holds_pasted(tall, border, &payload),
            "the unscrolled control"
        );
        // A scrolled border quoted in the transcript above a fenced live box
        // is no box: the live box still proves its payload.
        let quoted = format!("─── ↑ 2 more {}\n{tall}", "─".repeat(60));
        assert!(holds_pasted(&quoted, border, &payload), "a quoted border");
    }

    /// What a clipped box shows never decides it: blank rows, a lone chip-shaped
    /// row or a draft row that starts with `❯` under the scrolled border still
    /// read Occupied, and no chip is recognised, so no wait pastes over or
    /// flushes the hidden draft.
    #[test]
    fn a_clipped_box_showing_blanks_or_a_chip_is_still_occupied() {
        let border = InputModel::BorderDelimited;
        let rule = "─".repeat(80);
        let scrolled = format!("─── ↑ 3 more {}", "─".repeat(67));
        let footer = "  ⏵⏵ bypass permissions on (shift+tab to cycle)";
        for shown in [
            "\n\n",
            "  [Pasted Content 12 chars]\n",
            "  ❯ [Pasted Content 12 chars]\n",
        ] {
            let frame = format!("transcript\n{scrolled}\n{shown}{rule}\n{footer}\n");
            assert_eq!(occupancy(&frame, border), Occupancy::Occupied, "{shown:?}");
            assert!(!staged_paste(&frame, border), "{shown:?}");
            assert!(!holds_pasted(&frame, border, "[Pasted Content 12 chars]"));
            assert_eq!(super::content(&frame, border), None, "{shown:?}");
        }
    }

    /// The reconstructed cloud-memory frame: a rule, the question, two
    /// options and a hint, with no composer.
    const CLOUD_MEMORY: &str =
        include_str!("../../../tests/fixtures/claude-cloud-memory/claude-cloud-memory-80x24.txt");

    fn question(frame: &str) -> Option<String> {
        super::open_question(frame, InputModel::BorderDelimited, Composed::NONE)
    }

    #[test]
    fn an_open_question_is_the_last_question_row_of_a_pane_without_a_composer() {
        assert_eq!(
            question(CLOUD_MEMORY).as_deref(),
            Some("Turn on cloud memory for local sessions?")
        );
        let two = "First question?\n\nSecond question?\n\n❯ Yes\n  No\n";
        assert_eq!(question(two).as_deref(), Some("Second question?"));
        assert_eq!(question("nothing asked\n❯ Yes\n  No\n"), None);
        assert_eq!(question(""), None);
    }

    #[test]
    fn an_open_question_is_pane_text_cleaned_to_one_line() {
        let raw = "\u{1b}[31m│ Allow \tcustom\u{7}\u{a0} hook? │\u{1b}[0m\r\n";
        assert_eq!(question(raw).as_deref(), Some("Allow custom hook?"));
        let osc = "\u{1b}]0;title\u{7}Really delete?\u{1b}[2K\n";
        assert_eq!(question(osc).as_deref(), Some("Really delete?"));
    }

    #[test]
    fn an_open_question_is_cut_to_the_cap_and_a_cut_ends_in_an_ellipsis() {
        let at_cap = format!("{}?", "q".repeat(super::QUESTION_CAP - 1));
        assert_eq!(at_cap.chars().count(), super::QUESTION_CAP);
        assert_eq!(question(&at_cap), Some(at_cap.clone()));
        let over = format!("{}?", "q".repeat(super::QUESTION_CAP));
        let cut = question(&over).expect("a question over the cap is cut, not dropped");
        assert_eq!(cut.chars().count(), super::QUESTION_CAP);
        assert!(cut.ends_with('…') && cut.starts_with("qqq"), "{cut}");
        let wide = format!("{}?", "界".repeat(super::QUESTION_CAP));
        let cut = question(&wide).expect("a wide question is cut by characters");
        assert_eq!(cut.chars().count(), super::QUESTION_CAP);
    }

    #[test]
    fn an_open_question_reads_only_the_last_non_empty_rows() {
        let after = |count: usize| {
            let rows: Vec<String> = (0..count).map(|row| format!("row {row}")).collect();
            format!("Old question?\n\n{}\n", rows.join("\n\n"))
        };
        assert_eq!(
            question(&after(super::QUESTION_ROWS - 1)).as_deref(),
            Some("Old question?"),
            "the twentieth row from the bottom is read"
        );
        assert_eq!(
            question(&after(super::QUESTION_ROWS)),
            None,
            "the twenty-first is not"
        );
    }

    /// A style-delimited composer (codex) is drawn live only by its BOLD
    /// prompt: read from a capture with its escapes, a busy seat with a question
    /// in its transcript asks nothing; the same frame stripped to plain text
    /// shows no live prompt, which is why the capture keeps its escapes.
    #[test]
    fn an_open_question_names_nothing_over_a_live_codex_composer() {
        let style = InputModel::StyleDelimited;
        let live = format!(
            "Should I go on?\n{}",
            codex_frame("\u{1b}[1m›\u{1b}[0m ", "")
        );
        assert!(composer_drawn(&live, style, Composed::NONE));
        assert_eq!(super::open_question(&live, style, Composed::NONE), None);
        let stripped = super::plain_text(&live);
        assert!(!composer_drawn(&stripped, style, Composed::NONE));
        assert_eq!(
            super::open_question(&stripped, style, Composed::NONE).as_deref(),
            Some("Should I go on?")
        );
    }

    #[test]
    fn an_open_question_names_nothing_over_a_drawn_composer() {
        let border = InputModel::BorderDelimited;
        let quoted = format!("Should I go on?\n{CLAUDE_IDLE_WIDE_STATUS}");
        assert!(composer_drawn(&quoted, border, Composed::NONE));
        assert_eq!(question(&quoted), None);
        let opencode = ToolKind::OpenCode.adapter().input;
        let boxed = format!("Is this fine?\n{OPENCODE_COMPOSED}");
        assert!(composer_drawn(&boxed, opencode.model, opencode.composed));
        assert_eq!(
            super::open_question(&boxed, opencode.model, opencode.composed),
            None
        );
    }
}
