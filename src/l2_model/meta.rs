//! The session `meta` file, and nothing else.
//!
//! * `key=value`, split on the FIRST equals; values are single-line.
//! * `mode`, `origin`, `work_dir`, `goal` are meta keys.
//! * `agent.<slot>` carries `alias:name:provider-session-id`
//!   (the session id is optional) and
//!   `agent_bin.<slot>` the recorded binary.
//!
//! * every OTHER key is tolerated silently and never degrades.
//!   Unknown keys are the normal state of a real meta, so degrading on them
//!   would make the flag constant-true. They are still recorded as an
//!   [`Anomaly`], because seeing them costs nothing and a future tool may want
//!   them, and no list of them lives here to go stale.
//! * a malformed line, a malformed roster value or a DUPLICATE
//!   key is different: the reader could not take a value the writer meant to
//!   give. Those degrade, and a duplicated key INVALIDATES its field
//!   rather than publishing an occurrence, because precedence is still
//!   unclassified and picking one would be fabricating the answer.
//!
//! Two fields that look like meta keys and are not: `goal_set_epoch` is derived
//! from the latest goal EVENT and `branch` is a live tmux/git fact
//! . Neither is read here.
//!
//! The module is split by what a change can reach. `parse` holds the parser and
//! every pure reader, the whole hostile-input surface the `meta_parse` fuzz
//! target drives; it reads nothing but its arguments. `seat_target` proves a
//! seat directory through the strict-dir door before it is recorded or used.
//! `store` holds the guarded write path: every lock, journal append and
//! publication, and the replacement text those writers compute. This file keeps
//! the types, the constants and the three read doors, and re-exports every child
//! item, so each `crate::meta::` path is where it was.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(test)]
#[path = "meta/presetreseat_spec.rs"]
mod presetreseat_spec;

#[cfg(test)]
#[path = "meta/effort_reseat_spec.rs"]
mod effort_reseat_spec;

mod parse;
pub(crate) use parse::diagnosed;
mod seat_target;
mod store;

pub use parse::*;
pub use seat_target::*;
pub use store::*;

/// The file this module reads. The NAME is [`crate::store::META`] — one
/// spelling for the data file and the lock beside it, so neither can move
/// without the other.
pub use crate::store::META as FILE;

/// The roster key prefixes.
const ROSTER_PREFIX: &str = "agent.";
/// Two selector keys, matched literally where they are absorbed.
const SERVER_KEY: &str = "tmux_server";
const SERVER_KIND_KEY: &str = "tmux_server_kind";
const ROSTER_BIN_PREFIX: &str = "agent_bin.";
/// Identity schema v2 (alias-free): the seat's NAME, execution PROFILE,
/// harness conversation id and pinned config home live under named keys
/// instead of one `alias:name:sid` value.
const SEAT_PREFIX: &str = "seat.";
const PROFILE_PREFIX: &str = "profile.";
pub(crate) const COMPOSE_PREFIX: &str = "compose_word.";
pub(crate) const HELD_PREFIX: &str = "compose_held.";
/// The recorded client-override label (`client.<slot>`), written only when a
/// launch honored a `profile@client` selection. Absent means no override was
/// recorded — never a derived value.
const CLIENT_PREFIX: &str = "client.";
pub(crate) const HARNESS_SESSION_PREFIX: &str = "harness_session.";
/// The durable PREDECESSOR row: the harness conversation ids this seat has
/// ABANDONED, oldest first — both writers leave the id they replace here.
pub const HARNESS_SESSION_PRIOR_PREFIX: &str = "harness_session_prior.";
/// How many predecessor ids one predecessor row carries.
pub const PRIOR_MAX: usize = 4;
/// The longest a predecessor's tool tag may be.
///
/// A tag is a recorded `agent_bin` — a BASENAME, and every real one is under
/// ten bytes. The bound exists so a hand-edited row cannot make the grammar
/// spend a page on one element.
const PRIOR_TOOL_MAX: usize = 64;
/// What separates a predecessor's tool tag from its conversation id.
const PRIOR_TAG: char = ':';
const CONFIG_HOME_PREFIX: &str = "config_home.";
const CONFIG_HOME_BASE_PREFIX: &str = "config_home_base.";
/// A seat's durable working directory (`work_dir.<slot>`): the canonical
/// absolute path the seat starts in. Absence inherits the session `work_dir`;
/// a present row is trusted only when sole, UTF-8, absolute and control-free.
const SEAT_WORK_DIR_PREFIX: &str = "work_dir.";
/// The defects a seat-dir row can carry — the parenthesised detail in the ONE
/// refusal every operational consumer propagates verbatim.
const SEAT_WORK_DIR_EMPTY: &str = "empty value";
const SEAT_WORK_DIR_RELATIVE: &str = "not an absolute path";
const SEAT_WORK_DIR_CONTROL: &str = "control characters";
const SEAT_WORK_DIR_DUPLICATED: &str = "named more than once";
const SEAT_WORK_DIR_NO_VALUE: &str = "no value";
const SEAT_WORK_DIR_NON_UTF8: &str = "not UTF-8";
/// The observed-model pair, as `key<slot>` — the model a live seat actually
/// ran (`observed_model.`) and the profile's own model flag value at the time
/// it was observed (`observed_model_pin.`). The two rows are ONE identity:
/// written together, cleared together. A tool whose model ae cannot observe
/// writes neither.
pub const OBSERVED_MODEL_PREFIX: &str = "observed_model.";
pub const OBSERVED_MODEL_PIN_PREFIX: &str = "observed_model_pin.";
/// The effort the pane drew beside that model (`observed_effort.`) and the
/// profile's effort level then (`observed_effort_pin.`): with the model pair,
/// ONE identity of four rows. A record with neither is the legacy two-row
/// shape, which follows the model on the profile's own effort.
pub const OBSERVED_EFFORT_PREFIX: &str = "observed_effort.";
pub const OBSERVED_EFFORT_PIN_PREFIX: &str = "observed_effort_pin.";
/// What `_run` exec'd on the CURRENT tool start: the start
/// (`<slot>:<launch_id>:<tool pid>`), its model flag value and its effort level
/// (`-` for none). One identity, rewritten by every start; a pane still drawing
/// it proves no human choice.
pub const LAUNCHED_PREFIX: &str = "launched.";
pub const LAUNCHED_MODEL_PREFIX: &str = "launched_model.";
pub const LAUNCHED_EFFORT_PREFIX: &str = "launched_effort.";
/// What the current tool start measured of its harness (`version.<slot>`): a
/// release or `unknown <why>` ([`crate::toolversion::Seen`]). ONE row, written
/// by `_run` under `[workspace] version_probe = on`, rewritten by every start,
/// cleared by a reseat, and read by [`tool_version`] alone.
pub const VERSION_PREFIX: &str = "version.";
/// The tool start that measured `version.<slot>`, as
/// `<slot>:<launch_id>:<tool pid>:<start identity>`: written in the SAME guarded
/// rewrite as the release and cleared with it, and only when the question ran
/// in the exec's own environment. Read with the release by [`version_proof`]
/// alone; a start with no such row proves no release.
pub const VERSION_START_PREFIX: &str = "version_start.";
/// What the orchestrator main codex seat's start pinned for a busy steer,
/// written in the SAME guarded rewrite as the release and cleared with it:
/// `steer_start.<slot>` = `<release> <slot>:<launch_id>:<tool pid>:<start
/// identity>` when both launch pins went in, else `steer_off.<slot>` = the
/// first reason that held (`version`, `directory`, `config`, `keymap`,
/// `title`) with `steer_off_start.<slot>` = the start that recorded it, spelled
/// as in `steer_start` and left out when the start could not be named. Never
/// both; a start that is no such seat writes none.
pub const STEER_START_PREFIX: &str = "steer_start.";
pub const STEER_OFF_PREFIX: &str = "steer_off.";
/// `steer_check.<slot>` = [`STEER_CHECK`], beside `steer_start.<slot>`: which
/// config checks the start passed. A pane outlives an upgrade of ae, so a start
/// an older ae recorded proves only the checks that ae had.
pub const STEER_CHECK_PREFIX: &str = "steer_check.";
/// The checks a start passes now. Raise it with every check that is added:
/// `2` judges the queue key too; a start without the row passed the first set.
pub const STEER_CHECK: &str = "2";
pub const STEER_OFF_START_PREFIX: &str = "steer_off_start.";

