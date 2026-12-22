//! Acceptance of bounded stale logging and remembered identities across a scan.
//! All channel roots and identifiers are synthetic; the gateway and chat
//! effects are the only external fixtures.

use std::fs;
use std::os::unix::fs::MetadataExt;

use crate::json::{self, Value};
use crate::teams::{Notice, OpenError, Worker, parse_scan, render_scan};

use super::Crash;
use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FAKE_CHANNEL, FAKE_TEAM, FOREIGN_USER, FakeEffects, FakeGateway,
    FakeWorld, LIST_TOOL, Scratch, ScriptedReply, app_item, cursor_for, fnv64_hex, reply_list,
    reply_profile, reply_tool_error, root_item, with_field,
};

const OLD: i64 = BASE_TIME - 601;
const LOG_CAP: usize = 64 * 1024;

fn stale(id: &str) -> Value {
    root_item(id, OLD, FAKE_ACCOUNT, "too old to ask")
}

fn row(id: &str, epoch: i64) -> String {
    let value = Value::obj([
        ("id", Value::str(id)),
        ("created", Value::Num(epoch * 1_000_000)),
    ]);
    format!("{}\n", value.render())
}

fn read_scan(scratch: &Scratch) -> Value {
    let text = fs::read_to_string(scratch.state.join("scan")).expect("scan saved");
    json::parse(&text).expect("scan JSON")
}

fn seen_ids(scratch: &Scratch) -> Vec<String> {
    let text = fs::read_to_string(scratch.state.join("seen")).expect("seen saved");
    let mut ids: Vec<String> = text
        .lines()
        .map(|line| {
            json::parse(line)
                .expect("seen row")
                .get_str("id")
                .expect("seen id")
                .to_owned()
        })
        .collect();
    ids.sort();
    ids
}

fn seen_inode(scratch: &Scratch) -> u64 {
    fs::metadata(scratch.state.join("seen"))
        .expect("seen file")
        .ino()
}

fn open(scratch: &Scratch, gateway: &FakeGateway, started: i64) -> Worker {
    Worker::open(scratch.client(&gateway.endpoint), &scratch.state, started).expect("open worker")
}

fn gateway(lists: Vec<ScriptedReply>) -> FakeGateway {
    FakeGateway::by_tool(
        (0..5).map(|_| reply_profile(FAKE_ACCOUNT)).collect(),
        lists,
        vec![],
    )
}

#[test]
fn remembered_stale_and_ineligible_roots_survive_scans_and_revive_until_absent() {
    let scratch = Scratch::new("stale-remembered");
    let old = stale("old");
    let mixed = vec![
        old.clone(),
        old.clone(), // a duplicate id on the same page still logs once
        root_item("foreign", OLD, FOREIGN_USER, "foreign"),
        app_item("app", OLD, "application"),
    ];
    let mut with_new = mixed.clone();
    with_new.push(stale("new"));
    let gateway = gateway(vec![
        reply_list(mixed.clone(), false, None),
        reply_list(mixed.clone(), false, None),
        reply_list(mixed, false, None),
        reply_list(with_new, false, None),
        reply_list(vec![], false, None),
        reply_list(vec![old], false, None),
    ]);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let first = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert!(first.notices.contains(&Notice::Stale));
    assert_eq!(scratch.stale_text(), row("old", OLD));
    assert_eq!(seen_ids(&scratch), ["app", "foreign", "old"]);
    let inode = seen_inode(&scratch);

    let repeat = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert!(!repeat.notices.contains(&Notice::Stale));
    assert!(!repeat.notices.contains(&Notice::Foreign));
    assert!(!repeat.notices.contains(&Notice::Application));
    assert_eq!(scratch.stale_text(), row("old", OLD));
    assert_eq!(
        seen_inode(&scratch),
        inode,
        "unchanged seen file was rewritten"
    );
    drop(worker);

    let mut worker = open(&scratch, &gateway, BASE_TIME + 70);
    let revived = worker.cycle(BASE_TIME + 125, &world, &effects);
    assert!(!revived.notices.contains(&Notice::Stale));
    assert_eq!(seen_inode(&scratch), inode);
    assert_eq!(seen_ids(&scratch), ["app", "foreign", "old"]);
    assert_eq!(scratch.stale_text(), row("old", OLD));

    // Remembered stale ids alone did not prolong the stale notice episode.
    let new = worker.cycle(BASE_TIME + 185, &world, &effects);
    assert!(new.notices.contains(&Notice::Stale));
    assert_eq!(scratch.stale_text(), row("old", OLD) + &row("new", OLD));
    assert_eq!(seen_ids(&scratch), ["app", "foreign", "new", "old"]);
    worker.cycle(BASE_TIME + 245, &world, &effects);
    assert!(
        seen_ids(&scratch).is_empty(),
        "a complete empty window evicts old ids"
    );
    let returned = worker.cycle(BASE_TIME + 305, &world, &effects);
    assert!(returned.notices.contains(&Notice::Stale));
    assert_eq!(
        scratch.stale_text(),
        row("old", OLD) + &row("new", OLD) + &row("old", OLD)
    );
    assert_eq!(seen_ids(&scratch), ["old"]);
    assert!(effects.asks().is_empty());
    assert!(gateway.sent_bodies().is_empty());
}

