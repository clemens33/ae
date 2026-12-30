//! The chat column's header: the selection's name, its reason, and the panel
//! and zoom controls.

use ratatui_core::buffer::Buffer;
use ratatui_core::layout::Rect;
use ratatui_core::style::{Modifier, Style};
use ratatui_core::text::{Line, Span};

use crate::brief::age;
use crate::digest::Status;
use crate::event_text::clip_tail;
use crate::theme::Mark;

use super::geometry::{Stand, TOPICS_MIN, stand, topics_fit};
use super::layout::{Hit, Layout};
use super::paint::{aged, cells, put, put_line};
use super::{Composer, Ctx};

/// The chat header: the session, its pair, and right-aligned its branch (at
/// 140 columns or more) and its activity.
pub(super) fn header(
    ctx: &Ctx<'_, '_>,
    buf: &mut Buffer,
    (left, end): (u16, u16),
    layout: &mut Layout,
) {
    let screen = ctx.screen;
    let paint = ctx.paint;
    let end = panel_head(ctx, buf, (left, end), layout);
    let end = zoom_head(ctx, buf, (left, end), layout);
    let Some(entry) = screen.selected else {
        // A panel bound to no running seat names the seat and nothing else:
        // no state, no age, no pair.
        if screen.model.columns().drawing_panel {
            let name = paint.fg(|p| p.title).add_modifier(Modifier::BOLD);
            let seat = crate::orchestrator::ORCHESTRATOR_SESSION;
            put(buf, left, 0, seat, end.saturating_sub(left), name);
        }
        return;
    };
    // With the panel open, the column that takes the keys is named in the
    // title ink and the other dim; with no colour a `▸` marks it.
    let columns = screen.model.columns();
    let focused = columns
        .panel
        .map(|(_, panel)| panel == columns.drawing_panel);
    let ink = match focused {
        Some(false) => paint.fg(|p| p.dim),
        _ => paint.fg(|p| p.title),
    };
    let name = match paint.0 {
        Some(_) => ink.add_modifier(Modifier::BOLD),
        None => Style::new().add_modifier(Modifier::BOLD),
    };
    if focused == Some(true) && paint.0.is_none() {
        put(buf, left.saturating_sub(2), 0, "▸", 1, name);
    }
    let after = put(buf, left, 0, &entry.name, end - left, name);
    let middle = screen.pair.join(" + ");
    let after = put(
        buf,
        after + 3,
        0,
        &middle,
        end.saturating_sub(after + 3),
        paint.fg(|p| p.dim),
    );
    let activity = activity(screen, entry);
    let wide = buf.area.width >= 140;
    let branch = entry
        .branch
        .as_deref()
        .filter(|_| wide)
        .map(|branch| format!("{branch}  ·  {activity}"));
    // The recorded working dir sits after the pair, cut from the left; the
    // branch gives way to it before the activity does.
    let dir = screen.overview.dir.as_deref().unwrap_or_default();
    let from = if middle.is_empty() { after } else { after + 3 };
    let hint = relaunch_hint(ctx);
    let wanted = if let Some(hint) = &hint {
        from.saturating_add(hint.minimum())
    } else if dir.is_empty() {
        after
    } else {
        from + cells(dir.chars().count().min(12))
    };
    let width = |right: &str| cells(right.chars().count());
    let rights = branch.iter().chain(std::iter::once(&activity));
    let fits: Vec<&String> = rights
        .filter(|right| after + 2 + width(right) <= end)
        .collect();
    let right = (fits.iter().copied())
        .find(|right| end.saturating_sub(width(right) + 2) >= wanted)
        .or_else(|| fits.first().copied().filter(|_| hint.is_none()));
    // The orchestrator's column names the work of the whole fleet in the longest
    // of its steps that fits in the room the names and the right-hand labels
    // leave: the branch gives way to a longer step, the activity word does not.
    // A header too narrow for the shortest step shows none, and every other
    // column names what waits on the human: the seat's ask and its age, cut to
    // what the room leaves, which it needs a dozen cells to read.
    let segment = ctx
        .wait
        .work
        .and_then(|work| work_step(work, ctx.icons, &fits, (from, end)));
    let right = segment.as_ref().map_or(right, |(_, right)| Some(*right));
    let stop = right.map_or(end, |right| {
        put(
            buf,
            end - width(right),
            0,
            right,
            width(right),
            paint.fg(|p| p.dim),
        );
        end - width(right) - 2
    });
    let room = stop.saturating_sub(from);
    let lead = match ctx.wait.work {
        Some(_) => segment.map(|(step, _)| step),
        None => hint
            .filter(|_| room >= REASON_MIN)
            .map(|hint| hint.words(room))
            .or_else(|| reason_words(ctx, room))
            .map(|words| vec![(words, crate::app::fleet::Ink::Mark(Mark::NeedsYou))]),
    };
    let dir_from = lead.as_ref().map_or(from, |step| {
        let used = put_step(ctx, buf, from, room, step);
        used + 3
    });
    let room = stop.saturating_sub(dir_from);
    if lead.is_some() && room < REASON_MIN {
        return;
    }
    let shown = clip_tail(dir, usize::from(room));
    put(buf, dir_from, 0, &shown, room, paint.fg(|p| p.dim));
}

