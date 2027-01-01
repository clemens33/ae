//! The two renderings of `ae list`.
//!
//! Nothing here filters: [`crate::filters::Selection::select`] runs ONCE and
//! both renderings consume its result. A second selection path is a second
//! chance to disagree. The machine rendering is [`crate::digest::Digest`]
//! verbatim; this module calls it and does not re-derive the shape.

use std::borrow::Cow;
use std::fmt::Write as _;

use crate::digest::{AgentEntry, Digest, SessionEntry, Status, UnreadRelayCount};
use crate::filters::{ListArgs, Scope};
use crate::inventory::FailedSource;
use crate::liveness::Snapshot;
use crate::session::SessionRuntime;
use crate::time::Timestamp;
use crate::watchdog::{DoneProgress, WaitProgress};

/// The scope and any proof failure of the fleet's relay read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RelayRead {
    /// Sessions whose metadata claims the role or cannot exclude it.
    pub(crate) plausible: std::collections::BTreeSet<String>,
    /// Why the read could not attach evidence to a proved holder.
    pub(crate) unknown: Option<String>,
}

/// The facts a listing needs that no session directory holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct World {
    /// The moment the listing is taken as of — `generated_at`, and
    /// "now" for the activity window.
    pub now: Timestamp,
    /// Every session known to the caller, before any filter runs.
    pub sessions: Vec<SessionEntry>,
    /// HOW MANY distinct logical sources failed to enumerate.
    pub losses: usize,
    /// Relay scope and proof loss from the same fleet read.
    pub relay_read: RelayRead,
}

impl World {
    /// A world of `sessions` as of `now`, from a COMPLETE enumeration.
    #[must_use]
    pub fn new(now: Timestamp, sessions: Vec<SessionEntry>) -> Self {
        Self {
            now,
            sessions,
            losses: 0,
            relay_read: RelayRead::default(),
        }
        .resolved()
    }

    /// The same world, carrying what loss facts amount to.
    #[must_use]
    pub fn with_losses(mut self, losses: &[FailedSource]) -> Self {
        self.losses = distinct_losses(losses);
        self.resolved()
    }

    /// Every typed wait target marked as this world proves it: absent when it
    /// names a seat off its own roster, or a session off a COMPLETE
    /// inventory. An incomplete world proves no session absent.
    fn resolved(mut self) -> Self {
        let known: Vec<String> = self
            .sessions
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        let known: Vec<&str> = known.iter().map(String::as_str).collect();
        let inventory = self.inventory_complete().then_some(known.as_slice());
        let rosters: Vec<(String, Option<Vec<String>>)> = self
            .sessions
            .iter()
            .map(|entry| (entry.name.clone(), entry.known_roster()))
            .collect();
        for entry in &mut self.sessions {
            entry.resolve_waits(inventory, &rosters);
        }
        self
    }

    /// `inventory_complete` — derived, never stored.
    #[must_use]
    pub const fn inventory_complete(&self) -> bool {
        self.losses == 0
    }

    /// The relay count of this fleet read. Only a proved zero or absent role
    /// has no line; missing evidence is explicit.
    pub(crate) fn unread_relay_count(&self) -> Option<UnreadRelayCount> {
        if let Some(reason) = &self.relay_read.unknown {
            return Some(UnreadRelayCount::Unknown(reason.clone()));
        }
        self.sessions
            .iter()
            .filter_map(|entry| entry.unread_relays.as_ref())
            .find_map(crate::digest::UnreadRelays::count)
    }

    /// The one relay overview line, with ids when known.
    #[must_use]
    pub fn relay_line(&self) -> Option<String> {
        if let Some(reason) = &self.relay_read.unknown {
            return Some(UnreadRelayCount::Unknown(reason.clone()).line());
        }
        self.sessions
            .iter()
            .filter_map(|entry| entry.unread_relays.as_ref())
            .find_map(crate::digest::UnreadRelays::line)
    }

    /// The relay line scoped to a session that could hold the role.
    pub(crate) fn relay_line_for(&self, name: &str) -> Option<String> {
        if self.relay_read.plausible.contains(name) {
            self.relay_line()
        } else {
            None
        }
    }

    /// How many DISTINCT logical sources failed — human count.
    #[must_use]
    pub const fn loss_count(&self) -> usize {
        self.losses
    }
}

/// The phase-3 boundary — **the first operation on a classified snapshot**.
pub struct Presentation<'a> {
    snapshot: &'a Snapshot,
}

impl<'a> Presentation<'a> {
    /// Enter presentation with `snapshot`.
    #[must_use]
    pub const fn enter(snapshot: &'a Snapshot) -> Self {
        Self { snapshot }
    }

    /// The identities and statuses this boundary received, IN ORDER.
    #[must_use]
    pub fn at_entry(&self) -> Vec<(String, &'static str)> {
        self.snapshot
            .sessions
            .iter()
            .map(|classified| {
                (
                    classified.candidate.name.clone(),
                    classified.status.as_str(),
                )
            })
            .collect()
    }

    /// The world this snapshot describes — one entry per classified candidate,
    /// carrying completeness fact forward.
    #[must_use]
    pub fn world(&self, now: Timestamp, unanswered_secs: i64) -> World {
        self.world_with(now, unanswered_secs, &[])
    }

    /// The same world, with the runtime facts the caller observed for each
    /// classified candidate — `runtimes[i]` describes `snapshot.sessions[i]`.
    #[must_use]
    pub fn world_with(
        &self,
        now: Timestamp,
        unanswered_secs: i64,
        runtimes: &[SessionRuntime],
    ) -> World {
        let sessions = self
            .snapshot
            .sessions
            .iter()
            .enumerate()
            .map(|(index, classified)| match &classified.candidate.durable {
                Some(record) => {
                    // A runtime whose status disagrees with the classification
                    // describes some other observation, so it is refused rather
                    // than merged: one entry must carry ONE snapshot's facts.
                    let unobserved = SessionRuntime::new(classified.status);
                    let runtime = runtimes
                        .get(index)
                        .filter(|runtime| runtime.status == classified.status)
                        .unwrap_or(&unobserved);
                    crate::session::entry_from(
                        &record.snapshot,
                        &record.name,
                        runtime,
                        now,
                        unanswered_secs,
                    )
                }
                None => SessionEntry::degraded(&classified.candidate.name, classified.status),
            })
            .collect();
        World {
            now,
            sessions,
            // Fact crosses as a COUNT of distinct failed sources,
            // never as the paths — see [`World::losses`].
            losses: distinct_losses(&self.snapshot.incomplete),
            relay_read: RelayRead::default(),
        }
        .resolved()
    }
}

/// How many DISTINCT logical sources failed.
fn distinct_losses(losses: &[FailedSource]) -> usize {
    let mut seen: Vec<&FailedSource> = Vec::new();
    for loss in losses {
        if !seen.contains(&loss) {
            seen.push(loss);
        }
    }
    seen.len()
}

/// What `ae list` writes to STDERR for `world`, if anything.
#[must_use]
pub fn diagnostic(world: &World) -> Option<String> {
    let lost = world.loss_count();
    if lost == 0 {
        return None;
    }
    let sources = if lost == 1 { "source" } else { "sources" };
    Some(format!(
        "ae: warning: inventory incomplete — {lost} logical {sources} could not be enumerated; \
         sessions they may hold are absent from this listing"
    ))
}

/// The listing body for `args` over `world`, before any CLI continuation.
///
/// The body includes its final newline and preserves the frozen empty messages.
/// A `--json` listing is never empty: document exists whether or not
/// any session survived the filters.
///
/// ```
/// use ae::digest::{SessionEntry, Status};
/// use ae::filters::ListArgs;
/// use ae::listing::{World, render};
/// use ae::time::Timestamp;
///
/// let world = World::new(
///     Timestamp::from_epoch(0),
///     vec![
///         SessionEntry::new("live", Status::Running),
///         SessionEntry::new("old", Status::Stopped),
///     ],
/// );
///
/// // The default shows running sessions only — in both renderings.
/// let json = render(&ListArgs::parse(&["--json"])?, &world);
/// assert!(json.contains(r#""name":"live""#));
/// assert!(!json.contains(r#""name":"old""#));
/// assert!(render(&ListArgs::default(), &world).contains("live"));
/// # Ok::<(), ae::filters::UnknownFlag>(())
/// ```
#[must_use]
pub fn render(args: &ListArgs, world: &World) -> String {
    render_list(args, world).0
}

pub(crate) fn render_list(args: &ListArgs, world: &World) -> (String, &'static str) {
    // ONE selection.
    let selected = args.selection.select(&world.sessions, world.now);
    if args.json {
        let mut out = Digest::new(
            world.now,
            selected.into_iter().cloned().collect::<Vec<SessionEntry>>(),
            // Carried, never derived from the selection: a filter cannot make an
            // incomplete enumeration complete.
            world.inventory_complete(),
        )
        .render();
        // The newline is a stdout convention, not part of object —
        // which is why it is added at the boundary and not inside `Digest`.
        out.push('\n');
        (out, "")
    } else {
        let mut out = if selected.is_empty() {
            empty_listing(args, world)
        } else {
            table_at(&selected, world.now)
        };
        if let Some(line) = world.relay_line() {
            let _ = writeln!(out, "{line}");
        }
        let stopped = selected.iter().any(|entry| entry.status == Status::Stopped);
        let hint = "  ae <name> resumes it.\n";
        (out, if stopped { hint } else { "" })
    }
}

/// The line of a plain running listing that has nothing to show.
const NOTHING_RUNNING: &str = "No running ae sessions. (try: ae list --all)\n";

/// `body` with that line replaced, when `crashed` names sessions whose server died under them:
/// their names, and how they come back (plain `ae`, unless restore is off).
pub(crate) fn name_crashed(body: String, crashed: impl FnOnce() -> (Vec<String>, bool)) -> String {
    let Some(rest) = body.strip_prefix(NOTHING_RUNNING) else {
        return body;
    };
    let (names, restores) = crashed();
    if names.is_empty() {
        return body;
    }
    let shown = names.iter().take(5).map(String::as_str).collect::<Vec<_>>();
    let more = match names.len().saturating_sub(shown.len()) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let way = match (restores, names.len()) {
        (false, _) => "Restore is off; `ae <name>` resumes one.",
        (true, 1) => "Plain `ae` restores it.",
        (true, _) => "Plain `ae` restores them.",
    };
    format!(
        "No running ae sessions. Crashed: {}{more}. {way} (stopped ones: ae list --all)\n{rest}",
        shown.join(", ")
    )
}

/// Count the unknown observations in plain `ae list` before any attention or activity filter.
pub(crate) fn unchecked_seats(world: &World) -> Option<String> {
    let count = world
        .sessions
        .iter()
        .filter(|session| session.status != Status::Stopped)
        .flat_map(|session| &session.agents)
        .filter(|agent| agent.observed == crate::harness_state::HarnessState::Unknown)
        .count();
    let noun = match count {
        0 => return None,
        1 => "seat",
        _ => "seats",
    };
    Some(format!(
        "No confirmed requests. ae could not check {count} {noun}. Run ae list for details."
    ))
}

fn empty_listing(args: &ListArgs, world: &World) -> String {
    if args.selection.needs_attention {
        return unchecked_seats(world).map_or_else(
            || "No running sessions need your attention.\n".to_owned(),
            |line| format!("{line}\n"),
        );
    }
    if args.selection.active_within_secs.is_some() {
        "No recently active sessions.\n"
    } else if matches!(args.selection.scope, Scope::Running) {
        NOTHING_RUNNING
    } else if matches!(args.selection.scope, Scope::All) {
        "No ae sessions.\n"
    } else {
        "No stopped ae sessions.\n"
    }
    .to_owned()
}

/// The tabular view — three nouns.
const NAME_WIDTH: usize = 26;
const STATUS_WIDTH: usize = 10;
const AGENT_WIDTH: usize = 24;
const PROFILE_WIDTH: usize = 14;
const ID_WIDTH: usize = 10;

/// Append `value`, padded to at least `width` with a single trailing space.
fn push_padded(out: &mut String, value: &str, width: usize) {
    out.push_str(value);
    for _ in value.chars().count()..width {
        out.push(' ');
    }
    out.push(' ');
}

/// Append `value` clipped to `width`, then pad it as one fixed-width column.
fn push_clipped_padded(out: &mut String, value: &str, width: usize) {
    if value.chars().count() <= width {
        push_padded(out, value, width);
        return;
    }
    let mut clipped = value
        .chars()
        .take(width.saturating_sub(1))
        .collect::<String>();
    clipped.push('…');
    push_padded(out, &clipped, width);
}

/// Relative ages use the epoch here. Both listing routes pass the real time to [`table_at`].
#[must_use]
pub fn table(sessions: &[&SessionEntry]) -> String {
    table_at(sessions, Timestamp::from_epoch(0))
}

