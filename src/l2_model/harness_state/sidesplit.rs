//! Codex draws a focused composer between two rules. With /side open
//! both rules stop at the divider, even when the two prompts are on
//! different rows. Gate, proof and watchdog must use the same cells.

use super::{Segment, rule_cells};
use crate::event_text::terminal_cell_width;

/// Count a lower bound only for glyphs whose cells survive shaping.
/// Flags, joined emoji and combining scripts can occupy fewer cells
/// than their individual characters. The upper bound counts them all.
fn fixed_cells(ch: char) -> bool {
    matches!(ch,
        ' '..='~' | '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{24f}'
        | '\u{391}'..='\u{482}' | '\u{48a}'..='\u{52f}'
        | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205e}'
        | '\u{2190}'..='\u{27bf}' | '\u{3000}'..='\u{3029}'
        | '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30fc}'
        | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}')
}

enum Divider {
    Unique(usize),
    Prefix(usize),
}

/// A table in either thread can contain literal bars. Where shaping leaves
/// several possible cuts, only the text before all of them is certainly
/// on the left. Keep that prefix only for indented transcript detail.
fn divider(row: &str, width: usize) -> Option<Divider> {
    let (mut least, mut most) = (0, 0);
    let mut found = None;
    for (at, ch) in row.char_indices() {
        if least > width {
            break;
        }
        if ch == '│' && most >= width {
            if let Some(first) = found {
                return (row.starts_with("  ") && row.find('│') == Some(first))
                    .then_some(Divider::Prefix(first));
            }
            found = Some(at);
        }
        let cells = terminal_cell_width(ch);
        most += cells + usize::from(ch == '\u{fe0f}');
        if fixed_cells(ch) {
            least += cells;
        }
    }
    found.map(Divider::Unique)
}

pub(super) fn tabs(row: &str) -> bool {
    row.contains('×') && row.trim_end().ends_with("+  ›")
}

/// A visible split without a proven main box reads as no frame at all.
/// A lone divider in a draft proves nothing about the pane.
pub(super) fn project(capture: &str, segments: &mut Vec<Segment>) -> Option<usize> {
    if !capture.contains('│') {
        return None;
    }
    let plain = crate::sgr::plain_rows(segments);
    // A quoted tab bar or table in the transcript or scrollback is
    // history. A live divider reaches the last printed row.
    if !plain
        .lines()
        .next_back()
        .is_some_and(|row| row.contains('│'))
        || !plain
            .lines()
            .any(|row| row.starts_with('─') && row.contains("─│") || row.contains('│') && tabs(row))
    {
        return None;
    }
    if let Some(width) = cut(&plain, segments, capture.contains('\u{1b}')) {
        return Some(width);
    }
    segments.clear();
    None
}

/// The right tab bar starts the split. Earlier rows can be shell history.
/// The final left rule and the rule just over the last left prompt must
/// meet the same divider. A redraw with either rule missing has no proof.
fn cut(plain: &str, segments: &mut Vec<Segment>, styled: bool) -> Option<usize> {
    let rows: Vec<_> = plain.lines().collect();
    let width = rows
        .iter()
        .rev()
        .find_map(|row| rule_cells(row.split_once('│')?.0))?;
    // Follow the divider back through the screen. The first tab bar on
    // its right owns the column. Later ones can be quoted in either chat.
    let top = rows
        .iter()
        .enumerate()
        .rev()
        .map_while(|(line, row)| Some((line, divider(row, width)?)))
        .filter_map(|(line, split)| match split {
            Divider::Unique(at) if tabs(&rows[line][at..]) => Some(line),
            _ => None,
        })
        .last()?;
    let screen = &rows[top..];
    let mut left = Vec::new();
    let mut side = false;
    let mut last_prefix = None;
    for (line, row) in screen.iter().enumerate() {
        let at = match divider(row, width)? {
            Divider::Unique(at) => {
                side |= row[at..].starts_with("│›");
                at
            }
            Divider::Prefix(at) => {
                last_prefix = Some(line);
                at
            }
        };
        left.push(&row[..at]);
    }
    let prompt = left.iter().rposition(|row| row.starts_with('›'))?;
    // Even an indented continuation can hold a draft. From the upper
    // rule through the footer every single cut must be unique.
    let upper = prompt.checked_sub(1)?;
    if !side
        || last_prefix.is_some_and(|line| line >= upper)
        || rule_cells(left[upper]) != Some(width)
        || !left[prompt + 1..]
            .iter()
            .any(|row| rule_cells(row) == Some(width))
    {
        return None;
    }
    if styled
        && !segments
            .iter()
            .find(|seg| seg.line == top + prompt)
            .is_some_and(|seg| seg.bold && !seg.dim && seg.text.starts_with('›'))
    {
        return None;
    }
    let mut bytes: Vec<_> = left.iter().map(|row| row.len()).collect();
    segments.retain_mut(|seg| {
        let Some(at) = seg.line.checked_sub(top) else {
            return true;
        };
        let Some(room) = bytes.get_mut(at) else {
            return false;
        };
        seg.text.truncate(*room);
        *room -= seg.text.len();
        !seg.text.is_empty()
    });
    Some(width)
}
