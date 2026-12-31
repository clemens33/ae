//! Codex seat tier acceptance from the agreed CLI and persisted-state contract.

#![allow(
    clippy::expect_used,
    reason = "private setup and command failures must name the failed fixture operation"
)]

use std::fs;
use std::time::{Duration, Instant};

use ae::json::{Value, parse};

use super::{Rig, ae, bare_session, helper, public, skip, stop};

pub(super) const ID: &str = "0199c0de-2222-4890-abcd-ef0123456789";

fn config(rig: &Rig, suffix: &str) -> String {
    let base = fs::read_to_string(&rig.config).expect("fixture config");
    fs::write(&rig.config, format!("{base}{suffix}")).expect("install fixture config");
    base
}

fn launch(rig: &Rig, args: &[&str]) {
    let (code, out, err) = rig.launch(args);
    assert_eq!(code, Some(0), "{out}{err}");
}

fn values(value: Option<&Value>) -> &[Value] {
    let Some(Value::Arr(values)) = value else {
        panic!("expected an array, got {value:?}");
    };
    values
}

fn tiers(rig: &Rig, session: &str, slot: &str) -> Vec<String> {
    let plan = parse(&rig.plan(session, slot)).expect("run plan JSON");
    let argv = values(plan.get("argv"));
    argv.windows(2)
        .filter(|pair| pair[0].as_str() == Some("-c"))
        .filter_map(|pair| {
            pair[1]
                .as_str()?
                .strip_prefix("service_tier=")
                .map(str::to_owned)
        })
        .collect()
}

