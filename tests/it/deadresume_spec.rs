//! A resumed seat whose tool ends at its start (slice bdead, rows 4 and 6 of its contract).
//!
//! ORACLE: the contract: the proof is a record of THIS start, and a turn that was due is kept. A
//! resume keeps the launch id of the seat, and the journal still holds the record of its first start.

use super::{Rig, bare_session, skip, stop};
use crate::deadtool::{self, CODEX, CODEX_SAYS};
use std::time::{Duration, Instant};

/// How long a start waits for the input box of a resumed Codex before it gives up its turn.
const TURN_WAIT: Duration = Duration::from_secs(30);

/// The settings of this rig keep the watchdog off, and nobody else could take a mark away again.
///
/// RED on join147: exit 0 for the dead tool, after more than 30 s.
///
/// Kills: a record of the first start as the proof (the healthy tool behind the slow shell), a turn
/// that is lost, a wait for the box of a tool that ends during this wait, and a mark without a
/// watchdog.
#[test]
fn a_resume_is_judged_by_its_own_start() {
    if skip() {
        return;
    }
    let session = "deadresume";
    let rig = Rig::new(session, &["codex"], None);
    bare_session(&rig, &rig.sock, "keeper");
    let panes_run = |shell: &str| {
        let set = rig.tmux(&["set-option", "-g", "default-command", shell]);
        assert!(set.0, "SETUP: the shell of a new pane");
    };
    let (code, out, err) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(!rig.launch_argv().is_empty(), "SETUP: the tool ran once");
    stop(&rig, session);

    panes_run(&deadtool::slow_shell(&rig.scratch, "sleep 4"));
    let (code, out, err) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "behind a slow shell: {out}\n{err}");
    assert!(
        out.contains("Resuming session") && !err.contains("ended at its start"),
        "{out}\n{err}"
    );
    stop(&rig, session);

    panes_run(deadtool::SHELL);
    deadtool::ends_after(&rig.bin.join("codex"), 3, CODEX);
    let kept = rig.dir(session).join("undelivered.launch-main.txt");
    let _ = std::fs::remove_file(&kept);
    let rows = |action: &str| {
        let journal = std::fs::read_to_string(rig.dir(session).join("events.jsonl"));
        let action = format!("\"action\":\"{action}\"");
        journal.unwrap_or_default().matches(&action).count()
    };
    let lost = rows("launch-delivery-failed");
    let begun = Instant::now();
    let (code, out, err) = rig.launch(&["--local", session]);
    let took = begun.elapsed();
    assert_eq!(code, Some(1), "{out}\n{err}");
    assert!(!out.contains("started."), "{out}");
    let told: Vec<&str> = err
        .lines()
        .filter(|line| line.contains("seat lead (main) ended"))
        .collect();
    let line = format!(
        "Error: seat lead (main) ended at its start: {CODEX_SAYS} — fix it, then run: ae @{session} relaunch lead"
    );
    assert_eq!(told, [line], "{err}");
    assert!(took < TURN_WAIT, "{took:?}: {err}");
    let turn = std::fs::read_to_string(&kept).unwrap_or_default();
    assert!(turn.contains("_register-sid"), "the due turn: {turn:?}");
    assert_eq!(rows("launch-delivery-failed"), lost + 1, "{err}");
    assert_eq!(rows("alert"), 0, "{err}");
}
