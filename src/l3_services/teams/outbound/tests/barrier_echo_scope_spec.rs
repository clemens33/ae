//! T3 barrier (send halt, auth halt, target halt, rate not-before, sent-ids
//! file write failure), echo rebuild from `Worker::carried()` with real strict
//! journal sensors, fail-closed scope on vacant/unproven orchestrator seat, and
//! `next_due` observables.

use std::fs;
use std::time::Duration;

use crate::teams::{Halt, OutboundNotice, Pumps, Resolution, Worker, journal_replayed};
use crate::telegram::routing::Seat;
use crate::time::Timestamp;
use crate::tracked;

use super::Crash;
use super::fixture::{
    ALPHA_SID, BASE_TIME, BETA_SID, FAKE_ACCOUNT, FakeGateway, FakeWorld, ORCH_SID, REUSED_SID,
    RealSensorEffects, SEND_TOOL, Scratch, ScriptedReply, SubmitOutcome, append_chat,
    append_console_ask, append_console_reply, drain_passes, extract_nonce, fnv64, make_session,
    reply_401, reply_list, reply_plain_refusal, reply_profile, reply_send, reply_tool_error,
    root_item, set_board, write_session_meta,
};

fn drive_halt_case(
    tag: &str,
    trigger_reply: ScriptedReply,
    expected_halt: Option<Halt>,
    is_rate: bool,
) {
    let scratch = Scratch::new(tag);
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![
            reply_send("control-ok"),
            trigger_reply,
            reply_send("after-rate-row"),
            reply_send("after-rate-d1"),
        ],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let world = FakeWorld::with_orch(&scratch.root);
    let orch = &world.sessions[0];

    append_chat(&orch.dir, BASE_TIME + 1, "lead", "positive control row");
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    assert_eq!(
        drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 2,
            &world,
            &scratch.config_path(),
            3
        )
        .delivered,
        1,
        "{tag}: positive control must deliver"
    );

    append_chat(&orch.dir, BASE_TIME + 4, "lead", "trigger row");
    let trig = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    assert_eq!(trig.delivered, 0, "{tag}: trigger must fail");
    let status = worker.status();
    if let Some(halt) = expected_halt {
        assert_eq!(status.halts, vec![halt], "{tag}: expected durable halt");
    } else {
        assert!(status.halts.is_empty(), "{tag}: rate hold is not permanent");
        assert_eq!(status.not_before, Some(BASE_TIME + 125));
    }
    let sends_after_trigger = gw.sent_bodies().len();

    set_board(
        &orch.dir,
        BASE_TIME + 10,
        "DECIDE\nD1 | Ship patch? 1) Yes 2) No\n",
    );
    let blocked = pumps.pass(&mut worker, BASE_TIME + 35, &world, &scratch.config_path());
    assert_eq!(blocked.delivered, 0, "{tag}: no row delivered");
    assert_eq!(blocked.decided, 0, "{tag}: no DECIDE posted");
    assert_eq!(
        gw.sent_bodies().len(),
        sends_after_trigger,
        "{tag}: zero wire sends"
    );
    if is_rate {
        assert_eq!(blocked.next_due, Some(Duration::from_secs(90)));
        let cleared = drain_passes(
            &mut pumps,
            &mut worker,
            BASE_TIME + 130,
            &world,
            &scratch.config_path(),
            6,
        );
        assert_eq!(cleared.delivered, 1, "row delivers after rate window");
        assert_eq!(cleared.decided, 1, "DECIDE posts after rate window");
    }
}

#[test]
fn t3_halts_and_rate_limit_stop_all_row_and_decide_sends() {
    drive_halt_case(
        "send-halt",
        reply_plain_refusal("approval required by policy"),
        Some(Halt::Send),
        false,
    );
    drive_halt_case("auth-halt", reply_401(), Some(Halt::Auth), false);
    drive_halt_case(
        "target-halt",
        reply_tool_error(SEND_TOOL, "not_found channel gone"),
        Some(Halt::Target),
        false,
    );
    drive_halt_case(
        "rate-hold",
        reply_tool_error(SEND_TOOL, "rate_limited Retry after 120 seconds."),
        None,
        true,
    );
}

