//! `ae rename [old] <new>` — the whole rename, under lifecycle locking.
//!
//! A session name is five things at once: a tmux session, a directory under
//! `<AE_HOME>/sessions`, the `session=` row in its meta, part of the
//! `.lifecycle.<name>.lock` filename, and the text in the status bar. A live
//! rename moves those together or refuses; a stopped rename converges them
//! through a recoverable transaction (durable intent, ordered moves, checked
//! assets, durable result) that a proved retry completes after interruption.
//! Either way every check that reads state it then mutates happens INSIDE
//! the lock rather than in front of it.
//!
//! The orchestrator seat renames another session only in the bound form
//! (`--expect-uuid`), which proves the session uuid, every seat's declaration
//! and the live incarnation under both locks and then reuses the same live
//! publication and stopped transaction (the `bound` submodule).

use std::io::Write;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::inventory::ServerId;
use crate::lifecycle::aliases;
use crate::meta::Selector;
use crate::session_tmux::{Op, argv};
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::transport;

mod bound;

pub(crate) use bound::{bound_form, own_session_refusal};

/// The usage, both lines.
pub const USAGE: &str = "Usage: ae rename [old-name] <new-name>";

/// The second usage line, printed only for the one-operand form: it explains
/// why the old name was needed.
pub const USAGE_INSIDE: &str =
    "(Run inside an ae tmux session to rename it without specifying the old name.)";

// ---- Slice-A crash seam ---------------------------------------------------
//
// One CHECKOUT-only variable: `AE_TEST_RENAME_CRASH_AT`. Exact ASCII grammar:
// `after-intent|after-work-move|after-state-move|after-meta|after-assets|
// after-result`. Absent disables; an unknown, empty or combined value refuses
// before rename side effects in CHECKOUT. The use-site activation checks
// `shape::current().honours_environment()` BEFORE any environment read, so an
// installed core never reads the variable and its normal entry ignores even an
// invalid ambient value. Inventory change: one AGENTS.md environment-door row
// only; `src/l1_platform/doors.rs` and `tests/it/doors.rs` are untouched by this seam.
// Each armed value parks at most 60 seconds past its committed facts (the
// ceiling is pinned by the A2 park test), then exits terminally with the
// existing `EXIT_FAILED`/1
// and the exact `rename-crash-timeout: <value>` diagnostic, executing zero
// later rename/result steps. No new product `Command` site, no timeout knob,
// no public flag.
pub(crate) const CRASH_VAR: &str = "AE_TEST_RENAME_CRASH_AT";

/// The closed boundary grammar: committed facts, not sequence positions (the
/// settled stopped order is durable intent → git/full work move → state-dir
/// move → coherent meta → checked assets → durable result/complete).
pub(crate) const CRASH_BOUNDARIES: [&str; 6] = [
    "after-intent",
    "after-work-move",
    "after-state-move",
    "after-meta",
    "after-assets",
    "after-result",
];

/// Whether `value` is exactly one armed boundary.
#[must_use]
pub(crate) fn is_crash_boundary(value: &str) -> bool {
    CRASH_BOUNDARIES.contains(&value)
}

/// What the crash gate decided, before any rename side effect.
enum CrashGate {
    /// Proceed, unarmed (installed, or the variable absent in CHECKOUT).
    Proceed(Option<String>),
    /// Refused: the diagnostic is already on `err`.
    Refuse,
}

/// Validate the crash-seam grammar before any rename side effect.
///
/// The shape check runs BEFORE the environment read: an installed core takes
/// the unarmed path without reading the variable at all.
fn crash_gate(err: &mut impl Write) -> crate::error::Result<CrashGate> {
    if !crate::shape::current().honours_environment() {
        return Ok(CrashGate::Proceed(None));
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the CHECKOUT-only rename crash seam reads its closed-grammar variable at its rename use site, after the honours_environment gate — see AGENTS.md"
    )]
    let raw = std::env::var_os(CRASH_VAR);
    let Some(raw) = raw else {
        return Ok(CrashGate::Proceed(None));
    };
    let value = raw.to_string_lossy().into_owned();
    if is_crash_boundary(&value) {
        return Ok(CrashGate::Proceed(Some(value)));
    }
    writeln!(
        err,
        "Error: {CRASH_VAR}='{value}' is not a rename crash boundary (want exactly one of: {}). Nothing was renamed.",
        CRASH_BOUNDARIES.join(", ")
    )?;
    Ok(CrashGate::Refuse)
}

/// `rename [old] <new>` — the whole operation.
///
/// # Errors
///
/// Propagates a write failure on the caller's streams.
pub fn run(
    root: &Path,
    tail: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    run_as(root, tail, None, out, err)
}

/// `rename [old] <new>` as the entry ran it, on the entry's ONE reading of
/// the calling pane. An ordinary agent seat that its gate admitted, because
/// the old name was the seat's own session, must still own that session
/// under the source's lifecycle lock, in the plain and the bound form,
/// before any effect. The bound form judges permission, its own-session
/// checks and its audit on the same reading and class.
///
/// # Errors
///
/// Propagates a write failure on the caller's streams.
#[allow(
    clippy::too_many_lines,
    reason = "one ordered rename entry: grammar, caller class, ownership, actor and the locked rename read top to bottom"
)]
pub(crate) fn run_as(
    root: &Path,
    tail: &[String],
    entry: Option<&Entry>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let seat = entry.and_then(Entry::seat);
    let bound = match bound_form(tail) {
        None => None,
        Some(Ok(request)) => Some(request),
        Some(Err(line)) => {
            writeln!(err, "Error: {line}")?;
            writeln!(err, "{}", bound::USAGE)?;
            return Ok(EXIT_USAGE);
        }
    };
    let (old, new) = match (&bound, tail) {
        (Some(request), _) => (request.old.clone(), request.new.clone()),
        (None, [old, new]) => (old.clone(), new.clone()),
        (None, [new]) => {
            let Some(old) = current_session(root) else {
                writeln!(err, "{USAGE}")?;
                writeln!(err, "{USAGE_INSIDE}")?;
                return Ok(EXIT_USAGE);
            };
            (old, new.clone())
        }
        _ => {
            writeln!(err, "{USAGE}")?;
            return Ok(EXIT_USAGE);
        }
    };

    // The TARGET is a creation boundary, so it takes the one grammar — not a
    // separator blacklist, which accepted `has space` and persisted a session
    // every later launch refused.
    if !crate::lifecycle::name_is_valid(&new) {
        writeln!(err, "Error: invalid session name '{new}'.")?;
        writeln!(
            err,
            "       Names must match {} — start with a letter or digit,",
            crate::session_launch::name::SESSION_NAME_GRAMMAR
        )?;
        writeln!(
            err,
            "       then letters, digits, '_' or '-', up to 128 characters."
        )?;
        return Ok(EXIT_FAILED);
    }

    // The same class the launch refuses, at the other place a session name is
    // CREATED: a rename onto a routed word would leave a session `ae <word>`
    // can never reach again.
    if crate::entry::name_is_routed_verb(&new) {
        writeln!(err, "{}", crate::entry::routed_verb_refusal(&new))?;
        return Ok(EXIT_USAGE);
    }
    // A near-miss word is no new name either; the same-name no-op below is not a
    // new name, so a session already carrying one is left alone.
    if old != new
        && let Some(refusal) = crate::entry::near_miss_refusal(&new)
    {
        writeln!(err, "{refusal}")?;
        return Ok(EXIT_USAGE);
    }
    if !crate::lifecycle::name_is_usable(root, &old) {
        writeln!(
            err,
            "Error: session name '{old}' cannot be used to reach a session."
        )?;
        return Ok(EXIT_FAILED);
    }
    if let Some(line) = spelling_refusal(root, &old, &new) {
        return refuse(err, &line);
    }
    // The bound form reads every node itself, under both locks, and never
    // reclaims an alias at the new name.
    if let Some(request) = bound {
        let CrashGate::Proceed(crash) = crash_gate(err)? else {
            return Ok(EXIT_FAILED);
        };
        return bound::run(root, &request, crash.as_deref(), entry, tail, out, err);
    }
    let sessions = crate::lifecycle::sessions_dir(root);
    for name in [&old, &new] {
        let dir = sessions.join(name);
        if is_symlink(&dir) && (name == &old || crate::lifecycle::aliases::target(&dir).is_none()) {
            writeln!(
                err,
                "Error: the session path for '{name}' is a symlink; refusing to rename through it."
            )?;
            return Ok(EXIT_FAILED);
        }
    }

    // The crash-seam grammar is validated before any rename side effect. An
    // armed value is carried into the locked operation; a no-op (below) never
    // emits a boundary for it.
    let CrashGate::Proceed(crash) = crash_gate(err)? else {
        return Ok(EXIT_FAILED);
    };

    // A0: the same name is a validated no-op under ONE lock. Taking the two
    // name-sorted locks below would open the same lockfile twice, wait out
    // the lock bound, and report another lifecycle operation.
    if old == new {
        return same_name_noop(root, &old, out, err);
    }

    // BOTH lifecycle locks, taken in name-sorted order.
    let (first, second) = if old < new {
        (&old, &new)
    } else {
        (&new, &old)
    };
    let held = crate::lifecycle::lock(root, first)
        .and_then(|one| crate::lifecycle::lock(root, second).map(|two| (one, two)));
    let Ok(pair) = held else {
        writeln!(
            err,
            "Error: another lifecycle operation (start/resume/stop/end) is in progress for '{old}' or '{new}' — retry shortly. Nothing was renamed."
        )?;
        return Ok(EXIT_FAILED);
    };
    if let Some(seat) = seat.as_ref()
        && !owns(root, &old, seat)
    {
        drop(pair);
        return Ok(seat_refusal(root, &old, seat, tail, err)?);
    }
    let actor = entry.map_or_else(|| "human".to_owned(), Entry::actor);
    locked_as(root, &old, &new, (crash.as_deref(), &actor), out, err)
}

/// The entry's ONE reading of the calling pane, carried into the rename.
pub(crate) struct Entry {
    /// The pane as tmux reported it and the server it was read on; `None`
    /// outside tmux.
    pub(crate) seen: Option<(crate::tmux::ObservedViewer, ServerId)>,
    /// The class the entry gate judged from that reading; `None` without a
    /// reading or a state root.
    pub(crate) class: Option<crate::relay::SeatClass>,
}

impl Entry {
    /// The actor the lifecycle journals name for this caller: the agent
    /// seat's display name (else `slot:<slot>`), or `human` for the owner's
    /// own terminal and for any pane that is not an agent seat.
    pub(crate) fn actor(&self) -> String {
        self.seat()
            .as_ref()
            .map_or_else(|| "human".to_owned(), crate::session_launch::seat_actor)
    }

    /// The ordinary agent seat the reading names, if it is one.
    pub(crate) fn seat(&self) -> Option<crate::relay::PaneIdentity> {
        let Some(crate::relay::SeatClass::Ordinary(pane)) = &self.class else {
            return None;
        };
        match crate::session_launch::LaunchCaller::of(pane.clone()) {
            crate::session_launch::LaunchCaller::Seat(seat) => Some(seat),
            _ => None,
        }
    }
}

/// Whether `old` is still the ordinary agent seat's own session, read under
/// the source's lifecycle lock.
fn owns(root: &Path, old: &str, seat: &crate::relay::PaneIdentity) -> bool {
    crate::session_launch::is_own(&crate::lifecycle::sessions_dir(root).join(old), seat)
}

/// The refusal of an ordinary agent seat whose rename names a session that
/// is no longer its own (another session took the name while the rename
/// waited): the entry gate's refusal, with its one row in the seat's own
/// record. The caller released both lifecycle locks first, because that row
/// takes the seat's own lifecycle lock.
fn seat_refusal(
    root: &Path,
    old: &str,
    seat: &crate::relay::PaneIdentity,
    tail: &[String],
    err: &mut impl Write,
) -> std::io::Result<u8> {
    let words: Vec<String> = std::iter::once("rename".to_owned())
        .chain(tail.iter().cloned())
        .collect();
    let sessions = crate::lifecycle::sessions_dir(root);
    crate::session_launch::refuse_lifecycle(&sessions, old, seat, "rename", &words, err)
}

/// A0: `rename x x` validates the source under a single lock and reports an
/// explicit no-op. No second lock, no transaction, no restart, no crash-seam
/// attestation.
fn same_name_noop(
    root: &Path,
    name: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let held = crate::lifecycle::lock(root, name);
    let Ok(_held) = held else {
        writeln!(
            err,
            "Error: another lifecycle operation (start/resume/stop/end) is in progress for '{name}' — retry shortly. Nothing was renamed."
        )?;
        return Ok(EXIT_FAILED);
    };
    let sessions = crate::lifecycle::sessions_dir(root);
    let dir = sessions.join(name);
    if is_symlink(&dir) {
        writeln!(
            err,
            "Error: the session path for '{name}' is a symlink; refusing to rename through it."
        )?;
        return Ok(EXIT_FAILED);
    }
    if !crate::lifecycle::dir_exists(&dir) {
        writeln!(
            err,
            "Error: session '{name}' does not exist. Nothing was renamed."
        )?;
        return Ok(EXIT_FAILED);
    }
    let bytes = match crate::meta::read_bytes(&dir) {
        Ok(bytes) => bytes,
        Err(why) => {
            writeln!(
                err,
                "Error: session '{name}' has no readable meta ({why}). Nothing was renamed."
            )?;
            return Ok(EXIT_FAILED);
        }
    };
    let recorded = crate::lifecycle::meta_value(&bytes, "session");
    if recorded != name {
        writeln!(
            err,
            "Error: session '{name}' records session '{recorded}' — refusing a no-op over mismatched identity. Nothing was renamed."
        )?;
        return Ok(EXIT_FAILED);
    }
    writeln!(
        out,
        "Session '{name}' is already named '{name}' — nothing to do."
    )?;
    Ok(0)
}

// ---- Slice-A stopped rename: durable intent, ordered moves, recovery ----
//
// A stopped rename is a recoverable transaction in the SETTLED order:
// durable intent → git/full work move → state-dir move → coherent meta →
// checked assets → durable result/complete. Publishing the intent is the
// forward-completion decision: before it, no move occurs; after it, a partial
// failure converges forward on a proved retry of the same command. This is
// not atomic across systems, and no cross-system atomicity is promised.
//
// The intent lives OUTSIDE both moved directories, beside the lifecycle
// locks: `<sessions>/.rename.<old>.<new>.intent`. Old cores ignore the file
// (census skips dotfiles; the pre-A core refuses stopped sources outright),
// so no compatibility migration is needed for readers. Writers serialize on
// the same two lifecycle locks the rename holds throughout.

/// The intent document versions: `1` carries no witness (local mode, or a
/// managed intent published before #191 — the legacy shape, still resumable on
/// the old rule); `2` carries `work_nonce` and nothing else changes. The
/// version is COUPLED to the key — `2` ⟺ present — so a truncation that drops
/// the row reads as damage, never as a silent legacy downgrade.
const INTENT_VERSION_V1: &str = "1";
const INTENT_VERSION_V2: &str = "2";

/// The most an intent document may be: a hostile file of any length must be
/// refused rather than parsed into an allocation it sizes.
const INTENT_CAP: usize = 16_384;

/// The settled stopped phases. The strings name committed facts, and a retry
/// resumes after the recorded one.
const PHASE_PREPARED: &str = "prepared";
const PHASE_WORK_MOVED: &str = "work-moved";
const PHASE_STATE_MOVED: &str = "state-moved";
const PHASE_META_PUBLISHED: &str = "meta-published";
const PHASE_ASSETS_PUBLISHED: &str = "assets-published";
const PHASE_COMPLETE: &str = "complete";

/// The settled order, first to last.
const PHASES: [&str; 6] = [
    PHASE_PREPARED,
    PHASE_WORK_MOVED,
    PHASE_STATE_MOVED,
    PHASE_META_PUBLISHED,
    PHASE_ASSETS_PUBLISHED,
    PHASE_COMPLETE,
];

/// Ordinal of a settled phase for before/after comparisons. Unknown phases
/// (unreachable: the validator closes the set) sort with `prepared`.
fn phase_ord(phase: &str) -> u8 {
    u8::try_from(PHASES.iter().position(|known| *known == phase).unwrap_or(0)).unwrap_or(0)
}

/// The highest phase whose cumulative facts currently verify: work, then
/// state, then meta, then assets. Local mode has no work phase. A carrier
/// claiming further ahead than the filesystem proves is normalized down to
/// this (and recorded); a record lagging behind verified facts catches up.
/// Either way the driver never skips on an unproved claim.
fn proven_phase(root: &Path, intent: &Intent) -> String {
    if intent.mode != WorkMode::Local && !work_moved(root, intent) {
        return PHASE_PREPARED.to_owned();
    }
    if !state_moved(root, intent) {
        return if intent.mode == WorkMode::Local {
            PHASE_PREPARED.to_owned()
        } else {
            PHASE_WORK_MOVED.to_owned()
        };
    }
    if !meta_coherent(root, intent) {
        return PHASE_STATE_MOVED.to_owned();
    }
    if !assets_ready(root, intent) {
        return PHASE_META_PUBLISHED.to_owned();
    }
    PHASE_ASSETS_PUBLISHED.to_owned()
}

/// A managed-work mode that decides the work path rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkMode {
    Local,
    Git,
    Full,
}

impl WorkMode {
    /// The mode a recorded `mode=` row names. Absent or unknown is damage,
    /// never a guess: the work path rule must not be inferred.
    fn parse(value: &str) -> Option<Self> {
        match value {
            "local" => Some(Self::Local),
            "git" => Some(Self::Git),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    /// The recorded spelling.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Git => "git",
            Self::Full => "full",
        }
    }
}

/// A validated rename intent: the whole transaction on one card.
///
/// Public because hostile intent bytes arrive from outside the process (a
/// crashed write or a hand edit plants them): the `meta_parse` fuzz target
/// drives the validator directly, the way it drives `Meta::parse`. Fields
/// stay private; construction runs through [`parse_intent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    uuid: String,
    old: String,
    new: String,
    mode: WorkMode,
    old_work: String,
    new_work: String,
    origin: String,
    server_kind: String,
    server_value: String,
    phase: String,
    /// Managed-work identity witness: `(device, inode)` of the work
    /// directory at intent time. A retry re-proves the same directory sits
    /// at the new address rather than a replacement. `0/0` in local mode,
    /// which moves no work.
    work_dev: u64,
    work_ino: u64,
    /// Git administrative identity witness: `(device, inode)` of the
    /// `.git/worktrees/<old>` directory at intent time (`git worktree move`
    /// preserves it). `0/0` outside git mode.
    admin_dev: u64,
    admin_ino: u64,
    /// Managed-work nonce witness (#191): the UUID ae wrote into the work
    /// root as `.ae-rename-witness` on the fresh path. `Some` ⟺ version 2.
    /// `None` is local mode (no work moves) or a legacy managed intent, which
    /// stays resumable on the `(device, inode)` rule and is never upgraded
    /// mid-flight (minting at retry time would bind a replacement).
    nonce: Option<String>,
}

impl Intent {
    /// The source name this transaction renames away from.
    #[must_use]
    pub fn old_name(&self) -> &str {
        &self.old
    }

    /// The destination name this transaction renames toward.
    #[must_use]
    pub fn new_name(&self) -> &str {
        &self.new
    }

    /// The recorded settled phase.
    #[must_use]
    pub fn phase(&self) -> &str {
        &self.phase
    }
}

/// Parse and strictly validate hostile intent bytes.
///
/// Every field is required exactly once; unknown keys refuse (forward
/// compatibility rides on old cores IGNORING the file, not on tolerating new
/// keys). This is the hostile persisted-intent parser the `meta_parse` fuzz
/// target reaches.
///
/// # Errors
///
/// The first structural or semantic defect, naming the offending key or
/// shape — an oversize document, non-UTF-8 bytes, a missing or repeated key,
/// an unknown key, or a field outside its closed grammar.
#[allow(
    clippy::too_many_lines,
    reason = "one strict field table: splitting the closed-grammar checks across helpers would hide which shapes refuse"
)]
pub fn parse_intent(data: &[u8]) -> Result<Intent, String> {
    if data.len() > INTENT_CAP {
        return Err(format!(
            "rename intent exceeds {INTENT_CAP} bytes ({} bytes)",
            data.len()
        ));
    }
    let text = std::str::from_utf8(data).map_err(|_| "rename intent is not UTF-8".to_owned())?;
    let mut seen: Vec<&str> = Vec::new();
    // Collect raw rows first so duplicates and unknown keys are judged on the
    // whole document, not on parse order.
    let mut rows: Vec<(&str, &str)> = Vec::new();
    let mut body = text;
    if let Some(stripped) = body.strip_suffix('\n') {
        body = stripped;
    }
    if body.is_empty() {
        return Err("rename intent is empty".to_owned());
    }
    for line in body.split('\n') {
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("rename intent has a line without '=': {line:?}"));
        };
        if key.is_empty() || value.contains(['\n', '\r']) {
            return Err(format!("rename intent has a malformed line: {line:?}"));
        }
        if seen.contains(&key) {
            return Err(format!("rename intent repeats key '{key}'"));
        }
        seen.push(key);
        rows.push((key, value));
    }
    let value_of = |key: &str| -> Result<String, String> {
        rows.iter()
            .find_map(|(k, v)| (*k == key).then(|| (*v).to_owned()))
            .ok_or_else(|| format!("rename intent is missing key '{key}'"))
    };
    for (key, _) in &rows {
        match *key {
            "rename_intent" | "session_id" | "old" | "new" | "mode" | "old_work" | "new_work"
            | "origin" | "server_kind" | "server_value" | "phase" | "work_dev" | "work_ino"
            | "admin_dev" | "admin_ino" | "work_nonce" => {}
            _ => return Err(format!("rename intent has an unknown key '{key}'")),
        }
    }
    let version = value_of("rename_intent")?;
    if version != INTENT_VERSION_V1 && version != INTENT_VERSION_V2 {
        return Err("rename intent version is not 1 or 2".to_owned());
    }
    let uuid = value_of("session_id")?;
    if crate::archive::canonical_uuid(&uuid).is_empty() {
        return Err("rename intent carries no canonical session UUID".to_owned());
    }
    let old = value_of("old")?;
    let new = value_of("new")?;
    if !crate::lifecycle::name_is_valid(&old) || !crate::lifecycle::name_is_valid(&new) {
        return Err("rename intent carries an invalid session name".to_owned());
    }
    if old == new {
        return Err("rename intent renames a session to itself".to_owned());
    }
    let mode = WorkMode::parse(&value_of("mode")?)
        .ok_or_else(|| "rename intent carries an unknown mode".to_owned())?;
    let old_work = value_of("old_work")?;
    let new_work = value_of("new_work")?;
    for (key, path) in [("old_work", &old_work), ("new_work", &new_work)] {
        if !path.starts_with('/') || path.contains('\0') {
            return Err(format!("rename intent carries a non-absolute {key}"));
        }
    }
    if mode == WorkMode::Local && old_work != new_work {
        return Err("rename intent moves work in local mode".to_owned());
    }
    if mode != WorkMode::Local && old_work == new_work {
        return Err("rename intent names no work move for a managed mode".to_owned());
    }
    let origin = value_of("origin")?;
    if origin.contains('\0') {
        return Err("rename intent carries a malformed origin".to_owned());
    }
    let server_kind = value_of("server_kind")?;
    let server_value = value_of("server_value")?;
    match server_kind.as_str() {
        "name" | "socket" if !server_value.is_empty() => {}
        "ambient" if server_value.is_empty() => {}
        _ => return Err("rename intent carries a malformed server pair".to_owned()),
    }
    if server_kind == "socket" && !server_value.starts_with('/') {
        return Err("rename intent carries a non-absolute server socket".to_owned());
    }
    let phase = value_of("phase")?;
    if !PHASES.contains(&phase.as_str()) {
        return Err(format!("rename intent carries an unknown phase '{phase}'"));
    }
    let witness = |key: &str| -> Result<u64, String> {
        value_of(key)?
            .parse()
            .map_err(|_| format!("rename intent carries a non-numeric {key}"))
    };
    let (work_dev, work_ino, admin_dev, admin_ino) = (
        witness("work_dev")?,
        witness("work_ino")?,
        witness("admin_dev")?,
        witness("admin_ino")?,
    );
    let nonce = rows
        .iter()
        .find_map(|(key, value)| (*key == "work_nonce").then(|| (*value).to_owned()));
    if nonce
        .as_deref()
        .is_some_and(|nonce| !crate::archive::is_canonical_uuid(nonce))
    {
        return Err("rename intent carries a non-canonical work_nonce".to_owned());
    }
    // The version is coupled to the key — v2 ⟺ present — so a truncation that
    // drops the row is damage, never a silent legacy downgrade.
    if (version == INTENT_VERSION_V2) != nonce.is_some() {
        return Err("rename intent mismatches its version and its work_nonce".to_owned());
    }
    // Witness shape follows the mode: local moves nothing, full moves the
    // work alone, git moves both. A managed carrier without a nonce is the
    // legacy shape (resumable on the old rule); local never carries one. A
    // carrier claiming otherwise (including a managed carrier with a zero
    // fingerprint, or a half fingerprint) is damage, not a transaction.
    let whole = |dev: u64, ino: u64| dev != 0 && ino != 0;
    let empty = |dev: u64, ino: u64| dev == 0 && ino == 0;
    let shaped = match mode {
        WorkMode::Local => {
            empty(work_dev, work_ino) && empty(admin_dev, admin_ino) && nonce.is_none()
        }
        WorkMode::Full => whole(work_dev, work_ino) && empty(admin_dev, admin_ino),
        WorkMode::Git => whole(work_dev, work_ino) && whole(admin_dev, admin_ino),
    };
    if !shaped {
        return Err("rename intent carries a witness shape its mode cannot publish".to_owned());
    }
    Ok(Intent {
        uuid,
        old,
        new,
        mode,
        old_work,
        new_work,
        origin,
        server_kind,
        server_value,
        phase,
        work_dev,
        work_ino,
        admin_dev,
        admin_ino,
        nonce,
    })
}

/// Render an intent as its canonical document. The version derives from the
/// witness: a nonce renders v2 with its row, `None` renders the legacy v1
/// byte-identical — so advancing a legacy carrier re-records its own shape.
fn intent_document(intent: &Intent) -> String {
    let version = if intent.nonce.is_some() {
        INTENT_VERSION_V2
    } else {
        INTENT_VERSION_V1
    };
    let mut doc = format!(
        "rename_intent={version}\nsession_id={}\nold={}\nnew={}\nmode={}\nold_work={}\nnew_work={}\norigin={}\nserver_kind={}\nserver_value={}\nphase={}\nwork_dev={}\nwork_ino={}\nadmin_dev={}\nadmin_ino={}\n",
        intent.uuid,
        intent.old,
        intent.new,
        intent.mode.as_str(),
        intent.old_work,
        intent.new_work,
        intent.origin,
        intent.server_kind,
        intent.server_value,
        intent.phase,
        intent.work_dev,
        intent.work_ino,
        intent.admin_dev,
        intent.admin_ino,
    );
    if let Some(nonce) = intent.nonce.as_deref() {
        doc.push_str("work_nonce=");
        doc.push_str(nonce);
        doc.push('\n');
    }
    doc
}