/// Every row of a start's busy-steer record. A bare claim of one counts for its
/// readers, so a writer takes the claims back by the same raw key.
pub(crate) const STEER_FAMILY: [&str; 4] = [
    STEER_START_PREFIX,
    STEER_CHECK_PREFIX,
    STEER_OFF_PREFIX,
    STEER_OFF_START_PREFIX,
];

/// The one busy-steer row a start writes ([`STEER_START_PREFIX`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SteerRow<'a> {
    /// `steer_start.<slot>`: `<release> <slot>:<launch_id>:<pid>:<identity>`,
    /// and `steer_check.<slot>`.
    Start(&'a str),
    /// `steer_off.<slot>`: the reason word, and `steer_off_start.<slot>`.
    Off(&'a str, Option<&'a str>),
}
/// Both families, the observed pair's own two rows first.
const OBSERVED_FAMILY: [&str; 7] = [
    OBSERVED_MODEL_PREFIX,
    OBSERVED_MODEL_PIN_PREFIX,
    OBSERVED_EFFORT_PREFIX,
    OBSERVED_EFFORT_PIN_PREFIX,
    LAUNCHED_PREFIX,
    LAUNCHED_MODEL_PREFIX,
    LAUNCHED_EFFORT_PREFIX,
];
/// `schema=<n>` — the identity schema the writer used.
const SCHEMA_KEY: &str = "schema";
/// The VERSION of the core a session is pinned to, and the shape its meta is
/// written in. Both are READ rather than tolerated: `ae list` marks a session
/// left behind by an upgrade, and it can only do that if it knows these two.
///
/// The version, never the `ae_core` PATH. A path comparison looked equivalent
/// and was not: the installer records `$HOME/.ae/versions/…` as written, while
/// `resolved_exe` canonicalizes, so on macOS every session read as behind
/// because `/tmp` and `/private/tmp` are the same directory spelled twice.
const CORE_KEY: &str = "ae_core_version";
/// Session lifecycle epochs, written by the launch metadata owner.
const CREATED_KEY: &str = "created";
const STARTED_KEY: &str = "started";
/// A resume's own start before its record names one, dropped by that record's rebuild.
pub(crate) const ATTEMPTED_KEY: &str = "attempted";
/// Written once by a resuming launch, after its last launch turn ended, and
/// dropped by the next launch's rebuild: a resume whose deliveries are over.
pub(crate) const LAUNCH_SETTLED_KEY: &str = "launch_settled";
const LAUNCH_TIME_PREFIX: &str = "launch_time.";
const LAUNCH_ID_PREFIX: &str = "launch_id.";
/// `context.<slot>` — the context version a start handed that seat.
const CONTEXT_PREFIX: &str = "context.";

