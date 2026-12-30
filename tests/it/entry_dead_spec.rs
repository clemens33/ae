//! A start whose tool ends at once (slice bdead, rows 3 to 6 of its contract).
//!
//! ORACLE: the contract with lead's ruling: a dead worker does not fail a start, a dead main seat
//! does, and every view shows the dead seat with its reason at once. This entry starts no watchdog
//! (`AE_NO_AUTOSTART`) although the settings ask for one, so each record is the start's own.

use super::{Rig, command, has_frame};
use crate::deadtool::{self, CLAUDE, CLAUDE_SAYS, CODEX, CODEX_SAYS, DEAD};
use crate::support::evidence;
use std::time::{Duration, Instant};

/// How long a start waits for a seat that shows neither an input box nor a question.
const SILENT_WAIT: Duration = Duration::from_secs(15);
const LEAD: (&str, &str) = ("lead", "main");
const BOB: (&str, &str) = ("bob", "worker.0");

/// Three seats: `main` is the profile of lead, the tool of bob ends at its start, carl sleeps. The
/// tools of `claude` and `codex` both end.
fn dead_rig(tag: &str, main: &str) -> Rig {
    let rig = Rig::new(tag);
    for home in [".claude", ".codex"] {
        let made = std::fs::create_dir(rig.scratch.join(home));
        assert!(made.is_ok(), "SETUP: the home of a tool: {made:?}");
    }
    deadtool::ends(&rig.scratch.join("claude"), CLAUDE);
    deadtool::ends(&rig.scratch.join("codex"), CODEX);
    let settings = format!(
        "[profiles]\nidle = \"sleep 600\"\nclaude = \"{0}/claude\"\ncodex = \"{0}/codex\"\n\n\
         [roster]\nlead = {main}\nbob = codex\ncarl = idle\n\n\
         [workspace]\nmain = lead\nworkers = bob, carl\nlayout = vertical\nwatchdog = true\n\
         chat = off\nquota = off\nauto_upgrade = off\n",
        rig.scratch.display()
    );
    let written = std::fs::write(rig.home.join("config"), settings);
    assert!(written.is_ok(), "SETUP: the settings: {written:?}");
    set(&rig, "default-command", deadtool::SHELL);
    rig
}

fn set(rig: &Rig, option: &str, value: &str) {
    let done = rig.tmux(&["set-option", "-g", option, value]);
    assert!(done.0, "SETUP: {option}: {}", done.1);
}

/// What the start of `session` says of a seat whose tool printed `reason` and ended.
fn told(session: &str, (name, slot): (&str, &str), reason: &str) -> String {
    let head = if slot == "main" { "Error" } else { "ae" };
    format!(
        "{head}: seat {name} ({slot}) ended at its start: {reason} — fix it, then run: ae @{session} relaunch {name}"
    )
}

fn telling(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| line.contains("ended at its start"))
        .collect()
}

fn journal(rig: &Rig, session: &str) -> String {
    std::fs::read_to_string(rig.dir(session).join("events.jsonl")).unwrap_or_default()
}

