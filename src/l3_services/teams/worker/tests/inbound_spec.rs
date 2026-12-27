//! AT1 (real `Live`, `SharedChat`, and `submit_external`), AT2, AT3, AT4, AT21,
//! and the section 2.5.4 fallback and strict journal sensor.

use std::fs;
use std::path::{Path, PathBuf};

use crate::inventory::ServerId;
use crate::json::{self, Value};
use crate::meta::Selector;
use crate::teams::{Live, Notice, Unreadable, Worker, journal_claimed, journal_replayed};
use crate::telegram::inbound::{Knobs, Refusal, Submitted};
use crate::time::Timestamp;
use crate::tmux::{ObservedViewer, OptionReading, SessionIdentity};
use crate::tracked::{self, IdentityTriple, Resolved};

use super::Crash;
use super::fixture::{
    BASE_TIME, COLLIDE_32_A, COLLIDE_32_B, COLLIDE_64_A, COLLIDE_64_B, FAKE_ACCOUNT, FakeEffects,
    FakeGateway, FakeWorld, ORCH_SID, OTHER_SID, Scratch, ScriptedReply, fnv64, fnv64_hex,
    iso_time, reply_list, reply_profile, reply_send, root_item, session,
};

struct ClearTrackedHooks;

impl Drop for ClearTrackedHooks {
    fn drop(&mut self) {
        tracked::clear_test_hooks();
    }
}

fn setup_real_session(root: &Path, name: &str, sid: &str) -> (PathBuf, PathBuf) {
    let dir = root.join("sessions").join(name);
    fs::create_dir_all(dir.join("messages")).expect("create session dir");
    let socket = root.join(format!("{name}-socket"));
    // The test world supplies the default route. The tracked delivery fixture is
    // an ordinary session, so it needs no live orchestrator socket proof.
    fs::write(
        dir.join("meta"),
        format!(
            "schema=2\nsession={name}\nsession_id={sid}\nlayout=lead-pair\n\
             seat.main=lead\nseat.worker.0=colead\nlaunch_id.main=fixture-launch\n\
             tmux_server_kind=socket\ntmux_server={}\n",
            socket.display()
        ),
    )
    .expect("write session meta");
    (dir, socket)
}

fn install_tracked_hooks(
    dir: &Path,
    socket: &Path,
    name: &str,
    sid: &str,
    req_id: &str,
    body: &str,
) {
    let caller = tracked::CONSOLE_DISPLAY;
    let composed = tracked::compose(tracked::Kind::Ask, req_id, caller, body, "./reply fixture");
    let frame = crate::provenance::first_line(&crate::provenance::peer(caller), &composed);
    let stored = dir
        .join("messages")
        .join(format!("{req_id}.ask.0000aa.txt"));
    fs::write(&stored, &frame).expect("write stored ask");
    tracked::clear_test_hooks();
    tracked::set_test_address_observation(
        ObservedViewer {
            slot: Some("main".to_owned()),
            session: Some(name.to_owned()),
            agent: Some("lead".to_owned()),
            session_uuid: OptionReading::Set(sid.to_owned()),
            socket_path: Some(socket.to_string_lossy().into_owned()),
        },
        SessionIdentity {
            id: "$0".to_owned(),
            created: BASE_TIME.to_string(),
        },
    );
    tracked::set_test_resolve(
        Resolved {
            pane: "%4".to_owned(),
            agent: "lead".to_owned(),
            slot: "main".to_owned(),
            session: name.to_owned(),
        },
        ServerId::Selected(Selector::Socket(socket.to_path_buf())),
    );
    let checked = IdentityTriple {
        server: socket.to_string_lossy().into_owned(),
        pane: "%4".to_owned(),
        session_uuid: sid.to_owned(),
    };
    tracked::queue_observe(Ok(checked.clone()));
    tracked::queue_observe(Ok(checked));
    tracked::set_test_delivery(Ok(crate::deliver::Delivered {
        body_file: stored.to_string_lossy().into_owned(),
        framed: frame,
        verification: crate::deliver::DeliveryVerification::Verified,
    }));
}

