//! Exact occurrence ownership, two byte-identical rows, reused directory with
//! new `session_id` (with updated canonical meta), resolve not-sent (present and
//! vanished), retention anchor resume, retention line-hash recovery, no-jump
//! ordered skip, and non-adjacent equal lines counting durable `ambiguous_rows`.

use std::fs;

use crate::store;
use crate::teams::{CURSOR_FILE, OutboundNotice, Pumps, Resolution, Worker};
use crate::telegram::routing::Seat;

use super::fixture::{
    ALPHA_SID, BASE_TIME, BETA_SID, FAKE_ACCOUNT, FakeGateway, FakeWorld, REUSED_SID, Scratch,
    ScriptedReply, append_chat, drain_passes, extract_nonce, make_session, reply_profile,
    reply_send, retain_strict, write_session_meta,
};

#[test]
fn unresolved_row_waits_on_its_session_while_other_sessions_progress() {
    let scratch = Scratch::new("wait-other-go");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    gw.push_send_for("alpha ambiguous", vec![ScriptedReply::DropAfterRead]);
    gw.push_send_for("beta first", vec![reply_send("beta-id-1")]);
    gw.push_send_for("beta second", vec![reply_send("beta-id-2")]);
    let settings = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let beta = make_session(&scratch.root, "beta", BETA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone(), beta.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "alpha ambiguous");
    append_chat(&beta.dir, BASE_TIME + 2, "lead", "beta first");

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");

    let first = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 5,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(first.delivered, 1, "beta delivers despite alpha ambiguity");
    assert_eq!(first.last_owed, 1, "alpha stays owed");

    append_chat(&beta.dir, BASE_TIME + 10, "lead", "beta second");
    let second = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 15,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(
        second.delivered, 1,
        "beta keeps progressing while alpha waits"
    );
    assert_eq!(second.last_owed, 1);
    assert!(second.notices.contains(&OutboundNotice::RowWaiting {
        session: "alpha".to_owned()
    }));
    assert_eq!(pumps.status().waiting_rows, 1);
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 3, "alpha row never resent while waiting");
    assert_eq!(
        sent.iter()
            .filter(|b| b.contains("alpha ambiguous"))
            .count(),
        1
    );
}

#[test]
fn two_identical_rows_are_two_owners_and_late_old_nonce_leaves_cursor() {
    let scratch = Scratch::new("two-ident-owners");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![
            ScriptedReply::DropAfterRead,
            reply_send("row1-retry-id"),
            reply_send("row2-id"),
        ],
    );
    let settings = scratch.settings_outbound_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "exact duplicate text");
    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "exact duplicate text");

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");

    let pass1 = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    assert_eq!(pass1.delivered, 0);
    assert_eq!(pass1.owed, 1);
    let old_nonce = extract_nonce(&gw.sent_bodies()[0]).expect("old nonce");

    let early = pumps.pass(
        &mut worker,
        BASE_TIME + 1800,
        &world,
        &scratch.config_path(),
    );
    assert_eq!(early.delivered, 0);
    assert_eq!(gw.sent_bodies().len(), 1);

    // After 1 hour in outbound-only mode: row 1 resends under a new nonce, settles, then row 2 posts.
    let after_hour = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 3606,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(
        after_hour.delivered, 2,
        "row 1 retry and row 2 both settle across bounded passes"
    );
    assert_eq!(after_hour.last_owed, 0);
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 3);
    let retry_nonce = extract_nonce(&sent[1]).expect("retry nonce");
    let second_nonce = extract_nonce(&sent[2]).expect("second nonce");
    assert_ne!(old_nonce, retry_nonce);
    assert_ne!(retry_nonce, second_nonce);

    // Late resolution of old_nonce must leave the cursor past row 2 (no rollback, no resend).
    let cursor_before = fs::read_to_string(alpha.dir.join(CURSOR_FILE)).expect("cursor before");
    worker
        .resolve(&old_nonce, Resolution::Sent("row1-late-id".to_owned()))
        .expect("resolve old nonce");
    let cursor_after = fs::read_to_string(alpha.dir.join(CURSOR_FILE)).expect("cursor after");
    assert_eq!(cursor_before, cursor_after, "late old nonce is a no-op");

    let quiet = pumps.pass(
        &mut worker,
        BASE_TIME + 3700,
        &world,
        &scratch.config_path(),
    );
    assert_eq!(quiet.delivered, 0);
    assert_eq!(gw.sent_bodies().len(), 3);
}

