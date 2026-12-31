//! When a seat's usage limit ends: one watchdog row, read as hostile input, holds it for all.

use super::{WATCHDOG_ACTOR, event_is_addressed_to};
use crate::events::Event;
use crate::time::Timestamp;

/// The row, addressed to the limited seat: reference `<epoch>:<window minutes>` or `<epoch>`.
pub const LIMIT_RESET_ACTION: &str = "limit-reset";
/// The watchdog's turn to a seat that waits on a limited one.
pub(crate) const LIMIT_WAITING_ACTION: &str = "limit-waiting";
/// The summary of the row that ends a usage limit.
pub(crate) const LIMIT_CLEARED: &str = "usage limit cleared — pane no longer shows it";
const LAST_CLOCK: i64 = 253_402_300_799; // the last second of the year 9999
const MONTHS: &str = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec";

/// The vendor window of a limit; the value is its length in minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitSpan {
    FiveHours = 300,
    Weekly = 10_080,
}

impl LimitSpan {
    /// The words before `usage limit`, with their space.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::FiveHours => "5 h ",
            Self::Weekly => "weekly ",
        }
    }

    #[must_use]
    pub fn of_minutes(minutes: u32) -> Option<Self> {
        let spans = [Self::FiveHours, Self::Weekly];
        spans.into_iter().find(|span| *span as u32 == minutes)
    }
}

/// A proven reset time, and its window where one is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeatReset {
    pub at: i64,
    pub span: Option<LimitSpan>,
}

impl SeatReset {
    pub(crate) fn reference(self) -> String {
        let window = self.span.map(|span| format!(":{}", span as u32));
        format!("{}{}", self.at, window.unwrap_or_default())
    }

    pub(crate) fn parse(reference: &str) -> Option<Self> {
        let (at, span) = match reference.split_once(':') {
            Some((at, minutes)) => (at, Some(LimitSpan::of_minutes(minutes.parse().ok()?)?)),
            None => (reference, None),
        };
        let at = at.parse().ok().filter(|at| (0..=LAST_CLOCK).contains(at))?;
        Some(Self { at, span })
    }
}

/// The reset time of the seat's standing usage limit, or `None` where no time is proven or the
/// time has passed. A newer `limit` row or the row that ended the limit hides an older time.
/// `seat` is `(slot, agent)`.
#[must_use]
pub fn limit_reset_of(
    events: &[Event],
    session: &str,
    (slot, agent): (&str, &str),
    now: i64,
) -> Option<SeatReset> {
    let row = events.iter().rev().find(|row| {
        row.actor == WATCHDOG_ACTOR
            && (row.action == LIMIT_RESET_ACTION
                || row.action == "limit"
                || row.summary.as_deref() == Some(LIMIT_CLEARED))
            && event_is_addressed_to(row, session, slot, agent)
    })?;
    let reference = row.reference.as_deref()?;
    SeatReset::parse(reference).filter(|reset| row.action == LIMIT_RESET_ACTION && reset.at > now)
}

/// `16:45` on the local day of `now`, else `Jan 7 16:45`. `offset` is the local zone in seconds.
#[must_use]
pub fn reset_words(at: i64, now: i64, offset: i64) -> String {
    let local = |instant: i64| instant.saturating_add(offset).clamp(0, LAST_CLOCK);
    let text = Timestamp::from_epoch(local(at)).to_string();
    let clock = text.get(11..16).unwrap_or_default();
    if local(at) / 86_400 == local(now) / 86_400 {
        return clock.to_owned();
    }
    let number = |from: usize| text.get(from..from + 2)?.parse::<usize>().ok();
    let month = number(5).and_then(|month| MONTHS.split(' ').nth(month.wrapping_sub(1)));
    let day = number(8).unwrap_or_default();
    format!("{} {day} {clock}", month.unwrap_or_default())
}
