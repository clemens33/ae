//! Frozen spawntask acceptance (spec v1, base 73cfc7734): a spawn mints one
//! tracked `assign` opening for its brief, the brief carries that id's exact
//! reply command, a reply closes it, and retire owes it.
//!
//! Real `_spawn`, `_send`, `_reply`, `_retire` and `_requests` against a
//! private tmux server and the `it` suite's own fake agents. Every assertion is
//! behavioural: journals are read by the product's parser, JSONL text only for
//! the member names the record is contracted to carry.
//!
//! Installed as `tests/it/spawntask_spec.rs`, mounted from `tests/it/spawn.rs`
//! so it may use that module's [`Rig`] and its fake agents.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance fixtures own private tmux servers and scratch directories"
)]

use std::fs::File;
use std::time::{Duration, Instant};

use ae::events::{Event, SessionKey};

use super::super::cli::ae;
use super::{Rig, tmux_present};

const SEAT: &str = "helper";
const SLOT: &str = "spawned.0";
const TASK: &str = "build the widget";

/// A bounded wait for `predicate`, polling every 25 ms.
fn until(within: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if predicate() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    predicate()
}

/// Whether tmux is present, without leaving an owned scratch behind.
fn tmux_here(tag: &str) -> bool {
    tmux_present(&super::super::cli::OwnedScratch::root("sp", tag))
}

/// Every parsed `assign` record in the session journal.
fn assignments(rig: &Rig) -> Vec<Event> {
    rig.events()
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| event.action == "assign")
        .collect()
}

/// The one id the journaled assignment carries. Panics, naming the journal,
/// when there is not exactly one: the tests below need the shipped id to build
/// an expectation, never a guessed shape.
pub(crate) fn single_assign_id(events: &str) -> String {
    let found: Vec<String> = events
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| event.action == "assign")
        .filter_map(|event| event.reference)
        .collect();
    assert_eq!(found.len(), 1, "exactly one assign record: {events}");
    found[0].clone()
}

