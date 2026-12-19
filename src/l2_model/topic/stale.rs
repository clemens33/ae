//! Stale topics: the topics of one session whose record no longer matches
//! what the session shows, and the bounded section that names them.
//!
//! Pure: the caller reads the memo, the board and the seats, and passes what
//! it read. A fact it could not read is never taken as proof of staleness.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use super::{Card, State};
use crate::time::{Timestamp, age};

/// A `moving` topic whose newest record is older than this, in seconds, is
/// stale. Exactly this age is not.
pub const MOVING_STALE_SECS: i64 = 6 * 3_600;

/// The most topics the section names; the rest are counted.
pub const MAX_LINES: usize = 5;

/// Why a topic is stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// `moving`, and no record for longer than [`MOVING_STALE_SECS`].
    NoUpdate,
    /// `moving`, while every seat but main declared `done`.
    SeatsDone,
    /// `needs`, and no DECIDE item of the board tags it.
    NoDecide,
}

impl Rule {
    const fn words(self) -> &'static str {
        match self {
            Self::NoUpdate => "moving, no update for over 6 hours",
            Self::SeatsDone => "moving, but every other seat is done",
            Self::NoDecide => "needs, but no DECIDE item on the desk",
        }
    }
}

/// What the caller read beside the topic records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The time the ages are measured at.
    pub now: Timestamp,
    /// Whether the session is proven to have a seat other than main, and each
    /// of those declared `done`.
    pub others_done: bool,
    /// The slugs the board's DECIDE items tag; `None` when the board could
    /// not be read.
    pub decided: Option<BTreeSet<String>>,
}

/// One stale topic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stale {
    pub slug: String,
    pub rule: Rule,
    /// Seconds since the newest record; `None` when its time is unreadable.
    pub age_secs: Option<i64>,
}

/// The stale topics of `cards`, the oldest first and equal ages by slug. A
/// record time that cannot be read counts as the oldest, as
/// [`super::review_order`] has it. A topic is named once: the age rule wins
/// over the seats rule.
#[must_use]
pub fn stale(cards: &[Card], facts: &Facts) -> Vec<Stale> {
    let mut found: Vec<Stale> = cards
        .iter()
        .filter_map(|card| {
            let age_secs =
                Timestamp::parse(&card.reviewed).map(|stamp| stamp.seconds_until(facts.now));
            rule(card, age_secs, facts).map(|rule| Stale {
                slug: card.slug.clone(),
                rule,
                age_secs,
            })
        })
        .collect();
    found.sort_by(|left, right| {
        let key = |row: &Stale| Reverse(row.age_secs.unwrap_or(i64::MAX));
        key(left)
            .cmp(&key(right))
            .then_with(|| left.slug.cmp(&right.slug))
    });
    found
}

fn rule(card: &Card, age_secs: Option<i64>, facts: &Facts) -> Option<Rule> {
    let state = card
        .state
        .as_ref()
        .and_then(|field| State::parse(&field.value))?;
    match state {
        State::Moving if age_secs.is_none_or(|secs| secs > MOVING_STALE_SECS) => {
            Some(Rule::NoUpdate)
        }
        State::Moving => facts.others_done.then_some(Rule::SeatsDone),
        State::Needs => facts
            .decided
            .as_ref()
            .is_some_and(|slugs| !slugs.contains(&card.slug))
            .then_some(Rule::NoDecide),
        State::Quiet | State::Parked | State::Closed => None,
    }
}

/// The section as the overview shows it, without a final line end: at most
/// [`MAX_LINES`] topics, one line that counts the rest and one line that says
/// what `unknown` could not be judged. `None` when there is nothing to say.
#[must_use]
pub fn section(stale: &[Stale], unknown: &[String]) -> Option<String> {
    let mut lines = Vec::new();
    if !stale.is_empty() {
        lines.push("STALE TOPICS".to_owned());
        lines.extend(stale.iter().take(MAX_LINES).map(|row| {
            let age = row
                .age_secs
                .map_or_else(|| "unknown".to_owned(), |secs| age(Some(secs)));
            format!("  {}: {}, age {age}", row.slug, row.rule.words())
        }));
        let rest = stale.len().saturating_sub(MAX_LINES);
        if rest > 0 {
            lines.push(format!("  and {rest} more"));
        }
    }
    if !unknown.is_empty() {
        lines.push(format!("topics: unknown ({})", unknown.join("; ")));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[cfg(test)]
#[path = "stale_tests.rs"]
mod tests;
