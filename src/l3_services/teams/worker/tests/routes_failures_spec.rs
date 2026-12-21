//! AT10 (all routes + Teams texts + non-Chat crashes n1-n3), AT14 & AT15
//! cross-revive halves, AT22 T3 halt half, AT23 local notices, open binding
//! cases 1-4, hostile damage, and AT19 zero-leak.

use std::fs;

use crate::teams::{FailureKind, Halt, Notice, OpenError, Resolution, Worker};

use super::Crash;
use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FAKE_CHANNEL, FAKE_KEY, FAKE_TEAM, FakeEffects, FakeGateway,
    FakeWorld, LIST_TOOL, OTHER_ACCOUNT, OTHER_CHANNEL, OTHER_SID, PROFILE_TOOL, ROTATED_KEY,
    SEND_TOOL, Scratch, ScriptedReply, THIRD_SID, closed_loopback_endpoint, cursor_for,
    extract_nonce, fnv64_hex, reply_401, reply_http_status, reply_list, reply_plain_refusal,
    reply_profile, reply_rpc_error, reply_send, reply_tool_error, root_item, session,
    strip_nonce_prefix,
};

#[test]
fn at10_restart_help_and_refused_teams_text_pins() {
    let scratch = Scratch::new("at10-texts");
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(
                vec![root_item("r-help", BASE_TIME + 1, FAKE_ACCOUNT, "/help")],
                false,
                None,
            ),
            reply_list(
                vec![root_item(
                    "r-rs1",
                    BASE_TIME + 2,
                    FAKE_ACCOUNT,
                    "/orchestrator restart",
                )],
                false,
                None,
            ),
            reply_list(
                vec![root_item(
                    "r-rs2",
                    BASE_TIME + 3,
                    FAKE_ACCOUNT,
                    "/orchestrator",
                )],
                false,
                None,
            ),
            reply_list(
                vec![root_item(
                    "r-ref",
                    BASE_TIME + 4,
                    FAKE_ACCOUNT,
                    "plain vacant",
                )],
                false,
                None,
            ),
        ],
        vec![
            reply_send("s-help"),
            reply_send("s-rs1"),
            reply_send("s-rs2"),
            reply_send("s-ref"),
        ],
    );
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    for step in 0..3_i64 {
        let _ = worker.cycle(BASE_TIME + 5 + step * 5, &world, &effects);
    }
    let vacant = FakeWorld::vacant(vec![]);
    let _ = worker.cycle(BASE_TIME + 30, &vacant, &effects);

    let texts: Vec<String> = gw
        .sent_bodies()
        .iter()
        .map(|raw| strip_nonce_prefix(raw).expect("nonce prefix").to_owned())
        .collect();
    assert_eq!(texts.len(), 4);
    assert!(
        !texts[0].contains("/orchestrator"),
        "help must omit /orchestrator"
    );
    assert!(
        !texts[0].contains("Reply to"),
        "help must omit reply instruction"
    );
    assert!(!texts[0].to_ascii_lowercase().contains("telegram"));

    let restart_exact = "restart is not available over Teams; use `ae orchestrator --restart`";
    assert_eq!(texts[1], restart_exact);
    assert_eq!(texts[2], restart_exact);
    assert!(!texts[3].contains("/orchestrator"));
    assert!(!texts[3].contains("Reply to"));
    assert!(!texts[3].to_ascii_lowercase().contains("telegram"));
}