/// Run one core subcommand as `pane` of the fixture server.
fn run_as(rig: &Rig, sub: &str, tail: &[&str], pane: &str) -> (Option<i32>, String, String) {
    let out = ae()
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", pane)
        .env_remove("AE_SENDER_OVERRIDE")
        .arg(sub)
        .arg(&rig.dir)
        .args(tail)
        .output()
        .expect("the ae binary should run");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Run `ae brief <session> --seat <seat>` over the fixture state root: the
/// product surface a seat reads its own pending requests from.
fn seat_pack(rig: &Rig, seat: &str) -> (Option<i32>, String, String) {
    let out = ae()
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .args(["brief", &rig.session, "--seat", seat])
        .output()
        .expect("the ae binary should run");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The seat's pane id, once the spawn reports it alive.
fn seat_pane(rig: &Rig, slot: &str, agent: &str) -> String {
    let found = rig
        .panes()
        .into_iter()
        .find(|(_, pane_slot, pane_agent)| pane_slot == slot && pane_agent == agent)
        .map(|(pane, _, _)| pane);
    found.unwrap_or_else(|| panic!("no pane holds {slot} for {agent}: {:?}", rig.panes()))
}

/// Put a fake agent in the lead's pane so a seat's `send`/`reply` has a live,
/// modelled target to type into. The pane keeps its `@ae_agent`/`@ae_slot`.
fn lead_as_composer(rig: &Rig) {
    let command = format!(
        "exec perl {} {}",
        rig.scratch.join("claude").display(),
        rig.scratch.join("lead-receipt").display()
    );
    let (ok, why) = rig.tmux(&["respawn-pane", "-k", "-t", &rig.main_pane, &command]);
    assert!(ok, "the lead's composer starts: {why}");
    assert!(
        until(Duration::from_secs(10), || {
            rig.tmux(&["capture-pane", "-p", "-t", &rig.main_pane])
                .1
                .contains("fake-model")
        }),
        "the lead's composer draws"
    );
}

/// Whether a `requests` table line names `id` with `status` and `kind`.
pub(crate) fn row(stdout: &str, status: &str, kind: &str, id: &str) -> bool {
    stdout
        .lines()
        .any(|line| line.starts_with(&format!("{status:<8} {kind:<8} {id:<28} ")))
}

/// A brief-short age cell: digits plus `s`/`m`/`h`/`d`, or the `>7d` cap. `-`
/// (an unreadable stamp) is refused: the product wrote the stamp.
fn is_age_cell(cell: &str) -> bool {
    if cell == ">7d" {
        return true;
    }
    let Some(unit) = cell.chars().last() else {
        return false;
    };
    let digits = &cell[..cell.len().saturating_sub(unit.len_utf8())];
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && matches!(unit, 's' | 'm' | 'h' | 'd')
}

/// One canonical fixture record, in the emitter's member names. `slot` is the
/// record's own end: an opening names its target slot, a reply its actor slot.
fn record(
    action: &str,
    actor: &str,
    target: &str,
    actor_slot: &str,
    target_slot: &str,
    id: &str,
) -> String {
    format!(
        r#"{{"ts":"2026-09-01T10:00:00Z","actor":"{actor}","action":"{action}","target":"{target}","ref":"{id}","actor_slot":"{actor_slot}","actor_session":"trimfix","target_slot":"{target_slot}","target_session":"trimfix","summary":"the task"}}"#
    )
}

// ── 1. the opening, before the brief ────────────────────────────────────────

/// A spawn journals exactly one open assignment, with the router's own keys,
/// before any byte of the brief reaches its seat.
#[test]
fn a_spawn_journals_one_open_assignment_before_the_brief_is_delivered() {
    if !tmux_here("assign-hold") {
        return;
    }
    let rig = Rig::new("asnhold");
    let mut locks = rig.hold_delivery_locks();
    let (seen, untouched, outcome) = std::thread::scope(|scope| {
        let spawning =
            scope.spawn(|| rig.run(ae::cli::SPAWN, &[SEAT, "--using", "fake", "--", TASK]));
        let seen = until(Duration::from_secs(90), || !assignments(&rig).is_empty());
        let untouched = std::fs::read_to_string(&rig.received)
            .unwrap_or_default()
            .is_empty();
        locks.clear();
        (seen, untouched, spawning.join().expect("the spawn thread"))
    });
    let (code, stdout, stderr) = outcome;
    assert!(
        seen,
        "the assignment must be journaled while the brief is still undelivered"
    );
    assert!(
        untouched,
        "the fake agent received a byte before the assignment was journaled"
    );
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.starts_with("Spawned helper in pane %"), "{stdout}");

    let events = assignments(&rig);
    assert_eq!(events.len(), 1, "one spawn, one assignment: {events:?}");
    let opening = &events[0];
    assert_eq!(opening.action, "assign");
    assert_eq!(opening.actor, "lead", "the spawner is the asker");
    assert_eq!(opening.target.as_deref(), Some(SEAT));
    assert_eq!(opening.summary.as_deref(), Some(TASK));
    assert_eq!(opening.actor_slot.value(), Some("main"));
    assert_eq!(opening.actor_session.value(), Some(rig.session.as_str()));
    assert_eq!(opening.target_slot.value(), Some(SLOT));
    assert_eq!(opening.target_session.value(), Some(rig.session.as_str()));
    let id = opening
        .reference
        .as_deref()
        .expect("the opening carries its id");
    assert!(
        ae::tracked::is_request_id(id),
        "the id is one ae's minted grammar admits: {id}"
    );
    assert!(
        id.starts_with("ae-"),
        "the lead ruled the existing ae- grammar; the kind names the record: {id}"
    );
    assert!(
        rig.submitted().contains(id),
        "the delivered brief carries the journaled id: {:?}",
        rig.submitted()
    );
}

/// A spawn whose opening cannot be appended publishes no seat and no launch
/// prompt: the seat write and the prompt wait on the journal. This proves the
/// reachable consequence (a refused append leaves nothing deliverable). That
/// the append sits INSIDE the seat-write hold, before the roster publish, is
/// the navigator's code-review criterion (plan r4 §B), not this test's claim:
/// a late append that also waits on the same journal lock is indistinguishable
/// here.
#[test]
fn a_blocked_journal_keeps_the_seat_and_its_prompt_unpublished() {
    if !tmux_here("assign-order") {
        return;
    }
    let rig = Rig::new("asnorder");
    rig.enable_muse_profile();
    let lock_path = ae::store::lock_path(&rig.dir.join("events.jsonl"));
    let held = File::options()
        .append(true)
        .create(true)
        .open(&lock_path)
        .expect("the journal lock file");
    held.try_lock().expect("the fixture holds the journal lock");

    let spawned = std::thread::scope(|scope| {
        let spawning =
            scope.spawn(|| rig.run(ae::cli::SPAWN, &[SEAT, "--using", "musefake", "--", TASK]));
        // The append is blocked, so the seat write that surrounds it must not
        // have published the roster row nor the prompt `_run` consumes.
        let deadline = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < deadline {
            assert!(
                !rig.meta().contains(&format!("seat.{SLOT}=")),
                "the roster row was published before its opening: {}",
                rig.meta()
            );
            assert!(
                !rig.dir.join(format!("launch.{SLOT}.prompt")).exists(),
                "the launch prompt was published before its opening"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        drop(held);
        spawning.join().expect("the spawn thread")
    });
    let (code, stdout, stderr) = spawned;
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let id = single_assign_id(&rig.events());
    let prompt = std::fs::read_to_string(rig.dir.join(format!("launch.{SLOT}.prompt")))
        .expect("the published prompt");
    assert!(
        prompt.contains(&format!(
            "{}/reply --as \"{SEAT}\" \"{id}\" \"<your reply>\"",
            rig.dir.display()
        )),
        "the first consumed prompt carries the journaled id: {prompt}"
    );
    assert!(
        rig.events().contains(&format!(
            "\"action\":\"assign\",\"target\":\"{SEAT}\",\"ref\":\"{id}\""
        )),
        "the opening is the same record the prompt names: {}",
        rig.events()
    );
}

// ── 2. the brief text ───────────────────────────────────────────────────────

/// The brief ends with the exact reply command the ask/review footers print,
/// and the old plain-send instruction is gone.
#[test]
fn the_brief_carries_the_exact_reply_command_of_the_recorded_assignment() {
    if !tmux_here("assign-brief") {
        return;
    }
    let rig = Rig::new("asnbrief");
    let (code, stdout, stderr) = rig.run(ae::cli::SPAWN, &[SEAT, "--using", "fake", "--", TASK]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let id = single_assign_id(&rig.events());
    let submitted = rig.submitted();
    assert_eq!(
        submitted.lines().next(),
        Some(ae::provenance::brief("lead").as_str()),
        "the brief marker is unchanged: {submitted}"
    );
    assert!(
        submitted.contains(&format!(
            "{TASK} — When done, reply back via: {}/reply --as \"{SEAT}\" \"{id}\" \"<your reply>\"",
            rig.dir.display()
        )),
        "the brief carries the chooser's path form with the journaled id: {submitted}"
    );
    assert!(
        !submitted.contains("/send \"lead\""),
        "the plain-send handback is replaced, not offered beside it: {submitted}"
    );
}

// ── 3. who closes it ────────────────────────────────────────────────────────

/// The first reply closes the assignment; a plain send to the asker does not.
#[test]
fn a_plain_send_does_not_close_the_assignment_and_the_first_reply_does() {
    if !tmux_here("assign-close") {
        return;
    }
    let rig = Rig::new("asnclose");
    let (code, stdout, stderr) = rig.run(ae::cli::SPAWN, &[SEAT, "--using", "fake", "--", TASK]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let id = single_assign_id(&rig.events());
    let seat = seat_pane(&rig, SLOT, SEAT);
    lead_as_composer(&rig);

    let (code, stdout, stderr) = run_as(&rig, ae::cli::SEND, &["lead", "handback by send"], &seat);
    assert_eq!(code, Some(0), "send: {stdout}{stderr}");
    let (_, table, _) = rig.run(ae::cli::REQUESTS, &["all"]);
    assert!(
        row(&table, "pending", "assign", &id),
        "a plain send closes nothing: {table}"
    );
    assert!(
        rig.run(ae::cli::RETIRE, &[SEAT]).0 == Some(1),
        "the owed assignment still blocks a retire"
    );

    let (code, stdout, stderr) = run_as(
        &rig,
        ae::cli::REPLY,
        &["--as", SEAT, &id, "done: the widget is built"],
        &seat,
    );
    assert_eq!(code, Some(0), "reply: {stdout}{stderr}");
    assert_eq!(
        stdout,
        format!("reply to lead (pane {}): outcome: sent\n", rig.main_pane),
        "a reply prints its one receipt line"
    );
    let (_, table, _) = rig.run(ae::cli::REQUESTS, &["all"]);
    assert!(
        row(&table, "replied", "assign", &id),
        "the first reply closes the assignment: {table}"
    );
    let replies: Vec<Event> = rig
        .events()
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| event.action == "reply" && event.reference.as_deref() == Some(id.as_str()))
        .collect();
    assert_eq!(replies.len(), 1, "one reply record: {replies:?}");
    assert_eq!(replies[0].actor, SEAT);
    assert_eq!(replies[0].target.as_deref(), Some("lead"));

    let (code, stdout, stderr) = rig.run(ae::cli::RETIRE, &[SEAT]);
    assert_eq!(
        code,
        Some(0),
        "a closed assignment no longer blocks the retire: {stdout}{stderr}"
    );
}

// ── 4. the read surfaces ────────────────────────────────────────────────────

/// `requests` lists the open assignment for both ends, and the seat's own pack
/// carries its age and the exact command, as asks and reviews do.
#[test]
fn requests_lists_the_open_assignment_and_the_seat_pack_carries_its_age_and_command() {
    if !tmux_here("assign-read") {
        return;
    }
    let rig = Rig::new("asnread");
    let (code, stdout, stderr) = rig.run(ae::cli::SPAWN, &[SEAT, "--using", "fake", "--", TASK]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let id = single_assign_id(&rig.events());
    let seat = seat_pane(&rig, SLOT, SEAT);

    // The whole line but its AGE cell, whose value the clock decides.
    let head = format!("{:<8} {:<8} {:<28} ", "pending", "assign", id);
    let tail = format!(" {:<20} {:<20} {TASK}", "lead", SEAT);
    for (mode, pane) in [
        ("all", None),
        ("mine", Some(rig.main_pane.as_str())),
        ("inbox", Some(seat.as_str())),
    ] {
        let (code, stdout, stderr) = match pane {
            Some(pane) => run_as(&rig, ae::cli::REQUESTS, &[mode], pane),
            None => rig.run(ae::cli::REQUESTS, &[mode]),
        };
        assert_eq!(code, Some(0), "requests {mode}: {stderr}");
        assert!(
            stdout
                .lines()
                .filter_map(|line| line.strip_prefix(&head)?.strip_suffix(&tail))
                .any(|cell| cell.len() == 4 && is_age_cell(cell.trim_end())),
            "requests {mode}:\n{stdout}"
        );
    }

    // The seat's own pack: the age cell is a real age, and the reply command is
    // the chooser's path form for this seat and this id.
    let (code, pack, stderr) = seat_pack(&rig, SEAT);
    assert_eq!(code, Some(0), "seat pack: {stderr}");
    let inbox = format!("pending, addressed to this seat:\n  {id}  assign  from lead  ");
    let at = pack
        .find(&inbox)
        .unwrap_or_else(|| panic!("the inbox row: {pack}"));
    let age = pack[at + inbox.len()..]
        .lines()
        .next()
        .unwrap_or_default()
        .trim();
    assert!(
        is_age_cell(age),
        "the row carries its age like an ask: {age:?}\n{pack}"
    );
    let reply = format!(
        "    reply: {}/reply --as \"{SEAT}\" \"{id}\" \"<your reply>\"",
        rig.dir.display()
    );
    assert!(pack.contains(&reply), "the exact command: {pack}");
    assert!(
        pack.contains(&format!("    {TASK}")),
        "the task rides the row: {pack}"
    );

    // The spawner's pack names what it is owed, on the outbox side.
    let (code, pack, stderr) = seat_pack(&rig, "lead");
    assert_eq!(code, Some(0), "lead pack: {stderr}");
    assert!(
        pack.contains(&format!(
            "pending, sent by this seat:\n  {id}  assign  to {SEAT}  "
        )),
        "the spawner sees the obligation: {pack}"
    );
}

// ── 5. retire ───────────────────────────────────────────────────────────────

/// An open assignment counts as an owed reply for the retire guard; the flag
/// closes it with the caller's reason, and the row then reads retired.
#[test]
fn retire_refuses_an_open_assignment_and_drop_owed_closes_it_with_the_reason() {
    if !tmux_here("assign-retire") {
        return;
    }
    let rig = Rig::new("asnretire");
    let (code, stdout, stderr) = rig.run(ae::cli::SPAWN, &[SEAT, "--using", "fake", "--", TASK]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let id = single_assign_id(&rig.events());
    let seat = seat_pane(&rig, SLOT, SEAT);

    let (code, stdout, stderr) = rig.run(ae::cli::RETIRE, &[SEAT]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("Error: 'helper' owes tracked replies; nothing was retired."),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("  {id} assign from lead (")),
        "the guard names the kind, the asker and the id: {stderr}"
    );
    assert!(stderr.contains("s ago)"), "and its age: {stderr}");
    assert!(
        stderr.contains("or use: ") && stderr.contains("retire helper --drop-owed <reason>\n"),
        "and the one repair: {stderr}"
    );
    assert_eq!(
        seat_pane(&rig, SLOT, SEAT),
        seat,
        "the refused retire kept the pane"
    );

    let (code, stdout, stderr) = rig.run(
        ae::cli::RETIRE,
        &[SEAT, "--drop-owed", "brief handback dropped at cleanup"],
    );
    assert_eq!(code, Some(0), "drop-owed: {stdout}{stderr}");
    assert!(
        !rig.panes().iter().any(|(_, slot, _)| slot == SLOT),
        "the pane is gone: {:?}",
        rig.panes()
    );

    let closures: Vec<Event> = rig
        .events()
        .lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| event.action == "retire-request")
        .collect();
    assert_eq!(closures.len(), 1, "one reasoned closure: {closures:?}");
    assert_eq!(closures[0].reference.as_deref(), Some(id.as_str()));
    assert_eq!(closures[0].target_slot.value(), Some(SLOT));
    assert_eq!(
        closures[0].summary.as_deref(),
        Some("brief handback dropped at cleanup")
    );

    let (_, table, _) = rig.run(ae::cli::REQUESTS, &["all"]);
    assert!(
        row(&table, "retired", "assign", &id),
        "the row reads retired, not pending: {table}"
    );
    assert!(
        table
            .lines()
            .any(|line| line.contains(&id) && line.ends_with("brief handback dropped at cleanup")),
        "the reason is the row's summary: {table}"
    );
}

// ── 6. who gets no assignment ───────────────────────────────────────────────

/// Neither a taskless spawn nor an outside (no pane identity) spawn can hand a
/// reply back to anyone: both keep their old text and journal no assignment.
#[test]
fn a_taskless_or_outside_spawn_mints_no_assignment() {
    if !tmux_here("assign-none") {
        return;
    }
    let rig = Rig::new("asnnone");
    let outside = ae()
        .arg(ae::cli::SPAWN)
        .arg(&rig.dir)
        .args(["outside", "--using", "fake", "--", "do the thing"])
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .output()
        .expect("the ae binary should run");
    assert_eq!(
        outside.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&outside.stdout),
        String::from_utf8_lossy(&outside.stderr)
    );
    let (code, stdout, stderr) = rig.run(ae::cli::SPAWN, &["quiet", "--using", "fake"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    assert!(
        assignments(&rig).is_empty(),
        "no assignment without a reply address or a task: {}",
        rig.events()
    );
    let submitted = rig.submitted();
    assert!(submitted.contains("do the thing"), "{submitted}");
    assert!(
        submitted.contains("You were spawned into an ae workspace."),
        "{submitted}"
    );
    assert!(
        !submitted.contains("reply back via:"),
        "both briefs keep their old text: {submitted}"
    );
}

/// A caller outside this session, or with no routing slot, keeps the plain
/// send line: lead ruling ae-20261203T022725Z-48689dd7.
#[test]
fn a_cross_session_or_slotless_caller_keeps_the_plain_send_line() {
    if !tmux_here("assign-caller") {
        return;
    }
    let rig = Rig::new("asncaller");
    let (ok, pane) = rig.tmux(&[
        "new-session",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-s",
        "asnother",
        "sh",
    ]);
    assert!(ok, "the other session starts: {pane}");
    let other = pane.trim().to_owned();
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &other, "@ae_agent", "lead"])
            .0
    );
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &other, "@ae_slot", "main"])
            .0
    );
    let (code, stdout, stderr) = run_as(
        &rig,
        ae::cli::SPAWN,
        &["crosser", "--using", "fake", "--", "cross task"],
        &other,
    );
    assert_eq!(code, Some(0), "cross-session: {stdout}{stderr}");

    let (ok, pane) = rig.tmux(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &rig.session,
        "-n",
        "slotless",
        "sh",
    ]);
    assert!(ok, "the slotless window starts: {pane}");
    let slotless = pane.trim().to_owned();
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &slotless, "@ae_agent", "lead"])
            .0
    );
    let (code, stdout, stderr) = run_as(
        &rig,
        ae::cli::SPAWN,
        &["slotless", "--using", "fake", "--", "slotless task"],
        &slotless,
    );
    assert_eq!(code, Some(0), "slotless: {stdout}{stderr}");

    assert!(
        assignments(&rig).is_empty(),
        "neither caller mints one: {}",
        rig.events()
    );
    let submitted = rig.submitted();
    assert!(
        submitted.contains("/send \"@asnother:lead\" \"<your reply>\""),
        "a cross-session caller keeps the plain send line to its qualified name: {submitted}"
    );
    assert!(
        submitted.contains("/send \"lead\" \"<your reply>\""),
        "a slotless caller keeps the plain send line to its display: {submitted}"
    );
    assert!(
        !submitted.contains("/reply --as"),
        "no reply command without a routed asker: {submitted}"
    );
}

