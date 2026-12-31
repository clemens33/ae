//! The console lane as text, and the memory a follow needs so each tick prints
//! only what is new.
//!
//! One code path serves the one-shot and every follow tick: [`Printed::step`]
//! takes the WHOLE lane, prints what it has not printed yet, and says when a
//! card or prompt it printed no longer stands. Every field — actor, target,
//! reason, coverage, tag, body — reaches the terminal through the board's
//! terminal renderer, applied once over the finished text.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::card::{self, Part, Role};
use super::fold;
use super::input::{Effect, Size};
use super::lane::{Item, Kind, Lane, OLD_CORE_GAP, Seat, Via};
use super::link;
use super::needs::{Cause, Row, Section, Source, Verdict};
use super::wrap::{clip, wrap, wrap_in};
use crate::board::{clock_text, terminal_text};
use crate::event_text::cell;
use crate::theme::{Look, Palette};
use crate::time::Timestamp;

/// What follows the words of the header of an ask that went through.
const SENT: &str = " · sent";

/// The cells of the bar every dressed row starts with.
const BAR_CELLS: usize = 1;

fn cells(text: &str) -> usize {
    text.chars().map(cell).sum()
}

/// The lines of `item`'s body: a decision card laid out by [`card::layout`],
/// every other body raw as ONE text part. Both the chat and the app draw
/// these, neutralising and wrapping each part through their usual door.
pub(crate) fn body_parts(item: &Item) -> Vec<Part<'_>> {
    if matches!(item.kind, Kind::Card { .. } | Kind::PastCard { .. }) {
        return card::layout(&item.body);
    }
    vec![Part {
        role: Role::Text,
        text: &item.body,
    }]
}

/// `text` of a `kind` turn as the console draws it: what an agent wrote goes
/// without its Markdown marks ([`crate::chatmd::plain`]).
fn drawn<'a>(kind: &Kind, text: &'a str) -> Cow<'a, str> {
    if kind.agent_prose() {
        crate::chatmd::plain(text)
    } else {
        Cow::Borrowed(text)
    }
}

/// Lane text a [`Style`] has already neutralised and dressed: the one text a
/// paint writes as it is. Only [`Printed::lane`] makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Styled(String);

impl Styled {
    /// The text, escapes included.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Who a row speaks for, which fixes the hue it wears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Voice {
    Human,
    Lead,
    Colead,
    System,
}

/// The viewer's clock zone, as tmux spelled it (`+0200`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Zone {
    pub(super) label: String,
    pub(super) secs: i64,
}

