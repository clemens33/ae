//! AT8, AT9 (i)-(vi), sent-ids write failure, send crash order s1-s8,
//! outbound-only section 2.6.8, r5 provenance store reuse, and resolve/episode
//! settlement invariants.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use crate::teams::{Halt, Notice, Resolution, ResolveError, Worker};

use super::Crash;
use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FAKE_CHANNEL, FAKE_TEAM, FOREIGN_USER, FakeEffects, FakeGateway,
    FakeWorld, LIST_TOOL, OTHER_CHANNEL, SELF_MARKER, SEND_TOOL, Scratch, ScriptedReply,
    cursor_for, extract_nonce, is_valid_nonce, nonce_seq, reply_http_status, reply_list,
    reply_plain_refusal, reply_profile, reply_rpc_error, reply_send, reply_tool_error, root_item,
};

#[test]
fn at8_self_filter_sent_ids_marker_and_ae_prefix() {
    let scratch = Scratch::new("at8-self");
    let trigger = root_item("at8-trig", BASE_TIME, FAKE_ACCOUNT, "/list");
    let edited_sent = root_item(
        "created-self-01",
        BASE_TIME + 5,
        FAKE_ACCOUNT,
        "edited without marker",
    );
    let by_marker = root_item(
        "untracked-marker",
        BASE_TIME + 6,
        FAKE_ACCOUNT,
        &format!("bridge post {SELF_MARKER}"),
    );
    let by_prefix = root_item(
        "untracked-prefix",
        BASE_TIME + 7,
        FAKE_ACCOUNT,
        "[ae aaaaaaaa-b] text",
    );
    let genuine = root_item(
        "genuine-owner",
        BASE_TIME + 8,
        FAKE_ACCOUNT,
        "real owner ask",
    );

    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![trigger], false, None),
            reply_list(
                vec![edited_sent, by_marker, by_prefix, genuine],
                false,
                None,
            ),
        ],
        vec![reply_send("created-self-01")],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");

    let c1 = worker.cycle(BASE_TIME + 10, &world, &effects);
    assert_eq!(c1.posted, 1, "answer posted and recorded in sent-ids");
    let sent = gw.sent_bodies();
    let nonce = extract_nonce(&sent[0]).expect("send carries [ae <nonce>] prefix");
    assert!(is_valid_nonce(&nonce), "valid base32 nonce: {nonce}");

    let c2 = worker.cycle(BASE_TIME + 70, &world, &effects);
    assert_eq!(c2.asked, 1, "only the genuine owner root is asked");
    assert_eq!(effects.asks()[0].text, "real owner ask");
}

fn drive_ambiguous_case(tag: &str, send_reply: ScriptedReply, expect_send_halt: bool) {
    let scratch = Scratch::new(tag);
    let trig = root_item(&format!("trig-{tag}"), BASE_TIME, FAKE_ACCOUNT, "/list");
    // Both a late root (after intent) and an early clock-skew root (before intent, still >= H).
    let late_edited = root_item(
        &format!("late-{tag}"),
        BASE_TIME + 300,
        FAKE_ACCOUNT,
        "edited late",
    );
    let early_edited = root_item(
        &format!("early-{tag}"),
        BASE_TIME - 300,
        FAKE_ACCOUNT,
        "edited early",
    );
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![trig], false, None),
            reply_list(vec![early_edited, late_edited], false, None),
        ],
        vec![send_reply],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");

    let c1 = worker.cycle(BASE_TIME + 10, &world, &effects);
    assert_eq!(c1.posted, 0, "ambiguous send returns no created id");
    assert_eq!(
        worker.status().unresolved.len(),
        1,
        "intent stays unresolved"
    );
    let nonce = worker.status().unresolved[0].clone();
    if expect_send_halt {
        assert!(worker.status().halts.contains(&Halt::Send));
    }

    let c2 = worker.cycle(BASE_TIME + 70, &world, &effects);
    assert_eq!(
        c2.asked, 0,
        "all unknown roots must be held regardless of timestamp"
    );
    assert_eq!(c2.held, 2, "both early and late roots held");
    assert!(
        c2.notices.iter().any(
            |n| matches!(n, Notice::Held { nonce: n_id, count } if *n_id == nonce && *count == 2)
        ),
        "held notice must name unresolved nonce and held count: {:?}",
        c2.notices
    );
}

#[test]
fn at9_ambiguous_sends_hold_all_unknown_roots_regardless_of_timestamp() {
    // AT9 (i)-(ii): dropped response + both late and early clock-skew edited roots.
    drive_ambiguous_case("at9-drop", ScriptedReply::DropAfterRead, false);
    // AT9 (iii): gateway accepts send and answers JSON-RPC internal error -> ambiguous.
    drive_ambiguous_case("at9-rpc", reply_rpc_error(-32603, "internal error"), false);
    // AT9 (iv): plain refusal text -> ambiguous AND send halt.
    drive_ambiguous_case(
        "at9-refused",
        reply_plain_refusal("approval required"),
        true,
    );
    // HTTP 5xx on a send is also ambiguous and holds ingress.
    drive_ambiguous_case(
        "at9-503",
        reply_http_status(503, "Service Unavailable", b"down"),
        false,
    );
}