// ── 7. slot quarantine ──────────────────────────────────────────────────────

/// A pending assignment whose seat row never landed quarantines its slot: the
/// next spawn takes the next slot, the stale row is not the new seat's inbox,
/// and the spawner's `withdraw` frees the slot for reuse.
#[test]
fn a_pending_assignment_quarantines_its_slot_until_the_spawner_withdraws_it() {
    if !tmux_here("assign-quarantine") {
        return;
    }
    let rig = Rig::new("asnq");
    let id = "ae-20260901T100000Z-0000000b";
    let planted = format!(
        r#"{{"ts":"2026-09-01T10:00:00Z","actor":"lead","action":"assign","target":"lost","ref":"{id}","actor_slot":"main","actor_session":"{s}","target_slot":"spawned.0","target_session":"{s}","summary":"lost brief"}}"#,
        s = rig.session
    );
    let existing = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
    std::fs::write(
        rig.dir.join("events.jsonl"),
        format!("{existing}{planted}\n"),
    )
    .expect("the crash-shaped journal");
    assert!(
        !rig.meta().contains("seat.spawned.0="),
        "no row holds the slot"
    );

    let (code, stdout, stderr) = rig.run(
        ae::cli::SPAWN,
        &["fresh", "--using", "fake", "--", "fresh task"],
    );
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta().contains("seat.spawned.1=fresh"),
        "the quarantined slot is skipped: {}",
        rig.meta()
    );
    let seat = seat_pane(&rig, "spawned.1", "fresh");
    let (code, inbox, stderr) = run_as(&rig, ae::cli::REQUESTS, &["inbox"], &seat);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        !inbox.contains(id),
        "the stale assignment is not the new seat's: {inbox}"
    );
    let (_, table, _) = rig.run(ae::cli::REQUESTS, &["all"]);
    assert!(
        row(&table, "pending", "assign", id),
        "the spawner still owes it: {table}"
    );

    let (code, stdout, stderr) = rig.run(ae::cli::WITHDRAW, &[id, "the seat never landed"]);
    assert_eq!(code, Some(0), "withdraw: {stdout}{stderr}");
    let (_, table, _) = rig.run(ae::cli::REQUESTS, &["all"]);
    assert!(row(&table, "cancelled", "assign", id), "withdrawn: {table}");

    let (code, stdout, stderr) = rig.run(
        ae::cli::SPAWN,
        &["next", "--using", "fake", "--", "next task"],
    );
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta().contains("seat.spawned.0=next"),
        "the freed slot is reused: {}",
        rig.meta()
    );
}

