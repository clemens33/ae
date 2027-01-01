//! The owner paths use private tmux and the measured Codex rollout wire.
//! The fake TUI draws a composer and records its input. Only the test writes
//! the rollout, after independently witnessing the paste and the key.

#![allow(
    clippy::expect_used,
    reason = "private fixture failures need their causal context"
)]

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::{
    CARRY_WAIT, Cut, Flow, Pause, Rig, TestClock, UNKNOWN, Web, await_evidence, confirmed,
    openings, text,
};
use crate::app_writer_spec::Rig as Writer;
use ae::json::{self, Value};

#[path = "codexchild171_steer_spec.rs"]
mod codexchild171_steer_spec;

const BUSY: &str = include_str!("../../fixtures/codex-composer/codex-working-0.177.4-80x30.esc");
const IDLE: &str =
    include_str!("../../fixtures/codex-composer/codex-idle-draft-framed-0.177.4-80x30.esc");
const MODAL: &str = include_str!("../../fixtures/codex-trust/codex-trust-modal-80x24.esc");
const MODAL_180: &str =
    include_str!("../../fixtures/codex-trust/codex-trust-modal-0.180.0-80x24.esc");
const SERVICE_WAIT: &str =
    include_str!("../../fixtures/codex-composer/codex-service-wait-0.170.0-80w.esc");
const COMPACTING: &str =
    include_str!("../../fixtures/codex-composer/codex-busy-persistent-fast-0.177.4-199x39.esc");
const PERSISTENT: &str =
    include_str!("../../fixtures/codex-composer/codex-working-persistent-fast-0.177.4-199x39.esc");
const ACTIVE: &str =
    include_str!("../../fixtures/codex-composer/codex-steer-rollout-0.177.4.jsonl");
const FINISHED: &str =
    include_str!("../../fixtures/codex-composer/codex-idle-submit-rollout-0.177.4.jsonl");
const PERSISTENT_ROLLOUT: &str =
    include_str!("../../fixtures/codex-composer/codex-steer-persistent-rollout-0.177.4.jsonl");
const THREAD: &str = "01a27634-5489-75f0-8411-b5b83a9edbad";
const OTHER_THREAD: &str = "01a27634-5489-75f0-8411-b5b84a9edbad";
// Codex 0.177.4 truncates the UUIDv7 title at 29 characters. Two thread
// ids first need the same millisecond and about 38 matching random bits.
fn title_for(id: &str) -> String {
    format!("{}...", &id[..29])
}

const BODY: &str = "Check Grüße.";
const HUMAN_DRAFT: &str = "My unsent human draft.";
const PLACEHOLDER: &str = "\x1b[2mAsk Codex to do anything\x1b[0m";
const OPEN: &str = "\x1b[200~";
const CLOSE: &str = "\x1b[201~";

fn rollout_path(rig: &Rig, thread: &str) -> PathBuf {
    rig.scratch.join(format!(
        "codex-home/sessions/2026/12/14/rollout-2026-12-14T20-17-50-{thread}.jsonl"
    ))
}

fn event_row<'a>(fixture: &'a str, kind: &str) -> &'a str {
    fixture
        .lines()
        .find(|line| {
            let row = json::parse(line).expect("parse measured row");
            row.get_str("type") == Some("event_msg")
                && row.get("payload").and_then(|item| item.get_str("type")) == Some(kind)
        })
        .expect("measured event row")
}

fn typed_row(fixture: &str, payload: &str) -> String {
    let source = fixture
        .lines()
        .find(|line| {
            line.contains("REQUEST ae-20261214T210000Z-0badc0de")
                && line.contains("\"type\":\"response_item\"")
        })
        .expect("measured typed user row");
    let mut row = json::parse(source).expect("parse measured typed user row");
    let Value::Obj(top) = &mut row else {
        panic!("measured row object")
    };
    let Some((_, Value::Obj(message))) = top.iter_mut().find(|field| field.0 == "payload") else {
        panic!("measured response payload")
    };
    let Some((_, content)) = message.iter_mut().find(|field| field.0 == "content") else {
        panic!("measured user content")
    };
    *content = Value::Arr(vec![Value::obj([
        ("type", Value::str("input_text")),
        ("text", Value::str(payload)),
    ])]);
    row.render()
}

fn append(path: &Path, row: &str) {
    let mut file = OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open fixture rollout for append");
    writeln!(file, "{row}").expect("publish a complete LF-terminated row");
}

fn configure_seat(rig: &Rig, release: Option<&str>, title: &str) {
    let rollout = rollout_path(rig, THREAD);
    fs::create_dir_all(rollout.parent().expect("dated rollout directory"))
        .expect("private Codex home");
    fs::write(
        &rollout,
        format!(
            "{}\n{}\n",
            ACTIVE.lines().next().expect("session_meta"),
            event_row(ACTIVE, "task_started")
        ),
    )
    .expect("started turn in the bound rollout");
    let other = rollout_path(rig, OTHER_THREAD);
    let first = ACTIVE
        .lines()
        .next()
        .expect("session_meta")
        .replace(THREAD, OTHER_THREAD);
    fs::write(other, format!("{first}\n")).expect("a separate valid conversation");
    let (ok, output) = rig.tmux(&["select-pane", "-t", &rig.pane, "-T", title]);
    assert!(ok, "set fixture pane title: {output}");
    let (ok, printed) = rig.tmux(&["display-message", "-p", "-t", &rig.pane, "#{pane_pid}"]);
    assert!(ok, "read fixture PID: {printed}");
    let pid: u32 = printed.trim().parse().expect("positive pane PID");
    let at = crate::cli::helper(Path::new("/bin/ps"))
        .args(ae::procs::PsArgv::lstart_of(pid).as_args())
        .env("LC_ALL", "C")
        .output()
        .expect("fixture process start");
    assert!(at.status.success());
    let identity = ae::procs::start_identity(std::str::from_utf8(&at.stdout).expect("ps output"))
        .expect("start identity of the actual pane process");
    let mut meta = OpenOptions::new()
        .append(true)
        .open(rig.dir.join("meta"))
        .expect("open private seat meta");
    writeln!(
        meta,
        "config_home.main={}\nharness_session.main={THREAD}\nlaunched.main=main:tok-rig:{pid}",
        rig.scratch.join("codex-home").display()
    )
    .expect("locate the bound conversation");
    if let Some(release) = release {
        writeln!(
            meta,
            "steer_start.main={release} main:tok-rig:{pid}:{identity}"
        )
        .expect("record the fixture launch proof");
        writeln!(meta, "steer_check.main=2").expect("record the fixture config checks");
    }
}

