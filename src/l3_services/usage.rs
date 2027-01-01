//! Offline API-equivalent spend from agent-owned transcripts.

pub(crate) mod calls_read;
pub mod claude;
pub mod claude_calls;
pub mod codex;
pub mod codex_calls;
pub mod hourly;
pub mod lines;
pub mod prices;
pub(crate) mod receipt;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::meta::{
    RecordedClient, RecordedConfigHome, RecordedConfigHomeBase, RecordedWorkDir, RosterEntry,
};
use crate::quota::{
    Bounded, Budget, bounded_head_after_lstat, bounded_tail_after_lstat, find_codex_rollout,
    rollout_segment,
};
use crate::tool::{ToolKind, UsageSource};

/// The journal bytes the hourly view reads whole.
const EVENTS_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The longest journal row the observer holds; a longer row is skipped unread.
const EVENTS_ROW_MAX_BYTES: usize = 64 * 1024;
/// Retired seats whose transcript one session reads; the rest are named rows
/// that keep only the identity the journal row gave them.
const RETIRED_LOCATE_MAX: usize = 2048;
/// What the quota audit reads of one seat's transcripts, whole.
const CLAUDE_SEAT_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// What the observer streams of one seat's transcripts: a time policy (about
/// 16 s at 1 GB/s); the memory a stream holds is bounded elsewhere.
const CLAUDE_STREAM_MAX_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const CLAUDE_LINE_MAX_BYTES: usize = 1024 * 1024;
const SESSION_META_MAX_BYTES: u64 = 1024 * 1024;
const CODEX_HEAD_BYTES: u64 = 256 * 1024;
const CODEX_TAIL_BYTES: u64 = 256 * 1024;
const MODEL_MAX_BYTES: usize = 256;

/// Billable token categories shared by transcript adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tokens {
    pub input: u64,
    pub cache_write: u64,
    /// The one-hour subset of Claude cache writes, already in `cache_write`.
    pub cache_write_1h: u64,
    /// At least one Claude request lacked a split that matched its write count.
    pub estimated_write_price: bool,
    pub cache_read: u64,
    pub output: u64,
}

impl Tokens {
    pub(crate) const fn saturating_add(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            cache_write: self.cache_write.saturating_add(other.cache_write),
            cache_write_1h: self.cache_write_1h.saturating_add(other.cache_write_1h),
            estimated_write_price: self.estimated_write_price || other.estimated_write_price,
            cache_read: self.cache_read.saturating_add(other.cache_read),
            output: self.output.saturating_add(other.output),
        }
    }

    pub(crate) const fn total(self) -> u64 {
        self.input
            .saturating_add(self.cache_write)
            .saturating_add(self.cache_read)
            .saturating_add(self.output)
    }
}

/// One live session selected by the command boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInput {
    pub name: String,
    pub path: PathBuf,
}

/// Validated public `usage` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Args {
    pub sessions: Vec<String>,
    pub json: bool,
    pub hourly: bool,
}

/// Parse `ae usage [session…] [--hourly] [--json]` without reading the world.
///
/// # Errors
///
/// Returns the first duplicate, unknown option, or invalid session name.
pub fn parse_args(tail: &[String]) -> Result<Args, String> {
    let mut parsed = Args::default();
    for word in tail {
        match word.as_str() {
            "--json" if !parsed.json => parsed.json = true,
            "--hourly" if !parsed.hourly => parsed.hourly = true,
            "--json" | "--hourly" => return Err(word.clone()),
            option if option.starts_with('-') => return Err(word.clone()),
            name if crate::session_launch::name::is_session_name(name) => {
                if parsed.sessions.iter().any(|known| known == name) {
                    return Err(word.clone());
                }
                parsed.sessions.push(name.to_owned());
            }
            _ => return Err(word.clone()),
        }
    }
    Ok(parsed)
}

/// Preserve caller order while selecting only positively live sessions.
///
/// # Errors
///
/// Returns the first requested name absent from `live`.
pub fn select_sessions(
    live: &[SessionInput],
    requested: &[String],
) -> Result<Vec<SessionInput>, String> {
    if requested.is_empty() {
        return Ok(live.to_vec());
    }
    let mut selected = Vec::new();
    for name in requested {
        let Some(session) = live.iter().find(|session| &session.name == name) else {
            return Err(name.clone());
        };
        selected.push(session.clone());
    }
    Ok(selected)
}

/// Filesystem roots and already-classified live sessions.
pub struct Inputs<'a> {
    pub home: Option<&'a Path>,
    pub sessions: &'a [SessionInput],
    pub prices: &'a prices::Book,
    pub now: i64,
}

/// Whether a seat's full transcript was available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coverage {
    Read,
    Unreadable(String),
    Unsupported,
    Unlocated,
    Truncated,
}

/// One model row for one live or retired seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatUsage {
    pub seat: String,
    pub slot: String,
    pub tool: String,
    pub model: String,
    pub tokens: Tokens,
    pub usd_micro: Option<u64>,
    pub observed_at: Option<i64>,
    pub retired: bool,
    pub coverage: Coverage,
    pub approximate: bool,
    /// The first model names any unread predecessors before the current read's
    /// own reason. Coverage describes the current conversation alone.
    pub reason: Option<String>,
}

/// Aggregated rows, with missing supported coverage made explicit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsageTotal {
    pub tokens: Tokens,
    pub usd_micro: u64,
    pub partial: bool,
}

/// One live session and all attributable seats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionUsage {
    pub name: String,
    pub seats: Vec<SeatUsage>,
    pub total: UsageTotal,
    pub retired_scan_truncated: bool,
    pub legacy_retired_unlocated: usize,
    /// The names of the legacy retire rows: all a pre-summary row records.
    pub legacy_retired_names: Vec<String>,
    /// The workers a birth certificate names that no retire row and no live
    /// seat accounts for: their usage is unread, and the journal cannot say why.
    pub unmatched_births: Vec<String>,
    pub meta_scan_failure: Option<String>,
    pub retired_scan_failure: Option<String>,
}

/// Stable data API consumed by the command and later watchdog integration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub sessions: Vec<SessionUsage>,
    pub unpriced: Vec<String>,
    pub now: i64,
}

const PRIOR_PREFIX: &str = "predecessors not read (";

fn predecessor_gap(prior: usize) -> String {
    format!("{PRIOR_PREFIX}{prior})")
}

/// Observe only the roots and live sessions handed in by the command boundary.
#[must_use]
pub fn observe(inputs: &Inputs<'_>) -> Observation {
    let mut unpriced = Vec::new();
    let mut sessions = Vec::new();
    for input in inputs.sessions {
        let mut meta_budget = Budget::new();
        let mut missing_history = false;
        let (mut seats, meta_scan_failure) = match read_meta(&input.path, &mut meta_budget) {
            Ok(meta) => {
                let mut seats = Vec::new();
                for entry in meta.roster() {
                    let mut seat_budget = Budget::new();
                    let mut rows =
                        observe_entry(entry, inputs, &mut seat_budget, &mut unpriced, false, None);
                    let prior = meta.harness_session_prior(&entry.slot).len();
                    if prior > 0 {
                        missing_history = true;
                        if let Some(first) = rows.first_mut() {
                            let mut gap = predecessor_gap(prior);
                            let cause = seat_reason(first);
                            if !cause.is_empty() {
                                gap.push_str("; ");
                                gap.push_str(&cause);
                            }
                            first.reason = Some(gap);
                        }
                    }
                    seats.extend(rows);
                }
                (seats, None)
            }
            Err(coverage) => (Vec::new(), Some(scan_failure_reason(coverage))),
        };
        let mut retired_budget = Budget::new();
        let mut retired_scan = add_retired(
            &input.path,
            inputs,
            &mut retired_budget,
            &mut seats,
            &mut unpriced,
        );
        // Without the roster no worker can be called retired: the meta failure
        // note already says every seat is unread.
        if meta_scan_failure.is_some() {
            retired_scan.unmatched_births.clear();
        }
        let mut total = total_of(&seats);
        if (seats.is_empty() && retired_scan.legacy_unlocated == 0)
            || missing_history
            || retired_scan.truncated
            || meta_scan_failure.is_some()
            || retired_scan.failure.is_some()
            || !retired_scan.unmatched_births.is_empty()
        {
            total.partial = true;
        }
        sessions.push(SessionUsage {
            name: input.name.clone(),
            seats,
            total,
            retired_scan_truncated: retired_scan.truncated,
            legacy_retired_unlocated: retired_scan.legacy_unlocated,
            legacy_retired_names: retired_scan.legacy_names,
            unmatched_births: retired_scan.unmatched_births,
            meta_scan_failure,
            retired_scan_failure: retired_scan.failure,
        });
    }
    Observation {
        sessions,
        unpriced,
        now: inputs.now,
    }
}

pub(crate) fn local_config(dir: &Path) -> Option<PathBuf> {
    let mut budget = Budget::new();
    read_meta(dir, &mut budget)
        .ok()
        .and_then(|meta| meta.origin().map(str::to_owned))
        .and_then(|origin| crate::config::local_overlay(dir, &origin))
}

fn read_meta(dir: &Path, budget: &mut Budget) -> Result<crate::meta::Meta, Coverage> {
    let path = dir.join(crate::meta::FILE);
    let Some((bytes, _)) = read_regular(&path, SESSION_META_MAX_BYTES, budget)? else {
        return Err(Coverage::Unreadable("session meta not found".to_owned()));
    };
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| Coverage::Unreadable("session meta is not UTF-8".to_owned()))?;
    Ok(crate::meta::Meta::parse(text))
}

fn claim_transcript(left: Option<&mut u64>, bytes: u64) -> bool {
    let Some(left) = left else {
        return true;
    };
    if bytes > *left {
        return false;
    }
    *left -= bytes;
    true
}

/// Host inventory without a liveness probe; every read uses the existing doors.
pub(crate) fn profile_seats(
    inputs: &crate::quota::Inputs<'_>,
    mut transcript: u64,
    budget: &mut Budget,
) -> crate::profile_view::Audit {
    use crate::profile_view::{Audit, Seat};
    let mut audit = Audit::default();
    let Some(root) = inputs.sessions else {
        return audit;
    };
    let inventory = profile_inventory(root, budget, &mut audit.gaps);
    let book = match prices::read(inputs.global, inputs.local) {
        Ok(book) => book,
        Err(error) => {
            audit
                .gaps
                .push(format!("prices unreadable: {error}; totals partial"));
            prices::Book::default()
        }
    };
    let usage_inputs = Inputs {
        home: inputs.home,
        sessions: &[],
        prices: &book,
        now: inputs.now,
    };
    let mut skipped = 0_usize;
    for (path, session, meta, _) in inventory {
        let mut candidates = profile_current(&meta, inputs.now);
        match read_regular(&path.join(crate::store::EVENTS), 16 * 1024 * 1024, budget) {
            Ok(Some((bytes, _))) => {
                profile_retired(&bytes, &session, &mut candidates, &mut audit);
            }
            Err(coverage) => audit.gaps.push(format!(
                "{session}: journal skipped {}; budget or read failure; totals partial",
                scan_failure_reason(coverage)
            )),
            Ok(None) => {}
        }
        candidates.sort_by(|a, b| a.0.slot.cmp(&b.0.slot).then(a.3.cmp(&b.3)));
        let mut identities = std::collections::BTreeSet::new();
        for (entry, lifetime, drift, retired) in candidates {
            if !identities.insert((
                entry.slot.clone(),
                entry.name.clone(),
                entry.harness_session.clone(),
                retired,
            )) {
                audit.gaps.push(format!(
                    "{session}/{}: duplicate seat; totals partial",
                    entry.name
                ));
                continue;
            }
            let Some(profile) = entry.profile.clone() else {
                audit.gaps.push(format!(
                    "{session}/{}: unattributed seat=1; totals partial",
                    entry.name
                ));
                continue;
            };
            if audit.seats.len() >= 256 {
                skipped += 1;
                audit
                    .gaps
                    .push(format!("{session}/{}: not read (seat budget)", entry.name));
                continue;
            }
            let source = ToolKind::from_binary_name(entry.binary.as_deref().unwrap_or(""))
                .adapter()
                .usage
                .source;
            let rows = observe_entry(
                &entry,
                &usage_inputs,
                &mut Budget::local(16 * 1024 * 1024),
                &mut Vec::new(),
                retired,
                Some(&mut transcript),
            );
            audit.seats.push(Seat {
                profile,
                session: session.clone(),
                name: entry.name,
                slot: entry.slot,
                source,
                rows,
                drift,
                lifetime,
                retired,
            });
        }
    }
    if skipped > 0 {
        audit.gaps.push(format!(
            "skipped {skipped} seats: seat budget; totals partial"
        ));
    }
    audit
}