#[test]
fn sent_ids_file_write_failure_blocks_subsequent_rows_and_decide() {
    let scratch = Scratch::new("sent-ids-hold");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    let settings = scratch.settings_all(&gw.endpoint);
    let sent_ids_path = scratch.target_dir(&settings).join("sent-ids");
    let hook_path = sent_ids_path.clone();

    // Replace `sent-ids` itself with a directory right when the send lands, so both append and rename fail.
    gw.push_send(ScriptedReply::WithHook {
        hook: Box::new(move || {
            let _ = fs::remove_file(&hook_path);
            fs::create_dir(&hook_path).expect("plant directory at sent-ids");
        }),
        reply: Box::new(reply_send("unwritten-id-1")),
    });
    gw.push_send(reply_send("must-not-fire"));

    let world = FakeWorld::with_orch(&scratch.root);
    let orch = &world.sessions[0];
    append_chat(&orch.dir, BASE_TIME + 1, "lead", "first row");

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let first = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    assert_eq!(
        first.delivered, 0,
        "sent-ids write failure leaves row unsettled"
    );
    assert_eq!(gw.sent_bodies().len(), 1);
    assert!(
        fs::metadata(&sent_ids_path)
            .expect("sent-ids path")
            .is_dir(),
        "sent-ids write genuinely hit the directory obstruction"
    );

    set_board(
        &orch.dir,
        BASE_TIME + 10,
        "DECIDE\nD1 | Blocked? 1) Yes 2) No\n",
    );
    let second = pumps.pass(&mut worker, BASE_TIME + 15, &world, &scratch.config_path());
    assert_eq!(second.delivered, 0);
    assert_eq!(second.decided, 0);
    assert_eq!(
        gw.sent_bodies().len(),
        1,
        "no further sends while sent-ids write is pending"
    );
}

fn seed_sent_and_uncertain_journal(dir: &std::path::Path, sent_id: &str, unc_id: &str) {
    append_console_ask(dir, BASE_TIME + 1, sent_id, ORCH_SID, "carried sent text");
    append_console_reply(dir, BASE_TIME + 2, "lead", sent_id, "answer to sent");
    append_console_ask(
        dir,
        BASE_TIME + 3,
        unc_id,
        ORCH_SID,
        "carried uncertain text",
    );
    append_console_reply(dir, BASE_TIME + 4, "lead", unc_id, "answer to uncertain");
    append_console_ask(
        dir,
        BASE_TIME + 5,
        "ae-local-999",
        ORCH_SID,
        "local console ask",
    );
    assert_eq!(journal_replayed(dir, ORCH_SID, sent_id), Ok(true));
    assert_eq!(journal_replayed(dir, ORCH_SID, unc_id), Ok(true));
}

#[test]
fn echo_rebuild_suppresses_sent_and_uncertain_but_forwards_replies_and_new_session_id() {
    let scratch = Scratch::new("echo-sent-unc");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![
            root_item("m-sent", BASE_TIME + 1, FAKE_ACCOUNT, "ask sent"),
            root_item("m-unc", BASE_TIME + 2, FAKE_ACCOUNT, "ask uncertain"),
            root_item("m-ref", BASE_TIME + 3, FAKE_ACCOUNT, "ask refused"),
        ])],
        vec![
            reply_send("uncertain-notice"),
            reply_send("reply-to-sent"),
            reply_send("reply-to-uncertain"),
            reply_send("uncarried-console-ask"),
            reply_send("reused-sid-ask"),
        ],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let mut world = FakeWorld::with_orch(&scratch.root);
    let orch_dir = world.sessions[0].dir.clone();
    let effects = RealSensorEffects::new();
    effects.push_outcome(SubmitOutcome::Sent);
    effects.push_outcome(SubmitOutcome::Unconfirmed);
    effects.push_outcome(SubmitOutcome::Transient);

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    let ids = effects.ask_ids();
    let (sent_id, unc_id) = (ids[0].clone(), ids[1].clone());
    seed_sent_and_uncertain_journal(&orch_dir, &sent_id, &unc_id);

    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 10,
        &world,
        &scratch.config_path(),
        8,
    );
    assert_eq!(drained.delivered, 3);
    let sent = gw.sent_bodies();
    let outbound = &sent[sent.len() - 3..];
    for expected in ["answer to sent", "answer to uncertain", "local console ask"] {
        assert!(outbound.iter().any(|b| b.contains(expected)));
    }
    for suppressed in ["carried sent text", "carried uncertain text"] {
        assert!(outbound.iter().all(|b| !b.contains(suppressed)));
    }

    write_session_meta(&orch_dir, "orch", REUSED_SID, true);
    world.sessions[0].session_id = REUSED_SID.to_owned();
    append_console_ask(
        &orch_dir,
        BASE_TIME + 20,
        &sent_id,
        REUSED_SID,
        "new incarnation ask",
    );
    let after = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 25,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(after.delivered, 1);
    assert!(
        gw.sent_bodies()
            .last()
            .expect("last")
            .contains("new incarnation ask")
    );
}

