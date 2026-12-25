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
/// recorded conversation cannot be resumed or is not the live one.
pub const NO_RESUME: &str = "no-resume";

/// What the main pane shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pane {
    /// The tool waits for a turn, possibly with an unsent human draft.
    Idle,
    /// The tool waits with text in its drawn input box.
    Draft,
    /// Background work is visible on the main seat.
    Background,
    /// The screen or the observation of running work failed.
    Unreadable,
    /// Proven working, with a digest of the visible frame.
    Working(String),
    /// A proven usage limit and the reset time it names.
    Limit(Option<Timestamp>),
    /// The menu of Codex while its vendor makes a request wait. Its text is fixed
    /// and it closes by itself.
    CodexServiceWait,
    /// Anything else of a running tool: a vendor prompt, a wait for a copy or a
    /// resume, a frame ae cannot read.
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
    absence: Option<String>,
    frame: Option<String>,
    question: Option<(String, Duration)>,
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

impl<'a> History<'a> {
    fn read(facts: &Facts<'a>) -> Self {
        let mut history = Self::default();
        let mut intent: Option<&Event> = None;
        let mut restart_stop = false;
        for row in facts.rows.iter().filter(|row| row.ts <= facts.now) {
            let reference = row.reference.as_deref();
            let automatic = row.actor == ACTOR;
            match row.action.as_str() {
                "session-start" => {
                    if !automatic {
                        history = Self {
                            basis: history.basis,
                            ..Self::default()
                        };
                    }
                    history.first.get_or_insert(row.ts);
                    history.boundary = Some(row.ts);
                    history.no_resume = false;
                    history.spoke = false;
                    history.question = None;
                    history.stopped = false;
                    intent = None;
                    restart_stop = false;
                }
                lifecycle::STOP_REQUEST_ACTION | "end-request" => {
                    // Bound stops cite their order. A legacy request has
                    // only its actor and the order's three-minute lifetime.
                    restart_stop = row.action == lifecycle::STOP_REQUEST_ACTION
                        && intent.take().is_some_and(|order| {
                            order.actor == row.actor
                                && match reference {
                                    Some(id) => order.reference.as_deref() == Some(id),
                                    None => (0..180).contains(&order.ts.seconds_until(row.ts)),
                                }
                        });
                    history.stopped = !restart_stop;
                    // Count the stop, even if its leg dies before the start.
                    // Repairing an absent session spends no live restart.
                    if restart_stop && automatic {
                        history.attempt(row.ts);
                    }
                }
                lifecycle::STOP_RESULT_ACTION | "end-result" => {
                    history.stopped = row.action == "end-result"
                        || (!restart_stop && crate::restore::is_clean_stop(row));
                    restart_stop = false;
                }
                crate::taskrec::SEAT_LAUNCH | crate::reseat::RESEAT_ACTION | "relaunch"
                    if row.target_slot.value() == Some(MAIN_SLOT)
                        || row.target.as_deref() == Some(facts.main) =>
                {
                    history.boundary = Some(row.ts);
                    history.spoke = false;
                    history.question = None;
                }
                QUESTION_ACTION if automatic => {
                    history.basis = reference;
                    history.question = Some(row);
                }
                ORDERED_ACTION => {
                    history.basis = reference;
                    intent = Some(row);
                }
                RESULT_ACTION if intent.is_some_and(|order| order.reference == row.reference) => {
                    intent = None;
                    if automatic && row.outcome.as_deref() == Some(NO_RESUME) {
                        history.attempt(row.ts);
                        history.no_resume = true;
                    }
                }
                "chat"
                    if row.actor == "ae:restart"
                        && reference.is_some_and(|id| id.starts_with("watchdog:stopped:")) =>
                {
                    history.last_notice = Some(row.ts);
                }
                _ if main_seat(&row.actor, &row.actor_slot, &row.actor_session_id, facts) => {
                    history.life = Some(row.ts);
                    history.spoke = true;
                    history.asked = None;
                    history.question = None;
                    history.attempts = 0;
                    history.no_resume = false;
                    history.last_attempt = None;
                }
                _ if incoming(row, facts) => {
                    history.asked.get_or_insert(row.ts);
                }
                _ => {}
            }
        }
        history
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
            frame: "-".to_owned(),
        }
    }
}

impl Session {
    fn key(&self) -> &str {
        match self {
            Self::Live { start, .. } => start,
            Self::Absent => "-",
        }
    }
}

impl Watch {
    fn bind(&mut self, facts: &Facts<'_>, history: &History<'_>) {
        if self.uuid != facts.uuid
            || self.start != facts.session.key()
            || self.boundary != history.boundary
            || self.life != history.life
        {
            *self = Self {
                uuid: facts.uuid.to_owned(),
                start: facts.session.key().to_owned(),
                boundary: history.boundary,
                life: history.life,
                ..Self::default()
            };
        }
    }

