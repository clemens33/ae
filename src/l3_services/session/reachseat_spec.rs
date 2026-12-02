//! Frozen acceptance (reachseat, round 2) for the read side: the valid
//! booked row projects through the human rollup, the incumbent halves stay
//! theirs, and each named clear is exercised after the stand is established.
//!
//! Install as `src/l3_services/session/reachseat_spec.rs`. Do not edit.

use crate::attention::Reason;
use crate::brief::{self, Need};
use crate::console::deskview;
use crate::desklive::{self, Elapsed, Input};
use crate::digest::{SessionEntry, Status};
use crate::overview;
use crate::session::{AgentRuntime, DEFAULT_UNANSWERED_SECS, SessionRuntime, entry_for};
use crate::time::Timestamp;
use std::fs;
use std::path::{Path, PathBuf};

const L1: &str = "11111111-1111-4111-8111-111111111111";
const L2: &str = "22222222-2222-4222-8222-222222222222";
const SID: &str = "33333333-3333-4333-8333-333333333333";
const NOW: i64 = 1_800_000_000;
const CUT: i64 = NOW - 100;
const CLAUSE: &str = "target stayed busy (composer unreadable)";
const START_REF: &str = "main:11111111-1111-4111-8111-111111111111:700";

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ae-reachseat-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a scratch directory");
        Self(dir)
    }

    fn meta(&self, text: &str) {
        fs::write(self.0.join("meta"), text).expect("a fixture meta");
    }

    fn events(&self, lines: &[String]) {
        let mut body = lines.join("\n");
        body.push('\n');
        fs::write(self.0.join("events.jsonl"), body).expect("a fixture journal");
    }

    fn append(&self, line: &str) {
        crate::store::open(&self.0)
            .append_event(&format!("{line}\n"))
            .expect("the fixture journal append");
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

fn meta(launch: &str) -> String {
    format!(
        "mode=local\norigin=/src\nwork_dir=/src\nsession_id={SID}\nseat.main=lead\n\
         profile.main=claude\nagent_bin.main=claude\nlaunch_id.main={launch}\nlaunch_time.main={}\n",
        CUT - 100
    )
}

fn start(offset: i64, launch: &str, pid: u32) -> String {
    format!(
        r#"{{"ts":"{}","actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"main:{launch}:{pid} - pending","summary":"lead start chose pending"}}"#,
        at(offset)
    )
}

fn refusal(offset: i64, clause: &str) -> String {
    format!(
        r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"current","actor_session_id":"{SID}","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: {clause}; send: status?"}}"#,
        at(offset)
    )
}

fn reach_summary() -> String {
    format!(
        "seat unreachable — 3 refused deliveries within 10m, 3 since the last delivery that landed; newest: {CLAUSE}"
    )
}

fn alert(offset: i64, actor: &str, reference: &str, summary: &str) -> String {
    format!(
        r#"{{"ts":"{}","actor":"{actor}","action":"alert","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"{reference}","summary":"{summary}"}}"#,
        at(offset)
    )
}

fn reach(offset: i64) -> String {
    alert(offset, "watchdog", START_REF, &reach_summary())
}

fn nudge(offset: i64) -> String {
    alert(
        offset,
        "watchdog",
        "",
        "nudge unreachable/occupied — 3 undelivered attempts (idle 5m)",
    )
}

fn dead(offset: i64) -> String {
    alert(
        offset,
        "watchdog",
        "",
        "agent process dead — dropped to shell",
    )
}

