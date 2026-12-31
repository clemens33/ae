//! The watchdog of any other session looks after the orchestrator: it asks a
//! silent one for a sign of life, restarts one that stays silent, stands
//! blocked or lost its tool, and starts one that crashed.
//!
//! [`decide`] is pure. What was asked and ordered stands in the orchestrator's
//! journal, so it survives every watchdog; only a watchdog's own waiting time
//! lives in its [`Watch`]. [`run`] is the detached leg of one decided step.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::restart::{self, ORDERED_ACTION, RESULT_ACTION, Target};
use crate::autoupgrade::Policy;
use crate::events::{Cursor, Event, EventLog, RoutingMember};
use crate::harness_state::{self, HarnessState};
use crate::inventory::ServerId;
use crate::store::{self, SourceRead};
use crate::telegram::bridge::Census;
use crate::time::Timestamp;
use crate::tool::{RefreshReads, ToolKind};
use crate::watchdog::MAIN_SLOT;
use crate::{deliver, lifecycle, meta, procs, tracked, transport, watchdog};

const GRACE: Duration = Duration::from_mins(15);
const PROTECT: Duration = Duration::from_hours(3);
const QUIET: i64 = 165 * 60;
const FOLLOW_UP: i64 = 10 * 60;
const UNANSWERED: i64 = 30 * 60;
const MAX_WAIT: i64 = 180 * 60;
const UNKNOWN_RESET: i64 = 5 * 3600;

// This exact summary is a journal key, even without a delivery result.
// Keep V1 in the reader when adding new wording to the writer.
const WORK_NOTICE_V1: &str = "The orchestrator has shown running work for 3 hours without an entry of its own. \
    Look at its window. If it makes no progress, run \
    ae orchestrator --restart --reason '<why>' --interrupt";

/// Who writes the rows of this module. Their text names the watching session.
pub const ACTOR: &str = "watchdog";

/// The question row in the orchestrator's journal. Its `ref` is new each time.
pub const QUESTION_ACTION: &str = "orchestrator-question";

/// The delivery verdict, with the reference of the question it answers.
pub const QUESTION_RESULT_ACTION: &str = "orchestrator-question-result";
/// A reservation for one warning to a watching session's lead.
pub const ALERT_ACTION: &str = "orchestrator-alert";
/// The delivery verdict for the warning with the same reference.
pub const ALERT_RESULT_ACTION: &str = "orchestrator-alert-result";
/// The tool accepted the question.
pub const DELIVERED: &str = "delivered";
/// The question could not be proven delivered.
pub const REFUSED: &str = "refused";

/// `outcome` of an `orchestrator-restart` order that forces a new conversation.
pub const NEW_CONVERSATION: &str = "new-conversation";

/// `outcome` of an `orchestrator-restart-result` that was refused because the
/// required conversation cannot resume. On a live seat this requires
/// positive evidence of loss.
pub const NO_RESUME: &str = "no-resume";

/// What the main pane shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pane {
    /// The tool waits for a turn.
    Idle,
    /// The tool waits with text in its drawn input box.
    Draft,
    /// Background work is visible on the main seat.
    Background,
    /// The screen or the observation of running work failed.
    Unreadable,
    /// A running turn with a visible elapsed counter and the frame digest.
    Working(String),
    /// A running turn whose frame has no proven elapsed counter.
    Untimed(String),
    /// A turn and a visible background job. A still frame cannot prove
    /// that the job has stopped.
    WorkingBackground(String),
    /// A proven usage limit and the reset time it names.
    Limit(Option<Timestamp>),
    /// The limit blocks delivery, but the job still runs across its reset.
    LimitWithBackground(Option<Timestamp>),
    /// The menu of Codex while its vendor makes a request wait. Its text is fixed
    /// and it closes by itself.
    CodexServiceWait,
    /// A vendor prompt, copy or resume wait, or an unrecognized visible frame.
    Blocked,
    /// The pane is dead or stands at a shell.
    Dead,
}

/// Whether the orchestrator's session runs, as its recorded server proves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Session {
    /// It runs since `created`. `start` names this exact start and its main
    /// pane: `<server pid>:<server start>:<$session id>:<session created>:<%pane>`.
    Live {
        created: Timestamp,
        start: String,
        pane: Pane,
    },
    /// It is proven not to run.
    Absent,
}

/// One look at the orchestrator.
#[derive(Debug, Clone)]
pub struct Facts<'a> {
    /// Every row of the orchestrator's readable journal, oldest first.
    pub rows: &'a [Event],
    /// The uuid of the orchestrator's session.
    pub uuid: &'a str,
    /// The recorded name of its main seat.
    pub main: &'a str,
    pub now: Timestamp,
    /// The watchdog's monotonic clock, which stands while the machine sleeps.
    pub awake: Duration,
    pub session: Session,
}

impl Facts<'_> {
    /// A reservation is shared by all watchers. A leg that died after
    /// Enter may already have reached the lead, so only a refusal releases it.
    fn alert_due(&self, held: Option<&Event>) -> bool {
        if held.is_some_and(|result| result.ts.seconds_until(self.now) < MAX_WAIT) {
            return false;
        }
        let Some(at) = self
            .rows
            .iter()
            .rposition(|row| row.actor == ACTOR && row.action == ALERT_ACTION)
        else {
            return true;
        };
        let sent = &self.rows[at];
        let later = &self.rows[at + 1..];
        let free = sent.ts.seconds_until(self.now) >= MAX_WAIT
            || later
                .iter()
                .filter_map(Self::refusal_of)
                .any(|id| sent.reference.as_deref() == Some(id));
        free && held.is_none_or(|result| !self.draft_reserved(result))
    }

    fn refusal_of(row: &Event) -> Option<&str> {
        let id = row.reference.as_deref()?;
        (row.actor == ACTOR
            && row.action == ALERT_RESULT_ACTION
            && row.outcome.as_deref() == Some(REFUSED))
        .then_some(id)
    }

    // Work can renew after a draft reminder. Check every reservation back
    // to the matched paste, even in the same second. Unknown words count.
    fn draft_reserved(&self, result: &Event) -> bool {
        let mut refused = std::collections::HashSet::new();
        for row in self.rows.iter().rev() {
            if std::ptr::eq(row, result) {
                break;
            }
            if let Some(id) = Self::refusal_of(row) {
                refused.insert(id);
            } else if row.actor == ACTOR
                && row.action == ALERT_ACTION
                && row.summary.as_deref() != Some(WORK_NOTICE_V1)
                && row
                    .reference
                    .as_deref()
                    .is_none_or(|id| !refused.contains(id))
            {
                return true;
            }
        }
        false
    }

    fn asked_at_limit(&self) -> bool {
        self.session.limit_key().is_some_and(|key| {
            self.rows.iter().rev().any(|row| {
                row.action == QUESTION_ACTION
                    && row.actor == ACTOR
                    && row.reason.as_deref() == Some(self.session.key())
                    && row.outcome.as_deref() == Some(key.as_str())
            })
        })
    }
}

/// What one watchdog process saw begin, by its own monotonic clock.
#[derive(Debug, Clone, Default)]
pub struct Watch {
    uuid: String,
    start: String,
    boundary: Option<Timestamp>,
    life: Option<Timestamp>,
    marks: usize,
    since: Duration,
    work_since: Option<Duration>,
    unreadable: Option<Duration>,
    refused: Option<(String, Duration)>,
    absence: Option<String>,
    frame: Option<(String, Duration)>,
    question: Option<(String, Duration)>,
    pending: Option<(String, Duration)>,
    fault: Option<(Cause, Duration)>,
}

/// What is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Ask for a sign of life.
    Question,
    /// Ask the observing session's main seat to inspect visible work.
    Alert,
    /// Restart with the recorded conversation.
    Restart,
    /// Restart with a new conversation, also when the recorded one is readable.
    RestartNew,
    /// Start the stopped session.
    Start,
}

impl Step {
    const ALL: [Self; 5] = [
        Self::Question,
        Self::Alert,
        Self::Restart,
        Self::RestartNew,
        Self::Start,
    ];

    /// The step's word in the argv of the leg.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Question => "question",
            Self::Alert => "alert",
            Self::Restart => "restart",
            Self::RestartNew => "restart-new",
            Self::Start => "start",
        }
    }

    fn message(self) -> bool {
        matches!(self, Self::Question | Self::Alert)
    }
}

/// Why a step is due. The leg proves it again directly before the stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// No sign of life, or work left unanswered.
    Silent,
    /// The start never became idle and gave no sign of life.
    Blocked,
    /// The main pane is dead or stands at a shell.
    Dead,
    /// The session does not run, and nobody ordered that.
    Absent,
}

