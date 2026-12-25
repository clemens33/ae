//! The waiting-user charter refresh requires a live, idle composer.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "the acceptance fixture owns its private tmux, fake composer and journal"
)]

use super::app_writer_spec::Rig;
use super::cli::{OwnedChild, ae};
use super::o2guard_p2_spec::World;
use super::relay_chat_spec::{Rig as Relay, events, words};
use super::watchdog_step::Stepper;
use ae::harness_state::{HarnessState, classify};
use ae::tool::ToolKind;
use std::fs;
use std::mem::ManuallyDrop;
use std::path::Path;
use std::process::Stdio;

const HEAD: &str = "CHARTER UPDATE (ae ";
const MARKER: &str = "You are the owner's chief of staff across the ae fleet";
const OVERLAY_LINE: &str = "The waiting-user fixture sentence comes from the running seat overlay.";
/// The released charter 13 template: it carries every older charter sentence.
const TEMPLATE: &str = include_str!("../fixtures/orchestrator/v2026.12.90.config");
/// The charter sentences of versions 3, 4, 5, 6, 7, 8 and 9, which an older prompt lacks.
const LATER_MARKERS: [&str; 7] = [
    "never end a session whose seats hold or wait for a build or test lane claim",
    "queues a move of this seat to another model or account of the same tool",
    "Begin every reply about one topic with that topic's `#<slug>`",
    "Keep every instruction, answer and report on the owner's essential goal",
    "Keep `progress:` and `running:` current in the record of every `moving` topic",
    "Run the pass the prompt names, then declare state.",
    "A maintenance turn carries no owner authority.",
];
const BUSY: &str = "• Working (3s · esc to interrupt)";
const IDLE: &str = "• Fixture finished";
const PLACEHOLDER: &str = "Ask Codex to do anything";
const FOOTER: &str = "  gpt-6-sol high · ~/x";

/// A synthetic overlay that teaches charter `version` (2 or 3): the charter 13
/// template without the sentences of the later versions.
fn older_charter(version: usize) -> String {
    let mut overlay = TEMPLATE.to_owned();
    for marker in &LATER_MARKERS[version - 2..] {
        assert!(overlay.contains(marker), "the template carries {marker:?}");
        overlay = overlay.replace(marker, "an older sentence");
    }
    overlay
}

pub(super) fn turn_fixture(rig: &Rig) {
    turn_fixture_with_footer(rig, FOOTER, HarnessState::Idle);
}

fn turn_fixture_with_footer(rig: &Rig, footer: &str, state: HarnessState) {
    turn_fixture_on(rig, &rig.tool.pane, "", footer, state);
}

pub(super) fn turn_fixture_on(
    rig: &Rig,
    pane: &str,
    prefix: &str,
    footer: &str,
    state: HarnessState,
) {
    // Use the delivery fixture's submit recorder and style-delimited composer.
    // Give it the measured Codex chrome so a normal running turn can have
    // exactly the same empty box as an idle turn. No fake ae verdict is set.
    let script = rig.root.join("faketui.pl");
    let stock_path = rig.root.join("faketui-stock.pl");
    let (stock, measured_script) = if prefix.is_empty() {
        // The recovery terminal reuses the main pane's measured faketui.pl.
        fs::copy(&script, &stock_path).expect("keep the original script for secondary panes");
        let stock = fs::read_to_string(&stock_path).expect("stock delivery fixture");
        (stock, script)
    } else {
        let stock = fs::read_to_string(&stock_path).expect("stock delivery fixture");
        (stock, rig.root.join(format!("{prefix}measured.pl")))
    };
    let banner = r#"print "fake tui transcript\r\n";"#;
    let draw_turn = format!(
        "print (-e \"$control.busy\" ? \"{BUSY}\\r\\n\" : \"{IDLE}\\r\\n\");\
         \n$content = $_[0];\n$content =~ s/\\n/\\r\\n  /g;\n$content = \"\\e[2m{PLACEHOLDER}\\e[0m\" if $content eq '';"
    );
    assert!(stock.contains(banner));
    assert!(stock.contains("fake-model  ~/x"));
    let swallow = "$mode eq 'swallow'";
    assert!(stock.contains(swallow));
    let measured = stock
        .replace(swallow, "($mode eq 'swallow' || -e \"$control.swallow\")")
        .replacen(banner, &draw_turn, 1)
        .replace("  fake-model  ~/x", footer);
    fs::write(&measured_script, measured).expect("draw measured frames in the private fake TUI");
    let received = rig.root.join(format!("{prefix}received"));
    let enters = rig.root.join(format!("{prefix}enters"));
    fs::write(&received, []).expect("empty receipt before launch");
    fs::write(&enters, []).expect("empty Enter record before launch");
    let command = format!(
        "exec perl {} {} {} 600 codex 0 '' {}",
        measured_script.display(),
        received.display(),
        enters.display(),
        rig.root.join(format!("{prefix}control")).display(),
    );
    rig.tmux(&["resize-window", "-t", pane, "-x", "600", "-y", "40"]);
    rig.tmux(&["respawn-pane", "-k", "-t", pane, &command]);
    rig.wait(
        pane,
        "idle-shaped frame with the configured footer",
        |screen| screen.contains(IDLE) && classify(screen, ToolKind::Codex) == state,
    );
}

