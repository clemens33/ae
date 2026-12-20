//! The fold of the `answered on the board` section over a hand-made journal:
//! what each word needs, and what each refusal says.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "a fixture builds its own records and states what it expects"
)]

use super::{Answered, Facts, Pick, choice_of, fold};
use crate::desk::{Desk, Id, Section, parse_input};
use crate::events::Event;
use crate::time::Timestamp;

const ORCH: &str = "11111111-2222-4333-8444-555555555555";
const TARGET: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
const TEXT: &str = "Publish the report? 1) Publish 2) Wait #report";
const BOARD_AT: i64 = 1_700_000_100;

fn at(epoch: i64) -> Timestamp {
    Timestamp::from_epoch(epoch)
}

fn d1() -> Id {
    Id {
        section: Section::Decide,
        number: 1,
    }
}

fn board(text: &str, updated: i64) -> Desk {
    Desk {
        updated: at(updated),
        items: parse_input(format!("DECIDE\nD1 | {text}\n").as_bytes()).expect("a board"),
    }
}

fn line(fields: &[(&str, &str)]) -> Event {
    let members: Vec<String> = fields
        .iter()
        .map(|(key, value)| format!("{key:?}:{value:?}"))
        .collect();
    Event::parse_line(&format!("{{{}}}", members.join(","))).expect("a record")
}

fn audit(ts: i64, summary: &str) -> Event {
    line(&[
        ("ts", &at(ts).to_string()),
        ("actor", "boss"),
        ("action", "desk"),
        ("summary", summary),
    ])
}

fn task(text: &str, answer: &str) -> String {
    format!("The owner answered decision D1 ({text}) with {answer}.")
}

fn attempt(ts: i64, id: &str, cited: Option<&str>, task: &str) -> Event {
    let ts = at(ts).to_string();
    let mut fields = vec![
        ("ts", ts.as_str()),
        ("actor", "boss"),
        ("action", "relay-attempt"),
        ("ref", id),
        ("summary", task),
        ("actor_session_id", ORCH),
        ("target_session_id", TARGET),
        ("target_slot", "main"),
        ("target_session", "target"),
    ];
    if let Some(cited) = cited {
        fields.extend([("relay_mode", "bound"), ("owner_input", cited)]);
    }
    line(&fields)
}

/// The opening of the owner ask `ask`.
fn ask_event(ask: &str) -> Event {
    line(&[
        ("ts", &at(BOARD_AT).to_string()),
        ("actor", "console:local"),
        ("action", "ask"),
        ("ref", ask),
    ])
}

fn result(ts: i64, id: &str, outcome: &str) -> Event {
    line(&[
        ("ts", &at(ts).to_string()),
        ("actor", "boss"),
        ("action", "relay-result"),
        ("ref", id),
        ("outcome", outcome),
    ])
}

/// The owner's choice `D1 <choice>` as the ask `ask` at journal position `pos`.
fn pick(pos: usize, ask: &str, choice: usize) -> Pick {
    Pick {
        at: pos,
        ts: at(1_700_000_000 + i64::try_from(pos).expect("a small position")),
        ask: ask.to_owned(),
        item: d1(),
        choice,
    }
}

struct Case {
    board: Desk,
    events: Vec<Event>,
    picks: Vec<Pick>,
    lost: Option<&'static str>,
    uuid: &'static str,
}

impl Case {
    /// The board of `TEXT`, opened by the one audit event the case starts
    /// with, at journal position 0.
    fn new() -> Self {
        Self {
            board: board(TEXT, BOARD_AT),
            events: vec![audit(BOARD_AT, "+D1 (1 item)")],
            picks: Vec::new(),
            lost: None,
            uuid: ORCH,
        }
    }

    fn rows(&self) -> Vec<Answered> {
        fold(&Facts {
            board: &self.board,
            events: &self.events,
            lost: self.lost,
            uuid: self.uuid,
            picks: &self.picks,
        })
    }

    fn only(&self) -> Answered {
        let mut rows = self.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        rows.remove(0)
    }

    fn push(&mut self, event: Event) -> usize {
        self.events.push(event);
        self.events.len() - 1
    }

