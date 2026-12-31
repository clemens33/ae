//! Durable facts of a private session after the server disappeared.
#![allow(
    clippy::expect_used,
    reason = "a fixture failure names the absent fact"
)]
use super::{CONFIG, Fleet, success};
use ae::time::Timestamp;
use std::fs;

fn text(fleet: &Fleet, args: &[&str]) -> String {
    let output = fleet.run(args);
    success(&output);
    String::from_utf8(output.stdout).expect("report")
}

fn late(fleet: &Fleet, name: &str) {
    fleet.missing(name, 600, Some(60));
    let dir = fleet.dir(name);
    let own = (fleet.epoch - 600).to_string();
    ae::meta::rewrite(&dir, "started", Some(&own)).expect("session launch");
    let spawn = fleet.epoch - 20;
    fs::write(dir.join(".launch-attempt"), format!("{spawn}\n")).expect("late spawn");
}

#[test]
fn the_beat_belongs_to_the_session_start_and_so_does_the_stop() {
    let fleet = Fleet::new("rbbeat");
    for name in ["spawned", "retry", "legacy", "clean"] {
        late(&fleet, name);
    }
    let mut resume = fleet.command(&["retry", "--no-attach"]);
    let log = crate::session_launch::launchx_trace_command(&mut resume, &fleet.scratch);
    let tmux = fleet.scratch.join("trace-bin/tmux");
    let script = fs::read_to_string(&tmux).expect("wrapper");
    let fail = r#"exit 1 if grep { $_ eq 'new-session' } @ARGV;"#;
    fs::write(tmux, script.replace("exec {", &format!("{fail}\nexec {{"))).expect("failure");
    assert!(!resume.output().expect("failed create").status.success());
    let trace = fs::read_to_string(log).expect("trace");
    assert!(trace.contains("new-session"));
    ae::meta::rewrite(&fleet.dir("legacy"), "started", None).expect("old meta");
    fleet.event("clean", 40, "stop-result", "already stopped");
    let list = text(&fleet, &["list"]);
    assert!(
        list.contains("Crashed: spawned.") && list.contains("restores it"),
        "{list}"
    );
    for other in ["retry", "legacy", "clean"] {
        assert!(!list.contains(other), "{list}");
    }
    success(&fleet.run(&["--no-attach"]));
    assert_eq!(fleet.names(), ["keeper", "spawned"]);
}

#[test]
fn the_empty_list_limits_names_and_respects_the_switch() {
    let fleet = Fleet::new("rbnames");
    let names = ["jay", "fox", "hen", "cat", "dog", "owl", "elk"];
    for name in names {
        late(&fleet, name);
    }
    let list = text(&fleet, &["list"]);
    let shown = names.iter().filter(|n| list.contains(**n)).count();
    assert_eq!(shown, 5, "{list}");
    assert!(
        list.contains("and 2 more") && list.contains("Plain `ae` restores"),
        "{list}"
    );
    let config = format!("{CONFIG}restore = off\n");
    fs::write(fleet.home.join("config"), config).expect("disable restore");
    let off = text(&fleet, &["list"]);
    assert!(
        off.contains("ae <name>") && !off.contains("Plain `ae` restores"),
        "{off}"
    );
    assert_eq!(fleet.names(), ["keeper"]);
}

#[test]
fn working_is_history_after_a_stop_and_after_a_new_start() {
    let fleet = Fleet::new("rbstate");
    fleet.launch("saved");
    let dir = fleet.dir("saved");
    let now = Timestamp::now();
    let meta = ae::meta::Meta::read(&dir).expect("identity");
    let id = meta.session_id().expect("uuid");
    let viewer = ae::requests::Viewer {
        slot: "main".into(),
        session: "saved".into(),
        display: "lead".into(),
        session_id: id.into(),
    };
    let read = || String::from_utf8(ae::state::read(&dir, &viewer)).expect("state");
    let job = ae::state::Declaration {
        value: "working".into(),
        reason: "batch job".into(),
        on: None,
        until_secs: Some(3600),
    };
    ae::state::declare(&dir, &viewer, &job, now).expect("bounded work");
    assert!(read().contains("quiet until"));
    success(&fleet.run(&["stop", "saved"]));
    let before = text(&fleet, &["list", "--all"]);
    let history = "no current status · said working before the stop: batch job";
    assert!(before.contains(history), "{before}");
    let json = text(&fleet, &["list", "--all", "--json"]);
    assert!(json.contains(r#""state":"working""#), "{json}");
    fleet.launch("saved");
    crate::support::evidence("the new main start", || {
        let rows = fs::read_to_string(dir.join("events.jsonl")).map_err(|e| e.to_string())?;
        let starts = rows.matches(r#""action":"conversation-"#).count();
        (starts >= 2).then_some(()).ok_or(rows)
    });
    let own = now.epoch().to_string();
    ae::meta::rewrite(&dir, "started", Some(&own)).expect("same-second session floor");
    let after = text(&fleet, &["list", "--all"]);
    assert!(
        after.contains("no current status") && !after.contains("working"),
        "{after}"
    );
    let status = read();
    let past = "lead state: said working before this start — batch job";
    assert!(
        status.contains(past) && !status.contains("quiet until"),
        "{status}"
    );
    let key = ae::events::SessionKey::new("saved", id);
    let held = || {
        let rows = crate::relay_chat_spec::events(&dir);
        ae::watchdog::quietbound::quiet_bound(&rows, key, "main", "lead").is_some()
    };
    assert!(!held());
    ae::state::declare(&dir, &viewer, &job, Timestamp::now()).expect("the same job declared anew");
    assert!(held() && read().contains("quiet until"));
    assert!(!text(&fleet, &["list"]).contains("said working"));
}