fn append_journal_row(dir: &Path, actor: &str, action: &str, req_id: &str, target_sid: &str) {
    let row = Value::obj([
        ("ts", Value::str(iso_time(BASE_TIME))),
        ("actor", Value::str(actor)),
        ("action", Value::str(action)),
        ("target", Value::str("lead")),
        ("ref", Value::str(req_id)),
        ("actor_session", Value::str("orch")),
        ("target_session", Value::str("orch")),
        ("target_session_id", Value::str(target_sid)),
        ("summary", Value::str("fixture row")),
    ])
    .render();
    let store = crate::store::open(dir);
    store
        .append_event(&format!("{row}\n"))
        .expect("append journal row");
}

#[test]
fn at1_owner_root_becomes_one_console_ask_via_real_live_submit_external() {
    let _guard = ClearTrackedHooks;
    let scratch = Scratch::new("at1-live");
    let (dir, socket) = setup_real_session(&scratch.root, "orch", ORCH_SID);
    let msg_id = "root-at1-live-001";
    let body = "check the release gate";
    let minted = tracked::request_id(
        tracked::Kind::Ask.id_prefix(),
        Timestamp::from_epoch(BASE_TIME),
        fnv64(msg_id.as_bytes()),
    );
    install_tracked_hooks(&dir, &socket, "orch", ORCH_SID, &minted, body);

    let item = root_item(msg_id, BASE_TIME, FAKE_ACCOUNT, body);
    let gw = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT),
        reply_list(vec![item.clone()], false, None),
        reply_list(vec![item], false, None),
    ]);
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    let world = FakeWorld::with_orch(&scratch.root);
    let live = Live::new(
        scratch.root.clone(),
        scratch.home.clone(),
        scratch.config_path(),
    );

    let first = worker.cycle(BASE_TIME + 5, &world, &live);
    assert_eq!(first.asked, 1, "owner root must become one ask");
    assert_eq!(first.posted, 0, "Sent must not post a Teams reply");
    assert!(gw.sent_bodies().is_empty(), "Sent posts nothing");

    let second = worker.cycle(BASE_TIME + 65, &world, &live);
    assert_eq!(second.asked, 0, "replaying the poll creates no second ask");

    let events = fs::read_to_string(dir.join("events.jsonl")).expect("read journal");
    let asks: Vec<Value> = events
        .lines()
        .filter_map(|line| json::parse(line).ok())
        .filter(|val| val.get_str("action") == Some("ask"))
        .collect();
    assert_eq!(asks.len(), 1, "journal must hold exactly one ask row");
    assert_eq!(asks[0].get_str("actor"), Some(tracked::CONSOLE_SINK));
    assert_eq!(asks[0].get_str("ref"), Some(minted.as_str()));
    assert_eq!(asks[0].get_str("target_session_id"), Some(ORCH_SID));
    assert!(asks[0].get("forwarded").is_none(), "Teams marks no ask");
}

