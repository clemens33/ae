//! Frozen seenstate acceptance: an observed seat condition leads the text surfaces.
//!
//! INSTALL (driver, byte-identical): copy to `tests/it/seenstate_spec.rs`, add
//! `mod seenstate_spec;` to `tests/it/main.rs` in its sorted place, and append
//! the one pin test to `src/l3_services/telegram/tests/desk_telegram_spec.rs`.
//! Oracle: `.local/brief-seenstate.md` items 1-3, the audit F2 evidence and the
//! review thread `review-20261202T130841Z-bd424f6c`. Never the code under test.
//!
//! Existing API only: on base 90728ca8d this file COMPILES, and every observed
//! arm fails at runtime. It pins `desklive::Input`'s three fields on purpose:
//! the observed facts must ride `AgentEntry`, never a second journal read.
//!
//! Clock: `NOW` = `1_780_000_000` = `2026-05-28T20:26:40Z`. Every stamp below is
//! that instant minus a stated whole number of seconds.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "fixtures build and inspect real directories under an owned scratch root"
)]

use std::fs;
use std::path::{Path, PathBuf};

use ae::attention::Reason;
use ae::brief::{self, Need};
use ae::console::deskview;
use ae::desklive::{self, Elapsed, Input};
use ae::digest::{SessionEntry, Status};
use ae::events::Event;
use ae::overview;
use ae::session::{AgentRuntime, DEFAULT_UNANSWERED_SECS, SessionRuntime, entry_for};
use ae::time::Timestamp;
use ae::watchdog::{self as dog, QuietKind, WaitProgress, WaitState};

use super::cli::OwnedScratch;

/// 2026-05-28T20:26:40Z.
const NOW: i64 = 1_780_000_000;
/// The session every fixture plants. Never the own session.
const SESSION: &str = "live";
/// The one recorded prompt question, as the watchdog writes it.
const PROMPT: &str = "Trust this folder? — press: 1";

fn at(ago: i64) -> String {
    Timestamp::from_epoch(NOW - ago).to_string()
}

fn event(ago: i64, actor: &str, action: &str, fields: &str) -> String {
    let ts = at(ago);
    format!(r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}"{fields}}}"#)
}

/// The declaration every fixture starts from: `lead` declared `working` 2 h
/// ago. Its words are what an observed row must stop printing.
fn working_declaration() -> String {
    event(
        7_200,
        "lead",
        "state",
        r#","ref":"working","summary":"on the release gate""#,
    )
}

