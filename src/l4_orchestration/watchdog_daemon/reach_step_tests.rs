//! Driver tests (reachseat): each guard of [`super::Cycle::reach_step`] holds
//! a due booking on its own. The control books once with every guard clear,
//! so a held case proves the guard and not a missing fixture fact.

use std::fs;
use std::path::PathBuf;

use super::super::{Cycle, Knobs, PaneState, SendHelper, read_events};
use super::{Seat, Sight};
use crate::events::{SEAT_UNREACHABLE, SessionKey};
use crate::inventory::ServerId;
use crate::time::Timestamp;
use crate::tmux::WindowActivity;

const LAUNCH: &str = "11111111-1111-4111-8111-111111111111";
const SID: &str = "33333333-3333-4333-8333-333333333333";
const NOW: i64 = 1_800_000_000;

fn start() -> String {
    format!("main:{LAUNCH}:700")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str, lines: &[String]) -> Self {
        let dir = std::env::temp_dir().join(format!("ae-reach-step-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a scratch directory");
        fs::write(
            dir.join("meta"),
            format!(
                "mode=local\norigin=/src\nwork_dir=/src\nsession_id={SID}\nseat.main=lead\n\
                 profile.main=claude\nagent_bin.main=claude\nlaunch_id.main={LAUNCH}\n\
                 launch_time.main={}\n",
                NOW - 300
            ),
        )
        .expect("a fixture meta");
        let mut body = lines.join("\n");
        body.push('\n');
        fs::write(dir.join("events.jsonl"), body).expect("a fixture journal");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn journal() -> Vec<String> {
    let mut lines = vec![format!(
        r#"{{"ts":"{}","actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"{} - pending","summary":"lead start chose pending"}}"#,
        Timestamp::from_epoch(NOW - 200),
        start()
    )];
    for at in [NOW - 50, NOW - 40, NOW - 30] {
        lines.push(format!(
            r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"current","actor_session_id":"{SID}","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: target stayed busy (composer unreadable); send: status?"}}"#,
            Timestamp::from_epoch(at)
        ));
    }
    lines
}

/// What one guard changes on the second cycle's sight.
#[derive(Clone, Copy)]
enum Hold {
    None,
    Settling,
    Dead,
    OtherStart,
    /// This cycle's snapshot shows a witnessed row rewritten in a field the
    /// admission does not compare; the journal under the lock still holds
    /// the witnessed row.
    RewrittenRow,
}

/// Two steps over one due run, the second under `hold`: the number of
/// booked unreachable alerts in the journal afterwards.
fn booked_after(tag: &str, hold: Hold) -> usize {
    let lines = journal();
    let scratch = Scratch::new(tag, &lines);
    let events = read_events(&scratch.0);
    assert_eq!(events.len(), lines.len(), "every fixture row parses");
    let mut rewritten = events.clone();
    rewritten[2].actor_slot = crate::events::RoutingMember::Value("spawned.2".to_owned());
    let helper = SendHelper::for_session(&scratch.0);
    // A server name no fixture starts: the step's notice finds no session.
    let server = ServerId::Selected(crate::meta::Selector::Name("ae-reach-step-none".to_owned()));
    let cycle = Cycle {
        knobs: Knobs::default(),
        meta_dir: &scratch.0,
        helper: &helper,
        server: &server,
        session: "current",
        goal: None,
        roster: Vec::new(),
        local_config: None,
        lead_pair: false,
        fleet_order: crate::theme::FleetOrder::EMPTY,
        auto: crate::autoreseat::settings(None),
        auto_trust: crate::config::AutoTrust::Off,
        meta_agent: false,
        launch_ids: Vec::new(),
        started: Some(NOW - 300),
        settled: None,
    };
    let live = start();
    let other = format!("main:{LAUNCH}:701");
    let sight = |hold: Hold| Sight {
        seat: Seat {
            key: SessionKey::new("current", SID),
            slot: "main",
            agent: "lead",
        },
        events: if matches!(hold, Hold::RewrittenRow) {
            &rewritten
        } else {
            &events
        },
        window: Some(WindowActivity {
            panes: 1,
            at: NOW - 100,
        }),
        start: Some(if matches!(hold, Hold::OtherStart) {
            other.as_str()
        } else {
            live.as_str()
        }),
        launch: Some(LAUNCH),
        dead: matches!(hold, Hold::Dead),
        settling: matches!(hold, Hold::Settling),
        now: NOW,
    };
    let mut carried = PaneState::default();
    let mut err = Vec::new();
    cycle
        .reach_step(&sight(Hold::None), &mut carried, &mut err)
        .expect("the witness step");
    assert_eq!(
        carried
            .reach_witness
            .as_ref()
            .map(|witness| witness.rows.len()),
        Some(3),
        "the first step witnesses the three counted refusals"
    );
    cycle
        .reach_step(&sight(hold), &mut carried, &mut err)
        .expect("the judged step");
    assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
    read_events(&scratch.0)
        .iter()
        .filter(|event| {
            event.action == "alert"
                && event
                    .summary
                    .as_deref()
                    .is_some_and(|summary| summary.starts_with(SEAT_UNREACHABLE))
        })
        .count()
}

#[test]
fn a_due_witness_books_once_every_guard_is_clear() {
    assert_eq!(booked_after("clear", Hold::None), 1);
}

#[test]
fn each_guard_alone_holds_a_due_booking() {
    for (tag, hold) in [
        ("settling", Hold::Settling),
        ("dead", Hold::Dead),
        ("other-start", Hold::OtherStart),
        ("rewritten-row", Hold::RewrittenRow),
    ] {
        assert_eq!(booked_after(tag, hold), 0, "the {tag} guard alone holds");
    }
}
