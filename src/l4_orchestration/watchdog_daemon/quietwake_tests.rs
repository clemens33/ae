//! Driver regressions for the settle-held quiet wake (quietwork batch 1
//! review): a release judges the seat as it is at release, writes one named
//! record when a condition holds it, and owns that cycle's nudge slot. The
//! fixture is the real cycle on a private tmux server, as in `quietwork_spec`.

#![allow(
    clippy::disallowed_methods,
    reason = "regression fixtures create and inspect only their private session directory"
)]

use super::quietwake::{Hold, hold_of};
use super::{
    Carry, Cycle, HarnessObservation, Knobs, Observation, PaneState, PendingCycle, SendHelper,
    Verdict, flush_cycle, read_events,
};
use crate::events::Event;
use crate::harness_state::HarnessState;
use crate::meta::Meta;
use crate::procs::Descendancy;
use crate::time::Timestamp;
use crate::transport::quietwd_spec::Rig;
use crate::watchdog::CycleClock;
use crate::watchdog::quietbound::{DUE_ACTION, HELD_ACTION, WAKE_ACTION};
use crate::watchdog::{DoneProgress, Throttle, WaitProgress};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const REASON: &str = "hp gate log .local/quietwork/lane.log";
const SID: &str = "11111111-1111-4111-8111-111111111111";
const BOUND: i64 = 5_400;
const IDLE: &str = include_str!("../../../tests/fixtures/harness-state/claude-idle-167x40.txt");
const PROMPT: &str = include_str!("../../../tests/fixtures/agy-composer/agy-trust-modal-frame.txt");
const UNKNOWN: &str = "fixture frame without a measured composer";

fn origin() -> i64 {
    Timestamp::parse("2026-08-26T12:00:00Z")
        .expect("fixture epoch")
        .epoch()
}

/// The seat's own routed `working --until` declaration with `reason`, due at
/// [`BOUND`].
fn bound_line(reason: &str) -> String {
    let at = Timestamp::from_epoch(origin());
    let until = Timestamp::from_epoch(origin() + BOUND);
    format!(
        "{{\"ts\":\"{at}\",\"actor\":\"lead\",\"action\":\"state\",\"ref\":\"working\",\"summary\":\"{reason}\",\"quiet_until\":\"{until}\",\"actor_slot\":\"main\",\"actor_session\":\"current\",\"actor_session_id\":\"{SID}\"}}\n"
    )
}