/// The intent file for one rename pair: the live carrier a retry reads.
/// Both names satisfy the session grammar, so neither can escape the
/// sessions directory; see [`carrier_stem`] for the length bound.
#[must_use]
pub fn intent_path(root: &Path, old: &str, new: &str) -> PathBuf {
    crate::lifecycle::sessions_dir(root).join(format!("{}.intent", carrier_stem(old, new)))
}

/// The rotated resting place of a superseded completion: durable history no
/// reader consults, numbered when the stem is already taken.
#[must_use]
pub fn rotated_intent_path(root: &Path, old: &str, new: &str) -> PathBuf {
    crate::lifecycle::sessions_dir(root).join(format!("{}.intent.complete", carrier_stem(old, new)))
}

/// Filenames at or below this stem length keep literal names (so scanners can
/// attribute them without reading); longer pairs hash. Two legal 128-byte
/// names would overflow `NAME_MAX` (255); the digest shape stays tiny.
const CARRIER_STEM_CAP: usize = 200;

/// The carrier stem for a pair: literal names, or the stable digest when
/// they would not fit a directory entry.
fn carrier_stem(old: &str, new: &str) -> String {
    let full = format!(".rename.{old}.{new}");
    if full.len() <= CARRIER_STEM_CAP {
        full
    } else {
        format!(".rename.{}", pair_digest(old, new))
    }
}

/// FNV-1a 64-bit over the pair, hex. Stable across runs — `std` hashers are
/// randomly seeded and must never name files a retry recomputes.
fn pair_digest(old: &str, new: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in old.as_bytes().iter().chain(b"\0").chain(new.as_bytes()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// What a carrier filename claims: literal names (attributable without
/// reading), a digest (attributable only by reading), or history/foreign
/// files no scan consults.
enum CarrierAddr {
    Literal { old: String, new: String },
    Digest,
    Ignored,
}

/// Classify a carrier filename. Rotated completions (`.intent.complete`,
/// numbered or not) are history, never live carriers.
fn carrier_addr(path: &Path) -> CarrierAddr {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return CarrierAddr::Ignored;
    };
    if !name.starts_with(".rename.") || name.ends_with(".intent.complete") {
        return CarrierAddr::Ignored;
    }
    // Numbered rotations end `.intent.complete.N`.
    if name.contains(".intent.complete.") {
        return CarrierAddr::Ignored;
    }
    let Some(inner) = name
        .strip_prefix(".rename.")
        .and_then(|stem| stem.strip_suffix(".intent"))
    else {
        return CarrierAddr::Ignored;
    };
    match inner.split_once('.') {
        Some((old, new))
            if crate::lifecycle::name_is_valid(old) && crate::lifecycle::name_is_valid(new) =>
        {
            CarrierAddr::Literal {
                old: old.to_owned(),
                new: new.to_owned(),
            }
        }
        None if inner.len() == 16 && inner.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            CarrierAddr::Digest
        }
        _ => CarrierAddr::Ignored,
    }
}

/// How a carrier path node classifies, without following or opening it.
enum NodeKind {
    Absent,
    Regular,
    Symlink,
    Other(&'static str),
}

/// Classify with `lstat`: never follow, never open, never block. A FIFO
/// would block an open forever; a symlink would hand reads to its target.
fn classify_node(path: &Path) -> NodeKind {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the rename's carrier classification must lstat the link itself — following it would hang on a FIFO or read through a link, see clippy.toml"
    )]
    let probe = std::fs::symlink_metadata(path);
    match probe {
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => NodeKind::Absent,
        Err(_) => NodeKind::Other("unclassifiable"),
        Ok(meta) => {
            let kind = meta.file_type();
            if kind.is_symlink() {
                NodeKind::Symlink
            } else if kind.is_file() {
                NodeKind::Regular
            } else if kind.is_dir() {
                NodeKind::Other("a directory")
            } else {
                NodeKind::Other("a special file")
            }
        }
    }
}

/// One classified carrier file: its attributable names (literal filename, or
/// payload names for a digest carrier that parses) and its outcome. `Err`
/// rows are damaged carriers the caller must report, never skip.
#[derive(Debug)]
struct Classified {
    old: Option<String>,
    new: Option<String>,
    result: Result<Intent, String>,
}

/// Classify one carrier file: node check, read, parse, and payload
/// correlation against a literal filename claim. Returns `None` for history
/// and foreign files.
fn classify_file(path: &Path) -> Option<Classified> {
    let addr = carrier_addr(path);
    if matches!(addr, CarrierAddr::Ignored) {
        return None;
    }
    let literal = match &addr {
        CarrierAddr::Literal { old, new } => Some((old.clone(), new.clone())),
        _ => None,
    };
    let damaged = |why: String| {
        let (old, new) = literal.clone().unzip();
        Some(Classified {
            old,
            new,
            result: Err(why),
        })
    };
    match classify_node(path) {
        NodeKind::Absent => None,
        NodeKind::Symlink => damaged(format!(
            "{} is a symlink; refusing to follow it",
            path.display()
        )),
        NodeKind::Other(what) => damaged(format!(
            "{} is {} — only a regular intent file may be read",
            path.display(),
            what
        )),
        NodeKind::Regular => {
            #[allow(
                clippy::disallowed_methods,
                reason = "a door: the rename's durable-intent read of a classified regular file — the recovery half of the stopped transaction, see clippy.toml"
            )]
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(why) => {
                    return damaged(format!("could not read {} ({why})", path.display()));
                }
            };
            match parse_intent(&bytes) {
                Err(why) => damaged(format!(
                    "{} is not a valid rename intent ({why})",
                    path.display()
                )),
                Ok(intent) => {
                    if let Some((old, new)) = &literal {
                        if intent.old != *old || intent.new != *new {
                            return damaged(format!(
                                "{} names '{}' → '{}' — refusing a carrier that does not match its filename",
                                path.display(),
                                intent.old,
                                intent.new
                            ));
                        }
                    } else {
                        // Digest shape: the stem must be this payload's own
                        // digest. A mismatch is damage with attributable
                        // endpoints — the file passed the product carrier
                        // grammar and its valid payload names both parties —
                        // never trusted pending state its exact path would
                        // not consult, and never silently foreign: an
                        // interrupted or edited carrier must stay diagnosable.
                        let stem = path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .and_then(|name| {
                                name.strip_prefix(".rename.")
                                    .and_then(|stem| stem.strip_suffix(".intent"))
                            })
                            .unwrap_or("");
                        if format!(".rename.{stem}") != carrier_stem(&intent.old, &intent.new) {
                            return Some(Classified {
                                old: Some(intent.old.clone()),
                                new: Some(intent.new.clone()),
                                result: Err(format!(
                                    "{} names '{}' → '{}' under a foreign carrier stem — refusing a carrier that does not match its filename",
                                    path.display(),
                                    intent.old,
                                    intent.new
                                )),
                            });
                        }
                    }
                    let (old, new) = match &literal {
                        Some((old, new)) => (Some(old.clone()), Some(new.clone())),
                        None => (Some(intent.old.clone()), Some(intent.new.clone())),
                    };
                    Some(Classified {
                        old,
                        new,
                        result: Ok(intent),
                    })
                }
            }
        }
    }
}

/// One classified carrier: the live transaction, its durable result, its
/// absence, or a damaged carrier readers must report rather than skip.
pub(crate) enum Carrier {
    Missing,
    Pending(Intent),
    Complete(Intent),
    Damaged(DamagedCarrier),
}

/// A damaged carrier: attributable filename names where the filename is
/// literal (`None` for digest carriers no read can attribute), plus why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamagedCarrier {
    pub old: Option<String>,
    pub new: Option<String>,
    pub why: String,
}

/// Read the exact carrier for a pair: node classification, content
/// validation, and filename/payload correlation in one owner, so every
/// caller classifies a mismatch as damage the same way.
pub(crate) fn read_carrier(root: &Path, old: &str, new: &str) -> Carrier {
    let path = intent_path(root, old, new);
    match classify_node(&path) {
        NodeKind::Absent => Carrier::Missing,
        NodeKind::Symlink => Carrier::Damaged(DamagedCarrier {
            old: Some(old.to_owned()),
            new: Some(new.to_owned()),
            why: format!("{} is a symlink; refusing to follow it", path.display()),
        }),
        NodeKind::Other(what) => Carrier::Damaged(DamagedCarrier {
            old: Some(old.to_owned()),
            new: Some(new.to_owned()),
            why: format!(
                "{} is {} — only a regular intent file may be read",
                path.display(),
                what
            ),
        }),
        NodeKind::Regular => match read_intent(&path) {
            Err(why) => Carrier::Damaged(DamagedCarrier {
                old: Some(old.to_owned()),
                new: Some(new.to_owned()),
                why,
            }),
            Ok(None) => Carrier::Missing,
            Ok(Some(intent)) => {
                if intent.old != old || intent.new != new {
                    Carrier::Damaged(DamagedCarrier {
                        old: Some(old.to_owned()),
                        new: Some(new.to_owned()),
                        why: format!(
                            "{} names '{}' → '{}' — refusing a carrier that does not match its filename",
                            path.display(),
                            intent.old,
                            intent.new
                        ),
                    })
                } else if intent.phase == PHASE_COMPLETE {
                    Carrier::Complete(intent)
                } else {
                    Carrier::Pending(intent)
                }
            }
        },
    }
}

/// Read and validate the intent at `path`. `None` when no file is there; any
/// other failure is damage the caller refuses on. Non-regular nodes never
/// open: a FIFO would block, a symlink would read through.
fn read_intent(path: &Path) -> Result<Option<Intent>, String> {
    match classify_node(path) {
        NodeKind::Absent => Ok(None),
        NodeKind::Symlink => Err(format!(
            "{} is a symlink; refusing to follow it",
            path.display()
        )),
        NodeKind::Other(what) => Err(format!(
            "{} is {} — only a regular intent file may be read",
            path.display(),
            what
        )),
        NodeKind::Regular => {
            #[allow(
                clippy::disallowed_methods,
                reason = "a door: the rename's durable-intent read of a classified regular file — the recovery half of the stopped transaction, see clippy.toml"
            )]
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(why) => return Err(format!("could not read {} ({why})", path.display())),
            };
            parse_intent(&bytes)
                .map(Some)
                .map_err(|why| format!("{} is not a valid rename intent ({why})", path.display()))
        }
    }
}

/// Publish an intent atomically (sibling temp + rename, the launch-asset
/// pattern) and prove it by reading it back.
fn publish_intent(root: &Path, intent: &Intent) -> Result<(), String> {
    let path = intent_path(root, &intent.old, &intent.new);
    crate::session_launch::assets::publish_document(&path, &intent_document(intent))
        .map_err(|why| format!("could not publish the rename intent ({why})"))?;
    match read_intent(&path)? {
        Some(back) if back == *intent => Ok(()),
        Some(_) => Err("the rename intent did not read back as written".to_owned()),
        None => Err("the rename intent vanished as it was published".to_owned()),
    }
}

/// The recorded server pair as intent strings.
fn server_pair(server: &ServerId) -> (String, String) {
    match server {
        ServerId::Ambient => ("ambient".to_owned(), String::new()),
        ServerId::Selected(Selector::Socket(path)) => {
            ("socket".to_owned(), path.display().to_string())
        }
        ServerId::Selected(Selector::Name(name)) => ("name".to_owned(), name.clone()),
    }
}

// ---- crash cuts ----------------------------------------------------------
//
// Each armed boundary attests EXACTLY one flushed `rename-crash-boundary:
// <value>` line AFTER its committed facts are verified, then parks for AT
// MOST `CRASH_PARK_SECS` on a monotonic deadline. Expiry attempts the exact
// `rename-crash-timeout: <value>` diagnostic and exits with the existing
// `EXIT_FAILED`/1 even when the sink is unwritable, executing ZERO later
// rename/result steps: no further move, phase update, metadata or asset
// write, rollback, completion append or success output. Process termination
// releases both lifecycle locks. The test child owner waits for the
// attestation and kills through the existing process door; elapsed time never
// selects an early cut.

/// The fixed park ceiling. Pinned by unit test; never a knob or a door.
pub(crate) const CRASH_PARK_SECS: u64 = 60;

/// After `boundary`'s facts are verified, attest and park when armed for it.
///
/// Returns `Some(EXIT_FAILED)` when the operation must stop now (a park that
/// timed out); `None` to continue. A completed result never parks: retrying a
/// durable completion is a success, not a cut.
fn crash_cut(
    boundary: &str,
    armed: Option<&str>,
    err: &mut impl Write,
) -> crate::error::Result<Option<u8>> {
    crash_cut_until(
        boundary,
        armed,
        err,
        park_deadline(std::time::Instant::now()),
    )
}

/// The park deadline for a cut attested at `now`: the fixed ceiling past it.
/// Pure constructor so tests pin the production 60 seconds without sleeping
/// through them.
fn park_deadline(now: std::time::Instant) -> std::time::Instant {
    now + std::time::Duration::from_secs(CRASH_PARK_SECS)
}

/// [`crash_cut`] against an explicit deadline: the production path passes
/// [`park_deadline`]; tests pass a spent or future deadline to prove
/// terminality and pass-through deterministically.
fn crash_cut_until(
    boundary: &str,
    armed: Option<&str>,
    err: &mut impl Write,
    deadline: std::time::Instant,
) -> crate::error::Result<Option<u8>> {
    if armed != Some(boundary) {
        return Ok(None);
    }
    writeln!(err, "rename-crash-boundary: {boundary}")?;
    err.flush()?;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = writeln!(err, "rename-crash-timeout: {boundary}");
    Ok(Some(EXIT_FAILED))
}

/// Everything inside the two locks: the reads, then the fork.
///
/// A live source keeps the existing live behavior in [`live`] (with checked
/// publication); a positively stopped source takes the Slice-A transaction in
/// [`stopped`]/`recover`.
/// [`locked_as`] for the owner's own terminal: the entry the frozen locked
/// pins drive.
#[cfg(test)]
fn locked(
    root: &Path,
    old: &str,
    new: &str,
    crash: Option<&str>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    locked_as(root, old, new, (crash, "human"), out, err)
}

fn locked_as(
    root: &Path,
    old: &str,
    new: &str,
    (crash, actor): (Option<&str>, &str),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let sessions = crate::lifecycle::sessions_dir(root);
    if let Some(line) = spelling_refusal(root, old, new) {
        return refuse(err, &line);
    }
    let server = match recheck_symlinks(&sessions, old, new)
        .and_then(|()| resolve_server(&sessions.join(old), old))
    {
        Ok(server) => server,
        Err(refusal) => return refuse(err, &refusal),
    };
    // Addressed by the EXACT id from here on: `-t proj` prefix-matches, so a
    // rename addressed by name can move a live `project` and report success.
    let Some(session_id) = crate::lifecycle::live_id(&server, old) else {
        return stopped(
            root,
            old,
            new,
            &server,
            (crash, actor),
            Absence::BootProof,
            &mut None,
            out,
            err,
        );
    };
    // The crash seam is a stopped-rename instrument: its cuts name stopped
    // facts only. A live source with an armed seam refuses before mutation
    // rather than running a live rename that no cut covers.
    if let Err(refusal) = armed_live(crash, old) {
        return refuse(err, &refusal);
    }
    live(root, old, new, (&server, &session_id), actor, out, err)
}

fn spelling_refusal(root: &Path, old: &str, new: &str) -> Option<Refusal> {
    use crate::lifecycle::aliases::{Request, refusal};
    [old, new]
        .into_iter()
        .find_map(|name| refusal(root, name, Request::Rename))
        .map(Refusal)
}

/// Write one whole refusal line and exit [`EXIT_FAILED`].
fn refuse(err: &mut impl Write, refusal: &Refusal) -> crate::error::Result<u8> {
    writeln!(err, "{}", refusal.0)?;
    Ok(EXIT_FAILED)
}

/// Rechecked under the locks, old name first: a symlink swapped in after the
/// pre-lock check must not be renamed through.
fn recheck_symlinks(sessions: &Path, old: &str, new: &str) -> Result<(), Refusal> {
    for name in [old, new] {
        let dir = sessions.join(name);
        if name == new && name != old && aliases::target(&dir).is_some() {
            continue;
        }
        if is_symlink(&dir) {
            return Err(Refusal(format!(
                "Error: the session path for '{name}' is a symlink; refusing to rename through it."
            )));
        }
    }
    Ok(())
}

/// The server is the OLD session's own recorded one.
fn resolve_server(old_dir: &Path, old: &str) -> Result<ServerId, Refusal> {
    crate::session_launch::recorded_server_resolved(old_dir).ok_or_else(|| {
        Refusal(format!(
            "Error: session '{old}' {}. Nothing was renamed.",
            crate::session_launch::AMBIGUOUS_SERVER
        ))
    })
}

/// The live rename, in this order: read the look; refuse an occupied
/// destination or a stranded request; rename the tmux session by its exact
/// id; move the state directory; then, when the session has meta, republish
/// it ([`republish`]). A live rename never moves managed work.
fn live(
    root: &Path,
    old: &str,
    new: &str,
    (server, session_id): (&ServerId, &str),
    actor: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let sessions = crate::lifecycle::sessions_dir(root);
    let (old_dir, new_dir) = (sessions.join(old), sessions.join(new));
    // The look is diagnosed BEFORE mutation: a session whose look cannot be
    // read keeps its wrong-for-a-moment name rather than being redressed in
    // a look it never had.
    let look = crate::session_launch::look_of(server, old);
    let moved = refuse_destination(root, server, old, new, &old_dir, &new_dir)
        .and_then(|()| {
            // A session with no meta has no watchdog.
            crate::lifecycle::path_exists(&old_dir.join(crate::meta::FILE))
                .then(|| hold_watchdog(&old_dir, old, crate::watchdog_lifecycle::BRIEF_LOCK_WAIT))
                .transpose()
        })
        .and_then(|watchdog| {
            let publication = hold_movement(&old_dir, &new_dir, err)?;
            let (claim, _owner) = hold_alias(root, old, &new_dir).map_err(refused)?;
            rename_tmux(server, session_id, old, new)?;
            if claim {
                aliases::reclaim(&new_dir).map_err(|why| {
                    Refusal(format!(
                        "Error: tmux now names the session '{new}', but the helper alias '{}' remains ({why}). State is still at '{}'. Restore the tmux name {old:?} on the same server and fix the alias error before retrying.",
                        new_dir.display(),
                        old_dir.display()
                    ))
                })?;
            }
            move_state_dir(&old_dir, &new_dir, old, new, publication)?;
            Ok(watchdog)
        });
    let watchdog = match moved {
        Ok(watchdog) => watchdog,
        Err(refusal) => return refuse(err, &refusal),
    };
    // 3.
    let Some(watchdog) = watchdog else {
        repair(root, old, new, err);
        crate::lifecycle::aliases::keep_live(root, old, new, err)?;
        // A session with no meta has no uuid to name; the rename is still one.
        feed_renamed(root, &new_dir, old, new, actor, err);
        writeln!(out, "Renamed '{old}' → '{new}'")?;
        return Ok(0);
    };
    let to = (new, watchdog);
    republish(root, server, old, to, (look.as_ref(), actor), out, err)
}

/// Enter re-proves the old address, so drain before the first move and
/// before taking the event lock the helper needs to journal its submit.
struct WatchdogHold {
    starts: crate::watchdog_lifecycle::Starts,
    closed: std::fs::File,
    warning: Option<String>,
}

fn hold_watchdog(
    dir: &Path,
    old: &str,
    wait: std::time::Duration,
) -> Result<WatchdogHold, Refusal> {
    let starts = hold_watchdog_starts(dir, old, wait)?;
    let (closed, warning) = crate::watchdog_lifecycle::drain_delivery(dir, old).map_err(|why| {
        Refusal(format!(
            "Error: could not drain the watchdog of '{old}' ({why}). Nothing was renamed."
        ))
    })?;
    Ok(WatchdogHold {
        starts,
        closed,
        warning,
    })
}

/// The watchdog starts of the session at `dir`, held before the first change
/// and until its watchdog runs under the new name: an `ae refresh` that works
/// on a seat of the session relies on them.
fn hold_watchdog_starts(
    dir: &Path,
    old: &str,
    wait: std::time::Duration,
) -> Result<crate::watchdog_lifecycle::Starts, Refusal> {
    crate::watchdog_lifecycle::hold_starts(dir, wait).map_err(|why| {
        Refusal(format!(
            "Error: an ae refresh or a watchdog start works on '{old}' ({why}); retry when it is done. Nothing was renamed."
        ))
    })
}

/// The destination and request checks, in order: an existing tmux session,
/// an existing state directory, then a pending request the rename would
/// strand. Each is read only when the one before it passed.
fn refuse_destination(
    root: &Path,
    server: &ServerId,
    old: &str,
    new: &str,
    old_dir: &Path,
    new_dir: &Path,
) -> Result<(), Refusal> {
    if transport::session_exists(server, new) {
        return Err(Refusal(format!(
            "Error: session '{new}' already exists. Nothing was renamed."
        )));
    }
    if aliases::target(new_dir).is_none() && crate::lifecycle::path_exists(new_dir) {
        return Err(Refusal(format!(
            "Error: session directory '{}' already exists. Nothing was renamed.",
            new_dir.display()
        )));
    }
    stranding(root, old, old_dir)
        .map_err(|why| Refusal(format!("Error: {why}. Nothing was renamed.")))
}

/// 1. The tmux session, addressed by its exact id.
fn rename_tmux(server: &ServerId, session_id: &str, old: &str, new: &str) -> Result<(), Refusal> {
    let (renamed, _) = transport::run_tmux_op(&argv(
        server,
        &Op::RenameSession {
            target: session_id,
            name: new,
        },
    ));
    if renamed {
        Ok(())
    } else {
        Err(Refusal(format!(
            "Error: tmux refused to rename session '{old}'. Nothing was renamed."
        )))
    }
}

/// Take the sessions parent after the drains and before tmux can change names.
/// A stalled tmux can block publication for every session under this parent.
fn hold_movement(old: &Path, new: &Path, err: &mut impl Write) -> Result<std::fs::File, Refusal> {
    let held = crate::store::binding::movement(old, new).map_err(|why| Refusal(why.to_string()))?;
    expire(new, err).map_err(refused)?;
    Ok(held)
}

fn expire(dir: &Path, err: &mut impl Write) -> Result<(), String> {
    let mut warnings = Vec::new();
    let result = aliases::expire(dir, &mut warnings);
    let _ = err.write_all(&warnings);
    result.map_err(|why| format!("cannot clear incoming helper paths ({why})"))
}

/// 2. The state directory, when there is one. Release the parent before publication.
fn move_state_dir(
    old_dir: &Path,
    new_dir: &Path,
    old: &str,
    new: &str,
    publication: std::fs::File,
) -> Result<(), Refusal> {
    let failed = is_symlink(new_dir)
        || (crate::lifecycle::dir_exists(old_dir) && std::fs::rename(old_dir, new_dir).is_err());
    drop(publication);
    if failed {
        return Err(Refusal(format!(
            "Error: tmux now names the session '{new}', but state could not move from '{}'. If the move removed a helper alias at '{}', its callers have lost that address. Restore the tmux name {old:?} on the same server and fix the state path before retrying.",
            old_dir.display(),
            new_dir.display()
        )));
    }
    Ok(())
}

/// The renamed session's publication, in this order: the meta row; then the
/// manifest, the `rename` record, the monitors and the chats, each attempted
/// before any of them is refused; the manifest refusal; the look redress; the
/// watchdog verification; the monitor and chat refusals; the success report.
fn republish(
    root: &Path,
    server: &ServerId,
    old: &str,
    (new, watchdog): (&str, WatchdogHold),
    (look, actor): (Option<&crate::theme::Look>, &str),
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    repair(root, old, new, err);
    let WatchdogHold {
        starts,
        closed,
        warning,
    } = watchdog;
    if let Some(line) = warning {
        let _ = writeln!(err, "{line}");
    }
    let new_dir = crate::lifecycle::sessions_dir(root).join(new);
    if let Err(why) = crate::meta::rewrite(&new_dir, "session", Some(new)) {
        return refuse(
            err,
            &Refusal(format!(
                "Error: '{new}' was renamed but its meta still says '{old}' ({}). Retry 'ae rename {old} {new}' after fixing it.",
                why.cause()
            )),
        );
    }
    // Manifest publication is CHECKED: an incompatible workspace.md
    // destination must fail the rename, not print success over it. It
    // precedes the `rename` record, so a seat told reads the new manifest.
    let manifest = publish_manifest(&new_dir, new);
    let journaled = manifest.is_ok() && journal_rename(&new_dir, "", old, new, err)?;
    let watchdog_expected = crate::session_launch::watchdog_enabled_for_session(&new_dir);
    let monitors =
        crate::session_launch::rebind_monitor_panes(root, server, new, &new_dir, &starts)
            .map(|_| ());
    drop(closed);
    let chat = restart_chats(root, server, new, &new_dir, (old, err));
    if let Err(why) = &chat {
        writeln!(
            err,
            "Error: the session was renamed to '{new}', but its chat could not be restarted under the new name ({why}); prefix h opens the chat."
        )?;
    }
    if let Err(why) = manifest {
        return refuse(
            err,
            &Refusal(format!(
                "Error: '{new}' was renamed but its workspace manifest could not be published ({why}); its running seats were NOT told. Retry 'ae rename {old} {new}' after fixing it."
            )),
        );
    }
    redress(server, new, &new_dir, look, err)?;
    if let Err(why) = verify_watchdog(monitors, watchdog_expected, server, new, &new_dir) {
        return refuse(err, &monitor_refusal(new, &why, watchdog_expected));
    }
    if chat.is_err() {
        return Ok(EXIT_FAILED);
    }
    crate::lifecycle::aliases::keep_live(root, old, new, err)?;
    // The rename is complete: every checked publication above held. The fleet
    // feed says so once; a refused or failed publication writes nothing, and
    // the retry the refusal names reaches this edge again.
    feed_renamed(root, &new_dir, old, new, actor, err);
    report_success(old, new, &new_dir, journaled, watchdog_expected, out)
}

/// The fleet feed's `renamed` row of a session now at `new`, which was `old`.
fn feed_renamed(
    root: &Path,
    new_dir: &Path,
    old: &str,
    new: &str,
    actor: &str,
    err: &mut impl Write,
) {
    let uuid = crate::meta::session_id_in(new_dir);
    crate::fleetfeed::record_or_warn(
        root,
        &crate::fleetfeed::Fact {
            what: crate::fleetfeed::What::Renamed,
            session: new,
            uuid: &uuid,
            actor,
            note: old,
        },
        err,
    );
}

/// The pre-mutation look, redressed without reseeding verdicts. An
/// unreadable look is diagnosed, never replaced by another look.
fn redress(
    server: &ServerId,
    new: &str,
    new_dir: &Path,
    look: Option<&crate::theme::Look>,
    err: &mut impl Write,
) -> std::io::Result<()> {
    let Some(look) = look else {
        return writeln!(
            err,
            "Warning: session '{new}' has no readable look — leaving its status bar as renamed without redressing it (never substituting another look)."
        );
    };
    let bytes = crate::meta::read_bytes(new_dir).unwrap_or_default();
    let value = |key: &str| crate::lifecycle::meta_value(&bytes, key);
    crate::session_launch::redress_status_bar(
        server,
        new,
        &crate::session_launch::status_paths(
            &value("mode"),
            &value("origin"),
            &value("work_dir"),
            &crate::doors::home()
                .unwrap_or_default()
                .display()
                .to_string(),
        ),
        look,
    );
    Ok(())
}

