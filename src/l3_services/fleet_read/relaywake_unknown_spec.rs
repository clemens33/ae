//! relaywake unknown-state acceptance. When the fleet read cannot prove the
//! orchestrator's relay evidence while a plausible orchestrator exists, the
//! world carries one visible reason, and every list, brief and watchdog block
//! prints it instead of nothing. A row is plausible when its role claim is
//! valid or damaged, or its meta is unreadable. Unread evidence stays only on
//! a proved holder, so the pulse carries its told relays unchanged. A fleet
//! with no plausible orchestrator prints nothing, as before.

#![allow(
    clippy::expect_used,
    reason = "a fixture builds its own records and states what it expects"
)]

use std::path::{Path, PathBuf};

use crate::digest::{SessionEntry, Status};
use crate::events::{Cursor, Drain, Event, EventError, SkippedLine};
use crate::inventory::{Candidate, DurableRecord, FailedSource, Layout};
use crate::liveness::{Classified, Snapshot};
use crate::meta::{Meta, ServerSelector};
use crate::session::{MetaRead, RecordSnapshot, SessionRead};

const OWN: &str = "11111111-1111-4111-8111-111111111111";
const TARGET: &str = "22222222-2222-4222-8222-222222222222";
const ROLE: &str = "meta_agent=true\nlocal_config=/state/orchestrator.config\n";
const DAMAGED: &str = "meta_agent=true\n";

/// How a record's own journal reads.
#[derive(Clone, Copy)]
enum Journal {
    Whole,
    Undrained,
    Damaged,
    Absent,
}

fn event(line: &str) -> Event {
    Event::parse_line(line).expect("fixture event")
}

fn claim() -> Event {
    event(&format!(
        r#"{{"ts":"2026-12-18T10:00:00Z","actor":"lead","action":"relay-attempt","ref":"ae-r","actor_session_id":"{OWN}","target_slot":"main","target_session_id":"{TARGET}"}}"#
    ))
}

fn ask() -> Event {
    event(&format!(
        r#"{{"ts":"2026-12-18T10:00:00Z","actor":"console:local","action":"ask","target":"lead","ref":"ae-r","relay_origin":"{OWN}","target_slot":"main","target_session":"work","target_session_id":"{TARGET}"}}"#
    ))
}