/// Rows 3, 5 and 6: one line, the session runs, and the three views name bob and the cause.
///
/// RED on join147: no line, more than 17 s, and no mark for the views to show.
///
/// Kills: a mark that waits for the watchdog, one that a view shortens to the word dead, and words
/// that are put beside an alert which has none.
#[test]
fn a_start_tells_which_worker_has_ended_and_every_view_shows_it() {
    let rig = dead_rig("deadbob", "idle");
    // What tmux gives a start without a terminal. Each pane has 26 columns, so the cause wraps.
    set(&rig, "default-size", "80x24");
    let begun = Instant::now();
    let start = rig.run(&["--local", "toy", "--no-attach"], "start");
    let took = begun.elapsed();
    let (out, err) = (start.out(), start.err());
    assert_eq!(start.code, Some(0), "{out}\n{err}");
    assert_eq!(telling(&err), [told("toy", BOB, CODEX_SAYS)], "{out}");
    assert!(
        out.contains("Session 'toy' started. Attach with: "),
        "{out}"
    );
    assert!(took < SILENT_WAIT, "{took:?}: {err}");

    let rows = journal(&rig, "toy");
    let words = format!("{DEAD}: {CODEX_SAYS}");
    assert_eq!(deadtool::mark(&rows, "toy", BOB), words);
    let list = |tag: &str| rig.run(&["list"], tag).out();
    let next = |tag: &str| rig.run(&["next"], tag).out();
    let listed = list("list");
    let row = |name: &str| {
        let mut rows = listed.lines();
        rows.find(|row| row.trim_start().starts_with(name))
            .unwrap_or_default()
    };
    assert!(row("toy ").contains(" attn:dead "), "{listed}");
    assert!(row("bob ").contains(&format!(" · {words}")), "{listed}");
    assert_eq!(
        next("next"),
        format!("toy  attn:dead  rank:6  bob  {words}\n")
    );
    let brief = rig.run(&["brief", "toy"], "brief").out();
    let need = brief.split_once("needs you:").map_or("", |(_, need)| need);
    let need = need.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        need.starts_with("bob dead ") && need.contains(&words),
        "{brief}"
    );
    set(&rig, "default-size", "160x45");
    let rc = rig.scratch.join("rc");
    let pane = rig.pane("host", &command(&["toy"], &rc, true));
    rig.wait(&pane, "the app shows bob and the cause", |screen| {
        has_frame(screen) && screen.contains(&format!("bob: {DEAD}: error: "))
    });
    assert_eq!(rig.quit(&pane, &rc), "0");

    // Control: the same alert without a reason, as each earlier ae wrote it.
    let bare = journal(&rig, "toy").replace(&words, DEAD);
    assert!(bare.contains(&format!("\"{DEAD}\"")), "SETUP: {bare}");
    let planted = std::fs::write(rig.dir("toy").join("events.jsonl"), bare);
    assert!(planted.is_ok(), "SETUP: the older alert: {planted:?}");
    assert_eq!(next("next-bare"), "toy  attn:dead  rank:6  bob\n");
    let listed = list("list-bare");
    assert!(
        listed.contains(" attn:dead ") && !listed.contains(DEAD),
        "{listed}"
    );
}

/// Row 4, on a terminal: the start of `one` would open the app, the one of `two` would attach.
///
/// RED on join147: neither start ends, both show their session.
///
/// Kills: exit 0 for a dead main seat, a view that opens on it, a session that is taken down with
/// it, and bob in front of lead.
#[test]
fn a_start_whose_main_seat_has_ended_fails_before_a_view_opens() {
    let rig = dead_rig("deadlead", "claude");
    let lines = [&["--local", "one"][..], &["--local", "two", "--tmux"][..]];
    let starts = lines.map(|line| {
        let rc = rig.scratch.join(format!("rc-{}", line[1]));
        (line[1], rig.pane("host", &command(line, &rc, true)), rc)
    });
    evidence("exit 1 of both starts", || {
        let codes = starts
            .each_ref()
            .map(|(_, _, rc)| std::fs::read_to_string(rc).unwrap_or_default());
        if codes == ["1", "1"] {
            Ok(())
        } else {
            Err(format!("{codes:?}"))
        }
    });
    let dead = [(LEAD, CLAUDE_SAYS), (BOB, CODEX_SAYS)];
    for (session, pane, _) in &starts {
        let screen = rig.screen(pane);
        assert_eq!(
            telling(&screen),
            dead.map(|(seat, reason)| told(session, seat, reason)),
            "{screen}"
        );
        assert!(
            !has_frame(&screen) && !screen.contains("started."),
            "{screen}"
        );
        let rows = journal(&rig, session);
        for (seat, reason) in dead {
            let mark = deadtool::mark(&rows, session, seat);
            assert_eq!(mark, format!("{DEAD}: {reason}"));
        }
        evidence("the sleep of carl in the session that stays", || {
            let format = "#{@ae_slot} #{pane_current_command}";
            let target = format!("={session}");
            let (_, panes) = rig.tmux(&["list-panes", "-s", "-t", &target, "-F", format]);
            if panes.lines().any(|pane| pane == "worker.1 sleep") {
                Ok(())
            } else {
                Err(panes)
            }
        });
    }
}
