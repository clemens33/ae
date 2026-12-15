//! The dispatcher's detached create against a scope its vendor refused: the
//! default roster is judged like a seat override, and a refusal changes nothing.

#![allow(clippy::expect_used, reason = "fixture setup and effect checks")]

use super::super::o2guard_p2_spec::{Seat, World};
use super::super::relay_chat_spec::{Out, events, words};
use super::*;
use std::fs;
use std::mem::ManuallyDrop;

const DISPATCHER: &str = "orchestrator";
const TARGET: &str = "blocked-target";

/// A billing block on the `muse` client, standing since a minute ago.
fn plant_block(rig: &Rig) {
    let dir = rig.home.join("vendorblock");
    fs::create_dir_all(&dir).expect("vendorblock directory");
    let since = ae::time::Timestamp::now().epoch() - 60;
    fs::write(
        dir.join("client-muse.rec"),
        format!(
            "version=1\ntool=muse\nclient=muse\nsince={since}\nkind=billing\nseat=ember\nreason=Billing verification failed\n"
        ),
    )
    .expect("a standing billing record");
}

/// The lead-pair fixture the lifecycle acceptance uses, plus a `muse` client
/// row bound to the rig's private inert fake `muse`, so a profile whose launch
/// word is `muse` sits on the blocked scope and, where the block is bypassed,
/// starts that fake and never a real harness.
fn fixture(tag: &str) -> (Rig, Seat) {
    let rig = Rig::new(tag, &["muse"], None);
    let pair = IDLE_CONFIG
        .replace("lead = idle\n", "lead = idle\ncolead = idle\n")
        .replace("layout = vertical", "layout = lead-pair");
    fs::write(
        &rig.config,
        format!(
            "{pair}workers = colead\nchat = off\nauto_upgrade = off\nquota = off\n\n[clients]\nmuse = {}\n",
            rig.bin.join("muse").display()
        ),
    )
    .expect("private inert lead-pair configuration with a muse client");
    let world = ManuallyDrop::new(World {
        root: rig.home.clone(),
        sock: rig.sock.clone(),
    });
    let overlay = rig.home.join("orchestrator.config");
    fs::create_dir_all(&rig.home).expect("private state root");
    fs::write(
        &overlay,
        include_str!("../../contrib/aeorchestrator/orchestrator.config"),
    )
    .expect("current released dispatcher overlay");
    let seat = world.session(
        DISPATCHER,
        "boss",
        &format!("meta_agent=true\nlocal_config={}\n", overlay.display()),
    );
    let path = seat.dir.join("meta");
    let meta = fs::read_to_string(&path).expect("dispatcher meta");
    fs::write(path, format!("{meta}main_pane={}\n", seat.pane)).expect("main pane stamp");
    (rig, seat)
}

/// A project whose own config names the two roster profiles, and its canonical path.
fn project(rig: &Rig, lead: &str, colead: &str) -> String {
    let origin = rig.scratch.join("blocked project");
    fs::create_dir_all(origin.join(".ae")).expect("the existing project's config directory");
    fs::write(
        origin.join(".ae/config"),
        "[profiles]\nblocked-lead = \"muse --model m\"\nblocked-pair = \"muse --model n\"\nfine-lead = \"sleep 611\"\nfine-pair = \"sleep 612\"\n"
            .to_owned()
            + &format!("[roster]\nlead = {lead}\ncolead = {colead}\n"),
    )
    .expect("project-local profiles and roster");
    fs::canonicalize(origin)
        .expect("canonical project origin")
        .to_str()
        .expect("private origin")
        .to_owned()
}

fn run(rig: &Rig, caller: &str, args: &[&str]) -> Out {
    let out = ae()
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.home)
        .env("CONFIG_FILE", &rig.config)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.sock)
        .env("AE_NO_AUTOSTART", "1")
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", caller)
        .env_remove("AE_SENDER_OVERRIDE")
        .current_dir(&rig.project)
        .stdin(std::process::Stdio::null())
        .args(args)
        .output()
        .expect("private executable returned");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn refused_with_nothing_written(rig: &Rig, dispatcher: &Seat, out: &Out) {
    assert!(matches!(out.0, Some(1 | 2)), "{}", words(out));
    assert!(
        !rig.dir(TARGET).exists(),
        "no session record: {}",
        words(out)
    );
    assert!(
        !rig.sessions().iter().any(|row| row == TARGET),
        "no live session"
    );
    assert!(
        events(&dispatcher.dir).iter().all(|row| {
            row.action != "dispatch-request" || row.target_session.value() != Some(TARGET)
        }),
        "the refused create wrote no dispatch row"
    );
}

#[test]
fn a_create_refuses_default_seats_on_a_blocked_scope_and_names_each() {
    let (rig, dispatcher) = fixture("blocked-defaults");
    plant_block(&rig);
    let path = project(&rig, "blocked-lead", "blocked-pair");
    let out = run(
        &rig,
        &dispatcher.pane,
        &[TARGET, "--dir", &path, "--local", "--no-attach"],
    );
    refused_with_nothing_written(&rig, &dispatcher, &out);
    let why = words(&out);
    for named in [
        "lead",
        "blocked-lead",
        "colead",
        "blocked-pair",
        "client-muse",
        "blocked",
    ] {
        assert!(why.contains(named), "{named} missing: {why}");
    }
    assert!(why.contains("ae quota clear"), "the human's remedy: {why}");
    assert!(
        rig.home.join("vendorblock/client-muse.rec").is_file(),
        "a refusal never clears the block"
    );
}

#[test]
fn a_create_refuses_a_blocked_seat_override_with_nothing_written() {
    let (rig, dispatcher) = fixture("blocked-override");
    plant_block(&rig);
    let path = project(&rig, "fine-lead", "fine-pair");
    let out = run(
        &rig,
        &dispatcher.pane,
        &[
            TARGET,
            "--dir",
            &path,
            "--local",
            "--lead",
            "blocked-lead",
            "--no-attach",
        ],
    );
    refused_with_nothing_written(&rig, &dispatcher, &out);
    let why = words(&out);
    assert!(
        why.contains("client-muse") && why.contains("blocked"),
        "{why}"
    );
}

#[test]
fn a_create_with_unblocked_defaults_runs_beside_a_block_on_another_scope() {
    let (rig, dispatcher) = fixture("blocked-elsewhere");
    plant_block(&rig);
    let path = project(&rig, "fine-lead", "fine-pair");
    let out = run(
        &rig,
        &dispatcher.pane,
        &[TARGET, "--dir", &path, "--local", "--no-attach"],
    );
    assert_eq!(out.0, Some(0), "{}", words(&out));
    rig.wait_for_pane_command(TARGET, "main", "sleep");
    assert!(rig.sessions().iter().any(|row| row == TARGET));
    let meta = rig.meta(TARGET);
    for expected in ["profile.main=fine-lead", "profile.worker.0=fine-pair"] {
        assert!(
            meta.lines().any(|line| line == expected),
            "{expected}: {meta}"
        );
    }
    assert!(
        rig.home.join("vendorblock/client-muse.rec").is_file(),
        "the unrelated block stands"
    );
}
