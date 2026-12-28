//! Phone alarm acceptance through the real inbound poll and shared-chat submitter.
//! Telegram uses the loopback transport. Poll times are synthetic epoch seconds.

#![allow(
    clippy::disallowed_methods,
    reason = "acceptance creates and removes its own scratch state"
)]

use super::tests::{policy, temp};
use super::{Accepted, Chat, Inbox, Knobs, Origin, Submit, Submitted, load_offset};
use crate::json::Value;
use crate::telegram::bridge::SharedChat;
use crate::telegram::routing::{RunningSession, Target};
use crate::telegram::tests::{CHAT, Fake, Reply};
use std::path::PathBuf;
use std::sync::Mutex;

#[path = "boxalert_phone_spec.rs"]
mod boxalert_phone_spec;

const NOW: i64 = 1_800_000_000;
const UUID: &str = "01950000-0000-7000-8000-000000000075";
const SESSION: &str = "phone-alarm-target";
const SEAT: &str = "sentinel";
const ASK: &str = "@phone-alarm-target:sentinel phone message";
const REASON: &str = "the lead pair changed since the message was routed";
const COMMAND: &str = "/orchestrator restart";

struct Fixture {
    state: PathBuf,
    world: Vec<RunningSession>,
    submit: SharedChat,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let state = temp(tag);
        let root = state.join("state");
        let dir = root.join("sessions").join(SESSION);
        std::fs::create_dir_all(&dir).unwrap();
        // Routing took a valid snapshot. The lead pair changes before chat admission
        // reads it again, so the real submitter supplies the refusal.
        std::fs::write(
            dir.join("meta"),
            format!("session={SESSION}\nsession_id={UUID}\nseat.main=replacement\n"),
        )
        .unwrap();
        let world = vec![RunningSession {
            name: SESSION.to_owned(),
            dir,
            session_id: UUID.to_owned(),
            meta_agent: false,
            main: Some(format!("idle:{SEAT}")),
            agents: vec![format!("idle:{SEAT}")],
            pair: vec![SEAT.to_owned()],
            last_active: None,
        }];
        let submit = SharedChat {
            root,
            echoes: crate::telegram::Echoes::default(),
        };
        Self {
            state,
            world,
            submit,
        }
    }

    fn inbox(&self, retry_max: u32) -> Inbox {
        Inbox::new(
            &self.state,
            Knobs {
                retry_max,
                ..Knobs::default()
            },
        )
    }

    fn poll(
        &self,
        inbox: &mut Inbox,
        chat: &Phone,
        id: i64,
        now: i64,
        send: &dyn Submit,
    ) -> super::Cycle {
        let ask = Value::str(ASK).render();
        let updates = format!(
            r#"{{"ok":true,"result":[{{"update_id":{id},"message":{{"text":{ask},"date":{NOW},"from":{{"id":42}},"chat":{{"id":{CHAT},"type":"private"}}}}}}]}}"#
        );
        let fake = Fake::one(Reply::json(200, &updates));
        inbox.poll(&fake.api(), &policy(), &self.world, send, chat, now)
    }

    fn offset(&self) -> i64 {
        load_offset(&self.state.join(super::OFFSET_FILE)).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.state);
    }
}

#[derive(Default)]
struct Phone(Mutex<Vec<String>>);

impl Chat for Phone {
    fn say(&self, text: &str) {
        self.0.lock().unwrap().push(text.to_owned());
    }

    fn say_confirmed(&self, text: &str) -> Accepted {
        self.say(text);
        Accepted::Yes
    }
}

impl Phone {
    fn alarms(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|text| text.to_ascii_lowercase().contains("since 08:"))
            .cloned()
            .collect()
    }
}

struct Recovered;

impl Submit for Recovered {
    fn submit(&self, target: &Target, _text: &str, origin: &Origin) -> Submitted {
        assert_eq!(target.dir.file_name().unwrap(), SESSION);
        assert_eq!(target.seat.as_deref(), Some(SEAT));
        Submitted::Sent {
            id: origin.request_id(),
            seat: SEAT.to_owned(),
            note: None,
        }
    }
}

#[test]
fn elapsed_blocking_alarms_once_and_confirmed_delivery_rearms_it() {
    let rig = Fixture::new("phone-alarm");
    let mut inbox = rig.inbox(20);
    let chat = Phone::default();

    for elapsed in [0, 170] {
        let _ = rig.poll(&mut inbox, &chat, 5, NOW + elapsed, &rig.submit);
    }
    assert!(chat.alarms().is_empty(), "the elapsed bound has not passed");
    for elapsed in [300, 301] {
        let _ = rig.poll(&mut inbox, &chat, 5, NOW + elapsed, &rig.submit);
    }
    let alarms = chat.alarms();
    assert_eq!(alarms.len(), 1, "{:?}", chat.0);
    for expected in [SESSION, REASON, COMMAND, "08:00"] {
        assert!(alarms[0].contains(expected), "{expected}: {alarms:?}");
    }
    assert!(rig.offset() < 5, "alarm must leave the refused ask owed");

    let recovered = rig.poll(&mut inbox, &chat, 5, NOW + 302, &Recovered);
    assert_eq!(recovered.routed, 1, "{recovered:?}");
    assert_eq!(rig.offset(), 5);
    let _ = rig.poll(&mut inbox, &chat, 6, NOW + 303, &rig.submit);
    assert_eq!(chat.alarms().len(), 1, "new onset has its own timer");
    let _ = rig.poll(&mut inbox, &chat, 6, NOW + 603, &rig.submit);
    assert_eq!(chat.alarms().len(), 2, "{:?}", chat.0);
}

#[test]
fn give_up_reports_the_actual_shared_chat_refusal_and_returns_the_ask() {
    let rig = Fixture::new("phone-giveup");
    let mut inbox = rig.inbox(1);
    let chat = Phone::default();
    let cycle = rig.poll(&mut inbox, &chat, 8, NOW, &rig.submit);
    assert_eq!(cycle.undelivered, 1, "{cycle:?}");
    let said = chat.0.lock().unwrap();
    assert!(
        said.iter().any(|text| {
            text.contains(SESSION) && text.contains(REASON) && text.contains("phone message")
        }),
        "{said:?}"
    );
    assert_eq!(rig.offset(), 8);
}

#[test]
fn one_blocked_episode_spans_give_up_and_bridge_restart() {
    let rig = Fixture::new("phone-alarm-restart");
    let chat = Phone::default();
    let gave_up = rig.poll(&mut rig.inbox(1), &chat, 5, NOW, &rig.submit);
    assert_eq!(gave_up.undelivered, 1, "{gave_up:?}");
    assert_eq!(rig.offset(), 5);
    assert!(chat.alarms().is_empty());

    // Telegram acknowledged the give-up. The blocking condition still stands,
    // and a daemon restart must preserve both its onset and its alarm latch.
    let empty = Fake::one(Reply::json(200, r#"{"ok":true,"result":[]}"#));
    for elapsed in [300, 301] {
        let cycle = rig.inbox(1).poll(
            &empty.api(),
            &policy(),
            &rig.world,
            &rig.submit,
            &chat,
            NOW + elapsed,
        );
        assert!(cycle.failure.is_none(), "{cycle:?}");
    }
    let alarms = chat.alarms();
    assert_eq!(alarms.len(), 1, "{:?}", chat.0);
    for expected in [SESSION, REASON, COMMAND, "08:00"] {
        assert!(alarms[0].contains(expected), "{expected}: {alarms:?}");
    }
}
