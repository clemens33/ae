//! A stop in a turn, through the real command and a private tmux. Only the tool, its
//! store and the earlier declarations are fixtures. The stop writes its own evidence.

#[path = "restartback157_turns.rs"]
mod restartback157;

use super::{Rig, edit, native, public, recorded, skip, start, stop};
use crate::board::{plant_transcript, user};
use crate::relay_chat_spec::events;
use crate::support::{PANE_WAIT, observe};
use ae::time::Timestamp;
use std::time::{Duration, Instant};

const SESSION: &str = "toy";
const BUSY: &str = include_str!("../fixtures/claude-composer/claude-queued-busy-2.1.330.esc");
const TURN: &str = include_str!("../fixtures/harness-state/claude-busy-167x40.txt");
const SHELL: &str =
    include_str!("../fixtures/harness-state/shellmark/shell1-fullscreen-2.1.357-80x24.esc");
const QUESTION: &str = include_str!("../fixtures/dialoganswer-false-stuck/permission.txt");

fn launch(tag: &str, others: &[&str]) -> Rig {
    let rig = Rig::new(tag, &["claude"], None);
    rig.without_chat();
    native(&rig, "claude");
    for name in others {
        edit(&rig, "[roster]", &format!("[roster]\n{name} = claude"));
    }
    if !others.is_empty() {
        let workers = format!("main = lead\nworkers = {}", others.join(", "));
        edit(&rig, "main = lead", &workers);
    }
    start(&rig, SESSION);
    rig
}

pub(super) fn command(rig: &Rig, args: &[&str]) -> String {
    let (code, out, err) = public(rig, args);
    assert_eq!(code, Some(0), "{args:?} {out} {err}");
    format!("{out}\n{err}")
}

/// `ae next` names nobody. Whether ae can read the fake's screen by then is not the subject here.
fn names_nobody(err: &str) -> bool {
    [
        "no running session needs attention",
        "No confirmed requests.",
    ]
    .iter()
    .any(|answer| err.contains(answer))
}

// The fake has the tool's name and shows a measured frame until tmux ends it.
fn draw(rig: &Rig, who: &str, frame: &str, witness: &str) {
    let panes = rig.panes(SESSION);
    let (pane, ..) = panes
        .iter()
        .find(|(_, _, name)| name == who)
        .expect("a seat");
    let file = rig.scratch.join(format!("frame-{who}"));
    std::fs::write(&file, frame).expect("screen");
    let bin = rig.bin.join("claude");
    for args in [
        &["resize-window", "-t", pane, "-x", "480", "-y", "120"][..],
        &[
            "respawn-pane",
            "-k",
            "-t",
            pane,
            bin.to_str().expect("tool"),
            "-e",
            "$|=1; print while <>; sleep 600",
            file.to_str().expect("frame"),
        ],
    ] {
        let (ok, output) = rig.tmux(args);
        assert!(ok, "{output}");
    }
    observe(
        |args| rig.tmux(args),
        &["capture-pane", "-p", "-t", pane],
        Instant::now() + PANE_WAIT,
        |text| text.contains(witness),
    );
}

fn declare(rig: &Rig, seat: &str, state: &str) {
    let ts = Timestamp::now();
    ae::store::open(&rig.dir(SESSION))
        .append_event(&ae::state::event_line(
            ts,
            seat,
            "state",
            state,
            "checking the build",
        ))
        .expect("declaration");
}

fn transcript(rig: &Rig, rows: &[String]) -> String {
    let id = recorded(rig, SESSION, "harness_session.main=");
    let project = std::fs::canonicalize(&rig.project).expect("physical project");
    let key = ae::carry::project_key(&project);
    plant_transcript(&rig.scratch.join(".claude"), &key, &id, rows);
    id
}

fn check_cut(rig: &Rig, open: bool) {
    for args in [&["next"][..], &["brief", SESSION], &["list"]] {
        if args == ["next"] && !open {
            let (code, out, err) = public(rig, args);
            assert_eq!(code, Some(1), "{out} {err}");
            assert!(names_nobody(&err), "{err}");
            continue;
        }
        let text = command(rig, args);
        let said = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(said.contains("was cut in a turn"), open, "{args:?} {text}");
        if open {
            assert!(said.contains("lead"), "{text}");
            let advice = said.split_once("check what").expect("check first").1;
            assert!(advice.contains("then ask"), "{text}");
        }
    }
}