fn tui(tag: &str, frame: &str) -> Rig {
    Rig::with_mode_frame(tag, "codex", 0, "codex-busy-spec", Some(frame))
}

fn web_rig(tag: &str, release: Option<&str>, title: &str) -> Rig {
    web_with_frame(tui(tag, BUSY), release, title)
}

fn web_with_frame(rig: Rig, release: Option<&str>, title: &str) -> Rig {
    let uuid = super::super::COMPACT_UUID;
    assert!(
        rig.tmux(&["set-option", "-t", &rig.session, "@ae_session_uuid", uuid])
            .0
    );
    let mut meta = OpenOptions::new()
        .append(true)
        .open(rig.dir.join("meta"))
        .expect("open private role record");
    writeln!(meta, "session_id={uuid}").expect("record role identity");
    rig.restamp("1789000000");
    super::configure_role(&rig);
    configure_seat(&rig, release, title);
    rig
}

/// The pane's input so far. The fixture appends it byte by byte, so a read can
/// end inside a character; that read is taken again, and no byte is dropped.
fn wire(rig: &Rig) -> String {
    let path = rig.received.with_extension("wire");
    whole_text(|| fs::read(&path).expect("read pane wire"))
}

fn whole_text(mut read: impl FnMut() -> Vec<u8>) -> String {
    await_evidence(CARRY_WAIT, || match String::from_utf8(read()) {
        Ok(wire) => Some(wire),
        Err(error) if error.utf8_error().error_len().is_none() => None,
        Err(error) => panic!("read pane wire: {error}"),
    })
    .expect("the pane wire still ends inside a character")
}

#[test]
fn a_wire_read_inside_a_character_is_taken_again() {
    let mut reads = [b"a\xc3".to_vec(), "aü".as_bytes().to_vec()].into_iter();
    assert_eq!(whole_text(|| reads.next().expect("a third read")), "aü");
}

fn read_paste(rig: &Rig, expect_enter: bool) -> String {
    read_paste_after(rig, "", expect_enter)
}

fn read_paste_after(rig: &Rig, before: &str, expect_enter: bool) -> String {
    let observed = await_evidence(CARRY_WAIT, || {
        let bytes = wire(rig);
        let next = bytes.strip_prefix(before).expect("append-only pane wire");
        let (_, after) = next.split_once(CLOSE)?;
        (!expect_enter || after.ends_with('\r')).then(|| next.to_owned())
    })
    .expect("expected bracketed paste and key; the target stayed busy");
    let (body, keys) = observed
        .strip_prefix(OPEN)
        .expect("paste starts the wire")
        .split_once(CLOSE)
        .expect("paste ends");
    assert_eq!(
        keys,
        if expect_enter { "\r" } else { "" },
        "only the authorised keys may reach the target"
    );
    assert!(
        !body.contains('\x1b'),
        "a second paste or application key crossed the pane"
    );
    body.replace('\r', "\n")
}

fn request_id(payload: &str, expected: &str) -> String {
    let line = payload.lines().nth(1).expect("framed request header");
    let id = line
        .strip_prefix("REQUEST ")
        .and_then(|rest| rest.split_once(" from human:chat: "))
        .expect("owner ask header")
        .0;
    assert!(ae::tracked::is_request_id(id), "not an ae request id: {id}");
    assert_eq!(ae::tracked::uncompose_ask(payload, id), Some(expected));
    assert!(
        payload.chars().count() < 1000,
        "fixture must be eligible by framed length"
    );
    id.to_owned()
}

fn add_receipt(rig: &Rig, fixture: &str, payload: &str) {
    append(&rollout_path(rig, THREAD), &typed_row(fixture, payload));
}

fn assert_wire(rig: &Rig, expected: &str) {
    assert_eq!(
        rig.wire(),
        expected.as_bytes(),
        "the target received an additional key or paste"
    );
}

fn assert_no_input(rig: &Rig) {
    assert_wire(rig, "");
    assert_eq!(rig.enter_count(), 0);
}

fn await_queued(web: &Web, draft: &super::Draft, words: &str) {
    await_evidence(CARRY_WAIT, || {
        let response = web.submit(draft);
        response.expect(202, "state", "queued");
        (response.value.get_str("words") == Some(words)).then_some(())
    })
    .unwrap_or_else(|| panic!("the queued draft never showed {words:?}"));
}

fn assert_human_draft(rig: &Rig) {
    let (ok, screen) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
    assert!(ok && screen.contains(HUMAN_DRAFT), "{screen}");
}

#[test]
fn exact_new_bound_row_is_required_before_a_web_opening() {
    let rig = web_rig("bs-web", Some("0.177.4"), &title_for(THREAD));
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), BODY);
    web.submit(&draft).expect(202, "state", "queued");
    let payload = read_paste(&rig, true);
    let id = request_id(&payload, BODY);
    let before = wire(&rig);
    let pending = web.submit(&draft);
    pending.expect(202, "state", "sending");
    assert!(openings(&rig).is_empty());

    // The live Codex 0.177.4 orchestrator rollout includes 55 of 2,257
    // single-part, user-provenance typed rows with retained_source.complete
    // false, including owner asks. Either value can follow a real Enter.
    let incomplete_history =
        typed_row(ACTIVE, &payload).replacen("\"complete\":true", "\"complete\":false", 1);
    assert!(incomplete_history.contains("\"complete\":false"));
    append(&rollout_path(&rig, THREAD), &incomplete_history);

    let receipt = web.wait_outcome(&draft);
    assert_eq!(confirmed(&receipt, &rig), id);
    assert_eq!(openings(&rig), [id]);
    assert_eq!(web.submit(&draft).value, receipt.value);
    assert_wire(&rig, &before);
}

