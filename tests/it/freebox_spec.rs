//! A text that ae itself pasted must not block the seat (#153, point 3). The
//! three context turns of the watchdog stand whole in the box of a lead pair.
//! A turn whose Enter was lost leaves the receipt that `resubmit` needs. The
//! watchdog itself presses Enter once more, only on exactly its own text, and
//! then it tells the other lead.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "each case owns a private tmux server, its fake clients and its records"
)]

use super::app_writer_spec::Rig;
use super::cli::OwnedChild;
use super::ctxpush_spec::{command, lead_config, render, seed_start, write_prompt};
use super::o2guard_p2_spec::World;
use super::orchrename_charter_spec::{
    declare_for, prepare_launch, start_watchdog, start_watchdog_on_channel, turn_fixture,
};
use super::relay_chat_spec::rows;
use super::support::edit_once;
use super::watchdog_step::Stepper;
use ae::install::sha256_hex;
use ae::json::Value;
use ae::shape::VERSION;
use std::fs;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};

mod pointer;
mod wraps;

/// A launch id as real launches record it: it gives a turn's file name its real length.
const LAUNCH: &str = "0199c0de-bbbb-4890-abcd-ef0123456789";
/// The two panes of a lead pair in a window of 80 by 24 that nobody looks at.
const PAIR_PANES: [usize; 2] = [39, 40];
const HEIGHT: usize = 23;
/// A pane in which each of these texts stood whole before this slice too.
const WIDE: usize = 120;

/// The last row that the fake Claude draws: a frame that shows it is whole.
const FOOTER: &str = "bypass permissions on";

/// A line that only the changed instructions of a seat carry.
const NEWER: &str = "The second configuration of the fixture.";

/// A context turn: its action in the journal and the first words of its text.
type Turn = (&'static str, &'static str);
const INSTRUCTIONS: Turn = ("instructions-update", "INSTRUCTIONS UPDATE (ae ");
const CHARTER: Turn = ("charter-update", "CHARTER UPDATE (ae ");
const RULES: Turn = ("rules-update", "RULES UPDATE (ae ");

/// A release that is not this one. Its number is as long as ours, so the count
/// of bytes in a pointer stays right.
fn another_release() -> String {
    let (front, last) = VERSION.split_at(VERSION.len() - 1);
    format!("{front}{}", if last == "1" { "2" } else { "1" })
}

/// `text` of `turn` as another release writes it.
fn by_another_release(turn: Turn, text: &str) -> String {
    let named = |release: &str| format!("{}{release})", turn.1);
    edit_once(text, &named(VERSION), &named(&another_release()))
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("a record of the private fixture")
}

fn member<'a>(row: &'a Value, name: &str) -> &'a str {
    row.get_str(name).unwrap_or_default()
}

fn resize(rig: &Rig, pane: &str, columns: usize, height: usize) {
    let (columns, height) = (columns.to_string(), height.to_string());
    rig.tmux(&["resize-window", "-t", pane, "-x", &columns, "-y", &height]);
}

fn paste(rig: &Rig, pane: &str, text: &str) {
    rig.tmux(&["set-buffer", "-b", "freebox", "--", text]);
    rig.tmux(&["paste-buffer", "-p", "-d", "-b", "freebox", "-t", pane]);
}

/// Run the fake Claude box in `pane`. Its files are named by `prefix`.
fn open_box(rig: &Rig, pane: &str, prefix: &str, columns: usize) {
    let script = rig.root.join("claude-box.pl");
    fs::write(&script, include_str!("../fixtures/freebox/claude-box.pl"))
        .expect("the fake Claude box");
    let [received, enters, control] =
        ["received", "enters", "control"].map(|name| rig.root.join(format!("{prefix}{name}")));
    fs::write(&received, []).expect("no turn before the start");
    fs::write(&enters, []).expect("no Enter before the start");
    resize(rig, pane, columns, HEIGHT);
    let command = format!(
        "exec perl {} {} {} {}",
        script.display(),
        received.display(),
        enters.display(),
        control.display(),
    );
    rig.tmux(&["respawn-pane", "-k", "-t", pane, &command]);
    rig.wait(pane, "SETUP: the fake draws its empty box", |screen| {
        screen.contains(FOOTER)
    });
}

