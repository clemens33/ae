//! The board as rows of text: the one renderer for the chat's `/board`.
//!
//! The rows are plain text with the links they carry. A link is shown as the
//! destination the orchestrator wrote (a web URL, or an absolute path) and
//! targets the whole destination (the URL as written, or the `file://` URL of
//! the path), also on every fragment of a link that wraps. Every shown field
//! passes the one terminal-output gate, so a control character in a hostile
//! record never reaches a terminal as an escape.

use std::fmt::Write as _;
use std::ops::Range;
use std::path::Path;

use crate::board::terminal_text;
use crate::desk::backlog::{self, Backlog};
use crate::desk::{Desk, Item, Section};
use crate::time::Timestamp;

use super::link::encode_path;
use super::view::Zone;
use super::wrap::split_row;

/// What a row is, which fixes how a surface dresses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// The `BOARD  updated …` line.
    Header,
    /// A section heading.
    Heading,
    /// An item's text, with its id.
    Item,
    /// One link of an item, on its own row.
    Link,
    /// The marker that rows were cut for height.
    More,
    /// A line about the board itself: none is set, or it cannot be shown.
    Notice,
}

/// The part of a row a link covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowLink {
    /// The byte range of the covered text in the row's `text`.
    pub range: Range<usize>,
    /// The whole destination: a web URL as written, or the `file://` URL of
    /// the path. The same on every fragment of a wrapped link.
    pub url: String,
}

/// One row of the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeskRow {
    /// What the row is.
    pub kind: RowKind,
    /// The row's text, indent included.
    pub text: String,
    /// The links inside the text.
    pub links: Vec<RowLink>,
}

/// The cells an item's link rows are indented by.
const LINK_INDENT: usize = 2;
/// The cells a wrapped header or heading continues by.
const HANG: usize = 2;

/// Where a row break may stand: `width` cells, or none for `u16::MAX`.
fn room(width: u16) -> usize {
    if width == u16::MAX {
        usize::MAX
    } else {
        usize::from(width)
    }
}

/// `text` as rows of `kind` at most `width` cells wide: the first `lead`
/// cells in, every following row `hang` cells in. `url` is what every row's
/// text targets, when the text is a link.
fn push_wrapped(
    out: &mut Vec<DeskRow>,
    kind: RowKind,
    text: &str,
    (lead, hang): (usize, usize),
    width: usize,
    url: Option<&str>,
) {
    let mut rest = text;
    let mut indent = lead;
    loop {
        let indent_now = indent.min(width.saturating_sub(1));
        let (piece, tail) = split_row(rest, width.saturating_sub(indent_now));
        let mut row = " ".repeat(indent_now);
        let start = row.len();
        row.push_str(piece);
        let links = url
            .map(|url| {
                vec![RowLink {
                    range: start..row.len(),
                    url: url.to_owned(),
                }]
            })
            .unwrap_or_default();
        out.push(DeskRow {
            kind,
            text: row,
            links,
        });
        if tail.is_empty() {
            return;
        }
        rest = tail;
        indent = hang;
    }
}

/// `HH:MM:SS` of `at` and the zone's name: the viewer's zone when `zone` is
/// the `[+-]HHMM` answer tmux gave, else UTC.
fn clock(at: Timestamp, zone: Option<&str>) -> String {
    let (shift, label) = zone
        .and_then(Zone::parse)
        .map_or((0, "UTC".to_owned()), |zone| (zone.secs, zone.label));
    let stamp = Timestamp::from_epoch(at.epoch().saturating_add(shift)).to_string();
    let time = stamp.get(11..19).unwrap_or("--:--:--");
    format!("{time} {label}")
}

/// What a link shows, and where it points: a web URL is both; an absolute
/// path shows as itself and points at its `file://` URL.
fn destination(link: &str) -> (String, String) {
    if link.starts_with('/') {
        (terminal_text(link), encode_path(link))
    } else {
        (terminal_text(link), link.to_owned())
    }
}

fn push_item(out: &mut Vec<DeskRow>, item: &Item, width: usize) {
    let id = item.id.to_string();
    let text = format!("{id} {}", terminal_text(&item.text));
    push_wrapped(out, RowKind::Item, &text, (0, id.len() + 1), width, None);
    for link in &item.links {
        let (shown, url) = destination(link);
        push_wrapped(
            out,
            RowKind::Link,
            &shown,
            (LINK_INDENT, LINK_INDENT),
            width,
            Some(&url),
        );
    }
}

/// The board as rows `width` cells wide, `u16::MAX` meaning no wrapping: the
/// header, then each section that holds items with its heading, its items in
/// id order and each item's links on rows of their own. `zone` is the tmux
/// answer for the viewer's clock (`+0200`); `None` or anything else reads UTC.
#[must_use]
pub fn rows(desk: &Desk, width: u16, zone: Option<&str>) -> Vec<DeskRow> {
    let mut out = head(desk, width, zone);
    let width = room(width);
    for section in Section::ALL {
        let mut items = desk.items.iter().filter(|item| item.id.section == section);
        let Some(first) = items.next() else {
            continue;
        };
        push_wrapped(
            &mut out,
            RowKind::Heading,
            section.heading(),
            (0, HANG),
            width,
            None,
        );
        push_item(&mut out, first, width);
        for item in items {
            push_item(&mut out, item, width);
        }
    }
    out
}