#[test]
fn the_second_busy_web_draft_waits_for_the_first_receipt() {
    let rig = web_rig("bs-two", Some("0.177.4"), &title_for(THREAD));
    let web = Web::live(&rig, &TestClock::new(), 0);
    let route = web.route(&rig);
    let first = web.draft(&route, BODY);
    let second_body = "Then check the footer.";
    let second = web.draft(&route, second_body);
    web.submit(&first).expect(202, "state", "queued");
    let first_payload = read_paste(&rig, true);
    let first_id = request_id(&first_payload, BODY);
    let first_wire = wire(&rig);
    web.submit(&second).expect(202, "state", "queued");
    let queued = web.submit(&second);
    queued.expect(202, "state", "queued");
    assert!(text(&queued.value, "words").contains("1 ahead"));
    web.submit(&first).expect(202, "state", "sending");
    assert!(matches!(
        super::lookup(&rig, &second),
        super::Lookup::Absent
    ));
    assert!(openings(&rig).is_empty());
    assert_wire(&rig, &first_wire);

    add_receipt(&rig, ACTIVE, &first_payload);
    assert_eq!(confirmed(&web.wait_outcome(&first), &rig), first_id);
    let second_payload = read_paste_after(&rig, &first_wire, true);
    let second_id = request_id(&second_payload, second_body);
    assert_ne!(second_id, first_id);
    assert_eq!(openings(&rig), std::slice::from_ref(&first_id));
    let both = wire(&rig);
    add_receipt(&rig, ACTIVE, &second_payload);
    assert_eq!(confirmed(&web.wait_outcome(&second), &rig), second_id);
    assert_eq!(openings(&rig), [first_id, second_id]);
    assert_eq!(rig.enter_count(), 2);
    assert_wire(&rig, &both);
}

fn idle_frame(edit: bool) -> String {
    // The idle fixture has no "for shortcuts" row, so the fake's busy
    // queue-hint substitution cannot turn the idle composer into a busy one.
    let first = "\x1b[1m\x1b[39m›\x1b[0m ";
    let top = IDLE.find(first).expect("measured idle composer");
    let after_prompt = &IDLE[top + first.len()..];
    let bottom = after_prompt
        .find("\n\x1b[38;2;128;128;128m──")
        .expect("measured composer lower rule");
    let content = if edit {
        "New human draft."
    } else {
        PLACEHOLDER
    };
    format!(
        "{}{first}{content}{}",
        &IDLE[..top],
        &after_prompt[bottom..]
    )
}

#[test]
fn idle_after_paste_sends_one_enter_and_requires_a_new_turn_receipt() {
    let rig = web_rig("bs-idle", Some("0.177.4"), &title_for(THREAD));
    rig.arm_frame("onpaste", &idle_frame(false));
    fs::write(
        rig.scratch.join("control.onpaste-rollout"),
        rollout_path(&rig, THREAD).as_os_str().as_encoded_bytes(),
    )
    .expect("the finished turn belongs to the bound conversation");
    fs::write(
        rig.scratch.join("control.onpaste-row"),
        event_row(ACTIVE, "task_complete"),
    )
    .expect("the fake completes the old turn before drawing idle");
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), BODY);
    web.submit(&draft).expect(202, "state", "queued");
    let payload = read_paste(&rig, true);
    let id = request_id(&payload, BODY);
    let before = wire(&rig);
    web.submit(&draft).expect(202, "state", "sending");
    assert!(openings(&rig).is_empty());
    let new_turn = FINISHED
        .lines()
        .find(|line| {
            line.contains("\"type\":\"task_started\"")
                && line.contains("01a27636-cbf8-7122-b7a4-a7faa287ab6e")
        })
        .expect("the measured idle Enter turn");
    append(&rollout_path(&rig, THREAD), new_turn);
    add_receipt(&rig, FINISHED, &payload);
    assert_eq!(confirmed(&web.wait_outcome(&draft), &rig), id);
    assert_eq!(openings(&rig), [id]);
    assert_wire(&rig, &before);
}

#[test]
fn a_changed_idle_box_service_wait_or_title_after_paste_gets_no_enter() {
    for (tag, frame, title) in [
        ("bs-human", idle_frame(true), THREAD),
        ("bs-modal", MODAL.to_owned(), THREAD),
        ("bs-modal180", MODAL_180.to_owned(), THREAD),
        ("bs-service", SERVICE_WAIT.to_owned(), THREAD),
        ("bs-switch", BUSY.to_owned(), OTHER_THREAD),
    ] {
        let rig = web_rig(tag, Some("0.177.4"), &title_for(THREAD));
        // OSC sets the title before the changed frame in the fake terminal.
        rig.arm_frame(
            "onpaste",
            &format!("\x1b]2;{}\x07{frame}", title_for(title)),
        );
        let web = Web::live(&rig, &TestClock::new(), 0);
        let draft = web.draft(&web.route(&rig), BODY);
        web.submit(&draft).expect(202, "state", "queued");
        let payload = read_paste(&rig, false);
        let id = request_id(&payload, BODY);
        let before = wire(&rig);
        assert_paused(&web, &draft, &id);
        reject_retry(&web, &draft);
        assert!(openings(&rig).is_empty());
        assert_eq!(rig.enter_count(), 0);
        assert!(
            fs::read_to_string(rig.scratch.join("control.transitions"))
                .expect("post-paste frame transition")
                .contains("onpaste")
        );
        if tag == "bs-human" {
            let (ok, screen) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
            assert!(ok && screen.contains("New human draft."), "{screen}");
        }
        assert_wire(&rig, &before);
    }
}

