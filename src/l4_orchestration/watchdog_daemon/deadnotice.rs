//! A dead seat tells its spawner (#211) or its lead partner, and the human is
//! alerted once per death across daemon restarts.
//!
//! This module owns what the spawner is told on top of the human's alert:
//! whom (the roster member the seat's newest `spawn` record names, never the
//! seat itself), what (one line naming the seat and the observed state), how
//! often (three tries, a retry only for a refusal the send helper proves came
//! before the paste) and how the journal proves it was told once per death
//! episode, across a daemon restart. It also owns the journal half of the
//! human's dead latch: [`death_episode`] says whether the human's dead alert
//! already stands for the seat's current episode, so a restarted daemon never
//! alerts the same death twice.
//!
//! ONE function reads the episode: [`episode`] folds the journal records of the
//! seat, and the daemon's own records of this cycle, into the episode's key,
//! whether the spawner was told in it and whether the human was alerted in it.
//! The key changes exactly at a closer: a record the seat itself wrote (the
//! routing rule every reader shares, which never reads a record that speaks for
//! the daemon as a seat's), or a `dead-cleared`, `pane-back`, `spawn`, `reseat`
//! or `ae _run` start record (`conversation-*`) addressed to it. A
//! `dead-notice` is told for, and a dead `alert` alerts, the episode it
//! follows. The durable half (told, alerted) and the in-memory half (the
//! [`Standing`] below, the pane's `dead_latched`) both come from that fold, so
//! they cannot disagree.
//!
//! A death episode is the seat's whole stretch from its first sign of death to
//! the next closer, whichever way it dies: dropped to its shell, or its pane
//! gone, and either leg after the other. ONE [`Standing`] per seat
//! (`Carry::notices`) covers it, so a try the helper could not prove refused
//! is never repeated, and the three tries are spent once in all. The standing
//! remembers the key it was armed at: a closer since then, a positive reading
//! that the seat lives or the daemon's own clear of the latch starts the seat
//! over, and a closer that was already there never resets the budget again.
//!
//! The send helper books one `dead-notice` record per delivery (`ref` = the
//! dead seat's name, `target` = the spawner). Memory carries only the standing:
//! a restarted watchdog re-reads the journal and never repeats a told episode.
//! A `pane-back` this module writes when a told seat stands live again closes
//! the episode without retracting the human's pane-missing alert, which a
//! `dead-cleared` would.

use std::io::Write;

use super::{Acting, Carry, Cycle, Event, QuotaDelivery, in_lead_pair, read_events};
use crate::events::SessionKey;
use crate::meta::RosterEntry;
use crate::procs::Descendancy;

/// The journal action of one delivered notice, as the send helper books it.
pub(super) const ACTION: &str = "dead-notice";
/// The record of a told seat that stands live again: no alert meaning.
pub(super) const BACK_ACTION: &str = "pane-back";
/// Tries one episode's notice gets, the first included.
const TRIES: u8 = 3;

/// The human's dead alert for a seat that dropped to its shell.
pub(super) const SHELL_ALERT: &str = "agent process dead — dropped to shell";
/// The human's dead alert for a roster seat whose pane left the session.
pub(super) const MISSING_ALERT: &str = "pane missing — agent no longer visible in session";

/// How a seat was seen to die: the leg of its death episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Death {
    /// The agent process exited and the pane fell back to its shell.
    Shell,
    /// The pane left the session.
    PaneGone,
}

impl Death {
    /// The observed state, in the words the notice quotes.
    const fn state(self) -> &'static str {
        match self {
            Self::Shell => "process dropped to shell",
            Self::PaneGone => "pane gone",
        }
    }

    /// The leg of a human dead alert, by the summary the watchdog wrote it
    /// with; `None` for any other record.
    fn of_alert(event: &Event) -> Option<Self> {
        if event.action != "alert" {
            return None;
        }
        match event.summary.as_deref()? {
            SHELL_ALERT => Some(Self::Shell),
            MISSING_ALERT => Some(Self::PaneGone),
            _ => None,
        }
    }
}