/// The rows a launch writes for the tool it started in `pane`: without them no
/// delivery may leave a receipt.
fn start_rows(rig: &Rig, slot: &str, pane: &str) -> String {
    let pid = rig.tmux(&["display-message", "-p", "-t", pane, "#{pane_pid}"]);
    format!(
        "launched.{slot}={slot}:{LAUNCH}:{}\nlaunched_model.{slot}=sonnet\nlaunched_effort.{slot}=-\n",
        pid.trim()
    )
}

/// A session with one seat that runs the fake Claude box.
struct Boxed {
    rig: Rig,
    pane: String,
    /// What the names of the box's own files begin with.
    prefix: &'static str,
    agent: &'static str,
    /// The local config whose prompt the leads' instructions carry.
    overlay: PathBuf,
}

/// A lead pair. `lead` is an idle Codex that records each turn it receives, and
/// its instructions are current. `colead` is a Claude that is owed its own.
fn pair(tag: &str, columns: usize) -> Boxed {
    let rig = Rig::new(tag);
    turn_fixture(&rig);
    let pane = rig.tmux(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &rig.home,
    ]);
    let pane = pane.trim().to_owned();
    for (option, value) in [("@ae_slot", "worker.0"), ("@ae_agent", "colead")] {
        rig.tmux(&["set-option", "-p", "-t", &pane, option, value]);
    }
    open_box(&rig, &pane, "peer-", columns);
    let overlay = lead_config(&rig);
    let meta = rig.tool.dir.join("meta");
    let facts = edit_once(
        &read(&meta),
        "agent_bin.worker.0=codex",
        "agent_bin.worker.0=claude",
    );
    let facts = edit_once(&facts, "=tok-peer", &format!("={LAUNCH}"));
    let start = start_rows(&rig, "worker.0", &pane);
    fs::write(&meta, format!("{facts}{start}")).expect("the facts of a Claude seat");
    seed_start(&rig, "main", "tok-rig", &render(&rig, "main", &overlay));
    seed_start(&rig, "worker.0", LAUNCH, "an older render");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_ae"), rig.tool.dir.join("send"))
        .expect("the helper that carries a notice to the lead");
    Boxed {
        rig,
        pane,
        prefix: "peer-",
        agent: "colead",
        overlay,
    }
}

/// The orchestrator's session. Its one seat is an idle Claude with an older charter.
fn orchestrator(tag: &str, columns: usize) -> Boxed {
    let rig = Rig::new(tag);
    let pane = rig.tool.pane.clone();
    open_box(&rig, &pane, "", columns);
    let meta = rig.tool.dir.join("meta");
    prepare_launch(&rig, &rig.root.join("config"), &meta);
    let facts = edit_once(
        &read(&meta),
        "agent_bin.main=codex",
        "agent_bin.main=claude",
    )
    .replace("=tok-rig", &format!("={LAUNCH}"));
    let start = start_rows(&rig, "main", &pane);
    fs::write(&meta, format!("{facts}sweep_sec=0\n{start}")).expect("the facts of a Claude seat");
    declare_for(&rig, &pane, "done");
    let overlay = rig.root.join("orchestrator.config");
    Boxed {
        rig,
        pane,
        prefix: "",
        agent: "lead",
        overlay,
    }
}

impl Boxed {
    fn file(&self, name: &str) -> PathBuf {
        self.rig.root.join(format!("{}{name}", self.prefix))
    }

    fn received(&self) -> String {
        read(&self.file("received"))
    }

    fn enters(&self) -> usize {
        read(&self.file("enters")).lines().count()
    }

    /// From now on the box keeps its text when Enter comes.
    fn lose_enters(&self) {
        fs::write(self.file("control.swallow"), []).expect("SETUP: Enters are lost");
    }

    fn take_enters(&self) {
        fs::remove_file(self.file("control.swallow")).expect("SETUP: Enters arrive again");
    }

