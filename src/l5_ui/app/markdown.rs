//! Inert Markdown: offset events cached once, bounded semantic rows per width.
use std::cell::Cell;
use std::ops::Range;

use crate::console::wrap::split_row;
use crate::event_text::cell;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
use ratatui_core::buffer::CellWidth;
use ratatui_core::style::Style;
use ratatui_core::text::Span;

use super::highlight::{self, Scanner, Token};
use super::reader;
use crate::board::terminal_text;

pub const MAX_ROWS: usize = 50_000;
pub const MAX_CELLS: usize = 2_000_000;
pub const MAX_COLUMNS: usize = 32;
pub const MAX_TABLE_WIDTH: usize = 240;
pub const MAX_DEPTH: usize = 32;

/// How many rows and cells one layout may charge before it refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub rows: usize,
    pub cells: usize,
}

impl Budget {
    /// The file reader's bound.
    pub const READER: Self = Self {
        rows: MAX_ROWS,
        cells: MAX_CELLS,
    };
    /// One chat-lane turn's bound.
    pub const LANE: Self = Self {
        rows: 2_000,
        cells: 200_000,
    };
}

impl Default for Budget {
    fn default() -> Self {
        Self::READER
    }
}

/// Layout modes that leave the mapping itself alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Opts {
    /// A soft line break ends the row (a chat report), where `CommonMark`
    /// joins it with a space (a file).
    pub soft_break_row: bool,
}

/// Where a row's piece sits in [`Rendered::lines`]: the line, the byte it
/// starts at, its length and the byte offset on the drawn row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    pub line: usize,
    pub from: usize,
    pub len: usize,
    pub gap: usize,
}

/// Independent semantic attributes, combined for nested inline spans.
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent Markdown marks compose"
)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Marks {
    pub heading: Option<u8>,
    pub strong: bool,
    pub emphasis: bool,
    pub strike: bool,
    pub code: bool,
    pub code_block: bool,
    pub quote: bool,
    pub link: bool,
    pub target: bool,
    pub html: bool,
    pub note: bool,
    /// What a tagged fence's text is, when its language is known; `Plain` anywhere else.
    pub syn: Token,
}

#[must_use]
pub fn is_markdown(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown")
    })
}

#[derive(Debug, Default)]
struct Row {
    text: String,
    marks: Vec<(usize, Marks)>,
    line: usize,
    cuts: Vec<Cut>,
}

/// Output owns only budgeted rows; a global refusal discards all of them.
#[derive(Debug, Default)]
pub struct Rendered {
    rows: Vec<Row>,
    lines: Vec<String>,
    budget: Budget,
    cells: usize,
    notes: usize,
    refusal: Option<&'static str>,
    gap: bool,
}

impl Rendered {
    #[must_use]
    pub fn rows(&self) -> usize {
        self.rows.len()
    }
    #[must_use]
    pub fn text(&self, row: usize) -> Option<&str> {
        self.rows.get(row).map(|r| r.text.trim_end_matches(' '))
    }
    #[must_use]
    pub fn marks(&self, row: usize, byte: usize) -> Marks {
        self.rows
            .get(row)
            .and_then(|r| r.marks.iter().rev().find(|(at, _)| *at <= byte))
            .map_or_else(Marks::default, |(_, marks)| *marks)
    }
    #[must_use]
    pub fn line_of(&self, row: usize) -> usize {
        self.rows.get(row).map_or(0, |r| r.line)
    }
    #[must_use]
    pub fn row_of(&self, line: usize) -> usize {
        let end = self.rows.partition_point(|r| r.line < line.max(1));
        let anchor = self.rows.get(end.saturating_sub(1)).map_or(0, |r| r.line);
        self.rows.partition_point(|r| r.line < anchor)
    }
    #[must_use]
    pub fn notes(&self) -> usize {
        self.notes
    }
    #[must_use]
    pub fn refusal(&self) -> Option<&'static str> {
        self.refusal
    }
    /// The cells the rows charged against the budget.
    #[must_use]
    pub fn cells(&self) -> usize {
        self.cells
    }
    /// The displayed, unwrapped lines the rows were cut from.
    #[must_use]
    pub fn lines(&self) -> &[String] {
        &self.lines
    }
    /// The origin of a row with one piece.
    #[must_use]
    pub fn cut(&self, row: usize) -> Option<Cut> {
        match self.cuts(row) {
            [one] => Some(*one),
            _ => None,
        }
    }

    /// The slices of logical lines in display order. A wrapped grid row
    /// can carry a piece of each column, with padding and borders between.
    #[must_use]
    pub fn cuts(&self, row: usize) -> &[Cut] {
        self.rows.get(row).map_or(&[], |r| r.cuts.as_slice())
    }
    /// The blanks that end `row`: a code row's padding to its width.
    #[must_use]
    pub fn pad(&self, row: usize) -> usize {
        let blanks = |r: &Row| r.text.len() - r.text.trim_end_matches(' ').len();
        self.rows.get(row).map_or(0, blanks)
    }
    /// The mark changes along `row`, by byte offset into its text.
    #[must_use]
    pub fn runs(&self, row: usize) -> &[(usize, Marks)] {
        self.rows.get(row).map_or(&[], |r| r.marks.as_slice())
    }
    /// Bytes this value keeps allocated, counting capacity: the rows, their
    /// text, marks, origin slices and the displayed lines.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        use std::mem::size_of;
        let rows: usize = self
            .rows
            .iter()
            .map(|r| {
                r.text.capacity()
                    + r.marks.capacity() * size_of::<(usize, Marks)>()
                    + r.cuts.capacity() * size_of::<Cut>()
            })
            .sum();
        let lines: usize = self.lines.iter().map(String::capacity).sum();
        size_of::<Self>()
            + self.rows.capacity() * size_of::<Row>()
            + self.lines.capacity() * size_of::<String>()
            + rows
            + lines
    }

    /// Ask for one blank row before the next row: never first, never last.
    fn separate(&mut self) {
        self.gap = true;
    }

    fn push(&mut self, mut row: Row, cells: usize) -> bool {
        if std::mem::take(&mut self.gap) && !self.rows.is_empty() && !self.push(Row::default(), 0) {
            return false;
        }
        let why = if self.rows.len() >= self.budget.rows {
            Some("too large to render (rows limit)")
        } else if cells > self.budget.cells.saturating_sub(self.cells) {
            Some("too large to render (cells limit)")
        } else {
            None
        };
        if let Some(why) = why {
            self.rows.clear();
            self.lines.clear();
            self.cells = 0;
            self.notes = 0;
            self.refusal = Some(why);
            return false;
        }
        row.line = row.line.max(self.rows.last().map_or(0, |r| r.line));
        self.cells += cells;
        self.rows.push(row);
        true
    }
}

