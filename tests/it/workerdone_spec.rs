//! A worker that is done and still holds its seat is not work its spawner waits
//! on: the spawner's own-work words say so.
//!
//! ORACLE: the lead's ruling on issue #18. The words are `waiting on 1 spawn ·
//! 2 done, not retired (oldest 3h)`, and only the part after the dot when
//! nothing is left to wait on. "Done" is a live spawn of this seat whose newest
//! declared state is done; a retire or another declared state ends it, and no
//! record of anybody else does. The age is that newest declaration's own. A
//! journal that lost a record keeps the old words. No attention, no JSON key and
//! no change of what defers a nudge comes with it.
//!
//! Every cell writes a real journal and reads the row `ae list` prints. The
//! words in a delivered idle nudge are pinned in `login_expiry_spec`.

#![allow(
    clippy::expect_used,
    reason = "acceptance builds private session directories and reads rendered rows"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use ae::digest::{SessionEntry, Status};
use ae::harness_state::HarnessState;
use ae::json::Value;
use ae::session::{AgentRuntime, SessionRuntime, entry_for};
use ae::time::Timestamp;

use super::cli::OwnedScratch;

const NOW: i64 = 1_792_483_200;
const MINUTE: i64 = 60;
const HOUR: i64 = 3_600;
const UUID: &str = "0199c0de-aaaa-4890-abcd-ef0123456789";
const SESSION: &str = "one";
const SEATS: [(&str, &str); 5] = [
    ("main", "lead"),
    ("worker.0", "colead"),
    ("spawned.0", "ana"),
    ("spawned.1", "ben"),
    ("spawned.2", "cyd"),
];

/// One record `age` seconds before now. A worker's `state` carries no routing
/// key, as the helper writes it.
fn row(age: i64, actor: &str, action: &str, members: &[(&str, &str)]) -> String {
    let stamp = Timestamp::from_epoch(NOW - age).to_string();
    let head = [("ts", stamp.as_str()), ("actor", actor), ("action", action)];
    let fields = head
        .iter()
        .chain(members)
        .map(|(key, value)| ((*key).to_owned(), Value::str(*value)))
        .collect();
    format!("{}\n", Value::Obj(fields).render())
}

fn spawn(age: i64, by: &str, name: &str) -> String {
    row(age, by, "spawn", &[("target", name), ("summary", "go")])
}

fn state(age: i64, name: &str, word: &str) -> String {
    row(age, name, "state", &[("ref", word), ("summary", "words")])
}

/// The two records one `state done` writes.
fn done(age: i64, name: &str) -> String {
    state(age, name, "done") + &row(age, name, "done", &[("summary", "words")])
}

fn ask(age: i64, by: &str, to: &str, id: &str) -> String {
    row(
        age,
        by,
        "ask",
        &[("target", to), ("ref", id), ("summary", "question")],
    )
}

/// The running session whose journal is exactly `journal`, with the seats in
/// `dead` proven gone.
fn entry(tag: &str, journal: &str, dead: &[&str]) -> SessionEntry {
    let scratch = OwnedScratch::root("wd", tag);
    let dir = scratch.path().join("sessions").join(SESSION);
    fs::create_dir_all(&dir).expect("private session directory");
    let mut meta = format!("schema=2\nsession={SESSION}\nsession_id={UUID}\nlayout=lead-pair\n");
    for (slot, name) in SEATS {
        writeln!(meta, "seat.{slot}={name}\nprofile.{slot}=demo").expect("write to a string");
    }
    fs::write(dir.join("meta"), meta).expect("session record");
    fs::write(dir.join("events.jsonl"), journal).expect("session journal");
    let runtime = SessionRuntime {
        agents: SEATS
            .iter()
            .map(|(slot, name)| AgentRuntime {
                pane_id: None,
                slot: (*slot).to_owned(),
                alive: Some(!dead.contains(name)),
                alert: None,
                observed: HarnessState::Idle,
            })
            .collect(),
        ..SessionRuntime::new(Status::Running)
    };
    entry_for(&dir, SESSION, &runtime, Timestamp::from_epoch(NOW), 1_800)
}

/// What `name`'s row says after the pane observation: its own-work words.
fn owed(entry: &SessionEntry, name: &str) -> String {
    let table = ae::listing::table_at(&[entry], Timestamp::from_epoch(NOW));
    let line = table
        .lines()
        .find(|line| line.split_whitespace().next() == Some(name))
        .unwrap_or_else(|| panic!("no row of {name}: {table}"));
    let (_, tail) = line
        .split_once(" · observed:input ready")
        .unwrap_or_else(|| panic!("no observation in: {line}"));
    // A demo profile has no harness ae can read a model from.
    let tail = tail.strip_prefix(" · drift:unknown").unwrap_or(tail);
    tail.strip_prefix(" · ").unwrap_or(tail).to_owned()
}

