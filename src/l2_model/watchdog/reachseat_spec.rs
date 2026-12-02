//! Frozen acceptance (reachseat, round 2) for the pure reach fold: which
//! refused deliveries count, the incarnation cut, the independent landing set,
//! the ten-minute trigger and the full-run count/newest.
//!
//! Install as `src/l2_model/watchdog/reachseat_spec.rs`. Do not edit.

use super::{REACH_WINDOW_SECS, ReachRefusal, reach_due, reach_landing, reach_refusals};
use crate::attention::Reason;
use crate::events::{AlertMeaning, Event, SessionKey};
use crate::time::Timestamp;

const LAUNCH: &str = "11111111-1111-4111-8111-111111111111";
const LAUNCH_OLD: &str = "22222222-2222-4222-8222-222222222222";
const SID: &str = "33333333-3333-4333-8333-333333333333";
const SID_OLD: &str = "44444444-4444-4444-8444-444444444444";
const SESSION: &str = "current";

const UNREADABLE: &str = "target stayed busy (composer unreadable)";
const PROMPT: &str = "target stayed busy (human-only prompt on the pane)";
const CODEX: &str = "target stayed busy (codex service wait)";

/// Every `DeferHeld` clause the verdict counts, exactly as `describe()` spells
/// it.
const COUNTED: [&str; 3] = [UNREADABLE, PROMPT, CODEX];

/// Clauses that never count: the human is at the pane, dictating, or a turn is
/// running; a notice attempt is not a delivery; an interrupt's Escape moved the
/// pane. Each is `DeferHeld::describe()`'s text for that variant.
const EXCLUDED: [&str; 11] = [
    "target stayed busy (composer occupied)",
    "target stayed busy (human input or attention on the pane)",
    "target stayed busy (composer occupied and human input or attention on the pane)",
    "target stayed busy (composer unreadable and human input or attention on the pane)",
    "target stayed busy (Claude dictation on the pane)",
    "target stayed busy (dictation seat's voice footer unreadable)",
    "target stayed busy (a model turn is running)",
    "Escape sent, message withheld (composer unreadable)",
    "Escape sent, message withheld (human-only prompt on the pane)",
    "Escape sent, message withheld (codex service wait)",
    "notice not proven on screen, nothing submitted (pointer may remain staged in the pane)",
];

fn event(ts: i64, rest: &str) -> Event {
    Event::parse_line(&format!(
        r#"{{"ts":"{}",{rest}}}"#,
        Timestamp::from_epoch(ts)
    ))
    .expect("a fixture line")
}

fn key() -> SessionKey<'static> {
    SessionKey::named(SESSION)
}

fn keyed(name: &'static str, id: &'static str) -> SessionKey<'static> {
    SessionKey::new(name, id)
}

/// A `_run` conversation start addressed to the seat: the incarnation record.
fn start(ts: i64, launch: &str, pid: u32) -> Event {
    event(
        ts,
        &format!(
            r#""actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"main:{launch}:{pid} - pending","summary":"lead start chose pending""#
        ),
    )
}

/// A damaged conversation start: broken ref, still an incarnation cut.
fn damaged_start(ts: i64) -> Event {
    event(
        ts,
        &format!(
            r#""actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"not a start key","summary":"lead start chose pending""#
        ),
    )
}

fn spawn(ts: i64) -> Event {
    event(
        ts,
        &format!(
            r#""actor":"lead","action":"spawn","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"spawn-1","summary":"spawn lead""#
        ),
    )
}