/// The `BOARD  updated …` line as rows `width` cells wide: the head the flat
/// board starts with.
#[must_use]
pub fn head(desk: &Desk, width: u16, zone: Option<&str>) -> Vec<DeskRow> {
    let mut out = Vec::new();
    let header = format!("BOARD  updated {}", clock(desk.updated, zone));
    push_wrapped(
        &mut out,
        RowKind::Header,
        &header,
        (0, HANG),
        room(width),
        None,
    );
    out
}

/// `rows` cut to `height`: the rows that fit, the last one the marker
/// `+N more: /board` naming how many rows went. Nothing is cut when they all
/// fit, and nothing is left at height 0.
#[must_use]
pub fn fit(mut rows: Vec<DeskRow>, height: u16) -> Vec<DeskRow> {
    let height = usize::from(height);
    if rows.len() <= height {
        return rows;
    }
    if height == 0 {
        return Vec::new();
    }
    let keep = height - 1;
    let omitted = rows.len() - keep;
    rows.truncate(keep);
    rows.push(DeskRow {
        kind: RowKind::More,
        text: format!("+{omitted} more: /board"),
        links: Vec::new(),
    });
    rows
}

/// What reading the board of a session found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeskView {
    /// No record is set.
    Absent,
    /// A record stands that cannot be shown, and why.
    Unreadable(String),
    /// The record.
    Shown(Desk),
}

impl DeskView {
    /// The record in the session directory `dir`, read now.
    #[must_use]
    pub fn read(dir: &Path) -> Self {
        match crate::deskstore::read(dir) {
            Ok(None) => Self::Absent,
            Ok(Some(desk)) => Self::Shown(desk),
            Err(why) => Self::Unreadable(terminal_text(&why.to_string())),
        }
    }
}

/// The lines `/board` prints for `view`, each ending in a line break: the
/// whole board unwrapped, or the one line that says there is none or why it
/// cannot be shown. `zone` is the tmux answer for the viewer's clock.
#[must_use]
pub fn board_text(view: &DeskView, zone: Option<&str>) -> String {
    match view {
        DeskView::Absent => "no board set\n".to_owned(),
        DeskView::Unreadable(why) => format!("board unreadable: {why}\n"),
        DeskView::Shown(desk) => {
            rows(desk, u16::MAX, zone)
                .iter()
                .fold(String::new(), |mut text, row| {
                    text.push_str(&row.text);
                    text.push('\n');
                    text
                })
        }
    }
}

/// What reading the backlog of a session found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BacklogView {
    /// No backlog record is set.
    Absent,
    /// A record stands that cannot be shown, and why.
    Unreadable(String),
    /// The record.
    Shown(Backlog),
}

impl BacklogView {
    /// The backlog in the session directory `dir`, read now. The board's
    /// record is never opened: the two are separate files.
    #[must_use]
    pub fn read(dir: &Path) -> Self {
        match crate::deskstore::read_backlog(dir) {
            Ok(None) => Self::Absent,
            Ok(Some(kept)) => Self::Shown(kept),
            Err(why) => Self::Unreadable(terminal_text(&why.to_string())),
        }
    }
}

/// `BACKLOG  <n> parked, oldest <date>`: the count and the UTC date of the
/// longest-parked item. No item text.
fn backlog_head(kept: &Backlog) -> String {
    let oldest = kept
        .items
        .iter()
        .map(|item| item.since)
        .min_by_key(|since| since.epoch());
    match oldest {
        Some(since) => format!(
            "BACKLOG  {} parked, oldest {}",
            kept.items.len(),
            backlog::day(since)
        ),
        None => String::from("BACKLOG  0 parked"),
    }
}

/// The one line `/board` adds under the board for a backlog: its count and
/// its oldest date, ending in a line break. A backlog that is absent or holds
/// nothing adds no line; one that cannot be read says so, so that damage does
/// not hide the parked items.
#[must_use]
pub fn backlog_line(view: &BacklogView) -> String {
    match view {
        BacklogView::Absent => String::new(),
        BacklogView::Unreadable(why) => format!("BACKLOG unreadable: {why}\n"),
        BacklogView::Shown(kept) if kept.items.is_empty() => String::new(),
        BacklogView::Shown(kept) => format!("{}\n", backlog_head(kept)),
    }
}

/// The lines `/board backlog` prints, each ending in a line break: the count
/// line, then one `<id>  <date>  <text>` row per item in id order with each
/// link on a row of its own. It carries no live part.
#[must_use]
pub fn backlog_text(view: &BacklogView) -> String {
    match view {
        BacklogView::Absent => "no backlog set\n".to_owned(),
        BacklogView::Unreadable(why) => format!("backlog unreadable: {why}\n"),
        BacklogView::Shown(kept) => {
            let mut text = format!("{}\n", backlog_head(kept));
            for item in &kept.items {
                let _ = writeln!(
                    text,
                    "{}  {}  {}",
                    item.id,
                    backlog::day(item.since),
                    terminal_text(&item.text)
                );
                for link in &item.links {
                    let _ = writeln!(text, "{}{}", " ".repeat(LINK_INDENT), destination(link).0);
                }
            }
            text
        }
    }
}

