//! Frozen needsorcha acceptance (r2): slice A of the typed "needs the
//! orchestrator" wait (roadmap item 5, design section 10 tests 1 to 9, base
//! b5f9a304, binding lead rulings on `driver-notes.md` readings 1 to 6).
//!
//! Black-box via private tmux, real `ae _state`, `ae list`, `ae brief`,
//! `ae _watchdog-run`, and real session directories. No test names
//! `Kind::Orchestrator`; every test `t01` to `t09` is RED on base `b5f9a304`,
//! and rows that pass at base are marked as controls.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns private tmux fixtures, journals and session directories"
)]

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use ae::attention::Reason;
use ae::brief::card_for;
use ae::digest::{SessionEntry, Status};
use ae::events::Event;
use ae::harness_state::HarnessState;
use ae::json::{self, Value};
use ae::session::{AgentRuntime, RecordSnapshot, SessionRuntime, entry_from};
use ae::theme::{ATTENTION_RANK_OPTION, Mark, PANE_STATE_OPTION};
use ae::time::Timestamp;

use crate::cli::{OwnedChild, ae, helper};
use crate::o2guard_p2_spec::{Seat, World, ledger, uuid_of};
use crate::support::{PANE_WAIT, pane_command};
use crate::watchdog_step::Stepper;

const REASON: &str = "Need an orchestrator ruling: 1. keep slice A local | 2. escalate to owner (recommend 1 because scope is local; details: .local/needsorcha/q.md)";
const NO_ORCH_REFUSAL: &str = "ae: state not recorded: no orchestrator is running, so nobody would read this wait. Ask the human and declare waiting-user.";
const BASE_META: &str =
    "mode=local\nprofile.main=cl\nlayout=vertical\nidle_nudge_secs=0\ndone_confirmations=2\n";
const PAIR_META: &str =
    "mode=local\nprofile.main=cl\nlayout=lead-pair\nidle_nudge_secs=0\ndone_confirmations=2\n";

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn orch_session(world: &World, name: &str, agent: &str) -> Seat {
    let overlay = world.root.join("orchestrator.config");
    fs::write(&overlay, "").expect("write orchestrator overlay");
    let extra = format!(
        "{BASE_META}meta_agent=true\nlocal_config={}\n",
        overlay.display()
    );
    let seat = world.session(name, agent, &extra);
    let mut meta = fs::OpenOptions::new()
        .append(true)
        .open(seat.dir.join("meta"))
        .expect("open orchestrator meta");
    writeln!(meta, "main_pane={}", seat.pane).expect("append main_pane");
    seat
}

fn split_exec_sleep(world: &World, target_pane: &str) -> String {
    let (ok, out) = world.tmux(
        "split-window -d -P -F #{pane_id} -t",
        &[target_pane, "exec sleep 600"],
    );
    let pane = out.trim().to_owned();
    assert!(ok && pane.starts_with('%'), "split pane starts: {out}");
    pane_command(
        |args| world.tmux_args(args),
        &pane,
        Instant::now() + PANE_WAIT,
        |cmd| cmd == "sleep",
    );
    pane
}

fn add_seat(world: &World, seat: &Seat, slot: &str, agent: &str) -> String {
    let pane = split_exec_sleep(world, &seat.pane);
    world.stamp(&pane, slot, agent);
    let mut meta = fs::OpenOptions::new()
        .append(true)
        .open(seat.dir.join("meta"))
        .expect("open session meta");
    writeln!(
        meta,
        "seat.{slot}={agent}\nprofile.{slot}=cl\nagent_bin.{slot}=gemini\nlaunch_id.{slot}=tok-{agent}"
    )
    .expect("append seat metadata");
    pane
}

fn run_state(
    world: &World,
    pane: Option<&str>,
    dir: &Path,
    tail: &[&str],
) -> (Option<i32>, String, String) {
    let dir_s = path_str(dir);
    let mut argv = Vec::with_capacity(tail.len() + 2);
    argv.push(ae::cli::STATE);
    argv.push(dir_s.as_str());
    argv.extend_from_slice(tail);
    world.run(pane, &argv, &[])
}

