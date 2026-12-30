//! One tap on an option of a decision answers it, and the log tells afterwards why a tap did not.
//!
//! Oracle: the contract of lead of 30 December 2026 in `.local/journey/onetap.md`, never the code.
//! On that day the owner tapped seven options once each and believed that all were answered.
//! Nothing was sent, and the log said only `refused`. The orchestrator, its board, its journal and
//! the asks are the ones of `decidebuttons_spec`, which also pins what a tap shares with the send
//! command of an older message: the checks of the board, the guard and an update that comes again.

use std::collections::BTreeSet;
use std::sync::mpsc;

use super::super::super::{Outgoing, say};
use super::{
    Busy, CHAT, Cycle, CycleFailure, Delivered, DeliveryVerification, Fake, Heard, Inbox, Knobs,
    LINE, OFFSET_FILE, ORCH, OWNER, Phone, Policy, Reply, SWAPPED, Seat, SharedChat,
    assert_answered, assert_sent, claims_sent, code_of, commands, desk, fs, provenance, reply,
    tracked, update,
};
use crate::deliver::{Failure, HELD_PASTE, Unverifiable};
use crate::telegram::Echoes;
use crate::telegram::tests::FAKE_TOKEN;

const HELD: &str = "held";
const UNCONFIRMED: &str = "not confirmed";

impl Phone {
    /// `update` is the newest message, and the pane takes its paste with an outcome that proves no
    /// submit. An update that is already asked pastes nothing.
    fn doubted(&self, update: &str, outcome: &str) -> Heard {
        let stored = self.arm(&super::ask_id(self.update));
        let body_file = stored.to_string_lossy().into_owned();
        tracked::set_test_delivery(if outcome == HELD {
            Err(Failure::Held { body_file })
        } else {
            Ok(Delivered {
                body_file,
                framed: String::new(),
                verification: DeliveryVerification::Unverifiable(Unverifiable::Unconfirmed),
            })
        });
        let chat = SharedChat {
            root: self.root.clone(),
            echoes: Echoes::default(),
        };
        let cycle = self.poll(update, &chat);
        let body = tracked::take_test_body();
        tracked::clear_test_hooks();
        assert!(cycle.failure.is_none(), "{outcome}: {cycle:?}");
        let asked = body.map(|body| {
            let marker = provenance::peer(tracked::CONSOLE_DISPLAY);
            let framed = provenance::first_line(&marker, &body);
            fs::write(stored, framed).expect("the stored body");
            super::words_of(&body)
        });
        Heard {
            asked,
            said: self.said.take(),
        }
    }

    /// The one line of the bridge log about the owner's message `text`, whose main seat is busy.
    /// The bridge gives up after the first refusal of the seat.
    fn logged(&mut self, text: &str, extra: &str) -> String {
        self.update += 1;
        let ask = update(self.update, OWNER, "private", text, extra);
        let found = format!(r#"{{"ok":true,"result":[{ask}]}}"#);
        let inbound = Fake::one(Reply::json(200, &found));
        let policy = Policy::new(CHAT, vec![OWNER.to_string()]);
        let knobs = Knobs {
            retry_max: 1,
            ..Knobs::default()
        };
        let mut inbox = Inbox::new(self.state(), knobs);
        let (words, pump) = mpsc::channel();
        let phone: &Self = self;
        let api = &phone.api;
        let log = std::thread::scope(|scope| {
            let log = scope.spawn(move || {
                let mut err = Vec::new();
                while let Ok(word) = pump.recv() {
                    say(api, word, &mut err).expect("the bridge acts on a word");
                }
                err
            });
            let chat = Outgoing(words);
            let busy = Busy::default();
            let cycle = inbox.poll(&inbound.api(), &policy, phone, &busy, &chat, phone.clock);
            assert!(cycle.failure.is_none(), "{text}: {cycle:?}");
            drop(chat);
            log.join().expect("the log")
        });
        let log = String::from_utf8(log).expect("a log in UTF-8");
        // A failure names the kind of the leak and never prints it.
        for (kind, secret) in [
            ("the chat id", &CHAT[1..]),
            ("the token", FAKE_TOKEN),
            ("words of the owner or the name of the bot", "secret"),
        ] {
            assert!(!log.contains(secret), "the log has {kind}");
        }
        let number = self.update.to_string();
        let lines: Vec<&str> = log
            .lines()
            .filter(|line| tokens(line).contains(&number))
            .collect();
        assert_eq!(lines.len(), 1, "one line for {text}: {log}");
        lines[0].replace(&number, "N")
    }
}

/// The words and numbers of `line` in lower case.
fn tokens(line: &str) -> Vec<String> {
    line.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_ascii_lowercase)
        .collect()
}

