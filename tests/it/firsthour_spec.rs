//! Acceptance: `ae list --needs-attn` claims only what ae could check (slice firsthourfix194, row A).
//!
//! ORACLE: the ruling on the first hour of a new person. Both seats of a healthy first session read
//! `observed:unknown`, and the filter still said that no session needs attention. So a seat counts as
//! "not checked" exactly when the plain `ae list` shows its row with `observed:unknown`, and the
//! number in the answer is the number of those rows. `ae next` has the same answer, pinned with the
//! real program in `cli::next_refuses_when_no_running_session_needs_a_human`. `ae brief` stays.
//!
//! LIMIT, accepted: a session whose roster ae cannot read has no seat rows, so it adds nothing.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures write real files; the boundary is about what PRODUCT code may reach"
)]

use std::fmt::Write as _;

use ae::digest::{SessionEntry, Status};
use ae::filters::ListArgs;
use ae::harness_state::HarnessState::{self, Busy, CodexServiceWait, Idle, Unknown};
use ae::listing::{self, World};
use ae::session::{AgentRuntime, SessionRuntime};
use ae::time::Timestamp;

use super::cli::OwnedScratch;

const NOW: i64 = 1_798_588_800;
const CALM: &str = "No running sessions need your attention.\n";
const ONE: &str = "No confirmed requests. ae could not check 1 seat. Run ae list for details.\n";
const TWO: &str = "No confirmed requests. ae could not check 2 seats. Run ae list for details.\n";
const THREE: &str = "No confirmed requests. ae could not check 3 seats. Run ae list for details.\n";

/// Every spelling of the filter that a person can type without `--json`.
const ASKS: [&[&str]; 5] = [
    &["--needs-attn"],
    &["--needs-attn", "--active"],
    &["--needs-attn", "--running"],
    &["--needs-attn", "--all"],
    &["--needs-attn", "--stopped"],
];

fn now() -> Timestamp {
    Timestamp::from_epoch(NOW)
}

/// The recorded session `name`; its seats live and show `seen`. `journal` is its event file.
fn session(name: &str, status: Status, seen: &[HarnessState], journal: &str) -> SessionEntry {
    let dir = OwnedScratch::root("firsthour", name);
    let slot = |at: usize| {
        at.checked_sub(1)
            .map_or_else(|| "main".to_owned(), |worker| format!("worker.{worker}"))
    };
    let mut meta = format!("mode=local\nsession={name}\n");
    for at in 0..seen.len() {
        let slot = slot(at);
        let _ = writeln!(meta, "seat.{slot}=seat{at}\nprofile.{slot}=cl");
    }
    for (file, text) in [("meta", meta.as_str()), ("events.jsonl", journal)] {
        std::fs::write(dir.join(file), text).unwrap_or_else(|why| panic!("{file}: {why}"));
    }
    let mut runtime = SessionRuntime::new(status);
    runtime.agents = seen
        .iter()
        .enumerate()
        .map(|(at, observed)| AgentRuntime {
            pane_id: Some(format!("%{at}")),
            slot: slot(at),
            alive: Some(true),
            alert: None,
            observed: *observed,
        })
        .collect();
    ae::session::entry_for(&dir, name, &runtime, now(), 1800)
}

/// The main seat of `name` declared `state` five minutes ago.
fn declared(name: &str, state: &str) -> String {
    format!(
        "{{\"ts\":\"{}\",\"actor\":\"seat0\",\"action\":\"state\",\"ref\":\"{state}\",\
         \"actor_slot\":\"main\",\"actor_session\":\"{name}\"}}\n",
        Timestamp::from_epoch(NOW - 300)
    )
}

fn list(sessions: &[SessionEntry], flags: &[&str]) -> String {
    let args = ListArgs::parse(flags).unwrap_or_else(|why| panic!("a flag of ae list: {why}"));
    listing::render(&args, &World::new(now(), sessions.to_vec()))
}

/// How many rows of the plain `ae list` a person finds with `observed:unknown`.
fn unknown_rows(sessions: &[SessionEntry]) -> usize {
    list(sessions, &[]).matches("observed:unknown").count()
}