fn run_state_link(
    world: &World,
    link_dir: &Path,
    caller_pane: &str,
    tail: &[&str],
) -> (Option<i32>, String, String) {
    let link = link_dir.join("state");
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), &link).expect("link state");
    let out = helper(&link)
        .env("HOME", &world.root)
        .env("AE_HOME", &world.root)
        .env("TMUX_TMPDIR", &world.root)
        .env_remove("AE_SENDER_OVERRIDE")
        .env("TMUX", format!("{},0,0", world.sock.display()))
        .env("TMUX_PANE", caller_pane)
        .args(tail)
        .output()
        .expect("cross-session link runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run_cli(world: &World, tail: &[&str]) -> (Option<i32>, String, String) {
    let config = world.root.join("config");
    if !config.exists() {
        fs::write(&config, "[workspace]\nquota = off\nauto_upgrade = off\n")
            .expect("write isolated config");
    }
    let out = ae()
        .env("HOME", &world.root)
        .env("AE_HOME", &world.root)
        .env("TMUX_TMPDIR", &world.root)
        .env("CONFIG_FILE", &config)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args(tail)
        .output()
        .expect("ae cli runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn state_row_line(
    (session, slot, agent): (&str, &str, &str),
    ts: Timestamp,
    state: &str,
    on: Option<&str>,
    summary: &str,
) -> String {
    let uuid = uuid_of(session);
    let launch = if slot == "main" {
        format!("tok-{session}")
    } else {
        format!("tok-{agent}")
    };
    let wait_on = on.map_or_else(String::new, |target| format!(r#","wait_on":"{target}""#));
    let line = format!(
        r#"{{"ts":"{ts}","actor":"{agent}","actor_slot":"{slot}","actor_session":"{session}","actor_session_id":"{uuid}","actor_launch_id":"{launch}","action":"state","ref":"{state}","summary":"{summary}"{wait_on}}}"#
    );
    assert!(Event::parse_line(&line).is_ok(), "valid row: {line}");
    line
}

fn write_journal(dir: &Path, lines: &[String]) {
    let mut body = lines.join("\n");
    if !body.is_empty() {
        body.push('\n');
    }
    fs::write(dir.join("events.jsonl"), body).expect("write journal");
}

fn journal_events(dir: &Path) -> Vec<Event> {
    ledger(dir)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| Event::parse_line(line).expect("journal line parses"))
        .collect()
}

fn not_a_socket(root: &Path) -> PathBuf {
    let path = root.join("not-a-socket");
    fs::write(&path, "").expect("write non-socket marker");
    path
}

fn read_entry(dir: &Path, name: &str, slots: &[&str], now: Timestamp) -> SessionEntry {
    let snapshot = RecordSnapshot::read(dir);
    let runtime = SessionRuntime {
        agents: slots
            .iter()
            .map(|slot| AgentRuntime {
                pane_id: None,
                slot: (*slot).to_owned(),
                alive: Some(true),
                alert: None,
                observed: HarnessState::Idle,
            })
            .collect(),
        ..SessionRuntime::new(Status::Running)
    };
    entry_from(&snapshot, name, &runtime, now, 1800)
}

fn start_watchdog(
    world: &World,
    session: &str,
    seat: &Seat,
    channel: &str,
) -> (OwnedChild, Stepper) {
    let config = world.root.join("config");
    fs::write(&config, "[workspace]\nquota = off\nauto_upgrade = off\n")
        .expect("write isolated config");
    let now = Timestamp::now().epoch();
    fs::write(seat.dir.join(".launch-attempt"), (now - 3_600).to_string())
        .expect("write launch attempt");
    for (key, val) in [("AE_SESSION", session), ("AE_HOME", &path_str(&world.root))] {
        assert!(world.tmux("set-environment -t", &[session, key, val]).0);
    }
    let (ok, out) = world.tmux(
        "new-window -d -P -F #{pane_id} -t",
        &[session, "exec sleep 120"],
    );
    let watcher = out.trim().to_owned();
    assert!(ok && watcher.starts_with('%'), "watcher pane: {out}");
    pane_command(
        |args| world.tmux_args(args),
        &watcher,
        Instant::now() + PANE_WAIT,
        |cmd| cmd == "sleep",
    );
    assert!(
        world
            .tmux("set-option -p -t", &[&watcher, "@ae_agent", "_watchdog"])
            .0
    );
    let mut runner = ae();
    runner
        .arg(ae::cli::WATCHDOG_RUN)
        .arg(&seat.dir)
        .args([
            "--interval",
            "1",
            "--step-channel",
            channel,
            "--idle-nudge-secs",
            "0",
            "--tg-supervise-secs",
            "0",
        ])
        .env("HOME", &world.root)
        .env("AE_HOME", &world.root)
        .env("CONFIG_FILE", &config)
        .env("TMUX_TMPDIR", &world.root)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &world.sock)
        .env("TMUX", format!("{},0,0", world.sock.display()))
        .env("TMUX_PANE", &watcher)
        .env_remove("AE_SENDER_OVERRIDE");
    let child = runner
        .stdout(Stdio::null())
        .stderr(
            fs::File::create(world.root.join(format!("{channel}.err")))
                .expect("watchdog stderr log"),
        )
        .spawn()
        .expect("start watchdog");
    let mut stepper = Stepper::new(&world.sock, channel);
    stepper.ready();
    (child, stepper)
}

fn pane_opt(world: &World, pane: &str, opt: &str) -> String {
    let (ok, out) = world.tmux("display-message -p -t", &[pane, &format!("#{{{opt}}}")]);
    assert!(ok, "read pane option {opt}");
    out.trim().to_owned()
}

fn session_opt(world: &World, session: &str, opt: &str) -> String {
    let (ok, out) = world.tmux("show-options -t", &[session, "-qv", opt]);
    assert!(ok, "read session option {opt}");
    out.trim().to_owned()
}

fn list_json(world: &World) -> Value {
    let (code, out, err) = run_cli(world, &["list", "--json"]);
    assert_eq!(code, Some(0), "ae list --json: {err}");
    json::parse(&out).expect("list json parses")
}

fn list_session<'a>(doc: &'a Value, name: &str) -> &'a Value {
    let Some(Value::Arr(sessions)) = doc.get("sessions") else {
        panic!("sessions array missing: {doc:?}");
    };
    sessions
        .iter()
        .find(|entry| entry.get_str("name") == Some(name))
        .unwrap_or_else(|| panic!("session {name} missing from list json"))
}

