//! `ae reseat`: moving ONE seat to another tool, against a REAL tmux server.
//!
//! The whole operation runs, on [`super::seat_relaunch::Rig`] — the same
//! fixture the relaunch pins use, because this verb reuses that operation's
//! dead proof and its paste, and a second rig would let the two drift.
//!
//! The seat is made dead the way the field case is (tool gone, pane at its
//! shell), then moved to a DIFFERENT fake, and what the successor is handed is
//! read out of the fake's own receipt.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about what \
              PRODUCT code may reach"
)]

use std::fmt::Write as _;

use super::seat_relaunch::{OWN_ID, Rig, launch_receipt, own_folder_seat};

mod codexhold_spec;
mod draftturn_spec;
mod enterrest_spec;
mod lastread_spec;
mod sameslot_spec;
mod shellmark_spec;

/// The conversation the predecessor is carrying when it is moved off.
const OLD_ID: &str = "11111111-1111-4111-8111-111111111111";

/// A refused move must leave the live predecessor and all move records alone.
fn invalid_client_refuses_before_stop(tag: &str, client_rows: &str) {
    let rig = Rig::new(tag);
    rig.seat_rows("spawned.0", "scout", "claude-a", "claude");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "claude");
    let meta = format!("{}{client_rows}", rig.meta());
    assert!(std::fs::write(rig.dir.join("meta"), &meta).is_ok());
    let before = (rig.events(), rig.launched(), rig.tool_pid(&pane, "claude"));
    assert!(before.2.is_some(), "live predecessor before admission");

    let (code, out, err) = rig.run_top(
        &rig.main_pane,
        &["reseat", &rig.session, "scout", "--using", "fake-opencode"],
    );

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert_eq!(
        rig.tool_pid(&pane, "claude"),
        before.2,
        "refusal stopped predecessor: {err}"
    );
    assert_eq!(
        err.lines().find(|line| line.starts_with("Error:")),
        Some(
            "Error: seat 'spawned.0' records an unusable client (client.spawned.0 is empty, duplicated or malformed) — fix the meta row, or end the session (ae end <name> --keep-history). Nothing was reseated."
        )
    );
    assert_eq!(rig.meta(), meta, "refusal changed metadata");
    assert_eq!(rig.events(), before.0, "refusal wrote a move event");
    assert_eq!(rig.launched(), before.1, "refusal launched another tool");
}

#[test]
fn reseat_empty_client_refuses_before_stop() {
    invalid_client_refuses_before_stop("invalidempty", "client.spawned.0=\n");
}

#[test]
fn reseat_duplicate_client_refuses_before_stop() {
    invalid_client_refuses_before_stop(
        "invalidduplicate",
        "client.spawned.0=alt\nclient.spawned.0=alt\n",
    );
}

#[test]
fn reseat_malformed_client_refuses_before_stop() {
    invalid_client_refuses_before_stop("invalidmalformed", "client.spawned.0=bad@client\n");
}

/// Append rows a launch would have recorded for a seat that has been running:
/// a conversation, a post-exec launch stamp, and a positively observed model.
/// Every one of them belongs to the tool that is LEAVING.
fn record_history(rig: &Rig, slot: &str) {
    let meta = rig.dir.join("meta");
    let mut text = std::fs::read_to_string(&meta).unwrap_or_default();
    let _ = writeln!(
        text,
        "harness_session.{slot}={OLD_ID}\nlaunch_time.{slot}=111\ncapture_floor.{slot}=100\n\
         observed_model.{slot}=Grok 4.6\nobserved_model_pin.{slot}=grok-4-6"
    );
    assert!(std::fs::write(&meta, text).is_ok(), "the seat's history");
}

#[test]
fn a_dead_seat_moves_to_another_tool_in_its_own_pane_and_is_handed_its_seed() {
    let rig = Rig::new("move");
    rig.seat_rows("spawned.0", "scout", "grok", "grok");
    record_history(&rig, "spawned.0");
    // The seat's recorded first message, which `run::clear_slot` DELETES. The
    // pack must therefore be built before the cleanup, and this is the pin on
    // that ordering: the text is in the seed and the file is gone afterwards.
    let prompt = rig.dir.join("launch.spawned.0.prompt");
    assert!(
        std::fs::write(&prompt, "the brief this seat was opened with").is_ok(),
        "a recorded first message"
    );
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "grok");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "scout", "--using", "fake-opencode"],
    );

    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(
        out.contains("reseated scout")
            && out.contains(&pane)
            && out.contains("spawned.0")
            && out.contains("to fake-opencode"),
        "the line names the agent, its pane, its slot and where it went: {out}"
    );
    // THE SAME PANE, on the SAME SLOT — a move, not a second seat beside it.
    assert!(
        rig.tool_pid(&pane, "opencode").is_some(),
        "the NEW tool runs beneath the original pane"
    );
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-opencode");
    assert_eq!(rig.meta_row("agent_bin.spawned.0"), "opencode");
    assert_eq!(rig.meta_row("seat.spawned.0"), "scout");
    // The predecessor is kept ADDRESSABLE and tagged with the tool that owns
    // it: the successor's reader looks in a different store entirely.
    assert_eq!(
        rig.meta_row("harness_session_prior.spawned.0"),
        format!("grok:{OLD_ID}")
    );
    // EXACTLY `pending`: opencode's id can only be captured after its tool
    // starts, so a reseat onto it must not invent one — `!= OLD_ID` would pass
    // for a stale uuid just as happily.
    assert_eq!(rig.meta_row("harness_session.spawned.0"), "pending");
    // Everything that described the tool that left is gone, and the stamps
    // that describe a launch are this launch's.
    for gone in ["observed_model.spawned.0=", "observed_model_pin.spawned.0="] {
        assert!(
            !rig.meta().contains(gone),
            "{gone} survived:\n{}",
            rig.meta()
        );
    }
    assert_ne!(rig.meta_row("launch_time.spawned.0"), "111");
    assert_ne!(rig.meta_row("capture_floor.spawned.0"), "100");
    // The seed is KEPT, so a human can re-send it by hand, and it is ae's own
    // setup turn — the marker rule's `ctx`, put on by the one owner.
    let seed_path = rig.dir.join("seed.scout.md");
    let seed = std::fs::read_to_string(&seed_path).unwrap_or_default();
    assert!(seed.starts_with("⟦ae:ctx⟧\n"), "{seed:?}");
    assert_eq!(mode_of(&seed_path), 0o600, "the seed is published 0600");
    // THE ORDER, pinned: the pack carries the first message, and the file it
    // was read from is gone — so the build happened before the cleanup.
    assert!(
        seed.contains("## 9. first message")
            && seed.contains("the brief this seat was opened with"),
        "the seed carries the recorded first message: {seed}"
    );
    assert!(
        !prompt.exists(),
        "the slot's launch files are cleared: {} survived",
        prompt.display()
    );
    assert!(
        seed.contains("## 10. successor instructions"),
        "the seed IS the seat pack: {seed}"
    );
    // What the SUCCESSOR actually received, read off the fake's own receipt.
    let received = rig.received();
    assert!(
        received.contains("⟦ae:ctx⟧") && received.contains("## 10. successor instructions"),
        "the successor was handed the seed: {received}"
    );
    assert!(
        rig.events().contains("\"action\":\"reseat\""),
        "the move is recorded: {}",
        rig.events()
    );
    // The successor came up in the seat's RECORDED working copy: the pasted
    // line carries the `cd`, because `pane_line`'s own directory is the state
    // dir and a shell that wandered would resume the seat somewhere else.
    assert!(
        rig.launched()
            .contains(&format!("cwd={}", rig.scratch.join("work").display())),
        "the successor started in the seat's working copy: {}",
        rig.launched()
    );

    // CRASH WINDOW 2, in the shape a human meets it: the meta names the new
    // profile and the pane is back at its shell. `relaunch` is what the
    // refusal on that path tells them to run, so it has to finish the move
    // rather than resurrect the tool the seat left.
    rig.kill_tools(&pane);
    let (code, out, err) = rig.run("_relaunch", &["scout"]);
    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(out.contains("relaunched scout"), "{out}");
    assert!(
        rig.tool_pid(&pane, "opencode").is_some(),
        "back on the NEW profile's tool, not the one it was moved off"
    );
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-opencode");
}

#[test]
fn a_running_seat_is_stopped_in_place_and_moved() {
    // THE FULL ROUND. The seat's tool is running and its frame is provably
    // idle, so `reseat` stops it where it stands and moves the seat on. What
    // the stop must not cost: the pane, its ae stamps, its directory.
    let rig = Rig::new("fullround");
    rig.seat_rows("spawned.0", "scout", "claude", "claude");
    record_history(&rig, "spawned.0");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "claude");
    let work_dir = rig.meta_row("work_dir");

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "scout", "--using", "fake-opencode"],
    );

    assert_eq!(
        code,
        Some(0),
        "out={out} err={err}\nframe was:\n{}",
        rig.capture(&pane)
    );
    assert!(out.contains("reseated scout"), "{out}");
    assert!(
        rig.tool_pid(&pane, "claude").is_none(),
        "the old tool is gone"
    );
    assert!(
        rig.tool_pid(&pane, "opencode").is_some(),
        "the successor holds the SAME pane"
    );
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-opencode");
    // The predecessor is handed on TAGGED with the tool that owns its store,
    // which is the one that was just stopped.
    assert_eq!(
        rig.meta_row("harness_session_prior.spawned.0"),
        format!("claude:{OLD_ID}")
    );
    // The pane is the same pane, and it is still the seat's: a stop that lost
    // the stamps would leave a pane ae can no longer place.
    assert_eq!(rig.pane_fact(&pane, "#{pane_id}"), pane);
    assert_eq!(rig.pane_fact(&pane, "#{@ae_agent}"), "scout");
    assert_eq!(rig.pane_fact(&pane, "#{@ae_slot}"), "spawned.0");
    // Canonicalised on both sides: macOS answers `/private/tmp` where the
    // record says `/tmp`, and the claim is that they are the SAME directory.
    let canonical = |path: &str| {
        std::fs::canonicalize(path)
            .map_or_else(|_| path.to_owned(), |path| path.display().to_string())
    };
    assert_eq!(
        canonical(&rig.pane_fact(&pane, "#{pane_current_path}")),
        canonical(&work_dir)
    );
    // TWO records: ae stopped the tool, then moved the seat. The stop names
    // the binary it stopped, because the meta keeps only the current one.
    let events = rig.events();
    assert!(events.contains("stopped claude in place"), "{events}");
    assert!(events.contains("reseated scout"), "{events}");
}

/// `reseat` of the seat `scout`, typed in the lead's pane.
fn reseat_scout(rig: &Rig, tail: &[&str]) -> (Option<i32>, String, String) {
    let mut words = vec!["reseat", rig.session.as_str(), "scout"];
    words.extend_from_slice(tail);
    rig.run_top(&rig.main_pane, &words)
}

#[test]
fn a_worker_with_its_own_folder_carries_its_conversation_in_that_folder() {
    let rig = Rig::new("owncarry");
    let seat = own_folder_seat(&rig, "owncarry");

    let (code, out, err) = reseat_scout(&rig, &["--using", "fake-claude-b"]);

    assert_eq!(code, Some(0), "out={out} err={err}");
    let (argv, cwd) = launch_receipt(&rig, 2);
    assert_eq!(cwd, format!("cwd={}", seat.folder.display()), "{argv}");
    assert!(argv.contains(&format!("--resume {OWN_ID}")), "{argv}");
    assert!(!argv.contains("--session-id"), "{argv}");
    let project = ae::carry::project_key(&seat.folder);
    let carried = rig.scratch.join("home-b/projects").join(project);
    assert!(carried.join(format!("{OWN_ID}.jsonl")).exists(), "{out}");
}

#[test]
fn a_worker_whose_folder_is_gone_is_refused_before_its_tool_is_stopped() {
    let rig = Rig::new("owngone");
    let seat = own_folder_seat(&rig, "owngone");
    let pid = rig.tool_pid(&seat.pane, "claude");
    assert!(pid.is_some());
    assert!(std::fs::remove_dir_all(&seat.folder).is_ok());

    // Another tool: no conversation travels, so no carry check refuses first.
    let (code, out, err) = reseat_scout(&rig, &["--using", "fake-opencode"]);

    assert_ne!(code, Some(0), "out={out} err={err}");
    let folder = seat.folder.display().to_string();
    assert!(
        [folder.as_str(), "scout", "spawned.0"]
            .iter()
            .any(|name| err.contains(name)),
        "the refusal names the folder or the seat: {err}"
    );
    assert_eq!(rig.tool_pid(&seat.pane, "claude"), pid, "{err}");
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude-a");
    assert_eq!(rig.meta_row("harness_session.spawned.0"), OWN_ID);
    assert!(!rig.events().contains("stopped claude"), "{err}");
}

