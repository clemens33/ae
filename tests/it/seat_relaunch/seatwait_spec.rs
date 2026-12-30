//! What a relaunch and a reseat say on the terminal while they wait for their seat (slice jroot,
//! rows 1 and 3 of its waits, and slice waitsay). The oracle is the contract. A refresh takes the
//! same steps and says nothing about a wait.

use std::time::Instant;

use super::Rig;
use crate::cli::{Runner, ae};
use crate::codexfake::taken;
use crate::support::{PANE_WAIT, edit_once, evidence, pane_command};
use crate::typed::{Gate, HELD, PATIENCE, Shown, TAKEN, Typed, codex_waits, held_codex};

const TOOL: &str = "ae: waiting for w1 (worker.1): its tool has not started yet";
const BOX: &str =
    "ae: waiting for w1 (worker.1), up to 30s: it has not accepted the start text yet";

/// The lines of a reseat of `scout`. Only a Codex has one limit for its whole start text.
const SHELL: &str = "ae: waiting for scout (spawned.0): checking that its shell is idle";
const NEW_TOOL: &str = "ae: waiting for scout (spawned.0): its tool has not started yet";
const ACCOUNT: &str = "ae: waiting for scout (spawned.0): checking for an account question";
const CODEX_TEXT: &str =
    "ae: waiting for scout (spawned.0), up to 30s: it has not accepted the start text yet";
const TEXT: &str = "ae: waiting for scout (spawned.0): it has not accepted the start text yet";

/// From now on a new shell in the session of `rig` does not read as long as the gate is shut. tmux
/// calls it `zsh` until then, and the pane has no other process.
pub(super) fn slow_shells(rig: &Rig) -> Gate {
    held_shells(rig, "zsh")
}

/// The same, but tmux calls it `startup` until then. So the pane has no idle shell.
pub(super) fn late_shells(rig: &Rig) -> Gate {
    held_shells(rig, "startup")
}