pub(super) fn prepare_launch(rig: &Rig, global: &Path, meta: &Path) {
    fs::write(
        global,
        "[profiles]\nfixture = \"codex\"\n[workspace]\nquota = off\nauto_upgrade = off\n",
    )
    .expect("no external tools in the cycle");
    let overlay = rig.root.join("orchestrator.config");
    let current = include_str!("../../contrib/aeorchestrator/orchestrator.config");
    let (prompt, end) = current.rsplit_once("\n\"\"\"").expect("prompt delimiter");
    fs::write(&overlay, format!("{prompt}\n{OVERLAY_LINE}\n\"\"\"{end}"))
        .expect("the current local charter plus one owner line");
    let prior = fs::read_to_string(meta).expect("live fixture meta");
    let solo = prior
        .lines()
        .filter(|line| !line.contains(".worker.0="))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("layout=lead-pair", "layout=vertical");
    fs::write(
        meta,
        format!(
            "{solo}\nmeta_agent=true\nmain_pane={}\nlocal_config={}\nconfig={}\n\
             profile.main=fixture\nwork_dir={}\n\
             charter.main=3\ncharter_launch.main=tok-rig\n",
            rig.tool.pane,
            overlay.display(),
            global.display(),
            rig.root
                .canonicalize()
                .expect("private work directory")
                .display()
        ),
    )
    .expect("the current launch has an older charter on the same launch token");
}

pub(super) fn start_watchdog(rig: &Rig, global: &Path) -> (OwnedChild, Stepper) {
    start_watchdog_on_channel(rig, global, "orchrename-charter-step")
}

pub(super) fn start_watchdog_on_channel(
    rig: &Rig,
    global: &Path,
    channel: &str,
) -> (OwnedChild, Stepper) {
    rig.tmux(&["set-environment", "-t", &rig.home, "AE_SESSION", &rig.home]);
    let pane = rig.tmux(&[
        "new-window",
        "-d",
        "-t",
        &rig.home,
        "-P",
        "-F",
        "#{pane_id}",
        "sleep",
        "60",
    ]);
    let pane = pane.trim();
    rig.tmux(&["set-option", "-p", "-t", pane, "@ae_agent", "_watchdog"]);
    let watchdog = ae()
        .arg(ae::cli::WATCHDOG_RUN)
        .arg(&rig.tool.dir)
        .args([
            "--interval",
            "1",
            "--step-channel",
            channel,
            "--idle-nudge-secs",
            "0",
            "--tg-supervise-secs",
            "0",
        ])
        .env("HOME", &rig.root)
        .env("AE_HOME", &rig.root)
        .env("CONFIG_FILE", global)
        .env("TMUX_TMPDIR", &rig.root)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.socket)
        .env("TMUX", format!("{},0,0", rig.socket.display()))
        .env("TMUX_PANE", pane)
        .env_remove("AE_SENDER_OVERRIDE")
        .stdout(Stdio::null())
        .stderr(
            fs::File::create(rig.root.join("charter-watchdog.err")).expect("watchdog diagnostics"),
        )
        .spawn()
        .expect("start the stepped watchdog");
    (watchdog, Stepper::new(&rig.socket, channel))
}

fn declare(rig: &Rig, state: &str) {
    declare_for(rig, &rig.tool.pane, state);
}

pub(super) fn declare_for(rig: &Rig, pane: &str, state: &str) {
    let world = ManuallyDrop::new(World {
        root: rig.root.clone(),
        sock: rig.socket.clone(),
    });
    let scope = format!("@{}", rig.home);
    let mut args = vec![scope.as_str(), "state", state];
    if state == "waiting-agent" {
        args.extend(["--on", "fixture-peer"]);
    }
    args.push(
        "The fixture changes the main declaration before a stepped watchdog cycle. \
         1. Keep watching | 2. Stop the fixture (recommend 1 to exercise delivery).",
    );
    let out = world.run(Some(pane), &args, &[]);
    assert_eq!(out.0, Some(0), "{}", words(&out));
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("fixture file")
}

