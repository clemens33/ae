//! Run the production cycle on the private tmux fixture and a real journal.
//! The only replacement is the external send executable. It snapshots the
//! journal as soon as it receives a guarded wake call, before returning.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance fixtures create and inspect only their private session directory"
)]

use super::{Carry, Cycle, Knobs, PendingCycle, SendHelper, flush_cycle, read_events};
use crate::events::Event;
use crate::meta::Meta;
use crate::requests::Viewer;
use crate::state::{self, Command};
use crate::time::Timestamp;
use crate::transport::quietwd_spec::Rig;
use crate::watchdog::{CycleClock, SWEEP_NUDGE_ACTION};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const REASON: &str = "hp gate log .local/quietwork/lane.log";
const NEW_REASON: &str = "m2 gate exit .local/quietwork/m2.exit";
const SID: &str = "11111111-1111-4111-8111-111111111111";
const OTHER_SID: &str = "22222222-2222-4222-8222-222222222222";
const DUE: &str = "quiet-expired";
const WAKE: &str = "quiet-wake";
const BOUND: i64 = 5_400;
const MAX_BOUND: i64 = 14_400;
const IDLE: &str = include_str!("../../../tests/fixtures/harness-state/claude-idle-167x40.txt");
const BUSY: &str = include_str!("../../../tests/fixtures/harness-state/claude-busy-167x40.txt");
const PROMPT: &str = include_str!("../../../tests/fixtures/agy-composer/agy-trust-modal-frame.txt");
const UNKNOWN: &str = "fixture frame without a measured composer";
const LIMIT: &str = "  ⎿  You've hit your session limit · resets 3pm";
const THROTTLE: &str = "⏺ API Error: 503 Service Unavailable";

fn origin() -> i64 {
    Timestamp::parse("2026-08-26T12:00:00Z")
        .expect("fixture epoch")
        .epoch()
}

struct Seat {
    rig: Rig,
    dir: PathBuf,
    mono: Instant,
    knobs: Knobs,
    bin: &'static str,
    session: String,
    meta_agent: bool,
    missing: bool,
    launch: Option<&'static str>,
}

impl Seat {
    fn new(tag: &str, bin: &'static str, frame: &str) -> Self {
        let rig = Rig::new(tag);
        let dir = rig.path("state");
        fs::create_dir(&dir).expect("private session directory");
        rig.must(&["resize-window", "-t", &rig.pane, "-x", "200", "-y", "50"]);
        let seat = Self {
            rig,
            dir,
            mono: Instant::now(),
            knobs: Knobs {
                quota_aware: false,
                quota_every_secs: 0,
                idle_nudge_secs: 300,
                throttle_alert_cycles: 1,
                human_prompt_cycles: 1,
                tg_supervise_secs: 0,
                ..Knobs::default()
            },
            bin,
            session: "current".to_owned(),
            meta_agent: false,
            missing: false,
            launch: None,
        };
        seat.set_session_id(SID);
        seat.frame(frame);
        seat.delivery(0);
        seat
    }

    fn set_session_id(&self, id: &str) {
        fs::write(
            self.dir.join(crate::store::META),
            format!(
                "schema=2\nmode=local\nsession={}\nsession_id={id}\nseat.main=lead\nagent_bin.main={}\n",
                self.session, self.bin
            ),
        )
        .expect("private session meta");
    }

    fn frame(&self, text: &str) {
        self.draw(text, "sleep 600", "sleep");
    }