/// The morning of the owner: one tap for each of seven decisions, and each is answered. Wrong
/// implementations caught: a first step that only offers a second one, an option other than the
/// tapped one in the ask or in the reply, and an answer that stops the next decision.
#[test]
fn onetap_one_tap_for_each_of_seven_decisions_answers_all_of_them() {
    let mut phone = Phone::new("seven");
    let lines: Vec<String> = (1..=7)
        .map(|n| format!("D{n} | Is it {n}? 1) east{n} 2) west{n} 3) north{n}"))
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    phone.board(&lines);
    let cards = phone.passes();
    assert_eq!(cards.len(), 7, "one message for each decision: {cards:?}");
    for n in 1..=7 {
        let name = format!("Decision D{n}\n");
        let card = cards.iter().find(|card| card.contains(&name));
        let code = code_of(card.expect("the message of the decision"));
        let k = n % 3 + 1;
        let labels = ["east", "west", "north"].map(|label| format!("{label}{n}"));
        let heard = phone.sends(&format!("/d{n}_{k}_{code}"));
        assert_sent(&heard, &format!("D{n} {k}"), &labels[k - 1]);
        for other in labels.iter().filter(|label| **label != labels[k - 1]) {
            assert!(!heard.said[0].contains(other), "{heard:?}");
        }
    }
}

/// Contract 5, and the way to change a choice that both replies name. Wrong implementations
/// caught: a second tap that sends, a reply that names the tapped option in place of the sent
/// one, and a typed answer that no longer changes the choice.
#[test]
fn onetap_a_second_tap_tells_the_choice_and_a_typed_number_changes_it() {
    let mut phone = Phone::new("second");
    phone.board(&[LINE]);
    let [tap, ..] = commands(&code_of(&phone.card()));
    let other = tap.replace("_2_", "_1_");
    assert_sent(&phone.sends(&tap), "D33 2", "hold until Monday");
    for command in [&tap, &other] {
        let heard = phone.sends(command);
        assert_answered(&heard, "2) hold until Monday");
        assert!(!heard.said[0].contains("1) deploy"), "{heard:?}");
    }
    assert_eq!(phone.sends("D33 1"), phone.went("D33 1"));
    for command in [&tap, &other] {
        assert_answered(&phone.sends(command), "1) deploy");
    }
}

/// Contract 2: without the proof of a submit no reply says that the choice was sent, also when the
/// update comes again or the owner taps again. Wrong implementations caught: one reply for every
/// outcome, a hold without its advice, a second paste, and a replay that takes the record of an
/// ask for a proof.
#[test]
fn onetap_a_held_or_unconfirmed_tap_is_never_called_sent() {
    for (outcome, told) in [(HELD, HELD_PASTE), (UNCONFIRMED, UNCONFIRMED)] {
        let mut phone = Phone::new("doubt");
        phone.board(&[LINE]);
        let [tap, ..] = commands(&code_of(&phone.card()));
        phone.update += 1;
        let ask = update(phone.update, OWNER, "private", &tap, "");
        let heard = phone.doubted(&ask, outcome);
        assert_eq!(heard.asked.as_deref(), Some("D33 2"), "{outcome}");
        let said = reply(&heard);
        for part in ["D33", "hold until Monday", told] {
            assert!(said.contains(part), "{outcome}, {part}: {said}");
        }
        assert!(!claims_sent(said), "{outcome}: {said}");

        fs::remove_file(phone.state().join(OFFSET_FILE)).expect("the offset");
        let again = phone.doubted(&ask, outcome);
        assert_eq!(again.asked, None, "{outcome}: nothing is pasted twice");
        let said = reply(&again);
        assert!(!claims_sent(said), "{outcome}, again: {said}");
        if outcome == HELD {
            assert!(said.contains(HELD_PASTE), "again: {said}");
        }

        let second = phone.sends(&tap);
        if second.asked.is_none() {
            let said = reply(&second);
            assert!(!claims_sent(said), "{outcome}, a second tap: {said}");
        }
    }
}

/// Contract 2, one reply for one tap. Wrong implementations caught: a reply before the seat took
/// the paste, and a second reply for each new attempt.
#[test]
fn onetap_a_busy_seat_gets_the_tap_later_and_the_owner_gets_one_reply() {
    let mut phone = Phone::new("later");
    phone.board(&[LINE]);
    let [tap, ..] = commands(&code_of(&phone.card()));
    phone.update += 1;
    let ask = update(phone.update, OWNER, "private", &tap, "");
    let busy = Busy::default();
    for attempt in 1..=2 {
        let cycle: Cycle = phone.poll(&ask, &busy);
        let owed = matches!(cycle.failure, Some(CycleFailure::Undelivered(_)));
        assert!(owed, "{cycle:?}");
        assert_eq!(busy.0.get(), attempt, "the seat was asked and is busy");
    }
    assert_eq!(phone.said.take(), Vec::<String>::new(), "nothing is told");
    let heard = phone.hears(phone.update, &ask);
    assert_sent(&heard, "D33 2", "hold until Monday");
}

