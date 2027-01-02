//! The `ae list --json` document.
//!
//! One bad session degrades its own entry and the document always closes. That
//! is structural rather than guarded: a [`Digest`] is built first and rendered
//! second, and [`crate::json::Value::render`] cannot fail, so no code path emits
//! half a document.
//!
//! A member whose own source was complete is rendered whatever its value, and
//! `degraded` is aggregate visibility only: one failed source never erases a
//! fact another established. `null` is the spelling of a complete, legitimate
//! empty answer, never of an unreadable input. The additive identity fields
//! use `unknown` for missing runtime cells, `null` for no proven account join,
//! and coverage is `null` only when session status is unknown.

use crate::attention::Reason;
use crate::json::Value;
use crate::time::Timestamp;

/// The `schema_version` every SUCCESSOR digest publishes.
pub const SCHEMA_VERSION: i64 = 2;

/// Whether a session is running, stopped, or not established either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The session is live.
    Running,
    /// The session is stopped history.
    Stopped,
    /// Liveness was NOT ESTABLISHED - the recorded server was unreachable, the
    /// query failed, or ownership evidence was missing.
    Unknown,
}

impl Status {
    /// Every status, in the group order: running, unknown, stopped.
    pub const ALL: [Self; 3] = [Self::Running, Self::Unknown, Self::Stopped];

    /// The spelling example carries (`"status": "running"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Unknown => "unknown",
        }
    }
}

/// What a seat's `tier.<slot>` row means for the seat as it stands now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierCell {
    /// A codex seat: the tier reaches its next start.
    Active(crate::meta::Tier),
    /// The row sits on a seat that runs another tool (an automatic move took
    /// it off codex): kept for the seat's return, and reaching no argv.
    Inactive(crate::meta::Tier, crate::tool::ToolKind),
    /// The row is duplicated or holds another value: the next start refuses.
    Damaged,
}

impl TierCell {
    /// The cell for a seat recording `tier` and running `binary`; `None` when
    /// it records no row.
    #[must_use]
    pub fn of(
        tier: &Result<Option<crate::meta::Tier>, String>,
        binary: Option<&str>,
    ) -> Option<Self> {
        let tool = crate::tool::ToolKind::from_binary_name(binary.unwrap_or_default());
        match tier {
            Ok(None) => None,
            Ok(Some(tier)) if tool.tier_argv(*tier).is_some() => Some(Self::Active(*tier)),
            Ok(Some(tier)) => Some(Self::Inactive(*tier, tool)),
            Err(_) => Some(Self::Damaged),
        }
    }

    /// The JSON word: the recorded tier, or `damaged`.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Active(tier) | Self::Inactive(tier, _) => tier.word(),
            Self::Damaged => "damaged",
        }
    }
}

/// One entry of a session's `agents[]`.
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts of one seat, each with its own reader"
)]
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentEntry {
    /// `ref` — the display ref an agent is addressed by: `alias:name` for a v1
    /// roster row, the bare name for an identity-v2 row (`RosterEntry::reference`).
    pub reference: String,
    /// The configured alias (v1) / profile (v2) — schema 2 still publishes it.
    pub alias: String,
    /// The display name.
    pub name: String,
    /// The recorded roster slot.
    pub slot: Option<String>,
    /// The unique pane observed for the slot in this snapshot.
    pub pane: Option<String>,
    /// The captured tool session id, where one exists.
    pub session_id: Option<String>,
    /// Whether the agent's pane is alive, three-valued.
    pub alive: Option<bool>,
    /// The watchdog's positive current harness-frame observation.
    pub observed: crate::harness_state::HarnessState,
    /// Which of `hook`, `file` or `screen` gave the published hook state, while its switch is on.
    /// `--json` only.
    pub state_source: Option<String>,
    /// The agent's declared work state.
    pub state: Option<String>,
    /// Currency of the raw declaration, when one exists. Human table only.
    pub declaration_current: Option<bool>,
    /// The declared `working` is from before the seat started again. TABLE only:
    /// `--json` keeps the declaration.
    pub earlier_working: bool,
    /// Done confirmation status, for the human table only.
    pub done_progress: Option<crate::watchdog::DoneProgress>,
    /// Wait confirmation status, for the human table only.
    pub wait_progress: Option<crate::watchdog::WaitProgress>,
    /// "each agent's `reason` is its own contribution" to the session marker.
    pub reason: Option<Reason>,
    /// The standing observed condition, with its own record when available.
    /// TABLE only, same rule as `own_work`.
    pub observed_attention: Option<ObservedAttention>,
    /// What this agent is still owed by somebody else, when the event stream
    /// was readable at all. TABLE only: the JSON digest's key set is a
    /// published contract, and this is a rendering of facts `events[]` already
    /// carries rather than a new one.
    pub own_work: Option<crate::session::OwnWork>,
    /// The sender of an open ask this seat owes from before the session's last
    /// start, set while it is observed idle. TABLE only, same rule as `own_work`.
    pub owes: Option<String>,
    /// The seat's observed model drift. TABLE only, same rule as `own_work`.
    pub model_drift: crate::model_drift::ModelDrift,
    /// An auto reseat attempt is open in the seat's current limit episode.
    /// TABLE only, same rule as `own_work`.
    pub auto_reseat_open: bool,
    /// What the vendor refused, when the seat's standing `limit` is an account
    /// block and not a usage limit ([`crate::events::limit_block_kind`]). TABLE
    /// only, same rule as `own_work`: the JSON key set is a published contract.
    pub block: Option<crate::vendorblock::Kind>,
    /// The seat's one unreachable failure stands
    /// (the unreachable leg of the session alert fold). TABLE only.
    pub unreachable: bool,
    /// The seat's suspected expired login stands
    /// ([`crate::watchdog::login::standing`]). TABLE only.
    pub login: bool,
    /// The seat's own `waiting-agent` declaration is past its ceiling: the
    /// declared half of [`Self::reason`] before any alert joins it, so a login
    /// or reach failure that also reads `blocked` never claims it. Never
    /// published: the JSON key set is a published contract.
    pub ceiling: bool,
    /// The seat's `effort.<slot>` record. TABLE only, same rule as `own_work`.
    pub effort: Option<crate::effort::Stored>,
    /// The seat's `tier.<slot>` row, judged against the tool it records;
    /// `None` when the seat records no row. The table shows it beside the
    /// effort, and the JSON adds a `tier` member only when it is `Some`, so a
    /// seat without a tier keeps the published key set.
    pub tier: Option<TierCell>,
    /// A reduced context, when the owner chose one at spawn.
    pub slim: Option<Result<crate::meta::SlimSeat, ()>>,
    /// What the seat's newest declaration says in its own words, for the human
    /// surfaces. TABLE only, same rule as `own_work`: the JSON key set is a
    /// published contract. `None` means nobody asked, which only a hand-built
    /// entry says; [`crate::session::entry_from`] always answers.
    pub declaration: Option<Declaration>,
    /// Fresh roster-fact client label. JSON only.
    pub client: Option<String>,
    /// Proven recorded quota scope. JSON only; populated by
    /// [`crate::session::enrich_list_json`], otherwise no join is proven.
    pub account: Option<Account>,
    /// Fresh roster-fact model and effort. JSON only.
    pub runtime: crate::harness_state::HarnessIdentity,
    /// The live seat's native counter in the current roster, in the tool's words.
    pub auto_compact: Option<String>,
    /// The live Codex seat's percentage of context in use, including zero.
    pub context_used_percent: Option<u8>,
    /// The fresh roster fact proved a live job of the seat's tool — the RAW
    /// fact, whatever mark the seat draws. `false` without that proof.
    /// Populated by [`crate::session::enrich_list_json`]; both `ae list` modes.
    pub background_task: bool,
    /// What the running tool start did with its conversation; `None` where no
    /// start can run. Filled by `ae list` alone.
    pub conversation: Option<crate::conversation::Verdict>,
    /// The seat's pane was OBSERVED to run other known harnesses than its
    /// records name. TABLE only, same rule as `own_work`; `None` also covers
    /// every reading that proves nothing. Filled by `ae list` alone.
    pub harness_clash: Option<HarnessClash>,
    /// What the seat's last tool start measured of its harness, already worded
    /// ([`crate::toolversion::cell`]); `None` when the seat recorded none (the
    /// default, `[workspace] version_probe` is off) or its row is damaged.
    /// TABLE only, same rule as `own_work`. Filled by `ae list` alone.
    pub version: Option<String>,
    /// The `[profile_successors]` successor a STOPPED seat's next resume moves
    /// it to ([`crate::run::pair_judge::recorded_seat_successors`]). TABLE only,
    /// same rule as `own_work`. Filled by `ae list` alone.
    pub successor: Option<String>,
    /// The seat's newest declaration is `working --until` and its bound has not
    /// passed. TABLE only, same rule as `own_work`.
    pub bounded: bool,
    /// The watchdog's word for the seat's frame, `idle` or `working`, from a
    /// fresh roster fact that proves the seat's pane. TABLE only, same rule as
    /// `own_work`; [`crate::session::enrich_list_json`] fills it.
    pub frame_word: Option<&'static str>,
}

