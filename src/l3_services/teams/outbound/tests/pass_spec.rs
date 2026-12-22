//! What one outbound pass counts and writes: an idle pass writes no cursor, a
//! pass that moved a cursor owes nothing and one that could not write it owes
//! the session, and a pass that may not send still counts the rows that wait
//! and the sessions that owe a row.
//!
//! Oracle: the outbound design (`owed` counts the sessions whose next row is
//! not delivered, `waiting_rows` the sessions whose next row waits for an
//! unresolved post, a cursor is written only when it moved). All names and
//! identifiers are synthetic.

use std::fs;
use std::os::unix::fs::MetadataExt as _;

use crate::teams::{CURSOR_FILE, Pumps, Worker};
use crate::telegram::routing::Seat;

use super::fixture::{
    ALPHA_SID, BASE_TIME, BETA_SID, FAKE_ACCOUNT, FakeGateway, FakeWorld, REUSED_SID, SEND_TOOL,
    Scratch, ScriptedReply, append_chat, append_non_human_event, make_session, reply_profile,
    reply_send, reply_tool_error,
};

#[test]
fn an_idle_pass_writes_no_cursor() {
    let scratch = Scratch::new("pass-idle");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![reply_send("idle-1")],
    );
    let settings = scratch.settings_outbound_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let world = FakeWorld::with_sessions(vec![alpha.clone()], Seat::Vacant);
    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "alpha row");
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    let config = scratch.config_path();

    let first = pumps.pass(&mut worker, BASE_TIME + 5, &world, &config);
    assert_eq!(first.delivered, 1, "the row is delivered");
    let path = alpha.dir.join(CURSOR_FILE);
    // A write replaces the file by a rename: the open handle keeps the old file.
    let held = fs::File::open(&path).expect("cursor written");
    let before = held.metadata().expect("cursor meta").ino();

    // Nothing new in the log: the pass leaves the cursor file as it is.
    let idle = pumps.pass(&mut worker, BASE_TIME + 10, &world, &config);
    assert_eq!((idle.delivered, idle.owed), (0, 0));
    let after = fs::metadata(&path).expect("cursor still there").ino();
    assert_eq!(after, before, "the cursor file was not rewritten");
}

#[test]
fn a_pass_that_moved_a_cursor_owes_nothing() {
    let scratch = Scratch::new("pass-moved");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    let settings = scratch.settings_outbound_all(&gw.endpoint);
    let gamma = make_session(&scratch.root, "gamma", REUSED_SID, false);
    let world = FakeWorld::with_sessions(vec![gamma.clone()], Seat::Vacant);
    append_non_human_event(&gamma.dir, BASE_TIME + 1, "lead", "ask", "peer ask");
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");

    // The only line is not a row: it is skipped and the cursor moves past it.
    let pass = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    assert_eq!((pass.delivered, pass.skipped), (0, 1));
    assert!(gamma.dir.join(CURSOR_FILE).is_file(), "the cursor moved");
    assert_eq!(pass.owed, 0, "nothing is owed");
}

#[test]
fn a_pass_that_cannot_write_the_cursor_owes_the_session() {
    let scratch = Scratch::new("pass-unwritable");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    let settings = scratch.settings_outbound_all(&gw.endpoint);
    let gamma = make_session(&scratch.root, "gamma", REUSED_SID, false);
    let world = FakeWorld::with_sessions(vec![gamma.clone()], Seat::Vacant);
    append_non_human_event(&gamma.dir, BASE_TIME + 1, "lead", "ask", "peer ask");
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    // The lock of the cursor is a directory: the lock is refused, whoever runs the test.
    let lock = crate::store::lock_path(&gamma.dir.join(CURSOR_FILE));
    fs::create_dir(&lock).expect("lock path as a directory");

    let pass = pumps.pass(&mut worker, BASE_TIME + 5, &world, &scratch.config_path());
    assert_eq!(
        pass.owed, 1,
        "the session is owed until its cursor is written"
    );
    assert!(!gamma.dir.join(CURSOR_FILE).exists(), "no cursor was made");
}

#[test]
fn a_pass_held_by_a_rate_deadline_counts_waiting_rows_and_owing_sessions() {
    let scratch = Scratch::new("pass-held");
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], vec![], vec![]);
    gw.push_send_for("alpha ambiguous", vec![ScriptedReply::DropAfterRead]);
    gw.push_send_for(
        "beta limited",
        vec![reply_tool_error(
            SEND_TOOL,
            "rate_limited Retry after 30 seconds.",
        )],
    );
    let settings = scratch.settings_outbound_all(&gw.endpoint);
    let alpha = make_session(&scratch.root, "alpha", ALPHA_SID, false);
    let beta = make_session(&scratch.root, "beta", BETA_SID, false);
    let gamma = make_session(&scratch.root, "gamma", REUSED_SID, false);
    let world = FakeWorld::with_sessions(
        vec![alpha.clone(), beta.clone(), gamma.clone()],
        Seat::Vacant,
    );
    append_chat(&alpha.dir, BASE_TIME + 1, "lead", "alpha ambiguous");
    append_chat(&beta.dir, BASE_TIME + 2, "lead", "beta limited");
    append_non_human_event(&gamma.dir, BASE_TIME + 3, "lead", "ask", "peer ask");
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open pumps");
    let config = scratch.config_path();

    // Alpha's post may have been created; beta's is refused with a deadline.
    let first = pumps.pass(&mut worker, BASE_TIME + 5, &world, &config);
    assert_eq!(first.delivered, 0);
    assert_eq!(gw.sent_bodies().len(), 2, "one post each");
    assert_eq!(worker.status().not_before, Some(BASE_TIME + 35));

    // The deadline holds every send: the pass sends nothing and still counts
    // what waits (alpha) and what is owed (alpha and beta, not gamma).
    let held = pumps.pass(&mut worker, BASE_TIME + 10, &world, &config);
    assert_eq!(gw.sent_bodies().len(), 2, "nothing sent while held");
    assert_eq!(held.delivered, 0);
    assert_eq!(held.owed, 2, "alpha and beta owe a row, gamma has none");
    assert_eq!(pumps.status().waiting_rows, 1, "only alpha waits");
    assert!(held.next_due.is_some(), "the deadline is a due time");
}