type Events = Vec<(Event<'static>, Range<usize>)>;

#[derive(Debug)]
struct Block {
    range: Range<usize>,
    events: Events,
}

/// Width-free parser result: a resize never reparses the source.
#[derive(Debug)]
pub(crate) struct Document {
    source: String,
    starts: Vec<usize>,
    blocks: Vec<Block>,
}

impl Document {
    pub(crate) fn parse(source: &str) -> Self {
        let mut doc = Self {
            source: source.to_owned(),
            starts: vec![0],
            blocks: Vec::new(),
        };
        doc.starts
            .extend(source.match_indices('\n').map(|(at, _)| at + 1));
        let mut depth = 0usize;
        for (event, range) in Parser::new_ext(
            source,
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
        )
        .into_offset_iter()
        {
            if depth == 0 {
                doc.blocks.push(Block {
                    range: range.clone(),
                    events: Vec::new(),
                });
            }
            if matches!(event, Event::Start(_)) {
                depth += 1;
            }
            if matches!(event, Event::End(_)) {
                depth = depth.saturating_sub(1);
            }
            if let Some(block) = doc.blocks.last_mut() {
                block.range.end = block.range.end.max(range.end);
                block.events.push((event.into_static(), range));
            }
        }
        doc
    }

    fn line(&self, byte: usize) -> usize {
        self.starts
            .partition_point(|at| *at <= byte)
            .saturating_sub(1)
    }

    /// The file reader's layout: its fences of a known language are coloured.
    pub(crate) fn layout(&self, width: usize) -> Rendered {
        self.layout_with(width, &Budget::READER, Opts::default(), true)
    }

    /// A layout whose fences stay plain, as the lane draws them.
    pub(crate) fn layout_in(&self, width: usize, budget: &Budget, opts: Opts) -> Rendered {
        self.layout_with(width, budget, opts, false)
    }

    fn layout_with(&self, width: usize, budget: &Budget, opts: Opts, syntax: bool) -> Rendered {
        let width = width.clamp(1, 4096);
        let mut out = Rendered {
            budget: *budget,
            ..Rendered::default()
        };
        let runs = Cell::new(highlight::MAX_RUNS);
        for block in &self.blocks {
            let mut depth = 0usize;
            let mut deepest = 0;
            for (event, _) in &block.events {
                match event {
                    Event::Start(Tag::BlockQuote(_) | Tag::Item) => {
                        depth += 1;
                        deepest = deepest.max(depth);
                    }
                    Event::End(TagEnd::BlockQuote(_) | TagEnd::Item) => {
                        depth = depth.saturating_sub(1);
                    }
                    _ => {}
                }
            }
            let columns = block
                .events
                .iter()
                .filter_map(|(event, _)| match event {
                    Event::Start(Tag::Table(align)) => Some(align.len()),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            let reason = if deepest > MAX_DEPTH {
                Some("nested deeper than 32".to_owned())
            } else if columns > MAX_COLUMNS {
                Some(format!("table has {columns} columns (limit 32)"))
            } else {
                None
            };
            if let Some(reason) = reason {
                let marks = Marks {
                    note: true,
                    ..Marks::default()
                };
                if !out.wrap(
                    &format!("raw: {reason}"),
                    &[(0, marks)],
                    self.line(block.range.start),
                    width,
                    0,
                    false,
                ) {
                    return out;
                }
                out.notes += 1;
                for (step, text) in self.source[block.range.clone()]
                    .trim_end_matches('\n')
                    .split('\n')
                    .enumerate()
                {
                    if !out.wrap(
                        &clean(text),
                        &[],
                        self.line(block.range.start) + step,
                        width,
                        0,
                        false,
                    ) {
                        return out;
                    }
                }
            } else if !Mapper::new(self, block, opts)
                .coloured(syntax.then_some(&runs))
                .map()
                .layout(&mut out, width)
            {
                return out;
            }
            out.separate();
        }
        out
    }
}

#[must_use]
pub fn render(source: &str, width: usize) -> Rendered {
    Document::parse(source).layout(width)
}

/// [`render`] under another budget and layout mode.
#[must_use]
pub fn render_with(source: &str, width: usize, budget: &Budget, opts: Opts) -> Rendered {
    Document::parse(source).layout_in(width, budget, opts)
}

fn clean(text: &str) -> String {
    terminal_text(text).replace('\t', "    ").replace('\n', " ")
}
fn cells(text: &str) -> usize {
    text.chars().map(cell).sum()
}

/// Cells the screen buffer spends on a line of clean text. The budget
/// still charges the conservative upper bound in `cells`.
#[must_use]
pub fn drawn_width(text: &str) -> usize {
    grid_piece(text, usize::MAX).2
}

/// The first part of a table cell, the rest and the drawn width of the part.
/// Like `split_row`, prefer a break at a run of spaces. Keep whole graphemes
/// even when a word itself has to wrap.
fn grid_piece(text: &str, room: usize) -> (&str, &str, usize) {
    let (mut at, mut used) = (0, 0);
    let mut gap = None;
    for sign in Span::raw(text).styled_graphemes(Style::default()) {
        let width = usize::from(sign.symbol.cell_width());
        if sign.symbol == " " {
            // Remember both ends of the run so the tail starts at a grapheme.
            let (start, _, before) = gap
                .filter(|&(_, end, _)| end == at)
                .unwrap_or((at, at, used));
            gap = Some((start, at + 1, before));
        } else if used + width > room {
            if at == 0 {
                // A single cluster can exceed even the six-cell minimum.
                // Split only that cluster, at a character boundary.
                let (part, _) = split_row(sign.symbol, room);
                // Only a leading ASCII space can yield an empty part.
                let (head, tail) = text.split_at(part.len().max(1));
                return (head, tail, drawn_width(head));
            }
            let (end, next, spent) = gap.unwrap_or((at, at, used));
            return (&text[..end], &text[next..], spent);
        }
        at += sign.symbol.len();
        used += width;
    }
    // Inline code may end in spaces that reach past the column.
    if used > room
        && let Some((end, next, spent)) = gap
    {
        return (&text[..end], &text[next..], spent);
    }
    (text, "", used)
}

impl Row {
    /// Carry the active style and the changes inside this slice. Hits in
    /// the lane use byte positions, even after a double-width character.
    fn piece(&mut self, text: &str, marks: &[(usize, Marks)], line: usize, from: usize) {
        let gap = self.text.len();
        self.cuts.push(Cut {
            line,
            from,
            len: text.len(),
            gap,
        });
        let at = marks.partition_point(|(start, _)| *start <= from);
        let (before, after) = marks.split_at(at);
        self.add(text, before.last().map_or_else(Marks::default, |(_, m)| *m));
        self.marks.extend(
            after
                .iter()
                .take_while(|(start, _)| *start < from + text.len())
                .map(|(start, m)| (gap + (start - from), *m)),
        );
    }

    fn add(&mut self, text: &str, marks: Marks) {
        if self.marks.last().is_none_or(|(_, old)| *old != marks) {
            self.marks.push((self.text.len(), marks));
        }
        self.text.push_str(text);
    }
}

impl Rendered {
    // Reuse the lane's word cutter, emitting one budgeted row at a time.
    fn wrap(
        &mut self,
        text: &str,
        marks: &[(usize, Marks)],
        line: usize,
        width: usize,
        hang: usize,
        code: bool,
    ) -> bool {
        let logical = self.lines.len();
        self.lines.push(text.to_owned());
        let lead = text.len() - text.trim_start_matches(' ').len();
        let mut rest = if code { text } else { &text[lead..] };
        let mut gap = if code {
            0
        } else {
            lead.min(width.saturating_sub(2))
        };
        loop {
            let (piece, tail) = if code {
                let mut used = 0;
                let end = rest
                    .char_indices()
                    .find_map(|(at, ch)| {
                        used += cell(ch);
                        (at > 0 && used > width).then_some(at)
                    })
                    .unwrap_or(rest.len());
                rest.split_at(end)
            } else {
                split_row(rest, width.saturating_sub(gap))
            };
            let offset = text.len() - rest.len();
            let mut row = Row {
                line,
                cuts: Vec::with_capacity(1),
                ..Row::default()
            };
            if gap > 0 {
                row.add(&" ".repeat(gap), Marks::default());
            }
            row.piece(piece, marks, logical, offset);
            if !self.finish_row(row, gap + cells(piece), width, code) {
                return false;
            }
            if tail.is_empty() {
                return true;
            }
            rest = tail;
            gap = if code {
                0
            } else {
                hang.min(width.saturating_sub(2))
            };
        }
    }

    fn finish_row(&mut self, mut row: Row, col: usize, width: usize, code: bool) -> bool {
        if code {
            // Charge padding before allocating it; marks include every pad cell.
            let count = col.max(width);
            if count > self.budget.cells.saturating_sub(self.cells)
                || self.rows.len() >= self.budget.rows
            {
                return self.push(row, count);
            }
            row.add(
                &" ".repeat(width.saturating_sub(col)),
                Marks {
                    code_block: true,
                    ..Marks::default()
                },
            );
            self.push(row, count)
        } else {
            self.push(row, col)
        }
    }
}

#[derive(Default)]
struct Mapped {
    items: Vec<Item>,
}

enum Item {
    Line(Row, usize, bool),
    Table(Table),
    Rule(usize),
    Gap,
}

/// One container's sibling state: a loose scope blank-separates its blocks.
struct Scope {
    loose: bool,
    seen: bool,
}

impl Scope {
    fn of(loose: bool) -> Self {
        Self { loose, seen: false }
    }
}

enum Open {
    List(usize, bool),
    Item(usize, bool),
    Quote,
}

/// A blank line of the list's own quote depth lies between `from` and `to`.
fn blank_between(src: &str, from: usize, to: usize, quotes: usize) -> bool {
    let end = src.get(..from).map_or(0, |s| s.trim_end().len());
    src.get(end..to).is_some_and(|gap| {
        let middle = gap.matches('\n').count().saturating_sub(1);
        gap.split('\n').skip(1).take(middle).any(|line| {
            line.matches('>').count() == quotes
                && line.chars().all(|ch| ch == '>' || ch.is_whitespace())
        })
    })
}

/// pulldown-cmark exposes no tightness: a list is loose when a blank line separates
/// two of its items or two blocks directly inside one item (`CommonMark` 5.3).
fn loose_lists(src: &str, events: &Events) -> Vec<bool> {
    let mut loose = Vec::new();
    let mut open = Vec::new();
    let mut leaf = 0;
    for (event, range) in events {
        let apart = match open.last_mut() {
            Some(Open::List(at, seen)) if matches!(event, Event::Start(Tag::Item)) => {
                std::mem::replace(seen, true).then_some(*at)
            }
            Some(Open::Item(at, first)) if matches!(event, Event::Start(_) | Event::Rule) => {
                loose[*at] |= matches!(event, Event::Start(Tag::Paragraph));
                (!std::mem::replace(first, false)).then_some(*at)
            }
            _ => None,
        };
        if let Some(at) = apart {
            let quotes = open.iter().filter(|o| matches!(o, Open::Quote)).count();
            loose[at] |= blank_between(src, leaf, range.start, quotes);
        }
        match event {
            Event::Start(Tag::List(_)) => {
                open.push(Open::List(loose.len(), false));
                loose.push(false);
            }
            Event::Start(Tag::Item) => {
                if let Some(Open::List(at, _)) = open.last() {
                    open.push(Open::Item(*at, true));
                }
            }
            Event::Start(Tag::BlockQuote(_)) => open.push(Open::Quote),
            Event::End(TagEnd::List(_) | TagEnd::Item | TagEnd::BlockQuote(_)) => {
                open.pop();
            }
            Event::Start(_) => {}
            _ => {
                leaf = leaf.max(range.end);
                if let Some(Open::Item(_, first)) = open.last_mut() {
                    *first = false;
                }
            }
        }
    }
    loose
}

struct Table {
    rows: Vec<Vec<Row>>,
    align: Vec<Alignment>,
    hang: usize,
}

impl Mapped {
    fn layout(self, out: &mut Rendered, width: usize) -> bool {
        self.items.into_iter().all(|item| match item {
            Item::Line(row, hang, code) => {
                out.wrap(&row.text, &row.marks, row.line, width, hang, code)
            }
            Item::Rule(line) => out.wrap(&"-".repeat(width), &[], line, width, 0, false),
            Item::Table(table) => table.layout(out, width),
            Item::Gap => {
                out.separate();
                true
            }
        })
    }
    fn table_mut(&mut self) -> Option<&mut Table> {
        match self.items.last_mut() {
            Some(Item::Table(table)) => Some(table),
            _ => None,
        }
    }
}

impl Table {
    fn widths(&self) -> Vec<usize> {
        (0..self.align.len())
            .map(|col| {
                self.rows
                    .iter()
                    .filter_map(|r| r.get(col))
                    .map(|r| drawn_width(&r.text))
                    .max()
                    .unwrap_or(0)
            })
            .collect()
    }
    fn layout(self, out: &mut Rendered, width: usize) -> bool {
        let width = width.min(MAX_TABLE_WIDTH);
        let mut widths = self.widths();
        let borders = self.hang + 3 * widths.len() + 1;
        let natural = borders + widths.iter().sum::<usize>();
        let room = width.saturating_sub(borders);
        if borders + widths.iter().map(|n| (*n).min(6)).sum::<usize>() > width {
            return self.list(out, width);
        }
        let shrunk = natural > width;
        if shrunk {
            shrink(&mut widths, room);
        }
        for (index, record) in self.rows.iter().enumerate() {
            if index > 0 && shrunk {
                let rule = format!("{}{}", " ".repeat(self.hang), "-".repeat(width - self.hang));
                if !out.push(
                    Row {
                        text: rule,
                        ..Row::default()
                    },
                    width,
                ) {
                    return false;
                }
            }
            if !self.grid_row(out, record, &widths, shrunk) {
                return false;
            }
        }
        true
    }

    fn grid_row(&self, out: &mut Rendered, record: &[Row], widths: &[usize], shrunk: bool) -> bool {
        let line = record.first().map_or(0, |cell| cell.line);
        let base = out.lines.len();
        if shrunk {
            out.lines
                .extend(record.iter().map(|cell| cell.text.clone()));
        }
        let mut tails: Vec<_> = record.iter().map(|cell| cell.text.as_str()).collect();
        loop {
            let mut row = Row {
                line,
                ..Row::default()
            };
            row.add(&format!("{}|", " ".repeat(self.hang)), Marks::default());
            for (col, (cell, rest)) in record.iter().zip(&mut tails).enumerate() {
                let width = widths[col];
                let (piece, tail, spent) = grid_piece(rest, width);
                let pad = width.saturating_sub(spent);
                let left = match self.align[col] {
                    Alignment::Right => pad,
                    Alignment::Center => pad / 2,
                    _ => 0,
                };
                row.add(&" ".repeat(left + 1), Marks::default());
                row.piece(piece, &cell.marks, base + col, cell.text.len() - rest.len());
                row.add(
                    &format!("{}|", " ".repeat(pad - left + 1)),
                    Marks::default(),
                );
                *rest = tail;
            }
            // A fitting grid keeps the single logical line of the old reader.
            if !shrunk {
                row.cuts = vec![Cut {
                    line: base,
                    from: 0,
                    len: row.text.len(),
                    gap: 0,
                }];
                out.lines.push(row.text.clone());
            }
            let count = cells(&row.text);
            if !out.push(row, count) {
                return false;
            }
            if tails.iter().all(|rest| rest.is_empty()) {
                return true;
            }
        }
    }

    fn list(&self, out: &mut Rendered, width: usize) -> bool {
        let Some((head, body)) = self.rows.split_first() else {
            return true;
        };
        let indent = " ".repeat(self.hang.min(width.saturating_sub(2)));
        if body.is_empty() {
            return head.iter().filter(|h| !h.text.is_empty()).all(|h| {
                let mut row = Row::default();
                row.add(&indent, Marks::default());
                row.piece(&h.text, &h.marks, 0, 0);
                out.wrap(&row.text, &row.marks, h.line, width, self.hang + 2, false)
            });
        }
        for record in body {
            // The parser pads short records with cells anchored past the newline.
            let line = record.first().map_or(0, |cell| cell.line);
            let mut drawn = false;
            for (label, value) in head.iter().zip(record) {
                let mut row = Row::default();
                row.add(&indent, Marks::default());
                if !label.text.is_empty() {
                    row.piece(&label.text, &label.marks, 0, 0);
                    row.add(
                        if value.text.is_empty() { ":" } else { ": " },
                        Marks::default(),
                    );
                } else if value.text.is_empty() {
                    continue;
                }
                row.piece(&value.text, &value.marks, 0, 0);
                if !out.wrap(&row.text, &row.marks, line, width, self.hang + 2, false) {
                    return false;
                }
                drawn = true;
            }
            if drawn {
                out.separate();
            }
        }
        true
    }
}

/// Cap the widest columns together. Any cells left after a full round
/// go to the first columns that still need them.
fn shrink(widths: &mut [usize], room: usize) {
    let used = |cap: usize| widths.iter().map(|n| (*n).min(cap)).sum::<usize>();
    let cap = (6..=room)
        .take_while(|&n| used(n) <= room)
        .last()
        .unwrap_or(6);
    let mut extra = room - used(cap);
    for width in widths {
        if *width > cap {
            *width = cap + usize::from(extra > 0);
            extra = extra.saturating_sub(1);
        }
    }
}

struct Mapper<'a> {
    doc: &'a Document,
    block: &'a Block,
    out: Mapped,
    row: Row,
    marks: Marks,
    saved: Vec<Marks>,
    links: Vec<(String, bool, bool)>,
    lists: Vec<Option<u64>>,
    scopes: Vec<Scope>,
    loose: std::vec::IntoIter<bool>,
    quotes: usize,
    prefix: String,
    hang: usize,
    code: bool,
    opts: Opts,
    /// The runs the whole layout may still colour, shared by its blocks; none
    /// where fences are not coloured (the lane, not the file reader).
    runs: Option<&'a Cell<usize>>,
    /// The scanner of the open fence, when its tag names a language.
    fence: Option<Scanner>,
}

impl<'a> Mapper<'a> {
    fn new(doc: &'a Document, block: &'a Block, opts: Opts) -> Self {
        Self {
            doc,
            block,
            opts,
            out: Mapped::default(),
            row: Row::default(),
            marks: Marks::default(),
            saved: Vec::new(),
            links: Vec::new(),
            lists: Vec::new(),
            scopes: Vec::new(),
            loose: loose_lists(&doc.source, &block.events).into_iter(),
            quotes: 0,
            prefix: String::new(),
            hang: 0,
            code: false,
            runs: None,
            fence: None,
        }
    }
    /// Colour the fences of a known language out of `runs`, or not (`None`).
    fn coloured(mut self, runs: Option<&'a Cell<usize>>) -> Self {
        self.runs = runs;
        self
    }
    fn flush(&mut self) {
        if !self.row.text.is_empty() {
            self.out.items.push(Item::Line(
                std::mem::take(&mut self.row),
                self.hang,
                self.code,
            ));
            self.prefix = " ".repeat(self.hang);
        }
    }
    fn gap(&mut self) {
        self.flush();
        self.out.items.push(Item::Gap);
    }
    /// A block starts. `set_off` blocks (code, table, quote, rule, heading) always
    /// get a blank row before them; the rest only after a sibling in a loose scope.
    fn block(&mut self, set_off: bool) {
        if set_off || self.scopes.last().is_some_and(|s| s.seen && s.loose) {
            self.gap();
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.seen = true;
        }
    }
    fn indent(&mut self) {
        self.hang = 2 * (self.quotes + self.lists.len())
            + self
                .lists
                .last()
                .and_then(|n| *n)
                .map_or(0, |n| n.saturating_sub(1).to_string().len());
        self.prefix = " ".repeat(self.hang);
    }
    fn add(&mut self, text: &str, marks: Marks) {
        if self.row.text.is_empty() {
            self.row.add(
                &self.prefix,
                Marks {
                    quote: self.quotes > 0,
                    code_block: self.code,
                    ..Marks::default()
                },
            );
        }
        self.row.add(&clean(text), marks);
    }
    /// Text kept as written: one row per source line, a bare newline a one-cell row.
    fn literal(&mut self, text: &str, marks: Marks) {
        for line in text.split_inclusive('\n') {
            let line_text = if line == "\n" {
                " "
            } else {
                line.trim_end_matches('\n')
            };
            if self.fence.is_some() {
                self.add_coloured(line_text, marks);
            } else {
                self.add(line_text, marks);
            }
            if line.ends_with('\n') {
                self.flush();
            }
        }
    }
    /// One line of a fence of a known language, its runs each marked with what
    /// they are. The cleaned text is what the scanner reads and what is added,
    /// so the text is the plain one; past the fence's run budget the fence is
    /// drawn plain.
    fn add_coloured(&mut self, text: &str, marks: Marks) {
        let cleaned = clean(text);
        let (Some(mut scanner), Some(left)) = (self.fence.take(), self.runs) else {
            self.add(&cleaned, marks);
            return;
        };
        let runs = scanner.line(&cleaned);
        if !highlight::within(left.get(), runs.len()) {
            // Spent for this layout: this line and every line after it are plain.
            left.set(0);
            self.add(&cleaned, marks);
            return;
        }
        left.set(left.get() - runs.len());
        self.fence = Some(scanner);
        if runs.is_empty() {
            self.add(&cleaned, marks);
        }
        for (token, range) in runs {
            self.add(
                &cleaned[range],
                Marks {
                    syn: token,
                    ..marks
                },
            );
        }
    }
    /// A fence opens: a known language tag starts a scanner for its lines.
    fn open_fence(&mut self, kind: &CodeBlockKind<'_>) {
        if self.runs.is_none() {
            return;
        }
        if let CodeBlockKind::Fenced(info) = kind
            && let Some(lang) = highlight::lang_of_tag(info)
        {
            self.fence = Some(Scanner::new(lang));
        }
    }
    /// A paragraph, heading or code block starts; an HTML block only asks for its
    /// separator (`block`) and keeps the open row and its line.
    fn open_leaf(&mut self, set_off: bool, range: &Range<usize>) {
        self.block(set_off);
        self.flush();
        self.row.line = self.doc.line(range.start);
    }
    /// Ends a paragraph, heading or HTML block; a heading also asks for its own gap.
    fn close_leaf(&mut self) {
        self.flush();
        self.marks.heading = None;
    }
    /// Code rows keep the flag a row was flushed with: the opening flush runs before
    /// this, the closing flush before [`Self::close_code`] clears it.
    fn open_code(&mut self) {
        self.code = true;
        self.marks.code_block = true;
    }
    fn close_code(&mut self) {
        self.flush();
        self.gap();
        self.code = false;
        self.marks.code_block = false;
        self.fence = None;
    }
    /// Quote, list and item each ask `block` first, so the ENCLOSING scope is
    /// checked and marked seen before the new one is pushed. A quote and a list
    /// flush only through `block`; a list neither flushes nor indents.
    fn open_quote(&mut self) {
        self.block(true);
        self.scopes.push(Scope::of(true));
        self.quotes += 1;
        self.marks.quote = true;
        self.indent();
    }
    fn close_quote(&mut self) {
        self.flush();
        self.gap();
        self.scopes.pop();
        self.quotes = self.quotes.saturating_sub(1);
        self.marks.quote = self.quotes > 0;
        self.indent();
    }
    fn open_list(&mut self, start: Option<u64>) {
        self.block(false);
        self.scopes
            .push(Scope::of(self.loose.next().unwrap_or(false)));
        self.lists.push(start);
    }
    /// A list ends without a flush or a gap.
    fn close_list(&mut self) {
        self.lists.pop();
        self.scopes.pop();
        self.indent();
    }
    /// An item draws its bullet as the prefix of its first row and hangs under it.
    fn open_item(&mut self, range: &Range<usize>) {
        self.block(false);
        self.scopes
            .push(Scope::of(self.scopes.last().is_some_and(|s| s.loose)));
        self.flush();
        self.row.line = self.doc.line(range.start);
        let bullet = match self.lists.last_mut() {
            Some(Some(n)) => {
                let text = format!("{n}. ");
                *n = n.saturating_add(1);
                text
            }
            _ => "- ".to_owned(),
        };
        self.prefix = format!(
            "{}{bullet}",
            "  ".repeat(self.quotes + self.lists.len().saturating_sub(1))
        );
        self.hang = cells(&self.prefix);
    }
    /// An item ends without an indent.
    fn close_item(&mut self) {
        self.flush();
        self.scopes.pop();
    }
    /// A table keeps the hang it starts at (before the prefix is cleared) and
    /// takes cells into its last row. Its head and rows start empty rows; a cell
    /// start drops a pending row, and a cell end with no table row to take it
    /// leaves the row open.
    fn open_table(&mut self, align: &[Alignment]) {
        self.block(true);
        self.flush();
        self.out.items.push(Item::Table(Table {
            rows: Vec::new(),
            align: align.to_vec(),
            hang: self.hang,
        }));
        self.prefix.clear();
    }
    fn open_table_row(&mut self) {
        if let Some(table) = self.out.table_mut() {
            table.rows.push(Vec::new());
        }
    }
    fn open_cell(&mut self, range: &Range<usize>) {
        self.row = Row {
            line: self.doc.line(range.start),
            ..Row::default()
        };
    }
    fn close_cell(&mut self) {
        if let Some(row) = self.out.table_mut().and_then(|t| t.rows.last_mut()) {
            row.push(std::mem::take(&mut self.row));
        }
    }
    fn close_table(&mut self) {
        self.gap();
        self.indent();
    }
    /// A span opens: the marks it found come back at its end, whichever kind ends it.
    fn save(&mut self) {
        self.saved.push(self.marks);
    }
    fn restore(&mut self) {
        self.marks = self.saved.pop().unwrap_or_default();
    }
    fn open_link(&mut self, link_type: LinkType, dest_url: &str) {
        self.save();
        self.marks.link = true;
        let auto = matches!(link_type, LinkType::Autolink | LinkType::Email);
        self.links.push((clean(dest_url), auto, false));
    }
    fn open_image(&mut self, dest_url: &str) {
        self.save();
        self.add("[image: ", self.marks);
        self.links.push((clean(dest_url), false, true));
    }
    /// Ends a link or an image alike: the popped entry, not the end tag, says which it was.
    fn close_link(&mut self) {
        if let Some((target, auto, image)) = self.links.pop()
            && !auto
        {
            self.add(
                &format!("{}{target})", if image { "](" } else { " (" }),
                Marks {
                    target: true,
                    ..self.marks
                },
            );
        }
        self.restore();
    }
    fn rule(&mut self, range: &Range<usize>) {
        self.block(true);
        self.flush();
        self.out.items.push(Item::Rule(self.doc.line(range.start)));
        self.gap();
    }
    fn map(mut self) -> Mapped {
        for (event, range) in &self.block.events {
            self.event(event, range);
        }
        self.flush();
        self.out
    }
    fn event(&mut self, event: &Event<'static>, range: &Range<usize>) {
        match event {
            Event::Start(tag) => {
                // Structure first, then marks: a block's opening flush must see the
                // flags (`code`, `marks.heading`) the previous block left.
                self.start_structure(tag, range);
                self.start_marks(tag);
            }
            Event::End(tag) => self.end(*tag),
            Event::Text(text) if self.code => self.literal(text, self.marks),
            Event::Text(text) => self.add(text, self.marks),
            Event::Code(text) => self.add(
                text,
                Marks {
                    code: true,
                    ..self.marks
                },
            ),
            Event::Html(text) | Event::InlineHtml(text) => self.literal(
                text,
                Marks {
                    html: true,
                    ..self.marks
                },
            ),
            Event::SoftBreak if self.opts.soft_break_row => self.flush(),
            Event::SoftBreak => self.add(" ", self.marks),
            Event::HardBreak => self.flush(),
            Event::Rule => self.rule(range),
            _ => {}
        }
    }
    fn start_structure(&mut self, tag: &Tag<'_>, range: &Range<usize>) {
        match tag {
            Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) => {
                self.open_leaf(!matches!(tag, Tag::Paragraph), range);
            }
            Tag::HtmlBlock => self.block(false),
            Tag::Item => self.open_item(range),
            Tag::BlockQuote(_) => self.open_quote(),
            Tag::List(start) => self.open_list(*start),
            Tag::Table(align) => self.open_table(align),
            Tag::TableHead | Tag::TableRow => self.open_table_row(),
            Tag::TableCell => self.open_cell(range),
            _ => {}
        }
    }
    fn start_marks(&mut self, tag: &Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => self.marks.heading = Some(*level as u8),
            Tag::CodeBlock(kind) => {
                self.open_code();
                self.open_fence(kind);
            }
            Tag::Emphasis => {
                self.save();
                self.marks.emphasis = true;
            }
            Tag::Strong => {
                self.save();
                self.marks.strong = true;
            }
            Tag::Strikethrough => {
                self.save();
                self.marks.strike = true;
            }
            Tag::Link {
                link_type,
                dest_url,
                ..
            } => self.open_link(*link_type, dest_url),
            Tag::Image { dest_url, .. } => self.open_image(dest_url),
            _ => {}
        }
    }
    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.close_leaf(),
            TagEnd::Heading(_) => {
                self.close_leaf();
                self.gap();
            }
            TagEnd::CodeBlock => self.close_code(),
            TagEnd::Item => self.close_item(),
            TagEnd::List(_) => self.close_list(),
            TagEnd::BlockQuote(_) => self.close_quote(),
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => self.restore(),
            TagEnd::Link | TagEnd::Image => self.close_link(),
            TagEnd::TableCell => self.close_cell(),
            TagEnd::Table => self.close_table(),
            _ => {}
        }
    }
}

/// Separate draw surface keeps the existing raw reader's literals frozen.
#[derive(Debug, Clone, Copy)]
pub enum Shown<'a> {
    Rendered(&'a Rendered),
    Raw(&'a reader::Flow),
}

#[derive(Debug, Clone, Copy)]
pub struct View<'a> {
    pub path: &'a str,
    pub line: Option<usize>,
    pub lines: &'a [String],
    pub shown: Shown<'a>,
    pub refusal: Option<&'a str>,
    pub top: usize,
    pub links: usize,
}

#[cfg(test)]
#[path = "markdown_fix_spec.rs"]
mod fix_spec;
#[cfg(test)]
#[path = "mdmap_spec.rs"]
mod mdmap_spec;
