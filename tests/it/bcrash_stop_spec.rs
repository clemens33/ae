//! Acceptance of the stop warning (slice `bcrash`): before it closes, a stop names each place
//! where it can see unsent text, and never the text.
//!
//! The screens are measured frames of the real tools (`tests/fixtures`). The expected lines come
//! from the contract, never from a run. Each red test names the line of the base `9e5865630` that
//! makes it fail. The last two tests pin what must not change.

use std::time::Instant;

use ae::events::Event;

use super::{Rig, UUID, WITNESS_WAIT, expectation, model_rig, now, observe};
use crate::support::edit_once;

/// What stands unsent in the boxes of lead, bob and dan.
const TYPED: [&str; 3] = ["please check the logs", "fix the bug", "wait for the tests"];
/// The places of [`session`] that hold unsent text: the order of the roster, then the chat.
const PLACES: &str = "unsent text in: lead, bob, chat window";

const CLAUDE_TYPED: &str =
    include_str!("../fixtures/claude-composer/claude-typed-resend-cursor-end-2.1.330.esc");
const CLAUDE_HINT: &str =
    include_str!("../fixtures/claude-composer/claude-resend-try-again-2.1.330.esc");
const CLAUDE_BUSY: &str =
    include_str!("../fixtures/claude-composer/claude-queued-busy-2.1.330.esc");
const CLAUDE_QUESTION: &str =
    include_str!("../fixtures/claude-resume-question/claude-resume-summary-2.1.358-120x40.txt");
const CODEX_TYPED: &str =
    include_str!("../fixtures/codex-composer/codex-typed-short-0.174.0-80x30.esc");
