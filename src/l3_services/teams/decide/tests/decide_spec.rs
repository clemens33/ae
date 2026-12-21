//! AT13 DECIDE core lifecycle: fresh board first D1, restart idempotence,
//! remove and re-add, `~D1` silent, unexplained board, partial journal,
//! incarnation key space, and per-key `Waiting` with body-keyed scripted sends.

use std::fs;

use crate::teams::{OutboundNotice, Pumps, Resolution, Worker};

use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FakeGateway, FakeWorld, ORCH_SID_A, ORCH_SID_B, Scratch,
    ScriptedReply, clear_board, drain_passes, extract_nonce, reply_profile, reply_send, set_board,
    strip_nonce, write_unaudited_board_record,
};

#[test]
fn at13_first_d1_of_fresh_board_posts_once_and_restart_does_not_repeat() {
    let scratch = Scratch::new("at13-fresh");
    let gw = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![reply_send("d1-post-1")],
    );
    let settings = scratch.settings(&gw.endpoint);
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    set_board(
        world.orch_dir(),
        BASE_TIME + 1,
        "DECIDE\nD1 | Approve cutover? 1) Yes 2) No\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 5,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(drained.decided, 1, "first D1 on a fresh board must post");
    assert_eq!(pumps.status().decide_told, 1);

    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 1);
    let body = strip_nonce(&sent[0]).expect("prefixed DECIDE body");
    assert!(body.contains("D1") && body.contains("Approve cutover?"));

    drop(pumps);
    drop(worker);
    let mut worker2 =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 10).expect("reopen w");
    let mut pumps2 = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("reopen p");
    assert_eq!(pumps2.status().decide_told, 1);
    let pass2 = pumps2.pass(&mut worker2, BASE_TIME + 15, &world, &scratch.config_path());
    assert_eq!(pass2.decided, 0);
    assert_eq!(gw.sent_bodies().len(), 1);
}

#[test]
fn at13_removed_and_readded_d1_posts_again_while_changed_tilde_d1_posts_nothing() {
    let scratch = Scratch::new("at13-readd-change");
    let gw = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_send("d1-open-1"), reply_send("d1-open-2")],
    );
    let settings = scratch.settings(&gw.endpoint);
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    let dir = world.orch_dir();

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");

    set_board(
        dir,
        BASE_TIME + 1,
        "DECIDE\nD1 | First wording? 1) A 2) B\n",
    );
    assert_eq!(
        drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 2,
            &world,
            &scratch.config_path(),
            4
        )
        .decided,
        1
    );

    // `~D1` (in-place wording change): posts nothing in v1.
    set_board(
        dir,
        BASE_TIME + 5,
        "DECIDE\nD1 | Edited wording? 1) A 2) B\n",
    );
    assert_eq!(
        pumps
            .pass(&mut worker, BASE_TIME + 6, &world, &scratch.config_path())
            .decided,
        0,
        "~D1 must post nothing"
    );
    assert_eq!(gw.sent_bodies().len(), 1);

    // Remove D1 (empty board via deskstore::set), then re-add D1 -> new opening posts again.
    clear_board(dir, BASE_TIME + 10);
    assert_eq!(
        pumps
            .pass(&mut worker, BASE_TIME + 11, &world, &scratch.config_path())
            .decided,
        0
    );
    set_board(
        dir,
        BASE_TIME + 15,
        "DECIDE\nD1 | Reopened wording? 1) A 2) B\n",
    );
    assert_eq!(
        drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 16,
            &world,
            &scratch.config_path(),
            4
        )
        .decided,
        1,
        "removed and re-added D1 must post again"
    );
    assert_eq!(gw.sent_bodies().len(), 2);
}

