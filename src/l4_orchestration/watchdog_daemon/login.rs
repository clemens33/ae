//! The suspected expired login of each seat: the pair that opens an episode,
//! the evidence that ends one, and the one commit rule both go through.
//!
//! The readings and the fold are [`crate::watchdog::login`]'s. What is kept here
//! is one [`Watch`] per seat, in memory alone: a restarted watchdog needs a new
//! pair, and a standing episode is read from the journal, never from memory.
//!
//! THE COMMIT RULE. An onset, a release and a chat repair are each written only
//! under the session's LIFECYCLE lock, taken without waiting: the lock every
//! move holds from its last admission check until the new tool has started. A
//! move and an episode therefore never interleave: a move that won finds the
//! journal as it read it, and a watchdog that comes after it proves the seat's
//! start again and finds another one. A busy lock writes nothing, keeps the
//! evidence, and the next cycle tries again. Under the lock the start is proven
//! FRESH, not read from this cycle's process table, and the journal's own lock
//! holds the last look at the fold. Lifecycle, then events: the order every
//! lifecycle writer takes them in. The append may wait for the journal's lock
//! while the lifecycle lock is held, so another lifecycle writer waits at most
//! that long.

use std::fs::File;
use std::time::Duration;

use super::{Cycle, Event, Journal, Write, store, tmux, transport};
use crate::events::SessionKey;
use crate::hookstate::Class;
use crate::meta::RosterEntry;
use crate::watchdog::login::{self, Newest, Standing};

/// What one seat's login watch remembers between two cycles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Watch {
    /// The proven start of last cycle's read; every memory below is that
    /// start's.
    start: Option<String>,
    /// Last cycle's read showed the login row.
    candidate: bool,
    /// A running turn seen since, and the echo it stood under: what makes a
    /// later finished turn the seat's recovery.
    spinner: Option<Running>,
    /// The class of a failed turn that last cycle's record or session file named.
    reported: Option<Class>,
    /// The login row that a done turn left on the screen, as [`Sight::row`] names it: it opens
    /// no second episode. It is not stored: after a watchdog restart, or when the screen could not
    /// be read at the release, that row may tell the owner once more.
    spent: Option<(String, Option<String>, bool)>,
}

/// A running turn, by the newest echo in view of it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Running {
    echo: Option<String>,
}

impl Watch {
    /// Move to this cycle's `start`: another one, or none, drops everything the
    /// watch remembers of the last.
    fn at(&mut self, start: Option<&str>) {
        if start.is_none() || self.start.as_deref() != start {
            *self = Self {
                start: start.map(ToOwned::to_owned),
                spent: self.spent.take(),
                ..Self::default()
            };
        }
    }

    /// Keep the class that this cycle's record or file names, and say whether last cycle of the
    /// same start named it too.
    pub(super) fn reports(&mut self, start: Option<&str>, class: Option<Class>) -> bool {
        self.at(start);
        std::mem::replace(&mut self.reported, class) == class && class.is_some()
    }

    /// Whether `frame`, read on the watched start, is recovery evidence. A frame
    /// that cannot be read, a login row since the echo and a different echo drop
    /// the running turn it was following. A finished turn over a draft is none, and
    /// keeps that turn until the draft is gone.
    fn recovered(&mut self, frame: Option<&login::Transcript>) -> bool {
        let Some(frame) = frame.filter(|frame| !frame.login_after) else {
            self.spinner = None;
            return false;
        };
        if let Some(held) = &self.spinner
            && frame.echo.is_some()
            && frame.echo != held.echo
        {
            self.spinner = None;
        }
        match frame.newest {
            Newest::Done => !frame.drafted && (frame.answered() || self.spinner.is_some()),
            Newest::Spinner => {
                let held = self.spinner.take().and_then(|held| held.echo);
                let echo = frame.echo.clone().or(held);
                self.spinner = Some(Running { echo });
                false
            }
            Newest::Other => false,
        }
    }
}

