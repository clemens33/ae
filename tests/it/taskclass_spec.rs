//! S4 step 2 acceptance through the spawn helper and `ae stats tasks`.

use super::{
    BIRTH, NEXT, Rig, SESSION, SLOT, STRAY, TASK, Value, add_flag_profile, array, base_event,
    event_id, fixture_task, has_tmux, json, opening, passed, record, registered, stat_fixture,
    stats, task,
};

fn registered_rig(tag: &str) -> Rig {
    let rig = Rig::new(tag);
    registered(&rig.dir);
    let (ok, why) = rig.tmux(&[
        "set-option",
        "-t",
        &rig.session,
        "@ae_session_uuid",
        SESSION,
    ]);
    assert!(ok, "private session identity: {why}");
    rig
}

#[test]
fn taskclass_validates_spawn_values_before_a_seat_or_request_exists() {
    assert!(
        has_tmux("tc-bad"),
        "taskclass acceptance needs fixture tmux"
    );
    let rig = registered_rig("tc-bad");
    let meta = rig.meta();
    let journal = rig.events();
    let panes = rig.panes();
    let windows = rig.windows();
    for (flag, invalid, admitted) in [
        (
            "--role",
            "triage",
            &["build", "review", "navigate", "chore", "research", "judge"][..],
        ),
        ("--size", "XL", &["S", "M", "L"][..]),
    ] {
        let (status, stdout, stderr) = rig.run(
            ae::cli::SPAWN,
            &["invalid", "--using", "fake", flag, invalid, "--", TASK],
        );
        assert!(
            status.is_some_and(|code| code != 0),
            "{flag}: {stdout}\n{stderr}"
        );
        let diagnostic = format!("{stdout}\n{stderr}");
        let words: Vec<_> = diagnostic
            .split(|c: char| !c.is_ascii_alphanumeric())
            .collect();
        for word in admitted {
            assert!(words.contains(word), "missing {word}: {diagnostic}");
        }
        assert_eq!(rig.meta(), meta, "{flag} changed the roster");
        assert_eq!(rig.events(), journal, "{flag} changed the journal");
        assert_eq!(rig.panes(), panes, "{flag} changed the panes");
        assert_eq!(rig.windows(), windows, "{flag} changed the windows");
    }
}

#[test]
fn taskclass_spawn_records_independent_class_dimensions_and_base_reader_accepts_them() {
    assert!(
        has_tmux("tc-spawn"),
        "taskclass acceptance needs fixture tmux"
    );
    let rig = registered_rig("tc-spawn");
    add_flag_profile(&rig);
    let cases = [
        (
            "both",
            &["--role", "review", "--size", "S"][..],
            Some("review"),
            Some("S"),
        ),
        ("roleonly", &["--role", "build"][..], Some("build"), None),
        ("sizeonly", &["--size", "M"][..], None, Some("M")),
        ("neither", &[][..], None, None),
    ];
    // These words are the brief. The option delimiter protects them even
    // when the role or size of the assignment has already been supplied.
    let brief = "--role judge --size L private body";
    for (name, flags, _, _) in cases {
        let mut args = vec![name, "--using", "flagged"];
        args.extend_from_slice(flags);
        args.extend(["--", brief]);
        passed(rig.run(ae::cli::SPAWN, &args), name);
    }
    let journal = rig.events();
    let raw = stats(&rig.scratch, true);
    assert!(
        !raw.contains(brief),
        "the task report exposed the brief: {raw}"
    );
    let report = json::parse(&raw).expect("JSON task report");
    assert_eq!(array(&report, "tasks").len(), cases.len());
    for (name, _, role, size) in cases {
        let assign = opening(&journal, name);
        let id = event_id(&assign);
        let (line, value) = journal
            .lines()
            .filter_map(|line| json::parse(line).ok().map(|value| (line, value)))
            .find(|(_, value)| {
                value.get_str("action") == Some("assign") && value.get_str("ref") == Some(id)
            })
            .expect("the real assignment row");
        assert_eq!(value.get_str("assign_role"), role, "{line}");
        assert_eq!(value.get_str("assign_size"), size, "{line}");
        let old = base_event::parse(line).expect("the base strict reader accepts the new bytes");
        assert_eq!(old.action, "assign");
        assert_eq!(old.reference.as_deref(), Some(id));
        assert_eq!(old.target_slot.value(), assign.target_slot.value());
        assert_eq!(old.target_session_id.value(), Some(SESSION));
        assert_eq!(old.summary.as_deref(), Some(brief));
        let item = task(&report, id);
        assert_eq!(
            item.get_str("role"),
            Some(role.unwrap_or("unclassified")),
            "{item:?}"
        );
        assert_eq!(
            item.get_str("size"),
            Some(size.unwrap_or("unclassified")),
            "{item:?}"
        );
        assert_eq!(
            array(item, "segments")[0].get_str("configured_model"),
            Some("configured-x")
        );
    }
    assert_eq!(
        report
            .get("coverage")
            .and_then(|coverage| coverage.get("unclassified")),
        Some(&Value::Num(3))
    );
    let text = stats(&rig.scratch, false);
    let coverage = text
        .lines()
        .find(|line| line.starts_with("coverage:"))
        .expect("text coverage line");
    assert!(
        coverage
            .split(';')
            .map(str::trim)
            .any(|cell| cell == "unclassified: 3"),
        "{text}"
    );
    assert!(
        !text.contains(brief),
        "the text report exposed the brief: {text}"
    );
    assert_eq!(rig.events(), journal, "the report stays read-only");
}