/// A seat's `context.<slot>` row as [`Meta::context_stamp`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextStamp {
    /// The seat has no such row, or is no roster slot.
    Absent,
    /// The one row is a positive number: the context version of the start.
    Valid(u32),
    /// The row is repeated, empty, zero, not a plain number or past `u32`.
    Invalid,
}

/// One agent, as the roster records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterEntry {
    /// `main` / `worker.<n>` / `spawned.<n>` — the key's suffix.
    pub slot: String,
    /// The agent's NAME — its identity.
    pub name: String,
    /// The execution profile (`profile.<slot>`).
    pub profile: Option<String>,
    /// The recorded client override (`client.<slot>`): which `[clients]` label
    /// a launch selection pinned this seat to, if any.
    pub client: RecordedClient,
    /// The harness's own conversation id (`harness_session.<slot>`), where the
    /// roster carries one.
    pub harness_session: Option<String>,
    /// `config_home.<slot>` — the conversation store pinned at first start.
    pub config_home: RecordedConfigHome,
    /// `config_home_base.<slot>` — the effective `HOME` that selected an
    /// implicit config home.
    pub config_home_base: RecordedConfigHomeBase,
    /// `agent_bin.<slot>` — the recorded binary, where the meta carries one.
    pub binary: Option<String>,
    /// `work_dir.<slot>` — the seat's durable working directory.
    pub work_dir: RecordedWorkDir,
}

/// A codex seat's service tier (`tier.<slot>`): the owner's per-seat choice
/// between codex Fast mode and the standard tier. ONE row, written by a roster
/// launch, a spawn or a reseat that named it, kept by every other move, and
/// read by [`raw_seat_tier`] alone. Absence is no choice at all: the launch
/// adds no tier word and codex keeps its own configured tier.
pub const TIER_PREFIX: &str = "tier.";

/// Launch form of a spawned Claude or Codex seat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Slim {
    /// Keep project instructions. Codex also keeps global account instructions.
    On,
    /// Also exclude project instructions.
    Bare,
}

impl Slim {
    /// The spelling shared by the record and the roster.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Bare => "bare",
        }
    }
}

/// A complete slim claim. Only identifiers travel with a worker, never tool definitions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlimSeat {
    /// Instruction policy.
    pub form: Slim,
    /// Servers in request order.
    pub mcp: Vec<String>,
    /// Skills in request order.
    pub skill: Vec<String>,
}

impl SlimSeat {
    /// Check spawn options and stored names against one grammar.
    pub(crate) fn new(form: Slim, names: &[(&str, &str)]) -> Result<Self, String> {
        let mut mcp = Vec::new();
        let mut skill = Vec::new();
        let mut bytes = form.word().len();
        for &(kind, name) in names {
            let set = match kind {
                "mcp" => &mut mcp,
                "skill" => &mut skill,
                _ => return Err("unknown slim option".into()),
            };
            bytes += kind.len() + name.len() + 2;
            if bytes > 256 {
                return Err(
                    "Error: --mcp and --skill must fit in a 256-byte slim row value.".into(),
                );
            }
            if name == "none" || !crate::compose::distinct_name(name, set) {
                return Err(format!(
                    "Error: --{kind} requires distinct names of 1–64 letters, digits, _ or -, starting with a letter or digit. The name none is reserved."
                ));
            }
            set.push(name);
        }
        Ok(Self {
            form,
            mcp: mcp.into_iter().map(str::to_owned).collect(),
            skill: skill.into_iter().map(str::to_owned).collect(),
        })
    }

    pub(super) fn parse_row(word: &str) -> Option<Self> {
        if word.len() > 256 {
            return None;
        }
        let mut fields = word.split('+');
        let form = match fields.next()? {
            "on" => Slim::On,
            "bare" => Slim::Bare,
            _ => return None,
        };
        let names = fields
            .map(|part| part.split_once('='))
            .collect::<Option<Vec<_>>>()?;
        let seat = Self::new(form, &names).ok()?;
        (seat.word() == word).then_some(seat)
    }

    /// The canonical spelling keeps the order within each category.
    #[must_use]
    pub fn word(&self) -> String {
        use std::fmt::Write as _;
        let mut word = self.form.word().to_owned();
        for (kind, names) in [("mcp", &self.mcp), ("skill", &self.skill)] {
            for name in names {
                let _ = write!(word, "+{kind}={name}");
            }
        }
        word
    }
}

/// The two values a `tier.<slot>` row may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Codex Fast mode: `-c service_tier=priority`.
    Fast,
    /// An explicit standard tier: `-c service_tier=default`, which overrides a
    /// Fast tier that codex's own config would otherwise select.
    Standard,
}

impl Tier {
    /// The row value and the word `ae list` shows.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Standard => "standard",
        }
    }

    /// The row value as written, exactly.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fast" => Some(Self::Fast),
            "standard" => Some(Self::Standard),
            _ => None,
        }
    }
}

