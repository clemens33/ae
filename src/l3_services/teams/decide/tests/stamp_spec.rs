//! The unexplained board of the DECIDE reader is told once for each change of
//! the board: a repeat of the same board is silent, a new change with no
//! record is told again.
//!
//! Oracle: the DECIDE design (a board that changed without an audit event
//! posts nothing and is counted; the condition is told once while it lasts).
//! All names and identifiers are synthetic.

use crate::teams::{OutboundNotice, Pumps, Worker};

use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FakeGateway, FakeWorld, ORCH_SID_A, Scratch, reply_profile, set_board,
    write_unaudited_board_record,
};

#[test]
fn an_unexplained_board_is_told_once_for_each_change_of_the_board() {
    let scratch = Scratch::new("stamp-unexplained");
    let gw = FakeGateway::new(vec![reply_profile(FAKE_ACCOUNT)], vec![]);
    let settings = scratch.settings(&gw.endpoint);
    let world = FakeWorld::orch(&scratch.root, "orch", ORCH_SID_A);
    let dir = world.orch_dir();
    set_board(dir, BASE_TIME + 1, "DECIDE\nD1 | Audited? 1) Yes 2) No\n");
    write_unaudited_board_record(
        dir,
        BASE_TIME + 30,
        "DECIDE\nD1 | First edit? 1) Yes 2) No\n",
    );
    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open w");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open p");
    let config = scratch.config_path();

    let first = pumps.pass(&mut worker, BASE_TIME + 35, &world, &config);
    assert!(first.notices.contains(&OutboundNotice::DecideUnexplained));
    assert_eq!(pumps.status().decide_unexplained, 1);

    // The same board once more: the condition is not told again.
    let again = pumps.pass(&mut worker, BASE_TIME + 40, &world, &config);
    assert!(!again.notices.contains(&OutboundNotice::DecideUnexplained));
    assert_eq!(pumps.status().decide_unexplained, 1);

    // The board changes again with no record: a new condition, told again.
    write_unaudited_board_record(
        dir,
        BASE_TIME + 60,
        "DECIDE\nD1 | Second edit? 1) Yes 2) No\n",
    );
    let next = pumps.pass(&mut worker, BASE_TIME + 65, &world, &config);
    assert!(next.notices.contains(&OutboundNotice::DecideUnexplained));
    assert_eq!(pumps.status().decide_unexplained, 2);
    assert!(gw.sent_bodies().is_empty(), "nothing is posted meanwhile");
}
