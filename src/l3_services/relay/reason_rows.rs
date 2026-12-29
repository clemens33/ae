//! The relay's reason rows: one test per row of the frozen driver cases (P,
//! C, S, V, U, H and A8–A9; the other A rows live beside `term::admit_relay`).
//! Each reaches its arm where the arm is made, through the function that
//! classes it, and asserts the class word and the arm's own sentence.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{
    Caller, Claim, Grant, Observed, Owner, Parsed, RESULT, Reason, Said, Target, USAGE, audit_text,
    caller_refusal, carried_reason, claim, dispatcher_of, finish, origin_held, physical_session,
    prepare, recorded_session_in, refuse, reprove, run, source_ask_classed, status_head,
};
use crate::console::Console;
use crate::console::lane::Seat;
use crate::console::term::Carry;
use crate::deliver::{
    DeferHeld, Delivered, Failure, LivenessRefusal, PaneLiveness, PromptRead, Request, Shape,
    Stage, dead_pane_line, fail_next_body_write, gone, not_composed, prompt_read, prompt_refusal,
    unproven_refusal,
};
use crate::events::Event;
use crate::inventory::ServerId;
use crate::meta::Selector;
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::time::Timestamp;
use crate::tmux::{ObservedViewer, OptionReading};
use crate::tool::{Composed, ToolKind};
use crate::tracked::ReasonClass::{
    Caller as CallerClass, Delivery, HumanPrompt, Journal, Other, PaneBusy, PaneUnproven,
    TargetMissing, TargetStopped,
};
use crate::tracked::{
    self, Failed, Fault, IdentityTriple, Kept, ReasonClass, Receipt, Resolved, keep_failed,
};

const ORCH: &str = "0199c0de-0000-4890-abcd-ef0123456789";
const WORK: &str = "0199c0de-1111-4890-abcd-ef0123456789";
const SERVER: &str = "ae-rows";
const ASK: &str = "ae-20260930T060000Z-00000001";

/// One scratch state root: `sessions/orch` the orchestrator, `sessions/work`
/// the target.
struct Root(PathBuf);

