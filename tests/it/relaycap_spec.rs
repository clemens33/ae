//! Frozen RED for relay reason classes and cap B (issue #349, owner D87 option B).
//! Base: 04c646b9f5c95898cd1944812c7929143f96e301. Install unchanged at
//! `tests/it/relaycap_spec.rs` and add `mod relaycap_spec;` to `tests/it/main.rs`.
//! No tmux server and no bare tmux. The class words this file asserts the product
//! emits are `caller` and `usage` only. Cap tests assert the cap sentence.
//! Every other class is a row in `driver-cases.md`.
#![allow(
    clippy::disallowed_methods,
    reason = "the frozen relay cap tests build an isolated journal"
)]

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use ae::console::submit::submit;
use ae::events::Event;
use ae::inventory::ServerId;
use ae::state::{EXIT_FAILED, EXIT_USAGE};
use ae::store;
use ae::time::Timestamp;
use ae::tmux::ObservedViewer;

const UUID: &str = "11111111-1111-4111-8111-111111111111";
const ORIGIN: &str = "22222222-2222-4222-8222-222222222222";
const TARGET: &str = "33333333-3333-4333-8333-333333333333";
const SESSION: &str = "s";
const NEW: &str = "ae-20260930T060500Z-000000ff";

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("ae-relaycap-{tag}-{pid}"));
        let _ = std::fs::remove_dir_all(&dir);
        match std::fs::create_dir_all(&dir) {
            Ok(()) => Self(dir),
            Err(why) => panic!("scratch {tag}: {why}"),
        }
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn id(n: u32) -> String {
    format!("ae-20260930T060000Z-{n:08x}")
}

fn ask(id: &str) -> String {
    format!(
        concat!(
            r#"{{"ts":"2026-09-30T06:00:00Z","actor":"console:local","action":"ask","#,
            r#""target":"lead","ref":"{id}","target_slot":"main","target_session":"{session}","#,
            r#""target_server":"/t","target_pane":"%1","target_session_uuid":"{uuid}","#,
            r#""summary":"q"}}"#,
            "\n"
        ),
        id = id,
        session = SESSION,
        uuid = UUID,
    )
}

fn accept(id: &str, pane: &str, at: &str) -> String {
    format!(
        concat!(
            r#"{{"ts":"{at}","actor":"lead","action":"accept","target":"console:local","#,
            r#""ref":"{id}","actor_slot":"main","actor_session":"{session}","#,
            r#""caller_server":"/t","caller_pane":"{pane}","caller_session_uuid":"{uuid}","#,
            r#""summary":"on it"}}"#,
            "\n"
        ),
        at = at,
        id = id,
        session = SESSION,
        pane = pane,
        uuid = UUID,
    )
}

fn cancel(id: &str) -> String {
    format!(
        concat!(
            r#"{{"ts":"2026-09-30T06:01:00Z","actor":"console:local","action":"cancel","#,
            r#""target":"lead","ref":"{id}","summary":"withdrawn"}}"#,
            "\n"
        ),
        id = id,
    )
}

fn append(dir: &Path, line: &str) {
    match store::open(dir).append_event(line) {
        Ok(()) => {}
        Err(why) => panic!("append failed: {why}"),
    }
}

fn fill(dir: &Path, n: u32) {
    for i in 1..=n {
        append(dir, &ask(&id(i)));
    }
}

fn deliver() -> String {
    "landed".to_owned()
}

fn submit_new(dir: &Path) -> Result<ae::console::submit::Outcome, String> {
    submit(dir, SESSION, b"@lead next", NEW, || Ok(()), deliver)
}

fn assert_not_capped(result: &Result<ae::console::submit::Outcome, String>, why_not: &str) {
    match result {
        Err(why) if why.contains("cap-full") => panic!("{why_not}: {why}"),
        Err(why) => panic!("the cap let the ask through but submit failed: {why}"),
        Ok(_) => {}
    }
}

