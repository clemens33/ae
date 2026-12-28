//! One poll cycle: the holds and halts that gate every call, the failure
//! policy, recovered and owed Chat carries, owed posts and the scan.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::store::{Effect, HaltRow, Pinned, Post, Record, Streak, origin, parse_halt, read_with};
use super::{Crash, Cycle, Effects, Notice, Step, Stop, Worker, texts};
use crate::teams::{Failure, FailureKind, Halt};
use crate::telegram::inbound::{Knobs, Refusal, Submitted};
use crate::telegram::routing::{Target, World};

/// How far behind the persisted clock `now` may run before ingress holds.
const CLOCK_SLACK: i64 = 60;
/// How long a connect or slow-gateway streak runs before it is told.
const STREAK_SECS: i64 = 600;
/// How often a halted auth is re-proved.
const AUTH_RETRY_SECS: i64 = 600;
/// The horizon never reaches further back than one day.
const DAY_SECS: i64 = 86_400;
/// Nor before ten minutes ahead of the process start.
const START_SLACK: i64 = 600;

/// The longest backoff after a failed call, in seconds.
const BACKOFF_MAX: u64 = 60;

/// The kind of one gateway call, for the halts that hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Call {
    Profile,
    List,
    Send,
}

/// What one cycle reads beside the worker's own state.
#[derive(Clone, Copy)]
pub(super) struct Ctx<'a> {
    pub(super) now: i64,
    /// The horizon, epoch seconds.
    pub(super) horizon: i64,
    pub(super) world: &'a dyn World,
    pub(super) effects: &'a dyn Effects,
}

impl Ctx<'_> {
    /// The horizon in created microseconds.
    pub(super) const fn floor(&self) -> i64 {
        self.horizon.saturating_mul(1_000_000)
    }
}

impl Worker {
    /// One poll cycle at `now`.
    pub fn cycle(&mut self, now: i64, world: &dyn World, effects: &dyn Effects) -> Cycle {
        self.cycle_as(now, world, effects, true)
    }

    /// The proof cycle of an open episode at `now`, between two inbound
    /// cycles: everything a cycle does but the carries and lists, so the
    /// profile check is the proof. Nothing runs while no episode is open.
    pub fn proof_cycle(&mut self, now: i64, world: &dyn World, effects: &dyn Effects) -> Cycle {
        if self.halt.reach.is_none() {
            return Cycle::default();
        }
        self.cycle_as(now, world, effects, false)
    }

    /// A cycle at `now`; `list` says whether ingress may run.
    fn cycle_as(
        &mut self,
        now: i64,
        world: &dyn World,
        effects: &dyn Effects,
        list: bool,
    ) -> Cycle {
        let mut out = Cycle::default();
        if self.dead {
            return out;
        }
        self.lost_at = None;
        let _ = self.run(now, (world, effects), list, &mut out);
        // The failure tick of an open episode moves its local row once.
        if !self.dead && self.lost_at == Some(now) {
            let _ = self.outage_tick(now, world, effects, &mut out);
        }
        if let Some((_, told)) = &mut self.unwritten
            && !*told
        {
            *told = true;
            self.notice(Notice::SentIdsUnwritten, now, &mut out);
        }
        let rate = self.halt.not_before.map_or(0, |at| at.saturating_sub(now));
        let rate = u64::try_from(rate).unwrap_or(0);
        let wait = if rate > 0 {
            rate
        } else if self.backoff > 0 {
            self.backoff
        } else {
            self.client.settings().poll_secs()
        };
        out.retry_after = Duration::from_secs(wait.max(1));
        out
    }

    fn run(
        &mut self,
        now: i64,
        (world, effects): (&dyn World, &dyn Effects),
        list: bool,
        out: &mut Cycle,
    ) -> Step {
        self.reload_halt()?;
        self.judge_recovered(effects)?;
        // Whatever holds the calls below, a delivering local row is proved.
        self.prove_delivering(now, effects, out)?;
        self.flush_unwritten()?;
        let clock = self.clock_hold(now, out)?;
        let horizon = self.horizon(now);
        if self.halt.not_before.is_some_and(|at| now < at) {
            return Ok(());
        }
        if self.halt.not_before.take().is_some() {
            self.save_halt()?;
        }
        if self.halted("target") || self.halted("account") {
            return Ok(());
        }
        self.auth_gate(now, effects, out)?;
        let cx = Ctx {
            now,
            horizon,
            world,
            effects,
        };
        // A clock behind the persisted one holds ingress only: carries and
        // lists. Owed posts still go out.
        let ingress = list && self.inbound && !clock;
        if !ingress {
            self.prove_reach(now, effects, out)?;
        }
        if ingress {
            self.retry_owed(cx, out)?;
        }
        let posting = self.post_owed(now, out)?;
        if ingress {
            self.scan_pages(cx, out)?;
            if posting {
                self.post_owed(now, out)?;
            }
        }
        Ok(())
    }

