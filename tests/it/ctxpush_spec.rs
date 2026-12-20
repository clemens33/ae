//! The actual stepped watchdog, styled composers, submitted pointers, and ae list.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the fixture owns private tmux panes, receipts, and launch records"
)]

use super::app_writer_spec::Rig;
use super::cli::ae;
use super::orchrename_charter_spec::{
    declare_for, prepare_launch, start_watchdog, turn_fixture, turn_fixture_on,
};
use super::relay_chat_spec::events;
use ae::events::Event;
use ae::harness_state::{HarnessState, classify};
use ae::tool::ToolKind;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const ACTION: &str = "instructions-update";
const HEAD: &str = "INSTRUCTIONS UPDATE (ae ";
const CHARTER_HEAD: &str = "CHARTER UPDATE (ae ";
const CURRENT_CHARTER: u32 = 13;
const SILENT: &str = "Read the body fully and adopt it silently. Keep your current task and declared state. Do not re-ask the owner or answer a closed question.";
const INITIAL: &str = "The opening configuration of the fixture.";
const A: &str = "The first changed instructions of the fixture.";
const B: &str = "The second changed instructions of the fixture.";
const FOOTER: &str = "  gpt-6-sol high · ~/x";

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("read private fixture evidence")
}

fn command(rig: &Rig, argv: &[&str]) -> String {
    let output = ae()
        .args(argv)
        .env("HOME", &rig.root)
        .env("AE_HOME", &rig.root)
        .env("CONFIG_FILE", rig.root.join("config"))
        .env("TMUX_TMPDIR", &rig.root)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.socket)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .output()
        .expect("run ae against the fixture only");
    assert!(output.status.success(), "{argv:?}: {output:?}");
    String::from_utf8(output.stdout).expect("fixture output is UTF-8")
}

fn render(rig: &Rig, slot: &str, overlay: &Path) -> String {
    let work_dir = rig.root.canonicalize().expect("fixture work directory");
    command(
        rig,
        &[
            "_context",
            &rig.tool.dir.to_string_lossy(),
            &rig.home,
            &work_dir.to_string_lossy(),
            slot,
            "--global",
            &rig.root.join("config").to_string_lossy(),
            "--local",
            &overlay.to_string_lossy(),
        ],
    )
}

fn write_prompt(overlay: &Path, prompt: &str) {
    fs::write(overlay, format!("[prompt]\ninstructions = \"{prompt}\"\n"))
        .expect("publish a new private workspace prompt");
}

fn recorded(rig: &Rig, slot: &str, launch: &str) -> Option<String> {
    ae::meta::instructions_held(read(&rig.tool.dir.join("meta")).as_bytes(), slot, launch)
        .map(str::to_owned)
}

fn seed_start(rig: &Rig, slot: &str, launch: &str, document: &str) -> String {
    let hash = ae::install::sha256_hex(document.as_bytes());
    let meta = rig.tool.dir.join("meta");
    fs::write(
        &meta,
        format!("{}instructions.{slot}={launch}:{hash}\n", read(&meta)),
    )
    .expect("record the known render of this fixture launch");
    hash
}

fn lead_config(rig: &Rig) -> PathBuf {
    let global = rig.root.join("config");
    let overlay = rig.root.join("project.config");
    fs::write(
        &global,
        "[profiles]\nfixture = \"codex\"\n[workspace]\nquota = off\nauto_upgrade = off\n",
    )
    .expect("local harness profile and no external quota tools");
    write_prompt(&overlay, INITIAL);
    let meta = rig.tool.dir.join("meta");
    fs::write(
        &meta,
        format!(
            "{}profile.main=fixture\nprofile.worker.0=fixture\nwork_dir={}\nconfig={}\n\
             local_config={}\nmain_pane={}\nsweep_sec=0\n",
            read(&meta),
            rig.root
                .canonicalize()
                .expect("fixture work directory")
                .display(),
            global.display(),
            overlay.display(),
            rig.tool.pane,
        ),
    )
    .expect("record the leads' launch inputs");
    overlay
}

