use super::{Args, Group, Report, Row, aggregate, parse_args, render_json, render_text, span};
use crate::taskrec::{Flag, Outcome, Role, Segment, Served, Size, Task};
use crate::time::Timestamp;

fn words(text: &[&str]) -> Vec<String> {
    text.iter().map(|word| (*word).to_owned()).collect()
}

fn segment(profile: Option<&str>, model: Flag, effort: Flag) -> Segment {
    Segment {
        launch: None,
        profile: profile.map(ToOwned::to_owned),
        tool: None,
        model,
        effort,
        served: None,
    }
}

fn task(segments: Vec<Segment>, incomplete: bool) -> (String, Task) {
    (
        "fx".to_owned(),
        Task {
            id: "ae-1".to_owned(),
            spawner: "lead".to_owned(),
            producer: "w".to_owned(),
            slot: "spawned.0".to_owned(),
            role: Role::Unclassified,
            size: Size::Unclassified,
            opened: Timestamp::from_epoch(100),
            terminal: Some(Timestamp::from_epoch(110)),
            outcome: Outcome::Done,
            reason: None,
            ended: None,
            segments,
            incomplete,
        },
    )
}

#[test]
fn the_grammar_is_tasks_with_an_optional_json_flag() {
    assert_eq!(parse_args(&words(&["tasks"])), Ok(Args { json: false }));
    assert_eq!(
        parse_args(&words(&["tasks", "--json"])),
        Ok(Args { json: true })
    );
    assert_eq!(parse_args(&[]), Err(None));
    assert_eq!(
        parse_args(&words(&["seats"])),
        Err(Some("seats".to_owned()))
    );
    assert_eq!(
        parse_args(&words(&["tasks", "--csv"])),
        Err(Some("--csv".to_owned()))
    );
}

#[test]
fn the_median_is_arithmetic_and_floored() {
    let row = |durations: &[i64]| Row {
        durations: durations.to_vec(),
        ..Row::default()
    };
    assert_eq!(row(&[]).median(), None);
    assert_eq!(row(&[7]).median(), Some(7));
    assert_eq!(row(&[2, 100]).median(), Some(51));
    assert_eq!(row(&[2, 51]).median(), Some(26));
    assert_eq!(row(&[1, 2, 9]).median(), Some(2));
}

#[test]
fn spans_read_in_whole_units() {
    assert_eq!(span(0), "0s");
    assert_eq!(span(59), "59s");
    assert_eq!(span(65), "1m05s");
    assert_eq!(span(3600 + 7 * 60 + 30), "1h07m");
}