/// The winning runtime or journal attention condition for one seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedAttention {
    /// The seat's observed attention reason.
    pub reason: Reason,
    /// The record that raised this reason, absent for a runtime-only verdict.
    pub record: Option<ObservedAttentionRecord>,
}

/// The words and time of the same record that supplies the observed reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedAttentionRecord {
    /// The event action distinguishes a human prompt or suspected login.
    pub action: String,
    /// The record's detail, empty when it gave none.
    pub summary: String,
    /// When the condition was recorded.
    pub at: Timestamp,
    /// Whether the record is the seat's standing seat-level unreachable row
    /// (F9). Its words lead the brief's seat need before a declaration even
    /// when the declaration ranks higher.
    pub seat_unreachable: bool,
    /// The lead pair needs the owner when a proof challenge cannot land.
    pub unreachable_lead: bool,
}

/// A pane that runs known harnesses the seat's records do not name — for
/// DIAGNOSIS only: nothing here rewrites a record or authorises a stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessClash {
    /// What the pane's tree runs, sorted by name.
    pub runs: Vec<crate::tool::ToolKind>,
    /// The tool the seat records (`agent_bin.<slot>`).
    pub records: String,
}

/// A recorded identity's quota join key, not a vendor login identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub tool: String,
    pub source: String,
}

/// A seat's newest declaration as a person reads it: its own words and when it
/// was made, never a reason ae composed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declaration {
    /// The event source could not be read, so a declaration is neither present
    /// nor absent.
    Unreadable,
    /// The source was read and holds no declaration for this seat.
    Absent,
    /// The newest declaration: its words, possibly empty, and the second it was
    /// made, `None` when the carrier has no stamp for it.
    Made {
        reason: String,
        at: Option<i64>,
        /// The `--on` target of a CURRENT typed `waiting-agent`.
        on: Option<crate::wait_on::Target>,
        /// That typed wait ends in another session and is past the ceiling
        /// it is exempt from: drawn, never escalated.
        overdue: bool,
        /// The world proved `on` absent ([`crate::wait_on::Target::missing`]).
        missing: bool,
        /// Where `on` stands after moving ([`crate::wait_on::moved`]).
        moved: Option<crate::wait_on::Class>,
    },
}

fn printable_line(text: &str) -> String {
    crate::board::terminal_text(&crate::goal::printable(text))
}

impl Declaration {
    /// The seat's declared words, cleaned for any surface: the reason as the
    /// declaration made it, whole, with no placeholder. `None` where nothing was
    /// said (no declaration, a blank reason, an unreadable source) — the one
    /// place a task is derived, so a table cell, the JSON `task` and a
    /// placeholder can never disagree about what the seat said.
    #[must_use]
    pub fn task(&self) -> Option<String> {
        let Self::Made { reason, .. } = self else {
            return None;
        };
        let clean = printable_line(reason);
        let words = clean.trim();
        (!words.is_empty()).then(|| words.to_owned())
    }

    /// The reason words and, where there is a declaration, the age words a
    /// surface draws at `now`. A missing reason says so, an unreadable source
    /// says so, and an age is only ever a declaration's own.
    #[must_use]
    pub fn words(&self, now: Timestamp) -> (String, Option<String>) {
        match self {
            Self::Unreadable => ("reason unavailable".to_owned(), None),
            Self::Absent => ("no reason given".to_owned(), None),
            Self::Made { at, .. } => {
                let reason = self.task().unwrap_or_else(|| "no reason given".to_owned());
                let age = at.map_or_else(
                    || "age unknown".to_owned(),
                    |at| crate::brief::age(Some(now.epoch().saturating_sub(at))),
                );
                (reason, Some(age))
            }
        }
    }
}

/// Frozen's placeholder for an agent whose session id is absent or unresolved.
const ABSENT_SESSION_ID: &str = "-";

/// The literal an unresolved id is recorded as, before capture succeeds.
const PENDING_SESSION_ID: &str = "pending";

/// Frozen's short-id width, in CHARACTERS, 3158).
const SHORT_SESSION_ID_CHARS: usize = 8;

/// A current typed wait: target, proven absent, overdue age, where it moved.
pub(crate) type TypedWait<'a> = (
    &'a crate::wait_on::Target,
    bool,
    Option<String>,
    Option<crate::wait_on::Class>,
);

/// The action of the record that says a seat's pane is closed. A view makes it
/// from the pane listing; no journal holds it.
const PANE_CLOSED: &str = "pane-closed";

/// A watchdog shell death, optionally qualified by the tool's startup output.
pub(crate) const SHELL_ALERT: &str = "agent process dead — dropped to shell";

pub(crate) fn shell_alert(summary: &str) -> bool {
    summary == SHELL_ALERT
        || summary
            .strip_prefix(SHELL_ALERT)
            .is_some_and(|tail| tail.starts_with(": "))
}

impl AgentEntry {
    /// The standing question in the winning observation. A seat can also
    /// have a higher-ranked declaration, which keeps its own words.
    pub(crate) fn pane_question(&self) -> Option<String> {
        let observed = self.observed_attention.as_ref()?;
        let record = observed.record.as_ref()?;
        if observed.reason != Reason::Blocked {
            return None;
        }
        match record.action.as_str() {
            crate::dialog::OPEN_ACTION | crate::conversation::TURN_CUT => {
                Some(record.summary.clone())
            }
            "human-prompt" => {
                let question = record.summary.split(" — press: ").next()?;
                let clean = printable_line(question);
                let text = crate::event_text::clip_head(clean.trim(), 60);
                (!text.is_empty()).then(|| format!("waits at a question: {text}"))
            }
            _ => None,
        }
    }

    /// Only a qualified startup alert or a closed pane adds words to the
    /// ordinary dead mark.
    pub(crate) fn startup_failure(&self) -> Option<String> {
        let observed = self.observed_attention.as_ref()?;
        let record = observed.record.as_ref()?;
        let failed_start = record.action == "alert"
            && record.summary != SHELL_ALERT
            && shell_alert(&record.summary);
        (observed.reason == Reason::Dead && (failed_start || record.action == PANE_CLOSED))
            .then(|| printable_line(&record.summary))
    }

    /// The seat's pane is closed: the views say so instead of how its tool
    /// ended, with the way back that keeps the conversations.
    pub(crate) fn say_pane_closed(&mut self, session: &str, now: Timestamp) {
        let at = self
            .observed_attention
            .as_ref()
            .and_then(|seen| seen.record.as_ref())
            .map_or(now, |record| record.at);
        self.observed_attention = Some(ObservedAttention {
            reason: Reason::Dead,
            record: Some(ObservedAttentionRecord {
                action: PANE_CLOSED.to_owned(),
                summary: format!(
                    "pane closed; run ae stop {session} then ae {session} (ends every tool in {session})"
                ),
                at,
                seat_unreachable: false,
                unreachable_lead: false,
            }),
        });
    }

