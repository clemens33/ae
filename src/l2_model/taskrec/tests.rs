use super::{Ended, Flag, Outcome, Read, Source, fold, hold};
use crate::events::{Event, SessionKey};

const S: &str = "11111111-1111-4111-8111-111111111111";
const A: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const B: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const C: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const ID: &str = "ae-20261203T100000Z-0000000a";
const T0: &str = "2026-12-03T10:00:00Z";
const T1: &str = "2026-12-03T10:00:10Z";

fn route(slot: &str) -> String {
    format!(
        r#","target":"w","target_slot":"{slot}","target_session":"fx","target_session_id":"{S}""#
    )
}

fn assign(id: &str, slot: &str, launch: Option<&str>) -> String {
    let launch = launch.map_or_else(String::new, |l| format!(r#","assign_launch":"{l}""#));
    format!(
        r#"{{"ts":"{T0}","actor":"lead","action":"assign","actor_slot":"main","actor_session":"fx","actor_session_id":"{S}"{},"ref":"{id}"{launch}}}"#,
        route(slot)
    )
}

fn birth(slot: &str, launch: &str, profile: &str) -> String {
    format!(
        r#"{{"ts":"{T0}","actor":"lead","action":"worker-birth"{},"birth_v":1,"birth":"{launch}","birth_tool":"claude","birth_profile":"{profile}","birth_model":"m","birth_effort":"high"}}"#,
        route(slot)
    )
}

fn fact(prior: &str, next: &str, profile: &str) -> String {
    format!(
        r#"{{"ts":"{T0}","actor":"lead","action":"seat-launch"{},"seat_v":1,"seat_prior_launch":"{prior}","seat_launch":"{next}","seat_tool":"codex","seat_profile":"{profile}","seat_model_unproved":"unsupported"}}"#,
        route("spawned.0")
    )
}

fn start(launch: &str, pid: u32) -> String {
    format!(
        r#"{{"ts":"{T0}","actor":"watchdog","action":"conversation-new"{},"ref":"spawned.0:{launch}:{pid} - pending"}}"#,
        route("spawned.0")
    )
}

fn reply(id: &str, at: &str) -> String {
    format!(
        r#"{{"ts":"{at}","actor":"w","action":"reply","actor_slot":"spawned.0","actor_session":"fx","actor_session_id":"{S}","target":"lead","target_slot":"main","target_session":"fx","target_session_id":"{S}","ref":"{id}"}}"#
    )
}

fn retire(slot: &str, name: &str) -> String {
    format!(
        r#"{{"ts":"{T1}","actor":"lead","action":"retire","target":"{name}","target_slot":"{slot}"}}"#
    )
}

fn events(lines: &[String]) -> Vec<Event> {
    lines
        .iter()
        .map(|line| Event::parse_line(line).expect("fixture event"))
        .collect()
}

fn read(lines: &[String], source: Source) -> Vec<Read> {
    fold(&events(lines), SessionKey::new("fx", S), source)
}

fn profiles(read: &Read) -> Vec<Option<&str>> {
    read.task
        .segments
        .iter()
        .map(|segment| segment.profile.as_deref())
        .collect()
}

#[test]
fn a_legacy_assign_joins_no_birth_even_on_its_own_slot() {
    let reads = read(
        &[assign(ID, "spawned.0", None), birth("spawned.0", A, "p")],
        Source::Registered,
    );
    assert_eq!(profiles(&reads[0]), [None]);
    assert_eq!(reads[0].task.segments[0].model, Flag::Unknown);
    assert_eq!(reads[0].task.outcome, Outcome::Open);
}

#[test]
fn a_rollback_never_lends_its_slot_to_the_next_birth() {
    let later = "ae-20261203T100000Z-0000000b";
    let cancel = format!(
        r#"{{"ts":"{T1}","actor":"lead","action":"cancel","actor_slot":"main","actor_session":"fx","actor_session_id":"{S}","target":"w","target_slot":"spawned.0","ref":"{ID}","summary":"rolled back"}}"#
    );
    let reads = read(
        &[
            assign(ID, "spawned.0", Some(A)),
            cancel,
            assign(later, "spawned.0", Some(B)),
            birth("spawned.0", B, "second"),
        ],
        Source::Registered,
    );
    assert_eq!(profiles(&reads[0]), [None]);
    assert_eq!(reads[0].task.outcome, Outcome::Cancelled);
    assert_eq!(reads[0].task.reason.as_deref(), Some("rolled back"));
    assert_eq!(profiles(&reads[1]), [Some("second")]);
}

#[test]
fn a_reply_before_the_certificate_still_joins_it() {
    let reads = read(
        &[
            assign(ID, "spawned.0", Some(A)),
            reply(ID, T1),
            birth("spawned.0", A, "first"),
        ],
        Source::Registered,
    );
    assert_eq!(profiles(&reads[0]), [Some("first")]);
    assert_eq!(reads[0].task.outcome, Outcome::Done);
    assert_eq!(reads[0].task.duration(), Some(10));
}

#[test]
fn an_activated_move_adds_a_segment_and_a_failed_publish_does_not_shadow_its_retry() {
    let reads = read(
        &[
            assign(ID, "spawned.0", Some(A)),
            birth("spawned.0", A, "first"),
            start(A, 7),
            fact(A, B, "lost"),
            fact(A, C, "second"),
            start(C, 8),
        ],
        Source::Registered,
    );
    assert_eq!(profiles(&reads[0]), [Some("first"), Some("second")]);
    assert_eq!(
        reads[0].task.segments[1].model,
        Flag::Unproved("unsupported".to_owned())
    );
    assert!(!reads[0].task.incomplete);
    assert_eq!(reads[0].unit.activations.len(), 1);
}

#[test]
fn two_activated_candidates_are_incomplete() {
    let reads = read(
        &[
            assign(ID, "spawned.0", Some(A)),
            birth("spawned.0", A, "first"),
            fact(A, B, "one"),
            fact(A, C, "two"),
            start(B, 7),
            start(C, 8),
        ],
        Source::Registered,
    );
    assert_eq!(profiles(&reads[0]), [Some("first")]);
    assert!(reads[0].task.incomplete);
}

#[test]
fn an_unactivated_move_is_incomplete_and_a_post_close_start_changes_nothing() {
    let reads = read(
        &[
            assign(ID, "spawned.0", Some(A)),
            birth("spawned.0", A, "first"),
            fact(A, B, "second"),
            reply(ID, T1),
            start(B, 7),
        ],
        Source::Registered,
    );
    assert_eq!(profiles(&reads[0]), [Some("first")]);
    assert!(reads[0].task.incomplete);
}

#[test]
fn a_successor_written_before_the_previous_activation_is_not_chained() {
    let reads = read(
        &[
            assign(ID, "spawned.0", Some(A)),
            birth("spawned.0", A, "first"),
            fact(B, C, "third"),
            fact(A, B, "second"),
            start(B, 7),
            start(C, 8),
        ],
        Source::Registered,
    );
    assert_eq!(profiles(&reads[0]), [Some("first"), Some("second")]);
    assert!(
        reads[0].task.incomplete,
        "the start of C matches no admitted launch"
    );
}

#[test]
fn a_launch_cycle_stops_at_the_repeated_id() {
    let reads = read(
        &[
            assign(ID, "spawned.0", Some(A)),
            birth("spawned.0", A, "first"),
            fact(A, B, "second"),
            start(B, 7),
            fact(B, A, "again"),
            start(A, 8),
        ],
        Source::Registered,
    );
    assert_eq!(profiles(&reads[0]), [Some("first"), Some("second")]);
    assert!(reads[0].task.incomplete);
}

#[test]
fn an_unmatched_start_of_the_producer_is_incomplete() {
    let reads = read(
        &[
            assign(ID, "spawned.0", Some(A)),
            birth("spawned.0", A, "first"),
            start(A, 7),
            start(C, 8),
        ],
        Source::Registered,
    );
    assert_eq!(profiles(&reads[0]), [Some("first")]);
    assert!(reads[0].task.incomplete);
}

#[test]
fn an_open_task_of_an_ended_session_is_censored_unfinished() {
    let reads = read(&[assign(ID, "spawned.0", Some(A))], Source::Ended);
    assert_eq!(reads[0].task.outcome, Outcome::Unfinished);
    assert_eq!(reads[0].task.ended, Some(Ended::Session));
    assert_eq!(reads[0].task.terminal, None);
    assert_eq!(reads[0].task.duration(), None);
}

#[test]
fn a_bare_retire_names_the_end_it_removed() {
    let producer = read(
        &[assign(ID, "spawned.0", Some(A)), retire("spawned.0", "w")],
        Source::Registered,
    );
    assert_eq!(producer[0].task.outcome, Outcome::Unfinished);
    assert_eq!(producer[0].task.ended, Some(Ended::Producer));
    let spawner = read(
        &[assign(ID, "spawned.0", Some(A)), retire("main", "lead")],
        Source::Registered,
    );
    assert_eq!(spawner[0].task.ended, Some(Ended::Spawner));
}

#[test]
fn a_closure_before_its_opening_time_is_clock_skewed() {
    let reads = read(
        &[
            assign(ID, "spawned.0", Some(A)),
            reply(ID, "2026-12-03T09:59:59Z"),
        ],
        Source::Registered,
    );
    assert!(reads[0].task.clock_skewed());
    assert_eq!(reads[0].task.duration(), None);
    assert_eq!(reads[0].task.outcome, Outcome::Done);
}

#[test]
fn the_trim_pass_adds_a_closed_task_only_whole() {
    let dropped = [assign(ID, "spawned.0", Some(A)), reply(ID, T1)];
    let dropped: Vec<&str> = dropped.iter().map(String::as_str).collect();
    let session = SessionKey::new("fx", S);
    let kept = [false, false];
    assert_eq!(hold(&dropped, &[], &kept, session, 1), [false, false]);
    assert_eq!(hold(&dropped, &[], &kept, session, 2), [true, true]);
    assert_eq!(hold(&dropped, &[], &kept, session, 0), [false, false]);
}

#[test]
fn the_trim_keeps_a_competing_start_of_the_first_launch_so_ambiguity_survives() {
    let lines = [
        assign(ID, "spawned.0", Some(A)),
        birth("spawned.0", A, "first"),
        fact(A, A, "again"),
        fact(A, B, "second"),
        start(A, 7),
        start(B, 8),
    ];
    let before = read(&lines, Source::Registered);
    assert!(before[0].task.incomplete, "two activated candidates");
    assert_eq!(profiles(&before[0]), [Some("first")]);
    // Every line lies in the trimmed region; the operational rules keep the
    // open opening, and the family rule the certificate and both facts.
    let dropped: Vec<&str> = lines.iter().map(String::as_str).collect();
    let kept = [true, true, true, true, false, false];
    let session = SessionKey::new("fx", S);
    let marks = hold(&dropped, &[], &kept, session, 10);
    assert_eq!(marks, [false, false, false, false, true, true]);
    let survived: Vec<String> = lines
        .iter()
        .zip(kept.iter().zip(&marks))
        .filter(|(_, (kept, mark))| **kept || **mark)
        .map(|(line, _)| line.clone())
        .collect();
    let after = read(&survived, Source::Registered);
    assert_eq!(after[0].task, before[0].task, "the trim changes no reading");
}

#[test]
fn a_flag_names_its_state_and_only_a_value_has_one() {
    let flags = [
        (Flag::Value("m".to_owned()), Some("m"), "value"),
        (Flag::Unproved("unsupported".to_owned()), None, "unproved"),
        (Flag::Absent, None, "absent"),
        (Flag::Unknown, None, "unknown"),
    ];
    for (flag, value, state) in flags {
        assert_eq!((flag.value(), flag.state()), (value, state), "{flag:?}");
    }
}

#[test]
fn a_flag_is_read_from_its_value_and_unproved_members() {
    let some = |word: &str| Ok(Some(word.to_owned()));
    assert_eq!(Flag::of(some("m"), Ok(None)), Flag::Value("m".to_owned()));
    assert_eq!(
        Flag::of(Ok(None), some("unsupported")),
        Flag::Unproved("unsupported".to_owned())
    );
    assert_eq!(Flag::of(Ok(None), some("guessed")), Flag::Unknown);
    assert_eq!(Flag::of(Ok(None), Ok(None)), Flag::Absent);
    assert_eq!(Flag::of(some("m"), some("unsupported")), Flag::Unknown);
    assert_eq!(Flag::of(Err(()), Ok(None)), Flag::Unknown);
    assert_eq!(Flag::of(Ok(None), Err(())), Flag::Unknown);
}

#[test]
fn every_outcome_and_end_has_its_report_word() {
    let outcomes = [
        (Outcome::Done, "done"),
        (Outcome::Cancelled, "cancelled"),
        (Outcome::Unfinished, "unfinished"),
        (Outcome::Open, "open"),
    ];
    for (outcome, word) in outcomes {
        assert_eq!(outcome.word(), word);
    }
    let ends = [
        (Ended::Producer, "producer-retired"),
        (Ended::Spawner, "spawner-retired"),
        (Ended::Session, "session-ended"),
    ];
    for (ended, word) in ends {
        assert_eq!(ended.word(), word);
    }
}

#[test]
fn only_a_closure_strictly_before_the_opening_is_clock_skewed() {
    let task = |terminal: Option<i64>| super::Task {
        id: ID.to_owned(),
        spawner: "lead".to_owned(),
        producer: "w".to_owned(),
        slot: "spawned.0".to_owned(),
        opened: crate::time::Timestamp::from_epoch(100),
        terminal: terminal.map(crate::time::Timestamp::from_epoch),
        outcome: Outcome::Done,
        reason: None,
        ended: None,
        segments: Vec::new(),
        incomplete: false,
    };
    assert!(!task(None).clock_skewed());
    assert!(!task(Some(100)).clock_skewed());
    assert!(!task(Some(101)).clock_skewed());
    assert!(task(Some(99)).clock_skewed());
    assert_eq!(task(Some(100)).duration(), Some(0));
    assert_eq!(task(Some(99)).duration(), None);
}
