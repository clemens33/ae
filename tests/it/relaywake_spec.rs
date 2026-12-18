//! relaywake acceptance: a relay reply wakes the orchestrator. A relay reply, or a close
//! of the relayed request with no answer, is one unread relay of the
//! orchestrator until `relay --status <id>` reads it. `ae list` (table) and
//! `ae brief` of the orchestrator session name the count and the ids; the JSON
//! key set stays as published. Physical private tmux, the real relay, reply,
//! close and status paths; no unread state is written by hand.
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns private state and inspects its effects"
)]

use super::relay_chat_spec::{Out, Rig, echo_count, events, receipt, words};
use std::fs;

/// The line both overviews carry while relays are unread.
const LINE: &str = "relay replies unread:";

fn ok(out: &Out, what: &str) -> String {
    assert_eq!(out.0, Some(0), "{what}: {}", words(out));
    out.1.clone()
}

/// `ae list --all`, the human table.
fn list(r: &Rig) -> String {
    ok(&r.world.run(None, &["list", "--all"], &[]), "ae list")
}

/// `ae list --all --json`, the published document.
fn list_json(r: &Rig) -> String {
    ok(
        &r.world.run(None, &["list", "--all", "--json"], &[]),
        "ae list --json",
    )
}

/// `ae brief orch`, the orchestrator session's card.
fn brief(r: &Rig) -> String {
    ok(&r.world.run(None, &["brief", "orch"], &[]), "ae brief orch")
}

/// `relay --status <id>` that must read whole and write nothing in the target.
fn status(r: &Rig, id: &str) -> Out {
    let before = super::cli::byte_tree(&r.owner.tool.dir);
    let out = r.run(&["--status", id]);
    assert_eq!(out.0, Some(0), "status: {}", words(&out));
    assert_eq!(
        super::cli::byte_tree(&r.owner.tool.dir),
        before,
        "status writes nothing in the target"
    );
    out
}

/// The orchestrator's `terminal <word>` echoes of relay `id`.
fn terminal_echoes(r: &Rig, id: &str) -> Vec<String> {
    events(&r.caller.dir)
        .into_iter()
        .filter(|e| {
            e.action == "chat" && e.actor == "ae:relay" && e.reference.as_deref() == Some(id)
        })
        .filter_map(|e| e.summary)
        .filter(|summary| summary.starts_with("terminal "))
        .collect()
}

fn shows_one(text: &str, id: &str, what: &str) {
    let expected = format!("{LINE} 1 ({id})");
    assert!(
        text.contains(&expected),
        "{what} names one unread relay {expected:?}:\n{text}"
    );
}

fn shows_none(text: &str, what: &str) {
    assert!(
        !text.contains(LINE),
        "{what} names no unread relay:\n{text}"
    );
}

#[test]
fn rw_i1_a_reply_is_unread_in_list_and_brief_until_status_reads_it() {
    let r = Rig::dispatcher("rwreply");
    let id = r.ask("please answer here");
    shows_none(&list(&r), "list before any reply");
    let json_before = list_json(&r);
    r.reply(&id, "answer one");
    shows_one(&list(&r), &id, "list after the reply");
    shows_one(&brief(&r), &id, "brief after the reply");
    let json = list_json(&r);
    for key in [
        "relay_unread",
        "unread_relays",
        "relay_replies_unread",
        LINE,
    ] {
        assert!(
            !json.contains(key),
            "the JSON key set is a published contract: {key} in\n{json}"
        );
    }
    assert!(!json_before.contains(LINE));
    let read = status(&r, &id);
    receipt(&read, &id, "sent", "replied");
    assert!(read.1.contains("answer one"), "status prints the answer");
    shows_none(&list(&r), "list after status read the reply");
    shows_none(&brief(&r), "brief after status read the reply");
    assert!(
        terminal_echoes(&r, &id).is_empty(),
        "a replied relay gets no terminal echo"
    );
    // A follow-up answer is a new reply: unread again, by its own body.
    r.reply(&id, "follow-up answer");
    shows_one(&list(&r), &id, "list after a follow-up reply");
    status(&r, &id);
    shows_none(&list(&r), "list after status read the follow-up");
    // Reading again changes nothing and writes no further echo.
    let echoes = echo_count(&r, &id);
    status(&r, &id);
    assert_eq!(echo_count(&r, &id), echoes);
    shows_none(&list(&r), "list after a repeated status");
}

#[test]
fn rw_i1_a_close_without_answer_is_unread_until_status_records_it_once() {
    let r = Rig::dispatcher("rwclose");
    let id = r.ask("take this on");
    ae::console::submit::close_owned(&r.owner.tool.dir, &r.owner.home, Some(&id), || Ok(()))
        .expect("owner local close");
    shows_one(&list(&r), &id, "list after the close");
    shows_one(&brief(&r), &id, "brief after the close");
    receipt(&status(&r, &id), &id, "sent", "cancelled");
    assert_eq!(
        terminal_echoes(&r, &id),
        ["terminal cancelled"],
        "status records the read closure once, in the orchestrator's own journal"
    );
    shows_none(&list(&r), "list after status read the closure");
    shows_none(&brief(&r), "brief after status read the closure");
    receipt(&status(&r, &id), &id, "sent", "cancelled");
    assert_eq!(
        terminal_echoes(&r, &id),
        ["terminal cancelled"],
        "a second status writes no second terminal echo"
    );
    assert_eq!(echo_count(&r, &id), 2, "receipt echo + one terminal echo");
}

#[test]
fn rw_i1_an_undelivered_relay_is_never_unread() {
    // The relay receipt told the orchestrator synchronously (rc1): no wake,
    // no count, no terminal echo. A pending relay is covered by the reply
    // test before its reply.
    let r = Rig::dispatcher("rwquiet");
    let refused = r.refused(false);
    shows_none(&list(&r), "list with one undelivered relay");
    shows_none(&brief(&r), "brief with one undelivered relay");
    receipt(&status(&r, &refused), &refused, "not-delivered", "absent");
    assert!(terminal_echoes(&r, &refused).is_empty());
    let raw = fs::read_to_string(r.caller.dir.join("events.jsonl")).expect("own journal");
    assert!(!raw.contains("terminal "), "no terminal echo");
    shows_none(&list(&r), "list after status of an undelivered relay");
}
