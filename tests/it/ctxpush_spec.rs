//! The actual stepped watchdog, styled composers, submitted pointers, and ae list.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the fixture owns private tmux panes, receipts, and launch records"
)]

use super::app_writer_spec::Rig;
use super::cli::ae;
use super::orchrename_charter_spec::{
    declare_for, prepare_launch, start_watchdog, start_watchdog_on_channel, turn_fixture,
    turn_fixture_on,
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
const CURRENT_CHARTER: u32 = 16;
const SILENT: &str = "Read the body fully and adopt it silently. Keep your current task and declared state. Do not re-ask the owner or answer a closed question.";
/// The order every lead and colead reads, a literal here and never read back
/// from the renderer.
const ORDER: &str = "You are responsible that the orchestrator runs. When it is stopped, does not answer or wrote nothing for hours, look at its window or `ae list` once, then restart it at once with `ae orchestrator --restart --reason '<why>'`, without asking anybody. If ae refuses, add `--interrupt` only after you saw that the turn makes no progress, and `--new-conversation` only when ae says that the old conversation cannot be kept, and tell the owner afterwards what was lost. Do not restart it when somebody stopped it on purpose. After each restart send it one message with `send ae/orchestrator '<text>'` and ask in it for an answer: ae only records it, and the orchestrator reads it after its next overview turn. It is repaired only when it has answered or written anything else after the restart. A limit line proves nothing alone, because an old one can stay on the screen. If its box is empty and nothing else holds it, ae tries one turn about two minutes after the restart. When it has written nothing 15 minutes after the restart and a usage limit line stands, move it yourself with `ae reseat <its session> <its seat> --using <profile>` to a profile that is not at its limit. When ae refuses the move, or no limit line stands, tell the owner what its window shows and that one line typed into its window starts a turn.";
/// How the order ended in the release before.
const OLD_END: &str = "Do not restart it when somebody stopped it on purpose, or when it stands at a usage limit: there ae moves it if the settings allow it. When it still stands there after 15 minutes, tell the owner.";
const INITIAL: &str = "The opening configuration of the fixture.";
const A: &str = "The first changed instructions of the fixture.";
const B: &str = "The second changed instructions of the fixture.";
const FOOTER: &str = "  gpt-6-sol high · ~/x";

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("read private fixture evidence")
}