#[test]
fn busy_version_title_and_binding_each_have_to_pass() {
    let bound = title_for(THREAD);
    let other = title_for(OTHER_THREAD);
    for (tag, release, title) in [
        ("bs-old-launch", None, bound.as_str()),
        ("bs-other-version", Some("0.177.3"), bound.as_str()),
        ("bs-no-title", Some("0.177.4"), "ae:lead"),
        ("bs-full-title", Some("0.177.4"), THREAD),
        ("bs-wrong-title", Some("0.177.4"), other.as_str()),
    ] {
        let rig = web_rig(tag, release, title);
        let clock = TestClock::new();
        let web = Web::live(&rig, &clock, 0);
        let draft = web.draft(&web.route(&rig), BODY);
        web.submit(&draft).expect(202, "state", "queued");
        await_queued(&web, &draft, "queued (0 ahead, waiting: busy)");
        assert!(openings(&rig).is_empty());
        assert_no_input(&rig);
        let idled = idle_frame(false);
        fs::write(rig.scratch.join("control"), idled).expect("draw the ordinary idle control");
        rig.frame_barrier();
        clock.advance(10);
        let receipt = web.wait_outcome(&draft);
        assert_eq!(openings(&rig), [confirmed(&receipt, &rig)]);
        assert_eq!(
            rig.enter_count(),
            1,
            "ordinary idle submit still works without a rollout receipt"
        );
        assert_eq!(wire(&rig).matches(OPEN).count(), 1);
    }
}

fn measure_envelope(web: &Web, rig: &Rig, route: &str) -> (usize, String) {
    let draft = web.draft(route, BODY);
    web.submit(&draft).expect(202, "state", "queued");
    let payload = read_paste(rig, true);
    let id = request_id(&payload, BODY);
    let framed_overhead = payload.chars().count() - BODY.chars().count();
    add_receipt(rig, ACTIVE, &payload);
    assert_eq!(confirmed(&web.wait_outcome(&draft), rig), id);
    (framed_overhead, wire(rig))
}

#[test]
fn the_framed_scalar_limit_allows_999_and_holds_1000_until_idle() {
    let rig = web_rig("bs-fold-edge", Some("0.177.4"), &title_for(THREAD));
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    // Measure the actual envelope once. Its request id has a fixed length,
    // and both drafts use this same route and reply command shape.
    let (overhead, before) = measure_envelope(&web, &rig, &route);
    let body = "ü".repeat(999 - overhead);
    let allowed = web.draft(&route, &body);
    web.submit(&allowed).expect(202, "state", "queued");
    let payload = read_paste_after(&rig, &before, true);
    assert_eq!(payload.chars().count(), 999);
    let id = request_id(&payload, &body);
    add_receipt(&rig, ACTIVE, &payload);
    assert_eq!(confirmed(&web.wait_outcome(&allowed), &rig), id);

    let one_more = format!("{body}ü");
    let held = web.draft(&route, &one_more);
    let before_hold = wire(&rig);
    web.submit(&held).expect(202, "state", "queued");
    await_queued(
        &web,
        &held,
        "queued (0 ahead, waiting: too long to steer, Codex busy)",
    );
    assert!(matches!(super::lookup(&rig, &held), super::Lookup::Absent));
    assert_eq!(rig.enter_count(), 2);
    assert_wire(&rig, &before_hold);

    fs::write(rig.scratch.join("control"), idle_frame(false)).expect("ordinary idle frame");
    rig.frame_barrier();
    clock.advance(10);
    let id = confirmed(&web.wait_outcome(&held), &rig);
    let payload = read_paste_after(&rig, &before_hold, true);
    assert_eq!(payload.chars().count(), 1000);
    assert_eq!(
        ae::tracked::uncompose_ask(&payload, &id),
        Some(one_more.as_str())
    );
}

#[test]
fn the_measured_80_by_20_clipping_size_holds_a_897_scalar_draft() {
    let rig = web_rig("bs-clipped", Some("0.177.4"), &title_for(THREAD));
    let clock = TestClock::new();
    let web = Web::live(&rig, &clock, 0);
    let route = web.route(&rig);
    let (overhead, before) = measure_envelope(&web, &rig, &route);
    let body = "ü".repeat(897 - overhead);
    let status = BUSY
        .find("\x1b[1m\x1b[38;2;128;128;128m•")
        .expect("measured Working status");
    // Preserve the measured Working block and empty composer at both sizes.
    // P0 run E saw an 897-scalar owner ask lose its header at 80x20.
    fs::write(rig.scratch.join("control"), &BUSY[status..]).expect("fit the empty frame at 80x20");
    let resize = |width: &str, height: &str| {
        assert!(
            rig.tmux(&["resize-window", "-t", &rig.pane, "-x", width, "-y", height])
                .0
        );
        rig.frame_barrier();
        let (ok, size) = rig.tmux(&[
            "display-message",
            "-p",
            "-t",
            &rig.pane,
            "#{pane_width}x#{pane_height}",
        ]);
        assert!(ok && size.trim() == format!("{width}x{height}"), "{size}");
    };
    resize("80", "20");
    let (ok, frame) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
    assert!(
        ok && frame.contains("Working") && frame.contains("Ask Codex to do anything"),
        "{frame}"
    );
    let draft = web.draft(&route, &body);
    web.submit(&draft).expect(202, "state", "queued");
    await_queued(
        &web,
        &draft,
        "queued (0 ahead, waiting: too long for this pane to steer, Codex busy)",
    );
    assert!(matches!(super::lookup(&rig, &draft), super::Lookup::Absent));
    assert_eq!(rig.enter_count(), 1);
    assert_wire(&rig, &before);

    resize("720", "40");
    clock.advance(10);
    let payload = read_paste_after(&rig, &before, true);
    assert_eq!(payload.chars().count(), 897);
    let id = request_id(&payload, &body);
    add_receipt(&rig, ACTIVE, &payload);
    assert_eq!(confirmed(&web.wait_outcome(&draft), &rig), id);
}

