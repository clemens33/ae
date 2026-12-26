//! Frozen dialoganswer P1 acceptance for the episode decision and frame hash.
#![allow(
    clippy::expect_used,
    reason = "the fixture names its own invalid input"
)]

use super::{Cause, Sample, Start, Step, frame_hash, open_episode, step};
use crate::events::{Event, SessionKey};

const SESSION: &str = "d1410a00-1111-4111-8111-111111111111";
const OTHER_SESSION: &str = "d1410a00-2222-4222-8222-222222222222";
const START: &str = "spawned.0:d1410a01-1111-4111-8111-111111111111:123";
const NEXT: &str = "spawned.0:d1410a01-1111-4111-8111-111111111111:124";
const START_AT: &str = "TueDec220600002026";
const NEXT_AT: &str = "TueDec220600012026";
const HASH: &str = "c7264603b2c91c7091086d3191f1bbf1fb3dcd61d63fa2b042828c76ae1ad6ba";
const DIFFERENT_HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const FIRST: &str = "dg-20261222T060000Z-00000001";
const SECOND: &str = "dg-20261222T060000Z-00000002";

fn key() -> SessionKey<'static> {
    SessionKey::new("renamed", SESSION)
}

fn start(id: &str, at: &str) -> Start {
    Start {
        start: id.to_owned(),
        start_at: at.to_owned(),
    }
}

fn unknown(id: &str, at: &str, frame: &str) -> Sample {
    Sample::Unknown {
        start: start(id, at),
        frame: frame.to_owned(),
    }
}

fn current() -> Sample {
    unknown(START, START_AT, HASH)
}

fn decide(events: &[Event], sample: &Sample, streak: u32, modelled: bool) -> Step {
    step(
        events,
        key(),
        "spawned.0",
        "scout",
        sample,
        streak,
        modelled,
    )
}

fn event(action: &str, actor: &str, reference: &str, summary: &str, route: &str) -> Event {
    let row = format!(
        r#"{{"ts":"2026-12-22T06:00:00Z","actor":"{actor}","action":"{action}","target":"scout","target_slot":"spawned.0","target_pane":"%4","ref":"{reference}","summary":"{summary}"{route}}}"#
    );
    Event::parse_line(&row).expect("valid event json")
}