/// What a seat's optional `work_dir.<slot>` row says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RecordedWorkDir {
    /// No row recorded: the seat inherits the session `work_dir`.
    #[default]
    Missing,
    /// A sole canonical absolute path, control-free.
    Path(PathBuf),
    /// A present row no value may be trusted from, with the defect the
    /// evidence named — the detail [`resolve_seat_dir`]'s refusal carries.
    Invalid(&'static str),
}

/// What a seat's optional `config_home.<slot>` row says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RecordedConfigHome {
    /// Legacy meta: no row has been recorded yet.
    #[default]
    Missing,
    /// A canonical absolute config-home selected by the tool-specific variable.
    Path(PathBuf),
    /// A canonical absolute config-home derived from an unset variable and HOME.
    Implicit(PathBuf),
    /// The first-start environment exposed no effective config home.
    Absent,
    /// The first-start environment could not be resolved safely.
    Unknown,
    /// A malformed or duplicated row: no value may be trusted.
    Invalid,
}

/// What a seat's optional `config_home_base.<slot>` row says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RecordedConfigHomeBase {
    /// No base belongs to a legacy or explicit config-home row.
    #[default]
    Missing,
    /// The canonical effective `HOME` that selected an implicit store.
    Path(PathBuf),
    /// A malformed, duplicated, or inconsistent base row.
    Invalid,
}

/// What a seat's optional `client.<slot>` row says.
///
/// This row selects an ACCOUNT, so it follows [`RecordedConfigHome`], never
/// `profile`: an empty, duplicated or malformed row is [`Self::Invalid`] and
/// fails closed, never collapsing to [`Self::Missing`]. A silent fallback
/// would launch against the wrong store.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum RecordedClient {
    /// No row was recorded — no override was honored for this seat.
    #[default]
    Missing,
    /// Exactly one well-formed row naming a client label.
    Label(String),
    /// An empty, duplicated or malformed row: no value may be trusted.
    Invalid,
}

/// The profile left by a move, including a recorded client override. The
/// immediate outcome and the continuation must name the same chain root.
pub(crate) fn left_ref(profile: &str, client: &RecordedClient) -> String {
    if profile.contains(':') {
        return profile.to_owned();
    }
    match client {
        RecordedClient::Label(label) => format!("{profile}@{label}"),
        RecordedClient::Missing | RecordedClient::Invalid => profile.to_owned(),
    }
}

impl RosterEntry {
    /// The DISPLAY ref this agent is known by in the ledger and on panes.
    #[must_use]
    pub fn reference(&self) -> String {
        self.name.clone()
    }
}

/// The two spellings a positive server selector normalizes to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Selector {
    /// `positive(name:<nonempty>)`.
    Name(String),
    /// `positive(socket:<absolute-path>)`.
    Socket(PathBuf),
}

/// What a durable record says about its tmux server — typed knowledge
/// fact, normalized from both recorded forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerSelector {
    /// A positive, unambiguous selector.
    Positive(Selector),
    /// No selector was recorded.
    Missing,
    /// Recorded, but it does not identify one server.
    Ambiguous,
}

impl ServerSelector {
    /// The selector this record entitles ae to query, if any.
    #[must_use]
    pub const fn entitles(&self) -> Option<&Selector> {
        match self {
            Self::Positive(selector) => Some(selector),
            Self::Missing | Self::Ambiguous => None,
        }
    }
}

/// Something in the meta this reader is not authorised to interpret.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingRow {
    slot: String,
    value: String,
    key: String,
    line: usize,
    /// A later duplicate of this metadata key was met, so its VALUE is
    /// invalidated.
    duplicated: bool,
    /// False only for a bare row (no `=`): present but valueless. The key
    /// alone cannot say so — keyed rows arrive already split.
    has_value: bool,
}

/// How often a slot has been claimed by a `seat.<slot>` KEY: a second claim —
/// keyed or bare — is a seat in doubt.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SlotClaim {
    slot: String,
    claims: usize,
}

/// Everything the reader SAW in a meta and could not take at face value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Anomaly {
    /// UNCLASSIFIED — a key outside the context and roster sets.
    UnknownKey {
        /// The key as written.
        key: String,
        /// 1-based line number.
        line: usize,
    },
    /// UNCLASSIFIED — a line with no `=` at all.
    MalformedLine {
        /// 1-based line number.
        line: usize,
    },
    /// UNCLASSIFIED — a key that appears more than once.
    DuplicateKey {
        /// The key as written.
        key: String,
        /// 1-based line number of the repeat.
        line: usize,
    },
    /// A roster value that is not `alias:name[:session-id]`, or an
    /// identity-v2 `seat.<slot>` with an empty name.
    MalformedRosterEntry {
        /// The key as written.
        key: String,
        /// 1-based line number.
        line: usize,
    },
    /// The v1 roster row `agent.<slot>`, which this ae does not read
    /// into a seat.
    LegacyRoster {
        /// The slot as written.
        slot: String,
        /// 1-based line number.
        line: usize,
    },
    /// Identity v2 — one NAME carried by more than one seat.
    DuplicateName {
        /// The name as written.
        name: String,
        /// 1-based line number of the row that revealed the collision.
        line: usize,
    },
    /// The config-home mode and its optional effective-HOME base disagree.
    InconsistentConfigHome {
        /// The affected seat slot.
        slot: String,
    },
}

