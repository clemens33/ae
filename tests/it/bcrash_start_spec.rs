//! Acceptance of a start that finds a lost conversation or open requests (slice `bcrash`): live
//! tools in a private tmux, from the first start to a relaunch.
//!
//! The expected texts come from the contract, never from a run. Each test names the line of the
//! base `9e5865630` that makes it fail.

#![allow(
    clippy::expect_used,
    reason = "a setup that fails names the missing fact"
)]

#[path = "stopwork_spec.rs"]
mod stopwork_spec;

#[path = "codexresume158.rs"]
mod codexresume158;

use std::time::{Duration, Instant};

use super::{Rig, pair_rig, plant_transcript, public, skip, stop};
use crate::codexfake::{Plan, install, turn};
use crate::o6ctx_spec::bcrash_context_spec::{between, block, id};
use crate::support::{PANE_WAIT, edit_once, evidence, is_shell, pane_command};

/// Let the fake of `tool` run as a copy of perl with the name of the tool, and give its script.
/// macOS names a script after its interpreter, and ae looks for the tool by its name.
fn native(rig: &Rig, tool: &str) -> std::path::PathBuf {
    let (bin, script) = (rig.bin.join(tool), rig.scratch.join(tool));
    std::fs::rename(&bin, &script).expect("the script of the fake");
    std::fs::copy("/usr/bin/perl", &bin).expect("the interpreter of the fake");
    crate::warm::perl(&bin);
    let command = format!("{tool} = \"{}", bin.display());
    edit(rig, &command, &format!("{command} {}", script.display()));
    script
}

/// Replace one piece of the config.
fn edit(rig: &Rig, piece: &str, new: &str) {
    let config = std::fs::read_to_string(&rig.config).expect("the config");
    std::fs::write(&rig.config, edit_once(&config, piece, new)).expect("the edited config");
}

/// Start the session, and give what the report says about it.
fn start(rig: &Rig, session: &str) -> Vec<String> {
    let (code, out, err) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    // The mark of the first start of a seat makes the next one a resume. One window has no seat.
    let panes = rig.panes(session);
    for (_, slot, name) in panes.iter().filter(|(_, slot, _)| !slot.is_empty()) {
        let mark = rig.dir(session).join(format!("launch.{slot}.started"));
        evidence(&format!("a start of {name}"), || {
            if mark.is_file() {
                Ok(())
            } else {
                Err(format!("no {}", mark.display()))
            }
        });
    }
    out.lines()
        .filter(|line| line.starts_with("Session '"))
        .map(|line| line.split(" Attach with: ").next().unwrap_or(line))
        .map(str::to_owned)
        .collect()
}

/// The value of one row of the meta of the session.
fn recorded(rig: &Rig, session: &str, key: &str) -> String {
    let meta = rig.meta(session);
    let row = meta.lines().find_map(|line| line.strip_prefix(key));
    row.unwrap_or_else(|| panic!("SETUP: no {key} in {meta}"))
        .to_owned()
}