#[test]
fn at9_nonce_reconciliation_duplicate_nonce_and_same_root_across_pages() {
    let scratch = Scratch::new("at9-recon");
    let trig = root_item("recon-trig", BASE_TIME, FAKE_ACCOUNT, "/list");
    let held_owner = root_item("recon-owner", BASE_TIME + 20, FAKE_ACCOUNT, "do this next");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![trig], false, None)],
        vec![ScriptedReply::DropAfterRead],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    let nonce = worker.status().unresolved[0].clone();

    // AT9 (v): two distinct roots carry the same nonce -> stays unresolved, DuplicateNonce notice.
    let dup_a = root_item(
        "dup-1",
        BASE_TIME + 6,
        FAKE_ACCOUNT,
        &format!("[ae {nonce}] a"),
    );
    let dup_b = root_item(
        "dup-2",
        BASE_TIME + 7,
        FAKE_ACCOUNT,
        &format!("[ae {nonce}] b"),
    );
    let foreign_spoof = root_item(
        "for-1",
        BASE_TIME + 8,
        FOREIGN_USER,
        &format!("[ae {nonce}] x"),
    );
    gw.push_list(reply_list(
        vec![dup_a.clone(), dup_b, held_owner.clone()],
        false,
        None,
    ));
    let c_dup = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(c_dup.asked, 0, "duplicate nonce must not release hold");
    assert_eq!(worker.status().unresolved, vec![nonce.clone()]);
    assert!(c_dup.notices.contains(&Notice::DuplicateNonce {
        nonce: nonce.clone()
    }));

    // Foreign sender carrying the nonce alone does NOT resolve it.
    gw.push_list(reply_list(
        vec![foreign_spoof, held_owner.clone()],
        false,
        None,
    ));
    let _ = worker.cycle(BASE_TIME + 95, &world, &effects);
    assert_eq!(worker.status().unresolved, vec![nonce]);

    // Same owner root seen on two pages of one scan counts ONCE -> resolves cleanly.
    let cur = cursor_for(FAKE_TEAM, FAKE_CHANNEL, "recon-p2");
    gw.push_list(reply_list(vec![dup_a.clone()], true, Some(&cur)));
    gw.push_list(reply_list(vec![dup_a, held_owner.clone()], false, None));
    let c_ok = worker.cycle(BASE_TIME + 125, &world, &effects);
    assert!(
        worker.status().unresolved.is_empty(),
        "single distinct root resolves intent"
    );
    gw.push_list(reply_list(vec![held_owner], false, None));
    let c_after = worker.cycle(BASE_TIME + 185, &world, &effects);
    assert_eq!(
        c_ok.asked + c_after.asked,
        1,
        "held owner root asked once after resolution"
    );
    // Exact-once settlement across revive: settled ledger post must not retry on reopen.
    let sends_after_recon = gw.sent_bodies().len();
    drop(worker);
    gw.push_profile(reply_profile(FAKE_ACCOUNT));
    gw.push_list(reply_list(vec![], false, None));
    let mut revived = Worker::open(
        scratch.client(&gw.endpoint),
        &scratch.state,
        BASE_TIME + 200,
    )
    .expect("reopen after recon");
    let c_rev = revived.cycle(BASE_TIME + 245, &world, &effects);
    assert_eq!(c_rev.posted, 0);
    assert_eq!(
        gw.sent_bodies().len(),
        sends_after_recon,
        "settled post must never retry after nonce reconciliation and revive"
    );
}

fn push_pages_with_first(gw: &FakeGateway, prefix: &str, count: usize, first: &crate::json::Value) {
    for p in 1..=count {
        let items = if p == 1 { vec![first.clone()] } else { vec![] };
        let cur = cursor_for(FAKE_TEAM, FAKE_CHANNEL, &format!("{prefix}{}", p + 1));
        gw.push_list(reply_list(items, true, Some(&cur)));
    }
}