const CODEX_IDLE: &str = include_str!("../fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
const CODEX_BUSY: &str =
    include_str!("../fixtures/codex-composer/codex-working-draft-0.174.0-80x30.esc");

/// A seat with the screen of its tool.
struct Seat {
    slot: &'static str,
    name: &'static str,
    tool: &'static str,
    screen: String,
    /// The last words of the screen. Once they stand, all of it is drawn.
    last: &'static str,
}

/// The seats in the order of the roster. With `typed`, the boxes of lead and bob hold unsent text.
/// No other box here is proof of unsent text.
fn seats(typed: bool) -> [Seat; 6] {
    let seat = |slot, name, tool, screen: &str, last| Seat {
        slot,
        name,
        tool,
        screen: screen.to_owned(),
        last,
    };
    let (idle, busy) = ("(shift+tab to cycle)", "esc to interrupt");
    let (lead, bob) = if typed {
        // The measured words are those of a hint of the tool.
        let words = edit_once(CLAUDE_TYPED, "Resend your message to try again", TYPED[0]);
        (
            seat("main", "lead", "claude", &words, idle),
            seat("worker.0", "bob", "codex", CODEX_TYPED, "f2 to view"),
        )
    } else {
        // A turn runs in both. The one box shows a hint, the other a pasted text.
        (
            seat("main", "lead", "claude", CLAUDE_BUSY, busy),
            seat(
                "worker.0",
                "bob",
                "codex",
                CODEX_BUSY,
                "tab to queue message",
            ),
        )
    };
    let hint = "\u{1b}[7m\u{1b}[39mP\u{1b}[0;2mress up to edit queued messages";
    let words = format!("\u{1b}[39m{}\u{1b}[7m ", TYPED[2]);
    let queued = edit_once(CLAUDE_BUSY, hint, &words);
    [
        lead,
        bob,
        // An empty box with a hint of the tool, and one with its placeholder.
        seat("worker.1", "amy", "claude", CLAUDE_HINT, idle),
        seat("worker.2", "eve", "codex", CODEX_IDLE, "f2 to view"),
        // Words behind a running turn.
        seat("worker.3", "dan", "claude", &queued, busy),
        // A question of the tool, with an answer selected.
        seat(
            "worker.4",
            "kim",
            "claude",
            CLAUDE_QUESTION,
            "esc to cancel",
        ),
    ]
}

/// A live session whose panes show [`seats`], and whose chat window says `chat` about itself.
fn session(tag: &str, typed: bool, chat: &str) -> Rig {
    let rig = Rig::new(tag);
    let target = format!("={}:", rig.name);
    let tmux = |args: &[&str]| {
        let (ok, out) = rig.tmux(args);
        assert!(ok, "SETUP: tmux {args:?}: {out}");
        out.trim().to_owned()
    };
    let window = || {
        let new = ["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", &target];
        tmux(&[&new[..], &["sleep", "600"]].concat())
    };
    let stamp = ae::theme::SESSION_ID_OPTION;
    tmux(&["set-option", "-t", &target, stamp, UUID]);
    // The chat stands before bob: the order of the panes is not the order of the line.
    let pane = window();
    tmux(&["set-option", "-p", "-t", &pane, "@ae_console", UUID]);
    tmux(&["set-option", "-p", "-t", &pane, "@ae_chat_idle", chat]);
    let path = rig.dir.join("meta");
    let meta = std::fs::read_to_string(&path).expect("the meta");
    let seat = "seat.main=lead\nprofile.main=fake\nagent_bin.main=sh\n";
    let mut meta = vec![edit_once(&meta, seat, "")];
    for seat in seats(typed) {
        let (slot, name, tool) = (seat.slot, seat.name, seat.tool);
        let pane = if slot == "main" {
            rig.pane.clone()
        } else {
            window()
        };
        let (columns, rows) = if tool == "claude" {
            ("120", "40")
        } else {
            ("80", "30")
        };
        tmux(&["resize-window", "-t", &pane, "-x", columns, "-y", rows]);
        tmux(&["set-option", "-p", "-t", &pane, "@ae_slot", slot]);
        tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", name]);
        let file = rig.home.join(format!("screen-{name}"));
        std::fs::write(&file, seat.screen.trim_end_matches('\n')).expect("the screen");
        let file = file.display().to_string();
        let draw = ["sh", "-c", "cat \"$1\"; exec sleep 600", "sh", &file];
        tmux(&[&["respawn-pane", "-k", "-t", &pane][..], &draw].concat());
        rig.shown(&pane, seat.last);
        meta.push(format!(
            "seat.{slot}={name}\nagent_bin.{slot}={tool}\nlaunch_id.{slot}=start-{name}\n"
        ));
    }
    std::fs::write(&path, meta.concat()).expect("the meta with the seats");
    std::fs::write(rig.dir.join("events.jsonl"), "").expect("the journal");
    rig
}

/// Run a stop of the session to its end, and give the lines of its stderr about unsent text.
fn stop(rig: &Rig, argv: &[&str]) -> Vec<String> {
    let (code, out, err) = rig.run(argv);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    let journal = rig.journal();
    let result = journal
        .lines()
        .filter_map(|row| Event::parse_line(row).ok())
        .find(|row| row.action == "stop-result")
        .and_then(|row| row.summary);
    assert!(
        result.is_some_and(|result| result.starts_with("stopped")),
        "a stop that drops text is a stop: {journal}"
    );
    for words in TYPED {
        for place in [&out, &err, &journal] {
            assert!(!place.contains(words), "the typed words stand in {place}");
        }
    }
    err.lines()
        .filter(|line| line.contains("unsent text"))
        .map(str::to_owned)
        .collect()
}

/// Run the detached half of a stop while a client is attached: the lines of its stderr about
/// unsent text, then what tmux told the client. With `confirmed`, the client answered a question.
fn detached(rig: &Rig, confirmed: bool) -> [Vec<String>; 2] {
    rig.attach_client();
    let client = rig.client_on(&rig.name);
    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    if confirmed {
        argv.extend(expectation(rig, now() + 60, (&client.0, &client.1)));
    }
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let lines = stop(rig, &argv);
    let log = observe(
        |args| rig.tmux(args),
        &["show-messages"],
        Instant::now() + WITNESS_WAIT,
        |log| log.contains(" message: Stopped "),
    );
    let told = log
        .lines()
        .filter_map(|row| row.split_once(" message: "))
        .map(|(_, text)| text.to_owned())
        .collect();
    [lines, told]
}

/// The line of the contract for the session of `rig`.
fn warning(rig: &Rig) -> String {
    format!("Warning: stopping '{}' drops {PLACES}", rig.name)
}

/// Red at `lifecycle.rs:2726`: the stop reads the model from the panes, never the box.
#[test]
fn a_stop_names_each_place_with_unsent_text_and_never_the_text() {
    let rig = session("dnplain", true, "draft");
    assert_eq!(stop(&rig, &["_stop", &rig.name]), [warning(&rig)]);
}

/// Red at `lifecycle/bound.rs:395`: the stop of one proved session has its own way to the kill.
#[test]
fn a_bound_stop_names_the_same_places() {
    let rig = session("dnbound", true, "draft");
    let argv = ["_stop", &rig.name, "--expect-uuid", UUID];
    assert_eq!(stop(&rig, &argv), [warning(&rig)]);
}

/// Red at `lifecycle.rs:2395`: nobody reads the stderr of the stop that the menu and the app
/// detach, and the one line that the person sees names no place.
#[test]
fn the_notice_of_a_confirmed_stop_names_the_places() {
    let rig = session("dnmenu", true, "draft");
    let notice = format!("Stopped {} with {PLACES}", rig.name);
    assert_eq!(detached(&rig, true), [[warning(&rig)], [notice]]);
}

/// Red at `lifecycle.rs:2395`: the same for a stop that a pane of the session asked for.
#[test]
fn the_notice_of_a_stop_from_inside_names_the_places() {
    let rig = session("dnself", true, "draft");
    let notice = format!("Stopped {} with {PLACES}", rig.name);
    assert_eq!(detached(&rig, false), [[warning(&rig)], [notice]]);
}

/// Running turns, hints, placeholders and questions are no proof of unsent text. Nor is the `no`
/// of a chat: a chat of an older version says it with a draft and also with a busy queue.
#[test]
fn a_stop_without_proof_of_unsent_text_says_what_it_said_before() {
    for chat in ["no", "yes"] {
        let rig = session(&format!("dnnone{chat}"), false, chat);
        let notice = format!("Stopped {}", rig.name);
        assert_eq!(detached(&rig, false), [vec![], vec![notice]], "{chat}");
    }
}

/// The screen that shows unsent text also shows the model. A character that nobody can read, in a
/// row above the box, does not hide the model that a person chose.
#[test]
fn a_stop_records_the_model_below_a_row_that_cannot_be_read() {
    let rig = model_rig("dnmodel", Some("L1"));
    let frame = rig.home.join("frame");
    let screen = std::fs::read_to_string(&frame).expect("the frame");
    let row = "one \u{fffd} character";
    std::fs::write(&frame, format!("{row}\n{screen}")).expect("the frame with that row");
    let file = frame.display().to_string();
    let draw = ["sh", "-c", "cat \"$1\"; exec sleep 600", "sh", &file];
    let (ok, out) = rig.tmux(&[&["respawn-pane", "-k", "-t", &rig.pane][..], &draw].concat());
    assert!(ok, "SETUP: {out}");
    rig.shown(&rig.pane, row);
    rig.shown(&rig.pane, "bypass permissions on");
    let (code, out, err) = rig.run(&["_stop", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
    assert!(meta.contains("observed_model.main=Opus 5\n"), "{meta}");
}

#[path = "bcrash_stop_spec/draftturn_spec.rs"]
mod draftturn_spec;