fn relay(dir: &Path, tail: &[&str]) -> (u8, String, String) {
    let tail: Vec<String> = tail.iter().map(|word| (*word).to_owned()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let now = match Timestamp::parse("2026-12-01T00:00:00Z") {
        Some(now) => now,
        None => panic!("clock"),
    };
    let code = match ae::relay::run(
        dir,
        &tail,
        || -> Option<(ObservedViewer, ServerId)> { None },
        now,
        1,
        &mut out,
        &mut err,
    ) {
        Ok(code) => code,
        Err(why) => panic!("relay run io: {why}"),
    };
    let out = match String::from_utf8(out) {
        Ok(text) => text,
        Err(why) => panic!("stdout utf-8: {why}"),
    };
    let err = match String::from_utf8(err) {
        Ok(text) => text,
        Err(why) => panic!("stderr utf-8: {why}"),
    };
    (code, out, err)
}

#[test]
fn caller_unverified_refusal_names_its_class() {
    let scratch = Scratch::new("caller");
    let (code, out, err) = relay(
        scratch.path(),
        &["work:lead", "--quote", "go", "--task", "do it"],
    );
    assert_eq!(code, EXIT_FAILED, "{err}");
    assert!(
        out.is_empty(),
        "a refusal before the claim writes no stdout: {out}"
    );
    assert!(
        err.contains("REFUSED — caller: caller pane could not be verified."),
        "pre-claim caller proof has no class word: {err}"
    );
    let bytes = std::fs::read(store::open(scratch.path()).events_path()).unwrap_or_default();
    assert!(
        bytes.is_empty(),
        "caller-proof refusal still writes no journal: {bytes:?}"
    );
}

#[test]
fn usage_refusal_names_its_class() {
    let scratch = Scratch::new("usage");
    let (code, out, err) = relay(scratch.path(), &["work", "plain words"]);
    assert_eq!(code, EXIT_USAGE, "{err}");
    assert!(out.is_empty(), "usage writes no receipt: {out}");
    assert!(
        err.contains("REFUSED — usage:"),
        "an argv refusal has no usage class: {err}"
    );
    assert!(
        err.contains("Nothing was sent."),
        "the usage refusal dropped its closing sentence: {err}"
    );
}

#[test]
fn five_accepted_asks_do_not_fill_the_owner_cap() {
    let scratch = Scratch::new("all-accepted");
    fill(scratch.path(), 5);
    for i in 1..=5 {
        append(
            scratch.path(),
            &accept(&id(i), "%1", "2026-09-30T06:02:00Z"),
        );
    }
    assert_not_capped(
        &submit_new(scratch.path()),
        "five accepted asks still count toward the owner cap of 5",
    );
}

#[test]
fn four_accepted_plus_one_open_stays_under_the_owner_cap() {
    let scratch = Scratch::new("mixed");
    fill(scratch.path(), 5);
    for i in 1..=4 {
        append(
            scratch.path(),
            &accept(&id(i), "%1", "2026-09-30T06:02:00Z"),
        );
    }
    assert_not_capped(
        &submit_new(scratch.path()),
        "accepted asks still count, so 4 accepted + 1 open filled the owner cap",
    );
}

#[test]
fn a_full_unaccepted_cap_names_open_and_accepted() {
    let scratch = Scratch::new("full");
    fill(scratch.path(), 5);
    let Err(why) = submit_new(scratch.path()) else {
        panic!("five unaccepted asks must still fill the owner cap");
    };
    assert!(
        why.contains("cap-full: 5/5 console asks open, 0 accepted;"),
        "the refusal does not give the open count and the accepted count: {why}"
    );
    for i in 1..=5 {
        assert!(why.contains(&id(i)), "missing open id {}: {why}", id(i));
    }
    assert!(
        !why.contains("relay leaves one owner slot"),
        "the owner cap grew the relay clause: {why}"
    );
}

#[test]
fn a_repeated_accept_frees_that_one_slot_once() {
    let scratch = Scratch::new("repeat");
    fill(scratch.path(), 5);
    append(
        scratch.path(),
        &accept(&id(5), "%1", "2026-09-30T06:02:00Z"),
    );
    append(
        scratch.path(),
        &accept(&id(5), "%1", "2026-09-30T06:03:00Z"),
    );
    assert_not_capped(
        &submit_new(scratch.path()),
        "one ask with two accepts still counts, so the owner cap stayed full",
    );
}

#[test]
fn a_bad_accept_and_a_closed_accept_do_not_free_a_slot() {
    let scratch = Scratch::new("bad-accept");
    fill(scratch.path(), 5);
    // Foreign pane: the five-tuple does not match the ask, so ask 1 stays open.
    append(
        scratch.path(),
        &accept(&id(1), "%9", "2026-09-30T06:02:00Z"),
    );
    append(
        scratch.path(),
        &format!(
            concat!(
                r#"{{"ts":"2026-09-30T06:02:30Z","actor":"lead","action":"accept","#,
                r#""target":"console:local","ref":"{id}","summary":"bare"}}"#,
                "\n"
            ),
            id = id(2),
        ),
    );
    let closed = id(6);
    append(scratch.path(), &ask(&closed));
    append(scratch.path(), &cancel(&closed));
    append(
        scratch.path(),
        &accept(&closed, "%1", "2026-09-30T06:04:00Z"),
    );
    let Err(why) = submit_new(scratch.path()) else {
        panic!("a foreign or bare accept freed a slot, or a closed accept changed the count");
    };
    assert!(
        why.contains("cap-full: 5/5 console asks open, 0 accepted;"),
        "a non-proving accept changed the open or accepted count: {why}"
    );
    assert!(why.contains(&id(1)) && why.contains(&id(2)), "{why}");
    assert!(
        !why.contains(&closed),
        "a closed id was listed as open: {why}"
    );
}

#[test]
fn an_accept_that_lands_before_the_snapshot_frees_the_slot() {
    let scratch = Scratch::new("race");
    fill(scratch.path(), 5);
    let (started_tx, started_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let dir = scratch.path().to_owned();
    let worker = std::thread::spawn(move || {
        match started_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(()) => {}
            Err(why) => panic!("the cap did not reach owns ({why})"),
        }
        append(&dir, &accept(&id(5), "%1", "2026-09-30T06:02:00Z"));
        match done_tx.send(()) {
            Ok(()) => {}
            Err(why) => panic!("the cap waiter was gone ({why})"),
        }
    });
    let owns = || {
        match started_tx.send(()) {
            Ok(()) => {}
            Err(why) => panic!("the accept writer was gone ({why})"),
        }
        match done_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(()) => Ok(()),
            Err(why) => Err(format!("accept did not land before the snapshot ({why})")),
        }
    };
    let result = submit(scratch.path(), SESSION, b"@lead next", NEW, owns, deliver);
    match worker.join() {
        Ok(()) => {}
        Err(why) => panic!("accept writer panicked: {why:?}"),
    }
    assert_not_capped(
        &result,
        "an accept written before the cap snapshot still counted",
    );
}