fn list_agent<'a>(session: &'a Value, name: &str) -> &'a Value {
    let Some(Value::Arr(agents)) = session.get("agents") else {
        panic!("agents array missing: {session:?}");
    };
    agents
        .iter()
        .find(|agent| agent.get_str("name") == Some(name))
        .unwrap_or_else(|| panic!("agent {name} missing from session json"))
}

fn assert_daemon_and_list(world: &World, pane: &str, label: &str, target: &str, escalated: bool) {
    let pane_state = pane_opt(world, pane, PANE_STATE_OPTION);
    let words = pane_state
        .split_once("#[default] ")
        .map_or(pane_state.as_str(), |(_, words)| words);
    if escalated {
        assert_eq!(words, "needs you (blocked)", "{label}");
    } else {
        // The border names the declared target, in words that `ae list` shows too.
        let (code, table, err) = run_cli(world, &["list"]);
        assert_eq!(code, Some(0), "ae list: {err}");
        assert!(
            words.starts_with(&format!("waiting on {target}")) && table.contains(words),
            "{label}: the border says {words:?}, ae list says: {table}"
        );
    }
    let expected_rank = if escalated {
        Mark::NeedsYou.rank()
    } else {
        Mark::WaitingAgent.rank()
    }
    .to_string();
    assert_eq!(
        session_opt(world, "app", ATTENTION_RANK_OPTION),
        expected_rank,
        "{label}: daemon rank"
    );
    let doc = list_json(world);
    let sess = list_session(&doc, "app");
    let agent = list_agent(sess, "lead");
    assert_eq!(
        sess.get("needs_attention"),
        Some(&Value::Bool(escalated)),
        "{label}: list needs_attention"
    );
    let expected_reason = if escalated {
        Value::str("blocked")
    } else {
        Value::Null
    };
    assert_eq!(
        sess.get("attention"),
        Some(&expected_reason),
        "{label}: att"
    );
    assert_eq!(agent.get("reason"), Some(&expected_reason), "{label}: rsn");
}

fn needs_orchestrator_section(output: &str) -> Option<String> {
    let mut lines = output.lines();
    let header = lines.find(|line| line.starts_with("  needs the orchestrator:"))?;
    let mut section = header
        .strip_prefix("  needs the orchestrator:")
        .unwrap_or_default()
        .to_owned();
    for line in lines {
        if !line.starts_with("    ") {
            break;
        }
        section.push('\n');
        section.push_str(line);
    }
    Some(section)
}

fn question_600() -> String {
    let mut text = String::from("QSTART-000");
    let mut n = 1usize;
    while text.len() + 14 < 600 {
        let _ = write!(text, " item{n:03}");
        n += 1;
    }
    let tail = " QEND600";
    let pad = 600 - text.len() - tail.len();
    assert!(pad >= 2, "padding fits space and marker");
    text.push(' ');
    text.push_str(&"x".repeat(pad - 1));
    text.push_str(tail);
    assert_eq!(text.chars().count(), 600, "exact 600-character question");
    text
}