pub(super) fn logged(rig: &Rig, marker: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let log = fs::read_to_string(&rig.launched).unwrap_or_default();
        if let Some(line) = log.lines().find(|line| line.contains(marker)) {
            return line.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "fake did not record {marker:?}: {log}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn seat_tiers(rig: &Rig, session: &str) -> Vec<(String, Value)> {
    let (code, out, err) = public(rig, &["list", "--json"]);
    assert_eq!(code, Some(0), "{out}{err}");
    let listing = parse(&out).expect("list JSON");
    let listed = values(listing.get("sessions"))
        .iter()
        .find(|entry| entry.get_str("name") == Some(session))
        .expect("listed fixture session");
    values(listed.get("agents"))
        .iter()
        .map(|seat| {
            (
                seat.get_str("name").expect("seat name").to_owned(),
                seat.get("tier").cloned().unwrap_or(Value::Null),
            )
        })
        .collect()
}

#[test]
fn roster_fast_applies_to_one_seat_and_survives_a_stopped_resume() {
    if skip() {
        return;
    }
    let rig = Rig::new("cf-roster", &["codex"], None);
    rig.without_chat();
    let session = "cftier";
    let _keeper = bare_session(&rig, &rig.sock, "cfkeeper");
    let base = config(
        &rig,
        &format!(
            "workers = peer\n[profiles]\nother = \"{} --model peer-control\"\n[roster]\npeer = other\n",
            rig.bin.join("codex").display()
        ),
    );
    let both_seats = fs::read_to_string(&rig.config).expect("two Codex seats");
    config(&rig, "[fast]\nlead = on\n");

    launch(&rig, &["--local", session]);
    assert_eq!(tiers(&rig, session, "main"), ["priority"]);
    assert!(tiers(&rig, session, "worker.0").is_empty());
    let _ = logged(&rig, "-c service_tier=priority");
    assert!(!logged(&rig, "--model peer-control").contains("service_tier="));
    let (code, out, err) = public(&rig, &["list"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(
        out.lines()
            .any(|row| row.contains("lead") && row.contains(" · fast")),
        "{out}"
    );
    assert_eq!(
        seat_tiers(&rig, session),
        [
            ("lead".to_owned(), Value::str("fast")),
            ("peer".to_owned(), Value::Null)
        ]
    );

    stop(&rig, session);
    fs::write(&rig.config, format!("{both_seats}[fast]\nlead = off\n")).expect("oppose saved tier");
    launch(&rig, &["--local", session]);
    assert_eq!(tiers(&rig, session, "main"), ["priority"]);
    assert!(tiers(&rig, session, "worker.0").is_empty());

    stop(&rig, session);
    fs::write(&rig.config, format!("{base}[fast]\nlead = off\n")).expect("new launch standard");
    launch(&rig, &["--local", "cfstandard"]);
    assert_eq!(tiers(&rig, "cfstandard", "main"), ["default"]);
}

pub(super) fn spawn(rig: &Rig, session: &str, args: &[&str]) -> std::process::Output {
    helper(&rig.dir(session).join("spawn"))
        .args(args)
        .env("HOME", &rig.scratch)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .output()
        .expect("run spawn")
}

#[test]
fn spawn_tier_beats_a_profile_setting_and_leaves_the_main_seat_alone() {
    if skip() {
        return;
    }
    let rig = Rig::new("cf-spawn", &["claude", "codex"], None);
    rig.without_chat();
    config(
        &rig,
        &format!(
            "[profiles]\nbase = \"{} --model base-pick -c service_tier=default\"\nrapid = \"{} --model rapid-pick -c service_tier=priority\"\n",
            rig.bin.join("codex").display(),
            rig.bin.join("codex").display()
        ),
    );
    let session = "cfspawn";
    launch(&rig, &["--local", session]);
    for (name, profile, flag, marker, expected) in [
        ("speedy", "base", "--fast", "--model base-pick", "priority"),
        (
            "steady",
            "rapid",
            "--no-fast",
            "--model rapid-pick",
            "default",
        ),
    ] {
        let out = spawn(
            &rig,
            session,
            &[name, "--using", profile, flag, "--", "synthetic task"],
        );
        assert!(out.status.success(), "{out:?}");
        let argv = logged(&rig, marker);
        let last_tier = argv
            .split_whitespace()
            .rev()
            .find_map(|arg| arg.strip_prefix("service_tier="));
        assert_eq!(last_tier, Some(expected), "{argv}");
    }
    assert!(tiers(&rig, session, "main").is_empty());
}

#[test]
fn unsupported_or_conflicting_spawn_options_produce_no_seat() {
    if skip() {
        return;
    }
    let rig = Rig::new("cf-bad-spawn", &["claude", "codex"], None);
    rig.without_chat();
    let session = "cfbadspawn";
    launch(&rig, &["--local", session]);
    assert!(!rig.launch_argv().is_empty());
    let before = rig.panes(session);
    for flag in ["--fast", "--no-fast"] {
        let out = spawn(
            &rig,
            session,
            &["refused", "--using", "claude", flag, "--", "synthetic task"],
        );
        assert!(!out.status.success(), "{out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains(flag) && err.to_ascii_lowercase().contains("codex"),
            "{err}"
        );
    }
    let both = spawn(
        &rig,
        session,
        &[
            "refused",
            "--using",
            "codex",
            "--fast",
            "--no-fast",
            "--",
            "synthetic task",
        ],
    );
    assert!(!both.status.success(), "{both:?}");
    assert_eq!(rig.panes(session), before);
    assert!(!rig.meta(session).contains("seat.spawned."));
}

#[test]
fn roster_tier_for_a_claude_seat_refuses_before_launch() {
    if skip() {
        return;
    }
    let rig = Rig::new("cf-bad-roster", &["claude"], None);
    config(&rig, "\n[fast]\nlead = on\n");
    let session = "cfbadroster";
    let (code, out, err) = rig.launch(&["--local", session]);
    assert_ne!(code, Some(0), "{out}{err}");
    assert!(
        err.contains("lead") && err.to_ascii_lowercase().contains("codex"),
        "{err}"
    );
    assert!(!rig.sessions().iter().any(|name| name == session));
    assert!(!rig.launched.exists());
}

pub(super) fn register_conversation(rig: &Rig, session: &str, home: &str, slot: &str) {
    let meta = rig.meta(session);
    let row = |key: &str| {
        meta.lines()
            .find_map(|line| line.strip_prefix(key))
            .expect("published launch identity")
    };
    let floor = row(&format!("capture_floor.{slot}="))
        .parse()
        .expect("epoch");
    let token = row(&format!("launch_id.{slot}="));
    let born = ae::time::Timestamp::from_epoch(floor).to_string();
    let date = born[..10].replace('-', "/");
    let day = rig.scratch.join(home).join("sessions").join(date);
    fs::create_dir_all(&day).expect("private rollout directory");
    let cwd = Value::str(rig.project.to_string_lossy()).render();
    fs::write(
        day.join(format!("rollout-{ID}.jsonl")),
        format!(
            "{{\"timestamp\":\"{born}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{ID}\",\"cwd\":{cwd}}}}}\n\
             {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\
             \"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={token}\"}}]}}}}\n"
        ),
    ).expect("fake Codex persists the developer token and conversation id");
    let registered = helper(&rig.dir(session).join("_register-sid"))
        .args([slot, ID])
        .env("HOME", &rig.scratch)
        .output()
        .expect("register rollout");
    assert!(registered.status.success(), "{registered:?}");
}

/// The realistic fake as `script`: it draws the footer and a pasted text, which ae
/// proves before Enter. It also logs its argv, as the fake of the rig does.
fn drawing_codex(rig: &Rig, script: &std::path::Path) {
    crate::codexfake::install(
        script,
        &rig.scratch,
        crate::codexfake::Plan {
            frames: crate::codexfake::AT_80,
            ..crate::codexfake::Plan::KNOWN
        },
    );
    log_argv(rig, script);
}

pub(super) fn log_argv(rig: &Rig, script: &std::path::Path) {
    let fake = fs::read_to_string(script).expect("the installed fake");
    let head = "use warnings;\n";
    assert!(fake.contains(head), "SETUP: where the argv log goes");
    let log = format!(
        "{head}{{ open(my $log, '>>', '{}') or die; print $log join(' ', @ARGV), \"\\n\"; close($log); }}\n",
        rig.launched.display()
    );
    fs::write(script, fake.replacen(head, &log, 1)).expect("log the argv");
}

#[test]
fn tier_only_reseat_keeps_the_selected_account_and_exact_conversation() {
    if skip() {
        return;
    }
    let rig = Rig::new("cf-reseat", &["codex"], None);
    rig.without_chat();
    // Darwin reports the interpreter of a shebang script as the process name.
    // Run the same script with a native interpreter whose basename is codex.
    let codex = rig.bin.join("codex");
    let script = rig.scratch.join("codex");
    fs::remove_file(&codex).expect("make room for the native interpreter");
    drawing_codex(&rig, &script);
    fs::copy("/usr/bin/perl", &codex).expect("name the native interpreter codex");
    crate::warm::perl(&codex);
    let alt = rig.scratch.join("codex-alt");
    fs::create_dir(&alt).expect("distinct Codex account");
    let cfg = fs::read_to_string(&rig.config).expect("fixture config");
    let profile = format!("codex = \"{}\"", codex.display());
    let native_profile = format!("codex = \"{} {}\"", codex.display(), script.display());
    fs::write(
        &rig.config,
        format!(
            "{}\n[clients]\nalt = {} config_home=$HOME/codex-alt\n[client_pairs]\ncodex = alt\n",
            cfg.replace(&profile, &native_profile)
                .replace("lead = codex", "orchestrator = codex")
                .replace("main = lead", "main = orchestrator"),
            codex.display()
        ),
    )
    .expect("orchestrator and alternate account config");
    let session = "orchestrator";
    launch(
        &rig,
        &["--local", session, "--seat", "orchestrator=codex@alt"],
    );
    assert!(!rig.launch_argv().is_empty());
    register_conversation(&rig, session, "codex-alt", "main");
    let pane = rig
        .panes(session)
        .into_iter()
        .find(|(_, slot, _)| slot == "main")
        .expect("main pane")
        .0;
    // The frames of the fake are 80 columns wide.
    assert!(
        rig.tmux(&["resize-window", "-t", &pane, "-x", "80", "-y", "24"])
            .0
    );
    for (flag, value, stored) in [
        ("--fast", "priority", "fast"),
        ("--no-fast", "default", "standard"),
    ] {
        // Emulate the harness having exited to its pane's shell. The new
        // process and conversation must still be started by the real reseat.
        assert!(
            rig.tmux(&["respawn-pane", "-k", "-t", &pane, "exec /bin/sh"])
                .0
        );
        crate::support::pane_command(
            |args| rig.tmux(args),
            &pane,
            Instant::now() + crate::support::PANE_WAIT,
            crate::support::is_shell,
        );
        fs::write(&rig.launched, "").expect("fresh fake argv log");
        fs::write(rig.scratch.join("codex.log"), "").expect("fresh fake input log");
        let _ = fs::remove_file(rig.scratch.join("codex.turn"));
        let (code, out, err) = public(&rig, &["reseat", session, "orchestrator", flag]);
        assert_eq!(code, Some(0), "{out}{err}");
        let argv = logged(&rig, &format!("-c service_tier={value}"));
        let resume = argv
            .find(&format!("resume {ID}"))
            .expect("same conversation on real argv");
        let tier = argv
            .find(&format!("-c service_tier={value}"))
            .expect("tier override on real argv");
        assert!(resume < tier, "Codex resume config follows the id: {argv}");
        let meta = rig.meta(session);
        assert!(meta.contains("client.main=alt\n"), "{meta}");
        let canonical = fs::canonicalize(&alt).expect("canonical account");
        assert!(
            meta.contains(&format!("config_home.main={}\n", canonical.display())),
            "{meta}"
        );
        assert_eq!(
            seat_tiers(&rig, session),
            [("orchestrator".to_owned(), Value::str(stored))]
        );
        // The rollout proves the id, so the one resume turn delivers the instructions update.
        assert!(
            meta.contains(&format!("harness_session.main={ID}\n")),
            "{meta}"
        );
        let turn = crate::codexfake::turn(&rig.scratch);
        let intro = "ae: this conversation was resumed. You are agent orchestrator (slot main)";
        assert!(turn.contains(intro), "{turn}");
        assert!(turn.contains("INSTRUCTIONS UPDATE (ae "), "{turn}");
        assert!(!turn.contains("_register-sid main"), "{turn}");
        assert_eq!(
            crate::codexfake::taken(&rig.scratch),
            ["paste ready", "enter ready draft", "turn sent"],
            "exactly one delivered instructions update"
        );
    }
}

#[test]
fn non_codex_reseat_refuses_the_tier_before_stopping_the_seat() {
    if skip() {
        return;
    }
    let rig = Rig::new("cf-bad-reseat", &["claude", "codex"], None);
    rig.without_chat();
    let session = "cfbadreseat";
    launch(&rig, &["--local", session]);
    assert!(!rig.launch_argv().is_empty());
    let before = rig.meta(session);
    let (_, pid_before) = rig.tmux(&["list-panes", "-t", session, "-F", "#{pane_pid}"]);
    let (code, out, err) = public(&rig, &["reseat", session, "lead", "--fast"]);
    assert_ne!(code, Some(0), "{out}{err}");
    assert!(
        err.contains("--fast") && err.to_ascii_lowercase().contains("codex"),
        "{err}"
    );
    assert_eq!(rig.meta(session), before);
    let (_, pid_after) = rig.tmux(&["list-panes", "-t", session, "-F", "#{pane_pid}"]);
    assert_eq!(
        pid_after, pid_before,
        "refusal leaves the pane process intact"
    );
}

#[test]
fn malformed_tier_meta_refuses_to_launch_the_seat() {
    if skip() {
        return;
    }
    let rig = Rig::new("cf-bad-meta", &["codex"], None);
    rig.without_chat();
    let session = "cfbadmeta";
    launch(&rig, &["--local", session]);
    assert!(!rig.launch_argv().is_empty());
    stop(&rig, session);
    let path = rig.dir(session).join("meta");
    let base = fs::read_to_string(&path).expect("real seat metadata");
    for rows in ["tier.main=sprint\n", "tier.main=fast\ntier.main=standard\n"] {
        fs::write(&path, format!("{base}{rows}")).expect("damaged seat preference");
        let out = ae()
            .env("HOME", &rig.scratch)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .args([ae::cli::RUN, "--print"])
            .arg(rig.dir(session))
            .arg("main")
            .output()
            .expect("compose the start");
        assert!(!out.status.success(), "{rows:?}: {out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("tier.main"), "{err}");
    }
}
