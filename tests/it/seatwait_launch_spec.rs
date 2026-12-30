//! What a start and a resume say on the terminal while they wait for a seat (slice jroot, rows 1
//! and 4 of its waits). The oracle is the contract: one line for each seat that keeps the command
//! for 3 s, at that moment, and nothing for whoever reads ae through a pipe.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use super::{Rig, SILENT_AGENT, bare_session, skip, stop};
use crate::cli::{Runner, ae};
use crate::codexfake::taken;
use crate::typed::{Gate, HELD, PATIENCE, Shown, TAKEN, Typed, codex_waits, held_codex};

/// A resume pastes the start text of a Codex. One limit holds from the wait for its box to the proof
/// that the text was sent, so the line is true at each moment of it.
fn box_of(seat: &str) -> String {
    format!("ae: waiting for {seat}, up to 30s: it has not accepted the start text yet")
}

/// A stopped session. Each of its seats is a Codex with a gate.
struct Stopped {
    rig: Rig,
    session: &'static str,
    /// The files and the gate of each seat, the lead first.
    seats: Vec<(PathBuf, Gate)>,
}

impl Stopped {
    fn new(tag: &str, session: &'static str, names: &[&str]) -> Self {
        let rig = Rig::new(tag, &[], None);
        let _keep = bare_session(&rig, &rig.sock, "keeper");
        // The stand-in draws frames of 200 columns.
        let size = ["set-option", "-g", "default-size", "200x50"];
        assert!(rig.tmux(&size).0, "SETUP: the size of a window");
        let (mut profiles, mut roster) = (String::new(), String::new());
        let mut seats = Vec::new();
        for name in names {
            let dir = rig.scratch.join(name);
            assert!(std::fs::create_dir(&dir).is_ok(), "SETUP: files of {name}");
            let gate = held_codex(&dir.join("codex"), &dir);
            let _ = writeln!(profiles, "own-{name} = \"{}/codex\"", dir.display());
            let _ = writeln!(roster, "{name} = own-{name}");
            seats.push((dir, gate));
        }
        let mut config = format!(
            "[profiles]\n{profiles}\n[roster]\n{roster}\n[workspace]\nmain = {}\n\
             layout = lead-solo\nwatchdog = false\nchat = off\n",
            names[0]
        );
        if names.len() > 1 {
            let _ = writeln!(config, "workers = {}", names[1..].join(", "));
        }
        assert!(
            std::fs::write(&rig.config, config).is_ok(),
            "SETUP: a config"
        );
        let (code, out, err) = rig.launch(&["--local", session]);
        assert_eq!(code, Some(0), "SETUP: the first start: {out}{err}");
        stop(&rig, session);
        Self {
            rig,
            session,
            seats,
        }
    }

    fn resume(&self) -> Runner {
        starting(&self.rig, self.session)
    }
}

fn starting(rig: &Rig, session: &str) -> Runner {
    let socket = rig.sock.display().to_string();
    rig.launch_command_with_server("socket", &socket, &["--local", session])
}

fn on_terminal(
    rig: &Rig,
    command: Runner,
    shown: Shown,
) -> Typed<impl Fn(&[&str]) -> (bool, String)> {
    let tmux = move |args: &[&str]| rig.tmux(args);
    Typed::new(tmux, &rig.scratch, command, shown)
}

/// RED on `e2dd2ff72`: the resume says nothing until it ends.
///
/// Kills: a line after the wait or before 3 s of it, one clock or one line for the whole command, a
/// second line for the same seat, and a line for the last seat, whose box is ready at its turn.
#[test]
fn a_resume_names_each_seat_that_it_waits_for_once() {
    if skip() {
        return;
    }
    let held = Stopped::new("swseats", "lnswseats", &["lead", "ann", "ben"]);
    let [(lead, lead_gate), (ann, ann_gate), (ben, _)] = &held.seats[..] else {
        panic!("SETUP: three seats");
    };
    lead_gate.shut();
    ann_gate.shut();
    let typed = on_terminal(&held.rig, held.resume(), Shown::Errors);
    let [first, second] = ["lead (main)", "ann (worker.0)"].map(box_of);
    // The wait for a seat begins when the seat before it has its text.
    let mut opened = Duration::ZERO;
    for (line, gate) in [(&first, lead_gate), (&second, ann_gate)] {
        let after = typed.sees(line);
        assert!(
            after.is_some_and(|after| after >= opened + PATIENCE),
            "{line} after {after:?}, not before {opened:?} and 3 s: {}",
            typed.said()
        );
        opened = typed.age();
        gate.open();
    }
    assert_eq!(typed.ends(), "0", "{}", typed.said());
    assert_eq!(typed.waits(), [first, second], "{}", typed.said());
    for seat in [lead, ann, ben] {
        assert_eq!(taken(seat), TAKEN, "{}", typed.said());
    }
    let started = format!("Session '{}' started.", held.session);
    assert!(typed.file().contains(&started), "{}", typed.said());
}

