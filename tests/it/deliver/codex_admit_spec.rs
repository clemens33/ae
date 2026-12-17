//! Busy Codex 0.178.0 admission through the real delivery path. The fake
//! Codex supplies the captured frames and records every input byte.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "private fixture failures need their causal context"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::time::{Duration, Instant};

use crate::seat_relaunch::Rig as LaunchRig;
use ae::events::{Event, OriginMember};

use super::{
    ACTIVE, BUSY, CARRY_WAIT, PLACEHOLDER, Rig, THREAD, TestClock, Web, Writer, add_receipt,
    append, assert_no_input, await_evidence, await_queued, configure_seat, confirmed, event_row,
    fs, idle_frame, json, openings, read_paste, request_id, rollout_path, title_for, tui,
    web_with_frame,
};

const ASK: &str = "Check the Codex footer.";
const RELEASE: &str = "0.178.0";
const RULE: &str = "\n\x1b[38;2;128;128;128m─";
const COMPOSER: &str = "\x1b[1m\x1b[39m›\x1b[0m ";
const SAMPLED_DRAFT: &str = "⟦ae:msg from human:chat⟧";

macro_rules! capture {
    ($name:literal) => {
        include_str!(concat!("../../fixtures/codex-composer/", $name))
    };
}

const NORMAL: &str = capture!("codex-working-0.178.0-80x30.esc");
const NORMAL_STAGED: &str = capture!("codex-working-draft-framed-0.178.0-80x30.esc");
const NORMAL_ROLLOUT: &str = capture!("codex-steer-rollout-0.178.0.jsonl");
const PERSISTENT: &str = capture!("codex-working-persistent-fast-0.178.0-199x39.esc");
const PERSISTENT_STAGED: &str =
    capture!("codex-working-draft-framed-persistent-fast-0.178.0-199x39.esc");
const PERSISTENT_ROLLOUT: &str = capture!("codex-steer-persistent-rollout-0.178.0.jsonl");
const SLEEPING: &str = capture!("codex-sleeping-persistent-0.178.0-199x39.esc");
const SLEEPING_STAGED: &str = capture!("codex-sleeping-draft-framed-persistent-0.178.0-199x39.esc");
const PERSISTENT_IDLE: &str = capture!("codex-idle-draft-framed-persistent-0.178.0-199x39.esc");
const WARNING: &str = "⚠ \x1b[38;2;196;167;103m1 warning\x1b[39m · \x1b[1mf2\x1b[0m to view";

/// Retain the measured surroundings. The fake draws exactly what reaches
/// its bracketed paste wire in place of the earlier probe's draft.
fn staged_template(frame: &str) -> String {
    let (above, content) = frame
        .split_once(COMPOSER)
        .expect("SETUP: styled prompt in the captured ruled box");
    assert!(
        content.starts_with(SAMPLED_DRAFT),
        "SETUP: the measured draft"
    );
    let lower = content
        .find(RULE)
        .expect("SETUP: lower rule after the measured draft");
    format!("{above}{COMPOSER}{PLACEHOLDER}{}", &content[lower..])
}

fn bind_rollout(rig: &Rig, fixture: &str, cut: usize) {
    let prefix = &fixture[..cut];
    let row = json::parse(prefix.lines().next().expect("SETUP: rollout header"))
        .expect("SETUP: parse measured header");
    let meta = row.get("payload").expect("SETUP: header payload");
    let observed = meta.get_str("id").expect("SETUP: measured thread id");
    assert_eq!(meta.get_str("session_id"), Some(observed));
    let bound = prefix.replacen(observed, THREAD, 2);
    assert_eq!(bound.len(), cut, "SETUP: preserve the measured byte cursor");
    assert!(bound.ends_with('\n'), "SETUP: a complete rollout record");
    let first = json::parse(bound.lines().next().expect("SETUP: bound header"))
        .expect("SETUP: parse the bound header");
    let ids = first.get("payload").expect("SETUP: bound payload");
    for key in ["id", "session_id"] {
        assert_eq!(ids.get_str(key), Some(THREAD), "SETUP: bind {key}");
    }
    fs::write(rollout_path(rig, THREAD), bound).expect("SETUP: bound rollout");
}

fn steer_and_verify(
    tag: &str,
    before: &str,
    staged: &str,
    rollout: &str,
    cut: usize,
    footer: &str,
) {
    // The existing fixture keeps a wide private pane so the fake can render
    // the real framed ask without simulating Codex's word wrapping.
    let rig = web_with_frame(tui(tag, before), Some(RELEASE), &title_for(THREAD));
    bind_rollout(&rig, rollout, cut);
    rig.arm_frame("onpaste", &staged_template(staged));
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), ASK);
    web.submit(&draft).expect(202, "state", "queued");
    let payload = read_paste(&rig, true);
    let id = request_id(&payload, ASK);
    assert_eq!(rig.transitions(), "onpaste\napp-key\n");
    let (captured, screen) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
    assert!(
        captured && screen.contains(footer),
        "SETUP: measured staged footer: {screen}"
    );
    web.submit(&draft).expect(202, "state", "sending");
    assert!(
        openings(&rig).is_empty(),
        "a paste and Enter are no receipt"
    );
    add_receipt(&rig, rollout, &payload);
    let sent = web.wait_outcome(&draft);
    assert_eq!(confirmed(&sent, &rig), id);
    verified_ask(&rig, &id, ASK, OriginMember::Web);
    assert_eq!(web.submit(&draft).value, sent.value);
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(read_paste(&rig, true), payload);
}

