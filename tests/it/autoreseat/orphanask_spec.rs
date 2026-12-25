//! Frozen acceptance spec for slice `orphanask`.

use std::time::Instant;

use ae::cli::{ACCEPT, ASK, REPLY, REVIEW, WITHDRAW};
use ae::requests::Status;

use super::*;
use crate::o2guard_p2_spec::{Seat, World, ledger, received, uuid_of};
use crate::support::{PANE_WAIT, has_execed, pane_command};

const U_GONE: &str = "22222222-2222-4222-8222-222222222222";
const U_ARCH: &str = "33333333-3333-4333-8333-333333333333";
const U_REUSED: &str = "99999999-1111-4111-8111-111111111111";

fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn meta_of(dir: &Path) -> String {
    fs::read_to_string(dir.join("meta")).expect("meta")
}

fn add_meta(dir: &Path, row: &str) {
    fs::write(dir.join("meta"), meta_of(dir) + row).expect("append meta");
}

fn swap_meta(dir: &Path, from: &str, to: &str) {
    let meta = meta_of(dir);
    assert!(meta.contains(from), "setup: meta lacks {from}");
    fs::write(dir.join("meta"), meta.replacen(from, to, 1)).expect("swap meta");
}

fn pane_in(world: &World, seat: &Seat, slot: &str, agent: &str) -> String {
    let split = "split-window -d -P -F #{pane_id} -t";
    let (ok, pane) = world.tmux(split, &[&seat.pane, "exec sleep 600"]);
    assert!(ok, "setup: split pane");
    let pane = pane.trim().to_owned();
    pane_command(
        |args| world.tmux_args(args),
        &pane,
        Instant::now() + PANE_WAIT,
        has_execed,
    );
    if !agent.is_empty() {
        world.stamp(&pane, slot, agent);
    }
    pane
}

fn status_of(dir: &Path, id: &str) -> Option<Status> {
    ae::requests::states(ledger(dir).as_bytes())
        .into_iter()
        .find(|req| req.id == id.as_bytes())
        .map(|req| req.status)
}

fn is_open_in(dir: &Path, id: &str) -> bool {
    ae::session::SessionRead::open(dir)
        .expect("read session ledger")
        .pending
        .iter()
        .any(|req| req.id == id)
}

fn archive_dir(root: &Path, name: &str, uuid: &str) {
    let dir = root.join("archive").join(uuid);
    fs::create_dir_all(&dir).expect("archive dir");
    fs::write(
        dir.join("meta"),
        format!("session={name}\nsession_id={uuid}\narchived_at=2026-12-18T12:00:00Z\n"),
    )
    .expect("archive meta");
    fs::write(dir.join("events.jsonl"), "").expect("archive events");
}

fn open_xs(world: &World, from: &Seat, verb: &str, target: &str, body: &str) -> String {
    let dir = s(&from.dir);
    let out = world.run(
        Some(&from.pane),
        &[verb, &dir, "--cross-session", target, body],
        &[],
    );
    assert_eq!(out.0, Some(0), "setup {verb} to {target}: {}", out.2);
    out.1.trim().to_owned()
}

fn orphan_event(
    action: &str,
    id: &str,
    session: &str,
    target_session: &str,
    target_uuid: &str,
) -> String {
    let now = Timestamp::now();
    format!(
        "{{\"ts\":\"{now}\",\"actor\":\"orchestrator\",\"action\":\"{action}\",\
         \"target\":\"worker\",\"ref\":\"{id}\",\"actor_slot\":\"main\",\
         \"actor_session\":\"{session}\",\"actor_session_id\":\"{SESSION}\",\
         \"actor_launch_id\":\"{CARRIED}\",\"target_slot\":\"main\",\
         \"target_session\":\"{target_session}\",\"target_session_id\":\"{target_uuid}\",\
         \"target_launch_id\":\"tok-target\",\"summary\":\"q\"}}"
    )
}