fn expect_stale(rig: &Rig, agents: &[&str]) {
    let listed = command(rig, &["list"]);
    assert!(
        listed.lines().any(|line| {
            let mut cells = line.split_whitespace();
            cells.next() == Some(rig.home.as_str()) && cells.next() == Some("running")
        }),
        "the fixture session must be running: {listed}"
    );
    let meta = ae::meta::Meta::parse(&read(&rig.tool.dir.join("meta")));
    let mut stale = 0;
    for seat in meta.roster() {
        let line = listed
            .lines()
            .find(|line| line.split_whitespace().next() == Some(seat.name.as_str()))
            .unwrap_or_else(|| panic!("the list must show {}: {listed}", seat.name));
        let flagged =
            line.contains("instructions stale") || line.contains("instructions unverified");
        stale += usize::from(flagged);
        assert!(
            !line.contains("fix that first"),
            "{} must have a renderable fixture: {line}",
            seat.name
        );
        assert_eq!(
            flagged,
            agents.contains(&seat.name.as_str()),
            "unexpected instructions status: {line}"
        );
    }
    assert_eq!(
        stale,
        agents.len(),
        "every expected stale seat must be present: {listed}"
    );
}

fn receipt(rig: &Rig, prefix: &str) -> (String, usize) {
    let submitted = read(&rig.root.join(format!("{prefix}received")));
    let enters = read(&rig.root.join(format!("{prefix}enters")));
    (submitted, enters.lines().count())
}

fn rows(rig: &Rig, action: &str) -> Vec<Event> {
    events(&rig.tool.dir)
        .into_iter()
        .filter(|event| event.action == action)
        .collect()
}

fn declarations(rig: &Rig) -> Vec<Event> {
    events(&rig.tool.dir)
        .into_iter()
        .filter(|event| event.action == "state" && event.declared_state().is_some())
        .collect()
}

fn submitted_render(
    rig: &Rig,
    before: &(String, usize),
    prefix: &str,
    heading: &str,
    expected: &str,
) {
    let (after, enters) = receipt(rig, prefix);
    assert_eq!(enters, before.1 + 1, "one Enter for {heading}: {after:?}");
    let pointer = after
        .strip_prefix(&before.0)
        .expect("the new receipt follows the earlier receipts");
    assert!(
        pointer.contains(heading) && pointer.len() <= 300,
        "{pointer:?}"
    );
    let (bytes, tail) = pointer
        .split_once(" B in your session dir: messages/")
        .expect("a relative saved-body pointer");
    let (_, bytes) = bytes
        .split_once("LONG BODY ")
        .expect("the pointer reports its byte count");
    let (name, _) = tail
        .split_once(" — ")
        .expect("the pointer names the saved file");
    assert_eq!(
        Path::new(name).file_name().and_then(|part| part.to_str()),
        Some(name)
    );
    let body = read(&rig.tool.dir.join("messages").join(name));
    assert_eq!(bytes.parse::<usize>().expect("body size"), body.len());
    let payload = body
        .strip_prefix("⟦ae:ctx⟧\n")
        .expect("the saved context envelope");
    let (head, document) = payload
        .split_once('\n')
        .expect("one heading before the render");
    assert!(
        head.starts_with(heading) && head.contains(SILENT),
        "{head:?}"
    );
    assert!(
        head.contains("OWNER STANDING RULES") && head.contains("stays in force"),
        "{head:?}"
    );
    assert!(
        document.strip_prefix('\n').unwrap_or(document) == expected,
        "the body must carry the complete unchanged render"
    );
    eprintln!(
        "{heading} pointer {} bytes, body {} bytes",
        pointer.len(),
        body.len()
    );
}