#[test]
fn at13_unexplained_board_and_partial_journal_post_nothing_and_count_unexplained() {
    let scratch = Scratch::new("at13-unexplained");
    let gw = FakeGateway::new(vec![reply_profile(FAKE_ACCOUNT)], vec![]);
    let settings = scratch.settings(&gw.endpoint);
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    let dir = world.orch_dir();

    set_board(dir, BASE_TIME + 1, "DECIDE\nD1 | Audited? 1) Yes 2) No\n");
    write_unaudited_board_record(
        dir,
        BASE_TIME + 30,
        "DECIDE\nD1 | Unaudited edit? 1) Yes 2) No\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let pass = pumps.pass(&mut worker, BASE_TIME + 35, &world, &scratch.config_path());
    assert_eq!(pass.decided, 0, "unexplained board posts nothing");
    assert!(pass.notices.contains(&OutboundNotice::DecideUnexplained));
    assert!(pumps.status().decide_unexplained >= 1);
    assert!(gw.sent_bodies().is_empty());

    // Partial / corrupt journal with an otherwise valid board also posts nothing.
    let scratch_p = Scratch::new("at13-partial");
    let gw_p = FakeGateway::new(vec![reply_profile(FAKE_ACCOUNT)], vec![]);
    let settings_p = scratch_p.settings(&gw_p.endpoint);
    let world_p = FakeWorld::orch(&scratch_p.root, "orch", ORCH_SID_A);
    set_board(
        world_p.orch_dir(),
        BASE_TIME + 1,
        "DECIDE\nD1 | Partial journal? 1) Yes 2) No\n",
    );
    let events = fs::read_to_string(world_p.orch_dir().join("events.jsonl")).expect("read events");
    fs::write(
        world_p.orch_dir().join("events.jsonl"),
        format!("{events}{{\"broken\":"),
    )
    .expect("append partial");

    let mut worker_p =
        Worker::open(Scratch::client(&settings_p), &scratch_p.state, BASE_TIME).expect("open wp");
    let mut pumps_p = Pumps::new(&scratch_p.state, &settings_p, BASE_TIME - 600).expect("open pp");
    let pass_p = pumps_p.pass(
        &mut worker_p,
        BASE_TIME + 5,
        &world_p,
        &scratch_p.config_path(),
    );
    assert_eq!(pass_p.decided, 0, "partial journal posts nothing");
    assert!(gw_p.sent_bodies().is_empty());
}

#[test]
fn new_orchestrator_incarnation_starts_a_new_decide_key_space() {
    let scratch = Scratch::new("at13-incarnation");
    let gw = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_send("inc-a-d1"), reply_send("inc-b-d1")],
    );
    let settings = scratch.settings(&gw.endpoint);
    let world_a = FakeWorld::orch(&scratch.root, "orch-a", ORCH_SID_A);
    let world_b = FakeWorld::orch(&scratch.root, "orch-b", ORCH_SID_B);

    set_board(
        world_a.orch_dir(),
        BASE_TIME + 1,
        "DECIDE\nD1 | Same? 1) Yes 2) No\n",
    );
    set_board(
        world_b.orch_dir(),
        BASE_TIME + 1,
        "DECIDE\nD1 | Same? 1) Yes 2) No\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");

    assert_eq!(
        drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 5,
            &world_a,
            &scratch.config_path(),
            4
        )
        .decided,
        1
    );
    assert_eq!(
        drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 10,
            &world_b,
            &scratch.config_path(),
            4
        )
        .decided,
        1,
        "new orchestrator session_id starts a fresh DECIDE key space"
    );
    assert_eq!(gw.sent_bodies().len(), 2);
}

#[test]
fn per_key_waiting_lets_other_keys_progress_and_never_reposts_each_pass() {
    let scratch = Scratch::new("decide-per-key-wait");
    let gw = FakeGateway::new(vec![reply_profile(FAKE_ACCOUNT)], vec![]);
    // Body-keyed replies so D1/D2 iteration order is never overconstrained.
    gw.push_send_for(
        "Ambiguous first?",
        vec![ScriptedReply::DropAfterRead, reply_send("d1-after-notsent")],
    );
    gw.push_send_for("Progresses?", vec![reply_send("d2-ok")]);
    gw.push_send_for("Third?", vec![reply_send("d3-ok")]);

    let settings = scratch.settings(&gw.endpoint);
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    let dir = world.orch_dir();

    set_board(
        dir,
        BASE_TIME + 1,
        "DECIDE\nD1 | Ambiguous first? 1) Yes 2) No\nD2 | Progresses? 1) Yes 2) No\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");

    // Across bounded passes: D2 settles while D1 is attempted once and enters Waiting.
    let first = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 5,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(first.decided, 1, "D2 settles while D1 is ambiguous");
    let d1_sends: Vec<String> = gw
        .sent_bodies()
        .into_iter()
        .filter(|b| b.contains("D1") && b.contains("Ambiguous first?"))
        .collect();
    assert_eq!(d1_sends.len(), 1, "D1 attempted exactly once");
    assert!(
        gw.sent_bodies()
            .iter()
            .any(|b| b.contains("D2") && b.contains("Progresses?"))
    );
    let d1_nonce = extract_nonce(&d1_sends[0]).expect("explicit D1 nonce");

    // Repeated passes while D1 is Waiting must not repost D1.
    let _ = pumps.pass(&mut worker, BASE_TIME + 12, &world, &scratch.config_path());
    let _ = pumps.pass(&mut worker, BASE_TIME + 13, &world, &scratch.config_path());
    assert_eq!(gw.sent_bodies().len(), 2, "D1 never reposts each pass");

    // Add D3 while D1 waits -> D3 posts while D1 stays silent.
    set_board(
        dir,
        BASE_TIME + 15,
        "DECIDE\nD1 | Ambiguous first? 1) Yes 2) No\nD2 | Progresses? 1) Yes 2) No\nD3 | Third? 1) Yes 2) No\n",
    );
    let third = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 16,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(third.decided, 1, "D3 progresses while D1 waits");
    assert!(
        gw.sent_bodies()
            .iter()
            .any(|b| b.contains("D3") && b.contains("Third?"))
    );
    assert_eq!(
        gw.sent_bodies()
            .iter()
            .filter(|b| b.contains("Ambiguous first?"))
            .count(),
        1
    );

    // Resolve D1 NotSent -> D1 posts under a fresh nonce.
    worker
        .resolve(&d1_nonce, Resolution::NotSent)
        .expect("resolve not-sent");
    let fourth = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 25,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(fourth.decided, 1, "D1 posts once released by NotSent");
    let retry_body = gw
        .sent_bodies()
        .into_iter()
        .rev()
        .find(|b| b.contains("Ambiguous first?"))
        .expect("retried D1 body");
    let retry_nonce = extract_nonce(&retry_body).expect("retry nonce");
    assert_ne!(d1_nonce, retry_nonce);
}
