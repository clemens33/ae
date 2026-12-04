//! Task records exercised through the real CLI and private fixture state.
//! The launch facts describe configured values. No transcript or vendor runs.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private fixture files and processes"
)]

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use ae::events::Event;
use ae::json::{self, Value};

use super::super::cli::{OwnedScratch, ae};
use super::super::seat_relaunch::Rig as ReseatRig;
use super::{Rig, tmux_present};

#[allow(
    clippy::duplicate_mod,
    reason = "reuse the released strict reader without editing the frozen spawntask acceptance"
)]
#[path = "../spec/spawntask_base_event.rs"]
mod base_event;

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const LEAD_LAUNCH: &str = "22222222-2222-4222-8222-222222222222";
const BIRTH: &str = "33333333-3333-4333-8333-333333333333";
const NEXT: &str = "44444444-4444-4444-8444-444444444444";
const STRAY: &str = "55555555-5555-4555-8555-555555555555";
const TASK: &str = "private task text marker";
const RESPONSE: &str = "private reply text marker";
const WITHDRAWN: &str = "the fixture no longer needs it";
const DROPPED: &str = "the fixture releases this obligation";
const SLOT: &str = "spawned.0";

type Out = (Option<i32>, String, String);

fn passed(out: Out, leg: &str) -> String {
    let (status, stdout, stderr) = out;
    assert_eq!(status, Some(0), "{leg}: {stdout}\n{stderr}");
    stdout
}

fn has_tmux(tag: &str) -> bool {
    tmux_present(OwnedScratch::root("sp", tag).path())
}

fn registered(dir: &Path) {
    let path = dir.join("meta");
    let text = fs::read_to_string(&path).expect("fixture meta");
    fs::write(
        path,
        format!("{text}session_id={SESSION}\nlaunch_id.main={LEAD_LAUNCH}\n"),
    )
    .expect("stamp fixture session and lead identity");
}

fn as_pane(rig: &Rig, pane: &str, sub: &str, args: &[&str]) -> Out {
    let out = ae()
        .env("AE_HOME", &rig.scratch)
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", pane)
        .env_remove("AE_SENDER_OVERRIDE")
        .arg(sub)
        .arg(&rig.dir)
        .args(args)
        .output()
        .expect("run the isolated helper");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn stats(root: &Path, json: bool) -> String {
    let mut command = ae();
    command
        .env("AE_HOME", root)
        .env("CONFIG_FILE", root.join("config"))
        .args(["stats", "tasks"]);
    if json {
        command.arg("--json");
    }
    let out = command.output().expect("run ae stats tasks");
    assert!(
        out.status.success(),
        "ae stats tasks failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("UTF-8 task report")
}

fn array<'a>(object: &'a Value, key: &str) -> &'a [Value] {
    let Some(Value::Arr(values)) = object.get(key) else {
        panic!("missing array {key}: {object:?}");
    };
    values
}

fn task<'a>(report: &'a Value, id: &str) -> &'a Value {
    let matches: Vec<_> = array(report, "tasks")
        .iter()
        .filter(|item| item.get_str("id") == Some(id))
        .collect();
    assert_eq!(matches.len(), 1, "one task for {id}: {report:?}");
    matches[0]
}

fn lines(events: &str, action: &str) -> Vec<Event> {
    events
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| event.action == action)
        .collect()
}

fn opening(events: &str, name: &str) -> Event {
    let all: Vec<_> = lines(events, "assign")
        .into_iter()
        .filter(|event| event.target.as_deref() == Some(name))
        .collect();
    assert_eq!(all.len(), 1, "one opening for {name}");
    all.into_iter().next().expect("the assignment")
}

fn event_id(event: &Event) -> &str {
    event.reference.as_deref().expect("assignment id")
}

fn pane(rig: &Rig, name: &str) -> String {
    rig.panes()
        .into_iter()
        .find(|(_, _, agent)| agent == name)
        .map(|(pane, _, _)| pane)
        .expect("fixture agent pane")
}