/// Success is decided after the renamed session's layout and facts are back
/// in place. The respawn helper proves registration too, but this final look
/// makes the ordering explicit and catches a daemon that disappeared while
/// rename republished the look. Probed only when the monitors were rebound
/// and a watchdog is expected.
fn verify_watchdog(
    monitors: Result<(), String>,
    watchdog_expected: bool,
    server: &ServerId,
    new: &str,
    new_dir: &Path,
) -> Result<(), String> {
    if monitors.is_ok()
        && watchdog_expected
        && crate::watchdog_lifecycle::await_running(server, new, new_dir).is_none()
    {
        return Err("watchdog disappeared after the look was republished".to_owned());
    }
    monitors
}

/// The success line and what the running seats were told. The roster is read
/// only when they were not.
fn report_success(
    old: &str,
    new: &str,
    new_dir: &Path,
    journaled: bool,
    watchdog_expected: bool,
    out: &mut impl Write,
) -> crate::error::Result<u8> {
    writeln!(out, "Renamed '{old}' → '{new}'")?;
    match told(journaled, watchdog_expected) {
        Told::Told => writeln!(out, "{}", crate::session_notice::TOLD_LINE)?,
        Told::Untold(why) => {
            let seats = crate::meta::read_bytes(new_dir)
                .map(|bytes| {
                    crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes))
                        .roster()
                        .len()
                })
                .unwrap_or_default();
            writeln!(out, "{}", crate::session_notice::untold_line(why, seats))?;
        }
    }
    Ok(0)
}

/// The live path's crash-seam refusal: the seam is a stopped-rename
/// instrument whose cuts name stopped facts only, so an armed value over a
/// live source refuses before mutation rather than running a live rename no
/// cut covers. Pure.
fn armed_live(crash: Option<&str>, old: &str) -> Result<(), Refusal> {
    match crash {
        None => Ok(()),
        Some(value) => Err(Refusal(format!(
            "Error: {CRASH_VAR}='{value}' is armed for a stopped rename, but session '{old}' is live — live crash cuts need a separate ruling. Nothing was renamed."
        ))),
    }
}

/// Whether a live rename's running seats are told, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told {
    /// The `rename` record is journaled and the watchdog that tells is expected.
    Told,
    /// Not told: the reason the untold line names.
    Untold(&'static str),
}

/// The notice outcome of a live rename: told only when the record was
/// journaled AND a watchdog is expected to fold it; a missing record is the
/// reason named first. Pure.
fn told(journaled: bool, watchdog_expected: bool) -> Told {
    if journaled && watchdog_expected {
        Told::Told
    } else if journaled {
        Told::Untold("watchdog off")
    } else {
        Told::Untold("rename not journaled")
    }
}

/// The live rename's monitor refusal: an expected watchdog is named as
/// unverified with its remedy; otherwise the events monitor is named.
/// Pure.
fn monitor_refusal(new: &str, why: &str, watchdog_expected: bool) -> Refusal {
    Refusal(if watchdog_expected {
        format!(
            "Error: the session was renamed to '{new}', but its monitor processes were not rebound ({why}). The renamed session has NO verified watchdog; run 'ae watchdog start {new}' after fixing it."
        )
    } else {
        format!(
            "Error: the session was renamed to '{new}', but its events monitor was not rebound ({why})."
        )
    })
}

/// Append the `rename` source record a session notice is armed by: for every
/// seat, or with `slot` for that one seat of a stopped rename. A failure is
/// said, and the rename stands.
fn journal_rename(
    dir: &Path,
    slot: &str,
    old: &str,
    new: &str,
    err: &mut impl Write,
) -> std::io::Result<bool> {
    let summary = format!("{old} -> {new}");
    let line = crate::tracked::event_line(&crate::tracked::EventFields::new(
        crate::time::Timestamp::now(),
        crate::session_notice::RENAME_ACTOR,
        crate::session_notice::RENAME_ACTION,
        "",
        "",
        "",
        "",
        slot,
        "",
        &summary,
        "",
    ));
    match crate::store::open(dir).append_event(&line) {
        Ok(()) => Ok(true),
        Err(why) => {
            writeln!(err, "Warning: the rename record was not journaled ({why}).")?;
            Ok(false)
        }
    }
}

/// Restarts idle chats stamped with the renamed session's uuid under its new
/// name, because the chat's argv names the session. When one cannot be
/// restarted every eligible chat is closed rather than left running for a name
/// that is gone; the error and the journal say whether the close held.
fn restart_chats(
    root: &Path,
    server: &ServerId,
    session: &str,
    dir: &Path,
    (old, err): (&str, &mut impl Write),
) -> Result<(), String> {
    let uuid = transport::observe_session_option(server, session, crate::theme::SESSION_ID_OPTION)
        .unwrap_or_default();
    if uuid.is_empty() {
        return Ok(());
    }
    let config = crate::doors::config_file(crate::shape::current(), root);
    let home = crate::console::toggle::Home::of(root, &config, Some(dir));
    let detail = match transport::observe_window_panes(server, session) {
        None => "tmux did not answer the pane listing, so a chat may still name the old session"
            .to_owned(),
        Some(panes) => {
            let chats: Vec<String> = panes
                .into_iter()
                .filter(|pane| pane.console.as_deref() == Some(uuid.as_str()))
                .filter(|pane| {
                    let id = &pane.pane_id;
                    let idle =
                        transport::observe_pane_option(server, id, crate::tmux::CHAT_IDLE_OPTION);
                    if pane.dead || idle.as_deref() == Some("yes") {
                        return true;
                    }
                    let _ = writeln!(
                        err,
                        "The chat window {id} still shows '{old}'. Send or clear your draft first. \
                        Then close and reopen the window to refresh the name."
                    );
                    false
                })
                .map(|pane| pane.pane_id)
                .collect();
            let Some(why) = chats.iter().find_map(|pane| {
                crate::console::toggle::respawn(server, pane, session, home).err()
            }) else {
                return Ok(());
            };
            let open: Vec<&str> = chats
                .iter()
                .filter(|pane| !crate::console::toggle::close(server, session, pane, &uuid, false))
                .map(String::as_str)
                .collect();
            if open.is_empty() {
                format!("{why}; its chat window was closed")
            } else {
                format!(
                    "{why}; chat pane {} could not be closed and may still name the old session",
                    open.join(", ")
                )
            }
        }
    };
    let _ = crate::store::open(dir).append_event(&crate::tracked::event_line(
        &crate::tracked::EventFields::new(
            crate::time::Timestamp::now(),
            crate::watchdog_lifecycle::RENAME_ACTOR,
            crate::session_launch::CHAT_FAILED_ACTION,
            "chat",
            "",
            "",
            "",
            "",
            "",
            &format!("the chat could not be restarted under '{session}': {detail}"),
            "",
        ),
    ));
    Err(detail)
}

// ---- stopped preflight: reads that must all hold before the intent ------

/// A proved stopped plan: every address, identity and ownership fact the
/// transaction needs, read before the first write.
struct Preflight {
    uuid: String,
    mode: WorkMode,
    origin: String,
    old_work: String,
    new_work: String,
    server_kind: String,
    server_value: String,
    warn_implicit: bool,
}

/// Count exact `key=` rows in raw meta bytes. More than one is damage: meta
/// precedence is unclassified, so a rename must not pick one.
fn count_rows(bytes: &[u8], key: &str) -> usize {
    let mut count = 0;
    for line in bytes.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r".as_slice()).unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        if let Some(at) = line.iter().position(|byte| *byte == b'=')
            && &line[..at] == key.as_bytes()
        {
            count += 1;
        }
    }
    count
}

/// One `git worktree list --porcelain` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorktreeEntry {
    path: String,
    locked: bool,
}

/// Parse `git worktree list --porcelain` through the one shared parser
/// ([`crate::git::parse_worktree_porcelain`]), keeping the two facts the
/// stopped rename proves against: the path and whether it is locked.
fn parse_worktree_porcelain(text: &str) -> Vec<WorktreeEntry> {
    crate::git::parse_worktree_porcelain(text)
        .into_iter()
        .map(|entry| WorktreeEntry {
            path: entry.path,
            locked: entry.locked,
        })
        .collect()
}

/// The recorded seat's harness, classified from its recorded binary the way
/// launch classifies commands — failing toward unknown, never guessing. (No
/// `ToolKind::` variant is named here by design: production tool branches
/// live in `tool.rs`, pinned by `tests/it/doors.rs`.)
fn seat_tool(seat: &crate::meta::RosterEntry) -> crate::tool::ToolKind {
    let binary = seat.binary.as_deref().unwrap_or("");
    let name = Path::new(binary)
        .file_name()
        .and_then(|stem| stem.to_str())
        .unwrap_or(binary);
    crate::tool::ToolKind::from_binary_name(name)
}

/// The Claude transcript path ae's exact-resume probe reads:
/// `projects/<project key>/<id>.jsonl` under an explicit config home. The key
/// comes from [`crate::carry::project_key`], the one owner, so this preflight
/// and the account carry cannot disagree about where a conversation lives.
fn transcript_path(home: &Path, cwd: &str, id: &str) -> PathBuf {
    home.join("projects")
        .join(crate::carry::project_key(Path::new(cwd)))
        .join(format!("{id}.jsonl"))
}

/// Pending-request and unreadable-evidence blockers naming `names`.
///
/// A request a rename would STRAND is a pending one with an end that names
/// the renamed session by NAME alone: an end pinned by a canonical session id
/// keeps matching after the rename, and an external SLOTLESS end (an `ae:` or
/// chat-bridge asker, an event-only sink) is bound to no session name. The source log is judged at
/// every end (any record there involves the source by construction); peer logs
/// at the ends whose recorded session is one of `names`. Unknown or corrupt
/// pending evidence blocks rather than inventing a binding. Readers are the
/// existing `SessionRead` ledger readers.
fn pending_blockers(
    root: &Path,
    names: &[&str],
    state_dir: &Path,
    state_name: &str,
) -> Result<Vec<String>, String> {
    let mut blockers = Vec::new();
    let source = crate::session::SessionRead::open(state_dir).map_err(|why| {
        format!("session '{state_name}' has an unreadable event log ({why}) — refusing to strand requests")
    })?;
    for pending in &source.pending {
        if opening_of(&source.events, &pending.id).is_none_or(|event| strands(event, None)) {
            blockers.push(format!(
                "{} {} in '{state_name}'",
                pending.id, pending.action
            ));
        }
    }
    let census = crate::lifecycle::census(root).map_err(|why| {
        format!("cannot enumerate sessions ({why}) — refusing to strand requests")
    })?;
    let sessions = census.unwrap_or_default();
    for peer in sessions {
        if names.contains(&peer.as_str()) {
            continue;
        }
        let peer_dir = crate::lifecycle::sessions_dir(root).join(&peer);
        let Ok(read) = crate::session::SessionRead::open(&peer_dir) else {
            blockers.push(format!(
                "unreadable event log in '{peer}' (repair '{peer}' first)"
            ));
            continue;
        };
        for pending in &read.pending {
            // A pending id with no matching open record is still evidence, not
            // proof of absence: block on the id rather than guessing.
            if opening_of(&read.events, &pending.id).is_none_or(|event| strands(event, Some(names)))
            {
                blockers.push(format!(
                    "{} {} in '{peer}' (cross-session)",
                    pending.id, pending.action
                ));
            }
        }
    }
    Ok(blockers)
}

/// Refuse a rename of `old` (its state at `dir`) that would strand a pending
/// request — the live and the stopped rename ask the same question.
fn stranding(root: &Path, old: &str, dir: &Path) -> Result<(), String> {
    let blockers = pending_blockers(root, &[old], dir, old)?;
    if blockers.is_empty() {
        return Ok(());
    }
    Err(format!(
        "session '{old}' has {} pending request(s) a rename would strand ({}) — close them first (reply from the target seat, or retire the holding seat), then retry",
        blockers.len(),
        blockers.join(", ")
    ))
}

/// The newest request opening (`ask`, `review` or `assign`) of `id`.
fn opening_of<'a>(
    events: &'a [crate::events::Event],
    id: &str,
) -> Option<&'a crate::events::Event> {
    events.iter().rev().find(|event| {
        event.reference.as_deref() == Some(id) && crate::events::opens_request(&event.action)
    })
}

/// Whether renaming would strand `request`: an end that matches by session
/// NAME and names the renamed session — every end when `names` is `None`
/// (the source's own log), else an end recording one of `names`.
fn strands(request: &crate::events::Event, names: Option<&[&str]>) -> bool {
    use crate::events::Identity;
    let external_asker = !request.actor_slot.is_present()
        && request.actor_session.is_present()
        && crate::tracked::is_external(&request.actor);
    let ends = [
        (
            request.actor_identity(),
            &request.actor_session,
            external_asker,
        ),
        (
            request.target_identity().unwrap_or(Identity::Display("")),
            &request.target_session,
            !request.target_slot.is_present()
                && request
                    .target
                    .as_deref()
                    .is_none_or(crate::tracked::is_external),
        ),
    ];
    ends.into_iter().any(|(identity, session, exempt)| {
        !exempt
            && !matches!(identity, Identity::Stable { .. })
            && names.is_none_or(|names| session.value().is_some_and(|name| names.contains(&name)))
    })
}

/// No other session may record the old or candidate work path, in either
/// direction. Shared by preflight and recovery: the census is re-taken at
/// each use, never carried across a durable cut.
fn sharing_check(
    root: &Path,
    sessions: &Path,
    old: &str,
    new: &str,
    recorded_work: &str,
    candidate: &Path,
) -> Result<(), String> {
    let census = crate::lifecycle::census(root)
        .map_err(|why| format!("cannot enumerate sessions ({why}) — refusing to share work"))?;
    for peer in census.unwrap_or_default() {
        if peer == old || peer == new {
            continue;
        }
        let peer_dir = sessions.join(&peer);
        let Ok(peer_bytes) = crate::meta::read_bytes(&peer_dir) else {
            continue;
        };
        let peer_work = crate::lifecycle::meta_value(&peer_bytes, "work_dir");
        if peer_work == recorded_work || peer_work == candidate.display().to_string() {
            return Err(format!(
                "session '{peer}' records the same working copy — refusing shared work"
            ));
        }
    }
    Ok(())
}

/// The explicit-home probe over one roster: `true` when an implicit or
/// unclassified home rides along (warn, do not refuse). Shared by preflight
/// and recovery; recovery re-runs it while the state still sits at the old
/// address, where old/new candidate paths are still meaningful.
fn explicit_home_check(
    roster: &[crate::meta::RosterEntry],
    old_work: &str,
    new_work: &str,
) -> Result<bool, String> {
    let mut warn_implicit = false;
    for seat in roster {
        match &seat.config_home {
            crate::meta::RecordedConfigHome::Path(home) => {
                let tool = seat_tool(seat);
                if !tool.explicit_home_is_cwd_keyed() {
                    if !tool.is_known() {
                        warn_implicit = true;
                    }
                    continue;
                }
                let Some(id) = seat.harness_session.as_deref() else {
                    continue;
                };
                if !crate::launch::id_probeable(id) {
                    continue;
                }
                let before = transcript_path(home, old_work, id);
                let after = transcript_path(home, new_work, id);
                if crate::lifecycle::path_exists(&before) && !crate::lifecycle::path_exists(&after)
                {
                    return Err(format!(
                        "seat '{}' ({}) pins an explicit config home ('{}') whose conversation '{id}' ae resumes exactly at '{old_work}' but not at '{new_work}' — renaming would force a fresh start and lose the transcript (move the transcript or use an implicit home first)",
                        seat.slot,
                        tool.as_str(),
                        home.display()
                    ));
                }
            }
            crate::meta::RecordedConfigHome::Invalid => {
                return Err(format!(
                    "seat '{}' records an unreadable config_home row — refusing over damaged identity",
                    seat.slot
                ));
            }
            _ => {
                warn_implicit = true;
            }
        }
    }
    Ok(warn_implicit)
}

/// Read the whole stopped preflight. No writes; every refusal names the
/// remedy. `crash` is carried for the local work-move check only.
#[allow(
    clippy::too_many_lines,
    reason = "one ordered admission checklist: splitting the guards across helpers would hide the before-intent order the transaction depends on"
)]
fn preflight(
    root: &Path,
    old: &str,
    new: &str,
    server: &ServerId,
    crash: Option<&str>,
    absence: Absence,
) -> Result<Preflight, String> {
    let sessions = crate::lifecycle::sessions_dir(root);
    let old_dir = sessions.join(old);
    let new_dir = sessions.join(new);
    if !crate::lifecycle::dir_exists(&old_dir) {
        return Err(format!("session '{old}' has no state directory"));
    }
    let bytes = crate::meta::read_bytes(&old_dir)
        .map_err(|why| format!("session '{old}' has no readable meta ({why})"))?;
    if crate::lifecycle::meta_value(&bytes, "session") != old {
        let recorded = crate::lifecycle::meta_value(&bytes, "session");
        return Err(format!(
            "session '{old}' records session '{recorded}' — refusing over mismatched identity (unplaced legacy state needs a manual repair)"
        ));
    }
    for key in ["session", "session_id", "work_dir", "mode", "origin"] {
        if count_rows(&bytes, key) > 1 {
            return Err(format!(
                "session '{old}' records a duplicated '{key}' row — refusing over damaged identity"
            ));
        }
    }
    let uuid = crate::lifecycle::meta_value(&bytes, "session_id");
    if crate::archive::canonical_uuid(&uuid).is_empty() {
        return Err(format!(
            "session '{old}' records no stable session UUID — refusing to mint one implicitly (explicit migration only)"
        ));
    }
    let uuid = crate::archive::canonical_uuid(&uuid);
    let mode = crate::lifecycle::meta_value(&bytes, "mode");
    let Some(mode) = WorkMode::parse(&mode) else {
        return Err(format!(
            "session '{old}' records an unknown or missing mode — refusing an unprovable work identity"
        ));
    };
    let (server_kind, server_value) = server_pair(server);
    // Positive absence on the recorded server: a missing socket with no
    // positive proof is unknown and refuses before mutation.
    match crate::transport::verify_session_absent(server, old) {
        crate::tmux::StopProbe::Absent => {}
        crate::tmux::StopProbe::Present => {
            return Err(format!(
                "session '{old}' answered live on its recorded server after no exact id resolved — refusing over unknown liveness"
            ));
        }
        crate::tmux::StopProbe::Unknown => {
            if absence == Absence::Strict {
                return Err(format!(
                    "cannot prove session '{old}' stopped: its recorded tmux server is unreachable, and a bound rename moves only a session that server positively reports absent"
                ));
            }
            // The SAME boot-time proof `end` crosses behind --assume-stopped.
            // A rename deletes no state, so it needs no acknowledgement — it
            // must not stay stricter than the verb that erases the session.
            // Every gap in the proof answers false and the refusal stands.
            if !crate::lifecycle::end::boot_proved_stopped(&old_dir, server, old) {
                return Err(format!(
                    "cannot prove session '{old}' stopped (its recorded tmux server is unreachable)"
                ));
            }
        }
    }
    if crate::transport::session_exists(server, new) {
        return Err(format!("session '{new}' already exists"));
    }
    // Reserve the name only. The helper stays with its owner through the work move.
    let plain_alias = absence == Absence::BootProof && hold_alias(root, old, &new_dir)?.0;
    match classify_node(&new_dir) {
        NodeKind::Absent => {}
        NodeKind::Symlink if plain_alias => {}
        NodeKind::Symlink => {
            return Err(format!(
                "session path '{}' is a symlink — refusing to rename through it",
                new_dir.display()
            ));
        }
        NodeKind::Regular | NodeKind::Other(_) => {
            return Err(format!(
                "session directory '{}' already exists",
                new_dir.display()
            ));
        }
    }
    let origin = crate::lifecycle::meta_value(&bytes, "origin");
    let recorded_work = crate::lifecycle::meta_value(&bytes, "work_dir");
    let (old_work, new_work) = match mode {
        WorkMode::Local => (recorded_work.clone(), recorded_work.clone()),
        WorkMode::Git | WorkMode::Full => {
            let managed = crate::lifecycle::worktrees_dir(root).join(old);
            if Path::new(&recorded_work) != managed {
                return Err(format!(
                    "session '{old}' records work_dir '{recorded_work}' but a managed '{}' session must own '{}' — refusing an unowned path (manual repair: move it into place)",
                    mode.as_str(),
                    managed.display()
                ));
            }
            // Teardown-grade root authority: the worktrees root must be a real
            // non-symlink directory, never a link ae would move through.
            let worktrees = crate::lifecycle::worktrees_dir(root);
            if is_symlink(&worktrees) || !crate::lifecycle::dir_exists(&worktrees) {
                return Err(format!(
                    "the configured worktrees root '{}' is not a real directory — refusing",
                    worktrees.display()
                ));
            }
            if !crate::lifecycle::dir_exists(Path::new(&recorded_work)) {
                return Err(format!(
                    "session '{old}' records its working copy at {recorded_work} but it is gone — restore that folder, then retry. ae end refuses too while it is gone"
                ));
            }
            // I4: every managed mode refuses a symlinked source before any
            // write — the witness would be created through the link. Local
            // moves nothing and writes nothing: its path stays its own business.
            if mode != WorkMode::Local && is_symlink(Path::new(&recorded_work)) {
                return Err(format!(
                    "session '{old}' records a working copy at {recorded_work} that is a symlink — refusing an unprovable copy"
                ));
            }
            let candidate = worktrees.join(new);
            match classify_node(&candidate) {
                NodeKind::Absent => {}
                NodeKind::Symlink => {
                    return Err(format!(
                        "managed path '{}' is a symlink — refusing to rename through it",
                        candidate.display()
                    ));
                }
                NodeKind::Regular | NodeKind::Other(_) => {
                    return Err(format!(
                        "managed path '{}' already exists — refusing to overwrite it",
                        candidate.display()
                    ));
                }
            }
            // No sharing by another session, in either direction.
            sharing_check(root, &sessions, old, new, &recorded_work, &candidate)?;
            if mode == WorkMode::Git {
                prove_git_worktree(root, old, new, &recorded_work, &candidate)?;
            }
            (recorded_work, candidate.display().to_string())
        }
    };
    if origin.is_empty() && mode != WorkMode::Local {
        return Err(format!(
            "session '{old}' records no origin — refusing a git/full move without one"
        ));
    }
    // A pending request a rename would strand refuses, naming the affected
    // request ids and the remedy.
    stranding(root, old, &old_dir)?;
    // A stopped rename performs no resume, but it must not newly break ae's
    // own exact-resume probe; the tool-specific check is shared so recovery
    // re-proves the same rule.
    let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let warn_implicit = explicit_home_check(parsed.roster(), &old_work, &new_work)?;
    // The work-move cut needs a real managed move: a local request arms
    // nothing committable, so it refuses before side effects.
    if mode == WorkMode::Local && crash == Some("after-work-move") {
        return Err(format!(
            "{CRASH_VAR}='after-work-move' names a work move, but session '{old}' is mode=local and performs none"
        ));
    }
    Ok(Preflight {
        uuid,
        mode,
        origin,
        old_work,
        new_work,
        server_kind,
        server_value,
        warn_implicit: warn_implicit && mode != WorkMode::Local,
    })
}

/// Resolve symlinked ancestors, or `None` when the path is gone. `canonicalize`
/// is not one of the inventoried entry points; the inventoried readers of
/// this file stay the same with or without it.
fn canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// `(device, inode)` of `path`, or `(0, 0)` when it cannot be read. The
/// managed-work identity witness: rename preserves both, so a retry re-proves
/// the same directory sits at the new address rather than a replacement.
fn dir_id(path: &Path) -> (u64, u64) {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the rename's work-identity fingerprint reads the managed directory it is about to move — see clippy.toml"
    )]
    let probe = std::fs::metadata(path);
    probe.map_or((0, 0), |meta| (meta.dev(), meta.ino()))
}

/// The identity witness file (#191): written into the managed work root on
/// the fresh path, re-proved on every retry, removed after completion.
const WITNESS_FILE_NAME: &str = ".ae-rename-witness";

/// Self-describing witness bytes (N3): `ae rename witness <uuid>\n` — a human
/// seeing the `git status` entry can tell what it is, and no user file
/// collides with the stale gate by accident.
const WITNESS_PREFIX: &str = "ae rename witness ";

/// Canonical witness bytes for a nonce.
fn witness_bytes(nonce: &str) -> String {
    format!("{WITNESS_PREFIX}{nonce}\n")
}

/// Whether `path` holds our own witness bytes for `nonce`: a Regular file
/// whose capped read compares exact. Links, special nodes, overlong or
/// unreadable files are never ours — a link could reach the moved-aside
/// original's witness, a FIFO would block the open. The ONE witness compare;
/// both the verifier and the remover ask it.
fn own_witness(path: &Path, nonce: &str) -> bool {
    if !matches!(classify_node(path), NodeKind::Regular) {
        return false;
    }
    let want = witness_bytes(nonce);
    read_capped(path).is_some_and(|bytes| bytes == want.as_bytes())
}

/// Whether bytes are ae's own witness spelling (an exact-canonical UUID
/// line): the stale gate replaces only these, never a foreign file.
fn witness_bytes_valid(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    text.strip_prefix(WITNESS_PREFIX)
        .and_then(|line| line.strip_suffix('\n'))
        .is_some_and(crate::archive::is_canonical_uuid)
}

/// How much of a witness file is ever read: our own bytes are 54. Anything
/// longer cannot be ours and is refused without being fully read.
const WITNESS_READ_CAP: u64 = 2048;

/// Capped bytes of the witness file: overlong or unreadable reads as `None`.
/// Callers classify first — this never opens a link or special node.
fn read_capped(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the rename's capped witness-file read after an lstat classification — see clippy.toml"
    )]
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(WITNESS_READ_CAP + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    u64::try_from(bytes.len())
        .ok()
        .filter(|len| *len <= WITNESS_READ_CAP)
        .map(|_| bytes)
}

/// Write the fresh witness into the managed work root: lstat-gated, never
/// through a link, stale-ours replaced, foreign files refused. First write of
/// the transaction: every failure refuses before the intent publish.
fn write_witness(work: &Path, nonce: &str) -> Result<(), String> {
    let path = work.join(WITNESS_FILE_NAME);
    match classify_node(&path) {
        NodeKind::Absent => {}
        NodeKind::Symlink => {
            return Err(format!(
                "'{}' is a symlink; refusing to write the rename witness through it",
                path.display()
            ));
        }
        NodeKind::Other(what) => {
            return Err(format!(
                "'{}' is {what}; refusing to write the rename witness over it",
                path.display()
            ));
        }
        NodeKind::Regular => {
            // Stale-ours (our own canonical bytes from a crashed rename) is
            // replaced; anything else is the user's file and stays untouched.
            let stale = read_capped(&path).is_some_and(|bytes| witness_bytes_valid(&bytes));
            if !stale {
                return Err(format!(
                    "'{}' is already a file ae did not write — move it aside and retry",
                    path.display()
                ));
            }
            if std::fs::remove_file(&path).is_err() {
                return Err(format!(
                    "could not replace the stale rename witness at '{}'",
                    path.display()
                ));
            }
        }
    }
    crate::init::create_exclusive(&path, witness_bytes(nonce).as_bytes(), 0o644).map_err(|why| {
        format!(
            "could not write the rename witness into '{}' ({why}) — make the directory writable and retry",
            work.display()
        )
    })
}