// ── 8. rollback and the kept seat ───────────────────────────────────────────

/// A spawn whose task body cannot be stored rolls the seat back and the
/// journaled opening is cancelled, never left pending.
#[test]
fn a_rolled_back_spawn_leaves_the_assignment_cancelled() {
    if !tmux_here("assign-rollback") {
        return;
    }
    let rig = Rig::new("asnroll");
    std::fs::write(rig.dir.join("messages"), "not a directory").expect("the blocker");
    let (code, stdout, stderr) = rig.run(
        ae::cli::SPAWN,
        &["doomed", "--using", "codexish", "--", "a task"],
    );
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("spawn rolled back"), "{stderr}");

    let ids: Vec<String> = assignments(&rig)
        .into_iter()
        .filter_map(|event| event.reference)
        .collect();
    assert_eq!(
        ids.len(),
        1,
        "the opening is journaled before the store that fails, then cancelled: {ids:?}"
    );
    let (_, table, _) = rig.run(ae::cli::REQUESTS, &["all"]);
    assert!(
        !table
            .lines()
            .any(|line| line.starts_with("pending") && line.contains("assign")),
        "no phantom obligation survives the rollback: {table}"
    );
    assert!(
        row(&table, "cancelled", "assign", &ids[0]),
        "the minted opening is closed by the rollback, not left pending: {table}"
    );
}

