//! The topic list of the orchestrator panel's full mode: the rows it draws
//! left of the panel's chat, folded from the desk column the web page reads
//! (`web::topics::collect`), what the human keeps of it for this run, and the
//! reader's clock of the one read in flight.
//!
//! The rows are pure. The read runs on a thread of its own the reader starts
//! ([`Leg`]), never on the reader's one thread.

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Instant;

use crate::topic::{Card, Group};
use crate::web::topics::{Column, Sticky, WaitKind};

use super::REFRESH;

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
pub(super) struct Leg {
    wanted: bool,
    /// The cache while no read is out.
    home: Sticky,
    /// Where the read that is out sends the cache back.
    flight: Option<Receiver<Sticky>>,
    /// When the last read started.
    started: Option<Instant>,
}

impl Default for Leg {
    fn default() -> Self {
        Self {
            wanted: false,
            home: Sticky::default(),
            flight: None,
            started: None,
        }
    }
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

/// What the human keeps of the topic list for this run, and the newest read.
#[derive(Debug, Default)]
pub(super) struct Shelf {
    /// `T` or the header label folded the list away.
    pub(super) folded: bool,
    /// The `Quiet, parked` fold row is open.
    pub(super) quiet: bool,
    /// The first body row drawn.
    pub(super) top: usize,
    /// The newest read, `None` before the first answered.
    pub(super) read: Option<TopicRead>,
    /// Whether the reader was last told a read is wanted.
    pub(super) told: bool,
}

/// One body row of the drawn list, below its heading and rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Row {
    /// A group's heading.
    Group(Group),
    /// One topic: its group, its title (the slug when it has none) and the
    /// DECIDE items that tag it.
    Topic {
        group: Group,
        title: String,
        decisions: usize,
    },
    /// The `Quiet, parked (N)` fold row, open or not.
    Fold { count: usize, open: bool },
    /// The blank row between two groups.
    Gap,
}

/// How many body rows one wheel notch scrolls the list.
pub(super) const WHEEL_ROWS: usize = 3;

/// The groups the list draws open, in its order.
const OPEN: [Group; 3] = [Group::NeedsYou, Group::Moving, Group::Unreadable];

/// The groups under the fold row, in its order. Closed is never listed.
const FOLDED: [Group; 2] = [Group::Quiet, Group::Parked];

/// What the full panel draws of the topic list in one frame.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Listing<'a> {
    /// The human folded it: the header offers it back.
    Folded,
    /// The rows of the newest read, how many topics they list, and the first
    /// body row to draw.
    Listed {
        rows: &'a [Row],
        count: usize,
        top: usize,
    },
}

/// The cards of `group` in `column`, in the order the column serves them.
fn cards(column: &Column, group: Group) -> &[Card] {
    (column.groups.iter())
        .find(|(each, _)| *each == group)
        .map_or(&[], |(_, cards)| cards.as_slice())
}

/// How many topics the list holds: every card but the closed ones.
pub(crate) fn count(column: &Column) -> usize {
    OPEN.iter()
        .chain(FOLDED.iter())
        .map(|group| cards(column, *group).len())
        .sum()
}

/// The DECIDE items that tag `slug` in `column`.
fn decisions(column: &Column, slug: &str) -> usize {
    (column.waits.get(slug)).map_or(0, |waits| {
        (waits.iter())
            .filter(|wait| wait.kind == WaitKind::Decide)
            .count()
    })
}

/// A card's row in `group`.
fn topic(column: &Column, group: Group, card: &Card) -> Row {
    let title =
        (card.title.as_ref()).map_or_else(|| card.slug.clone(), |title| title.value.clone());
    Row::Topic {
        group,
        title,
        decisions: decisions(column, &card.slug),
    }
}

/// The body rows of `column`: each open group that holds a card, its heading
/// then its cards, a blank row between two groups; then the fold row of the
/// quiet and parked cards, with them under it while it is `open`. Closed
/// cards are never listed.
pub(crate) fn rows(column: &Column, open: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    for group in OPEN {
        let cards = cards(column, group);
        if cards.is_empty() {
            continue;
        }
        if !rows.is_empty() {
            rows.push(Row::Gap);
        }
        rows.push(Row::Group(group));
        rows.extend(cards.iter().map(|card| topic(column, group, card)));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topic::Field;
    use crate::web::topics::Wait;

    fn card(slug: &str, title: Option<&str>) -> Card {
        let mut card = Card::bare(slug);
        card.title = title.map(|value| Field {
            value: value.to_owned(),
            origin: crate::topic::Origin::default(),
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

    fn decide(slug: &str) -> Wait {
        Wait {
            kind: WaitKind::Decide,
            text: format!("#{slug} pick one"),
            id: None,
            item: None,
        }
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
    }

    #[test]
    fn a_row_counts_only_the_decide_items_that_tag_its_topic() {
        let mut column = column(&[(Group::NeedsYou, &["a", "b"])]);
        let ask = Wait {
            kind: WaitKind::Ask,
            ..decide("b")
        };
        column
            .waits
            .insert("a".to_owned(), vec![decide("a"), decide("a")]);
        column.waits.insert("b".to_owned(), vec![ask]);
        let counts: Vec<usize> = (rows(&column, false).iter())
            .filter_map(|row| match row {
                Row::Topic { decisions, .. } => Some(*decisions),
                _ => None,
            })
            .collect();
        assert_eq!(counts, [2, 0]);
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
}