#[test]
fn at2_crash_before_seen_and_use_move_replays_recorded_incarnation_only() {
    for (tag, point) in [
        ("at2-chat-out", Crash::ChatOutcome),
        ("at2-page-disp", Crash::PageDisposed),
    ] {
        let scratch = Scratch::new(tag);
        let item = root_item("root-at2-001", BASE_TIME, FAKE_ACCOUNT, "deploy check");
        let use_other = root_item("root-at2-use", BASE_TIME + 2, FAKE_ACCOUNT, "/use other");
        let gw = FakeGateway::by_tool(
            vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
            vec![
                reply_list(vec![item.clone()], false, None),
                reply_list(vec![use_other], false, None),
                reply_list(vec![item], false, None),
            ],
            vec![reply_send("sent-use-001")],
        );
        let mut world = FakeWorld::with_orch(&scratch.root);
        world
            .sessions
            .push(session(&scratch.root, "other", OTHER_SID, false));
        let effects = FakeEffects::new();

        // Crash after Chat outcome is durable (`final-sent`) and before `seen` is written.
        let mut worker = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME)
            .expect("open worker");
        worker.crash_at(point);
        let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
        drop(worker);
        assert_eq!(effects.asks().len(), 1);
        assert_eq!(effects.asks()[0].target.session_id, ORCH_SID);

        // Revive, switch sticky target to `other`, then replay the original root.
        let mut revived =
            Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 10)
                .expect("reopen worker");
        let use_cycle = revived.cycle(BASE_TIME + 15, &world, &effects);
        assert_eq!(use_cycle.posted, 1, "{tag}: /use answer posted");
        let replay_cycle = revived.cycle(BASE_TIME + 75, &world, &effects);
        assert_eq!(
            replay_cycle.asked, 0,
            "{tag}: pinned record must never ask the new target"
        );
        assert_eq!(
            effects.asks().len(),
            1,
            "{tag}: still only the original ask on orch"
        );
        assert_eq!(gw.sent_bodies().len(), 1, "{tag}: only /use answer sent");
    }
}

#[test]
fn at2_recovered_pending_after_use_move_replays_recorded_incarnation_only() {
    recovered_pending_after_use_move("at2-rec-use", vec![]);
}

/// The gateway reads the first list call and never answers it: the ask is
/// pinned one cycle later, and nothing else changes.
#[test]
fn at2_a_lost_first_list_reply_only_delays_the_pin() {
    recovered_pending_after_use_move("at2-rec-lost", vec![ScriptedReply::DropAfterRead]);
}

/// Recover an ask pinned before a `/use` move. `lists` are the list replies
/// the gateway gives before the page of the case, which both workers read.
fn recovered_pending_after_use_move(tag: &str, mut lists: Vec<ScriptedReply>) {
    /// The cycles each worker may take: only a lost call, which opens an
    /// outage, earns another one.
    const CYCLES: i64 = 4;
    let scratch = Scratch::new(tag);
    let (dir, _) = setup_real_session(&scratch.root, "orch", ORCH_SID);
    let msg_id = "root-at2-pending";
    let minted = tracked::request_id(
        tracked::Kind::Ask.id_prefix(),
        Timestamp::from_epoch(BASE_TIME),
        fnv64(msg_id.as_bytes()),
    );
    let item = root_item(msg_id, BASE_TIME, FAKE_ACCOUNT, "check orch");
    let use_other = root_item("root-at2-u2", BASE_TIME + 2, FAKE_ACCOUNT, "/use other");
    // The oldest root goes first: the ask is pinned before `/use` is routed.
    lists.extend(
        (0..2 * CYCLES).map(|_| reply_list(vec![use_other.clone(), item.clone()], false, None)),
    );
    let gw = FakeGateway::by_tool(
        (0..2 * CYCLES)
            .map(|_| reply_profile(FAKE_ACCOUNT))
            .collect(),
        lists,
        vec![reply_send("sent-use-002")],
    );
    let mut world = FakeWorld::with_orch(&scratch.root);
    world
        .sessions
        .push(session(&scratch.root, "other", OTHER_SID, false));
    let effects = FakeEffects::new();

    // Crash right after pinning `pending(1)`, while ask landed in orch's real journal.
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    worker.crash_at(Crash::ChatPinned);
    let pinned = scratch.state.join("ingress").join(fnv64_hex(msg_id));
    for now in BASE_TIME + 5..BASE_TIME + 5 + CYCLES {
        let _ = worker.cycle(now, &world, &effects);
        if pinned.exists() || worker.status().reach.is_none() {
            break;
        }
    }
    assert!(
        pinned.exists(),
        "the ask was never pinned:\n{}",
        scratch.all_state_text()
    );
    drop(worker);
    append_journal_row(&dir, tracked::CONSOLE_SINK, "ask", &minted, ORCH_SID);
    effects
        .replayed
        .lock()
        .expect("lock")
        .insert((dir, ORCH_SID.to_owned(), minted), true);

    // Revive with `/use other` and replayed root: pending recovers final-replayed, never asks other.
    let mut revived = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 10)
        .expect("reopen worker");
    let (mut asked, mut posted) = (0, 0);
    for now in BASE_TIME + 15..BASE_TIME + 15 + CYCLES {
        let c = revived.cycle(now, &world, &effects);
        asked += c.asked;
        posted += c.posted;
        if revived.status().reach.is_none() {
            break;
        }
    }
    assert_eq!(asked, 0, "recovered matching pending must never re-carry");
    assert_eq!(
        posted, 1,
        "only /use answer posted; final-replayed posts nothing"
    );
    assert_eq!(gw.sent_bodies().len(), 1);
    assert!(
        effects.asks().is_empty(),
        "must never route replayed ask to other"
    );
}

