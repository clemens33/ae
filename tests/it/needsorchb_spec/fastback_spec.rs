//! Acceptance of fastback, part A: an unread reply to a relay starts an idle orchestrator at the next
//! look of the watchdog, and not at its next sweep.
//!
//! ORACLE: the ruling on `hunt180` row 2, where the owner waited 289 and 256 seconds for an answer
//! that was already there.
//!
//! * Only a reply that is newly unread makes a turn early. A report with `send ae/orchestrator`, a
//!   closed relay and a reply that was read keep the ordinary spacing.
//! * A running turn, a declared `working`, an open question and text in the input box hold it.
//! * At most one early turn in 60 seconds. Only an early turn starts that time. A reply that comes
//!   meanwhile goes into the next turn that is due, also after a restart of the watchdog.
//! * The same unread reply never makes a second turn.
//!
//! Real watchdog, one cycle for each signal, real `relay`, `reply` and `state`, real panes with a fake
//! client. The sweep of this orchestrator is 900 seconds, so within a cell no ordinary turn is due.
//! No cell sleeps: between two watchdogs the seconds of the checkpoint are moved. They are found by
//! their value, so the name of a new one is free.

use super::*;

const SEAT: &str = "peer-r:lead";
/// The ruling: at most one early turn in this time.
const HOLD: i64 = 60;
const PAST_HOLD: i64 = HOLD + 1;

struct Desk {
    fx: Fixture,
    peer: Seat,
}

impl Desk {
    fn new(tag: &str) -> Self {
        let fx = Fixture::new(tag);
        let peer = fx.add_modelled_peer("peer-r", "lead", "peer-");
        let busy = ("working", None, "its own work");
        fx.state_row(&peer, ("peer-r", "main", "lead"), -120, busy);
        Self { fx, peer }
    }

    fn rows(dir: &Path) -> Vec<Event> {
        let journal = fs::read_to_string(dir.join("events.jsonl")).expect("a journal");
        let rows = journal.lines().map(Event::parse_line);
        rows.map(|row| row.expect("a journal row")).collect()
    }

    /// The orchestrator passes a task to the peer. Returns the id of the relay.
    fn relays(&self) -> String {
        let tail = [SEAT, "--interim-ruling", "--task", "Reply with status."];
        let out = self.fx.run_as_orch(ae::cli::RELAY, &tail);
        assert_eq!(out.0, Some(0), "SETUP: relay: {}", words(&out));
        let mut asks = Self::rows(&self.peer.dir).into_iter().rev();
        let ask = asks.find(|row| row.action == "ask");
        let id = ask.and_then(|row| row.reference);
        id.expect("SETUP: the id of the relay")
    }

    fn replies(&self, id: &str, text: &str) {
        let dir = self.peer.dir.to_string_lossy().into_owned();
        let argv = [ae::cli::REPLY, &dir, id, text];
        let out = self.fx.world().run(Some(&self.peer.pane), &argv, RELAY_ENV);
        assert_eq!(out.0, Some(0), "SETUP: reply: {}", words(&out));
    }

    /// A relay that the peer has answered.
    fn answered(&self) -> String {
        let id = self.relays();
        self.replies(&id, "Done.");
        id
    }

    fn declares(&self, state: &str) {
        let tail = [state, "the orchestrator says so"];
        let out = self.fx.run_as_orch(ae::cli::STATE, &tail);
        assert_eq!(out.0, Some(0), "SETUP: state: {}", words(&out));
    }

    /// The orchestrator is done for the first time. The watchdog then hands over its instructions in
    /// one turn. Returns the receipt after that turn.
    fn rests(&self, steps: &mut Stepper) -> String {
        self.declares("done");
        steps.steps(3);
        let receipt = self.fx.receipt();
        let turns = receipt.matches(CHARTER_HEAD).count();
        assert_eq!(turns, 1, "SETUP: the instructions, once: {receipt}");
        receipt
    }

    /// Each recent second of the checkpoint becomes `age` seconds old. No watchdog runs now. Returns
    /// the new second.
    fn moves_clock(&self, age: i64) -> i64 {
        let second = Timestamp::now().epoch() - age;
        self.edits_clock(|_| second);
        second
    }