    /// A CURRENT typed wait: its target, whether the world proved it absent,
    /// past the ceiling it is exempt from, how long it is overdue, and where it
    /// moved.
    #[must_use]
    pub(crate) fn typed_wait(&self, now: Timestamp) -> Option<TypedWait<'_>> {
        let Some(Declaration::Made {
            on: Some(on),
            at,
            overdue,
            missing,
            moved,
            ..
        }) = &self.declaration
        else {
            return None;
        };
        let age = at.map(|at| now.epoch().saturating_sub(at));
        Some((
            on,
            *missing,
            overdue.then(|| crate::brief::age(age)),
            *moved,
        ))
    }

    /// [`Self::typed_wait`] in one cell's words.
    #[must_use]
    pub(crate) fn wait_words(&self, now: Timestamp) -> Option<String> {
        let (on, missing, overdue, moved) = self.typed_wait(now)?;
        let mut words = on.words(missing, moved);
        if let Some(age) = overdue {
            words.push_str(" · overdue ");
            words.push_str(&age);
        }
        Some(words)
    }

    /// The DISPLAY session id — frozen's short form, shared by BOTH surfaces.
    #[must_use]
    pub(crate) fn display_session_id(&self) -> &str {
        let Some(id) = self.session_id.as_deref() else {
            return ABSENT_SESSION_ID;
        };
        if id.is_empty() || id == PENDING_SESSION_ID {
            return ABSENT_SESSION_ID;
        }
        match id.char_indices().nth(SHORT_SESSION_ID_CHARS) {
            // The ninth character's offset, so the slice is the first eight —
            // and it is a char boundary by construction, never a byte cut.
            Some((end, _)) => &id[..end],
            None => id,
        }
    }

    /// The TABLE's session id: [`Self::display_session_id`], except that a
    /// literal `pending` row says so. JSON keeps the dash.
    #[must_use]
    pub(crate) fn table_session_id(&self) -> &str {
        match self.session_id.as_deref() {
            Some(PENDING_SESSION_ID) => PENDING_SESSION_ID,
            _ => self.display_session_id(),
        }
    }

    /// This agent as object.
    #[must_use]
    pub fn to_json(&self) -> Value {
        self.to_json_with_event_knowledge(true, false)
    }

    fn push_counter(&self, fields: &mut Vec<(String, Value)>) {
        if let Some(counter) = &self.auto_compact {
            fields.push(("auto_compact".to_owned(), Value::str(counter)));
        }
        if let Some(used) = self.context_used_percent {
            fields.push((
                "context_used_percent".to_owned(),
                Value::Num(i64::from(used)),
            ));
        }
    }

    /// This agent as object when the event source may be incomplete.
    fn to_json_with_event_knowledge(
        &self,
        events_complete: bool,
        runtime_dead_established: bool,
    ) -> Value {
        let mut fields = vec![
            ("ref".to_owned(), Value::str(&self.reference)),
            ("alias".to_owned(), Value::str(&self.alias)),
            ("name".to_owned(), Value::str(&self.name)),
        ];
        push_str_or_null(&mut fields, "slot", self.slot.as_deref());
        push_str_or_null(&mut fields, "pane", self.pane.as_deref());
        // Unconditional: an `AgentEntry` exists only because the roster was READ
        // (membership is roster-defined), so the
        // question "was this member readable" is answered yes by the entry's
        // existence. A session that lost its roster renders no agent entries.
        fields.push((
            "session_id".to_owned(),
            Value::str(self.display_session_id()),
        ));
        // Present even when null — see the field's own docs.
        fields.push((
            "alive".to_owned(),
            self.alive.map_or(Value::Null, Value::Bool),
        ));
        fields.push(("observed".to_owned(), Value::str(self.observed.as_str())));
        if let Some(source) = &self.state_source {
            fields.push(("state_source".to_owned(), Value::str(source)));
        }
        if events_complete {
            push_str_or_null(&mut fields, "state", self.state.as_deref());
        }
        // `reason: null` means no contribution exists only when all inputs that
        // could add or supersede one were read.
        if events_complete
            || (runtime_dead_established && self.reason.is_some_and(Reason::is_severity_maximum))
        {
            fields.push((
                "reason".to_owned(),
                self.reason
                    .map_or(Value::Null, |reason| Value::str(reason.as_str())),
            ));
        }
        fields.push((
            "client".to_owned(),
            Value::str(self.client.as_deref().unwrap_or("unknown")),
        ));
        fields.push((
            "account".to_owned(),
            self.account.as_ref().map_or(Value::Null, |account| {
                Value::Obj(vec![
                    ("tool".to_owned(), Value::str(&account.tool)),
                    ("source".to_owned(), Value::str(&account.source)),
                ])
            }),
        ));
        fields.push((
            "runtime".to_owned(),
            Value::Obj(vec![
                (
                    "model".to_owned(),
                    Value::str(self.runtime.model.as_deref().unwrap_or("unknown")),
                ),
                (
                    "effort".to_owned(),
                    Value::str(self.runtime.effort.as_deref().unwrap_or("unknown")),
                ),
            ]),
        ));
        fields.push((
            "conversation".to_owned(),
            self.conversation
                .as_ref()
                .map_or(Value::Null, conversation_json),
        ));
        // The declared words (the `state` reason): `null` means the journal was
        // read and holds none, so an unreadable or incomplete source — or an
        // entry nobody asked — says nothing rather than claim there is none.
        // `reason` above stays the attention reason.
        if events_complete
            && let Some(declaration) = &self.declaration
            && !matches!(declaration, Declaration::Unreadable)
        {
            push_str_or_null(&mut fields, "task", declaration.task().as_deref());
        }
        self.push_counter(&mut fields);
        // Last except for an explicit tier: `task` above keeps the declared words.
        fields.push((
            "background_task".to_owned(),
            Value::Bool(self.background_task),
        ));
        // Optional additions keep an ordinary seat’s published key set intact.
        if let Some(form) = &self.slim {
            fields.push((
                "slim".to_owned(),
                Value::str(form.as_ref().map_or("damaged", |seat| seat.form.word())),
            ));
            if let Ok(seat) = form {
                for (key, names) in [("mcp", &seat.mcp), ("skill", &seat.skill)] {
                    if !names.is_empty() {
                        fields.push((
                            key.to_owned(),
                            Value::Arr(names.iter().map(Value::str).collect()),
                        ));
                    }
                }
            }
        }
        if let Some(cell) = self.tier {
            fields.push(("tier".to_owned(), Value::str(cell.word())));
        }
        Value::Obj(fields)
    }
}

/// The additive `conversation` member: the choice when current, else why not.
fn conversation_json(verdict: &crate::conversation::Verdict) -> Value {
    use crate::conversation::Verdict;
    let record = match verdict {
        Verdict::Current(record) => Some(record),
        Verdict::Unknown(_) => None,
    };
    let cause = record.and_then(|record| match record.start {
        crate::conversation::Start::Lost(cause) => Some(cause.word()),
        _ => None,
    });
    let current = if record.is_some() { "yes" } else { "unknown" };
    let fields = [
        ("start", record.map(|record| record.start.word())),
        ("cause", cause),
        ("prior", record.and_then(|record| record.prior.as_deref())),
        ("current", Some(current)),
        ("why", verdict.why()),
    ];
    Value::Obj(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.map_or(Value::Null, Value::str)))
            .collect(),
    )
}

/// Which sources settled each optional digest member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FactState {
    /// The source settled this member, including a legitimate empty value.
    Complete,
    /// The source lost data that could affect this member.
    Incomplete,
}

impl FactState {
    /// Whether this member may render its legitimate empty value.
    #[must_use]
    pub(crate) const fn is_complete(self) -> bool {
        matches!(self, Self::Complete)
    }

    /// Turn a source-completeness predicate into its provenance state.
    #[must_use]
    pub(crate) const fn from_complete(complete: bool) -> Self {
        if complete {
            Self::Complete
        } else {
            Self::Incomplete
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RenderKnowledge {
    /// The corresponding `meta` member was read completely.
    pub mode: FactState,
    /// The corresponding `meta` member was read completely.
    pub origin: FactState,
    /// The corresponding `meta` member was read completely.
    pub work_dir: FactState,
    /// The corresponding `meta` member was read completely.
    pub goal: FactState,
    /// The event stream was complete for event-derived members.
    pub events: FactState,
    /// The roster was fully enumerable, including a readable empty roster.
    pub roster: FactState,
}

impl RenderKnowledge {
    const fn complete() -> Self {
        Self {
            mode: FactState::Complete,
            origin: FactState::Complete,
            work_dir: FactState::Complete,
            goal: FactState::Complete,
            events: FactState::Complete,
            roster: FactState::Complete,
        }
    }

    const fn unavailable() -> Self {
        Self {
            mode: FactState::Incomplete,
            origin: FactState::Incomplete,
            work_dir: FactState::Incomplete,
            goal: FactState::Incomplete,
            events: FactState::Incomplete,
            roster: FactState::Incomplete,
        }
    }
}

/// One unread relay reply or closure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnreadEntry {
    /// The relay request id.
    pub(crate) id: String,
    /// The current name of the session holding the claimed target uuid.
    pub(crate) session: String,
    /// A body nonce, `cancelled` or `retired`.
    pub(crate) mark: String,
}

/// The unread relay evidence of the orchestrator.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct UnreadRelays {
    /// The replies and closures still unread, sorted by id and mark.
    pub(crate) entries: Vec<UnreadEntry>,
    /// The ids whose own attempt still exists, even when damaged.
    pub(crate) claimed_ids: std::collections::BTreeSet<String>,
    /// One or more targets or claimed replies could not be read as a whole.
    pub(crate) incomplete: bool,
}

/// The fleet's unread relay count, or the reason it cannot be proved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnreadRelayCount {
    /// A positive count; incomplete evidence makes it a lower bound.
    Known {
        /// The number of proved unread replies and closures.
        count: usize,
        /// Some relay evidence is missing.
        incomplete: bool,
    },
    /// The count could not be established.
    Unknown(String),
}

impl UnreadRelayCount {
    /// A count or reason without the label, for the compact app header.
    pub(crate) fn value(&self) -> String {
        match self {
            Self::Known { count, incomplete } => {
                let bound = if *incomplete { "+?" } else { "" };
                format!("{count}{bound}")
            }
            Self::Unknown(reason) => format!("unknown ({reason})"),
        }
    }

    /// The fleet label with the count or reason.
    pub(crate) fn line(&self) -> String {
        format!("relay replies unread: {}", self.value())
    }
}

impl UnreadRelays {
    /// A whole zero has no display; an incomplete zero has a reason.
    pub(crate) fn count(&self) -> Option<UnreadRelayCount> {
        let count = self.entries.len();
        if count > 0 {
            Some(UnreadRelayCount::Known {
                count,
                incomplete: self.incomplete,
            })
        } else {
            self.incomplete
                .then(|| UnreadRelayCount::Unknown("incomplete relay evidence".to_owned()))
        }
    }
    /// An overview counts replies and closures, with at most five distinct
    /// ids and a lower-bound marker when some evidence is missing.
    pub(crate) fn line(&self) -> Option<String> {
        let line = self.count()?.line();
        if self.entries.is_empty() {
            return Some(line);
        }
        let mut seen = std::collections::BTreeSet::new();
        let distinct_ids: Vec<&str> = self
            .entries
            .iter()
            .map(|entry| entry.id.as_str())
            .filter(|id| seen.insert(*id))
            .collect();
        let distinct = distinct_ids.len();
        let mut ids: Vec<&str> = distinct_ids.into_iter().take(5).collect();
        let more = format!("+{} more", distinct.saturating_sub(ids.len()));
        if distinct > ids.len() {
            ids.push(&more);
        }
        Some(format!("{line} ({})", ids.join(", ")))
    }
}