fn profile_current(meta: &crate::meta::Meta, now: i64) -> Vec<ProfileCandidate> {
    meta.roster()
        .iter()
        .cloned()
        .map(|entry| {
            let lifetime = meta
                .launch_epoch(&entry.slot)
                .filter(|at| *at <= now)
                .and_then(|at| u64::try_from(now - at).ok());
            let drift = meta.observed_model(&entry.slot).map(str::to_owned);
            (entry, lifetime, drift, false)
        })
        .collect()
}

type ProfileInventory = Vec<(PathBuf, String, crate::meta::Meta, Option<i64>)>;

fn profile_inventory(root: &Path, budget: &mut Budget, gaps: &mut Vec<String>) -> ProfileInventory {
    let Ok(Bounded::Ready(paths)) = crate::quota::session_paths(root, budget) else {
        gaps.push(
            "sessions skipped: directory unreadable or file budget; totals partial (at least)"
                .to_owned(),
        );
        return Vec::new();
    };
    let mut inventory = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        match read_regular(
            &path.join(crate::meta::FILE),
            SESSION_META_MAX_BYTES,
            budget,
        ) {
            Ok(Some((bytes, _))) => {
                let Ok(text) = std::str::from_utf8(&bytes) else {
                    gaps.push(format!(
                        "{name}: damaged meta=1 (not UTF-8); totals partial"
                    ));
                    continue;
                };
                let meta = crate::meta::Meta::parse(text);
                if !meta.anomalies().is_empty() {
                    gaps.push(format!(
                        "{name}: damaged meta={} anomalies; totals partial",
                        meta.anomalies().len()
                    ));
                }
                let live = crate::inventory::last_live_with_meta_evidence(
                    &path,
                    crate::inventory::launch_epochs(&bytes),
                );
                let stamp = match live {
                    crate::tmux::Evidence::At(at) => Some(at),
                    _ => None,
                };
                inventory.push((path, name, meta, stamp));
            }
            Err(Coverage::Truncated) => gaps.push(format!(
                "{name}: meta not read (budget or size cap); skipped, totals partial"
            )),
            Err(coverage) => gaps.push(format!(
                "{name}: damaged meta=1 {}; skipped, totals partial",
                scan_failure_reason(coverage)
            )),
            Ok(None) => gaps.push(format!("{name}: damaged meta=1 missing; totals partial")),
        }
    }
    inventory.sort_by(|a, b| b.3.cmp(&a.3).then(a.1.cmp(&b.1)));
    if inventory.len() > 128 {
        gaps.push(format!(
            "skipped {} sessions: session budget; totals partial",
            inventory.len() - 128
        ));
        for (_, name, _, _) in &inventory[128..] {
            gaps.push(format!("{name}: not read (session budget)"));
        }
        inventory.truncate(128);
    }
    inventory
}

type ProfileCandidate = (RosterEntry, Option<u64>, Option<String>, bool);

fn profile_retired(
    bytes: &[u8],
    session: &str,
    seats: &mut Vec<ProfileCandidate>,
    audit: &mut crate::profile_view::Audit,
) {
    let mut malformed = 0_usize;
    let mut unattributed = 0_usize;
    let mut spawns: Vec<(String, String, i64, usize)> = Vec::new();
    for line in String::from_utf8_lossy(crate::event_text::complete_prefix(bytes))
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        let Ok(event) = crate::events::Event::parse_line(line) else {
            malformed += 1;
            continue;
        };
        if !matches!(event.action.as_str(), "spawn" | "retire") {
            continue;
        }
        let name = event
            .target
            .as_deref()
            .filter(|name| crate::config::is_agent_name(name));
        let slot = event
            .target_slot
            .value()
            .filter(|slot| crate::requests::is_slot(slot));
        if event.action == "spawn" {
            if let (Some(name), Some(slot)) = (name, slot) {
                if let Some(found) = spawns.iter_mut().find(|row| row.0 == slot && row.1 == name) {
                    found.3 += 1;
                } else {
                    spawns.push((slot.to_owned(), name.to_owned(), event.ts.epoch(), 1));
                }
            }
            continue;
        }
        let fields = event.summary.as_deref().and_then(retired_fields);
        let (Some(name), Some((tool, profile, home, base))) = (name, fields) else {
            unattributed += 1;
            continue;
        };
        let lifetime = slot
            .and_then(|slot| spawns.iter_mut().find(|row| row.0 == slot && row.1 == name))
            .and_then(|row| {
                let elapsed = (row.3 == 1 && event.ts.epoch() >= row.2)
                    .then(|| u64::try_from(event.ts.epoch() - row.2).ok())
                    .flatten();
                row.3 += 1;
                elapsed
            });
        if lifetime.is_none() {
            audit.notes.push(format!(
                "{session}/{name}: retired lifetime unknown=1 (missing, reused or overlapping pair)"
            ));
        }
        let id = event
            .reference
            .filter(|id| crate::archive::is_canonical_uuid(id));
        let entry = RosterEntry {
            slot: slot.unwrap_or("?").to_owned(),
            name: name.to_owned(),
            profile: Some(profile),
            client: RecordedClient::Missing,
            harness_session: id,
            config_home: if home.is_empty() {
                RecordedConfigHome::Missing
            } else {
                RecordedConfigHome::parse(&home)
            },
            config_home_base: if base.is_empty() {
                RecordedConfigHomeBase::Missing
            } else {
                RecordedConfigHomeBase::parse(&base)
            },
            binary: Some(tool),
            work_dir: RecordedWorkDir::Missing,
        };
        seats.push((entry, lifetime, None, true));
    }
    if malformed > 0 {
        audit.gaps.push(format!(
            "{session}: malformed journal lines={malformed}; totals partial"
        ));
    }
    if unattributed > 0 {
        audit.gaps.push(format!(
            "{session}: unattributed retire records={unattributed}; totals partial"
        ));
    }
}

pub(crate) fn is_model_id(model: &str) -> bool {
    !model.is_empty() && model.len() <= MODEL_MAX_BYTES && !model.chars().any(char::is_control)
}

fn observe_entry(
    entry: &RosterEntry,
    inputs: &Inputs<'_>,
    budget: &mut Budget,
    unpriced: &mut Vec<String>,
    retired: bool,
    transcript: Option<&mut u64>,
) -> Vec<SeatUsage> {
    let tool = ToolKind::from_binary_name(entry.binary.as_deref().unwrap_or(""));
    match tool.adapter().usage.source {
        UsageSource::ClaudeTranscripts => {
            observe_claude(entry, tool, inputs, budget, unpriced, retired, transcript)
        }
        UsageSource::CodexRollout => {
            vec![observe_codex(
                entry, tool, inputs, budget, unpriced, retired, transcript,
            )]
        }
        UsageSource::Unsupported => vec![unsupported(entry, tool, retired)],
    }
}

pub(crate) fn source_for(
    entry: &RosterEntry,
    source: UsageSource,
    home: Option<&Path>,
) -> Result<PathBuf, String> {
    store_for(
        entry,
        source,
        home,
        crate::quota::recorded_identity(entry).map(|identity| identity.source),
    )
}

/// [`source_for`] without canonicalization: the same classification over the
/// source as the meta recorded it (canonical when ae recorded it). The tool
/// statistics reader's store, so each of its IOs is one counted syscall
/// (#288 lead ruling ae-20261108T144928Z-d9d1c43b); Usage and Quota keep
/// [`source_for`].
pub(crate) fn source_lexical(
    entry: &RosterEntry,
    source: UsageSource,
    home: Option<&Path>,
) -> Result<PathBuf, String> {
    store_for(
        entry,
        source,
        home,
        crate::quota::recorded_source(entry).map(|(_, source)| source),
    )
}

/// The store `entry` names for `source`, given its recorded identity's
/// source (`None` when the seat has no complete recorded identity).
fn store_for(
    entry: &RosterEntry,
    source: UsageSource,
    home: Option<&Path>,
    identity: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(identity) = identity {
        return match (source, &entry.config_home) {
            (
                UsageSource::ClaudeTranscripts,
                RecordedConfigHome::Path(store) | RecordedConfigHome::Implicit(store),
            ) => Ok(store.clone()),
            (UsageSource::CodexRollout, _) => Ok(identity),
            (UsageSource::ClaudeTranscripts | UsageSource::Unsupported, _) => {
                Err("unsupported or inconsistent usage source".to_owned())
            }
        };
    }
    if matches!(entry.config_home, RecordedConfigHome::Missing)
        && matches!(entry.config_home_base, RecordedConfigHomeBase::Missing)
    {
        let home = home.ok_or_else(|| "legacy config home unavailable".to_owned())?;
        return Ok(match source {
            UsageSource::ClaudeTranscripts => home.join(".claude"),
            UsageSource::CodexRollout => home.join(".codex").join("sessions"),
            UsageSource::Unsupported => return Err("unsupported tool".to_owned()),
        });
    }
    Err("recorded config home is absent, unknown, invalid, or inconsistent".to_owned())
}

fn observe_claude(
    entry: &RosterEntry,
    tool: ToolKind,
    inputs: &Inputs<'_>,
    budget: &mut Budget,
    unpriced: &mut Vec<String>,
    retired: bool,
    transcript: Option<&mut u64>,
) -> Vec<SeatUsage> {
    let Some(id) = valid_id(entry.harness_session.as_deref()) else {
        return vec![if retired {
            gap_row(entry, tool, Coverage::Unlocated, Some(NO_RETIRED_ID), true)
        } else {
            unreadable(entry, tool, "invalid or missing conversation id", false)
        }];
    };
    let store = match source_for(entry, UsageSource::ClaudeTranscripts, inputs.home) {
        Ok(store) => store,
        Err(reason) => return vec![unreadable(entry, tool, &reason, retired)],
    };
    let found = match claude_files(&store, &id, budget, transcript) {
        Ok(found) => found,
        Err(coverage) => return vec![read_gap(entry, tool, coverage, retired)],
    };
    let Some(read) = found else {
        return vec![unreadable(entry, tool, "transcript not found", retired)];
    };
    let models = claude::reduce(&read.parent, &read.sidechains);
    let partial = read.partial_reason();
    if models.is_empty() {
        return vec![match partial {
            Some(reason) => gap_row(entry, tool, Coverage::Truncated, Some(&reason), retired),
            None => unreadable(entry, tool, "transcript has no usage", retired),
        }];
    }
    models
        .into_iter()
        .map(|model| {
            let mut row = priced_row(
                entry,
                model.model,
                model.tokens,
                RowFacts {
                    tool,
                    observed_at: read.observed_at,
                    retired,
                    approximate: model.tokens.estimated_write_price,
                },
                inputs.prices,
                unpriced,
            );
            if partial.is_some() {
                row.coverage = Coverage::Truncated;
                row.approximate = true;
                row.reason.clone_from(&partial);
            }
            row
        })
        .collect()
}

/// Why a retired seat's row names no transcript.
const NO_RETIRED_ID: &str = "retired seat has no valid conversation id";
/// Why a read stopped on the budget while it located a transcript or a rollout.
const READ_BUDGET: &str = "read budget spent (files, bytes or time)";

/// The row of a failed locate or read, with the reason it carries.
fn read_gap(entry: &RosterEntry, tool: ToolKind, coverage: Coverage, retired: bool) -> SeatUsage {
    match coverage {
        Coverage::Unreadable(reason) => unreadable(entry, tool, &reason, retired),
        Coverage::Truncated => {
            gap_row(entry, tool, Coverage::Truncated, Some(READ_BUDGET), retired)
        }
        other => gap_row(
            entry,
            tool,
            other,
            Some("transcript coverage unavailable"),
            retired,
        ),
    }
}

fn rollout_read<T>(result: std::io::Result<Bounded<T>>) -> Result<T, Coverage> {
    match result {
        Ok(Bounded::Ready(value)) => Ok(value),
        Ok(Bounded::Truncated) => Err(Coverage::Truncated),
        Err(_) => Err(Coverage::Unreadable("rollout unreadable".to_owned())),
    }
}

