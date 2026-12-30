//! Frozen acceptance for owner-configured orchestrator wake turns. Drive the
//! production cycle and capture path on private tmux and a real journal.
//! Replace the clock, zone observation and external send executable only.

use super::{
    BUSY, Carry, Cycle, CycleClock, Duration, Event, IDLE, LIMIT, Meta, PROMPT, PendingCycle, Seat,
    SendHelper, THROTTLE, Timestamp, flush_cycle, fs,
};
use crate::watchdog::{Throttle, human_prompt_class, throttle_class};
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

const ZONE: Option<&str> = Some("+0530");
const DUE: &str = "scheduled-wake-due";
const SKIP: &str = "scheduled-wake-skip";
const UNKNOWN: &str = "scheduled-wake-zone-unknown";
const KNOWN: &str = "scheduled-wake-zone-known";
const ROUNDS: &str = "[orchestrator_wake]\nrounds = every 30m 08:10-09:10 | Run the fleet pass.\n";
const GRAMMAR: &str = include_str!("../../../tests/fixtures/orchestrator/wake.config");

struct WakeSeat {
    seat: Seat,
    config: PathBuf,
}

impl WakeSeat {
    fn new(tag: &str, bin: &'static str, frame: &str, config: &str) -> Self {
        let mut seat = Seat::new(tag, bin, frame);
        seat.meta_agent = true;
        seat.knobs.idle_nudge_secs = 0;
        let config_path = seat.rig.path("global-config");
        fs::write(&config_path, config).expect("private global config");
        let probe = seat.dir.join("send");
        fs::write(
            &probe,
            r#"#!/bin/sh
set -eu
cd -- "${0%/*}"
if [ "$_AE_EVENT_ACTION" = scheduled-wake ]; then
    printf '%s|%s\n' "$1" "${_AE_EXPECT_SLOT-}" >> wake-route
    printf '%s\n' "$2" >> wake-text
    printf '%s\n' "${AE_SEND_DEFER_SEC-unset}" >> wake-defer
    cat events.jsonl >> wake-before-send
fi
"#,
        )
        .expect("install private send probe");
        fs::set_permissions(probe, fs::Permissions::from_mode(0o700)).expect("executable probe");
        Self {
            seat,
            config: config_path,
        }
    }