    /// Each recent second of the checkpoint goes `by` seconds back, so their distances stay.
    fn shifts_clock(&self, by: i64) {
        self.edits_clock(|at| at - by);
    }

    fn edits_clock(&self, edit: impl Fn(i64) -> i64) {
        let Value::Obj(mut fields) = self.fx.checkpoint() else {
            panic!("SETUP: the checkpoint is an object");
        };
        let now = Timestamp::now().epoch();
        let mut moved = 0;
        for (_, value) in &mut fields {
            if let Value::Num(at) = value
                && at.abs_diff(now) < 600
            {
                *at = edit(*at);
                moved += 1;
            }
        }
        assert!(moved >= 2, "SETUP: the seconds of a delivery: {fields:?}");
        let path = self.fx.rig.tool.dir.join(ae::monitor::STATE_NAME);
        fs::write(path, Value::Obj(fields).render()).expect("SETUP: the moved checkpoint");
    }

    fn refusals(&self) -> usize {
        let rows = Self::rows(&self.fx.rig.tool.dir);
        let refused = |row: &&Event| row.actor == "watchdog" && row.action == "delivery-abandoned";
        rows.iter().filter(refused).count()
    }

    fn enters(&self) -> usize {
        let log = fs::read_to_string(self.fx.rig.root.join("enters")).expect("the Enter log");
        log.lines().count()
    }

    #[track_caller]
    fn silent(&self, before: &str, why: &str) {
        assert_eq!(self.fx.receipt(), before, "{why}");
    }

    /// No turn came in the hold of an early turn that was not before the second `early`.
    #[track_caller]
    fn held(&self, early: i64, before: &str, why: &str) {
        let spent = Timestamp::now().epoch() - early;
        assert!(
            spent < HOLD,
            "SETUP: this host was too slow for the hold: {spent} s"
        );
        self.silent(before, why);
    }

    /// Exactly one turn came after `before`. It names each of `ids` as an unread reply, and no other.
    #[track_caller]
    fn woke(&self, before: &str, ids: &[&str]) -> String {
        let after = self.fx.receipt();
        assert_ne!(after, before, "no turn for the unread reply {ids:?}");
        let turn = added_turn(before, &after);
        names(&turn, ids);
        after
    }
}

#[track_caller]
fn names(turn: &str, ids: &[&str]) {
    assert_eq!(
        turn.matches(OVERVIEW_TRAILER).count(),
        1,
        "one turn: {turn}"
    );
    let block = change_block(turn);
    for id in ids {
        let line = format!("relay {id} reply unread: run relay --status {id}");
        assert!(block.lines().any(|row| row == line), "{line:?}: {turn}");
    }
    let named = block.matches(" reply unread: ").count();
    assert_eq!(named, ids.len(), "only the new replies: {turn}");
}

/// RED on 34211a87b at the first `woke`: the reply waits for the sweep.
///
/// Kills: a turn for the relay itself, a second turn for a reply that stays unread (also after a
/// restart and past the 60 seconds), and a reply that can wake only once for each relay.
#[test]
fn fastback_a_reply_wakes_the_idle_orchestrator_once_at_the_next_look() {
    let desk = Desk::new("fb-once");
    let (wd, mut steps) = desk.fx.start("fb-once-a");
    let first = desk.rests(&mut steps);
    let id = desk.relays();
    desk.declares("done");
    steps.step();
    desk.silent(&first, "a relay without a reply wakes nobody");

    desk.replies(&id, "Done.");
    steps.step();
    let woken = desk.woke(&first, &[&id]);
    desk.declares("done");
    steps.steps(2);
    desk.silent(&woken, "a turn that read nothing is not woken again");
    drop(wd);
    drop(steps);

    desk.moves_clock(PAST_HOLD);
    let (_wd, mut steps) = desk.fx.start("fb-once-b");
    steps.step();
    desk.silent(&woken, "a fresh watchdog does not tell it again");
    desk.replies(&id, "One more fact.");
    steps.step();
    desk.woke(&woken, &[&id]);
}

