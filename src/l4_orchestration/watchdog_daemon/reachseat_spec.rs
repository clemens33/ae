//! Frozen acceptance (reachseat, round 2) for the watchdog wiring: the real
//! cycle over a private tmux pane and a journal fixture, the window-activity
//! silence source, the previous-snapshot admission, the booked row and Part 2.
//!
//! Install as `src/l4_orchestration/watchdog_daemon/reachseat_spec.rs`.
//! Do not edit.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance fixtures copy one binary into, and write one journal under, their own private directory"
)]

use super::{Carry, Cycle, Knobs, SeatLaunch, SendHelper, read_events};
use crate::attention::Reason;
use crate::deliver::DeferHeld;
use crate::digest::Status;
use crate::events::{Event, SEAT_UNREACHABLE, SessionKey};
use crate::session::{DEFAULT_UNANSWERED_SECS, SessionRuntime, entry_for};
use crate::time::Timestamp;
use crate::tmux::{WindowActivity, interpret_watch_panes};
use crate::watchdog::{CycleClock, ReachRefusal, Throttle, reach_refusals, throttle_class};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const L1: &str = "11111111-1111-4111-8111-111111111111";
const L2: &str = "22222222-2222-4222-8222-222222222222";
const SID: &str = "33333333-3333-4333-8333-333333333333";
const UNREADABLE: &str = "target stayed busy (composer unreadable)";
const PROMPT: &str = "target stayed busy (human-only prompt on the pane)";
const CODEX: &str = "target stayed busy (codex service wait)";

fn ts(seconds: i64) -> String {
    Timestamp::from_epoch(seconds).to_string()
}

/// A real cycle's fixture: one private tmux session whose single pane runs a
/// copied `sleep` named `claude`, so the process table and the journal can
/// name the same start, plus the session meta and journal the cycle reads.
struct Fixture {
    rig: crate::transport::quietwd_spec::Rig,
    meta: PathBuf,
    meta_text: String,
    launch: String,
    /// The journal's current start key: `<slot>:<launch>:<pid>`.
    start: String,
    /// The window activity second the fixture's journal is built around.
    cut: i64,
    mono: Instant,
}

fn activity(rig: &crate::transport::quietwd_spec::Rig) -> i64 {
    rig.must(&[
        "display-message",
        "-p",
        "-t",
        &rig.pane,
        "#{window_activity}",
    ])
    .trim()
    .parse()
    .expect("tmux window_activity at the 3.4 floor")
}

fn pane_pid(rig: &crate::transport::quietwd_spec::Rig) -> u32 {
    rig.must(&["display-message", "-p", "-t", &rig.pane, "#{pane_pid}"])
        .trim()
        .parse()
        .expect("a pane pid")
}

