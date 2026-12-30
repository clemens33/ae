//! Independent acceptance for #315: information preserves an established proof
//! hold. And for the answered request as the proof of a `done`: a seat that
//! answered every request it got, on a pane that has not moved since, confirms
//! without a question.

use super::{
    Accounting, Activity, Effect, FrameVerdict, HarnessObservation, Knobs, Observation, PaneState,
    ProofFrame, account_with_activity, done_held_due,
};
use crate::events::Event;
use crate::harness_state::HarnessState;
use crate::procs::Descendancy;
use crate::time::Timestamp;
use crate::watchdog::{
    DoneProgress, QuietKind, WaitProgress, WaitState, done_progress, done_progress_proof,
    wait_progress_proof,
};

/// A seat's name and slot in session `demo`.
type Named = (&'static str, &'static str);

/// The seat under test: a worker. The #315 rows name no slot at all.
const SEAT: Named = ("seat", "spawned.3");
const LEAD: Named = ("lead", "main");
const OTHER: Named = ("other", "spawned.4");

#[derive(Clone, Copy, Debug)]
enum State {
    Waiting,
    Blocked,
    Done,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting-agent",
            Self::Blocked => "blocked",
            Self::Done => "done",
        }
    }

    fn quiet(self) -> QuietKind {
        match self {
            Self::Waiting => QuietKind::WaitingAgent,
            Self::Blocked => QuietKind::Blocked,
            Self::Done => QuietKind::Done,
        }
    }
}

fn row(at: i64, actor: &str, action: &str, reference: Option<&str>, target: Option<&str>) -> Event {
    let mut event =
        Event::parse_line(r#"{"ts":"2026-11-07T00:00:00Z","actor":"seat","action":"state"}"#)
            .expect("a parsed journal fixture");
    event.ts = Timestamp::from_epoch(at);
    event.actor = actor.to_owned();
    event.action = action.to_owned();
    event.reference = reference.map(str::to_owned);
    event.target = target.map(str::to_owned);
    event
}

fn declaration(at: i64, state: State) -> Event {
    row(at, "seat", "state", Some(state.name()), None)
}

fn information(at: i64, kind: usize) -> Event {
    match kind {
        0 => row(at, "peer", "send", None, Some("seat")),
        1 => row(at, "seat", "send", None, Some("peer")),
        2 => row(at, "seat", "memo", None, None),
        3 => row(at, "seat", "reply", Some("peer-request"), Some("peer")),
        _ => panic!("the four information cases are explicit"),
    }
}

fn journal(state: State, credited: bool) -> (Vec<Event>, i64) {
    let mut events = vec![declaration(1000, state)];
    if credited || matches!(state, State::Done) {
        let mut challenge = row(
            1300,
            "watchdog",
            if matches!(state, State::Done) {
                "done-challenge"
            } else {
                "wait-challenge"
            },
            Some("launch-315"),
            Some("seat"),
        );
        challenge.summary = Some(if matches!(state, State::Done) {
            "confirmation 1/2".to_owned()
        } else {
            format!("{} confirmation 1/2", state.name())
        });
        events.push(challenge);
        events.push(declaration(1310, state));
        (events, 1310)
    } else {
        (events, 1000)
    }
}

fn observation(now: i64, state: State) -> Observation {
    Observation {
        now_epoch: now,
        hash: 7,
        harness: HarnessObservation {
            frame: HarnessState::Idle,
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
        quiet: Some(state.quiet()),
        ended_wait: None,
        done_progress: DoneProgress::None,
        wait_progress: WaitProgress::None,
        wait_rung: 0,
        wait_ends_elsewhere: false,
        target_moved: None,
        descendancy: Descendancy::Present,
        launch_attempt: crate::tmux::Evidence::Silent,
        outstanding_alert: None,
        unreachable: false,
        failed_elsewhere: false,
        prompt_named: false,
        start: None,
        last_actor_event_age_secs: 10_000,
        declared_age_secs: 0,
        suspended: crate::watchdog::Suspensions::default(),
        sweep: None,
        own_work: crate::session::OwnWork::default(),
        auto_in_flight: None,
        auto_deadline: None,
    }
}

fn cycle(
    prior: &PaneState,
    events: &[Event],
    state: State,
    mut seen: Observation,
    painting: Option<i64>,
) -> Accounting {
    let now = Timestamp::from_epoch(seen.now_epoch);
    let proof = match state {
        State::Done => {
            let (progress, proof) = done_progress_proof(
                events,
                "demo",
                SEAT.1,
                SEAT.0,
                Some("launch-315"),
                now,
                300,
                2,
            );
            seen.done_progress = progress;
            proof
        }
        State::Waiting | State::Blocked => {
            let (progress, proof) = wait_progress_proof(
                events,
                "demo",
                SEAT.1,
                SEAT.0,
                Some("launch-315"),
                now,
                300,
                2,
                if matches!(state, State::Waiting) {
                    WaitState::WaitingAgent
                } else {
                    WaitState::Blocked
                },
            );
            seen.wait_progress = progress;
            proof
        }
    };
    seen.declared_age_secs = proof.proof.map_or(0, |at| {
        u64::try_from(seen.now_epoch - at.epoch()).expect("a nonnegative declaration age")
    });
    account_with_activity(
        prior,
        &seen,
        &Knobs::default(),
        None,
        &Activity {
            proof: Some(proof),
            painting,
            ..Activity::default()
        },
    )
}

fn established(events: &[Event], state: State, at: i64) -> PaneState {
    // A running watchdog sees a new proof, then a successful non-Busy read
    // one full interval later. No settled knowledge is planted in the fixture.
    let initial = PaneState {
        identity: Some(1),
        proof_frame: Some(ProofFrame::default()),
        ..PaneState::default()
    };
    let fresh = cycle(&initial, events, state, observation(at, state), None);
    let stable = cycle(
        &fresh.next,
        events,
        state,
        observation(at + 60, state),
        None,
    );
    let frame = stable.next.proof_frame.expect("the proof was observed");
    assert_eq!(frame.baseline, Some(7));
    assert!(frame.settled && !frame.moved);
    stable.next
}

fn assert_challenge(booked: &Accounting, state: State, challenge: bool) {
    let pushed = booked.effects.iter().any(|effect| match state {
        State::Done => matches!(effect, Effect::DoneChallenge { .. }),
        State::Waiting | State::Blocked => matches!(effect, Effect::WaitChallenge { .. }),
    });
    assert_eq!(pushed, challenge, "{state:?}: {:?}", booked.effects);
    if matches!(state, State::Done) {
        let held = booked
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::DoneHeld { .. }));
        assert_eq!(
            held, !challenge,
            "last done confirmation: {:?}",
            booked.effects
        );
    }
}

