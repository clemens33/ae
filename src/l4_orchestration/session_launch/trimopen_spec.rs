//! Acceptance spec for #364: a resume trim keeps the state of every open
//! request and relay. Frozen only on the lead's word.
//!
//! INSTALL (driver, byte-identical): copy this file to
//! `src/l4_orchestration/session_launch/trimopen_spec.rs` and add after the
//! `start_wiring_spec` block in `src/l4_orchestration/session_launch.rs`:
//!
//! ```text
//! #[cfg(test)]
//! mod trimopen_spec;
//! ```
//!
//! Base: `f6f0cb61c0595b0818c54eca64316ebb96cdeb18`.
//!
//! The tests call the `#[cfg(test)] trim_notice_probe(&Path) -> Option<String>`
//! seam: it performs the same trim and returns the T5 line. `trim_events` keeps
//! its signature and writes the same line to the process error stream. The
//! first implementation commit adds the seam, compiles, and the RED run then
//! fails on the survival assertions, not on a missing return type.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    clippy::similar_names,
    reason = "acceptance owns and removes only its private session roots, bodies and journals; its fixture names follow the data they hold"
)]

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::console::lane::{self, Kind as LaneKind};
use crate::events::{Event, SessionKey};
use crate::requests::{self, Lifetime, Status};
use crate::time::Timestamp;
use crate::tracked::{self, Kind};
use crate::{deliver, relay};