/// A standing trust dialog for `seat`, `ago` seconds old.
fn prompt(seat: &str, ago: i64) -> String {
    let fields = format!(r#","target":"{seat}","summary":"{PROMPT}""#);
    event(ago, "watchdog", "human-prompt", &fields)
}

/// The journal record that clears a standing prompt for `seat`.
fn prompt_cleared(seat: &str, ago: i64) -> String {
    let fields = format!(r#","target":"{seat}","summary":"cleared""#);
    event(ago, "watchdog", "human-prompt-cleared", &fields)
}

/// A standing dead alert for `seat`, `ago` seconds old.
fn dead_alert(seat: &str, ago: i64) -> String {
    let fields = format!(r#","target":"{seat}","summary":"agent process dead — dropped to shell""#);
    event(ago, "watchdog", "alert", &fields)
}

/// A standing usage limit for `seat`, `ago` seconds old.
fn limit_alert(seat: &str, ago: i64) -> String {
    let fields = format!(
        r#","target":"{seat}","summary":"vendor usage limit reached — waits for a reset or a re-login""#
    );
    event(ago, "watchdog", "limit", &fields)
}

/// A suspected expired login for `seat`, `ago` seconds old.
fn suspected_login(seat: &str, ago: i64) -> String {
    let fields = format!(
        r#","target":"{seat}","target_slot":"main","target_session":"live","ref":"login:start:1","summary":"the seat's login may have expired (provisional)""#
    );
    event(ago, "watchdog", "login-suspected", &fields)
}

fn meta(roster: &[(&str, &str)]) -> String {
    let mut text = "mode=local\norigin=/src\nwork_dir=/src\n".to_owned();
    for (slot, agent) in roster {
        text.push_str("seat.");
        text.push_str(slot);
        text.push('=');
        text.push_str(agent);
        text.push_str("\nprofile.");
        text.push_str(slot);
        text.push_str("=claude\n");
    }
    text
}

/// A durable session directory `entry_for` and `card_for` can read.
fn plant(tag: &str, roster: &[(&str, &str)], events: &[String]) -> PathBuf {
    let root = OwnedScratch::root("seenstate", tag).keep();
    let dir = root.join("sessions").join(SESSION);
    fs::create_dir_all(&dir).expect("the session dir");
    fs::write(dir.join("meta"), meta(roster)).expect("a planted meta");
    let mut body = events.join("\n");
    body.push('\n');
    fs::write(dir.join("events.jsonl"), body).expect("a planted journal");
    dir
}

fn running() -> SessionRuntime {
    SessionRuntime::new(Status::Running)
}

fn entry(dir: &Path, runtime: &SessionRuntime) -> SessionEntry {
    entry_for(
        dir,
        SESSION,
        runtime,
        Timestamp::from_epoch(NOW),
        DEFAULT_UNANSWERED_SECS,
    )
}

fn snapshot(dir: &Path, runtime: &SessionRuntime) -> desklive::Live {
    let entry = entry(dir, runtime);
    let input = Input {
        entry: &entry,
        dir: Some(dir),
        pending: Ok(&[]),
    };
    desklive::from_reads(&[input], "orchestrator", Timestamp::from_epoch(NOW), 0)
}

/// `/board`'s live part for the fixture.
fn board(dir: &Path, runtime: &SessionRuntime) -> String {
    deskview::live_text(&snapshot(dir, runtime), None)
}

#[test]
fn a_standing_prompt_leads_the_board_row_and_keeps_the_declaration() {
    let dir = plant(
        "board-prompt",
        &[("main", "lead")],
        &[working_declaration(), prompt("lead", 720)],
    );
    let board = board(&dir, &running());
    assert!(
        board.contains(
            "  lead  human prompt  12m  Trust this folder? — press: 1 · declared working"
        ),
        "{board}"
    );
    assert!(!board.contains("on the release gate"), "{board}");
    assert!(board.contains("running workers: 0"), "{board}");
}

#[test]
fn the_pin_row_names_the_observed_condition_without_the_declaration() {
    let dir = plant(
        "pin-prompt",
        &[("main", "lead")],
        &[working_declaration(), prompt("lead", 720)],
    );
    let live = snapshot(&dir, &running());
    let rows = desklive::rows(&live, Elapsed::Since);
    let stamp = at(720);
    let clock = &stamp[11..16];
    let want = format!("  lead  human prompt  since {clock}  Trust this folder? — press: 1");
    assert!(rows.contains(&want), "{rows:?}");
    assert!(
        !rows.iter().any(|row| row.contains("declared")),
        "the pin carries no declared suffix: {rows:?}"
    );
}

#[test]
fn a_dead_alert_leads_with_the_records_words_and_age() {
    let dir = plant(
        "board-dead",
        &[("main", "lead")],
        &[working_declaration(), dead_alert("lead", 300)],
    );
    let board = board(&dir, &running());
    assert!(
        board
            .contains("  lead  dead  5m  agent process dead — dropped to shell · declared working"),
        "{board}"
    );
    assert!(!board.contains("on the release gate"), "{board}");
}

#[test]
fn a_usage_limit_leads_with_its_observed_age_and_words() {
    let dir = plant(
        "board-limit",
        &[("main", "lead")],
        &[working_declaration(), limit_alert("lead", 600)],
    );
    let board = board(&dir, &running());
    assert!(
        board.contains(
            "  lead  limit  10m  vendor usage limit reached — waits for a reset or a re-login · declared working"
        ),
        "{board}"
    );
}

#[test]
fn a_runtime_only_dead_seat_shows_dead_with_no_time_and_no_detail() {
    let dir = plant(
        "board-runtime-dead",
        &[("main", "lead")],
        &[working_declaration()],
    );
    let mut runtime = running();
    runtime.agents = vec![AgentRuntime {
        pane_id: None,
        slot: "main".to_owned(),
        alive: Some(false),
        alert: Some(Reason::Dead),
        observed: ae::harness_state::HarnessState::Unknown,
    }];
    let board = board(&dir, &runtime);
    assert!(
        board.contains("  lead  dead  - · declared working"),
        "{board}"
    );
    assert!(!board.contains("on the release gate"), "{board}");
}

#[test]
fn the_worst_observed_condition_leads_and_the_lower_record_gives_no_words() {
    let dir = plant(
        "board-precedence",
        &[("main", "lead")],
        &[working_declaration(), prompt("lead", 720)],
    );
    let mut runtime = running();
    runtime.agents = vec![AgentRuntime {
        pane_id: None,
        slot: "main".to_owned(),
        alive: Some(false),
        alert: Some(Reason::Dead),
        observed: ae::harness_state::HarnessState::Unknown,
    }];
    let board = board(&dir, &runtime);
    assert!(
        board.contains("  lead  dead  - · declared working"),
        "{board}"
    );
    assert!(!board.contains("human prompt"), "{board}");
    assert!(!board.contains(PROMPT), "{board}");
}

#[test]
fn a_suspected_login_leads_with_its_onset_age() {
    let dir = plant(
        "board-login",
        &[("main", "lead")],
        &[working_declaration(), suspected_login("lead", 720)],
    );
    let board = board(&dir, &running());
    assert!(board.contains("  lead  suspected login  12m"), "{board}");
    assert!(!board.contains("on the release gate"), "{board}");
}

#[test]
fn a_cleared_prompt_returns_the_board_row_to_the_declaration() {
    let dir = plant(
        "board-cleared",
        &[("main", "lead")],
        &[
            working_declaration(),
            prompt("lead", 720),
            prompt_cleared("lead", 60),
        ],
    );
    let board = board(&dir, &running());
    assert!(
        board.contains("  lead  working  2h  on the release gate"),
        "{board}"
    );
    assert!(!board.contains("human prompt"), "{board}");
}

#[test]
fn an_observed_seat_keeps_its_place_and_the_worker_count_stays_declared() {
    let dir = plant(
        "board-order",
        &[
            ("main", "lead"),
            ("spawned.0", "scout"),
            ("spawned.1", "closed"),
        ],
        &[
            event(
                7_200,
                "lead",
                "state",
                r#","ref":"waiting-user","summary":"amber decision""#,
            ),
            event(
                7_000,
                "scout",
                "state",
                r#","ref":"working","summary":"scout evidence""#,
            ),
            event(
                6_800,
                "closed",
                "state",
                r#","ref":"done","summary":"closed out""#,
            ),
            prompt("lead", 900),
            prompt("scout", 300),
        ],
    );
    let board = board(&dir, &running());
    let position = |name: &str| {
        board
            .lines()
            .position(|line| line.starts_with(&format!("  {name}  ")))
            .unwrap_or_else(|| panic!("a {name} row: {board}"))
    };
    assert!(position("lead") < position("scout"), "{board}");
    assert!(position("scout") < position("closed"), "{board}");
    assert!(board.contains("  lead  human prompt"), "{board}");
    assert!(board.contains("  scout  human prompt"), "{board}");
    assert!(
        board.contains("running workers: 1"),
        "a dialog-held declared worker still counts as declared: {board}"
    );
}

#[test]
fn a_card_need_takes_the_alerts_detail_and_age_not_the_declaration() {
    let dir = plant(
        "card-prompt",
        &[("main", "lead"), ("spawned.0", "oak")],
        &[
            working_declaration(),
            event(
                7_000,
                "oak",
                "state",
                r#","ref":"working","summary":"oak checks""#,
            ),
            prompt("lead", 720),
        ],
    );
    let entry = entry(&dir, &running());
    let card = brief::card_for(&entry, &dir, None, false, Timestamp::from_epoch(NOW), None);
    let need = card
        .human_needs()
        .find_map(|need| match need {
            Need::Seat {
                owner,
                reason,
                age_secs,
                detail,
            } if owner.as_str() == "lead" => Some((*reason, *age_secs, detail.clone())),
            _ => None,
        })
        .expect("the observed seat is a human need");
    assert_eq!(need, (Reason::Blocked, Some(720), PROMPT.to_owned()));

    let view = overview::render(std::slice::from_ref(&card), "orchestrator");
    let (needs, working) = view.split_once("\nWORKING\n").expect("both sections");
    assert!(needs.contains("lead"), "{view}");
    assert!(needs.contains("12m"), "{view}");
    assert!(needs.contains(PROMPT), "{view}");
    assert!(working.contains("oak"), "{view}");
    assert!(
        !working.contains("lead"),
        "an observed seat is not also working: {view}"
    );
    assert!(!view.contains("on the release gate"), "{view}");
}

#[test]
fn a_cleared_prompt_returns_the_overview_working_row() {
    let dir = plant(
        "overview-cleared",
        &[("main", "lead"), ("spawned.0", "oak")],
        &[
            working_declaration(),
            event(
                7_000,
                "oak",
                "state",
                r#","ref":"working","summary":"oak checks""#,
            ),
            prompt("lead", 720),
            prompt_cleared("lead", 60),
        ],
    );
    let entry = entry(&dir, &running());
    let card = brief::card_for(&entry, &dir, None, false, Timestamp::from_epoch(NOW), None);
    let view = overview::render(std::slice::from_ref(&card), "orchestrator");
    assert!(!view.contains("NEEDS YOU"), "{view}");
    assert!(!view.contains(PROMPT), "{view}");
    assert!(
        view.lines().any(|line| line.contains("lead")),
        "the cleared seat is working again: {view}"
    );
}

#[test]
fn a_declared_block_keeps_its_declared_detail() {
    let dir = plant(
        "declared-block",
        &[("main", "lead")],
        &[event(
            7_200,
            "lead",
            "state",
            r#","ref":"blocked","summary":"waiting on the vendor""#,
        )],
    );
    let entry = entry(&dir, &running());
    let card = brief::card_for(&entry, &dir, None, false, Timestamp::from_epoch(NOW), None);
    let need = card
        .human_needs()
        .find_map(|need| match need {
            Need::Seat {
                owner,
                reason,
                age_secs,
                detail,
            } if owner.as_str() == "lead" => Some((*reason, *age_secs, detail.clone())),
            _ => None,
        })
        .expect("a declared human need");
    assert_eq!(
        need,
        (
            Reason::Blocked,
            Some(7_200),
            "waiting on the vendor".to_owned()
        )
    );
    let view = overview::render(std::slice::from_ref(&card), "orchestrator");
    assert!(view.contains("waiting on the vendor"), "{view}");
}

/// H29: retirement ends a seat's declaration for any successor; a relaunch does not.
#[test]
fn a_reused_name_and_slot_inherits_no_blocked_declaration() {
    // Row shapes: `state::event_body_of` and the `retire`, `spawn` and `relaunch` writers.
    let says = |ago, who, value: &str, launch: &str| {
        let fields = format!(r#","ref":"{value}","actor_launch_id":"{launch}""#);
        event(ago, who, "state", &fields)
    };
    let row = |ago, action, name: &str, slot: &str| {
        let fields = format!(r#","target":"{name}","target_slot":"{slot}""#);
        event(ago, "lead", action, &fields)
    };
    let old = says(900, "older", "blocked", "old");
    let same = says(900, "older", "blocked", "new");
    let born = event(700, "lead", "spawn", r#","target":"older""#);
    let gone = row(800, "retire", "older", "spawned.0");
    let pre = row(1_000, "retire", "older", "spawned.0");
    let kept = row(800, "relaunch", "older", "spawned.0");
    let other = row(800, "retire", "other", "spawned.1");
    let moved = row(800, "retire", "older", "spawned.1");
    let anew = says(400, "older", "blocked", "new");
    let asks = says(900, "lead", "waiting-user", "new");
    let held = Some((QuietKind::Blocked, "blocked", Reason::Blocked));
    let user = Some((QuietKind::WaitingUser, "waiting-user", Reason::WaitingUser));
    let roster = [("main", "lead"), ("spawned.0", "older")];
    let cases = [
        ("replaced", vec![&pre, &old, &gone, &born], None, None),
        ("moved slot", vec![&old, &moved, &born], None, None),
        ("relaunched", vec![&same, &kept], held, Some(900)),
        ("pre-launch", vec![&old], held, Some(900)),
        ("other gone", vec![&old, &other], held, Some(900)),
        (
            "said anew",
            vec![&old, &gone, &born, &anew],
            held,
            Some(400),
        ),
        ("retirer", vec![&asks, &gone], user, None),
    ];
    for (why, journal, want, age) in cases {
        let journal: Vec<String> = journal.into_iter().cloned().collect();
        let dir = plant(&format!("h29-{}", &why[..3]), &roster, &journal);
        let ids = meta(&roster) + "launch_id.main=new\nlaunch_id.spawned.0=new\n";
        fs::write(dir.join("meta"), ids).expect("the launch ids");
        let events = journal
            .iter()
            .map(|line| Event::parse_line(line).expect("a row"));
        let events: Vec<Event> = events.collect();
        let at = usize::from(want != user);
        let (slot, name) = roster[at];
        let found = dog::latest_relevant_event(&events, SESSION, slot, name);
        let quiet = found.and_then(|found| dog::quiet_reason(&found));
        assert_eq!(quiet, want.map(|want| want.0), "{why}: daemon quiet");
        let (now, state) = (Timestamp::from_epoch(NOW), WaitState::Blocked);
        let launch = Some("new");
        let told = dog::wait_progress(&events, SESSION, slot, name, launch, now, 300, 2, state);
        let due = match told {
            WaitProgress::None => None,
            WaitProgress::ChallengeDue { wait_age_secs, .. } => Some(wait_age_secs),
            _ => Some(0),
        };
        assert_eq!(due, age, "{why}: daemon challenge");
        let seat = entry(&dir, &running()).agents.swap_remove(at);
        let shown = seat.state.as_deref().zip(seat.reason);
        assert_eq!(shown, want.map(|want| (want.1, want.2)), "{why}: ae list");
    }
}