fn owner_surface(tag: &str, chat: bool, title: &str) -> (Writer, String) {
    owner_with_frame(tui(tag, BUSY), chat, title, true)
}

fn owner_with_frame(mut rig: Rig, chat: bool, title: &str, orchestrator: bool) -> (Writer, String) {
    let role_panel = orchestrator && !chat;
    if role_panel {
        // The app opens its role panel only for the canonical running seat.
        let name = ae::orchestrator::ORCHESTRATOR_SESSION;
        let (ok, output) = rig.tmux(&["rename-session", "-t", &rig.session, name]);
        assert!(ok, "rename the private role session: {output}");
        let dir = rig.dir.with_file_name(name);
        fs::rename(&rig.dir, &dir).expect("move the private role record");
        rig.dir = dir;
        name.clone_into(&mut rig.session);
    }
    let writer = Writer::with_tool(rig);
    if orchestrator {
        super::configure_role(&writer.tool);
    }
    if role_panel {
        writer.tmux(&[
            "set-environment",
            "-t",
            &writer.home,
            ae::tmux::OWNERSHIP_VARIABLE,
            &writer.home,
        ]);
        ae::watchdog_glue::touch_beat(&writer.tool.dir).expect("role watchdog beat");
    }
    configure_seat(&writer.tool, Some("0.177.4"), title);
    let pane = writer.console(chat);
    assert!(
        writer
            .tool
            .tmux(&[
                "resize-window",
                "-t",
                &writer.tool.pane,
                "-x",
                "720",
                "-y",
                "40"
            ])
            .0
    );
    if !chat {
        writer.raw(&pane, "i");
        writer.wait(&pane, "app composer", crate::app_mode::writing);
    }
    (writer, pane)
}

#[test]
fn terminal_chat_delivers_pane_fit_holds_once_in_order_when_idle() {
    let status = BUSY
        .find("\x1b[1m\x1b[38;2;128;128;128m•")
        .expect("measured Working status");
    let (writer, pane) = owner_with_frame(
        tui("bs-chat-pane-fit", &BUSY[status..]),
        true,
        &title_for(THREAD),
        true,
    );
    let rig = &writer.tool;
    writer.tmux(&["resize-window", "-t", &rig.pane, "-x", "80", "-y", "24"]);
    rig.frame_barrier();
    assert_eq!(
        writer
            .tmux(&[
                "display-message",
                "-t",
                &rig.pane,
                "-p",
                "#{pane_width}x#{pane_height}",
            ])
            .trim(),
        "80x24"
    );
    let working = writer.screen(&rig.pane);
    assert!(working.contains("Working (") && working.contains("Ask Codex to do anything"));

    let bodies = [BODY, "Then check the footer."];
    for (ahead, body) in bodies.into_iter().enumerate() {
        writer.raw(&pane, &format!("@lead {body}"));
        writer.key(&pane, "Enter");
        let expected =
            format!("queued ({ahead} ahead, waiting: too long for this pane to steer, Codex busy)");
        writer.wait(&pane, &expected, |screen| screen.contains(&expected));
    }
    rig.frame_barrier();
    assert!(writer.asks().is_empty());
    assert_no_input(rig);

    // Keep the pane small. Only finishing the turn releases the queue.
    append(
        &rollout_path(rig, THREAD),
        event_row(ACTIVE, "task_complete"),
    );
    fs::write(rig.scratch.join("control"), idle_frame(false))
        .expect("draw the ordinary idle frame");
    rig.frame_barrier();
    await_evidence(CARRY_WAIT, || (writer.asks().len() >= 2).then_some(()))
        .expect("the two held terminal asks opened at idle");
    rig.frame_barrier();

    let received = wire(rig);
    let (first, second) = received
        .strip_prefix(OPEN)
        .and_then(|both| both.strip_suffix(&format!("{CLOSE}\r")))
        .and_then(|both| both.split_once(&format!("{CLOSE}\r{OPEN}")))
        .expect("two bracketed pastes, each followed by Enter");
    assert!(!first.contains('\x1b') && !second.contains('\x1b'));
    let first_id = request_id(&first.replace('\r', "\n"), bodies[0]);
    let second_id = request_id(&second.replace('\r', "\n"), bodies[1]);
    assert_ne!(first_id, second_id);
    assert_eq!(rig.enter_count(), 2);
    assert_eq!(openings(rig), [first_id, second_id]);
    assert!(writer.asks().iter().all(|ask| ask.unverifiable.is_none()));
}

#[test]
fn web_app_and_chat_leave_an_existing_busy_human_draft_in_place() {
    let busy_draft = BUSY.replacen(PLACEHOLDER, HUMAN_DRAFT, 1).replace(
        "  \x1b[1m←\x1b[0m for agents · \x1b[1m?\x1b[0m for shortcuts",
        "  \x1b[1mtab\x1b[0m to queue message",
    );
    assert!(busy_draft.contains("to queue message"));
    let title = title_for(THREAD);
    let rig = web_with_frame(tui("bs-web-draft", &busy_draft), Some("0.177.4"), &title);
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), BODY);
    web.submit(&draft).expect(202, "state", "queued");
    await_queued(
        &web,
        &draft,
        "queued (0 ahead, waiting: draft) — its input box holds unsent text. Check the pane and \
         send or clear that text.",
    );
    assert!(matches!(super::lookup(&rig, &draft), super::Lookup::Absent));
    assert!(openings(&rig).is_empty());
    assert_no_input(&rig);
    assert_human_draft(&rig);

    for (tag, chat) in [("bs-app-draft", false), ("bs-chat-draft", true)] {
        let (writer, pane) = owner_with_frame(tui(tag, &busy_draft), chat, &title, true);
        writer.raw(&pane, &format!("@lead {BODY}"));
        writer.key(&pane, "Enter");
        writer.wait(&pane, "occupied composer", |screen| {
            screen.contains("waiting: draft")
        });
        assert!(writer.asks().is_empty());
        assert_no_input(&writer.tool);
        assert_human_draft(&writer.tool);
    }
}

