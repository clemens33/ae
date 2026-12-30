//! The order of the steps, driven whole over a scratch session: the locks, the
//! journal, the strict record and the proof are real, and only the pane, the
//! process and a failing disk are scripted.

use super::*;
use crate::autoreseat::CauseClass;
use crate::conversation::{self, Record, Start};
use crate::render::SeatTexts;
use crate::seat_relaunch::Target;
use crate::tool::ToolKind;
use std::cell::Cell;
use std::path::PathBuf;

const ID: &str = "11111111-1111-4111-8111-111111111111";
const OLD: &str = "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:11:MonDec2210";
const NEW: &str = "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:22:MonDec2211";
const OTHER: &str = "main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:33:MonDec2212";
const TEXT: &str = "the current instructions";

/// What the scripted tmux and tool do when they are asked for a restart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Restart {
    Resumes,
    /// It resumes, and the only record of a resume is from before the stop.
    ResumesUnrecorded,
    NotRespawned,
    /// tmux refused, and what runs in the pane then is no longer the old start.
    NotRespawnedAndReplaced,
    Dies,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Disk {
    Writes,
    FailsBefore,
    FailsAfter,
}

type Disturb = Box<dyn Fn(&Scripted)>;

struct Scripted {
    root: PathBuf,
    seat: Seat,
    transcript: PathBuf,
    live: RefCell<Option<String>>,
    /// The phases whose row the journal refuses.
    lost: Vec<Phase>,
    /// How many quiet readings pass before one does not.
    quiet: Cell<usize>,
    /// How many readings show the seat still in its turn.
    busy: Cell<usize>,
    pauses: Cell<usize>,
    /// Whether the delivery of the command began.
    delivery: Cell<bool>,
    restart: Restart,
    disk: Disk,
    /// Whether the tool records the compaction that it was sent.
    records: bool,
    seen: Observation,
    probed: Cell<Option<bool>>,
    /// The spend policy of now.
    spend: Option<&'static str>,
    /// Whether the seat's context only points to that policy.
    worker: bool,
    /// Runs once the checkpoint request is in, before the last word.
    asked: Option<Disturb>,
    /// How the wait for the answer ends when the seat gives none.
    unanswered: Option<OneSeat>,
    /// Runs once the compaction is recorded, before the publication.
    compacted: Option<Disturb>,
    watched: Cell<bool>,
    /// Whether the pane and the records still are the seat's.
    placed: Cell<bool>,
    /// Whether the real seat judges its records and its pane from now on. Only
    /// for records that changed: a test has no pane.
    real: Cell<bool>,
    /// Whether a pane without a start shows its shell.
    shell: Cell<bool>,
    /// The pane that the seat's name leads to.
    pane: &'static str,
    did: RefCell<Vec<String>>,
}

impl Drop for Scripted {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Scripted {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ae-refresh-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("sessions").join("s");
        std::fs::create_dir_all(&dir).expect("a session directory");
        let transcript = root.join("transcript.jsonl");
        std::fs::write(&transcript, "{\"type\":\"user\"}\n").expect("a transcript");
        let site = Self {
            seat: Seat {
                dir,
                session: "s".to_owned(),
                uuid: ID.to_owned(),
                target: Target {
                    agent: "lead".to_owned(),
                    slot: "main".to_owned(),
                    pane: "%0".to_owned(),
                    server: crate::inventory::ServerId::Ambient,
                },
                binary: "claude".to_owned(),
                tool: ToolKind::Claude,
                launch: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_owned(),
                conversation: ID.to_owned(),
            },
            root,
            transcript,
            live: RefCell::new(Some(OLD.to_owned())),
            lost: Vec::new(),
            quiet: Cell::new(usize::MAX),
            busy: Cell::new(0),
            pauses: Cell::new(0),
            delivery: Cell::new(false),
            restart: Restart::Resumes,
            disk: Disk::Writes,
            records: true,
            seen: Observation::Idle,
            probed: Cell::new(None),
            spend: None,
            worker: false,
            asked: None,
            unanswered: None,
            compacted: None,
            watched: Cell::new(true),
            placed: Cell::new(true),
            real: Cell::new(false),
            shell: Cell::new(true),
            pane: "%0",
            did: RefCell::default(),
        };
        site.meta("/home/x/.claude", "");
        site.chose("main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:22");
        site.write(&site.proof(OLD, "an older text"));
        site
    }

    fn meta(&self, store: &str, rows: &str) {
        let text = format!(
            "session=s\nsession_id={ID}\nseat.main=lead\nagent_bin.main=claude\n\
             config_home.main={store}\nlaunch_id.main=aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa\nharness_session.main={ID}\n{rows}"
        );
        std::fs::write(self.seat.dir.join("meta"), text).expect("a meta");
    }

    fn proof(&self, start: &str, text: &str) -> Proof {
        let bytes = meta::read_bytes(&self.seat.dir).expect("the meta");
        let process = start
            .strip_prefix("main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:")
            .expect("a start");
        let handed = crate::policy::Handed {
            render: Some(crate::run::instructions_fingerprint(text)),
            spend: None,
        };
        let binding = files::binding_of(&bytes, "main", process).expect("a binding");
        Proof::unproved(binding, handed)
    }

    fn write(&self, proof: &Proof) {
        files::write_proof(&self.seat.dir, "main", proof).expect("a proof");
    }