impl Cause {
    fn fault(self, history: &History<'_>) -> &'static str {
        match self {
            Self::Silent
                if history
                    .delivery
                    .is_some_and(|row| row.outcome.as_deref() == Some(REFUSED)) =>
            {
                "could not receive the health check"
            }
            Self::Silent => "has not answered the health check",
            Self::Dead => "has lost its tool",
            Self::Blocked => "has not finished starting",
            Self::Absent => "is no longer running",
        }
    }

    /// The cause's word in the argv of the leg.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::Blocked => "blocked",
            Self::Dead => "dead",
            Self::Absent => "absent",
        }
    }
}

/// A due step. `basis` is the row it was decided on: the `ref` of the newest
/// question or restart order in the journal, `-` with none. `start` is the
/// judged start as [`Session::Live`] names it, `-` for an absent session. The
/// leg acts only while both are unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub step: Step,
    pub cause: Cause,
    pub basis: String,
    pub start: String,
    /// The working frame seen by the watcher, or `-` for any other state.
    pub frame: String,
}

/// The global `[workspace] auto_restart_orchestrator` ruling.
#[must_use]
pub fn policy(global: &Path) -> Policy {
    match crate::config::read_global_workspace_key(global, "auto_restart_orchestrator") {
        Err(why) => Policy::Invalid(why),
        Ok(value) => match value.as_deref().map(str::trim) {
            None | Some("on") => Policy::Enabled,
            Some("off") => Policy::Disabled,
            Some(other) => Policy::Invalid(other.to_owned()),
        },
    }
}

/// A routed row must agree with the session and slot. The seat name is
/// the only evidence on a legacy row with no routing key.
fn main_seat(name: &str, slot: &RoutingMember, id: &RoutingMember, facts: &Facts<'_>) -> bool {
    (name == facts.main || name == tracked::ORCHESTRATOR_DISPLAY)
        && !crate::config::is_reserved_actor(name)
        && (!slot.is_present() || slot.value() == Some(MAIN_SLOT))
        && (!id.is_present() || id.value() == Some(facts.uuid))
}

fn incoming(row: &Event, facts: &Facts<'_>) -> bool {
    if watchdog::refused_notice(row) {
        return false;
    }
    matches!(
        row.action.as_str(),
        "owner-input"
            | "ask"
            | tracked::DISPATCH_REQUEST
            | tracked::ABANDONED_ACTION
            | tracked::STEER_INPUT_ACTION
    ) && main_seat(
        row.target
            .as_deref()
            .map_or("", |name| name.rsplit(':').next().unwrap_or(name)),
        &row.target_slot,
        &row.target_session_id,
        facts,
    ) && row
        .target_session_uuid
        .as_deref()
        .is_none_or(|id| id == facts.uuid)
}

/// Journal order breaks ties between rows in the same second. A watchdog
/// restart resets the start clock but preserves the unanswered episode.
#[derive(Default)]
struct History<'a> {
    basis: Option<&'a str>,
    question: Option<&'a Event>,
    delivery: Option<&'a Event>,
    marks: usize,
    starts: Starts<'a>,
    life: Option<Timestamp>,
    first: Option<Timestamp>,
    boundary: Option<Timestamp>,
    asked: Option<Timestamp>,
    last_attempt: Option<Timestamp>,
    attempts: usize,
    no_resume: bool,
    stopped: bool,
    last_notice: Option<Timestamp>,
    spoke: bool,
}

/// Only consecutive proven resumes of the same conversation can implicate
/// that conversation. A repair of an absent session breaks the chain.
#[derive(Default)]
struct Starts<'a> {
    current: Option<&'a str>,
    resumed: Option<&'a str>,
    previous: Option<&'a str>,
    lost: Option<&'a str>,
    refusal: Option<&'a Event>,
}

impl Starts<'_> {
    fn repeated(&self) -> Option<&str> {
        self.resumed.filter(|id| self.previous == Some(*id))
    }
}

fn journal_proof(rows: &[Event], uuid: &str, now: Timestamp) -> Result<(), &'static str> {
    if rows.iter().any(|row| row.ts > now) {
        return Err("the orchestrator journal has a future timestamp; check the clock");
    }
    if !rows
        .iter()
        .rev()
        .find(|row| row.action == "session-start")
        .is_some_and(|row| {
            row.target_session_id.value() == Some(uuid)
                && row
                    .target_session_uuid
                    .as_deref()
                    .is_none_or(|id| id == uuid)
        })
    {
        return Err("the journal lacks a session-start for this orchestrator uuid");
    }
    Ok(())
}

fn hanging(order: &Event) -> bool {
    matches!(order.reason.as_deref(), Some("blocked" | "dead"))
}

impl<'a> History<'a> {
    fn read(facts: &Facts<'a>) -> Self {
        let mut history = Self::default();
        let mut intent: Option<&Event> = None;
        let mut stopping = None;
        let mut hung = None;
        for row in facts.rows {
            let reference = row.reference.as_deref().filter(|id| !id.is_empty());
            let automatic = row.actor == ACTOR;
            let order =
                intent.filter(|order| reference.is_some() && order.reference == row.reference);
            match row.action.as_str() {
                "session-start" => {
                    let linked = automatic && reference.is_some() && stopping == reference;
                    history.started(row, if linked { hung.take() } else { None });
                    stopping = None;
                    hung = None;
                    intent = None;
                }
                lifecycle::STOP_REQUEST_ACTION | "end-request" => {
                    // Only an explicit link to an open order authorizes repair.
                    let restart = order.filter(|order| {
                        row.action == lifecycle::STOP_REQUEST_ACTION && order.actor == row.actor
                    });
                    stopping = restart.and(reference);
                    history.stopped = restart.is_none();
                    hung = None;
                    if let Some(order) = restart
                        && automatic
                    {
                        if !history.spoke && hanging(order) {
                            hung = history.starts.resumed.take();
                        }
                        history.attempt(row.ts);
                    }
                    intent = None;
                }
                lifecycle::STOP_RESULT_ACTION | "end-result" => {
                    if row.action == "end-result" || reference.is_none() || stopping != reference {
                        history.stopped =
                            row.action == "end-result" || crate::restore::is_clean_stop(row);
                        stopping = None;
                        intent = None;
                    }
                }
                crate::taskrec::SEAT_LAUNCH | crate::reseat::RESEAT_ACTION | "relaunch"
                    if row.target_slot.value() == Some(MAIN_SLOT)
                        || row.target.as_deref() == Some(facts.main) =>
                {
                    history.boundary = Some(row.ts);
                    history.marks += 1;
                    history.starts = Starts::default();
                    history.spoke = false;
                    history.question = None;
                }
                QUESTION_ACTION if automatic => {
                    history.basis = reference;
                    history.question = Some(row);
                    history.delivery = None;
                }
                QUESTION_RESULT_ACTION
                    if automatic
                        && reference.is_some()
                        && history
                            .question
                            .is_some_and(|ask| ask.reference == row.reference) =>
                {
                    history.delivery = Some(row);
                }
                ORDERED_ACTION => {
                    history.basis = reference;
                    intent = Some(row);
                }
                RESULT_ACTION => {
                    history.result(row, order);
                    if order.is_some() {
                        intent = None;
                    }
                    if stopping == reference {
                        stopping = None;
                    }
                }
                "chat"
                    if row.actor == "ae:restart"
                        && reference.is_some_and(|id| id.starts_with("watchdog:stopped:")) =>
                {
                    history.last_notice = Some(row.ts);
                }
                _ if main_seat(&row.actor, &row.actor_slot, &row.actor_session_id, facts) => {
                    history.lived(row.ts);
                    hung = None;
                }
                _ if incoming(row, facts) => {
                    history.asked.get_or_insert(row.ts);
                }
                _ => {}
            }
        }
        history
    }

    fn lived(&mut self, at: Timestamp) {
        self.life = Some(at);
        self.marks += 1;
        self.spoke = true;
        self.asked = None;
        self.question = None;
        self.starts = Starts::default();
        self.attempts = 0;
        self.no_resume = false;
        self.last_attempt = None;
    }

    fn started(&mut self, row: &'a Event, previous: Option<&'a str>) {
        if row.actor != ACTOR {
            *self = Self {
                basis: self.basis,
                marks: self.marks,
                ..Self::default()
            };
        }
        self.marks += 1;
        self.first.get_or_insert(row.ts);
        self.boundary = Some(row.ts);
        self.no_resume = false;
        self.spoke = false;
        self.question = None;
        self.stopped = false;
        self.starts = Starts {
            current: row.reference.as_deref(),
            previous,
            ..Starts::default()
        };
    }

