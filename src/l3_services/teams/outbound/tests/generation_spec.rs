//! Outbound generation custody, missing/corrupt `outbound-gen`, two-phase
//! interrupted rebaseline refusal and retry recovery, mixed-generation cursor
//! and told refusal, late old resolve after same-target rebaseline, and
//! `Worker::open` proving digest and generation when finishing old row intents.

use std::fs;

use crate::teams::{
    CURSOR_FILE, OutboundError, OutboundNotice, Pumps, Resolution, TOLD_FILE, Worker, rebaseline,
};
use crate::telegram::routing::Seat;

use super::Crash;
use super::fixture::{
    ALPHA_SID, BASE_TIME, BETA_SID, FAKE_ACCOUNT, FakeGateway, FakeWorld, Scratch, ScriptedReply,
    append_chat, drain_passes, extract_nonce, make_session, reply_profile, reply_send,
    retain_strict, set_board,
};

#[test]
fn missing_or_corrupt_outbound_gen_with_progress_refuses_damaged() {
    let scratch = Scratch::new("gen-missing-corrupt");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![reply_send("row-1"), reply_send("d1-1")],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let world = FakeWorld::with_orch(&scratch.root);
    let orch = &world.sessions[0];

    append_chat(&orch.dir, BASE_TIME + 1, "lead", "initial row");
    set_board(
        &orch.dir,
        BASE_TIME + 2,
        "DECIDE\nD1 | Confirm? 1) Yes 2) No\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let first = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 5,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(first.delivered, 1);
    assert_eq!(first.decided, 1);
    drop(pumps);

    let gen_path = scratch.target_dir(&settings).join("outbound-gen");
    let saved_gen = fs::read_to_string(&gen_path).expect("outbound-gen created on progress");

    fs::remove_file(&gen_path).expect("remove outbound-gen");
    assert_eq!(
        Pumps::new(&scratch.state, &settings, BASE_TIME - 600).unwrap_err(),
        OutboundError::Damaged,
        "missing outbound-gen with progress must refuse Damaged"
    );

    fs::write(&gen_path, "not-a-generation\n").expect("corrupt outbound-gen");
    assert_eq!(
        Pumps::new(&scratch.state, &settings, BASE_TIME - 600).unwrap_err(),
        OutboundError::Damaged,
        "corrupt outbound-gen must refuse Damaged"
    );

    fs::write(&gen_path, saved_gen).expect("restore outbound-gen");
    assert!(Pumps::new(&scratch.state, &settings, BASE_TIME - 600).is_ok());
}

#[test]
fn interrupted_rebaseline_refuses_pumps_and_settle_until_retried() {
    let scratch = Scratch::new("interrupted-rebaseline");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    gw.push_send_for("alpha row", vec![reply_send("alpha-ok")]);
    gw.push_send_for("beta ambiguous", vec![ScriptedReply::DropAfterRead]);
    gw.push_send_for("D1", vec![reply_send("d1-ok")]);
    gw.push_send_for(
        "fresh post-rebaseline row",
        vec![reply_send("post-retry-row")],
    );

    let settings = scratch.settings_all(&gw.endpoint);
    let digest = settings.binding_digest();
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let beta = make_session(&scratch.root, "beta", BETA_SID, false);
    let world = FakeWorld::with_orch(&scratch.root);
    let orch = world.sessions[0].clone();
    let all_world = FakeWorld::with_sessions(
        vec![orch.clone(), alpha.clone(), beta.clone()],
        world.seat.clone(),
    );

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "alpha row");
    append_chat(&beta.dir, BASE_TIME + 2, "lead", "beta ambiguous");
    set_board(
        &orch.dir,
        BASE_TIME + 3,
        "DECIDE\nD1 | Existing? 1) Yes 2) No\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let _ = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 5,
        &all_world,
        &scratch.config_path(),
        6,
    );
    let beta_body = gw
        .sent_bodies()
        .into_iter()
        .find(|b| b.contains("beta ambiguous"))
        .expect("beta sent");
    let beta_nonce = extract_nonce(&beta_body).expect("beta nonce");
    drop(pumps);

    let target = scratch.target_dir(&settings);
    let generation_path = target.join("outbound-gen");
    let marker = target.join("rebaseline-pending");
    let before_gen = fs::read(&generation_path).expect("initial durable generation");
    let beta_cursor = beta.dir.join(CURSOR_FILE);
    // The journal remains readable. A directory obstructs the cursor publication.
    fs::remove_file(&beta_cursor).expect("remove beta cursor");
    fs::create_dir(&beta_cursor).expect("obstruct beta cursor write");
    let dirs = [alpha.dir.clone(), beta.dir];
    rebaseline(&scratch.state, &digest, &dirs, Some(&orch.dir))
        .expect_err("cursor write must fail");
    assert!(
        marker.is_file(),
        "partial rebaseline leaves its durable marker"
    );
    assert_ne!(
        fs::read(&generation_path).expect("bumped generation"),
        before_gen
    );

    fs::remove_dir(&beta_cursor).expect("clear obstruction without restoring cursor");
    // Remove the old told file so a generation mismatch alone cannot explain refusal.
    let told = scratch.state.join(TOLD_FILE);
    if told.exists() {
        fs::remove_file(told).expect("remove told file");
    }
    assert_eq!(
        Pumps::new(&scratch.state, &settings, BASE_TIME - 600).unwrap_err(),
        OutboundError::Damaged,
        "interrupted rebaseline must refuse even with progress files absent"
    );
    let _ = worker.resolve(&beta_nonce, Resolution::Sent("late-beta-id".to_owned()));
    assert!(
        !beta_cursor.exists(),
        "settle must not recreate absent cursor"
    );

    rebaseline(&scratch.state, &digest, &dirs, Some(&orch.dir))
        .expect("retry rebaseline completes");
    assert!(!marker.exists(), "successful retry clears marker");

    let mut pumps2 = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("pumps ok");
    append_chat(
        &alpha.dir,
        BASE_TIME + 20,
        "lead",
        "fresh post-rebaseline row",
    );
    let after = drain_passes(
        &mut pumps2,
        &mut worker,
        BASE_TIME + 25,
        &all_world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(after.delivered, 1, "post-rebaseline row delivers cleanly");
    assert_eq!(after.decided, 0, "pre-rebaseline D1 stays told");
}

#[test]
fn rebaseline_with_unreadable_orchestrator_journal_fails_io() {
    let scratch = Scratch::new("rebaseline-unreadable-orch");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    let settings = scratch.settings_all(&gw.endpoint);
    let world = FakeWorld::with_orch(&scratch.root);
    let orch = &world.sessions[0];
    let _worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    fs::create_dir(orch.dir.join("events.jsonl")).expect("obstruct journal read");
    assert_eq!(
        rebaseline(
            &scratch.state,
            &settings.binding_digest(),
            &[],
            Some(&orch.dir)
        ),
        Err(OutboundError::Io)
    );
}

#[test]
fn mixed_generation_cursor_and_told_file_refuse() {
    let scratch = Scratch::new("mixed-gen");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![reply_send("alpha-gen1"), reply_send("d1-gen1")],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let digest = settings.binding_digest();
    let world = FakeWorld::with_orch(&scratch.root);
    let orch = &world.sessions[0];

    append_chat(&orch.dir, BASE_TIME + 1, "lead", "gen1 row");
    set_board(
        &orch.dir,
        BASE_TIME + 2,
        "DECIDE\nD1 | Gen1? 1) Yes 2) No\n",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let _ = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 5,
        &world,
        &scratch.config_path(),
        4,
    );
    drop(pumps);

    let old_cursor = fs::read_to_string(orch.dir.join(CURSOR_FILE)).expect("gen1 cursor");
    let old_told = fs::read_to_string(scratch.state.join(TOLD_FILE)).expect("gen1 told");

    rebaseline(
        &scratch.state,
        &digest,
        std::slice::from_ref(&orch.dir),
        Some(&orch.dir),
    )
    .expect("rebaseline to gen2");
    let fresh_told = fs::read_to_string(scratch.state.join(TOLD_FILE)).expect("gen2 told");

    fs::write(scratch.state.join(TOLD_FILE), &old_told).expect("plant gen1 told");
    assert_eq!(
        Pumps::new(&scratch.state, &settings, BASE_TIME - 600).unwrap_err(),
        OutboundError::Damaged,
        "stale-generation told file must refuse Damaged"
    );

    fs::write(scratch.state.join(TOLD_FILE), &fresh_told).expect("restore gen2 told");
    fs::write(orch.dir.join(CURSOR_FILE), &old_cursor).expect("plant gen1 cursor");
    append_chat(
        &orch.dir,
        BASE_TIME + 20,
        "lead",
        "blocked by stale gen cursor",
    );

    let mut pumps2 = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p2");
    let pass = pumps2.pass(&mut worker, BASE_TIME + 25, &world, &scratch.config_path());
    assert_eq!(pass.delivered, 0);
    assert!(pass.notices.contains(&OutboundNotice::CursorRefused {
        session: "orch".to_owned()
    }));
}

#[test]
fn late_old_resolve_after_same_target_rebaseline_settles_nothing_and_adds_no_settled_line() {
    let scratch = Scratch::new("rebaseline-late-resolve");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![
            ScriptedReply::DropAfterRead,
            reply_send("post-rebaseline-r3"),
        ],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let digest = settings.binding_digest();
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "old-gen-r1");
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let _ = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    let old_nonce = extract_nonce(&gw.sent_bodies()[0]).expect("old nonce");
    drop(pumps);
    drop(worker);

    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "old-gen-r2");
    rebaseline(
        &scratch.state,
        &digest,
        std::slice::from_ref(&alpha.dir),
        None,
    )
    .expect("rebaseline");
    append_chat(&alpha.dir, BASE_TIME + 3, "lead", "new-gen-r3");
    assert!(retain_strict(&alpha.dir, 2), "retention produces new inode");

    let cursor_before = fs::read_to_string(alpha.dir.join(CURSOR_FILE)).expect("cursor before");
    let mut worker2 =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 10).expect("reopen w");
    worker2
        .resolve(&old_nonce, Resolution::Sent("old-r1-late-id".to_owned()))
        .expect("resolve old nonce");
    let cursor_after = fs::read_to_string(alpha.dir.join(CURSOR_FILE)).expect("cursor after");
    assert_eq!(
        cursor_before, cursor_after,
        "late old resolve after rebaseline must settle nothing and add no settled line"
    );

    let mut pumps2 = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("reopen p");
    let after = drain_passes(
        &mut pumps2,
        &mut worker2,
        BASE_TIME + 15,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(after.last_owed, 0);
    assert!(gw.sent_bodies().iter().any(|b| b.contains("new-gen-r3")));
}