#[test]
fn echo_rebuild_suppresses_replayed_and_pending_carried_asks() {
    let scratch = Scratch::new("echo-rep-pend");
    let gw = FakeGateway::by_tool(
        vec![
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
        ],
        vec![
            reply_list(vec![root_item(
                "m-rep",
                BASE_TIME + 4,
                FAKE_ACCOUNT,
                "ask replayed",
            )]),
            reply_list(vec![]),
            reply_list(vec![root_item(
                "m-pend",
                BASE_TIME + 5,
                FAKE_ACCOUNT,
                "ask pending",
            )]),
        ],
        vec![reply_send("after-rep-pend-chat")],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let world = FakeWorld::with_orch(&scratch.root);
    let orch_dir = world.sessions[0].dir.clone();
    let effects = RealSensorEffects::new();

    // 1. Pin m-rep via ChatPinned before its ask row exists in events.jsonl.
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    worker.crash_at(Crash::ChatPinned);
    let _ = worker.cycle(BASE_TIME + 6, &world, &effects);
    drop(worker);

    let rep_id = tracked::request_id("ae", Timestamp::from_epoch(BASE_TIME + 4), fnv64(b"m-rep"));
    append_console_ask(
        &orch_dir,
        BASE_TIME + 4,
        &rep_id,
        ORCH_SID,
        "carried replayed text",
    );
    assert_eq!(journal_replayed(&orch_dir, ORCH_SID, &rep_id), Ok(true));

    // 2. Reopen worker2: cycle recovers m-rep -> final-replayed via real sensor; then pin m-pend.
    let mut worker2 =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 8).expect("open w2");
    let recovered = worker2.cycle(BASE_TIME + 9, &world, &effects);
    assert_eq!(
        recovered.posted, 0,
        "m-rep recovered to final-replayed with zero error posts"
    );
    assert_eq!(
        effects.ask_ids().len(),
        0,
        "replayed ask never re-submitted"
    );

    worker2.crash_at(Crash::ChatPinned);
    let _ = worker2.cycle(BASE_TIME + 10, &world, &effects);
    drop(worker2);

    // 3. Only AFTER m-pend is pinned, plant its landed ask row and an ordinary chat row.
    let pend_id = tracked::request_id("ae", Timestamp::from_epoch(BASE_TIME + 5), fnv64(b"m-pend"));
    append_console_ask(
        &orch_dir,
        BASE_TIME + 5,
        &pend_id,
        ORCH_SID,
        "carried pending text",
    );
    append_chat(&orch_dir, BASE_TIME + 6, "lead", "ordinary chat follows");
    assert_eq!(journal_replayed(&orch_dir, ORCH_SID, &pend_id), Ok(true));

    let mut worker3 =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME + 12).expect("open w3");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let drained = drain_passes(
        &mut pumps,
        &mut worker3,
        BASE_TIME + 15,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(drained.delivered, 1);
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("ordinary chat follows"));
}

