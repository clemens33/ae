//! Driver tests (reachseat on F2): a standing seat-level unreachable row
//! (F9) is one `blocked` candidate of the observed attention choice, so the
//! brief's needs and desk LIVE lead with its booked words, it beats an
//! incumbent `stale` reading, and a higher observed reason keeps its own.

use std::fs;
use std::path::{Path, PathBuf};

use crate::attention::Reason;
use crate::brief::Need;
use crate::desklive::{self, Elapsed, Input};
use crate::digest::{SessionEntry, Status};
use crate::session::{AgentRuntime, DEFAULT_UNANSWERED_SECS, SessionRuntime, entry_for};
use crate::time::Timestamp;

const LAUNCH: &str = "11111111-1111-4111-8111-111111111111";
const SID: &str = "33333333-3333-4333-8333-333333333333";
const NOW: i64 = 1_800_000_000;
const REACH: &str = "seat unreachable — 3 refused deliveries within 10m, 3 since the last delivery that landed; newest: target stayed busy (composer unreadable)";
const NUDGE: &str = "nudge unreachable/occupied — 3 undelivered attempts (idle 5m)";

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str, lines: &[String]) -> Self {
        let dir =
            std::env::temp_dir().join(format!("ae-reach-observed-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a scratch directory");
        fs::write(
            dir.join("meta"),
            format!(
                "mode=local\norigin=/src\nwork_dir=/src\nsession_id={SID}\nseat.main=lead\n\
                 profile.main=claude\nagent_bin.main=claude\nlaunch_id.main={LAUNCH}\n\
                 launch_time.main={}\n",
                NOW - 200
            ),
        )
        .expect("a fixture meta");
        let mut body = lines.join("\n");
        body.push('\n');
        fs::write(dir.join("events.jsonl"), body).expect("a fixture journal");
        Self(dir)
    }

    fn entry(&self, runtime: &SessionRuntime) -> SessionEntry {
        entry_for(
            &self.0,
            "current",
            runtime,
            Timestamp::from_epoch(NOW),
            DEFAULT_UNANSWERED_SECS,
        )
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn at(offset: i64) -> String {
    Timestamp::from_epoch(NOW + offset).to_string()
}

fn start() -> String {
    format!(
        r#"{{"ts":"{}","actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"main:{LAUNCH}:700 - pending","summary":"lead start chose pending"}}"#,
        at(-100)
    )
}

fn refusal(offset: i64) -> String {
    format!(
        r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"current","actor_session_id":"{SID}","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: target stayed busy (composer unreadable); send: status?"}}"#,
        at(offset)
    )
}

fn alert(offset: i64, reference: &str, summary: &str) -> String {
    format!(
        r#"{{"ts":"{}","actor":"watchdog","action":"alert","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"{reference}","summary":"{summary}"}}"#,
        at(offset)
    )
}

/// One start, three counted refusals, the incumbent `stale` nudge failure and,
/// when `booked`, the F9 row under the current start key.
fn journal(booked: bool) -> Vec<String> {
    let mut lines = vec![
        start(),
        refusal(-50),
        refusal(-40),
        alert(-35, "", NUDGE),
        refusal(-30),
    ];
    if booked {
        lines.push(alert(-20, &format!("main:{LAUNCH}:700"), REACH));
    }
    lines
}

fn running() -> SessionRuntime {
    SessionRuntime::new(Status::Running)
}

fn live_rows(entry: &SessionEntry, dir: &Path) -> Vec<String> {
    let live = desklive::from_reads(
        &[Input {
            entry,
            dir: Some(dir),
            pending: Ok(&[]),
        }],
        "orchestrator",
        Timestamp::from_epoch(NOW),
        0,
    );
    desklive::rows(&live, Elapsed::Since)
}

fn seat_need(entry: &SessionEntry, dir: &Path) -> Option<(Reason, String)> {
    let card = crate::brief::card_for(entry, dir, None, false, Timestamp::from_epoch(NOW), None);
    card.needs.iter().find_map(|need| match need {
        Need::Seat {
            owner,
            reason,
            detail,
            ..
        } if owner == "lead" => Some((*reason, detail.clone())),
        _ => None,
    })
}

