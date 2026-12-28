//! shellbrief acceptance: a task from a plain terminal is accepted.
//!
//! A spawn from a terminal outside every ae pane marks its brief
//! `⟦ae:brief from unverified⟧`, and a careful agent refused such a task. The
//! mark stays, because no process may claim to be the human. The task body then
//! opens with ONE line of ae's own that says what ae does know.
//!
//! No test copies that sentence: its wording has one owner in the product. Each
//! test reads the line a real spawn delivered and holds it against the facts the
//! ruling names.
//!
//! Real helpers against private tmux servers. Mounted from `tests/it/spawn.rs`,
//! so it may use that module's [`Rig`] and its fake agents.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::super::cli::{OwnedScratch, ae};
use super::super::support::edit_once;
use super::{Rig, spawntask_spec, tmux_present};

const SEAT: &str = "helper";

/// Two lines, so a line of ae is told apart from the task's own first line.
const TASK: &str = "count the shells\nthen name each one";

/// The mark of a brief whose spawner ae could not bind to a seat.
const MARK: &str = "⟦ae:brief from unverified⟧";

/// How long a started tool may take to log its argv. A passing run does not
/// spend it.
const LAUNCH_WAIT: Duration = Duration::from_mins(1);

/// Run one helper the way a terminal outside every ae pane does: no tmux, no
/// pane and no name of its own. The exit code, then all it said.
fn from_a_shell(dir: &Path, sub: &str, tail: &[&str]) -> (Option<i32>, String) {
    let out = ae()
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("AE_SENDER_OVERRIDE")
        .arg(sub)
        .arg(dir)
        .args(tail)
        .output()
        .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
    let said = [out.stdout, out.stderr].concat();
    (
        out.status.code(),
        String::from_utf8_lossy(&said).into_owned(),
    )
}

/// Hand `task` to a new seat from a plain terminal; the spawn must succeed.
fn spawned_from_a_shell(rig: &Rig, name: &str, profile: &str, task: &str) {
    let (code, said) = from_a_shell(
        &rig.dir,
        ae::cli::SPAWN,
        &[name, "--using", profile, "--", task],
    );
    assert_eq!(code, Some(0), "the spawn of {name}: {said}");
}