struct Seat {
    rig: Rig,
    dir: PathBuf,
    mono: Instant,
    knobs: Knobs,
    bin: &'static str,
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
        };
        fs::write(
            seat.dir.join(crate::store::META),
            format!(
                "schema=2\nmode=local\nsession=current\nsession_id={SID}\nseat.main=lead\nagent_bin.main={bin}\n"
            ),
        )
        .expect("private session meta");
        seat.frame(frame);
        let probe = seat.dir.join("send");
        fs::write(
            &probe,
            "#!/bin/sh\nset -eu\ncd -- \"${0%/*}\"\nprintf '%s|%s\\n' \"$_AE_EVENT_ACTION\" \"$1\" >> calls\nexit 0\n",
        )
        .expect("owned delivery probe");
        fs::set_permissions(probe, fs::Permissions::from_mode(0o700)).expect("executable probe");
        seat
    }

    fn frame(&self, text: &str) {
        let file = self.rig.path("frame");
        let text = text.trim_end();
        fs::write(&file, format!("{text}\n")).expect("private frame");
        let marker: String = text
            .lines()
            .find(|line| !line.trim().is_empty())
            .expect("frame marker")
            .trim()
            .chars()
            .take(32)
            .collect();
        let quoted = file.to_string_lossy().replace('\'', "'\\''");
        let command = format!("cat '{quoted}'; exec sleep 600");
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
            let shown = crate::transport::capture_pane(&self.rig.server, &self.rig.pane)
                .expect("owned pane capture");
            let command = self.rig.must(&[
                "display-message",
                "-p",
                "-t",
                &self.rig.pane,
                "#{pane_current_command}",
            ]);
            if command.trim() == "sleep" && shown.contains(&marker) {
                break;
            }
            assert!(Instant::now() < until, "frame did not draw: {shown}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn calls(&self, action: &str) -> usize {
        fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with(&format!("{action}|")))
            .count()
    }

    fn records(&self, action: &str) -> Vec<Event> {
        read_events(&self.dir)
            .into_iter()
            .filter(|e| e.action == action && e.target.as_deref() == Some("lead"))
            .collect()
    }

    fn bound(&self) {
        crate::store::open(&self.dir)
            .append_event(&bound_line(REASON))
            .expect("real journal append");
    }

    fn cycle(&self, carry: &mut Carry, offset: i64) {
        self.cycle_then(carry, offset, || {});
    }

    fn cycle_then(&self, carry: &mut Carry, offset: i64, after_snapshot: impl FnOnce()) {
        self.cycle_as(carry, offset, "lead", after_snapshot);
    }

    /// One cycle of the ORCHESTRATOR session (`meta_agent`), its schedule read
    /// from `config` in the zone +0000; its stderr.
    fn orchestrator_cycle(
        &self,
        carry: &mut Carry,
        offset: i64,
        config: &std::path::Path,
    ) -> String {
        let meta = format!(
            "schema=2\nsession=current\nseat.main=lead\nagent_bin.main={}\n",
            self.bin
        );
        let helper = SendHelper::for_session(&self.dir);
        let cycle = Cycle {
            knobs: self.knobs,
            meta_dir: &self.dir,
            helper: &helper,
            server: &self.rig.server,
            session: "current",
            goal: None,
            roster: Meta::parse(&meta).roster().to_vec(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: true,
            launch_ids: Vec::new(),
            started: None,
            settled: None,
        };
        let clock = CycleClock {
            wall: origin() + offset,
            mono: self.mono + Duration::from_secs(u64::try_from(offset).expect("offset")),
        };
        carry.pending = PendingCycle::new(crate::transport::observe_session_identity(
            &self.rig.server,
            "current",
        ));
        let mut err = Vec::new();
        cycle
            .run_with_wake_inputs(carry, clock, config, Some("+0000"), &mut err)
            .expect("real private orchestrator cycle");
        flush_cycle(&self.rig.server, carry);
        String::from_utf8_lossy(&err).into_owned()
    }

    /// One cycle whose roster names `agent` at the slot `main`; its stderr.
    fn cycle_as(
        &self,
        carry: &mut Carry,
        offset: i64,
        agent: &str,
        after_snapshot: impl FnOnce(),
    ) -> String {
        let meta = format!(
            "schema=2\nsession=current\nseat.main={agent}\nagent_bin.main={}\n",
            self.bin
        );
        let helper = SendHelper::for_session(&self.dir);
        let cycle = Cycle {
            knobs: self.knobs,
            meta_dir: &self.dir,
            helper: &helper,
            server: &self.rig.server,
            session: "current",
            goal: None,
            roster: Meta::parse(&meta).roster().to_vec(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: false,
            launch_ids: Vec::new(),
            started: None,
            settled: None,
        };
        let clock = CycleClock {
            wall: origin() + offset,
            mono: self.mono + Duration::from_secs(u64::try_from(offset).expect("offset")),
        };
        carry.pending = PendingCycle::new(crate::transport::observe_session_identity(
            &self.rig.server,
            "current",
        ));
        let mut err = Vec::new();
        cycle
            .run_with_clock(carry, clock, after_snapshot, &mut err)
            .expect("real private watchdog cycle");
        flush_cycle(&self.rig.server, carry);
        String::from_utf8_lossy(&err).into_owned()
    }
}

#[test]
fn a_hold_drawn_after_the_settle_booked_refuses_the_release_on_the_record() {
    let seat = Seat::new("qwr-hold", "agy", UNKNOWN);
    seat.bound();
    let mut carry = Carry::new();
    carry.settle = 2;
    seat.cycle(&mut carry, BOUND);
    assert_eq!(seat.records(DUE_ACTION).len(), 1, "clear receipt booked");
    assert!(
        seat.records(DUE_ACTION)[0]
            .summary
            .as_deref()
            .is_some_and(|s| !s.contains("not pasted")),
        "the pane was clear when the receipt was booked"
    );
    assert_eq!(seat.calls(WAKE_ACTION), 0, "settle holds the paste");
    seat.frame(PROMPT);
    seat.cycle(&mut carry, BOUND + 1);
    assert_eq!(
        seat.calls(WAKE_ACTION),
        0,
        "a prompt drawn since holds the wake"
    );
    let held = seat.records(HELD_ACTION);
    assert_eq!(held.len(), 1, "one named record spends the held wake");
    let summary = held[0].summary.as_deref().unwrap_or_default();
    assert!(
        summary.contains("prompt") && summary.contains(REASON),
        "{summary}"
    );
    seat.frame(UNKNOWN);
    seat.cycle(&mut carry, BOUND + 2);
    assert_eq!(seat.calls(WAKE_ACTION), 0, "nothing retries the spent wake");
    assert_eq!(seat.records(HELD_ACTION).len(), 1);
    assert_eq!(seat.records(DUE_ACTION).len(), 1);
}

#[test]
fn a_released_wake_owns_the_nudge_slot_of_an_idle_pane() {
    let seat = Seat::new("qwr-nudge", "claude", IDLE);
    seat.bound();
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    carry.settle = 2;
    seat.cycle(&mut carry, BOUND);
    assert_eq!(seat.records(DUE_ACTION).len(), 1);
    assert_eq!(seat.calls(WAKE_ACTION), 0, "settle holds the paste");
    seat.cycle(&mut carry, BOUND + 1);
    assert_eq!(
        seat.calls(WAKE_ACTION),
        1,
        "the free cycle releases the wake"
    );
    assert_eq!(
        seat.calls("nudge"),
        0,
        "the release takes the idle nudge slot of its cycle"
    );
    seat.cycle(&mut carry, BOUND + 2);
    assert_eq!(seat.calls(WAKE_ACTION), 1);
    assert_eq!(
        seat.calls("nudge"),
        0,
        "the delivered wake re-armed the idle cadence"
    );
    seat.cycle(&mut carry, BOUND + 1 + 300);
    assert_eq!(seat.calls(WAKE_ACTION), 1);
    assert_eq!(
        seat.calls("nudge"),
        1,
        "ordinary nudging resumes after the fresh cadence"
    );
}

/// An owed wake belongs to its seat, slot AND agent: when the roster names
/// another agent at the slot before the release, with no spawn or retire on
/// the record, the free cycle pastes no wake into that agent's pane.
#[test]
fn an_owed_wake_is_not_released_to_another_agent_at_its_slot() {
    let seat = Seat::new("qwr-reseat", "claude", IDLE);
    seat.bound();
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    carry.settle = 2;
    seat.cycle(&mut carry, BOUND);
    assert_eq!(seat.records(DUE_ACTION).len(), 1);
    assert_eq!(seat.calls(WAKE_ACTION), 0, "settle holds the paste");
    seat.rig.must(&[
        "set-option",
        "-p",
        "-t",
        &seat.rig.pane,
        "@ae_agent",
        "other",
    ]);
    seat.cycle_as(&mut carry, BOUND + 1, "other", || {});
    assert_eq!(
        seat.calls(WAKE_ACTION),
        0,
        "the owed wake of lead is not pasted at the slot another agent holds"
    );
}

/// The missing-pane half of the same rule: when the roster names another
/// agent at the slot and that seat has no pane, the owed wake of the old
/// agent is not written as a held record of the new seat's absence.
#[test]
fn an_owed_wake_is_not_held_as_missing_for_another_agent_at_its_slot() {
    let seat = Seat::new("qwr-reseat-gone", "claude", IDLE);
    seat.bound();
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    carry.settle = 2;
    seat.cycle(&mut carry, BOUND);
    assert_eq!(seat.records(DUE_ACTION).len(), 1);
    assert_eq!(seat.calls(WAKE_ACTION), 0, "settle holds the paste");
    seat.rig
        .must(&["split-window", "-d", "-t", &seat.rig.pane, "exec sleep 600"]);
    seat.rig.must(&["kill-pane", "-t", &seat.rig.pane]);
    seat.cycle_as(&mut carry, BOUND + 1, "other", || {});
    assert_eq!(seat.calls(WAKE_ACTION), 0);
    assert_eq!(
        seat.records(HELD_ACTION).len(),
        0,
        "the owed wake of lead is not judged by the seat another agent holds"
    );
}

/// A declaration rewritten in place before the release keeps the position
/// of its receipt but not its reason: the owed wake names a declaration that
/// no longer stands, so the free cycle pastes nothing.
#[test]
fn a_declaration_rewritten_before_the_release_releases_nothing() {
    let seat = Seat::new("qwr-rewrite-owed", "claude", IDLE);
    seat.bound();
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    carry.settle = 2;
    seat.cycle(&mut carry, BOUND);
    assert_eq!(seat.records(DUE_ACTION).len(), 1);
    assert_eq!(seat.calls(WAKE_ACTION), 0, "settle holds the paste");
    let journal = seat.dir.join(crate::store::EVENTS);
    let before = fs::read_to_string(&journal).expect("real journal");
    let (first, rest) = before.split_once('\n').expect("the declaration line");
    assert!(first.contains(REASON), "{first}");
    let other = bound_line("another job log .local/other/run.log");
    fs::write(&journal, format!("{other}{rest}")).expect("rewrite the declaration in place");
    seat.cycle(&mut carry, BOUND + 1);
    assert_eq!(
        seat.calls(WAKE_ACTION),
        0,
        "the owed wake names a declaration that no longer stands"
    );
}

/// The one wake attempt reports a refusal on stderr, and only a refusal.
#[test]
fn only_a_refused_wake_reports_its_refusal() {
    let refusal = "ae: watchdog: quiet wake of lead refused; its receipt spent the one attempt";
    let seat = Seat::new("qwr-delivered", "claude", IDLE);
    seat.bound();
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    let err = seat.cycle_as(&mut carry, BOUND, "lead", || {});
    assert_eq!(seat.calls(WAKE_ACTION), 1, "the one wake is delivered");
    assert!(!err.contains(refusal), "{err}");

    let refused = Seat::new("qwr-refused", "claude", IDLE);
    let probe = refused.dir.join("send");
    fs::remove_file(&probe).expect("owned delivery probe");
    fs::write(
        &probe,
        "#!/bin/sh\nset -eu\ncd -- \"${0%/*}\"\nprintf '%s|%s\\n' \"$_AE_EVENT_ACTION\" \"$1\" >> calls\nexit 1\n",
    )
    .expect("owned refusing probe");
    fs::set_permissions(probe, fs::Permissions::from_mode(0o700)).expect("executable probe");
    refused.bound();
    let mut later = Carry::new();
    refused.cycle(&mut later, 0);
    let refused_err = refused.cycle_as(&mut later, BOUND, "lead", || {});
    assert_eq!(refused.calls(WAKE_ACTION), 1, "the one attempt");
    assert!(refused_err.contains(refusal), "{refused_err}");
}

/// A delivered wake restarts the idle clock: an already-idle pane under a
/// multi-hour bound gets no ordinary nudge in the next cycle, and the first
/// one only a whole cadence after the wake.
#[test]
fn a_delivered_wake_re_arms_the_idle_cadence_of_an_idle_pane() {
    let seat = Seat::new("qwr-rearm", "claude", IDLE);
    seat.bound();
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0);
    seat.cycle(&mut carry, 600);
    assert_eq!(seat.calls("nudge"), 0, "the bound withholds the nudge");
    seat.cycle(&mut carry, BOUND);
    assert_eq!(seat.calls(WAKE_ACTION), 1, "the one wake at the bound");
    assert_eq!(seat.calls("nudge"), 0, "the wake owns the nudge slot");
    seat.cycle(&mut carry, BOUND + 60);
    assert_eq!(seat.calls("nudge"), 0, "the cadence restarted at the wake");
    seat.cycle(&mut carry, BOUND + 299);
    assert_eq!(seat.calls("nudge"), 0, "one second short of the cadence");
    seat.cycle(&mut carry, BOUND + 301);
    assert_eq!(seat.calls("nudge"), 1, "the cadence after the wake nudges");
    assert_eq!(seat.calls(WAKE_ACTION), 1);
}