#[test]
fn information_in_the_last_interval_preserves_a_due_wait_hold() {
    for state in [State::Waiting, State::Blocked] {
        for kind in 0..4 {
            for information_at in [1241, 1270, 1299, 1300] {
                let (mut events, at) = journal(state, false);
                let prior = established(&events, state, at);
                events.push(information(information_at, kind));
                let booked = cycle(&prior, &events, state, observation(1300, state), None);
                assert_challenge(&booked, state, false);
            }
        }
    }
}

#[test]
fn repeated_information_holds_each_due_cycle_but_never_renews_the_wait_ceiling() {
    for state in [State::Waiting, State::Blocked] {
        let (mut events, at) = journal(state, false);
        let mut prior = established(&events, state, at);
        for now in [1300, 1330, 1360, 1600, 1899, 1900] {
            events.push(information(now - 1, 2));
            let booked = cycle(&prior, &events, state, observation(now, state), None);
            assert_challenge(&booked, state, now == 1900);
            prior = booked.next;
        }
    }
}

#[test]
fn an_information_record_preserves_the_credited_wait_spacing_and_hold() {
    for state in [State::Waiting, State::Blocked] {
        let (mut events, at) = journal(state, true);
        let prior = established(&events, state, at);
        events.push(information(1880, 0));
        let before_due = cycle(&prior, &events, state, observation(1909, state), None);
        assert_challenge(&before_due, state, false);
        let due = cycle(
            &before_due.next,
            &events,
            state,
            observation(1910, state),
            None,
        );
        assert_challenge(&due, state, false);
        let expired = cycle(&due.next, &events, state, observation(2210, state), None);
        assert_challenge(&expired, state, true);
    }
}