#[test]
fn worker_open_finishing_old_sent_id_row_intent_proves_digest_and_generation_first() {
    let scratch = Scratch::new("open-finish-row-gen");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![reply_send("crashed-row-1")],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let digest = settings.binding_digest();
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "crashed-gen1-row");
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    worker.crash_at(Crash::SentId);
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let _ = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    assert_eq!(gw.sent_bodies().len(), 1);
    drop(pumps);
    drop(worker);

    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "post-crash-row2");
    rebaseline(
        &scratch.state,
        &digest,
        std::slice::from_ref(&alpha.dir),
        None,
    )
    .expect("rebaseline");
    let cursor_before = fs::read_to_string(alpha.dir.join(CURSOR_FILE)).expect("cursor before");

    let mut worker2 =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 10).expect("reopen w");
    let cursor_after = fs::read_to_string(alpha.dir.join(CURSOR_FILE)).expect("cursor after");
    assert_eq!(
        cursor_before, cursor_after,
        "Worker::open finishing old SentId row intent must not touch newer-generation cursor"
    );

    let mut pumps2 = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("reopen p");
    let quiet = pumps2.pass(&mut worker2, BASE_TIME + 15, &world, &scratch.config_path());
    assert_eq!(quiet.delivered, 0);
    assert_eq!(gw.sent_bodies().len(), 1, "no row sent after rebaseline");
}