/// Whether the witness at `work` re-proves `intent`: legacy intents (no
/// nonce) hold the old rule; at phase complete absence reads as cleaned-up
/// (removal runs after the durable publish) while a present mismatch still
/// refuses.
fn witness_holds(work: &Path, intent: &Intent) -> bool {
    let Some(nonce) = intent.nonce.as_deref() else {
        return true;
    };
    let path = work.join(WITNESS_FILE_NAME);
    match classify_node(&path) {
        NodeKind::Absent => intent.phase == PHASE_COMPLETE,
        _ => own_witness(&path, nonce),
    }
}

/// Remove the witness after the durable complete publish (and on the re-run
/// of a completion): content-gated — only our own bytes go — and best-effort.
/// A stale witness is harmless: the next fresh rename replaces it.
fn remove_witness(work: &Path, intent: &Intent) {
    let Some(nonce) = intent.nonce.as_deref() else {
        return;
    };
    let path = work.join(WITNESS_FILE_NAME);
    if own_witness(&path, nonce) {
        let _ = std::fs::remove_file(&path);
    }
}

/// The LEGACY git administrative directory for a managed work path: origin's
/// `.git/worktrees/<leaf>`. Git suffixes the admin id on collision (#196), so
/// this spells a foreign dir for a suffixed worktree; it survives only as the
/// legacy arm of [`admin_holds`], for intent documents a ≤v2026.9.175 core
/// fingerprinted. New fingerprints resolve through [`resolve_admin_dir`].
fn admin_dir(origin: &str, work: &str) -> PathBuf {
    let leaf = Path::new(work)
        .file_name()
        .map(std::ffi::OsStr::to_owned)
        .unwrap_or_default();
    Path::new(origin).join(".git/worktrees").join(leaf)
}

/// One `rev-parse --absolute-git-dir` answer, judged: exactly one trailing
/// newline stripped (never trimmed — an origin path may end in a space), and
/// empty, relative, interior-newline or NUL answers refused. A non-UTF-8
/// origin refuses here too (the door hands lossy stdout) — parity with
/// `worktree_list`/`registered_spot`, which cannot match such paths either.
pub(crate) fn parse_git_dir_answer(out: &str) -> Option<PathBuf> {
    let line = out.strip_suffix('\n').unwrap_or(out);
    if line.is_empty() || line.contains(['\n', '\0']) {
        return None;
    }
    let path = PathBuf::from(line);
    if path.is_relative() {
        return None;
    }
    Some(path)
}

/// The session's OWN git administrative directory for `work`, asked from git
/// per attempt: the leaf spelling breaks when git suffixes the admin id
/// (#196). `None` unless the answer parses AND canonicalizes to a direct
/// child of `<origin>/.git/worktrees/` — a main-repo or walk-up answer, or an
/// origin whose `.git` is a file (separate-git-dir, submodule), fails closed
/// here and the caller refuses. Residual: a hand-forged `<work>/.git` naming
/// another live admin of the same origin is fingerprinted, then git's own move
/// validation refuses and the carrier stays pending until the forgery is
/// reverted.
fn resolve_admin_dir(origin: &str, work: &str) -> Option<PathBuf> {
    let answer = parse_git_dir_answer(&crate::git::absolute_git_dir(work.as_bytes())?)?;
    let admins = canonical(&Path::new(origin).join(".git/worktrees"))?;
    let dir = canonical(&answer)?;
    if dir.parent() == Some(admins.as_path()) {
        Some(dir)
    } else {
        None
    }
}

/// Whether the admin directory re-proves `intent` from the work address that
/// exists now (`old_work` before the move, `new_work` after): the resolved own
/// dir matches the recording — or, for an intent a ≤v2026.9.175 core recorded
/// against a suffixed id, the OLD-leaf-derived one does (`git worktree move`
/// keeps the admin id, so the old core's recording always names the old leaf,
/// before and after the move). That second arm cannot mask a real replacement
/// of a NEW recording: while own and foreign are both live their inodes
/// differ, so it accepts only after the own admin died and its inode was
/// reused by the foreign — and then the pre-move registration or the post-move
/// porcelain leg still refuses. (The zero recording is refused by the caller
/// in `work_moved`; `do_work_move` relies on the grammar, which demands a
/// whole admin witness in git mode.)
fn admin_holds(intent: &Intent, work: &str) -> bool {
    let recorded = (intent.admin_dev, intent.admin_ino);
    if let Some(own) = resolve_admin_dir(&intent.origin, work)
        && dir_id(&own) == recorded
    {
        return true;
    }
    dir_id(&admin_dir(&intent.origin, &intent.old_work)) == recorded
}

/// Whether `porcelain` registers the `name` child of `parent`: a literal hit,
/// or the same place after resolving symlinked ancestors on both sides. Git
/// canonicalizes worktree spellings (a symlinked TMPDIR prints resolved)
/// while the meta records the launch spelling, so text equality alone refuses
/// healthy moves.
fn registered_spot(entries: &[WorktreeEntry], parent: &Path, name: &str) -> Vec<usize> {
    let literal = parent.join(name).display().to_string();
    let placed = canonical(parent).map(|root| root.join(name));
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            entry.path == literal
                || placed
                    .as_ref()
                    .is_some_and(|spot| canonical(Path::new(&entry.path)).as_ref() == Some(spot))
        })
        .map(|(index, _)| index)
        .collect()
}

/// Prove the git worktree facts a move needs: the origin answers, the old
/// path is registered exactly once and unlocked, the new path is not, and no
/// submodule marker forces a manual move.
fn prove_git_worktree(
    root: &Path,
    old: &str,
    new: &str,
    old_work: &str,
    candidate: &Path,
) -> Result<(), String> {
    let sessions = crate::lifecycle::sessions_dir(root);
    let old_dir = sessions.join(old);
    let bytes = crate::meta::read_bytes(&old_dir)
        .map_err(|why| format!("session '{old}' has no readable meta ({why})"))?;
    let origin = crate::lifecycle::meta_value(&bytes, "origin");
    git_registration_check(
        &origin,
        &crate::lifecycle::worktrees_dir(root),
        old,
        new,
        old_work,
        candidate,
    )
}

/// The git registration re-proof for recovery, phase-aware: before the work
/// moves it demands the fresh shape (old registered once and unlocked, new
/// absent); after the move it demands the moved shape (new registered once,
/// old absent). A moved worktree re-locked or unregistered under a parked
/// transaction refuses here rather than failing mid-step.
fn git_recovery_check(root: &Path, intent: &Intent) -> Result<(), String> {
    let worktrees = crate::lifecycle::worktrees_dir(root);
    let listed = crate::git::worktree_list(intent.origin.as_bytes()).ok_or_else(|| {
        format!(
            "origin '{}' did not answer 'git worktree list --porcelain' — refusing",
            intent.origin
        )
    })?;
    let entries = parse_worktree_porcelain(&listed);
    let olds = registered_spot(&entries, &worktrees, &intent.old);
    let news = registered_spot(&entries, &worktrees, &intent.new);
    let old_gone = matches!(classify_node(Path::new(&intent.old_work)), NodeKind::Absent);
    if old_gone {
        if news.len() != 1 || !olds.is_empty() {
            return Err(format!(
                "'{}' is not coherently registered at '{}' after the recorded move — refusing (run 'git -C '{}' worktree repair', then retry the rename)",
                intent.new_work, intent.origin, intent.new_work
            ));
        }
        return Ok(());
    }
    git_registration_check(
        &intent.origin,
        &worktrees,
        &intent.old,
        &intent.new,
        &intent.old_work,
        Path::new(&intent.new_work),
    )
}

/// The registration facts a git move needs, re-taken at each use: the origin
/// answers, the old path is registered exactly once and unlocked, the new
/// path is not, and no submodule marker forces a manual move.
fn git_registration_check(
    origin: &str,
    worktrees: &Path,
    old: &str,
    new: &str,
    old_work: &str,
    candidate: &Path,
) -> Result<(), String> {
    let listed = crate::git::worktree_list(origin.as_bytes()).ok_or_else(|| {
        format!("origin '{origin}' did not answer 'git worktree list --porcelain' — refusing")
    })?;
    let entries = parse_worktree_porcelain(&listed);
    let olds = registered_spot(&entries, worktrees, old);
    if olds.is_empty() {
        return Err(format!(
            "'{old_work}' is not a registered worktree of '{origin}' — refusing (restore the registration)"
        ));
    }
    if olds.len() > 1 {
        return Err(format!(
            "'{old_work}' is registered {} times in '{origin}' — refusing over damaged registration",
            olds.len()
        ));
    }
    if !registered_spot(&entries, worktrees, new).is_empty() {
        return Err(format!(
            "'{}' is already a registered worktree of '{origin}' — refusing without force",
            candidate.display()
        ));
    }
    if entries[olds[0]].locked {
        return Err(format!(
            "'{old_work}' is a locked worktree — refusing (unlock it with 'git worktree unlock' first)"
        ));
    }
    if crate::lifecycle::path_exists(Path::new(old_work).join(".gitmodules").as_path()) {
        return Err(format!(
            "'{old_work}' carries submodules — refusing an automatic move (move it by hand, then end and relaunch)"
        ));
    }
    Ok(())
}

/// The renamed session's workspace manifest, published and CHECKED: the
/// caller fails the rename on the returned error rather than printing success
/// over an unpublished manifest. (The status bar is the caller's job: the
/// live path redresses the pre-mutation look, and a stopped session has no
/// live bar to redress.)
fn publish_manifest(dir: &Path, name: &str) -> Result<(), String> {
    let manifest = expected_manifest(dir, name);
    crate::session_launch::assets::publish_document(&dir.join("workspace.md"), &manifest).map_err(
        |why| {
            format!(
                "could not publish {} ({why})",
                dir.join("workspace.md").display()
            )
        },
    )
}

// ---- stopped steps: verify-or-act, so a retry converges ------------------

/// Whether the managed work already lives at its new address with coherent
/// registration. Local mode has no move: always true.
fn work_moved(root: &Path, intent: &Intent) -> bool {
    if intent.mode == WorkMode::Local {
        return true;
    }
    // The old address must be entirely gone — a symlink planted there is an
    // occupant entry, not absence.
    if !matches!(classify_node(Path::new(&intent.old_work)), NodeKind::Absent) {
        return false;
    }
    if !crate::lifecycle::dir_exists(Path::new(&intent.new_work))
        || is_symlink(Path::new(&intent.new_work))
    {
        return false;
    }
    // The witness: the same directory the intent fingerprinted, not a
    // replacement that happens to sit at the new spelling.
    if (intent.work_dev, intent.work_ino) == (0, 0)
        || dir_id(Path::new(&intent.new_work)) != (intent.work_dev, intent.work_ino)
    {
        return false;
    }
    // The nonce (#191): a recreated directory reuses `(device, inode)` on
    // Linux but cannot repeat the minted bytes.
    if !witness_holds(Path::new(&intent.new_work), intent) {
        return false;
    }
    if intent.mode != WorkMode::Git {
        return true;
    }
    // The administrative identity likewise: `git worktree move` preserves
    // the admin directory while repointing its `gitdir` file, so a recreated
    // worktree at the same spelling fails here. The admin needs no new
    // witness of its own (N4): a git-shaped admin replacement always replaces
    // the nonce-bearing work beside it, and the porcelain below proves one
    // admin still points at the work. Manual admin surgery on an
    // inode-reusing filesystem stays a named residual.
    if (intent.admin_dev, intent.admin_ino) == (0, 0) || !admin_holds(intent, &intent.new_work) {
        return false;
    }
    let Some(listed) = crate::git::worktree_list(intent.origin.as_bytes()) else {
        return false;
    };
    let entries = parse_worktree_porcelain(&listed);
    let worktrees = crate::lifecycle::worktrees_dir(root);
    registered_spot(&entries, &worktrees, &intent.new).len() == 1
        && registered_spot(&entries, &worktrees, &intent.old).is_empty()
}

/// Perform the managed work move, then verify it. Same-filesystem rename for
/// a full copy (a cross-device move refuses rather than copying); the typed
/// `git worktree move` for git, which refuses main/locked/submodule cases
/// before moving anything.
fn do_work_move(root: &Path, intent: &Intent) -> Result<(), String> {
    if intent.mode == WorkMode::Local {
        return Err("no work move exists in local mode".to_owned());
    }
    if is_symlink(Path::new(&intent.old_work)) {
        return Err(format!(
            "the working copy at '{}' became a symlink mid-transaction — refusing",
            intent.old_work
        ));
    }
    // Re-prove the fingerprinted identity BEFORE either move: the carrier's
    // witness must describe the directory standing at the old address right
    // now — not a same-spelling replacement, and not a zero fingerprint no
    // publish step emits. A move first and a check afterward would strand
    // real work on a forged or stale carrier. The nonce rides the same
    // verdict (#191): a recreated directory reuses the fingerprint.
    if dir_id(Path::new(&intent.old_work)) != (intent.work_dev, intent.work_ino)
        || !witness_holds(Path::new(&intent.old_work), intent)
    {
        return Err(format!(
            "the working copy at '{}' does not match the recorded identity — refusing to move an unproved directory",
            intent.old_work
        ));
    }
    // The admin re-proof stays `(device, inode)`-only (N4): the work nonce
    // above already refuses every git-shaped replacement of the pair.
    if intent.mode == WorkMode::Git && !admin_holds(intent, &intent.old_work) {
        return Err(format!(
            "the git administrative directory for '{}' does not match the recorded identity — refusing to move an unproved worktree",
            intent.old_work
        ));
    }
    // The fresh preflight proves the destination absent once, but a retry
    // converges without it: after a crash at `after-intent` that proof is
    // stale, and `rename(2)` onto a planted link or directory would delete
    // an unowned entry. Require lstat absence immediately pre-move, naming
    // every other node.
    match classify_node(Path::new(&intent.new_work)) {
        NodeKind::Absent => {}
        NodeKind::Symlink => {
            return Err(format!(
                "the managed path for '{}' became a symlink mid-transaction — refusing",
                intent.new
            ));
        }
        NodeKind::Regular | NodeKind::Other(_) => {
            return Err(format!(
                "managed path '{}' appeared mid-transaction — refusing to overwrite it",
                intent.new_work
            ));
        }
    }
    if intent.mode == WorkMode::Git {
        if !crate::git::worktree_move(
            intent.origin.as_bytes(),
            intent.old_work.as_bytes(),
            intent.new_work.as_bytes(),
        ) {
            return Err(format!(
                "git refused 'worktree move {} {}' in '{}' — fix the registration and retry",
                intent.old_work, intent.new_work, intent.origin
            ));
        }
    } else {
        match std::fs::rename(&intent.old_work, &intent.new_work) {
            Ok(()) => {}
            Err(why) if why.kind() == std::io::ErrorKind::CrossesDevices => {
                return Err(format!(
                    "cannot move '{}' to '{}' across devices ({why}) — refusing rather than copying",
                    intent.old_work, intent.new_work
                ));
            }
            Err(why) => {
                return Err(format!(
                    "could not move '{}' to '{}' ({why})",
                    intent.old_work, intent.new_work
                ));
            }
        }
    }
    if work_moved(root, intent) {
        Ok(())
    } else {
        Err(format!(
            "moved '{}' to '{}' but the result does not verify (old address lingers or registration incoherent)",
            intent.old_work, intent.new_work
        ))
    }
}

/// An alias can lead back to the source itself. Only a real directory holds identity.
fn holds_uuid(dir: &Path, intent: &Intent) -> bool {
    crate::store::node_meta(dir).is_ok_and(|node| node.is_dir())
        && crate::meta::session_id_in(dir) == intent.uuid
}

/// Whether the state directory already lives at its new address with the
/// intent's UUID. The old address must be entirely gone (lstat: a planted
/// link is an occupant, not absence).
fn state_moved(root: &Path, intent: &Intent) -> bool {
    let sessions = crate::lifecycle::sessions_dir(root);
    matches!(classify_node(&sessions.join(&intent.old)), NodeKind::Absent)
        && holds_uuid(&sessions.join(&intent.new), intent)
}

type AliasHold = (bool, Option<std::fs::File>);

/// A retargeter holds its own session lock, not the alias lock. Never wait
/// for a third lifecycle lock. Rename-back already holds the owner's lock.
fn hold_alias(root: &Path, old: &str, dir: &Path) -> Result<AliasHold, String> {
    let Some(target) = aliases::target(dir) else {
        return Ok((false, None));
    };
    let name = target
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or("invalid alias name")?;
    let sessions = crate::lifecycle::sessions_dir(root);
    // A missing owner may be between its move and retarget, so lock even a stale alias.
    let usable = crate::lifecycle::name_is_usable(root, name);
    if !usable && !matches!(classify_node(&target), NodeKind::Absent) {
        return Err("invalid helper alias owner".to_owned());
    }
    let held = (name != old)
        .then(|| crate::lifecycle::lock_in(&sessions, name, std::time::Duration::ZERO))
        .transpose()
        .map_err(|why| match why.kind() {
            std::io::ErrorKind::WouldBlock => format!("alias owner {name:?} is busy"),
            kind => format!("could not lock alias owner {name:?} ({kind})"),
        })?;
    if aliases::target(dir).as_ref() != Some(&target) {
        return Err("helper alias changed while locking its owner".to_owned());
    }
    Ok((true, held))
}

/// Move the state directory without claiming any link, then verify it.
#[cfg(test)]
fn do_state_move(root: &Path, intent: &Intent) -> Result<(), String> {
    move_dir(root, intent, false, &mut Vec::new())
}

fn move_dir(root: &Path, intent: &Intent, plain: bool, err: &mut impl Write) -> Result<(), String> {
    let sessions = crate::lifecycle::sessions_dir(root);
    let old_dir = sessions.join(&intent.old);
    let new_dir = sessions.join(&intent.new);
    if is_symlink(&old_dir) {
        return Err(format!(
            "the session path for '{}' became a symlink mid-transaction — refusing",
            intent.old
        ));
    }
    // A directory cannot replace a symlink. Hold publication and the owner
    // across the two syscalls, after every work and movement check.
    let publication =
        crate::store::binding::movement(&old_dir, &new_dir).map_err(|why| why.to_string())?;
    let (claim, _owner) = if plain {
        hold_alias(root, &intent.old, &new_dir)?
    } else {
        (false, None)
    };
    match classify_node(&new_dir) {
        NodeKind::Absent => expire(&new_dir, err)?,
        NodeKind::Symlink if claim => {
            expire(&new_dir, err)?;
            aliases::reclaim(&new_dir)
                .map_err(|why| format!("cannot reclaim alias '{}' ({why})", new_dir.display()))?;
        }
        NodeKind::Symlink => {
            return Err(format!(
                "the session path for '{}' became a symlink mid-transaction — refusing",
                intent.new
            ));
        }
        NodeKind::Regular | NodeKind::Other(_) => {
            return Err(format!(
                "session directory '{}' appeared mid-transaction — refusing to overwrite it",
                new_dir.display()
            ));
        }
    }
    std::fs::rename(&old_dir, &new_dir).map_err(|why| {
        let context = if claim { "helper alias removed; " } else { "" };
        format!(
            "{context}could not move the state directory '{}' to '{}' ({why})",
            old_dir.display(),
            new_dir.display()
        )
    })?;
    drop(publication);
    if state_moved(root, intent) {
        Ok(())
    } else {
        Err("moved the state directory but the result does not verify".to_owned())
    }
}

/// Whether the new meta coherently names the new session and managed work
/// path with the stable UUID and all other rows retained.
fn meta_coherent(root: &Path, intent: &Intent) -> bool {
    let dir = crate::lifecycle::sessions_dir(root).join(&intent.new);
    let Ok(bytes) = crate::meta::read_bytes(&dir) else {
        return false;
    };
    if crate::lifecycle::meta_value(&bytes, "session") != intent.new {
        return false;
    }
    if crate::lifecycle::meta_value(&bytes, "session_id") != intent.uuid {
        return false;
    }
    if intent.mode == WorkMode::Local {
        return true;
    }
    crate::lifecycle::meta_value(&bytes, "work_dir") == intent.new_work
}

/// Publish the coherent meta as ONE atomic replacement: the new `session`
/// and (for managed modes) the new `work_dir`, every other byte preserved.
/// Two separate row rewrites could strand a crash between them; one replace
/// cannot.
fn do_meta(root: &Path, intent: &Intent) -> Result<(), String> {
    let dir = crate::lifecycle::sessions_dir(root).join(&intent.new);
    let bytes = crate::meta::read_bytes(&dir)
        .map_err(|why| format!("could not read the new meta ({why})"))?;
    let mut lines: Vec<Vec<u8>> = bytes.split(|b| *b == b'\n').map(<[u8]>::to_vec).collect();
    // The file ends in a newline, so the split leaves one empty final
    // element; anything else empty is a blank line, preserved as-is.
    let mut sessions = 0;
    let mut works = 0;
    for line in &mut lines {
        let key = line.iter().position(|b| *b == b'=').map(|at| &line[..at]);
        if key == Some(b"session".as_slice()) {
            sessions += 1;
            if sessions == 1 {
                let mut next = b"session=".to_vec();
                next.extend_from_slice(intent.new.as_bytes());
                *line = next;
            }
        } else if key == Some(b"work_dir".as_slice()) {
            works += 1;
            if works == 1 && intent.mode != WorkMode::Local {
                let mut next = b"work_dir=".to_vec();
                next.extend_from_slice(intent.new_work.as_bytes());
                *line = next;
            }
        }
    }
    if sessions != 1 {
        return Err(format!(
            "the new meta carries {sessions} 'session' rows — refusing over damaged identity"
        ));
    }
    if intent.mode != WorkMode::Local && works != 1 {
        return Err(format!(
            "the new meta carries {works} 'work_dir' rows — refusing over damaged identity"
        ));
    }
    // Byte-exact join: every row but the two renamed ones survives byte for
    // byte. A non-UTF-8 meta cannot cross `replace`'s `&str`, so it refuses
    // loudly here rather than lossily rewriting history.
    let mut next: Vec<u8> = Vec::with_capacity(bytes.len() + 64);
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            next.push(b'\n');
        }
        next.extend_from_slice(line);
    }
    let next = std::str::from_utf8(&next)
        .map_err(|_| "the new meta is not UTF-8 — refusing a lossy rewrite".to_owned())?;
    crate::meta::replace(&dir, next)
        .map_err(|why| format!("could not publish the coherent meta ({})", why.cause()))?;
    if meta_coherent(root, intent) {
        Ok(())
    } else {
        Err("published the coherent meta but it does not read back".to_owned())
    }
}

/// The manifest facts, read once from the new meta for both publication and
/// verification, so the check compares against canonical expected bytes
/// rather than fragments.
struct ManifestInputs {
    origin: String,
    work_dir: String,
    mode: String,
    main_pane: String,
    config_files: Vec<PathBuf>,
}

/// Read the manifest facts from the meta in `dir`.
fn manifest_inputs(dir: &Path) -> ManifestInputs {
    let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    let value = |key: &str| crate::lifecycle::meta_value(&bytes, key);
    let origin = or_dot(value("origin"));
    let work_dir = or_dot(value("work_dir"));
    let mode = value("mode");
    let mode = if mode.is_empty() {
        "local".to_owned()
    } else {
        mode
    };
    let main_pane = value("main_pane");
    let main_pane = if main_pane.is_empty() {
        "%0".to_owned()
    } else {
        main_pane
    };
    let mut config_files: Vec<PathBuf> = Vec::new();
    let recorded = value("config");
    if !recorded.is_empty() {
        config_files.push(PathBuf::from(recorded));
    }
    if let Some(local) = crate::config::local_overlay(dir, &origin) {
        config_files.push(local);
    }
    ManifestInputs {
        origin,
        work_dir,
        mode,
        main_pane,
        config_files,
    }
}

/// Render the canonical expected manifest for the renamed session.
fn expected_manifest(dir: &Path, name: &str) -> String {
    manifest_over(dir, name, &manifest_inputs(dir).config_files)
}

/// The canonical manifest of session `name` from the facts in `dir`'s meta,
/// layered over `config_files`. A worker's start renders over the very files its
/// context was rendered from, so the pointer and its target share one winner.
pub(crate) fn manifest_over(dir: &Path, name: &str, config_files: &[PathBuf]) -> String {
    let inputs = manifest_inputs(dir);
    crate::render::manifest_document(
        dir,
        name,
        &inputs.work_dir,
        &inputs.origin,
        &inputs.mode,
        &inputs.main_pane,
        config_files,
    )
}

/// Whether the checked assets are all current: the manifest is byte-exact
/// the canonical render, every helper link resolves to the session core, and
/// required provider context is byte-exact with no strays.
fn assets_ready(root: &Path, intent: &Intent) -> bool {
    let dir = crate::lifecycle::sessions_dir(root).join(&intent.new);
    if !manifest_ready(&dir, intent) {
        return false;
    }
    if !helpers_ready(&dir) {
        return false;
    }
    opencode_current(&dir, intent)
}

/// Whether `workspace.md` is byte-exact the canonical manifest: no stale
/// line, fragment, or address can pass, in either prefix direction.
fn manifest_ready(dir: &Path, intent: &Intent) -> bool {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the rename's asset check reads back what its own checked publication wrote — see clippy.toml"
    )]
    let current = std::fs::read(dir.join("workspace.md")).unwrap_or_default();
    current == expected_manifest(dir, &intent.new).as_bytes()
}

/// Whether every helper link resolves to the session's own core: a symlink
/// that dangles, or was repointed at another binary, is not a checked asset.
/// The expected target is the recorded `ae_core` pin while it exists, else
/// the running core that a repair would link — check and repair agree, so a
/// repaired directory always verifies. With neither provable there is no
/// expected target at all, and readiness fails loudly instead of blessing
/// arbitrary links.
fn helpers_ready(dir: &Path) -> bool {
    helpers_ready_with(dir, helper_core(dir))
}

/// [`helpers_ready`] against an explicit expected core, so the unproved-core
/// rule pins deterministically.
fn helpers_ready_with(dir: &Path, expected: Option<PathBuf>) -> bool {
    let Some(pinned) = expected else {
        return false;
    };
    crate::shim::HELPERS.iter().all(|helper| {
        let link = dir.join(helper.name);
        if !is_symlink(&link) {
            return false;
        }
        // `read_link` is not an inventoried entry point: it classifies the
        // link the rename published without following it.
        let target = std::fs::read_link(&link).unwrap_or_default();
        target == pinned && crate::lifecycle::path_exists(&target)
    })
}

/// The core a correct helper link addresses — and the one a repair links:
/// the recorded pin while it exists, else the running core.
fn helper_core(dir: &Path) -> Option<PathBuf> {
    if let Ok(bytes) = crate::meta::read_bytes(dir) {
        let recorded = crate::lifecycle::meta_value(&bytes, "ae_core");
        if !recorded.is_empty() && crate::lifecycle::path_exists(Path::new(&recorded)) {
            return Some(PathBuf::from(recorded));
        }
    }
    crate::shape::resolved_exe()
}