/// A live seat whose brief was refused is KEPT with the retry armed: its one
/// opening stays open, and the armed retry carries the same brief text and id.
#[test]
fn a_seat_kept_by_a_refused_brief_keeps_one_open_assignment() {
    if !tmux_here("assign-kept") {
        return;
    }
    let rig = Rig::new("asnkept");
    rig.make_claude_input_busy();
    let (code, stdout, stderr) = rig.run(
        ae::cli::SPAWN,
        &["stalled", "--using", "fake", "--", "finish the task"],
    );
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("SPAWN INCOMPLETE"), "{stderr}");
    let id = single_assign_id(&rig.events());
    assert!(
        rig.panes()
            .iter()
            .any(|(_, slot, agent)| slot == SLOT && agent == "stalled"),
        "the partial pane survives: {:?}",
        rig.panes()
    );
    let (_, table, _) = rig.run(ae::cli::REQUESTS, &["all"]);
    assert!(row(&table, "pending", "assign", &id), "still owed: {table}");
    let retry = std::fs::read_to_string(rig.dir.join("brief-retry.spawned.0.rec"))
        .expect("the armed retry");
    assert!(
        retry.contains(&id),
        "the retry delivers the same brief, so the same id: {retry}"
    );
}

// ── 8. the resume trim ──────────────────────────────────────────────────────

