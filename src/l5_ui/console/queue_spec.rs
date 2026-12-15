#![allow(
    clippy::unwrap_used,
    reason = "a missing fixture handshake stops the test"
)]

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::queue::{
    Answer, Bind, Carrying, Dest, Done, Hand, Io, Leave, Line, Owner, Provenance, Queue, Start,
    Step,
};
use super::waiting::{Key, RecordProof, Settled};
use crate::inventory::ServerId;
use crate::store::Claim;
use crate::tmux::SessionIdentity;
use crate::tracked::{Bound, WaitClass};

const TIMEOUT: Duration = Duration::from_secs(8);
const UUID: &str = "ebc4eb6e-098e-409b-bcf4-ef965a58c531";

struct Publish {
    record: String,
    bytes: Vec<u8>,
    answer: Sender<Result<RecordProof, String>>,
}

impl Publish {
    fn saved(self) {
        self.answer
            .send(Ok(RecordProof {
                record: self.record,
            }))
            .unwrap();
    }

    fn fail(self) {
        self.answer
            .send(Err("fixture rejected the record".into()))
            .unwrap();
    }
}

struct Attempt {
    item: Carrying,
    permit: Sender<()>,
    started: Receiver<Result<(), String>>,
    finish: Sender<Step>,
}

impl Attempt {
    fn begin(&self) -> Result<(), String> {
        self.permit.send(()).unwrap();
        self.started.recv_timeout(TIMEOUT).unwrap()
    }

    fn settle(self, settled: Settled) {
        self.finish.send(Step::Settled(settled)).unwrap();
    }
}

struct Fallback {
    line: String,
    finish: Sender<Result<(), String>>,
}

struct FixtureIo {
    bindings: Mutex<Vec<(thread::ThreadId, String)>>,
    launch: Mutex<String>,
    publish: Sender<Publish>,
    attempt: Sender<Attempt>,
    fallback: Sender<Fallback>,
}

impl Io for FixtureIo {
    fn bind(&self, dest: &Dest, seat: &str) -> Result<Bind, String> {
        let launch = self.launch.lock().unwrap().clone();
        self.bindings
            .lock()
            .unwrap()
            .push((thread::current().id(), launch.clone()));
        Ok(Bind {
            key: Key {
                session: dest.uuid.clone(),
                slot: "main".into(),
                name: seat.into(),
            },
            bound: Bound {
                server: ServerId::Ambient,
                session: SessionIdentity {
                    id: "$1".into(),
                    created: "1000".into(),
                },
                pane: "%1".into(),
                slot: "main".into(),
                name: seat.into(),
                launch,
            },
            direct: false,
        })
    }

    fn publish(&self, _: &Dest, record: &str, bytes: &[u8]) -> Result<RecordProof, String> {
        let (answer, read) = mpsc::channel();
        self.publish
            .send(Publish {
                record: record.into(),
                bytes: bytes.to_vec(),
                answer,
            })
            .map_err(|why| why.to_string())?;
        read.recv_timeout(TIMEOUT).map_err(|why| why.to_string())?
    }

