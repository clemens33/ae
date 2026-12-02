//! Driver regressions for the settle-held quiet wake (quietwork batch 1
//! review): a release judges the seat as it is at release, writes one named
//! record when a condition holds it, and owns that cycle's nudge slot. The
//! fixture is the real cycle on a private tmux server, as in `quietwork_spec`.

#![allow(
    clippy::disallowed_methods,
    reason = "regression fixtures create and inspect only their private session directory"
)]

use super::{Carry, Cycle, Knobs, PendingCycle, SendHelper, flush_cycle, read_events};
use crate::events::Event;
use crate::meta::Meta;
use crate::time::Timestamp;
use crate::transport::quietwd_spec::Rig;
use crate::watchdog::CycleClock;
use crate::watchdog::quietbound::{DUE_ACTION, HELD_ACTION, WAKE_ACTION};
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