fn verified_ask(rig: &Rig, id: &str, body: &str, origin: OriginMember) {
    let rows: Vec<_> = rig
        .events()
        .lines()
        .map(|line| Event::parse_line_with_origin(line).expect("a whole fixture event"))
        .filter(|(event, _)| event.actor == "console:local" && event.action == "ask")
        .collect();
    let [(event, observed)] = rows.as_slice() else {
        panic!("one verified opening for {id}, saw {rows:?}");
    };
    assert_eq!(*observed, origin);
    assert_eq!(event.reference.as_deref(), Some(id));
    assert_eq!(event.summary.as_deref(), Some(body));
    assert!(event.unverifiable.is_none(), "{event:?}");
}

#[test]
fn the_measured_0178_normal_footer_steers_and_requires_its_receipt() {
    steer_and_verify(
        "ca-normal",
        NORMAL,
        NORMAL_STAGED,
        NORMAL_ROLLOUT,
        12129,
        "tab to queue message",
    );
}

#[test]
fn the_measured_0178_persistent_footer_keeps_the_draft_and_sends_one_enter() {
    steer_and_verify(
        "ca-persistent",
        PERSISTENT,
        PERSISTENT_STAGED,
        PERSISTENT_ROLLOUT,
        13719,
        "∞ Persistent (4s)",
    );
}

#[test]
fn the_measured_0178_sleeping_footer_keeps_the_draft_and_sends_one_enter() {
    // Sleeping leaves the turn open. The receipt is appended with the same
    // user provenance and held turn id as the matching Persistent fixture.
    steer_and_verify(
        "ca-sleeping",
        SLEEPING,
        SLEEPING_STAGED,
        PERSISTENT_ROLLOUT,
        13719,
        "∞ Sleeping",
    );
}

fn holds_until_idle(tag: &str, frame: &str, release: &str) {
    let rig = web_with_frame(tui(tag, frame), Some(release), &title_for(THREAD));
    if release == RELEASE {
        bind_rollout(&rig, PERSISTENT_ROLLOUT, 13719);
    }
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let draft = web.draft(&web.route(&rig), ASK);
    web.submit(&draft).expect(202, "state", "queued");
    await_queued(&web, &draft, "queued (0 ahead, waiting: busy)");
    assert!(openings(&rig).is_empty());
    assert_no_input(&rig);
    fs::write(rig.scratch.join("control"), idle_frame(false)).expect("SETUP: idle control");
    rig.frame_barrier();
    clock.advance(10);
    let id = confirmed(&web.wait_outcome(&draft), &rig);
    assert_eq!(openings(&rig), std::slice::from_ref(&id));
    assert_eq!(request_id(&read_paste(&rig, true), ASK), id);
    assert_eq!(rig.enter_count(), 1);
}

const GOAL: &str = capture!("codex-working-goal-0.177.4-199x39.esc");
const PLAN: &str = capture!("codex-working-plan-0.177.4-199x39.esc");

#[test]
fn the_measured_goal_label_holds_before_paste() {
    holds_until_idle("ca-goal", GOAL, "0.177.4");
}

#[test]
fn the_measured_plan_label_holds_before_paste() {
    holds_until_idle("ca-plan", PLAN, "0.177.4");
}

#[test]
fn an_unknown_label_after_a_measured_warning_holds_before_paste() {
    hold_with_warning("ca-after-warning", &format!("{WARNING} · Plan mode"));
}

fn hold_with_warning(tag: &str, warning: &str) {
    assert_eq!(PERSISTENT.matches(WARNING).count(), 1);
    let frame = PERSISTENT.replacen(WARNING, warning, 1);
    holds_until_idle(tag, &frame, RELEASE);
}

#[test]
fn an_unmeasured_compact_warning_holds_before_paste() {
    hold_with_warning("ca-compact-warning", "⚠ 1 · f2");
}

#[test]
fn an_unmeasured_bare_warning_holds_before_paste() {
    hold_with_warning("ca-bare-warning", "⚠ 1");
}

#[test]
fn a_persistent_status_must_belong_to_the_proven_release_and_footer() {
    const CELL: &str = "\x1b[38;5;5m∞ Persistent (3s)\x1b[39m · ";
    const FOOT_PATH: &str = "\x1b[38;2;171;223;167m/private/tmp/probe/";
    assert_eq!(PERSISTENT.matches(CELL).count(), 1);
    let absent = PERSISTENT.replacen(CELL, "", 1);
    assert_eq!(absent.matches(FOOT_PATH).count(), 1);
    let path_only = absent.replacen(
        FOOT_PATH,
        "\x1b[38;2;171;223;167m/∞ Persistent (3s)/probe/",
        1,
    );
    holds_until_idle("ca-absent-cell", &absent, RELEASE);
    holds_until_idle("ca-path-only", &path_only, RELEASE);
    holds_until_idle("ca-legacy-cell", PERSISTENT, "0.177.4");
}