/// A journal rewritten in place after the cycle's snapshot, with another
/// declaration at the same position, authorizes no receipt for the old one:
/// the lock-held recheck compares ts, deadline and reason, not the position
/// alone. The next cycle books the declaration that stands, by its reason.
#[test]
fn a_declaration_replaced_at_the_same_index_after_the_snapshot_books_nothing() {
    let seat = Seat::new("qwr-replace", "agy", UNKNOWN);
    seat.bound();
    let mut carry = Carry::new();
    let journal = seat.dir.join(crate::store::EVENTS);
    let other = "another job log .local/other/run.log";
    seat.cycle_then(&mut carry, BOUND, || {
        fs::write(&journal, bound_line(other)).expect("rewrite the journal in place");
    });
    assert!(
        seat.records(DUE_ACTION).is_empty(),
        "the old witness is gone"
    );
    assert_eq!(seat.calls(WAKE_ACTION), 0, "no paste without a receipt");
    seat.cycle(&mut carry, BOUND + 60);
    let due = seat.records(DUE_ACTION);
    assert_eq!(due.len(), 1, "the standing declaration is due");
    let summary = due[0].summary.as_deref().unwrap_or_default();
    assert!(
        summary.contains(other) && !summary.contains(REASON),
        "{summary}"
    );
    assert_eq!(seat.calls(WAKE_ACTION), 1);
}