impl Root {
    fn new(tag: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("ae-reason-rows-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sessions")).expect("a scratch state root");
        Self(root)
    }

    fn sessions(&self) -> PathBuf {
        self.0.join("sessions")
    }

    fn dir(&self, session: &str) -> PathBuf {
        self.sessions().join(session)
    }

    fn session(&self, session: &str, meta: &str) -> PathBuf {
        let dir = self.dir(session);
        fs::create_dir_all(&dir).expect("a session dir");
        fs::write(dir.join("meta"), meta).expect("a meta");
        dir
    }

    fn journal(&self, session: &str, lines: &str) {
        fs::write(self.dir(session).join("events.jsonl"), lines).expect("a journal");
    }

    /// The dispatcher's meta under this root: main seat `lead` in pane `%1`.
    fn orchestrator_meta(&self) -> String {
        let overlay = self.0.join("orchestrator.config");
        format!(
            "schema=2\nsession=orch\nsession_id={ORCH}\ntmux_server={SERVER}\nmeta_agent=true\n\
             local_config={}\nseat.main=lead\nmain_pane=%1\nlaunch_id.main=L1\n",
            overlay.display()
        )
    }

    /// The orchestrator session written and the grant its proof gives.
    fn orchestrator(&self) -> Grant {
        let meta = self.orchestrator_meta();
        self.session("orch", &meta);
        let caller = caller(self.dir("orch"));
        Grant {
            dispatcher: dispatcher_of(meta.as_bytes(), &caller, Some("%1")),
            caller,
            session_id: ORCH.to_owned(),
            launch: "L1".to_owned(),
        }
    }

    /// The target `work`, its meta without the rows `drop` starts, plus `extra`.
    fn work(&self, drop: &[&str], extra: &str) -> PathBuf {
        self.session("work", &work_meta(drop, extra))
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A lead pair `boss` (main) and `peer`, both stamped current, without the
/// rows `drop` starts, plus `extra`.
fn work_meta(drop: &[&str], extra: &str) -> String {
    let stamp = crate::render::CONTEXT_VERSION;
    let rows = format!(
        "schema=2\nsession=work\nsession_id={WORK}\ntmux_server={SERVER}\nlayout=lead-pair\n\
         seat.main=boss\nseat.worker.0=peer\nagent_bin.main=claude\ncontext.main={stamp}\n\
         context.worker.0={stamp}\n"
    );
    let kept: String = rows
        .lines()
        .filter(|row| !drop.iter().any(|key| row.starts_with(key)))
        .flat_map(|row| [row, "\n"])
        .collect();
    kept + extra
}

fn caller(dir: PathBuf) -> Caller {
    Caller {
        dir,
        session: "orch".to_owned(),
        actor: "lead".to_owned(),
        slot: "main".to_owned(),
    }
}

fn server(name: &str) -> ServerId {
    ServerId::Selected(Selector::Name(name.to_owned()))
}

fn observed(session: Option<&str>, agent: Option<&str>) -> Observed {
    Observed {
        viewer: ObservedViewer {
            slot: Some("main".to_owned()),
            session: session.map(str::to_owned),
            agent: agent.map(str::to_owned),
            session_uuid: OptionReading::Vacant,
            socket_path: None,
        },
        server: server(SERVER),
        pane: Some("%1".to_owned()),
    }
}

fn parsed(target: &str) -> Parsed {
    Parsed {
        target: target.to_owned(),
        owner: Owner::Attested {
            quote: "go ahead".to_owned(),
            said: None,
        },
        task: "carry this".to_owned(),
        context: None,
    }
}

fn bound(target: &str, id: &str) -> Parsed {
    Parsed {
        owner: Owner::Bound(id.to_owned()),
        ..parsed(target)
    }
}

fn is(reason: &Reason, class: ReasonClass, text: &str) {
    assert_eq!((reason.class, reason.text.as_str()), (class, text));
}

fn starts(reason: &Reason, class: ReasonClass, head: &str) {
    assert_eq!(reason.class, class, "{reason:?}");
    assert!(reason.text.starts_with(head), "{reason:?}");
}

/// What a caller proof of `observed` with helper dir `dir` refuses.
fn unproven(dir: &Path, observed: Option<&Observed>) -> Reason {
    caller_refusal(Grant::of_observed(dir, observed).expect_err("an unproven caller"))
}

/// What `prepare` refuses for `parsed` under `grant`.
fn refused(grant: &Grant, parsed: &Parsed) -> Reason {
    match prepare(grant, parsed, Timestamp::now(), 7) {
        Err(reason) => reason,
        Ok(_) => panic!("{} was prepared", parsed.target),
    }
}

/// What `prepare` refuses for a dispatcher proof `proof` of a sound session.
fn undispatched(root: &Root, proof: Result<(), &'static str>) -> Reason {
    let mut grant = root.orchestrator();
    root.work(&[], "");
    grant.dispatcher = proof;
    refused(&grant, &parsed("work:boss"))
}

// ---- P: before the claim ---------------------------------------------------

#[test]
fn p01_no_reading_of_the_caller_pane_is_caller() {
    let root = Root::new("p01");
    is(
        &unproven(&root.dir("orch"), None),
        CallerClass,
        "caller pane could not be verified",
    );
}

#[test]
fn p02_a_pane_without_an_identity_is_caller() {
    let root = Root::new("p02");
    let seen = observed(None, Some("lead"));
    is(
        &unproven(&root.dir("orch"), Some(&seen)),
        CallerClass,
        "caller pane has no verified ae identity",
    );
}

#[test]
fn p03_an_invalid_identity_is_caller() {
    let root = Root::new("p03");
    let seen = observed(Some("orch"), Some("a b"));
    is(
        &unproven(&root.dir("orch"), Some(&seen)),
        CallerClass,
        "caller pane has an invalid ae identity",
    );
}

#[test]
fn p04_a_pane_with_no_session_is_caller() {
    let root = Root::new("p04");
    let seen = observed(Some("a b"), Some("lead"));
    let why =
        physical_session(&root.dir("orch"), &seen.viewer, &seen.server).expect_err("no session");
    is(&caller_refusal(why), CallerClass, "caller has no session");
}

#[test]
fn p05_no_sessions_directory_is_caller() {
    let seen = observed(Some("orch"), Some("lead"));
    is(
        &unproven(Path::new("/"), Some(&seen)),
        CallerClass,
        "caller session directory could not be resolved",
    );
}

#[test]
fn p06_an_unreadable_caller_meta_is_caller() {
    let root = Root::new("p06");
    let seen = observed(Some("orch"), Some("lead"));
    is(
        &unproven(&root.dir("orch"), Some(&seen)),
        CallerClass,
        "caller session meta could not be read",
    );
}

#[test]
fn p07_a_meta_of_another_session_is_caller() {
    let root = Root::new("p07");
    root.session("orch", "session=other\n");
    let seen = observed(Some("orch"), Some("lead"));
    is(
        &unproven(&root.dir("orch"), Some(&seen)),
        CallerClass,
        "caller session meta does not match its pane",
    );
}

#[test]
fn p08_a_meta_with_no_server_is_caller() {
    let root = Root::new("p08");
    root.session("orch", "session=orch\n");
    let seen = observed(Some("orch"), Some("lead"));
    is(
        &unproven(&root.dir("orch"), Some(&seen)),
        CallerClass,
        "caller session is not the recorded one",
    );
}

fn socket_of(server: &ServerId) -> Option<String> {
    match server {
        ServerId::Selected(Selector::Name(name)) => Some(format!("/tmp/tmux-rows/{name}")),
        _ => None,
    }
}

#[test]
fn p09_another_server_than_the_recorded_one_is_caller() {
    let root = Root::new("p09");
    root.session("orch", &format!("session=orch\ntmux_server={SERVER}\n"));
    let mut sockets = crate::fleet_read::SocketPaths::asking(socket_of);
    let why = recorded_session_in(&root.sessions(), "orch", &server("other"), &mut sockets)
        .expect_err("another server");
    is(
        &caller_refusal(why),
        CallerClass,
        "caller session is not the recorded server",
    );
    let mut sockets = crate::fleet_read::SocketPaths::asking(socket_of);
    assert!(recorded_session_in(&root.sessions(), "orch", &server(SERVER), &mut sockets).is_ok());
}

#[test]
fn p10_a_meta_that_is_not_utf8_is_caller() {
    let root = Root::new("p10");
    let proof = dispatcher_of(b"\xff\n", &caller(root.dir("orch")), Some("%1"));
    is(
        &undispatched(&root, proof),
        CallerClass,
        "caller session meta is not valid UTF-8",
    );
}

#[test]
fn p11_a_session_that_is_no_orchestrator_is_caller() {
    let root = Root::new("p11");
    let meta = root.orchestrator_meta().replace("meta_agent=true\n", "");
    let proof = dispatcher_of(meta.as_bytes(), &caller(root.dir("orch")), Some("%1"));
    is(
        &undispatched(&root, proof),
        CallerClass,
        "caller session is not an orchestrator",
    );
}

#[test]
fn p12_a_role_without_the_seat_overlay_is_caller() {
    let root = Root::new("p12");
    let meta: String = root
        .orchestrator_meta()
        .lines()
        .filter(|row| !row.starts_with("local_config="))
        .flat_map(|row| [row, "\n"])
        .collect();
    let proof = dispatcher_of(meta.as_bytes(), &caller(root.dir("orch")), Some("%1"));
    is(
        &undispatched(&root, proof),
        CallerClass,
        "caller session claims the orchestrator role without the seat overlay",
    );
}

#[test]
fn p13_a_seat_that_is_not_main_is_caller() {
    let root = Root::new("p13");
    let seat = Caller {
        slot: "worker.0".to_owned(),
        ..caller(root.dir("orch"))
    };
    let proof = dispatcher_of(root.orchestrator_meta().as_bytes(), &seat, Some("%1"));
    is(
        &undispatched(&root, proof),
        CallerClass,
        "caller is not the orchestrator's main seat",
    );
}

#[test]
fn p14_another_pane_than_the_main_pane_is_caller() {
    let root = Root::new("p14");
    let meta = root.orchestrator_meta();
    let proof = dispatcher_of(meta.as_bytes(), &caller(root.dir("orch")), Some("%9"));
    is(
        &undispatched(&root, proof),
        CallerClass,
        "caller pane is not the orchestrator's recorded main pane",
    );
}

#[test]
fn p15_another_agent_than_the_recorded_main_is_caller() {
    let root = Root::new("p15");
    let other = Caller {
        actor: "boss".to_owned(),
        ..caller(root.dir("orch"))
    };
    let proof = dispatcher_of(root.orchestrator_meta().as_bytes(), &other, Some("%1"));
    is(
        &undispatched(&root, proof),
        CallerClass,
        "caller is not the agent the orchestrator records as main",
    );
}

#[test]
fn p16_a_main_seat_with_no_launch_id_is_caller() {
    let root = Root::new("p16");
    let meta = root.orchestrator_meta().replace("launch_id.main=L1\n", "");
    let proof = dispatcher_of(meta.as_bytes(), &caller(root.dir("orch")), Some("%1"));
    is(
        &undispatched(&root, proof),
        CallerClass,
        "the orchestrator's main seat records no usable launch id",
    );
}

#[test]
fn p17_no_state_root_is_caller() {
    let root = Root::new("p17");
    let rootless = caller(PathBuf::from("orch"));
    let proof = dispatcher_of(root.orchestrator_meta().as_bytes(), &rootless, Some("%1"));
    is(
        &undispatched(&root, proof),
        CallerClass,
        "the session root could not be resolved",
    );
}

#[test]
fn p18_a_caller_without_a_session_id_is_caller() {
    let root = Root::new("p18");
    let mut grant = root.orchestrator();
    root.work(&[], "");
    grant.session_id = String::new();
    is(
        &refused(&grant, &parsed("work:boss")),
        CallerClass,
        "caller session records no usable session id",
    );
}

/// `prepare` admits `parsed` under `grant`: every proof before the claim holds.
fn admits(grant: &Grant, parsed: &Parsed, why: &str) {
    if let Err(reason) = prepare(grant, parsed, Timestamp::now(), 7) {
        panic!("{why}: {reason:?}");
    }
}

#[test]
fn p19_a_seat_prompt_of_any_age_holds_no_relay() {
    for (tag, file) in [("p19a", "[ae]\nx=1\n"), ("p19b", ""), ("p19c", "[prompt")] {
        let root = Root::new(tag);
        let grant = root.orchestrator();
        root.work(&[], "");
        fs::write(root.0.join("orchestrator.config"), file).expect("a seat file");
        admits(&grant, &parsed("work:boss"), file);
    }
}

/// What `prepare` refuses for target `raw` with the target meta `work`.
fn targeted(tag: &str, work: Option<(&[&str], &str)>, raw: &str) -> Reason {
    let root = Root::new(tag);
    let grant = root.orchestrator();
    if let Some((drop, extra)) = work {
        root.work(drop, extra);
    }
    refused(&grant, &parsed(raw))
}

#[test]
fn p20_a_target_of_three_parts_is_target_missing() {
    is(
        &targeted("p20", Some((&[], "")), "work:boss:x"),
        TargetMissing,
        "target must be session or session:agent",
    );
}

#[test]
fn p21_an_invalid_session_name_is_target_missing() {
    is(
        &targeted("p21", Some((&[], "")), "@work"),
        TargetMissing,
        "target session name is invalid",
    );
}

#[test]
fn p22_the_caller_session_is_target_missing() {
    is(
        &targeted("p22", Some((&[], "")), "orch"),
        TargetMissing,
        "target is the caller session",
    );
}

#[test]
fn p23_an_invalid_agent_name_is_target_missing() {
    is(
        &targeted("p23", Some((&[], "")), "work:a b"),
        TargetMissing,
        "target agent name is invalid",
    );
}

#[test]
fn p24_an_unreadable_target_meta_is_target_missing_at_both_sites() {
    let text = "target session 'work' meta could not be read";
    is(&targeted("p24a", None, "work"), TargetMissing, text);
    is(&targeted("p24b", None, "work:boss"), TargetMissing, text);
}

#[test]
fn p25_a_target_meta_of_another_session_is_target_missing() {
    is(
        &targeted("p25", Some((&["session="], "session=other\n")), "work"),
        TargetMissing,
        "target session 'work' meta does not match",
    );
}

#[test]
fn p26_a_main_without_an_agent_name_is_target_missing() {
    is(
        &targeted("p26", Some((&["seat.main="], "seat.main=a b\n")), "work"),
        TargetMissing,
        "target session 'work' has no unique main agent",
    );
}

#[test]
fn p27_no_main_agent_is_target_missing() {
    is(
        &targeted("p27", Some((&["seat.main="], "")), "work"),
        TargetMissing,
        "target session 'work' has no main agent",
    );
}

#[test]
fn p28_no_sessions_directory_for_the_target_is_target_missing() {
    let root = Root::new("p28");
    let mut grant = root.orchestrator();
    grant.caller.dir = PathBuf::from("/");
    is(
        &refused(&grant, &parsed("work:boss")),
        TargetMissing,
        "target session could not be resolved",
    );
}

#[test]
fn p29_a_target_without_a_session_id_is_target_missing() {
    is(
        &targeted("p29", Some((&["session_id="], "")), "work:boss"),
        TargetMissing,
        "target session 'work' records no usable session id",
    );
}

#[test]
fn p30_a_target_without_a_lead_pair_is_target_missing() {
    is(
        &targeted("p30", Some((&["seat.main="], "")), "work:peer"),
        TargetMissing,
        "target session 'work' has no lead pair (the meta names no single main seat)",
    );
}

#[test]
fn p31_a_seat_outside_the_lead_pair_is_target_missing() {
    is(
        &targeted("p31", Some((&[], "")), "work:nobody"),
        TargetMissing,
        "target must be a lead-pair seat (boss, peer)",
    );
}

#[test]
fn p32_a_context_row_of_any_shape_holds_no_relay() {
    for (seat, slot) in [("work:boss", "main"), ("work:peer", "worker.0")] {
        for value in [None, Some(""), Some("0"), Some("bogus"), Some("4294967296")] {
            let root = Root::new("p32");
            let grant = root.orchestrator();
            let key = format!("context.{slot}=");
            let row = value.map_or_else(String::new, |value| format!("{key}{value}\n"));
            root.work(&[&key], &row);
            admits(&grant, &parsed(seat), &format!("{seat} with {row:?}"));
        }
    }
}

#[test]
fn p33_an_ask_over_the_relay_limit_is_other() {
    let root = Root::new("p33");
    let grant = root.orchestrator();
    root.work(&[], "");
    let long = Parsed {
        task: "x".repeat(9000),
        ..parsed("work:boss")
    };
    let why = refused(&grant, &long);
    starts(&why, Other, "the relayed ask frames to ");
    assert!(
        why.text.ends_with(" B; the relay limit is 8192 B"),
        "{why:?}"
    );
}

#[test]
fn p33_the_relay_limit_is_inclusive() {
    const LIMIT: usize = 8192;
    let root = Root::new("p33b");
    let grant = root.orchestrator();
    root.work(&[], "");
    let task = |len: usize| Parsed {
        task: "x".repeat(len),
        ..parsed("work:boss")
    };
    // One probe past the limit tells the fixed bytes of the frame around the
    // task: the frame grows by one byte for each task byte.
    let probe = refused(&grant, &task(9000));
    let framed: usize = probe
        .text
        .strip_prefix("the relayed ask frames to ")
        .and_then(|rest| rest.split(' ').next())
        .and_then(|bytes| bytes.parse().ok())
        .expect("the sentence names the framed size");
    let fixed = framed - 9000;
    assert!(
        prepare(&grant, &task(LIMIT - fixed), Timestamp::now(), 7).is_ok(),
        "an ask that frames to exactly the limit is sent"
    );
    assert_eq!(
        refused(&grant, &task(LIMIT - fixed + 1)).text,
        format!(
            "the relayed ask frames to {} B; the relay limit is {LIMIT} B",
            LIMIT + 1
        ),
        "one byte over is refused with its own size"
    );
}

/// What `prepare` refuses for a bound relay of `ASK` over the orchestrator
/// journal `journal`.
fn owned(tag: &str, journal: &str) -> Reason {
    let root = Root::new(tag);
    let grant = root.orchestrator();
    root.work(&[], "");
    root.journal("orch", journal);
    refused(&grant, &bound("work:boss", ASK))
}

#[test]
fn p34_no_single_opening_of_the_owner_ask_is_other() {
    is(
        &owned("p34", ""),
        Other,
        &format!("{ASK} is not exactly one ask opening in this session"),
    );
}

#[test]
fn p35_an_ask_the_owner_did_not_open_is_other() {
    let line = format!(
        "{{\"ts\":\"2026-09-30T06:00:00Z\",\"actor\":\"boss\",\"action\":\"ask\",\
         \"target\":\"lead\",\"ref\":\"{ASK}\",\"summary\":\"q\"}}\n"
    );
    is(
        &owned("p35", &line),
        Other,
        &format!("{ASK} is not an ask the owner opened in this session"),
    );
}

#[test]
fn p36_an_owner_ask_whose_text_is_not_whole_is_journal() {
    let line = format!(
        "{{\"ts\":\"2026-09-30T06:00:00Z\",\"actor\":\"console:local\",\"action\":\"ask\",\
         \"target\":\"lead\",\"ref\":\"{ASK}\",\"target_session_id\":\"{ORCH}\",\
         \"summary\":\"q\"}}\n"
    );
    starts(
        &owned("p36", &line),
        Journal,
        &format!("the text of {ASK} cannot be read whole ("),
    );
}

#[test]
fn p37_an_orchestrator_journal_that_does_not_read_is_journal() {
    is(
        &owned("p37", "{\"ts\""),
        Journal,
        "its own journal: the journal ends in a partial record",
    );
}

fn run_argv(argv: &[&str]) -> (u8, String) {
    let root = Root::new(&format!("argv-{}", argv.join("-")));
    let tail: Vec<String> = argv.iter().map(|word| (*word).to_owned()).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &root.dir("orch"),
        &tail,
        || None,
        Timestamp::now(),
        7,
        &mut out,
        &mut err,
    )
    .expect("the relay ran");
    assert!(out.is_empty());
    (code, String::from_utf8_lossy(&err).into_owned())
}