/// The verdict cell for a `waiting-agent`/`blocked` declaration: raw state,
/// or a typed wait's own words, qualified while its proof episode runs.
fn wait_cell(agent: &AgentEntry, typed: Option<&str>, out: &mut String) {
    let word = typed
        .unwrap_or_else(|| crate::theme::seat_word(agent.state.as_deref().unwrap_or("blocked")));
    let Some(progress) = agent.wait_progress else {
        return out.push_str(word);
    };
    let (c, r, lapsed) = match progress {
        WaitProgress::Provisional {
            confirmations,
            required,
        }
        | WaitProgress::ChallengeDue {
            confirmations,
            required,
            ..
        }
        | WaitProgress::Challenged {
            confirmations,
            required,
        } => (confirmations, required, false),
        WaitProgress::Lapsed {
            confirmations,
            required,
        } => (confirmations, required, true),
        WaitProgress::None => return out.push_str(word),
    };
    let tail = if lapsed { ", lapsed" } else { "" };
    let _ = write!(out, "{word} (unconfirmed {c}/{r}{tail})");
}

/// The row's `attn:` marker and, beside it, its request debt.
fn push_markers(out: &mut String, session: &SessionEntry) {
    // The filter may have selected this row on readable partial evidence, but
    // a table marker names a class and therefore needs the same exactness as
    // JSON's attention/rank pair.
    if session.attention_is_exact()
        && let Some(reason) = session.attention
    {
        // The seat word's own fact names the session's: one failure, one word.
        let unreachable = reason == crate::attention::Reason::Stale
            && session.agents.iter().any(|agent| agent.unreachable);
        out.push_str("attn:");
        out.push_str(if unreachable {
            "unreachable"
        } else {
            reason.as_str()
        });
        out.push(' ');
    }
    // Request debt, named quietly beside the marker and never as one.
    if let Some(count) = session.unanswered.filter(|count| *count > 0) {
        let _ = write!(out, "unanswered:{count} ");
    }
}

/// Where the session's waits end, beside its markers.
fn push_wait_end(out: &mut String, session: &SessionEntry) {
    if let Some(words) = session.wait_end_words() {
        out.push_str(&words);
        out.push(' ');
    }
}

/// The tabular view at the snapshot time that supplied `sessions`.
#[must_use]
pub fn table_at(sessions: &[&SessionEntry], now: Timestamp) -> String {
    let mut out = String::new();
    for session in sessions {
        push_session_line(&mut out, session);
        push_frozen_session_subline(&mut out, session, now);
        for agent in &session.agents {
            push_agent_line(&mut out, session, agent, now);
        }
    }
    out
}

/// The session's own line: name, status, markers, where its waits end and its
/// origin.
fn push_session_line(out: &mut String, session: &SessionEntry) {
    // Columns are PADDED, not tab-separated.
    push_padded(out, &session.name, NAME_WIDTH);
    push_padded(out, session.status.as_str(), STATUS_WIDTH);
    push_markers(out, session);
    push_wait_end(out, session);
    // ORIGIN — where this session came from.
    match session
        .origin
        .as_deref()
        .filter(|origin| !origin.is_empty())
    {
        Some(origin) => out.push_str(origin),
        None => {
            while out.ends_with(' ') {
                out.pop();
            }
        }
    }
    out.push('\n');
}

/// The seat as its row says it: a running row says neither a `working` of an earlier run nor
/// its words. A stopped row says that it was the last word before the stop.
fn row_view<'a>(session: &SessionEntry, agent: &'a AgentEntry) -> Cow<'a, AgentEntry> {
    if !agent.earlier_working || session.status == Status::Stopped {
        return Cow::Borrowed(agent);
    }
    Cow::Owned(AgentEntry {
        state: None,
        declaration: Some(crate::digest::Declaration::Absent),
        ..agent.clone()
    })
}

/// One seat's line: reference, profile, session id, verdict, declaration and
/// the observations after it.
fn push_agent_line(out: &mut String, session: &SessionEntry, agent: &AgentEntry, now: Timestamp) {
    let view = row_view(session, agent);
    let agent: &AgentEntry = &view;
    out.push_str("  ");
    push_padded(out, &agent.reference, AGENT_WIDTH);
    let profile = if agent.reference == agent.name {
        agent.alias.as_str()
    } else {
        ""
    };
    push_clipped_padded(out, profile, PROFILE_WIDTH);
    // Frozen rendered the short session id on BOTH grammars — running
    // and stopped — and our table omitted it entirely, which run 2
    // semantic-fails independently of every health or state question.
    // It sits between the reference and the semantic fields, and it is
    // the SAME helper the digest consumes so the two surfaces cannot
    // drift.
    push_padded(out, agent.table_session_id(), ID_WIDTH);
    // Per-agent HEALTH is deliberately NOT a column here.
    push_verdict(out, session, agent, now);
    // The roster fact proved a live job of the seat's tool: the RAW fact,
    // beside whatever the verdict cell says.
    if agent.background_task {
        out.push_str(" +task");
    }
    push_seat_reason(out, session, agent, now);
    out.push_str(" · observed:");
    out.push_str(agent.observed.human());
    if let Some(counter) = &agent.auto_compact {
        out.push_str(" · ");
        out.push_str(counter);
    }
    if let Some(used @ 80..) = agent.context_used_percent {
        let _ = write!(out, " · Context {used}% used");
    }
    // The account-consent latch is named, never only counted: the human must
    // know the committed move waits on them in the pane.
    if agent
        .observed_attention
        .as_ref()
        .and_then(|observed| observed.record.as_ref())
        .is_some_and(|record| record.summary.contains(crate::watchdog::CONSENT_STOP))
    {
        out.push_str(" · ");
        out.push_str(crate::watchdog::CONSENT_STOP);
    }
    push_drift(out, &agent.model_drift);
    if let Some(clash) = &agent.harness_clash {
        harness_cell(clash, out);
    }
    if let Some(cell) = &agent.version {
        out.push_str(" · version:");
        out.push_str(cell);
    }
    effort_cell(agent.effort.as_ref(), out);
    tier_cell(agent.tier, out);
    match &agent.slim {
        Some(Ok(seat)) => {
            out.push_str(" · slim");
            if seat.form == crate::meta::Slim::Bare {
                out.push_str(" bare");
            }
            for name in seat.mcp.iter().chain(&seat.skill) {
                out.push_str(" +");
                out.push_str(name);
            }
        }
        Some(Err(())) => out.push_str(" · slim:damaged"),
        None => {}
    }
    if let Some(cell) = agent
        .conversation
        .as_ref()
        .and_then(crate::conversation::Verdict::cell)
    {
        out.push_str(&cell);
    }
    // WHY a seat is quiet without being idle, so the human reads it off
    // the line instead of opening the pane.
    if let Some(reason) = agent.own_work.and_then(|work| work.reason(now.epoch())) {
        out.push_str(" · ");
        out.push_str(&reason);
    }
    // The `!` marker: a pane query fills this.
    if session.status == Status::Running && agent.alive == Some(false) {
        out.push_str(" !");
    }
    // A stopped seat its next resume moves to a `[profile_successors]` row.
    if session.status == Status::Stopped
        && let Some(target) = &agent.successor
    {
        out.push_str(" · resumes on ");
        out.push_str(target);
    }
    // A running seat whose instructions are not shown current, with the
    // command that hands it the current ones.
    if let Some((_, fact)) = session
        .instructions
        .iter()
        .find(|(name, _)| *name == agent.name)
    {
        out.push_str(&fact.atom());
    }
    if session.main_agent.as_deref() == Some(agent.name.as_str())
        && let Some(reseat) = &session.requested_reseat
    {
        out.push_str(" · ");
        out.push_str(&reseat.list);
    }
    out.push('\n');
}

/// Whether the seat's `working` is the last word before a stop: its session runs nothing now.
fn said_before_stop(session: &SessionEntry, agent: &AgentEntry) -> bool {
    session.status == Status::Stopped
        && session.agent_state_is_exact()
        && agent.state.as_deref() == Some("working")
        && matches!(
            agent.declaration,
            Some(crate::digest::Declaration::Made { .. })
        )
}

/// The verdict cell. A suspected login, then a standing usage limit or
/// unreachable failure REPLACES the declared state here — the pane fact is what needs the human, and the
/// JSON digest keeps the declaration under `state`.
fn push_verdict(out: &mut String, session: &SessionEntry, agent: &AgentEntry, now: Timestamp) {
    let exact = session.agent_state_is_exact();
    let dead = agent.alive == Some(false) || agent.reason == Some(crate::attention::Reason::Dead);
    if agent.login && !dead {
        out.push_str(crate::theme::seat_word("login"));
    } else if agent.reason == Some(crate::attention::Reason::Limit) {
        push_limit_cell(
            out,
            agent.block.map_or("limit", crate::vendorblock::Kind::word),
            session,
            agent,
        );
    } else if agent.unreachable {
        out.push_str(crate::theme::seat_word("unreachable"));
    } else if said_before_stop(session, agent) {
        out.push_str(crate::theme::seat_word("idle"));
    } else if let Some(word) = frame_over_declaration(agent, exact) {
        out.push_str(crate::theme::seat_word(word));
    } else if exact
        && agent.declaration_current == Some(false)
        && matches!(
            agent.state.as_deref(),
            Some("done" | "waiting-user" | "waiting-agent" | "blocked")
        )
    {
        out.push_str(crate::theme::seat_word("idle"));
    } else if exact && agent.state.as_deref() == Some("done") {
        done_cell(agent.done_progress, out);
    } else if exact && matches!(agent.state.as_deref(), Some("waiting-agent" | "blocked")) {
        let typed = agent.wait_words(now);
        wait_cell(agent, typed.as_deref(), out);
    } else if exact && matches!(agent.state.as_deref(), Some("billing" | "account")) {
        let word = agent.state.as_deref().unwrap_or_default();
        push_limit_cell(out, word, session, agent);
    } else {
        out.push_str(match (exact, agent.state.as_deref()) {
            (true, Some(state)) => crate::theme::seat_word(state),
            (true, None) => crate::theme::seat_word("idle"),
            (false, _) => "unknown",
        });
    }
}

/// The watchdog's word for the seat's frame where its declaration alone would
/// give another, so `ae list` and `ae app` name one state from the same facts.
/// A current quiet declaration, a live `working --until`, a login, a limit and
/// an unreachable failure keep their own words.
fn frame_over_declaration(agent: &AgentEntry, exact: bool) -> Option<&'static str> {
    let quiet = matches!(
        agent.state.as_deref(),
        Some("done" | "waiting-user" | "waiting-agent" | "blocked" | "billing" | "account")
    );
    let limit = agent.reason == Some(crate::attention::Reason::Limit);
    let own = agent.login || agent.unreachable || limit || agent.bounded;
    if !exact || own || (quiet && agent.declaration_current != Some(false)) {
        return None;
    }
    let said = agent.state.as_deref().filter(|_| !quiet).unwrap_or("idle");
    agent.frame_word.filter(|word| *word != said)
}

/// The verdict cell of a seat that declared `done`: the proof episode while
/// one runs, plain `finished` when none does.
fn done_cell(progress: Option<DoneProgress>, out: &mut String) {
    match progress {
        Some(
            DoneProgress::Provisional {
                confirmations,
                required,
            }
            | DoneProgress::ChallengeDue {
                confirmations,
                required,
                ..
            }
            | DoneProgress::Challenged {
                confirmations,
                required,
            },
        ) => {
            let _ = write!(out, "finished (unconfirmed {confirmations}/{required})");
        }
        Some(DoneProgress::Lapsed {
            confirmations,
            required,
        }) => {
            let _ = write!(
                out,
                "finished (unconfirmed {confirmations}/{required}, lapsed)"
            );
        }
        _ => out.push_str(crate::theme::seat_word("done")),
    }
}

/// Observed model drift, or the loud absence of an observer for this tool:
/// silence must never read as preservation.
fn push_drift(out: &mut String, drift: &crate::model_drift::ModelDrift) {
    match drift {
        crate::model_drift::ModelDrift::Quiet => {}
        crate::model_drift::ModelDrift::Observed(model) => {
            out.push_str(" · drift:");
            out.push_str(model);
        }
        crate::model_drift::ModelDrift::Unknown => out.push_str(" · drift:unknown"),
    }
}

/// The harness cell: what the pane runs when that is not the tool the seat's
/// records name. Diagnosis only — `ae doctor` says what repairs it.
fn harness_cell(clash: &crate::digest::HarnessClash, out: &mut String) {
    let runs: Vec<&str> = clash.runs.iter().map(|tool| tool.as_str()).collect();
    let _ = write!(
        out,
        " · harness:{} (records {})",
        runs.join("+"),
        crate::board::terminal_text(&clash.records)
    );
}

/// The effort cell: the level ae runs the seat at and why, a move still
/// pending or restarting, or a record ae cannot trust, as the seat's own record says. No
/// record draws nothing.
fn effort_cell(effort: Option<&crate::effort::Stored>, out: &mut String) {
    use crate::effort::{State, Stored};
    let Some(Stored::Present(record)) = effort else {
        if matches!(effort, Some(Stored::Damaged(_))) {
            out.push_str(" · effort:damaged");
        }
        return;
    };
    let (base, low) = (record.base.word(), record.low.word());
    let _ = match record.state {
        State::Applied => write!(out, " · effort:{low} (auto from {base})"),
        State::PendingDown => write!(out, " · effort:pending {base}->{low}"),
        State::PendingUp => write!(out, " · effort:pending {low}->{base}"),
        State::RestartDown => write!(out, " · effort:restarting {base}->{low}"),
        State::RestartUp => write!(out, " · effort:restarting {low}->{base}"),
    };
}