#[test]
fn orphanask_withdraw_succeeds_for_gone_archived_and_recreated_targets_without_delivery() {
    let world = World::new("ow-gone");
    let orc = world.session("orc", "boss", "meta_agent=true\n");
    let gone = world.session("gone", "keep", "");
    let arch = world.session("arch", "arch", "");
    let reused = world.session("reused", "reused", "");
    let ord = world.session("ord", "ody", "");
    let gone_ord = world.session("goneord", "gord", "");

    let id_ask_gone = open_xs(&world, &orc, ASK, "gone:keep", "q-ask-gone");
    let id_rev_gone = open_xs(&world, &orc, REVIEW, "gone:keep", "q-rev-gone");
    let id_arch = open_xs(&world, &orc, ASK, "arch:arch", "q-arch");
    let id_reused = open_xs(&world, &orc, ASK, "reused:reused", "q-reused");
    let id_ord_gone = open_xs(&world, &ord, ASK, "goneord:gord", "q-ord-gone");

    for name in ["gone", "arch", "reused", "goneord"] {
        assert!(world.tmux("kill-session -t", &[name]).0, "kill {name}");
    }
    fs::remove_dir_all(&gone.dir).expect("remove gone");
    fs::remove_dir_all(&arch.dir).expect("remove arch");
    fs::remove_dir_all(&reused.dir).expect("remove reused");
    fs::remove_dir_all(&gone_ord.dir).expect("remove goneord");

    archive_dir(&world.root, "arch", &uuid_of("arch"));
    let new_reused = world.session("reused", "reused", "");
    swap_meta(&new_reused.dir, &uuid_of("reused"), U_REUSED);
    assert!(
        world
            .tmux(
                "set-option -t",
                &[&new_reused.pane, "@ae_session_uuid", U_REUSED]
            )
            .0
    );
    fs::write(&new_reused.receipt, "").expect("reset reused receipt");

    let od = s(&orc.dir);
    let ord_dir = s(&ord.dir);
    for (label, pane, dir, ledger_dir, id) in [
        ("orc-ask-gone", &orc.pane, &od, &orc.dir, &id_ask_gone),
        ("orc-rev-gone", &orc.pane, &od, &orc.dir, &id_rev_gone),
        ("orc-arch", &orc.pane, &od, &orc.dir, &id_arch),
        ("orc-reused", &orc.pane, &od, &orc.dir, &id_reused),
        ("ord-gone", &ord.pane, &ord_dir, &ord.dir, &id_ord_gone),
    ] {
        let out = world.run(Some(pane), &[WITHDRAW, dir, id, "target gone"], &[]);
        assert_eq!(out.0, Some(0), "{label}: stdout={} stderr={}", out.1, out.2);
        let lower = out.1.to_ascii_lowercase();
        assert!(
            out.1.contains("withdraw:") && out.1.contains(id) && lower.contains("gone"),
            "{label} receipt must name gone target: {:?}",
            out.1
        );
        assert_eq!(
            status_of(ledger_dir, id),
            Some(Status::Cancelled),
            "{label}"
        );
        assert!(
            !is_open_in(ledger_dir, id),
            "{label} must no longer be open"
        );
    }

    assert!(!gone.dir.exists(), "must not recreate gone dir");
    assert!(!arch.dir.exists(), "must not recreate arch dir");
    assert!(!gone_ord.dir.exists(), "must not recreate goneord dir");
    assert!(
        !new_reused.dir.join("events.jsonl").exists(),
        "must not write into replacement session ledger"
    );
    assert!(
        received(&new_reused).is_empty(),
        "must not deliver into replacement session pane"
    );

    let again = world.run(
        Some(&orc.pane),
        &[WITHDRAW, &od, &id_ask_gone, "again"],
        &[],
    );
    assert_ne!(again.0, Some(0), "second withdraw must refuse: {again:?}");
}