fn start_composer(rig: &Rig) {
    let cmd = format!("exec perl {}", rig.scratch.join("claude").display());
    let (ok, why) = rig.tmux(&["respawn-pane", "-k", "-t", &rig.main_pane, &cmd]);
    assert!(ok, "lead starts its fake composer: {why}");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if rig
            .tmux(&["capture-pane", "-p", "-t", &rig.main_pane])
            .1
            .contains("fake-model")
        {
            return;
        }
        assert!(Instant::now() < deadline, "lead did not draw its composer");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn add_flag_profile(rig: &Rig) {
    let path = rig.scratch.join("config");
    let text = fs::read_to_string(&path).expect("fixture config");
    fs::write(
        path,
        text.replacen(
            "[profiles]\n",
            &format!(
                "[profiles]\nflagged = \"{} --model configured-x --effort high\"\n",
                rig.scratch.join("claude").display()
            ),
            1,
        ),
    )
    .expect("independent profile, model and effort values");
}

fn assert_lifecycle(task: &Value, opening: &Event, closing: &Event, outcome: &str) {
    let producer = task.get("producer").expect("task producer");
    assert_eq!(producer.get_str("name"), opening.target.as_deref());
    assert_eq!(producer.get_str("slot"), opening.target_slot.value());
    assert_eq!(
        task.get_str("opened_at"),
        Some(opening.ts.to_string().as_str())
    );
    assert_eq!(
        task.get_str("terminal_at"),
        Some(closing.ts.to_string().as_str())
    );
    assert_eq!(task.get_str("outcome"), Some(outcome));
}

fn assert_reported_closure(
    report: &Value,
    journal: &str,
    open: &Event,
    action: &str,
    outcome: &str,
    reason: Option<&str>,
) {
    let closing = lines(journal, action)
        .into_iter()
        .find(|event| {
            event.reference.as_deref() == Some(event_id(open))
                || (action == "retire" && event.target.as_deref() == Some(open.actor.as_str()))
        })
        .expect("the real closing event");
    let reading = task(report, event_id(open));
    assert_lifecycle(reading, open, &closing, outcome);
    assert_eq!(reading.get_str("reason"), reason);
}

fn assert_birth_profiles(report: &Value, withdraw: &Event, drop_owed: &Event) {
    let segment = &array(task(report, event_id(withdraw)), "segments")[0];
    assert_eq!(segment.get_str("profile"), Some("flagged"));
    assert_eq!(segment.get_str("configured_model"), Some("configured-x"));
    assert_eq!(segment.get_str("configured_effort"), Some("high"));
    let segment = &array(task(report, event_id(drop_owed)), "segments")[0];
    assert_eq!(segment.get_str("profile"), Some("fake"));
    assert_eq!(segment.get_str("configured_model"), None);
    assert_eq!(segment.get_str("configured_effort"), None);
}

#[test]
fn taskrec_counts_real_reply_withdraw_drop_and_bare_retirement_separately() {
    if !has_tmux("taskrec-live") {
        return;
    }
    let rig = Rig::new("taskrec-live");
    registered(&rig.dir);
    add_flag_profile(&rig);
    let stamp = rig.tmux(&[
        "set-option",
        "-t",
        &rig.session,
        "@ae_session_uuid",
        SESSION,
    ]);
    assert!(stamp.0, "private session identity: {}", stamp.1);

    passed(
        rig.run(
            ae::cli::SPAWN,
            &["answered", "--using", "flagged", "--", TASK],
        ),
        "spawn answered",
    );
    let answer = opening(&rig.events(), "answered");
    start_composer(&rig);
    passed(
        as_pane(
            &rig,
            &pane(&rig, "answered"),
            ae::cli::REPLY,
            &["--as", "answered", event_id(&answer), RESPONSE],
        ),
        "reply",
    );

    passed(
        rig.run(
            ae::cli::SPAWN,
            &["withdrawn", "--using", "flagged", "--", TASK],
        ),
        "spawn withdrawn",
    );
    let withdraw = opening(&rig.events(), "withdrawn");
    passed(
        rig.run(ae::cli::WITHDRAW, &[event_id(&withdraw), WITHDRAWN]),
        "withdraw",
    );
    passed(rig.run(ae::cli::RETIRE, &["withdrawn"]), "retire withdrawn");

    passed(
        rig.run(ae::cli::SPAWN, &["dropped", "--using", "fake", "--", TASK]),
        "spawn dropped into the freed slot",
    );
    let drop_owed = opening(&rig.events(), "dropped");
    assert_eq!(
        drop_owed.target_slot, withdraw.target_slot,
        "actual slot reuse"
    );
    passed(
        rig.run(ae::cli::RETIRE, &["dropped", "--drop-owed", DROPPED]),
        "retire --drop-owed",
    );

    passed(
        rig.run(ae::cli::SPAWN, &["sender", "--using", "fake"]),
        "taskless spawner seat",
    );
    passed(
        as_pane(
            &rig,
            &pane(&rig, "sender"),
            ae::cli::SPAWN,
            &["orphan", "--using", "flagged", "--", TASK],
        ),
        "spawn from a removable asker",
    );
    let orphan = opening(&rig.events(), "orphan");
    passed(
        rig.run(ae::cli::RETIRE, &["sender"]),
        "retire the asker without a reply",
    );

    let before = rig.events();
    let raw = stats(&rig.scratch, true);
    assert!(!raw.contains(TASK) && !raw.contains(RESPONSE), "{raw}");
    let report = json::parse(&raw).expect("JSON task report");
    assert_eq!(array(&report, "tasks").len(), 4, "{raw}");
    for (open, action, outcome, reason) in [
        (&answer, "reply", "done", None),
        (&withdraw, "cancel", "cancelled", Some(WITHDRAWN)),
        (&drop_owed, "retire-request", "cancelled", Some(DROPPED)),
        (&orphan, "retire", "unfinished", None),
    ] {
        assert_reported_closure(&report, &before, open, action, outcome, reason);
    }
    assert_birth_profiles(&report, &withdraw, &drop_owed);
    assert_eq!(
        rig.events(),
        before,
        "the report leaves its source byte-exact"
    );
}

/// Drives the real reseat producer and uses the existing frozen base strict
/// parser for both new writer-produced lines. The parser's strict code did
/// not change between that extract's base and 09a26f211.
#[test]
fn taskrec_reseat_keeps_one_assignment_and_accepts_both_writer_rows_at_base() {
    if !has_tmux("taskrec-move") {
        return;
    }
    let rig = ReseatRig::new("taskrec-move");
    registered(&rig.dir);
    let stamp = rig.tmux(&[
        "set-option",
        "-t",
        &rig.session,
        "@ae_session_uuid",
        SESSION,
    ]);
    assert!(stamp.0, "private session identity: {}", stamp.1);

    passed(
        rig.run(
            ae::cli::SPAWN,
            &["moved", "--using", "fake-claude", "--", TASK],
        ),
        "spawn the reseat producer",
    );
    let open = opening(&rig.events(), "moved");
    let before_launch = rig.meta_row("launch_id.spawned.0");
    let slot_key = open.target_slot.value().expect("producer slot");
    assert_eq!(slot_key, SLOT);
    let (ok, worker_pane) = rig.tmux(&[
        "list-panes",
        "-s",
        "-t",
        &rig.session,
        "-F",
        "#{pane_id} #{@ae_slot}",
    ]);
    assert!(ok, "list private panes: {worker_pane}");
    let worker_pane = worker_pane
        .lines()
        .find_map(|line| line.strip_suffix(" spawned.0"))
        .expect("the worker's original pane");
    rig.kill_tools(worker_pane);
    passed(
        rig.run_top(
            &rig.main_pane,
            &["reseat", &rig.session, "moved", "--using", "fake-opencode"],
        ),
        "move the open assignment to a new profile",
    );
    let after_launch = rig.meta_row("launch_id.spawned.0");
    assert_ne!(before_launch, after_launch);

    let events = rig.events();
    let strict_rows: Vec<_> = events
        .lines()
        .filter(|line| {
            Event::parse_line(line)
                .is_ok_and(|event| matches!(event.action.as_str(), "assign" | "seat-launch"))
        })
        .collect();
    assert_eq!(
        strict_rows.len(),
        2,
        "one opening and one seat move: {events}"
    );
    for line in strict_rows {
        let event = base_event::parse(line).expect("the older strict reader accepts the new bytes");
        assert_eq!(event.target_slot.value(), Some(SLOT));
        assert_eq!(event.target_session_id.value(), Some(SESSION));
        assert_eq!(
            event.target_launch_id.value(),
            None,
            "no role authorization pin added"
        );
        let value = json::parse(line).expect("writer-produced JSONL");
        if event.action == "assign" {
            assert_eq!(value.get_str("assign_launch"), Some(before_launch.as_str()));
        } else {
            assert_eq!(
                value.get_str("seat_prior_launch"),
                Some(before_launch.as_str())
            );
            assert_eq!(value.get_str("seat_launch"), Some(after_launch.as_str()));
        }
    }

    let raw = stats(&rig.scratch, true);
    let report = json::parse(&raw).expect("JSON task report");
    assert_eq!(array(&report, "tasks").len(), 1, "{raw}");
    let item = task(&report, event_id(&open));
    assert_eq!(item.get_str("outcome"), Some("open"));
    let profiles: Vec<_> = array(item, "segments")
        .iter()
        .map(|segment| segment.get_str("profile"))
        .collect();
    assert_eq!(
        profiles,
        [Some("fake-claude"), Some("fake-opencode")],
        "{raw}"
    );
    assert_eq!(
        item.get("attribution_incomplete"),
        Some(&Value::Bool(false))
    );
    assert_eq!(rig.events(), events, "read-only task report");
}

fn record(at: &str, action: &str, extra: &str) -> String {
    format!(r#"{{"ts":"{at}","action":"{action}"{extra}}}"#)
}

fn fixture_task(id: &str, launch: &str, slot: &str, close_at: &str, profile: &str) -> Vec<String> {
    let opened = "2026-12-02T10:00:00Z";
    let name = slot.replace('.', "-");
    let worker = format!(
        r#","target":"{name}","target_slot":"{slot}","target_session":"fixture","target_session_id":"{SESSION}""#
    );
    let owner = format!(
        r#","actor":"lead","actor_slot":"main","actor_session":"fixture","actor_session_id":"{SESSION}""#
    );
    vec![
        record(
            opened,
            "assign",
            &format!(r#"{owner}{worker},"ref":"{id}","assign_launch":"{launch}""#),
        ),
        record(
            opened,
            "worker-birth",
            &format!(
                r#"{owner}{worker},"birth_v":1,"birth":"{launch}","birth_profile":"{profile}","birth_tool":"claude","birth_model":"named-model","birth_effort":"high""#
            ),
        ),
        record(
            close_at,
            "reply",
            &format!(
                r#","actor":"{name}","actor_slot":"{slot}","actor_session":"fixture","actor_session_id":"{SESSION}","target":"lead","target_slot":"main","target_session":"fixture","target_session_id":"{SESSION}","ref":"{id}""#
            ),
        ),
    ]
}

fn stat_fixture(tag: &str, records: &[String]) -> OwnedScratch {
    let root = OwnedScratch::root("tr", tag);
    let dir = root.path().join("sessions/fixture");
    fs::create_dir_all(&dir).expect("fixture source");
    fs::write(
        dir.join("meta"),
        format!(
            "session=fixture\nschema=2\nmode=local\nsession_id={SESSION}\nwork_dir={}\nseat.main=lead\nprofile.main=fixture\nagent_bin.main=claude\n",
            root.path().display()
        ),
    )
    .expect("registered fixture meta");
    fs::write(dir.join("events.jsonl"), records.join("\n") + "\n").expect("fixture journal");
    root
}

fn profile_row<'a>(table: &'a str, profile: &str) -> Vec<&'a str> {
    table
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .find(|row| row.first() == Some(&profile))
        .expect("a row for the configured profile")
}

#[test]
fn taskrec_table_uses_the_median_and_counts_incomplete_duration_samples() {
    const FIRST: &str = "ae-20261202T100000Z-00000001";
    const SECOND: &str = "ae-20261202T100000Z-00000002";
    const BACKWARDS: &str = "ae-20261202T100000Z-00000003";
    let records = [
        fixture_task(FIRST, BIRTH, SLOT, "2026-12-02T10:00:02Z", "bucket"),
        fixture_task(SECOND, NEXT, "spawned.1", "2026-12-02T10:00:51Z", "bucket"),
        fixture_task(
            BACKWARDS,
            STRAY,
            "spawned.2",
            "2026-12-02T09:59:59Z",
            "bucket",
        ),
    ]
    .concat();
    let root = stat_fixture("table", &records);
    let text = stats(root.path(), false);
    let header: Vec<_> = text
        .lines()
        .next()
        .expect("task table header")
        .split_whitespace()
        .collect();
    let row = profile_row(&text, "bucket");
    let cell = |name| {
        let col = header
            .iter()
            .position(|column| *column == name)
            .expect("task table column");
        row[col]
    };
    for (name, value) in [
        ("PROFILE", "bucket"),
        ("TASKS", "3"),
        ("DONE", "3"),
        ("CANCELLED", "0"),
        ("UNFINISHED", "0"),
        ("OPEN", "0"),
        ("MEDIAN", "26s"),
    ] {
        assert_eq!(cell(name), value, "{text}");
    }
    let ends: Vec<_> = cell("RANGE").split(['–', '-']).collect();
    assert_eq!(ends, ["2s", "51s"], "{text}");
    assert!(text.contains("clock-skewed: 1"), "{text}");
    assert!(text.contains("served model observed 0 of 3"), "{text}");
    let lower = text.to_ascii_lowercase();
    for word in ["recommend", "best", "prefer", "rank"] {
        assert!(
            !lower.contains(word),
            "no advice in the task report: {text}"
        );
    }
}

#[test]
fn taskrec_marks_a_surviving_unmatched_start_and_ignores_a_post_close_attempt() {
    const MISSING: &str = "ae-20261202T100000Z-00000004";
    const TOO_LATE: &str = "ae-20261202T100000Z-00000005";
    let mut missing = fixture_task(MISSING, BIRTH, SLOT, "2026-12-02T10:00:02Z", "first");
    missing.insert(
        2,
        record(
            "2026-12-02T10:00:02Z",
            "conversation-new",
            &format!(
                r#","actor":"watchdog","target":"spawned-0","target_slot":"{SLOT}","target_session":"fixture","target_session_id":"{SESSION}","ref":"{SLOT}:{STRAY}:42 - pending""#
            ),
        ),
    );
    let mut late = fixture_task(
        TOO_LATE,
        NEXT,
        "spawned.1",
        "2026-12-02T10:00:02Z",
        "second",
    );
    late.push(record(
        "2026-12-02T10:00:02Z",
        "conversation-new",
        &format!(
            r#","actor":"watchdog","target":"spawned-1","target_slot":"spawned.1","target_session":"fixture","target_session_id":"{SESSION}","ref":"spawned.1:{STRAY}:43 - pending""#
        ),
    ));
    let root = stat_fixture("coverage", &[missing, late].concat());
    let raw = stats(root.path(), true);
    let report = json::parse(&raw).expect("JSON task report");
    for (id, incomplete, profile) in [(MISSING, true, "first"), (TOO_LATE, false, "second")] {
        let item = task(&report, id);
        let segments = array(item, "segments");
        assert_eq!(segments.len(), 1, "{raw}");
        assert_eq!(segments[0].get_str("profile"), Some(profile), "{raw}");
        assert_eq!(
            item.get("attribution_incomplete"),
            Some(&Value::Bool(incomplete)),
            "{raw}"
        );
    }
    let text = stats(root.path(), false);
    assert!(text.contains("configured model unknown: 1"), "{text}");
    assert!(text.contains("configured effort unknown: 1"), "{text}");
}

#[path = "taskclass_spec.rs"]
mod taskclass_spec;
