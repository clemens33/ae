//! Real-retention DECIDE trim proof (E1, E2, per-opening rule, same-second
//! add-remove-add via real `deskstore::set`, decreasing audit timestamps via
//! real `deskstore::set`), told generation guard, same-second opening after
//! rebaseline, and `Worker::open` finishing old `SentId` DECIDE intents.

use std::fs;

use crate::teams::{OutboundNotice, Pumps, Resolution, Worker, rebaseline};

use super::Crash;
use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FakeGateway, FakeWorld, ORCH_SID_A, Scratch, ScriptedReply,
    clear_board, drain_passes, extract_nonce, reply_profile, reply_send, retain_strict, set_board,
};

#[test]
fn real_retention_e1_missing_add_silences_oldest_second_and_posts_later_second() {
    let scratch = Scratch::new("trim-e1");
    let gw = FakeGateway::new(vec![reply_profile(FAKE_ACCOUNT)], vec![reply_send("d3-ok")]);
    let settings = scratch.settings(&gw.endpoint);
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    let dir = world.orch_dir();

    set_board(dir, BASE_TIME + 1, "DECIDE\nD1 | Oldest item? 1) A 2) B\n");
    set_board(
        dir,
        BASE_TIME + 10,
        "DECIDE\nD1 | Oldest item? 1) A 2) B\nD2 | Boundary item? 1) A 2) B\n",
    );
    set_board(
        dir,
        BASE_TIME + 20,
        "DECIDE\nD1 | Oldest item? 1) A 2) B\nD2 | Boundary item? 1) A 2) B\nD3 | Later item? 1) A 2) B\n",
    );

    assert!(
        retain_strict(dir, 2),
        "retention must drop +D1 and rewrite journal"
    );
    let retained = fs::read_to_string(dir.join("events.jsonl")).expect("read retained");
    let lines: Vec<&str> = retained.lines().collect();
    assert_eq!(lines.len(), 2, "exactly two retained desk audits remain");
    assert!(
        lines[0].contains("+D2") && !retained.contains("+D1"),
        "E1 evidence present"
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 25).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 30,
        &world,
        &scratch.config_path(),
        4,
    );

    assert_eq!(
        drained.decided, 1,
        "only D3 (later than oldest retained second) posts"
    );
    assert!(drained.notices.contains(&OutboundNotice::DecideAmbiguous));
    assert!(pumps.status().decide_ambiguous >= 1);
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("D3") && !sent[0].contains("D1") && !sent[0].contains("D2"));
}

#[test]
fn real_retention_e2_oldest_remove_silences_oldest_second_and_posts_later_second() {
    let scratch = Scratch::new("trim-e2");
    let gw = FakeGateway::new(vec![reply_profile(FAKE_ACCOUNT)], vec![reply_send("d3-ok")]);
    let settings = scratch.settings(&gw.endpoint);
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    let dir = world.orch_dir();

    set_board(dir, BASE_TIME + 1, "DECIDE\nD1 | Gone later? 1) A 2) B\n");
    set_board(
        dir,
        BASE_TIME + 10,
        "DECIDE\nD2 | Boundary item? 1) A 2) B\n",
    );
    set_board(
        dir,
        BASE_TIME + 20,
        "DECIDE\nD2 | Boundary item? 1) A 2) B\nD3 | Later item? 1) A 2) B\n",
    );

    assert!(
        retain_strict(dir, 2),
        "retention must drop +D1 and leave -D1 +D2 oldest"
    );
    let retained = fs::read_to_string(dir.join("events.jsonl")).expect("read retained");
    let lines: Vec<&str> = retained.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].contains("-D1") && lines[0].contains("+D2"),
        "E2 oldest remove present"
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 25).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 30,
        &world,
        &scratch.config_path(),
        4,
    );

    assert_eq!(
        drained.decided, 1,
        "D3 later than oldest retained second posts under E2"
    );
    assert!(drained.notices.contains(&OutboundNotice::DecideAmbiguous));
    assert!(pumps.status().decide_ambiguous >= 1);
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("D3") && !sent[0].contains("D2"));
}