/// A clear receipt rewritten in place into a named refusal, at the same
/// position, before the settle releases its wake: the receipt now says the
/// wake was spent, so the release pastes nothing and writes nothing.
#[test]
fn a_receipt_rewritten_into_a_refusal_at_the_same_index_releases_nothing() {
    let seat = Seat::new("qwr-receipt", "agy", UNKNOWN);
    seat.bound();
    let mut carry = Carry::new();
    carry.settle = 2;
    seat.cycle(&mut carry, BOUND);
    let due = seat.records(DUE_ACTION);
    assert_eq!(due.len(), 1, "clear receipt booked");
    let clear = due[0].summary.clone().unwrap_or_default();
    assert!(!clear.contains("not pasted"), "{clear}");
    let journal = seat.dir.join(crate::store::EVENTS);
    let text = fs::read_to_string(&journal).expect("real journal");
    let refused = format!("{clear}; not pasted: busy");
    let edited = text.replacen(&format!("\"{clear}\""), &format!("\"{refused}\""), 1);
    assert_ne!(edited, text, "the receipt summary was rewritten");
    fs::write(&journal, edited).expect("rewrite the journal in place");
    let due = seat.records(DUE_ACTION);
    assert_eq!(due.len(), 1, "same index, same receipt count");
    assert_eq!(due[0].summary.as_deref(), Some(refused.as_str()));
    seat.cycle(&mut carry, BOUND + 1);
    assert_eq!(
        seat.calls(WAKE_ACTION),
        0,
        "a refused receipt spent the wake"
    );
    assert!(seat.records(HELD_ACTION).is_empty(), "nothing is owed");
    seat.cycle(&mut carry, BOUND + 2);
    assert_eq!(seat.calls(WAKE_ACTION), 0);
    assert_eq!(seat.records(DUE_ACTION).len(), 1);
}

