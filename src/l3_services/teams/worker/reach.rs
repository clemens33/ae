//! One durable connectivity episode: a connect, timeout, transport or 5xx
//! failure opens it, unless it is a send that got no answer and may have
//! reached the gateway (that one stays its owner's ambiguity), the first
//! successful permitted list or profile closes it in one halt write and owes
//! the recovery post when it lasted ten minutes, and the orchestrator seat gets
//! one local row while it is open.
//!
//! While it is open, and while its recovery post is owed, no ordinary send
//! goes out: ledger roots, other episodes and the outbound rows wait.

use std::path::Path;

use super::cycle::{Call, owed};
use super::store::{
    Episode, FILE_CAP, LOCAL_ATTEMPTS, Local, LocalTarget, Post, Reach, parse_halt,
};
use super::{Crash, Cycle, Effects, Notice, Step, Stop, Worker};
use crate::store::{self, SourceRead};
use crate::telegram::inbound::Submitted;
use crate::telegram::routing::{Seat, World};

/// How long an episode lasts before it is reported: the local row is due at
/// the first failure after it, and a close after it owes the recovery post.
const OUTAGE_SECS: i64 = 600;

/// The key prefix of a recovery post's episode.
const OUTAGE_KEY: &str = "outage#";

/// The told keys of one episode, cleared when it closes.
const TOLD_OPEN: &str = "outage";
const TOLD_VACANT: &str = "outage:vacant";
const TOLD_UNPROVEN: &str = "outage:unproven";

/// What became of a local row that was not delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalOutcome {
    /// No session holds the orchestrator seat: nothing was delivered.
    Vacant,
    /// The seat census proves no holder: nothing was delivered.
    Unproven,
    /// The episode closed before the reserved row was delivered.
    Undelivered,
    /// The row may or may not have reached the seat.
    Uncertain,
}

/// The reach line of status and doctor, read from the halt file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReachView {
    /// No success recorded, no open episode, or no readable halt file.
    Unknown,
    /// No episode is open.
    Ok { last_ok: i64 },
    /// An episode is open since `since`.
    Unreachable { since: i64, last_ok: Option<i64> },
}

/// The reach recorded under the state directory `state`, read without a
/// worker. A state directory that is not a real directory, or a halt file
/// that is absent, damaged or oversized, reads as unknown.
#[must_use]
pub fn read_reach(state: &Path) -> ReachView {
    let Ok(SourceRead::Ready(bytes)) = store::read_capped_in(state, "halt", FILE_CAP) else {
        return ReachView::Unknown;
    };
    let Some(halt) = String::from_utf8(bytes)
        .ok()
        .and_then(|text| parse_halt(&text))
    else {
        return ReachView::Unknown;
    };
    match (halt.reach, halt.last_ok) {
        (Some(reach), last_ok) => ReachView::Unreachable {
            since: reach.start,
            last_ok,
        },
        (None, Some(last_ok)) => ReachView::Ok { last_ok },
        (None, None) => ReachView::Unknown,
    }
}

/// The reach line, without a newline.
#[must_use]
pub fn reach_line(view: &ReachView) -> String {
    match view {
        ReachView::Unknown => "reach: unknown".to_owned(),
        ReachView::Ok { last_ok } => format!("reach: ok (last ok {})", clock(*last_ok)),
        ReachView::Unreachable { since, last_ok } => format!(
            "reach: unreachable since {} (last ok {})",
            clock(*since),
            last_ok.map_or_else(|| "never".to_owned(), clock)
        ),
    }
}

/// The recovery post of an episode from `start` to `end`: times only.
#[must_use]
pub fn outage_text(start: i64, end: i64) -> String {
    format!(
        "ae bridge was unreachable from {} to {}; catching up",
        clock(start),
        clock(end)
    )
}

/// The local row of an episode open since `since`: times only.
#[must_use]
pub fn outage_row(since: i64) -> String {
    format!("Teams gateway unreachable since {}", clock(since))
}

/// `hh:mmZ` of the epoch second `at`, floored to the minute.
fn clock(at: i64) -> String {
    let day = at.rem_euclid(86_400);
    format!("{:02}:{:02}Z", day / 3600, day % 3600 / 60)
}