#[test]
fn same_second_add_remove_add_posts_without_trim_and_collapses_under_real_retention() {
    // Part A: real deskstore::set +D1, clear_board (-D1), +D1 in the same second T+5.
    let scratch = Scratch::new("same-sec-no-trim");
    let gw = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_send("ord-0"), reply_send("ord-1")],
    );
    let settings = scratch.settings(&gw.endpoint);
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    let dir = world.orch_dir();

    set_board(
        dir,
        BASE_TIME + 5,
        "DECIDE\nD1 | Same second? 1) Yes 2) No\n",
    );
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    assert_eq!(
        drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 6,
            &world,
            &scratch.config_path(),
            4
        )
        .decided,
        1
    );

    clear_board(dir, BASE_TIME + 5);
    set_board(
        dir,
        BASE_TIME + 5,
        "DECIDE\nD1 | Same second? 1) Yes 2) No\n",
    );
    assert_eq!(
        drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 7,
            &world,
            &scratch.config_path(),
            4
        )
        .decided,
        1,
        "ordinal 1 in the same second posts again when history is whole"
    );

    // Part B: real retention drops the first `+D1`, collapsing ordinal 1 -> 0 with `-D1` oldest (E2).
    let scratch_t = Scratch::new("same-sec-trimmed");
    let gw_t = FakeGateway::new(vec![reply_profile(FAKE_ACCOUNT)], vec![]);
    let settings_t = scratch_t.settings(&gw_t.endpoint);
    let world_t = FakeWorld::orch(&scratch_t.root, "orch", ORCH_SID_A);
    let dir_t = world_t.orch_dir();

    set_board(
        dir_t,
        BASE_TIME + 5,
        "DECIDE\nD1 | Collapsed? 1) Yes 2) No\n",
    );
    clear_board(dir_t, BASE_TIME + 5);
    set_board(
        dir_t,
        BASE_TIME + 5,
        "DECIDE\nD1 | Collapsed? 1) Yes 2) No\n",
    );
    assert!(retain_strict(dir_t, 2), "retention must drop first +D1");
    let retained = fs::read_to_string(dir_t.join("events.jsonl")).expect("read trimmed");
    let lines: Vec<&str> = retained.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].contains("-D1"),
        "oldest retained audit is -D1 (E2)"
    );

    let mut worker_t =
        Worker::open(Scratch::client(&settings_t), &scratch_t.state, BASE_TIME).expect("open wt");
    let mut pumps_t = Pumps::new(&scratch_t.state, &settings_t, BASE_TIME - 600).expect("open pt");
    let collapsed = pumps_t.pass(
        &mut worker_t,
        BASE_TIME + 10,
        &world_t,
        &scratch_t.config_path(),
    );
    assert_eq!(
        collapsed.decided, 0,
        "collapsed same-second opening must stay silent"
    );
    assert!(collapsed.notices.contains(&OutboundNotice::DecideAmbiguous));
    assert!(pumps_t.status().decide_ambiguous >= 1);
    assert!(gw_t.sent_bodies().is_empty());
}