pub(super) fn command(rig: &Rig, argv: &[&str]) -> String {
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

pub(super) fn render(rig: &Rig, slot: &str, overlay: &Path) -> String {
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

pub(super) fn write_prompt(overlay: &Path, prompt: &str) {
    fs::write(overlay, format!("[prompt]\ninstructions = \"{prompt}\"\n"))
        .expect("publish a new private workspace prompt");
}

fn recorded(rig: &Rig, slot: &str, launch: &str) -> Option<String> {
    ae::meta::instructions_held(read(&rig.tool.dir.join("meta")).as_bytes(), slot, launch)
        .map(str::to_owned)
}

pub(super) fn seed_start(rig: &Rig, slot: &str, launch: &str, document: &str) -> String {
    let hash = ae::install::sha256_hex(document.as_bytes());
    let meta = rig.tool.dir.join("meta");
    fs::write(
        &meta,
        format!("{}instructions.{slot}={launch}:{hash}\n", read(&meta)),
    )
    .expect("record the known render of this fixture launch");
    hash
}

pub(super) fn lead_config(rig: &Rig) -> PathBuf {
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
        let flagged = line.contains("instructions stale")
            || line.contains("instructions unverified")
            || line.contains("instructions not proved")
            || line.contains("instructions unknown")
            || line.contains("instructions spend policy changed");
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
    if heading == HEAD {
        let first = format!("{HEAD}{}): {ORDER} ", ae::shape::VERSION);
        assert!(head.starts_with(&first), "{head:?}");
    } else {
        assert!(!payload.contains(ORDER), "the order is for leads alone");
    }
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
    assert_eq!(
        command(&rig, &["list"])
            .matches("instructions not proved")
            .count(),
        2
    );
    expect_stale(&rig, &["lead", "colead"]);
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
    expect_stale(&rig, &["lead", "colead"]);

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
    expect_stale(&rig, &["lead", "colead"]);
    stepper.step();
    assert_eq!(rows(&rig, ACTION), updates);
    assert_eq!(receipt(&rig, "").1, 1);
    assert_eq!(receipt(&rig, "peer-").1, 1);

    // A colead that works gets each change too, one cycle after the main lead.
    declare_for(&rig, peer, "working");
    for prompt in [B, A] {
        let before = receipt(&rig, "");
        let peer_before = receipt(&rig, "peer-");
        let before_count = rows(&rig, ACTION).len();
        write_prompt(&overlay, prompt);
        stepper.step();
        submitted_render(&rig, &before, "", HEAD, &render(&rig, "main", &overlay));
        assert_eq!(rows(&rig, ACTION).len(), before_count + 1);
        assert_eq!(receipt(&rig, "peer-"), peer_before, "one turn per cycle");
        stepper.step();
        submitted_render(
            &rig,
            &peer_before,
            "peer-",
            HEAD,
            &render(&rig, "worker.0", &overlay),
        );
        assert_eq!(rows(&rig, ACTION).len(), before_count + 2);
        stepper.step();
        assert_eq!(rows(&rig, ACTION).len(), before_count + 2);
        assert_eq!(receipt(&rig, "").1, before.1 + 1);
        assert_eq!(receipt(&rig, "peer-").1, peer_before.1 + 1);
    }
    expect_stale(&rig, &["lead", "colead"]);
}

/// The seat the owner's order is for: a lead that never declares `done`. Its
/// launch holds the text of the previous release. A running turn and a draft
/// hold the turn, an empty idle box takes it once in every other state.
#[test]
fn a_lead_that_never_declares_done_gets_the_order_once_at_an_empty_idle_box() {
    const DRAFT: &str = "An unfinished owner draft of the fixture.";
    let rig = Rig::new("ctx-never-done");
    turn_fixture(&rig);
    let overlay = solo_config(&rig);
    let current = render(&rig, "main", &overlay);
    assert_eq!(current.matches(ORDER).count(), 1, "{current}");
    let at = ORDER.find("Do not restart it when").expect("the end");
    let previous = current.replace(&ORDER[at..], OLD_END);
    assert_ne!(previous, current, "the release before said something else");
    seed_start(&rig, "main", "tok-rig", &previous);
    let main = &rig.tool.pane;
    readiness(&rig, main, "", true);
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    stepper.step();
    let empty = (String::new(), 0);
    assert_eq!(receipt(&rig, ""), empty, "a running turn holds the update");

    readiness(&rig, main, "", false);
    rig.raw(main, DRAFT);
    rig.wait(main, "a draft in the idle box", |screen| {
        screen.contains(DRAFT)
    });
    stepper.step();
    assert_eq!(receipt(&rig, ""), empty, "a draft holds the update");
    assert!(rig.screen(main).contains(DRAFT), "the draft survives");
    rig.key(main, "C-u");
    rig.wait(main, "an empty idle box", |screen| {
        !screen.contains(DRAFT) && classify(screen, ToolKind::Codex) == HarnessState::Idle
    });
    assert!(rows(&rig, ACTION).is_empty());

    assert!(declarations(&rig).is_empty(), "the seat declared nothing");
    stepper.step();
    submitted_render(&rig, &empty, "", HEAD, &current);
    assert_eq!(
        recorded(&rig, "main", "tok-rig"),
        Some(ae::install::sha256_hex(current.as_bytes()))
    );
    stepper.step();
    assert_eq!(rows(&rig, ACTION).len(), 1, "one turn for one text");
    assert_eq!(receipt(&rig, "").1, 1);

    for (state, prompt) in [("working", A), ("waiting-agent", B), ("blocked", A)] {
        declare_for(&rig, main, state);
        let before = receipt(&rig, "");
        let sent = rows(&rig, ACTION).len();
        write_prompt(&overlay, prompt);
        stepper.step();
        submitted_render(&rig, &before, "", HEAD, &render(&rig, "main", &overlay));
        stepper.step();
        assert_eq!(rows(&rig, ACTION).len(), sent + 1, "{state}");
        assert_eq!(receipt(&rig, "").1, before.1 + 1, "{state}");
    }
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
    assert!(command(&rig, &["list"]).contains("instructions not proved"));
    expect_stale(&rig, &["lead"]);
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
    expect_stale(&rig, &["lead"]);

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
    expect_stale(&rig, &["lead"]);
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
    // A lead takes its turn in any declared state. The orchestrator does not:
    // on the same idle frame, working holds its turn until it declares done.
    let stamps = || {
        read(&meta)
            .lines()
            .filter(|line| line.starts_with("instructions") || line.starts_with("charter"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let held = stamps();
    assert!(
        !held.iter().any(|line| line.contains("_pending.")),
        "no claim at the start: {held:?}"
    );
    let before = receipt(&rig, "");
    assert_eq!(before, (String::new(), 0), "an undeclared seat got a turn");
    declare_for(&rig, &rig.tool.pane, "working");
    assert_eq!(
        classify(&rig.screen(&rig.tool.pane), ToolKind::Codex),
        HarnessState::Idle
    );
    stepper.step();
    assert_eq!(receipt(&rig, ""), before, "a working seat got a turn");
    assert!(rows(&rig, "charter-update").is_empty());
    assert!(rows(&rig, ACTION).is_empty());
    assert_eq!(stamps(), held, "no claim and no stamp while it works");
    expect_stale(&rig, &["lead"]);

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

fn solo_config(rig: &Rig) -> PathBuf {
    let overlay = lead_config(rig);
    let meta = rig.tool.dir.join("meta");
    let solo: String = read(&meta)
        .split_inclusive('\n')
        .filter(|line| !line.contains(".worker.0="))
        .collect();
    fs::write(&meta, solo.replace("layout=lead-pair", "layout=vertical"))
        .expect("record a solo lead");
    overlay
}

fn value<'a>(document: &'a str, key: &str) -> &'a str {
    document
        .lines()
        .find_map(|line| {
            line.strip_prefix(key)
                .and_then(|tail| tail.strip_prefix('='))
        })
        .unwrap_or_else(|| panic!("missing {key}: {document}"))
}

/// Use the measured terminal from the turn oracle, but enter it through _run.
/// The executable is a private substitute for Codex, with no vendor login.
fn fresh_codex(rig: &Rig) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    turn_fixture(rig);
    let overlay = solo_config(rig);
    let bin = rig.root.join("codex");
    let quote = |path: &Path| ae::words::shell_quote(&path.to_string_lossy());
    fs::write(
        &bin,
        format!(
            "#!/bin/sh\nif [ \"${{1-}}\" = --version ]; then printf 'codex 0.179.0\\n'; exit 0; fi\nexec perl {} {} {} 600 codex 0 '' {}\n",
            quote(&rig.root.join("faketui.pl")),
            quote(&rig.root.join("received")),
            quote(&rig.root.join("enters")),
            quote(&rig.root.join("control")),
        ),
    )
    .expect("private harness executable");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("executable");
    let config = rig.root.join("config");
    fs::write(
        &config,
        read(&config).replace(
            "fixture = \"codex\"",
            &format!("fixture = \"{}\"", bin.display()),
        ),
    )
    .expect("use private Codex executable");
    let store = rig.root.join(".codex");
    fs::create_dir_all(&store).expect("private Codex store");
    let meta = rig.tool.dir.join("meta");
    fs::write(
        &meta,
        format!(
            "{}schema=2\nharness_session.main=pending\ncapture_floor.main={}\n",
            read(&meta),
            ae::time::Timestamp::now().epoch() - 1
        ),
    )
    .expect("record pending Codex launch identity");
    rig.tmux(&["set-environment", "-t", &rig.home, "AE_SESSION", "1"]);
    overlay
}

fn run_codex(rig: &Rig) {
    let quote = |path: &Path| ae::words::shell_quote(&path.to_string_lossy());
    let drawn = rig.root.join("control.drawn");
    let _ = fs::remove_file(&drawn);
    let launch = format!(
        "cd {} && exec env HOME={} AE_HOME={} CONFIG_FILE={} CODEX_HOME={} {} _run {} main 2>{}",
        quote(&rig.root.canonicalize().expect("private cwd")),
        quote(&rig.root),
        quote(&rig.root),
        quote(&rig.root.join("config")),
        quote(&rig.root.join(".codex")),
        quote(Path::new(env!("CARGO_BIN_EXE_ae"))),
        quote(&rig.tool.dir),
        quote(&rig.root.join("start.err"))
    );
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.tool.pane, &launch]);
    rig.wait(
        &rig.tool.pane,
        "the fresh _run reached the harness",
        |screen| {
            drawn.is_file()
                && screen.contains("Fixture finished")
                && classify(screen, ToolKind::Codex) == HarnessState::Idle
        },
    );
}

const CODEX_ID: &str = "11111111-2222-4333-8444-555555555555";

fn capture_codex(rig: &Rig, id: &str) -> PathBuf {
    let born = ae::time::Timestamp::now().to_string();
    let day = rig
        .root
        .join(".codex/sessions")
        .join(born[..10].replace('-', "/"));
    fs::create_dir_all(&day).expect("private rollout directory");
    let cwd = ae::json::Value::str(
        rig.root
            .canonicalize()
            .expect("private cwd")
            .to_string_lossy(),
    )
    .render();
    let meta = read(&rig.tool.dir.join("meta"));
    let token = value(&meta, "launch_id.main");
    let rollout = day.join(format!("rollout-{id}.jsonl"));
    fs::write(
        &rollout,
        format!(
            "{{\"timestamp\":\"{born}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":{cwd}}}}}\n\
             {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\
             \"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={token}\"}}]}}}}\n"
        ),
    ).expect("fake Codex persists the developer token and conversation id");
    command(
        rig,
        &["_register-sid", &rig.tool.dir.to_string_lossy(), "main", id],
    );
    assert_eq!(
        value(&read(&rig.tool.dir.join("meta")), "harness_session.main"),
        id
    );
    rollout
}

