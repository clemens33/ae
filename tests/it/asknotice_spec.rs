use super::unreach::{append, line};
use super::{
    CLAUDE_IDLE, Rig, UUID, heldprompt_install_wrapper, heldprompt_rig, heldprompt_seed,
    heldprompt_step as step, text, write,
};
use ae::time::Timestamp;
use std::fs;
use std::time::UNIX_EPOCH;

// The dialog from q-one-wide, without the preceding conversation.
const ASK: &str = "────────────────────────────────────────────────────────────────────────────────
  Ask · Color\n\n  Which color do you prefer?
  ❯ 1. Red\n       A warm color
    2. Blue\n       A cool color
    3. Type something else\n
  ↑/↓ to navigate · enter to select · esc to cancel\n";
const QUESTION: &str = "Claude asks a question — press: your choice in its pane";
const PERMISSION: &str = "Claude asks for permission — press: your choice in its pane";
pub(super) const SESSION: &str = "0199c0de-3122-4890-abcd-ef0123456789";
pub(super) fn seat(tag: &str) -> Rig {
    let rig = heldprompt_rig(tag);
    let cfg = rig.root.join("config");
    write(&cfg, format!("{}[features]\nhookstate = on\n", text(&cfg)));
    rig.replace_meta("launch_id.main", UUID);
    rig.replace_meta("harness_session.main", SESSION);
    rig.repaint(ASK);
    rig
}
pub(super) fn record(rig: &Rig, n: u32, phase: &str, class: &str, age: i64, session: &str) {
    let pid = text(rig.root.join("ready"));
    let at = i64::try_from(UNIX_EPOCH.elapsed().expect("clock").as_millis()).expect("ms") - age;
    let dir = rig.dir.join(format!("hookstate/main.{UUID}"));
    fs::create_dir_all(&dir).expect("record directory");
    let json = format!(
        r#"{{"v":1,"n":{n},"pid":{pid},"session":"{session}","prompt":"{UUID}","phase":"{phase}","class":"{class}","at":{at}}}"#
    );
    write(dir.join("tmp"), json);
    fs::rename(dir.join("tmp"), dir.join("state")).expect("publish");
}
fn summary(rig: &Rig, action: &str) -> String {
    let event = rig.events().into_iter().find(|e| e.action == action);
    event.expect("event").summary.expect("summary")
}
fn rows(rig: &Rig, names: usize, cleared: usize) {
    let journal = text(rig.dir.join("events.jsonl"));
    let log = text(rig.root.join("notifications"));
    for word in ["Color", "color", "Red", "Blue"] {
        assert!(!journal.contains(word) && !log.contains(word), "{word}");
    }
    assert_eq!(rig.count("human-prompt"), names, "{journal}");
    assert_eq!(rig.count("human-prompt-cleared"), cleared, "{journal}");
}
#[test]
fn asknotice165_a_question_or_permission_names_only_the_kind_once() {
    for (class, words) in [("question", QUESTION), ("permission", PERMISSION)] {
        let mut rig = seat(class);
        record(&rig, 2, "asks", class, 5000, SESSION);
        rig.start_stepped();
        rows(&rig, 0, 0);
        step(&rig);
        rows(&rig, 1, 0);
        rig.wait_five_cycles();
        rows(&rig, 1, 0);
        assert_eq!(rig.count("dialog-stuck"), 0);
        assert_eq!(summary(&rig, "human-prompt"), words);
        let log = text(rig.root.join("notifications"));
        assert!(log.contains(&format!("waiting for you: {words}")), "{log}");
        assert_eq!(log.matches("waiting for you:").count(), 1, "{log}");
    }
}
#[test]
fn asknotice165_a_long_question_gets_one_line_even_across_a_restart() {
    let mut rig = seat("askold");
    heldprompt_seed(&rig, 301, "human-prompt", QUESTION);
    record(&rig, 2, "asks", "question", 5000, SESSION);
    rig.start_stepped();
    step(&rig);
    let line = format!("lead is waiting for you: {QUESTION}");
    assert_eq!(summary(&rig, "chat"), line);
    record(&rig, 3, "asks", "question", 605_000, SESSION);
    let ps = rig.root.join("bin/ps");
    crate::deadtool::script(&ps, "echo missed >> \"$HOME/missed\"; exit 1\n");
    step(&rig);
    step(&rig);
    fs::remove_file(ps).expect("restore ps");
    assert!(text(rig.root.join("missed")).lines().count() >= 2);
    rig.wait_five_cycles();
    rows(&rig, 1, 0);
    assert_eq!(rig.count("dialog-stuck"), 0);
    rig.stop();
    rig.start_stepped();
    step(&rig);
    rows(&rig, 1, 0);
    assert_eq!(rig.count("dialog-stuck"), 0);
    assert_eq!(rig.count("chat"), 1);
    assert!(!text(rig.root.join("notifications")).contains("waiting for you:"));
}
#[test]
fn asknotice165_a_new_episode_requires_an_end_or_two_clear_frames() {
    let mut rig = seat("askend");
    record(&rig, 2, "asks", "question", 5000, SESSION);
    rig.start_stepped();
    step(&rig);
    rows(&rig, 1, 0);
    let busy = include_str!("../fixtures/harness-state/claude-busy-167x40.txt");
    let ends = ["running", "refused", busy, CLAUDE_IDLE, "dead"];
    for (i, end) in ends.into_iter().enumerate() {
        let n = u32::try_from(i).expect("small index") * 2 + 3;
        match end {
            "dead" => {
                rig.tmux(&["respawn-pane", "-k", "-t", &rig.pane, "/bin/sh"]);
            }
            "running" | "refused" => record(&rig, n, end, "", 5000, SESSION),
            _ => {
                rig.repaint(end);
                step(&rig);
                rows(&rig, i + 1, i);
                rig.repaint(ASK);
                step(&rig);
                rig.repaint(end);
                step(&rig);
                rows(&rig, i + 1, i);
            }
        }
        step(&rig);
        step(&rig);
        rows(&rig, i + 1, i + 1);
        if end != "dead" {
            rig.repaint(ASK);
            record(&rig, n + 1, "asks", "question", 5000, SESSION);
            step(&rig);
            rows(&rig, i + 1, i + 1);
            step(&rig);
            rows(&rig, i + 2, i + 1);
        }
    }
}
#[test]
fn asknotice165_the_measured_trust_dialog_wins() {
    for class in ["question", "permission", "bypass"] {
        let mut rig = seat(&format!("asktrust-{class}"));
        rig.repaint(&text(rig.root.join("frame")));
        record(&rig, 2, "asks", class, 5000, SESSION);
        rig.start_stepped();
        step(&rig);
        rows(&rig, 1, 0);
        assert!(summary(&rig, "human-prompt").starts_with("Quick safety check:"));
    }
}
#[test]
fn asknotice165_only_a_settled_question_of_this_process_and_conversation_counts() {
    let mut rig = seat("askproof");
    rig.start_stepped();
    for (n, phase, class, age, id) in [
        (2, "asks", "question", -60_000, SESSION),
        (3, "asks", "question", 5000, UUID),
        (4, "asks", "question", 5000, SESSION),
        (5, "gone", "", 5000, SESSION),
    ] {
        record(&rig, n, phase, class, age, id);
        if n == 4 {
            let path = rig.dir.join(format!("hookstate/main.{UUID}/state"));
            let pid = text(rig.root.join("ready"));
            let wrong = text(&path).replace(&format!(r#""pid":{pid},"#), r#""pid":1,"#);
            write(&path, wrong);
        }
        step(&rig);
        step(&rig);
        rows(&rig, 0, 0);
    }
}
#[test]
fn asknotice165_off_keeps_the_three_cycle_warning() {
    let mut rig = seat("askoff");
    let cfg = rig.root.join("config");
    let off = text(&cfg).replace("hookstate = on", "hookstate = off");
    write(&cfg, off);
    record(&rig, 2, "asks", "question", 5000, SESSION);
    rig.start_stepped();
    step(&rig);
    assert_eq!(rig.count("dialog-stuck"), 0);
    step(&rig);
    rows(&rig, 0, 0);
    assert_eq!(rig.count("dialog-stuck"), 1);
}

/// The age from which a permission of a seat in bypass mode calls the person, and a second more.
const OLD: i64 = 181_000;

fn overview(rig: &Rig) -> String {
    rig.tmux(&["show-options", "-qv", "-t", "s", ae::theme::AGENTS_OPTION])
}
/// Five looks at permission `n` of `age` leave these rows and call nobody.
fn waits(rig: &Rig, n: u32, age: i64, (names, cleared): (usize, usize)) {
    record(rig, n, "asks", "bypass", age, SESSION);
    step(rig);
    for _ in 0..4 {
        step(rig);
        rows(rig, names, cleared);
        let seats = overview(rig);
        assert!(!seats.contains(":prompt:"), "{age}: {seats}");
    }
    // The second warning about a screen that ae cannot read counts as blocked too.
    assert_eq!(rig.count("dialog-stuck"), 0, "{age}");
    let log = text(rig.root.join("notifications"));
    assert_eq!(log.matches("waiting for you:").count(), names, "{log}");
}
/// A permission that is due calls the person within two looks.
fn calls(rig: &Rig, n: u32, (names, cleared): (usize, usize)) {
    record(rig, n, "asks", "bypass", OLD, SESSION);
    step(rig);
    step(rig);
    rows(rig, names, cleared);
    assert!(overview(rig).contains(":prompt:"));
}

/// The safety check of Claude itself waits 120 s and then refuses.
#[test]
fn permage195_a_bypass_seat_that_answers_itself_calls_nobody() {
    let mut rig = seat("pa-self");
    record(&rig, 2, "asks", "bypass", 15_000, SESSION);
    rig.start_stepped();
    waits(&rig, 2, 15_000, (0, 0));
    waits(&rig, 2, 120_000, (0, 0));
    record(&rig, 3, "refused", "", 0, SESSION);
    step(&rig);
    step(&rig);
    rows(&rig, 0, 0);
}

/// The pane stays unreadable to the end: only the record can bring the late call.
#[test]
fn permage195_an_unreadable_pane_waits_and_then_calls_too() {
    let mut rig = seat("pa-blind");
    heldprompt_install_wrapper(&rig);
    write(rig.root.join("no-capture"), "");
    record(&rig, 2, "asks", "bypass", 120_000, SESSION);
    rig.start_stepped();
    waits(&rig, 2, 120_000, (0, 0));
    calls(&rig, 2, (1, 0));
    assert_eq!(summary(&rig, "human-prompt"), PERMISSION);
}

/// The age counts from the record, not from the first look of this watchdog.
#[test]
fn permage195_an_old_permission_calls_once_also_across_restarts() {
    let mut rig = seat("pa-old");
    record(&rig, 2, "asks", "bypass", 120_000, SESSION);
    rig.start_stepped();
    waits(&rig, 2, 120_000, (0, 0));
    rig.stop();
    record(&rig, 2, "asks", "bypass", OLD, SESSION);
    rig.start_stepped();
    calls(&rig, 2, (1, 0));
    assert_eq!(summary(&rig, "human-prompt"), PERMISSION);
    rig.wait_five_cycles();
    rows(&rig, 1, 0);
    rig.stop();
    rig.start_stepped();
    step(&rig);
    step(&rig);
    rows(&rig, 1, 0);
}

#[test]
fn permage195_a_new_check_ends_the_old_call_and_waits_again() {
    for (class, age) in [("question", 5000), ("permission", 5000), ("bypass", OLD)] {
        let mut rig = seat(&format!("pa-new-{class}"));
        record(&rig, 2, "asks", class, age, SESSION);
        rig.start_stepped();
        step(&rig);
        step(&rig);
        rows(&rig, 1, 0);
        waits(&rig, 3, 5000, (1, 1));
        calls(&rig, 3, (2, 1));
    }
}

/// A declaration of the seat itself never waits behind the check.
#[test]
fn permage195_an_own_declaration_counts_at_once() {
    for state in ["waiting-user", "blocked"] {
        let mut rig = seat(&format!("pa-{state}"));
        let now = Timestamp::now().epoch();
        append(&rig, &line(now, "lead", "state", "need a decision", state));
        record(&rig, 2, "asks", "bypass", 5000, SESSION);
        rig.start_stepped();
        step(&rig);
        let seats = overview(&rig);
        assert!(seats.contains(&format!(":{state}:")), "{seats}");
    }
}