    /// Keep a separate continuous observation for the question and fault.
    fn waited(&mut self, cause: Option<Cause>, now: Duration) -> bool {
        if self.fault.map(|(kind, _)| kind) != cause {
            self.fault = cause.map(|kind| (kind, now));
        }
        self.fault
            .is_some_and(|(_, since)| now.saturating_sub(since) >= GRACE)
    }

    fn unanswered(&mut self, question: Option<&Event>, now: Duration) -> bool {
        let key = question.and_then(|row| row.reference.as_deref());
        if self.question.as_ref().map(|(id, _)| id.as_str()) != key {
            self.question = key.map(|id| (id.to_owned(), now));
        }
        self.question
            .as_ref()
            .is_some_and(|(_, since)| now.saturating_sub(*since) >= GRACE)
    }
}

/// What is due after this look, if anything.
pub fn decide(facts: &Facts<'_>, watch: &mut Watch) -> Option<Due> {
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
    let silent = history.since(facts).seconds_until(facts.now);
    let boundary = history.boundary.unwrap_or(*created);
    let no_turn = !history.spoke;
    let question = history
        .question
        .filter(|row| row.reason.as_deref().is_none_or(|id| id == start));
    let unanswered = watch.unanswered(question, awake);
    // The service wait resumes by itself and has no changing counter.
    let mut progress = matches!(pane, Pane::CodexServiceWait);
    let previous = watch.frame.take();
    if let Pane::Working(frame) = pane {
        progress = previous.as_ref() != Some(frame);
        watch.frame = Some(frame.clone());
        if progress {
            watch.fault = None;
        }
    }
    let fault = match pane {
        Pane::Dead => Some(Cause::Dead),
        Pane::Blocked | Pane::Working(_) if no_turn => Some(Cause::Blocked),
        _ => None,
    };
    let fast = watch.waited(fault, awake);
    let after = history
        .last_attempt
        .map(|at| at.max(boundary).seconds_until(facts.now));
    if history.attempts >= 2 && after.is_some_and(|age| age < MAX_WAIT) {
        return None;
    }
    let limited = match pane {
        Pane::Limit(Some(at)) => *at > facts.now,
        Pane::Limit(None) => {
            history.limit_anchor(*created).seconds_until(facts.now) < UNKNOWN_RESET
        }
        _ => false,
    };
    if fast || unanswered {
        if limited || (progress && silent < MAX_WAIT) {
            return None;
        }
        let step = if history.attempts == 1 {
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
    (question.is_none() && ask && boundary.seconds_until(facts.now) >= FOLLOW_UP)
        .then(|| history.due(facts, Step::Question, Cause::Silent))
}

/// Only this process knows how much awake time it observed. A fresh process
/// starts its own grace even when a question has stood for hours.
#[derive(Default)]
pub(crate) struct Monitor {
    origin: Option<Instant>,
    last: Option<Duration>,
    advanced: Duration,
    watch: Watch,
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
            return;
        }
        let Some(root) = dir.parent().and_then(Path::parent) else {
            return;
        };
        let result = observe(root, census, dir, None).and_then(|seen| {
            let Some(seat) = seen else {
                self.watch = Watch::default();
                return Ok(());
            };
            if let Some(due) = decide(&seat.facts(awake), &mut self.watch) {
                let exe = crate::shape::resolved_exe().ok_or("cannot locate the watchdog core")?;
                let argv = crate::session_launch::capture::idle_argv(dir, &due)
                    .ok_or("cannot address the watching session")?;
                if !transport::spawn_detached(&exe, &argv) {
                    return Err("cannot start the detached orchestrator check".to_owned());
                }
            }
            Ok(())
        });
        if let Err(why) = result {
            self.watch = Watch::default();
            let _ = writeln!(err, "ae: watchdog: orchestrator check skipped: {why}");
        }
    }
}

fn enabled(global: &Path) -> bool {
    !crate::doors::no_autostart() && matches!(policy(global), Policy::Enabled)
}