/// An open assignment's opening survives the resume trim exactly as an open
/// ask's does; a closed one that lies whole in the cut region may go.
#[test]
fn an_open_assignment_survives_the_resume_trim() {
    let id = "ae-20260901T100000Z-0000000a";
    let opening = record("assign", "lead", "helper", "main", "spawned.0", id);
    let answer = record("reply", "helper", "lead", "spawned.0", "main", id);
    let filler = r#"{"ts":"2026-09-02T00:00:00Z","actor":"human","action":"memo"}"#.to_owned();
    let key = SessionKey {
        name: "trimfix",
        id: None,
    };

    let open = [opening.as_str()];
    let held = ae::session::trimhold::hold(&open, &[filler.as_str()], &[], key, 1);
    assert_eq!(
        held.marks,
        [true],
        "an open assignment is held like an open ask"
    );
    assert_eq!(held.kept, 1);

    let text = format!("{}\n", open[0]);
    let rows = ae::requests::states(text.as_bytes());
    assert_eq!(rows.len(), 1, "the reader sees the assignment opening");
    assert_eq!(rows[0].kind.as_slice(), b"assign");
    assert_eq!(rows[0].status, ae::requests::Status::Pending);

    let closed = [opening.as_str(), answer.as_str()];
    let cut = ae::session::trimhold::hold(&closed, &[filler.as_str()], &[], key, 2);
    assert_eq!(
        cut.marks,
        [false, false],
        "a closed assignment that lies whole in the cut region may go"
    );
}