fn delivery_rows(rig: &Rig) -> usize {
    events(&rig.tool.dir)
        .iter()
        .filter(|row| {
            row.action == "charter-update"
                && row.summary.as_deref() == Some("charter update delivered")
        })
        .count()
}

fn assert_held(rig: &Rig) {
    let meta = read(&rig.tool.dir.join("meta"));
    assert!(meta.lines().any(|line| line == "charter.main=3"), "{meta}");
    assert!(!meta.contains("charter_pending.main="), "{meta}");
    assert!(!read(&rig.root.join("received")).contains(HEAD));
    assert!(read(&rig.root.join("enters")).is_empty());
    assert_eq!(delivery_rows(rig), 0);
}

fn assert_delivery(rig: &Rig) {
    let received = read(&rig.root.join("received"));
    assert_eq!(received.matches(HEAD).count(), 1, "{received:?}");
    assert_eq!(read(&rig.root.join("enters")).lines().count(), 1);
    let (_, pointer) = received
        .split_once(" B in your session dir: messages/")
        .expect("the submitted charter turn names the saved overlay body");
    let (filename, _) = pointer.split_once(" — ").expect("saved body filename");
    let file = Path::new(filename);
    assert_eq!(
        file.file_name().and_then(|name| name.to_str()),
        Some(filename)
    );
    let body = read(&rig.tool.dir.join("messages").join(file));
    for text in [HEAD, MARKER, OVERLAY_LINE] {
        assert!(body.contains(text), "saved instructions lack {text:?}");
    }
    let meta = read(&rig.tool.dir.join("meta"));
    let stamp = meta
        .lines()
        .find_map(|line| line.strip_prefix("charter.main="))
        .expect("charter version stamp");
    assert_eq!(stamp, "14", "{meta}");
    assert!(
        meta.lines()
            .any(|line| line == "charter_launch.main=tok-rig")
    );
    assert!(!meta.contains("charter_pending.main="), "{meta}");
    assert_eq!(delivery_rows(rig), 1);
}

#[test]
fn waiting_user_refreshes_once_when_the_same_launch_is_idle_and_empty() {
    let rig = Rig::new("orchrenameidle");
    turn_fixture(&rig);
    let global = rig.root.join("config");
    let meta = rig.tool.dir.join("meta");
    prepare_launch(&rig, &global, &meta);
    let (_watchdog, mut stepper) = start_watchdog(&rig, &global);
    stepper.ready();
    assert_held(&rig);
    for state in ["working", "waiting-agent", "blocked"] {
        declare(&rig, state);
        stepper.step();
        assert_held(&rig);
    }

    declare(&rig, "waiting-user");
    let busy = rig.root.join("control.busy");
    fs::write(&busy, []).expect("hold the fixture turn in progress");
    rig.key(&rig.tool.pane, "C-u");
    rig.wait(
        &rig.tool.pane,
        "working turn with empty composer",
        |screen| {
            screen.contains(BUSY)
                && screen.contains(PLACEHOLDER)
                && classify(screen, ToolKind::Codex) == HarnessState::Busy
        },
    );
    stepper.step();
    assert_held(&rig);
    assert!(rig.screen(&rig.tool.pane).contains(PLACEHOLDER));

    fs::remove_file(busy).expect("end the fixture turn");
    let draft = "This unfinished owner draft must survive the cycle.";
    rig.raw(&rig.tool.pane, draft);
    rig.wait(&rig.tool.pane, "private draft after the turn", |screen| {
        screen.contains(IDLE) && screen.contains(draft)
    });
    stepper.step();
    assert_held(&rig);
    assert!(rig.screen(&rig.tool.pane).contains(draft));
    rig.key(&rig.tool.pane, "C-u");
    rig.wait(
        &rig.tool.pane,
        "now idle with the draft cleared",
        |screen| {
            screen.contains(PLACEHOLDER) && classify(screen, ToolKind::Codex) == HarnessState::Idle
        },
    );

    let overlay = rig.root.join("orchestrator.config");
    let updated = read(&overlay);
    fs::write(&overlay, older_charter(3)).expect("the old on-disk charter stays at version 3");
    stepper.step();
    assert_held(&rig);
    fs::write(&overlay, updated).expect("the on-disk overlay now teaches charter 5");
    stepper.step();
    assert_delivery(&rig);
    stepper.steps(2);
    assert_delivery(&rig);
}