#[test]
fn decreasing_retained_audit_timestamps_post_nothing_and_count_ambiguous() {
    let scratch = Scratch::new("decreasing-ts");
    let gw = FakeGateway::new(vec![reply_profile(FAKE_ACCOUNT)], vec![]);
    let settings = scratch.settings(&gw.endpoint);
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    let dir = world.orch_dir();

    // Real deskstore::set with clock regression: T+20 then T+10 (board remains explained by T+10).
    set_board(
        dir,
        BASE_TIME + 20,
        "DECIDE\nD1 | Earlier line? 1) A 2) B\n",
    );
    set_board(
        dir,
        BASE_TIME + 10,
        "DECIDE\nD1 | Earlier line? 1) A 2) B\nD2 | Regressed clock? 1) A 2) B\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let pass = pumps.pass(&mut worker, BASE_TIME + 25, &world, &scratch.config_path());
    assert_eq!(
        pass.decided, 0,
        "decreasing audit timestamps must post nothing"
    );
    assert!(pass.notices.contains(&OutboundNotice::DecideAmbiguous));
    assert!(pumps.status().decide_ambiguous >= 1);
    assert!(gw.sent_bodies().is_empty());
}

#[test]
fn stale_old_nonce_after_told_generation_change_settles_nothing() {
    let scratch = Scratch::new("stale-told-gen");
    let gw = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![ScriptedReply::DropAfterRead, reply_send("d1-gen2-post")],
    );
    let settings = scratch.settings(&gw.endpoint);
    let digest = settings.binding_digest();
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    set_board(
        world.orch_dir(),
        BASE_TIME + 1,
        "DECIDE\nD1 | Stale gen? 1) Yes 2) No\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let _ = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    let gen1_nonce = extract_nonce(&gw.sent_bodies()[0]).expect("gen1 nonce");
    drop(pumps);

    rebaseline(
        &scratch.state,
        &digest,
        &[world.orch_dir().to_path_buf()],
        None,
    )
    .expect("rebaseline empty told");

    worker
        .resolve(&gen1_nonce, Resolution::Sent("d1-gen1-late".to_owned()))
        .expect("resolve gen1 nonce");

    let mut pumps2 = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p2");
    assert_eq!(
        pumps2.status().decide_told,
        0,
        "stale gen-1 resolve added nothing"
    );
    let drained = drain_passes(
        &mut pumps2,
        &mut worker,
        BASE_TIME + 15,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(drained.decided, 1, "D1 still posts under gen 2");
}

#[test]
fn same_second_decide_opening_after_rebaseline_still_posts_while_prior_stays_told() {
    let scratch = Scratch::new("same-sec-rebaseline");
    let gw = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_send("d2-post")],
    );
    let settings = scratch.settings(&gw.endpoint);
    let digest = settings.binding_digest();
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    let dir = world.orch_dir();

    set_board(
        dir,
        BASE_TIME + 10,
        "DECIDE\nD1 | Pre-rebaseline? 1) A 2) B\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    rebaseline(&scratch.state, &digest, &[dir.to_path_buf()], Some(dir))
        .expect("rebaseline records D1 from canonical meta + journal");

    // Real deskstore::set in the EXACT SAME SECOND (BASE_TIME + 10) after rebaseline.
    set_board(
        dir,
        BASE_TIME + 10,
        "DECIDE\nD1 | Pre-rebaseline? 1) A 2) B\nD2 | Post-rebaseline? 1) A 2) B\n",
    );

    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 12,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(
        drained.decided, 1,
        "same-second D2 created after rebaseline must post"
    );
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("D2") && !sent[0].contains("D1"));
}

#[test]
fn worker_open_finishing_old_sent_id_decide_intent_proves_digest_and_generation_first() {
    let scratch = Scratch::new("open-finish-decide-gen");
    let gw = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![reply_send("d1-crashed"), reply_send("d1-gen2")],
    );
    let settings = scratch.settings(&gw.endpoint);
    let digest = settings.binding_digest();
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    set_board(
        world.orch_dir(),
        BASE_TIME + 1,
        "DECIDE\nD1 | Crash gen1? 1) Yes 2) No\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    worker.crash_at(Crash::SentId);
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let _ = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    assert_eq!(gw.sent_bodies().len(), 1);
    drop(pumps);
    drop(worker);

    rebaseline(
        &scratch.state,
        &digest,
        &[world.orch_dir().to_path_buf()],
        None,
    )
    .expect("rebaseline");

    let mut worker2 =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 10).expect("reopen w");
    let mut pumps2 = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("reopen p");
    assert_eq!(
        pumps2.status().decide_told,
        0,
        "Worker::open must not settle gen-1 SentId DECIDE intent into gen-2 told set"
    );
    let drained = drain_passes(
        &mut pumps2,
        &mut worker2,
        BASE_TIME + 15,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(drained.decided, 1, "D1 posts freshly under gen 2");
}