#[test]
fn coverage_counts_a_task_when_any_segment_lacks_a_value() {
    let known = || Flag::Value("x".to_owned());
    let tasks = [
        task(vec![segment(Some("p"), known(), known())], false),
        task(
            vec![
                segment(Some("p"), known(), known()),
                segment(Some("q"), Flag::Absent, known()),
            ],
            false,
        ),
        task(vec![segment(Some("p"), known(), known())], true),
        task(vec![segment(None, Flag::Unknown, Flag::Unknown)], false),
        task(vec![segment(Some("unknown"), known(), known())], false),
    ];
    let (rows, coverage) = aggregate(&tasks);
    assert_eq!(coverage.tasks, 5);
    assert_eq!(coverage.model_unknown, 3);
    assert_eq!(coverage.effort_unknown, 2);
    assert_eq!(coverage.incomplete, 1);
    assert_eq!(coverage.without_profile, 1);
    assert_eq!(coverage.reseated, 1);
    let row = |name: Option<&str>| {
        rows.get(&Group {
            profile: name.map(ToOwned::to_owned),
            role: Role::Unclassified,
            size: Size::Unclassified,
        })
        .map(|row| row.tasks)
    };
    assert_eq!(row(Some("p")), Some(3));
    // A profile named `unknown` is a profile, never the row of no profile.
    assert_eq!(row(Some("unknown")), Some(1));
    assert_eq!(row(None), Some(1));
    let report = Report {
        tasks: tasks.to_vec(),
        ..Report::default()
    };
    let text = render_text(&report);
    let cells: Vec<&str> = text
        .lines()
        .skip(1)
        .take(3)
        .map(|line| line.split("  ").next().unwrap_or_default())
        .collect();
    assert_eq!(cells, ["p", "unknown", "(no profile)"], "{text}");
    let json = render_json(&report);
    let unclassed = r#""role":"unclassified","size":"unclassified","tasks":1,"#;
    for profile in ["null", r#""unknown""#] {
        let opening = format!(r#"{{"profile":{profile},{unclassed}"#);
        assert!(json.contains(&opening), "{opening}: {json}");
    }
}

#[test]
fn rows_follow_the_profile_then_the_declared_class_order_with_no_profile_last() {
    let known = || Flag::Value("x".to_owned());
    let classed = |profile: Option<&str>, role: Role, size: Size| {
        let (label, mut task) = task(vec![segment(profile, known(), known())], false);
        task.role = role;
        task.size = size;
        (label, task)
    };
    let report = Report {
        tasks: vec![
            classed(None, Role::Build, Size::S),
            classed(Some("p"), Role::Unclassified, Size::Unclassified),
            classed(Some("p"), Role::Unclassified, Size::S),
            classed(Some("p"), Role::Judge, Size::Unclassified),
            classed(Some("p"), Role::Build, Size::L),
            classed(Some("p"), Role::Build, Size::M),
            classed(Some("p"), Role::Build, Size::S),
            classed(Some("p"), Role::Review, Size::M),
            classed(Some("a"), Role::Chore, Size::M),
        ],
        ..Report::default()
    };
    let text = render_text(&report);
    let rows: Vec<Vec<&str>> = text
        .lines()
        .skip(1)
        .take(report.tasks.len())
        .map(|line| {
            line.split("  ")
                .map(str::trim)
                .filter(|cell| !cell.is_empty())
                .take(3)
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        [
            ["a", "chore", "M"],
            ["p", "build", "S"],
            ["p", "build", "M"],
            ["p", "build", "L"],
            ["p", "review", "M"],
            ["p", "judge", "unclassified"],
            ["p", "unclassified", "S"],
            ["p", "unclassified", "unclassified"],
            ["(no profile)", "build", "S"],
        ],
        "{text}"
    );
    // One task counts once however many of its two axes are unclassified.
    assert_eq!(aggregate(&report.tasks).1.unclassified, 3);
    assert!(text.contains("; unclassified: 3; "), "{text}");
    assert!(render_json(&report).contains(r#""unclassified":3,"#));
}

#[test]
fn a_task_counts_as_observed_once_and_shows_what_each_segment_served() {
    let known = || Flag::Value("x".to_owned());
    let served = |model: &str, source: Option<&str>| Segment {
        served: Some(Served {
            model: model.to_owned(),
            source: source.map(ToOwned::to_owned),
        }),
        ..segment(Some("p"), known(), known())
    };
    let report = Report {
        tasks: vec![
            task(
                vec![served("one", Some("frame")), served("two", None)],
                false,
            ),
            task(vec![segment(Some("p"), known(), known())], false),
        ],
        ..Report::default()
    };
    assert_eq!(aggregate(&report.tasks).1.served_observed, 1);
    let json = render_json(&report);
    for segment in [
        r#""configured_effort_state":"value","served_model":"one","served_source":"frame"}"#,
        r#""configured_effort_state":"value","served_model":"two"}"#,
        r#""configured_effort_state":"value"}"#,
    ] {
        assert!(json.contains(segment), "{segment}: {json}");
    }
    assert!(json.contains(r#""served_model_observed":1,"#), "{json}");
    let text = render_text(&report);
    assert!(text.contains("served model observed 1 of 2;"), "{text}");
}

fn assignment(id: &str) -> Vec<u8> {
    format!(
        "{{\"ts\":\"2026-12-03T10:00:00Z\",\"actor\":\"lead\",\"action\":\"assign\",\"target\":\"w\",\"target_slot\":\"spawned.0\",\"ref\":\"{id}\"}}\n"
    )
    .into_bytes()
}

#[test]
fn a_registered_session_wins_over_its_archive_whatever_case_its_meta_spells_the_id() {
    let fx = crate::stats_store::s5_fixture::Fixture::new();
    let journal = assignment("ae-20261203T100000Z-0000000a");
    fx.archive(crate::stats_store::s5_fixture::S, &journal);
    let ended = super::read(&fx.0);
    assert_eq!((ended.registered, ended.archived), (0, 1));
    assert_eq!(ended.tasks.len(), 1);

    let upper = crate::stats_store::s5_fixture::S.to_ascii_uppercase();
    fx.live("again", &upper, &journal);
    let report = super::read(&fx.0);
    assert_eq!(
        (report.registered, report.archived),
        (1, 0),
        "the archive is not ended while its incarnation is registered: {report:?}"
    );
    assert_eq!(report.tasks.len(), 1, "{report:?}");
    assert_eq!(report.tasks[0].1.outcome, Outcome::Open);
    assert!(report.unreadable.is_empty(), "{report:?}");
}

#[test]
fn a_registration_without_a_valid_id_is_unreadable_and_proves_no_archive_ended() {
    let fx = crate::stats_store::s5_fixture::Fixture::new();
    let journal = assignment("ae-20261203T100000Z-0000000a");
    fx.archive(crate::stats_store::s5_fixture::S, &journal);
    fx.live("broken", "not-a-uuid", &journal);
    let report = super::read(&fx.0);
    assert_eq!((report.registered, report.archived), (0, 0));
    assert!(report.tasks.is_empty());
    assert_eq!(report.unreadable.len(), 2, "{report:?}");
    assert!(report.unreadable[0].starts_with("broken ("), "{report:?}");
    assert!(
        report.unreadable[1].contains("registration census incomplete"),
        "{report:?}"
    );
    let text = super::render_text(&report);
    assert!(text.contains("2 unreadable (broken ("), "{text}");
}

#[test]
fn the_fixed_report_prose_advises_nothing() {
    let known = || Flag::Value("x".to_owned());
    let report = Report {
        tasks: vec![task(vec![segment(Some("p"), known(), known())], false)],
        ..Report::default()
    };
    for text in [render_text(&report), render_text(&Report::default())] {
        for word in ["recommend", "best", "prefer", "rank", "should"] {
            assert!(!text.contains(word), "{word}: {text}");
        }
    }
}

#[test]
fn every_line_that_does_not_parse_is_counted() {
    let fx = crate::stats_store::s5_fixture::Fixture::new();
    let mut journal = assignment("ae-20261203T100000Z-0000000a");
    journal.extend_from_slice(b"{not json\n\n[]\n");
    fx.live("again", crate::stats_store::s5_fixture::S, &journal);
    let report = super::read(&fx.0);
    assert_eq!((report.tasks.len(), report.unparsed), (1, 2), "{report:?}");
}

#[test]
fn a_missing_sessions_root_is_a_whole_empty_census() {
    let fx = crate::stats_store::s5_fixture::Fixture::new();
    fx.archive(
        crate::stats_store::s5_fixture::S,
        &assignment("ae-20261203T100000Z-0000000a"),
    );
    std::fs::remove_dir(fx.0.join("sessions")).expect("empty sessions root");
    let report = super::read(&fx.0);
    assert!(report.unreadable.is_empty(), "{report:?}");
    assert_eq!((report.registered, report.archived), (0, 1), "{report:?}");
}

#[test]
fn a_sessions_root_that_cannot_be_read_proves_no_archive_ended() {
    let fx = crate::stats_store::s5_fixture::Fixture::new();
    let file = fx.live("plain", crate::stats_store::s5_fixture::S, b"");
    // `<home>/sessions` below a regular file: not absent, unreadable.
    let report = super::read(&file.join("meta"));
    assert!(
        report
            .unreadable
            .first()
            .is_some_and(|why| why.starts_with("sessions (")),
        "{report:?}"
    );
    assert_eq!((report.registered, report.archived), (0, 0), "{report:?}");
}

#[test]
fn a_sessions_root_that_is_a_file_or_a_link_is_no_directory() {
    for link in [false, true] {
        let fx = crate::stats_store::s5_fixture::Fixture::new();
        fx.archive(
            crate::stats_store::s5_fixture::S,
            &assignment("ae-20261203T100000Z-0000000a"),
        );
        let sessions = fx.0.join("sessions");
        std::fs::remove_dir(&sessions).expect("empty sessions root");
        if link {
            let real = fx.0.join("real");
            std::fs::create_dir(&real).expect("link target");
            std::os::unix::fs::symlink(&real, &sessions).expect("sessions link");
        } else {
            std::fs::write(&sessions, b"").expect("sessions file");
        }
        let report = super::read(&fx.0);
        assert_eq!(
            report.unreadable.first().map(String::as_str),
            Some("sessions (no directory)"),
            "link={link}: {report:?}"
        );
        assert_eq!(report.archived, 0, "link={link}: {report:?}");
    }
}

#[test]
fn an_ended_archive_is_labelled_by_its_source_session() {
    let fx = crate::stats_store::s5_fixture::Fixture::new();
    fx.archive(
        crate::stats_store::s5_fixture::S,
        &assignment("ae-20261203T100000Z-0000000a"),
    );
    let report = super::read(&fx.0);
    let labels: Vec<&str> = report
        .tasks
        .iter()
        .map(|(label, _)| label.as_str())
        .collect();
    assert_eq!(labels, ["old"], "{report:?}");
}

#[test]
fn a_session_entry_that_is_a_file_or_a_link_is_no_directory() {
    for link in [false, true] {
        let fx = crate::stats_store::s5_fixture::Fixture::new();
        let journal = assignment("ae-20261203T100000Z-0000000a");
        fx.archive(crate::stats_store::s5_fixture::S, &journal);
        let entry = fx.0.join("sessions").join("plain");
        if link {
            let dir = fx.live("plain", crate::stats_store::s5_fixture::S, &journal);
            let moved = fx.0.join("moved");
            std::fs::rename(&dir, &moved).expect("move the registration out");
            std::os::unix::fs::symlink(&moved, &entry).expect("session link");
        } else {
            std::fs::write(&entry, b"").expect("session file");
        }
        let report = super::read(&fx.0);
        assert_eq!(
            report.unreadable.first().map(String::as_str),
            Some("plain (no directory)"),
            "link={link}: {report:?}"
        );
        assert_eq!(
            (report.registered, report.archived),
            (0, 0),
            "link={link}: {report:?}"
        );
    }
}

#[test]
fn each_outcome_is_counted_in_its_own_column() {
    let known = || Flag::Value("x".to_owned());
    let with = |outcome: Outcome| {
        let (label, mut task) = task(vec![segment(Some("p"), known(), known())], false);
        task.outcome = outcome;
        (label, task)
    };
    let mut skewed = with(Outcome::Done);
    skewed.1.terminal = Some(Timestamp::from_epoch(90));
    let report = Report {
        tasks: vec![
            with(Outcome::Done),
            with(Outcome::Done),
            with(Outcome::Cancelled),
            with(Outcome::Cancelled),
            with(Outcome::Cancelled),
            with(Outcome::Unfinished),
            skewed,
        ],
        ..Report::default()
    };
    assert_eq!(aggregate(&report.tasks).1.clock_skewed, 1);
    let json = render_json(&report);
    assert!(
        json.contains(r#""tasks":7,"done":3,"cancelled":3,"unfinished":1,"open":0"#),
        "{json}"
    );
    let text = render_text(&report);
    let row: Vec<&str> = text
        .lines()
        .nth(1)
        .unwrap_or_default()
        .split_whitespace()
        .take(8)
        .collect();
    assert_eq!(
        row,
        ["p", "unclassified", "unclassified", "7", "3", "3", "1", "0"],
        "{text}"
    );
}

#[test]
fn a_profile_cell_replaces_every_control_and_space_character() {
    assert_eq!(super::cell("a b\tc\u{1b}d\u{a0}e"), "a_b_c_d_e");
    assert_eq!(super::cell("plain-name.1"), "plain-name.1");
}

#[test]
fn a_spaced_profile_renders_as_one_padded_cell_and_keeps_its_name_in_json() {
    let known = || Flag::Value("x".to_owned());
    let report = Report {
        tasks: vec![task(
            vec![segment(Some("two words"), known(), known())],
            false,
        )],
        ..Report::default()
    };
    let text = render_text(&report);
    let row = text.lines().nth(1).unwrap_or_default();
    assert!(row.starts_with("two_words  "), "{text}");
    let cells: Vec<&str> = row.split_whitespace().collect();
    assert_eq!(cells[cells.len() - 2..], ["10s", "10s–10s"], "{text}");
    assert!(render_json(&report).contains(r#""profile":"two words""#));
}