#[test]
fn an_overlay_at_charter_2_still_relays_while_waiting_user() {
    let rig = Relay::dispatcher("orchrenamecompat");
    let overlay = rig.world.root.join("orchestrator.config");
    let older = older_charter(2);
    fs::write(&overlay, &older).expect("an overlay that stopped at charter 2");
    let state = rig.world.run(
        Some(&rig.caller.pane),
        &[
            "@orch",
            "state",
            "waiting-user",
            "Which relay fixture should run? 1. Real relay | 2. Print only \
             (recommend 1 to check the installed prompt marker).",
        ],
        &[],
    );
    assert_eq!(state.0, Some(0), "{}", words(&state));
    let text = "This quote still reaches the target with the charter 2 prompt installed.";
    let id = rig.ask(text);
    assert!(rig.sent().contains(text));
    assert!(
        rig.asks()
            .iter()
            .any(|row| row.reference.as_deref() == Some(id.as_str()))
    );
    assert_eq!(read(&overlay), older);
}

#[test]
fn an_unconfirmed_charter_claim_stays_bound_to_the_running_launch() {
    let rig = Rig::new("orchrenamepending");
    turn_fixture(&rig);
    let global = rig.root.join("config");
    let meta = rig.tool.dir.join("meta");
    prepare_launch(&rig, &global, &meta);
    fs::write(
        &meta,
        format!("{}charter_pending.main=tok-rig\n", read(&meta)),
    )
    .expect("a previous watchdog could not confirm the old charter turn");
    declare(&rig, "waiting-user");
    let (_watchdog, mut stepper) = start_watchdog(&rig, &global);
    stepper.ready();
    stepper.steps(2);
    let current = read(&meta);
    assert!(current.lines().any(|line| line == "charter.main=3"));
    assert!(
        current
            .lines()
            .any(|line| line == "charter_pending.main=tok-rig")
    );
    assert!(!read(&rig.root.join("received")).contains(HEAD));
    assert_eq!(delivery_rows(&rig), 0);
}

#[test]
fn an_unclassified_busy_charter_seat_stays_untouched_and_has_a_recovery_fact() {
    let mut rig = Rig::new("charterlagbusy");
    let old_name = rig.home.clone();
    rig.tmux(&["rename-session", "-t", &old_name, "orchestrator"]);
    let canonical = rig.tool.dir.with_file_name("orchestrator");
    fs::rename(&rig.tool.dir, &canonical).expect("name the private orchestrator");
    rig.tool.dir = canonical;
    rig.home = "orchestrator".to_owned();
    turn_fixture_with_footer(
        &rig,
        "  gpt-6-sol high experimental · ~/x",
        HarnessState::Unknown,
    );
    let global = rig.root.join("config");
    let meta = rig.tool.dir.join("meta");
    fs::write(
        &meta,
        read(&meta).replace(&format!("session={old_name}\n"), "session=orchestrator\n"),
    )
    .expect("record the canonical orchestrator name");
    prepare_launch(&rig, &global, &meta);
    rig.tmux(&["set-environment", "-t", &rig.home, "AE_SESSION", &rig.home]);

    // Begin a later turn without changing the existing declaration. The same
    // unfamiliar footer hides the Working state from the frame grammar.
    declare(&rig, "done");
    fs::write(rig.root.join("control.busy"), []).expect("run the fixture turn");
    rig.key(&rig.tool.pane, "C-u");
    rig.wait(&rig.tool.pane, "unclassified working turn", |screen| {
        screen.contains(BUSY)
            && screen.contains(PLACEHOLDER)
            && classify(screen, ToolKind::Codex) == HarnessState::Unknown
    });
    let (_watchdog, mut stepper) = start_watchdog(&rig, &global);
    stepper.ready();
    stepper.step();
    assert_held(&rig);
    let screen = rig.screen(&rig.tool.pane);
    assert!(
        screen.contains(PLACEHOLDER) && !screen.contains(HEAD),
        "{screen}"
    );

    let stale = format!("instructions stale since ae {}", env!("CARGO_PKG_VERSION"));
    for argv in [vec!["list"], vec!["brief", &rig.home]] {
        let out = ae()
            .env("HOME", &rig.root)
            .env("AE_HOME", &rig.root)
            .env("CONFIG_FILE", &global)
            .env("TMUX_TMPDIR", &rig.root)
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", &rig.socket)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args(&argv)
            .output()
            .expect("read the private live orchestrator");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{argv:?}: {out:?}");
        assert!(
            text.lines().any(|line| line.contains(&stale)
                && line.contains("lead")
                && line.contains("ae stop orchestrator; ae orchestrator")),
            "the owed charter must be visible while its pane cannot admit it: {text}"
        );
    }
    stepper.step();
    assert_held(&rig);
}