#[test]
fn a_pane_gone_before_the_release_is_refused_as_missing_on_the_record() {
    let seat = Seat::new("qwr-missing", "", UNKNOWN);
    seat.bound();
    let mut carry = Carry::new();
    carry.settle = 2;
    seat.cycle(&mut carry, BOUND);
    assert_eq!(seat.records(DUE_ACTION).len(), 1);
    seat.rig
        .must(&["split-window", "-d", "-t", &seat.rig.pane, "exec sleep 600"]);
    seat.rig.must(&["kill-pane", "-t", &seat.rig.pane]);
    seat.cycle(&mut carry, BOUND + 1);
    assert_eq!(seat.calls(WAKE_ACTION), 0);
    let held = seat.records(HELD_ACTION);
    assert_eq!(
        held.len(),
        1,
        "the owed wake of a gone pane is on the record"
    );
    assert!(
        held[0]
            .summary
            .as_deref()
            .is_some_and(|s| s.contains("missing")),
        "{held:?}"
    );
}

/// A clear, idle observation: no fact holds a due wake.
fn clear() -> Observation {
    Observation {
        now_epoch: origin(),
        hash: 7,
        harness: HarnessObservation {
            frame: HarnessState::Idle,
            human_draft: false,
            durable_stale: false,
            declaration: None,
        },
        identity: 1,
        is_dead: false,
        throttle: None,
        limit_notice: None,
        limit_reset: None,
        limit_woke_journal: None,
        limit_probed: None,
        limit_started: None,
        limit_menu: false,
        auto_continue: false,
        capture_ok: true,
        human_prompt: None,
        throttle_quota: None,
        quiet: None,
        ended_wait: None,
        done_progress: DoneProgress::None,
        wait_progress: WaitProgress::None,
        wait_rung: 0,
        wait_ends_elsewhere: false,
        target_moved: None,
        descendancy: Descendancy::Present,
        launch_attempt: crate::tmux::Evidence::Silent,
        outstanding_alert: None,
        unreachable: false,
        failed_elsewhere: false,
        prompt_named: false,
        start: None,
        last_actor_event_age_secs: 10_000,
        declared_age_secs: 0,
        suspended: crate::watchdog::Suspensions::default(),
        sweep: None,
        own_work: crate::session::OwnWork::default(),
        auto_in_flight: None,
        auto_deadline: None,
    }
}