#[test]
fn a_named_conversation_is_looked_up_in_the_workers_own_folder() {
    let rig = Rig::new("ownpick");
    let seat = own_folder_seat(&rig, "ownpick");
    let pid = rig.tool_pid(&seat.pane, "claude");
    // No login holds this one, so the refusal names the folder ae looked for.
    let absent = "33333333-3333-4333-8333-333333333333";

    let tail = ["--conversation", absent, "--using", "fake-claude-b"];
    let (code, out, err) = reseat_scout(&rig, &tail);

    assert_ne!(code, Some(0), "out={out} err={err}");
    assert!(err.contains(&seat.folder.display().to_string()), "{err}");
    assert_eq!(rig.tool_pid(&seat.pane, "claude"), pid, "{err}");
}

#[test]
fn a_pane_that_does_not_come_back_to_a_shell_is_refused_in_the_stops_own_words() {
    // THE BOUNDED WAIT, PINNED. `respawn-pane` returns as soon as tmux has
    // STARTED the pane's command, not when that command is a shell a human
    // could type into — and the command it starts is the pane's OWN, which
    // this pane arranges to be a sleep the second time it runs. So the pane
    // never comes back inside the bound, and the stop must wait the bound out
    // and refuse IN ITS OWN WORDS, with the meta untouched. A stop that did
    // not wait would hand that pane straight to the dead proof and refuse in
    // the dead proof's words instead.
    let rig = Rig::new("slowshell");
    rig.seat_rows("spawned.0", "scout", "claude", "claude");
    record_history(&rig, "spawned.0");
    let script = rig.scratch.join("slowshell");
    assert!(
        std::fs::write(
            &script,
            "[ -f \"$0.seen\" ] && exec sleep 60\n: > \"$0.seen\"\nexec /bin/sh\n",
        )
        .is_ok(),
        "a start command that is a shell once and a sleep every time after"
    );
    let pane = rig.new_pane_running(
        "spawned.0",
        "scout",
        &format!("/bin/sh {}", script.display()),
    );
    rig.start(&pane, "spawned.0", "claude");

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "scout", "--using", "fake-opencode"],
    );

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("is not back at an idle shell after 10s"),
        "the stop's own timeout, not the dead proof's refusal: {err}"
    );
    // Nothing moved: the seat still records the profile it had, so `relaunch`
    // brings it back and a second reseat is free to try again.
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-claude");
}

#[test]
fn a_busy_seat_is_refused_and_the_flag_does_not_lift_it() {
    // NEVER A SILENT MID-TURN KILL. The frame says a turn is running, and no
    // flag makes that a reason to stop: `--stop-unknown` lifts an UNREADABLE
    // frame, never a read one.
    let rig = Rig::new("busymove");
    rig.seat_rows("worker.1", "w1", "claude", "claude");
    let pane = rig.new_pane("worker.1", "w1");
    rig.start(&pane, "worker.1", "claude");
    rig.mark_busy(&pane);

    for tail in [
        &["w1", "--using", "fake-grok"][..],
        &["w1", "--using", "fake-grok", "--stop-unknown"][..],
    ] {
        let mut args = vec!["reseat", &rig.session];
        args.extend(tail);
        let (code, out, err) = rig.run_top(&rig.main_pane.clone(), &args);
        assert_eq!(code, Some(1), "{tail:?} out={out} err={err}");
        assert!(
            err.contains("is BUSY") && err.contains(&pane) && err.contains("interrupt w1"),
            "{tail:?}: the refusal names the state, the pane and the next step: {err}"
        );
        assert!(
            rig.tool_pid(&pane, "claude").is_some(),
            "{tail:?}: the busy tool is still running"
        );
        assert_eq!(rig.meta_row("profile.worker.1"), "fake-claude");
        assert!(!rig.dir.join("seed.w1.md").exists(), "{tail:?}: no seed");
        // NOTHING WAS WRITTEN, and the audit is where that would show first.
        assert!(
            !rig.events().contains("stopped"),
            "{tail:?}: a refusal recorded a stop: {}",
            rig.events()
        );
    }
}

#[test]
fn a_frame_ae_cannot_read_is_refused_until_the_flag_says_otherwise() {
    // An UNMODELLED harness has no grammar ae can read a running turn from.
    // That is not permission to kill it — it is a refusal that names the flag.
    let rig = Rig::new("blindmove");
    let pane = rig.seat("worker.1", "w1", "grok");

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "w1", "--using", "fake-opencode"],
    );

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("cannot read") && err.contains(&pane) && err.contains("--stop-unknown"),
        "the refusal names the gap, the pane and the way past it: {err}"
    );
    assert_eq!(rig.meta_row("profile.worker.1"), "fake-grok");
    assert!(rig.tool_pid(&pane, "grok").is_some(), "still running");
    assert!(
        !rig.events().contains("stopped"),
        "a refusal recorded a stop: {}",
        rig.events()
    );
    // PANE BYTES ARE NOT EVIDENCE: the fake logs everything it is sent, so an
    // EMPTY receipt is the proof that nothing was typed at the live agent.
    assert!(
        rig.received().is_empty(),
        "the live agent received: {:?}",
        rig.received()
    );
    assert!(
        !rig.dir.join("seed.w1.md").exists(),
        "no seed was published"
    );

    // With the flag, the same seat stops and moves — same pane, new tool.
    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &[
            "reseat",
            &rig.session,
            "w1",
            "--using",
            "fake-opencode",
            "--stop-unknown",
        ],
    );
    assert_eq!(code, Some(0), "out={out} err={err}");
    assert!(rig.tool_pid(&pane, "opencode").is_some(), "moved in place");
    assert_eq!(rig.meta_row("profile.worker.1"), "fake-opencode");
    assert!(rig.events().contains("stopped grok in place"), "audited");
}

#[test]
fn a_seat_on_its_usage_limit_over_an_empty_box_is_stopped_without_the_flag() {
    // Claude at its limit draws its own limit row where the `done` summary
    // would sit, so its frame reads neither idle nor busy. The vendor's own
    // row over an EMPTY box, read twice, is the proof the stop needs.
    let rig = Rig::new("limitmove");
    rig.seat_rows("spawned.0", "scout", "claude", "claude");
    record_history(&rig, "spawned.0");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "claude");
    rig.mark_limited(&pane);

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "scout", "--using", "fake-opencode"],
    );

    assert_eq!(
        code,
        Some(0),
        "out={out} err={err}\nframe was:\n{}",
        rig.capture(&pane)
    );
    assert!(rig.tool_pid(&pane, "opencode").is_some(), "moved in place");
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-opencode");
    assert!(rig.events().contains("stopped claude in place"), "audited");
}

#[test]
fn a_limit_row_over_a_draft_or_a_running_turn_proves_nothing() {
    // The limit alone is never the proof: a human's draft in the box keeps
    // the frame unreadable, and a running turn is BUSY with or without the
    // flag. Neither stops the tool, writes a seed or records a stop.
    let rig = Rig::new("limitheld");
    rig.seat_rows("worker.1", "w1", "claude", "claude");
    let pane = rig.new_pane("worker.1", "w1");
    rig.start(&pane, "worker.1", "claude");
    rig.mark_limited(&pane);
    rig.mark_draft(&pane);
    let refused = |tail: &[&str], words: &[&str]| {
        let mut args = vec!["reseat", &rig.session, "w1", "--using", "fake-grok"];
        args.extend(tail);
        let (code, out, err) = rig.run_top(&rig.main_pane.clone(), &args);
        assert_eq!(code, Some(1), "{tail:?} out={out} err={err}");
        assert!(
            words.iter().all(|word| err.contains(word)),
            "{tail:?}: {err}"
        );
        let said = format!("{out}{err}");
        for hidden in ["half a sentence", "--stop-unknown"] {
            assert!(!said.contains(hidden), "{tail:?}: {said}");
        }
        assert!(rig.tool_pid(&pane, "claude").is_some(), "{tail:?}: running");
        assert_eq!(rig.meta_row("profile.worker.1"), "fake-claude");
        assert!(!rig.dir.join("seed.w1.md").exists(), "{tail:?}: no seed");
        assert!(!rig.events().contains("stopped"), "{tail:?}: no stop");
    };
    let step = format!(
        "send or clear the text of 'w1' in pane {pane}, then run: ae reseat {} w1 --using fake-grok",
        rig.session
    );
    refused(
        &[],
        &["frame not proven (unsent text in the input box)", &step],
    );
    assert!(std::fs::remove_file(rig.scratch.join("__DRAFT__")).is_ok());
    rig.mark_busy(&pane);
    refused(&[], &["is BUSY"]);
    refused(&["--stop-unknown"], &["is BUSY"]);
}

#[test]
fn the_argv_and_the_roster_are_answered_before_any_pane_is_read() {
    // Each of these is a DURABLE fact, so each must refuse on its own terms.
    // The seat is deliberately LIVE: a ladder that read the pane first would
    // answer every one of them with "is running" instead.
    let rig = Rig::new("ladder");
    let pane = rig.seat("worker.1", "w1", "opencode");

    for (tail, want) in [
        (
            ["ghost", "--using", "fake-grok"],
            "has no seat named 'ghost'",
        ),
        (
            ["w1", "--using", "fake-opencode"],
            "already runs profile 'fake-opencode'",
        ),
        (
            ["w1", "--using", "no-such-profile"],
            "is not configured on this machine",
        ),
    ] {
        let mut args = vec!["reseat", &rig.session];
        args.extend(tail);
        let (code, out, err) = rig.run_top(&rig.main_pane.clone(), &args);
        assert_eq!(code, Some(1), "{tail:?} out={out} err={err}");
        assert!(err.contains(want), "{tail:?}: {err}");
        assert!(!err.contains("is running"), "{tail:?}: {err}");
    }
    // The roster refusal lists what IS there, so a typo is fixed in one step.
    let (_, _, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "ghost", "--using", "fake-grok"],
    );
    assert!(err.contains("lead") && err.contains("w1"), "{err}");
    assert!(rig.received().is_empty(), "{:?}", rig.received());
    assert_eq!(rig.meta_row("profile.worker.1"), "fake-opencode");
    // THE ORDER PROOF, now that this verb can end a tool: a typo must never
    // reach the stop, so the seat's tool is still the one that was running.
    assert!(rig.tool_pid(&pane, "opencode").is_some(), "never stopped");
}

#[test]
fn a_seat_of_another_session_is_refused_for_a_caller_ae_stamped() {
    // A stamped pane IS a seat, and rule 8c's boundary holds here as it does
    // for every other agent-to-agent verb. A human's own shell carries no
    // stamp and is not refused — that caller is the point of the verb.
    let rig = Rig::new("cross");
    let other = rig.scratch.join("sessions").join("other");
    assert!(std::fs::create_dir_all(&other).is_ok(), "a second session");
    assert!(
        std::fs::write(
            other.join("meta"),
            format!(
                "session=other\nmeta_version=2\nmode=local\nwork_dir={}\n\
                 seat.main=peer\nprofile.main=fake-grok\nagent_bin.main=grok\n\
                 tmux_server_kind=socket\ntmux_server={}\n",
                rig.scratch.display(),
                rig.scratch.join("no-server.sock").display(),
            ),
        )
        .is_ok(),
        "the second session's meta"
    );

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", "other", "peer", "--using", "fake-codex"],
    );

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("caller's own session only") && err.contains(&rig.session),
        "the refusal names the boundary and where the caller is: {err}"
    );
    assert!(
        std::fs::read_to_string(other.join("meta"))
            .unwrap_or_default()
            .contains("profile.main=fake-grok"),
        "the other session's meta is untouched"
    );
}

#[test]
fn a_pane_stamped_for_another_slot_is_refused_before_the_lock() {
    // The roster and the pane's own stamp are two records, and they disagree
    // only when a stamp is stale or a meta was hand-edited. The move would
    // then be PUBLISHED for one seat and PASTED into another's pane, so it is
    // refused with both readings named.
    let rig = Rig::new("slotskew");
    rig.seat_rows("spawned.0", "scout", "grok", "grok");
    let pane = rig.new_pane("spawned.4", "scout");
    rig.start(&pane, "spawned.0", "grok");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "scout", "--using", "fake-opencode"],
    );

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("spawned.4") && err.contains("spawned.0") && err.contains(&pane),
        "the refusal names both readings and the pane: {err}"
    );
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-grok");
    assert!(
        !rig.dir.join("seed.scout.md").exists(),
        "no seed was published"
    );
}

/// The published mode of one file, for the 0600 assertions.
fn mode_of(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path)
        .map(|meta| meta.permissions().mode() & 0o777)
        .unwrap_or_default()
}