    fn result(&mut self, row: &'a Event, order: Option<&'a Event>) {
        let reason = row.reason.as_deref().filter(|id| !id.is_empty());
        if self.starts.current.is_some()
            && self.starts.current == row.reference.as_deref()
            && matches!(row.outcome.as_deref(), None | Some("restarted"))
        {
            self.starts.resumed = reason;
        }
        // A fresh start refused before the stop uses up the old loss
        // evidence. If the store came back, try the old id next time.
        if order.is_some_and(|order| {
            order.actor == ACTOR && order.outcome.as_deref() == Some(NEW_CONVERSATION)
        }) && self.starts.refusal.is_some()
        {
            self.starts.lost = None;
            self.starts.refusal = None;
            self.no_resume = false;
        }
        if row.actor == ACTOR
            && row.outcome.as_deref() == Some(NO_RESUME)
            && let Some(order) = order
        {
            self.attempt(row.ts);
            self.no_resume = true;
            if order.actor == ACTOR
                && reason.is_some()
                && (hanging(order) || matches!(order.reason.as_deref(), Some("silent" | "working")))
            {
                self.starts.lost = reason;
                self.starts.refusal = Some(order);
            }
        }
    }

    fn attempt(&mut self, at: Timestamp) {
        self.attempts += 1;
        self.last_attempt = Some(at);
        self.question = None;
    }

    /// The leg and a new watchdog must start the same clock, including when
    /// a request came in after the last sign of life on a sleeping machine.
    fn limit_anchor(&self, created: Timestamp) -> Timestamp {
        let start = self.boundary.unwrap_or(created);
        start.max(self.life.max(self.asked).unwrap_or(start))
    }

    fn since(&self, facts: &Facts<'_>) -> Timestamp {
        self.life.or(self.first).unwrap_or(match facts.session {
            Session::Live { created, .. } => created,
            Session::Absent => facts.now,
        })
    }

    fn question_for(&self, start: &str) -> Option<&'a Event> {
        self.question
            .filter(|row| row.reason.as_deref().is_none_or(|id| id == start))
    }

    // A held paste explains an idle box. Running work has its own clock
    // and advice even if the same question is still in the journal.
    fn held_question(&self, session: &Session) -> Option<&'a Event> {
        let Session::Live {
            start,
            pane: Pane::Idle | Pane::Draft,
            ..
        } = session
        else {
            return None;
        };
        self.question_for(start)?;
        self.delivery
            .filter(|row| row.outcome.as_deref() == Some(tracked::PASTE_HELD))
    }

    fn due(&self, facts: &Facts<'_>, step: Step, cause: Cause) -> Due {
        Due {
            step,
            cause,
            basis: self.basis.unwrap_or("-").to_owned(),
            start: facts.session.key().to_owned(),
            frame: match &facts.session {
                Session::Live {
                    pane:
                        Pane::Working(frame) | Pane::Untimed(frame) | Pane::WorkingBackground(frame),
                    ..
                } if !step.message() => frame.clone(),
                _ => "-".to_owned(),
            },
        }
    }
}

impl Session {
    /// Reserve this reset on the question itself, before the result is
    /// written. An unreadable reset counts as one standing limit too.
    fn limit_key(&self) -> Option<String> {
        match self {
            Self::Live {
                pane: Pane::Limit(reset) | Pane::LimitWithBackground(reset),
                ..
            } => Some(reset.map_or_else(
                || "limit:unknown".to_owned(),
                |at| format!("limit:{}", at.epoch()),
            )),
            _ => None,
        }
    }

    fn state(&self) -> &'static str {
        let Self::Live { pane, .. } = self else {
            return "absent";
        };
        match pane {
            Pane::Idle => "idle",
            Pane::Draft => "draft",
            Pane::Working(_) | Pane::Untimed(_) => "working",
            Pane::WorkingBackground(_) => "working-background",
            Pane::Background => "background",
            Pane::Blocked => "blocked",
            Pane::Dead => "dead",
            Pane::CodexServiceWait => "service-wait",
            Pane::Limit(_) | Pane::LimitWithBackground(_) => "limit",
            Pane::Unreadable => "unreadable",
        }
    }

    fn key(&self) -> &str {
        match self {
            Self::Live { start, .. } => start,
            Self::Absent => "-",
        }
    }
}

impl Watch {
    /// The detached leg inherits only the observed interval for this
    /// cause. A different fault needs its own continuous observation.
    fn for_leg(facts: &Facts<'_>, due: &Due) -> Self {
        let mut before = Self::default();
        let _ = decide(facts, &mut before);
        if due.step == Step::Question || due.cause != Cause::Silent {
            before.question = None;
        }
        if due.cause == Cause::Silent {
            before.fault = None;
        }
        if due.step.message() {
            // Two looks inside the leg cannot prove the turn was still
            // during the watcher's observation of running work.
            before.frame = None;
        }
        if due.step == Step::Question {
            // A question carries the silence clock, not the age of the work.
            before.work_since = None;
        }
        before
    }

    fn bind(&mut self, facts: &Facts<'_>, history: &History<'_>) {
        if self.uuid != facts.uuid
            || self.start != facts.session.key()
            || self.boundary != history.boundary
            || self.life != history.life
            || self.marks != history.marks
        {
            *self = Self {
                uuid: facts.uuid.to_owned(),
                start: facts.session.key().to_owned(),
                boundary: history.boundary,
                life: history.life,
                marks: history.marks,
                since: facts.awake,
                ..Self::default()
            };
        }
    }

    fn readable(&mut self, pane: &Pane, awake: Duration) -> bool {
        if *pane == Pane::Unreadable {
            self.unreadable.get_or_insert(awake);
            self.work_since = None;
            self.question = None;
            self.refused = None;
            self.pending = None;
            self.frame = None;
            self.fault = None;
            return false;
        }
        if self.unreadable.take().is_some() {
            self.since = awake;
        }
        true
    }

    /// The age of protected work and whether a turn with a counter drew a
    /// new frame. A still frame keeps its grace without showing progress.
    fn protected_work(&mut self, pane: &Pane, awake: Duration) -> (Option<Duration>, bool) {
        let counted = match pane {
            Pane::Working(frame) => Some(frame),
            _ => None,
        };
        let changed = self.frame.as_ref().map(|(seen, _)| seen) != counted;
        if changed {
            self.frame = counted.map(|frame| (frame.clone(), awake));
            self.fault = None;
        }
        if !matches!(
            pane,
            Pane::Working(_)
                | Pane::Untimed(_)
                | Pane::WorkingBackground(_)
                | Pane::LimitWithBackground(_)
                | Pane::Background
                | Pane::CodexServiceWait
        ) {
            self.work_since = None;
            return (None, false);
        }
        let since = *self.work_since.get_or_insert(awake);
        let frozen = self
            .frame
            .as_ref()
            .is_some_and(|(_, at)| awake.saturating_sub(*at) >= GRACE);
        let age = (!frozen).then(|| awake.saturating_sub(since));
        (age, changed && counted.is_some())
    }

    /// A strict resume failed without a stop. Observe the same silent
    /// seat or the same fault for another full grace before trying again.
    fn waited_after_refusal(&mut self, refusal: Option<&Event>, awake: Duration) -> bool {
        if self.refused.as_ref().map(|(id, _)| id.as_str())
            != refusal.and_then(|order| order.reference.as_deref())
        {
            self.fault = None;
        }
        Self::timed(&mut self.refused, refusal, awake)
    }

    /// Keep a separate continuous observation for the question and fault.
    fn waited(&mut self, cause: Option<Cause>, now: Duration) -> bool {
        if self.fault.map(|(kind, _)| kind) != cause {
            self.fault = cause.map(|kind| (kind, now));
        }
        self.fault
            .is_some_and(|(_, since)| now.saturating_sub(since) >= GRACE)
    }

    fn timed(
        timer: &mut Option<(String, Duration)>,
        question: Option<&Event>,
        now: Duration,
    ) -> bool {
        let key = question.and_then(|row| row.reference.as_deref());
        if timer.as_ref().map(|(id, _)| id.as_str()) != key {
            *timer = key.map(|id| (id.to_owned(), now));
        }
        timer
            .as_ref()
            .is_some_and(|(_, since)| now.saturating_sub(*since) >= GRACE)
    }
}