fn readiness(rig: &Rig, pane: &str, prefix: &str, busy: bool) {
    let flag = rig.root.join(format!("{prefix}control.busy"));
    let (state, line) = if busy {
        fs::write(flag, []).expect("draw the working frame");
        (HarnessState::Busy, "Working (3s")
    } else {
        fs::remove_file(flag).expect("draw the idle frame");
        (HarnessState::Idle, "Fixture finished")
    };
    rig.key(pane, "C-u");
    rig.wait(
        pane,
        "the fake drew the requested empty composer frame",
        |screen| screen.contains(line) && classify(screen, ToolKind::Codex) == state,
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one stepped lead-pair and revert scenario"
)]
fn a_changed_render_reaches_each_idle_lead_once_and_a_landed_revert_is_owed() {
    let rig = Rig::new("ctx-pair");
    turn_fixture(&rig);
    let peer = rig.tmux(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &rig.home,
    ]);
    let peer = peer.trim();
    rig.tmux(&["set-option", "-p", "-t", peer, "@ae_slot", "worker.0"]);
    rig.tmux(&["set-option", "-p", "-t", peer, "@ae_agent", "colead"]);
    turn_fixture_on(&rig, peer, "peer-", FOOTER, HarnessState::Idle);
    let overlay = lead_config(&rig);
    for (slot, launch) in [("main", "tok-rig"), ("worker.0", "tok-peer")] {
        let document = render(&rig, slot, &overlay);
        assert!(document.contains(INITIAL));
        seed_start(&rig, slot, launch, &document);
    }
    let main = &rig.tool.pane;
    declare_for(&rig, main, "done");
    declare_for(&rig, peer, "waiting-user");
    let declared = declarations(&rig);
    assert_eq!(declared.len(), 2);
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    expect_stale(&rig, &[]);
    assert!(rows(&rig, ACTION).is_empty());
    let empty = (String::new(), 0);
    assert_eq!(receipt(&rig, ""), empty);
    assert_eq!(receipt(&rig, "peer-"), empty);

    write_prompt(&overlay, A);
    readiness(&rig, main, "", true);
    readiness(&rig, peer, "peer-", true);
    let main_busy = rig.screen(main);
    let peer_busy = rig.screen(peer);
    stepper.step();
    expect_stale(&rig, &["lead", "colead"]);
    assert!(rows(&rig, ACTION).is_empty());
    assert_eq!(receipt(&rig, ""), empty);
    assert_eq!(receipt(&rig, "peer-"), empty);
    assert_eq!(rig.screen(main), main_busy);
    assert_eq!(rig.screen(peer), peer_busy);

    readiness(&rig, main, "", false);
    stepper.step();
    let updates = rows(&rig, ACTION);
    assert_eq!(
        updates.len(),
        1,
        "the main lead was the only idle lead: {updates:?}"
    );
    assert_eq!(updates[0].target_slot.value(), Some("main"));
    assert_eq!(
        updates[0].summary.as_deref(),
        Some("instructions update delivered")
    );
    submitted_render(&rig, &empty, "", HEAD, &render(&rig, "main", &overlay));
    assert_eq!(receipt(&rig, "peer-"), empty);
    expect_stale(&rig, &["colead"]);

    readiness(&rig, peer, "peer-", false);
    stepper.step();
    let updates = rows(&rig, ACTION);
    assert_eq!(updates.len(), 2);
    assert_eq!(updates[1].target_slot.value(), Some("worker.0"));
    assert_eq!(
        updates[1].summary.as_deref(),
        Some("instructions update delivered")
    );
    submitted_render(
        &rig,
        &empty,
        "peer-",
        HEAD,
        &render(&rig, "worker.0", &overlay),
    );
    assert_eq!(declarations(&rig), declared);
    expect_stale(&rig, &[]);
    stepper.step();
    assert_eq!(rows(&rig, ACTION), updates);
    assert_eq!(receipt(&rig, "").1, 1);
    assert_eq!(receipt(&rig, "peer-").1, 1);

    declare_for(&rig, peer, "working");
    for prompt in [B, A] {
        let before = receipt(&rig, "");
        let before_count = rows(&rig, ACTION).len();
        write_prompt(&overlay, prompt);
        stepper.step();
        submitted_render(&rig, &before, "", HEAD, &render(&rig, "main", &overlay));
        assert_eq!(rows(&rig, ACTION).len(), before_count + 1);
        stepper.step();
        assert_eq!(rows(&rig, ACTION).len(), before_count + 1);
        assert_eq!(receipt(&rig, "").1, before.1 + 1);
        assert_eq!(receipt(&rig, "peer-").1, 1);
    }
    expect_stale(&rig, &[]);
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "both uncertainty sequences reuse one stepped launch"
)]
fn an_uncertain_a_survives_a_refused_b_without_claiming_a_is_current() {
    let rig = Rig::new("ctx-uncertain");
    turn_fixture(&rig);
    // Use a single pane. Neither a missing peer nor an unrelated state may
    // account for the refusal and the duplicate suppression in this test.
    let meta = rig.tool.dir.join("meta");
    let solo = read(&meta).replace("layout=lead-pair", "layout=vertical");
    let solo: String = solo
        .split_inclusive('\n')
        .filter(|line| !line.contains(".worker.0="))
        .collect();
    fs::write(&meta, solo).expect("record a solo lead");
    let overlay = lead_config(&rig);
    let confirmed = seed_start(&rig, "main", "tok-rig", &render(&rig, "main", &overlay));
    let main = &rig.tool.pane;
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    expect_stale(&rig, &[]);
    declare_for(&rig, main, "done");

    write_prompt(&overlay, A);
    let swallow = rig.root.join("control.swallow");
    fs::write(&swallow, []).expect("leave the first pasted pointer in the box after Enter");
    stepper.step();
    let uncertain = rows(&rig, ACTION);
    assert_eq!(uncertain.len(), 1, "{uncertain:?}");
    assert!(
        uncertain[0]
            .summary
            .as_deref()
            .is_some_and(|text| text.contains("unconfirmed"))
    );
    assert!(
        rig.screen(main).contains(HEAD),
        "the pointer remains in the box"
    );
    assert!(receipt(&rig, "").0.is_empty());
    assert_eq!(
        recorded(&rig, "main", "tok-rig").as_deref(),
        Some(confirmed.as_str())
    );
    expect_stale(&rig, &["lead"]);
    fs::remove_file(&swallow).expect("subsequent submissions can land");
    rig.key(main, "C-u");
    rig.wait(
        main,
        "positive idle again after clearing the pointer",
        |screen| classify(screen, ToolKind::Codex) == HarnessState::Idle,
    );
    let before = receipt(&rig, "");
    stepper.step();
    assert_eq!(rows(&rig, ACTION), uncertain);
    assert_eq!(receipt(&rig, ""), before);

    write_prompt(&overlay, B);
    let locks = rig.root.join("sessions/.locks");
    fs::create_dir_all(&locks).expect("private send lock directory");
    let lock = ae::store::lock(
        &locks.join(format!("send-lock-{}", main.replace('%', "_"))),
        Duration::ZERO,
    )
    .expect("obstruct the real target lock");
    stepper.step();
    assert!(read(&rig.root.join("charter-watchdog.err")).contains("the target lock is held"));
    drop(lock);
    assert_eq!(
        rows(&rig, ACTION),
        uncertain,
        "a BeforeSubmit refusal writes no update row"
    );
    assert_eq!(receipt(&rig, ""), before);
    assert_eq!(
        recorded(&rig, "main", "tok-rig").as_deref(),
        Some(confirmed.as_str())
    );

    write_prompt(&overlay, A);
    let attempts = rows(&rig, ACTION);
    stepper.step();
    assert_eq!(
        rows(&rig, ACTION),
        attempts,
        "the A paste remains uncertain after B's refusal"
    );
    assert_eq!(receipt(&rig, ""), before);
    expect_stale(&rig, &["lead"]);

    write_prompt(&overlay, B);
    stepper.step();
    submitted_render(&rig, &before, "", HEAD, &render(&rig, "main", &overlay));
    expect_stale(&rig, &[]);

    // B is confirmed. A may have landed again. Restoring B while the box
    // still holds A must not report B current from the old confirmation.
    let confirmed_b = ae::install::sha256_hex(render(&rig, "main", &overlay).as_bytes());
    write_prompt(&overlay, A);
    fs::write(&swallow, []).expect("hold the second uncertain paste in the box");
    let count = rows(&rig, ACTION).len();
    stepper.step();
    assert_eq!(rows(&rig, ACTION).len(), count + 1);
    assert!(rig.screen(main).contains(HEAD));
    assert_eq!(
        recorded(&rig, "main", "tok-rig").as_deref(),
        Some(confirmed_b.as_str())
    );
    write_prompt(&overlay, B);
    expect_stale(&rig, &["lead"]);
    let before = receipt(&rig, "");
    stepper.step();
    assert_eq!(rows(&rig, ACTION).len(), count + 1);
    assert_eq!(receipt(&rig, ""), before);
    expect_stale(&rig, &["lead"]);

    fs::remove_file(swallow).expect("enable the corrective submit");
    rig.key(main, "C-u");
    rig.wait(
        main,
        "empty composer before the corrective turn",
        |screen| classify(screen, ToolKind::Codex) == HarnessState::Idle,
    );
    stepper.step();
    submitted_render(&rig, &before, "", HEAD, &render(&rig, "main", &overlay));
    expect_stale(&rig, &[]);
    assert_eq!(rows(&rig, ACTION).len(), count + 2);
    stepper.step();
    assert_eq!(rows(&rig, ACTION).len(), count + 2);
    assert_eq!(receipt(&rig, "").1, before.1 + 1);
}