#[test]
fn unreadable_ask_origin_keeps_row_owed_without_skipping_or_mirroring() {
    let scratch = Scratch::new("echo-unreadable");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![root_item(
            "m-e1",
            BASE_TIME + 1,
            FAKE_ACCOUNT,
            "ask one",
        )])],
        vec![reply_send("after-repair-chat")],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let world = FakeWorld::with_orch(&scratch.root);
    let orch_dir = &world.sessions[0].dir;
    let effects = RealSensorEffects::new();

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    let carried_id = effects.ask_ids()[0].clone();

    append_console_ask(
        orch_dir,
        BASE_TIME + 2,
        &carried_id,
        ORCH_SID,
        "should suppress later",
    );
    let good_events = fs::read_to_string(orch_dir.join("events.jsonl")).expect("read events");
    fs::write(
        orch_dir.join("events.jsonl"),
        format!("{good_events}{{\"partial\":"),
    )
    .expect("corrupt");

    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let blocked = pumps.pass(&mut worker, BASE_TIME + 10, &world, &scratch.config_path());
    assert_eq!(blocked.delivered, 0, "unreadable origin sends nothing");
    assert_eq!(
        blocked.owed, 1,
        "row stays owed, neither skipped nor mirrored"
    );
    assert!(blocked.notices.contains(&OutboundNotice::EchoUnreadable {
        session: "orch".to_owned()
    }));
    assert!(gw.sent_bodies().is_empty());

    fs::write(orch_dir.join("events.jsonl"), good_events).expect("repair");
    append_chat(orch_dir, BASE_TIME + 12, "lead", "after repair chat");
    let healed = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 15,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(healed.delivered, 1);
    assert_eq!(healed.last_owed, 0);
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("after repair chat"));
}

#[test]
fn scope_orchestrator_fails_closed_on_vacant_or_unproven_seat_while_all_mode_unchanged() {
    let scratch = Scratch::new("scope-fail-closed");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![
            root_item("m-use", BASE_TIME + 1, FAKE_ACCOUNT, "/use alpha"),
            root_item("m-ask", BASE_TIME + 2, FAKE_ACCOUNT, "check alpha"),
        ])],
        vec![reply_send("use-answer")],
    );
    gw.push_send_for("vacant carried reply", vec![reply_send("vacant-reply")]);
    gw.push_send_for("unproven carried reply", vec![reply_send("unproven-reply")]);
    gw.push_send_for("beta all-mode row", vec![reply_send("all-mode-row")]);
    let settings_orch = scratch.settings_orch(&gw.endpoint, &[]);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, true);
    let beta = make_session(&scratch.root, "beta", BETA_SID, false);
    let effects = RealSensorEffects::new();
    let mut worker = Worker::open(Scratch::client(&settings_orch), &scratch.state, BASE_TIME)
        .expect("open worker");
    let vacant = FakeWorld::with_sessions(vec![alpha.clone(), beta.clone()], Seat::Vacant);
    assert_eq!(worker.cycle(BASE_TIME + 5, &vacant, &effects).posted, 1);
    assert_eq!(
        gw.sent_bodies().len(),
        1,
        "command answer posts with vacant seat"
    );
    let carried_id = effects.ask_ids()[0].clone();
    append_console_ask(
        &alpha.dir,
        BASE_TIME + 6,
        &carried_id,
        ALPHA_SID,
        "check alpha",
    );
    let unproven = FakeWorld::with_sessions(
        vec![alpha.clone(), beta.clone()],
        Seat::Unproven("census conflict".to_owned()),
    );
    let mut pumps =
        Pumps::new(&scratch.state, &settings_orch, BASE_TIME - 600).expect("open pumps");
    for (world, now, answer, expected_count) in [
        (&vacant, BASE_TIME + 10, "vacant carried reply", 2),
        (&unproven, BASE_TIME + 20, "unproven carried reply", 3),
    ] {
        append_chat(&alpha.dir, now - 2, "lead", "alpha chatter blocked");
        append_chat(&beta.dir, now - 2, "lead", "beta chatter blocked");
        append_console_reply(&alpha.dir, now - 1, "lead", &carried_id, answer);
        let drained = drain_passes(
            &mut pumps,
            &mut worker,
            now,
            world,
            &scratch.config_path(),
            4,
        );
        assert_eq!(drained.delivered, 1, "only the carried reply forwards");
        let sent = gw.sent_bodies();
        assert_eq!(sent.len(), expected_count, "no other wire post");
        assert!(sent.last().expect("reply").contains(answer));
    }

    drop(pumps);
    drop(worker);
    let settings_all = scratch.settings_all(&gw.endpoint);
    let mut worker = Worker::open(
        Scratch::client(&settings_all),
        &scratch.state,
        BASE_TIME + 30,
    )
    .expect("reopen worker with all scope");
    let mut pumps =
        Pumps::new(&scratch.state, &settings_all, BASE_TIME - 600).expect("open all pumps");
    append_chat(&beta.dir, BASE_TIME + 31, "lead", "beta all-mode row");
    let result = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 35,
        &vacant,
        &scratch.config_path(),
        4,
    );
    assert_eq!(
        result.delivered, 1,
        "all scope forwards normal rows with vacant seat"
    );
    let sent = gw.sent_bodies();
    assert_eq!(sent.len(), 4);
    assert!(
        sent.last()
            .expect("all scope row")
            .contains("beta all-mode row")
    );
}