fn codex_part(
    file: &crate::quota::RolloutFile,
    edit: bool,
    transcript: Option<&mut u64>,
    budget: &mut Budget,
) -> Result<codex::Parsed, Coverage> {
    let large = file.len() > CODEX_TAIL_BYTES;
    let cap = if edit {
        4 * 1024 * 1024
    } else {
        CODEX_HEAD_BYTES
    };
    let needed = file.len().min(CODEX_TAIL_BYTES) + u64::from(large) * file.len().min(cap);
    if !claim_transcript(transcript, needed) {
        return Err(Coverage::Truncated);
    }
    let head = if large {
        rollout_read(bounded_head_after_lstat(file, cap, budget))?
    } else {
        Vec::new()
    };
    let (bytes, boundary) = rollout_read(bounded_tail_after_lstat(file, CODEX_TAIL_BYTES, budget))?;
    Ok(codex::parse_with_head(&head, &bytes, boundary))
}

fn observe_codex(
    entry: &RosterEntry,
    tool: ToolKind,
    inputs: &Inputs<'_>,
    budget: &mut Budget,
    unpriced: &mut Vec<String>,
    retired: bool,
    transcript: Option<&mut u64>,
) -> SeatUsage {
    let Some(id) = valid_id(entry.harness_session.as_deref()) else {
        return if retired {
            gap_row(entry, tool, Coverage::Unlocated, Some(NO_RETIRED_ID), true)
        } else {
            unreadable(entry, tool, "invalid or missing conversation id", false)
        };
    };
    let root = match source_for(entry, UsageSource::CodexRollout, inputs.home) {
        Ok(root) => root,
        Err(reason) => return unreadable(entry, tool, &reason, retired),
    };
    let file = match rollout_read(find_codex_rollout(&root, &id, budget)) {
        Ok(Some(file)) => file,
        Ok(None) => return unreadable(entry, tool, "rollout not found", retired),
        Err(gap) => return read_gap(entry, tool, gap, retired),
    };
    let observed_at = file.modified().and_then(epoch);
    let mut transcript = transcript;
    let mut parsed = codex::Parsed::default();
    let mut counted = false;
    for file in file.earlier.iter().chain([&file]) {
        let edit = rollout_segment(file.path(), &id) != Some("");
        let part = match codex_part(file, edit, transcript.as_deref_mut(), budget) {
            Ok(part) => part,
            Err(gap) => return read_gap(entry, tool, gap, retired),
        };
        if !part.has_token_count() {
            if part.malformed_token_count() {
                return unreadable(entry, tool, "malformed token usage", retired);
            }
            if file.len() > CODEX_TAIL_BYTES {
                return read_gap(entry, tool, Coverage::Truncated, retired);
            }
            continue;
        }
        if edit {
            let Some(delta) = part.growth() else {
                return unreadable(entry, tool, "missing edit baseline", retired);
            };
            parsed.tokens = parsed.tokens.saturating_add(delta);
        } else {
            parsed.tokens = part.tokens;
        }
        parsed.model_changed |= part.model_changed
            || parsed.last_model.is_some() && parsed.last_model != part.last_model;
        parsed.last_model = part.last_model.or(parsed.last_model);
        parsed.approximate |= part.approximate;
        counted = true;
        parsed.priority |= part.priority;
    }
    if !counted {
        return unreadable(entry, tool, "rollout has no token usage", retired);
    }
    let Some(model) = parsed.last_model else {
        return unreadable(entry, tool, "rollout has no model", retired);
    };
    let facts = RowFacts {
        tool,
        observed_at,
        retired,
        approximate: parsed.approximate || parsed.model_changed,
    };
    if !parsed.priority {
        return priced_row(entry, model, parsed.tokens, facts, inputs.prices, unpriced);
    }
    // Priority-tier turns bill above the book's standard rate, and the
    // rollout does not say which turns ran at it: keep every token, claim no
    // spend, and so leave the total partial.
    let mut row = priced_row(
        entry,
        model,
        parsed.tokens,
        facts,
        inputs.prices,
        &mut Vec::new(),
    );
    row.usd_micro = None;
    let named = format!("{}{PRIORITY_UNPRICED}", row.model);
    if !unpriced.contains(&named) {
        unpriced.push(named);
    }
    row
}

/// The `unpriced` suffix of a model whose rollout ran priority-tier (codex
/// Fast mode) turns: the book has no priority rate, so the seat has no spend.
const PRIORITY_UNPRICED: &str = " (priority tier)";

/// One seat's parsed Claude transcripts and what the read left out.
struct ClaudeRead {
    parent: claude::Parsed,
    sidechains: Vec<claude::Parsed>,
    observed_at: Option<i64>,
    /// Lines over [`CLAUDE_LINE_MAX_BYTES`], skipped unread.
    skipped_lines: u64,
}

impl ClaudeRead {
    /// Why the usage read is partial, when it is: the actual causes, each with
    /// its count.
    fn partial_reason(&self) -> Option<String> {
        let dropped = self
            .sidechains
            .iter()
            .fold(self.parent.dropped(), |sum, parsed| {
                sum.saturating_add(parsed.dropped())
            });
        let mut causes = Vec::new();
        match self.skipped_lines {
            0 => {}
            1 => causes.push("1 line over the 1 MiB line cap was skipped".to_owned()),
            lines => causes.push(format!(
                "{lines} lines over the 1 MiB line cap were skipped"
            )),
        }
        if dropped > 0 {
            causes.push(format!(
                "retained-memory budget spent ({dropped} usage records dropped)"
            ));
        }
        let unproven = claude::unproven_replays(&self.parent, &self.sidechains);
        if unproven > 0 {
            causes.push(format!(
                "{unproven} sidechain usage records not added: the parent transcript dropped records, so replays cannot be ruled out"
            ));
        }
        (!causes.is_empty()).then(|| causes.join("; "))
    }
}

pub(crate) struct TranscriptFile {
    pub(crate) path: PathBuf,
    pub(crate) metadata: std::fs::Metadata,
    pub(crate) modified: Option<SystemTime>,
}

struct TranscriptBudget {
    bytes_left: u64,
}

impl TranscriptBudget {
    const fn new(limit: u64) -> Self {
        Self { bytes_left: limit }
    }

    fn claim(&mut self, bytes: u64) -> bool {
        if bytes > self.bytes_left {
            return false;
        }
        self.bytes_left -= bytes;
        true
    }
}

/// What the transcript walk found: the parent every consumer needs, plus the
/// sidechains only usage prices.
struct LocatedClaude {
    parent: Option<TranscriptFile>,
    sidechains: Vec<TranscriptFile>,
    observed_at: Option<i64>,
}

fn claude_files(
    store: &Path,
    id: &str,
    budget: &mut Budget,
    transcript: Option<&mut u64>,
) -> Result<Option<ClaudeRead>, Coverage> {
    let located = locate_claude(store, id, budget, true)?;
    let LocatedClaude {
        parent,
        sidechains,
        observed_at,
    } = located;
    let Some(parent) = parent else {
        return Ok(None);
    };
    let bytes = sidechains.iter().fold(parent.metadata.len(), |sum, file| {
        sum.saturating_add(file.metadata.len())
    });
    // The quota audit shares one byte pool and reads whole seats up to the
    // seat cap. The observer streams: only the ceiling bounds it, and the
    // memory a stream holds is bounded by the line cap and the retained
    // allowance, never by the transcript length.
    let audited = transcript.is_some();
    let limit = if audited {
        if bytes > CLAUDE_SEAT_MAX_BYTES || !claim_transcript(transcript, bytes) {
            return Err(Coverage::Unreadable(
                "not read (budget or seat cap)".to_owned(),
            ));
        }
        CLAUDE_SEAT_MAX_BYTES
    } else {
        if let Some(reason) = stream_refusal(bytes, CLAUDE_STREAM_MAX_BYTES) {
            return Err(Coverage::Unreadable(reason));
        }
        CLAUDE_STREAM_MAX_BYTES
    };
    let mut transcript_budget = TranscriptBudget::new(limit);
    // The quota audit keeps its own read policy: its byte pool and seat cap
    // already bound what it reads, so the observer's allowance does not apply.
    let retained = if audited {
        claude::Retained::unbounded()
    } else {
        claude::Retained::default()
    };
    let (parent, mut skipped_lines) = parse_transcript(&parent, &mut transcript_budget, &retained)?;
    let mut parsed_sidechains = Vec::new();
    for sidechain in sidechains {
        let (parsed, skipped) = parse_transcript(&sidechain, &mut transcript_budget, &retained)?;
        skipped_lines = skipped_lines.saturating_add(skipped);
        parsed_sidechains.push(parsed);
    }
    Ok(Some(ClaudeRead {
        parent,
        sidechains: parsed_sidechains,
        observed_at,
        skipped_lines,
    }))
}

/// Why a transcript of `bytes` is not streamed: it is longer than `ceiling`.
/// The exact length is in the reason, because the rounded sizes can read equal
/// for a transcript one byte over.
fn stream_refusal(bytes: u64, ceiling: u64) -> Option<String> {
    (bytes > ceiling).then(|| {
        format!(
            "transcript {} ({bytes} B) exceeds the {} stream ceiling",
            size_text(bytes),
            size_text(ceiling)
        )
    })
}

/// A byte count for a reason a person reads: `3.1 GiB`, `600 MiB`, `512 B`.
fn size_text(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;
    if bytes >= GIB {
        let tenths = u128::from(bytes) * 10 / u128::from(GIB);
        if tenths.is_multiple_of(10) {
            format!("{} GiB", tenths / 10)
        } else {
            format!("{}.{} GiB", tenths / 10, tenths % 10)
        }
    } else if bytes >= MIB {
        format!("{} MiB", bytes / MIB)
    } else {
        format!("{bytes} B")
    }
}

/// Locate one seat's parent Claude transcript: the LOCATE half of
/// [`claude_files`], shared with the message board, which streams the located
/// file through its own door. Returns the located file with its lstat metadata
/// so the reader can prove the file it opens is the file that was found.
pub(crate) fn locate_claude_parent(
    store: &Path,
    id: &str,
    budget: &mut Budget,
) -> Result<Option<TranscriptFile>, Coverage> {
    // Skip `subagents/` entirely: subagent transcripts carry the parent's
    // prompts as `user` turns and would masquerade as the human on the board.
    locate_claude(store, id, budget, false).map(|located| located.parent)
}

/// The walk [`claude_files`] and [`locate_claude_parent`] share. With
/// sidechains it is usage's walk byte for byte — same claims, same order,
/// same errors; without them it never descends into `subagents/`.
fn locate_claude(
    store: &Path,
    id: &str,
    budget: &mut Budget,
    want_sidechains: bool,
) -> Result<LocatedClaude, Coverage> {
    if !budget.claim_file() {
        return Err(Coverage::Truncated);
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the typed Claude store itself must be a real directory, never a symlink"
    )]
    let metadata = std::fs::symlink_metadata(store)
        .map_err(|_| Coverage::Unreadable("Claude store unreadable".to_owned()))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(Coverage::Unreadable(
            "Claude store is not a regular directory".to_owned(),
        ));
    }
    let projects = store.join("projects");
    let dirs = child_dirs(&projects, budget)?;
    let mut parent: Option<TranscriptFile> = None;
    let mut sidechains: Vec<TranscriptFile> = Vec::new();
    let mut observed_at = None;
    for project in dirs {
        let main = project.join(format!("{id}.jsonl"));
        if let Some(found) = locate_transcript(&main, budget)? {
            if parent.is_some() {
                return Err(Coverage::Unreadable(
                    "conversation id is not unique".to_owned(),
                ));
            }
            observed_at = newer(observed_at, found.modified.and_then(epoch));
            parent = Some(found);
        }
        if !want_sidechains {
            continue;
        }
        let Some(conversation) = derived_directory(&project, id, budget)? else {
            continue;
        };
        let Some(subagents) = derived_directory(&conversation, "subagents", budget)? else {
            continue;
        };
        for path in child_files(&subagents, budget)? {
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            if let Some(found) = locate_transcript(&path, budget)? {
                observed_at = newer(observed_at, found.modified.and_then(epoch));
                sidechains.push(found);
            }
        }
    }
    Ok(LocatedClaude {
        parent,
        sidechains,
        observed_at,
    })
}

fn derived_directory(
    parent: &Path,
    name: &str,
    budget: &mut Budget,
) -> Result<Option<PathBuf>, Coverage> {
    let path = parent.join(name);
    if path.parent() != Some(parent) || !budget.claim_file() {
        return Err(Coverage::Truncated);
    }
    receipt::stat(1);
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: every derived usage directory is lstat-checked before enumeration"
    )]
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Coverage::Unreadable("directory unreadable".to_owned())),
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(Coverage::Unreadable(
            "directory is not a regular directory".to_owned(),
        ));
    }
    Ok(Some(path))
}