/// One required provider-context pair with its canonical bytes, plus stray
/// pairs no roster seat requires (removed, never verified).
struct OpencodePlan {
    required: Vec<OpencodeFile>,
    strays: Vec<(PathBuf, PathBuf)>,
}

/// A context markdown plus its pointer file, byte-exact.
struct OpencodeFile {
    slot: String,
    md: PathBuf,
    json: PathBuf,
    md_bytes: Vec<u8>,
    json_bytes: Vec<u8>,
}

/// Plan the generated provider context from the seat tools — required pairs
/// from seats whose tool takes the config-file channel, never from whatever
/// files happen to be present. A resume regenerates these through the
/// production launcher; the rename republishes them so no stale absolute
/// pointer to the old address survives a stopped session.
fn opencode_plan(dir: &Path, intent: &Intent) -> Result<OpencodePlan, String> {
    let bytes = crate::meta::read_bytes(dir)
        .map_err(|why| format!("could not read the new meta ({why})"))?;
    let value = |key: &str| crate::lifecycle::meta_value(&bytes, key);
    let mut config_files: Vec<PathBuf> = Vec::new();
    let recorded = value("config");
    if !recorded.is_empty() {
        config_files.push(PathBuf::from(recorded));
    }
    if let Some(local) = crate::config::local_overlay(dir, &value("origin")) {
        config_files.push(local);
    }
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let mut required = Vec::new();
    let mut wanted: Vec<String> = Vec::new();
    for seat in meta.roster() {
        if !seat_tool(seat).needs_generated_context() {
            continue;
        }
        let safe = crate::launch::safe_slot(&seat.slot);
        wanted.push(safe.clone());
        let new_work = &intent.new_work;
        let (seat_dir, provenance) = match crate::meta::raw_seat_work_dir(&bytes, &seat.slot) {
            Ok(None) => (new_work.clone(), crate::meta::SeatProvenance::Inherited),
            Ok(Some(row)) => (row, crate::meta::SeatProvenance::Explicit),
            Err(why) => return Err(why),
        };
        let ctx = crate::render::seat_context_document(
            dir,
            &intent.new,
            &seat_dir,
            &seat.slot,
            &config_files,
            provenance,
        );
        let md = dir.join(format!("opencode.{safe}.md"));
        let json = dir.join(format!("opencode.{safe}.json"));
        let pointer = crate::json::Value::Str(md.display().to_string()).render();
        required.push(OpencodeFile {
            slot: seat.slot.clone(),
            md,
            json,
            md_bytes: format!("{ctx}\n").into_bytes(),
            json_bytes: format!("{{\"instructions\":[{pointer}]}}\n").into_bytes(),
        });
    }
    // Strays: generated pairs no roster seat requires. Their pointers name a
    // past address; leaving them would leave stale absolute paths behind.
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the rename's stray-asset scan enumerates only its generated opencode.* pair names — see clippy.toml"
    )]
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(why) => {
            return Err(format!("could not enumerate {} ({why})", dir.display()));
        }
    };
    let mut stray_stems: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        for suffix in [".md", ".json"] {
            if let Some(stem) = name
                .strip_prefix("opencode.")
                .and_then(|rest| rest.strip_suffix(suffix))
            {
                let stem = stem.to_owned();
                if !wanted.contains(&stem) && !stray_stems.contains(&stem) {
                    stray_stems.push(stem);
                }
            }
        }
    }
    let strays = stray_stems
        .into_iter()
        .map(|stem| {
            (
                dir.join(format!("opencode.{stem}.md")),
                dir.join(format!("opencode.{stem}.json")),
            )
        })
        .collect();
    Ok(OpencodePlan { required, strays })
}

/// Whether generated provider context needs no work: every required pair is
/// byte-exact the canonical render, and no stray pair survives. A deleted
/// required pair therefore forces republication — absence is never ready.
fn opencode_current(dir: &Path, intent: &Intent) -> bool {
    let Ok(plan) = opencode_plan(dir, intent) else {
        return false;
    };
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the rename's asset check reads back what its own checked publication wrote — see clippy.toml"
    )]
    let read = |path: &Path| std::fs::read(path).unwrap_or_default();
    if plan
        .required
        .iter()
        .any(|file| read(&file.md) != file.md_bytes || read(&file.json) != file.json_bytes)
    {
        return false;
    }
    if plan
        .strays
        .iter()
        .any(|(md, json)| crate::lifecycle::path_exists(md) || crate::lifecycle::path_exists(json))
    {
        return false;
    }
    true
}

/// Republish the checked assets: manifest, helper links (repaired to the
/// running core when one is missing), and generated provider context for
/// slots the launch generated any for. Then verify all three.
fn do_assets(root: &Path, intent: &Intent) -> Result<(), String> {
    let dir = crate::lifecycle::sessions_dir(root).join(&intent.new);
    let plan = opencode_plan(&dir, intent)?;
    publish_manifest(&dir, &intent.new)?;
    if !helpers_ready(&dir) {
        let core = helper_core(&dir).ok_or_else(|| {
            "a helper link is wrong and no core can be proven to repair it".to_owned()
        })?;
        let wait = crate::watchdog_lifecycle::BRIEF_LOCK_WAIT;
        crate::watchdog_lifecycle::hold_starts(&dir, wait)
            .map_err(|why| why.to_string())
            .and_then(|starts| crate::session_launch::assets::write_helpers(&dir, &core, &starts))
            .map_err(|why| format!("could not repair helper links ({why})"))?;
    }
    // Generated provider context from the seat-tool plan: required pairs
    // published byte-exact, strays removed, then the whole asset set
    // verified — never trusted from whatever files happen to be present.
    for file in &plan.required {
        crate::session_launch::assets::publish_document(
            &file.md,
            &String::from_utf8_lossy(&file.md_bytes),
        )
        .map_err(|why| {
            format!(
                "could not republish generated context for '{}' ({why})",
                file.slot
            )
        })?;
        crate::session_launch::assets::publish_document(
            &file.json,
            &String::from_utf8_lossy(&file.json_bytes),
        )
        .map_err(|why| {
            format!(
                "could not republish generated context pointer for '{}' ({why})",
                file.slot
            )
        })?;
    }
    for (md, json) in &plan.strays {
        for stray in [md, json] {
            match std::fs::remove_file(stray) {
                Ok(()) => {}
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
                Err(why) => {
                    return Err(format!(
                        "could not remove stray generated context '{}' ({why})",
                        stray.display()
                    ));
                }
            }
        }
    }
    if assets_ready(root, intent) {
        Ok(())
    } else {
        Err("published the checked assets but they do not verify".to_owned())
    }
}

/// Record one phase and prove it read back.
fn advance(root: &Path, intent: &mut Intent, phase: &str) -> Result<(), String> {
    phase.clone_into(&mut intent.phase);
    publish_intent(root, intent)
}

/// Publish the durable result and prove it: the intent at `complete` IS the
/// result a retry reads instead of duplicating.
fn publish_result(root: &Path, intent: &mut Intent) -> Result<(), String> {
    advance(root, intent, PHASE_COMPLETE)
}

// ---- stopped orchestration: fresh transaction and proved retry ----------

/// An old name carries one historical identity only when every attributable
/// transaction agrees, including those whose original destination has gone.
pub(crate) fn completed_identity(root: &Path, old: &str) -> Option<String> {
    let mut id = None;
    for entry in crate::lifecycle::session_entries(root).ok()?? {
        let path = entry.ok()?.path();
        if matches!(carrier_addr(&path), CarrierAddr::Literal { old: from, .. } if from != old) {
            continue;
        }
        let Some(row) = classify_file(&path) else {
            continue;
        };
        let intent = row.result.ok()?;
        if intent.old == old {
            if intent.phase != PHASE_COMPLETE
                || id.as_ref().is_some_and(|prior| prior != &intent.uuid)
            {
                return None;
            }
            id = Some(intent.uuid);
        }
    }
    id
}

/// A non-complete intent that names `old` or `new` without being this pair:
/// another transaction is pending over one of our names.
/// Every carrier file under the sessions root (live carriers only; rotated
/// `.intent.complete` history is never consulted).
fn carrier_files(root: &Path) -> Vec<PathBuf> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the rename's intent scan — recovery must see a peer transaction before starting its own, see clippy.toml"
    )]
    let Ok(entries) = std::fs::read_dir(crate::lifecycle::sessions_dir(root)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| !matches!(carrier_addr(path), CarrierAddr::Ignored))
        .collect();
    files.sort();
    files
}

/// A non-complete intent that names `old` or `new` without being this pair:
/// another transaction is pending over one of our names. Unrelated literal
/// pairs filter by validated filename BEFORE any read, so a malformed C→D
/// carrier never blocks a fresh A→B; digest carriers (absurd-length names
/// only) must be read to attribute, and unattributable damage refuses
/// loudly. The exact pair is owned by `stopped`, never a conflict.
fn conflicting_intent(root: &Path, old: &str, new: &str) -> Result<Option<Intent>, String> {
    for path in carrier_files(root) {
        let relevant = match carrier_addr(&path) {
            CarrierAddr::Ignored => false,
            CarrierAddr::Literal { old: o, new: n } => {
                (o != old || n != new) && (o == old || o == new || n == old || n == new)
            }
            CarrierAddr::Digest => true,
        };
        if !relevant {
            continue;
        }
        let Some(classified) = classify_file(&path) else {
            continue;
        };
        let scope = match (&classified.old, &classified.new) {
            (Some(old), Some(new)) => format!("for '{old}' → '{new}'"),
            _ => "that names no attributable pair".to_owned(),
        };
        match classified.result {
            Err(why) => {
                // Attributed damage blocks only its own endpoints; genuinely
                // unattributable damage stays global. A foreign-stem A→B
                // carrier must not deny an unrelated C→D rename.
                let overlaps = match (&classified.old, &classified.new) {
                    (Some(o), Some(n)) => o == old || o == new || n == old || n == new,
                    _ => true,
                };
                if overlaps {
                    return Err(format!(
                        "a damaged rename carrier {scope} is pending ({why})"
                    ));
                }
            }
            Ok(intent) => {
                if intent.phase == PHASE_COMPLETE {
                    continue;
                }
                if intent.old == old || intent.old == new || intent.new == old || intent.new == new
                {
                    return Ok(Some(intent));
                }
            }
        }
    }
    Ok(None)
}

/// The retry command that converges one transaction forward.
fn retry_command(intent: &Intent) -> String {
    format!("ae rename {} {}", intent.old, intent.new)
}

/// How a transaction driver ends: clean completion, a checked failure with
/// its retry text, or a terminal crash-cut exit. Crash exits carry no message
/// — the boundary and timeout diagnostics are already on the stream, and no
/// later reporter may speak after the cut.
#[derive(Debug)]
pub(crate) enum TxnError {
    Fail(String),
    Crash(u8),
}

impl From<String> for TxnError {
    fn from(why: String) -> Self {
        Self::Fail(why)
    }
}

/// How a stopped rename proves its session is not running on the recorded
/// server, at each point of use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Absence {
    /// A positive absence, or, when the recorded server is unreachable, the
    /// boot-time proof `end` crosses behind `--assume-stopped`.
    BootProof,
    /// A positive absence only: the bound rename.
    Strict,
}

/// The stopped rename: preflight, durable intent, settled moves, checked
/// assets, durable result. Every failure names committed paths, remaining
/// work and the proved retry; nothing after the intent is left to a manual
/// rollback.
#[allow(
    clippy::too_many_arguments,
    reason = "one ordered handoff: root, the locked pair, the recorded server, the seam, the absence proof and both streams travel together"
)]
fn stopped(
    root: &Path,
    old: &str,
    new: &str,
    server: &ServerId,
    (crash, actor): (Option<&str>, &str),
    absence: Absence,
    events: &mut Option<crate::store::EventsHold>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    // A recorded carrier for this exact pair decides first: recover a
    // pending transaction, converge a durable result, refuse damage — never
    // a new ordinary rename over any of them.
    match read_carrier(root, old, new) {
        Carrier::Pending(intent) => {
            return recover_as(
                root,
                old,
                new,
                &intent,
                (crash, actor),
                absence,
                events,
                out,
                err,
            );
        }
        Carrier::Complete(intent) => {
            return converge_completed(
                root,
                old,
                new,
                &intent,
                server,
                (crash, actor),
                absence,
                events,
                out,
                err,
            );
        }
        Carrier::Damaged(damaged) => {
            writeln!(
                err,
                "Error: a damaged rename carrier for '{old}' → '{new}' is pending ({}) — repair or remove it by hand. Nothing was renamed.",
                damaged.why
            )?;
            return Ok(EXIT_FAILED);
        }
        Carrier::Missing => {}
    }
    if let Some(other) = match conflicting_intent(root, old, new) {
        Ok(found) => found,
        Err(why) => {
            writeln!(err, "Error: {why}. Nothing was renamed.")?;
            return Ok(EXIT_FAILED);
        }
    } {
        writeln!(
            err,
            "Error: rename '{}' → '{}' is already in progress at phase '{}' — retry '{}' first. Nothing was renamed.",
            other.old,
            other.new,
            other.phase,
            retry_command(&other)
        )?;
        return Ok(EXIT_FAILED);
    }
    let plan = match preflight(root, old, new, server, crash, absence) {
        Ok(plan) => plan,
        Err(why) => {
            writeln!(err, "Error: {why}. Nothing was renamed.")?;
            return Ok(EXIT_FAILED);
        }
    };
    stopped_fresh(root, old, new, plan, (crash, actor), events, out, err)
}

/// A completed carrier that no longer converges idempotently: the names were
/// reused by a fresh session. Re-prove the whole fresh preflight first; only
/// then rotate the old result aside (preserved byte-for-byte, consulted by
/// nothing) and start the new transaction. A failed preflight keeps the old
/// result untouched.
#[allow(
    clippy::too_many_arguments,
    reason = "one ordered handoff: root, the locked pair, the carrier, the seam, and both streams travel together through every rename entry"
)]
fn converge_completed(
    root: &Path,
    old: &str,
    new: &str,
    intent: &Intent,
    server: &ServerId,
    (crash, actor): (Option<&str>, &str),
    absence: Absence,
    events: &mut Option<crate::store::EventsHold>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let sessions = crate::lifecycle::sessions_dir(root);
    if !crate::lifecycle::path_exists(&sessions.join(old))
        && holds_uuid(&sessions.join(new), intent)
    {
        if let Err(why) = verify_completion(root, intent) {
            writeln!(
                err,
                "Error: the transaction completed for '{old}' → '{new}' but {why} — refusing over drifted completion (manual repair only). Nothing was renamed."
            )?;
            return Ok(EXIT_FAILED);
        }
        // I2: a parked completing drive left the witness behind; the verified
        // re-run takes it back (content-gated, best-effort).
        remove_witness(Path::new(&intent.new_work), intent);
        // Retrying a completion is a success, never a cut: no attestation,
        // no park, no duplicate.
        print_stopped_success(intent, false, out, err)?;
        return Ok(0);
    }
    // Not the recorded completion: prove a fresh transaction first.
    if let Some(other) = match conflicting_intent(root, old, new) {
        Ok(found) => found,
        Err(why) => {
            writeln!(err, "Error: {why}. Nothing was renamed.")?;
            return Ok(EXIT_FAILED);
        }
    } {
        writeln!(
            err,
            "Error: rename '{}' → '{}' is already in progress at phase '{}' — retry '{}' first. Nothing was renamed.",
            other.old,
            other.new,
            other.phase,
            retry_command(&other)
        )?;
        return Ok(EXIT_FAILED);
    }
    let plan = match preflight(root, old, new, server, crash, absence) {
        Ok(plan) => plan,
        Err(why) => {
            writeln!(err, "Error: {why}. Nothing was renamed.")?;
            return Ok(EXIT_FAILED);
        }
    };
    // The old result survived the preflight: rotate it aside byte-for-byte
    // (consulted by nothing further) and start the new transaction. A failed
    // rotation keeps the old result and refuses.
    if let Err(why) = rotate_aside(root, old, new) {
        writeln!(err, "Error: {why}. Nothing was renamed.")?;
        return Ok(EXIT_FAILED);
    }
    stopped_fresh(root, old, new, plan, (crash, actor), events, out, err)
}

/// Rotate a superseded completion aside, preserving its bytes under a
/// numbered history name no reader consults.
fn rotate_aside(root: &Path, old: &str, new: &str) -> Result<(), String> {
    let from = intent_path(root, old, new);
    for n in 0..1000 {
        let to = if n == 0 {
            rotated_intent_path(root, old, new)
        } else {
            PathBuf::from(format!(
                "{}.{}",
                rotated_intent_path(root, old, new).display(),
                n
            ))
        };
        if matches!(classify_node(&to), NodeKind::Absent) {
            return std::fs::rename(&from, &to).map_err(|why| {
                format!(
                    "could not rotate the superseded result aside ({} → {}, {why})",
                    from.display(),
                    to.display()
                )
            });
        }
    }
    Err(
        "the rotation chain for this pair is full — refusing rather than overwriting history"
            .to_owned(),
    )
}

/// The fresh-transaction tail shared by `stopped` and `converge_completed`:
/// witness, publish, cut, drive, report.
#[allow(
    clippy::too_many_arguments,
    reason = "one ordered handoff: root, the locked pair, the plan, the seam, the bound event lock and both streams travel together"
)]
fn stopped_fresh(
    root: &Path,
    old: &str,
    new: &str,
    plan: Preflight,
    (crash, actor): (Option<&str>, &str),
    events: &mut Option<crate::store::EventsHold>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let (work_dev, work_ino) = match plan.mode {
        WorkMode::Local => (0, 0),
        _ => dir_id(Path::new(&plan.old_work)),
    };
    let (admin_dev, admin_ino) = match plan.mode {
        WorkMode::Git => {
            resolve_admin_dir(&plan.origin, &plan.old_work).map_or((0, 0), |dir| dir_id(&dir))
        }
        _ => (0, 0),
    };
    if plan.mode != WorkMode::Local && (work_dev, work_ino) == (0, 0) {
        writeln!(
            err,
            "Error: the managed working copy at '{}' cannot be fingerprinted — refusing before the intent that would demand the proof. Nothing was renamed.",
            plan.old_work
        )?;
        return Ok(EXIT_FAILED);
    }
    if plan.mode == WorkMode::Git && (admin_dev, admin_ino) == (0, 0) {
        writeln!(
            err,
            "Error: the git administrative directory for '{}' cannot be fingerprinted — refusing before the intent that would demand the proof. Nothing was renamed.",
            plan.old_work
        )?;
        return Ok(EXIT_FAILED);
    }
    // Fingerprint → write → publish: the fingerprint refusals above claim
    // Nothing was renamed, so nothing may precede them; creating a child
    // does not move the dir's (device, inode), so the mint lands after.
    let nonce = match plan.mode {
        WorkMode::Local => None,
        _ => Some(crate::launch::generate_uuid()),
    };
    if let Some(ref nonce) = nonce
        && let Err(why) = write_witness(Path::new(&plan.old_work), nonce)
    {
        writeln!(err, "Error: {why}. Nothing was renamed.")?;
        return Ok(EXIT_FAILED);
    }
    let mut intent = Intent {
        uuid: plan.uuid,
        old: old.to_owned(),
        new: new.to_owned(),
        mode: plan.mode,
        old_work: plan.old_work,
        new_work: plan.new_work,
        origin: plan.origin,
        server_kind: plan.server_kind,
        server_value: plan.server_value,
        phase: PHASE_PREPARED.to_owned(),
        work_dev,
        work_ino,
        admin_dev,
        admin_ino,
        nonce,
    };
    if let Err(why) = publish_intent(root, &intent) {
        // N1: the witness this drive wrote has no carrier demanding it —
        // take it back so `git status` stays clean.
        remove_witness(Path::new(&intent.old_work), &intent);
        writeln!(err, "Error: {why}. Nothing was renamed.")?;
        return Ok(EXIT_FAILED);
    }
    if let Some(code) = crash_cut("after-intent", crash, err)? {
        return Ok(code);
    }
    match complete_transaction(root, &mut intent, (crash, actor), events, err) {
        Ok(()) => {
            print_stopped_success(&intent, plan.warn_implicit, out, err)?;
            Ok(0)
        }
        Err(TxnError::Fail(why)) => {
            writeln!(err, "Error: {why}")?;
            Ok(EXIT_FAILED)
        }
        Err(TxnError::Crash(code)) => Ok(code),
    }
}

/// Drive a prepared intent through the settled order to `complete`.
///
/// Each step verifies-or-acts, records its phase, then offers its crash
/// boundary. A step whose facts already hold re-verifies without re-acting
/// and still offers its boundary. Failures name committed paths, remaining
/// work and the proved retry; the transaction stays recorded for the next
/// retry.
fn complete_transaction(
    root: &Path,
    intent: &mut Intent,
    (crash, actor): (Option<&str>, &str),
    events: &mut Option<crate::store::EventsHold>,
    err: &mut impl Write,
) -> Result<(), TxnError> {
    complete_transaction_until_held(
        root,
        intent,
        (crash, actor),
        events,
        err,
        park_deadline(std::time::Instant::now()),
    )
}

fn repair(root: &Path, old: &str, new: &str, err: &mut impl Write) {
    let mut warnings = Vec::new();
    let _ = aliases::retarget(root, old, new, &mut warnings);
    let _ = err.write_all(&warnings);
}

/// [`complete_transaction`] against an explicit park deadline: the production
/// path passes one fresh deadline per drive (observably identical to
/// per-cut deadlines — at most one cut fires per drive); tests drive spent
/// deadlines to prove terminality without sleeping.
/// `events` is the bound rename's event lock, released before the meta step.
#[allow(
    clippy::too_many_lines,
    reason = "one ordered durable transaction: every phase and its fleet row read top to bottom"
)]
fn complete_transaction_until_held(
    root: &Path,
    intent: &mut Intent,
    (crash, actor): (Option<&str>, &str),
    events: &mut Option<crate::store::EventsHold>,
    err: &mut impl Write,
    deadline: std::time::Instant,
) -> Result<(), TxnError> {
    let retry = retry_command(intent);
    // Local mode performs no work move and records no work-moved phase; the
    // armed work-move cut refuses in preflight, so reaching here unarmed is
    // the only local route.
    if intent.mode != WorkMode::Local && intent.phase == PHASE_PREPARED {
        if !work_moved(root, intent) {
            do_work_move(root, intent).map_err(|why| {
                format!(
                    "{why}. Committed: durable intent at phase '{PHASE_PREPARED}'. Remaining: work move, state-dir move, meta, assets, result. Retry '{retry}' to converge forward."
                )
            })?;
        }
        advance(root, intent, PHASE_WORK_MOVED).map_err(|why| {
            format!("the work move verified but its record failed ({why}). Retry '{retry}' to converge forward.")
        })?;
        if let Some(code) = crash_cut_until("after-work-move", crash, err, deadline)
            .map_err(|why| format!("could not write the crash attestation ({why})"))?
        {
            return Err(TxnError::Crash(code));
        }
    }
    if intent.phase == PHASE_PREPARED || intent.phase == PHASE_WORK_MOVED {
        let moved = !state_moved(root, intent);
        if moved {
            let result = move_dir(root, intent, events.is_none(), err);
            result.map_err(|why| {
                format!(
                    "{why}. Committed: {}. Remaining: state-dir move, meta, assets, result. Retry '{}' to converge forward.",
                    committed_through(intent),
                    retry
                )
            })?;
        }
        let record = advance(root, intent, PHASE_STATE_MOVED);
        // Release events after the moves. Archive takes meta, memo, then events.
        drop(events.take());
        if moved {
            repair(root, &intent.old, &intent.new, err);
        }
        record.map_err(|why| {
            format!("the state-dir move verified but its record failed ({why}). Retry '{retry}' to converge forward.")
        })?;
        if let Some(code) = crash_cut_until("after-state-move", crash, err, deadline)
            .map_err(|why| format!("could not write the crash attestation ({why})"))?
        {
            return Err(TxnError::Crash(code));
        }
    }
    drop(events.take());
    if intent.phase == PHASE_STATE_MOVED {
        if !meta_coherent(root, intent) {
            do_meta(root, intent).map_err(|why| {
                format!(
                    "{why}. Committed: {}. Remaining: meta, assets, result. Retry '{}' to converge forward.",
                    committed_through(intent),
                    retry
                )
            })?;
        }
        advance(root, intent, PHASE_META_PUBLISHED).map_err(|why| {
            format!("the coherent meta verified but its record failed ({why}). Retry '{retry}' to converge forward.")
        })?;
        if let Some(code) = crash_cut_until("after-meta", crash, err, deadline)
            .map_err(|why| format!("could not write the crash attestation ({why})"))?
        {
            return Err(TxnError::Crash(code));
        }
    }
    if intent.phase == PHASE_META_PUBLISHED {
        if !assets_ready(root, intent) {
            do_assets(root, intent).map_err(|why| {
                format!(
                    "{why}. Committed: {}. Remaining: assets, result. Retry '{}' to converge forward.",
                    committed_through(intent),
                    retry
                )
            })?;
        }
        advance(root, intent, PHASE_ASSETS_PUBLISHED).map_err(|why| {
            format!("the checked assets verified but their record failed ({why}). Retry '{retry}' to converge forward.")
        })?;
        if let Some(code) = crash_cut_until("after-assets", crash, err, deadline)
            .map_err(|why| format!("could not write the crash attestation ({why})"))?
        {
            return Err(TxnError::Crash(code));
        }
    }
    if intent.phase == PHASE_ASSETS_PUBLISHED {
        // A resume hands a seat its text again: under the new name it is the same.
        // Claude and Codex can keep the old one, so `keep_renamed_stopped` leaves them owed.
        let dir = crate::lifecycle::sessions_dir(root).join(&intent.new);
        let bytes = crate::meta::read_bytes(&dir).unwrap_or_default();
        let watched = crate::session_launch::watchdog_enabled_for_session(&dir);
        for seat in crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes)).roster() {
            crate::run::keep_renamed_stopped(&dir, &seat.slot, &intent.old);
            // A seat left with the text of the old name: its watchdog tells it in one line.
            if watched && crate::run::renamed_only(&dir, &seat.slot, &intent.old).is_some() {
                let _ = journal_rename(&dir, &seat.slot, &intent.old, &intent.new, err);
            }
        }
        publish_result(root, intent).map_err(|why| {
            format!(
                "{why}. Committed: {}. Remaining: durable result. Retry '{}' to converge forward.",
                committed_through(intent),
                retry
            )
        })?;
        // The commit edge is behind us: the fleet feed says so once. A retry
        // that finds the carrier complete never reaches this block.
        feed_renamed(
            root,
            &crate::lifecycle::sessions_dir(root).join(&intent.new),
            &intent.old,
            &intent.new,
            actor,
            err,
        );
        // The durability cut: the completed result is already published, so
        // the attestation proves survival of process death, not partial work.
        if let Some(code) = crash_cut_until("after-result", crash, err, deadline)
            .map_err(|why| format!("could not write the crash attestation ({why})"))?
        {
            return Err(TxnError::Crash(code));
        }
        // Completed and durable: the witness has no further verifier — take
        // it back (best-effort; a stale witness is harmless).
        remove_witness(Path::new(&intent.new_work), intent);
    }
    if intent.phase != PHASE_COMPLETE {
        return Err(TxnError::Fail(format!(
            "the transaction rests at unexpected phase '{}' — refusing (manual repair only). Committed: {}. Retry '{}' after fixing it.",
            intent.phase,
            committed_through(intent),
            retry
        )));
    }
    Ok(())
}