/// What is due after this look, if anything.
pub fn decide(facts: &Facts<'_>, watch: &mut Watch) -> Option<Due> {
    if journal_proof(facts.rows, facts.uuid, facts.now).is_err() {
        *watch = Watch::default();
        return None;
    }
    let history = History::read(facts);
    watch.bind(facts, &history);
    let awake = facts.awake;
    let Session::Live {
        pane,
        created,
        start,
    } = &facts.session
    else {
        if watch.absence.as_deref() != history.basis {
            watch.fault = None;
            watch.absence = history.basis.map(str::to_owned);
        }
        return watch
            .waited((!history.stopped).then_some(Cause::Absent), awake)
            .then(|| history.due(facts, Step::Start, Cause::Absent));
    };
    if !watch.readable(pane, awake) {
        return None;
    }
    let protected = awake.saturating_sub(watch.since) < PROTECT;
    let silent = history.since(facts).seconds_until(facts.now);
    let boundary = history.boundary.unwrap_or(*created);
    let no_turn = !history.spoke;
    let question = history.question_for(start);
    let delivery = history.delivery.and_then(|row| row.outcome.as_deref());
    let delivered = question.filter(|_| delivery == Some(DELIVERED));
    let unanswered = Watch::timed(&mut watch.question, delivered, awake);
    let pending = question.filter(|_| history.delivery.is_none());
    // A leg can disappear between booking the question and recording its
    // outcome. A stale booking permits another attempt, never a stop.
    let stale = Watch::timed(&mut watch.pending, pending, awake);
    let refused = question.is_some() && delivery == Some(REFUSED);
    let same_obstacle = history
        .delivery
        .and_then(|row| row.reason.as_deref())
        .map_or(!matches!(pane, Pane::Idle), |state| {
            state == facts.session.state()
        });
    let refusal = history.starts.refusal;
    let waited = watch.waited_after_refusal(refusal, awake);
    let (working, moved) = watch.protected_work(pane, awake);
    let fault = fault_of(pane, no_turn);
    let fast = watch.waited(fault, awake);
    let after = history
        .last_attempt
        .map(|at| at.max(boundary).seconds_until(facts.now));
    let held = history.held_question(&facts.session);
    if held.is_some() || working.is_some_and(|duration| duration >= PROTECT) {
        return facts
            .alert_due(held)
            .then(|| history.due(facts, Step::Alert, Cause::Silent));
    }
    if (history.attempts >= 2 && protected) || (refusal.is_some() && !waited) {
        return None;
    }
    let limited = match pane {
        Pane::Limit(Some(at)) | Pane::LimitWithBackground(Some(at)) => *at > facts.now,
        Pane::Limit(None) | Pane::LimitWithBackground(None) => {
            history.limit_anchor(*created).seconds_until(facts.now) < UNKNOWN_RESET
        }
        _ => false,
    };
    let silent_retry = refusal.is_some_and(|order| order.reason.as_deref() == Some("silent"));
    if fast || silent_retry || unanswered || (refused && same_obstacle && !protected && !limited) {
        if limited || working.is_some() {
            return None;
        }
        let repeated = fast
            && no_turn
            && matches!(pane, Pane::Blocked | Pane::Dead)
            && history.starts.repeated().is_some();
        let step = if repeated || history.starts.lost.is_some() {
            Step::RestartNew
        } else {
            Step::Restart
        };
        let cause = if fast { fault? } else { Cause::Silent };
        return Some(history.due(facts, step, cause));
    }
    let waiting = history
        .asked
        .is_some_and(|at| at.seconds_until(facts.now) >= UNANSWERED);
    let ask = after.map_or(silent >= QUIET || waiting, |age| {
        age >= FOLLOW_UP && (fault.is_none() || moved)
    });
    // A crash repair can inherit hours of silence. Give its tool time to start.
    ((question.is_none() || refused || stale)
        && ask
        && !((limited || (refused && same_obstacle)) && facts.asked_at_limit())
        && boundary.seconds_until(facts.now) >= FOLLOW_UP)
        .then(|| history.due(facts, Step::Question, Cause::Silent))
}

fn fault_of(pane: &Pane, no_turn: bool) -> Option<Cause> {
    match pane {
        Pane::Dead => Some(Cause::Dead),
        Pane::Blocked | Pane::Working(_) if no_turn => Some(Cause::Blocked),
        _ => None,
    }
}

/// Only this process knows how much awake time it observed. A fresh process
/// starts its own grace even when a question has stood for hours.
#[derive(Default)]
pub(crate) struct Monitor {
    origin: Option<Instant>,
    last: Option<Duration>,
    advanced: Duration,
    watch: Watch,
    warning: Option<String>,
}

impl Monitor {
    pub(crate) fn tick(
        &mut self,
        dir: &Path,
        census: Census,
        global: Option<&Path>,
        now: Instant,
        step: u64,
        err: &mut impl Write,
    ) {
        let awake = if step == 0 {
            now.saturating_duration_since(*self.origin.get_or_insert(now))
        } else {
            self.advanced = self.advanced.saturating_add(Duration::from_secs(step));
            self.advanced
        };
        if self
            .last
            .is_some_and(|last| awake.saturating_sub(last) < Duration::from_mins(5))
        {
            return;
        }
        self.last = Some(awake);
        if !global.is_some_and(enabled) {
            self.watch = Watch::default();
            self.warning = None;
            return;
        }
        let Some(root) = dir.parent().and_then(Path::parent) else {
            return;
        };
        let result = observe(root, census, dir, None).and_then(|seen| {
            let Some(seat) = seen else {
                self.watch = Watch::default();
                self.warning = None;
                return Ok(());
            };
            let facts = seat.facts(awake);
            let due = decide(&facts, &mut self.watch);
            if let Some(since) = self.watch.unreadable {
                if awake.saturating_sub(since) >= Duration::from_mins(30) {
                    self.warn(
                        dir,
                        "unreadable orchestrator pane for 30 awake minutes",
                        err,
                    );
                }
                return Ok(());
            }
            self.warning = None;
            if let Some(due) = due {
                let exe = crate::shape::resolved_exe().ok_or("cannot locate the watchdog core")?;
                let state = if due.step.message() {
                    "-"
                } else {
                    seat.session.state()
                };
                let since = if due.step == Step::Alert {
                    self.watch.work_since.unwrap_or(awake)
                } else {
                    self.watch.since
                };
                let elapsed = awake.saturating_sub(since);
                let argv = crate::session_launch::capture::idle_argv(
                    dir,
                    &due,
                    state,
                    elapsed.as_secs(),
                    self.watch.marks,
                )
                .ok_or("cannot address the watching session")?;
                if !transport::spawn_detached(&exe, &argv) {
                    return Err("cannot start the detached orchestrator check".to_owned());
                }
            }
            Ok(())
        });
        if let Err(why) = result {
            self.watch = Watch::default();
            self.warn(dir, &why, err);
        }
    }

    fn warn(&mut self, dir: &Path, why: &str, err: &mut impl Write) {
        if self.warning.as_deref() != Some(why) {
            self.warning = Some(why.to_owned());
            let session = dir
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            crate::watchdog_daemon::record_idle_skip(dir, session, why, err);
        }
    }
}

fn enabled(global: &Path) -> bool {
    !crate::doors::no_autostart() && matches!(policy(global), Policy::Enabled)
}

/// One missing or malformed line could be a sign of life or a manual stop.
fn journal(source: &SourceRead) -> Result<Vec<Event>, String> {
    let bytes = match source {
        SourceRead::Absent => return Err("missing orchestrator journal".to_owned()),
        SourceRead::Ready(bytes) => bytes,
        SourceRead::Invalid(why) | SourceRead::Unreadable(why) => return Err(why.clone()),
    };
    let drain = EventLog::parse_bytes(bytes, Cursor::default());
    if source.unterminated() || !drain.skipped.is_empty() || !drain.drained {
        return Err("damaged orchestrator journal".to_owned());
    }
    Ok(drain.events)
}

pub(super) struct Seat {
    bin: String,
    target: Target,
    main: String,
    launch: String,
    server: ServerId,
    pane: String,
    session: Session,
    rows: Vec<Event>,
}

impl Seat {
    fn facts(&self, awake: Duration) -> Facts<'_> {
        Facts {
            rows: &self.rows,
            uuid: &self.target.uuid,
            main: &self.main,
            now: Timestamp::now(),
            awake,
            session: self.session.clone(),
        }
    }
}

/// A normal launch can leave session-start last. Only affirmative evidence
/// in the independent fleet journal distinguishes a lost stop from a crash.
fn fleet_stopped(root: &Path, uuid: &str, start: Timestamp) -> bool {
    use crate::fleetfeed::What;

    let SourceRead::Ready(bytes) = store::open(&root.join(crate::fleetfeed::DIR)).events_source()
    else {
        return false;
    };
    EventLog::parse_bytes(&bytes, Cursor::default())
        .events
        .iter()
        .any(|row| {
            row.ts > start
                && row.target_session_id.value() == Some(uuid)
                && (row.action == What::Stopped.action() || row.action == What::Ended.action())
        })
}