#[test]
fn a_move_onto_a_tool_that_takes_its_id_at_launch_gets_a_fresh_one_and_a_lost_seed_fails_loudly() {
    // TWO rules on one move, because the fixture gives both for free.
    //
    // The other half of the conversation rule: opencode's id is captured after
    // the fact and reads `pending`, grok's is passed on the launch line and
    // must be a FRESH uuid — never the predecessor's, and never `pending`.
    //
    // And the seat is up while its SEED never landed. This fake draws no input
    // box, so the delivery cannot be proven and ae will not claim it: the move
    // is real and recorded, the exit is 1, and the refusal hands over the
    // command that re-sends the kept seed by hand.
    let rig = Rig::new("freshid");
    rig.seat_rows("spawned.0", "scout", "opencode", "opencode");
    record_history(&rig, "spawned.0");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "opencode");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "scout", "--using", "fake-grok"],
    );

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("seed undelivered") && err.contains("a turn never landed"),
        "the seat is up and the turn is not claimed: {err}"
    );
    assert!(
        err.contains("send scout") && err.contains("seed.scout.md"),
        "the hand-send command names the kept seed: {err}"
    );
    assert!(
        rig.tool_pid(&pane, "grok").is_some(),
        "the seat IS up — only the turn failed"
    );
    let id = rig.meta_row("harness_session.spawned.0");
    assert_ne!(id, OLD_ID, "not the predecessor's");
    assert_ne!(id, "pending", "grok takes one at launch");
    // The canonical shape, spelled here rather than reached for through a
    // private module: 8-4-4-4-12 lowercase hex with the dashes where they go.
    let groups: Vec<usize> = id.split('-').map(str::len).collect();
    assert_eq!(groups, vec![8, 4, 4, 4, 12], "a canonical uuid: {id:?}");
    assert!(
        id.chars()
            .all(|ch| ch == '-' || ch.is_ascii_digit() || ch.is_ascii_lowercase()),
        "lowercase hex only: {id:?}"
    );
    // And the predecessor is tagged with the tool that owned it, which is the
    // OLD one here — the tag follows the conversation, not the arrival.
    assert_eq!(
        rig.meta_row("harness_session_prior.spawned.0"),
        format!("opencode:{OLD_ID}")
    );
    // The launch line carried it: grok is the class that takes `--session-id`.
    assert!(
        rig.launched().contains(&format!("--session-id {id}")),
        "the new conversation reached the launch line: {}",
        rig.launched()
    );
}

#[test]
fn a_reseat_records_who_asked_and_which_way_the_seat_moved() {
    // The audit trail's own pin. The meta keeps only the CURRENT profile, so
    // the event is the one place that pairs the predecessor's conversation
    // with the profile it ran under — and the actor must be the SEAT that ran
    // the command, never a blanket `human`.
    let rig = Rig::new("record");
    rig.seat_rows("spawned.0", "scout", "grok", "grok");
    record_history(&rig, "spawned.0");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "grok");
    rig.kill_tools(&pane);

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "scout", "--using", "fake-opencode"],
    );
    assert_eq!(code, Some(0), "out={out} err={err}");

    let events = rig.events();
    // THE MOVE's record, not the stop's: this seat was running, so the stop
    // wrote a `reseat` record of its own first, and the conversation is a fact
    // about the move. A stop names no conversation at all.
    let line = events
        .lines()
        .find(|line| line.contains("\"action\":\"reseat\"") && line.contains("reseated scout"))
        .unwrap_or_default();
    assert!(
        line.contains("\"actor\":\"lead\""),
        "the calling SEAT, not `human`: {line}"
    );
    assert!(
        line.contains("from fake-grok to fake-opencode"),
        "the move, both ends: {line}"
    );
    assert!(
        line.contains(&format!("prior {OLD_ID}")),
        "the conversation the seat is leaving: {line}"
    );
    assert!(
        line.contains("\"target\":\"scout\"") && line.contains("\"target_slot\":\"spawned.0\""),
        "the seat it names: {line}"
    );
}

#[test]
fn a_seat_cannot_reseat_itself() {
    // The tool running the command is the one that would be replaced under it.
    // The dead proof would refuse a live caller anyway; this states the rule
    // rather than leaving it to an accident of ordering.
    let rig = Rig::new("selfmove");
    let pane = rig.seat("worker.1", "w1", "opencode");

    let (code, out, err) = rig.run_top(
        &pane,
        &["reseat", &rig.session, "w1", "--using", "fake-grok"],
    );

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains("is THIS pane") && err.contains("cannot reseat itself"),
        "the refusal says which pane and why: {err}"
    );
    assert!(
        !err.contains("is running"),
        "refused on its own terms: {err}"
    );
    assert_eq!(rig.meta_row("profile.worker.1"), "fake-opencode");
    // The refusal is decided BEFORE the lock and before any write, so the
    // caller's own tool — the one that would have been ended — is untouched.
    assert!(rig.tool_pid(&pane, "opencode").is_some(), "still running");
    assert!(rig.received().is_empty(), "{:?}", rig.received());
}

/// The nudge at the moment of choice. The seat asks from its OWN pane, so the
/// verb refuses at the self-move rule — after the target profile resolved,
/// which is where the nudge speaks — and nothing is ever stopped or moved.
#[test]
fn a_target_with_no_off_account_exit_is_named_on_stderr_and_nothing_else_changes() {
    let rig = Rig::new("nudge");
    let pane = rig.seat("worker.1", "w1", "opencode");
    let ask = || {
        rig.run_top(
            &pane,
            &["reseat", &rig.session, "w1", "--using", "fake-grok"],
        )
    };
    let (off_code, _, off) = ask();
    assert_eq!(off_code, Some(1), "{off}");
    assert!(
        !off.contains("warning"),
        "auto reseat is off, so the verb is silent about it: {off}"
    );

    let config = rig.scratch.join("config");
    let text = std::fs::read_to_string(&config).unwrap_or_default();
    assert!(
        std::fs::write(
            &config,
            text.replace(
                "layout = vertical\n",
                "layout = vertical\nauto_reseat = on\n"
            )
        )
        .is_ok(),
        "auto reseat on"
    );
    let (on_code, _, on) = ask();
    let warning = on
        .lines()
        .find(|line| line.starts_with("ae: warning: "))
        .unwrap_or_default()
        .to_owned();
    assert!(
        warning.starts_with(
            "ae: warning: profile 'fake-grok' has no auto-reseat exit off its account"
        ) && warning.contains("fake-grok = fake-opencode"),
        "the line names the profile and the row to add: {on}"
    );
    assert_eq!(
        on.lines().filter(|line| line.contains("warning")).count(),
        1,
        "exactly one line: {on}"
    );
    assert!(
        on.find("ae: warning:") < on.find("is THIS pane"),
        "the nudge comes before the verb goes on: {on}"
    );
    assert_eq!(on_code, off_code, "the exit code is untouched");
    assert_eq!(
        on.replace(&format!("{warning}\n"), ""),
        off,
        "nothing but the one line differs"
    );

    // A row for the target covers it.
    let mut covered = std::fs::read_to_string(&config).unwrap_or_default();
    covered.push_str("\n[auto_reseat]\nfake-grok = fake-codex\n");
    assert!(std::fs::write(&config, covered).is_ok(), "a covering row");
    let (code, _, err) = ask();
    assert_eq!(code, off_code);
    assert_eq!(err, off, "a covered target is silent: {err}");
    assert_eq!(rig.meta_row("profile.worker.1"), "fake-opencode");
    assert!(rig.tool_pid(&pane, "opencode").is_some(), "never stopped");
}

#[test]
fn a_pane_running_another_harness_than_its_records_is_refused_by_name_and_doctor_names_it() {
    // THE FIELD CASE (2026-09-20): the records say codex, Claude runs. Claude's
    // native install is a symlink into `versions/`, which is how tmux came to
    // read `2.1.274` while `ps` read `…/bin/claude` — the SAME layout here.
    let rig = Rig::new("mismatch");
    rig.seat_rows("worker.1", "w1", "codex", "codex");
    let pane = rig.new_pane("worker.1", "w1");
    // Every pane at its shell: NOTHING was checked, so nothing is claimed.
    let (_, blind, _) = rig.run_top(&rig.main_pane.clone(), &["doctor"]);
    let summary = blind
        .lines()
        .find(|line| line.contains("live seat(s) checked"));
    assert!(
        summary.is_some_and(|line| line.contains(" 0 of 2 live seat(s) checked; uncovered: ")),
        "{blind}"
    );
    let native = rig.scratch.join("native");
    let version = native.join("versions/2.1.274");
    assert!(std::fs::create_dir_all(native.join("bin")).is_ok());
    assert!(std::fs::create_dir_all(native.join("versions")).is_ok());
    assert!(std::fs::copy(rig.scratch.join("tools/claude"), &version).is_ok());
    crate::warm::perl(&version);
    assert!(std::os::unix::fs::symlink(&version, native.join("bin/claude")).is_ok());
    let hand = format!(
        "{} {}",
        native.join("bin/claude").display(),
        rig.scratch.join("claude.pl").display()
    );
    assert!(rig.tmux(&["send-keys", "-t", &pane, &hand, "Enter"]).0);
    for _ in 0..200 {
        if rig.tool_pid(&pane, "claude").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let meta = rig.meta();

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "w1", "--using", "fake-claude"],
    );

    assert_eq!(code, Some(1), "out={out} err={err}");
    // The tool-change note comes first and says only what a move WOULD do.
    let note = "note: 'w1' records codex and 'fake-claude' runs claude: if this move succeeds";
    assert!(err.contains(note), "{err}");
    for part in [
        "runs claude",
        "but its records say codex (profile 'fake-codex')",
        "so it did not stop claude and nothing was reseated",
        "it does not bring along any conversation held by claude",
    ] {
        assert!(err.contains(part), "{part:?} missing: {err}");
    }
    if cfg!(target_os = "macos") {
        assert!(err.contains("('2.1.274' holds its foreground)"), "{err}");
    }
    assert!(!err.contains("Let it finish"), "{err}");
    assert!(rig.tool_pid(&pane, "claude").is_some(), "claude still runs");
    assert_eq!(rig.meta(), meta, "the records are untouched");
    // Doctor names the same disagreement, and writes nothing either.
    let (_, report, _) = rig.run_top(&rig.main_pane.clone(), &["doctor"]);
    assert!(
        report.contains("records codex (profile 'fake-codex'); its pane runs claude"),
        "{report}"
    );
    assert_eq!(rig.meta(), meta, "doctor rewrote a record");
}

#[test]
fn a_tool_change_says_before_the_move_what_it_leaves_behind() {
    // THE #155 RETRY: the pane is back at its shell, the records still say
    // codex, and the move goes to claude — a fresh conversation, said first.
    let rig = Rig::new("toolnote");
    rig.seat_rows("worker.1", "w1", "codex", "codex");
    record_history(&rig, "worker.1");
    rig.new_pane("worker.1", "w1");

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &["reseat", &rig.session, "w1", "--using", "fake-claude"],
    );

    let note = format!(
        "note: 'w1' records codex and 'fake-claude' runs claude: if this move succeeds it starts \
         a fresh claude conversation and its recorded conversation {OLD_ID} stays behind as a \
         predecessor. ae searches for no conversation its records do not name; any other stays \
         in its own account."
    );
    assert!(err.contains(&note), "out={out} err={err}");
    assert_eq!(code, Some(0), "out={out} err={err}");
    assert_eq!(
        rig.meta_row("harness_session_prior.worker.1"),
        format!("codex:{OLD_ID}")
    );
    assert!(
        !rig.events().contains("searches for no"),
        "said, not recorded"
    );
}

#[test]
fn a_seat_whose_tree_also_runs_another_harness_is_never_stopped_even_with_the_flag() {
    // A stop is `respawn-pane -k`, which ends the WHOLE tree: proving the
    // recorded tool alone would end the other harness with it.
    let rig = Rig::new("mixedmove");
    rig.seat_rows("worker.1", "w1", "claude", "claude");
    let pane = rig.new_pane("worker.1", "w1");
    let foreign = format!(
        "{} -e 'sleep 600' &",
        rig.scratch.join("tools/codex").display()
    );
    assert!(rig.tmux(&["send-keys", "-t", &pane, &foreign, "Enter"]).0);
    rig.start(&pane, "worker.1", "claude");
    assert!(rig.tool_pid(&pane, "codex").is_some(), "a foreign harness");
    let (pid, meta, events) = (
        rig.pane_fact(&pane, "#{pane_pid}"),
        rig.meta(),
        rig.events(),
    );

    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &[
            "reseat",
            &rig.session,
            "w1",
            "--using",
            "fake-grok",
            "--stop-unknown",
        ],
    );

    assert_eq!(code, Some(1), "out={out} err={err}");
    for part in [
        "'w1' runs its recorded claude (profile 'fake-claude')",
        "codex (pid ",
        "nothing was stopped",
    ] {
        assert!(err.contains(part), "{part:?} missing: {err}");
    }
    assert_eq!(rig.pane_fact(&pane, "#{pane_pid}"), pid, "no respawn");
    assert!(rig.tool_pid(&pane, "claude").is_some(), "claude still runs");
    assert_eq!(
        (rig.meta(), rig.events()),
        (meta, events),
        "nothing written"
    );
}