#[test]
fn reused_directory_with_new_session_id_is_a_different_row_owner() {
    let scratch = Scratch::new("reused-dir-owner");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![
            ScriptedReply::DropAfterRead,
            reply_send("new-incarnation-1"),
        ],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let mut alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "old incarnation row");

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");

    let world_old = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);
    let pass1 = pumps.pass(
        &mut worker,
        BASE_TIME + 5,
        &world_old,
        &scratch.config_path(),
    );
    assert_eq!(pass1.delivered, 0);
    assert_eq!(pass1.owed, 1);

    // Reachable new incarnation: update persisted meta to REUSED_SID and replace session ledger.
    write_session_meta(&alpha.dir, "alpha", REUSED_SID, false);
    alpha.session_id = REUSED_SID.to_owned();
    let world_new = FakeWorld::with_sessions(vec![alpha], Seat::Vacant);
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 15,
        &world_new,
        &scratch.config_path(),
        4,
    );
    assert_eq!(
        drained.delivered, 1,
        "new session_id at same dir/inode/offset is a distinct owner and must not wait"
    );
    assert!(
        !drained.notices.contains(&OutboundNotice::RowWaiting {
            session: "alpha".to_owned()
        }),
        "new incarnation must not report RowWaiting for prior session_id"
    );
    assert_eq!(gw.sent_bodies().len(), 2);
}

#[test]
fn resolve_not_sent_releases_owner_and_vanished_row_owes_nothing() {
    let scratch = Scratch::new("not-sent-present");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![
            ScriptedReply::DropAfterRead,
            reply_send("resent-after-notsent"),
        ],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);
    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "retry me on not-sent");

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    let _ = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    let first_nonce = extract_nonce(&gw.sent_bodies()[0]).expect("first nonce");

    worker
        .resolve(&first_nonce, Resolution::NotSent)
        .expect("resolve not-sent");
    let after = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 15,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(after.delivered, 1);
    let second_nonce = extract_nonce(&gw.sent_bodies()[1]).expect("second nonce");
    assert_ne!(
        first_nonce, second_nonce,
        "new nonce after resolve not-sent"
    );

    // Part B: row vanished in retention -> resolve NotSent leaves nothing owed for it.
    let scratch_v = Scratch::new("not-sent-vanished");
    let gw_v = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![ScriptedReply::DropAfterRead, reply_send("survivor-row-id")],
    );
    let settings_v = scratch_v.settings_all(&gw_v.endpoint);
    let beta = make_session(&scratch_v.root, "beta", BETA_SID, false);
    let world_v = FakeWorld::with_sessions(vec![beta.clone()], Seat::Vacant);
    append_chat(&beta.dir, BASE_TIME + 1, "lead", "vanished row");
    append_chat(&beta.dir, BASE_TIME + 2, "lead", "surviving row");

    let mut worker_v = Worker::open(Scratch::client(&settings_v), &scratch_v.state, BASE_TIME)
        .expect("open worker v");
    let mut pumps_v =
        Pumps::new(&scratch_v.state, &settings_v, BASE_TIME - 600).expect("open pumps v");
    let _ = pumps_v.pass(
        &mut worker_v,
        BASE_TIME + 5,
        &world_v,
        &scratch_v.config_path(),
    );
    let vanished_nonce = extract_nonce(&gw_v.sent_bodies()[0]).expect("vanished nonce");

    assert!(
        retain_strict(&beta.dir, 1),
        "retention must drop vanished row"
    );
    worker_v
        .resolve(&vanished_nonce, Resolution::NotSent)
        .expect("resolve vanished not-sent");

    let recovered = drain_passes(
        &mut pumps_v,
        &mut worker_v,
        BASE_TIME + 15,
        &world_v,
        &scratch_v.config_path(),
        4,
    );
    assert_eq!(recovered.delivered, 1, "only surviving row delivered");
    assert_eq!(recovered.last_owed, 0);
    assert_eq!(pumps_v.status().waiting_rows, 0);
    assert!(gw_v.sent_bodies()[1].contains("surviving row"));
}