impl fmt::Display for Anomaly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKey { key, line } => write!(f, "unknown meta key {key} at line {line}"),
            Self::MalformedLine { line } => write!(f, "malformed meta line {line}"),
            Self::DuplicateKey { key, line } => {
                write!(f, "duplicate meta key {key} at line {line}")
            }
            Self::MalformedRosterEntry { key, line } => {
                write!(f, "malformed roster entry {key} at line {line}")
            }
            Self::LegacyRoster { slot, line } => {
                write!(
                    f,
                    "slot {slot} carries the retired v1 roster agent.{slot} (line {line}): \
                     this session is not served by this ae"
                )
            }
            Self::DuplicateName { name, line } => {
                write!(
                    f,
                    "roster name {name} is claimed by more than one seat (line {line})"
                )
            }
            Self::InconsistentConfigHome { slot } => write!(
                f,
                "inconsistent config_home.{slot}/config_home_base.{slot} metadata"
            ),
        }
    }
}

/// A parsed session `meta`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Meta {
    mode: Option<String>,
    origin: Option<String>,
    work_dir: Option<String>,
    goal: Option<String>,
    /// The raw `layout=` value the session was created with.
    layout: Option<String>,
    session_id: Option<String>,
    /// Whether the raw UUID reader used by a relay's bound target agrees.
    raw_session_id_proved: bool,
    /// The byte-exact orchestrator role claim and its sole local overlay.
    role: MetaAgentRole,
    seat_overlay: Option<PathBuf>,
    /// The executable version recorded when ae created the session.
    ae_version: Option<String>,
    /// The version of the core binary this session's helpers are pinned to.
    ae_core: Option<String>,
    /// First successful publication time; absent on legacy sessions.
    created: Option<String>,
    /// Most recent successful launch/resume time; absent on legacy sessions.
    started: Option<String>,
    attempted: Option<String>,
    launch_settled: Option<String>,
    /// Per-seat legacy launch times, retained for the started fallback.
    launch_times: Vec<(String, String)>,
    launch_ids: Vec<(String, String)>,
    /// `context.<slot>` rows, RAW; a repeated key leaves an empty value, which
    /// [`Meta::context_stamp`] reads as invalid.
    context_stamps: Vec<(String, String)>,
    /// `observed_model.<slot>` rows, kept RAW until the accessor validates.
    observed_models: Vec<(String, String)>,
    /// `observed_model_pin.<slot>` rows, same rule.
    observed_model_pins: Vec<(String, String)>,
    /// Every row of the observed and launch-baseline families, duplicates
    /// included, for [`observed_pair`] and [`launched`] to judge.
    observed_raw: String,
    /// Every `version.<slot>` row, duplicates included, for [`tool_version`].
    version_raw: String,
    /// Every `tier.<slot>` row, duplicates included, for [`raw_seat_tier`].
    tier_raw: String,
    /// The raw claims survive even if duplicated or damaged.
    slim_raw: String,
    /// `harness_session_prior.<slot>` rows, kept RAW until the accessor splits
    /// them; the family is this parser's own, so it never doubts the roster.
    harness_session_priors: Vec<(String, String)>,
    /// The raw `meta_version=` value — the shape this document is written in.
    declared_version: Option<String>,
    roster: Vec<RosterEntry>,
    /// `agent_bin.<slot>` values whose `agent.<slot>` / `seat.<slot>` has not
    /// been read yet.
    pending_binaries: Vec<(String, String)>,
    /// Identity v2 metadata rows (`profile.<slot>`, `harness_session.<slot>`)
    /// read before their `seat.<slot>` — same rule as the binaries.
    pending_profiles: Vec<PendingRow>,
    pending_harness: Vec<PendingRow>,
    pending_config_homes: Vec<PendingRow>,
    pending_config_home_bases: Vec<PendingRow>,
    pending_clients: Vec<PendingRow>,
    pending_work_dirs: Vec<PendingRow>,
    /// Every `seat.<slot>` KEY met so far — `=` or not, valid or not, first or
    /// repeated.
    claims: Vec<SlotClaim>,
    /// v2 names already found on more than one seat: no later seat may take them.
    doubtful_names: Vec<String>,
    /// The raw `schema=` value, where the writer recorded one.
    schema: Option<String>,
    /// The raw pinned idle reminder cadence, kept until the accessor parses it.
    idle_nudge_secs: Option<String>,
    done_confirmations: Option<String>,
    /// Two selector keys, kept RAW.
    server_value: Option<String>,
    server_kind: Option<String>,
    /// Whether either selector key appeared more than once.
    server_duplicated: bool,
    /// Every `effort.<slot>` line, kept RAW for [`crate::effort::stored`]: the
    /// family is that reader's own, so it never doubts the roster.
    effort_rows: Vec<String>,
    anomalies: Vec<Anomaly>,
}

impl Meta {
    /// Read and parse the `meta` inside the session directory at `dir`.
    ///
    /// # Errors
    ///
    /// Returns the underlying [`io::Error`] — an absent meta included.
    /// That absence DEGRADES the session, in deliberate
    /// contrast with quiet treatment of an absent event log: a fresh
    /// session has no events yet, but a session with no meta has lost its
    /// context and its whole roster at once.
    pub fn read(dir: &Path) -> io::Result<Self> {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the meta read itself — see clippy.toml"
        )]
        let text = fs::read_to_string(crate::store::open(dir).meta_path())?;
        Ok(Self::parse(&text))
    }
}