#[test]
fn orphanask_withdraw_succeeds_when_target_seat_is_rebound_or_retired_in_live_session() {
    let world = World::new("ow-rebind");
    let orc = world.session("orc", "boss", "meta_agent=true\n");
    let wrk = world.session("wrk", "wkr", "");
    let _wkid = pane_in(&world, &wrk, "spawned.0", "kid");
    add_meta(
        &wrk.dir,
        "seat.spawned.0=kid\nagent_bin.spawned.0=gemini\nlaunch_id.spawned.0=tok-kid\n",
    );
    let _lkid = pane_in(&world, &orc, "spawned.0", "lkid");
    add_meta(
        &orc.dir,
        "seat.spawned.0=lkid\nagent_bin.spawned.0=gemini\nlaunch_id.spawned.0=tok-lkid\n",
    );

    let od = s(&orc.dir);
    let id_ask = open_xs(&world, &orc, ASK, "wrk:wkr", "q-rebound-ask");
    let id_rev = open_xs(&world, &orc, REVIEW, "wrk:wkr", "q-rebound-rev");
    let id_retired = open_xs(&world, &orc, ASK, "wrk:kid", "q-retired");
    let same_out = world.run(Some(&orc.pane), &[ASK, &od, "lkid", "q-same-rebound"], &[]);
    assert_eq!(
        same_out.0,
        Some(0),
        "setup same-session ask: {}",
        same_out.2
    );
    let id_same = same_out.1.trim().to_owned();

    swap_meta(
        &wrk.dir,
        "launch_id.main=tok-wrk\n",
        "launch_id.main=tok-wrk2\n",
    );
    swap_meta(&wrk.dir, "seat.spawned.0=kid\n", "");
    swap_meta(&wrk.dir, "launch_id.spawned.0=tok-kid\n", "");
    let mut wrk_log = ledger(&wrk.dir);
    wrk_log.push_str(
        r#"{"ts":"2026-12-18T12:00:01Z","actor":"wkr","action":"retire","target":"kid","target_slot":"spawned.0","ref":"hs-kid"}"#,
    );
    wrk_log.push('\n');
    fs::write(wrk.dir.join("events.jsonl"), wrk_log).expect("retire kid in wrk");
    swap_meta(
        &orc.dir,
        "launch_id.spawned.0=tok-lkid\n",
        "launch_id.spawned.0=tok-lkid2\n",
    );

    for (label, id, retired) in [
        ("rebound-ask", &id_ask, false),
        ("rebound-rev", &id_rev, false),
        ("retired-seat", &id_retired, true),
        ("same-rebound", &id_same, false),
    ] {
        let out = world.run(Some(&orc.pane), &[WITHDRAW, &od, id, "target changed"], &[]);
        assert_eq!(out.0, Some(0), "{label}: stdout={} stderr={}", out.1, out.2);
        let lower = out.1.to_ascii_lowercase();
        let noted = lower.contains("gone")
            || (!retired
                && (lower.contains("rebound")
                    || lower.contains("replaced")
                    || lower.contains("changed")))
            || (retired && lower.contains("retired"));
        assert!(
            out.1.contains("withdraw:") && out.1.contains(id) && noted,
            "{label} receipt: {:?}",
            out.1
        );
        assert_eq!(status_of(&orc.dir, id), Some(Status::Cancelled), "{label}");
        assert!(!is_open_in(&orc.dir, id), "{label} must close in orc");
    }
}