#[test]
fn an_unproved_staged_persistent_footer_never_gets_enter() {
    for (tag, old, new) in [
        ("ca-bare", "∞ Persistent (4s)", "∞ Persistent"),
        ("ca-elapsed", "∞ Persistent (4s)", "∞ Persistent (no time)"),
        ("ca-extra", "∞ Persistent (4s)", "∞ Persistent (4s) extra"),
        (
            "ca-conflict",
            "∞ Persistent (4s)",
            "tab to queue message · ∞ Persistent (4s)",
        ),
        ("ca-wrong-mode", "persistent fast", "medium fast"),
    ] {
        let rig = web_with_frame(tui(tag, PERSISTENT), Some(RELEASE), &title_for(THREAD));
        bind_rollout(&rig, PERSISTENT_ROLLOUT, 13719);
        assert_eq!(PERSISTENT_STAGED.matches(old).count(), 1);
        let conflict = PERSISTENT_STAGED.replacen(old, new, 1);
        rig.arm_frame("onpaste", &staged_template(&conflict));
        assert_steer_pauses_after_paste(&rig);
    }
}

fn turn_ends_during_paste(tag: &str, idle: &str) -> Rig {
    let rig = web_with_frame(tui(tag, PERSISTENT), Some(RELEASE), &title_for(THREAD));
    bind_rollout(&rig, PERSISTENT_ROLLOUT, 13719);
    rig.arm_frame("onpaste", &staged_template(idle));
    fs::write(
        rig.scratch.join("control.onpaste-rollout"),
        rollout_path(&rig, THREAD).as_os_str().as_encoded_bytes(),
    )
    .expect("SETUP: finish the held rollout when the paste reaches the fake");
    fs::write(
        rig.scratch.join("control.onpaste-row"),
        event_row(PERSISTENT_ROLLOUT, "task_complete"),
    )
    .expect("SETUP: write the completion before drawing the idle frame");
    rig
}

#[test]
fn a_completed_persistent_turn_accepts_the_measured_idle_footer_and_a_new_turn_receipt() {
    let rig = turn_ends_during_paste("ca-persistent-idle", PERSISTENT_IDLE);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), ASK);
    web.submit(&draft).expect(202, "state", "queued");
    let payload = read_paste(&rig, true);
    let id = request_id(&payload, ASK);
    web.submit(&draft).expect(202, "state", "sending");
    assert!(openings(&rig).is_empty());

    // The usual idle Enter starts another turn. Use the already measured
    // 0.177.4 new-turn pair, whose rollout format is unchanged in 0.178.0.
    let new_turn = super::FINISHED
        .lines()
        .find(|row| {
            row.contains(r#""type":"task_started""#)
                && row.contains("01a27636-cbf8-7122-b7a4-a7faa287ab6e")
        })
        .expect("SETUP: the measured new-turn boundary");
    append(&rollout_path(&rig, THREAD), new_turn);
    add_receipt(&rig, super::FINISHED, &payload);
    assert_eq!(confirmed(&web.wait_outcome(&draft), &rig), id);
    verified_ask(&rig, &id, ASK, OriginMember::Web);
    assert_eq!(read_paste(&rig, true), payload);
}

#[test]
fn a_timed_cell_over_a_completed_turn_never_gets_enter() {
    const BARE: &str = "∞ Persistent";
    assert_eq!(PERSISTENT_IDLE.matches(BARE).count(), 1);
    let idle = PERSISTENT_IDLE.replacen(BARE, "∞ Persistent (4s)", 1);
    let rig = turn_ends_during_paste("ca-conflicting-idle", &idle);
    assert_steer_pauses_after_paste(&rig);
}

fn assert_steer_pauses_after_paste(rig: &Rig) {
    let web = Web::live(rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(rig), ASK);
    web.submit(&draft).expect(202, "state", "queued");
    let payload = read_paste(rig, false);
    let id = request_id(&payload, ASK);
    super::assert_paused(&web, &draft, &id);
    super::reject_retry(&web, &draft);
    assert!(openings(rig).is_empty());
    assert_eq!(rig.enter_count(), 0);
    assert_eq!(read_paste(rig, false), payload);
}

const CHAT_ASK: &str = "Check why the Codex start is held.";
const NOTICE_PREFIX: &str = "codex busy steer is off: ";
const REFUSED_VERSION: &str = "codex 0.179.0 is not measured (measured: 0.177.4, 0.178.0)";
const CURRENT_MISSING: &str = "ae has no valid record of this start";
const UNKNOWN: &str = "the codex version is unknown (timeout)";
const WAIT_WORDS: &str = "messages wait until the turn ends";
const REFRESH: &str = "The next chat read saw this control ask";