/// One entry of the digest's `sessions[]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    /// CLI diagnostics for this particular durable record. Outside the JSON contract.
    pub(crate) file_warnings: Vec<String>,
    /// The session's name.
    pub name: String,
    /// Running or stopped.
    pub status: Status,
    /// The session's own uuid: the meta's one canonical `session_id`, lower-case.
    /// `None` when the meta is unreadable or names no usable one (no row, a
    /// malformed row, or two rows).
    pub session_uuid: Option<String>,
    /// The copy mode the session was started in.
    pub mode: Option<String>,
    /// Where the session came from.
    pub origin: Option<String>,
    /// The working directory its agents run in.
    pub work_dir: Option<String>,
    /// The session's one-line objective.
    pub goal: Option<String>,
    /// The ae version captured when this session was created.
    pub ae_version: Option<String>,
    /// Whether this session is BEHIND the core reading it — its `meta_version`
    /// is not the current one, or its pinned `ae_core` is not the binary this
    /// process is. Human listing only: it is a fact about the READER as much as
    /// about the session, so it is not a document field.
    pub behind: bool,
    /// When that goal was last set — "age it for staleness".
    pub goal_set_epoch: Option<i64>,
    /// The session's live git branch.
    pub branch: Option<String>,
    /// When the session last did anything ae could see.
    pub last_active_epoch: Option<i64>,
    /// The session's newest AI answer to the human, for the sidebar's
    /// ordering (not a document field): the newest `reply` addressed to a
    /// human sink ([`crate::tracked::is_human_sink`]).
    pub answer_epoch: Option<i64>,
    /// When the session was first created.
    pub created_epoch: Option<i64>,
    /// When the session was most recently launched or resumed.
    pub started_epoch: Option<i64>,
    /// The session-level rollup.
    pub attention: Option<Reason>,
    /// Open requests waiting past the unanswered threshold that their target
    /// has not accepted — request debt, never a reason. `None` when the
    /// journal read was not complete, so no exact count exists.
    pub unanswered: Option<usize>,
    /// When the oldest of those was sent (not a document field).
    pub unanswered_oldest_epoch: Option<i64>,
    /// The session's agents.
    pub agents: Vec<AgentEntry>,
    /// The agent occupying the typed `main` roster slot, when established.
    /// Kept separately because roster file order is not seat identity.
    pub main_agent: Option<String>,
    /// Whether this entry suffered ACTUAL read/parse loss.
    pub degraded: bool,
    /// Per-member source completeness.
    knowledge: RenderKnowledge,
    /// Roster references whose `Dead` came from a complete, typed runtime
    /// hand-in.
    established_runtime_dead_agents: Vec<String>,
    /// Where the session's waits end ([`crate::wait_on::session_end`]).
    /// TABLE only, like [`AgentEntry::own_work`]: the JSON key set is a
    /// published contract.
    pub(crate) wait_end: Option<crate::wait_on::End>,
    /// Each running seat whose instructions are not shown to be the render
    /// this core would hand it now, by agent name, in roster order. TABLE and
    /// brief only, like [`Self::wait_end`]: `ae list` and `ae brief` fill it,
    /// and the JSON key set is a published contract.
    pub(crate) instructions: Vec<(String, StaleInstructions)>,
    /// Each running seat whose brief still waits on a pane blocker its refusal
    /// named, by agent name, in roster order: the clause as the refusal
    /// wrote it (a pane quote is marked as pane text). `ae brief` only,
    /// filled with [`Self::instructions`]; the JSON key set is a published
    /// contract and the table keeps its format.
    pub(crate) pending_briefs: Vec<(String, String)>,
    /// The main seat's requested reseat, for the table and briefs only.
    pub(crate) requested_reseat: Option<RequestedReseatDisplay>,
    /// The proved orchestrator's own unread relay evidence from this fleet
    /// read. The JSON key set stays the published contract.
    pub(crate) unread_relays: Option<UnreadRelays>,
    /// The local reset time of each seat at its usage limit, by agent name, where recorded.
    pub(crate) limit_resets: std::collections::BTreeMap<String, String>,
}

/// A concise table cell and the corresponding explanation for a seat's brief.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequestedReseatDisplay {
    pub(crate) list: String,
    pub(crate) brief: String,
}

/// A running seat whose instructions ae cannot show to be the ones this core
/// renders for it now, with the exact command that hands it the current ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StaleInstructions {
    /// The launch fingerprint, or a launch-bound charter older than the one
    /// the seat's current prompt teaches, proves other instructions.
    Stale {
        /// What the owner types.
        recover: String,
    },
    /// No launch fingerprint for the running launch: what the seat holds is
    /// unknown.
    Unrecorded {
        /// What the owner types.
        recover: String,
    },
    /// The render a start would hand the seat cannot be produced.
    Unavailable {
        /// The seat read's refusal, which the recovery start meets too.
        why: String,
        /// What the owner types once that is fixed.
        recover: String,
    },
    /// The seat's proof does not show its instructions current.
    Owed {
        verdict: crate::policy::Verdict,
        age: crate::policy::Age,
        /// The watchdog sent the current render as a turn, which proves no
        /// adoption.
        sent: bool,
        /// What brings the seat to the current instructions, when anything
        /// does.
        recover: Option<String>,
    },
    /// A current worker, which was handed only a pointer to the spend policy:
    /// for `ae brief` alone.
    Pointer,
}

/// What follows the seat in both spellings of an [`StaleInstructions::Owed`].
fn owed_tail(age: crate::policy::Age, sent: bool, recover: Option<&str>) -> String {
    let mut tail = format!(" · {}", age.shown());
    if sent {
        tail.push_str(" · update sent, not proved adopted");
    }
    if let Some(recover) = recover {
        tail.push_str(" · recover: ");
        tail.push_str(recover);
    }
    tail
}

impl StaleInstructions {
    /// A pane question takes precedence over any command for the same debt.
    pub(crate) fn answer_first(&mut self) {
        let advice = "answer the question in its pane first";
        match self {
            Self::Stale { recover }
            | Self::Unrecorded { recover }
            | Self::Unavailable { recover, .. } => {
                advice.clone_into(recover);
            }
            Self::Owed { recover, .. } => *recover = Some(advice.to_owned()),
            Self::Pointer => {}
        }
    }

    /// The debt this fact tells once it is old, with its way back: `None` for every other fact.
    #[must_use]
    pub(crate) fn told(&self) -> Option<(crate::policy::Class, Option<&str>)> {
        match self {
            Self::Owed {
                verdict,
                age,
                recover,
                ..
            } if age.is_told() => Some((verdict.class()?, recover.as_deref())),
            _ => None,
        }
    }

    /// The `ae list` atom for an agent line, with its leading separator. A seat
    /// that is only not proved gets the bare words: `ae brief` tells the rest.
    #[must_use]
    pub(crate) fn atom(&self) -> String {
        let version = crate::shape::VERSION;
        match self {
            Self::Stale { recover } => {
                format!(" · instructions stale since ae {version} · recover: {recover}")
            }
            Self::Unrecorded { recover } => format!(
                " · instructions unverified (no launch fingerprint for ae {version}) · recover: {recover}"
            ),
            Self::Unavailable { why, recover } => {
                format!(" · instructions unverified: {why} · fix that first, then: {recover}")
            }
            Self::Owed {
                verdict: crate::policy::Verdict::NotProved,
                ..
            } => " · instructions not proved".to_owned(),
            Self::Owed {
                verdict,
                age,
                sent,
                recover,
            } => verdict.shown().map_or_else(String::new, |shown| {
                format!(
                    " · instructions {shown}{}",
                    owed_tail(*age, *sent, recover.as_deref())
                )
            }),
            Self::Pointer => String::new(),
        }
    }

    /// The `ae brief` line for the seat `agent`, indented, without a newline.
    #[must_use]
    pub(crate) fn brief_line(&self, agent: &str) -> String {
        let version = crate::shape::VERSION;
        match self {
            Self::Stale { recover } => {
                format!("  instructions stale since ae {version}: {agent} · recover: {recover}")
            }
            Self::Unrecorded { recover } => format!(
                "  instructions unverified (no launch fingerprint for ae {version}): {agent} · recover: {recover}"
            ),
            Self::Unavailable { why, recover } => format!(
                "  instructions unverified: {agent}: {why} · fix that first, then: {recover}"
            ),
            Self::Owed {
                verdict,
                age,
                sent,
                recover,
            } => format!(
                "  instructions {}: {agent}{}",
                verdict.shown().unwrap_or_default(),
                owed_tail(*age, *sent, recover.as_deref())
            ),
            Self::Pointer => format!("  spend policy by pointer, not verified: {agent}"),
        }
    }
}