// Test 1: a lead with a proved running orchestrator declares the wait: exit 0,
// one `state` row with `wait_on` `@orchestrator`; `--on ae/orchestrator` stays
// a usage error naming `@orchestrator`.
#[test]
fn t01_lead_with_running_orchestrator_declares_role_wait() {
    let world = World::new("nso-t01");
    let _orc = orch_session(&world, "orchestrator", "orch");
    let app = world.session("app", "lead", BASE_META);

    // Control (green at base): live holder accepts `--on @orchestrator`.
    let (code, _, err) = run_state(
        &world,
        Some(&app.pane),
        &app.dir,
        &["waiting-agent", "--on", "@orchestrator", REASON],
    );
    assert_eq!(code, Some(0), "declared role wait: {err}");
    assert!(err.trim().is_empty(), "no warning with live holder: {err}");

    let events = journal_events(&app.dir);
    assert_eq!(events.len(), 1, "one state row written");
    assert_eq!(events[0].action, "state");
    assert_eq!(events[0].actor, "lead");
    assert_eq!(events[0].declared_state(), Some("waiting-agent"));
    assert_eq!(events[0].wait_on.as_deref(), Some("@orchestrator"));
    assert_eq!(events[0].summary.as_deref(), Some(REASON));

    let before = fs::read(app.dir.join("events.jsonl")).expect("journal bytes");
    let (bad_code, _, bad_err) = run_state(
        &world,
        Some(&app.pane),
        &app.dir,
        &["waiting-agent", "--on", "ae/orchestrator", REASON],
    );
    assert_eq!(
        bad_code,
        Some(2),
        "--on ae/orchestrator is a usage error: {bad_err}"
    );
    assert!(
        bad_err.contains("@orchestrator"),
        "usage error names @orchestrator: {bad_err}"
    );
    assert_eq!(
        fs::read(app.dir.join("events.jsonl")).expect("journal bytes after bad target"),
        before,
        "bad target writes nothing"
    );
}

// Test 2: without a role holder, and with a stopped holder: exit 1, the refusal
// text, and a byte-identical journal.
#[test]
fn t02_absent_or_stopped_orchestrator_refuses_with_byte_identical_journal() {
    for (tag, plant_stopped) in [("nso-t02a", false), ("nso-t02b", true)] {
        let world = World::new(tag);
        let app = world.session("app", "lead", BASE_META);
        if plant_stopped {
            let _orc = orch_session(&world, "orchestrator", "orch");
            assert!(
                world.tmux("kill-session -t", &["orchestrator"]).0,
                "stop orchestrator session while keeping server live"
            );
        }
        let seed = state_row_line(
            ("app", "main", "lead"),
            Timestamp::from_epoch(Timestamp::now().epoch() - 60),
            "working",
            None,
            "existing work",
        );
        write_journal(&app.dir, &[seed]);
        let before = fs::read(app.dir.join("events.jsonl")).expect("journal before");

        let (code, _, err) = run_state(
            &world,
            Some(&app.pane),
            &app.dir,
            &["waiting-agent", "--on", "@orchestrator", REASON],
        );
        assert_eq!(code, Some(1), "{tag}: exit 1 required: {err}");
        assert!(
            err.contains(NO_ORCH_REFUSAL),
            "{tag}: expected refusal text, got: {err}"
        );
        assert_eq!(
            fs::read(app.dir.join("events.jsonl")).expect("journal after"),
            before,
            "{tag}: journal must stay byte-identical"
        );
    }
}

