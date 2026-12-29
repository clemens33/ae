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
use std::collections::BTreeMap;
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

// ---- binding: a session that departs after its address was taken ------------

const OTHER_UUID: &str = "9c1b0f2e-4a57-4b8e-9d3a-2f6e8c7a5b10";

/// What takes a participant's name: a directory with the same metadata, the
/// same directory under another id, nothing, or a completed rename's alias.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Departs {
    Replaced,
    Reminted,
    Gone,
    Renamed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Receiver,
    Caller,
}

/// Every entry below a directory with its bytes.
type Tree = BTreeMap<PathBuf, Vec<u8>>;

fn tree(root: &Path) -> Tree {
    let mut found = Tree::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("private directory") {
            let path = entry.expect("private entry").path();
            let bytes = if path.is_dir() {
                pending.push(path.clone());
                Vec::new()
            } else {
                std::fs::read(&path).expect("private file")
            };
            let name = path.strip_prefix(root).expect("below the root");
            found.insert(name.to_path_buf(), bytes);
        }
    }
    found
}

/// Move `dir` from under its name; what then stands there.
fn depart(dir: &Path, how: Departs) -> Option<Tree> {
    let meta = std::fs::read_to_string(dir.join("meta")).expect("original meta");
    if how == Departs::Reminted {
        std::fs::write(dir.join("meta"), meta.replace(UUID, OTHER_UUID)).expect("new id");
    } else {
        std::fs::rename(dir, dir.with_extension("was")).expect("the original departs");
    }
    if how == Departs::Replaced {
        std::fs::create_dir(dir).expect("replacement directory");
        std::fs::write(dir.join("meta"), meta).expect("replacement meta");
    }
    dir.is_dir().then(|| tree(dir))
}

struct Answer {
    code: u8,
    out: String,
    err: String,
}

impl Answer {
    fn new(code: io::Result<u8>, out: Vec<u8>, err: Vec<u8>) -> Self {
        let code = code.expect("the command ran");
        let out = String::from_utf8(out).expect("stdout");
        let err = String::from_utf8(err).expect("stderr");
        Self { code, out, err }
    }
}

impl Fixture {
    /// A fixture whose two participants both record a session id.
    fn identified(tag: &str, cross: bool) -> Self {
        let fixture = Self::new(tag, cross, "normal");
        if cross {
            let path = fixture.caller_dir.join("meta");
            let meta = std::fs::read_to_string(&path).expect("caller meta");
            std::fs::write(&path, format!("{meta}session_id={UUID}\n")).expect("caller id");
        }
        fixture
    }

    fn dir_of(&self, side: Side) -> &Path {
        match side {
            Side::Receiver => &self.target_dir,
            Side::Caller => &self.caller_dir,
        }
    }

    fn tail(&self) -> Vec<String> {
        if self.origin == self.session {
            words(&["lead", BODY])
        } else {
            words(&["--cross-session", &format!("@{}:lead", self.session), BODY])
        }
    }

    /// An ordinary send through the caller's own helper directory.
    fn send(&self, tail: &[String]) -> Answer {
        self.resolve();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::send::run(
            &self.caller_dir,
            tail,
            &crate::send::Env::default(),
            "human",
            &self.origin,
            &self.origin,
            NOW,
            Duration::ZERO,
            &mut out,
            &mut err,
        );
        Answer::new(code, out, err)
    }

    /// A tracked ask, with a step between the carry and its publication.
    fn ask(&self, after_carry: Option<&mut dyn FnMut() -> io::Result<()>>) -> Answer {
        let sender = Sender {
            display: "console:local".into(),
            slot: String::new(),
            session: self.origin.clone(),
        };
        self.resolve();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let carried = Carried {
            after_carry,
            ..Carried::default()
        };
        let code = run_carried(
            Kind::Ask,
            &self.caller_dir,
            &self.tail(),
            Some(&sender),
            &self.origin,
            NOW,
            ENTROPY,
            Duration::ZERO,
            Extra::default(),
            carried,
            &mut out,
            &mut err,
        );
        Answer::new(code, out, err)
    }

    /// Let the receiving client itself move `dir` at the submit, and keep what
    /// stands at the name right after the move in the returned directory.
    fn at_submit(&self, dir: &Path, how: Departs) -> PathBuf {
        let kept = self.rig.path("at-swap");
        let next = self.rig.path("next-meta");
        let meta = std::fs::read_to_string(dir.join("meta")).expect("original meta");
        let name = dir.file_name().and_then(|name| name.to_str());
        let name = name.expect("session name");
        let was = dir.with_extension("was");
        let (dir, was) = (dir.display(), was.display());
        let (new, to) = (next.display(), kept.display());
        let step = match how {
            Departs::Reminted => {
                std::fs::write(&next, meta.replace(UUID, OTHER_UUID)).expect("next meta");
                format!("cp '{new}' '{dir}/meta'")
            }
            Departs::Renamed => {
                let renamed = format!("session={name}-new\n");
                let meta = meta.replace(&format!("session={name}\n"), &renamed);
                std::fs::write(&next, meta).expect("next meta");
                format!(
                    "mv '{dir}' '{dir}-new' && ln -s '{name}-new' '{dir}' && cp '{new}' '{dir}/meta'"
                )
            }
            _ => {
                format!("mv '{dir}' '{was}' && mkdir '{dir}' && cp '{was}/meta' '{dir}/meta'")
            }
        };
        let script = format!("{step} && mkdir '{to}' && cp -R '{dir}/.' '{to}'\n");
        std::fs::write(self.rig.path("control.onsubmit"), script).expect("submit step");
        kept
    }