/// The tier cell: the codex service tier the seat records, said where it
/// spends (` · fast`), where it waits for the seat to run codex again, or where
/// the next start refuses. No row draws nothing.
fn tier_cell(tier: Option<crate::digest::TierCell>, out: &mut String) {
    use crate::digest::TierCell;
    let _ = match tier {
        None => return,
        Some(TierCell::Active(tier)) => write!(out, " · {}", tier.word()),
        Some(TierCell::Inactive(tier, tool)) => {
            write!(out, " · {} (inactive: {})", tier.word(), tool.as_str())
        }
        Some(TierCell::Damaged) => write!(out, " · tier:damaged"),
    };
}

/// The most characters of a declared reason the table carries.
const REASON_MAX: usize = 60;

/// A question replaces the missing reason, or follows the seat's own words.
fn push_seat_reason(out: &mut String, session: &SessionEntry, agent: &AgentEntry, now: Timestamp) {
    let question = (session.status == Status::Running)
        .then(|| agent.startup_failure().or_else(|| agent.pane_question()))
        .flatten();
    if question.is_none()
        || agent
            .declaration
            .as_ref()
            .and_then(crate::digest::Declaration::task)
            .is_some()
    {
        push_declaration(out, session, agent, now);
    }
    if let Some(words) = question {
        out.push_str(" · ");
        out.push_str(&words);
    }
}

/// The seat's own words and their age beside the state they caption.
///
/// A suspected login or a standing usage limit replaces the declared state in
/// the cell, so a declaration made on that row is labelled `declared:` — its
/// words never read as the login's or the limit's own. A source the state cell cannot trust says
/// `reason unavailable`, never an absence.
fn push_declaration(out: &mut String, session: &SessionEntry, agent: &AgentEntry, now: Timestamp) {
    let Some(declaration) = agent.declaration.as_ref() else {
        return;
    };
    let exact = session.agent_state_is_exact();
    let (reason, age) = if exact {
        declaration.words(now)
    } else {
        crate::digest::Declaration::Unreadable.words(now)
    };
    out.push_str(" · ");
    let made = matches!(declaration, crate::digest::Declaration::Made { .. });
    if said_before_stop(session, agent) {
        out.push_str("said working before the stop: ");
    } else if exact
        && made
        && (agent.login || agent.reason == Some(crate::attention::Reason::Limit))
    {
        out.push_str("declared: ");
    } else if let Some(state) = &agent.state
        && made
        && frame_over_declaration(agent, exact).is_some()
    {
        let _ = write!(out, "said {state}: ");
    }
    if reason.chars().count() > REASON_MAX {
        out.extend(reason.chars().take(REASON_MAX - 1));
        out.push('…');
    } else {
        out.push_str(&reason);
    }
    if let Some(age) = age {
        out.push_str(" · ");
        out.push_str(&age);
    }
}

/// The verdict cell of a seat on its usage limit or an account block (`word`:
/// `limit`, `billing` or `account`), with its reset time where one is recorded, and the move off
/// it, while an auto reseat attempt is open.
fn push_limit_cell(out: &mut String, word: &str, session: &SessionEntry, agent: &AgentEntry) {
    let words = crate::theme::seat_word(word);
    let reset = session.limit_resets.get(&agent.name);
    let timed = reset.zip(words.strip_suffix(')'));
    let timed = timed.map(|(at, head)| format!("{head}, resets {at})"));
    out.push_str(timed.as_deref().unwrap_or(words));
    if agent.auto_reseat_open {
        out.push_str(" · auto-reseat in flight");
    }
}

/// Append the session summary line.
fn push_frozen_session_subline(out: &mut String, session: &SessionEntry, now: Timestamp) {
    out.push_str("  ");
    if let Some(goal) = session.goal.as_deref().filter(|goal| !goal.is_empty()) {
        out.push_str("goal");
        if let Some(goal_set_epoch) = session.goal_set_epoch.filter(|epoch| *epoch > 0) {
            out.push_str(" (");
            out.push_str(&frozen_relative_time(now, Some(goal_set_epoch)));
            out.push(')');
        }
        out.push_str(": ");
        push_frozen_goal(out, goal);
        out.push_str(" · ");
    }
    if let Some(branch) = session
        .branch
        .as_deref()
        .filter(|branch| !branch.is_empty())
    {
        out.push_str("git:");
        out.push_str(branch);
        out.push_str(" · ");
    } else if !session.degraded {
        // This arm means the branch is UNKNOWN, not unimplemented — branch
        // acquisition is `session::branch_at`.
        out.push_str("git:? · ");
    }
    out.push_str("ae ");
    out.push_str(
        session
            .ae_version
            .as_deref()
            .filter(|version| !version.is_empty())
            .unwrap_or("?"),
    );
    // The upgrade marker: this session's shape or its pinned core is not the
    // one reading it. One word, beside the version it is about.
    if session.behind {
        out.push_str(" (old)");
    }
    out.push_str(" · ");
    out.push_str(&lifecycle_ages(
        now,
        session.created_epoch,
        session.started_epoch,
        session.last_active_epoch,
    ));
    out.push('\n');
}

/// The three lifecycle clocks shared by list detail lines and brief headers.
pub(crate) fn lifecycle_ages(
    now: Timestamp,
    created_epoch: Option<i64>,
    started_epoch: Option<i64>,
    active_epoch: Option<i64>,
) -> String {
    format!(
        "created {} · started {} · active {}",
        frozen_relative_time(now, created_epoch),
        frozen_relative_time(now, started_epoch),
        frozen_relative_time(now, active_epoch),
    )
}

/// At most 60 characters of a goal, the final character reserved for an
/// ellipsis when truncation happens.
fn push_frozen_goal(out: &mut String, goal: &str) {
    if goal.chars().count() > 60 {
        out.extend(goal.chars().take(59));
        out.push('…');
    } else {
        out.push_str(goal);
    }
}

/// Frozen `format_relative_time`, evaluated at the listing snapshot.
fn frozen_relative_time(now: Timestamp, timestamp: Option<i64>) -> String {
    let Some(timestamp) = timestamp.filter(|timestamp| *timestamp > 0) else {
        return "-".to_owned();
    };
    let delta = now.epoch().saturating_sub(timestamp);
    if delta < 0 {
        "just now".to_owned()
    } else if delta < 60 {
        format!("{delta}s ago")
    } else if delta < 3_600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86_400 {
        format!("{}h ago", delta / 3_600)
    } else if delta < 604_800 {
        format!("{}d ago", delta / 86_400)
    } else {
        ">7d".to_owned()
    }
}

#[cfg(test)]
#[path = "../../tests/it/tableat_spec.rs"]
mod tableat_spec;

#[cfg(test)]
#[path = "../../tests/it/tableat_cells_spec.rs"]
mod tableat_cells_spec;

#[cfg(test)]
mod tests {
    mod effort_resume_spec {
        use super::{args, render, world};
        use crate::effort::{Damage, Record, State, Stored};

        const VALID: &str = "v1 applied slot:main base:xhigh low:high at:80 ep:1700000000 sid:11111111-1111-4111-8111-111111111111 agent:lead tool:codex launch:tok-1 pid:42 conv:22222222-2222-4222-8222-222222222222 profile:custom client:- model:gpt-6.1-sol win:weekly/~/10080/1700000000/1700000100";