    /// The owner's choice (its ask opening, then the pick of it) and the
    /// relay that cites it, quoting `text`.
    fn relayed(&mut self, ask: &str, relay: &str, choice: usize, text: &str, outcome: &str) {
        let pos = self.push(ask_event(ask));
        self.picks.push(pick(pos, ask, choice));
        self.push(attempt(
            BOARD_AT + 1,
            relay,
            Some(ask),
            &task(text, &choice.to_string()),
        ));
        self.push(result(BOARD_AT + 2, relay, outcome));
    }
}

#[test]
fn a_choice_after_the_opening_that_nothing_relayed_is_held() {
    let mut case = Case::new();
    case.picks.push(pick(1, "ask-1", 2));
    let held = case.only();
    assert_eq!((held.item.as_str(), held.word), ("D1", "held"));
    assert!(held.detail.contains("ask-1"), "{held:?}");
    assert!(held.detail.contains("chose 2"), "{held:?}");
}

#[test]
fn a_choice_the_item_does_not_offer_is_no_selection() {
    let mut case = Case::new();
    case.picks.push(pick(1, "ask-1", 3));
    case.picks.push(pick(2, "ask-2", 0));
    assert_eq!(case.rows(), Vec::new());
}

#[test]
fn a_choice_older_than_the_present_opening_is_no_selection() {
    let mut case = Case::new();
    case.events = vec![
        audit(BOARD_AT - 90, "+D1 (1 item)"),
        audit(BOARD_AT - 80, "-D1 (0 items)"),
        audit(BOARD_AT, "+D1 (1 item)"),
    ];
    case.picks.push(pick(1, "ask-1", 1));
    assert_eq!(case.rows(), Vec::new());
}

#[test]
fn a_sent_relay_that_cites_the_present_choice_and_quotes_the_item_is_sent() {
    let mut case = Case::new();
    case.relayed("ask-1", "relay-1", 1, TEXT, "sent");
    let sent = case.only();
    assert_eq!(sent.word, "sent");
    for part in ["chose 1", "ask-1", "sent to target:main", "relay-1"] {
        assert!(sent.detail.contains(part), "{part}: {sent:?}");
    }
}

#[test]
fn a_relay_of_an_older_opening_never_counts_for_a_reopened_id() {
    let mut case = Case::new();
    case.relayed("ask-1", "relay-1", 1, TEXT, "sent");
    case.events.push(audit(BOARD_AT + 10, "-D1 (0 items)"));
    case.events.push(audit(BOARD_AT + 11, "+D1 (1 item)"));
    case.board.updated = at(BOARD_AT + 11);
    assert_eq!(case.rows(), Vec::new());

    // The old choice, cited by a new relay that quotes the same item, is no
    // choice of this opening.
    case.push(attempt(
        BOARD_AT + 12,
        "relay-2",
        Some("ask-1"),
        &task(TEXT, "1"),
    ));
    case.push(result(BOARD_AT + 13, "relay-2", "sent"));
    let unknown = case.only();
    assert_eq!(unknown.word, "unknown");
    assert!(unknown.detail.contains("no bare choice"), "{unknown:?}");
}

#[test]
fn an_attempt_without_a_result_or_with_an_uncertain_one_stops_every_resend() {
    for outcome in [None, Some("uncertain")] {
        let mut case = Case::new();
        case.relayed("ask-1", "relay-1", 1, TEXT, "sent");
        case.events.pop();
        if let Some(outcome) = outcome {
            case.push(result(BOARD_AT + 2, "relay-1", outcome));
        }
        case.relayed("ask-2", "relay-2", 1, TEXT, "sent");
        let stop = case.only();
        assert_eq!(stop.word, "stop", "{outcome:?}");
        assert!(stop.detail.contains("relay-1"), "{stop:?}");
        assert!(!stop.detail.contains("relay-2"), "{stop:?}");
        assert!(stop.detail.contains("do not send again"), "{stop:?}");
    }
}

#[test]
fn only_undelivered_relays_stop_for_the_orchestrators_ruling() {
    let mut case = Case::new();
    case.relayed("ask-1", "relay-1", 1, TEXT, "not-delivered");
    let stop = case.only();
    assert_eq!(stop.word, "stop");
    assert!(stop.detail.contains("not delivered"), "{stop:?}");
    assert!(stop.detail.contains("adjudication"), "{stop:?}");
}