    fn held(&self) -> Option<Proof> {
        match files::read_proof(&self.seat.dir, "main") {
            OnDisk::Proof(proof) => Some(proof),
            _ => None,
        }
    }

    /// The journal row with which a start says that it resumed exactly.
    fn chose(&self, start_key: &str) {
        let reference = conversation::reference(&Record {
            start: Start::Resumed,
            start_key: start_key.to_owned(),
            prior: None,
            id: ID.to_owned(),
        });
        let row = format!(
            "{{\"ts\":\"2026-12-23T06:00:01Z\",\"actor\":\"watchdog\",\"action\":\"{}\",\"ref\":\"{reference}\"}}\n",
            conversation::action(Start::Resumed)
        );
        store::open(&self.seat.dir)
            .append_event(&row)
            .expect("a journal row");
    }

    fn append(&self, row: &str) {
        let mut text = std::fs::read_to_string(&self.transcript).expect("the transcript");
        text.push_str(row);
        std::fs::write(&self.transcript, text).expect("the transcript");
    }

    fn act(&self, act: &str) {
        self.did.borrow_mut().push(act.to_owned());
    }

    /// The phase, the start, the render and the reason of every row of a refresh.
    fn rows(&self) -> Vec<[String; 4]> {
        let journal = store::open(&self.seat.dir).complete_records();
        crate::event_text::read_lines(&journal)
            .into_iter()
            .filter_map(crate::event_text::event_line)
            .map(|line| {
                ["phase", "start", "handed", "reason"].map(|key| {
                    let member = crate::event_text::member(line, key);
                    String::from_utf8_lossy(member.value().unwrap_or_default()).into_owned()
                })
            })
            .filter(|[phase, ..]| !phase.is_empty())
            .collect()
    }

    fn strict(&self) -> bool {
        crate::run::must_resume_marker(&self.seat.dir, "main").exists()
    }

    /// Drive every step, and return what was done and how it ended.
    fn run(&self) -> (Vec<String>, Result<String, End>) {
        let run = self.seat.run("human");
        let ended = steps(&self.root, self, &run, Timestamp::now(), &mut Vec::new());
        (self.did.take(), ended)
    }
}

impl Site for Scripted {
    fn seat(&self) -> &Seat {
        &self.seat
    }

    fn log(&self, run: &Run, phase: Phase, facts: Facts<'_>) -> Result<(), String> {
        if self.lost.contains(&phase) {
            return Err("no space left".to_owned());
        }
        self.act(phase.word());
        self.seat.log(run, phase, facts)
    }

    fn endable(&self) -> seat::Admitted<String> {
        Ok(OLD.to_owned())
    }

    fn admit(&self) -> seat::Admitted<Baseline> {
        Baseline::read(ToolKind::Claude, ID, &self.transcript)
            .map_err(|why| Refused::new(Refusal::Store, why))
    }

    fn watchdog_keeps_away(&self) -> Result<Option<store::NodeId>, String> {
        if self.watched.get() {
            Ok(store::node_id(&self.seat.dir.join("watchdog")))
        } else {
            Err("the watchdog runs an older ae".to_owned())
        }
    }

    fn start(&self) -> Option<String> {
        self.live.borrow().clone()
    }

    fn still(&self, start: &str) -> Result<(), String> {
        if self.real.get() {
            return self.seat.still(start);
        }
        if self.live.borrow().as_deref() == Some(start) {
            Ok(())
        } else {
            Err("another process runs in its pane".to_owned())
        }
    }

    fn placed(&self) -> Result<(), String> {
        if self.real.get() {
            return self.seat.placed();
        }
        if self.placed.get() {
            Ok(())
        } else {
            Err("its records changed".to_owned())
        }
    }

    fn at_shell(&self) -> bool {
        self.live.borrow().is_none() && self.shell.get()
    }

    fn quiet(&self) -> seat::Admitted<()> {
        let busy = self.busy.get();
        if busy > 0 {
            self.busy.set(busy - 1);
            return Err(Refused::new(Refusal::Busy, "a turn runs"));
        }
        let left = self.quiet.get();
        if left == 0 {
            return Err(Refused::new(Refusal::Draft, "text in the box"));
        }
        self.quiet.set(left - 1);
        Ok(())
    }

    fn untouched(&self, _: Timestamp) -> seat::Admitted<()> {
        Ok(())
    }

    fn input_ready(&self) -> Result<(), String> {
        Ok(())
    }

    fn conversation_file(&self) -> Result<PathBuf, String> {
        Ok(self.transcript.clone())
    }

    fn restart(
        &self,
        last_word: &mut dyn FnMut() -> bool,
        _: &mut Vec<u8>,
    ) -> std::io::Result<Restarted> {
        if !last_word() {
            return Ok(Restarted::Kept(CauseClass::Other));
        }
        assert!(self.strict(), "no stop without the strict record");
        self.act("respawn");
        let runs = |start: Option<&str>| {
            self.live.replace(start.map(str::to_owned));
        };
        Ok(match self.restart {
            Restart::NotRespawned => Restarted::NotRespawned,
            Restart::NotRespawnedAndReplaced => {
                runs(Some(OTHER));
                Restarted::NotRespawned
            }
            Restart::Dies => {
                runs(None);
                Restarted::NotStarted
            }
            Restart::Resumes | Restart::ResumesUnrecorded => {
                if self.restart == Restart::Resumes {
                    self.chose("main:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:22");
                }
                self.write(&self.proof(NEW, TEXT));
                runs(Some(NEW));
                Restarted::Started
            }
        })
    }