fn held_shells(rig: &Rig, called: &str) -> Gate {
    let gate = Gate::new(rig.scratch.join("shell.shut"));
    let [waiter, script, env] =
        [called, "shell.pl", "shell.env"].map(|name| rig.scratch.join(name));
    let shut = gate.when_shut();
    let waits = format!("select(undef, undef, undef, 0.02) while {shut};\nexec '/bin/sh';\n");
    let first = format!(
        "[ {shut} ] && exec '{}' '{}'\n",
        waiter.display(),
        script.display()
    );
    let made = std::fs::copy("/usr/bin/perl", &waiter)
        .and_then(|_| std::fs::write(&script, waits))
        .and_then(|()| std::fs::write(&env, first));
    assert!(made.is_ok(), "SETUP: a slow shell: {made:?}");
    crate::warm::perl(&waiter);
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

/// Hold back the first screen of the stand-in for `tool` as long as the gate is shut.
fn late_screen(rig: &Rig, tool: &str) -> Gate {
    let gate = Gate::new(rig.scratch.join("screen.shut"));
    let path = rig.scratch.join(format!("{tool}.pl"));
    let script = std::fs::read_to_string(&path).unwrap_or_default();
    let first = "my $shown = busy_now();";
    let shut = gate.when_shut();
    let held = format!("select(undef, undef, undef, 0.02) while {shut};\n{first}");
    let made = std::fs::write(&path, edit_once(&script, first, &held));
    assert!(made.is_ok(), "SETUP: {}: {made:?}", path.display());
    gate
}

/// The start of a command that the lead gives.
fn command(rig: &Rig) -> Runner {
    let mut command = ae();
    command
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env_remove("AE_SENDER_OVERRIDE");
    command
}

fn typed(rig: &Rig, command: Runner, shown: Shown) -> Typed<impl Fn(&[&str]) -> (bool, String)> {
    let tmux = move |args: &[&str]| rig.tmux(args);
    Typed::new(tmux, &rig.scratch, command, shown)
}

/// The lead moves `scout` to the stand-in for `tool`.
fn reseat(rig: &Rig, tool: &str, shown: Shown) -> Typed<impl Fn(&[&str]) -> (bool, String)> {
    let mut command = command(rig);
    let profile = format!("fake-{tool}");
    command.args(["reseat", &rig.session, "scout", "--using", &profile]);
    typed(rig, command, shown)
}

/// `line` stands there, and the command is at least 3 s old.
#[track_caller]
fn comes<T: Fn(&[&str]) -> (bool, String)>(typed: &Typed<T>, line: &str) {
    let after = typed.sees(line);
    assert!(
        after.is_some_and(|after| after >= PATIENCE),
        "{after:?}: {}",
        typed.said()
    );
}

/// The command ends well. `line` is all that it said about a wait, and stdout does not have it.
#[track_caller]
fn ends_with_only<T: Fn(&[&str]) -> (bool, String)>(typed: &Typed<T>, line: &str) {
    assert_eq!(typed.ends(), "0", "{}", typed.said());
    assert_eq!(typed.waits(), [line], "{}", typed.said());
    assert!(!typed.file().contains("waiting for"), "{}", typed.file());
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

    fn relaunch(&self, shown: Shown) -> Typed<impl Fn(&[&str]) -> (bool, String)> {
        let mut command = command(&self.rig);
        command.arg(ae::cli::RELAUNCH).arg(&self.rig.dir).arg("w1");
        typed(&self.rig, command, shown)
    }

    /// Open both gates, each after a wait that is long enough for a line.
    #[track_caller]
    fn waits_twice<T: Fn(&[&str]) -> (bool, String)>(&self, typed: &Typed<T>, line: Option<&str>) {
        shell_waits(&self.rig, &self.pane);
        match line {
            Some(line) => comes(typed, line),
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
    comes(&typed, BOX);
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

/// The stop leaves a new shell in the pane, and that shell is busy with its start files. Then the
/// box of the new tool is not ready either.
///
/// RED on `2efeffc91`: the reseat says nothing until it ends.
///
/// Kills: a reseat that is silent after the stop, and a second line for the same seat.
#[test]
fn a_reseat_says_that_it_checks_for_an_idle_shell_and_nothing_after_that() {
    let rig = Rig::new("swshell");
    rig.seat("spawned.0", "scout", "claude");
    let codex = held_codex(&rig.scratch.join("codex.pl"), &rig.scratch);
    let shell = late_shells(&rig);
    codex.shut();
    shell.shut();
    let typed = reseat(&rig, "codex", Shown::Errors);
    comes(&typed, SHELL);
    shell.open();
    codex_waits(&rig.scratch);
    std::thread::sleep(HELD);
    codex.open();
    ends_with_only(&typed, SHELL);
    assert_eq!(taken(&rig.scratch), TAKEN, "{}", typed.said());
}

/// The tool starts late, and then its box is not ready either.
///
/// RED on `2efeffc91`: the reseat says nothing until it ends.
///
/// Kills: a reseat that is silent before its tool runs, and a second line for the same seat.
#[test]
fn a_reseat_says_that_its_tool_has_not_started_and_nothing_after_that() {
    let held = Held::new("swmove", ("spawned.0", "scout"), "grok");
    held.shut();
    let typed = reseat(&held.rig, "codex", Shown::Errors);
    held.waits_twice(&typed, Some(NEW_TOOL));
    ends_with_only(&typed, NEW_TOOL);
    assert_eq!(taken(&held.rig.scratch), TAKEN, "{}", typed.said());
}

/// Only a Claude can ask to whom a conversation belongs. The conversation moves with this seat, so
/// no text follows.
///
/// RED on `2efeffc91`: the reseat says nothing until it ends.
///
/// Kills: a reseat that is silent while it looks at the first screen of a Claude.
#[test]
fn a_reseat_says_that_it_checks_for_an_account_question() {
    let rig = Rig::new("swaccount");
    crate::reseat_carry::dead_seat(&rig);
    let screen = late_screen(&rig, "claude");
    screen.shut();
    let typed = reseat(&rig, "claude-b", Shown::Errors);
    comes(&typed, ACCOUNT);
    screen.open();
    ends_with_only(&typed, ACCOUNT);
    assert!(typed.file().contains("reseated scout"), "{}", typed.file());
}

/// The first text for a new Codex is the seed.
///
/// RED on `2efeffc91`: the reseat says nothing until it ends.
///
/// Kills: a line for the launch text alone, and a limit that is not the one of a Codex.
#[test]
fn a_reseat_says_once_that_a_codex_has_not_accepted_its_text() {
    let held = Held::new("swseed", ("spawned.0", "scout"), "grok");
    held.codex.shut();
    let typed = reseat(&held.rig, "codex", Shown::Errors);
    comes(&typed, CODEX_TEXT);
    held.codex.open();
    ends_with_only(&typed, CODEX_TEXT);
    assert_eq!(taken(&held.rig.scratch), TAKEN, "{}", typed.said());
}

/// A dead Codex with a conversation, in an account that two profiles share. They differ in the model,
/// so a move to `fake-codex-next` keeps the conversation.
fn codex_with_a_conversation(tag: &str) -> Rig {
    const ID: &str = "22222222-2222-4222-8222-222222222222";
    let rig = Rig::new(tag);
    let home = rig.scratch.join("home-codex");
    let config = rig.scratch.join("config");
    let program = format!(
        "{} {}",
        rig.scratch.join("tools/codex").display(),
        rig.scratch.join("codex.pl").display()
    );
    let [one, next] =
        ["one", "two"].map(|model| format!("CODEX_HOME={} {program} -m {model}", home.display()));
    let profiles = edit_once(
        &std::fs::read_to_string(&config).unwrap_or_default(),
        &format!("fake-codex = \"{program}\"\n"),
        &format!("fake-codex = \"{one}\"\nfake-codex-next = \"{next}\"\n"),
    );
    let day = home.join("sessions/2026/12/30");
    let file = day.join(format!("rollout-2026-12-30T00-00-00-{ID}.jsonl"));
    let made = std::fs::create_dir_all(&day)
        .and_then(|()| std::fs::write(file, "{}\n"))
        .and_then(|()| std::fs::write(&config, profiles));
    assert!(made.is_ok(), "SETUP: an account of a Codex: {made:?}");
    let pane = rig.seat("spawned.0", "scout", "codex");
    rig.kill_tools(&pane);
    let meta = format!("{}harness_session.spawned.0={ID}\n", rig.meta());
    let made = std::fs::write(rig.dir.join("meta"), meta);
    assert!(
        made.is_ok(),
        "SETUP: the conversation of the seat: {made:?}"
    );
    rig
}

/// A Codex that keeps its conversation gets no seed. Its launch text goes in by a step of its own.
///
/// RED on `2efeffc91`: the reseat says nothing until it ends.
///
/// Kills: a line for the seed alone.
#[test]
fn a_reseat_says_the_same_of_a_codex_that_keeps_its_conversation() {
    let rig = codex_with_a_conversation("swkeepid");
    let codex = held_codex(&rig.scratch.join("codex.pl"), &rig.scratch);
    codex.shut();
    let typed = reseat(&rig, "codex-next", Shown::Errors);
    comes(&typed, CODEX_TEXT);
    codex.open();
    ends_with_only(&typed, CODEX_TEXT);
    assert_eq!(taken(&rig.scratch), TAKEN, "{}", typed.said());
    let done = typed.file();
    assert!(done.contains(", launch turn submitted, kept"), "{done}");
}

/// Every other tool has 45 s for its box, and the text comes after that.
///
/// RED on `2efeffc91`: the reseat says nothing until it ends.
///
/// Kills: the limit of a Codex for a tool that has more time, and a line for a Codex alone.
#[test]
fn a_reseat_names_no_limit_for_the_text_of_another_tool() {
    let rig = Rig::new("swnolimit");
    let pane = rig.seat("spawned.0", "scout", "grok");
    rig.kill_tools(&pane);
    let screen = late_screen(&rig, "opencode");
    screen.shut();
    let typed = reseat(&rig, "opencode", Shown::Errors);
    comes(&typed, TEXT);
    screen.open();
    ends_with_only(&typed, TEXT);
    let received = rig.received();
    assert!(received.contains("successor instructions"), "{received}");
}

/// Control, green before and after: an agent, the app and a bridge read ae through a pipe.
#[test]
fn a_reseat_on_a_pipe_says_nothing_of_its_waits() {
    let held = Held::new("swmpipe", ("spawned.0", "scout"), "grok");
    held.shut();
    let typed = reseat(&held.rig, "codex", Shown::Output);
    held.waits_twice(&typed, None);
    assert!(typed.waits().is_empty(), "{}", typed.said());
    assert_eq!(taken(&held.rig.scratch), TAKEN, "{}", typed.said());
}

/// Control, green before and after. Another delivery holds the pane, so the reseat waits 5 s and
/// then says why it stopped nothing.
///
/// Kills: a clock that starts before the tool was stopped.
#[test]
fn a_reseat_says_nothing_while_another_delivery_holds_the_pane() {
    let rig = Rig::new("swlock");
    let pane = rig.seat("spawned.0", "scout", "claude");
    let locks = rig.scratch.join("sessions/.locks");
    let lock = locks.join(format!("send-lock-{}", pane.replace('%', "_")));
    let held = std::fs::create_dir_all(&locks)
        .and_then(|()| ae::store::lock(&lock, std::time::Duration::ZERO));
    assert!(held.is_ok(), "SETUP: the lock of the pane: {held:?}");
    let typed = reseat(&rig, "opencode", Shown::Errors);
    assert_eq!(typed.ends(), "1", "{}", typed.said());
    assert!(typed.age() >= PATIENCE, "{:?}", typed.age());
    assert!(
        typed.said().contains("a delivery holds pane"),
        "{}",
        typed.said()
    );
    assert!(typed.waits().is_empty(), "{}", typed.said());
}