// Test 3: a damaged role claim or unreadable liveness: exit 0, one row, one
// warning line that names the cause.
#[test]
fn t03_damaged_role_claim_or_unreadable_liveness_records_with_one_warning() {
    {
        let world = World::new("nso-t03a");
        let app = world.session("app", "lead", BASE_META);
        let _bad = world.session(
            "broken",
            "orch",
            "mode=local\nmeta_agent=true\nmeta_agent=true\n",
        );
        let (code, _, err) = run_state(
            &world,
            Some(&app.pane),
            &app.dir,
            &["waiting-agent", "--on", "@orchestrator", REASON],
        );
        assert_eq!(code, Some(0), "damaged claim still records: {err}");
        let lines: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(lines.len(), 1, "one warning line for damage: {err:?}");
        let lower = lines[0].to_ascii_lowercase();
        assert!(
            lower.contains("damaged") || lower.contains("meta_agent"),
            "warning names damaged role claim: {err}"
        );
        let rows = journal_events(&app.dir);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].wait_on.as_deref(), Some("@orchestrator"));
    }

    {
        let world = World::new("nso-t03b");
        let app = world.session("app", "lead", BASE_META);
        let overlay = world.root.join("orchestrator.config");
        fs::write(&overlay, "").expect("write overlay");
        let missing_sock = world.root.join("missing-tmux-socket");
        let boss_dir = world.root.join("sessions/boss");
        fs::create_dir_all(&boss_dir).expect("boss dir");
        let boss_meta = format!(
            "{BASE_META}session=boss\nsession_id={}\ntmux_server_kind=socket\ntmux_server={}\n\
             seat.main=orch\nagent_bin.main=gemini\nlaunch_id.main=tok-boss\n\
             meta_agent=true\nlocal_config={}\n",
            uuid_of("boss"),
            missing_sock.display(),
            overlay.display()
        );
        fs::write(boss_dir.join("meta"), boss_meta).expect("write unreachable boss meta");

        let (code, _, err) = run_state(
            &world,
            Some(&app.pane),
            &app.dir,
            &["waiting-agent", "--on", "@orchestrator", REASON],
        );
        assert_eq!(code, Some(0), "unreadable liveness still records: {err}");
        let lines: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(lines.len(), 1, "one warning line for liveness: {err:?}");
        let lower = lines[0].to_ascii_lowercase();
        let names_cause = [
            "liveness",
            "unknown",
            "unreadable",
            "unreachable",
            "verify",
            "prove",
            "server",
            "socket",
            "tmux",
            "boss",
        ]
        .iter()
        .any(|word| lower.contains(word));
        assert!(names_cause, "warning names liveness cause: {err}");
        let rows = journal_events(&app.dir);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].wait_on.as_deref(), Some("@orchestrator"));
    }
}

// Test 4 (readings 1 and 2): exit 2 and no row for worker.1 (also without a
// holder, since caller admission precedes role census), spawned.1, worker.0
// outside lead-pair, orchestrator's own main, and another session's helper
// link. Exit 1 and no row for vacant, outside and unread callers. worker.0 in
// lead-pair is accepted (control).
#[test]
fn t04_caller_admission_enforces_lead_pair_role_session_and_identity() {
    let world = World::new("nso-t04");
    let orc = orch_session(&world, "orchestrator", "orch");
    let pair = world.session("pair", "lead", PAIR_META);
    let vert = world.session("vert", "vlead", BASE_META);
    let pair_colead = add_seat(&world, &pair, "worker.0", "colead");
    let pair_worker1 = add_seat(&world, &pair, "worker.1", "helper");
    let pair_spawned = add_seat(&world, &pair, "spawned.1", "worker");
    let vacant_pane = split_exec_sleep(&world, &pair.pane);
    let vert_colead = add_seat(&world, &vert, "worker.0", "vcolead");
    let args = ["waiting-agent", "--on", "@orchestrator", REASON];

    for (label, pane, dir) in [
        ("worker.1", pair_worker1.as_str(), pair.dir.as_path()),
        ("spawned.1", pair_spawned.as_str(), pair.dir.as_path()),
        (
            "worker.0 vertical",
            vert_colead.as_str(),
            vert.dir.as_path(),
        ),
    ] {
        let (code, _, err) = run_state(&world, Some(pane), dir, &args);
        assert_eq!(code, Some(2), "{label} refused with exit 2: {err}");
        assert!(
            err.to_ascii_lowercase().contains("owner"),
            "{label} tells caller to ask its owner: {err}"
        );
    }
    let (code, _, err) = run_state(&world, Some(&orc.pane), &orc.dir, &args);
    assert_eq!(code, Some(2), "orchestrator main exit 2: {err}");
    assert!(journal_events(&orc.dir).is_empty(), "orchestrator no row");

    let (code, _, err) = run_state_link(&world, &vert.dir, &pair.pane, &args);
    assert_eq!(code, Some(2), "cross-session link exit 2: {err}");
    assert!(journal_events(&vert.dir).is_empty(), "vert no row");

    // Controls (green at base via NoIdentity): vacant, outside, unread exit 1.
    let (code, _, err) = run_state(&world, Some(&vacant_pane), &pair.dir, &args);
    assert_eq!(code, Some(1), "vacant pane exit 1: {err}");
    let (code, _, err) = run_state(&world, None, &pair.dir, &args);
    assert_eq!(code, Some(1), "outside caller exit 1: {err}");
    let bad_tmux = format!("{},0,0", not_a_socket(&world.root).display());
    let dir_s = path_str(&pair.dir);
    let unread_argv = [
        ae::cli::STATE,
        dir_s.as_str(),
        "waiting-agent",
        "--on",
        "@orchestrator",
        REASON,
    ];
    let (code, _, err) = world.run(
        None,
        &unread_argv,
        &[("TMUX", bad_tmux.as_str()), ("TMUX_PANE", "%999")],
    );
    assert_eq!(code, Some(1), "unread caller exit 1: {err}");
    assert!(
        journal_events(&pair.dir).is_empty(),
        "no refusal wrote pair"
    );

    // Control (green at base): worker.0 in lead-pair is accepted.
    let (code, _, err) = run_state(&world, Some(&pair_colead), &pair.dir, &args);
    assert_eq!(code, Some(0), "worker.0 in lead-pair accepted: {err}");
    let rows = journal_events(&pair.dir);
    assert_eq!(rows.len(), 1, "one row for lead-pair worker.0");
    assert_eq!(rows[0].actor, "colead");
    assert_eq!(rows[0].wait_on.as_deref(), Some("@orchestrator"));

    // Reading 1: caller check runs before role census, so worker.1 gets exit 2
    // even with no orchestrator holder.
    assert!(world.tmux("kill-session -t", &["orchestrator"]).0);
    fs::remove_dir_all(&orc.dir).expect("remove orchestrator dir");
    let (code, _, err) = run_state(&world, Some(&pair_worker1), &pair.dir, &args);
    assert_eq!(code, Some(2), "worker.1 without holder still exit 2: {err}");
    assert_eq!(journal_events(&pair.dir).len(), 1, "no row added");
}