/// claude's REAL folder-trust modal, drawn by a fake that does nothing else:
/// the frozen frame, then it only LISTENS, logging every byte the pane is sent.
/// Nothing may answer it — not the fake, and not ae.
const TRUST_FAKE: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
sub bye { system("stty sane 2>/dev/null"); exit 0; }
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
open(my $frame, '<', "__FRAME__") or die;
print "\e[H\e[2J";
while (my $row = <$frame>) { $row =~ s/\n\z//; print "$row\r\n"; }
close($frame);
while (1) {
    bye() if -e "__EXIT__";
    my $ready = '';
    vec($ready, fileno(STDIN), 1) = 1;
    if (select($ready, undef, undef, 0.05) > 0) {
        my $chunk = '';
        sysread(STDIN, $chunk, 4096);
        open(my $fh, '>>', "__RECEIVED__") or die;
        print $fh $chunk;
        close($fh);
    }
}
"#;

#[test]
fn a_seed_blocked_by_claudes_folder_trust_prompt_fails_fast_naming_it_and_the_next_step() {
    let rig = Rig::new("trust");
    rig.seat_rows("spawned.0", "scout", "grok", "grok");
    let pane = rig.new_pane("spawned.0", "scout");
    rig.start(&pane, "spawned.0", "grok");
    rig.kill_tools(&pane);
    // The modal fake, under the claude interpreter copy the rig already built,
    // added to the rig's own `[profiles]` block.
    let script = rig.scratch.join("trust.pl");
    let received = rig.scratch.join("trust-received");
    let body = TRUST_FAKE
        .replace(
            "__FRAME__",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/claude-trust/claude-trust-modal-80x24.txt"
            ),
        )
        .replace(
            "__EXIT__",
            &rig.scratch.join("__EXIT__").display().to_string(),
        )
        .replace("__RECEIVED__", &received.display().to_string());
    assert!(std::fs::write(&script, body).is_ok(), "the modal fake");
    let config = rig.scratch.join("config");
    let text = std::fs::read_to_string(&config).unwrap_or_default();
    let profile = format!(
        "fake-claude-trust = \"{} {}\"\n\n[workspace]",
        rig.scratch.join("tools").join("claude").display(),
        script.display()
    );
    assert!(
        std::fs::write(&config, text.replacen("\n[workspace]", &profile, 1)).is_ok(),
        "the profile"
    );

    let started = std::time::Instant::now();
    let (code, out, err) = rig.run_top(
        &rig.main_pane.clone(),
        &[
            "reseat",
            &rig.session,
            "scout",
            "--using",
            "fake-claude-trust",
        ],
    );
    let took = started.elapsed();

    assert_eq!(code, Some(1), "out={out} err={err}");
    for part in [
        "Quick safety check: Is this a project you created or one you trust?",
        "Enter to confirm · Esc to cancel",
        "only the human",
        &format!("answer it in pane {pane}"),
        "send scout",
        "seed.scout.md",
    ] {
        assert!(err.contains(part), "{part:?} missing: {err}");
    }
    assert!(
        took < std::time::Duration::from_secs(20),
        "it gave the pane back, not the whole 45 s readiness wait: {took:?}"
    );
    assert!(
        rig.tool_pid(&pane, "claude").is_some(),
        "the seat is up, waiting on the human"
    );
    assert_eq!(
        std::fs::read_to_string(&received).unwrap_or_default(),
        "",
        "not one byte reached the modal"
    );
    assert!(rig.dir.join("seed.scout.md").exists(), "the seed is kept");
}
// Frozen runparsed characterization: failures preserve their exact side of the move.

fn runparsed_move(rig: &Rig, profile: &str) -> (Option<i32>, String, String) {
    rig.run_top(
        &rig.main_pane,
        &["reseat", &rig.session, "scout", "--using", profile],
    )
}

#[test]
fn runparsed_lifecycle_contention_refuses_before_a_running_seat_is_stopped() {
    let rig = Rig::new("rplock");
    let pane = rig.seat("spawned.0", "scout", "claude");
    let meta = rig.meta();
    let events = rig.events();
    let held = ae::store::lock(
        &rig.scratch
            .join("sessions")
            .join(format!(".lifecycle.{}.lock", rig.session)),
        std::time::Duration::ZERO,
    )
    .unwrap_or_else(|why| panic!("fixture lifecycle lock: {why}"));

    let (code, out, err) = runparsed_move(&rig, "fake-opencode");

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert_eq!(
        err.lines().last(),
        Some(
            format!(
                "Error: another lifecycle operation holds '{}' — it waited and gave up. Try again once that finishes.",
                rig.session
            )
            .as_str()
        )
    );
    assert!(out.is_empty(), "{out}");
    assert_eq!(rig.meta(), meta);
    assert_eq!(rig.events(), events);
    assert!(rig.tool_pid(&pane, "claude").is_some());
    assert!(!rig.dir.join("seed.scout.md").exists());
    drop(held);
}

#[test]
fn runparsed_seed_publish_failure_keeps_launch_files_after_recording_the_stop() {
    let rig = Rig::new("rpseed");
    let pane = rig.seat("spawned.0", "scout", "claude");
    let marker = rig.dir.join("launch.spawned.0.started");
    let prompt = rig.dir.join("launch.spawned.0.prompt");
    assert!(std::fs::write(&prompt, "RUNPARSED FIRST MESSAGE").is_ok());
    let meta = rig.meta();
    let seed = rig.dir.join("seed.scout.md");
    assert!(std::fs::create_dir(&seed).is_ok());

    let (code, out, err) = runparsed_move(&rig, "fake-opencode");

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(
        err.contains(&format!("Error: could not publish {} (", seed.display())),
        "{err}"
    );
    assert!(err.ends_with(". Nothing was reseated.\n"), "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(seed.is_dir());
    assert!(marker.is_file(), "seed publication must precede clear_slot");
    assert_eq!(
        std::fs::read_to_string(prompt).unwrap_or_default(),
        "RUNPARSED FIRST MESSAGE"
    );
    assert_eq!(rig.meta(), meta, "stopping does not publish a seat move");
    assert!(rig.tool_pid(&pane, "claude").is_none());
    assert!(rig.tool_pid(&pane, "opencode").is_none());
    let events: Vec<_> = rig
        .events()
        .lines()
        .map(|line| {
            ae::events::Event::parse_line(line)
                .unwrap_or_else(|why| panic!("product event: {why:?}"))
        })
        .collect();
    let moves: Vec<_> = events
        .iter()
        .filter(|event| event.action == "reseat")
        .collect();
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert_eq!(
        moves[0].summary.as_deref(),
        Some(
            format!("stopped claude in place (pane {pane}) [from fake-claude to fake-opencode]")
                .as_str()
        )
    );
    assert!(rig.received().is_empty());
}

#[test]
fn runparsed_fresh_clear_failure_keeps_seed_and_old_meta_without_restoring_the_marker() {
    let rig = Rig::new("rpclear");
    let pane = rig.seat("spawned.0", "scout", "claude");
    rig.kill_tools(&pane);
    let marker = rig.dir.join("launch.spawned.0.started");
    assert!(marker.is_file());
    let prompt = rig.dir.join("launch.spawned.0.prompt");
    assert!(std::fs::create_dir(&prompt).is_ok());
    let meta = rig.meta();
    let events = rig.events();

    let (code, out, err) = runparsed_move(&rig, "fake-opencode");

    assert_eq!(code, Some(1), "out={out} err={err}");
    let line = err.lines().last().unwrap_or_default();
    assert!(
        line.starts_with("Error: the launch files of slot spawned.0 could not be cleared ("),
        "{err}"
    );
    assert!(
        line.ends_with("— the seat was not moved and 'scout' still records profile 'fake-claude'."),
        "{err}"
    );
    assert!(out.is_empty(), "{out}");
    assert!(!marker.exists(), "a fresh move restores no resume marker");
    assert!(prompt.is_dir());
    assert_eq!(rig.meta(), meta);
    assert_eq!(rig.events(), events, "no stop or move completed");
    let seed = std::fs::read_to_string(rig.dir.join("seed.scout.md")).unwrap_or_default();
    assert!(
        seed.starts_with("⟦ae:ctx⟧\n"),
        "seed is published before clear_slot: {seed}"
    );
    assert!(rig.received().is_empty());
}

#[test]
fn runparsed_a_profileless_seat_refuses_at_the_dead_proof_before_seed_or_cleanup() {
    // Characterize BS1: the run_parsed comment calls this legal, but the
    // borrowed dead proof cannot read a seat with no profile. Preserve it.
    let rig = Rig::new("rpnoprof");
    let pane = rig.seat("spawned.0", "scout", "claude");
    rig.kill_tools(&pane);
    let text = rig
        .meta()
        .lines()
        .filter(|line| !line.starts_with("profile.spawned.0="))
        .fold(String::new(), |mut text, line| {
            let _ = writeln!(text, "{line}");
            text
        });
    assert!(std::fs::write(rig.dir.join("meta"), text).is_ok());
    let marker = rig.dir.join("launch.spawned.0.started");
    let prompt = rig.dir.join("launch.spawned.0.prompt");
    assert!(std::fs::write(&prompt, "PROFILELESS FIRST MESSAGE").is_ok());
    let meta = rig.meta();
    let events = rig.events();

    let (code, out, err) = runparsed_move(&rig, "fake-opencode");

    assert_eq!(code, Some(1), "out={out} err={err}");
    assert_eq!(
        err.lines().last(),
        Some("Error: seat 'spawned.0' has no profile recorded. Nothing was reseated.")
    );
    assert!(out.is_empty(), "{out}");
    assert!(marker.is_file(), "dead proof precedes cleanup");
    assert_eq!(
        std::fs::read_to_string(prompt).unwrap_or_default(),
        "PROFILELESS FIRST MESSAGE"
    );
    assert_eq!(rig.meta(), meta);
    assert_eq!(rig.events(), events);
    assert!(!rig.dir.join("seed.scout.md").exists());
    assert!(rig.received().is_empty());
}

#[test]
fn runparsed_cover_warning_then_tool_change_note_precede_the_busy_stop_refusal() {
    let rig = Rig::new("rporder");
    let pane = rig.seat("spawned.0", "scout", "claude");
    rig.mark_busy(&pane);
    let config = rig.scratch.join("config");
    let text = std::fs::read_to_string(&config).unwrap_or_default();
    assert!(
        std::fs::write(
            config,
            text.replace(
                "layout = vertical\n",
                "layout = vertical\nauto_reseat = on\n"
            )
        )
        .is_ok()
    );
    let meta = rig.meta();
    let events = rig.events();

    let (code, out, err) = runparsed_move(&rig, "fake-opencode");

    assert_eq!(code, Some(1), "out={out} err={err}");
    let lines: Vec<_> = err.lines().collect();
    assert_eq!(lines.len(), 3, "{err}");
    assert!(
        lines[0].starts_with(
            "ae: warning: profile 'fake-opencode' has no auto-reseat exit off its account"
        ),
        "{err}"
    );
    assert!(
        lines[1].starts_with("note: 'scout' records claude and 'fake-opencode' runs opencode:"),
        "{err}"
    );
    assert!(
        lines[2].contains("is BUSY — a turn is running in pane"),
        "{err}"
    );
    assert!(out.is_empty(), "{out}");
    assert_eq!(rig.meta(), meta);
    assert_eq!(rig.events(), events);
    assert!(rig.tool_pid(&pane, "claude").is_some());
    assert!(rig.received().is_empty());
}

#[test]
fn runparsed_lifecycle_lock_is_free_while_the_successor_waits_for_its_composer() {
    let rig = Rig::new("rpunlock");
    let pane = rig.seat("spawned.0", "scout", "claude");
    rig.kill_tools(&pane);
    let mut command = super::cli::ae();
    command
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env_remove("AE_SENDER_OVERRIDE")
        .args(["reseat", &rig.session, "scout", "--using", "fake-codex"]);
    command.stdout(std::process::Stdio::piped());
    command.stderr(std::process::Stdio::piped());
    let mut child = command
        .spawn()
        .unwrap_or_else(|why| panic!("reseat child: {why}"));
    super::support::evidence("the successor", || {
        if rig.tool_pid(&pane, "codex").is_some() {
            return Ok(());
        }
        assert!(
            child.try_wait().is_ok_and(|status| status.is_none()),
            "reseat ended before successor identity"
        );
        Err(rig.capture(&pane))
    });
    let lock = rig
        .scratch
        .join("sessions")
        .join(format!(".lifecycle.{}.lock", rig.session));
    let held = super::support::evidence("a free lifecycle lock", || {
        if let Ok(held) = ae::store::lock(&lock, std::time::Duration::ZERO) {
            return Ok(held);
        }
        assert!(
            child.try_wait().is_ok_and(|status| status.is_none()),
            "reseat ended before lock release was observed"
        );
        Err("reseat runs and holds it".to_owned())
    });
    // A wait that ends undelivered keeps the text in a file, then writes a row.
    // Without both it still went on when the lock came free. The row this move
    // wrote before its start proves that the journal takes rows and reads.
    let journal = rig.events();
    assert!(
        journal.contains("\"action\":\"seat-launch\""),
        "the move's own row: {journal:?}"
    );
    let kept = rig.dir.join("undelivered.launch-spawned.0.txt");
    assert!(
        kept.try_exists().is_ok_and(|there| !there)
            && !journal.contains("launch-delivery-failed")
            && child.try_wait().is_ok_and(|status| status.is_none()),
        "the lock must be free DURING the wait: {journal}"
    );
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-codex");
    assert!(
        rig.received().is_empty(),
        "the unmodelled fake has accepted no launch turn"
    );
    drop(held);
    drop(child);
}

#[path = "reseat/quarantine2_lock_spec.rs"]
mod quarantine2_lock_spec;

// Frozen reseatfrozen acceptance R4. The transport fixture varies only the
// two stop reads of the target's screen. The seat, launch, pane option and reseat are real.
const FROZEN_RESEAT_FRAME: &str = include_str!("../fixtures/harness-state/codex-busy-280x40.txt");
const FROZEN_RESEAT_LAUNCH: &str = "33333333-3333-4333-8333-333333333333";

fn frozen_reseat_fixture(tag: &str) -> (Rig, String, u32, std::ffi::OsString) {
    use std::os::unix::fs::PermissionsExt as _;

    let rig = Rig::new(tag);
    rig.seat_rows("worker.1", "w1", "codex", "codex");
    let meta = format!("{}launch_id.worker.1={FROZEN_RESEAT_LAUNCH}\n", rig.meta());
    std::fs::write(rig.dir.join("meta"), meta)
        .unwrap_or_else(|why| panic!("recorded launch: {why}"));
    let pane = rig.new_pane("worker.1", "w1");
    rig.start(&pane, "worker.1", "codex");
    let pid = rig
        .tool_pid(&pane, "codex")
        .unwrap_or_else(|| panic!("real running tool"));
    std::fs::write(rig.scratch.join("frozen-target"), &pane)
        .unwrap_or_else(|why| panic!("fixture pane: {why}"));
    std::fs::write(rig.scratch.join("frozen-first"), FROZEN_RESEAT_FRAME)
        .unwrap_or_else(|why| panic!("first Busy capture: {why}"));
    let bin = rig.scratch.join("frozen-bin");
    std::fs::create_dir(&bin).unwrap_or_else(|why| panic!("capture shim directory: {why}"));
    let shim = bin.join("tmux");
    std::fs::write(
        &shim,
        r#"#!/usr/bin/perl
use strict;
use warnings;
use File::Basename qw(dirname);
my $root = dirname($0) . '/..';
open(my $target, '<', "$root/frozen-target") or die $!;
my $pane = <$target>;
close($target);
if (grep { $_ eq 'capture-pane' } @ARGV and $ARGV[-1] eq $pane) {
    open(my $read, '<', "$root/frozen-reads") or die $!;
    my @seen = <$read>;
    close($read);
    if (@seen < 2) {
        open(my $log, '>>', "$root/frozen-reads") or die $!;
        print $log "capture\n";
        close($log);
        my $frame = @seen == 1 && -f "$root/frozen-second" ? 'frozen-second' : 'frozen-first';
        exec '/bin/cat', "$root/$frame" or die $!;
    }
}
$ENV{PATH} =~ s/^[^:]*://;
exec 'tmux', @ARGV or die $!;
"#,
    )
    .unwrap_or_else(|why| panic!("fixture capture shim: {why}"));
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|why| panic!("executable capture shim: {why}"));
    crate::warm::script(&shim);
    let inherited = std::env::var_os("PATH").unwrap_or_else(|| panic!("test PATH"));
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&inherited)))
        .unwrap_or_else(|why| panic!("fixture PATH with the real tmux available: {why}"));
    (rig, pane, pid, path)
}