    fn cycle(&self, carry: &mut Carry, utc: &str, zone: Option<&str>) {
        let seat = &self.seat;
        let mut meta = format!(
            "schema=2\nsession={}\nseat.main=lead\nagent_bin.main={}\n",
            seat.session, seat.bin
        );
        if seat.missing {
            meta.push_str("seat.worker.0=runner\nagent_bin.worker.0=claude\n");
        }
        let helper = SendHelper::for_session(&seat.dir);
        let cycle = Cycle {
            knobs: seat.knobs,
            meta_dir: &seat.dir,
            helper: &helper,
            server: &seat.rig.server,
            session: &seat.session,
            goal: None,
            roster: Meta::parse(&meta).roster().to_vec(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: seat.meta_agent,
            launch_ids: Vec::new(),
            started: None,
            settled: None,
        };
        let wall = Timestamp::parse(utc).expect("fixture UTC instant").epoch();
        let base = Timestamp::parse("2026-12-01T00:00:00Z")
            .expect("fixture monotonic base")
            .epoch();
        let elapsed = Duration::from_secs(u64::try_from(wall - base).expect("after fixture base"));
        let clock = CycleClock {
            wall,
            mono: seat.mono + elapsed,
        };
        carry.pending = PendingCycle::new(crate::transport::observe_session_identity(
            &seat.rig.server,
            &seat.session,
        ));
        let mut err = Vec::new();
        cycle
            .run_with_wake_inputs(carry, clock, &self.config, zone, &mut err)
            .expect("production watchdog cycle");
        flush_cycle(&seat.rig.server, carry);
    }

    fn record(&self, file: &str) -> String {
        fs::read_to_string(self.seat.dir.join(file)).unwrap_or_default()
    }

    fn actions(&self, action: &str) -> Vec<Event> {
        self.seat
            .events()
            .into_iter()
            .filter(|event| event.action == action)
            .collect()
    }

    fn slots(&self, action: &str) -> Vec<String> {
        self.actions(action)
            .into_iter()
            .map(|event| {
                assert_eq!(event.actor, "watchdog");
                assert_eq!(event.target.as_deref(), Some("lead"));
                assert_eq!(event.target_slot.value(), Some("main"));
                event.reference.expect("one row and local slot")
            })
            .collect()
    }

    fn assert_turns(&self, count: usize) {
        assert_eq!(
            self.record("wake-route"),
            "lead|main\n".repeat(count),
            "the guarded helper addresses the main seat once per delivered slot"
        );
        assert_eq!(self.record("wake-defer"), "0\n".repeat(count));
    }
}

#[test]
fn malformed_rows_leave_the_valid_neighbors_and_the_first_duplicate_in_force() {
    let wake = WakeSeat::new("ot-grammar", "claude", IDLE, GRAMMAR);
    let mut carry = Carry::new();
    wake.cycle(&mut carry, "2026-12-07T02:40:00Z", ZONE);
    wake.cycle(&mut carry, "2026-12-07T02:40:01Z", ZONE);
    wake.cycle(&mut carry, "2026-12-07T02:40:02Z", ZONE);
    wake.assert_turns(2);
    let text = wake.seat.wake_text();
    let first = "⟦ae:wake first⟧\nRun the first pass.\n";
    let last = "⟦ae:wake last⟧\nRead α | record it.\n";
    assert!(
        text == format!("{first}{last}") || text == format!("{last}{first}"),
        "{text:?}"
    );
}

#[test]
fn every_window_uses_local_start_alignment_and_excludes_its_end() {
    let wake = WakeSeat::new("ot-window", "claude", IDLE, ROUNDS);
    let mut carry = Carry::new();
    for at in [
        "2026-12-07T02:40:00Z", // 08:10 local, first slot
        "2026-12-07T03:09:59Z", // 08:39:59 local, still first
        "2026-12-07T03:10:00Z", // 08:40 local, second slot
        "2026-12-07T03:40:00Z", // 09:10 local, excluded end
        "2026-12-08T02:39:59Z", // 08:09:59 local, no new slot
        "2026-12-08T02:40:00Z", // 08:10 local, next day's first slot
    ] {
        wake.cycle(&mut carry, at, ZONE);
    }
    wake.assert_turns(3);
    assert_eq!(
        wake.slots(DUE),
        [
            "rounds@2026-12-07T08:10",
            "rounds@2026-12-07T08:40",
            "rounds@2026-12-08T08:10",
        ]
    );
}

#[test]
fn daily_uses_the_local_date_and_fires_once_at_the_named_minute() {
    let wake = WakeSeat::new(
        "ot-daily",
        "claude",
        IDLE,
        "[orchestrator_wake]\nmorning = daily 00:20 | Run the morning brief.\n",
    );
    let mut carry = Carry::new();
    for at in [
        "2026-12-06T18:50:00Z", // 00:20 local on Dec 7
        "2026-12-06T18:50:01Z",
        "2026-12-07T18:49:59Z", // 00:19:59 local on Dec 8
        "2026-12-07T18:50:00Z", // 00:20 local on Dec 8
    ] {
        wake.cycle(&mut carry, at, ZONE);
    }
    wake.assert_turns(2);
    assert_eq!(
        wake.slots(DUE),
        ["morning@2026-12-07T00:20", "morning@2026-12-08T00:20"]
    );
}

#[test]
fn busy_waits_and_the_first_idle_cycle_within_the_slot_pastes_once() {
    let wake = WakeSeat::new("ot-busy-idle", "claude", BUSY, ROUNDS);
    let mut carry = Carry::new();
    wake.cycle(&mut carry, "2026-12-07T02:40:00Z", ZONE);
    assert!(
        crate::harness_state::classify(&wake.seat.capture(), crate::tool::ToolKind::Claude)
            .is_busy(),
        "the private pane shows a measured running turn"
    );
    wake.assert_turns(0);
    wake.seat.frame(IDLE);
    wake.cycle(&mut carry, "2026-12-07T03:09:59Z", ZONE);
    wake.assert_turns(1);
    assert_eq!(wake.slots(DUE), ["rounds@2026-12-07T08:10"]);
    assert!(wake.slots(SKIP).is_empty());
}

#[test]
fn a_new_slot_skips_the_still_busy_one_and_does_not_discard_the_newest() {
    let wake = WakeSeat::new("ot-busy-skip", "claude", BUSY, ROUNDS);
    let mut carry = Carry::new();
    wake.cycle(&mut carry, "2026-12-07T02:40:00Z", ZONE);
    wake.seat.frame(&BUSY.replace("1m 2s", "31m 2s"));
    wake.cycle(&mut carry, "2026-12-07T03:10:00Z", ZONE);
    wake.assert_turns(0);
    assert_eq!(wake.slots(SKIP), ["rounds@2026-12-07T08:10"]);
    let skip = wake.actions(SKIP);
    assert!(
        skip[0]
            .summary
            .as_deref()
            .is_some_and(|s| s.contains("busy"))
    );
    wake.seat.frame(IDLE);
    wake.cycle(&mut carry, "2026-12-07T03:10:01Z", ZONE);
    wake.cycle(&mut carry, "2026-12-07T03:10:02Z", ZONE);
    wake.assert_turns(1);
    assert_eq!(wake.slots(SKIP), ["rounds@2026-12-07T08:10"]);
    assert_eq!(wake.slots(DUE), ["rounds@2026-12-07T08:40"]);
}

#[test]
fn the_guard_refuses_a_prompt_a_usage_limit_and_a_transient_throttle() {
    for (tag, bin, frame, throttle) in [
        ("ot-prompt", "agy", PROMPT, None),
        ("ot-limit", "claude", LIMIT, Some(Throttle::LimitReached)),
        ("ot-throttle", "claude", THROTTLE, Some(Throttle::Throttled)),
    ] {
        let wake = WakeSeat::new(tag, bin, frame, ROUNDS);
        let mut carry = Carry::new();
        wake.cycle(&mut carry, "2026-12-07T02:40:00Z", ZONE);
        let shown = wake.seat.capture();
        if let Some(expected) = throttle {
            assert_eq!(throttle_class(&shown, bin), Some(expected), "{shown}");
        } else {
            assert!(human_prompt_class(&shown, bin).is_some(), "{shown}");
        }
        wake.assert_turns(0);
        assert!(wake.slots(DUE).is_empty());
    }
}

#[test]
fn the_slot_is_journaled_before_send_and_a_restart_does_not_deliver_it_again() {
    let wake = WakeSeat::new("ot-restart", "claude", IDLE, ROUNDS);
    wake.cycle(&mut Carry::new(), "2026-12-07T02:40:00Z", ZONE);
    wake.assert_turns(1);
    let at_send = wake.record("wake-before-send");
    assert!(
        at_send
            .lines()
            .filter_map(|line| Event::parse_line(line).ok())
            .any(|event| {
                event.actor == "watchdog"
                    && event.action == DUE
                    && event.reference.as_deref() == Some("rounds@2026-12-07T08:10")
            }),
        "journal at helper invocation: {at_send}"
    );
    wake.cycle(&mut Carry::new(), "2026-12-07T02:40:01Z", ZONE);
    wake.assert_turns(1);
    assert_eq!(wake.slots(DUE), ["rounds@2026-12-07T08:10"]);
}

/// The claim is the only record of a spent slot, and a resume cuts the journal
/// to its newest `EVENTS_KEEP` lines. The contract knows no such limit: "a
/// restarted watchdog never delivers it twice" (docs/reference/commands.md).
/// Only a row's newest due slot can fire, so an overtaken claim goes with the
/// cut, and what a resume holds for the schedule stays bounded.
#[test]
fn a_resume_trim_never_delivers_a_claimed_slot_again() {
    const DAY: i64 = 86_400;
    const KEEP: usize = crate::store::EVENTS_KEEP;
    // The trim reads the real clock. One reading places every instant: the slot
    // is an hour before the trim, and the restart is an hour after it.
    let now = Timestamp::now().epoch();
    let due = now - now.rem_euclid(60) - 3_600;
    let utc = |at: i64| Timestamp::from_epoch(at).to_string();
    // `ZONE` is 19 800 s east.
    let slot = |at: i64| format!("morning@{}", &utc(at + 19_800)[..16]);
    let (old, claimed, next) = (slot(due - 7 * DAY), slot(due), slot(due + DAY));
    let clock = &claimed[claimed.len() - 5..];
    let config = format!(
        "[orchestrator_wake]\nmorning = daily {clock} | Run the morning brief.\n\
         rounds = daily {clock} | Run the fleet pass.\n"
    );
    // The claim is the oldest line of the window, then the first one outside it.
    for (tag, later) in [("ot-trim-in", KEEP - 1), ("ot-trim-out", KEEP)] {
        let wake = WakeSeat::new(tag, "claude", IDLE, &config);
        let lines_after = |claim: &str| {
            let journal = wake.record(crate::store::EVENTS);
            let (_, rest) = journal.split_once(claim).expect("one claim line");
            rest.lines().count() - 1
        };
        wake.cycle(&mut Carry::new(), &utc(due - 7 * DAY), ZONE);
        let mut carry = Carry::new();
        wake.cycle(&mut carry, &utc(due), ZONE);
        wake.cycle(&mut carry, &utc(due + 1), ZONE);
        wake.assert_turns(3);
        let note = format!(
            r#"{{"ts":"{}","actor":"human","action":"memo","summary":"note"}}"#,
            utc(due + 2)
        );
        crate::store::open(&wake.seat.dir)
            .append_event(&format!("{note}\n").repeat(later - lines_after(&claimed)))
            .expect("real journal append");
        assert_eq!(lines_after(&claimed), later, "lines after the claim");
        assert!(lines_after(&old) >= KEEP, "old claim outside the window");

        let _ = crate::session_launch::trim_notice_probe(&wake.seat.dir);
        assert!(
            !wake.slots(DUE).contains(&old),
            "the resume cuts the journal, the overtaken claim included"
        );
        let mut resumed = Carry::new();
        for second in [7_200, 7_201] {
            wake.cycle(&mut resumed, &utc(due + second), ZONE);
        }
        assert_eq!(
            wake.seat.wake_text().matches("⟦ae:wake morning⟧").count(),
            2,
            "{later} lines after the claim: one brief for each claimed slot"
        );
        wake.cycle(&mut resumed, &utc(due + DAY), ZONE);
        wake.assert_turns(4);
        assert_eq!(wake.slots(DUE).last(), Some(&next), "the new slot fires");
    }
}

/// A spent slot can stay the newest due one of its row for a day plus the
/// widest zone change (2 x 14:59), so 53 h 58 min. A resume holds its record for
/// 54 h, a skip like a claim. An hour each way covers the trim's real clock.
#[test]
fn a_resume_trim_holds_claimed_and_skipped_slots_for_54_hours() {
    let rows = "[orchestrator_wake]\nrounds = every 30m 00:00-23:59 | Run the fleet pass.\n";
    let wake = WakeSeat::new("ot-trim-age", "claude", IDLE, rows);
    let now = Timestamp::now().epoch();
    let ago = |hours: i64| Timestamp::from_epoch(now - hours * 3_600).to_string();
    for hours in [55, 53] {
        wake.cycle(&mut Carry::new(), &ago(hours), ZONE);
        let journal = wake.record(crate::store::EVENTS);
        let claim = journal.lines().rfind(|line| line.contains(DUE));
        let skip = claim.expect("one claim").replace(DUE, SKIP);
        wake.seat.append(&skip.replace("rounds", "nights"));
    }
    let spent = [DUE, SKIP].map(|action| wake.slots(action));
    let (at, keep) = (ago(52), crate::store::EVENTS_KEEP);
    let note = format!("{{\"ts\":\"{at}\",\"actor\":\"human\",\"action\":\"memo\"}}\n");
    crate::store::open(&wake.seat.dir)
        .append_event(&note.repeat(keep))
        .expect("real journal append");
    assert_eq!(wake.actions("memo").len(), keep, "only notes in the window");
    let _ = crate::session_launch::trim_notice_probe(&wake.seat.dir);
    for (action, slots) in [DUE, SKIP].into_iter().zip(spent) {
        assert_eq!(slots.len(), 2, "{action} records 55 h and 53 h old");
        assert_eq!(wake.slots(action), slots[1..], "{action}: only 53 h stays");
    }
}

#[test]
fn after_downtime_only_each_rows_newest_due_slot_can_fire() {
    let wake = WakeSeat::new("ot-downtime", "claude", IDLE, ROUNDS);
    wake.cycle(&mut Carry::new(), "2026-12-05T02:40:00Z", ZONE);
    let mut restarted = Carry::new();
    for at in [
        "2026-12-07T03:25:00Z",
        "2026-12-07T03:25:01Z",
        "2026-12-07T03:25:02Z",
    ] {
        wake.cycle(&mut restarted, at, ZONE);
    }
    wake.assert_turns(2);
    assert_eq!(
        wake.slots(DUE),
        ["rounds@2026-12-05T08:10", "rounds@2026-12-07T08:40"]
    );
    assert!(wake.slots(SKIP).is_empty());
}

#[test]
fn unavailable_or_invalid_local_zone_fails_closed_once_across_restart_and_recovers() {
    let wake = WakeSeat::new("ot-zone", "claude", IDLE, ROUNDS);
    let mut carry = Carry::new();
    wake.cycle(&mut carry, "2026-12-07T02:40:00Z", None);
    wake.cycle(&mut carry, "2026-12-07T02:40:01Z", Some("UTC"));
    let mut restarted = Carry::new();
    for (at, raw) in [
        ("2026-12-07T02:40:02Z", "+9900"),
        ("2026-12-07T02:40:03Z", "+0560"),
    ] {
        wake.cycle(&mut restarted, at, Some(raw));
    }
    wake.assert_turns(0);
    assert!(wake.slots(DUE).is_empty());
    let refused = wake.actions(UNKNOWN);
    assert_eq!(refused.len(), 1);
    assert!(
        refused[0]
            .summary
            .as_deref()
            .is_some_and(|s| s.contains("zone"))
    );
    wake.cycle(&mut restarted, "2026-12-07T02:40:04Z", ZONE);
    wake.assert_turns(1);
    assert_eq!(wake.actions(KNOWN).len(), 1);
    wake.cycle(&mut restarted, "2026-12-07T02:40:05Z", None);
    assert_eq!(wake.actions(UNKNOWN).len(), 2);
}

#[test]
fn a_schedule_targets_only_the_orchestrator_main_slot() {
    let mut ordinary = WakeSeat::new("ot-ordinary", "claude", IDLE, ROUNDS);
    ordinary.seat.meta_agent = false;
    ordinary.cycle(&mut Carry::new(), "2026-12-07T02:40:00Z", ZONE);
    ordinary.assert_turns(0);
    assert!(ordinary.slots(DUE).is_empty());

    let mut wake = WakeSeat::new("ot-main", "claude", BUSY, ROUNDS);
    wake.seat.missing = true; // Include worker.0 in the roster.
    wake.seat.add_pane("worker.0", "runner");
    let mut carry = Carry::new();
    wake.cycle(&mut carry, "2026-12-07T02:40:00Z", ZONE);
    wake.assert_turns(0);
    wake.seat.frame(IDLE);
    wake.cycle(&mut carry, "2026-12-07T02:40:01Z", ZONE);
    wake.assert_turns(1);
    assert_eq!(wake.slots(DUE), ["rounds@2026-12-07T08:10"]);
}

#[test]
fn charter_eight_teaches_the_wake_turn_and_preserves_the_previous_release() {
    let template = include_str!("../../../contrib/aeorchestrator/orchestrator.config");
    let handbook = include_str!("../../../contrib/aeorchestrator/CHARTER.md");
    for (name, source) in [("seat template", template), ("handbook", handbook)] {
        let words = source
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace('`', "")
            .to_ascii_lowercase();
        for required in [
            "⟦ae:wake <row>⟧",
            "run the pass the prompt names",
            "then declare state",
            "no owner authority",
            "owner-configured wake",
        ] {
            assert!(words.contains(required), "{name} lacks {required:?}");
        }
        for retired in [
            "a timer alone never wakes you",
            "never run fleet reads on a timer",
        ] {
            assert!(!words.contains(retired), "{name} still says {retired:?}");
        }
    }
    assert_eq!(crate::config::SEAT_CHARTER_VERSION, 15);
    assert_eq!(crate::config::seat_prompt_charter(template), 15);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/orchestrator/v2026.12.42.config");
    let old = fs::read_to_string(path).expect("byte-exact previous charter fixture");
    assert_eq!(
        crate::install::sha256_hex(old.as_bytes()),
        "a04426e0586c57b0218d581db3e19e1782d79c9adaa4128eefd9fcfec668a2e7"
    );
    assert_eq!(crate::config::seat_prompt_charter(&old), 7);
    let migration = include_str!("../migrate/seat_config.rs");
    assert!(migration.contains("tag: \"v2026.12.43\""));
}