    fn screen(&self) -> String {
        self.rig.screen(&self.pane)
    }

    /// The instructions of the seat change: they carry `NEWER` now.
    fn instructions_change(&self) {
        let config = read(&self.overlay);
        if let Some((prompt, end)) = config.rsplit_once("\n\"\"\"") {
            fs::write(&self.overlay, format!("{prompt}\n{NEWER}\n\"\"\"{end}"))
                .expect("SETUP: a newer charter");
        } else {
            write_prompt(&self.overlay, NEWER);
        }
    }

    /// The saved texts that the pointers in the submitted turns name, in order.
    fn handed(&self) -> Vec<String> {
        let messages = self.rig.tool.dir.join("messages");
        self.received()
            .split(" B in your session dir: messages/")
            .skip(1)
            .filter_map(|tail| tail.split_once(" — "))
            .map(|(name, _)| read(&messages.join(name)))
            .collect()
    }

    /// The owner publishes a standing rule for the orchestrator.
    fn owner_writes_a_rule(&self) {
        let file = self.rig.root.join("orchestrator-rules.md");
        fs::write(file, "One short rule of the owner.\n").expect("SETUP: the owner's rule");
    }

    /// Wait for a whole frame that `met` accepts.
    fn drawn(&self, why: &str, met: impl Fn(&str) -> bool) {
        self.rig
            .wait(&self.pane, &format!("SETUP: {why}"), |screen| {
                screen.contains(FOOTER) && met(screen)
            });
    }

    /// Put `text` into the box, as if somebody had edited what stood there. It
    /// shows `mark`, which the box did not show before.
    fn redraw(&self, text: &str, mark: &str) {
        let [next, replace] = ["control.next", "control.replace"].map(|name| self.file(name));
        fs::write(&next, text).expect("SETUP: the edited text");
        fs::rename(next, &replace).expect("SETUP: publish the text whole");
        self.drawn("the edited text", |screen| {
            !replace.exists() && screen.contains(mark)
        });
    }

    /// The one receipt of a lost turn.
    fn receipt(&self) -> Value {
        let receipts = self.rows("paste-receipt");
        assert_eq!(receipts.len(), 1, "one receipt");
        receipts.into_iter().next().expect("the receipt")
    }

    /// Write each new text over the old one that the journal holds once.
    fn journal_reads(&self, edits: &[(&str, &str)]) {
        let journal = self.rig.tool.dir.join("events.jsonl");
        let json = |text: &str| Value::str(text).render();
        let changed = edits.iter().fold(read(&journal), |rows, (old, new)| {
            edit_once(&rows, &json(old), &json(new))
        });
        fs::write(&journal, changed).expect("SETUP: the receipt of another release");
    }

    /// The pointer names another release, in the box and in the receipt.
    fn pointer_of_another_release(&self, turn: Turn) {
        let receipt = self.receipt();
        let pointer = member(&receipt, "paste_pointer");
        let changed = by_another_release(turn, pointer);
        let digests = [pointer, changed.as_str()].map(|text| sha256_hex(text.as_bytes()));
        self.journal_reads(&[(pointer, &changed), (&digests[0], &digests[1])]);
        self.redraw(&changed, &another_release());
    }

    /// The saved text names another release, and the receipt knows its digest.
    fn body_of_another_release(&self, turn: Turn) {
        let receipt = self.receipt();
        let file = Path::new(member(&receipt, "body_file"));
        let saved = read(file);
        let changed = by_another_release(turn, &saved);
        let digests = [&saved, &changed].map(|text| sha256_hex(text.as_bytes()));
        self.journal_reads(&[(&digests[0], &digests[1])]);
        fs::write(file, changed).expect("SETUP: the saved text of another release");
    }

    fn rows(&self, action: &str) -> Vec<Value> {
        let own = |row: &Value| member(row, "action") == action;
        rows(&self.rig.tool.dir).into_iter().filter(own).collect()
    }

    /// How often ae has pressed Enter on a receipt of this session.
    fn attempts(&self) -> usize {
        let spent = |row: &&Value| member(row, "outcome") == "attempt";
        self.rows("resubmit").iter().filter(spent).count()
    }