#[test]
fn scope_orchestrator_proven_seat_admits_seat_also_and_carried_replies_only() {
    let scratch = Scratch::new("scope-proven");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![root_item(
            "m-directed",
            BASE_TIME + 1,
            FAKE_ACCOUNT,
            "@unrelated check status",
        )])],
        vec![],
    );
    for (body, id) in [
        ("orch ordinary row", "orch-ok"),
        ("extra ordinary row", "extra-ok"),
        ("unrelated carried answer", "carried-ok"),
    ] {
        gw.push_send_for(body, vec![reply_send(id)]);
    }
    let settings = scratch.settings_orch(&gw.endpoint, &["extra"]);
    let orch = make_session(&scratch.root, "orch", ORCH_SID, true);
    let extra = make_session(&scratch.root, "extra", ALPHA_SID, false);
    let unrelated = make_session(&scratch.root, "unrelated", BETA_SID, false);
    let seat = Seat::Held {
        name: orch.name.clone(),
        dir: orch.dir.clone(),
    };
    let world =
        FakeWorld::with_sessions(vec![orch.clone(), extra.clone(), unrelated.clone()], seat);
    let effects = RealSensorEffects::new();
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    let ids = effects.ask_ids();
    assert_eq!(
        ids.len(),
        1,
        "directed owner ask carried into unrelated session"
    );
    assert!(
        gw.sent_bodies().is_empty(),
        "ordinary ask does not send an answer"
    );

    append_chat(&orch.dir, BASE_TIME + 6, "lead", "orch ordinary row");
    append_chat(&extra.dir, BASE_TIME + 6, "lead", "extra ordinary row");
    append_chat(
        &unrelated.dir,
        BASE_TIME + 6,
        "lead",
        "unrelated ordinary row",
    );
    for (at, id, question, answer) in [
        (
            BASE_TIME + 7,
            "ae-local-ask-1",
            "unrelated local question",
            "unrelated local answer",
        ),
        (
            BASE_TIME + 9,
            ids[0].as_str(),
            "check status",
            "unrelated carried answer",
        ),
    ] {
        append_console_ask(&unrelated.dir, at, id, BETA_SID, question);
        append_console_reply(&unrelated.dir, at + 1, "lead", id, answer);
    }
    assert_eq!(
        journal_replayed(&unrelated.dir, BETA_SID, &ids[0]),
        Ok(true)
    );

    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    let result = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 15,
        &world,
        &scratch.config_path(),
        5,
    );
    assert_eq!(result.delivered, 3);
    assert_eq!(result.last_owed, 0);
    let wire = gw.sent_bodies();
    assert_eq!(
        wire.len(),
        3,
        "out-of-scope chatter, local asks and local replies never go on wire"
    );
    for expected in [
        "orch ordinary row",
        "extra ordinary row",
        "unrelated carried answer",
    ] {
        assert_eq!(
            wire.iter().filter(|body| body.contains(expected)).count(),
            1
        );
    }
}