    fn delete(&self, _: &Dest, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn consume(&self, _: &Dest, _: &Claim) -> Result<(), String> {
        Ok(())
    }

    fn fallback(&self, _: &Dest, line: &str) -> Result<(), String> {
        let (finish, read) = mpsc::channel();
        self.fallback
            .send(Fallback {
                line: line.into(),
                finish,
            })
            .map_err(|why| why.to_string())?;
        read.recv_timeout(TIMEOUT).map_err(|why| why.to_string())?
    }

    fn attempt(&self, item: &Carrying, begin: &mut dyn FnMut(Start) -> Result<(), String>) -> Step {
        let (permit, resume) = mpsc::channel();
        let (starting, started) = mpsc::channel();
        let (finish, outcome) = mpsc::channel();
        if self
            .attempt
            .send(Attempt {
                item: item.clone(),
                permit,
                started,
                finish,
            })
            .is_err()
            || resume.recv_timeout(TIMEOUT).is_err()
        {
            return Step::Stopped;
        }
        let result = begin(Start::Plain);
        let allowed = result.is_ok();
        if starting.send(result).is_err() || !allowed {
            return Step::Stopped;
        }
        outcome.recv_timeout(TIMEOUT).unwrap_or(Step::Stopped)
    }
}

struct Rig {
    queue: Queue,
    io: Arc<FixtureIo>,
    publishes: Receiver<Publish>,
    attempts: Receiver<Attempt>,
    fallbacks: Receiver<Fallback>,
}

impl Rig {
    fn new() -> Self {
        let (publish, publishes) = mpsc::channel();
        let (attempt, attempts) = mpsc::channel();
        let (fallback, fallbacks) = mpsc::channel();
        let io = Arc::new(FixtureIo {
            bindings: Mutex::new(Vec::new()),
            launch: Mutex::new("first launch".into()),
            publish,
            attempt,
            fallback,
        });
        Self {
            queue: Queue::start(io.clone()),
            io,
            publishes,
            attempts,
            fallbacks,
        }
    }

    fn line(body: &str) -> Line {
        Line {
            raw: format!("@lead {body}").into_bytes(),
            seat: "lead".into(),
            body: body.into(),
            dest: Dest {
                dir: PathBuf::from("fixture-session"),
                session: "fixture".into(),
                uuid: UUID.into(),
                redirect: None,
            },
            owner: Owner::Fake(Arc::new(|| Ok(()))),
            provenance: Provenance::default(),
        }
    }

    fn handoff(&self, body: &str) -> (Hand, Publish) {
        let hand = self.queue.send(Self::line(body), Instant::now()).unwrap();
        let write = self.publishes.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(write.bytes, format!("@lead {body}").as_bytes());
        (hand, write)
    }

    fn attempted(&self, body: &str) -> Attempt {
        let attempt = self.attempts.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(attempt.item.body, body);
        attempt
    }

    fn answers_until(&self, found: impl Fn(&Answer) -> bool) -> Vec<Answer> {
        let deadline = Instant::now() + TIMEOUT;
        let mut answers = Vec::new();
        loop {
            let Some(answer) = self.queue.wait_answer(deadline) else {
                panic!("expected answer absent from {answers:?}");
            };
            let done = found(&answer);
            answers.push(answer);
            if done {
                return answers;
            }
        }
    }

