//! The topic columns of the orchestrator panel's full mode: the list left of
//! the panel's chat and the detail of the selected topic right of it, folded
//! from the desk column the web page reads (`web::topics::collect`), what the
//! human keeps of them for this run, the chat cut to the selected topic's
//! turns and the reader's clock of the one read in flight.
//!
//! The rows are pure. The read runs on a thread of its own the reader starts
//! ([`Leg`]), never on the reader's one thread. The detail's rows are built
//! on the UI thread, bounded in bytes and rows per body and kept until the
//! read, the selection, the width or the minute changes. The chat's cut is
//! kept until its lane or its topic changes.

use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Instant;

use ratatui_core::layout::Rect;
use ratatui_core::text::Span;

use crate::console::lane::{Item, Lane};
use crate::time::Timestamp;
use crate::topic::{Card, Entry, Group};
use crate::web::chat::row_tags;
use crate::web::topics::{
    Column, DecideItem, Sticky, Wait, WaitKind, decide_tags, without_legacy_marker,
};

use super::REFRESH;
use super::model::Side;

/// What the topics read reads: the desk column of a state root and the
/// `session_id` of the live seat it is of.
pub(super) type TopicsRead = fn(&Path, &mut Sticky) -> (Column, Option<String>);

/// The read production runs: the web page's own collector.
pub(super) const READ: TopicsRead = crate::web::topics::collect_seated;

/// One answer of the topics read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct TopicRead {
    pub(crate) column: Column,
    /// The live seat's `session_id`: the list draws only on a panel pinned to
    /// that incarnation.
    pub(crate) seat: Option<String>,
}

/// The reader's clock of the topics read. The read's cache travels with it
/// and comes home on its own channel: while it is out, no other read starts.
/// A read that ends without sending it back leaves a fresh one, so a lost
/// thread never stops the reads.
#[derive(Default)]
pub(super) struct Leg {
    wanted: bool,
    /// The cache while no read is out.
    home: Sticky,
    /// Where the read that is out sends the cache back.
    flight: Option<Receiver<Sticky>>,
    /// When the last read started.
    started: Option<Instant>,
}

impl Leg {
    /// The UI wants reads (`true`) or no more of them.
    pub(super) const fn want(&mut self, wanted: bool) {
        self.wanted = wanted;
    }

    /// Take the cache home from a read that ended: what it sent back, or a
    /// fresh one when it ended without sending it.
    pub(super) fn land(&mut self) {
        let Some(flight) = &self.flight else {
            return;
        };
        self.home = match flight.try_recv() {
            Ok(sticky) => sticky,
            Err(TryRecvError::Disconnected) => Sticky::default(),
            Err(TryRecvError::Empty) => return,
        };
        self.flight = None;
    }

    /// When the next read is due: at once for the first, a [`REFRESH`] after
    /// the last one started. `None` while no read is wanted or one is out.
    pub(super) fn due(&self, now: Instant) -> Option<Instant> {
        (self.wanted && self.flight.is_none()).then(|| self.started.map_or(now, |at| at + REFRESH))
    }

    /// Start the read due at `now`: its cache and where to send it back.
    /// `None` when none is due.
    pub(super) fn start(&mut self, now: Instant) -> Option<(Sticky, Sender<Sticky>)> {
        if self.due(now)? > now {
            return None;
        }
        let (back, flight) = std::sync::mpsc::channel();
        self.flight = Some(flight);
        self.started = Some(now);
        Some((std::mem::take(&mut self.home), back))
    }
}

/// What the human keeps of the topic columns for this run, and the newest
/// read.
#[derive(Debug, Default)]
pub(super) struct Shelf {
    /// What `T`, `D` or a header label folded away.
    pub(super) folded: Folds,
    /// The `Quiet, parked` fold row is open.
    pub(super) quiet: bool,
    /// The list's first body row drawn.
    pub(super) top: usize,
    /// The newest read, `None` before the first answered.
    pub(super) read: Option<TopicRead>,
    /// Steps each time a read lands that differs from the one kept.
    generation: u64,
    /// Whether the reader was last told a read is wanted.
    pub(super) told: bool,
    /// The selected topic's slug; `None` selects All.
    pub(super) selected: Option<String>,
    /// When that topic was selected, epoch microseconds: a turn from then on
    /// shows under it, tagged or not, also after a side panel came between.
    pub(super) since: Option<i64>,
    /// The topic column that holds the panel's keys; `None` leaves them with
    /// the chat.
    pub(super) focus: Option<Side>,
    /// The side the one slot of a narrow frame shows: the one that last held
    /// the keys.
    pub(super) slot: Side,
    /// The detail's first row drawn.
    pub(super) detail_top: usize,
    /// The frame the panel last drew in: a topic column takes the keys only
    /// while it is big enough for one to stand.
    pub(super) area: Rect,
    /// The detail's rows and what they were built from.
    built: Option<(Built, Vec<DetailRow>)>,
    /// The chat [`Shelf::sift`] cut last.
    sifted: Option<Sifted>,
    /// The topic the panel's chat last stood under; `None` for the whole.
    pub(super) applied: Option<String>,
    /// How often that changed: a panel frame drawn at another count drew
    /// another chat's turns.
    pub(super) cuts: u64,
}

/// The topic columns the human folded away.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Folds {
    pub(super) list: bool,
    pub(super) detail: bool,
}

/// What one build of the detail's rows read: the read's generation, the
/// selection, the cells a row wraps to and the minute its ages were told at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Built {
    generation: u64,
    selected: Option<String>,
    room: u16,
    minute: i64,
}

impl Shelf {
    /// Keep `read`, the newest. One that differs from the kept one steps the
    /// generation the detail's rows are built from, and a selected topic it
    /// no longer lists falls back to All.
    pub(super) fn land(&mut self, read: TopicRead) {
        if self.read.as_ref() != Some(&read) {
            self.generation = self.generation.wrapping_add(1);
        }
        self.read = Some(read);
        if (self.selected.as_deref()).is_some_and(|slug| !self.lists(slug)) {
            self.selected = None;
            self.detail_top = 0;
        }
    }

    /// Whether the newest read lists `slug`: a topic of an open group or one
    /// under the quiet fold.
    pub(super) fn lists(&self, slug: &str) -> bool {
        (self.read.as_ref()).is_some_and(|read| listed(&read.column, slug).is_some())
    }

