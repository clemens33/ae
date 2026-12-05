//! Recovery through authenticated Telegram updates. The action recorder is the
//! lifecycle boundary. Inbox parsing, admission, claims and offsets are real.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance owns its private scratch state"
)]

use super::tests::{policy, temp};
use super::{
    Accepted, Chat, Cycle, Inbox, Knobs, Origin, Policy, Recover, Refusal, Restart, Restarted,
    Submit, Submitted, load_offset,
};
use crate::json::Value;
use crate::telegram::routing::{RunningSession, Target};
use crate::telegram::tests::{CHAT, Fake, Reply};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const NOW: i64 = 1_800_000_000;
const COMMAND: &str = "/orchestrator restart";
const ACCEPTED: &str = "The fixture lifecycle completed.";
const UUID: &str = "01950000-0000-7000-8000-000000000075";

#[derive(Debug, Default)]
struct Lifecycle(Mutex<Vec<String>>);

impl Recover for Lifecycle {
    fn restart(&self, order: &Restart) -> Restarted {
        self.0.lock().unwrap().push(order.input_id.clone());
        Restarted {
            done: true,
            text: ACCEPTED.to_owned(),
        }
    }
}

fn input_id(id: i64) -> String {
    Origin {
        update_id: id,
        date: NOW,
        from_id: "42".to_owned(),
    }
    .request_id()
}

struct Phone {
    state: PathBuf,
    lifecycle: Arc<Lifecycle>,
    notes: Mutex<Vec<String>>,
    asks: Mutex<Vec<String>>,
}

impl Phone {
    fn new(tag: &str) -> Self {
        Self {
            state: temp(tag),
            lifecycle: Arc::default(),
            notes: Mutex::default(),
            asks: Mutex::default(),
        }
    }

    fn inbox(&self) -> Inbox {
        Inbox::new(
            &self.state,
            Knobs {
                stale_before: NOW - 1200,
                ..Knobs::default()
            },
        )
        .with_recovery(self.lifecycle.clone())
    }

    fn poll(&self, inbox: &mut Inbox, policy: &Policy, updates: &[String]) -> Cycle {
        let reply = format!(r#"{{"ok":true,"result":[{}]}}"#, updates.join(","));
        let fake = Fake::one(Reply::json(200, &reply));
        let world = vec![RunningSession {
            name: "work".to_owned(),
            dir: self.state.join("sessions/work"),
            session_id: UUID.to_owned(),
            meta_agent: false,
            main: Some("idle:lead".to_owned()),
            agents: vec!["idle:lead".to_owned()],
            pair: vec!["lead".to_owned()],
            last_active: None,
        }];
        inbox.poll(&fake.api(), policy, &world, self, self, NOW)
    }

    fn offset(&self) -> i64 {
        load_offset(&self.state.join(super::OFFSET_FILE)).unwrap()
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.state);
    }
}

impl Chat for Phone {
    fn say(&self, text: &str) {
        self.notes.lock().unwrap().push(text.to_owned());
    }

    fn say_confirmed(&self, text: &str) -> Accepted {
        self.say(text);
        Accepted::Yes
    }
}

impl Submit for Phone {
    fn submit(&self, _: &Target, text: &str, _: &Origin) -> Submitted {
        self.asks.lock().unwrap().push(text.to_owned());
        Submitted::No(Refusal::Transient, "composer occupied".to_owned())
    }
}

fn update(id: i64, text: &str, sender: &str, chat: &str, kind: &str, date: i64) -> String {
    message(id, text, sender, chat, kind, date, "")
}

fn message(
    id: i64,
    text: &str,
    sender: &str,
    chat: &str,
    kind: &str,
    date: i64,
    extra: &str,
) -> String {
    let text = Value::str(text).render();
    format!(
        r#"{{"update_id":{id},"message":{{"message_id":{id},"text":{text},"date":{date},"from":{{"id":{sender}}},"chat":{{"id":{chat},"type":"{kind}"}}{extra}}}}}"#
    )
}

fn allowed(id: i64, text: &str) -> String {
    update(id, text, "42", CHAT, "private", NOW)
}

