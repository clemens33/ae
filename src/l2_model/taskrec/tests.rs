use super::{Ended, Flag, Outcome, Read, Role, Size, Source, fold, hold};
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
        role: Role::Unclassified,
        size: Size::Unclassified,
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

fn configured() -> crate::birth::Configured {
    crate::birth::Configured {
        tool: "codex".to_owned(),
        client: None,
        model: Some("m2".to_owned()),
        effort: None,
        model_unproved: None,
        effort_unproved: Some("unsupported"),
        profile: "second".to_owned(),
    }
}

#[test]
fn a_written_seat_launch_line_names_its_route_and_prior_and_the_fold_reads_it() {
    let seat = super::Seat {
        name: "w",
        slot: "spawned.0",
        session: "fx",
        session_id: S,
    };
    let at = crate::time::Timestamp::from_epoch(1_796_292_000);
    let line = super::seat_launch_line(at, "lead", &seat, (B, A), &configured());
    assert!(line.ends_with('\n'), "{line}");
    let line = line.trim_end().to_owned();
    for member in [
        r#""action":"seat-launch""#.to_owned(),
        r#""target_session":"fx""#.to_owned(),
        format!(r#""target_session_id":"{S}""#),
        format!(r#""seat_prior_launch":"{A}""#),
        format!(r#""seat_launch":"{B}""#),
    ] {
        assert!(line.contains(&member), "{member}: {line}");
    }
    let lines = [
        assign(ID, "spawned.0", Some(A)),
        birth("spawned.0", A, "first"),
        line,
        start(B, 8),
    ];
    let reads = read(&lines, Source::Registered);
    assert!(!reads[0].task.incomplete);
    assert_eq!(profiles(&reads[0]), [Some("first"), Some("second")]);
    let moved = &reads[0].task.segments[1];
    assert_eq!(moved.model, Flag::Value("m2".to_owned()));
    assert_eq!(moved.effort, Flag::Unproved("unsupported".to_owned()));
}

#[test]
fn a_seat_launch_line_leaves_out_what_the_seat_does_not_know() {
    let seat = super::Seat {
        name: "w",
        slot: "spawned.0",
        session: "",
        session_id: "",
    };
    let at = crate::time::Timestamp::from_epoch(1_796_292_000);
    let line = super::seat_launch_line(at, "lead", &seat, (B, ""), &configured());
    for member in ["target_session", "seat_prior_launch"] {
        assert!(!line.contains(member), "{member}: {line}");
    }
}

#[test]
fn only_a_closed_task_names_a_closing_record() {
    let open = [assign(ID, "spawned.0", Some(A))];
    let reads = read(&open, Source::Registered);
    assert_eq!(reads[0].unit.closing, None);
    let closed = [assign(ID, "spawned.0", Some(A)), reply(ID, T1)];
    let reads = read(&closed, Source::Registered);
    assert_eq!(reads[0].unit.closing, Some(1));
}

#[test]
fn the_trim_spends_room_only_on_dropped_witnesses_nothing_else_keeps() {
    let lines = [
        assign(ID, "spawned.0", Some(A)),
        start(A, 7),
        start(B, 8),
        start(C, 9),
    ];
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (dropped, window) = lines.split_at(3);
    // The opening and the first start are kept by other rules; the last start
    // lies in the window. Only the middle start needs the one line of room.
    let kept = [true, true, false];
    let session = SessionKey::new("fx", S);
    assert_eq!(
        hold(dropped, window, &kept, session, 1),
        [false, false, true]
    );
}

#[test]
fn the_trim_spends_its_room_once() {
    const OLDER: &str = "ae-20261203T100000Z-0000000b";
    let lines = [
        assign(OLDER, "spawned.0", Some(A)),
        start(A, 7),
        assign(ID, "spawned.0", Some(A)),
        start(B, 8),
    ];
    let dropped: Vec<&str> = lines.iter().map(String::as_str).collect();
    let kept = [true, false, true, false];
    let session = SessionKey::new("fx", S);
    // The newer task takes the one line; the older one's own witness has no room.
    assert_eq!(
        hold(&dropped, &[], &kept, session, 1),
        [false, false, false, true]
    );
    assert_eq!(
        hold(&dropped, &[], &kept, session, 2),
        [false, true, false, true]
    );
}

#[test]
fn a_seat_launch_of_an_unknown_version_moves_the_seat_but_proves_no_facts() {
    for version in [
        r#""seat_v":2,"#,
        "",
        r#""seat_v":"1","#,
        r#""seat_v":1,"seat_v":1,"#,
    ] {
        let moved = fact(A, B, "second").replace(r#""seat_v":1,"#, version);
        let lines = [
            assign(ID, "spawned.0", Some(A)),
            birth("spawned.0", A, "first"),
            moved,
            start(B, 8),
        ];
        let reads = read(&lines, Source::Registered);
        assert!(!reads[0].task.incomplete, "{version}");
        let segment = &reads[0].task.segments[1];
        assert_eq!(segment.launch.as_deref(), Some(B), "{version}");
        assert_eq!(
            (
                &segment.profile,
                &segment.tool,
                &segment.model,
                &segment.effort
            ),
            (&None, &None, &Flag::Unknown, &Flag::Unknown),
            "{version}"
        );
    }
}

#[test]
fn the_closed_task_pass_adds_no_open_task_and_no_task_whose_opening_stays() {
    let session = SessionKey::new("fx", S);
    let open = [assign(ID, "spawned.0", Some(A))];
    let open: Vec<&str> = open.iter().map(String::as_str).collect();
    assert_eq!(hold(&open, &[], &[false], session, 5), [false]);
    let closed = [assign(ID, "spawned.0", Some(A)), reply(ID, T1)];
    let closed: Vec<&str> = closed.iter().map(String::as_str).collect();
    assert_eq!(
        hold(&closed, &[], &[true, false], session, 5),
        [false, false]
    );
}

/// One `observed` fact of the producer route `slot`, naming birth `birth`.
fn observed(slot: &str, birth: &str, start: Option<&str>, model: &str) -> String {
    let start = start.map_or_else(String::new, |key| format!(r#","start":"{key}""#));
    format!(
        r#"{{"ts":"{T0}","actor":"watchdog","action":"worker-fact"{},"birth_v":1,"birth":"{birth}","fact":"observed"{start},"observed_source":"frame","observed_model":"{model}"}}"#,
        route(slot)
    )
}

/// An observation of birth [`A`] on its own slot, proving the launch `launch`.
fn saw(launch: &str, model: &str) -> String {
    let key = format!("spawned.0:{launch}:7");
    observed("spawned.0", A, Some(&key), model)
}

/// A task born at launch [`A`] and moved to [`B`], with `before` and `after`
/// around the start that activates [`B`].
fn moved(before: &[String], after: &[String]) -> Vec<Read> {
    let mut lines = vec![
        assign(ID, "spawned.0", Some(A)),
        birth("spawned.0", A, "first"),
        start(A, 7),
        fact(A, B, "second"),
    ];
    lines.extend_from_slice(before);
    lines.push(start(B, 8));
    lines.extend_from_slice(after);
    read(&lines, Source::Registered)
}

fn served(read: &Read) -> Vec<Option<&str>> {
    read.task
        .segments
        .iter()
        .map(|segment| segment.served.as_ref().map(|served| served.model.as_str()))
        .collect()
}

#[test]
fn an_observation_serves_only_the_launch_in_force_at_its_position() {
    let (of_a, of_b) = (saw(A, "of-a"), saw(B, "of-b"));
    let reads = moved(std::slice::from_ref(&of_a), std::slice::from_ref(&of_b));
    assert_eq!(served(&reads[0]), [Some("of-a"), Some("of-b")]);
    assert_eq!(
        reads[0].task.segments[0]
            .served
            .as_ref()
            .and_then(|served| served.source.as_deref()),
        Some("frame")
    );
    // The observation stands beside the configured flag and changes neither it
    // nor the attribution.
    assert_eq!(reads[0].task.segments[0].model, Flag::Value("m".to_owned()));
    assert!(!reads[0].task.incomplete);
    // The same two lines the other way round: one names a launch that is not
    // activated yet, the other a launch already replaced.
    let reads = moved(&[of_b], &[of_a]);
    assert_eq!(served(&reads[0]), [None, None]);
}

#[test]
fn the_latest_observation_of_a_launch_stays() {
    let reads = moved(&[saw(A, "first-look"), saw(A, "second-look")], &[]);
    assert_eq!(served(&reads[0]), [Some("second-look"), None]);
}

#[test]
fn an_observation_counts_only_with_a_whole_start_key_of_its_own_slot() {
    let task = |line: String| {
        read(
            &[
                assign(ID, "spawned.0", Some(A)),
                birth("spawned.0", A, "first"),
                line,
            ],
            Source::Registered,
        )
    };
    let own = format!("spawned.0:{A}:7");
    let other = format!("spawned.1:{A}:7");
    assert_eq!(
        served(&task(observed("spawned.0", A, Some(&own), "ok"))[0]),
        [Some("ok")]
    );
    let refused = [
        observed("spawned.0", A, None, "no-start"),
        observed("spawned.0", A, Some(&format!("spawned.0:{A}")), "no-pid"),
        observed("spawned.0", A, Some(&format!("spawned.0:{A}:07")), "zero"),
        observed("spawned.0", A, Some(&other), "start-of-another-slot"),
        observed("spawned.1", A, Some(&own), "record-of-another-slot"),
        observed("spawned.1", A, Some(&other), "another-route"),
    ];
    for line in refused {
        let reads = task(line.clone());
        assert_eq!(served(&reads[0]), [None], "{line}");
        assert!(!reads[0].task.incomplete, "{line}");
    }
}

#[test]
fn a_class_is_one_exact_word_of_its_set_per_member() {
    let classed = |members: &str| {
        let opening = assign(ID, "spawned.0", Some(A));
        let opening = format!("{}{members}}}", &opening[..opening.len() - 1]);
        let reads = read(&[opening], Source::Registered);
        (reads[0].task.role, reads[0].task.size)
    };
    assert_eq!(classed(""), (Role::Unclassified, Size::Unclassified));
    for role in Role::NAMED {
        let members = format!(r#","assign_role":"{}""#, role.word());
        assert_eq!(classed(&members), (role, Size::Unclassified));
    }
    for size in Size::NAMED {
        let members = format!(r#","assign_size":"{}""#, size.word());
        assert_eq!(classed(&members), (Role::Unclassified, size));
    }
    for bad in [
        r#""Build""#,
        r#""unclassified""#,
        r#""""#,
        "1",
        "null",
        r#"["build"]"#,
    ] {
        let members = format!(r#","assign_role":{bad},"assign_size":"L""#);
        assert_eq!(classed(&members), (Role::Unclassified, Size::L), "{bad}");
    }
    assert_eq!(
        classed(r#","assign_role":"judge","assign_size":"S","assign_size":"S""#),
        (Role::Judge, Size::Unclassified)
    );
    assert_eq!(Role::parse("unclassified"), None);
    assert_eq!(Size::parse("unclassified"), None);
    assert_eq!(Size::parse("m"), None);
}

#[test]
fn an_unproved_running_launch_takes_no_later_observation() {
    let task = |after: Vec<String>| {
        let mut lines = vec![
            assign(ID, "spawned.0", Some(A)),
            birth("spawned.0", A, "first"),
            start(A, 7),
            saw(A, "proved"),
        ];
        lines.extend(after);
        read(&lines, Source::Registered)
    };
    // Two competing moves both start: from the first of those starts on,
    // which launch runs is unknown. What was proved before stands.
    let competing = task(vec![
        fact(A, B, "one"),
        fact(A, C, "two"),
        start(B, 8),
        saw(A, "between-the-starts"),
        start(C, 9),
        saw(A, "after-both"),
    ]);
    assert!(competing[0].task.incomplete);
    assert_eq!(served(&competing[0]), [Some("proved")]);
    // A start no record names leaves the same doubt.
    let unnamed = task(vec![start(C, 8), saw(A, "late"), saw(C, "unnamed")]);
    assert!(unnamed[0].task.incomplete);
    assert_eq!(served(&unnamed[0]), [Some("proved")]);
    // A later activated move proves its own launch again, and only that one.
    let moved_on = task(vec![
        start(C, 8),
        saw(A, "late"),
        fact(A, B, "second"),
        start(B, 9),
        saw(B, "of-b"),
    ]);
    assert_eq!(served(&moved_on[0]), [Some("proved"), Some("of-b")]);
    // A start of the replaced launch ends the span of its successor.
    let back = moved(&[], &[saw(B, "of-b"), start(A, 9), saw(B, "after-a")]);
    assert_eq!(served(&back[0]), [None, Some("of-b")]);
}

#[test]
fn a_restart_of_the_same_launch_or_a_move_that_never_started_keeps_the_span() {
    let task = |after: Vec<String>| {
        let mut lines = vec![
            assign(ID, "spawned.0", Some(A)),
            birth("spawned.0", A, "first"),
            start(A, 7),
        ];
        lines.extend(after);
        read(&lines, Source::Registered)
    };
    let restarted = task(vec![start(A, 9), saw(A, "again")]);
    assert_eq!(served(&restarted[0]), [Some("again")]);
    // Incomplete attribution alone takes no observation away.
    let unstarted = task(vec![fact(A, B, "second"), saw(A, "still")]);
    assert!(unstarted[0].task.incomplete);
    assert_eq!(served(&unstarted[0]), [Some("still")]);
}
