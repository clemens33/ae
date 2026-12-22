//! AT12 rows, 5000-char stored-body truncation, crash-before-checkpoint bound,
//! clean restart, tagged cursor authority, tag-before-first-send field proof,
//! guarded advance, no stale scan rollback, and AT19 redaction on real state.

use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::teams::{CURSOR_FILE, OutboundNotice, Pumps, Resolution, Worker};
use crate::telegram::routing::Seat;

use super::Crash;
use super::fixture::{
    ALPHA_SID, BASE_TIME, BETA_SID, FAKE_ACCOUNT, FAKE_CHANNEL, FAKE_KEY, FAKE_TEAM, FakeGateway,
    FakeWorld, OTHER_CHANNEL, Scratch, ScriptedReply, TRUNC_MARKER, append_chat,
    append_non_human_event, append_stored_console_reply, drain_passes, extract_nonce, make_session,
    reply_profile, reply_send, retain_strict, strip_nonce,
};

struct PreSendSnapshot {
    cursor_text: Option<String>,
    journal_ino: u64,
    intent_count: usize,
}

fn capture_pre_send(cursor_path: &Path, events_path: &Path, intents_dir: &Path) -> PreSendSnapshot {
    let intent_count = fs::read_dir(intents_dir).map_or(0, |entries| entries.flatten().count());
    PreSendSnapshot {
        cursor_text: fs::read_to_string(cursor_path).ok(),
        journal_ino: fs::metadata(events_path).expect("stat events.jsonl").ino(),
        intent_count,
    }
}

fn assert_cursor_header(text: &str, digest: &str, expected_ino: u64, expected_offset: u64) {
    let header = text.lines().next().expect("cursor header line");
    let tokens: Vec<&str> = header.split_whitespace().collect();
    let digest_idx = tokens
        .iter()
        .position(|tok| *tok == digest)
        .unwrap_or_else(|| panic!("cursor header missing binding digest `{digest}`: {header}"));
    // Interface fixed fact: line 1 carries tag, digest, generation, inode, offset, anchor hash.
    assert!(
        tokens.len() >= digest_idx + 4,
        "cursor header missing generation/inode/offset fields: {header}"
    );
    let generation: u64 = tokens[digest_idx + 1]
        .parse()
        .unwrap_or_else(|_| panic!("generation not integer in `{header}`"));
    let inode: u64 = tokens[digest_idx + 2]
        .parse()
        .unwrap_or_else(|_| panic!("inode not integer in `{header}`"));
    let offset: u64 = tokens[digest_idx + 3]
        .parse()
        .unwrap_or_else(|_| panic!("offset not integer in `{header}`"));
    assert!(generation >= 1, "generation must be >= 1: {header}");
    assert_eq!(inode, expected_ino, "cursor inode mismatch: {header}");
    assert_eq!(offset, expected_offset, "cursor offset mismatch: {header}");
}

#[test]
fn at12_one_row_one_post_filters_non_human_and_stale_and_restart_is_silent() {
    let scratch = Scratch::new("at12-basic");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![
            reply_send("row-id-1"),
            reply_send("row-id-2"),
            reply_send("row-id-3"),
        ],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME - 1200, "lead", "older than since");
    append_non_human_event(&alpha.dir, BASE_TIME + 1, "lead", "ask", "peer ask");
    append_chat(&alpha.dir, BASE_TIME + 2, "worker", "non-pair chatter");
    append_chat(&alpha.dir, BASE_TIME + 3, "lead", "first deliverable row");
    append_chat(
        &alpha.dir,
        BASE_TIME + 4,
        "colead",
        "second deliverable row",
    );

    let since = BASE_TIME - 600;
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, since).expect("open pumps");

    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 10,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(
        drained.delivered, 2,
        "one row = one post across bounded passes"
    );
    assert_eq!(drained.stale, 1, "record before since counted stale");
    assert!(drained.skipped >= 2, "non-human and non-pair rows skipped");
    assert_eq!(drained.last_owed, 0);

    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 2);
    assert!(extract_nonce(&sent[0]).is_some());
    assert!(
        strip_nonce(&sent[0])
            .expect("body 0")
            .contains("first deliverable row")
    );
    assert!(
        strip_nonce(&sent[1])
            .expect("body 1")
            .contains("second deliverable row")
    );

    // Clean restart sends no row twice.
    drop(pumps);
    drop(worker);
    let mut worker2 =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 20).expect("reopen w");
    let mut pumps2 = Pumps::new(&scratch.state, &settings, since).expect("reopen pumps");
    let quiet = pumps2.pass(&mut worker2, BASE_TIME + 25, &world, &scratch.config_path());
    assert_eq!(quiet.delivered, 0);
    assert_eq!(gw.sent_bodies().len(), 2, "restart sends no row twice");

    // A new row appended after restart delivers once.
    append_chat(&alpha.dir, BASE_TIME + 30, "lead", "third deliverable row");
    let third = drain_passes(
        &mut pumps2,
        &mut worker2,
        BASE_TIME + 35,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(third.delivered, 1);
    assert_eq!(gw.sent_bodies().len(), 3);
}