#[test]
fn an_asked_root_that_ages_out_keeps_its_seen_id_while_still_listed() {
    let scratch = Scratch::new("stale-old-ledger");
    let ask = root_item("old-ask", BASE_TIME, FAKE_ACCOUNT, "one ask");
    let gateway = gateway(vec![
        reply_list(vec![ask.clone()], false, None),
        reply_list(vec![ask.clone()], false, None),
        reply_list(vec![ask.clone()], false, None),
        reply_list(vec![], false, None),
        reply_list(vec![ask], false, None),
    ]);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    assert_eq!(worker.cycle(BASE_TIME + 5, &world, &effects).asked, 1);
    let ledger = scratch.state.join("ingress").join(fnv64_hex("old-ask"));
    assert!(ledger.is_file());
    let inode = seen_inode(&scratch);
    drop(worker);

    let later = BASE_TIME + 3600;
    let mut worker = open(&scratch, &gateway, later);
    let aged = worker.cycle(later + 5, &world, &effects);
    assert!(!aged.notices.contains(&Notice::Stale));
    assert!(
        !ledger.exists(),
        "final ledger record below the floor is pruned"
    );
    assert_eq!(seen_ids(&scratch), ["old-ask"]);
    assert_eq!(
        seen_inode(&scratch),
        inode,
        "ledger pruning alone does not change seen"
    );
    worker.cycle(later + 65, &world, &effects);
    assert_eq!(seen_ids(&scratch), ["old-ask"]);
    assert!(scratch.stale_text().is_empty());
    worker.cycle(later + 125, &world, &effects);
    assert!(seen_ids(&scratch).is_empty());
    let returned = worker.cycle(later + 185, &world, &effects);
    assert!(returned.notices.contains(&Notice::Stale));
    assert_eq!(scratch.stale_text(), row("old-ask", BASE_TIME));
    assert_eq!(effects.asks().len(), 1);
    assert!(gateway.sent_bodies().is_empty());
}

