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
use std::path::PathBuf;
use std::time::{Duration, Instant};

const TASK: &str = "fix the typo in the README";
/// What a spawn that pastes its brief spends on an input box that never comes: 30 looks, half a
/// second apart.
const BOX_WAIT: Duration = Duration::from_secs(15);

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
    let retire = format!("ae:   {}/retire {name}", rig.dir.display());
    assert!(
        err.lines().any(|line| line.starts_with(&pane)) && err.lines().any(|line| line == retire),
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

    let (code, out, err) = rig.run(ae::cli::SPAWN, &["idler", "--using", "codexfake"]);
    assert_eq!(code, Some(1), "without a task: {out}\n{err}");
    assert!(
        err.contains(&format!("codex ended at its start: {CODEX_SAYS}")),
        "{err}"
    );
}

/// Rows 2 and 6. A brief that is pasted waits for an input box, and a dead tool has none.
///
/// RED on join147: exit 1 after more than 15 s with `input never reached a confirmed-idle state`.
///
/// Kills: a check for Codex alone, and one that comes after the wait.
#[test]
fn a_spawn_that_pastes_its_brief_stops_waiting_when_its_tool_has_ended() {
    let Some((rig, _)) = codex_rig("dspaste") else {
        return;
    };
    deadtool::ends(&rig.scratch.join("claude"), CLAUDE);
    let begun = Instant::now();
    let ran = spawn(&rig, "typo", "fake");
    let took = begun.elapsed();
    assert_eq!(
        failed(&rig, ("typo", "spawned.0"), "claude", &ran),
        CLAUDE_SAYS
    );
    assert!(took < BOX_WAIT, "{took:?}: {}", ran.2);
}

/// The reason, by what a tool printed. Each new prompt has three words and is none of them.
///
/// RED on join147: exit 0 for the first.
///
/// Kills: the first line that holds the word, which is a line of help in `opener`; a secret in
/// the journal; and a reason without an end.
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
    let says = [
        (
            "opener",
            OPENCODE,
            "Unrecognized flag: --nope-flag in command opencode",
        ),
        (
            "secret",
            secret.as_str(),
            "fatal error: key [redacted:anthropic] is not valid",
        ),
        ("plain", agy, "flags provided but not defined: -nope-flag"),
        ("word", "Killed\n", "Killed"),
        ("silent", "", "no output"),
    ];
    for (at, (name, printed, reason)) in says.into_iter().enumerate() {
        deadtool::ends(&codex, printed);
        let ran = spawn(&rig, name, "codexfake");
        let slot = format!("spawned.{at}");
        assert_eq!(
            failed(&rig, (name, &slot), "codex", &ran),
            reason,
            "{name}: {}",
            ran.2
        );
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
}

/// Controls: a tool that still runs is not dead, whatever its pane shows. GREEN before and after.
///
/// Kills: words on the screen as the proof; the liveness rule alone, which on a Mac calls `wrapped`
/// dead; a verdict before the shell has read its line; and a wait as long as the one for a box.
#[test]
fn a_tool_that_still_runs_is_not_dead() {
    let Some((rig, codex)) = codex_rig("dslive") else {
        return;
    };
    let (gate, up) = (rig.scratch.join("gate"), rig.scratch.join("codex.up"));
    let until = format!(
        "select(undef, undef, undef, 0.05) until -e \"{}\"",
        gate.display()
    );
    let slow = deadtool::slow_shell(&rig.scratch, &until);
    for (name, shell, body) in [
        (
            "noisy",
            deadtool::SHELL,
            "echo 'error: an old key in the settings'\nexec sleep 600\n",
        ),
        ("wrapped", deadtool::SHELL, "sleep 600\necho over\n"),
        ("late", slow.as_str(), ": > \"$0.up\"\nexec sleep 600\n"),
    ] {
        panes_run(&rig, shell);
        deadtool::script(&codex, body);
        let begun = Instant::now();
        let (code, out, err) = spawn(&rig, name, "codexfake");
        let took = begun.elapsed();
        assert_eq!(code, Some(0), "{name}: {out}\n{err}");
        assert!(
            out.contains(&format!("Spawned {name} in pane %"))
                && !err.contains("ended at its start"),
            "{name}: {out}\n{err}"
        );
        assert!(took < BOX_WAIT, "{name}: {took:?}");
    }
    let journal = rig.events();
    assert!(!journal.contains("\"action\":\"alert\""), "{journal}");

    assert!(!up.exists(), "SETUP: the shell of `late` read no line yet");
    assert!(std::fs::write(&gate, "").is_ok(), "SETUP: the gate opens");
    evidence("the tool behind the slow shell", || {
        if up.exists() {
            Ok(())
        } else {
            Err(format!("nothing at {}", up.display()))
        }
    });
}