#[test]
fn at12_stored_body_row_over_4000_chars_is_cut_with_marker_and_never_split() {
    let scratch = Scratch::new("at12-trunc");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![
            reply_send("short-ctrl"),
            reply_send("trunc-ascii"),
            reply_send("trunc-utf8"),
        ],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    let short_body = "short reply control";
    let long_ascii = "x".repeat(5000);
    let long_utf8 = "é".repeat(5000);
    let p_short =
        append_stored_console_reply(&alpha.dir, BASE_TIME + 1, "lead", "ae-short-01", short_body);
    let p_ascii = append_stored_console_reply(
        &alpha.dir,
        BASE_TIME + 2,
        "lead",
        "ae-ascii-02",
        &long_ascii,
    );
    let p_utf8 =
        append_stored_console_reply(&alpha.dir, BASE_TIME + 3, "lead", "ae-utf8-03", &long_utf8);
    // Prove fixture body lengths exceed 4000 chars (not capped at 3500 like chat summaries).
    assert_eq!(
        fs::read_to_string(&p_short).expect("short").chars().count(),
        short_body.len()
    );
    assert_eq!(
        fs::read_to_string(&p_ascii).expect("ascii").chars().count(),
        5000
    );
    assert_eq!(
        fs::read_to_string(&p_utf8).expect("utf8").chars().count(),
        5000
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 10,
        &world,
        &scratch.config_path(),
        8,
    );
    assert_eq!(
        drained.delivered, 3,
        "short control plus two oversized rows, never split"
    );
    assert_eq!(drained.last_owed, 0);

    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 3, "never split into extra posts");
    let ctrl_body = strip_nonce(&sent[0]).expect("control body");
    assert!(ctrl_body.contains(short_body) && !ctrl_body.contains(TRUNC_MARKER));
    let max_with_marker = 4000 + TRUNC_MARKER.chars().count();
    for raw in &sent[1..] {
        let body = strip_nonce(raw).expect("prefixed body");
        assert!(body.ends_with(TRUNC_MARKER), "missing truncation marker");
        let count = body.chars().count();
        assert!(
            (3900..=max_with_marker).contains(&count),
            "cut length {count} out of expected 4000-char cut bounds"
        );
    }
}

#[test]
fn at12_crash_after_durable_created_id_settles_without_duplicate() {
    let scratch = Scratch::new("at12-crash");
    let gw = FakeGateway::by_tool(
        vec![
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
        ],
        vec![],
        vec![reply_send("crash-row-1"), reply_send("crash-row-2")],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "row-one-unique");
    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "row-two-unique");

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    worker.crash_at(Crash::SentId);
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    let _ = pumps.pass(&mut worker, BASE_TIME + 10, &world, &scratch.config_path());
    assert_eq!(
        gw.sent_bodies().len(),
        1,
        "first row sent before SentId crash"
    );
    drop(pumps);
    drop(worker);

    let mut revived =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 20).expect("reopen w");
    let mut pumps2 = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("reopen p");
    let after = drain_passes(
        &mut pumps2,
        &mut revived,
        BASE_TIME + 25,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(after.last_owed, 0);

    let sent = gw.sent_bodies();
    let row_one_count = sent
        .iter()
        .filter(|body| body.contains("row-one-unique"))
        .count();
    let row_two_count = sent
        .iter()
        .filter(|body| body.contains("row-two-unique"))
        .count();
    assert_eq!(
        row_one_count, 1,
        "durable created id settles without a second wire post"
    );
    assert_eq!(row_two_count, 1, "second row sent exactly once");

    drop(pumps2);
    drop(revived);
    let mut worker3 =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 30).expect("reopen 3");
    let mut pumps3 = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("reopen p3");
    let quiet = pumps3.pass(&mut worker3, BASE_TIME + 35, &world, &scratch.config_path());
    assert_eq!(quiet.delivered, 0);
    assert_eq!(
        gw.sent_bodies().len(),
        sent.len(),
        "no resend after clean restart"
    );
}