#[test]
fn at9_nonce_candidates_survive_page_20_21_revive_and_clear_on_cursor_restart() {
    let scratch = Scratch::new("at9-cand");
    let trig = root_item("cand-trig", BASE_TIME, FAKE_ACCOUNT, "/list");
    let gw = FakeGateway::by_tool(
        vec![
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
        ],
        vec![reply_list(vec![trig], false, None)],
        vec![ScriptedReply::DropAfterRead],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut w =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = w.cycle(BASE_TIME + 5, &world, &effects);
    let nonce = w.status().unresolved[0].clone();
    let match_a = root_item(
        "cand-a",
        BASE_TIME + 6,
        FAKE_ACCOUNT,
        &format!("[ae {nonce}] a"),
    );
    let match_b = root_item(
        "cand-b",
        BASE_TIME + 7,
        FAKE_ACCOUNT,
        &format!("[ae {nonce}] b"),
    );

    // Scan 1 (21 pages, revive between 20 and 21): match_a on p1 + match_b on p21 -> DuplicateNonce.
    push_pages_with_first(&gw, "s1p", 20, &match_a);
    gw.push_list(reply_list(vec![match_b.clone()], false, None));
    let _ = w.cycle(BASE_TIME + 65, &world, &effects);
    drop(w);

    let mut w2 = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 70)
        .expect("reopen s1p21");
    let c_dup = w2.cycle(BASE_TIME + 125, &world, &effects);
    assert!(
        c_dup.notices.contains(&Notice::DuplicateNonce {
            nonce: nonce.clone()
        }),
        "p1 match must survive page 20/21 revive and collide with p21 match"
    );
    assert_eq!(w2.status().unresolved, vec![nonce]);

    // Scan 2: match_a on p1, p20 cursor expiry resets & CLEARS candidates; restarted scan sees
    // ONLY match_b on p1 and match_b again on p21 across revive -> distinct count 1 -> resolves!
    push_pages_with_first(&gw, "s2p", 19, &match_a);
    gw.push_list(reply_tool_error(LIST_TOOL, "invalid_argument expired"));
    push_pages_with_first(&gw, "s2rp", 20, &match_b);
    gw.push_list(reply_list(vec![match_b], false, None));

    let c_rst = w2.cycle(BASE_TIME + 185, &world, &effects);
    assert!(c_rst.notices.contains(&Notice::CursorRestart));
    drop(w2);

    let mut w3 = Worker::open(
        scratch.client(&gw.endpoint),
        &scratch.state,
        BASE_TIME + 190,
    )
    .expect("reopen after cursor restart");
    let _ = w3.cycle(BASE_TIME + 245, &world, &effects);
    drop(w3);

    let mut w4 = Worker::open(
        scratch.client(&gw.endpoint),
        &scratch.state,
        BASE_TIME + 250,
    )
    .expect("reopen p21");
    let _ = w4.cycle(BASE_TIME + 305, &world, &effects);
    assert!(
        w4.status().unresolved.is_empty(),
        "cursor restart clears old candidate and repeated match_b across revive resolves once"
    );
}

#[test]
fn at9_resolve_sent_records_id_before_clearing_and_not_sent_retries() {
    let scratch = Scratch::new("at9-resolve");
    let trig = root_item("res-trig", BASE_TIME, FAKE_ACCOUNT, "/list");
    let edited = root_item(
        "edited-created-id",
        BASE_TIME + 6,
        FAKE_ACCOUNT,
        "edited drop all",
    );
    let real_ask = root_item("res-ask", BASE_TIME + 8, FAKE_ACCOUNT, "held real ask");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![trig], false, None),
            reply_list(vec![edited.clone(), real_ask.clone()], false, None),
            reply_list(vec![edited, real_ask], false, None),
        ],
        vec![ScriptedReply::DropAfterRead],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    let nonce = worker.status().unresolved[0].clone();

    let held = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(held.asked, 0);

    // AT9 (vi) sent: adds edited-created-id to sent-ids before clearing -> never asked.
    worker
        .resolve(&nonce, Resolution::Sent("edited-created-id".to_owned()))
        .expect("resolve sent");
    assert!(worker.status().unresolved.is_empty());
    let released = worker.cycle(BASE_TIME + 125, &world, &effects);
    assert_eq!(
        released.asked, 1,
        "only real_ask asked; edited root skipped via sent-ids"
    );
    assert_eq!(effects.asks()[0].text, "held real ask");

    // AT9 (vi) not-sent: resolves without adding an id, owed post retries under a NEW nonce.
    let trig2 = root_item("res-trig-2", BASE_TIME + 130, FAKE_ACCOUNT, "/list");
    gw.push_list(reply_list(vec![trig2], false, None));
    gw.push_send(ScriptedReply::DropAfterRead);
    let _ = worker.cycle(BASE_TIME + 185, &world, &effects);
    let nonce2 = worker.status().unresolved[0].clone();
    assert_ne!(nonce2, nonce);

    worker
        .resolve(&nonce2, Resolution::NotSent)
        .expect("resolve not-sent");
    assert!(worker.status().unresolved.is_empty());
    gw.push_list(reply_list(vec![], false, None));
    gw.push_send(reply_send("retried-created-id"));
    let retried = worker.cycle(BASE_TIME + 245, &world, &effects);
    assert_eq!(retried.posted, 1, "not-sent retries owed post");
    let bodies = gw.sent_bodies();
    let retry_nonce = extract_nonce(bodies.last().expect("retried send")).expect("nonce");
    assert_ne!(retry_nonce, nonce2, "retry uses a fresh nonce");
}