    /// The turns `lead` received. Its own instructions are current, so each is a notice.
    fn notices(&self) -> usize {
        read(&self.rig.root.join("enters")).lines().count()
    }

    /// A helper of the session, run from the pane of `lead`.
    fn helper(&self, words: &[&str]) -> (Option<i32>, String, String) {
        let world = ManuallyDrop::new(World {
            root: self.rig.root.clone(),
            sock: self.rig.socket.clone(),
        });
        let scope = format!("@{}", self.rig.home);
        let argv = [&[scope.as_str()][..], words].concat();
        world.run(Some(&self.rig.tool.pane), &argv, &[])
    }

    /// `turn` reached the seat whole: one Enter after the first `enters`, and one
    /// pointer that names the saved text.
    fn assert_landed(&self, turn: Turn, enters: usize) {
        let (heading, received) = (turn.1, self.received());
        assert_eq!(
            self.enters(),
            enters + 1,
            "one more Enter for {heading}: {received:?}\n{}",
            self.screen()
        );
        assert_eq!(received.matches(heading).count(), 1, "{received:?}");
        let (name, _) = received
            .split("⟦ae:msg from watchdog⟧[-] LONG BODY ")
            .find(|pointer| pointer.contains(heading) && pointer.contains("read it"))
            .and_then(|pointer| pointer.split_once(" B in your session dir: messages/"))
            .and_then(|(_, tail)| tail.split_once(" — "))
            .unwrap_or_else(|| panic!("a pointer to the saved text, not {received:?}"));
        let saved = read(&self.rig.tool.dir.join("messages").join(name));
        assert!(saved.contains(heading), "{name}: {saved}");
    }

    /// What `ae list` says of this seat.
    fn listed(&self) -> String {
        let listed = command(&self.rig, &["list"]);
        listed
            .lines()
            .find(|line| line.split_whitespace().next() == Some(self.agent))
            .unwrap_or_else(|| panic!("the list shows {}: {listed}", self.agent))
            .to_owned()
    }

    /// The line of `ae brief` about the instructions of this seat. `ae list` says only
    /// that they are not proved.
    fn briefed(&self) -> Option<String> {
        let card = command(&self.rig, &["brief", &self.rig.home]);
        assert!(card.contains(self.agent), "the card shows the seat: {card}");
        let seat = format!(": {} ", self.agent);
        card.lines()
            .find(|line| line.starts_with("  instructions ") && line.contains(&seat))
            .map(str::to_owned)
    }

    /// What `ae list` and `ae brief` say of this seat when ae can resume its
    /// conversation. The records of the watchdog stay as they are.
    fn told_with_a_conversation(&self) -> (String, Option<String>) {
        let dir = &self.rig.tool.dir;
        let meta = dir.join("meta");
        let bare = read(&meta);
        let slot = if self.agent == "lead" {
            "main"
        } else {
            "worker.0"
        };
        let work = self.rig.root.canonicalize().expect("SETUP: its directory");
        let id = "22222222-3333-4444-8555-666666666666";
        let store = work.join("projects").join(ae::carry::project_key(&work));
        fs::create_dir_all(&store).expect("SETUP: its store");
        fs::write(store.join(format!("{id}.jsonl")), "{}\n").expect("SETUP: its conversation");
        fs::write(ae::run::started_marker(dir, slot), "").expect("SETUP: its start marker");
        let place = work.display().to_string();
        for (key, value) in [("config_home", place.as_str()), ("harness_session", id)] {
            ae::meta::rewrite(dir, &format!("{key}.{slot}"), Some(value))
                .expect("SETUP: a row of its conversation");
        }
        let told = (self.listed(), self.briefed());
        fs::write(&meta, bare).expect("SETUP: the records as they were");
        told
    }

