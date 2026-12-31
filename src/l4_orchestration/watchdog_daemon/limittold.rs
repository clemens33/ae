//! What a usage limit tells: each limited seat's reset row and one owner line per account pool
//! and window. Only fixed words, the window and a parsed time go out, never text of a screen.

use std::collections::BTreeMap;

use super::{Acting, Cycle, Event, PaneState, QuotaCarry, Timestamp, Write, told_of};
use crate::autoreseat::{Ineligible, Seat, eligible, reset_wait};
use crate::watchdog::limit_reset::recorded_reset;
use crate::watchdog::{LIMIT_RESET_ACTION, LimitSpan, SeatReset, reset_words};

/// Two readings of one window's reset lie closer than this.
const SAME_RESET_SECS: u64 = 600;

/// What happens to a limited seat when its window resets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Continues,
    Wakes,
    Act,
}

/// A seat at its usage limit, as this cycle read it.
pub(super) struct Limited {
    slot: String,
    agent: String,
    bin: String,
    /// The account's login source, else the seat itself.
    pool: String,
    span: Option<LimitSpan>,
    at: Option<i64>,
    since: i64,
    next: Next,
}

/// What a line about one pool and window is booked under: `limit:<pool>/<window>/<reset>`.
struct Told {
    prefix: String,
    window: u32,
    at: i64,
    since: i64,
}

impl Told {
    fn reference(&self) -> String {
        format!("{}{}/{}", self.prefix, self.window, self.at)
    }

    /// Whether one of `rows` already covers this window: the same reset, or, where a time is
    /// unknown, a row that a seat here was already limited at or that is younger than its window.
    fn covered<'e>(&self, mut rows: impl Iterator<Item = &'e Event>, now: i64) -> bool {
        rows.any(|row| {
            let key = row.reference.as_deref();
            let key = key.and_then(|key| key.strip_prefix(&self.prefix));
            let Some((window, at)) = key.and_then(|key| key.split_once('/')) else {
                return false;
            };
            let (Ok(window), Ok(at)) = (window.parse::<u32>(), at.parse::<i64>()) else {
                return false;
            };
            if window != self.window && window != 0 && self.window != 0 {
                return false;
            }
            if at > 0 && self.at > 0 {
                return at.abs_diff(self.at) <= SAME_RESET_SECS;
            }
            let length = i64::from(if self.window == 0 { 300 } else { self.window }) * 60 + 600;
            self.since <= row.ts.epoch() + 60 || now.saturating_sub(row.ts.epoch()) < length
        })
    }
}

/// `Claude 5 h usage limit, reset 16:45`.
fn phrase(seat: &Limited, at: Option<i64>, offset: Option<i64>, now: i64) -> String {
    let client = match seat.bin.as_str() {
        "claude" => "Claude",
        "codex" => "Codex",
        other => other,
    };
    let span = seat
        .span
        .map_or_else(String::new, |span| format!("{} ", span.words()));
    let reset = at.zip(offset).map_or_else(
        || "reset time unknown".to_owned(),
        |(at, offset)| format!("reset {}", reset_words(at, now, offset)),
    );
    format!("{client} {span}usage limit, {reset}")
}