#[test]
fn at9_sent_ids_write_failure_blocks_all_calls_until_written() {
    let scratch = Scratch::new("at9-sentfail");
    let trig = root_item("sf-trig", BASE_TIME, FAKE_ACCOUNT, "/list");
    let edited = root_item("sf-created", BASE_TIME + 6, FAKE_ACCOUNT, "edited post");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![trig], false, None),
            reply_list(vec![edited], false, None),
        ],
        vec![],
    );
    let client = scratch.client(&gw.endpoint);
    let target_dir = scratch.target_dir(client.settings());
    let sent_ids_path = target_dir.join("sent-ids");
    let lock_file = sent_ids_path.clone();
    let lock_dir = target_dir.clone();
    gw.push_send(ScriptedReply::WithHook {
        hook: Box::new(move || {
            fs::set_permissions(&lock_file, fs::Permissions::from_mode(0o400))
                .expect("make sent-ids read-only");
            fs::set_permissions(&lock_dir, fs::Permissions::from_mode(0o500))
                .expect("make target dir read-only");
        }),
        reply: Box::new(reply_send("sf-created")),
    });

    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker = Worker::open(client, &scratch.state, BASE_TIME).expect("open worker");

    let c1 = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert!(
        c1.notices.contains(&Notice::SentIdsUnwritten),
        "failed sent-ids write must emit SentIdsUnwritten"
    );
    let reqs_after_fail = gw.requests().len();

    // While sent-ids stays unwritable, ZERO wire calls (list or send) may happen.
    let _ = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(
        gw.requests().len(),
        reqs_after_fail,
        "zero calls while sent-ids unwritten"
    );

    // Restore writable: next cycle flushes in-memory id to sent-ids and resumes cleanly.
    fs::set_permissions(&target_dir, fs::Permissions::from_mode(0o700)).expect("restore dir 0700");
    fs::set_permissions(&sent_ids_path, fs::Permissions::from_mode(0o600)).expect("restore 0600");
    let c3 = worker.cycle(BASE_TIME + 125, &world, &effects);
    assert_eq!(
        c3.asked, 0,
        "sf-created persisted to sent-ids and never asked"
    );
    assert!(
        gw.requests().len() > reqs_after_fail,
        "polling resumed after flush"
    );
}

#[test]
fn send_crash_order_s1_to_s3_burns_seq_and_retries_cleanly() {
    for (tag, point) in [
        ("s1-seq", Crash::Seq),
        ("s2-prep", Crash::Prepared),
        ("s3-bound", Crash::Bound),
    ] {
        let scratch = Scratch::new(tag);
        let base_trig = root_item(&format!("base-{tag}"), BASE_TIME, FAKE_ACCOUNT, "/list");
        let crash_trig = root_item(&format!("cs-{tag}"), BASE_TIME + 5, FAKE_ACCOUNT, "/list");
        let gw = FakeGateway::by_tool(
            vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
            vec![
                reply_list(vec![base_trig], false, None),
                reply_list(vec![crash_trig], false, None),
                reply_list(vec![], false, None),
            ],
            vec![reply_send("base-created"), reply_send("after-crash")],
        );
        let world = FakeWorld::with_orch(&scratch.root);
        let effects = FakeEffects::new();
        let mut w =
            Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open");
        assert_eq!(w.cycle(BASE_TIME + 2, &world, &effects).posted, 1);
        let seq0 = nonce_seq(&extract_nonce(&gw.sent_bodies()[0]).expect("base nonce"));

        w.crash_at(point);
        let _ = w.cycle(BASE_TIME + 10, &world, &effects);
        drop(w);

        let mut rev = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 20)
            .expect("reopen");
        assert!(rev.status().unresolved.is_empty(), "{tag}: no hold");
        let c2 = rev.cycle(BASE_TIME + 65, &world, &effects);
        assert_eq!(c2.posted, 1, "{tag}: owed post settles after reopen");
        let bodies = gw.sent_bodies();
        assert_eq!(bodies.len(), 2, "{tag}: base + one post-crash send");
        let seq_after = nonce_seq(&extract_nonce(&bodies[1]).expect("retry nonce"));
        assert!(
            seq_after > seq0 + 1,
            "{tag}: crashed seq {} must be burned (got {seq_after})",
            seq0 + 1
        );
    }
}