#[test]
fn listed_prefix_survives_revive_and_final_page_checkpoint_before_eviction() {
    let scratch = Scratch::new("stale-mid-window");
    let a = stale("a");
    let b = stale("b");
    let cursor = cursor_for(FAKE_TEAM, FAKE_CHANNEL, "stale-p2");
    let gateway = gateway(vec![
        reply_list(vec![a.clone(), b.clone()], false, None),
        reply_list(vec![a.clone()], true, Some(&cursor)),
        reply_list(vec![], false, None),
        reply_list(vec![a, b], false, None),
    ]);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    worker.cycle(BASE_TIME + 5, &world, &effects);
    let original_log = row("a", OLD) + &row("b", OLD);
    assert_eq!(scratch.stale_text(), original_log);
    let inode = seen_inode(&scratch);
    worker.crash_at(Crash::PageCheckpointed);
    worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(
        read_scan(&scratch).get("listed"),
        Some(&Value::Arr(vec![Value::str("a")]))
    );
    assert_eq!(
        seen_ids(&scratch),
        ["a", "b"],
        "incomplete window proves no absence"
    );
    assert_eq!(seen_inode(&scratch), inode);
    drop(worker);

    let mut worker = open(&scratch, &gateway, BASE_TIME + 70);
    worker.crash_at(Crash::PageCheckpointed);
    worker.cycle(BASE_TIME + 125, &world, &effects);
    assert_eq!(gateway.list_cursors(), [None, None, Some(cursor)]);
    let checkpoint = read_scan(&scratch);
    assert_eq!(checkpoint.get("cursor"), Some(&Value::Null));
    assert_eq!(checkpoint.get("pages"), Some(&Value::Num(2)));
    assert_eq!(
        checkpoint.get("listed"),
        Some(&Value::Arr(vec![Value::str("a")]))
    );
    assert_eq!(seen_ids(&scratch), ["a", "b"]);
    assert_eq!(scratch.stale_text(), original_log);
    drop(worker);

    // Recovery completes the checkpointed window before the next page one.
    // b was absent from that window and must be disposed again; a was listed.
    let mut worker = open(&scratch, &gateway, BASE_TIME + 130);
    let resumed = worker.cycle(BASE_TIME + 185, &world, &effects);
    assert!(resumed.notices.contains(&Notice::Stale));
    assert_eq!(scratch.stale_text(), original_log + &row("b", OLD));
    assert_eq!(seen_ids(&scratch), ["a", "b"]);
    assert_eq!(read_scan(&scratch).get("listed"), Some(&Value::Arr(vec![])));
    assert!(effects.asks().is_empty());
}

#[test]
fn a_cursor_or_cut_restart_discards_the_abandoned_listed_prefix() {
    let failures = [
        reply_tool_error(LIST_TOOL, "invalid_argument expired cursor"),
        ScriptedReply::SseResult {
            text: "{\"items\":[{\"body\":\"clipped\n".to_owned(),
        },
    ];
    for failure in failures {
        let scratch = Scratch::new("stale-restart");
        let a = stale("a");
        let cursor = cursor_for(FAKE_TEAM, FAKE_CHANNEL, "stale-restart-p2");
        let gateway = gateway(vec![
            reply_list(vec![a.clone()], false, None),
            reply_list(vec![a.clone()], true, Some(&cursor)),
            failure,
            reply_list(vec![stale("b")], false, None),
            reply_list(vec![a], false, None),
        ]);
        let world = FakeWorld::with_orch(&scratch.root);
        let effects = FakeEffects::new();
        let mut worker = open(&scratch, &gateway, BASE_TIME);
        worker.cycle(BASE_TIME + 5, &world, &effects);
        worker.cycle(BASE_TIME + 65, &world, &effects);
        assert_eq!(gateway.list_cursors(), [None, None, Some(cursor), None]);
        assert_eq!(
            seen_ids(&scratch),
            ["b"],
            "abandoned prefix does not prove presence"
        );
        assert_eq!(scratch.stale_text(), row("a", OLD) + &row("b", OLD));
        worker.cycle(BASE_TIME + 125, &world, &effects);
        assert_eq!(
            scratch.stale_text(),
            row("a", OLD) + &row("b", OLD) + &row("a", OLD)
        );
        assert_eq!(seen_ids(&scratch), ["a"]);
        assert!(effects.asks().is_empty());
    }
}

fn cap_seed(bytes: usize) -> String {
    // One complete synthetic row with a multibyte id makes the byte count
    // exact without thousands of gateway calls or filesystem syncs.
    let payload = bytes - row("", OLD).len();
    let id = "é".repeat(payload / 2) + &"x".repeat(payload % 2);
    let text = row(&id, OLD);
    assert_eq!(text.len(), bytes);
    text
}