#[test]
fn two_sent_relays_with_different_answers_conflict() {
    let mut case = Case::new();
    case.relayed("ask-1", "relay-1", 1, TEXT, "sent");
    case.relayed("ask-2", "relay-2", 2, TEXT, "sent");
    let stop = case.only();
    assert_eq!(stop.word, "stop");
    assert!(stop.detail.starts_with("conflicting answers"), "{stop:?}");
    assert!(stop.detail.contains("relay-1, relay-2"), "{stop:?}");
}

#[test]
fn a_relay_written_twice_to_the_journal_is_one_relay() {
    let mut case = Case::new();
    case.relayed("ask-1", "relay-1", 1, TEXT, "sent");
    case.events.pop();
    case.push(attempt(
        BOARD_AT + 1,
        "relay-1",
        Some("ask-1"),
        &task(TEXT, "1"),
    ));
    let stop = case.only();
    assert_eq!(stop.word, "stop");
    assert!(
        stop.detail.starts_with("relay relay-1 uncertain,"),
        "{stop:?}"
    );
}

#[test]
fn a_held_item_names_the_newest_choice_and_counts_the_earlier_ones_that_differ() {
    let mut case = Case::new();
    for (pos, ask, choice) in [(1, "ask-1", 1), (2, "ask-2", 2), (3, "ask-3", 2)] {
        case.picks.push(pick(pos, ask, choice));
    }
    let held = case.only();
    assert_eq!(held.word, "held", "{held:?}");
    assert!(held.detail.contains("chose 2"), "{held:?}");
    assert!(held.detail.contains("ask-3"), "{held:?}");
    assert!(
        held.detail.ends_with("; 1 earlier choice(s) differ"),
        "{held:?}"
    );

    let mut same = Case::new();
    same.picks.push(pick(1, "ask-1", 2));
    same.picks.push(pick(2, "ask-2", 2));
    let held = same.only();
    assert_eq!(held.word, "held", "{held:?}");
    assert!(!held.detail.contains("earlier"), "{held:?}");
}

#[test]
fn a_later_change_of_another_item_leaves_this_choice_current() {
    let mut case = Case::new();
    let pos = case.push(ask_event("ask-1"));
    case.picks.push(pick(pos, "ask-1", 2));
    case.push(audit(BOARD_AT + 5, "+D2 (2 items)"));
    case.board = Desk {
        updated: at(BOARD_AT + 5),
        items: parse_input(
            format!("DECIDE\nD1 | {TEXT}\nD2 | Which day? 1) Mon 2) Tue #day\n").as_bytes(),
        )
        .expect("a board"),
    };
    let held = case.only();
    assert_eq!(held.word, "held", "{held:?}");
    assert!(held.detail.contains("ask-1"), "{held:?}");
}

#[test]
fn a_record_that_is_no_relay_attempt_is_no_relay_whatever_its_words() {
    let mut case = Case::new();
    let pos = case.push(ask_event("ask-1"));
    case.picks.push(pick(pos, "ask-1", 2));
    case.push(line(&[
        ("ts", &at(BOARD_AT + 1).to_string()),
        ("actor", "boss"),
        ("action", "note"),
        ("ref", "relay-1"),
        ("summary", &task(TEXT, "2")),
    ]));
    let held = case.only();
    assert_eq!(held.word, "held", "{held:?}");
}