/// A last activity and a verified stop answer different questions.
fn activity(screen: &super::Screen<'_>, entry: &crate::digest::SessionEntry) -> String {
    let since = entry
        .last_active_epoch
        .map(|epoch| screen.now.epoch().saturating_sub(epoch));
    match entry.status {
        Status::Stopped => {
            let stopped = screen.fleet.rows.iter().find(|row| row.name == entry.name);
            match stopped.map(|row| &row.line2) {
                Some(crate::app::fleet::Line2::NotRunning {
                    stopped_secs: Some(secs),
                    ..
                }) => format!("stopped {}", age(Some(*secs))),
                _ if since.is_some() => format!("stopped · active {}", age(since)),
                _ => "stopped".to_owned(),
            }
        }
        _ => format!("active {}", age(since)),
    }
}

/// The longest step of the fleet's work segment that fits the header columns
/// `from..end` beside one of the right-hand labels, richest first, and that
/// label. The activity word stays: a step that fits only beside a shorter
/// label takes the room of the branch, never the activity's.
fn work_step<'a>(
    work: &crate::app::fleet::Work,
    icons: bool,
    rights: &[&'a String],
    (from, end): (u16, u16),
) -> Option<(crate::app::fleet::Step, &'a String)> {
    work.steps(icons).into_iter().find_map(|step| {
        let need = cells(crate::app::fleet::flat(&step).chars().count());
        (rights.iter().copied())
            .find(|right| {
                let stop = end.saturating_sub(cells(right.chars().count()) + 2);
                need <= stop.saturating_sub(from)
            })
            .map(|right| (step, right))
    })
}

/// Draws `step` from column `x` in its inks and answers the column after it.
fn put_step(
    ctx: &Ctx<'_, '_>,
    buf: &mut Buffer,
    x: u16,
    room: u16,
    step: &crate::app::fleet::Step,
) -> u16 {
    use crate::app::fleet::Ink;
    let paint = ctx.paint;
    let needs = paint.fg(|p| p.needs_you);
    let spans: Vec<Span<'static>> = step
        .iter()
        .map(|(text, ink)| {
            let style = match ink {
                Ink::Mark(mark) => paint.mark(*mark),
                Ink::Text => paint.fg(|p| p.text),
                Ink::Dim => paint.fg(|p| p.dim),
                Ink::Needs => needs,
            };
            Span::styled(text.clone(), style)
        })
        .collect();
    put_line(buf, x, 0, &Line::from(spans), room)
}

/// The main column header's right end: the zoom label, `X zoom` or `X unzoom`,
/// a click target. The answer is where the rest of the header ends; the
/// panel's column keeps `end`, its own label being [`panel_head`]'s.
fn zoom_head(
    ctx: &Ctx<'_, '_>,
    buf: &mut Buffer,
    (left, end): (u16, u16),
    layout: &mut Layout,
) -> u16 {
    let model = ctx.screen.model;
    if model.columns().drawing_panel {
        return end;
    }
    let label = if model.columns().zoomed() {
        "X unzoom"
    } else {
        "X zoom"
    };
    let width = cells(label.chars().count());
    if end < left + width {
        return end;
    }
    let from = end - width;
    put(buf, from, 0, label, width, ctx.paint.fg(|p| p.title));
    layout.record(buf, Rect::new(from, 0, width, 1), Hit::Zoom);
    from.saturating_sub(2).max(left)
}

/// The word of the panel header's pane target, plain whatever the icons.
const PANE_WORD: &str = "pane";

/// The panel header's mic, drawn with icons on.
const MIC_ICON: &str = "🎤";

/// The panel header's mic, drawn with icons off.
const MIC_WORD: &str = "mic";

/// The panel header's web control, the same words whatever the icons.
const WEB_WORD: &str = "ae web";