#[test]
fn at10_use_unuse_and_pinned_quota_retry() {
    let scratch = Scratch::new("at10-use");
    let mut world = FakeWorld::with_orch(&scratch.root);
    world
        .sessions
        .push(session(&scratch.root, "other", OTHER_SID, false));
    let effects = FakeEffects::new();
    effects.set_quota("quota: pinned first sight 42%");

    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(
                vec![root_item("r-quota", BASE_TIME + 1, FAKE_ACCOUNT, "/quota")],
                false,
                None,
            ),
            reply_list(vec![], false, None),
            reply_list(
                vec![root_item(
                    "r-use",
                    BASE_TIME + 2,
                    FAKE_ACCOUNT,
                    "/use other",
                )],
                false,
                None,
            ),
            reply_list(
                vec![root_item("r-a1", BASE_TIME + 10, FAKE_ACCOUNT, "ask other")],
                false,
                None,
            ),
            reply_list(
                vec![root_item(
                    "r-unuse",
                    BASE_TIME + 11,
                    FAKE_ACCOUNT,
                    "/use clear",
                )],
                false,
                None,
            ),
            reply_list(
                vec![root_item("r-a2", BASE_TIME + 12, FAKE_ACCOUNT, "ask orch")],
                false,
                None,
            ),
            reply_list(vec![], false, None),
        ],
        vec![
            reply_tool_error(SEND_TOOL, "rate_limited Retry after 30 seconds."),
            reply_send("s-quota-retry"),
            reply_send("s-use"),
            reply_send("s-unuse"),
        ],
    );
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    assert_eq!(worker.cycle(BASE_TIME + 5, &world, &effects).posted, 0);
    // Mutate live quota AFTER first sight; retry must send the pinned text with a new nonce.
    effects.set_quota("quota: CHANGED later 99%");
    let retry = worker.cycle(BASE_TIME + 45, &world, &effects);
    assert_eq!(retry.posted, 1, "owed quota retry succeeded");
    for step in 0..4_i64 {
        let _ = worker.cycle(BASE_TIME + 50 + step * 5, &world, &effects);
    }
    let sends_before_revive = gw.sent_bodies().len();
    drop(worker);

    // Revive must NOT send the settled quota post again.
    let mut revived = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 90)
        .expect("reopen after quota");
    assert_eq!(revived.cycle(BASE_TIME + 100, &world, &effects).posted, 0);
    assert_eq!(gw.sent_bodies().len(), sends_before_revive);

    let sent = gw.sent_bodies();
    let quota_sends: Vec<&String> = sent
        .iter()
        .filter(|raw| strip_nonce_prefix(raw) == Some("quota: pinned first sight 42%"))
        .collect();
    assert_eq!(
        quota_sends.len(),
        2,
        "initial rate-limited + successful retry"
    );
    let n1 = extract_nonce(quota_sends[0]).expect("nonce 1");
    let n2 = extract_nonce(quota_sends[1]).expect("nonce 2");
    assert_ne!(n1, n2, "quota retry must use a fresh nonce");
    assert!(!sent.iter().any(|t| t.contains("CHANGED later")));

    let asks = effects.asks();
    assert_eq!(asks.len(), 2);
    assert_eq!(asks[0].target.session, "other");
    assert_eq!(asks[1].target.session, "orch");
}

#[test]
fn non_chat_crashes_n1_n2_n3_with_edit_reorder_revive_and_later_use() {
    for (tag, point) in [
        ("n1-pin", Crash::SelectionPinned),
        ("n2-write", Crash::SelectionWritten),
        ("n3-ans", Crash::Answered),
    ] {
        let scratch = Scratch::new(tag);
        let mut world = FakeWorld::with_orch(&scratch.root);
        world
            .sessions
            .push(session(&scratch.root, "s2", OTHER_SID, false));
        world
            .sessions
            .push(session(&scratch.root, "s3", THIRD_SID, false));
        let effects = FakeEffects::new();

        let use_s2 = root_item("nc-use-1", BASE_TIME, FAKE_ACCOUNT, "/use s2");
        let edited_s2 = root_item("nc-use-1", BASE_TIME, FAKE_ACCOUNT, "/use orch");
        let use_s3 = root_item("nc-use-2", BASE_TIME + 20, FAKE_ACCOUNT, "/use s3");
        let plain = root_item("nc-plain", BASE_TIME + 30, FAKE_ACCOUNT, "who gets me");

        let gw = FakeGateway::by_tool(
            vec![
                reply_profile(FAKE_ACCOUNT),
                reply_profile(FAKE_ACCOUNT),
                reply_profile(FAKE_ACCOUNT),
            ],
            vec![
                reply_list(vec![use_s2], false, None),
                reply_list(vec![use_s3, edited_s2], false, None),
                reply_list(vec![plain], false, None),
            ],
            vec![reply_send("ans-s2"), reply_send("ans-s3")],
        );
        let mut w1 =
            Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open");
        w1.crash_at(point);
        let _ = w1.cycle(BASE_TIME + 5, &world, &effects);
        drop(w1);

        let mut w2 = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 10)
            .expect("reopen 1");
        let c2 = w2.cycle(BASE_TIME + 25, &world, &effects);
        assert_eq!(c2.posted, 2, "{tag}: pinned s2 and newer s3 both post");
        drop(w2);

        let mut w3 = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 35)
            .expect("reopen 2");
        let c3 = w3.cycle(BASE_TIME + 40, &world, &effects);
        assert_eq!(c3.asked, 1);
        assert_eq!(
            effects.asks()[0].target.session,
            "s3",
            "{tag}: later /use s3 must win and never revert"
        );
    }
}