/// What the journal holds of the human's dead alert in a seat's current death
/// episode, as [`crate::watchdog_daemon::Activity`] carries it into the
/// accounting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeathEpisode {
    /// Not read: the accounting keeps its memory-only latch and the clear by
    /// the cycle's outstanding alert, exactly as before the journal half.
    #[default]
    Unread,
    /// The human was alerted in the current episode, first on this leg.
    Open(Death),
    /// No dead alert follows the seat's newest closer.
    Closed,
}

/// Where one seat's death-episode notice stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Notice {
    /// Nothing booked: no death seen, or the seat lives again.
    #[default]
    Idle,
    /// Owed to the spawner; `attempts` tries are spent.
    Owed { attempts: u8 },
    /// Delivered, judged not owed, or given up: nothing more this episode.
    Settled,
}

/// One seat's notice in this daemon's memory: where it stands, and the key of
/// the episode it stands for. Only [`Notice::Idle`] has no episode, and it
/// carries no key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Standing {
    notice: Notice,
    key: usize,
}

impl Standing {
    /// The standing at an episode key: a closer that landed since it was armed
    /// ended that episode, so the seat starts over.
    const fn at(self, key: usize) -> Self {
        if matches!(self.notice, Notice::Idle) || self.key == key {
            self
        } else {
            Self {
                notice: Notice::Idle,
                key: 0,
            }
        }
    }

    /// An idle standing armed at this key; every other one is kept.
    const fn armed(self, key: usize) -> Self {
        match self.notice {
            Notice::Idle => Self {
                notice: Notice::Owed { attempts: 0 },
                key,
            },
            _ => self,
        }
    }

    /// The same episode after a try.
    const fn then(self, notice: Notice) -> Self {
        Self { notice, ..self }
    }

    /// A standing owing the notice with `attempts` tries spent, at `key`.
    #[cfg(test)]
    pub(super) const fn owed(attempts: u8, key: usize) -> Self {
        Self {
            notice: Notice::Owed { attempts },
            key,
        }
    }

    /// A standing whose notice is over, at `key`.
    #[cfg(test)]
    pub(super) const fn settled(key: usize) -> Self {
        Self {
            notice: Notice::Settled,
            key,
        }
    }
}

/// What one cycle saw of a live pane's seat.
pub(super) struct Reading<'a> {
    /// The death latch before this cycle's booking: the carried latch or the
    /// journal's standing dead alert.
    pub(super) was_latched: bool,
    /// The death latch after it.
    pub(super) latched: bool,
    /// The cycle booked its own closer for the seat (`dead-cleared`, or
    /// `pane-back` for a pane-gone death): a record the events the cycle read
    /// at its start do not hold, and which a same-cycle re-latch hides behind
    /// both latch readings.
    pub(super) cleared: bool,
    /// The pane's foreground command.
    pub(super) command: &'a str,
}

/// The one line the spawner reads.
fn text(worker: &str, death: Death) -> String {
    format!("worker {worker} is DEAD — {}", death.state())
}

/// The roster member to tell: the actor of the newest `spawn` addressed to the
/// seat, when it still holds a seat of its own. A human, a console, a retired
/// or unknown spawner and the seat itself are nobody.
#[cfg(test)]
fn recipient<'a>(
    events: &'a [Event],
    roster: &'a [RosterEntry],
    session: &str,
    seat: (&str, &str),
) -> Option<&'a str> {
    recipient_seat(events, roster, session, seat).map(|entry| entry.name.as_str())
}

/// [`recipient`]'s roster row: its slot names the seat the notice is decided for.
pub(super) fn recipient_seat<'a>(
    events: &'a [Event],
    roster: &'a [RosterEntry],
    session: &str,
    (slot, agent): (&str, &str),
) -> Option<&'a RosterEntry> {
    let by = crate::autoreseat::spawner(events, session, slot, agent)?;
    roster
        .iter()
        .find(|entry| entry.name == by && entry.slot != slot)
}

/// One seat's death episode as the journal holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Episode {
    /// How many closers the seat has had: it changes exactly at one.
    key: usize,
    /// A `dead-notice` for the seat follows the newest closer.
    told: bool,
    /// The leg of the first human dead alert for the seat after the newest
    /// closer.
    alerted: Option<Death>,
}

