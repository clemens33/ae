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
use super::cli::{OwnedChild, Runner, ae};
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
use ae::harness_state::{HarnessState, classify, turn_has_counter};
use ae::orchestrator::idle::{
    ACTOR, ALERT_ACTION, ALERT_RESULT_ACTION, Cause, DELIVERED, Due, Facts, NEW_CONVERSATION,
    NO_RESUME, Pane, QUESTION_ACTION, QUESTION_RESULT_ACTION, REFUSED, Session, Step, Watch,
    decide, limit_reset, policy,
};
use ae::time::Timestamp;
use ae::tool::{InputModel, ToolKind};
use ae::watchdog::{
    LIMIT_PROBE_ACTION, LIMIT_PROBE_TEXT, LimitStanding, human_prompt_class, limit_notice,
    limit_standing,
};
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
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
/// Codex works on a turn and counts its time.
const CODEX_TURN: &str = include_str!("../fixtures/harness-state/codex-busy-280x40.txt");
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

/// What a question meets at the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reception {
    Delivered,
    /// Refused, and the result says what the pane showed.
    Refused,
    /// Refused, and the result gives no reason.
    RefusedWithoutReason,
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
    question: Reception,
    /// The main seat of the watching session accepts an alert.
    lead_takes: bool,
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
            question: Reception::Delivered,
            lead_takes: true,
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
            Some(Pane::Working(_) | Pane::Untimed(_)) => "working",
            Some(Pane::WorkingBackground(_)) => "working-background",
            Some(Pane::CodexServiceWait) => "service-wait",
            Some(Pane::Background) => "background",
            Some(Pane::Limit(_)) => "limit",
            Some(Pane::Blocked) => "blocked",
            _ => "idle",
        }
    }

    /// The alert is reserved in the journal and then typed to the lead. It is no new
    /// basis for a question or a restart.
    fn alerts(&mut self) {
        let reference = self.reserves_an_alert();
        let outcome = if self.lead_takes { DELIVERED } else { REFUSED };
        self.alert_ends(&reference, outcome);
        // How soon a refused alert is tried again is free.
        if self.lead_takes {
            let due = self.look();
            assert!(
                due.as_ref().is_none_or(|due| due.step == Step::Question),
                "nobody is alerted twice: {due:?}"
            );
        }
    }

    fn reserves_an_alert(&mut self) -> String {
        let reference = format!("alert:{}", self.rows.len());
        self.add(
            ACTOR,
            ALERT_ACTION,
            &format!(r#","target":"orchestrator","ref":"{reference}""#),
        );
        reference
    }

    fn alert_ends(&mut self, reference: &str, outcome: &str) {
        self.add(
            ACTOR,
            ALERT_RESULT_ACTION,
            &format!(r#","target":"orchestrator","ref":"{reference}","outcome":"{outcome}""#),
        );
    }

    /// Carry out all that is due in the next `minutes`, and return it.
    fn steps(&mut self, minutes: i64) -> Vec<(i64, Step)> {
        let until = self.minute + minutes;
        let mut found = Vec::new();
        while let Some((minute, step, cause)) = self.next(until - self.minute) {
            found.push((minute, step));
            self.carry_out(step, cause);
        }
        found
    }

    fn carry_out(&mut self, step: Step, cause: Cause) {
        if step == Step::Alert {
            assert_eq!(cause, Cause::Silent, "the cause of an alert");
            return self.alerts();
        }
        let reference = format!("{}:{}", step.word(), self.rows.len());
        self.basis.clone_from(&reference);
        if step == Step::Question {
            // At a usage limit the question names the start and the reset, as ae writes it.
            let limit = match &self.pane {
                Some(Pane::Limit(reset)) => {
                    let reset = reset
                        .map_or_else(|| "unknown".to_owned(), |reset| reset.epoch().to_string());
                    format!(r#","reason":"{}","outcome":"limit:{reset}""#, self.start())
                }
                _ => String::new(),
            };
            self.add(
                ACTOR,
                QUESTION_ACTION,
                &format!(r#","target":"orchestrator","ref":"{reference}"{limit}"#),
            );
            // A refusal names what kept the question out.
            let outcome = match self.question {
                Reception::Delivered => format!(r#""{DELIVERED}""#),
                Reception::Refused => {
                    format!(r#""{REFUSED}","reason":"{}""#, self.obstacle())
                }
                Reception::RefusedWithoutReason => format!(r#""{REFUSED}""#),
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
        if self.question == Reception::Delivered || step != Step::Question {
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
        let mut found = self.steps(minutes);
        found.retain(|(_, step)| !matches!(step, Step::Question | Step::Alert));
        found.into_iter().map(|(minute, _)| minute).collect()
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

/// The new start works on a turn and its counter moves. That is no hanging start, so the
/// silent seat is asked ten minutes after the restart, and the turn is not stopped.
#[test]
fn a_turn_that_goes_on_after_a_restart_is_asked_after_ten_minutes() {
    let mut world = World::new();
    world.due_at(165, Step::Question, Cause::Silent);
    world.due_at(180, Step::Restart, Cause::Silent);
    world.changing = true;
    world.due_at(190, Step::Question, Cause::Silent);
    world.quiet(60);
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
    world.question = Reception::Refused;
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
    world.question = Reception::Delivered;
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

/// Text in the box or a prompt keep the question out, and no work goes on.
#[test]
fn a_refused_question_starts_no_grace_and_ends_after_three_watched_hours() {
    for pane in [Pane::Draft, Pane::Blocked] {
        let mut world = World::shows(pane.clone());
        world.question = Reception::Refused;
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
    world.question = Reception::Refused;
    world.life();
    assert!(world.restarts(900).is_empty(), "the limit still stands");

    // The person sent the text, and the next question arrives.
    let mut world = World::shows(Pane::Draft);
    world.question = Reception::Refused;
    world.quiet(1);
    world.owner_asks();
    world.due_at(31, Step::Question, Cause::Silent);
    world.question = Reception::Delivered;
    world.pane = Some(Pane::Idle);
    let found = world.next(60);
    let Some((minute, Step::Question, cause)) = found else {
        panic!("it is asked again: {found:?}");
    };
    world.carry_out(Step::Question, cause);
    world.due_at(minute + 15, Step::Restart, Cause::Silent);
}

/// A refusal without a reason does not say what kept the question out. An idle box can
/// take the next one, so only something else on the screen can be the obstacle.
#[test]
fn a_refusal_without_a_reason_restarts_only_a_seat_that_is_not_idle() {
    for (pane, restarts) in [(Pane::Draft, true), (Pane::Idle, false)] {
        let mut world = World::shows(pane.clone());
        world.question = Reception::RefusedWithoutReason;
        world.life();
        let steps = world.steps(200);
        let asked = steps.iter().filter(|(_, step)| *step == Step::Question);
        assert!(asked.count() >= 2, "{pane:?}: it is asked again: {steps:?}");
        let first = steps.iter().find(|(_, step)| *step != Step::Question);
        if restarts {
            assert!(
                matches!(first, Some((180..=181, Step::Restart))),
                "{pane:?}: {first:?}"
            );
        } else {
            assert_eq!(first, None, "{pane:?}: it can be asked");
        }
    }
}

/// The question was refused at a limit and then at a draft. The same limit comes back
/// and outlives its reset. The draft was the last obstacle, so ae tries the seat once
/// more after the reset, only once, and restarts it after three silent hours.
#[test]
fn a_limit_that_returns_after_a_draft_does_not_hold_the_restart_for_ever() {
    let limit = Pane::Limit(Some(at(150)));
    let mut world = World::shows(limit.clone());
    world.question = Reception::Refused;
    world.life();
    world.quiet(1);
    world.owner_asks();
    world.due_at(31, Step::Question, Cause::Silent);
    world.quiet(20);

    world.pane = Some(Pane::Draft);
    let found = world.next(30);
    let Some((_, Step::Question, cause)) = found else {
        panic!("the draft is another obstacle: {found:?}");
    };
    world.carry_out(Step::Question, cause);

    world.pane = Some(limit);
    world.quiet(149 - world.minute);
    let found = world.next(6);
    let Some((150..=155, Step::Question, cause)) = found else {
        panic!("the reset passed in minute 150: {found:?}");
    };
    world.carry_out(Step::Question, cause);
    world.quiet(179 - world.minute);
    let found = world.next(2);
    assert!(
        matches!(found, Some((180..=181, Step::Restart, Cause::Silent))),
        "three silent hours: {found:?}"
    );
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
fn a_codex_clock_belongs_to_the_local_day_of_the_first_notice() {
    let utc = |text: &str| Timestamp::parse(text).expect("a time");
    let since = utc("2026-09-25T22:01:00Z");
    for (time, anchor, expected) in [
        ("9:30 PM.", since, Some(utc("2026-09-26T19:30:00Z"))),
        ("9:30 PM.", utc("2026-09-26T20:00:00Z"), None),
        ("12:05 AM.", since, Some(utc("2026-09-25T22:05:00Z"))),
    ] {
        let row = CODEX_LIMIT.replace("Sep 26th, 2026 10:11 AM.", time);
        assert_eq!(limit_reset(&row, "codex", anchor, 7200), expected, "{time}");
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

/// The box of the orchestrator refused a notice of the watchdog. It names its own matter in `ref`: the
/// conversation of a slim worker, a dead worker or a window of a quota. Nobody waits for an answer to
/// it. The refused message of a lead is work that waits, and so is each refused turn of the watchdog:
/// a challenge, news of a target, and a wake after a limit or at a time that the owner chose.
///
/// RED on `05f459ae9`: the question comes 30 minutes after a refused notice, too.
///
/// Kills: a notice that counts as work, and a refused message or turn that counts no longer.
#[test]
fn a_refused_notice_of_the_watchdog_is_no_work_that_waits() {
    for (actor, reference, words, minute) in [
        (
            ACTOR,
            OTHER,
            "Slim worker scout started with 30503 input tokens.",
            204,
        ),
        (ACTOR, "scout", "worker scout is DEAD", 204),
        (ACTOR, "advice-Low-window", "quota: 5h window at 81%", 204),
        ("lead", "send-1", "send: please answer", 70),
        (ACTOR, "tok-main", "confirmation 1/2", 70),
        (ACTOR, "tok-main", "waiting-agent confirmation 2/3", 70),
        (ACTOR, "1", "target done", 70),
        (
            ACTOR,
            "1766973600",
            "usage limit reset at 2026-12-29T02:00:00Z — continuation turn",
            70,
        ),
        (
            ACTOR,
            "briefing@2026-12-29T08:00",
            "briefing slot 2026-12-29T08:00 wake turn",
            70,
        ),
    ] {
        let more = format!(
            r#","target":"orchestrator","ref":"{reference}","target_slot":"main","target_session":"orchestrator","target_session_id":"{UUID}","summary":"refused: target stayed busy (composer occupied); {words}""#
        );
        let mut world = World::new();
        world.quiet(39);
        world.life();
        world.quiet(1);
        world.add(actor, "delivery-abandoned", &more);
        assert_eq!(
            world.next(200),
            Some((minute, Step::Question, Cause::Silent)),
            "{words} of {actor}"
        );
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

/// Every kind of work that goes on: a turn that draws another frame each minute, one
/// that stands still and shows no counter, and work beside or without a turn.
fn works() -> [Option<Pane>; 5] {
    [
        None,
        Some(Pane::Untimed("the same frame".to_owned())),
        Some(Pane::WorkingBackground("the same frame".to_owned())),
        Some(Pane::Background),
        Some(Pane::CodexServiceWait),
    ]
}

impl World {
    /// The seat works from the next look on. `None` is a turn that changes.
    fn begins(&mut self, work: Option<&Pane>) {
        self.changing = work.is_none();
        self.pane = Some(work.cloned().unwrap_or(Pane::Idle));
    }
}

/// The seat rested for 160 minutes and then got work. The protection counts from the
/// work, not from the last sign of life.
#[test]
fn work_after_a_long_rest_is_protected_from_its_own_beginning() {
    for work in works() {
        let mut world = World::new();
        world.life();
        world.quiet(160);
        world.begins(work.as_ref());
        world.due_at(165, Step::Question, Cause::Silent);
        // Minute 180 and the end of the grace go by.
        world.quiet(339 - world.minute);
        let found = world.next(2);
        assert_eq!(
            found.map(|(_, step, cause)| (step, cause)),
            Some((Step::Alert, Cause::Silent)),
            "{work:?}: three hours after the work began"
        );
    }
}

/// A look between two turns shows no work: the second turn has a clock of its own.
#[test]
fn a_look_without_work_starts_the_three_hours_again() {
    for rest in [Pane::Idle, Pane::Draft, Pane::Blocked] {
        let mut world = World::new();
        world.life();
        world.begins(None);
        world.quiet(100);
        world.begins(Some(&rest));
        world.quiet(1);
        world.begins(None);
        let found = world.after_questions();
        assert!(
            matches!(found, Some((281..=282, Step::Alert, Cause::Silent))),
            "{rest:?} in minute 101: {found:?}"
        );
    }
}

/// No automatic step stops work that goes on, however long it lasts, whether the seat
/// lived since its start and whether it took the question. A lead hears of it after
/// three hours, and again once in three hours. The question comes as for any other seat:
/// 165 minutes after the start, or half an hour after the owner asked.
#[test]
fn work_that_goes_on_is_never_stopped_and_a_lead_is_told_every_three_hours() {
    for work in works() {
        for (lived, question) in [
            (true, Reception::Delivered),
            (true, Reception::Refused),
            (false, Reception::Delivered),
            (false, Reception::Refused),
        ] {
            let case = format!("{work:?}, lived {lived}, question {question:?}");
            let mut world = World::new();
            world.question = question;
            world.begins(work.as_ref());
            if lived {
                world.life();
                world.quiet(1);
                world.owner_asks();
                world.due_at(31, Step::Question, Cause::Silent);
            } else {
                world.due_at(165, Step::Question, Cause::Silent);
            }
            let steps = world.steps(760 - world.minute);
            let mut told = Vec::new();
            for (minute, step) in steps {
                match step {
                    Step::Question => {}
                    Step::Alert => told.push(minute),
                    _ => panic!("{case}: {step:?} in minute {minute}"),
                }
            }
            assert_eq!(told.len(), 4, "{case}: the alerts: {told:?}");
            assert!((180..=181).contains(&told[0]), "{case}: {told:?}");
            for pair in told.windows(2) {
                let gap = pair[1] - pair[0];
                assert!((180..=182).contains(&gap), "{case}: {told:?}");
            }
        }
    }
}

/// The watchdogs of two sessions look in the same minutes. The first delivery is
/// refused, and whoever looks next may try again.
#[test]
fn all_watchdogs_together_tell_a_lead_once_in_three_hours() {
    let mut world = World::new();
    world.life();
    world.begins(None);
    world.lead_takes = false;
    let mut second = Watch::default();
    let mut told = Vec::new();
    for _ in 0..400 {
        world.pass();
        for _ in 0..2 {
            if let Some(due) = world.look() {
                if due.step == Step::Alert {
                    told.push((world.minute, world.lead_takes));
                }
                world.carry_out(due.step, due.cause);
                world.lead_takes |= due.step == Step::Alert;
            }
            std::mem::swap(&mut world.watch, &mut second);
        }
    }
    assert_eq!(told.len(), 3, "one refused, two delivered: {told:?}");
    let [(refused, false), (first, true), (next, true)] = told[..] else {
        panic!("the refused one comes first: {told:?}");
    };
    assert!((180..=181).contains(&refused), "{told:?}");
    assert!(first - refused <= 30, "it is tried again soon: {told:?}");
    assert!((180..=182).contains(&(next - first)), "{told:?}");
}

/// The leg died behind its reservation, perhaps after it typed the message. A lost
/// message costs little and a double one disturbs, so only a refusal of this very
/// alert allows another one.
#[test]
fn an_alert_without_a_result_counts_as_told_for_three_hours() {
    let reserved = || {
        let mut world = World::new();
        world.life();
        world.begins(None);
        let found = world.after_questions();
        let Some((minute, Step::Alert, _)) = found else {
            panic!("SETUP: an alert is due: {found:?}");
        };
        let reference = world.reserves_an_alert();
        world.sees_nothing_due();
        (world, minute, reference)
    };
    let (mut world, minute, _) = reserved();
    world.quiet(20);
    world.alert_ends("another", REFUSED);
    // Another watchdog knows no more than the journal says.
    world.quiet(minute + 179 - world.minute);
    let found = world.next(3);
    assert!(
        matches!(found, Some((_, Step::Alert, _))),
        "three hours after the reservation: {found:?}"
    );

    let (mut world, minute, reference) = reserved();
    world.alert_ends(&reference, REFUSED);
    let found = world.next(30);
    assert!(
        matches!(found, Some((_, Step::Alert, _))),
        "refused in minute {minute}: {found:?}"
    );
}

/// The question is unanswered for longer than its grace when the counted turn stops
/// to draw. Only fifteen watched minutes of the same frame prove that it is frozen.
#[test]
fn a_counted_turn_is_frozen_only_after_fifteen_minutes_of_the_same_frame() {
    let still = || Pane::Working("the same frame".to_owned());
    // Before the three hours are over, and long after them.
    for minutes in [60, 200] {
        let mut world = World::new();
        world.life();
        world.quiet(1);
        world.owner_asks();
        world.begins(None);
        let steps = world.steps(minutes - 1);
        assert!(
            steps
                .iter()
                .all(|(_, step)| matches!(step, Step::Question | Step::Alert)),
            "SETUP: the turn goes on: {steps:?}"
        );
        world.begins(Some(&still()));
        world.quiet(15);
        world.due_at(minutes + 16, Step::Restart, Cause::Silent);
    }

    // One look at another frame, or one that shows nothing, begins the minutes again.
    for other in [Pane::Working("another frame".to_owned()), Pane::Unreadable] {
        let mut world = World::new();
        world.life();
        world.quiet(1);
        world.owner_asks();
        world.due_at(31, Step::Question, Cause::Silent);
        world.quiet(10);
        world.begins(Some(&still()));
        world.quiet(12);
        world.begins(Some(&other));
        world.quiet(1);
        world.begins(Some(&still()));
        world.quiet(15);
        world.due_at(70, Step::Restart, Cause::Silent);
    }
}

/// The counter belongs to the running turn. The time of a turn that ended, higher on
/// the same screen, proves nothing.
#[test]
fn only_the_row_of_the_running_turn_has_a_live_counter() {
    let ended = "✻ Brewed for 0s · done 4:48 PM";
    assert!(TURN.contains(ended), "SETUP: the turn before: {TURN}");
    assert!(turn_has_counter(TURN, ToolKind::Claude), "{TURN}");
    let bare = turn_without_a_counter();
    assert!(!turn_has_counter(&bare, ToolKind::Claude), "{bare}");
    let counted = drawn_text(&queued(5));
    assert!(turn_has_counter(&counted, ToolKind::Claude), "{counted}");
    let waiting = drawn_text(QUEUED);
    assert!(!turn_has_counter(&waiting, ToolKind::Claude), "{waiting}");
    assert!(!turn_has_counter(&drawn_text(SHELL), ToolKind::Claude));

    assert!(
        turn_has_counter(CODEX_TURN, ToolKind::Codex),
        "{CODEX_TURN}"
    );
    let clipped = CODEX_TURN.replace("(5m 03s • esc to interrupt)", "(");
    assert_ne!(clipped, CODEX_TURN, "SETUP: a clipped row");
    assert!(!turn_has_counter(&clipped, ToolKind::Codex), "{clipped}");
    assert!(!turn_has_counter(&drawn_text(CODEX_IDLE), ToolKind::Codex));
}

/// [`TURN`] with its running row as Claude draws it before the counter appears. The
/// time of the turn before stays on the screen.
fn turn_without_a_counter() -> String {
    let frame = TURN.replace("Computing… (1s · ↓ 3 tokens)", "Computing…");
    assert_ne!(frame, TURN, "SETUP: the row of the running turn");
    assert!(frame.contains("Brewed for 0s"), "SETUP: the turn before");
    frame
}

/// The machine slept for nine hours in the middle of a turn. The clock on the wall
/// says that three hours are over, and nobody watched the seat for that long.
#[test]
fn a_night_of_sleep_does_not_count_for_the_alert_of_a_turn() {
    let mut world = World::new();
    world.life();
    world.changing = true;
    world.quiet(10);
    world.minute += 540;
    world.due_at(551, Step::Question, Cause::Silent);
    world.quiet(719 - world.minute);
    let found = world.next(2);
    assert!(
        matches!(found, Some((720..=721, Step::Alert, Cause::Silent))),
        "three watched hours end it: {found:?}"
    );
}

#[test]
fn the_three_hours_of_a_turn_start_again_at_a_sign_of_life_and_at_a_start() {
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
            matches!(found, Some((280..=281, Step::Alert, Cause::Silent))),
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

/// What `text` draws, without its colours and links.
fn drawn_text(text: &str) -> String {
    let (mut drawn, mut chars) = (String::new(), text.chars());
    while let Some(next) = chars.next() {
        if next != '\u{1b}' {
            drawn.push(next);
            continue;
        }
        let is_link = chars.next() == Some(']');
        for inner in chars.by_ref() {
            if (is_link && inner == '\\') || (!is_link && inner.is_ascii_alphabetic()) {
                break;
            }
        }
    }
    drawn
}

fn drawn_width(line: &str) -> usize {
    drawn_text(line).chars().count()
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
    // Both rows name the exact session and pane that were asked.
    let (uuid, pane) = (row(&rig, "session_id"), role_pane(&rig));
    for event in [&asked[0], &told[0]] {
        assert_eq!(
            event.target_session_id.value(),
            Some(uuid.as_str()),
            "{event:?}"
        );
        assert_eq!(
            event.target_pane.as_deref(),
            Some(pane.as_str()),
            "{event:?}"
        );
    }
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
    resets_in(5, frame, named)
}

/// The same with a reset in `days`.
fn resets_in(days: i64, frame: &str, named: &str) -> String {
    let reset = Timestamp::from_epoch(Timestamp::now().epoch() + days * 86_400).to_string();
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

/// The question cannot reach a seat at its usage limit. All watchdogs together write
/// that down once for the limit, whether ae can read its reset or not. A limit with
/// another reset is another one, and ae asks again when the limit is over.
#[test]
fn a_standing_limit_costs_one_question_and_one_result() {
    for (tag, frame) in [
        ("idle-limit-rows", resets_later(LIMIT, "Dec 23")),
        ("idle-limit-rows-soon", limit_until("soon")),
    ] {
        let (rig, _) = silent(tag);
        let end = frame.lines().rfind(|line| !line.trim().is_empty());
        draws(&rig, &frame, end.expect("SETUP: a frame").trim());
        let written =
            || [QUESTION_ACTION, QUESTION_RESULT_ACTION].map(|action| rows(&rig, action).len());
        let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, REFUSED);
        orders_nothing(&rig, &mut watch, 5, "the limit stands");
        assert_eq!(written(), [1, 1], "{tag}: one pair in half an hour");
        drop(watch);
        // Another watchdog knows the limit only from the journal.
        let mut watch = watchdog(&rig, &rig.tool.dir, true);
        orders_nothing(&rig, &mut watch, 3, "the limit still stands");
        assert_eq!(written(), [1, 1], "{tag}: one pair for all watchdogs");

        // The next limit follows directly. The seat was never free in between.
        let next = resets_in(9, LIMIT, "Dec 23");
        draws(&rig, &next, "(shift+tab to cycle)");
        watch.stepper.step();
        wait_for("the rows of the next limit", || written() == [2, 2]);
        orders_nothing(&rig, &mut watch, 3, "the next limit stands");
        assert_eq!(written(), [2, 2], "{tag}: one pair for the next limit");

        draws(&rig, &limit_of_long_ago(), "(shift+tab to cycle)");
        watch.stepper.step();
        wait_for("the question after the limit", || written() == [3, 3]);
        let told = rows(&rig, QUESTION_RESULT_ACTION).pop().expect("a result");
        assert_eq!(told.outcome.as_deref(), Some(DELIVERED), "{tag}: {told:?}");
    }
}

/// The minute `epoch` in the zone of the tmux server, as the tool names it.
fn clock_at(rig: &Rig, epoch: i64) -> String {
    let zone = rig.tmux(&["display-message", "-p", "%z"]);
    let zone: i64 = zone.trim().parse().expect("SETUP: a zone like +0100");
    let offset = zone / 100 * 3600 + zone % 100 * 60;
    let minutes = (epoch + offset).rem_euclid(86_400) / 60;
    let (hour, minute) = (minutes / 60, minutes % 60);
    let half = if hour < 12 { "am" } else { "pm" };
    format!("{}:{minute:02}{half}", (hour + 11) % 12 + 1)
}

/// The reset passes, and the same limit is still on the screen of a seat that is silent
/// for less than three hours. No question can reach it, so the watchdogs of two sessions
/// add nothing to the one pair of rows.
#[test]
fn a_limit_that_outlives_its_reset_costs_no_second_pair() {
    let (rig, _) = conversation("idle-limit-outlives");
    let other = OtherSession::new(&rig);
    age_start(&rig, 170 * 60);
    let written =
        || [QUESTION_ACTION, QUESTION_RESULT_ACTION].map(|action| rows(&rig, action).len());
    let shows_reset = |reset: i64| {
        let frame = limit_until(&clock_at(&rig, reset));
        draws(&rig, &frame, "(shift+tab to cycle)");
    };
    // A full minute, two to three minutes ahead.
    let reset = (Timestamp::now().epoch() / 60 + 3) * 60;
    shows_reset(reset);
    let first = first_cycle_asks(&rig, FIVE_MINUTES, REFUSED);
    let mut second = watchdog(&rig, &other.dir, true);
    orders_nothing(&rig, &mut second, 2, "the limit stands");
    assert_eq!(written(), [1, 1], "one pair before the reset");
    assert!(Timestamp::now().epoch() < reset, "SETUP: it lies ahead");
    drop((first, second));

    // Four minutes go by: all that was written now is older, and so is the same reset.
    age_files(&rig, 240);
    shows_reset(reset - 240);
    assert!(Timestamp::now().epoch() > reset - 240, "SETUP: it passed");
    let mut first = watchdog(&rig, &rig.tool.dir, true);
    let mut second = watchdog(&rig, &other.dir, true);
    for watch in [&mut first, &mut second] {
        orders_nothing(&rig, watch, 3, "it is silent for less than three hours");
    }
    assert_eq!(written(), [1, 1], "still one pair after the reset");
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

/// The full hour before the last one, as the tool names it. It lies after the start of a
/// seat that runs for three hours, so it has passed and is not the one of tomorrow.
fn passed_hour(rig: &Rig) -> String {
    let hour = rig.tmux(&["display-message", "-p", "%H"]);
    let hour: u32 = hour.trim().parse().expect("SETUP: the local hour");
    let passed = (hour + 23) % 24;
    let half = if passed < 12 { "am" } else { "pm" };
    format!("{}{half}", (passed + 11) % 12 + 1)
}

#[test]
fn the_leg_restarts_when_a_reset_without_a_date_has_passed() {
    let named = passed_hour(&Rig::new("idle-hour"));
    let (rig, id) = unanswered_at("idle-undated", &limit_until(&named), HOURS);
    let out = takes_limited(&rig);
    restarted_by_ae(&rig, 1, &out);
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// The seat crashed. Its strict record allows only its conversation, that one is gone,
/// and the first attempt to start it was refused. Returns the id of the lost one.
fn crashed_without_its_conversation(tag: &str) -> (Rig, String) {
    let (rig, id) = silent(tag);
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
    (rig, id)
}

/// The second attempt gives the lost conversation up and fails. The owner still learns
/// which one it was, in the result and in the notice.
fn a_failed_start_names(rig: &Rig, id: &str) {
    let out = takes(rig, Step::Start, Cause::Absent);
    assert_ne!(out.0, Some(0), "SETUP: the start fails: {}", words(&out));
    let order = rows(rig, ORDER).pop().expect("the last order");
    assert_eq!(order.outcome.as_deref(), Some(NEW_CONVERSATION));
    let result = rows(rig, RESULT).pop().expect("the last result");
    assert_eq!(result.reference, order.reference, "the result of its order");
    assert!(summary(&result).contains(id), "the result: {result:?}");
    let mut told = rows(rig, "chat");
    told.retain(|row| row.actor.starts_with("ae:") && row.reference == order.reference);
    assert_eq!(told.len(), 1, "one notice: {told:?}");
    assert!(summary(&told[0]).contains(id), "the notice: {told:?}");
}

#[test]
fn a_crashed_seat_that_does_not_start_again_names_the_lost_conversation() {
    let (rig, id) = crashed_without_its_conversation("idle-lost-no-start");
    arm(&rig, "fail-new");
    a_failed_start_names(&rig, &id);
    assert!(live(&rig).is_none(), "SETUP: no session runs");
}

/// The session starts, but ae cannot verify its tool.
#[test]
fn a_crashed_seat_that_starts_without_its_tool_names_the_lost_conversation() {
    let (rig, id) = crashed_without_its_conversation("idle-lost-no-tool");
    let tool = rig.root.join("bin/claude");
    fs::remove_file(&tool).expect("remove the tool");
    fs::write(&tool, "#!/nonexistent/interpreter\n").expect("a tool that cannot run");
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).expect("an executable file");
    a_failed_start_names(&rig, &id);
    assert!(live(&rig).is_some(), "SETUP: the session stands");
}

/// The second attempt gives the lost conversation up instead of refusing for ever.
#[test]
fn a_crashed_seat_that_cannot_resume_gets_a_new_conversation_at_the_second_attempt() {
    let (rig, id) = crashed_without_its_conversation("idle-strict");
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

/// Everything behind the last start is cut away from the journal, as a damaged disk or a
/// person can do it.
fn cut_behind_the_start(rig: &Rig) {
    let text = fs::read_to_string(journal(rig)).expect("the journal");
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .rposition(|line| line.contains("\"action\":\"session-start\""))
        .expect("SETUP: the last start");
    let kept = format!("{}\n", lines[..=start].join("\n"));
    fs::write(journal(rig), kept).expect("the cut journal");
}

/// The record of the lifecycle of all sessions, outside the journal.
fn fleet(rig: &Rig) -> PathBuf {
    rig.root.join("fleet/events.jsonl")
}

/// The time of the last row of `action` in `file` that names the orchestrator.
fn last_time(rig: &Rig, file: &Path, action: &str) -> Timestamp {
    let uuid = row(rig, "session_id");
    let text = fs::read_to_string(file).expect("a journal");
    text.lines()
        .filter_map(|line| Event::parse_line(line).ok())
        .filter(|event| event.action == action)
        .rfind(|event| event.target_session_id.value() == Some(uuid.as_str()))
        .unwrap_or_else(|| panic!("SETUP: a {action} row of {uuid}: {text}"))
        .ts
}

/// A person stopped or ended the session, and the journal lost the rows that say so. The
/// fleet record still proves it.
#[test]
fn a_stop_that_only_the_fleet_record_shows_keeps_the_seat_down() {
    let (rig, _) = silent("idle-cut-stop");
    stop_role(&rig);
    cut_behind_the_start(&rig);
    let stopped = last_time(&rig, &fleet(&rig), "fleet-stopped");
    let started = last_time(&rig, &journal(&rig), "session-start");
    assert!(stopped > started, "SETUP: the stop is the later one");
    let record = fs::read_to_string(fleet(&rig)).expect("the fleet record");
    for action in ["fleet-stopped", "fleet-ended"] {
        let text = record.replace("fleet-stopped", action);
        fs::write(fleet(&rig), text).expect("the fleet record");
        let before = skipped(&rig);
        let mut watch = watchdog(&rig, &rig.tool.dir, true);
        orders_nothing(&rig, &mut watch, 6, action);
        assert!(live(&rig).is_none(), "{action}: it stays down");
        assert_eq!(skipped(&rig), before + 1, "{action}: it is said once");
    }
}

/// The session is gone and its start is the last row of its journal. The watchdog starts
/// it again.
fn is_started_again(rig: &Rig, starts: usize, why: &str) {
    assert!(live(rig).is_none(), "SETUP: {why}: the session is gone");
    let mut watch = watchdog(rig, &rig.tool.dir, true);
    orders_nothing(rig, &mut watch, 2, "ten minutes are too short");
    result_comes(rig, &mut watch, 1, 2);
    assert!(live(rig).is_some(), "{why}: it runs again");
    tool_lives(rig, starts, why);
}

/// A session can crash right after its start. No row, or a record that ae cannot read,
/// proves no stop.
#[test]
fn a_crash_right_after_the_start_is_repaired_without_a_proof_of_a_stop() {
    for (tag, damaged) in [("idle-cut-crash", false), ("idle-cut-unread", true)] {
        let (rig, _) = silent(tag);
        rig.tmux(&["kill-session", "-t", "=orchestrator"]);
        cut_behind_the_start(&rig);
        let record = fs::read_to_string(fleet(&rig)).unwrap_or_default();
        assert!(
            !record.contains("fleet-stopped"),
            "SETUP: no stop: {record}"
        );
        if damaged {
            let _ = fs::remove_file(fleet(&rig));
            fs::create_dir_all(fleet(&rig)).expect("a record that is no file");
        }
        is_started_again(&rig, 2, tag);
    }
}

/// The stop before the last start is over, and the stop of another session is none of
/// this one.
#[test]
fn an_older_or_foreign_stop_in_the_fleet_record_does_not_keep_the_seat_down() {
    let (rig, _) = silent("idle-cut-older");
    stop_role(&rig);
    // The record counts in seconds.
    std::thread::sleep(Duration::from_millis(1100));
    let out = restart(&rig, &rig.tool.pane, "it runs again");
    assert_eq!(out.0, Some(0), "SETUP: the second run: {}", words(&out));
    tool_lives(&rig, 2, "the second run");
    age_start(&rig, HOURS);
    rig.tmux(&["kill-session", "-t", "=orchestrator"]);
    cut_behind_the_start(&rig);
    let stopped = last_time(&rig, &fleet(&rig), "fleet-stopped");
    let started = last_time(&rig, &journal(&rig), "session-start");
    assert!(stopped < started, "SETUP: the stop is the earlier one");
    is_started_again(&rig, 3, "an older stop");

    let (rig, _) = silent("idle-cut-foreign");
    stop_role(&rig);
    cut_behind_the_start(&rig);
    last_time(&rig, &fleet(&rig), "fleet-stopped");
    let record = fs::read_to_string(fleet(&rig)).expect("the fleet record");
    let foreign = record.replace(&row(&rig, "session_id"), OTHER);
    fs::write(fleet(&rig), foreign).expect("the fleet record");
    is_started_again(&rig, 2, "the stop of another session");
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
    watchdog_as(
        private(ae(), rig, None),
        rig,
        dir,
        (on, awake),
        Stdio::null(),
    )
}

/// The same daemon started by `cmd`, which says where it runs. Its errors go to `err`.
fn watchdog_as(
    mut cmd: Runner,
    rig: &Rig,
    dir: &Path,
    (on, awake): (bool, &str),
    err: Stdio,
) -> Watchdog {
    // A killed daemon's waiter stays on its channel, so each has one of its own.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let channel = format!("idle-step-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    cmd.arg("_watchdog-run")
        .arg(dir)
        .args(["--interval", "1", "--idle-nudge-secs", "0"])
        .args(["--tg-supervise-secs", "0", "--step-channel", &channel])
        .args(["--awake-step-secs", awake])
        .stdout(Stdio::null())
        .stderr(err);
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
/// runs. The grace of the question ends while the turn still moves.
#[test]
fn a_request_during_a_long_turn_restarts_the_seat_only_when_the_turn_stands_still() {
    let (rig, id) = conversation("idle-queued-request");
    age_start(&rig, 60 * 60);
    adds(&rig, 50 * 60, ROLE, "state", r#","ref":"working""#);
    owner_asked(&rig, 31 * 60);
    let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, DELIVERED);
    works_through(&rig, &mut watch, 5);
    // The last of these cycles saw the turn move, and ten awake minutes follow it.
    cycles_restart(&rig, &mut watch, 2);
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 1, "one question");
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// The watching session records its main pane, as a real launch does.
fn has_a_lead(rig: &Rig) {
    ae::meta::rewrite(&rig.tool.dir, "main_pane", Some(&rig.tool.pane)).expect("the lead's pane");
}

/// One alert was reserved, typed to the lead of the watching session and recorded, and
/// it says what to do. The orchestrator itself was left alone.
fn a_lead_was_told(rig: &Rig) {
    wait_for("the result of the alert", || {
        fs::read_to_string(journal(rig)).is_ok_and(|text| text.contains(ALERT_RESULT_ACTION))
    });
    let (told, results) = (rows(rig, ALERT_ACTION), rows(rig, ALERT_RESULT_ACTION));
    assert_eq!(told.len(), 1, "one alert: {told:?}");
    assert_eq!(results.len(), 1, "with one result: {results:?}");
    assert_eq!(told[0].actor, ACTOR);
    assert!(told[0].reference.is_some(), "a ref of its own: {told:?}");
    assert_eq!(told[0].reference, results[0].reference, "of this alert");
    assert_eq!(results[0].outcome.as_deref(), Some(DELIVERED));
    assert_eq!(typed_to_the_lead(rig), 1, "{}", rig.tool.submitted());
    let text = rig.tool.submitted();
    let (before, _) = text.split_once(INTERRUPT).expect("the command");
    let before = before
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    // Why the lead gets it, and what it does first.
    for part in [
        "orchestrator",
        "running work for 3 hours without an entry of its own",
        "look at its window",
    ] {
        assert!(before.contains(part), "{part}: {text}");
    }
    // The command ends a turn, so its own sentence says when it is allowed.
    let condition = before.rsplit(['.', ';']).next().unwrap_or_default();
    assert!(
        condition.trim_start().starts_with("if ") && condition.contains("no progress"),
        "only without progress: {text}"
    );
    assert_eq!(own_orders(rig), 0, "nothing was stopped");
}

/// The command that ends the running turn.
const INTERRUPT: &str = "ae orchestrator --restart --reason '<why>' --interrupt";

/// How often the lead of the watching session got that command.
fn typed_to_the_lead(rig: &Rig) -> usize {
    rig.tool.submitted().matches(INTERRUPT).count()
}

/// A second watching session with a live lead of its own.
struct OtherSession {
    dir: PathBuf,
    /// What its lead got.
    received: PathBuf,
}

impl OtherSession {
    fn new(rig: &Rig) -> Self {
        const NAME: &str = "second";
        const ID: &str = "0199c0de-dddd-4890-abcd-ef0123456789";
        let received = rig.root.join("received-second");
        let line = format!(
            "exec perl {} {} {} 400 codex 0",
            rig.root.join("faketui.pl").display(),
            received.display(),
            rig.root.join("enters-second").display()
        );
        let pane = rig.tmux(&[
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-x",
            "400",
            "-y",
            "40",
            "-s",
            NAME,
            &line,
        ]);
        let pane = pane.trim();
        for (option, value) in [("@ae_slot", "main"), ("@ae_agent", "lead")] {
            rig.tmux(&["set-option", "-p", "-t", pane, option, value]);
        }
        for (option, value) in [("@ae_session_uuid", ID), ("@ae_main_pane", pane)] {
            rig.tmux(&["set-option", "-t", NAME, option, value]);
        }
        wait_for("the box of the second lead", || {
            rig.tmux(&["capture-pane", "-p", "-t", pane])
                .contains("fake-model")
        });
        let dir = rig.root.join("sessions").join(NAME);
        fs::create_dir_all(&dir).expect("a second session");
        fs::copy(rig.tool.dir.join("meta"), dir.join("meta")).expect("its meta");
        for (key, value) in [
            ("session", NAME),
            ("session_id", ID),
            ("launch_id.main", "tok-second"),
            ("main_pane", pane),
        ] {
            ae::meta::rewrite(&dir, key, Some(value)).expect("its own identity");
        }
        fs::write(dir.join("events.jsonl"), "").expect("its journal");
        Self { dir, received }
    }

    /// How often its lead got the command.
    fn typed(&self) -> usize {
        let text = fs::read_to_string(&self.received).unwrap_or_default();
        text.matches(INTERRUPT).count()
    }
}

/// The seat is silent for three hours already, but this watchdog has only begun to
/// watch it. The turn runs for more than three hours of its own: a lead is told once.
/// Then the turn stands still.
#[test]
fn a_turn_of_more_than_three_hours_is_told_to_a_lead_and_stopped_only_when_it_freezes() {
    let (rig, id) = silent("idle-queued-hours");
    has_a_lead(&rig);
    let mut watch = first_cycle_asks(&rig, FIFTEEN_MINUTES, DELIVERED);
    works_through(&rig, &mut watch, 11);
    assert!(rows(&rig, ALERT_ACTION).is_empty(), "it is too early");
    works_through(&rig, &mut watch, 4);
    a_lead_was_told(&rig);
    // The last cycle saw the turn move. This one sees the same frame.
    cycles_restart(&rig, &mut watch, 0);
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// The work that `draws` shows stands still by design or proves nothing by it. For more
/// than three watched hours nothing is stopped, and then a lead is told once.
fn is_never_stopped(tag: &str, draws: fn(&Rig)) {
    let (rig, _) = silent(tag);
    has_a_lead(&rig);
    let mut watch = first_cycle_asks(&rig, FIFTEEN_MINUTES, DELIVERED);
    draws(&rig);
    orders_nothing(&rig, &mut watch, 11, "it still works");
    assert!(rows(&rig, ALERT_ACTION).is_empty(), "it is too early");
    orders_nothing(&rig, &mut watch, 5, "nor is it stopped later");
    a_lead_was_told(&rig);
    tool_lives(&rig, 1, tag);
}

/// A shell in the background is work that only the footer of an idle screen shows.
#[test]
fn background_work_is_never_stopped() {
    is_never_stopped("idle-background", draws_background_work);
}

/// The reset of the limit has passed and its rows still stand on the screen, beside a
/// shell that runs in the background when `shell` says so.
fn draws_an_expired_limit(rig: &Rig, shell: bool) {
    let frame = limit_until(&passed_hour(rig));
    if !shell {
        return draws(rig, &frame, "(shift+tab to cycle)");
    }
    let modes = "on (shift+tab to cycle)";
    assert_eq!(frame.matches(modes).count(), 1, "SETUP: one mode row");
    let frame = frame.replace(modes, "on · 1 shell · ↓ to manage");
    assert!(limit_stands(&frame), "SETUP: this limit stands");
    draws(rig, &frame, "on · 1 shell · ↓ to manage");
}

#[test]
fn background_work_beside_an_expired_limit_is_never_stopped() {
    is_never_stopped("idle-limit-shell", |rig| draws_an_expired_limit(rig, true));
}

/// The same screen without the shell: nothing works, so the silent seat is restarted.
#[test]
fn an_expired_limit_without_background_work_is_restarted() {
    let (rig, id) = silent("idle-limit-expired");
    let mut watch = first_cycle_asks(&rig, FIVE_MINUTES, DELIVERED);
    draws_an_expired_limit(&rig, false);
    cycles_restart(&rig, &mut watch, 3);
    assert_eq!(tool_lives(&rig, 2, "the restart"), format!("resume {id}"));
}

/// The counter of the turn before is on the screen. The running turn has none, so its
/// still frame does not prove that it is frozen.
#[test]
fn a_still_turn_without_a_counter_is_never_stopped() {
    is_never_stopped("idle-no-counter", |rig| {
        draws(rig, &turn_without_a_counter(), "esc to interrupt");
        let drawn = screen(rig);
        assert!(drawn.contains("Brewed for 0s"), "SETUP: {drawn}");
        assert!(drawn.contains("Computing…"), "SETUP: {drawn}");
    });
}

/// The leg of an alert against the seat that `rig` shows.
fn alerts(rig: &Rig) -> OwnedChild {
    alerts_from(rig, &rig.tool.dir)
}

/// The same from the watchdog of the session at `watching`.
fn alerts_from(rig: &Rig, watching: &Path) -> OwnedChild {
    let (basis, start) = (basis(rig), start_of(rig));
    let tail = ["alert", "silent", &basis, &start, "-", "-", "10800"];
    leg_of(rig, watching, tail)
}

/// The message is reserved before it is typed. While the first delivery is under way,
/// and after its leg died behind the typed message, the watchdog of another session
/// sends none to its own lead.
#[test]
fn an_alert_in_flight_is_not_sent_a_second_time() {
    let (rig, _) = unanswered("idle-alert-flight");
    has_a_lead(&rig);
    let other = OtherSession::new(&rig);
    turn_goes_on(&rig, 60);
    let held = shim(&rig).join("held-enter");
    let written = || [ALERT_ACTION, ALERT_RESULT_ACTION].map(|action| rows(&rig, action).len());
    for (round, dies) in [(1, false), (2, true)] {
        arm(&rig, "hold-enter");
        let first = alerts(&rig);
        wait_for("the first delivery", || held.exists());
        assert_eq!(written(), [round, round - 1], "reserved before the end");
        // The turn goes on, as it does between any two looks.
        turn_goes_on(&rig, if dies { 62 } else { 61 });
        ends(alerts_from(&rig, &other.dir));
        assert_eq!(written(), [round, round - 1], "one is in flight");
        assert_eq!(other.typed(), 0, "the other lead, in flight");
        if dies {
            drop(first);
            fs::remove_file(&held).expect("the leg is gone");
        } else {
            fs::remove_file(&held).expect("release the first leg");
            let out = ends(first);
            assert_eq!(written(), [1, 1], "its result: {}", words(&out));
        }
        ends(alerts_from(&rig, &other.dir));
        assert_eq!(
            written(),
            [round, 1],
            "one alert, and no result of a dead leg"
        );
        assert_eq!(typed_to_the_lead(&rig), round, "one message");
        assert_eq!(other.typed(), 0, "the other lead, dies {dies}");
        // Three hours later the next one is allowed, with or without a result.
        age_files(&rig, HOURS);
    }
    let out = ends(alerts_from(&rig, &other.dir));
    assert_eq!(written(), [3, 2], "after a lost result: {}", words(&out));
    let result = rows(&rig, ALERT_RESULT_ACTION).pop().expect("the last one");
    assert_eq!(result.outcome.as_deref(), Some(DELIVERED), "{result:?}");
    assert_eq!(
        typed_to_the_lead(&rig),
        2,
        "the first lead got no other one"
    );
    wait_for("the lead of the session that looked", || other.typed() == 1);
    assert_eq!(own_orders(&rig), 0, "nothing was stopped");
}

/// The lead writes something of its own, so its box takes no message. The next look may
/// try again.
#[test]
fn a_refused_alert_is_tried_again() {
    let (rig, _) = unanswered("idle-alert-refused");
    has_a_lead(&rig);
    turn_goes_on(&rig, 60);
    let lead = rig.tool.pane.clone();
    rig.tmux(&["send-keys", "-t", &lead, "-l", "my own text"]);
    wait_for("the text of the lead", || {
        rig.tmux(&["capture-pane", "-p", "-t", &lead])
            .contains("my own text")
    });
    ends(alerts(&rig));
    let results = rows(&rig, ALERT_RESULT_ACTION);
    assert_eq!(results.len(), 1, "one attempt: {results:?}");
    assert_eq!(results[0].outcome.as_deref(), Some(REFUSED), "{results:?}");
    rig.tmux(&["send-keys", "-t", &lead, "C-u"]);
    wait_for("the empty box of the lead", || {
        !rig.tmux(&["capture-pane", "-p", "-t", &lead])
            .contains("my own text")
    });
    ends(alerts(&rig));
    let results = rows(&rig, ALERT_RESULT_ACTION);
    assert_eq!(results.len(), 2, "the second attempt: {results:?}");
    assert_eq!(
        results[1].outcome.as_deref(),
        Some(DELIVERED),
        "{results:?}"
    );
    assert_eq!(typed_to_the_lead(&rig), 1, "one message");
}

/// At the look of the leg the turn is over, or its three hours are not.
#[test]
fn an_alert_that_is_not_due_at_the_last_look_is_not_sent() {
    let (rig, _) = unanswered("idle-alert-late");
    has_a_lead(&rig);
    ends(alerts(&rig));
    assert!(rows(&rig, ALERT_ACTION).is_empty(), "the seat is idle");
    turn_goes_on(&rig, 60);
    let early = ["-", "-", "10740"];
    ends(leg_after(&rig, Step::Alert, Cause::Silent, early));
    assert!(rows(&rig, ALERT_ACTION).is_empty(), "minute 179");
    ends(alerts(&rig));
    assert_eq!(rows(&rig, ALERT_ACTION).len(), 1, "control: minute 180");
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

/// ae pasted the question of this start `ago` seconds back and pressed no Enter.
fn holds_the_question(rig: &Rig, ago: i64) {
    let reason = format!(r#""reason":"{}""#, start_of(rig));
    for (action, more) in [
        (QUESTION_ACTION, reason.as_str()),
        (QUESTION_RESULT_ACTION, r#""outcome":"paste-held""#),
    ] {
        let more = format!(r#","target":"{ROLE}","ref":"held-1",{more}"#);
        adds(rig, ago, ACTOR, action, &more);
    }
}

/// Three hours ago ae pasted the question and pressed no Enter, so its text still stands in the box. The
/// lead of the watching session hears of that once.
///
/// Guard: green on `05f459ae9`. No older test takes this alert to the lead.
///
/// Kills: the words of the other alert, which speak of running work and name a command that ends a turn,
/// a second alert hours later, a second question and a restart.
#[test]
fn a_question_that_stays_in_the_box_is_told_to_the_lead_once() {
    let (rig, _) = stands_with_a_draft("idle-alert-held", DRAFT, HOURS);
    has_a_lead(&rig);
    let start = start_of(&rig);
    holds_the_question(&rig, HOURS);
    let out = ends(alerts(&rig));
    let results = rows(&rig, ALERT_RESULT_ACTION);
    assert_eq!(
        rows(&rig, ALERT_ACTION).len(),
        1,
        "one alert: {}",
        words(&out)
    );
    assert_eq!(results.len(), 1, "with one result: {results:?}");
    assert_eq!(
        results[0].outcome.as_deref(),
        Some(DELIVERED),
        "{results:?}"
    );
    let text = rig.tool.submitted();
    let said = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let said = said.to_lowercase();
    for part in ["orchestrator", "health check", "no enter", "draft"] {
        assert!(said.contains(part), "{part}: {text}");
    }
    assert!(!said.contains("running work"), "nothing runs: {text}");
    assert_eq!(typed_to_the_lead(&rig), 0, "no turn to end: {text}");

    // Only the alert gets older. The question is still one of this start.
    age_files(&rig, HOURS);
    let asked = rows(&rig, QUESTION_ACTION);
    assert_eq!(asked.len(), 1, "asked once: {asked:?}");
    assert_eq!(start_of(&rig), start, "SETUP: the same start");
    assert_eq!(asked[0].reason.as_deref(), Some(start.as_str()), "SETUP");
    ends(alerts(&rig));
    assert_eq!(rows(&rig, ALERT_ACTION).len(), 1, "told once");
    assert_eq!(rows(&rig, QUESTION_ACTION).len(), 1, "asked once");
    assert_eq!(own_orders(&rig), 0, "nothing was stopped");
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

fn works_over_a_held_question(tag: &str, ago: i64) -> Rig {
    let (rig, _) = silent(tag);
    has_a_lead(&rig);
    draws(&rig, &turn_without_a_counter(), "esc to interrupt");
    holds_the_question(&rig, ago);
    rig
}

fn is_told_of_running_work(tag: &str, ago: i64) {
    let rig = works_over_a_held_question(tag, ago);
    let out = ends(alerts(&rig));
    assert_eq!(rows(&rig, ALERT_ACTION).len(), 1, "{}", words(&out));
    a_lead_was_told(&rig);
}

#[test]
fn running_work_is_told_over_a_question_held_a_quarter_ago() {
    is_told_of_running_work("idle-alert-new-hold", QUARTER);
}

#[test]
fn running_work_over_a_long_held_question_is_told_as_running_work() {
    is_told_of_running_work("idle-alert-old-hold", HOURS);
}

/// The turn ends in a draft after the first look of the leg. The long hold is still due.
#[test]
fn a_draft_before_dispatch_takes_back_the_word_about_running_work() {
    let rig = works_over_a_held_question("idle-alert-draft-late", HOURS);
    let step = (Step::Alert, Cause::Silent);
    let out = between_the_looks(&rig, step, ["-", "-", "10800"], || {
        draws(&rig, DRAFT, "a synthetic draft");
        has_the_draft(&rig);
    });
    assert_eq!(rows(&rig, ALERT_ACTION).len(), 1, "{}", words(&out));
    let said = rig.tool.submitted();
    let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(said.contains("pressed no Enter"), "{said}");
    assert_eq!(typed_to_the_lead(&rig), 0, "no turn to end: {said}");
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

/// The turn changes between the cycle and the leg, or while the leg waits for the lock,
/// after a first look that saw the frame of the cycle. That saves the seat at any
/// time, and work in the background saves it even when nothing changes.
#[test]
fn a_leg_never_stops_work_that_goes_on() {
    type Draws = fn(&Rig);

    let silent = (Step::Restart, Cause::Silent);
    let (rig, _) = unanswered("idle-long-turn");
    let mut minute = 1;
    turn_goes_on(&rig, minute);
    for watched in ["10740", "10800", "36000"] {
        let shown = hash(&rig);
        let seen = [shown.as_str(), "working", watched];
        untouched(&rig, "it moves before the stop", || {
            between_the_looks(&rig, silent, seen, || {
                minute += 1;
                turn_goes_on(&rig, minute);
                assert_ne!(shown, hash(&rig), "SETUP: another frame");
            })
        });
        untouched(&rig, "it moved before the first look", || {
            ends(leg_after(&rig, silent.0, silent.1, seen))
        });
    }
    assert_eq!(
        own_orders(&rig),
        3,
        "only the legs that waited gave an order"
    );
    tool_lives(&rig, 1, "the running turn");

    let (rig, _) = unanswered("idle-long-shell");
    let shells: [(&str, Draws); 2] = [
        ("working-background", |rig| turn_beside_a_shell(rig, 1)),
        ("background", draws_background_work),
    ];
    for (state, draws) in shells {
        draws(&rig);
        let frame = if state == "background" {
            "-".to_owned()
        } else {
            hash(&rig)
        };
        for watched in ["10740", "10800", "36000"] {
            untouched(&rig, state, || {
                let seen = [frame.as_str(), state, watched];
                ends(leg_after(&rig, silent.0, silent.1, seen))
            });
        }
    }
    tool_lives(&rig, 1, "the shell");
}

/// The counter of a live Codex turn moves every second, so a still one is frozen. A
/// row that the pane clipped before its counter proves nothing.
#[test]
fn a_still_codex_turn_is_stopped_only_with_a_counter() {
    let clipped = CODEX_TURN.replace("(5m 03s • esc to interrupt)", "(");
    for (tag, frame, orders) in [
        ("idle-codex-clipped", clipped.as_str(), 0),
        ("idle-codex-frozen", CODEX_TURN, 1),
    ] {
        let rig = codex(tag);
        draws(&rig, CODEX_IDLE, "f2 to view");
        age_start(&rig, HOURS);
        was_asked(&rig);
        draws(&rig, frame, "gpt-5.6-sol xhigh · ~/projects/workspace/ae");
        let shown = hash(&rig);
        let seen = [shown.as_str(), "working", "900"];
        let out = ends(leg_after(&rig, Step::Restart, Cause::Silent, seen));
        assert_eq!(own_orders(&rig), orders, "{tag}: {}", words(&out));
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
fn a_shell_beside_a_frozen_turn_is_never_stopped() {
    is_never_stopped("idle-frozen-shell", |rig| turn_beside_a_shell(rig, 1));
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
    // The section under one heading says all of it, in as many paragraphs as it needs.
    let from = page[..at].rfind("\n## ").expect("the heading above it");
    let to = page[at..].find("\n## ").map_or(page.len(), |end| at + end);
    let text = page[from..to].to_lowercase();
    for word in ["by default", "watchdog", "restart", "orchestrator"] {
        assert!(text.contains(word), "what ae does, {word}: {text}");
    }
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

// The probe of the orchestrator's own watchdog under an old limit row.

/// [`LIMIT_ROW`] as a resumed conversation draws it: the limited turn of long ago and
/// an empty box, without the rows that only a running limit has.
fn old_limit() -> String {
    let frame = resets_later(LIMIT_ROW, "12am");
    let rows: Vec<&str> = frame
        .lines()
        .filter(|row| !row.contains("Usage limit reached") && !row.contains("Continuing auto"))
        .collect();
    let frame = rows.join("\n");
    assert!(limit_stands(&frame), "SETUP: only a turn can end this row");
    frame
}

/// The same screen after the probe met the limit again: its echo, and the same limit
/// row below that.
fn refused_probe() -> String {
    let frame = old_limit();
    let rows: Vec<&str> = frame.lines().collect();
    let at = |start: &str| {
        rows.iter()
            .position(|row| row.starts_with(start))
            .expect("SETUP: a captured row")
    };
    let (cell, done, rule) = (at("  ⎿"), at("✻ "), at("─"));
    let echo = format!("\n❯ ⟦ae:msg from {ACTOR}⟧\n  {LIMIT_PROBE_TEXT}");
    [
        rows[..=done].join("\n"),
        echo,
        rows[cell..=done].join("\n"),
        String::new(),
        rows[rule..].join("\n"),
    ]
    .join("\n")
}

/// The orchestrator's own watchdog. As in real life it runs in the window `ae-monitor`
/// of that session, because the seat takes a turn only from a caller in its own session.
fn own_watchdog(rig: &Rig) -> Watchdog {
    let list = ["list-panes", "-s", "-t", ROLE, "-F"];
    let panes = rig.tmux(&[&list[..], &["#{window_name} #{pane_id}"]].concat());
    let found = panes
        .lines()
        .find_map(|line| line.strip_prefix("ae-monitor "));
    let pane = found.map_or_else(
        || {
            let window = [
                "new-window",
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-n",
                "ae-monitor",
            ];
            let at = format!("={ROLE}:");
            rig.tmux(&[&window[..], &["-t", &at, "exec sleep 600"]].concat())
        },
        ToOwned::to_owned,
    );
    let err = fs::File::options()
        .create(true)
        .append(true)
        .open(rig.root.join("watch.err"))
        .expect("the errors of the watchdog");
    let cmd = private(ae(), rig, Some(pane.trim()));
    let how = (false, FIVE_MINUTES);
    watchdog_as(cmd, rig, &role_dir(rig), how, Stdio::from(err))
}

/// The tool records what is typed from now on.
fn records_input(rig: &Rig) {
    fs::write(rig.root.join("typed"), "").expect("let the tool record its input");
}

fn typed(rig: &Rig) -> String {
    fs::read_to_string(rig.root.join("typed")).expect("the record of the input")
}

/// The next cycles of the orchestrator's own watchdog type the probe as one turn.
fn probe_comes(rig: &Rig, watch: &mut Watchdog) -> Event {
    let sent = || rows(rig, LIMIT_PROBE_ACTION).pop();
    let used = watch.stepper.step_until(|| sent().is_some());
    let said = || fs::read_to_string(rig.root.join("watch.err")).unwrap_or_default();
    assert!(used.is_some(), "a probe comes: {}{}", screen(rig), said());
    let row = sent().expect("the row of the probe");
    assert_ne!(row.outcome.as_deref(), Some(REFUSED), "{row:?}: {}", said());
    // The text itself has a line break, so only the last key ends the turn.
    wait_for("the typed turn", || {
        let text = typed(rig);
        text.contains(LIMIT_PROBE_TEXT) && text.ends_with('\r')
    });
    row
}

/// A lead restarts the orchestrator, and the resumed conversation still shows its old
/// limit row. The new start gets one real turn once it is two minutes old.
#[test]
fn an_old_limit_row_after_a_restart_gets_one_turn() {
    let (rig, _) = conversation("idle-probe");
    stands_at(&rig, &old_limit(), 0);
    records_input(&rig);
    let mut watch = own_watchdog(&rig);
    watch.stepper.step();
    assert_eq!(typed(&rig), "", "the start is too young");
    drop(watch);
    age_start(&rig, 150);
    let mut watch = own_watchdog(&rig);
    let probe = probe_comes(&rig, &mut watch);
    assert_eq!(probe.actor, ACTOR);
    let start = probe.reference.as_deref().unwrap_or_default();
    let pid = tool_pid(&rig);
    assert!(
        start.starts_with("main:") && start.ends_with(&format!(":{}", pid.trim())),
        "it names the start {pid}: {probe:?}"
    );
    watch.stepper.steps(3);
    assert_eq!(rows(&rig, LIMIT_PROBE_ACTION).len(), 1, "one probe");
    assert_eq!(typed(&rig).matches(LIMIT_PROBE_TEXT).count(), 1, "one turn");
    let told = told_by_the_watchdog(&rig);
    assert!(told.is_empty(), "a sent probe is no news: {told:?}");
    tool_lives(&rig, 2, "a probe stops nothing");
}

#[test]
fn onevoice164_a_sent_probe_that_leaves_the_limit_standing_costs_one_owner_line() {
    let (rig, _) = conversation("idle-probe-due");
    stands_at(&rig, &old_limit(), 150);
    records_input(&rig);
    let mut watch = own_watchdog(&rig);
    probe_comes(&rig, &mut watch);
    drop(watch);
    assert!(told_by_the_watchdog(&rig).is_empty());
    age_start(&rig, 125);
    let mut watch = own_watchdog(&rig);
    watch.stepper.steps(4);
    let lines = told_by_the_watchdog(&rig);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("usage limit"), "{lines:?}");
    assert_eq!(rows(&rig, LIMIT_PROBE_ACTION).len(), 1);
}

/// The seat moved away from this limit, so the old row of the next start opens no
/// move. The same row below the echo of the probe is a real refusal and opens one.
#[test]
fn a_probe_that_is_refused_opens_the_automatic_move() {
    let (rig, _) = conversation("idle-probe-refused");
    let limits = || rows(&rig, "limit");
    let open = || {
        let text = fs::read_to_string(journal(&rig)).expect("the journal");
        let read: Vec<Event> = text
            .lines()
            .filter_map(|line| Event::parse_line(line).ok())
            .collect();
        ae::autoreseat::episode(&read, ROLE, "main", ROLE).is_some_and(|of| of.terminal.is_none())
    };
    stands_at(&rig, &old_limit(), 0);
    let mut watch = own_watchdog(&rig);
    let used = watch.stepper.step_until(|| !limits().is_empty());
    assert!(used.is_some(), "SETUP: the row of the first limit");
    drop(watch);
    let moved = format!(r#","target":"{ROLE}","summary":"moved""#);
    adds(&rig, 0, ACTOR, ae::autoreseat::DONE_ACTION, &moved);
    assert!(!open(), "SETUP: the move ended that limit");
    age_start(&rig, OLD);
    let out = restart(&rig, &rig.tool.pane, "the next start");
    assert_eq!(out.0, Some(0), "SETUP: the restart: {}", words(&out));
    wait_for("the third start", || opened(&rig).len() == 3);
    age_start(&rig, 180);

    records_input(&rig);
    let mut watch = own_watchdog(&rig);
    let probe = probe_comes(&rig, &mut watch);
    // The probe was sent, and the screen did not change.
    watch.stepper.steps(2);
    assert!(!open(), "the old row opens nothing: {:?}", limits());
    draws(&rig, &refused_probe(), "(shift+tab to cycle)");
    let used = watch.stepper.step_until(open);
    assert!(used.is_some(), "the refusal opens it: {:?}", limits());
    let fresh = limits().pop().expect("the row of the refusal");
    assert_eq!(fresh.reference, probe.reference, "the limit of this start");
}

/// A person left text in the box: no key reaches it. The empty box gets the turn.
#[test]
fn a_draft_under_an_old_limit_row_gets_no_key() {
    let (rig, _) = conversation("idle-probe-draft");
    let free = old_limit();
    let rows_of: Vec<&str> = free
        .lines()
        .map(|row| {
            let bare = row.trim() == "❯";
            if bare { "❯ half a sentence" } else { row }
        })
        .collect();
    let draft = rows_of.join("\n");
    stands_at(&rig, &draft, 180);
    records_input(&rig);
    let drawn = screen(&rig);
    assert!(drawn.contains("half a sentence"), "SETUP: {drawn}");
    assert_ne!(
        occupancy(&drawn, InputModel::BorderDelimited),
        Occupancy::Idle,
        "SETUP: a box with text: {drawn}"
    );
    let mut watch = own_watchdog(&rig);
    watch.stepper.steps(3);
    assert_eq!(typed(&rig), "", "no key");
    draws(&rig, &free, "(shift+tab to cycle)");
    probe_comes(&rig, &mut watch);
}

/// The next cycle that decides on a probe has its answer; the row of that try.
fn probe_is_tried(rig: &Rig, watch: &mut Watchdog) -> Event {
    let tried = || rows(rig, LIMIT_PROBE_ACTION).pop();
    let used = watch.stepper.step_until(|| tried().is_some());
    let said = fs::read_to_string(rig.root.join("watch.err")).unwrap_or_default();
    assert!(used.is_some(), "a probe is tried: {}{said}", screen(rig));
    watch.stepper.steps(2);
    let all = rows(rig, LIMIT_PROBE_ACTION);
    let [row] = all.as_slice() else {
        panic!("one try: {all:?}: {said}");
    };
    row.clone()
}

/// The `send` of the orchestrator's session. It lets the tool start the turn in the
/// file `turn-starts` when the watchdog has already decided on its probe.
const SEND: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
use Time::HiRes qw(sleep);
my $root = '__ROOT__';
if (($ENV{_AE_EVENT_ACTION} // '') eq '__PROBE__' && rename("$root/turn-starts", "$root/screen")) {
    for (1 .. 200) {
        last if !-e "$root/screen";
        sleep(0.05);
    }
    sleep(0.3);
}
exec {'__AE__'} $0, @ARGV or die $!;
"#;

/// The watchdog saw an idle seat, and a turn starts before the paste. The probe is
/// for a seat that does nothing, so nothing is typed into that turn.
#[test]
fn a_turn_that_starts_before_the_paste_gets_no_probe() {
    let (rig, _) = conversation("idle-probe-turn");
    stands_at(&rig, &old_limit(), 150);
    records_input(&rig);
    let send = role_dir(&rig).join("send");
    // The helper is a link to the core: remove the link, never write through it.
    fs::remove_file(&send).expect("remove the link of the helper");
    let text = SEND
        .replace("__ROOT__", &rig.root.display().to_string())
        .replace("__PROBE__", LIMIT_PROBE_ACTION)
        .replace("__AE__", env!("CARGO_BIN_EXE_ae"));
    fs::write(&send, text).expect("the helper with a turn before it");
    fs::set_permissions(&send, fs::Permissions::from_mode(0o755)).expect("a program");
    let turn = rig.root.join("turn-starts");
    fs::write(&turn, TURN).expect("the turn that starts");

    let mut watch = own_watchdog(&rig);
    let row = probe_is_tried(&rig, &mut watch);
    // Only the visible screen, as a delivery reads it. In the history stand wider rows,
    // and the rule under a box counts only when no row is wider.
    let drawn = rig.tmux(&["capture-pane", "-p", "-t", &role_pane(&rig)]);
    assert!(!turn.exists(), "SETUP: the turn started: {drawn}");
    assert_eq!(
        (
            classify(&drawn, ToolKind::Claude),
            occupancy(&drawn, InputModel::BorderDelimited)
        ),
        (HarnessState::Busy, Occupancy::Idle),
        "SETUP: a running turn above an empty box: {drawn}"
    );
    assert_eq!(typed(&rig), "", "no key reaches the running turn");
    let told = told_by_the_watchdog(&rig);
    assert!(told.is_empty(), "nothing waits in the box: {told:?}");
    assert_eq!(row.outcome.as_deref(), Some(REFUSED), "{row:?}");
}

/// All that the watchdog told the owner. Under an old limit row, without a question or
/// a login error, only a probe that stays in the box is worth a word.
fn told_by_the_watchdog(rig: &Rig) -> Vec<String> {
    let mut told = rows(rig, "chat");
    told.retain(|row| row.actor == ACTOR);
    told.iter().map(|row| summary(row).to_owned()).collect()
}

/// What a person types right behind the paste of the probe.
const BEHIND: &str = " and one more thing";

/// A person types right behind the paste of the probe, and both stay in the box.
fn types_behind_the_probe(tag: &str) -> (Rig, Watchdog, Event) {
    let (rig, _) = conversation(tag);
    stands_at(&rig, &old_limit(), 150);
    records_input(&rig);
    fs::write(rig.root.join("joins"), BEHIND).expect("what a person types");

    let mut watch = own_watchdog(&rig);
    let row = probe_is_tried(&rig, &mut watch);
    let (input, drawn) = (typed(&rig), screen(&rig));
    assert_eq!(
        input.matches(LIMIT_PROBE_TEXT).count(),
        1,
        "SETUP: {input:?}"
    );
    assert!(
        !rig.root.join("joins").exists(),
        "SETUP: a person typed: {drawn}"
    );
    assert!(
        input.ends_with("\u{1b}[201~"),
        "no key after the paste: {input:?}"
    );
    assert!(
        drawn.contains(&format!("{LIMIT_PROBE_TEXT}{BEHIND}")),
        "both stay in the box: {drawn}"
    );
    (rig, watch, row)
}

/// The words of a person are not ae's to send, so no key follows the paste, and the
/// text stays in the box. Nobody knows what becomes of it: the probe is unconfirmed,
/// neither refused nor landed.
#[test]
fn text_typed_behind_the_probe_is_never_sent_with_it() {
    let (_rig, _watch, row) = types_behind_the_probe("idle-probe-joined");
    // Only this mark keeps a standing alert: a submit that is only called unverifiable
    // would end it, although no key was sent.
    assert_ne!(row.outcome.as_deref(), Some(REFUSED), "{row:?}");
    assert!(summary(&row).starts_with("[unconfirmed]"), "{row:?}");
    assert_eq!(row.unverifiable, None, "{row:?}");
    assert!(!ae::watchdog::reach_landing(&row), "{row:?}");
}

/// The text of the probe waits in the box, and ae may not send it. The owner hears it
/// once: which seat it is and what to do. Neither a later cycle nor a new watchdog
/// says it again.
#[test]
fn a_probe_that_stays_in_the_box_is_told_to_the_owner_once() {
    let (rig, mut watch, _) = types_behind_the_probe("idle-probe-told");
    let (told, input) = (told_by_the_watchdog(&rig), typed(&rig));
    let [notice] = told.as_slice() else {
        panic!("one notice: {told:?}");
    };
    assert!(
        notice.contains(&role_pane(&rig)) || notice.contains(ROLE),
        "it names the seat: {notice}"
    );
    let lower = notice.to_lowercase();
    assert!(
        ["check", "open", "clear", "remove", "edit", "press"]
            .iter()
            .any(|word| lower.contains(word)),
        "it says what to do: {notice}"
    );
    watch.stepper.steps(3);
    drop(watch);
    own_watchdog(&rig).stepper.steps(2);
    assert_eq!(told_by_the_watchdog(&rig), told, "told once");
    assert_eq!(typed(&rig), input, "no further paste or key");
    let drawn = screen(&rig);
    assert!(
        drawn.contains(&format!("{LIMIT_PROBE_TEXT}{BEHIND}")),
        "both still wait in the box: {drawn}"
    );
}

#[test]
fn onevoice164_an_unconfirmed_probe_does_not_speak_for_the_next_limit_of_the_same_start() {
    let (rig, mut watch, probe) = types_behind_the_probe("idle-probe-next");
    watch.stepper.steps(2);
    assert_eq!(told_by_the_watchdog(&rig).len(), 1);
    drop(watch);
    age_start(&rig, 125);
    let cleared = old_limit()
        .lines()
        .map(|line| {
            if line.contains("weekly limit") {
                "❯ try again\n⏺ READY"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    draws(&rig, &cleared, "READY");
    let mut watch = own_watchdog(&rig);
    watch.stepper.steps(3);
    let next = old_limit().replace("weekly limit", "session limit");
    draws(&rig, &next, "session limit");
    watch.stepper.steps(4);
    assert_eq!(rows(&rig, "limit").len(), 2);
    // The new latch has its own two-minute hold for a move verdict.
    drop(watch);
    age_start(&rig, 125);
    own_watchdog(&rig).stepper.steps(4);
    assert_eq!(rows(&rig, LIMIT_PROBE_ACTION).len(), 1);
    assert!(
        probe
            .reference
            .as_deref()
            .unwrap_or_default()
            .ends_with(&format!(":{}", tool_pid(&rig).trim()))
    );
    let lines = told_by_the_watchdog(&rig);
    let limits = lines.iter().filter(|line| line.contains("usage limit"));
    assert_eq!(limits.count(), 1, "{lines:?}");
}

mod draftturn_spec;
