//! The recovery advice and the journal must agree with the tool in the private pane.

use super::{
    HarnessState, IDLE, OwnedChild, RefreshRig, TRUST, ToolKind, await_fact, classify, paint,
};
use crate::support::edit_once;
use crate::watchdog_step::Stepper;

const LINES: &str = include_str!("../../fixtures/harness-state/claude-resumed-lines-2.1.358.txt");
const READ: &str = include_str!("../../fixtures/harness-state/claude-resumed-read-2.1.358.txt");

fn past_grace(f: &RefreshRig) {
    // Look past session startup. A new seat launch below still writes its real conversation row.
    std::fs::write(f.rig.dir.join(ae::store::LAUNCH_ATTEMPT), "1").expect("old session");
}

fn watch(f: &RefreshRig, channel: &str) -> (OwnedChild, Stepper) {
    past_grace(f);
    let path = f.rig.dir.to_string_lossy();
    let run = ae::cli::WATCHDOG_RUN;
    let mut args = vec![run, path.as_ref(), "--step-channel", channel];
    args.extend(["--interval", "60"]);
    args.extend(["--idle-nudge-secs", "0", "--tg-supervise-secs", "0"]);
    let child = f.start_command(None, &args);
    let mut steps = Stepper::new(&f.rig.sock, channel);
    steps.ready();
    (child, steps)
}

fn die(f: &RefreshRig) {
    f.control("exit");
    assert!(f.rig.wait_until(&f.pane, crate::support::is_shell));
}

fn repair(f: &RefreshRig) {
    f.control(super::CLAUDE_DONE);
    // The original shell predates prepare_meta. A new shell inherits the session's private
    // HOME and AE_HOME for the pasted _run line, and restores cooked input after the fake.
    let shell = ["respawn-pane", "-k", "-t", &f.pane, "exec /bin/sh"];
    assert!(f.rig.tmux(&shell).0);
    assert!(f.rig.wait_until(&f.pane, crate::support::is_shell));
    f.success(&["_relaunch", &f.rig.dir.to_string_lossy(), "lead"]);
    await_fact("the tool is running again", || {
        f.rig
            .tool_pid(&f.pane, "claude")
            .filter(|pid| f.rig.scratch.join(format!("argv.{pid}")).is_file())
    });
    past_grace(f);
    assert_eq!(f.id(), super::CONVERSATION);
    assert_eq!(f.rig.meta_row("launch_id.main"), super::LAUNCH);
}

fn counts(f: &RefreshRig, alerts: usize, ends: usize) {
    let events = f.events();
    let lead = events
        .iter()
        .filter(|e| e.get_str("target") == Some("lead"));
    let actions: Vec<_> = lead.filter_map(|row| row.get_str("action")).collect();
    let count = |action: &str| actions.iter().filter(|&&a| a == action).count();
    let got = (count("alert"), count("dead-cleared"));
    assert_eq!(got, (alerts, ends), "{events:?}");
}

