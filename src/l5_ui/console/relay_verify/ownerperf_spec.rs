//! Frozen acceptance tests for slice `ownerperf`: one shared journal snapshot
//! per seat-pack build, dispatcher journal read once per canonical origin,
//! refusal and CLI parity with `prove`, and one-owner-input deduplication.
//!
//! Wired from `src/l5_ui/console/relay_verify.rs` as
//! `#[cfg(test)] #[path = "relay_verify/ownerperf_spec.rs"] mod ownerperf_spec;`.

use std::fs;
use std::path::{Path, PathBuf};

use super::{owner_answers, prove, run};
use crate::events::parsed_bytes;
use crate::provenance::{first_line, peer};
use crate::relay::{ATTEMPT, OwnerAsk, parse as parse_relay, sections as relay_sections};
use crate::seatpack::{OwnerAnswer, OwnerAnswers};
use crate::state::EXIT_FAILED;
use crate::time::Timestamp;
use crate::tracked::{self, EventFields, Kind};

const NOW: i64 = 1_800_000_000;
const SID_OWN: &str = "01900000-0000-4000-8000-000000000001";
const SID_X: &str = "01900000-0000-4000-8000-000000000010";
const SID_Y: &str = "01900000-0000-4000-8000-000000000020";
const SID_OTHER: &str = "01900000-0000-4000-8000-000000000099";

fn at(age: i64) -> Timestamp {
    Timestamp::from_epoch(NOW - age)
}

fn req_id(n: u32) -> String {
    format!("ae-20261219T120000Z-{n:08x}")
}

fn u64_len(bytes: usize) -> u64 {
    u64::try_from(bytes).expect("usize fits u64")
}

fn prove_time(dir: &Path, id: &str) -> Timestamp {
    let mut out = Vec::new();
    assert_eq!(run(dir, id, &mut out).expect("write"), 0, "{id}");
    let text = String::from_utf8(out).expect("utf8");
    let raw = text
        .lines()
        .find_map(|line| line.strip_prefix("time: "))
        .expect("time line");
    Timestamp::parse(raw).expect("valid time")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ae-ownerperf-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sessions")).expect("scratch sessions");
        Self(dir)
    }

    fn root(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct AskRow<'a> {
    actor: &'a str,
    target_slot: &'a str,
    target_sid: &'a str,
    target_uuid: &'a str,
    body_file: &'a str,
    extra: &'a [(&'static str, &'a str)],
}

struct SessionFixture {
    name: String,
    sid: String,
    dir: PathBuf,
    journal: String,
}

impl SessionFixture {
    fn new(root: &Path, name: &str, sid: &str) -> Self {
        let dir = root.join("sessions").join(name);
        fs::create_dir_all(dir.join("messages")).expect("session messages");
        let meta = if sid.is_empty() {
            format!("mode=local\nmeta_version=2\nsession={name}\n")
        } else {
            format!("mode=local\nmeta_version=2\nsession={name}\nsession_id={sid}\n")
        };
        fs::write(dir.join("meta"), meta).expect("meta");
        Self {
            name: name.to_owned(),
            sid: sid.to_owned(),
            dir,
            journal: String::new(),
        }
    }

    fn flush(&self) -> u64 {
        fs::write(self.dir.join("events.jsonl"), self.journal.as_bytes()).expect("events");
        u64_len(self.journal.len())
    }

    fn pad_to(&mut self, min_bytes: usize) {
        let filler = "p".repeat(180);
        let mut fields = EventFields::new(
            at(1_000),
            "lead",
            "state",
            "",
            "working",
            "main",
            &self.name,
            "",
            "",
            &filler,
            "",
        );
        fields.actor_session_id = &self.sid;
        let line = tracked::event_line(&fields);
        while self.journal.len() < min_bytes {
            self.journal.push_str(&line);
        }
    }

    fn push_ask(&mut self, id: &str, ts: Timestamp, row: &AskRow<'_>) {
        let mut fields = EventFields::new(
            ts,
            row.actor,
            Kind::Ask.action(),
            "lead",
            id,
            "",
            "",
            row.target_slot,
            &self.name,
            "ping",
            row.body_file,
        );
        fields.target_session_id = row.target_sid;
        fields.target_session_uuid = row.target_uuid;
        self.journal
            .push_str(&tracked::event_line_with(&fields, "", row.extra));
    }

