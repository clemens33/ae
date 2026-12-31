//! The `state` helper's WRITE path — the first place the core appends to a
//! session's event container.
//!
//! A declaration writes one `state` event —
//! `{"ts","actor","action":"state","ref":<value>,"summary":<reason>}` — and,
//! for `done`, a second `{"action":"done","summary":<reason>}` line that an
//! older watchdog still understands. The dual emit stays until every running
//! watchdog has restarted.
//!
//! A declaration made by a seat of the session it is written into also names
//! the launch that made it, as `actor_launch_id`, once the caller is PROVED to
//! be that seat: the pane's `@ae_session_uuid` is the uuid the meta records,
//! the same pane seen from the server the meta records is the same pane, its
//! `@ae_slot` is the caller's slot, and the seat's `launch_id.<slot>` row read
//! before and after those observations is one value. Both lines of a `done`
//! carry it. Anything less writes the legacy row, which every reader judges by
//! the launch baseline as before.
//!
//! The no-argument READ form is here too: the newest `{`-prefixed line in the
//! container whose `actor` is the caller and whose `action` is `state` or a
//! bare `done`, rendered as `<actor> state: <value>[ — <reason>]  (since
//! <ts>)`, or `(none declared)`. Read through [`crate::event_text`], so the
//! reversal, the line filter and the member extraction are the ones `requests`
//! shares.
use std::cell::RefCell;
use std::io;
use std::path::Path;

use crate::event_text;
use crate::inventory::ServerId;
use crate::json::Value;
use crate::requests::Viewer;
use crate::store;
use crate::time::Timestamp;
use crate::tmux::ObservedViewer;
use crate::tracked;

/// Maximum persisted decision/blocker reason length in characters.
pub const REASON_MAX: usize = 600;

/// Minimum decision/blocker reason length in characters after trimming.
pub const REASON_MIN: usize = 80;

/// `ae_emit_event`'s chat arm: a `chat` event's summary keeps its newlines and
/// tabs and is capped at this many characters, not [`REASON_MAX`].
pub const CHAT_SUMMARY_CAP: usize = 3500;

/// The five states, exactly as the helper spells them — the ONE vocabulary
/// every classifier (watchdog, session digest, brief, menu) derives from.
pub const VALUES: [&str; 5] = [
    "working",
    "waiting-user",
    "waiting-agent",
    "blocked",
    "done",
];

/// The usage text.
pub const USAGE: &str = "Usage: state <working|waiting-user|waiting-agent|blocked|done> [reason]\n       state waiting-agent --on <agent|session:agent|@session> <reason>\n       state working --until <duration> <reason>\n       state                              # print current state\n\n  working        actively making progress\n  waiting-user   needs human input\n  waiting-agent  waiting on another ae agent — REASON REQUIRED\n  blocked        stuck on external dep — REASON REQUIRED\n  done           complete or paused\n\n  working --until <duration> <reason>\n                 your own running job: no idle nudge until the bound, then one\n                 wake. Duration like 90m or 1h30m, at most 4h. The reason names\n                 the job and its log or exit file. Any later declaration ends it.\n";

/// The longest `working --until` quiet period, in seconds: four hours.
pub const UNTIL_CAP_SECS: u32 = crate::events::QUIET_CAP_SECS;

const REASON_SHAPE: &str = "Reason required: waiting-user gives a self-contained decision in 80–600 characters: '<what you need decided>: 1. <option and impact> | 2. <option and impact> (recommend 1 because <reason>; details: .local/<file> or memo <topic>)', options numbered so the human answers by number; waiting-agent names who you wait on, what you need from them, and a long-form path in 80–600 characters; blocked names what blocks, who/what unblocks it, what you tried, and a long-form path in 80–600 characters";

/// The refusal when the caller has no pane identity.
pub const NO_IDENTITY: &str =
    "Error: could not detect current agent identity; declare state from an ae pane";

/// The refusal when a `spawned.<n>` seat declares `waiting-user`: the spawner
/// owns the human question, and the spawned seat's own path is `waiting-agent`.
pub const SPAWNED_WAITING_USER: &str = "Error: a spawned agent cannot declare waiting-user — its spawner owns the human question; declare 'state waiting-agent <spawner>: <what you need decided>' and let the spawner escalate";

/// The exit status of every refusal and failure on this path: it went wrong.
pub const EXIT_FAILED: u8 = 1;

/// The exit status of a usage error.
pub const EXIT_USAGE: u8 = 2;

/// A parsed declaration: the value and the reason as the caller typed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    /// One of [`VALUES`].
    pub value: String,
    /// The remaining arguments joined by one space — `"${*:-}"`.
    pub reason: String,
    /// The `--on` target of a `waiting-agent`, grammar-checked by
    /// [`crate::wait_on::Target::parse`]; `None` keeps today's record.
    pub on: Option<String>,
    /// The `--until` quiet period of a `working` declaration, in seconds
    /// (1 to [`UNTIL_CAP_SECS`]); `None` keeps today's record.
    pub until_secs: Option<u32>,
}

impl Declaration {
    /// Whether this declares a wait on the orchestrator ROLE, which is
    /// admitted by [`role_wait_refusal`] and the holder's liveness first.
    #[must_use]
    pub fn waits_on_orchestrator(&self) -> bool {
        self.on
            .as_deref()
            .and_then(|raw| crate::wait_on::Target::parse(raw, ""))
            .is_some_and(|target| target.is_orchestrator())
    }
}

/// The refusal of a wait on the orchestrator role that nobody would read.
pub(crate) const NO_ORCHESTRATOR: &str = "ae: state not recorded: no orchestrator is running, so nobody would read this wait. Ask the human and declare waiting-user.";

/// What ONE reading says about a proven caller of a wait on, or a report to,
/// the orchestrator role.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RoleCaller<'a> {
    /// The caller's routing slot, empty when its pane carries none.
    pub(crate) slot: &'a str,
    /// The pane is proved to be in the session the helper serves.
    pub(crate) at_home: bool,
    /// That session holds the orchestrator role itself.
    pub(crate) holds_role: bool,
    /// That session has the lead-pair layout.
    pub(crate) lead_pair: bool,
}

/// Why `caller` may not wait on the orchestrator role, or `None` when it may:
/// only the lead pair of an ordinary session, from its own session's helper.
/// The orchestrator answers with a relay, and a relay reaches exactly these
/// seats, so a wait it could not answer never starts.
#[cfg(test)]
#[must_use]
pub(crate) fn role_wait_refusal(caller: RoleCaller<'_>) -> Option<&'static str> {
    role_refusal(caller).map(role_wait_refusal_words)
}

/// What a refused wait on the orchestrator role says.
#[must_use]
pub(crate) const fn role_wait_refusal_words(refusal: RoleRefusal) -> &'static str {
    match refusal {
        RoleRefusal::NotAtHome => {
            "ae: state not recorded: this pane is not proved to belong to the session this helper serves. Run the state helper of your own session."
        }
        RoleRefusal::HoldsRole => {
            "ae: state not recorded: this session holds the orchestrator role, so it cannot wait on @orchestrator."
        }
        RoleRefusal::NotLeadPair => {
            "ae: state not recorded: only the lead pair of a session waits on @orchestrator. Ask your owner and declare waiting-agent --on <owner>."
        }
    }
}

/// Why a proven caller may not use a form addressed to the orchestrator role:
/// the wait and the report share this one check, and each says it in its own
/// words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoleRefusal {
    /// The pane is not proved to be in the session the helper serves.
    NotAtHome,
    /// That session holds the orchestrator role itself.
    HoldsRole,
    /// The seat is not one of that session's lead pair.
    NotLeadPair,
}

/// Why `caller` may not address the orchestrator role, or `None` when it may:
/// only the lead pair of an ordinary session, from its own session's helper.
#[must_use]
pub(crate) fn role_refusal(caller: RoleCaller<'_>) -> Option<RoleRefusal> {
    if !caller.at_home {
        return Some(RoleRefusal::NotAtHome);
    }
    if caller.holds_role {
        return Some(RoleRefusal::HoldsRole);
    }
    (!crate::roster::in_lead_pair(caller.slot, caller.lead_pair))
        .then_some(RoleRefusal::NotLeadPair)
}

/// The stderr line of a recorded wait on the orchestrator role when ae could
/// not prove that the role is held and running. One line, whatever `why` holds.
#[must_use]
pub(crate) fn unproven_orchestrator_warning(why: &str) -> String {
    let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "ae: warning: --on @orchestrator: {}. The wait is recorded anyway; unanswered, it reaches the human at its ceiling.",
        why.trim_end_matches('.')
    )
}

/// The stderr line for a `--on` that names a seat of THIS session which the
/// session's complete roster does not hold, or `None` when the target is held,
/// names another session, or the roster is not complete enough to prove it
/// absent. A warning, never a refusal: the declaration is recorded either way.
#[must_use]
pub fn unknown_wait_target_warning(
    declaration: &Declaration,
    session: &str,
    meta: &crate::meta::Meta,
) -> Option<String> {
    let raw = declaration.on.as_deref()?;
    let target = crate::wait_on::Target::parse(raw, session)?;
    let seats: Option<Vec<String>> = crate::session::roster_complete(meta)
        .then(|| meta.roster().iter().map(|seat| seat.name.clone()).collect());
    // Only THIS session's roster is read: another session's seats and a whole
    // session are not this write's to judge, and no session inventory is held.
    target
        .missing(
            |which| {
                if which.is_none() {
                    seats.as_deref()
                } else {
                    None
                }
            },
            None,
        )
        .then(|| {
            format!(
                "ae: warning: --on {raw}: session {session} has no seat of that name. \
                 The wait is recorded anyway; check the name with `agents`."
            )
        })
}