    /// The way out that works: a refresh refuses while the box holds text, so a
    /// person clears the input box first.
    fn assert_way_out(&self) {
        let (listed, briefed) = self.told_with_a_conversation();
        assert!(
            listed.ends_with(" · instructions not proved"),
            "the list says only the short words: {listed}"
        );
        let line = briefed.expect("the brief names the instructions of the seat");
        let refresh = format!("ae refresh {} {}", self.rig.home, self.agent);
        let (first, _) = line
            .split_once(&refresh)
            .unwrap_or_else(|| panic!("the refresh that follows: {line}"));
        let first = first.to_lowercase();
        assert!(
            first.contains("clear") && first.contains("input box"),
            "clear the input box before the refresh: {line}"
        );
    }
}

/// A seat after the first attempt of the watchdog at one context turn. The
/// watchdog ends before the tmux server of its seat does.
struct Attempt {
    watchdog: OwnedChild,
    stepper: Stepper,
    seat: Boxed,
}

/// Let the watchdog paste `turn` into a Claude pane of `columns`. With `lost`
/// the box keeps the text at every Enter of that attempt.
fn attempted(turn: Turn, tag: &str, columns: usize, lost: bool) -> Attempt {
    let seat = if turn == INSTRUCTIONS {
        pair(tag, columns)
    } else {
        orchestrator(tag, columns)
    };
    if lost && turn != RULES {
        seat.lose_enters();
    }
    let (watchdog, mut stepper) = start_watchdog(&seat.rig, &seat.rig.root.join("config"));
    stepper.ready();
    if turn == RULES {
        // The charter goes first. Its turn must land before the rules get theirs.
        assert!(
            stepper
                .step_until(|| !seat.rows(CHARTER.0).is_empty())
                .is_some()
        );
        seat.assert_landed(CHARTER, 0);
        if lost {
            seat.lose_enters();
        }
        seat.owner_writes_a_rule();
    }
    let tried = stepper.step_until(|| !seat.rows(turn.0).is_empty());
    assert!(tried.is_some(), "SETUP: the watchdog tries {}", turn.0);
    Attempt {
        watchdog,
        stepper,
        seat,
    }
}

/// A recorded box: columns, height and hidden rows, the pasted text, and the rows
/// as they stand in the box.
type Shot = ([usize; 3], String, Vec<String>);

fn recorded() -> Vec<Shot> {
    let mut shots: Vec<Shot> = Vec::new();
    for line in include_str!("../fixtures/freebox/claude-2.1.358-boxes.txt").lines() {
        if let Some(head) = line.strip_prefix("@ ") {
            let mut numbers = head
                .split(['x', ' '])
                .map(|number| number.parse::<usize>().expect("a number of the recording"));
            let numbers = [(); 3].map(|()| numbers.next().expect("three numbers"));
            shots.push((numbers, String::new(), Vec::new()));
        } else if let Some(shot) = shots.last_mut() {
            match line.strip_prefix("| ") {
                Some(row) => shot.2.push(row.to_owned()),
                None => line.clone_into(&mut shot.1),
            }
        }
    }
    assert!(shots.len() > 10, "the recording is read");
    shots
}

/// The hidden rows that the box on `screen` counts, and the rows it shows.
fn drawn_box(screen: &str) -> (usize, Vec<String>) {
    let lines: Vec<&str> = screen.lines().collect();
    let mut rules = (0..lines.len())
        .rev()
        .filter(|&at| lines[at].starts_with('─'));
    let (Some(low), Some(top)) = (rules.next(), rules.next()) else {
        return (0, Vec::new());
    };
    let hidden = lines[top]
        .split_once("↑ ")
        .and_then(|(_, count)| count.split(' ').next())
        .and_then(|count| count.parse::<usize>().ok())
        .unwrap_or_default();
    let text = |line: &&str| {
        line.chars()
            .skip(2)
            .collect::<String>()
            .trim_end()
            .to_owned()
    };
    (hidden, lines[top + 1..low].iter().map(text).collect())
}