#[test]
fn at14_cross_revive_auth_halt_and_at23_local_alerts() {
    let s_auth = Scratch::new("at14-auth");
    let orch_dir = s_auth.root.join("sessions").join("orch");
    fs::create_dir_all(&orch_dir).expect("create orch session dir");
    let journal_path = orch_dir.join("events.jsonl");
    let journal_before =
        b"{\"ts\":\"2026-12-20T12:00:00Z\",\"actor\":\"lead\",\"action\":\"note\"}\n";
    fs::write(&journal_path, journal_before).expect("seed session journal");

    let gw_auth = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(
                vec![root_item("au-1", BASE_TIME, FAKE_ACCOUNT, "/list")],
                false,
                None,
            ),
            reply_list(vec![], false, None),
            reply_list(vec![], false, None),
        ],
        vec![reply_401(), reply_send("au-after-clear")],
    );
    let world = FakeWorld::with_orch(&s_auth.root);
    let effects = FakeEffects::new();
    let mut w =
        Worker::open(s_auth.client(&gw_auth.endpoint), &s_auth.state, BASE_TIME).expect("open");
    let c1 = w.cycle(BASE_TIME + 5, &world, &effects);
    assert!(c1.notices.contains(&Notice::Halt(Halt::Auth)));
    assert_eq!(w.status().halts, vec![Halt::Auth]);
    assert!(w.status().unresolved.is_empty(), "401 on send is not-sent");
    let alerts_after_halt = fs::read(s_auth.state.join("alerts")).expect("AT23: alerts written");
    assert!(!alerts_after_halt.is_empty());
    assert_eq!(
        fs::read(&journal_path).expect("journal readable"),
        journal_before,
        "AT23: halt notice must never touch a real session journal"
    );
    drop(w);

    let mut w_rev = Worker::open(
        s_auth.client(&gw_auth.endpoint),
        &s_auth.state,
        BASE_TIME + 10,
    )
    .expect("reopen auth");
    assert_eq!(w_rev.status().halts, vec![Halt::Auth]);
    let reqs_before = gw_auth.requests().len();
    let c_early = w_rev.cycle(BASE_TIME + 300, &world, &effects);
    assert!(!c_early.notices.contains(&Notice::Halt(Halt::Auth)));
    assert_eq!(
        fs::read(s_auth.state.join("alerts")).expect("alerts readable"),
        alerts_after_halt,
        "AT23: alerts bytes unchanged on suppressed halt across revive"
    );
    assert_eq!(
        gw_auth.requests().len(),
        reqs_before,
        "AT22: auth halt blocks owed posts"
    );

    let c_clear = w_rev.cycle(BASE_TIME + 610, &world, &effects);
    assert!(
        w_rev.status().halts.is_empty(),
        "matching profile at +10 min clears auth"
    );
    assert!(!c_clear.notices.contains(&Notice::Halt(Halt::Auth)));
    let c_after = w_rev.cycle(BASE_TIME + 670, &world, &effects);
    assert_eq!(
        c_clear.posted + c_after.posted,
        1,
        "owed /list sends once auth clears"
    );
    assert!(!gw_auth.sent_bodies().iter().any(|b| b.contains("Auth")));
    assert_eq!(
        fs::read(&journal_path).expect("journal unchanged"),
        journal_before
    );
}