fn locate_transcript(path: &Path, budget: &mut Budget) -> Result<Option<TranscriptFile>, Coverage> {
    if !budget.claim_file() {
        return Err(Coverage::Truncated);
    }
    receipt::stat(1);
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: usage lstat validates an agent-owned transcript before opening"
    )]
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Coverage::Unreadable("transcript unreadable".to_owned())),
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(Coverage::Unreadable(
            "transcript is not a regular file".to_owned(),
        ));
    }
    let modified = metadata.modified().ok();
    Ok(Some(TranscriptFile {
        path: path.to_owned(),
        metadata,
        modified,
    }))
}

fn checked_transcript(path: &Path, metadata: &std::fs::Metadata) -> Result<File, Coverage> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: streams only the lstat-checked agent transcript"
    )]
    let file =
        File::open(path).map_err(|_| Coverage::Unreadable("transcript unreadable".to_owned()))?;
    let opened = file
        .metadata()
        .map_err(|_| Coverage::Unreadable("transcript unreadable".to_owned()))?;
    if !opened.file_type().is_file()
        || opened.len() < metadata.len()
        || !same_file(metadata, &opened)
    {
        return Err(Coverage::Unreadable(
            "transcript changed during read".to_owned(),
        ));
    }
    Ok(file)
}

/// Stream one transcript into `retained`'s parser; the parse and how many
/// lines over the line cap were skipped unread.
fn parse_transcript(
    transcript: &TranscriptFile,
    budget: &mut TranscriptBudget,
    retained: &claude::Retained,
) -> Result<(claude::Parsed, u64), Coverage> {
    if !budget.claim(transcript.metadata.len()) {
        return Err(Coverage::Truncated);
    }
    let file = checked_transcript(&transcript.path, &transcript.metadata)?;
    let mut reader = BufReader::new(file.take(transcript.metadata.len()));
    let mut line = Vec::new();
    let mut parser = claude::Parser::with_retained(retained);
    let mut skipped = 0_u64;
    while let Some(usable) = read_capped_line(&mut reader, &mut line)
        .map_err(|_| Coverage::Unreadable("transcript unreadable".to_owned()))?
    {
        if usable {
            parser.push(&line);
        } else {
            skipped = skipped.saturating_add(1);
        }
    }
    if reader.into_inner().limit() != 0 {
        return Err(Coverage::Unreadable(
            "transcript changed during read".to_owned(),
        ));
    }
    Ok((parser.finish(), skipped))
}

fn read_capped_line(
    reader: &mut impl BufRead,
    line: &mut Vec<u8>,
) -> std::io::Result<Option<bool>> {
    line.clear();
    let mut overlong = false;
    let mut saw_bytes = false;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok((saw_bytes || overlong).then_some(!overlong));
        }
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let consumed = newline.map_or(buffer.len(), |at| at + 1);
        let body = newline.map_or(buffer, |at| &buffer[..at]);
        saw_bytes |= !body.is_empty();
        if !overlong {
            if line.len().saturating_add(body.len()) > CLAUDE_LINE_MAX_BYTES {
                line.clear();
                overlong = true;
            } else {
                line.extend_from_slice(body);
            }
        }
        reader.consume(consumed);
        if newline.is_some() {
            return Ok(Some(!overlong));
        }
    }
}

fn child_dirs(root: &Path, budget: &mut Budget) -> Result<Vec<PathBuf>, Coverage> {
    child_paths(root, budget, true)
}

fn child_files(root: &Path, budget: &mut Budget) -> Result<Vec<PathBuf>, Coverage> {
    child_paths(root, budget, false)
}

fn child_paths(
    root: &Path,
    budget: &mut Budget,
    directories: bool,
) -> Result<Vec<PathBuf>, Coverage> {
    if !budget.claim_file() {
        return Err(Coverage::Truncated);
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: bounded usage enumeration under a validated client store"
    )]
    let metadata = match std::fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Coverage::Unreadable("directory unreadable".to_owned())),
    };
    if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
        return Err(Coverage::Unreadable(
            "directory is not a regular directory".to_owned(),
        ));
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: bounded usage enumeration under a validated client store"
    )]
    let listing = std::fs::read_dir(root)
        .map_err(|_| Coverage::Unreadable("directory unreadable".to_owned()))?;
    let mut paths = Vec::new();
    for entry in listing {
        if !budget.claim_file() {
            return Err(Coverage::Truncated);
        }
        let entry =
            entry.map_err(|_| Coverage::Unreadable("directory entry unreadable".to_owned()))?;
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: usage lstat refuses symlinked client entries"
        )]
        let metadata = std::fs::symlink_metadata(entry.path())
            .map_err(|_| Coverage::Unreadable("directory entry unreadable".to_owned()))?;
        let wanted = if directories {
            metadata.file_type().is_dir()
        } else {
            metadata.file_type().is_file()
        };
        if wanted && !metadata.file_type().is_symlink() {
            paths.push(entry.path());
        }
    }
    paths.sort();
    Ok(paths)
}

/// What a names-only listing says about one entry, from the listing's own
/// entry type: never followed, never a separate lstat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Entry {
    File,
    Dir,
    /// A link, a special file, or a type the listing does not name.
    Other,
}

/// The entry names directly under `dir` (validated by the caller), each
/// claimed against `budget`, sorted: the tool-statistics reader's one
/// listing per unit. A name that is not UTF-8 is `Other`'s business: it is
/// skipped, since no recorded id or file name ae looks for can be one.
pub(crate) fn names_only(
    dir: &Path,
    budget: &mut Budget,
) -> Result<Bounded<Vec<(String, Entry)>>, Coverage> {
    receipt::listing();
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: names-only listing of a validated archive/, projects/, project or subagents/ directory; no per-entry lstat"
    )]
    let listing = std::fs::read_dir(dir)
        .map_err(|_| Coverage::Unreadable("directory unreadable".to_owned()))?;
    let mut names = Vec::new();
    for entry in listing {
        if !budget.claim_file() {
            return Ok(Bounded::Truncated);
        }
        let entry =
            entry.map_err(|_| Coverage::Unreadable("directory entry unreadable".to_owned()))?;
        let kind = entry
            .file_type()
            .map_err(|_| Coverage::Unreadable("directory entry unreadable".to_owned()))?;
        // A listed link's type is the link's own: neither dir nor file.
        let kind = if kind.is_dir() {
            Entry::Dir
        } else if kind.is_file() {
            Entry::File
        } else {
            Entry::Other
        };
        if let Ok(name) = entry.file_name().into_string() {
            names.push((name, kind));
        }
    }
    names.sort();
    Ok(Bounded::Ready(names))
}

type RegularRead = Option<(Vec<u8>, Option<SystemTime>)>;

/// A regular file that passed every check [`read_regular`] makes and holds its
/// whole length in the budget: the file open, and the length the checks saw.
struct Opened {
    file: File,
    len: u64,
    modified: Option<SystemTime>,
}

/// How a bounded open treats the length it finds.
#[derive(Debug, Clone, Copy)]
enum Hold {
    /// The caller reads the whole file into memory: over `cap` is a truncation,
    /// and the length is reserved in the budget.
    Whole(u64),
    /// The caller streams the file, whatever its length: nothing is reserved,
    /// and the length the open saw is the snapshot the caller reads.
    Stream,
}

/// Claim, lstat, cap, refuse a link or special file, reserve the length, open
/// and prove the opened file is the one checked. `None` for a file that is not
/// there. The one place a bounded read of a regular file starts.
fn open_regular(path: &Path, cap: u64, budget: &mut Budget) -> Result<Option<Opened>, Coverage> {
    open_checked(path, Hold::Whole(cap), budget)
}

/// [`open_regular`] for a file the caller streams: the journal scan.
fn open_streamed(path: &Path, budget: &mut Budget) -> Result<Option<Opened>, Coverage> {
    open_checked(path, Hold::Stream, budget)
}

fn open_checked(path: &Path, hold: Hold, budget: &mut Budget) -> Result<Option<Opened>, Coverage> {
    if !budget.claim_file() {
        return Err(Coverage::Truncated);
    }
    receipt::stat(1);
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: usage lstat validates a bounded transcript before opening"
    )]
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Coverage::Unreadable("transcript unreadable".to_owned())),
    };
    if matches!(hold, Hold::Whole(cap) if metadata.len() > cap) {
        return Err(Coverage::Truncated);
    }
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(Coverage::Unreadable(
            "transcript is not a regular file".to_owned(),
        ));
    }
    if matches!(hold, Hold::Whole(_)) && !budget.reserve_bytes(metadata.len()) {
        return Err(Coverage::Truncated);
    }
    receipt::open();
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: opens only a bounded lstat-validated usage transcript"
    )]
    let file =
        File::open(path).map_err(|_| Coverage::Unreadable("transcript unreadable".to_owned()))?;
    receipt::stat(1);
    let opened = file
        .metadata()
        .map_err(|_| Coverage::Unreadable("transcript unreadable".to_owned()))?;
    if !opened.file_type().is_file()
        || opened.len() != metadata.len()
        || !same_file(&metadata, &opened)
    {
        return Err(Coverage::Unreadable(
            "transcript changed during read".to_owned(),
        ));
    }
    Ok(Some(Opened {
        file,
        len: opened.len(),
        modified: metadata.modified().ok(),
    }))
}

fn read_regular(path: &Path, cap: u64, budget: &mut Budget) -> Result<RegularRead, Coverage> {
    let Some(Opened {
        file,
        len,
        modified,
    }) = open_regular(path, cap, budget)?
    else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    let read = file.take(len).read_to_end(&mut bytes);
    receipt::read(bytes.len());
    read.map_err(|_| Coverage::Unreadable("transcript unreadable".to_owned()))?;
    let actual = u64::try_from(bytes.len()).unwrap_or(len);
    if actual != len {
        return Err(Coverage::Unreadable(
            "transcript changed during read".to_owned(),
        ));
    }
    budget.refund_bytes(len.saturating_sub(actual));
    if budget.expired() {
        return Err(Coverage::Truncated);
    }
    Ok(Some((bytes, modified)))
}

/// A session meta for the Statistics store, under the same cap every reader of
/// one uses.
pub(crate) fn meta_bytes(
    path: &Path,
    budget: &mut Budget,
) -> Result<Vec<u8>, crate::stats::SourceGap> {
    bounded_bytes(path, SESSION_META_MAX_BYTES, budget)
}

/// One bounded whole file for the Statistics store, with [`read_regular`]'s own
/// checks: a link or special file never opens, and the file read is the file
/// checked. A file over `cap` and a spent budget both truncate there, so the
/// size tells them apart.
pub(crate) fn bounded_bytes(
    path: &Path,
    cap: u64,
    budget: &mut Budget,
) -> Result<Vec<u8>, crate::stats::SourceGap> {
    use crate::stats::SourceGap;
    match read_regular(path, cap, budget) {
        Ok(Some((bytes, _))) => Ok(bytes),
        Ok(None) => Err(SourceGap::Missing),
        Err(Coverage::Truncated) => Err(truncation_gap(path, cap)),
        Err(_) => Err(SourceGap::Unreadable),
    }
}

/// Why a bounded read of `path` stopped short: a file over `cap` is oversized,
/// any other truncation is a spent budget.
fn truncation_gap(path: &Path, cap: u64) -> crate::stats::SourceGap {
    use crate::stats::SourceGap;
    receipt::stat(1);
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: usage lstat names why a bounded read stopped"
    )]
    let size = std::fs::symlink_metadata(path).map(|meta| meta.len());
    if size.is_ok_and(|size| size > cap) {
        SourceGap::Oversized
    } else {
        SourceGap::Budget
    }
}

/// One bounded journal read: the file's device, inode and length, its
/// modification and status-change times (seconds, nanoseconds), and the bytes.
#[derive(Debug)]
pub(crate) struct JournalWindow {
    pub(crate) dev: u64,
    pub(crate) ino: u64,
    pub(crate) len: u64,
    pub(crate) mtime: (i64, i64),
    pub(crate) ctime: (i64, i64),
    pub(crate) bytes: Vec<u8>,
}