#[test]
fn at2_recorded_incarnation_gone_refuses_without_rerouting() {
    let scratch = Scratch::new("at2-gone");
    let item = root_item("root-at2-gone", BASE_TIME, FAKE_ACCOUNT, "run check");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![item.clone()], false, None),
            reply_list(vec![item], false, None),
        ],
        vec![reply_send("sent-refuse-gone")],
    );
    let mut world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    effects.push_submit(Submitted::No(Refusal::Transient, "seat busy".to_owned()));

    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    let first = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(first.asked, 0, "transient refusal leaves record owed-no");
    assert_eq!(effects.asks().len(), 1);

    // Replace orchestrator with a new incarnation (different session_id).
    let replacement = session(&scratch.root, "orch", OTHER_SID, true);
    world.sessions = vec![replacement];
    let second = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(second.asked, 0, "gone incarnation must not be asked");
    assert_eq!(
        effects.asks().len(),
        1,
        "must never re-route to new incarnation"
    );
    assert_eq!(second.posted, 1, "incarnation-gone posts one refusal root");
    assert_eq!(gw.sent_bodies().len(), 1, "exact one refusal send on wire");
    assert_eq!(gw.list_cursors().len(), 2, "both scans ran");
}

#[test]
fn at3_same_second_mint_collision_and_journal_claim_get_distinct_stable_ids() {
    let scratch = Scratch::new("at3-mint");
    assert_eq!(
        fnv64(COLLIDE_32_A.as_bytes()) & 0xffff_ffff,
        fnv64(COLLIDE_32_B.as_bytes()) & 0xffff_ffff
    );
    assert_ne!(
        fnv64(COLLIDE_32_A.as_bytes()),
        fnv64(COLLIDE_32_B.as_bytes())
    );
    let preclaimed_msg = "root-at3-preclaimed";
    let preclaimed_id = tracked::request_id(
        tracked::Kind::Ask.id_prefix(),
        Timestamp::from_epoch(BASE_TIME),
        fnv64(preclaimed_msg.as_bytes()),
    );

    let item_a = root_item(COLLIDE_32_A, BASE_TIME, FAKE_ACCOUNT, "first ask");
    let item_b = root_item(COLLIDE_32_B, BASE_TIME, FAKE_ACCOUNT, "second ask");
    let item_c = root_item(preclaimed_msg, BASE_TIME, FAKE_ACCOUNT, "third ask");
    let page = vec![item_a, item_b, item_c];
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(page.clone(), false, None),
            reply_list(page.clone(), false, None),
            reply_list(page, false, None),
        ],
        vec![],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    effects
        .claimed
        .lock()
        .expect("lock")
        .insert(preclaimed_id.clone());
    *effects.claimed_err.lock().expect("lock") = true;

    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    let unreadable = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(unreadable.asked, 0, "unreadable sensor refuses minting");
    assert!(unreadable.notices.contains(&Notice::MintUnreadable));

    *effects.claimed_err.lock().expect("lock") = false;
    let minted = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(
        minted.asked, 3,
        "all three messages asked once sensor recovers"
    );
    let asks = effects.asks();
    let ids: std::collections::BTreeSet<&str> = asks.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids.len(), 3, "same-second collisions must get distinct ids");
    assert!(
        !ids.contains(preclaimed_id.as_str()),
        "pre-existing journal claim must force next id"
    );

    drop(worker);
    let mut revived = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 70)
        .expect("reopen worker");
    let replay = revived.cycle(BASE_TIME + 125, &world, &effects);
    assert_eq!(
        replay.asked, 0,
        "ids stay stable across revive with no double ask"
    );
}

