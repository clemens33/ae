//! Frozen acceptance of the orchestrator watch: the watchdog of any other session
//! asks a silent orchestrator for a sign of life and restarts it when it stays
//! silent, stands blocked, lost its tool or crashed.
//!
//! The first half judges the pure decision minute by minute over journal rows in
//! the shapes ae writes. The second half runs the public binary on a private tmux
//! server with the fixture of the peer restart, whose shim and file ages stand in
//! for the hours; neither supplies a verdict.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "acceptance owns its private state, shell and tmux effects"
)]

use super::app_writer_spec::Rig;
use super::cli::{OwnedChild, ae};
use super::peerrestart_spec::{
    OLD, QUESTION, ROLE, SHELL, SHELL_ROW, TURN, age_files, age_start, arm, break_store, codex,
    conversation, conversation_of, facts, hold_lifecycle, journal, live, opened, plain, private,
    restart, role_dir, role_pane, row, rows, run, said, screen, shim, shows, signal, stop_role,
    summary, tool_lives, tool_pid, waits_at_the_lock,
};
use super::relay_chat_spec::{Out, wait_for, words};
use super::watchdog_step::Stepper;
use ae::autoupgrade::Policy;
use ae::deliver::region::{Occupancy, occupancy};
use ae::dialog::frame_hash;
use ae::events::Event;
use ae::harness_state::{HarnessState, classify};
use ae::orchestrator::idle::{
    ACTOR, Cause, DELIVERED, Due, Facts, NEW_CONVERSATION, NO_RESUME, Pane, QUESTION_ACTION,
    QUESTION_RESULT_ACTION, REFUSED, Session, Step, Watch, decide, limit_reset, policy,
};
use ae::time::Timestamp;
use ae::tool::{InputModel, ToolKind};
use ae::watchdog::{LimitStanding, human_prompt_class, limit_notice, limit_standing};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const UUID: &str = "57312825-3a2c-42df-bd5a-d48f53ee729f";
const OTHER: &str = "0642abb5-088d-420f-a0c9-d07fc1dbeeb0";
const ORDER: &str = "orchestrator-restart";
const RESULT: &str = "orchestrator-restart-result";
/// A real frame of the tool at its usage limit, with the reset it names.
const LIMIT: &str =
    include_str!("../fixtures/claude-limit-menu/claude-limit-after-answer-2026-12-21-100col.txt");
/// The same with the limit's own row above the box.
const LIMIT_ROW: &str = include_str!("../fixtures/harness-state/claude-limit-echo-2.1.317.txt");
/// A question of the vendor after a resume, under a limit row of long ago.
const LIMIT_ROW_AND_QUESTION: &str =
    include_str!("../fixtures/claude-copy-session/claude-2.1.358-resume-99col.txt");
/// Codex names its reset with a date, wrapped onto the next row.
const CODEX_LIMIT: &str = "\
■ You\u{2019}ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to purchase more
credits or try again at Sep 26th, 2026 10:11 AM.


› Ask Codex to do anything

  gpt-6-astra medium · ~/projects/ae · main · Context 51% used";
/// A turn runs and a second message waits: the box is not empty.
const QUEUED: &str = include_str!("../fixtures/claude-composer/claude-queued-busy-2.1.330.esc");
/// The last turn is done and the person left text in the box.
const DRAFT: &str = include_str!("../fixtures/dialoganswer-false-stuck/draft-clearhint-above.txt");
/// A dialog that no reader knows. Its selected row starts like the input box and it
/// lies between two rules.
const UNKNOWN_DIALOG: &str = "\
❯ Reply with the word ok.

⏺ ok

────────────────────────────────────────────────────────────────────────────────
  This conversation was copied from another account

❯ 1. Resume the copy
  2. Start a new conversation
  3. Exit
────────────────────────────────────────────────────────────────────────────────
  ↑/↓ to choose · enter to continue";
/// The vendor of Codex makes the request wait: a menu of fixed text.
const SERVICE_WAIT: &str =
    include_str!("../fixtures/harness-state/codex-service-wait-0.170.0-80w.txt");
/// Codex waits for a turn.
const CODEX_IDLE: &str = include_str!("../fixtures/codex-composer/codex-idle-0.174.0-80x30.esc");
/// Minute zero of every world.
const ZERO: i64 = 1_766_700_000;

fn at(minute: i64) -> Timestamp {
    Timestamp::from_epoch(ZERO + minute * 60)
}

/// One journal row; `more` is the rest of its members.
fn event(minute: i64, actor: &str, action: &str, more: &str) -> Event {
    let line = format!(
        "{{\"ts\":\"{}\",\"actor\":\"{actor}\",\"action\":\"{action}\"{more},\"schema_version\":1}}",
        at(minute)
    );
    Event::parse_line(&line).expect("a readable row")
}

/// The orchestrator as one watchdog sees it, a minute at a time.
struct World {
    rows: Vec<Event>,
    /// The wall clock, in minutes.
    minute: i64,
    /// The minutes the machine was awake.
    awake: u64,
    created: i64,
    starts: u32,
    pane_id: u32,
    /// The pane, or `None` for a session that does not run.
    pane: Option<Pane>,
    /// The pane works and its frame changes every minute.
    changing: bool,
    /// The newest question or order.
    basis: String,
    /// The tool accepts a question.
    delivers: bool,
    /// The conversation that a restart resumes.
    conversation: String,
    watch: Watch,
}

impl World {
    /// Started by a person in minute zero, and idle.
    fn new() -> Self {
        let mut world = Self {
            rows: Vec::new(),
            minute: 0,
            awake: 0,
            created: 0,
            starts: 1,
            pane_id: 5,
            pane: Some(Pane::Idle),
            changing: false,
            basis: "-".to_owned(),
            delivers: true,
            conversation: "old".to_owned(),
            watch: Watch::default(),
        };
        world.session_start("human", "start:1");
        world
    }

    fn shows(pane: Pane) -> Self {
        let mut world = Self::new();
        world.pane = Some(pane);
        world
    }

    fn add(&mut self, actor: &str, action: &str, more: &str) {
        self.rows.push(event(self.minute, actor, action, more));
    }

    fn session_start(&mut self, actor: &str, reference: &str) {
        self.add(
            actor,
            "session-start",
            &format!(
                r#","target":"orchestrator","ref":"{reference}","target_session":"orchestrator","target_session_id":"{UUID}""#
            ),
        );
    }

    /// A row the main seat writes with its state helper.
    fn life(&mut self) {
        self.add("orchestrator", "state", r#","ref":"working""#);
    }

    /// The owner asks the orchestrator something.
    fn owner_asks(&mut self) {
        self.add(
            "console:local",
            "ask",
            &format!(
                r#","target":"orchestrator","ref":"ae-ask-{}","actor_session":"orchestrator","target_slot":"main","target_session":"orchestrator","target_session_id":"{UUID}","summary":"How far is it?""#,
                self.minute
            ),
        );
    }

    fn start(&self) -> String {
        format!(
            "4242:{ZERO}:${}:{}:%{}",
            self.starts,
            ZERO + self.created * 60,
            self.pane_id
        )
    }

    /// One look now. A due step names the row and the start it was judged on.
    fn look(&mut self) -> Option<Due> {
        let start = self.start();
        let pane = if self.changing {
            Some(Pane::Working(format!("frame {}", self.minute)))
        } else {
            self.pane.clone()
        };
        let absent = pane.is_none();
        let session = pane.map_or(Session::Absent, |pane| Session::Live {
            created: at(self.created),
            start: start.clone(),
            pane,
        });
        let facts = Facts {
            rows: &self.rows,
            uuid: UUID,
            main: "orchestrator",
            now: at(self.minute),
            awake: Duration::from_mins(self.awake),
            session,
        };
        let due = decide(&facts, &mut self.watch)?;
        assert_eq!(due.basis, self.basis, "the row it was judged on: {due:?}");
        let judged = if absent { "-" } else { start.as_str() };
        assert_eq!(due.start, judged, "the start it was judged on: {due:?}");
        Some(due)
    }

    fn sees_nothing_due(&mut self) {
        let minute = self.minute;
        assert_eq!(self.look(), None, "nothing is due in minute {minute}");
    }

    fn pass(&mut self) {
        self.minute += 1;
        self.awake += 1;
    }

    /// The first due step of the next `minutes`, with its minute.
    fn next(&mut self, minutes: i64) -> Option<(i64, Step, Cause)> {
        for _ in 0..minutes {
            self.pass();
            if let Some(due) = self.look() {
                return Some((self.minute, due.step, due.cause));
            }
        }
        None
    }

    /// `minutes` go by and nothing is due in any of them.
    fn quiet(&mut self, minutes: i64) {
        assert_eq!(self.next(minutes), None, "nothing is due");
    }

    /// Nothing is due until `step` is, in exactly `minute`. It is carried out, and
    /// the same look again finds nothing more to do.
    fn due_at(&mut self, minute: i64, step: Step, cause: Cause) {
        let found = self.next(minute - self.minute + 30);
        assert_eq!(found, Some((minute, step, cause)));
        self.carry_out(step, cause);
    }

    /// Ask as often as a question is due, and return the first other step.
    fn after_questions(&mut self) -> Option<(i64, Step, Cause)> {
        loop {
            match self.next(400) {
                Some((_, Step::Question, cause)) => self.carry_out(Step::Question, cause),
                found => return found,
            }
        }
    }

    /// The state of the pane, as the leg names it.
    fn obstacle(&self) -> &'static str {
        match self.pane {
            Some(Pane::Draft) => "draft",
            Some(Pane::Working(_)) => "working",
            Some(Pane::Background) => "background",
            Some(Pane::Limit(_)) => "limit",
            Some(Pane::Blocked) => "blocked",
            _ => "idle",
        }
    }