#[test]
fn only_fresh_original_owner_commands_can_reach_lifecycle() {
    let phone = Phone::new("phone-recovery-auth");
    let mut inbox = phone.inbox();
    let updates = [
        update(1, COMMAND, "99", CHAT, "private", NOW),
        update(2, COMMAND, "42", "99", "private", NOW),
        update(3, COMMAND, "42", CHAT, "group", NOW),
        update(4, COMMAND, "42", CHAT, "private", NOW - 1201),
        update(5, COMMAND, "42", CHAT, "private", NOW - 601),
        message(
            6,
            COMMAND,
            "42",
            CHAT,
            "private",
            NOW,
            r#","forward_origin":{"type":"hidden_user","date":1799999999,"sender_user_name":"Fixture"}"#,
        ),
        message(
            7,
            COMMAND,
            "42",
            CHAT,
            "private",
            NOW,
            r#","via_bot":{"id":99,"is_bot":true,"first_name":"Fixture","username":"fixture_bot"}"#,
        ),
        allowed(8, "/orchestrator restart work"),
        allowed(9, "/orchestrator start"),
        allowed(10, "/orchestrator@bot restart"),
    ];
    let cycle = phone.poll(&mut inbox, &policy(), &updates);
    assert!(cycle.failure.is_none(), "{cycle:?}");
    assert_eq!(phone.offset(), 10);
    assert_eq!(*phone.lifecycle.0.lock().unwrap(), [input_id(10)]);
    assert!(phone.asks.lock().unwrap().is_empty());
    let notes = phone.notes.lock().unwrap();
    assert!(
        notes.iter().any(|text| text.contains(ACCEPTED)),
        "{notes:?}"
    );
    assert!(
        notes.iter().any(|text| text.contains(COMMAND)),
        "malformed command needs usage: {notes:?}"
    );
}

#[test]
fn an_owed_earlier_ask_does_not_hide_recovery_or_advance_the_offset() {
    let phone = Phone::new("phone-recovery-blocked");
    let mut inbox = phone.inbox();
    let batch = [
        allowed(1, "an older message"),
        allowed(2, COMMAND),
        allowed(3, "a later message"),
    ];
    for expected in [1, 2] {
        let cycle = phone.poll(&mut inbox, &policy(), &batch);
        assert!(cycle.failure.is_some(), "{cycle:?}");
        assert_eq!(phone.offset(), 0, "the older update still owes a delivery");
        assert_eq!(*phone.lifecycle.0.lock().unwrap(), [input_id(2)]);
        let asks = phone.asks.lock().unwrap();
        assert_eq!(asks.len(), expected, "{asks:?}");
        assert!(
            asks.iter().all(|text| text == "an older message"),
            "{asks:?}"
        );
    }
}

#[test]
fn recovery_result_replays_across_inbox_restart_and_uncheckpointed_offset() {
    let phone = Phone::new("phone-recovery-replay");
    let batch = [allowed(4, COMMAND)];
    let cycle = phone.poll(&mut phone.inbox(), &policy(), &batch);
    assert!(cycle.failure.is_none(), "{cycle:?}");
    assert_eq!(phone.offset(), 4);
    assert_eq!(*phone.lifecycle.0.lock().unwrap(), [input_id(4)]);

    // Reproduce the receipt window: the durable recovery claim survives but
    // the inbound checkpoint does not. A new inbox has no in-memory state.
    std::fs::remove_file(phone.state.join(super::OFFSET_FILE)).unwrap();
    let cycle = phone.poll(&mut phone.inbox(), &policy(), &batch);
    assert!(cycle.failure.is_none(), "{cycle:?}");
    assert_eq!(phone.offset(), 4);
    assert_eq!(*phone.lifecycle.0.lock().unwrap(), [input_id(4)]);
    assert!(phone.asks.lock().unwrap().is_empty());
}

#[test]
fn uncertain_existing_claim_refuses_a_second_lifecycle_effect() {
    let phone = Phone::new("phone-recovery-uncertain");
    let id = input_id(5);
    let claims = phone.state.join("recovery");
    std::fs::create_dir(&claims).unwrap();
    // A crash after exclusive creation and before writing the claim body.
    std::fs::File::create(claims.join(&id)).unwrap();
    let cycle = phone.poll(&mut phone.inbox(), &policy(), &[allowed(5, COMMAND)]);
    assert!(cycle.failure.is_none(), "{cycle:?}");
    assert!(phone.lifecycle.0.lock().unwrap().is_empty());
    assert!(phone.asks.lock().unwrap().is_empty());
    let notes = phone.notes.lock().unwrap();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let reason = notes[0].to_ascii_lowercase();
    assert!(
        reason.contains("unknown")
            || reason.contains("unreadable")
            || reason.contains("already")
            || reason.contains("incomplete"),
        "{notes:?}"
    );
}