#[test]
fn at4_unconfirmed_is_never_carried_again_and_posts_once() {
    let scratch = Scratch::new("at4-unconf");
    let item = root_item("root-at4-001", BASE_TIME, FAKE_ACCOUNT, "uncertain ask");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT), reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![item.clone()], false, None),
            reply_list(vec![item.clone()], false, None),
            reply_list(vec![item], false, None),
        ],
        vec![reply_send("sent-unconf-001")],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    effects.push_submit(Submitted::Unconfirmed {
        id: "ae-20261220T120000Z-00000001".to_owned(),
        seat: "lead".to_owned(),
    });

    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    let first = worker.cycle(BASE_TIME + 5, &world, &effects);
    assert_eq!(first.asked, 1, "Unconfirmed counts as a carried ask");
    assert_eq!(first.posted, 1, "Unconfirmed posts one root notice");
    let second = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(second.asked, 0);
    assert_eq!(second.posted, 0);
    drop(worker);

    let mut revived = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 70)
        .expect("reopen worker");
    let third = revived.cycle(BASE_TIME + 125, &world, &effects);
    assert_eq!(third.asked, 0);
    assert_eq!(third.posted, 0);
    assert_eq!(gw.sent_bodies().len(), 1, "exactly one notice sent on wire");
    assert_eq!(
        effects.asks().len(),
        1,
        "Unconfirmed is never carried again"
    );
}

#[test]
fn at21_edit_while_owed_changes_nothing_and_hard_retry_gives_up() {
    let scratch = Scratch::new("at21-edit");
    let hard_max = Knobs::default().hard_retry_max as usize;
    assert!(
        hard_max >= 2,
        "hard retry bound must allow at least one retry"
    );
    let orig = root_item(
        "root-at21-001",
        BASE_TIME,
        FAKE_ACCOUNT,
        "original instruction",
    );
    let edited = root_item(
        "root-at21-001",
        BASE_TIME,
        FAKE_ACCOUNT,
        "edited instruction",
    );

    let mut lists = vec![reply_list(vec![orig], false, None)];
    for _ in 0..hard_max {
        lists.push(reply_list(vec![edited.clone()], false, None));
    }
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        lists,
        vec![reply_send("sent-giveup-001")],
    );

    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    for _ in 0..=hard_max {
        effects.push_submit(Submitted::No(Refusal::Hard, "pane dead".to_owned()));
    }

    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    let mut total_posted = 0;
    for step in 0..=hard_max {
        let cycle = worker.cycle(
            BASE_TIME + 5 + i64::try_from(step).unwrap() * 60,
            &world,
            &effects,
        );
        total_posted += cycle.posted;
    }
    let asks = effects.asks();
    assert_eq!(asks.len(), hard_max, "stops at hard_retry_max");
    assert!(
        asks.iter().all(|ask| ask.text == "original instruction"),
        "edited body must never replace pinned first-read body"
    );
    assert_eq!(total_posted, 1, "give-up posts exactly one Teams root");
    assert_eq!(
        gw.sent_bodies().len(),
        1,
        "exactly one give-up send on wire"
    );
    assert_eq!(gw.list_cursors().len(), hard_max + 1, "all scans ran");
}