    fn compact(
        &self,
        _: &Path,
        _: &str,
        exact: crate::tracked::Exact<'_>,
        rest: &mut dyn FnMut() -> bool,
        last_word: &mut dyn FnMut() -> bool,
        recorded: &mut dyn FnMut() -> bool,
    ) -> Answer<OneSeat> {
        let found = Resolved {
            pane: self.pane.to_owned(),
            agent: "lead".to_owned(),
            slot: "main".to_owned(),
            session: "s".to_owned(),
        };
        if exact(&ServerId::Ambient, &found).is_err() {
            return Ok(OneSeat::NotDispatched("identity gap".to_owned()));
        }
        self.act("ask");
        if let Some(disturb) = &self.asked {
            disturb(self);
        }
        if let Some(ended) = &self.unanswered {
            return Ok(ended.clone());
        }
        if !rest() {
            return Ok(OneSeat::NotDispatched("busy".to_owned()));
        }
        self.delivery.set(true);
        if !last_word() {
            return Ok(OneSeat::NotDispatched("mismatch".to_owned()));
        }
        self.act("/compact");
        if self.records {
            self.append(&format!(
                "{{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"sessionId\":\"{ID}\"}}\n"
            ));
        }
        self.probed.set(Some(recorded()));
        if let Some(disturb) = &self.compacted {
            disturb(self);
        }
        Ok(OneSeat::Watched(self.seen.clone()))
    }

    fn texts(&self) -> Result<SeatTexts, Failed> {
        Ok(SeatTexts {
            context: TEXT.to_owned(),
            instructions: None,
            spend: self.spend.map(str::to_owned),
            worker: self.worker,
        })
    }

    fn write_proof(&self, proof: &Proof) -> std::io::Result<()> {
        if self.disk != Disk::FailsBefore {
            self.write(proof);
        }
        if self.disk == Disk::Writes {
            Ok(())
        } else {
            Err(std::io::Error::other("the disk failed"))
        }
    }

    fn pause(&self, _: Duration) {
        self.pauses.set(self.pauses.get() + 1);
    }
}

fn failed(ended: Result<String, End>) -> (Fault, String, After) {
    match ended {
        Err(End::Failed(failed, after)) => (failed.why, failed.detail, after),
        other => panic!("no failure: {other:?}"),
    }
}

/// Everything a whole refresh does, in its order.
const WHOLE: [&str; 7] = [
    "stopping",
    "respawn",
    "resumed",
    "ask",
    "compacting",
    "/compact",
    "done",
];

#[test]
fn a_whole_refresh_makes_the_seat_current_in_this_order() {
    let site = Scripted::new("whole");
    let (did, ended) = site.run();
    assert_eq!(ended, Ok(String::new()));
    assert_eq!(did, WHOLE);
    let resumed = site.proof(NEW, TEXT);
    let render = crate::run::instructions_fingerprint(TEXT);
    let current = resumed.refreshed(&resumed, &render).expect("a transition");
    assert_eq!(site.held(), Some(current));
    assert!(site.seat.hold().is_ok(), "every lock is free again");
}

#[test]
fn a_worker_whose_spend_policy_changed_is_refreshed_with_a_word_about_it() {
    let mut site = Scripted::new("spend");
    site.worker = true;
    site.spend = Some("a policy that its start was not handed");
    let (did, ended) = site.run();
    assert_eq!(did, WHOLE);
    let note = "; render refreshed, spend policy changed since, pointer not verified";
    assert_eq!(ended, Ok(note.to_owned()));

    let mut site = Scripted::new("spenddone");
    site.worker = true;
    site.spend = Some("a policy that its start was not handed");
    site.lost = vec![Phase::Done];
    let ended = site.run().1;
    let mut err = Vec::new();
    let code = report(&site.seat, ended, &mut Vec::new(), &mut err).expect("a report");
    let said = String::from_utf8_lossy(&err).into_owned();
    assert_eq!(code, EXIT_FAILED);
    assert!(
        said.contains("the journal is incomplete") && said.contains(note),
        "{said}"
    );
}

#[test]
fn only_a_worker_with_a_spend_policy_is_told_about_its_pointer() {
    // A lead's context holds the whole policy, so its render proves it.
    for (tag, worker, spend) in [
        ("spendlead", false, Some("a policy it was not handed")),
        ("spendnone", true, None),
    ] {
        let mut site = Scripted::new(tag);
        (site.worker, site.spend) = (worker, spend);
        let (did, ended) = site.run();
        assert_eq!(did, WHOLE, "{tag}");
        assert_eq!(ended, Ok(String::new()), "{tag}");
    }
}

#[test]
fn a_busy_lock_refuses_before_anything_is_done() {
    let site = Scripted::new("locks");
    let dir = &site.seat.dir;
    let compact = || store::lock(&dir.join(crate::seatcompact_run::LOCK_NAME), Duration::ZERO);
    let turns = || files::turn_lock(dir, "main");
    let refuses = |refusal: Refusal| {
        let (did, ended) = site.run();
        assert!(matches!(ended, Err(End::Refused(why)) if why.why == refusal));
        assert_eq!(did, [""; 0], "{refusal:?}");
    };
    let held = compact().expect("a free lock");
    refuses(Refusal::CompactLock);
    drop(held);
    let held = turns().expect("a free lock");
    refuses(Refusal::TurnLock);
    drop(held);
    let held = crate::watchdog_lifecycle::hold_starts(dir, Duration::ZERO).expect("a free lock");
    refuses(Refusal::Watchdog);
    drop(held);
    assert!(files::turn_lock(dir, "peer").is_ok());
}