fn with_class(records: &mut [String], class: &str) {
    let opened = records[0]
        .strip_suffix('}')
        .expect("fixture opening object");
    records[0] = format!("{opened}{class}}}");
}

#[test]
fn taskclass_table_keeps_profile_role_and_size_axes_independent() {
    let mut records = Vec::new();
    for (n, profile, role, size) in [
        (1, "amber", "build", "S"),
        (2, "amber", "review", "S"),
        (3, "amber", "build", "L"),
        (4, "blue", "build", "S"),
        (5, "amber", "build", "S"),
    ] {
        let mut assignment = fixture_task(
            &format!("ae-20261202T100000Z-{n:08x}"),
            &format!("{n:08x}-3333-4333-8333-333333333333"),
            &format!("spawned.{n}"),
            "2026-12-02T10:00:07Z",
            profile,
        );
        with_class(
            &mut assignment,
            &format!(r#", "assign_role":"{role}", "assign_size":"{size}""#),
        );
        records.extend(assignment);
    }
    let expected = [
        ("amber", "build", "L", 1),
        ("amber", "build", "S", 2),
        ("amber", "review", "S", 1),
        ("blue", "build", "S", 1),
    ];
    let root = stat_fixture("tc-table", &records);
    let text = stats(root.path(), false);
    let mut lines = text.lines();
    let header: Vec<_> = lines
        .next()
        .expect("task table header")
        .split_whitespace()
        .collect();
    let index = |name| {
        header
            .iter()
            .position(|column| *column == name)
            .unwrap_or_else(|| panic!("missing {name}: {text}"))
    };
    let (profile, role, size, total, done, median) = (
        index("PROFILE"),
        index("ROLE"),
        index("SIZE"),
        index("TASKS"),
        index("DONE"),
        index("MEDIAN"),
    );
    let mut rows: Vec<_> = lines
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .take_while(|row| {
            row.first()
                .is_some_and(|cell| matches!(*cell, "amber" | "blue"))
        })
        .map(|row| {
            assert_eq!(row[total], row[done], "{text}");
            assert_eq!(row[median], "7s", "{text}");
            (
                row[profile],
                row[role],
                row[size],
                row[total].parse::<i64>().expect("task count"),
            )
        })
        .collect();
    rows.sort_unstable();
    assert_eq!(rows, expected, "{text}");
    let raw = stats(root.path(), true);
    let report = json::parse(&raw).expect("JSON task report");
    let mut rows: Vec<_> = array(&report, "profiles")
        .iter()
        .map(|row| {
            let Some(Value::Num(count)) = row.get("tasks") else {
                panic!("missing task count: {row:?}")
            };
            let cell = |key| {
                row.get_str(key)
                    .unwrap_or_else(|| panic!("missing {key}: {row:?}"))
            };
            (cell("profile"), cell("role"), cell("size"), *count)
        })
        .collect();
    rows.sort_unstable();
    assert_eq!(rows, expected, "{raw}");
}

#[test]
fn taskclass_bad_persisted_evidence_never_discards_the_assignment_or_its_other_dimension() {
    const ID: &str = "ae-20261202T100000Z-00000001";
    for (tag, bad_role) in [
        (
            "tc-role-dup",
            r#""assign_role":"review", "assign_role":"build""#,
        ),
        ("tc-role-word", r#""assign_role":"triage""#),
    ] {
        let mut records = fixture_task(ID, BIRTH, SLOT, "2026-12-02T10:00:07Z", "amber");
        with_class(&mut records, &format!(r#", {bad_role}, "assign_size":"M""#));
        let root = stat_fixture(tag, &records);
        let raw = stats(root.path(), true);
        let report = json::parse(&raw).expect("JSON task report");
        let item = task(&report, ID);
        assert_eq!(item.get_str("role"), Some("unclassified"), "{tag}: {raw}");
        assert_eq!(item.get_str("size"), Some("M"), "{tag}: {raw}");
        assert_eq!(item.get_str("outcome"), Some("done"), "{tag}: {raw}");
        assert_eq!(
            array(item, "segments")[0].get_str("configured_model"),
            Some("named-model"),
            "{tag}: {raw}"
        );
        assert_eq!(
            report
                .get("sources")
                .and_then(|source| source.get("lines_not_parsed")),
            Some(&Value::Num(0)),
            "{tag}: {raw}"
        );
    }
}

fn observation(
    (session, slot, name): (&str, &str, &str),
    (birth, launch): (&str, &str),
    model: &str,
) -> String {
    // The observed kind already has a wire grammar. No ordinary seat writes
    // it at the base, so the fixture uses that grammar without adding a writer.
    let extra = format!(
        r#", "actor":"watchdog", "target":"{name}", "target_session_id":"{session}", "target_slot":"{slot}", "birth_v":1, "birth":"{birth}", "fact":"observed", "start":"{slot}:{launch}:41", "observed_source":"frame", "observed_model":"{model}""#,
    );
    record("2026-12-02T10:00:00Z", "worker-fact", &extra)
}

#[test]
fn taskclass_observes_only_a_matching_fact_between_open_and_close() {
    const HIT: &str = "ae-20261202T100000Z-00000001";
    const MISS: &str = "ae-20261202T100000Z-00000002";
    let close_at = "2026-12-02T10:00:00Z";
    let mut seen = fixture_task(HIT, BIRTH, SLOT, "2026-12-02T10:00:02Z", "amber");
    let [open, configured, close] = seen.as_slice() else {
        panic!("fixture task shape")
    };
    let positive = observation((SESSION, SLOT, "spawned-0"), (BIRTH, BIRTH), "runtime-only");
    base_event::parse(&positive).expect("the base strict reader accepts an observed worker fact");
    let repeated = positive.replace(close_at, "2026-12-02T10:00:01Z");
    assert_ne!(positive, repeated, "two distinct observations of one task");
    seen = vec![
        open.clone(),
        configured.clone(),
        positive,
        repeated,
        close.clone(),
    ];

    let idle = fixture_task(MISS, NEXT, "spawned.1", close_at, "amber");
    let [open, configured, close] = idle.as_slice() else {
        panic!("fixture task shape")
    };
    seen.extend([
        observation(
            (SESSION, "spawned.1", "spawned-1"),
            (NEXT, NEXT),
            "before-open",
        ),
        open.clone(),
        configured.clone(),
        observation(
            (STRAY, "spawned.1", "spawned-1"),
            (NEXT, NEXT),
            "foreign-session",
        ),
        observation(
            (SESSION, "spawned.2", "spawned-1"),
            (NEXT, NEXT),
            "foreign-slot",
        ),
        observation(
            (SESSION, "spawned.1", "spawned-1"),
            (STRAY, STRAY),
            "foreign-birth",
        ),
        observation(
            (SESSION, "spawned.1", "spawned-1"),
            (NEXT, STRAY),
            "foreign-launch",
        ),
        close.clone(),
        observation(
            (SESSION, "spawned.1", "spawned-1"),
            (NEXT, NEXT),
            "after-close",
        ),
    ]);
    let root = stat_fixture("tc-observed", &seen);
    let raw = stats(root.path(), true);
    let report = json::parse(&raw).expect("JSON task report");
    for (id, model) in [(HIT, Some("runtime-only")), (MISS, None)] {
        let segment = &array(task(&report, id), "segments")[0];
        assert_eq!(
            segment.get_str("configured_model"),
            Some("named-model"),
            "{raw}"
        );
        assert_eq!(segment.get_str("served_model"), model, "{raw}");
    }
    assert_eq!(
        report
            .get("coverage")
            .and_then(|value| value.get("served_model_observed")),
        Some(&Value::Num(1)),
        "{raw}"
    );
    let text = stats(root.path(), false);
    assert!(text.contains("served model observed 1 of 2"), "{text}");
}