#[test]
fn the_fake_box_wraps_and_scrolls_like_the_recorded_client() {
    let rig = Rig::new("fbfake");
    let pane = rig.tool.pane.clone();
    open_box(&rig, &pane, "", WIDE);
    for ([columns, height, hidden], text, shown) in recorded() {
        rig.key(&pane, "C-u");
        resize(&rig, &pane, columns, height);
        paste(&rig, &pane, &text);
        let expected = (hidden, shown);
        rig.wait(
            &pane,
            &format!("{columns}x{height} must show {expected:?}"),
            |screen| drawn_box(screen) == expected,
        );
    }
}

#[test]
fn an_instructions_turn_lands_in_the_claude_pane_of_a_lead_pair() {
    for columns in PAIR_PANES {
        let tried = attempted(INSTRUCTIONS, &format!("fbi{columns}"), columns, false);
        tried.seat.assert_landed(INSTRUCTIONS, 0);
    }
}

#[test]
fn the_charter_and_the_rules_turn_land_in_a_claude_pane_of_the_same_size() {
    for columns in PAIR_PANES {
        let tried = attempted(RULES, &format!("fbo{columns}"), columns, false);
        tried.seat.assert_landed(RULES, 1);
    }
}

/// The first attempt lost its Enter. `resubmit` presses it, by the receipt.
fn resubmit_takes(turn: Turn, tag: &str) {
    let seat = attempted(turn, tag, WIDE, true).seat;
    let lost = seat.enters();
    assert_eq!(seat.rows("paste-receipt").len(), 1, "one receipt");
    seat.take_enters();
    let (code, said, why) = seat.helper(&["resubmit", seat.agent]);
    assert_eq!(code, Some(0), "{said}{why}");
    seat.assert_landed(turn, lost);
}

#[test]
fn resubmit_accepts_an_instructions_turn_whose_enter_was_lost() {
    resubmit_takes(INSTRUCTIONS, "fbri");
}

#[test]
fn resubmit_accepts_a_charter_turn_whose_enter_was_lost() {
    resubmit_takes(CHARTER, "fbrc");
}

#[test]
fn resubmit_accepts_a_rules_turn_whose_enter_was_lost() {
    resubmit_takes(RULES, "fbrr");
}

/// An upgrade came while the lost text stood in the box, so its pointer names
/// the release that pasted it. The saved text proves that name. A receipt whose
/// saved text names this release proves nothing.
fn resubmit_takes_another_release(turn: Turn, tag: &str) {
    let seat = attempted(turn, tag, WIDE, true).seat;
    let lost = seat.enters();
    seat.take_enters();
    seat.pointer_of_another_release(turn);
    let (code, said, why) = seat.helper(&["resubmit", seat.agent]);
    assert_eq!(code, Some(1), "no proof of that name: {said}{why}");
    assert_eq!(seat.enters(), lost, "no Enter");
    seat.body_of_another_release(turn);
    let (code, said, why) = seat.helper(&["resubmit", seat.agent]);
    assert_eq!(code, Some(0), "{said}{why}");
    seat.assert_landed(turn, lost);
}

#[test]
fn resubmit_accepts_an_instructions_turn_that_another_release_pasted() {
    resubmit_takes_another_release(INSTRUCTIONS, "fbui");
}

#[test]
fn resubmit_accepts_a_rules_turn_that_another_release_pasted() {
    resubmit_takes_another_release(RULES, "fbur");
}

/// The first attempt lost its Enter. The watchdog presses it once more, and no
/// later cycle sends anything again.
fn freed(turn: Turn, tag: &str) -> Attempt {
    let mut tried = attempted(turn, tag, WIDE, true);
    let lost = tried.seat.enters();
    tried.seat.take_enters();
    for _ in 0..2 {
        tried.stepper.steps(2);
        tried.seat.assert_landed(turn, lost);
        assert_eq!(tried.seat.attempts(), 1, "one attempt");
    }
    tried
}

#[test]
fn the_watchdog_frees_the_seat_of_a_charter_turn() {
    freed(CHARTER, "fbwc");
}

#[test]
fn a_freed_charter_turn_lets_the_next_rule_of_the_owner_through() {
    // No rule goes to a seat whose charter ae takes for an older one.
    let mut tried = freed(CHARTER, "fbwo");
    let enters = tried.seat.enters();
    tried.seat.owner_writes_a_rule();
    tried.stepper.steps(3);
    tried.seat.assert_landed(RULES, enters);
}