#[test]
fn a_busy_codex_main_without_the_orchestrator_role_keeps_the_idle_wait() {
    for (tag, chat) in [("bs-app-local", false), ("bs-chat-local", true)] {
        // Give the non-orchestrator the other evidence as well. A launch stamp
        // by itself cannot make an ordinary main seat eligible.
        let (writer, pane) = owner_with_frame(tui(tag, BUSY), chat, &title_for(THREAD), false);
        writer.raw(&pane, &format!("@lead {BODY}"));
        writer.key(&pane, "Enter");
        writer.wait(&pane, "ordinary busy main seat", |screen| {
            screen.contains("waiting: busy")
        });
        assert!(writer.asks().is_empty());
        assert_no_input(&writer.tool);
    }
}

#[test]
fn measured_persistent_compaction_and_a_resting_status_keep_the_idle_wait() {
    // The compaction frame is a capture. The Resting status is a conservative
    // negative control using the synthetic shape in harness_state's tests.
    let resting = COMPACTING.replacen("Compacting context", "Resting", 1);
    for (tag, frame) in [("bs-compact", COMPACTING), ("bs-resting", resting.as_str())] {
        let rig = web_with_frame(tui(tag, frame), Some("0.177.4"), &title_for(THREAD));
        let web = Web::live(&rig, &TestClock::new(), 0);
        let draft = web.draft(&web.route(&rig), BODY);
        web.submit(&draft).expect(202, "state", "queued");
        await_queued(&web, &draft, "queued (0 ahead, waiting: busy)");
        assert!(matches!(super::lookup(&rig, &draft), super::Lookup::Absent));
        assert_no_input(&rig);
        assert!(openings(&rig).is_empty());
    }
}

#[test]
fn the_measured_persistent_working_frame_steers_and_requires_its_receipt() {
    let rig = web_with_frame(
        tui("bs-persistent", PERSISTENT),
        Some("0.177.4"),
        &title_for(THREAD),
    );
    let rollout = rollout_path(&rig, THREAD);
    let before_key = &PERSISTENT_ROLLOUT[..13705];
    assert!(before_key.ends_with('\n'));
    let bound = before_key.replacen("01a2764e-90db-7481-97f0-a0062ac45845", THREAD, 2);
    assert_eq!(bound.len(), 13705, "SETUP: keep the measured cursor");
    assert!(
        bound.ends_with('\n'),
        "SETUP: keep the cursor at a complete row"
    );
    let header = json::parse(bound.lines().next().expect("SETUP: rollout header"))
        .expect("SETUP: parse rollout header");
    let payload = header.get("payload").expect("SETUP: session metadata");
    for id in ["session_id", "id"] {
        assert_eq!(
            payload.get_str(id),
            Some(THREAD),
            "SETUP: bind {id} to the seat"
        );
    }
    fs::write(&rollout, bound).expect("bind the measured Persistent rollout to the fixture seat");
    let web = Web::live(&rig, &TestClock::new(), 0);
    let draft = web.draft(&web.route(&rig), BODY);
    web.submit(&draft).expect(202, "state", "queued");
    let payload = read_paste(&rig, true);
    let id = request_id(&payload, BODY);
    let wire_before_receipt = wire(&rig);
    web.submit(&draft).expect(202, "state", "sending");
    assert!(openings(&rig).is_empty());
    add_receipt(&rig, PERSISTENT_ROLLOUT, &payload);
    assert_eq!(confirmed(&web.wait_outcome(&draft), &rig), id);
    assert_eq!(openings(&rig), [id]);
    assert_wire(&rig, &wire_before_receipt);
}

#[test]
fn app_and_terminal_chat_wait_for_the_same_exact_rollout_evidence() {
    for chat in [false, true] {
        let (writer, pane) = owner_surface(
            if chat { "bs-chat" } else { "bs-app" },
            chat,
            &title_for(THREAD),
        );
        writer.raw(&pane, &format!("@lead {BODY}"));
        writer.key(&pane, "Enter");
        let payload = read_paste(&writer.tool, true);
        let id = request_id(&payload, BODY);
        let before = wire(&writer.tool);
        assert!(writer.asks().is_empty(), "the clear box is no receipt");
        add_receipt(&writer.tool, ACTIVE, &payload);
        await_evidence(CARRY_WAIT, || (!writer.asks().is_empty()).then_some(()))
            .expect("owner ask opened after the rollout receipt");
        let asks = writer.asks();
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].reference.as_deref(), Some(id.as_str()));
        assert_wire(&writer.tool, &before);
    }
}