    /// Select `slug`, `None` for All; a topic the newest read does not list
    /// selects All. A new selection shows its detail from the first row
    /// and every turn from this moment on ([`Shelf::since`]). Whether the
    /// selection changed.
    pub(super) fn select(&mut self, slug: Option<String>) -> bool {
        let slug = slug.filter(|slug| self.lists(slug));
        if slug == self.selected {
            return false;
        }
        let now = Timestamp::now().epoch().saturating_mul(1_000_000);
        self.since = slug.is_some().then_some(now);
        self.selected = slug;
        self.detail_top = 0;
        true
    }

    /// Step the selection `by` places over All and each topic row the list
    /// draws, the selected row kept among the `shown` body rows the list
    /// draws from its first. Whether the selection moved.
    pub(super) fn step(&mut self, by: isize, shown: usize) -> bool {
        let Some(read) = &self.read else {
            return false;
        };
        let drawn = rows(&read.column, self.quiet);
        let topics: Vec<(usize, &str)> = (drawn.iter().enumerate())
            .filter_map(|(at, row)| match row {
                Row::Topic { slug, .. } => Some((at, slug.as_str())),
                _ => None,
            })
            .collect();
        let now = (self.selected.as_deref())
            .and_then(|slug| topics.iter().position(|(_, each)| *each == slug))
            .map_or(0, |at| at + 1);
        let next = now.saturating_add_signed(by).min(topics.len());
        let picked = next.checked_sub(1).and_then(|at| topics.get(at)).copied();
        match picked {
            None => self.top = 0,
            Some((row, _)) if row < self.top => self.top = row,
            Some((row, _)) if shown > 0 && row >= self.top + shown => self.top = row + 1 - shown,
            Some(_) => {}
        }
        self.select(picked.map(|(_, slug)| slug.to_owned()))
    }

    /// Scroll the detail `by` rows, kept between its first row and `max`.
    /// Whether it moved.
    pub(super) fn scroll(&mut self, by: isize, max: usize) -> bool {
        let top = self.detail_top.saturating_add_signed(by).min(max);
        std::mem::replace(&mut self.detail_top, top) != top
    }

    /// The detail's rows for a row of `room` cells at `now`: the ones built
    /// last while nothing they read changed, else built anew. They leave the
    /// shelf for one frame; [`Shelf::keep`] puts them back.
    pub(super) fn detail(&mut self, room: u16, now: Timestamp) -> (Built, Vec<DetailRow>) {
        let built = Built {
            generation: self.generation,
            selected: self.selected.clone(),
            room,
            minute: now.epoch() / 60,
        };
        if let Some((kept, rows)) = self.built.take()
            && kept == built
        {
            return (built, rows);
        }
        let rows = (self.read.as_ref()).map_or_else(Vec::new, |read| {
            detail_rows(&read.column, self.selected.as_deref(), room, now.epoch())
        });
        (built, rows)
    }

    /// Put back the rows [`Shelf::detail`] lent one frame.
    pub(super) fn keep(&mut self, built: (Built, Vec<DetailRow>)) {
        self.built = Some(built);
    }

    /// The chat `base` as the topic `slug` cuts it: the turns whose own text
    /// tags it, every turn from [`Shelf::since`] on, so nothing that arrives
    /// under the topic is hidden, and ae's own lines `own`, which say what this
    /// app just did. Built once for a lane, a topic and its start, so a frame
    /// that changed none of them reads no tag again.
    pub(super) fn sift(&mut self, base: &Rc<Lane>, slug: &str, own: &[(String, Item)]) -> Sifted {
        let since = self.since;
        if let Some(kept) = &self.sifted
            && Rc::ptr_eq(&kept.base, base)
            && kept.slug == slug
            && kept.since == since
        {
            return kept.clone();
        }
        // The web page's rule over the same bytes, [`row_tags`].
        let known = BTreeSet::from([slug]);
        let tags: Vec<bool> = (base.items.iter())
            .map(|item| !row_tags(&item.body, &known).is_empty())
            .collect();
        let shown: Rc<[bool]> = (base.items.iter().zip(&tags))
            .map(|(item, tag)| {
                *tag || since.is_some_and(|since| item.micros >= since)
                    || own.iter().any(|(_, line)| line == item)
            })
            .collect();
        let items = (base.items.iter().zip(shown.iter()))
            .filter(|(_, shown)| **shown)
            .map(|(item, _)| item.clone())
            .collect();
        let sifted = Sifted {
            base: Rc::clone(base),
            slug: slug.to_owned(),
            since,
            lane: Rc::new(Lane {
                items,
                coverage: base.coverage.clone(),
            }),
            empty: !tags.contains(&true),
            shown,
        };
        self.sifted = Some(sifted.clone());
        sifted
    }
}

/// The panel's chat under one topic.
#[derive(Debug, Clone)]
pub(crate) struct Sifted {
    base: Rc<Lane>,
    /// The topic.
    pub(crate) slug: String,
    /// The [`Shelf::since`] it was cut at.
    since: Option<i64>,
    /// The turns shown, oldest first, with every coverage line of the whole.
    pub(super) lane: Rc<Lane>,
    /// Which turns of the whole lane are shown.
    shown: Rc<[bool]>,
    /// No turn of the whole lane tags the topic.
    pub(crate) empty: bool,
}

impl Sifted {
    /// `all`, one entry per turn of the whole lane, cut to the turns shown.
    pub(super) fn cut<T: Copy>(&self, all: &[T]) -> Vec<T> {
        (all.iter().zip(self.shown.iter()))
            .filter_map(|(each, shown)| shown.then_some(*each))
            .collect()
    }
}

/// One body row of the drawn list, below its heading and rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Row {
    /// A group's heading.
    Group(Group),
    /// One topic: its group, its slug, its title (the slug when it has none)
    /// and the DECIDE items that tag it and still need the person.
    Topic {
        group: Group,
        slug: String,
        title: String,
        decisions: usize,
    },
    /// Under Needs you, how many DECIDE items that need the person tag no
    /// topic.
    Untagged(usize),
    /// The `Quiet, parked (N)` fold row, open or not.
    Fold { count: usize, open: bool },
    /// The blank row between two groups.
    Gap,
}

/// How many body rows one wheel notch scrolls the list or the detail.
pub(super) const WHEEL_ROWS: usize = 3;

/// The groups the list draws open, in its order.
const OPEN: [Group; 3] = [Group::NeedsYou, Group::Moving, Group::Unreadable];

/// The groups under the fold row, in its order. Closed is never listed.
const FOLDED: [Group; 2] = [Group::Quiet, Group::Parked];

/// The rows one body of the detail wraps to at most: a field, an unreadable
/// checkpoint, an earlier record, a decision's question or an ask.
const BODY_ROWS: usize = 200;