/// The turn that opens with `head` and carries `task`, out of the argv a fake
/// tool logged when it started.
fn launched_turn(rig: &Rig, head: &str, task: &str) -> String {
    let deadline = Instant::now() + LAUNCH_WAIT;
    loop {
        let argv = rig.launch_argv();
        let found = argv
            .split_once(head)
            .and_then(|(_, rest)| rest.split_once(task))
            .map(|(between, _)| format!("{head}{between}{task}"));
        if let Some(turn) = found {
            return turn;
        }
        assert!(
            Instant::now() < deadline,
            "no tool started with {head:?} and the task: {argv}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// What stands between `head` and `task` when that is exactly one line.
fn line_of_ae<'a>(turn: &'a str, head: &str, task: &str) -> Option<&'a str> {
    turn.strip_prefix(head)
        .and_then(|rest| rest.strip_suffix(task))
        .unwrap_or_else(|| panic!("a first turn is {head:?} up to the task: {turn:?}"))
        .strip_suffix('\n')
        .filter(|line| !line.trim().is_empty() && !line.contains('\n'))
}

/// Hold ae's line against the facts the ruling names, in the ruling's words.
#[track_caller]
fn assert_says_what_ae_knows(line: Option<&str>) {
    let Some(line) = line else {
        panic!("not exactly one line of ae stands between the mark and the task");
    };
    let said = line.to_lowercase();
    for (fact, words) in [
        ("who started the worker", "shell outside ae"),
        ("where the task stands", "task below"),
        ("what the task is to the worker", "assignment"),
        ("how far the worker may go", "permissions"),
        ("what the sender does not prove", "no approval"),
        ("whose approval that would be", "human"),
    ] {
        assert!(
            said.contains(words),
            "ae's line says {fact} with {words:?}: {line:?}"
        );
    }
}

/// The three ways a first brief reaches its worker: pasted, folded into the
/// launch turn, and on codex's turn, whose registration stays in front of the
/// task body. The line has one owner, so it is the same on each, and it is the
/// brief's alone: the journal keeps the task as it was typed.
#[test]
fn a_task_from_a_shell_opens_with_one_same_line_of_ae_on_every_route() {
    if !tmux_present(&OwnedScratch::root("sp", "shroutes")) {
        return;
    }
    let rig = Rig::new("shroutes");
    rig.enable_muse_profile();
    rig.enable_codex_profile();
    let mark = format!("{MARK}\n");
    let registration = format!(
        "{MARK}\nRun {}/_register-sid spawned.2 once so this session can resume, then do this task:\n",
        rig.dir.display()
    );

    spawned_from_a_shell(&rig, SEAT, "fake", TASK);
    let pasted = rig.submitted();
    spawned_from_a_shell(&rig, "folding", "musefake", TASK);
    let folded = launched_turn(&rig, &mark, TASK);
    spawned_from_a_shell(&rig, "registering", "codexfake", TASK);
    let registered = launched_turn(&rig, &registration, TASK);

    let found = [
        line_of_ae(pasted.trim_end(), &mark, TASK),
        line_of_ae(&folded, &mark, TASK),
        line_of_ae(&registered, &registration, TASK),
    ];
    let first = found[0].unwrap_or_default();
    assert_eq!(
        found,
        [Some(first); 3],
        "pasted, folded and on codex's turn, one same line of ae opens the task"
    );
    assert_says_what_ae_knows(found[0]);
    let journal = rig.events();
    assert!(
        !journal.to_lowercase().contains("shell outside ae"),
        "ae's line is no part of the recorded task: {journal}"
    );
}

/// A brief the target lock kept from its pane goes out later through the
/// watchdog's leg, byte for byte what a first delivery hands over: the line
/// once, neither lost nor doubled.
#[test]
fn a_retried_task_from_a_shell_has_the_bytes_of_a_first_delivery() {
    if !tmux_present(&OwnedScratch::root("sp", "shretry")) {
        return;
    }
    let rig = Rig::new("shretry");
    let locks = rig.dir.parent().expect("a state root").join(".locks");
    let blockers: Vec<PathBuf> = (0..16)
        .map(|pane| locks.join(format!("send-lock-_{pane}")))
        .collect();
    for blocker in &blockers {
        std::fs::create_dir_all(blocker).expect("a directory in the lock's place");
    }
    let (code, said) = from_a_shell(
        &rig.dir,
        ae::cli::SPAWN,
        &["kept", "--using", "fake", "--", TASK],
    );
    let record = ae::brief_retry::path(&rig.dir, "spawned.0");
    assert_eq!(code, Some(1), "no delivery without the lock: {said}");
    assert!(record.exists(), "the brief waits on record: {said}");
    for blocker in &blockers {
        std::fs::remove_dir(blocker).expect("the lock is free again");
    }

    let (code, stdout, stderr) = rig.run_with_env(
        ae::cli::SEND,
        &["kept", "retry"],
        &[("_AE_EVENT_ACTION", ae::brief_retry::RETRY_ACTION)],
    );
    assert_eq!(code, Some(0), "the retry delivers: {stdout}{stderr}");
    assert!(!record.exists(), "a delivered record is gone");
    let retried = rig.submitted();
    spawned_from_a_shell(&rig, "fresh", "fake", TASK);
    let both = rig.submitted_after(retried.len());
    assert_eq!(
        both.strip_prefix(retried.as_str()),
        Some(retried.as_str()),
        "a retry hands over the bytes of a first delivery"
    );
    assert_says_what_ae_knows(line_of_ae(retried.trim_end(), &format!("{MARK}\n"), TASK));
}

/// A task past the paste limit reaches the pane as a pointer. The pointer stays
/// one line; the file it names carries ae's line in front of the task.
#[test]
fn a_long_task_from_a_shell_carries_the_line_in_its_file() {
    if !tmux_present(&OwnedScratch::root("sp", "shlong")) {
        return;
    }
    let rig = Rig::new("shlong");
    let task = format!("count the shells {}to the last one", "x ".repeat(4_600));
    spawned_from_a_shell(&rig, SEAT, "fake", &task);

    let pointer = rig.submitted();
    assert!(
        pointer.starts_with(&format!("{MARK}[spawn-spawned.0] LONG BODY "))
            && pointer.trim_end().lines().count() == 1,
        "the pointer stays one line: {pointer:?}"
    );
    let bodies: Vec<String> = std::fs::read_dir(rig.dir.join("messages"))
        .expect("the stored bodies")
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("spawn-spawned.0.spawn.")
        })
        .map(|entry| std::fs::read_to_string(entry.path()).expect("a stored body"))
        .collect();
    assert_eq!(bodies.len(), 1, "one stored brief");
    assert_says_what_ae_knows(line_of_ae(&bodies[0], &format!("{MARK}\n"), &task));
}