    fn carry_out(&mut self, step: Step, cause: Cause) {
        let reference = format!("{}:{}", step.word(), self.rows.len());
        self.basis.clone_from(&reference);
        if step == Step::Question {
            self.add(
                ACTOR,
                QUESTION_ACTION,
                &format!(r#","target":"orchestrator","ref":"{reference}""#),
            );
            // A refusal names what kept the question out.
            let outcome = if self.delivers {
                format!(r#""{DELIVERED}""#)
            } else {
                format!(r#""{REFUSED}","reason":"{}""#, self.obstacle())
            };
            self.add(
                ACTOR,
                QUESTION_RESULT_ACTION,
                &format!(r#","target":"orchestrator","ref":"{reference}","outcome":{outcome}"#),
            );
        } else {
            let new = step == Step::RestartNew;
            // A frozen turn is blocked, but its order says that it worked.
            let reason = match self.pane {
                Some(Pane::Working(_)) if cause == Cause::Blocked => "working",
                _ => cause.word(),
            };
            self.order(ACTOR, &reference, new, reason);
            if self.pane.is_some() {
                self.stop(ACTOR, Some(&reference));
            }
            if new {
                self.conversation.clear();
            }
            self.started(ACTOR, &reference);
        }
        // How soon a refused question is tried again is free.
        if self.delivers || step != Step::Question {
            self.sees_nothing_due();
        }
    }

    fn order(&mut self, actor: &str, reference: &str, new: bool, reason: &str) {
        let outcome = if new {
            format!(r#","outcome":"{NEW_CONVERSATION}""#)
        } else {
            String::new()
        };
        self.add(
            actor,
            ORDER,
            &format!(
                r#","target":"orchestrator","ref":"{reference}","reason":"{reason}"{outcome}"#
            ),
        );
    }

    /// A stop that carries out the order `cited`, or one that a person wants.
    fn stop(&mut self, actor: &str, cited: Option<&str>) {
        let cited = cited.map_or_else(String::new, |id| format!(r#","ref":"{id}""#));
        self.add(
            actor,
            "stop-request",
            &format!(r#","target":"orchestrator","target_session_id":"{UUID}"{cited}"#),
        );
        self.add(
            actor,
            "stop-result",
            &format!(
                r#","target":"orchestrator","target_session_id":"{UUID}"{cited},"summary":"stopped: verified gone on its recorded server""#
            ),
        );
    }

    /// The start that carries out the order `reference`.
    fn started(&mut self, actor: &str, reference: &str) {
        self.starts += 1;
        self.pane_id += 1;
        self.created = self.minute;
        // As for a peer, only the restart of a live seat has this outcome.
        let outcome = if self.pane.is_some() {
            r#","outcome":"restarted""#
        } else {
            self.pane = Some(Pane::Idle);
            ""
        };
        self.session_start(actor, reference);
        // The result names the conversation that the start resumed, if any.
        let resumed = if self.conversation.is_empty() {
            self.conversation = format!("begun-{}", self.starts);
            String::new()
        } else {
            format!(r#","reason":"{}""#, self.conversation)
        };
        self.add(
            actor,
            RESULT,
            &format!(r#","target":"orchestrator","ref":"{reference}"{outcome}{resumed}"#),
        );
    }

    /// A lead restarts the orchestrator with `ae orchestrator --restart`.
    fn lead_restarts(&mut self) {
        "peer:order".clone_into(&mut self.basis);
        self.order("ae:stop", "peer:order", false, "it hangs");
        self.stop("ae:stop", Some("peer:order"));
        self.started("ae:stop", "peer:order");
    }

    /// Carry out all that is due in the next `minutes` and return the restarts.
    fn restarts(&mut self, minutes: i64) -> Vec<i64> {
        let until = self.minute + minutes;
        let mut found = Vec::new();
        while let Some((minute, step, cause)) = self.next(until - self.minute) {
            if step != Step::Question {
                found.push(minute);
            }
            self.carry_out(step, cause);
        }
        found
    }
}

#[test]
fn a_question_is_due_after_165_silent_minutes_and_not_before() {
    let mut world = World::new();
    world.life();
    world.quiet(164);
    world.due_at(165, Step::Question, Cause::Silent);
}

#[test]
fn every_row_of_the_main_seat_is_a_sign_of_life() {
    let own = format!(
        r#","actor_slot":"main","actor_session":"orchestrator","actor_session_id":"{UUID}""#
    );
    for (actor, action, more) in [
        ("orchestrator", "state", r#","ref":"working""#),
        ("orchestrator", "done", r#","summary":"handled""#),
        ("orchestrator", "memo", r#","ref":"topic-a""#),
        ("orchestrator", "chat", r#","actor_slot":"main""#),
        ("orchestrator", "desk", r#","summary":"-D26""#),
        ("orchestrator", "reply", own.as_str()),
        ("orchestrator", "relay-attempt", own.as_str()),
        (
            "ae/orchestrator",
            "send",
            r#","target":"@other:lead","actor_session":"orchestrator","cross_session":true"#,
        ),
    ] {
        let mut world = World::new();
        world.quiet(100);
        world.add(actor, action, more);
        let found = world.next(200);
        assert_eq!(
            found,
            Some((265, Step::Question, Cause::Silent)),
            "{action} is a sign of life"
        );
    }
}

#[test]
fn a_row_of_anybody_else_is_no_sign_of_life() {
    let foreign = format!(
        r#","target":"orchestrator","actor_slot":"main","actor_session":"elsewhere","actor_session_id":"{OTHER}""#
    );
    let helper = format!(r#","actor_slot":"spawned.0","actor_session_id":"{UUID}""#);
    for (actor, action, more) in [
        ("watchdog", "alert", r#","target":"orchestrator""#),
        ("watchdog", "sweep-nudge", r#","target":"orchestrator""#),
        ("ae:upgrade", "watchdog-start", ""),
        ("ae:restart", "chat", ""),
        ("telegram", "chat", ""),
        ("lead", "reply", foreign.as_str()),
        // A seat of another session can have the same name and slot.
        ("orchestrator", "reply", foreign.as_str()),
        ("scout", "state", helper.as_str()),
    ] {
        let mut world = World::new();
        world.life();
        world.quiet(100);
        world.add(actor, action, more);
        let found = world.next(200);
        assert_eq!(
            found,
            Some((165, Step::Question, Cause::Silent)),
            "{action} of {actor} is no sign of life"
        );
    }
}

/// The clock was set back. Until it has caught up, no time in the journal can be
/// trusted, whatever the pane shows.
#[test]
fn a_row_later_than_now_holds_every_step() {
    for (pane, step) in [
        (Some(Pane::Dead), Step::Restart),
        (Some(Pane::Idle), Step::Question),
        (None, Step::Start),
    ] {
        let mut world = World::new();
        world.minute = 300;
        world.life();
        world.minute = 260;
        world.pane = pane;
        world.sees_nothing_due();
        world.quiet(39);
        let found = world.next(200);
        assert!(
            matches!(found, Some((_, due, _)) if due == step),
            "the hold ends with its cause: {found:?}"
        );
    }
}

/// Nothing proves that this session was started and never stopped.
#[test]
fn a_journal_without_a_start_of_this_session_holds_every_step() {
    let other = format!(
        r#","target":"orchestrator","ref":"start:1","target_session":"orchestrator","target_session_id":"{OTHER}""#
    );
    for rows in [vec![], vec![event(0, "human", "session-start", &other)]] {
        for pane in [
            Some(Pane::Idle),
            Some(Pane::Blocked),
            Some(Pane::Dead),
            None,
        ] {
            let mut world = World::new();
            world.rows.clone_from(&rows);
            world.pane = pane;
            world.quiet(400);
        }
    }
}

#[test]
fn without_a_row_of_the_seat_the_silence_counts_from_the_start() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
}

#[test]
fn an_answer_ends_the_episode() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.quiet(10);
    world.life();
    world.quiet(164);
    world.due_at(340, Step::Question, Cause::Silent);
}

#[test]
fn fifteen_minutes_without_an_answer_bring_one_restart() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.quiet(14);
    world.due_at(180, Step::Restart, Cause::Silent);
    world.quiet(9);
}

#[test]
fn a_grace_that_the_machine_slept_through_restarts_nothing() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.quiet(5);
    world.minute += 600;
    world.sees_nothing_due();
    world.quiet(9);
    world.due_at(780, Step::Restart, Cause::Silent);
}

#[test]
fn a_new_watchdog_keeps_the_question_and_counts_its_own_grace() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.quiet(10);
    world.watch = Watch::default();
    world.sees_nothing_due();
    world.quiet(14);
    world.due_at(190, Step::Restart, Cause::Silent);
}

#[test]
fn a_second_watchdog_finds_nothing_left_to_do() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    let mut second = Watch::default();
    std::mem::swap(&mut world.watch, &mut second);
    world.sees_nothing_due();
    std::mem::swap(&mut world.watch, &mut second);
    world.due_at(180, Step::Restart, Cause::Silent);
    // Its own fifteen minutes on the old question are over as well.
    world.awake += 1;
    std::mem::swap(&mut world.watch, &mut second);
    world.sees_nothing_due();
}

#[test]
fn another_pane_starts_the_grace_again() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.quiet(10);
    world.pane_id = 77;
    world.sees_nothing_due();
    world.quiet(14);
    world.due_at(190, Step::Restart, Cause::Silent);
}

/// The same fault in another pane is a fault of its own, even one minute before
/// the old one was due.
#[test]
fn another_pane_with_the_same_fault_gets_fifteen_minutes_of_its_own() {
    for (pane, cause) in [
        (Pane::Idle, Cause::Silent),
        (Pane::Blocked, Cause::Blocked),
        (Pane::Dead, Cause::Dead),
    ] {
        let mut world = World::shows(pane);
        if cause == Cause::Silent {
            world.due_at(165, Step::Question, cause);
        }
        world.sees_nothing_due();
        world.quiet(14);
        world.pane_id = 77;
        world.sees_nothing_due();
        let switched = world.minute;
        world.quiet(14);
        world.due_at(switched + 15, Step::Restart, cause);
    }
}

#[test]
fn a_restart_by_a_lead_begins_a_new_episode() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.quiet(5);
    world.lead_restarts();
    world.sees_nothing_due();
    world.quiet(164);
    world.due_at(335, Step::Question, Cause::Silent);
    world.due_at(350, Step::Restart, Cause::Silent);
}

/// A seat that is only silent says nothing against its conversation.
#[test]
fn every_silent_round_keeps_the_conversation() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.due_at(180, Step::Restart, Cause::Silent);
    world.due_at(190, Step::Question, Cause::Silent);
    world.due_at(205, Step::Restart, Cause::Silent);
    let found = world.after_questions();
    assert!(
        matches!(found, Some((385.., Step::Restart, Cause::Silent))),
        "the third one too: {found:?}"
    );
}

/// Two starts in a row resumed the same conversation and hung or died without a
/// sign of life, so the conversation itself is the fault.
#[test]
fn a_conversation_that_hangs_two_starts_in_a_row_is_given_up() {
    for (first, second) in [
        (
            (Pane::Blocked, Cause::Blocked),
            (Pane::Blocked, Cause::Blocked),
        ),
        ((Pane::Blocked, Cause::Blocked), (Pane::Dead, Cause::Dead)),
        ((Pane::Dead, Cause::Dead), (Pane::Blocked, Cause::Blocked)),
    ] {
        let mut world = World::new();
        world.lead_restarts();
        world.pane = Some(first.0);
        world.sees_nothing_due();
        world.due_at(15, Step::Restart, first.1);
        world.pane = Some(second.0);
        world.sees_nothing_due();
        world.due_at(30, Step::RestartNew, second.1);
    }
}

/// A turn that stands still is restarted, but its start did not hang at a prompt.
#[test]
fn a_frozen_turn_is_no_hanging_start_of_its_conversation() {
    let frozen = Pane::Working("the same frame".to_owned());
    for [first, second] in [
        [frozen.clone(), Pane::Blocked],
        [Pane::Blocked, frozen.clone()],
        [frozen.clone(), frozen],
    ] {
        let mut world = World::new();
        world.lead_restarts();
        world.pane = Some(first);
        world.sees_nothing_due();
        world.due_at(15, Step::Restart, Cause::Blocked);
        world.pane = Some(second);
        world.sees_nothing_due();
        world.due_at(30, Step::Restart, Cause::Blocked);
    }
}

/// The obstacle of an old question is gone after more than three hours.
#[test]
fn a_seat_that_can_be_reached_again_is_asked_before_a_restart() {
    let mut world = World::shows(Pane::Draft);
    world.delivers = false;
    world.life();
    world.quiet(1);
    world.owner_asks();
    world.due_at(31, Step::Question, Cause::Silent);
    world.pane = Some(Pane::Limit(Some(at(200))));
    while let Some((minute, step, cause)) = world.next(199 - world.minute) {
        assert_eq!(step, Step::Question, "minute {minute}: the limit stands");
        world.carry_out(step, cause);
    }
    world.pane = Some(Pane::Idle);
    world.delivers = true;
    let found = world.next(60);
    let Some((minute, Step::Question, cause)) = found else {
        panic!("the idle seat is asked first: {found:?}");
    };
    world.carry_out(Step::Question, cause);
    world.due_at(minute + 15, Step::Restart, Cause::Silent);
}

#[test]
fn a_conversation_is_kept_when_only_one_of_its_starts_hung() {
    // The first hanging start had resumed another conversation.
    let mut world = World::new();
    world.conversation = "another".to_owned();
    world.lead_restarts();
    world.conversation = "old".to_owned();
    world.pane = Some(Pane::Blocked);
    world.sees_nothing_due();
    world.due_at(15, Step::Restart, Cause::Blocked);
    world.due_at(30, Step::Restart, Cause::Blocked);

    // The first start was silent, and only the second one hangs.
    let mut world = World::new();
    world.lead_restarts();
    world.due_at(165, Step::Question, Cause::Silent);
    world.due_at(180, Step::Restart, Cause::Silent);
    world.pane = Some(Pane::Blocked);
    world.sees_nothing_due();
    world.due_at(195, Step::Restart, Cause::Blocked);

    // The second start gave a sign of life before its tool died.
    let mut world = World::new();
    world.lead_restarts();
    world.pane = Some(Pane::Blocked);
    world.sees_nothing_due();
    world.due_at(15, Step::Restart, Cause::Blocked);
    world.pane = Some(Pane::Idle);
    world.quiet(5);
    world.life();
    world.pane = Some(Pane::Dead);
    world.sees_nothing_due();
    world.due_at(35, Step::Restart, Cause::Dead);
}

/// Text in the box, a turn, background work or a prompt keep the question out.
#[test]
fn a_refused_question_starts_no_grace_and_ends_after_three_watched_hours() {
    let turn = Pane::Working(String::new());
    for pane in [Pane::Draft, turn.clone(), Pane::Background, Pane::Blocked] {
        let mut world = World::shows(pane.clone());
        world.changing = pane == turn;
        world.delivers = false;
        world.life();
        world.quiet(1);
        world.owner_asks();
        world.due_at(31, Step::Question, Cause::Silent);
        let found = world.after_questions();
        let mut asked = world.rows.clone();
        asked.retain(|row| row.action == QUESTION_ACTION);
        assert!(asked.len() >= 2, "{pane:?}: it is asked again");
        assert!(
            matches!(found, Some((180..=181, Step::Restart, Cause::Silent))),
            "{pane:?}: {found:?}"
        );
    }

    // The leg died after its question, or it delivers late. The result of another
    // question proves nothing about this one.
    let mut world = World::new();
    world.life();
    world.quiet(1);
    world.owner_asks();
    let found = world.next(30);
    assert_eq!(found, Some((31, Step::Question, Cause::Silent)));
    let delivered =
        |id: &str| format!(r#","target":"orchestrator","ref":"{id}","outcome":"{DELIVERED}""#);
    "asked".clone_into(&mut world.basis);
    world.add(
        ACTOR,
        QUESTION_ACTION,
        r#","target":"orchestrator","ref":"asked""#,
    );
    for minute in 32..=60 {
        world.pass();
        if minute == 36 {
            world.add(ACTOR, QUESTION_RESULT_ACTION, &delivered("another"));
        }
        let due = world.look();
        assert!(
            due.as_ref().is_none_or(|due| due.step == Step::Question),
            "minute {minute}: nobody has the question yet: {due:?}"
        );
    }
    world.add(ACTOR, QUESTION_RESULT_ACTION, &delivered("asked"));
    world.sees_nothing_due();
    world.due_at(75, Step::Restart, Cause::Silent);

    // A limit that still stands is no reason to restart, however long it lasts.
    let mut world = World::shows(Pane::Limit(Some(at(1000))));
    world.delivers = false;
    world.life();
    assert!(world.restarts(900).is_empty(), "the limit still stands");

    // The person sent the text, and the next question arrives.
    let mut world = World::shows(Pane::Draft);
    world.delivers = false;
    world.quiet(1);
    world.owner_asks();
    world.due_at(31, Step::Question, Cause::Silent);
    world.delivers = true;
    world.pane = Some(Pane::Idle);
    let found = world.next(60);
    let Some((minute, Step::Question, cause)) = found else {
        panic!("it is asked again: {found:?}");
    };
    world.carry_out(Step::Question, cause);
    world.due_at(minute + 15, Step::Restart, Cause::Silent);
}

#[test]
fn a_screen_that_cannot_be_read_restarts_nothing_and_ends_the_grace() {
    let mut world = World::shows(Pane::Blocked);
    world.sees_nothing_due();
    world.quiet(14);
    world.pane = Some(Pane::Unreadable);
    world.quiet(1);
    world.pane = Some(Pane::Blocked);
    world.pass();
    world.sees_nothing_due();
    world.quiet(14);
    world.due_at(31, Step::Restart, Cause::Blocked);

    let mut world = World::shows(Pane::Unreadable);
    assert!(world.restarts(400).is_empty(), "it is never a fault");
}

/// A strict record allows only its conversation, and that one is lost: the second
/// repair must launch, for a hanging start as for a silent seat. A sign of life
/// between the two begins the three hours again, and the escape with them.
#[test]
fn a_refused_resume_of_a_lost_conversation_leads_to_a_new_one() {
    for (pane, cause, due, lives) in [
        (Pane::Blocked, Cause::Blocked, 15, false),
        (Pane::Idle, Cause::Silent, 180, false),
        (Pane::Blocked, Cause::Blocked, 15, true),
        (Pane::Idle, Cause::Silent, 180, true),
    ] {
        let mut world = World::shows(pane);
        world.sees_nothing_due();
        if cause == Cause::Silent {
            world.due_at(165, Step::Question, cause);
        }
        let found = world.next(15);
        assert_eq!(found, Some((due, Step::Restart, cause)));
        // The leg journaled its order and stopped nothing.
        "refused".clone_into(&mut world.basis);
        world.order(ACTOR, "refused", false, cause.word());
        world.add(
            ACTOR,
            RESULT,
            &format!(
                r#","target":"orchestrator","ref":"refused","reason":"old","outcome":"{NO_RESUME}""#
            ),
        );
        world.sees_nothing_due();
        if lives {
            world.quiet(5);
            world.life();
            let life = world.minute;
            let found = world.after_questions();
            assert!(
                found.is_some_and(|(minute, step, _)| {
                    (life + 180..=life + 181).contains(&minute) && step == Step::Restart
                }),
                "{cause:?}: the seat lived in minute {life}: {found:?}"
            );
            continue;
        }
        let found = world.after_questions();
        assert!(
            found.is_some_and(|(minute, step, why)| {
                (due + 15..=due + 16).contains(&minute) && (step, why) == (Step::RestartNew, cause)
            }),
            "the next repair takes a new conversation: {found:?}"
        );
    }
}

#[test]
fn after_the_second_restart_there_is_at_most_one_in_three_hours() {
    let mut world = World::new();
    let found = world.restarts(1000);
    assert_eq!(&found[..2], &[180, 205], "the first two: {found:?}");
    for pair in found[1..].windows(2) {
        let gap = pair[1] - pair[0];
        assert!((180..=210).contains(&gap), "once in three hours: {found:?}");
    }
    assert!(found.len() >= 5, "ae does not give up: {found:?}");
}

#[test]
fn a_sign_of_life_resets_the_steps() {
    let mut world = World::new();
    world.restarts(210);
    world.life();
    world.sees_nothing_due();
    world.quiet(164);
    world.due_at(375, Step::Question, Cause::Silent);
    world.due_at(390, Step::Restart, Cause::Silent);
}

#[test]
fn a_proven_limit_holds_the_restart_until_it_ends() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.pane = Some(Pane::Limit(None));
    world.quiet(120);
    world.pane = Some(Pane::Idle);
    let found = world.next(16);
    assert!(
        matches!(found, Some((_, Step::Restart, Cause::Silent))),
        "the hold ends with the limit: {found:?}"
    );
}

#[test]
fn a_limit_whose_reset_time_has_passed_holds_nothing() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.pane = Some(Pane::Limit(Some(at(300))));
    world.quiet(134);
    let found = world.next(17);
    assert!(
        matches!(found, Some((300..=316, Step::Restart, Cause::Silent))),
        "the named reset ends the hold: {found:?}"
    );
}

/// The hold counts from the latest of the last sign of life, the start and the
/// oldest unanswered request.
#[test]
fn a_limit_without_a_readable_reset_holds_for_five_hours() {
    let two_requests = vec![200, 260];
    for (life, asks, from) in [(0, vec![], 0), (20, vec![], 20), (0, two_requests, 200)] {
        let mut world = World::new();
        if life > 0 {
            world.quiet(life);
            world.life();
        }
        world.due_at(life + 165, Step::Question, Cause::Silent);
        world.pane = Some(Pane::Limit(None));
        for minute in asks {
            world.quiet(minute - world.minute);
            world.owner_asks();
        }
        world.quiet(from + 299 - world.minute);
        let found = world.next(17);
        assert!(
            found.is_some_and(|(minute, step, cause)| {
                minute <= from + 316 && (step, cause) == (Step::Restart, Cause::Silent)
            }),
            "five hours after minute {from}: {found:?}"
        );
    }
}

#[test]
fn the_reset_of_a_limit_is_read_from_the_vendors_words() {
    let utc = |text: &str| Timestamp::parse(text).expect("a time");
    let afternoon = LIMIT_ROW.replace("12am", "3pm");
    let new_year = LIMIT.replace("Dec 23", "Jan 2");
    for (screen, bin, since, offset, reset) in [
        // Limited at 7:35 in the morning: 12am is the midnight that follows.
        (
            LIMIT_ROW,
            "claude",
            "2026-12-20T06:35:00Z",
            3600,
            "2026-12-20T23:00:00Z",
        ),
        // Half an hour after a midnight it is the next one.
        (
            LIMIT_ROW,
            "claude",
            "2026-12-20T23:30:00Z",
            3600,
            "2026-12-21T23:00:00Z",
        ),
        (
            afternoon.as_str(),
            "claude",
            "2026-12-20T10:00:00Z",
            -18_000,
            "2026-12-20T20:00:00Z",
        ),
        (
            LIMIT,
            "claude",
            "2026-12-21T10:00:00Z",
            3600,
            "2026-12-22T23:00:00Z",
        ),
        (
            new_year.as_str(),
            "claude",
            "2026-12-30T10:00:00Z",
            3600,
            "2027-01-01T23:00:00Z",
        ),
        (
            CODEX_LIMIT,
            "codex",
            "2026-09-25T10:00:00Z",
            7200,
            "2026-09-26T08:11:00Z",
        ),
    ] {
        assert_eq!(
            limit_reset(screen, bin, utc(since), offset),
            Some(utc(reset)),
            "{bin} since {since}"
        );
    }
    let unknown = LIMIT_ROW.replace("12am", "soon");
    let since = utc("2026-12-20T06:35:00Z");
    assert_eq!(limit_reset(&unknown, "claude", since, 3600), None);
}

#[test]
fn a_frame_that_ae_cannot_read_does_not_hold() {
    let mut world = World::new();
    world.quiet(5);
    world.life();
    world.pane = Some(Pane::Blocked);
    world.due_at(170, Step::Question, Cause::Silent);
    world.due_at(185, Step::Restart, Cause::Silent);
}

#[test]
fn a_start_that_stays_blocked_is_restarted_without_a_question() {
    let mut world = World::shows(Pane::Blocked);
    world.sees_nothing_due();
    world.quiet(14);
    world.due_at(15, Step::Restart, Cause::Blocked);
    // Only this restart is proven to have resumed the conversation.
    world.quiet(14);
    world.due_at(30, Step::Restart, Cause::Blocked);
    // Now two of them hung. The third one waits for the three hours.
    let found = world.next(400);
    assert!(
        matches!(found, Some((210.., Step::RestartNew, Cause::Blocked))),
        "the third hang waits: {found:?}"
    );
}

#[test]
fn a_blocked_move_counts_like_a_blocked_start() {
    let moved = format!(
        r#","target":"orchestrator","target_slot":"main","target_session":"orchestrator","target_session_id":"{UUID}""#
    );
    for action in ["seat-launch", "reseat"] {
        let mut world = World::new();
        world.quiet(10);
        world.life();
        world.quiet(10);
        world.add("human", action, &moved);
        world.pane = Some(Pane::Blocked);
        world.sees_nothing_due();
        world.quiet(14);
        let found = world.next(5);
        assert_eq!(
            found,
            Some((35, Step::Restart, Cause::Blocked)),
            "blocked since the {action}"
        );
    }
}

#[test]
fn a_seat_that_lived_since_its_start_is_not_a_blocked_start() {
    let mut world = World::new();
    world.quiet(3);
    world.life();
    world.pane = Some(Pane::Blocked);
    world.quiet(164);
}

#[test]
fn a_working_start_is_blocked_only_when_its_frame_stands_still() {
    let mut world = World::new();
    world.changing = true;
    world.quiet(120);

    let mut world = World::shows(Pane::Working("the same frame".to_owned()));
    world.sees_nothing_due();
    world.quiet(14);
    world.due_at(15, Step::Restart, Cause::Blocked);
}

#[test]
fn a_blocked_start_counts_only_awake_minutes_without_a_break() {
    let mut world = World::shows(Pane::Blocked);
    world.sees_nothing_due();
    world.quiet(10);
    world.minute += 90;
    world.sees_nothing_due();
    world.pane = Some(Pane::Idle);
    world.quiet(1);
    world.pane = Some(Pane::Blocked);
    world.pass();
    world.sees_nothing_due();
    world.quiet(14);
    world.due_at(117, Step::Restart, Cause::Blocked);
}

#[test]
fn a_limit_holds_a_new_start_too() {
    let mut world = World::shows(Pane::Limit(None));
    world.quiet(100);
}

#[test]
fn a_dead_tool_is_restarted_at_any_time_without_a_question() {
    let mut world = World::new();
    world.quiet(40);
    world.life();
    world.pane = Some(Pane::Dead);
    world.sees_nothing_due();
    world.quiet(14);
    world.due_at(55, Step::Restart, Cause::Dead);
}

#[test]
fn work_that_waits_for_thirty_minutes_brings_the_question_early() {
    let abandoned = r#","target":"orchestrator","summary":"refused: target stayed busy""#;
    let ask = format!(
        r#","target":"orchestrator","ref":"ae-1","target_slot":"main","target_session":"orchestrator","target_session_id":"{UUID}","actor_session":"elsewhere","actor_session_id":"{OTHER}""#
    );
    let dispatch = format!(
        r#","target":"orchestrator:orchestrator","ref":"dispatch-1","actor_slot":"main","actor_session":"elsewhere","actor_session_id":"{OTHER}","target_session":"orchestrator","target_session_id":"{UUID}","target_session_uuid":"{UUID}""#
    );
    for (actor, action, more) in [
        ("console:local", "ask", ask.as_str()),
        ("lead", "ask", ask.as_str()),
        ("lead", "dispatch-request", dispatch.as_str()),
        ("watchdog", "delivery-abandoned", abandoned),
    ] {
        let mut world = World::new();
        world.quiet(39);
        world.life();
        world.quiet(1);
        world.add(actor, action, more);
        let found = world.next(60);
        assert_eq!(
            found,
            Some((70, Step::Question, Cause::Silent)),
            "the {action} of {actor} waits"
        );
        world.carry_out(Step::Question, Cause::Silent);
        world.due_at(85, Step::Restart, Cause::Silent);
    }
}

#[test]
fn work_for_another_seat_brings_no_early_question() {
    let helper = format!(
        r#","target":"scout","ref":"ae-2","target_slot":"spawned.0","target_session":"orchestrator","target_session_id":"{UUID}""#
    );
    // The main seat of another session has the same name and slot.
    let elsewhere = format!(
        r#","target":"orchestrator","ref":"ae-3","target_slot":"main","target_session":"elsewhere","target_session_id":"{OTHER}""#
    );
    for more in [helper, elsewhere] {
        for action in ["ask", "dispatch-request"] {
            let mut world = World::new();
            world.quiet(39);
            world.life();
            world.quiet(1);
            world.add("console:local", action, &more);
            let found = world.next(200);
            assert_eq!(
                found,
                Some((204, Step::Question, Cause::Silent)),
                "{action}{more} is not for the main seat"
            );
        }
    }
}

#[test]
fn answered_work_brings_no_early_question() {
    let mut world = World::new();
    world.quiet(40);
    world.owner_asks();
    world.quiet(5);
    world.life();
    world.quiet(164);
}

#[test]
fn proven_work_protects_the_seat_for_three_hours_and_no_longer() {
    let mut world = World::new();
    world.life();
    world.changing = true;
    world.quiet(1);
    world.owner_asks();
    world.due_at(31, Step::Question, Cause::Silent);
    // The grace ends in minute 46, and the seat still works.
    world.quiet(148);
    let found = world.next(2);
    assert!(
        matches!(found, Some((180..=181, Step::Restart, Cause::Silent))),
        "the protection ends: {found:?}"
    );
}

/// These screens stand still by design, so they protect without a change.
#[test]
fn a_still_screen_of_work_protects_the_seat_for_three_hours_and_no_longer() {
    for pane in [Pane::CodexServiceWait, Pane::Background] {
        for lived in [true, false] {
            let mut world = World::shows(pane.clone());
            if lived {
                world.life();
                world.quiet(1);
                world.owner_asks();
                world.due_at(31, Step::Question, Cause::Silent);
            } else {
                world.due_at(165, Step::Question, Cause::Silent);
            }
            world.quiet(179 - world.minute);
            let found = world.next(2);
            assert!(
                matches!(found, Some((180..=181, Step::Restart, _))),
                "{pane:?}, lived {lived}: the protection ends: {found:?}"
            );
        }
    }
}

/// The machine slept for nine hours in the middle of a turn. The clock on the wall
/// says that the protection is over, and nobody watched the seat for that long.
#[test]
fn a_night_of_sleep_does_not_end_the_protection_of_a_turn() {
    let mut world = World::new();
    world.life();
    world.changing = true;
    world.quiet(10);
    world.minute += 540;
    world.due_at(551, Step::Question, Cause::Silent);
    world.quiet(719 - world.minute);
    let found = world.next(2);
    assert!(
        matches!(found, Some((720..=721, Step::Restart, Cause::Silent))),
        "three watched hours end it: {found:?}"
    );
}

#[test]
fn the_protection_of_a_turn_starts_again_at_a_sign_of_life_and_at_a_start() {
    for lived in [true, false] {
        let mut world = World::new();
        world.changing = true;
        world.quiet(100);
        if lived {
            world.life();
            world.quiet(1);
            world.owner_asks();
        } else {
            world.lead_restarts();
        }
        let found = world.after_questions();
        assert!(
            matches!(found, Some((280..=281, Step::Restart, Cause::Silent))),
            "lived {lived}: {found:?}"
        );
    }
}

#[test]
fn a_crashed_session_is_started_after_fifteen_minutes_of_absence() {
    let mut world = World::new();
    // It was stopped once and started again, long before the crash.
    world.stop("human", None);
    world.session_start("human", "start:2");
    world.quiet(50);
    world.pane = None;
    world.sees_nothing_due();
    world.quiet(14);
    world.due_at(65, Step::Start, Cause::Absent);
}

#[test]
fn a_session_that_a_person_or_a_seat_stopped_stays_stopped() {
    for actor in ["human", "ae:stop"] {
        let mut world = World::new();
        world.quiet(50);
        world.stop(actor, None);
        world.pane = None;
        world.quiet(400);
    }
}

#[test]
fn an_automatic_restart_that_died_after_its_stop_is_repaired() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    let found = world.next(15);
    assert_eq!(found, Some((180, Step::Restart, Cause::Silent)));
    // The leg journaled its order, stopped the session and died.
    "torn".clone_into(&mut world.basis);
    world.order(ACTOR, "torn", false, "silent");
    world.stop(ACTOR, Some("torn"));
    world.pane = None;
    let torn = world.rows.clone();
    world.sees_nothing_due();
    world.quiet(14);
    world.due_at(195, Step::Start, Cause::Absent);

    // A person who stops it afterwards wins over the old order.
    let mut world = World::new();
    world.minute = 181;
    world.basis = "torn".to_owned();
    world.rows = torn;
    world.stop("human", None);
    world.pane = None;
    world.quiet(400);
}

/// A repaired crash says nothing about the conversation: the first start that
/// hangs after it still resumes, however many crashes there were.
#[test]
fn a_repaired_crash_is_no_attempt_toward_a_new_conversation() {
    for crashes in [1, 2] {
        let mut world = World::new();
        world.quiet(50);
        for crash in 1..=crashes {
            world.pane = None;
            world.sees_nothing_due();
            world.due_at(50 + 15 * crash, Step::Start, Cause::Absent);
        }
        world.pane = Some(Pane::Blocked);
        world.sees_nothing_due();
        let from = world.minute;
        world.due_at(from + 15, Step::Restart, Cause::Blocked);
        world.due_at(from + 30, Step::RestartNew, Cause::Blocked);
    }
}

/// The stop belongs to the order, whoever gave it: nobody wanted the orchestrator
/// to stay down. A plain stop after such a restart is another matter.
#[test]
fn a_stop_under_a_restart_order_is_no_order_to_stay_stopped() {
    // The owner's phone, a seat of another session, and ae itself.
    for actor in ["human", "ae:stop", ACTOR] {
        let mut world = World::new();
        world.quiet(50);
        "failed".clone_into(&mut world.basis);
        world.order(actor, "failed", false, "it hangs");
        world.stop(actor, Some("failed"));
        world.add(
            actor,
            RESULT,
            r#","target":"orchestrator","ref":"failed","summary":"ae: restart FAILED""#,
        );
        world.pane = None;
        world.sees_nothing_due();
        world.quiet(14);
        world.due_at(65, Step::Start, Cause::Absent);

        world.quiet(5);
        world.stop("human", None);
        world.pane = None;
        world.quiet(400);
    }
}

/// However soon it follows an order, a stop that does not name this open order is
/// the wish of a person.
#[test]
fn a_stop_that_cites_no_open_order_is_a_wish_to_stay_stopped() {
    for cited in [None, Some("another")] {
        for actor in ["human", "ae:stop"] {
            let mut world = World::new();
            world.quiet(50);
            "open".clone_into(&mut world.basis);
            world.order(actor, "open", false, "it hangs");
            world.stop(actor, cited);
            world.pane = None;
            world.quiet(400);
        }
    }
    // The order that it cites was carried out before.
    let mut world = World::new();
    world.quiet(50);
    world.lead_restarts();
    world.stop("ae:stop", Some("peer:order"));
    world.pane = None;
    world.quiet(400);
}

#[test]
fn the_start_of_an_absent_session_is_outside_the_three_hour_cap() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.due_at(180, Step::Restart, Cause::Silent);
    world.due_at(190, Step::Question, Cause::Silent);
    world.due_at(205, Step::Restart, Cause::Silent);
    for minute in [220, 235, 250] {
        world.pane = None;
        world.sees_nothing_due();
        world.quiet(14);
        world.due_at(minute, Step::Start, Cause::Absent);
    }
}

#[test]
fn the_setting_is_on_unless_the_global_config_says_otherwise() {
    let rig = Rig::new("idle-policy");
    let file = rig.root.join("policy");
    assert_eq!(policy(&file), Policy::Enabled, "no config at all");
    for (text, on) in [
        ("[workspace]\nchat = app\n", Some(true)),
        ("[workspace]\nauto_restart_orchestrator = on\n", Some(true)),
        (
            "[workspace]\nauto_restart_orchestrator = off\n",
            Some(false),
        ),
        ("[workspace]\nauto_restart_orchestrator = yes\n", None),
        ("[workspace]\nauto_restart_orchestrator =\n", None),
    ] {
        fs::write(&file, text).expect("a global config");
        let read = policy(&file);
        let told = match read {
            Policy::Enabled => Some(true),
            Policy::Disabled => Some(false),
            Policy::Invalid(_) => None,
        };
        assert_eq!(told, on, "{text}");
    }
}

// The leg and the watchdog, on a private tmux server.

/// Three hours and a minute.
const HOURS: i64 = 181 * 60;
const QUARTER: i64 = 16 * 60;

/// The running start as [`Session::Live`] names it, with the age the shim gives it.
fn start_of(rig: &Rig) -> String {
    let id = live(rig).expect("SETUP: a running orchestrator");
    let target = format!("={ROLE}:");
    let format = "#{pid}|#{start_time}|#{session_created}";
    let read = rig.tmux(&["display-message", "-p", "-t", &target, format]);
    let parts: Vec<&str> = read.trim().split('|').collect();
    let created: i64 = parts[2].parse().expect("SETUP: the creation time");
    let aged = fs::read_to_string(shim(rig).join("aged"))
        .ok()
        .and_then(|line| {
            let (of, secs) = line.trim().split_once(' ')?;
            (of == id).then(|| secs.parse::<i64>().ok())?
        })
        .unwrap_or_default();
    format!(
        "{}:{}:{id}:{}:{}",
        parts[0],
        parts[1],
        created - aged,
        role_pane(rig)
    )
}

/// The `ref` of the newest question or restart order.
fn basis(rig: &Rig) -> String {
    let text = fs::read_to_string(journal(rig)).unwrap_or_default();
    text.lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| event.action == QUESTION_ACTION || event.action == ORDER)
        .filter_map(|event| event.reference)
        .next_back()
        .unwrap_or_else(|| "-".to_owned())
}

/// The leg as the watchdog of the session at `watching` starts it. `tail` is the
/// step, its cause, its basis and the start, and then [`Seen`].
fn leg_of(rig: &Rig, watching: &Path, tail: [&str; 7]) -> OwnedChild {
    let mut cmd = private(ae(), rig, None);
    cmd.arg("_orchestrator-idle")
        .arg(watching)
        .args(tail)
        .env_remove("AE_NO_AUTOSTART");
    cmd.spawn().expect("the leg")
}

/// What the ordering cycle saw: the hash of a working frame, the state of the pane
/// and the seconds that it watched the seat.
type Seen<'a> = [&'a str; 3];

const NOTHING: Seen<'static> = ["-", "-", "0"];
const IDLE: Seen<'static> = ["-", "idle", "900"];

fn leg(rig: &Rig, step: Step, cause: Cause) -> OwnedChild {
    let seen = match (step, cause) {
        (Step::Question, _) => NOTHING,
        (_, Cause::Absent) => ["-", "absent", "0"],
        (_, Cause::Silent) => IDLE,
        (_, Cause::Blocked | Cause::Dead) => ["-", cause.word(), "900"],
    };
    leg_after(rig, step, cause, seen)
}

fn leg_after(rig: &Rig, step: Step, cause: Cause, seen: Seen<'_>) -> OwnedChild {
    let start = if cause == Cause::Absent {
        "-".to_owned()
    } else {
        start_of(rig)
    };
    let [frame, state, watched] = seen;
    let basis = basis(rig);
    let tail = [
        step.word(),
        cause.word(),
        &basis,
        &start,
        frame,
        state,
        watched,
    ];
    leg_of(rig, &rig.tool.dir, tail)
}

fn ends(child: OwnedChild) -> Out {
    said(&child.wait_with_output().expect("the leg ends"))
}

fn takes(rig: &Rig, step: Step, cause: Cause) -> Out {
    ends(leg(rig, step, cause))
}

/// An orchestrator that wrote nothing for three hours, and its conversation.
fn silent(tag: &str) -> (Rig, String) {
    let (rig, id) = conversation(tag);
    age_start(&rig, HOURS);
    (rig, id)
}

/// [`silent`], and it did not answer the question of a quarter of an hour ago.
fn unanswered(tag: &str) -> (Rig, String) {
    let (rig, id) = silent(tag);
    was_asked(&rig);
    (rig, id)
}

/// The idle seat accepted the question a quarter of an hour ago.
fn was_asked(rig: &Rig) {
    let out = takes(rig, Step::Question, Cause::Silent);
    let (asked, told) = (
        rows(rig, QUESTION_ACTION),
        rows(rig, QUESTION_RESULT_ACTION),
    );
    assert_eq!(asked.len(), 1, "SETUP: the question: {}", words(&out));
    assert_eq!(told.len(), 1, "one result of the question: {told:?}");
    assert_eq!(told[0].reference, asked[0].reference, "of this question");
    assert_eq!(told[0].actor, ACTOR);
    assert_eq!(
        told[0].outcome.as_deref(),
        Some(DELIVERED),
        "the empty box took it: {}",
        words(&out)
    );
    age_files(rig, QUARTER);
}

/// The running tool draws `frame` in a window as wide as the frame. The last row
/// holds `end`.
fn draws(rig: &Rig, frame: &str, end: &str) {
    let width = frame.lines().map(drawn_width).max();
    let width = width.unwrap_or_default().max(80).to_string();
    let pane = role_pane(rig);
    rig.tmux(&["resize-window", "-t", &pane, "-x", &width, "-y", "50"]);
    shows(rig, frame, end);
}

/// The shell of an idle Claude runs on in the background.
fn draws_background_work(rig: &Rig) {
    draws(rig, SHELL, SHELL_ROW);
}

/// Why the watchdog of the ordinary session skipped its check of the orchestrator.
fn skipped(rig: &Rig) -> usize {
    let text = fs::read_to_string(rig.tool.dir.join("events.jsonl")).unwrap_or_default();
    text.matches("\"orchestrator-check-skipped\"").count()
}

/// A row that the main seat itself writes now.
fn answers(rig: &Rig) {
    adds(
        rig,
        0,
        ROLE,
        "state",
        r#","ref":"working","summary":"I am here""#,
    );
}

/// The owner asked the orchestrator something `ago` seconds ago.
fn owner_asked(rig: &Rig, ago: i64) {
    let uuid = row(rig, "session_id");
    let more = format!(
        r#","target":"{ROLE}","ref":"ae-ask","actor_session":"{ROLE}","target_slot":"main","target_session":"{ROLE}","target_session_id":"{uuid}","summary":"How far is it?""#
    );
    adds(rig, ago, "console:local", "ask", &more);
}

/// One more journal row, dated `ago` seconds ago.
fn adds(rig: &Rig, ago: i64, actor: &str, action: &str, more: &str) {
    let ts = Timestamp::from_epoch(Timestamp::now().epoch() - ago);
    let line = format!(
        "{{\"ts\":\"{ts}\",\"actor\":\"{actor}\",\"action\":\"{action}\"{more},\"schema_version\":1}}\n"
    );
    fs::File::options()
        .append(true)
        .open(journal(rig))
        .and_then(|mut file| file.write_all(line.as_bytes()))
        .expect("one more row");
}

/// The characters that `line` draws, without its colours and links.
fn drawn_width(line: &str) -> usize {
    let (mut width, mut chars) = (0, line.chars());
    while let Some(next) = chars.next() {
        if next != '\u{1b}' {
            width += 1;
            continue;
        }
        let is_link = chars.next() == Some(']');
        for inner in chars.by_ref() {
            if (is_link && inner == '\\') || (!is_link && inner.is_ascii_alphabetic()) {
                break;
            }
        }
    }
    width
}

/// The orchestrator runs with `frame` on its screen since `secs`, when a lead
/// restarted it. Everything before that is older still.
fn stands_at(rig: &Rig, frame: &str, secs: i64) {
    // The new session is as wide as the captured pane, so that no row wraps.
    let lines: Vec<&str> = frame
        .lines()
        .map(|line| line.trim_end_matches(' '))
        .collect();
    let width = lines.iter().map(|line| drawn_width(line)).max();
    let size = format!("{}x50", width.unwrap_or_default().max(80));
    rig.tmux(&["set-option", "-g", "default-size", &size]);
    fs::write(rig.root.join("question"), lines.join("\n")).expect("the vendor's frame");
    age_start(rig, secs + OLD);
    let out = restart(rig, &rig.tool.pane, "it must draw this frame");
    assert_eq!(out.0, Some(0), "SETUP: the restart: {}", words(&out));
    wait_for("the second start", || opened(rig).len() == 2);
    age_start(rig, secs);
}

/// The leg carried out the automatic restart number `orders`, see [`one_restart`].
fn restarted_by_ae(rig: &Rig, orders: usize, out: &Out) -> [String; 2] {
    assert_eq!(out.0, Some(0), "it is carried out: {}", words(out));
    one_restart(rig, orders)
}

/// The last restart was one automatic order of the watching session, told once.
/// Returns the texts of its result row and of the owner's notice.
fn one_restart(rig: &Rig, orders: usize) -> [String; 2] {
    let own = |action: &str| {
        let mut found = rows(rig, action);
        found.retain(|row| row.actor == ACTOR);
        assert_eq!(found.len(), orders, "one {action} row each: {found:?}");
        found.pop().expect("the last row")
    };
    let (order, result) = (own(ORDER), own(RESULT));
    assert_eq!(order.reference, result.reference, "the result of its order");
    assert_eq!(result.outcome.as_deref(), Some("restarted"));
    assert!(
        summary(&order).contains(&rig.home),
        "the watching session is named: {order:?}"
    );
    let mut told = rows(rig, "chat");
    told.retain(|row| row.actor.starts_with("ae:") && row.reference == order.reference);
    assert_eq!(told.len(), 1, "one notice for the owner: {told:?}");
    let notice = summary(&told[0]);
    assert!(
        notice.contains(&rig.home) && notice.to_lowercase().contains("restarted"),
        "who acted and the result: {notice}"
    );
    [summary(&result).to_owned(), notice.to_owned()]
}

/// The files of the conversation `id` in the tool's store, with their bytes.
fn transcripts(rig: &Rig, id: &str) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut open = vec![rig.root.join("claude-home/projects")];
    while let Some(dir) = open.pop() {
        for path in fs::read_dir(&dir).expect("the store").flatten() {
            let path = path.path();
            if path.is_dir() {
                open.push(path);
            } else if path.to_string_lossy().contains(id) {
                let bytes = fs::read(&path).expect("a transcript");
                found.push((path, bytes));
            }
        }
    }
    found.sort();
    found
}

/// What the decision makes of the real journal when the orchestrator is absent
/// for a quarter of an hour.
fn absence(rig: &Rig) -> Option<Step> {
    let text = fs::read_to_string(journal(rig)).expect("the journal");
    let rows: Vec<Event> = text
        .lines()
        .map(|line| Event::parse_line(line).expect("a readable row"))
        .collect();
    let uuid = row(rig, "session_id");
    let now = Timestamp::now().epoch();
    let mut watch = Watch::default();
    let mut look = |secs: u64| {
        let ahead = i64::try_from(secs).expect("a short time");
        let facts = Facts {
            rows: &rows,
            uuid: &uuid,
            main: ROLE,
            now: Timestamp::from_epoch(now + ahead),
            awake: Duration::from_secs(secs),
            session: Session::Absent,
        };
        decide(&facts, &mut watch).map(|due| due.step)
    };
    assert_eq!(look(0), None, "the first look never acts");
    look(15 * 60)
}

fn untouched(rig: &Rig, why: &str, act: impl FnOnce() -> Out) {
    let (before, questions) = (facts(rig), rows(rig, QUESTION_ACTION).len());
    let out = act();
    assert_eq!(facts(rig), before, "{why}: {}", words(&out));
    assert_eq!(
        rows(rig, QUESTION_ACTION).len(),
        questions,
        "{why}: no question"
    );
}

/// The question reaches the main seat as one short turn, and only once.
#[test]
fn the_question_is_journaled_and_typed_to_the_main_seat() {
    let (rig, _) = silent("idle-question");
    let drawn = screen(&rig);
    assert_eq!(
        occupancy(&drawn, InputModel::BorderDelimited),
        Occupancy::Idle,
        "SETUP: an empty box: {drawn}"
    );
    let typed = rig.root.join("typed");
    fs::write(&typed, "").expect("let the tool record its input");
    let out = takes(&rig, Step::Question, Cause::Silent);
    let asked = rows(&rig, QUESTION_ACTION);
    assert_eq!(asked.len(), 1, "one question row: {}", words(&out));
    assert_eq!(asked[0].actor, ACTOR);
    assert!(
        summary(&asked[0]).contains(&rig.home),
        "the watching session is named: {:?}",
        asked[0]
    );
    assert!(
        asked[0].reference.as_deref().is_some_and(|id| id != "-"),
        "a ref of its own"
    );
    let told = rows(&rig, QUESTION_RESULT_ACTION);
    assert_eq!(told.len(), 1, "one result: {}", words(&out));
    assert_eq!(told[0].outcome.as_deref(), Some(DELIVERED), "it was typed");
    // The tool reads its input a moment later. The last key is Enter.
    wait_for("the typed turn", || {
        fs::read_to_string(&typed).is_ok_and(|text| text.ends_with('\r'))
    });
    let text = fs::read_to_string(&typed).expect("the typed turn");
    let lower = text.to_lowercase();
    assert!(
        lower.contains("health check") && lower.contains("state"),
        "what it is and how to answer: {text}"
    );

    // The same decision a second time has lost its basis.
    let start = start_of(&rig);
    untouched(&rig, "a stale decision", || {
        let tail = ["question", "silent", "-", &start, "-", "-", "0"];
        ends(leg_of(&rig, &rig.tool.dir, tail))
    });
}

#[test]
fn a_question_that_cannot_be_delivered_starts_no_grace() {
    let (rig, _) = conversation("idle-undelivered");
    stands_at(&rig, QUESTION, HOURS);
    answers(&rig);
    age_files(&rig, 100 * 60);
    owner_asked(&rig, 40 * 60);
    let out = takes(&rig, Step::Question, Cause::Silent);
    let (asked, told) = (
        rows(&rig, QUESTION_ACTION),
        rows(&rig, QUESTION_RESULT_ACTION),
    );
    assert_eq!(asked.len(), 1, "it is journaled: {}", words(&out));
    assert_eq!(told.len(), 1, "with its result: {}", words(&out));
    assert_eq!(told[0].reference, asked[0].reference, "of this question");
    assert_eq!(told[0].outcome.as_deref(), Some(REFUSED), "at a dialog");
    age_files(&rig, QUARTER);
    untouched(&rig, "a refused question", || {
        let seen = ["-", "blocked", "900"];
        ends(leg_after(&rig, Step::Restart, Cause::Silent, seen))
    });
    tool_lives(&rig, 2, "the seat at the dialog");
}

#[test]
fn the_restart_resumes_the_conversation_and_is_told_once() {
    let (rig, id) = unanswered("idle-restart");
    let (before, uuid) = (facts(&rig), row(&rig, "session_id"));
    let out = takes(&rig, Step::Restart, Cause::Silent);
    let [_, notice] = restarted_by_ae(&rig, 1, &out);
    assert!(
        notice.to_lowercase().contains("silent") || notice.contains("no sign of life"),
        "why ae acted: {notice}"
    );
    let after = facts(&rig);
    assert_ne!(after.live, before.live, "it is another start");
    assert_eq!(after.starts, before.starts + 1, "one start");
    assert_eq!(after.stops, before.stops + 1, "one stop");
    assert!(
        rows(&rig, "stop-request")
            .last()
            .is_some_and(|stop| stop.actor == ACTOR),
        "the stop is the watchdog's, not a person's"
    );
    let order = rows(&rig, ORDER).pop().expect("the order").reference;
    for action in ["stop-request", "stop-result"] {
        let stop = rows(&rig, action).pop().expect("the stop");
        assert_eq!(stop.reference, order, "the {action} names its order");
    }
    assert_eq!(row(&rig, "session_id"), uuid, "the same session");
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

#[test]
fn two_watchdogs_at_once_give_one_question_and_one_restart() {
    let (rig, _) = silent("idle-two");
    let legs = [(); 2].map(|()| leg(&rig, Step::Question, Cause::Silent));
    for leg in legs {
        ends(leg);
    }
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 1, "one question");

    age_files(&rig, QUARTER);
    let before = facts(&rig);
    let legs = [(); 2].map(|()| leg(&rig, Step::Restart, Cause::Silent));
    for leg in legs {
        ends(leg);
    }
    let after = facts(&rig);
    assert_eq!(after.stops, before.stops + 1, "one stop");
    assert_eq!(after.starts, before.starts + 1, "one start");
    assert_eq!(rows(&rig, ORDER).len(), 1, "one order");
    tool_lives(&rig, 2, "the one restart");
}

#[test]
fn an_answer_before_the_stop_saves_the_orchestrator() {
    let (rig, _) = unanswered("idle-answer");
    answers(&rig);
    untouched(&rig, "an answer before the leg", || {
        takes(&rig, Step::Restart, Cause::Silent)
    });
    tool_lives(&rig, 1, "the answered question");

    // The leg already waits for the lifecycle lock when the answer comes.
    let (rig, _) = unanswered("idle-late-answer");
    let lock = hold_lifecycle(&rig);
    untouched(&rig, "an answer at the last moment", || {
        let mut child = leg(&rig, Step::Restart, Cause::Silent);
        waits_at_the_lock(&rig, &mut child);
        answers(&rig);
        drop(lock);
        ends(child)
    });
    tool_lives(&rig, 1, "the late answer");
}

#[test]
fn a_decision_on_another_start_stops_nothing() {
    let (rig, _) = unanswered("idle-other-start");
    let judged = start_of(&rig);
    let (server, pane) = judged.rsplit_once(':').expect("a pane");
    let (server, created) = server.rsplit_once(':').expect("a creation time");
    for other in [
        format!("{server}:{created}:%99"),
        format!("{server}:17:{pane}"),
    ] {
        untouched(&rig, "another start", || {
            let basis = basis(&rig);
            let tail = ["restart", "silent", &basis, &other, "-", "idle", "900"];
            ends(leg_of(&rig, &rig.tool.dir, tail))
        });
    }
    tool_lives(&rig, 1, "the other start");
}

#[test]
fn a_fault_that_is_gone_stops_nothing() {
    let (rig, _) = silent("idle-fault-gone");
    for cause in [Cause::Dead, Cause::Blocked] {
        untouched(&rig, cause.word(), || takes(&rig, Step::Restart, cause));
    }
    untouched(&rig, "a session that runs", || {
        takes(&rig, Step::Start, Cause::Absent)
    });
    tool_lives(&rig, 1, "the healthy seat");
}

/// The recorded conversation is readable and hangs again: only another
/// conversation gets the seat out of it.
#[test]
fn a_start_that_hangs_twice_gets_another_conversation() {
    let (rig, id) = conversation("idle-hang");
    stands_at(&rig, QUESTION, QUARTER);
    let out = takes(&rig, Step::Restart, Cause::Blocked);
    restarted_by_ae(&rig, 1, &out);
    assert_eq!(tool_lives(&rig, 3, "the first one"), format!("resume {id}"));

    age_start(&rig, QUARTER);
    let old = transcripts(&rig, &id);
    assert_eq!(old.len(), 1, "SETUP: the old conversation is readable");
    let out = takes(&rig, Step::RestartNew, Cause::Blocked);
    let [result, notice] = restarted_by_ae(&rig, 2, &out);
    let last = tool_lives(&rig, 4, "the second one");
    assert!(
        last.starts_with("new ") && !last.contains(&id),
        "another conversation: {last}"
    );
    assert!(result.contains(&id), "the result names it: {result}");
    assert!(notice.contains(&id), "the notice names it: {notice}");
    let order = rows(&rig, ORDER).pop().expect("the last order");
    assert_eq!(order.outcome.as_deref(), Some(NEW_CONVERSATION));
    assert_eq!(transcripts(&rig, &id), old, "the old files are untouched");
}

#[test]
fn a_dead_tool_is_restarted() {
    let (rig, id) = silent("idle-dead");
    let shell = role_pane(&rig);
    let tool = tool_pid(&rig);
    assert!(signal("-KILL", &tool), "SETUP: kill the tool");
    wait_for("the end of the tool", || !signal("-0", &tool));
    let front = "#{pane_current_command}";
    let read = rig.tmux(&["display-message", "-p", "-t", &shell, front]);
    assert_ne!(read.trim(), "claude", "SETUP: the pane lost its tool");
    let out = takes(&rig, Step::Restart, Cause::Dead);
    restarted_by_ae(&rig, 1, &out);
    assert_eq!(tool_lives(&rig, 2, "the new tool"), format!("resume {id}"));
}

/// `frame` with a reset in five days in place of `named`, so that no passed reset
/// time can decide a test.
fn resets_later(frame: &str, named: &str) -> String {
    let reset = Timestamp::from_epoch(Timestamp::now().epoch() + 5 * 86_400).to_string();
    let month: usize = reset[5..7].parse().expect("a month");
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let day = reset[8..10].trim_start_matches('0');
    assert!(frame.contains(named), "SETUP: the frame names {named}");
    let time = if named == "12am" { " at 12am" } else { "" };
    frame.replace(named, &format!("{} {day}{time}", months[month - 1]))
}

/// [`LIMIT_ROW`] after the limit ended: the seat did another turn and rests, and
/// the footer no longer tells of a limit. As on a real screen, that turn follows the
/// limited one and takes the blank rows above the box, so the limit row stays in view.
fn limit_of_long_ago() -> String {
    let frame = resets_later(LIMIT_ROW, "12am");
    let mut lines: Vec<&str> = frame.lines().collect();
    lines.retain(|line| !line.contains("⚠ Usage limit") && !line.contains("Continuing auto"));
    let rule = lines
        .iter()
        .position(|line| line.starts_with('─'))
        .expect("SETUP: the rule above the box");
    let limited = lines
        .iter()
        .position(|line| line.contains(" · done "))
        .expect("SETUP: the end of the limited turn");
    lines.splice(
        limited + 1..rule,
        [
            "",
            "❯ continue",
            "",
            "⏺ The work is done.",
            "",
            "✻ Baked for 3s · done 11:30 AM",
            "",
            "",
        ],
    );
    lines.join("\n")
}

/// Whether the limit on `frame` stands, by ae's reader of the rows after it. The
/// row itself must still be on the screen.
fn limit_stands(frame: &str) -> bool {
    assert!(
        limit_notice(frame, "claude").is_some(),
        "SETUP: a limit row is drawn"
    );
    limit_standing(frame, "claude") == LimitStanding::Stands
}

#[test]
fn a_limit_that_stands_at_the_last_look_stops_nothing() {
    let row = resets_later(LIMIT_ROW, "12am");
    assert!(limit_stands(&row), "SETUP: this limit stands");
    for (tag, frame) in [
        ("idle-limit", resets_later(LIMIT, "Dec 23")),
        ("idle-limit-row", row),
    ] {
        let (rig, _) = unanswered_at(tag, &frame, HOURS);
        untouched(&rig, "a limit that stands", || takes_limited(&rig));
        tool_lives(&rig, 1, "the limited seat");
    }
}

/// [`LIMIT_ROW`] with the reset `named`, in the zone of the tmux server.
fn limit_until(named: &str) -> String {
    let frame = LIMIT_ROW
        .replace("12am", named)
        .replace(" (Europe/Berlin)", "");
    assert!(limit_stands(&frame), "SETUP: this limit stands");
    frame
}

/// The seat runs since `secs` and left a question of a quarter of an hour ago
/// unanswered. Then its limit came, which `frame` shows.
fn unanswered_at(tag: &str, frame: &str, secs: i64) -> (Rig, String) {
    let (rig, id) = conversation(tag);
    age_start(&rig, secs);
    was_asked(&rig);
    let end = frame.lines().rfind(|line| !line.trim().is_empty());
    draws(&rig, frame, end.expect("SETUP: a frame").trim());
    (rig, id)
}

fn takes_limited(rig: &Rig) -> Out {
    let seen = ["-", "limit", "900"];
    ends(leg_after(rig, Step::Restart, Cause::Silent, seen))
}

/// The leg reads the same journal as the decision: it neither ends the hold early
/// nor refuses the restart when the five hours are over.
#[test]
fn the_leg_counts_the_five_hours_of_an_unreadable_reset_from_the_journal() {
    let (rig, id) = unanswered_at("idle-five-hours", &limit_until("soon"), 301 * 60);
    let kept = fs::read_to_string(journal(&rig)).expect("the journal");
    owner_asked(&rig, 600);
    untouched(&rig, "a request of ten minutes ago", || takes_limited(&rig));
    fs::write(journal(&rig), kept).expect("the journal without the request");
    let out = takes_limited(&rig);
    restarted_by_ae(&rig, 1, &out);
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// The full hour before the last one lies after the start of the seat, so it has
/// passed and is not the one of tomorrow.
#[test]
fn the_leg_restarts_when_a_reset_without_a_date_has_passed() {
    let probe = Rig::new("idle-hour");
    let hour = probe.tmux(&["display-message", "-p", "%H"]);
    let hour: u32 = hour.trim().parse().expect("SETUP: the local hour");
    let passed = (hour + 23) % 24;
    let half = if passed < 12 { "am" } else { "pm" };
    let named = format!("{}{half}", (passed + 11) % 12 + 1);
    let (rig, id) = unanswered_at("idle-undated", &limit_until(&named), HOURS);
    let out = takes_limited(&rig);
    restarted_by_ae(&rig, 1, &out);
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// A strict record allows only its conversation, and that one is gone. The second
/// attempt gives it up instead of refusing for ever.
#[test]
fn a_crashed_seat_that_cannot_resume_gets_a_new_conversation_at_the_second_attempt() {
    let (rig, id) = silent("idle-strict");
    break_store(&rig);
    fs::write(
        ae::run::must_resume_marker(&role_dir(&rig), "main"),
        format!("{id} {}\n", row(&rig, "launch_id.main")),
    )
    .expect("the strict resume record");
    rig.tmux(&["kill-session", "-t", "=orchestrator"]);
    assert_eq!(absence(&rig), Some(Step::Start), "the crash is due");
    let out = takes(&rig, Step::Start, Cause::Absent);
    assert!(live(&rig).is_none(), "it cannot resume: {}", words(&out));
    let refused = rows(&rig, RESULT).pop().expect("the first result");
    assert_eq!(refused.outcome.as_deref(), Some(NO_RESUME));

    assert_eq!(absence(&rig), Some(Step::Start), "it is due again");
    let out = takes(&rig, Step::Start, Cause::Absent);
    let last = tool_lives(&rig, 2, "the second attempt");
    assert!(
        last.starts_with("new ") && !last.contains(&id),
        "a new conversation: {last}: {}",
        words(&out)
    );
    let order = rows(&rig, ORDER).pop().expect("the last order");
    assert_eq!(order.outcome.as_deref(), Some(NEW_CONVERSATION));
    let result = rows(&rig, RESULT).pop().expect("the last result");
    assert!(summary(&result).contains(&id), "the result names it");
    let told = rows(&rig, "chat")
        .into_iter()
        .filter(|row| row.reference == order.reference)
        .any(|row| row.actor.starts_with("ae:") && summary(&row).contains(&id));
    assert!(told, "the notice names the lost conversation");
}

#[test]
fn a_crash_of_the_leg_after_its_stop_is_repaired_by_the_next_one() {
    let (rig, id) = unanswered("idle-torn");
    arm(&rig, "crash-new");
    let out = takes(&rig, Step::Restart, Cause::Silent);
    assert_ne!(out.0, Some(0), "SETUP: the leg died: {}", words(&out));
    assert!(live(&rig).is_none(), "SETUP: the orchestrator is stopped");
    assert_eq!(
        rows(&rig, ORDER).len(),
        1,
        "the order stands before the stop"
    );
    assert_eq!(absence(&rig), Some(Step::Start), "the absence is due");
    let out = takes(&rig, Step::Start, Cause::Absent);
    assert!(live(&rig).is_some(), "it runs again: {}", words(&out));
    assert_eq!(tool_lives(&rig, 2, "the repair"), format!("resume {id}"));
}

#[test]
fn a_crashed_session_is_started_and_a_stopped_one_is_left_alone() {
    let (rig, id) = silent("idle-crash");
    rig.tmux(&["kill-session", "-t", "=orchestrator"]);
    assert_eq!(absence(&rig), Some(Step::Start), "the crash is due");
    let out = takes(&rig, Step::Start, Cause::Absent);
    assert!(live(&rig).is_some(), "it runs again: {}", words(&out));
    assert_eq!(tool_lives(&rig, 2, "the start"), format!("resume {id}"));

    stop_role(&rig);
    assert_eq!(absence(&rig), None, "a person stopped it");
    untouched(&rig, "stopped on purpose", || {
        takes(&rig, Step::Start, Cause::Absent)
    });
}

/// The rows that a real failed restart of a lead leaves behind.
#[test]
fn a_failed_restart_of_a_lead_is_repaired() {
    let (rig, id) = silent("idle-lead-failed");
    arm(&rig, "fail-new");
    let out = restart(&rig, &rig.tool.pane, "it hangs");
    assert_eq!(out.0, Some(1), "SETUP: no start: {}", words(&out));
    assert!(live(&rig).is_none(), "SETUP: the orchestrator is stopped");
    fs::remove_file(shim(&rig).join("fail-new")).expect("tmux works again");
    assert_eq!(absence(&rig), Some(Step::Start), "the absence is due");
    let out = takes(&rig, Step::Start, Cause::Absent);
    assert!(live(&rig).is_some(), "it runs again: {}", words(&out));
    assert_eq!(tool_lives(&rig, 2, "the repair"), format!("resume {id}"));
}

/// Every crash is repaired, and the owner hears of the loop once in three hours.
#[test]
fn a_loop_of_crashes_gives_one_notice_in_three_hours() {
    let (rig, _) = silent("idle-crash-loop");
    let told = || {
        let orders = rows(&rig, ORDER);
        rows(&rig, "chat")
            .iter()
            .filter(|row| row.actor.starts_with("ae:"))
            .filter(|row| orders.iter().any(|order| order.reference == row.reference))
            .count()
    };
    for (starts, notices) in [(2, 1), (3, 1), (4, 2)] {
        if starts == 4 {
            age_files(&rig, HOURS);
        }
        rig.tmux(&["kill-session", "-t", "=orchestrator"]);
        let out = takes(&rig, Step::Start, Cause::Absent);
        tool_lives(&rig, starts, "a start after a crash");
        assert_eq!(rows(&rig, RESULT).len(), starts - 1, "{}", words(&out));
        assert_eq!(told(), notices, "the notices after start {starts}");
    }
}

#[test]
fn the_restart_brings_a_new_watchdog_of_the_orchestrator() {
    let (rig, _) = conversation("idle-both");
    stands_at(&rig, QUESTION, QUARTER);
    let out = run(&rig, None, &["watchdog", "start", ROLE]);
    assert_eq!(out.0, Some(0), "SETUP: its watchdog: {}", words(&out));
    let pid = || {
        fs::read_to_string(role_dir(&rig).join(".watchdog.pid"))
            .unwrap_or_default()
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    wait_for("the first watchdog", || signal("-0", &pid()));
    let old = pid();
    let out = takes(&rig, Step::Restart, Cause::Blocked);
    restarted_by_ae(&rig, 1, &out);
    tool_lives(&rig, 3, "the seat");
    wait_for("the new watchdog", || pid() != old && signal("-0", &pid()));
    wait_for("the end of the old watchdog", || !signal("-0", &old));
}

#[test]
fn the_leg_does_nothing_when_the_setting_or_the_environment_forbids_it() {
    let (rig, _) = silent("idle-off");
    let config = rig.root.join("config");
    let on = fs::read_to_string(&config).expect("the global config");
    for value in ["off", "maybe"] {
        let line = format!("[workspace]\nauto_restart_orchestrator = {value}\n");
        fs::write(&config, on.replace("[workspace]\n", &line)).expect("the setting");
        untouched(&rig, value, || takes(&rig, Step::Question, Cause::Silent));
    }
    fs::write(&config, &on).expect("the setting is absent");
    untouched(&rig, "AE_NO_AUTOSTART=1", || {
        let start = start_of(&rig);
        let tail = ["question", "silent", "-", &start, "-", "-", "0"];
        let mut cmd = private(ae(), &rig, None);
        cmd.arg("_orchestrator-idle").arg(&rig.tool.dir).args(tail);
        ends(cmd.spawn().expect("the leg"))
    });
    // The orchestrator's own watchdog never acts either.
    untouched(&rig, "its own watchdog", || {
        let start = start_of(&rig);
        let tail = ["question", "silent", "-", &start, "-", "-", "0"];
        ends(leg_of(&rig, &role_dir(&rig), tail))
    });
    takes(&rig, Step::Question, Cause::Silent);
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 1, "control: it is due");
}

#[test]
fn an_invalid_setting_is_named_by_the_doctor() {
    let rig = plain("idle-doctor");
    let config = rig.root.join("config");
    let on = fs::read_to_string(&config).expect("the global config");
    let doctor = || words(&run(&rig, None, &["doctor"]));
    let names = |text: &str| {
        text.lines()
            .any(|line| line.contains("auto_restart_orchestrator") && line.contains("maybe"))
    };
    assert!(!names(&doctor()), "control: nothing to say");
    let line = "[workspace]\nauto_restart_orchestrator = maybe\n";
    fs::write(&config, on.replace("[workspace]\n", line)).expect("the setting");
    let text = doctor();
    assert!(names(&text), "the invalid value is named: {text}");
}

/// The watchdog of the session at `dir`, driven one cycle at a time.
struct Watchdog {
    _daemon: OwnedChild,
    stepper: Stepper,
}

/// How long the tests wait for a restart that a cycle started: it stops, starts
/// and proves the tool.
const RESTART_BOUND: Duration = Duration::from_mins(1);

/// Each cycle of [`watchdog`] is five awake minutes for its watch of the
/// orchestrator, so every cycle looks and three of them are the grace.
const FIVE_MINUTES: &str = "300";
/// Twelve of these are the three hours that protect a seat.
const FIFTEEN_MINUTES: &str = "900";

fn watchdog(rig: &Rig, dir: &Path, on: bool) -> Watchdog {
    watchdog_by(rig, dir, on, FIVE_MINUTES)
}

/// The watchdog whose every cycle is `awake` more seconds of an awake machine.
fn watchdog_by(rig: &Rig, dir: &Path, on: bool, awake: &str) -> Watchdog {
    // A killed daemon's waiter stays on its channel, so each has one of its own.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let channel = format!("idle-step-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let mut cmd = private(ae(), rig, None);
    cmd.arg("_watchdog-run")
        .arg(dir)
        .args(["--interval", "1", "--idle-nudge-secs", "0"])
        .args(["--tg-supervise-secs", "0", "--step-channel", &channel])
        .args(["--awake-step-secs", awake])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if on {
        cmd.env_remove("AE_NO_AUTOSTART");
    }
    let daemon = cmd.spawn().expect("the watchdog");
    let mut stepper = Stepper::new(&rig.socket, &channel);
    stepper.ready();
    Watchdog {
        _daemon: daemon,
        stepper,
    }
}

/// The cycles go on, and no question comes from any of them. A leg that they
/// started would have written its row by the end of the wait.
fn asks_nothing(rig: &Rig, dir: &Path, on: bool, why: &str) {
    let mut watch = watchdog(rig, dir, on);
    watch.stepper.steps(2);
    std::thread::sleep(Duration::from_secs(3));
    let text = fs::read_to_string(journal(rig)).unwrap_or_default();
    assert!(!text.contains(QUESTION_ACTION), "{why}");
}

#[test]
fn the_watchdog_of_another_session_asks_in_its_first_cycle_and_only_once() {
    let (rig, _) = silent("idle-cycle");
    let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, DELIVERED);
    watch.stepper.steps(2);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 1, "one question");
    tool_lives(&rig, 1, "a question stops nothing");
}

/// The orders that ae's own watchdog gave.
fn own_orders(rig: &Rig) -> usize {
    let mut orders = rows(rig, ORDER);
    orders.retain(|order| order.actor == ACTOR);
    orders.len()
}

/// The next cycle starts the restart, and nobody but the watchdog has a hand in
/// it. Before that, `quiet` cycles order nothing.
fn cycles_restart(rig: &Rig, watch: &mut Watchdog, quiet: u64) {
    watch.stepper.steps(quiet);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(own_orders(rig), 0, "the grace is not over");
    watch.stepper.step();
    let until = Instant::now() + RESTART_BOUND;
    while !rows(rig, RESULT).iter().any(|row| row.actor == ACTOR) {
        assert!(Instant::now() < until, "the cycle restarts the seat");
        std::thread::sleep(Duration::from_millis(50));
    }
    one_restart(rig, 1);
}

#[test]
fn the_cycles_of_a_watchdog_restart_a_seat_that_does_not_answer() {
    let (rig, id) = silent("idle-cycle-silent");
    let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, DELIVERED);
    // The first of these sees the question, and ten awake minutes follow it.
    cycles_restart(&rig, &mut watch, 3);
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 1, "one question");
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

#[test]
fn the_cycles_of_a_watchdog_restart_a_seat_that_hangs_at_a_prompt() {
    let (rig, id) = conversation("idle-cycle-blocked");
    stands_at(&rig, QUESTION, QUARTER);
    // The first cycle sees the prompt, and ten awake minutes follow it.
    let mut watch = watchdog(&rig, &rig.tool.dir, true);
    cycles_restart(&rig, &mut watch, 2);
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 0, "without a question");
    assert_eq!(tool_lives(&rig, 3, "the restart"), format!("resume {id}"));
}

/// The limit ended and its row is still on the screen. The row names a reset that
/// lies ahead, so only what follows the row tells that it is old.
#[test]
fn an_old_limit_row_does_not_hold_the_restart_of_a_silent_seat() {
    let frame = limit_of_long_ago();
    assert!(!limit_stands(&frame), "SETUP: a turn followed the limit");
    let (rig, id) = conversation("idle-old-limit");
    stands_at(&rig, &frame, HOURS);
    let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, DELIVERED);
    cycles_restart(&rig, &mut watch, 3);
    assert_eq!(tool_lives(&rig, 3, "the restart"), format!("resume {id}"));
}