        #[test]
        fn effort_resume_list_reports_applied_pending_damage_without_changing_json() {
            let mut world = world();
            let baseline = render(&args(&["--all", "--json"]), &world);
            let record = Record::parse(VALID).expect("independent P1-valid record");
            for (stored, cell) in [
                (
                    Stored::Present(record.clone()),
                    " · effort:high (auto from xhigh)",
                ),
                (
                    Stored::Present(Record {
                        state: State::PendingDown,
                        ..record.clone()
                    }),
                    " · effort:pending xhigh->high",
                ),
                (
                    Stored::Present(Record {
                        state: State::PendingUp,
                        ..record.clone()
                    }),
                    " · effort:pending high->xhigh",
                ),
                (Stored::Damaged(Damage::Duplicated), " · effort:damaged"),
                (Stored::Absent, ""),
            ] {
                world
                    .sessions
                    .iter_mut()
                    .find(|session| session.name == "live")
                    .expect("live fixture")
                    .agents[0]
                    .effort = Some(stored);
                let text = render(&args(&["--all"]), &world);
                if cell.is_empty() {
                    assert!(!text.contains("effort:"));
                } else {
                    assert!(text.contains(cell), "literal effort cell {cell:?}: {text}");
                }
                assert_eq!(
                    render(&args(&["--all", "--json"]), &world),
                    baseline,
                    "display-only field keeps JSON bytes"
                );
            }
        }
    }
    /// The whitespace-collapsed fields of the row mentioning `needle`.
    fn row_fields(rendered: &str, needle: &str) -> Vec<String> {
        rendered
            .lines()
            .find(|line| line.contains(needle))
            .map(|line| {
                line.split_whitespace()
                    .map(ToOwned::to_owned)
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default()
    }

    use super::{Presentation, World, render, table};
    use crate::attention::Reason;
    use crate::digest::{AgentEntry, SessionEntry, Status};
    use crate::filters::{DEFAULT_ACTIVE_WINDOW_SECS, ListArgs};
    use crate::inventory::{Candidate, DurableRecord, Layout};
    use crate::json;
    use crate::liveness::{Classified, Snapshot};
    use crate::meta::ServerSelector;
    use crate::session::{
        DEFAULT_UNANSWERED_SECS, MetaRead, RecordSnapshot, SessionRuntime, entry_for,
    };
    use crate::time::Timestamp;

    const NOW: Timestamp = Timestamp::from_epoch(1_780_000_000);
    const GOAL_BRANCH_ACTIVE_CAPTURE: &str = include_str!(
        "../../tests/fixtures/list-goldens/arms/A1/c01-healthy-ro/out/list-all.stdout"
    );
    const NO_GOAL_CAPTURE: &str = include_str!(
        "../../tests/fixtures/list-goldens/arms/A1/c04-empty-vs-omitted-ro/out/list-all.stdout"
    );
    const DEGRADED_META_CAPTURE: &str = include_str!(
        "../../tests/fixtures/list-goldens/arms/A1/c02-meta-mode-000-ro/out/list-all.stdout"
    );
    const NO_RUNNING_CAPTURE: &str =
        include_str!("../../tests/fixtures/list-goldens/arms/A1/c01-healthy-ro/out/list.stdout");
    const NO_ACTIVE_CAPTURE: &str = include_str!(
        "../../tests/fixtures/list-goldens/arms/A2/c01-filters-ro/out/list_active.stdout"
    );
    const NO_NEEDS_ATTENTION_CAPTURE: &str = include_str!(
        "../../tests/fixtures/list-goldens/arms/A2/c01-filters-ro/out/win_inside_active_needsattn.stdout"
    );

    fn args(flags: &[&str]) -> ListArgs {
        ListArgs::parse(flags).expect("documented flags")
    }

    fn agent(reference: &str, alive: Option<bool>, state: Option<&str>) -> AgentEntry {
        AgentEntry {
            reference: reference.to_owned(),
            alias: reference.split(':').next().unwrap_or("").to_owned(),
            name: reference.split(':').nth(1).unwrap_or("").to_owned(),
            session_id: None,
            alive,
            observed: crate::harness_state::HarnessState::Unknown,
            state: state.map(ToOwned::to_owned),
            done_progress: None,
            wait_progress: None,
            reason: None,
            own_work: None,
            model_drift: crate::model_drift::ModelDrift::Quiet,
            auto_reseat_open: false,
            block: None,
            unreachable: false,
            login: false,
            declaration: None,
            effort: None,
            ..Default::default()
        }
    }

    /// The one residual line after the session row, including its newline.
    fn successor_subline_bytes(rendered: &str) -> &[u8] {
        let (_, after_session) = rendered
            .split_once('\n')
            .unwrap_or_else(|| panic!("a selected session row: {rendered:?}"));
        let end = after_session
            .find('\n')
            .unwrap_or_else(|| panic!("the session subline must end: {rendered:?}"));
        &after_session.as_bytes()[..=end]
    }

    /// The matching frozen residual line after its header and session row.
    fn frozen_capture_subline_bytes(capture: &str) -> &[u8] {
        let (_, after_header) = capture
            .split_once('\n')
            .unwrap_or_else(|| panic!("a frozen header: {capture:?}"));
        let (_, after_session) = after_header
            .split_once('\n')
            .unwrap_or_else(|| panic!("a frozen session row: {capture:?}"));
        let end = after_session
            .find('\n')
            .unwrap_or_else(|| panic!("a frozen subline: {capture:?}"));
        &after_session.as_bytes()[..=end]
    }

    fn world() -> World {
        let mut live = SessionEntry::new("live", Status::Running);
        live.attention = Some(Reason::Blocked);
        live.last_active_epoch = Some(NOW.epoch() - 10);
        live.agents = vec![
            agent("lead", Some(true), Some("blocked")),
            agent("coworker", Some(false), None),
        ];
        live.agents[0].reason = Some(Reason::Blocked);

        let mut quiet = SessionEntry::new("quiet", Status::Running);
        quiet.agents = vec![agent("claude:solo", Some(true), Some("working"))];

        let old = SessionEntry::new("old", Status::Stopped);

        World::new(NOW, vec![old, live, quiet])
    }

    fn json_of(flags: &[&str]) -> json::Value {
        json::parse(&render(&args(flags), &world())).expect("one complete document")
    }

    #[test]
    fn formatter_goal_branch_version_and_active_match_the_frozen_capture_residual() {
        // Fixed `World::now` exercises the relative-text FORMATTER only.
        let mut entry = SessionEntry::new("tg1", Status::Stopped);
        entry.goal = Some("healthy fixture session goal".to_owned());
        entry.goal_set_epoch = Some(NOW.epoch() - 1_440);
        entry.branch = Some("master".to_owned());
        entry.ae_version = Some("0.2.1".to_owned());
        entry.last_active_epoch = Some(NOW.epoch() - 1_440);
        let world = World::new(NOW, vec![entry]);

        assert_eq!(
            successor_subline_bytes(&render(&args(&["--all"]), &world)),
            frozen_capture_subline_bytes(GOAL_BRANCH_ACTIVE_CAPTURE)
        );
    }

    #[test]
    fn formatter_null_goal_uses_the_frozen_no_goal_capture_shape() {
        // Fixed `World::now` exercises the relative-text FORMATTER only.
        let mut entry = SessionEntry::new("ta1b", Status::Stopped);
        entry.branch = Some("master".to_owned());
        entry.ae_version = Some("0.2.1".to_owned());
        entry.last_active_epoch = Some(NOW.epoch() - 1_380);
        let world = World::new(NOW, vec![entry]);

        assert_eq!(
            successor_subline_bytes(&render(&args(&["--all"]), &world)),
            frozen_capture_subline_bytes(NO_GOAL_CAPTURE)
        );
    }

    #[test]
    fn formatter_degraded_meta_uses_the_frozen_placeholder_capture_shape() {
        // Fixed `World::now` exercises the relative-text FORMATTER only.
        let mut entry = SessionEntry::degraded("tg1", Status::Stopped);
        entry.last_active_epoch = Some(NOW.epoch() - 1_440);
        let world = World::new(NOW, vec![entry]);

        assert_eq!(
            successor_subline_bytes(&render(&args(&["--all"]), &world)),
            frozen_capture_subline_bytes(DEGRADED_META_CAPTURE)
        );
    }

    #[test]
    fn formatter_goal_truncation_counts_characters_at_the_frozen_boundaries() {
        // A 60-character goal with one two-byte character proves this is a
        // character limit, not a UTF-8-byte limit.
        let exactly_sixty = format!("{}é", "a".repeat(59));
        let sixty_one = format!("{exactly_sixty}z");
        let render_goal = |goal: String| {
            let mut entry = SessionEntry::new("long-goal", Status::Running);
            entry.goal = Some(goal);
            entry.ae_version = Some("0.2.1".to_owned());
            let world = World::new(NOW, vec![entry]);
            String::from_utf8(successor_subline_bytes(&render(&args(&[]), &world)).to_vec())
                .expect("the human output is UTF-8")
        };

        assert_eq!(
            render_goal(exactly_sixty.clone()),
            format!(
                "  goal: {exactly_sixty} · git:? · ae 0.2.1 · created - · started - · active -\n"
            )
        );
        assert_eq!(
            render_goal(sixty_one),
            format!(
                "  goal: {}… · git:? · ae 0.2.1 · created - · started - · active -\n",
                "a".repeat(59)
            )
        );
    }

    #[test]
    fn formatter_sc_405g_temporary_unobserved_branch_keeps_the_git_atom() {
        // Branch acquisition has not landed.
        let mut entry = SessionEntry::new("no-branch", Status::Running);
        entry.ae_version = Some("0.2.1".to_owned());
        entry.last_active_epoch = Some(NOW.epoch() - 1_380);
        let world = World::new(NOW, vec![entry]);
        let rendered = render(&args(&[]), &world);
        let subline = successor_subline_bytes(&rendered);

        assert_eq!(
            subline,
            b"  git:? \xC2\xB7 ae 0.2.1 \xC2\xB7 created - \xC2\xB7 started - \xC2\xB7 active 23m ago\n"
        );
    }

    #[test]
    fn a_session_behind_the_running_core_is_marked_beside_its_version() {
        // The marker rides the version atom because that is what it is about:
        // a session whose shape or whose pinned core is not this one's.
        for (behind, expected) in [
            (
                false,
                "  git:? \u{b7} ae 0.2.1 \u{b7} created - \u{b7} started - \u{b7} active -\n",
            ),
            (
                true,
                "  git:? \u{b7} ae 0.2.1 (old) \u{b7} created - \u{b7} started - \u{b7} active -\n",
            ),
        ] {
            let mut entry = SessionEntry::new("behind", Status::Running);
            entry.ae_version = Some("0.2.1".to_owned());
            entry.behind = behind;
            let world = World::new(NOW, vec![entry]);
            assert_eq!(
                successor_subline_bytes(&render(&args(&[]), &world)),
                expected.as_bytes(),
                "behind={behind}"
            );
        }
    }

    #[test]
    fn a_session_that_pre_dates_the_migration_chain_reads_as_behind() {
        // The two halves of the marker, at the site that decides it: a meta
        // with no version row is behind whatever its `ae_core` says, and a
        // current one whose core this process cannot compare against is not.
        assert!(crate::session::is_behind(&crate::meta::Meta::parse(
            "mode=local\nae_version=0.2.1\n"
        )));
        assert!(crate::session::is_behind(&crate::meta::Meta::parse(
            "meta_version=1\nmode=local\n"
        )));
        assert!(crate::session::is_behind(&crate::meta::Meta::parse(
            &format!(
                "meta_version={}\nae_core_version=0.0.1\n",
                crate::migrate::CURRENT
            )
        )));
        // The RUNNING version reads as current, and a path that merely spells
        // this machine differently is not consulted at all.
        assert!(!crate::session::is_behind(&crate::meta::Meta::parse(
            &format!(
                "meta_version={}\nae_core_version={}\nae_core=/private/tmp/x/ae-core\n",
                crate::migrate::CURRENT,
                crate::shape::VERSION
            )
        )));
        assert!(!crate::session::is_behind(&crate::meta::Meta::parse(
            &format!("meta_version={}\nmode=local\n", crate::migrate::CURRENT)
        )));
    }

    #[test]
    fn formatter_sc_405g_degraded_unobserved_branch_omits_the_git_atom() {
        // Meta is readable in both cases, so the retained version remains
        // visible.
        let current = format!(
            "meta_version={}\nmode=local\nae_version=0.2.1\n",
            crate::migrate::CURRENT
        );
        let event_loss_fixture =
            DigestFixture::new("subline-event-loss", Some(&current), Some("not an event\n"));
        let event_loss = entry_for(
            &event_loss_fixture.0,
            "event-loss",
            &SessionRuntime::new(Status::Running),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );
        let duplicate_goal_fixture = DigestFixture::new(
            "subline-duplicate-goal",
            Some(&format!(
                "meta_version={}\nmode=local\ngoal=first\ngoal=second\nae_version=0.2.1\n",
                crate::migrate::CURRENT
            )),
            None,
        );
        let duplicate_goal = entry_for(
            &duplicate_goal_fixture.0,
            "duplicate-goal",
            &SessionRuntime::new(Status::Running),
            NOW,
            DEFAULT_UNANSWERED_SECS,
        );

        for entry in [event_loss, duplicate_goal] {
            assert!(entry.degraded);
            let world = World::new(NOW, vec![entry]);
            assert_eq!(
                successor_subline_bytes(&render(&args(&[]), &world)),
                b"  ae 0.2.1 \xC2\xB7 created - \xC2\xB7 started - \xC2\xB7 active -\n"
            );
        }
    }

    #[test]
    fn lifecycle_ages_share_the_existing_relative_formatter() {
        let mut entry = SessionEntry::new("clocked", Status::Running);
        entry.ae_version = Some("2026.9.27".to_owned());
        entry.created_epoch = Some(NOW.epoch() - 172_800);
        entry.started_epoch = Some(NOW.epoch() - 3_600);
        entry.last_active_epoch = Some(NOW.epoch() - 14);
        let world = World::new(NOW, vec![entry]);

        let rendered = render(&args(&[]), &world);
        assert!(
            rendered.contains("ae 2026.9.27 · created 2d ago · started 1h ago · active 14s ago")
        );
    }

    #[test]
    fn formatter_relative_time_matches_frozen_thresholds_at_a_fixed_snapshot() {
        for (age, expected) in [
            (-1, "just now"),
            (0, "0s ago"),
            (59, "59s ago"),
            (60, "1m ago"),
            (3_599, "59m ago"),
            (3_600, "1h ago"),
            (86_399, "23h ago"),
            (86_400, "1d ago"),
            (604_799, "6d ago"),
            (604_800, ">7d"),
        ] {
            assert_eq!(
                super::frozen_relative_time(NOW, Some(NOW.epoch() - age)),
                expected,
                "age {age}"
            );
        }
        for missing in [None, Some(0), Some(-1)] {
            assert_eq!(super::frozen_relative_time(NOW, missing), "-");
        }
    }

    #[test]
    fn frozen_empty_listing_messages_match_the_capture_bytes() {
        let empty = World::new(NOW, Vec::new());
        assert_eq!(render(&args(&[]), &empty), NO_RUNNING_CAPTURE);
        assert_eq!(render(&args(&["--active"]), &empty), NO_ACTIVE_CAPTURE);
        assert_eq!(
            render(&args(&["--needs-attn"]), &empty),
            NO_NEEDS_ATTENTION_CAPTURE
        );
        assert_eq!(
            render(&args(&["--active", "--needs-attn"]), &empty),
            NO_NEEDS_ATTENTION_CAPTURE,
            "frozen gives attention priority when both filters are named"
        );
    }

    #[test]
    fn source_derived_no_capture_oracle_empty_all_and_stopped_messages_match_frozen() {
        // The phase-4 corpus has no empty `--all` or `--stopped` invocation.
        let empty = World::new(NOW, Vec::new());
        assert_eq!(render(&args(&["--all"]), &empty), "No ae sessions.\n");
        assert_eq!(
            render(&args(&["--stopped"]), &empty),
            "No stopped ae sessions.\n"
        );
    }

    fn names(value: &json::Value) -> Vec<String> {
        let Some(json::Value::Arr(sessions)) = value.get("sessions") else {
            panic!("sessions must be an array");
        };
        sessions
            .iter()
            .filter_map(|session| session.get_str("name"))
            .map(ToOwned::to_owned)
            .collect()
    }

    #[test]
    fn sc_509_the_json_rendering_is_the_digest_verbatim_plus_a_newline() {
        // Not a second shape: the bytes are `Digest::render` exactly, so a
        // change to schema cannot be silently absorbed here.
        let rendered = render(&args(&["--json"]), &world());
        let expected = crate::digest::Digest::new(
            NOW,
            world()
                .sessions
                .into_iter()
                .filter(|session| session.status == Status::Running)
                .collect(),
            world().inventory_complete(),
        )
        .render();
        assert_eq!(rendered, format!("{expected}\n"));
    }

    #[test]
    fn sc_017a_the_default_json_listing_is_running_sessions_only() {
        assert_eq!(names(&json_of(&["--json"])), ["live", "quiet"]);
    }

    #[test]
    fn sc_017b_all_orders_running_sessions_before_stopped_ones() {
        assert_eq!(
            names(&json_of(&["--all", "--json"])),
            ["live", "quiet", "old"]
        );
    }

    #[test]
    fn sc_017c_stopped_shows_stopped_sessions_only() {
        assert_eq!(names(&json_of(&["--stopped", "--json"])), ["old"]);
    }

    #[test]
    fn sc_017d_needs_attn_and_every_alias_select_the_same_sessions() {
        for flag in ["--needs-attn", "--needs-me", "--needs", "--attn"] {
            assert_eq!(names(&json_of(&[flag, "--json"])), ["live"], "{flag}");
        }
    }

    #[test]
    fn sc_017e_active_and_its_alias_select_the_same_sessions() {
        for flag in ["--active", "--busy"] {
            assert_eq!(names(&json_of(&[flag, "--json"])), ["live"], "{flag}");
        }
    }

    #[test]
    fn sc_017i_running_renders_exactly_what_the_bare_default_renders() {
        assert_eq!(
            render(&args(&["--running", "--json"]), &world()),
            render(&args(&["--json"]), &world())
        );
        assert_eq!(
            render(&args(&["--running"]), &world()),
            render(&args(&[]), &world())
        );
    }

    #[test]
    fn sc_017f_json_honours_the_filters_and_never_widens_them() {
        // The row's actual content: --json is a RENDERING.
        let world = world();
        for flags in [
            vec![],
            vec!["--all"],
            vec!["--stopped"],
            vec!["--needs-attn"],
            vec!["--active"],
            vec!["--all", "--needs-attn"],
        ] {
            let mut json_flags = flags.clone();
            json_flags.push("--json");
            let selected = names(&json_of(&json_flags));
            let expected: Vec<&SessionEntry> = selected
                .iter()
                .map(|name| {
                    world
                        .sessions
                        .iter()
                        .find(|session| &session.name == name)
                        .unwrap_or_else(|| panic!("the digest named {name}, which no session has"))
                })
                .collect();
            assert_eq!(
                render(&args(&flags), &world),
                super::table_at(&expected, world.now),
                "{flags:?}: the two renderings do not cover the same sessions"
            );
        }
    }

    #[test]
    fn sc_521a_a_cross_dimension_combination_intersects_rather_than_erroring() {
        // --stopped --needs-attn selects nothing; --all --needs-attn keeps only
        // the matching RUNNING session.
        assert!(names(&json_of(&["--stopped", "--needs-attn", "--json"])).is_empty());
        assert!(names(&json_of(&["--stopped", "--active", "--json"])).is_empty());
        assert_eq!(
            names(&json_of(&["--all", "--needs-attn", "--json"])),
            ["live"]
        );
        assert_eq!(names(&json_of(&["--all", "--active", "--json"])), ["live"]);
    }

    #[test]
    fn sc_521a_an_empty_intersection_is_still_a_complete_document() {
        // Selecting nothing produces a document, not silence.
        let value = json_of(&["--stopped", "--needs-attn", "--json"]);
        assert_eq!(
            value.get("schema_version"),
            Some(&json::Value::Num(crate::digest::SCHEMA_VERSION))
        );
        assert_eq!(value.get("sessions"), Some(&json::Value::Arr(vec![])));
        assert_eq!(
            value.get("inventory_complete"),
            Some(&json::Value::Bool(true)),
            "an empty SELECTION is not an incomplete enumeration"
        );
    }

    #[test]
    fn sc_521b_the_last_distinct_scope_selector_decides_what_is_rendered() {
        // The parse rule is pinned in `filters`; what is pinned HERE is that the
        // rendering obeys it — the flags reach the output, not just the struct.
        assert_eq!(names(&json_of(&["--all", "--stopped", "--json"])), ["old"]);
        assert_eq!(
            names(&json_of(&["--stopped", "--all", "--json"])),
            ["live", "quiet", "old"]
        );
        assert_eq!(
            names(&json_of(&["--stopped", "--all", "--running", "--json"])),
            ["live", "quiet"]
        );
    }

    #[test]
    fn sc_521b_repeating_a_scope_flag_changes_no_byte_of_the_output() {
        for flag in ["--running", "--all", "--stopped"] {
            assert_eq!(
                render(&args(&[flag, "--json"]), &world()),
                render(&args(&[flag, flag, flag, "--json"]), &world()),
                "{flag}"
            );
        }
    }

    #[test]
    fn sc_017h_a_session_line_carries_the_attn_marker_only_when_it_needs_one() {
        // CONTENT, not layout — and proven through ISOLATED WORLDS rather than
        // by finding a session's line: each session is rendered ALONE, so
        // "carries the marker" needs no idea of where its line begins or what
        // separates its columns.
        let world = world();
        for session in &world.sessions {
            let alone = table(&[session]);
            match session.attention {
                Some(reason) => assert!(
                    alone.contains(&format!("attn:{}", reason.as_str())),
                    "{}: {alone}",
                    session.name
                ),
                None => assert!(
                    !alone.contains("attn:"),
                    "a session with nothing wrong carries no marker: {alone}"
                ),
            }
        }

        // And the marker survives the full listing: rollup reaches
        // exactly the sessions that need it, and no others.
        let flagged = world
            .sessions
            .iter()
            .filter(|session| session.attention.is_some())
            .count();
        assert_eq!(
            render(&args(&["--all"]), &world).matches("attn:").count(),
            flagged
        );
    }

    #[test]
    fn sc_017h_every_reason_reaches_the_marker_by_its_own_name() {
        for reason in Reason::BY_SEVERITY {
            let mut session = SessionEntry::new("s", Status::Running);
            session.attention = Some(reason);
            let rendered = table(&[&session]);
            assert!(
                rendered.contains(&format!("attn:{}", reason.as_str())),
                "{reason:?}: {rendered}"
            );
        }
    }

    #[test]
    fn sc_017h_the_roster_lists_every_agent_and_drops_none() {
        // Membership over the whole document.
        let world = world();
        let rendered = table(&world.sessions.iter().collect::<Vec<_>>());
        for listed in world.sessions.iter().flat_map(|session| &session.agents) {
            assert!(
                rendered.contains(&listed.reference),
                "{} is missing from the roster: {rendered}",
                listed.reference
            );
        }
        // Health words are deliberately absent from this surface; roster
        // COMPLETENESS is what this gate is about and the loop above is it.
    }

    /// An origin's own bytes survive the row exactly.
    #[test]
    fn an_origin_keeps_its_exact_bytes_including_a_trailing_space() {
        for origin in [
            "/src/trailing ",
            "/src/two  ",
            "/src/ordinary",
            "/src/with space/inside",
        ] {
            let mut session = SessionEntry::new("s", Status::Running);
            session.origin = Some(origin.to_owned());
            let rendered = table(&[&session]);
            let row = rendered
                .lines()
                .next()
                .unwrap_or_else(|| panic!("a row renders: {rendered}"));
            assert!(
                row.ends_with(origin),
                "the row must end in the origin's exact bytes: {row:?} vs {origin:?}"
            );
        }

        // And a session with NO origin still carries no trailing whitespace.
        let bare = SessionEntry::new("s", Status::Running);
        let rendered = table(&[&bare]);
        let row = rendered.lines().next().unwrap_or_default();
        assert!(
            !row.ends_with(' '),
            "a row without an origin is trimmed: {row:?}"
        );
    }

    /// The delivery slice's presentation contract, in one gate.
    #[test]
    fn the_listing_carries_origin_aligns_its_columns_and_shows_no_unpopulated_health() {
        let mut short = SessionEntry::new("s", Status::Running);
        short.origin = Some("/src/short".to_owned());
        let mut long = SessionEntry::new("a-considerably-longer-name", Status::Running);
        long.origin = Some("/src/long".to_owned());
        for session in [&mut short, &mut long] {
            session.agents = vec![AgentEntry {
                reference: "cl:lead".to_owned(),
                alias: "cl".to_owned(),
                name: "lead".to_owned(),
                alive: None,
                state: Some("working".to_owned()),
                ..AgentEntry::default()
            }];
        }
        let rendered = table(&[&short, &long]);

        // ORIGIN — what identifies a session when several projects each have one.
        assert!(
            rendered.contains("/src/short"),
            "origin renders: {rendered}"
        );
        assert!(rendered.contains("/src/long"), "origin renders: {rendered}");

        // ALIGNMENT — the status column starts at the same offset on both rows,
        // which is the property a tab cannot give and the reason it was dropped.
        let offset = |needle: &str| {
            rendered
                .lines()
                .find(|line| line.starts_with(needle))
                .and_then(|line| line.find("running"))
        };
        assert_eq!(
            offset("s "),
            offset("a-considerably-longer-name"),
            "a longer name must not shift the column: {rendered}"
        );
        assert!(!rendered.contains('\t'), "no tabs remain: {rendered}");

        // NO UNPOPULATED HEALTH CELL.
        let agent = row_fields(&rendered, "cl:lead");
        assert_eq!(
            agent,
            ["cl:lead", "-", "working", "·", "observed:unknown"],
            "reference, short id, declared state, observed frame: {rendered}"
        );
    }

    /// A seat with a recorded release draws it, with the release the frozen
    /// fixtures prove for that tool; a seat with none draws no cell at all.
    #[test]
    fn a_seat_with_a_measured_release_draws_it_beside_the_fixture_release() {
        let meta = |rows: &str| {
            crate::meta::Meta::parse(&format!(
                "seat.main=lead\nprofile.main=p\nagent_bin.main=claude\n{rows}"
            ))
        };
        let render = |cell: Option<String>| {
            let mut session = SessionEntry::new("solo", Status::Running);
            let mut entry = agent("lead", Some(true), Some("working"));
            entry.version = cell;
            session.agents = vec![entry];
            table(&[&session])
        };
        let measured = crate::tool::ToolKind::Claude
            .measured_version()
            .expect("claude has fixtures");
        let seen = crate::session::version_cell_of(
            &meta("version.main=2.1.332\n"),
            "main",
            Some("claude"),
        );
        assert_eq!(
            seen.as_deref(),
            Some(format!("claude 2.1.332 (measured {measured})").as_str())
        );
        let line = render(seen);
        assert!(
            line.contains(&format!(" · version:claude 2.1.332 (measured {measured})")),
            "{line}"
        );
        assert!(!line.contains('\t'), "{line}");
        // No row, a damaged row and a seat with no recorded binary.
        for (rows, binary) in [
            ("", Some("claude")),
            ("version.main=guess\n", Some("claude")),
            ("version.main=1.0\nversion.main=1.0\n", Some("claude")),
        ] {
            assert_eq!(
                crate::session::version_cell_of(&meta(rows), "main", binary),
                None,
                "{rows:?}"
            );
        }
        let none = render(None);
        assert!(!none.contains("version:"), "{none}");
        // An unclassified binary and a failed measurement are named, never guessed.
        assert_eq!(
            crate::session::version_cell_of(
                &meta("version.main=unknown unclassified\n"),
                "main",
                Some("codex-work"),
            )
            .as_deref(),
            Some("codex-work unknown (unclassified) (measured: none)")
        );
        assert_eq!(
            crate::session::version_cell_of(&meta("version.main=2.0.1\n"), "main", None).as_deref(),
            Some("- 2.0.1 (measured: none)")
        );
        // A control byte in the recorded binary never reaches the line.
        let hostile = crate::session::version_cell_of(
            &meta("version.main=2.0.1\n"),
            "main",
            Some("cl\u{1b}[31mx\nz"),
        )
        .expect("a valid row");
        assert!(!hostile.contains(['\u{1b}', '\n']), "{hostile:?}");
    }

    #[test]
    fn a_suspected_login_is_the_cell_of_every_seat_but_a_dead_one() {
        let render = |alive, reason, unreachable| {
            let mut session = SessionEntry::new("solo", Status::Running);
            let mut entry = agent("lead", alive, Some("working"));
            entry.reason = reason;
            entry.unreachable = unreachable;
            entry.login = true;
            entry.declaration = Some(crate::digest::Declaration::Made {
                reason: "building".to_owned(),
                at: None,
                on: None,
                overdue: false,
                missing: false,
                moved: None,
            });
            session.agents = vec![entry];
            table(&[&session])
        };
        for (reason, unreachable) in [
            (Reason::Blocked, false),
            (Reason::Limit, false),
            (Reason::WaitingUser, false),
            (Reason::Stale, true),
        ] {
            for alive in [Some(true), None] {
                let out = render(alive, Some(reason), unreachable);
                assert!(out.contains("needs you (login expired?)"), "{out}");
                assert!(out.contains("declared: building"), "{out}");
            }
        }
        for dead in [
            render(Some(false), Some(Reason::Blocked), false),
            render(Some(true), Some(Reason::Dead), false),
        ] {
            assert!(!dead.contains("login expired?"), "{dead}");
        }
    }

    #[test]
    fn a_standing_usage_limit_replaces_the_agents_state_cell() {
        let render = |state: Option<&str>, reason: Option<Reason>| {
            let mut session = SessionEntry::new("solo", Status::Running);
            let mut entry = agent("lead", Some(true), state);
            entry.reason = reason;
            session.agents = vec![entry];
            table(&[&session])
        };
        // The pane verdict replaces a declaration…
        let limited = render(Some("working"), Some(Reason::Limit));
        assert!(
            limited.contains("needs you (usage limit) · observed:unknown"),
            "{limited}"
        );
        assert!(
            !limited.contains("working"),
            "the cell was replaced: {limited}"
        );
        // …and stands even with nothing declared.
        assert!(render(None, Some(Reason::Limit)).contains("needs you (usage limit) · observed:"));
        // An open auto reseat attempt is named on the limit cell alone.
        let moving = |reason: Reason| {
            let mut session = SessionEntry::new("solo", Status::Running);
            let mut entry = agent("lead", Some(true), None);
            entry.reason = Some(reason);
            entry.auto_reseat_open = true;
            session.agents = vec![entry];
            table(&[&session])
        };
        assert!(
            moving(Reason::Limit)
                .contains("needs you (usage limit) · auto-reseat in flight · observed:")
        );
        assert!(!moving(Reason::Dead).contains("auto-reseat"));
        // Every other reason, and none, leaves the cell exactly as it was.
        for reason in [Some(Reason::Throttled), Some(Reason::Dead), None] {
            assert!(render(None, reason).contains("no current status · observed:unknown"));
        }
        // The JSON keeps the declaration under its own key.
        let mut entry = agent("lead", Some(true), Some("working"));
        entry.reason = Some(Reason::Limit);
        assert_eq!(entry.to_json().get_str("state"), Some("working"));
    }

    #[test]
    fn provisional_done_is_table_only_and_confirmed_done_is_plain() {
        let render = |progress| {
            let mut session = SessionEntry::new("solo", Status::Running);
            let mut entry = agent("lead", Some(true), Some("done"));
            entry.done_progress = progress;
            session.agents = vec![entry];
            table(&[&session])
        };
        assert!(
            render(Some(crate::watchdog::DoneProgress::Provisional {
                confirmations: 1,
                required: 2,
            }))
            .contains("finished (unconfirmed 1/2)")
        );
        assert!(
            render(Some(crate::watchdog::DoneProgress::Lapsed {
                confirmations: 1,
                required: 2,
            }))
            .contains("finished (unconfirmed 1/2, lapsed) · observed:unknown"),
            "the lapsed verdict stays visible without claiming confirmed done"
        );
        assert!(render(None).contains("finished · observed:unknown"));
        let mut entry = agent("lead", Some(true), Some("done"));
        entry.done_progress = Some(crate::watchdog::DoneProgress::Provisional {
            confirmations: 0,
            required: 2,
        });
        assert_eq!(entry.to_json().get_str("state"), Some("done"));
        assert_eq!(entry.to_json().get("done_progress"), None);

        entry.reason = Some(Reason::Limit);
        let mut limited = SessionEntry::new("limited", Status::Running);
        limited.agents = vec![entry.clone()];
        let shown = table(&[&limited]);
        assert!(shown.contains("needs you (usage limit) · observed:unknown"));
        assert!(!shown.contains("unconfirmed"), "limit replaces the cell");

        entry.reason = None;
        let mut undeclared = SessionEntry::new("undeclared", Status::Running);
        let mut no_state = entry.clone();
        no_state.state = None;
        undeclared.agents = vec![no_state];
        let shown = table(&[&undeclared]);
        assert!(shown.contains("no current status · observed:unknown"));
        assert!(!shown.contains("unconfirmed"), "undeclared stays bare");

        let mut unknown = SessionEntry::degraded("unknown", Status::Running);
        unknown.agents = vec![entry];
        let shown = table(&[&unknown]);
        assert!(shown.contains("unknown · observed:unknown"));
        assert!(
            !shown.contains("unconfirmed"),
            "inexact state stays unknown"
        );
    }

    #[test]
    fn sc_017h_an_agent_that_declared_nothing_is_not_rendered_as_blank() {
        // CONTENT, not form.
        let rendered_with = |state: Option<&str>| {
            let mut session = SessionEntry::new("solo-session", Status::Running);
            session.agents = vec![agent("lead", Some(true), state)];
            table(&[&session])
        };

        // Everything the rendering is REQUIRED to carry, taken away: whatever
        // is left is where the state went, and it has to be something.
        let undeclared = rendered_with(None);
        let residue = undeclared
            .replacen("solo-session", "", 1)
            .replacen(Status::Running.as_str(), "", 1)
            .replacen("lead", "", 1)
            .replacen("alive", "", 1);
        assert!(
            residue.chars().any(|glyph| !glyph.is_whitespace()),
            "an undeclared state rendered as nothing at all: {undeclared:?}"
        );
        assert_ne!(
            undeclared,
            rendered_with(Some("")),
            "an agent that declared nothing renders as one that declared emptiness"
        );
        assert_ne!(
            undeclared,
            rendered_with(Some("working")),
            "and it does not render as one that declared a state"
        );
    }

    #[test]
    fn sc_017h_the_agent_level_reason_is_not_the_session_marker() {
        // The header names three nouns and `attn:` is the SESSION rollup, so an
        // agent's OWN reason is not rendered at all — the ONE ruled exception
        // is `limit`, which owns the verdict cell (see the test above).
        let mut session = SessionEntry::new("s", Status::Running);
        session.attention = Some(Reason::Dead);
        session.agents = vec![agent("lead", Some(false), Some("working"))];

        let unflagged = table(&[&session]);
        for reason in Reason::BY_SEVERITY {
            if reason == Reason::Limit {
                continue;
            }
            let mut flagged = session.clone();
            flagged.agents[0].reason = Some(reason);
            assert_eq!(
                table(&[&flagged]),
                unflagged,
                "{reason:?} reached the rendering"
            );
        }
        assert_eq!(
            unflagged.matches("attn:").count(),
            1,
            "exactly one marker, the session's: {unflagged}"
        );
    }

    #[test]
    fn a_tabular_listing_that_selected_nothing_carries_no_session() {
        // The exact empty-state bytes have their capture pin above.
        let nothing_selected = render(&args(&["--stopped", "--needs-attn"]), &world());
        for name in ["live", "quiet", "old"] {
            assert!(
                !nothing_selected.contains(name),
                "{name} survived the filters: {nothing_selected:?}"
            );
        }
        // The JSON rendering is the opposite, and IS ratified: the
        // document exists whether or not anything survived.
        assert!(!render(&args(&["--stopped", "--needs-attn", "--json"]), &world()).is_empty());
    }

    #[test]
    fn sc_017h_every_listed_session_brings_its_agents_health_and_declared_state() {
        // ISOLATED WORLDS, one agent at a time.
        let world = world();
        for session in &world.sessions {
            for listed in &session.agents {
                let mut solo = session.clone();
                solo.agents = vec![listed.clone()];
                let alone = table(&[&solo]);

                // PER-AGENT HEALTH IS NOT A TABLE CELL — it is a digest
                // member, gated in `phase3::sc_017r`.
                assert!(alone.contains(&listed.reference), "{alone}");
                if let Some(declared) = listed.state.as_deref() {
                    assert!(alone.contains(declared), "{alone}");
                }
            }
        }
    }

    #[test]
    fn sc_017e_the_window_is_the_one_the_flag_selected() {
        // Guards the seam between the flag's default and the selection: a
        // session just outside the window is not listed by --active.
        let mut stale = SessionEntry::new("stale", Status::Running);
        stale.last_active_epoch = Some(NOW.epoch() - DEFAULT_ACTIVE_WINDOW_SECS - 1);
        let world = World::new(NOW, vec![stale]);
        assert!(
            !render(&args(&["--active"]), &world).contains("stale"),
            "a session outside the window is not listed by --active"
        );
        assert!(render(&args(&[]), &world).contains("stale"));
    }

    #[test]
    fn sc_509_a_world_with_no_sessions_still_renders_a_complete_document() {
        // Only the ratified half is pinned: the member set of a complete empty
        // digest.
        let empty = World::new(NOW, Vec::new());
        let rendered = render(&args(&["--json"]), &empty);
        let actual = json::parse(rendered.trim_end()).expect("one complete document");
        let expected = json::parse(&format!(
            r#"{{"schema_version":2,"generated_at":"{NOW}","sessions":[],"inventory_complete":true}}"#
        ))
        .expect("the expected bag is json");
        assert!(
            actual.same_members(&expected),
            "complete empty digest members: {rendered}"
        );
    }

    // ---- source knowledge survives aggregate degradation -------------------

    /// One durable record projected through the real presentation boundary.
    struct DigestFixture(std::path::PathBuf);

    impl DigestFixture {
        fn new(tag: &str, meta: Option<&str>, events: Option<&str>) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("ae-listing-sc509b-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a scratch directory");
            if let Some(meta) = meta {
                std::fs::write(dir.join("meta"), meta).expect("a meta fixture");
            }
            if let Some(events) = events {
                std::fs::write(dir.join("events.jsonl"), events).expect("an events fixture");
            }
            Self(dir)
        }

        fn snapshot(&self, name: &str) -> Snapshot {
            let record = RecordSnapshot::read(&self.0);
            Snapshot {
                sessions: vec![Classified {
                    candidate: Candidate {
                        name: name.to_owned(),
                        durable: Some(DurableRecord {
                            path: self.0.clone(),
                            name: name.to_owned(),
                            layout: Layout::Canonical,
                            server: ServerSelector::Missing,
                            meta_read: record.meta_read,
                            snapshot: record,
                        }),
                        live: None,
                    },
                    status: Status::Running,
                }],
                incomplete: Vec::new(),
            }
        }

        fn entry(&self, name: &str) -> json::Value {
            let world =
                Presentation::enter(&self.snapshot(name)).world(NOW, DEFAULT_UNANSWERED_SECS);
            let rendered = render(&args(&["--all", "--json"]), &world);
            let document = json::parse(rendered.trim_end()).expect("one digest");
            let Some(json::Value::Arr(sessions)) = document.get("sessions") else {
                panic!("sessions must be an array");
            };
            sessions
                .first()
                .cloned()
                .expect("the durable candidate remains")
        }

        fn entry_via_entry_for(&self, name: &str) -> json::Value {
            entry_for(
                &self.0,
                name,
                &SessionRuntime::new(Status::Running),
                NOW,
                DEFAULT_UNANSWERED_SECS,
            )
            .to_json()
        }
    }

    impl Drop for DigestFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sc_509b_event_loss_keeps_false_as_partial_evidence_and_omits_only_event_facts() {
        let fixture = DigestFixture::new(
            "event-loss",
            Some("mode=local\norigin=/repo\nseat.main=lead\nprofile.main=claude\n"),
            Some("not json\n"),
        );
        let entry = fixture.entry("event-loss");

        assert_eq!(entry.get("degraded"), Some(&json::Value::Bool(true)));
        assert_eq!(entry.get_str("mode"), Some("local"));
        assert_eq!(entry.get_str("origin"), Some("/repo"));
        assert_eq!(entry.get("goal"), Some(&json::Value::Null));
        assert_eq!(entry.get("goal_set_epoch"), None);
        assert_eq!(entry.get("last_active_epoch"), None);

        // No readable contribution currently establishes attention.
        assert_eq!(
            entry.get("needs_attention"),
            Some(&json::Value::Bool(false))
        );
        assert_eq!(entry.get("attention"), None);
        assert_eq!(entry.get("attention_rank"), None);

        let Some(json::Value::Arr(agents)) = entry.get("agents") else {
            panic!("the readable roster remains an array");
        };
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].get("state"), None);
        assert_eq!(agents[0].get("reason"), None);
    }

    #[test]
    fn sc_509b_a_listed_agent_needs_complete_reason_inputs() {
        let fixture = DigestFixture::new(
            "reason-loss",
            Some("mode=local\nseat.main=lead\nprofile.main=claude\n"),
            Some(concat!(
                r#"{"ts":"2026-05-29T14:00:00Z","actor":"lead","action":"state","ref":"blocked"}"#,
                "\nnot json\n",
            )),
        );
        let entry = fixture.entry("reason-loss");

        // A skipped event could change this agent's current state and reason,
        // so partial evidence remains while current event-derived members omit.
        assert_eq!(entry.get("needs_attention"), Some(&json::Value::Bool(true)));
        assert_eq!(entry.get("attention"), None);
        assert_eq!(entry.get("attention_rank"), None);
        let Some(json::Value::Arr(agents)) = entry.get("agents") else {
            panic!("the readable agent remains visible");
        };
        assert_eq!(agents[0].get_str("ref"), Some("lead"));
        assert_eq!(agents[0].get("state"), None);
        assert_eq!(agents[0].get("reason"), None);
    }

    /// R3's visibility contract: a `waiting-agent` declaration is on the
    /// `ae list` agent line — state cell and the JSON state/reason pair — fresh
    /// (quiet, no attention) and escalated (exactly blocked) alike.
    #[test]
    fn a_waiting_agent_declaration_is_visible_on_the_list_agent_line() {
        let stamp = |seconds_ago: i64| Timestamp::from_epoch(NOW.epoch() - seconds_ago).to_string();
        let events = |age: i64| {
            format!(
                concat!(
                    r#"{{"ts":"{}","actor":"lead","action":"state","ref":"waiting-agent","#,
                    r#""summary":"waiting on colead's re-review"}}"#,
                    "\n"
                ),
                stamp(age)
            )
        };
        let meta = Some("mode=local\norigin=/repo\nseat.main=lead\nprofile.main=claude\n");

        for (tag, age, reason, needs) in [
            ("fresh", 100, None, false),
            ("escalated", 2_000, Some("blocked"), true),
        ] {
            let fixture = DigestFixture::new(tag, meta, Some(&events(age)));
            let entry = entry_for(
                &fixture.0,
                tag,
                &SessionRuntime::new(Status::Running),
                NOW,
                DEFAULT_UNANSWERED_SECS,
            );
            let line = table(&[&entry]);
            assert!(
                line.contains("waiting on an agent"),
                "{tag}: the declared state is on the agent line: {line}"
            );

            let document = fixture.entry(tag);
            let Some(json::Value::Arr(agents)) = document.get("agents") else {
                panic!("{tag}: the roster renders");
            };
            assert_eq!(agents[0].get_str("state"), Some("waiting-agent"), "{tag}");
            assert_eq!(
                agents[0].get_str("reason"),
                reason,
                "{tag}: the classified contribution"
            );
            assert_eq!(
                document.get("needs_attention"),
                Some(&json::Value::Bool(needs)),
                "{tag}"
            );
        }
    }

    #[test]
    fn sc_509b_entry_for_and_presentation_render_one_snapshot_identically() {
        let fixture = DigestFixture::new(
            "one-producer",
            Some("mode=local\nseat.main=lead\nprofile.main=claude\n"),
            Some(concat!(
                r#"{"ts":"2026-05-29T14:00:00Z","actor":"lead","action":"state","ref":"blocked"}"#,
                "\nnot json\n",
            )),
        );

        assert_eq!(
            fixture.entry("one-producer"),
            fixture.entry_via_entry_for("one-producer"),
            "the public producer, not presentation, owns provenance"
        );
    }

    /// The runtime seam: observed facts reach the entry, and a MISALIGNED
    /// observation is refused rather than merged.
    #[test]
    fn world_with_takes_the_observed_runtime_and_refuses_one_that_describes_another_moment() {
        let fixture = DigestFixture::new(
            "runtime-seam",
            Some("mode=local\nseat.main=lead\nprofile.main=cl\n"),
            None,
        );
        let snapshot = fixture.snapshot("runtime-seam");

        let observed = SessionRuntime {
            status: Status::Running,
            branch: Some("published/branch".to_owned()),
            agents: vec![crate::session::AgentRuntime {
                pane_id: None,
                slot: "main".to_owned(),
                alive: Some(true),
                alert: None,
                observed: crate::harness_state::HarnessState::Busy,
            }],
        };
        let world = Presentation::enter(&snapshot).world_with(
            NOW,
            DEFAULT_UNANSWERED_SECS,
            std::slice::from_ref(&observed),
        );
        let entry = world.sessions.first().expect("the planted session");
        assert_eq!(entry.branch.as_deref(), Some("published/branch"));
        assert_eq!(
            entry.agents.first().and_then(|agent| agent.alive),
            Some(true)
        );
        assert_eq!(
            entry.agents.first().map(|agent| agent.observed),
            Some(crate::harness_state::HarnessState::Busy)
        );

        let mismatched = SessionRuntime {
            status: Status::Stopped,
            ..observed
        };
        let refused = Presentation::enter(&snapshot).world_with(
            NOW,
            DEFAULT_UNANSWERED_SECS,
            std::slice::from_ref(&mismatched),
        );
        let entry = refused.sessions.first().expect("the planted session");
        assert_eq!(
            entry.branch, None,
            "a runtime whose status disagrees describes another observation"
        );
        assert_eq!(
            entry.agents.first().and_then(|agent| agent.alive),
            None,
            "and its liveness is not borrowed either"
        );

        let unobserved =
            Presentation::enter(&snapshot).world_with(NOW, DEFAULT_UNANSWERED_SECS, &[]);
        assert_eq!(
            unobserved
                .sessions
                .first()
                .and_then(|entry| entry.agents.first().and_then(|agent| agent.alive)),
            None,
            "an empty slice observes nothing, which is never a verdict"
        );
    }

    #[test]
    fn sc_509b_needs_attention_selects_partial_evidence_without_printing_an_inexact_class() {
        let fixture = DigestFixture::new(
            "partial-evidence-table",
            Some("mode=local\nseat.main=lead\nprofile.main=claude\n"),
            Some(concat!(
                r#"{"ts":"2026-05-29T14:00:00Z","actor":"lead","action":"state","ref":"blocked"}"#,
                "\nnot json\n",
            )),
        );
        let world = Presentation::enter(&fixture.snapshot("partial-evidence-table"))
            .world(NOW, DEFAULT_UNANSWERED_SECS);
        let human = render(&args(&["--needs-attn"]), &world);
        let machine = render(&args(&["--needs-attn", "--json"]), &world);
        let digest = json::parse(machine.trim_end()).expect("one digest");
        let Some(json::Value::Arr(sessions)) = digest.get("sessions") else {
            panic!("one selected partial-evidence row");
        };

        assert_eq!(
            row_fields(&human, "partial-evidence-table")
                .get(1)
                .map(String::as_str),
            Some("running"),
            "the status field follows the name"
        );
        assert!(!human.contains("attn:blocked"));
        // The dash in the id cell is the RULED outcome for an arm that NO
        // standing authority reaches.
        assert!(
            row_fields(&human, "lead")
                == [
                    "lead",
                    "claude",
                    "-",
                    "unknown",
                    "·",
                    "reason",
                    "unavailable",
                    "·",
                    "observed:unknown",
                    "·",
                    "drift:unknown"
                ],
            "the malformed event hides stale blocked state behind the human unknown: {human}"
        );
        assert!(
            !human.contains("blocked"),
            "an inexact class is not printed"
        );
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            sessions[0].get("needs_attention"),
            Some(&json::Value::Bool(true))
        );
        assert_eq!(sessions[0].get("attention"), None);
        let Some(json::Value::Arr(agents)) = sessions[0].get("agents") else {
            panic!("the readable roster remains an array");
        };
        assert_eq!(agents[0].get("state"), None);
        // THE SAME two-field entry on the machine surface, from the same parsed
        // fixture: the member is PRESENT and is the string dash — never `null`,
        // never the leaked name.
        assert_eq!(
            agents[0].get("session_id"),
            Some(&json::Value::Str("-".to_owned()))
        );
    }

    /// Frozen rendered the short session id on BOTH agent grammars — running
    /// and stopped — and our table omitted it entirely, which run 2
    /// semantic-fails independently of every health or state question.
    #[test]
    fn the_agent_row_carries_frozen_s_short_session_id_on_every_status() {
        for status in [Status::Running, Status::Stopped, Status::Unknown] {
            let mut session = SessionEntry::new("ta1c", status);
            session.agents = vec![AgentEntry {
                reference: "fake:lead".to_owned(),
                alias: "fake".to_owned(),
                name: "lead".to_owned(),
                session_id: Some("11111111".to_owned()),
                // Liveness is UNOBSERVED here on purpose: this row's subject is
                // the id cell, and a `false` would append the `!` marker and
                // make the assertion below about two things at once.
                alive: None,
                observed: crate::harness_state::HarnessState::Unknown,
                state: Some("working".to_owned()),
                done_progress: None,
                wait_progress: None,
                reason: None,
                own_work: None,
                model_drift: crate::model_drift::ModelDrift::Quiet,
                auto_reseat_open: false,
                block: None,
                unreachable: false,
                login: false,
                declaration: None,
                effort: None,
                ..Default::default()
            }];
            let rendered = table(&[&session]);
            assert!(
                row_fields(&rendered, "fake:lead")
                    == ["fake:lead", "11111111", "working", "·", "observed:unknown"],
                "the captured specimen renders on {status:?}: {rendered}"
            );

            session.agents[0].session_id = None;
            let rendered = table(&[&session]);
            assert!(
                row_fields(&rendered, "fake:lead")
                    == ["fake:lead", "-", "working", "·", "observed:unknown"],
                "an absent id is frozen's dash on {status:?}: {rendered}"
            );
        }
    }

    /// The `!` marker: a RUNNING seat whose pane holds no agent.
    #[test]
    fn a_running_seat_with_no_agent_in_its_pane_carries_frozen_s_marker() {
        let seat = |status, alive| {
            let mut session = SessionEntry::new("mark", status);
            session.agents = vec![AgentEntry {
                reference: "fake:lead".to_owned(),
                alias: "fake".to_owned(),
                name: "lead".to_owned(),
                session_id: Some("11111111".to_owned()),
                alive,
                observed: crate::harness_state::HarnessState::Unknown,
                state: Some("working".to_owned()),
                done_progress: None,
                wait_progress: None,
                reason: None,
                own_work: None,
                model_drift: crate::model_drift::ModelDrift::Quiet,
                auto_reseat_open: false,
                block: None,
                unreachable: false,
                login: false,
                declaration: None,
                effort: None,
                ..Default::default()
            }];
            row_fields(&table(&[&session]), "fake:lead")
        };

        assert_eq!(
            seat(Status::Running, Some(false)),
            [
                "fake:lead",
                "11111111",
                "working",
                "·",
                "observed:unknown",
                "!"
            ],
            "a running seat dropped to a shell is frozen's `!`"
        );
        assert_eq!(
            seat(Status::Running, Some(true)),
            ["fake:lead", "11111111", "working", "·", "observed:unknown"],
            "a live agent is unmarked"
        );
        assert_eq!(
            seat(Status::Running, None),
            ["fake:lead", "11111111", "working", "·", "observed:unknown"],
            "unobserved liveness makes no claim either way"
        );
        assert_eq!(
            seat(Status::Stopped, Some(false)),
            ["fake:lead", "11111111", "working", "·", "observed:unknown"],
            "a stopped session's seats are dead by its status, not by a marker"
        );
    }

    /// S3: a seat that is quiet because somebody else owes it work says so on
    /// its own line, so the human never opens the pane to find out.
    #[test]
    fn an_agent_line_says_what_the_seat_is_waiting_on() {
        let row = |own_work| {
            let mut session = SessionEntry::new("owed", Status::Running);
            session.agents = vec![AgentEntry {
                reference: "lead".to_owned(),
                alias: "opus5".to_owned(),
                name: "lead".to_owned(),
                session_id: None,
                alive: Some(true),
                observed: crate::harness_state::HarnessState::Idle,
                state: Some("working".to_owned()),
                done_progress: None,
                wait_progress: None,
                reason: None,
                own_work,
                model_drift: crate::model_drift::ModelDrift::Quiet,
                auto_reseat_open: false,
                block: None,
                unreachable: false,
                login: false,
                declaration: None,
                effort: None,
                ..Default::default()
            }];
            let rendered = table(&[&session]);
            rendered
                .lines()
                .find(|line| line.contains("lead"))
                .unwrap_or_else(|| panic!("the agent row renders: {rendered}"))
                .to_owned()
        };

        let waiting = row(Some(crate::session::OwnWork {
            requests: 2,
            spawns: 1,
            oldest_epoch: Some(1_780_000_000),
            done: None,
        }));
        assert!(
            waiting.ends_with("working · observed:input ready · waiting on 2 requests, 1 spawn"),
            "the reason follows the observation: {waiting}"
        );

        let alone = row(Some(crate::session::OwnWork::default()));
        assert!(
            alone.ends_with("working · observed:input ready"),
            "nothing outstanding adds nothing: {alone}"
        );
        assert_eq!(
            row(None),
            alone,
            "and an unread event stream claims nothing either"
        );
    }

    /// The id sits INSIDE the row rather than beside it, so this asserts that
    /// nothing was displaced: THREE cells in the ruled order — reference first,
    /// the id next, the declared state last.
    #[test]
    fn the_short_session_id_displaces_no_h_r_noun() {
        let mut session = SessionEntry::new("order", Status::Running);
        session.agents = vec![AgentEntry {
            reference: "fake:lead".to_owned(),
            alias: "fake".to_owned(),
            name: "lead".to_owned(),
            session_id: Some("e795c9e9-1c2b-4a3d-8e5f-0a1b2c3d4e5f".to_owned()),
            alive: Some(true),
            observed: crate::harness_state::HarnessState::Idle,
            state: Some("blocked".to_owned()),
            done_progress: None,
            wait_progress: None,
            reason: None,
            own_work: None,
            model_drift: crate::model_drift::ModelDrift::Quiet,
            auto_reseat_open: false,
            block: None,
            unreachable: false,
            login: false,
            declaration: None,
            effort: None,
            ..Default::default()
        }];
        let rendered = table(&[&session]);
        let row = rendered
            .lines()
            .find(|line| line.contains("fake:lead"))
            .unwrap_or_else(|| panic!("the agent row renders: {rendered}"));
        let cells: Vec<&str> = row.split_whitespace().collect();
        assert_eq!(
            cells,
            [
                "fake:lead",
                "e795c9e9",
                "needs",
                "you",
                "(blocked)",
                "·",
                "observed:input",
                "ready"
            ],
            "reference, short id, declared state, observed frame: {rendered}"
        );
    }

    #[test]
    fn sc_017h_declared_state_cell_distinguishes_exact_value_and_no_declaration() {
        let mut session = SessionEntry::new("state-cell", Status::Running);
        session.agents = vec![AgentEntry {
            reference: "lead".to_owned(),
            alias: "claude".to_owned(),
            name: "lead".to_owned(),
            session_id: None,
            alive: Some(true),
            observed: crate::harness_state::HarnessState::Unknown,
            state: Some("blocked".to_owned()),
            done_progress: None,
            wait_progress: None,
            reason: None,
            own_work: None,
            model_drift: crate::model_drift::ModelDrift::Quiet,
            auto_reseat_open: false,
            block: None,
            unreachable: false,
            login: false,
            declaration: None,
            effort: None,
            ..Default::default()
        }];
        // The short session id now sits between the reference and the semantic
        // fields, on every status, because frozen rendered it on both grammars
        // (running, stopped) and our table omitted it.
        assert_eq!(
            row_fields(&table(&[&session]), "lead"),
            [
                "lead",
                "claude",
                "-",
                "needs",
                "you",
                "(blocked)",
                "·",
                "observed:unknown"
            ],
            "name, profile, short id, declared state"
        );

        session.agents[0].state = None;
        // TWO dashes, two different facts: the first is an absent session id,
        // the second is exact no-declaration.
        assert_eq!(
            row_fields(&table(&[&session]), "lead"),
            [
                "lead",
                "claude",
                "-",
                "no",
                "current",
                "status",
                "·",
                "observed:unknown"
            ],
            "no declaration renders the dash cell"
        );
    }

    #[test]
    fn a_stopped_seat_names_its_pending_successor_and_a_running_one_never_does() {
        let seat = |successor: Option<&str>| AgentEntry {
            reference: "lead".to_owned(),
            alias: "legacy".to_owned(),
            name: "lead".to_owned(),
            session_id: Some("11111111".to_owned()),
            successor: successor.map(ToOwned::to_owned),
            ..Default::default()
        };
        let mut stopped = SessionEntry::new("moving", Status::Stopped);
        stopped.agents = vec![seat(Some("next"))];
        let rendered = table(&[&stopped]);
        let line = rendered
            .lines()
            .find(|line| line.contains("11111111"))
            .unwrap_or_default();
        assert!(line.ends_with(" · resumes on next"), "{rendered}");

        let mut running = SessionEntry::new("moving", Status::Running);
        running.agents = vec![seat(Some("next"))];
        assert!(!table(&[&running]).contains("resumes on"));

        let mut kept = SessionEntry::new("moving", Status::Stopped);
        kept.agents = vec![seat(None)];
        assert!(!table(&[&kept]).contains("resumes on"));
    }

    #[test]
    fn a_profile_has_its_own_clipped_column() {
        let mut session = SessionEntry::new("profile-column", Status::Running);
        session.agents = vec![
            AgentEntry {
                reference: "lead".to_owned(),
                alias: "fable5".to_owned(),
                name: "lead".to_owned(),
                session_id: Some("11111111".to_owned()),
                alive: Some(true),
                observed: crate::harness_state::HarnessState::Busy,
                state: Some("working".to_owned()),
                done_progress: None,
                wait_progress: None,
                reason: None,
                own_work: None,
                model_drift: crate::model_drift::ModelDrift::Quiet,
                auto_reseat_open: false,
                block: None,
                unreachable: false,
                login: false,
                declaration: None,
                effort: None,
                ..Default::default()
            },
            AgentEntry {
                reference: "colead".to_owned(),
                alias: "gpt6astra-review".to_owned(),
                name: "colead".to_owned(),
                session_id: Some("22222222".to_owned()),
                alive: Some(true),
                observed: crate::harness_state::HarnessState::Idle,
                state: Some("working".to_owned()),
                done_progress: None,
                wait_progress: None,
                reason: None,
                own_work: None,
                model_drift: crate::model_drift::ModelDrift::Quiet,
                auto_reseat_open: false,
                block: None,
                unreachable: false,
                login: false,
                declaration: None,
                effort: None,
                ..Default::default()
            },
        ];

        let rendered = table(&[&session]);
        assert_eq!(
            row_fields(&rendered, "22222222"),
            [
                "colead",
                "gpt6astra-rev…",
                "22222222",
                "working",
                "·",
                "observed:input",
                "ready"
            ],
            "the profile is a clipped field between name and id: {rendered}"
        );
        let id_offset = |id: &str| {
            rendered
                .lines()
                .find(|line| line.contains(id))
                .and_then(|line| line.find(id).map(|offset| line[..offset].chars().count()))
        };
        assert_eq!(
            id_offset("11111111"),
            id_offset("22222222"),
            "a long profile must not shift the id column: {rendered}"
        );
    }

    #[test]
    fn sc_509b_ledger_dead_with_event_loss_is_partial_for_session_and_agent() {
        let fixture = DigestFixture::new(
            "dead-dominates",
            Some("mode=local\nseat.main=lead\nprofile.main=claude\n"),
            Some(concat!(
                r#"{"ts":"2026-05-29T14:00:00Z","actor":"_watchdog","action":"alert","target":"lead","summary":"agent process dead — dropped to shell"}"#,
                "\nnot json\n",
            )),
        );
        let entry = fixture.entry("dead-dominates");

        assert_eq!(entry.get("degraded"), Some(&json::Value::Bool(true)));
        assert_eq!(entry.get("needs_attention"), Some(&json::Value::Bool(true)));
        assert_eq!(entry.get("attention"), None);
        assert_eq!(entry.get("attention_rank"), None);
        let Some(json::Value::Arr(agents)) = entry.get("agents") else {
            panic!("the readable roster remains an array");
        };
        assert_eq!(agents[0].get("reason"), None);
        let world = Presentation::enter(&fixture.snapshot("dead-dominates"))
            .world(NOW, DEFAULT_UNANSWERED_SECS);
        assert!(
            !render(&args(&["--all"]), &world).contains("attn:"),
            "partial ledger evidence may select a row but may not name an inexact class"
        );
    }

    #[test]
    fn sc_509c_a_dead_cleared_ledger_drops_the_attn_dead_marker() {
        // The retraction has the SAME owner as the raise: the one verdict
        // classifier reads `dead-cleared` as a clear, so the rollup that
        // produced `attn:dead` takes it back down.
        let meta = Some("mode=local\nseat.main=lead\nprofile.main=claude\n");
        let alert = concat!(
            r#"{"ts":"2026-05-29T14:00:00Z","actor":"_watchdog","action":"alert","#,
            r#""target":"lead","summary":"agent process dead — dropped to shell"}"#
        );
        let cleared = concat!(
            r#"{"ts":"2026-05-29T14:05:00Z","actor":"_watchdog","action":"dead-cleared","#,
            r#""target":"lead","summary":"agent process back — resumed in place"}"#
        );

        let dead = DigestFixture::new("dead-kept", meta, Some(&format!("{alert}\n")));
        let world =
            Presentation::enter(&dead.snapshot("dead-kept")).world(NOW, DEFAULT_UNANSWERED_SECS);
        assert!(
            render(&args(&["--all"]), &world).contains("attn:dead"),
            "the positive control: the alert alone still marks the session"
        );

        let back = DigestFixture::new("dead-cleared", meta, Some(&format!("{alert}\n{cleared}\n")));
        let world =
            Presentation::enter(&back.snapshot("dead-cleared")).world(NOW, DEFAULT_UNANSWERED_SECS);
        let rendered = render(&args(&["--all"]), &world);
        assert!(
            !rendered.contains("attn:"),
            "the clear retracts the marker: {rendered}"
        );
        assert_eq!(
            back.entry("dead-cleared").get("needs_attention"),
            Some(&json::Value::Bool(false)),
            "and the digest agrees"
        );
    }

    #[test]
    fn sc_509b_a_readable_empty_roster_is_exact_and_not_degraded() {
        let fixture = DigestFixture::new("empty-roster", Some("mode=local\n"), Some(""));
        let entry = fixture.entry("empty-roster");

        assert_eq!(entry.get("degraded"), None);
        assert_eq!(entry.get("agents"), Some(&json::Value::Arr(vec![])));
        assert_eq!(
            entry.get("needs_attention"),
            Some(&json::Value::Bool(false))
        );
        assert_eq!(entry.get("attention"), Some(&json::Value::Null));
        assert_eq!(entry.get("attention_rank"), Some(&json::Value::Num(0)));
    }

    #[test]
    fn sc_509b_unrelated_meta_loss_keeps_an_exact_attention_maximum() {
        let fixture = DigestFixture::new(
            "unrelated-meta-loss",
            Some(
                "mode=local\nmode=duplicate\norigin=/repo\nwork_dir=/work\nseat.main=lead\nprofile.main=claude\n",
            ),
            Some(concat!(
                r#"{"ts":"2026-05-29T14:00:00Z","actor":"lead","action":"state","ref":"blocked"}"#,
                "\n",
            )),
        );
        let entry = fixture.entry("unrelated-meta-loss");

        // The duplicate makes only `mode` unreadable.
        assert_eq!(entry.get("degraded"), Some(&json::Value::Bool(true)));
        assert_eq!(entry.get("mode"), None);
        assert_eq!(entry.get_str("origin"), Some("/repo"));
        assert_eq!(entry.get_str("work_dir"), Some("/work"));
        assert_eq!(
            entry.get("goal"),
            Some(&json::Value::Null),
            "the absent goal is independently established despite duplicate mode"
        );
        assert_eq!(entry.get("needs_attention"), Some(&json::Value::Bool(true)));
        assert_eq!(entry.get_str("attention"), Some("blocked"));
        assert_eq!(
            entry.get("attention_rank"),
            Some(&json::Value::Num(Reason::Blocked.rank()))
        );
    }

    #[test]
    fn sc_509b_lost_roster_and_lost_events_omit_different_members() {
        let events_lost = DigestFixture::new(
            "events-separated",
            Some("mode=local\nseat.main=lead\nprofile.main=claude\n"),
            Some("not json\n"),
        )
        .entry("events-separated");
        let roster_lost = DigestFixture::new(
            "roster-separated",
            Some("mode=local\nseat.main=lead\nprofile.main=claude\nagent.worker.0=broken\n"),
            Some(concat!(
                r#"{"ts":"2026-05-29T14:00:00Z","actor":"lead","action":"state","ref":"blocked"}"#,
                "\n",
            )),
        )
        .entry("roster-separated");

        assert_eq!(events_lost.get_str("mode"), Some("local"));
        assert_eq!(events_lost.get("last_active_epoch"), None);
        assert_eq!(roster_lost.get_str("mode"), Some("local"));
        assert_eq!(
            roster_lost.get("last_active_epoch"),
            Some(&json::Value::Num(1_780_063_200)),
            "the complete event stream remains known despite roster loss"
        );
        assert_eq!(roster_lost.get("attention"), None);
        assert_eq!(roster_lost.get("attention_rank"), None);
        let Some(json::Value::Arr(agents)) = roster_lost.get("agents") else {
            panic!("the readable part of a damaged roster remains visible");
        };
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].get_str("reason"), Some("blocked"));
    }

    // ---- one clock for the stamp and for the relation it justifies ---------

    /// A real session directory whose only event is an `ask` nobody answered.
    struct Unanswered(std::path::PathBuf);

    impl Unanswered {
        fn new(tag: &str, asked_at: Timestamp) -> Self {
            let dir = std::env::temp_dir().join(format!("ae-listing-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a scratch dir");
            std::fs::write(
                dir.join("meta"),
                "mode=local\nseat.main=lead\nprofile.main=claude\nharness_session.main=e795c9e9\nseat.worker.0=hand\nprofile.worker.0=codex\nharness_session.worker.0=pending\n",
            )
            .expect("writing a fixture");
            std::fs::write(
                dir.join("events.jsonl"),
                format!(
                    concat!(
                        r#"{{"ts":"{}","actor":"lead","action":"ask","#,
                        r#""target":"hand","ref":"ae-1","summary":"nobody answered"}}"#,
                        "\n",
                    ),
                    asked_at,
                ),
            )
            .expect("writing a fixture");
            Self(dir)
        }

        fn snapshot(&self) -> Snapshot {
            Snapshot {
                sessions: vec![Classified {
                    candidate: Candidate {
                        name: "waiting".to_owned(),
                        durable: Some(DurableRecord {
                            path: self.0.clone(),
                            name: "waiting".to_owned(),
                            layout: Layout::Canonical,
                            server: ServerSelector::Missing,
                            meta_read: MetaRead::Parsed,
                            snapshot: RecordSnapshot::read(&self.0),
                        }),
                        live: None,
                    },
                    status: Status::Running,
                }],
                incomplete: Vec::new(),
            }
        }
    }

    impl Drop for Unanswered {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The stamp and the three attention members, read out of ONE rendered
    /// document, EXACTLY as the document holds them.
    fn attention_beside_its_stamp(
        document: &json::Value,
    ) -> (
        Timestamp,
        Option<&json::Value>,
        Option<&json::Value>,
        Option<&json::Value>,
    ) {
        let stamped = Timestamp::parse(
            document
                .get_str("generated_at")
                .expect("every document is stamped"),
        )
        .expect("the stamp is the documented spelling");
        let Some(json::Value::Arr(sessions)) = document.get("sessions") else {
            panic!("sessions render as an array")
        };
        let session = sessions.first().expect("the one selected session");
        (
            stamped,
            session.get("needs_attention"),
            session.get("attention"),
            session.get("attention_rank"),
        )
    }

    #[test]
    fn sc_522_the_stamp_and_unanswered_count_cannot_describe_two_moments() {
        // **THE PRECONDITION, not a convenience.**
        let asked_at = Timestamp::from_epoch(1_780_000_000);
        let fixture = Unanswered::new("sc522", asked_at);
        let snapshot = fixture.snapshot();

        // Both arms read the SAME bytes.
        for (label, offset) in [
            ("at the threshold", DEFAULT_UNANSWERED_SECS),
            ("one second past it", DEFAULT_UNANSWERED_SECS + 1),
        ] {
            let now = Timestamp::from_epoch(asked_at.epoch() + offset);
            let world = Presentation::enter(&snapshot).world(now, DEFAULT_UNANSWERED_SECS);
            let rendered = render(&args(&["--all", "--json"]), &world);
            let document = json::parse(&rendered).expect("one complete document");
            let (stamped, needs, attention, rank) = attention_beside_its_stamp(&document);

            // 1. The stamp IS the clock the caller supplied. A `generated_at`
            //    re-sampled inside render would be the wall clock and fail here.
            assert_eq!(
                stamped, now,
                "{label}: the document stamps the supplied now"
            );

            // Unanswered debt follows that same clock, outside human attention.
            let implied = asked_at.seconds_until(stamped) > DEFAULT_UNANSWERED_SECS;
            assert_eq!(
                implied,
                offset > DEFAULT_UNANSWERED_SECS,
                "{label}: the fixture sits where this test says it sits"
            );
            assert_eq!(
                needs,
                Some(&json::Value::Bool(false)),
                "{label}: unanswered debt never asks for the human"
            );

            assert_eq!(attention, Some(&json::Value::Null), "{label}");
            assert_eq!(rank, Some(&json::Value::Num(0)), "{label}");
            let Some(json::Value::Arr(sessions)) = document.get("sessions") else {
                panic!("sessions render as an array");
            };
            assert_eq!(
                sessions[0].get("unanswered"),
                Some(&json::Value::Num(i64::from(implied))),
                "{label}: the quiet count follows generated_at"
            );
        }
    }

    #[test]
    fn an_observed_model_drift_renders_its_model_on_the_agent_line() {
        let mut session = SessionEntry::new("drifted", Status::Running);
        let mut entry = agent("lead", Some(true), Some("working"));
        entry.model_drift =
            crate::model_drift::ModelDrift::Observed("Opus 5 (1M context)".to_owned());
        session.agents = vec![entry];
        let rendered = table(&[&session]);
        assert!(rendered.contains("drift:Opus 5 (1M context)"), "{rendered}");
    }
}