#[test]
fn a_relay_proves_nothing_unless_every_binding_holds() {
    let wrong_quote = {
        let mut case = Case::new();
        case.relayed("ask-1", "relay-1", 1, "Another question? 1) a 2) b", "sent");
        case
    };
    let edited_after = {
        let mut case = Case::new();
        case.relayed("ask-1", "relay-1", 1, TEXT, "sent");
        case.events.push(audit(BOARD_AT + 5, "~D1 (1 item)"));
        case.board.updated = at(BOARD_AT + 5);
        case
    };
    let unbound = {
        let mut case = Case::new();
        case.picks.push(pick(1, "ask-1", 1));
        case.push(attempt(BOARD_AT + 1, "relay-1", None, &task(TEXT, "1")));
        case.push(result(BOARD_AT + 2, "relay-1", "sent"));
        case
    };
    let tagged = {
        let mut case = Case::new();
        case.push(attempt(
            BOARD_AT + 1,
            "relay-1",
            Some("ask-9"),
            &task(TEXT, "1"),
        ));
        case.push(result(BOARD_AT + 2, "relay-1", "sent"));
        case
    };
    for (case, why) in [
        (wrong_quote, "does not quote the item"),
        (edited_after, "changed after relay"),
        (unbound, "cites no owner ask"),
        (tagged, "no bare choice"),
    ] {
        let unknown = case.only();
        assert_eq!(unknown.word, "unknown", "{why}: {unknown:?}");
        assert!(unknown.detail.contains(why), "{why}: {unknown:?}");
    }
}

#[test]
fn a_record_no_audit_event_explains_ties_no_item_to_its_history() {
    let mut late = Case::new();
    late.picks.push(pick(1, "ask-1", 1));
    late.board.updated = at(BOARD_AT + 2);
    let early = {
        let mut case = Case::new();
        case.picks.push(pick(1, "ask-1", 1));
        case.board.updated = at(BOARD_AT - 1);
        case
    };
    let none = {
        let mut case = Case::new();
        case.events.clear();
        case.picks.push(pick(1, "ask-1", 1));
        case
    };
    let adrift = {
        let mut case = Case::new();
        case.events[0] = audit(BOARD_AT, "+R1 (1 item)");
        case.picks.push(pick(1, "ask-1", 1));
        case
    };
    let removed = {
        let mut case = Case::new();
        case.events.push(audit(BOARD_AT + 1, "-D1 (0 items)"));
        case.board.updated = at(BOARD_AT + 1);
        case.picks.push(pick(1, "ask-1", 1));
        case
    };
    for (case, why) in [
        (late, "without an audit event"),
        (early, "without an audit event"),
        (none, "no board audit event"),
        (adrift, "no board audit event opens it"),
        (removed, "removed it"),
    ] {
        let unknown = case.only();
        assert_eq!(unknown.word, "unknown", "{why}: {unknown:?}");
        assert!(unknown.detail.contains(why), "{why}: {unknown:?}");
    }
}

#[test]
fn a_backlog_change_is_no_board_change() {
    let mut case = Case::new();
    case.events
        .push(audit(BOARD_AT + 400, "backlog +B1 (1 item)"));
    case.picks.push(pick(1, "ask-1", 2));
    assert_eq!(case.only().word, "held");
}

#[test]
fn a_journal_that_is_not_whole_or_has_no_own_id_says_unknown() {
    let mut lost = Case::new();
    lost.lost = Some("a torn record");
    lost.picks.push(pick(1, "ask-1", 1));
    let unknown = lost.only();
    assert_eq!(unknown.word, "unknown");
    assert!(unknown.detail.contains("not whole"), "{unknown:?}");
    assert!(unknown.detail.contains("a torn record"), "{unknown:?}");

    let mut nameless = Case::new();
    nameless.uuid = "";
    nameless.picks.push(pick(1, "ask-1", 1));
    let unknown = nameless.only();
    assert_eq!(unknown.word, "unknown");
    assert!(unknown.detail.contains("own id"), "{unknown:?}");
}

#[test]
fn only_decide_items_and_touched_items_have_a_line() {
    let mut case = Case::new();
    case.board.items = parse_input(
        format!("DECIDE\nD1 | {TEXT}\nD2 | Run it? 1) Run 2) Wait\nRUNNING\nR1 | Work\n")
            .as_bytes(),
    )
    .expect("a board");
    case.events[0] = audit(BOARD_AT, "+D1 +D2 +R1 (3 items)");
    case.picks.push(pick(1, "ask-1", 1));
    let rows = case.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].item, "D1");
}