/// Why argv was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Usage {
    /// `blocked` with no reason.
    BlockedNeedsReason,
    /// `waiting-user` with no reason.
    WaitingUserNeedsReason,
    /// `waiting-agent` with no reason.
    WaitingAgentNeedsReason,
    /// Not one of [`VALUES`].
    UnknownValue(String),
    /// `--on` on a state other than `waiting-agent`, given twice, or with a
    /// target outside the agent and session grammars.
    BadTarget(String),
    /// `--until` on a state other than `working`, given twice, with a missing,
    /// malformed, zero or over-cap duration, or with a blank reason.
    BadUntil(String),
}

impl Usage {
    /// The stderr text: the helper's error line where it prints one, then
    /// [`USAGE`].
    #[must_use]
    pub fn render(&self) -> String {
        match self {
            Self::BlockedNeedsReason => {
                format!(
                    "Error: 'blocked' requires a reason of at least {REASON_MIN} characters\n{REASON_SHAPE}\n{USAGE}"
                )
            }
            Self::WaitingUserNeedsReason => {
                format!(
                    "Error: 'waiting-user' requires a reason of at least {REASON_MIN} characters\n{REASON_SHAPE}\n{USAGE}"
                )
            }
            Self::WaitingAgentNeedsReason => {
                format!(
                    "Error: 'waiting-agent' requires a reason of at least {REASON_MIN} characters\n{REASON_SHAPE}\n{USAGE}"
                )
            }
            Self::UnknownValue(_) => USAGE.to_owned(),
            Self::BadTarget(why) | Self::BadUntil(why) => format!("Error: {why}\n{USAGE}"),
        }
    }
}

/// What the helper's argv asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `state` with nothing after the meta directory — print the caller's
    /// latest declaration.
    Read,
    /// `state <value> [reason…]`.
    Declare(Declaration),
}

/// Parse the helper's argv after the meta directory: nothing, or
/// `<value> [reason…]`.
///
/// # Errors
///
/// [`Usage`] for a value outside [`VALUES`] or a quiet state with no reason.
pub fn parse(tail: &[String]) -> Result<Command, Usage> {
    let Some((value, rest)) = tail.split_first() else {
        return Ok(Command::Read);
    };
    if !VALUES.contains(&value.as_str()) {
        return Err(Usage::UnknownValue(value.clone()));
    }
    let mut args = rest.iter().map(String::as_str);
    let mut words = Vec::new();
    let mut on = None;
    let mut until_secs = None;
    while let Some(word) = args.next() {
        if word == "--" {
            if !words.is_empty() {
                words.push(word);
            }
            words.extend(args);
            break;
        }
        let (flag, inline) = word
            .split_once('=')
            .map_or((word, None), |(key, val)| (key, Some(val)));
        let mut operand = || {
            inline.or_else(|| {
                args.next().filter(|next| {
                    *next != "--" && !matches!(next.split('=').next(), Some("--on" | "--until"))
                })
            })
        };
        match flag {
            "--on" => {
                if value != "waiting-agent" {
                    return Err(Usage::BadTarget(format!(
                        "--on names a waiting-agent target, not a {value} one"
                    )));
                }
                if on.is_some() {
                    return Err(Usage::BadTarget("--on given twice".to_owned()));
                }
                let target =
                    operand().ok_or_else(|| Usage::BadTarget("--on needs a target".to_owned()))?;
                check_target(target)?;
                on = Some(target.to_owned());
            }
            "--until" => {
                if value != "working" {
                    return Err(Usage::BadUntil(format!(
                        "--until bounds a working declaration, not a {value} one"
                    )));
                }
                if until_secs.is_some() {
                    return Err(Usage::BadUntil("--until given twice".to_owned()));
                }
                let duration = operand().ok_or_else(|| {
                    Usage::BadUntil("--until needs a duration such as 90m".to_owned())
                })?;
                until_secs = Some(until_duration(duration)?);
            }
            _ => words.push(word),
        }
    }
    let reason = words.join(" ");
    if until_secs.is_some() && reason.trim().is_empty() {
        return Err(Usage::BadUntil(
            "--until needs a reason that names your job and its log or exit file".to_owned(),
        ));
    }
    let trimmed_len = reason.trim().chars().count();
    if trimmed_len < REASON_MIN {
        return Err(if value == "blocked" {
            Usage::BlockedNeedsReason
        } else if value == "waiting-user" {
            Usage::WaitingUserNeedsReason
        } else if value == "waiting-agent" {
            Usage::WaitingAgentNeedsReason
        } else {
            return Ok(Command::Declare(Declaration {
                value: value.clone(),
                reason,
                on,
                until_secs,
            }));
        });
    }
    Ok(Command::Declare(Declaration {
        value: value.clone(),
        reason,
        on,
        until_secs,
    }))
}

fn check_target(target: &str) -> Result<(), Usage> {
    if crate::wait_on::Target::parse(target, "").is_some() {
        return Ok(());
    }
    let role = if target == crate::tracked::ORCHESTRATOR_DISPLAY {
        "; the orchestrator is @orchestrator"
    } else {
        ""
    };
    Err(Usage::BadTarget(format!(
        "--on target {target:?} is not <agent>, <session>:<agent> or @<session>{role}"
    )))
}

/// The seconds of a `--until` duration: one or more `<digits><unit>` groups
/// with the units `h` and `m` in that order, each at most once (`90m`,
/// `4h`, `1h30m`). Longer than zero and at most [`UNTIL_CAP_SECS`].
fn until_duration(text: &str) -> Result<u32, Usage> {
    let malformed = || {
        Usage::BadUntil(format!(
            "--until duration {text:?} is not like 90m, 4h or 1h30m"
        ))
    };
    let mut total: u64 = 0;
    let mut digits: Option<u64> = None;
    // The rank of the last unit: h 3, m 2. A later unit ranks lower.
    let mut last = 4;
    for ch in text.chars() {
        if let Some(digit) = ch.to_digit(10) {
            let so_far = digits.unwrap_or(0);
            digits = Some(so_far.saturating_mul(10).saturating_add(u64::from(digit)));
            continue;
        }
        let (rank, unit) = match ch {
            'h' => (3, 3_600),
            'm' => (2, 60),
            _ => return Err(malformed()),
        };
        let Some(count) = digits.take() else {
            return Err(malformed());
        };
        if rank >= last {
            return Err(malformed());
        }
        last = rank;
        total = total.saturating_add(count.saturating_mul(unit));
    }
    if digits.is_some() || last == 4 {
        return Err(malformed());
    }
    if total == 0 {
        return Err(Usage::BadUntil(
            "--until duration must be longer than zero".to_owned(),
        ));
    }
    u32::try_from(total)
        .ok()
        .filter(|secs| *secs <= UNTIL_CAP_SECS)
        .ok_or_else(|| {
            Usage::BadUntil(format!(
                "--until {text} is longer than the 4h cap (14400 seconds)"
            ))
        })
}

/// The newest declaration an actor made, as `ae_latest_state_for` finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Latest {
    /// The `ref` of a `state` event, or `done` for a bare `done` event.
    pub value: Vec<u8>,
    /// The `summary` — empty when the event carries none.
    pub reason: Vec<u8>,
    /// The `ts`.
    pub ts: Vec<u8>,
}

/// Scan the container newest-first and stop at the first line that is
/// `actor`'s `state` (value = `ref`, reason = `summary`) or bare `done`
/// (value = `done`) event.
///
/// The steps: [`event_text::reversed`] (a torn last record is glued onto the
/// line before it, not repaired), the walk over complete lines, the
/// `{`-prefix filter, and [`event_text::extract`] for each member (the FIRST
/// occurrence of the key, unescaped the emitter's way). Another action by the
/// same actor is skipped, not a stop.
///
/// ```
/// use ae::state::latest;
///
/// let container = concat!(
///     r#"{"ts":"2026-08-27T08:00:00Z","actor":"cl:lead","action":"state","ref":"working","summary":"on it"}"#, "\n",
///     r#"{"ts":"2026-08-27T08:00:01Z","actor":"cl:lead","action":"ask","ref":"ae-1"}"#, "\n",
///     r#"{"ts":"2026-08-27T08:00:02Z","actor":"cl:other","action":"state","ref":"blocked","summary":"x"}"#, "\n",
/// );
/// let found = latest(container.as_bytes(), "cl:lead").unwrap();
/// assert_eq!(found.value, b"working");
/// assert_eq!(found.reason, b"on it");
/// assert_eq!(found.ts, b"2026-08-27T08:00:00Z");
/// assert!(latest(container.as_bytes(), "cl:nobody").is_none());
/// ```
#[must_use]
pub fn latest(container: &[u8], actor: &str) -> Option<Latest> {
    let actors = [actor.to_owned()];
    latest_for_all(container, &actors)
        .into_iter()
        .next()
        .map(|(_, latest)| latest)
}

/// Every actor's newest declaration, out of ONE reverse scan that stops as
/// soon as the last wanted actor is found — what `ae list`-shaped readers need
/// when they ask the same container about a whole roster.
///
/// The rules are [`latest`]'s exactly: a torn last record is glued, only
/// `{`-prefixed lines count, another action by the same actor is skipped, and
/// a bare `done` is the value `done`. An actor who never declared is absent
/// from the answer rather than invented. The result is in the CALLER's actor
/// order, so a menu can render a roster stably whatever order the events are
/// in.
#[must_use]
pub fn latest_for_all(container: &[u8], actors: &[String]) -> Vec<(String, Latest)> {
    let stream = event_text::reversed(container);
    let mut remaining: Vec<&str> = actors.iter().map(String::as_str).collect();
    let mut found: Vec<(&str, Latest)> = Vec::new();
    for line in event_text::read_lines(&stream) {
        if remaining.is_empty() {
            break;
        }
        let Some(line) = event_text::event_line(line) else {
            continue;
        };
        let actor = event_text::extract(line, "actor");
        let Some(at) = remaining
            .iter()
            .position(|candidate| candidate.as_bytes() == actor.as_slice())
        else {
            continue;
        };
        let latest = match event_text::extract(line, "action").as_slice() {
            b"state" => Latest {
                value: event_text::extract(line, "ref"),
                reason: event_text::extract(line, "summary"),
                ts: event_text::extract(line, "ts"),
            },
            b"done" => Latest {
                value: b"done".to_vec(),
                reason: event_text::extract(line, "summary"),
                ts: event_text::extract(line, "ts"),
            },
            _ => continue,
        };
        found.push((remaining.swap_remove(at), latest));
    }
    actors
        .iter()
        .filter_map(|actor| {
            found
                .iter()
                .find(|(name, _)| *name == actor)
                .map(|(_, latest)| (actor.clone(), latest.clone()))
        })
        .collect()
}

