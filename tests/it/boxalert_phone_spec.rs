//! FROZEN ACCEPTANCE (boxalert, part A, Telegram): a message of the owner that is held because the
//! input box of its seat holds unsent text says so at once.
//!
//! The ruling: the answer says "queued" while the bridge still owes the message, and that it was
//! not delivered once the bridge gave up, whichever is true. It names the seat, "its input box
//! holds unsent text" and what helps.
//!
//! The real poll and the real submitter run against the loopback transport. Only the delivery into
//! the pane is injected, with the refusal a real one ends with. That refusal carries no word of the
//! draft, so no test here can leak it. `boxalert_spec` and `boxalert_chat_spec` watch for that.
//!
//! RED on `d96423d98`: `a_held_message_says_so_at_once_and_once` (the phone hears nothing) and
//! `a_message_that_is_given_up_says_why` (it hears "composer occupied"). GREEN there, as a guard on
//! the change: `a_message_held_for_another_reason_does_not_blame_the_box`.

use super::super::{Cycle, OFFSET_FILE};
use super::{
    CHAT, Fake, Inbox, Knobs, NOW, Origin, Phone, Reply, RunningSession, SharedChat, Submit,
    Submitted, Target, Value, load_offset, policy, temp,
};
use crate::deliver::{DeferHeld, Failure};
use crate::tracked::{self, IdentityTriple, Resolved};
use std::path::PathBuf;

const UUID: &str = "01950000-0000-7000-8000-000000000135";
/// The session that `tracked::fixture_address` answers for.
const SESSION: &str = "s";
const SEAT: &str = "lead";
const WORDS: &str = "phone message";

/// The frozen words.
const REASON: &str = "its input box holds unsent text";
const HELP: &str = "send or clear";

const OCCUPIED: &str =
    "ae: ask to lead ABANDONED — composer occupied; nothing was pasted. Re-send.\n";
const UNREADABLE: &str =
    "ae: ask to lead ABANDONED — composer unreadable; nothing was pasted. Re-send.\n";

struct World {
    state: PathBuf,
    sessions: Vec<RunningSession>,
    submit: SharedChat,
}

impl World {
    fn new(tag: &str) -> Self {
        let state = temp(tag);
        let root = state.join("state");
        let dir = root.join("sessions").join(SESSION);
        std::fs::create_dir_all(dir.join("messages")).unwrap();
        let socket = root.join("no-socket");
        std::fs::write(
            dir.join("meta"),
            format!(
                "session={SESSION}\nsession_id={UUID}\nseat.main={SEAT}\n\
                 tmux_server_kind=socket\ntmux_server={}\n",
                socket.display()
            ),
        )
        .unwrap();
        let sessions = vec![RunningSession {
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
            sessions,
            submit,
        }
    }

    /// An inbox that gives a message up after `attempts`.
    fn inbox(&self, attempts: u32) -> Inbox {
        let knobs = Knobs {
            retry_max: attempts,
            ..Knobs::default()
        };
        Inbox::new(&self.state, knobs)
    }

    /// Message `id` arrives, and its delivery is refused with `held` and prints `said`.
    fn refuses(
        &self,
        (inbox, phone): (&mut Inbox, &Phone),
        (id, now): (i64, i64),
        (held, said): (DeferHeld, &str),
    ) -> Cycle {
        tracked::clear_test_hooks();
        let seen = IdentityTriple {
            server: "/tmp/ae".to_owned(),
            pane: "%9".to_owned(),
            session_uuid: UUID.to_owned(),
        };
        tracked::queue_observe(Ok(seen.clone()));
        tracked::queue_observe(Ok(seen));
        tracked::fixture_address("main", SEAT);
        let resolved = Resolved {
            pane: "%9".to_owned(),
            agent: SEAT.to_owned(),
            slot: "main".to_owned(),
            session: SESSION.to_owned(),
        };
        tracked::set_test_resolve(resolved, crate::inventory::ServerId::Ambient);
        tracked::set_test_delivery(Err(Failure::Abandoned { held }));
        tracked::set_test_delivery_said(said);
        let cycle = self.poll(inbox, phone, (id, now), &self.submit);
        tracked::clear_test_hooks();
        cycle
    }

    fn poll(
        &self,
        inbox: &mut Inbox,
        phone: &Phone,
        (id, now): (i64, i64),
        send: &dyn Submit,
    ) -> Cycle {
        let text = Value::str(&format!("@{SESSION}:{SEAT} {WORDS}")).render();
        let updates = format!(
            r#"{{"ok":true,"result":[{{"update_id":{id},"message":{{"text":{text},"date":{NOW},"from":{{"id":42}},"chat":{{"id":{CHAT},"type":"private"}}}}}}]}}"#
        );
        let fake = Fake::one(Reply::json(200, &updates));
        inbox.poll(&fake.api(), &policy(), &self.sessions, send, phone, now)
    }

    fn offset(&self) -> i64 {
        load_offset(&self.state.join(OFFSET_FILE)).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.state);
    }
}