fn frozen_reseat_run(
    rig: &Rig,
    path: &std::ffi::OsStr,
    flag: bool,
) -> (Option<i32>, String, String) {
    let mut tail = vec!["--using", "fake-opencode"];
    if flag {
        tail.push("--stop-unknown");
    }
    frozen_reseat_with(rig, path, &tail)
}

fn frozen_reseat_with(
    rig: &Rig,
    path: &std::ffi::OsStr,
    tail: &[&str],
) -> (Option<i32>, String, String) {
    std::fs::write(rig.scratch.join("frozen-reads"), "")
        .unwrap_or_else(|why| panic!("reset capture log: {why}"));
    let mut command = super::cli::ae();
    command
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env_remove("AE_SENDER_OVERRIDE")
        .env("PATH", path)
        .args(["reseat", &rig.session, "w1"])
        .args(tail);
    let out = command
        .output()
        .unwrap_or_else(|why| panic!("reseat command: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn frozen_reseat_digest(frame: &str) -> u64 {
    frame.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn frozen_reseat_witness(rig: &Rig, pane: &str, value: &str) {
    assert!(
        rig.tmux(&["set-option", "-p", "-t", pane, "@ae_frozen", value])
            .0,
        "fixture witness {value:?}"
    );
}

fn frozen_reseat_refuses(
    rig: &Rig,
    pane: &str,
    pid: u32,
    result: (Option<i32>, String, String),
) -> String {
    let (code, out, err) = result;
    assert_eq!(code, Some(1), "out={out} err={err}");
    assert!(err.contains("is BUSY") && err.contains(pane), "{err}");
    assert_eq!(rig.tool_pid(pane, "codex"), Some(pid), "predecessor lives");
    assert_eq!(rig.meta_row("profile.worker.1"), "fake-codex");
    assert!(!rig.events().contains("stopped"), "no stop receipt");
    err
}

#[test]
fn reseatfrozen_only_an_opted_in_static_counted_busy_seat_moves() {
    let (rig, pane, pid, path) = frozen_reseat_fixture("fraccept");
    let start = format!("worker.1:{FROZEN_RESEAT_LAUNCH}:{pid}");
    let digest = frozen_reseat_digest(FROZEN_RESEAT_FRAME);
    let at = ae::time::Timestamp::now().epoch();
    frozen_reseat_witness(
        &rig,
        &pane,
        &format!("frozen1 {pane} {start} {digest:016x} {at}"),
    );

    let (code, out, err) = frozen_reseat_run(&rig, &path, true);
    assert_eq!(
        code,
        Some(0),
        "opted-in stop must move: out={out} err={err}"
    );
    assert!(out.contains("reseated w1"), "{out}");
    assert_eq!(rig.meta_row("profile.worker.1"), "fake-opencode");
    assert!(rig.tool_pid(&pane, "opencode").is_some(), "successor runs");
    assert!(rig.events().contains("stopped codex"), "stop audit");
}

#[test]
fn reseatfrozen_fresh_witness_gives_one_hint_without_opting_in() {
    let (rig, pane, pid, path) = frozen_reseat_fixture("frhint");
    let start = format!("worker.1:{FROZEN_RESEAT_LAUNCH}:{pid}");
    let digest = frozen_reseat_digest(FROZEN_RESEAT_FRAME);
    let at = ae::time::Timestamp::now().epoch();
    frozen_reseat_witness(
        &rig,
        &pane,
        &format!("frozen1 {pane} {start} {digest:016x} {at}"),
    );

    let err = frozen_reseat_refuses(&rig, &pane, pid, frozen_reseat_run(&rig, &path, false));
    assert_eq!(err.matches("--stop-unknown").count(), 1, "{err}");
}

#[test]
fn reseatfrozen_rejects_stale_wrong_frame_wrong_start_and_moving_witnesses() {
    let (rig, pane, pid, path) = frozen_reseat_fixture("frreject");
    let start = format!("worker.1:{FROZEN_RESEAT_LAUNCH}:{pid}");
    let digest = frozen_reseat_digest(FROZEN_RESEAT_FRAME);
    let at = ae::time::Timestamp::now().epoch();
    let no_witness = frozen_reseat_refuses(&rig, &pane, pid, frozen_reseat_run(&rig, &path, true));
    for raw in [
        "unknown".to_owned(),
        format!("frozen1 {pane} {start} {digest:016x} {}", at - 600),
        format!("frozen1 {pane} {start} {digest:016x} {}", at + 600),
        format!("frozen1 {pane} {start} {:016x} {at}", digest ^ 1),
        format!("frozen1 %999999999 {start} {digest:016x} {at}"),
        format!("frozen1 {pane} worker.1:{OLD_ID}:{pid} {digest:016x} {at}"),
        format!(
            "frozen1 {pane} worker.1:{FROZEN_RESEAT_LAUNCH}:{} {digest:016x} {at}",
            pid + 1
        ),
        format!("frozen1 {pane} {start} {digest:016x} {at} extra"),
    ] {
        frozen_reseat_witness(&rig, &pane, &raw);
        let err = frozen_reseat_refuses(&rig, &pane, pid, frozen_reseat_run(&rig, &path, true));
        assert_eq!(err, no_witness, "ordinary Busy refusal for {raw:?}");
    }
    let moving = FROZEN_RESEAT_FRAME.replacen("5m 03s", "5m 04s", 1);
    assert_ne!(moving, FROZEN_RESEAT_FRAME);
    std::fs::write(rig.scratch.join("frozen-second"), moving)
        .unwrap_or_else(|why| panic!("changed capture: {why}"));
    frozen_reseat_witness(
        &rig,
        &pane,
        &format!("frozen1 {pane} {start} {digest:016x} {at}"),
    );
    let err = frozen_reseat_refuses(&rig, &pane, pid, frozen_reseat_run(&rig, &path, true));
    assert_eq!(err, no_witness, "moving Busy keeps today's refusal");
    let reads = std::fs::read_to_string(rig.scratch.join("frozen-reads"))
        .unwrap_or_else(|why| panic!("capture log: {why}"));
    assert_eq!(reads.lines().count(), 2, "moving case exercised both reads");

    let malformed = [b"\xff\n".as_slice(), FROZEN_RESEAT_FRAME.as_bytes()].concat();
    let digest = frozen_reseat_digest(&String::from_utf8_lossy(&malformed));
    std::fs::write(rig.scratch.join("frozen-first"), &malformed)
        .unwrap_or_else(|why| panic!("invalid UTF-8: {why}"));
    std::fs::write(rig.scratch.join("frozen-second"), &malformed)
        .unwrap_or_else(|why| panic!("invalid UTF-8: {why}"));
    frozen_reseat_witness(
        &rig,
        &pane,
        &format!("frozen1 {pane} {start} {digest:016x} {at}"),
    );
    let err = frozen_reseat_refuses(&rig, &pane, pid, frozen_reseat_run(&rig, &path, true));
    assert_eq!(err, no_witness, "lossy capture is no evidence");
}

#[test]
fn reseatfrozen_a_turn_that_starts_between_the_two_reads_refuses_under_the_flag() {
    let (rig, pane, pid, path) = frozen_reseat_fixture("frlate");
    std::fs::write(
        rig.scratch.join("frozen-first"),
        include_str!("../fixtures/harness-state/codex-idle-112x40.txt"),
    )
    .unwrap_or_else(|why| panic!("first idle capture: {why}"));
    std::fs::write(rig.scratch.join("frozen-second"), FROZEN_RESEAT_FRAME)
        .unwrap_or_else(|why| panic!("second Busy capture: {why}"));
    let start = format!("worker.1:{FROZEN_RESEAT_LAUNCH}:{pid}");
    let digest = frozen_reseat_digest(FROZEN_RESEAT_FRAME);
    let at = ae::time::Timestamp::now().epoch();
    frozen_reseat_witness(
        &rig,
        &pane,
        &format!("frozen1 {pane} {start} {digest:016x} {at}"),
    );

    frozen_reseat_refuses(&rig, &pane, pid, frozen_reseat_run(&rig, &path, true));
    let reads = std::fs::read_to_string(rig.scratch.join("frozen-reads"))
        .unwrap_or_else(|why| panic!("capture log: {why}"));
    assert_eq!(reads.lines().count(), 2, "the Busy came on the second read");
}

#[test]
fn reseatfrozen_a_busy_frame_the_witness_cannot_serve_refuses_on_the_first_read() {
    let (rig, pane, pid, path) = frozen_reseat_fixture("frfirst");
    let streaming =
        include_str!("../fixtures/harness-state/codex-stream-ruled-0.174.0-80w.txt").as_bytes();
    let lossy = [b"\xff\n".as_slice(), FROZEN_RESEAT_FRAME.as_bytes()].concat();
    for (name, frame) in [
        ("spinner Busy", streaming),
        ("lossy counted Busy", lossy.as_slice()),
    ] {
        std::fs::write(rig.scratch.join("frozen-first"), frame)
            .unwrap_or_else(|why| panic!("{name} capture: {why}"));
        let digest = frozen_reseat_digest(&String::from_utf8_lossy(frame));
        let at = ae::time::Timestamp::now().epoch();
        frozen_reseat_witness(
            &rig,
            &pane,
            &format!("frozen1 {pane} worker.1:{FROZEN_RESEAT_LAUNCH}:{pid} {digest:016x} {at}"),
        );
        for flag in [true, false] {
            let err = frozen_reseat_refuses(&rig, &pane, pid, frozen_reseat_run(&rig, &path, flag));
            assert!(!err.contains("--stop-unknown"), "{name}: no hint: {err}");
            let reads = std::fs::read_to_string(rig.scratch.join("frozen-reads"))
                .unwrap_or_else(|why| panic!("capture log: {why}"));
            assert_eq!(
                reads.lines().count(),
                1,
                "{name} (flag {flag}) refuses on the first read"
            );
        }
    }
}

#[allow(
    clippy::expect_used,
    reason = "fixture failures name the artifact and abort the test"
)]
mod codexver_spec {
    use super::Rig;

    // Frozen codexver acceptance. The vendor substitute supplies its version
    // answer and reproduces captured TUI bytes. Tmux, _run and reseat are real.
    const CODEXVER_SESSION_ID: &str = "11111111-2222-4333-8444-555555555555";
    const CODEXVER_LAUNCH_ID: &str = "22222222-3333-4444-8555-666666666666";
    const CODEXVER_IDLE: &str =
        include_str!("../fixtures/harness-state/codex-idle-blank-0.174.0-80w.txt");
    const CODEXVER_WARNING: &str =
        include_str!("../fixtures/harness-state/codex-idle-blank-warning-0.174.0-80w.txt");
    const CODEXVER_STREAM_OLD: &str =
        include_str!("../fixtures/harness-state/codex-stream-blank-0.173.0-80w.txt");
    const CODEXVER_STREAM: &str =
        include_str!("../fixtures/harness-state/codex-stream-blank-0.174.0-80w.txt");
    const ESC: &str = " -c tui.keymap.chat.interrupt_turn=esc";
    const F12: &str = " -c tui.keymap.chat.interrupt_turn=f12";

    struct CodexVersionRig {
        rig: Rig,
        pane: String,
        program: std::path::PathBuf,
    }

    impl CodexVersionRig {
        fn new(tag: &str, version: &str, frame: &str, probe: bool) -> Self {
            Self::with_launch_options(tag, version, frame, probe, ESC)
        }

        fn with_launch_options(
            tag: &str,
            version: &str,
            frame: &str,
            probe: bool,
            launch_options: &str,
        ) -> Self {
            use std::fs;
            use std::os::unix::fs::PermissionsExt as _;

            let rig = Rig::new(tag);
            rig.seat_rows("worker.1", "w1", "codex", "codex");
            let config_path = rig.scratch.join("config");
            let config = fs::read_to_string(&config_path).expect("rig config");
            let interpreter = rig.scratch.join("tools/codex");
            let program = rig.scratch.join("codex");
            let original = format!(
                "\"{} {}\"",
                interpreter.display(),
                rig.scratch.join("codex.pl").display()
            );
            assert!(
                config.contains(&original),
                "the profile to replace: {config}"
            );
            let config = config.replace(
                &original,
                &format!("\"{}{launch_options}\"", program.display()),
            );
            fs::write(
                &config_path,
                format!(
                    "{config}\nversion_probe = {}\n",
                    if probe { "on" } else { "off" }
                ),
            )
            .expect("fixture probe setting");
            fs::write(
                rig.dir.join("meta"),
                format!(
                    "{}session_id={CODEXVER_SESSION_ID}\nlaunch_id.worker.1={CODEXVER_LAUNCH_ID}\n",
                    rig.meta(),
                ),
            )
            .expect("the real launch and session identity carried by the fixture");
            assert!(
                rig.tmux(&[
                    "set-option",
                    "-t",
                    &rig.session,
                    "@ae_session_uuid",
                    CODEXVER_SESSION_ID,
                ])
                .0,
                "fixture's session incarnation"
            );
            for (key, value) in [
                ("AE_HOME", rig.scratch.as_path()),
                ("CONFIG_FILE", &config_path),
            ] {
                assert!(
                    rig.tmux(&[
                        "set-environment",
                        "-t",
                        &rig.session,
                        key,
                        value.to_str().expect("scratch path"),
                    ])
                    .0,
                    "fixture pane environment for {key}"
                );
            }
            for key in ["AE_SENDER_OVERRIDE", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
                assert!(
                    rig.tmux(&["set-environment", "-r", "-t", &rig.session, key])
                        .0,
                    "remove inherited pane environment for {key}"
                );
            }
            fs::write(
                &program,
                format!("#!{}\n{}", interpreter.display(), CODEXVER_PROGRAM),
            )
            .expect("vendor substitute");
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
            crate::warm::script(&program);
            let pane = rig.new_pane("worker.1", "w1");
            let fixture = Self { rig, pane, program };
            fixture.set_screen(version, frame);
            fixture.rig.start(&fixture.pane, "worker.1", "codex");
            fixture.clear_history();
            let recorded = fixture.rig.meta_row("version.worker.1");
            assert_eq!(
                recorded,
                if probe { version } else { "" },
                "real _run version result"
            );
            fixture
        }

        fn set_screen(&self, version: &str, frame: &str) {
            std::fs::write(self.rig.scratch.join("codex-version"), version)
                .expect("vendor version");
            std::fs::write(self.rig.scratch.join("codex-screen"), frame).expect("vendor screen");
        }

        fn clear_history(&self) {
            assert!(self.rig.tmux(&["clear-history", "-t", &self.pane]).0);
        }

        fn move_to_opencode(&self, allow_unknown: bool) -> (Option<i32>, String, String) {
            let mut args = vec![
                "reseat",
                &self.rig.session,
                "w1",
                "--using",
                "fake-opencode",
            ];
            if allow_unknown {
                args.push("--stop-unknown");
            }
            self.rig.run_top(&self.rig.main_pane, &args)
        }

        fn assert_refused(&self, reason: &str, allow_unknown: bool) {
            let prior = self
                .rig
                .tool_pid(&self.pane, "codex")
                .expect("live vendor substitute");
            let (code, out, err) = self.move_to_opencode(allow_unknown);
            assert_eq!(code, Some(1), "expected hold ({reason}): {out}{err}");
            assert!(err.contains(reason) && err.contains(&self.pane), "{err}");
            assert_eq!(
                self.rig.tool_pid(&self.pane, "codex"),
                Some(prior),
                "same running process"
            );
            assert_eq!(self.rig.meta_row("profile.worker.1"), "fake-codex");
            assert!(
                !self.rig.events().contains("stopped codex"),
                "no stop receipt"
            );
        }

        fn assert_moved(&self) {
            let (code, out, err) = self.move_to_opencode(false);
            assert_eq!(
                code,
                Some(0),
                "current release must admit the idle seat: {out}{err}"
            );
            assert!(
                self.rig.tool_pid(&self.pane, "opencode").is_some(),
                "successor in the same pane"
            );
            assert_eq!(self.rig.meta_row("profile.worker.1"), "fake-opencode");
            assert!(
                self.rig.events().contains("stopped codex in place"),
                "stop receipt"
            );
        }
    }

    // The script and its copied interpreter both have the vendor's process name
    // on Linux and macOS. Match --version before opening or drawing the TUI.
    const CODEXVER_PROGRAM: &str = r#"
use strict;
use warnings;
use File::Basename qw(dirname);
my $dir = dirname($0);
if (@ARGV == 1 && $ARGV[0] eq '--version') {
    open(my $version, '<', "$dir/codex-version") or die $!;
    print "codex-cli ", <$version>, "\n";
    exit 0;
}
open(my $screen, '<', "$dir/codex-screen") or die $!;
$| = 1;
print "\e[H\e[2J", <$screen>;
open(my $ready, '>', "$dir/drawn.$$") or die $!;
print $ready 'Ask Codex to do anything';
close($ready) or die $!;
while (-d $dir && !-e "$dir/__EXIT__") { select(undef, undef, undef, 0.05); }
"#;

    #[test]
    fn codexver_current_release_at_floor_admits_reseat() {
        CodexVersionRig::new("cvfloor", "0.174.0", CODEXVER_IDLE, true).assert_moved();
    }

    #[test]
    fn codexver_newer_release_admits_the_warning_footer() {
        CodexVersionRig::with_launch_options("cvwarn", "0.175.0", CODEXVER_WARNING, true, F12)
            .assert_moved();
    }

    #[test]
    fn codexver_build_metadata_does_not_move_the_version_floor() {
        CodexVersionRig::new("cvbuild", "0.174.0+build.1", CODEXVER_IDLE, true).assert_moved();
    }

    #[test]
    fn codexver_release_without_opt_in_keeps_blank_idle_unproved() {
        for (tag, version, frame) in [
            ("cvnoesc", "0.174.0", CODEXVER_IDLE),
            ("cvnowarn", "0.175.0", CODEXVER_WARNING),
            ("cvnobuild", "0.174.0+build.1", CODEXVER_IDLE),
        ] {
            CodexVersionRig::with_launch_options(tag, version, frame, true, "")
                .assert_refused("cannot read", false);
        }
    }

    #[test]
    fn codexver_only_an_unambiguous_measured_interrupt_binding_opts_in() {
        for (tag, launch_options) in [
            ("cvoempty", " -c tui.keymap.chat.interrupt_turn=[]"),
            ("cvoother", " -c tui.keymap.chat.interrupt_turn=f11"),
            (
                "cvoshadow",
                " -c tui.keymap.chat.interrupt_turn=esc --config=tui.keymap.chat.interrupt_turn=[]",
            ),
            ("cvoprompt", " -- '-c tui.keymap.chat.interrupt_turn=esc'"),
        ] {
            CodexVersionRig::with_launch_options(
                tag,
                "0.174.0",
                CODEXVER_IDLE,
                true,
                launch_options,
            )
            .assert_refused("cannot read", false);
        }
    }

    #[test]
    fn codexver_older_release_and_probe_off_keep_blank_idle_unproved() {
        for (tag, version, probe) in [
            ("cvold", "0.173.0", true),
            ("cvnum", "0.99.9", true),
            ("cvpre", "0.174.0-rc.1", true),
            ("cvoff", "0.174.0", false),
        ] {
            CodexVersionRig::new(tag, version, CODEXVER_IDLE, probe)
                .assert_refused("cannot read", false);
        }
    }

    #[test]
    fn codexver_a_legacy_version_row_without_its_writer_keeps_the_hold() {
        let fixture = CodexVersionRig::new("cvlegacy", "0.174.0", CODEXVER_IDLE, false);
        let meta = format!("{}version.worker.1=0.174.0\n", fixture.rig.meta());
        std::fs::write(fixture.rig.dir.join("meta"), meta).expect("old diagnostic row");
        fixture.assert_refused("cannot read", false);
    }

    #[test]
    fn codexver_duplicate_release_cannot_authorize_a_stop() {
        let fixture = CodexVersionRig::new("cvdup", "0.174.0", CODEXVER_IDLE, true);
        let meta = format!("{}version.worker.1=0.174.0\n", fixture.rig.meta());
        std::fs::write(fixture.rig.dir.join("meta"), meta).expect("duplicate release row");
        fixture.assert_refused("cannot read", false);
    }

    #[test]
    fn codexver_same_pane_and_launch_do_not_prove_a_replacement_process() {
        use std::time::{Duration, Instant};

        let fixture = CodexVersionRig::new("cvstale", "0.174.0", CODEXVER_IDLE, true);
        let orig = fixture
            .rig
            .tool_pid(&fixture.pane, "codex")
            .expect("original start");
        let meta = fixture.rig.meta();
        fixture.rig.kill_tools(&fixture.pane);
        fixture.set_screen("0.173.0", CODEXVER_STREAM_OLD);
        // The operator launches Codex directly from the same pane. That process
        // has the same harness name and a different start. It records no version.
        let line = format!("'{}'", fixture.program.display());
        assert!(
            fixture
                .rig
                .tmux(&["send-keys", "-t", &fixture.pane, &line, "Enter"])
                .0
        );
        let deadline = Instant::now() + crate::support::PANE_WAIT;
        loop {
            if let Some(pid) = fixture.rig.tool_pid(&fixture.pane, "codex")
                && pid != orig
                && fixture.rig.scratch.join(format!("drawn.{pid}")).is_file()
                && fixture
                    .rig
                    .capture(&fixture.pane)
                    .contains("← for agents · ? for shortcuts")
            {
                break;
            }
            assert!(Instant::now() < deadline, "replacement frame was not drawn");
            std::thread::sleep(Duration::from_millis(50));
        }
        fixture.clear_history();
        assert_eq!(
            fixture
                .rig
                .capture(&fixture.pane)
                .matches("Ask Codex to do anything")
                .count(),
            1,
            "the old composer is outside the capture"
        );
        assert_eq!(
            fixture.rig.meta(),
            meta,
            "the current pane still has the old record"
        );
        fixture.assert_refused("cannot read", false);
    }

    #[test]
    fn codexver_current_release_preserves_the_streaming_busy_refusal() {
        let fixture = CodexVersionRig::new("cvbusy", "0.174.0", CODEXVER_STREAM, true);
        for allow_unknown in [false, true] {
            fixture.assert_refused("is BUSY", allow_unknown);
        }
    }

    #[test]
    fn codexver_current_release_does_not_admit_a_working_blank_frame() {
        let working = include_str!("../fixtures/harness-state/codex-working-blank-0.174.0-80w.txt");
        let startup =
            include_str!("../fixtures/harness-state/codex-steer-pending-blank-0.174.0-80w.txt");
        for (tag, frame) in [("cvwork", working), ("cvstart", startup)] {
            CodexVersionRig::new(tag, "0.174.0", frame, true).assert_refused("cannot read", false);
        }
    }

    #[test]
    fn codexver_watchdog_publishes_idle_only_for_the_current_opted_in_release() {
        use ae::harness_state::{HarnessState, observed_from_option};
        use std::time::{Duration, Instant};

        for (tag, version, launch_options, expected) in [
            ("cvwdold", "0.173.0", ESC, HarnessState::Unknown),
            ("cvwdno", "0.174.0", "", HarnessState::Unknown),
            ("cvwdnow", "0.174.0", ESC, HarnessState::Idle),
        ] {
            let fixture = CodexVersionRig::with_launch_options(
                tag,
                version,
                CODEXVER_IDLE,
                true,
                launch_options,
            );
            let rig = &fixture.rig;
            let log = std::fs::File::create(rig.scratch.join("watchdog.log")).expect("daemon log");
            let mut daemon = crate::cli::ae();
            daemon
                .arg("_watchdog-run")
                .arg(&rig.dir)
                .args([
                    "--interval",
                    "1",
                    "--stale-secs",
                    "999999",
                    "--tg-supervise-secs",
                    "0",
                ])
                .env("HOME", &rig.scratch)
                .env("AE_HOME", &rig.scratch)
                .env("CONFIG_FILE", rig.scratch.join("config"))
                .env_remove("TMUX")
                .env_remove("TMUX_PANE")
                .env_remove("AE_SENDER_OVERRIDE")
                .env_remove("CLAUDE_CONFIG_DIR")
                .env_remove("CODEX_HOME")
                .stdout(std::process::Stdio::null())
                .stderr(log);
            // OwnedChild kills and reaps this daemon on success and unwind.
            let mut child: crate::cli::OwnedChild = daemon.spawn().expect("real watchdog");
            let deadline = Instant::now() + crate::support::PANE_WAIT;
            let observed = loop {
                let raw = rig.pane_fact(&fixture.pane, "#{@ae_observed}");
                if !raw.is_empty()
                    && (expected == HarnessState::Unknown
                        || observed_from_option(&raw) == expected
                        || Instant::now() >= deadline)
                {
                    break raw;
                }
                assert!(
                    child.try_wait().expect("daemon status").is_none(),
                    "watchdog exited early"
                );
                assert!(
                    Instant::now() < deadline,
                    "{tag}: watchdog published no state: {}",
                    std::fs::read_to_string(rig.scratch.join("watchdog.log")).unwrap_or_default(),
                );
                std::thread::sleep(Duration::from_millis(100));
            };
            assert_eq!(
                observed_from_option(&observed),
                expected,
                "{tag}: actual watchdog verdict {observed:?}"
            );
        }
    }
}
#[allow(
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "keep the real launch cases and their observed argv and stamps together"
)]
#[test]
fn busy_launch_pins_only_the_compatible_orchestrator_main_even_with_probe_off() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    const LAUNCH: &str = "22222222-3333-4444-8555-666666666666";
    const SUBMIT: &str = r#"tui.keymap.composer.submit="enter""#;
    const TITLE: &str = r#"tui.terminal_title=["session-id"]"#;
    const VENDOR: &str = r#"
