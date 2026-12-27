//! Phoneboard acceptance, ruling 5: Teams shows no receipt of a relay that was sent, and still
//! shows the receipt of a relay that did not surely arrive.
//!
//! Oracle: the ruled contract `.local/brief-phoneboard.md` of 27 December 2026, rulings 5 and
//! 8 (a), never the code. `relay/phoneboard_receipt_spec.rs` pins the words of a receipt to its
//! real writer.

use std::path::Path;

use crate::store;
use crate::teams::{Pumps, Worker};
use crate::time::Timestamp;
use crate::tracked::{Receipt, chat_line_for};

use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FakeGateway, FakeWorld, Scratch, drain_passes, reply_profile,
    reply_send, strip_nonce,
};

/// The orchestrator of `dir` gets the receipt `outcome` of its relay `id`. The words of it.
fn receipt(dir: &Path, epoch: i64, outcome: Receipt, id: &str) -> String {
    let words = format!(
        "routed to home: check it ({}), request {id}",
        outcome.word()
    );
    let line = chat_line_for(Timestamp::from_epoch(epoch), "ae:relay", "", id, &words);
    store::open(dir)
        .append_event(&line)
        .expect("append the receipt");
    words
}

/// Wrong implementations caught: a skip that only the Telegram bridge knows, and a skip of every
/// receipt.
#[test]
fn phoneboard_teams_posts_no_sent_receipt_and_still_an_uncertain_one() {
    let scratch = Scratch::new("phoneboard-receipt");
    let gw = FakeGateway::by_tool(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![],
        vec![reply_send("receipt-1"), reply_send("receipt-2")],
    );
    let settings = scratch.settings_all(&gw.endpoint);
    let world = FakeWorld::with_orch(&scratch.root);
    let dir = &world.sessions[0].dir;
    receipt(
        dir,
        BASE_TIME + 1,
        Receipt::Sent,
        "ae-20261227T090000Z-0000abcd",
    );
    let uncertain = receipt(
        dir,
        BASE_TIME + 2,
        Receipt::Uncertain,
        "ae-20261227T090100Z-0000abce",
    );

    let mut worker =
        Worker::open(Scratch::client(&settings), &scratch.state, BASE_TIME).expect("open worker");
    let mut pumps = Pumps::new(&scratch.state, &settings, BASE_TIME - 600).expect("open the pumps");
    let drained = drain_passes(
        &mut pumps,
        &mut worker,
        BASE_TIME + 10,
        &world,
        &scratch.config_path(),
        6,
    );
    assert_eq!(drained.last_owed, 0, "nothing is left to post");
    let sent = gw.sent_bodies();
    let posts: Vec<&str> = sent
        .iter()
        .map(|body| strip_nonce(body).expect("a nonce"))
        .collect();
    assert_eq!(posts.len(), 1, "one receipt is posted: {posts:?}");
    assert!(posts[0].contains(&uncertain), "{posts:?}");
}
