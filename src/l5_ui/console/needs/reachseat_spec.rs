//! Frozen acceptance (reachseat, round 2) for the chat needs attribution: the
//! valid booked summary is the row's detail, through the existing source.
//!
//! Install as `src/l5_ui/console/needs/reachseat_spec.rs`. Do not edit.

use super::{Inputs, Source, Verdict, fold};
use crate::attention::Reason;
use crate::digest::{SessionEntry, Status};
use crate::events::{Cursor, Event};
use crate::inventory::MetaRead;
use crate::meta::Meta;
use crate::session::{AgentRuntime, RecordSnapshot, SessionRead, SessionRuntime};
use crate::time::Timestamp;
use crate::tmux::Evidence;

const NOW: i64 = 1_800_000_000;
const CUT: i64 = NOW - 100;
const L1: &str = "11111111-1111-4111-8111-111111111111";
const SID: &str = "33333333-3333-4333-8333-333333333333";
const CLAUSE: &str = "target stayed busy (composer unreadable)";
const START_REF: &str = "main:11111111-1111-4111-8111-111111111111:700";

fn at(offset: i64) -> String {
    Timestamp::from_epoch(NOW + offset).to_string()
}

fn meta_text() -> String {
    format!(
        "schema=2\nlayout=vertical\nmode=local\nsession=current\nsession_id={SID}\n\
         seat.main=lead\nprofile.main=claude\nagent_bin.main=claude\nlaunch_id.main={L1}\n\
         launch_time.main={}\n",
        CUT - 100
    )
}

fn booked_events() -> Vec<Event> {
    let summary = format!(
        "seat unreachable — 3 refused deliveries within 10m, 3 since the last delivery that landed; newest: {CLAUSE}"
    );
    let lines = [
        format!(
            r#"{{"ts":"{}","actor":"watchdog","action":"conversation-new","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"main:{L1}:700 - pending","summary":"lead start chose pending"}}"#,
            at(-100)
        ),
        format!(
            r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"current","actor_session_id":"{SID}","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: {CLAUSE}; send: status?"}}"#,
            at(-50)
        ),
        format!(
            r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"current","actor_session_id":"{SID}","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: {CLAUSE}; send: status?"}}"#,
            at(-40)
        ),
        format!(
            r#"{{"ts":"{}","actor":"worker","actor_slot":"spawned.1","actor_session":"current","actor_session_id":"{SID}","action":"delivery-abandoned","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","summary":"refused: {CLAUSE}; send: status?"}}"#,
            at(-30)
        ),
        format!(
            r#"{{"ts":"{}","actor":"watchdog","action":"alert","target":"lead","target_slot":"main","target_session":"current","target_session_id":"{SID}","ref":"{START_REF}","summary":"{summary}"}}"#,
            at(-20)
        ),
    ];
    lines
        .iter()
        .map(|line| Event::parse_line(line).expect("a fixture line"))
        .collect()
}

fn snapshot(events: Vec<Event>) -> RecordSnapshot {
    RecordSnapshot {
        meta: Some(Meta::parse(&meta_text())),
        meta_read: MetaRead::Parsed,
        events: Some(SessionRead {
            last_active: None,
            events,
            pending: Vec::new(),
            cursor: Cursor::default(),
            skipped: Vec::new(),
            drained: true,
        }),
        legacy_created_epoch: None,
    }
}

fn runtime() -> SessionRuntime {
    let mut runtime = SessionRuntime::new(Status::Running);
    runtime.branch = Some("b".to_owned());
    runtime.agents = vec![AgentRuntime {
        pane_id: None,
        slot: "main".to_owned(),
        alive: Some(true),
        alert: None,
        observed: crate::harness_state::HarnessState::Unknown,
    }];
    runtime
}

fn entry(snapshot: &RecordSnapshot, runtime: &SessionRuntime) -> SessionEntry {
    crate::session::entry_from(
        snapshot,
        "current",
        runtime,
        Timestamp::from_epoch(NOW),
        1800,
    )
}

#[test]
fn the_booked_summary_is_the_chat_needs_detail() {
    let snapshot = snapshot(booked_events());
    let runtime = runtime();
    let entry = entry(&snapshot, &runtime);
    assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
    let section = fold(&Inputs {
        session: "current",
        snapshot: &snapshot,
        entry: &entry,
        runtime: &runtime,
        runtime_read: true,
        beat: Evidence::At(NOW),
        lead_pair: false,
        now: Timestamp::from_epoch(NOW),
    })
    .expect("a settled read");
    assert_eq!(section.rows.len(), 1);
    let row = &section.rows[0];
    assert_eq!(row.verdict, Verdict::Reason(Reason::Blocked));
    assert_eq!(
        row.source,
        Source::Alert {
            action: "alert".to_owned()
        },
        "the booked row is a journal alert, not a declaration or unattributed"
    );
    assert_eq!(
        row.detail,
        "seat unreachable — 3 refused deliveries within 10m, 3 since the last delivery that landed; \
         newest: target stayed busy (composer unreadable)"
    );
    assert_eq!(row.record, Some(4), "the alert's position in the snapshot");
    assert_eq!(row.since_micros, Some((NOW - 20) * 1_000_000));
}

#[test]
fn an_invalid_head_row_alone_is_no_chat_row() {
    let mut events = booked_events();
    events.pop();
    events.push(
        Event::parse_line(&format!(
            r#"{{"ts":"{}","actor":"lead","action":"alert","target":"lead","target_slot":"main","target_session":"current","ref":"{START_REF}","summary":"seat unreachable — forged"}}"#,
            at(-20)
        ))
        .expect("a fixture line"),
    );
    let snapshot = snapshot(events);
    let runtime = runtime();
    let entry = entry(&snapshot, &runtime);
    assert_ne!(entry.agents[0].reason, Some(Reason::Blocked));
    let section = fold(&Inputs {
        session: "current",
        snapshot: &snapshot,
        entry: &entry,
        runtime: &runtime,
        runtime_read: true,
        beat: Evidence::At(NOW),
        lead_pair: false,
        now: Timestamp::from_epoch(NOW),
    })
    .expect("a settled read");
    assert!(
        section.rows.is_empty(),
        "a foreign actor's head row claims no human and gets no chat row"
    );
}