use strict;
use warnings;
use File::Basename qw(dirname);
my $root = dirname($0);
if (@ARGV == 1 && $ARGV[0] eq '--version') {
    open(my $asked, '>>', "$root/probed") or die $!;
    print $asked "version\n";
    close($asked) or die $!;
    print "codex-cli 0.177.4\n";
    exit 0;
}
open(my $argv, '>', "$root/executed-argv") or die $!;
print $argv join("\n", @ARGV), "\n";
close($argv) or die $!;
$| = 1;
print "Ask Codex to do anything\r\n";
open(my $drawn, '>', "$root/drawn.$$") or die $!;
print $drawn 'Ask Codex to do anything';
close($drawn) or die $!;
while (-d $root && !-e "$root/__EXIT__") { select(undef, undef, undef, 0.05); }
"#;

    for (name, slot, orchestrator, user_config, project_config, reason) in [
        ("bslaunch", "main", true, "", "", ""),
        (
            "bsmapped",
            "main",
            true,
            "[tui.keymap.composer]\nsubmit = 'f12'\n",
            "",
            "keymap",
        ),
        (
            "bsenter",
            "main",
            true,
            "[tui.keymap.editor]\ninsert_newline = 'enter'\n",
            "",
            "keymap",
        ),
        (
            "bstitle",
            "main",
            true,
            "[tui]\nterminal_title = ['project-name']\n",
            "",
            "title",
        ),
        (
            "bsproject",
            "main",
            true,
            "",
            "[tui]\nterminal_title = ['project-name']\n",
            "title",
        ),
        ("bsbroken", "main", true, "[tui\n", "", "config"),
        ("bsworker", "worker.1", true, "", "", ""),
        ("bslocal", "main", false, "", "", ""),
    ] {
        let probes = orchestrator && slot == "main";
        let pins = probes && reason.is_empty();
        let rig = Rig::new(name);
        let config_path = rig.scratch.join("config");
        let home = rig.scratch.join("codex-home");
        let vendor = rig.scratch.join("codex");
        let interpreter = rig.scratch.join("tools/codex");
        let role = rig.scratch.join("orchestrator.config");
        fs::create_dir(&home).expect("private Codex home");
        let vendor_config = home.join("config.toml");
        fs::write(&vendor_config, user_config).expect("user Codex settings fixture");
        let overlay = if orchestrator {
            fs::write(&role, "[workspace]\norchestrator = true\n")
                .expect("orchestrator role overlay");
            format!("meta_agent=true\nlocal_config={}\n", role.display())
        } else {
            String::new()
        };
        let project_path = rig.scratch.join("work/.codex/config.toml");
        if !project_config.is_empty() {
            fs::create_dir(project_path.parent().expect(".codex project directory"))
                .expect("private project config directory");
            fs::write(&project_path, project_config).expect("project override fixture");
        }
        let profiles = fs::read_to_string(&config_path).expect("private profiles");
        let previous = format!(
            "{} {}",
            interpreter.display(),
            rig.scratch.join("codex.pl").display()
        );
        let desired = format!("CODEX_HOME={} {}", home.display(), vendor.display());
        assert_eq!(profiles.matches(&previous).count(), 1);
        fs::write(
            &config_path,
            format!(
                "{}version_probe = off\n",
                profiles.replace(&previous, &desired)
            ),
        )
        .expect("workspace probe disabled");
        fs::write(&vendor, format!("#!{}\n{VENDOR}", interpreter.display())).expect("vendor fake");
        fs::set_permissions(&vendor, fs::Permissions::from_mode(0o755))
            .expect("execute fake vendor");
        crate::warm::script(&vendor);
        let path = rig.dir.join("meta");
        let meta = rig
            .meta()
            .replace("layout=vertical\n", "layout=lead-pair\n")
            .replace(
                "profile.main=fake-opencode\nagent_bin.main=opencode\n",
                "profile.main=fake-codex\nagent_bin.main=codex\n",
            );
        assert!(meta.contains("agent_bin.main=codex"));
        fs::write(path, format!("{meta}session_id=11111111-2222-4333-8444-555555555555\n{overlay}launch_id.{slot}={LAUNCH}\n")).expect("record the exact slot and role");
        assert!(
            rig.tmux(&[
                "set-option",
                "-t",
                &rig.session,
                "@ae_session_uuid",
                "11111111-2222-4333-8444-555555555555"
            ])
            .0
        );
        for (key, value) in [
            ("AE_HOME", &rig.scratch),
            ("HOME", &rig.scratch),
            ("CONFIG_FILE", &config_path),
        ] {
            assert!(
                rig.tmux(&[
                    "set-environment",
                    "-t",
                    &rig.session,
                    key,
                    value.to_str().expect("private path")
                ])
                .0
            );
        }
        let pane = if slot == "main" {
            // The existing shell started before the private tmux environment
            // was set. Start its replacement in the project's working dir.
            assert!(
                rig.tmux(&[
                    "respawn-pane",
                    "-k",
                    "-t",
                    &rig.main_pane,
                    "-c",
                    rig.scratch
                        .join("work")
                        .to_str()
                        .expect("private work directory"),
                    "exec /bin/sh",
                ])
                .0
            );
            rig.main_pane.clone()
        } else {
            rig.seat_rows(slot, "worker", "codex", "codex");
            rig.new_pane(slot, "worker")
        };
        rig.start(&pane, slot, "codex");
        let recorded = fs::read_to_string(rig.scratch.join("executed-argv"))
            .expect("the vendor started with recorded argv");
        let args: Vec<_> = recorded.lines().collect();
        assert_eq!(
            args.windows(2).any(|words| words == ["-c", SUBMIT]),
            pins,
            "{name}: {args:?}"
        );
        assert_eq!(
            args.windows(2).any(|words| words == ["-c", TITLE]),
            pins,
            "{name}: {args:?}"
        );
        assert_eq!(
            rig.scratch.join("probed").exists(),
            probes,
            "{name}: launch probe scope"
        );
        let steer = rig.meta_row(&format!("steer_start.{slot}"));
        assert_eq!(
            rig.meta_row(&format!("steer_off.{slot}")),
            reason,
            "{name}: the recorded reason explains the idle wait"
        );
        if pins {
            let pid = rig.tool_pid(&pane, "codex").expect("actual vendor pid");
            assert!(
                steer.starts_with(&format!("0.177.4 {slot}:{LAUNCH}:{pid}:")),
                "recorded steer proof does not bind the actual launch: {steer}"
            );
            assert_eq!(rig.meta_row("version.main"), "0.177.4");
            assert!(
                rig.meta_row("version_start.main").is_empty(),
                "steer is independent of the interrupt pin"
            );
        } else {
            assert!(
                steer.is_empty(),
                "incompatible or out-of-scope launch published a steer proof: {steer}"
            );
        }
        assert_eq!(
            fs::read_to_string(vendor_config).expect("the user settings still exist"),
            user_config
        );
        if !project_config.is_empty() {
            assert_eq!(
                fs::read_to_string(project_path).expect("project settings still exist"),
                project_config
            );
        }
    }
}

