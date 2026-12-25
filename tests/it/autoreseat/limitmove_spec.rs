//! An orchestrator can reseat another session only at a proven vendor limit.

use super::super::super::o2guard_p2_spec::{Seat, World};
use super::super::super::relay_chat_spec::{Out, events};
use super::{CARRIED, CHARTER, FACT, SeatRig, configure_from, fs, records};
use std::mem::ManuallyDrop;

const DESTINATION: &str = "fake-claude-b";
const SOURCE: &str = "fake-claude-a";
const DISPATCHER: &str = "orchestrator";

fn target(tag: &str) -> SeatRig {
    let seat = SeatRig::new(tag, false, DESTINATION);
    // The explicit move needs neither a watchdog nor an automatic policy.
    configure_from(&seat.rig, "off", SOURCE, "fake-claude");
    seat
}

fn caller(target: &SeatRig, dispatcher: bool) -> Seat {
    // Rig owns the private server and scratch root, including the second session.
    let world = ManuallyDrop::new(World {
        root: target.rig.scratch.clone(),
        sock: target.rig.sock.clone(),
    });
    let (name, agent, extra) = if dispatcher {
        let overlay = world.root.join("orchestrator.config");
        fs::write(&overlay, CHARTER).expect("dispatcher overlay");
        (
            DISPATCHER,
            DISPATCHER,
            format!("meta_agent=true\nlocal_config={}\n", overlay.display()),
        )
    } else {
        ("ordinary", "scout", String::new())
    };
    let seat = world.session(name, agent, &extra);
    let meta = seat.dir.join("meta");
    let prior = fs::read_to_string(&meta).expect("caller metadata");
    fs::write(meta, format!("{prior}main_pane={}\n", seat.pane))
        .expect("recorded caller main pane");
    seat
}

fn reseat(target: &SeatRig, caller: Option<&str>, tail: &[&str]) -> Out {
    let rig = &target.rig;
    let world = ManuallyDrop::new(World {
        root: rig.scratch.clone(),
        sock: rig.sock.clone(),
    });
    let mut argv = vec!["reseat", &rig.session, target.name, "--using", DESTINATION];
    argv.extend_from_slice(tail);
    let home = rig.scratch.join("home");
    world.run(
        caller,
        &argv,
        &[("HOME", home.to_str().expect("private home"))],
    )
}

fn still_running(target: &SeatRig, before: &(String, String)) {
    let rig = &target.rig;
    assert_eq!(
        rig.tool_pid(&rig.main_pane, "claude"),
        Some(target.pid),
        "the predecessor must never be stopped"
    );
    assert_eq!(rig.meta(), before.0, "target metadata changed");
    assert_eq!(rig.launched(), before.1, "another tool was launched");
    assert!(!target.other_store.exists(), "a transcript was copied");
}

fn refused(target: &SeatRig, tail: &[&str]) -> String {
    let dispatcher = caller(target, true);
    let before = (target.rig.meta(), target.rig.launched());
    let out = reseat(target, Some(&dispatcher.pane), tail);
    still_running(target, &before);
    assert!(out.0.is_some_and(|code| code != 0), "{out:?}");
    let reason = out.2.to_ascii_lowercase();
    assert!(reason.contains("owner"), "name the owner fallback: {out:?}");
    assert!(
        reason.contains(&format!(
            "ae reseat {} {} --using {DESTINATION}",
            target.rig.session, target.name,
        )),
        "give the owner the command: {out:?}"
    );
    reason
}

#[test]
fn limitmove_dispatcher_moves_a_limited_main_and_attributes_it_in_the_target_journal() {
    let target = target("lm-move");
    let rig = &target.rig;
    let dispatcher = caller(&target, true);
    rig.mark_limited(&rig.main_pane);

    let out = reseat(&target, Some(&dispatcher.pane), &[]);
    assert_eq!(out.0, Some(0), "{out:?}");
    let pid = rig
        .tool_pid(&rig.main_pane, "claude")
        .expect("replacement tool in the target pane");
    assert_ne!(pid, target.pid, "the target moved in place");
    assert_eq!(rig.meta_row("profile.main"), DESTINATION);
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert!(
        rig.launched().contains(&format!("--resume {CARRIED}")),
        "the replacement resumed the existing conversation: {}",
        rig.launched()
    );
    assert_eq!(
        fs::read_to_string(&target.other_store).expect("carried transcript"),
        FACT
    );

    let journal = records(rig);
    let recorded_reseats = journal
        .iter()
        .filter(|row| {
            row.action == "reseat"
                && row
                    .summary
                    .as_deref()
                    .is_some_and(|summary| summary.contains("reseated lead"))
        })
        .collect::<Vec<_>>();
    let [moved] = recorded_reseats.as_slice() else {
        panic!("one move in the target journal: {journal:?}");
    };
    assert_eq!(moved.actor, "ae/orchestrator");
    assert_eq!(moved.caller_pane.as_deref(), Some(dispatcher.pane.as_str()));
    assert_eq!(moved.target.as_deref(), Some(target.name));
    assert_eq!(moved.target_slot.value(), Some("main"));
    assert_eq!(moved.target_pane.as_deref(), Some(rig.main_pane.as_str()));
    assert!(
        moved
            .summary
            .as_deref()
            .is_some_and(|s| s.contains(&format!("from {SOURCE} to {DESTINATION}"))),
        "{moved:?}"
    );
    assert!(
        !events(&dispatcher.dir)
            .iter()
            .any(|row| row.action == "reseat"),
        "the move belongs to the target journal"
    );
}