/// Which v2 metadata row a key carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Metadata {
    Profile,
    HarnessSession,
    ConfigHome,
    ConfigHomeBase,
    Client,
    WorkDir,
}

/// Whether a seat's working directory was recorded or inherited — the fact
/// the context render needs, since an explicit path textually equal to the
/// session default still omits `TREE_LOCAL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeatProvenance {
    /// No row recorded: the session directory, inherited.
    Inherited,
    /// A `work_dir.<slot>` row named this place.
    Explicit,
}

/// A seat's working directory as a checked place, not a spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatTarget {
    /// The canonical directory, proven by the strict door.
    pub canonical: PathBuf,
    /// Recorded or inherited — provenance, never value comparison, decides
    /// the context a seat is told it sits in.
    pub provenance: SeatProvenance,
}

/// The meta file's raw bytes — the read behind a single-key lookup, which
/// scans the file rather than parsing it.
///
/// # Errors
///
/// The underlying [`io::Error`]; an absent meta is `NotFound`.
pub fn read_bytes(dir: &Path) -> io::Result<Vec<u8>> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the raw meta read behind a helper's own-key lookup — see clippy.toml"
    )]
    let bytes = fs::read(crate::store::open(dir).meta_path());
    bytes
}

/// The `session_id` row of the meta in `dir`: exactly one canonical claim,
/// or empty. Two rows are unknown identity, never the first row. THE reader of
/// a session's stable id, for a rename's own proofs and for every routing key
/// a request pins.
#[must_use]
pub(crate) fn session_id_in(dir: &Path) -> String {
    read_bytes(dir)
        .map(|bytes| session_id_of(&bytes))
        .unwrap_or_default()
}

/// [`session_id_in`] for meta bytes already read.
pub(crate) fn session_id_of(meta: &[u8]) -> String {
    sole_value(meta, "session_id")
        .and_then(|row| std::str::from_utf8(row).ok())
        .map(crate::archive::canonical_uuid)
        .unwrap_or_default()
}

/// One predecessor element, split into the tool that OWNS the conversation and
/// the conversation itself.
///
/// The tag is what makes a predecessor readable across a reseat: a seat that
/// moved from codex to claude records ids from BOTH stores, and a reader that
/// looked every one of them up in the current tool's store would either miss a
/// conversation or name a file belonging to nobody. `tool` is `None` for a
/// LEGACY element written before tags existed; the rule for that one is the
/// chain's, and it is the tool of the slot AT READ TIME.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prior<'a> {
    /// The recorded `agent_bin` this conversation belongs to, where the element
    /// carries one.
    pub tool: Option<&'a str>,
    /// The conversation id — a lowercase UUID, or an `OpenCode` `ses_` id under
    /// the exact tag `opencode`.
    pub id: &'a str,
}

/// Everything ONE seat's move to another profile writes, every value resolved
/// by the caller before the meta is opened.
pub(crate) struct SeatMove<'a> {
    /// The `[profiles]` name the seat moves to.
    pub profile: &'a str,
    /// The binary that profile lexes to — the seat's new identity.
    pub binary: &'a str,
    /// The token that guards this seat's observed-model writes from now on.
    pub launch_id: &'a str,
    /// What happens to the conversation the seat was holding.
    pub conversation: Conversation<'a>,
    /// A guarded automatic move whose retained conversation needs a watchdog turn.
    pub orchestrator_continuation: bool,
    /// The approved `profile@client` pair this move lands on, with the account
    /// its gate-judged command selects; `None` is a bare move.
    pub pair: Option<PairIdentity<'a>>,
    /// The `tier.<slot>` the move's `--fast` or `--no-fast` chose. `None`
    /// leaves the row as it is: every other move, automatic ones included,
    /// keeps the owner's tier choice.
    pub tier: Option<Tier>,
}

/// The identity a `profile@client` move publishes beside the bare profile:
/// the client label and the account it selects, ONE value, because a client
/// recorded without its account is the window a later reader would resolve to
/// another store.
pub(crate) struct PairIdentity<'a> {
    /// `client.<slot>` — a `[clients]` label of the session's global config.
    pub client: &'a str,
    /// `config_home.<slot>`, in [`RecordedConfigHome::record_value`]'s grammar.
    pub config_home: &'a str,
    /// `config_home_base.<slot>` — the canonical effective `HOME` an IMPLICIT
    /// store was selected against, and `None` for an explicit one.
    pub config_home_base: Option<&'a str>,
}

