//! Phoneboard acceptance, ruling 6: `/board` is a command of the phone and none of Teams.
//!
//! Oracle: the ruled contract `.local/brief-phoneboard.md` of 27 December 2026, rulings 6 and
//! 8 (d), never the code.

use crate::teams::Worker;

use super::fixture::{
    BASE_TIME, FAKE_ACCOUNT, FakeEffects, FakeGateway, FakeWorld, Scratch, reply_list,
    reply_profile, reply_send, root_item, strip_nonce_prefix,
};

/// Green before the code as well. Wrong implementations caught: a command that both bridges
/// answer because they share the routing, the usage of `/board` for a wrong spelling, and a Teams
/// help that names it.
#[test]
fn phoneboard_teams_knows_no_board_and_its_help_names_none() {
    let asks = [
        "/board",
        "/board backlog",
        "/board x",
        "/board@ae_bot",
        "/help",
    ];
    let scratch = Scratch::new("phoneboard-commands");
    let world = FakeWorld::with_orch(&scratch.root);
    let effects = FakeEffects::new();
    let lists = (1..)
        .zip(asks)
        .map(|(n, ask)| {
            let item = root_item(&format!("ask-{n}"), BASE_TIME + n, FAKE_ACCOUNT, ask);
            reply_list(vec![item], false, None)
        })
        .collect();
    let sends = (1..=asks.len())
        .map(|n| reply_send(&format!("answer-{n}")))
        .collect();
    let gw = FakeGateway::by_tool(vec![reply_profile(FAKE_ACCOUNT)], lists, sends);
    let mut worker =
        Worker::open(scratch.client(&gw.endpoint), &scratch.state, BASE_TIME).expect("open worker");
    for (step, _) in (0_i64..).zip(asks) {
        let _ = worker.cycle(BASE_TIME + 5 + step * 5, &world, &effects);
    }

    let sent = gw.sent_bodies();
    let answers: Vec<&str> = sent
        .iter()
        .map(|raw| strip_nonce_prefix(raw).expect("nonce prefix"))
        .collect();
    assert_eq!(answers.len(), asks.len(), "one answer each: {answers:?}");
    for (ask, answer) in asks.iter().zip(&answers[..4]) {
        assert!(answer.starts_with("Unknown command"), "{ask}: {answer}");
    }
    let help = answers[4];
    assert!(help.contains("/list"), "the help of Teams: {help}");
    assert!(!help.contains("/board"), "{help}");
    assert!(effects.asks().is_empty(), "no session is asked");
}