// ── 9. the older core ───────────────────────────────────────────────────────

#[path = "../spec/spawntask_base_event.rs"]
mod base_event;

/// The base core's own parser (frozen from 73cfc7734) reads the shipped
/// assignment and the reply that follows it: the journal is neither refused
/// nor lost by an older ae.
#[test]
fn the_base_event_parser_reads_the_shipped_assignment() {
    if !tmux_here("assign-base") {
        return;
    }
    let rig = Rig::new("asnbase");
    let (code, stdout, stderr) = rig.run(ae::cli::SPAWN, &[SEAT, "--using", "fake", "--", TASK]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let id = single_assign_id(&rig.events());
    let seat = seat_pane(&rig, SLOT, SEAT);
    lead_as_composer(&rig);
    let (code, stdout, stderr) = run_as(&rig, ae::cli::REPLY, &["--as", SEAT, &id, "done"], &seat);
    assert_eq!(code, Some(0), "reply: {stdout}{stderr}");

    let events = rig.events();
    let assign_line = events
        .lines()
        .find(|line| line.contains("\"action\":\"assign\""))
        .expect("the shipped assignment line");
    let opening = Event::parse_line(assign_line).expect("the product parses its own record");
    let parsed = base_event::parse(assign_line).expect("the base parser accepts the assignment");
    assert_eq!(
        parsed.ts, opening.ts,
        "the base reader reads the opening's stamp"
    );
    assert_eq!(parsed.action, "assign");
    assert_eq!(parsed.actor, "lead");
    assert_eq!(parsed.target.as_deref(), Some(SEAT));
    assert_eq!(parsed.reference.as_deref(), Some(id.as_str()));
    assert_eq!(parsed.target_slot.value(), Some(SLOT));
    assert_eq!(parsed.target_session.value(), Some(rig.session.as_str()));

    let reply_line = events
        .lines()
        .find(|line| line.contains("\"action\":\"reply\"") && line.contains(&id))
        .expect("the shipped reply line");
    let answer = Event::parse_line(reply_line).expect("the product parses the reply");
    let parsed =
        base_event::parse(reply_line).expect("the base parser reads on past the assignment");
    assert_eq!(
        parsed.ts, answer.ts,
        "the base reader reads the reply's own stamp"
    );
    assert_eq!(parsed.reference.as_deref(), Some(id.as_str()));
    assert_eq!(parsed.actor, SEAT);
}