fn refusal(
    ts: i64,
    actor: &str,
    actor_session: Option<&str>,
    actor_session_id: Option<&str>,
    clause: &str,
) -> Event {
    let session = actor_session
        .map(|session| format!(r#","actor_session":"{session}""#))
        .unwrap_or_default();
    let id = actor_session_id
        .map(|id| format!(r#","actor_session_id":"{id}""#))
        .unwrap_or_default();
    event(
        ts,
        &format!(
            r#""actor":"{actor}","actor_slot":"spawned.1"{session}{id},"action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: {clause}; send: status?""#
        ),
    )
}

/// The ordinary counted case: a same-session worker's abandoned delivery.
fn counted(ts: i64, clause: &str) -> Event {
    refusal(ts, "worker", Some(SESSION), None, clause)
}

/// A landing record: the caller names the actor, action, ref, launch pin and
/// summary. `body` fills `body_file`.
fn landing(
    ts: i64,
    actor: &str,
    action: &str,
    reference: Option<&str>,
    launch: Option<&str>,
    summary: &str,
    body: Option<&str>,
) -> Event {
    let reference = reference
        .map(|value| format!(r#","ref":"{value}""#))
        .unwrap_or_default();
    let launch = launch
        .map(|launch| format!(r#","target_launch_id":"{launch}""#))
        .unwrap_or_default();
    let body = body
        .map(|body| format!(r#","body_file":"{body}""#))
        .unwrap_or_default();
    event(
        ts,
        &format!(
            r#""actor":"{actor}","actor_slot":"spawned.1","actor_session":"current","action":"{action}","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}"{reference}{launch},"summary":"{summary}"{body}"#
        ),
    )
}

/// The real producer shape of a pinned tracked ask (the `send` writer leaves
/// `target_launch_id` empty; the tracked ask carries it).
fn pinned_ask(ts: i64, launch: &str) -> Event {
    landing(
        ts,
        "worker",
        "ask",
        Some("ae-20261202T000000Z-00000001"),
        Some(launch),
        "status?",
        Some("/m/ask.txt"),
    )
}

/// A pinned ask whose Enter was sent but whose submit was NOT proved: the
/// structured `unverifiable` marker, as a normal delivery row writes it.
fn unverifiable_ask(ts: i64, launch: &str) -> Event {
    event(
        ts,
        &format!(
            r#""actor":"worker","actor_slot":"spawned.1","actor_session":"current","action":"ask","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","target_launch_id":"{launch}","summary":"status?","body_file":"/m/ask.txt","unverifiable":"unparseable-input""#
        ),
    )
}

/// A confirmed ordinary peer send whose USER TEXT quotes the challenge marker.
fn quoted_peer_send(ts: i64) -> Event {
    event(
        ts,
        &format!(
            r#""actor":"worker","actor_slot":"spawned.1","actor_session":"current","action":"send","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"see; refused pre-paste: this is user text","body_file":"/m/send.txt""#
        ),
    )
}

fn counted_refusals(
    events: &[Event],
    start: Option<i64>,
    launch: Option<&str>,
) -> Vec<ReachRefusal> {
    reach_refusals(events, key(), "main", "lead", start, launch)
}

fn times(refusals: &[ReachRefusal]) -> Vec<i64> {
    refusals.iter().map(|refusal| refusal.ts).collect()
}

fn fixture(refusals: &[i64]) -> Vec<ReachRefusal> {
    refusals
        .iter()
        .enumerate()
        .map(|(pos, ts)| ReachRefusal {
            pos,
            ts: *ts,
            clause: format!("clause {ts}"),
        })
        .collect()
}

// ---------------------------------------------------------------- what counts

#[test]
fn the_three_counted_clauses_are_extracted_in_journal_order() {
    for clause in COUNTED {
        let events = [
            start(100, LAUNCH, 700),
            counted(101, clause),
            counted(102, "target stayed busy (composer occupied)"),
            counted(103, clause),
            counted(104, clause),
        ];
        let found = counted_refusals(&events, Some(0), Some(LAUNCH));
        assert_eq!(
            times(&found),
            vec![101, 103, 104],
            "{clause}: an excluded hold between counted rows is skipped, not a reset"
        );
        assert_eq!(found[0].pos, 1, "{clause}: positions are event indexes");
        assert_eq!(found[2].clause, clause);
    }
}

#[test]
fn every_excluded_clause_is_not_a_counted_refusal() {
    for clause in EXCLUDED {
        let events = [
            start(100, LAUNCH, 700),
            counted(101, clause),
            counted(102, clause),
            counted(103, clause),
        ];
        assert_eq!(
            counted_refusals(&events, Some(0), Some(LAUNCH)),
            Vec::new(),
            "{clause:?}"
        );
    }
}

#[test]
fn the_newest_clause_and_the_run_order_come_from_the_journal() {
    let events = [
        start(100, LAUNCH, 700),
        counted(101, PROMPT),
        counted(102, CODEX),
        counted(103, UNREADABLE),
    ];
    let found = counted_refusals(&events, Some(0), Some(LAUNCH));
    assert_eq!(found.len(), 3);
    assert_eq!(
        found.last().map(|refusal| refusal.clause.as_str()),
        Some(UNREADABLE)
    );
}

#[test]
fn a_watchdog_authored_refusal_never_counts() {
    let events = [
        start(100, LAUNCH, 700),
        refusal(101, "watchdog", Some(SESSION), None, UNREADABLE),
        refusal(102, "watchdog", Some(SESSION), None, UNREADABLE),
        refusal(103, "watchdog", Some(SESSION), None, UNREADABLE),
    ];
    assert_eq!(counted_refusals(&events, Some(0), Some(LAUNCH)), Vec::new());
}

#[test]
fn a_cross_session_refusal_never_counts_and_a_local_legacy_one_does() {
    let cross = [
        start(100, LAUNCH, 700),
        refusal(101, "worker", Some("elsewhere"), None, UNREADABLE),
        refusal(102, "worker", Some("elsewhere"), None, UNREADABLE),
        refusal(103, "worker", Some("elsewhere"), None, UNREADABLE),
    ];
    assert_eq!(counted_refusals(&cross, Some(0), Some(LAUNCH)), Vec::new());

    // The id key is ABSENT: the legacy/name path is local, including an empty
    // actor_session name.
    let local = [
        start(100, LAUNCH, 700),
        refusal(101, "worker", Some(SESSION), None, UNREADABLE),
        refusal(102, "worker", None, None, UNREADABLE),
        refusal(103, "worker", Some(""), None, UNREADABLE),
    ];
    assert_eq!(
        counted_refusals(&local, Some(0), Some(LAUNCH)).len(),
        3,
        "a same-session and two legacy/keyless records are local"
    );

    // A SUPPLIED empty actor_session_id is RoutingMember::Invalid: unassociated,
    // never local, whatever the actor_session name says.
    let explicit_empty_id = [
        start(100, LAUNCH, 700),
        refusal(101, "worker", Some(SESSION), Some(""), UNREADABLE),
        refusal(102, "worker", Some(SESSION), Some(""), UNREADABLE),
        refusal(103, "worker", Some(SESSION), Some(""), UNREADABLE),
    ];
    assert_eq!(
        counted_refusals(&explicit_empty_id, Some(0), Some(LAUNCH)),
        Vec::new(),
        "a present empty id is not the absent-id legacy path"
    );
}

#[test]
fn a_stable_actor_session_id_beats_the_display_name() {
    // The reader was renamed: its key is the new name plus the stable id.
    let renamed = keyed("renamed", SID);
    let old_name_same_id = [
        start(100, LAUNCH, 700),
        refusal(101, "worker", Some("old-name"), Some(SID), UNREADABLE),
        refusal(102, "worker", Some("old-name"), Some(SID), UNREADABLE),
        refusal(103, "worker", Some("old-name"), Some(SID), UNREADABLE),
    ];
    assert_eq!(
        reach_refusals(
            &old_name_same_id,
            renamed,
            "main",
            "lead",
            Some(0),
            Some(LAUNCH)
        )
        .len(),
        3,
        "the stable id survives the rename"
    );

    // The same display name under another id is another session.
    let same_name_other_id = [
        start(100, LAUNCH, 700),
        refusal(101, "worker", Some("renamed"), Some(SID_OLD), UNREADABLE),
        refusal(102, "worker", Some("renamed"), Some(SID_OLD), UNREADABLE),
        refusal(103, "worker", Some("renamed"), Some(SID_OLD), UNREADABLE),
    ];
    assert_eq!(
        reach_refusals(
            &same_name_other_id,
            renamed,
            "main",
            "lead",
            Some(0),
            Some(LAUNCH)
        ),
        Vec::new(),
        "the display name alone never accepts another id"
    );

    // A present but non-canonical id is unassociated: not this session.
    let unusable = [
        start(100, LAUNCH, 700),
        refusal(
            101,
            "worker",
            Some("renamed"),
            Some("not-a-uuid"),
            UNREADABLE,
        ),
        refusal(
            102,
            "worker",
            Some("renamed"),
            Some("not-a-uuid"),
            UNREADABLE,
        ),
        refusal(
            103,
            "worker",
            Some("renamed"),
            Some("not-a-uuid"),
            UNREADABLE,
        ),
    ];
    assert_eq!(
        reach_refusals(&unusable, renamed, "main", "lead", Some(0), Some(LAUNCH)),
        Vec::new()
    );

    // The untouched fixture: a name-only reader still takes its own name.
    let named = [
        start(100, LAUNCH, 700),
        refusal(101, "worker", Some(SESSION), None, UNREADABLE),
        refusal(102, "worker", Some(SESSION), None, UNREADABLE),
        refusal(103, "worker", Some(SESSION), None, UNREADABLE),
    ];
    assert_eq!(
        reach_refusals(
            &named,
            SessionKey::named(SESSION),
            "main",
            "lead",
            Some(0),
            Some(LAUNCH)
        )
        .len(),
        3
    );
}

#[test]
fn a_refusal_to_another_seat_never_counts() {
    let events = [
        start(100, LAUNCH, 700),
        event(
            101,
            &format!(
                r#""actor":"worker","actor_slot":"spawned.1","actor_session":"current","action":"delivery-abandoned","target":"other","target_slot":"spawned.2","target_session":"current","target_session_id":"{SID}","summary":"refused: {UNREADABLE}; send: status?""#
            ),
        ),
        counted(102, UNREADABLE),
        counted(103, UNREADABLE),
    ];
    assert_eq!(counted_refusals(&events, Some(0), Some(LAUNCH)).len(), 2);
}

#[test]
fn only_the_refused_clause_shape_counts() {
    for summary in [
        format!("{UNREADABLE}; send: x"),
        format!("refused: {UNREADABLE}"),
        format!("refused:  {UNREADABLE}; send: x"),
    ] {
        let events = [
            start(100, LAUNCH, 700),
            event(
                101,
                &format!(
                    r#""actor":"worker","actor_slot":"spawned.1","actor_session":"current","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"{summary}""#
                ),
            ),
        ];
        assert_eq!(
            counted_refusals(&events, Some(0), Some(LAUNCH)),
            Vec::new(),
            "{summary:?}"
        );
    }
    // The clause ends at the first `; `; the sender's own words may hold more.
    let events = [
        start(100, LAUNCH, 700),
        event(
            101,
            &format!(
                r#""actor":"worker","actor_slot":"spawned.1","actor_session":"current","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: {UNREADABLE}; send: a; b""#
            ),
        ),
    ];
    let found = counted_refusals(&events, Some(0), Some(LAUNCH));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].clause, UNREADABLE);
}

// ------------------------------------------------------------- the cut

#[test]
fn a_conversation_start_is_the_cut_and_its_second_is_excluded() {
    let events = [
        start(100, LAUNCH, 700),
        counted(100, UNREADABLE),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        counted(103, UNREADABLE),
    ];
    let found = counted_refusals(&events, Some(0), Some(LAUNCH));
    assert_eq!(times(&found), vec![101, 102, 103]);
}

#[test]
fn a_spawn_is_the_cut_and_a_damaged_conversation_start_also_cuts() {
    let spawned = [
        spawn(100),
        counted(100, UNREADABLE),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        counted(103, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&spawned, Some(0), Some(LAUNCH))),
        vec![101, 102, 103]
    );

    let damaged = [
        damaged_start(100),
        counted(100, UNREADABLE),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        counted(103, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&damaged, Some(0), Some(LAUNCH))),
        vec![101, 102, 103]
    );
}

#[test]
fn without_a_cut_the_session_start_is_the_strict_bound() {
    let events = [
        counted(100, UNREADABLE),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        counted(103, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&events, Some(100), Some(LAUNCH))),
        vec![101, 102, 103]
    );
    assert_eq!(
        counted_refusals(&events, None, Some(LAUNCH)).len(),
        4,
        "with no bound at all, every one of the four counts"
    );
}

// ------------------------------------------------------------- landings

/// The independent F9 set, exercised against the untouched incumbent one.
#[test]
fn the_landing_set_is_independent_of_events_landed() {
    let sweep = landing(
        10,
        "watchdog",
        "sweep-nudge",
        Some("overview:k"),
        None,
        "fleet overview changed",
        None,
    );
    assert!(
        !crate::events::landed(&sweep),
        "the incumbent predicate never saw sweep-nudge"
    );
    assert!(reach_landing(&sweep), "an actual watchdog landing clears");

    let refused_challenge = landing(
        10,
        "watchdog",
        "done-challenge",
        Some("launch-1"),
        None,
        "done challenge; refused pre-paste: dead pane",
        None,
    );
    assert!(
        crate::events::landed(&refused_challenge),
        "the incumbent predicate accepts the challenge row"
    );
    assert!(
        !reach_landing(&refused_challenge),
        "a pre-paste refusal is no recovery"
    );

    let relay_no_ref = landing(10, "lead", "relay", None, None, "relayed", None);
    assert!(crate::events::landed(&relay_no_ref));
    assert!(
        !reach_landing(&relay_no_ref),
        "the ref-less relay is the caller-side refusal audit"
    );
    let relay_with_ref = landing(
        10,
        "lead",
        "relay",
        Some("ae-20261202T000000Z-00000002"),
        None,
        "relayed",
        None,
    );
    assert!(crate::events::landed(&relay_with_ref));
    assert!(
        !reach_landing(&relay_with_ref),
        "no ref turns the relay audit into a landing; the carried request is a target-side ask"
    );

    let ask = pinned_ask(10, LAUNCH);
    assert!(crate::events::landed(&ask));
    assert!(reach_landing(&ask));

    let unverified = unverifiable_ask(10, LAUNCH);
    assert!(
        crate::events::landed(&unverified),
        "the incumbent predicate only reads the summary"
    );
    assert!(
        !reach_landing(&unverified),
        "Enter was sent but submit was not proved: neither a landing nor a clear"
    );

    let quoted = quoted_peer_send(10);
    assert!(crate::events::landed(&quoted));
    assert!(
        reach_landing(&quoted),
        "a confirmed ordinary send whose user text quotes the marker is still a landing"
    );
}

#[test]
fn a_landed_delivery_ends_the_run_it_follows() {
    let events = [
        start(100, LAUNCH, 700),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        pinned_ask(103, LAUNCH),
        counted(104, UNREADABLE),
        counted(105, UNREADABLE),
        counted(106, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&events, Some(0), Some(LAUNCH))),
        vec![104, 105, 106],
        "the two before the landing are a different run"
    );
}

#[test]
fn an_unverifiable_submit_does_not_end_the_run() {
    let events = [
        start(100, LAUNCH, 700),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        unverifiable_ask(103, LAUNCH),
        counted(104, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&events, Some(0), Some(LAUNCH))),
        vec![101, 102, 104],
        "Enter sent without a proved submit neither clears nor counts"
    );
}

#[test]
fn a_confirmed_peer_send_quoting_the_marker_ends_the_run() {
    let events = [
        start(100, LAUNCH, 700),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        quoted_peer_send(103),
        counted(104, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&events, Some(0), Some(LAUNCH))),
        vec![104],
        "the pre-paste marker is only the four watchdog actions' marker"
    );
}

#[test]
fn a_watchdog_landing_outside_events_landed_ends_the_run() {
    let events = [
        start(100, LAUNCH, 700),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        landing(
            103,
            "watchdog",
            "sweep-nudge",
            Some("overview:k"),
            None,
            "fleet overview changed",
            None,
        ),
        counted(104, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&events, Some(0), Some(LAUNCH))),
        vec![104],
        "the sweep landed even though events::landed excludes it"
    );
}

#[test]
fn a_pre_paste_refusal_does_not_end_the_run() {
    let events = [
        start(100, LAUNCH, 700),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        landing(
            103,
            "watchdog",
            "done-challenge",
            Some("launch-1"),
            None,
            "done challenge; refused pre-paste: dead pane",
            None,
        ),
        counted(104, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&events, Some(0), Some(LAUNCH))),
        vec![101, 102, 104]
    );
}