#[test]
fn p38_an_argv_refusal_is_usage() {
    let (code, err) = run_argv(&["work:boss"]);
    assert_eq!(code, EXIT_USAGE);
    let (refusal, usage) = err.split_once('\n').expect("a refusal line");
    assert!(
        refusal.starts_with("ae: relay REFUSED — usage: ")
            && refusal.ends_with(". Nothing was sent."),
        "{refusal}"
    );
    assert_eq!(usage, USAGE);
}

#[test]
fn p39_an_unknown_flag_prints_the_usage_and_no_class() {
    let (code, err) = run_argv(&["--bogus"]);
    assert_eq!((code, err.as_str()), (EXIT_USAGE, USAGE));
}

#[test]
fn p40_a_held_origin_admission_is_held() {
    let root = Root::new("p40");
    let dir = root.session("orch", "session=orch\n");
    let _held = crate::store::open(&dir)
        .console_admission_now()
        .expect("the admission");
    let why = crate::store::open(&dir)
        .console_admission_now()
        .expect_err("a held admission");
    is(
        &origin_held(&why),
        ReasonClass::Held,
        "the orchestrator's chat admission is held (a seat move or a send is in flight)",
    );
}

#[test]
fn p41_an_origin_admission_lock_that_is_not_free_is_other() {
    let root = Root::new("p41");
    let dir = root.session("orch", "session=orch\n");
    fs::create_dir_all(dir.join(".console-admission.lock")).expect("a lock node");
    let why = crate::store::open(&dir)
        .console_admission_now()
        .expect_err("no lock file");
    let reason = origin_held(&why);
    starts(
        &reason,
        Other,
        "the orchestrator's chat admission lock is not free (",
    );
    assert_eq!(
        reason.text,
        format!("the orchestrator's chat admission lock is not free ({why})")
    );
}