/// The seat's episode over `events`, the journal as it stands, the cycle's own
/// records included. The ONE rule of what ends an episode: the seat's own
/// record (the routing rule every reader shares: its key, or its display name
/// for a keyless legacy record, and never a record that speaks for the
/// daemon), or a retraction, return, spawn, reseat or start addressed to it.
/// The notice and the alert record are never closers.
fn episode(events: &[Event], session: SessionKey<'_>, (slot, agent): (&str, &str)) -> Episode {
    let mut seen = Episode::default();
    for event in events {
        if event.action == ACTION {
            seen.told |= event.reference.as_deref() == Some(agent);
        } else if closes(event, session, slot, agent) {
            seen = Episode {
                key: seen.key + 1,
                told: false,
                alerted: None,
            };
        } else if seen.alerted.is_none()
            && crate::watchdog::event_is_addressed_to_in(event, session, slot, agent)
        {
            seen.alerted = Death::of_alert(event);
        }
    }
    seen
}

/// Whether the record ends a death episode of the seat. An `ae _run` start
/// record (`conversation-*`, damaged or not) addressed to the seat is a new
/// incarnation starting, so it ends the episode too: a session resume or a
/// re-run in place writes no other record the seat's death could end at.
fn closes(event: &Event, session: SessionKey<'_>, slot: &str, agent: &str) -> bool {
    crate::watchdog::event_is_actor_in(event, session, slot, agent)
        || (crate::watchdog::event_is_addressed_to_in(event, session, slot, agent)
            && (matches!(
                event.action.as_str(),
                "dead-cleared" | BACK_ACTION | "spawn" | crate::reseat::RESEAT_ACTION
            ) || crate::conversation::decode(event).is_some()))
}

/// Whether a watchdog record belongs to the dead latch and is therefore routed
/// to the seat's slot: a dead alert of either leg, `dead-cleared` or
/// `pane-back`. Every other watchdog record keeps its keyless line.
pub(super) fn routes_to_slot(action: &str, summary: &str) -> bool {
    match action {
        "dead-cleared" | BACK_ACTION => true,
        "alert" => matches!(summary, SHELL_ALERT | MISSING_ALERT),
        _ => false,
    }
}

/// The journal half of the human's dead latch for the seat: whether a dead
/// alert already stands in its current episode, and on which leg it was
/// raised. `events` must hold the records this cycle already wrote.
pub(super) fn death_episode(
    events: &[Event],
    session: SessionKey<'_>,
    seat: (&str, &str),
) -> DeathEpisode {
    episode(events, session, seat)
        .alerted
        .map_or(DeathEpisode::Closed, DeathEpisode::Open)
}

/// Whether the journal holds a notice for the seat at all, which is the cheap
/// question that decides if its episode is worth folding.
fn notified(events: &[Event], agent: &str) -> bool {
    events
        .iter()
        .any(|event| event.action == ACTION && event.reference.as_deref() == Some(agent))
}

/// A POSITIVE reading that the seat lives: not dead, and either its harness is
/// seen under the pane or its foreground command is no shell. A probe gap on a
/// shell is no evidence of life.
fn alive(is_dead: bool, command: &str, descendancy: Descendancy) -> bool {
    !is_dead
        && (matches!(descendancy, Descendancy::Present)
            || !crate::watchdog::command_is_shell(command))
}

/// What one cycle's reading of the pane leaves of the seat's standing, before
/// any try, at episode key `key`. A closer the journal holds since the
/// standing was armed ends its episode first. A seat latched dead then arms an
/// idle standing and keeps every other; the daemon's own clear of the latch,
/// or a positive reading that the seat lives, ends the episode; any other
/// reading (a launch grace, a probe gap) leaves it as it was.
const fn after_reading(
    held: Standing,
    (was_latched, latched, lives): (bool, bool, bool),
    key: usize,
) -> Standing {
    let held = held.at(key);
    if latched {
        held.armed(key)
    } else if was_latched || lives {
        Standing {
            notice: Notice::Idle,
            key: 0,
        }
    } else {
        held
    }
}