#[test]
fn fresh_proof_survives_a_refusal_but_a_landed_turn_does_not_restore_it() {
    let rig = Rig::new("ctx-fresh-proof");
    let overlay = fresh_codex(&rig);
    run_codex(&rig);
    assert!(
        command(&rig, &["list"])
            .contains("instructions unknown (conversation id not captured yet)")
    );
    let _rollout = capture_codex(&rig, CODEX_ID);
    expect_stale(&rig, &[]);
    let main = &rig.tool.pane;
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    declare_for(&rig, main, "done");
    write_prompt(&overlay, A);
    let locks = rig.root.join("sessions/.locks");
    fs::create_dir_all(&locks).expect("private send locks");
    let lock = ae::store::lock(
        &locks.join(format!("send-lock-{}", main.replace('%', "_"))),
        Duration::ZERO,
    )
    .expect("refuse before paste");
    stepper.step();
    assert!(read(&rig.root.join("charter-watchdog.err")).contains("the target lock is held"));
    assert_eq!(receipt(&rig, "").1, 0);
    expect_stale(&rig, &["lead"]);
    drop(lock);
    write_prompt(&overlay, INITIAL);
    stepper.step();
    expect_stale(&rig, &[]);
    assert_eq!(receipt(&rig, "").1, 0);

    write_prompt(&overlay, A);
    let before = receipt(&rig, "");
    stepper.step();
    submitted_render(&rig, &before, "", HEAD, &render(&rig, "main", &overlay));
    assert!(command(&rig, &["list"]).contains("instructions stale"));
    assert!(command(&rig, &["brief", &rig.home]).contains("update sent, not proved adopted"));
    // The seat runs a turn, so the return to the first text sends nothing.
    declare_for(&rig, main, "working");
    readiness(&rig, main, "", true);
    write_prompt(&overlay, INITIAL);
    stepper.step();
    assert!(command(&rig, &["list"]).contains("instructions stale"));
    assert_eq!(receipt(&rig, "").1, before.1 + 1);
}

