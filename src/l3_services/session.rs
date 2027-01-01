//! Reading a session directory: the meta rows, the event stream, and the digest
//! entry they produce.
//!
//! Read-only. Nothing here creates, writes or touches a file.
//!
//! Liveness, branch and watchdog verdicts are not session-directory facts, so
//! they arrive from the caller in [`SessionRuntime`] rather than being guessed.
//!
//! An event carrying a routing key whose session is stale — after a rename —
//! stays unassociated rather than being matched by display name.

use std::fs;
use std::io;
use std::path::Path;

use crate::attention::Reason;
use crate::digest::{
    AgentEntry, Declaration, FactState, ObservedAttention, ObservedAttentionRecord,
    RenderKnowledge, SessionEntry, Status,
};
use crate::events::{
    AlertMeaning, Cursor, Drain, Event, EventLog, RefMeaning, SessionKey, SkippedLine,
};
use crate::meta::{Anomaly, Meta};
use crate::requests::ledger::speaks_for_target;
pub(crate) use crate::requests::ledger::{open_requests, request_closures, retired};
use crate::time::Timestamp;
use crate::watchdog::{
    DEFAULT_IDLE_NUDGE_SECS, waiting_agent_escalated_at, waiting_agent_escalated_for,
};

pub mod chatasks;
pub mod trimhold;

/// The `unanswered` threshold when nothing tunes it.
pub const DEFAULT_UNANSWERED_SECS: i64 = 1800;

/// An `ask` / `review` whose target has not replied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRequest {
    /// The request id.
    pub id: String,
    /// Which of the two actions opened it.
    pub action: String,
    /// Who asked.
    pub actor: String,
    /// Who was asked, as the event named them.
    pub target: Option<String>,
    /// When it was sent.
    pub sent_at: Timestamp,
    /// When its target ACCEPTED it — the first `accept` its target recorded
    /// after this opening. Still open (a reply is owed); no longer unanswered.
    pub accepted_at: Option<Timestamp>,
}

impl PendingRequest {
    /// How long this request has been waiting, as of `now`.
    #[must_use]
    pub const fn age_secs(&self, now: Timestamp) -> i64 {
        self.sent_at.seconds_until(now)
    }
}

/// What one seat is still owed by somebody else — the facts that make a quiet
/// seat something other than idle.
///
/// A seat that SENT a request nobody has answered, or that SPAWNED an agent
/// still holding a seat here, is not idle: it is the thing everyone else is
/// waiting on. `working` still does not quiet the watchdog, because a wedged
/// seat must still be caught; this reading only DEFERS the nudge and the idle
/// clock's re-arming, and it is built from facts ae already owns — the pending
/// request sensor and the spawn/retire ledger. It reads no store of its own.
///
/// Requests RECEIVED are deliberately absent: answering one is the seat's own
/// job, and a seat sitting on its inbox is exactly the seat a nudge is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OwnWork {
    /// Requests this seat SENT that no reply or withdrawal has closed.
    pub requests: usize,
    /// Agents this seat SPAWNED that still hold a seat in this session.
    pub spawns: usize,
    /// When the oldest of those two started, epoch seconds.
    pub oldest_epoch: Option<i64>,
    /// Live spawns declaring done and their oldest declaration, for display only.
    pub done: Option<(usize, i64)>,
}

impl OwnWork {
    /// Whether anything at all is outstanding — THE predicate.
    #[must_use]
    pub const fn outstanding(self) -> bool {
        self.requests > 0 || self.spawns > 0
    }

    /// How long the oldest outstanding item has been waiting, as of `now_epoch`.
    ///
    /// Nothing outstanding is zero, not a huge number: the callers compare this
    /// against a ceiling and an absent item must never trip one.
    #[must_use]
    pub fn oldest_secs(self, now_epoch: i64) -> u64 {
        self.oldest_epoch.map_or(0, |at| {
            u64::try_from(now_epoch.saturating_sub(at)).unwrap_or(0)
        })
    }

    /// The human-readable WHY, or `None` when nothing is outstanding.
    ///
    /// ```
    /// use ae::session::OwnWork;
    ///
    /// let work = OwnWork { requests: 2, spawns: 1, ..OwnWork::default() };
    /// assert_eq!(work.reason(0).as_deref(), Some("waiting on 2 requests, 1 spawn"));
    /// assert_eq!(OwnWork::default().reason(0), None);
    /// ```
    #[must_use]
    pub fn reason(self, now: i64) -> Option<String> {
        if !self.outstanding() {
            return None;
        }
        let mut parts: Vec<String> = Vec::new();
        if self.requests > 0 {
            parts.push(plural(self.requests, "request"));
        }
        let (done, oldest) = self.done.unwrap_or_default();
        let waiting = self.spawns.saturating_sub(done);
        if waiting > 0 {
            parts.push(plural(waiting, "spawn"));
        }
        let mut words = Vec::new();
        if !parts.is_empty() {
            words.push(format!("waiting on {}", parts.join(", ")));
        }
        if done > 0 {
            let age = crate::time::age(Some(now.saturating_sub(oldest)));
            words.push(format!("{done} done, not retired (oldest {age})"));
        }
        Some(words.join(" · "))
    }
}

/// `<n> <noun>`, with the plural `s` only when it is earned.
fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("{count} {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// How one seat is named in the ledger: its routing key, and the display name
/// a record that carries no key falls back to.
#[derive(Debug, Clone, Copy)]
pub struct Seat<'a> {
    /// The ae session the seat belongs to.
    pub session: &'a str,
    /// `main` / `worker.<n>` / `spawned.<n>`.
    pub slot: &'a str,
    /// The display ref — `alias:name` on a v1 roster, the bare name on v2.
    pub reference: &'a str,
}

impl<'a> Seat<'a> {
    /// The seat these three name.
    #[must_use]
    pub const fn new(session: &'a str, slot: &'a str, reference: &'a str) -> Self {
        Self {
            session,
            slot,
            reference,
        }
    }
}

/// One session's outstanding work, read once and answered per seat.
///
/// It holds the RECORDS, not a flattening of them: a display name churns with
/// a rename, so the identity a seat is matched on has to be the routing key
/// wherever the writer recorded one. [`crate::watchdog::event_is_actor`] owns
/// that rule for the whole module and this reader does not get a second copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outstanding<'a> {
    /// Every request still waiting on its target, oldest first.
    sent: Vec<&'a Event>,
    done: Vec<(&'a Event, i64)>,
    /// Every spawn still holding a seat.
    spawned: Vec<&'a Event>,
    /// The session's id, for a request pinned by it.
    id: Option<String>,
}

impl<'a> Outstanding<'a> {
    /// Read one session's ledger.
    ///
    /// `session` is the session these events belong to — the half of a routing
    /// key a `retire` record does not spell, because the session that owns a
    /// seat is the one that retires it. [`open_requests`] needs it to match a
    /// retire against the seat a request was sent to.
    ///
    /// `live` names the agents that still HOLD a seat right now: the panes this
    /// cycle proved held for the watchdog, the answered roster for `ae list`. A
    /// spawn whose agent is gone from that list is over whether or not anybody
    /// recorded the retire. It judges the SPAWN leg alone: the sent leg is
    /// closed by the ledger and never by a roster, so an absent roster entry
    /// closes no request.
    #[must_use]
    pub fn read(events: &'a [Event], session: &str, live: &[String]) -> Self {
        Self::read_in(events, SessionKey::named(session), live)
    }

    /// [`Self::read`] for a reader that knows its session's id, so a request
    /// pinned by it is judged across a rename.
    #[must_use]
    pub fn read_in(events: &'a [Event], session: SessionKey<'_>, live: &[String]) -> Self {
        Self {
            // An open assignment is the spawn leg's own worker: `spawned`
            // counts it, so `sent` does not count it a second time.
            sent: open_requests(events, session)
                .into_iter()
                .filter(|event| event.action != crate::events::ASSIGN)
                .collect(),
            spawned: live_spawns(events, live),
            done: Vec::new(),
            id: session.id.map(ToOwned::to_owned),
        }
    }

    /// Only a complete journal can distinguish a finished worker from one
    /// that resumed. Stop at this spawn even if the name and slot were reused.
    pub(crate) fn with_done(
        mut self,
        events: &[Event],
        key: SessionKey<'_>,
        live: &[(&str, &str, &str)],
    ) -> Self {
        for &spawn in &self.spawned {
            let target = spawn.target.as_deref().unwrap_or_default();
            let Some(&(slot, _, _)) = live.iter().find(|row| row.1 == target) else {
                continue;
            };
            let own = |e: &Event| crate::watchdog::event_is_actor_in(e, key, slot, target);
            let mut since = events.iter().rev().take_while(|e| !std::ptr::eq(*e, spawn));
            let latest = since.find(|e| e.declared_state().is_some() && own(e));
            if let Some(event) = latest.filter(|e| e.declared_state() == Some("done")) {
                self.done.push((spawn, event.ts.epoch()));
            }
        }
        self
    }

    /// The open spawn records: every agent a `spawn` opened, no `retire`
    /// closed, and that still holds a seat.
    ///
    /// THE one set, exposed rather than copied. [`Self::of`] counts this seat's
    /// own rows out of it, and a reader that needs the ROWS — which agents, and
    /// who opened each — takes the same set and the same owner-written
    /// predicates ([`crate::watchdog::event_is_actor`] for the opener,
    /// [`crate::watchdog::event_is_addressed_to`] for the opened) rather than
    /// re-deriving a weaker match on display names. Two readers of one set
    /// cannot disagree about what is open; two derivations would.
    #[must_use]
    pub fn spawns(&self) -> &[&'a Event] {
        &self.spawned
    }

    /// What `seat` alone is owed.
    #[must_use]
    pub fn of(&self, seat: Seat<'_>) -> OwnWork {
        let session = SessionKey {
            name: seat.session,
            id: self.id.as_deref(),
        };
        let owned = |event: &Event| {
            crate::watchdog::event_is_actor_in(event, session, seat.slot, seat.reference)
        };
        let mine = |rows: &[&'a Event]| -> Vec<i64> {
            rows.iter()
                .filter(|event| owned(event))
                .map(|event| event.ts.epoch())
                .collect()
        };
        let requests = mine(&self.sent);
        let spawns = mine(self.spawns());
        let done = self.done.iter().filter(|(spawn, _)| owned(spawn));
        let oldest = done.clone().map(|(_, at)| *at).min();
        OwnWork {
            done: oldest.map(|at| (done.count(), at)),
            requests: requests.len(),
            spawns: spawns.len(),
            oldest_epoch: requests.iter().chain(spawns.iter()).min().copied(),
        }
    }
}

/// Every agent a `spawn` opened, no `retire` closed, and that still holds a
/// seat — the RECORDS, so the spawner is matched by the same rule as an asker.
///
/// The LAST spawn/retire record for a name decides, so a name spawned, retired
/// and spawned again is open on its newest spawn. A `spawn-failed` record is
/// neither: that spawn never delivered its brief, so nobody is waiting on it.
fn live_spawns<'a>(events: &'a [Event], live: &[String]) -> Vec<&'a Event> {
    let mut open: Vec<&Event> = Vec::new();
    for event in events {
        let Some(target) = event.target.as_deref().filter(|name| !name.is_empty()) else {
            continue;
        };
        match event.action.as_str() {
            "spawn" | "retire" => {
                open.retain(|existing| existing.target.as_deref() != Some(target));
                if event.action == "spawn" {
                    open.push(event);
                }
            }
            _ => {}
        }
    }
    open.retain(|event| {
        event
            .target
            .as_deref()
            .is_some_and(|name| live.iter().any(|held| held == name))
    });
    open
}

/// What one session directory's event stream says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRead {
    /// Every event read, in stream order.
    pub events: Vec<Event>,
    /// The newest event's timestamp — the activity clock.
    pub last_active: Option<Timestamp>,
    /// Requests still waiting on their target, oldest first.
    pub pending: Vec<PendingRequest>,
    /// Where a reader would resume (generation + offset).
    pub cursor: Cursor,
    /// Lines that were not events, kept rather than dropped.
    pub skipped: Vec<SkippedLine>,
    /// Whether the read consumed the whole stream, with no unterminated tail.
    pub drained: bool,
}

impl SessionRead {
    /// Read every generation of the event log under `dir`.
    ///
    /// # Errors
    ///
    /// Returns the underlying [`io::Error`] when the log EXISTS and cannot be read,
    /// or when a cursor's history has gone (see [`EventLog::drain`]). A missing or
    /// zero-byte log is a quiet empty stream, not an error — that is the whole
    /// distinction between a session that has not spoken yet and one whose words
    /// were lost.
    pub fn open(dir: &Path) -> io::Result<Self> {
        let log = EventLog::discover(dir);
        let drain = log.drain_all(Cursor::default())?;
        Ok(Self::from_drain_named(dir, &drain))
    }

    /// [`Self::open`], with each event's real source position: the cursor just
    /// past its record, in the same order as [`Self::events`]. Opt-in, for the
    /// one reader that consumes positions.
    pub(crate) fn open_positioned(dir: &Path) -> io::Result<(Self, Vec<Cursor>)> {
        let (drain, ends) = EventLog::discover(dir).drain_all_positioned()?;
        Ok((Self::from_drain_named(dir, &drain), ends))
    }

    fn from_drain_named(dir: &Path, drain: &Drain) -> Self {
        // A session directory is named for its session, so a reader that opened
        // one knows which session's requests it is about to judge.
        let session = dir.file_name().and_then(|name| name.to_str());
        let id = crate::meta::session_id_in(dir);
        Self::from_drain_in(drain, SessionKey::new(session.unwrap_or_default(), &id))
    }

    /// Read an already-drained stream.
    ///
    /// ```
    /// use ae::events::{Cursor, Drain, Event};
    /// use ae::session::{DEFAULT_UNANSWERED_SECS, SessionRead};
    /// use ae::time::Timestamp;
    ///
    /// // An ask at 09:00 that nobody answered, read at 14:00.
    /// let ask = Event::parse_line(concat!(
    ///     r#"{"ts":"2026-05-29T09:00:00Z","actor":"lead","action":"ask","#,
    ///     r#""target":"coworker","ref":"ae-1"}"#,
    /// ))?;
    /// let read = SessionRead::from_drain(&Drain {
    ///     events: vec![ask],
    ///     cursor: Cursor::default(),
    ///     skipped: Vec::new(),
    ///     drained: true,
    /// });
    ///
    /// let now = Timestamp::parse("2026-05-29T14:00:00Z").unwrap();
    /// assert_eq!(read.unanswered(now, DEFAULT_UNANSWERED_SECS).len(), 1);
    /// # Ok::<(), ae::events::EventError>(())
    /// ```
    #[must_use]
    pub fn from_drain(drain: &Drain) -> Self {
        Self::from_drain_in(drain, SessionKey::default())
    }

    /// Read an already-drained stream, knowing which session it belongs to.
    ///
    /// `session` is what [`open_requests`] matches a `retire` against, so a
    /// caller that names its session has those requests closed and a caller
    /// that does not keeps them all. The empty name is that second caller, and
    /// it closes nothing: a routing key's session half is only ever written
    /// with a value, so an empty name matches no target at all.
    #[must_use]
    pub fn from_drain_in(drain: &Drain, session: SessionKey<'_>) -> Self {
        use crate::watchdog::{BOX_FREE, BOX_OCCUPIED, BOX_UNREADABLE, HOOK_DIFFERENCE};

        Self {
            last_active: drain
                .events
                .iter()
                .filter(|event| !crate::birth::is_family(&event.action))
                .filter(|event| {
                    event.actor != crate::watchdog::WATCHDOG_ACTOR
                        || !matches!(
                            event.action.as_str(),
                            BOX_OCCUPIED | BOX_UNREADABLE | BOX_FREE | HOOK_DIFFERENCE
                        )
                })
                .map(|event| event.ts)
                .max(),
            pending: pending_requests(&drain.events, session),
            cursor: drain.cursor,
            skipped: drain.skipped.clone(),
            drained: drain.drained,
            events: drain.events.clone(),
        }
    }

    /// The requests that have been waiting longer than `threshold_secs` and
    /// that their target has not accepted, oldest first. An accepted request
    /// stays pending — a reply is owed — but it is not unanswered, at any age.
    #[must_use]
    pub fn unanswered(&self, now: Timestamp, threshold_secs: i64) -> Vec<&PendingRequest> {
        self.pending
            .iter()
            .filter(|request| {
                request.accepted_at.is_none() && request.age_secs(now) > threshold_secs
            })
            .collect()
    }

    /// When the goal was last set.
    #[must_use]
    pub fn goal_set_at(&self) -> Option<Timestamp> {
        self.events
            .iter()
            .filter(|event| event.action == "goal")
            .map(|event| event.ts)
            .next_back()
    }

    /// The work state this agent last declared.
    #[must_use]
    pub fn declared_state_of(&self, session: &str, slot: &str, reference: &str) -> Option<&str> {
        latest_declaration_in(&self.events, session, slot, reference)
            .and_then(Event::declared_state)
    }

    /// The watchdog's standing verdict on this agent, or `None`.
    #[must_use]
    pub fn alert_reason_of(&self, session: &str, slot: &str, reference: &str) -> Option<Reason> {
        alert_reason_in(&self.events, session, slot, reference)
    }

    /// Standing watchdog verdict, ignoring alerts older than this launch.
    #[must_use]
    pub fn alert_reason_of_since(
        &self,
        session: &str,
        slot: &str,
        reference: &str,
        started_epoch: Option<i64>,
    ) -> Option<Reason> {
        alert_reason_since_in(&self.events, session, slot, reference, started_epoch)
    }

    /// Whether this read lost anything.
    #[must_use]
    pub fn lost_records(&self) -> bool {
        !self.skipped.is_empty()
    }
}

/// What one agent's RUNTIME says — facts no session directory holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRuntime {
    /// Valid pane id, only when the pane listing uniquely proves this slot.
    pub pane_id: Option<String>,
    /// The slot this describes — `main` / `worker.<n>` / `spawned.<n>`.
    pub slot: String,
    /// Whether the agent's pane is alive, three-valued.
    pub alive: Option<bool>,
    /// The watchdog's typed reason for this agent, if any.
    pub alert: Option<Reason>,
    /// Positive harness-frame observation from the watchdog-owned pane fact.
    pub observed: crate::harness_state::HarnessState,
}

/// What a session's RUNTIME says — the facts tmux and git own rather than the
/// session directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRuntime {
    /// Running or stopped.
    pub status: Status,
    /// The live git branch.
    pub branch: Option<String>,
    /// One entry per slot the runtime knows about.
    pub agents: Vec<AgentRuntime>,
}

impl SessionRuntime {
    /// A runtime that knows only whether the session is running.
    #[must_use]
    pub fn new(status: Status) -> Self {
        Self {
            status,
            branch: None,
            agents: Vec::new(),
        }
    }

    fn agent(&self, slot: &str) -> Option<&AgentRuntime> {
        self.agents.iter().find(|agent| agent.slot == slot)
    }
}

/// Whether `event`'s actor is the agent at `slot` / `reference` in `session`.
///
/// The rule itself lives at [`crate::watchdog::event_is_actor`] — ONE routing
/// owner for the daemon and every reader, so a rename-back history cannot make
/// one selection routing-aware and the other display-only.
///
/// The newest declaration since the last retirement of this name or slot,
/// even if later activity ended the quiet state.
#[must_use]
pub fn latest_declaration_in<'a>(
    events: &'a [Event],
    session: &str,
    slot: &str,
    reference: &str,
) -> Option<&'a Event> {
    let events = crate::watchdog::since_retirement(events, slot, reference);
    events.iter().rev().find(|event| {
        crate::watchdog::event_is_actor(event, session, slot, reference)
            && event.declared_state().is_some()
    })
}

/// The alert the durable log still shows for one agent, or `None`.
#[must_use]
pub fn alert_reason_in(
    events: &[Event],
    session: &str,
    slot: &str,
    reference: &str,
) -> Option<Reason> {
    alert_reason_since_in(events, session, slot, reference, None)
}

/// The declaration a seat's entry reads, and whether it is CURRENT: the newest
/// relevant event when it is the seat's own current declaration, else the
/// latest declaration, which still feeds the raw state cell.
pub(crate) fn declaration_of<'a>(
    events: &'a [Event],
    session: &str,
    slot: &str,
    reference: &str,
) -> Option<(&'a Event, bool)> {
    crate::watchdog::latest_relevant_event(events, session, slot, reference)
        // The ownership VERDICT travels with the record; this filter consumes
        // it and never re-derives identity by display.
        .filter(crate::watchdog::declaration_current)
        .map(|relevant| (relevant.event, true))
        .or_else(|| {
            latest_declaration_in(events, session, slot, reference).map(|event| (event, false))
        })
}

/// The durable verdict after the latest launch boundary, when one is known.
fn alert_reason_since_in(
    events: &[Event],
    session: &str,
    slot: &str,
    reference: &str,
    started_epoch: Option<i64>,
) -> Option<Reason> {
    alert_record_since_in(events, session, slot, reference, started_epoch).map(|(_, reason)| reason)
}

/// [`alert_reason_since_in`] with the position in `events` of the record that
/// raised it: the one fold both answers come from.
pub(crate) fn alert_record_since_in(
    events: &[Event],
    session: &str,
    slot: &str,
    reference: &str,
    started_epoch: Option<i64>,
) -> Option<(usize, Reason)> {
    alerts_since_in(events, session, slot, reference, started_epoch).winner()
}

/// Whether the seat's ONE unreachable failure is what its alert fold reads.
#[cfg(test)]
pub(crate) fn unreachable_standing(
    events: &[Event],
    session: &str,
    slot: &str,
    reference: &str,
    started_epoch: Option<i64>,
) -> bool {
    alerts_since_in(events, session, slot, reference, started_epoch).unreachable()
}

/// What the ONE alert fold reads for one agent since `started_epoch`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Alerts {
    /// The newest record that settles the agent, while it raises.
    pub(crate) newest: Option<(usize, Reason)>,
    /// The ONE unreachable failure standing under it. Only the seat's own
    /// record, a delivery that landed or the watchdog's reachable-again clear
    /// ends it: a prompt's naming or its clear does not.
    pub(crate) failure: Option<usize>,
    /// A prompt's naming stands that no clear has followed.
    pub(crate) named: bool,
}

impl Alerts {
    /// A newer question takes the foreground while delivery still fails.
    pub(crate) fn winner(self) -> Option<(usize, Reason)> {
        match (self.newest, self.failure) {
            (Some((at, Reason::Dead)), _) => Some((at, Reason::Dead)),
            (Some((at, reason)), Some(failed)) if at > failed && reason.needs_you() => self.newest,
            (_, Some(at)) => Some((at, Reason::Stale)),
            (newest, None) => newest,
        }
    }

    /// A question changes the display, but only recovery ends the failure.
    pub(crate) fn unreachable(self) -> bool {
        self.failure.is_some() && !matches!(self.newest, Some((_, Reason::Dead)))
    }
}

/// The ONE alert fold over `events` for the agent at `slot` / `reference`.
pub(crate) fn alerts_since_in(
    events: &[Event],
    session: &str,
    slot: &str,
    reference: &str,
    started_epoch: Option<i64>,
) -> Alerts {
    let mut alerts = Alerts::default();
    for (at, event) in events.iter().enumerate() {
        // The seat-level unreachable row (F9) is its own fold
        // (`watchdog::reach_stand`): it never raises, clears or names here.
        if crate::watchdog::reach_head(event) {
            continue;
        }
        if crate::events::landed(event)
            && crate::watchdog::event_is_addressed_to(event, session, slot, reference)
        {
            alerts.newest = alerts.newest.filter(|(n, _)| Some(*n) != alerts.failure);
            alerts.failure = None;
        }
        match decisive_verdict(event, session, slot, reference) {
            Some(Verdict::Raised(_))
                if started_epoch.is_some_and(|started| event.ts.epoch() < started) => {}
            Some(Verdict::Raised(reason)) => {
                alerts.newest = Some((at, reason));
                if crate::events::unreachable_word(event) {
                    alerts.failure = Some(at);
                }
                alerts.named |= event.action == "human-prompt";
            }
            Some(Verdict::Clear) => {
                let own = crate::watchdog::event_is_actor(event, session, slot, reference);
                alerts.newest = None;
                if own || crate::events::unreachable_word(event) {
                    alerts.failure = None;
                }
                alerts.named &= event.action != "human-prompt-cleared";
            }
            None => {}
        }
    }
    alerts
}