fn observe(
    root: &Path,
    census: Census,
    watcher: &Path,
    source: Option<&SourceRead>,
) -> Result<Option<Seat>, String> {
    let Some(name) = census(root)? else {
        return Ok(None);
    };
    if lifecycle::sessions_dir(root).join(&name) == watcher {
        return Ok(None);
    }
    let target = Target::locate(root, name, None)?;
    let bytes = meta::read_bytes(&target.dir).map_err(|why| why.to_string())?;
    let meta = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    if !meta::is_seat(&bytes, root) || meta.session_id() != Some(target.uuid.as_str()) {
        return Err("the recorded role changed".to_owned());
    }
    let main = meta
        .roster()
        .iter()
        .find(|row| row.slot == MAIN_SLOT)
        .ok_or("the orchestrator has no recorded main seat")?;
    let meta::ServerSelector::Positive(selector) = lifecycle::server_of(&bytes) else {
        return Err("the recorded server changed".to_owned());
    };
    let rows = match source {
        Some(held) => journal(held)?,
        None => journal(&store::open(&target.dir).events_source())?,
    };
    journal_proof(&rows, &target.uuid, Timestamp::now())?;
    if target.live.is_none()
        && let Some(last) = rows.last()
        && last.action == "session-start"
        && fleet_stopped(root, &target.uuid, last.ts)
    {
        return Err(
            "the fleet journal records a later stop or end of this orchestrator".to_owned(),
        );
    }
    let mut seat = Seat {
        rows,
        target,
        bin: main.binary.clone().unwrap_or_default(),
        main: main.name.clone(),
        launch: lifecycle::meta_value(&bytes, "launch_id.main"),
        server: ServerId::Selected(selector),
        pane: lifecycle::meta_value(&bytes, "main_pane"),
        session: Session::Absent,
    };
    if let Some(stamp) = &seat.target.live {
        let pane = &seat.pane;
        let panes = transport::observe_watch_panes(&seat.server, &seat.target.name)
            .ok_or("cannot place the orchestrator pane")?;
        let mut mains = panes
            .iter()
            .filter(|row| row.slot.as_deref() == Some(MAIN_SLOT));
        if !crate::dialog::pane_ok(pane) {
            return Err("invalid main pane".to_owned());
        }
        let start = format!(
            "{}:{}:{}:{}:{pane}",
            stamp.server.pid, stamp.server.start, stamp.session.id, stamp.session.created
        );
        let created = stamp
            .session
            .created
            .parse()
            .map_err(|_| "invalid creation time")?;
        let created = Timestamp::from_epoch(created);
        let current = match (mains.next(), mains.next()) {
            (Some(current), None) if &current.pane_id == pane => reading(&seat, current, created),
            (None, None) if !panes.iter().any(|row| &row.pane_id == pane) => Pane::Dead,
            _ => return Err("the main pane changed".to_owned()),
        };
        seat.session = Session::Live {
            created,
            start,
            pane: current,
        };
    }
    Ok(Some(seat))
}

fn reading(seat: &Seat, pane: &crate::tmux::WatchPane, created: Timestamp) -> Pane {
    let server = &seat.server;
    let bin = seat.bin.as_str();
    match transport::observe_pane_dead(server, &pane.pane_id) {
        Some(true) => return Pane::Dead,
        Some(false) => {}
        None => return Pane::Unreadable,
    }
    let Some(probe) = transport::observe_pane_probe(server, &pane.pane_id) else {
        return Pane::Unreadable;
    };
    let Some(pid) = probe
        .pid
        .filter(|&pid| Some(pid) == pane.pane_pid && !probe.command.is_empty())
    else {
        return Pane::Unreadable;
    };
    let cmd = probe.command.as_str();
    if !procs::name_matches(cmd, bin) {
        let walk = procs::observed_descendancy(procs::snapshot().as_deref(), (pid, bin), cmd);
        if watchdog::classify_dead(cmd, walk) {
            return Pane::Dead;
        }
        if !crate::seat_relaunch::identity_proven(cmd, bin, walk) {
            return Pane::Unreadable;
        }
    }
    // Read the limit, dialog, turn and background activity from one frame.
    // The peer path's main_work would take another capture.
    let Some(styled) =
        transport::capture_screen(server, &pane.pane_id, crate::tmux::Styling::Escapes)
            .filter(|text| !text.contains(char::REPLACEMENT_CHARACTER))
    else {
        return Pane::Unreadable;
    };
    let screen = deliver::region::plain_text(&styled);
    let tool = ToolKind::from_binary_name(bin);
    let background = harness_state::background_work(&screen, tool).is_some();
    if restart::standing_limit(&screen, bin) {
        let reset = match tool.refresh_reads() {
            RefreshReads::None => limit_reset(&screen, bin, created, 0),
            RefreshReads::ModeRow | RefreshReads::StatusLine => {
                let anchor = History::read(&seat.facts(Duration::ZERO)).limit_anchor(created);
                let zone = transport::observe_clock_zone(server, &seat.target.name);
                watchdog::schedwake::zone_offset(zone.as_deref())
                    .ok()
                    .and_then(|offset| limit_reset(&screen, bin, anchor, offset))
            }
        };
        return if background {
            Pane::LimitWithBackground(reset)
        } else {
            Pane::Limit(reset)
        };
    }
    if !background && watchdog::human_prompt_class(&screen, bin).is_some() {
        return Pane::Blocked;
    }
    // A queued message can look like a draft. Prove the turn first.
    if restart::running_turn(&screen, bin) {
        return if background {
            Pane::WorkingBackground(crate::dialog::frame_hash(&screen))
        } else if tool.refresh_reads() == RefreshReads::StatusLine
            && harness_state::codex_service_wait(&screen)
        {
            Pane::CodexServiceWait
        } else if harness_state::turn_has_counter(&screen, tool) {
            Pane::Working(crate::dialog::frame_hash(&screen))
        } else {
            Pane::Untimed(crate::dialog::frame_hash(&screen))
        };
    }
    if background {
        return Pane::Background;
    }
    match harness_state::classify(&screen, tool) {
        HarnessState::Idle => Pane::Idle,
        HarnessState::Unknown
            if tool.plain_composer_proved()
                && deliver::region::occupancy(&screen, tool.input_model())
                    == deliver::region::Occupancy::Idle =>
        {
            Pane::Idle
        }
        HarnessState::Unknown if drawn_draft(&styled, &screen, tool) => Pane::Draft,
        _ => Pane::Blocked,
    }
}

/// A turn can run behind an unsent draft. Exclude possible queued lines
/// and dialogs that draw a false prompt.
pub(crate) fn visible_draft(styled: &str, screen: &str, tool: ToolKind) -> bool {
    harness_state::classify(screen, tool) == HarnessState::Unknown
        && !harness_state::may_be_queued(screen, tool)
        && watchdog::human_prompt_class(screen, tool.as_str()).is_none()
        && drawn_draft(styled, screen, tool)
}

/// Read the content and the box from the same styled capture.
fn drawn_draft(styled: &str, plain: &str, tool: ToolKind) -> bool {
    deliver::region::occupancy(styled, tool.input_model()) == deliver::region::Occupancy::Occupied
        && harness_state::draft_box(plain, tool)
}

