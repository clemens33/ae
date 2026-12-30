//! Frozen acceptance: a seat that lost its conversation is ORDERED to fetch
//! its handover before any other work, and the person who relaunched it reads
//! the same command.
//!
//! The oracle is the ruling. Every arm runs the public binary against a private
//! tmux server and reads what the fake tool received on its real argv. The
//! ordered command is taken from that text and run, so the sentence about its
//! content is checked and not only its spelling. That a real agent follows the
//! order is not provable here.

use super::{Rig, ae, public, skip, stop};
use std::fmt::Write as _;
use std::time::Duration;

/// One exec of the fake agent appends its argv and then this marker.
const EXEC: &str = "CLAUDE_CONFIG_DIR=";
const LOSS: &str = "CONVERSATION:";
const NOTE: &str = "resume here: the parser is landed, the renderer is next";
const REQUEST: &str = "ae-20261227T090000Z-0123abcd";

/// What the fake agent received, one text per exec, once `count` execs landed.
fn received(rig: &Rig, count: usize) -> Vec<String> {
    for _ in 0..800 {
        let seen = std::fs::read_to_string(&rig.launched).unwrap_or_default();
        if seen.matches(EXEC).count() >= count {
            return seen.split(EXEC).map(str::to_owned).collect();
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("the fake agent did not start {count} times")
}

/// A start that lost nothing gets neither the notice nor an order without it.
fn ordered_nothing(told: &str, session: &str) {
    let command = format!("ae brief '{session}'");
    for piece in [
        LOSS,
        "Before any other work",
        "Recover state with",
        command.as_str(),
    ] {
        assert!(!told.contains(piece), "{piece:?} in {told}");
    }
}

fn recorded_id(rig: &Rig, session: &str) -> String {
    rig.meta(session)
        .lines()
        .find_map(|line| {
            line.strip_prefix("harness_session.main=")
                .map(str::to_owned)
        })
        .unwrap_or_else(|| panic!("a recorded conversation: {}", rig.meta(session)))
}

/// Leave a note and an open request in the record of the stopped session.
fn leave_work(rig: &Rig, session: &str) {
    let dir = rig.dir(session);
    let added = ae()
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .arg(ae::cli::MEMO)
        .arg(&dir)
        .args(["add", "--topic", "parking", NOTE])
        .output()
        .unwrap_or_else(|why| panic!("the memo helper runs: {why}"));
    assert_eq!(added.status.code(), Some(0), "the note is recorded");
    let journal = dir.join("events.jsonl");
    let mut events = std::fs::read_to_string(&journal).unwrap_or_default();
    let now = ae::time::Timestamp::now();
    writeln!(
        events,
        r#"{{"ts":"{now}","actor":"scribe","action":"ask","target":"lead","ref":"{REQUEST}","actor_slot":"spawned.0","actor_session":"{session}","target_slot":"main","target_session":"{session}","summary":"which cap applies"}}"#
    )
    .unwrap_or_else(|why| panic!("a request row: {why}"));
    std::fs::write(&journal, events).unwrap_or_else(|why| panic!("an open request: {why}"));
}

#[test]
fn freshpack_a_real_resume_that_lost_its_conversation_orders_the_handover() {
    if skip() {
        return;
    }
    let rig = Rig::new("freshpack-lost", &["claude"], None);
    let (code, out, err) = rig.launch(&["--local", "lnfplost"]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    // The control of the first start: it lost nothing and is ordered nothing.
    let first = received(&rig, 1);
    ordered_nothing(&first[0], "lnfplost");
    let lost = recorded_id(&rig, "lnfplost");
    stop(&rig, "lnfplost");
    leave_work(&rig, "lnfplost");

    // The fake keeps no transcript, so the recorded conversation is gone.
    let (code, out, err) = rig.launch(&["--local", "lnfplost"]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    let texts = received(&rig, 2);
    let told = &texts[1];
    let executable = crate::cli::core_word();
    let line = format!(
        "CONVERSATION: your previous conversation {} was not resumed: it was not found in its store. This start opened a fresh one. Before any other work run: {executable} brief 'lnfplost' --seat 'lead' — it holds your notes and your open requests; do not repeat what it shows as done.",
        &lost[..8]
    );
    assert_eq!(told.matches(LOSS).count(), 1, "one line per start: {told}");
    assert!(told.contains(&line), "expected {line:?} in {told}");

    // The ordered command, as received, holds what the sentence says.
    let command = told
        .split_once(&format!("Before any other work run: {executable} "))
        .and_then(|(_, rest)| rest.split_once(" — "))
        .map_or_else(
            || panic!("a command in {told}"),
            |(command, _)| command.replace('\'', ""),
        );
    let words: Vec<&str> = command.split(' ').collect();
    let (code, pack, err) = public(&rig, &words);
    assert_eq!(code, Some(0), "ae {command}: {err}");
    assert!(pack.starts_with("# seed pack"), "{pack}");
    assert!(pack.contains(NOTE), "the notes: {pack}");
    assert!(pack.contains(REQUEST), "the open requests: {pack}");
}

#[test]
fn freshpack_a_real_exact_resume_is_ordered_nothing() {
    if skip() {
        return;
    }
    let rig = Rig::new("freshpack-kept", &["claude"], None);
    let (code, out, err) = rig.launch(&["--local", "lnfpkept"]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    received(&rig, 1);
    let kept = recorded_id(&rig, "lnfpkept");
    stop(&rig, "lnfpkept");
    let project = std::fs::canonicalize(&rig.project)
        .unwrap_or_else(|why| panic!("the physical project path: {why}"));
    let store = rig
        .scratch
        .join(".claude/projects")
        .join(ae::carry::project_key(&project));
    std::fs::create_dir_all(&store).unwrap_or_else(|why| panic!("a store: {why}"));
    std::fs::write(store.join(format!("{kept}.jsonl")), "{}\n")
        .unwrap_or_else(|why| panic!("a transcript: {why}"));

    let (code, out, err) = rig.launch(&["--local", "lnfpkept"]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    let texts = received(&rig, 2);
    assert!(
        texts[1].contains(&format!("--resume {kept}")),
        "the same conversation: {}",
        texts[1]
    );
    ordered_nothing(&texts[1], "lnfpkept");
    assert_eq!(recorded_id(&rig, "lnfpkept"), kept);
}

#[test]
fn freshpack_relaunch_names_the_command_the_fresh_seat_is_told() {
    let rig = crate::seat_relaunch::Rig::new("fpgone");
    let pane = rig.seat("worker.1", "w1", "opencode");
    rig.kill_tools(&pane);
    let prompt = ae::run::prompt_file(&rig.dir, "worker.1");
    std::fs::write(prompt, "the first brief").unwrap_or_else(|why| panic!("a brief: {why}"));

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(out.contains("brief NOT re-delivered"), "{out}");
    let command = format!("ae brief '{}' --seat 'w1'", rig.session);
    assert!(out.contains(&command), "expected {command:?} in {out}");
}

#[test]
fn freshpack_relaunch_onto_the_recorded_conversation_names_no_command() {
    let rig = crate::seat_relaunch::Rig::new("fpkept");
    let pane = rig.seat("worker.1", "w1", "opencode");
    rig.kill_tools(&pane);
    ae::meta::rewrite(
        &rig.dir,
        "harness_session.worker.1",
        Some("ses_0123456789abcdefghijABCDEF"),
    )
    .unwrap_or_else(|why| panic!("a recorded conversation: {why:?}"));
    let prompt = ae::run::prompt_file(&rig.dir, "worker.1");
    std::fs::write(prompt, "the first brief").unwrap_or_else(|why| panic!("a brief: {why}"));

    let (code, out, err) = rig.run("_relaunch", &["w1"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(out.contains("exact"), "{out}");
    assert!(
        !out.contains("ae brief") && !out.contains("NOT re-delivered"),
        "{out}"
    );
}