#[test]
fn the_wait_for_the_seat_holds_its_own_locks_and_no_lifecycle_lock() {
    let mut site = Scripted::new("wait");
    site.asked = Some(Box::new(|site| {
        let dir = &site.seat.dir;
        assert!(crate::lifecycle::lock(&site.root, "s").is_ok());
        assert!(meta::lock(dir).is_ok());
        let compact = dir.join(crate::seatcompact_run::LOCK_NAME);
        assert!(store::lock(&compact, Duration::ZERO).is_err());
        assert!(files::turn_lock(dir, "main").is_err(), "no update turn");
        assert!(files::turn_lock(dir, "peer").is_ok(), "one seat only");
        let starts = crate::watchdog_lifecycle::hold_starts(dir, Duration::ZERO);
        assert!(starts.is_err(), "no new watchdog");
    }));
    let (did, ended) = site.run();
    assert_eq!((did.len(), ended), (WHOLE.len(), Ok(String::new())));
}

#[test]
fn an_older_watchdog_forbids_the_refresh_before_anything_is_done() {
    let site = Scripted::new("oldwatch");
    site.watched.set(false);
    let (did, ended) = site.run();
    assert!(matches!(ended, Err(End::Refused(why)) if why.why == Refusal::Watchdog));
    assert_eq!(did, [""; 0]);
    assert!(!site.strict());
}

#[test]
fn helpers_written_again_during_the_run_leave_the_seat_stale() {
    let mut site = Scripted::new("helpers");
    let link = |site: &Scripted| {
        let (temp, helper) = (site.seat.dir.join("temp"), site.seat.dir.join("watchdog"));
        std::os::unix::fs::symlink("/own-core", &temp).expect("a helper");
        std::fs::rename(&temp, helper).expect("its publication");
    };
    link(&site);
    // The same core again: what ran in between is not known.
    site.asked = Some(Box::new(link));
    let ended = site.run().1;
    let (why, _, after) = failed(ended);
    assert_eq!((why, after), (Fault::Drift, After::Resumed));
    let resumed = Some(site.proof(NEW, TEXT));
    assert_eq!(site.held(), resumed, "no compaction was published");
}

#[test]
fn a_name_that_leads_to_another_pane_gets_no_request() {
    let mut site = Scripted::new("pane");
    site.pane = "%7";
    let (did, ended) = site.run();
    assert_eq!(did, ["stopping", "respawn", "resumed", "failed"]);
    let (why, _, after) = failed(ended);
    assert_eq!((why, after), (Fault::Drift, After::Resumed));
}

#[test]
fn a_seat_that_lost_its_identity_is_never_said_to_run_or_to_be_stopped() {
    for live in [Some(NEW), Some(OLD), None] {
        let site = Scripted::new("identity");
        site.live.replace(live.map(str::to_owned));
        site.placed.set(false);
        assert_eq!(standing(&site, OLD, Some(NEW)), After::Unknown);
        site.placed.set(true);
        assert_ne!(standing(&site, OLD, Some(NEW)), After::Unknown);
    }
}

#[test]
fn what_stands_in_the_pane_is_told_from_its_start_and_its_shell() {
    let site = Scripted::new("standing");
    for (live, shell, left) in [
        (Some(OLD), false, After::Untouched),
        (Some(NEW), false, After::Resumed),
        (Some(OTHER), false, After::Unproved),
        (None, true, After::Shell),
        (None, false, After::Unknown),
    ] {
        site.live.replace(live.map(str::to_owned));
        site.shell.set(shell);
        assert_eq!(standing(&site, OLD, Some(NEW)), left, "{live:?} {shell}");
    }
}

#[test]
fn a_row_names_the_start_it_is_about_and_an_end_row_its_reason() {
    let handed = crate::run::instructions_fingerprint(TEXT);
    let row = |phase: &str, start: &str, handed: &str, reason: &str| {
        [phase, start, handed, reason].map(str::to_owned)
    };
    let site = Scripted::new("rows");
    assert_eq!(site.run().1, Ok(String::new()));
    let whole = [
        row("stopping", OLD, "", ""),
        row("resumed", NEW, &handed, ""),
        row("compacting", NEW, &handed, ""),
        row("done", NEW, &handed, ""),
    ];
    assert_eq!(site.rows(), whole);

    for (tag, restart, phase, start) in [
        ("rowkept", Restart::NotRespawned, "refused", OLD),
        ("rowold", Restart::ResumesUnrecorded, "failed", NEW),
        ("rowdies", Restart::Dies, "resume-failed", ""),
    ] {
        let mut site = Scripted::new(tag);
        site.restart = restart;
        let (why, _, _) = failed(site.run().1);
        let rows = site.rows();
        let [stopping, end] = rows.as_slice() else {
            panic!("{tag}: {rows:?}");
        };
        assert_eq!(*stopping, whole[0], "{tag}");
        assert_eq!(end[..3], row(phase, start, "", "")[..3], "{tag}");
        let reason = end[3].strip_prefix(why.word());
        assert!(reason.is_some_and(|rest| rest.starts_with(": ")), "{end:?}");
    }
}