    /// The text landed once, and the command says it was not recorded.
    fn assert_unrecorded(&self, answer: &Answer) {
        assert_ne!(answer.code, 0, "STATUS: {}", answer.err);
        let marker = crate::send::RETRYABLE_MARKER;
        assert!(!answer.out.contains(marker), "RETRY: {}", answer.out);
        assert!(answer.out.is_empty(), "SUCCESS: {}", answer.out);
        assert!(says_landed(&answer.err), "ADVICE: {}", answer.err);
        assert!(!advises_repeat(&answer.err), "REPEAT: {}", answer.err);
        assert!(self.received().contains(BODY), "SETUP: the text landed");
        assert_eq!(self.enters(), "enter\n", "INPUT: exactly one Enter");
    }

    fn assert_nothing_typed(&self, answer: &Answer) {
        assert_ne!(answer.code, 0, "STATUS: {}", answer.err);
        assert!(!answer.err.contains("was delivered"), "{}", answer.err);
        assert!(!answer.out.contains("outcome: sent"), "{}", answer.out);
        assert!(
            self.received().is_empty() && self.enters().is_empty(),
            "INPUT: text reached the pane after its session departed"
        );
    }
}

/// Whether `said` states that the text reached the pane.
fn says_landed(said: &str) -> bool {
    let said = said.to_ascii_lowercase();
    let denied = ["not delivered", "undelivered", "not landed"];
    (said.contains("delivered") || said.contains("landed"))
        && !denied.iter().any(|claim| said.contains(claim))
}

/// Whether `said` asks for the same effect once more; a forbidding does not,
/// and neither does ae's own whole sentence that it will not retry.
fn advises_repeat(said: &str) -> bool {
    // Cut out that one sentence only, and leave its clause break behind.
    let said = said
        .to_ascii_lowercase()
        .replace("ae will not retry it.", ".")
        .replace("do not ", "never ");
    let again = ["retry", "again", "resend", "re-send"];
    said.split(['.', ';', '\n'])
        .filter(|clause| !clause.contains("never "))
        .any(|clause| again.iter().any(|word| clause.contains(word)))
}

/// The ledger of `dir` holds the message.
fn recorded(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("events.jsonl")).is_ok_and(|rows| rows.contains(BODY))
}

fn send_departs(tag: &str, cross: bool, side: Side, how: Departs) {
    let fixture = Fixture::identified(tag, cross);
    let dir = fixture.dir_of(side);
    let kept = fixture.at_submit(dir, how);
    let answer = fixture.send(&fixture.tail());
    assert!(kept.is_dir(), "SETUP: the submit step ran: {}", answer.err);
    assert_eq!(tree(dir), tree(&kept), "REPLACEMENT: {}", answer.err);
    fixture.assert_unrecorded(&answer);
    if cross && side == Side::Receiver {
        assert!(recorded(&fixture.caller_dir), "the caller's record stays");
    }
}

#[test]
fn bound_send_leaves_a_replaced_session_untouched() {
    send_departs("b-send", false, Side::Receiver, Departs::Replaced);
}

#[test]
fn bound_send_refuses_a_reminted_session_id() {
    send_departs("b-mint", false, Side::Receiver, Departs::Reminted);
}

#[test]
fn bound_cross_send_leaves_a_replaced_receiver_untouched() {
    send_departs("b-xrecv", true, Side::Receiver, Departs::Replaced);
}

#[test]
fn bound_cross_send_leaves_a_replaced_caller_untouched() {
    send_departs("b-xcall", true, Side::Caller, Departs::Replaced);
}

fn ask_departs(tag: &str, side: Side, how: Departs) {
    let fixture = Fixture::identified(tag, true);
    let dir = fixture.dir_of(side);
    let mut kept = None;
    let mut step = || -> io::Result<()> {
        kept = depart(dir, how);
        Ok(())
    };
    let answer = fixture.ask(Some(&mut step));
    assert!(kept.is_some(), "SETUP: the carry step ran: {}", answer.err);
    assert_eq!(Some(tree(dir)), kept, "REPLACEMENT: {}", answer.err);
    fixture.assert_unrecorded(&answer);
    if side == Side::Receiver {
        assert!(recorded(&fixture.caller_dir), "the caller's opening stays");
    }
}

#[test]
fn bound_ask_leaves_a_replaced_receiver_untouched() {
    ask_departs("b-arecv", Side::Receiver, Departs::Replaced);
}