/// What the recorded phase proves is committed, in fact names.
fn committed_through(intent: &Intent) -> String {
    // Local mode performs no work move: its phases must never claim one.
    let work = if intent.mode == WorkMode::Local {
        if intent.old_work.is_empty() {
            "local work path unchanged".to_owned()
        } else {
            format!("local work preserved at '{}'", intent.old_work)
        }
    } else {
        format!("managed work moved to '{}'", intent.new_work)
    };
    match intent.phase.as_str() {
        PHASE_PREPARED => "durable intent; no work or state move yet".to_owned(),
        PHASE_WORK_MOVED => format!("durable intent; {work}"),
        PHASE_STATE_MOVED => format!(
            "durable intent; {work}; state directory moved to '{}'",
            intent.new
        ),
        PHASE_META_PUBLISHED => format!(
            "durable intent; {work}; state directory moved to '{}'; coherent meta published",
            intent.new
        ),
        PHASE_ASSETS_PUBLISHED => format!(
            "durable intent; {work}; state directory moved to '{}'; coherent meta and checked assets published",
            intent.new
        ),
        _ => format!("durable intent at phase '{}'", intent.phase),
    }
}

/// The one user-visible stopped result: final stopped-state status without
/// waiting for any provider. Local mode preserves the caller-owned path;
/// managed modes converge to the fresh-name address.
fn print_stopped_success(
    intent: &Intent,
    warn_implicit: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<()> {
    if intent.mode == WorkMode::Local {
        if intent.old_work.is_empty() {
            writeln!(
                out,
                "Renamed '{}' → '{}' (stopped; local work path unchanged).",
                intent.old, intent.new
            )?;
        } else {
            writeln!(
                out,
                "Renamed '{}' → '{}' (stopped; work preserved at '{}').",
                intent.old, intent.new, intent.old_work
            )?;
        }
    } else {
        writeln!(
            out,
            "Renamed '{}' → '{}' (stopped; managed work moved to '{}').",
            intent.old, intent.new, intent.new_work
        )?;
    }
    if warn_implicit {
        writeln!(
            err,
            "Warning: '{}' relied on implicit or unclassified config homes — the rename moved state without starting the provider, and a later resume re-proves the conversation with existing provider behavior.",
            intent.new
        )?;
    }
    Ok(())
}

/// One whole rename refusal line, `Error: ` and its suffix included: the
/// caller writes it once and exits [`EXIT_FAILED`].
struct Refusal(String);

/// Filename/argv/payload correlation, re-proved at every entry: only the pair
/// this command holds locks for may be recovered here, and an intent renaming
/// to itself, or local mode at the work phase it never takes, is damage.
fn correlate(intent: &Intent, old: &str, new: &str) -> Result<(), Refusal> {
    if intent.old != old || intent.new != new {
        return Err(Refusal(format!(
            "Error: the rename intent for '{old}' → '{new}' names '{}' → '{}' — refusing a carrier that does not match this command. Nothing was renamed.",
            intent.old, intent.new
        )));
    }
    if intent.old == intent.new {
        return Err(Refusal(format!(
            "Error: the recorded intent renames '{}' to itself — refusing damaged intent. Nothing was renamed.",
            intent.old
        )));
    }
    if intent.mode == WorkMode::Local && intent.phase == PHASE_WORK_MOVED {
        return Err(Refusal(format!(
            "Error: the recorded intent is local mode at unreachable phase '{}' — refusing damaged intent. Nothing was renamed.",
            intent.phase
        )));
    }
    Ok(())
}

/// What one state address holds for the transaction UUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Occupancy {
    /// A directory whose meta records the UUID.
    Holds,
    /// Something else is there: a replacement occupant.
    Occupied,
    /// Nothing is there.
    Free,
}

impl Occupancy {
    /// The address's occupancy from the two read facts: it holds the UUID,
    /// or a path is there that does not.
    fn of(holds: bool, occupied: bool) -> Self {
        if holds {
            Self::Holds
        } else if occupied {
            Self::Occupied
        } else {
            Self::Free
        }
    }
}

/// The address recovery continues from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Located {
    Old,
    New,
}

/// Why no address may be used, in refusal precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unlocated {
    /// The new address holds another session.
    NewOccupied,
    /// Neither address holds the UUID.
    Lost,
    /// The old address holds another session.
    OldOccupied,
}

/// Locate the UUID: exactly one side may be used. A replacement occupant is
/// never overwritten (the new side refuses first), a UUID neither side holds
/// is manual repair, and when both hold it the new side is the one recovery
/// continues from.
fn locate(old: Occupancy, new: Occupancy) -> Result<Located, Unlocated> {
    if new == Occupancy::Occupied {
        return Err(Unlocated::NewOccupied);
    }
    if old != Occupancy::Holds && new != Occupancy::Holds {
        return Err(Unlocated::Lost);
    }
    if old == Occupancy::Occupied {
        return Err(Unlocated::OldOccupied);
    }
    Ok(if new == Occupancy::Holds {
        Located::New
    } else {
        Located::Old
    })
}

/// A proved retry of the same command: reconcile actual paths and
/// registration against the recorded intent (including a move completed
/// before its phase update), then converge forward. Never a new ordinary
/// rename over partial state, never an overwrite of a replacement occupant.
/// `absence` is the proof of a stopped session the rename entry requires.
#[allow(
    clippy::too_many_arguments,
    reason = "one ordered handoff: root, the locked pair, the carrier, the seam, the absence proof and both streams travel together"
)]
fn recover_as(
    root: &Path,
    old: &str,
    new: &str,
    intent: &Intent,
    (crash, actor): (Option<&str>, &str),
    absence: Absence,
    events: &mut Option<crate::store::EventsHold>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let mut intent = intent.clone();
    match reprove(root, old, new, &mut intent, absence) {
        Err(refusal) => {
            writeln!(err, "{}", refusal.0)?;
            return Ok(EXIT_FAILED);
        }
        // A completed record converges to its durable result without
        // duplicating it — and never parks: retrying a completion is a
        // success, not a cut.
        Ok(Reproved::Completed) => {
            print_stopped_success(&intent, false, out, err)?;
            return Ok(0);
        }
        Ok(Reproved::Pending) => {}
    }
    match complete_transaction(root, &mut intent, (crash, actor), events, err) {
        Ok(()) => {
            print_stopped_success(&intent, false, out, err)?;
            Ok(0)
        }
        Err(TxnError::Fail(why)) => {
            writeln!(err, "Error: {why}")?;
            Ok(EXIT_FAILED)
        }
        Err(TxnError::Crash(code)) => Ok(code),
    }
}

/// Where the re-proof checklist leaves a transaction that passed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reproved {
    /// The record is complete and still reads whole.
    Completed,
    /// The remaining phases are owed.
    Pending,
}

/// The one ordered re-proof checklist, mirroring preflight: locate, re-prove,
/// then decide what completing owes. Each step proves its facts or returns
/// the one refusal line; every read, probe and the one phase write happen in
/// this order and nowhere else, and nothing is written to the streams here.
fn reprove(
    root: &Path,
    old: &str,
    new: &str,
    intent: &mut Intent,
    absence: Absence,
) -> Result<Reproved, Refusal> {
    correlate(intent, old, new)?;
    let sessions = crate::lifecycle::sessions_dir(root);
    refuse_live_pair(&sessions, intent)?;
    // Until the state move, the alias serves its owner, never the retry's UUID.
    let reclaim_alias = absence == Absence::BootProof
        && matches!(intent.phase.as_str(), PHASE_PREPARED | PHASE_WORK_MOVED)
        && hold_alias(root, old, &sessions.join(new))
            .map_err(|why| {
                Refusal(format!(
                    "Error: {why}. Intent recorded at phase '{}'. Retry '{}' to converge forward.",
                    intent.phase,
                    retry_command(intent)
                ))
            })?
            .0;
    let (located, current_dir) = locate_uuid(&sessions, intent, reclaim_alias)?;
    let server = reprove_server(&current_dir, intent)?;
    reprove_stopped(&current_dir, &server, intent, absence)?;
    if intent.mode != WorkMode::Local {
        reprove_managed(root, intent)?;
    }
    // Re-prove the immutable payload facts against the located meta. Mode,
    // origin and UUID never change; session/work rows legitimately change
    // across the transaction, so each address admits exactly its coherent
    // before/after shapes. A forged mode/origin/work intent over a
    // mismatched session refuses before either path moves.
    bind_payload_to_meta(&current_dir, intent, located == Located::New).map_err(refused)?;
    // Past the state move the decision is irrevocable and the home check is
    // meaningless.
    if located == Located::Old {
        reprove_homes(&current_dir, intent)?;
    }
    normalize_phase(root, intent)?;
    if intent.phase == PHASE_COMPLETE {
        reprove_completion(root, intent, located)?;
        return Ok(Reproved::Completed);
    }
    refuse_blockers(root, intent, &current_dir)?;
    Ok(Reproved::Pending)
}

/// A checked failure's reason as its refusal line.
fn refused(mut why: String) -> Refusal {
    why.insert_str(0, "Error: ");
    why.push_str(". Nothing was renamed.");
    Refusal(why)
}

/// A live session over partial state stops recovery cold: stop it first,
/// then retry. Locks alone cannot serialize a running harness.
fn refuse_live_pair(sessions: &Path, intent: &Intent) -> Result<(), Refusal> {
    for name in [&intent.old, &intent.new] {
        let dir = sessions.join(name);
        if is_symlink(&dir) {
            continue;
        }
        if let Some(server) = crate::session_launch::recorded_server_resolved(&dir)
            && crate::lifecycle::live_id(&server, name).is_some()
        {
            return Err(Refusal(format!(
                "Error: session '{name}' is live while rename '{}' → '{}' is pending at phase '{}' — stop it first, then retry '{}'. Nothing was renamed.",
                intent.old,
                intent.new,
                intent.phase,
                retry_command(intent)
            )));
        }
    }
    Ok(())
}

/// Locate the UUID: exactly one side may hold it. A replacement occupant
/// (different UUID) is never overwritten; a missing both is manual repair.
/// Returns the side and its state directory.
fn locate_uuid(
    sessions: &Path,
    intent: &Intent,
    reclaim_alias: bool,
) -> Result<(Located, PathBuf), Refusal> {
    let old_dir = sessions.join(&intent.old);
    let new_dir = sessions.join(&intent.new);
    let old_holds = holds_uuid(&old_dir, intent);
    let new_holds = holds_uuid(&new_dir, intent);
    let old_occupied = crate::lifecycle::path_exists(&old_dir) && !old_holds;
    let new_occupied =
        !reclaim_alias && !new_holds && !matches!(classify_node(&new_dir), NodeKind::Absent);
    match locate(
        Occupancy::of(old_holds, old_occupied),
        Occupancy::of(new_holds, new_occupied),
    ) {
        Ok(Located::New) => Ok((Located::New, new_dir)),
        Ok(Located::Old) => Ok((Located::Old, old_dir)),
        Err(Unlocated::NewOccupied) => Err(Refusal(format!(
            "Error: '{}' is now occupied by another session — refusing to overwrite a replacement path/UUID. Retry '{}' after freeing it.",
            new_dir.display(),
            retry_command(intent)
        ))),
        // Read only on this arm: a remnant directory on either side names
        // replaced identity rather than a vanished one.
        Err(Unlocated::Lost) => Err(Refusal(
            if old_occupied || crate::lifecycle::dir_exists(&old_dir) || reclaim_alias {
                format!(
                    "Error: neither '{}' nor '{}' holds UUID '{}' anymore — refusing over replaced identity (manual repair only). Nothing was renamed.",
                    intent.old, intent.new, intent.uuid
                )
            } else {
                format!(
                    "Error: both '{}' and '{}' are gone for UUID '{}' — refusing (manual repair only). Nothing was renamed.",
                    intent.old, intent.new, intent.uuid
                )
            },
        )),
        Err(Unlocated::OldOccupied) => Err(Refusal(format!(
            "Error: '{}' is now occupied by another session — refusing to touch a replacement occupant. Retry '{}' after freeing it.",
            old_dir.display(),
            retry_command(intent)
        ))),
    }
}

/// Re-proof: the recorded server pair must read back as recorded. A
/// registration that moved under the handoff refuses rather than converging
/// the wrong transaction.
fn reprove_server(current_dir: &Path, intent: &Intent) -> Result<ServerId, Refusal> {
    let Some(server) = crate::session_launch::recorded_server_resolved(current_dir) else {
        return Err(Refusal(
            "Error: the recorded server for this transaction is now ambiguous — refusing a stale plan. Nothing was renamed."
                .to_owned(),
        ));
    };
    let (kind, value) = server_pair(&server);
    if kind != intent.server_kind || value != intent.server_value {
        return Err(Refusal(format!(
            "Error: the recorded server for this transaction changed while pending (recorded '{}/{}') — refusing a stale plan. Nothing was renamed.",
            intent.server_kind, intent.server_value
        )));
    }
    Ok(server)
}

/// Liveness and destination proofs are re-taken at point of use, never
/// carried from preflight across the durable cut: a revived session, an
/// occupied new name, or an unreachable server refuses the retry UNLESS the
/// boot-time proof positively places the session before the host boot —
/// the same gate the fresh preflight crosses.
fn reprove_stopped(
    current_dir: &Path,
    server: &ServerId,
    intent: &Intent,
    absence: Absence,
) -> Result<(), Refusal> {
    match crate::transport::verify_session_absent(server, &intent.old) {
        crate::tmux::StopProbe::Absent => {}
        crate::tmux::StopProbe::Present => {
            return Err(Refusal(format!(
                "Error: session '{}' answered live on its recorded server while rename '{}' → '{}' is pending — stop it first, then retry '{}'. Nothing was renamed.",
                intent.old,
                intent.old,
                intent.new,
                retry_command(intent)
            )));
        }
        crate::tmux::StopProbe::Unknown => {
            if absence == Absence::Strict {
                return Err(Refusal(format!(
                    "Error: cannot prove session '{}' stopped: its recorded tmux server is unreachable, and a bound rename moves only a session that server positively reports absent. Nothing was renamed.",
                    intent.old
                )));
            }
            if !crate::lifecycle::end::boot_proved_stopped(current_dir, server, &intent.old) {
                return Err(Refusal(format!(
                    "Error: cannot prove session '{}' stopped (its recorded tmux server is unreachable) — refusing a retry over unknown liveness. Nothing was renamed.",
                    intent.old
                )));
            }
        }
    }
    if crate::transport::session_exists(server, &intent.new) {
        return Err(Refusal(format!(
            "Error: session '{}' already exists — refusing to converge over an occupied destination. Nothing was renamed.",
            intent.new
        )));
    }
    Ok(())
}

/// The managed addresses must read back as recorded, under a real
/// worktrees root, with sharing and (git) registration re-proved.
fn reprove_managed(root: &Path, intent: &Intent) -> Result<(), Refusal> {
    let managed_old = crate::lifecycle::worktrees_dir(root).join(&intent.old);
    let managed_new = crate::lifecycle::worktrees_dir(root).join(&intent.new);
    if Path::new(&intent.old_work) != managed_old || Path::new(&intent.new_work) != managed_new {
        return Err(Refusal(
            "Error: the managed addresses for this transaction moved while pending — refusing a stale plan. Nothing was renamed."
                .to_owned(),
        ));
    }
    // Teardown-grade root authority, re-taken: a swapped worktrees root
    // under a pending transaction refuses rather than moving through a
    // link.
    let worktrees = crate::lifecycle::worktrees_dir(root);
    if is_symlink(&worktrees) || !crate::lifecycle::dir_exists(&worktrees) {
        return Err(Refusal(format!(
            "Error: the configured worktrees root '{}' is not a real directory — refusing a retry over moved ground. Nothing was renamed.",
            worktrees.display()
        )));
    }
    // Sharing and registration re-proofs: another session may have
    // claimed the path, or the worktree may have been locked, repointed,
    // or unregistered while the transaction was parked.
    let sessions = crate::lifecycle::sessions_dir(root);
    sharing_check(
        root,
        &sessions,
        &intent.old,
        &intent.new,
        &intent.old_work,
        Path::new(&intent.new_work),
    )
    .map_err(refused)?;
    if intent.mode == WorkMode::Git {
        git_recovery_check(root, intent).map_err(refused)?;
    }
    Ok(())
}

/// Re-probe explicit homes while the state still sits at the old address,
/// where the candidate paths are still meaningful: a transcript layout that
/// changed under the handoff refuses like a fresh one.
fn reprove_homes(current_dir: &Path, intent: &Intent) -> Result<(), Refusal> {
    let home_bytes = crate::meta::read_bytes(current_dir).unwrap_or_default();
    let home_meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&home_bytes));
    // The implicit-home warning belongs to the fresh rename; recovery
    // converges without it, as it always has.
    explicit_home_check(home_meta.roster(), &intent.old_work, &intent.new_work).map_err(refused)?;
    Ok(())
}

/// Re-prove the recorded phase's cumulative facts before using it as a skip
/// boundary: a carrier claiming work the filesystem never did normalizes to
/// the highest proven phase (recorded forward) instead of skipping into
/// success; a record lagging verified facts catches up.
fn normalize_phase(root: &Path, intent: &mut Intent) -> Result<(), Refusal> {
    let proven = proven_phase(root, intent);
    if phase_ord(&proven) != phase_ord(&intent.phase) {
        intent.phase = proven;
        if let Err(why) = publish_intent(root, intent) {
            return Err(Refusal(format!(
                "Error: the transaction phase corrected but its record failed ({why}) — retry '{}'. Nothing was renamed.",
                retry_command(intent)
            )));
        }
    }
    Ok(())
}

/// A completed record must still read whole at the new address, or it is
/// drifted completion (manual repair only).
fn reprove_completion(root: &Path, intent: &Intent, located: Located) -> Result<(), Refusal> {
    if located != Located::New {
        return Err(Refusal(format!(
            "Error: the transaction completed for '{}' → '{}' but '{}' no longer holds it — refusing over drifted completion (manual repair only). Nothing was renamed.",
            intent.old, intent.new, intent.new
        )));
    }
    if let Err(why) = verify_completion(root, intent) {
        return Err(Refusal(format!(
            "Error: the transaction completed for '{}' → '{}' but {why} — refusing over drifted completion (manual repair only). Nothing was renamed.",
            intent.old, intent.new
        )));
    }
    Ok(())
}

/// Pending requests that arrived mid-transaction strand the same way.
fn refuse_blockers(root: &Path, intent: &Intent, current_dir: &Path) -> Result<(), Refusal> {
    let state_name = current_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let names = [intent.old.as_str(), intent.new.as_str()];
    let blockers = pending_blockers(root, &names, current_dir, state_name).map_err(refused)?;
    if blockers.is_empty() {
        return Ok(());
    }
    Err(Refusal(format!(
        "Error: {} pending request(s) arrived while rename '{}' → '{}' was pending ({}) — close them first (reply from the target seat, or retire the holding seat), then retry '{}'. Nothing was renamed.",
        blockers.len(),
        intent.old,
        intent.new,
        blockers.join(", "),
        retry_command(intent)
    )))
}

/// Prove a completed transaction still reads whole: the UUID, coherent meta
/// and verified assets at the new address, with no old address left behind.
fn verify_completion(root: &Path, intent: &Intent) -> Result<(), String> {
    let sessions = crate::lifecycle::sessions_dir(root);
    if !matches!(classify_node(&sessions.join(&intent.old)), NodeKind::Absent) {
        return Err(format!("the old address '{}' is back", intent.old));
    }
    if !meta_coherent(root, intent) {
        return Err("the completed meta no longer reads coherent".to_owned());
    }
    if !assets_ready(root, intent) {
        return Err("the completed assets no longer verify".to_owned());
    }
    if intent.mode != WorkMode::Local && !work_moved(root, intent) {
        return Err("the completed work move no longer verifies".to_owned());
    }
    Ok(())
}

/// Prove the intent's immutable facts against the located session meta.
/// `at_new` tells which address holds the UUID. Mode, origin and UUID never
/// change and must match exactly; session/work rows admit exactly the two
/// coherent shapes of their own publication (before/after), so a forged
/// mode/work intent over a mismatched session cannot move an unrelated path
/// or publish a contradictory meta.
fn bind_payload_to_meta(dir: &Path, intent: &Intent, at_new: bool) -> Result<(), String> {
    let bytes = crate::meta::read_bytes(dir)
        .map_err(|why| format!("the located session has no readable meta ({why})"))?;
    for key in ["session", "session_id", "work_dir", "mode", "origin"] {
        if count_rows(&bytes, key) > 1 {
            return Err(format!(
                "the located session records a duplicated '{key}' row — refusing over damaged identity"
            ));
        }
    }
    let value = |key: &str| crate::lifecycle::meta_value(&bytes, key);
    if value("session_id") != intent.uuid {
        return Err("the located session no longer holds the transaction UUID".to_owned());
    }
    if value("mode") != intent.mode.as_str() {
        return Err(format!(
            "the located session records mode '{}' but the transaction is '{}' — refusing a mismatched carrier",
            value("mode"),
            intent.mode.as_str()
        ));
    }
    if value("origin") != intent.origin {
        return Err(
            "the located session records a different origin than the transaction — refusing a mismatched carrier"
                .to_owned(),
        );
    }
    let (session, work) = (value("session"), value("work_dir"));
    let coherent = if intent.mode == WorkMode::Local {
        session == intent.old && work == intent.old_work
            || at_new && session == intent.new && work == intent.new_work
    } else if at_new {
        session == intent.old && work == intent.old_work
            || session == intent.new && work == intent.new_work
    } else {
        session == intent.old && work == intent.old_work
    };
    if !coherent {
        return Err(format!(
            "the located session records session '{session}' with work '{work}' — refusing a carrier that does not match its address"
        ));
    }
    Ok(())
}

/// Whether a launch, resume or end of `name` must stand aside for a pending
/// rename transaction — or a damaged carrier it can be attributed to.
/// Returns the remedy when blocked. A corrupt/truncated intent is evidence,
/// never absence. Unrelated literal pairs filter by filename before any read;
/// digest carriers (absurd-length names only) must be read to attribute, and
/// unattributable damage blocks loudly.
pub(crate) fn intent_blocks(root: &Path, name: &str) -> Option<String> {
    for path in carrier_files(root) {
        let relevant = match carrier_addr(&path) {
            CarrierAddr::Ignored => false,
            CarrierAddr::Literal { old, new } => old == name || new == name,
            CarrierAddr::Digest => true,
        };
        if !relevant {
            continue;
        }
        let Some(classified) = classify_file(&path) else {
            continue;
        };
        match classified.result {
            Err(why) => {
                // Attributed damage blocks only its own endpoints, like a
                // pending transaction does; genuinely unattributable damage
                // stays global. A foreign-stem A→B carrier must not deny an
                // unrelated C.
                let overlaps = match (&classified.old, &classified.new) {
                    (Some(old), Some(new)) => old == name || new == name,
                    _ => true,
                };
                if !overlaps {
                    continue;
                }
                let scope = match (classified.old, classified.new) {
                    (Some(old), Some(new)) => format!("for '{old}' → '{new}'"),
                    _ => "that names no attributable pair".to_owned(),
                };
                return Some(format!(
                    "a damaged rename carrier {scope} is pending ({why}) — repair or remove it by hand; this operation stands aside"
                ));
            }
            // Attributed transactions block only their own endpoints: one
            // pending long-name rename must not deny every unrelated
            // session. Unattributable damage above stays global.
            Ok(intent) if intent.phase != PHASE_COMPLETE => {
                if intent.old != name && intent.new != name {
                    continue;
                }
                return Some(format!(
                    "rename '{}' → '{}' is in progress at phase '{}' — retry '{}' to converge it forward; this operation stands aside",
                    intent.old,
                    intent.new,
                    intent.phase,
                    retry_command(&intent)
                ));
            }
            Ok(_) => {}
        }
    }
    None
}

/// Every pending (non-complete) rename transaction under `root`, oldest
/// first. Damaged carriers never appear here; readers that must not mistake
/// damage for absence use [`classify_file`] or [`pending_damaged`].
pub(crate) fn pending_intents(root: &Path) -> Vec<Intent> {
    let mut intents = Vec::new();
    for path in carrier_files(root) {
        if let Some(classified) = classify_file(&path)
            && let Ok(intent) = classified.result
            && intent.phase != PHASE_COMPLETE
        {
            intents.push(intent);
        }
    }
    intents.sort_by(|left, right| (&left.old, &left.new).cmp(&(&right.old, &right.new)));
    intents
}

/// Every damaged rename carrier under `root`, with attributable names where
/// the filename is literal. Doctor fails them loudly; lifecycle endpoints
/// consult [`intent_blocks`].
pub(crate) fn pending_damaged(root: &Path) -> Vec<DamagedCarrier> {
    let mut damaged = Vec::new();
    for path in carrier_files(root) {
        if let Some(classified) = classify_file(&path)
            && let Err(why) = classified.result
        {
            damaged.push(DamagedCarrier {
                old: classified.old,
                new: classified.new,
                why,
            });
        }
    }
    damaged.sort_by(|left, right| (&left.old, &left.new).cmp(&(&right.old, &right.new)));
    damaged
}

/// A missing path fact renders as `.`.
fn or_dot(value: String) -> String {
    if value.is_empty() {
        ".".to_owned()
    } else {
        value
    }
}

/// The session the caller is sitting in: the ambient server's current session,
/// and only when it is a real session directory.
fn current_session(root: &Path) -> Option<String> {
    let name = transport::observe_current_session(&ServerId::Ambient)?;
    crate::lifecycle::dir_exists(&crate::lifecycle::sessions_dir(root).join(&name)).then_some(name)
}

/// Whether `path` is a symlink.
fn is_symlink(path: &Path) -> bool {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the rename's path guard must classify the LINK, not what it points at — see clippy.toml"
    )]
    let probe = std::fs::symlink_metadata(path);
    probe.is_ok_and(|meta| meta.file_type().is_symlink())
}

/// The transaction drive without a bound rename's event lock: the entry the
/// recovery unit specs drive.
#[cfg(test)]
fn complete_transaction_until(
    root: &Path,
    intent: &mut Intent,
    crash: Option<&str>,
    err: &mut impl Write,
    deadline: std::time::Instant,
) -> Result<(), TxnError> {
    complete_transaction_until_held(root, intent, (crash, "human"), &mut None, err, deadline)
}

/// The plain rename's recovery, which accepts the boot-time proof: the entry
/// the recovery unit specs drive.
#[cfg(test)]
fn recover(
    root: &Path,
    old: &str,
    new: &str,
    intent: &Intent,
    crash: Option<&str>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    recover_as(
        root,
        old,
        new,
        intent,
        (crash, "human"),
        Absence::BootProof,
        &mut None,
        out,
        err,
    )
}

#[cfg(test)]
#[path = "../../tests/it/renamelocked_unit_spec.rs"]
mod renamelocked_unit_spec;