/// The panel header's right end: the mode label, `F full` or `F side`, a
/// click target, before it `pane` while the panel is bound to a running seat,
/// before that why a side panel did not fit, and before that `ae web`, bound or
/// not, while the column's whole title still fits before it. A part that does not
/// fit is not drawn. The answer is where the rest of the header ends; the main
/// column's header keeps `end`.
fn panel_head(
    ctx: &Ctx<'_, '_>,
    buf: &mut Buffer,
    (left, end): (u16, u16),
    layout: &mut Layout,
) -> u16 {
    let model = ctx.screen.model;
    let columns = model.columns();
    if !columns.drawing_panel {
        return end;
    }
    let stand = stand(buf.area, model.split(), columns);
    // The label names the human's zoom, never the layout's fallback.
    let label = if matches!(stand, Stand::Full { note: None }) {
        "F side"
    } else {
        "F full"
    };
    let width = cells(label.chars().count());
    if end < left + width {
        return end;
    }
    let from = end - width;
    put(buf, from, 0, label, width, ctx.paint.fg(|p| p.title));
    layout.record(buf, Rect::new(from, 0, width, 1), Hit::PanelMode);
    let mut stop = from.saturating_sub(2);
    let (controls, note) = topics_head(ctx, buf.area, &stand);
    for (label, hit, focused) in controls {
        let need = cells(label.chars().count());
        if stop < left + need {
            break;
        }
        let at = stop - need;
        // The control of the column that holds the panel's keys says so.
        let ink = if focused {
            ctx.paint.selected()
        } else {
            ctx.paint.fg(|p| p.title)
        };
        put(buf, at, 0, label, need, ink);
        layout.record(buf, Rect::new(at, 0, need, 1), hit);
        stop = at.saturating_sub(2);
    }
    // A panel bound to a running seat offers its pane; a status column draws
    // no session and so no target.
    let pane = cells(PANE_WORD.chars().count());
    if ctx.screen.selected.is_some() && stop >= left + pane {
        let at = stop - pane;
        put(buf, at, 0, PANE_WORD, pane, ctx.paint.fg(|p| p.title));
        layout.record(buf, Rect::new(at, 0, pane, 1), Hit::PanelPane);
        stop = at.saturating_sub(2);
        // The mic beside it, once a voice read of that seat has answered.
        if let Some(mic) = ctx.wait.mic {
            let glyph = if ctx.icons { MIC_ICON } else { MIC_WORD };
            let text = format!("{glyph} {}", mic.word());
            let need = cells(Span::raw(text.as_str()).width());
            if stop >= left + need {
                let at = stop - need;
                put(buf, at, 0, &text, need, ctx.paint.fg(|p| p.title));
                layout.record(buf, Rect::new(at, 0, need, 1), Hit::PanelMic);
                stop = at.saturating_sub(2);
            }
        }
    }
    if let Some(note) = note.or(match stand {
        Stand::Full { note: Some(note) } => Some(note),
        _ => None,
    }) {
        let need = cells(note.chars().count());
        if stop >= left + need {
            put(buf, stop - need, 0, &note, need, ctx.paint.fg(|p| p.dim));
            stop = stop.saturating_sub(need + 2);
        }
    }
    // The web control yields to the column's title: it stands only where the whole
    // of `orchestrator` still fits before it. The agent names behind the title are
    // cut for it, as they are for `pane` and the mic.
    let title = cells(crate::orchestrator::ORCHESTRATOR_SESSION.chars().count());
    let web = cells(WEB_WORD.chars().count());
    if stop >= left + title + 2 + web {
        let at = stop - web;
        put(buf, at, 0, WEB_WORD, web, ctx.paint.fg(|p| p.title));
        layout.record(buf, Rect::new(at, 0, web, 1), Hit::PanelWeb);
        stop = at.saturating_sub(2);
    }
    stop.max(left)
}