/// What one try leaves: the new standing and, when the notice is lost, why.
fn after(delivery: QuotaDelivery, spent: u8) -> (Notice, Option<&'static str>) {
    match delivery {
        QuotaDelivery::Delivered => (Notice::Settled, None),
        QuotaDelivery::Retryable if spent + 1 < TRIES => (
            Notice::Owed {
                attempts: spent + 1,
            },
            None,
        ),
        QuotaDelivery::Retryable => (
            Notice::Settled,
            Some("refused before the paste on every try"),
        ),
        QuotaDelivery::Uncertain => (
            Notice::Settled,
            Some("not proven refused before the paste, so never retried"),
        ),
    }
}

/// The tries the standing has spent.
const fn spent(notice: Notice) -> u8 {
    match notice {
        Notice::Owed { attempts } => attempts,
        Notice::Idle | Notice::Settled => 0,
    }
}

impl Cycle<'_> {
    /// One owner row per stretch without a lead. The same closers as the
    /// seat notices rearm the pair, even across a watchdog restart.
    pub(super) fn dead_owner(
        &self,
        carry: &mut Carry,
        live: &[String],
        (events, key): (&[Event], SessionKey<'_>),
        clock: crate::watchdog::CycleClock,
    ) {
        const RECEIPT: &str = "dead-owner-notice";
        let member = |r: &&RosterEntry| in_lead_pair(&r.slot, self.lead_pair);
        let leads: Vec<_> = self.roster.iter().filter(member).collect();
        let Some(main) = leads.iter().find(|r| r.slot == crate::watchdog::MAIN_SLOT) else {
            return;
        };
        let missing = |r: &RosterEntry| !live.contains(&r.name);
        let moving = |r: &&RosterEntry| {
            let seat = (self.session, r.slot.as_str(), r.name.as_str());
            crate::autoreseat::in_flight(&self.auto, events, seat, clock.wall)
                || crate::autoreseat::headroom_in_flight(&self.auto, events, seat, clock.wall)
                || crate::autoreseat::return_in_flight(&self.auto, events, seat, clock.wall)
        };
        if leads.len() != 1 + usize::from(self.lead_pair)
            || leads.iter().filter(|r| missing(r)).any(moving)
        {
            carry.lead_loss = None;
            return;
        }
        let start = events
            .iter()
            .rposition(|e| leads.iter().any(|r| closes(e, key, &r.slot, &r.name)))
            .map_or(0, |i| i + 1);
        let booked = |e: &Event| e.actor == super::ACTOR && e.action == RECEIPT;
        if events[start..].iter().any(booked) {
            carry.lead_receipt = None;
            return;
        }
        let receipt = |row: &str| self.journal().append_referring(RECEIPT, ("", ""), "", row);
        if let Some((episode, row)) = &carry.lead_receipt
            && *episode == start
        {
            let _ = receipt(row);
            return;
        }
        let (episode, since) = carry.lead_loss.get_or_insert((start, clock.mono));
        if *episode != start {
            (*episode, *since) = (start, clock.mono);
        }
        if carry.settle > 0 || clock.mono.duration_since(*since).as_secs() < 900 {
            return;
        }
        let Some(home) = crate::inventory::Roots::home_of(self.meta_dir) else {
            return;
        };
        let s = self.session;
        let Some(target) = crate::restore::notice_target(home, std::iter::once(s)) else {
            return;
        };
        let names: Vec<_> = leads.iter().map(|r| r.name.as_str()).collect();
        let repair = if missing(main) {
            format!("pane missing. Run ae stop {s} then ae {s}")
        } else {
            format!("at shell. Run ae @{s} relaunch {}", main.name)
        };
        let offer = if target == s {
            String::new()
        } else {
            format!("\nOr answer here: stop {s} and resume it")
        };
        let names = names.join(", ");
        let row = format!("{s} has had no working lead for 15 minutes. {names}: {repair}{offer}");
        let dir = crate::inventory::Roots::under(home).sessions().join(target);
        let ts = crate::time::Timestamp::now();
        let record = crate::tracked::chat_line_for(ts, "ae:dead-lead", "", "", &row);
        if crate::store::open(&dir).append_event(&record).is_ok() && receipt(&row).is_err() {
            carry.lead_receipt = Some((start, row));
        }
    }

    /// One pane's step of the death notice, after its effects are applied:
    /// the standing follows the reading and the journal, a seat latched dead is
    /// told (the wake settle holds the paste, and the owed standing keeps it
    /// for the first free cycle), and a told seat that stands live again books
    /// `pane-back`. `held` is (settling, the seat's standing).
    pub(super) fn notice_step(
        &self,
        on: &Acting<'_>,
        reading: &Reading<'_>,
        held: (bool, &mut Standing),
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let (settling, standing) = held;
        let lives = alive(on.seen.is_dead, reading.command, on.seen.descendancy);
        let seat = (on.slot, on.agent);
        // The records this cycle wrote for the seat are in the journal now.
        let fresh;
        let events = if reading.cleared {
            fresh = read_events(self.meta_dir);
            fresh.as_slice()
        } else {
            on.events
        };
        let back = lives && !reading.was_latched && notified(events, on.agent);
        let episode = if reading.latched || standing.notice != Notice::Idle || back {
            let id = crate::meta::session_id_in(self.meta_dir);
            episode(events, SessionKey::new(self.session, &id), seat)
        } else {
            Episode::default()
        };
        let latch = (reading.was_latched, reading.latched, lives);
        *standing = after_reading(*standing, latch, episode.key);
        if reading.latched {
            if !settling && matches!(standing.notice, Notice::Owed { .. }) {
                let tried = (Death::Shell, spent(standing.notice));
                let next = self.tell_spawner(seat, events, episode.told, tried, err)?;
                *standing = standing.then(next);
            }
            return Ok(());
        }
        // A latch the daemon itself clears books its own `dead-cleared`.
        if back && episode.told {
            self.emit_at(
                BACK_ACTION,
                (on.agent, on.slot),
                "seat live again — a new death is told again",
                err,
            )?;
        }
        Ok(())
    }

    /// Tell a missing roster seat's spawner on the seat's one standing: the
    /// human's pane-missing alert is untouched and is booked before this runs.
    /// `events` is the journal as of this sweep, which holds the cycle's own
    /// earlier records.
    pub(super) fn tell_missing(
        &self,
        entry: &RosterEntry,
        standing: &mut Standing,
        events: &[Event],
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let seat = (entry.slot.as_str(), entry.name.as_str());
        let id = crate::meta::session_id_in(self.meta_dir);
        let episode = episode(events, SessionKey::new(self.session, &id), seat);
        *standing = standing.at(episode.key).armed(episode.key);
        if standing.notice == Notice::Settled {
            return Ok(());
        }
        let tried = (Death::PaneGone, spent(standing.notice));
        let next = self.tell_spawner(seat, events, episode.told, tried, err)?;
        *standing = standing.then(next);
        Ok(())
    }

    /// One try for the seat: the standing it leaves. Nobody to tell, or an
    /// episode the journal holds as told, settles it without a paste.
    fn tell_spawner(
        &self,
        seat: (&str, &str),
        events: &[Event],
        told: bool,
        (death, tried): (Death, u8),
        err: &mut impl Write,
    ) -> crate::error::Result<Notice> {
        let lead = in_lead_pair(seat.0, self.lead_pair);
        let partner =
            |r: &&RosterEntry| lead && r.slot != seat.0 && in_lead_pair(&r.slot, self.lead_pair);
        let recipient = recipient_seat(events, &self.roster, self.session, seat)
            .or_else(|| self.roster.iter().find(partner));
        let Some(to) = recipient else {
            return Ok(Notice::Settled);
        };
        if told {
            return Ok(Notice::Settled);
        }
        let line = if lead {
            format!("lead {} is DEAD — {}", seat.1, death.state())
        } else {
            text(seat.1, death)
        };
        let (to, at) = (to.name.as_str(), to.slot.as_str());
        let delivery = self.deliver(to, &line, ACTION, &line, Some(seat.1), Some(at));
        let (next, lost) = after(super::quota_delivery(&delivery), tried);
        if let Some(why) = lost {
            writeln!(
                err,
                "ae: watchdog: {}: {to} not told the seat is dead: {why}",
                seat.1
            )?;
        }
        Ok(next)
    }
}

#[cfg(test)]
#[path = "deadnotice_tests.rs"]
mod tests;