#[test]
fn cursor_untagged_corrupt_or_other_digest_refuses_without_sending() {
    let scratch = Scratch::new("cursor-refuse");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![reply_send("beta-ok-1"), reply_send("alpha-other-target")],
    );
    let settings_a = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let beta = make_session(&scratch.root, "beta", BETA_SID, false);
    let gamma = make_session(&scratch.root, "gamma", super::fixture::REUSED_SID, false);
    let world = FakeWorld::with_sessions(
        vec![alpha.clone(), beta.clone(), gamma.clone()],
        Seat::Vacant,
    );

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "alpha blocked");
    append_chat(&beta.dir, BASE_TIME + 2, "lead", "beta delivers");
    append_chat(&gamma.dir, BASE_TIME + 3, "lead", "gamma blocked");
    let inode = fs::metadata(alpha.dir.join("events.jsonl"))
        .expect("stat journal")
        .ino();
    crate::telegram::store_cursor(
        &alpha.dir.join(CURSOR_FILE),
        &crate::telegram::Cursor { inode, offset: 0 },
    )
    .expect("plant genuine untagged Telegram cursor");
    fs::write(gamma.dir.join(CURSOR_FILE), "not a cursor\n").expect("plant corrupt cursor");

    let mut worker =
        Worker::open(Scratch::client(&settings_a), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings_a, BASE_TIME - 600).expect("open pumps");
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 10,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(drained.delivered, 1, "valid sibling session still delivers");
    assert!(drained.notices.contains(&OutboundNotice::CursorRefused {
        session: "alpha".to_owned()
    }));
    assert!(drained.notices.contains(&OutboundNotice::CursorRefused {
        session: "gamma".to_owned()
    }));
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 1, "untagged and corrupt cursors send nothing");
    assert!(sent[0].contains("beta delivers"));

    // Digest mismatch: beta carries target-A cursor; open target-B state against beta.
    let other_scratch = Scratch::new("cursor-other-digest");
    other_scratch.write_target(FAKE_TEAM, OTHER_CHANNEL);
    let settings_b = other_scratch.settings_all(&gw.endpoint);
    append_chat(&beta.dir, BASE_TIME + 20, "lead", "beta second row");
    let mut worker_b = Worker::open(
        Scratch::client(&settings_b),
        &other_scratch.state,
        BASE_TIME + 20,
    )
    .expect("open worker b");
    let mut pumps_b =
        Pumps::new(&other_scratch.state, &settings_b, BASE_TIME - 600).expect("open pumps b");
    let world_b = FakeWorld::with_sessions(vec![beta], Seat::Vacant);
    let mismatch = pumps_b.pass(
        &mut worker_b,
        BASE_TIME + 25,
        &world_b,
        &other_scratch.config_path(),
    );
    assert_eq!(mismatch.delivered, 0, "digest mismatch sends nothing");
    assert!(mismatch.notices.contains(&OutboundNotice::CursorRefused {
        session: "beta".to_owned()
    }));

    assert_eq!(gw.sent_bodies().len(), 1, "other digest sends nothing");

    // AT19 redaction on real persisted state and notices.
    let dumped = format!(
        "{}\n{:?}\n{:?}",
        Scratch::collect_text_tree(&scratch.state),
        drained.notices,
        mismatch.notices
    );
    for secret in [
        FAKE_KEY,
        gw.endpoint.as_str(),
        FAKE_TEAM,
        FAKE_CHANNEL,
        OTHER_CHANNEL,
    ] {
        assert!(
            !dumped.contains(secret),
            "AT19 leak `{secret}` in persisted state/notices"
        );
    }
}

fn push_pre_send_hook(
    gw: &FakeGateway,
    cursor_path: &Path,
    events_path: &Path,
    intents_dir: &Path,
    created_id: &str,
) -> Arc<Mutex<Option<PreSendSnapshot>>> {
    let slot = Arc::new(Mutex::new(None));
    let capture = Arc::clone(&slot);
    let cursor = cursor_path.to_path_buf();
    let events = events_path.to_path_buf();
    let intents = intents_dir.to_path_buf();
    gw.push_send(ScriptedReply::WithHook {
        hook: Box::new(move || {
            *capture.lock().expect("lock") = Some(capture_pre_send(&cursor, &events, &intents));
        }),
        reply: Box::new(reply_send(created_id)),
    });
    slot
}