/// Red at `session_launch.rs:1869`: the report says that the session started, and nothing else.
///
/// amy runs in the first start alone. Then her tool ends at once, and the line about an ended seat
/// is the only one about her. At the third start lead keeps its conversation, so its older loss in
/// the journal says nothing.
#[test]
fn a_start_names_each_running_seat_that_lost_its_conversation() {
    if skip() {
        return;
    }
    let session = "bcloss";
    let rig = pair_rig(session);
    rig.without_chat();
    let claude = native(&rig, "claude");
    native(&rig, "codex");
    let amy = rig.scratch.join("amy-claude");
    std::fs::copy(claude, &amy).expect("the script of amy");
    let brief = format!(
        "\nbrief = \"{} {}\"\n\n[roster]\namy = brief\n",
        rig.bin.join("claude").display(),
        amy.display()
    );
    edit(&rig, "\n[roster]\n", &brief);
    edit(&rig, "workers = colead\n", "workers = colead, amy\n");
    let conversation = || recorded(&rig, session, "harness_session.main=");

    let first = start(&rig, session);
    let lost = conversation();
    // Both seats acted, so a conversation that is gone is a loss and not a first one.
    for seat in ["lead", "colead"] {
        let now = ae::time::Timestamp::now();
        let act = ae::state::event_line(now, seat, "state", "working", "checking the build");
        let journal = ae::store::open(&rig.dir(session));
        journal.append_event(&act).expect("an act of the seat");
    }
    stop(&rig, session);
    std::fs::write(&amy, "exit 1;\n").expect("a tool that ends at once");
    let second = start(&rig, session);
    let kept = evidence("a new conversation of lead", || {
        let now = conversation();
        if now == lost { Err(now) } else { Ok(now) }
    });
    let project = std::fs::canonicalize(&rig.project).expect("the physical project");
    plant_transcript(&rig.scratch.join(".claude"), &project, &kept);
    stop(&rig, session);
    let third = start(&rig, session);
    assert_eq!(conversation(), kept, "SETUP: lead kept its conversation");

    let said = |what: &str| format!("Session '{session}'{what}");
    let fresh = "start chose a fresh conversation";
    let lead = format!(": lead {fresh}; {} was not resumed (not-found)", &lost[..8]);
    let colead = format!(": colead {fresh}; no conversation id was recorded (no-id)");
    let started = " started.";
    assert_eq!(
        [first, second, third],
        [
            vec![said(started)],
            vec![said(&lead), said(&colead), said(started)],
            vec![said(&colead), said(started)]
        ]
    );
}

/// Red at `session_launch/ready.rs:68` and `seat_relaunch.rs:1318`: the turn that a start and a
/// relaunch paste never asks the journal. Without an open request the turn stays as it is.
#[test]
fn a_pending_codex_still_registers_and_names_its_open_requests() {
    if skip() {
        return;
    }
    let session = "bcturn";
    let rig = Rig::new(session, &["codex"], None);
    rig.without_chat();
    let plan = Plan {
        starting: Duration::ZERO,
        late: Duration::ZERO,
        ..Plan::KNOWN
    };
    install(&native(&rig, "codex"), &rig.scratch, plan);
    let pasted = || {
        let text = turn(&rig.scratch);
        std::fs::remove_file(rig.scratch.join("codex.turn")).expect("one turn for each start");
        text
    };

    start(&rig, session);
    stop(&rig, session);
    start(&rig, session);
    let closed = pasted();
    let dir = rig.dir(session);
    let uuid = recorded(&rig, session, "session_id=");
    let (bob, lead) = (["bob", "worker.0"], ["lead", "main"]);
    ae::store::open(&dir)
        .append_event(&between([session, &uuid], "ask", 1, bob, lead))
        .expect("the journal");
    stop(&rig, session);
    start(&rig, session);
    let open = pasted();

    relaunch(&rig, session);
    let relaunched = pasted();

    let head = format!(
        "⟦ae:ctx⟧\nae: this is your workspace context, delivered at start. Run {}/_register-sid main once so this session can resume",
        dir.display()
    );
    let wait = format!(
        "{head}, then end this turn. Do not call any other tools and do not start any work until a task arrives from the human or a peer."
    );
    let work = format!("{head}. {}", block(&dir, &format!("{} from bob", id(1))));
    assert_eq!([closed, open, relaunched], [wait, work.clone(), work]);
}

fn relaunch(rig: &Rig, session: &str) {
    // The tool ends, and its pane shows the shell.
    let panes = rig.panes(session);
    let lead_pane = panes.iter().find(|(_, slot, _)| slot == "main");
    let (pane, ..) = lead_pane.expect("the pane of lead");
    let end = ["respawn-pane", "-k", "-t", pane, "exec /bin/sh"];
    assert!(rig.tmux(&end).0, "SETUP: the tool ends");
    let until = Instant::now() + PANE_WAIT;
    pane_command(|args| rig.tmux(args), pane, until, is_shell);
    let (code, out, err) = public(rig, &[&format!("@{session}"), "relaunch", "lead"]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
}