#[test]
fn information_preserves_done_held_after_a_real_answered_challenge() {
    for kind in 0..4 {
        let state = State::Done;
        let (mut events, at) = journal(state, true);
        let prior = established(&events, state, at);
        events.push(information(1580, kind));
        let booked = cycle(&prior, &events, state, observation(1610, state), None);
        assert_challenge(&booked, state, false);
    }
}

#[test]
fn busy_at_the_end_of_the_new_settle_window_ends_both_holds() {
    for state in [State::Waiting, State::Blocked, State::Done] {
        let (mut events, at) = journal(state, false);
        let prior = established(&events, state, at);
        let due = at + 300;
        events.push(information(due - 30, 1));
        let resettling = cycle(&prior, &events, state, observation(due, state), None);
        let mut busy = observation(due + 30, state);
        busy.harness.frame = HarnessState::Busy;
        let booked = cycle(&resettling.next, &events, state, busy, None);
        assert_challenge(&booked, state, true);
        events.push(information(due + 31, 2));
        let later = cycle(
            &booked.next,
            &events,
            state,
            observation(due + 60, state),
            None,
        );
        assert_challenge(&later, state, true);
    }
}

#[test]
fn a_hash_change_after_the_retaken_baseline_ends_both_holds() {
    for state in [State::Waiting, State::Blocked, State::Done] {
        let (mut events, at) = journal(state, false);
        let prior = established(&events, state, at);
        let due = at + 300;
        events.push(information(due - 30, 0));
        let resettling = cycle(&prior, &events, state, observation(due, state), None);
        let mut retake = observation(due + 30, state);
        retake.hash = 8;
        let baseline = cycle(&resettling.next, &events, state, retake, None);
        let mut changed = observation(due + 90, state);
        changed.hash = 9;
        let moved = cycle(&baseline.next, &events, state, changed.clone(), None);
        assert_challenge(&moved, state, true);
        events.push(information(due + 91, 2));
        changed.now_epoch = due + 120;
        let later = cycle(&moved.next, &events, state, changed, None);
        assert_challenge(&later, state, true);
    }
}

#[test]
fn information_cannot_forget_motion_observed_before_the_settle_point_moves() {
    for state in [State::Waiting, State::Blocked, State::Done] {
        let (mut events, at) = journal(state, false);
        let prior = established(&events, state, at);
        let mut changed = observation(at + 120, state);
        changed.hash = 8;
        let moved = cycle(&prior, &events, state, changed.clone(), None);
        events.push(information(at + 280, 3));
        changed.now_epoch = at + 300;
        let due = cycle(&moved.next, &events, state, changed, None);
        assert_challenge(&due, state, true);
    }
}

#[test]
fn a_failed_capture_after_information_does_not_hold_and_does_not_destroy_prior_knowledge() {
    for state in [State::Waiting, State::Blocked, State::Done] {
        let (mut events, at) = journal(state, false);
        let prior = established(&events, state, at);
        let due = at + 300;
        events.push(information(due - 30, 2));
        let resettling = cycle(&prior, &events, state, observation(due, state), None);
        let mut failed = observation(due + 1, state);
        failed.capture_ok = false;
        let unread = cycle(&resettling.next, &events, state, failed, None);
        assert_challenge(&unread, state, true);
        assert_eq!(unread.next.proof_frame, resettling.next.proof_frame);
        let recovered = cycle(
            &unread.next,
            &events,
            state,
            observation(due + 2, state),
            None,
        );
        assert_challenge(&recovered, state, false);
    }
}

#[test]
fn information_before_any_clean_baseline_cannot_create_a_hold() {
    for state in [State::Waiting, State::Blocked, State::Done] {
        let (mut events, at) = journal(state, false);
        let initial = PaneState {
            identity: Some(1),
            proof_frame: Some(ProofFrame::default()),
            ..PaneState::default()
        };
        let fresh = cycle(&initial, &events, state, observation(at, state), None);
        events.push(information(at + 280, 2));
        let due = cycle(
            &fresh.next,
            &events,
            state,
            observation(at + 300, state),
            None,
        );
        assert_challenge(&due, state, true);
    }
}