    fn settled(&self) -> Vec<Done> {
        let answers = self.answers_until(|answer| matches!(answer, Answer::Settled(_)));
        match answers.into_iter().last().unwrap() {
            Answer::Settled(done) => done,
            answer => panic!("expected a terminal answer, found {answer:?}"),
        }
    }
}

#[test]
fn send_binds_the_original_seat_while_a_previous_attempt_is_running() {
    let rig = Rig::new();
    let (first, write) = rig.handoff("first line");
    assert!(
        rig.attempts.try_recv().is_err(),
        "publish must precede attempt"
    );
    write.saved();
    let active = rig.attempted("first line");
    active.begin().unwrap();

    *rig.io.launch.lock().unwrap() = "second launch".into();
    let (second, write) = rig.handoff("second line");
    assert_ne!(first, second, "each Send has its own hand");
    let caller = thread::current().id();
    assert_eq!(
        *rig.io.bindings.lock().unwrap(),
        [
            (caller, "first launch".into()),
            (caller, "second launch".into())
        ],
    );
    *rig.io.launch.lock().unwrap() = "replacement launch".into();
    write.saved();
    active.settle(Settled::Sent);
    let next = rig.attempted("second line");
    assert_eq!(next.item.bound.launch, "second launch");
    next.begin().unwrap();
    next.settle(Settled::Sent);
}

#[test]
fn a_selected_head_cannot_begin_after_the_quit_boundary() {
    let rig = Rig::new();
    let (_, write) = rig.handoff("first line");
    write.saved();
    let active = rig.attempted("first line");
    active.begin().unwrap();
    let (_, write) = rig.handoff("next line");
    write.saved();
    active.settle(Settled::Sent);
    let selected = rig.attempted("next line");

    let now = Instant::now();
    rig.queue.quit_pressed(now);
    assert!(rig.queue.send(Rig::line("too late"), now).is_err());
    assert!(
        selected.begin().is_err(),
        "quit must win before first input"
    );
    assert!(matches!(
        rig.queue.leaving(now, false),
        Some(Leave::Exit(_))
    ));
}

#[test]
fn a_failed_late_publish_after_cascade_remains_in_quit_accounting() {
    let rig = Rig::new();
    let (first, write) = rig.handoff("first line");
    write.saved();
    let active = rig.attempted("first line");
    active.begin().unwrap();
    let (second, late) = rig.handoff("still publishing");
    active.settle(Settled::Failed(
        "lead changed while waiting (launch)".into(),
    ));
    let cascade = rig.settled();
    assert_eq!(
        cascade.iter().map(|done| done.hand).collect::<Vec<_>>(),
        [first, second]
    );
    assert!(cascade.iter().all(|done| done.back.is_some()));
    late.fail();
    rig.answers_until(|answer| matches!(answer, Answer::Unsaved { hand, .. } if *hand == second));

    let quit = Instant::now();
    let deadline = quit + Duration::from_secs(31);
    rig.queue.quit_pressed(quit);
    assert_eq!(
        rig.queue.leaving(deadline, false),
        Some(Leave::Stay(
            "not quitting: 1 sent line is not saved yet; quit again to exit once it is saved"
                .into()
        )),
        "the failed late publish still owns one unsaved line",
    );
    rig.queue.quit_pressed(deadline);
    assert!(matches!(
        rig.queue.leaving(deadline, true),
        Some(Leave::Stay(_))
    ));
    let fallback = rig.fallbacks.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(fallback.line, "@lead still publishing");
    fallback.finish.send(Ok(())).unwrap();

    let until = Instant::now() + TIMEOUT;
    loop {
        if matches!(rig.queue.leaving(deadline, true), Some(Leave::Exit(_))) {
            break;
        }
        assert!(
            Instant::now() < until,
            "completed fallback must permit exit"
        );
        thread::yield_now();
    }
    assert!(rig.attempts.try_recv().is_err(), "removed hand never runs");
}

#[test]
fn a_successful_late_publish_after_cascade_stays_kept_and_never_acks_queued() {
    let rig = Rig::new();
    let (_, write) = rig.handoff("first line");
    write.saved();
    let active = rig.attempted("first line");
    active.begin().unwrap();
    let (second, late) = rig.handoff("still publishing");
    active.settle(Settled::Failed(
        "lead changed while waiting (launch)".into(),
    ));
    assert_eq!(rig.settled().len(), 2);

    let quit = Instant::now();
    let deadline = quit + Duration::from_secs(31);
    rig.queue.quit_pressed(quit);
    assert!(matches!(
        rig.queue.leaving(deadline, false),
        Some(Leave::Stay(_))
    ));
    late.saved();
    let answers = rig.answers_until(|a| {
        matches!(a,
            Answer::Kept { hand, .. } | Answer::Queued { hand, .. } if *hand == second
        )
    });
    assert!(
        matches!(answers.last(), Some(Answer::Kept { .. })),
        "{answers:?}"
    );
    assert!(
        matches!(rig.queue.leaving(deadline, false), Some(Leave::Stay(_))),
        "the first deadline latches even after the late publish completes"
    );
    rig.queue.quit_pressed(deadline);
    assert!(matches!(
        rig.queue.leaving(deadline, false),
        Some(Leave::Exit(_))
    ));
    assert!(rig.attempts.try_recv().is_err(), "removed hand never runs");
}

#[test]
fn second_quit_with_two_unsaved_lines_and_an_occupied_composer_keeps_every_line() {
    let rig = Rig::new();
    let (first, save_first) = rig.handoff("unsaved first");
    let second = rig
        .queue
        .send(Rig::line("unsaved second"), Instant::now())
        .unwrap();
    save_first.fail();
    rig.answers_until(|a| matches!(a, Answer::Unsaved { hand, .. } if *hand == first));
    let save_second = rig.publishes.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(save_second.bytes, b"@lead unsaved second");
    save_second.fail();
    rig.answers_until(|a| matches!(a, Answer::Unsaved { hand, .. } if *hand == second));

    let quit = Instant::now();
    let deadline = quit + Duration::from_secs(31);
    rig.queue.quit_pressed(quit);
    assert_eq!(
        rig.queue.leaving(deadline, false),
        Some(Leave::Stay(
            "not quitting: 2 sent lines are not saved yet; quit again to exit once they are saved"
                .into()
        ))
    );
    rig.queue.quit_pressed(deadline);
    assert!(
        matches!(rig.queue.leaving(deadline, false), Some(Leave::Stay(words))
        if words.contains("2 lines cannot be saved"))
    );
    assert!(
        rig.fallbacks.try_recv().is_err(),
        "occupied composer was overwritten"
    );
    assert!(rig.attempts.try_recv().is_err(), "unsaved line was started");
}

#[test]
fn a_committed_in_flight_attempt_does_not_hold_the_window_past_quit_deadline() {
    let rig = Rig::new();
    let (_, write) = rig.handoff("in flight");
    write.saved();
    let active = rig.attempted("in flight");
    active.begin().unwrap();
    let quit = Instant::now();
    rig.queue.quit_pressed(quit);
    assert!(matches!(
        rig.queue.leaving(quit, true),
        Some(Leave::Stay(_))
    ));
    assert_eq!(
        rig.queue.leaving(quit + Duration::from_secs(31), true),
        Some(Leave::Exit(
            "1 waiting message not sent; kept for the next start; 1 may already have been sent"
                .into()
        ))
    );
    active.settle(Settled::Sent);
}

/// One line that cannot be saved is counted in the singular, whichever of the
/// two reasons the quit gives.
#[test]
fn one_line_that_cannot_be_saved_is_counted_in_the_singular() {
    let rig = Rig::new();
    let (_, save) = rig.handoff("still saving");
    let quit = Instant::now();
    let deadline = quit + Duration::from_secs(31);
    rig.queue.quit_pressed(quit);
    rig.queue.quit_pressed(deadline);
    for (composer_free, why) in [
        (false, "the composer holds a line"),
        (true, "its record could not be written"),
    ] {
        assert_eq!(
            rig.queue.leaving(deadline, composer_free),
            Some(Leave::Stay(format!(
                "not quitting: 1 line cannot be saved: {why}"
            )))
        );
    }
    save.saved();
}

/// The same count when the draft write itself fails.
#[test]
fn one_line_whose_draft_write_fails_is_counted_in_the_singular() {
    let rig = Rig::new();
    let (hand, save) = rig.handoff("unsaved");
    save.fail();
    rig.answers_until(|a| matches!(a, Answer::Unsaved { hand: h, .. } if *h == hand));
    let quit = Instant::now();
    let deadline = quit + Duration::from_secs(31);
    rig.queue.quit_pressed(quit);
    rig.queue.quit_pressed(deadline);
    let keeping = Some(Leave::Stay(
        "quitting: keeping the unsaved line as the draft".into(),
    ));
    assert_eq!(rig.queue.leaving(deadline, true), keeping);
    let fallback = rig.fallbacks.recv_timeout(TIMEOUT).unwrap();
    fallback.finish.send(Err("disk full".into())).unwrap();

    let until = Instant::now() + TIMEOUT;
    let mut leave = rig.queue.leaving(deadline, true);
    while leave == keeping {
        assert!(
            Instant::now() < until,
            "the failed draft write never landed"
        );
        thread::yield_now();
        leave = rig.queue.leaving(deadline, true);
    }
    assert_eq!(
        leave,
        Some(Leave::Stay(
            "not quitting: 1 line cannot be saved: disk full".into()
        ))
    );
}

#[test]
fn the_unmodelled_exception_requires_this_direct_asks_latest_matching_proof() {
    fn row(actor: &str, action: &str, id: &str, marker: &str) -> crate::events::Event {
        crate::events::Event::parse_line(&format!(
            r#"{{"ts":"2026-12-10T00:00:00Z","actor":"{actor}","action":"{action}","ref":"{id}","unverifiable":"{marker}"}}"#
        )).unwrap()
    }

    use super::queue::direct_uncertain;
    let valid = row("console:local", "ask", "message-a", "unmodelled-input");
    let other = row("console:local", "ask", "message-b", "unmodelled-input");
    let other_actor = row("worker", "ask", "message-a", "unmodelled-input");
    let other_marker = row("console:local", "ask", "message-a", "unreadable-input");
    let abandoned = row(
        "console:local",
        "delivery-abandoned",
        "message-a",
        "unmodelled-input",
    );
    assert!(direct_uncertain(
        std::slice::from_ref(&valid),
        "message-a",
        true
    ));
    assert!(!direct_uncertain(
        std::slice::from_ref(&valid),
        "message-a",
        false
    ));
    assert!(!direct_uncertain(
        &[other, other_actor, other_marker],
        "message-a",
        true
    ));
    assert!(!direct_uncertain(&[valid, abandoned], "message-a", true));
    assert!(!direct_uncertain(&[], "message-a", true));
}

#[test]
fn retry_confirms_the_same_unknown_id_and_refuses_an_uncertain_id() {
    for uncertain in [false, true] {
        let rig = Rig::new();
        let (_, write) = rig.handoff("retry witness");
        write.saved();
        let active = rig.attempted("retry witness");
        let id = active.item.id.clone();
        active.begin().unwrap();
        active.settle(if uncertain {
            Settled::Uncertain
        } else {
            Settled::Unknown("no definitive ask row".into())
        });

        let until = Instant::now() + TIMEOUT;
        loop {
            let paused = rig
                .queue
                .rows()
                .iter()
                .any(|row| row.id == id && row.words.contains("paused:"));
            if paused {
                break;
            }
            assert!(Instant::now() < until, "the ambiguous head never paused");
            thread::park_timeout(Duration::from_millis(5));
        }
        let answer = rig.queue.retry(&id);
        if uncertain {
            assert!(
                matches!(answer, Err(words) if words.contains("an ask row") && words.contains("new message"))
            );
        } else {
            assert!(
                matches!(answer, Ok(words) if words.contains("may paste a second copy")
                && words.contains("Enter confirms") && words.contains("Esc keeps it paused"))
            );
            assert!(rig.attempts.try_recv().is_err(), "retry awaits consent");
            rig.queue.confirm(&id, false).unwrap();
            assert!(
                rig.queue
                    .rows()
                    .iter()
                    .any(|row| row.id == id && row.words.contains("paused:"))
            );
            rig.queue.retry(&id).unwrap();
            rig.queue.confirm(&id, true).unwrap();
            let repeated = rig.attempted("retry witness");
            assert_eq!(
                repeated.item.id, id,
                "confirmed retry must reuse the ask id"
            );
            repeated.begin().unwrap();
            repeated.settle(Settled::Sent);
        }
    }
}

/// An `Io` that reads no lease record leaves the held row bare: the default
/// `Io::held_at` names no place.
#[test]
fn a_held_line_names_no_place_when_its_io_reads_no_record() {
    let rig = Rig::new();
    let (_, write) = rig.handoff("waits");
    write.saved();
    let active = rig.attempted("waits");
    active.begin().unwrap();
    active.settle(Settled::Rearm(WaitClass::Held));
    let until = Instant::now() + TIMEOUT;
    loop {
        let words: Vec<String> = rig.queue.rows().into_iter().map(|row| row.words).collect();
        if words != ["sending…"] {
            assert_eq!(words, ["queued (0 ahead, waiting: held)"]);
            break;
        }
        assert!(Instant::now() < until, "the re-arm was never applied");
        thread::yield_now();
    }
}
