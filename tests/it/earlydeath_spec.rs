//! A worker whose tool ends soon after a start is told dead at the next look (slice earlydeath).
//!
//! ORACLE: the contract. Real spawns on a private tmux server write the rows and the time of the
//! newest start, and a real watchdog looks, one step at a time. Its interval is 60 s, so today a bare
//! shell counts as a starting agent for 120 s. Which rows prove an end is pinned in
//! `src/l4_orchestration/watchdog_daemon/earlydeath_spec.rs`.

#![allow(
    clippy::disallowed_methods,
    reason = "the fixture reads and writes its own scratch"
)]

use super::{Rig, tmux_present};
use crate::cli::{OwnedChild, OwnedScratch, ae};
use crate::deadtool::{self, DEAD};
use crate::support::evidence;
use crate::watchdog_step::Stepper;
use ae::events::Event;
use ae::procs::Proc;
use ae::time::Timestamp;
use std::process::Stdio;

const SESSION_ID: &str = "11111111-1111-4111-8111-111111111111";
/// The channel that steps the watchdog.
const STEPS: &str = "early";
/// The helper `send` writes down what the watchdog tells, and to whom.
const SEND: &str = "echo \"$_AE_EVENT_ACTION $*\" >> \"$(dirname \"$0\")/told\"\n";

/// A session with the two rows that a real start writes and [`Rig`] leaves out.
fn session(tag: &str) -> Rig {
    let rig = Rig::new(tag);
    let began = Timestamp::now().epoch();
    let meta = format!("{}session_id={SESSION_ID}\nstarted={began}\n", rig.meta());
    let written = std::fs::write(rig.dir.join("meta"), meta);
    assert!(written.is_ok(), "SETUP: the meta: {written:?}");
    let target = format!("={}:", rig.session);
    let own = ["set-option", "-t", &target, "@ae_session_uuid", SESSION_ID];
    assert!(rig.tmux(&own).0, "SETUP: the id of the session");
    let shell = ["set-option", "-g", "default-command", deadtool::SHELL];
    assert!(rig.tmux(&shell).0, "SETUP: the shell of a new pane");
    deadtool::script(&rig.dir.join("send"), SEND);
    rig
}

fn spawns(rig: &Rig, name: &str) {
    let task = [name, "--using", "fake", "--", "count the files"];
    let (code, out, err) = rig.run(ae::cli::SPAWN, &task);
    assert_eq!(code, Some(0), "SETUP: the spawn of {name}: {out}\n{err}");
}

/// The watchdog of the session after its first look.
fn watched(rig: &Rig) -> (Stepper, OwnedChild) {
    let log = std::fs::File::create(rig.scratch.join("watch.err"));
    let log = log.unwrap_or_else(|why| panic!("SETUP: the log of the watchdog: {why}"));
    let watchdog = ae()
        .arg(ae::cli::WATCHDOG_RUN)
        .arg(&rig.dir)
        .args(["--interval", "60", "--step-channel", STEPS])
        .args(["--idle-nudge-secs", "0", "--tg-supervise-secs", "0"])
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap_or_else(|why| panic!("SETUP: the watchdog: {why}"));
    let mut steps = Stepper::new(&rig.sock, STEPS);
    steps.ready();
    (steps, watchdog)
}

fn rows(rig: &Rig) -> Vec<Event> {
    let journal = rig.events();
    let rows = journal.lines().map(Event::parse_line);
    rows.filter_map(Result::ok).collect()
}

/// The tool of `name` ends. Its start row is then older than the second in which the next look begins.
fn ends(rig: &Rig, name: &str) {
    let is_start = |row: &Event| {
        row.action.starts_with("conversation-") && row.target.as_deref() == Some(name)
    };
    let start = rows(rig).into_iter().rfind(is_start);
    let start = start.unwrap_or_else(|| panic!("SETUP: no start row of {name}"));
    let reference = start.reference.unwrap_or_default();
    let key = reference.split(' ').next().unwrap_or_default();
    let process = key.rsplit(':').next().unwrap_or_default();
    let mut panes = rig.panes().into_iter();
    let pane = panes.find(|(_, _, agent)| agent == name).map(|seat| seat.0);
    let pane = pane.unwrap_or_else(|| panic!("SETUP: no pane of {name}"));
    // Nothing but the tool below the shell of this pane may end here, whatever the row says.
    let (_, shell) = rig.tmux(&["display-message", "-p", "-t", &pane, "#{pane_pid}"]);
    let table = ae::procs::snapshot().unwrap_or_default();
    let is_tool = |it: &&Proc| it.pid.to_string() == process && it.ppid.to_string() == shell.trim();
    let tool = table.iter().find(is_tool).map(|it| it.pid);
    let tool = tool.unwrap_or_else(|| panic!("SETUP: {process} is not the tool of {name}"));
    let (ok, why) = rig.tmux(&["run-shell", &format!("kill -KILL {tool}")]);
    assert!(ok, "SETUP: the end of {name}: {why}");
    evidence(&format!("the shell of {name}"), || {
        let command = [
            "display-message",
            "-p",
            "-t",
            &pane,
            "#{pane_current_command}",
        ];
        let (ok, shown) = rig.tmux(&command);
        let shell = ok && ae::procs::command_is_shell(shown.trim());
        if shell && Timestamp::now() > start.ts {
            Ok(())
        } else {
            Err(shown)
        }
    });
}

/// The workers told dead, in the order of their alerts. The lead of [`Rig`] is a bare shell too.
fn dead(rig: &Rig) -> String {
    let told: Vec<String> = rows(rig)
        .into_iter()
        .filter(|row| row.action == "alert" && row.summary.as_deref() == Some(DEAD))
        .filter_map(|row| row.target)
        .filter(|name| name != "lead")
        .collect();
    told.join(" ")
}

fn list(rig: &Rig) -> String {
    let listed = ae()
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("AE_TMUX_SERVER", &rig.sock)
        .arg("list")
        .output()
        .unwrap_or_else(|why| panic!("SETUP: ae list: {why}"));
    String::from_utf8_lossy(&listed.stdout).into_owned()
}

/// P1 and P2: first an old worker right after the spawn of another one, then the new worker itself.
///
/// RED on a620a86d2: neither of them is told.
///
/// Kills: a proof that the rows of a real spawn do not give, the living worker told with the dead one,
/// a death that the list does not show at once, and a spawner who hears nothing or hears it twice.
#[test]
fn earlydeath_a_worker_that_ends_after_a_spawn_is_told_at_the_next_look() {
    if !tmux_present(&OwnedScratch::root("sp", "probe-early")) {
        return;
    }
    let rig = session("early");
    spawns(&rig, "alice");
    let (mut steps, _watchdog) = watched(&rig);
    spawns(&rig, "bob");
    steps.step();
    let nobody = dead(&rig);
    ends(&rig, "alice");
    steps.step();
    let (one, listed) = (dead(&rig), list(&rig));
    ends(&rig, "bob");
    steps.step();
    let both = dead(&rig);
    steps.step();
    assert_eq!(
        [nobody, one, both, dead(&rig)],
        ["", "alice", "alice bob", "alice bob"],
        "{}",
        rig.events()
    );
    assert!(listed.contains(" attn:dead "), "{listed}");
    let told = std::fs::read_to_string(rig.dir.join("told")).unwrap_or_default();
    let notices = ["alice", "bob"]
        .map(|name| format!("dead-notice lead worker {name} is DEAD — process dropped to shell\n"));
    assert_eq!(told, notices.concat());
}
