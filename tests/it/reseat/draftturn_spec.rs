//! FROZEN ACCEPTANCE (draftturn), the move: install byte-identically as
//! `tests/it/reseat/draftturn_spec.rs`, with `mod draftturn_spec;` in `tests/it/reseat.rs`.
//!
//! `ae reseat` looks at the screen twice. A turn on either look is refused with every flag. The shim
//! of the frozen tests answers these two looks with a recorded screen, see
//! `tests/fixtures/draft-turn/README.md`. The seat, its tool, the stop and the start are real.

use std::ffi::{OsStr, OsString};

use super::{Rig, frozen_reseat_fixture, frozen_reseat_refuses};

type Out = (Option<i32>, String, String);

const TYPED: &str = include_str!("../../fixtures/draft-turn/text-80x24-2.1.358.txt");
const REST: &str = include_str!("../../fixtures/stock-claude/draft-80x24-2.1.358.txt");
const CODEX_TURN: &str =
    include_str!("../../fixtures/codex-composer/codex-working-draft-0.174.0-80x30.esc");
const CODEX_REST: &str =
    include_str!("../../fixtures/codex-composer/codex-typed-short-0.174.0-80x30.esc");

/// `screen` with `new` in place of `old`, which stands there once.
fn edited(screen: &str, old: &str, new: &str) -> String {
    assert_eq!(screen.matches(old).count(), 1, "SETUP: {old:?}: {screen}");
    screen.replace(old, new)
}

/// What a capture without colors reads of `styled`.
fn plain(styled: &str) -> String {
    let mut parts = styled.split("\u{1b}[");
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |text, part| {
        let (_, words) = part
            .split_once(|letter: char| letter.is_ascii_alphabetic())
            .unwrap_or_default();
        text + words
    })
}