#[test]
fn an_old_limit_row_does_not_hold_the_restart_of_a_blocked_seat() {
    let frame = resets_later(LIMIT_ROW_AND_QUESTION, "Dec 23");
    assert!(
        !limit_stands(&frame),
        "SETUP: a question followed the limit"
    );
    let (rig, id) = conversation("idle-old-limit-prompt");
    stands_at(&rig, &frame, QUARTER);
    let mut watch = watchdog(&rig, &rig.tool.dir, true);
    cycles_restart(&rig, &mut watch, 2);
    assert_eq!(tool_lives(&rig, 3, "the restart"), format!("resume {id}"));
}

/// [`QUEUED`] when its turn has run for `minutes`.
fn queued(minutes: u64) -> String {
    let time = format!("Ruminating… ({minutes}m 5s · ↓ 3.0k tokens)");
    let frame = QUEUED.replace("Ruminating…", &time);
    assert!(frame.contains(&time), "SETUP: the row of the turn");
    frame
}

/// The turn goes on under the queued message and draws its new time.
fn turn_goes_on(rig: &Rig, minutes: u64) {
    draws(rig, &queued(minutes), &format!("({minutes}m 5s"));
    let drawn = screen(rig);
    assert_eq!(
        classify(&drawn, ToolKind::Claude),
        HarnessState::Unknown,
        "SETUP: the queued message hides the turn: {drawn}"
    );
}