fn retire() -> Event {
    event(r#"{"ts":"2026-12-18T10:01:00Z","actor":"ae","action":"retire","target_slot":"main"}"#)
}

/// One canonical record; `meta: None` is a record whose meta did not read.
fn record(name: &str, meta: Option<&str>, events: &[Event], journal: Journal) -> Classified {
    let read = |drained: bool, skipped: Vec<SkippedLine>| {
        Some(SessionRead::from_drain(&Drain {
            events: events.to_vec(),
            cursor: Cursor::default(),
            skipped,
            drained,
        }))
    };
    let events = match journal {
        Journal::Whole => read(true, Vec::new()),
        Journal::Undrained => read(false, Vec::new()),
        Journal::Damaged => read(
            true,
            vec![SkippedLine {
                generation: 0,
                offset: 1,
                reason: EventError::MissingKey("ts"),
            }],
        ),
        Journal::Absent => None,
    };
    Classified {
        candidate: Candidate::durable(DurableRecord {
            path: PathBuf::from(format!("/state/sessions/{name}")),
            name: name.to_owned(),
            layout: Layout::Canonical,
            server: ServerSelector::Missing,
            meta_read: MetaRead::Parsed,
            snapshot: RecordSnapshot {
                meta: meta.map(Meta::parse),
                meta_read: MetaRead::Parsed,
                events,
                legacy_created_epoch: None,
            },
        }),
        status: Status::Stopped,
    }
}

fn orch(name: &str, meta: &str, journal: Journal) -> Classified {
    record(
        name,
        Some(&format!("session_id={OWN}\n{meta}")),
        &[claim()],
        journal,
    )
}

fn work() -> Classified {
    record(
        "work",
        Some(&format!("session_id={TARGET}\n")),
        &[ask(), retire()],
        Journal::Whole,
    )
}

fn plain(name: &str) -> Classified {
    record(
        name,
        Some("session_id=33333333-3333-4333-8333-333333333333\n"),
        &[],
        Journal::Whole,
    )
}

fn unreadable(name: &str) -> Classified {
    record(name, None, &[], Journal::Whole)
}

/// The world's relay line, and the names of the rows that carry unread
/// evidence, after one fleet read.
fn read(sessions: Vec<Classified>, census_lost: bool) -> (Option<String>, Vec<String>) {
    let snapshot = Snapshot {
        sessions,
        incomplete: if census_lost {
            vec![FailedSource::CanonicalRoot(PathBuf::from(
                "/state/sessions",
            ))]
        } else {
            Vec::new()
        },
    };
    let mut world = crate::listing::World::new(
        crate::time::Timestamp::from_epoch(0),
        snapshot
            .sessions
            .iter()
            .map(|record| SessionEntry::new(&record.candidate.name, Status::Stopped))
            .collect(),
    );
    super::attach_unread_relays(Path::new("/state"), &snapshot, &mut world);
    let holders = world
        .sessions
        .iter()
        .filter(|entry| entry.unread_relays.is_some())
        .map(|entry| entry.name.clone())
        .collect();
    (world.relay_line(), holders)
}

fn unknown(reason: &str) -> String {
    format!("relay replies unread: unknown ({reason})")
}

fn none() -> Vec<String> {
    Vec::new()
}

#[test]
fn rw_u3_a_proved_orchestrator_keeps_its_count_line() {
    let got = read(
        vec![orch("orch", ROLE, Journal::Whole), work(), plain("other")],
        false,
    );
    assert_eq!(
        got,
        (
            Some("relay replies unread: 1 (ae-r)".to_owned()),
            vec!["orch".to_owned()]
        )
    );
}

#[test]
fn rw_u3_a_fleet_without_a_plausible_orchestrator_prints_nothing() {
    assert_eq!(
        read(vec![plain("a"), work(), plain("b")], false),
        (None, none())
    );
    assert_eq!(read(vec![plain("a"), work()], true), (None, none()));
}

#[test]
fn rw_u3_a_damaged_role_elsewhere_is_named() {
    let got = read(
        vec![
            orch("orch", ROLE, Journal::Whole),
            work(),
            record("broken", Some(DAMAGED), &[], Journal::Whole),
        ],
        false,
    );
    assert_eq!(got, (Some(unknown("damaged role: broken")), none()));
}

#[test]
fn rw_u3_the_orchestrators_own_damaged_role_is_named() {
    let got = read(vec![orch("orch", DAMAGED, Journal::Whole), work()], false);
    assert_eq!(got, (Some(unknown("damaged role: orch")), none()));
}

#[test]
fn rw_u3_an_unreadable_meta_beside_the_orchestrator_is_named() {
    let got = read(
        vec![
            orch("orch", ROLE, Journal::Whole),
            work(),
            unreadable("lost"),
        ],
        false,
    );
    assert_eq!(got, (Some(unknown("meta unreadable: lost")), none()));
}

#[test]
fn rw_u3_an_unreadable_meta_alone_is_a_plausible_orchestrator_and_is_named() {
    let got = read(vec![plain("a"), unreadable("lost")], false);
    assert_eq!(got, (Some(unknown("meta unreadable: lost")), none()));
}

#[test]
fn rw_u3_several_valid_claims_name_every_claimant_in_fleet_order() {
    let got = read(
        vec![
            orch("first", ROLE, Journal::Whole),
            work(),
            orch("second", ROLE, Journal::Whole),
        ],
        false,
    );
    assert_eq!(
        got,
        (
            Some(unknown("several orchestrator claims: first, second")),
            none()
        )
    );
}

#[test]
fn rw_u3_a_lost_census_is_named_before_any_other_reason() {
    let got = read(vec![orch("orch", ROLE, Journal::Whole), work()], true);
    assert_eq!(got, (Some(unknown("session census lost")), none()));
    let both = read(
        vec![
            orch("orch", ROLE, Journal::Whole),
            work(),
            record("broken", Some(DAMAGED), &[], Journal::Whole),
        ],
        true,
    );
    assert_eq!(both, (Some(unknown("session census lost")), none()));
}

#[test]
fn rw_u3_the_first_row_problem_in_fleet_order_is_the_one_reason() {
    let got = read(
        vec![
            orch("orch", ROLE, Journal::Whole),
            unreadable("lost"),
            work(),
            record("broken", Some(DAMAGED), &[], Journal::Whole),
        ],
        false,
    );
    assert_eq!(got, (Some(unknown("meta unreadable: lost")), none()));
}

#[test]
fn rw_u3_an_unreadable_own_journal_is_named_and_carries_no_evidence() {
    for journal in [Journal::Damaged, Journal::Absent] {
        let got = read(vec![orch("orch", ROLE, journal), work()], false);
        assert_eq!(got, (Some(unknown("own journal unreadable")), none()));
    }
}

#[test]
fn rw_u3_an_undrained_own_journal_is_named_incomplete_and_carries_no_evidence() {
    let got = read(vec![orch("orch", ROLE, Journal::Undrained), work()], false);
    assert_eq!(got, (Some(unknown("own journal incomplete")), none()));
}

#[test]
fn rw_u3_a_row_problem_outranks_several_claims_wherever_it_lies() {
    let got = read(
        vec![
            orch("first", ROLE, Journal::Whole),
            orch("second", ROLE, Journal::Whole),
            work(),
            unreadable("lost"),
        ],
        false,
    );
    assert_eq!(got, (Some(unknown("meta unreadable: lost")), none()));
    let damaged = read(
        vec![
            orch("first", ROLE, Journal::Whole),
            orch("second", ROLE, Journal::Whole),
            record("broken", Some(DAMAGED), &[], Journal::Whole),
        ],
        false,
    );
    assert_eq!(damaged, (Some(unknown("damaged role: broken")), none()));
}

#[test]
fn rw_u3_a_proved_read_with_nothing_proved_unread_says_its_evidence_is_incomplete() {
    let undrained_target = record(
        "work",
        Some(&format!("session_id={TARGET}\n")),
        &[ask(), retire()],
        Journal::Undrained,
    );
    let got = read(
        vec![orch("orch", ROLE, Journal::Whole), undrained_target],
        false,
    );
    assert_eq!(
        got,
        (
            Some(unknown("incomplete relay evidence")),
            vec!["orch".to_owned()]
        ),
        "the evidence stays attached, so the pulse keeps its fresh claims"
    );
}
