//! FROZEN ACCEPTANCE (boxalert, part A, Telegram): a message of the owner that is held because the
//! input box of its seat holds unsent text says so at once.
//!
//! The ruling: the answer says "queued" while the bridge still owes the message, and that it was
//! not delivered once the bridge gave up, whichever is true. It names the seat, "its input box
//! holds unsent text" and what helps.
//!
//! The real poll and the real submitter run against the loopback transport. Only the delivery into
//! the pane is injected, with the refusal a real one ends with: its class and the line it prints.
//! The class decides. The line varies here on its own, so no test passes on its words alone.
//!
//! No refusal carries a word of the draft, so no test here can leak it. `boxalert_spec` and
//! `boxalert_chat_spec` watch for that.
//!
//! RED on `d96423d98`: `a_held_message_says_so_at_once_and_once` (the phone hears nothing) and
//! `a_message_that_is_given_up_says_why` (it hears "composer occupied"). GREEN there, as a guard on
//! the change: `a_message_held_for_another_reason_does_not_blame_the_box`.

use super::super::{Cycle, OFFSET_FILE};
use super::{
    CHAT, Fake, Inbox, Knobs, NOW, Origin, Phone, Reply, RunningSession, SharedChat, Submit,
    Submitted, Target, Value, load_offset, policy, temp,
};
use crate::deliver::{DeferHeld, Delivered, DeliveryVerification, Failure};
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

/// Why a delivery was refused: the class, and the line that the delivery prints.
type Cause = (DeferHeld, String);

/// The line of a refused delivery, as the real one words it. `seen` is the evidence in it.
fn line(seen: &str) -> String {
    let then = if seen.starts_with("composer occupied") {
        "Wait until the input box is empty before you re-send."
    } else {
        "Re-send."
    };
    format!(
        "ae: ask to {SEAT} ABANDONED — target stayed busy ({seen}); not clear within 30s \
         (AE_SEND_DEFER_SEC overrides). Nothing pasted. ae queued nothing. {then}\n"
    )
}

/// The refusals that unsent text causes. A person who looks at the pane changes nothing about the
/// text in the box, and neither does a line that is missing.
fn blocked() -> [Cause; 3] {
    let viewed = "composer occupied: 41 content cells on 2 rows and human input or attention on \
                  the pane: client active 2s ago";
    [
        (
            DeferHeld::ComposerOccupied,
            line("composer occupied: 18 content cells on 1 row"),
        ),
        (DeferHeld::OccupiedAndViewed, line(viewed)),
        (DeferHeld::ComposerOccupied, String::new()),
    ]
}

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

    /// Message `id` arrives, and its delivery is refused for a [`Cause`].
    fn refuses(
        &self,
        (inbox, phone): (&mut Inbox, &Phone),
        (id, now): (i64, i64),
        (held, said): &Cause,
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
        tracked::set_test_delivery(Err(Failure::Abandoned { held: *held }));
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
        let text = Value::str(format!("@{SESSION}:{SEAT} {WORDS}")).render();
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
    let causes = blocked();
    for (at, cause) in causes.iter().enumerate() {
        let world = World::new(&format!("box-phone-{at}"));
        let mut inbox = world.inbox(20);
        let phone = Phone::default();
        let _ = world.refuses((&mut inbox, &phone), (5, NOW), cause);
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

        // The box still holds the text, and the refusal words it in another way.
        let next = &causes[(at + 1) % causes.len()];
        let _ = world.refuses((&mut inbox, &phone), (5, NOW + 5), next);
        assert_eq!(heard(&phone), said, "a retry says nothing new");

        let sent = world.poll(&mut inbox, &phone, (5, NOW + 10), &Free);
        assert_eq!((sent.routed, world.offset()), (1, 5), "{sent:?}");
    }
}

/// Kills: a give-up that hides the reason, one that stays silent because the phone already heard
/// that the message waits, and one that still calls the message queued.
#[test]
fn a_message_that_is_given_up_says_why() {
    let [cause, ..] = blocked();
    for attempts in [1, 2] {
        let world = World::new(&format!("box-phone-lost-{attempts}"));
        let mut inbox = world.inbox(attempts);
        let phone = Phone::default();
        if attempts > 1 {
            // This refusal leaves the message queued, and the phone hears that.
            let _ = world.refuses((&mut inbox, &phone), (5, NOW), &cause);
            let note = heard(&phone);
            assert!(note.len() == 1 && note[0].contains("queued"), "{note:?}");
        }
        let before = heard(&phone).len();
        let cycle = world.refuses((&mut inbox, &phone), (5, NOW + 5), &cause);
        assert_eq!(cycle.undelivered, 1, "SETUP: given up: {cycle:?}");
        let said = heard(&phone).split_off(before);
        let why: Vec<_> = said.iter().filter(|text| text.contains(REASON)).collect();
        assert_eq!(why.len(), 1, "the reason once, at the end: {said:?}");
        assert!(why[0].contains(HELP), "what helps: {said:?}");
        assert!(names_the_seat(why[0]), "{said:?}");
        let lost = ["not delivered", "Could not deliver"];
        assert!(lost.iter().any(|at| why[0].contains(*at)), "{said:?}");
        for text in &said {
            // The line of the refusal may stand in it, and that line says "ae queued nothing".
            let claim = text.replace("ae queued nothing", "");
            assert!(!claim.contains("queued"), "nothing waits: {said:?}");
        }
        assert!(said.iter().any(|text| text.contains(WORDS)), "{said:?}");
    }
}