/// Control, green before and after: an agent, the app and a bridge read ae through a pipe.
#[test]
fn a_resume_on_a_pipe_says_nothing_of_its_wait() {
    if skip() {
        return;
    }
    let held = Stopped::new("swpipe", "lnswpipe", &["lead"]);
    let (lead, gate) = &held.seats[0];
    gate.shut();
    let typed = on_terminal(&held.rig, held.resume(), Shown::Output);
    codex_waits(lead);
    std::thread::sleep(HELD);
    gate.open();
    assert_eq!(typed.ends(), "0", "{}", typed.said());
    assert!(typed.waits().is_empty(), "{}", typed.said());
    assert_eq!(taken(lead), TAKEN, "{}", typed.said());
}

/// RED on `e2dd2ff72`: the restore collects what the resume says, and shows none of the wait.
#[test]
fn a_restore_shows_what_its_session_waits_for() {
    if skip() {
        return;
    }
    let held = Stopped::new("swrest", "lnswrest", &["lead"]);
    let rig = &held.rig;
    let (lead, gate) = &held.seats[0];
    // The session ran ten minutes, and its watchdog looked at it a minute ago.
    let dir = rig.dir(held.session);
    let launched = ae::time::Timestamp::now().epoch() - 600;
    let stamped = std::fs::write(dir.join(".launch-attempt"), format!("{launched}\n"));
    let beat = std::fs::File::create(dir.join(".watchdog-beat"))
        .and_then(|beat| beat.set_modified(SystemTime::now() - Duration::from_mins(1)));
    assert!(
        stamped.is_ok() && beat.is_ok(),
        "SETUP: {stamped:?} {beat:?}"
    );
    gate.shut();
    let mut command = ae();
    command
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.home)
        .env("CONFIG_FILE", &rig.config)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env("AE_TMUX_SERVER", &rig.sock)
        .env("AE_NO_AUTOSTART", "1")
        .current_dir(&rig.project)
        .arg("--no-attach");
    let typed = on_terminal(rig, command, Shown::Errors);
    let line = box_of("lead (main)");
    let after = typed.sees(&line);
    assert!(
        after.is_some_and(|after| after >= PATIENCE),
        "{after:?}: {}",
        typed.said()
    );
    gate.open();
    assert_eq!(typed.ends(), "0", "{}", typed.said());
    assert_eq!(typed.waits(), [line], "{}", typed.said());
    assert_eq!(taken(lead), TAKEN, "{}", typed.said());
    let restored = format!("ae: restored {}", held.session);
    assert!(typed.file().contains(&restored), "{}", typed.said());
}

/// The tool never draws a box, so ae looks at its pane for a folder question 15 times.
///
/// RED on `e2dd2ff72`: ae says nothing. Only a slow host gets `ae: still reading seat lead (main)
/// for folder trust` before the last look, and a pipe gets it, too.
///
/// Kills: a line before 3 s of the wait or at its end, and the old line beside the new one.
#[test]
fn a_fresh_start_says_once_that_it_checks_for_a_folder_question() {
    if skip() {
        return;
    }
    let rig = Rig::new("swfresh", &["claude"], None);
    let _keep = bare_session(&rig, &rig.sock, "keeper");
    rig.without_chat();
    let claude = rig.bin.join("claude");
    let silent = SILENT_AGENT.replace("__LAUNCHED__", &rig.launched.display().to_string());
    assert!(std::fs::write(&claude, silent).is_ok(), "SETUP: no box");
    crate::warm::script(&claude);
    let person = on_terminal(&rig, starting(&rig, "lnswshown"), Shown::Errors);
    let agent = on_terminal(&rig, starting(&rig, "lnswpiped"), Shown::Output);
    let line = "ae: waiting for lead (main): checking for a folder trust question";
    let after = person.sees(line);
    assert_eq!(person.ends(), "0", "{}", person.said());
    let over = person.age();
    // All 15 looks take at least 15 s, so a line in time leaves most of them.
    assert!(
        after.is_some_and(|after| after >= PATIENCE && after + Duration::from_secs(8) <= over),
        "{after:?} of {over:?}: {}",
        person.said()
    );
    assert_eq!(person.waits(), [line], "{}", person.said());
    assert_eq!(agent.ends(), "0", "{}", agent.said());
    assert!(agent.waits().is_empty(), "{}", agent.said());
    for said in [person.said(), agent.said()] {
        assert!(!said.contains("still reading"), "{said}");
        assert!(said.contains("started. Attach with:"), "{said}");
    }
}