#[test]
fn nothing_is_stopped_before_its_row_is_durable() {
    let mut site = Scripted::new("stopping");
    site.lost = vec![Phase::Stopping];
    let before = site.held();
    let (did, ended) = site.run();
    assert!(matches!(ended, Err(End::Refused(why)) if why.why == Refusal::Journal));
    assert_eq!(did, [""; 0]);
    assert!(!site.strict());
    assert_eq!(site.held(), before);
    assert!(site.seat.hold().is_ok(), "every lock is free again");
}

#[test]
fn every_one_of_the_readings_before_the_stop_can_forbid_it() {
    // One at the admission and three in the last word.
    for quiet in 0..4 {
        let site = Scripted::new(&format!("quiet{quiet}"));
        site.quiet.set(quiet);
        let (did, ended) = site.run();
        assert!(
            matches!(ended, Err(End::Refused(why)) if why.why == Refusal::Draft),
            "reading {quiet}"
        );
        assert_eq!(did, [""; 0], "reading {quiet}");
        assert!(!site.strict());
    }
    // The wait for the end of the turn, and the last word after it.
    for quiet in 4..6 {
        let site = Scripted::new(&format!("quiet{quiet}"));
        site.quiet.set(quiet);
        let (did, ended) = site.run();
        assert_eq!(failed(ended).0, Fault::NotIdle, "reading {quiet}");
        assert_eq!(did, ["stopping", "respawn", "resumed", "ask", "failed"]);
        assert_eq!(site.delivery.get(), quiet == 5, "reading {quiet}");
    }
}

#[test]
fn the_compaction_waits_for_the_end_of_the_turn_that_answered() {
    // A seat answers the checkpoint from inside its turn, so the request closes
    // before the turn does.
    let mut site = Scripted::new("turn");
    site.asked = Some(Box::new(|site| site.busy.set(9)));
    let (did, ended) = site.run();
    assert_eq!(
        (did.as_slice(), ended),
        (&WHOLE.map(str::to_owned)[..], Ok(String::new()))
    );

    let mut site = Scripted::new("endless");
    site.asked = Some(Box::new(|site| {
        site.busy.set(1000);
        site.pauses.set(0);
    }));
    let (did, ended) = site.run();
    let (why, detail, after) = failed(ended);
    assert_eq!((why, after), (Fault::NotIdle, After::Resumed));
    assert_eq!(detail, "a turn runs");
    assert_eq!(did, ["stopping", "respawn", "resumed", "ask", "failed"]);
    assert_eq!((1000 - site.busy.get(), site.pauses.get()), (120, 120));
    assert!(!site.delivery.get(), "no delivery begins without rest");
}

#[test]
fn a_lost_row_after_the_stop_ends_the_run_there_and_is_reported() {
    let mut site = Scripted::new("resumed");
    site.lost = vec![Phase::Resumed];
    let (did, ended) = site.run();
    assert_eq!(did, ["stopping", "respawn", "failed"], "no request went in");
    let (why, _, after) = failed(ended);
    assert_eq!((why, after), (Fault::Journal, After::Resumed));

    let mut site = Scripted::new("compacting");
    site.lost = vec![Phase::Compacting, Phase::Failed];
    let (did, ended) = site.run();
    assert_eq!(did, ["stopping", "respawn", "resumed", "ask"]);
    let (why, detail, after) = failed(ended);
    assert_eq!((why, after), (Fault::Journal, After::Resumed));
    assert!(
        detail.contains("its row 'failed' was not written"),
        "{detail}"
    );
    assert_eq!(site.held(), Some(site.proof(NEW, TEXT)), "still not proved");
}

#[test]
fn a_lost_done_row_keeps_the_proof_and_asks_for_no_other_refresh() {
    let mut site = Scripted::new("done");
    site.lost = vec![Phase::Done];
    let (did, ended) = site.run();
    assert_eq!(did, WHOLE[..6]);
    let lost = End::Unrecorded {
        why: "no space left".to_owned(),
        note: String::new(),
    };
    assert_eq!(ended, Err(lost));
    assert_ne!(site.held(), Some(site.proof(NEW, TEXT)), "it is current");
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = report(&site.seat, ended, &mut out, &mut err).expect("a report");
    let said = String::from_utf8_lossy(&err).into_owned();
    assert_eq!((code, out.is_empty()), (EXIT_FAILED, true));
    assert!(said.contains("refreshed, but the journal is incomplete"));
    assert!(!said.contains("another refresh"), "{said}");
}

#[test]
fn a_failed_proof_write_says_which_proof_stands() {
    for (disk, after) in [
        (Disk::FailsBefore, After::Resumed),
        (Disk::FailsAfter, After::Unsynced),
    ] {
        let mut site = Scripted::new("write");
        site.disk = disk;
        let (did, ended) = site.run();
        assert_eq!(did.last().map(String::as_str), Some("failed"));
        let (why, _, left) = failed(ended);
        assert_eq!((why, left), (Fault::ProofWrite, after));
        let old = site.held() == Some(site.proof(NEW, TEXT));
        assert_eq!(old, disk == Disk::FailsBefore);
    }
}