const SESSION: &str = "fixture";
const SID: &str = "33333333-3333-4333-8333-333333333333";
const ORIGIN: &str = "11111111-1111-4111-8111-111111111111";
const TARGET: &str = "22222222-2222-4222-8222-222222222222";
const PANE_SERVER: &str = "/tmp/tmux-trimopen-fixture";
const STALE_SERVER: &str = "/tmp/tmux-trimopen-other";
const PANE: &str = "%1";

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn root(tag: &str) -> Root {
    let path = std::env::temp_dir().join(format!(
        "ae-trimopen-{}-{tag}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch root");
    Root(path)
}

fn session_at(root: &Root, name: &str, sid: &str) -> PathBuf {
    let dir = root.0.join("sessions").join(name);
    std::fs::create_dir_all(&dir).expect("session directory");
    std::fs::write(
        dir.join("meta"),
        format!("session={name}\nsession_id={sid}\n"),
    )
    .expect("session meta");
    dir
}

fn record(
    ts: &str,
    actor: &str,
    action: &str,
    target: &str,
    reference: &str,
    extra: &str,
) -> String {
    let target = if target.is_empty() {
        String::new()
    } else {
        format!(r#","target":"{target}""#)
    };
    let reference = if reference.is_empty() {
        String::new()
    } else {
        format!(r#","ref":"{reference}""#)
    };
    format!(r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}"{target}{reference}{extra}}}"#)
}

fn filler(count: usize) -> String {
    let line = record(
        "2026-09-02T00:00:00Z",
        "human",
        "memo",
        "",
        "",
        r#","summary":"filler""#,
    );
    let mut text = String::new();
    for _ in 0..count {
        text.push_str(&line);
        text.push('\n');
    }
    text
}

fn line(text: &str) -> String {
    format!("{text}\n")
}

fn write_text(dir: &Path, text: &str) {
    std::fs::write(dir.join("events.jsonl"), text).expect("journal");
}

fn seed(dir: &Path, first: &[String], more: usize) {
    let mut text = String::new();
    for item in first {
        text.push_str(item);
        text.push('\n');
    }
    text.push_str(&filler(more));
    write_text(dir, &text);
}

fn journal(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("events.jsonl")).expect("journal")
}

fn events(dir: &Path) -> Vec<Event> {
    journal(dir)
        .lines()
        .map(|row| Event::parse_line(row).expect("fixture records parse"))
        .collect()
}

fn states(dir: &Path, session: &str, sid: &str) -> Vec<requests::Request> {
    let bytes = journal(dir);
    requests::states_in(bytes.as_bytes(), SessionKey::new(session, sid))
}

fn open_asks(dir: &Path, session: &str) -> Vec<String> {
    lane::open_asks(&events(dir), session)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// The test entry: performs the trim and returns the T5 line.
fn trim(dir: &Path) -> Option<String> {
    super::trim_notice_probe(dir)
}

fn notice(held: usize) -> String {
    format!(
        "ae: resume kept {held} record(s) of open requests and relays that the trim would have cut"
    )
}

fn capped(held: usize, dropped: usize) -> String {
    format!(
        "{}; the {}-record cap dropped {dropped} older record(s)",
        notice(held),
        super::EVENTS_HOLD_MAX
    )
}

fn opening(action: &str, id: &str, ts: &str) -> String {
    record(ts, "lead", action, "worker", id, r#","summary":"question""#)
}

fn routed_agent_ask(id: &str, ts: &str, slot: &str) -> String {
    record(
        ts,
        "lead",
        "ask",
        "worker",
        id,
        &format!(
            r#","target_slot":"{slot}","target_session":"{SESSION}","target_session_id":"{SID}","summary":"question""#
        ),
    )
}

fn agent_accept(id: &str, ts: &str, slot: &str) -> String {
    record(
        ts,
        "worker",
        "accept",
        "lead",
        id,
        &format!(
            r#","actor_slot":"{slot}","actor_session":"{SESSION}","actor_session_id":"{SID}","summary":"on it""#
        ),
    )
}

fn retire(slot: &str, ts: &str) -> String {
    record(
        ts,
        "lead",
        "retire",
        "worker",
        "",
        &format!(r#","target_slot":"{slot}","target_session":"{SESSION}","summary":"retired""#),
    )
}

fn relay_attempt(id: &str, mode: &str, cited: &str) -> String {
    let cite = if cited.is_empty() {
        String::new()
    } else {
        format!(r#","owner_input":"{cited}""#)
    };
    record(
        "2026-09-01T10:00:00Z",
        "lead",
        relay::ATTEMPT,
        "target:lead",
        id,
        &format!(
            r#","actor_slot":"main","actor_session":"fixture","actor_session_id":"{SID}","target_slot":"main","target_session":"target","target_session_id":"{TARGET}","relay_mode":"{mode}"{cite},"summary":"task""#
        ),
    )
}

fn relay_result(id: &str, ts: &str) -> String {
    record(
        ts,
        "lead",
        relay::RESULT,
        "target:lead",
        id,
        &format!(
            r#","actor_slot":"main","actor_session":"fixture","actor_session_id":"{SID}","target_slot":"main","target_session":"target","target_session_id":"{TARGET}","outcome":"sent","summary":"sent""#
        ),
    )
}

fn routed_console_ask(id: &str, ts: &str) -> String {
    record(
        ts,
        tracked::CONSOLE_SINK,
        "ask",
        "lead",
        id,
        &format!(
            r#","target_slot":"main","target_session":"{SESSION}","target_session_id":"{SID}","target_server":"{PANE_SERVER}","target_pane":"{PANE}","target_session_uuid":"{SID}","summary":"question""#
        ),
    )
}

fn relayed_console_ask(id: &str, ts: &str) -> String {
    record(
        ts,
        tracked::CONSOLE_SINK,
        "ask",
        "lead",
        id,
        &format!(
            r#","target_slot":"main","target_session":"{SESSION}","target_session_id":"{SID}","target_server":"{PANE_SERVER}","target_pane":"{PANE}","target_session_uuid":"{SID}","relay_origin":"{ORIGIN}","relay_mode":"interim","summary":"task""#
        ),
    )
}

fn console_reply(id: &str, ts: &str, text: &str, server: &str) -> String {
    record(
        ts,
        "lead",
        "reply",
        tracked::CONSOLE_SINK,
        id,
        &format!(
            r#","actor_slot":"main","actor_session":"{SESSION}","actor_session_id":"{SID}","caller_server":"{server}","caller_pane":"{PANE}","caller_session_uuid":"{SID}","summary":"{text}""#
        ),
    )
}

fn console_accept(id: &str, ts: &str, server: &str) -> String {
    record(
        ts,
        "lead",
        "accept",
        tracked::CONSOLE_SINK,
        id,
        &format!(
            r#","actor_slot":"main","actor_session":"{SESSION}","actor_session_id":"{SID}","caller_server":"{server}","caller_pane":"{PANE}","caller_session_uuid":"{SID}","summary":"on it""#
        ),
    )
}

fn lifetime(dir: &Path, id: &str) -> Lifetime {
    let bytes = journal(dir);
    let key = SessionKey::new(SESSION, SID);
    let rows = requests::states_in(bytes.as_bytes(), key);
    let row = rows
        .iter()
        .find(|row| row.id == id.as_bytes())
        .expect("request row");
    row.lifetime_in(bytes.as_bytes(), key)
}

#[test]
fn an_open_ask_and_review_survive_the_trim() {
    let root = root("open-ask-review");
    let dir = session_at(&root, SESSION, SID);
    let ask = opening("ask", "r-ask", "2026-09-01T10:00:00Z");
    let review = opening("review", "r-review", "2026-09-01T10:01:00Z");
    seed(&dir, &[ask.clone(), review.clone()], super::EVENTS_KEEP + 5);

    let said = trim(&dir);

    let kept = journal(&dir);
    assert!(
        kept.starts_with(&format!("{ask}\n{review}\n")),
        "{}",
        &kept[..kept.len().min(400)]
    );
    assert_eq!(kept.lines().count(), super::EVENTS_KEEP + 2);
    let rows = states(&dir, SESSION, SID);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.status == Status::Pending));
    let ledger = events(&dir);
    let open = crate::session::open_requests(&ledger, SessionKey::new(SESSION, SID));
    assert_eq!(open.len(), 2, "the session ledger still holds both");
    assert_eq!(said, Some(notice(2)));
}

#[test]
fn an_open_console_ask_and_its_accept_survive_the_trim() {
    let root = root("console-accept");
    let dir = session_at(&root, SESSION, SID);
    let ask = routed_console_ask("r-console", "2026-09-01T10:00:00Z");
    let accept = console_accept("r-console", "2026-09-01T10:01:00Z", PANE_SERVER);
    seed(&dir, &[ask.clone(), accept.clone()], super::EVENTS_KEEP + 5);

    let said = trim(&dir);

    let kept = journal(&dir);
    assert!(kept.starts_with(&format!("{ask}\n{accept}\n")));
    assert_eq!(open_asks(&dir, SESSION), vec!["r-console".to_owned()]);
    let rows = states(&dir, SESSION, SID);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, Status::Pending);
    assert!(rows[0].accepted.is_some(), "the acceptance is still read");
    assert_eq!(said, Some(notice(2)));
}

#[test]
fn an_open_relay_claim_survives_in_every_mode() {
    for mode in ["bound", "attested", "interim"] {
        let root = root(&format!("relay-{mode}"));
        let dir = session_at(&root, SESSION, SID);
        let id = tracked::request_id("ae", Timestamp::from_epoch(1_700_000_000), 3);
        let claim = relay_attempt(&id, mode, "");
        seed(&dir, &[claim.clone()], super::EVENTS_KEEP + 5);

        let said = trim(&dir);

        assert!(
            journal(&dir).starts_with(&format!("{claim}\n")),
            "{mode}: the claim is still the head"
        );
        let found = relay::claimed(&events(&dir), &id, SID).expect("one claim reads");
        assert_eq!(found.outcome, None, "{mode}: no result is uncertain");
        assert_eq!(said, Some(notice(1)), "{mode}");
    }
}

#[test]
fn an_open_relayed_opening_survives_the_trim() {
    let root = root("relay-opening");
    let dir = session_at(&root, SESSION, SID);
    let id = tracked::request_id("ae", Timestamp::from_epoch(1_700_000_100), 4);
    let opening = relayed_console_ask(&id, "2026-09-01T10:00:00Z");
    seed(&dir, &[opening.clone()], super::EVENTS_KEEP + 5);

    let said = trim(&dir);

    assert!(journal(&dir).starts_with(&format!("{opening}\n")));
    assert_eq!(open_asks(&dir, SESSION), vec![id.clone()]);
    let rows = states(&dir, SESSION, SID);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, Status::Pending);
    assert_eq!(said, Some(notice(1)));
}

#[test]
fn a_closed_request_pair_may_go_as_a_unit() {
    for closer in ["reply", "cancel"] {
        let root = root(&format!("closed-pair-{closer}"));
        let dir = session_at(&root, SESSION, SID);
        let ask = opening("ask", "r-closed", "2026-09-01T10:00:00Z");
        let close = match closer {
            "reply" => record(
                "2026-09-01T10:01:00Z",
                "worker",
                "reply",
                "lead",
                "r-closed",
                r#","summary":"answer""#,
            ),
            _ => record(
                "2026-09-01T10:01:00Z",
                "lead",
                "cancel",
                "worker",
                "r-closed",
                r#","summary":"withdrawn""#,
            ),
        };
        seed(&dir, &[ask.clone(), close.clone()], super::EVENTS_KEEP + 5);

        let said = trim(&dir);

        let kept = journal(&dir);
        assert!(!kept.contains(ask.as_str()), "{closer}");
        assert!(!kept.contains(close.as_str()), "{closer}");
        assert_eq!(kept.lines().count(), super::EVENTS_KEEP, "{closer}");
        assert!(states(&dir, SESSION, SID).is_empty(), "{closer}");
        assert_eq!(said, None, "{closer}: nothing was held back");
    }
}

#[test]
fn a_state_pair_split_across_the_window_stays_with_its_retire() {
    let root = root("state-pair-retire");
    let dir = session_at(&root, SESSION, SID);
    let ask = routed_agent_ask("r-life", "2026-09-01T10:00:00Z", "worker.0");
    let retired = retire("worker.0", "2026-09-01T10:01:00Z");
    let accept = agent_accept("r-life", "2026-09-01T10:03:00Z", "worker.0");
    let mut text = line(&ask);
    text.push_str(&line(&retired));
    text.push_str(&filler(super::EVENTS_KEEP + 100));
    text.push_str(&line(&accept));
    text.push_str(&filler(50));
    write_text(&dir, &text);

    let said = trim(&dir);

    let kept = journal(&dir);
    assert!(
        kept.starts_with(&format!("{ask}\n{retired}\n")),
        "the opening and its pre-window retire stay"
    );
    let rows = states(&dir, SESSION, SID);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, Status::Retired);
    assert!(matches!(
        lifetime(&dir, "r-life"),
        Lifetime::Retired("target")
    ));
    assert_eq!(said, Some(notice(2)));
}

#[test]
fn a_pre_window_retire_stays_when_an_accept_is_in_the_window() {
    let root = root("console-retire");
    let dir = session_at(&root, SESSION, SID);
    let ask = routed_console_ask("r-acc", "2026-09-01T10:00:00Z");
    let retired = retire("main", "2026-09-01T10:01:00Z");
    let accept = console_accept("r-acc", "2026-09-01T10:03:00Z", PANE_SERVER);
    let mut text = line(&ask);
    text.push_str(&line(&retired));
    text.push_str(&filler(super::EVENTS_KEEP + 100));
    text.push_str(&line(&accept));
    text.push_str(&filler(50));
    write_text(&dir, &text);

    let said = trim(&dir);

    assert!(
        journal(&dir).starts_with(&format!("{ask}\n{retired}\n")),
        "the retire bars the acceptance row"
    );
    let observation = crate::board::Observation::default();
    let items = lane::fold(SESSION, &[], &events(&dir), &observation, 0, &|_| {
        lane::Body::OldCore
    })
    .items;
    assert!(
        !items.iter().any(|item| matches!(
            &item.kind,
            LaneKind::Accepted { id, .. } if id.as_str() == "r-acc"
        )),
        "a retired ask draws no acceptance row"
    );
    assert_eq!(said, Some(notice(2)));
}

#[test]
fn an_open_relayed_thread_keeps_its_follow_ups() {
    let root = root("open-thread");
    let dir = session_at(&root, SESSION, SID);
    let ask = relayed_console_ask("r-thread", "2026-09-01T10:00:00Z");
    let mut text = line(&ask);
    for at in 0..10 {
        let reply = console_reply(
            "r-thread",
            &format!("2026-09-01T10:01:{at:02}Z"),
            "follow-up",
            STALE_SERVER,
        );
        text.push_str(&line(&reply));
    }
    text.push_str(&filler(super::EVENTS_KEEP + 5));
    write_text(&dir, &text);

    let said = trim(&dir);

    let kept = journal(&dir);
    for at in 0..10 {
        let reply = console_reply(
            "r-thread",
            &format!("2026-09-01T10:01:{at:02}Z"),
            "follow-up",
            STALE_SERVER,
        );
        assert!(kept.contains(reply.as_str()), "reply {at} is held");
    }
    assert_eq!(open_asks(&dir, SESSION), vec!["r-thread".to_owned()]);
    assert_eq!(said, Some(notice(11)));
}

#[test]
fn a_closed_threads_extra_follow_ups_may_go() {
    let root = root("closed-thread");
    let dir = session_at(&root, SESSION, SID);
    let ask = routed_console_ask("r-closed-thread", "2026-09-01T10:00:00Z");
    let answer = console_reply(
        "r-closed-thread",
        "2026-09-01T10:01:00Z",
        "one",
        PANE_SERVER,
    );
    let first = console_reply(
        "r-closed-thread",
        "2026-09-01T10:02:00Z",
        "two",
        PANE_SERVER,
    );
    let second = console_reply(
        "r-closed-thread",
        "2026-09-01T10:03:00Z",
        "three",
        PANE_SERVER,
    );
    let late = console_reply(
        "r-closed-thread",
        "2026-09-01T10:04:00Z",
        "four",
        PANE_SERVER,
    );
    let mut text = line(&ask);
    text.push_str(&line(&answer));
    text.push_str(&line(&first));
    text.push_str(&line(&second));
    text.push_str(&filler(super::EVENTS_KEEP + 100));
    text.push_str(&line(&late));
    write_text(&dir, &text);

    let said = trim(&dir);

    let kept = journal(&dir);
    assert!(!kept.contains(ask.as_str()), "the closed state pair may go");
    assert!(!kept.contains(answer.as_str()));
    assert!(!kept.contains(first.as_str()));
    assert!(!kept.contains(second.as_str()));
    assert!(kept.contains(late.as_str()), "the window reply stays");
    let items = lane::thread_items(&events(&dir));
    assert!(
        !items
            .iter()
            .any(|item| matches!(&item.kind, LaneKind::Asked { .. } | LaneKind::Answer { .. })),
        "the closed thread leaves no answer row"
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(&item.kind, LaneKind::Unadmitted { .. })),
        "the window reply draws as unadmitted without its thread"
    );
    assert_eq!(said, None);
}