/// The client `spare`, and the seat in the slot `recorded` on its account. A move
/// without `--using` needs that: the account of a plain profile follows `HOME`,
/// and each `ae` run of the rig has a `HOME` of its own, unlike the pane.
fn spare_client(rig: &Rig, recorded: Option<&str>) {
    let config = rig.scratch.join("config");
    let body =
        std::fs::read_to_string(&config).unwrap_or_else(|why| panic!("fixture profiles: {why}"));
    let body = format!(
        "{body}\n[clients]\nspare = {} config_home={}\n[client_pairs]\nfake-codex = spare\n",
        rig.scratch.join("tools/codex").display(),
        rig.scratch.join("spare").display()
    );
    assert!(std::fs::create_dir(rig.scratch.join("spare")).is_ok());
    assert!(std::fs::write(config, body).is_ok());
    if let Some(slot) = recorded {
        let home = std::fs::canonicalize(rig.scratch.join("spare"))
            .unwrap_or_else(|why| panic!("spare client home: {why}"));
        // The seat's own start recorded its account, and a reader takes the first row.
        let old = [
            format!("client.{slot}="),
            format!("config_home.{slot}="),
            format!("config_home_base.{slot}="),
        ];
        let mut meta = String::new();
        for row in rig.meta().lines() {
            if !old.iter().any(|key| row.starts_with(key.as_str())) {
                let _ = writeln!(meta, "{row}");
            }
        }
        let _ = writeln!(meta, "client.{slot}=spare");
        let _ = writeln!(meta, "config_home.{slot}={}", home.display());
        assert!(std::fs::write(rig.dir.join("meta"), meta).is_ok());
    }
}