#[test]
fn orphanask_live_target_keeps_todays_withdraw_and_no_other_seat_closes_orphaned() {
    let world = World::new("ow-auth");
    let orc = world.session("orc", "boss", "meta_agent=true\n");
    let wrk = world.session("wrk", "wkr", "");
    let gone = world.session("gone", "keep", "");
    let helper_pane = pane_in(&world, &orc, "spawned.0", "helper");
    add_meta(
        &orc.dir,
        "seat.spawned.0=helper\nagent_bin.spawned.0=gemini\nlaunch_id.spawned.0=tok-helper\n",
    );
    let unstamped = pane_in(&world, &orc, "", "");

    let id_live = open_xs(&world, &orc, ASK, "wrk:wkr", "q-live");
    let id_gone = open_xs(&world, &orc, ASK, "gone:keep", "q-gone");
    let id_rebound = open_xs(&world, &orc, ASK, "wrk:wkr", "q-rebound");
    let id_opener = open_xs(&world, &orc, ASK, "gone:keep", "q-opener");

    let od = s(&orc.dir);
    let wd = s(&wrk.dir);
    let live_out = world.run(Some(&orc.pane), &[WITHDRAW, &od, &id_live, "live"], &[]);
    assert_eq!(live_out.0, Some(0), "live withdraw: {}", live_out.2);
    assert_eq!(
        live_out.1.trim(),
        format!("withdraw: {id_live} recorded; the request is closed"),
        "live target must keep today's exact receipt"
    );
    assert_eq!(status_of(&orc.dir, &id_live), Some(Status::Cancelled));
    assert_eq!(status_of(&wrk.dir, &id_live), Some(Status::Cancelled));

    assert!(world.tmux("kill-session -t", &["gone"]).0, "kill gone");
    fs::remove_dir_all(&gone.dir).expect("remove gone");
    swap_meta(
        &wrk.dir,
        "launch_id.main=tok-wrk\n",
        "launch_id.main=tok-wrk2\n",
    );

    let denied_withdraws: [(&str, Option<&str>, &str, &str); 6] = [
        ("sibling-gone", Some(helper_pane.as_str()), &od, &id_gone),
        (
            "sibling-rebound",
            Some(helper_pane.as_str()),
            &od,
            &id_rebound,
        ),
        ("foreign-gone", Some(wrk.pane.as_str()), &od, &id_gone),
        ("foreign-rebound", Some(wrk.pane.as_str()), &od, &id_rebound),
        ("no-tmux", None, &od, &id_gone),
        ("unstamped", Some(unstamped.as_str()), &od, &id_gone),
    ];
    for (label, pane, dir, id) in denied_withdraws {
        let out = world.run(pane, &[WITHDRAW, dir, id, "forged"], &[]);
        assert_ne!(out.0, Some(0), "{label} must refuse: {out:?}");
    }

    let acc = world.run(Some(&wrk.pane), &[ACCEPT, &wd, &id_rebound, "mine"], &[]);
    assert_ne!(acc.0, Some(0), "rebound target must not accept: {acc:?}");
    let rep = world.run(Some(&wrk.pane), &[REPLY, &wd, &id_rebound, "ans"], &[]);
    assert_ne!(rep.0, Some(0), "rebound target must not reply: {rep:?}");

    swap_meta(
        &orc.dir,
        "launch_id.main=tok-orc\n",
        "launch_id.main=tok-orc2\n",
    );
    let opener_rebound = world.run(Some(&orc.pane), &[WITHDRAW, &od, &id_opener, "late"], &[]);
    assert_ne!(
        opener_rebound.0,
        Some(0),
        "rebound opener must not close: {opener_rebound:?}"
    );
    for id in [&id_gone, &id_rebound, &id_opener] {
        assert_eq!(status_of(&orc.dir, id), Some(Status::Pending), "{id}");
    }

    swap_meta(
        &orc.dir,
        "launch_id.main=tok-orc2\n",
        "launch_id.main=tok-orc\n",
    );
    for id in [&id_gone, &id_rebound, &id_opener] {
        let out = world.run(Some(&orc.pane), &[WITHDRAW, &od, id, "cleanup"], &[]);
        assert_eq!(out.0, Some(0), "opener {id}: {}", out.2);
        assert_eq!(status_of(&orc.dir, id), Some(Status::Cancelled));
    }
}

#[test]
fn orphanask_auto_reseat_moves_past_gone_archived_and_live_asks_and_reviews() {
    let seat = SeatRig::new("oagone", true, "fake-claude-b");
    let rig = &seat.rig;
    archive_dir(&rig.scratch, "arch", U_ARCH);
    seat.append(&orphan_event(
        "ask",
        "ae-20261218T120000Z-oa1",
        &rig.session,
        "gone",
        U_GONE,
    ));
    seat.append(&orphan_event(
        "review",
        "ae-20261218T120001Z-oa2",
        &rig.session,
        "arch",
        U_ARCH,
    ));

    let receipt = seat.attempt();
    assert_eq!(receipt.0, Some(0), "{receipt:?}\n{}", rig.events());
    assert_eq!(seat.records(DONE_ACTION).len(), 1, "{}", rig.events());
    assert_eq!(rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);

    let live_seat = SeatRig::new("oaren", true, "fake-claude-b");
    let live_dir = live_seat.rig.scratch.join("sessions/renamed-live");
    fs::create_dir_all(&live_dir).expect("renamed live dir");
    fs::write(
        live_dir.join("meta"),
        format!("session=renamed-live\nsession_id={OTHER}\n"),
    )
    .expect("renamed live meta");
    live_seat.append(&orphan_event(
        "ask",
        "ae-20261218T120002Z-oalive",
        &live_seat.rig.session,
        "old-name",
        OTHER,
    ));
    // Ruling of 2026-12-25 (moveowed): an open request to a live session holds
    // no automatic move either.
    let receipt = live_seat.attempt();
    let live_rig = &live_seat.rig;
    assert_eq!(receipt.0, Some(0), "{receipt:?}\n{}", live_rig.events());
    assert_eq!(live_rig.meta_row("profile.main"), "fake-claude-b");
    assert_eq!(live_rig.meta_row("harness_session.main"), CARRIED);
}