/// The mark is no key: a seat may itself be named `unverified`. Its spawn is a
/// seat's spawn and keeps every byte, reply command included.
#[test]
fn a_seat_named_unverified_spawns_with_its_old_bytes() {
    if !tmux_present(&OwnedScratch::root("sp", "shnamed")) {
        return;
    }
    let rig = Rig::new("shnamed");
    let renamed = [
        "set-option",
        "-p",
        "-t",
        &rig.main_pane,
        "@ae_agent",
        "unverified",
    ];
    assert!(rig.tmux(&renamed).0, "the lead's pane takes the name");
    let meta = edit_once(&rig.meta(), "seat.main=lead\n", "seat.main=unverified\n");
    std::fs::write(rig.dir.join("meta"), meta).expect("the lead's seat takes the name");

    let (code, stdout, stderr) = rig.run(ae::cli::SPAWN, &[SEAT, "--using", "fake", "--", TASK]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let assignment = spawntask_spec::single_assign_id(&rig.events());
    assert_eq!(
        rig.submitted().trim_end(),
        format!(
            "{MARK}\n{TASK} — When done, reply back via: {}/reply --as \"{SEAT}\" \"{assignment}\" \"<your reply>\"",
            rig.dir.display()
        ),
        "a seat's brief carries no line for a shell"
    );
}

/// The line opens a task body. A spawn without a task has none, so its brief
/// keeps its bytes.
#[test]
fn a_taskless_spawn_from_a_shell_keeps_its_old_brief() {
    if !tmux_present(&OwnedScratch::root("sp", "shnotask")) {
        return;
    }
    let rig = Rig::new("shnotask");
    let (code, said) = from_a_shell(&rig.dir, ae::cli::SPAWN, &[SEAT, "--using", "fake"]);
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(
        rig.submitted().trim_end(),
        format!(
            "{MARK}\nYou were spawned into an ae workspace. Read {}/workspace.md for details.",
            rig.dir.display()
        )
    );
}

/// Only a spawn's brief gets the line. A message and an interrupt from the same
/// terminal follow their mark directly, as before.
#[test]
fn a_send_and_an_interrupt_from_a_shell_keep_their_bytes() {
    for (tag, sub, mark) in [
        ("shsend", ae::cli::SEND, "⟦ae:msg from unverified⟧"),
        (
            "shstop",
            ae::cli::INTERRUPT,
            "⟦ae:interrupt from unverified⟧",
        ),
    ] {
        let rig = crate::deliver::Rig::new(tag, "claude", 0);
        let (code, said) = from_a_shell(&rig.dir, sub, &["tui", "look at the shells"]);
        assert_eq!(code, Some(0), "{sub}: {said}");
        let received = rig.submitted();
        assert!(
            received.ends_with(&format!("{mark}\nlook at the shells")),
            "{sub}: {received:?}"
        );
    }
}