fn resume_cut(rig: &Rig) {
    let lines = start(rig, SESSION).join("\n");
    assert!(!lines.contains("lead: no earlier use on record"), "{lines}");
    let count = lines.matches("lead was cut in a turn").count();
    assert_eq!(count, 1, "{lines}");
}

fn next_second() {
    let at = Timestamp::now();
    crate::support::evidence("the next second", || {
        let now = Timestamp::now();
        (now.epoch() > at.epoch())
            .then_some(())
            .ok_or_else(|| now.to_string())
    });
}

#[test]
fn the_cut_survives_another_stop_and_ends_on_a_turn_typed_in_the_pane() {
    if skip() {
        return;
    }
    let rig = launch("swturn", &[]);
    let before = user("2026-01-01T10:00:00Z", "check the build");
    let id = transcript(&rig, std::slice::from_ref(&before));
    declare(&rig, "lead", "working");
    assert!(command(&rig, &["list"]).contains("working"));
    draw(&rig, "lead", BUSY, "esc to interrupt");
    next_second();
    let stopped = command(&rig, &["stop", SESSION]);
    assert!(
        stopped.contains("toy: stopped while lead was working"),
        "{stopped}"
    );
    assert!(
        stopped.contains("turn was cut") && stopped.contains("command it ran ended with it"),
        "{stopped}"
    );
    let rows = events(&rig.dir(SESSION));
    let mut cut = rows.iter().filter(|e| e.action == "turn-cut");
    assert_eq!(cut.next().and_then(|e| e.target.as_deref()), Some("lead"));
    assert!(cut.next().is_none(), "one mark per turn");
    resume_cut(&rig);
    assert_eq!(recorded(&rig, SESSION, "harness_session.main="), id);
    let listed = command(&rig, &["list"]);
    assert!(!listed.contains("working"), "{listed}");
    check_cut(&rig, true);
    assert!(!command(&rig, &["stop", SESSION]).contains("stopped while"));
    resume_cut(&rig);
    check_cut(&rig, true);

    // Direct pane input leaves no helper event. Wait for a later timestamp, not a daemon tick.
    next_second();
    let after = user(&Timestamp::now().to_string(), "check the build output");
    assert_eq!(transcript(&rig, &[before, after]), id);
    check_cut(&rig, false);
}

// The same bound stop the orchestrator calls. The quiet seat declares nothing.
#[test]
fn the_bound_stop_and_end_each_name_the_interrupted_seat_once() {
    if skip() {
        return;
    }
    for bound in [true, false] {
        let rig = launch(if bound { "swbound" } else { "swend" }, &["bob"]);
        draw(&rig, "bob", TURN, "Enchanting");
        let text = if bound {
            let uuid = recorded(&rig, SESSION, "session_id=");
            command(&rig, &["stop", SESSION, "--expect-uuid", &uuid])
        } else {
            command(&rig, &["end", SESSION, "-f", "--keep-history"])
        };
        let count = text.matches("stopped while bob was working").count();
        assert_eq!(count, 1, "{text}");
        assert!(!text.contains("lead was working"), "{text}");
        if bound {
            let report = start(&rig, SESSION).join("\n");
            assert!(report.contains("bob was cut in a turn"), "{report}");
            assert!(command(&rig, &["next"]).contains("bob"), "{report}");
        }
    }
}

#[test]
fn a_permission_question_an_unreadable_frame_and_a_shell_are_not_turns() {
    if skip() {
        return;
    }
    let rig = launch("swother", &["bob", "amy"]);
    draw(&rig, "lead", QUESTION, "esc to cancel");
    draw(&rig, "bob", SHELL, "1 shell");
    draw(&rig, "amy", "no agent screen\n", "no agent screen");
    let text = command(&rig, &["stop", SESSION]);
    assert!(text.contains("background shell of bob"), "{text}");
    assert!(!text.contains("was working"), "{text}");
    assert!(
        !events(&rig.dir(SESSION))
            .iter()
            .any(|e| e.action == "turn-cut")
    );
}