fn lead(tag: &str, journal: &str) -> String {
    owed(&entry(tag, journal, &[]), "lead")
}

/// Three workers of the lead, spawned a day ago.
fn three() -> String {
    ["ana", "ben", "cyd"]
        .map(|name| spawn(24 * HOUR, "lead", name))
        .concat()
}

#[test]
fn done_workers_leave_the_waiting_part_and_are_named_with_the_oldest_age() {
    let journal =
        three() + &done(3 * HOUR, "ana") + &state(2 * HOUR, "cyd", "working") + &done(HOUR, "ben");
    let entry = entry("mixed", &journal, &[]);
    assert_eq!(
        owed(&entry, "lead"),
        "waiting on 1 spawn · 2 done, not retired (oldest 3h)"
    );
    for other in ["colead", "ana", "ben", "cyd"] {
        assert_eq!(owed(&entry, other), "", "only the spawner's row: {other}");
    }
}

#[test]
fn with_nothing_left_to_wait_on_only_the_done_part_stands() {
    let both = spawn(24 * HOUR, "lead", "ana") + &spawn(24 * HOUR, "lead", "ben");
    let journal = both + &done(3 * HOUR, "ana") + &done(HOUR, "ben");
    assert_eq!(lead("all", &journal), "2 done, not retired (oldest 3h)");

    // One worker, by the bare record an older helper wrote.
    let journal =
        spawn(24 * HOUR, "lead", "ana") + &row(5 * MINUTE, "ana", "done", &[("summary", "words")]);
    assert_eq!(lead("bare", &journal), "1 done, not retired (oldest 5m)");
}

/// `state done` alone, without the bare `done` record that follows it.
#[test]
fn the_state_record_alone_says_done_and_carries_the_age() {
    let journal = spawn(24 * HOUR, "lead", "ana") + &state(9 * HOUR, "ana", "done");
    assert_eq!(lead("state", &journal), "1 done, not retired (oldest 9h)");
    let journal = journal + &state(2 * HOUR, "ana", "done");
    assert_eq!(lead("again2", &journal), "1 done, not retired (oldest 2h)");
}

#[test]
fn open_requests_stay_in_the_waiting_part() {
    let journal = spawn(24 * HOUR, "lead", "ana")
        + &spawn(24 * HOUR, "lead", "ben")
        + &done(3 * HOUR, "ana")
        + &ask(2 * HOUR, "lead", "colead", "r1");
    assert_eq!(
        lead("both", &journal),
        "waiting on 1 request, 1 spawn · 1 done, not retired (oldest 3h)"
    );
    let journal = journal + &done(HOUR, "ben");
    assert_eq!(
        lead("request", &journal),
        "waiting on 1 request · 2 done, not retired (oldest 3h)"
    );
}

#[test]
fn the_age_is_the_newest_done_of_each_worker() {
    // `ana` confirmed its done after a challenge; the first one is not the age.
    let journal = spawn(24 * HOUR, "lead", "ana")
        + &done(9 * HOUR, "ana")
        + &row(8 * HOUR, "watchdog", "done-challenge", &[("target", "ana")])
        + &done(2 * HOUR, "ana");
    assert_eq!(lead("confirm", &journal), "1 done, not retired (oldest 2h)");
}

#[test]
fn no_later_record_but_a_declaration_or_a_retire_ends_it() {
    let base = spawn(24 * HOUR, "lead", "ana") + &done(3 * HOUR, "ana");
    let to_ana = [("target", "ana"), ("ref", "x1"), ("summary", "words")];
    let to_lead = [("target", "lead"), ("ref", "x1"), ("summary", "words")];
    for (tag, later) in [
        ("send", row(HOUR, "lead", "send", &to_ana)),
        ("reply", row(HOUR, "lead", "reply", &to_ana)),
        ("accept", row(HOUR, "lead", "accept", &to_ana)),
        ("interrupt", row(HOUR, "lead", "interrupt", &to_ana)),
        ("peer", ask(HOUR, "colead", "ana", "x1")),
        ("human", ask(HOUR, "console:local", "ana", "x1")),
        ("report", row(HOUR, "ana", "reply", &to_lead)),
        ("memo", row(HOUR, "ana", "memo", &[("summary", "words")])),
        ("nudge", row(HOUR, "watchdog", "nudge", &to_ana)),
    ] {
        assert_eq!(
            lead(tag, &(base.clone() + &later)),
            "1 done, not retired (oldest 3h)",
            "{tag}"
        );
    }
    // The lead's own new question is one more thing it waits on, beside the
    // worker that has not said it works again.
    assert_eq!(
        lead("asked", &(base + &ask(HOUR, "lead", "ana", "x1"))),
        "waiting on 1 request · 1 done, not retired (oldest 3h)"
    );
}