/// At most `max` bytes of the journal at `path` from `from`, with the file's
/// identity and change times from the same status: one bounded read for the
/// maintained statistics store, under [`open_regular`]'s own checks. A file
/// read is the file checked.
pub(crate) fn journal_window(
    path: &Path,
    from: u64,
    max: u64,
) -> Result<JournalWindow, crate::stats::SourceGap> {
    use crate::stats::SourceGap;
    use std::io::{Seek as _, SeekFrom};
    use std::os::unix::fs::MetadataExt as _;
    let mut budget = Budget::local(u64::MAX);
    let Opened { mut file, len, .. } = match open_regular(path, u64::MAX, &mut budget) {
        Ok(Some(opened)) => opened,
        Ok(None) => return Err(SourceGap::Missing),
        Err(Coverage::Truncated) => return Err(SourceGap::Budget),
        Err(_) => return Err(SourceGap::Unreadable),
    };
    receipt::stat(1);
    let identity = file.metadata().map_err(|_| SourceGap::Unreadable)?;
    let start = from.min(len);
    let take = max.min(len - start);
    file.seek(SeekFrom::Start(start))
        .map_err(|_| SourceGap::Unreadable)?;
    let mut bytes = Vec::new();
    let read = file.take(take).read_to_end(&mut bytes);
    receipt::read(bytes.len());
    read.map_err(|_| SourceGap::Unreadable)?;
    if u64::try_from(bytes.len()) != Ok(take) {
        return Err(SourceGap::Unreadable);
    }
    Ok(JournalWindow {
        dev: identity.dev(),
        ino: identity.ino(),
        len,
        mtime: (identity.mtime(), identity.mtime_nsec()),
        ctime: (identity.ctime(), identity.ctime_nsec()),
        bytes,
    })
}

/// One journal line handed to a sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line<'a> {
    /// The line's content: no LF, at most the cap.
    Text(&'a [u8]),
    /// A line longer than the cap, discarded without being held.
    Over,
}

/// How far one [`LineReader::pump`] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pump {
    /// The work was spent before the reader ended; call again.
    More,
    /// The reader ended: every byte it held, consumed.
    Done(u64),
}

/// A bounded, resumable line splitter over any buffered reader. A line is the
/// bytes up to the next LF, the LF excluded; a CR is content. A line of at most
/// `cap` content bytes is `Text`, a longer one is `Over`, and an unterminated
/// final line counts as a line. Each line is emitted once, only when its LF or
/// the end completes it. State lives here, so a pump may stop and resume at any
/// byte, in the middle of a line included.
pub struct LineReader<R: BufRead> {
    reader: R,
    cap: usize,
    pending: Vec<u8>,
    over: bool,
    consumed: u64,
}

impl<R: BufRead> LineReader<R> {
    #[must_use]
    pub const fn new(reader: R, cap: usize) -> Self {
        Self {
            reader,
            cap,
            pending: Vec::new(),
            over: false,
            consumed: 0,
        }
    }

    /// Consume at most `work` bytes (at least one), emit every line they
    /// complete, and keep the rest for the next call.
    ///
    /// # Errors
    ///
    /// The reader's own failure.
    pub fn pump(&mut self, work: u64, sink: &mut dyn FnMut(Line<'_>)) -> std::io::Result<Pump> {
        let mut left = work.max(1);
        while left > 0 {
            let buffer = self.reader.fill_buf()?;
            if buffer.is_empty() {
                if self.over {
                    sink(Line::Over);
                } else if !self.pending.is_empty() {
                    sink(Line::Text(&self.pending));
                }
                self.over = false;
                self.pending.clear();
                return Ok(Pump::Done(self.consumed));
            }
            let room = usize::try_from(left).map_or(buffer.len(), |left| left.min(buffer.len()));
            let window = &buffer[..room];
            let end = window.iter().position(|byte| *byte == b'\n');
            let body = end.map_or(window, |at| &window[..at]);
            if !self.over {
                if self.pending.len() + body.len() > self.cap {
                    self.over = true;
                    self.pending = Vec::new();
                } else {
                    Self::grow(&mut self.pending, self.cap, body.len());
                    self.pending.extend_from_slice(body);
                }
            }
            if end.is_some() {
                if self.over {
                    sink(Line::Over);
                } else {
                    sink(Line::Text(&self.pending));
                }
                self.over = false;
                if self.pending.capacity() > JOURNAL_BUFFER {
                    self.pending = Vec::new();
                } else {
                    self.pending.clear();
                }
            }
            let used = end.map_or(room, |at| at + 1);
            self.reader.consume(used);
            let used = u64::try_from(used).unwrap_or(u64::MAX);
            self.consumed = self.consumed.saturating_add(used);
            left = left.saturating_sub(used);
        }
        Ok(Pump::More)
    }

    /// Make room for `more` bytes without the buffer ever asking for more than
    /// `cap`: it doubles, but stops at the line cap the caller already checked.
    fn grow(pending: &mut Vec<u8>, cap: usize, more: usize) {
        let need = pending.len() + more;
        if need > pending.capacity() {
            let target = need.max(pending.capacity().saturating_mul(2));
            pending.reserve_exact(target.min(cap) - pending.len());
        }
    }
}

/// Every line of `reader` to `sink` in one go: [`LineReader`] with unbounded
/// work. The bytes consumed come back.
///
/// # Errors
///
/// The reader's own failure.
pub fn each_line<R: BufRead>(
    reader: &mut R,
    cap: usize,
    sink: &mut dyn FnMut(Line<'_>),
) -> std::io::Result<u64> {
    let mut lines = LineReader::new(reader, cap);
    match lines.pump(u64::MAX, sink)? {
        Pump::Done(read) => Ok(read),
        Pump::More => Ok(lines.consumed),
    }
}

/// The buffer a journal read holds beside its pending line.
const JOURNAL_BUFFER: usize = 64 * 1024;

#[cfg(unix)]
fn same_file(left: &std::fs::Metadata, right: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    left.dev() == right.dev() && left.ino() == right.ino()
}

#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    true
}

pub(crate) fn valid_id(id: Option<&str>) -> Option<String> {
    id.filter(|id| crate::archive::is_canonical_uuid(id))
        .map(str::to_owned)
}

fn epoch(time: SystemTime) -> Option<i64> {
    let seconds = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(seconds).ok()
}

fn newer(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    left.into_iter().chain(right).max()
}

#[derive(Debug, Clone, Copy)]
struct RowFacts {
    tool: ToolKind,
    observed_at: Option<i64>,
    retired: bool,
    approximate: bool,
}

fn priced_row(
    entry: &RosterEntry,
    model: String,
    tokens: Tokens,
    facts: RowFacts,
    book: &prices::Book,
    unpriced: &mut Vec<String>,
) -> SeatUsage {
    let usd_micro = book
        .price(&model)
        .and_then(|price| prices::cost(tokens, price));
    if usd_micro.is_none() && !unpriced.iter().any(|known| known == &model) {
        unpriced.push(model.clone());
    }
    SeatUsage {
        seat: if facts.retired {
            format!("{} (retired)", entry.name)
        } else {
            entry.name.clone()
        },
        slot: entry.slot.clone(),
        tool: facts.tool.as_str().to_owned(),
        model,
        tokens,
        usd_micro,
        observed_at: facts.observed_at,
        retired: facts.retired,
        coverage: Coverage::Read,
        approximate: facts.approximate,
        reason: None,
    }
}

fn unreadable(entry: &RosterEntry, tool: ToolKind, reason: &str, retired: bool) -> SeatUsage {
    gap_row(
        entry,
        tool,
        Coverage::Unreadable(reason.to_owned()),
        Some(reason),
        retired,
    )
}

/// A seat row that holds no usage: its coverage and the reason the code that
/// decided it gives. Only an unsupported tool has no reason.
fn gap_row(
    entry: &RosterEntry,
    tool: ToolKind,
    coverage: Coverage,
    reason: Option<&str>,
    retired: bool,
) -> SeatUsage {
    SeatUsage {
        seat: if retired {
            format!("{} (retired)", entry.name)
        } else {
            entry.name.clone()
        },
        slot: entry.slot.clone(),
        tool: tool.as_str().to_owned(),
        model: "?".to_owned(),
        tokens: Tokens::default(),
        usd_micro: None,
        observed_at: None,
        retired,
        coverage,
        approximate: false,
        reason: reason.map(str::to_owned),
    }
}

fn unsupported(entry: &RosterEntry, tool: ToolKind, retired: bool) -> SeatUsage {
    let mut row = gap_row(entry, tool, Coverage::Unsupported, None, retired);
    "n/a".clone_into(&mut row.model);
    row
}

fn total_of(seats: &[SeatUsage]) -> UsageTotal {
    let mut total = UsageTotal::default();
    for seat in seats {
        match seat.coverage {
            Coverage::Read | Coverage::Truncated => {
                total.tokens = total.tokens.saturating_add(seat.tokens);
                match seat.usd_micro {
                    Some(cost) => total.usd_micro = total.usd_micro.saturating_add(cost),
                    None => total.partial = true,
                }
                total.partial |= matches!(seat.coverage, Coverage::Truncated);
            }
            Coverage::Unreadable(_) | Coverage::Unlocated => total.partial = true,
            Coverage::Unsupported => {}
        }
    }
    total
}

#[derive(Debug, Clone, Default)]
struct RetiredScan {
    truncated: bool,
    legacy_unlocated: usize,
    legacy_names: Vec<String>,
    unmatched_births: Vec<String>,
    failure: Option<String>,
}

/// One retirement a journal records, as much of it as the row says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retirement {
    /// A row that locates the seat's transcript.
    Seat(RetiredSeat),
    /// A row that could locate its seat, past the [`RETIRED_LOCATE_MAX`] a
    /// session reads: the identity it gave, and nothing else kept.
    Capped {
        name: String,
        slot: String,
        tool: String,
    },
    /// A row that names a seat and cannot locate its transcript.
    Unlocated {
        name: String,
        slot: String,
        reason: &'static str,
    },
}

/// The fields a retire row carries to find its seat's transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetiredSeat {
    pub name: String,
    pub slot: String,
    pub tool: String,
    pub profile: String,
    pub config_home: String,
    pub config_home_base: String,
    pub reference: String,
}

/// What one pass over a session journal found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalScan {
    /// The retire rows that name a seat, in journal order.
    pub retirements: Vec<Retirement>,
    /// The names of the pre-summary retire rows: a name and nothing else.
    pub legacy: Vec<String>,
    /// The workers the journal's birth certificates name, one per distinct
    /// certificate, in journal order, that no LATER retire row accounts for.
    pub births: Vec<Born>,
    /// Rows over the row cap, skipped unread.
    pub overlong_rows: u64,
}

/// One worker a `worker-birth` certificate names: its identity and no more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Born {
    pub name: String,
    pub slot: String,
}

/// A `BufRead` that remembers the last byte it consumed.
struct LastByte<R> {
    inner: R,
    last: Option<u8>,
}

impl<R: BufRead> Read for LastByte<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(out)?;
        if let Some(at) = read.checked_sub(1) {
            self.last = out.get(at).copied().or(self.last);
        }
        Ok(read)
    }
}

impl<R: BufRead> BufRead for LastByte<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        if let Some(at) = amount.checked_sub(1)
            && let Ok(buffer) = self.inner.fill_buf()
        {
            self.last = buffer.get(at).copied().or(self.last);
        }
        self.inner.consume(amount);
    }
}

/// A journal row held back until the row after it proves it complete.
enum Held {
    Text(Vec<u8>),
    Over,
}

#[derive(Default)]
struct JournalFold {
    held: Option<Held>,
    scan: JournalScan,
    /// Rows kept whole, to read, whose tool has a transcript source: past
    /// [`RETIRED_LOCATE_MAX`] of them a further row keeps only its identity.
    seated: usize,
    births: Births,
}

/// The certificates of a journal so far, and which retire rows closed them.
#[derive(Default)]
struct Births {
    /// The ids kept, so a repeated certificate counts once.
    seen: HashSet<String>,
    /// Each certificate in journal order, and whether a later retire row
    /// accounts for it.
    list: Vec<(Born, bool)>,
    /// The certificates of one name and slot, and of one name, in journal
    /// order, as indexes into `list`. A certificate closed through the other
    /// queue is skipped when its turn comes.
    by_slot: HashMap<(String, String), VecDeque<usize>>,
    by_name: HashMap<String, VecDeque<usize>>,
}

impl Births {
    fn push(&mut self, id: String, born: Born) {
        if !self.seen.insert(id) {
            return;
        }
        let at = self.list.len();
        self.by_slot
            .entry((born.name.clone(), born.slot.clone()))
            .or_default()
            .push_back(at);
        self.by_name
            .entry(born.name.clone())
            .or_default()
            .push_back(at);
        self.list.push((born, false));
    }