/// The stdout of `state` with nothing to declare: `<actor> state: (none
/// declared)`, or `<actor> state: <value>[ — <reason>]  (since <ts>)`, two
/// spaces before the parenthesis included.
///
/// An EMPTY reason keeps its place rather than letting the timestamp slide
/// into it: a reason-less `working` renders `working  (since 2026-…Z)`.
///
/// ```
/// use ae::state::{Latest, read_line};
///
/// assert_eq!(read_line("cl:lead", None), b"cl:lead state: (none declared)\n");
/// let bare = Latest { value: b"working".to_vec(), reason: Vec::new(), ts: b"2026-08-27T08:00:00Z".to_vec() };
/// assert_eq!(
///     read_line("cl:lead", Some(&bare)),
///     "cl:lead state: working  (since 2026-08-27T08:00:00Z)\n".as_bytes()
/// );
/// ```
#[must_use]
pub fn read_line(actor: &str, latest: Option<&Latest>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(actor.as_bytes());
    out.extend_from_slice(b" state: ");
    match latest {
        None => out.extend_from_slice(b"(none declared)"),
        Some(found) => {
            out.extend_from_slice(&found.value);
            if !found.reason.is_empty() {
                out.extend_from_slice(" — ".as_bytes());
                out.extend_from_slice(&found.reason);
            }
            out.extend_from_slice(b"  (since ");
            out.extend_from_slice(&found.ts);
            out.push(b')');
        }
    }
    out.push(b'\n');
    out
}

/// `state` with nothing to declare, for `viewer`.
#[must_use]
pub fn read(dir: &Path, viewer: &Viewer) -> Vec<u8> {
    let actor = if viewer.is_known() {
        viewer.display.as_str()
    } else {
        "human"
    };
    let container = store::open(dir).complete_records();
    let mut found = latest(&container, actor);
    // A `working` of an earlier run of the seat is history, and so is its bound.
    let earlier = viewer.is_known() && of_an_earlier_run(dir, &container, actor);
    if earlier && let Some(found) = found.as_mut().filter(|found| found.value == b"working") {
        found.value = b"said working before this start".to_vec();
    }
    let mut out = read_line(actor, found.as_ref());
    if !earlier
        && let Some(until) = quiet_until_of(&container, actor)
        && out.ends_with(b")\n")
    {
        out.truncate(out.len() - 2);
        out.extend_from_slice(format!(", quiet until {until})\n").as_bytes());
    }
    out
}

/// The deadline of `working --until` that the seat `actor` of the session at
/// `dir` declared last, which may have passed.
pub(crate) fn quiet_until(dir: &Path, actor: &str) -> Option<Timestamp> {
    let container = store::open(dir).complete_records();
    quiet_until_of(&container, actor).filter(|_| !of_an_earlier_run(dir, &container, actor))
}

/// Whether the newest declaration of `actor` is of an earlier run of its seat: a start row of
/// the seat follows it, or it is older than the last start of the session.
fn of_an_earlier_run(dir: &Path, container: &[u8], actor: &str) -> bool {
    let stream = event_text::reversed(container);
    for line in event_text::read_lines(&stream) {
        let Some(line) = event_text::event_line(line) else {
            continue;
        };
        let by = event_text::extract(line, "actor");
        let action = event_text::extract(line, "action");
        if by.as_slice() == actor.as_bytes() && matches!(action.as_slice(), b"state" | b"done") {
            let started = crate::meta::read_bytes(dir).ok().and_then(|bytes| {
                crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes)).started_epoch()
            });
            return crate::events::Event::parse_line(&String::from_utf8_lossy(line))
                .is_ok_and(|event| started.is_some_and(|start| event.ts.epoch() < start));
        }
        if by.as_slice() == crate::watchdog::WATCHDOG_ACTOR.as_bytes()
            && crate::conversation::is_start_action(&action)
            && event_text::extract(line, "target").as_slice() == actor.as_bytes()
        {
            return true;
        }
    }
    false
}

/// The accepted `quiet_until` deadline of `actor`'s newest declaration, when
/// that declaration is `working --until` ([`latest`]'s scan rules; the
/// deadline as [`crate::events::Event`] accepts it).
fn quiet_until_of(container: &[u8], actor: &str) -> Option<Timestamp> {
    let stream = event_text::reversed(container);
    for line in event_text::read_lines(&stream) {
        let Some(line) = event_text::event_line(line) else {
            continue;
        };
        if event_text::extract(line, "actor").as_slice() != actor.as_bytes() {
            continue;
        }
        match event_text::extract(line, "action").as_slice() {
            b"state" | b"done" => {}
            _ => continue,
        }
        let event = crate::events::Event::parse_line(&String::from_utf8_lossy(line)).ok()?;
        return crate::watchdog::accepted_bound(&event);
    }
    None
}

/// The reason as the event carries it: newlines and tabs flattened to spaces,
/// then capped at [`REASON_MAX`] characters — `ae_emit_event`'s non-chat arm.
#[must_use]
pub fn summary_of(reason: &str) -> String {
    reason
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .take(REASON_MAX)
        .collect()
}

/// The summary as it is rendered FOR THIS ACTION.
#[must_use]
pub fn summary_for(action: &str, text: &str) -> String {
    match action {
        "chat" => text.chars().take(CHAT_SUMMARY_CAP).collect(),
        // A relay refused before its claim: its caller-only row is the
        // durable record of the exact text it refused.
        "relay" => text.to_owned(),
        _ => summary_of(text),
    }
}

/// One event line, `\n` included, in the emitter's shape and order:
/// `ts`, `actor`, `action`, then `ref` and `summary` only when non-empty.
#[must_use]
pub fn event_line(
    ts: Timestamp,
    actor: &str,
    action: &str,
    reference: &str,
    summary: &str,
) -> String {
    line_with(ts, actor, action, reference, summary, &[])
}

/// [`event_line`] with trailing `(key, value)` members, in the order given.
fn line_with(
    ts: Timestamp,
    actor: &str,
    action: &str,
    reference: &str,
    summary: &str,
    extra: &[(&str, &str)],
) -> String {
    let mut fields = vec![
        ("ts".to_owned(), Value::Str(ts.to_string())),
        ("actor".to_owned(), Value::Str(actor.to_owned())),
        ("action".to_owned(), Value::Str(action.to_owned())),
    ];
    if !reference.is_empty() {
        fields.push(("ref".to_owned(), Value::Str(reference.to_owned())));
    }
    if !summary.is_empty() {
        fields.push(("summary".to_owned(), Value::Str(summary.to_owned())));
    }
    for (key, value) in extra {
        fields.push(((*key).to_owned(), Value::Str((*value).to_owned())));
    }
    let mut line = Value::Obj(fields).render();
    line.push('\n');
    line
}

/// The bytes one declaration appends: the `state` line, carrying `wait_on`
/// only when typed and a `working --until`'s absolute `quiet_until` deadline
/// (`ts` plus the duration) only when typed, plus the bare `done` line for
/// `done`. It names no launch: [`event_body_of`] does.
#[must_use]
pub fn event_body(ts: Timestamp, actor: &str, declaration: &Declaration) -> String {
    event_body_of(ts, actor, declaration, None)
}

/// [`event_body`] naming the launch that made the declaration: every line of
/// the body carries `actor_launch_id` when `launch` is a non-empty id.
#[must_use]
pub fn event_body_of(
    ts: Timestamp,
    actor: &str,
    declaration: &Declaration,
    launch: Option<&str>,
) -> String {
    let summary = summary_of(&declaration.reason);
    let until = deadline(ts, declaration).map(|until| until.to_string());
    let launch = launch.filter(|id| !id.is_empty());
    let mut extra: Vec<(&str, &str)> = Vec::new();
    match (declaration.on.as_deref(), until.as_deref()) {
        (Some(on), _) => extra.push(("wait_on", on)),
        (None, Some(until)) => extra.push((crate::events::QUIET_UNTIL, until)),
        (None, None) => {}
    }
    if let Some(id) = launch {
        extra.push((LAUNCH_MEMBER, id));
    }
    let mut body = line_with(ts, actor, "state", &declaration.value, &summary, &extra);
    if declaration.value == "done" {
        let own: Vec<(&str, &str)> = launch.map(|id| (LAUNCH_MEMBER, id)).into_iter().collect();
        body.push_str(&line_with(ts, actor, "done", "", &summary, &own));
    }
    body
}

/// The member that names the launch that made a declaration.
const LAUNCH_MEMBER: &str = "actor_launch_id";

/// What the meta of a session records of one seat, read in ONE read: the
/// server it names, the seat's agent name and its launch id.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Recorded {
    server: ServerId,
    name: String,
    launch: String,
}

/// The recorded facts of the seat in `slot`, or `None` when the meta is
/// unreadable or its roster is doubtful, names no one positive server, has no
/// roster entry for the slot, or has no usable launch id row for it.
fn recorded_seat(dir: &Path, slot: &str) -> Option<Recorded> {
    let bytes = crate::meta::read_bytes(dir).ok()?;
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    if meta.anomalies().iter().any(crate::roster::roster_doubting) {
        return None;
    }
    let crate::meta::ServerSelector::Positive(selector) = meta.server_selector() else {
        return None;
    };
    Some(Recorded {
        server: ServerId::Selected(selector),
        name: meta
            .roster()
            .iter()
            .find(|entry| entry.slot == slot)?
            .name
            .clone(),
        launch: meta.launch_id(slot)?.to_owned(),
    })
}