/// The bytes of one body the detail reads at most: a longer body ends on the
/// row that says more were left out, and none of its later bytes is split,
/// measured or copied. A decision's parse reads no more of it either.
const BODY_BYTES: usize = 8 * 1024;

/// The earlier records the detail lists at most, the newest first.
const EARLIER_MAX: usize = 20;

/// The row that stands in for what a bound left out.
const MORE: &str = "… more not shown";

/// What the full panel draws of the topic list in one frame.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Listing<'a> {
    /// The human folded it: the header offers it back.
    Folded,
    /// The rows of the newest read, how many topics they list, the first
    /// body row to draw and the row that wears the selection.
    Listed {
        rows: &'a [Row],
        count: usize,
        top: usize,
        pick: Pick,
    },
}

/// The row of the drawn list that wears the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pick {
    /// The heading row: All is selected.
    All,
    /// The body row of the selected topic.
    Row(usize),
    /// The selected topic draws no row: it is under the closed quiet fold.
    Hidden,
}

/// What the full panel draws of the topic detail in one frame.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Detailing<'a> {
    /// The human folded it: the header offers it back.
    Folded,
    /// Its rows and the first one to draw.
    Shown { rows: &'a [DetailRow], top: usize },
}

/// What the full panel draws of its topic columns in one frame: the list,
/// the detail, and the one that holds the panel's keys. A column with none
/// draws nothing, and the header no control of it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TopicFrame<'a> {
    pub(crate) list: Option<Listing<'a>>,
    pub(crate) detail: Option<Detailing<'a>>,
    pub(crate) focus: Option<Side>,
    /// The chat's cut to the topic it stands under; `None` draws the whole
    /// chat.
    pub(crate) chat: Option<&'a Sifted>,
}

/// The topic columns' rows of one frame, owned while it draws: the list's,
/// and the detail's lent by the shelf, which [`Shelf::keep`] takes back.
#[derive(Debug, Default)]
pub(super) struct Lent {
    /// The panel offers topic columns: it stands over the whole frame, bound
    /// to its seat.
    pub(super) bound: bool,
    pub(super) folded: Folds,
    /// The list's rows and how many topics they list, while it stands.
    pub(super) list: Option<(Vec<Row>, usize)>,
    pub(super) top: usize,
    pub(super) selected: Option<String>,
    /// The detail stands.
    pub(super) detail: bool,
    /// The detail's rows, while the frame gives it cells.
    pub(super) rows: Option<(Built, Vec<DetailRow>)>,
    pub(super) detail_top: usize,
    pub(super) focus: Option<Side>,
}

impl Lent {
    /// What the frame draws of the topic columns, `None` on a panel that
    /// offers none: each column's rows while it stands, its fold while the
    /// human folded it. A detail that stands where the frame gives it no
    /// cells has no rows, and the header says what it needs.
    pub(super) fn frame(&self) -> Option<TopicFrame<'_>> {
        if !self.bound {
            return None;
        }
        let list = match &self.list {
            Some((rows, count)) => Some(Listing::Listed {
                rows,
                count: *count,
                top: self.top,
                pick: pick(rows, self.selected.as_deref()),
            }),
            None => self.folded.list.then_some(Listing::Folded),
        };
        let detail = match (&self.rows, self.detail) {
            (Some((_, rows)), _) => Some(Detailing::Shown {
                rows,
                top: self.detail_top,
            }),
            (None, true) => Some(Detailing::Shown { rows: &[], top: 0 }),
            (None, false) => self.folded.detail.then_some(Detailing::Folded),
        };
        Some(TopicFrame {
            list,
            detail,
            focus: self.focus,
            chat: None,
        })
    }
}

/// The ink of one run of the detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ink {
    /// The detail's own heading: a topic's title, or `Decisions` on All.
    Title,
    /// A part's heading.
    Heading,
    /// What waits for the human: a decision's id, an unreadable checkpoint.
    Need,
    Text,
    Dim,
}

/// One drawn row of the detail, already wrapped to its column: its runs,
/// each in its ink.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DetailRow(pub(crate) Vec<(Ink, String)>);

/// The words a group's heading draws.
pub(crate) const fn heading(group: Group) -> &'static str {
    match group {
        Group::NeedsYou => "Needs you",
        Group::Moving => "Moving",
        Group::Quiet => "Quiet",
        Group::Parked => "Parked",
        Group::Closed => "Closed",
        Group::Unreadable => "Unreadable",
    }
}

/// Whether `ch` draws as a blank: a control character, a newline and an
/// escape among them, or a bidirectional override or isolate, so nothing but
/// a memo text's own glyphs reaches a cell.
pub(crate) fn blank(ch: char) -> bool {
    ch.is_control() || matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// The cards of `group` in `column`, in the order the column serves them.
fn cards(column: &Column, group: Group) -> &[Card] {
    (column.groups.iter())
        .find(|(each, _)| *each == group)
        .map_or(&[], |(_, cards)| cards.as_slice())
}

/// The card of `slug` the list holds in `column`, and its group: one of an
/// open group or under the quiet fold. Never a closed one.
fn listed<'a>(column: &'a Column, slug: &str) -> Option<(Group, &'a Card)> {
    (OPEN.iter().chain(FOLDED.iter())).find_map(|group| {
        (cards(column, *group).iter())
            .find(|card| card.slug == slug)
            .map(|card| (*group, card))
    })
}

/// How many topics the list holds: every card but the closed ones.
pub(crate) fn count(column: &Column) -> usize {
    OPEN.iter()
        .chain(FOLDED.iter())
        .map(|group| cards(column, *group).len())
        .sum()
}

/// The DECIDE items of `column` that still need the person and tag `slug`, or
/// with `None` no topic at all.
fn owed(column: &Column, slug: Option<&str>) -> usize {
    (column.decide.iter())
        .filter(|item| {
            item.needs_you
                && slug.map_or(item.tags.is_empty(), |slug| {
                    item.tags.iter().any(|tag| tag == slug)
                })
        })
        .count()
}

/// A card's row in `group`.
fn topic(column: &Column, group: Group, card: &Card) -> Row {
    let title =
        (card.title.as_ref()).map_or_else(|| card.slug.clone(), |title| title.value.clone());
    Row::Topic {
        group,
        slug: card.slug.clone(),
        title,
        decisions: owed(column, Some(&card.slug)),
    }
}