#[test]
fn a_restart_cannot_recover_a_hold_from_information_alone() {
    for state in [State::Waiting, State::Blocked, State::Done] {
        let (mut events, at) = journal(state, false);
        let prior = PaneState {
            identity: Some(1),
            ..PaneState::default()
        };
        events.push(information(at + 280, 0));
        let due = cycle(&prior, &events, state, observation(at + 300, state), None);
        assert_challenge(&due, state, true);
        let later = cycle(
            &due.next,
            &events,
            state,
            observation(at + 360, state),
            None,
        );
        assert_challenge(&later, state, true);
    }
}

#[test]
fn new_watchdog_painting_keeps_an_established_hold_during_resettling() {
    for state in [State::Waiting, State::Blocked, State::Done] {
        let (events, at) = journal(state, false);
        let prior = established(&events, state, at);
        let booked = cycle(
            &prior,
            &events,
            state,
            observation(at + 300, state),
            Some(at + 280),
        );
        assert_challenge(&booked, state, false);
    }
}

#[test]
fn information_never_replaces_the_first_real_done_challenge() {
    let state = State::Done;
    let mut events = vec![declaration(1000, state)];
    let prior = established(&events, state, 1000);
    events.push(information(2780, 2));
    let due = cycle(&prior, &events, state, observation(2800, state), None);
    assert_challenge(&due, state, true);
}

#[test]
fn actionable_news_during_resettling_still_ends_the_blocked_hold() {
    for action in ["ask", "review"] {
        let state = State::Blocked;
        let (mut events, at) = journal(state, false);
        let prior = established(&events, state, at);
        events.push(information(1270, 2));
        let resettling = cycle(&prior, &events, state, observation(1300, state), None);
        events.push(row(1301, "peer", action, Some("news"), Some("seat")));
        let due = cycle(
            &resettling.next,
            &events,
            state,
            observation(1302, state),
            None,
        );
        assert_challenge(&due, state, true);
    }
}

/// One journal row with exactly the members its product writer gives it.
fn wire(at: i64, members: &str) -> Event {
    Event::parse_line(&format!(
        r#"{{"ts":"{}",{members}}}"#,
        Timestamp::from_epoch(at)
    ))
    .expect("a journal row in the product's shape")
}

/// A tracked record: a request, its reply, its withdrawal or its acceptance.
fn tracked(at: i64, action: &str, id: &str, from: Named, to: Named) -> Event {
    wire(
        at,
        &format!(
            r#""actor":"{}","action":"{action}","target":"{}","ref":"{id}","actor_slot":"{}","actor_session":"demo","target_slot":"{}","target_session":"demo","summary":"words""#,
            from.0, to.0, from.1, to.1
        ),
    )
}

fn request(at: i64, action: &str, id: &str) -> Event {
    tracked(at, action, id, LEAD, SEAT)
}

fn reply(at: i64, id: &str) -> Event {
    tracked(at, "reply", id, SEAT, LEAD)
}

/// The watchdog's own row for a done confirmation it did not ask for.
fn held(at: i64, launch: &str, confirmation: u8) -> Event {
    wire(
        at,
        &format!(
            r#""actor":"watchdog","action":"done-held","target":"seat","ref":"{launch}","actor_session":"demo","summary":"confirmation {confirmation}/2""#
        ),
    )
}

/// The human's console asks and the seat replies. The console is an asker
/// without a slot, so neither row routes back to a seat.
fn console_ask() -> Vec<Event> {
    let console = crate::tracked::CONSOLE_SINK;
    vec![
        wire(
            100,
            &format!(
                r#""actor":"{console}","action":"ask","target":"seat","ref":"a","actor_session":"demo","target_slot":"spawned.3","target_session":"demo","summary":"words""#
            ),
        ),
        wire(
            900,
            &format!(
                r#""actor":"seat","action":"reply","target":"{console}","ref":"a","actor_slot":"spawned.3","actor_session":"demo","target_session":"demo","summary":"words""#
            ),
        ),
    ]
}

/// The common worker: one assignment, its report, then `done`.
fn answered() -> Vec<Event> {
    vec![
        request(100, "assign", "a"),
        reply(900, "a"),
        declaration(1000, State::Done),
    ]
}

/// Whether the FIRST done question, due at 2800, is held on an unmoved pane.
fn first_question_held(events: &[Event], required: u8) -> bool {
    let (progress, proof) = done_progress_proof(
        events,
        "demo",
        SEAT.1,
        SEAT.0,
        Some("launch-315"),
        Timestamp::from_epoch(2800),
        300,
        required,
    );
    assert!(
        matches!(
            progress,
            DoneProgress::ChallengeDue {
                confirmations: 0,
                ..
            }
        ),
        "the first question is due: {progress:?}"
    );
    done_held_due(progress, proof, FrameVerdict::Unmoved)
}