#[test]
fn what_changes_while_the_seat_saves_its_state_forbids_the_compaction() {
    let cases: [(&str, Disturb, Fault, After, bool); 3] = [
        (
            "start",
            Box::new(|site| {
                site.live.replace(Some(OTHER.to_owned()));
            }),
            Fault::Drift,
            After::Unproved,
            false,
        ),
        (
            "moved",
            Box::new(|site| {
                let other = site.root.join("other");
                std::fs::copy(&site.transcript, &other).expect("a copy");
                std::fs::rename(&other, &site.transcript).expect("another file");
            }),
            Fault::Store,
            After::Resumed,
            true,
        ),
        (
            "draft",
            Box::new(|site| site.quiet.set(0)),
            Fault::NotIdle,
            After::Resumed,
            false,
        ),
    ];
    for (tag, disturb, fault, left, delivery) in cases {
        let mut site = Scripted::new(tag);
        site.asked = Some(disturb);
        let (did, ended) = site.run();
        assert_eq!(did, ["stopping", "respawn", "resumed", "ask", "failed"]);
        let (why, _, after) = failed(ended);
        assert_eq!((why, after), (fault, left), "{tag}");
        assert_eq!(site.delivery.get(), delivery, "{tag}");
    }
}

#[test]
fn a_record_that_changes_while_the_seat_saves_its_state_forbids_the_compaction() {
    let mut site = Scripted::new("records");
    site.asked = Some(Box::new(|site| {
        let path = site.seat.dir.join("meta");
        let text = std::fs::read_to_string(&path).expect("the meta");
        let row = format!("harness_session.main={ID}");
        assert!(text.contains(&row));
        let other = "harness_session.main=22222222-2222-4222-8222-222222222222";
        std::fs::write(&path, text.replace(&row, other)).expect("a changed meta");
        site.real.set(true);
    }));
    let (did, ended) = site.run();
    assert_eq!(did, ["stopping", "respawn", "resumed", "ask", "failed"]);
    let changed = "its records changed".to_owned();
    assert_eq!(failed(ended), (Fault::Drift, changed, After::Unknown));
    assert!(!site.delivery.get(), "no command was on its way");
}

#[test]
fn what_changes_before_the_publication_leaves_the_seat_stale() {
    let sent = format!(
        "instructions_sent.main=aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:{}\n",
        "d".repeat(64)
    );
    let open = format!(
        "instructions_pending.main=aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa:{}\n",
        "d".repeat(64)
    );
    let rows =
        |rows: String| -> Disturb { Box::new(move |site| site.meta("/home/x/.claude", &rows)) };
    let cases: [(&str, Disturb, Fault); 8] = [
        (
            "p-start",
            Box::new(|site| {
                site.live.replace(Some(OTHER.to_owned()));
            }),
            Fault::Drift,
        ),
        (
            "p-gone",
            Box::new(|site| {
                site.live.replace(None);
            }),
            Fault::Drift,
        ),
        (
            "p-store",
            Box::new(|site| site.meta("/home/y/.claude", "")),
            Fault::Drift,
        ),
        (
            "p-watchdog",
            Box::new(|site| site.watched.set(false)),
            Fault::Drift,
        ),
        // A watchdog that came and went between the two looks for one.
        ("p-sent", rows(sent), Fault::Exposed),
        ("p-open", rows(open), Fault::Exposed),
        (
            "p-exposed",
            Box::new(|site| {
                let mut proof = site.held().expect("a proof");
                proof.possibly_pasted(&"e".repeat(64));
                site.write(&proof);
            }),
            Fault::Exposed,
        ),
        (
            "p-cut",
            Box::new(|site| {
                std::fs::write(&site.transcript, "{\"type\":\"user\"}\n").expect("cut");
            }),
            Fault::NoCompactionRecord,
        ),
    ];
    for (tag, disturb, fault) in cases {
        let mut site = Scripted::new(tag);
        site.compacted = Some(disturb);
        let (did, ended) = site.run();
        assert_eq!(did.last().map(String::as_str), Some("failed"), "{tag}");
        assert_eq!(failed(ended).0, fault, "{tag}");
        let held = site.held().expect("the proof stays");
        let render = crate::run::instructions_fingerprint(TEXT);
        let made = held.refreshed(&held, &render).ok();
        assert_ne!(made, Some(held), "{tag}: never published");
    }
}

#[test]
fn a_record_that_vanishes_before_the_publication_proves_nothing() {
    let site = Scripted::new("fence");
    let before = Baseline::read(ToolKind::Claude, ID, &site.transcript).expect("a baseline");
    let live = Live {
        start: NEW.to_owned(),
        proof: site.proof(NEW, TEXT),
        turns: site.seat.turns().expect("no open turn"),
        helper: None,
    };
    site.write(&live.proof);
    site.live.replace(Some(NEW.to_owned()));
    let published = publish(&site.root, &site, &live, &before);
    let (failed, in_place) = published.expect_err("no record");
    assert_eq!((failed.why, in_place), (Fault::NoCompactionRecord, false));
    assert_eq!(site.held(), Some(live.proof));
}

#[test]
fn an_idle_seat_without_a_new_record_is_no_proof() {
    let mut site = Scripted::new("norecord");
    site.records = false;
    let (why, _, after) = failed(site.run().1);
    assert_eq!((why, after), (Fault::NoCompactionRecord, After::Resumed));
}