#[test]
fn a_relay_and_an_unconfirmed_submit_do_not_end_the_run() {
    for (action, reference, summary, body) in [
        ("relay", None, "relayed", None),
        (
            "relay",
            Some("ae-20261202T000000Z-00000002"),
            "relayed",
            None,
        ),
        ("send", None, "[unconfirmed] status?", None),
    ] {
        let events = [
            start(100, LAUNCH, 700),
            counted(101, UNREADABLE),
            counted(102, UNREADABLE),
            landing(103, "worker", action, reference, None, summary, body),
            counted(104, UNREADABLE),
        ];
        assert_eq!(
            times(&counted_refusals(&events, Some(0), Some(LAUNCH))),
            vec![101, 102, 104],
            "{action}/{summary}"
        );
    }
}

#[test]
fn a_landing_pinned_to_another_launch_does_not_end_the_run() {
    let events = [
        start(100, LAUNCH, 700),
        counted(101, UNREADABLE),
        counted(102, UNREADABLE),
        pinned_ask(103, LAUNCH_OLD),
        counted(104, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&events, Some(0), Some(LAUNCH))),
        vec![101, 102, 104],
        "another incarnation's landing proves nothing about this one"
    );
}

#[test]
fn an_unpinned_landing_at_the_cut_does_not_end_the_run() {
    for (label, ts) in [("at", 100), ("before", 99)] {
        let events = [
            start(100, LAUNCH, 700),
            counted(101, UNREADABLE),
            counted(102, UNREADABLE),
            landing(ts, "worker", "send", None, None, "status?", None),
            counted(103, UNREADABLE),
        ];
        assert_eq!(
            times(&counted_refusals(&events, Some(0), Some(LAUNCH))),
            vec![101, 102, 103],
            "{label} the cut: an unpinned late row cannot recover this incarnation"
        );
    }
}