#[test]
fn a_changed_render_skips_all_idle_workers_in_a_vertical_layout() {
    let rig = Rig::new("ctx-workers");
    turn_fixture(&rig);
    let overlay = lead_config(&rig);
    let meta = rig.tool.dir.join("meta");
    let record = read(&meta).replace("layout=lead-pair\n", "layout=vertical\n");
    fs::write(&meta, record).expect("ordinary vertical layout");
    let mut workers = Vec::new();
    for (slot, agent, launch, prefix) in [
        ("worker.0", "colead", "tok-peer", "worker-zero-"),
        ("worker.1", "worker", "tok-worker", "worker-one-"),
        ("spawned.0", "scout", "tok-scout", "scout-"),
    ] {
        if slot != "worker.0" {
            fs::write(
                &meta,
                format!(
                    "{}seat.{slot}={agent}\nagent_bin.{slot}=codex\nlaunch_id.{slot}={launch}\n\
                     profile.{slot}=fixture\n",
                    read(&meta)
                ),
            )
            .expect("record a non-lead seat");
        }
        let pane = rig
            .tmux(&[
                "new-window",
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-t",
                &rig.home,
            ])
            .trim()
            .to_owned();
        rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", slot]);
        rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", agent]);
        turn_fixture_on(&rig, &pane, prefix, FOOTER, HarnessState::Idle);
        declare_for(&rig, &pane, "done");
        let before = render(&rig, slot, &overlay);
        let held = seed_start(&rig, slot, launch, &before);
        let screen = rig.screen(&pane);
        workers.push((slot, launch, prefix, pane, screen, held));
    }
    let before = render(&rig, "main", &overlay);
    seed_start(&rig, "main", "tok-rig", &before);
    declare_for(&rig, &rig.tool.pane, "done");
    assert_eq!(declarations(&rig).len(), 4);
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();

    write_prompt(&overlay, A);
    for (slot, _, _, _, _, held) in &workers {
        let wanted = render(&rig, slot, &overlay);
        assert!(wanted.contains(A), "{slot} must have a changed render");
        assert_ne!(&ae::install::sha256_hex(wanted.as_bytes()), held);
    }
    stepper.steps(2);
    let empty = (String::new(), 0);
    for (slot, launch, prefix, pane, screen, held) in workers {
        assert_eq!(receipt(&rig, prefix), empty, "{slot} got a turn");
        assert_eq!(rig.screen(&pane), screen, "{slot} received a paste");
        assert_eq!(recorded(&rig, slot, launch), Some(held), "{slot} stamp");
    }
    let updates = rows(&rig, ACTION);
    assert_eq!(
        updates.len(),
        1,
        "only the main lead is eligible: {updates:?}"
    );
    assert_eq!(updates[0].target_slot.value(), Some("main"));
    submitted_render(&rig, &empty, "", HEAD, &render(&rig, "main", &overlay));
}

