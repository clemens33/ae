//! A usage limit told: reset rows, the owner's line, waiting seats. No screen text goes out.

use super::owed::settles;
use super::{ACTOR, Acting, Cycle, Event, PaneState, QuotaCarry, Timestamp, Write, told_of};
use crate::autoreseat::leg::stays_told;
use crate::autoreseat::{Ineligible, Outcome, Seat, eligible, episode, reset_wait};
use crate::events::{Identity, SessionKey};
use crate::meta::RosterEntry;
use crate::watchdog::event_is_addressed_to_in as addressed;
use crate::watchdog::limit_reset::{LIMIT_CLEARED, LIMIT_WAITING_ACTION};
use crate::watchdog::{
    LIMIT_PROBE_ACTION, LIMIT_RESET_ACTION, LimitSpan, SeatReset, limit_reset_of, reset_words,
};

/// Two readings of one window's reset lie closer than this.
const SAME_RESET_SECS: u64 = 600;
/// How long the line waits for the move's verdict, and after the probe's due time or try.
const HOLD_SECS: i64 = 120;

/// What follows a reset, as the words around the names of the seats it holds for.
type Step = (&'static str, &'static str);
const CONTINUES: Step = ("", ": the client continues by itself.");
const WAKES: Step = ("ae wakes ", " after the reset.");
const ACT: Step = (
    "You must act for ",
    ": send a message after the reset, or ae reseat.",
);

/// A seat at its usage limit, as this cycle read it.
pub(super) struct Limited {
    slot: String,
    agent: String,
    bin: String,
    /// See [`pool_of`].
    pool: String,
    span: Option<LimitSpan>,
    at: Option<i64>,
    since: i64,
    next: Step,
    /// The automatic move judges this seat.
    moves: bool,
    /// The orchestrator's live tool start, and until when its probe holds the line.
    start: Option<String>,
    probe_until: i64,
}

impl Limited {
    /// Same account, window and reset; an unknown time goes with any.
    fn shares(&self, other: &Self) -> bool {
        let times = self.at.zip(other.at);
        let near = times.is_none_or(|(one, two)| one.abs_diff(two) <= SAME_RESET_SECS);
        near && self.pool == other.pool && self.span == other.span
    }
}

/// The account's login source, else the seat itself.
fn pool_of(entry: &RosterEntry) -> String {
    super::login::source_of(entry).unwrap_or_else(|| format!("seat-{}", entry.slot))
}

/// What a line about one pool and reset is booked under: `limit:<pool>/<window>/<reset>`.
struct Told<'a> {
    prefix: String,
    window: u32,
    at: i64,
    since: i64,
    /// Whether the watchdog wrote the row about a seat of this pool.
    member: &'a dyn Fn(&Event) -> bool,
}