#[test]
fn limitmove_dispatcher_moves_the_answered_december_limit_with_auto_continue_armed() {
    let mut target = target("lm-answer-dec");
    let rig = &target.rig;
    configure_from(rig, "off", SOURCE, DESTINATION);
    let script = rig.scratch.join("claude.pl");
    let original = fs::read(&script).expect("ordinary successor harness");
    rig.kill_tools(&rig.main_pane);
    // The source is the measured playback; the destination runs the ordinary
    // fake again, through the real carry and resume path.
    super::super::prepare_limitstop_playback(
        rig,
        "claude",
        super::super::DECEMBER_ANSWERED_LIMIT_FRAME,
    );
    assert!(
        rig.tmux(&[
            "resize-window",
            "-t",
            &rig.main_pane,
            "-x",
            "200",
            "-y",
            "60"
        ])
        .0
    );
    rig.start(&rig.main_pane, "main", "claude");
    fs::write(script, original).expect("restore future launches only");
    target.pid = rig
        .tool_pid(&rig.main_pane, "claude")
        .expect("limited tool");
    assert!(ae::harness_state::auto_continue_armed(
        &rig.capture(&rig.main_pane),
        ae::tool::ToolKind::Claude
    ));
    let dispatcher = caller(&target, true);

    let out = reseat(&target, Some(&dispatcher.pane), &[]);
    assert_eq!(out.0, Some(0), "{out:?}");
    assert_ne!(
        rig.tool_pid(&rig.main_pane, "claude").expect("replacement"),
        target.pid
    );
    assert_eq!(rig.meta_row("profile.main"), DESTINATION);
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert_eq!(
        fs::read_to_string(&target.other_store).expect("carried transcript"),
        FACT
    );
    let receipt =
        fs::read(rig.scratch.join("limitstop-playback-received")).expect("source receipt");
    assert!(
        receipt.is_empty(),
        "the orchestrator never answers the wait footer"
    );
}

#[test]
fn limitmove_dispatcher_refuses_idle_without_a_limit_but_owner_can_move_it() {
    let target = target("lm-idle");
    let reason = refused(&target, &[]);
    assert!(
        reason.contains("no limit")
            || reason.contains("limit proof")
            || reason.contains("limit not proven"),
        "name the missing proof: {reason}"
    );

    assert!(
        records(&target.rig)
            .iter()
            .all(|row| row.action != "reseat-unknown-frame"),
        "an idle-without-limit refusal is not an unknown-frame trigger"
    );
    let out = reseat(&target, None, &[]);
    assert_eq!(
        out.0,
        Some(0),
        "the owner may move the same idle seat: {out:?}"
    );
    assert_eq!(target.rig.meta_row("profile.main"), DESTINATION);
}

#[test]
fn limitmove_dispatcher_refuses_busy_even_with_a_vendor_limit_row() {
    let target = target("lm-busy");
    target.rig.mark_limited(&target.rig.main_pane);
    target.rig.mark_busy(&target.rig.main_pane);
    let frame = target.rig.capture(&target.rig.main_pane);
    assert!(frame.contains("hit your session limit"), "{frame}");
    let reason = refused(&target, &[]);
    assert!(reason.contains("busy"), "name the running turn: {reason}");
}

#[test]
fn limitmove_dispatcher_refuses_a_draft_over_the_limit() {
    let target = target("lm-draft");
    target.rig.mark_limited(&target.rig.main_pane);
    target.rig.mark_draft(&target.rig.main_pane);
    let reason = refused(&target, &[]);
    assert!(
        reason.contains("draft") || reason.contains("box") || reason.contains("no frame"),
        "name the draft or the frame proof it prevents: {reason}"
    );
}

