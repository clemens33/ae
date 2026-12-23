//! The target's delivery guard spans the tracked opening's durable publication.
//! Drive a real pane, real body store, real kernel lock and real event appends.
#![allow(
    clippy::disallowed_methods,
    reason = "the fixture creates and reads only its own private session files"
)]
#![allow(
    clippy::expect_used,
    reason = "a broken fixture or missing receipt must fail the acceptance test"
)]

use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::words;
use crate::deliver::lock_target;
use crate::time::Timestamp;
use crate::tracked::{
    Carried, Extra, Kind, Receipt, Resolved, Sender, bind_ask, opening_in, request_id,
    run_attended, run_carried, set_test_resolve,
};
use crate::transport::quietwd_spec::Rig;

const UUID: &str = "331f506c-eff2-4239-81fd-c4e3f7f6bf8e";
const BODY: &str = "the delivery fence witness";
const NOW: Timestamp = Timestamp::from_epoch(1_781_000_000);
const ENTROPY: u64 = 9;
const FAKE: &str = include_str!("../../../../tests/fixtures/deliver/faketui.pl");

struct Fixture {
    rig: Rig,
    session: String,
    origin: String,
    target_dir: PathBuf,
    caller_dir: PathBuf,
}

impl Fixture {
    fn new(tag: &str, cross: bool, mode: &str) -> Self {
        let rig = Rig::new(tag);
        let session = format!("fence-{tag}");
        let origin = if cross {
            format!("fence-origin-{tag}")
        } else {
            session.clone()
        };
        let target_dir = rig.path("sessions").join(&session);
        let caller_dir = rig.path("sessions").join(&origin);
        let crate::inventory::ServerId::Selected(crate::meta::Selector::Socket(socket)) =
            &rig.server
        else {
            panic!("SETUP: fixture requires a private socket");
        };
        let selector = format!(
            "tmux_server_kind=socket\ntmux_server={}\n",
            socket.display()
        );
        std::fs::create_dir_all(&target_dir).expect("target directory");
        std::fs::create_dir_all(&caller_dir).expect("caller directory");
        std::fs::write(
            target_dir.join("meta"),
            format!("session={session}\n{selector}session_id={UUID}\nseat.main=lead\nagent_bin.main=claude\nlaunch_id.main=test-launch\n"),
        )
        .expect("target meta");
        if cross {
            std::fs::write(
                caller_dir.join("meta"),
                format!("session={origin}\n{selector}"),
            )
            .expect("caller meta");
        }
        assert_eq!(crate::own_session(&caller_dir), origin);
        assert_eq!(
            crate::tracked::named_server(&caller_dir, &session, &origin)
                .expect("SETUP: target server is recorded"),
            rig.server
        );
        rig.must(&["rename-session", "-t", &rig.session, &session]);
        rig.must(&[
            "set-option",
            "-t",
            &format!("={session}:"),
            "@ae_session_uuid",
            UUID,
        ]);
        rig.must(&["resize-window", "-t", &rig.window, "-x", "400", "-y", "40"]);
        let script = rig.path("faketui.pl");
        std::fs::write(&script, FAKE).expect("fake TUI script");
        std::fs::write(rig.path("received"), "").expect("receipt file");
        std::fs::write(rig.path("enters"), "").expect("Enter receipt file");
        let command = format!(
            "exec perl '{}' '{}' '{}' 400 claude 0 {mode} '{}'",
            script.display(),
            rig.path("received").display(),
            rig.path("enters").display(),
            rig.path("control").display(),
        );
        rig.must(&["respawn-pane", "-k", "-t", &rig.pane, &command]);
        // The respawn can clear pane options. Stamp the running fixture just as
        // a real launch stamps the pane it produced.
        rig.must(&["set-option", "-p", "-t", &rig.pane, "@ae_slot", "main"]);
        rig.must(&["set-option", "-p", "-t", &rig.pane, "@ae_agent", "lead"]);
        let viewer = crate::transport::observe_viewer(&rig.server, &rig.pane)
            .expect("SETUP: fixture viewer is readable");
        assert_eq!(viewer.slot.as_deref(), Some("main"));
        assert_eq!(viewer.agent.as_deref(), Some("lead"));
        assert_eq!(viewer.session.as_deref(), Some(session.as_str()));
        assert_eq!(
            viewer.session_uuid,
            crate::tmux::OptionReading::Set(UUID.to_owned())
        );
        let fixture = Self {
            rig,
            session,
            origin,
            target_dir,
            caller_dir,
        };
        fixture.await_screen("fake tui transcript");
        assert!(fixture.lock_is_free(), "SETUP: target lock initially free");
        fixture
    }

