//! Frozen bridgeguard acceptance, the watchdog's half: the stamp of a completed scan (ruling G2a
//! of 26 Dec 2026). It is written at the close of a cycle that read the LIVE main pane, and it is
//! bound to the session uuid and the launch that the cycle judged. Nothing else renews it.
//!
//! The real cycle over a private tmux server. The seat runs a copy of the test binary named
//! `claude` that sleeps in `reachseat_spec`'s ignored `fixture_sleeper`, so the process table
//! shows a live tool.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance fixtures copy one binary into, and write one record under, their own private directory"
)]

use super::{Carry, Cycle, Knobs, SeatLaunch, SendHelper};
use crate::watchdog::{CycleClock, SweepKnobs};
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const SID: &str = "33333333-3333-4333-8333-3333333333b1";
const FRAME: &str = "bridgeguard fixture frame";
const WALL: i64 = 1_766_700_000;

struct Seat {
    rig: crate::transport::quietwd_spec::Rig,
    dir: PathBuf,
    mono: Instant,
}

impl Seat {
    fn new(tag: &str) -> Self {
        let rig = crate::transport::quietwd_spec::Rig::new(tag);
        let claude = rig.path("claude");
        let test_binary = crate::shape::resolved_exe().expect("the test binary itself");
        std::fs::copy(&test_binary, &claude).expect("the fixture alias");
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755))
            .expect("an executable fixture binary");
        rig.must(&[
            "respawn-pane",
            "-k",
            "-t",
            &rig.pane,
            &format!(
                "echo '{FRAME}'; exec '{}' --ignored fixture_sleeper >/dev/null 2>&1",
                claude.display()
            ),
        ]);
        rig.must(&["set-option", "-p", "-t", &rig.pane, "@ae_agent", "lead"]);
        rig.must(&["set-option", "-p", "-t", &rig.pane, "@ae_slot", "main"]);
        let dir = rig.path("state");
        std::fs::create_dir(&dir).expect("the private session directory");
        let seat = Self {
            rig,
            dir,
            mono: Instant::now(),
        };
        seat.meta("launch-1");
        seat.until("the live tool", || {
            let pid = seat.pane("#{pane_pid}").parse().expect("a pane pid");
            let runs = crate::procs::snapshot().is_some_and(|table| {
                crate::autotrust::start_of(&table, pid, ("main", "launch-1"), "claude").is_some()
            });
            let shown = crate::transport::capture_pane(&seat.rig.server, &seat.rig.pane);
            runs && shown.is_some_and(|text| text.contains(FRAME))
        });
        seat
    }

    fn text(launch: &str) -> String {
        format!(
            "schema=2\nmode=local\nsession=current\nsession_id={SID}\nseat.main=lead\n\
             profile.main=claude\nagent_bin.main=claude\nlaunch_id.main={launch}\n\
             meta_agent=true\n"
        )
    }

    fn meta(&self, launch: &str) {
        std::fs::write(self.dir.join(crate::store::META), Self::text(launch))
            .expect("the private meta");
    }

    fn pane(&self, format: &str) -> String {
        self.rig
            .must(&["display-message", "-p", "-t", &self.rig.pane, format])
            .trim()
            .to_owned()
    }

    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !done() {
            assert!(
                Instant::now() < deadline,
                "{what} never came on {}",
                self.rig.pane
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// One cycle of the watchdog that was started for `launch-1`, `at` seconds after [`WALL`].
    /// `during` runs after the cycle read its journal and before it reads the panes' content.
    fn cycle(&self, carry: &mut Carry, at: u32, during: impl FnOnce()) {
        let helper = SendHelper::for_session(&self.dir);
        let cycle = Cycle {
            knobs: Knobs {
                quota_aware: false,
                quota_every_secs: 0,
                sweep: SweepKnobs {
                    sweep_secs: 0,
                    ..SweepKnobs::default()
                },
                ..Knobs::default()
            },
            meta_dir: &self.dir,
            helper: &helper,
            server: &self.rig.server,
            session: "current",
            goal: None,
            roster: crate::meta::Meta::parse(&Self::text("launch-1"))
                .roster()
                .to_vec(),
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: true,
            launch_ids: vec![("main".to_owned(), SeatLaunch::Id("launch-1".to_owned()))],
            started: None,
            settled: None,
        };
        let clock = CycleClock {
            wall: WALL + i64::from(at),
            mono: self.mono + Duration::from_secs(u64::from(at)),
        };
        let mut err = Vec::new();
        cycle
            .run_with_clock(carry, clock, during, &mut err)
            .unwrap_or_else(|why| {
                panic!(
                    "the private cycle: {why:?}, {}",
                    String::from_utf8_lossy(&err)
                )
            });
    }

    /// The uuid, the launch and the seconds after [`WALL`] of the stamp.
    fn stamp(&self) -> Option<(String, String, i64)> {
        crate::watchdog_state::scan(&self.dir)
            .map(|scan| (scan.session_id, scan.seat, scan.since - WALL))
    }
}

fn stamped(launch: &str, at: i64) -> (String, String, i64) {
    (SID.to_owned(), launch.to_owned(), at)
}

#[test]
fn a_completed_scan_of_the_live_main_pane_stamps_its_session_launch_and_time() {
    let seat = Seat::new("bg-live");
    let mut carry = Carry::new();
    assert_eq!(seat.stamp(), None, "fixture: no scan yet");
    seat.cycle(&mut carry, 0, || {
        assert_eq!(seat.stamp(), None, "a cycle that began proves nothing");
    });
    assert_eq!(seat.stamp(), Some(stamped("launch-1", 0)));
    seat.cycle(&mut carry, 60, || {});
    assert_eq!(
        seat.stamp(),
        Some(stamped("launch-1", 60)),
        "each scan is new"
    );

    // The seat is launched again while the old watchdog is in its cycle: that scan vouches for no
    // new launch, and it does not renew the stamp of the old one.
    seat.cycle(&mut carry, 120, || seat.meta("launch-2"));
    assert_eq!(seat.stamp(), Some(stamped("launch-1", 60)), "an old launch");
}

#[test]
fn a_listed_main_pane_whose_content_cannot_be_read_renews_no_stamp() {
    // Wrong implementation caught: a stamp for every pane that the enumeration names.
    let seat = Seat::new("bg-unread");
    let mut carry = Carry::new();
    let pane = &seat.rig.pane;
    seat.rig
        .must(&["split-window", "-d", "-t", pane, "exec sleep 600"]);
    seat.cycle(&mut carry, 0, || {});
    assert_eq!(seat.stamp(), Some(stamped("launch-1", 0)));
    // The cycle has listed the pane as live. Its capture then meets no pane.
    seat.cycle(&mut carry, 60, || {
        seat.rig.must(&["kill-pane", "-t", pane]);
    });
    assert_eq!(
        seat.stamp(),
        Some(stamped("launch-1", 0)),
        "a listing is no scan"
    );
}

#[test]
fn a_dead_main_pane_renews_no_stamp() {
    let seat = Seat::new("bg-dead");
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0, || {});
    assert_eq!(seat.stamp(), Some(stamped("launch-1", 0)));
    let pane = &seat.rig.pane;
    seat.rig
        .must(&["set-option", "-p", "-t", pane, "remain-on-exit", "on"]);
    seat.rig
        .must(&["respawn-pane", "-k", "-t", pane, "exec true"]);
    seat.until("the dead pane", || seat.pane("#{pane_dead}") == "1");
    for at in [60, 120] {
        seat.cycle(&mut carry, at, || {});
        assert_eq!(
            seat.stamp(),
            Some(stamped("launch-1", 0)),
            "a dead pane, {at}s"
        );
    }
}