#[test]
fn the_seats_own_records_do_not_end_the_run() {
    let events = [
        start(100, LAUNCH, 700),
        counted(101, UNREADABLE),
        event(
            102,
            r#""actor":"lead","actor_slot":"main","actor_session":"current","action":"state","ref":"working","summary":"on it""#,
        ),
        counted(103, UNREADABLE),
        event(
            104,
            r#""actor":"watchdog","action":"alert-cleared","target":"lead","target_slot":"main","target_session":"current","summary":"reachable again — send landed""#,
        ),
        counted(105, UNREADABLE),
    ];
    assert_eq!(
        times(&counted_refusals(&events, Some(0), Some(LAUNCH))),
        vec![101, 103, 105]
    );
}

// ------------------------------------------------------------- the window

#[test]
fn three_refusals_inside_ten_minutes_are_due() {
    let found = fixture(&[10, 11, 12]);
    assert_eq!(
        reach_due(&found, Some(9)),
        Some((3, "clause 12".to_owned())),
        "count and newest are the full run"
    );
    // The boundary is inclusive.
    let boundary = fixture(&[10, 310, 610]);
    assert_eq!(
        reach_due(&boundary, Some(0)).map(|(count, _)| count),
        Some(3),
        "{REACH_WINDOW_SECS}s inclusive"
    );
}

