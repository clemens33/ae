//! Frozen phoneboard acceptance, item 4: the phone gets no receipt of a relay that was sent, and
//! still gets the receipt of every relay that did not surely arrive.
//!
//! Oracle: the ruled contract `.local/brief-phoneboard.md` of 27 December 2026. The rows come from
//! the real writer, `receipt_echo`, and pass the bridge's own line filter, so a change of the
//! written form cannot leave the filter behind.

use std::path::Path;

use super::receipt_echo;
use crate::config::RelayReplies;
use crate::telegram::{Outbound, Wanted};
use crate::time::Timestamp;
use crate::tracked::{Receipt, chat_line_for};

const ID: &str = "ae-20261227T090000Z-0000abcd";
/// Task words that look like the end of a receipt of a sent relay.
const QUOTED: &str = "the note says (sent), request ae-20261227T085900Z-0000ffff";

/// What the phone gets of `line`, for an orchestrator whose `relay_replies` is `replies`.
fn phone(line: &str, replies: RelayReplies) -> Option<String> {
    let mut bridge = Outbound::new(Path::new("/nowhere/sessions/orch"), "orch");
    bridge.relay_replies = replies;
    match bridge.wanted(line.as_bytes()) {
        Wanted::Send(text) => Some(text),
        Wanted::Skip | Wanted::Stale => None,
    }
}

#[test]
fn phoneboard_a_sent_relay_gives_no_receipt_on_the_phone() {
    let long = "a long task ".repeat(20);
    for replies in [RelayReplies::Hidden, RelayReplies::Shown] {
        for task in ["check it", "is it (uncertain), request r-1", QUOTED, &long] {
            let line = receipt_echo("home", task, Receipt::Sent.word(), ID);
            assert_eq!(phone(&line, replies), None, "{task:?}");
        }
    }
}

/// Green before the code as well: the ruling hides nothing that is not surely delivered.
#[test]
fn phoneboard_every_other_outcome_still_shows_its_receipt() {
    // The writer knows the first two. The other three are synthetic: a relay that is refused
    // before its claim writes no receipt today. The ruling holds for every word but `sent`.
    let outcomes = [
        Receipt::Uncertain.word(),
        Receipt::NotDelivered.word(),
        "refused",
        "held",
        "not sent",
    ];
    for replies in [RelayReplies::Hidden, RelayReplies::Shown] {
        for outcome in outcomes {
            for task in ["check it", "(sent)", QUOTED] {
                let line = receipt_echo("home", task, outcome, ID);
                let want =
                    format!("[orch] ae:relay\nrouted to home: {task} ({outcome}), request {ID}");
                assert_eq!(phone(&line, replies), Some(want));
            }
        }
    }
}

/// Green before the code as well: only ae's own receipt is one. A seat that says the same words
/// and another ae line stay on the phone.
#[test]
fn phoneboard_the_words_of_a_receipt_from_another_speaker_still_show() {
    let words = format!("routed to home: check it (sent), request {ID}");
    for actor in ["lead", "watchdog", "ae:compact"] {
        let at = Timestamp::from_epoch(1_798_362_000);
        let line = chat_line_for(at, actor, "", ID, &words);
        let want = format!("[orch] {actor}\n{words}");
        assert_eq!(phone(&line, RelayReplies::Hidden), Some(want));
    }
}
