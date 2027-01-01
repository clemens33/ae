//! A spawn whose tool ends at its start has failed, and says why (slice bdead, rows 1, 2, 5 and 6 of
//! its contract).
//!
//! ORACLE: the contract, and what the real clients print, not the code. Every stand-in is a real
//! program in a real pane of a private tmux server.

#![allow(
    clippy::disallowed_methods,
    reason = "the fixtures read and write their own scratch"
)]

use super::{Rig, tmux_present};
use crate::deadtool::{self, CLAUDE, CLAUDE_SAYS, CODEX, CODEX_SAYS, DEAD, OPENCODE};
use crate::support::evidence;
use ae::events::Event;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const TASK: &str = "fix the typo in the README";
/// Less than a spawn that pastes its brief spends on an input box that never comes: 12 s for
/// `OpenCode`, 16 s for Claude.
const BOX_WAIT: Duration = Duration::from_secs(10);
/// The look at a tool that runs takes 1 s at most, and ends before that when the tool has set up its
/// terminal.
const SIGN: Duration = Duration::from_millis(750);
/// The whole look, and two more seconds for a loaded host.
const LOOK: Duration = Duration::from_secs(3);
/// A spawn behind a shell that has not read its line: 2 s before this slice, the look, and a margin.
const LATE: Duration = Duration::from_secs(5);

type Ran = (Option<i32>, String, String);

/// A session whose new panes run [`deadtool::SHELL`], and the program that is its Codex.
fn codex_rig(tag: &str) -> Option<(Rig, PathBuf)> {
    if !tmux_present(&crate::cli::OwnedScratch::root("sp", "probe-dead")) {
        return None;
    }
    let rig = Rig::new(tag);
    rig.enable_codex_profile();
    panes_run(&rig, deadtool::SHELL);
    let codex = rig.scratch.join("codex");
    Some((rig, codex))
}

fn panes_run(rig: &Rig, shell: &str) {
    let set = rig.tmux(&["set-option", "-g", "default-command", shell]);
    assert!(set.0, "SETUP: the shell of a new pane");
}

fn spawn(rig: &Rig, name: &str, profile: &str) -> Ran {
    rig.run(ae::cli::SPAWN, &[name, "--using", profile, "--", TASK])
}

/// The spawn of `name` ended as one whose brief did not land, with the end of `tool` as its reason,
/// and one dead alert says the same. Answers what the tool said.
#[track_caller]
fn failed(rig: &Rig, (name, slot): (&str, &str), tool: &str, (code, out, err): &Ran) -> String {
    assert_eq!(*code, Some(1), "{name}: {out}\n{err}");
    assert!(!out.contains("Spawned"), "{name}: {out}");
    let reason = err
        .lines()
        .find_map(|line| line.strip_prefix("ae: reason: "));
    let ended = format!("{tool} ended at its start: ");
    let Some(why) = reason.and_then(|reason| reason.strip_prefix(&ended)) else {
        panic!("{name}: the reason {reason:?} does not begin with {ended:?}");
    };
    let pane = format!("ae: SPAWN INCOMPLETE — {name} exists in pane %");
    let retire = format!("ae:   {}/retire {name} --drop-owed ", rig.dir.display());
    assert!(
        err.lines().any(|line| line.starts_with(&pane))
            && err.lines().any(|line| line
                .strip_prefix(&retire)
                .is_some_and(|reason| !reason.trim().is_empty())),
        "{name}: {err}"
    );
    let kept = std::fs::read_to_string(rig.dir.join(format!("undelivered.{name}.txt")));
    assert!(
        kept.as_ref().is_ok_and(|kept| kept.contains(TASK)),
        "{name}: the brief is preserved: {kept:?}"
    );
    let journal = rig.events();
    let target = format!("\"target\":\"{name}\"");
    let rows = ["\"spawn\"", "\"spawn-failed\""].map(|action| {
        let action = format!("\"action\":{action}");
        journal
            .lines()
            .filter(|line| line.contains(&action) && line.contains(&target))
            .count()
    });
    assert_eq!(rows, [1, 1], "the records of a failed spawn: {journal}");
    let mark = deadtool::mark(&journal, &rig.session, (name, slot));
    assert_eq!(mark, format!("{DEAD}: {why}"));
    why.to_owned()
}

