//! The driver's tests for the waiting queue, each from a documented
//! contract (docs/chat.md "Waiting lines" and the item docs); they answer
//! survivors of the slice's mutation run.
//!
//! Wired from `src/l5_ui/console.rs` as
//! `#[cfg(test)] #[path = "console/queue_driver_spec.rs"] mod queue_driver_spec;`.

#![allow(
    clippy::unwrap_used,
    reason = "a missing fixture handshake stops the test"
)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::input::Input;
use super::queue::{
    Answer, Back, Bind, Carrying, Dest, Done, Hand, Io, Leave, Line, Owner, Provenance, Queue,
    Start, Step, gathered,
};
use super::waiting::{Close, EXPIRY, Key, RecordProof, Settled};
use crate::inventory::ServerId;
use crate::store::Claim;
use crate::tmux::SessionIdentity;
use crate::tracked::{Bound, WaitClass};

const TIMEOUT: Duration = Duration::from_secs(8);
/// How long the fixture's record removal takes: long enough that a window
/// which leaves without waiting for it is seen to leave first.
const SLOW_DELETE: Duration = Duration::from_millis(400);
/// The seat whose input box cannot be read: the fixture binds it direct.
const BLIND: &str = "blind";

struct Publish {
    record: String,
    bytes: Vec<u8>,
    answer: Sender<Result<RecordProof, String>>,
}

impl Publish {
    fn saved(self) {
        let proof = RecordProof {
            record: self.record,
        };
        self.answer.send(Ok(proof)).unwrap();
    }

    fn fail(self) {
        self.answer.send(Err("disk full".into())).unwrap();
    }
}

struct Attempt {
    item: Carrying,
    /// `Ok` lets the attempt begin so; a step answers it before it begins.
    permit: Sender<Result<Start, Step>>,
    started: Receiver<Result<(), String>>,
    /// `None` makes the attempt die where it stands, after it began.
    finish: Sender<Option<Step>>,
}

impl Attempt {
    fn begin(&self) -> Result<(), String> {
        self.permit.send(Ok(Start::Plain)).unwrap();
        self.started.recv_timeout(TIMEOUT).unwrap()
    }

    /// [`Attempt::begin`] as a busy steer.
    fn steer(&self) -> Result<(), String> {
        self.permit.send(Ok(Start::Steer)).unwrap();
        self.started.recv_timeout(TIMEOUT).unwrap()
    }

    fn settle(self, settled: Settled) {
        self.finish.send(Some(Step::Settled(settled))).unwrap();
    }

    /// [`Attempt::settle`] by a delivery that journaled its abandonment row.
    fn abandon(self, settled: Settled) {
        self.finish.send(Some(Step::Abandoned(settled))).unwrap();
    }

    /// The attempt panics after it began, as a carry that dies mid-input.
    fn die(self) {
        self.finish.send(None).unwrap();
    }

    /// The seat is not free before anything began: nothing is typed.
    fn hold(self, class: WaitClass) {
        self.permit.send(Err(Step::Hold(class))).unwrap();
    }
}

/// A fixture store and seat: every publish and attempt waits for the test;
/// removals are slow and recorded; a kept record reads back what was
/// published into it.
struct FixtureIo {
    publish: Sender<Publish>,
    attempt: Sender<Attempt>,
    written: Mutex<HashMap<String, Vec<u8>>>,
    deleted: Mutex<Vec<String>>,
    /// Where the writer lease's record says its holder sits, if it says.
    holder: Mutex<Option<String>>,
    /// How many times the queue asked where the holder sits.
    holder_reads: Mutex<u32>,
    /// Each quit fallback: the composer's session directory and the line.
    fell: Mutex<Vec<(PathBuf, String)>>,
    /// Each steer close asked for, by id, and whether it fails.
    closes: Mutex<Vec<String>>,
    close_fails: Mutex<bool>,
}

impl Io for FixtureIo {
    fn bind(&self, dest: &Dest, seat: &str) -> Result<Bind, String> {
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
                launch: "launch".into(),
            },
            direct: seat == BLIND,
        })
    }

    fn publish(&self, _: &Dest, record: &str, bytes: &[u8]) -> Result<RecordProof, String> {
        let (answer, read) = mpsc::channel();
        let asked = Publish {
            record: record.into(),
            bytes: bytes.to_vec(),
            answer,
        };
        self.publish.send(asked).map_err(|why| why.to_string())?;
        let proof = read
            .recv_timeout(TIMEOUT)
            .map_err(|why| why.to_string())??;
        (self.written.lock().unwrap()).insert(record.into(), bytes.to_vec());
        Ok(proof)
    }

    fn delete(&self, _: &Dest, record: &str) -> Result<(), String> {
        thread::sleep(SLOW_DELETE);
        self.deleted.lock().unwrap().push(record.into());
        Ok(())
    }

    fn consume(&self, _: &Dest, _: &Claim) -> Result<(), String> {
        Ok(())
    }

    fn close_steer(&self, _: &Dest, id: &str) -> Result<(), String> {
        self.closes.lock().unwrap().push(id.into());
        if *self.close_fails.lock().unwrap() {
            Err("the journal is full".into())
        } else {
            Ok(())
        }
    }

    fn fallback(&self, dest: &Dest, line: &str) -> Result<(), String> {
        let fell = (dest.dir.clone(), line.to_owned());
        self.fell.lock().unwrap().push(fell);
        Ok(())
    }

    fn attempt(&self, item: &Carrying, begin: &mut dyn FnMut(Start) -> Result<(), String>) -> Step {
        let (permit, resume) = mpsc::channel();
        let (starting, started) = mpsc::channel();
        let (finish, outcome) = mpsc::channel();
        let asked = Attempt {
            item: item.clone(),
            permit,
            started,
            finish,
        };
        if self.attempt.send(asked).is_err() {
            return Step::Stopped;
        }
        let start = match resume.recv_timeout(TIMEOUT) {
            Ok(Ok(start)) => start,
            Ok(Err(step)) => return step,
            Err(_) => return Step::Stopped,
        };
        let result = begin(start);
        let allowed = result.is_ok();
        if starting.send(result).is_err() || !allowed {
            return Step::Stopped;
        }
        match outcome.recv_timeout(TIMEOUT) {
            Ok(Some(step)) => step,
            Ok(None) => panic!("the fixture attempt dies after it began"),
            Err(_) => Step::Stopped,
        }
    }

    fn kept(&self, _: &Dest, record: &str) -> Option<Vec<u8>> {
        self.written.lock().unwrap().get(record).cloned()
    }

    fn held_at(&self, _: &Carrying) -> Option<String> {
        *self.holder_reads.lock().unwrap() += 1;
        self.holder.lock().unwrap().clone()
    }
}

