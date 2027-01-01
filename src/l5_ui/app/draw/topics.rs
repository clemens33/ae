//! The full panel's topic columns: the list (its heading, its rule, its rows
//! and the fold of the quiet topics) and the detail of the selected topic,
//! in the cells left and right of the panel's chat.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Modifier, Style};

use crate::app::model::Side;
use crate::app::topics::{
    DetailRow, Detailing, Ink, Listing, Pick, Row, TopicFrame, blank, heading,
};
use crate::topic::Group;

use super::Ctx;
use super::geometry::{DETAIL_WIDTH, TOPICS_WIDTH};
use super::layout::{Hit, Layout};
use super::paint::{Paint, cells, fit, put};

/// The first body row: below the heading and its rule.
const BODY_TOP: u16 = 2;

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
        .map(|ch| if blank(ch) { ' ' } else { ch })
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

/// Draw the topic columns of the full `panel`: what the one slot at its left
/// shows, and the detail at its right while it stands there
/// ([`super::geometry::topics_cut`]).
pub(super) fn topic_columns(
    ctx: &Ctx<'_, '_>,
    buf: &mut Buffer,
    panel: Rect,
    (slot, right): (Option<Side>, bool),
    topics: TopicFrame<'_>,
    layout: &mut Layout,
) {
    let left = Rect::new(panel.x, 0, TOPICS_WIDTH, panel.height);
    match (slot, topics.list, topics.detail) {
        (
            Some(Side::List),
            Some(Listing::Listed {
                rows,
                count,
                top,
                pick,
            }),
            _,
        ) => {
            topic_list(ctx, buf, left, (rows, count, top, pick), layout);
        }
        (Some(Side::Detail), _, Some(Detailing::Shown { rows, top })) => {
            topic_detail(ctx, buf, (left, false), (rows, top), layout);
        }
        _ => {}
    }
    if right && let Some(Detailing::Shown { rows, top }) = topics.detail {
        let x = panel.right().saturating_sub(DETAIL_WIDTH);
        let detail = Rect::new(x, 0, DETAIL_WIDTH, panel.height);
        topic_detail(ctx, buf, (detail, true), (rows, top), layout);
    }
}

/// Draw the list over `area`, its rule on the last column: `Topics N · All`,
/// a rule row, then the rows from `top`, kept to the rows there are, the last
/// row saying how many more stand below or above. The row `pick` names wears
/// the selection. Its cells, its heading, each topic's row with its slug and
/// the fold row are recorded, and how far its body can scroll.
pub(super) fn topic_list(
    ctx: &Ctx<'_, '_>,
    buf: &mut Buffer,
    area: Rect,
    (rows, count, top, pick): (&[Row], usize, usize, Pick),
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
    let at = put(buf, left, 0, &format!("Topics {count}"), room, title);
    put(
        buf,
        at,
        0,
        " · All",
        room.saturating_sub(at.saturating_sub(left)),
        dim,
    );
    let heading_row = Rect::new(x, 0, rule_x - x, 1);
    if pick == Pick::All {
        paint.lift(buf, heading_row);
    }
    layout.record(buf, heading_row, Hit::TopicsAll);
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
        let row_cells = Rect::new(x, y, rule_x - x, 1);
        match row {
            Row::Group(group) => {
                put(buf, left, y, heading(*group), room, dim);
            }
            Row::Topic {
                group,
                slug,
                title,
                decisions: count,
            } => {
                let ink = if *group == Group::NeedsYou { need } else { dim };
                put(buf, left, y, dot(*group, ctx.icons), 1, ink);
                let count = decisions(*count);
                let tail = count.as_ref().map_or(0, |count| cells_of(count) + 1);
                let words = fit(&one_line(title), "", room.saturating_sub(2 + tail));
                put(buf, left + 2, y, &words, room.saturating_sub(2), text);
                if let Some(count) = count {
                    let at = (left + room).saturating_sub(cells_of(&count));
                    put(buf, at, y, &count, cells_of(&count), need);
                }
                if pick == Pick::Row(top + step) {
                    paint.lift(buf, row_cells);
                }
                layout.record(buf, row_cells, Hit::Topic(slug.clone()));
            }
            Row::Untagged(count) => {
                put(buf, left, y, dot(Group::NeedsYou, ctx.icons), 1, need);
                let words = (decisions(*count))
                    .map(|count| format!("{count} without a topic"))
                    .unwrap_or_default();
                let words = fit(&words, "", room.saturating_sub(2));
                put(buf, left + 2, y, &words, room.saturating_sub(2), text);
                layout.record(buf, row_cells, Hit::TopicsUntagged);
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
                layout.record(buf, row_cells, Hit::TopicsQuiet);
            }
            Row::Gap => {}
        }
    }
    more(
        ctx,
        buf,
        (left, BODY_TOP + cells(shown), room),
        (rows.len(), top, shown),
    );
    layout.topics = Some(area);
    layout.topics_max = max;
    layout.topics_page = shown;
}