#[test]
fn a_failed_exposure_write_prevents_the_turn() {
    let rig = Rig::new("ctx-proof-write");
    let overlay = fresh_codex(&rig);
    run_codex(&rig);
    let _rollout = capture_codex(&rig, CODEX_ID);
    expect_stale(&rig, &[]);
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    declare_for(&rig, &rig.tool.pane, "done");
    let proof = rig.tool.dir.join("policy.main");
    let saved = rig.root.join("saved-proof");
    fs::rename(&proof, &saved).expect("retain the actual launch proof");
    fs::create_dir(&proof).expect("obstruct writing the proof");
    fs::write(proof.join("child"), "obstruction").expect("also obstruct removal");
    write_prompt(&overlay, A);
    stepper.step();
    assert_eq!(receipt(&rig, "").1, 0);
    assert!(rows(&rig, ACTION).is_empty());
    assert!(command(&rig, &["list"]).contains("instructions unknown"));
    fs::remove_dir_all(&proof).expect("release the fixture obstruction");
    fs::rename(&saved, &proof).expect("restore the actual launch proof");
    stepper.step();
    submitted_render(
        &rig,
        &(String::new(), 0),
        "",
        HEAD,
        &render(&rig, "main", &overlay),
    );
    assert!(command(&rig, &["list"]).contains("instructions stale"));
}

#[test]
fn a_start_with_unwritable_and_unremovable_proof_warns_but_runs() {
    let rig = Rig::new("ctx-start-warn");
    let _overlay = fresh_codex(&rig);
    let proof = rig.tool.dir.join("policy.main");
    fs::create_dir(&proof).expect("a directory cannot be replaced by a proof file");
    fs::write(proof.join("child"), "obstruction").expect("cannot remove the directory as a file");
    let journal = rig.tool.dir.join("events.jsonl");
    let before = read(&journal);
    run_codex(&rig);
    let stderr = read(&rig.root.join("start.err"));
    assert!(
        stderr.contains("policy.main"),
        "missing launch warning naming the obstructed proof: {stderr}"
    );
    let after = read(&journal);
    let added = after.strip_prefix(&before).expect("append-only journal");
    assert!(
        added.lines().any(|line| line.contains("policy.main")),
        "missing launch warning in journal: {added}"
    );
    assert!(
        proof.join("child").is_file(),
        "do not remove unrelated files"
    );
}

#[test]
fn legacy_debt_ages_across_watchdog_restart_and_a_class_change() {
    let rig = Rig::new("ctx-debt-age");
    turn_fixture(&rig);
    let overlay = solo_config(&rig);
    seed_start(&rig, "main", "tok-rig", &render(&rig, "main", &overlay));
    let due = rig.tool.dir.join("policy_due.main");
    let (watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    let initial = read(&due);
    assert_eq!(value(&initial, "seat"), "lead");
    assert_eq!(value(&initial, "class"), "unproved");
    let now = ae::time::Timestamp::now().epoch();
    let since = value(&initial, "since").parse::<i64>().expect("Unix epoch");
    assert!((now - 60..=now).contains(&since));
    assert!(command(&rig, &["list"]).contains("instructions not proved"));
    let aggregate = "instructions that are not proved current";
    assert!(!command(&rig, &["brief", &rig.home]).contains(aggregate));
    drop(watchdog);
    drop(stepper);
    let aged = now - 1801;
    fs::write(
        &due,
        initial.replace(&format!("since={since}"), &format!("since={aged}")),
    )
    .expect("model the first observation more than 30 minutes ago");
    let (_watchdog, mut stepper) =
        start_watchdog_on_channel(&rig, &rig.root.join("config"), "ctx-debt-restart");
    stepper.ready();
    assert_eq!(value(&read(&due), "since"), aged.to_string());
    let brief = command(&rig, &["brief", &rig.home]);
    let lines: Vec<_> = brief
        .lines()
        .filter(|line| line.contains(aggregate))
        .collect();
    assert_eq!(lines.len(), 1, "{brief}");
    assert!(lines[0].contains("lead"));
    let meta = rig.tool.dir.join("meta");
    let missing: String = read(&meta)
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("launch_id.main="))
        .collect();
    fs::write(&meta, missing).expect("lose only the launch identity");
    stepper.step();
    let changed = read(&due);
    assert_eq!(value(&changed, "class"), "unknown");
    assert_eq!(value(&changed, "since"), aged.to_string());
    assert!(command(&rig, &["list"]).contains("instructions unknown (no launch recorded)"));
}

