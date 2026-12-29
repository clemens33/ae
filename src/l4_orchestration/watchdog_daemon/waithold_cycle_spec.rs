//! Driver-owned #225 wiring proof through the REAL cycle and a private tmux
//! socket (`transport::quietwd_spec::Rig`): the daemon reads the waited-on
//! seat's motion and journals the target hold itself. The frozen acceptance
//! (`tests/it/waithold_spec.rs`) covers the pure seams; this covers the
//! observation and writer links it cannot reach.

use super::{Carry, Cycle, Knobs, SeatLaunch, SendHelper, read_events};
use crate::time::Timestamp;

/// Waits until `pane` runs `sleep` itself, the command a held seat shows.
fn settle(rig: &crate::transport::quietwd_spec::Rig, pane: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let command = rig.must(&[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_current_command}",
        ]);
        if command.trim() == "sleep" {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "pane {pane} never settled on sleep: {command}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// One private session: `lead` (slot `main`) waits on `worker` (slot
/// `spawned.1`), both panes held by a live `sleep`.
struct Seats {
    rig: crate::transport::quietwd_spec::Rig,
    meta: std::path::PathBuf,
    /// The waited-on seat's pane.
    worker: String,
    /// What the session records of its seats: nothing, unless a test needs a recorded client.
    roster: Vec<crate::meta::RosterEntry>,
}

impl Seats {
    fn new(tag: &str) -> Self {
        let rig = crate::transport::quietwd_spec::Rig::new(tag);
        // tmux starts a pane command through the default shell, which need
        // not exec it (fish stays the pane's command), and a pane whose
        // command is a shell holds no seat (`held_seats`). Both seats
        // therefore exec `sleep` and settle on it before any cycle runs.
        rig.must(&["respawn-pane", "-k", "-t", &rig.pane, "exec sleep 600"]);
        let worker = rig.must(&[
            "split-window",
            "-d",
            "-t",
            &rig.pane,
            "-P",
            "-F",
            "#{pane_id}",
            "exec sleep 600",
        ]);
        let worker = worker.trim().to_owned();
        for (pane, agent, slot) in [
            (rig.pane.as_str(), "lead", "main"),
            (worker.as_str(), "worker", "spawned.1"),
        ] {
            rig.must(&["set-option", "-p", "-t", pane, "@ae_agent", agent]);
            rig.must(&["set-option", "-p", "-t", pane, "@ae_slot", slot]);
            settle(&rig, pane);
        }
        // The precondition both cases need: the cycle's enumeration holds
        // both seats, so the wait link to `worker` exists. A loaded host once
        // showed one settled pane missing from a single enumeration, so the
        // fixture waits on the cycle's own predicate and names every miss.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut misses = Vec::new();
        loop {
            let panes = crate::transport::observe_watch_panes(&rig.server, "current")
                .expect("private panes");
            if super::held_seats(&panes, None, &|_| None) == ["lead", "worker"] {
                break;
            }
            misses.push(format!("{panes:?}"));
            assert!(
                std::time::Instant::now() < deadline,
                "both seats never held: {misses:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !misses.is_empty() {
            eprintln!("waithold-settle-miss {}: {misses:?}", misses.len());
        }
        let meta = rig.path("meta");
        std::fs::create_dir(&meta).expect("owned journal directory");
        Self {
            rig,
            meta,
            worker,
            roster: Vec::new(),
        }
    }

    fn append(&self, line: &str) {
        assert!(
            crate::events::Event::parse_line(line).is_ok(),
            "fixture line: {line}"
        );
        crate::store::open(&self.meta)
            .append_event(&format!("{line}\n"))
            .expect("owned journal append");
    }

    fn record(&self, at: i64, actor: &str, slot: &str, rest: &str) {
        self.append(&format!(
            r#"{{"ts":"{}","actor":"{actor}","actor_slot":"{slot}","actor_session":"current",{rest}}}"#,
            Timestamp::from_epoch(at)
        ));
    }

    /// The worker declared `working` and the lead `waiting-agent --on worker`
    /// twenty minutes ago: a due wait past the unchanged hold's bound.
    fn waiting(&self, now: i64) {
        self.record(
            now - 1_200,
            "worker",
            "spawned.1",
            r#""action":"state","ref":"working","summary":"building""#,
        );
        self.record(
            now - 1_200,
            "lead",
            "main",
            r#""action":"state","ref":"waiting-agent","summary":"waits on worker","wait_on":"worker""#,
        );
    }

    /// One real cycle. The launch row of `main` is unproven on purpose: a
    /// delivery to the lead is then refused before anything runs and leaves
    /// a `refused` record, the journal trace of an attempted challenge.
    fn cycle(&self, carry: &mut Carry) -> String {
        self.cycle_for(carry, SeatLaunch::Unproven("fixture"), Knobs::default())
    }

    fn cycle_for(&self, carry: &mut Carry, launch: SeatLaunch, knobs: Knobs) -> String {
        let helper = SendHelper::for_session(&self.meta);
        let cycle = Cycle {
            knobs: Knobs {
                quota_aware: false,
                ..knobs
            },
            meta_dir: &self.meta,
            helper: &helper,
            server: &self.rig.server,
            session: "current",
            goal: None,
            roster: self.roster.clone(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: false,
            launch_ids: vec![("main".to_owned(), launch)],
            started: None,
            settled: None,
        };
        let mut err = Vec::new();
        cycle.run(carry, &mut err).expect("private real cycle");
        String::from_utf8_lossy(&err).into_owned()
    }

    fn held(&self) -> Vec<String> {
        read_events(&self.meta)
            .into_iter()
            .filter(|event| event.action == crate::watchdog::WAIT_HELD_ACTION)
            .map(|event| {
                format!(
                    "{} {}",
                    event.target.unwrap_or_default(),
                    event.summary.unwrap_or_default()
                )
            })
            .collect()
    }

    fn challenged(&self) -> usize {
        read_events(&self.meta)
            .iter()
            .filter(|event| {
                event.action == "refused"
                    && event
                        .summary
                        .as_deref()
                        .is_some_and(|summary| summary.contains("seat lead (main)"))
            })
            .count()
    }
}

#[test]
fn a_real_cycle_holds_a_wait_on_a_moving_working_target_with_one_record() {
    let seats = Seats::new("waithold-moving");
    let now = Timestamp::now().epoch();
    seats.waiting(now);
    // The worker's own fresh record: the journal half of its motion.
    seats.record(
        now - 10,
        "worker",
        "spawned.1",
        r#""action":"memo","ref":"progress","summary":"half done""#,
    );
    let mut carry = Carry::new();
    for pass in 0..2 {
        let err = seats.cycle(&mut carry);
        assert_eq!(
            seats.held(),
            ["lead waiting-agent held: target on worker"],
            "pass {pass}: {err}"
        );
        assert_eq!(seats.challenged(), 0, "pass {pass}: {err}");
    }
}

#[test]
fn a_real_cycle_challenges_a_wait_on_a_quiet_working_target_without_a_hold() {
    let seats = Seats::new("waithold-quiet");
    let now = Timestamp::now().epoch();
    // Working, but no own record, pane motion or job since twenty minutes.
    seats.waiting(now);
    let mut carry = Carry::new();
    let err = seats.cycle(&mut carry);
    assert_eq!(seats.held(), Vec::<String>::new(), "{err}");
    assert_eq!(seats.challenged(), 1, "{err}");
}

/// The worker's carried pane state: a frame that moved five seconds ago.
fn moved_frame(identity: u64, now: i64) -> super::PaneState {
    super::PaneState {
        identity: Some(identity),
        last_hash_change: Some(now - 5),
        ..super::PaneState::default()
    }
}

#[test]
fn a_real_cycle_holds_on_the_carried_pane_motion_of_the_same_incarnation() {
    let seats = Seats::new("waithold-pane");
    let now = Timestamp::now().epoch();
    // No fresh record and no job: the pane half alone moves.
    seats.waiting(now);
    let mut carry = Carry::new();
    let identity = crate::watchdog::quiet_hash("spawned.1\nworker");
    carry
        .panes
        .push((seats.worker.clone(), moved_frame(identity, now)));
    let err = seats.cycle(&mut carry);
    assert_eq!(
        seats.held(),
        ["lead waiting-agent held: target on worker"],
        "{err}"
    );
    assert_eq!(seats.challenged(), 0, "{err}");
}

#[test]
fn carried_pane_motion_of_another_pane_or_incarnation_never_holds() {
    let now = Timestamp::now().epoch();
    let own = crate::watchdog::quiet_hash("spawned.1\nworker");
    let older = crate::watchdog::quiet_hash("spawned.1\nolder");
    // The same pane under another seat identity, and the worker's identity
    // carried for another pane: neither is this target's motion.
    for (case, other_pane, identity) in [("incarnation", false, older), ("pane", true, own)] {
        let seats = Seats::new(&format!("waithold-{case}"));
        seats.waiting(now);
        let pane = if other_pane {
            "%99".to_owned()
        } else {
            seats.worker.clone()
        };
        let mut carry = Carry::new();
        carry.panes.push((pane, moved_frame(identity, now)));
        let err = seats.cycle(&mut carry);
        assert_eq!(seats.held(), Vec::<String>::new(), "{case}: {err}");
        assert_eq!(seats.challenged(), 1, "{case}: {err}");
    }
}

#[test]
fn inbound_news_keeps_the_open_target_witness() {
    use crate::events::Event;
    let line = |at: i64, rest: &str| {
        Event::parse_line(&format!(
            r#"{{"ts":"{}",{rest}}}"#,
            Timestamp::from_epoch(at)
        ))
        .expect("fixture line")
    };
    let proof = 10_000;
    let summary = crate::watchdog::wait_held_summary(
        crate::watchdog::WaitState::WaitingAgent,
        crate::watchdog::HoldReason::Target,
        Some("worker"),
    );
    let mut events = vec![
        line(
            proof,
            r#""actor":"lead","actor_slot":"main","actor_session":"current","action":"state","ref":"waiting-agent","wait_on":"worker""#,
        ),
        line(
            proof + 900,
            &format!(
                r#""actor":"watchdog","actor_slot":"monitor","actor_session":"current","action":"wait-held","target":"lead","target_slot":"main","target_session":"current","summary":"{summary}""#
            ),
        ),
    ];
    let held = |events: &[Event]| {
        crate::watchdog::wait_reading(
            events,
            "current",
            "main",
            "lead",
            None,
            Timestamp::from_epoch(proof + 1_200),
            300,
            2,
            crate::watchdog::WaitState::WaitingAgent,
        )
        .held
    };
    let open = Some(crate::watchdog::HoldWitness {
        reason: crate::watchdog::HoldReason::Target,
        open: true,
    });
    assert_eq!(held(&events), open);
    // A peer's ask is news the wait outlives, not the end of the episode: the
    // witness stays, so the daemon owes no second record.
    events.push(line(
        proof + 950,
        r#""actor":"peer","actor_slot":"spawned.2","actor_session":"current","action":"ask","target":"lead","target_slot":"main","target_session":"current","ref":"ae-1","summary":"status?""#,
    ));
    assert_eq!(held(&events), open);
}

/// The proof epoch of the pure accounting cases below.
const PROOF: i64 = 10_000;

/// A quiet `waiting-agent` seat whose wait is due at `age`, declared then.
fn due_wait(age: u64) -> super::Observation {
    use crate::watchdog::{QuietKind, WaitProgress};
    super::Observation {
        now_epoch: PROOF + i64::try_from(age).unwrap_or(i64::MAX),
        hash: 7,
        harness: super::HarnessObservation {
            frame: crate::harness_state::HarnessState::Idle,
            human_draft: false,
            durable_stale: false,
            declaration: None,
        },
        identity: 1,
        is_dead: false,
        throttle: None,
        limit_notice: None,
        limit_reset: None,
        limit_woke_journal: None,
        limit_probed: None,
        limit_started: None,
        limit_menu: false,
        auto_continue: false,
        capture_ok: true,
        human_prompt: None,
        throttle_quota: None,
        quiet: Some(QuietKind::WaitingAgent),
        ended_wait: None,
        done_progress: crate::watchdog::DoneProgress::None,
        wait_progress: WaitProgress::ChallengeDue {
            confirmations: 0,
            required: 2,
            wait_age_secs: age,
            attempts: 0,
        },
        wait_rung: 0,
        wait_ends_elsewhere: false,
        target_moved: None,
        descendancy: crate::procs::Descendancy::Present,
        launch_attempt: crate::tmux::Evidence::Silent,
        outstanding_alert: None,
        unreachable: false,
        failed_elsewhere: false,
        prompt_named: false,
        start: None,
        last_actor_event_age_secs: age,
        declared_age_secs: age,
        suspended: crate::watchdog::Suspensions::default(),
        sweep: None,
        own_work: crate::session::OwnWork::default(),
        auto_in_flight: None,
        auto_deadline: None,
    }
}

/// The proof reading of [`PROOF`] with a target whose newest motion is at
/// `moved`, and the episode's `witness`.
fn target_activity(moved: i64, witness: Option<crate::watchdog::HoldWitness>) -> super::Activity {
    super::Activity {
        proof: Some(crate::watchdog::ProofQuiet {
            proof: Some(Timestamp::from_epoch(PROOF)),
            unchanged: true,
            settle: Some(Timestamp::from_epoch(PROOF)),
            ..crate::watchdog::ProofQuiet::default()
        }),
        wait_target: Some(super::WaitTarget {
            agent: "worker".to_owned(),
            motion: super::TargetMotion {
                journal: Some(moved),
                ..super::TargetMotion::default()
            },
        }),
        wait_witness: witness,
        ..super::Activity::default()
    }
}

fn cadence_knobs() -> Knobs {
    Knobs {
        idle_nudge_secs: 300,
        done_confirmations: 2,
        ..Knobs::default()
    }
}

#[test]
fn the_cycle_that_owes_the_target_record_already_reads_the_top_rung() {
    use crate::watchdog::{HoldReason, QuietKind};
    // Past the own rung's ceiling (four cadences) and not yet witnessed: the
    // record this cycle writes is what promotes, so the seat does not read
    // `blocked` in the cycle that starts its hold.
    let seen = due_wait(1_200);
    let activity = target_activity(seen.now_epoch - 10, None);
    let result = super::account_with_activity(
        &super::PaneState::default(),
        &seen,
        &cadence_knobs(),
        None,
        &activity,
    );
    assert!(result.effects.contains(&super::Effect::WaitHeld {
        reason: HoldReason::Target,
        on: Some("worker".to_owned()),
    }));
    assert_eq!(
        result.verdict,
        super::Verdict::Quiet(QuietKind::WaitingAgent)
    );
}

#[test]
fn a_released_hold_past_the_own_ceiling_asks_before_it_reads_blocked() {
    use crate::watchdog::{HoldReason, HoldWitness, QuietKind, WaitState};
    // The target went quiet (its newest motion is older than three
    // cadences): the open hold ends and the wait is past its own ceiling.
    // This challenge is the first the seat hears of it, so the wait does not
    // read `blocked` before the seat had its period to answer.
    let seen = due_wait(1_200);
    let witness = Some(HoldWitness {
        reason: HoldReason::Target,
        open: true,
    });
    let activity = target_activity(seen.now_epoch - 900, witness);
    let result = super::account_with_activity(
        &super::PaneState::default(),
        &seen,
        &cadence_knobs(),
        None,
        &activity,
    );
    assert!(result.effects.contains(&super::Effect::WaitChallenge {
        confirmations: 0,
        required: 2,
        wait_age_secs: 1_200,
        state: WaitState::WaitingAgent,
        escalated: false,
    }));
    assert_eq!(
        result.verdict,
        super::Verdict::Quiet(QuietKind::WaitingAgent)
    );
}

#[test]
fn after_a_target_hold_only_a_missing_answer_or_a_failed_delivery_reads_blocked() {
    use crate::watchdog::{HoldReason, HoldWitness, QuietKind, WaitProgress};
    let closed = |reason| {
        Some(HoldWitness {
            reason,
            open: false,
        })
    };
    let asked = WaitProgress::Challenged {
        confirmations: 0,
        required: 2,
    };
    let unanswered = WaitProgress::Lapsed {
        confirmations: 0,
        required: 2,
    };
    let failed = WaitProgress::ChallengeDue {
        confirmations: 0,
        required: 2,
        wait_age_secs: 1_260,
        attempts: 1,
    };
    let (target, unchanged) = (closed(HoldReason::Target), closed(HoldReason::Unchanged));
    for (case, age, progress, witness, reads) in [
        (
            "the question waits for its answer",
            1_260,
            asked,
            target,
            QuietKind::WaitingAgent,
        ),
        (
            "one second before the top step's ceiling",
            2_699,
            asked,
            target,
            QuietKind::WaitingAgent,
        ),
        (
            "the top step's ceiling",
            2_700,
            asked,
            target,
            QuietKind::Blocked,
        ),
        (
            "no answer after one period",
            1_560,
            unanswered,
            target,
            QuietKind::Blocked,
        ),
        (
            "a failed delivery",
            1_260,
            failed,
            target,
            QuietKind::Blocked,
        ),
        (
            "a question after an ordinary hold",
            1_260,
            asked,
            unchanged,
            QuietKind::Blocked,
        ),
        (
            "a question without a hold",
            1_260,
            asked,
            None,
            QuietKind::Blocked,
        ),
    ] {
        let mut seen = due_wait(age);
        seen.wait_progress = progress;
        let result = super::account_with_activity(
            &super::PaneState::default(),
            &seen,
            &cadence_knobs(),
            None,
            &target_activity(PROOF, witness),
        );
        assert_eq!(result.verdict, super::Verdict::Quiet(reads), "{case}");
    }
}

#[test]
fn held_on_reads_only_the_queried_seats_own_wait() {
    use crate::events::Event;
    let line = |actor: &str, slot: &str, state: &str, on: &str| {
        Event::parse_line(&format!(
            r#"{{"ts":"{}","actor":"{actor}","actor_slot":"{slot}","actor_session":"current","action":"state","ref":"{state}"{on}}}"#,
            Timestamp::from_epoch(PROOF)
        ))
        .expect("fixture line")
    };
    // `other` waits on the working `worker`; `lead` is working itself.
    let events = [
        line(
            "other",
            "spawned.2",
            "waiting-agent",
            r#","wait_on":"worker""#,
        ),
        line("lead", "main", "working", ""),
        line("worker", "spawned.1", "working", ""),
    ];
    let seats = [
        ("spawned.2", "other", "other"),
        ("main", "lead", "lead"),
        ("spawned.1", "worker", "worker"),
    ];
    let facts = crate::wait_on::Facts::read(&events, "current", &seats);
    let links = crate::wait_on::Facts::links(&facts);
    assert_eq!(crate::wait_on::held_on(&links, "other"), Some("worker"));
    assert_eq!(crate::wait_on::held_on(&links, "lead"), None);
}

#[test]
fn a_wait_held_record_from_another_actor_is_ordinary_news() {
    use crate::events::Event;
    let summary = crate::watchdog::wait_held_summary(
        crate::watchdog::WaitState::WaitingAgent,
        crate::watchdog::HoldReason::Target,
        Some("worker"),
    );
    let line = |at: i64, rest: &str| {
        Event::parse_line(&format!(
            r#"{{"ts":"{}",{rest}}}"#,
            Timestamp::from_epoch(at)
        ))
        .expect("fixture line")
    };
    let events = [
        line(
            PROOF,
            r#""actor":"lead","actor_slot":"main","actor_session":"current","action":"state","ref":"waiting-agent","wait_on":"worker""#,
        ),
        // A peer writes the watchdog's action name to the waiter: not the
        // watchdog's telemetry, so it is news like any unknown record.
        line(
            PROOF + 900,
            &format!(
                r#""actor":"peer","actor_slot":"spawned.2","actor_session":"current","action":"wait-held","target":"lead","target_slot":"main","target_session":"current","summary":"{summary}""#
            ),
        ),
    ];
    let reading = crate::watchdog::wait_reading(
        &events,
        "current",
        "main",
        "lead",
        None,
        Timestamp::from_epoch(PROOF + 1_200),
        300,
        2,
        crate::watchdog::WaitState::WaitingAgent,
    );
    assert_eq!(reading.held, None);
    assert!(!reading.quiet.unchanged, "news after the proof");
}

#[test]
fn the_wake_settle_holds_wait_held_but_never_a_journal_only_effect() {
    use super::Effect;
    assert!(
        Effect::WaitHeld {
            reason: crate::watchdog::HoldReason::Target,
            on: Some("worker".to_owned()),
        }
        .held_while_settling()
    );
    // Effects that never reach the seat still apply in the settle.
    for kept in [
        Effect::Emit {
            action: "alert",
            summary: "kept".to_owned(),
        },
        Effect::Notify("kept".to_owned()),
        Effect::Note("kept".to_owned()),
        Effect::QuotaRefresh,
        Effect::ReconcileWedge,
    ] {
        assert!(!kept.held_while_settling(), "{kept:?}");
    }
}

#[test]
fn a_real_cycle_journals_a_blocked_unchanged_hold_under_its_own_state() {
    let seats = Seats::new("waithold-blocked");
    let now = Timestamp::now().epoch();
    // Blocked four hundred seconds ago: the challenge is due and the proof
    // is still inside the unchanged hold's three cadences.
    seats.record(
        now - 400,
        "lead",
        "main",
        r#""action":"state","ref":"blocked","summary":"needs a ruling""#,
    );
    let mut carry = watched_before(&seats);
    let err = seats.cycle(&mut carry);
    assert_eq!(seats.held(), ["lead blocked held: unchanged"], "{err}");
    assert_eq!(seats.challenged(), 0, "{err}");
}

/// A daemon that already observed the lead pane without a proof, so the next
/// proof's frame starts unmoved and its first settled capture is its baseline.
fn watched_before(seats: &Seats) -> Carry {
    let mut carry = Carry::new();
    carry.panes.push((
        seats.rig.pane.clone(),
        super::PaneState {
            identity: Some(crate::watchdog::quiet_hash("main\nlead")),
            proof_frame: Some(super::ProofFrame::default()),
            ..super::PaneState::default()
        },
    ));
    carry
}

/// Capture the delivery boundary in the private fixture. The daemon still
/// chooses, renders and dispatches the challenge through its ordinary path.
fn capture_challenge(seats: &Seats) {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let mut helper = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(seats.meta.join(super::HELPER_NAME))
        .expect("create the private fixture helper");
    helper
        .write_all(
            b"#!/bin/sh\n\
            if [ \"$1\" = lead ]; then\n\
            printf '%s\\n' \"$_AE_EVENT_ACTION\" >> \"$(dirname \"$0\")/delivery\"\n\
            if [ \"$_AE_EVENT_ACTION\" = wait-challenge ]; then\n\
            printf '%s\\n' \"$2\" >> \"$(dirname \"$0\")/challenge\"\n\
            fi\n\
            fi\n",
        )
        .expect("write the private fixture helper");
}

fn ceiling_cycle(
    tag: &str,
    target: &str,
    age: i64,
    superseded: bool,
    cadence: u64,
) -> (Seats, String, String) {
    let seats = Seats::new(tag);
    capture_challenge(&seats);
    let now = Timestamp::now().epoch();
    seats.record(
        now - age - 1,
        "worker",
        "spawned.1",
        r#""action":"state","ref":"working","summary":"building""#,
    );
    seats.record(
        now - age,
        "lead",
        "main",
        &format!(
            r#""action":"state","ref":"waiting-agent","summary":"waits on worker","wait_on":"{target}""#
        ),
    );
    if superseded {
        seats.record(
            now - age + 1,
            "worker",
            "spawned.1",
            r#""action":"memo","ref":"progress","summary":"newer than the declaration""#,
        );
    }
    let (state, err) = ceiling_read(&seats, cadence);
    (seats, state, err)
}

/// One real cycle: the state it paints on the lead's pane, and its notes.
fn ceiling_read(seats: &Seats, cadence: u64) -> (String, String) {
    let mut carry = Carry::new();
    carry.pending = super::PendingCycle::new(crate::transport::observe_session_identity(
        &seats.rig.server,
        "current",
    ));
    assert!(
        carry.pending.session_id().is_some(),
        "private session identity"
    );
    let knobs = Knobs {
        idle_nudge_secs: cadence,
        ..Knobs::default()
    };
    let err = seats.cycle_for(&mut carry, SeatLaunch::from("L1"), knobs);
    super::flush_cycle(&seats.rig.server, &mut carry);
    let state = seats
        .rig
        .option("-p", &seats.rig.pane, crate::theme::PANE_STATE_OPTION);
    (state, err)
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "reads only the receipt from this test's private send helper"
)]
fn a_real_cycle_extends_only_a_wait_with_a_current_local_working_target() {
    for (tag, target, age, superseded, escalated) in [
        ("ceiling-bare", "worker", 1_500, false, false),
        ("ceiling-local", "current:worker", 1_500, false, false),
        ("ceiling-news", "worker", 1_500, true, true),
        ("ceiling-aged", "worker", 3_900, false, true),
    ] {
        let (seats, state, err) = ceiling_cycle(tag, target, age, superseded, 300);
        let challenge = std::fs::read_to_string(seats.meta.join("challenge"))
            .expect("the due challenge reached the fixture helper");
        assert!(
            challenge.contains(&format!("waiting-agent on {target}")),
            "{tag}: {challenge}"
        );
        let expected = if escalated {
            "needs you (blocked)".to_owned()
        } else {
            format!("waiting on {target}")
        };
        assert_eq!(border_words(&state), expected, "{tag}: {err}");
        assert_eq!(
            challenge.contains("Reads blocked: past the ceiling."),
            escalated,
            "{tag}: {challenge}"
        );
        assert_eq!(seats.held(), Vec::<String>::new(), "{tag}: {err}");
    }
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "inspects only the receipt path in this test's private session"
)]
fn a_real_cycle_at_zero_cadence_extends_attention_with_delivery_off() {
    // Leave the first live-clock sample margin for scheduling. The list
    // fixture pins the exact 3599/3600 boundary with a controlled timestamp.
    for (tag, age, expected) in [
        ("ceiling-zero-before", 3_500, "waiting on worker"),
        ("ceiling-zero-at", 3_600, "needs you (blocked)"),
    ] {
        let (seats, state, err) = ceiling_cycle(tag, "worker", age, false, 0);
        assert_eq!(border_words(&state), expected, "{tag}: {err}");
        assert!(
            !seats.meta.join("delivery").exists(),
            "{tag}: zero cadence must disable both the challenge and the nudge"
        );
    }
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "reads only the receipt from this test's private send helper"
)]
fn a_real_cycle_asks_after_a_target_hold_and_does_not_read_blocked() {
    let seats = Seats::new("ceiling-released");
    capture_challenge(&seats);
    let now = Timestamp::now().epoch();
    seats.waiting(now);
    // Newer than the worker's own declaration, so the ceiling is the own
    // rung's twenty minutes, and too old to hold the wait any longer.
    seats.record(
        now - 1_190,
        "worker",
        "spawned.1",
        r#""action":"memo","ref":"progress","summary":"newer than the declaration""#,
    );
    let hold = crate::watchdog::wait_held_summary(
        crate::watchdog::WaitState::WaitingAgent,
        crate::watchdog::HoldReason::Target,
        Some("worker"),
    );
    seats.append(&format!(
        r#"{{"ts":"{}","actor":"watchdog","action":"wait-held","target":"lead","ref":"L1","actor_session":"current","summary":"{hold}"}}"#,
        Timestamp::from_epoch(now - 900)
    ));
    let (state, err) = ceiling_read(&seats, 300);
    let challenge = std::fs::read_to_string(seats.meta.join("challenge"))
        .expect("the due challenge reached the fixture helper");
    assert!(
        challenge.contains("waiting-agent on worker"),
        "{challenge}, {err}"
    );
    assert!(!challenge.contains("Reads blocked"), "{challenge}");
    assert_eq!(border_words(&state), "waiting on worker", "{err}");
}