/// Choose among the observed inputs alone. LIVE leads with this winner even
/// when the combined list reason ranks a declaration higher. Brief needs use
/// that combined reason to choose the source of the detail and age. A standing
/// seat-level unreachable row (F9, `reach`) is one `blocked` journal candidate.
fn observed_attention(
    runtime: Option<Reason>,
    events: Option<&[Event]>,
    alerts: Alerts,
    lead: bool,
    login: Option<crate::watchdog::login::Standing<'_>>,
    reach: Option<usize>,
    dialog: Option<(&crate::dialog::Episode, &Event)>,
) -> Option<ObservedAttention> {
    // A standing F9 row claims the human: it ranks as the needs-you projection
    // does, so it beats a `stale` reading and keeps every higher reason.
    let claims = |reason: &Reason| (reach.is_none() && dialog.is_none()) || reason.needs_you();
    // An open episode survives an unrelated unreadable row, as it does in
    // the brief. Other observations still require a complete journal.
    let journal = events
        .and_then(|events| {
            let (at, reason) = alerts
                .winner()
                .into_iter()
                .chain(login.map(|login| (login.at, Reason::Blocked)))
                .chain(reach.map(|at| (at, Reason::Blocked)))
                .filter(|(_, reason)| claims(reason))
                .max_by_key(|&(at, reason)| (reason, at))?;
            Some((reason, at, events.get(at)?))
        })
        .into_iter()
        .chain(dialog.map(|(open, event)| (Reason::Blocked, open.at, event)))
        .max_by_key(|&(reason, at, _)| (reason, at));
    // On partial records, only the runtime's positive proof of death is exact.
    let runtime = runtime.filter(|reason| events.is_some() || reason.is_severity_maximum());
    let reason = Reason::rollup(
        runtime
            .into_iter()
            .chain(journal.map(|(reason, _, _)| reason))
            .filter(claims),
    )?;
    let record = journal
        .filter(|(record_reason, _, _)| *record_reason == reason)
        .map(|(_, at, event)| ObservedAttentionRecord {
            action: event.action.clone(),
            summary: match dialog {
                Some((open, _)) if open.at == at => dialog_words(&open.pane),
                _ => event.summary.clone().unwrap_or_default(),
            },
            at: event.ts,
            seat_unreachable: reach == Some(at),
            unreachable_lead: lead && alerts.failure == Some(at),
        });
    Some(ObservedAttention { reason, record })
}

/// An unreadable screen proves neither the cause nor the keys to press.
pub(crate) fn dialog_words(pane: &str) -> String {
    format!("may wait at a question on its screen; look at the pane {pane}")
}

/// The position of the seat's standing seat-level unreachable row (F9), read
/// against the launch id `meta` records for `slot` now.
pub(crate) fn reach_record(
    events: &[Event],
    key: SessionKey<'_>,
    slot: &str,
    reference: &str,
    meta: &Meta,
) -> Option<usize> {
    crate::watchdog::reach_stand(events, key, slot, reference, meta.launch_id(slot))
}

/// What one record settles for one agent, when it settles anything at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// The watchdog says this agent needs a human, for this reason.
    Raised(Reason),
    /// Nothing stands any more — a watchdog retraction, or the agent's own
    /// activity proving it is back.
    Clear,
}

/// What `event` settles for the agent at `slot` / `reference` in `session`.
fn decisive_verdict(event: &Event, session: &str, slot: &str, reference: &str) -> Option<Verdict> {
    let own = crate::watchdog::event_is_actor(event, session, slot, reference);
    if !own && !crate::watchdog::event_is_addressed_to(event, session, slot, reference) {
        return None;
    }
    match event.alert_meaning() {
        AlertMeaning::Raised(reason) => Some(Verdict::Raised(reason)),
        AlertMeaning::Cleared => Some(Verdict::Clear),
        // The agent's OWN activity is recovery; an inbound record decides nothing.
        AlertMeaning::Undefined if own => Some(Verdict::Clear),
        AlertMeaning::Undefined => None,
    }
}

/// The digest entry for the session directory at `dir`.
#[must_use]
pub fn entry_for(
    dir: &Path,
    name: &str,
    runtime: &SessionRuntime,
    now: Timestamp,
    unanswered_secs: i64,
) -> SessionEntry {
    entry_from(
        &RecordSnapshot::read(dir),
        name,
        runtime,
        now,
        unanswered_secs,
    )
}

/// What happened when phase 1 tried to read a candidate's `meta`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetaRead {
    /// Read and parsed.
    Parsed,
    /// No `meta` in the state directory.
    #[default]
    Absent,
    /// A `meta` that exists and would not read.
    Unreadable,
}

/// Read one session's meta through the crate's single meta-open door.
///
/// # Errors
///
/// Returns the underlying I/O error, including an absent meta file.
pub fn read_meta(dir: &Path) -> io::Result<Meta> {
    Meta::read(dir)
}

/// Everything one session directory said, read ONCE.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecordSnapshot {
    /// The parsed `meta`, when it could be read.
    pub meta: Option<Meta>,
    /// WHY there is or is not a `meta` above — the outcome of the very read that
    /// produced it.
    pub meta_read: MetaRead,
    /// The event stream, when it could be read.
    pub events: Option<SessionRead>,
    /// Legacy creation time from the main-seat start marker, when present.
    pub legacy_created_epoch: Option<i64>,
}

impl RecordSnapshot {
    /// Read both halves of the record at `dir`.
    #[must_use]
    pub fn read(dir: &Path) -> Self {
        Self::read_with(dir, || SessionRead::open(dir))
    }

    /// For list, next and brief only. Observe the same bytes whose verdicts
    /// produce the snapshot. Other commands keep the ordinary quiet read.
    pub(crate) fn read_noted(dir: &Path, warnings: &mut Vec<String>) -> Self {
        let files = crate::store::open(dir);
        let parsed = crate::meta::read_bytes(dir).and_then(|bytes| {
            let (meta, damage) = crate::meta::diagnosed(&bytes);
            warnings.extend(damage.warning(&files.meta_path(), meta.is_none()));
            meta.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
        });
        Self::from_reads(dir, parsed, || {
            let log = EventLog::discover(dir);
            let drain = log.drain_observed(Cursor::default(), |bytes, drain| {
                warnings.extend(
                    crate::damage::journal(bytes, drain).warning(&files.events_path(), true),
                );
            })?;
            Ok(SessionRead::from_drain_named(dir, &drain))
        })
    }

    /// [`Self::read`] with the event stream from `events`, in the same order.
    pub(crate) fn read_with(dir: &Path, events: impl FnOnce() -> io::Result<SessionRead>) -> Self {
        Self::from_reads(dir, read_meta(dir), events)
    }

    fn from_reads(
        dir: &Path,
        parsed: io::Result<Meta>,
        events: impl FnOnce() -> io::Result<SessionRead>,
    ) -> Self {
        let (meta, meta_read) = match parsed {
            Ok(meta) => (Some(meta), MetaRead::Parsed),
            // The ONE place absent and unreadable are told apart, from the error the
            // read itself returned.
            Err(error) if error.kind() == io::ErrorKind::NotFound => (None, MetaRead::Absent),
            Err(_) => (None, MetaRead::Unreadable),
        };
        Self {
            meta,
            meta_read,
            events: events().ok(),
            legacy_created_epoch: legacy_created_epoch(dir),
        }
    }

    /// Read the meta half only, NEVER opening the event journal.
    ///
    /// The journal is the most expensive file a session owns — a long-lived
    /// session's `events.jsonl` outgrows every other byte of its state — and a
    /// stopped picker row needs none of it: name, goal and branch are all meta
    /// facts. `events` is therefore ALWAYS `None` here, which for this snapshot
    /// means "not read", never damage. A consumer that needs any
    /// journal-derived fact (`last_active`, `goal_set_epoch`, attention,
    /// agent states) must use [`Self::read`] instead.
    #[must_use]
    pub fn read_meta_only(dir: &Path) -> Self {
        let (meta, meta_read) = match read_meta(dir) {
            Ok(meta) => (Some(meta), MetaRead::Parsed),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (None, MetaRead::Absent),
            Err(_) => (None, MetaRead::Unreadable),
        };
        Self {
            meta,
            meta_read,
            events: None,
            legacy_created_epoch: legacy_created_epoch(dir),
        }
    }
}

/// The goal and branch a STOPPED picker row draws, from a meta-only snapshot.
///
/// Meta facts only, by construction: the branch falls back to the recorded
/// work directory's own git files exactly as [`entry_from`] reads it, and a
/// snapshot without a meta yields two empty strings rather than a guess.
#[must_use]
pub fn stopped_display(snapshot: &RecordSnapshot) -> (String, String) {
    match &snapshot.meta {
        Some(meta) => (
            meta.goal().unwrap_or_default().to_owned(),
            meta.work_dir()
                .and_then(|dir| branch_at(Path::new(dir)))
                .unwrap_or_default(),
        ),
        None => (String::new(), String::new()),
    }
}

/// One marker's mtime as epoch seconds, for the legacy creation fallback.
pub(crate) fn legacy_created_epoch(dir: &Path) -> Option<i64> {
    let path = crate::run::started_marker(dir, "main");
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: legacy session creation time is the mtime of launch.main.started"
    )]
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?;
    let since_epoch = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(i64::try_from(since_epoch.as_secs()).unwrap_or(i64::MAX))
}

/// The branch checked out in the work tree at `dir`, read from git's own files.
#[allow(
    clippy::disallowed_methods,
    reason = "a door: the git branch read — `HEAD` and the worktree `.git` pointer, \
              under a work tree ae already records. Registered in the criterion-3 \
              read-site inventory rather than routed around it. Bounded: two reads of \
              named files under a known directory, no enumeration, and every failure \
              is `None` so a listing never fails on it."
)]
fn branch_at(dir: &Path) -> Option<String> {
    let dot_git = dir.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let pointer = fs::read_to_string(&dot_git).ok()?;
        let target = pointer.trim().strip_prefix("gitdir:")?.trim();
        let target = Path::new(target);
        if target.is_absolute() {
            target.to_path_buf()
        } else {
            dir.join(target)
        }
    };
    let raw = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    // Framing is validated on the RAW bytes, before any normalisation: the
    // previous shape trimmed first and then counted lines, so a leading blank
    // line and a doubled trailing one both normalised to one line and were
    // ACCEPTED.
    let head = raw.strip_suffix('\n').unwrap_or(&raw);
    if head.chars().any(char::is_control) {
        return None;
    }
    let head = head.trim_matches(' ');
    if let Some(reference) = head.strip_prefix("ref:") {
        // `refs/heads/feature/x` keeps its slashes; only the prefix goes.
        let reference = reference.trim();
        let branch = reference.strip_prefix("refs/heads/").unwrap_or(reference);
        safe_branch(branch).map(ToOwned::to_owned)
    } else if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) {
        // Detached.
        Some(head.chars().take(7).collect())
    } else {
        None
    }
}

/// `branch` if it is a safe ref name to render, otherwise `None`.
fn safe_branch(branch: &str) -> Option<&str> {
    if branch.is_empty() || branch.len() > 255 {
        return None;
    }
    // Printable ASCII, excluding space and the bytes git forbids in a ref name.
    let permitted =
        |c: char| c.is_ascii_graphic() && !matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\');
    if !branch.chars().all(permitted) {
        return None;
    }
    // git's structural rules, plus what matters for a path-shaped value
    // reaching a terminal: no empty segment, no `..` to climb, no leading `-`
    // to read as a flag, no `@{` reflog syntax.
    if branch.contains("@{")
        // git's rule is that a ref may not END in the literal `.lock`,
        // case-sensitively.
        || branch.as_bytes().ends_with(b".lock")
        || branch.ends_with('.')
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.contains("//")
        || branch.contains("..")
        || branch.starts_with('-')
    {
        return None;
    }
    Some(branch)
}

/// Whether a session records a shape or a core this ae is not.
///
/// Both halves are compared against THIS process: the version the chain PLACES
/// the meta at, and `ae_core_version` against the version this binary is. A
/// session ae cannot place at all — neither `meta_version` nor `schema=2` — is
/// behind by definition. A session that records no core version at all says
/// nothing, so that half stays silent rather than guessing.
///
/// The VERSION, never the `ae_core` path — see `meta.rs`'s `CORE_KEY`: a path
/// comparison marked every session on macOS, where `/tmp` and `/private/tmp`
/// name one directory.
pub(crate) fn is_behind(meta: &crate::meta::Meta) -> bool {
    // PLACED by the chain's own rule, so the marker and the chain give one
    // answer: a meta with no version row but `schema=2` is the pre-chain v2
    // shape, which is current, not old.
    if crate::migrate::placed(meta.meta_version(), meta.schema()) != Some(crate::migrate::CURRENT) {
        return true;
    }
    meta.ae_core_version()
        .is_some_and(|recorded| recorded != crate::shape::VERSION)
}

/// The digest entry for a record already read.
#[must_use]
pub fn entry_from(
    snapshot: &RecordSnapshot,
    name: &str,
    runtime: &SessionRuntime,
    now: Timestamp,
    unanswered_secs: i64,
) -> SessionEntry {
    let mut entry = SessionEntry::new(name, runtime.status);
    entry.branch.clone_from(&runtime.branch);
    let meta = snapshot.meta.as_ref();

    // The ONE cadence resolver, over the pin's raw inputs: `Some` for an
    // absent row (the documented default) or a usable pin, `None` for a row
    // that exists and cannot be used. `None` FAILS CLOSED below — no
    // `waiting-agent` ceiling is claimed, and the gap is named on the card.
    let idle_nudge_secs = snapshot
        .meta
        .as_ref()
        .map_or(Some(DEFAULT_IDLE_NUDGE_SECS), |meta| {
            let (recorded, doubled) = meta.idle_nudge_pin();
            crate::meta::resolve_idle_nudge_secs(recorded, doubled, DEFAULT_IDLE_NUDGE_SECS)
        });
    let done_confirmations = meta.map_or(crate::watchdog::DEFAULT_DONE_CONFIRMATIONS, |meta| {
        let (raw, doubled) = meta.done_confirmations_pin();
        crate::meta::resolve_done_confirmations(
            raw,
            doubled,
            crate::watchdog::DEFAULT_DONE_CONFIRMATIONS,
        )
        .0
    });

    // The one raw-record producer: it attaches the values and the provenance that
    // decides whether every serializer may publish them.
    if let Some(meta) = meta {
        entry.mode = meta.mode().map(ToOwned::to_owned);
        entry.origin = meta.origin().map(ToOwned::to_owned);
        entry.work_dir = meta.work_dir().map(ToOwned::to_owned);
        entry.goal = meta.goal().map(ToOwned::to_owned);
        entry.session_uuid = meta.session_id().map(ToOwned::to_owned);
        entry.ae_version = meta.ae_version().map(ToOwned::to_owned);
        entry.behind = is_behind(meta);
        entry.created_epoch = meta.created_epoch().or(snapshot.legacy_created_epoch);
        entry.started_epoch = meta.started_epoch().or_else(|| meta.latest_launch_epoch());
        // A runtime observation wins when one exists; otherwise read the work tree.
        if entry.branch.is_none() {
            entry.branch = meta.work_dir().and_then(|dir| branch_at(Path::new(dir)));
        }
    }

    let read = snapshot.events.as_ref();
    if let Some(read) = read {
        entry.last_active_epoch = read.last_active.map(Timestamp::epoch);
        entry.answer_epoch = read
            .events
            .iter()
            .filter(|event| {
                event.action == crate::reply::ACTION
                    && event
                        .target
                        .as_deref()
                        .is_some_and(crate::tracked::is_human_sink)
            })
            .map(|event| event.ts.epoch())
            .max();
        entry.goal_set_epoch = read.goal_set_at().map(Timestamp::epoch);
    }

    if let Some(meta) = meta {
        entry.main_agent = meta
            .roster()
            .iter()
            .find(|seat| seat.slot == "main")
            .map(|seat| seat.name.clone());
        (entry.agents, entry.wait_end) = agent_entries(
            meta,
            read,
            runtime,
            name,
            entry.started_epoch,
            now,
            idle_nudge_secs,
            done_confirmations,
        );
        entry.set_established_runtime_dead_agents(established_runtime_dead_agents(meta, runtime));
    }
    // The MAX across agent reasons. Request debt is not a reason: it is
    // counted beside the marker, and only from a complete journal read.
    entry.attention = Reason::rollup(entry.agents.iter().filter_map(|agent| agent.reason));
    if let Some(read) = read.filter(|_| events_complete(snapshot)) {
        let unanswered = read.unanswered(now, unanswered_secs);
        entry.unanswered = Some(unanswered.len());
        entry.unanswered_oldest_epoch = unanswered
            .iter()
            .map(|request| request.sent_at.epoch())
            .min();
    }
    entry.degraded =
        meta.is_none_or(|meta| anomalies_degrade(meta.anomalies())) || !events_complete(snapshot);
    // FAIL CLOSED, and NAME the gap: an unusable `idle_nudge_secs` pin
    // withholds every `waiting-agent` escalation (the resolver answered
    // `None`, so no ceiling is claimed anywhere). A card that silently never
    // escalates a declared wait would hide a fact it owes the human, so the
    // entry is marked degraded — the same channel a damaged record uses —
    // rather than substituting the default cadence nobody declared.
    if idle_nudge_secs.is_none()
        && entry
            .agents
            .iter()
            .any(|agent| agent.state.as_deref() == Some("waiting-agent"))
    {
        entry.degraded = true;
    }
    entry.set_render_knowledge(render_knowledge(snapshot));
    entry
}

/// The runtime-origin `Dead` facts this snapshot may retain under ledger loss.
fn established_runtime_dead_agents(meta: &Meta, runtime: &SessionRuntime) -> Vec<String> {
    meta.roster()
        .iter()
        .filter_map(|slot| {
            runtime
                .agent(&slot.slot)
                .filter(|agent| agent.alert.is_some_and(Reason::is_severity_maximum))
                .map(|_| slot.reference())
        })
        .collect()
}

/// Map one raw-record snapshot to the source knowledge each rendered member
/// needs.
fn render_knowledge(snapshot: &RecordSnapshot) -> RenderKnowledge {
    let meta = snapshot.meta.as_ref();
    RenderKnowledge {
        mode: FactState::from_complete(
            meta.is_some_and(|meta| meta_member_complete(meta, "mode", meta.mode().is_some())),
        ),
        origin: FactState::from_complete(
            meta.is_some_and(|meta| meta_member_complete(meta, "origin", meta.origin().is_some())),
        ),
        work_dir: FactState::from_complete(
            meta.is_some_and(|meta| {
                meta_member_complete(meta, "work_dir", meta.work_dir().is_some())
            }),
        ),
        goal: FactState::from_complete(
            meta.is_some_and(|meta| meta_member_complete(meta, "goal", meta.goal().is_some())),
        ),
        events: FactState::from_complete(events_complete(snapshot)),
        roster: FactState::from_complete(meta.is_some_and(roster_complete)),
    }
}

/// Whether the complete event stream was available to every event-derived fact.
fn events_complete(snapshot: &RecordSnapshot) -> bool {
    snapshot
        .events
        .as_ref()
        .is_some_and(|read| !read.lost_records())
}

/// Whether one optional meta member was settled by the parsed record.
fn meta_member_complete(meta: &Meta, key: &str, value_present: bool) -> bool {
    let duplicate = meta.anomalies().iter().any(|anomaly| {
        matches!(anomaly, Anomaly::DuplicateKey { key: duplicate, .. } if duplicate == key)
    });
    let unattributed_loss = meta
        .anomalies()
        .iter()
        .any(|anomaly| matches!(anomaly, Anomaly::MalformedLine { .. }));
    !duplicate && (value_present || !unattributed_loss)
}

/// Whether meta established the complete agent population.
pub(crate) fn roster_complete(meta: &Meta) -> bool {
    !meta.anomalies().iter().any(|anomaly| match anomaly {
        Anomaly::MalformedLine { .. }
        | Anomaly::MalformedRosterEntry { .. }
        | Anomaly::LegacyRoster { .. }
        | Anomaly::DuplicateName { .. }
        | Anomaly::InconsistentConfigHome { .. } => true,
        Anomaly::DuplicateKey { key, .. } => key.starts_with("agent.") || key.starts_with("seat."),
        Anomaly::UnknownKey { .. } => false,
    })
}

/// What is known about one roster agent's liveness.
fn agent_liveness(runtime: &SessionRuntime, agent: Option<&AgentRuntime>) -> Option<bool> {
    match runtime.status {
        // Proven absent: every roster agent with it.
        Status::Stopped => Some(false),
        // Nothing established about the session, so nothing about its panes.
        Status::Unknown => None,
        // The pane observation decides, and its absence decides nothing.
        Status::Running => agent.and_then(|agent| agent.alive),
    }
}