#[test]
fn app_and_terminal_chat_hold_an_unbound_title_and_refuse_retry_after_paste() {
    for (tag, chat) in [("bs-app-held", false), ("bs-chat-held", true)] {
        let (writer, pane) = owner_surface(tag, chat, &title_for(OTHER_THREAD));
        writer.raw(&pane, &format!("@lead {BODY}"));
        writer.key(&pane, "Enter");
        writer.wait(
            &pane,
            "a different titled thread leaves the draft queued",
            |screen| screen.contains("waiting: busy"),
        );
        assert!(writer.tool.wire().is_empty());

        let after = title_for(OTHER_THREAD);
        writer
            .tool
            .arm_frame("onpaste", &format!("\x1b]2;{after}\x07{BUSY}"));
        assert!(
            writer
                .tool
                .tmux(&[
                    "select-pane",
                    "-t",
                    &writer.tool.pane,
                    "-T",
                    &title_for(THREAD)
                ])
                .0
        );
        let payload = read_paste(&writer.tool, false);
        let id = request_id(&payload, BODY);
        let before = wire(&writer.tool);
        writer.wait(
            &pane,
            "the changed title keeps the maybe-pasted head",
            |screen| screen.contains("may have landed"),
        );
        writer.raw(&pane, &format!("/retry {id}"));
        writer.key(&pane, "Enter");
        let refused = writer.wait(
            &pane,
            "retry is refused instead of asking for consent",
            |screen| screen.to_lowercase().contains("not resent"),
        );
        assert!(!refused.contains("may paste a second copy"), "{refused}");
        assert!(writer.asks().is_empty());
        assert_wire(&writer.tool, &before);
    }
}

fn assert_paused(web: &Web, draft: &super::Draft, id: &str) {
    await_evidence(CARRY_WAIT, || {
        let reply = web.submit(draft);
        assert_eq!(
            reply.status,
            202,
            "expected a held claim: {}",
            reply.value.render()
        );
        (reply.value.get_str("state") == Some("paused")).then(|| {
            reply.expect(202, "id", id);
            assert!(text(&reply.value, "words").contains("may have landed"));
        })
    })
    .expect("a possible paste with no receipt must pause");
}

fn reject_retry(web: &Web, draft: &super::Draft) {
    let body = Value::obj([
        ("nonce", Value::str(&draft.nonce)),
        ("step", Value::str("ask")),
    ]);
    let answer = super::post(web.addr, "/api/retry", &body, &web.token);
    assert_eq!(
        answer.status,
        409,
        "Retry must refuse after a possible paste: {}",
        answer.value.render()
    );
    assert!(text(&answer.value, "error").contains("check the orchestrator"));
}

#[test]
fn a_clear_box_and_invalid_rollout_records_pause_without_retyping() {
    let rig = web_rig("bs-lost", Some("0.177.4"), &title_for(THREAD));
    let clock = TestClock::new();
    let (hook, pause) = Pause::at(Cut::Claimed);
    let web = Web::with_hook(&rig, &clock, hook);
    let draft = web.draft(&web.route(&rig), BODY);
    web.submit(&draft).expect(202, "state", "queued");
    let claimed = pause.reached();
    // Build the stale row before releasing the claimed cut. The test verifies
    // byte equality against the independently observed wire before using it.
    let reply = ae::tracked::reply_command(&rig.dir, "tui", &claimed, "<your reply>");
    let stale = ae::provenance::first_line(
        &ae::provenance::peer("human:chat"),
        &ae::tracked::compose(ae::tracked::Kind::Ask, &claimed, "human:chat", BODY, &reply),
    );
    add_receipt(&rig, ACTIVE, &stale);
    pause.finish(Flow::Go);
    let payload = read_paste(&rig, true);
    let id = request_id(&payload, BODY);
    assert_eq!(id, claimed);
    assert_eq!(
        payload, stale,
        "the stale record must be byte-exact to test the cursor"
    );
    let before = wire(&rig);
    await_evidence(CARRY_WAIT, || {
        let (ok, frame) = rig.tmux(&["capture-pane", "-p", "-t", &rig.pane]);
        (ok && frame.contains("Ask Codex to do anything")).then_some(())
    })
    .expect("the fake cleared its composer on the one Enter");
    append(
        &rollout_path(&rig, OTHER_THREAD),
        &typed_row(ACTIVE, &payload),
    );
    add_receipt(
        &rig,
        ACTIVE,
        &payload.replace(BODY, "same request id, different text"),
    );
    add_receipt(&rig, FINISHED, &payload);
    let typed = typed_row(ACTIVE, &payload);
    append(
        &rollout_path(&rig, THREAD),
        &typed.replacen("\"role\":\"user\"", "\"role\":\"assistant\"", 1),
    );
    assert_paused(&web, &draft, &id);
    reject_retry(&web, &draft);
    assert!(
        matches!(super::lookup(&rig, &draft), super::Lookup::Known(claim) if claim.id == id && claim.outcome.is_none())
    );
    assert!(openings(&rig).is_empty());
    assert_wire(&rig, &before);
}

#[test]
fn a_restart_at_claim_paste_or_key_keeps_the_same_unknown_id() {
    use std::net::SocketAddr;
    use std::os::unix::process::ExitStatusExt as _;

    for (tag, count) in [
        ("bs-restart-claim", 0),
        ("bs-restart-paste", 1),
        ("bs-restart-key", 2),
    ] {
        let rig = web_rig(tag, Some("0.177.4"), &title_for(THREAD));
        let rollout = rollout_path(&rig, THREAD);
        let before_rollout = fs::read(&rollout).expect("rollout before the ask");
        let mut child = match count {
            0 => super::crashing_child(&rig, Cut::Claimed),
            1 => child_at_paste(&rig),
            _ => super::crashing_child(&rig, Cut::ReceiptWait),
        };
        let link = super::signal(&rig.scratch, "crash-link");
        let addr: SocketAddr = link
            .strip_prefix("http://")
            .and_then(|tail| tail.split_once('/'))
            .and_then(|(authority, _)| authority.parse().ok())
            .expect("loopback child link");
        let web = Web::login(addr, &link);
        let draft = web.draft(&web.route(&rig), BODY);
        let queued = web.submit(&draft);
        queued.expect(202, "state", "queued");
        let id = text(&queued.value, "id").to_owned();
        match count {
            0 => assert_eq!(super::signal(&rig.scratch, "crash-point"), id),
            1 => {
                super::signal(&rig.scratch, "paste-completed");
                assert_eq!(request_id(&read_paste(&rig, false), BODY), id);
            }
            _ => {
                // ReceiptWait parks the worker after Enter, before its first
                // rollout receipt read. The pane wire proves the actual input.
                assert_eq!(super::signal(&rig.scratch, "crash-point"), id);
                assert_eq!(request_id(&read_paste(&rig, true), BODY), id);
            }
        }
        let before = wire(&rig);
        assert_eq!(
            fs::read(&rollout).expect("rollout at the crash cut"),
            before_rollout,
            "the listener stopped before a receipt was supplied"
        );
        assert!(openings(&rig).is_empty());
        assert!(
            matches!(super::lookup(&rig, &draft), super::Lookup::Known(claim) if claim.id == id && claim.outcome.is_none())
        );
        child
            .kill()
            .expect("only the owned listener process is killed");
        let exited = crate::cli::bounded(child, CARRY_WAIT).expect("owned listener reaped");
        assert_eq!(exited.status.signal(), Some(9));
        let after = Web::live(&rig, &TestClock::new(), addr.port());
        let retry = after.submit(&draft);
        retry.expect(200, "outcome", "unknown");
        retry.expect(200, "words", UNKNOWN);
        retry.expect(200, "id", &id);
        assert!(openings(&rig).is_empty());
        assert_wire(&rig, &before);
    }
}