/// The box is free again, and the message goes in.
struct Free;

impl Submit for Free {
    fn submit(&self, target: &Target, text: &str, origin: &Origin) -> Submitted {
        assert_eq!(target.seat.as_deref(), Some(SEAT));
        assert!(text.contains(WORDS), "the queued message: {text}");
        Submitted::Sent {
            id: origin.request_id(),
            seat: SEAT.to_owned(),
            note: None,
        }
    }
}

fn heard(phone: &Phone) -> Vec<String> {
    phone.0.lock().unwrap().clone()
}

fn names_the_seat(text: &str) -> bool {
    text.split(|at: char| !at.is_alphanumeric())
        .any(|word| word == SEAT)
}

/// Kills: silence until the give-up or the alarm, a note for each retry, a note that calls an owed
/// message refused, and one that says "queued" about a message that never goes out.
#[test]
fn a_held_message_says_so_at_once_and_once() {
    // A person who looks at the pane changes nothing about the text in the box.
    let holds = [DeferHeld::ComposerOccupied, DeferHeld::OccupiedAndViewed];
    for (tag, held) in ["box-phone", "box-phone-viewed"].into_iter().zip(holds) {
        let world = World::new(tag);
        let mut inbox = world.inbox(20);
        let phone = Phone::default();
        let _ = world.refuses((&mut inbox, &phone), (5, NOW), (held, OCCUPIED));
        assert!(world.offset() < 5, "SETUP: the message is still owed");
        let said = heard(&phone);
        assert_eq!(said.len(), 1, "one note at once: {said:?}");
        for words in ["queued", REASON, HELP] {
            assert!(said[0].contains(words), "{words:?} in {said:?}");
        }
        assert!(names_the_seat(&said[0]), "{said:?}");
        for wrong in ["refused", "not delivered", "ABANDONED"] {
            assert!(!said[0].contains(wrong), "it is queued: {said:?}");
        }

        let again = (DeferHeld::ComposerOccupied, OCCUPIED);
        let _ = world.refuses((&mut inbox, &phone), (5, NOW + 5), again);
        assert_eq!(heard(&phone), said, "a retry says nothing new");

        let sent = world.poll(&mut inbox, &phone, (5, NOW + 10), &Free);
        assert_eq!((sent.routed, world.offset()), (1, 5), "{sent:?}");
    }
}

/// Kills: a give-up that hides the reason, and one that still calls the message queued.
#[test]
fn a_message_that_is_given_up_says_why() {
    let world = World::new("box-phone-lost");
    let mut inbox = world.inbox(1);
    let phone = Phone::default();
    let held = (DeferHeld::ComposerOccupied, OCCUPIED);
    let cycle = world.refuses((&mut inbox, &phone), (5, NOW), held);
    assert_eq!(cycle.undelivered, 1, "SETUP: given up: {cycle:?}");
    let said = heard(&phone);
    let why: Vec<_> = said.iter().filter(|text| text.contains(REASON)).collect();
    assert_eq!(why.len(), 1, "the reason once: {said:?}");
    assert!(why[0].contains(HELP), "what helps: {said:?}");
    assert!(names_the_seat(why[0]), "{said:?}");
    let lost = ["not delivered", "Could not deliver"];
    assert!(lost.iter().any(|at| why[0].contains(at)), "{said:?}");
    assert!(
        said.iter().all(|text| !text.contains("queued")),
        "nothing waits any more: {said:?}"
    );
    assert!(said.iter().any(|text| text.contains(WORDS)), "{said:?}");
}

/// Kills: a note that blames unsent text for every refusal.
#[test]
fn a_message_held_for_another_reason_does_not_blame_the_box() {
    let world = World::new("box-phone-other");
    let mut inbox = world.inbox(2);
    let phone = Phone::default();
    let mut undelivered = 0;
    for at in [NOW, NOW + 5] {
        let held = (DeferHeld::ComposerUnreadable, UNREADABLE);
        let cycle = world.refuses((&mut inbox, &phone), (5, at), held);
        undelivered += cycle.undelivered;
    }
    assert_eq!(undelivered, 1, "SETUP: held, then given up");
    let said = heard(&phone);
    assert!(
        said.iter().all(|text| !text.contains("unsent text")),
        "{said:?}"
    );
}