#[test]
fn a_charter_turn_that_another_release_pasted_is_freed_and_counts_as_landed() {
    let Attempt {
        watchdog,
        stepper,
        seat,
    } = attempted(CHARTER, "fbuc", WIDE, true);
    // An upgrade starts the watchdog again. The seat runs on, and so does its box.
    drop(stepper);
    drop(watchdog);
    let lost = seat.enters();
    seat.take_enters();
    seat.body_of_another_release(CHARTER);
    seat.pointer_of_another_release(CHARTER);
    let config = seat.rig.root.join("config");
    let (_watchdog, mut stepper) =
        start_watchdog_on_channel(&seat.rig, &config, "freebox-upgraded");
    stepper.ready();
    let pressed = stepper.step_until(|| seat.enters() > lost);
    assert!(pressed.is_some(), "one more Enter:\n{}", seat.screen());
    seat.assert_landed(CHARTER, lost);
    // No rule goes to a seat whose charter ae takes for an older one.
    seat.owner_writes_a_rule();
    stepper.steps(3);
    seat.assert_landed(RULES, lost + 1);
    assert_eq!(seat.attempts(), 1, "one attempt");
}

#[test]
fn the_watchdog_frees_the_seat_of_a_rules_turn() {
    freed(RULES, "fbwr");
}

#[test]
fn the_watchdog_frees_the_seat_of_an_instructions_turn_once_per_block() {
    let mut tried = freed(INSTRUCTIONS, "fbwi");
    let seat = &tried.seat;
    assert!(seat.notices() <= 1, "at most one notice for one block");
    // New instructions are a new paste, and its block gets an Enter of its own.
    seat.instructions_change();
    seat.lose_enters();
    let second = || {
        let own = |row: &&Value| member(row, "target") == seat.agent;
        seat.rows(INSTRUCTIONS.0).iter().filter(own).count() == 2
    };
    assert!(tried.stepper.step_until(second).is_some());
    let lost = seat.enters();
    seat.take_enters();
    tried.stepper.steps(2);
    assert_eq!(
        seat.enters(),
        lost + 1,
        "one more Enter:\n{}",
        seat.screen()
    );
    assert_eq!(seat.received().matches(INSTRUCTIONS.1).count(), 2);
    assert_eq!(seat.attempts(), 2, "one attempt per block");
}

/// The instructions change while the lost text still stands in the box. The old
/// text gets its one Enter, and nobody takes it for the new instructions.
fn newest_arrives(turn: Turn, tag: &str) {
    let mut tried = attempted(turn, tag, WIDE, true);
    let seat = &tried.seat;
    let lost = seat.enters();
    seat.instructions_change();
    seat.take_enters();
    tried.stepper.steps(5);
    let newer: Vec<bool> = seat
        .handed()
        .iter()
        .map(|text| text.contains(NEWER))
        .collect();
    assert_eq!(
        newer,
        [false, true],
        "the old text, then the new one:\n{}",
        seat.screen()
    );
    assert_eq!(seat.enters(), lost + 2, "one Enter for each");
}

#[test]
fn instructions_that_changed_while_the_box_was_blocked_arrive() {
    newest_arrives(INSTRUCTIONS, "fbni");
}

#[test]
fn a_charter_that_changed_while_the_box_was_blocked_arrives() {
    newest_arrives(CHARTER, "fbnc");
}

#[test]
fn a_second_lost_enter_is_the_last_one_and_the_lead_hears_of_it_once() {
    let Attempt {
        watchdog,
        mut stepper,
        seat,
    } = attempted(INSTRUCTIONS, "fblost", WIDE, true);
    let lost = seat.enters();
    assert_eq!(
        seat.notices(),
        0,
        "the watchdog looks at the box itself before it tells the lead"
    );
    let settled = |when: &str| {
        assert_eq!(seat.enters(), lost + 1, "{when}: one Enter of the watchdog");
        assert_eq!(seat.attempts(), 1, "{when}: one attempt");
        assert_eq!(seat.notices(), 1, "{when}: one notice");
    };
    stepper.steps(3);
    settled("after three cycles");
    let told = read(&seat.rig.root.join("received"));
    assert!(
        told.contains(seat.agent),
        "the notice names the seat: {told:?}"
    );
    seat.assert_way_out();
    drop(stepper);
    drop(watchdog);
    let config = seat.rig.root.join("config");
    let (_watchdog, mut stepper) =
        start_watchdog_on_channel(&seat.rig, &config, "freebox-restarted");
    stepper.ready();
    stepper.steps(2);
    settled("after a restart");
}