#[test]
fn send_crash_order_s4_holds_and_s6_s7_skip_created_id_while_asking_owner() {
    // s4 (Dispatched): unresolved on reopen and holds genuine unknown owner ask.
    let s4 = Scratch::new("s4-disp");
    let gw4 = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(
                vec![root_item("cs-s4", BASE_TIME, FAKE_ACCOUNT, "/list")],
                false,
                None,
            ),
            reply_list(
                vec![root_item(
                    "s4-ask",
                    BASE_TIME + 15,
                    FAKE_ACCOUNT,
                    "held ask",
                )],
                false,
                None,
            ),
        ],
        vec![reply_send("never-called")],
    );
    let world4 = FakeWorld::with_orch(&s4.root);
    let eff4 = FakeEffects::new();
    let mut w4 = Worker::open(s4.client(&gw4.endpoint), &s4.state, BASE_TIME).expect("open");
    w4.crash_at(Crash::Dispatched);
    let _ = w4.cycle(BASE_TIME + 5, &world4, &eff4);
    drop(w4);
    let mut rev4 =
        Worker::open(s4.client(&gw4.endpoint), &s4.state, BASE_TIME + 10).expect("reopen");
    assert_eq!(rev4.status().unresolved.len(), 1);
    let c4 = rev4.cycle(BASE_TIME + 65, &world4, &eff4);
    assert_eq!(c4.asked, 0, "s4 hold blocks genuine owner ask");
    assert_eq!(c4.held, 1, "genuine owner ask counted as held");
    assert_eq!(gw4.sent_bodies().len(), 0, "s4 never auto-resends");

    // s6 (SentId) & s7 (Settled): reopen skips edited created-id via sent-ids and asks genuine root.
    for (tag, point) in [("s6-sentid", Crash::SentId), ("s7-settled", Crash::Settled)] {
        let s = Scratch::new(tag);
        let edited = root_item("cs-created-1", BASE_TIME + 12, FAKE_ACCOUNT, "edited self");
        let owner = root_item("after-s6-ask", BASE_TIME + 15, FAKE_ACCOUNT, "genuine ask");
        let gw = FakeGateway::by_tool(
            vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
            vec![
                reply_list(
                    vec![root_item(
                        &format!("cs-{tag}"),
                        BASE_TIME,
                        FAKE_ACCOUNT,
                        "/list",
                    )],
                    false,
                    None,
                ),
                reply_list(vec![edited, owner], false, None),
            ],
            vec![reply_send("cs-created-1"), reply_send("unexpected-dup")],
        );
        let world = FakeWorld::with_orch(&s.root);
        let eff = FakeEffects::new();
        let mut w = Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME).expect("open");
        w.crash_at(point);
        let _ = w.cycle(BASE_TIME + 5, &world, &eff);
        drop(w);

        let mut rev =
            Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME + 10).expect("reopen");
        assert!(
            rev.status().unresolved.is_empty(),
            "{tag}: resolved from sent-ids"
        );
        let c2 = rev.cycle(BASE_TIME + 65, &world, &eff);
        assert_eq!(c2.posted, 0, "{tag}: no duplicate post");
        assert_eq!(gw.sent_bodies().len(), 1, "{tag}: exact one send total");
        assert_eq!(
            c2.asked, 1,
            "{tag}: genuine ask carried while edited created-id skipped"
        );
        assert_eq!(eff.asks()[0].text, "genuine ask");
    }
}

#[test]
fn resolve_sent_crash_at_sent_id_and_settled_recovers_cleanly() {
    for (tag, point) in [("rs-sentid", Crash::SentId), ("rs-settled", Crash::Settled)] {
        let s = Scratch::new(tag);
        let trig = root_item(&format!("r-{tag}"), BASE_TIME, FAKE_ACCOUNT, "/list");
        let edited = root_item("manual-id", BASE_TIME + 12, FAKE_ACCOUNT, "edited manual");
        let owner = root_item("after-rs", BASE_TIME + 15, FAKE_ACCOUNT, "real ask");
        let gw = FakeGateway::by_tool(
            vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
            vec![
                reply_list(vec![trig], false, None),
                reply_list(vec![edited, owner], false, None),
            ],
            vec![ScriptedReply::DropAfterRead, reply_send("unexpected-dup")],
        );
        let world = FakeWorld::with_orch(&s.root);
        let eff = FakeEffects::new();
        let mut w = Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME).expect("open");
        let _ = w.cycle(BASE_TIME + 5, &world, &eff);
        let nonce = w.status().unresolved[0].clone();
        w.crash_at(point);
        let _ = w.resolve(&nonce, Resolution::Sent("manual-id".to_owned()));
        drop(w);

        let mut rev =
            Worker::open(s.client(&gw.endpoint), &s.state, BASE_TIME + 10).expect("reopen");
        assert!(
            rev.status().unresolved.is_empty(),
            "{tag}: resolve completes on open"
        );
        let c2 = rev.cycle(BASE_TIME + 65, &world, &eff);
        assert_eq!(c2.posted, 0, "{tag}: settled post must not re-send");
        assert_eq!(
            gw.sent_bodies().len(),
            1,
            "{tag}: only the initial dropped send"
        );
        assert_eq!(
            c2.asked, 1,
            "{tag}: manual-id skipped via sent-ids, real ask carried"
        );
        assert_eq!(eff.asks()[0].text, "real ask");
    }
}