#[test]
fn tagged_cursor_and_intent_written_before_first_send_at_offset_zero_and_new_inode() {
    let scratch = Scratch::new("tag-before-send");
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let cursor_path = alpha.dir.join(CURSOR_FILE);
    let events_path = alpha.dir.join("events.jsonl");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    let settings = scratch.settings_all(&gw.endpoint);
    let digest = settings.binding_digest();
    let intents_dir = scratch.target_dir(&settings).join("intents");
    let sent_ids_path = scratch.target_dir(&settings).join("sent-ids");

    let first_snap = push_pre_send_hook(&gw, &cursor_path, &events_path, &intents_dir, "before-1");
    let second_snap = push_pre_send_hook(&gw, &cursor_path, &events_path, &intents_dir, "before-2");
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(
        &alpha.dir,
        BASE_TIME + 1,
        "lead",
        "first row at offset zero",
    );
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    assert_eq!(
        drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 5,
            &world,
            &scratch.config_path(),
            4
        )
        .delivered,
        1
    );
    let snap1 = first_snap.lock().expect("lock").take().expect("hook 1 ran");
    assert!(
        snap1.intent_count >= 1,
        "intent must be durable before send leaves"
    );
    assert_cursor_header(
        snap1
            .cursor_text
            .as_deref()
            .expect("cursor before first send"),
        &digest,
        snap1.journal_ino,
        0,
    );
    assert!(
        fs::read_to_string(&sent_ids_path)
            .expect("sent-ids")
            .contains("before-1")
    );

    append_chat(&alpha.dir, BASE_TIME + 6, "lead", "row on new inode");
    assert!(
        retain_strict(&alpha.dir, 1),
        "retention must rewrite onto a new inode"
    );
    assert_eq!(
        drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 10,
            &world,
            &scratch.config_path(),
            4
        )
        .delivered,
        1
    );
    let snap2 = second_snap
        .lock()
        .expect("lock")
        .take()
        .expect("hook 2 ran");
    assert_ne!(
        snap2.journal_ino, snap1.journal_ino,
        "retention produced a new inode"
    );
    assert!(
        snap2.intent_count >= 2,
        "second intent durable before second send"
    );
    assert_cursor_header(
        snap2
            .cursor_text
            .as_deref()
            .expect("cursor before new-inode send"),
        &digest,
        snap2.journal_ino,
        0,
    );
}

#[test]
fn guarded_advance_and_no_stale_scan_rollback_after_external_resolve() {
    let scratch = Scratch::new("guard-no-rollback");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![ScriptedReply::DropAfterRead, reply_send("row-2-created")],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "row-one-ambiguous");
    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "row-two-follows");

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");

    let pass1 = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    assert_eq!(pass1.delivered, 0);
    assert_eq!(pass1.owed, 1);
    let nonce1 = extract_nonce(&gw.sent_bodies()[0]).expect("nonce 1");

    worker
        .resolve(&nonce1, Resolution::Sent("row-1-created".to_owned()))
        .expect("resolve row 1");

    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 15,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(drained.delivered, 1, "only row 2 delivered after resolve");
    assert_eq!(drained.last_owed, 0);
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].contains("row-two-follows"));
}

#[test]
fn dialoganswer_targetless_watchdog_chat_reaches_the_owner_in_orchestrator_scope() {
    let scratch = Scratch::new("dialog-owner");
    let gateway = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![reply_send("dialog-owner-1")],
    );
    let settings = scratch.settings_orch(&gateway.endpoint, &[]);
    let world = FakeWorld::with_orch(&scratch.root);
    let source = &world.sessions[0];
    let episode = "dg-20261222T060000Z-00000001";
    let body = format!(
        "dialog stuck: orch lead pane %4 profile fake-codex cause unknown-3 frame 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef episode {episode} — no orchestrator can answer it; inspect: ae @orch peek lead; never type in that pane"
    );
    let line = crate::tracked::chat_line_for(
        crate::time::Timestamp::from_epoch(BASE_TIME + 1),
        "watchdog",
        "",
        episode,
        &body,
    );
    crate::store::open(&source.dir)
        .append_event(&line)
        .expect("owner row");
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 10,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(drained.delivered, 1, "one owner row becomes one Teams post");
    let sent = gateway.sent_bodies();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        strip_nonce(&sent[0]),
        Some(format!("[orch] watchdog\n{body}").as_str())
    );
    let pass = pumps.pass(&mut worker, BASE_TIME + 20, &world, &scratch.config_path());
    assert_eq!(pass.delivered, 0);
    assert_eq!(gateway.sent_bodies().len(), 1);
}
