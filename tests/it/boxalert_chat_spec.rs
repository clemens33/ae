//! FROZEN ACCEPTANCE (boxalert, part A, `ae chat`): a line of the owner that waits because the
//! input box of its seat holds unsent text says so at once.
//!
//! The ruling: the line says "queued", because it is, and it names the seat, "its input box holds
//! unsent text" and what helps. It never shows that text. The first words of the row are frozen by
//! `composer_spec` and stay as they are. An open question of the client is no unsent text, although
//! the gate holds a line for it with the same words as for a draft.
//!
//! The rig is the real `ae chat` in a private tmux server, before a fake client that draws a real
//! input box. `ae app` shows the same rows, and no test here reads them there. No watchdog runs
//! here. That a waiting line raises no alert of the watchdog is in `boxalert_spec`.
//!
//! RED on `d96423d98`: `a_line_that_waits_for_a_leftover_draft_says_so_at_once`, because the row
//! ends after "waiting: draft)". GREEN there, as guards on the change:
//! `a_line_that_waits_for_another_reason_does_not_blame_the_box` and
//! `a_line_that_waits_for_a_dialog_does_not_blame_the_box`.

use super::Rig;
use std::fs;

/// What a person left in the box of the lead. The first word stands nowhere else.
const DRAFT: &str = "quokka half a thought";
const SECRET: &str = "quokka";
const LINE: &str = "please look at the build";

/// The row as it is today, and the frozen words that it gains.
const WAITS: &str = "@lead: queued (0 ahead, waiting: draft)";
const REASON: &str = "its input box holds unsent text";
const HELP: &str = "send or clear";

fn seat(rig: &Rig) -> String {
    rig.tmux(&["capture-pane", "-p", "-t", &rig.tool.pane])
}

/// Wait until the pane of the lead shows `text`.
#[track_caller]
fn seat_shows(rig: &Rig, text: &str) {
    rig.wait("SETUP: the pane of the lead", |_| seat(rig).contains(text));
}

/// The screen once the line waits for what is at the pane, and not for the first look at it.
#[track_caller]
fn the_line_waits(rig: &Rig) -> String {
    rig.wait("the line waits", |screen| {
        screen.lines().any(|row| {
            row.contains("@lead: queued (0 ahead, waiting: ") && !row.contains("waiting: ready")
        })
    })
}

/// Kills: a row that leaves the reason out or brings it later, one that calls a queued line
/// refused, one that quotes the draft, and a key that "helps".
#[test]
fn a_line_that_waits_for_a_leftover_draft_says_so_at_once() {
    let rig = Rig::new("boxdraft", 200, 32);
    rig.tmux(&["send-keys", "-t", &rig.tool.pane, "-l", DRAFT]);
    seat_shows(&rig, DRAFT);
    rig.paste(LINE);
    rig.key("Enter");
    let screen = rig.wait("the waiting line names the box", |screen| {
        screen
            .lines()
            .any(|row| row.contains(WAITS) && row.contains(REASON))
    });
    for row in screen.lines().filter(|row| row.contains("@lead: ")) {
        // A row for each change stays on the screen, so the first one counts too.
        assert!(!row.contains(WAITS) || row.contains(REASON), "late: {row}");
        assert!(!row.contains(WAITS) || row.contains(HELP), "no help: {row}");
        for wrong in ["refused", "not delivered"] {
            assert!(!row.contains(wrong), "the line is queued: {row}");
        }
    }

    assert!(!screen.contains(SECRET), "the chat shows it: {screen}");
    let journal = rig.tool.events();
    assert!(!journal.contains(SECRET), "the journal has it: {journal}");
    assert!(!journal.contains(r#""action":"ask""#), "sent: {journal}");
    // The client reads its keys in order, so this one proves that it read all before it.
    rig.tmux(&["send-keys", "-t", &rig.tool.pane, "-l", "!"]);
    seat_shows(&rig, &format!("{DRAFT}!"));
    assert_eq!(rig.tool.enter_count(), 0, "no Enter reached the box");
    let box_now = seat(&rig);
    assert!(!box_now.contains(LINE), "the box is unchanged: {box_now}");
}

/// Kills: a row that blames unsent text for every wait. This box cannot be read at all.
#[test]
fn a_line_that_waits_for_another_reason_does_not_blame_the_box() {
    let rig = Rig::new("boxother", 200, 32);
    let promptless = r#"exec perl -e 'print "still working...\n"; sleep 300'"#;
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.tool.pane, promptless]);
    seat_shows(&rig, "still working...");
    rig.paste(LINE);
    rig.key("Enter");
    let screen = the_line_waits(&rig);
    assert!(!screen.contains("waiting: draft"), "SETUP: {screen}");
    assert!(!screen.contains("unsent text"), "{screen}");
}

/// Kills: a row that calls an open question of Claude Code unsent text, and tells the owner to send
/// or clear it. The question is the one that `boxalert_spec` shows to the watchdog.
#[test]
fn a_line_that_waits_for_a_dialog_does_not_blame_the_box() {
    let rig = Rig::new("boxdialog", 200, 32);
    let meta = rig.tool.dir.join("meta");
    let text = fs::read_to_string(&meta).expect("SETUP: the meta");
    let text = text.replace("agent_bin.main=codex", "agent_bin.main=claude");
    fs::write(&meta, text).expect("SETUP: a lead that runs Claude Code");
    let dialog = r#"exec perl -e 'print " Do you want to proceed?\n ❯ 1. Yes\n   2. No\n ↑ 35 more lines\n tab to amend · esc to cancel\n"; sleep 300'"#;
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.tool.pane, dialog]);
    seat_shows(&rig, "esc to cancel");
    rig.paste(LINE);
    rig.key("Enter");
    let screen = the_line_waits(&rig);
    assert!(!screen.contains("unsent text"), "{screen}");
}
