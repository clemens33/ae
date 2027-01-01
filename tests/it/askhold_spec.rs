//! A2. A skipped turn spends no attempt. Each negative has a delivery control.
use super::asknotice_spec::{SESSION, record, seat};
use super::unreach::{append, line};
use super::{
    CLAUDE_IDLE, CONSENT_MAX, Rig, UUID, consent_notice_count, consent_notice_recipients,
    consent_recipient, hand_frame, heldprompt_step as step, text, write,
};
use ae::time::Timestamp;

const BUSY: &str = include_str!("../fixtures/harness-state/claude-busy-167x40.txt");
const MS: i64 = 5000;

fn mark(rig: &Rig, phase: &str, age: i64) {
    let (phase, class) = match phase {
        "asks" => ("asks", "question"),
        "bypass" => ("asks", "bypass"),
        _ => (phase, ""),
    };
    record(rig, 2, phase, class, age, SESSION);
}

fn due(rig: &Rig, what: &str) {
    let now = Timestamp::now().epoch();
    let (state, reason) = match what {
        "quiet-wake" => ("working", "building"),
        "done-challenge" => ("done", "ready for review"),
        _ => ("blocked", "need a decision"),
    };
    let mut row = line(now - 300, "lead", "state", reason, state);
    if what == "quiet-wake" {
        let until = Timestamp::from_epoch(now - 10);
        row = row.replace('{', &format!(r#"{{"quiet_until":"{until}","#));
    }
    append(rig, &row);
}

fn start(rig: &mut Rig) {
    rig.replace_meta("idle_nudge_secs", "1");
    rig.replace_meta("done_confirmations", "2");
    let cmd = rig.watchdog("1").arg("--interval").arg("60");
    rig.spawn_stepped(cmd);
}

fn silent(rig: &Rig) {
    for action in [
        "nudge",
        "done-challenge",
        "wait-challenge",
        "quiet-expired",
        "quiet-wake",
        "delivery-abandoned",
        "alert",
    ] {
        assert_eq!(
            rig.count(action),
            0,
            "{}",
            text(rig.dir.join("events.jsonl"))
        );
    }
    assert!(rig.wire().is_empty());
}

#[test]
fn askhold165_h1_a_due_idle_nudge_waits_one_look_for_a_question() {
    let mut rig = seat("ah-nudge");
    rig.repaint(CLAUDE_IDLE);
    start(&mut rig);
    let at = Timestamp::now().epoch();
    mark(&rig, "asks", MS);
    super::wait_for("the idle cadence", || Timestamp::now().epoch() > at);
    step(&rig);
    silent(&rig);
    step(&rig);
    assert_eq!(rig.count("nudge"), 1);
    assert!(!rig.wire().is_empty());
}

#[test]
fn askhold165_h1_h7_an_unknown_frame_protects_the_box_without_spending_the_budget() {
    for action in ["wait-challenge", "quiet-wake"] {
        let mut rig = seat(&format!("ah-{action}"));
        rig.repaint("an unreadable composer");
        due(&rig, action);
        mark(&rig, "asks", MS);
        start(&mut rig);
        rig.wait_five_cycles();
        silent(&rig);
        record(&rig, 3, "ended", "", MS, SESSION);
        rig.repaint(CLAUDE_IDLE);
        rig.until("the unspent turn", || rig.count(action) > 0);
        assert_eq!(rig.count(action), 1);
        assert!(!rig.wire().is_empty());
    }
}

#[test]
fn askhold165_h3_to_h6_h10_h12_only_a_live_hold_stops_a_due_challenge() {
    for (tag, phase, screen, age, held) in [
        ("ah-run", "running", "unclear", MS, true),
        ("ah-tail", "ended", BUSY, MS, true),
        ("ah-old", "running", BUSY, 601_000, false),
        ("ah-idle", "asks", CLAUDE_IDLE, MS, true),
        ("ah-bypass", "bypass", CLAUDE_IDLE, MS, true),
        ("ah-off", "asks", CLAUDE_IDLE, MS, false),
        ("ah-hour", "ended", BUSY, 3_601_000, false),
    ] {
        let mut rig = seat(tag);
        rig.repaint(screen);
        mark(&rig, phase, age);
        if tag == "ah-off" {
            let cfg = rig.root.join("config");
            write(
                &cfg,
                text(&cfg).replace("hookstate = on", "hookstate = off"),
            );
        }
        due(&rig, "done-challenge");
        start(&mut rig);
        if held {
            silent(&rig);
            if screen != CLAUDE_IDLE {
                rig.repaint(CLAUDE_IDLE);
                record(&rig, 3, "ended", "", MS, SESSION);
            }
            step(&rig);
        }
        assert_eq!(rig.count("done-challenge"), 1, "{tag}: {:?}", rig.events());
        if screen == CLAUDE_IDLE {
            assert!(!rig.wire().is_empty());
        }
    }
}

#[test]
fn askhold165_h2_h3_one_held_copy_while_asking_but_news_while_running() {
    for phase in ["asks", "running"] {
        let mut rig = seat(&format!("ah-{phase}"));
        let (lead, orch, _) = consent_notice_recipients(&rig);
        rig.replace_meta("launch_id.main", UUID);
        rig.replace_meta("harness_session.main", SESSION);

        rig.repaint(CONSENT_MAX);
        hand_frame(&lead, if phase == "asks" { "unclear" } else { BUSY });
        super::wait_for("recipient screen", || lead.join("repainted").is_file());
        let original = text(rig.root.join("ready"));
        write(rig.root.join("ready"), text(lead.join("ready")));
        mark(&rig, phase, MS);
        write(rig.root.join("ready"), &original);
        rig.start_stepped();
        rig.wait_five_cycles();
        assert_eq!(consent_notice_count(&orch), 1);
        let asking = phase == "asks";
        let expected = usize::from(!asking);
        assert_eq!(consent_notice_count(&lead), expected);
        if asking {
            write(rig.root.join("ready"), text(lead.join("ready")));
            std::fs::remove_file(lead.join("repainted")).expect("reset screen acknowledgement");
            hand_frame(&lead, CLAUDE_IDLE);
            super::wait_for("question gone", || lead.join("repainted").is_file());
            record(&rig, 3, "ended", "", MS, SESSION);
            write(rig.root.join("ready"), &original);
            rig.wait_five_cycles();
        }
        assert_eq!(consent_notice_count(&lead), expected, "{phase}");
        let rows = rig.events();
        let copies: Vec<_> = rows
            .iter()
            .filter(|e| {
                e.target.as_deref() == Some("lead") && e.action.starts_with("account-consent-")
            })
            .collect();
        assert_eq!(copies.len(), 1, "{rows:?}");
        if asking {
            assert_eq!(copies[0].action, "account-consent-undelivered");
            assert!(
                copies[0]
                    .summary
                    .as_deref()
                    .is_some_and(|s| s.contains("held: the seat waits at a question"))
            );
        } else {
            assert_eq!(copies[0].action, "account-consent-told");
        }
        for action in ["notice-waits", "notice-paid", "delivery-abandoned"] {
            assert_eq!(rig.count(action), 0, "{rows:?}");
        }
        assert_eq!(rig.count("account-consent-notice"), 1);
    }
}

#[test]
fn askhold165_h2_a_dead_teammate_is_told_once_after_the_question() {
    let mut rig = seat("ah-dead");
    let (_, pane) = consent_recipient(&rig, "peer", "spawned.0", "s");
    append(
        &rig,
        r#"{"ts":"2026-10-11T00:00:01Z","actor":"lead","actor_slot":"main","actor_session":"s","action":"spawn","target":"peer","target_slot":"spawned.0","target_session":"s"}
"#,
    );
    for (key, value) in [
        ("seat.spawned.0", "peer"),
        ("agent_bin.spawned.0", "claude"),
        ("profile.spawned.0", "fake"),
        ("launch_id.spawned.0", "other"),
    ] {
        rig.replace_meta(key, value);
    }
    rig.repaint("unclear");
    mark(&rig, "asks", MS);

    rig.start_stepped();
    rig.tmux(&["respawn-pane", "-k", "-t", &pane, "exec /bin/sh"]);
    rig.wait_five_cycles();
    assert!(text(rig.root.join("notifications")).contains("DEAD"));
    assert_eq!(rig.count("dead-notice"), 0);
    assert_eq!(rig.count("delivery-abandoned"), 0);
    assert!(rig.wire().is_empty());
    rig.repaint(CLAUDE_IDLE);
    record(&rig, 3, "ended", "", MS, SESSION);
    rig.until("the dead notice", || rig.count("dead-notice") > 0);
    assert_eq!(rig.count("dead-notice"), 1);
}

#[test]
fn askhold165_an_asking_lead_still_gets_the_unreachable_line_for_the_owner() {
    let mut rig = seat("ah-owner");
    rig.repaint("unclear");
    mark(&rig, "asks", MS);
    rig.start_stepped();
    let alert = "nudge unreachable/occupied — 3 undelivered attempts (idle 5m)";
    append(
        &rig,
        &line(Timestamp::now().epoch(), "watchdog", "alert", alert, ""),
    );
    rig.wait_five_cycles();
    assert_eq!(rig.count("human-prompt"), 1);
    let journal = text(rig.dir.join("events.jsonl"));
    assert_eq!(
        journal.matches("is unreachable since").count(),
        1,
        "{journal}"
    );
    assert!(rig.wire().is_empty());
}

#[test]
fn askhold165_h9_a_question_in_the_box_is_no_draft_alert() {
    let mut rig = seat("ah-box");
    rig.repaint(&CLAUDE_IDLE.replace("❯\u{a0}", "❯\u{a0}choice"));
    mark(&rig, "asks", MS);
    let cmd = rig.watchdog("0").arg("--interval").arg("60");
    rig.spawn_stepped(cmd);
    step(&rig);
    append(
        &rig,
        &line(
            Timestamp::now().epoch() - 120,
            "helper",
            "delivery-abandoned",
            "refused: target stayed busy (composer occupied); build the release",
            "D1",
        ),
    );
    let alerts = || {
        text(rig.dir.join("events.jsonl"))
            .matches("text since")
            .count()
    };
    rig.wait_five_cycles();
    assert_eq!(alerts(), 0);
    // The draft makes the screen unknown. End the question without clearing the draft.
    record(&rig, 3, "ended", "", MS, SESSION);
    rig.wait_five_cycles();
    assert_eq!(rig.count("box-occupied"), 1);
    assert_eq!(alerts(), 1);
}

#[test]
fn askhold165_h11_a_hung_api_still_gets_its_retry_after_ten_minutes() {
    let mut rig = seat("ah-api");
    rig.repaint(include_str!(
        "../fixtures/claude-composer/claude-resend-try-again-2.1.330.esc"
    ));
    mark(&rig, "running", 601_000);
    let cmd = rig.watchdog("0").arg("--awake-step-secs").arg("60");
    rig.spawn_stepped(cmd);
    rig.wait_five_cycles();
    assert_eq!(rig.count("api-attempt"), 1);
    assert_eq!(rig.count("api-retry"), 1);
    assert!(!rig.wire().is_empty());
}