/// Each captured fact, latch or verdict ALONE holds the due wake with its
/// own condition; none of them needs a second one to agree.
#[test]
fn each_hold_fact_alone_holds_the_wake() {
    let calm = PaneState::default();
    assert_eq!(hold_of(&clear(), Verdict::Idle, &calm), None);
    let dead = Observation {
        is_dead: true,
        ..clear()
    };
    let latched = PaneState {
        dead_latched: true,
        ..PaneState::default()
    };
    let limit_since = PaneState {
        limit_since: Some(origin()),
        ..PaneState::default()
    };
    let reached = Observation {
        throttle: Some(Throttle::LimitReached),
        ..clear()
    };
    let throttled = Observation {
        throttle: Some(Throttle::Throttled),
        ..clear()
    };
    let blind = Observation {
        capture_ok: false,
        ..clear()
    };
    let mut busy = clear();
    busy.harness.frame = HarnessState::Busy;
    for (seen, verdict, next, want) in [
        (&dead, Verdict::Idle, &calm, Hold::Dead),
        (&clear(), Verdict::Idle, &latched, Hold::Dead),
        (&clear(), Verdict::Dead, &calm, Hold::Dead),
        (&clear(), Verdict::HumanPrompt, &calm, Hold::Prompt),
        (&reached, Verdict::Idle, &calm, Hold::Limit),
        (&clear(), Verdict::Idle, &limit_since, Hold::Limit),
        (&clear(), Verdict::Limit, &calm, Hold::Limit),
        (&throttled, Verdict::Idle, &calm, Hold::Throttle),
        (&clear(), Verdict::Throttled, &calm, Hold::Throttle),
        (&blind, Verdict::Idle, &calm, Hold::Capture),
        (&busy, Verdict::Idle, &calm, Hold::Busy),
    ] {
        assert_eq!(hold_of(seen, verdict, next), Some(want), "{want:?}");
    }
}