#[test]
fn r5_outbound_only_hour_resend_and_enabling_ingress_holds_edited_root() {
    let scratch = Scratch::new("r5-outbound");
    let trig = root_item("ob-trig", BASE_TIME, FAKE_ACCOUNT, "/list");
    // Late creation near ingress re-enable (>= H = BASE_TIME + 3400, <= cycle now = BASE_TIME + 4010).
    let edited = root_item(
        "ob-created-1",
        BASE_TIME + 3900,
        FAKE_ACCOUNT,
        "edited lost post",
    );
    let fresh = root_item("ob-owner", BASE_TIME + 4000, FAKE_ACCOUNT, "new ask");
    let gw = FakeGateway::by_tool(
        vec![
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
        ],
        vec![
            reply_list(vec![trig], false, None),
            reply_list(vec![edited, fresh], false, None),
        ],
        vec![
            reply_tool_error(SEND_TOOL, "rate_limited Retry after 60 seconds."),
            ScriptedReply::DropAfterRead,
            reply_send("ob-created-2"),
        ],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();

    // Step 1: pin an owed answer while ingress is enabled, send hits rate_limited (not-sent).
    let mut w_in =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = w_in.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(w_in.status().not_before, Some(BASE_TIME + 65));
    drop(w_in);

    // Step 2: reopen outbound-only (same digest, allowed_user_ids empty) -> ZERO list calls.
    let lists_before = gw.list_cursors().len();
    let mut w_out = Worker::open(
        scratch.client_outbound_only(&gw.endpoint),
        &scratch.state,
        BASE_TIME + 70,
    )
    .expect("open outbound-only");
    let _ = w_out.cycle(BASE_TIME + 70, &world, &effects);
    assert_eq!(
        gw.list_cursors().len(),
        lists_before,
        "outbound-only makes zero list calls"
    );
    assert_eq!(
        w_out.status().unresolved.len(),
        1,
        "lost response stays unresolved"
    );
    let first_nonce = w_out.status().unresolved[0].clone();

    // Before 1 hour: no re-send yet. After 1 hour: re-sends under NEW nonce; old stays unresolved.
    let _ = w_out.cycle(BASE_TIME + 70 + 3500, &world, &effects);
    assert_eq!(gw.sent_bodies().len(), 2, "no resend before 1 hour");
    let c_resend = w_out.cycle(BASE_TIME + 70 + 3601, &world, &effects);
    assert_eq!(c_resend.posted, 1, "owed settlement re-sent after 1 hour");
    assert_eq!(
        gw.list_cursors().len(),
        lists_before,
        "still zero list calls"
    );
    let second_nonce = extract_nonce(gw.sent_bodies().last().expect("resend")).expect("nonce");
    assert_ne!(second_nonce, first_nonce, "1h resend uses a new nonce");
    assert_eq!(
        w_out.status().unresolved,
        vec![first_nonce.clone()],
        "old intent never erased"
    );
    drop(w_out);

    // Step 3: re-enable ingress (same digest) -> first scan holds edited root and new ask.
    let mut w_back = Worker::open(
        scratch.client(&gw.endpoint),
        &scratch.state,
        BASE_TIME + 4000,
    )
    .expect("reopen with ingress");
    let c_back = w_back.cycle(BASE_TIME + 4010, &world, &effects);
    assert_eq!(
        c_back.asked, 0,
        "enabling ingress keeps unresolved hold in force"
    );
    assert_eq!(
        c_back.held, 2,
        "both edited root and fresh ask must be held"
    );
    assert!(
        scratch.stale_text().is_empty(),
        "edited root >= H must be held, not disposed as stale"
    );
}

#[test]
fn r5_provenance_store_reuse_a_to_b_to_a_and_old_nonce_outside_horizon() {
    let scratch = Scratch::new("r5-aba");
    let trig1 = root_item("aba-1", BASE_TIME, FAKE_ACCOUNT, "/list");
    let trig2 = root_item("aba-2", BASE_TIME + 1, FAKE_ACCOUNT, "/list");
    let gw = FakeGateway::by_tool(
        vec![
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
        ],
        vec![reply_list(vec![trig1, trig2], false, None)],
        vec![reply_send("sent-old-a"), ScriptedReply::DropAfterRead],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();

    // Target A: one known sent-id (`sent-old-a`) + one unresolved intent (`nonce_a`).
    let mut w_a =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open A");
    let _ = w_a.cycle(BASE_TIME + 5, &world, &effects);
    let old_nonce = extract_nonce(&gw.sent_bodies()[0]).expect("old nonce");
    let nonce_a = w_a.status().unresolved[0].clone();
    drop(w_a);

    // Simulate T5 rebaseline to Target B: remove binding & progress, keep targets/<digest_A>/.
    for name in ["binding", "scan", "seen", "halt", "current_target"] {
        let _ = fs::remove_file(scratch.state.join(name));
    }
    let _ = fs::remove_dir_all(scratch.state.join("ingress"));
    scratch.write_target(FAKE_TEAM, OTHER_CHANNEL);
    let w_b =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 20).expect("open B");
    assert!(
        w_b.status().unresolved.is_empty(),
        "target B has its own clean store"
    );
    drop(w_b);

    // Simulate rebaseline back to Target A: remove binding & progress, keep targets/<digest_A>/.
    for name in ["binding", "scan", "seen", "halt", "current_target"] {
        let _ = fs::remove_file(scratch.state.join(name));
    }
    let _ = fs::remove_dir_all(scratch.state.join("ingress"));
    scratch.write_target(FAKE_TEAM, FAKE_CHANNEL);

    let later = BASE_TIME + 26 * 3600;
    let mut w_a2 =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, later).expect("return A");
    assert_eq!(
        w_a2.status().unresolved,
        vec![nonce_a.clone()],
        "A hold restored on return"
    );

    // Known root `sent-old-a` carrying `nonce_a` (or old nonce outside H) NEVER settles `nonce_a`.
    let known_spoof = root_item(
        "sent-old-a",
        later,
        FAKE_ACCOUNT,
        &format!("[ae {nonce_a}] spoof"),
    );
    let old_root = root_item(
        "old-outside-h",
        BASE_TIME,
        FAKE_ACCOUNT,
        &format!("[ae {old_nonce}] old"),
    );
    let unknown_ask = root_item("aba-ask", later + 1, FAKE_ACCOUNT, "held on A");
    gw.push_list(reply_list(
        vec![known_spoof, old_root, unknown_ask.clone()],
        false,
        None,
    ));
    let c_held = w_a2.cycle(later + 5, &world, &effects);
    assert_eq!(c_held.asked, 0, "known sent-id cannot settle fresh intent");
    assert_eq!(w_a2.status().unresolved, vec![nonce_a.clone()]);

    // Late new root carrying `[ae <nonce_a>] ` settles `nonce_a`.
    let genuine_match = root_item(
        "new-root-a",
        later + 2,
        FAKE_ACCOUNT,
        &format!("[ae {nonce_a}] ok"),
    );
    gw.push_list(reply_list(vec![genuine_match, unknown_ask], false, None));
    let _ = w_a2.cycle(later + 65, &world, &effects);
    assert!(
        w_a2.status().unresolved.is_empty(),
        "new root settles fresh intent"
    );
}