    /// A retire row accounts for the earliest EARLIER certificate that is still
    /// open: of its name and slot when it has a valid slot, else of its name. A
    /// retire row before a certificate accounts for nothing of it.
    fn close(&mut self, name: &str, slot: Option<&str>) {
        let at = loop {
            let queue = match slot {
                Some(slot) => self.by_slot.get_mut(&(name.to_owned(), slot.to_owned())),
                None => self.by_name.get_mut(name),
            };
            match queue.and_then(VecDeque::pop_front) {
                Some(at) if self.list[at].1 => {}
                Some(at) => break at,
                None => return,
            }
        };
        self.list[at].1 = true;
    }

    fn open(self) -> Vec<Born> {
        self.list
            .into_iter()
            .filter(|(_, closed)| !closed)
            .map(|(born, _)| born)
            .collect()
    }
}

impl JournalFold {
    fn feed(&mut self, line: Line<'_>) {
        let next = match line {
            Line::Text(body) => Held::Text(body.to_vec()),
            Line::Over => Held::Over,
        };
        if let Some(previous) = self.held.replace(next) {
            self.apply(&previous);
        }
    }

    /// Settle the last row: complete only when the journal ended in LF, the
    /// rule [`crate::event_text::complete_prefix`] set for every reader.
    fn finish(mut self, terminated: bool) -> JournalScan {
        if terminated && let Some(last) = self.held.take() {
            self.apply(&last);
        }
        self.scan.births = self.births.open();
        self.scan
    }

    fn apply(&mut self, held: &Held) {
        match held {
            Held::Over => self.scan.overlong_rows = self.scan.overlong_rows.saturating_add(1),
            Held::Text(bytes) => self.row(bytes),
        }
    }

    /// Keep the identity a valid certificate names. A damaged or newer-version
    /// certificate, one without a name or slot, and a repeat of a kept id are
    /// no seat to count.
    fn birth(&mut self, event: &crate::events::Event) {
        let Some(Ok(crate::birth::Record::Birth(birth))) = crate::birth::decode(event) else {
            return;
        };
        let (Some(name), Some(slot)) = (birth.name, birth.slot) else {
            return;
        };
        if crate::config::is_agent_name(&name) && crate::requests::is_slot(&slot) {
            self.births.push(birth.birth, Born { name, slot });
        }
    }

    fn row(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let line = text.strip_suffix('\r').unwrap_or(&text);
        let Ok(event) = crate::events::Event::parse_line(line) else {
            return;
        };
        if event.action == crate::birth::BIRTH {
            self.birth(&event);
            return;
        }
        if event.action != "retire" {
            return;
        }
        let Some(name) = event
            .target
            .filter(|name| crate::config::is_agent_name(name))
        else {
            return;
        };
        if event.reference.is_none() && event.summary.is_none() {
            self.births.close(&name, None);
            self.scan.legacy.push(name);
            return;
        }
        let slot = event
            .target_slot
            .value()
            .filter(|slot| crate::requests::is_slot(slot))
            .map(str::to_owned);
        let fields = event.summary.as_deref().and_then(retired_fields);
        let reference = event
            .reference
            .filter(|id| crate::archive::is_canonical_uuid(id));
        let unlocated = |slot: Option<String>, reason: &'static str| Retirement::Unlocated {
            name: name.clone(),
            slot: slot.unwrap_or_else(|| "?".to_owned()),
            reason,
        };
        let retirement = match (fields, reference, slot) {
            (None, _, slot) => unlocated(slot, "retire record has no usable summary"),
            (Some(_), None, slot) => {
                unlocated(slot, "retire record names no valid conversation id")
            }
            (Some(_), Some(_), None) => unlocated(None, "retire record names no valid slot"),
            (Some((tool, profile, config_home, config_home_base)), Some(reference), Some(slot)) => {
                // Only a tool with a transcript source spends the locate
                // allowance and keeps the fields that locate a transcript. An
                // unsupported tool locates nothing, so its row keeps its identity
                // (name, slot, tool) and the empty rest, whatever the count.
                let reads = reads_transcripts(&tool);
                if !reads {
                    Retirement::Seat(RetiredSeat {
                        name: name.clone(),
                        slot,
                        tool,
                        profile: String::new(),
                        config_home: String::new(),
                        config_home_base: String::new(),
                        reference: String::new(),
                    })
                } else if self.seated >= RETIRED_LOCATE_MAX {
                    Retirement::Capped {
                        name: name.clone(),
                        slot,
                        tool,
                    }
                } else {
                    self.seated += 1;
                    Retirement::Seat(RetiredSeat {
                        name: name.clone(),
                        slot,
                        tool,
                        profile,
                        config_home,
                        config_home_base,
                        reference,
                    })
                }
            }
        };
        match &retirement {
            Retirement::Seat(RetiredSeat { name, slot, .. })
            | Retirement::Capped { name, slot, .. }
            | Retirement::Unlocated { name, slot, .. } => {
                self.births
                    .close(name, Some(slot.as_str()).filter(|slot| *slot != "?"));
            }
        }
        self.scan.retirements.push(retirement);
    }
}

/// Whether a seat of `tool` has a transcript source a session reads.
fn reads_transcripts(tool: &str) -> bool {
    !matches!(
        ToolKind::from_binary_name(tool).adapter().usage.source,
        UsageSource::Unsupported
    )
}

/// The retire rows of one session journal, streamed: memory is the row cap
/// plus, per retire row, its identity (name, slot, tool) and, for the first
/// [`RETIRED_LOCATE_MAX`] rows of a tool that has a transcript source, the
/// fields that locate the transcript. It is never the journal itself. A row over the cap is
/// counted and skipped; a final row without its LF is not a row yet and is
/// left out, as [`crate::event_text::complete_prefix`] leaves it out.
///
/// # Errors
///
/// The reader's own failure.
pub fn scan_journal<R: BufRead>(reader: R) -> std::io::Result<JournalScan> {
    let mut reader = LastByte {
        inner: reader,
        last: None,
    };
    let mut fold = JournalFold::default();
    each_line(&mut reader, EVENTS_ROW_MAX_BYTES, &mut |line| {
        fold.feed(line);
    })?;
    Ok(fold.finish(reader.last.is_none_or(|byte| byte == b'\n')))
}

/// Stream the journal at `path` through [`scan_journal`], under the same
/// checks every bounded read makes. No length refuses it: the retire rows are
/// the inventory of the retired seats, and an inventory that is refused names
/// none of them. The time is the journal's length; the memory is the row cap
/// plus one identity per retire row.
fn stream_journal(path: &Path, budget: &mut Budget) -> Result<Option<JournalScan>, Coverage> {
    let Some(Opened { file, len, .. }) = open_streamed(path, budget)? else {
        return Ok(None);
    };
    let mut reader = BufReader::with_capacity(JOURNAL_BUFFER, file.take(len));
    let scan = scan_journal(&mut reader)
        .map_err(|_| Coverage::Unreadable("events journal unreadable".to_owned()))?;
    receipt::read(usize::try_from(len).unwrap_or(usize::MAX));
    if reader.into_inner().limit() != 0 {
        return Err(Coverage::Unreadable(
            "events journal changed during read".to_owned(),
        ));
    }
    Ok(Some(scan))
}

fn add_retired(
    dir: &Path,
    inputs: &Inputs<'_>,
    budget: &mut Budget,
    seats: &mut Vec<SeatUsage>,
    unpriced: &mut Vec<String>,
) -> RetiredScan {
    let events = dir.join(crate::store::EVENTS);
    let journal = match stream_journal(&events, budget) {
        Ok(Some(journal)) => journal,
        Err(Coverage::Truncated) => {
            return RetiredScan {
                truncated: true,
                ..RetiredScan::default()
            };
        }
        Ok(None) => return RetiredScan::default(),
        Err(coverage) => {
            return RetiredScan {
                failure: Some(scan_failure_reason(coverage)),
                ..RetiredScan::default()
            };
        }
    };
    let live: Vec<(&str, &str)> = seats
        .iter()
        .filter(|seat| !seat.retired)
        .map(|seat| (seat.seat.as_str(), seat.slot.as_str()))
        .collect();
    let scan = RetiredScan {
        legacy_unlocated: journal.legacy.len(),
        unmatched_births: unmatched_births(&journal, &live),
        legacy_names: journal.legacy,
        failure: journal_failure(journal.overlong_rows),
        ..RetiredScan::default()
    };
    for retirement in journal.retirements {
        let retired = match retirement {
            Retirement::Unlocated { name, slot, reason } => {
                seats.push(unlocated_retired(&name, &slot, reason));
                continue;
            }
            Retirement::Capped { name, slot, tool } => {
                seats.push(capped_retired(
                    &name,
                    &slot,
                    ToolKind::from_binary_name(&tool),
                ));
                continue;
            }
            Retirement::Seat(retired) => retired,
        };
        let entry = retired.into_entry();
        let mut seat_budget = Budget::new();
        seats.extend(observe_entry(
            &entry,
            inputs,
            &mut seat_budget,
            unpriced,
            true,
            None,
        ));
    }
    scan
}

/// The names of the certified workers that nothing accounts for, in journal
/// order: the journal's certificates that no later retire row closed, less one
/// for each live seat of that name and slot, the latest such certificate. A seat
/// with several usage rows lists its name and slot once for each, and counts once.
fn unmatched_births(journal: &JournalScan, live: &[(&str, &str)]) -> Vec<String> {
    let mut accounted = vec![false; journal.births.len()];
    let mut seen = HashSet::new();
    for pair in live.iter().filter(|pair| seen.insert(**pair)) {
        if let Some(at) = journal
            .births
            .iter()
            .rposition(|born| (born.name.as_str(), born.slot.as_str()) == *pair)
        {
            accounted[at] = true;
        }
    }
    journal
        .births
        .iter()
        .zip(accounted)
        .filter(|(_, accounted)| !accounted)
        .map(|(born, _)| born.name.clone())
        .collect()
}

/// Why a journal scan left rows out, when it did.
fn journal_failure(overlong_rows: u64) -> Option<String> {
    let cap = EVENTS_ROW_MAX_BYTES / 1024;
    match overlong_rows {
        0 => None,
        1 => Some(format!(
            "1 journal row over the {cap} KiB row cap was skipped"
        )),
        rows => Some(format!(
            "{rows} journal rows over the {cap} KiB row cap were skipped"
        )),
    }
}

impl RetiredSeat {
    /// The roster entry the usage readers locate this seat's transcript by.
    fn into_entry(self) -> RosterEntry {
        RosterEntry {
            slot: self.slot,
            name: self.name,
            profile: Some(self.profile),
            // The retire summary predates the client row and names no
            // override; the recorded store below carries the attribution.
            client: RecordedClient::Missing,
            harness_session: Some(self.reference),
            config_home: if self.config_home.is_empty() {
                RecordedConfigHome::Missing
            } else {
                RecordedConfigHome::parse(&self.config_home)
            },
            config_home_base: if self.config_home_base.is_empty() {
                RecordedConfigHomeBase::Missing
            } else {
                RecordedConfigHomeBase::parse(&self.config_home_base)
            },
            binary: Some(self.tool),
            // A retired seat is attributed, not located: its target lives in
            // the retire event text, never in this struct.
            work_dir: RecordedWorkDir::Missing,
        }
    }
}

fn scan_failure_reason(coverage: Coverage) -> String {
    match coverage {
        Coverage::Unreadable(reason) => reason,
        Coverage::Truncated => "scan truncated".to_owned(),
        Coverage::Read | Coverage::Unsupported | Coverage::Unlocated => {
            "scan coverage unavailable".to_owned()
        }
    }
}

fn retired_fields(summary: &str) -> Option<(String, String, String, String)> {
    let rest = summary.strip_prefix("tool=")?;
    let (tool, rest) = rest.split_once(" profile=")?;
    let (profile, rest) = rest.split_once(" config_home=")?;
    let (config_home, config_home_base) = rest.rsplit_once(" config_home_base=")?;
    let kind = ToolKind::from_known_binary_name(tool)?;
    if !(crate::config::is_config_key(profile)
        || crate::meta::composed_profile(profile, Some(kind)))
        || [tool, profile, config_home, config_home_base]
            .into_iter()
            .any(|value| value.chars().any(char::is_control))
    {
        return None;
    }
    Some((
        tool.to_owned(),
        profile.to_owned(),
        config_home.to_owned(),
        config_home_base.to_owned(),
    ))
}

/// The row of a retired seat the journal names and the session does not read:
/// it is past the [`RETIRED_LOCATE_MAX`] transcripts one session locates.
fn capped_retired(name: &str, slot: &str, tool: ToolKind) -> SeatUsage {
    SeatUsage {
        seat: format!("{name} (retired)"),
        slot: slot.to_owned(),
        tool: tool.as_str().to_owned(),
        model: "?".to_owned(),
        tokens: Tokens::default(),
        usd_micro: None,
        observed_at: None,
        retired: true,
        coverage: Coverage::Truncated,
        approximate: false,
        reason: Some(format!(
            "not read: more than {RETIRED_LOCATE_MAX} retired seats in one journal"
        )),
    }
}