    fn await_screen(&self, witness: &str) {
        let start = Instant::now();
        while !self
            .rig
            .must(&["capture-pane", "-p", "-t", &self.rig.pane])
            .contains(witness)
        {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "SETUP: pane never drew {witness:?}"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn resolve(&self) {
        set_test_resolve(
            Resolved {
                pane: self.rig.pane.clone(),
                agent: "lead".into(),
                slot: "main".into(),
                session: self.session.clone(),
            },
            self.rig.server.clone(),
        );
    }

    fn lock_is_free(&self) -> bool {
        lock_target(&self.target_dir, &self.rig.pane, Duration::ZERO).is_some()
    }

    fn received(&self) -> String {
        std::fs::read_to_string(self.rig.path("received")).expect("fake receiver's receipt")
    }

    fn enters(&self) -> String {
        std::fs::read_to_string(self.rig.path("enters")).expect("fake receiver's Enter receipt")
    }

    fn observe<T>(&self, armed: Rc<Cell<bool>>, run: impl FnOnce() -> T) -> (T, Vec<Publication>) {
        let observed = Rc::new(RefCell::new(Vec::new()));
        let notes = observed.clone();
        let pane = self.rig.pane.clone();
        let target = self.target_dir.clone();
        let caller = self.caller_dir.clone();
        let result = crate::store::observe_appends(
            move |path, landed| {
                if armed.get()
                    && (path == target.join("events.jsonl") || path == caller.join("events.jsonl"))
                {
                    let free = lock_target(&target, &pane, Duration::ZERO).is_some();
                    notes
                        .borrow_mut()
                        .push(Publication(path.to_path_buf(), landed, free));
                }
            },
            run,
        );
        (result, observed.take())
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one carry fixture in the order of its actual delivery and publication"
    )]
    fn carry(&self, kind: Kind, policy: PolicyCase, outcome: Case) -> Carry {
        let sender = Sender {
            display: "console:local".into(),
            slot: String::new(),
            session: self.origin.clone(),
        };
        let tail = if self.origin == self.session {
            words(&["lead", BODY])
        } else {
            words(&["--cross-session", "lead", BODY])
        };
        let bound = if policy == PolicyCase::Helper {
            None
        } else {
            self.resolve();
            Some(
                bind_ask(&self.caller_dir, &self.origin, &sender, &tail)
                    .expect("bind the actual pane"),
            )
        };
        self.resolve();
        let id = request_id(kind.id_prefix(), NOW, ENTROPY);
        let armed = Rc::new(Cell::new(false));
        let mut after = || {
            // Prove the fixture reached the actual carry, before checking the fence.
            match outcome {
                Case::Unconfirmed => {
                    assert!(!self.enters().is_empty(), "SETUP: the pane received Enter");
                    assert!(self.received().is_empty(), "SETUP: the fake did not submit");
                }
                Case::Refused => {
                    assert!(
                        self.enters().is_empty() && self.received().is_empty(),
                        "SETUP: the draft prevented input"
                    );
                    assert!(
                        self.caller_dir.join("messages").is_dir(),
                        "SETUP: the body was stored before the quiet gate refused"
                    );
                }
                _ => assert!(
                    self.received().contains(BODY),
                    "SETUP: the pane received the actual question"
                ),
            }
            assert!(
                opening_in(&self.caller_dir, &id).is_none(),
                "SETUP: caller publication has not started"
            );
            assert!(
                opening_in(&self.target_dir, &id).is_none(),
                "SETUP: target publication has not started"
            );
            assert!(
                !self.lock_is_free(),
                "FENCE: a competing zero-wait acquisition succeeded between carry and publication"
            );
            armed.set(true);
            if outcome == Case::AppendFailed {
                // The caller append succeeds, the receiver's actual append fails.
                std::fs::create_dir(self.target_dir.join("events.jsonl"))
                    .expect("block the second append");
            }
            if outcome == Case::Canceled {
                return Err(io::Error::other("cancel after carry"));
            }
            Ok(())
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut receipt = None;
        let (result, publications) = self.observe(armed.clone(), || {
            let run = if policy == PolicyCase::Attended {
                run_attended
            } else {
                run_carried
            };
            run(
                kind,
                &self.caller_dir,
                &tail,
                Some(&sender),
                &self.origin,
                NOW,
                ENTROPY,
                Duration::ZERO,
                Extra {
                    receipt: (policy != PolicyCase::Helper).then_some(&mut receipt),
                    ..Extra::default()
                },
                Carried {
                    after_carry: Some(&mut after),
                    queued: bound.as_ref(),
                    ..Carried::default()
                },
                &mut out,
                &mut err,
            )
        });
        assert!(
            armed.get(),
            "SETUP: carry hook did not run: {}",
            String::from_utf8_lossy(&err)
        );
        assert!(
            self.lock_is_free(),
            "RELEASE: the target guard leaked after the carry returned"
        );
        Carry {
            result,
            publications,
            receipt,
            id,
            out: String::from_utf8(out).expect("stdout"),
            err: String::from_utf8(err).expect("stderr"),
        }
    }

    fn publication(dir: &Path, landed: bool, free: bool) -> Publication {
        Publication(dir.join("events.jsonl"), landed, free)
    }

    fn assert_opened(&self, kind: Kind, carry: &Carry, receipt: Option<Receipt>) {
        let uncertain = receipt == Some(Receipt::Uncertain);
        assert_eq!(
            carry.result.as_ref().map_err(ToString::to_string),
            Ok(&0),
            "{}",
            carry.err
        );
        assert_eq!(carry.out.trim(), carry.id);
        assert_eq!(carry.receipt, receipt);
        let opening = opening_in(&self.caller_dir, &carry.id).expect("caller has the opening");
        assert_eq!(opening.action, kind.action());
        let summary = opening.summary.as_deref().expect("opening summary");
        assert_eq!(
            summary.starts_with("[unconfirmed] "),
            uncertain,
            "{summary}"
        );
        assert!(summary.contains(BODY), "{summary}");
        let mut expected = vec![Self::publication(&self.caller_dir, true, false)];
        if self.caller_dir != self.target_dir {
            assert_eq!(
                opening_in(&self.target_dir, &carry.id),
                Some(opening),
                "both participants have the same opening"
            );
            expected.push(Self::publication(&self.target_dir, true, false));
        }
        assert_eq!(
            carry.publications, expected,
            "PUBLICATION: guard must cover every durable append"
        );
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Publication(PathBuf, bool, bool);

#[derive(Clone, Copy, PartialEq, Eq)]
enum PolicyCase {
    Helper,
    Queued,
    Attended,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Sent,
    Unconfirmed,
    AppendFailed,
    Canceled,
    Refused,
}

struct Carry {
    result: io::Result<u8>,
    publications: Vec<Publication>,
    receipt: Option<Receipt>,
    id: String,
    out: String,
    err: String,
}

#[test]
fn helper_ask_holds_delivery_guard_until_its_opening_is_durable() {
    let fixture = Fixture::new("helper", false, "normal");
    let carry = fixture.carry(Kind::Ask, PolicyCase::Helper, Case::Sent);
    fixture.assert_opened(Kind::Ask, &carry, None);
}

#[test]
fn queued_ask_holds_guard_through_both_participants_appends() {
    let fixture = Fixture::new("queued", true, "normal");
    let carry = fixture.carry(Kind::Ask, PolicyCase::Queued, Case::Sent);
    fixture.assert_opened(Kind::Ask, &carry, Some(Receipt::Sent));
}

#[test]
fn attended_review_holds_guard_through_both_participants_appends() {
    let fixture = Fixture::new("review", true, "normal");
    let carry = fixture.carry(Kind::Review, PolicyCase::Attended, Case::Sent);
    fixture.assert_opened(Kind::Review, &carry, Some(Receipt::Sent));
}

#[test]
fn unconfirmed_paste_holds_guard_until_both_pending_openings_are_durable() {
    let fixture = Fixture::new("uncertain", true, "swallow");
    let carry = fixture.carry(Kind::Ask, PolicyCase::Queued, Case::Unconfirmed);
    fixture.assert_opened(Kind::Ask, &carry, Some(Receipt::Uncertain));
}

#[test]
fn failed_second_append_releases_guard_after_reporting_failure() {
    let fixture = Fixture::new("failed", true, "normal");
    let carry = fixture.carry(Kind::Ask, PolicyCase::Attended, Case::AppendFailed);
    assert!(matches!(carry.result, Ok(code) if code != 0));
    assert_eq!(carry.receipt, Some(Receipt::Sent));
    assert!(carry.out.is_empty());
    assert!(
        carry.err.contains("was delivered") && carry.err.contains("event was not emitted"),
        "{}",
        carry.err
    );
    assert!(opening_in(&fixture.caller_dir, &carry.id).is_some());
    assert_eq!(
        carry.publications,
        [
            Fixture::publication(&fixture.caller_dir, true, false),
            Fixture::publication(&fixture.target_dir, false, false)
        ]
    );
}

#[test]
fn canceled_after_carry_releases_guard_without_an_opening() {
    let fixture = Fixture::new("canceled", true, "normal");
    let carry = fixture.carry(Kind::Ask, PolicyCase::Attended, Case::Canceled);
    assert_eq!(
        carry
            .result
            .expect_err("the hook stopped publication")
            .to_string(),
        "cancel after carry"
    );
    assert_eq!(carry.receipt, Some(Receipt::Sent));
    assert!(carry.out.is_empty() && carry.publications.is_empty());
    assert!(opening_in(&fixture.caller_dir, &carry.id).is_none());
    assert!(opening_in(&fixture.target_dir, &carry.id).is_none());
}

#[test]
fn under_lock_refusal_releases_guard_and_opens_no_request() {
    let fixture = Fixture::new("refused", false, "normal");
    fixture
        .rig
        .must(&["send-keys", "-t", &fixture.rig.pane, "-l", "human draft"]);
    fixture.await_screen("human draft");
    let carry = fixture.carry(Kind::Ask, PolicyCase::Queued, Case::Refused);
    assert!(matches!(carry.result, Ok(code) if code != 0));
    assert_eq!(carry.receipt, Some(Receipt::NotDelivered));
    assert!(carry.err.contains("composer occupied"), "{}", carry.err);
    assert!(opening_in(&fixture.caller_dir, &carry.id).is_none());
    assert_eq!(
        carry.publications,
        [Fixture::publication(&fixture.caller_dir, true, false)]
    );
}

#[test]
fn ordinary_send_releases_guard_before_its_journal_append() {
    let fixture = Fixture::new("send", false, "normal");
    fixture.resolve();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let (result, publications) = fixture.observe(Rc::new(Cell::new(true)), || {
        crate::send::run(
            &fixture.target_dir,
            &words(&["lead", BODY]),
            &crate::send::Env::default(),
            "human",
            &fixture.session,
            &fixture.session,
            NOW,
            Duration::ZERO,
            &mut out,
            &mut err,
        )
    });
    assert_eq!(
        result.expect("send ran"),
        0,
        "{}",
        String::from_utf8_lossy(&err)
    );
    assert!(fixture.received().contains(BODY));
    assert!(String::from_utf8_lossy(&out).contains("outcome: sent"));
    assert_eq!(
        publications,
        [Fixture::publication(&fixture.target_dir, true, true)]
    );
    assert!(fixture.lock_is_free());
}

#[test]
fn ordinary_reply_releases_guard_before_its_journal_append() {
    const ID: &str = "ae-20261007T000000Z-22422422";
    let fixture = Fixture::new("reply", false, "normal");
    let session = &fixture.session;
    crate::store::open(&fixture.target_dir).append_event(&format!(
        "{{\"ts\":\"2026-10-07T00:00:00Z\",\"actor\":\"lead\",\"action\":\"ask\",\"target\":\"lead\",\"ref\":\"{ID}\",\"actor_slot\":\"main\",\"actor_session\":\"{session}\",\"target_slot\":\"main\",\"target_session\":\"{session}\"}}\n"
    )).expect("seed a legacy ordinary opening");
    let observed = crate::transport::observe_viewer(&fixture.rig.server, &fixture.rig.pane)
        .expect("actual replier pane");
    fixture.resolve();
    let mut out = Vec::new();
    let mut err = Vec::new();
    let (result, publications) = fixture.observe(Rc::new(Cell::new(true)), || {
        crate::reply::run(
            &fixture.target_dir,
            &words(&[ID, BODY]),
            Some(&observed),
            session,
            NOW,
            Duration::ZERO,
            &mut out,
            &mut err,
        )
    });
    assert_eq!(
        result.expect("reply ran"),
        0,
        "{}",
        String::from_utf8_lossy(&err)
    );
    assert!(fixture.received().contains(BODY));
    assert!(String::from_utf8_lossy(&out).contains("outcome: sent"));
    assert_eq!(
        publications,
        [Fixture::publication(&fixture.target_dir, true, true)]
    );
    assert!(fixture.lock_is_free());
    assert_eq!(
        crate::reply::find(&fixture.target_dir, ID)
            .expect("request remains recorded")
            .status,
        crate::requests::Status::Replied
    );
}