#[test]
fn replacing_a_captured_id_drops_origin_even_with_the_same_launch_id() {
    let rig = Rig::new("ctx-capture-replaced");
    let _overlay = fresh_codex(&rig);
    run_codex(&rig);
    let rollout = capture_codex(&rig, CODEX_ID);
    expect_stale(&rig, &[]);
    let before = read(&rig.tool.dir.join("meta"));
    fs::remove_file(rollout).expect("the old conversation no longer matches the scan");
    let _new_rollout = capture_codex(&rig, "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee");
    let after = read(&rig.tool.dir.join("meta"));
    assert_eq!(
        value(&before, "launch_id.main"),
        value(&after, "launch_id.main")
    );
    expect_stale(&rig, &["lead"]);
    assert!(command(&rig, &["list"]).contains("instructions not proved"));
}

#[test]
fn damaged_or_divergent_proof_cannot_make_a_live_seat_current() {
    let rig = Rig::new("ctx-proof-damaged");
    let _overlay = fresh_codex(&rig);
    run_codex(&rig);
    let _rollout = capture_codex(&rig, CODEX_ID);
    expect_stale(&rig, &[]);
    let path = rig.tool.dir.join("policy.main");
    let good = read(&path);
    for corrupt in [
        format!("{good}version=1\n"),
        format!("{good}unknown=1\n"),
        "x".repeat(8193),
        good.replace("version=1", "version=2"),
    ] {
        fs::write(&path, corrupt).expect("hostile proof input");
        let text = command(&rig, &["list"]);
        assert!(
            text.contains("instructions unknown (proof file damaged)"),
            "{text}"
        );
    }
    fs::write(
        &path,
        good.replace(
            &format!("session_id={}", value(&good, "session_id")),
            "session_id=aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
        ),
    )
    .expect("proof belongs to another session");
    assert!(command(&rig, &["list"]).contains("instructions unknown (proof of another start)"));
    fs::write(&path, good.replace("exposed=\n", "exposed=overflow\n")).expect("persisted overflow");
    assert!(command(&rig, &["list"]).contains("instructions stale"));
    fs::write(&path, good).expect("restore the untouched real proof");
    expect_stale(&rig, &[]);
}

#[test]
fn a_possible_update_in_a_crashed_watchdog_is_not_erased_by_a_later_refusal() {
    let rig = Rig::new("ctx-crashed-exposure");
    let overlay = fresh_codex(&rig);
    run_codex(&rig);
    let _rollout = capture_codex(&rig, CODEX_ID);
    expect_stale(&rig, &[]);
    let proof = rig.tool.dir.join("policy.main");
    let original = read(&proof);
    write_prompt(&overlay, A);
    let revision = ae::install::sha256_hex(render(&rig, "main", &overlay).as_bytes());
    // Model the durable boundary after exposure, before the claim. The actual
    // start wrote every other field. A restarted watchdog has no rollback right.
    fs::write(
        &proof,
        original.replace("exposed=\n", &format!("exposed={revision}:kept\n")),
    )
    .expect("persist the exposure from an earlier attempt");
    // The seat is owed A from the start, and the startup cycle runs before the
    // lock is held. A running turn keeps that cycle from delivering it.
    readiness(&rig, &rig.tool.pane, "", true);
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    assert_eq!(receipt(&rig, "").1, 0, "a running turn holds the update");
    declare_for(&rig, &rig.tool.pane, "done");
    let locks = rig.root.join("sessions/.locks");
    fs::create_dir_all(&locks).expect("private send locks");
    let lock = ae::store::lock(
        &locks.join(format!("send-lock-{}", rig.tool.pane.replace('%', "_"))),
        Duration::ZERO,
    )
    .expect("the restarted watchdog cannot paste B");
    readiness(&rig, &rig.tool.pane, "", false);
    stepper.step();
    assert!(read(&rig.root.join("charter-watchdog.err")).contains("the target lock is held"));
    assert_eq!(receipt(&rig, "").1, 0);
    drop(lock);
    declare_for(&rig, &rig.tool.pane, "working");
    readiness(&rig, &rig.tool.pane, "", true);
    write_prompt(&overlay, INITIAL);
    stepper.step();
    assert!(command(&rig, &["list"]).contains("instructions stale"));
    assert!(value(&read(&proof), "exposed").contains(&revision));
}

#[test]
fn the_watchdog_repairs_damaged_debt_without_inventing_origin() {
    let rig = Rig::new("ctx-debt-damaged");
    turn_fixture(&rig);
    let overlay = solo_config(&rig);
    // The launch holds the current text, so no update turn joins the debt.
    seed_start(&rig, "main", "tok-rig", &render(&rig, "main", &overlay));
    let due = rig.tool.dir.join("policy_due.main");
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    let good = read(&due);
    let future = ae::time::Timestamp::now().epoch() + 3600;
    for damaged in [
        format!("{good}class=unproved\n"),
        good.replace(
            &format!("since={}", value(&good, "since")),
            &format!("since={future}"),
        ),
    ] {
        fs::write(&due, damaged).expect("malformed or future debt");
        let before = ae::time::Timestamp::now().epoch();
        stepper.step();
        let recovered = read(&due);
        let epoch = value(&recovered, "since")
            .parse::<i64>()
            .expect("Unix epoch");
        assert!((before..=ae::time::Timestamp::now().epoch()).contains(&epoch));
        assert_eq!(value(&recovered, "class"), "unproved");
        assert!(command(&rig, &["list"]).contains("instructions not proved"));
        assert!(
            !rig.tool.dir.join("policy.main").exists(),
            "watchdog debt cannot create launch proof"
        );
    }
}