#[test]
fn a_crash_has_no_proven_stop_and_the_next_declaration_ends_a_real_cut() {
    if skip() {
        return;
    }
    let rig = launch("swcrash", &[]);
    draw(&rig, "lead", BUSY, "esc to interrupt");
    stop(&rig, SESSION); // private tmux loss, no ae stop
    start(&rig, SESSION);
    check_cut(&rig, false);
    draw(&rig, "lead", BUSY, "esc to interrupt");
    command(&rig, &["stop", SESSION]);
    resume_cut(&rig);
    check_cut(&rig, true);
    declare(&rig, "lead", "done");
    check_cut(&rig, false);
}

#[test]
fn a_busy_reading_hides_the_warning_even_without_a_transcript() {
    if skip() {
        return;
    }
    let rig = launch("swbusy", &[]);
    draw(&rig, "lead", BUSY, "esc to interrupt");
    command(&rig, &["stop", SESSION]);
    resume_cut(&rig);
    check_cut(&rig, true);
    draw(&rig, "lead", TURN, "Enchanting");
    check_cut(&rig, false);
}

#[test]
fn a_lost_store_does_not_prove_there_was_never_a_turn_in_the_pane() {
    if skip() {
        return;
    }
    let rig = launch("swfirst", &["bob", "amy"]);
    let id = recorded(&rig, SESSION, "harness_session.worker.1=");
    let project = std::fs::canonicalize(&rig.project).expect("physical project");
    let key = ae::carry::project_key(&project);
    let lines = [user(&Timestamp::now().to_string(), "typed in the pane")];
    let path = plant_transcript(&rig.scratch.join(".claude"), &key, &id, &lines);
    let lost = recorded(&rig, SESSION, "harness_session.main=");
    declare(&rig, "lead", "done");
    command(&rig, &["stop", SESSION]);
    std::fs::remove_file(path).expect("the pane-only turn disappears with the store");
    let report = start(&rig, SESSION).join("\n");
    assert!(!report.contains("first conversation"), "{report}");
    for name in ["bob", "amy"] {
        let fact = format!(
            "{name}: no earlier use on record; it starts a new conversation (a turn typed only in its pane is not recorded)"
        );
        assert!(report.contains(&fact), "{report}");
        let warning = |line: &str| line.contains(name) && line.contains("not resumed");
        assert!(!report.lines().any(warning), "{report}");
    }
    assert!(
        report.contains(&format!("{} was not resumed", &lost[..8])),
        "{report}"
    );
    assert!(
        command(&rig, &["list"])
            .lines()
            .any(|row| row.split_whitespace().next() == Some("lead") && row.contains("finished"))
    );
}

#[test]
fn the_stop_still_names_the_turn_when_the_journal_cannot_append() {
    if skip() {
        return;
    }
    let rig = launch("swlog", &[]);
    draw(&rig, "lead", TURN, "Enchanting");
    let file = rig.dir(SESSION).join(ae::store::EVENTS);
    std::fs::rename(&file, file.with_extension("before")).expect("save the private journal");
    std::fs::create_dir(&file).expect("a directory refuses appends even as root");
    assert!(std::fs::OpenOptions::new().append(true).open(file).is_err());
    let text = command(&rig, &["stop", SESSION]);
    assert!(text.contains("stopped while lead was working"), "{text}");
    assert!(!rig.tmux(&["has-session", "-t", SESSION]).0);
}