/// Each of `cycles` cycles finds the turn further on, and none orders a restart.
/// The hash of the frame that a cycle hands to the leg.
fn hash(rig: &Rig) -> String {
    let pane = role_pane(rig);
    frame_hash(&rig.tmux(&["capture-pane", "-p", "-t", &pane]))
}

/// A turn runs since `minutes` while a shell runs in the background. Composed of
/// the measured frame of a turn and the measured cell of a shell.
fn turn_beside_a_shell(rig: &Rig, minutes: u64) {
    let (modes, time) = ("on (shift+tab to cycle) ·", format!("({minutes}m 5s"));
    for part in [modes, "(1s"] {
        assert_eq!(TURN.matches(part).count(), 1, "SETUP: one {part}: {TURN}");
    }
    let frame = TURN.replace(modes, "on · 1 shell ·").replace("(1s", &time);
    draws(rig, &frame, "1 shell · esc to interrupt");
    let drawn = screen(rig);
    assert_eq!(
        classify(&drawn, ToolKind::Claude),
        HarnessState::Busy,
        "SETUP: a running turn: {drawn}"
    );
    assert!(
        drawn.contains(&time),
        "SETUP: the time of the turn: {drawn}"
    );
}

fn works_through(rig: &Rig, watch: &mut Watchdog, cycles: u64) {
    for cycle in 1..=cycles {
        turn_goes_on(rig, cycle * 5);
        watch.stepper.step();
    }
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(own_orders(rig), 0, "the running turn protects the seat");
}