/// The `agents[]` array: the meta's roster, answered by the runtime and the
/// event stream.
#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "one join keeps roster, runtime, journal, and recorded policy consistent"
)]
fn agent_entries(
    meta: &Meta,
    read: Option<&SessionRead>,
    runtime: &SessionRuntime,
    session: &str,
    started_epoch: Option<i64>,
    now: Timestamp,
    idle_nudge_secs: Option<u64>,
    done_confirmations: u8,
) -> (Vec<AgentEntry>, Option<crate::wait_on::End>) {
    // The seats that still exist: a stopped or absent pane holds nobody's
    // work, and a retired agent is off the roster entirely.
    let seats: Vec<String> = meta
        .roster()
        .iter()
        .filter(|slot| agent_liveness(runtime, runtime.agent(&slot.slot)) != Some(false))
        .map(crate::meta::RosterEntry::reference)
        .collect();
    let key = SessionKey::new(session, meta.session_id().unwrap_or_default());
    // ONE wait-chain reading over the live seats, the watchdog's own builder.
    let live: Vec<(String, String, String)> = meta
        .roster()
        .iter()
        .filter(|slot| agent_liveness(runtime, runtime.agent(&slot.slot)) != Some(false))
        .map(|slot| (slot.slot.clone(), slot.reference(), slot.name.clone()))
        .collect();
    let live: Vec<(&str, &str, &str)> = live
        .iter()
        .map(|(slot, reference, name)| (slot.as_str(), reference.as_str(), name.as_str()))
        .collect();
    let outstanding = read.map(|read| {
        let work = Outstanding::read_in(&read.events, key, &seats);
        let complete = read.drained && !read.lost_records();
        work.with_done(&read.events, key, if complete { &live } else { &[] })
    });
    let wait_facts = read.map_or_else(Vec::new, |read| {
        crate::wait_on::Facts::read(&read.events, session, &live)
    });
    let links = crate::wait_on::Facts::links(&wait_facts);
    // The journal's host suspensions: a declaration's ceiling age is AWAKE
    // seconds, the same age the watchdog measures (I15).
    let slept = read.map_or_else(crate::watchdog::Suspensions::default, |read| {
        crate::watchdog::Suspensions::read(&read.events)
    });
    let complete_events = read
        .filter(|read| !read.lost_records() && roster_complete(meta))
        .map(|read| read.events.as_slice());
    let agents = meta
        .roster()
        .iter()
        .map(|slot| {
            let reference = slot.reference();
            // The ONE relevance owner decides which declaration is CURRENT,
            // with the SAME routing key the declaration itself is matched by:
            // the newest relevant event must be this seat's own declaration.
            // `latest_declaration_in` supplies the raw value for the state cell
            // even when a later relevant event has superseded it — the cell
            // shows what the agent declared; only the escalation is withheld.
            //
            // RESIDUAL, and deliberately not faked: the daemon ALSO ends a
            // wait on a client's input in the seat's pane (a human answering
            // there, leaving no event). A directory read cannot see clients,
            // so a declaration the daemon has already ended that way can
            // still read as current here and, past its ceiling, escalate on
            // the human-marker surfaces; the pane's own border follows the
            // daemon. This residual is named in AGENTS.md.
            // A `working` of an earlier run says nothing of this one.
            let declaration = read
                .and_then(|read| declaration_of(&read.events, session, &slot.slot, &reference))
                .filter(|(event, _)| {
                    event.declared_state() != Some("working")
                        || started_epoch.is_none_or(|start| event.ts.epoch() >= start)
                });
            let declared = declaration.map(|(event, _)| event);
            let declared_state = declared.and_then(Event::declared_state);
            let declared_age_secs =
                declared.map(|event| slept.awake_secs(event.ts.epoch(), now.epoch()));
            let wait_reading = read.and_then(|read| {
                let state = match declared_state {
                    Some("waiting-agent") => Some(crate::watchdog::WaitState::WaitingAgent),
                    Some("blocked") => Some(crate::watchdog::WaitState::Blocked),
                    _ => None,
                }?;
                Some(crate::watchdog::wait_reading_since(
                    &read.events,
                    session,
                    &slot.slot,
                    &reference,
                    meta.launch_id(&slot.slot),
                    now,
                    idle_nudge_secs.unwrap_or(0),
                    done_confirmations,
                    state,
                    started_epoch,
                ))
            });
            // The daemon records target holds. The top rung covers the
            // hold and its first question until delivery fails or the answer
            // lapses. The list needs the record because it sees no motion.
            let wait_rung = wait_reading.map_or(0, |reading| {
                crate::watchdog::promoted_rung(
                    reading.progress,
                    reading.rung,
                    reading.held,
                    crate::wait_on::held_on(&links, &slot.name).is_some(),
                    idle_nudge_secs.unwrap_or(0),
                )
            });
            let declared_current = declaration.is_some_and(|(_, current)| current);
            let elsewhere = crate::wait_on::ends_elsewhere(&links, &slot.name);
            let runtime_agent = runtime.agent(&slot.slot);
            let runtime_alert = runtime_agent.and_then(|agent| agent.alert);
            let alerts = read.map_or_else(Alerts::default, |read| {
                alerts_since_in(&read.events, session, &slot.slot, &reference, started_epoch)
            });
            let alert_record = alerts.winner();
            let login = read.and_then(|read| {
                crate::watchdog::login::standing(&read.events, key, &slot.slot, &reference)
            });
            let reach =
                read.and_then(|read| reach_record(&read.events, key, &slot.slot, &reference, meta));
            let dialog = read
                .filter(|_| {
                    runtime.status == Status::Running
                        && agent_liveness(runtime, runtime_agent) != Some(false)
                })
                .and_then(|read| {
                    let open = crate::dialog::open_episode(&read.events, key, &slot.slot)?;
                    let event = read.events.get(open.at)?;
                    (open.start.launch_of(&slot.slot) == meta.launch_id(&slot.slot))
                        .then_some((open, event))
                });
            // Model drift: only the two harnesses whose live model ae can read
            // are ever marked with an observation; every other tool's model is
            // UNKNOWN, never silently implied preserved.
            let tool =
                crate::tool::ToolKind::from_binary_name(slot.binary.as_deref().unwrap_or_default());
            let model_drift = if tool.adapter().model.observes() {
                use crate::meta::Rows;
                // The cell says what the next resume will do with the record,
                // by the very decision `_run` takes, and names damage loudly.
                let mut cell = match meta.observed_record(&slot.slot) {
                    Rows::Valid(pair)
                        if pair.model_pin.as_deref() != Some(pair.model.as_str())
                            || pair.effort.is_some_and(|(drawn, pin)| drawn != pin) =>
                    {
                        let shown = pair.effort.map_or_else(
                            || pair.model.clone(),
                            |(drawn, _)| format!("{} ({})", pair.model, drawn.word()),
                        );
                        let refused =
                            crate::doors::state_root(crate::shape::current()).and_then(|root| {
                                let dir = root.join("sessions").join(session);
                                crate::run::observed_not_applied(&dir, &slot.slot)
                            });
                        refused.map_or(shown.clone(), |why| format!("{shown} (not applied: {why})"))
                    }
                    Rows::Damaged(why) => format!("observed record damaged ({why})"),
                    _ => String::new(),
                };
                if let Rows::Damaged(why) = meta.launch_baseline(&slot.slot) {
                    let sep = if cell.is_empty() { "" } else { "; " };
                    cell = format!("{cell}{sep}launch baseline damaged ({why})");
                }
                if cell.is_empty() {
                    crate::model_drift::ModelDrift::Quiet
                } else {
                    crate::model_drift::ModelDrift::Observed(cell)
                }
            } else {
                crate::model_drift::ModelDrift::Unknown
            };
            let moved = read
                .and_then(|read| {
                    let fact = wait_facts.iter().find(|fact| fact.name() == slot.name);
                    let seat = (slot.slot.as_str(), reference.as_str(), slot.name.as_str());
                    let on = fact.and_then(crate::wait_on::Facts::on)?;
                    crate::wait_on::moved_since(
                        &read.events,
                        session,
                        seat,
                        on,
                        &live,
                        started_epoch,
                    )
                })
                .filter(|found| found.current)
                .map(|found| found.class);
            // The seat's own declared contribution, before any alert joins it.
            let alert_reasons = [runtime_alert, alert_record.map(|(_, reason)| reason)];
            let own = declared_state
                .zip(declared_age_secs)
                .filter(|_| !alert_reasons.contains(&Some(Reason::Limit)))
                .and_then(|(state, age_secs)| {
                    declared_reason(
                        state,
                        age_secs,
                        idle_nudge_secs,
                        (
                            wait_rung,
                            crate::wait_on::on_current_working(&links, &wait_facts, &slot.name),
                        ),
                        declared_current && (state != "waiting-agent" || !elsewhere),
                    )
                });
            let mut entry = AgentEntry {
                ceiling: declared_state == Some("waiting-agent") && own == Some(Reason::Blocked),
                conversation: None,
                owes: None,
                background_task: false,
                auto_compact: None,
                context_used_percent: None,
                harness_clash: None,
                version: None,
                successor: None,
                bounded: (declared.and_then(crate::watchdog::accepted_bound))
                    .is_some_and(|until| until > now),
                frame_word: None,
                state_source: None,
                reference: reference.clone(),
                // Schema 2 keeps publishing `alias`; for a v2 row that is the profile.
                alias: slot.profile.clone().unwrap_or_default(),
                name: slot.name.clone(),
                slot: Some(slot.slot.clone()),
                pane: runtime_agent.and_then(|agent| agent.pane_id.clone()),
                session_id: slot.harness_session.clone(),
                alive: agent_liveness(runtime, runtime_agent),
                observed: runtime_agent
                    .map_or(crate::harness_state::HarnessState::Unknown, |agent| {
                        agent.observed
                    }),
                // The RAW declaration, so every surface can render the state
                // the agent actually declared; the escalation lives in `reason`
                // (and in `brief`'s needs), never by rewriting the value.
                state: declared_state.map(ToOwned::to_owned),
                declaration_current: declaration.map(|(_, current)| current),
                earlier_working: read.zip(declaration).is_some_and(|(read, (event, _))| {
                    let seat = (slot.slot.as_str(), slot.name.as_str());
                    event.declared_state() == Some("working")
                        && crate::conversation::started_since(&read.events, event, key, seat)
                }),
                done_progress: read.and_then(|read| {
                    let (progress, _) = crate::watchdog::done_progress_since(
                        &read.events,
                        session,
                        &slot.slot,
                        &reference,
                        meta.launch_id(&slot.slot),
                        now,
                        idle_nudge_secs.unwrap_or(0),
                        done_confirmations,
                        started_epoch,
                    );
                    (!matches!(
                        progress,
                        crate::watchdog::DoneProgress::None
                            | crate::watchdog::DoneProgress::Confirmed
                    ))
                    .then_some(progress)
                }),
                wait_progress: wait_reading
                    .map(|reading| reading.progress)
                    .filter(|progress| !matches!(progress, crate::watchdog::WaitProgress::None)),
                // This agent's OWN contribution, from the two evidence classes:
                // ALERT-DERIVED dead/stale/throttled, and SELF-DECLARED
                // waiting-user/waiting-agent/blocked. A standing usage limit
                // is NEWER than the declaration — the journal drops one the
                // seat's own record came after, and the watchdog raises one
                // over a declaration only when it is — so it REPLACES the
                // declared half rather than losing the tie to `blocked`.
                reason: {
                    let reason = Reason::rollup(alert_reasons.into_iter().flatten().chain(own));
                    // The human projection of a standing seat-level
                    // unreachable row (F9): a stale or quiet seat reads
                    // `blocked`, and a rank above it keeps its own reason.
                    if reach.is_some() || dialog.is_some() {
                        Reason::needs_you_rollup(reason.into_iter().chain([Reason::Blocked]))
                    } else {
                        reason
                    }
                },
                observed_attention: observed_attention(
                    runtime_alert,
                    complete_events,
                    alerts,
                    crate::roster::in_lead_pair(&slot.slot, meta.layout() == Some("lead-pair")),
                    login,
                    reach,
                    dialog.as_ref().map(|(open, event)| (open, *event)),
                ),
                // A seat that is gone is waiting for nothing: its open requests
                // are somebody else's problem now, and the line would only be
                // noise on a stopped session.
                own_work: outstanding
                    .as_ref()
                    .filter(|_| seats.contains(&reference))
                    .map(|outstanding| {
                        outstanding.of(Seat {
                            session,
                            slot: &slot.slot,
                            reference: &reference,
                        })
                    }),
                model_drift,
                auto_reseat_open: false,
                block: None,
                login: login.is_some(),
                unreachable: alerts.unreachable(),
                effort: Some(meta.effort(&slot.slot)),
                slim: meta.slim(&slot.slot).map_err(|_| ()).transpose(),
                tier: crate::digest::TierCell::of(&meta.tier(&slot.slot), slot.binary.as_deref()),
                client: None,
                account: None,
                runtime: crate::harness_state::HarnessIdentity::default(),
                // The words of the SAME event the state cell reads, so a reason
                // is never a caption on a superseded declaration.
                declaration: Some(match (read, declared) {
                    (None, _) => Declaration::Unreadable,
                    (Some(_), None) => Declaration::Absent,
                    (Some(_), Some(event)) => Declaration::Made {
                        reason: event.summary.clone().unwrap_or_default(),
                        at: Some(event.ts.epoch()),
                        on: wait_facts
                            .iter()
                            .find(|fact| fact.name() == slot.name)
                            .and_then(crate::wait_on::Facts::on)
                            .cloned(),
                        overdue: elsewhere
                            && declared_age_secs.zip(idle_nudge_secs).is_some_and(
                                |(age_secs, cadence)| {
                                    waiting_agent_escalated_at(age_secs, cadence, wait_rung)
                                },
                            ),
                        missing: false,
                        moved,
                    },
                }),
            };
            // Read only for a seat whose standing reason is its limit: the
            // suffix says the move off it is under way.
            entry.auto_reseat_open = entry.reason == Some(Reason::Limit)
                && read.is_some_and(|read| {
                    crate::autoreseat::episode(&read.events, session, &slot.slot, &reference)
                        .is_some_and(|found| found.terminal.is_none() && found.open.is_some())
                });
            // The kind of the same `limit` record the standing reason reads:
            // its summary head says whether the vendor refused the account.
            entry.block = alert_record
                .filter(|&(_, reason)| reason == Reason::Limit && entry.reason == Some(reason))
                .and_then(|(at, _)| read?.events.get(at))
                .and_then(crate::events::limit_block_kind);
            // A suspected login joins the reason AFTER the two reads above: a
            // limit keeps what it says of itself while the login stands.
            entry.reason = Reason::rollup(
                entry
                    .reason
                    .into_iter()
                    .chain(entry.login.then_some(Reason::Blocked)),
            );
            entry
        })
        .collect();
    (agents, crate::wait_on::session_end(&links))
}

/// What `slot`'s running tool start did with its conversation, for `ae list`.
/// `None` only when no start can run: a stopped session or a proven-dead seat.
/// `table` is asked at most once, and only when the journal holds a record
/// that could name this seat's start; `pane_pid` is the pane's root, under
/// which [`crate::autotrust::start_of`] finds the tool.
#[must_use]
pub fn conversation_of<'t>(
    meta: &Meta,
    read: Option<&SessionRead>,
    slot: &str,
    status: Status,
    alive: Option<bool>,
    pane_pid: Option<u32>,
    table: &dyn Fn() -> Option<&'t [crate::procs::Proc]>,
) -> Option<crate::conversation::Verdict> {
    use crate::conversation::{self, Verdict, Why};
    if status == Status::Stopped || alive == Some(false) {
        return None;
    }
    let seat = meta.roster().iter().find(|seat| seat.slot == slot)?;
    // An unidentified seat is never `Unrecorded`: nothing proves which start
    // a record would have to name.
    let Some((read, launch)) = read
        .filter(|read| !read.lost_records())
        .zip(meta.launch_id(slot))
    else {
        return Some(Verdict::Unknown(Why::Incomplete));
    };
    let baseline = meta.launch_baseline(slot);
    let launched = match &baseline {
        crate::meta::Rows::Valid(launched) => Some(Ok(launched.start.as_str())),
        crate::meta::Rows::Absent => None,
        crate::meta::Rows::Damaged(_) => Some(Err(())),
    };
    let live = pane_pid
        .filter(|_| status == Status::Running && alive == Some(true))
        .filter(|_| conversation::attributable(&read.events, slot, launch))
        .and_then(|pid| {
            let tool = seat.binary.as_deref()?;
            crate::autotrust::start_of(table()?, pid, (slot, launch), tool)
        });
    Some(conversation::current(
        &read.events,
        true,
        slot,
        launch,
        launched,
        live.as_deref(),
    ))
}

/// Whether a seat's pane runs other known harnesses than its records name, for
/// `ae list`. DIAGNOSIS only: every reading that proves nothing — no recorded
/// tool, no pane pid, a process table that is missing or leaves the tree
/// partly unplaced — is `None`, never a mismatch. `table` is asked at most
/// once and only when a pid and a recorded tool exist.
#[must_use]
pub fn harness_clash_of<'t>(
    recorded: Option<&str>,
    pane_pid: Option<u32>,
    foreground: Option<&str>,
    table: &dyn Fn() -> Option<&'t [crate::procs::Proc]>,
) -> Option<crate::digest::HarnessClash> {
    let records = recorded.filter(|tool| !tool.is_empty())?;
    let pid = pane_pid?;
    let crate::procs::Observed::Harness(runs) =
        crate::procs::covered_reading(foreground.unwrap_or_default(), Some(pid), table())
    else {
        return None;
    };
    crate::procs::harness_disagrees(&runs, records).then(|| crate::digest::HarnessClash {
        runs,
        records: records.to_owned(),
    })
}

/// The cell `ae list` and `ae doctor` draw for what a seat's last tool start
/// measured of its harness, as [`crate::toolversion::cell`] words it, or `None`
/// when the seat has no valid `version.<slot>` row (the default: the probe is
/// off, so nothing was asked; a damaged row is `ae doctor`'s to name, and is
/// never guessed at here). `binary` is the seat's recorded `agent_bin`: the
/// label of the cell, cleaned for one terminal line, and the tool whose
/// measured release stands beside the seat's own.
#[must_use]
pub fn version_cell_of(
    meta: &crate::meta::Meta,
    slot: &str,
    binary: Option<&str>,
) -> Option<String> {
    version_reading_of(meta, slot, binary).map(|(cell, _)| cell)
}

/// The display cell and whether its numeric release exceeds the measured one.
pub(crate) fn version_reading_of(
    meta: &crate::meta::Meta,
    slot: &str,
    binary: Option<&str>,
) -> Option<(String, bool)> {
    let crate::meta::Rows::Valid(seen) = meta.tool_version(slot) else {
        return None;
    };
    let binary = binary.filter(|word| !word.is_empty()).unwrap_or("-");
    let label: String = binary
        .chars()
        .take(32)
        .map(|ch| if ch.is_control() { '\u{FFFD}' } else { ch })
        .collect();
    let tool = crate::tool::ToolKind::from_binary_name(binary);
    Some((
        crate::toolversion::cell(&label, tool, &seen),
        seen.newer_than_measured(tool),
    ))
}

/// Enrich `ae list` (both modes) without changing activity or durable reads.
/// Runtime cells and the job flag require one fresh roster fact and a unique
/// slot-pane proof from the listing's liveness snapshot; account identity is
/// independently durable.
pub fn enrich_list_json(
    entry: &mut SessionEntry,
    roster: &[crate::meta::RosterEntry],
    fact: Option<&str>,
    panes: Option<&[crate::tmux::WatchPane]>,
    now: Timestamp,
) {
    let observed = fact.and_then(|raw| crate::tmux::PickerAgent::parse_for_list(raw, now.epoch()));
    for agent in &mut entry.agents {
        agent.client = None;
        agent.runtime = crate::harness_state::HarnessIdentity::default();
        agent.background_task = false;
        agent.auto_compact = None;
        agent.context_used_percent = None;
        agent.frame_word = None;
        let seat = roster.iter().find(|seat| seat.name == agent.name);
        agent.account = seat
            .and_then(crate::quota::recorded_identity)
            .and_then(|identity| {
                Some(crate::digest::Account {
                    tool: identity.tool.as_str().to_owned(),
                    source: identity.source.to_str()?.to_owned(),
                })
            });
        if entry.status != crate::digest::Status::Running {
            continue;
        }
        let proven =
            seat.zip(observed.as_ref())
                .zip(panes)
                .and_then(|((seat, observed), panes)| {
                    let (fact, counter) = observed.iter().find(|(fact, _)| {
                        fact.name == seat.name
                            && Some(&fact.profile) == seat.profile.as_ref()
                            && fact.state != "dead"
                            && !fact.pane.is_empty()
                    })?;
                    let mut listed = panes
                        .iter()
                        .filter(|pane| pane.slot.as_deref() == Some(&seat.slot));
                    let pane = listed.next()?;
                    (listed.next().is_none() && pane.pane_id == fact.pane)
                        .then_some((fact, counter))
                });
        if let Some((fact, counter)) = proven {
            agent.client = (!matches!(fact.client.as_str(), "" | "-")).then(|| fact.client.clone());
            agent.runtime.model = (!fact.model.is_empty()).then(|| fact.model.clone());
            agent.runtime.effort = (!fact.effort.is_empty()).then(|| fact.effort.clone());
            agent.background_task = fact.task;
            let known = agent.observed != crate::harness_state::HarnessState::Unknown;
            let words = ["idle", "working"];
            agent.frame_word = words.into_iter().find(|word| known && fact.state == *word);
            if agent.alive == Some(true)
                && let Some(counter) = counter
                && let Some(binary) = seat.and_then(|seat| seat.binary.as_deref())
                && counter.supports(crate::tool::ToolKind::from_binary_name(binary))
            {
                use crate::harness_state::ContextCounter;
                match counter {
                    ContextCounter::Used(used) => agent.context_used_percent = Some(*used),
                    ContextCounter::Next => {
                        agent.auto_compact = Some("auto-compact next".to_owned());
                    }
                    ContextCounter::Until(left) => {
                        agent.auto_compact = Some(format!("{left}% until auto-compact"));
                    }
                }
            }
        }
    }
}

/// Whether a meta's anomalies degrade the session, per anomaly KIND.
pub(crate) fn anomalies_degrade(anomalies: &[Anomaly]) -> bool {
    anomalies.iter().any(|anomaly| match anomaly {
        Anomaly::UnknownKey { .. } => false,
        Anomaly::MalformedLine { .. }
        | Anomaly::DuplicateKey { .. }
        | Anomaly::MalformedRosterEntry { .. }
        | Anomaly::LegacyRoster { .. }
        | Anomaly::DuplicateName { .. }
        | Anomaly::InconsistentConfigHome { .. } => true,
    })
}

/// The attention reason a DECLARED work state contributes, if any.
///
/// `waiting-agent` is the quiet fifth state: fresh it claims nobody, and past
/// [`waiting_agent_escalated_for`]'s ceiling it becomes exactly `blocked` (R4) —
/// the SAME reason a declared `blocked` yields, and the same ceiling the
/// watchdog uses to resume its nudge. `on_working` is
/// [`crate::wait_on::on_current_working`]'s answer for the seat, which lengthens
/// that ceiling while the direct target works.
///
/// `cadence` is [`crate::meta::resolve_idle_nudge_secs`]'s answer: `None` when
/// the session's pin exists and cannot be used. That FAILS CLOSED — no ceiling
/// is claimed, so no escalation — and `entry_from` names the withheld fact as
/// `degraded` rather than inventing a cadence. `is_current` is the other half
/// of the daemon's rule: a declaration any later relevant event has superseded
/// is not escalated either.
///
/// PURE, and the ONE classifier: every human surface consumes its answer
/// (through `AgentEntry.reason`), never the ceiling arithmetic.
fn declared_reason(
    state: &str,
    age_secs: u64,
    cadence: Option<u64>,
    (rung, on_working): (u8, bool),
    is_current: bool,
) -> Option<Reason> {
    match state {
        "waiting-user" => is_current.then_some(Reason::WaitingUser),
        "blocked" => is_current.then_some(Reason::Blocked),
        "waiting-agent" => (is_current
            && cadence.is_some_and(|cadence| {
                waiting_agent_escalated_for(age_secs, cadence, rung, on_working)
            }))
        .then_some(Reason::Blocked),
        _ => None,
    }
}

/// The `ask`/`review` requests nothing has closed, oldest first, each with the
/// first acceptance its target recorded after it.
fn pending_requests(events: &[Event], session: SessionKey<'_>) -> Vec<PendingRequest> {
    open_requests(events, session)
        .into_iter()
        .filter_map(|event| {
            Some(PendingRequest {
                id: event.reference.clone()?,
                action: event.action.clone(),
                actor: event.actor.clone(),
                target: event.target.clone(),
                sent_at: event.ts,
                accepted_at: accepted_at(events, event),
            })
        })
        .collect()
}

/// The action a request's target records to accept it: the work is taken on,
/// the request stays open until its reply.
pub const ACCEPT: &str = "accept";

/// The action a request's asker records to withdraw it.
pub const CANCEL: &str = "cancel";

/// When `request`'s target first accepted it: the first `accept` carrying its
/// id that APPEARS AFTER this opening in the journal — append order, never a
/// stamp, so a newer opening of the same id is a new acceptance episode — and
/// that [`speaks_for_target`]. `request` is the open opening itself, so every
/// record after it came while it was open.
fn accepted_at(events: &[Event], request: &Event) -> Option<Timestamp> {
    let id = request.reference.as_deref()?;
    let opened = events
        .iter()
        .position(|event| std::ptr::eq(event, request))?;
    events[opened + 1..]
        .iter()
        .find(|event| {
            event.action == ACCEPT
                && event.ref_meaning() == RefMeaning::RequestId(id)
                && speaks_for_target(request, event)
        })
        .map(|event| event.ts)
}

#[cfg(test)]
include!("../../tests/unit/unreach_session.rs");

#[cfg(test)]
#[path = "session/reach_observed_tests.rs"]
mod reach_observed_tests;