#[test]
fn a_choice_made_before_the_item_changed_is_evidence_and_no_answer() {
    // `Q? 1) Yes 2) No` was answered 1, then the item was reworded: the
    // owner never chose an option of the new words.
    let mut held = Case::new();
    let ask = held.push(ask_event("ask-1"));
    held.picks.push(pick(ask, "ask-1", 1));
    held.push(audit(BOARD_AT + 5, "~D1 (1 item)"));
    held.board.updated = at(BOARD_AT + 5);
    let unknown = held.only();
    assert_eq!(unknown.word, "unknown", "{unknown:?}");
    assert!(unknown.detail.contains("other words"), "{unknown:?}");
    assert!(unknown.detail.contains("ask-1"), "{unknown:?}");

    // A relay that quotes the new words but cites the old ask proves nothing.
    let mut relayed = Case::new();
    let at_ask = relayed.push(ask_event("ask-1"));
    relayed.picks.push(pick(at_ask, "ask-1", 1));
    relayed.push(audit(BOARD_AT + 5, "~D1 (1 item)"));
    relayed.board.updated = at(BOARD_AT + 5);
    relayed.push(attempt(
        BOARD_AT + 6,
        "relay-1",
        Some("ask-1"),
        &task(TEXT, "1"),
    ));
    relayed.push(result(BOARD_AT + 7, "relay-1", "sent"));
    let unknown = relayed.only();
    assert_eq!(unknown.word, "unknown", "{unknown:?}");
    assert!(unknown.detail.contains("other words"), "{unknown:?}");

    // The owner's choice after the change is held again.
    held.picks.push(pick(held.events.len(), "ask-2", 2));
    held.push(ask_event("ask-2"));
    let again = held.only();
    assert_eq!(again.word, "held", "{again:?}");
    assert!(again.detail.contains("ask-2"), "{again:?}");
    assert!(!again.detail.contains("ask-1"), "{again:?}");
}

#[test]
fn a_choice_that_does_not_precede_its_relay_proves_nothing() {
    let mut case = Case::new();
    case.push(attempt(
        BOARD_AT + 1,
        "relay-1",
        Some("ask-1"),
        &task(TEXT, "1"),
    ));
    case.push(result(BOARD_AT + 2, "relay-1", "sent"));
    case.picks.push(pick(case.events.len(), "ask-1", 1));
    let unknown = case.only();
    assert_eq!(unknown.word, "unknown", "{unknown:?}");
    assert!(unknown.detail.contains("does not precede"), "{unknown:?}");
}

#[test]
fn only_a_bare_decision_and_one_number_is_a_choice() {
    let id = |number| Id {
        section: Section::Decide,
        number,
    };
    assert_eq!(choice_of("D12 1"), Some((id(12), 1)));
    assert_eq!(choice_of("D1 12"), Some((id(1), 12)));
    for text in [
        "d12 1",
        "D12  1",
        "D12 01",
        "D12 1 ",
        "D12 1\n",
        "D12 1!",
        "D12 100",
        "D0 1",
        "D012 1",
        "R12 1",
        " D12 1",
        "D12",
        "D12 ",
        "#audit: D2 1",
        "D12 one",
    ] {
        assert_eq!(choice_of(text), None, "{text:?}");
    }
}

#[test]
fn the_opening_is_the_newest_audit_that_adds_the_id() {
    let events = [
        audit(100, "+D1"),
        audit(110, "~D1"),
        audit(120, "-D1"),
        audit(130, "+D1 +D2"),
        audit(140, "backlog +D1"),
    ];
    let all = super::audits(&events);
    assert_eq!(all.len(), 4, "a backlog change is no board audit");
    let opened = super::opening(&all, d1()).expect("an opening");
    assert_eq!((opened.at, opened.ts), (3, at(130)));

    // Before the re-add, the first addition opens it; the removal does not move it.
    let earlier = super::audits(&events[..3]);
    let first = super::opening(&earlier, d1()).expect("the first opening");
    assert_eq!((first.at, first.ts), (0, at(100)));
    assert_eq!(earlier[2].removed, vec![d1()]);

    // A change alone opens nothing.
    assert_eq!(
        super::opening(&super::audits(&[audit(100, "~D1")]), d1()),
        None
    );

    // The record is explained by its newest audit, by time, as the fold reads it.
    assert_eq!(super::unexplained(&board(TEXT, 131), &all), None);
    assert!(super::unexplained(&board(TEXT, 200), &all).is_some());
}