#[test]
fn stale_log_rotates_only_before_overflow_and_replaces_the_one_archive() {
    let scratch = Scratch::new("stale-cap");
    let gateway = gateway(vec![
        reply_list(vec![stale("exact")], false, None),
        reply_list(vec![stale("overflow")], false, None),
        reply_list(vec![stale("overflow")], false, None),
    ]);
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let active = scratch.state.join("stale-inbound.jsonl");
    let archive = scratch.state.join("stale-inbound.jsonl.1");
    let exact = row("exact", OLD);
    let seed = cap_seed(LOG_CAP - exact.len());
    let prior = row("previous-rotation", OLD);
    fs::write(&active, &seed).expect("seed nearly full active log");
    fs::write(&archive, &prior).expect("seed previous archive");
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();

    worker.cycle(BASE_TIME + 5, &world, &effects);
    let filled = seed + &exact;
    assert_eq!(fs::read_to_string(&active).expect("active"), filled);
    assert_eq!(fs::read_to_string(&archive).expect("archive"), prior);
    assert_eq!(filled.len(), LOG_CAP);
    worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(fs::read_to_string(&archive).expect("rotated"), filled);
    assert_eq!(
        fs::read_to_string(&active).expect("new active"),
        row("overflow", OLD)
    );
    assert!(!scratch.state.join("stale-inbound.jsonl.2").exists());
    drop(worker);

    let mut worker = open(&scratch, &gateway, BASE_TIME + 70);
    worker.cycle(BASE_TIME + 125, &world, &effects);
    assert_eq!(
        fs::read_to_string(&active).expect("active after revive"),
        row("overflow", OLD)
    );
    assert_eq!(
        fs::read_to_string(&archive).expect("archive after revive"),
        filled
    );
    assert!(effects.asks().is_empty());
}

#[test]
fn oversized_legacy_log_is_never_rotated_into_an_oversized_archive() {
    let scratch = Scratch::new("stale-oversize");
    let gateway = gateway(vec![reply_list(vec![stale("after-upgrade")], false, None)]);
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let active = scratch.state.join("stale-inbound.jsonl");
    let archive = scratch.state.join("stale-inbound.jsonl.1");
    fs::write(&active, cap_seed(LOG_CAP + 20)).expect("legacy oversized log");
    fs::write(&archive, cap_seed(LOG_CAP + 2)).expect("oversized previous archive");
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    worker.cycle(BASE_TIME + 5, &world, &effects);
    let new = fs::read_to_string(&active).expect("active");
    assert!(new.len() <= LOG_CAP);
    assert!(new.ends_with(&row("after-upgrade", OLD)));
    if archive.exists() {
        assert!(fs::read(&archive).expect("bounded archive").len() <= LOG_CAP);
    }
    assert!(!scratch.state.join("stale-inbound.jsonl.2").exists());
    assert_eq!(seen_ids(&scratch), ["after-upgrade"]);
}

fn legacy_checkpoint(continuation: Option<&str>, pages: i64, v94: bool) -> Value {
    let candidate = Value::obj([
        ("nonce", Value::str("abcdefgh-b")),
        ("ids", Value::Arr(vec![Value::str("old-candidate")])),
    ]);
    let checkpoint = Value::obj([
        ("scan", Value::Num(7)),
        ("cursor", continuation.map_or(Value::Null, Value::str)),
        ("pages", Value::Num(pages)),
        ("restart_used", Value::Bool(true)),
        ("candidates", Value::Arr(vec![candidate])),
        ("horizon", Value::Num(BASE_TIME - 600)),
        ("last_now", Value::Num(BASE_TIME + 5)),
        (
            "inflight",
            Value::Arr(vec![Value::str("inflight-identity")]),
        ),
        ("classes", Value::Arr(vec![Value::str("stale")])),
    ]);
    if v94 {
        let checkpoint = with_field(checkpoint, "top", Value::Num(5));
        with_field(checkpoint, "cut_restarts", Value::Num(1))
    } else {
        checkpoint
    }
}