#[test]
fn an_orchestrator_with_current_charter_gets_the_full_current_core_render() {
    let rig = Rig::new("ctx-orchestrator");
    turn_fixture(&rig);
    let global = rig.root.join("config");
    let meta = rig.tool.dir.join("meta");
    prepare_launch(&rig, &global, &meta);
    let version = CURRENT_CHARTER;
    let record = read(&meta).replace("charter.main=3\n", &format!("charter.main={version}\n"));
    fs::write(&meta, format!("{record}sweep_sec=0\n"))
        .expect("charter current and no overview turn");
    let overlay = rig.root.join("orchestrator.config");
    let current = render(&rig, "main", &overlay);
    assert!(current.contains("You are the owner's chief of staff across the ae fleet"));
    let older = current.replace(
        "You are in an ae multi-agent workspace.",
        "The previous core had a different introduction.",
    );
    assert_ne!(
        older, current,
        "the prior core rendered different bytes with the same charter"
    );
    seed_start(&rig, "main", "tok-rig", &older);
    let (_watchdog, mut stepper) = start_watchdog(&rig, &global);
    stepper.ready();
    expect_stale(&rig, &["lead"]);
    let before = receipt(&rig, "");
    declare_for(&rig, &rig.tool.pane, "done");
    stepper.step();
    let charter = rows(&rig, "charter-update");
    assert_eq!(
        charter.len(),
        1,
        "a current charter does not settle a stale render"
    );
    assert_eq!(
        charter[0].summary.as_deref(),
        Some("charter update delivered")
    );
    assert!(rows(&rig, ACTION).is_empty());
    submitted_render(&rig, &before, "", CHARTER_HEAD, &current);
    expect_stale(&rig, &[]);
    assert!(read(&meta).contains(&format!("charter.main={version}\n")));
    stepper.step();
    assert_eq!(rows(&rig, "charter-update"), charter);
    assert_eq!(receipt(&rig, "").1, before.1 + 1);
}