/// The pane and server the calling process stands in, when both markers name
/// one; a caller outside tmux, a partial pair and a marker that names no
/// absolute socket give `None`.
fn caller_pane_server() -> Option<(String, ServerId)> {
    match (
        crate::doors::calling_pane_id(),
        crate::doors::caller_server_reading(),
    ) {
        (Some(pane), crate::doors::CallerServer::Resolved(server)) => Some((pane, server)),
        _ => None,
    }
}

/// One query of `pane` on `server`: the identity triple correlated with the
/// meta in `dir`, and the pane's own readings of the SAME query.
fn observe_seat(
    server: &ServerId,
    pane: &str,
    dir: &Path,
) -> Result<(tracked::IdentityTriple, ObservedViewer), tracked::CorrelationGap> {
    let observed = crate::transport::observe_viewer(server, pane)
        .ok_or(tracked::CorrelationGap::Unreadable)?;
    let triple = tracked::triple_from_viewer(&observed, pane, dir)?;
    Ok((triple, observed))
}

/// The launch id a declaration of `viewer` may name, from one coherent
/// observation of the caller made where the process stands now.
fn caller_launch(dir: &Path, viewer: &Viewer) -> Option<String> {
    let (pane, server) = caller_pane_server()?;
    caller_launch_in(dir, viewer, (&server, &pane))
}

/// [`caller_launch`] for a caller seen in `pane` on `server`.
///
/// What the meta records of the seat (server, agent name, launch id) is PINNED
/// first. The pane is then observed on the caller's own server, the record is
/// read again and the pane observed once more, and the pane is observed on the
/// server the meta records: a reseat, a rename or a re-record that lands
/// during the cut changes the record, and a declaration is never attributed to
/// a seat it was not read under. Every sighting must show the caller's slot,
/// agent and session, and the caller's server and the recorded one must have
/// seen one pane incarnation.
fn caller_launch_in(
    dir: &Path,
    viewer: &Viewer,
    (server, pane): (&ServerId, &str),
) -> Option<String> {
    let own = dir.file_name().and_then(|name| name.to_str())?;
    if viewer.slot.is_empty() || viewer.session != own {
        return None;
    }
    let pinned = recorded_seat(dir, &viewer.slot)?;
    let sightings = RefCell::new(Vec::new());
    let observe = || -> Result<tracked::IdentityTriple, tracked::CorrelationGap> {
        let (triple, sighting) = observe_seat(server, pane, dir)?;
        sightings.borrow_mut().push(sighting);
        Ok(triple)
    };
    let (reread, outcome) = tracked::across_cut_with(observe, || recorded_seat(dir, &viewer.slot));
    let tracked::CorrelationOutcome::Correlated(seen) = outcome else {
        return None;
    };
    let (on_recorded, sighting) = observe_seat(&pinned.server, pane, dir).ok()?;
    let mut sightings = sightings.into_inner();
    sightings.push(sighting);
    vouch(
        (&pinned, reread.as_ref()),
        (viewer, own),
        &sightings,
        (&seen, &on_recorded),
    )
}

/// The launch id a coherent observation vouches for: the pinned record when
/// the re-read is the same record and names the very actor that writes the
/// declaration, every sighting of the pane shows the caller's slot, agent and
/// session, and the caller's server and the recorded server saw one pane
/// incarnation.
fn vouch(
    (pinned, reread): (&Recorded, Option<&Recorded>),
    (viewer, own): (&Viewer, &str),
    sightings: &[ObservedViewer],
    (on_callers_server, on_recorded_server): (&tracked::IdentityTriple, &tracked::IdentityTriple),
) -> Option<String> {
    let shows_caller = |seen: &ObservedViewer| {
        seen.slot.as_deref() == Some(viewer.slot.as_str())
            && seen.agent.as_deref() == Some(viewer.display.as_str())
            && seen.session.as_deref() == Some(own)
    };
    (pinned.name == viewer.display
        && reread == Some(pinned)
        && !sightings.is_empty()
        && sightings.iter().all(shows_caller)
        && on_callers_server == on_recorded_server)
        .then(|| pinned.launch.clone())
}

/// The absolute deadline of a `working --until` declaration made at `ts`.
fn deadline(ts: Timestamp, declaration: &Declaration) -> Option<Timestamp> {
    declaration
        .until_secs
        .filter(|_| declaration.value == "working" && declaration.on.is_none())
        .map(|secs| Timestamp::from_epoch(ts.epoch().saturating_add(i64::from(secs))))
}

/// Whether a roster slot is a spawned seat — the grammar `spawned.<n>`, the
/// same shape [`crate::requests::is_slot`] admits.
fn is_spawned_slot(slot: &str) -> bool {
    slot.strip_prefix("spawned.")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Why a declaration was not recorded.
#[derive(Debug)]
pub enum Failure {
    /// No pane identity — nothing was opened.
    NoIdentity,
    /// A `spawned.<n>` seat asked for `waiting-user` — its spawner owns the
    /// human question, and nothing was touched.
    SpawnedWaitingUser,
    /// The lock was not acquired within [`crate::store::LOCK_WAIT`], or could not be opened.
    Lock(String, io::Error),
    /// The container could not be opened or the write did not complete.
    Append(String, io::Error),
}

impl Failure {
    /// The stderr line.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::NoIdentity => NO_IDENTITY.to_owned(),
            Self::SpawnedWaitingUser => format!("{SPAWNED_WAITING_USER}\n{USAGE}"),
            Self::Lock(path, why) => format!(
                "ae: state not recorded: could not lock {path} within {}s: {why}",
                store::LOCK_WAIT.as_secs()
            ),
            Self::Append(path, why) => {
                format!("ae: state not recorded: could not append to {path}: {why}")
            }
        }
    }
}

/// Refusal for a `blocked` reason that names a roster agent. Hyphens and
/// underscores are part of agent names. The owner and orchestrator are external roles.
pub(crate) fn blocked_on_agent(
    dir: &Path,
    reason: &str,
    meta: &crate::meta::Meta,
) -> Option<String> {
    let agent = reason
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-'))
        .find(|word| {
            !matches!(*word, "owner" | "orchestrator")
                && meta.roster().iter().any(|seat| seat.name == *word)
        })?;
    let helper = crate::words::shell_quote(&dir.join("state").to_string_lossy());
    let reason = crate::words::shell_quote(&reason.replace(['\r', '\n'], " "));
    Some(format!(
        "ae: state not recorded: a same-session wait uses {helper} waiting-agent --on {agent} {reason}"
    ))
}

/// Record `declaration` for `viewer` in `dir`'s container, and return the
/// success line for stdout — only once the bytes are down.
///
/// # Errors
///
/// [`Failure`] — see its variants. Nothing is written on any of them.
pub fn declare(
    dir: &Path,
    viewer: &Viewer,
    declaration: &Declaration,
    now: Timestamp,
) -> Result<String, Failure> {
    if !viewer.is_known() {
        return Err(Failure::NoIdentity);
    }
    let launch = caller_launch(dir, viewer);
    declare_with(dir, viewer, declaration, now, launch.as_deref())
}

/// [`declare`] naming `launch`, the id a coherent observation of the caller
/// vouched for, on every line it writes.
///
/// # Errors
///
/// As [`declare`].
fn declare_with(
    dir: &Path,
    viewer: &Viewer,
    declaration: &Declaration,
    now: Timestamp,
    launch: Option<&str>,
) -> Result<String, Failure> {
    if !viewer.is_known() {
        return Err(Failure::NoIdentity);
    }
    if declaration.value == "waiting-user" && is_spawned_slot(&viewer.slot) {
        return Err(Failure::SpawnedWaitingUser);
    }
    let body = event_body_of(now, &viewer.display, declaration, launch);
    match store::open(dir).append_event(&body) {
        Ok(()) => {}
        Err(store::Error::Lock(path, why)) => return Err(Failure::Lock(path, why)),
        Err(store::Error::Append(path, why)) => return Err(Failure::Append(path, why)),
    }
    let reason = if declaration.reason.is_empty() {
        String::new()
    } else {
        format!(": {}", declaration.reason)
    };
    let bound = deadline(now, declaration)
        .map(|until| format!(" until {}", crate::watchdog::quietbound::until_clock(until)))
        .unwrap_or_default();
    Ok(format!(
        "Marked {} {}{bound}{reason}\n",
        viewer.display, declaration.value
    ))
}