    fn add_direct_ask(&mut self, id: &str, ts: Timestamp, words: &str) {
        let body = write_ask_body(&self.dir, id, words);
        let sid = self.sid.clone();
        self.push_ask(
            id,
            ts,
            &AskRow {
                actor: tracked::CONSOLE_SINK,
                target_slot: "",
                target_sid: &sid,
                target_uuid: "",
                body_file: &body,
                extra: &[],
            },
        );
    }

    fn push_bound_ask(
        &mut self,
        id: &str,
        ts: Timestamp,
        slot: &str,
        body_file: &str,
        extra: &[(&'static str, &str)],
    ) {
        let sid = self.sid.clone();
        self.push_ask(
            id,
            ts,
            &AskRow {
                actor: tracked::CONSOLE_SINK,
                target_slot: slot,
                target_sid: &sid,
                target_uuid: &sid,
                body_file,
                extra,
            },
        );
    }

    fn add_bound_relay(
        &mut self,
        id: &str,
        ts: Timestamp,
        disp_sid: &str,
        cite: (&str, Timestamp),
        words: &str,
    ) {
        let (cited, said) = cite;
        let body = write_relay_body(&self.dir, id, &bound_sections(cited, said, words));
        let sid = self.sid.clone();
        self.push_ask(
            id,
            ts,
            &AskRow {
                actor: tracked::CONSOLE_SINK,
                target_slot: "main",
                target_sid: &sid,
                target_uuid: &sid,
                body_file: &body,
                extra: &[
                    ("relay_origin", disp_sid),
                    ("relay_mode", "bound"),
                    ("owner_input", cited),
                ],
            },
        );
    }

    fn add_claim(
        &mut self,
        id: &str,
        ts: Timestamp,
        target: (&str, &str),
        mode: &str,
        cited: &str,
    ) {
        let (target_name, target_sid) = target;
        let to = format!("{target_name}:lead");
        let mut fields = EventFields::new(
            ts,
            "boss",
            ATTEMPT,
            &to,
            id,
            "main",
            &self.name,
            "main",
            target_name,
            "go",
            "",
        );
        fields.actor_session_id = &self.sid;
        fields.target_session_id = target_sid;
        fields.target_session_uuid = target_sid;
        let mut extra = vec![("relay_mode", mode)];
        if !cited.is_empty() {
            extra.push(("owner_input", cited));
        }
        self.journal
            .push_str(&tracked::event_line_with(&fields, "", &extra));
    }
}

fn write_ask_body(dir: &Path, id: &str, words: &str) -> String {
    let path = dir.join("messages").join(format!("{id}.ask.000001.txt"));
    let reply = tracked::reply_command(dir, "lead", id, "<your reply>");
    let framed = first_line(
        &peer(tracked::CONSOLE_DISPLAY),
        &tracked::compose(Kind::Ask, id, tracked::CONSOLE_DISPLAY, words, &reply),
    );
    fs::write(&path, framed).expect("ask body");
    path.display().to_string()
}

fn write_relay_body(dir: &Path, id: &str, sections_text: &str) -> String {
    let path = dir.join("messages").join(format!("{id}.ask.000001.txt"));
    let reply = tracked::reply_command(dir, "lead", id, "<your reply>");
    let framed = first_line(
        &peer(tracked::ORCHESTRATOR_DISPLAY),
        &tracked::compose_relay(id, sections_text, &reply),
    );
    fs::write(&path, framed).expect("relay body");
    path.display().to_string()
}

fn bound_sections(cited: &str, said: Timestamp, words: &str) -> String {
    let args: Vec<String> = ["t", "--owner-input", cited, "--task", "go"]
        .map(str::to_owned)
        .into();
    let parsed = parse_relay(&args).expect("bound argv");
    let ask = OwnerAsk {
        said,
        text: words.to_owned(),
        origin: tracked::CONSOLE_SINK.to_owned(),
    };
    relay_sections(&parsed, Some(&ask))
}

fn add_proven_pair(
    target: &mut SessionFixture,
    disp: &mut SessionFixture,
    ids: (u32, u32),
    ages: (i64, i64),
    words: &str,
) {
    let (relay_n, cited_n) = ids;
    let (relay_age, said_age) = ages;
    let relay_id = req_id(relay_n);
    let cited_id = req_id(cited_n);
    let disp_sid = disp.sid.clone();
    let target_name = target.name.clone();
    let target_sid = target.sid.clone();
    disp.add_direct_ask(&cited_id, at(said_age), words);
    disp.add_claim(
        &relay_id,
        at(relay_age),
        (&target_name, &target_sid),
        "bound",
        &cited_id,
    );
    target.add_bound_relay(
        &relay_id,
        at(relay_age),
        &disp_sid,
        (&cited_id, at(said_age)),
        words,
    );
}

#[test]
fn byte_bound_single_dispatcher_reads_own_and_dispatcher_at_most_once() {
    let scratch = Scratch::new("byte-single");
    let mut disp_x = SessionFixture::new(scratch.root(), "orch-x", SID_X);
    let mut target = SessionFixture::new(scratch.root(), "target", SID_OWN);

    for (n, age) in [(1, 10), (2, 20), (3, 200), (4, 210)] {
        target.add_direct_ask(&req_id(n), at(age), &format!("direct-{n}"));
    }
    for n in 0..6_u32 {
        let id = req_id(10 + n);
        let body = write_ask_body(&target.dir, &id, "attested");
        target.push_bound_ask(
            &id,
            at(30 + i64::from(n)),
            "main",
            &body,
            &[("relay_origin", SID_X), ("relay_mode", "attested")],
        );
    }
    for n in 0..10_u32 {
        let cited = req_id(100 + n);
        disp_x.add_direct_ask(&cited, at(230), "unclaimed");
        target.add_bound_relay(
            &req_id(20 + n),
            at(40 + i64::from(n)),
            SID_X,
            (&cited, at(230)),
            "unclaimed",
        );
    }
    for n in 0..4_u32 {
        let age = 220 + i64::from(n);
        add_proven_pair(
            &mut target,
            &mut disp_x,
            (30 + n, 200 + n),
            (50 + i64::from(n), age),
            &format!("bound-{n}"),
        );
    }
    target.pad_to(256 * 1024);
    let dx = disp_x.flush();
    let own_s = target.flush();
    assert!(own_s >= 256 * 1024);

    let before = parsed_bytes();
    let got = owner_answers(&target.dir, at(0));
    let delta = parsed_bytes() - before;
    assert!(
        delta <= own_s + dx,
        "parsed {delta} bytes > own ({own_s}) + dispatcher ({dx})"
    );
    let OwnerAnswers::Held(answers) = got else {
        panic!("expected Held, got {got:?}");
    };
    let ids: Vec<&str> = answers.iter().map(|a| a.id.as_str()).collect();
    let want = [
        req_id(1),
        req_id(2),
        req_id(3),
        req_id(4),
        req_id(30),
        req_id(31),
        req_id(32),
        req_id(33),
    ];
    let want_refs: Vec<&str> = want.iter().map(String::as_str).collect();
    assert_eq!(ids, want_refs);
}

#[test]
fn byte_bound_two_dispatchers_read_each_distinct_origin_at_most_once() {
    let scratch = Scratch::new("byte-two");
    let mut disp_x = SessionFixture::new(scratch.root(), "orch-x", SID_X);
    let mut disp_y = SessionFixture::new(scratch.root(), "orch-y", SID_Y);
    let mut target = SessionFixture::new(scratch.root(), "target", SID_OWN);

    for n in 1..=2_u32 {
        target.add_direct_ask(&req_id(n), at(10 * i64::from(n)), &format!("direct-{n}"));
    }
    for n in 0..2_u32 {
        add_proven_pair(
            &mut target,
            &mut disp_x,
            (10 + n, 110 + n),
            (30 + i64::from(n), 30 + i64::from(n)),
            &format!("x-{n}"),
        );
        add_proven_pair(
            &mut target,
            &mut disp_y,
            (20 + n, 120 + n),
            (40 + i64::from(n), 40 + i64::from(n)),
            &format!("y-{n}"),
        );
    }
    let upper_x = SID_X.to_ascii_uppercase();
    for (n, origin) in [(0_u32, SID_X), (1, SID_X), (2, upper_x.as_str())] {
        let cited = req_id(200 + n);
        disp_x.add_direct_ask(&cited, at(50), "x-fail");
        target.add_bound_relay(&req_id(30 + n), at(50), origin, (&cited, at(50)), "x-fail");
    }
    for n in 0..3_u32 {
        let cited = req_id(300 + n);
        disp_y.add_direct_ask(&cited, at(60), "y-fail");
        target.add_bound_relay(&req_id(40 + n), at(60), SID_Y, (&cited, at(60)), "y-fail");
    }

    disp_x.pad_to(32 * 1024);
    disp_y.pad_to(32 * 1024);
    target.pad_to(256 * 1024);
    let dx = disp_x.flush();
    let dy = disp_y.flush();
    let own_s = target.flush();

    let before = parsed_bytes();
    let got = owner_answers(&target.dir, at(0));
    let delta = parsed_bytes() - before;
    assert!(
        delta <= own_s + dx + dy,
        "parsed {delta} bytes > own ({own_s}) + dx ({dx}) + dy ({dy})"
    );
    let OwnerAnswers::Held(answers) = got else {
        panic!("expected Held, got {got:?}");
    };
    assert_eq!(answers.len(), 6);
}

fn plant_direct_and_mode_refusals(target: &mut SessionFixture) -> Vec<(String, &'static str)> {
    let mut refused = Vec::new();

    let dup_open = req_id(101);
    target.add_direct_ask(&dup_open, at(20), "dup");
    target.add_direct_ask(&dup_open, at(21), "dup");
    refused.push((dup_open, "more than one ask opening here"));

    let bad_uuid = req_id(102);
    let body = write_ask_body(&target.dir, &bad_uuid, "bad-uuid");
    target.push_ask(
        &bad_uuid,
        at(22),
        &AskRow {
            actor: tracked::CONSOLE_SINK,
            target_slot: "",
            target_sid: SID_OWN,
            target_uuid: SID_OTHER,
            body_file: &body,
            extra: &[],
        },
    );
    refused.push((bad_uuid, "not an ask the owner opened in this session"));

    let direct_gap = req_id(103);
    let missing_body = target
        .dir
        .join("messages")
        .join(format!("{direct_gap}.ask.000001.txt"))
        .display()
        .to_string();
    target.push_ask(
        &direct_gap,
        at(23),
        &AskRow {
            actor: tracked::CONSOLE_SINK,
            target_slot: "",
            target_sid: SID_OWN,
            target_uuid: "",
            body_file: &missing_body,
            extra: &[],
        },
    );
    refused.push((direct_gap, "cannot be read whole"));

    for (n, mode, needle) in [
        (104_u32, Some("attested"), "an attested relay"),
        (105, Some("interim"), "an interim ruling"),
        (106, Some("signed"), "unknown mode"),
        (107, None, "an older ae"),
    ] {
        let id = req_id(n);
        let body = write_ask_body(&target.dir, &id, "mode");
        let mut extra = vec![("relay_origin", SID_X)];
        if let Some(m) = mode {
            extra.push(("relay_mode", m));
        }
        target.push_bound_ask(&id, at(20 + i64::from(n - 100)), "main", &body, &extra);
        refused.push((id, needle));
    }
    refused
}

fn plant_body_refusals(
    target: &mut SessionFixture,
    disp_x: &mut SessionFixture,
) -> Vec<(String, &'static str)> {
    let mut refused = Vec::new();
    let no_cite = req_id(108);
    let no_cite_body = write_relay_body(&target.dir, &no_cite, "TASK (x):\ngo");
    target.push_bound_ask(
        &no_cite,
        at(30),
        "main",
        &no_cite_body,
        &[("relay_origin", SID_X), ("relay_mode", "bound")],
    );
    refused.push((no_cite, "cites no ask"));

    let cited_ok = req_id(500);
    disp_x.add_direct_ask(&cited_ok, at(200), "real owner words");

    let relay_gap = req_id(109);
    let gap_path = target
        .dir
        .join("messages")
        .join(format!("{relay_gap}.ask.000001.txt"))
        .display()
        .to_string();
    target.push_bound_ask(
        &relay_gap,
        at(31),
        "main",
        &gap_path,
        &[
            ("relay_origin", SID_X),
            ("relay_mode", "bound"),
            ("owner_input", &cited_ok),
        ],
    );
    refused.push((relay_gap, "the relay cannot be read whole"));

    let bad_section = req_id(110);
    let bad_sec_body =
        write_relay_body(&target.dir, &bad_section, "OWNER'S WORDS:\n> hi\nTASK:\ngo");
    target.push_bound_ask(
        &bad_section,
        at(32),
        "main",
        &bad_sec_body,
        &[
            ("relay_origin", SID_X),
            ("relay_mode", "bound"),
            ("owner_input", &cited_ok),
        ],
    );
    refused.push((bad_section, "owner section is not ae's own"));

    let cite_mismatch = req_id(111);
    let mis_body = write_relay_body(
        &target.dir,
        &cite_mismatch,
        &bound_sections(&cited_ok, at(200), "w"),
    );
    target.push_bound_ask(
        &cite_mismatch,
        at(33),
        "main",
        &mis_body,
        &[
            ("relay_origin", SID_X),
            ("relay_mode", "bound"),
            ("owner_input", &req_id(502)),
        ],
    );
    refused.push((cite_mismatch, "the relay's words cite"));
    refused
}

fn plant_origin_refusals(root: &Path, target: &mut SessionFixture) -> Vec<(String, &'static str)> {
    let mut refused = Vec::new();
    let cited_ok = req_id(500);
    let sid_missing = "01900000-0000-4000-8000-000000000030";
    let sid_dup = "01900000-0000-4000-8000-000000000040";
    let sid_dmg = "01900000-0000-4000-8000-000000000050";

    let bad_origin = req_id(113);
    target.add_bound_relay(&bad_origin, at(35), "not-a-uuid", (&cited_ok, at(200)), "w");
    refused.push((bad_origin, "relay origin is not a session id"));

    let zero_disp = req_id(114);
    target.add_bound_relay(&zero_disp, at(36), sid_missing, (&cited_ok, at(200)), "w");
    refused.push((zero_disp, "0 sessions hold the dispatcher's session id"));

    let _dup1 = SessionFixture::new(root, "dup1", sid_dup);
    let _dup2 = SessionFixture::new(root, "dup2", sid_dup);
    let two_disp = req_id(115);
    target.add_bound_relay(&two_disp, at(37), sid_dup, (&cited_ok, at(200)), "w");
    refused.push((two_disp, "2 sessions hold the dispatcher's session id"));

    let mut dmg = SessionFixture::new(root, "dmg", sid_dmg);
    dmg.journal.push_str(r#"{"ts":"#);
    let _ = dmg.flush();
    let dmg_id = req_id(116);
    target.add_bound_relay(&dmg_id, at(38), sid_dmg, (&cited_ok, at(200)), "w");
    refused.push((dmg_id, "the dispatcher's journal:"));
    refused
}

fn plant_claim_refusals(
    target: &mut SessionFixture,
    disp_x: &mut SessionFixture,
) -> Vec<(String, &'static str)> {
    let mut refused = Vec::new();
    let cited_ok = req_id(500);

    let not_claimed = req_id(117);
    target.add_bound_relay(
        &not_claimed,
        at(40),
        SID_X,
        (&cited_ok, at(200)),
        "real owner words",
    );
    refused.push((not_claimed, "not claimed exactly once"));

    let not_bound_claim = req_id(118);
    disp_x.add_claim(
        &not_bound_claim,
        at(41),
        ("target", SID_OWN),
        "attested",
        &cited_ok,
    );
    target.add_bound_relay(
        &not_bound_claim,
        at(41),
        SID_X,
        (&cited_ok, at(200)),
        "real owner words",
    );
    refused.push((not_bound_claim, "is not a bound relay citing"));

    let wrong_uuid = req_id(119);
    disp_x.add_claim(
        &wrong_uuid,
        at(42),
        ("target", SID_OTHER),
        "bound",
        &cited_ok,
    );
    target.add_bound_relay(
        &wrong_uuid,
        at(42),
        SID_X,
        (&cited_ok, at(200)),
        "real owner words",
    );
    refused.push((wrong_uuid, "for another session id"));

    let bad_opening = req_id(120);
    disp_x.add_claim(
        &bad_opening,
        at(43),
        ("target", SID_OWN),
        "bound",
        &cited_ok,
    );
    let open_body = write_relay_body(
        &target.dir,
        &bad_opening,
        &bound_sections(&cited_ok, at(200), "real owner words"),
    );
    target.push_bound_ask(
        &bad_opening,
        at(43),
        "worker.0",
        &open_body,
        &[
            ("relay_origin", SID_X),
            ("relay_mode", "bound"),
            ("owner_input", &cited_ok),
        ],
    );
    refused.push((bad_opening, "is not this relay's one opening"));
    refused
}

fn plant_ledger_refusals(
    target: &mut SessionFixture,
    disp_x: &mut SessionFixture,
) -> Vec<(String, &'static str)> {
    let mut refused = Vec::new();
    let cited_ok = req_id(500);
    let cited_bad = req_id(503);
    let body_bad = write_ask_body(&disp_x.dir, &cited_bad, "not owner");
    disp_x.push_ask(
        &cited_bad,
        at(200),
        &AskRow {
            actor: "boss",
            target_slot: "",
            target_sid: SID_X,
            target_uuid: "",
            body_file: &body_bad,
            extra: &[],
        },
    );

    let ledger_bad = req_id(121);
    disp_x.add_claim(
        &ledger_bad,
        at(44),
        ("target", SID_OWN),
        "bound",
        &cited_bad,
    );
    target.add_bound_relay(
        &ledger_bad,
        at(44),
        SID_X,
        (&cited_bad, at(200)),
        "not owner",
    );
    refused.push((ledger_bad, "the dispatcher's ledger:"));

    let words_diff = req_id(122);
    disp_x.add_claim(&words_diff, at(45), ("target", SID_OWN), "bound", &cited_ok);
    target.add_bound_relay(
        &words_diff,
        at(45),
        SID_X,
        (&cited_ok, at(200)),
        "tampered words",
    );
    refused.push((words_diff, "quoted words differ"));

    let time_diff = req_id(123);
    disp_x.add_claim(&time_diff, at(46), ("target", SID_OWN), "bound", &cited_ok);
    target.add_bound_relay(
        &time_diff,
        at(46),
        SID_X,
        (&cited_ok, at(201)),
        "real owner words",
    );
    refused.push((time_diff, "time differs"));
    refused
}

#[test]
fn verdict_equivalence_covers_every_reachable_refusal_arm_and_success_shapes() {
    let scratch = Scratch::new("equiv");
    let mut disp_x = SessionFixture::new(scratch.root(), "orch-x", SID_X);
    let mut target = SessionFixture::new(scratch.root(), "target", SID_OWN);

    let ok_direct = req_id(1);
    let ok_bound = req_id(2);
    target.add_direct_ask(&ok_direct, at(10), "direct ok");
    add_proven_pair(&mut target, &mut disp_x, (2, 510), (15, 250), "bound ok");

    let mut refused = plant_direct_and_mode_refusals(&mut target);
    refused.extend(plant_body_refusals(&mut target, &mut disp_x));
    refused.extend(plant_origin_refusals(scratch.root(), &mut target));
    refused.extend(plant_claim_refusals(&mut target, &mut disp_x));
    refused.extend(plant_ledger_refusals(&mut target, &mut disp_x));
    let _ = disp_x.flush();
    let _ = target.flush();

    for (id, needle) in &refused {
        let why = prove(&target.dir, id)
            .err()
            .unwrap_or_else(|| panic!("{id} unexpectedly proved"))
            .to_string();
        assert!(why.contains(needle), "{id}: expected {needle:?} in {why:?}");
    }
    let p_direct = prove(&target.dir, &ok_direct).expect("direct proves");
    let p_bound = prove(&target.dir, &ok_bound).expect("bound proves");
    let t_direct = prove_time(&target.dir, &ok_direct);
    let t_bound = prove_time(&target.dir, &ok_bound);

    let want = OwnerAnswers::Held(vec![
        OwnerAnswer {
            id: ok_direct,
            said: t_direct,
            words: p_direct.text,
        },
        OwnerAnswer {
            id: ok_bound,
            said: t_bound,
            words: p_bound.text,
        },
    ]);
    assert_eq!(owner_answers(&target.dir, at(0)), want);
}

#[test]
fn dispatcher_damage_stays_per_ask_and_caches_failure() {
    let scratch = Scratch::new("dmg-per-ask");
    let mut dmg_x = SessionFixture::new(scratch.root(), "orch-x", SID_X);
    let mut disp_y = SessionFixture::new(scratch.root(), "orch-y", SID_Y);
    let mut target = SessionFixture::new(scratch.root(), "target", SID_OWN);

    dmg_x.pad_to(32 * 1024);
    dmg_x.journal.push_str(r#"{"ts":"#);
    let dx = dmg_x.flush();

    let direct_id = req_id(1);
    target.add_direct_ask(&direct_id, at(10), "direct survives");
    add_proven_pair(
        &mut target,
        &mut disp_y,
        (2, 200),
        (15, 15),
        "healthy y survives",
    );
    for n in 0..3_u32 {
        target.add_bound_relay(
            &req_id(10 + n),
            at(20 + i64::from(n)),
            SID_X,
            (&req_id(300 + n), at(50)),
            "from damaged x",
        );
    }
    target.pad_to(64 * 1024);
    let dy = disp_y.flush();
    let own_s = target.flush();

    let before = parsed_bytes();
    let got = owner_answers(&target.dir, at(0));
    let delta = parsed_bytes() - before;
    assert!(delta <= own_s + dx + dy, "parsed {delta}");
    let OwnerAnswers::Held(answers) = got else {
        panic!("expected Held, got {got:?}");
    };
    let ids: Vec<&str> = answers.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, [req_id(1), req_id(2)]);

    let mut only_x = SessionFixture::new(scratch.root(), "only-x", SID_OTHER);
    let bx = req_id(99);
    only_x.add_bound_relay(&bx, at(10), SID_X, (&req_id(399), at(50)), "x only");
    let _ = only_x.flush();
    assert!(
        prove(&only_x.dir, &bx)
            .err()
            .expect("damaged dispatcher")
            .to_string()
            .contains("the dispatcher's journal:")
    );
    assert_eq!(
        owner_answers(&only_x.dir, at(0)),
        OwnerAnswers::Held(vec![])
    );
}

#[test]
fn unknown_is_retained_when_own_journal_is_damaged_or_session_id_is_unusable() {
    let scratch = Scratch::new("unknown");
    let mut partial = SessionFixture::new(scratch.root(), "partial", SID_OWN);
    let id = req_id(1);
    partial.add_direct_ask(&id, at(10), "valid before tail");
    partial.journal.push_str(r#"{"ts":"#);
    let _ = partial.flush();
    let why = prove(&partial.dir, &id).err().expect("partial").to_string();
    assert_eq!(
        owner_answers(&partial.dir, at(0)),
        OwnerAnswers::Unknown(why)
    );

    let mut bad_json = SessionFixture::new(scratch.root(), "bad-json", SID_OTHER);
    bad_json.journal.push_str("not-json\n");
    let _ = bad_json.flush();
    let why_json = prove(&bad_json.dir, &id)
        .err()
        .expect("bad json")
        .to_string();
    assert_eq!(
        owner_answers(&bad_json.dir, at(0)),
        OwnerAnswers::Unknown(why_json)
    );

    let dup_meta = SessionFixture::new(scratch.root(), "dup-meta", "");
    fs::write(
        dup_meta.dir.join("meta"),
        format!("session=dup-meta\nsession_id={SID_OWN}\nsession_id={SID_OTHER}\n"),
    )
    .expect("dup meta");
    let why_sid = prove(&dup_meta.dir, &id).err().expect("no sid").to_string();
    assert_eq!(why_sid, "this session records no usable session id");
    assert_eq!(
        owner_answers(&dup_meta.dir, at(0)),
        OwnerAnswers::Unknown(why_sid)
    );
}

#[test]
fn duplicate_owner_input_is_listed_once_under_newest_proven_relay() {
    let scratch = Scratch::new("dedupe");
    let mut disp_x = SessionFixture::new(scratch.root(), "orch-x", SID_X);
    let mut target = SessionFixture::new(scratch.root(), "target", SID_OWN);

    let shared_input = "ae-20261218T153134Z-035461bf";
    let shared_words = "shared owner ruling";
    let said_shared = at(50);
    disp_x.add_direct_ask(shared_input, said_shared, shared_words);

    let r_refused = req_id(1);
    disp_x.add_claim(
        &r_refused,
        at(5),
        ("target", SID_OWN),
        "bound",
        shared_input,
    );
    target.add_bound_relay(
        &r_refused,
        at(5),
        SID_X,
        (shared_input, said_shared),
        "tampered",
    );

    let r_new = req_id(2);
    disp_x.add_claim(&r_new, at(10), ("target", SID_OWN), "bound", shared_input);
    target.add_bound_relay(
        &r_new,
        at(10),
        SID_X,
        (shared_input, said_shared),
        shared_words,
    );

    let r_old = req_id(3);
    disp_x.add_claim(&r_old, at(20), ("target", SID_OWN), "bound", shared_input);
    target.add_bound_relay(
        &r_old,
        at(20),
        SID_X,
        (shared_input, said_shared),
        shared_words,
    );

    let mut want_ids = vec![r_new.clone()];
    for n in 0..7_u32 {
        let did = req_id(20 + n);
        let age = 100 + i64::from(n) * 10;
        target.add_direct_ask(&did, at(age), &format!("other-{n}"));
        want_ids.push(did);
    }
    let _ = disp_x.flush();
    let _ = target.flush();

    assert!(prove(&target.dir, &r_refused).is_err());
    assert!(prove(&target.dir, &r_new).is_ok());
    assert!(prove(&target.dir, &r_old).is_ok());

    let OwnerAnswers::Held(answers) = owner_answers(&target.dir, at(0)) else {
        panic!("expected Held");
    };
    let got_ids: Vec<String> = answers.into_iter().map(|a| a.id).collect();
    assert_eq!(got_ids, want_ids);
}

#[test]
fn prove_cli_output_keeps_existing_format_for_direct_bound_and_refused() {
    let scratch = Scratch::new("cli");
    let mut disp_x = SessionFixture::new(scratch.root(), "orch-x", SID_X);
    let mut target = SessionFixture::new(scratch.root(), "target", SID_OWN);

    let direct_id = req_id(1);
    let direct_at = at(10);
    target.add_direct_ask(&direct_id, direct_at, "direct words");

    let bound_id = req_id(2);
    let cited_id = req_id(100);
    let bound_at = at(20);
    add_proven_pair(&mut target, &mut disp_x, (2, 100), (15, 20), "bound words");

    let refused_id = req_id(3);
    disp_x.add_claim(&refused_id, at(30), ("target", SID_OWN), "bound", &cited_id);
    target.add_bound_relay(&refused_id, at(30), SID_X, (&cited_id, bound_at), "changed");
    let _ = disp_x.flush();
    let _ = target.flush();

    let mut out = Vec::new();
    assert_eq!(run(&target.dir, &direct_id, &mut out).expect("write"), 0);
    assert_eq!(
        String::from_utf8(out).expect("utf8"),
        format!(
            "owner ingress\norigin: console:local\nholding session: target\ntime: {direct_at}\ntarget: lead\ntext:\ndirect words\n"
        )
    );

    let mut out = Vec::new();
    assert_eq!(run(&target.dir, &bound_id, &mut out).expect("write"), 0);
    assert_eq!(
        String::from_utf8(out).expect("utf8"),
        format!(
            "owner ingress\norigin: console:local\nholding session: orch-x\ntime: {bound_at}\ntarget: lead\ntext:\nbound words\n"
        )
    );

    let mut out = Vec::new();
    assert_eq!(
        run(&target.dir, &refused_id, &mut out).expect("write"),
        EXIT_FAILED
    );
    let refused = String::from_utf8(out).expect("utf8");
    assert!(
        refused.starts_with(
            "not owner ingress\nreason: the relay's quoted words differ from the stored ask"
        ),
        "{refused}"
    );
    assert_eq!(refused.lines().count(), 2, "{refused}");
    for repeat in ["the owner's stored ask", "ask the owner", "again"] {
        assert!(!refused.contains(repeat), "{repeat:?} in {refused}");
    }
}