impl Zone {
    /// `[+-]HHMM` with a real hour and minute, else nothing: the answer is
    /// printed, so a malformed one is never kept.
    pub(super) fn parse(answer: &str) -> Option<Self> {
        let digits = answer.strip_prefix(['+', '-'])?;
        if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let hours = digits.get(..2)?.parse::<i64>().ok()?;
        let minutes = digits.get(2..)?.parse::<i64>().ok()?;
        let sign = if answer.starts_with('-') { -1 } else { 1 };
        (hours < 24 && minutes < 60).then(|| Self {
            label: answer.to_owned(),
            secs: sign * (hours * 3600 + minutes * 60),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Dress {
    palette: Palette,
    glyph: &'static str,
    /// What an option of a decision card wears before its words.
    bullet: &'static str,
    zone: Option<Zone>,
    main: String,
    /// Where a path in a body resolves: the base its links are built against.
    base: link::Base,
}

/// How a console draws what it prints: [`Style::PLAIN`] is today's bytes, a
/// dressed style wears its session's palette. This type is the ONE place an
/// escape sequence is written, and it neutralises every field before it wraps
/// one, so no record can reach the terminal inside an escape ae did not write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Style(Option<Dress>);

impl Style {
    /// No colour, no bar, UTC: the bytes of a pipe or a file.
    pub const PLAIN: Self = Self(None);

    /// Whether a console on a terminal (`tty`) drawn in `look` is dressed at
    /// all. A look nobody could read counts as the default one.
    #[must_use]
    pub fn wanted(tty: bool, look: Option<Look>) -> bool {
        tty && look.is_none_or(|look| look.drawn)
    }

    /// The style for a console on a terminal or not. `zone` is the raw answer
    /// tmux gave for the viewer's zone, kept only when it is `[+-]HHMM`; `main`
    /// is the lead seat's name, whose rows wear the lead hue.
    #[must_use]
    pub fn resolve(tty: bool, look: Option<Look>, zone: Option<&str>, main: &str) -> Self {
        if !Self::wanted(tty, look) {
            return Self::PLAIN;
        }
        let look = look.unwrap_or(Look::DEFAULT);
        Self(Some(Dress {
            palette: look.palette,
            glyph: if look.icons { "▌" } else { "|" },
            bullet: if look.icons { "• " } else { "- " },
            zone: zone.and_then(Zone::parse),
            main: main.to_owned(),
            base: link::Base::default(),
        }))
    }

    /// This style resolving the relative and home paths of a body against
    /// `base`. A plain style stays plain: it writes no link.
    #[must_use]
    pub fn with_base(mut self, base: link::Base) -> Self {
        if let Some(dress) = self.0.as_mut() {
            dress.base = base;
        }
        self
    }

    /// The viewer's zone as tmux spelled it, when a real one is kept.
    #[must_use]
    pub(crate) fn zone(&self) -> Option<&str> {
        let dress = self.0.as_ref()?;
        dress.zone.as_ref().map(|zone| zone.label.as_str())
    }

    /// `micros` on the viewer's clock.
    #[must_use]
    pub fn shift(&self, micros: i64) -> i64 {
        let zone = self.0.as_ref().and_then(|dress| dress.zone.as_ref());
        micros.saturating_add(zone.map_or(0, |zone| zone.secs).saturating_mul(1_000_000))
    }

    /// The day divider, with its own newline.
    #[must_use]
    pub fn day(&self, day: &str) -> String {
        let zone = self.0.as_ref().and_then(|dress| dress.zone.as_ref());
        let text = format!("# {day} {}\n", zone.map_or("UTC", |zone| &zone.label));
        self.paint(|palette| palette.dim, false, &text)
    }

    /// A row's header, with its own newline.
    #[must_use]
    pub fn head(&self, kind: &Kind, time: &str) -> String {
        self.head_with(kind, &tag(kind), time, false)
    }

    /// [`Style::head`] with `words` after the time, followed by the dim
    /// [`SENT`] when `sent`.
    fn head_with(&self, kind: &Kind, words: &str, time: &str, sent: bool) -> String {
        let suffix = if sent { SENT } else { "" };
        let Some(dress) = &self.0 else {
            // A fleet line is one plain line: the minute and the words.
            if matches!(kind, Kind::Fleet { .. }) {
                return terminal_text(&format!("{time} {words}{suffix}\n"));
            }
            return terminal_text(&format!("## {time} {words}{suffix}\n"));
        };
        let voice = dress.voice(kind);
        let bold = matches!(
            kind,
            Kind::Asked { .. } | Kind::NotDelivered { .. } | Kind::Closed { .. }
        );
        let stamp = self.paint(|p| p.dim, false, time);
        let words = self.paint(|p| Dress::hue(p, voice), bold, words);
        let suffix = self.paint(|p| p.dim, false, suffix);
        format!("{} {stamp} {words}{suffix}\n", self.bar(kind))
    }

    /// [`Style::head`] for a pane `width` cells wide: every visual row keeps the bar,
    /// a dressed style wrapping the header like a body row.
    fn head_in(
        &self,
        kind: &Kind,
        words: &str,
        time: &str,
        width: Option<usize>,
        sent: bool,
    ) -> String {
        let (Some(dress), Some(width)) = (&self.0, width) else {
            return self.head_with(kind, words, time, sent);
        };
        let (voice, mut stamp) = (dress.voice(kind), time.len());
        let bold = matches!(
            kind,
            Kind::Asked { .. } | Kind::NotDelivered { .. } | Kind::Closed { .. }
        );
        let text = terminal_text(&format!("{time} {words}"));
        let mut out = String::new();
        let mut last = 0;
        for (gap, piece) in wrap(&text, width, 1) {
            let (dim, words) = piece
                .split_at_checked(stamp.min(piece.len()))
                .unwrap_or(("", &piece));
            stamp -= dim.len();
            let (sep, words) = words.split_at(words.len() - words.trim_start().len());
            last = gap + cells(&piece);
            let words = self.paint(|p| Dress::hue(p, voice), bold, words);
            let dim = self.paint(|p| p.dim, false, dim);
            let _ = writeln!(
                out,
                "{}{}{dim}{sep}{words}",
                self.bar(kind),
                " ".repeat(gap)
            );
        }
        if sent {
            // The suffix rides the header's last row while the pane holds it,
            // else it takes a row of its own.
            if last + cells(SENT) + BAR_CELLS <= width {
                out.truncate(out.len() - 1);
                let _ = writeln!(out, "{}", self.paint(|p| p.dim, false, SENT));
            } else {
                for (gap, piece) in wrap(&SENT[1..], width, 1) {
                    let tail = self.paint(|p| p.dim, false, &piece);
                    let _ = writeln!(out, "{}{}{tail}", self.bar(kind), " ".repeat(gap));
                }
            }
        }
        out
    }

    /// [`Style::line`] for a pane `width` cells wide: every visual row keeps the
    /// bar. One string per visual row, each with its own newline. A plain style
    /// wraps only when `fold` counts its rows; a pipe's bytes never wrap.
    fn line_rows(&self, kind: &Kind, text: &str, width: Option<usize>, fold: bool) -> Vec<String> {
        let Some(width) = width.filter(|_| self.0.is_some() || fold) else {
            return vec![self.line(kind, text)];
        };
        self.rows(kind, &terminal_text(text), width, true, str::to_owned)
    }

    /// The rows of one part of a body: a gap is one empty row behind the
    /// margin, evidence dims, an option hangs its wrapped rows under its words,
    /// and text is drawn line by line as [`Style::line_rows`] draws it.
    fn part_rows(
        &self,
        kind: &Kind,
        part: Part<'_>,
        width: Option<usize>,
        fold: bool,
    ) -> Vec<String> {
        match part.role {
            Role::Gap => self.line_rows(kind, "", width, fold),
            Role::Text => part
                .text
                .split('\n')
                .flat_map(|line| self.line_rows(kind, line, width, fold))
                .collect(),
            Role::Evidence => part
                .text
                .split('\n')
                .flat_map(|line| self.dim_rows(kind, line, width, fold))
                .collect(),
            Role::Option { label } => {
                let (mark, words) = match part.text.split_at_checked(label) {
                    Some((mark, words)) if label > 0 => (mark, words),
                    _ => (self.bullet(), part.text),
                };
                self.option_rows(kind, mark, words, width, fold)
            }
        }
    }

    /// What an unlabelled option wears: a bullet, ASCII when the look's icons
    /// are off and on a plain style.
    fn bullet(&self) -> &'static str {
        self.0.as_ref().map_or("- ", |dress| dress.bullet)
    }

    /// [`Style::line_rows`] in the dim hue.
    fn dim_rows(&self, kind: &Kind, text: &str, width: Option<usize>, fold: bool) -> Vec<String> {
        let Some(width) = width.filter(|_| self.0.is_some() || fold) else {
            let body = match &self.0 {
                Some(dress) => woven(&terminal_text(text), &dress.base, |piece| self.dim(piece)),
                None => self.dim(text),
            };
            return vec![format!("{}{}\n", self.margin(kind), body)];
        };
        self.rows(kind, &terminal_text(text), width, true, |piece| {
            self.dim(piece)
        })
    }

    /// An option's rows: `mark` then its `words`, every wrapped row hanging
    /// under the words rather than under the mark.
    fn option_rows(
        &self,
        kind: &Kind,
        mark: &str,
        words: &str,
        width: Option<usize>,
        fold: bool,
    ) -> Vec<String> {
        // Every mark is narrow: a bullet, or an ASCII label.
        let hang = mark.chars().count();
        let Some(width) = width.filter(|_| self.0.is_some() || fold) else {
            let lines = words.split('\n').enumerate();
            let line = |(at, line): (usize, &str)| {
                let mark = if at == 0 {
                    mark.to_owned()
                } else {
                    " ".repeat(hang)
                };
                self.line(kind, &format!("{mark}{line}"))
            };
            return lines.map(line).collect();
        };
        let bar = if self.0.is_some() { BAR_CELLS } else { 0 };
        let rows = self.wrapped(
            &terminal_text(words),
            width.saturating_sub(hang),
            2,
            bar,
            true,
        );
        let mut ids = Vec::new();
        rows.into_iter()
            .enumerate()
            .map(|(at, row)| {
                let (gap, piece) = (
                    row.gap,
                    weave(&row.piece, &row.links, &mut ids, str::to_owned),
                );
                let mark = if at == 0 {
                    terminal_text(mark)
                } else {
                    " ".repeat(hang)
                };
                // The mark sits at the margin; the words' own indent follows it.
                let (margin, indent) = (gap.min(2), gap.saturating_sub(2));
                let (margin, indent) = (" ".repeat(margin), " ".repeat(indent));
                format!("{}{margin}{mark}{indent}{piece}\n", self.bar(kind))
            })
            .collect()
    }

    /// [`Style::under`] for a pane `width` cells wide: every visual row keeps the bar.
    fn under_in(&self, kind: &Kind, line: &str, width: Option<usize>) -> String {
        let (Some(_), Some(width)) = (&self.0, width) else {
            return self.under(kind, line);
        };
        let rows = self.rows(kind, &terminal_text(line), width, false, |piece| {
            self.status_as(line, piece)
        });
        rows.concat()
    }

    /// `text` wrapped, each row behind the bar of `kind`, its piece dressed by
    /// `dress`, with its own newline.
    fn rows(
        &self,
        kind: &Kind,
        text: &str,
        width: usize,
        linked: bool,
        dress: impl Fn(&str) -> String,
    ) -> Vec<String> {
        let bar = if self.0.is_some() { BAR_CELLS } else { 0 };
        let mut ids = Vec::new();
        let row = |row: link::Row| {
            let piece = weave(&row.piece, &row.links, &mut ids, &dress);
            format!("{}{}{piece}\n", self.bar(kind), " ".repeat(row.gap))
        };
        let rows = self.wrapped(text, width, 2, bar, linked);
        rows.into_iter().map(row).collect()
    }

    /// `text` wrapped by [`wrap_in`], each row carrying the links in its
    /// piece when `linked` and this style is dressed, else none.
    fn wrapped(
        &self,
        text: &str,
        width: usize,
        first: usize,
        bar: usize,
        linked: bool,
    ) -> Vec<link::Row> {
        if let Some(dress) = self.0.as_ref().filter(|_| linked) {
            return link::wrapped(text, width, first, bar, &dress.base);
        }
        let bare = |(gap, piece)| link::Row {
            gap,
            piece,
            links: Vec::new(),
        };
        wrap_in(text, width, first, bar)
            .into_iter()
            .map(bare)
            .collect()
    }

    /// One body line of a row, with its own newline.
    #[must_use]
    pub fn line(&self, kind: &Kind, text: &str) -> String {
        let text = terminal_text(text);
        let body = match &self.0 {
            Some(dress) => woven(&text, &dress.base, str::to_owned),
            None => text,
        };
        format!("{}{body}\n", self.margin(kind))
    }

    /// A status line printed under its row, with its own newline.
    #[must_use]
    pub fn under(&self, kind: &Kind, line: &str) -> String {
        format!("{}{}\n", self.margin(kind), self.status(line))
    }

    /// ae's own status line, coloured by what it says (`sent`, `uncertain`, `not
    /// delivered`, `refused`), without a newline.
    #[must_use]
    pub fn status(&self, line: &str) -> String {
        self.status_as(line, line)
    }

    /// `piece` of a status `line`, in the hue the whole line says.
    fn status_as(&self, line: &str, piece: &str) -> String {
        self.paint(|palette| Dress::tone(palette, line), false, piece)
    }

    /// A quiet notice, its trailing newlines kept outside the colour.
    #[must_use]
    pub fn dim(&self, text: &str) -> String {
        self.paint(|palette| palette.dim, false, text)
    }

    /// `text` in the hue of the human, as the input prompt wears it.
    #[must_use]
    pub fn human(&self, text: &str) -> String {
        self.paint(|palette| Dress::hue(palette, Voice::Human), false, text)
    }

    /// The address above the prompt uses the target's palette.
    pub(super) fn target(&self, text: &str, orchestrator: bool) -> String {
        let hue = |palette: &Palette| {
            if orchestrator {
                palette.working
            } else {
                palette.title
            }
        };
        self.paint(hue, orchestrator, text)
    }

    fn bar(&self, kind: &Kind) -> String {
        let Some(dress) = &self.0 else {
            return String::new();
        };
        let voice = dress.voice(kind);
        self.paint(|palette| Dress::hue(palette, voice), false, dress.glyph)
    }

    /// What starts a body or status line: two spaces, behind the bar once dressed.
    fn margin(&self, kind: &Kind) -> String {
        format!("{}  ", self.bar(kind))
    }

    /// THE writer of escape sequences: neutralise `text`, then wrap it, the
    /// trailing newlines outside the wrap. 24-bit foreground, bold on request,
    /// one reset.
    fn paint(&self, hue: impl Fn(&Palette) -> &'static str, bold: bool, text: &str) -> String {
        let text = terminal_text(text);
        let Some(dress) = &self.0 else {
            return text;
        };
        let body = text.trim_end_matches('\n');
        if body.is_empty() {
            return text;
        }
        let hex = hue(&dress.palette);
        let channel = |at: usize| {
            let pair = hex.get(at..at + 2);
            pair.and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .unwrap_or(0)
        };
        let (open, rgb) = (if bold { "\x1b[1m" } else { "" }, [1, 3, 5].map(channel));
        let tail = &text[body.len()..];
        format!(
            "{open}\x1b[38;2;{};{};{}m{body}\x1b[0m{tail}",
            rgb[0], rgb[1], rgb[2]
        )
    }
}

/// OSC 8 sequences, spelled once. The open carries the link's `id`, so the
/// rows of a link a wrap split highlight together; the close is parameterless.
fn osc8_open(id: usize, url: &str) -> String {
    format!("\x1b]8;id={id};{url}\x1b\\")
}

const OSC8_CLOSE: &str = "\x1b]8;;\x1b\\";

/// `piece` with each of `links` between an OSC 8 open and close and underlined,
/// `dress` applied to every part around and inside them. `seen` holds the URLs
/// this text linked so far: a URL's id is its place there, so every part of a
/// link a wrap split shares one. A link whose range does not cut `piece` at
/// char boundaries, or whose URL is not [`link::is_safe_url`], is left as the
/// text it is: nothing unsafe is ever written inside an escape.
fn weave(
    piece: &str,
    links: &[link::Link],
    seen: &mut Vec<String>,
    dress: impl Fn(&str) -> String,
) -> String {
    let mut out = String::with_capacity(piece.len());
    let mut at = 0;
    for link in links {
        let (Some(before), Some(inside)) =
            (piece.get(at..link.start), piece.get(link.start..link.end))
        else {
            continue;
        };
        if inside.is_empty() || !link::is_safe_url(&link.url) {
            continue;
        }
        let id = if let Some(place) = seen.iter().position(|url| *url == link.url) {
            place + 1
        } else {
            seen.push(link.url.clone());
            seen.len()
        };
        out.push_str(&dress(before));
        out.push_str(&osc8_open(id, &link.url));
        out.push_str("\x1b[4m");
        out.push_str(&dress(inside));
        out.push_str("\x1b[24m");
        out.push_str(OSC8_CLOSE);
        at = link.end;
    }
    out.push_str(&dress(piece.get(at..).unwrap_or_default()));
    out
}

/// `text` scanned for links against `base` and woven, one id space for the line.
fn woven(text: &str, base: &link::Base, dress: impl Fn(&str) -> String) -> String {
    weave(text, &link::scan(text, base), &mut Vec::new(), dress)
}

impl Dress {
    fn hue(palette: &Palette, voice: Voice) -> &'static str {
        match voice {
            Voice::Human => palette.title,
            Voice::Lead => palette.working,
            Voice::Colead => palette.stale,
            Voice::System => palette.dim,
        }
    }

    fn tone(palette: &Palette, line: &str) -> &'static str {
        // A word, not a prefix: `sentinel` is no outcome.
        let starts = |word: &str| {
            let rest = line.strip_prefix(word);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', ';', ':']))
        };
        if starts("sent") {
            palette.done
        } else if starts("uncertain") || starts("no record of") || starts("the draft is kept") {
            palette.waiting_agent
        } else if starts("not delivered") || starts("refused") {
            palette.dead
        } else {
            palette.dim
        }
    }

    /// The voice a seat of this name speaks in: `ae` is the system, the main
    /// seat the lead, any other seat the colead.
    fn seat(&self, name: &str) -> Voice {
        match name {
            "ae" => Voice::System,
            name if name == self.main => Voice::Lead,
            _ => Voice::Colead,
        }
    }

    fn voice(&self, kind: &Kind) -> Voice {
        match kind {
            Kind::Pane { .. }
            | Kind::Inbound { .. }
            | Kind::Asked { .. }
            | Kind::NotDelivered { .. }
            | Kind::Paused { .. }
            | Kind::Closed { .. } => Voice::Human,
            Kind::Assistant { seat, .. }
            | Kind::Answer { seat, .. }
            | Kind::Card { seat }
            | Kind::PastCard { seat }
            | Kind::NeedsYou { seat } => self.seat(seat),
            Kind::Reply { from, .. } | Kind::Unadmitted { from, .. } => self.seat(from),
            Kind::Said { who } => self.seat(who),
            // Progress, not a turn the human must read: drawn dim.
            Kind::Accepted { .. } | Kind::Fleet { .. } => Voice::System,
        }
    }
}

/// The first line of every console: what it is, and what it is not yet.
#[must_use]
pub fn header(session: &str, seats: &[Seat]) -> String {
    let names: Vec<&str> = seats.iter().map(|seat| seat.name.as_str()).collect();
    terminal_text(&format!(
        "chat: {session} — lead pair {} · preview of existing data: transcript turns are mirrors, chat-bridge replies are 600-character summaries, nothing here answers and only lines typed in the owner chat ask · scope: current conversations plus recorded predecessors, board limits; agent-to-agent turns are not shown\n",
        names.join(", ")
    ))
}

/// What `item`'s header says after its time: its [`tag`], except that an
/// acceptance is ONE row, its note riding the header and no body following.
fn heading(item: &Item) -> String {
    let words = tag(&item.kind);
    if !matches!(item.kind, Kind::Accepted { .. }) || item.body.is_empty() {
        return words;
    }
    let note: Vec<&str> = item.body.lines().collect();
    format!("{words} · {}", note.join(" "))
}

/// The tag a row wears after its time.
pub(super) fn tag(kind: &Kind) -> String {
    let prior = |generation: u8| match generation {
        0 => String::new(),
        n => format!(" · prior {n}"),
    };
    match kind {
        Kind::Pane { seat, generation } => {
            format!("{seat} pane (transcript){}", prior(*generation))
        }
        Kind::Assistant { seat, generation } => {
            format!("{seat} assistant (transcript){}", prior(*generation))
        }
        Kind::Inbound { from, to } => format!("{from} → {to}"),
        Kind::Reply { from, to } => format!("{from} → {to} · preview (600-char summary)"),
        Kind::Said { who } => format!("said {who}"),
        Kind::Card { seat } => format!("DECISION {seat} · waiting-user"),
        Kind::PastCard { seat } => format!("DECISION {seat} · closed"),
        Kind::NeedsYou { seat } => format!("NEEDS YOU {seat} · needs you in its pane"),
        Kind::Asked {
            to,
            uncertain,
            gap,
            via,
            ..
        } => {
            let sender = match via {
                Some(Via::Dispatcher(_)) => crate::tracked::ORCHESTRATOR_DISPLAY,
                _ => "you",
            };
            let mut tag = format!("{sender} → {to}");
            if let Some(via) = via {
                let _ = write!(tag, " · {}", via.badge());
            }
            if *uncertain {
                let _ = write!(tag, " · uncertain: check the {to} pane");
            }
            // A legacy ask has no stored body to name as missing.
            if let Some(gap) = gap.as_deref().filter(|gap| *gap != OLD_CORE_GAP) {
                let _ = write!(tag, " · {gap}");
            }
            tag
        }
        Kind::NotDelivered { to, .. } => format!("you → {to} · not delivered"),
        Kind::Paused { id } => format!("you · paused {id}"),
        Kind::Closed { .. } => "you closed an ask".to_owned(),
        Kind::Answer {
            seat,
            follow_up,
            late,
            gap,
            speaker,
            ..
        } => {
            let mut tag = format!("{seat} answers");
            if *follow_up > 0 {
                let _ = write!(tag, " · follow-up {follow_up}");
            }
            if *late {
                tag.push_str(" · late (closed)");
            }
            if let Some(profile) = speaker {
                let _ = write!(tag, " · speaker {seat} now {profile}");
            }
            if let Some(gap) = gap {
                let _ = write!(tag, " · {gap} · preview (600-char summary)");
            }
            tag
        }
        Kind::Unadmitted { from, why, .. } => {
            format!("{from} reply · not admitted: {why} · preview (600-char summary)")
        }
        Kind::Accepted { seat, .. } => format!("{seat} accepted"),
        Kind::Fleet { words, .. } => words.clone(),
    }
}

/// The memory key of a console-thread row: its record's position in the read.
const CONSOLE_KEY: &str = "console record ";

/// A card, prompt or paused message this console printed that may yet stop
/// standing: the words its `-- closed:` line names it by and, for a decision
/// card, the seat and words its past entry will arrive with when it does.
#[derive(Debug)]
struct Standing {
    label: String,
    card: Option<(String, String)>,
    first: Option<usize>,
}

impl Standing {
    fn of(item: &Item) -> Self {
        let card = match &item.kind {
            Kind::Card { seat } => Some((seat.clone(), item.body.clone())),
            _ => None,
        };
        Self {
            label: tag(&item.kind),
            first: item.record,
            card,
        }
    }

