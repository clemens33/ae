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