// ---- C: the claim ----------------------------------------------------------

/// The claim of a prepared relay to `work:boss`, after `before` runs on the
/// root with the request id.
fn claimed(tag: &str, before: impl FnOnce(&Root, &str)) -> Result<(), Reason> {
    let root = Root::new(tag);
    let grant = root.orchestrator();
    root.work(&[], "");
    let parsed = parsed("work:boss");
    let now = Timestamp::now();
    let Ok(prepared) = prepare(&grant, &parsed, now, 7) else {
        panic!("a sound relay was not prepared");
    };
    before(&root, prepared.carry.id());
    claim(&grant, &prepared, &parsed, now)
}

#[test]
fn c0_a_sound_claim_is_made() {
    assert_eq!(claimed("c0", |_, _| {}), Ok(()));
}

#[test]
fn c1_an_id_already_claimed_is_other() {
    let mut id = String::new();
    let why = claimed("c1", |root, request| {
        id = request.to_owned();
        root.journal(
            "orch",
            &format!(
                "{{\"ts\":\"2026-09-30T06:00:00Z\",\"actor\":\"lead\",\
                 \"action\":\"relay-attempt\",\"target\":\"work:boss\",\"ref\":\"{request}\"}}\n"
            ),
        );
    })
    .expect_err("a second claim");
    is(&why, Other, &format!("{id} is already claimed"));
}