/// The body rows of `column`: each open group that holds a card, its heading
/// then its cards, a blank row between two groups, and under Needs you the
/// decisions that tag no topic; then the fold row of the quiet and parked
/// cards, with them under it while it is `open`. Closed cards are never listed.
pub(crate) fn rows(column: &Column, open: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    for group in OPEN {
        let cards = cards(column, group);
        let untagged = if group == Group::NeedsYou {
            owed(column, None)
        } else {
            0
        };
        if cards.is_empty() && untagged == 0 {
            continue;
        }
        if !rows.is_empty() {
            rows.push(Row::Gap);
        }
        rows.push(Row::Group(group));
        rows.extend(cards.iter().map(|card| topic(column, group, card)));
        if untagged > 0 {
            rows.push(Row::Untagged(untagged));
        }
    }
    let folded: Vec<Row> = FOLDED
        .iter()
        .flat_map(|group| {
            (cards(column, *group).iter()).map(move |card| topic(column, *group, card))
        })
        .collect();
    if !folded.is_empty() {
        if !rows.is_empty() {
            rows.push(Row::Gap);
        }
        rows.push(Row::Fold {
            count: folded.len(),
            open,
        });
        if open {
            rows.extend(folded);
        }
    }
    rows
}

/// The row of `rows` that wears the selection of `selected`.
pub(crate) fn pick(rows: &[Row], selected: Option<&str>) -> Pick {
    let Some(slug) = selected else {
        return Pick::All;
    };
    (rows.iter())
        .position(|row| matches!(row, Row::Topic { slug: each, .. } if each == slug))
        .map_or(Pick::Hidden, Pick::Row)
}

/// The column `Tab` gives the panel's keys to after `focus`: the chat, the
/// list, the detail and round again, past each column that does not stand.
pub(super) fn next_focus(focus: Option<Side>, stands: impl Fn(Side) -> bool) -> Option<Side> {
    const RING: [Option<Side>; 3] = [None, Some(Side::List), Some(Side::Detail)];
    let at = RING.iter().position(|each| *each == focus).unwrap_or(0);
    (RING.iter().cycle().skip(at + 1).take(RING.len()))
        .copied()
        .find(|each| each.is_none_or(&stands))
        .flatten()
}

/// The detail's rows of `selected` in `column`, wrapped to `room` cells, its
/// ages told at `now` (epoch seconds): All while no topic the list holds is
/// selected, that topic's card otherwise.
pub(crate) fn detail_rows(
    column: &Column,
    selected: Option<&str>,
    room: u16,
    now: i64,
) -> Vec<DetailRow> {
    let mut rows = Rows {
        room: usize::from(room).max(1),
        out: Vec::new(),
    };
    match selected.and_then(|slug| listed(column, slug)) {
        Some((group, card)) => topic_detail(&mut rows, column, (group, card), now),
        None => all(&mut rows, column),
    }
    rows.out
}

/// All: every DECIDE item of the board once, in board order, also those that
/// tag no topic; its heading counts the ones that still need the person.
fn all(rows: &mut Rows, column: &Column) {
    let title = match column.decide.iter().filter(|item| item.needs_you).count() {
        0 => "Decisions".to_owned(),
        count => format!("Decisions {count}"),
    };
    rows.wrap((0, 0), &[(Ink::Title, title.as_str())]);
    if column.decide.is_empty() {
        rows.gap();
        rows.wrap((0, 0), &[(Ink::Dim, "No decisions")]);
    }
    for item in &column.decide {
        rows.gap();
        decision(rows, Some(item.item.to_string().as_str()), &item.text);
        answered(rows, item);
    }
}

/// The choice the journal proves, under an item that needs nothing more.
fn answered(rows: &mut Rows, item: &DecideItem) {
    if let Some((n, label)) = item.answered.as_ref().filter(|_| !item.needs_you) {
        let line = format!("Answered: {n}) {label}");
        rows.wrap((0, 0), &[(Ink::Dim, line.as_str())]);
    }
}

/// One DECIDE item: its id and question, its numbered options with the
/// recommended one marked, then the topics it tags. A legacy terminal
/// `#reserved` marker is inert and not shown.
fn decision(rows: &mut Rows, id: Option<&str>, board: &str) {
    let whole = without_legacy_marker(board);
    let text = head(whole, BODY_BYTES);
    let choices = crate::web::choice::parse(text);
    let question = choices
        .as_ref()
        .map_or(text, |choices| choices.question.as_str());
    let indent = id.map_or(0, |id| width(id) + 1);
    let mut opening = Vec::with_capacity(2);
    if let Some(id) = id {
        opening.push((Ink::Need, id));
    }
    opening.push((Ink::Text, question));
    rows.wrap((0, indent), &opening);
    let mut marks: Vec<String> = Vec::new();
    if let Some(choices) = &choices {
        for (at, option) in choices.options.iter().enumerate() {
            let number = format!("{})", at + 1);
            let mut parts = vec![(Ink::Text, number.as_str()), (Ink::Text, option.as_str())];
            if choices.recommend == Some(at + 1) {
                parts.push((Ink::Need, "recommended"));
            }
            rows.wrap((indent, indent), &parts);
        }
        // The parse cut the trailing tags off the last option. The board's own
        // text names them, so the stripped marker is never stripped twice.
        marks.extend(decide_tags(board).into_iter().map(|tag| format!("#{tag}")));
    }
    if !marks.is_empty() {
        let parts: Vec<(Ink, &str)> = (marks.iter())
            .map(|mark| (Ink::Dim, mark.as_str()))
            .collect();
        rows.wrap((indent, indent), &parts);
    }
    if text.len() < whole.len() {
        rows.more_once();
    }
}

/// One topic's card: its title, its slug, group and review age, its
/// decisions and asks, an unreadable checkpoint's raw text, its fields, then
/// its earlier records.
fn topic_detail(rows: &mut Rows, column: &Column, (group, card): (Group, &Card), now: i64) {
    let title = (card.title.as_ref()).map_or(card.slug.as_str(), |title| title.value.as_str());
    rows.wrap((0, 0), &[(Ink::Title, title)]);
    let slug = format!("#{}", card.slug);
    rows.wrap(
        (0, 0),
        &[
            (Ink::Dim, slug.as_str()),
            (Ink::Dim, "·"),
            (Ink::Dim, heading(group)),
        ],
    );
    if !card.reviewed.is_empty() {
        let age = age(&card.reviewed, now);
        rows.wrap((0, 0), &[(Ink::Dim, "reviewed"), (Ink::Dim, age.as_str())]);
    }
    let waits = (column.waits.get(&card.slug)).map_or(&[][..], Vec::as_slice);
    waited(rows, column, waits, WaitKind::Decide);
    waited(rows, column, waits, WaitKind::Ask);
    if let Some(raw) = &card.unreadable {
        rows.gap();
        rows.wrap((0, 0), &[(Ink::Need, "Unreadable checkpoint")]);
        rows.wrap((0, 0), &[(Ink::Text, raw.as_str())]);
    }
    let fields = [
        ("State", &card.state),
        ("What", &card.what),
        ("Last", &card.last),
        ("Next", &card.next),
        ("Sources", &card.src),
        ("Closed because", &card.close),
    ];
    for (name, field) in fields {
        let Some(field) = field else {
            continue;
        };
        rows.gap();
        rows.wrap((0, 0), &[(Ink::Heading, name)]);
        rows.wrap((0, 0), &[(Ink::Text, field.value.as_str())]);
    }
    if let Some(shown) = &card.progress {
        let text = format!("{}% as of {}", shown.value, age(&shown.origin.at, now));
        rows.gap();
        rows.wrap((0, 0), &[(Ink::Heading, "Progress")]);
        rows.wrap((0, 0), &[(Ink::Text, text.as_str())]);
    }
    if let Some(shown) = &card.running {
        let more = match shown.value.more {
            0 => String::new(),
            count => format!("; {count} more"),
        };
        let text = format!(
            "{}{more} as of {}",
            shown.value.items.join("; "),
            age(&shown.origin.at, now)
        );
        rows.gap();
        rows.wrap((0, 0), &[(Ink::Heading, "Running")]);
        rows.wrap((0, 0), &[(Ink::Text, text.as_str())]);
    }
    earlier(rows, &card.history, now);
}