impl SessionEntry {
    /// A session entry with nothing established beyond its identity.
    #[must_use]
    pub fn new<N: Into<String>>(name: N, status: Status) -> Self {
        Self {
            file_warnings: Vec::new(),
            name: name.into(),
            status,
            session_uuid: None,
            mode: None,
            origin: None,
            work_dir: None,
            goal: None,
            ae_version: None,
            behind: false,
            goal_set_epoch: None,
            branch: None,
            last_active_epoch: None,
            answer_epoch: None,
            created_epoch: None,
            started_epoch: None,
            attention: None,
            unanswered: None,
            unanswered_oldest_epoch: None,
            agents: Vec::new(),
            main_agent: None,
            degraded: false,
            knowledge: RenderKnowledge::complete(),
            established_runtime_dead_agents: Vec::new(),
            wait_end: None,
            instructions: Vec::new(),
            pending_briefs: Vec::new(),
            requested_reseat: None,
            unread_relays: None,
            limit_resets: std::collections::BTreeMap::new(),
        }
    }

    /// What a person is told when their line goes to a seat at its usage limit.
    pub(crate) fn limit_note(&self, seat: &str) -> Option<String> {
        let agent = self.agents.iter().find(|agent| agent.name == seat)?;
        let limited = agent.reason == Some(Reason::Limit) && agent.block.is_none();
        let reset = self.limit_resets.get(seat);
        let when = reset.map_or_else(String::new, |at| format!(", resets {at}"));
        limited.then(|| format!("{seat} is out of quota{when}; your message waits"))
    }

    /// The degraded entry: identity kept, everything unreadable
    /// dropped, the loss visible, the document unharmed.
    #[must_use]
    pub fn degraded<N: Into<String>>(name: N, status: Status) -> Self {
        let mut entry = Self::new(name, status);
        entry.degraded = true;
        entry.knowledge = RenderKnowledge::unavailable();
        entry
    }

    /// Attach the source knowledge captured at the presentation boundary.
    pub(crate) fn set_render_knowledge(&mut self, knowledge: RenderKnowledge) {
        self.knowledge = knowledge;
    }

    /// Bind the independently established runtime maximum facts produced with
    /// this raw snapshot.
    pub(crate) fn set_established_runtime_dead_agents(&mut self, agents: Vec<String>) {
        self.established_runtime_dead_agents = agents;
    }

    /// Whether the session's attention maximum is exact enough to render.
    #[must_use]
    pub(crate) fn attention_is_exact(&self) -> bool {
        (self.knowledge.roster.is_complete() && self.knowledge.events.is_complete())
            || (self.attention.is_some_and(Reason::is_severity_maximum)
                && !self.established_runtime_dead_agents.is_empty())
    }

    /// Where the session's waits end, in the words a session row draws.
    #[must_use]
    pub(crate) fn wait_end_words(&self) -> Option<String> {
        self.wait_end.as_ref().map(crate::wait_on::End::words)
    }

    /// This session's seat names, only when its roster was read completely.
    #[must_use]
    pub(crate) fn known_roster(&self) -> Option<Vec<String>> {
        self.knowledge
            .roster
            .is_complete()
            .then(|| self.agents.iter().map(|agent| agent.name.clone()).collect())
    }

    /// Mark each typed wait target a complete roster of `rosters` (session
    /// name, [`Self::known_roster`]) or the `sessions` inventory, when
    /// complete, proves absent.
    pub(crate) fn resolve_waits(
        &mut self,
        sessions: Option<&[&str]>,
        rosters: &[(String, Option<Vec<String>>)],
    ) {
        let own = self.name.clone();
        let roster_of = |session: Option<&str>| {
            let session = session.unwrap_or(&own);
            rosters
                .iter()
                .find(|(name, _)| name == session)
                .and_then(|(_, roster)| roster.as_deref())
        };
        for agent in &mut self.agents {
            if let Some(Declaration::Made {
                on: Some(on),
                missing,
                ..
            }) = &mut agent.declaration
            {
                *missing = on.missing(roster_of, sessions);
            }
        }
    }

    /// Whether event-derived agent state is exact enough for a human cell.
    #[must_use]
    pub(crate) const fn agent_state_is_exact(&self) -> bool {
        self.knowledge.events.is_complete()
    }

    /// The most actionable reason among this session's seats that needs the
    /// human, or `None` — [`Reason::needs_you_rollup`] over every seat's
    /// reason, so a `stale` seat's severity never hides another seat's
    /// blocker.
    #[must_use]
    pub fn needs_you(&self) -> Option<Reason> {
        Reason::needs_you_rollup(
            self.agents
                .iter()
                .filter_map(|agent| agent.reason)
                .chain(self.attention),
        )
    }

    /// Whether this session needs a human — `needs_attention`.
    #[must_use]
    pub fn needs_attention(&self) -> bool {
        self.needs_you().is_some()
    }

    /// This session as object.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut fields = vec![
            ("name".to_owned(), Value::str(&self.name)),
            ("status".to_owned(), Value::str(self.status.as_str())),
            // Always present, and the one place this document says `unknown`
            // rather than omitting a member: a reader that needs the session's
            // identity asks for it by this key, and an absent key would not
            // tell it whether the uuid was unreadable or the producer old.
            (
                "uuid".to_owned(),
                Value::str(self.session_uuid.as_deref().unwrap_or("unknown")),
            ),
        ];
        // Source knowledge, never aggregate loss, selects presence.
        push_known_str(
            &mut fields,
            "mode",
            self.mode.as_deref(),
            self.knowledge.mode.is_complete(),
        );
        push_known_str(
            &mut fields,
            "origin",
            self.origin.as_deref(),
            self.knowledge.origin.is_complete(),
        );
        push_known_str(
            &mut fields,
            "work_dir",
            self.work_dir.as_deref(),
            self.knowledge.work_dir.is_complete(),
        );
        push_known_str(
            &mut fields,
            "goal",
            self.goal.as_deref(),
            self.knowledge.goal.is_complete(),
        );
        push_known_num(
            &mut fields,
            "goal_set_epoch",
            self.goal_set_epoch,
            self.knowledge.events.is_complete(),
        );
        // The runtime has not supplied watchdog or git-branch observation.
        if self.degraded {
            if let Some(branch) = self.branch.as_deref() {
                fields.push(("branch".to_owned(), Value::str(branch)));
            }
        } else {
            push_str_or_null(&mut fields, "branch", self.branch.as_deref());
        }
        push_known_num(
            &mut fields,
            "last_active_epoch",
            self.last_active_epoch,
            self.knowledge.events.is_complete(),
        );
        fields.push((
            "needs_attention".to_owned(),
            Value::Bool(self.needs_attention()),
        ));
        // `needs_attention` always renders its partial-evidence value.
        if self.attention_is_exact() {
            fields.push((
                "attention".to_owned(),
                self.attention
                    .map_or(Value::Null, |reason| Value::str(reason.as_str())),
            ));
            fields.push((
                "attention_rank".to_owned(),
                Value::Num(self.attention.map_or(0, Reason::rank)),
            ));
        }
        // Present only when the journal read was complete: an unreadable
        // count is not an exact zero.
        if let Some(count) = self.unanswered {
            fields.push((
                "unanswered".to_owned(),
                Value::Num(i64::try_from(count).unwrap_or(i64::MAX)),
            ));
        }
        fields.push((
            "agents".to_owned(),
            Value::Arr(
                self.agents
                    .iter()
                    .map(|agent| {
                        agent.to_json_with_event_knowledge(
                            self.knowledge.events.is_complete(),
                            self.established_runtime_dead_agents
                                .iter()
                                .any(|reference| reference == &agent.reference),
                        )
                    })
                    .collect(),
            ),
        ));
        // Additive: present only when true.
        if self.degraded {
            fields.push(("degraded".to_owned(), Value::Bool(true)));
        }
        fields.push(("coverage".to_owned(), self.coverage()));
        Value::Obj(fields)
    }

    fn coverage(&self) -> Value {
        if self.status == Status::Unknown {
            return Value::Null;
        }
        let mut joined = 0;
        let mut live = 0;
        let mut unknown = 0;
        if self.status == Status::Running {
            for agent in &self.agents {
                match agent.alive {
                    Some(true) => {
                        live += 1;
                        joined += i64::from(agent.account.is_some());
                    }
                    None => unknown += 1,
                    Some(false) => {}
                }
            }
        }
        Value::Obj(vec![
            ("joined_live_seats".to_owned(), Value::Num(joined)),
            ("live_seats".to_owned(), Value::Num(live)),
            ("unknown_seats".to_owned(), Value::Num(unknown)),
        ])
    }
}

/// The whole `ae list --json` document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest {
    /// When this snapshot was taken.
    pub generated_at: Timestamp,
    /// The sessions the active filters selected.
    pub sessions: Vec<SessionEntry>,
    /// Whether every enumeration completed.
    pub inventory_complete: bool,
}

