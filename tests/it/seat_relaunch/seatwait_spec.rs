//! What a relaunch says on the terminal while it waits for its seat (slice jroot, rows 1 and 3 of
//! its waits). The oracle is the contract. A reseat and a refresh take the same steps, and neither
//! says anything about a wait.

use std::time::Instant;

use super::Rig;
use crate::cli::{Runner, ae};
use crate::codexfake::taken;
use crate::support::{PANE_WAIT, evidence, pane_command};
use crate::typed::{Gate, HELD, PATIENCE, Shown, TAKEN, Typed, codex_waits, held_codex};

const TOOL: &str = "ae: waiting for w1 (worker.1): its tool has not started yet";
const BOX: &str =
    "ae: waiting for w1 (worker.1), up to 30s: it has not accepted the start text yet";

/// From now on a new shell in the session of `rig` does not read as long as the gate is shut. tmux
/// calls it `zsh` until then, and the pane has no other process.
pub(super) fn slow_shells(rig: &Rig) -> Gate {
    let gate = Gate::new(rig.scratch.join("shell.shut"));
    let [zsh, script, env] = ["zsh", "shell.pl", "shell.env"].map(|name| rig.scratch.join(name));
    let shut = gate.when_shut();
    let waits = format!("select(undef, undef, undef, 0.02) while {shut};\nexec '/bin/sh';\n");
    let first = format!(
        "[ {shut} ] && exec '{}' '{}'\n",
        zsh.display(),
        script.display()
    );
    let made = std::fs::copy("/usr/bin/perl", &zsh)
        .and_then(|_| std::fs::write(&script, waits))
        .and_then(|()| std::fs::write(&env, first));
    assert!(made.is_ok(), "SETUP: a slow shell: {made:?}");
    crate::warm::perl(&zsh);
    let env = env.display().to_string();
    let set = ["set-environment", "-t", &rig.session, "ENV", &env];
    assert!(rig.tmux(&set).0, "SETUP: the first file of a shell");
    gate
}

/// Wait until the slow shell in `pane` holds the line that starts a tool.
#[track_caller]
pub(super) fn shell_waits(rig: &Rig, pane: &str) {
    evidence("a line that the shell has not read", || {
        let (_, screen) = rig.tmux(&["capture-pane", "-p", "-J", "-t", pane]);
        if screen.contains(" _run ") {
            Ok(())
        } else {
            Err(screen)
        }
    });
}

/// A dead seat. Its next tool is a Codex with a gate, and so is the shell that starts it.
struct Held {
    rig: Rig,
    pane: String,
    shell: Gate,
    codex: Gate,
}

impl Held {
    fn new(tag: &str, (slot, name): (&str, &str), tool: &str) -> Self {
        let rig = Rig::new(tag);
        rig.seat_rows(slot, name, tool, tool);
        let pane = rig.new_pane(slot, name);
        rig.start(&pane, slot, tool);
        rig.kill_tools(&pane);
        let codex = held_codex(&rig.scratch.join("codex.pl"), &rig.scratch);
        let shell = slow_shells(&rig);
        Self {
            rig,
            pane,
            shell,
            codex,
        }
    }

    /// Shut both gates and give the pane a new shell.
    fn shut(&self) {
        self.codex.shut();
        self.shell.shut();
        let again = ["respawn-pane", "-k", "-t", &self.pane];
        assert!(self.rig.tmux(&again).0, "SETUP: a new shell");
        pane_command(
            |args| self.rig.tmux(args),
            &self.pane,
            Instant::now() + PANE_WAIT,
            |command| command == "zsh",
        );
    }

    /// The start of a command that the lead gives.
    fn command(&self) -> Runner {
        let mut command = ae();
        command
            .env("TMUX", format!("{},0,0", self.rig.sock.display()))
            .env("TMUX_PANE", &self.rig.main_pane)
            .env("AE_HOME", &self.rig.scratch)
            .env_remove("AE_SENDER_OVERRIDE");
        command
    }

    fn typed(&self, command: Runner, shown: Shown) -> Typed<impl Fn(&[&str]) -> (bool, String)> {
        let rig = &self.rig;
        let tmux = move |args: &[&str]| rig.tmux(args);
        Typed::new(tmux, &rig.scratch, command, shown)
    }