/// A quiet wake and a due scheduled slot meet in one orchestrator cycle: the
/// quiet wake takes the cycle, and the scheduled slot waits unclaimed for the
/// next cycle instead of being spent on a pane the first paste made busy. In
/// the cycle a scheduled turn lands, nothing is pasted after it.
#[test]
fn a_quiet_wake_takes_the_cycle_and_the_scheduled_slot_waits_for_the_next() {
    use crate::watchdog::schedwake::{
        DUE_ACTION as SLOT_CLAIM, SKIP_ACTION as SLOT_SKIP, WAKE_ACTION as SLOT_WAKE,
    };
    let seat = Seat::new("qwr-sched", "claude", IDLE);
    seat.bound();
    let config = seat.rig.path("global-config");
    fs::write(
        &config,
        "[orchestrator_wake]\nrounds = daily 13:30 | Run the fleet pass.\n",
    )
    .expect("private global config");
    let mut carry = Carry::new();
    seat.orchestrator_cycle(&mut carry, BOUND, &config);
    assert_eq!(
        seat.calls(WAKE_ACTION),
        1,
        "the quiet wake is due and clear"
    );
    assert_eq!(seat.calls(SLOT_WAKE), 0, "the quiet wake took the cycle");
    assert!(seat.records(SLOT_CLAIM).is_empty(), "the slot is not spent");
    seat.orchestrator_cycle(&mut carry, BOUND + 1, &config);
    assert_eq!(seat.calls(SLOT_WAKE), 1, "the next cycle delivers the slot");
    assert_eq!(seat.records(SLOT_CLAIM).len(), 1);
    assert!(seat.records(SLOT_SKIP).is_empty());
    let calls = fs::read_to_string(seat.dir.join("calls")).unwrap_or_default();
    assert_eq!(
        calls.lines().last().and_then(|line| line.split('|').next()),
        Some(SLOT_WAKE),
        "nothing is pasted after the scheduled turn in its cycle: {calls}"
    );
}

/// The scheduled records of `seat` with `action`: each one's ref and summary.
fn slot_records(seat: &Seat, action: &str) -> Vec<(String, String)> {
    seat.records(action)
        .into_iter()
        .map(|event| {
            (
                event.reference.unwrap_or_default(),
                event.summary.unwrap_or_default(),
            )
        })
        .collect()
}

/// Three rows due in one orchestrator cycle (zone +0000, origin 12:00Z): the
/// first is delivered and the other two each keep their OWN deferral, so
/// when the window row's next slot comes due its deferred slot gets one skip
/// record. A refused row is written to the log once per daemon. The cycle a
/// scheduled turn lands in pastes no sweep nudge, which the same first cycle
/// of an orchestrator without a row does paste.
#[test]
fn every_row_keeps_its_own_deferral_and_a_landed_turn_owns_the_sweep() {
    use crate::watchdog::SWEEP_NUDGE_ACTION;
    use crate::watchdog::schedwake::{
        DUE_ACTION as SLOT_CLAIM, SKIP_ACTION as SLOT_SKIP, WAKE_ACTION as SLOT_WAKE,
    };
    let control = Seat::new("qwr-sweep", "claude", IDLE);
    let none = control.rig.path("global-config");
    fs::write(&none, "[orchestrator_wake]\n").expect("private global config");
    control.orchestrator_cycle(&mut Carry::new(), 5_400, &none);
    assert_eq!(
        control.calls(SWEEP_NUDGE_ACTION),
        1,
        "a first orchestrator cycle books its sweep nudge"
    );

    let seat = Seat::new("qwr-rows", "claude", IDLE);
    let config = seat.rig.path("global-config");
    fs::write(
        &config,
        "[orchestrator_wake]\nfirst = daily 13:00 | One.\nwindow = every 30m 13:00-15:00 | Two.\nlate = daily 12:00 | Three.\nbad = sometimes | Four.\n",
    )
    .expect("private global config");
    let refused = "row 'bad' (line 5) refused";
    let mut carry = Carry::new();
    let err = seat.orchestrator_cycle(&mut carry, 5_400, &config);
    assert_eq!(err.matches(refused).count(), 1, "{err}");
    assert!(!err.contains("refused; its claim"), "{err}");
    assert_eq!(seat.calls(SLOT_WAKE), 1);
    assert_eq!(seat.calls(SWEEP_NUDGE_ACTION), 0, "the turn owns the sweep");
    let err = seat.orchestrator_cycle(&mut carry, 7_200, &config);
    assert!(!err.contains(refused), "warned once per daemon: {err}");
    assert_eq!(
        slot_records(&seat, SLOT_CLAIM),
        [
            (
                "first@2026-08-26T13:00".to_owned(),
                "first slot 2026-08-26T13:00 wake turn".to_owned()
            ),
            (
                "window@2026-08-26T14:00".to_owned(),
                "window slot 2026-08-26T14:00 wake turn".to_owned()
            ),
        ]
    );
    assert_eq!(
        slot_records(&seat, SLOT_SKIP),
        [(
            "window@2026-08-26T13:30".to_owned(),
            "window slot not delivered before the next one: another wake turn took the cycle"
                .to_owned()
        )]
    );
    assert_eq!(seat.calls(SLOT_WAKE), 2);
}