#[test]
fn at14_cross_revive_send_halt_blocks_outbound_while_polling() {
    let s_send = Scratch::new("at14-send");
    let gw_send = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(
                vec![root_item("sh-1", BASE_TIME, FAKE_ACCOUNT, "/list")],
                false,
                None,
            ),
            reply_list(
                vec![root_item(
                    "sh-ask",
                    BASE_TIME + 20,
                    FAKE_ACCOUNT,
                    "still polled",
                )],
                false,
                None,
            ),
        ],
        vec![reply_plain_refusal("approval needed")],
    );
    let w_world = FakeWorld::with_orch(&s_send.root);
    let w_eff = FakeEffects::new();
    let mut ws =
        Worker::open(s_send.client(&gw_send.endpoint), &s_send.state, BASE_TIME).expect("open");
    let cs1 = ws.cycle(BASE_TIME + 5, &w_world, &w_eff);
    assert!(cs1.notices.contains(&Notice::Halt(Halt::Send)));
    let nonce = ws.status().unresolved[0].clone();
    ws.resolve(&nonce, Resolution::NotSent)
        .expect("clear ambiguity");
    drop(ws);

    let mut ws_rev = Worker::open(
        s_send.client(&gw_send.endpoint),
        &s_send.state,
        BASE_TIME + 10,
    )
    .expect("reopen send");
    assert_eq!(ws_rev.status().halts, vec![Halt::Send]);
    let sends_before = gw_send.sent_bodies().len();
    let cs2 = ws_rev.cycle(BASE_TIME + 65, &w_world, &w_eff);
    assert!(!cs2.notices.contains(&Notice::Halt(Halt::Send)));
    assert_eq!(
        gw_send.sent_bodies().len(),
        sends_before,
        "AT22: send halt blocks owed post"
    );
    assert_eq!(cs2.asked, 1, "send halt keeps polling");
}

#[test]
fn at14_cross_revive_target_halt_and_rate_7200_block_all_calls() {
    // Target halt (not_found): survives revive, no repeat notice, blocks all calls.
    let s_tgt = Scratch::new("at14-target");
    let gw_tgt = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_tool_error(LIST_TOOL, "not_found channel missing")],
        vec![],
    );
    let world = FakeWorld::with_orch(&s_tgt.root);
    let effects = FakeEffects::new();
    let mut wt =
        Worker::open(s_tgt.client(&gw_tgt.endpoint), &s_tgt.state, BASE_TIME).expect("open");
    let ct1 = wt.cycle(BASE_TIME + 5, &world, &effects);
    assert!(ct1.notices.contains(&Notice::Halt(Halt::Target)));
    assert!(!s_tgt.alerts_text().is_empty());
    drop(wt);

    let reqs_tgt = gw_tgt.requests().len();
    let mut target_revived =
        Worker::open(s_tgt.client(&gw_tgt.endpoint), &s_tgt.state, BASE_TIME + 10)
            .expect("reopen target");
    assert_eq!(target_revived.status().halts, vec![Halt::Target]);
    let ct2 = target_revived.cycle(BASE_TIME + 65, &world, &effects);
    assert!(!ct2.notices.contains(&Notice::Halt(Halt::Target)));
    assert_eq!(
        gw_tgt.requests().len(),
        reqs_tgt,
        "target halt blocks all calls"
    );

    // rate_limited 7200s: zero notice, persists across revive, blocks owed sends and lists.
    let s_rate = Scratch::new("at14-rate");
    let gw_rate = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(
                vec![root_item("rl-1", BASE_TIME, FAKE_ACCOUNT, "/list")],
                false,
                None,
            ),
            reply_list(vec![], false, None),
        ],
        vec![
            reply_tool_error(SEND_TOOL, "rate_limited Retry after 7200 seconds."),
            reply_send("rl-after"),
        ],
    );
    let r_world = FakeWorld::with_orch(&s_rate.root);
    let r_eff = FakeEffects::new();
    let mut wr =
        Worker::open(s_rate.client(&gw_rate.endpoint), &s_rate.state, BASE_TIME).expect("open");
    let cr1 = wr.cycle(BASE_TIME + 5, &r_world, &r_eff);
    assert!(cr1.notices.is_empty(), "rate_limited emits no notice");
    assert_eq!(wr.status().not_before, Some(BASE_TIME + 7205));
    drop(wr);

    let mut rate_revived = Worker::open(
        s_rate.client(&gw_rate.endpoint),
        &s_rate.state,
        BASE_TIME + 100,
    )
    .expect("reopen rate");
    let reqs_rate = gw_rate.requests().len();
    let _ = rate_revived.cycle(BASE_TIME + 3600, &r_world, &r_eff);
    assert_eq!(
        gw_rate.requests().len(),
        reqs_rate,
        "AT22: rate hold blocks sends & lists"
    );
    let cr3 = rate_revived.cycle(BASE_TIME + 7205, &r_world, &r_eff);
    assert_eq!(
        cr3.posted, 1,
        "owed post sends once 7200s not_before passes"
    );
}

