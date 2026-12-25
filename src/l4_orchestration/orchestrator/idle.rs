//! The watchdog of any other session looks after the orchestrator: it asks a
//! silent one for a sign of life, restarts one that stays silent, stands
//! blocked or lost its tool, and starts one that crashed.
//!
//! [`decide`] is pure. What was asked and ordered stands in the orchestrator's
//! journal, so it survives every watchdog; only a watchdog's own waiting time
//! lives in its [`Watch`]. [`run`] is the detached leg of one decided step.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use super::restart::{self, ORDERED_ACTION, RESULT_ACTION, Target};
use crate::autoupgrade::Policy;
use crate::events::{Cursor, Event, EventLog, RoutingMember};
use crate::harness_state::{self, HarnessState};
use crate::inventory::ServerId;
use crate::store::{self, SourceRead};
use crate::telegram::bridge::Census;
use crate::time::Timestamp;
use crate::tool::ToolKind;
use crate::watchdog::MAIN_SLOT;
use crate::{deliver, lifecycle, meta, procs, tracked, transport, watchdog};

const GRACE: Duration = Duration::from_mins(15);
const PROTECT: Duration = Duration::from_mins(180);
const QUIET: i64 = 165 * 60;
const FOLLOW_UP: i64 = 10 * 60;
const UNANSWERED: i64 = 30 * 60;
const MAX_WAIT: i64 = 180 * 60;
const UNKNOWN_RESET: i64 = 5 * 3600;

/// Who writes the rows of this module. Their text names the watching session.
pub const ACTOR: &str = "watchdog";

/// The question row in the orchestrator's journal. Its `ref` is new each time.
pub const QUESTION_ACTION: &str = "orchestrator-question";

/// The delivery verdict, with the reference of the question it answers.
pub const QUESTION_RESULT_ACTION: &str = "orchestrator-question-result";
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
    /// Proven working, with a digest of the visible frame.
    Working(String),
    /// A turn and a visible background job. A still frame cannot prove
    /// that the job has stopped.
    WorkingBackground(String),
    /// A proven usage limit and the reset time it names.
    Limit(Option<Timestamp>),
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

/// What one watchdog process saw begin, by its own monotonic clock.
#[derive(Debug, Clone, Default)]
pub struct Watch {
    uuid: String,
    start: String,
    boundary: Option<Timestamp>,
    life: Option<Timestamp>,
    marks: usize,
    since: Duration,
    unreadable: Option<Duration>,
    refused: Option<(String, Duration)>,
    absence: Option<String>,
    frame: Option<String>,
    question: Option<(String, Duration)>,
    pending: Option<(String, Duration)>,
    fault: Option<(Cause, Duration)>,
}

/// What is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Ask for a sign of life.
    Question,
    /// Restart with the recorded conversation.
    Restart,
    /// Restart with a new conversation, also when the recorded one is readable.
    RestartNew,
    /// Start the stopped session.
    Start,
}

impl Step {
    /// The step's word in the argv of the leg.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Question => "question",
            Self::Restart => "restart",
            Self::RestartNew => "restart-new",
            Self::Start => "start",
        }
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

impl Due {
    /// The pane states must also match. Beyond the protection interval a
    /// changing clock in a running turn cannot keep a silent seat alive.
    fn agrees(&self, seen: &Self, elapsed: Duration) -> bool {
        self.step == seen.step
            && self.cause == seen.cause
            && self.basis == seen.basis
            && self.start == seen.start
            && (self.frame == seen.frame || elapsed >= PROTECT)
    }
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

    fn due(&self, facts: &Facts<'_>, step: Step, cause: Cause) -> Due {
        Due {
            step,
            cause,
            basis: self.basis.unwrap_or("-").to_owned(),
            start: facts.session.key().to_owned(),
            frame: match &facts.session {
                Session::Live {
                    pane: Pane::Working(frame) | Pane::WorkingBackground(frame),
                    ..
                } if step != Step::Question => frame.clone(),
                _ => "-".to_owned(),
            },
        }
    }
}