    /// The halt file is read before every call: whether a call of `call`'s
    /// kind may go out now.
    pub(super) fn gate(&mut self, now: i64, call: Call) -> Step<bool> {
        self.reload_halt()?;
        let all = self.unwritten.is_none()
            && self.halt.not_before.is_none_or(|at| now >= at)
            && !self.halted("target")
            && !self.halted("account");
        Ok(all
            && match call {
                Call::Profile => true,
                Call::List => !self.halted("auth"),
                Call::Send => !self.halted("auth") && !self.halted("send"),
            })
    }

    /// The halt file is read before every call: a halt set or cleared by the
    /// human holds at once.
    fn reload_halt(&mut self) -> Step {
        let Ok(state) = read_with(&self.paths.file("halt"), parse_halt) else {
            return Err(self.die());
        };
        self.halt = state.unwrap_or_default();
        Ok(())
    }

    /// A clock more than [`CLOCK_SLACK`] behind the persisted clock holds
    /// every call and every ingress carry, with one notice per hold.
    fn clock_hold(&mut self, now: i64, out: &mut Cycle) -> Step<bool> {
        if now < self.scan.last_now.saturating_sub(CLOCK_SLACK) {
            self.clock_held = true;
            if self.tell("clock") {
                self.save_halt()?;
                self.notice(Notice::ClockBack, now, out);
            }
            return Ok(true);
        }
        self.clock_held = false;
        if self.untell("clock") {
            self.save_halt()?;
        }
        self.scan.last_now = self.scan.last_now.max(now);
        Ok(false)
    }

    /// The horizon: never lowered, ten minutes before start, a day ago.
    fn horizon(&mut self, now: i64) -> i64 {
        let horizon = self
            .scan
            .horizon
            .max(self.started.saturating_sub(START_SLACK))
            .max(now.saturating_sub(DAY_SECS));
        self.scan.horizon = horizon;
        horizon
    }

    /// An auth halt allows one profile check every ten minutes, which clears
    /// it on a matching account.
    fn auth_gate(&mut self, now: i64, effects: &dyn Effects, out: &mut Cycle) -> Step {
        let Some(row) = self.halt.halts.iter_mut().find(|row| row.kind == "auth") else {
            return Ok(());
        };
        if now.saturating_sub(row.checked) < AUTH_RETRY_SECS {
            return Err(Stop::Calls);
        }
        row.checked = now;
        self.save_halt()?;
        if !self.gate(now, Call::Profile)? {
            return Err(Stop::Calls);
        }
        match self.client.check_account() {
            Ok(()) => {
                self.halt.halts.retain(|row| row.kind != "auth");
                self.save_halt()?;
                self.succeeded()?;
                self.proved(now, effects, out)
            }
            Err(failure) => {
                self.failed(failure, now, out)?;
                Err(Stop::Calls)
            }
        }
    }

    /// A call succeeded: the backoff, every streak and every failure
    /// episode end.
    pub(super) fn succeeded(&mut self) -> Step {
        self.backoff = 0;
        let had = !self.halt.streaks.is_empty()
            || self.halt.told.iter().any(|key| key.starts_with("fail:"));
        if !had {
            return Ok(());
        }
        self.halt.streaks.clear();
        self.halt.told.retain(|key| !key.starts_with("fail:"));
        self.save_halt()
    }

    /// Apply the failure policy to one failed call. The caller decides which
    /// calls of this cycle still go out.
    pub(super) fn failed(&mut self, failure: Failure, now: i64, out: &mut Cycle) -> Step {
        if failure.halt_for().is_none() {
            self.backoff = self.backoff.saturating_mul(2).clamp(1, BACKOFF_MAX);
        }
        match failure.halt_for() {
            Some(Halt::Rate(secs)) => {
                let secs = i64::try_from(secs).unwrap_or(i64::MAX);
                self.halt.not_before = Some(now.saturating_add(secs));
                self.save_halt()?;
            }
            Some(halt) => self.set_halt(halt, now, out)?,
            None => self.unhalting(failure, now, out)?,
        }
        Ok(())
    }