#[test]
fn at14_send_invalid_argument_retries_once_then_skips_and_5xx_connect_streak() {
    let s_inv = Scratch::new("at14-inv");
    let gw_inv = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(
                vec![root_item("inv-1", BASE_TIME, FAKE_ACCOUNT, "/list")],
                false,
                None,
            ),
            reply_list(vec![], false, None),
            reply_list(vec![], false, None),
        ],
        vec![
            reply_tool_error(SEND_TOOL, "invalid_argument too long"),
            reply_tool_error(SEND_TOOL, "invalid_argument still bad"),
        ],
    );
    let world = FakeWorld::with_orch(&s_inv.root);
    let effects = FakeEffects::new();
    let mut w =
        Worker::open(s_inv.client(&gw_inv.endpoint), &s_inv.state, BASE_TIME).expect("open");
    let _ = w.cycle(BASE_TIME + 5, &world, &effects);
    assert!(
        w.status().unresolved.is_empty(),
        "send invalid_argument is not-sent"
    );
    let c2 = w.cycle(BASE_TIME + 65, &world, &effects);
    assert!(c2.notices.contains(&Notice::PostSkipped));
    let _ = w.cycle(BASE_TIME + 125, &world, &effects);
    assert_eq!(
        gw_inv.sent_bodies().len(),
        2,
        "retried once then permanently skipped"
    );

    let s_5xx = Scratch::new("at14-5xx");
    let gw_5xx = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_http_status(503, "Service Unavailable", b"down"),
            reply_http_status(503, "Service Unavailable", b"down"),
            reply_http_status(503, "Service Unavailable", b"down"),
            reply_rpc_error(-32000, "rpc boom"),
            reply_http_status(403, "Forbidden", b"forbidden"),
        ],
        vec![],
    );
    let mut w5 =
        Worker::open(s_5xx.client(&gw_5xx.endpoint), &s_5xx.state, BASE_TIME).expect("open");
    assert!(w5.cycle(BASE_TIME + 5, &world, &effects).notices.is_empty());
    assert!(
        w5.cycle(BASE_TIME + 600, &world, &effects)
            .notices
            .is_empty()
    );
    assert!(
        w5.cycle(BASE_TIME + 605, &world, &effects)
            .notices
            .contains(&Notice::Failure(FailureKind::Http(503)))
    );
    assert!(
        w5.cycle(BASE_TIME + 665, &world, &effects)
            .notices
            .contains(&Notice::Failure(FailureKind::Rpc))
    );
    assert!(
        w5.cycle(BASE_TIME + 725, &world, &effects)
            .notices
            .contains(&Notice::Failure(FailureKind::Http(403)))
    );

    let s_con = Scratch::new("at14-conn");
    let closed = closed_loopback_endpoint();
    let mut wc = Worker::open(s_con.client(&closed), &s_con.state, BASE_TIME).expect("open");
    assert!(wc.cycle(BASE_TIME + 5, &world, &effects).notices.is_empty());
    assert!(
        wc.cycle(BASE_TIME + 606, &world, &effects)
            .notices
            .contains(&Notice::Failure(FailureKind::Connect))
    );
}