/// One control of the full panel header: its label, its target, and whether
/// its column holds the panel's keys.
type Control = (&'static str, Hit, bool);

/// The full panel header's topic controls, the list's first, and their note:
/// `T hide` while the list stands, `T topics` while the human folded it, and
/// `D hide` / `D decisions` the same for the detail. While the frame is too
/// small for a column that has rows, no control of it but the note of what
/// the columns need. Nothing beside a side panel, in its narrow fallback, or
/// while no column is offered: the header is then the one it was.
fn topics_head(ctx: &Ctx<'_, '_>, area: Rect, stand: &Stand) -> (Vec<Control>, Option<String>) {
    use crate::app::model::Side;
    use crate::app::topics::{Detailing, Listing};
    let Some(topics) = ctx
        .wait
        .topics
        .filter(|_| *stand == (Stand::Full { note: None }))
    else {
        return (Vec::new(), None);
    };
    let (fit, focus) = (topics_fit(area), topics.focus);
    let (mut controls, mut short) = (Vec::new(), false);
    match topics.list {
        Some(Listing::Folded) => controls.push(("T topics", Hit::TopicsFold, false)),
        Some(Listing::Listed { .. }) if fit => {
            controls.push(("T hide", Hit::TopicsFold, focus == Some(Side::List)));
        }
        Some(Listing::Listed { .. }) => short = true,
        None => {}
    }
    match topics.detail {
        Some(Detailing::Folded) => controls.push(("D decisions", Hit::DetailFold, false)),
        Some(Detailing::Shown { .. }) if fit => {
            controls.push(("D hide", Hit::DetailFold, focus == Some(Side::Detail)));
        }
        Some(Detailing::Shown { .. }) => short = true,
        None => {}
    }
    let note = short.then(|| {
        if area.width < TOPICS_MIN.0 {
            format!("topics need {}", TOPICS_MIN.0)
        } else {
            format!("topics need {} rows", TOPICS_MIN.1)
        }
    });
    (controls, note)
}

/// The fewest cells the header's reason or work segment, or a directory beside
/// it, is worth drawing in.
const REASON_MIN: u16 = 12;

/// Keep the same choice for ordinary questions and dead tools.
fn named_ask<'a>(screen: &'a super::Screen<'_>) -> Option<&'a crate::app::overview::Open> {
    let viewed = match screen.composer {
        Composer::Viewing { seat } => Some(seat),
        _ => None,
    };
    let open = &screen.overview.open;
    [viewed, screen.model.focus()]
        .into_iter()
        .flatten()
        .find_map(|seat| open.iter().find(|ask| ask.seat == seat))
        .or(open.first())
}

struct Relaunch<'a> {
    lead: String,
    cause: &'a str,
    dot: &'static str,
    way: String,
}

impl Relaunch<'_> {
    /// Keep the activity while the name, `dead` and the action fit beside it.
    fn minimum(&self) -> u16 {
        super::paint::drawn_cols(&format!("{}dead {} {}", self.lead, self.dot, self.way))
    }

    fn words(&self, room: u16) -> String {
        use super::paint::{drawn_cols, fit};
        let Some(extra) = room.checked_sub(self.minimum()) else {
            return fit(&self.way, "", room);
        };
        let left = extra + drawn_cols("dead");
        let cause = if left < REASON_MIN && drawn_cols(self.cause) > left {
            "dead".to_owned()
        } else {
            fit(self.cause, "", left)
        };
        format!("{}{cause} {} {}", self.lead, self.dot, self.way)
    }
}

fn relaunch_hint<'a>(ctx: &'a Ctx<'_, '_>) -> Option<Relaunch<'a>> {
    let super::Dead { seat, menu } = ctx.wait.dead?;
    let screen = ctx.screen;
    let entry = screen.selected?;
    let ask = named_ask(screen)?;
    if ask.seat != seat {
        return None;
    }
    let here = menu && !screen.model.columns().drawing_panel;
    let way = if here {
        if matches!(
            screen.composer,
            Composer::Home { view: Some(_), .. } | Composer::Held { .. }
        ) {
            "Esc m relaunches it".to_owned()
        } else {
            "m relaunches it".to_owned()
        }
    } else {
        format!("ae @{} relaunch {seat}", entry.name)
    };
    let glyph = Mark::NeedsYou.glyph(ctx.icons);
    let dot = if ctx.icons { "·" } else { "-" };
    Some(Relaunch {
        lead: format!("{glyph} {seat}: "),
        cause: &ask.text,
        dot,
        way,
    })
}

/// The open ask the header names, as `⚠ <seat>: <words> · <age>` in `room`
/// cells: the seat the chat column views, else the one the cursor stands on,
/// else the first that waits. `None` when nothing waits or the room is under
/// [`REASON_MIN`].
pub(super) fn reason_words(ctx: &Ctx<'_, '_>, room: u16) -> Option<String> {
    let ask = named_ask(ctx.screen)?;
    let glyph = Mark::NeedsYou.glyph(ctx.icons);
    let lead = format!("{glyph} ");
    let room = room.checked_sub(cells(lead.chars().count()))?;
    if room < REASON_MIN {
        return None;
    }
    let words = format!("{}: {}", ask.seat, ask.text);
    Some(format!("{lead}{}", aged(&words, ask.age_secs, room)))
}