#[test]
fn two_refusals_and_a_span_past_ten_minutes_are_not_due() {
    assert_eq!(reach_due(&fixture(&[10, 11]), Some(0)), None);
    assert_eq!(reach_due(&fixture(&[10, 310, 611]), Some(0)), None, "601s");
    assert_eq!(reach_due(&fixture(&[]), Some(0)), None);
}

#[test]
fn a_later_consecutive_window_is_due() {
    let found = fixture(&[10, 500, 1000, 1100]);
    assert_eq!(
        reach_due(&found, Some(0)),
        Some((4, "clause 1100".to_owned())),
        "the last three span exactly 600s"
    );
}

#[test]
fn the_activity_second_is_strict_and_missing_activity_never_books() {
    assert_eq!(reach_due(&fixture(&[10, 11, 12]), Some(10)), None);
    assert_eq!(reach_due(&fixture(&[10, 11, 12]), Some(12)), None);
    assert_eq!(reach_due(&fixture(&[10, 11, 12]), None), None);

    // Journal order decides the consecutive window, not ascending time.
    let out_of_order = fixture(&[21, 19, 20]);
    assert_eq!(reach_due(&out_of_order, Some(19)), None);
}

#[test]
fn the_count_and_newest_are_the_full_run_not_the_silence_subset() {
    // Six refusals since the last landing; the activity after the first three
    // leaves the last three as the qualifying window.
    let found = fixture(&[10, 11, 12, 20, 21, 22]);
    assert_eq!(
        reach_due(&found, Some(15)),
        Some((6, "clause 22".to_owned())),
        "the run count is 6 and the newest is the run's last, not the window's 3"
    );

    // Five in the run, three of them after the activity.
    let five = fixture(&[10, 11, 20, 21, 22]);
    assert_eq!(
        reach_due(&five, Some(15)),
        Some((5, "clause 22".to_owned())),
        "three in the window, five in the run"
    );

    // Two after the activity never book, whatever the run length.
    let two = fixture(&[10, 11, 12, 20, 21]);
    assert_eq!(
        reach_due(&two, Some(15)),
        None,
        "only [20,21] remain after the activity"
    );
}