fn check_repeat(tag: &str, tail: &[&str]) {
    let rig = Rig::new(tag);
    let pane = rig.seat(
        "worker.1",
        "w1",
        if tail == ["--fast"] { "codex" } else { "grok" },
    );
    spare_client(&rig, (tail == ["--fast"]).then_some("worker.1"));
    let mut args = vec!["reseat", &rig.session, "w1"];
    args.extend_from_slice(tail);
    let (code, out, err) = rig.run_top(&rig.main_pane, &args);
    assert_eq!(code, Some(1), "{out} {err}");
    assert!(err.contains("cannot read") && err.contains(&pane), "{err}");
    let expected = format!("ae {} --stop-unknown", args.join(" "));
    assert_eq!(
        err.split_once("run: ")
            .and_then(|(_, rest)| rest.split_once(" — "))
            .map(|(line, _)| line),
        Some(expected.as_str()),
        "{err}"
    );
}

#[test]
fn the_unread_frame_repeats_the_client() {
    check_repeat("againclient", &["--using", "fake-codex@spare"]);
}

#[test]
fn the_unread_frame_repeats_the_profile_and_tier() {
    check_repeat("againboth", &["--using", "fake-codex", "--fast"]);
}

#[test]
fn the_unread_frame_repeats_the_tier_alone() {
    check_repeat("againtier", &["--fast"]);
}

#[test]
fn the_unread_frame_keeps_the_bare_profile() {
    check_repeat("againplain", &["--using", "fake-opencode"]);
}

#[test]
fn a_frozen_hint_repeats_the_tier_alone() {
    let (rig, pane, pid, path) = frozen_reseat_fixture("frtier");
    spare_client(&rig, Some("worker.1"));
    let start = format!("worker.1:{FROZEN_RESEAT_LAUNCH}:{pid}");
    let digest = frozen_reseat_digest(FROZEN_RESEAT_FRAME);
    let at = ae::time::Timestamp::now().epoch();
    frozen_reseat_witness(
        &rig,
        &pane,
        &format!("frozen1 {pane} {start} {digest:016x} {at}"),
    );
    let result = frozen_reseat_with(&rig, &path, &["--fast"]);
    let err = frozen_reseat_refuses(&rig, &pane, pid, result);
    let expected = format!("ae reseat {} w1 --fast --stop-unknown", rig.session);
    let hint = err
        .lines()
        .find(|line| line.contains("judged its screen frozen"))
        .unwrap_or_else(|| panic!("missing frozen hint: {err}"));
    assert_eq!(hint.split('`').nth(1), Some(expected.as_str()), "{err}");
}

#[test]
fn a_slot_alone_cannot_move_a_live_seat_of_this_session() {
    let rig = Rig::new("halfslot");
    let pane = rig.seat("worker.1", "w1", "grok");
    let caller = rig.new_pane("worker.0", "");
    let pid = rig.tool_pid(&pane, "grok");
    assert!(pid.is_some());
    let before = (rig.meta(), rig.events(), rig.launched());
    let result = rig.run_top(
        &caller,
        &[
            "reseat",
            &rig.session,
            "w1",
            "--using",
            "fake-opencode",
            "--stop-unknown",
        ],
    );
    assert_eq!(result.0, Some(1), "{result:?}");
    assert_eq!(
        result.2.trim_end(),
        "Error: this pane carries the ae slot worker.0 but no agent name, so ae cannot tell who asks. Run it from a shell outside ae. Nothing was changed."
    );
    assert_eq!(rig.tool_pid(&pane, "grok"), pid);
    assert_eq!(before, (rig.meta(), rig.events(), rig.launched()));
}

#[test]
fn a_name_alone_cannot_move_a_seat_from_another_session() {
    let rig = Rig::new("halfname");
    let pane = rig.seat("worker.1", "w1", "grok");
    let (ok, caller) = rig.tmux(&[
        "new-session",
        "-d",
        "-s",
        "other",
        "-P",
        "-F",
        "#{pane_id}",
        "/bin/sh",
    ]);
    assert!(ok, "{caller}");
    let caller = caller.trim();
    assert!(
        rig.tmux(&["set-option", "-p", "-t", caller, "@ae_agent", "peer"])
            .0
    );
    assert_eq!(rig.pane_fact(caller, "#{@ae_slot}"), "");
    assert_eq!(rig.pane_fact(caller, "#{@ae_agent}"), "peer");
    let pid = rig.tool_pid(&pane, "grok");
    assert!(pid.is_some());
    let before = (rig.meta(), rig.events(), rig.launched());
    let result = rig.run_top(
        caller,
        &[
            "reseat",
            &rig.session,
            "w1",
            "--using",
            "fake-opencode",
            "--stop-unknown",
        ],
    );
    assert_eq!(result.0, Some(1), "{result:?}");
    assert_eq!(
        result.2.trim_end(),
        "Error: this pane carries the agent name peer but no ae slot, so ae cannot tell who asks. Run it from a shell outside ae. Nothing was changed."
    );
    assert_eq!(rig.tool_pid(&pane, "grok"), pid);
    assert_eq!(before, (rig.meta(), rig.events(), rig.launched()));
}

#[test]
fn a_shell_without_either_stamp_and_a_fully_stamped_caller_can_both_move_a_seat() {
    for (tag, stamped) in [("nocaller", false), ("fullcaller", true)] {
        let rig = Rig::new(tag);
        let pane = rig.seat("worker.1", "w1", "grok");
        rig.kill_tools(&pane);
        let caller = if stamped {
            rig.main_pane.clone()
        } else {
            rig.new_pane("", "")
        };
        let result = rig.run_top(
            &caller,
            &["reseat", &rig.session, "w1", "--using", "fake-opencode"],
        );
        assert_eq!(result.0, Some(0), "{result:?}");
        assert_eq!(rig.meta_row("profile.worker.1"), "fake-opencode");
        assert!(rig.tool_pid(&pane, "opencode").is_some());
    }
}

/// Frozen acceptance: `ae reseat` of the dead `w1` (grok) to `fake-opencode`, and `race` runs once
/// at the first git question of the move's seat pack, before its publication. Returns the meta
/// right after the race, copied only if no launch attempt was stamped yet, and the move's result.
fn raced_reseat(tag: &str, race: &str) -> (Rig, String, (Option<i32>, String, String)) {
    let rig = Rig::new(tag);
    let pane = rig.seat("spawned.0", "w1", "grok");
    rig.kill_tools(&pane);
    raced_reseat_of(rig, race)
}

fn raced_reseat_of(rig: Rig, race: &str) -> (Rig, String, (Option<i32>, String, String)) {
    let (bin, witness) = (rig.scratch.join("race-bin"), rig.scratch.join("raced"));
    std::fs::create_dir(&bin).unwrap_or_else(|why| panic!("git shim directory: {why}"));
    let shim = bin.join("git");
    let body = format!(
        r#"#!/bin/sh
PATH=${{PATH#*:}}
ae='{}' at='@{}' dir='{}' seen='{}'
if mkdir "$seen" 2>/dev/null; then
    {{ {race}; }} >"$seen/log" 2>&1 && [ ! -e "$dir/{}" ] && cp "$dir/meta" "$seen/meta"
fi
exec git "$@"
"#,
        env!("CARGO_BIN_EXE_ae"),
        rig.session,
        rig.dir.display(),
        witness.display(),
        ae::store::LAUNCH_ATTEMPT
    );
    std::fs::write(&shim, body).unwrap_or_else(|why| panic!("git shim: {why}"));
    std::fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .unwrap_or_else(|why| panic!("executable git shim: {why}"));
    crate::warm::script(&shim);
    let path = format!("{}:{}", bin.display(), super::cli::shadowed_path());
    let result = frozen_reseat_with(&rig, path.as_ref(), &["--using", "fake-opencode"]);
    // Said from the record read under the move's own lock, so the race came after that read.
    let locked = "note: 'w1' records grok and 'fake-opencode' runs opencode:";
    assert!(result.2.contains(locked), "{result:?}");
    let read = |name: &str| std::fs::read_to_string(witness.join(name)).unwrap_or_default();
    let (after, log) = (read("meta"), read("log"));
    assert!(!after.is_empty(), "race: {log}: {result:?}");
    (rig, after, result)
}

fn a_taken_slot_is_refused(tag: &str, tool: &str) {
    let race = format!(
        r#""$ae" "$at" retire w1 && "$ae" _roster "$dir" add-seat heir --using fake-{tool} --binary {tool}"#
    );
    let (rig, heir, (code, out, err)) = raced_reseat(tag, &race);
    assert!(heir.contains("seat.spawned.0=heir\n"), "{heir}");
    refuses_truthfully(&rig, &heir, (code, out, err));
}

fn refuses_truthfully(rig: &Rig, heir: &str, (code, out, err): (Option<i32>, String, String)) {
    let said = format!("out={out} err={err}");
    let never = |claim: &str| assert!(!said.contains(claim), "{claim}: {said}");
    never("records profile 'fake-opencode'");
    never("still records profile 'fake-grok'");
    never("relaunch w1");
    assert_eq!(code, Some(1), "{said}");
    let told = |line: &str| {
        line.starts_with("Error: ") && (line.contains("'w1'") || line.contains("spawned.0"))
    };
    assert!(err.lines().any(told), "no refusal names it: {said}");
    assert_eq!(rig.meta(), heir, "the heir's record: {said}");
    assert!(!rig.dir.join(ae::store::LAUNCH_ATTEMPT).exists(), "{said}");
    assert_eq!(rig.launched().matches("cwd=").count(), 1, "{said}");
}

#[test]
fn a_move_whose_slot_another_seat_took_on_the_same_tool_claims_and_starts_nothing() {
    a_taken_slot_is_refused("takensame", "opencode");
}

#[test]
fn a_move_whose_slot_another_seat_took_on_another_tool_claims_and_starts_nothing() {
    a_taken_slot_is_refused("takenother", "codex");
}

#[test]
fn a_move_whose_slot_a_same_named_seat_took_claims_and_starts_nothing() {
    let rig = Rig::new("takenname");
    rig.kill_tools(&rig.seat("spawned.0", "w1", "grok"));
    let proven = format!("{}launch_id.spawned.0={FROZEN_RESEAT_LAUNCH}\n", rig.meta());
    assert!(std::fs::write(rig.dir.join("meta"), &proven).is_ok());
    let race = r#""$ae" "$at" retire w1 && "$ae" _roster "$dir" add-seat w1 --binary opencode \
        --using fake-opencode-b && echo launch_id.spawned.0=next-launch >>"$dir/meta""#;
    let (rig, heir, result) = raced_reseat_of(rig, race);
    assert!(heir.contains("seat.spawned.0=w1\n"), "{heir}");
    let claims = [&proven, &heir].map(|text| text.matches("launch_id.spawned.0=").count());
    assert_eq!(claims, [1, 1], "{proven}{heir}");
    assert!(!heir.contains(FROZEN_RESEAT_LAUNCH), "{heir}");
    refuses_truthfully(&rig, &heir, result);
}

#[test]
fn a_move_whose_slot_a_same_named_seat_took_links_no_launch_to_that_seat() {
    let rig = Rig::new("takenlink");
    rig.kill_tools(&rig.seat("spawned.0", "w1", "grok"));
    let proven = format!("{}launch_id.spawned.0={FROZEN_RESEAT_LAUNCH}\n", rig.meta());
    assert!(std::fs::write(rig.dir.join("meta"), proven).is_ok());
    let next = "launch_id.spawned.0=44444444-4444-4444-8444-444444444444";
    let race = format!(
        r#""$ae" "$at" retire w1 && "$ae" _roster "$dir" add-seat w1 --binary opencode \
        --using fake-opencode-b && echo {next} >>"$dir/meta""#
    );
    let (rig, heir, result) = raced_reseat_of(rig, &race);
    assert!(heir.contains("seat.spawned.0=w1\n"), "{heir}");
    assert!(heir.contains(next), "{heir}");
    let journal = rig.events();
    assert!(journal.contains(r#""action":"retire""#), "{journal}");
    // The task view follows this link, so it names the launch the move proved, or none.
    let bad = |row: &str| row.contains("seat_prior_launch") && !row.contains(FROZEN_RESEAT_LAUNCH);
    assert!(!journal.lines().any(bad), "{result:?}\n{journal}");
}

#[test]
fn a_move_still_lands_when_another_seat_joins_in_the_same_window() {
    let race = r#""$ae" _roster "$dir" add-seat helper --using fake-grok --binary grok"#;
    let (rig, joined, (code, out, err)) = raced_reseat("joined", race);
    assert!(joined.contains("seat.spawned.1=helper\n"), "{joined}");
    assert_eq!(code, Some(0), "out={out} err={err}");
    assert_eq!(rig.meta_row("seat.spawned.0"), "w1");
    assert_eq!(rig.meta_row("profile.spawned.0"), "fake-opencode");
    assert_eq!(rig.meta_row("seat.spawned.1"), "helper");
    let attempt = rig.dir.join(ae::store::LAUNCH_ATTEMPT);
    assert!(attempt.exists(), "a landed move stamps its launch");
    launch_receipt(&rig, 2);
}