    /// Set a durable halt, told once per halt episode.
    pub(super) fn set_halt(&mut self, halt: Halt, now: i64, out: &mut Cycle) -> Step {
        let Some((kind, _)) = super::HALT_ORDER.iter().find(|(_, known)| *known == halt) else {
            return Ok(());
        };
        if self.halted(kind) {
            return Ok(());
        }
        self.halt.halts.push(HaltRow {
            kind: (*kind).to_owned(),
            at: now,
            checked: now,
        });
        self.save_halt()?;
        self.notice(Notice::Halt(halt), now, out);
        Ok(())
    }

    /// A failure without a halt: a streak told after ten minutes, or an
    /// episode told at once.
    fn unhalting(&mut self, failure: Failure, now: i64, out: &mut Cycle) -> Step {
        let kind = failure.kind;
        if let Some(class) = streak_class(kind) {
            // The same failures open the one connectivity episode, durable
            // with the streak below. A send that got no answer and may have
            // reached the gateway stays its owner's ambiguity and opens none.
            let unanswered = matches!(kind, FailureKind::Timeout | FailureKind::Transport);
            if failure.is_not_sent() || !unanswered {
                self.reach_lost(now);
            }
            let index = self
                .halt
                .streaks
                .iter()
                .position(|streak| streak.class == class)
                .unwrap_or_else(|| {
                    self.halt.streaks.push(Streak {
                        class: class.to_owned(),
                        start: now,
                        told: false,
                    });
                    self.halt.streaks.len() - 1
                });
            let mut tell = false;
            if let Some(streak) = self.halt.streaks.get_mut(index) {
                tell = !streak.told && now.saturating_sub(streak.start) >= STREAK_SECS;
                streak.told |= tell;
            }
            self.save_halt()?;
            if tell {
                self.notice(Notice::Failure(kind), now, out);
            }
            return Ok(());
        }
        let episodic = matches!(
            kind,
            FailureKind::Rpc
                | FailureKind::Http(_)
                | FailureKind::Malformed
                | FailureKind::TooLarge
        );
        if episodic && self.tell(&format!("fail:{kind:?}")) {
            self.save_halt()?;
            self.notice(Notice::Failure(kind), now, out);
        }
        Ok(())
    }

    /// A pending record found at open was never carried by this process:
    /// the strict journal decides replayed, anything else is uncertain.
    fn judge_recovered(&mut self, effects: &dyn Effects) -> Step {
        let pending: Vec<String> = self
            .records
            .values()
            .filter(|record| matches!(record.effect, Effect::Pending { .. }))
            .map(|record| record.id.clone())
            .collect();
        for id in pending {
            let Some(record) = self.records.get(&id) else {
                continue;
            };
            let replayed = match &record.pinned {
                Pinned::Chat {
                    dir,
                    session_id,
                    minted,
                    ..
                } => effects.replayed(Path::new(dir), session_id, minted),
                _ => Ok(false),
            };
            let (effect, post) = if replayed == Ok(true) {
                (Effect::Replayed, Post::None)
            } else {
                (
                    Effect::Uncertain,
                    owed(texts::uncertain(session_of(record))),
                )
            };
            self.finish(&id, effect, post)?;
        }
        Ok(())
    }

    /// Set a record's effect and post, durably.
    pub(super) fn finish(&mut self, id: &str, effect: Effect, post: Post) -> Step {
        if let Some(record) = self.records.get_mut(id) {
            record.effect = effect;
            record.post = post;
        }
        self.save_record(id)
    }

    /// Retry every owed `No`, oldest first, unless it fell below the horizon.
    fn retry_owed(&mut self, cx: Ctx<'_>, out: &mut Cycle) -> Step {
        let mut owed_no: Vec<(i64, String)> = self
            .records
            .values()
            .filter(|record| matches!(record.effect, Effect::OwedNo { .. }))
            .map(|record| (record.created, record.id.clone()))
            .collect();
        owed_no.sort();
        for (created, id) in owed_no {
            if created < cx.floor() {
                let session = self.records.get(&id).map_or("", session_of);
                let post = owed(texts::too_old(session));
                self.finish(&id, Effect::Refused, post)?;
            } else {
                self.carry(&id, cx, out)?;
            }
        }
        Ok(())
    }