/// Draw the detail over `area`: its rule on its first column when it stands
/// right of the chat (`right`), on its last in the one slot of a narrow frame,
/// then its rows from `top`, kept to the rows there are, the last row saying
/// how many more stand below or above. Its cells are recorded, and how far it
/// can scroll and by how many rows a page.
pub(super) fn topic_detail(
    ctx: &Ctx<'_, '_>,
    buf: &mut Buffer,
    (area, right): (Rect, bool),
    (rows, top): (&[DetailRow], usize),
    layout: &mut Layout,
) {
    let paint = ctx.paint;
    let last = area.x + area.width.saturating_sub(1);
    let rule_x = if right { area.x } else { last };
    for y in 0..area.height {
        put(buf, rule_x, area.y + y, "│", 1, paint.fg(|p| p.border));
    }
    // A blank cell between the words and the rule, and right of the words
    // one more at the frame's edge.
    let (left, room) = if right {
        (area.x + 2, area.width.saturating_sub(3))
    } else {
        (area.x, area.width.saturating_sub(2))
    };
    let height = usize::from(area.height);
    let shown = if rows.len() <= height {
        rows.len()
    } else {
        height.saturating_sub(1)
    };
    let max = rows.len() - shown;
    let top = top.min(max);
    for (step, row) in rows[top..top + shown].iter().enumerate() {
        let (y, mut x) = (area.y + cells(step), left);
        for (ink, run) in &row.0 {
            let used = x.saturating_sub(left);
            x = put(
                buf,
                x,
                y,
                run,
                room.saturating_sub(used),
                style(paint, *ink),
            );
        }
    }
    more(
        ctx,
        buf,
        (left, area.y + cells(shown), room),
        (rows.len(), top, shown),
    );
    layout.detail = Some(area);
    layout.detail_max = max;
    layout.detail_page = shown;
}

/// The row below `shown` rows of `total` drawn from `top`, at (`x`, `y`) in
/// `room` cells: how many more stand below, or above once none does. Nothing
/// while every row is drawn.
fn more(
    ctx: &Ctx<'_, '_>,
    buf: &mut Buffer,
    (x, y, room): (u16, u16, u16),
    (total, top, shown): (usize, usize, usize),
) {
    if shown >= total {
        return;
    }
    let below = total - top - shown;
    let (arrow, count) = match (below, ctx.icons) {
        (0, true) => ("↑", top),
        (0, false) => ("^", top),
        (_, true) => ("↓", below),
        (_, false) => ("v", below),
    };
    let dim = ctx.paint.fg(|p| p.dim);
    put(buf, x, y, &format!("{arrow} {count} more"), room, dim);
}

/// The style of a run of the detail in `paint`.
fn style(paint: Paint, ink: Ink) -> Style {
    match ink {
        Ink::Title => paint.fg(|p| p.title).add_modifier(Modifier::BOLD),
        Ink::Heading => paint.fg(|p| p.dim).add_modifier(Modifier::BOLD),
        Ink::Need => paint.fg(|p| p.needs_you),
        Ink::Text => paint.fg(|p| p.text),
        Ink::Dim => paint.fg(|p| p.dim),
    }
}

/// The cells of ASCII `text`.
fn cells_of(text: &str) -> u16 {
    cells(text.len())
}