    fn closing(&self, lane: &Lane) -> String {
        if let Some((seat, _)) = &self.card {
            for row in &lane.items {
                match &row.kind {
                    Kind::Asked { to, via: None, .. } | Kind::Inbound { to, .. }
                        if to == seat && row.record > self.first =>
                    {
                        return format!("{} · you wrote to {seat}", self.label);
                    }
                    Kind::Card { seat: now } if now == seat => {
                        return format!("{} · {seat} asks another question", self.label);
                    }
                    _ => {}
                }
            }
        }
        format!("{} is no longer standing", self.label)
    }
}

/// What a console has already printed: rows by multiplicity (two records of
/// equal words in one second are two rows), the cards and prompts it printed
/// that may yet stop standing, the lane-derived gaps it named, and the day.
#[derive(Debug, Default)]
pub struct Printed {
    shown: BTreeMap<String, usize>,
    open: BTreeMap<String, Standing>,
    gaps: BTreeSet<String>,
    day: Option<String>,
    pending: Vec<Pending>,
    /// Submission ids survive a journal rebase; their outcomes print once.
    outcomes: BTreeSet<String>,
    /// Whether a turn longer than [`fold::SHOWN`] rows prints folded: only
    /// where a `/more` can be typed.
    fold: bool,
    /// The folds this console printed, by the handle its fold row names.
    handles: BTreeMap<u32, Slot>,
    /// The handle the next fold takes.
    handle: u32,
    /// The lane of the last pass, which a `/more` reads its turn from. Kept
    /// only while folding.
    last: Lane,
    style: Style,
    width: Option<usize>,
    /// The "needs you" section last printed from a settled read, by its rows.
    needs: Option<String>,
    /// The reason the section's current unsettled episode was named for.
    needs_gap: Option<String>,
    /// The wall clock of the last section read, epoch seconds: a gap past
    /// [`RESUME_GAP_SECS`] marks a host resume.
    needs_last: Option<i64>,
    /// The watchdog silence stays graced while the wall clock is before this.
    needs_grace_until: Option<i64>,
    /// The live part `/board` printed last, reused for a minute.
    live: crate::desklive::Cache<crate::desklive::BoardLive>,
    /// The doubt classes the section last disclosed.
    needs_doubt: BTreeSet<&'static str>,
}

/// A folded turn a handle names: its identity in a lane, never its text.
#[derive(Debug)]
struct Slot {
    /// [`turn_key`]'s hash and which of the lane's equal ones it is.
    turn: (u64, usize),
    /// Named by its journal position, which a rewritten journal reuses.
    record: bool,
    /// The journal was rewritten under a `record` turn.
    stale: bool,
    /// The turn is an ask this chat saw go through, and what stayed to say of it.
    outcome: Option<(bool, String)>,
}

/// What a submission's outcome puts on the console: the ask it answers, the
/// line that stays visible under it, and whether the ask went through, which
/// its header says instead of a line.
#[derive(Debug)]
struct Pending {
    id: String,
    line: String,
    sent: bool,
    passes: u8,
}

impl Pending {
    /// The lines this outcome prints when its ask row never comes.
    fn lines(&self) -> impl Iterator<Item = &str> {
        let sent = self.sent.then_some("sent");
        sent.into_iter()
            .chain((!self.line.is_empty()).then_some(self.line.as_str()))
    }
}

/// What names a turn across passes: its journal position when it has one, else
/// its words.
fn turn_key(item: &Item) -> String {
    // A fleet line is one occurrence: its `ref` alone names it, whatever the
    // clock or the words say, and a trim of the journal cannot change it.
    if let Kind::Fleet { id, .. } = &item.kind {
        return format!("fleet|{id}");
    }
    if let Kind::Card { seat } = &item.kind {
        return format!("card|{seat}|{:?}|{}", item.record, item.body);
    }
    match &item.record {
        Some(record) if item.in_thread() => format!("{CONSOLE_KEY}{record}"),
        _ => format!("{}|{:?}|{}", item.micros, item.kind, item.body),
    }
}

fn hashed(key: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

impl Printed {
    /// A console that draws what it prints in `style`; `default()` is plain.
    #[must_use]
    pub fn styled(style: Style) -> Self {
        Self {
            style,
            ..Self::default()
        }
    }

    /// How this console draws.
    #[must_use]
    pub fn style(&self) -> &Style {
        &self.style
    }

    /// Whether this console is dressed.
    #[must_use]
    pub fn dressed(&self) -> bool {
        self.style.0.is_some()
    }

    /// Whether this console folds long turns, which it can only do by counting
    /// the rows its pane draws.
    #[must_use]
    pub fn folds(&self) -> bool {
        self.fold
    }

    /// The pane width, in cells, the rows printed from now on are wrapped to.
    pub fn set_width(&mut self, width: Option<usize>) {
        self.width = width;
    }

    /// The first line of the console, drawn in this console's style.
    #[must_use]
    pub fn headline(&self, session: &str, seats: &[Seat]) -> String {
        self.style.dim(&header(session, seats))
    }

    /// `text`, which one of this console's own prints produced, as the effect
    /// that shows it. A dressed console's text carries its own escapes, so it
    /// travels as [`Styled`] and is written as it is; a plain one stays inert
    /// lane text.
    pub(super) fn lane(&self, text: String) -> Effect {
        match self.style {
            Style(None) => Effect::Lane(text),
            Style(Some(_)) => Effect::Styled(Styled(text)),
        }
    }

    /// `/board`: the board of the session in `dir`, read now, then the live
    /// part of the fleet (read at most once a minute), as the lane text that
    /// shows both. `own` is this console's session. The clock reads in the
    /// viewer's zone.
    pub(super) fn board(&mut self, dir: &std::path::Path, own: &str) -> Effect {
        let view = super::deskview::DeskView::read(dir);
        let zone = self.style.zone();
        let mut text = super::deskview::board_text(&view, zone);
        text.push_str(&super::deskview::backlog_line(
            &super::deskview::BacklogView::read(dir),
        ));
        let now = crate::time::Timestamp::now().epoch();
        let sample = self.live.get(now, || {
            crate::doors::state_root(crate::shape::current()).map_or_else(
                || crate::desklive::BoardLive {
                    live: crate::desklive::Live {
                        as_of: crate::time::Timestamp::from_epoch(now),
                        sessions: Vec::new(),
                        losses: 1,
                    },
                    candidates: None,
                },
                |root| crate::desklive::BoardLive::collect(&root, own, dir),
            )
        });
        let unboarded = sample
            .candidates
            .as_ref()
            .and_then(|candidates| match &view {
                super::deskview::DeskView::Shown(desk) => candidates.fleet_line(Some(desk)),
                super::deskview::DeskView::Absent => candidates.fleet_line(None),
                super::deskview::DeskView::Unreadable(_) => None,
            });
        text.push('\n');
        text.push_str(&super::deskview::live_text_with_summary(
            &sample.live,
            zone,
            unboarded.as_deref(),
        ));
        self.lane(text)
    }

    /// `/board backlog`: the backlog of the session in `dir`, read now, as the
    /// lane text that shows it. It has no live part.
    pub(super) fn backlog(&mut self, dir: &std::path::Path) -> Effect {
        let view = super::deskview::BacklogView::read(dir);
        self.lane(super::deskview::backlog_text(&view))
    }

    /// Keep an outcome until its ask row prints, or two readable passes have
    /// found no row. Repeated submission ids never queue another outcome.
    pub fn outcome(&mut self, id: &str, line: String) {
        if self.outcomes.insert(id.to_owned()) {
            self.pending.push(Pending {
                id: id.to_owned(),
                line,
                sent: false,
                passes: 2,
            });
        }
    }

    /// [`Printed::outcome`] for an ask that went through: its header says so
    /// when its row prints, and `warn`, what is left to say of it, stays
    /// visible under the row.
    pub fn sent(&mut self, id: &str, warn: Option<String>) {
        if self.outcomes.insert(id.to_owned()) {
            self.pending.push(Pending {
                id: id.to_owned(),
                line: warn.unwrap_or_default(),
                sent: true,
                passes: 2,
            });
        }
    }

    /// Fold turns longer than [`fold::SHOWN`] rows from now on: set only where
    /// a `/more` can be typed, for a pipe or a file prints whole.
    pub fn set_fold(&mut self, on: bool) {
        self.fold = on;
    }

    /// The seats whose question this console printed and still reads as standing.
    pub(super) fn asking(&self) -> Vec<String> {
        let cards = self.open.values().filter_map(|was| was.card.as_ref());
        cards.map(|(seat, _)| seat.clone()).collect()
    }

    /// Keep `lane`, the one a pass just printed from, for the next `/more`.
    pub fn keep(&mut self, lane: Lane) {
        if self.fold {
            self.last = lane;
        }
    }

    /// [`Printed::more`] over the lane [`Printed::keep`] kept last.
    ///
    /// # Errors
    ///
    /// As [`Printed::more`].
    pub fn more_last(&self, handle: &str) -> Result<String, String> {
        self.more(handle, &self.last)
    }

    /// Flush held outcomes when this follow cannot continue. Their ids stay
    /// remembered, so a late row or another queue attempt cannot repeat them.
    pub fn flush_outcomes(&mut self) -> String {
        let mut out = String::new();
        for pending in std::mem::take(&mut self.pending) {
            for line in pending.lines() {
                let _ = writeln!(out, "{}", self.style.status(line));
            }
        }
        out
    }

    /// Print what `lane` holds that this console has not: `board_gaps` is how
    /// many leading coverage rows are the board's own — its follow already
    /// names each once, so they always print — and the rest are named once.
    pub fn step(&mut self, lane: &Lane, board_gaps: usize, settled: bool) -> String {
        let mut out = String::new();
        for (index, gap) in lane.coverage.iter().enumerate() {
            if index < board_gaps || self.gaps.insert(gap.clone()) {
                out.push_str(&self.style.dim(&format!("coverage incomplete: {gap}\n")));
            }
        }
        let (mut in_lane, mut standing) = (BTreeMap::new(), BTreeMap::new());
        for item in &lane.items {
            let key = turn_key(item);
            let nth: &mut usize = in_lane.entry(key.clone()).or_default();
            *nth += 1;
            let turn = (hashed(&key), *nth);
            if matches!(
                item.kind,
                Kind::Card { .. } | Kind::NeedsYou { .. } | Kind::Paused { .. }
            ) {
                standing.insert(key.clone(), Standing::of(item));
            }
            let printed = self.shown.entry(key).or_default();
            if turn.1 > *printed {
                *printed += 1;
                // A card this console printed while it stood is not printed
                // again once it is past; its `-- closed:` line says it ended.
                if !self.printed_standing(item) {
                    self.row(item, turn, &mut out);
                }
            }
        }
        // Only a lane whose journal was READ can say a card stopped standing; a
        // card that closes and stands again is news, so it is forgotten as printed.
        if settled {
            for mut pending in std::mem::take(&mut self.pending) {
                pending.passes -= 1;
                if pending.passes == 0 {
                    for line in pending.lines() {
                        let _ = writeln!(out, "{}", self.style.status(line));
                    }
                } else {
                    self.pending.push(pending);
                }
            }
            for (key, was) in &self.open {
                if !standing.contains_key(key) {
                    let closed = format!("-- closed: {}\n\n", was.closing(lane));
                    out.push_str(&self.style.dim(&closed));
                    self.shown.remove(key);
                }
            }
            self.open = standing;
        }
        out
    }

    /// Whether `item` is the past entry of a decision card this console printed
    /// as standing and has not yet closed: the same seat's, with the same words.
    fn printed_standing(&self, item: &Item) -> bool {
        let Kind::PastCard { seat } = &item.kind else {
            return false;
        };
        self.open.values().any(|was| {
            was.card
                .as_ref()
                .is_some_and(|(stood, body)| stood == seat && *body == item.body)
        })
    }

    /// The "needs you" section of `read`, for a pane of `size` (`None`: a pipe
    /// or a file), as of `now`: what this console has not printed of it yet.
    /// A changed ACTIONABLE set reprints the section; a newly doubted cause
    /// prints one dim notice; recovery, new stamps and proof words print
    /// nothing. A wall-clock gap past [`RESUME_GAP_SECS`] marks a host resume
    /// and gives the watchdog [`GRACE_SECS`] of awake time before its
    /// silence is doubt again — off and unreadable beats are never graced.
    #[must_use]
    pub fn needs(
        &mut self,
        read: &Result<Section, String>,
        size: Option<Size>,
        now: Timestamp,
    ) -> String {
        let width = size.map(|size| size.width);
        let epoch = now.epoch();
        if self
            .needs_last
            .is_some_and(|last| epoch.saturating_sub(last) > RESUME_GAP_SECS)
        {
            self.needs_grace_until = Some(epoch.saturating_add(GRACE_SECS));
        }
        self.needs_last = Some(epoch);
        let section = match read {
            Err(why) => {
                if self.needs_gap.as_deref() == Some(why.as_str()) {
                    return String::new();
                }
                self.needs_gap = Some(why.clone());
                let line = format!("-- needs you: {why}: rows shown earlier stand, none cleared");
                return self.needs_line(&line, width, |palette| palette.dim);
            }
            Ok(section) => section,
        };
        let gap = self.needs_gap.take();
        let grace = self.needs_grace_until.is_some_and(|until| epoch < until);
        let owned;
        let rows: &[Row] = if grace {
            owned = graced(&section.rows);
            &owned
        } else {
            &section.rows
        };
        let key = need_key(rows);
        let doubt = doubt_set(rows);
        let cold = self.needs.is_none() && gap.is_none() && rows.is_empty();
        let same = self.needs.as_deref() == Some(key.as_str());
        let mut gained: Vec<&str> = doubt.difference(&self.needs_doubt).copied().collect();
        if cold || (same && gained.is_empty()) {
            self.needs = Some(key);
            self.needs_doubt = doubt;
            return String::new();
        }
        self.needs = Some(key);
        self.needs_doubt = doubt;
        if same {
            gained.sort_unstable();
            return self.notice(rows, &gained, width);
        }
        let (_, time) = clock_text(self.style.shift(micros_of(now)));
        let as_of = format!("as of {time}");
        if rows.is_empty() {
            let line = format!("-- needs you: nothing standing ({as_of})");
            return self.needs_line(&line, width, |palette| palette.dim);
        }
        let entries = entries(rows, &self.style, now);
        let budget = size.map_or(NEEDS_LINES, |size| (size.height / 3).max(1));
        let lines: usize = entries.iter().map(|entry| entry.lines.len()).sum();
        // The rows under the header go to the unverified causes first, then to
        // the reason rows in rank order, a row short of room keeping its seat
        // line before its detail.
        let mut room = if lines >= budget { budget - 1 } else { lines };
        let mut kept = vec![0; entries.len()];
        for verified in [false, true] {
            for (entry, keep) in entries.iter().zip(&mut kept) {
                if entry.verified == verified {
                    *keep = entry.lines.len().min(room);
                    room -= *keep;
                }
            }
        }
        let hidden: usize = entries
            .iter()
            .zip(&kept)
            .filter(|(_, keep)| **keep == 0)
            .map(|(entry, _)| entry.seats)
            .sum();
        let actionable = rows
            .iter()
            .filter(|row| matches!(row.verdict, Verdict::Reason(_)))
            .count();
        let mut head = format!("-- needs you: {}", seats(actionable));
        if hidden > 0 {
            let _ = write!(head, " · {hidden} more: ae list");
        }
        let _ = write!(head, " · {as_of}");
        let mut out = self.needs_line(&head, width, |palette| palette.dim);
        for (entry, keep) in entries.iter().zip(kept) {
            for line in &entry.lines[..keep] {
                out.push_str(&self.needs_line(line, width, |palette| {
                    if entry.verified {
                        palette.needs_you
                    } else {
                        palette.dim
                    }
                }));
            }
        }
        out
    }

    /// One dim notice for newly doubted `gained` classes: what is doubted
    /// and which seats carry it — never the action section again.
    fn notice(&self, rows: &[Row], gained: &[&str], width: Option<usize>) -> String {
        let names: Vec<&str> = rows
            .iter()
            .filter(|row| doubt_classes(row).any(|class| gained.contains(&class)))
            .map(|row| row.seat.name.as_str())
            .collect();
        let kinds = gained
            .iter()
            .map(|class| cause_words(class))
            .collect::<Vec<_>>()
            .join(", ");
        let line = format!(
            "  stale: {kinds} · {}: {}",
            seats(names.len()),
            names.join(", ")
        );
        self.needs_line(&line, width, |palette| palette.dim)
    }

    /// One section line: neutralised, flattened to one row of `width` cells
    /// when it is known, painted in `hue`, with its newline.
    fn needs_line(
        &self,
        line: &str,
        width: Option<usize>,
        hue: impl Fn(&Palette) -> &'static str,
    ) -> String {
        let text = terminal_text(&clip(line, usize::MAX));
        let text = width.map_or_else(|| text.clone(), |width| clip(&text, width));
        format!("{}\n", self.style.paint(hue, false, &text))
    }

    /// One dim line of the chat's own, with its newline.
    pub(super) fn note(&self, line: &str) -> String {
        self.style.dim(&format!("{}\n", terminal_text(line)))
    }

    /// Forget the printed console-thread rows, whose positions a rewritten journal
    /// (`before` records, `now` now) no longer names; every other memory stays.
    pub fn rebase(&mut self, before: usize, now: usize) -> String {
        self.shown.retain(|key, _| !key.starts_with(CONSOLE_KEY));
        for slot in self.handles.values_mut() {
            slot.stale |= slot.record;
        }
        self.style.dim(&format!(
            "-- journal rewritten ({before} records before, {now} now): the chat thread is shown again as the journal stands\n\n"
        ))
    }

    /// The rows of `item`'s body below its header, one string each, as
    /// [`drawn`]. A decision card is cut as it was written, and each of its
    /// parts is drawn.
    fn body_rows(&self, item: &Item) -> Vec<String> {
        // An acceptance's note rides its header ([`heading`]), and a fleet
        // line is its header.
        if matches!(item.kind, Kind::Accepted { .. } | Kind::Fleet { .. }) {
            return Vec::new();
        }
        if !matches!(item.kind, Kind::Card { .. } | Kind::PastCard { .. }) {
            let body = drawn(&item.kind, &item.body);
            let rows = body.lines().flat_map(|line| {
                self.style
                    .line_rows(&item.kind, line, self.width, self.fold)
            });
            return rows.collect();
        }
        let rows = body_parts(item).into_iter().flat_map(|part| {
            let text = drawn(&item.kind, part.text);
            let part = Part {
                role: part.role,
                text: &text,
            };
            self.style
                .part_rows(&item.kind, part, self.width, self.fold)
        });
        rows.collect()
    }

    /// `item`'s header, drawn at this console's width.
    fn header_of(&self, item: &Item, sent: bool) -> String {
        let (_, time) = clock_text(self.style.shift(item.micros));
        // A fleet line wears the minute alone, as the app's rows do.
        let time = match item.kind {
            Kind::Fleet { .. } => time.chars().take(5).collect(),
            _ => time,
        };
        self.style
            .head_in(&item.kind, &heading(item), &time, self.width, sent)
    }

    fn row(&mut self, item: &Item, turn: (u64, usize), out: &mut String) {
        let (day, _) = clock_text(self.style.shift(item.micros));
        if self.day.as_deref() != Some(day.as_str()) {
            out.push_str(&self.style.day(&day));
            self.day = Some(day);
        }
        let pending = match &item.kind {
            Kind::Asked { id, .. } | Kind::NotDelivered { id, .. } => {
                let at = self.pending.iter().position(|pending| pending.id == *id);
                at.map(|at| self.pending.remove(at))
            }
            _ => None,
        };
        let outcome = pending.as_ref().map(|p| (p.sent, p.line.clone()));
        let sent = outcome.as_ref().is_some_and(|(sent, _)| *sent);
        out.push_str(&self.header_of(item, sent));
        let rows = self.body_rows(item);
        let more = format!(
            "{} (/more {})",
            fold::line(rows.len().saturating_sub(fold::SHOWN)),
            self.handle + 1
        );
        let marker = self.marker_rows(&item.kind, &more);
        let (rows, hidden) = fold::folded(rows, !self.fold, marker);
        out.extend(rows);
        if hidden > 0 {
            self.handle += 1;
            let record = item.in_thread();
            let slot = Slot {
                turn,
                record,
                stale: false,
                outcome,
            };
            self.handles.insert(self.handle, slot);
            out.push_str(&self.style.under_in(&item.kind, &more, self.width));
        }
        if let Some(pending) = pending.filter(|pending| !pending.line.is_empty()) {
            out.push_str(&self.style.under_in(&item.kind, &pending.line, self.width));
        }
        out.push('\n');
    }

    /// The physical rows the fold line `line` of a `kind` turn takes in this
    /// console's pane: a dressed console wraps it itself, a plain one leaves it
    /// to the terminal.
    fn marker_rows(&self, kind: &Kind, line: &str) -> usize {
        if self.dressed() {
            return self
                .style
                .under_in(kind, line, self.width)
                .matches('\n')
                .count();
        }
        (2 + cells(line)).div_ceil(self.width.unwrap_or(usize::MAX).max(1))
    }

    /// Folded turn `handle` whole, as the lane `lane` holds it now: its header
    /// and every row. It prints nothing by itself and remembers nothing.
    ///
    /// # Errors
    ///
    /// The refusal line, by name: no such fold, a turn named by a journal
    /// position the journal has since rewritten, or one no longer in `lane`.
    pub fn more(&self, handle: &str, lane: &Lane) -> Result<String, String> {
        let refused = |why: &str| format!("refused: /more {handle}: {why}");
        let slot = handle
            .parse::<u32>()
            .ok()
            .and_then(|n| self.handles.get(&n));
        let slot = slot.ok_or_else(|| refused("this chat folded no such turn"))?;
        if slot.stale {
            return Err(refused("the journal was rewritten since that fold"));
        }
        let mut seen: BTreeMap<u64, usize> = BTreeMap::new();
        let item = lane.items.iter().find(|item| {
            let hash = hashed(&turn_key(item));
            let nth = seen.entry(hash).or_default();
            *nth += 1;
            (hash, *nth) == slot.turn
        });
        let item = item.ok_or_else(|| refused("that turn is no longer in this chat's read"))?;
        let (sent, warn) = slot.outcome.clone().unwrap_or_default();
        let mut out = self.header_of(item, sent);
        out.extend(self.body_rows(item));
        if !warn.is_empty() {
            out.push_str(&self.style.under_in(&item.kind, &warn, self.width));
        }
        out.push('\n');
        Ok(out)
    }
}

/// The most lines the section takes where no pane height bounds it.
const NEEDS_LINES: usize = 12;

/// A wall-clock gap past this between section reads marks a host resume:
/// twelve missed polls, so the chat itself did not run either.
const RESUME_GAP_SECS: i64 = 60;

/// Awake time a resumed host gives the watchdog before its silence is doubt
/// again: three default verdict intervals, the staleness bound itself.
const GRACE_SECS: i64 = super::needs::STALE_SECS;

/// Rows with a resumed host's expected silence lifted: `WatchdogStale` rows
/// drop and stale flags lift. Off, unreadable and every other cause stands.
fn graced(rows: &[Row]) -> Vec<Row> {
    rows.iter()
        .filter_map(|row| match row.verdict {
            Verdict::Unknown(Cause::WatchdogStale { .. }) => None,
            Verdict::Unknown(_) => Some(row.clone()),
            Verdict::Reason(_) => Some(Row {
                stale: row
                    .stale
                    .filter(|stale| !matches!(stale, Cause::WatchdogStale { .. })),
                ..row.clone()
            }),
        })
        .collect()
}

/// The actionable set: one reason row's seat, verdict and source, sorted so
/// age order never replays. Stamps, words, record positions and doubt excluded.
fn need_key(rows: &[Row]) -> String {
    let mut parts: Vec<String> = rows
        .iter()
        .filter_map(|row| match row.verdict {
            Verdict::Reason(reason) => Some(format!(
                "{}\0{}\0{}\0{}",
                row.seat.slot,
                row.seat.name,
                reason as u8,
                source_token(&row.source)
            )),
            Verdict::Unknown(_) => None,
        })
        .collect();
    parts.sort_unstable();
    parts.join("\n")
}

/// A reason row's source, by kind and alert action.
fn source_token(source: &Source) -> String {
    match source {
        Source::Alert { action } => format!("alert:{action}"),
        Source::Declaration => "declared".to_owned(),
        Source::NoPane => "no-pane".to_owned(),
        Source::Unattributed => "unattributed".to_owned(),
        Source::Unverified => "unverified".to_owned(),
    }
}

/// Every doubt class `rows` carries, stale flags and unknown causes alike.
fn doubt_set(rows: &[Row]) -> BTreeSet<&'static str> {
    rows.iter().flat_map(doubt_classes).collect()
}

/// The doubt classes one row carries: none, its stale flag's, its cause's.
fn doubt_classes(row: &Row) -> impl Iterator<Item = &'static str> {
    match row.verdict {
        Verdict::Reason(_) => row.stale.map(cause_class),
        Verdict::Unknown(cause) => Some(cause_class(cause)),
    }
    .into_iter()
}

