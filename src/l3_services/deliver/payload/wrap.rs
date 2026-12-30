//! Rows of a pasted draft, measured in Claude 2.1.358 and Codex 0.180.0.
//! Compare the whole drawing. A break can change a row much later.

use super::{InputModel, terminal_cell_width};

/// A byte boundary in the original line. Keep combining marks with their base
/// when cutting a word, and keep every byte for the comparison.
struct Sign {
    start: usize,
    ch: char,
    cells: usize,
}

fn signs(line: &str) -> Vec<Sign> {
    let mut signs: Vec<Sign> = Vec::new();
    for (start, ch) in line.char_indices() {
        let cells = terminal_cell_width(ch);
        if cells == 0
            && let Some(base) = signs.last_mut()
        {
            if ch == '\u{fe0f}' {
                base.cells = 2;
            }
        } else {
            signs.push(Sign { start, ch, cells });
        }
    }
    signs
}

fn width(signs: &[Sign]) -> usize {
    signs.iter().map(|s| s.cells).sum()
}

/// Both the fit check and the proof read this drawing. Without a measured
/// edge, only literal lines can be proved.
pub(super) fn rows(text: &str, model: InputModel, edge: Option<usize>) -> Option<Vec<&str>> {
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let Some(edge) = edge else {
            rows.push(line.trim_end_matches(' '));
            continue;
        };
        let edge = edge.max(1);
        let marks = signs(line);
        match model {
            InputModel::BorderDelimited => claude(line, &marks, edge, &mut rows),
            InputModel::StyleDelimited => codex(line, &marks, edge, &mut rows)?,
            InputModel::Unmodelled => return None,
        }
    }
    Some(rows)
}

/// Claude charges each blank, even the one carried over a full row. Only
/// the first row of a hard line shows its indentation. For a long word,
/// use the space left here if that costs no more rows than starting fresh.
fn claude<'a>(line: &'a str, marks: &[Sign], edge: usize, rows: &mut Vec<&'a str>) {
    let visible = |start: usize, end: usize| {
        let row = line[start..end].trim_end_matches(' ');
        if start == 0 {
            row
        } else {
            row.trim_start_matches(' ')
        }
    };
    let mut start = 0;
    let mut used = 0;
    for word in marks.split_inclusive(|s| s.ch == ' ') {
        let size = width(word) - usize::from(word.last().is_some_and(|s| s.ch == ' '));
        let needed = if size > edge {
            (size - 1) % edge + 1
        } else {
            size
        };
        if used > 0 && used + needed > edge {
            rows.push(visible(start, word[0].start));
            start = word[0].start;
            used = 0;
        }
        for sign in word {
            if used > 0 && used + sign.cells > edge {
                rows.push(visible(start, sign.start));
                start = sign.start;
                used = 0;
            }
            used += sign.cells;
        }
    }
    rows.push(visible(start, line.len()));
}

// Codex uses different breaks within a word and across a run of blanks.
// Only the measured punctuation belongs here: a guess could prove an edit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Opening,
    Quote,
    Bracket,
    Closing,
    Point,
    After,
    Affix,
    Dash,
    Wide,
    Word,
    Hyphen,
    Blank,
}

use Class::{
    Affix, After, Blank, Bracket, Closing, Dash, Hyphen, Opening, Point, Quote, Wide, Word,
};

fn class(sign: &Sign) -> Option<Class> {
    let ch = sign.ch;
    if sign.cells == 2 && terminal_cell_width(ch) != 2 {
        return Some(Wide);
    }
    Some(match ch {
        ' ' => Blank,
        '-' => Hyphen,
        '—' => Dash,
        '(' | '[' | '{' | '⟦' | '„' | '‚' => Opening,
        '"' | '\'' | '“' | '”' | '‘' | '’' | '«' | '»' | '›' | '‹' => Quote,
        ')' | ']' => Bracket,
        '}' | '⟧' | '❯' => Closing,
        ',' | '.' | ':' | ';' => Point,
        '!' | '?' | '/' | '|' | '–' | '‐' | '…' => After,
        '$' | '%' | '+' | '\\' | '€' | '°' | '−' | '±' | '′' | '″' => Affix,
        _ if "✉⏰⌛⏳⛔🧠🤷🟢🟡🚀🔥👍🎉".contains(ch)
            || (sign.cells == 2 && ch.is_alphanumeric()) => Wide,
        _ if ch.is_alphanumeric() || "#&*<=>@^_`~§·×•←→↑↓↔↳⇒≤≥≠≈≡∷¬½™©─│└├┌┐┘═▌▔■□●○◯◆◈◉◌◐◔▶▸▹▾★☐☑⚠⚙✓✔✗✘✖✻⎿⏵⏸⏺⌃✅❌❗❓⭐✨🔴".contains(ch) => Word,
        _ => return None,
    })
}