#[test]
fn at21_fnv64_filename_collision_holds_second_and_overwrites_nothing() {
    let scratch = Scratch::new("at21-col64");
    let hash_a = fnv64_hex(COLLIDE_64_A);
    let hash_b = fnv64_hex(COLLIDE_64_B);
    assert_eq!(
        hash_a, hash_b,
        "fixture pair must collide in full FNV-1a 64"
    );

    let item_a = root_item(COLLIDE_64_A, BASE_TIME, FAKE_ACCOUNT, "first owner ask");
    let item_b = root_item(COLLIDE_64_B, BASE_TIME + 1, FAKE_ACCOUNT, "colliding ask");
    let gw = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT),
        reply_list(vec![item_a], false, None),
        reply_list(vec![item_b], false, None),
    ]);
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    assert_eq!(worker.cycle(BASE_TIME + 5, &world, &effects).asked, 1);

    let ledger_path = scratch.state.join("ingress").join(&hash_a);
    let before = fs::read(&ledger_path).expect("first ledger record exists");

    let second = worker.cycle(BASE_TIME + 65, &world, &effects);
    assert_eq!(second.asked, 0, "colliding id must be held, never asked");
    assert!(
        second.notices.contains(&Notice::Collision),
        "collision must raise local Notice::Collision"
    );
    let after = fs::read(&ledger_path).expect("first ledger record still exists");
    assert_eq!(
        before, after,
        "colliding message must never overwrite ledger file"
    );
}

struct RecoveryOutcome {
    asks: usize,
    first_posted: usize,
    first_sends: usize,
    second_posted: usize,
    total_sends: usize,
}

fn recover_pending_case(tag: &str, setup_journal: impl FnOnce(&Path, &str)) -> RecoveryOutcome {
    let scratch = Scratch::new(tag);
    let (dir, _) = setup_real_session(&scratch.root, "orch", ORCH_SID);
    let msg_id = format!("root-rec-{tag}");
    let minted = tracked::request_id(
        tracked::Kind::Ask.id_prefix(),
        Timestamp::from_epoch(BASE_TIME),
        fnv64(msg_id.as_bytes()),
    );
    let item = root_item(&msg_id, BASE_TIME, FAKE_ACCOUNT, "recover me");
    let gw = FakeGateway::by_tool(
        vec![
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
            reply_profile(FAKE_ACCOUNT),
        ],
        vec![
            reply_list(vec![item.clone()], false, None),
            reply_list(vec![item.clone()], false, None),
            reply_list(vec![item], false, None),
        ],
        vec![reply_send("sent-uncertain"), reply_send("sent-unexpected")],
    );
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();

    // Crash right after pinning `pending(1)` (step 3) before carry completes.
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    worker.crash_at(Crash::ChatPinned);
    let _ = worker.cycle(BASE_TIME + 5, &world, &effects);
    drop(worker);
    assert_eq!(effects.asks().len(), 0, "crash before carry did not submit");

    setup_journal(&dir, &minted);
    match journal_replayed(&dir, ORCH_SID, &minted) {
        Ok(val) => {
            effects
                .replayed
                .lock()
                .expect("lock")
                .insert((dir, ORCH_SID.to_owned(), minted), val);
        }
        Err(Unreadable) => {
            *effects.replayed_err.lock().expect("lock") = true;
        }
    }

    let mut revived = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 10)
        .expect("reopen worker");
    let first = revived.cycle(BASE_TIME + 15, &world, &effects);
    let first_sends = gw.sent_bodies().len();
    drop(revived);

    // Repeat revive must not re-carry or send a second notice.
    let mut revived2 = Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME + 20)
        .expect("reopen worker 2");
    let second = revived2.cycle(BASE_TIME + 75, &world, &effects);
    RecoveryOutcome {
        asks: effects.asks().len(),
        first_posted: first.posted,
        first_sends,
        second_posted: second.posted,
        total_sends: gw.sent_bodies().len(),
    }
}