// Test 5: holder is named `boss`: declaration works; `ae list` shows no
// `(not found)`, with and without a holder.
#[test]
fn t05_holder_named_boss_accepts_and_list_never_prints_not_found() {
    let world = World::new("nso-t05");
    let boss = orch_session(&world, "boss", "chief");
    let app = world.session("app", "lead", BASE_META);

    let (code, _, err) = run_state(
        &world,
        Some(&app.pane),
        &app.dir,
        &["waiting-agent", "--on", "@orchestrator", REASON],
    );
    assert_eq!(code, Some(0), "boss holder accepts declaration: {err}");
    assert!(err.trim().is_empty(), "no warning with live boss: {err}");

    let (code, out, err) = run_cli(&world, &["list"]);
    assert_eq!(code, Some(0), "ae list with boss: {err}");
    assert!(out.contains("waiting on @orchestrator"), "list: {out}");
    assert!(
        !out.contains("(not found)"),
        "no not found with boss: {out}"
    );

    assert!(world.tmux("kill-session -t", &["boss"]).0, "stop boss");
    fs::remove_dir_all(&boss.dir).expect("remove boss dir");

    let (code, out, err) = run_cli(&world, &["list"]);
    assert_eq!(code, Some(0), "ae list without holder: {err}");
    assert!(out.contains("waiting on @orchestrator"), "list: {out}");
    assert!(
        !out.contains("(not found)"),
        "no not found without holder: {out}"
    );
}

// Test 6: namesake `orchestrator` without role and no other holder is refused
// as in 2. With `boss` as holder, its lead may declare, loses the exemption,
// and its worker waiting on that lead keeps it.
#[test]
fn t06_namesake_orchestrator_without_role_and_with_boss_holder() {
    {
        let world = World::new("nso-t06a");
        let namesake = world.session("orchestrator", "lead", BASE_META);
        let seed = state_row_line(
            ("orchestrator", "main", "lead"),
            Timestamp::from_epoch(Timestamp::now().epoch() - 60),
            "working",
            None,
            "namesake work",
        );
        write_journal(&namesake.dir, &[seed]);
        let before = fs::read(namesake.dir.join("events.jsonl")).expect("journal before");
        let (code, _, err) = run_state(
            &world,
            Some(&namesake.pane),
            &namesake.dir,
            &["waiting-agent", "--on", "@orchestrator", REASON],
        );
        assert_eq!(code, Some(1), "namesake without holder exits 1: {err}");
        assert!(err.contains(NO_ORCH_REFUSAL), "refusal text: {err}");
        assert_eq!(
            fs::read(namesake.dir.join("events.jsonl")).expect("journal after"),
            before
        );
    }

    {
        let world = World::new("nso-t06b");
        let _boss = orch_session(&world, "boss", "chief");
        let namesake = world.session("orchestrator", "lead", BASE_META);
        let _worker = add_seat(&world, &namesake, "spawned.0", "worker");
        let (code, _, err) = run_state(
            &world,
            Some(&namesake.pane),
            &namesake.dir,
            &["waiting-agent", "--on", "@orchestrator", REASON],
        );
        assert_eq!(code, Some(0), "namesake with boss declares: {err}");
        assert!(err.trim().is_empty(), "no warning: {err}");

        let now = Timestamp::parse("2026-12-19T12:00:00Z").expect("fixed clock");
        let aged = Timestamp::from_epoch(now.epoch() - 1_200);
        write_journal(
            &namesake.dir,
            &[
                state_row_line(
                    ("orchestrator", "main", "lead"),
                    aged,
                    "waiting-agent",
                    Some("@orchestrator"),
                    REASON,
                ),
                state_row_line(
                    ("orchestrator", "spawned.0", "worker"),
                    aged,
                    "waiting-agent",
                    Some("lead"),
                    REASON,
                ),
            ],
        );
        let entry = read_entry(&namesake.dir, "orchestrator", &["main", "spawned.0"], now);
        let lead = entry
            .agents
            .iter()
            .find(|a| a.name == "lead")
            .expect("lead");
        let worker = entry
            .agents
            .iter()
            .find(|a| a.name == "worker")
            .expect("worker");
        assert_eq!(
            lead.reason,
            Some(Reason::Blocked),
            "namesake lead escalates"
        );
        assert!(lead.ceiling, "namesake lead past ceiling");
        assert_eq!(worker.reason, None, "worker on namesake lead stays exempt");
        assert!(!worker.ceiling, "worker not past ceiling");
    }
}