#[test]
fn the_strict_record_goes_back_only_for_the_proven_old_start() {
    let mut site = Scripted::new("kept");
    site.restart = Restart::NotRespawned;
    let (did, ended) = site.run();
    assert_eq!(did, ["stopping", "respawn", "refused"]);
    let (why, _, after) = failed(ended);
    assert_eq!((why, after), (Fault::RespawnRefused, After::Untouched));
    assert!(!site.strict(), "as it was");

    let mut site = Scripted::new("replaced");
    site.restart = Restart::NotRespawnedAndReplaced;
    let (did, ended) = site.run();
    assert_eq!(did, ["stopping", "respawn", "resume-failed"]);
    let (why, _, after) = failed(ended);
    assert_eq!((why, after), (Fault::RespawnRefused, After::Unproved));
    assert!(
        site.strict(),
        "no later start may open a fresh conversation"
    );

    let mut site = Scripted::new("dies");
    site.restart = Restart::Dies;
    site.lost = vec![Phase::ResumeFailed];
    let (why, detail, after) = failed(site.run().1);
    assert_eq!((why, after), (Fault::StartRefused, After::Shell));
    assert!(detail.contains("its row 'resume-failed' was not written"));
    assert!(site.strict());
}

#[test]
fn a_resume_from_before_the_stop_does_not_count() {
    let mut site = Scripted::new("oldrow");
    site.restart = Restart::ResumesUnrecorded;
    let (did, ended) = site.run();
    assert_eq!(did, ["stopping", "respawn", "failed"], "no request went in");
    let (why, _, after) = failed(ended);
    assert_eq!((why, after), (Fault::NotResumed, After::Unproved));
}