/// Read the reset of a standing limit in the server zone (`offset` seconds
/// east of UTC). A Claude clock alone means its first occurrence after `since`,
/// a Codex one that clock on the local day of `since`, or nothing once past.
/// The leg's `since` is the latest of seat start, last life and oldest
/// unanswered request; the watchdog's is its first sight of the notice.
#[must_use]
pub fn limit_reset(
    screen: &str,
    agent_bin: &str,
    since: Timestamp,
    offset: i64,
) -> Option<Timestamp> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let tool = ToolKind::from_binary_name(agent_bin);
    let grammar = tool.refresh_reads();
    let marker = match grammar {
        RefreshReads::StatusLine => "try again at ",
        RefreshReads::ModeRow => "resets ",
        // A versioned process name is not the recorded launcher name.
        RefreshReads::None if tool.background_tasks_read() && tool.as_str() == agent_bin => {
            return watchdog::muse_limit_reset(screen).map(Timestamp::from_epoch);
        }
        RefreshReads::None => return None,
    };
    let cell = watchdog::limit_rows(screen, agent_bin)?.join(" ");
    let mut parts = cell.split_once(marker)?.1.split_whitespace();
    let first = parts.next()?;
    let local = since.epoch().checked_add(offset)?;
    let (date, seconds) = if let Some(month) = MONTHS.iter().position(|name| *name == first) {
        let day = parts.next()?;
        let midnight = |year: i32, day: u8| {
            Timestamp::parse(&format!("{year:04}-{:02}-{day:02}T00:00:00Z", month + 1))
        };
        if grammar == RefreshReads::StatusLine {
            // Sep 26th, 2026 10:11 AM. The cell may span several rows.
            let day = day
                .strip_suffix(',')?
                .trim_end_matches(|c: char| c.is_ascii_alphabetic());
            let date = midnight(parts.next()?.parse().ok()?, day.parse().ok()?)?;
            let time = parts.next()?;
            let half = parts.next()?.trim_end_matches('.').to_ascii_lowercase();
            (date.epoch(), clock_seconds(time, &half)?)
        } else {
            // Dec 23 at 12am. Use the nearest date across New Year.
            let day = day.parse().ok()?;
            if parts.next()? != "at" {
                return None;
            }
            let year = Timestamp::from_epoch(local)
                .to_string()
                .get(..4)?
                .parse::<i32>()
                .ok()?;
            let date = [year - 1, year, year + 1]
                .into_iter()
                .filter_map(|year| midnight(year, day))
                .min_by_key(|at| at.epoch().abs_diff(local))?;
            (date.epoch(), claude_clock(parts.next()?)?)
        }
    } else {
        let elapsed = local.rem_euclid(86_400);
        // Codex writes `9:30 PM.` only for the same local day, so a past clock is an old notice.
        let (seconds, tomorrow) = if grammar == RefreshReads::StatusLine {
            let half = parts.next()?.trim_end_matches('.').to_ascii_lowercase();
            (clock_seconds(first, &half).filter(|&at| at > elapsed)?, 0)
        } else {
            let seconds = claude_clock(first)?;
            (seconds, if seconds <= elapsed { 86_400 } else { 0 })
        };
        (local.checked_sub(elapsed)?.checked_add(tomorrow)?, seconds)
    };
    Some(Timestamp::from_epoch(
        date.checked_add(seconds)?.checked_sub(offset)?,
    ))
}

fn claude_clock(time: &str) -> Option<i64> {
    let (clock, half) = time.split_at_checked(time.len().checked_sub(2)?)?;
    clock_seconds(clock, half)
}

fn clock_seconds(time: &str, half: &str) -> Option<i64> {
    let (hour, minute) = time.split_once(':').unwrap_or((time, "00"));
    let hour = hour.parse::<i64>().ok()?;
    let minute = minute.parse::<i64>().ok()?;
    if !(1..=12).contains(&hour) || !(0..60).contains(&minute) {
        return None;
    }
    let hour = hour % 12
        + match half {
            "am" => 0,
            "pm" => 12,
            _ => return None,
        };
    Some(hour * 3600 + minute * 60)
}

/// A watchdog carries only the awake verdict across exec. Rebuild the rest
/// from the current role, pane, settings and journal at each point of use.
pub(crate) struct Leg<'a> {
    root: &'a Path,
    global: &'a Path,
    census: Census,
    pub(super) watcher: &'a str,
    uuid: &'a str,
    due: Due,
    state: &'a str,
    elapsed: Duration,
    replace: Option<&'a str>,
    lost: bool,
    before: Watch,
    fresh: bool,
    pub(super) reason: String,
    pub(super) quiet: bool,
}

/// The main seat to which the delivery is bound. Questions go to the
/// orchestrator, alerts to the session that observed the work.
struct Recipient {
    dir: PathBuf,
    session: String,
    uuid: String,
    main: String,
    launch: String,
    server: ServerId,
    pane: String,
}

impl Recipient {
    fn lead(root: &Path, watcher: &str) -> Result<Self, String> {
        let dir = lifecycle::sessions_dir(root).join(watcher);
        let bytes = meta::read_bytes(&dir).map_err(|why| why.to_string())?;
        let meta = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
        let meta::ServerSelector::Positive(selector) = meta.server_selector() else {
            return Err("cannot prove the watching session's server".to_owned());
        };
        let pane = lifecycle::meta_value(&bytes, "main_pane");
        if !crate::dialog::pane_ok(&pane) {
            return Err("invalid watching main pane".to_owned());
        }
        Ok(Self {
            dir,
            session: watcher.to_owned(),
            uuid: meta
                .session_id()
                .ok_or("missing watching session uuid")?
                .to_owned(),
            main: lifecycle::meta_value(&bytes, "seat.main"),
            launch: lifecycle::meta_value(&bytes, "launch_id.main"),
            server: ServerId::Selected(selector),
            pane,
        })
    }

    fn row(
        &self,
        watcher: &str,
        action: &str,
        reference: &str,
        summary: &str,
        extra: &[(&'static str, &str)],
    ) -> String {
        let fields = tracked::EventFields {
            target_session_id: &self.uuid,
            target_pane: &self.pane,
            ..tracked::EventFields::new(
                Timestamp::now(),
                ACTOR,
                action,
                &self.main,
                reference,
                "",
                watcher,
                MAIN_SLOT,
                &self.session,
                summary,
                "",
            )
        };
        tracked::event_line_with(&fields, "", extra)
    }

    /// An ambiguous submit keeps the alert reservation but cannot start
    /// a question's grace. Only a proven refusal frees the reservation.
    fn deliver(
        &self,
        watcher: &str,
        action: &str,
        reference: &str,
        body: &str,
        err: &mut impl Write,
    ) -> Option<&'static str> {
        let request = deliver::Request {
            dir: &self.dir,
            server: &self.server,
            pane: &self.pane,
            logged_target: &self.main,
            target_session: &self.session,
            pane_slot: MAIN_SLOT,
            own_session: watcher,
            action,
            reference,
            actor: ACTOR,
            body,
            shape: deliver::Shape::Send,
            defer: Duration::from_secs(2),
            composed: crate::tool::Composed::NONE,
        };
        let Ok(Some(guard)) = tracked::admit_leg(&request, (MAIN_SLOT, &self.launch), err) else {
            return Some(REFUSED);
        };
        notice_outcome(
            action,
            &deliver::deliver_checked(&request, Some(&guard), false, err),
        )
    }
}

fn notice_outcome(
    action: &str,
    result: &std::io::Result<Result<deliver::Delivered, deliver::Failure>>,
) -> Option<&'static str> {
    match result {
        Ok(Ok(sent)) if sent.verification == deliver::DeliveryVerification::Verified => {
            Some(DELIVERED)
        }
        // Keep the reservation. A held question earns neither a
        // restart for refusal nor a grace period for a delivered one.
        Ok(Err(deliver::Failure::Held { .. })) => Some(crate::tracked::PASTE_HELD),
        Ok(Ok(_) | Err(deliver::Failure::Unconfirmed { notice: false, .. })) | Err(_)
            if action == ALERT_ACTION =>
        {
            None
        }
        _ => Some(REFUSED),
    }
}