#[test]
fn the_words_are_on_the_row_of_the_seat_that_spawned() {
    let journal = spawn(24 * HOUR, "colead", "ana") + &done(3 * HOUR, "ana");
    let entry = entry("owner", &journal, &[]);
    assert_eq!(owed(&entry, "colead"), "1 done, not retired (oldest 3h)");
    assert_eq!(owed(&entry, "lead"), "");
}

#[test]
fn another_state_a_retire_or_a_gone_seat_ends_it() {
    let base = spawn(24 * HOUR, "lead", "ana") + &done(3 * HOUR, "ana");
    for (tag, word) in [
        ("work", "working"),
        ("agent", "waiting-agent"),
        ("user", "waiting-user"),
        ("block", "blocked"),
    ] {
        assert_eq!(
            lead(tag, &(base.clone() + &state(HOUR, "ana", word))),
            "waiting on 1 spawn",
            "{word}"
        );
    }
    let retired = base.clone()
        + &row(
            HOUR,
            "lead",
            "retire",
            &[("target", "ana"), ("target_slot", "spawned.0")],
        );
    assert_eq!(lead("retired", &retired), "");
    assert_eq!(owed(&entry("gone", &base, &["ana"]), "lead"), "");
}

#[test]
fn the_done_of_an_earlier_worker_of_the_name_is_not_the_new_ones() {
    let journal = spawn(24 * HOUR, "lead", "ana")
        + &done(9 * HOUR, "ana")
        + &row(
            8 * HOUR,
            "lead",
            "retire",
            &[("target", "ana"), ("target_slot", "spawned.0")],
        )
        + &spawn(HOUR, "lead", "ana");
    assert_eq!(lead("again", &journal), "waiting on 1 spawn");
}

#[test]
fn a_journal_that_lost_a_record_keeps_the_old_words() {
    let journal =
        spawn(24 * HOUR, "lead", "ana") + &spawn(24 * HOUR, "lead", "ben") + &done(3 * HOUR, "ana");
    let working = state(HOUR, "ana", "working");
    for (tag, journal) in [
        ("damaged", format!("{journal}not a record\n")),
        ("torn", journal.clone() + &working[..working.len() / 2]),
        // A whole record whose newline is not written yet.
        ("open", journal + working.trim_end()),
    ] {
        assert_eq!(lead(tag, &journal), "waiting on 2 spawns", "{tag}");
    }
}

#[test]
fn a_done_worker_still_defers_and_draws_no_attention_and_no_json_key() {
    let spawned = spawn(24 * HOUR, "lead", "ana");
    let working = entry(
        "fwork",
        &(spawned.clone() + &state(3 * HOUR, "ana", "working")),
        &[],
    );
    let finished = entry("fdone", &(spawned + &done(3 * HOUR, "ana")), &[]);
    let alone = entry("falone", &state(3 * HOUR, "ana", "working"), &[]);

    for entry in [&working, &finished] {
        let own = entry.agents[0].own_work.expect("the lead's own work");
        assert!(own.outstanding(), "a held seat defers as before");
        assert_eq!(own.oldest_secs(NOW), 86_400, "by the age of its spawn");
        assert_eq!(entry.attention, None);
        assert!(!entry.needs_attention());
        assert_eq!(entry.unanswered, Some(0));
        assert!(entry.agents.iter().all(|agent| agent.reason.is_none()));
    }

    let lead = |entry: &SessionEntry| match entry.to_json().get("agents") {
        Some(Value::Arr(agents)) => agents[0].render(),
        other => panic!("agents expected: {other:?}"),
    };
    assert_eq!(
        lead(&working),
        lead(&finished),
        "the lead's JSON object is byte for byte the same"
    );
    assert_eq!(
        lead(&alone),
        lead(&finished),
        "and the same as that of a lead that spawned nobody"
    );
    assert!(!finished.to_json().render().contains("not retired"));
}

#[test]
fn the_words_inside_a_delivered_nudge_are_no_pane_motion() {
    for words in [
        "waiting on 1 spawn · 2 done, not retired (oldest 3h)",
        "2 done, not retired (oldest 3h)",
    ] {
        for goal in [None, Some("ship P4.1")] {
            let (text, _) = ae::watchdog_daemon::nudge_words(
                goal,
                Path::new("/home/x/.ae/sessions/one"),
                Some(300),
                "idle 5m",
                Some(words),
                None,
                None,
            );
            assert!(text.contains(words), "{text}");
            assert_eq!(
                ae::watchdog::quiet_filter(&format!("live output\n{text}\n")),
                ae::watchdog::quiet_filter("live output\n"),
                "{text}"
            );
        }
    }
}