impl Told<'_> {
    fn reference(&self) -> String {
        format!("{}{}/{}", self.prefix, self.window, self.at)
    }

    /// Whether a `receipt` in `rows` covers this reset. One booked without a time stands for the
    /// first reset of its window the pool learned before a seat cleared, else for its own latch.
    fn covered(&self, rows: &[Event], receipt: impl Fn(&Event) -> bool, now: i64) -> bool {
        rows.iter().enumerate().any(|(index, row)| {
            let key = row.reference.as_deref().filter(|_| receipt(row));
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
            let later = &rows[index + 1..];
            let cleared = later.iter().position(|row| {
                row.summary.as_deref() == Some(LIMIT_CLEARED) && (self.member)(row)
            });
            let until = &later[..cleared.unwrap_or(later.len())];
            let mine = |row: &&Event| row.action == LIMIT_RESET_ACTION && (self.member)(row);
            let resets = until
                .iter()
                .filter(mine)
                .filter_map(|row| row.reference.as_deref());
            let learned = resets
                .filter_map(SeatReset::parse)
                .find(|reset| window == 0 || reset.span.is_none_or(|span| span as u32 == window));
            match (at > 0).then_some(at).or(learned.map(|reset| reset.at)) {
                Some(old) if self.at > 0 => old.abs_diff(self.at) <= SAME_RESET_SECS,
                _ if at == 0 && cleared.is_none() && self.since <= row.ts.epoch() + 60 => true,
                Some(old) => self.since < old,
                None => now - row.ts.epoch() < i64::from(self.window.max(300)) * 60 + 600,
            }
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
    let span = seat.span.map_or("", LimitSpan::words);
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
        // A screen time counts only inside its window, or the longest one where none is named.
        let at = quoted.map(|(reset, _)| reset.at).or_else(|| {
            let longest = i64::from(span.unwrap_or(LimitSpan::Weekly) as u32) * 60 + 600;
            let since = Timestamp::from_epoch(since);
            let offset = self.zone_offset()?;
            let at = crate::orchestrator::idle::limit_reset(capture, bin, since, offset)?.epoch();
            (at > now && at - now <= longest).then_some(at)
        });
        if let Some(at) = at {
            let found = SeatReset { at, span };
            if limit_reset_of(on.events, self.session, (on.slot, on.agent), 0) != Some(found) {
                let summary = format!("usage limit reset {}", Timestamp::from_epoch(at));
                let (journal, key) = (self.journal(), found.reference());
                let seat = (on.agent, on.slot);
                journal.record_routed(LIMIT_RESET_ACTION, seat, &key, &summary, err)?;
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
        let moves = !matches!(eligible(&self.auto, &asked), Err(why) if why != Ineligible::Unmapped)
            && reset_wait(quoted.map(|(reset, _)| reset), now).is_none();
        let wakes = quoted
            .is_some_and(|(reset, _)| reset.short && self.knobs.undelivered_max > 0 && !moves);
        // The orchestrator's probe is due on a new start with no turn yet, then asks.
        let start = on.seen.start.clone();
        let start = start.filter(|_| on.seen.sweep.is_some() && self.knobs.sweep.enabled());
        let tried = on.seen.limit_probed.max(state.probe_sent).unwrap_or(0);
        let fresh = |at| state.probe_last_busy.is_none_or(|busy| busy < at);
        let began = on.seen.limit_started.filter(|_| start.is_some());
        let probed = began.filter(|&at| tried >= at || fresh(at));
        let probe_until = probed.map_or(0, |at| tried.max(at + HOLD_SECS) + HOLD_SECS);
        let next = if state.limit_armed.is_some() || on.seen.auto_continue {
            CONTINUES
        } else if wakes {
            WAKES
        } else {
            ACT
        };
        Ok(Some(Limited {
            slot: on.slot.to_owned(),
            agent: on.agent.to_owned(),
            bin: bin.to_owned(),
            pool: pool_of(entry),
            span,
            at,
            since,
            next,
            moves,
            start,
            probe_until,
        }))
    }

    /// Tell the owner once for each account pool and reset, then each seat that waits.
    pub(super) fn tell_limits(
        &self,
        limited: &[Limited],
        live: &[String],
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        if limited.is_empty() {
            return Ok(());
        }
        let offset = self.zone_offset();
        let events = super::read_events(self.meta_dir);
        let id = crate::meta::session_id_in(self.meta_dir);
        let key = SessionKey::new(self.session, &id);
        let mut groups: Vec<Vec<&Limited>> = Vec::new();
        let mine = |entry: &RosterEntry| limited.iter().find(|seat| seat.slot == entry.slot);
        for seat in self.roster.iter().filter_map(mine) {
            let near = |group: &Vec<&Limited>| group.iter().all(|other| seat.shares(other));
            match groups.iter().position(near) {
                Some(index) => groups[index].push(seat),
                None => groups.push(vec![seat]),
            }
        }
        for seats in groups {
            let Some(first) = seats.first() else { continue };
            let pool = &first.pool;
            let of_pool = self.roster.iter().filter(|entry| pool_of(entry) == *pool);
            let members: Vec<_> = of_pool.collect();
            let member = |row: &Event| {
                let about = |entry: &&RosterEntry| addressed(row, key, &entry.slot, &entry.name);
                row.actor == ACTOR && members.iter().any(about)
            };
            let at = seats.iter().filter_map(|seat| seat.at).max();
            let told = Told {
                prefix: format!("limit:{pool}/"),
                window: first.span.map_or(0, |span| span as u32),
                at: at.unwrap_or(0),
                since: seats.iter().map(|seat| seat.since).min().unwrap_or(now),
                member: &member,
            };
            // A line of the move or of the probe speaks for its seat; the rest may be news.
            let mut news = seats.clone();
            news.retain(|seat| !self.spoken(seat, &events));
            let judged = news.iter().filter(|seat| seat.moves);
            let first_sight = judged.map(|seat| seat.since).min();
            let verdict_due = first_sight.is_some_and(|at| now < at + HOLD_SECS);
            if verdict_due || news.iter().any(|seat| now < seat.probe_until) {
                continue;
            }
            let names = |next: Option<Step>| {
                let chosen = news
                    .iter()
                    .filter(|seat| next.is_none_or(|next| seat.next == next));
                let names = chosen.map(|seat| seat.agent.as_str());
                names.collect::<Vec<_>>().join(", ")
            };
            let stands = if news.len() == 1 { "stands" } else { "stand" };
            let phrase = phrase(first, at, offset, now);
            let all = names(None);
            let mut said = vec![format!(
                "@{}: {all} {stands} at the {phrase}.",
                self.session
            )];
            for step in [CONTINUES, WAKES, ACT] {
                let who = names(Some(step));
                if !who.is_empty() {
                    said.push(format!("{}{who}{}", step.0, step.1));
                }
            }
            if !news.is_empty() {
                self.journal()
                    .tell_if(&told.reference(), &said.join(" "), err, |current| {
                        !told.covered(current, |row| told_of(row).is_some(), now)
                    })?;
            }
            // A turn's own reference, so that the owner line is never read as its receipt.
            let turn = Told {
                prefix: format!("limit:turn:{pool}/"),
                ..told
            };
            // No turn about a seat that the move has moved meanwhile.
            let mut stuck = seats.clone();
            stuck.retain(|seat| {
                let open = episode(&events, self.session, &seat.slot, &seat.agent);
                open.is_none_or(|open| open.terminal != Some(Outcome::Done))
            });
            self.waiting_turns(&turn, &phrase, &stuck, (&events, live, key), now, err)?;
        }
        Ok(())
    }

    /// Whether the move or the probe already told the owner about this seat's limit.
    fn spoken(&self, seat: &Limited, events: &[Event]) -> bool {
        let open = episode(events, self.session, &seat.slot, &seat.agent);
        let key = open.map(|open| open.reference().to_owned());
        // A bare episode is the line that keeps the orchestrator, and only its main has one.
        let main = self.meta_agent && seat.slot == "main";
        let stays = key
            .as_deref()
            .is_some_and(|key| main && stays_told(events, key));
        let own = key.map(|key| format!("reseat:{}:{key}:", seat.slot));
        // An unconfirmed probe speaks for the latch it was sent on, not for a later limit.
        let start = seat.start.as_ref();
        let probe = start.map(|start| format!("{LIMIT_PROBE_ACTION}-unconfirmed:{start}:"));
        stays
            || events.iter().any(|row| {
                let told = told_of(row).unwrap_or_default();
                let probed = probe.as_ref().filter(|_| row.ts.epoch() >= seat.since);
                own.as_ref().is_some_and(|line| told.starts_with(line))
                    || probed.is_some_and(|line| told.starts_with(line))
            })
    }

    /// One turn to each live seat that is not itself limited and has an open request to a seat
    /// of this pool.
    fn waiting_turns(
        &self,
        told: &Told,
        phrase: &str,
        seats: &[&Limited],
        (events, live, key): (&[Event], &[String], SessionKey<'_>),
        now: i64,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let session = self.session;
        let open = crate::session::open_requests(events, key);
        for waiter in self.roster.iter().filter(|seat| {
            live.contains(&seat.name) && episode(events, session, &seat.slot, &seat.name).is_none()
        }) {
            let asked = |row: &&Event| match row.actor_identity() {
                Identity::Display(name) => name == waiter.name,
                asker => asker.matches(key.seat(&waiter.slot)),
            };
            let turn = seats.iter().filter_map(|seat| {
                let (slot, agent) = (&seat.slot, &seat.agent);
                let ids = open.iter().copied().filter(&asked);
                let ids = ids.filter(|row| addressed(row, key, slot, agent));
                let ids: Vec<_> = ids.filter_map(|row| row.reference.as_deref()).collect();
                let ids = ids.join(", ");
                (!ids.is_empty()).then(|| {
                    format!(
                        "{agent} stopped at its {phrase}. Waiting on it: {ids}. \
                         ae reseat {session} {agent} --using <profile> can move it."
                    )
                })
            });
            let turn = turn.collect::<Vec<_>>().join(" ");
            let ours = |row: &Event| {
                let mine = row.actor == ACTOR && settles(row, LIMIT_WAITING_ACTION);
                mine && addressed(row, key, &waiter.slot, &waiter.name)
            };
            if !turn.is_empty() && !told.covered(events, ours, now) {
                let seat = (waiter.name.as_str(), waiter.slot.as_str());
                self.pay_notice(seat, &turn, LIMIT_WAITING_ACTION, &told.reference(), err)?;
            }
        }
        Ok(())
    }
}