/// The guard cannot book the ask, so the reply to the next poll is the only one for this tap. It
/// names the option while the board still has it. When the numbers have another meaning by then,
/// it names no option of the new question.
#[test]
fn onetap_a_replayed_tap_names_its_option_and_never_one_of_a_changed_question() {
    for changed in [false, true] {
        let mut phone = Phone::new("replay");
        phone.board(&[LINE]);
        let [tap, ..] = commands(&code_of(&phone.card()));
        phone.update += 1;
        let ask = update(phone.update, OWNER, "private", &tap, "");
        let guard = phone.state().join("bridgeguard.json");
        fs::create_dir(&guard).expect("a guard that takes no record");
        let stored = phone.arm(&super::ask_id(phone.update));
        let chat = SharedChat {
            root: phone.root.clone(),
            echoes: Echoes::default(),
        };
        let cycle = phone.poll(&ask, &chat);
        assert!(cycle.failure.is_some(), "the ask is not booked: {cycle:?}");
        let body = tracked::take_test_body().expect("the tap asks at once");
        tracked::clear_test_hooks();
        let marker = provenance::peer(tracked::CONSOLE_DISPLAY);
        fs::write(stored, provenance::first_line(&marker, &body)).expect("the stored body");
        assert_eq!(phone.said.take(), Vec::<String>::new(), "no reply yet");

        fs::remove_dir(&guard).expect("the guard takes records again");
        if changed {
            phone.board(&[SWAPPED]);
        }
        let heard = phone.hears(phone.update, &ask);
        assert_eq!(heard.asked, None, "nothing is pasted twice");
        let said = reply(&heard);
        assert!(said.contains("D33"), "{said}");
        let named = said.contains("hold until Monday");
        assert!(named || changed, "the option in words: {said}");
        assert!(!said.contains("deploy"), "an option of nobody: {said}");
        assert!(!claims_sent(said), "{said}");
    }
}

/// Contract 6. Wrong implementations caught: the bare `refused` of today, one class for two
/// reasons, a line without the decision or the option, a tap that the bridge gives up without a
/// trace, and a line with the words of the owner, the name of the bot or the chat.
#[test]
fn onetap_the_log_names_why_a_command_sent_nothing() {
    const FORWARD: &str =
        r#","forward_origin":{"type":"hidden_user","sender_user_name":"secret","date":1}"#;
    let code = "66b5339741";
    for start in ["/d33", "/send_d33"] {
        let mut phone = Phone::new("log");
        phone.update = 7100;
        phone.board(&[LINE]);
        assert_eq!(code_of(&phone.card()), code);
        let tap = format!("{start}_2_{code}@secretbot");
        let mut lines = vec![
            ("forwarded", "2", phone.logged(&tap, FORWARD)),
            ("", "2", phone.logged(&tap, "")),
            ("", "7", phone.logged(&tap.replace("_2_", "_7_"), "")),
        ];
        assert_eq!(phone.sends("D33 1").asked.as_deref(), Some("D33 1"));
        lines.push(("answered", "2", phone.logged(&tap, "")));
        phone.board(&[SWAPPED]);
        lines.push(("changed", "2", phone.logged(&tap, "")));
        phone.board(&[]);
        lines.push(("closed", "2", phone.logged(&tap, "")));
        let record = phone.dir(ORCH.0).join(desk::RECORD_FILE);
        fs::write(record, "broken\n").expect("the damaged board");
        lines.push(("", "2", phone.logged(&tap, "")));
        phone.seat = Seat::Vacant;
        lines.push(("", "2", phone.logged(&tap, "")));

        let mut reasons = BTreeSet::new();
        for (class, option, line) in &lines {
            let words = tokens(line);
            let has = |word: &str| words.iter().any(|known| known == word);
            assert!(has("d33"), "the decision: {line}");
            assert!(has(option), "the option {option}: {line}");
            assert!(class.is_empty() || has(class), "{class}: {line}");
            reasons.insert(line.replace('7', "2"));
        }
        assert_eq!(reasons.len(), lines.len(), "one class each: {lines:?}");
        phone.logged("D33 2 secret words", "");
    }
}

/// Contract 6 for the explain command, which has no option. A forward of it sends nothing.
#[test]
fn onetap_the_log_names_a_forwarded_explain_command() {
    let mut phone = Phone::new("log-explain");
    phone.update = 7200;
    phone.board(&[LINE]);
    let [_, _, explain] = commands(&code_of(&phone.card()));
    let line = phone.logged(&explain, r#","via_bot":{"id":99,"is_bot":true}"#);
    let words = tokens(&line);
    for word in ["d33", "forwarded"] {
        assert!(words.iter().any(|known| known == word), "{word}: {line}");
    }
}