#[test]
fn failed_fresh_exec_with_the_old_launch_id_cannot_keep_its_origin() {
    let rig = Rig::new("ctx-failed-exec");
    let overlay = fresh_codex(&rig);
    run_codex(&rig);
    let _rollout = capture_codex(&rig, CODEX_ID);
    expect_stale(&rig, &[]);
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    // A running turn holds the update, so the debt alone is judged here.
    readiness(&rig, &rig.tool.pane, "", true);
    write_prompt(&overlay, A);
    stepper.step();
    let due = rig.tool.dir.join("policy_due.main");
    let original_debt = read(&due);
    let meta = rig.tool.dir.join("meta");
    let original_meta = read(&meta);
    // Reuse the seat and launch token but make this a fresh start. The
    // executable disappears between starts, so the real exec must return.
    fs::remove_file(ae::run::started_marker(&rig.tool.dir, "main"))
        .expect("fresh-start marker absent");
    fs::write(
        &meta,
        original_meta.replace(
            &format!("harness_session.main={CODEX_ID}"),
            "harness_session.main=pending",
        ),
    )
    .expect("record the new pending conversation");
    fs::remove_file(rig.root.join("codex")).expect("the next exec cannot find its binary");
    let out = ae()
        .args(["_run", &rig.tool.dir.to_string_lossy(), "main"])
        .env("HOME", &rig.root)
        .env("AE_HOME", &rig.root)
        .env("CONFIG_FILE", rig.root.join("config"))
        .env("CODEX_HOME", rig.root.join(".codex"))
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.socket)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .current_dir(rig.root.canonicalize().expect("private cwd"))
        .output()
        .expect("execute the failing _run");
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("could not start"),
        "{out:?}"
    );
    assert_eq!(
        value(&read(&meta), "launch_id.main"),
        value(&original_meta, "launch_id.main")
    );
    assert!(
        !rig.tool.dir.join("policy.main").exists(),
        "the failed fresh exec left origin evidence"
    );
    assert_eq!(
        read(&due),
        original_debt,
        "a start does not own the debt epoch"
    );
    write_prompt(&overlay, INITIAL);
    stepper.step();
    expect_stale(&rig, &["lead"]);
    assert_eq!(value(&read(&due), "since"), value(&original_debt, "since"));
}

#[test]
fn the_debt_step_observes_a_worker_on_an_unmeasured_tool() {
    let rig = Rig::new("ctx-debt-worker");
    turn_fixture(&rig);
    let overlay = lead_config(&rig);
    let meta = rig.tool.dir.join("meta");
    let config = rig.root.join("config");
    fs::write(
        &config,
        read(&config).replace("[profiles]\n", "[profiles]\nunmeasured = \"gemini\"\n"),
    )
    .expect("matching profile");
    let record = read(&meta)
        .replace("layout=lead-pair", "layout=vertical")
        .replace("agent_bin.worker.0=codex", "agent_bin.worker.0=gemini")
        .replace("profile.worker.0=fixture", "profile.worker.0=unmeasured");
    fs::write(&meta, record).expect("a worker on an unmeasured tool");
    let peer = rig.tmux(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &rig.home,
        "sleep",
        "60",
    ]);
    let peer = peer.trim();
    rig.tmux(&["set-option", "-p", "-t", peer, "@ae_slot", "worker.0"]);
    rig.tmux(&["set-option", "-p", "-t", peer, "@ae_agent", "colead"]);
    seed_start(&rig, "main", "tok-rig", &render(&rig, "main", &overlay));
    let (_watchdog, mut stepper) = start_watchdog(&rig, &rig.root.join("config"));
    stepper.ready();
    let due = read(&rig.tool.dir.join("policy_due.worker.0"));
    assert_eq!(value(&due, "seat"), "colead");
    assert_eq!(value(&due, "class"), "unmeasured");
    assert!(!rig.tool.dir.join("policy.worker.0").exists());
    let list = command(&rig, &["list"]);
    assert!(
        list.lines().any(|line| line.contains("colead")
            && line.contains("instructions unknown (not measured on gemini)")),
        "{list}"
    );
    assert!(receipt(&rig, "").0.is_empty());
}

mod renamequiet {
    use super::*;

