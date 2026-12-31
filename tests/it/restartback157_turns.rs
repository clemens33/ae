use super::*;
use crate::apistall_spec::filestate_spec::Talk;
use std::fs;

const CUT: &str = "was cut in a turn by a restart or crash; check what its command already did, then ask it to go on";

fn plant(rig: &Rig, slot: &str, client: &'static str, wrong: &str, words: &str) {
    let root = fs::canonicalize(&rig.project).expect("project");
    let home = rig.scratch.join(format!(".{client}"));
    let mut talk = Talk::new(client, 0, slot, &home, &root);
    if client == "claude" {
        talk.id = recorded(rig, SESSION, &format!("harness_session.{slot}="));
        talk.file.set_file_name(format!("{}.jsonl", talk.id));
    } else {
        talk.launch = recorded(rig, SESSION, &format!("launch_id.{slot}="));
        let key = format!("harness_session.{slot}");
        ae::meta::rewrite(&rig.dir(SESSION), &key, Some(&talk.id)).expect("rollout");
    }
    talk.write(wrong, words);
    if client == "codex" {
        let body = fs::read_to_string(&talk.file).expect("rollout");
        let cwd = root.to_str().expect("project");
        fs::write(&talk.file, body.replace("/marzipan", cwd)).expect("cwd");
    }
}

#[test]
fn the_unfinished_tool_call_is_named_on_resume_and_until_the_seat_continues() {
    if skip() {
        return;
    }
    let rig = launch("rbcall", &[]);
    stop(&rig, SESSION);
    plant(&rig, "main", "claude", "", "user call");
    let report = start(&rig, SESSION).join("\n");
    let phrase = format!("lead {CUT}");
    assert_eq!(report.matches(phrase.as_str()).count(), 1, "{report}");
    let rows = events(&rig.dir(SESSION));
    assert_eq!(rows.iter().filter(|e| e.action == "turn-cut").count(), 1);
    for args in [&["list"], &["next"]] {
        let view = command(&rig, args);
        let words = view.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains(CUT), "{view}");
    }
    next_second();
    plant(&rig, "main", "claude", "", "user call user end");
    check_cut(&rig, false);
}

#[test]
fn only_the_open_turn_of_this_codex_counts() {
    if skip() {
        return;
    }
    for (rows, want) in [
        ("a-starts a-ends", false),
        ("a-starts aborts", false),
        ("a-starts", true),
    ] {
        let rig = Rig::new("rbcodex", &["codex"], None);
        rig.without_chat();
        native(&rig, "codex");
        start(&rig, SESSION);
        stop(&rig, SESSION);
        plant(&rig, "main", "codex", "", rows);
        let report = start(&rig, SESSION).join("\n");
        assert_eq!(report.contains(CUT), want, "{rows}: {report}");
    }
}

#[test]
fn a_tail_without_proof_or_a_clean_stop_never_names_a_crash() {
    if skip() {
        return;
    }
    let rig = launch("rbproof", &["bob", "amy"]);
    let slots = ["main", "worker.0", "worker.1"];
    for cases in [
        [
            ("", "user stop"),
            ("", "user end clear output"),
            ("", "user end ls"),
        ],
        [("cut", "user end"), ("old", "user call"), ("", "user fail")],
    ] {
        stop(&rig, SESSION);
        for (slot, (wrong, rows)) in slots.into_iter().zip(cases) {
            plant(&rig, slot, "claude", wrong, rows);
        }
        let report = start(&rig, SESSION).join("\n");
        assert!(!report.contains(CUT), "{report}");
    }
    plant(&rig, "main", "claude", "", "user call");
    command(&rig, &["stop", SESSION]);
    assert!(!start(&rig, SESSION).join("\n").contains(CUT));
    let journal = events(&rig.dir(SESSION));
    assert!(!journal.iter().any(|e| e.action == "turn-cut"));
}