#[cfg(test)]
#[path = "../../tests/it/renamelocked_decision_spec.rs"]
mod renamelocked_decision_spec;

#[cfg(test)]
#[path = "../../tests/it/renamerecover_unit_spec.rs"]
mod renamerecover_unit_spec;

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "tests read back what the doors wrote; the boundary is on product code — see clippy.toml"
)]
mod tests {
    use super::*;

    #[test]
    fn a_session_whose_watchdog_starts_are_held_is_not_renamed() {
        let dir = std::env::temp_dir().join(format!("ae-renameheld-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a session directory");
        let take = || hold_watchdog_starts(&dir, "s", std::time::Duration::ZERO);
        let first = take().ok().expect("a free lock");
        let Refusal(refused) = take().expect_err("one holder");
        drop(first);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refused.contains("works on 's'"), "{refused}");
        assert!(refused.ends_with("Nothing was renamed."), "{refused}");
    }

    #[test]
    fn r3c_empty_witness_nonce_is_foreign_and_preserved() {
        // An empty nonce is not a UUID. Catches the destructive consumer,
        // not just its predicate: foreign witness bytes must survive.
        let root = scratch("r3c-empty-witness");
        let original = b"ae rename witness \n";
        let work = cell(&root, "foreign", Some(original));
        let refused = write_witness(&work, NONCE_UUID);
        assert_eq!(
            std::fs::read(work.join(WITNESS_FILE_NAME)).expect("witness read"),
            original,
            "a malformed witness is never replaced"
        );
        let reason = refused.expect_err("an empty witness nonce is foreign");
        assert!(reason.contains("did not write"), "{reason}");
        std::fs::remove_dir_all(root).expect("scratch cleanup");
    }

    #[test]
    fn effort_resume_rename_owner_preserves_raw_claims_and_conversation_identity() {
        for mode in ["local", "full"] {
            let root = scratch(&format!("effort-rename-{mode}"));
            let dir = root.join("sessions/tfoobar");
            std::fs::create_dir_all(&dir).expect("new session dir");
            let before = format!(
                "session=tfoo\nsession_id=e795c9e9-1234-4890-abcd-ef0123456789\nmode={mode}\norigin=/o\nwork_dir=/wt/tfoo\nseat.main=lead\nharness_session.main=22222222-2222-4222-8222-222222222222\nclient.main=custom\nconfig_home.main=/unchanged/home\neffort.main=v1 applied slot:main base:xhigh low:high at:80 ep:1700000000 sid:e795c9e9-1234-4890-abcd-ef0123456789 agent:lead tool:codex launch:tok-1 pid:42 conv:22222222-2222-4222-8222-222222222222 profile:custom client:custom model:gpt-6.1-sol win:weekly/~/10080/1700000000/1700000100\neffort.spawned.0\neffort.spawned.0=damaged duplicate\r\neffort.spawned.0=second duplicate\n"
            );
            std::fs::write(dir.join("meta"), &before).expect("old meta");
            let mut intent = trap_intent("tfoo", "tfoobar", "/wt/tfoo", "/wt/tfoobar");
            if mode == "local" {
                intent.mode = WorkMode::Local;
            }
            do_meta(&root, &intent).expect("rename meta owner");
            let mut expected = before.replace("session=tfoo\n", "session=tfoobar\n");
            if mode == "full" {
                expected = expected.replace("work_dir=/wt/tfoo\n", "work_dir=/wt/tfoobar\n");
            }
            assert_eq!(
                std::fs::read_to_string(dir.join("meta")).expect("renamed meta"),
                expected,
                "only rename's session and managed work path change"
            );
            std::fs::remove_dir_all(root).expect("scratch cleanup");
        }
    }

    #[test]
    fn only_a_name_matched_end_naming_the_session_strands_a_request() {
        let id = "0199c0de-1111-4890-abcd-ef0123456789";
        let request = |extra: &str| {
            crate::events::Event::parse_line(&format!(
                r#"{{"ts":"2026-10-10T10:00:00Z","actor":"lead","action":"ask","target":"colead","ref":"r1","actor_slot":"main","actor_session":"old","target_slot":"worker.0","target_session":"peer"{extra}}}"#
            ))
            .expect("a fixture event")
        };
        let legacy = request("");
        assert!(strands(&legacy, None));
        assert!(strands(&legacy, Some(&["old"])));
        assert!(!strands(&legacy, Some(&["other"])));
        let both = format!(r#","actor_session_id":"{id}","target_session_id":"{id}""#);
        assert!(!strands(&request(&both), None));
        let half = format!(r#","target_session_id":"{id}""#);
        assert!(strands(&request(&half), Some(&["old"])));
        assert!(!strands(&request(&half), Some(&["peer"])));
        let external = crate::events::Event::parse_line(&format!(
            r#"{{"ts":"2026-10-10T10:00:00Z","actor":"ae:seats:x","action":"ask","target":"colead","ref":"r2","actor_session":"old","target_slot":"worker.0","target_session":"old","target_session_id":"{id}"}}"#
        ))
        .expect("a fixture event");
        assert!(!strands(&external, None));
        // An external-looking display waives no recorded target slot.
        let slotted = crate::events::Event::parse_line(
            r#"{"ts":"2026-10-10T10:00:00Z","actor":"lead","action":"ask","target":"ae:seats:x","ref":"r3","actor_slot":"main","actor_session":"old","target_slot":"worker.0","target_session":"peer"}"#,
        )
        .expect("a fixture event");
        assert!(strands(&slotted, Some(&["peer"])));
        let sink = crate::events::Event::parse_line(&format!(
            r#"{{"ts":"2026-10-10T10:00:00Z","actor":"lead","action":"ask","target":"telegram:42","ref":"r3","actor_slot":"main","actor_session":"old","actor_session_id":"{id}"}}"#
        ))
        .expect("a fixture event");
        assert!(!strands(&sink, None));
    }

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| (*word).to_owned()).collect()
    }

    pub(super) fn scratch(tag: &str) -> PathBuf {
        let dir = PathBuf::from(format!("/tmp/ae-rename-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        dir
    }

    /// A0/A2: the crash seam takes exactly the six closed values — nothing
    /// empty, unknown, combined, padded or cased. Smallest defeating
    /// mutation: accept any nonempty value.
    #[test]
    fn the_crash_boundary_grammar_is_the_closed_six() {
        for boundary in CRASH_BOUNDARIES {
            assert!(is_crash_boundary(boundary), "{boundary}");
        }
        for refused in [
            "",
            "after-intent ",
            " after-intent",
            "AFTER-INTENT",
            "after-intent,after-meta",
            "after-intent after-meta",
            "after-",
            "never",
        ] {
            assert!(!is_crash_boundary(refused), "{refused:?}");
        }
    }

    #[test]
    fn no_operand_is_a_usage_refusal() {
        let root = scratch("noargs");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&root, &[], &mut out, &mut err).unwrap();
        assert_eq!(code, EXIT_USAGE);
        assert!(String::from_utf8_lossy(&err).contains(USAGE));
        assert!(out.is_empty());
    }

    /// A2: the intent validator takes exactly its canonical document and
    /// refuses every other shape without panicking. Smallest defeating
    /// mutation: tolerate unknown keys or duplicate rows.
    fn valid_intent_doc() -> String {
        "rename_intent=1\n\
         session_id=e795c9e9-1234-4890-abcd-ef0123456789\n\
         old=sold\n\
         new=snew\n\
         mode=git\n\
         old_work=/tmp/ae/worktrees/sold\n\
         new_work=/tmp/ae/worktrees/snew\n\
         origin=/tmp/ae/project\n\
         server_kind=socket\n\
         server_value=/tmp/ae/sock\n\
         phase=prepared\n\
         work_dev=16777230\n\
         work_ino=100666701\n\
         admin_dev=16777230\n\
         admin_ino=100666699\n"
            .to_owned()
    }

    #[test]
    fn the_intent_document_round_trips() {
        let intent = parse_intent(valid_intent_doc().as_bytes()).expect("the canonical doc");
        assert_eq!(intent.uuid, "e795c9e9-1234-4890-abcd-ef0123456789");
        assert_eq!(intent.old, "sold");
        assert_eq!(intent.new, "snew");
        assert_eq!(intent.mode, WorkMode::Git);
        assert_eq!(intent.phase, PHASE_PREPARED);
        assert_eq!(
            parse_intent(intent_document(&intent).as_bytes()).expect("reparse"),
            intent
        );
    }

    /// A known-canonical witness UUID for v2 fixtures (distinct from the
    /// session id, so a swapped-field mutant cannot hide).
    const NONCE_UUID: &str = "0199c0de-1234-4890-abcd-ef0123456789";

    /// The v2 shape: the canonical doc with the version coupled to its
    /// witness row.
    fn valid_intent_doc_v2() -> String {
        valid_intent_doc().replace("rename_intent=1\n", "rename_intent=2\n")
            + &format!("work_nonce={NONCE_UUID}\n")
    }

    /// I1: each version parses with its own witness shape and re-renders
    /// byte-identical — v2 with its nonce row, legacy v1 without (resumable on
    /// the old rule, never upgraded mid-flight).
    #[test]
    fn the_intent_version_couples_to_its_nonce() {
        for (doc, nonce) in [
            (valid_intent_doc(), None),
            (valid_intent_doc_v2(), Some(NONCE_UUID)),
        ] {
            let intent = parse_intent(doc.as_bytes()).expect("the doc");
            assert_eq!(intent.nonce.as_deref(), nonce);
            assert_eq!(intent_document(&intent), doc);
        }
    }

    /// I1: the version is coupled to the key — v1 with a row, v2 without its
    /// row, a malformed nonce and a local nonce are all damage, never a
    /// silent legacy downgrade.
    #[test]
    fn the_version_nonce_coupling_refuses_every_mismatch() {
        let v1 = valid_intent_doc();
        let v2 = valid_intent_doc_v2();
        let local = "rename_intent=1\n\
            session_id=e795c9e9-1234-4890-abcd-ef0123456789\n\
            old=sold\nnew=snew\nmode=local\n\
            old_work=/tmp/ae/project\nnew_work=/tmp/ae/project\n\
            origin=/tmp/ae/project\nserver_kind=socket\nserver_value=/tmp/ae/sock\n\
            phase=prepared\nwork_dev=0\nwork_ino=0\nadmin_dev=0\nadmin_ino=0\n";
        assert!(
            parse_intent(local.as_bytes())
                .expect("local v1")
                .nonce
                .is_none()
        );
        for bad in [
            v1.clone() + &format!("work_nonce={NONCE_UUID}\n"),
            v2.replace(&format!("work_nonce={NONCE_UUID}\n"), ""),
            v2.replace(NONCE_UUID, "not-a-uuid"),
            v2.replace(NONCE_UUID, ""),
            v2.replace(NONCE_UUID, &NONCE_UUID.to_uppercase()),
            local.to_owned() + &format!("work_nonce={NONCE_UUID}\n"),
            local.replace("rename_intent=1\n", "rename_intent=2\n")
                + &format!("work_nonce={NONCE_UUID}\n"),
        ] {
            assert!(parse_intent(bad.as_bytes()).is_err(), "{bad:?}");
        }
    }

    /// F8: advancing a legacy carrier re-records its own v1 shape — the
    /// recover normalization republishes on every phase correction, and a
    /// rewrite as v2-without-nonce would fail its own read-back.
    #[test]
    fn advancing_a_legacy_carrier_keeps_the_v1_shape() {
        let root = scratch("legacy-advance");
        let mut intent = parse_intent(valid_intent_doc().as_bytes()).expect("legacy");
        advance(&root, &mut intent, PHASE_WORK_MOVED).expect("advance");
        let back = std::fs::read(intent_path(&root, "sold", "snew")).expect("the carrier");
        let text = String::from_utf8_lossy(&back);
        assert!(text.starts_with("rename_intent=1\n"), "{text}");
        assert!(!text.contains("work_nonce"), "{text}");
        assert!(text.contains("phase=work-moved\n"), "{text}");
        assert_eq!(parse_intent(&back).expect("reparse"), intent);
    }

    /// A witness-test work dir: created, with optional witness bytes.
    fn cell(root: &Path, name: &str, witness: Option<&[u8]>) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(bytes) = witness {
            std::fs::write(dir.join(WITNESS_FILE_NAME), bytes).unwrap();
        }
        dir
    }