#[test]
fn c2_a_body_that_cannot_be_stored_is_journal() {
    let why = claimed("c2", |root, _| {
        fs::write(root.dir("orch").join("messages"), "").expect("a file in the way");
    })
    .expect_err("no messages directory");
    starts(&why, Journal, "could not create ");
}

#[test]
fn c2b_a_body_that_fails_to_write_is_journal_with_the_sentence_the_store_wrote() {
    let mut messages = PathBuf::new();
    let why = claimed("c2b", |root, _| {
        messages = root.dir("orch").join("messages");
        fail_next_body_write(io::Error::other("disk full"));
    })
    .expect_err("the write failed");
    starts(
        &why,
        Journal,
        &format!("could not write {}/", messages.display()),
    );
    assert!(why.text.ends_with(" (disk full)"), "{}", why.text);
}

#[test]
fn c3_a_caller_journal_that_does_not_read_is_journal() {
    let why =
        claimed("c3", |root, _| root.journal("orch", "{\"ts\"")).expect_err("a partial journal");
    is(&why, Journal, "the journal ends in a partial record");
}

// ---- S, and the close the post-claim path ends with -------------------------

/// What one relay close printed and recorded.
struct Closed {
    code: u8,
    out: String,
    /// The `reason` member of the one `relay-result` the close appended.
    recorded: Option<String>,
    summary: Option<String>,
}