#[test]
fn orphanask_self_reseat_moves_past_gone_ask() {
    let seat = SeatRig::new("oaself", true, "fake-claude-b");
    let rig = &seat.rig;
    configure_from(rig, "off", "fake-claude-a", "fake-claude");
    seat.append(&orphan_event(
        "ask",
        "ae-20261218T120003Z-oaself",
        &rig.session,
        "gone",
        U_GONE,
    ));

    let queued = rig.run_top(
        &rig.main_pane,
        &[
            "reseat",
            &rig.session,
            seat.name,
            "--using",
            "fake-claude-b",
        ],
    );
    assert_eq!(queued.0, Some(0), "queue self-reseat: {queued:?}");

    let (ok, wd_pane) = rig.tmux(&[
        "new-window",
        "-d",
        "-t",
        &rig.session,
        "-P",
        "-F",
        "#{pane_id}",
        "sleep",
        "120",
    ]);
    assert!(ok, "{wd_pane}");
    let wd_pane = wd_pane.trim();
    assert!(
        rig.tmux(&["set-option", "-p", "-t", wd_pane, "@ae_agent", "_watchdog"])
            .0
    );
    assert!(
        watch_until_from(rig, Some(wd_pane), || {
            rig.meta_row("profile.main") == "fake-claude-b"
                && seat.records("self-reseat-done").len() == 1
        }),
        "watchdog did not move past gone ask\n{}\n{}",
        rig.events(),
        daemon_err(rig)
    );
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
}

#[test]
fn orphanask_unpinned_role_opening_is_refused_by_withdraw() {
    let world = World::new("ow-unpin");
    let orc = world.session("orc", "boss", "meta_agent=true\n");
    let id_absent = "ae-20261218T120010Z-unpin-absent";
    let id_empty = "ae-20261218T120011Z-unpin-empty";
    let row = |id: &str, launch: &str| {
        format!(
            "{{\"ts\":\"2026-12-18T12:00:10Z\",\"actor\":\"boss\",\"action\":\"ask\",\
             \"target\":\"keep\",\"ref\":\"{id}\",\"actor_slot\":\"main\",\
             \"actor_session\":\"orc\"{launch},\"target_slot\":\"main\",\
             \"target_session\":\"gone\",\"target_session_id\":\"{U_GONE}\",\
             \"target_launch_id\":\"tok-gone\",\"summary\":\"q\"}}"
        )
    };
    let journal = format!(
        "{}\n{}\n",
        row(id_absent, ""),
        row(id_empty, r#","actor_launch_id":"""#),
    );
    fs::write(orc.dir.join("events.jsonl"), journal).expect("write unpinned openings");

    let od = s(&orc.dir);
    for (label, id) in [("absent-launch", id_absent), ("empty-launch", id_empty)] {
        assert!(
            ae::requests::bound_opening([ledger(&orc.dir).as_bytes(), &[]], id, None).is_err(),
            "{label}: bound_opening must refuse"
        );
        let out = world.run(Some(&orc.pane), &[WITHDRAW, &od, id, "unpinned"], &[]);
        assert_ne!(out.0, Some(0), "{label} withdraw must refuse: {out:?}");
        assert!(
            out.2.contains("seat binding"),
            "{label} must fail on seat binding, got: {:?}",
            out.2
        );
        assert_eq!(status_of(&orc.dir, id), Some(Status::Pending), "{label}");
    }
}