#[cfg(test)]
#[path = "session/reachseat_spec.rs"]
mod reachseat_spec;

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "fixtures build and inspect real directories; the boundary is about \
                  what PRODUCT code may reach"
    )]

    use super::{
        AgentRuntime, DEFAULT_UNANSWERED_SECS, Outstanding, OwnWork, Seat, SessionRead,
        SessionRuntime, entry_for, latest_declaration_in,
    };
    use crate::attention::Reason;
    use crate::digest::Status;
    use crate::events::{Cursor, Drain, Event};
    use crate::time::Timestamp;
    use std::fs;
    use std::path::PathBuf;

    const NOW: Timestamp = Timestamp::from_epoch(1_780_000_000);

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ae-session-{}-{tag}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("a scratch dir");
            Self(dir)
        }

        fn meta(&self, text: &str) {
            fs::write(self.0.join("meta"), text).expect("writing a fixture");
        }

        fn events(&self, lines: &[String]) {
            let mut body = lines.join("\n");
            body.push('\n');
            fs::write(self.0.join("events.jsonl"), body).expect("writing a fixture");
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn at(seconds_ago: i64) -> String {
        Timestamp::from_epoch(NOW.epoch() - seconds_ago).to_string()
    }

    /// The picker's read: meta facts only, and the journal is never opened.
    #[test]
    fn a_meta_only_snapshot_reads_no_journal_in_any_shape() {
        let scratch = Scratch::new("meta-only");
        scratch.meta("goal=ship it\nwork_dir=/nope\n");
        scratch.events(&[event("2026-01-01T00:00:00Z", "lead", "memo", "")]);

        let full = super::RecordSnapshot::read(&scratch.0);
        assert!(
            full.events.is_some(),
            "the fleet listing's read opens the journal"
        );
        let light = super::RecordSnapshot::read_meta_only(&scratch.0);
        assert!(
            light.events.is_none(),
            "the picker's read must never open it"
        );
        let (goal, branch) = super::stopped_display(&light);
        assert_eq!(goal, "ship it");
        assert_eq!(
            branch, "",
            "a work dir that is not a git tree has no branch"
        );

        // A journal that is a DIRECTORY would be an error for any reader that
        // touched it; this read does not notice it exists.
        fs::remove_file(scratch.0.join("events.jsonl")).expect("the fixture");
        fs::create_dir_all(scratch.0.join("events.jsonl")).expect("a hostile shape");
        let hostile = super::RecordSnapshot::read_meta_only(&scratch.0);
        assert!(hostile.events.is_none());
        assert_eq!(super::stopped_display(&hostile), (goal, branch));
    }

    fn event(ts: &str, actor: &str, action: &str, extra: &str) -> String {
        format!(r#"{{"ts":"{ts}","actor":"{actor}","action":"{action}"{extra}}}"#)
    }

    #[test]
    fn lifecycle_epochs_prefer_session_rows_and_legacy_rows_fall_back() {
        let current = Scratch::new("lifecycle-current");
        current.meta("created=1779827200\nstarted=1779996400\n");
        let entry = entry_for(
            &current.0,
            "current",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert_eq!(entry.created_epoch, Some(1_779_827_200));
        assert_eq!(entry.started_epoch, Some(1_779_996_400));

        let legacy = Scratch::new("lifecycle-legacy");
        let before = Timestamp::now().epoch();
        fs::write(legacy.0.join("launch.main.started"), "").expect("legacy marker");
        let after = Timestamp::now().epoch();
        legacy.meta("launch_time.main=1779990000\nlaunch_time.worker.0=1779996400\n");
        let entry = entry_for(
            &legacy.0,
            "legacy",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert!(
            entry
                .created_epoch
                .is_some_and(|created| created >= before && created <= after),
            "{:?}",
            entry.created_epoch
        );
        assert_eq!(entry.started_epoch, Some(1_779_996_400));

        let unknown = Scratch::new("lifecycle-unknown");
        unknown.meta("mode=local\n");
        let entry = entry_for(
            &unknown.0,
            "unknown",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert_eq!(entry.created_epoch, None);
        assert_eq!(entry.started_epoch, None);
    }

    fn read(lines: &[String]) -> SessionRead {
        let events: Vec<Event> = lines
            .iter()
            .map(|line| Event::parse_line(line).expect("a fixture line must be an event"))
            .collect();
        SessionRead::from_drain(&Drain {
            events,
            cursor: Cursor::default(),
            skipped: Vec::new(),
            drained: true,
        })
    }

    #[test]
    fn a_session_with_no_events_has_no_activity_clock() {
        assert_eq!(read(&[]).last_active, None);
    }

    #[test]
    fn boxalert_observations_do_not_advance_the_activity_clock() {
        let done = event(&at(600), "lead", "done", "");
        for action in ["box-occupied", "box-unreadable", "box-free"] {
            let observation = event(&at(60), "watchdog", action, "");
            let session = read(&[done.clone(), observation]);
            assert_eq!(
                session.last_active,
                Some(Timestamp::from_epoch(NOW.epoch() - 600))
            );
        }
    }

    #[test]
    fn sc_017g_an_ask_whose_target_never_replied_is_unanswered_past_the_threshold() {
        let lines = [event(
            &at(DEFAULT_UNANSWERED_SECS + 60),
            "lead",
            "ask",
            r#","target":"coworker","ref":"ae-1""#,
        )];
        let read = read(&lines);
        assert_eq!(read.pending.len(), 1);
        assert_eq!(read.unanswered(NOW, DEFAULT_UNANSWERED_SECS).len(), 1);
    }

    #[test]
    fn sc_017g_a_request_still_inside_the_threshold_is_not_unanswered() {
        let lines = [event(
            &at(60),
            "lead",
            "ask",
            r#","target":"coworker","ref":"ae-1""#,
        )];
        let read = read(&lines);
        assert_eq!(read.pending.len(), 1, "it is pending");
        assert!(
            read.unanswered(NOW, DEFAULT_UNANSWERED_SECS).is_empty(),
            "but it has not passed the unanswered threshold"
        );
    }

    #[test]
    fn sc_017g_the_threshold_is_passed_not_merely_reached() {
        // At exactly the threshold it has not passed it yet; one second later it has.
        for (age, expected) in [
            (DEFAULT_UNANSWERED_SECS - 1, 0),
            (DEFAULT_UNANSWERED_SECS, 0),
            (DEFAULT_UNANSWERED_SECS + 1, 1),
        ] {
            let lines = [event(
                &at(age),
                "lead",
                "ask",
                r#","target":"coworker","ref":"ae-1""#,
            )];
            assert_eq!(
                read(&lines).unanswered(NOW, DEFAULT_UNANSWERED_SECS).len(),
                expected,
                "age {age}"
            );
        }
    }

    #[test]
    fn sc_405j_an_empty_key_state_event_associates_with_no_agent() {
        // The same rule on the other consumer of identity: a declared state whose
        // routing key is empty belongs to nobody.
        let scratch = Scratch::new("emptykeystate");
        scratch.meta(META);
        scratch.events(&[event(
            &at(600),
            "lead",
            "state",
            r#","ref":"blocked","actor_slot":"","actor_session":"live""#,
        )]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].state, None);
        assert_eq!(entry.agents[0].reason, None);
        assert!(
            !entry.degraded,
            "an unroutable identity is not read/parse loss"
        );
    }

    /// Does one ask at T-3600 and one reply at T-3000 pair up?
    fn closes(ask_tail: &str, replier: &str, reply_tail: &str) -> bool {
        let lines = [
            event(&at(3600), "lead", "ask", ask_tail),
            event(&at(3000), replier, "reply", reply_tail),
        ];
        read(&lines).pending.is_empty()
    }

    /// The base ask and reply, and the routed variant of the ask.
    const ASK: &str = r#","target":"coworker","ref":"ae-1""#;
    const REPLY: &str = r#","target":"lead","ref":"ae-1""#;
    const KEYED_ASK: &str = concat!(
        r#","target":"coworker","ref":"ae-1""#,
        r#","actor_slot":"main","actor_session":"s""#,
        r#","target_slot":"worker.0","target_session":"s""#
    );

    /// Wrong pair: someone else, no one, or another request.
    const WRONG_PAIR: [(&str, &str, &str, &str); 5] = [
        (
            "right responder, wrong recipient",
            ASK,
            "coworker",
            r#","target":"gemini:someone-else","ref":"ae-1""#,
        ),
        (
            "a reply with no target at all",
            ASK,
            "coworker",
            r#","ref":"ae-1""#,
        ),
        (
            "an ask with no target has none to answer it",
            r#","ref":"ae-1""#,
            "coworker",
            REPLY,
        ),
        ("a bystander's reply", ASK, "gemini:bystander", REPLY),
        (
            "another request id",
            ASK,
            "coworker",
            r#","target":"lead","ref":"ae-2""#,
        ),
    ];

    /// Right pair, broken key: half-written, empty, or on one side only.
    const BROKEN_KEY: [(&str, &str, &str); 12] = [
        (
            "half an actor key: slot only",
            "",
            r#","actor_slot":"worker.0""#,
        ),
        (
            "half an actor key: session only",
            "",
            r#","actor_session":"live""#,
        ),
        ("an empty actor slot", "", r#","actor_slot":"""#),
        ("an empty actor session", "", r#","actor_session":"""#),
        (
            "both actor members empty",
            "",
            r#","actor_slot":"","actor_session":"""#,
        ),
        (
            "an empty slot beside a named session",
            "",
            r#","actor_slot":"","actor_session":"live""#,
        ),
        (
            "half a target key: slot only",
            r#","target_slot":"worker.0""#,
            "",
        ),
        (
            "half a target key: session only",
            r#","target_session":"live""#,
            "",
        ),
        ("an empty target slot", r#","target_slot":"""#, ""),
        ("an empty target session", r#","target_session":"""#, ""),
        (
            "both target members empty",
            r#","target_slot":"","target_session":"""#,
            "",
        ),
        (
            "two half-keyed sides do not match each other",
            r#","target_slot":"worker.0""#,
            r#","actor_slot":"worker.0""#,
        ),
    ];

    /// Right pair, one side keyed and the other not, or keyed to elsewhere.
    const MIXED_KEY: [(&str, &str); 2] = [
        ("a routed ask and a display-only reply are mixed", ""),
        (
            "the same slot in another session is another agent",
            r#","actor_slot":"worker.0","actor_session":"another-session""#,
        ),
    ];

    /// A pair associates on two whole routing keys or on two display names, and
    /// on nothing in between.
    ///
    /// Every negative row guards a way a request could be closed by something
    /// that is not its answer: half a routing key read as its display name, or
    /// an empty member read as an absent one.
    #[test]
    fn only_the_targets_own_reply_on_the_same_request_closes_it() {
        assert!(closes(ASK, "coworker", REPLY), "the target's own reply");
        assert!(
            closes(
                KEYED_ASK,
                "codex:renamed-since",
                concat!(
                    r#","target":"lead","ref":"ae-1""#,
                    r#","actor_slot":"worker.0","actor_session":"s""#,
                    r#","target_slot":"main","target_session":"s""#
                )
            ),
            "two whole routing keys, so a rename still answers"
        );

        for (why, ask, replier, reply) in WRONG_PAIR {
            assert!(!closes(ask, replier, reply), "{why}");
        }
        for (why, ask_extra, reply_extra) in BROKEN_KEY {
            assert!(
                !closes(
                    &format!("{ASK}{ask_extra}"),
                    "coworker",
                    &format!("{REPLY}{reply_extra}")
                ),
                "{why}"
            );
        }
        for (why, reply_extra) in MIXED_KEY {
            assert!(
                !closes(KEYED_ASK, "coworker", &format!("{REPLY}{reply_extra}")),
                "{why}"
            );
        }
    }

    #[test]
    fn a_review_is_a_request_too() {
        let lines = [event(
            &at(3600),
            "lead",
            "review",
            r#","target":"coworker","ref":"ae-1""#,
        )];
        assert_eq!(read(&lines).pending.len(), 1);
    }

    #[test]
    fn a_re_ask_restarts_the_clock_rather_than_leaving_two_open() {
        let lines = [
            event(
                &at(7200),
                "lead",
                "ask",
                r#","target":"coworker","ref":"ae-1""#,
            ),
            event(
                &at(60),
                "lead",
                "ask",
                r#","target":"coworker","ref":"ae-1""#,
            ),
        ];
        let read = read(&lines);
        assert_eq!(read.pending.len(), 1);
        assert!(
            read.unanswered(NOW, DEFAULT_UNANSWERED_SECS).is_empty(),
            "the newest ask is the one waiting"
        );
    }

    #[test]
    fn a_reply_that_predates_its_request_does_not_answer_it() {
        let lines = [
            event(
                &at(3000),
                "coworker",
                "reply",
                r#","target":"lead","ref":"ae-1""#,
            ),
            event(
                &at(2400),
                "lead",
                "ask",
                r#","target":"coworker","ref":"ae-1""#,
            ),
        ];
        assert_eq!(read(&lines).pending.len(), 1);
    }

    #[test]
    fn a_withdrawal_by_the_asker_ends_the_request_and_its_unanswered_count() {
        let ask = event(
            &at(7200),
            "lead",
            "ask",
            r#","target":"coworker","ref":"ae-1""#,
        );
        let cancel = event(
            &at(3600),
            "lead",
            "cancel",
            r#","target":"coworker","ref":"ae-1""#,
        );
        let read = read(&[ask.clone(), cancel]);
        assert!(read.pending.is_empty(), "nobody is waiting on it");
        assert!(read.unanswered(NOW, DEFAULT_UNANSWERED_SECS).is_empty());
    }

    #[test]
    fn the_withdrawal_compact_writes_ends_the_request_and_its_unanswered_count() {
        // The production shape, not a tidy one: `tracked::run` records the
        // compact sender's session and leaves its slot empty, so the opening is
        // half-routed; the withdrawal goes out through the plain event writer
        // with no routing member at all. Comparing routing keys alone would
        // leave this open, and the session would report unanswered debt for
        // a handover nobody is waiting on.
        let lines = [
            event(
                &at(7200),
                "ae:compact:0199c0de",
                "ask",
                r#","target":"lead","ref":"ae-1","actor_session":"demo""#,
            ),
            event(
                &at(3600),
                "ae:compact:0199c0de",
                "cancel",
                r#","ref":"ae-1""#,
            ),
        ];
        let read = read(&lines);
        assert!(read.pending.is_empty());
        assert!(read.unanswered(NOW, DEFAULT_UNANSWERED_SECS).is_empty());
    }

    #[test]
    fn a_withdrawal_by_someone_else_leaves_the_request_open() {
        let lines = [
            event(
                &at(7200),
                "lead",
                "ask",
                r#","target":"coworker","ref":"ae-1""#,
            ),
            event(
                &at(3600),
                "bystander",
                "cancel",
                r#","target":"coworker","ref":"ae-1""#,
            ),
        ];
        assert_eq!(
            read(&lines).pending.len(),
            1,
            "only the asker takes it back"
        );
    }

    #[test]
    fn a_withdrawal_that_predates_its_request_does_not_end_it() {
        let lines = [
            event(
                &at(3000),
                "lead",
                "cancel",
                r#","target":"coworker","ref":"ae-1""#,
            ),
            event(
                &at(2400),
                "lead",
                "ask",
                r#","target":"coworker","ref":"ae-1""#,
            ),
        ];
        assert_eq!(read(&lines).pending.len(), 1);
    }

    /// One tabled row: why, the ledger, the live seats, and the two counts.
    type Row = (&'static str, Vec<String>, Vec<&'static str>, usize, usize);

    /// The seat every own-work fixture reads for: this session's main slot.
    const LEAD: Seat<'static> = Seat {
        session: "live",
        slot: "main",
        reference: "lead",
    };

    /// The ledger, read for `seat`, with `live` holding their seats.
    fn owed(lines: &[String], live: &[&str], seat: Seat<'_>) -> OwnWork {
        owed_in(lines, LEAD.session, live, seat)
    }

    /// The same reading, by a reader that says which session it is reading.
    fn owed_in(lines: &[String], session: &str, live: &[&str], seat: Seat<'_>) -> OwnWork {
        let events: Vec<Event> = lines
            .iter()
            .map(|line| Event::parse_line(line).expect("a fixture line must be an event"))
            .collect();
        let seats: Vec<String> = live.iter().map(|name| (*name).to_owned()).collect();
        Outstanding::read(&events, session, &seats).of(seat)
    }

    /// THE predicate, tabled: what makes a quiet seat something other than idle.
    ///
    /// Each row is one session ledger read for `lead`, with the seats that are
    /// live at the time of the reading.
    #[test]
    fn own_outstanding_work_is_sent_requests_and_live_spawns_and_nothing_else() {
        let cases: [Row; 9] = [
            (
                "a request lead SENT and nobody answered",
                vec![event(
                    &at(600),
                    "lead",
                    "ask",
                    r#","target":"coworker","ref":"r1""#,
                )],
                vec!["lead", "coworker"],
                1,
                0,
            ),
            (
                "the reply closes it",
                vec![
                    event(&at(600), "lead", "ask", r#","target":"cw","ref":"r1""#),
                    event(&at(300), "cw", "reply", r#","target":"lead","ref":"r1""#),
                ],
                vec!["lead", "cw"],
                0,
                0,
            ),
            (
                "so does lead withdrawing it",
                vec![
                    event(&at(600), "lead", "ask", r#","target":"cw","ref":"r1""#),
                    event(&at(300), "lead", "cancel", r#","target":"cw","ref":"r1""#),
                ],
                vec!["lead", "cw"],
                0,
                0,
            ),
            (
                "a request lead RECEIVED is lead's own job, not somebody else's",
                vec![event(
                    &at(600),
                    "cw",
                    "ask",
                    r#","target":"lead","ref":"r1""#,
                )],
                vec!["lead", "cw"],
                0,
                0,
            ),
            (
                "an agent lead spawned that still holds a seat",
                vec![event(&at(900), "lead", "spawn", r#","target":"hand""#)],
                vec!["lead", "hand"],
                0,
                1,
            ),
            (
                "the retire closes it",
                vec![
                    event(&at(900), "lead", "spawn", r#","target":"hand""#),
                    event(&at(120), "lead", "retire", r#","target":"hand""#),
                ],
                vec!["lead"],
                0,
                0,
            ),
            (
                "a spawn whose seat is gone is over, recorded retire or not",
                vec![event(&at(900), "lead", "spawn", r#","target":"hand""#)],
                vec!["lead"],
                0,
                0,
            ),
            (
                "spawned, retired, spawned again is open on the newest spawn",
                vec![
                    event(&at(900), "lead", "spawn", r#","target":"hand""#),
                    event(&at(600), "lead", "retire", r#","target":"hand""#),
                    event(&at(300), "lead", "spawn", r#","target":"hand""#),
                ],
                vec!["lead", "hand"],
                0,
                1,
            ),
            ("an empty ledger", vec![], vec!["lead"], 0, 0),
        ];
        for (why, lines, live, requests, spawns) in cases {
            let work = owed(&lines, &live, LEAD);
            assert_eq!(work.requests, requests, "{why}: requests");
            assert_eq!(work.spawns, spawns, "{why}: spawns");
            assert_eq!(
                work.outstanding(),
                requests + spawns > 0,
                "{why}: the predicate"
            );
        }
    }

    /// One retire-rule row: why, the session being read, the ledger, the live
    /// seats, and the number of requests `lead` is still owed an answer to.
    type Case = (
        &'static str,
        &'static str,
        Vec<String>,
        Vec<&'static str>,
        usize,
    );

    /// The routing key a tracked request records for a seat in THIS session.
    const HOME: &str = r#","target_slot":"spawned.0","target_session":"live""#;
    /// The same slot, in a session this one does not get to judge.
    const AWAY: &str = r#","target_slot":"spawned.0","target_session":"elsewhere""#;
    /// What a retire records: the slot it removed, and no session at all.
    const GAVE_UP: &str = r#","target":"hand","target_slot":"spawned.0""#;

    /// A request `lead` sent to `to`, carrying `key` as its target's identity.
    fn ask(id: &str, to: &str, key: &str) -> String {
        event(
            &at(900),
            "lead",
            "ask",
            &format!(r#","target":"{to}","ref":"{id}"{key}"#),
        )
    }

    /// A retire, later than every [`ask`] above.
    fn retire(key: &str) -> String {
        event(&at(600), "lead", "retire", key)
    }

    /// Read each row for `lead` and answer the one question it asks.
    fn each(cases: impl IntoIterator<Item = Case>) {
        for (why, session, lines, live, requests) in cases {
            assert_eq!(
                owed_in(&lines, session, &live, LEAD).requests,
                requests,
                "{why}"
            );
        }
    }

    /// A request pinned by session id is judged by the reader's id: a rename
    /// keeps it closable, a reused name never reaches it.
    #[test]
    fn a_retire_closes_a_pinned_request_across_a_rename_and_not_under_a_reused_name() {
        const ID: &str = "0199c0de-1111-4890-abcd-ef0123456789";
        let pinned = format!(r#"{HOME},"target_session_id":"{ID}""#).replace("live", "old");
        let events: Vec<Event> = [ask("r1", "hand", &pinned), retire(GAVE_UP)]
            .iter()
            .map(|line| Event::parse_line(line).expect("a fixture event"))
            .collect();
        let open = |key| super::open_requests(&events, key).len();
        assert_eq!(open(crate::events::SessionKey::new("new", ID)), 0);
        let reused = crate::events::SessionKey::new("old", "0199c0de-2222-4890-abcd-ef0123456789");
        assert_eq!(open(reused), 1, "a reused name is another session");
        assert_eq!(
            open(crate::events::SessionKey::named("old")),
            0,
            "no id: the name rule"
        );
    }

    /// Closure by SEAT: a `retire` naming the slot a request was sent to closes
    /// that request, where a reply closes one by its request id.
    ///
    /// The closure happens in the forward pass, which only ever removes. That
    /// is the whole reason a name or a `spawned.<n>` slot handed to a
    /// replacement raises nothing: the request was dropped at the retire, and
    /// nothing puts one back.
    ///
    /// These rows are read for `lead`, so `live` is only ever the SPAWN leg's
    /// answer here. The sent leg consults no roster at all.
    #[test]
    fn a_request_is_closed_by_the_retire_of_the_seat_it_was_sent_to() {
        let cases: [Case; 7] = [
            (
                "the retire names the slot it was sent to, so it closes",
                "live",
                vec![ask("r1", "hand", HOME), retire(GAVE_UP)],
                vec!["lead"],
                0,
            ),
            (
                "no retire, so nothing closes it",
                "live",
                vec![ask("r1", "hand", HOME)],
                vec!["lead", "hand"],
                1,
            ),
            (
                "the name handed back to a replacement raises nothing",
                "live",
                vec![
                    ask("r1", "hand", HOME),
                    retire(GAVE_UP),
                    event(&at(300), "lead", "spawn", r#","target":"hand""#),
                ],
                vec!["lead", "hand"],
                0,
            ),
            (
                "nor does the slot handed to somebody else",
                "live",
                vec![
                    ask("r1", "hand", HOME),
                    retire(GAVE_UP),
                    event(&at(300), "lead", "spawn", r#","target":"other""#),
                ],
                vec!["lead", "other"],
                0,
            ),
            (
                "a request to whoever took the slot stands on its own",
                "live",
                vec![
                    ask("r1", "hand", HOME),
                    retire(GAVE_UP),
                    event(&at(300), "lead", "spawn", r#","target":"other""#),
                    event(
                        &at(120),
                        "lead",
                        "ask",
                        &format!(r#","target":"other","ref":"r2"{HOME}"#),
                    ),
                ],
                vec!["lead", "other"],
                1,
            ),
            (
                "a retire that arrives BEFORE a request closes nothing",
                "live",
                vec![retire(GAVE_UP), ask("r1", "hand", HOME)],
                vec!["lead"],
                1,
            ),
            (
                "a request the reply already closed stays closed",
                "live",
                vec![
                    ask("r1", "hand", HOME),
                    event(&at(700), "hand", "reply", r#","target":"lead","ref":"r1""#),
                    retire(GAVE_UP),
                ],
                vec!["lead"],
                0,
            ),
        ];
        each(cases);
    }

    /// What this session may NOT close, in both directions.
    ///
    /// The session half of the key decides whose retire records may close a
    /// request at all, and it is an EQUALITY: a request whose target lives
    /// elsewhere is never closed here, whether or not that target is a stranger
    /// to this roster, and a request recorded cross-session but resolving home
    /// IS closed here. Every other gap leaves the request OPEN, one row each.
    #[test]
    fn a_request_this_session_cannot_judge_is_never_closed_by_it() {
        let cases: [Case; 8] = [
            (
                "absent from this roster is not an answer about another session",
                "live",
                vec![ask("r1", "@far:hand", AWAY)],
                vec!["lead"],
                1,
            ),
            (
                "and neither is this session retiring its own spawned.0",
                "live",
                vec![ask("r1", "@far:hand", AWAY), retire(GAVE_UP)],
                vec!["lead"],
                1,
            ),
            (
                "recorded cross-session but resolving home is judged here",
                "live",
                vec![
                    ask("r1", "hand", &format!(r#"{HOME},"cross_session":true"#)),
                    retire(GAVE_UP),
                ],
                vec!["lead"],
                0,
            ),
            (
                "a retire that names no slot carries no key",
                "live",
                vec![ask("r1", "hand", HOME), retire(r#","target":"hand""#)],
                vec!["lead"],
                1,
            ),
            (
                "nor does a request that names no target slot",
                "live",
                vec![
                    ask("r1", "hand", r#","target_session":"live""#),
                    retire(GAVE_UP),
                ],
                vec!["lead"],
                1,
            ),
            (
                "nor one that names no target session",
                "live",
                vec![
                    ask("r1", "hand", r#","target_slot":"spawned.0""#),
                    retire(GAVE_UP),
                ],
                vec!["lead"],
                1,
            ),
            (
                "a reader that cannot name its own session closes nothing",
                "",
                vec![ask("r1", "hand", HOME), retire(GAVE_UP)],
                vec!["lead"],
                1,
            ),
            (
                "not even against a retire whose slot is empty too",
                "",
                vec![
                    ask("r1", "hand", r#","target_slot":"","target_session":"""#),
                    retire(r#","target":"hand","target_slot":"""#),
                ],
                vec!["lead"],
                1,
            ),
        ];
        each(cases);
    }

    /// A request carrying full routing keys on both ends: `actor` at `akey`,
    /// sent to `to` at `tkey` — each key a prebuilt `"slot":"…","session":"…"`
    /// fragment, so the table stays readable.
    fn keyed_ask(id: &str, action: &str, actor: &str, akey: &str, to: &str, tkey: &str) -> String {
        event(
            &at(900),
            actor,
            action,
            &format!(r#","target":"{to}","ref":"{id}"{akey}{tkey}"#),
        )
    }

    /// How many requests the ledger still holds open, read as `session`.
    fn pending_open(lines: &[String], session: &str) -> usize {
        let events: Vec<Event> = lines
            .iter()
            .map(|line| Event::parse_line(line).expect("a fixture line must be an event"))
            .collect();
        super::open_requests(&events, crate::events::SessionKey::named(session)).len()
    }

    /// Closure by the ASKER's seat: a `retire` naming the slot a request was
    /// SENT FROM closes it, the mirror of the seat it was sent to. Same
    /// forward pass, same session discipline, both ends by routing key.
    ///
    /// The first row is the live shape behind this slice:
    /// `review-20260912T205939Z-67e0024f`, asker at a `spawned.N` slot asking
    /// `main`, asker retired, request stuck open with no record able to close
    /// it and no reply possible.
    #[test]
    fn a_request_is_closed_by_the_retire_of_the_seat_that_sent_it() {
        /// The asker's seat, retired mid-ledger.
        const ASKER_GONE: &str = r#","target":"hand","target_slot":"spawned.1""#;
        /// `hand` at `spawned.1` in this session.
        const ASKER_HOME: &str = r#","actor_slot":"spawned.1","actor_session":"live""#;
        /// `lead` at `main` in this session.
        const LEAD_HOME: &str = r#","target_slot":"main","target_session":"live""#;
        /// A far seat elsewhere, reached cross-session.
        const FAR_AWAY: &str =
            r#","target_slot":"spawned.0","target_session":"elsewhere","cross_session":true"#;
        let home_ask = keyed_ask(
            "review-20260912T205939Z-67e0024f",
            "review",
            "hand",
            ASKER_HOME,
            "lead",
            LEAD_HOME,
        );
        let cases: [(&str, Vec<String>, usize); 7] = [
            (
                "the retire names the slot that sent it, so it closes",
                vec![home_ask.clone(), retire(ASKER_GONE)],
                0,
            ),
            (
                "a retire naming some other slot closes nothing",
                vec![
                    home_ask.clone(),
                    retire(r#","target":"other","target_slot":"spawned.9""#),
                ],
                1,
            ),
            (
                "sharing the retired seat's NAME closes nothing: no actor key is a display, and a display never matches a routed key",
                vec![
                    event(
                        &at(900),
                        "hand",
                        "ask",
                        r#","target":"other","ref":"r1","target_slot":"spawned.7","target_session":"live""#,
                    ),
                    retire(GAVE_UP),
                ],
                1,
            ),
            (
                "a cross-session request read in the caller's log stays open: its target lives elsewhere, so this session never judges it",
                vec![
                    keyed_ask("r1", "ask", "hand", ASKER_HOME, "@far:hand", FAR_AWAY),
                    retire(ASKER_GONE),
                ],
                1,
            ),
            (
                "even against the target slot's own string, read where its session does not match",
                vec![
                    keyed_ask("r1", "ask", "hand", ASKER_HOME, "@far:hand", FAR_AWAY),
                    retire(r#","target":"far","target_slot":"spawned.0""#),
                ],
                1,
            ),
            (
                "a retire that arrives BEFORE the request closes nothing",
                vec![retire(ASKER_GONE), home_ask.clone()],
                1,
            ),
            (
                "a slot handed to a replacement raises nothing: the pass only ever removes",
                vec![
                    home_ask.clone(),
                    retire(ASKER_GONE),
                    event(&at(300), "lead", "spawn", r#","target":"hand""#),
                ],
                0,
            ),
        ];
        for (why, lines, pending) in cases {
            assert_eq!(pending_open(&lines, "live"), pending, "{why}");
        }
    }

    /// The deferral ceiling is fed by the SURVIVING set: a request the retire
    /// closed must not go on making the seat's remaining work look older than
    /// it is, because the ceiling is read off the oldest item still open.
    #[test]
    fn the_oldest_outstanding_moment_forgets_a_retired_seats_request() {
        let lines = vec![
            event(
                &at(900),
                "lead",
                "ask",
                r#","target":"hand","ref":"r1","target_slot":"spawned.0","target_session":"live""#,
            ),
            event(
                &at(300),
                "lead",
                "ask",
                r#","target":"still","ref":"r2","target_slot":"spawned.1","target_session":"live""#,
            ),
        ];
        let raw = owed_in(&lines, "live", &["lead", "hand", "still"], LEAD);
        assert_eq!(raw.requests, 2);
        assert_eq!(
            raw.oldest_epoch,
            Some(NOW.epoch() - 900),
            "both stand, so the older one is the oldest"
        );

        let mut retired = lines.clone();
        retired.push(event(
            &at(600),
            "lead",
            "retire",
            r#","target":"hand","target_slot":"spawned.0""#,
        ));
        let work = owed_in(&retired, "live", &["lead", "still"], LEAD);
        assert_eq!(work.requests, 1);
        assert_eq!(
            work.oldest_epoch,
            Some(NOW.epoch() - 300),
            "the surviving request is the oldest one left"
        );
    }

    /// The OTHER projection of the same sensor, read the way the product reads
    /// it: [`SessionRead::open`] on a real session directory, which is where
    /// the session name comes from and where unanswered requests are counted.
    ///
    /// The second half is the control, and it is the one that matters: the same
    /// ledger, read as a session whose name does not match what the request
    /// recorded, keeps the request pending and keeps raising the attention.
    /// Without it a rule that closed EVERYTHING would pass the first half.
    #[test]
    fn a_session_read_from_disk_closes_a_retired_seats_request_and_no_other() {
        // Older than DEFAULT_UNANSWERED_SECS, so the request is past the age at
        // which it counts as unanswered: this test is about whether it STOPS.
        let ask = |session: &str| {
            event(
                &at(3600),
                "lead",
                "ask",
                &format!(
                    r#","target":"hand","ref":"r1","target_slot":"spawned.0","target_session":"{session}""#
                ),
            )
        };
        let retire = event(
            &at(3000),
            "lead",
            "retire",
            r#","target":"hand","target_slot":"spawned.0""#,
        );

        let home = Scratch::new("reads-its-own-session");
        let name = home
            .0
            .file_name()
            .and_then(|name| name.to_str())
            .expect("the scratch directory is named")
            .to_owned();
        home.events(&[ask(&name)]);
        let before = SessionRead::open(&home.0).expect("the log reads");
        assert_eq!(before.pending.len(), 1, "nobody has answered it yet");
        assert_eq!(
            before.unanswered(NOW, DEFAULT_UNANSWERED_SECS).len(),
            1,
            "and it is old enough to count as unanswered",
        );

        home.events(&[ask(&name), retire.clone()]);
        let after = SessionRead::open(&home.0).expect("the log reads");
        assert!(
            after.pending.is_empty(),
            "the retire closed it, so it is not pending: {:?}",
            after.pending,
        );
        assert_eq!(
            after.unanswered(NOW, DEFAULT_UNANSWERED_SECS).len(),
            0,
            "and a closed request is not unanswered",
        );

        let away = Scratch::new("judges-no-other-session");
        away.events(&[ask("somewhere-else"), retire]);
        let control = SessionRead::open(&away.0).expect("the log reads");
        assert_eq!(
            control.pending.len(),
            1,
            "a request whose target lives elsewhere is not this session's to close",
        );
        assert_eq!(
            control.unanswered(NOW, DEFAULT_UNANSWERED_SECS).len(),
            1,
            "and it remains in the unanswered count",
        );
    }

    /// I-1: a seat is matched on the ROUTING KEY wherever the writer recorded
    /// one, because a display name churns with a rename and a same-name actor
    /// in another session is not us.
    ///
    /// The matrix is [`crate::watchdog::event_is_actor`]'s, not this reader's —
    /// the rows exist so a future flattening back to names fails here rather
    /// than in the fleet.
    #[test]
    fn outstanding_work_is_matched_by_routing_key_and_only_then_by_name() {
        let routed = |extra: &str| {
            vec![event(
                &at(600),
                "claude:renamed",
                "ask",
                &format!(r#","target":"cw","ref":"r1"{extra}"#),
            )]
        };
        let cases: [(&str, Vec<String>, usize); 5] = [
            (
                "this session's main slot, under a churned display name",
                routed(r#","actor_slot":"main","actor_session":"live""#),
                1,
            ),
            (
                "the same slot in ANOTHER session",
                routed(r#","actor_slot":"main","actor_session":"somewhere-else""#),
                0,
            ),
            (
                "this session, ANOTHER slot",
                routed(r#","actor_slot":"worker.0","actor_session":"live""#),
                0,
            ),
            (
                "half a key routes nowhere",
                routed(r#","actor_slot":"main""#),
                0,
            ),
            (
                "a legacy record with no key at all falls back to the name",
                vec![event(
                    &at(600),
                    "lead",
                    "ask",
                    r#","target":"cw","ref":"r1""#,
                )],
                1,
            ),
        ];
        for (why, lines, requests) in cases {
            assert_eq!(
                owed(&lines, &["lead", "cw"], LEAD).requests,
                requests,
                "{why}"
            );
        }

        // And the routed request STOPS deferring once it is answered.
        let mut answered = routed(
            r#","actor_slot":"main","actor_session":"live","target_slot":"worker.0","target_session":"live""#,
        );
        answered.push(event(
            &at(60),
            "cw",
            "reply",
            r#","target":"claude:renamed","ref":"r1","actor_slot":"worker.0","actor_session":"live","target_slot":"main","target_session":"live""#,
        ));
        assert_eq!(
            owed(&answered, &["lead", "cw"], LEAD),
            OwnWork::default(),
            "a closed request defers nothing"
        );
    }

    /// The spawner is matched by the SAME rule. `spawn` records carry no
    /// routing key — the writer omits empty ones — so they take the legacy
    /// display arm, and a spawn by a same-named seat elsewhere is not ours.
    #[test]
    fn a_spawn_is_claimed_by_the_same_identity_rule_as_a_request() {
        let mine = vec![event(&at(900), "lead", "spawn", r#","target":"hand""#)];
        assert_eq!(owed(&mine, &["lead", "hand"], LEAD).spawns, 1);

        let routed_elsewhere = vec![event(
            &at(900),
            "lead",
            "spawn",
            r#","target":"hand","actor_slot":"main","actor_session":"somewhere-else""#,
        )];
        assert_eq!(
            owed(&routed_elsewhere, &["lead", "hand"], LEAD).spawns,
            0,
            "another session's lead spawned it"
        );
    }

    /// A spawn somebody ELSE opened is not lead's outstanding work, and a
    /// `spawn-failed` never opened one at all.
    #[test]
    fn outstanding_work_belongs_to_the_seat_that_opened_it() {
        let lines = [
            event(&at(900), "colead", "spawn", r#","target":"theirs""#),
            event(&at(800), "lead", "spawn-failed", r#","target":"never""#),
            event(&at(700), "colead", "ask", r#","target":"cw","ref":"r9""#),
        ];
        let live = ["lead", "colead", "theirs", "never", "cw"];
        assert_eq!(owed(&lines, &live, LEAD), OwnWork::default());
        let colead = Seat {
            reference: "colead",
            slot: "worker.0",
            ..LEAD
        };
        assert!(
            owed(&lines, &live, colead).outstanding(),
            "theirs is theirs"
        );
    }

    /// The ceiling reads an AGE, so the oldest of the two kinds is the one it
    /// gets, and nothing outstanding is zero rather than a huge number.
    #[test]
    fn the_oldest_outstanding_item_is_the_one_the_ceiling_sees() {
        let lines = [
            event(&at(900), "lead", "spawn", r#","target":"hand""#),
            event(&at(300), "lead", "ask", r#","target":"cw","ref":"r1""#),
        ];
        let work = owed(&lines, &["lead", "hand", "cw"], LEAD);
        assert_eq!(work.requests, 1);
        assert_eq!(work.spawns, 1);
        assert_eq!(work.oldest_secs(NOW.epoch()), 900, "the spawn, not the ask");
        assert_eq!(
            OwnWork::default().oldest_secs(NOW.epoch()),
            0,
            "nothing outstanding trips no ceiling"
        );
        assert_eq!(
            work.reason(0).as_deref(),
            Some("waiting on 1 request, 1 spawn"),
            "singular is earned"
        );
    }

    /// S4: a message a PEER delivered is not a declaration of this seat's, so
    /// it cannot reset the idle episode the watchdog keys off.
    #[test]
    fn a_peers_delivered_message_is_not_this_seats_declaration() {
        let lines = [
            event(
                &at(900),
                "lead",
                "state",
                r#","ref":"working","summary":"gating the slice""#,
            ),
            event(&at(60), "cw", "send", r#","target":"lead""#),
            event(&at(30), "cw", "reply", r#","target":"lead","ref":"r1""#),
        ];
        let events: Vec<Event> = lines
            .iter()
            .map(|line| Event::parse_line(line).expect("a fixture line must be an event"))
            .collect();
        let newest = latest_declaration_in(&events, "s", "main", "lead").expect("the declaration");
        assert_eq!(
            newest.ts.epoch(),
            NOW.epoch() - 900,
            "lead's own state event stays the newest declaration"
        );
        assert!(
            latest_declaration_in(&events, "s", "spawned.0", "cw").is_none(),
            "a peer that only delivered has declared nothing"
        );
    }

    #[test]
    fn pending_requests_are_reported_oldest_first() {
        let lines = [
            event(&at(600), "a:x", "ask", r#","target":"b:y","ref":"newer""#),
            event(&at(7200), "a:x", "ask", r#","target":"b:y","ref":"older""#),
        ];
        let read = read(&lines);
        assert_eq!(
            read.pending
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["older", "newer"]
        );
    }

    /// The roster every scratch session uses unless it needs another.
    const META: &str = "mode=local\norigin=/src\nwork_dir=/src\nseat.main=lead\nprofile.main=claude\nharness_session.main=e795c9e9\n";

    fn running() -> SessionRuntime {
        SessionRuntime::new(Status::Running)
    }

    #[test]
    fn effort_resume_listing_producer_attaches_owned_record_and_damage_by_slot() {
        use crate::effort::{Damage, Record, Stored};
        const VALID: &str = "v1 applied slot:main base:xhigh low:high at:80 ep:1700000000 sid:11111111-1111-4111-8111-111111111111 agent:lead tool:codex launch:tok-1 pid:42 conv:22222222-2222-4222-8222-222222222222 profile:custom client:- model:gpt-6.1-sol win:weekly/~/10080/1700000000/1700000100";
        let scratch = Scratch::new("effp2-list-producer");
        for (rows, expected) in [
            (
                format!("effort.main={VALID}\n"),
                Stored::Present(Record::parse(VALID).expect("literal record")),
            ),
            ("effort.main\n".into(), Stored::Damaged(Damage::Bare)),
            (
                format!("effort.main={VALID}\neffort.main={VALID}\n"),
                Stored::Damaged(Damage::Duplicated),
            ),
            ("effort.spawned.0=other\n".into(), Stored::Absent),
        ] {
            scratch.meta(&format!("{META}{rows}"));
            let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(
                entry.agents.len(),
                1,
                "optional family does not doubt the roster"
            );
            assert_eq!(
                entry.agents[0].effort.as_ref().unwrap_or(&Stored::Absent),
                &expected
            );
        }
    }

    #[test]
    fn sc_509b_a_session_whose_meta_will_not_read_is_degraded() {
        // Meta absence is real loss: mode, origin, work_dir, goal and the roster.
        let scratch = Scratch::new("nometa");
        let entry = entry_for(
            &scratch.0,
            "no-meta-here",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert!(entry.degraded);
        assert_eq!(entry.name, "no-meta-here", "identity survives");
        assert_eq!(entry.status, Status::Running);
        assert_eq!(entry.mode, None, "never fabricated");
        assert!(entry.agents.is_empty());
    }

    #[test]
    fn sc_509b_a_readable_empty_roster_is_complete_and_quiet() {
        // A readable meta naming zero agents enumerates an empty roster, which is
        // distinct from a missing meta — that loses the roster itself.
        for (meta_text, why) in [
            (String::new(), "an empty file"),
            (
                "mode=local\norigin=/src\nwork_dir=/src\n".to_owned(),
                "context but no roster",
            ),
            (
                "agent_bin.main=claude\n".to_owned(),
                "a binary with no identity",
            ),
        ] {
            let scratch = Scratch::new("rosterless");
            scratch.meta(&meta_text);
            let entry = entry_for(
                &scratch.0,
                "empty",
                &running(),
                NOW,
                DEFAULT_UNANSWERED_SECS,
            );
            assert!(!entry.degraded, "{why}");
            assert!(entry.agents.is_empty(), "{why}");
            assert_eq!(
                entry.to_json().get("agents"),
                Some(&crate::json::Value::Arr(vec![])),
                "{why}: agents stays an array"
            );
            assert_eq!(entry.to_json().get("degraded"), None, "{why}");
            assert_eq!(
                entry.to_json().get("attention"),
                Some(&crate::json::Value::Null),
                "{why}: exact quiet"
            );
        }
    }

    #[test]
    fn sc_509b_a_malformed_line_makes_absent_meta_members_unreadable() {
        let scratch = Scratch::new("unattributed-meta-loss");
        scratch.meta(
            "mode=local\nthis line has no equals sign\nseat.main=lead\nprofile.main=claude\n",
        );
        let entry = entry_for(
            &scratch.0,
            "damaged",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );

        let value = entry.to_json();
        assert!(entry.degraded);
        assert_eq!(
            value.get("origin"),
            None,
            "the malformed line could have been the absent origin"
        );
        assert_eq!(
            value.get("work_dir"),
            None,
            "the malformed line could have been the absent work_dir"
        );
        assert_eq!(
            value.get("goal"),
            None,
            "the malformed line could have been the absent goal"
        );
    }

    #[test]
    fn sc_405g_branch_preserves_legacy_healthy_and_degraded_shapes_pending_a_source_slice() {
        let healthy = Scratch::new("branch-observation-healthy");
        healthy.meta(META);
        let empty_roster = Scratch::new("branch-observation-empty-roster");
        empty_roster.meta("mode=local\n");
        let degraded = Scratch::new("branch-observation-degraded");
        degraded.meta(
            "mode=local\nthis line has no equals sign\nseat.main=lead\nprofile.main=claude\n",
        );
        // Unimplemented observation is not a new degradation fact.
        let healthy = entry_for(&healthy.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        let empty_roster = entry_for(
            &empty_roster.0,
            "empty",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        let degraded = entry_for(
            &degraded.0,
            "damaged",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert_eq!(
            healthy.to_json().get("branch"),
            Some(&crate::json::Value::Null),
            "healthy legacy bytes survive until the branch source slice"
        );
        assert!(
            !healthy.degraded,
            "unimplemented branch observation is not loss"
        );
        assert_eq!(empty_roster.agents, Vec::new());
        assert!(!empty_roster.degraded);
        assert_eq!(
            empty_roster.to_json().get("branch"),
            Some(&crate::json::Value::Null),
            "a readable empty roster keeps the healthy legacy branch bytes"
        );
        assert_eq!(
            degraded.to_json().get("branch"),
            None,
            "degraded legacy rows omit an absent branch"
        );
        assert!(degraded.degraded);
    }

    #[test]
    fn sc_509b_a_malformed_line_keeps_the_roster_unenumerable() {
        let scratch = Scratch::new("malformed-roster-completeness");
        scratch.meta("seat.main=lead\nprofile.main=claude\nthis line has no equals sign\n");
        let entry = entry_for(
            &scratch.0,
            "damaged",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        let value = entry.to_json();

        assert!(entry.degraded);
        assert_eq!(
            value.get("needs_attention"),
            Some(&crate::json::Value::Bool(false))
        );
        assert_eq!(
            value.get("attention"),
            None,
            "a malformed line may name another roster member, so quiet is inexact"
        );
        assert_eq!(value.get("attention_rank"), None);
    }

    #[test]
    fn sc_509b_an_unknown_meta_key_does_not_make_the_roster_incomplete() {
        let scratch = Scratch::new("unknown-meta-key-roster");
        scratch.meta("seat.main=lead\nprofile.main=claude\nfuture_meta_key=permitted\n");
        let entry = entry_for(
            &scratch.0,
            "tolerated",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        let value = entry.to_json();

        assert!(!entry.degraded);
        assert_eq!(value.get("attention"), Some(&crate::json::Value::Null));
        assert_eq!(
            value.get("attention_rank"),
            Some(&crate::json::Value::Num(0))
        );
    }

    #[test]
    fn sc_509b_a_duplicate_agent_key_makes_quiet_attention_inexact() {
        let scratch = Scratch::new("duplicate-agent-roster");
        scratch.meta(
            "seat.main=lead\nprofile.main=claude\nseat.main=replacement\nprofile.main=claude\n",
        );
        let entry = entry_for(
            &scratch.0,
            "damaged",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        let value = entry.to_json();

        assert!(entry.degraded);
        assert_eq!(
            value.get("needs_attention"),
            Some(&crate::json::Value::Bool(false))
        );
        assert_eq!(value.get("attention"), None);
        assert_eq!(value.get("attention_rank"), None);
    }

    #[test]
    fn a_meta_that_carries_only_a_v1_roster_lists_with_no_agents_and_says_why() {
        // At the LISTING grain: a v1 session is still listed — it keeps its
        // name, status, mode and goal — but it has no agents this ae will
        // serve, and the loss is VISIBLE. A silent empty
        // roster would read exactly like a healthy session that has none.
        let scratch = Scratch::new("legacyroster");
        scratch.meta(concat!(
            "mode=local\n",
            "origin=/src\n",
            "goal=finish the thing\n",
            "agent.main=claude:lead:e795c9e9\n",
        ));
        let entry = entry_for(
            &scratch.0,
            "legacy",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert!(entry.agents.is_empty(), "no seat comes from a v1 row");
        assert!(entry.degraded, "and the loss reaches the JSON");
        assert_eq!(entry.mode.as_deref(), Some("local"), "the rest still reads");
        assert_eq!(entry.goal.as_deref(), Some("finish the thing"));
        // The CONTROL that makes the assertion mean something: a healthy
        // session whose roster is genuinely empty is NOT degraded, so a v1
        // session and an agentless one cannot be confused.
        let empty = Scratch::new("emptyroster");
        empty.meta("mode=local\norigin=/src\ngoal=finish the thing\n");
        let entry = entry_for(&empty.0, "empty", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert!(entry.agents.is_empty());
        assert!(!entry.degraded, "an empty roster is not damage");
    }

    #[test]
    fn sc_405k_a_meta_that_names_one_agent_is_not_rosterless() {
        // The neighbour of the case above: one agent is a roster.
        let scratch = Scratch::new("oneagent");
        scratch.meta("seat.main=lead\nprofile.main=claude\n");
        let entry = entry_for(
            &scratch.0,
            "small",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert!(!entry.degraded);
        assert_eq!(entry.agents.len(), 1);
    }

    #[test]
    fn sc_520_a_skipped_malformed_record_degrades_the_session() {
        let scratch = Scratch::new("malformed");
        scratch.meta(META);
        fs::write(
            scratch.0.join("events.jsonl"),
            format!("{}\nnot an event\n", event(&at(10), "lead", "done", "")),
        )
        .expect("writing a fixture");
        let entry = entry_for(
            &scratch.0,
            "damaged",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert!(entry.degraded, "loss must reach the public JSON");
        assert_eq!(
            entry.last_active_epoch,
            Some(NOW.epoch() - 10),
            "the model retains its partially read fact"
        );
        assert_eq!(
            entry.to_json().get("last_active_epoch"),
            None,
            "but the incomplete event source may not publish a stale current value"
        );
    }

    #[test]
    fn sc_509b_incomplete_events_omit_partial_current_members() {
        let scratch = Scratch::new("partial-events");
        scratch.meta(META);
        scratch.events(&[
            event(&at(600), "lead", "goal", ""),
            event(&at(300), "lead", "state", r#","ref":"blocked""#),
            "not an event".to_owned(),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        let value = entry.to_json();
        let Some(crate::json::Value::Arr(agents)) = value.get("agents") else {
            panic!("the readable roster stays present");
        };

        assert_eq!(entry.goal_set_epoch, Some(NOW.epoch() - 600));
        assert_eq!(entry.last_active_epoch, Some(NOW.epoch() - 300));
        assert_eq!(entry.agents[0].state.as_deref(), Some("blocked"));
        assert_eq!(value.get("goal_set_epoch"), None);
        assert_eq!(value.get("last_active_epoch"), None);
        assert_eq!(agents[0].get("state"), None);
        assert_eq!(agents[0].get("reason"), None);
        assert_eq!(value.get("attention"), None);
        assert_eq!(value.get("attention_rank"), None);
        assert_eq!(
            value.get("needs_attention"),
            Some(&crate::json::Value::Bool(true))
        );
    }

    /// R3/R4 on the read side: a fresh `waiting-agent` claims nobody; one past
    /// `idle_nudge_secs * OWN_WORK_AGE_CAP` is exactly `blocked`; the RAW
    /// declaration stays visible either way.
    #[test]
    fn a_waiting_agent_declaration_escalates_only_past_the_ceiling() {
        let declaration = |scratch: &Scratch, age: i64| {
            scratch.meta(META);
            scratch.events(&[event(
                &at(age),
                "lead",
                "state",
                r#","ref":"waiting-agent","summary":"waiting on colead's re-review""#,
            )]);
            entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS)
        };

        let fresh = declaration(&Scratch::new("waiting-agent-fresh"), 1_199);
        assert_eq!(fresh.agents[0].state.as_deref(), Some("waiting-agent"));
        assert!(fresh.agents[0].wait_progress.is_some());
        assert_eq!(fresh.agents[0].reason, None, "fresh claims nobody");
        assert!(!fresh.agents[0].ceiling, "fresh is not past its ceiling");
        assert_eq!(fresh.attention, None, "and adds no session marker");

        let escalated = declaration(&Scratch::new("waiting-agent-escalated"), 1_200);
        assert_eq!(
            escalated.agents[0].state.as_deref(),
            Some("waiting-agent"),
            "the declaration itself stays visible"
        );
        assert_eq!(escalated.agents[0].reason, Some(Reason::Blocked));
        assert!(
            escalated.agents[0].ceiling,
            "the declared half is past its ceiling"
        );
        assert_eq!(escalated.attention, Some(Reason::Blocked));

        // The ceiling follows the session's PINNED cadence, the same row the
        // watchdog reads: 60 * 4 = 240s.
        let pinned = Scratch::new("waiting-agent-pinned");
        pinned.meta(&format!("{META}idle_nudge_secs=60\n"));
        pinned.events(&[event(
            &at(300),
            "lead",
            "state",
            r#","ref":"waiting-agent","summary":"waiting on colead's re-review""#,
        )]);
        let entry = entry_for(&pinned.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.attention, Some(Reason::Blocked));
    }

    /// BLOCKER 1: the daemon honours `waiting-agent` only while nothing newer
    /// ENDS it (the reply to one of the agent's own asks, the human, or its own
    /// re-declaration), so the read side must not age a superseded declaration
    /// into a human claim. The raw state stays visible; the attention
    /// contribution does not.
    #[test]
    fn a_superseded_waiting_agent_never_escalates() {
        let scratch = Scratch::new("waiting-agent-superseded");
        scratch.meta(META);
        scratch.events(&[
            event(
                &at(2_100),
                "lead",
                "ask",
                r#","ref":"ae-20260829T040000Z-0000c0de","target":"colead""#,
            ),
            event(
                &at(2_000),
                "lead",
                "state",
                r#","ref":"waiting-agent","summary":"waiting on colead's re-review""#,
            ),
            // A newer relevant event: colead answers that ask. The daemon ends
            // its quiet hold on exactly this, whatever the declaration's age.
            event(
                &at(10),
                "colead",
                "reply",
                r#","ref":"ae-20260829T040000Z-0000c0de","target":"lead","summary":"answered, go on""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].state.as_deref(),
            Some("waiting-agent"),
            "the raw declaration remains visible"
        );
        assert_eq!(
            entry.agents[0].reason, None,
            "a superseded declaration claims nobody, however old"
        );
        assert_eq!(entry.attention, None, "and adds no session marker");

        // The agent's OWN later chasing ends nothing: it still escalates.
        let own = Scratch::new("waiting-agent-own-event");
        own.meta(META);
        own.events(&[
            event(
                &at(2_000),
                "lead",
                "state",
                r#","ref":"waiting-agent","summary":"waiting on colead's re-review""#,
            ),
            event(
                &at(10),
                "lead",
                "memo",
                r#","ref":"arch","summary":"back on it""#,
            ),
        ]);
        let entry = entry_for(&own.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
        assert_eq!(entry.attention, Some(Reason::Blocked));

        // A watchdog nudge is a FOOTPRINT, not news: it is walked past, so the
        // declaration it was asking about still escalates.
        let nudged = Scratch::new("waiting-agent-nudged");
        nudged.meta(META);
        nudged.events(&[
            event(
                &at(2_000),
                "lead",
                "state",
                r#","ref":"waiting-agent","summary":"waiting on colead's re-review""#,
            ),
            event(
                &at(10),
                "watchdog",
                "nudge",
                r#","target":"lead","summary":"idle 20m""#,
            ),
        ]);
        let entry = entry_for(&nudged.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.attention,
            Some(Reason::Blocked),
            "a nudge must not end the hold it was asking about"
        );
    }

    /// T7: `ae list` reads the walk's table. A peer's message, the seat's own
    /// traffic and the watchdog's own records leave `waiting-agent` standing,
    /// so it still escalates; the human through a chat bridge, a reply to the
    /// seat's own ask and its own re-declaration end it.
    #[test]
    fn a_waiting_agent_outlives_its_peers_but_not_the_human_or_itself() {
        let held = Some(Reason::Blocked);
        let to_lead = r#","target":"lead""#;
        let answer = |id: &str| format!(r#","ref":"{id}","target":"lead""#);
        let (mine, other) = (answer("ae-1"), answer("ae-9"));
        for (tag, actor, action, extra, attention) in [
            ("peer", "colead", "send", to_lead, held),
            ("human", "telegram:42", "send", to_lead, None),
            ("redeclared", "lead", "state", r#","ref":"working""#, None),
            ("own-memo", "lead", "memo", r#","ref":"arch""#, held),
            ("own-reply", "lead", "reply", r#","ref":"ae-7""#, held),
            ("answer", "colead", "reply", &mine, None),
            ("foreign", "colead", "reply", &other, held),
            ("sweep", "watchdog", "sweep-nudge", to_lead, held),
            ("advisory", "watchdog", "quota-advisory", to_lead, held),
            ("checkpoint", "watchdog", "quota-checkpoint", to_lead, held),
            ("modal", "watchdog", "human-prompt", to_lead, held),
        ] {
            let scratch = Scratch::new(&format!("waiting-agent-{tag}"));
            scratch.meta(META);
            scratch.events(&[
                event(
                    &at(2_000),
                    "lead",
                    "state",
                    r#","ref":"waiting-agent","summary":"waiting on colead's re-review""#,
                ),
                event(&at(20), "lead", "ask", r#","ref":"ae-1","target":"colead""#),
                event(&at(10), actor, action, extra),
            ]);
            let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.attention, attention, "{tag}");
        }
    }

    #[test]
    fn challenge_and_abandonment_use_the_daemons_currency_rule_on_read_surfaces() {
        for action in ["done-challenge", "delivery-abandoned"] {
            for state in ["done", "waiting-user", "waiting-agent", "blocked"] {
                // An abandoned delivery is a matching wait's own footprint;
                // foreign to every other state, like a crossed challenge.
                let daemon = match (action, state) {
                    (_, "done") => Some(crate::watchdog::QuietKind::Done),
                    ("delivery-abandoned", "waiting-agent") => {
                        Some(crate::watchdog::QuietKind::WaitingAgent)
                    }
                    ("delivery-abandoned", "blocked") => Some(crate::watchdog::QuietKind::Blocked),
                    _ => None,
                };
                let scratch = Scratch::new(&format!("currency-{action}-{state}"));
                scratch.meta(&format!(
                    "{META}launch_id.main=launch-1\ndone_confirmations=2\n"
                ));
                scratch.events(&[
                    event(
                        &at(2_000),
                        "lead",
                        "state",
                        &format!(r#","ref":"{state}""#),
                    ),
                    event(
                        &at(10),
                        "watchdog",
                        action,
                        r#","target":"lead","ref":"launch-1","target_slot":"main","target_session":"live","summary":"refused: busy pane; confirmation 1/2""#,
                    ),
                ]);
                let events = SessionRead::open(&scratch.0).expect("events read").events;
                let found = crate::watchdog::latest_relevant_event(&events, "live", "main", "lead")
                    .expect("declaration remains selected");
                assert_eq!(
                    crate::watchdog::quiet_reason(&found),
                    daemon,
                    "{action}/{state}"
                );
                let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
                assert_eq!(entry.agents[0].state.as_deref(), Some(state));
                if state == "waiting-agent" {
                    // Abandoned preserves wait currency, so the over-age
                    // declaration escalates; a crossed challenge still clears.
                    let want = match action {
                        "delivery-abandoned" => Some(Reason::Blocked),
                        _ => None,
                    };
                    assert_eq!(entry.agents[0].reason, want, "read side consumes currency");
                }
                if state == "done" {
                    assert!(entry.agents[0].done_progress.is_some());
                }
            }
        }

        let lapsed = Scratch::new("currency-lapsed-done");
        lapsed.meta(&format!(
            "{META}launch_id.main=launch-1\ndone_confirmations=2\n"
        ));
        lapsed.events(&[
            event(&at(2_000), "lead", "state", r#","ref":"done""#),
            event(
                &at(400),
                "watchdog",
                "done-challenge",
                r#","target":"lead","ref":"launch-1","target_slot":"main","target_session":"live""#,
            ),
        ]);
        let entry = entry_for(&lapsed.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert!(matches!(
            entry.agents[0].done_progress,
            Some(crate::watchdog::DoneProgress::Lapsed { .. })
        ));
        let shown = crate::listing::table(&[&entry]);
        assert!(shown.contains("finished (unconfirmed 0/2, lapsed) · no reason given · "));
        assert!(shown.contains(" · observed:unknown"));
    }

    #[test]
    fn a_wait_challenge_surfaces_wait_progress_on_the_read_side() {
        let scratch = Scratch::new("wait-progress-read");
        scratch.meta(&format!(
            "{META}launch_id.main=launch-1\ndone_confirmations=2\n"
        ));
        scratch.events(&[
            event(&at(2_000), "lead", "state", r#","ref":"blocked""#),
            event(
                &at(100),
                "watchdog",
                "wait-challenge",
                r#","target":"lead","ref":"launch-1","target_slot":"main","target_session":"live","summary":"blocked confirmation 1/2""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert!(matches!(
            entry.agents[0].wait_progress,
            Some(crate::watchdog::WaitProgress::Challenged { .. })
        ));
        assert!(crate::listing::table(&[&entry]).contains("needs you (blocked) (unconfirmed 0/2)"));
        assert_eq!(entry.agents[0].to_json().get("wait_progress"), None);

        let later = Timestamp::from_epoch(NOW.epoch() + 400);
        let entry = entry_for(
            &scratch.0,
            "live",
            &running(),
            later,
            DEFAULT_UNANSWERED_SECS,
        );
        assert!(
            crate::listing::table(&[&entry])
                .contains("needs you (blocked) (unconfirmed 0/2, lapsed)")
        );
    }

    /// BLOCKER 1, routing half: a rename-back history (live → oldname → live)
    /// must not let the oldname incarnation's `working` stand in for the live
    /// seat's news OR its currency proof. The read side and the daemon's own
    /// classifier select the SAME declaration — live's `waiting-agent` — so
    /// they cannot split into "read escalates / daemon yields".
    #[test]
    fn the_read_side_and_the_daemon_select_the_same_declaration_after_a_rename_back() {
        let scratch = Scratch::new("rename-back-currency");
        scratch.meta(META);
        scratch.events(&[
            event(
                &at(2_000),
                "lead",
                "state",
                r#","ref":"waiting-agent","summary":"on colead","actor_slot":"main","actor_session":"live""#,
            ),
            event(
                &at(10),
                "lead",
                "state",
                r#","ref":"working","actor_slot":"main","actor_session":"oldname""#,
            ),
        ]);
        let events = SessionRead::open(&scratch.0)
            .expect("the fixture events read")
            .events;
        // The ONE owner: oldname's declaration is not live's news.
        let found = crate::watchdog::latest_relevant_event(&events, "live", "main", "lead")
            .expect("live's declaration is relevant");
        assert!(found.is_own);
        assert_eq!(found.event.reference.as_deref(), Some("waiting-agent"));
        assert_eq!(
            crate::watchdog::quiet_reason(&found),
            Some(crate::watchdog::QuietKind::WaitingAgent),
            "the daemon's half judges the same declaration"
        );
        // And the read side consumes that owner: past the ceiling, blocked.
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].state.as_deref(), Some("waiting-agent"));
        assert_eq!(entry.attention, Some(Reason::Blocked));
    }

    /// The case routing-only selection cannot see: routing CORRECT, actor
    /// DISPLAY STALE. The owner says own, the classifier consumes the verdict,
    /// and the read side agrees — a display re-derivation would call it
    /// inbound news and split read from daemon.
    #[test]
    fn read_and_daemon_agree_when_the_actor_display_is_stale() {
        let scratch = Scratch::new("stale-display-currency");
        scratch.meta(META);
        scratch.events(&[event(
            &at(2_000),
            "old-lead",
            "state",
            r#","ref":"waiting-agent","summary":"on colead","actor_slot":"main","actor_session":"live""#,
        )]);
        let events = SessionRead::open(&scratch.0)
            .expect("the fixture events read")
            .events;
        let found = crate::watchdog::latest_relevant_event(&events, "live", "main", "lead")
            .expect("the routing key selects it");
        assert!(found.is_own, "routing wins over the stale display");
        assert_eq!(
            crate::watchdog::quiet_reason(&found),
            Some(crate::watchdog::QuietKind::WaitingAgent),
            "the daemon's half reads the verdict, not the display"
        );
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].state.as_deref(), Some("waiting-agent"));
        assert_eq!(
            entry.attention,
            Some(Reason::Blocked),
            "the read side escalates the same record"
        );
    }

    /// IMPORTANT 2: a pin that exists and cannot be used FAILS CLOSED. The
    /// read side claims NO ceiling (no escalation) and names the withheld fact
    /// as degraded — it does not invent the 300 s default the daemon refuses
    /// to start with.
    #[test]
    fn an_unusable_idle_nudge_pin_withholds_escalation_and_names_the_gap() {
        for (tag, pin) in [
            ("malformed", "idle_nudge_secs=soon\n"),
            ("doubled", "idle_nudge_secs=60\nidle_nudge_secs=60\n"),
        ] {
            let scratch = Scratch::new(&format!("waiting-agent-pin-{tag}"));
            scratch.meta(&format!("{META}{pin}"));
            // Past every ceiling, so an invented 300 would escalate.
            scratch.events(&[event(
                &at(2_000),
                "lead",
                "state",
                r#","ref":"waiting-agent","summary":"on colead""#,
            )]);
            let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(
                entry.agents[0].state.as_deref(),
                Some("waiting-agent"),
                "{tag}: the declaration stays visible"
            );
            assert_eq!(entry.agents[0].reason, None, "{tag}: no ceiling is claimed");
            assert_eq!(entry.attention, None, "{tag}: hence no marker");
            assert!(entry.degraded, "{tag}: the gap is NAMED, not hidden");
        }

        // The positive control: an ABSENT row takes the documented default and
        // escalates, so the fail-closed path is about unusable pins only.
        let absent = Scratch::new("waiting-agent-pin-absent");
        absent.meta(META);
        absent.events(&[event(
            &at(2_000),
            "lead",
            "state",
            r#","ref":"waiting-agent","summary":"on colead""#,
        )]);
        let entry = entry_for(&absent.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.attention, Some(Reason::Blocked));
        assert!(!entry.degraded);
    }

    #[test]
    fn sc_509b_runtime_dead_stays_exact_when_a_malformed_ledger_tail_is_lost() {
        let scratch = Scratch::new("runtime-dead-with-event-loss");
        scratch.meta(META);
        scratch.events(&["not an event".to_owned()]);
        let runtime = SessionRuntime {
            status: Status::Running,
            branch: None,
            agents: vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: None,
                alert: Some(Reason::Dead),
                observed: crate::harness_state::HarnessState::Unknown,
            }],
        };
        let entry = entry_for(&scratch.0, "live", &runtime, NOW, DEFAULT_UNANSWERED_SECS);
        let value = entry.to_json();
        let Some(crate::json::Value::Arr(agents)) = value.get("agents") else {
            panic!("the readable roster remains present");
        };

        assert!(entry.degraded);
        assert_eq!(entry.attention, Some(Reason::Dead));
        assert_eq!(value.get_str("attention"), Some("dead"));
        assert_eq!(
            value.get("attention_rank"),
            Some(&crate::json::Value::Num(Reason::Dead.rank()))
        );
        assert_eq!(agents[0].get_str("reason"), Some("dead"));
        assert!(
            crate::listing::table(&[&entry]).contains("attn:dead"),
            "the human surface shares the exactness predicate"
        );
        assert!(
            crate::listing::table(&[&entry]).contains("unknown"),
            "event loss keeps the declared-state cell unknown"
        );
    }

    /// The rendering guard agrees with git on every name git has a verdict for.
    #[test]
    fn the_branch_guard_matches_git_s_own_verdicts() {
        // (name, git check-ref-format --branch says valid)
        let measured = [
            ("main", true),
            ("release@2026", true),
            ("feature=api", true),
            ("fix.123", true),
            ("feature/a-b_1.2+x", true),
            ("@", true),
            ("a~b", false),
            ("a^b", false),
            ("a:b", false),
            ("a?b", false),
            ("a*b", false),
            ("a[b", false),
            ("a\\b", false),
            ("a b", false),
            ("a..b", false),
            ("-rf", false),
            ("a/", false),
            ("/a", false),
            ("a//b", false),
            ("a@{0}", false),
            ("a.lock", false),
            (".lock", false),
            ("a.b.lock", false),
            ("a.LOCK", true),
            ("lock", true),
            ("a.locket", true),
            ("a.", false),
        ];
        for (name, git_accepts) in measured {
            assert_eq!(
                super::safe_branch(name).is_some(),
                git_accepts,
                "{name:?}: the guard must agree with git check-ref-format --branch"
            );
        }

        // The one deliberate divergence, and the reason for it.
        for hostile in ["caf\u{e9}", "a\u{202e}b", "\u{4f60}\u{597d}"] {
            assert_eq!(
                super::safe_branch(hostile),
                None,
                "non-ASCII is refused even where git would accept it: a bidi \
                 override reorders every character after it on the line"
            );
        }
    }

    /// A hostile `HEAD` cannot reach the terminal.
    #[test]
    fn a_hostile_head_renders_no_branch_rather_than_its_bytes() {
        let root = std::env::temp_dir().join(format!("ae-head-inject-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let repo = root.join("repo");
        fs::create_dir_all(repo.join(".git")).expect("a git dir");

        let hostile = [
            (
                "ref: refs/heads/a\u{1b}[31mRED",
                "an ANSI escape repaints the terminal",
            ),
            (
                "ref: refs/heads/a\rOVERWRITE",
                "a carriage return overwrites the line",
            ),
            (
                "ref: refs/heads/a\nfake  running  /evil",
                "a newline forges a whole row",
            ),
            ("ref: refs/heads/a\u{7}bell", "a control byte is not a name"),
            ("ref: refs/heads/../../etc/passwd", "dot-dot is refused"),
            (
                "ref: refs/heads/-rf",
                "a leading dash could be read as a flag",
            ),
            (
                "ref: refs/heads/a b",
                "a space would split a whitespace-parsed cell",
            ),
            ("ref: refs/heads/", "an empty name is not a name"),
            ("ref: refs/heads//a", "an empty leading segment"),
            ("ref: refs/heads/a//b", "an empty interior segment"),
            ("not a ref and not a hex object id", "an unparseable head"),
            // The earlier guard trimmed first and then counted lines, so both of these
            // normalised to one line and were accepted — the repair erased the evidence.
            ("\nref: refs/heads/main\n", "a LEADING blank line"),
            ("\n\nref: refs/heads/main\n", "two leading blank lines"),
            ("ref: refs/heads/main\n\n", "an EXTRA trailing blank line"),
            (
                "ref: refs/heads/main\n\nref: refs/heads/other\n",
                "a second ref line",
            ),
            ("ref: refs/heads/main\r\n", "carriage-return framing"),
            ("\rref: refs/heads/main", "a leading carriage return"),
        ];
        for (content, why) in hostile {
            fs::write(repo.join(".git/HEAD"), content).expect("HEAD");
            assert_eq!(
                super::branch_at(&repo),
                None,
                "{why}: {content:?} must not render"
            );
        }

        // The guard must not have swallowed the ordinary cases with them.
        for (content, expected) in [
            ("ref: refs/heads/main", "main"),
            ("ref: refs/heads/main\n", "main"),
            ("ref: refs/heads/feature/a-b_1.2+x\n", "feature/a-b_1.2+x"),
            // Both accepted by `git check-ref-format --branch`, and both rejected by the
            // first version of this guard.
            ("ref: refs/heads/release@2026\n", "release@2026"),
            ("ref: refs/heads/feature=api\n", "feature=api"),
            ("ref: refs/heads/fix.123\n", "fix.123"),
        ] {
            fs::write(repo.join(".git/HEAD"), content).expect("HEAD");
            assert_eq!(
                super::branch_at(&repo).as_deref(),
                Some(expected),
                "a legitimate ref still renders"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    /// The branch read, in all three shapes it meets in the wild.
    #[test]
    fn the_branch_is_read_from_an_ordinary_clone_a_worktree_and_a_detached_head() {
        let root = std::env::temp_dir().join(format!("ae-branch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        // 1. Ordinary clone: `.git` is a directory.
        let clone = root.join("clone");
        fs::create_dir_all(clone.join(".git")).expect("a git dir");
        fs::write(clone.join(".git/HEAD"), "ref: refs/heads/rust-rewrite\n").expect("HEAD");
        assert_eq!(
            super::branch_at(&clone).as_deref(),
            Some("rust-rewrite"),
            "an ordinary clone reports its branch"
        );

        // A slashed branch keeps every slash after the refs/heads/ prefix.
        fs::write(clone.join(".git/HEAD"), "ref: refs/heads/feature/nested\n").expect("HEAD");
        assert_eq!(
            super::branch_at(&clone).as_deref(),
            Some("feature/nested"),
            "only the refs/heads/ prefix is stripped"
        );

        // 2.
        let real = root.join("real-git-dir");
        fs::create_dir_all(&real).expect("the pointed-to dir");
        fs::write(real.join("HEAD"), "ref: refs/heads/worktree-branch\n").expect("HEAD");
        let worktree = root.join("worktree");
        fs::create_dir_all(&worktree).expect("a worktree");
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", real.display()),
        )
        .expect("the pointer file");
        assert_eq!(
            super::branch_at(&worktree).as_deref(),
            Some("worktree-branch"),
            "a worktree follows its gitdir pointer"
        );

        // 3.
        fs::write(
            clone.join(".git/HEAD"),
            "b6a492748114f89533d8b4629fe3c20048879cc0\n",
        )
        .expect("HEAD");
        assert_eq!(
            super::branch_at(&clone).as_deref(),
            Some("b6a4927"),
            "a detached head renders the short object id"
        );

        // 4.
        assert_eq!(super::branch_at(&root).as_deref(), None, "no .git is None");
        assert_eq!(
            super::branch_at(&root.join("absent")).as_deref(),
            None,
            "a vanished work tree is None, never an error"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sc_017q_unknown_liveness_does_not_erase_a_handed_in_reason() {
        let scratch = Scratch::new("reason-with-unknown-pane");
        scratch.meta(META);
        let runtime = SessionRuntime {
            status: Status::Running,
            branch: None,
            agents: vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: None,
                alert: Some(Reason::Blocked),
                observed: crate::harness_state::HarnessState::Unknown,
            }],
        };
        let entry = entry_for(&scratch.0, "live", &runtime, NOW, DEFAULT_UNANSWERED_SECS);

        assert_eq!(entry.agents[0].alive, None);
        assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
        assert_eq!(entry.attention, Some(Reason::Blocked));
    }

    #[test]
    fn sc_017q_stopped_liveness_does_not_manufacture_an_agent_reason() {
        let scratch = Scratch::new("stopped-without-reason");
        scratch.meta(META);
        let entry = entry_for(
            &scratch.0,
            "stopped",
            &SessionRuntime::new(Status::Stopped),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );

        assert_eq!(entry.agents[0].alive, Some(false));
        assert_eq!(entry.agents[0].reason, None);
        assert_eq!(entry.attention, None);
        assert_eq!(
            entry.to_json().get("attention"),
            Some(&crate::json::Value::Null)
        );
        assert!(
            !crate::listing::table(&[&entry]).contains("attn:"),
            "liveness never manufactures an attention class"
        );
    }

    #[test]
    fn sc_509b_an_unreadable_event_log_costs_the_declared_state_and_nothing_else() {
        // The roster came from the meta, which read fine.
        let scratch = Scratch::new("badlog");
        scratch.meta(META);
        fs::create_dir_all(scratch.0.join("events.jsonl")).expect("a directory in its place");
        let entry = entry_for(
            &scratch.0,
            "damaged",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert!(entry.degraded, "an existing log that will not read is loss");
        assert_eq!(entry.agents.len(), 1, "the roster survives");
        assert_eq!(entry.agents[0].reference, "lead");
        assert_eq!(
            entry.agents[0].state, None,
            "but its declared state is gone"
        );
        assert_eq!(entry.last_active_epoch, None);
        assert_eq!(entry.mode.as_deref(), Some("local"));
    }

    #[test]
    fn sc_405e_a_shape_the_reader_could_not_take_still_degrades() {
        // Each is a VALUE the reader could not accept, unlike a key it ignores.
        for (meta_text, why) in [
            (
                format!("{META}this line has no equals sign\n"),
                "malformed line",
            ),
            (format!("{META}goal=first\ngoal=second\n"), "duplicate key"),
            (
                format!("{META}agent.worker.0=justanalias\n"),
                "malformed roster value",
            ),
        ] {
            let scratch = Scratch::new("badshape");
            scratch.meta(&meta_text);
            let entry = entry_for(&scratch.0, "odd", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert!(entry.degraded, "{why}");
        }
    }

    #[test]
    fn sc_405d_and_e_an_unknown_key_beside_a_malformed_one_still_degrades() {
        // The predicate is per-KIND, not "any anomaly" and not "no anomaly".
        let scratch = Scratch::new("mixedanomalies");
        scratch.meta(&format!(
            "{META}ae_path=/usr/local/bin/ae\nno equals here\n"
        ));
        let entry = entry_for(&scratch.0, "odd", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert!(entry.degraded);
    }

    #[test]
    fn sc_017g_amended_unanswered_is_a_session_fact_and_never_an_agent_reason() {
        // A pending ask is a PAIR fact with no owning agent, so no agents[].reason
        // ever reads "unanswered". It has a separate quiet session count.
        let scratch = Scratch::new("unansweredrollup");
        scratch.meta(META);
        scratch.events(&[event(
            &at(7200),
            "lead",
            "ask",
            r#","target":"coworker","ref":"ae-1""#,
        )]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.attention, None,
            "debt is outside the attention rollup"
        );
        assert_eq!(entry.unanswered, Some(1), "debt stays visible");
        assert!(!entry.needs_attention(), "no human action is implied");
        assert!(
            entry.agents.iter().all(|agent| agent.reason.is_none()),
            "and no agent owns it"
        );
    }

    #[test]
    fn sc_405b_and_c_the_meta_fills_the_context_fields_and_the_roster() {
        let scratch = Scratch::new("filled");
        scratch.meta(concat!(
            "mode=worktree\n",
            "origin=/home/c/projects/ae\n",
            "work_dir=/home/c/.ae/worktrees/x\n",
            "goal=ship the login flow\n",
            "seat.main=lead\nprofile.main=claude\nharness_session.main=e795c9e9\n",
            "agent_bin.main=claude\n",
            "seat.worker.0=coworker\nprofile.worker.0=codex\n",
        ));
        scratch.events(&[event(&at(900), "lead", "done", "")]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);

        assert!(!entry.degraded);
        assert_eq!(entry.mode.as_deref(), Some("worktree"));
        assert_eq!(entry.origin.as_deref(), Some("/home/c/projects/ae"));
        assert_eq!(entry.work_dir.as_deref(), Some("/home/c/.ae/worktrees/x"));
        assert_eq!(entry.goal.as_deref(), Some("ship the login flow"));
        assert_eq!(entry.last_active_epoch, Some(NOW.epoch() - 900));
        assert_eq!(entry.main_agent.as_deref(), Some("lead"));

        assert_eq!(entry.agents.len(), 2);
        assert_eq!(entry.agents[0].reference, "lead");
        assert_eq!(entry.agents[0].alias, "claude");
        assert_eq!(entry.agents[0].name, "lead");
        assert_eq!(entry.agents[0].session_id.as_deref(), Some("e795c9e9"));
        assert_eq!(entry.agents[1].reference, "coworker");
        assert_eq!(entry.agents[1].session_id, None);
    }

    #[test]
    fn frozen_meta_version_reaches_the_human_entry_but_not_the_digest() {
        let scratch = Scratch::new("human-version");
        scratch.meta(&format!("{META}ae_version=0.2.1\n"));
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);

        assert_eq!(entry.ae_version.as_deref(), Some("0.2.1"));
        assert_eq!(
            entry.to_json().get("ae_version"),
            None,
            "frozen's digest never carried the human-subline version"
        );
    }

    #[test]
    fn a_session_that_never_set_a_goal_has_no_goal_epoch() {
        let scratch = Scratch::new("nogoal");
        scratch.meta(META);
        scratch.events(&[event(&at(60), "lead", "done", "")]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.goal_set_epoch, None);
    }

    #[test]
    fn sc_510c_an_agent_s_declared_state_reaches_the_digest() {
        let scratch = Scratch::new("declared");
        scratch.meta(META);
        scratch.events(&[
            event(&at(3600), "lead", "state", r#","ref":"working""#),
            event(&at(600), "lead", "state", r#","ref":"blocked""#),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].state.as_deref(),
            Some("blocked"),
            "the LATEST"
        );
        assert_eq!(
            entry.agents[0].reason,
            Some(Reason::Blocked),
            "blocked is one of the two self-declared attention reasons"
        );
        assert_eq!(entry.attention, Some(Reason::Blocked), "and it rolls up");
    }

    #[test]
    fn sc_017g_working_and_done_are_states_but_not_reasons() {
        for declared in ["working", "done"] {
            let scratch = Scratch::new(&format!("state-{declared}"));
            scratch.meta(META);
            scratch.events(&[event(
                &at(600),
                "lead",
                "state",
                &format!(r#","ref":"{declared}""#),
            )]);
            let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.agents[0].state.as_deref(), Some(declared));
            assert_eq!(entry.agents[0].reason, None, "{declared}");
            assert_eq!(entry.attention, None, "{declared}");
        }
    }

    #[test]
    fn sc_511b_a_state_event_matches_its_agent_by_routing_key_when_it_carries_one() {
        // FIXTURE ORDER IS THE INSTRUMENT: the events that must NOT match are
        // the NEWEST, so latest-wins cannot rescue a matcher that accepts them.
        let scratch = Scratch::new("routedstate");
        scratch.meta(META);
        scratch.events(&[
            // Should win: this session's main slot, under a churned display name.
            event(
                &at(900),
                "claude:renamed",
                "state",
                r#","ref":"waiting-user","actor_slot":"main","actor_session":"live""#,
            ),
            // Same slot, ANOTHER session.
            event(
                &at(600),
                "lead",
                "state",
                r#","ref":"blocked","actor_slot":"main","actor_session":"somewhere-else""#,
            ),
            // This session, ANOTHER slot.
            event(
                &at(300),
                "lead",
                "state",
                r#","ref":"done","actor_slot":"worker.0","actor_session":"live""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].state.as_deref(),
            Some("waiting-user"),
            "neither half of the routing key alone identifies an agent"
        );
        assert_eq!(entry.agents[0].reason, Some(Reason::WaitingUser));
    }

    #[test]
    fn sc_405j_a_partial_routing_key_identifies_nobody() {
        // Half a key is a key, and half a key routes nowhere.
        for partial in [
            r#","ref":"blocked","actor_slot":"main""#,
            r#","ref":"blocked","actor_session":"live""#,
        ] {
            let scratch = Scratch::new("partialkey");
            scratch.meta(META);
            scratch.events(&[event(&at(600), "lead", "state", partial)]);
            let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.agents[0].state, None, "{partial}");
        }
    }

    #[test]
    fn sc_405j_an_event_with_no_routing_key_at_all_still_matches_by_display_name() {
        // Every pre-routing-key event in an existing log looks like this.
        let scratch = Scratch::new("displayonly");
        scratch.meta(META);
        scratch.events(&[event(&at(600), "lead", "state", r#","ref":"blocked""#)]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].state.as_deref(), Some("blocked"));
    }

    #[test]
    fn sc_980_a_watchdog_alert_arrives_typed_and_outranks_a_self_declaration() {
        // Alert discrimination is an INPUT at this seam, never free text this
        // reader parses.
        let scratch = Scratch::new("alert");
        scratch.meta(META);
        scratch.events(&[event(&at(600), "lead", "state", r#","ref":"blocked""#)]);
        let runtime = SessionRuntime {
            status: Status::Running,
            branch: Some("feature/login".to_owned()),
            agents: vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: Some(false),
                alert: Some(Reason::Dead),
                observed: crate::harness_state::HarnessState::Unknown,
            }],
        };
        let entry = entry_for(&scratch.0, "live", &runtime, NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Dead));
        assert_eq!(
            entry.agents[0].state.as_deref(),
            Some("blocked"),
            "both are reported"
        );
        assert_eq!(entry.agents[0].alive, Some(false));
        assert_eq!(entry.attention, Some(Reason::Dead));
        assert_eq!(
            entry.branch.as_deref(),
            Some("feature/login"),
            "branch input"
        );
    }

    #[test]
    fn sc_017q_an_agent_the_runtime_never_mentions_is_unknown_rather_than_dead() {
        // An agent no observation ever mentions is UNKNOWN, never dead: absence
        // of evidence is not evidence of absence.
        let scratch = Scratch::new("noruntime");
        scratch.meta(META);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].alive, None, "unknown, never dead");
        assert_eq!(
            entry.agents[0].reason, None,
            "and an unknown agent does not manufacture an attention reason"
        );
    }

    #[test]
    fn sc_017q_the_session_grain_constrains_the_agent_grain_in_one_direction() {
        // Not a free Cartesian product: a stopped session proves every roster agent
        // dead, an unknown one leaves every agent unknown, and only a running session
        // defers to the pane observation.
        let scratch = Scratch::new("grain");
        scratch.meta(META);
        for (status, expected, why) in [
            (
                Status::Stopped,
                Some(false),
                "proven absent takes its panes with it",
            ),
            (
                Status::Unknown,
                None,
                "nothing observed about the session, nothing about its panes",
            ),
            (
                Status::Running,
                None,
                "running defers to a pane observation, and there was none",
            ),
        ] {
            let entry = entry_for(
                &scratch.0,
                "s",
                &SessionRuntime::new(status),
                NOW,
                DEFAULT_UNANSWERED_SECS,
            );
            assert_eq!(entry.agents[0].alive, expected, "{status:?}: {why}");
        }
    }

    #[test]
    fn sc_017q_a_running_session_permits_all_three_agent_answers() {
        let scratch = Scratch::new("all-three");
        scratch.meta(META);
        for (observed, expected) in [
            (Some(true), Some(true)),
            (Some(false), Some(false)),
            (None, None),
        ] {
            let mut runtime = SessionRuntime::new(Status::Running);
            runtime.agents = vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: observed,
                alert: None,
                observed: crate::harness_state::HarnessState::Unknown,
            }];
            let entry = entry_for(&scratch.0, "s", &runtime, NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.agents[0].alive, expected, "observed {observed:?}");
        }
    }

    #[test]
    fn the_session_rollup_takes_the_most_actionable_reason_across_agents() {
        let scratch = Scratch::new("rollup");
        scratch.meta(concat!(
            "mode=local\norigin=/src\nwork_dir=/src\n",
            "seat.main=lead\nprofile.main=claude\n",
            "seat.worker.0=coworker\nprofile.worker.0=codex\n",
        ));
        scratch.events(&[
            event(&at(600), "lead", "state", r#","ref":"blocked""#),
            event(&at(600), "coworker", "state", r#","ref":"waiting-user""#),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
        assert_eq!(entry.agents[1].reason, Some(Reason::WaitingUser));
        assert_eq!(
            entry.attention,
            Some(Reason::WaitingUser),
            "waiting-user outranks blocked"
        );
    }

    #[test]
    fn an_unanswered_request_never_displaces_a_more_actionable_agent_reason() {
        let scratch = Scratch::new("unanswered-vs-dead");
        scratch.meta(META);
        scratch.events(&[event(
            &at(7200),
            "lead",
            "ask",
            r#","target":"coworker","ref":"ae-1""#,
        )]);
        let runtime = SessionRuntime {
            status: Status::Running,
            branch: None,
            agents: vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: Some(true),
                alert: Some(Reason::Dead),
                observed: crate::harness_state::HarnessState::Unknown,
            }],
        };
        let entry = entry_for(&scratch.0, "live", &runtime, NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.attention, Some(Reason::Dead));
    }

    #[test]
    fn a_malformed_line_is_carried_out_of_the_read_rather_than_hidden() {
        let scratch = Scratch::new("skipped");
        fs::write(
            scratch.0.join("events.jsonl"),
            format!("{}\nnot an event\n", event(&at(10), "a:x", "done", "")),
        )
        .expect("writing a fixture");
        let read = SessionRead::open(&scratch.0).expect("the container reads");
        assert_eq!(read.skipped.len(), 1);
        assert_eq!(
            read.last_active,
            Some(Timestamp::from_epoch(NOW.epoch() - 10))
        );
    }

    // ---- the alert-derived evidence class ----------------------------------

    /// Two agents, so a test can prove an alert reaches the one it names and
    /// only that one.
    const PAIR_META: &str = "mode=local\nseat.main=high\nprofile.main=fake\nharness_session.main=pending\nseat.worker.0=low\nprofile.worker.0=fake\nharness_session.worker.0=pending\n";

    /// The corpus's own alert bytes at the ruled grain: the summary a real watchdog
    /// wrote, and the class the targeted agent owns.
    const CORPUS_ALERTS: [(&str, Reason); 3] = [
        ("agent process dead — dropped to shell", Reason::Dead),
        (
            "max nudges reached (no recent events), needs attention",
            Reason::Stale,
        ),
        ("throttled for 10s — may need attention", Reason::Throttled),
    ];

    #[test]
    fn sc_509c_an_alert_naming_an_agent_as_target_is_that_agents_own_reason() {
        // The defect this closes: every one of these rendered `reason: null` beside a
        // session `attention` naming the same class, so the digest said a session
        // needed a human and named no owner.
        for (summary, want) in CORPUS_ALERTS {
            let scratch = Scratch::new("alertderived");
            scratch.meta(META);
            scratch.events(&[event(
                &at(600),
                "_watchdog",
                "alert",
                &format!(r#","target":"lead","summary":"{summary}""#),
            )]);
            let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.agents[0].reason, Some(want), "{summary:?}");
            assert_eq!(
                entry.attention,
                Some(want),
                "and the session marker is the rollup over it, not a second derivation"
            );
        }
    }

    #[test]
    fn sc_509c_an_alert_reaches_only_the_agent_it_names() {
        // A session-level reason with no owner, and a reason smeared across the
        // roster, are the same error inverted.
        let scratch = Scratch::new("alertone");
        scratch.meta(PAIR_META);
        scratch.events(&[event(
            &at(600),
            "_watchdog",
            "alert",
            r#","target":"high","summary":"agent process dead — dropped to shell""#,
        )]);
        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reference, "high");
        assert_eq!(entry.agents[0].reason, Some(Reason::Dead));
        assert_eq!(entry.agents[1].reference, "low");
        assert_eq!(entry.agents[1].reason, None, "no carrier names low");
        assert_eq!(entry.attention, Some(Reason::Dead));
    }

    #[test]
    fn sc_509c_each_agent_owns_its_own_class_and_the_session_takes_the_worst() {
        // The nudges are the instrument: they sit between the alerts and name the
        // worker as TARGET, so a matcher reading an inbound event as recovery would
        // clear the very alert that follows them.
        let scratch = Scratch::new("deadoverstale");
        scratch.meta(PAIR_META);
        scratch.events(&[
            event(
                &at(900),
                "_watchdog",
                "alert",
                r#","target":"high","summary":"agent process dead — dropped to shell""#,
            ),
            event(
                &at(600),
                "watchdog",
                "nudge",
                r#","target":"low","summary":"no recent events, no recent ae activity""#,
            ),
            event(
                &at(300),
                "watchdog",
                "nudge",
                r#","target":"low","summary":"no recent events, no recent ae activity""#,
            ),
            event(
                &at(60),
                "_watchdog",
                "alert",
                r#","target":"low","summary":"max nudges reached (no recent events), needs attention""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Dead));
        assert_eq!(entry.agents[1].reason, Some(Reason::Stale));
        assert_eq!(
            entry.attention,
            Some(Reason::Dead),
            "the session marker is the most actionable of the two, not the newest"
        );
    }

    #[test]
    fn sc_509c_the_agents_own_later_event_supersedes_the_alert() {
        // An alert is a claim about a moment, and the ledger keeps claiming it
        // forever.
        let scratch = Scratch::new("superseded");
        scratch.meta(PAIR_META);
        scratch.events(&[
            event(
                &at(900),
                "_watchdog",
                "alert",
                r#","target":"high","summary":"agent process dead — dropped to shell""#,
            ),
            event(
                &at(300),
                "high",
                "ask",
                r#","target":"low","ref":"ae-1","summary":"still here""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].reason, None,
            "an agent that spoke after the alert is not dead"
        );
        assert_eq!(entry.attention, None);
    }

    #[test]
    fn sc_509c_the_agents_own_event_before_the_alert_does_not_rescue_it() {
        // The mirror of the rule above, and the one a `!=` in the wrong place satisfies.
        let scratch = Scratch::new("notrescued");
        scratch.meta(PAIR_META);
        scratch.events(&[
            event(
                &at(900),
                "high",
                "ask",
                r#","target":"low","ref":"ae-1","summary":"working""#,
            ),
            event(
                &at(300),
                "_watchdog",
                "alert",
                r#","target":"high","summary":"agent process dead — dropped to shell""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Dead));
    }

    #[test]
    fn sc_509c_an_inbound_event_after_the_alert_is_not_recovery() {
        // Only the agent can prove it is back.
        for (actor, action) in [("watchdog", "nudge"), ("low", "send")] {
            let scratch = Scratch::new("inbound");
            scratch.meta(PAIR_META);
            scratch.events(&[
                event(
                    &at(900),
                    "_watchdog",
                    "alert",
                    r#","target":"high","summary":"agent process dead — dropped to shell""#,
                ),
                event(
                    &at(300),
                    actor,
                    action,
                    r#","target":"high","summary":"anyone there?""#,
                ),
            ]);
            let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(
                entry.agents[0].reason,
                Some(Reason::Dead),
                "{actor}/{action}"
            );
        }
    }

    /// #189: a usage limit the watchdog raised AFTER the seat's declaration
    /// replaces the declared half, so `blocked` — or a `waiting-agent` past
    /// its ceiling — cannot hide it; one the declaration came after is gone.
    #[test]
    fn a_limit_newer_than_the_declaration_replaces_it_and_an_older_one_does_not() {
        let limit = |ago: i64| {
            let summary = "vendor usage limit reached — waits for a reset or a re-login";
            let extra = format!(r#","target":"lead","summary":"{summary}""#);
            event(&at(ago), "_watchdog", "limit", &extra)
        };
        let state = |ago: i64, state: &str| {
            event(&at(ago), "lead", "state", &format!(r#","ref":"{state}""#))
        };
        let read = |lines: &[String], alert: Option<Reason>| {
            let scratch = Scratch::new("limit-over-declared");
            scratch.meta(META);
            scratch.events(lines);
            let mut runtime = running();
            runtime.agents = vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: Some(true),
                alert,
                observed: crate::harness_state::HarnessState::Unknown,
            }];
            entry_for(&scratch.0, "live", &runtime, NOW, DEFAULT_UNANSWERED_SECS)
        };
        for (lines, alert, want) in [
            (
                vec![state(7_200, "waiting-agent"), limit(7_050)],
                None,
                Reason::Limit,
            ),
            (
                vec![state(600, "blocked")],
                Some(Reason::Limit),
                Reason::Limit,
            ),
            (
                vec![limit(900), state(600, "blocked")],
                None,
                Reason::Blocked,
            ),
        ] {
            let entry = read(&lines, alert);
            assert_eq!(entry.agents[0].reason, Some(want), "{lines:?} {alert:?}");
            let table = crate::listing::table(&[&entry]);
            assert_eq!(table.contains(" limit"), want == Reason::Limit, "{table}");
        }
    }

    /// The limit cell names an auto reseat attempt still open in the seat's
    /// current episode, and nothing once that attempt has ended.
    #[test]
    fn a_limited_seat_says_so_while_its_auto_reseat_attempt_is_open() {
        let key = at(900);
        let limit = event(&key, "watchdog", "limit", r#","target":"lead""#);
        let watchdog = |ago: i64, action: &str| {
            event(
                &at(ago),
                "watchdog",
                action,
                &format!(r#","target":"lead","ref":"{key}""#),
            )
        };
        let attempt = watchdog(600, "auto-reseat");
        for (lines, open) in [
            (vec![limit.clone(), attempt.clone()], true),
            (
                vec![
                    limit.clone(),
                    attempt.clone(),
                    watchdog(500, "auto-reseat-failed"),
                ],
                false,
            ),
            (vec![limit.clone()], false),
        ] {
            let scratch = Scratch::new("auto-reseat-open");
            scratch.meta(META);
            scratch.events(&lines);
            let mut runtime = running();
            runtime.agents = vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: Some(true),
                alert: Some(Reason::Limit),
                observed: crate::harness_state::HarnessState::Unknown,
            }];
            let entry = entry_for(&scratch.0, "live", &runtime, NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.agents[0].auto_reseat_open, open, "{lines:?}");
            let table = crate::listing::table(&[&entry]);
            assert_eq!(
                table.contains("needs you (usage limit) · auto-reseat in flight"),
                open,
                "{table}"
            );
        }
    }

    /// The seat's limit cell names what the vendor refused when the newest
    /// raising `limit` record is an account block, and stays the usage limit
    /// cell for a usage limit or any record that carries no kind.
    #[test]
    fn a_limited_seat_names_the_kind_of_its_newest_limit_record() {
        let limit = |ago: i64, summary: String| {
            let extra = format!(r#","target":"lead","summary":"{summary}""#);
            event(&at(ago), "_watchdog", "limit", &extra)
        };
        let billing = |ago| {
            limit(
                ago,
                format!(
                    "{} — Billing verification failed",
                    crate::events::LIMIT_BILLING
                ),
            )
        };
        let account = |ago| {
            limit(
                ago,
                format!("{} — monthly quota", crate::events::LIMIT_ACCOUNT),
            )
        };
        let usage = |ago| {
            limit(
                ago,
                format!("{} — waits for a reset", crate::events::LIMIT_USAGE),
            )
        };
        for (lines, kind, cell) in [
            (
                vec![billing(900)],
                Some(crate::vendorblock::Kind::Billing),
                "needs you (billing)",
            ),
            (
                vec![account(900)],
                Some(crate::vendorblock::Kind::Account),
                "needs you (account)",
            ),
            (vec![usage(900)], None, "needs you (usage limit)"),
            // The newest raising record decides: a usage limit after a block
            // says usage, a block after a usage limit says the block.
            (
                vec![billing(900), usage(600)],
                None,
                "needs you (usage limit)",
            ),
            (
                vec![usage(900), account(600)],
                Some(crate::vendorblock::Kind::Account),
                "needs you (account)",
            ),
        ] {
            let scratch = Scratch::new("limit-kind");
            scratch.meta(META);
            scratch.events(&lines);
            let mut runtime = running();
            runtime.agents = vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: Some(true),
                alert: Some(Reason::Limit),
                observed: crate::harness_state::HarnessState::Unknown,
            }];
            let entry = entry_for(&scratch.0, "live", &runtime, NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.agents[0].reason, Some(Reason::Limit), "{lines:?}");
            assert_eq!(entry.agents[0].block, kind, "{lines:?}");
            let table = crate::listing::table(&[&entry]);
            assert!(table.contains(cell), "{cell}: {table}");
        }
    }

    #[test]
    fn sc_509c_a_watchdog_clear_after_the_alert_retracts_it() {
        // The watchdog owns its own retractions, so a clear ends the scan
        // without the agent having to speak.
        for clear in ["alert-cleared", "throttle-cleared"] {
            let scratch = Scratch::new("cleared");
            scratch.meta(PAIR_META);
            scratch.events(&[
                event(
                    &at(900),
                    "_watchdog",
                    "alert",
                    r#","target":"high","summary":"throttled for 10s — may need attention""#,
                ),
                event(
                    &at(300),
                    "_watchdog",
                    clear,
                    r#","target":"high","summary":"throttling cleared after 3 cycles""#,
                ),
            ]);
            let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.agents[0].reason, None, "{clear}");
            assert_eq!(entry.attention, None, "{clear}");
        }
    }

    #[test]
    fn sc_509c_an_older_alert_survives_a_newer_one_being_absent() {
        // An ancient alert under a long quiet log is still the newest thing
        // said ABOUT the agent.
        let scratch = Scratch::new("ancient");
        scratch.meta(PAIR_META);
        let mut lines = vec![event(
            &at(100_000),
            "_watchdog",
            "alert",
            r#","target":"high","summary":"agent process dead — dropped to shell""#,
        )];
        for age in (100..900).step_by(100) {
            lines.push(event(
                &at(age),
                "low",
                "memo",
                r#","ref":"design","summary":"somebody else's traffic""#,
            ));
        }
        scratch.events(&lines);
        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Dead));
    }

    #[test]
    fn a_launch_boundary_supersedes_only_older_watchdog_alerts() {
        for (summary, reason) in CORPUS_ALERTS {
            for (alert_age, expected) in [(900, None), (300, Some(reason))] {
                let scratch = Scratch::new("launchboundary");
                scratch.meta(&format!("started={}\n{PAIR_META}", NOW.epoch() - 600));
                scratch.events(&[event(
                    &at(alert_age),
                    "_watchdog",
                    "alert",
                    &format!(r#","target":"high","summary":"{summary}""#),
                )]);
                let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
                assert_eq!(
                    entry.agents[0].reason, expected,
                    "{summary:?}, alert age {alert_age}"
                );
                assert_eq!(
                    entry.attention, expected,
                    "{summary:?}, alert age {alert_age}"
                );
            }
        }
    }

    #[test]
    fn a_spawn_time_is_neither_the_session_start_nor_an_attention_boundary() {
        let scratch = Scratch::new("spawn-not-session-start");
        let session_start = NOW.epoch() - 900;
        let spawn_start = NOW.epoch() - 300;
        scratch.meta(&format!(
            "launch_time.main={session_start}\nlaunch_time.spawned.0={spawn_start}\n{PAIR_META}"
        ));
        scratch.events(&[event(
            &at(600),
            "_watchdog",
            "alert",
            r#","target":"high","summary":"agent process dead — dropped to shell""#,
        )]);

        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.started_epoch, Some(session_start));
        assert_eq!(entry.agents[0].reason, Some(Reason::Dead));
        assert_eq!(entry.attention, Some(Reason::Dead));
    }

    #[test]
    fn current_runtime_dead_still_outranks_an_older_durable_alert() {
        let scratch = Scratch::new("launchboundary-runtime");
        scratch.meta(&format!("started={}\n{PAIR_META}", NOW.epoch() - 600));
        scratch.events(&[event(
            &at(900),
            "_watchdog",
            "alert",
            r#","target":"high","summary":"agent process dead — dropped to shell""#,
        )]);
        let runtime = SessionRuntime {
            status: Status::Running,
            branch: None,
            agents: vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: Some(false),
                alert: Some(Reason::Dead),
                observed: crate::harness_state::HarnessState::Unknown,
            }],
        };
        let entry = entry_for(&scratch.0, "pair", &runtime, NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Dead));
        assert_eq!(entry.attention, Some(Reason::Dead));
    }

    #[test]
    fn sc_405j_an_alert_addressed_by_routing_key_reaches_its_slot_and_no_other() {
        // FIXTURE ORDER IS THE INSTRUMENT, as in the declared-state test above.
        let scratch = Scratch::new("routedalert");
        scratch.meta(PAIR_META);
        scratch.events(&[
            // Should win: this session's main slot, under a churned name.
            event(
                &at(900),
                "_watchdog",
                "alert",
                concat!(
                    r#","target":"fake:renamed","summary":"agent process dead — dropped to shell""#,
                    r#","target_slot":"main","target_session":"pair""#,
                ),
            ),
            // Same slot, ANOTHER session.
            event(
                &at(600),
                "_watchdog",
                "alert",
                concat!(
                    r#","target":"high","summary":"throttled for 10s — may need attention""#,
                    r#","target_slot":"main","target_session":"somewhere-else""#,
                ),
            ),
            // This session, ANOTHER slot.
            event(
                &at(300),
                "_watchdog",
                "alert",
                concat!(
                    r#","target":"high","summary":"max nudges reached, needs attention""#,
                    r#","target_slot":"worker.0","target_session":"pair""#,
                ),
            ),
        ]);
        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].reason,
            Some(Reason::Dead),
            "neither half of the routing key alone addresses an agent"
        );
        assert_eq!(
            entry.agents[1].reason,
            Some(Reason::Stale),
            "and the worker.0 alert lands on worker.0"
        );
    }

    #[test]
    fn sc_405j_an_alert_with_half_a_routing_key_addresses_nobody() {
        // Half a key that says main-slot-of-nowhere must not fall through to the
        // display name it also carries.
        for partial in [
            r#","target_slot":"main""#,
            r#","target_session":"pair""#,
            r#","target_slot":"","target_session":"pair""#,
        ] {
            let scratch = Scratch::new("partialalert");
            scratch.meta(PAIR_META);
            scratch.events(&[event(
                &at(600),
                "_watchdog",
                "alert",
                &format!(
                    r#","target":"high","summary":"agent process dead — dropped to shell"{partial}"#
                ),
            )]);
            let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.agents[0].reason, None, "{partial}");
        }
    }

    #[test]
    fn the_cross_session_spelling_of_this_sessions_agent_is_still_this_sessions_agent() {
        // `@<session>:<agent>` is the form the helpers pass through, so a locally
        // addressed record can wear it — and a foreign session's must not match.
        let scratch = Scratch::new("crosssession");
        scratch.meta(PAIR_META);
        scratch.events(&[event(
            &at(600),
            "_watchdog",
            "alert",
            r#","target":"@pair:high","summary":"agent process dead — dropped to shell""#,
        )]);
        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Dead));

        let other = Scratch::new("crosssessionforeign");
        other.meta(PAIR_META);
        other.events(&[event(
            &at(600),
            "_watchdog",
            "alert",
            r#","target":"@elsewhere:high","summary":"agent process dead — dropped to shell""#,
        )]);
        let entry = entry_for(&other.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].reason, None,
            "another session's agent of the same name is another agent"
        );
    }

    #[test]
    fn sc_509c_the_ledger_order_decides_when_a_clock_disagrees_with_it() {
        // BOTH CROSSED DIRECTIONS in one test, so neither can regress alone.
        let alert = r#","target":"high","summary":"agent process dead — dropped to shell""#;
        let spoke = r#","ref":"working","summary":"an independently clocked agent""#;

        // Appended LAST, stamped EARLIER: the alert stands.
        let late_alert = Scratch::new("ledgerlatealert");
        late_alert.meta(PAIR_META);
        late_alert.events(&[
            event(&at(300), "high", "state", spoke),
            event(&at(900), "_watchdog", "alert", alert),
        ]);
        let entry = entry_for(
            &late_alert.0,
            "pair",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert_eq!(
            entry.agents[0].reason,
            Some(Reason::Dead),
            "an alert appended after the agent's own record is the newer claim, \
             whatever clock stamped it"
        );

        // Mirrored: the agent speaks LAST and is stamped EARLIER, so nothing
        // stands.
        let late_recovery = Scratch::new("ledgerlaterecovery");
        late_recovery.meta(PAIR_META);
        late_recovery.events(&[
            event(&at(300), "_watchdog", "alert", alert),
            event(&at(900), "high", "state", spoke),
        ]);
        let entry = entry_for(
            &late_recovery.0,
            "pair",
            &running(),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        assert_eq!(
            entry.agents[0].reason, None,
            "and an agent that spoke last has recovered, whatever clock stamped it"
        );
    }

    #[test]
    fn two_decisive_records_at_one_instant_are_settled_by_the_later_one() {
        // A reader reaches for a tie-break here and there is deliberately none: the
        // later APPEND wins because it is the later record.
        let scratch = Scratch::new("tie");
        scratch.meta(PAIR_META);
        let same = at(600);
        scratch.events(&[
            event(
                &same,
                "_watchdog",
                "alert",
                r#","target":"high","summary":"agent process dead — dropped to shell""#,
            ),
            event(
                &same,
                "_watchdog",
                "alert-cleared",
                r#","target":"high","summary":"back""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, None);
    }

    #[test]
    fn sc_509c_an_agent_with_no_carrier_stays_null_beside_a_session_that_needs_a_human() {
        // One alert, one self-declaration, one aged unanswered ask between two
        // OTHER agents.
        const FOUR: &str = concat!(
            "mode=local\nseat.main=high\nprofile.main=fake\nharness_session.main=pending\nseat.worker.0=low\nprofile.worker.0=fake\nharness_session.worker.0=pending\n",
            "seat.worker.1=third\nprofile.worker.1=fake\nharness_session.worker.1=pending\nseat.worker.2=asker\nprofile.worker.2=fake\nharness_session.worker.2=pending\n",
        );
        let scratch = Scratch::new("competing");
        scratch.meta(FOUR);
        scratch.events(&[
            event(
                &at(900),
                "_watchdog",
                "alert",
                r#","target":"high","summary":"agent process dead — dropped to shell""#,
            ),
            event(
                &at(600),
                "low",
                "state",
                r#","ref":"waiting-user","summary":"asked the human""#,
            ),
            event(
                &at(100_000),
                "asker",
                "ask",
                r#","target":"third","ref":"ae-never-answered","summary":"a question""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "four", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Dead), "alert-derived");
        assert_eq!(
            entry.agents[1].reason,
            Some(Reason::WaitingUser),
            "self-declared"
        );
        assert_eq!(
            entry.agents[2].reason, None,
            "the TARGET of an unanswered ask owns nothing: unanswered is a pair fact"
        );
        assert_eq!(entry.agents[3].reason, None, "and neither does the asker");
        assert_eq!(entry.attention, Some(Reason::Dead));
    }

    #[test]
    fn sc_509c_a_handed_in_alert_and_a_ledger_alert_are_one_fact_in_one_rollup() {
        // A handed-in typed reason and the ledger route are not competing, and
        // neither silences the other.
        let scratch = Scratch::new("bothroutes");
        scratch.meta(PAIR_META);
        scratch.events(&[event(
            &at(600),
            "_watchdog",
            "alert",
            r#","target":"low","summary":"throttled for 10s — may need attention""#,
        )]);
        let runtime = SessionRuntime {
            status: Status::Running,
            branch: None,
            agents: vec![AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: Some(true),
                alert: Some(Reason::Stale),
                observed: crate::harness_state::HarnessState::Unknown,
            }],
        };
        let entry = entry_for(&scratch.0, "pair", &runtime, NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].reason,
            Some(Reason::Stale),
            "the handed-in reason still reaches its slot"
        );
        assert_eq!(
            entry.agents[1].reason,
            Some(Reason::Throttled),
            "and the ledger's alert still reaches the other"
        );
        assert_eq!(entry.attention, Some(Reason::Stale));
    }

    #[test]
    fn sc_509c_a_throttled_action_reaches_the_agent_it_names() {
        // A `throttled` action names its owner in `target` and its contribution in
        // the action itself, so no summary is read.
        let scratch = Scratch::new("throttledaction");
        scratch.meta(PAIR_META);
        scratch.events(&[
            event(
                &at(900),
                "high",
                "state",
                r#","ref":"blocked","summary":"the higher-rank declaration""#,
            ),
            event(
                &at(600),
                "_watchdog",
                "throttled",
                r#","target":"low","summary":"upstream throttling detected — pausing nudges""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
        assert_eq!(entry.agents[1].reason, Some(Reason::Throttled));
        assert_eq!(
            entry.attention,
            Some(Reason::Blocked),
            "blocked outranks throttled, and the NEWER record does not win the rollup"
        );
    }

    #[test]
    fn sc_509c_a_throttled_action_is_cleared_and_superseded_like_any_other_carrier() {
        // Currentness belongs to the CARRIER CLASS, not to the `alert` action, so both
        // ways a verdict stops being current are proven against `throttled` too.
        for ending in [
            // The watchdog retracts it.
            event(
                &at(300),
                "_watchdog",
                "throttle-cleared",
                r#","target":"low","summary":"throttling cleared after 3 cycles""#,
            ),
            // The agent itself speaks: recovery.
            event(
                &at(300),
                "low",
                "memo",
                r#","ref":"notes","summary":"back""#,
            ),
        ] {
            let scratch = Scratch::new("throttledended");
            scratch.meta(PAIR_META);
            scratch.events(&[
                event(
                    &at(900),
                    "_watchdog",
                    "throttled",
                    r#","target":"low","summary":"upstream throttling detected""#,
                ),
                ending.clone(),
            ]);
            let entry = entry_for(&scratch.0, "pair", &running(), NOW, DEFAULT_UNANSWERED_SECS);
            assert_eq!(entry.agents[1].reason, None, "{ending}");
            assert_eq!(entry.attention, None, "{ending}");
        }
    }

    #[test]
    fn sc_509c_a_throttle_that_escalated_to_an_alert_reads_as_the_alert() {
        // Both carriers name the same agent and both say throttled, so the
        // ANSWER cannot discriminate.
        let scratch = Scratch::new("escalated");
        scratch.meta(META);
        scratch.events(&[
            event(
                &at(900),
                "_watchdog",
                "throttled",
                r#","target":"lead","summary":"upstream throttling detected — pausing nudges""#,
            ),
            event(
                &at(600),
                "_watchdog",
                "alert",
                r#","target":"lead","summary":"pane missing — agent no longer visible in session""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].reason,
            Some(Reason::Dead),
            "the newest carrier decides, not the most severe and not the first"
        );
    }

    #[test]
    fn sc_510c_the_ledger_order_decides_a_declaration_when_a_clock_disagrees() {
        // THE CROSSED SEED: the LATER-APPENDED declaration carries the EARLIER
        // timestamp and must win.
        let scratch = Scratch::new("statecrossed");
        scratch.meta(META);
        scratch.events(&[
            event(
                &at(300),
                "lead",
                "state",
                r#","ref":"working","summary":"earlier append, later clock""#,
            ),
            event(
                &at(900),
                "lead",
                "state",
                r#","ref":"blocked","summary":"later append, earlier clock""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].state.as_deref(),
            Some("blocked"),
            "the last APPENDED declaration wins, whatever ts it claims"
        );
        assert_eq!(
            entry.agents[0].reason,
            Some(Reason::Blocked),
            "and it reaches the attention rollup, which is why the ordering is \
             not merely a display question"
        );
        assert_eq!(entry.attention, Some(Reason::Blocked));
    }

    #[test]
    fn sc_510c_the_ordinary_monotonic_case_is_unchanged() {
        // THE CONTROL: ts and append order agree, as in every corpus fixture.
        let scratch = Scratch::new("statemonotonic");
        scratch.meta(META);
        scratch.events(&[
            event(
                &at(900),
                "lead",
                "state",
                r#","ref":"working","summary":"first""#,
            ),
            event(
                &at(600),
                "lead",
                "state",
                r#","ref":"blocked","summary":"second""#,
            ),
            event(
                &at(300),
                "lead",
                "state",
                r#","ref":"waiting-user","summary":"third""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].state.as_deref(), Some("waiting-user"));
        assert_eq!(entry.agents[0].reason, Some(Reason::WaitingUser));
    }

    #[test]
    fn sc_510c_a_legacy_done_event_is_still_a_declaration() {
        // A bare `done` event is a declaration wherever it is read, and every
        // reader has to agree on that.
        let scratch = Scratch::new("legacydone");
        scratch.meta(META);
        scratch.events(&[
            event(
                &at(600),
                "lead",
                "state",
                r#","ref":"working","summary":"still going""#,
            ),
            event(
                &at(300),
                "lead",
                "done",
                r#","summary":"finished, pre-state-helper shape""#,
            ),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.agents[0].state.as_deref(),
            Some("done"),
            "a bare `done` is the declaration a pre-state-helper session leaves"
        );
        assert_eq!(
            entry.agents[0].reason, None,
            "and `done` is not an attention reason"
        );
    }

    #[test]
    fn sc_510c_a_state_event_that_says_nothing_declares_nothing() {
        // A `state` event with no `ref` has not said WHAT, so it must not displace the
        // declaration before it.
        let scratch = Scratch::new("statenoref");
        scratch.meta(META);
        scratch.events(&[
            event(
                &at(600),
                "lead",
                "state",
                r#","ref":"blocked","summary":"a real declaration""#,
            ),
            event(&at(300), "lead", "state", r#","summary":"no ref at all""#),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.agents[0].state.as_deref(), Some("blocked"));
        assert_eq!(entry.agents[0].reason, Some(Reason::Blocked));
    }

    #[test]
    fn sc_405f_the_goal_epoch_is_the_last_appended_goal_not_the_best_stamped_one() {
        // THE OPPOSED-ORDER FIXTURE: 13:00 appended first, 12:00 second, so a
        // last-record reader and a max-timestamp reader cannot both be right.
        let scratch = Scratch::new("goalopposed");
        scratch.meta(META);
        scratch.events(&[
            r#"{"ts":"2025-08-12T13:00:00Z","actor":"lead","action":"goal","summary":"GOAL-TEXT-WITH-NEWER-TS"}"#.to_owned(),
            r#"{"ts":"2025-08-12T12:00:00Z","actor":"lead","action":"goal","summary":"GOAL-TEXT-WITH-OLDER-TS"}"#.to_owned(),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(
            entry.goal_set_epoch,
            Some(1_755_000_000),
            "the LAST APPENDED goal supplies the epoch; 1755003600 is the \
             max-timestamp answer the row forbids"
        );
    }

    #[test]
    fn sc_405f_the_agreeing_order_is_unchanged() {
        // The control beside the opposed arm, for the same reason the declared-state
        // ruling needed one.
        let scratch = Scratch::new("goalagreeing");
        scratch.meta(META);
        scratch.events(&[
            r#"{"ts":"2025-08-12T12:00:00Z","actor":"lead","action":"goal","summary":"first"}"#
                .to_owned(),
            r#"{"ts":"2025-08-12T13:00:00Z","actor":"lead","action":"goal","summary":"second"}"#
                .to_owned(),
        ]);
        let entry = entry_for(&scratch.0, "live", &running(), NOW, DEFAULT_UNANSWERED_SECS);
        assert_eq!(entry.goal_set_epoch, Some(1_755_003_600));
    }
}