fn words(view: &str) -> String {
    view.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn views(f: &RefreshRig, dead: bool) {
    let list = f.success(&["list"]);
    assert_eq!(list.contains("attn:dead"), dead, "{list}");
    let (code, out, err) = f.run(None, &["next"]);
    assert_eq!(code, Some(i32::from(!dead)), "{out} {err}");
    assert_eq!(out.contains("attn:dead"), dead, "{out}");
    let brief = words(&f.status());
    assert_eq!(brief.contains("lead dead"), dead, "{brief}");
}

#[test]
fn a_relaunch_on_the_same_ids_retracts_the_alert_with_or_without_daemon_memory() {
    for restart in [true, false] {
        let f = RefreshRig::new(if restart { "dcrest" } else { "dckeep" }, "claude", "main");
        die(&f);
        let (mut child, mut steps) = watch(&f, "first");
        counts(&f, 1, 0);
        views(&f, true);
        if restart {
            drop(child);
            repair(&f);
            (child, steps) = watch(&f, "second");
        } else {
            repair(&f);
            steps.step();
        }
        counts(&f, 1, 1);
        views(&f, false);
        steps.step();
        counts(&f, 1, 1);
        die(&f);
        steps.step();
        counts(&f, 2, 1);
        views(&f, true);
        drop(child);
    }
}

#[test]
fn a_second_failure_before_any_live_observation_has_no_recovery_between_alerts() {
    let f = RefreshRig::new("dcagain", "claude", "main");
    die(&f);
    let (_child, mut steps) = watch(&f, "again");
    counts(&f, 1, 0);
    repair(&f);
    die(&f);
    steps.step();
    counts(&f, 2, 0);
    views(&f, true);
    repair(&f);
    steps.step();
    counts(&f, 2, 1);
    views(&f, false);
}

#[test]
fn an_alert_about_a_shell_changes_its_advice_when_the_pane_closes() {
    let f = RefreshRig::new("dcgone", "claude", "worker.1");
    f.rig.start(&f.rig.main_pane, "main", "opencode");
    f.stale();
    let session = &f.rig.session;
    assert!(f.status().contains(&format!("ae refresh {session} scout")));
    die(&f);
    let (_child, mut steps) = watch(&f, "gone");
    assert!(words(&f.status()).contains("scout dead"));
    f.rig.b7_beside(super::SESSION_ID);
    assert!(f.rig.tmux(&["kill-pane", "-t", &f.pane]).0);
    steps.step();
    let advice = format!(
        "pane closed; run ae stop {session} then ae {session} (ends every tool in {session})"
    );
    for view in [f.success(&["list"]), f.status(), f.success(&["next"])] {
        let words = words(&view);
        assert!(words.contains("scout") && words.contains(&advice), "{view}");
        for wrong in ["dropped to shell", "fresh conversation", "ae refresh"] {
            assert!(!words.contains(wrong), "{view}");
        }
    }
}

#[test]
fn both_measured_resumes_admit_the_refresh_the_views_name() {
    for (frame, witness, tag) in [
        (LINES, "+273 lines", "dclines"),
        (READ, "Read 1 file", "dcread"),
    ] {
        let f = RefreshRig::new(tag, "claude", "main");
        f.stale();
        paint(&f, frame, "resumed", witness);
        assert_eq!(f.way_back(), format!("ae refresh {} lead", f.rig.session));
        let mut child = f.start_refresh(None, &[]);
        f.wait_event(&mut child, |row| {
            row.get_str("action") == Some("seat-refresh")
                && row.get_str("phase") == Some("stopping")
        });
    }
}

#[test]
fn collapsed_rows_in_active_turns_drafts_and_command_output_prove_no_rest() {
    for frame in [LINES, READ] {
        let row = frame
            .lines()
            .rfind(|s| s.ends_with("(ctrl+o to expand)"))
            .expect("collapsed row");
        let spinner = format!("{row}\n✳ Thinking… (3s · esc to interrupt)");
        let running = edit_once(frame, row, &spinner);
        let offer = edit_once(frame, "to cycle)", "to cycle) · esc to interrupt");
        let wide = edit_once(frame, "to cycle)", "to cycle) ·  esc to interrupt");
        let below = edit_once(frame, "  ⏵⏵", "  esc to interrupt\n  ⏵⏵");
        let draft = edit_once(frame, "❯\u{a0}", &format!("❯ {row}"));
        let quoted = edit_once(frame, row, &format!("❯ {row}"));
        let printed = edit_once(frame, row, &format!("  ⎿  {row}"));
        for screen in [running, offer, wide, below, draft, quoted, printed] {
            let state = classify(&screen, ToolKind::Claude);
            assert_ne!(state, HarnessState::Idle, "{screen}");
        }
        assert_ne!(classify(frame, ToolKind::Codex), HarnessState::Idle);
        assert_eq!(classify(frame, ToolKind::Claude), HarnessState::Idle);
    }
}

#[test]
fn a_refused_refresh_has_a_step_the_person_can_take_first() {
    let f = RefreshRig::new("dchint", "claude", "main");
    f.stale();
    let command = format!("ae refresh {} lead", f.rig.session);
    let done = "✻ Crunched for 16s · done 4:01 PM";
    let busy = edit_once(IDLE, done, "✳ Thinking… (3s · esc to interrupt)");
    let draft = edit_once(IDLE, "❯\u{a0}", "❯ do this next");
    let shell = edit_once(IDLE, "· ← for agents", "· 1 shell · ← for agents");
    let unknown = edit_once(IDLE, done, "unmeasured result");
    for (frame, why, needle, first) in [
        (
            super::LIMIT,
            "limit",
            "⚠ Usage limit reached",
            "after its usage limit resets",
        ),
        (
            busy.as_str(),
            "busy",
            "esc to interrupt",
            "after its turn ends",
        ),
        (
            &draft,
            "draft",
            "do this next",
            "Check and clear the input box first",
        ),
        (
            &shell,
            "background",
            "1 shell",
            "end its background job first",
        ),
        (
            TRUST,
            "prompt",
            "Quick safety check:",
            "answer the question in its pane first",
        ),
        (
            &unknown,
            "unknown-frame",
            "unmeasured result",
            "look at its pane first and press nothing blind",
        ),
    ] {
        paint(&f, frame, why, needle);
        f.refuse(None, &[], why);
        let hint = f.way_back();
        assert!(hint.starts_with(first), "{why}: {hint}");
        if why != "prompt" {
            assert!(hint.ends_with(&command), "{hint}");
        }
    }
    paint(&f, IDLE, "lease", done);
    let work = f
        .rig
        .run(ae::cli::STATE, &["working", "--until", "20m", "writing"]);
    assert_eq!(work.0, Some(0), "{work:?}");
    f.refuse(None, &[], "working");
    let later = format!("after its declared work ends, {command}");
    assert_eq!(f.way_back(), later);
}

#[test]
fn a_new_daemon_must_not_announce_a_return_on_the_strength_of_bad_rows() {
    use ae::effort_journal::{DiscardSeat, line};
    for (tag, actor, slot, clears) in [
        ("dcactor", "human", "main", 0),
        ("dcref", "watchdog", "", 0),
        ("dcboth", "human", "", 0),
        ("dcslot", "watchdog", "worker.0", 0),
        ("dcvalid", "watchdog", "main", 1),
    ] {
        let f = RefreshRig::new(tag, "claude", "main");
        let seat = DiscardSeat {
            session: &f.rig.session,
            session_id: super::SESSION_ID,
            slot: "main",
            agent: "lead",
        };
        let now = ae::time::Timestamp::now();
        let notice = line(now, &seat, "alert", "", crate::deadtool::DEAD);
        let alert = notice.replace("watchdog", actor);
        let key = format!("{slot}:{}:{} - {}", super::LAUNCH, f.initial_pid, f.id());
        let reference = if slot.is_empty() { "broken" } else { &key };
        let start = line(now, &seat, "conversation-new", reference, "start");
        let journal = ae::store::open(&f.rig.dir);
        journal
            .append_event(&format!("{alert}\n{start}\n"))
            .expect("two rows");
        let (_child, mut steps) = watch(&f, "cold");
        counts(&f, 1, clears);
        steps.step();
        counts(&f, 1, clears);
    }
}