/// Kills: a note that blames unsent text for every refusal, and one that takes the reason from the
/// words of the line.
#[test]
fn a_message_held_for_another_reason_does_not_blame_the_box() {
    let others = [
        (
            DeferHeld::ComposerUnreadable,
            line("composer unreadable: no live prompt row"),
        ),
        (
            DeferHeld::Viewed,
            line("human input or attention on the pane: client active 1s ago"),
        ),
        // Nobody could read this box, whatever the line says.
        (
            DeferHeld::ComposerUnreadable,
            line("composer occupied: 18 content cells on 1 row"),
        ),
    ];
    for (at, cause) in others.iter().enumerate() {
        let world = World::new(&format!("box-phone-other-{at}"));
        let mut inbox = world.inbox(2);
        let phone = Phone::default();
        let _ = world.refuses((&mut inbox, &phone), (5, NOW), cause);
        let cycle = world.refuses((&mut inbox, &phone), (5, NOW + 5), cause);
        assert_eq!(cycle.undelivered, 1, "SETUP: held, then given up");
        let said = heard(&phone);
        assert!(
            said.iter().all(|text| !text.contains("unsent text")),
            "{said:?}"
        );
    }
}

#[test]
fn the_phone_names_a_paste_held_before_enter_and_advances() {
    let world = World::new("held-before-enter");
    let mut inbox = world.inbox(20);
    let phone = Phone::default();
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
    tracked::set_test_delivery(Err(Failure::Held {
        body_file: "recovery-body".to_owned(),
    }));
    let _ = world.poll(&mut inbox, &phone, (5, NOW), &world.submit);
    tracked::clear_test_hooks();
    let said = heard(&phone);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(names_the_seat(&said[0]), "{said:?}");
    assert!(
        said[0].contains("Pasted, but ae could not verify the whole draft. ae pressed no Enter. Check the pane before retrying."),
        "{said:?}"
    );
    assert_eq!(
        world.offset(),
        5,
        "a held paste must never be attempted again"
    );
}

impl World {
    /// Update 5 reaches a bridge that just started, and a delivery that runs ends as `ends`. What
    /// the phone hears, and the body that was pasted, if a delivery ran.
    fn carries(&self, ends: Result<Delivered, Failure>) -> (Vec<String>, Option<String>) {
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
        tracked::set_test_delivery(ends);
        let phone = Phone::default();
        let cycle = self.poll(&mut self.inbox(20), &phone, (5, NOW), &self.submit);
        let pasted = tracked::take_test_body();
        tracked::clear_test_hooks();
        assert_eq!((cycle.routed, self.offset()), (1, 5), "{cycle:?}");
        (heard(&phone), pasted)
    }

    /// Update 5 is carried once and the delivery ends as `first`. The bridge stops before it saves
    /// the offset, so the update comes again. The answer to that second arrival.
    fn comes_again(&self, first: Result<Delivered, Failure>) -> String {
        let (_, pasted) = self.carries(first);
        assert!(pasted.is_some(), "SETUP: the first arrival pastes");
        let journal = self.journal();
        std::fs::remove_file(self.state.join(OFFSET_FILE)).unwrap();
        // A delivery that ran now would succeed, so a second carry cannot pass unseen.
        let (said, pasted) = self.carries(Ok(delivered()));
        assert_eq!(pasted, None, "no second paste and no Enter");
        assert_eq!(
            self.journal(),
            journal,
            "no new send action, and the old row stays"
        );
        assert_eq!(said.len(), 1, "{said:?}");
        let id = Origin {
            update_id: 5,
            date: NOW,
            from_id: "42".to_owned(),
        }
        .request_id();
        assert!(
            said[0].contains(&id) && names_the_seat(&said[0]),
            "{said:?}"
        );
        said[0].clone()
    }

    fn journal(&self) -> String {
        std::fs::read_to_string(self.sessions[0].dir.join("events.jsonl")).unwrap()
    }
}

fn delivered() -> Delivered {
    Delivered {
        body_file: "sent-body".to_owned(),
        framed: WORDS.to_owned(),
        verification: DeliveryVerification::Verified,
    }
}

/// Kills: a replay that calls a paste without an Enter an ask that the seat already has.
#[test]
fn a_held_paste_that_comes_again_is_still_reported_held() {
    let world = World::new("held-comes-again");
    let said = world.comes_again(Err(Failure::Held {
        body_file: "recovery-body".to_owned(),
    }));
    assert!(world.journal().contains("paste-held"), "SETUP: a held row");
    assert!(said.contains(crate::deliver::HELD_PASTE), "{said}");
    assert!(!said.contains("already asked"), "{said}");
}

/// Kills: a replay that reports every recorded ask as held.
#[test]
fn a_submitted_ask_that_comes_again_is_acknowledged_as_asked() {
    let world = World::new("sent-comes-again");
    let said = world.comes_again(Ok(delivered()));
    assert!(said.contains("already asked"), "{said}");
    assert!(!said.contains(crate::deliver::HELD_PASTE), "{said}");
}