// Test 7: ceiling: at 1199 s `waiting-agent`, at 1200 s `blocked` with
// attention; daemon and `ae list` agree on the same journal; `@web` and `@boss`
// stay exempt.
#[test]
fn t07_ceiling_1199_vs_1200_daemon_list_agreement_and_exemptions() {
    let world = World::new("nso-t07");
    let _boss = orch_session(&world, "boss", "chief");
    let app = world.session("app", "lead", BASE_META);

    let clock = Timestamp::parse("2026-12-19T12:00:00Z").expect("fixed clock");
    for (label, age, target, escalated) in [
        (
            "1199s-orch (control: green at base)",
            1_199,
            "@orchestrator",
            false,
        ),
        ("1200s-orch", 1_200, "@orchestrator", true),
        ("1200s-web (control: green at base)", 1_200, "@web", false),
        ("1200s-boss (control: green at base)", 1_200, "@boss", false),
    ] {
        let row = state_row_line(
            ("app", "main", "lead"),
            Timestamp::from_epoch(clock.epoch() - age),
            "waiting-agent",
            Some(target),
            REASON,
        );
        write_journal(&app.dir, &[row]);
        let entry = read_entry(&app.dir, "app", &["main"], clock);
        let lead = &entry.agents[0];
        assert_eq!(lead.state.as_deref(), Some("waiting-agent"));
        assert_eq!(lead.ceiling, escalated, "{label}: ceiling");
        assert_eq!(
            lead.reason,
            escalated.then_some(Reason::Blocked),
            "{label}: reason"
        );
        assert_eq!(
            entry.attention,
            escalated.then_some(Reason::Blocked),
            "{label}: attention"
        );
        assert_eq!(entry.needs_attention(), escalated, "{label}");
    }

    let live = Timestamp::now().epoch();
    let fresh = state_row_line(
        ("app", "main", "lead"),
        Timestamp::from_epoch(live - 1_000),
        "waiting-agent",
        Some("@orchestrator"),
        REASON,
    );
    write_journal(&app.dir, &[fresh]);
    let (_daemon, mut stepper) = start_watchdog(&world, "app", &app, "nso-t07");

    for (label, age, target, escalated) in [
        (
            "fresh-orch (control: green at base)",
            1_000,
            "@orchestrator",
            false,
        ),
        ("aged-orch", 1_300, "@orchestrator", true),
        ("aged-boss (control: green at base)", 1_300, "@boss", false),
        ("aged-web (control: green at base)", 1_300, "@web", false),
    ] {
        let row = state_row_line(
            ("app", "main", "lead"),
            Timestamp::from_epoch(live - age),
            "waiting-agent",
            Some(target),
            REASON,
        );
        write_journal(&app.dir, &[row]);
        stepper.step();
        assert_daemon_and_list(&world, &app.pane, label, target, escalated);
    }
}