fn may_end(left: Class, right: Class) -> bool {
    match left {
        Word => matches!(right, Dash | Wide),
        Affix => matches!(right, Affix | Dash),
        Point => matches!(right, Opening | Affix | Dash | Wide),
        Bracket => matches!(right, Opening | Dash | Wide),
        Closing => matches!(right, Opening | Word | Dash | Wide),
        After | Wide => matches!(right, Opening | Affix | Word | Dash | Wide),
        Dash => matches!(right, Opening | Affix | Word | Wide),
        Opening | Quote | Hyphen | Blank => false,
    }
}

fn breaks(marks: &[Sign]) -> Option<Vec<usize>> {
    let mut places = Vec::new();
    let mut previous = None;
    let mut left = Blank;
    for (at, sign) in marks.iter().enumerate() {
        let right = class(sign)?;
        let split = if left == Blank {
            !"!?)]}⟧❯,.:;/".contains(sign.ch)
                && !matches!(
                    (previous, right),
                    (Some(Opening), _) | (Some(Quote), Opening) | (Some(Dash), Dash)
                )
        } else {
            may_end(left, right) && !(marks[at - 1].ch == '/' && sign.ch.is_ascii_digit())
        };
        if at > 0 && right != Blank && split {
            places.push(at);
        }
        if right != Blank {
            previous = Some(right);
        }
        left = right;
    }
    // A final hyphen consumes the last ordinary break in Codex.
    if marks.last().is_some_and(|s| s.ch == '-') {
        places.pop();
    }
    places.push(marks.len());
    Some(places)
}

/// How many cells the first pass reserves at this place in a word.
#[derive(Clone, Copy, Default)]
struct Plan {
    new_row: bool,
    need: usize,
}

/// Codex fills rows twice. The first pass fits pieces, cutting an overlong
/// piece at the edge. A hyphen inside an identifier ends a piece as well.
fn plan(word: &[Sign], edge: usize, mut used: usize, layout: &mut [Plan]) -> usize {
    let mut remaining = width(word);
    let mut start = 0;
    for end in 1..=word.len() {
        let hyphen = end >= 2
            && end < word.len()
            && word[end - 1].ch == '-'
            && word[end - 2].ch.is_alphanumeric()
            && word[end].ch.is_alphanumeric();
        if end != word.len() && !hyphen {
            continue;
        }
        let mut at = start;
        while at < end {
            let mut size = word[at].cells;
            let mut stop = at + 1;
            while stop < end && size + word[stop].cells <= edge {
                size += word[stop].cells;
                stop += 1;
            }
            if used + size > edge {
                // The second pass leaves initial blanks of this piece on
                // the row above. They still count for the preceding word.
                if let Some(offset) = word[at..stop].iter().position(|sign| sign.ch != ' ') {
                    layout[at + offset].new_row = true;
                }
                if at == start {
                    layout[at].need = remaining;
                }
                used = 0;
            }
            used += size;
            remaining -= size;
            at = stop;
        }
        start = end;
    }
    used
}

/// At a joint keep the rest of the word. After a blank keep only the
/// part of the word on this planned row. Measure that part once from
/// the right, even when a piece contains a long run of blanks.
fn plan_rows(marks: &[Sign], edge: usize) -> Option<Vec<Plan>> {
    let mut layout = vec![Plan::default(); marks.len()];
    let mut begin = 0;
    let mut used = 0;
    for end in breaks(marks)? {
        let mut core = end;
        while core > begin && marks[core - 1].ch == ' ' {
            core -= 1;
        }
        used = plan(&marks[begin..core], edge, used, &mut layout[begin..core]);
        used += end - core;
        let mut cells = 0;
        for at in (begin..core).rev() {
            cells += marks[at].cells;
            if at > 0 && marks[at - 1].ch == ' ' {
                layout[at].need = cells;
            }
            if layout[at].new_row {
                cells = 0;
            }
        }
        begin = end;
    }
    Some(layout)
}

/// The second pass draws signs. Interior blanks can hang over the edge.
/// Leading and final blanks occupy real cells. A full hard line always
/// has one extra row for the cursor, even when another line follows.
fn codex<'a>(line: &'a str, marks: &[Sign], edge: usize, rows: &mut Vec<&'a str>) -> Option<()> {
    let size = width(marks);
    let last = line.trim_end_matches(' ');
    if size <= edge {
        rows.push(last);
        if size == edge {
            rows.push("");
        }
        return Some(());
    }
    let layout = plan_rows(marks, edge)?;
    let mut start = 0;
    let mut used = 0;
    let mut seen = false;
    for (sign, place) in marks.iter().zip(layout) {
        let blank = sign.ch == ' ';
        let hangs = blank && seen && sign.start < last.len();
        if (seen && !blank && place.need > 0 && used + place.need > edge)
            || (!hangs && used > 0 && used + sign.cells > edge)
        {
            rows.push(line[start..sign.start].trim_end_matches(' '));
            start = sign.start;
            used = 0;
            seen = false;
        }
        used += sign.cells;
        seen |= !blank;
    }
    rows.push(line[start..].trim_end_matches(' '));
    if used >= edge {
        rows.push("");
    }
    Some(())
}
