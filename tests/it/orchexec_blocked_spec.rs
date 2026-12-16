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

/// The lead-pair fixture the lifecycle acceptance uses, plus two client rows
/// bound to the rig's private inert fakes: `muse`, the scope the block lands
/// on, and `cc`, a second identified scope that nothing blocks. A profile whose
/// launch word is `muse` sits on the blocked scope and, where the block is
/// bypassed, starts that fake and never a real harness.
fn fixture(tag: &str) -> (Rig, Seat) {
    let rig = Rig::new(tag, &["muse", "claude"], None);
    let pair = IDLE_CONFIG
        .replace("lead = idle\n", "lead = idle\ncolead = idle\n")
        .replace("layout = vertical", "layout = lead-pair");
    fs::write(
        &rig.config,
        format!(
            "{pair}workers = colead\nchat = off\nauto_upgrade = off\nquota = off\n\n[clients]\nmuse = {}\ncc = {}\n",
            rig.bin.join("muse").display(),
            rig.bin.join("claude").display()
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
        format!(
            "[profiles]\nblocked-lead = \"muse --model m\"\nblocked-pair = \"muse --model n\"\n\
             fine-lead = \"cc --model m\"\nfine-pair = \"cc --model n\"\n\
             unbound-lead = \"{} --model unbound\"\nunmanaged-pair = \"sleep 604\"\n\
             [roster]\nlead = {lead}\ncolead = {colead}\n",
            rig.bin.join("claude").display()
        ),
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
    assert!(!rig.launched.exists(), "no harness was started");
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
        "seat 'lead' (profile 'blocked-lead')",
        "seat 'colead' (profile 'blocked-pair')",
        "scope client-muse blocked",
        "ae quota clear client-muse",
    ] {
        assert!(why.contains(named), "{named} missing: {why}");
    }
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
    for named in [
        "seat 'lead' (profile 'blocked-lead')",
        "scope client-muse blocked",
        "ae quota clear client-muse",
    ] {
        assert!(why.contains(named), "{named} missing: {why}");
    }
    assert!(!why.contains("seat 'colead'"), "{why}");
}

#[test]
fn a_create_names_a_blocked_override_beside_a_blocked_default() {
    let (rig, dispatcher) = fixture("blocked-override-and-default");
    plant_block(&rig);
    let path = project(&rig, "fine-lead", "blocked-pair");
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
    for named in [
        "seat 'lead' (profile 'blocked-lead')",
        "seat 'colead' (profile 'blocked-pair')",
        "ae quota clear client-muse",
    ] {
        assert!(why.contains(named), "{named} missing: {why}");
    }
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
    assert!(rig.sessions().iter().any(|row| row == TARGET));
    let started = (0..200).any(|_| {
        let log = fs::read_to_string(&rig.launched).unwrap_or_default();
        let both = log.contains("--model m") && log.contains("--model n");
        if !both {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        both
    });
    assert!(started, "both defaults started their own client's fake");
    let meta = rig.meta(TARGET);
    for expected in [
        "profile.main=fine-lead",
        "profile.worker.0=fine-pair",
        "agent_bin.main=claude",
        "agent_bin.worker.0=claude",
    ] {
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

#[test]
fn a_create_whose_roster_does_not_resolve_refuses_before_any_request() {
    let (rig, dispatcher) = fixture("unresolved-roster");
    plant_block(&rig);
    let path = project(&rig, "missing-profile", "fine-pair");
    let out = run(
        &rig,
        &dispatcher.pane,
        &[TARGET, "--dir", &path, "--local", "--no-attach"],
    );
    refused_with_nothing_written(&rig, &dispatcher, &out);
    assert!(words(&out).contains("missing-profile"), "{}", words(&out));
}

#[test]
fn a_create_refuses_a_default_harness_with_no_identified_scope() {
    let (rig, dispatcher) = fixture("unidentified-default");
    let path = project(&rig, "unbound-lead", "fine-pair");
    let out = run(
        &rig,
        &dispatcher.pane,
        &[TARGET, "--dir", &path, "--local", "--no-attach"],
    );
    refused_with_nothing_written(&rig, &dispatcher, &out);
    let why = words(&out);
    assert!(
        why.contains("seat 'lead' (profile 'unbound-lead')")
            && why.contains("scope cannot be identified"),
        "{why}"
    );
}

#[test]
fn a_create_refuses_an_override_harness_with_no_identified_scope() {
    let (rig, dispatcher) = fixture("unidentified-override");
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
            "unbound-lead",
            "--no-attach",
        ],
    );
    refused_with_nothing_written(&rig, &dispatcher, &out);
    let why = words(&out);
    assert!(
        why.contains("seat 'lead' (profile 'unbound-lead')")
            && why.contains("scope cannot be identified"),
        "{why}"
    );
}

#[test]
fn a_create_accepts_an_identified_scope_without_readings_and_an_unmanaged_command() {
    let (rig, dispatcher) = fixture("scope-without-readings");
    let config = fs::read_to_string(&rig.config).expect("fixture config");
    fs::write(&rig.config, config.replace("quota = off", "quota = on"))
        .expect("enable quota awareness without supplying readings");
    let path = project(&rig, "fine-lead", "unmanaged-pair");
    let out = run(
        &rig,
        &dispatcher.pane,
        &[TARGET, "--dir", &path, "--local", "--no-attach"],
    );
    assert_eq!(out.0, Some(0), "{}", words(&out));
    rig.wait_for_pane_command(TARGET, "worker.0", "sleep");
    let launched = (0..200).any(|_| {
        let started = fs::read_to_string(&rig.launched).is_ok_and(|log| log.contains("--model m"));
        if !started {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        started
    });
    assert!(launched, "the known client starts without a quota reading");
    let meta = rig.meta(TARGET);
    for expected in [
        "quota=on",
        "profile.main=fine-lead",
        "agent_bin.main=claude",
        "profile.worker.0=unmanaged-pair",
    ] {
        assert!(
            meta.lines().any(|line| line == expected),
            "{expected}: {meta}"
        );
    }
    assert!(
        !rig.dir(TARGET).join("quota-history").exists(),
        "creation does not populate quota history"
    );
}

#[test]
fn a_create_on_an_occupied_name_keeps_the_occupied_refusal_beside_a_block() {
    let (rig, dispatcher) = fixture("blocked-occupied");
    let path = project(&rig, "fine-lead", "fine-pair");
    let args = [TARGET, "--dir", &path, "--local", "--no-attach"];
    let first = run(&rig, &dispatcher.pane, &args);
    assert_eq!(first.0, Some(0), "{}", words(&first));
    plant_block(&rig);
    project(&rig, "blocked-lead", "blocked-pair");
    let out = run(&rig, &dispatcher.pane, &args);
    assert!(matches!(out.0, Some(1 | 2)), "{}", words(&out));
    let why = words(&out);
    assert!(why.contains("already exists"), "{why}");
    assert!(!why.contains("scope client-muse blocked"), "{why}");
}

#[test]
fn a_start_of_a_leftover_state_path_keeps_the_absent_refusal_beside_a_block() {
    let (rig, dispatcher) = fixture("blocked-leftover");
    let config = fs::read_to_string(&rig.config).expect("fixture config");
    fs::write(
        &rig.config,
        config
            .replace(
                "[profiles]\n",
                "[profiles]\nblocked-lead = \"muse --model m\"\n",
            )
            .replace("lead = idle\ncolead", "lead = blocked-lead\ncolead"),
    )
    .expect("the blocked roster as the global default");
    fs::create_dir_all(rig.dir(TARGET)).expect("a state path with no record");
    plant_block(&rig);
    let out = run(&rig, &dispatcher.pane, &[TARGET, "--no-attach"]);
    assert!(matches!(out.0, Some(1 | 2)), "{}", words(&out));
    let why = words(&out);
    assert!(why.contains("no session"), "{why}");
    assert!(!why.contains("scope client-muse blocked"), "{why}");
}