// Test 8: a worker that waits on the lead that waits on `@orchestrator` does
// not escalate at that age.
#[test]
fn t08_worker_waiting_on_lead_waiting_on_orchestrator_does_not_escalate() {
    let world = World::new("nso-t08");
    let _boss = orch_session(&world, "boss", "chief");
    let app = world.session("app", "lead", BASE_META);
    let worker_pane = add_seat(&world, &app, "spawned.0", "worker");

    let live = Timestamp::now();
    let aged = Timestamp::from_epoch(live.epoch() - 1_300);
    write_journal(
        &app.dir,
        &[
            state_row_line(
                ("app", "main", "lead"),
                aged,
                "waiting-agent",
                Some("@orchestrator"),
                REASON,
            ),
            state_row_line(
                ("app", "spawned.0", "worker"),
                aged,
                "waiting-agent",
                Some("lead"),
                REASON,
            ),
        ],
    );

    let entry = read_entry(&app.dir, "app", &["main", "spawned.0"], live);
    let lead = entry
        .agents
        .iter()
        .find(|a| a.name == "lead")
        .expect("lead");
    let worker = entry
        .agents
        .iter()
        .find(|a| a.name == "worker")
        .expect("worker");
    // Lead escalation is RED at base; worker exemption is a control at base
    // that guards reading 5 (chain stays External) after slice A.
    assert_eq!(lead.reason, Some(Reason::Blocked), "lead escalates");
    assert!(lead.ceiling, "lead past ceiling");
    assert_eq!(worker.reason, None, "worker stays exempt (control)");
    assert!(!worker.ceiling, "worker not past ceiling (control)");

    let (_daemon, _stepper) = start_watchdog(&world, "app", &app, "nso-t08");
    let lead_state = pane_opt(&world, &app.pane, PANE_STATE_OPTION);
    let worker_state = pane_opt(&world, &worker_pane, PANE_STATE_OPTION);
    assert!(
        lead_state.ends_with("needs you (blocked)"),
        "daemon lead: {lead_state}"
    );
    assert!(
        worker_state.ends_with("waiting on lead"),
        "daemon worker: {worker_state}"
    );

    let doc = list_json(&world);
    let sess = list_session(&doc, "app");
    assert_eq!(
        list_agent(sess, "lead").get("reason"),
        Some(&Value::str("blocked"))
    );
    assert_eq!(list_agent(sess, "worker").get("reason"), Some(&Value::Null));
}

// Test 9: `ae brief` and `ae brief --full` print a 600-character question
// whole, a superseded role wait gives no section, and the card's NEEDS YOU
// count stays 0 while the wait is fresh.
#[test]
fn t09_brief_and_brief_full_show_600_char_question_and_hide_superseded() {
    let world = World::new("nso-t09");
    let _boss = orch_session(&world, "boss", "chief");
    let app = world.session("app", "lead", BASE_META);

    let question = question_600();
    let now = Timestamp::now();
    let wait_row = state_row_line(
        ("app", "main", "lead"),
        Timestamp::from_epoch(now.epoch() - 200),
        "waiting-agent",
        Some("@orchestrator"),
        &question,
    );
    write_journal(&app.dir, std::slice::from_ref(&wait_row));

    // Control (green at base): fresh wait is not a human Need.
    let entry = read_entry(&app.dir, "app", &["main"], now);
    let card = card_for(&entry, &app.dir, Some(&world.root), false, now, None);
    assert_eq!(card.human_needs().count(), 0, "fresh wait is not NEEDS YOU");

    for (label, argv) in [
        ("brief", &["brief", "app"][..]),
        ("brief --full", &["brief", "app", "--full"][..]),
    ] {
        let (code, out, err) = run_cli(&world, argv);
        assert_eq!(code, Some(0), "{label}: {err}");
        assert!(
            out.contains("  needs you: none recorded"),
            "{label} needs you stays empty:\n{out}"
        );
        let section = needs_orchestrator_section(&out)
            .unwrap_or_else(|| panic!("{label} missing needs the orchestrator section:\n{out}"));
        assert!(section.contains("lead"), "{label} names seat:\n{section}");
        assert!(section.contains("3m"), "{label} shows age:\n{section}");
        let folded = section.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            folded.contains(&question),
            "{label} prints 600-char question whole:\n{section}"
        );
    }

    // Reading 6 (control at base; guards current-only read after slice A):
    // superseded role wait omits the section even though state::latest still
    // sees the old waiting-agent row.
    let supersede = format!(
        r#"{{"ts":"{}","actor":"console:local","action":"ask","target":"lead","target_slot":"main","target_session":"app","target_session_id":"{}","ref":"ae-sup1","summary":"ruling"}}"#,
        Timestamp::from_epoch(now.epoch() - 60),
        uuid_of("app"),
    );
    assert!(Event::parse_line(&supersede).is_ok(), "valid supersede row");
    write_journal(&app.dir, &[wait_row, supersede]);

    for (label, argv) in [
        ("superseded brief", &["brief", "app"][..]),
        ("superseded brief --full", &["brief", "app", "--full"][..]),
    ] {
        let (code, out, err) = run_cli(&world, argv);
        assert_eq!(code, Some(0), "{label}: {err}");
        assert!(
            !out.contains("needs the orchestrator:"),
            "{label} must omit section:\n{out}"
        );
    }
}