#[test]
fn at15_cross_revive_account_mismatch_and_key_rotation_reproof() {
    let scratch = Scratch::new("at15-acct");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(OTHER_ACCOUNT)],
        vec![reply_list(vec![], false, None)],
        vec![],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();

    let mut w1 =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = w1.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(gw.list_cursors().len(), 1);
    drop(w1);

    scratch.overwrite_key_in_place(&format!("{ROTATED_KEY}\n"));
    let mut w2 = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 20)
        .expect("reopen after rotation");
    let c2 = w2.cycle(BASE_TIME + 65, &world, &effects);
    assert!(c2.notices.contains(&Notice::Halt(Halt::Account)));
    assert_eq!(w2.status().halts, vec![Halt::Account]);
    assert_eq!(
        gw.list_cursors().len(),
        1,
        "zero list calls after account mismatch"
    );
    assert!(gw.sent_bodies().is_empty(), "account halt stays local");
    let last_profile = gw
        .requests()
        .into_iter()
        .rev()
        .find(|r| r.inner_tool() == Some(PROFILE_TOOL))
        .expect("profile call after rotation");
    assert_eq!(last_profile.header("x-api-key"), Some(ROTATED_KEY));
    drop(w2);

    let reqs_before = gw.requests().len();
    let mut w3 = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 70)
        .expect("reopen halted");
    assert_eq!(w3.status().halts, vec![Halt::Account]);
    let c3 = w3.cycle(BASE_TIME + 125, &world, &effects);
    assert!(!c3.notices.contains(&Notice::Halt(Halt::Account)));
    assert_eq!(
        gw.requests().len(),
        reqs_before,
        "zero calls while account-halted"
    );
}

#[test]
fn open_four_binding_cases_refuse_and_reuse_with_zero_calls() {
    let gw = FakeGateway::by_tool(vec![], vec![], vec![]);
    let s = Scratch::new("open-cases");
    let client_a = s.client(&gw.endpoint);
    let target_a = s.target_dir(client_a.settings());

    // Case 4b: neither binding nor store nor progress -> bootstrap store + write binding.
    let w = Worker::open(client_a, &s.state, BASE_TIME).expect("case 4b bootstrap");
    assert!(s.state.join("binding").is_file());
    assert!(target_a.join("nonce").is_file());
    assert!(target_a.join("sent-ids").is_file());
    drop(w);

    // Case 1: binding present and != digest -> Bound.
    s.write_target(FAKE_TEAM, OTHER_CHANNEL);
    assert_eq!(
        Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME).err(),
        Some(OpenError::Bound)
    );
    s.write_target(FAKE_TEAM, FAKE_CHANNEL);

    // Case 2: binding present and == digest, store absent -> StoreMissing.
    let backup = s.root.join("store-backup");
    fs::rename(&target_a, &backup).expect("move store");
    assert_eq!(
        Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME).err(),
        Some(OpenError::StoreMissing)
    );
    fs::rename(&backup, &target_a).expect("restore store");

    // Case 3: binding absent and progress present -> Unbound.
    fs::remove_file(s.state.join("binding")).expect("rm binding");
    fs::write(s.state.join("seen"), "").expect("plant progress");
    assert_eq!(
        Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME).err(),
        Some(OpenError::Unbound)
    );

    // Case 4a: binding absent, no progress, store exists -> reuse store + write binding.
    fs::remove_file(s.state.join("seen")).expect("rm progress");
    let w4a = Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME).expect("case 4a");
    assert!(s.state.join("binding").is_file());
    drop(w4a);
    assert!(
        gw.requests().is_empty(),
        "all open cases make zero wire calls"
    );
}