/// One cause's class: the variant, never its stamps or payload counts.
fn cause_class(cause: Cause) -> &'static str {
    match cause {
        Cause::WatchdogOff => "watchdog-off",
        Cause::WatchdogUnreadable => "watchdog-unreadable",
        Cause::WatchdogStale { .. } => "watchdog-stale",
        Cause::RuntimeUnread => "runtime-unread",
        Cause::PaneUnproven => "pane-unproven",
        Cause::JournalPartial { .. } => "journal-partial",
    }
}

/// One doubt class in words, without stamps or counts.
fn cause_words(class: &str) -> &'static str {
    match class {
        "watchdog-off" => "watchdog off",
        "watchdog-unreadable" => "watchdog beat unreadable",
        "watchdog-stale" => "watchdog silent",
        "runtime-unread" => "tmux did not list the panes",
        "pane-unproven" => "pane unproven",
        _ => "journal partial",
    }
}

/// One entry of the section: a seat's row, its record's words on a line of
/// their own, or one cause's unverified seats.
struct Entry {
    lines: Vec<String>,
    /// How many seats the line stands for.
    seats: usize,
    /// A reason row, rather than a gap no verdict could be read for.
    verified: bool,
}

/// The section's lines, rows first in the fold's order, then ONE line per
/// cause no verdict could be trusted for, in the order the causes first appear.
fn entries(rows: &[Row], style: &Style, now: Timestamp) -> Vec<Entry> {
    let mut lines = Vec::new();
    let mut gaps: Vec<(Cause, Vec<&str>)> = Vec::new();
    for row in rows {
        match row.verdict {
            Verdict::Reason(reason) => lines.push(Entry {
                lines: reason_lines(row, reason, style, now),
                seats: 1,
                verified: true,
            }),
            Verdict::Unknown(cause) => match gaps.iter_mut().find(|(seen, _)| *seen == cause) {
                Some((_, names)) => names.push(&row.seat.name),
                None => gaps.push((cause, vec![&row.seat.name])),
            },
        }
    }
    for (cause, names) in gaps {
        lines.push(Entry {
            lines: vec![format!(
                "  unverified: {} · {}: {}",
                cause_text(cause, style),
                seats(names.len()),
                names.join(", ")
            )],
            seats: names.len(),
            verified: false,
        });
    }
    lines
}