#[cfg(test)]
mod quietwork_spec;

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "tests read back what the door wrote; the boundary is on product code — see clippy.toml"
)]
mod tests {
    use super::{
        CHAT_SUMMARY_CAP, Command, Declaration, Failure, Latest, REASON_MAX, REASON_MIN, Recorded,
        SPAWNED_WAITING_USER, ServerId, USAGE, Usage, caller_launch_in, declare, declare_with,
        event_body, event_body_of, event_line, is_spawned_slot, latest, latest_for_all, parse,
        read, read_line, summary_for, summary_of, until_duration, vouch,
    };
    use crate::requests::Viewer;
    use crate::time::Timestamp;
    use crate::tmux::ObservedViewer;
    use std::path::{Path, PathBuf};

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn blocked_reason_ignores_external_roles_and_partial_names() {
        let dir = Path::new("/sessions/example");
        let meta = crate::meta::Meta::parse(
            "schema=2\nseat.main=driver_api\nseat.worker.0=owner\nseat.worker.1=orchestrator\n",
        );
        assert_eq!(meta.roster().len(), 3);
        assert_eq!(
            super::blocked_on_agent(
                dir,
                "owner, orchestrator, Driver_api, and driver_api_v2",
                &meta
            ),
            None
        );
        assert_eq!(
            super::blocked_on_agent(dir, "Waiting for driver_api's upload.", &meta),
            Some(r"ae: state not recorded: a same-session wait uses '/sessions/example/state' waiting-agent --on driver_api 'Waiting for driver_api'\''s upload.'".to_owned())
        );
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = PathBuf::from(format!("/tmp/ae-state-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn lead() -> Viewer {
        Viewer {
            slot: "main".to_owned(),
            session: "s".to_owned(),
            display: "cl:lead".to_owned(),
            session_id: String::new(),
        }
    }

    fn worker() -> Viewer {
        Viewer {
            slot: "worker.0".to_owned(),
            session: "s".to_owned(),
            display: "cl:colead".to_owned(),
            session_id: String::new(),
        }
    }

    fn spawned() -> Viewer {
        Viewer {
            slot: "spawned.0".to_owned(),
            session: "s".to_owned(),
            display: "cl:helper".to_owned(),
            session_id: String::new(),
        }
    }

    fn waiting_on(target: &str) -> Declaration {
        Declaration {
            value: "waiting-agent".to_owned(),
            reason: "waiting on the named seat for its review verdict, then I merge".to_owned(),
            on: Some(target.to_owned()),
            until_secs: None,
        }
    }

    const ROSTER: &str = "schema=2\nmode=local\nsession=mac\nseat.main=lead\nprofile.main=p\n\
                          seat.worker.0=colead\nprofile.worker.0=p\n\
                          seat.spawned.0=scout\nprofile.spawned.0=p\n";

    #[test]
    fn a_wait_on_a_seat_this_session_does_not_hold_is_warned_about() {
        use super::unknown_wait_target_warning as warn;
        let meta = crate::meta::Meta::parse(ROSTER);
        // Held: a launch seat, a spawned seat, and the qualified spelling of one.
        for held in ["lead", "colead", "scout", "mac:scout"] {
            assert_eq!(warn(&waiting_on(held), "mac", &meta), None, "{held}");
        }
        // Not held, bare or qualified with THIS session's name.
        for ghost in ["ghost", "mac:ghost"] {
            let line = warn(&waiting_on(ghost), "mac", &meta)
                .unwrap_or_else(|| panic!("{ghost} is not a seat of mac"));
            assert!(line.starts_with("ae: warning: --on "), "{line}");
            assert!(line.contains(ghost), "names the target as typed: {line}");
            assert!(line.contains("session mac"), "names the session: {line}");
            assert!(line.contains("recorded anyway"), "never a refusal: {line}");
            assert!(!line.contains('\n'), "one line: {line:?}");
        }
        // What this session cannot judge: another session's seat, a whole
        // session, and a declaration with no target at all.
        for elsewhere in ["other:ghost", "@other", "@mac"] {
            assert_eq!(
                warn(&waiting_on(elsewhere), "mac", &meta),
                None,
                "{elsewhere}"
            );
        }
        let untyped = Declaration {
            on: None,
            until_secs: None,
            ..waiting_on("x")
        };
        assert_eq!(warn(&untyped, "mac", &meta), None);
    }

    #[test]
    fn only_the_lead_pair_of_an_ordinary_session_may_wait_on_the_orchestrator() {
        use super::{RoleCaller, role_wait_refusal};
        let main = RoleCaller {
            slot: "main",
            at_home: true,
            holds_role: false,
            lead_pair: false,
        };
        assert_eq!(role_wait_refusal(main), None);
        let pair = RoleCaller {
            slot: "worker.0",
            lead_pair: true,
            ..main
        };
        assert_eq!(role_wait_refusal(pair), None);
        for (caller, names) in [
            (
                RoleCaller {
                    at_home: false,
                    ..main
                },
                "your own session",
            ),
            (
                RoleCaller {
                    holds_role: true,
                    ..main
                },
                "holds the orchestrator role",
            ),
            (
                RoleCaller {
                    lead_pair: false,
                    ..pair
                },
                "Ask your owner",
            ),
            (
                RoleCaller {
                    slot: "worker.1",
                    ..pair
                },
                "Ask your owner",
            ),
            (RoleCaller { slot: "", ..pair }, "Ask your owner"),
        ] {
            let said = role_wait_refusal(caller).unwrap_or_default();
            assert!(
                said.starts_with("ae: state not recorded: ") && said.contains(names),
                "{caller:?}: {said:?}"
            );
        }
    }

    #[test]
    fn only_the_role_word_waits_on_the_orchestrator() {
        assert!(waiting_on("@orchestrator").waits_on_orchestrator());
        for other in ["orchestrator", "@boss", "boss:lead", "orchestrator:lead"] {
            assert!(!waiting_on(other).waits_on_orchestrator(), "{other}");
        }
        let usage = |target: &str| {
            let why = parse(&words(&["waiting-agent", "--on", target, "why"]));
            why.err().map(|usage| usage.render()).unwrap_or_default()
        };
        let hint = "; the orchestrator is @orchestrator\n";
        assert!(usage("ae/orchestrator").contains(hint));
        assert!(!usage("ae/lead").contains(hint));
    }

    #[test]
    fn an_unproven_orchestrator_is_warned_about_in_one_line() {
        assert_eq!(
            super::unproven_orchestrator_warning("the census\nfailed."),
            "ae: warning: --on @orchestrator: the census failed. The wait is recorded anyway; unanswered, it reaches the human at its ceiling."
        );
    }

    #[test]
    fn a_roster_that_is_not_proven_complete_never_earns_a_warning() {
        use super::unknown_wait_target_warning as warn;
        // A line the meta reader could not attribute may have been a seat.
        let damaged = crate::meta::Meta::parse(&format!("{ROSTER}a line with no equals sign\n"));
        assert_eq!(warn(&waiting_on("ghost"), "mac", &damaged), None);
        let legacy = crate::meta::Meta::parse("schema=1\nagent.0=old\n");
        assert_eq!(warn(&waiting_on("ghost"), "mac", &legacy), None);
    }

    #[test]
    fn argv_parses_the_way_the_helper_reads_it() {
        assert_eq!(
            parse(&words(&["working", "two", "words"])),
            Ok(Command::Declare(Declaration {
                value: "working".to_owned(),
                reason: "two words".to_owned(),
                on: None,
                until_secs: None
            }))
        );
        assert_eq!(
            parse(&words(&["done"])),
            Ok(Command::Declare(Declaration {
                value: "done".to_owned(),
                reason: String::new(),
                on: None,
                until_secs: None
            }))
        );
        assert_eq!(parse(&words(&["blocked"])), Err(Usage::BlockedNeedsReason));
        assert_eq!(
            parse(&words(&["waiting-user"])),
            Err(Usage::WaitingUserNeedsReason)
        );
        assert_eq!(
            parse(&words(&["waiting-agent"])),
            Err(Usage::WaitingAgentNeedsReason),
            "the fifth state requires a reason exactly as blocked does"
        );
        assert_eq!(
            parse(&words(&["waiting-agent", "   "])),
            Err(Usage::WaitingAgentNeedsReason)
        );
        assert!(parse(&words(&["waiting-agent", &"x".repeat(REASON_MIN)])).is_ok());
        assert_eq!(
            parse(&words(&["blocked", "   "])),
            Err(Usage::BlockedNeedsReason)
        );
        assert_eq!(
            parse(&words(&["waiting-user", "\t", "\n"])),
            Err(Usage::WaitingUserNeedsReason)
        );
        assert_eq!(
            parse(&words(&["blocked", &"x".repeat(REASON_MIN - 1)])),
            Err(Usage::BlockedNeedsReason)
        );
        assert!(parse(&words(&["blocked", &"x".repeat(REASON_MIN)])).is_ok());
        assert_eq!(
            parse(&words(&[
                "waiting-user",
                &format!("  {}  ", "x".repeat(REASON_MIN - 1))
            ])),
            Err(Usage::WaitingUserNeedsReason)
        );
        assert!(
            parse(&words(&[
                "waiting-user",
                &format!("  {}  ", "x".repeat(REASON_MIN))
            ]))
            .is_ok()
        );
        assert_eq!(
            parse(&words(&["Working"])),
            Err(Usage::UnknownValue("Working".to_owned())),
            "the tokens are exact"
        );
        assert_eq!(
            parse(&[]),
            Ok(Command::Read),
            "nothing to declare is a read"
        );
        for (short, value) in [
            (Usage::BlockedNeedsReason, "blocked"),
            (Usage::WaitingUserNeedsReason, "waiting-user"),
            (Usage::WaitingAgentNeedsReason, "waiting-agent"),
        ] {
            let text = short.render();
            let first = text.lines().next();
            let want =
                format!("Error: '{value}' requires a reason of at least {REASON_MIN} characters");
            assert_eq!(first, Some(want.as_str()), "the first line for {value}");
        }
        assert!(
            Usage::WaitingUserNeedsReason
                .render()
                .contains("<what you need decided>")
        );
        // The refusal shows the same numbered shape the seat guidance teaches:
        // the human answers a waiting-user card by option number.
        let shape = Usage::WaitingUserNeedsReason.render();
        assert!(
            shape.contains("1. <option and impact> | 2. <option and impact> (recommend 1 because"),
            "{shape}"
        );
        assert!(
            !shape.contains("<option A") && !shape.contains("recommend A"),
            "{shape}"
        );
        assert!(Usage::WaitingAgentNeedsReason.render().ends_with(USAGE));
        assert!(Usage::BlockedNeedsReason.render().ends_with(USAGE));
        assert_eq!(Usage::UnknownValue("x".to_owned()).render(), USAGE);
    }

    #[test]
    fn the_summary_is_flattened_then_capped_in_characters() {
        assert_eq!(summary_of("a\nb\tc"), "a b c");
        let long: String = "é".repeat(REASON_MAX + 1);
        let capped = summary_of(&long);
        assert_eq!(capped.chars().count(), REASON_MAX);
        assert_eq!(capped.len(), REASON_MAX * 2, "cut on a character boundary");
        assert_eq!(
            capped,
            "é".repeat(600),
            "the 601st character is clipped before persistence"
        );
    }

    #[test]
    fn the_chat_arm_keeps_lines_and_tabs_and_caps_at_its_own_length() {
        assert_eq!(summary_for("chat", "a\nb\tc"), "a\nb\tc");
        assert_eq!(
            summary_for("send", "a\nb\tc"),
            "a b c",
            "every other action is the flattened arm"
        );
        assert_eq!(
            summary_for("relay", "a\nb\tc"),
            "a\nb\tc",
            "the privileged caller audit keeps the full exact relay text"
        );
        assert_eq!(
            summary_for("say", &"x".repeat(REASON_MAX + 1)).len(),
            REASON_MAX,
            "the literal action chat, nothing that resembles it"
        );
        let long: String = "é\n".repeat(CHAT_SUMMARY_CAP);
        let capped = summary_for("chat", &long);
        assert_eq!(capped.chars().count(), CHAT_SUMMARY_CAP);
        assert!(
            capped.ends_with("é\n"),
            "cut on a character boundary, lines kept"
        );
    }

    #[test]
    fn the_event_line_has_the_frozen_emitter_s_shape_and_order() {
        let ts = Timestamp::parse("2026-08-26T13:00:00Z").unwrap();
        assert_eq!(
            event_line(ts, "cl:lead", "state", "working", "on it"),
            "{\"ts\":\"2026-08-26T13:00:00Z\",\"actor\":\"cl:lead\",\"action\":\"state\",\"ref\":\"working\",\"summary\":\"on it\"}\n"
        );
        // Empty ref and summary are ABSENT members, as `[[ -n … ]] && json+=`
        // makes them — not empty strings.
        assert_eq!(
            event_line(ts, "cl:lead", "done", "", ""),
            "{\"ts\":\"2026-08-26T13:00:00Z\",\"actor\":\"cl:lead\",\"action\":\"done\"}\n"
        );
        // A quote in the reason is escaped, not a second member.
        assert!(event_line(ts, "a", "state", "done", "say \"hi\"").contains("say \\\"hi\\\""));
    }

    #[test]
    fn done_writes_the_legacy_line_too_and_nothing_else_does() {
        let ts = Timestamp::parse("2026-08-26T13:00:00Z").unwrap();
        let done = Declaration {
            value: "done".to_owned(),
            reason: "fin".to_owned(),
            on: None,
            until_secs: None,
        };
        let body = event_body(ts, "cl:lead", &done);
        assert_eq!(body.lines().count(), 2);
        assert!(body.lines().nth(1).unwrap().contains("\"action\":\"done\""));
        let working = Declaration {
            value: "working".to_owned(),
            reason: String::new(),
            on: None,
            until_secs: None,
        };
        assert_eq!(event_body(ts, "cl:lead", &working).lines().count(), 1);
    }

    /// The journal lines one declaration of `viewer` writes when it is given
    /// `launch` to name.
    fn declared_lines(
        tag: &str,
        launch: Option<&str>,
        viewer: &Viewer,
        value: &str,
    ) -> Vec<String> {
        let dir = scratch(tag);
        let decl = Declaration {
            value: value.to_owned(),
            reason: "x".repeat(REASON_MIN),
            on: None,
            until_secs: None,
        };
        declare_with(&dir, viewer, &decl, Timestamp::now(), launch)
            .expect("the declaration is written");
        std::fs::read_to_string(dir.join(crate::store::EVENTS))
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn launch_of(line: &str) -> crate::events::RoutingMember {
        crate::events::Event::parse_line(line)
            .expect("a readable record")
            .actor_launch_id
    }

    #[test]
    fn a_declaration_names_the_launch_it_is_given_on_every_line() {
        use crate::events::RoutingMember::{Absent, Value};
        // Both lines of a `done` carry it: the bare `done` line is the newest
        // declaration a reader finds.
        let lines = declared_lines("named", Some("tok-2"), &worker(), "done");
        assert_eq!(lines.len(), 2, "{lines:?}");
        for line in &lines {
            assert_eq!(launch_of(line), Value("tok-2".to_owned()), "{line}");
        }
        let lines = declared_lines("named-working", Some("tok-1"), &lead(), "working");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(launch_of(&lines[0]), Value("tok-1".to_owned()));
        for given in [None, Some("")] {
            for line in declared_lines("unnamed", given, &lead(), "done") {
                assert_eq!(launch_of(&line), Absent, "{line}");
                assert!(!line.contains("actor_launch_id"), "{line}");
            }
        }
    }

    #[test]
    fn a_body_without_a_launch_is_the_bytes_it_always_was() {
        let ts = Timestamp::parse("2026-08-26T13:00:00Z").unwrap();
        for (value, on, until_secs) in [
            ("done", None, None),
            ("working", None, Some(3600)),
            ("waiting-agent", Some("lead"), None),
        ] {
            let decl = Declaration {
                value: value.to_owned(),
                reason: "r".to_owned(),
                on: on.map(str::to_owned),
                until_secs,
            };
            let plain = event_body(ts, "cl:lead", &decl);
            assert_eq!(plain, event_body_of(ts, "cl:lead", &decl, None));
            assert_eq!(plain, event_body_of(ts, "cl:lead", &decl, Some("")));
            let named = event_body_of(ts, "cl:lead", &decl, Some("tok"));
            for (kept, line) in plain.lines().zip(named.lines()) {
                let head = kept.trim_end_matches('}');
                assert_eq!(line, format!("{head},\"actor_launch_id\":\"tok\"}}"));
            }
            assert_eq!(plain.lines().count(), named.lines().count());
        }
    }

    fn triple(server: &str, pane: &str, uuid: &str) -> crate::tracked::IdentityTriple {
        crate::tracked::IdentityTriple {
            server: server.to_owned(),
            pane: pane.to_owned(),
            session_uuid: uuid.to_owned(),
        }
    }

    fn sighting(slot: &str, agent: &str, session: &str) -> ObservedViewer {
        ObservedViewer {
            slot: Some(slot.to_owned()),
            session: Some(session.to_owned()),
            agent: Some(agent.to_owned()),
            session_uuid: crate::tmux::OptionReading::Vacant,
            socket_path: None,
        }
    }

    fn recorded(name: &str, launch: &str) -> Recorded {
        Recorded {
            server: ServerId::Selected(crate::meta::Selector::Name("ae".to_owned())),
            name: name.to_owned(),
            launch: launch.to_owned(),
        }
    }

    /// The witness is the record pinned BEFORE the observations, and only when
    /// the re-read after them is that same record: a reseat that publishes its
    /// successor in between, or a rename or a re-record of the server, moves
    /// it and names nothing, whatever else holds. A record whose agent is not
    /// the actor that writes, a pane that shows another slot, agent or session
    /// in any sighting, and a pane the recorded server sees differently name
    /// nothing either.
    #[test]
    fn a_launch_is_vouched_for_only_by_one_coherent_observation() {
        let here = triple("/tmp/a", "%1", "u");
        let me = lead();
        let mine = || {
            vec![
                sighting("main", "cl:lead", "s"),
                sighting("main", "cl:lead", "s"),
            ]
        };
        let pin = recorded("cl:lead", "tok-1");
        let vouched = |pinned: &Recorded,
                       reread: Option<&Recorded>,
                       seen: &[ObservedViewer],
                       other: &crate::tracked::IdentityTriple| {
            vouch((pinned, reread), (&me, "s"), seen, (&here, other))
        };
        assert_eq!(
            vouched(&pin, Some(&pin), &mine(), &here),
            Some("tok-1".to_owned()),
            "the positive control"
        );
        // The changed-record seam: a successor, a rename or another server
        // published during the cut.
        assert_eq!(
            vouched(&pin, Some(&recorded("cl:lead", "tok-2")), &mine(), &here),
            None
        );
        assert_eq!(
            vouched(&pin, Some(&recorded("cl:other", "tok-1")), &mine(), &here),
            None
        );
        let mut moved = recorded("cl:lead", "tok-1");
        moved.server = ServerId::Selected(crate::meta::Selector::Name("elsewhere".to_owned()));
        assert_eq!(vouched(&pin, Some(&moved), &mine(), &here), None);
        assert_eq!(vouched(&pin, None, &mine(), &here), None);
        // The recorded roster names another agent than the actor that writes.
        let other = recorded("cl:other", "tok-1");
        assert_eq!(vouched(&other, Some(&other), &mine(), &here), None);
        // A sighting of another slot, agent or session, of none, or none at all.
        for (tag, seen) in [
            ("slot", sighting("worker.0", "cl:lead", "s")),
            ("agent", sighting("main", "cl:other", "s")),
            ("session", sighting("main", "cl:lead", "elsewhere")),
        ] {
            for at in 0..2 {
                let mut sightings = mine();
                sightings[at] = seen.clone();
                assert_eq!(
                    vouched(&pin, Some(&pin), &sightings, &here),
                    None,
                    "{tag} {at}"
                );
            }
        }
        let mut vacant = mine();
        vacant[1].agent = None;
        assert_eq!(vouched(&pin, Some(&pin), &vacant, &here), None);
        assert_eq!(vouched(&pin, Some(&pin), &[], &here), None);
        // The recorded server saw another incarnation of the pane.
        for other in [
            triple("/tmp/b", "%1", "u"),
            triple("/tmp/a", "%2", "u"),
            triple("/tmp/a", "%1", "v"),
        ] {
            assert_eq!(vouched(&pin, Some(&pin), &mine(), &other), None);
        }
    }

    const UUID: &str = "0199c0de-1111-4111-8111-111111111111";
    const OTHER: &str = "0199c0de-2222-4222-8222-222222222222";

    /// A real private server with the session `current`, whose lead pane is
    /// stamped as the seat `main` named `lead`, and the session directory
    /// `current` whose meta records that server, that uuid, the seats `main`
    /// (`lead`, launch `tok-1`) and `worker.0` (`colead`, launch `tok-2`),
    /// plus `rows`.
    struct Seat {
        rig: crate::transport::quietwd_spec::Rig,
        dir: PathBuf,
    }

    fn seat(tag: &str, rows: &str) -> Seat {
        let rig = crate::transport::quietwd_spec::Rig::new(tag);
        rig.must(&["set-option", "-t", "=current:", "@ae_session_uuid", UUID]);
        rig.must(&["set-option", "-p", "-t", &rig.pane, "@ae_slot", "main"]);
        rig.must(&["set-option", "-p", "-t", &rig.pane, "@ae_agent", "lead"]);
        let dir = rig.path("current");
        std::fs::create_dir_all(&dir).unwrap();
        let crate::inventory::ServerId::Selected(crate::meta::Selector::Socket(socket)) =
            &rig.server
        else {
            panic!("the rig addresses its server by socket");
        };
        std::fs::write(
            dir.join("meta"),
            format!(
                "schema=2\nsession=current\nsession_id={UUID}\ntmux_server_kind=socket\ntmux_server={}\n{rows}",
                socket.display()
            ),
        )
        .unwrap();
        Seat { rig, dir }
    }

    const SEATS: &str =
        "seat.main=lead\nlaunch_id.main=tok-1\nseat.worker.0=colead\nlaunch_id.worker.0=tok-2\n";

    fn named(slot: &str, agent: &str, session: &str) -> Viewer {
        Viewer {
            slot: slot.to_owned(),
            session: session.to_owned(),
            display: agent.to_owned(),
            session_id: String::new(),
        }
    }

    /// The launch of a seat is named only when the caller's pane carries the
    /// caller's slot, session and agent name and the meta's roster names that
    /// agent in that slot. A wrong slot, agent or session name, a pane stamped
    /// as another seat and an actor stamp that moved name nothing; the
    /// matching seat and the second seat are the controls.
    #[test]
    fn the_launch_is_named_only_for_the_slot_the_roster_and_the_pane_stamp_prove() {
        let live = seat("state-launch-seat", SEATS);
        let (server, pane) = (&live.rig.server, live.rig.pane.as_str());
        let call = |viewer: &Viewer| caller_launch_in(&live.dir, viewer, (server, pane));
        assert_eq!(
            call(&named("main", "lead", "current")),
            Some("tok-1".to_owned()),
            "the matching seat is the control"
        );
        // The wrong agent, session name and slot (a slot the roster holds).
        assert_eq!(call(&named("main", "colead", "current")), None, "the actor");
        assert_eq!(
            call(&named("main", "lead", "elsewhere")),
            None,
            "the session"
        );
        assert_eq!(call(&named("", "lead", "current")), None, "no slot");
        assert_eq!(
            call(&named("worker.0", "colead", "current")),
            None,
            "the pane is main"
        );
        // The pane re-stamped to another seat: the slot and the agent are each
        // the one leg that fails, and the second seat is the control.
        live.rig
            .must(&["set-option", "-p", "-t", pane, "@ae_slot", "worker.0"]);
        assert_eq!(call(&named("main", "lead", "current")), None, "the slot");
        assert_eq!(
            call(&named("worker.0", "colead", "current")),
            None,
            "the agent"
        );
        live.rig
            .must(&["set-option", "-p", "-t", pane, "@ae_agent", "colead"]);
        assert_eq!(
            call(&named("worker.0", "colead", "current")),
            Some("tok-2".to_owned()),
            "the second seat is the control"
        );
        live.rig
            .must(&["set-option", "-p", "-t", pane, "@ae_slot", "main"]);
        live.rig
            .must(&["set-option", "-p", "-t", pane, "@ae_agent", "lead"]);
        // A changed actor stamp between the viewer and the observation.
        live.rig
            .must(&["set-option", "-p", "-t", pane, "@ae_agent", "someone"]);
        assert_eq!(
            call(&named("main", "lead", "current")),
            None,
            "the stamp moved"
        );
        live.rig
            .must(&["set-option", "-p", "-t", pane, "@ae_agent", "lead"]);
    }

    /// The pane must carry the meta's session uuid on the server the meta
    /// records. A same-name session on another server (with the uuid copied
    /// or unset), a stale uuid and an unset one name nothing.
    #[test]
    fn the_launch_is_named_only_with_the_uuid_of_the_recorded_server() {
        let live = seat("state-launch-uuid", SEATS);
        let (server, pane) = (&live.rig.server, live.rig.pane.as_str());
        let call = |viewer: &Viewer| caller_launch_in(&live.dir, viewer, (server, pane));
        assert_eq!(
            call(&named("main", "lead", "current")),
            Some("tok-1".to_owned())
        );
        // A same-name session on ANOTHER server: its pane id may repeat, its
        // uuid may be copied from the meta or unset, and the meta still
        // records the first server.
        let twin = crate::transport::quietwd_spec::Rig::new("state-launch-twin");
        twin.must(&["set-option", "-t", "=current:", "@ae_session_uuid", UUID]);
        twin.must(&["set-option", "-p", "-t", &twin.pane, "@ae_slot", "main"]);
        twin.must(&["set-option", "-p", "-t", &twin.pane, "@ae_agent", "lead"]);
        let foreign =
            |viewer: &Viewer| caller_launch_in(&live.dir, viewer, (&twin.server, &twin.pane));
        assert_eq!(
            foreign(&named("main", "lead", "current")),
            None,
            "a copied uuid on another server"
        );
        twin.must(&["set-option", "-u", "-t", "=current:", "@ae_session_uuid"]);
        assert_eq!(
            foreign(&named("main", "lead", "current")),
            None,
            "an unset uuid"
        );

        // A stale uuid and an unset one on the recorded server itself.
        live.rig
            .must(&["set-option", "-t", "=current:", "@ae_session_uuid", OTHER]);
        assert_eq!(
            call(&named("main", "lead", "current")),
            None,
            "another uuid"
        );
        live.rig
            .must(&["set-option", "-u", "-t", "=current:", "@ae_session_uuid"]);
        assert_eq!(
            call(&named("main", "lead", "current")),
            None,
            "an unset uuid"
        );
        live.rig
            .must(&["set-option", "-t", "=current:", "@ae_session_uuid", UUID]);
        assert_eq!(
            call(&named("main", "lead", "current")),
            Some("tok-1".to_owned())
        );
    }

    /// The record itself: a roster that is doubtful, does not name the actor
    /// or the slot, and a launch row that is missing, empty, doubled,
    /// oversized or damaged, name nothing. The doubtful roster keeps a valid
    /// entry and launch row beside one malformed line, so only the doubt
    /// refuses it.
    #[test]
    fn the_launch_is_not_named_from_a_record_the_roster_does_not_vouch_for() {
        let long = "x".repeat(300);
        for (tag, rows) in [
            ("no roster entry", "launch_id.main=tok-1\n".to_owned()),
            (
                "orphan launch row",
                "seat.worker.0=colead\nlaunch_id.main=tok-1\n".to_owned(),
            ),
            (
                "other agent",
                "seat.main=other\nlaunch_id.main=tok-1\n".to_owned(),
            ),
            (
                "doubtful roster",
                "seat.main=lead\nlaunch_id.main=tok-1\nnot a row\n".to_owned(),
            ),
            ("missing", "seat.main=lead\n".to_owned()),
            ("empty", "seat.main=lead\nlaunch_id.main=\n".to_owned()),
            (
                "doubled",
                "seat.main=lead\nlaunch_id.main=a\nlaunch_id.main=b\n".to_owned(),
            ),
            (
                "oversized",
                format!("seat.main=lead\nlaunch_id.main={long}\n"),
            ),
            (
                "damaged",
                "seat.main=lead\nlaunch_id.main=tok\u{fffd}\n".to_owned(),
            ),
            (
                "other slot",
                "seat.main=lead\nseat.worker.0=colead\nlaunch_id.worker.0=tok-2\n".to_owned(),
            ),
        ] {
            let broken = seat(&format!("state-launch-{}", tag.replace(' ', "-")), &rows);
            let said = caller_launch_in(
                &broken.dir,
                &named("main", "lead", "current"),
                (&broken.rig.server, &broken.rig.pane),
            );
            assert_eq!(said, None, "{tag}");
        }
    }

    #[test]
    fn an_unidentified_caller_is_refused_and_nothing_is_touched() {
        let dir = scratch("noid");
        let decl = Declaration {
            value: "working".to_owned(),
            reason: String::new(),
            on: None,
            until_secs: None,
        };
        let result = declare(&dir, &Viewer::default(), &decl, Timestamp::now());
        assert!(matches!(result, Err(Failure::NoIdentity)));
        assert!(
            std::fs::read_dir(&dir).unwrap().next().is_none(),
            "no lock, no container"
        );
    }

    #[test]
    fn a_spawned_seat_cannot_declare_waiting_user_and_nothing_is_touched() {
        let dir = scratch("spawned-waiting-user");
        let decl = Declaration {
            value: "waiting-user".to_owned(),
            reason: "x".repeat(REASON_MIN),
            on: None,
            until_secs: None,
        };
        let failure = declare(&dir, &spawned(), &decl, Timestamp::now())
            .expect_err("a spawned seat has no human question to own");
        assert!(matches!(failure, Failure::SpawnedWaitingUser));
        assert_eq!(
            failure.message(),
            format!("{SPAWNED_WAITING_USER}\n{USAGE}"),
            "the exact refusal, then the usage block"
        );
        assert!(
            std::fs::read_dir(&dir).unwrap().next().is_none(),
            "no lock, no container: the refusal precedes every write"
        );
    }

    #[test]
    fn only_waiting_user_is_refused_for_a_spawned_seat() {
        for value in ["working", "waiting-agent", "blocked", "done"] {
            let dir = scratch(&format!("spawned-{value}"));
            let decl = Declaration {
                value: value.to_owned(),
                reason: "x".repeat(REASON_MIN),
                on: None,
                until_secs: None,
            };
            declare(&dir, &spawned(), &decl, Timestamp::now())
                .expect("a spawned seat keeps every state but waiting-user");
            let container = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
            assert!(
                container.contains(&format!("\"ref\":\"{value}\"")),
                "{value}: {container}"
            );
        }
    }

    #[test]
    fn waiting_user_stays_open_to_main_and_worker_seats() {
        for (viewer, tag) in [(lead(), "main"), (worker(), "worker")] {
            let dir = scratch(&format!("accepted-{tag}"));
            let decl = Declaration {
                value: "waiting-user".to_owned(),
                reason: "x".repeat(REASON_MIN),
                on: None,
                until_secs: None,
            };
            let line = declare(&dir, &viewer, &decl, Timestamp::now())
                .expect("only spawned.<n> is refused");
            assert!(line.starts_with("Marked "), "{line}");
            let container = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
            assert!(
                container.contains("\"ref\":\"waiting-user\""),
                "{container}"
            );
        }
    }

    #[test]
    fn the_spawned_slot_grammar_is_exactly_the_roster_s_spawned_seats() {
        assert!(is_spawned_slot("spawned.0"));
        assert!(is_spawned_slot("spawned.12"));
        for other in [
            "main",
            "worker.0",
            "spawned.",
            "spawned.x",
            "spawned.0x",
            "@elsewhere:spawned.1",
            "",
        ] {
            assert!(!is_spawned_slot(other), "{other:?}");
        }
    }

    /// `working --until` names its bound on success and on read; a plain
    /// declaration keeps the old lines byte for byte, and a later plain one
    /// drops the bound from the read.
    #[test]
    fn a_bounded_declaration_names_its_clock_and_read_names_its_deadline() {
        let dir = scratch("until");
        let at = Timestamp::parse("2026-08-26T12:00:00Z").unwrap();
        let bounded = Declaration {
            value: "working".to_owned(),
            reason: "hp gate; log .local/x/gate.log".to_owned(),
            on: None,
            until_secs: Some(5_400),
        };
        let line = declare(&dir, &lead(), &bounded, at).unwrap();
        assert_eq!(
            line,
            "Marked cl:lead working until 13:30Z: hp gate; log .local/x/gate.log\n"
        );
        assert_eq!(
            String::from_utf8(read(&dir, &lead())).unwrap(),
            "cl:lead state: working — hp gate; log .local/x/gate.log  \
             (since 2026-08-26T12:00:00Z, quiet until 2026-08-26T13:30:00Z)\n"
        );
        let plain = Declaration {
            until_secs: None,
            ..bounded
        };
        let line = declare(&dir, &lead(), &plain, at).unwrap();
        assert_eq!(
            line,
            "Marked cl:lead working: hp gate; log .local/x/gate.log\n"
        );
        assert_eq!(
            String::from_utf8(read(&dir, &lead())).unwrap(),
            "cl:lead state: working — hp gate; log .local/x/gate.log  \
             (since 2026-08-26T12:00:00Z)\n"
        );
    }

    /// The writer arms a deadline only for `working` without `--on`: a
    /// hand-built declaration of another state, or a working one that names a
    /// wait target, writes no `quiet_until` and reports no bound.
    #[test]
    fn only_a_plain_working_declaration_writes_a_deadline() {
        let at = Timestamp::parse("2026-08-26T12:00:00Z").unwrap();
        for (value, on) in [
            ("done", None),
            ("blocked", None),
            ("working", Some("colead".to_owned())),
        ] {
            let declaration = Declaration {
                value: value.to_owned(),
                reason: "hp gate; log .local/x/gate.log".to_owned(),
                on,
                until_secs: Some(5_400),
            };
            let body = event_body(at, "cl:lead", &declaration);
            assert!(!body.contains("quiet_until"), "{value}: {body}");
            let dir = scratch(&format!("until-{value}"));
            let line = declare(&dir, &lead(), &declaration, at).unwrap();
            assert!(!line.contains(" until "), "{value}: {line}");
        }
    }

    #[test]
    fn a_seconds_unit_is_not_a_quiet_duration() {
        for text in [
            "90s", "1h30s", "1m30s", "1h30m15s", "14400", "90m5", "1h30", "", "h", "m30",
        ] {
            assert!(until_duration(text).is_err(), "{text}");
        }
        assert_eq!(until_duration("1h30m").ok(), Some(5_400));
        assert_eq!(until_duration("90m").ok(), Some(5_400));
        assert_eq!(until_duration("4h").ok(), Some(14_400));
    }

    #[test]
    fn a_declaration_appends_under_the_lock_and_reports_only_afterwards() {
        let dir = scratch("write");
        let decl = Declaration {
            value: "done".to_owned(),
            reason: "all green".to_owned(),
            on: None,
            until_secs: None,
        };
        let line = declare(&dir, &lead(), &decl, Timestamp::now()).unwrap();
        assert_eq!(line, "Marked cl:lead done: all green\n");
        let container = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        assert_eq!(container.lines().count(), 2);
        assert!(container.starts_with("{\"ts\":\""));
        assert!(
            dir.join("events.jsonl.lock").exists(),
            "the same lock file bash takes"
        );
        // A second declaration APPENDS; the first is untouched.
        let again = Declaration {
            value: "working".to_owned(),
            reason: String::new(),
            on: None,
            until_secs: None,
        };
        declare(&dir, &lead(), &again, Timestamp::now()).unwrap();
        let container = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        assert_eq!(container.lines().count(), 3);
        assert!(
            container
                .lines()
                .last()
                .unwrap()
                .contains("\"ref\":\"working\"")
        );
    }

    fn container(lines: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for line in lines {
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
        }
        out
    }

    #[test]
    fn one_reverse_scan_yields_the_newest_declaration_of_every_actor_in_roster_order() {
        let body = container(&[
            r#"{"ts":"t1","actor":"cl:lead","action":"state","ref":"blocked","summary":"old lead"}"#,
            r#"{"ts":"t2","actor":"cl:other","action":"state","ref":"working","summary":"other"}"#,
            r#"{"ts":"t3","actor":"cl:lead","action":"state","ref":"done","summary":"newest lead"}"#,
            r#"{"ts":"t4","actor":"cl:outside","action":"state","ref":"working","summary":"not on the roster"}"#,
        ]);
        let actors = vec![
            "cl:lead".to_owned(),
            "cl:nobody".to_owned(),
            "cl:other".to_owned(),
        ];
        let found = latest_for_all(&body, &actors);
        let names: Vec<&str> = found.iter().map(|(actor, _)| actor.as_str()).collect();
        assert_eq!(
            names,
            ["cl:lead", "cl:other"],
            "roster order, and an actor who never declared is simply absent"
        );
        assert_eq!(found[0].1.value, b"done");
        assert_eq!(found[0].1.reason, b"newest lead");
        assert_eq!(found[0].1.ts, b"t3");
        assert_eq!(found[1].1.value, b"working");
        assert_eq!(
            latest(&body, "cl:lead"),
            Some(found[0].1.clone()),
            "latest is the one-actor view of the same scan"
        );
        assert_eq!(latest_for_all(&body, &[]), []);
    }

    #[test]
    fn the_newest_state_or_legacy_done_of_the_actor_wins_and_other_lines_are_skipped() {
        let body = container(&[
            r#"{"ts":"t1","actor":"cl:lead","action":"state","ref":"blocked","summary":"old"}"#,
            r#"{"ts":"t2","actor":"cl:lead","action":"done","summary":"legacy"}"#,
            r#"{"ts":"t3","actor":"cl:other","action":"state","ref":"working","summary":"not mine"}"#,
            r#"{"ts":"t4","actor":"cl:lead","action":"ask","ref":"ae-1","summary":"skipped, not a stop"}"#,
            r#"not an event line, though it names "actor":"cl:lead","action":"state","ref":"done""#,
        ]);
        assert_eq!(
            latest(&body, "cl:lead"),
            Some(Latest {
                value: b"done".to_vec(),
                reason: b"legacy".to_vec(),
                ts: b"t2".to_vec()
            }),
            "the legacy done line is a done state, and it is the newest of the actor's"
        );
        assert_eq!(
            latest(&body, "cl:other").map(|found| found.value),
            Some(b"working".to_vec())
        );
        assert_eq!(latest(&body, "human"), None);
        assert_eq!(latest(b"", "cl:lead"), None);
    }

    #[test]
    fn a_torn_last_record_is_read_glued_the_way_tac_hands_it_over() {
        // `_ae_tac` does not invent a newline: the unterminated remainder lands
        // first and runs into the line before it.
        let mut body = container(&[
            r#"{"ts":"t1","actor":"cl:lead","action":"state","ref":"working","summary":"whole"}"#,
        ]);
        body.extend_from_slice(br#"{"ts":"t2","actor":"cl:lead","action":"state","ref":"done""#);
        let found = latest(&body, "cl:lead").expect("the glued line still names the actor");
        assert_eq!(found.value, b"done");
        assert_eq!(found.ts, b"t2");
        assert_eq!(
            found.reason, b"whole",
            "the summary is the glued-on previous line's"
        );
    }

    #[test]
    fn the_line_is_the_frozen_printf_with_the_fields_as_read() {
        let full = Latest {
            value: b"blocked".to_vec(),
            reason: b"on the lock".to_vec(),
            ts: b"2026-08-27T08:00:00Z".to_vec(),
        };
        assert_eq!(
            read_line("cl:lead", Some(&full)),
            "cl:lead state: blocked — on the lock  (since 2026-08-27T08:00:00Z)\n".as_bytes()
        );
        assert_eq!(
            read_line("@other:cl:lead", None),
            b"@other:cl:lead state: (none declared)\n"
        );
    }

    #[test]
    fn read_asks_for_the_pane_or_for_human_and_treats_no_container_as_none() {
        let dir = PathBuf::from(format!("/tmp/ae-state-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            read(&dir, &Viewer::default()),
            b"human state: (none declared)\n"
        );
        std::fs::write(
            dir.join("events.jsonl"),
            container(&[
                r#"{"ts":"t1","actor":"human","action":"state","ref":"working"}"#,
                r#"{"ts":"t2","actor":"cl:lead","action":"state","ref":"done","summary":"shipped"}"#,
            ]),
        )
        .unwrap();
        assert_eq!(
            read(&dir, &Viewer::default()),
            b"human state: working  (since t1)\n",
            "a reason-less declaration keeps its timestamp where it belongs"
        );
        assert_eq!(
            read(&dir, &lead()),
            "cl:lead state: done — shipped  (since t2)\n".as_bytes()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