/// The pinned target of the seat `world` proves, or the outcome that names
/// why there is none.
fn seat_target(world: &dyn World) -> Result<LocalTarget, LocalOutcome> {
    let dir = match world.seat() {
        Seat::Held { dir, .. } => dir,
        Seat::Vacant => return Err(LocalOutcome::Vacant),
        Seat::Unproven(_) => return Err(LocalOutcome::Unproven),
    };
    let running = world.running();
    let session = running
        .iter()
        .find(|session| session.dir == dir && !session.session_id.is_empty())
        .ok_or(LocalOutcome::Unproven)?;
    // The lead pair's main seat: where the session takes an ask.
    let seat = session.pair.first().ok_or(LocalOutcome::Unproven)?;
    Ok(LocalTarget {
        session_dir: dir,
        session_id: session.session_id.clone(),
        seat: seat.clone(),
    })
}

impl Worker {
    /// Whether ordinary sends wait: an episode is open, or its recovery post
    /// is still owed.
    #[must_use]
    pub fn sends_held(&self) -> bool {
        self.halt.reach.is_some() || self.outage_owed()
    }

    /// While an episode is open, when its next proof is due: one backoff
    /// step after the last failed call, whatever the poll interval.
    #[must_use]
    pub fn reach_retry(&self) -> Option<std::time::Duration> {
        self.halt
            .reach
            .as_ref()
            .map(|_| std::time::Duration::from_secs(self.backoff.max(1)))
    }

    /// Test only: a connectivity failure of a call outside the cycle at
    /// `now`, as a send of the outbound pass that could not connect records it.
    #[cfg(test)]
    pub(crate) fn lose_reach(&mut self, now: i64) {
        self.backoff = self.backoff.max(1);
        self.reach_lost(now);
        let _ = self.save_halt();
    }

    /// Whether a recovery post is owed.
    pub(super) fn outage_owed(&self) -> bool {
        self.halt
            .episodes
            .iter()
            .any(|episode| is_outage(&episode.key) && matches!(episode.post, Post::Owed { .. }))
    }

    /// A failed call of a connectivity class opens the episode at `now`; the
    /// caller's own halt write makes it durable.
    pub(super) fn reach_lost(&mut self, now: i64) {
        self.lost_at = Some(now);
        if self.halt.reach.is_none() {
            self.halt.reach = Some(Reach {
                start: now,
                told_local: false,
                local: Local::None,
            });
        }
    }

    /// Outside the scan an open episode is proved by the profile check, at
    /// most once per cycle: the cycle runs again after the backoff step.
    pub(super) fn prove_reach(&mut self, now: i64, effects: &dyn Effects, out: &mut Cycle) -> Step {
        if self.halt.reach.is_none() {
            return Ok(());
        }
        if !self.gate(now, Call::Profile)? {
            return Err(Stop::Calls);
        }
        match self.client.check_account() {
            Ok(()) => {
                self.succeeded()?;
                self.proved(now, effects, out)
            }
            Err(failure) => {
                self.failed(failure, now, out)?;
                Err(Stop::Calls)
            }
        }
    }

    /// A worker operation succeeded at `now`: a profile, a list or a send.
    pub(super) fn worked(&mut self, now: i64) -> Step {
        if self.halt.last_ok == Some(now) {
            return Ok(());
        }
        self.halt.last_ok = Some(now);
        self.save_halt()
    }

    /// A list or a profile succeeded at `now`: the proof that closes an open
    /// episode, in one halt write with the last success.
    pub(super) fn proved(&mut self, now: i64, effects: &dyn Effects, out: &mut Cycle) -> Step {
        let Some(reach) = self.halt.reach.take() else {
            return self.worked(now);
        };
        // The diagnostic finishes first: a reserved row is not delivered any
        // more, a delivering one gets its proof once.
        let outcome = match &reach.local {
            Local::Reserved { .. } => Some(LocalOutcome::Undelivered),
            Local::Delivering { id, target, .. } => {
                (effects.notified(target, id) != Ok(true)).then_some(LocalOutcome::Uncertain)
            }
            Local::None | Local::Done | Local::Uncertain | Local::Undelivered => None,
        };
        for key in [TOLD_OPEN, TOLD_VACANT, TOLD_UNPROVEN] {
            self.untell(key);
        }
        let end = now.max(reach.start);
        if end.saturating_sub(reach.start) >= OUTAGE_SECS {
            self.halt.episode_seq = self.halt.episode_seq.saturating_add(1);
            self.halt.episodes.push(Episode {
                key: format!("{OUTAGE_KEY}{}", self.halt.episode_seq),
                open: false,
                post: owed(outage_text(reach.start, end)),
            });
        }
        self.halt.last_ok = Some(now);
        // The diagnostic is told before the one close write: a crash between
        // them finds the row still pending and tells it again at the next
        // proof. The alerts append is best effort, as every notice.
        if let Some(outcome) = outcome {
            self.notice(Notice::OutageDelivery(outcome), now, out);
        }
        self.at(Crash::OutageTold)?;
        self.save_halt()
    }