struct Rig {
    queue: Queue,
    io: Arc<FixtureIo>,
    publishes: Receiver<Publish>,
    attempts: Receiver<Attempt>,
}

impl Rig {
    fn new() -> Self {
        let (publish, publishes) = mpsc::channel();
        let (attempt, attempts) = mpsc::channel();
        let io = Arc::new(FixtureIo {
            publish,
            attempt,
            written: Mutex::new(HashMap::new()),
            deleted: Mutex::new(Vec::new()),
            holder: Mutex::new(None),
            holder_reads: Mutex::new(0),
            fell: Mutex::new(Vec::new()),
            closes: Mutex::new(Vec::new()),
            close_fails: Mutex::new(false),
        });
        Self {
            queue: Queue::start(io.clone()),
            io,
            publishes,
            attempts,
        }
    }

    /// `@lead <body>` from a composer of the session in `dir`.
    fn line_in(dir: &str, body: &str) -> Line {
        Self::line_to(dir, "lead", body)
    }

    /// `@<seat> <body>` from a composer of the session in `dir`.
    fn line_to(dir: &str, seat: &str, body: &str) -> Line {
        let dest = Dest {
            dir: PathBuf::from(dir),
            session: dir.into(),
            uuid: format!("uuid-of-{dir}"),
            redirect: None,
        };
        Line {
            raw: format!("@{seat} {body}").into_bytes(),
            seat: seat.into(),
            body: body.into(),
            dest,
            owner: Owner::Fake(Arc::new(|| Ok(()))),
            provenance: Provenance::default(),
        }
    }