#[test]
fn hostile_file_damage_refuses_fail_closed_and_corrupt_sticky_refuses_plain() {
    let s = Scratch::new("hostile-dmg");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(
                vec![root_item("hd-1", BASE_TIME, FAKE_ACCOUNT, "/list")],
                false,
                None,
            ),
            reply_list(
                vec![root_item("hd-2", BASE_TIME + 10, FAKE_ACCOUNT, "plain")],
                false,
                None,
            ),
        ],
        vec![
            ScriptedReply::DropAfterRead,
            reply_send("sent-corrupt-refusal"),
        ],
    );
    let world = FakeWorld::with_orch(&s.root);
    let effects = FakeEffects::new();
    let client = s.client(&gw.endpoint);
    let target_dir = s.target_dir(client.settings());
    let mut w = Worker::open(client, &s.state, BASE_TIME).expect("open");
    let _ = w.cycle(BASE_TIME + 5, &world, &effects);
    let nonce = w.status().unresolved[0].clone();
    drop(w);

    let reqs_before = gw.requests().len();
    let victims = [
        s.state.join("binding"),
        target_dir.join("nonce"),
        target_dir.join("sent-ids"),
        target_dir.join("held"),
        target_dir.join("intents").join(&nonce),
        s.state.join("ingress").join(fnv64_hex("hd-1")),
        s.state.join("halt"),
        s.state.join("scan"),
        s.state.join("seen"),
    ];
    for victim in &victims {
        let orig = fs::read(victim).ok();
        fs::write(victim, "<<<CORRUPT-HOSTILE>>>\x00\n").expect("corrupt");
        assert_eq!(
            Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME).err(),
            Some(OpenError::Damaged),
            "damaged {} must refuse fail-closed",
            victim.display()
        );
        match orig {
            Some(bytes) => fs::write(victim, bytes).expect("restore"),
            None => fs::remove_file(victim).expect("cleanup"),
        }
    }
    assert_eq!(
        gw.requests().len(),
        reqs_before,
        "damaged opens make zero wire calls"
    );

    // Plant corrupt current_target BEFORE reopen so the strict persisted parser necessarily runs.
    fs::write(
        s.state.join("current_target"),
        "orch\t*\nextra-trailing-line\n",
    )
    .expect("corrupt sticky before open");
    let mut w2 = Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME + 8)
        .expect("reopen with corrupt sticky");
    w2.resolve(&nonce, Resolution::Sent("hd-sent".to_owned()))
        .expect("resolve");
    let c = w2.cycle(BASE_TIME + 15, &world, &effects);
    assert_eq!(c.asked, 0, "corrupt current_target must refuse plain text");
    assert_eq!(c.posted, 1, "corrupt current_target posts a refusal");
}

#[test]
fn at19_zero_leak_across_state_files_alerts_notices_and_errors() {
    let scratch = Scratch::new("at19-leak");
    // Wire a real nonterminal cursor so `scan` legitimately persists team/channel ids while
    // human-facing output (alerts, stale, Debug) must redact ALL secrets and ids.
    let open_cur = cursor_for(FAKE_TEAM, FAKE_CHANNEL, "open-p2");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(
                vec![
                    root_item("leak-1", BASE_TIME, FAKE_ACCOUNT, "/list"),
                    root_item("leak-stale", BASE_TIME - 3600, FAKE_ACCOUNT, "old"),
                ],
                true,
                Some(&open_cur),
            ),
            reply_list(vec![], false, None),
        ],
        vec![reply_plain_refusal("refused")],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut w =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open");
    w.crash_at(Crash::PageCheckpointed);
    let _ = w.cycle(BASE_TIME + 5, &world, &effects);
    drop(w);

    // While scan is open, verify key/endpoint never appear on disk (scan format stays unfrozen).
    let open_state_text = scratch.all_state_text();
    for disk_secret in [FAKE_KEY, gw.endpoint.as_str()] {
        assert!(
            !open_state_text.contains(disk_secret),
            "open state on disk leaked `{disk_secret}`"
        );
    }

    let mut w2 =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 10).expect("reopen");
    let cycle = w2.cycle(BASE_TIME + 15, &world, &effects);
    assert_eq!(
        gw.list_cursors().last().and_then(Option::as_deref),
        Some(open_cur.as_str()),
        "revived scan must resume with the exact persisted continuation cursor"
    );
    let status = w2.status();
    let err_dbg = format!("{:?} {:?}", OpenError::Bound, OpenError::Damaged);

    let final_state_text = scratch.all_state_text();
    for disk_secret in [FAKE_KEY, gw.endpoint.as_str()] {
        assert!(
            !final_state_text.contains(disk_secret),
            "state on disk leaked `{disk_secret}`"
        );
    }
    let human_facing = format!(
        "{}\n{}\n{cycle:?}\n{status:?}\n{err_dbg}",
        scratch.alerts_text(),
        scratch.stale_text()
    );
    for secret in [
        FAKE_KEY,
        FAKE_TEAM,
        FAKE_CHANNEL,
        FAKE_ACCOUNT,
        gw.endpoint.as_str(),
    ] {
        assert!(
            !human_facing.contains(secret),
            "human-facing alerts/stale/Debug leaked `{secret}`"
        );
    }
}