/// A main seat with no pane (its agent and slot are elsewhere) holds its
/// slot as missing: when the row's next slot comes due, one skip record
/// names it.
#[test]
fn a_main_seat_without_a_pane_skips_its_slot_as_missing() {
    use crate::watchdog::schedwake::{DUE_ACTION as SLOT_CLAIM, SKIP_ACTION as SLOT_SKIP};
    let seat = Seat::new("qwr-gone", "claude", IDLE);
    seat.rig.must(&[
        "set-option",
        "-p",
        "-t",
        &seat.rig.pane,
        "@ae_agent",
        "runner",
    ]);
    seat.rig.must(&[
        "set-option",
        "-p",
        "-t",
        &seat.rig.pane,
        "@ae_slot",
        "worker.9",
    ]);
    let config = seat.rig.path("global-config");
    fs::write(
        &config,
        "[orchestrator_wake]\nmorning = daily 13:00 | Brief.\n",
    )
    .expect("private global config");
    let mut carry = Carry::new();
    seat.orchestrator_cycle(&mut carry, 5_400, &config);
    assert!(slot_records(&seat, SLOT_SKIP).is_empty());
    seat.orchestrator_cycle(&mut carry, 5_400 + 86_400, &config);
    assert!(slot_records(&seat, SLOT_CLAIM).is_empty());
    assert_eq!(
        slot_records(&seat, SLOT_SKIP),
        [(
            "morning@2026-08-26T13:00".to_owned(),
            "morning slot not delivered before the next one: pane missing".to_owned()
        )]
    );
}

/// A helper refusal of a claimed slot is logged once and spends the slot:
/// nothing retries it.
#[test]
fn a_refused_scheduled_turn_is_logged_and_spends_its_slot() {
    use crate::watchdog::schedwake::{DUE_ACTION as SLOT_CLAIM, WAKE_ACTION as SLOT_WAKE};
    let seat = Seat::new("qwr-refuse", "claude", IDLE);
    fs::write(
        seat.dir.join("send"),
        "#!/bin/sh\nset -eu\ncd -- \"${0%/*}\"\nprintf '%s|%s\\n' \"$_AE_EVENT_ACTION\" \"$1\" >> calls\nexit 1\n",
    )
    .expect("refusing delivery probe");
    let config = seat.rig.path("global-config");
    fs::write(
        &config,
        "[orchestrator_wake]\nmorning = daily 13:00 | Brief.\n",
    )
    .expect("private global config");
    let mut carry = Carry::new();
    let err = seat.orchestrator_cycle(&mut carry, 5_400, &config);
    assert_eq!(
        err.matches("scheduled wake morning@2026-08-26T13:00 refused; its claim spent the slot")
            .count(),
        1,
        "{err}"
    );
    seat.orchestrator_cycle(&mut carry, 5_401, &config);
    assert_eq!(seat.calls(SLOT_WAKE), 1, "nothing retries the spent slot");
    assert_eq!(slot_records(&seat, SLOT_CLAIM).len(), 1);
}