#[test]
fn resolve_refusals_and_known_id_rejection_across_concurrent_intents() {
    let scratch = Scratch::new("res-conc");
    let t1 = root_item("rc-1", BASE_TIME, FAKE_ACCOUNT, "/list");
    let t2 = root_item("rc-2", BASE_TIME + 1, FAKE_ACCOUNT, "/list");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![t1, t2], false, None)],
        vec![
            ScriptedReply::DropAfterRead,
            ScriptedReply::DropAfterRead,
            reply_send("rc-retried-2"),
        ],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut w =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open");
    let _ = w.cycle(BASE_TIME + 5, &world, &effects);
    // Design 2.9 permits backoff after the first transport failure; run a follow-up cycle >60s later.
    if w.status().unresolved.len() < 2 {
        gw.push_list(reply_list(vec![], false, None));
        let _ = w.cycle(BASE_TIME + 70, &world, &effects);
    }

    let unres = w.status().unresolved;
    assert_eq!(
        unres.len(),
        2,
        "both owed answers dispatched and unresolved"
    );
    let (n1, n2) = (unres[0].clone(), unres[1].clone());
    assert_ne!(n1, n2, "distinct unresolved nonces");
    assert_eq!(
        w.resolve("aaaaaaaa-z", Resolution::NotSent),
        Err(ResolveError::NotUnresolved)
    );
    w.resolve(&n1, Resolution::Sent("rc-id-1".to_owned()))
        .expect("resolve n1");
    assert_eq!(w.status().unresolved, vec![n2.clone()]);
    assert_eq!(
        w.resolve(&n1, Resolution::NotSent),
        Err(ResolveError::NotUnresolved)
    );
    assert_eq!(
        w.resolve(&n2, Resolution::Sent("rc-id-1".to_owned())),
        Err(ResolveError::KnownId)
    );

    let spoof = root_item(
        "rc-id-1",
        BASE_TIME + 80,
        FAKE_ACCOUNT,
        &format!("[ae {n2}] spoof"),
    );
    gw.push_list(reply_list(vec![spoof], false, None));
    let _ = w.cycle(BASE_TIME + 135, &world, &effects);
    assert_eq!(
        w.status().unresolved,
        vec![n2.clone()],
        "known id on scan rejected"
    );

    w.resolve(&n2, Resolution::NotSent)
        .expect("resolve n2 not-sent");
    gw.push_list(reply_list(vec![], false, None));
    let c3 = w.cycle(BASE_TIME + 200, &world, &effects);
    assert_eq!(c3.posted, 1, "not-sent retries second owed answer");
    let retry_nonce = extract_nonce(gw.sent_bodies().last().expect("retried")).expect("nonce");
    assert_ne!(retry_nonce, n2);
}