    fn draw(&self, text: &str, process: &str, expected: &str) {
        let file = self.rig.path("frame");
        let text = text.trim_end();
        fs::write(&file, format!("{text}\n")).expect("private frame");
        let shown = text
            .lines()
            .find(|line| !line.trim().is_empty())
            .expect("frame marker")
            .trim();
        let marker: String = shown.chars().take(32).collect();
        let quoted = file.to_string_lossy().replace('\'', "'\\''");
        let command = format!("cat '{quoted}'; exec {process}");
        self.rig
            .must(&["respawn-pane", "-k", "-t", &self.rig.pane, &command]);
        self.rig.must(&[
            "set-option",
            "-p",
            "-t",
            &self.rig.pane,
            "@ae_agent",
            "lead",
        ]);
        self.rig
            .must(&["set-option", "-p", "-t", &self.rig.pane, "@ae_slot", "main"]);
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let frame = self.capture();
            let command = self.rig.must(&[
                "display-message",
                "-p",
                "-t",
                &self.rig.pane,
                "#{pane_current_command}",
            ]);
            if command.trim() == expected && frame.contains(&marker) {
                break;
            }
            assert!(
                Instant::now() < until,
                "frame did not draw: {command}: {frame}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn capture(&self) -> String {
        crate::transport::capture_pane(&self.rig.server, &self.rig.pane)
            .expect("owned pane capture")
    }

    fn add_pane(&self, slot: &str, agent: &str) {
        let pane = self.rig.must(&[
            "split-window",
            "-d",
            "-t",
            &self.rig.window,
            "-P",
            "-F",
            "#{pane_id}",
            "exec sleep 600",
        ]);
        let pane = pane.trim();
        self.rig
            .must(&["set-option", "-p", "-t", pane, "@ae_agent", agent]);
        self.rig
            .must(&["set-option", "-p", "-t", pane, "@ae_slot", slot]);
    }

    fn assert_stale_notification(&self) {
        let messages = self.rig.must(&["show-messages"]);
        assert!(
            messages.contains("[ae watchdog] lead may need attention"),
            "the private client receives the transient stale notification: {messages}"
        );
    }

    fn delivery(&self, exit: u8) {
        let path = self.dir.join("send");
        let source = format!(
            r#"#!/bin/sh
set -eu
cd -- "${{0%/*}}"
printf '%s|%s|%s\n' "$_AE_EVENT_ACTION" "$1" "${{_AE_EXPECT_SLOT-}}" >> calls
if [ "$_AE_EVENT_ACTION" = quiet-wake ]; then
    cp events.jsonl at-wake.jsonl
    printf '%s\n' "$2" >> wake-text
    printf '%s\n' "${{AE_SEND_DEFER_SEC-unset}}" >> wake-defer
fi
exit {exit}
"#
        );
        fs::write(&path, source).expect("owned delivery probe");
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("executable probe");
    }

    fn calls(&self, action: &str) -> usize {
        let text = fs::read_to_string(self.dir.join("calls")).unwrap_or_default();
        text.lines()
            .filter(|line| line.starts_with(&format!("{action}|")))
            .count()
    }

    fn wake_text(&self) -> String {
        fs::read_to_string(self.dir.join("wake-text")).unwrap_or_default()
    }

    fn journal(&self) -> PathBuf {
        self.dir.join(crate::store::EVENTS)
    }

    fn events(&self) -> Vec<Event> {
        read_events(&self.dir)
    }

    fn receipts(&self, agent: &str) -> Vec<Event> {
        self.events()
            .into_iter()
            .filter(|e| e.action == DUE && e.target.as_deref() == Some(agent))
            .collect()
    }

    fn assert_due(&self, agent: &str, offset: i64, reason: &str, condition: Option<&str>) {
        let found = self.receipts(agent);
        assert!(
            found.len() == 1,
            "one durable due receipt for {agent}, got {found:?}"
        );
        let record = &found[0];
        assert_eq!(
            record.ts.epoch(),
            origin() + offset,
            "receipt is written in the first due cycle"
        );
        let summary = record.summary.as_deref().expect("receipt summary");
        assert!(summary.contains(reason), "{summary}");
        if let Some(condition) = condition {
            assert!(
                summary.to_ascii_lowercase().contains(condition),
                "receipt names {condition}: {summary}"
            );
        }
    }

    fn assert_attempt(&self, reason: &str) {
        assert_eq!(self.calls(WAKE), 1, "one guarded wake invocation");
        let snapshot = fs::read_to_string(self.dir.join("at-wake.jsonl"))
            .expect("external send reads the journal");
        let due: Vec<Event> = snapshot
            .lines()
            .map(|line| Event::parse_line(line).expect("persisted event"))
            .filter(|e| e.action == DUE && e.target.as_deref() == Some("lead"))
            .collect();
        assert_eq!(
            due.len(),
            1,
            "one durable receipt already exists when the helper starts"
        );
        assert!(
            due[0]
                .summary
                .as_deref()
                .is_some_and(|s| s.contains(reason))
        );
        let text = self.wake_text();
        assert!(
            text.contains(reason),
            "wake names the declaration reason: {text}"
        );
        let lower = text.to_ascii_lowercase();
        assert!(
            lower.contains("over") || lower.contains("expir"),
            "wake explains the expiry: {text}"
        );
        let calls = fs::read_to_string(self.dir.join("calls")).expect("delivery trace");
        assert!(
            calls.lines().any(|call| call == "quiet-wake|lead|main"),
            "guarded route: {calls}"
        );
        assert_eq!(
            fs::read_to_string(self.dir.join("wake-defer")).expect("delivery budget"),
            "0\n",
            "a newly busy pane cannot stall the watchdog cycle"
        );
    }

    fn append(&self, line: &str) {
        Event::parse_line(line.trim_end()).expect("fixture event");
        crate::store::open(&self.dir)
            .append_event(&format!("{line}\n"))
            .expect("real journal append");
    }

    fn declare(&self, offset: i64, slot: &str, agent: &str, parts: &[&str]) {
        let words: Vec<String> = parts.iter().map(|value| (*value).to_owned()).collect();
        let Command::Declare(declaration) = state::parse(&words).expect("fixture state grammar")
        else {
            panic!("expected declaration");
        };
        let viewer = Viewer {
            slot: slot.to_owned(),
            display: agent.to_owned(),
            session: self.session.clone(),
            session_id: SID.to_owned(),
        };
        state::declare(
            &self.dir,
            &viewer,
            &declaration,
            Timestamp::from_epoch(origin() + offset),
        )
        .expect("real state writer");
    }

    fn bound(&self, offset: i64, reason: &str) {
        // Independent persisted fixture. The cycle RED reaches delivery and
        // suppression assertions even while the helper parser has no flag.
        self.routed_bound(offset, BOUND, reason, "main", "lead");
    }

    fn routed_bound(&self, offset: i64, span: i64, reason: &str, slot: &str, agent: &str) {
        let at = Timestamp::from_epoch(origin() + offset);
        let until = Timestamp::from_epoch(at.epoch() + span);
        let session = &self.session;
        self.append(&format!(
            r#"{{"ts":"{at}","actor":"{agent}","action":"state","ref":"working","summary":"{reason}","quiet_until":"{until}","actor_slot":"{slot}","actor_session":"{session}","actor_session_id":"{SID}"}}"#
        ));
    }

    fn cycle(&self, carry: &mut Carry, offset: i64) -> String {
        self.after_read(carry, offset, || {})
    }

    fn verdict(&self) -> String {
        self.rig
            .option("-p", &self.rig.pane, crate::theme::PANE_STATE_OPTION)
    }

    fn last_motion(&self, carry: &Carry) -> Option<i64> {
        carry
            .panes
            .iter()
            .find(|(pane, _)| pane == &self.rig.pane)
            .expect("observed pane")
            .1
            .last_hash_change
    }

    fn rename(&mut self, to: &str) {
        self.rig
            .must(&["rename-session", "-t", &self.rig.session, to]);
        self.session = to.to_owned();
        self.set_session_id(SID);
    }

    fn after_read(&self, carry: &mut Carry, offset: i64, change: impl FnOnce()) -> String {
        let mut meta = format!(
            "schema=2\nsession={}\nseat.main=lead\nagent_bin.main={}\n",
            self.session, self.bin
        );
        if self.missing {
            meta.push_str("seat.worker.0=runner\nagent_bin.worker.0=claude\n");
        }
        if let Some(launch) = self.launch {
            use std::fmt::Write as _;
            writeln!(meta, "launch_id.main={launch}").expect("fixture launch row");
        }
        let helper = SendHelper::for_session(&self.dir);
        let cycle = Cycle {
            knobs: self.knobs,
            meta_dir: &self.dir,
            helper: &helper,
            server: &self.rig.server,
            session: &self.session,
            goal: None,
            roster: Meta::parse(&meta).roster().to_vec(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: self.meta_agent,
            launch_ids: super::seat_launches(meta.as_bytes()),
            started: None,
            settled: None,
        };
        let clock = CycleClock {
            wall: origin() + offset,
            mono: self.mono
                + Duration::from_secs(u64::try_from(offset).expect("non-negative clock offset")),
        };
        let mut err = Vec::new();
        carry.pending = PendingCycle::new(crate::transport::observe_session_identity(
            &self.rig.server,
            &self.session,
        ));
        cycle
            .run_with_clock(carry, clock, change, &mut err)
            .expect("real private watchdog cycle");
        flush_cycle(&self.rig.server, carry);
        String::from_utf8_lossy(&err).into_owned()
    }
}

#[test]
fn unknown_frame_keeps_motion_during_hold_and_regular_nudges_resume_after_wake() {
    let control = Seat::new("qw-plain", "claude", UNKNOWN);
    assert_eq!(
        crate::harness_state::classify(&control.capture(), crate::tool::ToolKind::Claude),
        crate::harness_state::HarnessState::Unknown,
        "unrecognized Claude frame uses the legacy path"
    );
    control.declare(0, "main", "lead", &["working", "ordinary work"]);
    let mut baseline = Carry::new();
    control.cycle(&mut baseline, 0);
    control.cycle(&mut baseline, 1);
    let motion = control.last_motion(&baseline);
    let diagnostics = control.cycle(&mut baseline, 2_000);
    assert_eq!(
        control.calls("nudge"),
        1,
        "ordinary Unknown is a legacy nudge control ({motion:?}, then {:?}, verdict {}, events {:?}, diagnostics {diagnostics})",
        control.last_motion(&baseline),
        control.verdict(),
        control.events()
    );

    let seat = Seat::new("qw-motion", "claude", UNKNOWN);
    seat.bound(0, REASON);
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    seat.cycle(&mut carry, 1);
    seat.cycle(&mut carry, 2_000);
    assert_eq!(
        seat.calls("nudge"),
        0,
        "the bound withholds the legacy nudge"
    );
    seat.frame("fixture frame changed during the job");
    seat.cycle(&mut carry, BOUND - 1);
    assert_eq!(
        seat.last_motion(&carry),
        Some(origin() + BOUND - 1),
        "ordinary motion resets the clock"
    );
    assert!(
        seat.receipts("lead").is_empty(),
        "the wake cannot fire early"
    );
    seat.cycle(&mut carry, BOUND);
    seat.assert_due("lead", BOUND, REASON, None);
    seat.assert_attempt(REASON);
    seat.cycle(&mut carry, BOUND + 2_000);
    assert_eq!(
        seat.calls("nudge"),
        1,
        "ordinary nudges resume after expiry"
    );
    assert_eq!(seat.receipts("lead").len(), 1);
    assert_eq!(seat.calls(WAKE), 1);
}

#[test]
fn measured_idle_holds_its_nudge_and_keeps_a_due_stale_alert() {
    let mut control = Seat::new("qw-idle-base", "claude", IDLE);
    assert_eq!(
        crate::harness_state::classify(&control.capture(), crate::tool::ToolKind::Claude),
        crate::harness_state::HarnessState::Idle,
        "measured Idle fixture"
    );
    control.declare(0, "main", "lead", &["working", "ordinary work"]);
    control.rig.attach(&control.session, 0);
    let mut carry = Carry::new();
    control.cycle(&mut carry, 0);
    control.cycle(&mut carry, 600);
    assert_eq!(control.calls("nudge"), 1, "ordinary Idle nudge control");
    control.knobs.max_nudges = 1;
    control.cycle(&mut carry, 601);
    control.assert_stale_notification();

    let mut seat = Seat::new("qw-idle-hold", "claude", IDLE);
    seat.bound(0, REASON);
    seat.rig.attach(&seat.session, 0);
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    seat.cycle(&mut carry, 600);
    assert_eq!(seat.calls("nudge"), 0, "the bound withholds the Idle nudge");
    assert!(
        seat.receipts("lead").is_empty(),
        "no receipt before the deadline"
    );
    seat.knobs.max_nudges = 0;
    seat.cycle(&mut carry, 601);
    assert!(
        seat.events().iter().any(|e| {
            e.action == "alert"
                && e.summary
                    .as_deref()
                    .is_some_and(|s| s.contains("max nudges"))
        }),
        "the attention alert survives a quiet bound"
    );
    seat.assert_stale_notification();
    assert_eq!(seat.calls("nudge"), 0);
}

#[test]
fn zero_cadence_wake_precedes_ordinary_delivery_and_refusal_survives_restart() {
    let mut seat = Seat::new("qw-zero", "", UNKNOWN);
    seat.knobs.idle_nudge_secs = 0;
    seat.delivery(1);
    seat.routed_bound(0, MAX_BOUND, REASON, "main", "lead");
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    seat.cycle(&mut carry, MAX_BOUND - 1);
    assert!(
        seat.receipts("lead").is_empty(),
        "four-hour bound has not elapsed"
    );
    seat.cycle(&mut carry, MAX_BOUND);
    seat.assert_due("lead", MAX_BOUND, REASON, None);
    seat.assert_attempt(REASON);
    assert_eq!(
        seat.calls("nudge"),
        0,
        "the expiry owns this cycle's routine nudge slot"
    );
    seat.delivery(0);
    let mut restarted = Carry::new();
    seat.cycle(&mut restarted, MAX_BOUND + 1);
    seat.cycle(&mut restarted, MAX_BOUND + 2);
    assert_eq!(
        seat.receipts("lead").len(),
        1,
        "restart does not book the refusal again"
    );
    assert_eq!(
        seat.calls(WAKE),
        1,
        "a helper refusal spends the sole wake attempt"
    );
}

fn held_cycle(tag: &str, bin: &'static str, frame: &str, action: &str, condition: &str) {
    let seat = Seat::new(tag, bin, frame);
    seat.bound(0, REASON);
    seat.cycle(&mut Carry::new(), BOUND);
    assert!(
        seat.events().iter().any(|e| e.action == action),
        "ordinary {action} handling still runs"
    );
    let verdict = seat.verdict();
    assert!(
        verdict.contains(condition),
        "ordinary {condition} verdict remains: {verdict}"
    );
    seat.assert_due("lead", BOUND, REASON, Some(condition));
    assert_eq!(seat.calls(WAKE), 0, "a holding condition refuses the wake");
    assert_eq!(seat.calls("nudge"), 0);
    seat.frame(UNKNOWN);
    seat.cycle(&mut Carry::new(), BOUND + 1);
    assert_eq!(seat.receipts("lead").len(), 1);
    assert_eq!(
        seat.calls(WAKE),
        0,
        "clearing the held condition does not grant another wake"
    );
}

#[test]
fn usage_limit_keeps_its_record_and_consumes_the_expiry() {
    held_cycle("qw-limit", "claude", LIMIT, "limit", "limit");
}

#[test]
fn transient_throttle_keeps_its_record_and_consumes_the_expiry() {
    held_cycle("qw-throttle", "claude", THROTTLE, "throttled", "throttl");
}

#[test]
fn human_prompt_keeps_its_record_and_consumes_the_expiry() {
    held_cycle("qw-prompt", "agy", PROMPT, "human-prompt", "prompt");
}

#[test]
fn a_turn_keeps_the_bound_and_a_busy_frame_consumes_the_due_wake() {
    let seat = Seat::new("qw-busy", "claude", IDLE);
    seat.bound(0, REASON);
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    seat.frame(BUSY);
    assert!(
        crate::harness_state::classify(&seat.capture(), crate::tool::ToolKind::Claude).is_busy(),
        "measured running turn"
    );
    seat.cycle(&mut carry, BOUND - 1);
    assert_eq!(
        seat.last_motion(&carry),
        Some(origin() + BOUND - 1),
        "ordinary turn resets motion"
    );
    assert!(seat.receipts("lead").is_empty(), "turn alone does not wake");
    seat.cycle(&mut carry, BOUND);
    seat.assert_due("lead", BOUND, REASON, Some("busy"));
    assert_eq!(seat.calls(WAKE), 0);
    seat.frame(IDLE);
    seat.cycle(&mut carry, BOUND + 1);
    assert_eq!(seat.receipts("lead").len(), 1);
    assert_eq!(seat.calls(WAKE), 0);
}

#[test]
fn a_pane_lost_after_enumeration_has_a_capture_refusal_receipt() {
    let seat = Seat::new("qw-capture", "", UNKNOWN);
    seat.bound(0, REASON);
    seat.rig
        .must(&["split-window", "-d", "-t", &seat.rig.pane, "exec sleep 600"]);
    seat.after_read(&mut Carry::new(), BOUND, || {
        seat.rig.must(&["kill-pane", "-t", &seat.rig.pane]);
    });
    seat.assert_due("lead", BOUND, REASON, Some("capture"));
    assert_eq!(seat.calls(WAKE), 0);
    seat.add_pane("main", "lead");
    seat.cycle(&mut Carry::new(), BOUND + 1);
    assert_eq!(seat.receipts("lead").len(), 1);
    assert_eq!(seat.calls(WAKE), 0, "recovery cannot retry the refusal");
}

#[test]
fn missing_roster_pane_has_a_due_receipt_and_keeps_the_missing_alert() {
    let mut seat = Seat::new("qw-missing", "", UNKNOWN);
    seat.missing = true;
    seat.routed_bound(0, BOUND, REASON, "worker.0", "runner");
    seat.cycle(&mut Carry::new(), BOUND);
    assert!(
        seat.events().iter().any(|e| {
            e.action == "alert"
                && e.target.as_deref() == Some("runner")
                && e.summary
                    .as_deref()
                    .is_some_and(|s| s.to_ascii_lowercase().contains("missing"))
        }),
        "ordinary missing-seat alert still runs"
    );
    seat.assert_due("runner", BOUND, REASON, Some("missing"));
    assert_eq!(seat.calls(WAKE), 0);
    seat.add_pane("worker.0", "runner");
    seat.cycle(&mut Carry::new(), BOUND + 1);
    assert_eq!(seat.receipts("runner").len(), 1);
    assert_eq!(
        seat.calls(WAKE),
        0,
        "a returned pane cannot retry the refusal"
    );
}

#[test]
fn dead_pane_has_a_due_receipt_and_keeps_the_dead_alert() {
    let seat = Seat::new("qw-dead", "claude", UNKNOWN);
    seat.draw(UNKNOWN, "/bin/bash", "bash");
    seat.bound(0, REASON);
    seat.cycle(&mut Carry::new(), BOUND);
    assert!(
        seat.events()
            .iter()
            .any(|e| { e.action == "alert" && e.target.as_deref() == Some("lead") }),
        "ordinary dead alert still runs"
    );
    seat.assert_due("lead", BOUND, REASON, Some("dead"));
    assert_eq!(seat.calls(WAKE), 0);
    seat.cycle(&mut Carry::new(), BOUND + 1);
    assert_eq!(seat.receipts("lead").len(), 1);
    assert_eq!(
        seat.calls(WAKE),
        0,
        "restart consumes the same dead refusal"
    );
}

#[test]
fn sweep_main_books_both_its_ordinary_overview_and_the_expiry() {
    let mut seat = Seat::new("qw-sweep", "", UNKNOWN);
    seat.meta_agent = true;
    seat.bound(0, REASON);
    let diagnostics = seat.cycle(&mut Carry::new(), BOUND);
    assert_eq!(
        seat.calls(SWEEP_NUDGE_ACTION),
        1,
        "real sweep overview was due: {diagnostics}"
    );
    seat.assert_due("lead", BOUND, REASON, None);
    seat.assert_attempt(REASON);
    seat.cycle(&mut Carry::new(), BOUND + 1);
    assert_eq!(seat.receipts("lead").len(), 1);
    assert_eq!(
        seat.calls(WAKE),
        1,
        "sweep main cannot wake again after restart"
    );
}

#[test]
fn settle_books_before_paste_and_the_same_daemon_releases_once() {
    let seat = Seat::new("qw-settle", "", UNKNOWN);
    seat.bound(0, REASON);
    let mut carry = Carry::new();
    carry.settle = 2;
    seat.cycle(&mut carry, BOUND);
    seat.assert_due("lead", BOUND, REASON, None);
    assert_eq!(seat.calls(WAKE), 0, "settle holds the guarded attempt");
    seat.cycle(&mut carry, BOUND + 1);
    seat.assert_attempt(REASON);
    seat.cycle(&mut carry, BOUND + 2);
    assert_eq!(
        seat.receipts("lead").len(),
        1,
        "release does not append another receipt"
    );
    assert_eq!(seat.calls(WAKE), 1, "release is one-shot");
}

#[test]
fn a_new_declaration_drops_settle_carry_and_restart_does_not_inherit_it() {
    let cancelled = Seat::new("qw-settle-cancel", "", UNKNOWN);
    cancelled.bound(0, REASON);
    let mut carry = Carry::new();
    carry.settle = 2;
    cancelled.cycle(&mut carry, BOUND);
    cancelled.assert_due("lead", BOUND, REASON, None);
    assert_eq!(cancelled.calls(WAKE), 0, "cancel before the owed paste");
    cancelled.after_read(&mut carry, BOUND + 1, || {
        cancelled.declare(
            BOUND,
            "main",
            "lead",
            &["working", "ordinary working again"],
        );
    });
    assert_eq!(
        cancelled.calls(WAKE),
        0,
        "fresh own declaration dropped the held paste"
    );
    assert_eq!(cancelled.receipts("lead").len(), 1);

    let restarted = Seat::new("qw-settle-restart", "", UNKNOWN);
    restarted.bound(0, REASON);
    let mut carry = Carry::new();
    carry.settle = 2;
    restarted.cycle(&mut carry, BOUND);
    restarted.assert_due("lead", BOUND, REASON, None);
    restarted.cycle(&mut Carry::new(), BOUND + 1);
    assert_eq!(
        restarted.calls(WAKE),
        0,
        "a fresh daemon cannot inherit an owed paste"
    );
    assert_eq!(restarted.receipts("lead").len(), 1);
}

#[test]
fn append_failure_and_recovery_cannot_paste_without_a_receipt() {
    let seat = Seat::new("qw-append", "", UNKNOWN);
    seat.bound(0, REASON);
    let lock = crate::store::lock_path(&seat.journal());
    let mut carry = Carry::new();
    seat.after_read(&mut carry, BOUND, || {
        fs::remove_file(&lock).expect("replace only the private lock node");
        fs::create_dir(&lock).expect("container lock must refuse a directory");
    });
    assert!(lock.is_dir(), "the container lock remains unacquirable");
    assert_eq!(seat.calls(WAKE), 0, "no paste without a successful append");
    assert!(
        seat.receipts("lead").is_empty(),
        "failed lock wrote no receipt"
    );
    fs::remove_dir(&lock).expect("remove only the private fault node");
    seat.cycle(&mut carry, BOUND + 1);
    seat.assert_due("lead", BOUND + 1, REASON, None);
    seat.assert_attempt(REASON);
}

#[test]
fn decision_rechecks_the_real_journal_after_the_cycle_snapshot() {
    let seat = Seat::new("qw-recheck", "", UNKNOWN);
    seat.bound(0, REASON);
    let mut carry = Carry::new();
    seat.after_read(&mut carry, BOUND, || seat.bound(1, NEW_REASON));
    assert!(
        seat.receipts("lead").is_empty(),
        "the under-lock read rejects the old witness"
    );
    assert_eq!(
        seat.calls(WAKE),
        0,
        "the stale cycle snapshot cannot authorize a paste"
    );
    seat.cycle(&mut carry, BOUND + 1);
    seat.assert_due("lead", BOUND + 1, NEW_REASON, None);
    seat.assert_attempt(NEW_REASON);
}

#[test]
fn append_order_distinguishes_same_second_declarations_with_the_same_bound() {
    let seat = Seat::new("qw-position", "claude", IDLE);
    seat.bound(0, REASON);
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    seat.cycle(&mut carry, BOUND);
    seat.assert_due("lead", BOUND, REASON, None);
    assert_eq!(
        seat.calls("nudge"),
        0,
        "expiry takes the idle nudge slot when both are due"
    );
    seat.bound(0, REASON);
    seat.cycle(&mut Carry::new(), BOUND + 1);
    let receipts = seat.receipts("lead");
    assert_eq!(
        receipts.len(),
        2,
        "a receipt only spends the declaration before it"
    );
    assert!(
        receipts[1]
            .summary
            .as_deref()
            .is_some_and(|s| s.contains(REASON))
    );
    assert_eq!(seat.calls(WAKE), 2);
}

#[test]
fn a_session_rename_keeps_the_receipt_by_id_and_a_new_id_cannot_inherit_it() {
    let mut seat = Seat::new("qw-rename", "", UNKNOWN);
    seat.bound(0, REASON);
    seat.cycle(&mut Carry::new(), BOUND);
    seat.assert_due("lead", BOUND, REASON, None);
    seat.rename("renamed");
    seat.cycle(&mut Carry::new(), BOUND + 1);
    assert_eq!(
        seat.receipts("lead").len(),
        1,
        "rename keeps the same spent receipt"
    );
    assert_eq!(seat.calls(WAKE), 1);
    seat.bound(1, NEW_REASON);
    seat.set_session_id(OTHER_SID);
    seat.cycle(&mut Carry::new(), BOUND + 2);
    assert_eq!(
        seat.receipts("lead").len(),
        1,
        "a different id must ignore the old bound"
    );

    let mut unspent = Seat::new("qw-unspent-rename", "", UNKNOWN);
    unspent.bound(0, REASON);
    unspent.rename("renamed");
    unspent.cycle(&mut Carry::new(), BOUND);
    unspent.assert_due("lead", BOUND, REASON, None);
    unspent.assert_attempt(REASON);
}

#[test]
fn later_tool_start_reseat_and_news_keep_the_bound() {
    let seat = Seat::new("qw-tool-start", "", UNKNOWN);
    seat.bound(0, REASON);
    let at = Timestamp::from_epoch(origin() + 1);
    for line in [
        format!(
            r#"{{"ts":"{at}","actor":"lead","action":"conversation-new","summary":"tool start"}}"#
        ),
        format!(
            r#"{{"ts":"{at}","actor":"ae","action":"reseat","target":"lead","target_slot":"main","target_session":"current"}}"#
        ),
        format!(r#"{{"ts":"{at}","actor":"lead","action":"memo","summary":"same running job"}}"#),
        format!(
            r#"{{"ts":"{at}","actor":"lead","action":"send","target":"another","actor_slot":"main","actor_session":"current","actor_session_id":"{SID}","summary":"same running job"}}"#
        ),
        format!(
            r#"{{"ts":"{at}","actor":"another","action":"ask","ref":"ae-1","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"how is the job?"}}"#
        ),
        format!(r#"{{"ts":"{at}","actor":"other","action":"retire","target":"another"}}"#),
        format!(r#"{{"ts":"{at}","actor":"owner","action":"end-request","target":"current"}}"#),
    ] {
        seat.append(&line);
    }
    seat.cycle(&mut Carry::new(), BOUND);
    seat.assert_due("lead", BOUND, REASON, None);
    seat.assert_attempt(REASON);
}

#[test]
fn session_end_leaves_no_bound_in_a_removed_live_journal() {
    let live = Seat::new("qw-live-journal", "", UNKNOWN);
    live.bound(0, REASON);
    live.cycle(&mut Carry::new(), BOUND);
    live.assert_due("lead", BOUND, REASON, None);
    live.assert_attempt(REASON);

    let ended = Seat::new("qw-archived-journal", "", UNKNOWN);
    ended.bound(0, REASON);
    // At the watchdog's persisted boundary, end archives the journal and
    // removes the live copy. Keep the pane as a control for absence of work.
    let archive = ended.rig.path("archived-events");
    fs::rename(ended.journal(), &archive).expect("fixture moves only its own journal");
    assert!(archive.is_file() && !ended.journal().exists());
    ended.cycle(&mut Carry::new(), BOUND);
    assert!(ended.receipts("lead").is_empty());
    assert_eq!(ended.calls(WAKE), 0);
}

#[test]
fn declarations_retire_and_slot_replacement_cancel_the_old_bound() {
    let at = Timestamp::from_epoch(origin() + 1);
    for (tag, line) in [
        (
            "qw-plain-cancel",
            format!(
                r#"{{"ts":"{at}","actor":"lead","action":"state","ref":"working","summary":"back"}}"#
            ),
        ),
        (
            "qw-done",
            format!(r#"{{"ts":"{at}","actor":"lead","action":"done","summary":"legacy done"}}"#),
        ),
        (
            "qw-retire",
            format!(
                r#"{{"ts":"{at}","actor":"owner","action":"retire","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}"}}"#
            ),
        ),
        (
            "qw-spawn",
            format!(
                r#"{{"ts":"{at}","actor":"owner","action":"spawn","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}"}}"#
            ),
        ),
    ] {
        let seat = Seat::new(tag, "", UNKNOWN);
        seat.bound(0, REASON);
        seat.append(&line);
        seat.cycle(&mut Carry::new(), BOUND);
        assert!(
            seat.receipts("lead").is_empty(),
            "{tag} cancels the old bound"
        );
        assert_eq!(seat.calls(WAKE), 0);
        seat.bound(2, NEW_REASON);
        seat.cycle(&mut Carry::new(), BOUND + 2);
        seat.assert_due("lead", BOUND + 2, NEW_REASON, None);
    }

    let seat = Seat::new("qw-slot", "", UNKNOWN);
    seat.routed_bound(0, BOUND, REASON, "worker.0", "lead");
    seat.cycle(&mut Carry::new(), BOUND);
    assert!(
        seat.receipts("lead").is_empty(),
        "another slot cannot inherit the old declaration"
    );
    seat.bound(1, NEW_REASON);
    seat.cycle(&mut Carry::new(), BOUND + 1);
    seat.assert_due("lead", BOUND + 1, NEW_REASON, None);
}

#[test]
fn a_retire_request_keeps_the_bound_until_the_seat_is_retired() {
    let at = Timestamp::from_epoch(origin() + 1);
    let closure = format!(
        r#"{{"ts":"{at}","actor":"lead","action":"retire-request","ref":"ae-1","target":"runner","target_slot":"spawned.0","target_session":"current","target_session_id":"{SID}","summary":"close the owed reply"}}"#
    );

    let live = Seat::new("qw-retire-request", "", UNKNOWN);
    live.add_pane("spawned.0", "runner");
    live.routed_bound(0, BOUND, REASON, "spawned.0", "runner");
    live.append(&closure);
    live.cycle(&mut Carry::new(), BOUND);
    live.assert_due("runner", BOUND, REASON, None);
    assert_eq!(live.calls(WAKE), 1, "the closure alone leaves the wake due");
    let calls = fs::read_to_string(live.dir.join("calls")).expect("delivery trace");
    assert!(
        calls
            .lines()
            .any(|call| call == "quiet-wake|runner|spawned.0"),
        "{calls}"
    );

    let retired = Seat::new("qw-retire-request-then-seat", "", UNKNOWN);
    // Keep an observed pane to exercise the journal cancellation boundary.
    retired.add_pane("spawned.0", "runner");
    retired.routed_bound(0, BOUND, REASON, "spawned.0", "runner");
    retired.append(&closure);
    // The writer's ordinary retire follows the routed request closure and
    // names the slot without a session key.
    retired.append(&format!(
        r#"{{"ts":"{at}","actor":"lead","action":"retire","target":"runner","target_slot":"spawned.0","summary":"seat retired"}}"#
    ));
    retired.cycle(&mut Carry::new(), BOUND);
    assert!(
        retired.receipts("runner").is_empty(),
        "retire ends the bound"
    );
    assert_eq!(retired.calls(WAKE), 0);
}

// Frozen stalebusy spec. Append this fragment byte-identically to this module.
const STALEBUSY_SPEC_BOUND: i64 = 120;
const STALEBUSY_SPEC_BLANK: &str =
    include_str!("../../../tests/fixtures/harness-state/codex-busy-280x40.txt");
const STALEBUSY_SPEC_STREAM: &str =
    include_str!("../../../tests/fixtures/harness-state/codex-stream-ruled-0.174.0-80w.txt");
const STALEBUSY_SPEC_WAIT: &str =
    include_str!("../../../tests/fixtures/harness-state/codex-service-wait-0.170.0-80w.txt");
const STALEBUSY_SPEC_WORKING: &str = "• Working (5m 03s • esc to interrupt)";
const STALEBUSY_SPEC_ADVANCED: &str = "• Working (7m 03s • esc to interrupt)";

fn stalebusy_cycle_is(seat: &Seat, carry: &mut Carry, at: i64, expected: &str) {
    let diagnostics = seat.cycle(carry, at);
    let observed = seat
        .rig
        .option("-p", &seat.rig.pane, crate::theme::OBSERVED_OPTION);
    assert_eq!(
        observed,
        expected,
        "published state at +{at}s, pane state {}, diagnostics {diagnostics}",
        seat.verdict()
    );
}

fn stalebusy_settled_seat(tag: &str, tool: &'static str, frame: &str, observed: &str) -> Seat {
    let seat = Seat::new(tag, tool, frame);
    // The first publication can install status rows and resize the pane.
    // Let it finish before taking the initial capture with a fresh carry.
    stalebusy_cycle_is(&seat, &mut Carry::new(), 0, observed);
    seat
}

// Repaint exactly one visible row through the fixture's private terminal.
// Respawning the pane here would also move the process identity and would not
// prove that a new capture alone recovers the existing seat.
fn stalebusy_repaint(seat: &Seat, from: &str, to: &str) {
    use std::io::Write as _;

    let pane = &seat.rig.pane;
    let before = seat.capture();
    assert_eq!(before.matches(from).count(), 1, "unique original row");
    let screen = seat.rig.must(&["capture-pane", "-p", "-t", pane]);
    let row = screen
        .lines()
        .position(|line| line.trim_end() == from)
        .expect("original row in the viewport")
        + 1;
    let tty = seat
        .rig
        .must(&["display-message", "-p", "-t", pane, "#{pane_tty}"]);
    let mut output = fs::OpenOptions::new()
        .write(true)
        .open(tty.trim())
        .expect("private pane terminal");
    write!(output, "\x1b7\x1b[{row};1H\x1b[2K{to}\x1b8").expect("repaint one row");
    let expected = before.replacen(from, to, 1);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let captured = seat.capture();
        if captured == expected {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "only the requested row may change, expected {expected:?}, captured {captured:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn stalebusy_counted_row_decays_and_recovers(tag: &str, frame: &str, row: &str, next: &str) {
    let mut seat = stalebusy_settled_seat(tag, "codex", frame, "busy");
    seat.knobs.stale_secs = 1;
    let mut carry = Carry::new();
    let original = seat.capture();
    for at in [0, 60, STALEBUSY_SPEC_BOUND - 1] {
        stalebusy_cycle_is(&seat, &mut carry, at, "busy");
        assert_eq!(seat.capture(), original);
    }
    for at in [STALEBUSY_SPEC_BOUND, STALEBUSY_SPEC_BOUND + 60] {
        stalebusy_cycle_is(&seat, &mut carry, at, "unknown");
        assert_eq!(seat.capture(), original);
    }
    assert!(
        seat.verdict().ends_with(" unknown"),
        "unchanged Unknown and an inactive journal have the ordinary Stale presentation: {}",
        seat.verdict()
    );
    stalebusy_repaint(&seat, row, next);
    let resumed = STALEBUSY_SPEC_BOUND + 61;
    stalebusy_cycle_is(&seat, &mut carry, resumed, "busy");
    stalebusy_cycle_is(
        &seat,
        &mut carry,
        resumed + STALEBUSY_SPEC_BOUND - 1,
        "busy",
    );
    stalebusy_cycle_is(&seat, &mut carry, resumed + STALEBUSY_SPEC_BOUND, "unknown");
}

#[test]
fn stalebusy_blank_row_decays_and_recovers() {
    stalebusy_counted_row_decays_and_recovers(
        "sb-blank",
        STALEBUSY_SPEC_BLANK,
        STALEBUSY_SPEC_WORKING,
        STALEBUSY_SPEC_ADVANCED,
    );
}

#[test]
fn stalebusy_ruled_row_decays_and_recovers() {
    // Reuse the measured ruled composer and replace the streaming signal with
    // the measured reasoning status form over that composer.
    let row = "• Looking at the code. (4s • esc to interrupt)";
    let next = "• Looking at the code. (3m 05s • esc to interrupt)";
    let mut frame = STALEBUSY_SPEC_STREAM.replace(
        "← for agents · esc to interrupt",
        "← for agents · ? for shortcuts",
    );
    let first_rule = frame.find('─').expect("measured ruled composer");
    frame.insert_str(first_rule, &format!("{row}\n"));
    stalebusy_counted_row_decays_and_recovers("sb-ruled", &frame, row, next);
}

#[test]
fn stalebusy_advancing_counter_stays_busy() {
    let seat = stalebusy_settled_seat("sb-advance", "codex", STALEBUSY_SPEC_BLANK, "busy");
    let mut carry = Carry::new();
    stalebusy_cycle_is(&seat, &mut carry, 0, "busy");
    stalebusy_repaint(&seat, STALEBUSY_SPEC_WORKING, STALEBUSY_SPEC_ADVANCED);
    stalebusy_cycle_is(&seat, &mut carry, STALEBUSY_SPEC_BOUND, "busy");
    stalebusy_repaint(
        &seat,
        STALEBUSY_SPEC_ADVANCED,
        "• Working (9m 03s • esc to interrupt)",
    );
    stalebusy_cycle_is(&seat, &mut carry, 2 * STALEBUSY_SPEC_BOUND, "busy");
}

#[test]
fn stalebusy_changed_frame_with_frozen_counter_stays_busy() {
    let alpha = "  └ Marked lead working: alpha";
    let bravo = "  └ Marked lead working: bravo";
    let frame = STALEBUSY_SPEC_BLANK.replace("[redacted live transcript]", alpha);
    let seat = stalebusy_settled_seat("sb-other", "codex", &frame, "busy");
    let before = seat.capture();
    let mut carry = Carry::new();
    stalebusy_cycle_is(&seat, &mut carry, 0, "busy");
    stalebusy_repaint(&seat, alpha, bravo);
    let after = seat.capture();
    assert_ne!(before, after);
    assert_eq!(
        crate::watchdog::quiet_hash(&before),
        crate::watchdog::quiet_hash(&after),
        "the rendered state echo changes the capture but the legacy motion filter removes it"
    );
    stalebusy_cycle_is(&seat, &mut carry, STALEBUSY_SPEC_BOUND, "busy");
    stalebusy_cycle_is(&seat, &mut carry, 2 * STALEBUSY_SPEC_BOUND, "unknown");
}

#[test]
fn stalebusy_suspension_does_not_spend_the_awake_bound() {
    let mut seat = stalebusy_settled_seat("sb-sleep", "codex", STALEBUSY_SPEC_BLANK, "busy");
    let slept = 600;
    let sleep_duration = Duration::from_secs(u64::try_from(slept).expect("positive sleep"));
    seat.mono += sleep_duration;
    let mut carry = Carry::new();
    stalebusy_cycle_is(&seat, &mut carry, 0, "busy");

    // Replay the persisted wake record on the synthetic wall clock. The real
    // journal writer timestamps its own record independently of run_with_clock.
    let wake = Timestamp::from_epoch(origin() + slept + 1);
    seat.append(&format!(
        r#"{{"ts":"{wake}","actor":"watchdog","action":"host-suspended","summary":"suspended {slept}s: wall clock +601s, monotonic clock +1s"}}"#
    ));
    seat.mono -= sleep_duration;
    stalebusy_cycle_is(&seat, &mut carry, slept + 1, "busy");
    stalebusy_cycle_is(&seat, &mut carry, slept + STALEBUSY_SPEC_BOUND - 1, "busy");
    stalebusy_cycle_is(&seat, &mut carry, slept + STALEBUSY_SPEC_BOUND, "unknown");
}

#[test]
fn stalebusy_only_codex_counted_row_busy_can_decay() {
    for (tag, tool, frame, observed) in [
        ("sb-stream", "codex", STALEBUSY_SPEC_STREAM, "busy"),
        (
            "sb-service",
            "codex",
            STALEBUSY_SPEC_WAIT,
            "codex-service-wait",
        ),
        ("sb-claude", "claude", BUSY, "busy"),
    ] {
        let seat = stalebusy_settled_seat(tag, tool, frame, observed);
        let mut carry = Carry::new();
        let original = seat.capture();
        for at in [0, STALEBUSY_SPEC_BOUND, 2 * STALEBUSY_SPEC_BOUND] {
            stalebusy_cycle_is(&seat, &mut carry, at, observed);
            assert_eq!(seat.capture(), original);
        }
    }
}

// Frozen reseatfrozen acceptance R2. An actual process in a private pane is
// the independent source of the launch-start observation.
const FROZEN_RESEAT_LAUNCH: &str = "33333333-3333-4333-8333-333333333333";

fn frozen_reseat_redraw(seat: &Seat) -> String {
    let codex = seat.rig.path("codex");
    if !codex.exists() {
        fs::copy("/usr/bin/perl", &codex).expect("fixture harness");
    }
    seat.draw(
        STALEBUSY_SPEC_BLANK,
        &format!("'{}' -e 'sleep 600'", codex.display()),
        "codex",
    );
    seat.rig.must(&["clear-history", "-t", &seat.rig.pane]);
    seat.rig
        .must(&["display-message", "-p", "-t", &seat.rig.pane, "#{pane_pid}"])
        .trim()
        .to_owned()
}

fn frozen_reseat_seat(tag: &str) -> (Seat, String) {
    let mut seat = Seat::new(tag, "codex", STALEBUSY_SPEC_BLANK);
    seat.launch = Some(FROZEN_RESEAT_LAUNCH);
    let pid = frozen_reseat_redraw(&seat);
    stalebusy_cycle_is(&seat, &mut Carry::new(), 0, "busy");
    (seat, pid)
}

fn frozen_reseat_option(seat: &Seat) -> String {
    seat.rig.option("-p", &seat.rig.pane, "@ae_frozen")
}

#[test]
fn reseatfrozen_watchdog_witness_tracks_only_the_current_decayed_frame() {
    let (seat, pid) = frozen_reseat_seat("frwitness");
    let mut carry = Carry::new();
    let before = seat.capture();
    for at in [0, STALEBUSY_SPEC_BOUND - 1] {
        stalebusy_cycle_is(&seat, &mut carry, at, "busy");
        assert!(frozen_reseat_option(&seat).is_empty());
    }
    let digest = before.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    for at in [STALEBUSY_SPEC_BOUND, STALEBUSY_SPEC_BOUND + 60] {
        stalebusy_cycle_is(&seat, &mut carry, at, "unknown");
        assert_eq!(seat.capture(), before);
        assert_eq!(
            frozen_reseat_option(&seat),
            format!(
                "frozen1 {} main:{FROZEN_RESEAT_LAUNCH}:{pid} {digest:016x} {}",
                seat.rig.pane,
                origin() + at
            ),
            "published witness at +{at}s"
        );
    }
    stalebusy_repaint(&seat, STALEBUSY_SPEC_WORKING, STALEBUSY_SPEC_ADVANCED);
    stalebusy_cycle_is(&seat, &mut carry, STALEBUSY_SPEC_BOUND + 61, "busy");
    assert!(
        frozen_reseat_option(&seat).is_empty(),
        "a fresh live counter retracts the witness"
    );
}

#[test]
fn reseatfrozen_watchdog_does_not_spend_a_previous_starts_history() {
    let (seat, old_pid) = frozen_reseat_seat("frrestart");
    let mut carry = Carry::new();
    let before = seat.capture();
    stalebusy_cycle_is(&seat, &mut carry, 0, "busy");
    stalebusy_cycle_is(&seat, &mut carry, STALEBUSY_SPEC_BOUND, "unknown");

    // There is no intervening watchdog cycle. The pane, launch token and all
    // captured screen bytes survive; only the live harness start changes.
    let new_pid = frozen_reseat_redraw(&seat);
    assert_ne!(old_pid, new_pid);
    assert_eq!(seat.capture(), before, "identical screen after relaunch");
    let restarted = STALEBUSY_SPEC_BOUND + 1;
    stalebusy_cycle_is(&seat, &mut carry, restarted, "busy");
    assert!(frozen_reseat_option(&seat).is_empty());
    stalebusy_cycle_is(
        &seat,
        &mut carry,
        restarted + STALEBUSY_SPEC_BOUND - 1,
        "busy",
    );
    stalebusy_cycle_is(
        &seat,
        &mut carry,
        restarted + STALEBUSY_SPEC_BOUND,
        "unknown",
    );
    assert!(frozen_reseat_option(&seat).contains(&format!(":{new_pid} ")));
}

#[test]
fn reseatfrozen_watchdog_does_not_publish_a_witness_without_a_live_start() {
    let seat = stalebusy_settled_seat("frunproven", "codex", STALEBUSY_SPEC_BLANK, "busy");
    let mut carry = Carry::new();
    stalebusy_cycle_is(&seat, &mut carry, 0, "busy");
    stalebusy_cycle_is(&seat, &mut carry, STALEBUSY_SPEC_BOUND, "unknown");
    assert!(frozen_reseat_option(&seat).is_empty());
}

#[path = "orchtimer_spec.rs"]
mod orchtimer_spec;