/// RED on 34211a87b at the first `woke`.
///
/// Kills: one turn for each reply, no hold, a hold of 40 seconds or less, a hold that a restart
/// forgets, and a reply that is lost when it came in the hold. The first overview is never
/// acknowledged here: that holds nothing.
#[test]
fn fastback_replies_share_one_turn_and_the_next_early_turn_waits_sixty_seconds() {
    let desk = Desk::new("fb-batch");
    let (wd, mut steps) = desk.fx.start("fb-batch-a");
    let first = desk.fx.receipt();
    let [one, two] = [desk.answered(), desk.answered()];
    let early = Timestamp::now().epoch();
    steps.step();
    let batch = desk.woke(&first, &[&one, &two]);

    let late = desk.answered();
    steps.step();
    desk.held(early, &batch, "the second early turn comes too soon");
    drop(wd);
    drop(steps);

    let early = desk.moves_clock(40);
    let (wd, steps) = desk.fx.start("fb-batch-b");
    desk.held(
        early,
        &batch,
        "neither 40 seconds nor a restart end the hold",
    );
    drop(wd);
    drop(steps);

    desk.moves_clock(PAST_HOLD);
    let (_wd, mut steps) = desk.fx.start("fb-batch-c");
    let after = desk.woke(&batch, &[&late]);
    steps.step();
    desk.silent(&after, "each reply is told once");
}

/// RED on 34211a87b at the first `woke`.
///
/// Kills: a hold that also stops a turn that is due for its own reason, a reply of the hold that is
/// told with that turn and then again, and a hold that ends or starts again with that turn.
#[test]
fn fastback_a_reply_in_the_hold_rides_the_next_turn_that_is_due() {
    let desk = Desk::new("fb-ride");
    let need = desk.fx.add_peer("peer-n", "lead", "layout=vertical\n");
    let (wd, mut steps) = desk.fx.start("fb-ride-a");
    let first = desk.fx.receipt();
    let one = desk.answered();
    steps.step();
    let woken = desk.woke(&first, &[&one]);
    drop(wd);
    drop(steps);

    let early = desk.moves_clock(20);
    let (wd, mut steps) = desk.fx.start("fb-ride-b");
    let two = desk.answered();
    let question = ("waiting-user", None, "Which window?");
    desk.fx
        .state_row(&need, ("peer-n", "main", "lead"), -5, question);
    steps.step();
    let ridden = desk.woke(&woken, &[&two]);
    assert!(
        added_turn(&woken, &ridden).contains("peer-n:lead entered waiting-user"),
        "SETUP: the need made this turn due: {ridden}"
    );
    let three = desk.answered();
    steps.step();
    desk.held(early, &ridden, "the turn of the need ends no hold");
    drop(wd);
    drop(steps);

    // The early turn is now past its hold. The turn of the need came at least 20 seconds later.
    desk.shifts_clock(PAST_HOLD - 20);
    let (_wd, _steps) = desk.fx.start("fb-ride-c");
    desk.woke(&ridden, &[&three]);
}

/// RED on 34211a87b at the second `woke`.
///
/// Kills: a hold that an ordinary turn starts, also one that carried a reply.
#[test]
fn fastback_an_ordinary_turn_with_a_reply_starts_no_hold() {
    let desk = Desk::new("fb-plain");
    let (wd, steps) = desk.fx.start("fb-plain-a");
    let first = desk.fx.receipt();
    drop(wd);
    drop(steps);

    let one = desk.answered();
    desk.fx.age_overview_spacing();
    let (_wd, mut steps) = desk.fx.start("fb-plain-b");
    let plain = desk.woke(&first, &[&one]);
    let two = desk.answered();
    steps.step();
    desk.woke(&plain, &[&two]);
}

/// RED on 34211a87b at `woke`.
///
/// Kills: a hold that starts with the continuation after a reseat. That turn names no change, so the
/// reply has not been told and gets its own turn at the next look.
#[test]
fn fastback_a_reseat_continuation_takes_no_early_turn_from_the_reply() {
    let desk = Desk::new("fb-seat");
    let (wd, steps) = desk.fx.start("fb-seat-a");
    let first = desk.fx.receipt();
    let id = desk.answered();
    drop(wd);
    drop(steps);

    desk.fx
        .owe_reseat_continuation("44444444-4444-4444-8444-444444444444");
    let (_wd, mut steps) = desk.fx.start("fb-seat-b");
    let moved = desk.fx.receipt();
    let turn = added_turn(&first, &moved);
    assert!(turn.contains(CONTINUATION_MARKER), "SETUP: {turn}");
    assert!(
        !turn.contains(PULSE_TAG),
        "SETUP: it names no change: {turn}"
    );
    steps.steps(2);
    desk.woke(&moved, &[&id]);
}