    fn relaunch(&self, shown: Shown) -> Typed<impl Fn(&[&str]) -> (bool, String)> {
        let mut command = self.command();
        command.arg(ae::cli::RELAUNCH).arg(&self.rig.dir).arg("w1");
        self.typed(command, shown)
    }

    /// Open both gates, each after a wait that is long enough for a line.
    #[track_caller]
    fn waits_twice<T: Fn(&[&str]) -> (bool, String)>(&self, typed: &Typed<T>, line: Option<&str>) {
        shell_waits(&self.rig, &self.pane);
        match line {
            Some(line) => {
                let after = typed.sees(line);
                assert!(
                    after.is_some_and(|after| after >= PATIENCE),
                    "{after:?}: {}",
                    typed.said()
                );
            }
            None => std::thread::sleep(HELD),
        }
        self.shell.open();
        codex_waits(&self.rig.scratch);
        std::thread::sleep(HELD);
        self.codex.open();
        assert_eq!(typed.ends(), "0", "{}", typed.said());
    }
}

/// RED on `e2dd2ff72`: the relaunch says nothing until it ends.
///
/// Kills: a line after the wait or before 3 s of it, a second line, and a line that the first start
/// of a session prints while a relaunch stays silent.
#[test]
fn a_relaunch_says_once_that_the_box_is_not_ready_for_the_start_text() {
    let held = Held::new("swbox", ("worker.1", "w1"), "codex");
    held.codex.shut();
    let typed = held.relaunch(Shown::Errors);
    let after = typed.sees(BOX);
    assert!(
        after.is_some_and(|after| after >= PATIENCE),
        "{after:?}: {}",
        typed.said()
    );
    held.codex.open();
    assert_eq!(typed.ends(), "0", "{}", typed.said());
    assert_eq!(typed.waits(), [BOX], "{}", typed.said());
    assert_eq!(taken(&held.rig.scratch), TAKEN, "{}", typed.said());
    let done = typed.file();
    assert!(
        done.starts_with("relaunched w1 (pane %") && done.contains(", turn submitted\n"),
        "{done}"
    );
}

/// The tool starts late, and then its box is not ready either.
///
/// RED on `e2dd2ff72`: the relaunch says nothing until it ends.
///
/// Kills: a relaunch that is silent before its tool runs, and a second line for the same seat.
#[test]
fn a_relaunch_says_that_its_tool_has_not_started_and_nothing_after_that() {
    let held = Held::new("swtool", ("worker.1", "w1"), "codex");
    held.shut();
    let typed = held.relaunch(Shown::Errors);
    held.waits_twice(&typed, Some(TOOL));
    assert_eq!(typed.waits(), [TOOL], "{}", typed.said());
    assert_eq!(taken(&held.rig.scratch), TAKEN, "{}", typed.said());
}

/// Control, green before and after: an agent, the app and a bridge read ae through a pipe.
#[test]
fn a_relaunch_on_a_pipe_says_nothing_of_its_waits() {
    let held = Held::new("swpipe", ("worker.1", "w1"), "codex");
    held.shut();
    let typed = held.relaunch(Shown::Output);
    held.waits_twice(&typed, None);
    assert!(typed.waits().is_empty(), "{}", typed.said());
    assert_eq!(taken(&held.rig.scratch), TAKEN, "{}", typed.said());
}

/// Control, green before and after: the contract gives a reseat no line.
///
/// Kills: a line in the steps that a reseat shares with a relaunch.
#[test]
fn a_reseat_says_nothing_of_the_same_waits() {
    let held = Held::new("swmove", ("spawned.0", "scout"), "grok");
    held.shut();
    let mut command = held.command();
    command.args([
        "reseat",
        &held.rig.session,
        "scout",
        "--using",
        "fake-codex",
    ]);
    let typed = held.typed(command, Shown::Errors);
    held.waits_twice(&typed, None);
    assert!(typed.waits().is_empty(), "{}", typed.said());
    assert_eq!(taken(&held.rig.scratch), TAKEN, "{}", typed.said());
}