    fn handoff(&self, line: Line) -> (Hand, Publish) {
        let hand = self.queue.send(line, Instant::now()).unwrap();
        (hand, self.publishes.recv_timeout(TIMEOUT).unwrap())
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

    fn queued_id(&self, hand: Hand) -> String {
        let answers =
            self.answers_until(|a| matches!(a, Answer::Queued { hand: h, .. } if *h == hand));
        match answers.into_iter().last().unwrap() {
            Answer::Queued { id, .. } => id,
            answer => panic!("expected a queued answer, found {answer:?}"),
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

fn claim(generation: u64, bytes: &[u8]) -> Claim {
    Claim {
        record: PathBuf::from("/tmp/ae-gathered/console.draft.own"),
        generation,
        bytes: bytes.to_vec(),
    }
}

/// "Lines that come back together are one restore, in Send order, with one
/// blank line between them" (docs/chat.md); the restore carries every record
/// that still holds them and the first claim among them (`gathered`'s doc).
#[test]
fn lines_given_back_together_are_one_restore_in_send_order() {
    assert!(gathered(Vec::new()).is_none(), "nothing came back");
    let backs = vec![
        Back {
            raw: b"@lead first".to_vec(),
            keep: Some("one".to_owned()),
            saved: true,
            claim: None,
        },
        Back {
            raw: b"@lead second\nwith two lines".to_vec(),
            keep: None,
            saved: false,
            claim: Some(claim(7, b"@lead second\nwith two lines")),
        },
        Back {
            raw: b"@colead third".to_vec(),
            keep: Some("three".to_owned()),
            saved: true,
            claim: Some(claim(9, b"@colead third")),
        },
    ];
    let Some((raw, carried)) = gathered(backs) else {
        panic!("three lines came back");
    };
    assert_eq!(
        raw,
        b"@lead first\n\n@lead second\nwith two lines\n\n@colead third".to_vec()
    );
    assert_eq!(carried.supersedes, ["one", "three"]);
    assert_eq!(
        carried.claim,
        Some(claim(7, b"@lead second\nwith two lines")),
        "the first claim among them"
    );
    assert!(carried.cut.is_none(), "a restore binds no seat");
}

/// One line given back is that line alone, byte for byte.
#[test]
fn one_line_given_back_is_restored_unchanged() {
    let Some((raw, carried)) = gathered([Back {
        raw: b"@lead only".to_vec(),
        keep: None,
        saved: false,
        claim: None,
    }]) else {
        panic!("one line came back");
    };
    assert_eq!(raw, b"@lead only".to_vec());
    assert!(carried.supersedes.is_empty() && carried.claim.is_none());
}

fn sent(rig: &Rig, body: &str) {
    let active = rig.attempted(body);
    active.begin().unwrap();
    active.settle(Settled::Sent);
}

fn epoch_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    u64::try_from(since.unwrap().as_millis()).unwrap()
}

/// A line its attempt steers names the steer before it begins, without any
/// hold: the line behind it waits on the steer by name.
#[test]
fn a_steering_attempt_names_the_steer_before_it_begins() {
    let rig = Rig::new();
    let (_, first) = rig.handoff(Rig::line_in("home", "running"));
    first.saved();
    let active = rig.attempted("running");
    active.steer().unwrap();
    let (behind, write) = rig.handoff(Rig::line_in("home", "waiting"));
    write.saved();
    rig.queued_id(behind);
    let words: Vec<String> = rig.queue.rows().into_iter().map(|row| row.words).collect();
    assert_eq!(
        words,
        [
            "sending…",
            "queued (1 ahead, waiting: busy — will steer the running turn)"
        ]
    );
    active.settle(Settled::Sent);
}

/// "`/close [id]` of a waiting line: its record goes and its words come back
/// as a [`Done`]" (`Queue::close`'s doc).
#[test]
fn a_closed_waiting_line_gives_its_words_back() {
    let rig = Rig::new();
    let (_, first) = rig.handoff(Rig::line_in("home", "running"));
    first.saved();
    let active = rig.attempted("running");
    active.begin().unwrap();
    let (behind, write) = rig.handoff(Rig::line_in("home", "waiting"));
    write.saved();
    let id = rig.queued_id(behind);
    assert!(matches!(rig.queue.close(Some(&id)), Close::Withdrawn(_)));
    let done = rig.settled();
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!((done[0].hand, done[0].sent), (behind, false));
    let back = done[0].back.as_ref().unwrap();
    assert_eq!(back.raw, b"@lead waiting");
    active.settle(Settled::Sent);
}

/// "The first quit stops every new line and waits up to 30 seconds for the
/// lines being saved or sent: `quitting: waiting for <n> messages`"
/// (docs/chat.md), `1 message` for one; the fallback into the composer comes
/// only after that deadline (`second_quit_…` in `queue_spec`), so a second quit
/// before it still waits.
#[test]
fn a_quit_before_the_deadline_waits_for_a_line_being_saved() {
    let rig = Rig::new();
    let (_, write) = rig.handoff(Rig::line_in("home", "being saved"));
    let quit = Instant::now();
    let waits = |at: Instant| {
        let leave = rig.queue.leaving(at, true);
        assert_eq!(
            leave,
            Some(Leave::Stay("quitting: waiting for 1 message".into()))
        );
    };
    rig.queue.quit_pressed(quit);
    waits(quit);
    rig.queue.quit_pressed(quit + Duration::from_secs(1));
    waits(quit + Duration::from_secs(1));
    write.saved();
}

/// More than one line being saved or sent is counted in the plural.
#[test]
fn a_quit_counts_two_lines_being_saved_in_the_plural() {
    let rig = Rig::new();
    let (_, first) = rig.handoff(Rig::line_in("home", "one"));
    let second = Rig::line_to("home", "colead", "two");
    rig.queue.send(second, Instant::now()).unwrap();
    let quit = Instant::now();
    rig.queue.quit_pressed(quit);
    assert_eq!(
        rig.queue.leaving(quit, true),
        Some(Leave::Stay("quitting: waiting for 2 messages".into()))
    );
    first.saved();
    rig.publishes.recv_timeout(TIMEOUT).unwrap().saved();
}

/// "A sent or withdrawn line's record is removed before the window leaves,
/// for at most `RETIRE_BOUND`" (the queue's `Drop` doc): the window waits for
/// the removal that runs, and no longer.
#[test]
fn a_window_leaves_once_a_sent_line_record_is_removed() {
    let rig = Rig::new();
    let (_, write) = rig.handoff(Rig::line_in("home", "sent"));
    let record = write.record.clone();
    write.saved();
    sent(&rig, "sent");
    assert!(rig.settled().iter().all(|done| done.sent));
    let Rig { queue, io, .. } = rig;
    let leaving = Instant::now();
    drop(queue);
    let took = leaving.elapsed();
    assert_eq!(*io.deleted.lock().unwrap(), [record]);
    assert!(took < Duration::from_millis(1500), "left after {took:?}");
}

/// "The queue ends: the carrier starts nothing, the saver finishes the
/// removals already asked for" (`State::closing`'s doc). A line that is ready
/// while the queue is closing but not closed is not attempted: the window is
/// leaving, and an attempt there would be one no one answers. The queue ends
/// through the test's seam, not `Drop`, so no deadline runs: the carrier is
/// inside one attempt with a ready line behind it, the queue ends, the attempt
/// is answered, and the test waits for the carrier's own exit or its attempt
/// of the ready line. (`Drop`'s removals are covered by the test above.)
#[test]
fn a_queue_that_ends_starts_no_attempt_for_a_ready_line() {
    let rig = Rig::new();
    // The carrier is inside this line's attempt until the test answers it.
    let (_, first) = rig.handoff(Rig::line_in("home", "held"));
    first.saved();
    let busy = rig.attempted("held");
    // Another seat's line is ready: only the carrier is not free for it.
    let (ready_hand, ready) = rig.handoff(Rig::line_in("away", "ready"));
    ready.saved();
    // Its line is queued, so ready, before the queue ends: the carrier's first
    // look at the closing queue finds it there.
    rig.queued_id(ready_hand);
    let watch = rig.queue.watch();
    watch.end();
    // The carrier's attempt ends now and it looks at the closing queue with a
    // ready line in it.
    busy.hold(WaitClass::Busy);
    let until = Instant::now() + TIMEOUT;
    loop {
        if let Ok(started) = rig.attempts.try_recv() {
            panic!(
                "an attempt of {:?} started while the queue was closing",
                started.item.body
            );
        }
        if watch.carrier_left() {
            break;
        }
        assert!(Instant::now() < until, "the carrier never left");
        thread::yield_now();
    }
    assert!(rig.attempts.try_recv().is_err());
}

/// "A line that waits 30 minutes fails" (docs/chat.md): the queue answers the
/// window that sent it with the line gone and its words back, with the model's
/// reason for it. The instant the line was sent at is the test's clock.
#[test]
fn a_line_past_its_limit_answers_failed_with_its_words_back() {
    let rig = Rig::new();
    let sent_at = Instant::now()
        .checked_sub(EXPIRY + Duration::from_secs(1))
        .unwrap();
    let hand = rig
        .queue
        .send(Rig::line_in("home", "too late"), sent_at)
        .unwrap();
    rig.publishes.recv_timeout(TIMEOUT).unwrap().saved();
    let done = rig.settled();
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!((done[0].hand, done[0].sent), (hand, false));
    assert_eq!(
        done[0].words,
        "failed: expired after 30 min — lead stayed ready"
    );
    let back = done[0].back.as_ref().unwrap();
    assert_eq!(back.raw, b"@lead too late");
    assert!(back.keep.is_some(), "its record stays with the words back");
    assert!(
        rig.attempts.try_recv().is_err(),
        "an expired line is never attempted"
    );
    assert!(rig.queue.rows().is_empty());
}

/// "How long a record write that failed `tries` times before waits: one
/// second, doubling" (`backoff`'s doc): a failed line is written again, so a
/// disk that recovers lets it go on.
#[test]
fn a_failed_record_write_is_written_again_after_one_then_two_seconds() {
    let rig = Rig::new();
    let (hand, first) = rig.handoff(Rig::line_in("home", "retried"));
    let record = first.record.clone();
    let failed = Instant::now();
    first.fail();
    rig.answers_until(|a| matches!(a, Answer::Unsaved { hand: h, .. } if *h == hand));
    let second = rig.publishes.recv_timeout(TIMEOUT).unwrap();
    let waited = failed.elapsed();
    assert!(
        waited >= Duration::from_millis(900),
        "first rewrite after {waited:?}"
    );
    assert_eq!(second.record, record);
    assert_eq!(second.bytes, b"@lead retried");
    let failed = Instant::now();
    second.fail();
    let third = rig.publishes.recv_timeout(TIMEOUT).unwrap();
    let waited = failed.elapsed();
    assert!(
        waited >= Duration::from_millis(1900),
        "second rewrite after {waited:?}"
    );
    assert_eq!(third.record, record);
    third.saved();
    rig.queued_id(hand);
    sent(&rig, "retried");
    rig.settled();
}

/// "Every failed write whose backoff ended by `now` is written again. A quit
/// drops them: the quit's fallback keeps what stays unsaved" (`State::due`).
#[test]
fn a_quit_drops_the_rewrite_of_a_failed_record() {
    let rig = Rig::new();
    let (hand, first) = rig.handoff(Rig::line_in("home", "unsaved"));
    first.fail();
    rig.answers_until(|a| matches!(a, Answer::Unsaved { hand: h, .. } if *h == hand));
    rig.queue.quit_pressed(Instant::now());
    assert!(
        rig.publishes.recv_timeout(Duration::from_secs(3)).is_err(),
        "a quit writes no failed record again"
    );
}

/// Record ids carry "milliseconds since the epoch, for record ids that sort in
/// mint order" (`wall_ms`'s doc): the first 48 bits are the wall clock, so a
/// later window's lines sort after an earlier window's.
#[test]
fn a_record_id_starts_with_the_wall_clock_millisecond() {
    let rig = Rig::new();
    let before = epoch_ms();
    let (_, write) = rig.handoff(Rig::line_in("home", "stamped"));
    let after = epoch_ms();
    let hex: String = write.record.split('-').take(2).collect();
    let stamped = u64::from_str_radix(&hex, 16).unwrap();
    assert!(
        (before..=after).contains(&stamped),
        "{} is not stamped within {before}..={after}",
        write.record
    );
    write.saved();
    sent(&rig, "stamped");
}

/// "Each line shows its row at the bottom of the lane of the session that
/// sent it" (docs/app.md): a line to another session's seat keeps the
/// session of the composer that sent it.
#[test]
fn a_row_belongs_to_the_session_whose_composer_sent_it() {
    let rig = Rig::new();
    let mut line = Rig::line_in("target", "from home");
    let source = Rig::line_in("home", "unused").dest;
    line.owner = Owner::App {
        pair: Vec::new(),
        source,
        holder: Vec::new(),
    };
    let (hand, write) = rig.handoff(line);
    write.saved();
    let id = rig.queued_id(hand);
    let sessions = rig.queue.row_sessions();
    assert_eq!(sessions.get(&id).map(String::as_str), Some("home"));
    sent(&rig, "from home");
}

/// "The newest line this process returned in session `dir` whose record
/// stays … an empty composer of that session takes it back" (`Queue::kept`),
/// and a failed head goes back "each record kept" (`fail_lane`).
#[test]
fn a_failed_line_is_taken_back_only_by_its_own_session() {
    let rig = Rig::new();
    let (hand, write) = rig.handoff(Rig::line_in("home", "failed"));
    let record = write.record.clone();
    write.saved();
    rig.queued_id(hand);
    let active = rig.attempted("failed");
    active.begin().unwrap();
    active.settle(Settled::Failed("the seat is gone".into()));
    let done = rig.settled();
    let keep = done[0].back.as_ref().and_then(|back| back.keep.clone());
    assert_eq!(keep.as_deref(), Some(record.as_str()));
    assert_eq!(rig.queue.kept(Path::new("elsewhere")), None);
    assert_eq!(
        rig.queue.kept(Path::new("home")),
        Some((record, b"@lead failed".to_vec()))
    );
}

/// A quit with nothing waiting leaves without words. A quit that wins before
/// an attempt's first input leaves at once and counts that line as not sent,
/// with no word of a line that may already have been sent.
#[test]
fn a_quit_names_only_the_lines_it_leaves_behind() {
    let idle = Rig::new();
    idle.queue.quit_pressed(Instant::now());
    let leave = idle.queue.leaving(Instant::now(), true);
    assert_eq!(leave, Some(Leave::Exit(String::new())));

    let rig = Rig::new();
    let (hand, write) = rig.handoff(Rig::line_in("home", "left behind"));
    write.saved();
    rig.queued_id(hand);
    let selected = rig.attempted("left behind");
    let quit = Instant::now();
    rig.queue.quit_pressed(quit);
    assert!(
        selected.begin().is_err(),
        "quit must win before first input"
    );
    let words = "1 waiting message not sent; kept for the next start";
    assert_eq!(
        rig.queue.leaving(quit, true),
        Some(Leave::Exit(words.into()))
    );
}

/// "The newest console row for `id`, an ask or an abandonment, is an ask
/// whose submit is unverifiable" (`direct_uncertain`'s doc): a newer ask of
/// another actor never stands in for this console's own abandonment.
#[test]
fn only_this_consoles_newest_row_for_the_id_decides_a_direct_uncertain_line() {
    fn row(actor: &str, action: &str) -> crate::events::Event {
        crate::events::Event::parse_line(&format!(
            r#"{{"ts":"2026-12-11T00:00:00Z","actor":"{actor}","action":"{action}","ref":"message-a","unverifiable":"unmodelled-input"}}"#
        ))
        .unwrap()
    }
    let abandoned = row("console:local", "delivery-abandoned");
    let foreign = row("worker", "ask");
    assert!(!super::queue::direct_uncertain(
        &[abandoned, foreign],
        "message-a",
        true
    ));
}

/// An attempt whose delivery journaled its own `delivery-abandoned` row marks
/// only its own line: the chat shows that outcome beside the row, as a direct
/// ask's was. The lines behind it come back unmarked, with their own words.
#[test]
fn only_the_abandoned_attempts_own_line_leaves_marked() {
    let rig = Rig::new();
    let (first, write) = rig.handoff(Rig::line_in("home", "abandoned"));
    write.saved();
    let (behind, write) = rig.handoff(Rig::line_in("home", "behind"));
    write.saved();
    let attempt = rig.attempted("abandoned");
    attempt.begin().unwrap();
    attempt.abandon(Settled::Failed("refused before input".to_owned()));
    let done = rig.settled();
    let marks: Vec<_> = done
        .iter()
        .map(|done| (done.hand, done.abandoned))
        .collect();
    assert_eq!(marks, [(first, true), (behind, false)], "{done:?}");
}

/// An abandoned attempt that only re-armed its line marks nothing that
/// leaves later: neither a `/close` before the next attempt nor a later
/// attempt that fails without a row of its own.
#[test]
fn a_rearmed_abandonment_marks_neither_a_later_close_nor_a_later_failure() {
    let rig = Rig::new();
    let (closed, write) = rig.handoff(Rig::line_in("home", "closed"));
    write.saved();
    let id = rig.queued_id(closed);
    let attempt = rig.attempted("closed");
    attempt.begin().unwrap();
    attempt.abandon(Settled::Rearm(WaitClass::Prompt));
    // The carrier applied the re-arm: the row waits for the prompt.
    let deadline = Instant::now() + TIMEOUT;
    while !rig
        .queue
        .rows()
        .iter()
        .any(|row| row.words.contains("waiting: prompt"))
    {
        assert!(
            Instant::now() < deadline,
            "not re-armed: {:?}",
            rig.queue.rows()
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(rig.queue.close(Some(&id)), Close::Withdrawn(_)));
    let done = rig.settled();
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!(
        (done[0].words.as_str(), done[0].abandoned),
        ("withdrawn", false)
    );

    let (_, write) = rig.handoff(Rig::line_in("home", "rearmed"));
    write.saved();
    let attempt = rig.attempted("rearmed");
    attempt.begin().unwrap();
    attempt.abandon(Settled::Rearm(WaitClass::Prompt));
    let again = rig.attempted("rearmed");
    again.begin().unwrap();
    again.settle(Settled::Failed("no row".to_owned()));
    let done = rig.settled();
    assert_eq!((done.len(), done[0].abandoned), (1, false), "{done:?}");
}

/// "`queued (<n> ahead, waiting: held)` names the place of the lease's holder
/// when its record says: `queued (0 ahead, waiting: held) · held at work:0`"
/// (docs/chat.md). Only a hold for the lease reads the record, and each
/// attempt reads it again: a record that no longer says leaves the bare row.
#[test]
fn a_hold_for_the_writer_lease_names_its_holder_while_the_record_says() {
    let rig = Rig::new();
    *rig.io.holder.lock().unwrap() = Some("work:0".to_owned());
    let (hand, write) = rig.handoff(Rig::line_in("home", "waits"));
    write.saved();
    let id = rig.queued_id(hand);
    let row = |id: &str| {
        let rows = rig.queue.rows();
        rows.iter()
            .find(|row| row.id == id)
            .map(|row| row.words.clone())
            .unwrap_or_default()
    };
    let says = |expected: &str| {
        let deadline = Instant::now() + TIMEOUT;
        while row(&id) != expected {
            assert!(
                Instant::now() < deadline,
                "{expected:?}, not {:?}",
                row(&id)
            );
            thread::sleep(Duration::from_millis(10));
        }
    };
    // Another wait names no place and reads no record.
    rig.attempted("waits").hold(WaitClass::Busy);
    says("queued (0 ahead, waiting: busy)");
    assert_eq!(*rig.io.holder_reads.lock().unwrap(), 0);
    rig.attempted("waits").hold(WaitClass::Held);
    says("queued (0 ahead, waiting: held) · held at work:0");
    assert_eq!(*rig.io.holder_reads.lock().unwrap(), 1);
    *rig.io.holder.lock().unwrap() = None;
    rig.attempted("waits").hold(WaitClass::Held);
    says("queued (0 ahead, waiting: held)");
}

/// An attempt that began and found the lease held, which re-arms the line,
/// names the holder as a hold before the attempt does.
#[test]
fn a_rearm_for_the_writer_lease_names_its_holder_too() {
    let rig = Rig::new();
    *rig.io.holder.lock().unwrap() = Some("work:0".to_owned());
    let (hand, write) = rig.handoff(Rig::line_in("home", "waits"));
    write.saved();
    let id = rig.queued_id(hand);
    let attempt = rig.attempted("waits");
    attempt.begin().unwrap();
    attempt.settle(Settled::Rearm(WaitClass::Held));
    let deadline = Instant::now() + TIMEOUT;
    let row = || {
        let rows = rig.queue.rows();
        let found = rows.iter().find(|row| row.id == id);
        found.map(|row| row.words.clone()).unwrap_or_default()
    };
    while row() != "queued (0 ahead, waiting: held) · held at work:0" {
        assert!(Instant::now() < deadline, "{:?}", row());
        thread::sleep(Duration::from_millis(10));
    }
}

/// "`queued (<n> ahead, waiting: <why>)`: `<why>` is the first thing that
/// holds it" (docs/chat.md): a seat that is not free holds only the line
/// whose attempt found it so; another seat's waiting line keeps its own why.
#[test]
fn a_hold_names_only_the_line_whose_seat_was_not_free() {
    let rig = Rig::new();
    let (first, write) = rig.handoff(Rig::line_in("home", "first"));
    write.saved();
    let first = rig.queued_id(first);
    let attempt = rig.attempted("first");
    attempt.begin().unwrap();
    // The second line is saved while the first is in flight, so the first's
    // re-arm window holds nothing but the second's attempt.
    let (second, write) = rig.handoff(Rig::line_in("away", "second"));
    write.saved();
    let second = rig.queued_id(second);
    attempt.settle(Settled::Rearm(WaitClass::Busy));
    rig.attempted("second").hold(WaitClass::Prompt);
    let deadline = Instant::now() + TIMEOUT;
    let words = |id: &str| {
        let rows = rig.queue.rows();
        let row = rows.iter().find(|row| row.id == id);
        row.map(|row| row.words.clone()).unwrap_or_default()
    };
    while !words(&second).contains("waiting: prompt") {
        assert!(Instant::now() < deadline, "{:?}", rig.queue.rows());
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        words(&first).contains("waiting: busy"),
        "{:?}",
        rig.queue.rows()
    );
}

/// The quit at `at`, asked until it leaves: the words it leaves with.
fn left(rig: &Rig, at: Instant) -> String {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match rig.queue.leaving(at, true) {
            Some(Leave::Exit(words)) => return words,
            leave => assert!(Instant::now() < deadline, "still {leave:?}"),
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// "After the deadline a second quit keeps one such line as the composer's
/// own draft" (docs/chat.md "/quit"): the line whose record could not be
/// written goes into its composer once, and the waiting line of another
/// seat stays kept for the next start.
#[test]
fn a_line_whose_record_cannot_be_written_is_kept_as_the_draft_after_the_deadline() {
    let rig = Rig::new();
    let (behind, write) = rig.handoff(Rig::line_in("away", "kept behind"));
    write.saved();
    rig.queued_id(behind);
    // Its attempt never begins: the line waits.
    let _waits = rig.attempted("kept behind");
    let (_, write) = rig.handoff(Rig::line_in("home", "unsaved"));
    write.fail();
    let quit = Instant::now();
    rig.queue.quit_pressed(quit);
    rig.queue.quit_pressed(quit);
    let words = left(&rig, quit + Duration::from_secs(31));
    assert_eq!(words, "1 waiting message not sent; kept for the next start");
    let fell = rig.io.fell.lock().unwrap().clone();
    assert_eq!(fell, [(PathBuf::from("home"), "@lead unsaved".to_owned())]);
}

/// "A line saved since the fallback was chosen is kept by its record: the
/// composer is not written twice" (the queue's fallback): its rewrite lands
/// after the quit chose the fallback, and the composer gets nothing.
#[test]
fn a_line_saved_after_the_fallback_was_chosen_is_kept_by_its_record() {
    let rig = Rig::new();
    let (_, write) = rig.handoff(Rig::line_in("home", "saved late"));
    write.fail();
    // The rewrite after one second, held while the quit chooses.
    let rewrite = rig.publishes.recv_timeout(TIMEOUT).unwrap();
    let quit = Instant::now();
    rig.queue.quit_pressed(quit);
    rig.queue.quit_pressed(quit);
    let after = quit + Duration::from_secs(31);
    assert_eq!(
        rig.queue.leaving(after, true),
        Some(Leave::Stay(
            "quitting: keeping the unsaved line as the draft".into()
        ))
    );
    rewrite.saved();
    let words = left(&rig, after);
    assert_eq!(words, "1 waiting message not sent; kept for the next start");
    assert!(rig.io.fell.lock().unwrap().is_empty());
}

/// "A line still being handed off is written again after its backoff" (the
/// saver): a line whose words already came back is not, even while another
/// line is still being handed off.
#[test]
fn a_line_given_back_before_its_record_failed_is_not_written_again() {
    let rig = Rig::new();
    let (_, write) = rig.handoff(Rig::line_in("home", "failing"));
    write.saved();
    let attempt = rig.attempted("failing");
    attempt.begin().unwrap();
    let (_, behind) = rig.handoff(Rig::line_in("home", "behind"));
    // Another seat's line waits to be saved behind it.
    rig.queue
        .send(Rig::line_in("away", "elsewhere"), Instant::now())
        .unwrap();
    attempt.settle(Settled::Failed("refused before input".to_owned()));
    let done = rig.settled();
    assert_eq!(done.len(), 2, "{done:?}");
    behind.fail();
    let elsewhere = rig.publishes.recv_timeout(TIMEOUT).unwrap();
    elsewhere.saved();
    assert!(
        rig.publishes
            .recv_timeout(Duration::from_millis(1500))
            .is_err(),
        "a line given back is not written again"
    );
}

/// A line given back before its save answered is in no record: the composer
/// gets words that are not on disk, so a stop must still say they are lost.
#[test]
fn only_lines_that_kept_their_record_come_back_as_on_disk() {
    for saved in [true, false] {
        let rig = Rig::new();
        let (_, write) = rig.handoff(Rig::line_in("home", "failing"));
        write.saved();
        let attempt = rig.attempted("failing");
        attempt.begin().unwrap();
        let (behind, write) = rig.handoff(Rig::line_in("home", "behind"));
        let running = if saved {
            write.saved();
            rig.queued_id(behind);
            None
        } else {
            Some(write)
        };
        attempt.settle(Settled::Failed("refused before input".to_owned()));
        let back = rig.settled().into_iter().filter_map(|done| done.back);
        let (raw, carried) = gathered(back).unwrap();
        if let Some(write) = running {
            write.fail();
        }
        let mut input = Input::new(vec!["lead".to_owned()]);
        input.give_back(&raw, carried);
        assert_eq!(input.draft_on_disk(), saved);
    }
}

/// "A message given back before its save answered counts as well" (the
/// model's fallback): after the deadline a second quit keeps that line as
/// the composer's draft once, and the window leaves.
#[test]
fn a_given_back_line_whose_record_failed_is_kept_as_the_draft_once() {
    let rig = Rig::new();
    let (_, write) = rig.handoff(Rig::line_in("home", "failing"));
    write.saved();
    let attempt = rig.attempted("failing");
    attempt.begin().unwrap();
    let (_, behind) = rig.handoff(Rig::line_in("home", "behind"));
    attempt.settle(Settled::Failed("refused before input".to_owned()));
    rig.settled();
    behind.fail();
    let quit = Instant::now();
    rig.queue.quit_pressed(quit);
    rig.queue.quit_pressed(quit);
    assert_eq!(left(&rig, quit + Duration::from_secs(31)), "");
    let fell = rig.io.fell.lock().unwrap().clone();
    assert_eq!(fell.len(), 1, "{fell:?}");
    assert_eq!(fell[0].0, PathBuf::from("home"));
    assert!(fell[0].1.contains("behind"), "{fell:?}");
}

/// "The seat's input box cannot be read: one direct attempt, no waiting"
/// (`Bind::direct`). Live begins a direct line's one attempt even when its
/// seat is not free and answers a re-arm (queue/live.rs `hold`): the line
/// fails at once instead of waiting for the seat.
#[test]
fn a_direct_line_rearmed_by_its_attempt_fails_without_waiting() {
    let rig = Rig::new();
    let (hand, write) = rig.handoff(Rig::line_to("home", BLIND, "once"));
    write.saved();
    let attempt = rig.attempted("once");
    attempt.begin().unwrap();
    attempt.settle(Settled::Rearm(WaitClass::Busy));
    let done = rig.settled();
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!(done[0].hand, hand);
    assert!(!done[0].sent, "{done:?}");
    assert!(
        done[0].words.contains("not delivered: blind stayed busy"),
        "{done:?}"
    );
}

/// A steer that began and then died may have pasted: its line pauses as
/// steered, `/retry` is refused, and `/close` journals the close and gives no
/// words back; a plain attempt that dies still pauses as unknown.
#[test]
fn a_steer_that_dies_after_it_began_pauses_steered() {
    let rig = Rig::new();
    let (hand, write) = rig.handoff(Rig::line_in("home", "steered"));
    write.saved();
    let id = rig.queued_id(hand);
    let attempt = rig.attempted("steered");
    attempt.steer().unwrap();
    attempt.die();
    let words = |id: &str| {
        let rows = rig.queue.rows();
        let row = rows.iter().find(|row| row.id == id);
        row.map(|row| row.words.clone()).unwrap_or_default()
    };
    let deadline = Instant::now() + TIMEOUT;
    while !words(&id).contains("(steered)") {
        assert!(Instant::now() < deadline, "{:?}", rig.queue.rows());
        thread::sleep(Duration::from_millis(10));
    }
    let refused = rig.queue.retry(&id);
    assert!(
        refused
            .as_ref()
            .is_err_and(|why| why.contains("is not resent")),
        "{refused:?}"
    );
    assert!(matches!(rig.queue.close(Some(&id)), Close::Withdrawn(_)));
    let done = rig.settled();
    assert_eq!(done.len(), 1, "{done:?}");
    assert!(done[0].words.contains("closed, not resent"), "{done:?}");
    assert_eq!(done[0].back, None, "no words come back");
    assert_eq!(*rig.io.closes.lock().unwrap(), std::slice::from_ref(&id));

    let (hand, write) = rig.handoff(Rig::line_in("home", "plain"));
    write.saved();
    let plain = rig.queued_id(hand);
    let attempt = rig.attempted("plain");
    attempt.begin().unwrap();
    attempt.die();
    let deadline = Instant::now() + TIMEOUT;
    while !words(&plain).contains("(unknown)") {
        assert!(Instant::now() < deadline, "{:?}", rig.queue.rows());
        thread::sleep(Duration::from_millis(10));
    }
}

/// A line a busy steer may have typed leaves only once its close is in its
/// session's journal: a close that cannot be journaled is refused, the line
/// stays paused with its record, and its seat's next line is not carried; a
/// journaled close then lets it go with nothing given back.
#[test]
fn a_steered_close_that_cannot_be_journaled_keeps_the_line_paused_and_its_lane_held() {
    let rig = Rig::new();
    *rig.io.close_fails.lock().unwrap() = true;
    let (hand, write) = rig.handoff(Rig::line_in("home", "steered"));
    let record = write.record.clone();
    write.saved();
    let id = rig.queued_id(hand);
    let attempt = rig.attempted("steered");
    attempt.begin().unwrap();
    attempt.settle(Settled::Steered);
    let words = || {
        let rows = rig.queue.rows();
        let row = rows.iter().find(|row| row.id == id);
        row.map(|row| row.words.clone()).unwrap_or_default()
    };
    let deadline = Instant::now() + TIMEOUT;
    while !words().contains("may have landed") {
        assert!(Instant::now() < deadline, "{:?}", rig.queue.rows());
        thread::sleep(Duration::from_millis(10));
    }
    let (next, write) = rig.handoff(Rig::line_in("home", "next"));
    write.saved();
    rig.queued_id(next);

    let refused = rig.queue.close(Some(&id));
    assert!(
        matches!(&refused, Close::Refused(why) if why.contains("stays paused")),
        "{refused:?}"
    );
    assert!(
        words().contains("may have landed"),
        "{:?}",
        rig.queue.rows()
    );
    assert_eq!(*rig.io.closes.lock().unwrap(), std::slice::from_ref(&id));
    assert!(
        rig.attempts.recv_timeout(SLOW_DELETE).is_err(),
        "the next line waits behind the paused one"
    );
    assert!(
        rig.io.deleted.lock().unwrap().is_empty(),
        "the record stays"
    );

    *rig.io.close_fails.lock().unwrap() = false;
    assert!(matches!(rig.queue.close(Some(&id)), Close::Withdrawn(_)));
    let done = rig.settled();
    assert_eq!(done.len(), 1, "{done:?}");
    assert!(done[0].words.contains("closed, not resent"), "{done:?}");
    assert_eq!(done[0].back, None, "no words come back");
    assert_eq!(*rig.io.closes.lock().unwrap(), [id.clone(), id]);
    rig.attempted("next");
    let deadline = Instant::now() + TIMEOUT;
    while !rig.io.deleted.lock().unwrap().contains(&record) {
        assert!(Instant::now() < deadline, "the record was never removed");
        thread::sleep(Duration::from_millis(10));
    }
}