    /// The failure tick of an open episode: the local row moves one step.
    pub(super) fn outage_tick(
        &mut self,
        now: i64,
        world: &dyn World,
        effects: &dyn Effects,
        out: &mut Cycle,
    ) -> Step {
        let Some(reach) = self.halt.reach.clone() else {
            return Ok(());
        };
        match reach.local {
            Local::None if now.saturating_sub(reach.start) >= OUTAGE_SECS => {
                if self.tell(TOLD_OPEN) {
                    self.save_halt()?;
                    self.notice(Notice::Outage { since: reach.start }, now, out);
                }
                let target = match seat_target(world) {
                    Ok(target) => target,
                    Err(outcome) => {
                        let key = if outcome == LocalOutcome::Vacant {
                            TOLD_VACANT
                        } else {
                            TOLD_UNPROVEN
                        };
                        if self.tell(key) {
                            self.save_halt()?;
                            self.notice(Notice::OutageDelivery(outcome), now, out);
                        }
                        return Ok(());
                    }
                };
                let id = effects.mint();
                self.set_local(Local::Reserved {
                    id,
                    target,
                    attempt: 1,
                })?;
                self.deliver_local(now, effects, out)
            }
            Local::Reserved { .. } => self.deliver_local(now, effects, out),
            // A delivering row is proved every cycle, see `prove_delivering`.
            Local::None
            | Local::Delivering { .. }
            | Local::Done
            | Local::Uncertain
            | Local::Undelivered => Ok(()),
        }
    }

    /// Deliver a reserved row: delivering is durable before the input can
    /// happen, and the outcome is durable after it.
    fn deliver_local(&mut self, now: i64, effects: &dyn Effects, out: &mut Cycle) -> Step {
        let Some(Reach {
            start,
            local:
                Local::Reserved {
                    id,
                    target,
                    attempt,
                },
            ..
        }) = self.halt.reach.clone()
        else {
            return Ok(());
        };
        self.set_local(Local::Delivering {
            id: id.clone(),
            target: target.clone(),
            attempt,
        })?;
        let next = match effects.notify(&target, &outage_row(start), &id) {
            Submitted::Sent { .. } => Local::Done,
            Submitted::Held { .. } => {
                self.notice(Notice::OutageHeld(crate::deliver::HELD_PASTE), now, out);
                Local::Undelivered
            }
            Submitted::Replayed { .. } if effects.notified(&target, &id) == Ok(true) => Local::Done,
            // A definite refusal before any input: the same id again, on the
            // same pinned seat, at most three times.
            Submitted::No(..) if attempt < LOCAL_ATTEMPTS => Local::Reserved {
                id,
                target,
                attempt: attempt.saturating_add(1),
            },
            Submitted::No(..) | Submitted::Unconfirmed { .. } | Submitted::Replayed { .. } => {
                Local::Uncertain
            }
        };
        self.settle_local(next, now, out)
    }

    /// Record `local`. An uncertain row is told first: a crash before the
    /// write finds it delivering and tells it again.
    fn settle_local(&mut self, local: Local, now: i64, out: &mut Cycle) -> Step {
        if local == Local::Uncertain {
            self.notice(Notice::OutageDelivery(LocalOutcome::Uncertain), now, out);
        }
        self.set_local(local)
    }