/// A seat's reason row: who, what, how to open it, from which evidence since
/// when and how fresh that evidence is — the order a narrow pane cuts it in —
/// then the record's own words on their own line.
fn reason_lines(
    row: &Row,
    reason: crate::attention::Reason,
    style: &Style,
    now: Timestamp,
) -> Vec<String> {
    let mut text = format!("  {}", row.seat.name);
    if row.lead_pair {
        text.push_str(" (lead pair)");
    }
    let _ = write!(text, " · {reason} · /open {} · ", row.seat.name);
    match &row.source {
        Source::Alert { action } => text.push_str(&action.replace('-', " ")),
        Source::Declaration => text.push_str("declared"),
        Source::NoPane => {
            let _ = write!(text, "no pane carries {}", row.seat.slot);
        }
        Source::Unattributed | Source::Unverified => text.push_str("source unattributed"),
    }
    if let Some(since) = row.since_micros {
        let (_, time) = clock_text(style.shift(since));
        let age = crate::brief::age(Some(now.epoch() - since.div_euclid(1_000_000)));
        let _ = write!(text, " since {time} ({age})");
    }
    if let Some(stale) = row.stale {
        let _ = write!(text, " · stale: {}", cause_text(stale, style));
    }
    let mut lines = vec![text];
    if !row.detail.is_empty() {
        lines.push(format!("    {}", row.detail));
    }
    lines
}

/// Why a verdict cannot be trusted, in words.
fn cause_text(cause: Cause, style: &Style) -> String {
    match cause {
        Cause::WatchdogOff => "watchdog off".to_owned(),
        Cause::WatchdogUnreadable => "watchdog beat unreadable".to_owned(),
        Cause::WatchdogStale { last_micros } => {
            let (_, time) = clock_text(style.shift(last_micros));
            format!("watchdog silent since {time}")
        }
        Cause::RuntimeUnread => "tmux did not list the panes".to_owned(),
        Cause::PaneUnproven => "pane unproven".to_owned(),
        Cause::JournalPartial { skipped } => format!("journal partial, {skipped} lines unread"),
    }
}

/// `n seats`, singular for one.
fn seats(n: usize) -> String {
    if n == 1 {
        "1 seat".to_owned()
    } else {
        format!("{n} seats")
    }
}

/// `now` on the lane's clock.
fn micros_of(now: Timestamp) -> i64 {
    now.epoch().saturating_mul(1_000_000)
}

#[cfg(test)]
mod tests {
    use super::{Printed, Style, Zone, cells, header, tag};
    use crate::attention::Reason;
    use crate::console::input::Size;
    use crate::console::lane::{Item, Kind, Lane, Seat, Via};
    use crate::console::needs::{Cause, Row, SeatRef, Section, Source, Verdict};
    use crate::theme::{Look, Palette};
    use crate::time::Timestamp;

    const T: i64 = 1_790_748_060_000_000;
    const UNDER_TEXT_BAR: [&str; 6] = [
        "darcula working",
        "darcula stale",
        "darcula dim",
        "darcula done",
        "a dim",
        "b dim",
    ];

    fn item(kind: Kind, micros: i64, body: &str) -> Item {
        Item {
            micros,
            kind,
            body: body.to_owned(),
            record: None,
        }
    }

    fn said(who: &str) -> Kind {
        Kind::Said {
            who: who.to_owned(),
        }
    }

    fn card(seat: &str) -> Kind {
        Kind::Card {
            seat: seat.to_owned(),
        }
    }

    fn lane(items: Vec<Item>, coverage: &[&str]) -> Lane {
        Lane {
            items,
            coverage: coverage.iter().map(|gap| (*gap).to_owned()).collect(),
        }
    }

    #[test]
    fn a_fleet_line_is_one_plain_line_of_the_minute_and_its_words_printed_once() {
        let fleet = |id: &str, words: &str, micros: i64| {
            item(
                Kind::Fleet {
                    id: id.to_owned(),
                    words: words.to_owned(),
                },
                micros,
                "",
            )
        };
        let lane = lane(
            vec![
                fleet("a", "alpha stopped by owner — pause", T),
                fleet("b", "beta created by orchestrator", T + 60_000_000),
            ],
            &[],
        );
        let mut printed = Printed::default();
        let shown = printed.step(&lane, 0, true);
        let lines: Vec<&str> = shown.lines().filter(|line| line.contains(" by ")).collect();
        assert_eq!(
            lines,
            [
                "06:01 alpha stopped by owner — pause",
                "06:02 beta created by orchestrator"
            ]
        );
        assert!(!shown.contains("##"), "{shown}");
        // The same lane again prints nothing new; a fresh row prints alone.
        assert_eq!(printed.step(&lane, 0, true), "");
        let more = {
            let mut items = lane.items.clone();
            items.push(fleet("c", "gamma ended by owner", T + 120_000_000));
            Lane {
                items,
                coverage: Vec::new(),
            }
        };
        let next = printed.step(&more, 0, true);
        assert!(next.contains("06:03 gamma ended by owner"), "{next}");
        assert!(!next.contains("alpha") && !next.contains("beta"), "{next}");
    }

    // A fleet line is named by its journal `ref` alone: the same ref is the
    // same line whatever its time or words say, and equal words are two lines.
    #[test]
    fn a_fleet_line_is_one_occurrence_named_by_its_ref_alone() {
        let fleet = |id: &str, words: &str, micros: i64| {
            item(
                Kind::Fleet {
                    id: id.to_owned(),
                    words: words.to_owned(),
                },
                micros,
                "",
            )
        };
        let mut printed = Printed::default();
        let first = lane(vec![fleet("a", "alpha stopped by owner", T)], &[]);
        assert!(
            printed
                .step(&first, 0, true)
                .contains("alpha stopped by owner")
        );
        // The same ref, read again with another stamp: nothing new.
        let again = lane(
            vec![fleet("a", "alpha stopped by owner", T + 5_000_000)],
            &[],
        );
        assert_eq!(printed.step(&again, 0, true), "");
        // Equal words under a new ref are a new line.
        let twin = lane(
            vec![
                fleet("a", "alpha stopped by owner", T),
                fleet("b", "alpha stopped by owner", T),
            ],
            &[],
        );
        let shown = printed.step(&twin, 0, true);
        assert_eq!(
            shown.matches("alpha stopped by owner").count(),
            1,
            "{shown}"
        );
    }