/// The first attempt lost its Enter and then `change` came. An Enter would
/// submit now, so ae presses none, leaves the box and tells the lead once.
fn left_alone(tag: &str, change: impl FnOnce(&Boxed)) {
    let mut tried = attempted(INSTRUCTIONS, tag, WIDE, true);
    let seat = &tried.seat;
    let lost = seat.enters();
    seat.take_enters();
    change(seat);
    let screen = seat.screen();
    tried.stepper.steps(3);
    assert_eq!(seat.enters(), lost, "no Enter:\n{}", seat.screen());
    assert_eq!(seat.screen(), screen, "the box stays as it is");
    assert_eq!(seat.attempts(), 0, "nothing was tried");
    assert_eq!(seat.notices(), 1, "one notice");
}

#[test]
fn a_box_with_the_word_of_a_person_gets_no_enter() {
    left_alone("fbword", |seat| {
        seat.rig.raw(&seat.pane, " and my own words");
        // The box wraps where the length of the version puts it.
        seat.drawn("the typed words", |screen| {
            screen
                .split_whitespace()
                .collect::<String>()
                .contains("myownwords")
        });
    });
}

#[test]
fn a_box_with_one_changed_letter_gets_no_enter() {
    left_alone("fbrow", |seat| {
        let pasted = read(&seat.file("control.pasted"));
        let edited = edit_once(&pasted, "LONG BODY", "LONG BODE");
        seat.redraw(&edited, "LONG BODE");
    });
}

#[test]
fn a_box_with_another_text_gets_no_enter() {
    left_alone("fbother", |seat| {
        seat.redraw("Look at the failing job first.", "failing job");
    });
}

#[test]
fn a_scrolled_box_gets_no_enter() {
    left_alone("fbscroll", |seat| {
        resize(&seat.rig, &seat.pane, 40, 13);
        seat.drawn("a box that hides rows", |screen| drawn_box(screen).0 > 0);
    });
}

#[test]
fn an_old_box_without_a_receipt_stays_and_the_brief_names_the_way_out() {
    let seat = pair("fbold", WIDE);
    let old = format!(
        "⟦ae:msg from watchdog⟧[-] LONG BODY 25807 B in your session dir: messages/context-1798436250-{LAUNCH}.instructions-update.2ab5d8.txt — INSTRUCTIONS UPDATE (ae 2026.12.137): read it fully; it replaces your session instructions ⟧-⟧"
    );
    paste(&seat.rig, &seat.pane, &old);
    seat.drawn("the old text", |screen| screen.contains("⟧-⟧"));
    let screen = seat.screen();
    let config = seat.rig.root.join("config");
    let (_watchdog, mut stepper) = start_watchdog(&seat.rig, &config);
    stepper.ready();
    stepper.steps(2);
    assert_eq!(seat.enters(), 0, "no Enter:\n{}", seat.screen());
    assert_eq!(seat.screen(), screen, "the box stays as it is");
    seat.assert_way_out();
    // The way out works: the empty box gets the owed turn, and the advice ends.
    seat.rig.key(&seat.pane, "C-u");
    seat.drawn("an empty box", |screen| !screen.contains("⟧-⟧"));
    stepper.steps(2);
    seat.assert_landed(INSTRUCTIONS, 0);
    for line in [Some(seat.listed()), seat.briefed()].into_iter().flatten() {
        let line = line.to_lowercase();
        assert!(!line.contains("clear"), "nothing is left to clear: {line}");
    }
}
