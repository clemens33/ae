//! What a spawn says on the terminal while the box of its worker is not ready (slice jroot, row 2
//! of its waits). The oracle is the contract.

use super::{Rig, tmux_present};
use crate::cli::{OwnedScratch, ae};
use crate::support::edit_once;
use crate::typed::{Gate, HELD, PATIENCE, Shown, Typed};

const LINE: &str =
    "ae: waiting for helper (spawned.0), up to 15s: its input box is not ready for the brief";

/// The worker draws its box when the gate opens. The gate is shut.
fn held(tag: &str) -> (Rig, Gate) {
    let rig = Rig::new(tag);
    let gate = Gate::new(rig.scratch.join("claude.shut"));
    let claude = rig.scratch.join("claude");
    let script = std::fs::read_to_string(&claude).unwrap_or_default();
    // The first drawing. The other one follows a submit.
    let first = "draw(\"\");\nmy $buf";
    let waits = format!(
        "select(undef, undef, undef, 0.02) while {};\n{first}",
        gate.when_shut()
    );
    let made = std::fs::write(&claude, edit_once(&script, first, &waits));
    assert!(made.is_ok(), "SETUP: a slow worker: {made:?}");
    crate::warm::script(&claude);
    gate.shut();
    (rig, gate)
}

fn on_terminal(rig: &Rig, shown: Shown) -> Typed<impl Fn(&[&str]) -> (bool, String)> {
    let mut command = ae();
    command
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env_remove("AE_SENDER_OVERRIDE")
        .arg(ae::cli::SPAWN)
        .arg(&rig.dir)
        .args(["helper", "--using", "fake", "--", "do the thing"]);
    let tmux = move |args: &[&str]| rig.tmux(args);
    Typed::new(tmux, &rig.scratch, command, shown)
}

fn skip() -> bool {
    !tmux_present(&OwnedScratch::root("sp", "probe"))
}

/// RED on `e2dd2ff72`: the spawn says nothing until it ends.
///
/// Kills: a line after the wait or before 3 s of it, a second line, and a limit of another wait.
#[test]
fn a_spawn_says_once_that_the_box_is_not_ready_for_the_brief() {
    if skip() {
        return;
    }
    let (rig, gate) = held("swbox");
    let typed = on_terminal(&rig, Shown::Errors);
    let after = typed.sees(LINE);
    assert!(
        after.is_some_and(|after| after >= PATIENCE),
        "{after:?}: {}",
        typed.said()
    );
    gate.open();
    assert_eq!(typed.ends(), "0", "{}", typed.said());
    assert_eq!(typed.waits(), [LINE], "{}", typed.said());
    let spawned = typed.file();
    assert!(spawned.starts_with("Spawned helper in pane %"), "{spawned}");
    assert!(rig.submitted().contains("do the thing"));
}

/// The box takes the brief at once, and another delivery holds the pane for longer than the
/// patience of ae. Green before the slice, and RED on a clock that also runs while ae hands the
/// brief over: a paste, its proof and a pause of 1.5 s follow each ready box.
///
/// Kills: a line that says the box is not ready after ae saw that it is.
#[test]
fn a_spawn_says_nothing_of_a_box_that_was_ready_in_time() {
    if skip() {
        return;
    }
    let rig = Rig::new("swready");
    let locks = rig.hold_delivery_locks();
    let typed = on_terminal(&rig, Shown::Errors);
    // ae stores the brief as soon as the box is ready, and then waits for the pane.
    rig.wait_for_stored_brief("spawned.0");
    // Only a host that needs 3 s for the box shows a line by now.
    let before = typed.waits();
    std::thread::sleep(HELD);
    drop(locks);
    assert_eq!(typed.ends(), "0", "{}", typed.said());
    assert_eq!(typed.waits(), before, "{}", typed.said());
    assert!(rig.submitted().contains("do the thing"));
}

/// Control, green before and after: the lead that spawns the worker reads ae through a pipe.
#[test]
fn a_spawn_on_a_pipe_says_nothing_of_its_wait() {
    if skip() {
        return;
    }
    let (rig, gate) = held("swpipe");
    let typed = on_terminal(&rig, Shown::Output);
    let _ = rig.launch_argv_wait();
    std::thread::sleep(HELD);
    gate.open();
    assert_eq!(typed.ends(), "0", "{}", typed.said());
    assert!(typed.waits().is_empty(), "{}", typed.said());
    assert!(rig.submitted().contains("do the thing"));
}