impl Digest {
    /// A digest of `sessions`, stamped `generated_at`, carrying the
    /// completeness fact.
    #[must_use]
    pub fn new(
        generated_at: Timestamp,
        sessions: Vec<SessionEntry>,
        inventory_complete: bool,
    ) -> Self {
        Self {
            generated_at,
            sessions,
            inventory_complete,
        }
    }

    /// The document as a JSON value.
    #[must_use]
    pub fn to_json(&self) -> Value {
        Value::obj([
            ("schema_version", Value::Num(SCHEMA_VERSION)),
            ("generated_at", Value::str(self.generated_at.to_string())),
            (
                "sessions",
                Value::Arr(self.sessions.iter().map(SessionEntry::to_json).collect()),
            ),
            // An additional member of every successor document.
            ("inventory_complete", Value::Bool(self.inventory_complete)),
        ])
    }

    /// The document as the bytes `ae list --json` prints.
    ///
    /// Infallible by construction — see the note on this module.
    ///
    /// ```
    /// use ae::digest::{Digest, SessionEntry, Status};
    /// use ae::time::Timestamp;
    ///
    /// let digest = Digest::new(
    ///     Timestamp::from_epoch(0),
    ///     vec![SessionEntry::new("my-feature", Status::Running)],
    ///     true,
    /// );
    /// assert!(digest.render().contains(r#""schema_version":2"#));
    /// ```
    #[must_use]
    pub fn render(&self) -> String {
        self.to_json().render()
    }
}

/// Render a nullable string only when its own source completed.
fn push_known_str<S: AsRef<str>>(
    fields: &mut Vec<(String, Value)>,
    key: &str,
    value: Option<S>,
    known: bool,
) {
    if known {
        push_str_or_null(fields, key, value);
    }
}

/// Render a nullable number only when its own source completed.
fn push_known_num(fields: &mut Vec<(String, Value)>, key: &str, value: Option<i64>, known: bool) {
    if known {
        push_num_or_null(fields, key, value);
    }
}

/// Push a string field, or an explicit `null` — presence rule.
fn push_str_or_null<S: AsRef<str>>(fields: &mut Vec<(String, Value)>, key: &str, value: Option<S>) {
    fields.push((
        key.to_owned(),
        value.map_or(Value::Null, |value| Value::str(value.as_ref())),
    ));
}

/// Push a numeric field, or an explicit `null`.
fn push_num_or_null(fields: &mut Vec<(String, Value)>, key: &str, value: Option<i64>) {
    fields.push((key.to_owned(), value.map_or(Value::Null, Value::Num)));
}

#[cfg(test)]
mod tests {
    use super::{
        ABSENT_SESSION_ID, AgentEntry, Digest, SCHEMA_VERSION, SessionEntry, StaleInstructions,
        Status,
    };

    /// A tier row is active on a client with a switch, inactive (naming the
    /// tool) on one without, damaged when unreadable, and absent without a row.
    #[test]
    fn a_tier_cell_judges_the_row_against_the_tool_it_records() {
        use super::TierCell;
        use crate::meta::Tier;
        use crate::tool::ToolKind;
        assert_eq!(TierCell::of(&Ok(None), Some("codex")), None);
        assert_eq!(
            TierCell::of(&Ok(Some(Tier::Fast)), Some("codex")),
            Some(TierCell::Active(Tier::Fast))
        );
        assert_eq!(
            TierCell::of(&Ok(Some(Tier::Standard)), Some("claude")),
            Some(TierCell::Inactive(Tier::Standard, ToolKind::Claude))
        );
        assert_eq!(
            TierCell::of(&Err("twice".to_owned()), Some("codex")),
            Some(TierCell::Damaged)
        );
        assert_eq!(
            TierCell::of(&Ok(Some(Tier::Fast)), None),
            Some(TierCell::Inactive(Tier::Fast, ToolKind::Unknown))
        );
        assert_eq!(TierCell::Active(Tier::Fast).word(), "fast");
        assert_eq!(
            TierCell::Inactive(Tier::Standard, ToolKind::Claude).word(),
            "standard"
        );
        assert_eq!(TierCell::Damaged.word(), "damaged");
    }