/// What a seat move does with the conversation the seat was holding — ONE
/// value, because the two arms differ in three rows at once and a caller that
/// could spell half of each would publish a seat whose records contradict
/// themselves.
pub(crate) enum Conversation<'a> {
    /// The successor opens a NEW conversation and the old one is ABANDONED: it
    /// becomes a predecessor, tagged with the tool that owns its store, and the
    /// seat's store rows go with it — they belong to the account that is
    /// leaving, and `_run` records the successor's own at its first start.
    Fresh {
        /// A fresh UUID where the tool takes one at launch, `pending` where its
        /// id can only be captured afterwards.
        id: &'a str,
        /// The floor every store scan for that new conversation starts at.
        capture_floor: i64,
    },
    /// The conversation TRAVELLED: its files were copied into another account
    /// of the SAME tool, so the id stays, the capture floor it was born under
    /// stays, and nothing is abandoned — there is no predecessor, because the
    /// seat still holds the conversation the row names.
    ///
    /// The store rows are REWRITTEN rather than removed, in this same
    /// replacement: a published conversation whose account no row names is the
    /// window that would let a later reader look in the home the seat just
    /// left.
    Carried {
        /// `config_home.<slot>` — the target account, in
        /// [`RecordedConfigHome::record_value`]'s grammar.
        config_home: &'a str,
        /// `config_home_base.<slot>` — the canonical effective `HOME` an
        /// IMPLICIT store was selected against, and `None` for an explicit one.
        config_home_base: Option<&'a str>,
    },
    /// The conversation STAYS: the same tool in the same account resumes it
    /// on another model or effort, so the id, its capture floor, the store
    /// rows and the predecessor list are all left exactly as they are.
    Kept,
    /// A person named ANOTHER conversation, related or not: the seat holds that
    /// one, and the one it held becomes a predecessor.
    Chosen {
        id: &'a str,
        /// `config_home.<slot>` and its base, as [`Conversation::Carried`] writes them.
        store: (&'a str, Option<&'a str>),
    },
}

const RESEAT_CONTINUATION: &str = "reseat_continuation.main";

/// The launch-bound origin of a continuation: `requested:<launch>` when the
/// move that started `<launch>` was the orchestrator's own request. Written
/// and cleared in the same publication as [`RESEAT_CONTINUATION`].
const RESEAT_ORIGIN: &str = "reseat_origin.main";

/// The conversation that an automatic move retained.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContinuationFate {
    /// Copied to another account.
    Carried,
    /// Resumed in the same account.
    Kept,
}

impl ContinuationFate {
    const fn word(self) -> &'static str {
        match self {
            Self::Carried => "carried",
            Self::Kept => "kept",
        }
    }
}

/// Whether the watchdog has taken the right to attempt the turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContinuationPhase {
    /// No outstanding attempt. The first eligible cycle may claim the turn.
    Owed,
    /// An attempt may have reached the seat. Only a proven pre-paste refusal reopens it.
    Claimed,
}

impl ContinuationPhase {
    const fn word(self) -> &'static str {
        match self {
            Self::Owed => "owed",
            Self::Claimed => "claimed",
        }
    }
}

/// The outstanding turn of one automatic orchestrator reseat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReseatContinuation {
    /// Exact token of the launch that received the retained conversation.
    pub launch: String,
    /// How the conversation reached that launch.
    pub fate: ContinuationFate,
    /// Delivery state within that launch.
    pub phase: ContinuationPhase,
}

/// The profile left, the stores and the conversation carried. Only a carried
/// continuation with these facts can authorize a late account answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContinuationCopy {
    pub(crate) left: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) conversation: String,
}

#[derive(Clone, Copy)]
pub(crate) enum ContinuationStep {
    Claim,
    Reopen,
    Confirm,
}

/// What raw session metadata says about the privileged orchestrator role.
///
/// This is deliberately byte-exact. `meta_agent=true\r` is not the authority
/// token, and a bare, empty, false, malformed or repeated claim is damage
/// rather than an ordinary session with no claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetaAgentRole {
    /// No `meta_agent` claim exists.
    #[default]
    Absent,
    /// Exactly one byte-exact `meta_agent=true` record exists.
    Role,
    /// A claim exists but does not state that one value unambiguously.
    Damaged,
}

/// The seat's local-overlay config, relative to ae's state home.
pub(crate) const SEAT_CONFIG_FILE: &str = "orchestrator.config";

/// Why a [`rewrite`] did not complete — and, crucially, WHAT IS KNOWN about
/// the meta afterwards.
#[derive(Debug)]
pub enum RewriteError {
    /// Nothing visible changed: the lock, the read, the temp write, its sync,
    /// or the rename failed.
    NotWritten(io::Error),
    /// The rename returned — the new meta IS visible — but the directory entry
    /// could not be synced, so whether it survives a crash is unknown.
    Unknown(io::Error),
}

impl RewriteError {
    /// The underlying cause.
    #[must_use]
    pub const fn cause(&self) -> &io::Error {
        match self {
            Self::NotWritten(why) | Self::Unknown(why) => why,
        }
    }
}

/// The orchestrator dictation's launch proof: `voice.<slot>` holds the launch
/// id of the start whose executed argv carried ae's own voice `--settings`
/// word (`run::voice_settings`). The parse records the row as an unknown key
/// and interprets nothing; [`voice_proved`] reads it raw, as
/// [`instructions_held`] reads `instructions.<slot>`.
pub(crate) const VOICE_PREFIX: &str = "voice.";
/// A seat start's chat style proof: `chat_style.<slot>` = `<fingerprint>
/// <slot>:<launch_id>:<tool pid>:<start identity>`, the SHA-256 of the chat
/// reply style that start's context carried, and the start. The parse records
/// the row as an unknown key; [`chat_style_proof`] reads it raw.
pub(crate) const CHAT_STYLE_PREFIX: &str = "chat_style.";

/// The facts a fallback's guard compares.
struct Fallback<'a> {
    slot: &'a str,
    agent: &'a str,
    tool: crate::tool::ToolKind,
    launch_id: &'a str,
    read_id: &'a str,
    minted: Option<&'a str>,
}