#[test]
fn an_answered_request_holds_the_first_done_question() {
    let done = declaration(1000, State::Done);
    let journals = [
        (
            "an assignment",
            vec![request(100, "assign", "a"), reply(900, "a"), done.clone()],
        ),
        (
            "an ask",
            vec![request(100, "ask", "a"), reply(900, "a"), done.clone()],
        ),
        (
            "a review",
            vec![request(100, "review", "a"), reply(900, "a"), done.clone()],
        ),
        (
            "the reply follows the done",
            vec![request(100, "assign", "a"), done.clone(), reply(1010, "a")],
        ),
        (
            "one replied, one withdrawn by its asker",
            vec![
                request(100, "assign", "a"),
                request(200, "ask", "b"),
                tracked(300, "cancel", "b", LEAD, SEAT),
                reply(900, "a"),
                done.clone(),
            ],
        ),
        ("an ask from the human's console", {
            let mut events = console_ask();
            events.push(done.clone());
            events
        }),
        (
            "a later done without a new request",
            vec![
                request(100, "assign", "a"),
                reply(200, "a"),
                declaration(210, State::Done),
                row(300, "seat", "state", Some("working"), None),
                done.clone(),
            ],
        ),
        (
            "a request after an earlier done, answered too",
            vec![
                request(100, "assign", "a"),
                reply(200, "a"),
                declaration(210, State::Done),
                request(300, "ask", "b"),
                reply(900, "b"),
                done,
            ],
        ),
    ];
    for (case, events) in journals {
        for required in [1, 2] {
            assert!(
                first_question_held(&events, required),
                "{case}, {required} required"
            );
        }
    }
}

#[test]
fn a_missing_open_or_unreadable_request_still_asks_the_done_question() {
    let done = declaration(1000, State::Done);
    let journals = [
        ("no request", vec![done.clone()]),
        (
            "only information",
            vec![information(800, 0), information(900, 3), done.clone()],
        ),
        (
            "one of two is open",
            vec![
                request(100, "assign", "a"),
                request(200, "ask", "b"),
                reply(900, "a"),
                done.clone(),
            ],
        ),
        (
            "the request after an earlier done is open",
            vec![
                request(100, "assign", "a"),
                reply(200, "a"),
                declaration(210, State::Done),
                request(300, "ask", "b"),
                done.clone(),
            ],
        ),
        (
            "another seat's reply",
            vec![
                request(100, "ask", "a"),
                tracked(900, "reply", "a", OTHER, LEAD),
                done.clone(),
            ],
        ),
        (
            "a reply to another request",
            vec![request(100, "ask", "a"), reply(900, "b"), done.clone()],
        ),
        (
            "an acceptance still owes the reply",
            vec![
                request(100, "ask", "a"),
                tracked(900, "accept", "a", SEAT, LEAD),
                done.clone(),
            ],
        ),
        (
            "another seat's answered request",
            vec![
                tracked(100, "ask", "a", LEAD, OTHER),
                tracked(900, "reply", "a", OTHER, LEAD),
                done.clone(),
            ],
        ),
        (
            "the seat's own answered question",
            vec![
                tracked(100, "ask", "a", SEAT, LEAD),
                tracked(900, "reply", "a", LEAD, SEAT),
                done.clone(),
            ],
        ),
        (
            "a request without an id, which no reply can answer",
            vec![
                request(100, "assign", "a"),
                reply(200, "a"),
                wire(
                    300,
                    r#""actor":"lead","action":"ask","target":"seat","actor_slot":"main","actor_session":"demo","target_slot":"spawned.3","target_session":"demo","summary":"words""#,
                ),
                done,
            ],
        ),
    ];
    for (case, events) in journals {
        assert!(!first_question_held(&events, 2), "{case}");
    }
}