fn unlocated_retired(name: &str, slot: &str, reason: &str) -> SeatUsage {
    SeatUsage {
        seat: format!("{name} (retired)"),
        slot: slot.to_owned(),
        tool: "?".to_owned(),
        model: "?".to_owned(),
        tokens: Tokens::default(),
        usd_micro: None,
        observed_at: None,
        retired: true,
        coverage: Coverage::Unlocated,
        approximate: false,
        reason: Some(reason.to_owned()),
    }
}

/// Render the observation as a human table or stable JSON document.
#[must_use]
pub fn render(observation: &Observation, json: bool) -> String {
    if json {
        render_json(observation)
    } else {
        render_table(observation)
    }
}

/// Observe and render already-selected session inputs.
///
/// # Errors
///
/// Returns an I/O error when the supplied output stream cannot be written.
pub fn run(
    inputs: &Inputs<'_>,
    json: bool,
    out: &mut impl std::io::Write,
) -> crate::error::Result<u8> {
    write!(out, "{}", render(&observe(inputs), json))?;
    Ok(0)
}

enum TableLine {
    Cells(Vec<String>),
    Note(String),
}

fn render_table(observation: &Observation) -> String {
    let mut lines = vec![TableLine::Cells(
        [
            "session", "seat", "tool", "model", "in", "cache-w", "cache-r", "out", "usd", "age",
        ]
        .map(str::to_owned)
        .into(),
    )];
    for session in &observation.sessions {
        for seat in &session.seats {
            lines.push(TableLine::Cells(seat_cells(
                &session.name,
                seat,
                observation.now,
            )));
        }
        lines.push(TableLine::Cells(total_cells(&session.name, &session.total)));
        if session.retired_scan_truncated {
            lines.push(TableLine::Note(
                "retired seats: unread (events scan truncated)".to_owned(),
            ));
        }
        if let Some(reason) = &session.meta_scan_failure {
            lines.push(TableLine::Note(format!(
                "{}  seats: unread (session meta scan failed: {reason})",
                session.name
            )));
        }
        if let Some(reason) = &session.retired_scan_failure {
            lines.push(TableLine::Note(format!(
                "{}  retired seats: unread (events scan failed: {reason})",
                session.name
            )));
        }
        if session.legacy_retired_unlocated > 0 {
            lines.push(TableLine::Note(format!(
                "{}  retired: {} seats unlocated (legacy retire events)",
                session.name, session.legacy_retired_unlocated
            )));
            let names = session
                .legacy_retired_names
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            lines.extend(wrapped_names(
                &format!("{}  legacy retire events name: ", session.name),
                &names,
            ));
        }
        if !session.unmatched_births.is_empty() {
            lines.push(TableLine::Note(births_note(
                &session.name,
                &session.unmatched_births,
            )));
        }
        lines.extend(seat_notes(&session.name, &session.seats));
    }
    let fleet = observation
        .sessions
        .iter()
        .fold(UsageTotal::default(), |mut total, session| {
            total.tokens = total.tokens.saturating_add(session.total.tokens);
            total.usd_micro = total.usd_micro.saturating_add(session.total.usd_micro);
            total.partial |= session.total.partial;
            total
        });
    lines.push(TableLine::Cells(total_cells("fleet", &fleet)));
    for model in observation
        .unpriced
        .iter()
        .filter_map(|named| named.strip_suffix(PRIORITY_UNPRICED))
    {
        lines.push(TableLine::Note(format!(
            "{model}: priority tier (codex Fast mode) has no price; usd excludes it, totals partial"
        )));
    }
    aligned_table(lines)
}

/// How many unretired workers the table names; the JSON lists every one.
const BIRTH_NAMES_SHOWN: usize = 3;

/// The one table line for the workers a journal certifies and never retires:
/// their count, the first [`BIRTH_NAMES_SHOWN`] in journal order, and, when
/// more exist, how many are left out and where the full list is.
fn births_note(session: &str, births: &[String]) -> String {
    let shown = births
        .iter()
        .take(BIRTH_NAMES_SHOWN)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let note = format!(
        "{session}  retired: no retire row for {} worker births: {shown}",
        births.len()
    );
    match births.len().saturating_sub(BIRTH_NAMES_SHOWN) {
        0 => note,
        more => format!("{note}, +{more} more; full list: --json"),
    }
}

/// The width a seat note wraps at.
const NOTE_WIDTH: usize = 100;

/// `prefix` and the names joined by commas, wrapped at [`NOTE_WIDTH`]; every
/// line repeats the prefix, so each one says what it is about.
fn wrapped_names(prefix: &str, names: &[&str]) -> Vec<TableLine> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for name in names {
        if current.is_empty() {
            current = format!("{prefix}{name}");
        } else if current.chars().count() + 2 + name.chars().count() <= NOTE_WIDTH {
            current.push_str(", ");
            current.push_str(name);
        } else {
            lines.push(TableLine::Note(std::mem::replace(
                &mut current,
                format!("{prefix}{name}"),
            )));
        }
    }
    if !current.is_empty() {
        lines.push(TableLine::Note(current));
    }
    lines
}

/// What a seat row's reason says: the one its decision recorded, or, for a
/// row built without one, the coverage's own words.
fn seat_reason(seat: &SeatUsage) -> String {
    seat.reason.clone().unwrap_or_else(|| match &seat.coverage {
        Coverage::Unreadable(reason) => reason.clone(),
        Coverage::Truncated => READ_BUDGET.to_owned(),
        Coverage::Unlocated => "no transcript located".to_owned(),
        Coverage::Read | Coverage::Unsupported => String::new(),
    })
}

/// One note per distinct reason, naming every seat it covers.
fn seat_notes(session: &str, seats: &[SeatUsage]) -> Vec<TableLine> {
    let mut notes = Vec::new();
    let mut groups: Vec<(&str, String, Vec<&str>)> = Vec::new();
    for seat in seats {
        let reason = seat_reason(seat);
        // Only the generated leading clause belongs to history. The read
        // itself can name several causes separated by semicolons.
        let reason = if !seat.retired && reason.starts_with(PRIOR_PREFIX) {
            let (gap, cause) = reason.split_once("; ").unwrap_or((&reason, ""));
            notes.push(TableLine::Note(format!("{session}:{}: {gap}", seat.seat)));
            cause.to_owned()
        } else {
            reason
        };
        let kind = match seat.coverage {
            Coverage::Unreadable(_) => "unread",
            Coverage::Truncated => "partial",
            Coverage::Unlocated => "unlocated",
            Coverage::Read | Coverage::Unsupported => continue,
        };
        if let Some(group) = groups
            .iter_mut()
            .find(|group| group.0 == kind && group.1 == reason)
        {
            group.2.push(&seat.seat);
        } else {
            groups.push((kind, reason, vec![&seat.seat]));
        }
    }
    for (kind, reason, names) in groups {
        notes.extend(wrapped_names(
            &format!("{session}  {kind} ({reason}): "),
            &names,
        ));
    }
    notes
}

fn seat_cells(session: &str, seat: &SeatUsage, now: i64) -> Vec<String> {
    let (input, write, read, output) = token_cells(seat);
    let usd = seat.usd_micro.map_or_else(
        || {
            if seat.coverage == Coverage::Unsupported {
                "n/a".to_owned()
            } else {
                "?".to_owned()
            }
        },
        dollars,
    );
    let observed = if seat.coverage == Coverage::Unsupported {
        "n/a".to_owned()
    } else {
        seat.observed_at
            .map_or_else(|| "?".to_owned(), |at| age(now.saturating_sub(at)))
    };
    let model = if seat.approximate {
        format!("~{}", seat.model)
    } else {
        seat.model.clone()
    };
    vec![
        session.to_owned(),
        seat.seat.clone(),
        seat.tool.clone(),
        model,
        input,
        write,
        read,
        output,
        usd,
        observed,
    ]
}

fn total_cells(label: &str, total: &UsageTotal) -> Vec<String> {
    let marker = if total.partial { " (partial)" } else { "" };
    vec![
        label.to_owned(),
        "total".to_owned(),
        "-".to_owned(),
        "-".to_owned(),
        human(total.tokens.input),
        human(total.tokens.cache_write),
        human(total.tokens.cache_read),
        human(total.tokens.output),
        format!("{}{marker}", dollars(total.usd_micro)),
        "-".to_owned(),
    ]
}

fn aligned_table(lines: Vec<TableLine>) -> String {
    let mut widths = [0_usize; 10];
    for row in lines.iter().filter_map(|line| match line {
        TableLine::Cells(row) => Some(row),
        TableLine::Note(_) => None,
    }) {
        for (column, value) in row.iter().enumerate() {
            if let Some(width) = widths.get_mut(column) {
                *width = (*width).max(value.chars().count());
            }
        }
    }
    let mut out = String::new();
    for line in lines {
        match line {
            TableLine::Cells(row) => {
                for (column, value) in row.iter().enumerate() {
                    if column > 0 {
                        out.push_str("  ");
                    }
                    out.push_str(value);
                    if column + 1 < row.len() {
                        out.extend(std::iter::repeat_n(
                            ' ',
                            widths
                                .get(column)
                                .copied()
                                .unwrap_or_default()
                                .saturating_sub(value.chars().count()),
                        ));
                    }
                }
                out.push('\n');
            }
            TableLine::Note(note) => {
                out.push_str(&note);
                out.push('\n');
            }
        }
    }
    out
}

fn token_cells(seat: &SeatUsage) -> (String, String, String, String) {
    match seat.coverage {
        Coverage::Read => (
            human(seat.tokens.input),
            human(seat.tokens.cache_write),
            human(seat.tokens.cache_read),
            human(seat.tokens.output),
        ),
        // The usage read before the gap is real but approximate: show it with
        // the mark. A skipped record can change a total and a token split
        // alike, so the figure is neither a floor nor a ceiling.
        Coverage::Truncated if seat.approximate => (
            format!("{}~", human(seat.tokens.input)),
            format!("{}~", human(seat.tokens.cache_write)),
            format!("{}~", human(seat.tokens.cache_read)),
            format!("{}~", human(seat.tokens.output)),
        ),
        Coverage::Unsupported => (
            "n/a".to_owned(),
            "n/a".to_owned(),
            "n/a".to_owned(),
            "n/a".to_owned(),
        ),
        Coverage::Unreadable(_) | Coverage::Unlocated | Coverage::Truncated => (
            "?".to_owned(),
            "?".to_owned(),
            "?".to_owned(),
            "?".to_owned(),
        ),
    }
}

fn human(value: u64) -> String {
    if value >= 1_000_000 {
        let tenths = (u128::from(value) + 50_000) / 100_000;
        format!("{}.{:01}M", tenths / 10, tenths % 10)
    } else if value >= 1_000 {
        format!("{}k", value / 1_000)
    } else {
        value.to_string()
    }
}