    fn manual_watchdog(rig: &Rig) {
        ae::meta::rewrite(&rig.tool.dir, "watchdog", Some("false")).expect("manual cycles");
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), rig.tool.dir.join("send"))
            .expect("the watchdog sends notices through the session helper");
    }

    fn launch(tag: &str) -> (Rig, PathBuf) {
        let rig = Rig::new(tag);
        let overlay = fresh_codex(&rig);
        manual_watchdog(&rig);
        run_codex(&rig);
        let _rollout = capture_codex(&rig, CODEX_ID);
        expect_stale(&rig, &[]);
        declare_for(&rig, &rig.tool.pane, "done");
        (rig, overlay)
    }

    fn rename(rig: &mut Rig, new: &str) -> String {
        let out = command(rig, &["rename", &rig.home, new]);
        new.clone_into(&mut rig.home);
        rig.tool.dir.set_file_name(new);
        out
    }

    fn held(rig: &Rig) -> String {
        let meta = read(&rig.tool.dir.join("meta"));
        recorded(rig, "main", value(&meta, "launch_id.main")).expect("confirmed launch text")
    }

    fn current(rig: &Rig, overlay: &Path) {
        assert_eq!(
            held(rig),
            ae::install::sha256_hex(render(rig, "main", overlay).as_bytes())
        );
        expect_stale(rig, &[]);
    }

    fn short(rig: &Rig, prefix: &str) {
        let (text, enters) = receipt(rig, prefix);
        assert_eq!(enters, 1, "{text}");
        assert!(text.len() <= 600, "{text}");
        let dir = format!("sessions/{}", rig.home);
        assert!(text.contains(&dir), "{text}");
        let lower = text.to_ascii_lowercase();
        assert!(lower.contains("other instructions are unchanged"), "{text}");
        assert!(!text.contains("workspace.md") && !text.contains(HEAD));
    }

    fn window(rig: &Rig) -> String {
        let home = &rig.home;
        rig.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", home])
    }

    #[test]
    fn burst_reaches_each_seat_once_and_keeps_each_verdict() {
        let mut rig = Rig::new("rqburst");
        rig.tmux(&["set-environment", "-t", &rig.home, "AE_SESSION", "1"]);
        turn_fixture(&rig);
        let overlay = lead_config(&rig);
        manual_watchdog(&rig);
        // Both leads have a known render but no proof of adoption.
        let extra = window(&rig);
        let pane = extra.trim();
        rig.tmux(&["set-option", "-p", "-t", pane, "@ae_slot", "spawned.0"]);
        rig.tmux(&["set-option", "-p", "-t", pane, "@ae_agent", "extra"]);
        turn_fixture_on(&rig, pane, "extra-", FOOTER, HarnessState::Idle);
        let file = rig.tool.dir.join("meta");
        let meta = read(&file);
        fs::write(file, format!("{meta}seat.spawned.0=extra\nprofile.spawned.0=fixture\nagent_bin.spawned.0=codex\nharness_session.spawned.0=pending\nlaunch_id.spawned.0=t-extra\nlaunch_time.spawned.0=0\npane.spawned.0={pane}\n")).expect("extra seat");
        seed_start(
            &rig,
            "spawned.0",
            "t-extra",
            &render(&rig, "spawned.0", &overlay),
        );
        let peer = window(&rig);
        let peer = peer.trim();
        rig.tmux(&["set-option", "-p", "-t", peer, "@ae_slot", "worker.0"]);
        rig.tmux(&["set-option", "-p", "-t", peer, "@ae_agent", "colead"]);
        turn_fixture_on(&rig, peer, "peer-", FOOTER, HarnessState::Idle);
        for (slot, launch) in [("main", "tok-rig"), ("worker.0", "tok-peer")] {
            seed_start(&rig, slot, launch, &render(&rig, slot, &overlay));
        }
        declare_for(&rig, &rig.tool.pane, "done");
        declare_for(&rig, peer, "done");
        expect_stale(&rig, &["lead", "colead", "extra"]);
        rename(&mut rig, "middle");
        rename(&mut rig, "newest");
        let (_daemon, mut cycles) = start_watchdog(&rig, &rig.root.join("config"));
        cycles.ready();
        cycles.steps(2);
        for prefix in ["", "peer-", "extra-"] {
            short(&rig, prefix);
        }
        assert!(rows(&rig, ACTION).is_empty());
        expect_stale(&rig, &["lead", "colead", "extra"]);
        assert!(command(&rig, &["list"]).contains("instructions not proved"));
    }

    #[test]
    fn a_confirmed_notice_retires_the_update() {
        let (mut rig, overlay) = launch("rqone");
        current(&rig, &overlay);
        rename(&mut rig, "quiet");
        let (_daemon, mut cycles) = start_watchdog(&rig, &rig.root.join("config"));
        cycles.ready();
        cycles.steps(2);
        short(&rig, "");
        assert!(rows(&rig, ACTION).is_empty());
        current(&rig, &overlay);
    }

    #[test]
    fn a_stopped_rename_owes_the_same_codex_conversation_its_new_text() {
        resume(false);
        resume(true);
    }

    fn resume(edited: bool) {
        let (mut rig, overlay) = launch("rqstop");
        if edited {
            write_prompt(&overlay, A);
        }
        let uuid = value(&read(&rig.tool.dir.join("meta")), "session_id").to_owned();
        rig.tmux(&["new-session", "-d", "-s", "sentinel"]);
        rig.tmux(&["kill-session", "-t", &format!("={}", rig.home)]);
        ae::meta::rewrite(&rig.tool.dir, "watchdog", Some("true")).expect("watch on");
        assert!(rename(&mut rig, "quiet").contains("stopped"));
        let notices = rows(&rig, "rename");
        assert_eq!(notices.len(), usize::from(!edited));
        for row in notices {
            assert_eq!(row.target_slot.value(), Some("main"));
            assert_eq!(row.summary.as_deref(), Some("dlrqstop -> quiet"));
        }
        rig.tmux(&["new-session", "-d", "-s", &rig.home]);
        let pane = window(&rig);
        pane.trim().clone_into(&mut rig.tool.pane);
        rig.tmux(&["set-option", "-t", &rig.home, "@ae_session_uuid", &uuid]);
        for (key, val) in [("@ae_slot", "main"), ("@ae_agent", "lead")] {
            rig.tmux(&["set-option", "-p", "-t", &rig.tool.pane, key, val]);
        }
        ae::meta::rewrite(&rig.tool.dir, "main_pane", Some(&rig.tool.pane)).expect("resume pane");
        rig.tmux(&["set-environment", "-t", &rig.home, "AE_SESSION", "1"]);
        run_codex(&rig);
        assert_eq!(
            value(&read(&rig.tool.dir.join("meta")), "harness_session.main"),
            CODEX_ID
        );
        // _run alone has not submitted the new instructions to the resumed Codex.
        expect_stale(&rig, &["lead"]);
    }

    fn fallback(tag: &str, change: impl FnOnce(&Rig, &Path)) {
        let (mut rig, overlay) = launch(tag);
        change(&rig, &overlay);
        rename(&mut rig, "changed");
        let (_daemon, mut cycles) = start_watchdog(&rig, &rig.root.join("config"));
        cycles.ready();
        cycles.steps(2);
        assert_eq!(rows(&rig, ACTION).len(), 1, "{tag}");
        let (received, _) = receipt(&rig, "");
        assert!(
            received.contains(HEAD) && !received.contains("instructions are unchanged"),
            "{tag}: {received}"
        );
        assert_eq!(
            held(&rig),
            ae::install::sha256_hex(render(&rig, "main", &overlay).as_bytes())
        );
        expect_stale(&rig, &["lead"]);
    }

    #[test]
    fn a_prompt_edit_before_rename_needs_the_full_turn() {
        fallback("rqedit", |_, overlay| write_prompt(overlay, A));
    }

    #[test]
    fn uncertain_or_unusable_records_need_the_full_turn() {
        for case in ["missing", "damaged", "duplicate", "pending", "foreign"] {
            fallback(case, |rig, _| {
                let path = rig.tool.dir.join("meta");
                let meta = read(&path);
                let launch = value(&meta, "launch_id.main");
                let digest = held(rig);
                let key = "instructions.main";
                let row = format!("{key}={launch}:{digest}\n");
                let changed = match case {
                    "missing" => meta.replace(&row, ""),
                    "damaged" => meta.replace(&row, &format!("{key}={launch}:bad\n")),
                    "duplicate" => format!("{meta}{row}"),
                    "pending" => format!("{meta}instructions_pending.main={launch}:{digest}\n"),
                    "foreign" => meta.replace(&row, &format!("{key}=other:{digest}\n")),
                    _ => unreachable!(),
                };
                assert_ne!(meta, changed);
                fs::write(path, changed).expect("inject launch evidence");
            });
        }
    }

    #[test]
    fn a_landed_update_remains_stale_after_rename() {
        let (mut rig, overlay) = launch("rqstale");
        write_prompt(&overlay, A);
        {
            let (_daemon, mut cycles) = start_watchdog(&rig, &rig.root.join("config"));
            cycles.ready();
            assert!(receipt(&rig, "").0.contains(HEAD));
            expect_stale(&rig, &["lead"]);
        }
        rename(&mut rig, "quiet");
        let (_daemon, mut cycles) =
            start_watchdog_on_channel(&rig, &rig.root.join("config"), "rqsecond");
        cycles.ready();
        cycles.steps(2);
        assert!(receipt(&rig, "").0.contains("instructions are unchanged"));
        assert_eq!(rows(&rig, ACTION).len(), 1);
        expect_stale(&rig, &["lead"]);
    }

    #[test]
    fn uncertain_or_refused_notices_never_advance_the_proof() {
        for swallow in [true, false] {
            let (mut rig, overlay) = launch("rqunsure");
            let old = held(&rig);
            let proof = read(&rig.tool.dir.join("policy.main"));
            rename(&mut rig, "quiet");
            let path = if swallow {
                rig.root.join("control.swallow")
            } else {
                rig.tool.dir.join("messages")
            };
            fs::write(&path, []).expect("hold submission or block body storage");
            let (_daemon, mut cycles) = start_watchdog(&rig, &rig.root.join("config"));
            cycles.ready();
            if swallow {
                assert!(rows(&rig, "session-notice").iter().any(|e| {
                    e.summary
                        .as_deref()
                        .is_some_and(|s| s.contains("unconfirmed"))
                }));
                assert!(rig.screen(&rig.tool.pane).contains("quiet"));
            } else {
                cycles.steps(3);
                assert_eq!(rows(&rig, "session-notice-gave-up").len(), 1);
                assert_eq!(receipt(&rig, "").1, 0);
            }
            assert_eq!(held(&rig), old);
            assert_eq!(read(&rig.tool.dir.join("policy.main")), proof);
            expect_stale(&rig, &["lead"]);
            fs::remove_file(path).expect("restore submissions");
            if swallow {
                rig.key(&rig.tool.pane, "C-u");
                rig.wait(&rig.tool.pane, "idle", |s| {
                    classify(s, ToolKind::Codex) == HarnessState::Idle
                });
            }
            let before = receipt(&rig, "");
            cycles.steps(2);
            submitted_render(&rig, &before, "", HEAD, &render(&rig, "main", &overlay));
        }
    }
}