    /// The JSON adds `tier` as the LAST member, and only for a seat with a row.
    #[test]
    fn the_agent_json_adds_tier_last_and_only_when_recorded() {
        use super::TierCell;
        use crate::meta::Tier;
        let plain = AgentEntry::default().to_json().render();
        assert!(!plain.contains("\"tier\""), "{plain}");
        let fast = AgentEntry {
            tier: Some(TierCell::Active(Tier::Fast)),
            ..AgentEntry::default()
        }
        .to_json()
        .render();
        assert!(fast.ends_with(",\"tier\":\"fast\"}"), "{fast}");
    }
    /// Frozen normalised the agent session id at PARSE time and both of its
    /// surfaces rendered the normalised value: an eight-character prefix, or a
    /// dash for absent and `pending`.
    #[test]
    fn sc_509_the_agent_session_id_renders_frozen_s_short_form_never_null_or_raw() {
        let cases = [
            (None, "-", "an absent id is frozen's dash, not JSON null"),
            (
                Some(""),
                "-",
                "an empty recorded id normalises like an absent one",
            ),
            (
                Some("pending"),
                "-",
                "the literal `pending` is not a session id",
            ),
            (
                Some("11111111"),
                "11111111",
                "a captured eight-char id is unchanged",
            ),
            (
                Some("e795c9e9-1c2b-4a3d-8e5f-0a1b2c3d4e5f"),
                "e795c9e9",
                "a full uuid is truncated to frozen's eight characters",
            ),
            (
                Some("abc"),
                "abc",
                "an id shorter than eight characters is whole",
            ),
        ];
        for (recorded, want, why) in cases {
            let agent = AgentEntry {
                reference: "fake:lead".to_owned(),
                alias: "fake".to_owned(),
                name: "lead".to_owned(),
                session_id: recorded.map(ToOwned::to_owned),
                alive: Some(true),
                observed: crate::harness_state::HarnessState::Unknown,
                state: None,
                done_progress: None,
                wait_progress: None,
                reason: None,
                own_work: None,
                model_drift: crate::model_drift::ModelDrift::Quiet,
                auto_reseat_open: false,
                block: None,
                observed_attention: None,
                unreachable: false,
                login: false,
                declaration: None,
                effort: None,
                ..Default::default()
            };
            assert_eq!(agent.display_session_id(), want, "{why}");
            // The RAW field is untouched: resume and capture logic still need it.
            assert_eq!(agent.session_id.as_deref(), recorded, "raw field preserved");
            let rendered = agent.to_json().render();
            assert!(
                rendered.contains(&format!(r#""session_id":"{want}""#)),
                "{why}: {rendered}"
            );
            assert!(
                !rendered.contains(r#""session_id":null"#),
                "the digest never spells this field null: {rendered}"
            );
        }
    }

    /// The short session id is EIGHT CHARACTERS, not eight bytes.
    #[test]
    fn the_short_session_id_truncates_on_a_character_boundary() {
        let mut agent = AgentEntry {
            reference: "fake:lead".to_owned(),
            alias: "fake".to_owned(),
            name: "lead".to_owned(),
            session_id: Some(
                "\u{3b1}\u{3b1}\u{3b1}\u{3b1}\u{3b1}\u{3b1}\u{3b1}\u{3b1}\u{3b2}\u{3b2}".to_owned(),
            ),
            alive: None,
            observed: crate::harness_state::HarnessState::Unknown,
            state: None,
            done_progress: None,
            wait_progress: None,
            reason: None,
            own_work: None,
            model_drift: crate::model_drift::ModelDrift::Quiet,
            auto_reseat_open: false,
            block: None,
            observed_attention: None,
            unreachable: false,
            login: false,
            declaration: None,
            effort: None,
            ..AgentEntry::default()
        };
        let short = agent.display_session_id();
        assert_eq!(
            short.chars().count(),
            8,
            "eight CHARACTERS, not eight bytes"
        );
        assert_eq!(short.len(), 16, "those eight characters are sixteen bytes");
        assert!(
            !short.contains('\u{3b2}'),
            "the ninth character is dropped whole"
        );

        // A multibyte id shorter than the boundary is returned intact rather
        // than sliced at a byte index that is not a character boundary.
        agent.session_id = Some("\u{3b1}\u{3b2}".to_owned());
        assert_eq!(agent.display_session_id(), "\u{3b1}\u{3b2}");
    }

    use crate::attention::Reason;
    use crate::json;
    use crate::time::Timestamp;
    use std::collections::BTreeSet;

    /// The worked example from commands.md's `--json digest` block, rebuilt as
    /// the model.
    fn documented_example() -> Digest {
        let mut session = SessionEntry::new("my-feature", Status::Running);
        session.session_uuid = Some("5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92".to_owned());
        session.mode = Some("local".to_owned());
        session.origin = Some("/…".to_owned());
        session.work_dir = Some("/…".to_owned());
        session.goal = Some("ship the login flow".to_owned());
        session.goal_set_epoch = Some(1_779_990_000);
        session.branch = Some("feature/login".to_owned());
        session.last_active_epoch = Some(1_780_000_000);
        session.attention = Some(Reason::Blocked);
        session.agents = vec![AgentEntry {
            reference: "claude:lead".to_owned(),
            alias: "claude".to_owned(),
            name: "lead".to_owned(),
            session_id: Some("e795c9e9".to_owned()),
            alive: Some(true),
            observed: crate::harness_state::HarnessState::Idle,
            state: Some("blocked".to_owned()),
            done_progress: None,
            wait_progress: None,
            reason: Some(Reason::Blocked),
            own_work: None,
            model_drift: crate::model_drift::ModelDrift::Quiet,
            auto_reseat_open: false,
            block: None,
            observed_attention: None,
            unreachable: false,
            login: false,
            declaration: None,
            effort: None,
            ..Default::default()
        }];
        Digest::new(
            Timestamp::parse("2026-05-29T14:00:00Z").expect("the documented stamp"),
            vec![session],
            true,
        )
    }

    #[test]
    fn sc_509_renders_the_documented_example_field_for_field() {
        // Member set and values, read off commands.md's worked example.
        let rendered = documented_example().render();
        let expected = concat!(
            r#"{"schema_version":2,"generated_at":"2026-05-29T14:00:00Z","sessions":[{"#,
            r#""name":"my-feature","status":"running","#,
            r#""uuid":"5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92","#,
            r#""mode":"local","origin":"/…","work_dir":"/…","#,
            r#""goal":"ship the login flow","goal_set_epoch":1779990000,"#,
            r#""branch":"feature/login","last_active_epoch":1780000000,"#,
            r#""needs_attention":true,"attention":"blocked","attention_rank":3,"#,
            r#""agents":[{"ref":"claude:lead","alias":"claude","name":"lead","slot":null,"pane":null,"#,
            r#""session_id":"e795c9e9","alive":true,"observed":"idle","state":"blocked","reason":"blocked","#,
            r#""client":"unknown","account":null,"runtime":{"model":"unknown","effort":"unknown"},"conversation":null,"background_task":false}],"#,
            r#""coverage":{"joined_live_seats":0,"live_seats":1,"unknown_seats":0}"#,
            r#"}],"inventory_complete":true}"#
        );
        let actual = json::parse(&rendered).expect("the digest is json");
        let expected = json::parse(expected).expect("the documented bag is json");
        assert!(
            actual.same_members(&expected),
            "documented members and values, any order: {rendered}"
        );
    }

    #[test]
    fn the_status_list_holds_every_variant_exactly_once() {
        // The compiler cannot check an array literal for completeness — it can
        // check a `match`.
        let entry = |status: Status| match status {
            Status::Running => Status::ALL[0],
            Status::Unknown => Status::ALL[1],
            Status::Stopped => Status::ALL[2],
        };
        for status in Status::ALL {
            assert_eq!(entry(status), status, "ALL disagrees about {status:?}");
        }
        let mut spellings: Vec<&str> = Status::ALL.iter().map(|s| s.as_str()).collect();
        spellings.sort_unstable();
        spellings.dedup();
        assert_eq!(
            spellings.len(),
            Status::ALL.len(),
            "a status is listed twice, so some variant is missing"
        );
    }

    #[test]
    fn every_status_has_its_own_spelling() {
        assert_eq!(
            Status::ALL.map(Status::as_str),
            ["running", "unknown", "stopped"]
        );
    }

    #[test]
    fn sc_509_the_document_is_one_object_carrying_the_version() {
        let value = json::parse(&documented_example().render()).expect("the digest is json");
        assert_eq!(
            value.get("schema_version"),
            Some(&json::Value::Num(SCHEMA_VERSION))
        );
        assert!(value.get("generated_at").is_some());
        assert!(matches!(
            value.get("sessions"),
            Some(json::Value::Arr(sessions)) if sessions.len() == 1
        ));
    }

    #[test]
    fn sc_509_attention_rank_and_human_need_keep_their_distinct_meanings() {
        for reason in Reason::BY_SEVERITY {
            let mut session = SessionEntry::new("s", Status::Running);
            session.attention = Some(reason);
            session.agents = vec![AgentEntry {
                reason: Some(reason),
                ..AgentEntry::default()
            }];
            let value = session.to_json();
            assert_eq!(
                value.get("needs_attention"),
                Some(&json::Value::Bool(reason != Reason::Stale))
            );
            assert_eq!(value.get_str("attention"), Some(reason.as_str()));
            assert_eq!(
                value.get("attention_rank"),
                Some(&json::Value::Num(reason.rank()))
            );
        }
    }

    #[test]
    fn sc_017g_a_quiet_read_entry_renders_the_whole_triad() {
        // CHANGED by the 2026-08-24 precision.
        let value = SessionEntry::new("quiet", Status::Running).to_json();
        assert_eq!(
            value.get("needs_attention"),
            Some(&json::Value::Bool(false))
        );
        assert_eq!(
            value.get("attention"),
            Some(&json::Value::Null),
            "null, not absent — a read entry answers"
        );
        assert_eq!(
            value.get("attention_rank"),
            Some(&json::Value::Num(0)),
            "zero, not absent — frozen v1 renders 0 on all 193 of its quiet entries"
        );
        assert_eq!(value.get("agents"), Some(&json::Value::Arr(vec![])));
    }

    #[test]
    fn sc_506_a_degraded_entry_keeps_its_identity_and_closes_the_document() {
        // "one bad session degrades its own entry; the document always closes,
        // never truncates."
        let digest = Digest::new(
            Timestamp::from_epoch(0),
            vec![
                SessionEntry::new("good-one", Status::Running),
                SessionEntry::degraded("unreadable", Status::Running),
                SessionEntry::new("good-two", Status::Stopped),
            ],
            true,
        );
        let rendered = digest.render();
        let value = json::parse(&rendered).expect("a complete, parseable document");
        let Some(json::Value::Arr(sessions)) = value.get("sessions") else {
            panic!("sessions must be an array");
        };
        assert_eq!(
            sessions.len(),
            3,
            "the bad session degrades, it does not vanish"
        );
        assert_eq!(sessions[1].get_str("name"), Some("unreadable"));
        assert_eq!(sessions[1].get_str("status"), Some("running"));
        assert_eq!(
            sessions[2].get_str("name"),
            Some("good-two"),
            "and nothing after it is lost"
        );
        assert!(rendered.ends_with('}'), "the document closes");
    }

    #[test]
    fn sc_509b_loss_is_visible_and_sparsity_is_not() {
        // The seats' reversal: a machine digest that hides loss lies by
        // omission.
        let damaged = SessionEntry::degraded("x", Status::Stopped).to_json();
        let expected = json::Value::obj([
            ("name", json::Value::str("x")),
            ("status", json::Value::str("stopped")),
            // Identity survives a damaged record as the word, not as an absent member.
            ("uuid", json::Value::str("unknown")),
            ("needs_attention", json::Value::Bool(false)),
            ("agents", json::Value::Arr(vec![])),
            ("degraded", json::Value::Bool(true)),
            (
                "coverage",
                json::Value::obj([
                    ("joined_live_seats", json::Value::Num(0)),
                    ("live_seats", json::Value::Num(0)),
                    ("unknown_seats", json::Value::Num(0)),
                ]),
            ),
        ]);
        assert!(
            damaged.same_members(&expected),
            "identity survives, the loss is stated, nothing is fabricated: {damaged}"
        );

        let sparse = SessionEntry::new("x", Status::Stopped).to_json();
        assert_eq!(sparse.get("degraded"), None, "a normal entry omits the key");
        assert_ne!(damaged, sparse);
    }

    #[test]
    fn sc_509b_is_additive_so_a_degraded_entry_keeps_the_other_members() {
        let mut entry = SessionEntry::new("x", Status::Running);
        entry.degraded = true;
        let damaged = entry.to_json();
        let sparse = SessionEntry::new("x", Status::Running).to_json();
        let json::Value::Obj(damaged_fields) = &damaged else {
            panic!("an object");
        };
        let json::Value::Obj(sparse_fields) = &sparse else {
            panic!("an object");
        };
        let damaged_keys: BTreeSet<&str> = damaged_fields.iter().map(|(k, _)| k.as_str()).collect();
        let sparse_keys: BTreeSet<&str> = sparse_fields.iter().map(|(k, _)| k.as_str()).collect();

        // Aggregate flag has no authority to select another member's presence.
        assert!(
            BTreeSet::from(["name", "status"]).is_subset(&damaged_keys),
            "identity always survives: {damaged}"
        );
        assert!(
            damaged_keys.contains("degraded") && !sparse_keys.contains("degraded"),
            "the loss key is additive — present on the damaged entry, omitted on the normal one"
        );
        assert!(
            damaged_keys.contains("attention") && damaged_keys.contains("attention_rank"),
            "known quiet remains explicit despite unrelated aggregate loss: {damaged}"
        );
    }

    #[test]
    fn sc_509b_an_unproven_dead_is_not_exact_under_loss() {
        // A raw `Dead` has no source provenance here.
        let mut entry = SessionEntry::degraded("dead", Status::Running);
        entry.attention = Some(Reason::Dead);
        entry.agents = vec![AgentEntry {
            reason: Some(Reason::Dead),
            ..AgentEntry::default()
        }];
        let value = entry.to_json();
        assert_eq!(value.get("needs_attention"), Some(&json::Value::Bool(true)));
        assert_eq!(value.get("attention"), None);
        assert_eq!(value.get("attention_rank"), None);
    }

    #[test]
    fn sc_510d_text_in_the_digest_is_escaped_not_pasted() {
        // A goal is free text a human typed.
        let mut session = SessionEntry::new("s", Status::Running);
        session.goal = Some("ship \"it\"\nnow\ttoday\\".to_owned());
        let rendered = Digest::new(Timestamp::from_epoch(0), vec![session], true).render();
        assert!(
            rendered.contains(r#""goal":"ship \"it\"\nnow\ttoday\\""#),
            "{rendered}"
        );
        let value = json::parse(&rendered).expect("still one parseable document");
        let Some(json::Value::Arr(sessions)) = value.get("sessions") else {
            panic!("sessions must be an array");
        };
        assert_eq!(
            sessions[0].get_str("goal"),
            Some("ship \"it\"\nnow\ttoday\\"),
            "and the text survives the round trip"
        );
    }

    #[test]
    fn a_session_name_that_is_hostile_to_json_cannot_break_the_document() {
        // Session names are allowlisted elsewhere; the emitter does not rely on
        // that, because a name also arrives from a hand-edited meta file.
        let digest = Digest::new(
            Timestamp::from_epoch(0),
            vec![SessionEntry::new(
                "a\"},{\"name\":\"injected",
                Status::Running,
            )],
            true,
        );
        let value = json::parse(&digest.render()).expect("one document");
        let Some(json::Value::Arr(sessions)) = value.get("sessions") else {
            panic!("sessions must be an array");
        };
        assert_eq!(sessions.len(), 1, "no second session was smuggled in");
    }

    #[test]
    fn an_empty_digest_is_still_a_versioned_document() {
        let rendered = Digest::new(Timestamp::from_epoch(0), Vec::new(), true).render();
        let actual = json::parse(&rendered).expect("the empty digest is json");
        let expected = json::parse(concat!(
            r#"{"schema_version":2,"generated_at":"1970-01-01T00:00:00Z","sessions":[],"#,
            r#""inventory_complete":true}"#
        ))
        .expect("the expected bag is json");
        assert!(
            actual.same_members(&expected),
            "empty still carries version, stamp, sessions, completeness: {rendered}"
        );
    }

    #[test]
    fn sc_509_a_read_entry_renders_every_documented_session_member() {
        // Presence rule as a SET, not member by member.
        let value = SessionEntry::new("bare", Status::Running).to_json();
        let json::Value::Obj(fields) = &value else {
            panic!("an object")
        };
        let members: BTreeSet<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            members,
            BTreeSet::from([
                "name",
                "status",
                "uuid",
                "mode",
                "origin",
                "work_dir",
                "goal",
                "goal_set_epoch",
                "branch",
                "last_active_epoch",
                "needs_attention",
                "attention",
                "attention_rank",
                "agents",
                "coverage",
            ]),
            "every documented member of a READ entry is present: {value}"
        );
        // The uuid is the one member that says `unknown` rather than null or absent.
        assert_eq!(value.get_str("uuid"), Some("unknown"));
        let mut known = SessionEntry::new("known", Status::Stopped);
        known.session_uuid = Some("5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92".to_owned());
        assert_eq!(
            known.to_json().get_str("uuid"),
            Some("5b1c7a0e-2d4f-4c3a-9e8b-1f6d0a3b7c92")
        );
        // ...and each empty one carries its legitimate empty VALUE, never absence.
        for key in [
            "mode",
            "origin",
            "work_dir",
            "goal",
            "goal_set_epoch",
            "branch",
            "last_active_epoch",
            "attention",
        ] {
            assert_eq!(value.get(key), Some(&json::Value::Null), "{key} is null");
        }
        assert_eq!(value.get("attention_rank"), Some(&json::Value::Num(0)));
        assert_eq!(
            value.get("needs_attention"),
            Some(&json::Value::Bool(false))
        );
        assert_eq!(value.get("degraded"), None, "and loss is not claimed");
    }

    #[test]
    fn sc_509_an_agent_entry_renders_every_documented_member() {
        // An AgentEntry exists only because the roster was READ, so there is no
        // unreadable case here and no conditional: these members, always.
        let value = AgentEntry {
            reference: "claude:lead".to_owned(),
            alias: "claude".to_owned(),
            name: "lead".to_owned(),
            session_id: None,
            alive: None,
            observed: crate::harness_state::HarnessState::Unknown,
            state: None,
            done_progress: None,
            wait_progress: None,
            reason: None,
            own_work: None,
            model_drift: crate::model_drift::ModelDrift::Quiet,
            auto_reseat_open: false,
            block: None,
            observed_attention: None,
            unreachable: false,
            login: false,
            declaration: None,
            effort: None,
            ..AgentEntry::default()
        }
        .to_json();
        let json::Value::Obj(fields) = &value else {
            panic!("an object")
        };
        let members: BTreeSet<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            members,
            BTreeSet::from([
                "ref",
                "alias",
                "name",
                "slot",
                "pane",
                "session_id",
                "alive",
                "observed",
                "state",
                "reason",
                "client",
                "account",
                "runtime",
                "conversation",
                "background_task"
            ]),
            "every documented agent member is present: {value}"
        );
        // `session_id` is the ONE member here that is never null.
        assert_eq!(
            value.get("session_id"),
            Some(&json::Value::Str(ABSENT_SESSION_ID.to_owned())),
            "an absent session id is frozen's dash, never null: {value}"
        );
        // A seat whose slot or pane nobody proved says so: `null`, never a guess.
        for key in ["slot", "pane", "alive", "state", "reason"] {
            assert_eq!(value.get(key), Some(&json::Value::Null), "{key} is null");
        }
    }

    #[test]
    fn an_owed_seat_shows_its_state_its_age_and_its_way_back() {
        use crate::policy::{Age, Class, Verdict};
        let owed = |verdict, age, sent, recover: Option<&str>| StaleInstructions::Owed {
            verdict,
            age,
            sent,
            recover: recover.map(str::to_owned),
        };
        let stale = owed(Verdict::Stale, Age::Seen(1_860), true, Some("R"));
        assert_eq!(
            stale.atom(),
            " · instructions stale · for 31m · update sent, not proved adopted · recover: R"
        );
        assert_eq!(
            stale.brief_line("lead"),
            "  instructions stale: lead · for 31m · update sent, not proved adopted · recover: R"
        );
        assert_eq!(stale.told(), Some((Class::Stale, Some("R"))));
        let silent = owed(Verdict::NoChannel, Age::NoWatchdog, false, None);
        assert_eq!(
            silent.atom(),
            " · instructions unknown (no context channel) · age unknown (no watchdog)"
        );
        assert_eq!(silent.told(), None);
        let unproved = owed(Verdict::NotProved, Age::Seen(691_200), true, Some("R"));
        assert_eq!(unproved.atom(), " · instructions not proved");
        assert_eq!(
            unproved.brief_line("lead"),
            "  instructions not proved: lead · for >7d · update sent, not proved adopted · recover: R"
        );
        assert_eq!(unproved.told(), Some((Class::Unproved, Some("R"))));
        assert_eq!(StaleInstructions::Pointer.atom(), "");
        assert_eq!(
            StaleInstructions::Pointer.brief_line("scout"),
            "  spend policy by pointer, not verified: scout"
        );
        assert_eq!(StaleInstructions::Pointer.told(), None);
    }

    #[test]
    fn each_instructions_fact_names_the_running_version_and_its_recovery() {
        let v = crate::shape::VERSION;
        let recover = || "ae stop s; ae s --resume".to_owned();
        let stale = StaleInstructions::Stale { recover: recover() };
        assert_eq!(
            stale.atom(),
            format!(" · instructions stale since ae {v} · recover: ae stop s; ae s --resume")
        );
        assert_eq!(
            stale.brief_line("lead"),
            format!("  instructions stale since ae {v}: lead · recover: ae stop s; ae s --resume")
        );
        let unrecorded = StaleInstructions::Unrecorded { recover: recover() };
        assert_eq!(
            unrecorded.atom(),
            format!(
                " · instructions unverified (no launch fingerprint for ae {v}) · recover: ae stop s; ae s --resume"
            )
        );
        assert_eq!(
            unrecorded.brief_line("lead"),
            format!(
                "  instructions unverified (no launch fingerprint for ae {v}): lead · recover: ae stop s; ae s --resume"
            )
        );
        let unavailable = StaleInstructions::Unavailable {
            why: "no seat".to_owned(),
            recover: recover(),
        };
        assert_eq!(
            unavailable.atom(),
            " · instructions unverified: no seat · fix that first, then: ae stop s; ae s --resume"
        );
        assert_eq!(
            unavailable.brief_line("lead"),
            "  instructions unverified: lead: no seat · fix that first, then: ae stop s; ae s --resume"
        );
    }
}