#[test]
fn next_due_observables_and_waiting_row_never_delays_inbound_cycle() {
    let scratch = Scratch::new("next-due-obs");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![])],
        vec![],
    );
    gw.push_send_for("ambiguous ingress row", vec![ScriptedReply::DropAfterRead]);
    gw.push_send_for("beta ok", vec![reply_send("beta-immediate")]);
    gw.push_send_for(
        "alpha outbound-only amb",
        vec![ScriptedReply::DropAfterRead],
    );

    let settings_in = scratch.load_settings_full(&gw.endpoint, &[FAKE_ACCOUNT], "all", &[], 45);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let beta = make_session(&scratch.root, "beta", BETA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone(), beta.clone()], Seat::Vacant);

    let mut worker =
        Worker::open(Scratch::client(&settings_in), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings_in, BASE_TIME - 600).expect("open p");

    let idle = pumps.pass(&mut worker, BASE_TIME + 1, &world, &scratch.config_path());
    assert_eq!(idle.next_due, None, "idle pass has no timer");

    append_chat(&alpha.dir, BASE_TIME + 2, "lead", "ambiguous ingress row");
    let amb = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    assert_eq!(amb.owed, 1);
    let waiting = pumps.pass(&mut worker, BASE_TIME + 10, &world, &scratch.config_path());
    assert_eq!(
        waiting.next_due, None,
        "ingress waiting row has no resend timer"
    );

    let effects = RealSensorEffects::new();
    let cyc = worker.cycle(BASE_TIME + 50, &world, &effects);
    assert_eq!(
        cyc.retry_after,
        Duration::from_secs(45),
        "waiting row never delays inbound cycle"
    );
    assert!(
        gw.tool_names()
            .iter()
            .any(|t| t == "example__channel__list")
    );

    let nonce = extract_nonce(&gw.sent_bodies()[0]).expect("nonce");
    worker
        .resolve(&nonce, Resolution::Sent("alpha-done".to_owned()))
        .expect("resolve");
    drop(pumps);
    drop(worker);

    let settings_out = scratch.load_settings_full(&gw.endpoint, &[], "all", &[], 45);
    let mut worker_out = Worker::open(
        Scratch::client(&settings_out),
        &scratch.state,
        BASE_TIME + 60,
    )
    .expect("w out");
    let mut pumps_out = Pumps::new(&scratch.state, &settings_out, BASE_TIME - 600).expect("p out");
    append_chat(&beta.dir, BASE_TIME + 61, "lead", "beta ok");
    append_chat(
        &alpha.dir,
        BASE_TIME + 62,
        "lead",
        "alpha outbound-only amb",
    );
    let out_pass = drain_passes(
        &mut pumps_out,
        &mut worker_out,
        BASE_TIME + 65,
        &world,
        &scratch.config_path(),
        4,
    );
    assert_eq!(
        out_pass.delivered, 1,
        "beta ok delivers while alpha goes ambiguous"
    );
    assert!(gw.sent_bodies().iter().any(|b| b.contains("beta ok")));
    let wait_a = pumps_out.pass(
        &mut worker_out,
        BASE_TIME + 70,
        &world,
        &scratch.config_path(),
    );
    let wait_b = pumps_out.pass(
        &mut worker_out,
        BASE_TIME + 80,
        &world,
        &scratch.config_path(),
    );
    let due_a = wait_a
        .next_due
        .expect("outbound-only waiting row exposes resend next_due");
    let due_b = wait_b
        .next_due
        .expect("resend next_due remains present before 1h");
    assert!(due_a > Duration::ZERO && due_a <= Duration::from_hours(1));
    assert!(
        due_b < due_a,
        "remaining resend next_due decreases as clock advances"
    );
}