#[test]
fn an_owed_reseat_continuation_precedes_the_orchestrators_context_update() {
    let rig = Rig::new("ctx-reseat");
    turn_fixture(&rig);
    let global = rig.root.join("config");
    let meta = rig.tool.dir.join("meta");
    prepare_launch(&rig, &global, &meta);
    let launch = "026b6425-1491-44b4-a183-7865176c6d67";
    let record = read(&meta).replace("tok-rig\n", &format!("{launch}\n"));
    fs::write(
        &meta,
        format!("{record}sweep_sec=0\nreseat_continuation.main=owed:kept:{launch}\n"),
    )
    .expect("record an owed continuation for the current orchestrator launch");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), rig.tool.dir.join("send"))
        .expect("the real send helper in this private session");
    assert_eq!(
        ae::meta::reseat_continuation(read(&meta).as_bytes())
            .expect("the owed continuation binds to the current launch")
            .phase,
        ae::meta::ContinuationPhase::Owed
    );
    declare_for(&rig, &rig.tool.pane, "done");
    let (_watchdog, mut stepper) = start_watchdog(&rig, &global);
    stepper.ready();
    let before = receipt(&rig, "");
    assert_eq!(
        before.0.matches("Restore your state first").count(),
        1,
        "the continuation gets the first cycle: {:?}\n{}",
        before.0,
        read(&rig.root.join("charter-watchdog.err")),
    );
    assert!(ae::meta::reseat_continuation(read(&meta).as_bytes()).is_none());
    assert!(rows(&rig, "charter-update").is_empty());
    assert!(rows(&rig, ACTION).is_empty());
    assert_eq!(before.1, 1);
    assert!(!before.0.contains(CHARTER_HEAD));
    assert!(!before.0.contains(HEAD));

    declare_for(&rig, &rig.tool.pane, "done");
    stepper.step();
    let overlay = rig.root.join("orchestrator.config");
    submitted_render(
        &rig,
        &before,
        "",
        CHARTER_HEAD,
        &render(&rig, "main", &overlay),
    );
    assert_eq!(rows(&rig, "charter-update").len(), 1);
    assert_eq!(
        receipt(&rig, "")
            .0
            .matches("Restore your state first")
            .count(),
        1
    );
}