#[test]
fn a_reused_worker_slot_counts_only_the_requests_of_its_present_seat() {
    let older: Named = ("older", SEAT.1);
    // The product's retire row names the slot it freed and no session.
    let retired = wire(
        300,
        r#""actor":"lead","action":"retire","target":"older","ref":"6f0d3a52-9a53-4c53-8d0f-2f4f3f0f7c11","target_slot":"spawned.3","summary":"words""#,
    );
    let never_replied = [
        tracked(100, "assign", "old", LEAD, older),
        retired.clone(),
        request(400, "assign", "new"),
        reply(900, "new"),
        declaration(1000, State::Done),
    ];
    assert!(
        first_question_held(&never_replied, 2),
        "the open assignment of a retired seat is not this seat's"
    );
    let replied = [
        tracked(100, "assign", "old", LEAD, older),
        tracked(200, "reply", "old", older, LEAD),
        retired,
        request(400, "assign", "new"),
        declaration(1000, State::Done),
    ];
    assert!(
        !first_question_held(&replied, 2),
        "the reply of a retired seat does not answer for this seat"
    );
}

#[test]
fn both_confirmations_of_an_answered_done_are_held_at_their_time() {
    let state = State::Done;
    let mut events = answered();
    let mut prior = established(&events, state, 1000);
    let hold = |confirmations| {
        vec![Effect::DoneHeld {
            confirmations,
            required: 2,
        }]
    };
    for (now, owed) in [
        (2799, vec![]),
        (2800, hold(0)),
        (3100, hold(1)),
        (3400, vec![]),
    ] {
        let booked = cycle(&prior, &events, state, observation(now, state), None);
        let about_done: Vec<Effect> = booked
            .effects
            .iter()
            .filter(|effect| {
                matches!(
                    effect,
                    Effect::DoneChallenge { .. } | Effect::DoneHeld { .. }
                )
            })
            .cloned()
            .collect();
        assert_eq!(about_done, owed, "at {now}");
        // The writer's half: a held confirmation becomes its journal row.
        for effect in owed {
            if let Effect::DoneHeld { confirmations, .. } = effect {
                events.push(held(now, "launch-315", confirmations + 1));
            }
        }
        prior = booked.next;
    }
}

#[test]
fn an_answered_request_never_replaces_the_look_at_the_pane() {
    let state = State::Done;
    let events = answered();
    let prior = established(&events, state, 1000);
    let mut changed = observation(1120, state);
    changed.hash = 8;
    let mut busy = observation(1120, state);
    busy.harness.frame = HarnessState::Busy;
    for (case, seen) in [("changed", changed), ("busy", busy)] {
        let moved = cycle(&prior, &events, state, seen, None);
        let due = cycle(&moved.next, &events, state, observation(2800, state), None);
        assert_challenge(&due, state, true);
        assert!(
            due.next.proof_frame.is_some_and(|frame| frame.moved),
            "{case}"
        );
    }
    let mut unread = observation(2800, state);
    unread.capture_ok = false;
    assert_challenge(&cycle(&prior, &events, state, unread, None), state, true);
    // A restarted watchdog does not know what the pane did since the done.
    let restarted = PaneState {
        identity: Some(1),
        ..PaneState::default()
    };
    let due = cycle(&restarted, &events, state, observation(2800, state), None);
    assert_challenge(&due, state, true);
}

/// The done confirmations the journal alone proves at 3100, of two.
fn credited(mut events: Vec<Event>, more: Vec<Event>) -> u8 {
    events.extend(more);
    credited_of(&events, 2)
}

/// The same of `required` confirmations.
fn credited_of(events: &[Event], required: u8) -> u8 {
    let progress = done_progress(
        events,
        "demo",
        SEAT.1,
        SEAT.0,
        Some("launch-315"),
        Timestamp::from_epoch(3100),
        300,
        required,
    );
    match progress {
        DoneProgress::None => 0,
        DoneProgress::Confirmed => required,
        DoneProgress::Provisional { confirmations, .. }
        | DoneProgress::ChallengeDue { confirmations, .. }
        | DoneProgress::Challenged { confirmations, .. }
        | DoneProgress::Lapsed { confirmations, .. } => confirmations,
    }
}