#[test]
fn limitmove_dispatcher_refuses_stop_unknown_even_at_a_vendor_limit() {
    let target = target("lm-flag");
    target.rig.mark_limited(&target.rig.main_pane);
    let reason = refused(&target, &["--stop-unknown"]);
    assert!(
        reason.contains("--stop-unknown"),
        "name the refused flag: {reason}"
    );
}

#[test]
fn limitmove_ordinary_seat_keeps_its_cross_session_refusal_even_at_a_limit() {
    let target = target("lm-ordinary");
    let ordinary = caller(&target, false);
    let rig = &target.rig;
    rig.mark_limited(&rig.main_pane);
    let before = (rig.meta(), rig.launched());

    let out = reseat(&target, Some(&ordinary.pane), &[]);
    still_running(&target, &before);
    assert_eq!(out.0, Some(1), "{out:?}");
    assert!(
        out.2.contains("caller's own session only") && out.2.contains("ordinary"),
        "preserve the existing refusal: {out:?}"
    );
}

#[test]
fn limitmove_dispatcher_own_main_still_queues_while_busy() {
    let seat = SeatRig::new("lm-own", true, DESTINATION);
    let rig = &seat.rig;
    configure_from(rig, "off", SOURCE, "fake-claude");
    rig.mark_busy(&rig.main_pane);
    let before = (rig.meta(), rig.launched());

    let out = reseat(&seat, Some(&rig.main_pane), &[]);
    assert_eq!(out.0, Some(0), "{out:?}");
    assert_eq!(
        out.1.trim(),
        format!("reseat queued: {DESTINATION} after this turn")
    );
    assert!(
        fs::metadata(rig.dir.join("reseat-request"))
            .is_ok_and(|meta| meta.is_file() && meta.len() > 0),
        "the watchdog has a durable request"
    );
    still_running(&seat, &before);
}

#[test]
fn consent2354_dispatcher_reports_the_held_carried_conversation_in_the_target_session() {
    let target = target("consent-dispatch");
    let rig = &target.rig;
    let dispatcher = caller(&target, true);
    rig.mark_limited(&rig.main_pane);
    let receipt = super::super::super::reseat_carry::consent_on_resume(rig);

    let (code, out, err) = reseat(&target, Some(&dispatcher.pane), &[]);
    let report = format!("{out}\n{err}");
    assert_eq!(code, Some(3), "{report}");
    for part in [
        "stopped at the account-consent dialog",
        target.name,
        SOURCE,
        DESTINATION,
        "answer",
        "pane",
        "undo",
    ] {
        assert!(report.contains(part), "missing {part}: {report}");
    }
    assert!(!out.lines().any(|line| line.starts_with("reseated ")));
    assert_ne!(
        rig.tool_pid(&rig.main_pane, "claude").expect("successor"),
        target.pid
    );
    assert_eq!(rig.meta_row("profile.main"), DESTINATION);
    assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
    assert!(rig.launched().contains(&format!("--resume {CARRIED}")));
    assert_eq!(
        fs::read_to_string(&target.other_store).expect("carried transcript"),
        FACT
    );
    let frame = crate::support::observe(
        |args| rig.tmux(args),
        &["capture-pane", "-p", "-t", &rig.main_pane],
        std::time::Instant::now() + crate::support::SETUP_WAIT,
        |frame| frame.contains("❯ Exit Claude Code"),
    );
    assert!(frame.contains("This session belongs to another account"));
    super::super::super::reseat_carry::assert_consent_receipt_empty(&receipt);
    let journal = records(rig);
    assert!(
        journal.iter().any(|row| row.actor == "ae/orchestrator"
            && row.target.as_deref() == Some(target.name)
            && row
                .summary
                .as_deref()
                .is_some_and(|summary| summary.contains("stopped at the account-consent dialog"))),
        "target journal: {journal:?}"
    );
    assert!(
        !events(&dispatcher.dir)
            .iter()
            .any(|row| row.action == "reseat")
    );
}