/// What the pane border says behind the glyph.
fn border_words(state: &str) -> &str {
    state
        .split_once("#[default] ")
        .map_or(state, |(_, words)| words)
}

/// One real cycle over a lead that declared `waiting-agent` a minute ago, with `rest` as the
/// tail of that record: the words of its pane border, and the notes of the cycle.
fn border_of_a_wait(tag: &str, rest: &str) -> (String, String) {
    let (state, err) = painted_wait(&Seats::new(tag), rest);
    (border_words(&state).to_owned(), err)
}

/// [`border_of_a_wait`] over `seats`: the whole state that the cycle paints, and its notes.
fn painted_wait(seats: &Seats, rest: &str) -> (String, String) {
    capture_challenge(seats);
    let now = Timestamp::now().epoch();
    seats.record(
        now - 61,
        "worker",
        "spawned.1",
        r#""action":"state","ref":"working","summary":"building""#,
    );
    seats.record(
        now - 60,
        "lead",
        "main",
        &format!(r#""action":"state","ref":"waiting-agent","summary":"needs a result"{rest}"#),
    );
    ceiling_read(seats, 300)
}

/// The border names the target that the seat declared, in the spelling of the declaration, as
/// `ae list` does (#237). A target that is not there may carry the mark of `ae list` too.
#[test]
fn a_real_cycle_names_the_declared_target_on_the_border() {
    for (tag, target) in [
        ("border-seat", "worker"),
        ("border-own", "current:worker"),
        ("border-other", "elsewhere:helper"),
        ("border-session", "@elsewhere"),
        ("border-role", "@orchestrator"),
    ] {
        let (words, err) = border_of_a_wait(tag, &format!(r#","wait_on":"{target}""#));
        let named = format!("waiting on {target}");
        assert!(
            words == named || words == format!("{named} (not found)"),
            "{tag}: {words:?}, {err}"
        );
    }
}

/// A wait that names nobody keeps the words of today. So does a name that the grammar refuses:
/// a border is a tmux format, and the journal is a file that anybody can edit.
#[test]
fn a_real_cycle_draws_a_wait_without_a_usable_name_as_before() {
    for (tag, rest) in [
        ("border-untyped", ""),
        ("border-hostile", r##","wait_on":"#[bg=red]worker""##),
        ("border-command", r#","wait_on":"worker#(id)""#),
    ] {
        let (words, err) = border_of_a_wait(tag, rest);
        assert_eq!(words, "waiting on an agent", "{tag}: {err}");
    }
}

/// A job of the seat's own client changes the mark of a quiet seat and never its words
/// (docs/internals/theme.md). A lead that waits while its job runs therefore names the target too,
/// as `ae list` does.
#[test]
fn a_real_cycle_names_the_declared_target_while_a_job_of_the_seat_runs() {
    // The job leads its own session, as a background command of a client does. It ends with the
    // pane of the client, so no run leaves it behind.
    const CLIENT: &str = r#"exec perl -MPOSIX=setsid -e 'my $job = fork; if (!$job) { setsid; exec "sleep", "120" } $SIG{HUP} = sub { kill "TERM", $job; exit }; sleep 120'"#;
    let mut seats = Seats::new("border-job");
    seats.roster = crate::meta::Meta::parse("schema=2\nseat.main=lead\nagent_bin.main=perl\n")
        .roster()
        .to_vec();
    let pane = seats.rig.pane.as_str();
    seats.rig.must(&["respawn-pane", "-k", "-t", pane, CLIENT]);
    let client: u32 = seats
        .rig
        .must(&["display-message", "-p", "-t", pane, "#{pane_pid}"])
        .trim()
        .parse()
        .expect("the process of the client");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while crate::procs::task_running(crate::procs::stat_snapshot().as_deref(), client, "perl")
        != Some(true)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the job of the client never ran"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (state, err) = painted_wait(&seats, r#","wait_on":"worker""#);
    let mark = crate::theme::Mark::Background;
    assert!(
        state.contains(mark.glyph(true)) || state.contains(mark.glyph(false)),
        "the premise, the mark of a job: {state}, {err}"
    );
    assert_eq!(border_words(&state), "waiting on worker", "{err}");
}

/// One real cycle over a lead that answered its only ask and declared `done`
/// six periods ago: its `done-held` rows, the turns sent to its pane, and the
/// daemon's notes. `torn` ends the journal with a row nobody can read.
fn answered_done_cycle(tag: &str, torn: bool) -> (Vec<String>, String, String) {
    later_done_cycle(tag, torn, |_, _| {})
}

/// [`answered_done_cycle`] with the rows that `later` adds after the `done`.
#[allow(
    clippy::disallowed_methods,
    reason = "reads only the receipt from this test's private send helper"
)]
fn later_done_cycle(
    tag: &str,
    torn: bool,
    later: impl Fn(&Seats, i64),
) -> (Vec<String>, String, String) {
    let seats = Seats::new(tag);
    capture_challenge(&seats);
    let now = Timestamp::now().epoch();
    seats.record(
        now - 2_000,
        "worker",
        "spawned.1",
        r#""action":"ask","target":"lead","ref":"ae-1","target_slot":"main","target_session":"current","summary":"status?""#,
    );
    seats.record(
        now - 1_900,
        "lead",
        "main",
        r#""action":"reply","target":"worker","ref":"ae-1","target_slot":"spawned.1","target_session":"current","summary":"all green""#,
    );
    seats.record(
        now - 1_800,
        "lead",
        "main",
        r#""action":"state","ref":"done","summary":"reported""#,
    );
    later(&seats, now);
    if torn {
        crate::store::open(&seats.meta)
            .append_event("{\"ts\":\"torn\n")
            .expect("owned journal append");
    }
    let mut carry = watched_before(&seats);
    let err = seats.cycle_for(&mut carry, SeatLaunch::from("L1"), Knobs::default());
    let held = read_events(&seats.meta)
        .into_iter()
        .filter(|event| event.action == crate::watchdog::DONE_HELD_ACTION)
        .map(|event| {
            format!(
                "{} {} {}",
                event.target.unwrap_or_default(),
                event.reference.unwrap_or_default(),
                event.summary.unwrap_or_default()
            )
        })
        .collect();
    let sent = std::fs::read_to_string(seats.meta.join("delivery")).unwrap_or_default();
    (held, sent, err)
}

#[test]
fn a_real_cycle_holds_the_done_of_an_answered_seat_and_sends_nothing() {
    let (held, sent, err) = answered_done_cycle("done-answered", false);
    assert_eq!(held, ["lead L1 confirmation 1/2"], "{sent}, {err}");
    assert_eq!(sent, "", "{err}");
}

#[test]
fn a_real_cycle_asks_an_answered_done_when_a_journal_row_is_unreadable() {
    // The row nobody can read may be a request.
    let (held, sent, err) = answered_done_cycle("done-torn", true);
    assert_eq!(held, Vec::<String>::new(), "{err}");
    assert!(sent.contains("done-challenge"), "{sent:?}, {err}");
}

#[test]
fn a_real_cycle_asks_the_last_confirmation_when_a_row_after_the_held_first_is_unreadable() {
    let first = |seats: &Seats, now: i64| {
        seats.append(&format!(
            r#"{{"ts":"{}","actor":"watchdog","action":"done-held","target":"lead","ref":"L1","actor_session":"current","summary":"confirmation 1/2"}}"#,
            Timestamp::from_epoch(now - 15)
        ));
    };
    let both = ["lead L1 confirmation 1/2", "lead L1 confirmation 2/2"];
    let (held, sent, err) = later_done_cycle("done-first-held", false, first);
    assert_eq!(held, both, "{sent}, {err}");
    assert_eq!(sent, "", "{err}");
    // The requests alone gave the first one, and the row nobody can read may
    // be a request. The seat itself has not answered yet.
    let (held, sent, err) = later_done_cycle("done-first-torn", true, first);
    assert_eq!(held, both[..1], "{err}");
    assert!(sent.contains("done-challenge"), "{sent:?}, {err}");
}