/// `ae reseat <session> <seat> --using fake-opencode`, whose two looks read `looks`.
fn reseat(rig: &Rig, path: &OsStr, seat: &str, looks: [&str; 2], flag: bool) -> Out {
    for (file, text) in [
        ("frozen-first", looks[0]),
        ("frozen-second", looks[1]),
        ("frozen-reads", ""),
    ] {
        std::fs::write(rig.scratch.join(file), text)
            .unwrap_or_else(|why| panic!("SETUP: {file}: {why}"));
    }
    let mut command = crate::cli::ae();
    command
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &rig.main_pane)
        .env("AE_HOME", &rig.scratch)
        .env_remove("AE_SENDER_OVERRIDE")
        .env("PATH", path)
        .args(["reseat", &rig.session, seat, "--using", "fake-opencode"]);
    if flag {
        command.arg("--stop-unknown");
    }
    let out = command
        .output()
        .unwrap_or_else(|why| panic!("the move: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The refusal names the one command that stops this seat.
fn names_the_flag(rig: &Rig, seat: &str, (code, out, err): &Out) {
    assert_eq!(*code, Some(1), "out={out} err={err}");
    let command = format!(
        "ae reseat {} {seat} --using fake-opencode --stop-unknown",
        rig.session
    );
    let named = err
        .split_once("run: ")
        .and_then(|(_, rest)| rest.split_once(" — "))
        .map(|(line, _)| line);
    assert_eq!(named, Some(command.as_str()), "{err}");
}

/// The seat on `slot` left the tool `old` and runs the other one.
fn moved(rig: &Rig, (slot, seat, old): (&str, &str, &str), (code, out, err): &Out) {
    assert_eq!(*code, Some(0), "out={out} err={err}");
    assert!(out.contains(&format!("reseated {seat}")), "{out}");
    assert_eq!(rig.meta_row(&format!("profile.{slot}")), "fake-opencode");
    let events = rig.events();
    assert!(events.contains(&format!("stopped {old}")), "{events}");
}

/// A running Claude in the seat `w2`, beside the Codex of the fixture.
struct Claude {
    rig: Rig,
    pane: String,
    pid: u32,
    path: OsString,
}

impl Claude {
    fn new(tag: &str) -> Self {
        let (rig, _, _, path) = frozen_reseat_fixture(tag);
        rig.seat_rows("worker.2", "w2", "claude", "claude");
        let pane = rig.new_pane("worker.2", "w2");
        rig.start(&pane, "worker.2", "claude");
        let pid = rig
            .tool_pid(&pane, "claude")
            .unwrap_or_else(|| panic!("SETUP: a running tool"));
        std::fs::write(rig.scratch.join("frozen-target"), &pane)
            .unwrap_or_else(|why| panic!("SETUP: the pane of the shim: {why}"));
        Self {
            rig,
            pane,
            pid,
            path,
        }
    }

    fn reseat(&self, looks: [&str; 2], flag: bool) -> Out {
        reseat(&self.rig, &self.path, "w2", looks, flag)
    }

    fn is_untouched(&self, why: &str) {
        let tool = self.rig.tool_pid(&self.pane, "claude");
        assert_eq!(tool, Some(self.pid), "{why}: the same tool runs");
        assert_eq!(self.rig.meta_row("profile.worker.2"), "fake-claude");
        let events = self.rig.events();
        assert!(!events.contains("stopped"), "{why}: no stop: {events}");
    }

    fn refuses_a_turn(&self, why: &str, looks: [&str; 2], flag: bool) {
        let (code, out, err) = self.reseat(looks, flag);
        let why = format!("{why}, flag {flag}");
        assert_eq!(code, Some(1), "{why}: out={out} err={err}");
        assert!(
            err.contains("is BUSY") && err.contains(&self.pane),
            "{why}: {err}"
        );
        self.is_untouched(&why);
    }
}

#[test]
fn a_claude_turn_behind_text_is_refused_on_each_look_with_every_flag() {
    let seat = Claude::new("dtclaude");
    // The turn before ended at a usage limit. The person went on after the reset.
    let limit = "  ⎿  You've hit your session limit · resets 3pm";
    let live = "✢ Mulling…";
    let after = edited(TYPED, live, &format!("{limit}\n\n❯ Go on\n\n{live}"));
    assert!(
        ae::watchdog::limit_notice(&after, "claude").is_some(),
        "SETUP: a limit row: {after}"
    );
    for (why, looks, flag) in [
        ("a turn", [TYPED, TYPED], true),
        ("a turn", [TYPED, TYPED], false),
        ("below an old limit", [after.as_str(), &after], true),
        ("below an old limit", [after.as_str(), &after], false),
        ("it starts between the looks", [REST, TYPED], true),
        ("it ends between the looks", [TYPED, REST], true),
    ] {
        seat.refuses_a_turn(why, looks, flag);
    }
}

/// ae cannot read these screens as busy, but a turn runs on each.
#[test]
fn a_claude_turn_over_an_empty_box_is_refused_with_the_flag() {
    let seat = Claude::new("dtempty");
    for (why, screen) in [
        (
            "the wait for the next try",
            include_str!("../../fixtures/stock-claude/retry-80x24-2.1.358.txt"),
        ),
        (
            "reduced motion",
            include_str!("../../fixtures/stock-claude/calm-80x24-2.1.358.txt"),
        ),
        (
            "vim keys in INSERT",
            include_str!("../../fixtures/stock-claude/insert-turn-80x24-2.1.358.txt"),
        ),
        (
            "an open task list",
            include_str!("../../fixtures/draft-turn/tasks-empty-40x23-2.1.358.txt"),
        ),
        (
            "a queued message",
            include_str!("../../fixtures/stock-claude/turn-queued-40x23-2.1.358.txt"),
        ),
    ] {
        seat.refuses_a_turn(why, [screen, screen], true);
    }
}

/// The control: the same box after the turn.
#[test]
fn claude_text_at_rest_still_names_the_flag_and_moves_with_it() {
    let seat = Claude::new("dtrest");
    names_the_flag(&seat.rig, "w2", &seat.reseat([REST, REST], false));
    seat.is_untouched("without the flag");
    let out = seat.reseat([REST, REST], true);
    moved(&seat.rig, ("worker.2", "w2", "claude"), &out);
}

/// The clock of a live Codex moves every second, so the second look proves the turn. Any other
/// change of the screen proves it too, also when the clock reads the same on both looks.
#[test]
fn a_codex_turn_behind_a_draft_is_refused_with_the_flag_while_it_moves() {
    let (rig, pane, pid, path) = frozen_reseat_fixture("dtcodex");
    let (turn, rest) = (plain(CODEX_TURN), plain(CODEX_REST));
    let later = edited(&turn, "(19s", "(20s");
    let typed = edited(&turn, "1520 chars", "1521 chars");
    for looks in [
        [&turn, &later],
        [&turn, &typed],
        [&rest, &turn],
        [&turn, &rest],
    ] {
        let out = reseat(&rig, &path, "w1", looks.map(String::as_str), true);
        frozen_reseat_refuses(&rig, &pane, pid, out);
    }
}

/// Nobody can empty the box of a hung tool, so the refusal must name what ends it.
#[test]
fn a_frozen_codex_behind_a_draft_keeps_its_way_out() {
    let (rig, pane, pid, path) = frozen_reseat_fixture("dtfrozen");
    let turn = plain(CODEX_TURN);
    let looks = [turn.as_str(), &turn];
    names_the_flag(&rig, "w1", &reseat(&rig, &path, "w1", looks, false));
    assert_eq!(rig.tool_pid(&pane, "codex"), Some(pid), "the tool lives");
    assert!(!rig.events().contains("stopped"), "nothing was stopped");
    let out = reseat(&rig, &path, "w1", looks, true);
    moved(&rig, ("worker.1", "w1", "codex"), &out);
}

/// A screen that changes proves no turn by itself: a person can type between the looks.
#[test]
fn a_codex_draft_at_rest_moves_with_the_flag_while_a_person_types() {
    let (rig, _, _, path) = frozen_reseat_fixture("dttypes");
    let rest = plain(CODEX_REST);
    let more = edited(&rest, "fix the bug", "fix the bug now");
    let out = reseat(&rig, &path, "w1", [&rest, &more], true);
    moved(&rig, ("worker.1", "w1", "codex"), &out);
}