#[test]
fn a_busy_journal_cannot_charge_the_stop_a_wait_for_each_seat() {
    if skip() {
        return;
    }
    let rig = launch("swlock", &["bob"]);
    for who in ["lead", "bob"] {
        draw(&rig, who, TURN, "Enchanting");
    }
    let path = ae::store::lock_path(&rig.dir(SESSION).join(ae::store::EVENTS));
    let held = std::fs::File::create(path).expect("events lock");
    held.lock().expect("hold the real journal lock");
    let before = Instant::now();
    let (rc, out, err) = public(&rig, &["stop", SESSION]);
    let elapsed = before.elapsed();
    drop(held);
    assert_eq!(rc, Some(0), "{out} {err}");
    // The stop request and result already wait once each (lifecycle.rs:1172,1182).
    // Allow time for tmux, but less than one more journal wait for the cut turns.
    let budget = 2 * ae::store::LOCK_WAIT + Duration::from_secs(3);
    assert!(elapsed < budget, "{elapsed:?} {out} {err}");
    let warnings = err.matches("the cut turns were not recorded").count();
    assert_eq!(warnings, 1, "{err}");
    for who in ["lead", "bob"] {
        let phrase = format!("stopped while {who} was working");
        assert!(out.contains(&phrase), "{out}");
    }
}

#[test]
fn only_the_watchdog_of_this_session_can_report_a_cut() {
    if skip() {
        return;
    }
    let rig = launch("swauthor", &["bob", "amy", "eve"]);
    command(&rig, &["stop", SESSION]);
    let uuid = recorded(&rig, SESSION, "session_id=");
    let other = "11111111-2222-4333-8444-555555555555";
    for (agent, slot, session_id, actor) in [
        ("lead", "main", uuid.as_str(), "human"),
        ("bob", "worker.0", other, "watchdog"),
        ("amy", "worker.1", uuid.as_str(), "watchdog"),
        ("eve", "", uuid.as_str(), "watchdog"),
    ] {
        let seat = ae::effort_journal::DiscardSeat {
            session: SESSION,
            session_id,
            slot,
            agent,
        };
        let now = Timestamp::now();
        let tomorrow = Timestamp::from_epoch(now.epoch() + 86_400);
        let at = if agent == "amy" { tomorrow } else { now };
        let line = ae::effort_journal::line(at, &seat, "turn-cut", "", ae::conversation::CUT_WORDS);
        let row = line.replace("watchdog", actor);
        let event = ae::events::Event::parse_line(&row).expect("a cut row");
        assert_eq!(event.actor, actor);
        ae::store::open(&rig.dir(SESSION))
            .append_event(&format!("{row}\n"))
            .expect("seed");
    }
    let lines = start(&rig, SESSION).join("\n");
    assert!(!lines.contains("was cut in a turn"), "{lines}");
    for who in ["lead", "bob", "eve"] {
        let note = format!("{who}: no earlier use on record");
        assert!(lines.contains(&note), "{lines}");
    }
    check_cut(&rig, false);
}

#[test]
fn a_real_cut_follows_the_session_through_a_stopped_rename() {
    if skip() {
        return;
    }
    let rig = launch("swrename", &[]);
    draw(&rig, "lead", TURN, "Enchanting");
    command(&rig, &["stop", SESSION]);
    command(&rig, &["rename", SESSION, "renamed"]);
    let lines = start(&rig, "renamed").join("\n");
    assert!(lines.contains("lead was cut in a turn"), "{lines}");
    assert!(!lines.contains("lead: no earlier use on record"), "{lines}");
    let advice = command(&rig, &["next"]);
    assert!(advice.contains("was cut in a turn"), "{advice}");
}

pub(super) fn verdicts(rig: &Rig, dir: &std::path::Path, more: u64) -> crate::cli::OwnedChild {
    let daemon = crate::cli::ae()
        .arg(ae::cli::WATCHDOG_RUN)
        .arg(dir)
        .args(["--interval", "60", "--step-channel", "live"])
        .args(["--idle-nudge-secs", "0", "--tg-supervise-secs", "0"])
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.home)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env("CONFIG_FILE", &rig.config)
        .spawn()
        .expect("one watchdog observation");
    let mut steps = crate::watchdog_step::Stepper::new(&rig.sock, "live");
    steps.ready();
    steps.steps(more);
    daemon
}

fn observe_repair(rig: &Rig) {
    let dir = rig.dir(SESSION);
    std::fs::write(dir.join(ae::store::LAUNCH_ATTEMPT), "1").expect("past startup grace");
    let daemon = verdicts(rig, &dir, 0);
    let fixed = events(&dir)
        .into_iter()
        .filter(|e| e.action == "dead-cleared" && e.target.as_deref() == Some("bob"));
    assert_eq!(fixed.count(), 1);
    drop(daemon);
}