/// What became of a resume's effort discard.
#[derive(Debug)]
pub(crate) enum Discard {
    /// Journaled, and the meta without the record published durably.
    Done,
    /// The seat or its rows are not the ones proven: nothing was written.
    Moved,
    /// The discard was not journaled, so the record stays; a fallback
    /// replacement may still have published its own rows.
    NotJournaled(String),
    /// Journaled, but nothing visible changed: the record stays.
    NotPublished(String),
    /// Journaled and the meta without the record IS visible, but the directory
    /// sync failed, so a crash may bring the record back.
    Unsynced(String),
}

/// The seat a discard proves, and the raw `effort.<slot>` lines it read, in
/// order and byte for byte.
pub(crate) struct EffortProof<'a> {
    pub(crate) session_id: &'a str,
    pub(crate) slot: &'a str,
    pub(crate) agent: &'a str,
    pub(crate) tool: crate::tool::ToolKind,
    pub(crate) launch_id: &'a str,
    pub(crate) rows: Vec<Vec<u8>>,
}

/// The session rows a seat's identity, working copy and config pair are read from.
const EFFORT_SESSION_ROWS: [&str; 5] = ["session_id", "session", "work_dir", "origin", "config"];

/// The per-seat rows of its identity and account, each keyed `<row><slot>`.
const EFFORT_SEAT_ROWS: [&str; 10] = [
    SEAT_PREFIX,
    PROFILE_PREFIX,
    CLIENT_PREFIX,
    ROSTER_BIN_PREFIX,
    HARNESS_SESSION_PREFIX,
    HARNESS_SESSION_PRIOR_PREFIX,
    CONFIG_HOME_PREFIX,
    CONFIG_HOME_BASE_PREFIX,
    LAUNCH_ID_PREFIX,
    SEAT_WORK_DIR_PREFIX,
];

/// A seat's record family as its raw rows say it, never guessed or repaired.
/// `Damaged` names the class a report shows: such rows are IGNORED for apply
/// and never deleted on that doubt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rows<T> {
    /// No row of the family.
    Absent,
    /// Every row present, sole and well-formed.
    Valid(T),
    /// `duplicate`, `invalid` or `partial`.
    Damaged(&'static str),
}

/// The observed record: the label the pane drew, the profile's model pin then,
/// and — unless it is the legacy two-row shape — the drawn effort with the
/// profile's effort level then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedPair {
    /// `observed_model.<slot>`.
    pub model: String,
    /// `observed_model_pin.<slot>`, absent when the profile pinned no model.
    pub model_pin: Option<String>,
    /// `observed_effort.<slot>` and `observed_effort_pin.<slot>`.
    pub effort: Option<(crate::effort::Level, crate::effort::Level)>,
}

/// What `_run` exec'd on the current tool start: the start, its model flag
/// value and its effort level, each `None` where the command set none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launched {
    /// `launched.<slot>`: `<slot>:<launch_id>:<tool pid>`.
    pub start: String,
    /// `launched_model.<slot>`, `-` for none.
    pub model: Option<String>,
    /// `launched_effort.<slot>`, `-` for none.
    pub effort: Option<crate::effort::Level>,
}

/// What one tool start measured of its harness, with the start that measured
/// it (`version.<slot>` and `version_start.<slot>`, [`version_proof`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionProof {
    /// The release, or why there is none.
    pub seen: crate::toolversion::Seen,
    /// The start that asked: its launch id, tool pid and start identity.
    pub start: ProvenStart,
}

/// What the orchestrator main codex seat's start pinned for a busy steer
/// (`steer_start.<slot>`, [`steer_start`]): the release the pins were
/// measured on, and the start that took them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteerStart {
    /// The codex release, one word of digits and dots (`0.177.4`).
    pub release: String,
    /// The start that took both pins: its launch id, tool pid and start
    /// identity.
    pub start: ProvenStart,
}

/// Why the orchestrator main codex seat's start put no busy-steer pins in, and
/// the start that recorded it ([`steer_off`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteerOff {
    /// The reason word (`version`, `keymap`).
    pub word: String,
    pub start: ProvenStart,
}

/// One tool start, as `version_start.<slot>` names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenStart {
    pub launch_id: String,
    pub pid: u32,
    /// The letters and digits of `ps -o lstart=` for that pid
    /// ([`crate::procs::start_identity`]).
    pub identity: String,
}

/// One guarded change to a seat's observed record and launch baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ObservedEdit {
    Keep,
    /// All four observed rows go; `drop_launched` also removes the baseline.
    Retire {
        drop_launched: bool,
    },
    /// The observed record is rewritten whole (a legacy pair drops the effort
    /// rows); `drop_launched` also removes the current baseline.
    Record {
        pair: ObservedPair,
        drop_launched: bool,
    },
    /// The pane left the launch baseline: only it goes.
    DropLaunched,
    /// A tool start's own baseline replaces whatever stood.
    Launch(Launched),
}

/// The staged BASE-FACTS document `_meta-init` consumes: the `key=value` lines
/// written for a session before its roster block exists, read from `path`.
///
/// # Errors
///
/// The underlying [`io::Error`] — an absent file is `NotFound`, an
/// undecodable one is `InvalidData`.
pub fn read_base(path: &Path) -> io::Result<String> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the staged base-facts document _meta-init publishes a session's first meta from — see clippy.toml"
    )]
    let text = fs::read_to_string(path);
    text
}

#[cfg(test)]
mod composed_record_spec;
#[cfg(test)]
mod tests;