#[test]
fn section_2_5_4_recovered_pending_judged_strictly_by_journal_and_fallback_uncertain() {
    // 1. Matching CONSOLE_SINK ask with pinned session_id -> final-replayed, 0 carries, 0 posts.
    let matched = recover_pending_case("rec-match", |dir, id| {
        append_journal_row(dir, tracked::CONSOLE_SINK, "ask", id, ORCH_SID);
    });
    assert_eq!(matched.asks, 0);
    assert_eq!(matched.first_posted, 0);
    assert_eq!(matched.first_sends, 0);
    assert_eq!(matched.total_sends, 0);

    // 2-5. Review, wrong session_id, absent (2.5.4 fallback), partial -> exact 1 post, 0 repeats.
    for (tag, res) in [
        (
            "review",
            recover_pending_case("rec-review", |dir, id| {
                append_journal_row(dir, tracked::CONSOLE_SINK, "review", id, ORCH_SID);
            }),
        ),
        (
            "wrong-sid",
            recover_pending_case("rec-wrong-sid", |dir, id| {
                append_journal_row(dir, tracked::CONSOLE_SINK, "ask", id, OTHER_SID);
            }),
        ),
        ("absent", recover_pending_case("rec-absent", |_, _| {})),
        (
            "partial",
            recover_pending_case("rec-partial", |dir, id| {
                append_journal_row(dir, tracked::CONSOLE_SINK, "ask", id, ORCH_SID);
                fs::write(dir.join("events.jsonl"), "{\"ts\":\"2026-12-20T12:00:00Z\"")
                    .expect("partial");
            }),
        ),
    ] {
        assert_eq!(res.asks, 0, "{tag}: never re-carried");
        assert_eq!(res.first_posted, 1, "{tag}: exact 1 posted");
        assert_eq!(res.first_sends, 1, "{tag}: exact 1 wire send");
        assert_eq!(
            res.second_posted, 0,
            "{tag}: no repeat post on second revive"
        );
        assert_eq!(
            res.total_sends, 1,
            "{tag}: no extra wire send on second revive"
        );
    }
}

#[test]
fn strict_journal_sensor_handles_absent_valid_wrong_incarnation_and_damage() {
    let scratch = Scratch::new("sensor");
    let (dir, _) = setup_real_session(&scratch.root, "orch", ORCH_SID);
    let id = "ae-20261220T120000Z-deadbeef";
    assert_eq!(journal_replayed(&dir, ORCH_SID, id), Ok(false));
    assert_eq!(journal_claimed(&dir, id), Ok(false));

    append_journal_row(&dir, tracked::CONSOLE_SINK, "review", id, ORCH_SID);
    assert_eq!(journal_replayed(&dir, ORCH_SID, id), Ok(false));
    assert_eq!(journal_claimed(&dir, id), Ok(true));

    append_journal_row(&dir, tracked::CONSOLE_SINK, "ask", id, OTHER_SID);
    assert_eq!(journal_replayed(&dir, ORCH_SID, id), Ok(false));

    append_journal_row(&dir, tracked::CONSOLE_SINK, "ask", id, ORCH_SID);
    assert_eq!(journal_replayed(&dir, ORCH_SID, id), Ok(true));

    let events_path = dir.join("events.jsonl");
    let mut raw = fs::read(&events_path).expect("read events");
    raw.extend_from_slice(b"{\"partial\":true");
    fs::write(&events_path, &raw).expect("write partial tail");
    assert_eq!(journal_replayed(&dir, ORCH_SID, id), Err(Unreadable));
    assert_eq!(journal_claimed(&dir, id), Err(Unreadable));

    fs::write(&events_path, [0xff_u8, 0xfe, b'\n']).expect("write invalid utf8");
    assert_eq!(journal_replayed(&dir, ORCH_SID, id), Err(Unreadable));
    assert_eq!(journal_claimed(&dir, id), Err(Unreadable));
}