#[test]
fn a_tool_that_ended_in_its_open_shell_renews_no_stamp() {
    // Ruling G2c: the pane is alive and readable, and the orchestrator is silent all the same.
    // Wrong implementations caught: a stamp for every pane that is not dead for tmux, and a shell
    // in the foreground taken for an ended tool while the tool still runs below it.
    //
    // The owner's half is `bridgeguard_spec`: a stamp that stands still while the bridge ticks on
    // is told at awake minute ten (the case `same` of the test of stale stamps).
    let seat = Seat::new("bg-shell");
    let (script, end) = (seat.rig.path("tool.sh"), seat.rig.path("end"));
    std::fs::write(
        &script,
        format!(
            "echo '{FRAME}'\n'{}' --ignored fixture_sleeper >/dev/null 2>&1 &\ntool=$!\n\
             while [ ! -e '{}' ]; do sleep 0.1; done\nkill \"$tool\"\nwait \"$tool\"\nexec sh\n",
            seat.rig.path("claude").display(),
            end.display()
        ),
    )
    .expect("the private pane script");
    let pane = &seat.rig.pane;
    let command = format!("exec sh '{}'", script.display());
    seat.rig.must(&["respawn-pane", "-k", "-t", pane, &command]);
    let shell = seat.pane("#{pane_pid}").parse().expect("a pane pid");
    let below = |wanted: crate::procs::Descendancy| {
        crate::procs::descendancy(crate::procs::snapshot().as_deref(), shell, "claude") == wanted
    };
    seat.until("the tool below its shell", || {
        below(crate::procs::Descendancy::Present)
            && crate::transport::capture_pane(&seat.rig.server, pane)
                .is_some_and(|text| text.contains(FRAME))
    });
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0, || {});
    assert_eq!(seat.stamp(), Some(stamped("launch-1", 0)), "the tool runs");

    std::fs::write(&end, "").expect("the end mark");
    seat.until("the bare shell", || {
        below(crate::procs::Descendancy::Absent)
            && crate::procs::command_is_shell(&seat.pane("#{pane_current_command}"))
    });
    assert_eq!(seat.pane("#{pane_dead}"), "0", "fixture: the pane is open");
    for minute in 1..=10 {
        seat.cycle(&mut carry, minute * 60, || {});
        assert_eq!(
            seat.stamp(),
            Some(stamped("launch-1", 0)),
            "cycle {minute} after the tool ended"
        );
    }
}

#[test]
fn a_missing_main_pane_and_a_cycle_that_returns_early_renew_no_stamp() {
    let seat = Seat::new("bg-missing");
    let mut carry = Carry::new();
    seat.cycle(&mut carry, 0, || {});
    assert_eq!(seat.stamp(), Some(stamped("launch-1", 0)));
    let pane = &seat.rig.pane;
    seat.rig
        .must(&["split-window", "-d", "-t", pane, "exec sleep 600"]);
    seat.rig.must(&["kill-pane", "-t", pane]);
    seat.cycle(&mut carry, 60, || {});
    assert_eq!(seat.stamp(), Some(stamped("launch-1", 0)), "no main pane");

    // The enumeration of the panes fails, and the cycle returns without an error.
    seat.rig.add_session("other");
    seat.rig.must(&["kill-session", "-t", "=current"]);
    seat.cycle(&mut carry, 120, || {});
    assert_eq!(
        seat.stamp(),
        Some(stamped("launch-1", 0)),
        "an early return"
    );
}
