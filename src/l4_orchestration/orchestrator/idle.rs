//! The watchdog of any other session looks after the orchestrator: it asks a
//! silent one for a sign of life, restarts one that stays silent, stands
//! blocked or lost its tool, and starts one that crashed.
//!
//! [`decide`] is pure. What was asked and ordered stands in the orchestrator's
//! journal, so it survives every watchdog; only a watchdog's own waiting time
//! lives in its [`Watch`]. [`run`] is the detached leg of one decided step.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use crate::autoupgrade::Policy;
use crate::error::Result;
use crate::events::Event;
use crate::time::Timestamp;

/// Who writes the rows of this module. Their text names the watching session.
pub const ACTOR: &str = "watchdog";

/// The question row in the orchestrator's journal. Its `ref` is new each time.
pub const QUESTION_ACTION: &str = "orchestrator-question";

/// `outcome` of an `orchestrator-restart` order that forces a new conversation.
pub const NEW_CONVERSATION: &str = "new-conversation";

/// `outcome` of an `orchestrator-restart-result` that was refused because the
/// recorded conversation cannot be resumed or is not the live one.
pub const NO_RESUME: &str = "no-resume";

/// What the main pane shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pane {
    /// Proven idle: the tool waits for a turn.
    Idle,
    /// Proven working, with a digest of the visible frame.
    Working(String),
    /// A proven usage limit and the reset time it names.
    Limit(Option<Timestamp>),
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
pub struct Watch {}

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
}

/// The global `[workspace] auto_restart_orchestrator` ruling.
#[must_use]
pub fn policy(_global: &Path) -> Policy {
    Policy::Disabled
}

/// The reset time that a standing limit on `screen` names for the tool
/// `agent_bin`, or `None` when ae cannot read one. A clock time without a date is
/// its first occurrence after `since`, the latest of the last sign of life, the
/// start of the seat and the oldest unanswered request to it. `offset` is the
/// local zone, in seconds east of UTC.
#[must_use]
pub fn limit_reset(
    _screen: &str,
    _agent_bin: &str,
    _since: Timestamp,
    _offset: i64,
) -> Option<Timestamp> {
    None
}

/// What is due after this look, if anything.
pub fn decide(_facts: &Facts<'_>, _watch: &mut Watch) -> Option<Due> {
    None
}

/// `_orchestrator-idle <watching session dir> <step> <cause> <basis> <start>`:
/// carry out one due step, or leave it when it is no longer due.
///
/// # Errors
///
/// `err` could not be written.
pub fn run(_tail: &[String], err: &mut impl Write) -> Result<u8> {
    writeln!(err, "ae: the orchestrator watch is not built yet.")?;
    Ok(1)
}