/// RED on 34211a87b at `woke`: everything before it is the present behaviour and has to stay.
///
/// Kills: an early turn for a report, for a closed relay, or for a reply that `relay --status` read.
#[test]
fn fastback_only_an_unread_reply_is_early_and_the_rest_rides_along() {
    const REPORT: &str = "report-20261121T084012Z-00000071";
    let desk = Desk::new("fb-only");
    let (_wd, mut steps) = desk.fx.start("fb-only");
    let first = desk.fx.receipt();

    let (ts, uuid) = (Timestamp::from_epoch(desk.fx.now - 5), uuid_of("peer-r"));
    let report = format!(
        r#"{{"ts":"{ts}","actor":"lead","actor_slot":"main","actor_session":"peer-r","actor_session_id":"{uuid}","actor_launch_id":"tok-peer-r","action":"send","ref":"{REPORT}","target":"ae/orchestrator","summary":"a report"}}"#
    );
    assert!(Event::parse_line(&report).is_ok(), "SETUP: {report}");
    let mut journal = fs::OpenOptions::new()
        .append(true)
        .open(desk.peer.dir.join("events.jsonl"))
        .expect("SETUP: the journal of the peer");
    writeln!(journal, "{report}").expect("SETUP: the report");
    steps.step();
    desk.silent(&first, "a report keeps the ordinary spacing");

    let closed = desk.relays();
    ae::console::submit::close_owned(&desk.peer.dir, "peer-r", Some(&closed), || Ok(()))
        .expect("SETUP: the owner closes the relay");
    steps.step();
    desk.silent(&first, "a closed relay keeps the ordinary spacing");

    let read = desk.answered();
    let status = desk.fx.run_as_orch(ae::cli::RELAY, &["--status", &read]);
    assert_eq!(status.0, Some(0), "SETUP: status: {}", words(&status));
    steps.step();
    desk.silent(&first, "a reply that was read wakes nobody");

    let id = desk.answered();
    steps.step();
    let turn = added_turn(&first, &desk.woke(&first, &[&id]));
    for other in [
        format!("peer-r:lead reported {REPORT}: run ae brief peer-r"),
        format!("relay {closed} closed cancelled unread: run relay --status {closed}"),
    ] {
        assert!(
            change_block(&turn).lines().any(|row| row == other),
            "{other:?} rides along: {turn}"
        );
    }
}

/// RED on 34211a87b at `woke`.
///
/// Kills: an early turn into the work of the orchestrator, and a reply that is lost in the hold.
#[test]
fn fastback_declared_work_holds_the_reply_until_it_ends() {
    let desk = Desk::new("fb-work");
    let (_wd, mut steps) = desk.fx.start("fb-work");
    let first = desk.rests(&mut steps);
    let id = desk.relays();
    desk.declares("working");
    desk.replies(&id, "Done.");
    steps.steps(2);
    desk.silent(&first, "no turn while the orchestrator works");
    desk.declares("done");
    steps.step();
    desk.woke(&first, &[&id]);
}

/// RED on 34211a87b at `woke`.
///
/// Kills: an early turn into a running turn, where the client would queue it.
#[test]
fn fastback_a_running_turn_holds_the_reply_until_its_end() {
    let desk = Desk::new("fb-turn");
    let rig = &desk.fx.rig;
    let (_wd, mut steps) = desk.fx.start("fb-turn");
    let first = desk.fx.receipt();
    let id = desk.relays();
    let busy = rig.root.join("control.busy");
    let shows = |state: HarnessState| {
        rig.key(&rig.tool.pane, "C-u");
        rig.wait(&rig.tool.pane, "the state of the turn", |screen| {
            screen.contains("Ask Codex to do anything")
                && ae::harness_state::classify(screen, ae::tool::ToolKind::Codex) == state
        });
    };
    fs::write(&busy, []).expect("SETUP: a turn starts");
    shows(HarnessState::Busy);
    desk.replies(&id, "Done.");
    let enters = desk.enters();
    steps.steps(2);
    desk.silent(&first, "no turn into a running turn");
    assert_eq!(desk.enters(), enters, "no key into a running turn");
    fs::remove_file(&busy).expect("SETUP: the turn ends");
    shows(HarnessState::Idle);
    steps.step();
    desk.woke(&first, &[&id]);
}