// Stop the transport at the paste return. It still invokes real private tmux;
// the fake never chooses the carry's next action and never writes a receipt.
const HOLD_AFTER_PASTE: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
my $tmux = $ENV{BS_REAL_TMUX};
my $root = $ENV{AE_WEB_CRASH_ROOT};
my @commands = grep { $_ eq 'paste-buffer' } @ARGV;
if (@commands) {
    system {$tmux} $tmux, @ARGV;
    die "private paste failed: $?" if $?;
    open(my $mark, '>', "$root/paste-completed") or die $!;
    print $mark "paste";
    close($mark) or die $!;
    # The listener is the direct parent that awaits transport. A bounded wait
    # also reaps this fixture if its assertion unwinds before killing the child.
    my $parent = getppid();
    for (1..900) {
        exit 1 if getppid() != $parent;
        select(undef, undef, undef, 0.05);
    }
    die "test did not terminate the listener at the paste cut";
}
exec {$tmux} $tmux, @ARGV;
die $!;
"#;

fn child_at_paste(rig: &Rig) -> crate::cli::OwnedChild {
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Stdio;

    let parent = std::env::var_os("PATH").expect("test PATH");
    let real_tmux = std::env::split_paths(&parent)
        .map(|dir| dir.join("tmux"))
        .find(|path| path.is_file())
        .expect("real tmux on PATH");
    let shim = rig.scratch.join("paste-cut-bin");
    fs::create_dir(&shim).expect("isolated transport shim directory");
    let executable = shim.join("tmux");
    fs::write(&executable, HOLD_AFTER_PASTE).expect("test-only transport wrapper");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))
        .expect("executable wrapper");
    crate::warm::script(&executable);
    let listener = std::env::current_exe().expect("test listener executable");
    let mut command = crate::cli::helper(&listener);
    let inherited = command
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .and_then(|(_, value)| value)
        .expect("isolated runner PATH");
    let path = std::env::join_paths(std::iter::once(shim).chain(std::env::split_paths(inherited)))
        .expect("prepend the wrapper to the isolated path");
    command
        .args([
            "--exact",
            "deliver::web_send_spec::crash_listener_child",
            "--ignored",
            "--nocapture",
        ])
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("AE_WEB_CRASH_ROOT", &rig.scratch)
        .env("AE_WEB_CRASH_POINT", Cut::Opened.word())
        .env("BS_REAL_TMUX", real_tmux)
        .env("PATH", path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the controlled listener")
}

#[test]
fn web_names_the_proved_steer_before_any_claim_or_input() {
    use ae::web::send::{Hooks, Point};
    use std::sync::{Arc, Mutex, mpsc};

    struct BeforeClaim {
        reached: mpsc::Sender<()>,
        proceed: Mutex<mpsc::Receiver<()>>,
    }
    impl Hooks for BeforeClaim {
        fn at(&self, point: Point) -> Flow {
            // Match the worker's observation without requiring its new enum
            // variant in the unchanged baseline used for RED.
            if format!("{point:?}").starts_with("Steering {") && self.reached.send(()).is_ok() {
                let _ = self
                    .proceed
                    .lock()
                    .expect("cut release")
                    .recv_timeout(CARRY_WAIT);
                return Flow::Halt;
            }
            Flow::Go
        }
    }
    let rig = web_rig("bs-words", Some("0.177.4"), &title_for(THREAD));
    let (reached, observed) = mpsc::channel();
    let (release, proceed) = mpsc::channel();
    let hooks = Arc::new(BeforeClaim {
        reached,
        proceed: Mutex::new(proceed),
    });
    let web = Web::with_hook(&rig, &TestClock::new(), hooks);
    let draft = web.draft(&web.route(&rig), BODY);
    web.submit(&draft).expect(202, "state", "queued");
    let steering = observed.recv_timeout(CARRY_WAIT);
    if steering.is_err() {
        drop(release);
        panic!("the busy eligible draft never reached the steer cut");
    }
    let queued = web.submit(&draft);
    let unclaimed = matches!(super::lookup(&rig, &draft), super::Lookup::Absent);
    let before = wire(&rig);
    let _ = release.send(());
    // Release before assertions, so the failing fixture can shut down cleanly.
    queued.expect(202, "state", "queued");
    queued.expect(
        202,
        "words",
        "queued (0 ahead, waiting: busy — will steer the running turn)",
    );
    assert!(
        unclaimed && before.is_empty(),
        "the prediction cut precedes custody and input"
    );
}

#[path = "busy_send_recovery_spec.rs"]
mod recovery_spec;

#[path = "codex_admit_spec.rs"]
mod codex_admit_spec;