#[test]
fn held_rows_confirm_a_done_from_zero_only_for_an_answered_seat() {
    let both = |launch: &str| vec![held(2800, launch, 1), held(3100, launch, 2)];
    let ours = "launch-315";
    assert_eq!(credited(answered(), both(ours)), 2);
    assert_eq!(credited(answered(), vec![held(2800, ours, 1)]), 1);
    assert_eq!(
        credited(answered(), both("launch-other")),
        0,
        "the rows of another incarnation"
    );
    let done = || declaration(1000, State::Done);
    assert_eq!(credited(vec![done()], both(ours)), 0, "no request");
    assert_eq!(
        credited(vec![request(100, "assign", "a"), done()], both(ours)),
        0,
        "an open request"
    );
    let mut question = row(2800, "watchdog", "done-challenge", Some(ours), Some(SEAT.0));
    question.summary = Some("confirmation 1/2".to_owned());
    assert_eq!(
        credited(answered(), vec![question, held(2860, ours, 1)]),
        0,
        "only the seat answers a question it was asked"
    );
    assert_eq!(
        credited(
            answered(),
            vec![
                held(2800, ours, 1),
                request(2900, "ask", "b"),
                reply(2950, "b"),
                declaration(2960, State::Done),
            ],
        ),
        0,
        "a new request ends the older done and its confirmations"
    );
}

#[test]
fn without_a_request_a_held_row_is_only_the_last_after_a_real_answer() {
    let ours = Some("launch-315");
    let summed = |at, action: &str, summary: String| {
        let mut event = row(at, "watchdog", action, ours, Some(SEAT.0));
        event.summary = Some(summary);
        event
    };
    // One required confirmation is the first and the last: nobody answered.
    let mut events = vec![declaration(1000, State::Done)];
    assert!(!first_question_held(&events, 1));
    events.push(summed(2800, "done-held", "confirmation 1/1".to_owned()));
    assert_eq!(credited_of(&events, 1), 0, "one required");
    // The row that would follow one real answer, in its exact words.
    for (required, credit) in [(2, 2), (3, 1)] {
        let events = [
            declaration(1000, State::Done),
            summed(2700, "done-challenge", format!("confirmation 1/{required}")),
            declaration(2710, State::Done),
            summed(3010, "done-held", format!("confirmation 2/{required}")),
        ];
        assert_eq!(
            credited_of(&events, required),
            credit,
            "{required} required"
        );
    }
}

#[test]
fn a_reply_after_a_held_row_earns_nothing_for_that_row() {
    let open = vec![request(100, "assign", "a"), declaration(1000, State::Done)];
    let later = vec![held(2800, "launch-315", 1), reply(2900, "a")];
    assert_eq!(credited(open, later), 0);
}

/// The orchestrator relays to the seat: a console ask with its two relay keys.
fn relay(at: i64) -> Event {
    wire(
        at,
        r#""actor":"console:local","action":"ask","target":"seat","ref":"relay-1","actor_session":"demo","target_slot":"spawned.3","target_session":"demo","relay_origin":"0199c0de-9876-4890-abcd-ef0123456799","relay_mode":"attested","summary":"words""#,
    )
}

/// onecard, lead ruling of 30 December 2026: a relay counts like a peer's
/// message. It asks something, so an idle seat that was done, or that never
/// declared a quiet state, and lets the relay lie is still nudged. A seat that
/// waits for the human keeps its quiet, as after a peer's ask.
///
/// Kills: a relay treated as information; a seat made quiet by a relay.
#[test]
fn an_idle_seat_that_lets_a_relay_lie_is_nudged_unless_it_waits_for_the_human() {
    let state = |name: &str| row(1000, "seat", "state", Some(name), None);
    for (name, before, nudged) in [
        ("done", vec![state("done")], true),
        ("working", vec![state("working")], true),
        ("no declaration", Vec::new(), true),
        ("waiting-user", vec![state("waiting-user")], false),
    ] {
        let mut events = before;
        events.push(relay(1500));
        let quiet = crate::watchdog::latest_relevant_event(&events, "demo", SEAT.1, SEAT.0)
            .and_then(|found| crate::watchdog::quiet_reason(&found));
        let mut seen = observation(10_000, State::Done);
        seen.quiet = quiet;
        let prior = PaneState {
            identity: Some(1),
            idle_since_epoch: Some(9_000),
            ..PaneState::default()
        };
        let booked =
            account_with_activity(&prior, &seen, &Knobs::default(), None, &Activity::default());
        let found = booked
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::Nudge));
        assert_eq!(found, nudged, "{name}: {:?}", booked.effects);
    }
}