#[test]
fn bound_ask_leaves_a_replaced_caller_untouched() {
    ask_departs("b-acall", Side::Caller, Departs::Replaced);
}

/// The receiver is replaced only after the caller's append has landed.
fn second_ledger(tag: &str, run: impl FnOnce(&Fixture) -> Answer) {
    let fixture = Fixture::identified(tag, true);
    let kept = Rc::new(RefCell::new(None));
    let seen = kept.clone();
    let first = fixture.caller_dir.join("events.jsonl");
    let dir = fixture.target_dir.clone();
    let answer = crate::store::observe_appends(
        move |path, landed| {
            if path == first && landed && seen.borrow().is_none() {
                *seen.borrow_mut() = depart(&dir, Departs::Replaced);
            }
        },
        || run(&fixture),
    );
    let kept = kept.take();
    assert!(kept.is_some(), "SETUP: the caller's append was seen");
    assert_eq!(Some(tree(&fixture.target_dir)), kept, "REPLACEMENT");
    assert!(recorded(&fixture.caller_dir), "the first append stays");
    fixture.assert_unrecorded(&answer);
}

#[test]
fn bound_send_rechecks_the_second_ledger_after_the_first_append() {
    second_ledger("b-two", |fixture| fixture.send(&fixture.tail()));
}

#[test]
fn bound_ask_rechecks_the_second_ledger_after_the_first_append() {
    second_ledger("b-atwo", |fixture| fixture.ask(None));
}

/// The name departs as the resolution returns: before any body or input.
fn departs_before_input(
    fixture: &Fixture,
    side: Side,
    how: Departs,
    run: impl FnOnce(&Fixture) -> Answer,
) {
    let dir = fixture.dir_of(side).to_path_buf();
    let kept = Rc::new(RefCell::new(None));
    let (seen, moved) = (kept.clone(), dir.clone());
    crate::tracked::set_after_resolve(move || {
        *seen.borrow_mut() = Some(depart(&moved, how));
    });
    let answer = run(fixture);
    let kept = kept.take().expect("SETUP: the resolution step ran");
    let found = dir.is_dir().then(|| tree(&dir));
    assert_eq!(found, kept, "REPLACEMENT: {}", answer.err);
    fixture.assert_nothing_typed(&answer);
}

#[test]
fn bound_send_stores_and_types_nothing_for_a_replaced_session() {
    let fixture = Fixture::identified("b-pre", false);
    departs_before_input(&fixture, Side::Receiver, Departs::Replaced, |f| {
        f.send(&f.tail())
    });
}

#[test]
fn bound_send_does_not_recreate_a_removed_session() {
    let fixture = Fixture::identified("b-gone", false);
    departs_before_input(&fixture, Side::Receiver, Departs::Gone, |f| {
        f.send(&f.tail())
    });
}

#[test]
fn bound_ask_stores_and_types_nothing_for_a_replaced_receiver() {
    let fixture = Fixture::identified("b-apre", true);
    departs_before_input(&fixture, Side::Receiver, Departs::Replaced, |f| f.ask(None));
}

#[test]
fn bound_cross_session_refusal_writes_no_row_into_a_replaced_caller() {
    let fixture = Fixture::identified("b-deny", true);
    departs_before_input(&fixture, Side::Caller, Departs::Replaced, |f| {
        f.send(&words(&["lead", BODY]))
    });
}

#[test]
fn bound_send_records_while_the_lifecycle_of_its_unchanged_session_is_busy() {
    let fixture = Fixture::identified("b-busy", false);
    let file = format!(".lifecycle.{}.lock", fixture.session);
    let lock = fixture.rig.path("sessions").join(file);
    let _busy = crate::store::lock(&lock, Duration::ZERO).expect("SETUP: lifecycle held");
    let answer = fixture.send(&fixture.tail());
    assert_eq!(answer.code, 0, "{}", answer.err);
    assert!(answer.out.contains("outcome: sent"), "{}", answer.out);
    assert!(recorded(&fixture.target_dir), "record lost");
    let answer = fixture.ask(None);
    assert_eq!(answer.code, 0, "{}", answer.err);
    let id = answer.out.trim();
    assert!(opening_in(&fixture.target_dir, id).is_some(), "{id}");
}

#[test]
fn bound_send_records_through_the_alias_of_a_completed_live_rename() {
    let fixture = Fixture::identified("b-alias", false);
    fixture.at_submit(&fixture.target_dir, Departs::Renamed);
    let renamed = format!("{}-new", fixture.session);
    let renamed = fixture.rig.path("sessions").join(renamed);
    let answer = fixture.send(&fixture.tail());
    assert!(renamed.is_dir(), "SETUP: the rename ran: {}", answer.err);
    assert_eq!(answer.code, 0, "{}", answer.err);
    assert!(answer.out.contains("outcome: sent"), "{}", answer.out);
    assert!(recorded(&renamed), "the original journal holds the record");
}