#[test]
fn retention_anchor_resumes_cleanly_and_recovers_owed_owner_by_line_hash() {
    let scratch = Scratch::new("retain-anchor-and-owed");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![
            reply_send("r1-id"),
            reply_send("r2-id"),
            ScriptedReply::DropAfterRead,
            reply_send("r4-id"),
            reply_send("r5-id"),
        ],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "anchor-r1");
    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "anchor-r2");

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    let init = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 5,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(init.delivered, 2, "r1 and r2 delivered; anchor = r2");

    // Append r3, then retain [r2, r3] onto a new inode (anchor r2 has 1 hit -> resumes at r3).
    append_chat(&alpha.dir, BASE_TIME + 3, "lead", "owed-r3");
    assert!(
        retain_strict(&alpha.dir, 2),
        "retention 1 rewrites onto new inode"
    );

    let amb = pumps.pass(&mut worker, BASE_TIME + 10, &world, &scratch.config_path());
    assert_eq!(amb.delivered, 0);
    assert_eq!(
        gw.sent_bodies().len(),
        3,
        "r2 was not resent after anchor resume"
    );
    let nonce3 = extract_nonce(&gw.sent_bodies()[2]).expect("nonce3");

    append_chat(&alpha.dir, BASE_TIME + 4, "lead", "after-r4");
    append_chat(&alpha.dir, BASE_TIME + 5, "lead", "tail-r5");
    assert!(
        retain_strict(&alpha.dir, 3),
        "retention 2 keeps [owed-r3, after-r4, tail-r5]"
    );

    // While nonce3 is unresolved, r3 on the new inode matches by line hash and WAITS.
    let waiting = pumps.pass(&mut worker, BASE_TIME + 15, &world, &scratch.config_path());
    assert_eq!(
        waiting.delivered, 0,
        "owed r3 on new inode must wait, not resend"
    );
    assert_eq!(gw.sent_bodies().len(), 3);

    worker
        .resolve(&nonce3, Resolution::Sent("r3-id".to_owned()))
        .expect("resolve r3");
    let settled = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 25,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(settled.last_owed, 0);
    let sent = gw.sent_bodies();
    assert_eq!(sent.iter().filter(|b| b.contains("owed-r3")).count(), 1);
    assert_eq!(sent.iter().filter(|b| b.contains("after-r4")).count(), 1);
    assert_eq!(sent.iter().filter(|b| b.contains("tail-r5")).count(), 1);
}