fn one_space(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The spawn of `name` succeeds and says nothing of an end.
#[track_caller]
fn lives(rig: &Rig, name: &str) {
    let (code, out, err) = spawn(rig, name, "codexfake");
    assert_eq!(code, Some(0), "{name}: {out}\n{err}");
    assert!(
        out.contains(&format!("Spawned {name} in pane %")) && !err.contains("ended at its start"),
        "{name}: {out}\n{err}"
    );
}

/// One of five spawns is quicker than `limit`. Load slows some of them, a wait inside ae slows each.
#[track_caller]
fn quick(kind: &str, limit: Duration, mut spent: impl FnMut(&str) -> Duration) {
    let slow: Vec<Duration> = (0..5)
        .map(|at| spent(&format!("{kind}{at}")))
        .take_while(|took| *took >= limit)
        .collect();
    assert!(slow.len() < 5, "{kind}: none below {limit:?}: {slow:?}");
}

/// How long ago the file `up` appeared, or nothing without it.
fn since(up: &Path) -> Duration {
    let now = SystemTime::now();
    let made = std::fs::metadata(up).and_then(|file| file.modified());
    made.ok()
        .and_then(|at| now.duration_since(at).ok())
        .unwrap_or_default()
}

#[track_caller]
fn ran(kind: &str, up: &Path) {
    evidence(&format!("the tool of {kind}"), || {
        if up.exists() {
            Ok(())
        } else {
            Err(format!("nothing at {}", up.display()))
        }
    });
}

/// Rows 1 and 5. The turn of a Codex spawn rides in its argv, so nothing looked at the pane again.
///
/// RED on join147: exit 0, `Spawned typo in pane %1`.
///
/// Kills: the last line of the pane as the reason, a mark in front of the `spawn` row that ends it,
/// and a check that only a spawn with a task gets.
#[test]
fn a_codex_spawn_whose_tool_ends_at_its_start_has_failed() {
    let Some((rig, codex)) = codex_rig("dsargv") else {
        return;
    };
    deadtool::ends(&codex, CODEX);
    let ran = spawn(&rig, "typo", "codexfake");
    assert_eq!(
        failed(&rig, ("typo", "spawned.0"), "codex", &ran),
        CODEX_SAYS
    );
    // What hangs on the birth of the seat is as after any brief that did not land, and the
    // assignment stays open.
    let (birth, journal) = (rig.launch_id("spawned.0"), rig.events());
    let linked: Vec<String> = journal
        .lines()
        .filter(|line| line.contains(&birth))
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|row| !row.action.starts_with("conversation-"))
        .map(|row| match ae::birth::decode(&row) {
            Some(Ok(ae::birth::Record::Fact(fact))) => fact.kind,
            _ => row.action,
        })
        .collect();
    let failed_brief = [
        "assign",
        "worker-birth",
        "start-attempted",
        "spawn",
        "brief-failed",
    ];
    assert_eq!(linked, failed_brief, "{journal}");
    assert!(!journal.contains("\"action\":\"cancel\""), "{journal}");

    let (code, out, err) = rig.run(ae::cli::SPAWN, &["idler", "--using", "codexfake"]);
    assert_eq!(code, Some(1), "without a task: {out}\n{err}");
    assert!(
        err.contains(&format!("codex ended at its start: {CODEX_SAYS}")),
        "{err}"
    );
}

/// Rows 2 and 6. A brief that is pasted waits for an input box, and a dead tool has none.
///
/// RED on join147: exit 1 after more than 12 s with `input never reached a confirmed-idle state`.
///
/// Kills: a check for Codex alone, one that leaves out `OpenCode`, one that comes after the wait, and
/// the first line that holds the word `error`, which is a line of help in `OpenCode`.
#[test]
fn a_spawn_that_pastes_its_brief_stops_waiting_when_its_tool_has_ended() {
    let Some((rig, _)) = codex_rig("dspaste") else {
        return;
    };
    let _ = rig.enable_opencode_profile();
    let flag = "Unrecognized flag: --nope-flag in command opencode";
    for (slot, profile, tool, printed, reason) in [
        ("spawned.0", "fake", "claude", CLAUDE, CLAUDE_SAYS),
        ("spawned.1", "ocfake", "opencode", OPENCODE, flag),
    ] {
        deadtool::ends(&rig.scratch.join(tool), printed);
        let name = format!("{tool}-typo");
        let begun = Instant::now();
        let ran = spawn(&rig, &name, profile);
        let took = begun.elapsed();
        assert_eq!(failed(&rig, (&name, slot), tool, &ran), reason);
        assert!(took < BOX_WAIT, "{tool}: {took:?}: {}", ran.2);
    }
}