/// The live part as `/board` prints it, each line ending in a line break:
/// `LIVE  as of <clock>`, then a row per session, seat and open ask to the
/// human, with ages. `zone` is the tmux answer for the viewer's clock.
#[must_use]
pub fn live_text(live: &crate::desklive::Live, zone: Option<&str>) -> String {
    live_text_with_summary(live, zone, None)
}

pub(super) fn live_text_with_summary(
    live: &crate::desklive::Live,
    zone: Option<&str>,
    unboarded: Option<&str>,
) -> String {
    let mut text = crate::desklive::header(live, &clock(live.as_of, zone));
    text.push('\n');
    if let Some(line) = unboarded {
        let _ = writeln!(text, "{line}");
    }
    for row in crate::desklive::rows(live, crate::desklive::Elapsed::Age) {
        text.push_str(&row);
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::parse_input;

    const SPREAD: &str = "DECIDE\nD1 | a\nD2 | b\nCOMING\nC1 | c\nRUNNING\nR1 | d\nLINKS\nL1 | e\n";

    fn desk(raw: &str) -> Desk {
        Desk {
            updated: Timestamp::from_epoch(0),
            items: parse_input(raw.as_bytes()).expect("a valid board"),
        }
    }

    #[test]
    fn the_head_is_the_header_the_flat_board_starts_with() {
        let desk = desk(SPREAD);
        for width in [14, 34, u16::MAX] {
            let head = head(&desk, width, None);
            assert!(head.iter().all(|row| row.kind == RowKind::Header));
            assert_eq!(head.as_slice(), &rows(&desk, width, None)[..head.len()]);
        }
        assert_eq!(
            head(&desk, u16::MAX, None)[0].text,
            "BOARD  updated 00:00:00 UTC"
        );
    }

    fn at(text: &str) -> Timestamp {
        Timestamp::parse(text).expect("a fixture stamp")
    }

    /// B4 parked on 2 November, B5 on 1 December.
    fn parked() -> Backlog {
        let first = backlog::parse_input(
            b"BACKLOG\nB4 | (was D17) parked-origin | https://example.test/a\n",
        )
        .expect("first input");
        let kept = Backlog {
            items: backlog::stamp(None, &first, at("2026-11-02T01:00:00Z")),
        };
        let both = backlog::parse_input(
            b"BACKLOG\nB4 | (was D17) parked-origin | https://example.test/a\nB5 | second-parked\n",
        )
        .expect("second input");
        Backlog {
            items: backlog::stamp(Some(&kept), &both, at("2026-12-01T00:00:00Z")),
        }
    }

    #[test]
    fn the_one_line_under_the_board_counts_and_dates_the_backlog_and_shows_no_text() {
        let view = BacklogView::Shown(parked());
        assert_eq!(
            backlog_line(&view),
            "BACKLOG  2 parked, oldest 2026-11-02\n"
        );
        let one = backlog::parse_input(b"BACKLOG\nB1 | a\n").expect("one");
        let single = Backlog {
            items: backlog::stamp(None, &one, at("2026-12-01T00:00:00Z")),
        };
        assert_eq!(
            backlog_line(&BacklogView::Shown(single)),
            "BACKLOG  1 parked, oldest 2026-12-01\n"
        );
    }

    #[test]
    fn the_line_is_empty_for_no_backlog_and_for_an_empty_one_and_says_so_when_damaged() {
        assert_eq!(backlog_line(&BacklogView::Absent), "");
        let empty = Backlog { items: Vec::new() };
        assert_eq!(backlog_line(&BacklogView::Shown(empty)), "");
        assert_eq!(
            backlog_line(&BacklogView::Unreadable("line 2: broken".to_owned())),
            "BACKLOG unreadable: line 2: broken\n"
        );
    }

    #[test]
    fn the_listing_has_a_row_per_item_with_its_day_and_its_links_and_no_live_part() {
        let text = backlog_text(&BacklogView::Shown(parked()));
        let want = [
            "BACKLOG  2 parked, oldest 2026-11-02",
            "B4  2026-11-02  (was D17) parked-origin",
            "  https://example.test/a",
            "B5  2026-12-01  second-parked",
        ]
        .join("\n")
            + "\n";
        assert_eq!(text, want);
        assert!(!text.contains("LIVE"));
        assert_eq!(backlog_text(&BacklogView::Absent), "no backlog set\n");
        assert_eq!(
            backlog_text(&BacklogView::Unreadable("broken".to_owned())),
            "backlog unreadable: broken\n"
        );
        let empty = Backlog { items: Vec::new() };
        assert_eq!(
            backlog_text(&BacklogView::Shown(empty)),
            "BACKLOG  0 parked\n"
        );
    }
}