/// The relay's close of `receipt` and `reason` in a fresh caller.
fn close(tag: &str, receipt: Receipt, reason: Option<&Reason>) -> Closed {
    let root = Root::new(tag);
    let dir = root.session("orch", "session=orch\n");
    let target = Target {
        session: "work".to_owned(),
        display: "work:boss".to_owned(),
    };
    let seat = Seat {
        slot: "main".to_owned(),
        name: "boss".to_owned(),
        profile: None,
    };
    let said = Said {
        target: &target,
        seat: &seat,
        id: ASK,
        text: "carry this",
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = finish(
        &caller(dir.clone()),
        &said,
        (receipt, "absent"),
        reason,
        &mut out,
        &mut err,
    )
    .expect("the close ran");
    assert!(err.is_empty(), "{}", String::from_utf8_lossy(&err));
    let journal = fs::read_to_string(dir.join("events.jsonl")).expect("the caller journal");
    let mut results = journal
        .lines()
        .map(|line| Event::parse_line(line).expect("a record"))
        .filter(|event| event.action == RESULT);
    let result = results.next().expect("one relay-result");
    assert!(results.next().is_none());
    Closed {
        code,
        out: String::from_utf8_lossy(&out).into_owned(),
        recorded: result.reason,
        summary: result.summary,
    }
}

#[test]
fn s1_a_not_delivered_close_records_the_member_it_prints_last() {
    let reason = Reason::new(ReasonClass::Held, "the lock is held\nby a send");
    let closed = close("s1", Receipt::NotDelivered, Some(&reason));
    let member = "held: the lock is held by a send";
    assert_eq!(
        closed.out,
        format!("{ASK}\noutcome: not-delivered\nrequest: absent\nreason: {member}\n")
    );
    assert_eq!(closed.recorded.as_deref(), Some(member));
    assert_eq!(
        closed.summary.as_deref(),
        Some("not-delivered; request absent")
    );
    assert_eq!(closed.code, EXIT_FAILED);
}

fn status_of(reason: Option<&str>) -> String {
    let claim = Claim {
        target_session: "work".to_owned(),
        target_uuid: WORK.to_owned(),
        target_slot: "main".to_owned(),
        text: "carry this".to_owned(),
        outcome: Some(Receipt::NotDelivered.word()),
        reason: reason.map(str::to_owned),
    };
    let now = Timestamp::now();
    let mut out = Vec::new();
    let outcome = status_head(ASK, &claim, "absent", now, &mut out).expect("the head");
    assert_eq!(outcome, "not-delivered");
    let out = String::from_utf8_lossy(&out).into_owned();
    let read = format!("read: {now}\n");
    let head = format!("{ASK}\noutcome: not-delivered\nrequest: absent\n");
    let middle = out
        .strip_prefix(&head)
        .and_then(|rest| rest.strip_suffix(&read))
        .unwrap_or_else(|| panic!("{out}"));
    middle.to_owned()
}

#[test]
fn s2_status_prints_the_recorded_member_between_request_and_read() {
    assert_eq!(
        status_of(Some("held: the lock is held")),
        "reason: held: the lock is held\n"
    );
}

#[test]
fn s3_status_prints_no_reason_line_for_no_member_or_an_empty_one() {
    assert_eq!(status_of(None), "");
    assert_eq!(status_of(Some("")), "");
}

#[test]
fn s4_status_flattens_controls_and_never_cuts_again() {
    assert_eq!(
        status_of(Some("other: a\nb\r\nc\u{1}d")),
        "reason: other: a b  c d\n"
    );
    for length in [600, 601, 700] {
        let member = format!("other: {}", "x".repeat(length - 7));
        assert_eq!(status_of(Some(&member)), format!("reason: {member}\n"));
    }
}

// ---- V and U: the carry's failure ------------------------------------------

/// A request the relay's carry makes of `work:boss`, as `shape`, handed to `read`.
fn with_request<R>(shape: Shape, read: impl FnOnce(&Request<'_>) -> R) -> R {
    let (dir, server) = (Path::new("/s"), ServerId::Ambient);
    read(&Request {
        dir,
        server: &server,
        pane: "%1",
        logged_target: "work:boss",
        target_session: "work",
        pane_slot: "main",
        own_session: "orch",
        action: "ask",
        reference: ASK,
        actor: "lead",
        body: "carry this",
        shape,
        defer: Duration::ZERO,
        composed: Composed::NONE,
    })
}

/// A delivery that failed: the failure it returned, what the carry's own tee
/// ([`keep_failed`]) kept of its group, and what reached the carry's stderr.
struct Wrote {
    failure: Failure,
    failed: Failed,
    written: String,
}

/// `write`, a delivery's own diagnostic writer, run inside the carry's tee.
fn wrote(write: impl FnOnce(&mut Kept<'_, Vec<u8>>) -> io::Result<Failure>) -> Wrote {
    let (mut stderr, mut slot) = (Vec::new(), None);
    let delivery = keep_failed(Some(&mut slot), &mut stderr, |err| {
        write(err).map(Err::<(), Failure>)
    })
    .expect("the writer ran");
    let Err(failure) = delivery else {
        panic!("a failure was expected");
    };
    Wrote {
        failure,
        failed: slot.expect("the tee kept the failure"),
        written: String::from_utf8_lossy(&stderr).into_owned(),
    }
}

/// A delivery whose writer needs a live pane to run: the class it names is the
/// claim under test, the group is whatever the delivery wrote.
fn opaque(failure: Failure) -> Wrote {
    wrote(|err| {
        writeln!(err, "ae: the delivery wrote this group")?;
        Ok(failure)
    })
}

/// The relay's close after `wrote`'s carry failed: the receipt its own carry
/// earns, the reason its typed failure gives and the close of both. The group
/// the tee kept is what the carry wrote, whole.
fn after(tag: &str, wrote: Wrote) -> (Receipt, Option<Reason>, Closed) {
    assert_eq!(wrote.failed.said, wrote.written, "the tee kept the group");
    let delivery: Result<Delivered, Failure> = Err(wrote.failure);
    let receipt = Receipt::of(&delivery, false);
    let reason = carried_reason(receipt, Some(&wrote.failed), &wrote.written);
    let closed = close(tag, receipt, reason.as_ref());
    (receipt, reason, closed)
}

/// `wrote` closes not-delivered with `class` and its group as the sentence,
/// printed last and recorded the same.
fn fails(tag: &str, wrote: Wrote, class: ReasonClass) -> Reason {
    let group = wrote.written.clone();
    let (receipt, reason, closed) = after(tag, wrote);
    assert_eq!(receipt, Receipt::NotDelivered);
    let reason = reason.expect("a reason");
    is(&reason, class, group.trim_end_matches('\n'));
    let member = reason.member();
    assert!(
        closed.out.ends_with(&format!("\nreason: {member}\n")),
        "{}",
        closed.out
    );
    assert_eq!(closed.recorded, Some(member));
    reason
}

fn body() -> String {
    "/s/messages/ae-1.ask.txt".to_owned()
}

#[test]
fn v01_a_dead_pane_is_target_stopped() {
    let dead = wrote(|err| {
        with_request(Shape::Send, |request| {
            writeln!(err, "{}", dead_pane_line(request))
        })?;
        Ok(Failure::DeadPane)
    });
    let reason = fails("v01", dead, TargetStopped);
    assert!(reason.text.contains("target pane is a shell"), "{reason:?}");
}

#[test]
fn v02_an_unproven_pane_is_pane_unproven() {
    let unproven = wrote(|err| {
        with_request(Shape::Launch, |request| {
            unproven_refusal(request, &body(), err)
        })
    });
    let reason = fails("v02", unproven, PaneUnproven);
    assert!(
        reason.text.contains("could not be proven a live agent"),
        "{reason:?}"
    );
}

#[test]
fn v03_storage_is_delivery() {
    fails("v03", opaque(Failure::Storage), Delivery);
}

#[test]
fn v04_lock_is_delivery() {
    fails("v04", opaque(Failure::Lock), Delivery);
}

#[test]
fn v05_a_refused_notice_is_delivery() {
    let failure = Failure::NoticeRefused { body_file: body() };
    fails("v05", opaque(failure), Delivery);
}

#[test]
fn v06_not_composed_is_delivery_with_or_without_a_blocker() {
    for (tag, blocker, said) in [
        (
            "v06a",
            Some("the trust dialog"),
            "the trust dialog was open",
        ),
        ("v06b", None, "left its composed input box"),
    ] {
        let refused = wrote(|err| {
            with_request(Shape::Launch, |request| {
                not_composed(request, &body(), blocker, err)
            })
        });
        let reason = fails(tag, refused, Delivery);
        assert!(reason.text.contains(said), "{reason:?}");
        assert_eq!(reason.text.contains("trust dialog"), blocker.is_some());
    }
}

/// What the prompt read `read` makes a carry refuse, and the hold it names.
fn refused_by(read: &PromptRead, escaped: bool, held: DeferHeld) -> Wrote {
    let refused = wrote(|err| {
        with_request(Shape::Send, |request| {
            let refused = prompt_refusal(request, escaped, read, "", err)?;
            Ok(Failure::Abandoned {
                held: refused.expect("the read refuses"),
            })
        })
    });
    assert!(
        matches!(&refused.failure, Failure::Abandoned { held: named } if *named == held),
        "{:?}",
        refused.failure
    );
    refused
}

/// The prompt the production reader draws from a real Grok login frame.
fn drawn() -> PromptRead {
    let frame = include_str!("../../../tests/fixtures/dialogseat/grok-1.0.92-login-120x40.txt");
    let read = prompt_read(Some(ToolKind::Grok), Some(frame));
    assert!(matches!(read, PromptRead::Drawn(_)), "{read:?}");
    read
}

#[test]
fn v07_a_human_prompt_is_human_prompt() {
    let read = refused_by(&drawn(), false, DeferHeld::HumanPrompt);
    fails("v07", read, HumanPrompt);
}

#[test]
fn v08_an_escaped_prompt_is_human_prompt() {
    let read = refused_by(&drawn(), true, DeferHeld::EscapedPrompt);
    fails("v08", read, HumanPrompt);
}

/// A hold the quiet gate names after it read a pane.
fn abandoned(tag: &str, held: DeferHeld, class: ReasonClass) {
    fails(tag, opaque(Failure::Abandoned { held }), class);
}

#[test]
fn v09_an_occupied_composer_is_pane_busy() {
    abandoned("v09", DeferHeld::ComposerOccupied, PaneBusy);
}

#[test]
fn v10_an_unreadable_composer_is_pane_busy() {
    let held = DeferHeld::ComposerUnreadable;
    let read = refused_by(&PromptRead::Unreadable, false, held);
    let reason = fails("v10", read, PaneBusy);
    assert!(reason.text.contains("composer unreadable"), "{reason:?}");
}

#[test]
fn v11_a_viewed_pane_is_pane_busy() {
    abandoned("v11", DeferHeld::Viewed, PaneBusy);
}

#[test]
fn v12_occupied_and_viewed_is_pane_busy() {
    abandoned("v12", DeferHeld::OccupiedAndViewed, PaneBusy);
}

#[test]
fn v13_unreadable_and_viewed_is_pane_busy() {
    abandoned("v13", DeferHeld::UnreadableAndViewed, PaneBusy);
}

#[test]
fn v14_a_codex_service_wait_is_pane_busy() {
    let held = DeferHeld::CodexServiceWait;
    let read = refused_by(&PromptRead::CodexServiceWait, false, held);
    fails("v14", read, PaneBusy);
}

#[test]
fn v15_an_escaped_service_wait_is_pane_busy() {
    let held = DeferHeld::EscapedServiceWait;
    let read = refused_by(&PromptRead::CodexServiceWait, true, held);
    fails("v15", read, PaneBusy);
}

#[test]
fn v16_escaped_and_unreadable_is_pane_busy() {
    let held = DeferHeld::EscapedUnreadable;
    let read = refused_by(&PromptRead::Unreadable, true, held);
    fails("v16", read, PaneBusy);
}

#[test]
fn v17_dictating_is_pane_busy() {
    abandoned("v17", DeferHeld::Dictating, PaneBusy);
}

#[test]
fn v18_an_unreadable_voice_state_is_pane_busy() {
    abandoned("v18", DeferHeld::VoiceUnreadable, PaneBusy);
}

#[test]
fn v19_a_running_turn_is_pane_busy() {
    abandoned("v19", DeferHeld::TurnRunning, PaneBusy);
}

#[test]
fn v20_a_refusal_at_every_stage_is_pane_busy() {
    for (tag, stage) in [
        ("v20a", Stage::BeforeInput),
        ("v20b", Stage::Pasted),
        ("v20c", Stage::Entered),
    ] {
        let failure = Failure::Refused {
            body_file: body(),
            stage,
        };
        fails(tag, opaque(failure), PaneBusy);
    }
}

/// A pane gone, read as `refusal`, at `stage`: the line the delivery wrote
/// and the failure it names.
fn gone_at(refusal: LivenessRefusal, stage: Stage) -> Wrote {
    wrote(|err| {
        with_request(Shape::Send, |request| {
            gone(request, refusal, stage, &body(), err)
        })
    })
}

#[test]
fn v21_a_pane_gone_before_enter_is_delivery_and_keeps_stage_and_liveness() {
    let seen = [
        (
            LivenessRefusal::Dead,
            PaneLiveness::Dead,
            "target pane is a shell",
        ),
        (
            LivenessRefusal::Unproven,
            PaneLiveness::Unproven,
            "could not be proven a live agent",
        ),
    ];
    for (at, stage) in [Stage::BeforeInput, Stage::Pasted].into_iter().enumerate() {
        for (of, (refusal, liveness, said)) in seen.into_iter().enumerate() {
            let parted = gone_at(refusal, stage);
            assert!(
                matches!(
                    &parted.failure,
                    Failure::Gone { stage: at_stage, liveness: read, .. }
                        if *at_stage == stage && *read == liveness
                ),
                "{:?}",
                parted.failure
            );
            let reason = fails(&format!("v21-{at}-{of}"), parted, Delivery);
            assert!(
                reason.text.contains(said) && reason.text.contains(stage.clause()),
                "{reason:?}"
            );
        }
    }
}

#[test]
fn v21b_a_pane_alive_before_enter_is_delivery_and_keeps_stage() {
    for (at, stage) in [Stage::BeforeInput, Stage::Pasted].into_iter().enumerate() {
        let failure = Failure::Gone {
            body_file: body(),
            stage,
            liveness: PaneLiveness::Alive,
        };
        fails(&format!("v21b-{at}"), opaque(failure), Delivery);
    }
}

#[test]
fn v22_an_unconfirmed_notice_is_delivery() {
    let failure = Failure::Unconfirmed {
        body_file: body(),
        framed: "framed".to_owned(),
        notice: true,
    };
    fails("v22", opaque(failure), Delivery);
}

#[test]
fn v23_a_not_delivered_carry_with_no_failure_is_delivery() {
    let said = "ae: the ask could not be recorded\n";
    let reason = carried_reason(Receipt::NotDelivered, None, said).expect("a reason");
    is(&reason, Delivery, "ae: the ask could not be recorded");
    let closed = close("v23", Receipt::NotDelivered, Some(&reason));
    assert_eq!(
        closed.recorded.as_deref(),
        Some("delivery: ae: the ask could not be recorded")
    );
}

/// `reached` wrote its group and reached the pane: its own receipt is
/// uncertain, and even a not-delivered receipt word beside it gives no reason
/// line or member.
fn reached(tag: &str, got: Wrote) {
    let Wrote {
        failure,
        failed,
        written,
    } = got;
    let delivery: Result<Delivered, Failure> = Err(failure);
    assert_eq!(Receipt::of(&delivery, false), Receipt::Uncertain);
    for receipt in [Receipt::Uncertain, Receipt::NotDelivered] {
        let reason = carried_reason(receipt, Some(&failed), &written);
        assert_eq!(reason, None);
        let closed = close(&format!("{tag}-{}", receipt.word()), receipt, None);
        assert!(!closed.out.contains("reason:"), "{}", closed.out);
        assert_eq!(closed.recorded, None);
    }
}

#[test]
fn u1_an_unconfirmed_send_prints_no_reason() {
    let failure = Failure::Unconfirmed {
        body_file: body(),
        framed: "framed".to_owned(),
        notice: false,
    };
    reached("u1", opaque(failure));
}

#[test]
fn u2_an_unproved_send_prints_no_reason() {
    let failure = Failure::Unproved {
        body_file: body(),
        framed: "framed".to_owned(),
    };
    reached("u2", opaque(failure));
}

#[test]
fn u3_a_paste_failure_prints_no_reason() {
    reached("u3", opaque(Failure::Paste { body_file: body() }));
}

#[test]
fn u4_a_pane_gone_after_enter_prints_no_reason_for_any_liveness() {
    for (at, refusal) in [LivenessRefusal::Dead, LivenessRefusal::Unproven]
        .into_iter()
        .enumerate()
    {
        reached(&format!("u4-{at}"), gone_at(refusal, Stage::Entered));
    }
    let alive = Failure::Gone {
        body_file: body(),
        stage: Stage::Entered,
        liveness: PaneLiveness::Alive,
    };
    reached("u4-alive", opaque(alive));
}

// ---- W: the carry's real entry point ---------------------------------------

#[test]
fn w1_a_failed_typed_carry_reaches_finish_through_run_relayed() {
    const SESSION: &str = "0199c0de-2222-4890-abcd-ef0123456789";
    let root = Root::new("w1");
    let dir = root.session("s", &format!("session_id={SESSION}\nseat.worker.0=w\n"));
    let console = Console::bound("s".to_owned(), dir, SESSION.to_owned());
    tracked::clear_test_hooks();
    let held = IdentityTriple {
        server: "/tmp/ae".to_owned(),
        pane: "%9".to_owned(),
        session_uuid: SESSION.to_owned(),
    };
    tracked::queue_observe(Ok(held.clone()));
    tracked::queue_observe(Ok(held));
    tracked::fixture_address("worker.0", "w");
    tracked::set_test_resolve(
        Resolved {
            pane: "%9".to_owned(),
            agent: "w".to_owned(),
            slot: "worker.0".to_owned(),
            session: "s".to_owned(),
        },
        ServerId::Ambient,
    );
    tracked::set_test_delivery(Err(Failure::Abandoned {
        held: DeferHeld::TurnRunning,
    }));
    let (said, receipt, failed) = Carry::of(&console, "w", "carry this".to_owned()).run_relayed();
    tracked::clear_test_hooks();
    // The real entry point fills the failure slot with what the typed failure
    // names, and nothing reached the pane.
    assert_eq!(receipt, Some(Receipt::NotDelivered), "{said}");
    let failed = failed.expect("the failed delivery filled the slot");
    assert_eq!(failed.fault, Fault::Class(PaneBusy), "{said}");
    // The relay's close reads the same typed result: the class by type, the
    // sentence the delivery wrote, printed and recorded as one member.
    let reason = carried_reason(Receipt::NotDelivered, Some(&failed), &said).expect("a reason");
    assert_eq!(reason.class, PaneBusy);
    let closed = close("w1", Receipt::NotDelivered, Some(&reason));
    let member = reason.member();
    assert!(
        closed.out.ends_with(&format!("\nreason: {member}\n")),
        "{}",
        closed.out
    );
    assert_eq!(closed.recorded, Some(member));
}

#[test]
fn u5_a_sent_relay_prints_no_reason_even_when_one_is_given() {
    assert_eq!(carried_reason(Receipt::Sent, None, ""), None);
    let reason = Reason::new(ReasonClass::Held, "stale");
    let closed = close("u5", Receipt::Sent, Some(&reason));
    assert_eq!(
        closed.out,
        format!("{ASK}\noutcome: sent\nrequest: absent\n")
    );
    assert_eq!((closed.recorded, closed.code), (None, 0));
    let closed = close("u5b", Receipt::Uncertain, Some(&reason));
    assert_eq!(
        closed.out,
        format!("{ASK}\noutcome: uncertain\nrequest: absent\n")
    );
    assert_eq!(closed.recorded, None);
}

// ---- A8, A9: the caller proved again -----------------------------------------

#[test]
fn a8_a_caller_unproven_under_the_locks_is_caller() {
    let root = Root::new("a8");
    let grant = root.orchestrator();
    let why = reprove(&grant, Err("caller pane could not be verified")).expect_err("unproven");
    is(
        &why,
        CallerClass,
        "the orchestrator caller is unproven now (caller pane could not be verified)",
    );
}

#[test]
fn a9_a_caller_changed_since_the_claim_is_caller() {
    let root = Root::new("a9");
    let grant = root.orchestrator();
    let changed = Grant {
        launch: "L2".to_owned(),
        ..grant.clone()
    };
    is(
        &reprove(&grant, Ok(changed)).expect_err("changed"),
        CallerClass,
        "the orchestrator caller changed since the claim",
    );
    assert_eq!(reprove(&grant, Ok(grant.clone())), Ok(()));
}

// ---- H: hostile text -------------------------------------------------------

/// The P34 arm's refusal of owner ask `id`: a real arm whose sentence carries
/// text the caller chose.
fn unopened(id: &str) -> Reason {
    match source_ask_classed(Path::new("/nonexistent"), &[], id, ORCH) {
        Err(reason) => reason,
        Ok(_) => panic!("no journal opened {id}"),
    }
}

#[test]
fn h2_controls_become_spaces_and_format_characters_stay() {
    let tail = " is not exactly one ask opening in this session";
    for (id, flat) in [
        ("line1\nline2", "line1 line2"),
        ("line1\r\nline2", "line1  line2"),
        ("a\u{1}b\u{7f}c\u{9b}d\te", "a b c d e"),
        ("keep\u{202e}mark", "keep\u{202e}mark"),
    ] {
        let reason = unopened(id);
        assert_eq!(reason.class, Other);
        assert_eq!(reason.text, format!("{id}{tail}"), "the sentence is kept");
        assert_eq!(reason.member(), format!("other: {flat}{tail}"));
    }
}

#[test]
fn h3_the_member_is_cut_once_at_600_scalars() {
    let tail = " is not exactly one ask opening in this session";
    let room = 600 - "other: ".chars().count() - tail.chars().count();
    let whole = unopened(&"é".repeat(room)).member();
    assert_eq!(whole.chars().count(), 600);
    assert!(!whole.ends_with('…'), "a member of 600 is unchanged");
    let long = unopened(&format!("\n{}", "é".repeat(room))).member();
    assert_eq!(long.chars().count(), 600);
    assert!(long.ends_with('…'));
    let kept: String = format!("other:  {}{tail}", "é".repeat(room))
        .chars()
        .take(599)
        .collect();
    assert_eq!(long, format!("{kept}…"));
    let empty = Reason::new(Other, "").member();
    assert_eq!(empty, "other:", "an empty sentence stays empty");
}

#[test]
fn h4_a_refusal_line_keeps_its_whole_sentence_and_the_summary_the_capped_member() {
    let root = Root::new("h4");
    let grant = root.orchestrator();
    let sentence = format!("{}\nmove the file aside: sh -c 'ln a b'", "é".repeat(700));
    let reason = Reason::new(Other, sentence.as_str());
    let parsed = parsed("work:boss");
    let mut err = Vec::new();
    let code = refuse(&grant.caller, &parsed, &reason, Timestamp::now(), &mut err)
        .expect("the refusal ran");
    assert_eq!(code, EXIT_FAILED);
    let whole = format!(
        "other: {} move the file aside: sh -c 'ln a b'",
        "é".repeat(700)
    );
    assert_eq!(
        String::from_utf8_lossy(&err),
        format!("ae: relay REFUSED — {whole}. Nothing was sent.\n"),
        "the stderr line is flattened and never cut"
    );
    let member = reason.member();
    assert_eq!(member.chars().count(), 600);
    assert!(member.ends_with('…'));
    let journal = fs::read_to_string(root.dir("orch").join("events.jsonl")).expect("the journal");
    let summaries: Vec<_> = journal
        .lines()
        .map(|line| Event::parse_line(line).expect("a record").summary)
        .collect();
    assert_eq!(
        summaries,
        vec![Some(format!("refused: {member}; {}", audit_text(&parsed)))],
        "the summary carries the capped member"
    );
}