    /// Witness write matrix: absent writes canonical bytes; stale-ours
    /// replaces; a link, a directory, a foreign file and an unwritable dir
    /// refuse without touching anything.
    #[test]
    fn the_witness_write_gate_writes_only_where_it_may() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = scratch("witness-write");
        let fresh = cell(&root, "fresh", None);
        write_witness(&fresh, NONCE_UUID).expect("absent writes");
        assert_eq!(
            std::fs::read(fresh.join(WITNESS_FILE_NAME)).unwrap_or_default(),
            witness_bytes(NONCE_UUID).as_bytes()
        );
        let stale = cell(
            &root,
            "stale",
            Some(b"ae rename witness e795c9e9-1234-4890-abcd-ef0123456789\n"),
        );
        write_witness(&stale, NONCE_UUID).expect("stale replaces");
        assert_eq!(
            std::fs::read(stale.join(WITNESS_FILE_NAME)).unwrap_or_default(),
            witness_bytes(NONCE_UUID).as_bytes()
        );
        let target = cell(&root, "target", None);
        std::fs::write(target.join("marker"), "mine\n").unwrap();
        let linked = cell(&root, "linked", None);
        std::os::unix::fs::symlink(target.join("marker"), linked.join(WITNESS_FILE_NAME)).unwrap();
        let err = write_witness(&linked, NONCE_UUID).expect_err("a link refuses");
        assert!(err.contains("symlink"), "{err}");
        assert!(
            !target.join(WITNESS_FILE_NAME).exists(),
            "nothing written through the link"
        );
        let dirnode = cell(&root, "dirnode", None);
        std::fs::create_dir_all(dirnode.join(WITNESS_FILE_NAME)).unwrap();
        assert!(write_witness(&dirnode, NONCE_UUID).is_err());
        let foreign = cell(&root, "foreign", Some(b"mine\n"));
        let err = write_witness(&foreign, NONCE_UUID).expect_err("foreign refuses");
        assert!(err.contains("did not write"), "{err}");
        assert_eq!(
            std::fs::read(foreign.join(WITNESS_FILE_NAME)).unwrap_or_default(),
            b"mine\n"
        );
        let locked = cell(&root, "locked", None);
        let mut perms = std::fs::metadata(&locked).unwrap().permissions();
        perms.set_mode(0o555);
        std::fs::set_permissions(&locked, perms).unwrap();
        let refused = write_witness(&locked, NONCE_UUID);
        let mut perms = std::fs::metadata(&locked).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&locked, perms).unwrap();
        let err = refused.expect_err("unwritable refuses");
        assert!(err.contains("witness") && err.contains("writable"), "{err}");
    }

    /// Witness verify matrix (I3): a match holds; a mismatch, absence before
    /// complete, a link to right bytes, a special node and an overlong file
    /// refuse; absence at complete reads cleaned-up; legacy holds regardless.
    #[test]
    fn the_witness_verify_reads_only_what_it_classifies() {
        let root = scratch("witness-verify");
        let intent = parse_intent(valid_intent_doc_v2().as_bytes()).expect("v2");
        let mut complete = intent.clone();
        complete.phase = PHASE_COMPLETE.to_owned();
        let legacy = parse_intent(valid_intent_doc().as_bytes()).expect("legacy");
        let good = cell(&root, "good", Some(witness_bytes(NONCE_UUID).as_bytes()));
        assert!(witness_holds(&good, &intent));
        let bad = cell(
            &root,
            "bad",
            Some(witness_bytes("aaaaaaaa-1234-4890-abcd-ef0123456789").as_bytes()),
        );
        assert!(!witness_holds(&bad, &intent));
        let gone = cell(&root, "gone", None);
        assert!(!witness_holds(&gone, &intent));
        assert!(witness_holds(&gone, &complete));
        // A link to right bytes refuses without opening (the order pin: a
        // read-then-classify would match). A FIFO needs no separate pin: no
        // libc/Command spell exists to create one here, and the order is what
        // the link proves.
        let linked = cell(&root, "linked", None);
        std::os::unix::fs::symlink(good.join(WITNESS_FILE_NAME), linked.join(WITNESS_FILE_NAME))
            .unwrap();
        assert!(!witness_holds(&linked, &intent));
        let sock = cell(&root, "sock", None);
        std::os::unix::net::UnixListener::bind(sock.join(WITNESS_FILE_NAME)).unwrap();
        assert!(!witness_holds(&sock, &intent));
        let big = vec![b'x'; 4096];
        let huge = cell(&root, "huge", Some(&big));
        assert!(!witness_holds(&huge, &intent));
        assert!(witness_holds(&root.join("no-such-dir"), &legacy));
    }

    /// Witness removal takes only its own bytes: a match goes; foreign
    /// files, links and absence are left alone, silently.
    #[test]
    fn the_witness_removal_takes_only_its_own_bytes() {
        let root = scratch("witness-remove");
        let intent = parse_intent(valid_intent_doc_v2().as_bytes()).expect("v2");
        let legacy = parse_intent(valid_intent_doc().as_bytes()).expect("legacy");
        let ours = cell(&root, "ours", Some(witness_bytes(NONCE_UUID).as_bytes()));
        remove_witness(&ours, &intent);
        assert!(!ours.join(WITNESS_FILE_NAME).exists(), "ours goes");
        let foreign = cell(&root, "foreign", Some(b"mine\n"));
        remove_witness(&foreign, &intent);
        assert_eq!(
            std::fs::read(foreign.join(WITNESS_FILE_NAME)).unwrap_or_default(),
            b"mine\n",
            "foreign stays"
        );
        let linked = cell(&root, "linked", None);
        std::os::unix::fs::symlink(ours.join("marker"), linked.join(WITNESS_FILE_NAME)).unwrap();
        remove_witness(&linked, &intent);
        assert!(
            std::fs::read_link(linked.join(WITNESS_FILE_NAME)).is_ok(),
            "a link stays a link"
        );
        let gone = cell(&root, "gone", None);
        remove_witness(&gone, &intent);
        remove_witness(&ours, &legacy);
    }

    #[test]
    fn the_intent_validator_refuses_every_non_canonical_shape() {
        let good = valid_intent_doc();
        let mutate = |key: &str, value: &str| {
            good.lines()
                .map(|line| {
                    if line.starts_with(&format!("{key}=")) {
                        format!("{key}={value}")
                    } else {
                        line.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
                + "\n"
        };
        let mut bad = vec![
            String::new(),
            "rename_intent=1\n".to_owned(),
            "a line without equals\n".to_owned(),
            good.clone() + "phase=complete\n",
            good.clone() + "locker=main\n",
            good.replace("phase=prepared\n", "phase=halfway\n"),
            good.replace("mode=git\n", "mode=copy\n"),
            good.replace("mode=git\n", "mode=\n"),
            good.replace(
                "session_id=e795c9e9-1234-4890-abcd-ef0123456789\n",
                "session_id=pending\n",
            ),
            good.replace("old=sold\n", "old=has space\n"),
            good.replace("server_kind=socket\n", "server_kind=spooky\n"),
            good.replace(
                "server_kind=socket\nserver_value=/tmp/ae/sock\n",
                "server_kind=ambient\nserver_value=/tmp/ae/sock\n",
            ),
            good.replace(
                "old_work=/tmp/ae/worktrees/sold\n",
                "old_work=relative/path\n",
            ),
            mutate("rename_intent", "3"),
            mutate("new", "sold"),
            mutate("work_dev", "abc"),
            mutate("admin_ino", "-1"),
            // Witness shape must follow the mode: local carries none, full
            // carries work alone, git carries both.
            good.replace("mode=git\n", "mode=local\n"),
            good.replace(
                "admin_dev=16777230\nadmin_ino=100666699\n",
                "admin_dev=0\nadmin_ino=0\n",
            ),
            good.replace(
                "work_dev=16777230\nwork_ino=100666701\n",
                "work_dev=0\nwork_ino=0\n",
            ),
        ];
        // Local mode with a move, and managed mode without one.
        bad.push(good.replace("mode=git\n", "mode=local\n").replace(
            "old_work=/tmp/ae/worktrees/sold\nnew_work=/tmp/ae/worktrees/snew\n",
            "old_work=/tmp/ae/project\nnew_work=/tmp/ae/other\n",
        ));
        bad.push(good.replace(
            "old_work=/tmp/ae/worktrees/sold\nnew_work=/tmp/ae/worktrees/snew\n",
            "old_work=/tmp/ae/same\nnew_work=/tmp/ae/same\n",
        ));
        // A missing key.
        bad.push(
            good.lines()
                .filter(|line| !line.starts_with("origin="))
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        );
        for doc in &bad {
            assert!(parse_intent(doc.as_bytes()).is_err(), "{doc:?}");
        }
        // The no-trailing-newline spelling still parses.
        assert!(parse_intent(good.trim_end().as_bytes()).is_ok());
        // The ambient server pair parses.
        assert!(
            parse_intent(
                good.replace(
                    "server_kind=socket\nserver_value=/tmp/ae/sock\n",
                    "server_kind=ambient\nserver_value=\n"
                )
                .as_bytes()
            )
            .is_ok()
        );
        // Non-UTF-8 and oversize refuse rather than panic or allocate.
        assert!(parse_intent(b"rename_intent=\xff\n").is_err());
        assert!(parse_intent(&vec![b'x'; INTENT_CAP + 1]).is_err());
    }

    #[test]
    fn the_porcelain_parser_reads_entries_and_locks() {
        let listed = "worktree /w/old\nHEAD abc\nbranch refs/heads/main\n\nworktree \"/w/my new\"\nHEAD abc\ndetached\nlocked\n";
        let entries = parse_worktree_porcelain(listed);
        assert_eq!(
            entries,
            vec![
                WorktreeEntry {
                    path: "/w/old".to_owned(),
                    locked: false,
                },
                WorktreeEntry {
                    path: "/w/my new".to_owned(),
                    locked: true,
                },
            ]
        );
        assert!(parse_worktree_porcelain("").is_empty());
    }

    #[test]
    fn the_git_dir_answer_strips_one_newline_and_refuses_the_rest() {
        assert_eq!(
            parse_git_dir_answer("/a\n"),
            Some(PathBuf::from("/a")),
            "the git spelling parses"
        );
        assert_eq!(
            parse_git_dir_answer("/a"),
            Some(PathBuf::from("/a")),
            "a missing newline is tolerated"
        );
        assert_eq!(
            parse_git_dir_answer("/a \n"),
            Some(PathBuf::from("/a ")),
            "a trailing space survives: never trimmed"
        );
        for bad in ["", "\n", "/a\n\n", "a\n", "/a\0b\n", "/a\n/b\n"] {
            assert_eq!(
                parse_git_dir_answer(bad),
                None,
                "refused without a single absolute line: {bad:?}"
            );
        }
    }

    /// I8: the production ceiling stays 60 seconds and terminal, proved
    /// without sleeping: the deadline constructor pins the seconds, and an
    /// already-spent deadline exits `EXIT_FAILED` with both diagnostics and
    /// no wait. Smallest defeating mutations: change the constant, map the
    /// timeout to success, or drop either diagnostic line.
    #[test]
    fn the_park_ceiling_is_sixty_seconds() {
        assert_eq!(CRASH_PARK_SECS, 60);
        let now = std::time::Instant::now();
        assert_eq!(
            park_deadline(now).saturating_duration_since(now),
            std::time::Duration::from_secs(CRASH_PARK_SECS)
        );
    }

    #[test]
    fn a_spent_deadline_is_terminal_with_both_diagnostics() {
        let mut err = Vec::new();
        let code = crash_cut_until(
            "after-intent",
            Some("after-intent"),
            &mut err,
            std::time::Instant::now(),
        )
        .expect("writes to a buffer");
        assert_eq!(code, Some(EXIT_FAILED));
        let text = String::from_utf8_lossy(&err);
        assert!(
            text.contains("rename-crash-boundary: after-intent"),
            "{text}"
        );
        assert!(
            text.contains("rename-crash-timeout: after-intent"),
            "{text}"
        );
    }

    #[test]
    fn an_unarmed_or_mismatched_cut_passes_through_silently() {
        for armed in [None, Some("after-meta")] {
            let mut err = Vec::new();
            let code = crash_cut_until("after-intent", armed, &mut err, std::time::Instant::now())
                .expect("writes to a buffer");
            assert_eq!(code, None);
            assert!(err.is_empty());
        }
    }

    /// IMPORTANT (r2-9): an already-spent deadline through the fresh
    /// transaction driver exits terminally with exactly the two diagnostics
    /// and byte-identical post-cut state — no marker string can leak into a
    /// reporter. Smallest defeating mutation: restore the string marker (the
    /// fresh caller prints it).
    #[test]
    fn a_spent_deadline_through_the_driver_is_terminal_and_exact() {
        let root = scratch("spent-driver");
        let dir = root.join("sessions").join("tdold");
        std::fs::create_dir_all(&dir).unwrap();
        let uuid = "e795c9e9-1234-4890-abcd-ef0123456789";
        std::fs::write(
            dir.join("meta"),
            format!("session=tdold\nsession_id={uuid}\nmode=local\norigin=/o\nwork_dir=/o\n"),
        )
        .unwrap();
        let mut intent = Intent {
            uuid: uuid.to_owned(),
            old: "tdold".to_owned(),
            new: "tdnew".to_owned(),
            mode: WorkMode::Local,
            old_work: "/o".to_owned(),
            new_work: "/o".to_owned(),
            origin: "/o".to_owned(),
            server_kind: "ambient".to_owned(),
            server_value: String::new(),
            phase: PHASE_PREPARED.to_owned(),
            work_dev: 0,
            work_ino: 0,
            admin_dev: 0,
            admin_ino: 0,
            nonce: None,
        };
        let mut err = Vec::new();
        let end = complete_transaction_until(
            &root,
            &mut intent,
            Some("after-state-move"),
            &mut err,
            std::time::Instant::now(),
        );
        assert!(matches!(end, Err(TxnError::Crash(1))), "{end:?}");
        assert_eq!(
            String::from_utf8_lossy(&err),
            "rename-crash-boundary: after-state-move\nrename-crash-timeout: after-state-move\n",
        );
        // The attested fact happened; nothing past it did.
        assert_eq!(intent.phase, PHASE_STATE_MOVED);
        assert!(root.join("sessions").join("tdnew").is_dir());
        assert_eq!(
            std::fs::read_to_string(root.join("sessions").join("tdnew").join("meta")).unwrap(),
            format!("session=tdold\nsession_id={uuid}\nmode=local\norigin=/o\nwork_dir=/o\n"),
            "no meta step past the cut"
        );
    }

    /// A prefix-trap intent: `tfoo`/`tfoobar` in both directions, so a
    /// substring proof passes stale bytes. Shape-valid (full with a work
    /// witness) so the trap tests the asset check, not the validator.
    fn trap_intent(old: &str, new: &str, old_work: &str, new_work: &str) -> Intent {
        parse_intent(
            format!(
                "rename_intent=1\n\
                 session_id=e795c9e9-1234-4890-abcd-ef0123456789\n\
                 old={old}\n\
                 new={new}\n\
                 mode=full\n\
                 old_work={old_work}\n\
                 new_work={new_work}\n\
                 origin=/o\n\
                 server_kind=ambient\n\
                 server_value=\n\
                 phase=prepared\n\
                 work_dev=5\n\
                 work_ino=7\n\
                 admin_dev=0\n\
                 admin_ino=0\n"
            )
            .as_bytes(),
        )
        .expect("a trap intent")
    }

    /// B4: the manifest proof compares canonical expected bytes, so any stale
    /// byte fails in both prefix directions. Smallest defeating mutation:
    /// fragment containment for the session or the address.
    #[test]
    fn the_manifest_proof_is_exact_in_both_prefix_directions() {
        let dir = scratch("manifest-trap");
        // The meta the render reads: managed mode, new work address.
        std::fs::write(
            dir.join("meta"),
            "session=tfoobar\nmode=full\norigin=/o\nwork_dir=/wt/tfoobar\nmain_pane=%0\n",
        )
        .unwrap();
        let forward = trap_intent("tfoo", "tfoobar", "/wt/tfoo", "/wt/tfoobar");
        let backward = trap_intent("tfoobar", "tfoo", "/wt/tfoobar", "/wt/tfoo");
        // Fresh canonical bytes verify for the pair they render...
        let fresh = expected_manifest(&dir, "tfoobar");
        std::fs::write(dir.join("workspace.md"), &fresh).unwrap();
        assert!(manifest_ready(&dir, &forward));
        // ...but never for the reverse pair, whose every line differs only by
        // the shared prefix.
        assert!(!manifest_ready(&dir, &backward));
        // Any stale byte fails, including a mixed address a fragment check
        // accepts (it contains every new-name/new-work fragment).
        let stale = fresh.replacen("Directory: /wt/tfoobar", "Directory: /wt/tfoo", 1);
        assert_ne!(stale, fresh);
        std::fs::write(dir.join("workspace.md"), &stale).unwrap();
        assert!(!manifest_ready(&dir, &forward));
        assert!(!manifest_ready(&dir, &backward));
    }

    /// B4 + I7: opencode pairs compare canonical expected bytes per
    /// tool-required seat, and helper links must address the recorded core
    /// and exist. Smallest defeating mutations: fragment pointers;
    /// presence-based pairs; type-only helper checks.
    #[test]
    fn the_provider_and_helper_proofs_reject_stale_targets() {
        let dir = scratch("asset-trap");
        let core = dir.join("ae-core");
        std::fs::write(&core, b"core").unwrap();
        let other = dir.join("other");
        std::fs::write(&other, b"other").unwrap();
        let meta = format!(
            "session=tfoobar\nmode=full\norigin=/o\nwork_dir=/wt/tfoobar\nseat.main=lead\nprofile.main=opencode\nharness_session.main=e795c9e9-1234-4890-abcd-ef0123456789\nagent_bin.main=/tmp/fake-bin/opencode\nae_core={}\n",
            core.display()
        );
        std::fs::write(dir.join("meta"), &meta).unwrap();
        let forward = trap_intent("tfoo", "tfoobar", "/wt/tfoo", "/wt/tfoobar");
        // S1: an explicit seat row resolves with no session proof.
        let seat_dir = dir.join("seat-explicit").display().to_string();
        let missing = dir.join("session-missing").display().to_string();
        assert!(!Path::new(&missing).exists());
        let explicit = meta.replace(
            "seat.main=lead\n",
            &format!("seat.main=lead\nwork_dir.main={seat_dir}\n"),
        );
        std::fs::write(dir.join("meta"), &explicit).unwrap();
        let absent = trap_intent("tfoo", "tfoobar", "/wt/tfoo", &missing);
        let planned = opencode_plan(&dir, &absent).expect("explicit plans with no session dir");
        let pair = &planned.required[0];
        let md = String::from_utf8_lossy(&pair.md_bytes);
        let json = String::from_utf8_lossy(&pair.json_bytes);
        let sentence = format!(
            "EXTERNAL SEAT: this seat uses the caller-prepared directory {seat_dir}. It is user-managed;"
        );
        assert!(md.contains(&sentence), "{md}");
        let pointer = crate::json::Value::Str(pair.md.display().to_string()).render();
        let want_json = format!("{{\"instructions\":[{pointer}]}}\n");
        assert_eq!(json.into_owned(), want_json);
        // Inherited renders byte-identical to the legacy document.
        std::fs::write(dir.join("meta"), &meta).unwrap();
        let legacy = opencode_plan(&dir, &absent).expect("inherited plans");
        let want = crate::render::context_document(&dir, "tfoobar", &missing, "main", &[]);
        let legacy_md = String::from_utf8_lossy(&legacy.required[0].md_bytes);
        assert_eq!(legacy_md, format!("{want}\n"));
        std::fs::write(dir.join("meta"), &meta).unwrap();
        // Canonical bytes from the plan itself verify...
        let plan = opencode_plan(&dir, &forward).expect("a plan");
        assert_eq!(plan.required.len(), 1, "the opencode seat requires a pair");
        for file in &plan.required {
            std::fs::write(&file.md, &file.md_bytes).unwrap();
            std::fs::write(&file.json, &file.json_bytes).unwrap();
        }
        assert!(opencode_current(&dir, &forward));
        // ...a missing pair does not (absence is never ready)...
        let md_only = plan.required[0].md.clone();
        assert!(std::fs::remove_file(&md_only).is_ok());
        assert!(!opencode_current(&dir, &forward));
        std::fs::write(
            &md_only,
            "stale prompt mentioning tfoobar and /wt/tfoobar fragments\n",
        )
        .unwrap();
        // ...and neither does a stale file carrying every fragment.
        assert!(!opencode_current(&dir, &forward));

        // Helpers: good links pass; a dangling or repointed `send` fails.
        for helper in crate::shim::HELPERS {
            std::os::unix::fs::symlink(&core, dir.join(helper.name)).unwrap();
        }
        assert!(helpers_ready(&dir));
        let _ = std::fs::remove_file(dir.join("send"));
        std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("send")).unwrap();
        assert!(!helpers_ready(&dir), "a dangling link is not checked");
        let _ = std::fs::remove_file(dir.join("send"));
        std::os::unix::fs::symlink(&other, dir.join("send")).unwrap();
        assert!(!helpers_ready(&dir), "a repointed link is not checked");
    }

    /// S1: seat rows survive the meta rewrite; a duplicate refuses pre-assets, honestly.
    #[test]
    fn the_transaction_keeps_seat_rows_and_refuses_a_duplicate_before_assets() {
        let root = scratch("s1-seat-rows");
        let dir = root.join("sessions").join("tfoobar");
        std::fs::create_dir_all(&dir).unwrap();
        let seat = dir.join("seat-explicit").display().to_string();
        let before = format!(
            "session=tfoo\nsession_id=e795c9e9-1234-4890-abcd-ef0123456789\nmode=full\norigin=/o\nwork_dir=/wt/tfoo\nwork_dir.main={seat}\nseat.main=lead\nprofile.main=opencode\nagent_bin.main=/tmp/fake-bin/opencode\nae_core={}\n",
            root.join("ae-core").display()
        );
        std::fs::write(dir.join("meta"), &before).unwrap();
        let mut intent = trap_intent("tfoo", "tfoobar", "/wt/tfoo", "/wt/tfoobar");
        do_meta(&root, &intent).expect("meta publishes");
        let after = std::fs::read_to_string(dir.join("meta")).unwrap();
        let want = before.replace("session=tfoo\n", "session=tfoobar\n");
        let want = want.replace("work_dir=/wt/tfoo\n", "work_dir=/wt/tfoobar\n");
        assert_eq!(after, want, "only the identity rows move");
        std::fs::write(dir.join("meta"), format!("{after}work_dir.main={seat}\n")).unwrap();
        std::fs::write(root.join("ae-core"), b"core").unwrap();
        let manifest = b"sentinel manifest\n";
        std::fs::write(dir.join("workspace.md"), manifest).unwrap();
        std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("send")).unwrap();
        intent.phase = PHASE_META_PUBLISHED.to_owned();
        match complete_transaction(
            &root,
            &mut intent,
            (None, "human"),
            &mut None,
            &mut Vec::new(),
        ) {
            Err(TxnError::Fail(msg)) => {
                assert!(msg.contains("coherent meta published"), "{msg}");
                assert!(msg.contains("Remaining: assets, result"), "{msg}");
            }
            other => panic!("a duplicate row refuses honestly, got {other:?}"),
        }
        assert_eq!(std::fs::read(dir.join("workspace.md")).unwrap(), manifest);
        assert_eq!(
            std::fs::read_link(dir.join("send")).unwrap(),
            dir.join("nowhere")
        );
        assert!(std::fs::remove_dir_all(&root).is_ok());
    }

    /// Sweep ADD: the state move itself refuses a destination entry even
    /// past the under-lock recheck. Smallest defeating mutation: drop the
    /// destination classification (the planted link is replaced).
    #[test]
    fn the_state_move_refuses_a_destination_entry() {
        let root = scratch("state-dest-entry");
        let sessions = root.join("sessions");
        let old = sessions.join("sold");
        std::fs::create_dir_all(&old).unwrap();
        let uuid = "e795c9e9-1234-4890-abcd-ef0123456789";
        std::fs::write(
            old.join("meta"),
            format!("session=sold\nsession_id={uuid}\nmode=local\norigin=/o\nwork_dir=/o\n"),
        )
        .unwrap();
        let intent = Intent {
            uuid: uuid.to_owned(),
            old: "sold".to_owned(),
            new: "snew".to_owned(),
            mode: WorkMode::Local,
            old_work: "/o".to_owned(),
            new_work: "/o".to_owned(),
            origin: "/o".to_owned(),
            server_kind: "ambient".to_owned(),
            server_value: String::new(),
            phase: PHASE_PREPARED.to_owned(),
            work_dev: 0,
            work_ino: 0,
            admin_dev: 0,
            admin_ino: 0,
            nonce: None,
        };
        std::os::unix::fs::symlink("/nonexistent-target-under-test", sessions.join("snew"))
            .unwrap();
        let refused = do_state_move(&root, &intent);
        assert!(refused.is_err(), "a planted link must refuse");
        assert!(old.is_dir(), "the old state is intact");
        assert_eq!(
            std::fs::read_link(sessions.join("snew")).unwrap(),
            PathBuf::from("/nonexistent-target-under-test"),
            "the planted link is preserved"
        );
    }

    /// Without a claim the move refuses even a link to a direct sibling, which the sweep
    /// alone would take. The source, its id, that link and an older path stay as they are.
    #[test]
    fn the_state_move_takes_no_helper_link_without_a_claim() {
        let root = scratch("state-dest-helper");
        let sessions = root.join("sessions");
        let intent = trap_intent("sold", "snew", "/o/sold", "/o/snew");
        let meta = format!("session=sold\nsession_id={}\n", intent.uuid);
        let source = cell(&sessions, "sold", None).join("meta");
        std::fs::write(&source, &meta).unwrap();
        let _held = ["snew", "sold"].map(|name| crate::lifecycle::lock(&root, name).unwrap());
        let links = [("snew", "sthird"), ("sprior", "snew")];
        for (path, name) in links {
            std::os::unix::fs::symlink(sessions.join(name), sessions.join(path)).unwrap();
        }
        let refused = do_state_move(&root, &intent);
        for (path, name) in links {
            let leads = std::fs::read_link(sessions.join(path)).ok();
            assert_eq!(leads, Some(sessions.join(name)), "{path}: {refused:?}");
        }
        assert_eq!(std::fs::read_to_string(source).unwrap(), meta);
        let why = refused.expect_err("an unclaimed link refuses");
        assert!(why.contains("became a symlink mid-transaction"), "{why}");
        std::fs::remove_dir_all(root).expect("scratch cleanup");
    }

    /// B7: the helper core prefers the recorded pin while it exists, else the
    /// running core. Smallest defeating mutation: always the running core
    /// (a pinned session repairs away from its pin).
    #[test]
    fn the_helper_core_prefers_the_recorded_pin() {
        let dir = scratch("helper-core");
        let pinned = dir.join("pinned-core");
        std::fs::write(&pinned, b"pinned").unwrap();
        std::fs::write(
            dir.join("meta"),
            format!("session=s\nmode=local\nae_core={}\n", pinned.display()),
        )
        .unwrap();
        assert_eq!(helper_core(&dir), Some(pinned.clone()));
        assert!(std::fs::remove_file(&pinned).is_ok());
        assert_eq!(helper_core(&dir), crate::shape::resolved_exe());
    }

    /// IMPORTANT (r4-I2): with no provable core, readiness fails instead of
    /// blessing arbitrary links. Smallest defeating mutation: existence-only
    /// fallback (unproved links read ready).
    #[test]
    fn unproved_core_never_reads_ready() {
        let dir = scratch("unproved-core");
        let other = dir.join("other");
        std::fs::write(&other, b"other").unwrap();
        for helper in crate::shim::HELPERS {
            std::os::unix::fs::symlink(&other, dir.join(helper.name)).unwrap();
        }
        assert!(!helpers_ready_with(&dir, None));
    }

    /// IMPORTANT (r4-I3 + r5): a valid payload under a foreign digest stem
    /// is damage with attributable endpoints — never trusted pending state,
    /// never silently foreign. Smallest defeating mutation: skip the stem
    /// correlation (the ghost becomes pending).
    #[test]
    fn a_foreign_digest_stem_is_damaged_not_pending() {
        let root = scratch("foreign-digest");
        let sessions = root.join("sessions");
        let old: String = std::iter::repeat_n('o', 128).collect();
        let new: String = std::iter::repeat_n('n', 128).collect();
        let doc = format!(
            "rename_intent=1\nsession_id=e795c9e9-1234-4890-abcd-ef0123456789\nold={old}\nnew={new}\nmode=local\nold_work=/w\nnew_work=/w\norigin=/w\nserver_kind=ambient\nserver_value=\nphase=prepared\nwork_dev=0\nwork_ino=0\nadmin_dev=0\nadmin_ino=0\n"
        );
        // The payload's own stem would be trusted; a foreign stem is not.
        let own = sessions.join(format!("{}.intent", carrier_stem(&old, &new)));
        std::fs::write(&own, &doc).unwrap();
        assert!(matches!(
            classify_file(&own),
            Some(Classified { result: Ok(_), .. })
        ));
        let ghost = sessions.join(".rename.0000000000000000.intent");
        std::fs::write(&ghost, &doc).unwrap();
        match classify_file(&ghost) {
            Some(Classified {
                old: Some(ghost_old),
                new: Some(ghost_new),
                result: Err(_),
            }) => {
                assert_eq!(ghost_old, old);
                assert_eq!(ghost_new, new);
            }
            other => panic!("a foreign stem must be attributed damage: {other:?}"),
        }
        assert!(intent_blocks(&root, &old).is_some(), "own stem blocks");
    }

    /// IMPORTANT (r4-I4): an attributed pending digest transaction blocks
    /// only its own endpoints; unrelated sessions proceed. Smallest defeating
    /// mutation: drop the endpoint filter (one long-name rename denies the
    /// fleet).
    #[test]
    fn a_pending_digest_blocks_only_its_endpoints() {
        let root = scratch("digest-endpoints");
        let sessions = root.join("sessions");
        let old: String = std::iter::repeat_n('o', 128).collect();
        let new: String = std::iter::repeat_n('n', 128).collect();
        let doc = format!(
            "rename_intent=1\nsession_id=e795c9e9-1234-4890-abcd-ef0123456789\nold={old}\nnew={new}\nmode=local\nold_work=/w\nnew_work=/w\norigin=/w\nserver_kind=ambient\nserver_value=\nphase=prepared\nwork_dev=0\nwork_ino=0\nadmin_dev=0\nadmin_ino=0\n"
        );
        std::fs::write(
            sessions.join(format!("{}.intent", carrier_stem(&old, &new))),
            &doc,
        )
        .unwrap();
        assert!(intent_blocks(&root, &old).is_some());
        assert!(intent_blocks(&root, &new).is_some());
        assert_eq!(intent_blocks(&root, "unrelated"), None);
    }

    #[test]
    fn more_than_two_operands_is_a_usage_refusal() {
        let root = scratch("threeargs");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&root, &words(&["a", "b", "c"]), &mut out, &mut err).unwrap();
        assert_eq!(code, EXIT_USAGE);
    }

    #[test]
    fn the_target_takes_the_grammar_and_the_refusal_quotes_it() {
        let root = scratch("grammar");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&root, &words(&["old", "has space"]), &mut out, &mut err).unwrap();
        assert_eq!(code, EXIT_FAILED);
        let text = String::from_utf8_lossy(&err);
        assert!(text.contains("invalid session name 'has space'"), "{text}");
        assert!(
            text.contains(crate::session_launch::name::SESSION_NAME_GRAMMAR),
            "{text}"
        );
        assert!(out.is_empty(), "nothing was renamed");
    }

    #[test]
    fn a_symlinked_session_path_is_refused_before_any_move() {
        let root = scratch("symlink");
        let sessions = root.join("sessions");
        std::fs::create_dir_all(sessions.join("real")).unwrap();
        std::os::unix::fs::symlink(sessions.join("real"), sessions.join("linked")).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&root, &words(&["linked", "fresh"]), &mut out, &mut err).unwrap();
        assert_eq!(code, EXIT_FAILED);
        assert!(
            String::from_utf8_lossy(&err).contains("is a symlink"),
            "{}",
            String::from_utf8_lossy(&err)
        );
        // The link is still a link: nothing was moved through it.
        assert!(is_symlink(&sessions.join("linked")));
    }

    /// A1: a stopped source without a stable UUID refuses explicitly — minting
    /// one implicitly is an explicit migration decision, never a rename side
    /// effect. Smallest defeating mutation: skip the UUID proof in preflight.
    #[test]
    fn a_source_without_a_stable_uuid_is_refused_and_moves_nothing() {
        let root = scratch("notrunning");
        let dir = root.join("sessions").join("old");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("meta"), "session=old\nmode=local\n").unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&root, &words(&["old", "new"]), &mut out, &mut err).unwrap();
        assert_eq!(code, EXIT_FAILED);
        assert!(
            String::from_utf8_lossy(&err).contains("no stable session UUID"),
            "{}",
            String::from_utf8_lossy(&err)
        );
        assert!(dir.join("meta").exists(), "the source survived");
        assert!(!root.join("sessions").join("new").exists());
        assert!(
            !root
                .join("sessions")
                .join(".rename.old.new.intent")
                .exists(),
            "no intent was published"
        );
    }

    #[test]
    fn the_status_paths_shape_is_mode_aware_and_shortened_against_home() {
        assert_eq!(
            crate::session_launch::status_paths("local", "/o", "/w", "/h"),
            "/w"
        );
        assert_eq!(
            crate::session_launch::status_paths("git", "/o", "/w", "/h"),
            "/o → /w"
        );
        // The shortening is what keeps the branch and the watch count on the
        // bar beside a worktree path spelled in full.
        assert_eq!(
            crate::session_launch::status_paths("git", "/h/p/ae", "/h/.ae/worktrees/feat", "/h"),
            "~/p/ae → ~/…/worktrees/feat"
        );
    }

    /// The explicit-home refusal names the fresh start the rename
    /// would force — there is no `--continue` fallback left to force.
    #[test]
    fn the_explicit_home_refusal_names_the_fresh_start() {
        let dir = scratch("fresh-word");
        let home = dir.join("home");
        let old = dir.join("old-work");
        let new = dir.join("new-work");
        let id = "0199c0de-3333-4890-abcd-ef0123456789";
        let transcript = home.join("projects").join(crate::carry::project_key(&old));
        std::fs::create_dir_all(&transcript).unwrap();
        std::fs::write(transcript.join(format!("{id}.jsonl")), "{}\n").unwrap();
        let meta = format!(
            "schema=2\nseat.main=lead\nagent_bin.main=claude\nconfig_home.main={}\nharness_session.main={id}\n",
            home.display()
        );
        let parsed = crate::meta::Meta::parse(&meta);
        let err = explicit_home_check(
            parsed.roster(),
            &old.display().to_string(),
            &new.display().to_string(),
        )
        .expect_err("a transcript the rename would strand refuses");
        assert!(
            err.contains("force a fresh start"),
            "the refusal names the fresh start: {err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pending request is judged by its OWN opening: the newest `ask` or
    /// `review` that opened its id — never a later record that merely shares
    /// the id (a reply), nor a later ask of another id.
    #[test]
    fn a_pending_request_is_judged_by_its_own_opening_record() {
        let event = |action: &str, reference: &str, target: &str| {
            crate::events::Event::parse_line(&format!(
                r#"{{"ts":"2026-10-10T10:00:00Z","actor":"lead","action":"{action}","target":"{target}","ref":"{reference}"}}"#
            ))
            .expect("a fixture event")
        };
        let events = [
            event("ask", "r1", "colead"),
            event("reply", "r1", "lead"),
            event("review", "r2", "scribe"),
        ];
        let opened = opening_of(&events, "r1").map(|e| (e.action.as_str(), e.target.as_deref()));
        assert_eq!(opened, Some(("ask", Some("colead"))));
        assert!(opening_of(&events, "r3").is_none(), "no opening, no guess");
    }

    /// Only an asker that is BOTH slotless and external (an `ae:` or
    /// chat-bridge asker) is bound to no session name: a slotless ordinary
    /// asker, or an external-looking display with a recorded slot, still
    /// strands when its session is renamed.
    #[test]
    fn only_a_slotless_external_asker_is_exempt_from_stranding() {
        let id = "0199c0de-1111-4890-abcd-ef0123456789";
        let ask = |actor: &str, slot: &str| {
            crate::events::Event::parse_line(&format!(
                r#"{{"ts":"2026-10-10T10:00:00Z","actor":"{actor}","action":"ask","target":"colead","ref":"r1"{slot},"actor_session":"old","target_slot":"worker.0","target_session":"peer","target_session_id":"{id}"}}"#
            ))
            .expect("a fixture event")
        };
        assert!(strands(&ask("human", ""), None), "slotless, not external");
        let slotted = ask("ae:seats:x", r#","actor_slot":"main""#);
        assert!(strands(&slotted, None), "external display, recorded slot");
        assert!(
            !strands(&ask("ae:seats:x", ""), None),
            "slotless and external"
        );
    }

    /// Plumbing: the state move is complete only when the old address is
    /// entirely gone AND the new one carries the intent's UUID (fn doc).
    #[test]
    fn the_state_move_is_complete_only_when_old_is_gone_and_new_has_the_uuid() {
        let root = scratch("state-moved");
        let sessions = root.join("sessions");
        let intent = trap_intent("sold", "snew", "/o/sold", "/o/snew");
        let meta = |name: &str, uuid: &str| {
            std::fs::create_dir_all(sessions.join(name)).unwrap();
            let text = format!("session={name}\nsession_id={uuid}\n");
            std::fs::write(sessions.join(name).join("meta"), text).unwrap();
        };
        meta("sold", &intent.uuid);
        meta("snew", &intent.uuid);
        assert!(!state_moved(&root, &intent), "the old address lingers");
        std::fs::remove_dir_all(sessions.join("sold")).unwrap();
        assert!(state_moved(&root, &intent), "moved");
        meta("snew", "0199c0de-1111-4890-abcd-ef0123456789");
        assert!(!state_moved(&root, &intent), "another session's UUID");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Plumbing (fn doc): a completed carrier whose new name a fresh session
    /// reused is no completion — it re-proves the whole fresh preflight.
    #[test]
    fn a_reused_new_name_is_a_fresh_preflight_never_a_completion() {
        let root = scratch("converge-reused");
        let intent = trap_intent("sold", "snew", "/o/sold", "/o/snew");
        let fresh = root.join("sessions").join("snew");
        std::fs::create_dir_all(&fresh).unwrap();
        let meta = "session=snew\nsession_id=0199c0de-1111-4890-abcd-ef0123456789\n";
        std::fs::write(fresh.join("meta"), meta).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let server = ServerId::Ambient;
        let code = converge_completed(
            &root,
            "sold",
            "snew",
            &intent,
            &server,
            (None, "human"),
            Absence::BootProof,
            &mut None,
            &mut out,
            &mut err,
        );
        let said = String::from_utf8_lossy(&err);
        assert_eq!(code.unwrap(), EXIT_FAILED, "{said}");
        assert!(
            said.contains("'sold' has no state directory") && !said.contains("completed"),
            "{said}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Plumbing (fn doc): recovery locates the UUID on exactly one side and
    /// never touches a side another session's UUID now occupies.
    #[test]
    fn recovery_refuses_a_side_another_session_occupies() {
        let intent = trap_intent("sold", "snew", "/o/sold", "/o/snew");
        let (ours, foreign) = (intent.uuid.as_str(), "0199c0de-1111-4890-abcd-ef0123456789");
        for (old_id, new_id, occupied) in [(ours, foreign, "snew"), (foreign, ours, "sold")] {
            let root = scratch(&format!("recover-{occupied}"));
            for (name, id) in [("sold", old_id), ("snew", new_id)] {
                let dir = root.join("sessions").join(name);
                std::fs::create_dir_all(&dir).unwrap();
                let sock = root.join("no-sock");
                let meta = format!(
                    "session={name}\nsession_id={id}\ntmux_server_kind=socket\ntmux_server={}\n",
                    sock.display()
                );
                std::fs::write(dir.join("meta"), meta).unwrap();
            }
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = recover(&root, "sold", "snew", &intent, None, &mut out, &mut err).unwrap();
            let said = String::from_utf8_lossy(&err);
            let named = format!("{occupied}' is now occupied by another session");
            assert!(code == EXIT_FAILED && said.contains(&named), "{said}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// A stopped session whose recorded server is unreachable: the plain
    /// rename may still cross the boot-time proof, and the bound rename never
    /// does, neither at the fresh preflight nor on a recovered retry.
    #[test]
    fn a_bound_rename_never_crosses_the_boot_time_proof_of_an_unreachable_server() {
        let root = scratch("strict-absence");
        let dir = root.join("sessions").join("sold");
        std::fs::create_dir_all(&dir).unwrap();
        let intent = trap_intent("sold", "snew", "/o/sold", "/o/snew");
        let meta = format!(
            "session=sold\nsession_id={}\nmode=local\norigin=/o\nwork_dir=/o/sold\n",
            intent.uuid
        );
        std::fs::write(dir.join("meta"), meta).unwrap();
        // A relative socket is no address: the probe is unknown, and no tmux runs.
        let server = ServerId::Selected(crate::meta::Selector::Socket(std::path::PathBuf::from(
            "no-sock",
        )));
        let strict = "a bound rename moves only a session that server positively reports absent";
        let unreachable = "its recorded tmux server is unreachable";
        let fresh = |absence| {
            preflight(&root, "sold", "snew", &server, None, absence)
                .err()
                .unwrap_or_default()
        };
        let retry = |absence| {
            reprove_stopped(&dir, &server, &intent, absence)
                .err()
                .map(|refusal| refusal.0)
                .unwrap_or_default()
        };
        for said in [fresh(Absence::Strict), retry(Absence::Strict)] {
            assert!(said.contains(strict), "{said}");
        }
        for said in [fresh(Absence::BootProof), retry(Absence::BootProof)] {
            assert!(
                said.contains(unreachable) && !said.contains(strict),
                "{said}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