impl Leg<'_> {
    pub(super) fn fresh(&self) -> bool {
        self.fresh
    }

    pub(super) fn cause(&self) -> &'static str {
        if self.due.cause == Cause::Blocked && self.state == "working" {
            "working"
        } else {
            self.due.cause.word()
        }
    }

    pub(super) fn loss(&self) -> &'static str {
        match self.state {
            "draft" => " Unsent text in the input box was lost.",
            "background" => " Running background work and any unsent text were lost.",
            "working-background" => {
                " The running turn, background work and any unsent text were lost."
            }
            "working" | "service-wait" => " The running turn and any unsent text were lost.",
            "blocked" => " The restart closed the unresponsive screen or prompt.",
            "limit" => {
                " The restart closed the usage limit screen after its wait expired. Any unsent text was lost."
            }
            _ => "",
        }
    }

    /// Settlement may have recovered or changed the conversation since the
    /// order was booked. Never spend the permission on a different one.
    pub(super) fn authorize_new(
        &self,
        plan: &crate::run::RestartPlan,
        other: Option<&str>,
    ) -> Result<(), String> {
        if self.due.step == Step::Start {
            return Ok(());
        }
        let exact = self.replace == Some(plan.conversation.as_str()) && other.is_none();
        let eligible = if self.lost {
            plan.strict.is_some() && plan.lost
        } else {
            plan.gap.is_none() || plan.lost || (plan.unprobed && plan.strict.is_none())
        };
        if exact && eligible {
            Ok(())
        } else {
            Err("the conversation is no longer proven to prevent this start".to_owned())
        }
    }

    /// The caller holds the journal lock. For the last check before a kill
    /// it also holds the lifecycle lock. Ignore only this leg's own order.
    pub(super) fn verify(
        &self,
        target: &Target,
        source: &SourceRead,
        mine: Option<&str>,
    ) -> Result<Seat, String> {
        if !enabled(self.global) {
            return Err("automatic orchestrator recovery is off".to_owned());
        }
        let dir = lifecycle::sessions_dir(self.root).join(self.watcher);
        let mut seat = observe(self.root, self.census, &dir, Some(source))?
            .ok_or("the orchestrator role changed")?;
        if self.uuid != seat.target.uuid
            || self.uuid != target.uuid
            || target.name != seat.target.name
            || target.live != seat.target.live
        {
            return Err("the orchestrator changed".to_owned());
        }
        if let Some(id) = mine {
            let at = seat
                .rows
                .iter()
                .rposition(|row| {
                    row.action == ORDERED_ACTION
                        && row.actor == ACTOR
                        && row.reference.as_deref() == Some(id)
                })
                .ok_or("the restart order disappeared")?;
            seat.rows.remove(at);
        }
        let facts = seat.facts(self.elapsed);
        let history = History::read(&facts);
        if (!self.due.step.message() && self.state != facts.session.state())
            || decide(&facts, &mut self.before.clone()).as_ref() != Some(&self.due)
            || (self.due.step == Step::Start && self.fresh != history.no_resume)
            || (self.due.step == Step::RestartNew
                && self.replace != history.starts.lost.or_else(|| history.starts.repeated()))
        {
            return Err("the orchestrator or the reason for recovery changed".to_owned());
        }
        Ok(seat)
    }

    fn notice(&self, seat: &Seat) -> (&'static str, &'static str, String) {
        let alert = self.due.step == Step::Alert;
        if alert
            && History::read(&seat.facts(self.elapsed))
                .held_question(&seat.session)
                .is_some()
        {
            (
                ALERT_ACTION,
                ALERT_RESULT_ACTION,
                "ae pasted the orchestrator health check 3 hours ago and pressed no Enter. \
                 Check the orchestrator pane and its draft. ae will not repeat the question automatically.".to_owned(),
            )
        } else if alert {
            (ALERT_ACTION, ALERT_RESULT_ACTION, WORK_NOTICE_V1.to_owned())
        } else {
            (
                QUESTION_ACTION,
                QUESTION_RESULT_ACTION,
                format!(
                    "ae health check from the watchdog of {}. Please answer with the state helper in one line.",
                    self.watcher
                ),
            )
        }
    }

    fn ask(&self, seat: &Seat, err: &mut impl Write) -> Result<(), String> {
        let reference = crate::launch::generate_uuid();
        let target = &seat.target;
        let alert = self.due.step == Step::Alert;
        let lead = alert
            .then(|| Recipient::lead(self.root, self.watcher))
            .transpose()?;
        let (recipient, state, send, action, result, body) = {
            let _guard = lifecycle::lock(self.root, &target.name).map_err(|why| why.to_string())?;
            let store = store::open(&target.dir);
            let held = store.hold_events().map_err(|why| why.to_string())?;
            let seat = self.verify(target, &held.read(), None)?;
            // An alert can survive a change from running work to a draft.
            // Reserve and deliver the advice for the last verified pane.
            let (action, result, body) = self.notice(&seat);
            let state = seat.session.state();
            let send = alert
                || matches!(
                    seat.session,
                    Session::Live {
                        pane: Pane::Idle
                            | Pane::Working(_)
                            | Pane::Untimed(_)
                            | Pane::WorkingBackground(_)
                            | Pane::Background,
                        ..
                    }
                );
            let recipient = lead.unwrap_or(Recipient {
                dir: seat.target.dir,
                session: seat.target.name,
                uuid: seat.target.uuid,
                main: seat.main,
                launch: seat.launch,
                server: seat.server,
                pane: seat.pane,
            });
            let limit = seat.session.limit_key();
            let mut extra = vec![("reason", self.due.start.as_str())];
            if let Some(key) = &limit {
                extra.push(("outcome", key.as_str()));
            }
            let line = recipient.row(self.watcher, action, &reference, &body, &extra);
            held.append_event(&line).map_err(|why| why.to_string())?;
            (recipient, state, send, action, result, body)
        };
        // Neither lock may be held during delivery.
        let outcome = if send {
            let Some(result) = recipient.deliver(self.watcher, action, &reference, &body, err)
            else {
                return Ok(());
            };
            result
        } else {
            REFUSED
        };
        store::open(&target.dir)
            .append_event(&recipient.row(
                self.watcher,
                result,
                &reference,
                outcome,
                &[("outcome", outcome), ("reason", state)],
            ))
            .map_err(|why| why.to_string())
    }
}

/// At the start lock another caller may already have stopped the session on
/// purpose. Only our own still-open order can start it.
pub(crate) fn still_wanted(
    dir: &Path,
    global: Option<&Path>,
    uuid: &str,
    reference: &str,
) -> Result<(), String> {
    if !global.is_some_and(enabled) {
        return Err("automatic orchestrator recovery is off".to_owned());
    }
    let rows = journal(&store::open(dir).events_source())?;
    journal_proof(&rows, uuid, Timestamp::now())?;
    for row in rows.iter().rev() {
        match row.action.as_str() {
            ORDERED_ACTION if row.actor == ACTOR && row.reference.as_deref() == Some(reference) => {
                return Ok(());
            }
            ORDERED_ACTION | RESULT_ACTION | "session-start" | "end-request" | "end-result" => {
                break;
            }
            lifecycle::STOP_REQUEST_ACTION | lifecycle::STOP_RESULT_ACTION
                if row.actor != ACTOR || row.reference.as_deref() != Some(reference) =>
            {
                break;
            }
            _ => {}
        }
    }
    Err("the automatic order was superseded".to_owned())
}

fn watching<'a>(root: &Path, dir: &'a Path) -> Result<&'a str, String> {
    let watcher = dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| {
            lifecycle::name_is_valid(name) && lifecycle::sessions_dir(root).join(name) == dir
        })
        .ok_or("unknown watching session")?;
    let bytes = meta::read_bytes(dir).map_err(|why| why.to_string())?;
    if meta::meta_agent_role(&bytes) == meta::MetaAgentRole::Role {
        return Err("the orchestrator cannot watch itself".to_owned());
    }
    Ok(watcher)
}

fn carry_out<L: restart::Launcher>(
    root: &Path,
    global: &Path,
    census: Census,
    tail: &[String],
    resume: impl FnOnce(&str, bool) -> L,
    err: &mut impl Write,
) -> Result<(), String> {
    let [
        path,
        step,
        cause,
        basis,
        start,
        frame,
        state,
        awake_secs,
        marks @ ..,
    ] = tail
    else {
        return Err("invalid orchestrator check".to_owned());
    };
    if !enabled(global) {
        return Ok(());
    }
    let dir = Path::new(path);
    let watcher = watching(root, dir)?;
    let Some(seat) = observe(root, census, dir, None)? else {
        return Ok(());
    };
    let facts = seat.facts(Duration::ZERO);
    let history = History::read(&facts);
    let cause = [Cause::Silent, Cause::Dead, Cause::Blocked, Cause::Absent]
        .into_iter()
        .find(|value| value.word() == cause.as_str())
        .ok_or("unknown cause")?;
    let step = Step::ALL
        .into_iter()
        .find(|value| value.word() == step.as_str())
        .ok_or("unknown step")?;
    let due = Due {
        step,
        cause,
        basis: basis.clone(),
        start: start.clone(),
        frame: frame.clone(),
    };
    let elapsed = Duration::from_secs(awake_secs.parse().map_err(|_| "invalid awake time")?);
    // The cycle includes the number of main-seat rows and starts. A late
    // row can have the same timestamp and leave the order reference intact.
    if marks.len() > 1
        || marks
            .first()
            .is_some_and(|count| count.parse::<usize>() != Ok(history.marks))
        || facts.session.state() == "unreadable"
        || (!step.message() && state != facts.session.state())
        || due != history.due(&facts, step, cause)
        || (matches!(step, Step::Restart | Step::RestartNew) && elapsed < GRACE)
    {
        let why = "the orchestrator pane, start or recovery evidence changed";
        crate::watchdog_daemon::record_idle_skip(dir, watcher, why, err);
        return Err(why.to_owned());
    }
    let before = Watch::for_leg(&facts, &due);
    let quiet = step == Step::Start
        && history
            .last_notice
            .is_some_and(|at| at.seconds_until(facts.now) < MAX_WAIT);
    let fault = cause.fault(&history);
    let reason = format!(
        "the orchestrator {fault} and has been silent since {} (watchdog of {watcher})",
        history.since(&facts)
    );
    let leg = Leg {
        root,
        global,
        census,
        watcher,
        uuid: facts.uuid,
        due,
        state,
        elapsed: elapsed.max(GRACE),
        replace: history.starts.lost.or_else(|| history.starts.repeated()),
        lost: history.starts.lost.is_some(),
        before,
        fresh: step == Step::RestartNew || (step == Step::Start && history.no_resume),
        quiet,
        reason,
    };
    let outcome = if step.message() {
        leg.ask(&seat, err)
    } else {
        leg.restart(&resume(watcher, leg.fresh()))
    };
    // The detached command has no stderr reader. Record the refusal in
    // the watching session after releasing the orchestrator's locks.
    if let Err(why) = &outcome {
        crate::watchdog_daemon::record_idle_skip(dir, watcher, why, err);
    }
    outcome
}