fn checkpoint_text(checkpoint: &Value) -> String {
    format!("{}\n", checkpoint.render())
}

#[test]
fn legacy_v93_and_v94_partial_or_final_page_checkpoints_restart_the_same_window() {
    for v94 in [false, true] {
        for continuation in [None, Some(cursor_for(FAKE_TEAM, FAKE_CHANNEL, "legacy-p2"))] {
            let scratch = Scratch::new("stale-migrate");
            let gateway = gateway(vec![reply_list(vec![stale("retained")], false, None)]);
            drop(open(&scratch, &gateway, BASE_TIME));
            // No old schema can prove the identities listed on earlier pages.
            let old = legacy_checkpoint(continuation.as_deref(), 1, v94);
            let text = checkpoint_text(&old);
            let parsed = parse_scan(&text).expect("exact legacy checkpoint accepted");
            let canonical = render_scan(&parsed);
            let migrated = json::parse(&canonical).expect("canonical migrated checkpoint");
            for key in [
                "scan",
                "restart_used",
                "horizon",
                "last_now",
                "inflight",
                "classes",
            ] {
                assert_eq!(migrated.get(key), old.get(key), "{key}");
            }
            let (top, reductions) = if v94 { (5, 1) } else { (10, 0) };
            assert_eq!(migrated.get("top"), Some(&Value::Num(top)));
            assert_eq!(migrated.get("cut_restarts"), Some(&Value::Num(reductions)));
            assert_eq!(migrated.get("cursor"), Some(&Value::Null));
            assert_eq!(migrated.get("pages"), Some(&Value::Num(0)));
            assert_eq!(migrated.get("candidates"), Some(&Value::Arr(vec![])));
            assert_eq!(migrated.get("listed"), Some(&Value::Arr(vec![])));
            assert_eq!(parse_scan(&canonical).as_ref(), Some(&parsed));

            fs::write(scratch.state.join("scan"), text).expect("legacy scan on disk");
            fs::write(scratch.state.join("seen"), row("retained", OLD)).expect("legacy seen");
            let world = FakeWorld::with_orch(&scratch.root);
            let effects = FakeEffects::new();
            let mut worker = open(&scratch, &gateway, BASE_TIME);
            let cycle = worker.cycle(BASE_TIME + 65, &world, &effects);
            assert!(!cycle.notices.contains(&Notice::Stale));
            assert_eq!(gateway.list_cursors(), [None::<String>]);
            let requests = gateway.requests();
            let list = requests
                .iter()
                .find(|r| r.inner_tool() == Some(LIST_TOOL))
                .expect("list");
            assert_eq!(
                list.inner_args().expect("list args").get("top"),
                Some(&Value::Num(top))
            );
            assert_eq!(seen_ids(&scratch), ["retained"]);
            assert!(scratch.stale_text().is_empty());
            assert!(effects.asks().is_empty());
            let saved = read_scan(&scratch);
            assert_eq!(
                saved.get("scan"),
                Some(&Value::Num(8)),
                "one completed window"
            );
            assert_eq!(saved.get("listed"), Some(&Value::Arr(vec![])));
            assert_eq!(saved.get("top"), Some(&Value::Num(10)));
            assert_eq!(saved.get("cut_restarts"), Some(&Value::Num(0)));
        }
    }
}