fn dollars(micro: u64) -> String {
    let cents = (u128::from(micro) + 5_000) / 10_000;
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn age(delta: i64) -> String {
    if delta < 60 {
        format!("{}s", delta.max(0))
    } else if delta < 3_600 {
        format!("{}m", delta / 60)
    } else {
        format!("{}h", delta / 3_600)
    }
}

fn render_json(observation: &Observation) -> String {
    let sessions = observation.sessions.iter().map(session_json).collect();
    let fleet = observation
        .sessions
        .iter()
        .fold(UsageTotal::default(), |mut total, session| {
            total.tokens = total.tokens.saturating_add(session.total.tokens);
            total.usd_micro = total.usd_micro.saturating_add(session.total.usd_micro);
            total.partial |= session.total.partial;
            total
        });
    let root = crate::json::Value::obj([
        ("now", crate::json::Value::Num(observation.now)),
        ("sessions", crate::json::Value::Arr(sessions)),
        ("fleet_input_tokens", json_u64(fleet.tokens.input)),
        (
            "fleet_cache_write_tokens",
            json_u64(fleet.tokens.cache_write),
        ),
        ("fleet_cache_read_tokens", json_u64(fleet.tokens.cache_read)),
        ("fleet_output_tokens", json_u64(fleet.tokens.output)),
        ("fleet_usd_micro", json_u64(fleet.usd_micro)),
        ("fleet_partial", crate::json::Value::Bool(fleet.partial)),
        (
            "unpriced",
            crate::json::Value::Arr(
                observation
                    .unpriced
                    .iter()
                    .map(crate::json::Value::str)
                    .collect(),
            ),
        ),
    ]);
    format!("{}\n", root.render())
}

fn session_json(session: &SessionUsage) -> crate::json::Value {
    crate::json::Value::obj([
        ("name", crate::json::Value::str(&session.name)),
        (
            "seats",
            crate::json::Value::Arr(session.seats.iter().map(seat_json).collect()),
        ),
        ("total_input_tokens", json_u64(session.total.tokens.input)),
        (
            "total_cache_write_tokens",
            json_u64(session.total.tokens.cache_write),
        ),
        (
            "total_cache_read_tokens",
            json_u64(session.total.tokens.cache_read),
        ),
        ("total_output_tokens", json_u64(session.total.tokens.output)),
        ("total_usd_micro", json_u64(session.total.usd_micro)),
        ("partial", crate::json::Value::Bool(session.total.partial)),
        (
            "retired_scan_truncated",
            crate::json::Value::Bool(session.retired_scan_truncated),
        ),
        (
            "legacy_retired_unlocated",
            json_usize(session.legacy_retired_unlocated),
        ),
        (
            "legacy_retired_names",
            crate::json::Value::Arr(
                session
                    .legacy_retired_names
                    .iter()
                    .map(crate::json::Value::str)
                    .collect(),
            ),
        ),
        (
            "unmatched_births",
            crate::json::Value::Arr(
                session
                    .unmatched_births
                    .iter()
                    .map(crate::json::Value::str)
                    .collect(),
            ),
        ),
        (
            "meta_scan_failure",
            session
                .meta_scan_failure
                .as_ref()
                .map_or(crate::json::Value::Null, crate::json::Value::str),
        ),
        (
            "retired_scan_failure",
            session
                .retired_scan_failure
                .as_ref()
                .map_or(crate::json::Value::Null, crate::json::Value::str),
        ),
    ])
}

fn seat_json(seat: &SeatUsage) -> crate::json::Value {
    crate::json::Value::obj([
        ("seat", crate::json::Value::str(&seat.seat)),
        ("slot", crate::json::Value::str(&seat.slot)),
        ("tool", crate::json::Value::str(&seat.tool)),
        ("model", crate::json::Value::str(&seat.model)),
        ("input_tokens", json_u64(seat.tokens.input)),
        ("cache_write_tokens", json_u64(seat.tokens.cache_write)),
        ("cache_read_tokens", json_u64(seat.tokens.cache_read)),
        ("output_tokens", json_u64(seat.tokens.output)),
        (
            "usd_micro",
            seat.usd_micro.map_or(crate::json::Value::Null, json_u64),
        ),
        (
            "observed_at",
            seat.observed_at
                .map_or(crate::json::Value::Null, crate::json::Value::Num),
        ),
        (
            "coverage",
            crate::json::Value::str(coverage_name(&seat.coverage)),
        ),
        (
            "coverage_reason",
            match (&seat.reason, &seat.coverage) {
                (Some(reason), _) | (None, Coverage::Unreadable(reason)) => {
                    crate::json::Value::str(reason)
                }
                _ => crate::json::Value::Null,
            },
        ),
        ("retired", crate::json::Value::Bool(seat.retired)),
        ("approximate", crate::json::Value::Bool(seat.approximate)),
    ])
}

fn json_u64(value: u64) -> crate::json::Value {
    i64::try_from(value).map_or_else(
        |_| crate::json::Value::Raw(value.to_string()),
        crate::json::Value::Num,
    )
}

fn json_usize(value: usize) -> crate::json::Value {
    i64::try_from(value).map_or(
        crate::json::Value::Raw(value.to_string()),
        crate::json::Value::Num,
    )
}

fn coverage_name(coverage: &Coverage) -> &'static str {
    match coverage {
        Coverage::Read => "read",
        Coverage::Unreadable(_) => "unreadable",
        Coverage::Unsupported => "unsupported",
        Coverage::Unlocated => "unlocated",
        Coverage::Truncated => "truncated",
    }
}

/// Roots and clock for the price-independent hourly observation.
pub struct HourlyInputs<'a> {
    pub home: Option<&'a Path>,
    pub sessions: &'a [SessionInput],
    pub now: i64,
}
/// Observe current conversations only; predecessor history stays excluded.
#[must_use]
pub fn observe_hourly(inputs: &HourlyInputs<'_>) -> hourly::Observation {
    let mut left = 512 * 1024 * 1024;
    let mut observation = hourly::Observation {
        now: inputs.now,
        sessions: Vec::new(),
        exclusions: Vec::new(),
    };
    let inventory = hourly_inventory(inputs, &mut observation.exclusions);
    for (session, entry, retired, source, key, prior) in &inventory {
        let codex = *source == UsageSource::CodexRollout;
        let conflict = key.is_some() && inventory.iter().filter(|r| r.4 == *key).count() > 1;
        let scan = if conflict {
            hourly::Scan::failed(32, codex)
        } else {
            let result = key
                .as_ref()
                .ok_or(Coverage::Unsupported)
                .and_then(|(root, id)| hourly_source(root, id, *source, &mut left, inputs.now));
            result.unwrap_or_else(|coverage| hourly::Scan::failed(hourly_code(&coverage), codex))
        };
        let reason = scan.failure();
        if let Some(reason) = &reason {
            observation
                .exclusions
                .push(format!("{session}:{}: {reason}", entry.name));
        }
        if *prior > 0 {
            let gap = predecessor_gap(*prior);
            observation
                .exclusions
                .push(format!("{session}:{}: {gap}", entry.name));
        }
        let row = scan
            .finish(inputs.now)
            .seat(entry, *retired, *prior, reason, inputs.now);
        if observation.sessions.last().is_none_or(|r| r.0 != *session) {
            observation.sessions.push((session.clone(), Vec::new()));
        }
        if let Some((_, seats)) = observation.sessions.last_mut() {
            seats.push(row);
        }
        if *source != UsageSource::Unsupported {
            let caveat = if codex {
                "Codex internal subagents not read; inclusion unknown"
            } else {
                "Claude parent replay outside parent tail unmeasured"
            };
            observation.exclusions.push(caveat.to_owned());
        }
    }
    observation.exclusions.sort();
    observation.exclusions.dedup();
    observation
}
const HOURLY_TAIL: u64 = 64 * 1024 * 1024;
fn hourly_source(
    root: &Path,
    id: &str,
    source: UsageSource,
    left: &mut u64,
    now: i64,
) -> Result<hourly::Scan, Coverage> {
    let mut budget = Budget::new();
    let unreadable = || Coverage::Unreadable("unreadable transcript".to_owned());
    match source {
        UsageSource::CodexRollout => {
            let file =
                rollout_read(find_codex_rollout(root, id, &mut budget))?.ok_or_else(unreadable)?;
            let mut scan = hourly::Scan::default();
            for part in file.earlier.iter().chain([&file]) {
                let transcript = if rollout_segment(part.path(), id) == Some("") {
                    hourly::Transcript::Codex
                } else {
                    hourly::Transcript::CodexEdit
                };
                let (bytes, boundary, whole) = hourly_tail(part.path(), part.metadata(), left)?;
                let next = hourly::scan(&bytes, boundary, whole, now, transcript);
                scan.merge(next, &std::collections::HashSet::new());
            }
            Ok(scan)
        }
        UsageSource::ClaudeTranscripts => {
            let found = locate_claude(root, id, &mut budget, true)?;
            let parent = found.parent.ok_or_else(unreadable)?;
            let mut scan = {
                let (bytes, boundary, whole) = hourly_tail(&parent.path, &parent.metadata, left)?;
                hourly::parse(&bytes, boundary, whole, now, false)
            };
            let ids = scan.ids();
            let mut children = found.sidechains;
            children.sort_by(|a, b| a.path.cmp(&b.path));
            for child in children {
                let child = match hourly_tail(&child.path, &child.metadata, left) {
                    Ok((bytes, boundary, whole)) => {
                        hourly::parse(&bytes, boundary, whole, now, false)
                    }
                    Err(coverage) => hourly::Scan::failed(hourly_code(&coverage), false),
                };
                scan.merge(child, &ids);
            }
            Ok(scan)
        }
        UsageSource::Unsupported => Err(Coverage::Unsupported),
    }
}
fn hourly_tail(
    path: &Path,
    metadata: &std::fs::Metadata,
    left: &mut u64,
) -> Result<(Vec<u8>, bool, bool), Coverage> {
    use std::io::{Seek as _, SeekFrom};
    let unreadable = || Coverage::Unreadable("unreadable transcript".to_owned());
    let mut file = checked_transcript(path, metadata)?;
    let planned = metadata.len().min(HOURLY_TAIL);
    if !claim_transcript(Some(left), planned) {
        return Err(Coverage::Truncated);
    }
    let mut budget = Budget::local(HOURLY_TAIL);
    if !budget.reserve_bytes(planned) {
        return Err(unreadable());
    }
    file.seek(SeekFrom::Start(metadata.len() - planned))
        .map_err(|_| unreadable())?;
    let mut bytes = Vec::with_capacity(usize::try_from(planned).unwrap_or(0));
    file.take(planned)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if u64::try_from(bytes.len()).ok() != Some(planned) {
        return Err(unreadable());
    }
    let whole = metadata.len() <= HOURLY_TAIL;
    let boundary = whole || bytes.first() == Some(&b'\n');
    Ok((bytes, boundary, whole))
}

type HourlySeat = (
    String,
    RosterEntry,
    bool,
    UsageSource,
    Option<(PathBuf, String)>,
    usize,
);
fn hourly_inventory(inputs: &HourlyInputs<'_>, exclusions: &mut Vec<String>) -> Vec<HourlySeat> {
    let mut inventory = Vec::new();
    let mut sessions = inputs.sessions.iter().collect::<Vec<_>>();
    sessions.sort_by_key(|s| &s.name);
    for session in sessions {
        let mut budget = Budget::new();
        let Ok(meta) = read_meta(&session.path, &mut budget) else {
            exclusions.push(format!("{}: unreadable meta", session.name));
            continue;
        };
        let mut seats = profile_current(&meta, inputs.now);
        let mut audit = crate::profile_view::Audit::default();
        if let Ok(Some((bytes, _))) = read_regular(
            &session.path.join(crate::store::EVENTS),
            EVENTS_MAX_BYTES,
            &mut budget,
        ) {
            profile_retired(&bytes, &session.name, &mut seats, &mut audit);
        }
        exclusions.extend(audit.gaps);
        seats.sort_by(|a, b| (&a.0.slot, &a.0.name, a.3).cmp(&(&b.0.slot, &b.0.name, b.3)));
        for (entry, _, _, retired) in seats {
            let source = ToolKind::from_binary_name(entry.binary.as_deref().unwrap_or(""))
                .adapter()
                .usage
                .source;
            let key = source_for(&entry, source, inputs.home)
                .ok()
                .zip(valid_id(entry.harness_session.as_deref()));
            let prior = if retired {
                0
            } else {
                meta.harness_session_prior(&entry.slot).len()
            };
            if !inventory.iter().any(|r: &HourlySeat| {
                r.0 == session.name
                    && r.1.slot == entry.slot
                    && r.1.name == entry.name
                    && r.2 == retired
                    && r.4 == key
            }) {
                inventory.push((session.name.clone(), entry, retired, source, key, prior));
            }
        }
    }
    inventory
}

fn hourly_code(coverage: &Coverage) -> u8 {
    match coverage {
        Coverage::Truncated => 8,
        _ => 16,
    }
}

#[cfg(test)]
#[path = "usage_birth_spec.rs"]
mod birth_spec;

#[cfg(test)]
#[path = "usage_linecap_spec.rs"]
mod linecap_spec;

#[cfg(test)]
mod r3c_id_spec {
    #[test]
    fn r3c_valid_id_refuses_empty_and_preserves_uuid_grammar() {
        assert_eq!(super::valid_id(None), None);
        for id in [
            "",
            "not-a-uuid",
            "0199C0DE-1234-4890-abcd-ef0123456789",
            "0199c0de-1234-4890-abcd-ef012345678",
            "../0199c0de-1234-4890-abcd-ef0123456789",
        ] {
            assert_eq!(super::valid_id(Some(id)), None, "{id:?}");
        }
        let id = "0199c0de-1234-4890-abcd-ef0123456789";
        assert_eq!(super::valid_id(Some(id)).as_deref(), Some(id));
    }
}

#[cfg(test)]
#[path = "usage_journal_spec.rs"]
mod journal_spec;