/// The reason, by what a tool printed. Each new prompt has two lines and is none of them.
///
/// RED on join147: exit 0 for the first.
///
/// Kills: a secret in the journal, a line of the new prompt as the reason, a message of the shell
/// taken for the typed command, no reason because the prompt has changed, a look before the prompt
/// is there, which takes the last line of the tool for it, and a reason without an end.
#[test]
fn the_reason_is_the_line_that_names_the_cause() {
    let Some((rig, codex)) = codex_rig("dswhy") else {
        return;
    };
    let secret = format!(
        "Reading the settings\nfatal error: key sk-ant-{} is not valid\nUsage: codex\n",
        "x".repeat(24)
    );
    let agy = "flags provided but not defined: -nope-flag\nUsage of agy:\n";
    // zsh repeats the command when a signal ends the tool.
    let zsh = "zsh: killed     '/home/me/.local/bin/ae' _run --command-snapshot 'codex'";
    let says = [
        (
            "secret",
            secret.as_str(),
            "fatal error: key [redacted:anthropic] is not valid",
        ),
        ("plain", agy, "flags provided but not defined: -nope-flag"),
        ("word", "Killed\n", "Killed"),
        ("silent", "", "no output"),
        ("killed", &format!("{zsh}\n"), &one_space(zsh)),
    ];
    for (at, (name, printed, reason)) in says.into_iter().enumerate() {
        deadtool::ends(&codex, printed);
        let ran = spawn(&rig, name, "codexfake");
        let slot = format!("spawned.{at}");
        let why = failed(&rig, (name, &slot), "codex", &ran);
        assert_eq!(one_space(&why), reason, "{name}: {}", ran.2);
    }

    // Longer than a row of the pane, which has 400 columns.
    let long = format!("error: {}\n", "a long story ".repeat(40));
    deadtool::ends(&codex, &long);
    let ran = spawn(&rig, "long", "codexfake");
    let why = failed(&rig, ("long", "spawned.5"), "codex", &ran);
    assert!(
        why.starts_with(&long[..190]) && why.chars().count() <= 200,
        "{why}"
    );

    // The start itself fails, so the only words are ae's own.
    assert!(std::fs::write(&codex, "#!/missing/interpreter\n").is_ok());
    let ran = spawn(&rig, "gone", "codexfake");
    let why = failed(&rig, ("gone", "spawned.6"), "codex", &ran);
    assert!(why.contains("could not start"), "{why}");

    panes_run(&rig, deadtool::CODE_SHELL);
    deadtool::ends(&codex, CODEX);
    let ran = spawn(&rig, "code", "codexfake");
    let why = failed(&rig, ("code", "spawned.7"), "codex", &ran);
    assert_eq!(why, CODEX_SAYS, "{}", ran.2);

    // The shell has the terminal again half a second before its prompt is there. tmux names this
    // tool `sleep` and no shell, so the look is on when it ends.
    let late = rig.scratch.join("late");
    panes_run(&rig, &deadtool::late_prompt(&late));
    let body = format!(
        ": > '{}'\necho 'the only line'\nexec sleep 0.4\n",
        late.display()
    );
    deadtool::script(&codex, &body);
    let ran = spawn(&rig, "late", "codexfake");
    let why = failed(&rig, ("late", "spawned.8"), "codex", &ran);
    assert_eq!(why, "the only line", "{}", ran.2);
}

/// Controls: a tool that still runs is not dead, whatever its pane shows, and nobody waits long for
/// it. GREEN before and after.
///
/// Kills: words on the screen as the proof; the liveness rule alone, which on a Mac calls `wrapped`
/// dead; a verdict before the shell has read its line; and a look that takes its whole time for a
/// tool that has set up its terminal, or more than 1 s for one that never does.
#[test]
fn a_tool_that_still_runs_is_not_dead() {
    let Some((rig, codex)) = codex_rig("dslive") else {
        return;
    };
    // tmux tells this sign since 3.7. Before that the look takes its whole time.
    let format = "#{bracket_paste_flag}";
    let told = rig.tmux(&["display-message", "-p", "-t", &rig.main_pane, format]);
    let paste = if told.1.trim().is_empty() { LOOK } else { SIGN };
    let stays = "exec sleep 600";
    for (kind, first, last, limit) in [
        ("screen", r"printf '\033[?1049h'", stays, SIGN),
        ("cursor", r"printf '\033[?25l'", stays, SIGN),
        ("paste", r"printf '\033[?2004h'", stays, paste),
        ("noisy", "echo 'error: an old key'", stays, LOOK),
        ("wrapped", ":", "sleep 600\necho over", LOOK),
    ] {
        let up = rig.scratch.join(format!("up.{kind}"));
        let body = format!("{first}\n: > '{}'\n{last}\n", up.display());
        deadtool::script(&codex, &body);
        quick(kind, limit, |name| {
            let _ = std::fs::remove_file(&up);
            lives(&rig, name);
            let held = since(&up);
            ran(kind, &up);
            held
        });
    }

    let (gate, up) = (rig.scratch.join("gate"), rig.scratch.join("up.late"));
    let until = format!(
        "select(undef, undef, undef, 0.05) until -e \"{}\"",
        gate.display()
    );
    panes_run(&rig, &deadtool::slow_shell(&rig.scratch, &until));
    deadtool::script(&codex, &format!(": > '{}'\n{stays}\n", up.display()));
    quick("late", LATE, |name| {
        let begun = Instant::now();
        lives(&rig, name);
        begun.elapsed()
    });
    assert!(!up.exists(), "SETUP: the shell of `late` read no line yet");
    assert!(std::fs::write(&gate, "").is_ok(), "SETUP: the gate opens");
    ran("late", &up);
    let journal = rig.events();
    assert!(!journal.contains("\"action\":\"alert\""), "{journal}");
}