#[test]
fn current_listed_checkpoint_has_one_canonical_shape_and_refuses_bad_ids() {
    let cursor = cursor_for(FAKE_TEAM, FAKE_CHANNEL, "canonical-p2");
    let old = legacy_checkpoint(Some(&cursor), 1, true);
    let checkpoint = with_field(
        old,
        "listed",
        Value::Arr(vec![Value::str("a"), Value::str("b")]),
    );
    let text = checkpoint_text(&checkpoint);
    let parsed = parse_scan(&text).expect("current checkpoint accepted");
    assert_eq!(render_scan(&parsed), text);
    let scratch = Scratch::new("stale-bad-listed");
    let gateway = gateway(vec![]);
    drop(open(&scratch, &gateway, BASE_TIME));
    for listed in [
        Value::Arr(vec![Value::str("a"), Value::str("a")]),
        Value::Arr(vec![Value::str("")]),
        Value::Arr(vec![Value::Num(1)]),
        Value::Null,
    ] {
        let bad = with_field(checkpoint.clone(), "listed", listed);
        let text = checkpoint_text(&bad);
        assert!(parse_scan(&text).is_none());
        fs::write(scratch.state.join("scan"), text).expect("write hostile scan");
        assert!(matches!(
            Worker::open(scratch.client(&gateway.endpoint), &scratch.state, BASE_TIME),
            Err(OpenError::Damaged)
        ));
        assert!(gateway.requests().is_empty());
    }
    let extra = with_field(checkpoint, "unknown", Value::Null);
    assert!(parse_scan(&checkpoint_text(&extra)).is_none());
}

#[test]
fn legacy_fresh_window_gains_empty_listed_without_resetting_other_fields() {
    for v94 in [false, true] {
        let legacy = legacy_checkpoint(None, 0, v94);
        let legacy = with_field(legacy, "candidates", Value::Arr(vec![]));
        let legacy = with_field(legacy, "inflight", Value::Arr(vec![]));
        let legacy = with_field(legacy, "classes", Value::Arr(vec![]));
        let legacy = with_field(legacy, "restart_used", Value::Bool(false));
        let parsed = parse_scan(&checkpoint_text(&legacy)).expect("legacy fresh window");
        let current = if v94 {
            legacy
        } else {
            with_field(
                with_field(legacy, "top", Value::Num(10)),
                "cut_restarts",
                Value::Num(0),
            )
        };
        let expected = with_field(current, "listed", Value::Arr(vec![]));
        assert_eq!(render_scan(&parsed), checkpoint_text(&expected));
    }
}

#[test]
fn a_single_oversized_stale_row_cannot_exceed_the_log_cap() {
    let scratch = Scratch::new("stale-one-huge-row");
    let oversized_id = "x".repeat(LOG_CAP);
    let gateway = gateway(vec![reply_list(vec![stale(&oversized_id)], false, None)]);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker = open(&scratch, &gateway, BASE_TIME);
    let cycle = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert!(cycle.notices.contains(&Notice::Stale));
    assert!(scratch.stale_text().len() <= LOG_CAP);
    let archive = scratch.state.join("stale-inbound.jsonl.1");
    if archive.exists() {
        assert!(fs::read(archive).expect("archive").len() <= LOG_CAP);
    }
    assert_eq!(seen_ids(&scratch), [oversized_id]);
    assert!(effects.asks().is_empty());
}

#[test]
fn stale_rotation_does_not_modify_a_log_symlink_referent() {
    for link_active in [false, true] {
        let scratch = Scratch::new("stale-log-link");
        let gateway = gateway(vec![reply_list(vec![stale("new-root")], false, None)]);
        let mut worker = open(&scratch, &gateway, BASE_TIME);
        let active = scratch.state.join("stale-inbound.jsonl");
        let archive = scratch.state.join("stale-inbound.jsonl.1");
        let outside = scratch.root.join("outside-log");
        let original = cap_seed(LOG_CAP);
        fs::write(&outside, &original).expect("synthetic referent");
        if link_active {
            std::os::unix::fs::symlink(&outside, &active).expect("active link");
        } else {
            fs::write(&active, &original).expect("full log");
            std::os::unix::fs::symlink(&outside, &archive).expect("archive link");
        }
        let world = FakeWorld::with_orch(&scratch.root);
        let effects = FakeEffects::new();
        worker.cycle(BASE_TIME + 5, &world, &effects);
        assert_eq!(fs::read_to_string(&outside).expect("referent"), original);
        assert!(effects.asks().is_empty());
    }
}