/// The waits of one `kind` that tag the topic, under their heading: its
/// decisions, or the asks still open with their request ids. The decisions'
/// heading counts the ones that still need the person, and says `Answered` when
/// none does.
fn waited(rows: &mut Rows, column: &Column, waits: &[Wait], kind: WaitKind) {
    let kept: Vec<&Wait> = waits.iter().filter(|wait| wait.kind == kind).collect();
    if kept.is_empty() {
        return;
    }
    let item_of = |wait: &Wait| {
        column
            .decide
            .iter()
            .find(|item| Some(item.item) == wait.item)
    };
    let title = match kind {
        WaitKind::Ask => format!("Asks {}", kept.len()),
        WaitKind::Decide => match (kept.iter())
            .filter(|wait| item_of(wait).is_some_and(|item| item.needs_you))
            .count()
        {
            0 => "Answered".to_owned(),
            count => format!("Decisions {count}"),
        },
    };
    rows.gap();
    rows.wrap((0, 0), &[(Ink::Heading, title.as_str())]);
    for wait in kept {
        match kind {
            WaitKind::Decide => {
                let id = wait.item.as_ref().map(ToString::to_string);
                decision(rows, id.as_deref(), &wait.text);
                if let Some(item) = item_of(wait) {
                    answered(rows, item);
                }
            }
            WaitKind::Ask => {
                rows.wrap((0, 0), &[(Ink::Text, wait.text.as_str())]);
                if let Some(id) = &wait.id {
                    rows.wrap((0, 0), &[(Ink::Dim, id.as_str())]);
                }
            }
        }
    }
}

/// The records of the topic that show no field, the newest first, each with
/// its session and age over its raw text; at most [`EARLIER_MAX`] of them.
fn earlier(rows: &mut Rows, history: &[Entry], now: i64) {
    if history.is_empty() {
        return;
    }
    rows.gap();
    let title = format!("Earlier records {}", history.len());
    rows.wrap((0, 0), &[(Ink::Heading, title.as_str())]);
    for entry in history.iter().take(EARLIER_MAX) {
        let when = age(&entry.origin.at, now);
        let origin = [
            (Ink::Dim, entry.origin.session.as_str()),
            (Ink::Dim, "·"),
            (Ink::Dim, when.as_str()),
        ];
        rows.wrap((0, 0), &origin);
        rows.wrap((2, 2), &[(Ink::Text, entry.text.as_str())]);
    }
    if history.len() > EARLIER_MAX {
        rows.more();
    }
}

/// How long before `now` the timestamp `at` was: `12m`, `3d`; the text
/// itself when it is none.
fn age(at: &str, now: i64) -> String {
    Timestamp::parse(at).map_or_else(
        || at.to_owned(),
        |at| crate::brief::age(Some(now - at.epoch())),
    )
}

/// The longest start of `text` of at most `bytes` bytes that ends on a
/// character.
fn head(text: &str, bytes: usize) -> &str {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

/// The cells `text` takes.
fn width(text: &str) -> usize {
    Span::raw(text).width()
}

/// `word` cut at characters into pieces of at most `room` cells; a character
/// wider than the room is a piece of its own.
fn pieces(word: &str, room: usize) -> impl Iterator<Item = &str> {
    let mut rest = word;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (mut used, mut end) = (0, rest.len());
        for (at, ch) in rest.char_indices() {
            used += width(ch.encode_utf8(&mut [0; 4]));
            if used > room && at > 0 {
                end = at;
                break;
            }
        }
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        Some(piece)
    })
}

/// The detail's rows while they are built, wrapped to `room` cells.
struct Rows {
    room: usize,
    out: Vec<DetailRow>,
}

impl Rows {
    /// A blank row between two parts; none before the first.
    fn gap(&mut self) {
        if !self.out.is_empty() {
            self.out.push(DetailRow::default());
        }
    }

    /// The row that says a bound left more out.
    fn more(&mut self) {
        self.out.push(DetailRow(vec![(Ink::Dim, MORE.to_owned())]));
    }

    /// The row that says a bound left more out, unless the last row says so.
    fn more_once(&mut self) {
        let said = (self.out.last())
            .is_some_and(|row| matches!(row.0.as_slice(), [(_, run)] if run == MORE));
        if !said {
            self.more();
        }
    }

    /// `parts` as one body: their words in their inks, wrapped at blanks, a
    /// new row at each line break, the first row `first` cells in and the
    /// rest `rest`. A word wider than a row is cut. Every control and
    /// bidirectional character is a blank, so only glyphs reach a cell. At
    /// most [`BODY_ROWS`] rows of its first [`BODY_BYTES`] bytes: past either
    /// one row says more are not shown, and nothing after it is read.
    fn wrap(&mut self, (first, rest): (usize, usize), parts: &[(Ink, &str)]) {
        let cut = self.room.saturating_sub(first.max(rest)).max(1);
        let mut line = Spans::indented(first);
        let (mut taken, mut budget, mut clipped) = (0, BODY_BYTES, false);
        for (ink, whole) in parts {
            // Only the body's first bytes are split, measured or copied.
            let text = head(whole, budget);
            budget -= text.len();
            clipped = text.len() < whole.len();
            for (at, part) in text.split('\n').enumerate() {
                if at > 0 && line.words > 0 && !self.end(&mut line, &mut taken, rest) {
                    return;
                }
                let words = part.split(|ch: char| ch.is_whitespace() || blank(ch));
                for word in words.filter(|word| !word.is_empty()) {
                    for piece in pieces(word, cut) {
                        let wide = width(piece);
                        let full = line.words > 0 && line.used + 1 + wide > self.room;
                        if full && !self.end(&mut line, &mut taken, rest) {
                            return;
                        }
                        line.put(*ink, piece, wide);
                    }
                }
            }
            if clipped {
                break;
            }
        }
        if line.words > 0 {
            self.out.push(DetailRow(line.runs));
        }
        if clipped {
            self.more();
        }
    }