    /// A delivering row is proved every cycle, whatever holds the gateway
    /// calls: proved it is done, proved missing it is uncertain, and an
    /// unreadable journal leaves it for the next cycle. Nothing is delivered.
    pub(super) fn prove_delivering(
        &mut self,
        now: i64,
        effects: &dyn Effects,
        out: &mut Cycle,
    ) -> Step {
        let Some(Reach {
            local: Local::Delivering { id, target, .. },
            ..
        }) = self.halt.reach.clone()
        else {
            return Ok(());
        };
        match effects.notified(&target, &id) {
            Ok(true) => self.set_local(Local::Done),
            Ok(false) => self.settle_local(Local::Uncertain, now, out),
            Err(_) => Ok(()),
        }
    }

    /// Record the local row's phase, durably.
    fn set_local(&mut self, local: Local) -> Step {
        if let Some(reach) = self.halt.reach.as_mut() {
            reach.told_local = local != Local::None;
            reach.local = local;
        }
        self.save_halt()
    }
}

/// Whether `key` names a recovery post's episode.
pub(super) fn is_outage(key: &str) -> bool {
    key.starts_with(OUTAGE_KEY)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "test code plants and inspects its scratch state directly"
    )]

    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};

    use super::super::store::{
        HaltState, Local, LocalTarget, Post, Reach, parse_halt, render_halt,
    };
    use super::super::{Crash, Cycle, Effects, Notice, Unreadable, Worker};
    use super::LocalOutcome;
    use crate::teams::{Client, load_settings};
    use crate::telegram::inbound::{Origin, Submit, Submitted};
    use crate::telegram::routing::{RunningSession, Seat, Target, World};

    const NOW: i64 = 1_797_768_000;

    /// Effects a close of a reserved row never calls.
    struct Quiet;

    impl Submit for Quiet {
        fn submit(&self, _target: &Target, _text: &str, _origin: &Origin) -> Submitted {
            panic!("a close asks nobody")
        }
    }

    impl Effects for Quiet {
        fn replayed(&self, _dir: &Path, _sid: &str, _id: &str) -> Result<bool, Unreadable> {
            Ok(false)
        }
        fn claimed(&self, _dir: &Path, _id: &str) -> Result<bool, Unreadable> {
            Ok(false)
        }
        fn quota(&self, _now: i64) -> String {
            String::new()
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("ae-reach-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let home = root.join("home");
        fs::create_dir_all(&home).expect("home");
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod home");
        for (name, text) in [
            (
                "gateway.key",
                "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef\n",
            ),
            (
                "teams-target.env",
                "TEAMS_TEAM_ID=team-synthetic-alpha-001\nTEAMS_CHANNEL_ID=19:synthetic-channel-001@thread.example\n",
            ),
        ] {
            fs::write(home.join(name), text).expect("secret");
            fs::set_permissions(home.join(name), fs::Permissions::from_mode(0o600))
                .expect("chmod secret");
        }
        fs::write(
            root.join("config"),
            "[teams]\nenabled = true\nendpoint = http://127.0.0.1:9/mcp\nkey_file = ~/gateway.key\n\
             target_file = ~/teams-target.env\naccount_id = acct-00000000-0000-0000-0000-000000000001\n\
             call_tool = example__call_tool\ntool_arg = tool\nargs_arg = args\nquery_arg = query_note\n\
             context_arg = call_note\nprofile_tool = example__profile__me\nsend_tool = example__channel__post\n\
             poll_secs = 60\nscope = orchestrator\n",
        )
        .expect("config");
        root
    }

    fn worker(root: &Path) -> Worker {
        let settings = load_settings(&root.join("config"), &root.join("home"))
            .expect("settings")
            .expect("present");
        Worker::open(Client::new(settings), &root.join("teams"), NOW).expect("worker")
    }

    fn halt(root: &Path) -> HaltState {
        parse_halt(&fs::read_to_string(root.join("teams/halt")).expect("halt")).expect("canonical")
    }

    fn told(root: &Path) -> usize {
        fs::read_to_string(root.join("teams/alerts"))
            .unwrap_or_default()
            .matches("OutageDelivery(Undelivered)")
            .count()
    }

    #[test]
    fn a_close_tells_the_undelivered_row_before_its_write_and_again_after_a_crash() {
        let root = scratch("close-crash");
        drop(worker(&root));
        let reserved = Local::Reserved {
            id: "0199c0de-4444-4890-abcd-ef0123456789".to_owned(),
            target: LocalTarget {
                session_dir: root.join("sessions/orch"),
                session_id: "0199c0de-1111-4890-abcd-ef0123456789".to_owned(),
                seat: "lead".to_owned(),
            },
            attempt: 1,
        };
        let planted = HaltState {
            reach: Some(Reach {
                start: NOW - 700,
                told_local: true,
                local: reserved.clone(),
            }),
            ..HaltState::default()
        };
        fs::write(root.join("teams/halt"), render_halt(&planted)).expect("plant");
        let mut crashed = worker(&root);
        crashed.crash_at(Crash::OutageTold);
        let mut out = Cycle::default();
        assert!(
            crashed.proved(NOW, &Quiet, &mut out).is_err(),
            "the crash point"
        );
        assert_eq!(
            out.notices,
            vec![Notice::OutageDelivery(LocalOutcome::Undelivered)]
        );
        assert_eq!(told(&root), 1, "told before the close write");
        assert_eq!(halt(&root), planted, "nothing was closed");
        drop(crashed);

        let mut revived = worker(&root);
        let mut out = Cycle::default();
        revived.proved(NOW + 1, &Quiet, &mut out).expect("close");
        assert_eq!(
            out.notices,
            vec![Notice::OutageDelivery(LocalOutcome::Undelivered)]
        );
        assert_eq!(told(&root), 2, "told again after the crash");
        let closed = halt(&root);
        assert_eq!(closed.reach, None);
        assert_eq!(closed.last_ok, Some(NOW + 1));
        assert!(
            closed
                .episodes
                .iter()
                .any(|episode| episode.key == "outage#1"
                    && matches!(&episode.post, Post::Owed { text, .. }
                if text == "ae bridge was unreachable from 11:48Z to 12:00Z; catching up"))
        );
        let _ = fs::remove_dir_all(root);
    }

    /// Plan-r4 §2 amendment (lead ruling 2026-12-21): a send that got no answer
    /// (a timeout or a transport error) and may have reached the gateway keeps
    /// its owner's ambiguity and the streak, and opens no episode. A send that
    /// could not connect, a send answered 5xx and every profile or list
    /// failure of a connectivity class open it.
    #[test]
    fn only_an_unanswered_send_opens_no_episode() {
        use crate::teams::{Failure, FailureKind, Op};
        let opens = |kind: FailureKind, phase: Op| {
            let root = scratch(&format!("opens-{kind:?}-{phase:?}"));
            let mut worker = worker(&root);
            let mut out = Cycle::default();
            worker
                .failed(Failure { kind, phase }, NOW, &mut out)
                .expect("the failure policy");
            let state = halt(&root);
            let _ = fs::remove_dir_all(root);
            assert_eq!(
                state.streaks.len(),
                1,
                "the streak counts {kind:?} {phase:?}"
            );
            state.reach.map(|reach| reach.start)
        };
        for kind in [
            FailureKind::Timeout,
            FailureKind::Transport,
            FailureKind::Http(503),
        ] {
            let unanswered = kind != FailureKind::Http(503);
            let send = opens(kind, Op::Send);
            assert_eq!(send.is_none(), unanswered, "a send {kind:?}");
            assert_eq!(opens(kind, Op::List), Some(NOW), "a list {kind:?}");
            assert_eq!(opens(kind, Op::Profile), Some(NOW), "a profile {kind:?}");
        }
        assert_eq!(
            opens(FailureKind::Connect, Op::Send),
            Some(NOW),
            "a send that never connected"
        );
    }

    /// A list timeout or 5xx streak keeps the episode that its first failure
    /// opened, and is told once, at ten minutes and not a second before.
    #[test]
    fn a_list_timeout_or_5xx_streak_holds_its_episode_and_is_told_at_600_seconds() {
        use crate::teams::{Failure, FailureKind, Op};
        for kind in [FailureKind::Timeout, FailureKind::Http(503)] {
            let root = scratch(&format!("streak-{kind:?}"));
            let mut worker = worker(&root);
            let failure = Failure {
                kind,
                phase: Op::List,
            };
            for (at, told) in [(NOW, false), (NOW + 599, false), (NOW + 600, true)] {
                let mut out = Cycle::default();
                worker
                    .failed(failure, at, &mut out)
                    .expect("the failure policy");
                let state = halt(&root);
                let reach = state.reach.expect("the episode is open");
                assert_eq!(reach.start, NOW, "{kind:?} at {at}: one episode");
                assert_eq!(state.streaks.len(), 1, "{kind:?} at {at}");
                let streak = state.streaks.first().expect("the streak");
                assert_eq!(streak.start, NOW, "{kind:?} at {at}");
                assert_eq!(streak.told, told, "{kind:?} at {at}");
                let expected = if told {
                    vec![Notice::Failure(kind)]
                } else {
                    Vec::new()
                };
                assert_eq!(out.notices, expected, "{kind:?} at {at}");
            }
            let _ = fs::remove_dir_all(root);
        }
    }

    /// Effects whose local delivery answers `submitted` and whose journal
    /// proof answers `proof`.
    struct Scripted {
        submitted: Submitted,
        proof: Result<bool, Unreadable>,
    }

    impl Submit for Scripted {
        fn submit(&self, _target: &Target, _text: &str, _origin: &Origin) -> Submitted {
            panic!("a local row is never owner input")
        }
    }

    impl Effects for Scripted {
        fn replayed(&self, _dir: &Path, _sid: &str, _id: &str) -> Result<bool, Unreadable> {
            Ok(false)
        }
        fn claimed(&self, _dir: &Path, _id: &str) -> Result<bool, Unreadable> {
            Ok(false)
        }
        fn quota(&self, _now: i64) -> String {
            String::new()
        }
        fn notify(&self, _target: &LocalTarget, _text: &str, _id: &str) -> Submitted {
            self.submitted.clone()
        }
        fn notified(&self, _target: &LocalTarget, _id: &str) -> Result<bool, Unreadable> {
            self.proof
        }
        fn mint(&self) -> String {
            "0199c0de-4444-4890-abcd-ef0123456789".to_owned()
        }
    }

    /// A world whose orchestrator seat is `seat` and that runs nothing.
    struct SeatOnly(Seat);

    impl World for SeatOnly {
        fn running(&self) -> Vec<RunningSession> {
            Vec::new()
        }
        fn seat(&self) -> Seat {
            self.0.clone()
        }
    }

    /// A worker over an episode open since ten minutes and more, its local
    /// row in `local`.
    fn open_episode(tag: &str, local: Local) -> (PathBuf, Worker) {
        let root = scratch(tag);
        drop(worker(&root));
        let planted = HaltState {
            reach: Some(Reach {
                start: NOW - 700,
                told_local: local != Local::None,
                local,
            }),
            ..HaltState::default()
        };
        fs::write(root.join("teams/halt"), render_halt(&planted)).expect("plant");
        let worker = worker(&root);
        (root, worker)
    }

    fn reserved(root: &Path) -> Local {
        Local::Reserved {
            id: "0199c0de-4444-4890-abcd-ef0123456789".to_owned(),
            target: LocalTarget {
                session_dir: root.join("sessions/orch"),
                session_id: "0199c0de-1111-4890-abcd-ef0123456789".to_owned(),
                seat: "lead".to_owned(),
            },
            attempt: 1,
        }
    }

    #[test]
    fn a_vacant_and_an_unproven_seat_are_told_under_their_own_keys() {
        for (seat, key, other) in [
            (Seat::Vacant, "outage:vacant", "outage:unproven"),
            (
                Seat::Unproven("two claims".to_owned()),
                "outage:unproven",
                "outage:vacant",
            ),
        ] {
            let (root, mut worker) = open_episode(key, Local::None);
            let quiet = Scripted {
                submitted: Submitted::No(crate::telegram::inbound::Refusal::Hard, String::new()),
                proof: Ok(false),
            };
            let mut out = Cycle::default();
            worker
                .outage_tick(NOW, &SeatOnly(seat), &quiet, &mut out)
                .expect("tick");
            let told = halt(&root).told;
            let _ = fs::remove_dir_all(root);
            assert!(told.iter().any(|told| told == key), "{key}: {told:?}");
            assert!(!told.iter().any(|told| told == other), "{key}: {told:?}");
        }
    }

    #[test]
    fn a_replayed_row_with_its_journal_proof_is_done_and_tells_nothing() {
        let (root, mut worker) = open_episode("replayed-proved", Local::None);
        let local = reserved(&root);
        worker.set_local(local).expect("reserve");
        let effects = Scripted {
            submitted: Submitted::Replayed {
                id: "0199c0de-4444-4890-abcd-ef0123456789".to_owned(),
                seat: "lead".to_owned(),
            },
            proof: Ok(true),
        };
        let mut out = Cycle::default();
        worker
            .deliver_local(NOW, &effects, &mut out)
            .expect("deliver");
        let local = halt(&root).reach.map(|reach| reach.local);
        let _ = fs::remove_dir_all(root);
        assert_eq!(local, Some(Local::Done));
        assert_eq!(out.notices, Vec::new(), "a proved row tells nothing");
    }

    #[test]
    fn only_an_uncertain_row_is_told() {
        let sent = Submitted::Sent {
            id: "0199c0de-4444-4890-abcd-ef0123456789".to_owned(),
            seat: "lead".to_owned(),
            note: None,
        };
        let unconfirmed = Submitted::Unconfirmed {
            id: "0199c0de-4444-4890-abcd-ef0123456789".to_owned(),
            seat: "lead".to_owned(),
        };
        for (submitted, settled, notices) in [
            (sent, Local::Done, Vec::new()),
            (
                unconfirmed,
                Local::Uncertain,
                vec![Notice::OutageDelivery(LocalOutcome::Uncertain)],
            ),
        ] {
            let (root, mut worker) = open_episode("uncertain-told", Local::None);
            worker.set_local(reserved(&root)).expect("reserve");
            let effects = Scripted {
                submitted,
                proof: Ok(false),
            };
            let mut out = Cycle::default();
            worker
                .deliver_local(NOW, &effects, &mut out)
                .expect("deliver");
            let local = halt(&root).reach.map(|reach| reach.local);
            let _ = fs::remove_dir_all(root);
            assert_eq!(local, Some(settled.clone()));
            assert_eq!(out.notices, notices, "{settled:?}");
        }
    }

    #[test]
    fn only_an_outage_episode_owes_the_recovery_post_that_holds_sends() {
        assert!(super::is_outage("outage#1"));
        assert!(!super::is_outage("nonplain#1"));
        let root = scratch("other-episode");
        drop(worker(&root));
        let planted = HaltState {
            episode_seq: 1,
            episodes: vec![super::super::store::Episode {
                key: "nonplain#1".to_owned(),
                open: false,
                post: Post::Owed {
                    text: "a plain-text reply was refused".to_owned(),
                    nonces: Vec::new(),
                    invalid: 0,
                },
            }],
            ..HaltState::default()
        };
        fs::write(root.join("teams/halt"), render_halt(&planted)).expect("plant");
        let worker = worker(&root);
        let _ = fs::remove_dir_all(root);
        assert!(!worker.outage_owed());
        assert!(!worker.sends_held(), "another episode holds no row");
    }

    /// The defaults of a bridge's effects: a local row is delivered nowhere
    /// and proved by no journal, and each row gets a request id of its own.
    #[test]
    fn the_default_effects_deliver_no_local_row_and_mint_a_fresh_request_id() {
        let target = LocalTarget {
            session_dir: PathBuf::from("/nowhere"),
            session_id: "0199c0de-1111-4890-abcd-ef0123456789".to_owned(),
            seat: "lead".to_owned(),
        };
        assert_eq!(
            Quiet.notify(&target, "row", "id"),
            Submitted::No(crate::telegram::inbound::Refusal::Hard, String::new())
        );
        assert_eq!(Quiet.notified(&target, "id"), Err(Unreadable));
        let (first, second) = (Quiet.mint(), Quiet.mint());
        let uuid = |id: &str| {
            id.len() == 36
                && id.char_indices().all(|(at, c)| match at {
                    8 | 13 | 18 | 23 => c == '-',
                    _ => c.is_ascii_hexdigit() && !c.is_ascii_uppercase(),
                })
        };
        assert!(uuid(&first), "{first}");
        assert_ne!(first, second, "each row has its own id");
    }
}