#[test]
fn an_incumbent_stale_reading_of_an_unreachable_lead_is_shown_and_claims_the_owner() {
    let scratch = Scratch::new("stale-only", &journal(false));
    let entry = scratch.entry(&running());
    let observed = entry.agents[0]
        .observed_attention
        .clone()
        .expect("the incumbent reading is observed");
    assert_eq!(observed.reason, Reason::Stale);
    let record = observed.record.expect("the nudge failure is the record");
    assert_eq!(record.summary, NUDGE);
    assert!(!record.seat_unreachable, "an incumbent alert is not F9");
    assert!(
        seat_need(&entry, &scratch.0).is_some(),
        "an unreachable lead claims the owner"
    );
    let rows = live_rows(&entry, &scratch.0);
    assert!(
        rows.iter().any(|row| row.contains("lead  stale")),
        "{rows:?}"
    );
}

#[test]
fn a_standing_reach_row_beats_the_stale_reading_with_its_booked_words() {
    let scratch = Scratch::new("reach-over-stale", &journal(true));
    let entry = scratch.entry(&running());
    let observed = entry.agents[0]
        .observed_attention
        .clone()
        .expect("the reach row is observed");
    assert_eq!(observed.reason, Reason::Blocked);
    let record = observed.record.expect("the reach row is the record");
    assert_eq!(record.action, "alert");
    assert_eq!(record.summary, REACH);
    assert_eq!(record.at, Timestamp::from_epoch(NOW - 20));
    assert!(record.seat_unreachable, "the record is the standing F9 row");

    assert_eq!(
        seat_need(&entry, &scratch.0),
        Some((Reason::Blocked, REACH.to_owned())),
        "the brief needs line names the reach row, not a declaration"
    );
    let rows = live_rows(&entry, &scratch.0);
    let row = rows
        .iter()
        .find(|row| row.contains("lead  blocked"))
        .unwrap_or_else(|| panic!("LIVE leads with blocked: {rows:?}"));
    assert!(row.contains("seat unreachable"), "{row}");
}

#[test]
fn a_runtime_stale_does_not_hide_the_reach_row() {
    let scratch = Scratch::new("reach-runtime-stale", &journal(true));
    let mut runtime = running();
    runtime.agents.push(AgentRuntime {
        pane_id: None,
        slot: "main".to_owned(),
        alive: Some(true),
        alert: Some(Reason::Stale),
        observed: crate::harness_state::HarnessState::Unknown,
    });
    let entry = scratch.entry(&runtime);
    let observed = entry.agents[0]
        .observed_attention
        .clone()
        .expect("observed");
    assert_eq!(observed.reason, Reason::Blocked);
    assert_eq!(
        observed.record.map(|record| record.summary).as_deref(),
        Some(REACH)
    );
}

#[test]
fn a_higher_observed_reason_keeps_its_own_over_the_reach_row() {
    let scratch = Scratch::new("reach-under-dead", &journal(true));
    let mut runtime = running();
    runtime.agents.push(AgentRuntime {
        pane_id: None,
        slot: "main".to_owned(),
        alive: Some(false),
        alert: Some(Reason::Dead),
        observed: crate::harness_state::HarnessState::Unknown,
    });
    let entry = scratch.entry(&runtime);
    let observed = entry.agents[0]
        .observed_attention
        .clone()
        .expect("observed");
    assert_eq!(observed.reason, Reason::Dead);
    assert_eq!(observed.record, None, "a runtime death names no record");
}

#[test]
fn a_reach_row_over_a_fresh_wait_is_blocked_but_never_past_its_ceiling() {
    let mut lines = journal(true);
    lines.push(format!(
        r#"{{"ts":"{}","actor":"lead","actor_slot":"main","actor_session":"current","actor_session_id":"{SID}","action":"state","ref":"waiting-agent","summary":"on colead"}}"#,
        at(-10)
    ));
    let scratch = Scratch::new("reach-fresh-wait", &lines);
    let entry = scratch.entry(&running());
    let seat = &entry.agents[0];
    assert_eq!(seat.state.as_deref(), Some("waiting-agent"));
    assert_eq!(
        seat.reason,
        Some(Reason::Blocked),
        "the reach row reads blocked"
    );
    assert!(!seat.ceiling, "a fresh wait is not past its ceiling");
}