#[test]
fn consent2354_dispatcher_and_orchestrator_seat_use_the_same_copy_gate() {
    use super::super::super::reseat_carry::{
        assert_authorized_copy, assert_consent_receipt_empty, consent_clients, consent_on_resume,
    };
    // The dispatcher moves a worker-session lead, and the owner moves the
    // orchestrator itself. Both actual move entry points honor the same list.
    for (tag, is_orchestrator, allowed) in [
        ("copy-dispatcher", false, true),
        ("copy-orch-hold", true, false),
        ("copy-orch-allowed", true, true),
    ] {
        let target = SeatRig::new(tag, is_orchestrator, DESTINATION);
        let rig = &target.rig;
        configure_from(rig, "off", SOURCE, DESTINATION);
        consent_clients(
            rig,
            if allowed {
                "copy-source, copy-target"
            } else {
                "copy-source"
            },
            false,
        );
        rig.mark_limited(&rig.main_pane);
        let receipt = consent_on_resume(rig);
        let dispatcher = (!is_orchestrator).then(|| caller(&target, true));
        let (code, out, err) = reseat(
            &target,
            dispatcher.as_ref().map(|seat| seat.pane.as_str()),
            &[],
        );
        let report = format!("{out}\n{err}");
        if allowed {
            assert_eq!(code, Some(0), "{tag}: {report}");
            assert!(
                report.contains("conversation copied")
                    && report.contains("copy-source")
                    && report.contains("copy-target"),
                "{report}"
            );
            assert_authorized_copy(
                rig,
                (&rig.main_pane, "main", target.name, CARRIED),
                &receipt,
                b"\x1b[B\x1b[B\r",
                Some(target.pid),
            );
        } else {
            assert_eq!(code, Some(3), "{report}");
            assert!(
                report.contains("stopped at the account-consent dialog")
                    && report.contains("orchestrator"),
                "{report}"
            );
            assert_eq!(rig.meta_row("profile.main"), DESTINATION);
            assert_eq!(rig.meta_row("harness_session.main"), CARRIED);
            assert!(rig.capture(&rig.main_pane).contains("❯ Exit Claude Code"));
            assert_consent_receipt_empty(&receipt);
            assert!(!rig.events().contains("account-copy-reserved"));
        }
        assert_eq!(
            fs::read_to_string(&target.other_store).expect("carried transcript"),
            FACT
        );
        assert!(!report.contains("@example.com"));
    }
}

#[test]
fn dialoganswer_dispatched_unknown_refusal_records_the_judged_running_start_and_frame() {
    let mut target = target("lm-dialogunknown");
    let rig = &target.rig;
    rig.kill_tools(&rig.main_pane);
    // The title is the playback rig's readiness marker, but the complete
    // measured limit shape is absent. The actual reseat judges this frame.
    let frame = "What do you want to do?\nUnrecognized vendor screen\n";
    super::super::prepare_limitstop_playback(rig, "claude", frame);
    rig.start(&rig.main_pane, "main", "claude");
    target.pid = rig
        .tool_pid(&rig.main_pane, "claude")
        .expect("running source");
    assert_eq!(
        ae::harness_state::classify(&rig.capture(&rig.main_pane), ae::tool::ToolKind::Claude),
        ae::harness_state::HarnessState::Unknown
    );
    assert!(ae::watchdog::limit_notice(&rig.capture(&rig.main_pane), "claude").is_none());
    let _ = refused(&target, &[]);
    let journal = records(rig);
    let typed = journal
        .iter()
        .filter(|row| row.action == "reseat-unknown-frame")
        .collect::<Vec<_>>();
    let [row] = typed.as_slice() else {
        panic!("one typed dispatched refusal in the target journal: {typed:?}");
    };
    assert_eq!(row.actor, "ae/orchestrator");
    assert_eq!(row.target.as_deref(), Some(target.name));
    assert_eq!(row.target_slot.value(), Some("main"));
    assert_eq!(row.target_session.value(), Some(rig.session.as_str()));
    assert_eq!(
        row.target_session_id.value(),
        Some(rig.meta_row("session_id").as_str())
    );
    assert_eq!(row.target_pane.as_deref(), Some(rig.main_pane.as_str()));
    let expected_start = format!("main:{}:{}", rig.meta_row("launch_id.main"), target.pid);
    assert_eq!(row.reference.as_deref(), Some(expected_start.as_str()));
    let summary = row.summary.as_deref().expect("start identity and frame");
    assert!(summary.starts_with("start_at="), "{summary}");
    // SHA256 of fixture `frame`: both visible rows, trailing spaces and final LF removed.
    assert!(
        summary
            .ends_with(" frame=32dec03ceeaa0f63ad403662dcd92509a2f6803bd24e348f699a5a2d5bf0b461"),
        "{summary}"
    );
    assert!(!summary.contains("Unrecognized vendor screen"), "{summary}");
    let received = fs::read(rig.scratch.join("limitstop-playback-received")).expect("key receipt");
    assert!(received.is_empty(), "P1 must not press a key");
}

#[path = "carrylogin_spec.rs"]
mod carrylogin_spec;