/// One seat as this cycle read it.
pub(super) struct Sight<'a> {
    pub(super) slot: &'a str,
    pub(super) agent: &'a str,
    pub(super) pane: &'a str,
    /// The recorded binary.
    pub(super) tool: &'a str,
    /// This cycle's plain capture, when it was read.
    pub(super) capture: Option<&'a str>,
    /// The tool start this cycle's process table shows.
    pub(super) start: Option<&'a str>,
    /// This cycle's record or file names an expired login; `true` when last cycle's did too.
    pub(super) report: Option<bool>,
    /// The end of the newest turn that the record or the file names done, in ms.
    pub(super) ended: Option<u64>,
}

impl Sight<'_> {
    /// The login row that stands newest on the screen: this start, the newest echo in view and
    /// whether a login stands above that echo.
    fn row(&self) -> Option<(String, Option<String>, bool)> {
        let (start, text) = (self.start?, self.capture?);
        let frame =
            login::transcript(text, self.tool).filter(|_| login::candidate(text, self.tool))?;
        Some((start.to_owned(), frame.echo, frame.login_before))
    }
}

/// The evidence a release commits on.
enum Evidence<'a> {
    /// A finished turn, on this proven start.
    Turn(&'a str),
    /// The seat's recorded login source is another one than the onset's.
    Source(&'a str),
}

/// The digest the login source `entry` records is journaled as, when one is
/// proven: over its tool and its canonical path, which the journal never holds.
pub(super) fn source_of(entry: &RosterEntry) -> Option<String> {
    let found = crate::quota::recorded_identity(entry)?;
    let mut bytes = found.tool.as_str().as_bytes().to_vec();
    bytes.push(0);
    bytes.extend_from_slice(found.source.as_os_str().as_encoded_bytes());
    Some(login::source_word(&crate::install::sha256_hex(&bytes)))
}

impl Cycle<'_> {
    /// Watch one seat's login, and say whether a suspected expiry stands after
    /// it: what this cycle publishes, and what holds its automatic moves and nudge.
    pub(super) fn watch_login(
        &self,
        watch: &mut Watch,
        seat: &Sight<'_>,
        (events, key): (&[Event], SessionKey<'_>),
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        watch.at(seat.start);
        let Some(found) = login::standing(events, key, seat.slot, seat.agent) else {
            watch.spinner = None;
            return self.sight_login(watch, seat, key, err);
        };
        watch.candidate = false;
        let onset = u64::try_from(events[found.at].ts.epoch()).unwrap_or_default();
        let later = seat.ended.is_some_and(|at| at / 1000 > onset);
        if self.release_login(watch, seat, &found, (key, later), err)? {
            return Ok(false);
        }
        if !login::told(events, found.episode) {
            self.tell_login(seat, found.episode, key, err)?;
        }
        Ok(true)
    }

    /// The onset: the second consecutive sight of the row on one proven start.
    fn sight_login(
        &self,
        watch: &mut Watch,
        seat: &Sight<'_>,
        key: SessionKey<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let news = seat
            .row()
            .is_some_and(|row| watch.spent.as_ref() != Some(&row));
        let before = std::mem::replace(&mut watch.candidate, news);
        // A login that the record or the file named twice needs no row on the screen.
        let named = seat.report == Some(true);
        let Some(start) = seat.start.filter(|_| named || (before && watch.candidate)) else {
            return Ok(false);
        };
        // Tried before the styled read, so a busy lock costs no capture.
        let Some(held) = self.lifecycle_lock() else {
            return Ok(false);
        };
        watch.candidate = false;
        if self.proven(seat).as_deref() != Some(start) {
            return Ok(false);
        }
        if !named {
            let drawn = transport::capture_screen(self.server, seat.pane, tmux::Styling::Escapes);
            if !drawn.is_some_and(|text| login::confirmed(&text, seat.tool))
                || self.proven(seat).as_deref() != Some(start)
            {
                return Ok(false);
            }
        }
        // Its own identity, whatever the clock: two episodes of one start never
        // share a chat row or a release.
        let episode = format!("login:{start}:{}", crate::launch::generate_uuid());
        let source = self.recorded_source(seat.slot).unwrap_or_default();
        let line = self.journal().referring_line_with(
            login::SUSPECTED_ACTION,
            (seat.agent, seat.slot),
            &episode,
            "the seat's login may have expired (provisional)",
            &[(login::SOURCE_KEY, &source)],
        );
        let booked = self.append_login(&line, login::SUSPECTED_ACTION, err, |events| {
            login::standing(events, key, seat.slot, seat.agent).is_none()
        })?;
        if booked {
            self.append_chat(seat, &episode, key, err)?;
        }
        drop(held);
        Ok(booked)
    }

    /// Whether the episode `found` ended this cycle.
    fn release_login(
        &self,
        watch: &mut Watch,
        seat: &Sight<'_>,
        found: &Standing<'_>,
        (key, later): (SessionKey<'_>, bool),
        err: &mut impl Write,
    ) -> crate::error::Result<bool> {
        let frame = seat
            .capture
            .filter(|_| seat.start.is_some())
            .and_then(|text| login::transcript(text, seat.tool));
        let moved = found.source.filter(|onset| {
            self.roster
                .iter()
                .find(|entry| entry.slot == seat.slot)
                .and_then(source_of)
                .is_some_and(|now| now != *onset)
        });
        // While the record or file still names the login, no older turn on the screen is news.
        let recovered = (watch.recovered(frame.as_ref()) && seat.report.is_none()) || later;
        let evidence = match (moved, seat.start.filter(|_| recovered)) {
            (Some(onset), _) => Evidence::Source(onset),
            (None, Some(start)) => Evidence::Turn(start),
            (None, None) => return Ok(false),
        };
        let Some(held) = self.lifecycle_lock() else {
            return Ok(false);
        };
        let (stands, why) = match evidence {
            Evidence::Turn(start) => (
                self.proven(seat).as_deref() == Some(start),
                "a turn completed after the login row",
            ),
            Evidence::Source(onset) => (
                self.recorded_source(seat.slot)
                    .is_some_and(|now| now != onset),
                "the seat's recorded login source changed",
            ),
        };
        if !stands {
            return Ok(false);
        }
        let line = self.journal().referring_line_with(
            login::RELEASED_ACTION,
            (seat.agent, seat.slot),
            found.episode,
            why,
            &[],
        );
        let released = self.append_login(&line, login::RELEASED_ACTION, err, |events| {
            login::standing(events, key, seat.slot, seat.agent)
                .is_some_and(|now| now.episode == found.episode)
        })?;
        if released {
            watch.spinner = None;
            if later {
                watch.spent = seat.row();
            }
        }
        drop(held);
        Ok(released)
    }

    /// Repair the one chat row of a standing episode a write lost.
    fn tell_login(
        &self,
        seat: &Sight<'_>,
        episode: &str,
        key: SessionKey<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let Some(held) = self.lifecycle_lock() else {
            return Ok(());
        };
        self.append_chat(seat, episode, key, err)?;
        drop(held);
        Ok(())
    }

    /// Tell the human about `episode` once, and only while it stands: both are
    /// read in the hold that appends the row.
    fn append_chat(
        &self,
        seat: &Sight<'_>,
        episode: &str,
        key: SessionKey<'_>,
        err: &mut impl Write,
    ) -> crate::error::Result<()> {
        let text = login::message(seat.agent, seat.tool);
        self.journal().tell_if(episode, &text, err, |events| {
            login::standing(events, key, seat.slot, seat.agent)
                .is_some_and(|now| now.episode == episode)
                && !login::told(events, episode)
        })
    }

    /// Append `line` while the journal, read in the same hold, still owes it.
    /// A journal that cannot be read owes nothing.
    fn append_login(
        &self,
        line: &str,
        what: &str,
        err: &mut impl Write,
        owed: impl FnOnce(&[Event]) -> bool,
    ) -> crate::error::Result<bool> {
        let decided = store::open(self.meta_dir).append_event_decided(|source| {
            let events = login::ledger(source).map_err(Some)?;
            if owed(&events) {
                Ok(line.to_owned())
            } else {
                Err(None)
            }
        });
        let why = match decided {
            Ok(Ok(())) => return Ok(true),
            Ok(Err(None)) => return Ok(false),
            Ok(Err(Some(why))) => why,
            Err(why) => why.to_string(),
        };
        writeln!(err, "ae: watchdog: {what} not recorded: {why}")?;
        Ok(false)
    }

    pub(super) fn journal(&self) -> Journal<'_> {
        Journal {
            meta_dir: self.meta_dir,
            session: self.session,
        }
    }

    /// The session's lifecycle lock, when nobody holds it: every commit's first
    /// step, after the reads it is judged on.
    fn lifecycle_lock(&self) -> Option<File> {
        crate::read_gate("@login-commit");
        let sessions = self.meta_dir.parent()?;
        crate::lifecycle::lock_in(sessions, self.session, Duration::ZERO).ok()
    }

    /// The seat's tool start as its records and its pane prove it NOW.
    fn proven(&self, seat: &Sight<'_>) -> Option<String> {
        let asked = self.trust_seat(seat.slot, seat.pane, seat.tool);
        crate::autotrust::start(&asked)
            .ok()
            .map(|(_, proof)| proof.episode().to_owned())
    }

    /// The digest of the login source the meta records for `slot` now.
    fn recorded_source(&self, slot: &str) -> Option<String> {
        let meta = crate::session::read_meta(self.meta_dir).ok()?;
        source_of(meta.roster().iter().find(|entry| entry.slot == slot)?)
    }
}

#[cfg(test)]
mod tests {
    use super::{Newest, Watch, login::Transcript};

    fn frame(newest: Newest) -> Transcript {
        Transcript {
            echo: Some("❯ go on".to_owned()),
            login_before: false,
            login_after: false,
            newest,
            drafted: false,
        }
    }

    fn watching(newest: &Transcript) -> Watch {
        let mut watch = Watch::default();
        watch.at(Some("one"));
        assert!(!watch.recovered(Some(newest)));
        watch
    }

    #[test]
    fn a_finished_turn_counts_after_its_own_running_one_and_never_over_a_draft() {
        let running = frame(Newest::Spinner);
        let done = frame(Newest::Done);
        let drafted = Transcript {
            drafted: true,
            ..done.clone()
        };
        assert!(watching(&running).recovered(Some(&done)));
        let mut watch = watching(&running);
        assert!(!watch.recovered(Some(&drafted)));
        assert!(watch.recovered(Some(&done)), "the draft is gone");
        let mut alone = Watch::default();
        alone.at(Some("one"));
        assert!(!alone.recovered(Some(&done)), "no running turn was seen");
        let answered = Transcript {
            login_before: true,
            ..drafted
        };
        assert!(!alone.recovered(Some(&answered)));
    }

    #[test]
    fn everything_that_breaks_a_turn_drops_its_running_half() {
        let running = frame(Newest::Spinner);
        let done = frame(Newest::Done);
        let expired = Transcript {
            login_after: true,
            ..frame(Newest::Other)
        };
        let other = Transcript {
            echo: Some("❯ another".to_owned()),
            ..frame(Newest::Other)
        };
        for broken in [None, Some(&expired), Some(&other)] {
            let mut watch = watching(&running);
            assert!(!watch.recovered(broken), "{broken:?}");
            assert!(!watch.recovered(Some(&done)), "{broken:?}");
        }
        for start in [None, Some("two")] {
            let mut watch = watching(&running);
            watch.at(start);
            assert!(!watch.recovered(Some(&done)), "{start:?}");
        }
        // The same start and an echo that scrolled out keep it.
        let mut watch = watching(&running);
        watch.at(Some("one"));
        let scrolled = Transcript { echo: None, ..done };
        assert!(watch.recovered(Some(&scrolled)));
    }
}