    #[test]
    fn decision_cards_render_context_options_and_details_on_their_own_lines() {
        let reason = "Next release step: dev is live and verified. 1 merge A now, then B - recommended | 2 merge A only, B later | 3 owner merges. Details memo rel.";
        let want = [
            "  Next release step:",
            "  dev is live and verified.",
            "  ",
            "  1 merge A now, then B - recommended",
            "  2 merge A only, B later",
            "  3 owner merges.",
            "  ",
            "  Details memo rel.",
        ];
        for (body, expected) in [
            (reason, want.to_vec()),
            (
                "Waiting on colead for the S2 freeze report",
                vec!["  Waiting on colead for the S2 freeze report"],
            ),
            (
                "Release v1: approve the tag",
                vec!["  Release v1: approve the tag"],
            ),
        ] {
            let lane = lane(vec![item(card("lead"), T, body)], &[]);
            let shown = Printed::default().step(&lane, 0, true);
            assert_eq!(
                shown
                    .lines()
                    .filter(|line| line.starts_with("  "))
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(lane.items[0].body, body);
        }
        let ordinary = lane(vec![item(said("lead"), T, reason)], &[]);
        assert!(
            Printed::default()
                .step(&ordinary, 0, true)
                .contains(&format!("  {reason}\n"))
        );
        for (one, two) in [
            ("1 ", "2 "),
            ("1.", "2."),
            ("1)", "2)"),
            ("a ", "b "),
            ("a.", "b."),
            ("a)", "b)"),
        ] {
            let body = format!("Context. {one}keep: fast | {two}wait. details: memo rel.");
            let lane = lane(vec![item(card("lead"), T, &body)], &[]);
            let shown = Printed::default().step(&lane, 0, true);
            let want = [
                "  Context.".to_owned(),
                "  ".to_owned(),
                format!("  {one}keep: fast"),
                format!("  {two}wait."),
                "  ".to_owned(),
                "  details: memo rel.".to_owned(),
            ];
            assert_eq!(
                shown
                    .lines()
                    .filter(|line| line.starts_with("  "))
                    .collect::<Vec<_>>(),
                want
            );
        }
    }

    #[test]
    fn dressed_decision_cards_wrap_each_option_and_neutralise_its_controls() {
        let lane = lane(
            vec![item(
                card("lead"),
                T,
                "Pick: vertical panes stay readable\x1b[2J | horizontal context stays visible",
            )],
            &[],
        );
        let mut printed = Printed::styled(dressed("on", ""));
        printed.set_width(Some(25));
        let shown = unstyled(&printed.step(&lane, 0, true));
        assert_eq!(
            shown
                .lines()
                .skip_while(|line| !line.starts_with("▌  Pick:"))
                .filter_map(|line| line.strip_prefix("▌  "))
                .collect::<Vec<_>>(),
            [
                "Pick:",
                "",
                "• vertical panes stay",
                "  readable\u{fffd}[2J",
                "• horizontal context",
                "  stays visible",
            ]
        );
    }

    // cardread spec r2: a DECISION card body, rendered plain in chat. The
    // helper pins the standing promises beside the layout itself — the card
    // header unchanged, no SGR on a plain style, and the stored reason
    // itself never rewritten (only its rendering is laid out).
    fn cardread_plain(body: &str) -> Vec<String> {
        let lane = lane(vec![item(card("lead"), T, body)], &[]);
        let shown = Printed::default().step(&lane, 0, true);
        assert!(
            shown.contains("DECISION lead · waiting-user"),
            "header stands: {shown:?}"
        );
        assert!(!shown.contains('\x1b'), "plain carries no SGR: {shown:?}");
        assert_eq!(lane.items[0].body, body, "the stored reason stays raw");
        shown
            .lines()
            .filter(|line| line.starts_with("  "))
            .map(str::to_owned)
            .collect()
    }

    // cardread spec r2, invariant 1: the words a rendered card carries. A
    // leading bullet token is layout, not a word, and the standalone "|"
    // option separator is consumed as layout too.
    fn cardread_words(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .flat_map(|line| {
                let line = line.trim_start();
                let line = line
                    .strip_prefix("- ")
                    .or_else(|| line.strip_prefix("• "))
                    .unwrap_or(line);
                line.split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .filter(|word| word != "|")
            .collect()
    }

    fn cardread_reason_words(body: &str) -> Vec<String> {
        crate::board::terminal_text(body)
            .split_whitespace()
            .filter(|word| *word != "|")
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn cardread_brief_examples_render_readably_plain() {
        let cases: &[(&str, &[&str])] = &[
            (
                "Charlie decides: may lead release X (fix, review PASS, tests green) and roll Y only? Yes lets the retest show why it fails | no leaves Y broken with unknown cause. Recommend yes. Asked via say; AGENTS.md:49 needs his go. Memo p2.",
                &[
                    "  Charlie decides:",
                    "  may lead release X (fix, review PASS, tests green) and roll Y only?",
                    "  ",
                    "  - Yes lets the retest show why it fails",
                    "  - no leaves Y broken with unknown cause.",
                    "  ",
                    "  Recommend yes.",
                    "  Asked via say; AGENTS.md:49 needs his go.",
                    "  ",
                    "  Memo p2.",
                ],
            ),
            (
                "Asked Charlie to dismiss a modal in pane P; request queued. Last peek at 06:10 confirms modal; prior send ABANDONED after 30s. Clearing it permits retry. Evidence: .local/x/REPORT.md and memo parking.",
                &[
                    "  Asked Charlie to dismiss a modal in pane P; request queued.",
                    "  Last peek at 06:10 confirms modal; prior send ABANDONED after 30s.",
                    "  Clearing it permits retry.",
                    "  ",
                    "  Evidence: .local/x/REPORT.md and memo parking.",
                ],
            ),
            (
                "Which layout: vertical keeps panes readable | horizontal shows more context (recommend vertical because readability wins; details: .local/layout.md)",
                &[
                    "  Which layout:",
                    "  ",
                    "  - vertical keeps panes readable",
                    "  - horizontal shows more context",
                    "  ",
                    "  (recommend vertical because readability wins; details: .local/layout.md)",
                ],
            ),
            (
                "Which layout should we use? Vertical keeps panes readable; horizontal shows more context. Recommend vertical because readability matters; details: .local/layout.md",
                &[
                    "  Which layout should we use?",
                    "  Vertical keeps panes readable; horizontal shows more context.",
                    "  Recommend vertical because readability matters; details: .local/layout.md",
                ],
            ),
            (
                "Pick a slot: morning slot frees the day | evening slot risks a clash. details: .local/slots.md",
                &[
                    "  Pick a slot:",
                    "  ",
                    "  - morning slot frees the day",
                    "  - evening slot risks a clash.",
                    "  ",
                    "  details: .local/slots.md",
                ],
            ),
        ];
        for (body, want) in cases {
            let got = cardread_plain(body);
            assert_eq!(
                got.iter().map(String::as_str).collect::<Vec<_>>(),
                *want,
                "{body:?}"
            );
        }
    }

    #[test]
    fn cardread_shaped_variants_keep_labels_colons_and_parens() {
        let cases: &[(&str, &[&str])] = &[
            (
                "Context. 1 keep: fast | 2 wait. details: memo rel.",
                &[
                    "  Context.",
                    "  ",
                    "  1 keep: fast",
                    "  2 wait.",
                    "  ",
                    "  details: memo rel.",
                ],
            ),
            (
                "Pick: keep: fast | wait: slow",
                &["  Pick:", "  ", "  - keep: fast", "  - wait: slow"],
            ),
            (
                "Ready to ship? merge now | hold the release",
                &[
                    "  Ready to ship?",
                    "  ",
                    "  - merge now",
                    "  - hold the release",
                ],
            ),
            (
                "A | B (recommend A). Details memo x.",
                &[
                    "  - A",
                    "  - B",
                    "  ",
                    "  (recommend A).",
                    "  ",
                    "  Details memo x.",
                ],
            ),
            (
                "Choose: alpha path ships | beta path waits (recommend alpha. It ships today)",
                &[
                    "  Choose:",
                    "  ",
                    "  - alpha path ships",
                    "  - beta path waits",
                    "  ",
                    "  (recommend alpha. It ships today)",
                ],
            ),
        ];
        for (body, want) in cases {
            let got = cardread_plain(body);
            assert_eq!(
                got.iter().map(String::as_str).collect::<Vec<_>>(),
                *want,
                "{body:?}"
            );
        }
    }

    #[test]
    fn cardread_unshaped_sentences_split_with_guards() {
        let cases: &[(&str, &[&str])] = &[
            (
                "Ship 2026.10.6 today, e.g. after lunch. The note src/l5_ui/app.rs:12 explains why. Wait... then roll it. Done?",
                &[
                    "  Ship 2026.10.6 today, e.g. after lunch.",
                    "  The note src/l5_ui/app.rs:12 explains why.",
                    "  Wait... then roll it.",
                    "  Done?",
                ],
            ),
            (
                "the modal is still up. clearing it permits the retry. say the word and it goes.",
                &[
                    "  the modal is still up.",
                    "  clearing it permits the retry.",
                    "  say the word and it goes.",
                ],
            ),
            (
                "Waiting on colead for the S2 freeze report",
                &["  Waiting on colead for the S2 freeze report"],
            ),
            (
                "Release v1: approve the tag",
                &["  Release v1: approve the tag"],
            ),
            ("a\n\tb\n  fn c() {}", &["  a", "  \tb", "    fn c() {}"]),
        ];
        for (body, want) in cases {
            let got = cardread_plain(body);
            assert_eq!(
                got.iter().map(String::as_str).collect::<Vec<_>>(),
                *want,
                "{body:?}"
            );
        }
    }

    #[test]
    fn cardread_wordless_parts_drop_and_empty_bodies_stay_empty() {
        let cases: &[(&str, &[&str])] = &[
            ("", &[]),
            ("A | B", &["  - A", "  - B"]),
            ("A | ", &["  - A"]),
            (" | B", &["  - B"]),
            ("A | | B", &["  - A", "  - B"]),
        ];
        for (body, want) in cases {
            let got = cardread_plain(body);
            assert_eq!(
                got.iter().map(String::as_str).collect::<Vec<_>>(),
                *want,
                "{body:?}"
            );
        }
    }

    /// docs/web.md "Formatting": a decision card is cut as the seat wrote it,
    /// and each line is drawn without its Markdown marks, an option's own label
    /// kept.
    #[test]
    fn a_marked_card_is_cut_as_written_and_drawn_without_its_marks() {
        assert_eq!(
            cardread_plain("**Which?** 1. ship | 2. wait"),
            ["  Which? 1.", "  ", "  - ship", "  2. wait"]
        );
        assert_eq!(
            cardread_plain("Pick one: 1) *now* | 2) `later`"),
            ["  Pick one:", "  ", "  1) now", "  2) later"]
        );
    }

    #[test]
    fn cardread_words_survive_every_shape() {
        let bodies: Vec<String> = [
            "",
            " ",
            "|",
            " | ",
            "A |",
            "| B",
            "A || B",
            "A | | B",
            "Charlie decides: may lead release X (fix, review PASS, tests green) and roll Y only? Yes lets the retest show why it fails | no leaves Y broken with unknown cause. Recommend yes. Asked via say; AGENTS.md:49 needs his go. Memo p2.",
            "Asked Charlie to dismiss a modal in pane P; request queued. Last peek at 06:10 confirms modal; prior send ABANDONED after 30s. Clearing it permits retry. Evidence: .local/x/REPORT.md and memo parking.",
            "Héllo wörld. Nächste Frage? Ja bitte | Nein danke.",
            "Use e.g. Vertical. Ship i.e. now? yes go | no wait",
            "No. 5 wins the slot. Ship it today. memo slots",
            "(recommend A. B forever",
            "Pick\tone: fast lane | slow lane",
            "A\x1b[2J bold claim. B safe path | C other path (recommend B)",
            "Ship 2026.10.6 today, e.g. after lunch. The note src/l5_ui/app.rs:12 explains why. Wait... then roll it. Done?",
            "details: .local/only.md",
            "src/l3_services/render.rs:322.",
            "Recommend A.",
        ]
        .iter()
        .map(|body| (*body).to_owned())
        .chain([format!(
            "{}| {}",
            "word ".repeat(50),
            "other ".repeat(50)
        )])
        .collect();
        for body in &bodies {
            let got = cardread_plain(body);
            assert_eq!(
                cardread_words(&got),
                cardread_reason_words(body),
                "{body:?}"
            );
            if !cardread_reason_words(body).is_empty() {
                assert_ne!(got.first().map(String::as_str), Some("  "), "{body:?}");
                assert_ne!(got.last().map(String::as_str), Some("  "), "{body:?}");
                assert!(
                    !got.windows(2).any(|pair| pair == ["  ", "  "]),
                    "no doubled gap: {body:?} -> {got:?}"
                );
            }
        }
    }

    #[test]
    fn cardread_non_cards_and_needs_you_stay_raw() {
        let body = "Asked Charlie to dismiss a modal in pane P; request queued. Last peek at 06:10 confirms modal; prior send ABANDONED after 30s. Clearing it permits retry. Evidence: .local/x/REPORT.md and memo parking.";
        for (kind, tag) in [
            (said("lead"), "said lead"),
            (
                Kind::NeedsYou {
                    seat: "lead".to_owned(),
                },
                "NEEDS YOU lead · needs you in its pane",
            ),
        ] {
            let lane = lane(vec![item(kind, T, body)], &[]);
            let shown = Printed::default().step(&lane, 0, true);
            assert!(shown.contains(tag), "{shown}");
            assert!(
                shown.contains(&format!("  {body}\n")),
                "raw, one line: {shown}"
            );
        }
    }

    #[test]
    fn cardread_dressed_bullets_wrap_and_evidence_dims() {
        let det = "Pick a slot: morning slot frees the day | evening slot risks a clash. details: .local/slots.md";
        let mut printed = Printed::styled(dressed("on", ""));
        printed.set_width(Some(400));
        let got = printed.step(&lane(vec![item(card("lead"), T, det)], &[]), 0, true);
        let plain = unstyled(&got);
        assert_eq!(
            plain
                .lines()
                .skip_while(|line| !line.starts_with("▌  Pick a slot:"))
                .filter_map(|line| line.strip_prefix("▌  "))
                .collect::<Vec<_>>(),
            [
                "Pick a slot:",
                "",
                "• morning slot frees the day",
                "• evening slot risks a clash.",
                "",
                "details: .local/slots.md",
            ]
        );
        let dim = sgr(Palette::DARCULA.dim);
        assert!(
            got.contains(&format!("{dim}details: .local/slots.md\x1b[0m")),
            "evidence dims: {got:?}"
        );
        let sg = "Which layout: vertical keeps panes readable | horizontal shows more context (recommend vertical because readability wins; details: .local/layout.md)";
        let mut printed = Printed::styled(dressed("on", ""));
        printed.set_width(Some(400));
        let got = printed.step(&lane(vec![item(card("lead"), T, sg)], &[]), 0, true);
        assert!(
            !got.contains(&format!("{dim}(recommend")),
            "a recommend line never dims as evidence: {got:?}"
        );
        assert!(unstyled(&got).contains("(recommend vertical because readability wins"));
        let mut printed = Printed::styled(dressed("off", ""));
        printed.set_width(Some(400));
        let got = printed.step(&lane(vec![item(card("lead"), T, det)], &[]), 0, true);
        assert_eq!(
            unstyled(&got)
                .lines()
                .skip_while(|line| !line.starts_with("|  Pick a slot:"))
                .filter_map(|line| line.strip_prefix("|  "))
                .collect::<Vec<_>>(),
            [
                "Pick a slot:",
                "",
                "- morning slot frees the day",
                "- evening slot risks a clash.",
                "",
                "details: .local/slots.md",
            ]
        );
        let mut printed = Printed::styled(dressed("on", ""));
        printed.set_width(Some(25));
        let narrow = "Pick: vertical panes stay readable\x1b[2J | horizontal context stays visible";
        let got = printed.step(&lane(vec![item(card("lead"), T, narrow)], &[]), 0, true);
        assert_eq!(
            unstyled(&got)
                .lines()
                .skip_while(|line| !line.starts_with("▌  Pick:"))
                .filter_map(|line| line.strip_prefix("▌  "))
                .collect::<Vec<_>>(),
            [
                "Pick:",
                "",
                "• vertical panes stay",
                "  readable\u{fffd}[2J",
                "• horizontal context",
                "  stays visible",
            ]
        );
        let mut printed = Printed::styled(dressed("on", ""));
        printed.set_width(Some(40));
        let ex1 = "Charlie decides: may lead release X (fix, review PASS, tests green) and roll Y only? Yes lets the retest show why it fails | no leaves Y broken with unknown cause. Recommend yes. Asked via say; AGENTS.md:49 needs his go. Memo p2.";
        let got = printed.step(&lane(vec![item(card("lead"), T, ex1)], &[]), 0, true);
        let plain = unstyled(&got);
        assert!(plain.contains("Recommend yes."), "{plain}");
        assert!(plain.contains("Memo p2."), "the last line shows: {plain}");
        assert!(!plain.contains("more lines"), "whole, unfolded: {plain}");
    }

    // cardread spec r3: a logical option line continues under its words even
    // on a plain pipe, where there is no width-driven wrapping pass.
    #[test]
    fn cardread_plain_multiline_option_continues_under_its_words() {
        let body = "Pick: alpha\ncontinued | beta";
        let shown = Printed::default().step(&lane(vec![item(card("lead"), T, body)], &[]), 0, true);
        assert_eq!(
            shown.lines().skip(2).collect::<Vec<_>>(),
            [
                "  Pick:",
                "  ",
                "  - alpha",
                "    continued",
                "  - beta",
                ""
            ],
            "every logical option line has the body margin and hanging indent"
        );
    }

    #[test]
    fn every_kind_wears_its_tag_and_a_body_keeps_its_tabs_and_indentation() {
        let kinds = [
            (
                Kind::Pane {
                    seat: "lead".to_owned(),
                    generation: 1,
                },
                "lead pane (transcript) · prior 1",
            ),
            (
                Kind::Assistant {
                    seat: "colead".to_owned(),
                    generation: 0,
                },
                "colead assistant (transcript)",
            ),
            (
                Kind::Inbound {
                    from: "telegram:42".to_owned(),
                    to: "lead".to_owned(),
                },
                "telegram:42 → lead",
            ),
            (
                Kind::Reply {
                    from: "lead".to_owned(),
                    to: "telegram:42".to_owned(),
                },
                "lead → telegram:42 · preview (600-char summary)",
            ),
            (said("ae"), "said ae"),
            (card("lead"), "DECISION lead · waiting-user"),
            (
                Kind::NeedsYou {
                    seat: "colead".to_owned(),
                },
                "NEEDS YOU colead · needs you in its pane",
            ),
        ];
        for (kind, tag) in kinds {
            let mut printed = Printed::default();
            let got = printed.step(
                &lane(vec![item(kind, T, "a\n\tb\n  fn c() {}")], &[]),
                0,
                true,
            );
            assert_eq!(
                got,
                format!("# 2026-09-30 UTC\n## 06:01:00 {tag}\n  a\n  \tb\n    fn c() {{}}\n\n")
            );
        }
    }

    #[test]
    fn a_hostile_byte_in_any_field_is_inert_and_only_whitespace_survives() {
        let hostile = "x\u{1b}]52;c;AAAA\u{7}y\rz\u{9b}w";
        let kind = Kind::Inbound {
            from: format!("telegram:{hostile}"),
            to: format!("lead{hostile}"),
        };
        let gap = format!("aedev:lead — {hostile}");
        let mut printed = Printed::default();
        let got = printed.step(
            &lane(vec![item(kind, T, hostile)], &[gap.as_str()]),
            1,
            true,
        );
        assert!(
            !got.chars().any(|ch| ch.is_control() && ch != '\n'),
            "{got:?}"
        );
        assert!(
            got.contains("x\u{fffd}]52;c;AAAA\u{fffd}y\u{fffd}z\u{fffd}w"),
            "{got}"
        );
        let head = header(
            &format!("s{hostile}"),
            &[Seat {
                slot: "main".to_owned(),
                name: format!("l{hostile}"),
                profile: None,
            }],
        );
        assert!(!head.trim_end().chars().any(char::is_control), "{head:?}");
    }

    #[test]
    fn a_follow_tick_prints_only_what_is_new_and_equal_records_are_two_rows() {
        let mut printed = Printed::default();
        let one = lane(
            vec![item(said("lead"), T, "same")],
            &["say — 1 line from other seats not shown"],
        );
        assert!(
            printed
                .step(&one, 0, true)
                .contains("## 06:01:00 said lead")
        );
        assert_eq!(
            printed.step(&one, 0, true),
            "",
            "nothing new, nothing printed"
        );
        let two = lane(
            vec![
                item(said("lead"), T, "same"),
                item(said("lead"), T, "same"),
                item(said("lead"), T + 5_000_000, "later"),
            ],
            &["say — 1 line from other seats not shown"],
        );
        let got = printed.step(&two, 0, true);
        assert_eq!(got.matches("said lead").count(), 2, "{got}");
        assert!(got.contains("06:01:05 said lead\n  later"), "{got}");
        assert!(!got.contains("coverage"), "a named gap prints once: {got}");
    }

    #[test]
    fn the_boards_own_gaps_print_on_every_tick_and_a_lane_gap_only_once() {
        let mut printed = Printed::default();
        let both = lane(vec![], &["board gap", "lane gap"]);
        assert_eq!(
            printed.step(&both, 1, true),
            "coverage incomplete: board gap\ncoverage incomplete: lane gap\n"
        );
        assert_eq!(
            printed.step(&both, 1, true),
            "coverage incomplete: board gap\n",
            "only the board's own gap comes back"
        );
    }

    #[test]
    fn a_card_that_stops_standing_is_closed_out_loud_and_a_newer_one_prints() {
        let mut printed = Printed::default();
        let asks = lane(vec![item(card("lead"), T, "ship v2?")], &[]);
        assert!(printed.step(&asks, 0, true).contains("DECISION lead"));
        assert_eq!(printed.step(&asks, 0, true), "");
        let answered = lane(vec![], &[]);
        assert_eq!(
            printed.step(&answered, 0, true),
            "-- closed: DECISION lead · waiting-user is no longer standing\n\n"
        );
        assert_eq!(printed.step(&answered, 0, true), "", "closed once");
        let again = lane(vec![item(card("lead"), T + 60_000_000, "and now?")], &[]);
        assert!(
            printed
                .step(&again, 0, true)
                .contains("## 06:02:00 DECISION lead")
        );
    }

    #[test]
    fn an_unread_journal_closes_nothing_and_a_standing_item_that_closed_and_returns_prints_again() {
        let needs = Kind::NeedsYou {
            seat: "lead".to_owned(),
        };
        for (kind, tag) in [(card("lead"), "DECISION lead"), (needs, "NEEDS YOU lead")] {
            let (mut printed, empty) = (Printed::default(), lane(vec![], &[]));
            let asks = lane(vec![item(kind, T, "ship it?")], &[]);
            assert!(printed.step(&asks, 0, true).contains(tag));
            assert_eq!(printed.step(&empty, 0, false), "", "unread proves nothing");
            assert_eq!(
                printed.step(&asks, 0, true),
                "",
                "still standing, still printed"
            );
            assert!(printed.step(&empty, 0, true).contains("-- closed"));
            assert!(printed.step(&asks, 0, true).contains(tag), "back, so news");
        }
    }

    #[test]
    fn held_outcomes_age_only_on_readable_passes_and_flush_in_submission_order() {
        let mut printed = Printed::default();
        let empty = lane(vec![], &[]);
        printed.outcome("z", "sent z".to_owned());
        printed.outcome("a", "uncertain a".to_owned());
        for _ in 0..5 {
            assert_eq!(printed.step(&empty, 0, false), "");
        }
        assert_eq!(
            printed.step(&empty, 0, true),
            "",
            "first readable pass holds"
        );
        assert_eq!(printed.step(&empty, 0, false), "", "gap does not age");
        assert_eq!(printed.step(&empty, 0, true), "sent z\nuncertain a\n");
        printed.outcome("z", "sent z again".to_owned());
        assert_eq!(printed.step(&empty, 0, true), "", "one outcome per id");
    }

    #[test]
    fn held_outcomes_attach_to_their_own_rows_and_never_repeat_after_rebase() {
        for kind in [
            Kind::Asked {
                to: "lead".to_owned(),
                id: "id".to_owned(),
                uncertain: false,
                gap: None,
                via: None,
            },
            Kind::NotDelivered {
                to: "lead".to_owned(),
                id: "id".to_owned(),
            },
        ] {
            let mut printed = Printed::default();
            printed.outcome("id", "outcome id".to_owned());
            let mut ask = item(kind, T, "question");
            ask.record = Some(0);
            let ask = lane(vec![ask], &[]);
            let text = printed.step(&ask, 0, true);
            assert!(text.contains("  question\n  outcome id\n\n"));
            assert_eq!(printed.step(&ask, 0, true), "");
            let _ = printed.rebase(1, 1);
            printed.outcome("id", "outcome id".to_owned());
            let again = printed.step(&ask, 0, true);
            assert!(again.contains("question"));
            assert!(!again.contains("outcome id"));
        }
    }

    fn dressed(look: &str, palette: &str) -> Style {
        let look = Look::read(look, palette, "", "");
        Style::resolve(true, Some(look), Some("+0200"), "lead")
    }

    fn asked(kind: &str) -> Kind {
        let (to, id) = ("lead".to_owned(), "id".to_owned());
        match kind {
            "asked" => Kind::Asked {
                to,
                id,
                uncertain: false,
                gap: None,
                via: None,
            },
            "closed" => Kind::Closed { id },
            _ => Kind::NotDelivered { to, id },
        }
    }

    /// Every escape in `text` as the SGR parameters between `ESC [` and `m`,
    /// failing on any escape that is not one.
    fn escapes(text: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find('\x1b') {
            let after = &rest[at + 1..];
            let end = after.find('m').expect("a terminated escape");
            let params = after[..end].strip_prefix('[').expect("only CSI");
            assert!(
                params.bytes().all(|b| b.is_ascii_digit() || b == b';'),
                "{params:?}"
            );
            found.push(params.to_owned());
            rest = &after[end + 1..];
        }
        found
    }

    #[test]
    fn a_zone_is_kept_only_as_a_real_signed_hour_and_minute() {
        for (answer, secs) in [
            ("+0200", 7200),
            ("-0330", -12_600),
            ("+0000", 0),
            ("+2359", 86_340),
        ] {
            assert_eq!(
                Zone::parse(answer).map(|zone| zone.secs),
                Some(secs),
                "{answer}"
            );
        }
        let bad = [
            "",
            "UTC",
            "0200",
            "+200",
            "+02000",
            "+2400",
            "+0260",
            "+0200\x1b[35m",
            "+02:00",
            "+٠٢٠٠",
            " +0200",
        ];
        for answer in bad {
            assert_eq!(Zone::parse(answer), None, "{answer:?}");
        }
    }

    #[test]
    fn only_a_terminal_whose_look_is_drawn_is_dressed_and_the_look_picks_bar_and_hue() {
        let off = Look::read("", "", "off", "");
        assert_eq!(
            Style::resolve(false, None, Some("+0200"), "lead"),
            Style::PLAIN
        );
        assert_eq!(
            Style::resolve(true, Some(off), Some("+0200"), "lead"),
            Style::PLAIN
        );
        assert!(
            Style::wanted(true, None),
            "a look nobody could read is the default"
        );
        let kind = Kind::Said {
            who: "lead".to_owned(),
        };
        let ascii = dressed("off", "a").head(&kind, "01:00:00");
        assert!(
            ascii.starts_with("\x1b[38;2;") && ascii.contains("m|\x1b[0m "),
            "{ascii:?}"
        );
        assert!(
            dressed("on", "a")
                .head(&kind, "01:00:00")
                .contains("m▌\x1b[0m ")
        );
        assert_ne!(
            dressed("on", "").head(&kind, "t"),
            dressed("on", "a").head(&kind, "t")
        );
    }

    #[test]
    fn a_plain_style_writes_exactly_the_bytes_a_console_always_did() {
        let (plain, kind) = (Style::PLAIN, asked("asked"));
        assert_eq!(plain.day("2026-09-30"), "# 2026-09-30 UTC\n");
        assert_eq!(plain.head(&kind, "06:01:00"), "## 06:01:00 you → lead\n");
        assert_eq!(plain.line(&kind, "a\x1b[2J"), "  a\u{fffd}[2J\n");
        assert_eq!(plain.under(&kind, "sent id"), "  sent id\n");
        assert_eq!(plain.shift(5), 5);
        for text in ["-- closed: x\n\n", "coverage incomplete: y\n"] {
            assert_eq!(plain.dim(text), text);
        }
        assert_eq!(
            (plain.status("sent id"), plain.human("to lead> ")),
            ("sent id".to_owned(), "to lead> ".to_owned())
        );
    }

    #[test]
    fn a_dressed_row_wears_a_bar_a_dim_stamp_and_its_speakers_hue_and_only_you_is_bold() {
        let style = dressed("on", "");
        let p = Palette::DARCULA;
        let rgb = |hex: &str| {
            let at = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex");
            format!("\x1b[38;2;{};{};{}m", at(1), at(3), at(5))
        };
        let said = |who: &str| {
            style.head(
                &Kind::Said {
                    who: who.to_owned(),
                },
                "t",
            )
        };
        assert_eq!(
            said("lead"),
            format!(
                "{}▌\x1b[0m {}t\x1b[0m {}said lead\x1b[0m\n",
                rgb(p.working),
                rgb(p.dim),
                rgb(p.working)
            )
        );
        assert!(said("colead").contains(&rgb(p.stale)), "{}", said("colead"));
        assert!(said("ae").ends_with(&format!("{}said ae\x1b[0m\n", rgb(p.dim))));
        let you = style.head(&asked("asked"), "t");
        assert!(
            you.contains(&format!("\x1b[1m{}you → lead", rgb(p.title))),
            "{you:?}"
        );
        for kind in [
            Kind::Pane {
                seat: "lead".to_owned(),
                generation: 0,
            },
            Kind::Card {
                seat: "lead".to_owned(),
            },
        ] {
            assert!(!style.head(&kind, "t").contains("\x1b[1m"), "{kind:?}");
        }
        assert!(
            style
                .line(&asked("closed"), "body")
                .starts_with(&format!("{}▌\x1b[0m  body", rgb(p.title)))
        );
    }

    #[test]
    fn status_lines_wear_the_hue_of_what_they_say() {
        let (style, p) = (dressed("on", ""), Palette::DARCULA);
        for (line, hue) in [
            ("sent id", p.done),
            ("sent id; kept", p.done),
            ("uncertain id: check", p.waiting_agent),
            ("no record of id; maybe", p.waiting_agent),
            ("not delivered id", p.dead),
            ("refused: no", p.dead),
            ("closed id", p.dim),
            ("accepting input", p.dim),
            ("sentinel", p.dim),
        ] {
            let got = style.status(line);
            let at = |i: usize| u8::from_str_radix(&hue[i..i + 2], 16).expect("hex");
            let want = format!("\x1b[38;2;{};{};{}m{line}\x1b[0m", at(1), at(3), at(5));
            assert_eq!(got, want, "{line}");
        }
        assert!(
            style
                .under(&asked("asked"), "sent id")
                .ends_with("sent id\x1b[0m\n")
        );
    }

    #[test]
    fn a_record_can_reach_the_terminal_only_inside_text_ae_neutralised_before_it_wrapped() {
        let hostile = "x\u{1b}]52;c;AAAA\u{7}y\rz\u{9b}w\u{1b}[31m";
        let style = dressed("on", "b");
        let kind = Kind::Inbound {
            from: hostile.to_owned(),
            to: hostile.to_owned(),
        };
        let seat = Kind::Said {
            who: hostile.to_owned(),
        };
        for text in [
            style.head(&kind, hostile),
            style.head(&seat, "t"),
            style.line(&kind, hostile),
            style.under(&kind, hostile),
            style.status(hostile),
            style.dim(hostile),
            style.human(hostile),
            style.day(hostile),
        ] {
            let found = escapes(&text);
            assert!(
                found
                    .iter()
                    .all(|p| p == "0" || p == "1" || p.starts_with("38;2;")),
                "{found:?}"
            );
            assert!(
                !text.contains('\u{9b}') && !text.contains('\r') && !text.contains('\u{7}'),
                "{text:?}"
            );
        }
        let line = style.line(&kind, hostile);
        assert!(
            line.contains("x\u{fffd}]52;c;AAAA\u{fffd}y\u{fffd}z\u{fffd}w\u{fffd}[31m"),
            "{line:?}"
        );
    }

    #[test]
    fn the_viewers_zone_shifts_the_clock_and_names_itself_on_the_divider() {
        let (utc, local) = (Style::PLAIN, dressed("on", ""));
        assert_eq!(local.shift(T), T + 7_200_000_000);
        assert_eq!(utc.shift(T), T);
        assert!(
            local
                .day("2026-10-03")
                .contains("# 2026-10-03 +0200\x1b[0m\n")
        );
        let unzoned = Style::resolve(true, None, Some("bogus"), "lead");
        assert_eq!(unzoned.shift(T), T);
        assert!(unzoned.day("2026-10-02").contains("# 2026-10-02 UTC"));
        assert_eq!(
            Style::resolve(true, None, Some("-0100"), "lead").shift(T),
            T - 3_600_000_000
        );
    }

    /// WCAG 2.1 contrast of two six-digit hex colours.
    fn contrast(one: &str, other: &str) -> f64 {
        let luminance = |hex: &str| {
            let channel = |at: usize| {
                let raw = f64::from(u8::from_str_radix(&hex[at..at + 2], 16).expect("hex")) / 255.0;
                if raw <= 0.03928 {
                    raw / 12.92
                } else {
                    ((raw + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
        };
        let (a, b) = (luminance(one), luminance(other));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// The chat draws its hues on the TERMINAL's own background, which ae does
    /// not know, so the proxy is each palette's `base`. Every hue clears the
    /// 3.0:1 bar of a mark (the bar, and a bold or large run of text); the roles
    /// under the 4.5:1 text bar are named here, so a palette edit that moves one
    /// is a decision and not a surprise.
    #[test]
    fn every_chat_hue_clears_the_mark_bar_on_the_palette_base_and_the_text_residual_is_named() {
        let mut under_text = Vec::new();
        for p in [Palette::DARCULA, Palette::NEUTRAL, Palette::WARM] {
            for (role, hue) in [
                ("title", p.title),
                ("working", p.working),
                ("stale", p.stale),
                ("dim", p.dim),
                ("done", p.done),
                ("waiting_agent", p.waiting_agent),
                ("dead", p.dead),
            ] {
                let ratio = contrast(hue, p.base);
                assert!(ratio >= 3.0, "{} {role} is {ratio:.2}:1 on base", p.name);
                if ratio < 4.5 {
                    under_text.push(format!("{} {role}", p.name));
                }
            }
        }
        assert_eq!(under_text, UNDER_TEXT_BAR);
    }

    fn unstyled(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('\x1b') {
            out.push_str(&rest[..at]);
            let after = &rest[at..];
            rest = &after[after.find('m').expect("a terminated escape") + 1..];
        }
        out + rest
    }

    #[test]
    fn a_dispatcher_relay_row_is_tagged_with_the_dispatcher_and_an_owner_ask_with_you() {
        let asked = |via| Kind::Asked {
            to: "lead".to_owned(),
            id: "id".to_owned(),
            uncertain: false,
            gap: None,
            via,
        };
        let named = Via::Named("orch".to_owned());
        assert_eq!(tag(&asked(None)), "you → lead");
        assert_eq!(
            tag(&asked(Some(named.clone()))),
            "you → lead · via orchestrator orch"
        );
        assert_eq!(
            tag(&asked(Some(Via::Dispatcher(Box::new(named))))),
            "ae/orchestrator → lead · via orchestrator orch"
        );
    }

    #[test]
    fn a_dressed_console_bars_every_line_dims_its_notices_and_routes_its_text_by_style() {
        use crate::console::input::Effect;
        let mut printed = Printed::styled(dressed("on", ""));
        printed.outcome("id", "sent id".to_owned());
        let kind = Kind::Asked {
            to: "lead".to_owned(),
            id: "id".to_owned(),
            uncertain: false,
            gap: None,
            via: None,
        };
        let got = printed.step(&lane(vec![item(kind, T, "q\n  r")], &["gap"]), 0, true);
        let want = "coverage incomplete: gap\n# 2026-09-30 +0200\n▌ 08:01:00 you → lead\n▌  q\n▌    r\n▌  sent id\n\n";
        assert_eq!(unstyled(&got), want);
        let p = Palette::DARCULA;
        assert!(
            got.starts_with(&format!("{}coverage incomplete: gap\x1b[0m\n", sgr(p.dim))),
            "{got:?}"
        );
        assert!(
            got.contains(&format!("{}sent id\x1b[0m\n\n", sgr(p.done))),
            "{got:?}"
        );
        let seats = [Seat {
            slot: "main".to_owned(),
            name: "lead".to_owned(),
            profile: None,
        }];
        assert_eq!(
            unstyled(&printed.headline("s", &seats)),
            header("s", &seats)
        );
        assert_eq!(
            Printed::default().headline("s", &seats),
            header("s", &seats)
        );
        assert!(
            matches!(Printed::default().lane("x".to_owned()), Effect::Lane(text) if text == "x")
        );
        assert!(
            matches!(printed.lane("x".to_owned()), Effect::Styled(text) if text.as_str() == "x")
        );
        let closed = printed.step(&lane(vec![], &[]), 0, true);
        assert_eq!(
            closed, "",
            "an ask is not a card, so nothing stood to close"
        );
        let rebased = printed.rebase(2, 1);
        assert!(
            rebased.starts_with(&sgr(p.dim)) && rebased.ends_with("stands\x1b[0m\n\n"),
            "{rebased:?}"
        );
    }

    #[test]
    fn chat_wrap_spec_request_ids_are_fields_and_never_header_text() {
        let id = "ae-20261003T070000Z-12345678";
        let ask = Kind::Asked {
            to: "lead".to_owned(),
            id: id.to_owned(),
            uncertain: false,
            gap: None,
            via: None,
        };
        assert_eq!(
            Style::PLAIN.head(&ask, "06:01:00"),
            "## 06:01:00 you → lead\n"
        );
        assert!(!dressed("on", "darcula").head(&ask, "06:01:00").contains(id));
        assert!(matches!(ask, Kind::Asked { id: stored, .. } if stored == id));
    }

    fn sgr(hex: &str) -> String {
        let at = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex");
        format!("\x1b[38;2;{};{};{}m", at(1), at(3), at(5))
    }
    fn seat_row(name: &str, slot: &str, verdict: Verdict, source: Source, detail: &str) -> Row {
        Row {
            seat: SeatRef {
                slot: slot.to_owned(),
                name: name.to_owned(),
            },
            lead_pair: slot == "main",
            verdict,
            source,
            stale: None,
            since_micros: Some(T),
            detail: detail.to_owned(),
            record: Some(0),
        }
    }

    fn unverified(name: &str, slot: &str) -> Row {
        let mut row = seat_row(
            name,
            slot,
            Verdict::Unknown(Cause::WatchdogOff),
            Source::Unverified,
            "",
        );
        row.since_micros = None;
        row.record = None;
        row
    }

    #[test]
    fn the_needs_section_prints_one_snapshot_with_its_source_age_and_open_hint() {
        let now = Timestamp::from_epoch(T / 1_000_000 + 600);
        let section = Section {
            rows: vec![
                seat_row(
                    "lead",
                    "main",
                    Verdict::Reason(Reason::WaitingUser),
                    Source::Declaration,
                    "which layout?",
                ),
                seat_row(
                    "scout",
                    "spawned.0",
                    Verdict::Reason(Reason::Blocked),
                    Source::Alert {
                        action: "human-prompt".to_owned(),
                    },
                    "",
                ),
                unverified("a", "spawned.1"),
                unverified("b", "spawned.2"),
            ],
        };
        let mut printed = Printed::default();
        assert_eq!(
            printed.needs(&Ok(section.clone()), None, now),
            "-- needs you: 2 seats · as of 06:11:00\n\
             \x20 lead (lead pair) · waiting-user · /open lead · declared since 06:01:00 (10m)\n\
             \x20   which layout?\n\
             \x20 scout · blocked · /open scout · human prompt since 06:01:00 (10m)\n\
             \x20 unverified: watchdog off · 2 seats: a, b\n"
        );
        let later = Timestamp::from_epoch(now.epoch() + 60);
        assert_eq!(
            printed.needs(&Ok(section), None, later),
            "",
            "age alone is no news"
        );
        assert_eq!(
            printed.needs(&Ok(Section::default()), None, later),
            "-- needs you: nothing standing (as of 06:12:00)\n"
        );
        assert_eq!(
            Printed::default().needs(&Ok(Section::default()), None, now),
            ""
        );
    }

    #[test]
    fn a_small_section_names_its_uncertainty_before_a_known_row() {
        let now = Timestamp::from_epoch(T / 1_000_000);
        let mut rows = vec![seat_row(
            "lead",
            "main",
            Verdict::Reason(Reason::Dead),
            Source::NoPane,
            "",
        )];
        rows.extend((0..3).map(|at| unverified(&format!("w{at}"), &format!("spawned.{at}"))));
        let small = Some(Size {
            width: 80,
            height: 6,
        });
        let text = Printed::default().needs(&Ok(Section { rows }), small, now);
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(
            text.contains("1 seat · 1 more: ae list")
                && text.contains("unverified: watchdog off · 3 seats: w0, w1, w2"),
            "{text}"
        );
        assert!(!text.contains("no pane carries main"), "{text}");
    }

    #[test]
    fn a_plain_chat_folds_by_the_rows_it_wraps_and_a_pipe_prints_whole() {
        let text = vec!["word"; 100].join(" ");
        let lane = lane(vec![item(said("lead"), T, &text)], &[]);
        let mut piped = Printed::default();
        piped.set_width(Some(20));
        assert!(piped.step(&lane, 0, true).contains(&format!("  {text}\n")));
        piped.keep(lane.clone());
        assert!(
            piped.more_last("1").is_err(),
            "a pipe keeps no lane to read"
        );
        let mut chat = Printed::default();
        chat.set_fold(true);
        chat.set_width(Some(20));
        let shown = chat.step(&lane, 0, true);
        let body: Vec<_> = shown
            .lines()
            .filter(|row| row.starts_with("  word"))
            .collect();
        assert_eq!(body.len(), 24, "{shown}");
        assert!(body.iter().all(|row| cells(row) <= 20), "{shown}");
        chat.keep(lane);
        let whole = chat.more_last("1").expect("the fold named");
        let rows: Vec<_> = whole
            .lines()
            .filter(|row| row.starts_with("  word"))
            .collect();
        assert!(shown.contains(&format!("... {} more lines (/more 1)", rows.len() - 24)));
        let joined: Vec<_> = rows.iter().map(|row| row.trim()).collect();
        assert_eq!(joined.join(" "), text, "every word is shown");
    }

    #[test]
    fn a_fold_keeps_its_asks_sent_word_and_kept_draft_warning_in_more() {
        let text = vec!["word"; 130].join(" ");
        let lane = lane(vec![item(asked("asked"), T, &text)], &[]);
        let mut printed = Printed::default();
        printed.set_fold(true);
        printed.set_width(Some(24));
        printed.sent("id", Some("the draft is kept (probe)".to_owned()));
        let shown = printed.step(&lane, 0, true);
        assert!(shown.contains("## 06:01:00 you → lead · sent\n"), "{shown}");
        assert!(shown.contains("the draft is kept (probe)\n"), "{shown}");
        assert!(!shown.lines().any(|row| row.trim() == "sent"), "{shown}");
        printed.keep(lane);
        let whole = printed.more_last("1").expect("the fold named");
        assert!(whole.contains("## 06:01:00 you → lead · sent\n"), "{whole}");
        assert!(whole.contains("the draft is kept (probe)\n"), "{whole}");
        assert!(!whole.contains("more lines"), "{whole}");
    }

    #[test]
    fn a_sent_header_is_dim_and_never_draws_a_row_wider_than_its_pane() {
        let ask = item(asked("asked"), T, "q");
        let dim = format!("{} · sent\x1b[0m", sgr(Palette::DARCULA.dim));
        for width in [None, Some(80)] {
            let mut printed = Printed::styled(dressed("on", ""));
            printed.set_width(width);
            assert!(printed.header_of(&ask, true).contains(&dim), "{width:?}");
            assert!(
                !printed.header_of(&ask, false).contains("sent"),
                "{width:?}"
            );
        }
        for width in 3..=40 {
            let mut printed = Printed::styled(dressed("on", ""));
            printed.set_width(Some(width));
            let head = unstyled(&printed.header_of(&ask, true));
            assert!(
                head.lines().all(|row| row.chars().count() <= width),
                "{width}: {head:?}"
            );
            let flat: String = head
                .chars()
                .filter(|ch| !ch.is_whitespace() && *ch != '▌')
                .collect();
            assert!(flat.contains("sent"), "{width}: {head:?}");
        }
    }

    #[test]
    fn a_folding_plain_chat_draws_short_turns_as_a_pipe_does() {
        // What a terminal draws: each tab spent to the next stop of eight.
        let drawn = |text: &str| {
            let spent = text.lines().map(|line| {
                let mut row = String::new();
                for ch in line.trim_end().chars() {
                    let spaces = if ch == '\t' {
                        8 - row.chars().count() % 8
                    } else {
                        0
                    };
                    row.push_str(&" ".repeat(spaces));
                    if ch != '\t' {
                        row.push(ch);
                    }
                }
                row.trim_end().to_owned()
            });
            spent.collect::<Vec<_>>()
        };
        let lane = lane(
            vec![item(said("lead"), T, "a\tb\n\tindent\n  two\n\nlast\né\tb")],
            &[],
        );
        let mut chat = Printed::default();
        chat.set_fold(true);
        chat.set_width(Some(80));
        let piped = Printed::default().step(&lane, 0, true);
        assert_eq!(drawn(&chat.step(&lane, 0, true)), drawn(&piped));
    }

    #[test]
    fn a_fold_never_takes_more_physical_rows_than_the_turn_it_hides() {
        // A turn of `rows` one-cell lines behind `indent` spaces at `width`: the
        // physical rows it takes and whether it folded.
        let made_in = |dressed_look: bool, fold: bool, width: usize, rows: usize, indent| {
            let text = std::iter::repeat_n(format!("{}x", " ".repeat(indent)), rows)
                .collect::<Vec<_>>()
                .join("\n");
            let lane = lane(vec![item(said("lead"), T, &text)], &[]);
            let mut printed = if dressed_look {
                Printed::styled(dressed("on", ""))
            } else {
                Printed::default()
            };
            printed.set_fold(fold);
            printed.set_width(Some(width));
            let shown = unstyled(&printed.step(&lane, 0, true));
            let taken = |row: &str| row.chars().count().div_ceil(width).max(1);
            (
                shown.lines().map(taken).sum::<usize>(),
                shown.contains("(/more"),
            )
        };
        let made = |look, fold, width, rows| made_in(look, fold, width, rows, 0);
        for look in [false, true] {
            for width in [3, 5, 8, 10, 12, 20, 40, 80] {
                let (whole, folded) = (made(look, false, width, 31), made(look, true, width, 31));
                assert_eq!(made_in(look, true, width, 31, 20).0, folded.0, "deep");
                assert!(
                    folded.0 <= whole.0,
                    "{look} {width}: {folded:?} vs {whole:?}"
                );
            }
            assert!(made(look, true, 80, 31).1 && !made(look, true, 3, 31).1);
        }
        // The fold line takes 7 rows plain at width 4 (24 + 7 = 31) and 8 dressed
        // at width 7 (24 + 8 = 32): a turn that equals the shown rows plus the
        // line stays whole, one row longer folds and saves that row.
        let folds =
            |look, width, rows| made(look, true, width, rows).0 < made(look, false, width, rows).0;
        for (look, width, equal) in [(false, 4, 31), (true, 7, 32)] {
            assert!(!folds(look, width, equal), "{look}: equal stays whole");
            assert!(folds(look, width, equal + 1), "{look}: one more folds");
        }
    }
}