#[derive(Clone, Copy)]
enum OffRecord {
    Current,
    OldProcess,
    OldLaunch,
}

fn chat_seat(tag: &str, role: bool) -> Writer {
    let mut rig = tui(tag, BUSY);
    if role {
        let name = ae::orchestrator::ORCHESTRATOR_SESSION;
        let (renamed, output) = rig.tmux(&["rename-session", "-t", &rig.session, name]);
        assert!(renamed, "SETUP: rename the private role session: {output}");
        let dir = rig.dir.with_file_name(name);
        fs::rename(&rig.dir, &dir).expect("SETUP: move the private role record");
        rig.dir = dir;
        name.clone_into(&mut rig.session);
    }
    let writer = Writer::with_tool(rig);
    if role {
        super::super::configure_role(&writer.tool);
        writer.tmux(&[
            "set-environment",
            "-t",
            &writer.home,
            ae::tmux::OWNERSHIP_VARIABLE,
            &writer.home,
        ]);
        ae::watchdog_glue::touch_beat(&writer.tool.dir).expect("SETUP: live role beat");
    }
    let rig = &writer.tool;
    // The existing fixture stamps the actual pane PID and its ps identity.
    configure_seat(rig, Some("0.177.4"), &title_for(THREAD));
    let path = rig.dir.join("meta");
    let stored = fs::read_to_string(&path)
        .expect("SETUP: private seat record")
        .replace(
            "seat.worker.0=side-old\nlaunch_id.worker.0=worker-launch\n",
            "",
        );
    let stored = format!("{stored}launched_model.main=-\nlaunched_effort.main=-\n");
    let clean = if role {
        stored.replacen("layout=lead-pair\n", "", 1)
    } else {
        stored
    };
    fs::write(path, clean).expect("SETUP: persist the role fixture");
    writer
}

fn read_chat_meta(writer: &Writer) -> String {
    fs::read_to_string(writer.tool.dir.join("meta")).expect("SETUP: read the live seat proof")
}

fn replace_chat_meta(writer: &Writer, contents: &str) {
    let next = writer.tool.dir.join("meta.fixture-next");
    fs::write(&next, contents).expect("SETUP: stage a whole seat record");
    fs::rename(next, writer.tool.dir.join("meta")).expect("SETUP: publish the whole seat record");
}

fn start_row(meta: &str) -> &str {
    meta.lines()
        .find(|row| row.starts_with("steer_start.main="))
        .expect("SETUP: identify the live process")
}

fn write_refusal(writer: &Writer, current: &str, proof: OffRecord, version: &str) {
    let pinned = start_row(current);
    let (_, start) = pinned.split_once(' ').expect("SETUP: release and start");
    let recorded = match proof {
        OffRecord::Current => start.to_owned(),
        OffRecord::OldProcess => {
            // A new process can reuse the token and PID.
            let (pid, _) = start.rsplit_once(':').expect("SETUP: process identity");
            format!("{pid}:ThuDec110000002025")
        }
        OffRecord::OldLaunch => start.replacen(":tok-rig:", ":tok-older:", 1),
    };
    assert_eq!(recorded == start, matches!(proof, OffRecord::Current));
    let next = current.replace(
        &format!("{pinned}\n"),
        &format!(
            "version.main={version}\nsteer_off.main=version\nsteer_off_start.main={recorded}\n",
        ),
    );
    replace_chat_meta(writer, &next);
}

fn off_seat(tag: &str, role: bool, proof: OffRecord, version: &str) -> Writer {
    let writer = chat_seat(tag, role);
    write_refusal(&writer, &read_chat_meta(&writer), proof, version);
    writer
}

fn notices(screen: &str) -> impl Iterator<Item = &str> {
    screen.lines().filter(|row| row.contains(NOTICE_PREFIX))
}

fn expect_notice(writer: &Writer, pane: &str, reason: &str) -> String {
    let expected = format!("{NOTICE_PREFIX}{reason}; {WAIT_WORDS}");
    writer.wait(pane, &expected, |screen| {
        notices(screen).any(|line| line.contains(&expected))
    })
}

fn observe_another_pass(writer: &Writer, pane: &str) -> String {
    append_control(writer, 1, REFRESH);
    writer.wait(pane, "SETUP: chat drew the new control row", |screen| {
        screen.contains(REFRESH)
    });
    chat_history(writer, pane)
}

fn append_control(writer: &Writer, seq: u32, message: &str) {
    append(
        &writer.tool.dir.join("events.jsonl"),
        &format!(
            r#"{{"ts":"2026-12-16T00:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"ae-20261216T000000Z-aabb{seq:04x}","summary":"{message}"}}"#,
        ),
    );
}

fn chat_history(writer: &Writer, pane: &str) -> String {
    writer.tmux(&["capture-pane", "-p", "-S", "-", "-t", pane])
}