/// The first cycle of a new watchdog asks, and the tool's box has this `outcome`.
fn first_cycle_asks(rig: &Rig, awake: &str, outcome: &str) -> Watchdog {
    let watch = watchdog_by(rig, &rig.tool.dir, true, awake);
    let wanted = format!("\"outcome\":\"{outcome}\"");
    wait_for("the result of the question", || {
        fs::read_to_string(journal(rig)).is_ok_and(|text| {
            text.lines()
                .any(|line| line.contains(QUESTION_RESULT_ACTION) && line.contains(&wanted))
        })
    });
    watch
}

/// One of the next `cycles` orders the automatic restart number `count` and gives
/// its result, which is returned.
fn result_comes(rig: &Rig, watch: &mut Watchdog, count: usize, cycles: u64) -> Event {
    let results = || {
        let mut found = rows(rig, RESULT);
        found.retain(|row| row.actor == ACTOR);
        found
    };
    for cycle in 1..=cycles {
        watch.stepper.step();
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(5)
            || ((cycle == cycles || own_orders(rig) == count) && begun.elapsed() < RESTART_BOUND)
        {
            let mut found = results();
            if found.len() >= count {
                return found.pop().expect("the last result");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    panic!("no result number {count} in {cycles} cycles");
}

/// `cycles` cycles go by, and none orders a restart.
fn orders_nothing(rig: &Rig, watch: &mut Watchdog, cycles: u64, why: &str) {
    watch.stepper.steps(cycles);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(own_orders(rig), 0, "{why}");
}

#[test]
fn a_start_that_works_under_a_queued_message_is_blocked_only_when_it_stands_still() {
    let (rig, id) = conversation("idle-queued-start");
    stands_at(&rig, &queued(0), QUARTER);
    let mut watch = watchdog(&rig, &rig.tool.dir, true);
    works_through(&rig, &mut watch, 4);
    // The last of these cycles saw the turn move, and ten awake minutes follow it.
    cycles_restart(&rig, &mut watch, 2);
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 0, "without a question");
    assert_eq!(tool_lives(&rig, 3, "the restart"), format!("resume {id}"));
}

/// The owner writes, and half an hour later comes the question. Then a long turn
/// runs. The grace of the question ends in minute 46.
#[test]
fn a_request_during_a_long_turn_restarts_the_seat_only_when_the_turn_stands_still() {
    let (rig, id) = conversation("idle-queued-request");
    age_start(&rig, 60 * 60);
    adds(&rig, 50 * 60, ROLE, "state", r#","ref":"working""#);
    owner_asked(&rig, 31 * 60);
    let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, DELIVERED);
    works_through(&rig, &mut watch, 5);
    cycles_restart(&rig, &mut watch, 0);
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 1, "one question");
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// The seat is silent for three hours already, but this watchdog has only begun to
/// watch it. The turn protects it for three hours of its own.
#[test]
fn a_new_watchdog_protects_a_turn_for_three_hours_that_it_watched_itself() {
    let (rig, id) = silent("idle-queued-hours");
    let mut watch = first_cycle_asks(&rig, FIFTEEN_MINUTES, DELIVERED);
    works_through(&rig, &mut watch, 11);
    turn_goes_on(&rig, 60);
    let result = result_comes(&rig, &mut watch, 1, 3);
    assert_eq!(result.outcome.as_deref(), Some("restarted"));
    one_restart(&rig, 1);
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// A shell in the background is work that only the footer of an idle screen shows.
#[test]
fn background_work_protects_the_seat_for_three_watched_hours() {
    let (rig, id) = silent("idle-background");
    let mut watch = first_cycle_asks(&rig, FIFTEEN_MINUTES, DELIVERED);
    draws_background_work(&rig);
    orders_nothing(&rig, &mut watch, 11, "the shell still runs");
    result_comes(&rig, &mut watch, 1, 3);
    let [_, notice] = one_restart(&rig, 1);
    assert!(
        notice.to_lowercase().contains("background"),
        "the owner learns what was lost: {notice}"
    );
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// The orchestrator stands idle since `secs` with a person's text in its box, as
/// `frame` shows it.
fn stands_with_a_draft(tag: &str, frame: &str, secs: i64) -> (Rig, String) {
    let (rig, id) = conversation(tag);
    stands_at(&rig, frame, secs);
    has_the_draft(&rig);
    (rig, id)
}

fn has_the_draft(rig: &Rig) {
    wait_for("the draft", || {
        let drawn = screen(rig);
        drawn.contains("a synthetic draft") && drawn.contains("(shift+tab to cycle)")
    });
}

/// [`DRAFT`] with a second row, on a seat without a status line of its own.
fn draft_of_two_rows() -> String {
    let mut lines: Vec<&str> = DRAFT.lines().collect();
    let all = lines.len();
    lines.retain(|line| !line.contains('🧠'));
    assert_eq!(lines.len() + 1, all, "SETUP: one status line");
    let at = lines.iter().rposition(|line| line.starts_with('❯'));
    lines.insert(at.expect("SETUP: a box") + 1, "  and its second row");
    lines.join("\n")
}

#[test]
fn a_draft_in_an_idle_box_is_no_blocked_start() {
    for (tag, frame) in [
        ("idle-draft-start", DRAFT.to_owned()),
        ("idle-draft-rows", draft_of_two_rows()),
    ] {
        let (rig, _) = stands_with_a_draft(tag, &frame, QUARTER);
        let mut watch = watchdog(&rig, &rig.tool.dir, true);
        watch.stepper.steps(4);
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(own_orders(&rig), 0, "{tag}: the person may still write");
        let asked = rows(&rig, QUESTION_ACTION).len();
        assert_eq!(asked, 0, "{tag}: nor is it silent");
    }
}

#[test]
fn a_draft_in_an_idle_box_of_codex_is_no_blocked_start() {
    for (tag, frame) in [
        (
            "idle-codex-row",
            include_str!("../fixtures/codex-composer/codex-typed-short-0.174.0-80x30.esc"),
        ),
        (
            "idle-codex-rows",
            include_str!("../fixtures/codex-composer/codex-idle-draft-framed-0.180.0-80x30.esc"),
        ),
    ] {
        let rig = codex(tag);
        let pane = role_pane(&rig);
        rig.tmux(&["resize-window", "-t", &pane, "-x", "80", "-y", "40"]);
        age_start(&rig, QUARTER);
        shows(&rig, frame, "warnings · f2 to view");
        let drawn = rig.tmux(&["capture-pane", "-p", "-e", "-t", &pane]);
        assert_eq!(
            occupancy(&drawn, InputModel::StyleDelimited),
            Occupancy::Occupied,
            "SETUP: the delivery reads a draft: {drawn}"
        );
        let mut watch = watchdog(&rig, &rig.tool.dir, true);
        watch.stepper.steps(4);
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(own_orders(&rig), 0, "{tag}: the person may still write");
        let asked = rows(&rig, QUESTION_ACTION).len();
        assert_eq!(asked, 0, "{tag}: nor is it silent");
    }
}

/// The dialog of a copy or a resume that a new version of the tool brings: it waits
/// for a person, and no draft may be read into its selected row.
#[test]
fn a_start_that_hangs_at_an_unknown_dialog_is_restarted() {
    // Without its title the selected row stands where the first row of a draft does.
    let title = "  This conversation was copied from another account\n\n";
    let untitled = UNKNOWN_DIALOG.replace(title, "");
    assert!(
        untitled.contains("─\n❯ 1. Resume the copy\n"),
        "SETUP: the rule lies directly above the selected row"
    );
    for (tag, frame) in [
        ("idle-unknown-dialog", UNKNOWN_DIALOG),
        ("idle-untitled-dialog", untitled.as_str()),
    ] {
        let (rig, id) = conversation(tag);
        stands_at(&rig, frame, QUARTER);
        wait_for("the dialog", || screen(&rig).contains("enter to continue"));
        let drawn = screen(&rig);
        assert!(
            human_prompt_class(&drawn, "claude").is_none()
                && classify(&drawn, ToolKind::Claude) == HarnessState::Unknown,
            "SETUP: ae does not know this dialog: {drawn}"
        );
        // The first cycle sees the dialog, and ten awake minutes follow it.
        let mut watch = watchdog(&rig, &rig.tool.dir, true);
        cycles_restart(&rig, &mut watch, 2);
        let asked = rows(&rig, QUESTION_ACTION).len();
        assert_eq!(asked, 0, "{tag}: without a question");
        assert_eq!(tool_lives(&rig, 3, tag), format!("resume {id}"));
    }
}

/// The text keeps the question out, so no grace begins. After three watched hours
/// the seat is restarted, and the owner learns that the text is lost.
#[test]
fn a_forgotten_draft_protects_a_silent_seat_for_three_watched_hours() {
    let (rig, id) = stands_with_a_draft("idle-draft-hours", DRAFT, HOURS);
    let mut watch = first_cycle_asks(&rig, FIFTEEN_MINUTES, REFUSED);
    orders_nothing(&rig, &mut watch, 11, "the person may still send it");
    assert!(
        rows(&rig, QUESTION_ACTION).len() >= 2,
        "the question is tried again"
    );
    result_comes(&rig, &mut watch, 1, 3);
    let [_, notice] = one_restart(&rig, 1);
    assert!(
        notice.to_lowercase().contains("unsent"),
        "the owner learns what was lost: {notice}"
    );
    assert_eq!(tool_lives(&rig, 3, "the restart"), format!("resume {id}"));
}

/// The seat lived fifty minutes ago, so only the waiting request brings the question.
/// It is refused, and what is not delivered has no grace that could end.
#[test]
fn a_waiting_request_behind_a_draft_brings_the_question_and_no_early_restart() {
    let (rig, _) = stands_with_a_draft("idle-draft-request", DRAFT, 60 * 60);
    adds(&rig, 50 * 60, ROLE, "state", r#","ref":"working""#);
    owner_asked(&rig, 31 * 60);
    let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, REFUSED);
    orders_nothing(&rig, &mut watch, 6, "nobody could answer the question");
    tool_lives(&rig, 2, "the seat with the draft");
}

/// A seat read as idle, blocked or merely at work would be restarted here.
#[test]
fn a_request_that_waits_at_a_codex_service_wait_restarts_nothing() {
    let rig = codex("idle-service-wait");
    age_start(&rig, 60 * 60);
    adds(&rig, 50 * 60, ROLE, "state", r#","ref":"working""#);
    owner_asked(&rig, 31 * 60);
    draws(&rig, CODEX_IDLE, "f2 to view");
    let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, DELIVERED);
    draws(&rig, SERVICE_WAIT, "the response is ready.");
    let drawn = screen(&rig);
    assert_eq!(
        classify(&drawn, ToolKind::Codex),
        HarnessState::CodexServiceWait,
        "SETUP: the menu of the vendor: {drawn}"
    );
    // The grace of the question ends in the fourth of these.
    watch.stepper.steps(5);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 1, "one question");
    assert_eq!(own_orders(&rig), 0, "the vendor still works on the request");
}

/// [`UNKNOWN_DIALOG`] with a clock that counts on.
fn dialog_at(seconds: u32) -> String {
    format!("{UNKNOWN_DIALOG} · waiting {seconds}s")
}

/// `act` runs while the leg of `step` waits for the lock behind which it stops the
/// seat, after its first look and before its last one.
fn between_the_looks(
    rig: &Rig,
    (step, cause): (Step, Cause),
    seen: Seen<'_>,
    act: impl FnOnce(),
) -> Out {
    let lock = hold_lifecycle(rig);
    let mut child = leg_after(rig, step, cause, seen);
    waits_at_the_lock(rig, &mut child);
    act();
    drop(lock);
    ends(child)
}

/// The prompt of a copy or a resume can draw a clock. It still hangs.
#[test]
fn a_clock_in_the_prompt_of_a_hanging_start_does_not_save_it() {
    let (rig, id) = conversation("idle-prompt-clock");
    stands_at(&rig, &dialog_at(1), QUARTER);
    let blocked = ["-", "blocked", "900"];
    let out = between_the_looks(&rig, (Step::Restart, Cause::Blocked), blocked, || {
        draws(&rig, &dialog_at(2), "waiting 2s");
    });
    restarted_by_ae(&rig, 1, &out);
    assert_eq!(tool_lives(&rig, 3, "the restart"), format!("resume {id}"));
}

#[test]
fn a_turn_that_begins_before_the_stop_saves_a_hanging_start() {
    let (rig, _) = conversation("idle-late-turn");
    stands_at(&rig, UNKNOWN_DIALOG, QUARTER);
    let blocked = ["-", "blocked", "900"];
    untouched(&rig, "a turn has begun", || {
        between_the_looks(&rig, (Step::Restart, Cause::Blocked), blocked, || {
            turn_goes_on(&rig, 1);
        })
    });
    tool_lives(&rig, 2, "the seat that works now");
}

/// The cycle saw a turn that stood still. Before the leg looks for the first time,
/// the turn has moved on, and both looks of the leg show the same new frame.
#[test]
fn a_frozen_turn_that_moved_on_since_the_cycle_is_not_stopped() {
    let (rig, id) = conversation("idle-thawed");
    stands_at(&rig, &queued(0), QUARTER);
    turn_goes_on(&rig, 1);
    let old = hash(&rig);
    turn_goes_on(&rig, 2);
    let new = hash(&rig);
    assert_ne!(old, new, "SETUP: another frame");
    untouched(&rig, "another frame than the cycle saw", || {
        let seen = [old.as_str(), "working", "900"];
        ends(leg_after(&rig, Step::Restart, Cause::Blocked, seen))
    });
    tool_lives(&rig, 2, "the turn that moved on");

    let seen = [new.as_str(), "working", "900"];
    let out = ends(leg_after(&rig, Step::Restart, Cause::Blocked, seen));
    restarted_by_ae(&rig, 1, &out);
    assert_eq!(
        tool_lives(&rig, 3, "the frozen one"),
        format!("resume {id}")
    );
}

/// The turn changes while the leg waits for the lock, after a first look that saw
/// the frame of the cycle. Until 180 watched minutes that saves the seat, and a
/// shell beside the turn saves it even when the frame stands still. From then on
/// it is enough that the seat still works, also when the frame changed before the
/// first look.
#[test]
fn a_turn_that_changes_is_stopped_only_after_three_watched_hours() {
    type GoesOn = fn(&Rig, u64);

    let works: [(&str, &str, GoesOn); 2] = [
        ("idle-long-turn", "working", turn_goes_on),
        ("idle-long-both", "working-background", turn_beside_a_shell),
    ];
    let silent = (Step::Restart, Cause::Silent);
    for (tag, state, goes_on) in works {
        let (rig, _) = unanswered(&format!("{tag}-179"));
        goes_on(&rig, 1);
        let shown = hash(&rig);
        untouched(&rig, "minute 179", || {
            let seen = [shown.as_str(), state, "10740"];
            if state == "working-background" {
                return ends(leg_after(&rig, silent.0, silent.1, seen));
            }
            between_the_looks(&rig, silent, seen, || {
                goes_on(&rig, 2);
                assert_ne!(shown, hash(&rig), "SETUP: another frame");
            })
        });
        tool_lives(&rig, 1, "minute 179");

        let (rig, id) = unanswered(&format!("{tag}-180"));
        goes_on(&rig, 1);
        let old = hash(&rig);
        goes_on(&rig, 2);
        assert_ne!(old, hash(&rig), "SETUP: another frame");
        let seen = [old.as_str(), state, "10800"];
        let out = between_the_looks(&rig, silent, seen, || goes_on(&rig, 3));
        let [_, notice] = restarted_by_ae(&rig, 1, &out);
        let notice = notice.to_lowercase();
        assert!(notice.contains("turn"), "{tag}: what was lost: {notice}");
        assert_eq!(
            notice.contains("background"),
            state == "working-background",
            "{tag}: what was lost: {notice}"
        );
        assert_eq!(tool_lives(&rig, 2, tag), format!("resume {id}"));
    }
}

/// The grace of the question is over and the seat was idle in the cycle and in the
/// first look of the leg. Work that begins before the stop, or a text that a person
/// types, protects it, although it is silent for three hours.
#[test]
fn work_that_begins_before_the_stop_saves_a_silent_seat() {
    type Begins = fn(&Rig);

    let silent = (Step::Restart, Cause::Silent);
    let works: [(&str, Begins); 3] = [
        ("idle-new-draft", |rig| {
            draws(rig, DRAFT, "a synthetic draft");
            has_the_draft(rig);
        }),
        ("idle-new-turn", |rig| turn_goes_on(rig, 1)),
        ("idle-new-shell", draws_background_work),
    ];
    for (tag, work) in works {
        let (rig, _) = unanswered(tag);
        untouched(&rig, tag, || {
            between_the_looks(&rig, silent, IDLE, || work(&rig))
        });
        tool_lives(&rig, 1, tag);
    }

    let rig = codex("idle-new-wait");
    draws(&rig, CODEX_IDLE, "f2 to view");
    age_start(&rig, HOURS);
    was_asked(&rig);
    untouched(&rig, "a service wait", || {
        between_the_looks(&rig, silent, IDLE, || {
            draws(&rig, SERVICE_WAIT, "the response is ready.");
        })
    });
}

/// Neither an idle seat with work in the background nor a hanging start may be
/// stopped by a leg that cannot see it.
#[test]
fn a_leg_that_cannot_read_the_screen_stops_nothing() {
    let (rig, _) = unanswered("idle-unread");
    draws_background_work(&rig);
    arm(&rig, "fail-capture");
    untouched(&rig, "a silent seat", || {
        takes(&rig, Step::Restart, Cause::Silent)
    });
    tool_lives(&rig, 1, "the silent seat");

    let (rig, _) = conversation("idle-unread-start");
    stands_at(&rig, QUESTION, QUARTER);
    arm(&rig, "fail-capture");
    untouched(&rig, "a hanging start", || {
        takes(&rig, Step::Restart, Cause::Blocked)
    });
    tool_lives(&rig, 2, "the hanging start");
}

/// The first look of the leg was complete. Behind the lock the screen looks the
/// same, but ae cannot read the process of the seat any more.
#[test]
fn a_failed_process_probe_behind_the_lock_stops_nothing() {
    for (tag, cause, seen, starts) in [
        ("idle-unprobed", Cause::Silent, IDLE, 1),
        (
            "idle-unprobed-start",
            Cause::Blocked,
            ["-", "blocked", "900"],
            2,
        ),
    ] {
        let rig = if cause == Cause::Silent {
            unanswered(tag).0
        } else {
            let (rig, _) = conversation(tag);
            stands_at(&rig, QUESTION, QUARTER);
            rig
        };
        untouched(&rig, tag, || {
            between_the_looks(&rig, (Step::Restart, cause), seen, || {
                arm(&rig, "fail-probe");
            })
        });
        tool_lives(&rig, starts, tag);
    }
}

#[test]
fn a_screen_that_stays_unreadable_is_told_once_after_thirty_minutes() {
    let (rig, _) = conversation("idle-unread-cycles");
    stands_at(&rig, QUESTION, QUARTER);
    arm(&rig, "fail-capture");
    let mut watch = watchdog(&rig, &rig.tool.dir, true);
    orders_nothing(&rig, &mut watch, 4, "ae cannot see the seat");
    assert_eq!(skipped(&rig), 0, "twenty minutes say nothing yet");
    orders_nothing(&rig, &mut watch, 6, "ae cannot see the seat");
    assert_eq!(skipped(&rig), 1, "it is said once");
}

fn dies(rig: &Rig) {
    let tool = tool_pid(rig);
    assert!(signal("-KILL", &tool), "SETUP: kill the tool");
    wait_for("the end of the tool", || !signal("-0", &tool));
}

/// The tool is dead, but a row of the journal lies an hour ahead.
#[test]
fn a_clock_that_was_set_back_holds_the_restart_and_is_told_once() {
    let (rig, _) = conversation("idle-clock-back");
    age_start(&rig, QUARTER);
    adds(&rig, -3600, ROLE, "state", r#","ref":"working""#);
    dies(&rig);
    let mut watch = watchdog(&rig, &rig.tool.dir, true);
    orders_nothing(&rig, &mut watch, 6, "no time can be trusted");
    assert_eq!(skipped(&rig), 1, "it is said once");
}

/// The session is gone, and its journal does not say whether a person stopped it.
#[test]
fn an_absent_seat_without_a_proven_start_stays_down_and_is_told_once() {
    let (rig, _) = silent("idle-no-journal");
    rig.tmux(&["kill-session", "-t", "=orchestrator"]);
    assert_eq!(absence(&rig), Some(Step::Start), "SETUP: it would be due");
    let kept = fs::read_to_string(journal(&rig)).expect("the journal");
    let mut others: Vec<&str> = kept.lines().collect();
    others.retain(|line| !line.contains("\"session-start\""));
    assert!(!others.is_empty(), "SETUP: other rows remain");
    let others = format!("{}\n", others.join("\n"));
    for (why, text) in [
        ("missing", None),
        ("empty", Some("")),
        ("without a start", Some(others.as_str())),
    ] {
        match text {
            None => fs::remove_file(journal(&rig)).expect("remove the journal"),
            Some(text) => fs::write(journal(&rig), text).expect("another journal"),
        }
        let before = skipped(&rig);
        let mut watch = watchdog(&rig, &rig.tool.dir, true);
        orders_nothing(&rig, &mut watch, 6, why);
        assert!(live(&rig).is_none(), "{why}: it stays down");
        assert_eq!(skipped(&rig), before + 1, "{why}: it is said once");
    }
}

/// The strict record allows only the running conversation, and its file is gone.
/// Returns its id.
fn loses_its_conversation(rig: &Rig) -> String {
    let id = row(rig, "harness_session.main");
    let [store, away] = stores(rig);
    fs::rename(store, away).expect("the store is gone");
    fs::write(
        ae::run::must_resume_marker(&role_dir(rig), "main"),
        format!("{id} {}\n", row(rig, "launch_id.main")),
    )
    .expect("the strict resume record");
    id
}

/// Where the tool keeps its conversations, and where a test puts them away.
fn stores(rig: &Rig) -> [PathBuf; 2] {
    ["projects", "away"].map(|name| rig.root.join("claude-home").join(name))
}

/// A start that hangs at a prompt, and an idle seat that does not answer.
#[test]
fn the_second_repair_of_a_seat_with_a_lost_conversation_launches() {
    for (tag, hangs) in [("idle-hang-lost", true), ("idle-silent-lost", false)] {
        let (rig, _) = conversation(tag);
        if hangs {
            stands_at(&rig, QUESTION, QUARTER);
        } else {
            age_start(&rig, HOURS);
        }
        let id = loses_its_conversation(&rig);
        let (before, starts) = (facts(&rig), opened(&rig).len());
        let mut watch = if hangs {
            watchdog(&rig, &rig.tool.dir, true)
        } else {
            first_cycle_asks(&rig, FIVE_MINUTES, DELIVERED)
        };
        let first = result_comes(&rig, &mut watch, 1, 6);
        assert_eq!(first.outcome.as_deref(), Some(NO_RESUME), "{first:?}");
        assert_eq!(first.reason.as_deref(), Some(id.as_str()), "the lost one");
        assert_eq!(facts(&rig).stops, before.stops, "{tag}: it was not stopped");
        watch.stepper.steps(2);
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(own_orders(&rig), 1, "{tag}: ten minutes are too short");
        // Due after fifteen minutes. The cycle that ordered the first repair may
        // have looked before its result was written.
        let second = result_comes(&rig, &mut watch, 2, 2);
        assert_eq!(second.outcome.as_deref(), Some("restarted"), "{second:?}");
        let last = tool_lives(&rig, starts + 1, tag);
        assert!(
            last.starts_with("new ") && !last.contains(&id),
            "{tag}: a new conversation: {last}"
        );
        let mut told = rows(&rig, "chat");
        told.retain(|row| row.actor.starts_with("ae:") && row.reference == second.reference);
        assert!(
            told.iter().any(|row| summary(row).contains(&id)),
            "{tag}: the notice names the lost one: {told:?}"
        );
    }
}

/// Between the two repairs the store came back, or ae cannot read it any more.
/// Neither proves that the conversation is lost.
#[test]
fn a_conversation_that_is_not_proven_lost_is_not_given_up() {
    for (tag, back) in [("idle-hang-found", true), ("idle-hang-unread", false)] {
        let (rig, _) = conversation(tag);
        stands_at(&rig, QUESTION, QUARTER);
        loses_its_conversation(&rig);
        takes(&rig, Step::Restart, Cause::Blocked);
        let refused = rows(&rig, RESULT).pop().expect("the first result");
        assert_eq!(refused.outcome.as_deref(), Some(NO_RESUME), "{tag}");
        let [store, away] = stores(&rig);
        if back {
            fs::rename(away, store).expect("the store is back");
        } else {
            std::os::unix::fs::symlink("projects", store).expect("an unreadable store");
        }
        let before = facts(&rig);
        takes(&rig, Step::RestartNew, Cause::Blocked);
        assert_eq!(
            facts(&rig).stops,
            before.stops,
            "{tag}: nothing was stopped"
        );
        tool_lives(&rig, 2, tag);
    }
}

/// The leg of the second repair saw that the conversation is lost. The store comes
/// back before the leg stops the seat.
#[test]
fn a_conversation_that_comes_back_before_the_stop_is_not_given_up() {
    for (tag, cause, seen, starts) in [
        ("idle-hang-back", Cause::Blocked, ["-", "blocked", "900"], 2),
        ("idle-silent-back", Cause::Silent, IDLE, 1),
    ] {
        let rig = if cause == Cause::Silent {
            unanswered(tag).0
        } else {
            let (rig, _) = conversation(tag);
            stands_at(&rig, QUESTION, QUARTER);
            rig
        };
        loses_its_conversation(&rig);
        takes(&rig, Step::Restart, cause);
        let refused = rows(&rig, RESULT).pop().expect("the first result");
        assert_eq!(refused.outcome.as_deref(), Some(NO_RESUME), "{tag}");
        age_files(&rig, QUARTER);
        let before = facts(&rig);
        between_the_looks(&rig, (Step::RestartNew, cause), seen, || {
            let [store, away] = stores(&rig);
            fs::rename(away, store).expect("the store is back");
        });
        assert_eq!(facts(&rig).stops, before.stops, "{tag}: it was not stopped");
        tool_lives(&rig, starts, tag);
    }
}

/// The turn stands still, but the shell beside it may still work.
#[test]
fn a_shell_beside_a_frozen_turn_protects_the_seat_for_three_watched_hours() {
    let (rig, id) = silent("idle-frozen-shell");
    let mut watch = first_cycle_asks(&rig, FIFTEEN_MINUTES, DELIVERED);
    turn_beside_a_shell(&rig, 1);
    orders_nothing(&rig, &mut watch, 11, "the shell still runs");
    result_comes(&rig, &mut watch, 1, 3);
    let [_, notice] = one_restart(&rig, 1);
    let notice = notice.to_lowercase();
    assert!(
        notice.contains("turn") && notice.contains("background"),
        "the owner learns both losses: {notice}"
    );
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// A real Claude writes its conversation to the disk only with the first turn. This
/// new one stands at a prompt before it, and its id is recorded.
fn hangs_before_its_first_turn(tag: &str) -> (Rig, String) {
    let (rig, id) = conversation(tag);
    let [store, _] = stores(&rig);
    let mut gone = 0;
    for dir in fs::read_dir(store).expect("the store") {
        let file = dir.expect("a project").path().join(format!("{id}.jsonl"));
        gone += usize::from(fs::remove_file(file).is_ok());
    }
    assert_eq!(gone, 1, "SETUP: the file that only the fake wrote");
    age_start(&rig, QUARTER);
    draws(&rig, UNKNOWN_DIALOG, "enter to continue");
    (rig, id)
}

/// Nothing can be lost, so the very first repair begins afresh.
#[test]
fn a_new_start_that_hangs_before_its_first_turn_is_repaired_at_once() {
    let (rig, id) = hangs_before_its_first_turn("idle-hang-new");
    let mut watch = watchdog(&rig, &rig.tool.dir, true);
    orders_nothing(&rig, &mut watch, 2, "ten minutes are too short");
    let result = result_comes(&rig, &mut watch, 1, 2);
    assert_eq!(result.outcome.as_deref(), Some("restarted"), "{result:?}");
    let [_, notice] = one_restart(&rig, 1);
    assert!(notice.contains(&id), "the notice names the id: {notice}");
    let last = tool_lives(&rig, 2, "the first repair");
    assert!(
        last.starts_with("new ") && !last.contains(&id),
        "a new conversation: {last}"
    );
}

/// The same start, but ae cannot read the store. The conversation may be there.
#[test]
fn a_hanging_start_with_an_unreadable_store_is_kept_and_told_once() {
    let (rig, _) = hangs_before_its_first_turn("idle-hang-unproven");
    break_store(&rig);
    let before = facts(&rig);
    let mut watch = watchdog(&rig, &rig.tool.dir, true);
    for _ in 0..10 {
        watch.stepper.step();
        std::thread::sleep(Duration::from_secs(1));
    }
    std::thread::sleep(Duration::from_secs(2));
    let after = facts(&rig);
    assert_eq!(
        (after.stops, after.starts),
        (before.stops, before.starts),
        "nothing is stopped"
    );
    tool_lives(&rig, 1, "the seat at its prompt");
    let mut told = rows(&rig, "chat");
    told.retain(|row| row.actor.starts_with("ae:"));
    assert_eq!(told.len(), 1, "the owner is told once: {told:?}");
}

/// ae has no way to look into the store of this tool, which proves no loss. The new
/// conversation is the third restart of the episode, so it also waits for the cap:
/// fifteen watched minutes are too short for it, three hours are enough.
#[test]
fn a_tool_without_a_readable_store_resumes_until_two_starts_hung() {
    let (rig, id) = conversation_of("idle-no-store", "grok");
    for (count, step, watched) in [
        (2, Step::Restart, "900"),
        (3, Step::Restart, "900"),
        (4, Step::RestartNew, "10800"),
    ] {
        age_start(&rig, QUARTER);
        dies(&rig);
        if step == Step::RestartNew {
            untouched(&rig, "a third restart within three hours", || {
                let out = takes(&rig, step, Cause::Dead);
                assert_ne!(out.0, Some(0), "it is refused: {}", words(&out));
                out
            });
            assert_eq!(own_orders(&rig), 2, "no third order");
        }
        let seen = ["-", "dead", watched];
        let out = ends(leg_after(&rig, step, Cause::Dead, seen));
        assert_eq!(out.0, Some(0), "it is carried out: {}", words(&out));
        wait_for("the next start", || opened(&rig).len() == count);
        let last = opened(&rig).pop().expect("the last start");
        if step == Step::Restart {
            assert_eq!(last, format!("resume {id}"), "start {count}");
        } else {
            assert!(
                last.starts_with("new ") && !last.contains(&id),
                "a new conversation: {last}"
            );
        }
    }
}

/// Without its marker ae cannot know that the seat ever ran. The usual launch takes
/// the recorded id, so nothing is dropped.
#[test]
fn a_hanging_start_without_its_marker_is_launched_with_its_id() {
    let (rig, id) = conversation("idle-no-marker");
    stands_at(&rig, QUESTION, QUARTER);
    let marker = ae::run::started_marker(&role_dir(&rig), "main");
    fs::remove_file(marker).expect("remove the start marker");
    let out = takes(&rig, Step::Restart, Cause::Blocked);
    restarted_by_ae(&rig, 1, &out);
    let last = tool_lives(&rig, 3, "the repair");
    assert!(last.ends_with(&format!(" {id}")), "the same id: {last}");
}

/// Without a strict record a start whose conversation ae never learned begins
/// afresh, each time.
#[test]
fn a_hanging_start_without_a_known_conversation_is_launched_each_time() {
    let (rig, _) = conversation("idle-hang-pending");
    stands_at(&rig, QUESTION, QUARTER);
    let mut watch = watchdog(&rig, &rig.tool.dir, true);
    for repair in 1..=2 {
        if repair > 1 {
            // A live start is protected for its first three minutes.
            age_start(&rig, QUARTER);
        }
        ae::meta::rewrite(&role_dir(&rig), "harness_session.main", Some("pending"))
            .expect("no known conversation");
        let result = result_comes(&rig, &mut watch, repair, 5);
        assert_eq!(result.outcome.as_deref(), Some("restarted"), "{result:?}");
        tool_lives(&rig, 2 + repair, "a repair");
    }
}

#[test]
fn the_upgrade_page_names_the_new_default_and_how_to_turn_it_off() {
    let page = include_str!("../../docs/upgrade.md");
    let at = page
        .find("auto_restart_orchestrator = off")
        .expect("the setting that turns it off");
    let from = page[..at].rfind("\n\n").unwrap_or_default();
    let to = page[at..].find("\n\n").map_or(page.len(), |end| at + end);
    let text = page[from..to].to_lowercase();
    assert!(
        text.contains("restart") && text.contains("orchestrator") && text.contains("watchdog"),
        "what ae does by default: {text}"
    );
}

#[test]
fn a_watchdog_without_a_cause_to_act_only_does_its_cycles() {
    let (rig, _) = silent("idle-cycle-off");
    asks_nothing(
        &rig,
        &role_dir(&rig),
        true,
        "the orchestrator's own watchdog",
    );
    asks_nothing(&rig, &rig.tool.dir, false, "AE_NO_AUTOSTART=1");

    let kept = fs::read(journal(&rig)).expect("the journal");
    let mut damaged = kept.clone();
    damaged.extend_from_slice(b"{\"ts\":\"damaged\n");
    fs::write(journal(&rig), damaged).expect("a damaged journal");
    asks_nothing(&rig, &rig.tool.dir, true, "a damaged journal");

    // No session holds the role.
    let alone = Rig::new("idle-alone");
    let config = "[workspace]\nchat = off\nquota = off\nauto_upgrade = off\n";
    fs::write(alone.root.join("config"), config).expect("a private config");
    fs::create_dir_all(shim(&alone)).expect("an empty shim");
    let mut watch = watchdog(&alone, &alone.tool.dir, true);
    watch.stepper.steps(2);
    assert!(!role_dir(&alone).exists(), "no orchestrator was made");
}