    /// Steps 2 and 3 of a Chat retry: re-prove the pinned incarnation, then
    /// pin the attempt before it is made.
    fn carry(&mut self, id: &str, cx: Ctx<'_>, out: &mut Cycle) -> Step {
        let Some(record) = self.records.get(id) else {
            return Ok(());
        };
        let Pinned::Chat {
            session,
            dir,
            session_id,
            ..
        } = &record.pinned
        else {
            return Ok(());
        };
        let Effect::OwedNo { transient, hard } = record.effect else {
            return Ok(());
        };
        let alive = cx
            .world
            .running()
            .iter()
            .any(|running| running.dir == Path::new(dir) && &running.session_id == session_id);
        if !alive {
            let post = owed(texts::gone(session));
            return self.finish(id, Effect::Refused, post);
        }
        self.finish(id, Effect::Pending { transient, hard }, Post::None)?;
        self.at(Crash::ChatPinned)?;
        self.submit_pinned(id, cx.effects, out)
    }

    /// Steps 4 and 5 of a Chat carry, for a record pinned `pending`.
    pub(super) fn submit_pinned(
        &mut self,
        id: &str,
        effects: &dyn Effects,
        out: &mut Cycle,
    ) -> Step {
        let Some(record) = self.records.get(id) else {
            return Ok(());
        };
        let (
            Pinned::Chat {
                session,
                dir,
                session_id,
                pair,
                seat,
                mint,
                text,
                ..
            },
            Effect::Pending { transient, hard },
        ) = (&record.pinned, record.effect)
        else {
            return Ok(());
        };
        let target = Target {
            session: session.clone(),
            dir: PathBuf::from(dir),
            session_id: session_id.clone(),
            pair: pair.clone(),
            seat: seat.clone(),
        };
        let origin = origin(&record.id, record.created, *mint);
        let (effect, post) = match effects.submit(&target, text, &origin) {
            Submitted::Sent { .. } => {
                out.asked += 1;
                (Effect::Sent, Post::None)
            }
            Submitted::Replayed { .. } => (Effect::Replayed, Post::None),
            // Terminal: the retry counters apply only before a paste.
            Submitted::Held { id, seat } => (
                Effect::Refused,
                owed(format!(
                    "{session}/{seat} ({id}). {} ae will not paste it again automatically.",
                    crate::deliver::HELD_PASTE
                )),
            ),
            Submitted::Unconfirmed { .. } => {
                out.asked += 1;
                (Effect::Uncertain, owed(texts::uncertain(session)))
            }
            Submitted::No(refusal, _) => refused(refusal, transient, hard, session),
        };
        self.finish(id, effect, post)?;
        self.at(Crash::ChatOutcome)?;
        Ok(())
    }
}

/// The streak a failure joins, if any.
fn streak_class(kind: FailureKind) -> Option<&'static str> {
    match kind {
        FailureKind::Connect => Some("connect"),
        FailureKind::Timeout | FailureKind::Transport => Some("slow"),
        FailureKind::Http(code) if (500..=599).contains(&code) => Some("slow"),
        _ => None,
    }
}

/// The outcome of a definite `No`: owed again inside the bounds, else the
/// give-up root.
fn refused(refusal: Refusal, transient: u64, hard: u64, session: &str) -> (Effect, Post) {
    let knobs = Knobs::default();
    let (transient, hard) = match refusal {
        Refusal::Transient => (transient.saturating_add(1), hard),
        Refusal::Hard => (transient, hard.saturating_add(1)),
    };
    if transient >= u64::from(knobs.retry_max) || hard >= u64::from(knobs.hard_retry_max) {
        let tries = transient.saturating_add(hard);
        return (Effect::Refused, owed(texts::give_up(session, tries)));
    }
    (Effect::OwedNo { transient, hard }, Post::None)
}

/// A post owed with `text`.
pub(super) fn owed(text: String) -> Post {
    Post::Owed {
        text,
        nonces: Vec::new(),
        invalid: 0,
    }
}

/// The session a Chat record is pinned to, or nothing.
fn session_of(record: &Record) -> &str {
    match &record.pinned {
        Pinned::Chat { session, .. } => session,
        _ => "",
    }
}