#[test]
fn an_unconfirmed_new_charter_turn_suppresses_only_its_render() {
    let rig = Rig::new("ctx-charter-uncertain");
    turn_fixture(&rig);
    let global = rig.root.join("config");
    let meta = rig.tool.dir.join("meta");
    prepare_launch(&rig, &global, &meta);
    fs::write(&meta, format!("{}sweep_sec=0\n", read(&meta))).expect("no overview turn");
    let (_watchdog, mut stepper) = start_watchdog(&rig, &global);
    stepper.ready();
    let pane = &rig.tool.pane;
    declare_for(&rig, pane, "done");
    let swallow = rig.root.join("control.swallow");
    fs::write(&swallow, []).expect("leave the first charter pointer in the box");
    stepper.step();
    let uncertain = rows(&rig, "charter-update");
    assert_eq!(uncertain.len(), 1);
    assert!(
        uncertain[0]
            .summary
            .as_deref()
            .is_some_and(|text| text.contains("unconfirmed"))
    );
    assert!(rig.screen(pane).contains(CHARTER_HEAD));
    assert!(read(&meta).contains("charter.main=3\n"));
    expect_stale(&rig, &["lead"]);
    fs::remove_file(swallow).expect("later submits can land");
    rig.key(pane, "C-u");
    rig.wait(
        pane,
        "empty composer after clearing the uncertain turn",
        |screen| classify(screen, ToolKind::Codex) == HarnessState::Idle,
    );
    let before = receipt(&rig, "");
    stepper.step();
    assert_eq!(rows(&rig, "charter-update"), uncertain);
    assert_eq!(receipt(&rig, ""), before);

    let overlay = rig.root.join("orchestrator.config");
    let original = read(&overlay);
    let (prompt, end) = original
        .rsplit_once("\n\"\"\"")
        .expect("current charter prompt delimiter");
    fs::write(&overlay, format!("{prompt}\n{B}\n\"\"\"{end}"))
        .expect("change the render without changing the charter version");
    stepper.step();
    submitted_render(
        &rig,
        &before,
        "",
        CHARTER_HEAD,
        &render(&rig, "main", &overlay),
    );
    expect_stale(&rig, &[]);
    assert_eq!(rows(&rig, "charter-update").len(), 2);
    assert!(read(&meta).contains(&format!("charter.main={CURRENT_CHARTER}\n")));
    stepper.step();
    assert_eq!(rows(&rig, "charter-update").len(), 2);
}