#[test]
fn retention_late_settle_never_jumps_earlier_unmatched_row_and_skips_in_order() {
    let scratch = Scratch::new("retain-no-jump");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    gw.push_send_for(
        "held-earlier-row",
        vec![reply_send("prev-id-1"), reply_send("prev-id-2")],
    );
    gw.push_send_for("dropped-anchor-row", vec![reply_send("anchor-id")]);
    gw.push_send_for("owed-middle-row", vec![ScriptedReply::DropAfterRead]);
    gw.push_send_for("final-trailing-row", vec![reply_send("after-id")]);
    let settings = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "held-earlier-row");
    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "dropped-anchor-row");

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
            6
        )
        .delivered,
        2
    );

    append_chat(&alpha.dir, BASE_TIME + 3, "lead", "owed-middle-row");
    append_chat(&alpha.dir, BASE_TIME + 4, "lead", "final-trailing-row");
    let amb = pumps.pass(&mut worker, BASE_TIME + 10, &world, &scratch.config_path());
    assert_eq!(amb.delivered, 0);
    let middle_nonce = extract_nonce(&gw.sent_bodies()[2]).expect("middle nonce");

    let cut = store::open(&alpha.dir).retain_events_holding(
        2,
        |_| false,
        |dropped, _| {
            dropped
                .iter()
                .map(|line| line.contains("held-earlier-row"))
                .collect()
        },
    );
    assert!(cut, "retention must rewrite onto a new inode");

    let cursor_path = alpha.dir.join(CURSOR_FILE);
    let before = fs::read_to_string(&cursor_path).expect("cursor before late resolve");
    worker
        .resolve(&middle_nonce, Resolution::Sent("middle-id".to_owned()))
        .expect("resolve middle");
    let settled = fs::read_to_string(&cursor_path).expect("cursor after late resolve");
    assert_eq!(
        settled.lines().next(),
        before.lines().next(),
        "late settlement never advances or retags the cursor"
    );
    assert!(!before.lines().any(|line| line.starts_with("settled ")));
    assert!(settled.lines().any(|line| line.starts_with("settled ")));

    let after = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 20,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(after.last_owed, 0);
    let bodies = gw.sent_bodies();
    let after_sent = &bodies[3..];
    assert!(
        !after_sent
            .iter()
            .any(|body| body.contains("owed-middle-row"))
    );
    assert!(
        after_sent
            .last()
            .expect("trailing row posted")
            .contains("final-trailing-row")
    );
    // The already accepted earlier row may be remembered, or replayed before the tail.
    assert!((1..=2).contains(&after_sent.len()));
    if after_sent.len() == 2 {
        assert!(after_sent[0].contains("held-earlier-row"));
    }
    assert_eq!(after.delivered, after_sent.len());
}

#[test]
fn non_adjacent_equal_lines_do_not_skip_and_count_durable_ambiguous_rows() {
    let scratch = Scratch::new("non-adj-equal");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![
            reply_send("anchor-id"),
            ScriptedReply::DropAfterRead,
            reply_send("twin-dup-send"),
            reply_send("middle-sep-id"),
            reply_send("twin-second-id"),
        ],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);

    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "drop-me-anchor");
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

    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "twin-line-text");
    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "middle-separator");
    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "twin-line-text");

    let _ = pumps.pass(&mut worker, BASE_TIME + 10, &world, &scratch.config_path());
    let twin_nonce_0 = extract_nonce(&gw.sent_bodies()[1]).expect("initial twin nonce");

    assert!(
        retain_strict(&alpha.dir, 3),
        "retention drops anchor onto new inode"
    );
    worker
        .resolve(&twin_nonce_0, Resolution::Sent("twin-first-id".to_owned()))
        .expect("resolve twin");

    let after = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 20,
        &world,
        &scratch.config_path(),
        8,
    );
    assert_eq!(after.last_owed, 0);
    assert!(after.notices.contains(&OutboundNotice::RowAmbiguous {
        session: "alpha".to_owned()
    }));
    assert!(pumps.status().ambiguous_rows >= 1);

    // Both post-retention twin occurrences must be sent under distinct nonces (no skip, no drop).
    let after_sent = &gw.sent_bodies()[2..];
    assert_eq!(
        after_sent.len(),
        3,
        "both twins and separator sent post-retention"
    );
    assert!(
        after_sent[0].contains("twin-line-text"),
        "first twin sent (not skipped)"
    );
    assert!(
        after_sent[1].contains("middle-separator"),
        "separator delivered in order"
    );
    assert!(
        after_sent[2].contains("twin-line-text"),
        "second twin sent (never dropped)"
    );
    let nonce_a = extract_nonce(&after_sent[0]).expect("post-retention twin 1 nonce");
    let nonce_b = extract_nonce(&after_sent[2]).expect("post-retention twin 2 nonce");
    assert_ne!(
        nonce_a, nonce_b,
        "both post-retention twins use distinct nonces"
    );
    assert_ne!(nonce_a, twin_nonce_0);
    assert_ne!(nonce_b, twin_nonce_0);

    drop(pumps);
    let reopened = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("reopen pumps");
    assert!(
        reopened.status().ambiguous_rows >= 1,
        "ambiguous_rows durable across restart"
    );
}