/// The cycle's own enumeration must hold the seat before any cycle runs.
fn settle(rig: &crate::transport::quietwd_spec::Rig) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let panes =
            crate::transport::observe_watch_panes(&rig.server, "current").expect("private panes");
        if super::held_seats(&panes, None, &|_| None) == ["lead"] {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the fixture seat was never held: {panes:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_past(second: i64) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while Timestamp::now().epoch() <= second {
        assert!(
            Instant::now() < deadline,
            "the fixture clock never passed {second}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The settled activity stamp: the pane's last write second, sampled only after
/// the wall clock passed it and a re-read agreed, so a late startup line or a
/// second echo cannot move it under the refusals.
fn settled_activity(rig: &crate::transport::quietwd_spec::Rig, after: i64) -> i64 {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let sampled = activity(rig);
        if sampled > after {
            wait_past(sampled);
            if activity(rig) == sampled {
                return sampled;
            }
        }
        assert!(
            Instant::now() < deadline,
            "window_activity never settled after {after}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn start_line(at: i64, launch: &str, pid: u32) -> String {
    format!(
        r#"{{"ts":"{}","actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"main:{launch}:{pid} - pending","summary":"lead start chose pending"}}"#,
        ts(at)
    )
}

fn refusal_line(at: i64, clause: &str, actor_session: &str) -> String {
    format!(
        r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"{actor_session}","actor_session_id":"{SID}","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: {clause}; send: status?"}}"#,
        ts(at)
    )
}

fn landing_line(at: i64, actor: &str, action: &str, summary: &str) -> String {
    format!(
        r#"{{"ts":"{}","actor":"{actor}","action":"{action}","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"overview:k","summary":"{summary}"}}"#,
        ts(at)
    )
}

impl Fixture {
    fn new(tag: &str, meta_launch: &str, journal_launch: &str) -> Self {
        Self::build(tag, meta_launch, journal_launch, false)
    }

    fn shared(tag: &str, meta_launch: &str, journal_launch: &str) -> Self {
        Self::build(tag, meta_launch, journal_launch, true)
    }

    fn build(tag: &str, meta_launch: &str, journal_launch: &str, shared: bool) -> Self {
        let rig = crate::transport::quietwd_spec::Rig::new(tag);
        let claude = rig.path("claude");
        // The test binary is the one portable sleeper: a copy of the host's
        // /bin/sleep is killed on macOS (arm64e platform binary) and is a
        // uutils multicall on the hp. The copied test binary runs one ignored,
        // bounded sleeper test under the renamed basename claude.
        let test_binary = crate::shape::resolved_exe().expect("the test binary itself");
        std::fs::copy(&test_binary, &claude).expect("the fixture alias");
        let mut mode = std::fs::metadata(&claude)
            .expect("the fixture binary")
            .permissions();
        mode.set_mode(0o755);
        std::fs::set_permissions(&claude, mode).expect("an executable fixture binary");
        rig.must(&[
            "respawn-pane",
            "-k",
            "-t",
            &rig.pane,
            &format!(
                "exec '{}' --ignored fixture_sleeper >/dev/null 2>&1",
                claude.display()
            ),
        ]);
        rig.must(&["set-option", "-p", "-t", &rig.pane, "@ae_agent", "lead"]);
        rig.must(&["set-option", "-p", "-t", &rig.pane, "@ae_slot", "main"]);
        if shared {
            rig.must(&[
                "split-window",
                "-d",
                "-t",
                &rig.pane,
                "-P",
                "-F",
                "#{pane_id}",
                "exec sleep 600",
            ]);
        }
        settle(&rig);
        // The cycle proves the seat by the PROCESS-TABLE start, not the pane's
        // display command: under a fish default shell the respawn's exec can
        // land after the seat is held. Wait, bounded, for a live pane and
        // autotrust::start_of to resolve the copied claude, and only then sample
        // the activity stamp.
        let deadline = Instant::now() + Duration::from_secs(10);
        let (pane_pid, live_start) = loop {
            let dead = rig.must(&["display-message", "-p", "-t", &rig.pane, "#{pane_dead}"]);
            let pid = pane_pid(&rig);
            let resolved = crate::procs::snapshot().and_then(|table| {
                crate::autotrust::start_of(&table, pid, ("main", meta_launch), "claude")
            });
            if dead.trim() == "0"
                && let Some(start) = resolved
            {
                break (pid, start);
            }
            assert!(
                Instant::now() < deadline,
                "the cycle's process-table start never resolved the copied claude (pane dead {dead:?})"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        // The journal's cut is the QUIET window activity second: the pane's own
        // startup output (if any) is silenced and the sampled stamp is re-read
        // after the wall passes it, so no late write moves it under the refusals.
        let cut = settled_activity(&rig, 0);
        wait_past(cut + 3);
        let meta = rig.path("meta");
        std::fs::create_dir(&meta).expect("the fixture meta directory");
        let meta_text = format!(
            "mode=local\norigin=/src\nwork_dir=/src\nsession_id={SID}\nseat.main=lead\n\
             profile.main=claude\nagent_bin.main=claude\nharness_session.main=e795c9e9\n\
             launch_id.main={meta_launch}\nlaunch_time.main={cut}\n"
        );
        std::fs::write(meta.join("meta"), &meta_text).expect("the fixture meta");
        let start = format!("main:{journal_launch}:{pane_pid}");
        let fixture = Self {
            rig,
            meta,
            meta_text,
            launch: meta_launch.to_owned(),
            start,
            cut,
            mono: Instant::now(),
        };
        fixture.append(&start_line(cut, journal_launch, pane_pid));
        // SETUP PROOF: the cycle's resolved process-table start must be the live
        // tool process whose pid the journal's J records. A dead fixture binary
        // fails before any cycle assertion is evidence.
        let seen_pid = live_start.rsplit(':').next().expect("a tool pid");
        let journal_pid = fixture.start.rsplit(':').next().expect("a journal pid");
        assert_eq!(
            seen_pid, journal_pid,
            "the cycle's live tool pid must be the pid recorded in J"
        );
        assert_eq!(seen_pid.parse::<u32>(), Ok(pane_pid));
        if meta_launch == journal_launch {
            assert_eq!(
                live_start, fixture.start,
                "the cycle's live start must equal the journal's J"
            );
        }
        fixture
    }

    fn append(&self, line: &str) {
        assert!(
            Event::parse_line(line).is_ok(),
            "the fixture writes a parseable line: {line}"
        );
        crate::store::open(&self.meta)
            .append_event(&format!("{line}\n"))
            .expect("the fixture journal append");
    }

    fn refusals(&self) {
        for offset in 1..=3 {
            self.append(&refusal_line(self.cut + offset, UNREADABLE, "current"));
        }
    }

    fn cycle(&self, carry: &mut Carry, wall: i64, offset: u64, after: impl FnOnce()) -> String {
        let helper = SendHelper::for_session(&self.meta);
        let roster = crate::meta::Meta::parse(&self.meta_text).roster().to_vec();
        let cycle = Cycle {
            knobs: Knobs {
                quota_aware: false,
                ..Knobs::default()
            },
            meta_dir: &self.meta,
            helper: &helper,
            server: &self.rig.server,
            session: "current",
            goal: None,
            roster,
            local_config: None,
            lead_pair: false,
            fleet_order: crate::theme::FleetOrder::EMPTY,
            auto: crate::autoreseat::settings(None),
            auto_trust: crate::config::AutoTrust::Off,
            meta_agent: false,
            launch_ids: vec![("main".to_owned(), SeatLaunch::Id(self.launch.clone()))],
            started: Some(self.cut),
            settled: None,
        };
        let clock = CycleClock {
            wall,
            mono: self.mono + Duration::from_secs(offset),
        };
        let mut err = Vec::new();
        cycle
            .run_with_clock(carry, clock, after, &mut err)
            .expect("the private cycle");
        String::from_utf8_lossy(&err).into_owned()
    }

    fn alerts(&self) -> Vec<Event> {
        read_events(&self.meta)
            .into_iter()
            .filter(|event| {
                event.action == "alert"
                    && event
                        .summary
                        .as_deref()
                        .is_some_and(|summary| summary.starts_with(SEAT_UNREACHABLE))
            })
            .collect()
    }

    fn alert_count(&self) -> usize {
        self.alerts().len()
    }

    fn entry(&self, at: i64) -> crate::digest::SessionEntry {
        entry_for(
            &self.meta,
            "current",
            &SessionRuntime::new(Status::Running),
            Timestamp::from_epoch(at),
            DEFAULT_UNANSWERED_SECS,
        )
    }

    fn wait_activity_after(&self, second: i64) -> i64 {
        settled_activity(&self.rig, second)
    }
}

fn witness(stamps: &[i64]) -> Vec<ReachRefusal> {
    stamps
        .iter()
        .enumerate()
        .map(|(pos, ts)| ReachRefusal {
            pos,
            ts: *ts,
            clause: format!("c{ts}"),
        })
        .collect()
}

/// The copied test binary's only job: stay alive, bounded, under the name
/// `claude`. Ignored in every ordinary run; the fixture pane runs it with
/// `--ignored fixture_sleeper`.
#[test]
#[ignore = "reachseat fixture sleeper; the copied test binary runs it"]
fn fixture_sleeper() {
    std::thread::sleep(std::time::Duration::from_mins(10));
}

#[test]
fn the_booking_admits_only_the_previous_witness() {
    // A row that is in the current snapshot but not the previous witness can
    // never complete the triple: this is the listing-before-snapshot race.
    assert_eq!(
        super::reach_admit(&witness(&[10, 11]), &witness(&[10, 11, 12]), Some(9)),
        None
    );
    assert_eq!(
        super::reach_admit(&witness(&[10, 11, 12]), &witness(&[10, 11, 12]), Some(9)),
        Some((3, "c12".to_owned()))
    );
    // The current run can only veto: a lost, reordered or rewritten row does.
    assert_eq!(
        super::reach_admit(&witness(&[10, 11, 12]), &witness(&[10, 11]), Some(9)),
        None
    );
    let mut changed = witness(&[10, 11, 12]);
    changed[1].clause = "rewritten".to_owned();
    assert_eq!(
        super::reach_admit(&witness(&[10, 11, 12]), &changed, Some(9)),
        None
    );
    // An extra current row is not admitted; the witness still supplies the
    // full-run count and the newest clause.
    assert_eq!(
        super::reach_admit(
            &witness(&[10, 11, 12]),
            &witness(&[10, 11, 12, 20]),
            Some(9)
        ),
        Some((3, "c12".to_owned()))
    );
    assert_eq!(
        super::reach_admit(
            &witness(&[10, 11, 12, 20, 21, 22]),
            &witness(&[10, 11, 12, 20, 21, 22]),
            Some(15)
        ),
        Some((6, "c22".to_owned())),
        "the window is the last three; the count and newest stay the full run"
    );
}

#[test]
fn a_silent_window_with_five_refusals_books_one_alert_with_the_full_run_count() {
    let fixture = Fixture::new("reach-silent", L1, L1);
    // Two refusals before the pane output, three after it: the silence
    // window holds only the last three while the run holds all five.
    fixture.append(&refusal_line(fixture.cut + 1, CODEX, "current"));
    fixture.append(&refusal_line(fixture.cut + 2, CODEX, "current"));
    fixture
        .rig
        .must(&["send-keys", "-l", "-t", &fixture.rig.pane, "x"]);
    let stamp = fixture.wait_activity_after(fixture.cut + 2);
    for (offset, clause) in [(1, UNREADABLE), (2, UNREADABLE), (3, PROMPT)] {
        fixture.append(&refusal_line(stamp + offset, clause, "current"));
    }
    wait_past(stamp + 3);
    let wall = Timestamp::now().epoch();
    let mut carry = Carry::new();
    let err = fixture.cycle(&mut carry, wall, 0, || {});
    assert_eq!(
        fixture.alert_count(),
        0,
        "the first cycle only witnesses: {err}"
    );
    let err = fixture.cycle(&mut carry, wall + 1, 1, || {});
    assert_eq!(
        fixture.alert_count(),
        1,
        "the second cycle books one row: {err}"
    );
    let alerts = fixture.alerts();
    let alert = &alerts[0];
    assert_eq!(alert.reference.as_deref(), Some(fixture.start.as_str()));
    assert!(crate::watchdog::event_is_addressed_to_in(
        alert,
        SessionKey::new("current", SID),
        "main",
        "lead"
    ));
    let summary = alert.summary.as_deref().unwrap_or_default();
    assert!(summary.contains('5'), "{summary}");
    assert!(
        summary.contains(PROMPT),
        "the newest is the run's last: {summary}"
    );
    assert!(
        !summary.contains(UNREADABLE),
        "the newest is not the qualifying window's earlier clause: {summary}"
    );
    let entry = fixture.entry(wall + 1);
    assert_eq!(entry.agents.len(), 1);
    assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
    assert_eq!(entry.attention, Some(Reason::Blocked));
}

#[test]
fn pane_output_after_the_first_refusal_books_nothing() {
    let fixture = Fixture::new("reach-output", L1, L1);
    fixture.refusals();
    let wall = Timestamp::now().epoch();
    let mut carry = Carry::new();
    let err = fixture.cycle(&mut carry, wall, 0, || {});
    assert_eq!(fixture.alert_count(), 0, "{err}");
    // A real write to the pane after the first counted refusal, not a
    // synthetic journal row: tmux moves window_activity for it.
    fixture
        .rig
        .must(&["send-keys", "-l", "-t", &fixture.rig.pane, "x"]);
    let stamp = fixture.wait_activity_after(fixture.cut + 1);
    assert!(stamp > fixture.cut + 1, "the write moved the stamp");
    let err = fixture.cycle(&mut carry, wall + 2, 2, || {});
    assert_eq!(
        fixture.alert_count(),
        0,
        "a busy window is never unreachable: {err}"
    );
}

#[test]
fn a_shared_window_books_nothing() {
    let fixture = Fixture::shared("reach-shared", L1, L1);
    fixture.refusals();
    let wall = Timestamp::now().epoch();
    let mut carry = Carry::new();
    let err = fixture.cycle(&mut carry, wall, 0, || {});
    assert_eq!(fixture.alert_count(), 0, "{err}");
    let err = fixture.cycle(&mut carry, wall + 1, 1, || {});
    assert_eq!(fixture.alert_count(), 0, "panes != 1: {err}");
}

#[test]
fn rows_appended_after_the_listing_never_join_that_cycles_triple() {
    let fixture = Fixture::new("reach-after-listing", L1, L1);
    fixture.append(&refusal_line(fixture.cut + 1, UNREADABLE, "current"));
    fixture.append(&refusal_line(fixture.cut + 2, UNREADABLE, "current"));
    let third = refusal_line(fixture.cut + 3, UNREADABLE, "current");
    let wall = Timestamp::now().epoch();
    let mut carry = Carry::new();
    let err = fixture.cycle(&mut carry, wall, 0, || fixture.append(&third));
    assert_eq!(fixture.alert_count(), 0, "{err}");
    let err = fixture.cycle(&mut carry, wall + 1, 1, || {});
    assert_eq!(
        fixture.alert_count(),
        0,
        "the third row was appended after the first listing; the witness holds two: {err}"
    );
    let err = fixture.cycle(&mut carry, wall + 2, 2, || {});
    assert_eq!(
        fixture.alert_count(),
        1,
        "the third cycle judges the previous snapshot's three: {err}"
    );
}

#[test]
fn a_landing_after_the_snapshot_blocks_the_booking() {
    let fixture = Fixture::new("reach-admission-landing", L1, L1);
    fixture.refusals();
    let wall = Timestamp::now().epoch();
    let mut carry = Carry::new();
    fixture.cycle(&mut carry, wall, 0, || {});
    let landing = landing_line(wall, "watchdog", "sweep-nudge", "fleet overview changed");
    let err = fixture.cycle(&mut carry, wall + 1, 1, || fixture.append(&landing));
    assert_eq!(
        fixture.alert_count(),
        0,
        "the landing appended after the snapshot is in the admission's fresh read: {err}"
    );
}

#[test]
fn a_fresh_carried_restart_does_not_book_a_second_alert() {
    let fixture = Fixture::new("reach-restart", L1, L1);
    fixture.refusals();
    let wall = Timestamp::now().epoch();
    let mut carry = Carry::new();
    fixture.cycle(&mut carry, wall, 0, || {});
    fixture.cycle(&mut carry, wall + 1, 1, || {});
    assert_eq!(fixture.alert_count(), 1);

    let mut fresh = Carry::new();
    fixture.cycle(&mut fresh, wall + 2, 2, || {});
    fixture.cycle(&mut fresh, wall + 3, 3, || {});
    assert_eq!(
        fixture.alert_count(),
        1,
        "a restarted daemon reads the standing row, not its memory"
    );
    assert_eq!(
        fixture.entry(wall + 3).agents[0].reason,
        Some(Reason::Blocked)
    );
}

#[test]
fn a_changed_launch_token_neither_books_nor_stands() {
    let fixture = Fixture::new("reach-token", L2, L1);
    fixture.refusals();
    let wall = Timestamp::now().epoch();
    let mut carry = Carry::new();
    fixture.cycle(&mut carry, wall, 0, || {});
    let err = fixture.cycle(&mut carry, wall + 1, 1, || {});
    assert_eq!(
        fixture.alert_count(),
        0,
        "the journal's start carries a launch the meta no longer records: {err}"
    );
    assert_ne!(
        fixture.entry(wall + 1).agents[0].reason,
        Some(Reason::Blocked)
    );
}

#[test]
fn a_refusal_at_the_cut_second_is_not_counted() {
    let fixture = Fixture::new("reach-cut-tie", L1, L1);
    fixture.append(&refusal_line(fixture.cut, UNREADABLE, "current"));
    fixture.append(&refusal_line(fixture.cut + 1, UNREADABLE, "current"));
    fixture.append(&refusal_line(fixture.cut + 2, UNREADABLE, "current"));
    let wall = Timestamp::now().epoch();
    let mut carry = Carry::new();
    fixture.cycle(&mut carry, wall, 0, || {});
    let err = fixture.cycle(&mut carry, wall + 1, 1, || {});
    assert_eq!(fixture.alert_count(), 0, "only two count: {err}");
}

#[test]
fn an_excluded_hold_clause_books_nothing() {
    let fixture = Fixture::new("reach-excluded-clause", L1, L1);
    for offset in 1..=3 {
        fixture.append(&refusal_line(
            fixture.cut + offset,
            "target stayed busy (composer occupied)",
            "current",
        ));
    }
    let wall = Timestamp::now().epoch();
    let mut carry = Carry::new();
    fixture.cycle(&mut carry, wall, 0, || {});
    let err = fixture.cycle(&mut carry, wall + 1, 1, || {});
    assert_eq!(
        fixture.alert_count(),
        0,
        "the human-at-pane/occupied holds never claim the human: {err}"
    );
}

#[test]
fn the_counted_clause_table_is_pinned_against_every_defer_held_variant() {
    let conversation = |at: i64| {
        Event::parse_line(&format!(
            r#"{{"ts":"{}","actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","ref":"main:{L1}:700 - pending","summary":"lead start chose pending"}}"#,
            ts(at)
        ))
        .expect("fixture start")
    };
    let refusal = |at: i64, clause: &str| {
        Event::parse_line(&format!(
            r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"current","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","summary":"refused: {clause}; send: status?"}}"#,
            ts(at)
        ))
        .expect("fixture refusal")
    };
    for (held, counted) in [
        (DeferHeld::ComposerUnreadable, true),
        (DeferHeld::HumanPrompt, true),
        (DeferHeld::CodexServiceWait, true),
        (DeferHeld::ComposerOccupied, false),
        (DeferHeld::Viewed, false),
        (DeferHeld::OccupiedAndViewed, false),
        (DeferHeld::UnreadableAndViewed, false),
        (DeferHeld::EscapedPrompt, false),
        (DeferHeld::EscapedServiceWait, false),
        (DeferHeld::EscapedUnreadable, false),
        (DeferHeld::Dictating, false),
        (DeferHeld::VoiceUnreadable, false),
        (DeferHeld::TurnRunning, false),
    ] {
        let clause = held.describe();
        let events = [
            conversation(100),
            refusal(101, &clause),
            refusal(102, &clause),
            refusal(103, &clause),
        ];
        let found = reach_refusals(
            &events,
            SessionKey::named("current"),
            "main",
            "lead",
            Some(0),
            Some(L1),
        );
        assert_eq!(
            !found.is_empty(),
            counted,
            "{held:?} ({clause:?}) must {} count",
            if counted { "" } else { "not" }
        );
    }
}

#[test]
fn the_watch_pane_listing_parses_window_activity() {
    let line = |window: &str| format!("%1 | main | lead | 4321 |  | {window} | claude\n");
    let panes = interpret_watch_panes(true, &line("1:1700000000")).expect("a valid listing");
    assert_eq!(
        panes[0].window,
        Some(WindowActivity {
            panes: 1,
            at: 1_700_000_000
        })
    );
    assert_eq!(panes[0].current_command, "claude");

    let shared = interpret_watch_panes(true, &line("2:1700000000")).expect("a valid listing");
    assert_eq!(
        shared[0].window,
        Some(WindowActivity {
            panes: 2,
            at: 1_700_000_000
        })
    );

    for bad in [
        "",
        "1:abc",
        "x:y",
        ":1",
        "1:",
        "1700000000",
        "1:-1",
        "0:1700000000",
    ] {
        let panes = interpret_watch_panes(true, &line(bad)).expect("the line still parses");
        assert_eq!(panes[0].window, None, "{bad:?}");
    }
    assert!(
        interpret_watch_panes(true, "%1 | main | lead | 4321 |  | claude\n").is_none(),
        "the old six-field listing is rejected whole"
    );
}

#[test]
fn the_measured_transport_head_books_throttled_and_a_transcript_quote_does_not() {
    const MEASURED: &str =
        "⏺ API Error: Can not reach the API server — check your internet or DNS (ENOTFOUND)";
    const CHROME: &str = "────────────────────────────────────────────────────────────\n\
                          ❯\n\
                          ────────────────────────────────────────────────────────────\n\
                          \u{20}\u{20}🧠 Opus 5.5 (xhigh)  📁 repo  🌿 main\n\
                          \u{20}\u{20}⏵⏵ bypass permissions on (shift+tab to cycle)";
    let frame = format!("❯ a synthetic prompt\n\n{MEASURED}\n\n{CHROME}");
    assert_eq!(
        throttle_class(&frame, "claude"),
        Some(Throttle::Throttled),
        "the measured #350 row"
    );
    let quoted = format!(
        "❯ a synthetic prompt\n\n  ⎿ API Error: Can not reach the API server — check your internet or DNS (ENOTFOUND)\n\n{CHROME}"
    );
    assert_eq!(
        throttle_class(&quoted, "claude"),
        None,
        "a transcript row quoting the error is no live row"
    );
}

#[test]
fn the_watchdog_doc_names_the_seat_rule() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/internals/watchdog.md");
    let text = std::fs::read_to_string(&path).expect("the watchdog doc");
    for needle in [
        "seat unreachable",
        "window_activity",
        "delivery-abandoned",
        "cross-session",
    ] {
        assert!(text.contains(needle), "the rule doc names {needle:?}");
    }
}