/// RED on 34211a87b at the last check: the seat is free again and the reply still waits.
///
/// Kills: an early turn into an open question of the client, which an Enter would answer.
#[test]
fn fastback_an_open_question_holds_the_reply_until_it_is_answered() {
    let desk = Desk::new("fb-ask");
    let (fx, rig) = (&desk.fx, &desk.fx.rig);
    let config = rig.root.join("config");
    let old = fs::read_to_string(&config).expect("SETUP: the config");
    fs::write(&config, format!("{old}auto_trust = off\n")).expect("SETUP: no automatic answer");
    let (_wd, mut steps) = fx.start("fb-ask");
    let id = desk.relays();

    let frame = include_str!("../../fixtures/codex-trust/codex-trust-modal-80x24.txt");
    let [control, received, enters] =
        ["ask-modal", "ask-received", "ask-enters"].map(|name| rig.root.join(name));
    fs::write(&control, frame).expect("SETUP: the question");
    let command = format!(
        "exec perl {} {} {} 600 codex 0 resubmit-frame {}",
        rig.root.join("faketui-stock.pl").display(),
        received.display(),
        enters.display(),
        control.display()
    );
    rig.tmux(&["respawn-pane", "-k", "-t", &rig.tool.pane, &command]);
    rig.wait(&rig.tool.pane, "the question is visible", |screen| {
        ae::watchdog::human_prompt_class(screen, "codex").is_some()
    });
    desk.replies(&id, "Done.");
    steps.steps(2);
    for log in [&received, &enters] {
        let typed = fs::read_to_string(log).unwrap_or_default();
        assert!(typed.is_empty(), "no key into a question: {typed:?}");
    }

    turn_fixture_on(rig, &rig.tool.pane, "after-", FOOTER, HarnessState::Idle);
    steps.steps(2);
    let turn = fs::read_to_string(rig.root.join("after-received")).expect("the turns");
    assert!(!turn.is_empty(), "no turn for the unread reply {id}");
    names(&turn, &[&id]);
}

/// RED on 34211a87b at the count of the refusals: no early turn is tried there.
///
/// Kills: a submitted draft, an attempt at each look while the text stands, an early turn while the
/// refused one is open, also after the box is free, and a reply that counts as told although its turn
/// was refused. The sweep tells it once.
#[test]
fn fastback_text_in_the_box_stays_and_the_sweep_tells_the_reply_later() {
    const DRAFT: &str = "owner draft stays";
    let desk = Desk::new("fb-draft");
    let (fx, rig) = (&desk.fx, &desk.fx.rig);
    let (wd, mut steps) = fx.start_with_env("fb-draft-a", FAST_ENV);
    let first = fx.receipt();
    let id = desk.relays();
    rig.raw(&rig.tool.pane, DRAFT);
    rig.wait(&rig.tool.pane, "the draft", |screen| screen.contains(DRAFT));
    let enters = desk.enters();
    desk.replies(&id, "Done.");
    steps.steps(3);
    desk.silent(&first, "no turn while text stands in the box");
    assert_eq!(desk.enters(), enters, "nobody submits the draft");
    assert!(
        rig.screen(&rig.tool.pane).contains(DRAFT),
        "the draft stays"
    );
    assert_eq!(desk.refusals(), 1, "one attempt and then the sweep");

    rig.key(&rig.tool.pane, "C-u");
    rig.wait(&rig.tool.pane, "the empty box", |screen| {
        screen.contains("Ask Codex to do anything")
    });
    steps.step();
    desk.silent(&first, "the refused turn keeps the ordinary spacing");
    assert_eq!(desk.refusals(), 1, "no second attempt before the sweep");
    drop(wd);
    drop(steps);

    fx.age_overview_spacing();
    let (_wd, mut steps) = fx.start("fb-draft-b");
    let told = desk.woke(&first, &[&id]);
    steps.step();
    desk.silent(&told, "told once");
}