#[test]
fn a_dead_opening_without_a_close_is_kept_whatever_its_age() {
    let root = root("dead-open");
    let dir = session_at(&root, SESSION, SID);
    let ask = opening("ask", "r-dead", "2024-01-01T00:00:00Z");
    seed(&dir, &[ask.clone()], super::EVENTS_KEEP + 5);

    let said = trim(&dir);

    assert!(journal(&dir).starts_with(&format!("{ask}\n")));
    let rows = states(&dir, SESSION, SID);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, Status::Pending);
    assert_eq!(
        said,
        Some(notice(1)),
        "no age rule: the cap alone bounds it"
    );
}

#[test]
fn the_cap_keeps_the_newest_and_counts_the_oldest_dropped() {
    let root = root("cap-units");
    let dir = session_at(&root, SESSION, SID);
    let count = super::EVENTS_HOLD_MAX + 10;
    let mut firsts = Vec::new();
    for index in 0..count {
        let id = format!("r{index:04}");
        let ts = format!("2026-09-01T10:{:02}:00Z", index % 60);
        firsts.push(opening("ask", &id, &ts));
    }
    seed(&dir, &firsts, super::EVENTS_KEEP + 5);

    let said = trim(&dir);

    let kept = journal(&dir);
    assert_eq!(
        kept.lines().count(),
        super::EVENTS_KEEP + super::EVENTS_HOLD_MAX
    );
    assert_eq!(kept.lines().next(), Some(firsts[10].as_str()));
    assert!(kept.contains(r#""ref":"r4009""#), "the newest survives");
    assert!(!kept.contains(r#""ref":"r0000""#), "the oldest goes first");
    assert!(!kept.contains(r#""ref":"r0009""#));
    let rows = states(&dir, SESSION, SID);
    assert_eq!(rows.len(), super::EVENTS_HOLD_MAX);
    assert_eq!(said, Some(capped(super::EVENTS_HOLD_MAX, 10)));
}

#[test]
fn the_cap_drops_follow_ups_and_deliveries_first() {
    let root = root("cap-priority");
    let dir = session_at(&root, SESSION, SID);
    let base = super::EVENTS_HOLD_MAX - 5;
    let mut text = String::new();
    for index in 0..base {
        let id = format!("r{index:04}");
        let ts = format!("2026-09-01T10:{:02}:00Z", index % 60);
        text.push_str(&line(&opening("ask", &id, &ts)));
    }
    let ask = relayed_console_ask("r-thread", "2026-09-01T10:30:00Z");
    text.push_str(&line(&ask));
    let first = console_reply("r-thread", "2026-09-01T10:31:00Z", "one", STALE_SERVER);
    text.push_str(&line(&first));
    let mut follow_ups = Vec::new();
    for at in 0..10 {
        let reply = console_reply(
            "r-thread",
            &format!("2026-09-01T10:32:{at:02}Z"),
            "follow-up",
            STALE_SERVER,
        );
        follow_ups.push(reply);
    }
    for at in 0..5 {
        text.push_str(&line(&follow_ups[at]));
    }
    let claim_id = tracked::request_id("ae", Timestamp::from_epoch(1_700_000_000), 21);
    let cited = tracked::request_id("ae", Timestamp::from_epoch(1_700_000_100), 22);
    let result = relay_result(&claim_id, "2026-09-01T10:33:00Z");
    text.push_str(&line(&result));
    for at in 5..10 {
        text.push_str(&line(&follow_ups[at]));
    }
    let cited_ask = opening("ask", &cited, "2026-09-01T10:34:00Z");
    text.push_str(&line(&cited_ask));
    let claim = relay_attempt(&claim_id, "bound", &cited);
    text.push_str(&line(&claim));
    text.push_str(&filler(super::EVENTS_KEEP + 5));
    write_text(&dir, &text);

    let said = trim(&dir);

    let kept = journal(&dir);
    assert!(kept.contains(ask.as_str()), "the open thread opening stays");
    assert!(kept.contains(first.as_str()), "the first reply stays");
    assert!(
        kept.contains(follow_ups[9].as_str()),
        "the newest follow-up stays"
    );
    for at in 0..9 {
        assert!(
            !kept.contains(follow_ups[at].as_str()),
            "follow-up {at} goes first"
        );
    }
    assert!(!kept.contains(result.as_str()), "the delivery goes first");
    assert!(kept.contains(cited_ask.as_str()), "the cited ask stays");
    assert!(kept.contains(claim.as_str()), "the claim stays");
    assert!(kept.contains(r#""ref":"r0000""#), "no whole unit drops");
    assert!(
        kept.contains(r#""ref":"r3994""#),
        "the newest base ask stays"
    );
    assert_eq!(
        kept.lines().count(),
        super::EVENTS_KEEP + super::EVENTS_HOLD_MAX
    );
    assert_eq!(said, Some(capped(super::EVENTS_HOLD_MAX, 10)));
}

#[test]
fn the_held_count_is_announced_once_and_only_when_it_is_nonzero() {
    let open_root = root("notice-open");
    let open_dir = session_at(&open_root, SESSION, SID);
    let ask = opening("ask", "r-1", "2026-09-01T10:00:00Z");
    let review = opening("review", "r-2", "2026-09-01T10:01:00Z");
    seed(&open_dir, &[ask, review], super::EVENTS_KEEP + 5);
    assert_eq!(trim(&open_dir), Some(notice(2)));

    let closed_root = root("notice-closed");
    let closed_dir = session_at(&closed_root, SESSION, SID);
    let closed_ask = opening("ask", "r-3", "2026-09-01T10:00:00Z");
    let closed_reply = record(
        "2026-09-01T10:01:00Z",
        "worker",
        "reply",
        "lead",
        "r-3",
        r#","summary":"answer""#,
    );
    seed(
        &closed_dir,
        &[closed_ask, closed_reply],
        super::EVENTS_KEEP + 5,
    );
    assert_eq!(trim(&closed_dir), None);

    let short_root = root("notice-short");
    let short_dir = session_at(&short_root, SESSION, SID);
    seed(
        &short_dir,
        &[opening("ask", "r-4", "2026-09-01T10:00:00Z")],
        0,
    );
    assert_eq!(trim(&short_dir), None, "no cut, no notice");

    let unreadable_root = root("notice-meta");
    let unreadable_dir = session_at(&unreadable_root, SESSION, SID);
    seed(
        &unreadable_dir,
        &[opening("ask", "r-5", "2026-09-01T10:00:00Z")],
        super::EVENTS_KEEP + 5,
    );
    let before = journal(&unreadable_dir);
    std::fs::rename(
        unreadable_dir.join("meta"),
        unreadable_dir.join("saved-meta"),
    )
    .expect("preserve meta");
    std::fs::create_dir(unreadable_dir.join("meta")).expect("unavailable meta node");
    assert_eq!(trim(&unreadable_dir), None);
    assert_eq!(
        journal(&unreadable_dir),
        before,
        "an unreadable meta skips the trim"
    );
}

#[test]
fn a_damaged_line_never_makes_the_trim_drop_more() {
    let clean = root("damage-clean");
    let clean_dir = session_at(&clean, SESSION, SID);
    let ask = opening("ask", "r-damage", "2026-09-01T10:00:00Z");
    seed(&clean_dir, &[ask.clone()], super::EVENTS_KEEP + 5);
    trim(&clean_dir);

    let damaged = root("damage-broken");
    let damaged_dir = session_at(&damaged, SESSION, SID);
    let torn = r#"{"ts":"2026-09-01T10:00:01Z","actor":"lead","action":"reply","ref":"r-damage""#;
    let mut text = line(&ask);
    text.push_str(&line(torn));
    text.push_str(&filler(super::EVENTS_KEEP + 5));
    write_text(&damaged_dir, &text);
    trim(&damaged_dir);

    assert_eq!(
        journal(&clean_dir),
        journal(&damaged_dir),
        "the damage is exactly as absent for state"
    );
    let rows = states(&damaged_dir, SESSION, SID);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].status,
        Status::Pending,
        "a torn reply closes nothing"
    );
}

#[test]
fn existing_carve_outs_survive_and_are_not_counted_twice() {
    let root = root("carve-outs");
    let dir = session_at(&root, SESSION, SID);
    let birth = concat!(
        r#"{"ts":"2026-11-01T10:00:00Z","actor":"lead","action":"worker-birth","#,
        r#""target":"scout","target_slot":"spawned.0","birth_v":1,"#,
        r#""birth":"22222222-2222-4222-8222-222222222222","birth_tool":"claude","#,
        r#""birth_model":"sonnet","birth_effort":"high","birth_profile":"x"}"#
    )
    .to_owned();
    let fact = concat!(
        r#"{"ts":"2026-11-01T10:00:01Z","actor":"watchdog","action":"worker-fact","#,
        r#""target":"scout","target_slot":"spawned.0","birth_v":1,"#,
        r#""birth":"22222222-2222-4222-8222-222222222222","fact":"brief-failed"}"#
    )
    .to_owned();
    let ask = opening("ask", "r-carve", "2026-09-01T10:00:00Z");
    let stop = format!(
        r#"{{"ts":"2026-09-01T11:00:00Z","actor":"human","action":"stop-result","summary":"{}"}}"#,
        crate::lifecycle::STOPPED_SUMMARY
    );
    seed(
        &dir,
        &[birth.clone(), fact.clone(), ask.clone(), stop.clone()],
        super::EVENTS_KEEP + 5,
    );

    let said = trim(&dir);

    assert!(journal(&dir).starts_with(&format!("{birth}\n{fact}\n{ask}\n{stop}\n")));
    assert!(crate::birth::durable_line(&birth));
    assert!(crate::birth::durable_line(&fact));
    assert!(crate::restore::pins_clean_stop(&stop));
    assert_eq!(
        said,
        Some(notice(1)),
        "only the open request is the new hold"
    );
}

#[test]
fn trimming_twice_is_trimming_once() {
    let root = root("idempotent");
    let dir = session_at(&root, SESSION, SID);
    let ask = opening("ask", "r-ask", "2026-09-01T10:00:00Z");
    let review = opening("review", "r-review", "2026-09-01T10:01:00Z");
    let chat = routed_console_ask("r-chat", "2026-09-01T10:02:00Z");
    let accept = console_accept("r-chat", "2026-09-01T10:03:00Z", PANE_SERVER);
    let claim = relay_attempt(
        &tracked::request_id("ae", Timestamp::from_epoch(1_700_000_000), 5),
        "interim",
        "",
    );
    let relayed = record(
        "2026-09-01T10:05:00Z",
        tracked::CONSOLE_SINK,
        "ask",
        "lead",
        &tracked::request_id("ae", Timestamp::from_epoch(1_700_000_100), 6),
        &format!(
            r#","target_slot":"main","target_session":"{SESSION}","target_session_id":"{SID}","target_session_uuid":"{SID}","relay_origin":"{ORIGIN}","relay_mode":"interim","summary":"task""#
        ),
    );
    let closed = opening("ask", "r-closed", "2026-09-01T10:06:00Z");
    let closed_reply = record(
        "2026-09-01T10:07:00Z",
        "worker",
        "reply",
        "lead",
        "r-closed",
        r#","summary":"answer""#,
    );
    let mut text = line(&ask);
    text.push_str(&line(&review));
    text.push_str(&line(&chat));
    text.push_str(&line(&accept));
    text.push_str(&line(&claim));
    text.push_str(&line(&relayed));
    text.push_str(&line(&closed));
    text.push_str(&line(&closed_reply));
    text.push_str(&filler(super::EVENTS_KEEP + 5));
    write_text(&dir, &text);

    let once = trim(&dir);
    let first_journal = journal(&dir);
    let twice = trim(&dir);
    let second_journal = journal(&dir);

    assert_eq!(
        first_journal, second_journal,
        "the second trim changes no byte"
    );
    assert_eq!(once, twice, "the same records are held back again");
    assert_eq!(once, Some(notice(6)));
}

#[test]
fn a_trim_that_cannot_publish_leaves_the_journal_alone() {
    let root = root("atomic-failure");
    let dir = session_at(&root, SESSION, SID);
    seed(
        &dir,
        &[opening("ask", "r-atomic", "2026-09-01T10:00:00Z")],
        super::EVENTS_KEEP + 5,
    );
    let before = journal(&dir);
    let temp = dir.join(format!(
        "{}.trim.{}",
        crate::store::EVENTS,
        std::process::id()
    ));
    std::fs::create_dir(&temp).expect("occupied staged sibling");

    let said = trim(&dir);

    assert_eq!(
        journal(&dir),
        before,
        "no in-place edit on a failed replacement"
    );
    assert_eq!(said, None, "a failed trim reports no hold");
}

#[test]
fn a_reader_holding_the_old_file_sees_a_whole_journal() {
    let root = root("atomic-rename");
    let dir = session_at(&root, SESSION, SID);
    let ask = opening("ask", "r-rename", "2026-09-01T10:00:00Z");
    seed(&dir, &[ask.clone()], super::EVENTS_KEEP + 5);
    let before = journal(&dir);
    let mut old = std::fs::File::open(dir.join("events.jsonl")).expect("old journal handle");

    let said = trim(&dir);

    let mut seen = String::new();
    old.read_to_string(&mut seen).expect("old journal reads");
    assert_eq!(
        seen, before,
        "the rename never edits the file a reader holds"
    );
    let after = journal(&dir);
    assert_ne!(after, before);
    assert!(after.starts_with(&format!("{ask}\n")));
    for row in after.lines() {
        Event::parse_line(row).expect("every published line is a whole record");
    }
    assert_eq!(said, Some(notice(1)));
}

#[test]
fn a_missing_opening_is_ignored_by_state_and_named_by_the_lane() {
    let root = root("missing-opening");
    let dir = session_at(&root, SESSION, SID);
    let reply = record(
        "2026-09-01T10:00:00Z",
        "lead",
        "reply",
        tracked::CONSOLE_SINK,
        "r-missing",
        r#","summary":"answer""#,
    );
    let cancel = record(
        "2026-09-01T10:01:00Z",
        tracked::CONSOLE_SINK,
        "cancel",
        "",
        "r-missing",
        r#","summary":"closed""#,
    );
    write_text(&dir, &format!("{}{}", line(&reply), line(&cancel)));

    assert!(
        states(&dir, SESSION, SID).is_empty(),
        "a close opens nothing"
    );
    assert!(open_asks(&dir, SESSION).is_empty());
    let items = lane::thread_items(&events(&dir));
    let why = items
        .iter()
        .find_map(|item| match &item.kind {
            LaneKind::Unadmitted { why, .. } => Some(why.clone()),
            _ => None,
        })
        .expect("the reply draws its refusal");
    assert_eq!(why, "no chat ask with this id in the journal");
    assert!(
        items
            .iter()
            .any(|item| matches!(&item.kind, LaneKind::Closed { .. })),
        "the console's own close still draws without an opening"
    );
    let claim = relay::Claim {
        target_session: "target".to_owned(),
        target_uuid: TARGET.to_owned(),
        target_slot: "main".to_owned(),
        text: "task".to_owned(),
        outcome: None,
        reason: None,
    };
    assert_eq!(
        relay::opening(&events(&dir), "r-missing", ORIGIN, &claim)
            .expect("a crash before the ask is not an error"),
        None
    );
}

#[test]
fn the_claim_error_names_the_trim_only_on_evidence() {
    let id = tracked::request_id("ae", Timestamp::from_epoch(1_700_000_000), 7);
    let line = record(
        "2023-11-14T23:00:00Z",
        "human",
        "memo",
        "",
        "",
        r#","summary":"kept""#,
    );
    let kept: Vec<Event> = (0..super::EVENTS_KEEP)
        .map(|_| Event::parse_line(&line).expect("fixture record"))
        .collect();

    let why = relay::claimed(&kept, &id, SID).expect_err("no claim");
    assert!(why.contains("not claimed exactly once here"), "{why}");
    assert!(why.contains("resume trim"), "{why}");
    assert!(why.contains("most likely removed an older claim"), "{why}");
    assert!(!why.contains('\n'), "one line: {why}");

    let small = [Event::parse_line(&line).expect("fixture record")];
    let why = relay::claimed(&small, &id, SID).expect_err("no claim");
    assert!(
        !why.contains("trim"),
        "a journal too short for a trim never blames one: {why}"
    );

    let empty: &[Event] = &[];
    let why = relay::claimed(empty, &id, SID).expect_err("no claim");
    assert!(!why.contains("trim"), "no evidence, no cause: {why}");

    let attempt = relay_attempt(&id, "interim", "");
    let twice = [
        Event::parse_line(&attempt).expect("fixture record"),
        Event::parse_line(&attempt).expect("fixture record"),
    ];
    let why = relay::claimed(&twice, &id, SID).expect_err("two claims");
    assert!(why.contains("2 relay-attempt records name it"), "{why}");
    assert!(!why.contains('\n'), "one line: {why}");
}

#[allow(
    clippy::too_many_lines,
    reason = "one fixture builds the whole bound-relay proof: two sessions, two bodies and the claim"
)]
#[test]
fn a_bound_relays_ingress_survives_a_trim_of_both_journals() {
    let root = root("verify-ingress");
    let dispatcher = session_at(&root, "dispatcher", ORIGIN);
    let target = session_at(&root, "target", TARGET);
    let cited = tracked::request_id("ae", Timestamp::from_epoch(1_700_000_000), 11);
    let id = tracked::request_id("ae", Timestamp::from_epoch(1_700_000_100), 12);
    let said = "2023-11-14T22:13:20Z";
    let words = "please push the release branch";
    let reply_cmd = format!("ae reply {cited} <your reply>");

    let cited_body = tracked::compose(
        Kind::Ask,
        &cited,
        tracked::CONSOLE_DISPLAY,
        words,
        &reply_cmd,
    );
    let cited_framed = deliver::framed_send(tracked::CONSOLE_DISPLAY, &cited_body);
    let cited_path =
        deliver::store_body(&dispatcher, &cited, "ask", &cited_framed).expect("cited body");
    let cited_line = format!(
        r#"{{"ts":"{said}","actor":"console:local","action":"ask","target":"lead","ref":"{cited}","target_session_id":"{ORIGIN}","body_file":"{}","summary":"owner words"}}"#,
        cited_path.display()
    );

    let parsed = relay::Parsed {
        target: "target:lead".to_owned(),
        owner: relay::Owner::Bound(cited.clone()),
        task: "carry this out".to_owned(),
        context: None,
    };
    let owner = relay::OwnerAsk {
        said: Timestamp::parse(said).expect("said instant"),
        text: words.to_owned(),
        origin: tracked::CONSOLE_SINK.to_owned(),
    };
    let sections = relay::sections(&parsed, Some(&owner));
    let relay_body = tracked::compose_relay(&id, &sections, &reply_cmd);
    let relay_framed = deliver::framed_send(tracked::ORCHESTRATOR_DISPLAY, &relay_body);
    let relay_path = deliver::store_body(&target, &id, "ask", &relay_framed).expect("relay body");
    let opening = format!(
        r#"{{"ts":"2023-11-14T23:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"{id}","target_slot":"main","target_session":"target","target_session_id":"{TARGET}","target_session_uuid":"{TARGET}","relay_origin":"{ORIGIN}","relay_mode":"bound","owner_input":"{cited}","body_file":"{}","summary":"carry this out"}}"#,
        relay_path.display()
    );
    let claim = format!(
        r#"{{"ts":"2023-11-14T22:59:00Z","actor":"lead","action":"relay-attempt","target":"target:lead","ref":"{id}","actor_slot":"main","actor_session":"dispatcher","actor_session_id":"{ORIGIN}","target_slot":"main","target_session":"target","target_session_id":"{TARGET}","relay_mode":"bound","owner_input":"{cited}","summary":"carry this out"}}"#
    );
    seed(&dispatcher, &[cited_line, claim], super::EVENTS_KEEP + 5);
    seed(&target, &[opening], super::EVENTS_KEEP + 5);

    let mut before = Vec::new();
    assert_eq!(
        crate::console::relay_verify::run(&target, &id, &mut before).expect("verify before trim"),
        0
    );
    assert!(
        String::from_utf8_lossy(&before).starts_with("owner ingress\n"),
        "{}",
        String::from_utf8_lossy(&before)
    );

    assert!(super::trim_notice_probe(&target).is_some());
    assert!(super::trim_notice_probe(&dispatcher).is_some());

    let mut after = Vec::new();
    assert_eq!(
        crate::console::relay_verify::run(&target, &id, &mut after).expect("verify after trim"),
        0
    );
    assert_eq!(after, before, "the trim changes no proof");
}