impl Session {
    fn state(&self) -> &'static str {
        let Self::Live { pane, .. } = self else {
            return "absent";
        };
        match pane {
            Pane::Idle => "idle",
            Pane::Draft => "draft",
            Pane::Working(_) => "working",
            Pane::WorkingBackground(_) => "working-background",
            Pane::Background => "background",
            Pane::Blocked => "blocked",
            Pane::Dead => "dead",
            Pane::CodexServiceWait => "service-wait",
            Pane::Limit(_) => "limit",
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

    fn progress(&mut self, pane: &Pane, protected: bool) -> bool {
        let previous = self.frame.take();
        if let Pane::Working(frame) = pane {
            let changed = previous.as_ref() != Some(frame);
            self.frame = Some(frame.clone());
            if changed && protected {
                self.fault = None;
            }
            return changed;
        }
        if previous.is_some() {
            self.fault = None;
        }
        matches!(
            pane,
            Pane::CodexServiceWait | Pane::Background | Pane::WorkingBackground(_)
        )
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
    let question = history
        .question
        .filter(|row| row.reason.as_deref().is_none_or(|id| id == start));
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
    // A strict resume failed without a stop. Observe the same silent
    // seat or the same fault for another full grace before trying again.
    let refusal = history.starts.refusal;
    if watch.refused.as_ref().map(|(id, _)| id.as_str())
        != refusal.and_then(|order| order.reference.as_deref())
    {
        watch.fault = None;
    }
    let waited = Watch::timed(&mut watch.refused, refusal, awake);
    let progress = watch.progress(pane, protected);
    let fault = fault_of(pane, no_turn);
    let fast = watch.waited(fault, awake);
    let after = history
        .last_attempt
        .map(|at| at.max(boundary).seconds_until(facts.now));
    if (history.attempts >= 2 && protected) || (refusal.is_some() && !waited) {
        return None;
    }
    let limited = match pane {
        Pane::Limit(Some(at)) => *at > facts.now,
        Pane::Limit(None) => {
            history.limit_anchor(*created).seconds_until(facts.now) < UNKNOWN_RESET
        }
        _ => false,
    };
    let silent_retry = refusal.is_some_and(|order| order.reason.as_deref() == Some("silent"));
    if fast || silent_retry || unanswered || (refused && same_obstacle && !protected) {
        if limited || (progress && protected) {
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
        age >= FOLLOW_UP && (fault.is_none() || progress)
    });
    // A crash repair can inherit hours of silence. Give its tool time to start.
    ((question.is_none() || refused || stale)
        && ask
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
                let state = if due.step == Step::Question {
                    "-"
                } else {
                    seat.session.state()
                };
                let elapsed = awake.saturating_sub(self.watch.since);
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
    if restart::standing_limit(&screen, bin) {
        let reset = match bin {
            "muse" => limit_reset(&screen, bin, created, 0),
            "claude" | "codex" => {
                let anchor = History::read(&seat.facts(Duration::ZERO)).limit_anchor(created);
                let zone = transport::observe_clock_zone(server, &seat.target.name);
                watchdog::schedwake::zone_offset(zone.as_deref())
                    .ok()
                    .and_then(|offset| limit_reset(&screen, bin, anchor, offset))
            }
            _ => None,
        };
        return Pane::Limit(reset);
    }
    let background = harness_state::background_work(&screen, tool).is_some();
    if !background && watchdog::human_prompt_class(&screen, bin).is_some() {
        return Pane::Blocked;
    }
    // A queued message can look like a draft. Prove the turn first.
    if restart::running_turn(&screen, bin) {
        return if background {
            Pane::WorkingBackground(crate::dialog::frame_hash(&screen))
        } else if tool == ToolKind::Codex && harness_state::codex_service_wait(&screen) {
            Pane::CodexServiceWait
        } else {
            Pane::Working(crate::dialog::frame_hash(&screen))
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
        HarnessState::Unknown if drawn_draft(&styled, tool) => Pane::Draft,
        _ => Pane::Blocked,
    }
}

/// Read the content and the box from the same styled capture. A selected
/// menu option can look occupied, even directly under a rule.
fn drawn_draft(styled: &str, tool: ToolKind) -> bool {
    if deliver::region::occupancy(styled, tool.input_model())
        != deliver::region::Occupancy::Occupied
    {
        return false;
    }
    let plain = deliver::region::plain_text(styled);
    match tool {
        ToolKind::Claude => {
            let rows = harness_state::claude_rows(&plain);
            restart::claude_box(&rows).is_some_and(|(prompt, lower)| {
                !watchdog::numbered(rows[prompt], '❯')
                    && !rows[lower + 1..]
                        .iter()
                        .any(|row| row.trim_start().starts_with('❯'))
            })
        }
        ToolKind::Codex => {
            let Some(prompt) = harness_state::codex_prompt_line(&plain) else {
                return false;
            };
            let rows: Vec<_> = plain.lines().map(str::to_owned).collect();
            let Some([input, below @ ..]) = rows.get(prompt..) else {
                return false;
            };
            if watchdog::numbered(input, '›') {
                return false;
            }
            harness_state::ruled_end(&rows, prompt).is_some()
                || below
                    .iter()
                    .rfind(|row| !deliver::region::is_furniture(row))
                    .is_some_and(|row| {
                        harness_state::codex_footer(row.trim())
                            || row.trim_start().starts_with("tab to queue message")
                    })
        }
        _ => false,
    }
}

/// Read the reset of a standing limit in the server zone (`offset` seconds
/// east of UTC). A clock alone means its first occurrence after `since`,
/// the latest of seat start, last life and oldest unanswered request.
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
    let marker = match agent_bin {
        "codex" => "try again at ",
        "claude" => "resets ",
        "muse" => return watchdog::muse_limit_reset(screen).map(Timestamp::from_epoch),
        _ => return None,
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
        if agent_bin == "codex" {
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
        let seconds = claude_clock(first)?;
        let elapsed = local.rem_euclid(86_400);
        let tomorrow = if seconds <= elapsed { 86_400 } else { 0 };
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
        if (self.due.step != Step::Question && self.state != facts.session.state())
            || decide(&facts, &mut self.before.clone())
                .is_none_or(|due| !self.due.agrees(&due, self.elapsed))
            || (self.due.step == Step::Start && self.fresh != history.no_resume)
            || (self.due.step == Step::RestartNew
                && self.replace != history.starts.lost.or_else(|| history.starts.repeated()))
        {
            return Err("the orchestrator or the reason for recovery changed".to_owned());
        }
        Ok(seat)
    }

    fn ask(&self, target: &Target, err: &mut impl Write) -> Result<(), String> {
        let reference = crate::launch::generate_uuid();
        let body = format!(
            "ae health check from the watchdog of {}. Please answer with the state helper in one line.",
            self.watcher
        );
        let seat = {
            let _guard = lifecycle::lock(self.root, &target.name).map_err(|why| why.to_string())?;
            let store = store::open(&target.dir);
            let held = store.hold_events().map_err(|why| why.to_string())?;
            let seat = self.verify(target, &held.read(), None)?;
            let fields = tracked::EventFields {
                target_session_id: &target.uuid,
                target_pane: &seat.pane,
                ..tracked::EventFields::new(
                    Timestamp::now(),
                    ACTOR,
                    QUESTION_ACTION,
                    &seat.main,
                    &reference,
                    "",
                    self.watcher,
                    MAIN_SLOT,
                    &target.name,
                    &body,
                    "",
                )
            };
            let line = tracked::event_line_with(&fields, "", &[("reason", &self.due.start)]);
            held.append_event(&line).map_err(|why| why.to_string())?;
            seat
        };
        // Never hold either lock during delivery. Only a proven submit
        // starts the grace, even when the delivery call itself succeeded.
        let request = deliver::Request {
            dir: &target.dir,
            server: &seat.server,
            pane: &seat.pane,
            logged_target: &seat.main,
            target_session: &target.name,
            pane_slot: MAIN_SLOT,
            own_session: self.watcher,
            action: QUESTION_ACTION,
            reference: &reference,
            actor: ACTOR,
            body: &body,
            shape: deliver::Shape::Send,
            defer: Duration::from_secs(2),
            composed: crate::tool::Composed::NONE,
        };
        let outcome = if matches!(
            seat.session,
            Session::Live {
                pane: Pane::Idle | Pane::Working(_) | Pane::WorkingBackground(_) | Pane::Background,
                ..
            }
        ) && let Ok(Some(guard)) =
            tracked::admit_leg(&request, (MAIN_SLOT, &seat.launch), err)
            && let Ok(Ok(delivery)) = deliver::deliver_checked(&request, Some(&guard), false, err)
            && delivery.verification == deliver::DeliveryVerification::Verified
        {
            DELIVERED
        } else {
            REFUSED
        };
        let fields = tracked::EventFields {
            target_session_id: &target.uuid,
            target_pane: &seat.pane,
            ..tracked::EventFields::new(
                Timestamp::now(),
                ACTOR,
                QUESTION_RESULT_ACTION,
                &seat.main,
                &reference,
                "",
                self.watcher,
                MAIN_SLOT,
                &target.name,
                outcome,
                "",
            )
        };
        store::open(&target.dir)
            .append_event(&tracked::event_line_with(
                &fields,
                "",
                &[("outcome", outcome), ("reason", seat.session.state())],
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
    let step = [Step::Question, Step::Restart, Step::RestartNew, Step::Start]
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
        || (step != Step::Question && state != facts.session.state())
        || !due.agrees(&history.due(&facts, step, cause), elapsed)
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
    let fault = match cause {
        Cause::Silent
            if history
                .delivery
                .is_some_and(|row| row.outcome.as_deref() == Some(REFUSED)) =>
        {
            "could not receive the health check"
        }
        Cause::Silent => "has not answered the health check",
        Cause::Dead => "has lost its tool",
        Cause::Blocked => "has not finished starting",
        Cause::Absent => "is no longer running",
    };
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
    let outcome = if step == Step::Question {
        leg.ask(&seat.target, err)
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