#[test]
fn terminal_chat_names_the_refused_release_once_and_sends_the_ask_at_idle() {
    let writer = off_seat("ca-chat-refused", true, OffRecord::Current, "0.179.0");
    let pane = writer.console(true);
    expect_notice(&writer, &pane, REFUSED_VERSION);

    writer.raw(&pane, &format!("@lead {CHAT_ASK}"));
    writer.key(&pane, "Enter");
    writer.wait(
        &pane,
        "owner ask stays queued while Codex is busy",
        |screen| screen.contains("queued (0 ahead, waiting: busy)"),
    );
    let rig = &writer.tool;
    assert!(writer.asks().is_empty());
    assert_no_input(rig);
    assert!(!rig.events().contains(r#""action":"steer-input""#));

    append(
        &rollout_path(rig, THREAD),
        event_row(ACTIVE, "task_complete"),
    );
    fs::write(rig.scratch.join("control"), idle_frame(false)).expect("SETUP: draw the idle frame");
    rig.frame_barrier();
    let payload = read_paste(rig, true);
    let id = request_id(&payload, CHAT_ASK);
    await_evidence(CARRY_WAIT, || (!writer.asks().is_empty()).then_some(()))
        .expect("the waiting owner ask opened at idle");
    verified_ask(rig, &id, CHAT_ASK, OriginMember::Absent);

    let history = observe_another_pass(&writer, &pane);
    assert_eq!(notices(&history).count(), 1, "{history}");
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(read_paste(rig, true), payload);
}

fn check_stale_refusal(tag: &str, proof: OffRecord) {
    let writer = chat_seat(tag, true);
    let current = read_chat_meta(&writer);
    write_refusal(&writer, &current, proof, "0.179.0");
    let pane = writer.console(true);
    let expected = format!("{NOTICE_PREFIX}{CURRENT_MISSING}; {WAIT_WORDS}");
    await_evidence(CARRY_WAIT, || {
        let screen = writer.screen(&pane);
        notices(&screen)
            .any(|line| line.contains(&expected))
            .then_some(())
    })
    .expect("chat explained a sustained missing start proof");
    let history = chat_history(&writer, &pane);
    assert_eq!(notices(&history).count(), 1, "{history}");
    assert!(
        !history.contains("0.179.0"),
        "the old release leaked: {history}"
    );
    write_refusal(&writer, &current, OffRecord::Current, "0.179.0");
    expect_notice(&writer, &pane, REFUSED_VERSION);
    let history = observe_another_pass(&writer, &pane);
    let specific = format!("{NOTICE_PREFIX}{REFUSED_VERSION}; {WAIT_WORDS}");
    let rows: Vec<_> = notices(&history).collect();
    assert!(
        matches!(&rows[..], [first, second] if first.contains(&expected) && second.contains(&specific)),
        "{history}"
    );
}

#[test]
fn terminal_chat_does_not_name_a_refusal_from_an_older_process_start() {
    check_stale_refusal("ca-chat-stale-process", OffRecord::OldProcess);
}

#[test]
fn terminal_chat_does_not_name_a_refusal_from_an_older_launch() {
    check_stale_refusal("ca-chat-stale-launch", OffRecord::OldLaunch);
}

#[test]
fn terminal_chat_explains_an_unmeasured_version_without_guessing_a_release() {
    let writer = off_seat(
        "ca-chat-unknown",
        true,
        OffRecord::Current,
        "unknown timeout",
    );
    let pane = writer.console(true);
    expect_notice(&writer, &pane, UNKNOWN);
}

#[test]
fn a_normal_start_that_records_its_proof_promptly_never_shows_a_notice() {
    const INITIAL: &str = "The first chat read happened before the start proof";
    const AFTER_GRACE: &str = "The chat read again after the missing proof cleared";
    let writer = chat_seat("ca-chat-start", true);
    let ready = read_chat_meta(&writer);
    replace_chat_meta(
        &writer,
        &ready.replace(&format!("{}\n", start_row(&ready)), ""),
    );
    append_control(&writer, 0, INITIAL);
    let started = Instant::now();
    let pane = writer.console(true);
    writer.wait(&pane, INITIAL, |screen| screen.contains(INITIAL));
    replace_chat_meta(&writer, &ready);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "SETUP: publish the proof inside the version window"
    );

    observe_another_pass(&writer, &pane);
    // Let the ten-second grace and a five-second chat poll pass before the last read.
    std::thread::sleep(
        (started + Duration::from_secs(15)).saturating_duration_since(Instant::now()),
    );
    append_control(&writer, 2, AFTER_GRACE);
    writer.wait(&pane, AFTER_GRACE, |screen| screen.contains(AFTER_GRACE));
    let history = chat_history(&writer, &pane);
    assert_eq!(notices(&history).count(), 0, "{history}");
}

#[test]
fn a_non_role_chat_does_not_name_a_stray_steer_off_row() {
    let writer = off_seat("ca-chat-local", false, OffRecord::Current, "0.179.0");
    let pane = writer.console(true);
    let history = observe_another_pass(&writer, &pane);
    assert_eq!(notices(&history).count(), 0, "{history}");
}

#[test]
fn a_retained_065_start_stays_queued_and_chat_explains_the_missing_proof() {
    const CHECK: &str = "steer_check.main=2\n";
    let writer = chat_seat("ca-old-proof", true);
    let current = read_chat_meta(&writer);
    assert_eq!(current.matches(CHECK).count(), 1);
    let legacy = current.replacen(CHECK, "", 1);
    assert_eq!(start_row(&legacy), start_row(&current));
    assert!(start_row(&legacy).starts_with("steer_start.main=0.177.4 main:tok-rig:"));
    replace_chat_meta(&writer, &legacy);

    let pane = writer.console(true);
    writer.raw(&pane, &format!("@lead {CHAT_ASK}"));
    writer.key(&pane, "Enter");
    writer.wait(&pane, "the owner ask waits for idle", |screen| {
        screen.contains("queued (0 ahead, waiting: busy)")
    });
    assert_no_input(&writer.tool);

    let expected = format!("{NOTICE_PREFIX}{CURRENT_MISSING}; {WAIT_WORDS}");
    await_evidence(CARRY_WAIT, || {
        chat_history(&writer, &pane)
            .contains(&expected)
            .then_some(())
    })
    .expect("chat explained the unverified start");

    assert!(writer.asks().is_empty());
    let history = observe_another_pass(&writer, &pane);
    let rows: Vec<_> = notices(&history).collect();
    assert!(
        matches!(rows.as_slice(), [row] if row.contains(&expected)),
        "{history}"
    );
    assert_no_input(&writer.tool);
    assert!(!writer.tool.events().contains(r#""action":"steer-input""#));
}

const LAUNCH: &str = "22222222-3333-4444-8555-666666666666";
const SESSION: &str = "11111111-2222-4333-8444-555555555555";
const SUBMIT_PIN: &str = r#"tui.keymap.composer.submit="enter""#;
const TITLE_PIN: &str = r#"tui.terminal_title=["session-id"]"#;

fn launch_fixture(tag: &str, release: &str) -> LaunchRig {
    let rig = LaunchRig::new(tag);
    let config = rig.scratch.join("config");
    let home = rig.scratch.join("codex-home");
    let vendor = rig.scratch.join("codex");
    let interpreter = rig.scratch.join("tools/codex");
    let overlay = rig.scratch.join("orchestrator.config");
    fs::create_dir(&home).expect("SETUP: scratch Codex home");
    fs::write(rig.scratch.join("fixture-release"), release).expect("SETUP: measured release");
    fs::write(&overlay, "[workspace]\norchestrator = true\n").expect("SETUP: role overlay");
    let profiles = fs::read_to_string(&config).expect("SETUP: private profiles");
    let old = format!(
        "{} {}",
        interpreter.display(),
        rig.scratch.join("codex.pl").display()
    );
    let next = format!("CODEX_HOME={} {}", home.display(), vendor.display());
    assert_eq!(profiles.matches(&old).count(), 1);
    fs::write(
        &config,
        format!("{}version_probe = off\n", profiles.replace(&old, &next)),
    )
    .expect("SETUP: leave the optional workspace version probe off");
    fs::write(&vendor, format!("#!{}\n{VENDOR}", interpreter.display()))
        .expect("SETUP: vendor fixture executable");
    fs::set_permissions(&vendor, fs::Permissions::from_mode(0o755))
        .expect("SETUP: executable mode");
    crate::warm::script(&vendor);

    let meta = rig
        .meta()
        .replace("layout=vertical\n", "layout=lead-pair\n")
        .replace(
            "profile.main=fake-opencode\nagent_bin.main=opencode\n",
            "profile.main=fake-codex\nagent_bin.main=codex\n",
        );
    assert!(meta.contains("agent_bin.main=codex"));
    fs::write(
        rig.dir.join("meta"),
        format!(
            "{meta}session_id={SESSION}\nmeta_agent=true\nlocal_config={}\nlaunch_id.main={LAUNCH}\n",
            overlay.display()
        ),
    )
    .expect("SETUP: record one orchestrator main launch");
    assert!(
        rig.tmux(&[
            "set-option",
            "-t",
            &rig.session,
            "@ae_session_uuid",
            SESSION,
        ])
        .0
    );
    for (name, value) in [
        ("AE_HOME", rig.scratch.as_path()),
        ("HOME", rig.scratch.as_path()),
        ("CONFIG_FILE", config.as_path()),
    ] {
        assert!(
            rig.tmux(&[
                "set-environment",
                "-t",
                &rig.session,
                name,
                value.to_str().expect("SETUP: UTF-8 scratch path"),
            ])
            .0
        );
    }
    let work = rig.scratch.join("work");
    assert!(
        rig.tmux(&[
            "respawn-pane",
            "-k",
            "-t",
            &rig.main_pane,
            "-c",
            work.to_str().expect("SETUP: scratch cwd"),
            "exec /bin/sh",
        ])
        .0
    );
    rig
}

fn assert_actual_pins(rig: &LaunchRig, expected: bool) {
    let recorded =
        fs::read_to_string(rig.scratch.join("executed-argv")).expect("SETUP: exec recorded argv");
    let words: Vec<_> = recorded.lines().collect();
    for pin in [SUBMIT_PIN, TITLE_PIN] {
        assert_eq!(
            words.windows(2).filter(|pair| *pair == ["-c", pin]).count(),
            usize::from(expected),
            "{recorded}"
        );
    }
}

const VENDOR: &str = r#"
use strict;
use warnings;
use File::Basename qw(dirname);
my $root = dirname($0);
if (@ARGV == 1 && $ARGV[0] eq '--version') {
    open(my $tag, '<', "$root/fixture-release") or die $!;
    my $release = <$tag>;
    close($tag) or die $!;
    print "codex-cli $release\n";
    exit 0;
}
open(my $argv, '>', "$root/executed-argv") or die $!;
print $argv join("\n", @ARGV), "\n";
close($argv) or die $!;
if (-f "$root/faketui.pl") {
    open(my $drawn, '>', "$root/drawn.$$") or die $!;
    print $drawn 'Ask Codex to do anything';
    close($drawn) or die $!;
    my $perl = "$root/tools/codex";
    exec {$perl} $perl, "$root/faketui.pl", "$root/received", "$root/enters",
        400, 'codex', 0, 'codex-busy-spec', "$root/control" or die $!;
}
$| = 1;
print "Ask Codex to do anything\r\n";
open(my $drawn, '>', "$root/drawn.$$") or die $!;
print $drawn 'Ask Codex to do anything';
close($drawn) or die $!;
while (-d $root && !-e "$root/__EXIT__") { select(undef, undef, undef, 0.05); }
"#;

#[test]
fn the_measured_0178_start_records_both_steer_pins_for_its_own_launch() {
    let release = "0.178.0";
    let rig = launch_fixture("capin", release);
    rig.start(&rig.main_pane, "main", "codex");
    let pid = rig
        .tool_pid(&rig.main_pane, "codex")
        .expect("SETUP: the exec owns the live seat");
    let launched = format!("main:{LAUNCH}:{pid}");
    assert_eq!(rig.meta_row("launched.main"), launched);
    assert_actual_pins(&rig, true);
    let start = rig.meta_row("steer_start.main");
    assert!(
        start
            .strip_prefix(&format!("{release} {launched}:"))
            .is_some_and(|identity| !identity.is_empty()),
        "expected the measured release and a proof of this launch: {start:?}"
    );
    assert!(rig.meta_row("steer_off.main").is_empty());
    assert!(rig.meta_row("steer_off_start.main").is_empty());
    assert_eq!(rig.meta_row("version.main"), release);
    assert!(rig.meta_row("version_start.main").is_empty());
    assert_current_check(&rig);
}

fn assert_start_is_bound(record: &str, launched: &str) {
    assert!(
        record
            .strip_prefix(launched)
            .and_then(|identity| identity.strip_prefix(':'))
            .is_some_and(|identity| !identity.is_empty()),
        "expected the proof of {launched}: {record:?}"
    );
}

#[test]
fn an_unmeasured_release_does_not_get_either_steer_pin() {
    for (tag, release) in [("ca-patch", "0.178.1"), ("ca-next", "0.179.0")] {
        let rig = launch_fixture(tag, release);
        rig.start(&rig.main_pane, "main", "codex");
        assert_actual_pins(&rig, false);
        assert!(rig.meta_row("steer_start.main").is_empty());
        assert_eq!(rig.meta_row("steer_off.main"), "version");
        assert_eq!(rig.meta_row("version.main"), release);
        let pid = rig
            .tool_pid(&rig.main_pane, "codex")
            .expect("SETUP: the exec owns the live seat");
        assert_start_is_bound(
            &rig.meta_row("steer_off_start.main"),
            &format!("main:{LAUNCH}:{pid}"),
        );
    }
}

fn launch_busy_codex(rig: &LaunchRig) -> (std::path::PathBuf, u32) {
    assert!(
        rig.tmux(&["resize-window", "-t", &rig.session, "-x", "720", "-y", "40"])
            .0
    );
    fs::write(
        rig.scratch.join("faketui.pl"),
        super::super::super::FAKE_TUI,
    )
    .expect("SETUP: use the wire-recording Codex fake");
    let control = rig.scratch.join("control");
    fs::write(&control, BUSY).expect("SETUP: draw the measured busy frame");
    rig.start(&rig.main_pane, "main", "codex");
    let pid = rig
        .tool_pid(&rig.main_pane, "codex")
        .expect("SETUP: Codex has the seat");
    let drawn_pid = pid.to_string();
    await_evidence(CARRY_WAIT, || {
        fs::read_to_string(control.with_extension("drawn"))
            .is_ok_and(|drawn| drawn.lines().any(|row| row == drawn_pid))
            .then_some(())
    })
    .expect("SETUP: the launched process drew its measured frame");
    let rollout = rig.scratch.join(format!(
        "codex-home/sessions/2026/12/14/rollout-2026-12-14T20-17-50-{THREAD}.jsonl"
    ));
    fs::create_dir_all(rollout.parent().expect("SETUP: rollout directory"))
        .expect("SETUP: private Codex home");
    let prefix = &ACTIVE[..12119];
    assert!(prefix.ends_with('\n'), "SETUP: the measured open-turn cut");
    fs::write(&rollout, prefix).expect("SETUP: measured rollout at the open turn");
    // Supply the fake vendor's conversation, preserving the real launch proof.
    let meta = rig.dir.join("meta");
    assert!(rig.meta_row("harness_session.main").is_empty());
    fs::write(
        meta,
        format!("{}harness_session.main={THREAD}\n", rig.meta()),
    )
    .expect("SETUP: record the fake vendor conversation");
    assert!(
        rig.tmux(&[
            "select-pane",
            "-t",
            &rig.main_pane,
            "-T",
            &title_for(THREAD)
        ])
        .0
    );
    (rollout, pid)
}

fn assert_current_check(rig: &LaunchRig) {
    let meta = rig.meta();
    assert_eq!(
        meta.lines()
            .filter(|row| row.starts_with("steer_check.main="))
            .collect::<Vec<_>>(),
        ["steer_check.main=2"]
    );
}

fn queue_to_launched_seat(rig: &LaunchRig) -> (Web, super::super::Draft) {
    let clock = TestClock::new();
    let listener = super::super::start_listener(
        &rig.scratch,
        &clock,
        0,
        ae::web::send::Sends::live(rig.scratch.clone()),
    );
    let mut web = Web::login(listener.addr(), &listener.link());
    web.listen = Some(listener);
    let state = web.get("/api/state");
    assert_eq!(state.status, 200);
    let route = state
        .value
        .get("route")
        .expect("SETUP: the private role route");
    assert_eq!(route.get_str("to"), Some(rig.session.as_str()));
    assert_eq!(route.get_str("seat"), Some("lead"));
    let draft = web.draft(route.get_str("id").expect("SETUP: route id"), ASK);
    web.submit(&draft).expect(202, "state", "queued");
    (web, draft)
}

#[test]
fn a_fresh_01774_launch_records_the_check_and_steers() {
    let rig = launch_fixture("ca-fresh-check", "0.177.4");
    let (rollout, pid) = launch_busy_codex(&rig);
    assert_actual_pins(&rig, true);
    assert!(
        rig.meta_row("steer_start.main")
            .starts_with(&format!("0.177.4 main:{LAUNCH}:{pid}:"))
    );
    assert_current_check(&rig);
    let (web, draft) = queue_to_launched_seat(&rig);
    let path = rig.scratch.join("received.wire");
    let wire = await_evidence(CARRY_WAIT, || {
        let bytes = fs::read(&path).ok()?;
        bytes.ends_with(b"\x1b[201~\r").then_some(bytes)
    })
    .expect("the fresh launch took a paste and Enter while the turn was open");
    let body = std::str::from_utf8(&wire)
        .expect("complete input is UTF-8")
        .strip_prefix(super::OPEN)
        .and_then(|bytes| bytes.strip_suffix("\x1b[201~\r"))
        .expect("the input is one bracketed paste followed by Enter");
    assert!(!body.contains('\x1b'), "no duplicate or extra input");
    let payload = body.replace('\r', "\n");
    let id = request_id(&payload, ASK);
    append(&rollout, &super::typed_row(ACTIVE, &payload));
    let sent = web.wait_outcome(&draft);
    sent.expect(200, "outcome", "sent");
    assert_eq!(sent.value.get_str("id"), Some(id.as_str()));
    assert_eq!(sent.value.get_str("to"), Some(rig.session.as_str()));
    assert_eq!(web.submit(&draft).value, sent.value);
    assert_eq!(fs::read(path).expect("the settled input wire"), wire);
}

fn a_queue_override_holds(tag: &str, scope: &str) {
    let release = "0.177.4";
    let rig = launch_fixture(tag, release);
    fs::write(
        rig.scratch.join("codex-home/config.toml"),
        format!("tui.keymap.{scope}.queue = \"ctrl+g\"\n"),
    )
    .expect("SETUP: select a non-default queue key in the launch config");
    let _ = launch_busy_codex(&rig);
    assert_eq!(rig.meta_row("version.main"), release);
    assert_actual_pins(&rig, false);
    assert!(rig.meta_row("steer_start.main").is_empty());
    assert!(
        !rig.meta()
            .lines()
            .any(|row| row.starts_with("steer_check.main="))
    );
    assert_eq!(rig.meta_row("steer_off.main"), "keymap");

    let (web, draft) = queue_to_launched_seat(&rig);
    await_queued(&web, &draft, "queued (0 ahead, waiting: busy)");
    assert!(
        fs::read(rig.scratch.join("received.wire"))
            .expect("SETUP: the busy fake's complete input wire")
            .is_empty()
    );
    assert!(!rig.events().contains(r#""action":"steer-input""#));
}

#[test]
fn a_composer_queue_override_holds_before_paste() {
    a_queue_override_holds("ca-queue-composer", "composer");
}

#[test]
fn a_global_queue_override_holds_before_paste() {
    a_queue_override_holds("ca-queue-global", "global");
}

#[path = "steerline_spec.rs"]
mod steerline_spec;