    /// End the row `line` and start the next, `rest` cells in. `false` once
    /// the body has its [`BODY_ROWS`]: the row that says more were left out
    /// then stands for the rest.
    fn end(&mut self, line: &mut Spans, taken: &mut usize, rest: usize) -> bool {
        let done = std::mem::replace(line, Spans::indented(rest));
        self.out.push(DetailRow(done.runs));
        *taken += 1;
        if *taken < BODY_ROWS {
            return true;
        }
        self.more();
        false
    }
}

/// One row of the detail while words fill it.
struct Spans {
    runs: Vec<(Ink, String)>,
    /// The cells it takes, its indent included.
    used: usize,
    /// The words on it.
    words: usize,
}

impl Spans {
    /// An empty row, `cells` in.
    fn indented(cells: usize) -> Self {
        let runs = if cells == 0 {
            Vec::new()
        } else {
            vec![(Ink::Text, " ".repeat(cells))]
        };
        Self {
            runs,
            used: cells,
            words: 0,
        }
    }

    /// `word`, `wide` cells, in `ink` after a blank cell.
    fn put(&mut self, ink: Ink, word: &str, wide: usize) {
        let joined = self.words > 0;
        if joined {
            if let Some((_, run)) = self.runs.last_mut() {
                run.push(' ');
            }
            self.used += 1;
        }
        match self.runs.last_mut() {
            Some((last, run)) if joined && *last == ink => run.push_str(word),
            _ => self.runs.push((ink, word.to_owned())),
        }
        self.used += wide;
        self.words += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topic::{Field, Origin};

    fn card(slug: &str, title: Option<&str>) -> Card {
        let mut card = Card::bare(slug);
        card.title = title.map(|value| Field {
            value: value.to_owned(),
            origin: Origin::default(),
        });
        card
    }

    fn column(groups: &[(Group, &[&str])]) -> Column {
        let mut column = Column {
            groups: Group::ALL
                .iter()
                .map(|group| (*group, Vec::new()))
                .collect(),
            ..Column::default()
        };
        for (group, slugs) in groups {
            if let Some((_, cards)) = column.groups.iter_mut().find(|(each, _)| each == group) {
                cards.extend(slugs.iter().map(|slug| card(slug, None)));
            }
        }
        column
    }

    fn card_mut<'a>(column: &'a mut Column, slug: &str) -> &'a mut Card {
        (column.groups.iter_mut())
            .flat_map(|(_, cards)| cards.iter_mut())
            .find(|card| card.slug == slug)
            .expect("fixture card")
    }

    fn read(slugs: &[&str]) -> TopicRead {
        TopicRead {
            column: column(&[(Group::Moving, slugs)]),
            seat: None,
        }
    }

    fn text(rows: &[DetailRow]) -> Vec<String> {
        (rows.iter())
            .map(|row| row.0.iter().map(|(_, run)| run.as_str()).collect())
            .collect()
    }

    #[test]
    fn the_open_groups_list_first_and_the_quiet_ones_fold_under_one_row() {
        let column = column(&[
            (Group::NeedsYou, &["a"]),
            (Group::Moving, &["b"]),
            (Group::Quiet, &["c"]),
            (Group::Parked, &["d"]),
            (Group::Closed, &["e"]),
            (Group::Unreadable, &["f"]),
        ]);
        let title = |slug: &str, group| Row::Topic {
            group,
            slug: slug.to_owned(),
            title: slug.to_owned(),
            decisions: 0,
        };
        assert_eq!(
            rows(&column, false),
            vec![
                Row::Group(Group::NeedsYou),
                title("a", Group::NeedsYou),
                Row::Gap,
                Row::Group(Group::Moving),
                title("b", Group::Moving),
                Row::Gap,
                Row::Group(Group::Unreadable),
                title("f", Group::Unreadable),
                Row::Gap,
                Row::Fold {
                    count: 2,
                    open: false
                },
            ]
        );
        let open = rows(&column, true);
        assert_eq!(
            open[open.len() - 2..],
            [title("c", Group::Quiet), title("d", Group::Parked)]
        );
        assert_eq!(count(&column), 5, "every card but the closed one");
        assert_eq!(pick(&open, Some("d")), Pick::Row(open.len() - 1));
        assert_eq!(pick(&rows(&column, false), Some("d")), Pick::Hidden);
        assert_eq!(pick(&open, None), Pick::All);
    }

    /// The DECIDE item `D<number>` of the board: its topics and the choice the
    /// journal proves, and whether it still needs the person.
    fn item(number: u8, tags: &[&str], answered: Option<usize>, needs_you: bool) -> DecideItem {
        DecideItem {
            item: crate::desk::Id {
                section: crate::desk::Section::Decide,
                number,
            },
            text: format!("Ship {number}? 1) Yes 2) No"),
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
            links: Vec::new(),
            ask: None,
            answered: answered.map(|n| (n, ["Yes", "No"][n - 1].to_owned())),
            needs_you,
            since: None,
        }
    }

    /// The wait an item joins to each topic it tags.
    fn waiting(item: &DecideItem) -> Wait {
        Wait {
            kind: WaitKind::Decide,
            text: item.text.clone(),
            id: None,
            item: Some(item.item),
        }
    }

    #[test]
    fn a_row_counts_the_decide_items_that_tag_its_topic_and_still_need_the_person() {
        let mut column = column(&[(Group::NeedsYou, &["a", "b"])]);
        column.decide = vec![
            item(1, &["a"], None, true),
            item(2, &["a"], Some(1), false),
            item(3, &["a"], Some(2), true),
        ];
        let counts: Vec<usize> = (rows(&column, false).iter())
            .filter_map(|row| match row {
                Row::Topic { decisions, .. } => Some(*decisions),
                _ => None,
            })
            .collect();
        assert_eq!(
            counts,
            [2, 0],
            "an answer that reached the seat counts no more"
        );
    }

    #[test]
    fn needs_you_lists_the_decisions_without_a_topic_also_with_no_topic_there() {
        let mut column = column(&[(Group::Moving, &["m"])]);
        let moving = rows(&column, false);
        column.decide = vec![
            item(1, &[], None, true),
            item(2, &[], None, true),
            item(3, &[], Some(1), false),
            item(4, &["m"], Some(1), false),
        ];
        let listed = rows(&column, false);
        assert_eq!(
            listed[..3],
            [Row::Group(Group::NeedsYou), Row::Untagged(2), Row::Gap]
        );
        assert_eq!(listed[3..], moving[..]);
        assert_eq!(count(&column), 1, "the row is no topic");
        column.decide.retain(|each| !each.needs_you);
        assert_eq!(rows(&column, false), moving, "nothing owed, no heading");
    }

    #[test]
    fn the_detail_counts_what_needs_the_person_and_marks_the_answer_that_reached_the_seat() {
        let mut column = column(&[(Group::NeedsYou, &["a"]), (Group::Moving, &["b"])]);
        column.decide = vec![
            item(1, &["a"], None, true),
            item(2, &["a", "b"], Some(1), false),
            item(3, &[], Some(2), true),
        ];
        let joined = [waiting(&column.decide[0]), waiting(&column.decide[1])];
        column.waits.insert("a".to_owned(), joined.to_vec());
        column.waits.insert("b".to_owned(), vec![joined[1].clone()]);
        let detail = |slug| text(&detail_rows(&column, slug, 60, 0));

        let all = detail(None);
        assert_eq!(all[0], "Decisions 2", "{all:?}");
        let answers: Vec<&String> = all.iter().filter(|row| row.contains("Answered")).collect();
        assert_eq!(
            answers,
            ["Answered: 1) Yes"],
            "a held answer still asks: {all:?}"
        );

        let a = detail(Some("a"));
        assert!(a.iter().any(|row| row == "Decisions 1"), "{a:?}");
        assert!(a.iter().any(|row| row == "Answered: 1) Yes"), "{a:?}");

        let b = detail(Some("b"));
        assert!(b.iter().any(|row| row == "Answered"), "{b:?}");
        assert!(!b.iter().any(|row| row.starts_with("Decisions")), "{b:?}");
    }

    #[test]
    fn no_topic_lists_no_row() {
        assert!(rows(&column(&[(Group::Closed, &["e"])]), true).is_empty());
        assert_eq!(count(&Column::default()), 0);
    }

    #[test]
    fn one_read_is_out_at_a_time_and_a_lost_one_frees_the_next() {
        let now = Instant::now();
        let mut leg = Leg::default();
        assert!(leg.start(now).is_none(), "no read while none is wanted");
        leg.want(true);
        let (sticky, back) = leg.start(now).expect("the first read starts at once");
        assert!(leg.start(now + REFRESH * 3).is_none(), "one read is out");
        back.send(sticky).expect("the leg holds its flight");
        leg.land();
        assert!(leg.start(now + REFRESH / 2).is_none(), "a refresh apart");
        let (_, back) = leg.start(now + REFRESH).expect("due a refresh after");
        drop(back);
        leg.land();
        assert!(
            leg.start(now + REFRESH * 2).is_some(),
            "a read that sent nothing back frees the next"
        );
        leg.want(false);
        leg.land();
        assert_eq!(leg.due(now + REFRESH * 9), None);
    }

    #[test]
    fn tab_rings_chat_list_detail_past_a_column_that_does_not_stand() {
        let both = |_: Side| true;
        assert_eq!(next_focus(None, both), Some(Side::List));
        assert_eq!(next_focus(Some(Side::List), both), Some(Side::Detail));
        assert_eq!(next_focus(Some(Side::Detail), both), None);
        let detail = |side: Side| side == Side::Detail;
        assert_eq!(next_focus(None, detail), Some(Side::Detail));
        assert_eq!(next_focus(Some(Side::Detail), detail), None);
        assert_eq!(next_focus(None, |_| false), None);
    }

    #[test]
    fn a_cursor_step_walks_all_then_each_drawn_topic_and_keeps_it_in_sight() {
        let mut shelf = Shelf::default();
        shelf.land(read(&["a", "b", "c", "d"]));
        assert!(shelf.step(1, 2));
        assert_eq!((shelf.selected.as_deref(), shelf.top), (Some("a"), 0));
        assert!(shelf.step(3, 2));
        assert_eq!(shelf.selected.as_deref(), Some("d"));
        assert_eq!(shelf.top, 3, "row 4 is the last of the two shown");
        assert!(!shelf.step(1, 2), "no step past the last topic");
        assert!(shelf.step(-2, 2));
        assert_eq!((shelf.selected.as_deref(), shelf.top), (Some("b"), 2));
        assert!(shelf.step(-9, 2));
        assert_eq!((shelf.selected.as_deref(), shelf.top), (None, 0));
        assert!(!shelf.step(-1, 2), "no step before All");
    }

    #[test]
    fn a_read_keeps_the_rows_while_it_is_the_same_and_drops_a_vanished_selection() {
        let mut shelf = Shelf::default();
        let now = Timestamp::from_epoch(0);
        shelf.land(read(&["a", "b"]));
        assert!(shelf.select(Some("b".to_owned())));
        assert!(!shelf.select(Some("b".to_owned())), "the same selection");
        let (built, rows) = shelf.detail(30, now);
        assert!(text(&rows).iter().any(|row| row.contains("#b")));
        shelf.keep((built.clone(), rows));
        shelf.land(read(&["a", "b"]));
        assert_eq!(shelf.detail(30, now).0, built, "the same read keeps them");
        assert!(shelf.scroll(4, 9));
        assert!(!shelf.scroll(9, 4), "kept at its last row");
        assert_eq!(shelf.detail_top, 4);
        shelf.land(read(&["a"]));
        assert_eq!((shelf.selected.as_deref(), shelf.detail_top), (None, 0));
        assert_ne!(shelf.detail(30, now).0, built, "a new read builds anew");
        assert!(
            !shelf.select(Some("gone".to_owned())),
            "unlisted selects All"
        );
    }

    #[test]
    fn a_body_past_its_bound_ends_on_one_row_that_says_so() {
        let mut column = column(&[(Group::Moving, &["long"])]);
        card_mut(&mut column, "long").what = Some(Field {
            value: "word ".repeat(BODY_ROWS * 20),
            origin: Origin::default(),
        });
        let rows = text(&detail_rows(&column, Some("long"), 20, 0));
        let what = (rows.iter().position(|row| row == "What")).expect("the What heading");
        let body = &rows[what + 1..];
        assert_eq!(body.len(), BODY_ROWS + 1, "{body:?}");
        assert_eq!(body.last().map(String::as_str), Some(MORE));
        assert!(body.iter().all(|row| width(row) <= 20), "{body:?}");
    }

    #[test]
    fn a_hostile_body_draws_only_its_glyphs_and_a_word_wider_than_a_row_is_cut() {
        let mut column = column(&[(Group::Unreadable, &["bad"])]);
        let raw = format!("A\u{1b}[2J\u{202e}B\nC{}", "界".repeat(30));
        card_mut(&mut column, "bad").unreadable = Some(raw);
        let rows = text(&detail_rows(&column, Some("bad"), 20, 0));
        assert!(rows.iter().any(|row| row == "A [2J B"), "{rows:?}");
        assert!(rows.iter().all(|row| !row.chars().any(blank)), "{rows:?}");
        assert!(rows.iter().all(|row| width(row) <= 20), "{rows:?}");
        let wide = rows.iter().filter(|row| row.contains('界')).count();
        assert_eq!(wide, 4, "61 cells in rows of 20: {rows:?}");
    }

    #[test]
    fn a_long_zero_width_body_copies_only_its_first_bytes_and_says_more() {
        let mut column = column(&[(Group::Unreadable, &["wide"])]);
        // 8 MiB of combining marks on one base: one token of no width.
        let raw = format!("a{}", "\u{301}".repeat(4 * 1024 * 1024));
        card_mut(&mut column, "wide").unreadable = Some(raw);
        let rows = detail_rows(&column, Some("wide"), 41, 0);
        let copied: usize = (rows.iter().flat_map(|row| &row.0))
            .map(|(_, run)| run.len())
            .sum();
        // The bound is 8 KiB of the body; its rows add a few headings.
        assert!(copied < 16 * 1024, "{copied} bytes copied");
        let text = text(&rows);
        let checkpoint = (text.iter().position(|row| row == "Unreadable checkpoint"))
            .expect("the checkpoint heading");
        assert_eq!(text.get(checkpoint + 2).map(String::as_str), Some(MORE));
    }

    /// The retired `#reserved` marker is hidden in the app when it is the last
    /// word of a DECIDE text, and an earlier `#reserved` stays an ordinary tag
    /// the same way the board routes it: the tags come from the board's own
    /// text, so a stripped marker is never stripped twice.
    #[test]
    fn a_terminal_legacy_marker_is_hidden_and_an_earlier_reserved_tag_stays() {
        let rendered = |board: &str| {
            let mut rows = Rows {
                room: 60,
                out: Vec::new(),
            };
            decision(&mut rows, Some("D7"), board);
            text(&rows.out)
        };
        let walls = rendered("Deploy canary? 1) Go 2) Hold (recommend 2) #smoke #reserved");
        assert_eq!(walls.first().map(String::as_str), Some("D7 Deploy canary?"));
        assert!(walls.iter().any(|row| row.trim() == "#smoke"), "{walls:?}");
        assert!(
            !walls.iter().any(|row| row.contains("reserved")),
            "{walls:?}"
        );
        let twice = rendered("Ship? 1) Go 2) Wait #reserved #reserved");
        assert_eq!(
            twice
                .iter()
                .filter(|row| row.contains("#reserved"))
                .map(|row| row.trim())
                .collect::<Vec<_>>(),
            ["#reserved"],
            "{twice:?}"
        );
        assert_eq!(rendered("Confirm it #reserved"), ["D7 Confirm it"]);
        assert_eq!(rendered("#reserved"), ["D7"]);
        assert_eq!(
            rendered("#reserved first"),
            ["D7 #reserved first"],
            "only the last word is the marker"
        );
    }

    #[test]
    fn a_decision_past_its_bytes_is_parsed_from_its_first_ones_and_says_more() {
        // Rows of 400 cells: the row bound is far, only the byte bound cuts.
        let mut rows = Rows {
            room: 400,
            out: Vec::new(),
        };
        let long = format!("Pick one {}", "x".repeat(32 * 1024));
        decision(&mut rows, Some("D7"), &long);
        let copied: usize = (rows.out.iter().flat_map(|row| &row.0))
            .map(|(_, run)| run.len())
            .sum();
        assert!(copied <= 8 * 1024 + 256, "{copied} bytes copied");
        let shown = text(&rows.out);
        let said = shown.iter().filter(|row| row.as_str() == MORE).count();
        assert_eq!((shown.last().map(String::as_str), said), (Some(MORE), 1));
    }

    #[test]
    fn a_decision_within_its_bytes_says_no_more() {
        // The id and the question are one body: together they fill 8 KiB.
        let fill = BODY_BYTES - "D7".len() - "Pick one ".len();
        let whole = format!("Pick one {}", "x".repeat(fill));
        for body in ["Ship it? 1) yes 2) no", whole.as_str()] {
            let mut rows = Rows {
                room: 400,
                out: Vec::new(),
            };
            decision(&mut rows, Some("D7"), body);
            let shown = text(&rows.out);
            assert!(
                !shown.iter().any(|row| row.as_str() == MORE),
                "{} bytes: {shown:?}",
                body.len()
            );
        }
    }

    #[test]
    fn a_body_of_several_parts_reads_its_first_bytes_in_all_and_says_more() {
        let mut rows = Rows {
            room: 400,
            out: Vec::new(),
        };
        let (first, second) = ("x".repeat(6 * 1024), "y".repeat(4 * 1024));
        rows.wrap(
            (0, 0),
            &[(Ink::Text, first.as_str()), (Ink::Text, second.as_str())],
        );
        let copied: usize = (rows.out.iter().flat_map(|row| &row.0))
            .map(|(_, run)| run.len())
            .sum();
        assert!(copied <= BODY_BYTES + 256, "{copied} bytes copied");
        assert_eq!(text(&rows.out).last().map(String::as_str), Some(MORE));
    }

    #[test]
    fn the_detail_lists_the_newest_twenty_earlier_records() {
        let mut column = column(&[(Group::Moving, &["t"])]);
        card_mut(&mut column, "t").history = (0..25)
            .map(|place| Entry {
                origin: Origin {
                    session: "lead".to_owned(),
                    ..Origin::default()
                },
                rank: (0, place),
                text: format!("record-{place:02}"),
            })
            .collect();
        let rows = text(&detail_rows(&column, Some("t"), 40, 0));
        assert!(
            rows.iter().any(|row| row == "Earlier records 25"),
            "{rows:?}"
        );
        assert!(rows.iter().any(|row| row.contains("record-19")));
        assert!(!rows.iter().any(|row| row.contains("record-20")));
        assert_eq!(rows.last().map(String::as_str), Some(MORE));
    }
}