impl Leg<'_> {
    fn restart(&self, launcher: &dyn restart::Launcher) -> Result<(), String> {
        let asker = lifecycle::bound::Seen::watchdog(self.watcher);
        let order = restart::Order {
            act: if self.due.step == Step::Start {
                restart::Act::Start
            } else {
                restart::Act::Restart
            },
            source: restart::Source::Watchdog(self),
            asker: &asker,
            own: None,
        };
        let result = restart::run(self.root, self.census, launcher, &order, || Ok(()));
        if result.done {
            Ok(())
        } else {
            Err(result.text)
        }
    }
}

/// The hidden `_orchestrator-idle` entry. A failed leg never fails a cycle.
pub(crate) fn run<L: restart::Launcher>(
    root: &Path,
    global: &Path,
    census: Census,
    tail: &[String],
    resume: impl FnOnce(&str, bool) -> L,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    match carry_out(root, global, census, tail, resume, err) {
        Ok(()) => Ok(0),
        Err(why) => {
            writeln!(err, "ae: watchdog: orchestrator check: {why}")?;
            Ok(1)
        }
    }
}

#[test]
fn a_held_alert_or_question_keeps_its_booking_without_starting_grace() {
    for action in [ALERT_ACTION, QUESTION_ACTION] {
        let held = deliver::Failure::Held {
            body_file: "saved".to_owned(),
        };
        assert_eq!(
            notice_outcome(action, &Ok(Err(held))),
            Some(crate::tracked::PASTE_HELD)
        );
        assert_eq!(
            notice_outcome(action, &Ok(Err(deliver::Failure::DeadPane))),
            Some(REFUSED)
        );
    }
}

#[test]
fn a_held_idle_question_alerts_the_lead_once_after_three_hours() {
    let uuid = "d04bc042-f51e-4fea-a814-b8bcac07557e";
    let at = Timestamp::from_epoch(1_800_000_000);
    let row = |action: &str, extra: &str| {
        Event::parse_line(&format!(
            r#"{{"ts":"{at}","actor":"watchdog","action":"{action}","target_session_id":"{uuid}","ref":"q1"{extra}}}"#
        )).expect("a journal row")
    };
    let rows = [
        row("session-start", ""),
        row(QUESTION_ACTION, r#","reason":"start""#),
        row(QUESTION_RESULT_ACTION, r#","outcome":"paste-held""#),
    ];
    let step = |rows: &[Event], age, pane| {
        let facts = Facts {
            rows,
            uuid,
            main: "orchestrator",
            now: Timestamp::from_epoch(at.epoch() + age),
            awake: Duration::ZERO,
            session: Session::Live {
                created: at,
                start: "start".to_owned(),
                pane,
            },
        };
        decide(&facts, &mut Watch::default()).map(|due| due.step)
    };
    for pane in [Pane::Idle, Pane::Draft] {
        assert_eq!(step(&rows, MAX_WAIT - 1, pane.clone()), None);
        assert_eq!(step(&rows, MAX_WAIT, pane.clone()), Some(Step::Alert));
        let mut alerted = rows.to_vec();
        alerted.push(row(ALERT_ACTION, ""));
        assert_eq!(step(&alerted, 24 * 3600, pane), None);
    }
}

#[cfg(test)]
mod running_work {
    use super::*;

    const ID: &str = "d04bc042-f51e-4fea-a814-b8bcac07557e";
    const START: i64 = 1_800_000_000;
    const WORK: &str = r#","summary":"The orchestrator has shown running work for 3 hours without an entry of its own. Look at its window. If it makes no progress, run ae orchestrator --restart --reason '<why>' --interrupt""#;
    const DRAFTED: &str = r#","summary":"ae pasted the orchestrator health check 3 hours ago and pressed no Enter. Check the orchestrator pane and its draft. ae will not repeat the question automatically.""#;

    fn row(minute: u32, action: &str, extra: &str) -> Event {
        let ts = Timestamp::from_epoch(START + i64::from(minute) * 60);
        Event::parse_line(&format!(
            r#"{{"ts":"{ts}","actor":"watchdog","action":"{action}","target_session_id":"{ID}","ref":"q{minute}"{extra}}}"#
        ))
        .expect("a journal row")
    }

    fn asked(outcome: &str) -> Vec<Event> {
        let result = format!(r#","outcome":"{outcome}""#);
        vec![
            row(0, "session-start", ""),
            row(165, QUESTION_ACTION, r#","reason":"start""#),
            row(165, QUESTION_RESULT_ACTION, &result),
        ]
    }

    fn look(rows: &[Event], watch: &mut Watch, minute: u32) -> Option<Step> {
        seen(rows, watch, minute, Pane::Untimed("no-counter".to_owned()))
    }

    fn draft(rows: &[Event], minute: u32) -> Option<Step> {
        seen(rows, &mut Watch::default(), minute, Pane::Draft)
    }

    fn seen(rows: &[Event], watch: &mut Watch, minute: u32, pane: Pane) -> Option<Step> {
        let facts = Facts {
            rows,
            uuid: ID,
            main: "orchestrator",
            now: Timestamp::from_epoch(START + i64::from(minute) * 60),
            awake: Duration::from_secs(u64::from(minute) * 60),
            session: Session::Live {
                created: Timestamp::from_epoch(START),
                start: "start".to_owned(),
                pane,
            },
        };
        decide(&facts, watch).map(|due| due.step)
    }

    #[test]
    fn a_question_held_at_165_minutes_does_not_delay_the_word_about_running_work() {
        for outcome in [DELIVERED, tracked::PASTE_HELD] {
            let (rows, mut watch) = (asked(outcome), Watch::default());
            assert_eq!(look(&rows[..1], &mut watch, 0), None);
            assert_eq!(look(&rows[..1], &mut watch, 165), Some(Step::Question));
            assert_eq!(look(&rows, &mut watch, 179), None, "{outcome}");
            assert_eq!(look(&rows, &mut watch, 180), Some(Step::Alert), "{outcome}");
        }
    }

    #[test]
    fn an_alert_about_the_draft_does_not_end_the_word_about_running_work() {
        let (mut rows, mut watch) = (asked(tracked::PASTE_HELD), Watch::default());
        rows.push(row(345, ALERT_ACTION, ""));
        assert_eq!(look(&rows, &mut watch, 346), None);
        assert_eq!(look(&rows, &mut watch, 525), None, "179");
        assert_eq!(look(&rows, &mut watch, 526), Some(Step::Alert));
        rows.push(row(526, ALERT_ACTION, ""));
        assert_eq!(look(&rows, &mut watch, 705), None, "booked");
    }

    #[test]
    fn a_work_booking_after_the_paste_leaves_the_draft_reminder_owed_once() {
        let (mut rows, mut watch) = (asked(tracked::PASTE_HELD), Watch::default());
        rows.push(row(180, ALERT_ACTION, WORK));
        assert_eq!(draft(&rows, 359), None, "reserved");
        assert_eq!(draft(&rows, 360), Some(Step::Alert));
        rows.push(row(360, ALERT_ACTION, DRAFTED));
        assert_eq!(draft(&rows, 540), None, "told");
        assert_eq!(look(&rows, &mut watch, 541), None);
        assert_eq!(look(&rows, &mut watch, 721), Some(Step::Alert));
        rows.push(row(721, ALERT_ACTION, WORK));
        assert_eq!(draft(&rows, 901), None, "still told");
    }

    #[test]
    fn an_old_reminder_counts_only_after_the_paste_in_journal_order() {
        let mut rows = asked(tracked::PASTE_HELD);
        rows.push(row(345, ALERT_ACTION, DRAFTED));
        assert_eq!(draft(&rows, 1440), None);
        let mut rows = asked(tracked::PASTE_HELD);
        rows.insert(2, row(165, ALERT_ACTION, DRAFTED));
        assert_eq!(draft(&rows, 345), Some(Step::Alert), "before the result");
    }

    #[test]
    fn a_refused_reminder_stays_owed_over_a_later_work_booking() {
        let mut rows = asked(tracked::PASTE_HELD);
        rows.push(row(345, ALERT_ACTION, DRAFTED));
        rows.push(row(345, ALERT_RESULT_ACTION, r#","outcome":"refused""#));
        rows.push(row(530, ALERT_ACTION, WORK));
        assert_eq!(draft(&rows, 710), Some(Step::Alert));
    }
}