fn attempt() -> String {
    format!(
        concat!(
            r#"{{"ts":"2026-12-01T00:00:00Z","actor":"lead","action":"relay-attempt","#,
            r#""ref":"ae-20261201T000000Z-0000000a","actor_session_id":"{origin}","#,
            r#""target_session":"work","target_session_id":"{target}","target_slot":"main","#,
            r#""summary":"the task"}}"#
        ),
        origin = ORIGIN,
        target = TARGET,
    )
}

fn result_line(extra: &str) -> String {
    format!(
        concat!(
            r#"{{"ts":"2026-12-01T00:00:01Z","actor":"lead","action":"relay-result","#,
            r#""ref":"ae-20261201T000000Z-0000000a","outcome":"not-delivered"{extra}}}"#
        ),
        extra = extra,
    )
}

fn claim(extra_result: &str) -> ae::relay::Claim {
    let attempt = match Event::parse_line(&attempt()) {
        Ok(event) => event,
        Err(why) => panic!("attempt: {why}"),
    };
    let result = match Event::parse_line(&result_line(extra_result)) {
        Ok(event) => event,
        Err(why) => panic!("result: {why}"),
    };
    match ae::relay::claimed(&[attempt, result], "ae-20261201T000000Z-0000000a", ORIGIN) {
        Ok(claim) => claim,
        Err(why) => panic!("claim: {why}"),
    }
}

#[test]
fn an_old_result_reads_and_a_reason_member_survives_on_the_claim() {
    let old = claim("");
    assert_eq!(old.outcome, Some("not-delivered"));
    assert!(
        !format!("{old:?}").contains("changed since the claim"),
        "an old result invented a reason: {old:?}"
    );
    // Planted member text. This does not run the classifier. The class word is
    // `caller`, which `caller_unverified_refusal_names_its_class` can reach.
    let kept = claim(r#","reason":"caller: the orchestrator caller changed since the claim""#);
    assert!(
        format!("{kept:?}").contains("caller: the orchestrator caller changed since the claim"),
        "relay-result reason member is dropped; claimed() cannot show it: {kept:?}"
    );
}

#[test]
fn a_non_string_reason_is_a_bad_record() {
    let line = result_line(r#","reason":5"#);
    assert!(
        Event::parse_line(&line).is_err(),
        "a non-string reason is ignored, same hole as a non-string outcome was closed"
    );
}

#[test]
fn a_duplicate_reason_key_is_a_bad_record() {
    let line = result_line(r#","reason":"cap-full: a","reason":"cap-full: b""#);
    assert!(
        Event::parse_line(&line).is_err(),
        "a repeated reason key is accepted because reason is not a known key"
    );
}

fn retire(slot: &str) -> String {
    format!(
        concat!(
            r#"{{"ts":"2026-09-30T06:04:00Z","actor":"ae","action":"retire","#,
            r#""target":"lead","target_slot":"{slot}"}}"#,
            "\n"
        ),
        slot = slot,
    )
}

#[test]
fn an_accept_before_a_newer_ask_of_the_same_id_does_not_free_it() {
    let scratch = Scratch::new("reask");
    fill(scratch.path(), 5);
    append(
        scratch.path(),
        &accept(&id(1), "%1", "2026-09-30T06:02:00Z"),
    );
    append(scratch.path(), &ask(&id(1)));
    let Err(why) = submit_new(scratch.path()) else {
        panic!("the newer ask of an accepted id was dropped from the owner cap");
    };
    assert!(
        why.contains("cap-full: 5/5 console asks open, 0 accepted;"),
        "an accept before the newest ask changed the count: {why}"
    );
    assert!(why.contains(&id(1)), "the newer ask was not listed: {why}");
}

#[test]
fn a_retire_of_the_asked_seat_drops_it_and_another_slot_does_not() {
    let closed = Scratch::new("retire-main");
    fill(closed.path(), 5);
    append(closed.path(), &retire("main"));
    assert_not_capped(
        &submit_new(closed.path()),
        "retiring main left those asks in the owner cap",
    );
    let open = Scratch::new("retire-other");
    fill(open.path(), 5);
    append(open.path(), &retire("worker.0"));
    let Err(why) = submit_new(open.path()) else {
        panic!("a retire of another slot cleared the owner cap");
    };
    assert!(
        why.contains("cap-full: 5/5 console asks open, 0 accepted;"),
        "a retire of another slot changed the count, or the text has no accepted count: {why}"
    );
}