fn landing(
    offset: i64,
    actor: &str,
    action: &str,
    reference: Option<&str>,
    launch: Option<&str>,
    summary: &str,
    body: Option<&str>,
) -> String {
    let reference = reference
        .map(|value| format!(r#","ref":"{value}""#))
        .unwrap_or_default();
    let launch = launch
        .map(|launch| format!(r#","target_launch_id":"{launch}""#))
        .unwrap_or_default();
    let body = body
        .map(|body| format!(r#","body_file":"{body}""#))
        .unwrap_or_default();
    format!(
        r#"{{"ts":"{}","actor":"{actor}","actor_slot":"spawned.1","actor_session":"current","actor_session_id":"{SID}","action":"{action}","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}"{reference}{launch},"summary":"{summary}"{body}}}"#,
        at(offset)
    )
}

/// The real producer shape of a pinned tracked ask.
fn pinned_ask(offset: i64, launch: &str) -> String {
    landing(
        offset,
        "worker",
        "ask",
        Some("ae-20261202T000000Z-00000001"),
        Some(launch),
        "status?",
        Some("/m/ask.txt"),
    )
}

/// A pinned ask whose Enter was sent but whose submit was NOT proved.
fn unverifiable_ask(offset: i64, launch: &str) -> String {
    format!(
        r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"current","actor_session_id":"{SID}","action":"ask","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","target_launch_id":"{launch}","summary":"status?","body_file":"/m/ask.txt","unverifiable":"unparseable-input"}}"#,
        at(offset)
    )
}

/// A confirmed ordinary peer send whose USER TEXT quotes the challenge marker.
fn quoted_send(offset: i64) -> String {
    format!(
        r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"current","actor_session_id":"{SID}","action":"send","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"see; refused pre-paste: user text","body_file":"/m/send.txt"}}"#,
        at(offset)
    )
}

fn state(offset: i64, value: &str) -> String {
    state_question(offset, value, "on it")
}

fn state_question(offset: i64, value: &str, summary: &str) -> String {
    format!(
        r#"{{"ts":"{}","actor":"lead","actor_slot":"main","actor_session":"current","actor_session_id":"{SID}","action":"state","ref":"{value}","summary":"{summary}"}}"#,
        at(offset)
    )
}

fn cleared(offset: i64) -> String {
    format!(
        r#"{{"ts":"{}","actor":"watchdog","action":"alert-cleared","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"reachable again — send landed"}}"#,
        at(offset)
    )
}

fn running() -> SessionRuntime {
    SessionRuntime::new(Status::Running)
}

fn running_with(alert: Reason) -> SessionRuntime {
    let mut runtime = running();
    runtime.agents.push(AgentRuntime {
        pane_id: None,
        slot: "main".to_owned(),
        alive: Some(true),
        alert: Some(alert),
        observed: crate::harness_state::HarnessState::Unknown,
    });
    runtime
}

fn entry_with(dir: &Path, runtime: &SessionRuntime) -> SessionEntry {
    entry_for(
        dir,
        "current",
        runtime,
        Timestamp::from_epoch(NOW),
        DEFAULT_UNANSWERED_SECS,
    )
}

fn entry(dir: &Path) -> SessionEntry {
    entry_with(dir, &running())
}

/// The booked fixture up to the stand: one start, three counted refusals and
/// the booked row.
fn booked() -> Vec<String> {
    vec![
        start(-100, L1, 700),
        refusal(-50, CLAUSE),
        refusal(-40, CLAUSE),
        refusal(-30, CLAUSE),
        reach(-20),
    ]
}

/// The F2 LIVE/pin snapshot from the one entry read.
fn live(dir: &Path, entry: &SessionEntry) -> desklive::Live {
    let input = Input {
        entry,
        dir: Some(dir),
        pending: Ok(&[]),
    };
    desklive::from_reads(&[input], "current", Timestamp::from_epoch(NOW), 0)
}

/// The F2 brief/overview card from the one entry read.
fn card(dir: &Path, entry: &SessionEntry) -> brief::Card {
    brief::card_for(entry, dir, None, false, Timestamp::from_epoch(NOW), None)
}

/// The F9 seat's human need: reason, observed age, detail.
fn seat_need(card: &brief::Card) -> (Reason, Option<i64>, String) {
    card.human_needs()
        .find_map(|need| match need {
            Need::Seat {
                owner,
                reason,
                age_secs,
                detail,
            } if owner.as_str() == "lead" => Some((*reason, *age_secs, detail.clone())),
            _ => None,
        })
        .expect("the F9 seat is a human need")
}

/// The overview text and its whitespace-normalized words. The own session is
/// distinct from the card's, and the renderer wraps the need detail, so a
/// phrase can cross a line break.
fn overview_words(card: &brief::Card) -> (String, String) {
    let view = overview::render(std::slice::from_ref(card), "orchestrator");
    let words = view.split_whitespace().collect::<Vec<_>>().join(" ");
    (view, words)
}

// ------------------------------------------------------- the human projection

#[test]
fn a_valid_booked_reach_projects_blocked_on_the_existing_surfaces() {
    let scratch = Scratch::new("reach-blocked");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    let entry = entry(&scratch.0);
    assert_eq!(entry.agents.len(), 1);
    assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
    assert_eq!(entry.attention, Some(Reason::Blocked));
    assert!(
        !entry.agents[0].unreachable,
        "the incumbent nudge failure's bit stays its own"
    );
}

#[test]
fn a_runtime_stale_is_lifted_to_blocked_by_the_projection() {
    let scratch = Scratch::new("reach-runtime-stale");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    let entry = entry_with(&scratch.0, &running_with(Reason::Stale));
    assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
}

#[test]
fn a_journal_stale_is_lifted_to_blocked_and_keeps_its_own_bit() {
    let scratch = Scratch::new("reach-journal-stale");
    scratch.meta(&meta(L1));
    let mut lines = booked();
    lines.insert(4, nudge(-40));
    scratch.events(&lines);
    let entry = entry(&scratch.0);
    assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
    assert!(entry.agents[0].unreachable);
}

#[test]
fn a_declared_waiting_user_survives_the_reach_projection() {
    let scratch = Scratch::new("reach-waiting-user");
    scratch.meta(&meta(L1));
    let mut lines = booked();
    lines.push(state(-10, "waiting-user"));
    scratch.events(&lines);
    let entry = entry(&scratch.0);
    assert_eq!(
        entry.agents[0].reason,
        Some(Reason::WaitingUser),
        "a declared human wait keeps its more actionable rank"
    );
    assert_eq!(entry.attention, Some(Reason::WaitingUser));
}

#[test]
fn a_dead_alert_outranks_the_reach() {
    let scratch = Scratch::new("reach-dead");
    scratch.meta(&meta(L1));
    let mut lines = booked();
    lines.insert(4, dead(-40));
    lines.push(dead(-10));
    scratch.events(&lines);
    let entry = entry(&scratch.0);
    assert_eq!(entry.agents[0].reason, Some(Reason::Dead));
}

#[test]
fn an_invalid_row_neither_stands_nor_suppresses_a_valid_booking() {
    let invalid_only = Scratch::new("reach-invalid-only");
    invalid_only.meta(&meta(L1));
    let mut lines = booked();
    lines.pop();
    lines.push(alert(-20, "lead", START_REF, &reach_summary()));
    invalid_only.events(&lines);
    assert_ne!(
        entry(&invalid_only.0).agents[0].reason,
        Some(Reason::Blocked),
        "a foreign actor's head row is no verdict"
    );

    let both = Scratch::new("reach-invalid-plus-valid");
    both.meta(&meta(L1));
    let mut lines = booked();
    lines.insert(4, alert(-40, "lead", START_REF, &reach_summary()));
    both.events(&lines);
    assert_eq!(
        entry(&both.0).agents[0].reason,
        Some(Reason::Blocked),
        "the invalid row does not suppress the valid booking"
    );
}

// ------------------------------------------------------- the named clears

#[test]
fn a_pinned_ask_clears_the_reach() {
    let scratch = Scratch::new("reach-pinned-ask");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(
        entry(&scratch.0).agents[0].reason,
        Some(Reason::Blocked),
        "the fixture stood before the landing"
    );
    scratch.append(&pinned_ask(-10, L1));
    assert_ne!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
}

#[test]
fn an_unverifiable_pinned_ask_does_not_clear_the_reach() {
    let scratch = Scratch::new("reach-unverifiable");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.append(&unverifiable_ask(-10, L1));
    assert_eq!(
        entry(&scratch.0).agents[0].reason,
        Some(Reason::Blocked),
        "Enter sent without a proved submit neither clears nor counts"
    );
}

#[test]
fn a_confirmed_peer_send_quoting_the_marker_clears_the_reach() {
    let scratch = Scratch::new("reach-quoted-send");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.append(&quoted_send(-10));
    assert_ne!(
        entry(&scratch.0).agents[0].reason,
        Some(Reason::Blocked),
        "the marker is only the four watchdog actions' marker, not user text"
    );
}

#[test]
fn a_pinned_ask_for_another_launch_does_not_clear_the_reach() {
    let scratch = Scratch::new("reach-other-launch");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.append(&pinned_ask(-10, L2));
    assert_eq!(
        entry(&scratch.0).agents[0].reason,
        Some(Reason::Blocked),
        "another incarnation's ask proves nothing"
    );
}

#[test]
fn a_watchdog_landing_outside_events_landed_clears_the_reach() {
    let scratch = Scratch::new("reach-sweep");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.append(&landing(
        -10,
        "watchdog",
        "sweep-nudge",
        Some("overview:k"),
        None,
        "fleet overview changed",
        None,
    ));
    assert_ne!(
        entry(&scratch.0).agents[0].reason,
        Some(Reason::Blocked),
        "the independent landing set sees the sweep row"
    );
}

#[test]
fn a_pre_paste_refusal_and_relay_rows_do_not_clear_the_reach() {
    let scratch = Scratch::new("reach-refusals");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.append(&landing(
        -12,
        "watchdog",
        "done-challenge",
        Some("launch-1"),
        None,
        "done challenge; refused pre-paste: dead pane",
        None,
    ));
    scratch.append(&landing(-11, "lead", "relay", None, None, "relayed", None));
    scratch.append(&landing(
        -10,
        "lead",
        "relay",
        Some("ae-20261202T000000Z-00000002"),
        None,
        "relayed",
        None,
    ));
    assert_eq!(
        entry(&scratch.0).agents[0].reason,
        Some(Reason::Blocked),
        "a pre-paste refusal and every relay audit are no recovery; only a real target-side ask is"
    );
}

#[test]
fn an_unconfirmed_submit_and_an_unpinned_landing_at_the_cut_do_not_clear() {
    let scratch = Scratch::new("reach-non-landings");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.append(&landing(
        -12,
        "worker",
        "send",
        None,
        None,
        "[unconfirmed] status?",
        None,
    ));
    scratch.append(&landing(
        -100, "worker", "send", None, None, "status?", None,
    ));
    assert_eq!(
        entry(&scratch.0).agents[0].reason,
        Some(Reason::Blocked),
        "an unconfirmed submit and a row stamped at the cut prove nothing"
    );
}

#[test]
fn the_seats_own_activity_and_an_incumbent_clear_do_not_clear_the_reach() {
    let scratch = Scratch::new("reach-own-activity");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.append(&state(-10, "working"));
    scratch.append(&cleared(-9));
    assert_eq!(
        entry(&scratch.0).agents[0].reason,
        Some(Reason::Blocked),
        "a seat that acts but takes no delivery is not reachable"
    );
}

#[test]
fn a_new_conversation_start_retires_the_stand() {
    let scratch = Scratch::new("reach-new-start");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.append(&start(-10, L1, 800));
    assert_ne!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
}

#[test]
fn a_meta_launch_change_retires_the_stand() {
    let scratch = Scratch::new("reach-token");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.meta(&meta(L2));
    assert_ne!(
        entry(&scratch.0).agents[0].reason,
        Some(Reason::Blocked),
        "the journal's start no longer names the meta's launch"
    );
}

#[test]
fn a_retired_seat_and_an_ended_journal_show_no_reach() {
    let scratch = Scratch::new("reach-retired");
    scratch.meta(&meta(L1));
    scratch.events(&booked());
    assert_eq!(entry(&scratch.0).agents[0].reason, Some(Reason::Blocked));
    scratch.meta(
        "mode=local\norigin=/src\nwork_dir=/src\nsession_id=33333333-3333-4333-8333-333333333333\n\
         profile.main=claude\nagent_bin.main=claude\n",
    );
    assert!(
        entry(&scratch.0).agents.is_empty(),
        "the roster dropped the seat"
    );

    let ended = Scratch::new("reach-ended");
    ended.meta(&meta(L1));
    ended.events(&booked());
    assert_eq!(entry(&ended.0).agents[0].reason, Some(Reason::Blocked));
    ended.events(&[]);
    assert!(
        entry(&ended.0)
            .agents
            .iter()
            .all(|agent| agent.reason.is_none())
    );
}

// ------------------------------------------------------- the F2 surface arms

/// The leading words a surface must show before its declared suffix; the
/// `desklive` row clips its detail, so the arm asserts this stable opening.
const REACH_LEAD: &str = "seat unreachable — 3 refused deliveries";

#[test]
fn the_f9_alert_leads_live_and_pin_with_the_declared_blocked_state() {
    let scratch = Scratch::new("reach-f2-live-blocked");
    scratch.meta(&meta(L1));
    let mut lines = booked();
    lines.push(state(-10, "blocked"));
    scratch.events(&lines);
    let entry = entry(&scratch.0);
    assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
    let observed = entry.agents[0]
        .observed_attention
        .as_ref()
        .expect("the F9 record is the observed attention");
    assert_eq!(observed.reason, Reason::Blocked);
    assert_eq!(
        observed
            .record
            .as_ref()
            .map(|record| record.summary.as_str()),
        Some(reach_summary().as_str())
    );
    let live = live(&scratch.0, &entry);
    let age = desklive::rows(&live, Elapsed::Age);
    assert!(
        age.iter()
            .any(|row| row.contains(REACH_LEAD) && row.contains(" · declared blocked")),
        "{age:?}"
    );
    let pin = desklive::rows(&live, Elapsed::Since);
    assert!(pin.iter().any(|row| row.contains(REACH_LEAD)), "{pin:?}");
    assert!(
        !pin.iter().any(|row| row.contains("declared")),
        "the pin carries no declared suffix: {pin:?}"
    );
    let board = deskview::live_text(&live, None);
    assert!(
        board.contains(REACH_LEAD) && board.contains(" · declared blocked"),
        "{board}"
    );
}

#[test]
fn the_f9_alert_leads_brief_and_overview_with_the_declared_blocked_reason() {
    let scratch = Scratch::new("reach-f2-blocked");
    scratch.meta(&meta(L1));
    let mut lines = booked();
    lines.push(state(-10, "blocked"));
    scratch.events(&lines);
    let entry = entry(&scratch.0);
    let summary = reach_summary();
    let card = card(&scratch.0, &entry);
    let (reason, age, detail) = seat_need(&card);
    assert_eq!(reason, Reason::Blocked);
    assert_eq!(age, Some(20), "the observed record's own age");
    assert_eq!(detail, format!("{summary} · blocked: on it"));
    let (view, words) = overview_words(&card);
    assert!(
        words.contains(REACH_LEAD) && words.contains("blocked: on it"),
        "{view}"
    );
}

#[test]
fn the_f9_alert_leads_brief_and_overview_with_the_declared_waiting_user_question() {
    let scratch = Scratch::new("reach-f2-waiting-user");
    scratch.meta(&meta(L1));
    let mut lines = booked();
    lines.push(state_question(-10, "waiting-user", "which vendor?"));
    scratch.events(&lines);
    let entry = entry(&scratch.0);
    assert_eq!(entry.agents[0].reason, Some(Reason::WaitingUser));
    let observed = entry.agents[0]
        .observed_attention
        .as_ref()
        .expect("the F9 record is the observed attention");
    assert_eq!(
        observed.reason,
        Reason::Blocked,
        "the observed reason is the F9 record's, independent of the declaration"
    );
    assert_eq!(
        entry.agents[0].reason,
        Some(Reason::WaitingUser),
        "the combined reason keeps the declared waiting-user"
    );
    let summary = reach_summary();
    let card = card(&scratch.0, &entry);
    let (reason, age, detail) = seat_need(&card);
    assert_eq!(reason, Reason::WaitingUser);
    assert_eq!(age, Some(20));
    assert_eq!(detail, format!("{summary} · waiting-user: which vendor?"));
    let (view, words) = overview_words(&card);
    assert!(
        words.contains(REACH_LEAD) && words.contains("waiting-user: which vendor?"),
        "{view}"
    );
    let live = live(&scratch.0, &entry);
    let age_rows = desklive::rows(&live, Elapsed::Age);
    assert!(
        age_rows.iter().any(|row| row.contains("blocked")
            && row.contains(REACH_LEAD)
            && row.contains(" · declared waiting-user")),
        "LIVE leads with the observed blocked record, then the declared state: {age_rows:?}"
    );
}