/// One missing or malformed line could be a sign of life or a manual stop.
fn journal(source: &SourceRead) -> Result<Vec<Event>, String> {
    let bytes = match source {
        SourceRead::Absent => return Ok(Vec::new()),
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
    let cmd = &pane.current_command;
    if transport::observe_pane_dead(server, &pane.pane_id) == Some(true)
        || (procs::command_is_shell(cmd)
            && pane.pane_pid.is_some_and(|pid| {
                watchdog::classify_dead(
                    cmd,
                    procs::observed_descendancy(procs::snapshot().as_deref(), (pid, bin), cmd),
                )
            }))
    {
        return Pane::Dead;
    }
    let Some((screen, true)) = transport::capture_screen_checked(server, &pane.pane_id) else {
        return Pane::Blocked;
    };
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
    if watchdog::human_prompt_class(&screen, bin).is_some() {
        return Pane::Blocked;
    }
    // A queued message can look like a draft. Prove the turn first.
    if restart::running_turn(&screen, bin) {
        return if tool == ToolKind::Codex && harness_state::codex_service_wait(&screen) {
            Pane::CodexServiceWait
        } else {
            Pane::Working(crate::dialog::frame_hash(&screen))
        };
    }
    match harness_state::classify(&screen, tool) {
        HarnessState::Idle => Pane::Idle,
        HarnessState::Unknown
            if (tool.plain_composer_proved()
                && deliver::region::occupancy(&screen, tool.input_model())
                    == deliver::region::Occupancy::Idle)
                || drawn_draft(server, &pane.pane_id, tool) =>
        {
            Pane::Idle
        }
        _ => Pane::Blocked,
    }
}

/// Read the content and the box from the same styled capture. A selected
/// menu option can look occupied, even directly under a rule.
fn drawn_draft(server: &ServerId, pane: &str, tool: ToolKind) -> bool {
    let Some(styled) = transport::capture_screen(server, pane, crate::tmux::Styling::Escapes)
    else {
        return false;
    };
    if deliver::region::occupancy(&styled, tool.input_model())
        != deliver::region::Occupancy::Occupied
    {
        return false;
    }
    let plain = deliver::region::plain_text(&styled);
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
    before: Watch,
    fresh: bool,
    pub(super) reason: String,
    pub(super) quiet: bool,
}

impl Leg<'_> {
    pub(super) fn fresh(&self) -> bool {
        self.fresh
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
        let facts = seat.facts(GRACE);
        if decide(&facts, &mut self.before.clone()).as_ref() != Some(&self.due)
            || (self.due.step == Step::Start && self.fresh != History::read(&facts).no_resume)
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
        // Never hold either lock during delivery. Even a refusal leaves the
        // question standing. At a recognized prompt, type nothing at all.
        if matches!(
            seat.session,
            Session::Live {
                pane: Pane::Dead | Pane::Limit(_),
                ..
            }
        ) || transport::capture_screen_checked(&seat.server, &seat.pane)
            .is_some_and(|(screen, _)| watchdog::human_prompt_class(&screen, &seat.bin).is_some())
        {
            return Ok(());
        }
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
        if let Ok(Some(guard)) = tracked::admit_leg(&request, (MAIN_SLOT, &seat.launch), err) {
            let _ = deliver::deliver_checked(&request, Some(&guard), false, err);
        }
        Ok(())
    }
}

/// At the start lock another caller may already have stopped the session on
/// purpose. Only our own still-open order can start it.
pub(crate) fn still_wanted(
    dir: &Path,
    global: Option<&Path>,
    reference: &str,
) -> Result<(), String> {
    if !global.is_some_and(enabled) {
        return Err("automatic orchestrator recovery is off".to_owned());
    }
    let rows = journal(&store::open(dir).events_source())?;
    for row in rows.iter().rev() {
        match row.action.as_str() {
            ORDERED_ACTION if row.actor == ACTOR && row.reference.as_deref() == Some(reference) => {
                return Ok(());
            }
            ORDERED_ACTION | "session-start" | "end-request" | "end-result" => break,
            lifecycle::STOP_REQUEST_ACTION | lifecycle::STOP_RESULT_ACTION
                if row.actor != ACTOR =>
            {
                break;
            }
            _ => {}
        }
    }
    Err("the automatic order was superseded".to_owned())
}

fn carry_out<L: restart::Launcher>(
    root: &Path,
    global: &Path,
    census: Census,
    tail: &[String],
    resume: impl FnOnce(&str, bool) -> L,
    err: &mut impl Write,
) -> Result<(), String> {
    let [path, step, cause, basis, start, frame, _state, _awake_secs] = tail else {
        return Err("invalid orchestrator check".to_owned());
    };
    if !enabled(global) {
        return Ok(());
    }
    let dir = Path::new(path);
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
    let mut before = Watch::default();
    let _ = decide(&facts, &mut before);
    // Transfer only the timer the watching process actually timed. A
    // different fault needs its own continuous observation.
    if step == Step::Question || cause != Cause::Silent {
        before.question = None;
    }
    if cause == Cause::Silent {
        before.fault = None;
    }
    let quiet = step == Step::Start
        && history
            .last_notice
            .is_some_and(|at| at.seconds_until(facts.now) < MAX_WAIT);
    let fault = match cause {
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