#[test]
fn a_kept_tool_is_refused_in_the_words_of_its_cause() {
    for (class, why) in [
        (CauseClass::Busy, Refusal::Busy),
        (CauseClass::Lock, Refusal::Busy),
        (CauseClass::BackgroundTask, Refusal::Background),
        (CauseClass::UnknownFrame, Refusal::UnknownFrame),
        (CauseClass::Other, Refusal::Seat),
    ] {
        let refused = kept(class, "Error: ae reseat s lead");
        assert_eq!(refused.why, why);
        assert!(why == Refusal::Seat || !refused.detail.contains("reseat"));
    }
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "the fixture writes and reads its own scratch files"
)]
fn a_line_that_joined_since_stays_when_the_strict_record_goes_back() {
    let dir = std::env::temp_dir().join(format!("ae-refresh-joined-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a session directory");
    let path = crate::run::must_resume_marker(&dir, "main");
    let joined = |line: &str| {
        let held = std::fs::read(&path).unwrap_or_default();
        std::fs::write(&path, facts::with_line(&held, line)).expect("another writer");
    };
    let held = || std::fs::read(&path).expect("a record");

    std::fs::write(&path, "c0 tok\n").expect("an older line");
    let staged = Strict::stage(&dir, "main", "c1 tok").expect("room");
    joined("c2 tok");
    staged.restore(&dir).expect("it goes back");
    assert_eq!(held(), b"c0 tok\nc2 tok\n", "only this run's own line goes");

    // This run added nothing, so it takes nothing back.
    let staged = Strict::stage(&dir, "main", "c0 tok").expect("it stands already");
    joined("c3 tok");
    staged.restore(&dir).expect("it goes back");
    assert_eq!(held(), b"c0 tok\nc2 tok\nc3 tok\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_strict_record_gains_one_line_and_goes_back_byte_for_byte() {
    let dir = std::env::temp_dir().join(format!("ae-refresh-strict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a session directory");
    let path = crate::run::must_resume_marker(&dir, "main");
    let held = || std::fs::read(&path).ok();
    let stage = || Strict::stage(&dir, "main", "c1 tok");

    let staged = stage().expect("no record yet");
    assert_eq!(held().as_deref(), Some(&b"c1 tok\n"[..]));
    staged.restore(&dir).expect("it goes back");
    assert_eq!(held(), None);

    std::fs::write(&path, "c0 old").expect("a record without its line feed");
    let staged = stage().expect("it joins");
    assert_eq!(held().as_deref(), Some(&b"c0 old\nc1 tok\n"[..]));
    staged.restore(&dir).expect("it goes back");
    assert_eq!(held().as_deref(), Some(&b"c0 old"[..]));

    let cap = usize::try_from(crate::run::MUST_RESUME_CAP).expect("a small cap");
    let mut prefix = vec![b'x'; cap - b"c1 tok\n".len() - 1];
    prefix.push(b'\n');
    std::fs::write(&path, &prefix).expect("one line free");
    let exact = stage().expect("the last byte fits");
    assert_eq!(held(), Some([prefix, b"c1 tok\n".to_vec()].concat()));
    exact.put(&dir, &[]).expect("removed");
    exact.put(&dir, &[]).expect("already absent");
    std::fs::create_dir(&path).expect("a directory in its place");
    assert!(exact.put(&dir, &[]).is_err());
    std::fs::remove_dir(&path).expect("remove the directory");

    for bytes in [vec![b'x'; cap], vec![b'x'; cap + 1]] {
        std::fs::write(&path, &bytes).expect("a full record");
        assert!(stage().is_err());
        assert_eq!(held(), Some(bytes), "a refusal leaves it alone");
    }

    std::fs::remove_file(&path).expect("the record");
    let other = dir.join("other");
    std::fs::write(&other, "mine").expect("a foreign file");
    std::os::unix::fs::symlink(&other, &path).expect("a link");
    assert!(stage().is_err(), "never through a link");
    assert_eq!(std::fs::read(&other).expect("the foreign file"), b"mine");
    std::fs::remove_file(&path).expect("the link");
    std::fs::create_dir(&path).expect("a directory");
    assert!(stage().is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

fn boundary() -> String {
    format!("{{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"sessionId\":\"{ID}\"}}\n")
}

#[test]
fn the_refresh_asks_about_only_whole_new_rows_after_its_own_dispatch() {
    let site = Scripted::new("cursor");
    site.append(&boundary());
    let read = || Baseline::read(ToolKind::Claude, ID, &site.transcript).expect("a full reading");
    let before = read();
    let mut scan = before.clone();
    assert!(!recorded(&site, &before, &mut scan), "old boundary");
    site.append("{\"type\":\"user\"}\n");
    assert!(!recorded(&site, &before, &mut scan));
    assert_eq!(scan, read(), "retire the rows that were already read");
    let checkpoint = scan.clone();
    let row = boundary();
    site.append(row.trim_end());
    assert!(!recorded(&site, &before, &mut scan));
    assert_eq!(
        scan, checkpoint,
        "never pass the start of an unfinished row"
    );
    site.append("\n");
    assert!(recorded(&site, &before, &mut scan));
    assert!(holds_record(&site, &before).expect("original proof"));
}

#[test]
fn a_probe_never_spends_the_budget_of_the_full_read_twice() {
    use std::os::unix::fs::FileExt as _;
    let site = Scripted::new("total");
    let before = Baseline::read(ToolKind::Claude, ID, &site.transcript).expect("baseline");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&site.transcript)
        .expect("private store");
    let mut scan = before.clone();
    // Two sparse extents, each inside the limit. The question must decline
    // the second one because the proof still starts at the original offset.
    let gap = 33_u64 * 1024 * 1024;
    file.write_all_at(b"\n", gap).expect("first extent");
    assert!(!recorded(&site, &before, &mut scan));
    assert_eq!(
        scan,
        before
            .advanced(ToolKind::Claude, ID, &site.transcript)
            .expect("first whole row")
    );
    file.write_all_at(b"\n", 2 * gap).expect("second extent");
    file.write_all_at(boundary().as_bytes(), 2 * gap + 1)
        .expect("past the total");

    assert!(!recorded(&site, &before, &mut scan));
}

#[test]
fn a_refresh_supplies_a_live_probe_and_checks_the_file_again_after_the_watch() {
    let mut site = Scripted::new("watchwire");
    site.asked = Some(Box::new(|site| site.append(&boundary())));
    site.records = false;
    assert_eq!(failed(site.run().1).0, Fault::NoCompactionRecord);
    assert_eq!(
        site.probed.get(),
        Some(false),
        "the checkpoint predates dispatch"
    );

    let mut site = Scripted::new("watchlost");
    site.compacted = Some(Box::new(|site| {
        std::fs::write(&site.transcript, "").expect("lose the proof after the probe");
    }));
    assert_eq!(failed(site.run().1).0, Fault::NoCompactionRecord);
    assert_eq!(site.probed.get(), Some(true));
    assert_eq!(site.held(), Some(site.proof(NEW, TEXT)));
}

#[test]
fn an_unobserved_end_names_the_record_and_the_guard_but_never_publishes() {
    for (tag, reason, has_record) in [
        ("guardlost", "relaunched", true),
        ("viewer", "viewer mismatch", true),
        ("slow", "timeout", true),
        ("silent", "timeout", false),
    ] {
        let mut site = Scripted::new(tag);
        site.records = has_record;
        site.seen = Observation::unobserved(reason);
        let (did, ended) = site.run();
        let (why, detail, after) = failed(ended);
        assert!(detail.contains(reason), "{detail}");
        assert_eq!(after, After::Resumed);
        if has_record {
            assert_eq!(why, Fault::NotIdle);
            assert!(
                detail.contains("the conversation file has a new compaction record"),
                "{detail}"
            );
            assert!(detail.contains("did not see the seat at rest"), "{detail}");
            assert!(
                !detail.contains("its conversation is compacted"),
                "{detail}"
            );
        } else {
            assert_eq!(why, Fault::NoCompactionRecord);
            assert_eq!(detail, Observation::unobserved(reason).word());
        }
        assert_eq!(site.probed.get(), Some(has_record));
        assert_eq!(site.held(), Some(site.proof(NEW, TEXT)));
        assert_eq!(did.last().map(String::as_str), Some("failed"));
        assert!(site.rows().iter().all(|row| row[0] != "done"));
        assert!(
            site.rows()
                .iter()
                .any(|row| row[0] == "failed" && row[3].contains(reason))
        );
    }
}

#[test]
fn a_broken_store_keeps_the_reason_the_watch_ended_beside_the_file_error() {
    let mut site = Scripted::new("badwatch");
    site.seen = Observation::unobserved("relaunched");
    site.compacted = Some(Box::new(|site| {
        std::fs::write(&site.transcript, "").expect("cut transcript");
    }));
    let (why, detail, after) = failed(site.run().1);
    assert_eq!((why, after), (Fault::NoCompactionRecord, After::Resumed));
    assert!(
        detail.contains("relaunched") && detail.contains("replaced or cut"),
        "{detail}"
    );
    assert_eq!(site.held(), Some(site.proof(NEW, TEXT)));
    assert!(site.rows().iter().all(|row| row[0] != "done"));
}

mod left_behind_spec;