#[test]
fn only_refusals_newer_than_the_activity_build_the_window() {
    let found = fixture(&[10, 11, 12, 20, 21, 22]);
    assert_eq!(
        reach_due(&found, Some(15)).map(|(count, _)| count),
        Some(6),
        "the old three are filtered from the window; the run count stays whole"
    );
}

// ------------------------------------------------------------- attention

#[test]
fn the_generic_classifier_keeps_the_incumbent_contract() {
    let alert = |summary: &str| {
        event(
            1,
            &format!(
                r#""actor":"watchdog","action":"alert","target":"lead","target_slot":"main","target_session":"current","summary":"{summary}""#
            ),
        )
    };
    assert_eq!(
        alert("seat unreachable — 3 refused deliveries within 10m, 5 since the last delivery that landed; newest: target stayed busy (composer unreadable)")
            .alert_meaning(),
        AlertMeaning::Raised(Reason::Stale),
        "the F9 row never becomes Blocked in the generic classifier"
    );
    assert_eq!(
        alert("meta-agent unreachable — 3 sweep nudges undelivered (not sweeping)").alert_meaning(),
        AlertMeaning::Raised(Reason::Stale),
        "the orchestrator main's own sweep rule keeps its word"
    );
    assert_eq!(
        alert("nudge unreachable/occupied — 3 undelivered attempts (idle 5m)").alert_meaning(),
        AlertMeaning::Raised(Reason::Stale),
        "the incumbent per-seat nudge failure keeps its word"
    );
}