// The same slot, launch UUID and conversation span the repair and the cut.
#[test]
fn the_repaired_worker_can_lose_a_turn_without_resurrecting_its_death() {
    if skip() {
        return;
    }
    let rig = Rig::new("swjoint", &["claude"], None);
    rig.without_chat();
    let script = native(&rig, "claude");
    let worker = rig.scratch.join("worker-claude");
    std::fs::write(&worker, "die qq{bad flag\\n};").expect("broken worker");
    let tool = rig.bin.join("claude");
    let profile = format!("spare = \"{} {}\"\n", tool.display(), worker.display());
    edit(&rig, "[roster]", &format!("{profile}[roster]\nbob = spare"));
    edit(&rig, "main = lead", "main = lead\nworkers = bob");
    edit(&rig, "watchdog = false", "watchdog = true");
    let boot = rig
        .launch_command_no_autostart(&["--local", SESSION])
        .output()
        .expect("launch");
    let err = String::from_utf8_lossy(&boot.stderr);
    assert!(boot.status.success(), "{err}");
    assert!(
        err.contains("seat bob (worker.0) ended at its start"),
        "{err}"
    );
    let row = |key: &str| recorded(&rig, SESSION, key);
    let launch = row("launch_id.worker.0=");
    assert!(!launch.is_empty());
    let check = |dead: bool| {
        let list = command(&rig, &["list"]);
        assert_eq!(list.contains("attn:dead"), dead, "{list}");
        let brief = command(&rig, &["brief", SESSION]);
        let said = brief.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(said.contains("bob dead"), dead, "{brief}");
        assert_eq!(row("launch_id.worker.0="), launch);
    };
    check(true);
    std::fs::copy(script, worker).expect("repair the fake");
    command(&rig, &["@toy", "relaunch", "bob"]);
    let id = row("harness_session.worker.0=");
    assert!(!id.is_empty());
    check(true);
    observe_repair(&rig);
    check(false);

    let project = std::fs::canonicalize(&rig.project).expect("physical project");
    let key = ae::carry::project_key(&project);
    let write = |lines: &[String]| plant_transcript(&rig.scratch.join(".claude"), &key, &id, lines);
    let first = user(&Timestamp::now().to_string(), "verify the tree");
    write(std::slice::from_ref(&first));
    declare(&rig, "bob", "working");
    draw(&rig, "bob", TURN, "Enchanting");
    assert!(command(&rig, &["list"]).contains("working"));
    next_second();
    let stopped = command(&rig, &["stop", SESSION]);
    assert!(stopped.contains("bob was working"), "{stopped}");
    let resume = rig
        .launch_command_no_autostart(&["--local", SESSION])
        .output()
        .expect("resume");
    let report = String::from_utf8_lossy(&resume.stdout);
    assert!(resume.status.success(), "{report}");
    assert!(report.contains("bob was cut in a turn"), "{report}");
    assert_eq!(row("harness_session.worker.0="), id);
    check(false);
    let advice = |expected: bool| {
        let list = command(&rig, &["list"]);
        assert!(!list.contains("working"), "{list}");
        assert_eq!(list.contains("was cut in a turn"), expected, "{list}");
        for args in [&["next"][..], &["brief", SESSION]] {
            let (rc, out, err) = public(&rig, args);
            if !expected && args == ["next"] {
                assert_eq!(rc, Some(1), "{out} {err}");
                assert!(names_nobody(&err), "{err}");
                continue;
            }
            assert_eq!(rc, Some(0), "{out} {err}");
            let words = out.split_whitespace().collect::<Vec<_>>().join(" ");
            assert_eq!(words.contains("was cut in a turn"), expected, "{out}");
            if expected {
                let (_, after) = words.split_once("check what").expect("check first");
                assert!(after.contains("then ask"), "{out}");
            }
        }
    };
    advice(true);
    next_second();
    write(&[
        first,
        user(&Timestamp::now().to_string(), "check the result first"),
    ]);
    advice(false);
    check(false);
}