/// RED on `c730fdf98`: "No running sessions need your attention."
///
/// Kills: one wording for one seat and for two, a count of sessions, a count that stops at the first
/// session, and the old claim behind `--active` or a scope.
#[test]
fn firsthour_a_seat_that_ae_cannot_check_is_counted_and_not_called_calm() {
    let one = [session("fh-one", Status::Running, &[Idle, Unknown], "")];
    let pair = [session("fh-pair", Status::Running, &[Unknown, Unknown], "")];
    let split = [
        session("fh-left", Status::Running, &[Unknown, Busy], ""),
        session("fh-right", Status::Running, &[Idle, Unknown], ""),
    ];
    for (sessions, rows, said) in [(&one[..], 1, ONE), (&pair, 2, TWO), (&split, 2, TWO)] {
        assert_eq!(unknown_rows(sessions), rows, "SETUP: the plain list");
        for flags in ASKS {
            assert_eq!(list(sessions, flags), said, "{flags:?}");
        }
    }
}

/// RED on `c730fdf98`: "No running sessions need your attention."
///
/// Kills: a count without the sessions of unknown liveness, one with the stopped ones, and one that
/// leaves out a seat because it declared something itself.
#[test]
fn firsthour_the_number_is_the_number_of_rows_that_the_plain_list_shows() {
    let working = declared("fh-working", "working");
    let sessions = [
        session("fh-working", Status::Running, &[Unknown, Idle], &working),
        session("fh-unsure", Status::Unknown, &[Unknown, Unknown], ""),
        session("fh-stopped", Status::Stopped, &[Unknown, Unknown], ""),
    ];
    assert_eq!(unknown_rows(&sessions), 3, "SETUP: the plain list");
    for flags in ASKS {
        assert_eq!(list(&sessions, flags), THREE, "{flags:?}");
    }
}

/// CONTROL: nothing new when ae could read every seat that runs. A Codex that waits for its service
/// is read too. A stopped session has nothing to check.
///
/// Kills: "0 seats", and a count of everything that is not idle.
#[test]
fn firsthour_the_old_answer_stays_when_every_running_seat_is_readable() {
    let read = [
        session(
            "fh-read",
            Status::Running,
            &[Idle, Busy, CodexServiceWait],
            "",
        ),
        session("fh-parked", Status::Stopped, &[Unknown], ""),
    ];
    let parked = &read[1..];
    // The accepted limit of this rule: no seat rows, no number.
    let lost = [SessionEntry::degraded("fh-lost", Status::Running)];
    for sessions in [&read[..], parked, &lost, &[]] {
        assert_eq!(unknown_rows(sessions), 0, "SETUP: the plain list");
        for flags in ASKS {
            assert_eq!(list(sessions, flags), CALM, "{flags:?}");
        }
    }
}

/// CONTROL: a confirmed request is the answer, and the seats beside it change nothing in it. The
/// other empty answers and the document for machines stay as they are.
///
/// Kills: a line added to the table, to `--active` or to `--stopped`, and a new member in `--json`.
#[test]
fn firsthour_no_other_answer_changes() {
    let blocked = declared("fh-blocked", "blocked");
    let needy = [
        session("fh-blocked", Status::Running, &[Unknown], &blocked),
        session("fh-beside", Status::Running, &[Unknown], ""),
    ];
    let shown = list(&needy, &["--needs-attn"]);
    assert!(shown.starts_with("fh-blocked "), "{shown}");
    assert!(!shown.contains("fh-beside"), "{shown}");

    let unread = [session("fh-same", Status::Running, &[Unknown], "")];
    let read = [session("fh-same", Status::Running, &[Idle], "")];
    for (flags, said) in [
        (&["--active"][..], "No recently active sessions.\n"),
        (&["--stopped"], "No stopped ae sessions.\n"),
    ] {
        assert_eq!(list(&unread, flags), said, "{flags:?}");
    }
    for said in [shown, list(&unread, &[])] {
        assert!(!said.contains("could not check"), "{said}");
        assert!(!said.contains("No confirmed requests"), "{said}");
    }
    let empty = format!(
        "{{\"schema_version\":2,\"generated_at\":\"{}\",\"sessions\":[],\
         \"inventory_complete\":true}}\n",
        now()
    );
    for flags in ASKS {
        let flags = [flags, &["--json"]].concat();
        for sessions in [&unread, &read] {
            assert_eq!(list(sessions, &flags), empty, "{flags:?}");
        }
    }
}