impl Cycle<'_> {
    /// The tmux server's local zone, in seconds east of UTC.
    fn zone_offset(&self) -> Option<i64> {
        let zone = crate::transport::observe_clock_zone(self.server, self.session);
        crate::watchdog::schedwake::zone_offset(zone.as_deref()).ok()
    }

    /// This cycle's reading of a latched seat, and its reset row where the time is new. `None`
    /// for an account block, which has no reset.
    pub(super) fn limit_read(
        &self,
        on: &Acting<'_>,
        state: &PaneState,
        (bin, capture, pin): (&str, &str, Option<&str>),
        quota: &QuotaCarry,
        err: &mut impl Write,
    ) -> crate::error::Result<Option<Limited>> {
        let entry = self.roster.iter().find(|entry| entry.slot == on.slot);
        let cell = on.seen.limit_notice.as_deref();
        let (Some(since), Some(cell), Some(entry)) = (state.limit_since, cell, entry) else {
            return Ok(None);
        };
        if crate::watchdog::blocked::kind_of(cell).is_some() {
            return Ok(None);
        }
        let now = on.seen.now_epoch;
        let observed = quota.last_observation.as_ref();
        let quoted = crate::autoreseat::leg::own_reset_spanned(observed, entry, pin, now)
            .filter(|(reset, _)| reset.at > now);
        let drawn = match bin {
            "claude" if cell.contains("weekly limit") => Some(LimitSpan::Weekly),
            "claude" if cell.contains("session limit") => Some(LimitSpan::FiveHours),
            _ => None,
        };
        let span = quoted
            .and_then(|(_, minutes)| LimitSpan::of_minutes(minutes?))
            .or(drawn);
        // A screen time counts only inside its own window, so it never names a far day.
        let at = quoted.map(|(reset, _)| reset.at).or_else(|| {
            let longest = i64::from(span? as u32) * 60 + 600;
            let since = Timestamp::from_epoch(since);
            let offset = self.zone_offset()?;
            let at = crate::orchestrator::idle::limit_reset(capture, bin, since, offset)?.epoch();
            (at > now && at - now <= longest).then_some(at)
        });
        if let Some(at) = at {
            let found = SeatReset { at, span };
            if recorded_reset(on.events, self.session, (on.slot, on.agent)) != Some(found) {
                let summary = format!("usage limit reset {}", Timestamp::from_epoch(at));
                let seat = (on.agent, on.slot);
                let reference = found.reference();
                self.journal().record_routed(
                    LIMIT_RESET_ACTION,
                    seat,
                    &reference,
                    &summary,
                    err,
                )?;
            }
        }
        let profile = self.seat_profile(on.slot);
        let asked = Seat {
            session: self.session,
            slot: on.slot,
            agent: on.agent,
            profile: &profile,
            orchestrator: self.meta_agent,
        };
        // ae promises a wake only where the quota reading names the time and nothing moves it.
        let wakes = quoted.is_some_and(|(reset, _)| {
            let moves = !matches!(eligible(&self.auto, &asked), Err(why) if why != Ineligible::Unmapped)
                && reset_wait(Some(reset), now).is_none();
            reset.short && self.knobs.undelivered_max > 0 && !moves
        });
        let next = if state.limit_armed.is_some() || on.seen.auto_continue {
            Next::Continues
        } else if wakes {
            Next::Wakes
        } else {
            Next::Act
        };
        let pool = super::login::source_of(entry).unwrap_or_else(|| format!("seat-{}", on.slot));
        Ok(Some(Limited {
            slot: on.slot.to_owned(),
            agent: on.agent.to_owned(),
            bin: bin.to_owned(),
            pool,
            span,
            at,
            since,
            next,
        }))
    }

    /// Tell the owner once for each account pool and window.
    pub(super) fn tell_limits(
        &self,
        limited: &[Limited],
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if limited.is_empty() {
            return Ok(());
        }
        let offset = self.zone_offset();
        let mut pools: BTreeMap<(&str, u32), Vec<&Limited>> = BTreeMap::new();
        for entry in &self.roster {
            if let Some(seat) = limited.iter().find(|seat| seat.slot == entry.slot) {
                let window = seat.span.map_or(0, |span| span as u32);
                pools.entry((&seat.pool, window)).or_default().push(seat);
            }
        }
        for ((pool, window), seats) in pools {
            let Some(first) = seats.first() else { continue };
            let at = seats.iter().filter_map(|seat| seat.at).max();
            let told = Told {
                prefix: format!("limit:{pool}/"),
                window,
                at: at.unwrap_or(0),
                since: seats.iter().map(|seat| seat.since).min().unwrap_or(now),
            };
            let names = |next: Option<Next>| {
                let chosen = seats
                    .iter()
                    .filter(|seat| next.is_none_or(|next| seat.next == next));
                let names = chosen.map(|seat| seat.agent.as_str());
                names.collect::<Vec<_>>().join(", ")
            };
            let stands = if seats.len() == 1 { "stands" } else { "stand" };
            let mut line = vec![format!(
                "@{}: {} {stands} at the {}.",
                self.session,
                names(None),
                phrase(first, at, offset, now)
            )];
            let mut step = |next, before: &str, after: &str| {
                let who = names(Some(next));
                if !who.is_empty() {
                    line.push(format!("{before}{who}{after}"));
                }
            };
            step(Next::Continues, "", ": the client continues by itself.");
            step(Next::Wakes, "ae wakes ", " after the reset.");
            let act = ": send a message after the reset, or ae reseat.";
            step(Next::Act, "You must act for ", act);
            self.journal()
                .tell_if(&told.reference(), &line.join(" "), err, |current| {
                    !told.covered(current.iter().filter(|row| told_of(row).is_some()), now)
                })?;
        }
        Ok(())
    }
}