fn route(uuid: &str) -> String {
    // These records predate the rename. Stable uuid + slot must bind them.
    format!(r#", "target_session":"former", "target_session_id":"{uuid}""#)
}

fn opened(id: &str, uuid: &str, at: &str) -> Event {
    event(
        "dialog-stuck",
        "watchdog",
        id,
        &format!("cause=unknown-3 start={START} start_at={at} frame={HASH} profile=fake-codex"),
        &route(uuid),
    )
}

fn cleared(id: &str) -> Event {
    event(
        "dialog-stuck-cleared",
        "watchdog",
        id,
        "why=recovered",
        &route(SESSION),
    )
}

fn dispatched(id: &str, at: &str, frame: &str) -> Event {
    event(
        "reseat-unknown-frame",
        "ae/orchestrator",
        id,
        &format!("start_at={at} frame={frame}"),
        &route(SESSION),
    )
}

#[test]
fn dialoganswer_frame_hash_covers_the_visible_rows_and_canonicalizes_only_trailing_space() {
    // Independently calculated SHA256 of the literal UTF-8 bytes, with no LF.
    assert_eq!(frame_hash("fake agent is starting"), HASH);
    assert_eq!(frame_hash("fake agent is starting  \n\n  \n"), HASH);
    assert_ne!(frame_hash(" fake agent is starting"), HASH);
    assert_ne!(frame_hash("another row\nfake agent is starting"), HASH);
    assert_ne!(frame_hash("fake agent is starting\nnew footer"), HASH);
    assert_ne!(
        frame_hash("fake agent is starting\n\nnew footer"),
        frame_hash("fake agent is starting\nnew footer")
    );
}

#[test]
fn dialoganswer_only_three_consecutive_modelled_unknown_readings_open_by_streak() {
    for count in 0..3 {
        assert!(matches!(decide(&[], &current(), count, true), Step::Hold));
    }
    for count in [3, 4, u32::MAX] {
        assert!(matches!(
            decide(&[], &current(), count, true),
            Step::Open(Cause::Unknown3)
        ));
    }
    assert!(matches!(decide(&[], &current(), 50, false), Step::Hold));
    assert!(matches!(decide(&[], &Sample::Missing, 3, true), Step::Hold));
    assert!(matches!(
        decide(&[], &Sample::Known(start(START, START_AT)), 3, true),
        Step::Hold
    ));
}

#[test]
fn dialoganswer_open_episode_is_scoped_by_uuid_and_complete_route_and_survives_rename() {
    let foreign = opened(FIRST, OTHER_SESSION, START_AT);
    let half = event(
        "dialog-stuck",
        "watchdog",
        FIRST,
        &format!(
            "cause=unknown-3 start={START} start_at={START_AT} frame={HASH} profile=fake-codex"
        ),
        "",
    );
    let wrong_actor = event(
        "dialog-stuck",
        "scout",
        FIRST,
        &format!(
            "cause=unknown-3 start={START} start_at={START_AT} frame={HASH} profile=fake-codex"
        ),
        &route(SESSION),
    );
    let mut rows = vec![foreign, half, wrong_actor];
    assert!(open_episode(&rows, key(), "spawned.0").is_none());
    assert!(matches!(
        decide(&rows, &current(), 3, true),
        Step::Open(Cause::Unknown3)
    ));
    rows.push(opened(SECOND, SESSION, START_AT));
    let ep = open_episode(&rows, key(), "spawned.0").expect("current stable route");
    assert_eq!(ep.id, SECOND);
    assert_eq!(ep.frame, HASH);
    assert_eq!(ep.start.start, START);
    assert_eq!(ep.start.start_at, START_AT);
    assert!(matches!(ep.cause, Cause::Unknown3));
    assert_eq!(ep.at, 3);
    assert!(open_episode(&rows, key(), "spawned.1").is_none());
    assert!(matches!(decide(&rows, &current(), 50, true), Step::Hold));
}

#[test]
fn dialoganswer_open_episode_survives_missing_changed_unknown_and_refusals_until_recovery_or_boundary()
 {
    let rows = vec![
        opened(FIRST, SESSION, START_AT),
        dispatched(START, START_AT, HASH),
    ];
    for sample in [
        Sample::Missing,
        current(),
        unknown(START, START_AT, DIFFERENT_HASH),
    ] {
        assert!(matches!(decide(&rows, &sample, 50, true), Step::Hold));
    }
    assert!(matches!(
        decide(&rows, &Sample::Known(start(START, START_AT)), 0, true),
        Step::Close { id, why: "recovered" } if id == FIRST
    ));
    // Both a different pid and a reused pid with a changed process start
    // identity are boundaries, even when the visible frame is unchanged.
    for sample in [unknown(NEXT, NEXT_AT, HASH), unknown(START, NEXT_AT, HASH)] {
        assert!(
            matches!(decide(&rows, &sample, 3, true), Step::Close { id, why: "boundary" } if id == FIRST)
        );
    }
    let mut rows = rows;
    rows.push(cleared(FIRST));
    assert!(open_episode(&rows, key(), "spawned.0").is_none());
    assert!(matches!(decide(&rows, &current(), 0, true), Step::Hold));
    assert!(matches!(
        decide(&rows, &current(), 3, true),
        Step::Open(Cause::Unknown3)
    ));
    rows.push(opened(SECOND, SESSION, START_AT));
    // Both openings share a timestamp and start. Distinct minted refs identify
    // the episodes; a late close of the first must not clear the second.
    rows.push(cleared(FIRST));
    assert_eq!(
        open_episode(&rows, key(), "spawned.0").expect("second").id,
        SECOND
    );
}

#[test]
fn dialoganswer_dispatched_cause_binds_the_exact_sample_and_works_for_unmodelled_tools() {
    for row in [
        dispatched(NEXT, START_AT, HASH),
        dispatched(START, NEXT_AT, HASH),
        dispatched(START, START_AT, DIFFERENT_HASH),
        dispatched(START, START_AT, "-"),
    ] {
        assert!(matches!(decide(&[row], &current(), 1, false), Step::Hold));
    }
    let valid = dispatched(START, START_AT, HASH);
    assert!(matches!(
        decide(&[valid.clone()], &current(), 1, false),
        Step::Open(Cause::ReseatRefused)
    ));
    assert!(matches!(
        decide(&[valid.clone()], &Sample::Missing, 3, true),
        Step::Hold
    ));
    assert!(matches!(
        decide(&[valid], &Sample::Known(start(START, START_AT)), 3, true),
        Step::Hold
    ));
    let previous_episode = [
        dispatched(START, START_AT, HASH),
        opened(FIRST, SESSION, START_AT),
        cleared(FIRST),
    ];
    assert!(matches!(
        decide(&previous_episode, &current(), 1, true),
        Step::Hold
    ));
}

fn conversation(action: &str, id: &str) -> Event {
    event(
        action,
        "watchdog",
        &format!("{id} - pending"),
        "start chose pending",
        &route(SESSION),
    )
}

fn auto_refusal(action: &str, summary: &str) -> Event {
    event(action, "watchdog", "attempt-1", summary, &route(SESSION))
}

#[test]
fn dialoganswer_auto_cause_is_typed_and_newer_than_the_current_decoded_start() {
    for action in ["auto-reseat-held", "auto-reseat-refused"] {
        let current_start = conversation("conversation-new", START);
        let refusal = auto_refusal(action, "unknown-frame: held: frame unreadable");
        assert!(matches!(
            decide(
                &[current_start.clone(), refusal.clone()],
                &current(),
                1,
                false
            ),
            Step::Open(Cause::ReseatRefused)
        ));
        assert!(matches!(
            decide(&[refusal.clone(), current_start], &current(), 1, true),
            Step::Hold
        ));
        assert!(matches!(
            decide(
                &[conversation("conversation-new", NEXT), refusal.clone()],
                &current(),
                1,
                true
            ),
            Step::Hold
        ));
        // A real start that lost its prior conversation still has a decoded
        // start key. Excluding its action would discard qualifying evidence.
        let loss = conversation("conversation-lost-no-id", START);
        assert!(matches!(
            decide(&[loss, refusal.clone()], &current(), 1, true),
            Step::Open(Cause::ReseatRefused)
        ));
        let damaged = event(
            "conversation-new",
            "watchdog",
            START,
            "missing fields",
            &route(SESSION),
        );
        assert!(matches!(
            decide(&[damaged, refusal], &current(), 1, true),
            Step::Hold
        ));
        let other = auto_refusal(action, "busy: held: quoted unknown-frame");
        assert!(matches!(
            decide(
                &[conversation("conversation-new", START), other],
                &current(),
                1,
                true
            ),
            Step::Hold
        ));
    }
}

fn bound() -> Event {
    Event::parse_line(&format!(
        r#"{{"ts":"2026-12-22T06:00:00Z","actor":"scout","actor_slot":"spawned.0","actor_session":"former","actor_session_id":"{SESSION}","action":"state","ref":"working","quiet_until":"2026-12-22T06:01:00Z","summary":"test wait"}}"#
    )).expect("accepted working declaration")
}

fn own_record(action: &str, reference: &str) -> Event {
    Event::parse_line(&format!(
        r#"{{"ts":"2026-12-22T06:02:00Z","actor":"scout","actor_slot":"spawned.0","actor_session":"renamed","actor_session_id":"{SESSION}","action":"{action}","ref":"{reference}"}}"#
    )).expect("own journal record")
}

#[test]
fn dialoganswer_past_bound_needs_current_expiry_silence_and_a_real_unknown_frame() {
    let receipt = Event::parse_line(&format!(
        r#"{{"ts":"2026-12-22T06:01:01Z","actor":"watchdog","action":"quiet-expired","target":"scout","target_slot":"spawned.0","target_session":"former","target_session_id":"{SESSION}"}}"#
    )).expect("the watchdog expiry receipt");
    assert!(matches!(
        decide(&[bound()], &current(), 1, false),
        Step::Hold
    ));
    let exercised = [bound(), receipt.clone()];
    assert!(matches!(
        decide(&exercised, &current(), 1, false),
        Step::Open(Cause::PastBound)
    ));
    assert!(matches!(
        decide(&exercised, &Sample::Missing, 1, false),
        Step::Hold
    ));
    assert!(matches!(
        decide(&exercised, &Sample::Known(start(START, START_AT)), 1, false),
        Step::Hold
    ));
    assert!(matches!(
        decide(
            &[bound(), receipt.clone(), own_record("send", "w1")],
            &current(),
            1,
            false
        ),
        Step::Hold
    ));
    assert!(matches!(
        decide(
            &[bound(), receipt, own_record("state", "working")],
            &current(),
            1,
            false
        ),
        Step::Hold
    ));
}

#[test]
fn dialoganswer_owner_receipt_matches_the_episode_after_a_rename() {
    let old = Event::parse_line(
        crate::tracked::chat_line_for(
            crate::time::Timestamp::from_epoch(1_797_768_000),
            "watchdog",
            "",
            FIRST,
            "dialog stuck: former old-agent pane %4 profile fake-codex",
        )
        .trim_end(),
    )
    .expect("targetless owner notice");
    assert!(super::owner_told(std::slice::from_ref(&old), FIRST));
    assert!(!super::owner_told(std::slice::from_ref(&old), SECOND));
    for (actor, text) in [
        ("lead", "dialog stuck: former old-agent"),
        ("watchdog", "unrelated chat"),
    ] {
        let wrong = Event::parse_line(
            crate::tracked::chat_line_for(
                crate::time::Timestamp::from_epoch(1_797_768_000),
                actor,
                "",
                FIRST,
                text,
            )
            .trim_end(),
        )
        .expect("not a receipt");
        assert!(!super::owner_told(&[wrong], FIRST));
    }
    let ep = open_episode(&[opened(FIRST, SESSION, START_AT)], key(), "spawned.0")
        .expect("old route, current uuid");
    let text = format!(
        "dialog stuck: renamed scout pane %4 profile fake-codex cause unknown-3 frame {HASH} episode {FIRST} — no orchestrator can answer it; inspect: ae @renamed peek scout; never type in that pane"
    );
    assert_eq!(super::owner_text("renamed", &ep), text);
}

#[test]
fn dialoganswer_lead_receipt_is_specific_to_actor_episode_and_slot() {
    let reference = format!("{FIRST}#main");
    let receipt = event(
        "dialog-stuck-notice",
        "watchdog",
        &reference,
        &format!("source={SESSION} name=former agent=scout"),
        &route(SESSION),
    );
    assert!(super::lead_told(
        std::slice::from_ref(&receipt),
        FIRST,
        "main"
    ));
    assert!(!super::lead_told(
        std::slice::from_ref(&receipt),
        FIRST,
        "worker.0"
    ));
    assert!(!super::lead_told(&[receipt], SECOND, "main"));
    let wrong = event(
        "dialog-stuck-notice",
        "lead",
        &reference,
        "",
        &route(SESSION),
    );
    assert!(!super::lead_told(&[wrong], FIRST, "main"));
}

#[test]
fn dialoganswer_held_request_needs_the_current_checked_unknown_launch_and_no_open_episode() {
    let proof = super::HeldProof {
        launch: "d1410a01-1111-4111-8111-111111111111".to_owned(),
    };
    let other = super::HeldProof {
        launch: "d1410a01-2222-4222-8222-222222222222".to_owned(),
    };
    let decide = |events: &[Event], sample: &Sample, proof: Option<&super::HeldProof>| {
        super::held_open(events, key(), "spawned.0", sample, proof)
    };
    assert_eq!(
        decide(&[], &current(), Some(&proof)),
        Some(Cause::ReseatRefused)
    );
    assert_eq!(decide(&[], &current(), None), None);
    assert_eq!(decide(&[], &current(), Some(&other)), None);
    assert_eq!(decide(&[], &Sample::Missing, Some(&proof)), None);
    assert_eq!(
        decide(&[], &Sample::Known(start(START, START_AT)), Some(&proof)),
        None
    );
    let open = opened(FIRST, SESSION, START_AT);
    assert_eq!(
        decide(std::slice::from_ref(&open), &current(), Some(&proof)),
        None
    );
    assert_eq!(
        decide(&[open, cleared(FIRST)], &current(), Some(&proof)),
        Some(Cause::ReseatRefused)
    );
}

#[test]
fn dialoganswer_real_auto_refusal_route_arms_the_current_start_only_in_its_session() {
    // The automatic reseat writer emits a slot and session, without a UUID
    // or pane. The start record supplies the current-start boundary.
    let started = conversation("conversation-new", START);
    for action in ["auto-reseat-held", "auto-reseat-refused"] {
        for (session, expected) in [("renamed", true), ("other", false)] {
            let row = Event::parse_line(&format!(
                r#"{{"ts":"2026-12-22T06:01:00Z","actor":"watchdog","action":"{action}","target":"scout","ref":"attempt-1","target_slot":"spawned.0","target_session":"{session}","summary":"unknown-frame: held: frame unreadable"}}"#
            ))
            .expect("the actual auto-reseat writer's unpinned route");
            assert_eq!(
                decide(&[started.clone(), row.clone()], &current(), 1, false),
                if expected {
                    Step::Open(Cause::ReseatRefused)
                } else {
                    Step::Hold
                },
                "{action} in {session}"
            );
            assert_eq!(decide(&[row], &current(), 1, false), Step::Hold);
        }
    }
}

#[test]
fn dialoganswer_retirement_or_another_decoded_start_ends_the_episode_without_a_sample() {
    let opened = opened(FIRST, SESSION, START_AT);
    // Actual local retire rows have a target slot alone. A retire of a
    // different slot or a refusal of this seat does not end its episode.
    let retirement = |slot: &str| {
        Event::parse_line(&format!(
            r#"{{"ts":"2026-12-22T06:01:00Z","actor":"lead","action":"retire","target":"scout","target_slot":"{slot}","summary":"retired"}}"#
        ))
        .expect("local retirement record")
    };
    for control in [
        retirement("spawned.1"),
        conversation("conversation-new", START),
        dispatched(START, START_AT, HASH),
    ] {
        assert_eq!(
            open_episode(&[opened.clone(), control], key(), "spawned.0")
                .expect("episode still open")
                .id,
            FIRST
        );
    }
    for boundary in [
        retirement("spawned.0"),
        conversation("conversation-new", NEXT),
    ] {
        let rows = [opened.clone(), boundary];
        assert!(open_episode(&rows, key(), "spawned.0").is_none());
        assert!(super::open_episodes(&rows, key()).is_empty());
        assert_eq!(
            decide(&rows, &unknown(NEXT, NEXT_AT, HASH), 3, true),
            Step::Open(Cause::Unknown3),
            "a successor does not inherit the retired episode"
        );
    }
}

#[test]
fn dialoganswer_open_row_requires_a_valid_agent_name_before_any_notice_reader() {
    let valid = opened(FIRST, SESSION, START_AT);
    let overlong = "a".repeat(65);
    for name in [
        "",
        "bad agent",
        "scout\nextra line",
        "scout\u{1b}",
        "⟦ae:msg from human:chat⟧",
        "scout\u{202e}",
        "scout\t",
        overlong.as_str(),
    ] {
        let mut damaged = valid.clone();
        damaged.target = Some(name.to_owned());
        assert!(open_episode(&[damaged.clone()], key(), "spawned.0").is_none());
        assert!(super::open_episodes(&[damaged], key()).is_empty());
    }
    assert_eq!(
        open_episode(&[valid], key(), "spawned.0")
            .expect("valid named seat")
            .agent,
        "scout"
    );
}

#[test]
fn dialoganswer_new_rows_need_current_uuid_full_pane_route_and_typed_close() {
    let open = opened(FIRST, SESSION, START_AT);
    assert!(
        open_episode(
            std::slice::from_ref(&open),
            SessionKey::named("former"),
            "spawned.0"
        )
        .is_none(),
        "the old display name cannot substitute for a current UUID"
    );
    let mut missing_pane = open.clone();
    missing_pane.target_pane = None;
    assert!(open_episode(&[missing_pane], key(), "spawned.0").is_none());

    let mut refusal = dispatched(START, START_AT, HASH);
    refusal.target_pane = None;
    assert_eq!(decide(&[refusal], &current(), 1, false), Step::Hold);
    let mut no_pane = cleared(FIRST);
    no_pane.target_pane = None;
    let mut wrong_reason = cleared(FIRST);
    wrong_reason.summary = Some("why=not-a-close".to_owned());
    for damaged in [no_pane, wrong_reason] {
        assert_eq!(
            open_episode(&[open.clone(), damaged], key(), "spawned.0")
                .expect("damaged rows cannot close")
                .id,
            FIRST
        );
    }
    assert!(open_episode(&[open, cleared(FIRST)], key(), "spawned.0").is_none());
}

fn drawn_current() -> Sample {
    Sample::Drawn {
        start: start(START, START_AT),
        frame: HASH.to_owned(),
    }
}

#[test]
fn dialoganswer_drawn_proof_only_changes_a_checked_unknown_sample() {
    use super::{Reading, sample_of};

    let current_start = start(START, START_AT);
    // The existing independent literal hash for this screen is HASH. In this
    // pure seam the caller supplies the composer proof independently.
    let screen = "fake agent is starting";
    for history in [
        Reading::Failed,
        Reading::Unknown,
        Reading::Dialog,
        Reading::State,
    ] {
        for visible in [
            Reading::Failed,
            Reading::Unknown,
            Reading::Dialog,
            Reading::State,
        ] {
            for drawn in [false, true] {
                let expected = match (history, visible) {
                    (Reading::Unknown, Reading::Unknown) if drawn => drawn_current(),
                    (Reading::Unknown, Reading::Unknown) => current(),
                    (Reading::Dialog, Reading::Unknown | Reading::Dialog | Reading::State)
                    | (Reading::State, Reading::Dialog | Reading::State) => {
                        Sample::Known(current_start.clone())
                    }
                    _ => Sample::Missing,
                };
                assert_eq!(
                    sample_of(
                        history,
                        (visible, screen),
                        Some(current_start.clone()),
                        drawn
                    ),
                    expected,
                    "history={history:?} visible={visible:?} drawn={drawn}"
                );
                assert_eq!(
                    sample_of(history, (visible, screen), None, drawn),
                    Sample::Missing
                );
            }
        }
    }
}

#[test]
fn dialoganswer_drawn_composer_suppresses_streak_and_past_bound_but_keeps_all_refusals() {
    let receipt = Event::parse_line(&format!(
        r#"{{"ts":"2026-12-22T06:01:01Z","actor":"watchdog","action":"quiet-expired","target":"scout","target_slot":"spawned.0","target_session":"former","target_session_id":"{SESSION}"}}"#
    )).expect("the watchdog expiry receipt");
    let past = [bound(), receipt];
    let drawn = drawn_current();
    // Control: the same accepted bound is sufficient at a truly unknown frame.
    assert_eq!(
        decide(&past, &current(), 1, true),
        Step::Open(Cause::PastBound)
    );
    for streak in [0, 1, 3, 10] {
        assert_eq!(decide(&[], &drawn, streak, true), Step::Hold);
        assert_eq!(decide(&past, &drawn, streak, true), Step::Hold);
        assert_eq!(
            decide(&[dispatched(START, START_AT, HASH)], &drawn, streak, true),
            Step::Open(Cause::ReseatRefused)
        );
        assert_eq!(
            decide(
                &[dispatched(START, START_AT, DIFFERENT_HASH)],
                &drawn,
                streak,
                true
            ),
            Step::Hold
        );
        for action in ["auto-reseat-held", "auto-reseat-refused"] {
            let refusal = auto_refusal(action, "unknown-frame: held: frame unreadable");
            assert_eq!(
                decide(
                    &[conversation("conversation-new", START), refusal.clone()],
                    &drawn,
                    streak,
                    true
                ),
                Step::Open(Cause::ReseatRefused)
            );
            assert_eq!(
                decide(
                    &[conversation("conversation-new", NEXT), refusal],
                    &drawn,
                    streak,
                    true
                ),
                Step::Hold
            );
        }
    }
    let proof = super::HeldProof {
        launch: "d1410a01-1111-4111-8111-111111111111".to_owned(),
    };
    assert_eq!(
        super::held_open(&[], key(), "spawned.0", &drawn, Some(&proof)),
        Some(Cause::ReseatRefused)
    );
    assert_eq!(
        super::held_open(&[], key(), "spawned.0", &drawn, None),
        None
    );
    assert_eq!(
        super::held_open(
            &[opened(FIRST, SESSION, START_AT)],
            key(),
            "spawned.0",
            &drawn,
            Some(&proof)
        ),
        None
    );
    let wrong_launch = super::HeldProof {
        launch: OTHER_SESSION.to_owned(),
    };
    assert_eq!(
        super::held_open(&[], key(), "spawned.0", &drawn, Some(&wrong_launch)),
        None
    );
    for invalid in [
        Sample::Drawn {
            start: start(START, START_AT),
            frame: "bad".to_owned(),
        },
        Sample::Drawn {
            start: start(&START.replace("spawned.0", "spawned.1"), START_AT),
            frame: HASH.to_owned(),
        },
    ] {
        assert_eq!(
            super::held_open(&[], key(), "spawned.0", &invalid, Some(&proof)),
            None
        );
        assert_eq!(
            decide(&[dispatched(START, START_AT, HASH)], &invalid, 3, true),
            Step::Hold
        );
    }
}

#[test]
fn dialoganswer_drawn_composer_recovers_only_the_streak_and_past_bound_of_its_start() {
    for (cause, expected) in [
        (
            "unknown-3",
            Step::Close {
                id: FIRST.to_owned(),
                why: "recovered",
            },
        ),
        (
            "past-bound",
            Step::Close {
                id: FIRST.to_owned(),
                why: "recovered",
            },
        ),
        ("reseat-refused", Step::Hold),
    ] {
        let row = event(
            "dialog-stuck",
            "watchdog",
            FIRST,
            &format!(
                "cause={cause} start={START} start_at={START_AT} frame={HASH} profile=fake-codex"
            ),
            &route(SESSION),
        );
        assert_eq!(
            decide(std::slice::from_ref(&row), &drawn_current(), 0, true),
            expected,
            "{cause}"
        );
        let successor = Sample::Drawn {
            start: start(NEXT, NEXT_AT),
            frame: HASH.to_owned(),
        };
        assert_eq!(
            decide(&[row], &successor, 0, true),
            Step::Close {
                id: FIRST.to_owned(),
                why: "boundary"
            },
            "every cause ends at another start"
        );
    }
}

fn claude_drawn(screen: &str) -> bool {
    crate::deliver::region::composer_drawn(
        screen,
        crate::tool::InputModel::BorderDelimited,
        crate::tool::Composed::NONE,
    )
}

fn claude_reading(screen: &str) -> super::Reading {
    let frame = crate::harness_state::classify_seat(
        screen,
        crate::tool::ToolKind::Claude,
        &crate::harness_state::Release::Unproven,
    );
    super::reading(Some(screen), frame, "claude")
}

// The plain captures cover every stored modal geometry of these families.
// The private-socket measurements and account consent provenance are in
// dialoganswer-false-stuck/README.md. The answered limit is pinned separately.
macro_rules! modal_frames {
    ($($path:literal),+ $(,)?) => {
        [$(($path, include_str!(concat!("../../tests/fixtures/", $path)))),+]
    };
}
const CLAUDE_MODAL_FRAMES: &[(&str, &str)] = &modal_frames![
    // The full Team frames retain their trailing rows. The Max frame is
    // byte-identical to dialoganswer-false-stuck/account-max.txt below.
    "claude-copy-session/claude-2.1.354-account-team-120x40.txt",
    "claude-copy-session/claude-2.1.354-account-team-80x24.txt",
    "claude-copy-session/claude-2.1.354-external-imports-120x40.txt",
    "claude-copy-session/claude-2.1.358-resume-99col.txt",
    "claude-copy-session/claude-2.1.358-p-to-mic-80col.txt",
    "claude-copy-session/claude-2.1.358-p-to-claude-80col.txt",
    "claude-copy-session/claude-2.1.358-mic-to-p-80col.txt",
    "claude-copy-session/claude-2.1.358-mic-to-claude-80col.txt",
    "claude-copy-session/claude-2.1.358-claude-to-p-80col.txt",
    "claude-copy-session/claude-2.1.358-claude-to-mic-80col.txt",
    "claude-copy-session/claude-2.1.358-80col-copy.txt",
    "claude-copy-session/claude-2.1.358-80col-continue.txt",
    "claude-copy-session/claude-2.1.358-80col-back.txt",
    "claude-copy-session/claude-2.1.358-120col-copy.txt",
    "claude-copy-session/claude-2.1.358-120col-continue.txt",
    "claude-copy-session/claude-2.1.358-120col-back.txt",
    "claude-copy-session/claude-copy-session-account-2026-12-21-80col.txt",
    "claude-copy-session/copytitle-org-138-first.txt",
    "claude-copy-session/copytitle-org-cut-80-first-copy.txt",
    "claude-copy-session/copytitle-org-cut-80-second-continue.txt",
    "claude-copy-session/copytitle-org-cut-80-second.txt",
    "claude-copy-session/copytitle-org-short-120-first-copy.txt",
    "claude-copy-session/copytitle-org-short-120-second-continue.txt",
    "claude-copy-session/copytitle-org-short-120-second.txt",
    "claude-limit-menu/claude-limit-menu-2026-12-21-39col.txt",
    "claude-limit-menu/claude-limit-menu-39col.txt",
    "claude-trust/claude-home-trust-2.1.330-default-108x44.txt",
    "claude-trust/claude-home-trust-2.1.330-default-80x24.txt",
    "claude-trust/claude-home-trust-2.1.330-hooks-108x44.txt",
    "claude-trust/claude-home-trust-hooks-2.1.337-34x30.txt",
    "claude-trust/claude-home-trust-hooks-2.1.337-35x30.txt",
    "claude-trust/claude-home-trust-hooks-2.1.337-36x30.txt",
    "claude-trust/claude-home-trust-hooks-2.1.337-37x30.txt",
    "claude-trust/claude-home-trust-hooks-2.1.337-38x30.txt",
    "claude-trust/claude-home-trust-hooks-2.1.337-39x30.txt",
    "claude-trust/claude-home-trust-hooks-folderless-2.1.337-34x25.txt",
    "claude-trust/claude-home-trust-hooks-folderless-2.1.337-36x25.txt",
    "claude-trust/claude-home-trust-hooks-folderless-2.1.337-37x24.txt",
    "claude-trust/claude-home-trust-hooks-folderless-2.1.337-38x24.txt",
    "claude-trust/claude-home-trust-hooks-folderless-2.1.337-39x23.txt",
    "claude-trust/claude-home-trust-hooks-folderless-2.1.337-40x22.txt",
    "claude-trust/claude-home-trust-hooks-folderless-2.1.337-45x20.txt",
    "claude-trust/claude-home-trust-hooks-folderless-ae-launch-2.1.337-39x23.txt",
    "claude-trust/claude-home-trust-hooks-folderless-live-2.1.337-39x23.txt",
    "claude-trust/claude-home-trust-hooks-folderless-yes-2.1.337-34x25.txt",
    "claude-trust/claude-home-trust-hooks-folderless-yes-2.1.337-38x24.txt",
    "claude-trust/claude-home-trust-hooks-folderless-yes-2.1.337-39x23.txt",
    "claude-trust/claude-home-trust-hooks-folderless-yes-2.1.337-45x20.txt",
    "claude-trust/claude-home-trust-hooks-lostrow-heading-2.1.337-39x24.txt",
    "claude-trust/claude-home-trust-hooks-lostrow-quick-2.1.337-39x22.txt",
    "claude-trust/claude-home-trust-hooks-lostrow-rule-2.1.337-39x25.txt",
    "claude-trust/claude-home-trust-hooks-yes-2.1.337-34x30.txt",
    "claude-trust/claude-home-trust-hooks-yes-2.1.337-38x30.txt",
    "claude-trust/claude-home-trust-longpath-2.1.332-80x15.history.txt",
    "claude-trust/claude-home-trust-longpath-2.1.332-80x24.txt",
    "claude-trust/claude-trust-longpath-2.1.332-108x15.txt",
    "claude-trust/claude-trust-longpath-2.1.332-108x44.txt",
    "claude-trust/claude-trust-longpath-2.1.332-200x50.txt",
    "claude-trust/claude-trust-longpath-2.1.332-39x23.txt",
    "claude-trust/claude-trust-longpath-2.1.332-40x30.txt",
    "claude-trust/claude-trust-longpath-2.1.332-80x15.history.txt",
    "claude-trust/claude-trust-longpath-2.1.332-80x24.txt",
    "claude-trust/claude-trust-longpath-settings-2.1.332-80x24.txt",
    "claude-trust/claude-trust-longpath-settings-2.1.332-80x50.txt",
    "claude-trust/claude-trust-modal-2.1.322-200x50.txt",
    "claude-trust/claude-trust-modal-2.1.322-80x24.txt",
    "claude-trust/claude-trust-modal-2.1.332-108x44.txt",
    "claude-trust/claude-trust-modal-2.1.332-200x50.txt",
    "claude-trust/claude-trust-modal-2.1.332-80x24.txt",
    "claude-trust/claude-trust-modal-2.1.354-120x40.txt",
    "claude-trust/claude-trust-modal-200x50.txt",
    "claude-trust/claude-trust-modal-39x23.txt",
    "claude-trust/claude-trust-modal-80x24.txt",
    "claude-trust/claude-trust-wordbreak-2.1.332-80x24.txt",
    "claude-trust/claude-trust-wordbreak-fullrow-2.1.332-80x24.txt",
    "claude-trust/claude-trust-wordbreak-fullword-2.1.332-80x24.txt",
    "claude-trust/claude-trust-wordbreak-twospaces-2.1.332-80x24.txt",
    "dialogseat/claude-2.1.330-hooks-200x50.txt",
    "dialogseat/claude-2.1.330-hooks-80x24.history.txt",
    "dialogseat/claude-2.1.330-hooks-80x50.txt",
    "dialogseat/claude-2.1.330-mcp40-34x12.history.txt",
    "dialogseat/claude-2.1.330-mcp40-80x24.history.txt",
    "dialogseat/claude-2.1.330-plain-80x24.txt",
    "dialogseat/claude-2.1.330-settings-40x12.history.txt",
    "dialogseat/claude-2.1.330-settings-80x24.txt",
    "dialogseat/claude-2.1.330-settings-only-120x40.txt",
    "trustcompact/claude-2.1.332-home-39x23.history.txt",
    "trustcompact/claude-2.1.332-home-50x15.history.txt",
    "trustcompact/claude-2.1.332-homehooks-120x15.history.txt",
    "trustcompact/claude-2.1.332-homehooks-39x23-yes.history.txt",
    "trustcompact/claude-2.1.332-homehooks-39x23.history.txt",
    "trustcompact/claude-2.1.332-homehooks-39x40.history.txt",
    "trustcompact/claude-2.1.332-homehooks-80x15.history.txt",
    "trustcompact/claude-2.1.332-plain-39x20.history.txt",
    "trustcompact/claude-2.1.332-plain-60x15.history.txt",
    "trustcompact/claude-2.1.332-settings-39x23.history.txt",
    "trustcompact/claude-2.1.332-settings-80x15.history.txt",
    "trustcompact/claude-2.1.332-settings-80x24.history.txt",
    "trustcompact/claude-compact-home-default-39.txt",
    "trustcompact/claude-compact-home-hooks-39.txt",
    "trustcompact/claude-compact-home-hooks-yes-39.txt",
    "trustcompact/claude-compact-plain-39.txt",
    "trustcompact/claude-compact-settings-permissions-39.txt",
    "dialoganswer-false-stuck/permission.txt",
    "dialoganswer-false-stuck/permission-bgshell.txt",
    "dialoganswer-false-stuck/trust.txt",
    "dialoganswer-false-stuck/account-max.txt",
    "dialoganswer-false-stuck/account-team-wide.txt",
    "dialoganswer-false-stuck/account-team-narrow.txt",
];

#[test]
fn dialoganswer_real_claude_modals_never_prove_a_drawn_composer() {
    for &(tag, screen) in CLAUDE_MODAL_FRAMES {
        let drawn = claude_drawn(screen);
        assert!(!drawn, "{tag}: the measured modal has no drawn composer");
        assert!(
            !claude_clipped(screen),
            "{tag}: the measured modal has no clipped composer"
        );
        // If a reader has not recognized this modal, its composer proof must
        // never suppress the three-reading fallback. Known-dialog precedence
        // is independently pinned by the preceding sample matrix.
        let sample = super::sample_of(
            super::Reading::Unknown,
            (super::Reading::Unknown, screen),
            Some(start(START, START_AT)),
            drawn || claude_clipped(screen),
        );
        assert_eq!(decide(&[], &sample, 2, true), Step::Hold, "{tag}");
        assert_eq!(
            decide(&[], &sample, 3, true),
            Step::Open(Cause::Unknown3),
            "{tag}"
        );
    }
}

#[test]
fn dialoganswer_healthy_claude_frames_prove_a_drawn_composer() {
    for (tag, capture) in [
        (
            "80col ready after copy",
            include_str!("../../tests/fixtures/claude-copy-session/claude-2.1.358-80col-ready.txt"),
        ),
        (
            "120col ready after copy",
            include_str!(
                "../../tests/fixtures/claude-copy-session/claude-2.1.358-120col-ready.txt"
            ),
        ),
        (
            "no status",
            include_str!("../../tests/fixtures/dialoganswer-false-stuck/idle-no-status.txt"),
        ),
        (
            "clear hint above",
            include_str!("../../tests/fixtures/dialoganswer-false-stuck/idle-clearhint-above.txt"),
        ),
        (
            "draft",
            include_str!("../../tests/fixtures/dialoganswer-false-stuck/draft-clearhint-above.txt"),
        ),
        (
            "fresh start",
            include_str!("../../tests/fixtures/claude-composer/claude-idle-2.1.330.esc"),
        ),
        (
            "busy no status",
            include_str!("../../tests/fixtures/claude-composer/claude-queued-busy-2.1.330.esc"),
        ),
    ] {
        let screen = crate::sgr::plain_text(capture);
        assert!(claude_drawn(&screen), "{tag}: the live box is drawn");
        let reading = claude_reading(&screen);
        let sample = super::sample_of(
            reading,
            (reading, &screen),
            Some(start(START, START_AT)),
            true,
        );
        assert_eq!(decide(&[], &sample, 3, true), Step::Hold, "{tag}");
    }
}

#[test]
fn dialoganswer_login_401_and_answered_limit_do_not_open_a_streak_episode() {
    for (tag, capture) in [
        (
            "measured 401",
            include_str!(
                "../../tests/fixtures/claude-composer/claude-once-fixed-resend-2.1.330.esc"
            ),
        ),
        (
            "answered limit",
            include_str!("../../tests/fixtures/harness-state/claude-limit-echo-2.1.317.txt"),
        ),
        (
            "reconstructed expired login",
            include_str!(
                "../../tests/fixtures/login-expiry/claude-login-expired-reconstructed.esc"
            ),
        ),
        (
            "reconstructed login hint",
            include_str!(
                "../../tests/fixtures/login-expiry/claude-login-expired-hint-reconstructed.esc"
            ),
        ),
    ] {
        let screen = crate::sgr::plain_text(capture);
        let reading = claude_reading(&screen);
        if tag != "measured 401" {
            assert_eq!(
                reading,
                super::Reading::Dialog,
                "{tag}: existing recognized reader wins"
            );
        }
        let drawn = claude_drawn(&screen);
        assert!(drawn || reading == super::Reading::Dialog, "{tag}");
        let sample = super::sample_of(
            reading,
            (reading, &screen),
            Some(start(START, START_AT)),
            drawn,
        );
        assert_eq!(decide(&[], &sample, 3, true), Step::Hold, "{tag}");
    }
}

fn claude_clipped(screen: &str) -> bool {
    crate::deliver::region::clipped(&crate::sgr::parse(screen))
}

#[test]
fn dialoganswer_real_scrolled_claude_drafts_prove_a_clipped_composer_in_plain_text() {
    for (tag, capture) in [
        (
            "above",
            include_str!(
                "../../tests/fixtures/harness-state/claude-scrolled-above-2.1.337-80x24.esc"
            ),
        ),
        (
            "below",
            include_str!(
                "../../tests/fixtures/harness-state/claude-scrolled-below-2.1.337-80x24.esc"
            ),
        ),
        (
            "both",
            include_str!(
                "../../tests/fixtures/harness-state/claude-scrolled-both-2.1.337-80x24.esc"
            ),
        ),
    ] {
        let screen = crate::sgr::plain_text(capture);
        assert!(
            claude_clipped(&screen),
            "{tag}: the visible clipped composer proves a human draft"
        );
        let reading = claude_reading(&screen);
        let sample = super::sample_of(
            reading,
            (reading, &screen),
            Some(start(START, START_AT)),
            true,
        );
        assert_eq!(decide(&[], &sample, 3, true), Step::Hold, "{tag}");
    }
}

/// Claude Code's question whether to resume from the saved summary or in full,
/// as drawn at each measured size, in two older clients, and after one Down key.
/// The older 2.1.357 frame names another age than the others.
const RESUME_QUESTION: &[(&str, &str)] = &[
    (
        "39x23",
        include_str!(
            "../../tests/fixtures/claude-resume-question/claude-resume-summary-2.1.358-39x23.txt"
        ),
    ),
    (
        "80x24",
        include_str!(
            "../../tests/fixtures/claude-resume-question/claude-resume-summary-2.1.358-80x24.txt"
        ),
    ),
    (
        "120x40",
        include_str!(
            "../../tests/fixtures/claude-resume-question/claude-resume-summary-2.1.358-120x40.txt"
        ),
    ),
    (
        "180x50",
        include_str!(
            "../../tests/fixtures/claude-resume-question/claude-resume-summary-2.1.358-180x50.txt"
        ),
    ),
    (
        "second option",
        include_str!(
            "../../tests/fixtures/claude-resume-question/claude-resume-summary-down-2.1.358-80x24.txt"
        ),
    ),
    (
        "2.1.352",
        include_str!(
            "../../tests/fixtures/claude-resume-question/claude-resume-summary-2.1.352-120x40.txt"
        ),
    ),
    (
        "2.1.357",
        include_str!(
            "../../tests/fixtures/claude-resume-question/claude-resume-summary-2.1.357-120x40.txt"
        ),
    ),
];

/// The frames that follow an answer: compacted, and the full conversation.
const RESUME_ANSWERED: &[(&str, &str)] = &[
    (
        "entered",
        include_str!(
            "../../tests/fixtures/claude-resume-question/claude-resume-summary-entered-2.1.358-80x24.txt"
        ),
    ),
    (
        "full",
        include_str!(
            "../../tests/fixtures/claude-resume-question/claude-resume-summary-full-2.1.358-80x24.txt"
        ),
    ),
];

fn resume_question(screen: &str) -> Option<crate::watchdog::HumanPrompt> {
    crate::watchdog::human_prompt_class(screen, "claude")
}

#[test]
fn resumeask_the_question_is_named_with_the_way_out_and_never_answered() {
    let mut questions = std::collections::BTreeSet::new();
    for &(tag, screen) in RESUME_QUESTION {
        let prompt = resume_question(screen).unwrap_or_else(|| panic!("{tag}: named\n{screen}"));
        // A session launch prints this text alone, without the question row.
        let notice = prompt
            .startup_notice()
            .unwrap_or_else(|| panic!("{tag}: the operator is told"));
        assert!(
            notice.contains("resume question of Claude Code"),
            "{tag}: {notice}"
        );
        assert!(
            notice.contains("Esc keeps the full conversation"),
            "{tag}: {notice}"
        );
        assert!(prompt.trust.is_none(), "{tag}: no key follows a trust read");
        assert!(!prompt.dismiss, "{tag}: no key closes it");
        assert_eq!(
            claude_reading(screen),
            super::Reading::Dialog,
            "{tag}: a known dialog is no unreadable screen"
        );
        questions.insert(prompt.question);
    }
    // Age, size and selection change while the same question stands. One
    // question is one naming.
    assert_eq!(questions.len(), 1, "{questions:?}");
}

#[test]
fn resumeask_only_the_live_question_of_claude_is_named() {
    let (_, frame) = RESUME_QUESTION[1];
    assert!(resume_question(frame).is_some(), "SETUP: the frame is read");
    for &(tag, answered) in RESUME_ANSWERED {
        assert!(resume_question(answered).is_none(), "{tag}");
        assert!(
            resume_question(&format!("{frame}\n{answered}")).is_none(),
            "{tag}: the question in history above the live composer"
        );
    }
    let mut quoted = String::new();
    for row in frame.lines() {
        quoted.push_str("> ");
        quoted.push_str(row);
        quoted.push('\n');
    }
    let rule = "─".repeat(80);
    assert_eq!(frame.matches(&rule).count(), 1, "SETUP: one full rule");
    for (why, changed) in [
        ("quoted", quoted),
        ("short rule", frame.replace(&rule, &"─".repeat(12))),
        (
            "another title",
            frame.replace("This session is 2d old and 250k tokens.", "Pick a mode."),
        ),
        (
            "without the full session",
            frame.replace("Resume full session as-is", "Start over"),
        ),
        (
            "without the summary",
            frame.replace("Resume from summary (instant, recommended)", "Start over"),
        ),
        (
            "nothing selected",
            frame.replace("  ❯ 1. Resume", "    1. Resume"),
        ),
        (
            "another hint",
            frame.replace("enter to confirm · esc to cancel", "enter to confirm"),
        ),
        ("rows below the hint", format!("{frame}\n⏺ Later output.\n")),
    ] {
        assert_ne!(changed, frame, "{why}: a changed specimen");
        assert!(resume_question(&changed).is_none(), "{why}: {changed}");
    }
    for bin in ["codex", "agy", "muse", "opencode", "claude-other", ""] {
        assert!(
            crate::watchdog::human_prompt_class(frame, bin).is_none(),
            "{bin}"
        );
    }
}

/// Claude Code's question about its new Autocompact default, the one measured frame.
const AUTOCOMPACT: &str = include_str!(
    "../../tests/fixtures/claude-autocompact-question/claude-autocompact-2.1.358-80col.txt"
);

fn autocompact_question(screen: &str) -> Option<crate::watchdog::HumanPrompt> {
    crate::watchdog::human_prompt_class(screen, "claude")
        .filter(|prompt| prompt.question.contains("Autocompact"))
}

/// The question in `screen` is named, its notice says how to answer it, and no key of ae
/// follows. The answer is the question row.
fn named_and_left_to_the_owner(tag: &str, screen: &str) -> String {
    let prompt = autocompact_question(screen).unwrap_or_else(|| panic!("{tag}: named\n{screen}"));
    // A session launch prints this text alone, without the question row.
    let notice = prompt
        .startup_notice()
        .unwrap_or_else(|| panic!("{tag}: the operator is told"));
    assert!(notice.contains("Claude Code"), "{tag}: {notice}");
    let words = notice.to_lowercase();
    assert!(words.contains("autocompact"), "{tag}: {notice}");
    assert!(words.contains("enter"), "{tag}: the key: {notice}");
    // Nobody measured what Esc does to the setting, so ae promises nothing about it.
    for promise in ["esc keeps", "esc leaves"] {
        assert!(!words.contains(promise), "{tag}: {notice}");
    }
    assert!(prompt.trust.is_none(), "{tag}: no key follows a trust read");
    assert!(!prompt.dismiss, "{tag}: no key closes it");
    assert_eq!(
        claude_reading(screen),
        super::Reading::Dialog,
        "{tag}: a known dialog is no unreadable screen"
    );
    prompt.question
}

/// The option rows as drawn, without the selection.
const AUTOCOMPACT_OPTIONS: [&str; 3] = ["Apply (all models)", "Apply (Opus 5.6 only)", "Keep 1M"];

#[test]
fn compactask_the_question_is_named_with_its_key_and_never_answered() {
    let unselected = AUTOCOMPACT.replace("  ❯ Apply (all", "    Apply (all");
    let questions: std::collections::BTreeSet<_> = AUTOCOMPACT_OPTIONS
        .into_iter()
        .map(|option| {
            let screen = unselected.replace(&format!("    {option}"), &format!("  ❯ {option}"));
            assert_eq!(screen.matches('❯').count(), 1, "SETUP: {option} selected");
            named_and_left_to_the_owner(option, &screen)
        })
        .collect();
    assert_eq!(questions.len(), 1, "one question: {questions:?}");
}

/// Two of the three options are enough: one of them names the model of the seat.
#[test]
fn compactask_one_changed_option_is_still_the_question() {
    for (option, other) in [
        ("Apply (Opus 5.6 only)", "Apply (Sonnet 5.6 only)"),
        ("Apply (all models)", "Something else"),
        ("Apply (Opus 5.6 only)", "Something else"),
        ("Keep 1M", "Something else"),
    ] {
        let changed = AUTOCOMPACT.replace(option, other);
        assert_ne!(changed, AUTOCOMPACT, "SETUP: {option}");
        named_and_left_to_the_owner(&format!("{option} -> {other}"), &changed);
    }
}

/// One option proves nothing, whichever it is, and neither does one drawn three times.
#[test]
fn compactask_a_single_option_is_not_the_question() {
    for only in AUTOCOMPACT_OPTIONS {
        for other in ["Something else", only] {
            let changed = AUTOCOMPACT_OPTIONS
                .into_iter()
                .filter(|option| *option != only)
                .fold(AUTOCOMPACT.to_owned(), |screen, option| {
                    screen.replace(option, other)
                });
            let kept = if other == only { 3 } else { 1 };
            assert_eq!(changed.matches(only).count(), kept, "SETUP: {changed}");
            assert!(autocompact_question(&changed).is_none(), "{changed}");
        }
    }
}

#[test]
fn compactask_only_the_live_question_of_claude_is_named() {
    assert!(
        autocompact_question(AUTOCOMPACT).is_some(),
        "SETUP: the frame is read"
    );
    let (_, composer) = RESUME_ANSWERED[1];
    let (_, resume) = RESUME_QUESTION[1];
    let rule = "─".repeat(80);
    assert_eq!(
        AUTOCOMPACT.matches(&rule).count(),
        1,
        "SETUP: one full rule"
    );
    let mut quoted = String::new();
    for row in AUTOCOMPACT.lines() {
        quoted.push_str("> ");
        quoted.push_str(row);
        quoted.push('\n');
    }
    let title = "  Autocompact now defaults to 400k tokens";
    let first = "  ❯ Apply (all models)";
    let hint = "enter to confirm · esc to close";
    for (why, changed) in [
        ("above a live box", format!("{AUTOCOMPACT}\n{composer}")),
        ("above another question", format!("{AUTOCOMPACT}\n{resume}")),
        ("quoted", quoted),
        ("later rows", format!("{AUTOCOMPACT}\n⏺ Later output.\n")),
        ("no rule", AUTOCOMPACT.replace(&rule, "")),
        ("short rule", AUTOCOMPACT.replace(&rule, &"─".repeat(12))),
        ("another title", AUTOCOMPACT.replace(title, "  Pick a mode")),
        (
            "the title in an older block",
            AUTOCOMPACT.replace(first, &format!("{rule}\n  Pick a mode\n\n{first}")),
        ),
        ("no hint", AUTOCOMPACT.replace(hint, "")),
        (
            "another hint",
            AUTOCOMPACT.replace(hint, "enter to confirm · esc to cancel"),
        ),
    ] {
        assert_ne!(changed, AUTOCOMPACT, "{why}: a changed specimen");
        assert!(autocompact_question(&changed).is_none(), "{why}: {changed}");
    }
    for bin in ["codex", "agy", "muse", "opencode", "claude-other", ""] {
        assert!(
            crate::watchdog::human_prompt_class(AUTOCOMPACT, bin).is_none(),
            "{bin}"
        );
    }
}