#[test]
fn episode_seq_old_intent_settles_ended_episode_without_settling_next() {
    let scratch = Scratch::new("ep-seq-sent");
    let np1 = root_item("ep-np1", BASE_TIME, FAKE_ACCOUNT, "bad\nline");
    let np2 = root_item("ep-np2", BASE_TIME + 100, FAKE_ACCOUNT, "bad\nline2");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![np1], false, None),
            reply_list(vec![], false, None),
            reply_list(vec![np2], false, None),
        ],
        vec![ScriptedReply::DropAfterRead, ScriptedReply::DropAfterRead],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut w =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open");

    // Episode 1 opens and dispatches ambiguous n1; clean scan closes episode 1 while n1 stays unresolved.
    let _ = w.cycle(BASE_TIME + 5, &world, &effects);
    let n1 = w.status().unresolved[0].clone();
    let _ = w.cycle(BASE_TIME + 70, &world, &effects);
    assert_eq!(w.status().unresolved, vec![n1.clone()]);

    // Resolve n1 after episode 1 ended; next nonplain root opens episode 2 under fresh n2.
    w.resolve(&n1, Resolution::Sent("ep1-id".to_owned()))
        .expect("resolve ended ep 1");
    assert!(w.status().unresolved.is_empty());
    let _ = w.cycle(BASE_TIME + 135, &world, &effects);
    let n2 = w.status().unresolved[0].clone();
    assert_ne!(n2, n1);
    assert_eq!(
        w.resolve(&n2, Resolution::Sent("ep1-id".to_owned())),
        Err(ResolveError::KnownId)
    );
    let spoof = root_item(
        "ep1-id",
        BASE_TIME + 140,
        FAKE_ACCOUNT,
        &format!("[ae {n2}] spoof"),
    );
    gw.push_list(reply_list(vec![spoof], false, None));
    let _ = w.cycle(BASE_TIME + 200, &world, &effects);
    assert_eq!(w.status().unresolved, vec![n2]);
    assert!(!gw.tool_names().is_empty());
}

#[test]
fn ended_episode_remains_owed_after_not_sent_while_next_episode_opens() {
    let scratch = Scratch::new("ep-seq-notsent");
    let np1 = root_item("epn-1", BASE_TIME, FAKE_ACCOUNT, "bad\nline");
    let np2 = root_item("epn-2", BASE_TIME + 100, FAKE_ACCOUNT, "bad\nline2");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![np1], false, None),
            reply_list(vec![], false, None),
            reply_list(vec![np2], false, None),
            reply_list(vec![], false, None),
        ],
        vec![
            ScriptedReply::DropAfterRead,
            reply_send("ep1-retry-ok"),
            reply_send("ep2-fresh-ok"),
        ],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut w =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open");

    // Episode 1 hits ambiguous n1; clean scan ends episode 1 while n1 is still unresolved.
    let _ = w.cycle(BASE_TIME + 5, &world, &effects);
    let n1 = w.status().unresolved[0].clone();
    let _ = w.cycle(BASE_TIME + 70, &world, &effects);
    assert_eq!(w.status().unresolved, vec![n1.clone()]);

    // Resolve n1 NotSent: ended episode 1 stays owed; next cycle retries ep 1 AND posts new ep 2.
    w.resolve(&n1, Resolution::NotSent)
        .expect("resolve not-sent");
    let c3 = w.cycle(BASE_TIME + 135, &world, &effects);
    assert_eq!(
        c3.posted, 2,
        "ended episode 1 retries and new episode 2 posts"
    );
    let bodies = gw.sent_bodies();
    assert_eq!(bodies.len(), 3, "1 dropped + 2 distinct succeeded posts");
    let retry_n = extract_nonce(&bodies[1]).expect("ep1 retry nonce");
    let ep2_n = extract_nonce(&bodies[2]).expect("ep2 nonce");
    assert_ne!(retry_n, n1);
    assert_ne!(ep2_n, n1);
    assert_ne!(retry_n, ep2_n);
    drop(w);

    let mut rev = Worker::open(
        scratch.client(&gw.endpoint),
        &scratch.state,
        BASE_TIME + 150,
    )
    .expect("reopen");
    assert_eq!(rev.cycle(BASE_TIME + 200, &world, &effects).posted, 0);
    assert_eq!(gw.sent_bodies().len(), 3, "no extra post after revive");
}
