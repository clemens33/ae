//! The full panel's topic list: its heading, its rule, its rows and the fold
//! of the quiet topics, in the cells left of the panel's chat.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::Modifier;

use crate::app::topics::Row;
use crate::topic::Group;

use super::Ctx;
use super::layout::{Hit, Layout};
use super::paint::{cells, fit, put};

/// The first body row: below the heading and its rule.
const BODY_TOP: u16 = 2;

/// The heading a listed group draws.
const fn heading(group: Group) -> &'static str {
    match group {
        Group::NeedsYou => "Needs you",
        Group::Moving => "Moving",
        Group::Quiet => "Quiet",
        Group::Parked => "Parked",
        Group::Closed => "Closed",
        Group::Unreadable => "Unreadable",
    }
}

/// A topic's dot by its group, with icons and without.
const fn dot(group: Group, icons: bool) -> &'static str {
    match (group, icons) {
        (Group::NeedsYou, true) => "●",
        (Group::NeedsYou, false) => "!",
        (Group::Moving, true) => "◐",
        (Group::Moving, false) => ">",
        (Group::Quiet | Group::Parked | Group::Closed, true) => "○",
        (Group::Quiet | Group::Parked | Group::Closed, false) => "-",
        (Group::Unreadable, _) => "?",
    }
}

/// Memo text as one row of cells: every control character, a newline and an
/// escape among them, and every bidirectional override becomes a space, so
/// nothing but its own glyphs reaches a cell.
pub(super) fn one_line(text: &str) -> String {
    text.chars()
        .map(|ch| {
            let format = matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
            if ch.is_control() || format { ' ' } else { ch }
        })
        .collect()
}

/// `N decisions`, `1 decision`; nothing for none.
fn decisions(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 decision".to_owned()),
        count => Some(format!("{count} decisions")),
    }
}

/// Draw the list over `area`, its rule on the last column: `Topics N`, a rule
/// row, then the rows from `top`, kept to the rows there are, the last row
/// saying how many more stand below or above. Its cells and the fold row
/// are recorded, and how far its body can scroll.
pub(super) fn topic_list(
    ctx: &Ctx<'_, '_>,
    buf: &mut Buffer,
    area: Rect,
    (rows, count, top): (&[Row], usize, usize),
    layout: &mut Layout,
) {
    let paint = ctx.paint;
    let (x, height) = (area.x, area.height);
    let rule_x = x + area.width.saturating_sub(1);
    let rule = paint.fg(|p| p.border);
    let (dim, text, need) = (
        paint.fg(|p| p.dim),
        paint.fg(|p| p.text),
        paint.fg(|p| p.needs_you),
    );
    // The words start at the list's first column and keep one blank cell
    // before the rule.
    let (left, room) = (x, area.width.saturating_sub(2));
    for y in 0..height {
        put(buf, rule_x, y, "│", 1, rule);
    }
    let title = paint.fg(|p| p.title).add_modifier(Modifier::BOLD);
    put(buf, left, 0, &format!("Topics {count}"), room, title);
    let line = "─".repeat(usize::from(rule_x - x));
    put(buf, x, 1, &line, rule_x - x, rule);
    let body = usize::from(height.saturating_sub(BODY_TOP));
    let shown = if rows.len() <= body {
        rows.len()
    } else {
        body.saturating_sub(1)
    };
    let max = rows.len() - shown;
    let top = top.min(max);
    for (step, row) in rows[top..top + shown].iter().enumerate() {
        let y = BODY_TOP + cells(step);
        match row {
            Row::Group(group) => {
                put(buf, left, y, heading(*group), room, dim);
            }
            Row::Topic {
                group,
                title,
                decisions: count,
            } => {
                let ink = if *group == Group::NeedsYou { need } else { dim };
                put(buf, left, y, dot(*group, ctx.icons), 1, ink);
                let count = decisions(*count);
                let tail = count.as_ref().map_or(0, |count| cells(count.len()) + 1);
                let words = fit(&one_line(title), "", room.saturating_sub(2 + tail));
                put(buf, left + 2, y, &words, room.saturating_sub(2), text);
                if let Some(count) = count {
                    let at = (left + room).saturating_sub(cells(count.len()));
                    put(buf, at, y, &count, cells(count.len()), need);
                }
            }
            Row::Fold { count, open } => {
                let mark = match (*open, ctx.icons) {
                    (true, true) => "▾",
                    (false, true) => "▸",
                    (true, false) => "-",
                    (false, false) => "+",
                };
                let words = format!("{mark} Quiet, parked ({count})");
                put(buf, left, y, &words, room, dim);
                layout.record(buf, Rect::new(x, y, rule_x - x, 1), Hit::TopicsQuiet);
            }
            Row::Gap => {}
        }
    }
    if shown < rows.len() {
        let below = rows.len() - top - shown;
        let (arrow, more) = match (below, ctx.icons) {
            (0, true) => ("↑", top),
            (0, false) => ("^", top),
            (_, true) => ("↓", below),
            (_, false) => ("v", below),
        };
        let y = BODY_TOP + cells(shown);
        put(buf, left, y, &format!("{arrow} {more} more"), room, dim);
    }
    layout.topics = Some(area);
    layout.topics_max = max;
}
