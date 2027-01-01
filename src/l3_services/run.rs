//! `_run <session-dir> <slot>` — what a pane runs, and the whole of it.
//!
//! The pane's command is `<head> _run <session-dir> <slot>`: read the seat,
//! build the tool command with the SAME builders the launch uses, decide
//! create-vs-resume, then `exec` the tool.

use std::io::Write;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::birth::FactKind;
use crate::conversation::{Probe, Start};
use crate::launch;
use crate::tool::{ContextChannel, ResumeForm, StoreProbe, ToolKind};

pub(crate) mod composed;
pub(crate) mod instructions;
pub(crate) mod pair_judge;
mod proof;
pub(crate) mod refresh;
pub(crate) mod slim;
pub(crate) mod steer;

/// Which form of the tool command a run builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// No start marker: this seat has no conversation yet.
    Create,
    /// The marker is there: this seat has run before.
    Resume,
}

impl Mode {
    /// The word `--print` reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Resume => "resume",
        }
    }
}

/// Everything an `exec` needs: the environment deltas peeled off the command's
/// `env` prefix, and the argv itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Create or resume.
    pub mode: Mode,
    /// The tool the seat launches.
    pub tool: ToolKind,
    /// Does the prefix start from an EMPTY environment (`env -i`)?
    pub clear: bool,
    /// Names the `env -u` prefix removes.
    pub unset: Vec<String>,
    /// Assignments the `env` prefix makes, in order.
    pub set: Vec<(String, String)>,
    /// The tool and its arguments — never empty.
    pub argv: Vec<String>,
    /// A first start publishes this row before its marker and exec.
    config_home_row: Option<String>,
    /// An implicit first start publishes its effective `HOME` with the store.
    config_home_base_row: Option<String>,
    /// A retained conversation whose current config points elsewhere.
    config_home_notice: Option<String>,
    /// What a resumed seat says about a recorded manual model.
    model_notice: Option<String>,
    /// What a fresh-start resume says about the conversation it refuses.
    resume_notice: Option<String>,
    /// What a resume FALLBACK records before the exec — the guard the meta
    /// must still satisfy, and the fresh id. Never part of `render()`, except
    /// through [`Plan::render`]'s illustrative-mint note.
    fresh: Option<FreshRecord>,
    /// On an exact resume, the work directory ae recorded for the seat: the
    /// `-C` value the busy-steer pins carry ([`steer::pin`]).
    resume_dir: Option<String>,
    /// The effort record a real run drops before the exec; `--print` never.
    effort: Option<EffortStep>,
    /// What a start says about a saved `OpenCode` variant that shadows the
    /// profile's explicit one (#310).
    variant_notice: Option<String>,
    /// What a resume says about an effort move it replays.
    effort_notice: Option<String>,
    /// This start's launch baseline; `None` for a tool whose model ae does not
    /// observe.
    launch: Option<LaunchBaseline>,
    /// Why the observed record is not applied on this start, journaled once.
    refusal: Option<String>,
    /// Set only for a worker whose context points at `workspace.md`: the target
    /// a real start makes true before the tool launches.
    reference: Option<SpawnReference>,
    /// Set only for a worker's first start (`Create` on a `spawned.*` slot
    /// whose launch id is a birth id): the birth its start facts staple to.
    /// Never part of `render()`.
    birth: Option<BirthStart>,
    /// What this start proves of the relay context turn it hands a lead-pair
    /// seat: a real start records it as `context.<slot>` before the exec.
    /// Never part of `render()`.
    context_stamp: ContextStart,
}

/// The roster slot prefix of a seat a spawn made.
const SPAWNED: &str = "spawned.";

/// Whose birth a worker's first start writes its start facts for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BirthStart {
    agent: String,
    session_id: String,
    launch_id: String,
}

impl BirthStart {
    /// The birth of `seat`'s start on `slot`, when this start is a worker's
    /// Create and the seat's launch id can name a birth at all.
    fn of(seat: &Seat, slot: &str, mode: Mode, session_id: String) -> Option<Self> {
        (mode == Mode::Create
            && slot.starts_with(SPAWNED)
            && crate::archive::is_canonical_uuid(&seat.launch_id))
        .then(|| Self {
            agent: seat.agent.clone(),
            session_id,
            launch_id: seat.launch_id.clone(),
        })
    }
}

/// What a worker's spawn pointer needs of `workspace.md`: the session and the
/// config files whose winning `spawn_instructions` its context was rendered from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SpawnReference {
    session: String,
    config_files: Vec<PathBuf>,
}

/// What `run` journals about this start's conversation, and for which seat.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice(crate::conversation::Record, String, String);

/// An effort discard `run` writes after the print gate: the facts its proof
/// re-checks under the meta lock, and what its record says.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EffortStep {
    session: String,
    session_id: String,
    agent: String,
    tool: ToolKind,
    launch_id: String,
    rows: Vec<Vec<u8>>,
    episode: Option<i64>,
    why: Dropped,
}

/// Why a resume drops a seat's effort record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dropped {
    /// Journaled as a discard.
    Discard(crate::effort::Discarded),
    /// An authorized step down this launch cannot keep: journaled failed.
    Failed(crate::effort::Transition),
}

impl EffortStep {
    fn proof<'a>(&'a self, slot: &'a str) -> crate::meta::EffortProof<'a> {
        crate::meta::EffortProof {
            session_id: &self.session_id,
            slot,
            agent: &self.agent,
            tool: self.tool,
            launch_id: &self.launch_id,
            rows: self.rows.clone(),
        }
    }

    fn line(&self, slot: &str) -> String {
        let seat = crate::effort::DiscardSeat {
            session: &self.session,
            session_id: &self.session_id,
            slot,
            agent: &self.agent,
        };
        let now = crate::time::Timestamp::now();
        match self.why {
            Dropped::Discard(why) => crate::effort::discard_line(now, &seat, self.episode, why),
            Dropped::Failed(t) => crate::effort::line(
                now,
                &seat,
                crate::effort::FAILED,
                &format!("{}-down", self.episode.unwrap_or_default()),
                &format!("{}->{}", t.from.word(), t.to.word()),
            ),
        }
    }
}

/// What a resume FALLBACK records: the `_run` compose's view of the seat,
/// which the guarded replacement compares-and-swaps.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FreshRecord {
    /// The agent the slot still must name.
    agent: String,
    /// The tool the slot still must hold.
    tool: ToolKind,
    /// The launch id the seat still must carry.
    launch_id: String,
    /// `harness_session.<slot>` as compose read it.
    read_id: String,
    /// The fresh conversation's id, for a launch-id tool; `None` records
    /// `pending`.
    minted: Option<String>,
}

impl Plan {
    fn clear_queue_on_resume(&self, dir: &Path, slot: &str) {
        if self.mode == Mode::Resume && self.fresh.is_none() && self.tool == ToolKind::queued() {
            crate::deliver::direct::before_resume(dir, slot);
        }
    }

    /// What a start says before the exec about a recorded model, an effort move
    /// and a saved `OpenCode` variant, then a refused owner rules file, in that
    /// order.
    fn start_notices(&self) -> impl Iterator<Item = &String> {
        [
            &self.model_notice,
            &self.effort_notice,
            &self.variant_notice,
            &self.context_stamp.rules_notice,
        ]
        .into_iter()
        .flatten()
    }

    /// The one JSON line `--print` emits.
    #[must_use]
    pub fn render(&self) -> String {
        use crate::json::Value;
        let mut members = vec![
            ("mode".to_owned(), Value::Str(self.mode.as_str().to_owned())),
            ("tool".to_owned(), Value::Str(self.tool.as_str().to_owned())),
            ("env_clear".to_owned(), Value::Bool(self.clear)),
            (
                "env_unset".to_owned(),
                Value::Arr(self.unset.iter().cloned().map(Value::Str).collect()),
            ),
            (
                "env_set".to_owned(),
                Value::Obj(
                    self.set
                        .iter()
                        .map(|(key, value)| (key.clone(), Value::Str(value.clone())))
                        .collect(),
                ),
            ),
            (
                "argv".to_owned(),
                Value::Arr(self.argv.iter().cloned().map(Value::Str).collect()),
            ),
        ];
        // `--print` renders a mint the real run will not use — a
        // separate process mints its own — so the print says so, and writes
        // nothing.
        if self
            .fresh
            .as_ref()
            .is_some_and(|fresh| fresh.minted.is_some())
        {
            members.push((
                "fresh_note".to_owned(),
                Value::Str(
                    "the --session-id above is illustrative; the real run mints its own".to_owned(),
                ),
            ));
        }
        Value::Obj(members).render()
    }
}

/// Forget every generated file a previous occupant of `slot` left behind.
///
/// # Errors
///
/// A removal that failed for any reason but absence.
pub fn clear_slot(dir: &Path, slot: &str) -> std::io::Result<()> {
    let safe = launch::safe_slot(slot);
    for path in [
        started_marker(dir, slot),
        prompt_file(dir, slot),
        dir.join(format!("launch.{safe}.sh")),
        dir.join(format!("codex.{safe}.sid")),
        dir.join(format!("opencode.{safe}.md")),
        dir.join(format!("opencode.{safe}.json")),
    ] {
        match std::fs::remove_file(&path) {
            Err(why) if why.kind() != std::io::ErrorKind::NotFound => return Err(why),
            _ => {}
        }
    }
    Ok(())
}

/// Record the first user message this seat's tool is to be launched with.
///
/// # Errors
///
/// The publication failure, named.
pub fn publish_prompt(dir: &Path, slot: &str, text: &str) -> Result<(), String> {
    launch::publish_data(&prompt_file(dir, slot), text.as_bytes())
}

/// The head of the line a pane runs: the command link when installed and
/// present, else the resolved core. ONE decider for both builders and wait.
///
/// A publish migrates, repoints and relinks every placeable session BEFORE it
/// moves the command link, so a re-run lands on a core that reads that meta.
/// Helpers keep the immutable core; a missing link fails closed to the core.
/// `Displaced` takes the link as shape arithmetic; the gate refuses it first.
fn pane_command_link(shape: &crate::shape::Shape) -> Option<PathBuf> {
    shape
        .command_link()
        .filter(|link| crate::lifecycle::path_exists(link))
}

fn pane_head_for(shape: &crate::shape::Shape, core: &Path) -> PathBuf {
    pane_command_link(shape).unwrap_or_else(|| core.to_path_buf())
}

fn has_installed_pane_head_for(shape: &crate::shape::Shape) -> bool {
    matches!(shape, crate::shape::Shape::Installed { .. }) && pane_command_link(shape).is_some()
}

/// [`pane_head_for`] for this process's own shape.
pub(crate) fn pane_head(core: &Path) -> PathBuf {
    pane_head_for(crate::shape::current(), core)
}

/// Whether an installed shape uses [`pane_head`]'s public command link.
/// Displaced gate refuses first.
pub(crate) fn has_installed_pane_head() -> bool {
    has_installed_pane_head_for(crate::shape::current())
}

/// The line a pane runs, on an already-chosen head: the head, this entry, the
/// session and the seat, each quoted for the shell that reads it.
pub(crate) fn pane_line(head: &Path, dir: &Path, slot: &str, snapshot: Option<&str>) -> String {
    let head = launch::shell_quote(&head.display().to_string());
    let dir = launch::shell_quote(&dir.display().to_string());
    let slot = launch::shell_quote(slot);
    match snapshot {
        None => format!("{head} {} {dir} {slot}", crate::cli::RUN),
        Some(command) => format!(
            "{head} {} --command-snapshot {} {dir} {slot}",
            crate::cli::RUN,
            launch::shell_quote(command)
        ),
    }
}

/// The line a pane runs — the head, this entry, the session and the seat.
#[must_use]
pub fn pane_command(core: &Path, dir: &Path, slot: &str) -> String {
    pane_line(&pane_head(core), dir, slot, None)
}

/// The line a re-paired pane runs, carrying the command preflight validated.
#[must_use]
pub fn pane_command_with_snapshot(core: &Path, dir: &Path, slot: &str, command: &str) -> String {
    pane_line(&pane_head(core), dir, slot, Some(command))
}

/// [`pane_command`] under a fabricated shape — the pin seam; call sites take no shape.
#[must_use]
pub fn pane_command_for(
    shape: &crate::shape::Shape,
    core: &Path,
    dir: &Path,
    slot: &str,
) -> String {
    pane_line(&pane_head_for(shape, core), dir, slot, None)
}

/// [`pane_command_with_snapshot`] under a fabricated shape — the pin seam.
#[must_use]
pub fn pane_command_with_snapshot_for(
    shape: &crate::shape::Shape,
    core: &Path,
    dir: &Path,
    slot: &str,
    command: &str,
) -> String {
    pane_line(&pane_head_for(shape, core), dir, slot, Some(command))
}

/// The exit code for a `_run` that could not build or start its agent.
const EXIT_FAILED: u8 = 1;

/// What a resuming run says before it becomes its tool.
pub const RESUMING: &str = "ae: re-run — resuming this agent, not creating a second session.";

/// The marker whose presence means "this seat has already been launched once".
#[must_use]
pub fn started_marker(dir: &Path, slot: &str) -> PathBuf {
    dir.join(format!("launch.{}.started", launch::safe_slot(slot)))
}

/// The record a move that KEEPS or CARRIES a seat's conversation stages for its
/// starts: lines of `<conversation id> <launch id>`, one for the seat before
/// the move and one for its successor. While a line names the seat's recorded
/// `harness_session.<slot>` and `launch_id.<slot>`, `_run` starts that
/// conversation exactly or not at all ([`must_resume`]). [`clear_slot`]
/// keeps it because a line naming no current launch binds nothing. A peer
/// accepting a fresh conversation can retire its exact line on the stopped role.
#[must_use]
pub fn must_resume_marker(dir: &Path, slot: &str) -> PathBuf {
    dir.join(format!("must_resume.{}", launch::safe_slot(slot)))
}

/// The most a strict resume record may hold: two lines of an id and a launch
/// id, with room to spare. A longer one is no record ae wrote, and refuses.
pub(crate) const MUST_RESUME_CAP: u64 = 512;

/// THE STRICT RESUME: a seat whose [`must_resume_marker`] names its recorded
/// conversation and launch starts only on a resume the store PROVES
/// ([`Probe::Found`]). A missing start marker, a conversation not in its
/// store, one ae cannot read and a store ae cannot probe all refuse BEFORE
/// anything is published or exec'd, so the pane stays at its shell instead of
/// opening a fresh conversation. Each line is compared byte for byte and never
/// parsed; a record that is not a regular file, cannot be read or is longer
/// than [`MUST_RESUME_CAP`] refuses too.
fn must_resume(
    dir: &Path,
    slot: &str,
    seat: &Seat,
    mode: Mode,
    probe: Option<Probe>,
) -> Result<(), String> {
    let marker = must_resume_marker(dir, slot);
    let unusable = |why: &str| {
        format!(
            "seat {slot}: the strict resume record {} cannot be used ({why}) — refusing to \
             start, so no fresh conversation replaces the one a move kept",
            marker.display()
        )
    };
    let held = match crate::store::read_capped(&marker, MUST_RESUME_CAP) {
        Ok(crate::store::SourceRead::Absent) => return Ok(()),
        Ok(crate::store::SourceRead::Ready(bytes)) => bytes,
        Ok(crate::store::SourceRead::Invalid(why) | crate::store::SourceRead::Unreadable(why)) => {
            return Err(unusable(&why));
        }
        Err(_) => return Err(unusable(&format!("longer than {MUST_RESUME_CAP} bytes"))),
    };
    let id = seat.harness_session.as_str();
    if !strict_line(&held, id, &seat.launch_id) {
        return Ok(());
    }
    if probe == Some(Probe::Taken)
        && let Some(who) = crate::conversation::holder(dir, slot, id)
    {
        let remedy = if seat_main(dir, slot) {
            "ae orchestrator --restart --reason <why> --new-conversation".to_owned()
        } else {
            format!(
                "ae reseat {} {} --using <different-profile>",
                seat.session, seat.agent
            )
        };
        return Err(format!("{who} records {id}. Start fresh with: {remedy}"));
    }
    exact_resume(seat, mode, probe).map_err(|gap| {
        format!(
            "seat {slot}: ae moved this seat to resume conversation {id}, and {gap} — refusing a \
             fresh start; the pane stays at its shell. Restore the conversation and relaunch, or \
             remove {} to start fresh",
            marker.display()
        )
    })
}

fn strict_line(held: &[u8], id: &str, launch: &str) -> bool {
    let line = format!("{id} {launch}");
    !id.is_empty()
        && held
            .split(|byte| *byte == b'\n')
            .any(|row| row == line.as_bytes())
}

fn exact_resume(seat: &Seat, mode: Mode, probe: Option<Probe>) -> Result<(), String> {
    Err(match (mode, probe) {
        // The profile is re-read on every start: one edited to another harness
        // would probe a different store for the same id.
        _ if seat.tool != seat.recorded_tool => format!(
            "its profile now runs {}, not the recorded {}",
            seat.tool.as_str(),
            seat.recorded_tool.as_str()
        ),
        (Mode::Resume, Some(Probe::Taken)) => "another seat records it".to_owned(),
        (Mode::Resume, Some(Probe::Found)) => return Ok(()),
        (Mode::Create, _) => "its start marker is gone".to_owned(),
        (Mode::Resume, Some(Probe::NotFound)) => "it is not in its store".to_owned(),
        (Mode::Resume, Some(Probe::Unprobed)) => "ae cannot probe its store".to_owned(),
        (Mode::Resume, Some(Probe::Unreadable)) => "its store cannot be read".to_owned(),
        (Mode::Resume, Some(Probe::NoId) | None) => "it has no usable id".to_owned(),
    })
}

/// The conversation after settlement, and the one strict line the restart
/// can retire if the caller explicitly accepted a fresh conversation.
pub(crate) struct RestartPlan {
    pub(crate) conversation: String,
    pub(crate) gap: Option<String>,
    /// Only positive absence in the original tool permits a lost-id repair.
    pub(crate) lost: bool,
    /// The original tool needs no store probe for a normal launch with this
    /// id, either on its first start or with a recorded-id-only adapter.
    pub(crate) unprobed: bool,
    pub(crate) strict: Option<(String, String)>,
}

/// Read-only checks in the seat's working directory, never the caller's.
/// Accepting a new conversation waives only the exact resume requirement.
pub(crate) fn prepare_restart(dir: &Path) -> Result<RestartPlan, String> {
    let slot = "main";
    let mut seat = read_seat(dir, slot, None)?;
    let mode = launch_mode(dir, slot);
    let (_, identity) = launch_store(slot, &seat)?;
    let probe = (mode == Mode::Resume).then(|| {
        probe_in(
            seat.tool,
            &seat.harness_session,
            &identity.effective,
            Some(Path::new(&seat.work_dir)),
        )
    });
    let exact = matches!(probe, Some(Probe::Found | Probe::Unprobed));
    effort_on_resume(dir, slot, &mut seat, exact)?;
    peel_env(crate::words::split_words(
        seat.command.as_str(),
        &env_lookup,
    )?)?;
    let held = crate::refresh_facts::strict_record(dir, slot)?;
    Ok(RestartPlan {
        gap: crate::conversation::holder(dir, slot, &seat.harness_session)
            .map(|who| format!("{who} records it"))
            .or_else(|| exact_resume(&seat, mode, probe).err()),
        lost: seat.tool == seat.recorded_tool
            && matches!(probe, Some(Probe::NotFound | Probe::NoId)),
        unprobed: seat.tool == seat.recorded_tool
            && (mode == Mode::Create
                || (probe == Some(Probe::Unprobed)
                    && seat.tool.adapter().resume.probe == StoreProbe::RecordedId)),
        strict: strict_line(&held, &seat.harness_session, &seat.launch_id)
            .then(|| (seat.harness_session.clone(), seat.launch_id)),
        conversation: seat.harness_session,
    })
}

/// Called only under the start's lifecycle lock on a proven stopped role.
/// Recheck both identities under the lock that also protects a copy's line.
pub(crate) fn retire_strict(dir: &Path, (id, launch): &(String, String)) -> Result<(), String> {
    use crate::{meta, refresh_facts};
    let _held = meta::lock(dir).map_err(|why| why.to_string())?;
    let bytes = meta::read_bytes(dir).map_err(|why| why.to_string())?;
    let held = refresh_facts::strict_record(dir, "main")?;
    let kept = refresh_facts::without_line(&held, &format!("{id} {launch}"));
    if kept == held
        || meta::sole_value(&bytes, "harness_session.main") != Some(id.as_bytes())
        || meta::sole_value(&bytes, "launch_id.main") != Some(launch.as_bytes())
    {
        return Err("the accepted strict resume record changed".to_owned());
    }
    meta::publish_beside(dir, &must_resume_marker(dir, "main"), &kept)
        .map_err(|why| format!("ae could not retire the strict resume record ({why})"))
}

/// When any seat here last BECAME its tool, epoch seconds.
///
/// The marker above is `_run`'s own pre-exec record, written for every tool and
/// older than every meta row a launch publishes — so it is what a session whose
/// meta predates `started` still has. One of the facts
/// [`crate::inventory::last_live`] weighs against the host's boot time.
///
/// Read by NAME rather than by roster, so a seat the meta no longer lists still
/// counts: the question is when ae last put a tool in a pane here, not who the
/// roster says is seated.
#[must_use]
pub fn newest_start_marker(dir: &Path) -> crate::tmux::Evidence {
    use crate::tmux::Evidence;
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the start markers this module WRITES are also read here, as the oldest universal record of a pane becoming its tool"
    )]
    let listing = std::fs::read_dir(dir);
    let listing = match listing {
        Ok(listing) => listing,
        // A session directory that is not there has no markers and no damage.
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Evidence::Silent,
        Err(_) => return Evidence::Unreadable,
    };
    let mut folded = Evidence::Silent;
    for entry in listing {
        // An entry this enumeration could not read might BE a marker, so it is
        // damage rather than one fewer file.
        let Ok(entry) = entry else {
            return Evidence::Unreadable;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !(name.starts_with("launch.") && name.ends_with(".started")) {
            continue;
        }
        // `DirEntry::metadata` does not traverse a link, so a marker replaced
        // by one is classified rather than followed.
        let Ok(meta) = entry.metadata() else {
            return Evidence::Unreadable;
        };
        if !meta.is_file() {
            return Evidence::Unreadable;
        }
        folded = folded.and(Evidence::at_mtime(meta.modified()));
        if folded == Evidence::Unreadable {
            return folded;
        }
    }
    folded
}

/// The optional first user message a spawn recorded for this seat.
#[must_use]
pub fn prompt_file(dir: &Path, slot: &str) -> PathBuf {
    dir.join(format!("launch.{}.prompt", launch::safe_slot(slot)))
}

/// `_run <session-dir> <slot>` — build this seat's command and become it.
///
/// # Errors
///
/// Propagates a write failure on the caller's streams.
pub fn run(
    dir: &Path,
    slot: &str,
    print: bool,
    command_snapshot: Option<&str>,
    picked: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let mut claim = None;
    let lock = (!print).then_some(&mut claim);
    let (mut plan, mut choice, mut texts, setup) =
        match build_with_snapshot(dir, slot, command_snapshot, picked, lock) {
            Ok(built) => built,
            Err(why) => {
                writeln!(err, "ae: {why}")?;
                err.flush()?;
                return Ok(EXIT_FAILED);
            }
        };
    if print {
        writeln!(out, "{}", plan.render())?;
        out.flush()?;
        return Ok(0);
    }
    // The pointer in a worker's context must resolve BEFORE the tool starts: a
    // target that cannot be made true refuses the start, nothing else written.
    if let Some(reference) = &plan.reference
        && let Err(why) =
            crate::render::ensure_spawn_reference(dir, &reference.config_files, || {
                crate::rename::manifest_over(dir, &reference.session, &reference.config_files)
            })
    {
        writeln!(err, "ae: seat {slot}: {why} — refusing to start")?;
        err.flush()?;
        return Ok(EXIT_FAILED);
    }
    if let Some(value) = plan.config_home_row.as_deref()
        && let Err(why) =
            crate::meta::record_config_home(dir, slot, value, plan.config_home_base_row.as_deref())
    {
        writeln!(
            err,
            "ae: could not record config_home.{slot} before launch ({}) — refusing to start",
            why.cause()
        )?;
        err.flush()?;
        return Ok(EXIT_FAILED);
    }
    withheld_notice(slot, &plan, err)?;
    for notice in plan.config_home_notice.iter().chain(plan.start_notices()) {
        writeln!(err, "{notice}")?;
        err.flush()?;
    }
    // BEFORE the exec, because after it there is no "after" — and REFUSING when
    // it cannot be written.
    let marker = started_marker(dir, slot);
    if plan.mode == Mode::Create {
        if let Err(why) = publish_marker(&marker) {
            writeln!(
                err,
                "ae: could not record the start marker {} ({why}) — refusing to launch, because a re-run of this pane would create a second conversation",
                marker.display()
            )?;
            err.flush()?;
            return Ok(EXIT_FAILED);
        }
    } else if plan.fresh.is_none() {
        // Said on every exact resume (a fallback says what it started instead):
        // a human who arrow-upped the pane's command gets an answer to "did
        // that just start a second conversation?", and a resumed pane says why
        // it is not empty. It survives on screen only until the tool draws over it.
        writeln!(err, "{RESUMING}")?;
        err.flush()?;
    }
    // A resume FALLBACK has just passed on the recorded conversation: ONE
    // guarded replacement records the predecessor and the fresh id, before
    // the tool opens a different conversation. A miss or a failed recording
    // is REPORTED: a seat that minted launches UNNAMED — never with an id no
    // row records — and the mint notice is replaced by that report, so stderr
    // never names an id the pane is not opening. A seat with nothing to name
    // still starts fresh, and still says so.
    let recorded = record_resume(dir, slot, &plan, err)?;
    drop(claim);
    crate::deliver::direct::settle(dir, Some(slot), &[]);
    plan.clear_queue_on_resume(dir, slot);
    if plan.fresh.is_some() && recorded.is_err() {
        // No meta row holds the fresh id, so the record names none.
        launch::PENDING.clone_into(&mut choice.0.id);
        texts.conversation = proof::Conversation::Unnamed;
    }
    let mut unnamed = false;
    if let Some(fresh) = plan.fresh.as_ref()
        && let Err(why) = recorded
    {
        if fresh.minted.is_some() {
            plan.argv = drop_recorded_mint(&plan.argv);
            unnamed = true;
        }
        writeln!(
            err,
            "ae: could not record the fresh conversation for seat {slot} ({}) — {}",
            why.cause(),
            if unnamed {
                "starting unnamed instead"
            } else {
                "starting fresh anyway"
            },
        )?;
        err.flush()?;
    }
    if !unnamed && let Some(notice) = &plan.resume_notice {
        writeln!(err, "{notice}")?;
        err.flush()?;
    }
    record_choice(dir, slot, &choice, err)?;
    record_launch(dir, slot, &plan, err)?;
    record_version(dir, slot, &texts.id, &mut plan, err)?;
    pin_queue_title(dir, &mut plan);
    let key = &choice.0.start_key;
    let expected = setup.as_ref();
    let why = exec_between_facts(dir, slot, &plan, (key, &texts), &marker, expected, err)?;
    writeln!(err, "ae: could not start {} ({why})", plan.argv[0])?;
    err.flush()?;
    Ok(EXIT_FAILED)
}

/// `run`'s exec, between a worker's two start facts: ATTEMPTED is the last thing
/// before it, and only a later observation proves the tool ran. A return is
/// the exec failing: the marker is taken back, so a seat that never started
/// does not look like one that did, and the failure is journaled.
fn exec_between_facts(
    dir: &Path,
    slot: &str,
    plan: &Plan,
    (start, texts): (&str, &proof::Start),
    marker: &Path,
    setup: Option<&Seat>,
    err: &mut impl Write,
) -> std::io::Result<std::io::Error> {
    record_start(dir, slot, plan, start, FactKind::StartAttempted, err)?;
    stamp_context(dir, slot, &plan.context_stamp, err)?;
    // A resume ignores new developer instructions (codex-cli 0.180.0), and Claude keeps its recorded
    // prompt unless the argv says `off`: an exact one keeps the row, unless an update turn is open,
    // which may have reached the conversation.
    let records = plan.tool.adapter().launch.context == ContextChannel::DeveloperInstructions
        || snapshot_setting(&plan.argv).is_some_and(|value| value != "off");
    let kept = records && plan.mode == Mode::Resume && plan.fresh.is_none();
    let launch = &plan.context_stamp.launch_id;
    if !kept {
        stamp_instructions(dir, slot, &plan.context_stamp, err)?;
    } else if crate::meta::read_bytes(dir)
        .is_ok_and(|now| crate::meta::instructions_uncertain(&now, slot, launch))
    {
        let _ = crate::meta::set_instructions(dir, slot, launch, None);
    }
    stamp_chat_style(dir, slot, &plan.context_stamp, err);
    stamp_voice(dir, slot, plan, err)?;
    let written = proof::record(dir, slot, &plan.context_stamp.launch_id, texts, err)?;
    let why = match setup.map(|seat| check_setup(dir, slot, seat)) {
        Some(Err(reason)) => std::io::Error::other(reason),
        _ => exec(plan),
    };
    proof::undo(dir, slot, written, err)?;
    if plan.mode == Mode::Create {
        let _ = std::fs::remove_file(marker);
    }
    // The exec returned: this launch handed no context to anyone.
    let _ = crate::meta::set_context(dir, slot, &plan.context_stamp.launch_id, None);
    let _ = crate::meta::set_instructions(dir, slot, &plan.context_stamp.launch_id, None);
    let _ = crate::meta::set_chat_style(dir, slot, &plan.context_stamp.launch_id, None);
    if plan.context_stamp.voice {
        let _ = crate::meta::set_voice(dir, slot, &plan.context_stamp.launch_id, false);
    }
    record_start(dir, slot, plan, start, FactKind::StartFailed, err)?;
    Ok(why)
}

/// Record what a resume FALLBACK decided; the seat's effort discard rides that
/// same replacement when there is one, else it is its own owned write. Either
/// way the discard is journaled first, and said on `err`.
fn record_resume(
    dir: &Path,
    slot: &str,
    plan: &Plan,
    err: &mut impl Write,
) -> crate::error::Result<Result<(), crate::meta::RewriteError>> {
    let mut discarded = None;
    let recorded = match (plan.fresh.as_ref(), plan.effort.as_ref()) {
        (Some(fresh), Some(step)) => {
            let (recorded, outcome) = crate::meta::record_fallback_fresh_discarding(
                dir,
                slot,
                &fresh.agent,
                fresh.tool,
                &fresh.launch_id,
                &fresh.read_id,
                fresh.minted.as_deref(),
                &step.proof(slot),
                &step.line(slot),
            );
            discarded = Some((step.why, outcome));
            recorded
        }
        (Some(fresh), None) => crate::meta::record_fallback_fresh(
            dir,
            slot,
            &fresh.agent,
            fresh.tool,
            &fresh.launch_id,
            &fresh.read_id,
            fresh.minted.as_deref(),
        ),
        (None, step) => {
            discarded = step.map(|step| {
                let outcome = crate::meta::discard_effort(dir, &step.proof(slot), &step.line(slot));
                (step.why, outcome)
            });
            Ok(())
        }
    };
    if let Some((why, outcome)) = discarded {
        writeln!(err, "{}", discard_said(slot, why, &outcome))?;
        err.flush()?;
    }
    Ok(recorded)
}

/// Journal the conversation this start chose; a failed append is said and
/// never blocks the start.
fn record_choice(
    dir: &Path,
    slot: &str,
    choice: &Choice,
    err: &mut impl Write,
) -> std::io::Result<()> {
    let Choice(record, session, agent) = choice;
    let summary = crate::conversation::said(record, agent)
        .unwrap_or_else(|| format!("{agent} start chose {}", record.id));
    let session_id = meta_session_id(dir);
    let action = crate::conversation::action(record.start);
    let reference = crate::conversation::reference(record);
    let seat = (session.as_str(), session_id.as_str(), slot, agent.as_str());
    if let Err(why) = journal_seat(dir, seat, (action, &reference), &summary) {
        writeln!(
            err,
            "ae: seat {slot}: could not journal the conversation decision ({why}) — launching anyway"
        )?;
        err.flush()?;
    }
    Ok(())
}

/// Append one watchdog row about the seat `(session, session id, slot, agent)`.
///
/// # Errors
///
/// The failed append.
fn journal_seat(
    dir: &Path,
    (session, session_id, slot, agent): (&str, &str, &str, &str),
    (action, reference): (&str, &str),
    summary: &str,
) -> std::io::Result<()> {
    let seat = crate::effort::DiscardSeat {
        session,
        session_id,
        slot,
        agent,
    };
    let now = crate::time::Timestamp::now();
    let line = crate::effort::line(now, &seat, action, reference, summary);
    crate::store::open(dir)
        .append_event(&format!("{line}\n"))
        .map_err(|why| std::io::Error::other(why.to_string()))
}

/// Journal one start fact of a worker's first start, as the watchdog, keyed by
/// `start`; nothing for any other start. A failed append is said, naming the
/// fact, and never blocks the start.
fn record_start(
    dir: &Path,
    slot: &str,
    plan: &Plan,
    start: &str,
    kind: FactKind,
    err: &mut impl Write,
) -> std::io::Result<()> {
    let Some(birth) = &plan.birth else {
        return Ok(());
    };
    let line = crate::birth::fact_line(
        crate::time::Timestamp::now(),
        crate::watchdog::WATCHDOG_ACTOR,
        &crate::birth::Seat {
            name: &birth.agent,
            slot,
            session: &birth.session_id,
            birth: &birth.launch_id,
        },
        kind,
        Some(start),
    );
    if let Err(why) = crate::store::open(dir).append_event(&line) {
        let then = match kind {
            FactKind::StartFailed => "the failed start is said below",
            FactKind::StartAttempted | FactKind::BriefFailed => "launching anyway",
        };
        writeln!(
            err,
            "ae: seat {slot}: could not journal worker-fact {} ({why}) — {then}",
            kind.word()
        )?;
        err.flush()?;
    }
    Ok(())
}

/// The meta `session_id`, or empty when the meta cannot be read.
fn meta_session_id(dir: &Path) -> String {
    let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    meta.session_id().unwrap_or_default().to_owned()
}

/// Create the start marker DURABLY, or say why it could not be.
///
/// # Errors
///
/// The path that could not be written and the reason, ready to print.
fn publish_marker(marker: &Path) -> Result<(), String> {
    let temp = PathBuf::from(format!("{}.tmp.{}", marker.display(), std::process::id()));
    let write = std::fs::File::create(&temp).and_then(|file| file.sync_all());
    if let Err(why) = write {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("{} — {why}", temp.display()));
    }
    if let Err(why) = std::fs::rename(&temp, marker) {
        let _ = std::fs::remove_file(&temp);
        return Err(why.to_string());
    }
    Ok(())
}

/// Replace this process with the planned command.
fn exec(plan: &Plan) -> std::io::Error {
    exec_with(&plan.argv, plan.clear, &plan.unset, &plan.set)
}

/// Replace this process with `argv`, its environment exactly as it is: how a
/// restarting `ae app` becomes the core the command link names.
pub(crate) fn exec_unchanged(argv: &[String]) -> std::io::Error {
    exec_with(argv, false, &[], &[])
}

/// THE exec: the one place this process replaces itself. `argv` empty is an
/// error, never a panic.
fn exec_with(
    argv: &[String],
    clear: bool,
    unset: &[String],
    set: &[(String, String)],
) -> std::io::Error {
    use std::os::unix::process::CommandExt as _;

    let Some((program, rest)) = argv.split_first() else {
        return std::io::Error::new(std::io::ErrorKind::InvalidInput, "no command to run");
    };
    #[allow(
        clippy::disallowed_types,
        reason = "the process's own exec, never a child: _run BECOMES the tool, which keeps pane_current_command reporting it, and a restarting ae app BECOMES the linked core, whose same pid keeps the shell that started it"
    )]
    let mut command = std::process::Command::new(program);
    command.args(rest);
    // `env -i` FIRST, so the ordered unsets and sets that follow it are applied
    // to the empty environment the operator asked for rather than to the pane's.
    if clear {
        command.env_clear();
    }
    for name in unset {
        command.env_remove(name);
    }
    for (name, value) in set {
        command.env(name, value);
    }
    command.exec()
}

/// Compose this seat's plan from the session's own state.
///
/// # Errors
///
/// The reason, ready to print after `ae: ` — a missing session, an unknown
/// seat, a profile this machine does not configure, or a command line the
/// direct exec cannot run.
pub fn build(dir: &Path, slot: &str) -> Result<Plan, String> {
    build_with_snapshot(dir, slot, None, false, None).map(|(plan, ..)| plan)
}

fn taken_notice(seat: &Seat, who: &str) -> String {
    let id = &seat.harness_session;
    let next = if seat.tool.names_its_conversation() {
        format!(
            "When {who} is retired or its session is ended: ae reseat {} {} --conversation {id}",
            seat.session, seat.agent
        )
    } else {
        "ae has no command to give it back to this seat".to_owned()
    };
    format!("ae: {who} records {id}; the conversation is kept. Starting fresh. {next}")
}

fn start_probe(
    dir: &Path,
    slot: &str,
    seat: &Seat,
    mode: Mode,
    store: &crate::launch_cmd::Resolved,
    claim: Option<&mut Option<std::fs::File>>,
) -> Result<(Option<Probe>, Option<String>), String> {
    let id = &seat.harness_session;
    let holder = || crate::conversation::holder(dir, slot, id);
    let mut taken = (mode == Mode::Resume).then(holder).flatten();
    if taken.is_some()
        && let Some(claim) = claim
    {
        *claim = crate::conversation::claim(dir).ok();
        taken = holder();
    }
    let probe = (mode == Mode::Resume).then(|| {
        if taken.is_some() {
            return Probe::Taken;
        }
        probe_in(seat.tool, id, store, working_dir().as_deref())
    });
    must_resume(dir, slot, seat, mode, probe)?;
    Ok((probe, taken))
}

/// Keep the launch words and worker instructions on one account snapshot.
fn start_texts(
    dir: &Path,
    slot: &str,
    seat: &Seat,
    identity: &ConfigHomeIdentity,
) -> Result<(crate::render::SeatTexts, String), String> {
    let selection = slim::start(seat, identity)?;
    let texts = seat_texts((dir, dir), slot, seat, &selection.text)?;
    Ok((texts, selection.words))
}

type BuiltStart = (Plan, Choice, proof::Start, Option<Seat>);

fn build_with_snapshot(
    dir: &Path,
    slot: &str,
    command_snapshot: Option<&str>,
    picked: bool,
    claim: Option<&mut Option<std::fs::File>>,
) -> Result<BuiltStart, String> {
    // Before the seat: an id that changes from here on differs from the one the
    // proof's writer finds, so the texts of this seat never bind to that session.
    let session_id = meta_session_id(dir);
    let (mut seat, admission, setup) = starting_seat(dir, slot, command_snapshot, picked)?;
    let mode = launch_mode(dir, slot);
    // A resumed seat honors a recorded manual model; a fresh one never does —
    // a new conversation starts from the profile, exactly as before.
    let (model_notice, refusal) = if admission.is_none() && mode == Mode::Resume {
        apply_observed_model(dir, slot, &mut seat)
    } else {
        (None, None)
    };
    let (current, identity) = launch_store(slot, &seat)?;
    let manual = admission.is_some() || mode == Mode::Resume || command_snapshot.is_none();
    check_pick(&seat, picked.then_some(&identity), manual)?;
    let (texts, slim_words) = start_texts(dir, slot, &seat, &identity)?;
    let spend = texts.spend_digest();
    let charter = seat_charter(dir, slot, texts.instructions.as_deref());
    let ctx = texts.context;
    let rendered = instructions_fingerprint(&ctx);
    let reference = spawn_reference(dir, slot, &seat);
    // ONE probe: the compose, the effort decision and the journaled choice
    // must agree on whether the recorded conversation is the one this launch keeps.
    let (probe, taken) = start_probe(dir, slot, &seat, mode, &identity.effective, claim)?;
    let exact = matches!(probe, Some(Probe::Found | Probe::Unprobed));
    let variant_notice = variant_notice_for(slot, &seat, exact);
    let (config_home_notice, effort, effort_notice) = if admission.is_some() {
        (None, None, None)
    } else {
        let home = config_home_notice(slot, &seat, mode, &identity);
        let (effort, notice) = effort_on_resume(dir, slot, &mut seat, exact)?;
        (home, effort, notice)
    };
    let launch = launch_baseline(&seat);
    let proof = context_proof(dir, slot, seat.tool, exact);
    let handed = hands_context(seat.tool, exact).then_some(rendered);
    let (ctx, rules, rules_notice) = owner_rules_context(dir, slot, proof, ctx);
    let ctx = told_context(dir, slot, &seat, probe, taken.as_deref(), ctx);
    // What this start hands the seat, read from the very text that goes out.
    let chat_style = handed.is_some() && ctx.contains(crate::tracked::CHAT_REPLY_STYLE);
    slim::apply(&mut seat, &slim_words);
    apply_tier(&mut seat);
    let composed = compose(dir, slot, &seat, &ctx, mode, exact)?;
    let choice = choice(&seat, slot, probe, composed.fresh.as_ref());
    let start = instructions_start(
        &seat,
        session_id,
        &identity.recorded,
        (&choice.0.id, probe),
        (handed.clone(), spend),
    );
    let resume_notice = taken
        .map(|who| taken_notice(&seat, &who))
        .or_else(|| crate::conversation::notice(slot, &choice.0, seat.tool.as_str()));
    let words = crate::words::split_words(&composed.cmd, &env_lookup)?;
    let (mut prefix, mut argv) = peel_env(words)?;
    let mut nested = nested_env_prefix(&argv);
    let (client, outer) = match &mut nested {
        Some((inner, _)) => (inner, Some(&prefix)),
        None => (&mut prefix, None),
    };
    if let Some(admitted) = admission {
        admitted.apply(client, outer)?;
    } else {
        reconcile_config_home(client, seat.tool, &current, &identity, picked);
    }
    if exact && let Some(question) = seat.tool.resume_question() {
        client.apply_default(question.age_default, outer);
    }
    if let Some((inner, binary_at)) = nested {
        rebuild_nested_env(&mut argv, inner, binary_at);
    }
    let (voice, voice_added) = voice_layer(dir, slot, seat.tool, &mut argv);
    let plan = Plan {
        mode,
        tool: seat.tool,
        clear: prefix.clear,
        unset: prefix.unset,
        set: prefix.assign,
        argv,
        config_home_row: identity.new_row,
        config_home_base_row: identity.new_base_row,
        config_home_notice,
        model_notice,
        resume_notice,
        fresh: composed.fresh,
        resume_dir: resume_dir(mode, exact, &seat.work_dir),
        effort,
        effort_notice,
        variant_notice,
        launch,
        refusal,
        reference,
        birth: BirthStart::of(&seat, slot, mode, meta_session_id(dir)),
        context_stamp: ContextStart {
            launch_id: seat.launch_id.clone(),
            proof,
            charter,
            voice,
            voice_added,
            rules,
            rules_notice,
            instructions: handed,
            chat_style,
        },
    };
    Ok((plan, choice, start, setup))
}

/// Whether this launch resumes a seat that started before.
fn launch_mode(dir: &Path, slot: &str) -> Mode {
    if crate::lifecycle::path_exists(&started_marker(dir, slot)) {
        Mode::Resume
    } else {
        Mode::Create
    }
}

/// What the start of `seat` proves: the conversation `id` its argv names, as
/// `probe` found it, and the texts on that argv.
fn instructions_start(
    seat: &Seat,
    session_id: String,
    store: &crate::meta::RecordedConfigHome,
    (id, probe): (&str, Option<Probe>),
    (render, spend): (Option<String>, Option<String>),
) -> proof::Start {
    proof::Start {
        tool: seat.tool,
        session: seat.session.clone(),
        agent: seat.agent.clone(),
        session_id,
        store: crate::policy::files::store_of(store),
        id: id.to_owned(),
        conversation: match probe {
            Some(Probe::Found)
                if seat.slim.is_some()
                    && seat.tool.adapter().launch.slim == crate::tool::SlimSpec::Claude =>
            {
                proof::Conversation::Replaced
            }
            Some(Probe::Found) => proof::Conversation::Found,
            Some(Probe::Unprobed) => proof::Conversation::Unnamed,
            _ => proof::Conversation::Fresh,
        },
        handed: crate::policy::Handed { render, spend },
    }
}

/// The directory an exact resume passes as `-C` beside the busy-steer pins:
/// the work directory ae recorded for the seat. `None` for a fresh start and
/// for a resume fallback, which open a new conversation where they launch.
fn resume_dir(mode: Mode, exact: bool, work_dir: &str) -> Option<String> {
    (mode == Mode::Resume && exact).then(|| work_dir.to_owned())
}

/// Put the seat's recorded tier on its command as the tool's
/// [`ToolKind::tier_argv`] words, LAST: for codex the `-c service_tier=` pair
/// then beats both codex's own config and a pair the profile carries (codex
/// takes the last `-c` of a key). The words join the command before
/// [`compose`], whose codex resume form moves every `-c` pair behind
/// `resume <id>`, the one position a resumed codex honors. A tool without a
/// row gets nothing: the tier row stays dormant until the seat runs a tool
/// that has one.
fn apply_tier(seat: &mut Seat) {
    let Some(words) = seat.tier.and_then(|tier| seat.tool.tier_argv(tier)) else {
        return;
    };
    let text = format!("{} {words}", seat.command.as_str());
    seat.command = seat.command.with_text(text);
}

/// What one start of a seat did about the relay context turn, and which launch
/// it is: the guard for the `context.<slot>` write and its rollback.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ContextStart {
    /// `launch_id.<slot>` this start carries; empty guards nothing and writes
    /// nothing.
    launch_id: String,
    proof: ContextProof,
    /// The charter version the context of this start teaches, for the
    /// orchestrator seat's main slot only: recorded beside the stamp.
    charter: Option<u32>,
    /// This start is the orchestrator seat's main slot, so it records or drops
    /// the `voice.<slot>` proof ([`stamp_voice`]).
    voice: bool,
    /// ae itself appended its voice settings pair to this start's argv: the
    /// provenance the proof needs beside the argv check, because a command
    /// that already passes the same bytes made ae add nothing.
    voice_added: bool,
    /// What the owner rules file held when this start read it, for the
    /// orchestrator seat's main slot on a start that sends the context turn:
    /// the fingerprint recorded as `rules.<slot>` ([`crate::owner_rules`]).
    /// `None` for every other start, which hands no rules and records none.
    rules: Option<String>,
    /// The one line this start says when it refused the owner rules file.
    rules_notice: Option<String>,
    /// The fingerprint of the context this start renders for its seat
    /// ([`instructions_fingerprint`] of [`crate::render::seat_context_parts`],
    /// before owner rules and conversation notices), when the start hands that
    /// context to the seat ([`hands_context`]): recorded as
    /// `instructions.<slot>`. `None` for a start that hands none, which drops
    /// the row.
    instructions: Option<String>,
    /// The context this start hands the seat carries the chat reply style
    /// ([`crate::tracked::CHAT_REPLY_STYLE`]): recorded as `chat_style.<slot>`.
    chat_style: bool,
}

/// What a start of one seat proves of the relay context turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ContextProof {
    /// Not a lead-pair seat, or a tool with no context channel: no claim.
    #[default]
    Unstamped,
    /// An exact resume of a lead-pair seat carries no new context turn.
    /// The start reports this and clears the context stamp.
    Withheld,
    /// The start sends the context turn; record this version.
    Stamp(u32),
}

/// The proof a start of slot `slot` gives. A stamp says the seat's running
/// conversation was handed the relay context: only a lead-pair seat whose tool
/// has a context channel, on a start that sends the turn (a fresh conversation
/// or a resume that keeps it, [`resume_keeps_context`]), earns one.
fn context_proof(dir: &Path, slot: &str, tool: ToolKind, exact: bool) -> ContextProof {
    let lead = crate::meta::read_bytes(dir)
        .is_ok_and(|bytes| crate::render::seat_role(&bytes, slot) == crate::render::SeatRole::Lead);
    if !lead || matches!(tool.adapter().launch.context, ContextChannel::None) {
        ContextProof::Unstamped
    } else if resume_keeps_context(tool, exact) {
        ContextProof::Stamp(crate::render::CONTEXT_VERSION)
    } else {
        ContextProof::Withheld
    }
}

/// Whether a start of a seat on `tool` hands the seat its rendered context:
/// the tool has a context channel and the start sends the turn (a fresh
/// conversation, or a resume that keeps it, [`resume_keeps_context`]). The
/// role-free half of [`context_proof`]: every seat's start answers it.
fn hands_context(tool: ToolKind, exact: bool) -> bool {
    !matches!(tool.adapter().launch.context, ContextChannel::None)
        && resume_keeps_context(tool, exact)
}

/// The fingerprint of one rendered seat context: the SHA-256 of its bytes, in
/// lowercase hex.
#[must_use]
pub(crate) fn instructions_fingerprint(context: &str) -> String {
    crate::install::sha256_hex(context.as_bytes())
}

/// The context a start of `slot` of the session at `dir` would render now, and
/// the winning `[prompt] instructions` text in it, from the same seat read and
/// render inputs a start takes: what [`ContextStart::instructions`]
/// fingerprints.
///
/// # Errors
///
/// The seat read's refusal, which a start of that seat refuses with too.
pub(crate) fn current_context(dir: &Path, slot: &str) -> Result<(String, Option<String>), String> {
    current_texts(dir, slot).map(|texts| (texts.context, texts.instructions))
}

/// Exercise the Claude account projection without any filesystem access.
#[doc(hidden)]
pub fn fuzz_slim_record(bytes: &[u8]) {
    slim::exercise_record(bytes);
}

/// The owner's notice for an automatic move reports only unavailable names.
pub(crate) fn missing_slim_tools(dir: &Path, slot: &str) -> Vec<String> {
    let Ok(seat) = read_seat(dir, slot, None) else {
        return Vec::new();
    };
    if seat
        .slim
        .as_ref()
        .is_none_or(|claim| claim.mcp.is_empty() && claim.skill.is_empty())
    {
        return Vec::new();
    }
    launch_store(slot, &seat)
        .and_then(|(_, identity)| slim::start(&seat, &identity))
        .map(|selection| selection.missing)
        .unwrap_or_default()
}

/// Every text a start of `slot` would hand its seat now, from one reading of
/// the config.
///
/// # Errors
///
/// As [`current_context`].
pub(crate) fn current_texts(dir: &Path, slot: &str) -> Result<crate::render::SeatTexts, String> {
    texts_as(dir, slot, None)
}

/// [`current_texts`], or with `old` what the same files gave while the session
/// had that name: its folder ended in it, and so did a managed work folder.
fn texts_as(dir: &Path, slot: &str, old: Option<&str>) -> Result<crate::render::SeatTexts, String> {
    let mut seat = read_seat(dir, slot, None)?;
    let extra = if seat.slim.is_some() {
        let (_, identity) = launch_store(slot, &seat)?;
        slim::start(&seat, &identity)?.text
    } else {
        String::new()
    };
    if let Some(old) = old {
        let new = std::mem::replace(&mut seat.session, old.to_owned());
        let meta = crate::meta::read_bytes(dir).unwrap_or_default();
        let local = matches!(crate::meta::first_value(&meta, "mode"), Some(b"local"));
        let work = Path::new(&seat.work_dir);
        if !local && work.ends_with(&new) {
            seat.work_dir = work.with_file_name(old).display().to_string();
        }
    }
    let shown = old.map_or_else(|| dir.to_owned(), |old| dir.with_file_name(old));
    seat_texts((dir, &shown), slot, &seat, &extra)
}

/// The launch of `slot` and the digests of its text under the session name
/// `old` and now, when only the name changed since that launch was handed it.
pub(crate) fn renamed_only(dir: &Path, slot: &str, old: &str) -> Option<[String; 3]> {
    let meta = crate::meta::read_bytes(dir).ok()?;
    let launch = crate::meta::sole_value(&meta, &format!("launch_id.{slot}"))?;
    let launch = std::str::from_utf8(launch).ok()?;
    let held = crate::meta::instructions_held(&meta, slot, launch)
        .filter(|_| !crate::meta::instructions_uncertain(&meta, slot, launch))?;
    let now = proven(held, old, |name| {
        let texts = texts_as(dir, slot, name).ok()?;
        Some(instructions_fingerprint(&texts.context))
    })?;
    Some([launch.to_owned(), held.to_owned(), now])
}

/// The digest of the text as `read` now, when the one under `old` is `held`.
/// The new text is read first, so a config edit between the two declines.
fn proven(held: &str, old: &str, read: impl Fn(Option<&str>) -> Option<String>) -> Option<String> {
    let now = read(None)?;
    (read(Some(old))? == held).then_some(now)
}

/// Record the text under the new name as held by `slot` where [`renamed_only`]
/// proves it. After a failed write the watchdog still owes the full update.
pub(crate) fn keep_renamed(dir: &Path, slot: &str, old: &str) {
    if let Some([launch, was, now]) = renamed_only(dir, slot, old) {
        let _ = crate::meta::rename_digest(dir, (slot, &launch), (&was, &now));
    }
}

/// [`keep_renamed`] for a stopped seat, where its exact resume hands the text
/// again. A Claude or Codex resume can keep the earlier text: their row stays
/// until a start records what it hands, so the watchdog still tells them.
pub(crate) fn keep_renamed_stopped(dir: &Path, slot: &str, old: &str) {
    if read_seat(dir, slot, None)
        .is_ok_and(|seat| !seat.tool.proves_instructions() && hands_context(seat.tool, true))
    {
        keep_renamed(dir, slot, old);
    }
}

fn seat_texts(
    (dir, shown): (&Path, &Path),
    slot: &str,
    seat: &Seat,
    extra: &str,
) -> Result<crate::render::SeatTexts, String> {
    if seat.slim.is_some() {
        return Ok(crate::render::slim_texts(
            shown,
            &seat.session,
            slot,
            &seat.agent,
            seat.tool.adapter().launch.slim,
            &(slim::rules()? + extra),
        ));
    }
    Ok(crate::render::seat_texts(
        (dir, shown),
        &seat.session,
        &seat.work_dir,
        slot,
        &seat.config_files,
        seat.dir_source,
    ))
}

/// The charter version the winning `[prompt] instructions` text
/// `instructions` teaches, the very text this launch rendered into its
/// context, for the main slot of the proved orchestrator seat only (the
/// session records the role and its state root's seat overlay); `None` for
/// every other seat. No other context text counts: a marker in the spend
/// policy teaches nothing.
fn seat_charter(dir: &Path, slot: &str, instructions: Option<&str>) -> Option<u32> {
    seat_main(dir, slot).then(|| crate::config::charter_version(instructions.unwrap_or_default()))
}

/// Whether `slot` of the session at `dir` is the proved orchestrator seat's
/// main slot: the session records the role and its state root's seat overlay.
fn seat_main(dir: &Path, slot: &str) -> bool {
    seat_state_root(dir, slot).is_some()
}

/// The state root this start runs in when `slot` of the session at `dir` is
/// the proved orchestrator seat's main slot, else `None`: [`seat_main`]'s
/// proof, with the root it judged.
fn seat_state_root(dir: &Path, slot: &str) -> Option<PathBuf> {
    if slot != "main" {
        return None;
    }
    let root = crate::doors::state_root(crate::shape::current())?;
    crate::meta::read_bytes(dir)
        .is_ok_and(|bytes| crate::meta::is_seat(&bytes, &root))
        .then_some(root)
}

/// Append the owner's standing rules to the context of the orchestrator seat's
/// main slot, for a start that sends the context turn: the block when the
/// file holds rules, else one line that names the file. Returns the context,
/// the fingerprint the stamp records and the line a refused file is told with.
/// Every other start, and one that sends no context turn (a Muse exact resume,
/// a tool with no context channel), reads nothing and changes nothing.
fn owner_rules_context(
    dir: &Path,
    slot: &str,
    proof: ContextProof,
    ctx: String,
) -> (String, Option<String>, Option<String>) {
    let Some(root) = seat_state_root(dir, slot).filter(|_| matches!(proof, ContextProof::Stamp(_)))
    else {
        return (ctx, None, None);
    };
    let rules = crate::owner_rules::read(&root);
    let path = crate::owner_rules::path(&root);
    let ctx = format!(
        "{ctx}\n\n{}",
        crate::owner_rules::context_text(&path, &rules)
    );
    let notice = crate::owner_rules::refusal_notice(&path, &rules);
    (ctx, Some(rules.fingerprint()), notice)
}

/// The one settings word ae passes the orchestrator seat's main slot on Claude
/// Code (D54 dictation): voice on, HOLD mode, and never a send on release. In
/// tap mode a stop tap submits a transcript of three or more words, and Claude
/// reads the user file of `$HOME/.claude` as project settings when the seat
/// runs in `$HOME`, so only the CLI layer, which outranks every file but a
/// managed one, says what the seat does.
pub(crate) const VOICE_SETTINGS: &str =
    r#"{"voice":{"enabled":true,"mode":"hold","autoSubmit":false}}"#;

/// Claude Code's flag for a settings layer given on the command line.
const SETTINGS_FLAG: &str = "--settings";

/// Whether `word` is a `--settings` flag, alone or with its value attached.
fn settings_flag(word: &str) -> bool {
    word == SETTINGS_FLAG
        || word
            .strip_prefix(SETTINGS_FLAG)
            .is_some_and(|rest| rest.starts_with('='))
}

/// Append ae's voice settings to the seat's `argv` when `wanted`, unless the
/// command already passes a `--settings` of its own: two CLI layers would
/// compete, so ae adds none and leaves the user's settings as they are. The
/// end of the argv, not the word after the binary, because a launcher command
/// (`npx claude`) puts the tool after its own first word.
/// Whether this start is the orchestrator seat's main slot, and whether ae
/// appended its voice settings to the start's `argv` (a tool that dictates).
fn voice_layer(dir: &Path, slot: &str, tool: ToolKind, argv: &mut Vec<String>) -> (bool, bool) {
    let voice = seat_main(dir, slot);
    (voice, add_voice_settings(argv, voice && tool.dictates()))
}

/// Whether ae appended the pair.
fn add_voice_settings(argv: &mut Vec<String>, wanted: bool) -> bool {
    if !wanted || argv.iter().any(|word| settings_flag(word)) {
        return false;
    }
    argv.push(SETTINGS_FLAG.to_owned());
    argv.push(VOICE_SETTINGS.to_owned());
    true
}

/// Whether the argv a start executes carries ae's voice settings and no other
/// settings layer: exactly one `--settings`, followed by ae's word.
fn voice_settings_held(argv: &[String]) -> bool {
    let mut flags = argv
        .iter()
        .enumerate()
        .filter(|(_, word)| settings_flag(word));
    match (flags.next(), flags.next()) {
        (Some((at, _)), None) => argv.get(at + 1).is_some_and(|word| word == VOICE_SETTINGS),
        _ => false,
    }
}

/// Record the orchestrator main slot's voice proof for the argv this start
/// executes, just before the exec: `voice.<slot>` names this launch only when
/// that argv holds ae's voice settings, and an earlier launch's row goes.
/// Every other seat writes nothing. A miss is said and the start goes on: the
/// mic then refuses until a later start records the row.
fn stamp_voice(dir: &Path, slot: &str, plan: &Plan, err: &mut impl Write) -> std::io::Result<()> {
    let start = &plan.context_stamp;
    if !start.voice || start.launch_id.is_empty() {
        return Ok(());
    }
    let proved = plan.tool.dictates() && start.voice_added && voice_settings_held(&plan.argv);
    if let Err(why) = crate::meta::set_voice(dir, slot, &start.launch_id, proved) {
        writeln!(
            err,
            "ae: could not record voice.{slot} ({}) — launching anyway; the panel mic refuses until a later start records it",
            why.cause()
        )?;
    }
    Ok(())
}

/// Tell the seat when a resume keeps its conversation without a new context turn.
fn withheld_notice(slot: &str, plan: &Plan, err: &mut impl Write) -> std::io::Result<()> {
    if plan.context_stamp.proof == ContextProof::Withheld {
        writeln!(
            err,
            "ae: seat {slot}: this resume carries no new context turn"
        )?;
        err.flush()?;
    }
    Ok(())
}

/// Record what this start hands the seat, guarded by its launch id.
/// `ae list` and `ae brief` read `instructions.<slot>`. A failed write warns
/// and the seat reads as unverified until a later start records the row.
fn stamp_instructions(
    dir: &Path,
    slot: &str,
    start: &ContextStart,
    err: &mut impl Write,
) -> std::io::Result<()> {
    if start.launch_id.is_empty() {
        return Ok(());
    }
    if let Err(why) =
        crate::meta::set_instructions(dir, slot, &start.launch_id, start.instructions.as_deref())
    {
        writeln!(
            err,
            "ae: could not record instructions.{slot} ({}) — launching anyway; ae list shows this seat's instructions as unverified until a later start records them",
            why.cause()
        )?;
    }
    Ok(())
}

/// A chat ask's footer reads `chat_style.<slot>`, so the row says what THIS
/// start handed the seat: the style's fingerprint and this start, or no row.
/// Any doubt — a `ps` that cannot name this start, a row that cannot be
/// written or cleared — keeps the footer long and never stops the start, so
/// this returns nothing and its one line of warning is best-effort: a row left
/// behind names a tool this exec replaces, which no reader takes for this one.
fn stamp_chat_style(dir: &Path, slot: &str, start: &ContextStart, err: &mut impl Write) {
    if start.launch_id.is_empty() {
        return;
    }
    let row = start
        .chat_style
        .then(|| own_start(slot, &start.launch_id))
        .flatten()
        .map(|own| format!("{} {own}", crate::tracked::chat_style_fingerprint()));
    if let Err(why) = crate::meta::set_chat_style(dir, slot, &start.launch_id, row.as_deref()) {
        let _ = writeln!(
            err,
            "ae: could not record chat_style.{slot} ({}) — launching anyway; a chat ask to this seat may carry the reply style line until a later start records it",
            why.cause()
        );
    }
}

/// Record the context version this start hands the seat, or clear the row
/// when the start sends no context turn. The launch id protects a replacement
/// seat. A failed write leaves a warning and the start continues.
fn stamp_context(
    dir: &Path,
    slot: &str,
    start: &ContextStart,
    err: &mut impl Write,
) -> std::io::Result<()> {
    let version = match start.proof {
        ContextProof::Stamp(version) => Some(version),
        ContextProof::Unstamped | ContextProof::Withheld => None,
    };
    if start.launch_id.is_empty() {
        return Ok(());
    }
    let said = match crate::meta::set_context(dir, slot, &start.launch_id, version) {
        Ok(true) => {
            // The context this start hands the orchestrator seat says which
            // charter the conversation holds; a start that hands none leaves
            // the rows of an earlier launch, which the watchdog reads as old.
            if version.is_some()
                && let Some(charter) = start.charter
                && let Err(why) = crate::meta::set_charter(dir, slot, &start.launch_id, charter)
            {
                writeln!(
                    err,
                    "ae: could not record charter.{slot} ({}) — launching anyway; the watchdog may send this seat one charter update it already has",
                    why.cause()
                )?;
            }
            // The owner rules this start handed the seat, so the watchdog
            // sends an update only when the file changes after this launch.
            if version.is_some()
                && let Some(held) = &start.rules
                && let Err(why) = crate::meta::set_rules(dir, slot, &start.launch_id, held)
            {
                writeln!(
                    err,
                    "ae: could not record rules.{slot} ({}) — launching anyway; the watchdog may send this seat one rules update it already has",
                    why.cause()
                )?;
            }
            return Ok(());
        }
        // Clearing a row of a seat this launch no longer owns is nobody's news.
        Ok(false) if version.is_none() => return Ok(()),
        Ok(false) => "this launch no longer owns the seat".to_owned(),
        Err(why) => why.cause().to_string(),
    };
    let action = if version.is_some() { "record" } else { "clear" };
    writeln!(
        err,
        "ae: could not {action} context.{slot} ({said}) — launching anyway"
    )?;
    err.flush()
}

/// What this start says about a saved `OpenCode` variant that shadows the
/// profile's explicit one (#310). An exact resume keeps the stored session
/// selection, which outranks the saved preference, so only a start that is not
/// one is told.
fn variant_notice_for(slot: &str, seat: &Seat, exact: bool) -> Option<String> {
    if exact {
        return None;
    }
    crate::opencode_variant::notice(slot, &crate::opencode_variant::check(seat.command.as_str()))
}

/// This start's launch baseline; `None` for a tool whose model ae does not observe.
fn launch_baseline(seat: &Seat) -> Option<LaunchBaseline> {
    seat.tool
        .adapter()
        .model
        .observes()
        .then(|| LaunchBaseline {
            session: seat.session.clone(),
            agent: seat.agent.clone(),
            tool: seat.recorded_tool,
            launch_id: seat.launch_id.clone(),
            model: crate::launch_cmd::model_flag_value(seat.command.as_str(), seat.tool),
            effort: crate::launch_cmd::effort_flag(seat.command.as_str(), seat.tool).ok(),
        })
}

/// A worker's context holds a POINTER to the spend policy in `workspace.md`, so
/// its real start proves the target first. The one slot classification decides
/// who is a worker; a seat with no pointer in its context needs no target.
fn spawn_reference(dir: &Path, slot: &str, seat: &Seat) -> Option<SpawnReference> {
    if seat.slim.is_some() {
        return None;
    }
    let meta_bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    (crate::render::seat_role(&meta_bytes, slot) == crate::render::SeatRole::Worker
        && crate::render::spawn_instructions(&seat.config_files).is_some())
    .then(|| SpawnReference {
        session: seat.session.clone(),
        config_files: seat.config_files.clone(),
    })
}

/// `ctx` ending with the seat's loss line, when this start passed over its
/// conversation: the context it already carries, from the same table the
/// journaled choice reads. Only the orchestrator's main seat is told the fleet.
fn told_context(
    dir: &Path,
    slot: &str,
    seat: &Seat,
    probe: Option<Probe>,
    taken: Option<&str>,
    mut ctx: String,
) -> String {
    let (start, prior) = crate::conversation::chosen(probe, &seat.harness_session);
    let who = if slot == "main"
        && crate::meta::read_bytes(dir).is_ok_and(|bytes| {
            crate::meta::meta_agent_role(&bytes) == crate::meta::MetaAgentRole::Role
        }) {
        crate::conversation::Told::Orchestrator
    } else {
        crate::conversation::Told::Seat {
            session: &seat.session,
            agent: &seat.agent,
        }
    };
    // Keep the build path out of the instruction fingerprint. Even a slim
    // seat can lose its conversation and need the exact handover command.
    let head = crate::tracked::agent_command();
    if seat.slim.is_none() && head != "ae" {
        use std::fmt::Write as _;
        let _ = write!(ctx, " --- Use {head} for every ae command in this session.");
    }
    match crate::conversation::told_with(&head, start, prior, taken, who) {
        Some(line) => format!("{ctx} {line}"),
        None => ctx,
    }
}

/// What this start chose, from the ONE probe's verdict: `None` is a create.
/// The key is this process, the tool `exec` is about to become.
fn choice(seat: &Seat, slot: &str, probe: Option<Probe>, fresh: Option<&FreshRecord>) -> Choice {
    let recorded = seat.harness_session.as_str();
    let minted = fresh
        .and_then(|fresh| fresh.minted.as_deref())
        .unwrap_or_default();
    let (start, prior) = crate::conversation::chosen(probe, recorded);
    let id = if matches!(start, Start::Lost(_)) {
        minted
    } else {
        recorded
    };
    let record = crate::conversation::Record {
        start,
        start_key: format!("{slot}:{}:{}", seat.launch_id, std::process::id()),
        prior: prior.map(ToOwned::to_owned),
        id: if launch::id_probeable(id) {
            id
        } else {
            launch::PENDING
        }
        .to_owned(),
    };
    Choice(record, seat.session.clone(), seat.agent.clone())
}

/// The seat's effort record on this launch ([`crate::effort::on_resume`]),
/// READ ONLY: a replay rewrites `seat.command` here, an unresolved move
/// refuses the launch, and a discard is handed to `run` to write.
fn effort_on_resume(
    dir: &Path,
    slot: &str,
    seat: &mut Seat,
    exact: bool,
) -> Result<(Option<EffortStep>, Option<String>), String> {
    use crate::config::AutoEffort;
    use crate::effort::{Resume, State, Stored, Switch};
    let Ok(bytes) = crate::meta::read_bytes(dir) else {
        return Ok((None, None));
    };
    let stored = crate::effort::stored(&bytes, slot);
    let record = match &stored {
        Stored::Absent => return Ok((None, None)),
        Stored::Damaged(_) => None,
        Stored::Present(record) => Some(record),
    };
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let session_id = meta.session_id().unwrap_or_default().to_owned();
    let switch = match crate::config::global_auto_effort(seat.identity_global.as_deref()) {
        AutoEffort::On => Switch::On,
        AutoEffort::Off => Switch::Off,
        AutoEffort::Unusable(_) => Switch::Unusable,
    };
    let mut ledger = None;
    let mut guard = Ok(());
    if let Some(record) = record {
        ledger = crate::autotrust::ledger(crate::store::open(dir).events_source())
            .ok()
            .map(|events| {
                let session = crate::events::SessionKey::new(&seat.session, &session_id);
                crate::effort::fold(&events, session, slot, &seat.agent)
            });
        guard = effort_guard(record, seat, &meta, slot, exact);
    }
    let base = record.map_or("", |record| record.base.word());
    let low = record.map_or("", |record| record.low.word());
    let step = |episode, why| EffortStep {
        session: seat.session.clone(),
        session_id: session_id.clone(),
        agent: seat.agent.clone(),
        tool: seat.recorded_tool,
        launch_id: seat.launch_id.clone(),
        rows: crate::meta::effort_claims(&bytes, slot)
            .into_iter()
            .map(<[u8]>::to_vec)
            .collect(),
        episode,
        why,
    };
    match crate::effort::on_resume(&stored, guard, ledger.as_ref(), switch, exact) {
        Resume::None | Resume::Keep(_) => Ok((None, None)),
        Resume::Replay(level) => {
            let said = match crate::launch_cmd::replace_effort_flag(
                seat.command.as_str(),
                seat.tool,
                level,
            ) {
                Ok(text) => {
                    seat.command = seat.command.with_text(text);
                    format!(
                        "ae: seat {slot}: resuming at effort {low}, not the profile's {base} — ae lowered it on quota pressure and still owns that move; set [workspace] auto_effort = off and resume to drop it"
                    )
                }
                Err(refusal) => format!(
                    "ae: seat {slot}: effort {low} could not be replayed ({}) — resuming on the profile's {base}",
                    refusal.word()
                ),
            };
            // A replayed step back up runs the profile's own effort: nothing to say.
            Ok((None, (level.word() == low).then_some(said)))
        }
        Resume::Refuse(state) => {
            let (from, to) = if matches!(state, State::PendingUp | State::RestartUp) {
                (low, base)
            } else {
                (base, low)
            };
            Err(format!(
                "seat {slot}: an effort change is unresolved ({} {from}->{to}) — set [workspace] auto_effort = off and resume again to discard it",
                state.word()
            ))
        }
        Resume::Failed { episode } => {
            let why = record.and_then(crate::effort::Record::pending).map_or(
                Dropped::Discard(crate::effort::Discarded::Fresh),
                Dropped::Failed,
            );
            Ok((Some(step(Some(episode), why)), None))
        }
        Resume::Discard { episode, why } => Ok((Some(step(episode, Dropped::Discard(why))), None)),
    }
}

/// [`crate::effort::guard`] of `record` against `seat` as `meta` records it,
/// shared by a resume and the effort leg; `exact`: the recorded conversation runs.
pub(crate) fn effort_guard(
    record: &crate::effort::Record,
    seat: &Seat,
    meta: &crate::meta::Meta,
    slot: &str,
    exact: bool,
) -> Result<(), crate::effort::Foreign> {
    let entry = meta.roster().iter().find(|entry| entry.slot == slot);
    let model = crate::launch_cmd::model_flag_value(seat.command.as_str(), seat.tool);
    let now = crate::effort::SeatNow {
        session_id: meta.session_id().unwrap_or_default(),
        slot,
        agent: &seat.agent,
        tool: seat.tool,
        conversation: exact.then_some(seat.harness_session.as_str()),
        profile: entry
            .and_then(|entry| entry.profile.as_deref())
            .unwrap_or_default(),
        client: entry.map_or(&crate::meta::RecordedClient::Invalid, |entry| &entry.client),
        model: model.as_deref(),
        baseline: crate::launch_cmd::effort_flag(seat.command.as_str(), seat.tool).ok(),
    };
    if seat.recorded_tool == seat.tool {
        crate::effort::guard(record, &now)
    } else {
        Err(crate::effort::Foreign::Tool)
    }
}

/// The seat's effort twin in its own config pair, and whether `_run`'s store
/// probe still finds its recorded conversation.
pub(crate) fn effort_twin(
    seat: &Seat,
    entry: &crate::meta::RosterEntry,
) -> (
    Result<crate::effort::Twin, crate::effort::TwinRefusal>,
    bool,
) {
    let resumable = match &seat.config_home {
        crate::meta::RecordedConfigHome::Path(path)
        | crate::meta::RecordedConfigHome::Implicit(path) => resumable_in(
            seat.tool,
            &seat.harness_session,
            &crate::launch_cmd::Resolved::Path(path.clone()),
            Some(Path::new(&seat.work_dir)),
        ),
        _ => false,
    };
    let twin = crate::config::read_identity(
        seat.identity_global.as_deref(),
        seat.identity_local.as_deref(),
    )
    .map_or(Err(crate::effort::TwinRefusal::Unresolved), |cfg| {
        crate::effort::twin_in(
            &cfg,
            crate::doors::home().as_deref(),
            entry.profile.as_deref().unwrap_or_default(),
            &entry.client,
            seat.tool,
        )
    });
    (twin, resumable)
}

/// The one line a resume says about the effort record it tried to drop.
fn discard_said(slot: &str, why: Dropped, outcome: &crate::meta::Discard) -> String {
    use crate::meta::Discard;
    let cause = match why {
        Dropped::Discard(crate::effort::Discarded::Off) => "auto_effort = off",
        Dropped::Discard(crate::effort::Discarded::Fresh) => "a new conversation",
        // A reseat or a retire journals its own discard, never through a resume.
        Dropped::Discard(_) => "a reseat or a retire",
        Dropped::Failed(_) => "a new conversation: its authorized step down failed",
    };
    let what = match outcome {
        Discard::Done => format!("dropped ({cause})"),
        Discard::Moved => "kept — the seat changed under this resume".to_owned(),
        Discard::NotJournaled(why) => format!("kept — its discard could not be journaled ({why})"),
        Discard::NotPublished(why) => {
            format!("kept — journaled, but the meta was not rewritten ({why})")
        }
        Discard::Unsynced(why) => format!("dropped ({cause}), but not proven durable ({why})"),
    };
    format!("ae: seat {slot}: effort record {what}; resuming on the profile")
}

/// What a resume does with a seat's observed record — PURE, so `ae list` says
/// the very answer `_run` acts on.
enum ResumePair {
    /// Nothing recorded, or the profile already launches the recorded pair.
    Nothing,
    /// The record no longer applies: retired, and the notice says why.
    Retire(String),
    /// The record stands but is not applied: the clause, and the notice.
    Refused(String, String),
    /// The rewritten command, and the notice.
    Apply(String, String),
}

/// Decide a recorded manual model AND effort for a resumed seat, WHOLE: both
/// apply or neither does.
///
/// The recorded pins decide recency without timestamps:
///
/// - both pins == the profile's now: the human's choice is newer than any
///   profile edit. A replayable adapter's model value is replayed; a
///   report-only adapter's display LABEL never is — ae FOLLOWS it through the
///   operator's own `[profiles]` block ([`crate::launch_cmd::followed_pin`]).
///   The effort is rewritten in the seat's own effort setting.
/// - either pin differs (including "the profile pins no model now"): the
///   profile edit is newer. The record retires and the profile wins.
/// - no recorded model pin: ae never APPENDS a model flag; the record is kept
///   for the report, and so is it when the profile's effort setting is
///   unusable, which is judged before any edit.
fn resume_pair(slot: &str, seat: &Seat) -> ResumePair {
    use crate::meta::Rows;
    let pair = match &seat.observed {
        Rows::Absent => return ResumePair::Nothing,
        Rows::Damaged(why) => {
            return ResumePair::Refused(
                format!("the observed record is damaged ({why})"),
                format!(
                    "ae: seat {slot}: the observed model record is damaged ({why}) — ignored and kept; resuming on the profile."
                ),
            );
        }
        Rows::Valid(pair) => pair,
    };
    let observed = &pair.model;
    let shown = pair.effort.map_or_else(
        || observed.clone(),
        |(drawn, _)| format!("{observed} ({})", drawn.word()),
    );
    // TOOL PROVENANCE, before anything else. An observation says WHAT ran, never
    // which harness ran it, so a profile edited from one tool to another passes
    // every later gate holding the PREDECESSOR's model. The recorded binary
    // settles it, failing CLOSED. The VOCABULARY asks the same of the one thing
    // a rebuild cannot erase: a replaying adapter observed its own flag's
    // spelling, a report-only one a label from a CLOSED list.
    let foreign = |under: &str| {
        ResumePair::Retire(format!(
            "ae: seat {slot}: observed model {observed} was retired — it was observed under {under}, and the profile now launches {}. Resuming on the profile.",
            seat.tool.as_str()
        ))
    };
    if seat.recorded_tool != seat.tool {
        return foreign(seat.recorded_tool.as_str());
    }
    if crate::harness_state::is_claude_model_label(observed) == seat.tool.adapter().model.replays()
    {
        return foreign("another harness");
    }
    let refused = |why: String| {
        let notice = format!(
            "ae: seat {slot}: observed choice {shown} is REPORT ONLY — {why} — so ae will not apply it; resuming on the profile. Configure a profile that pins this model, or set it in the profile."
        );
        ResumePair::Refused(why, notice)
    };
    let Some(recorded_pin) = pair.model_pin.as_deref() else {
        return refused("the profile pins no model, so ae will not add one".to_owned());
    };
    let command = seat.command.as_str();
    let current = crate::launch_cmd::model_flag_value(command, seat.tool);
    let effort = match pair.effort {
        None => None,
        Some((drawn, pin)) => match crate::launch_cmd::effort_flag(command, seat.tool) {
            Ok(now) => Some((drawn, pin, now)),
            Err(refusal) => {
                return refused(format!(
                    "the profile's effort setting is unusable ({})",
                    refusal.word()
                ));
            }
        },
    };
    if current.as_deref() != Some(recorded_pin) || effort.is_some_and(|(_, pin, now)| pin != now) {
        let now = current.as_deref().unwrap_or("no model");
        return ResumePair::Retire(format!(
            "ae: seat {slot}: observed choice {shown} was retired — the profile now pins {now}, and the newer profile edit wins. Resuming on the profile."
        ));
    }
    let tool = seat.tool;
    let moves = !crate::model_drift::satisfies(recorded_pin, observed, tool.adapter().pin_match);
    let level = effort.and_then(|(drawn, _, now)| (drawn != now).then_some(drawn));
    if !moves && level.is_none() {
        return ResumePair::Nothing;
    }
    let (mut text, mut value) = (command.to_owned(), recorded_pin.to_owned());
    if moves {
        (text, value) = match with_model(seat, observed) {
            Ok(applied) => applied,
            Err(why) => return refused(why),
        };
    }
    if let Some(level) = level {
        text = match crate::launch_cmd::replace_effort_flag(&text, tool, level) {
            Ok(text) => text,
            Err(refusal) => {
                return refused(format!("effort {} ({})", level.word(), refusal.word()));
            }
        };
    }
    let effort = level.map_or_else(String::new, |level| format!(" at effort {}", level.word()));
    ResumePair::Apply(
        text,
        format!(
            "ae: seat {slot}: resuming on {value}{effort}, the observed choice {shown} (profile pins {recorded_pin}) — the manual choice is preserved."
        ),
    )
}

/// The seat's command on the observed model, and the value it now pins: a
/// replaying adapter's own id, or for a report-only one the value FOLLOWED
/// through the operator's own `[profiles]` block. `Err` is the refusal clause.
fn with_model(seat: &Seat, observed: &str) -> Result<(String, String), String> {
    let tool = seat.tool;
    let value = if tool.adapter().model.replays() {
        observed.to_owned()
    } else {
        crate::launch_cmd::followed_pin(
            seat.identity_global.as_deref(),
            seat.identity_local.as_deref(),
            tool,
            seat.command.as_str(),
            observed,
        )
        .map_err(|refusal| refusal.why(observed))?
    };
    // A replayed value must be a bare harness id: a display label must
    // never reach an argv word, whichever adapter receives it.
    if !crate::launch_cmd::is_bare_flag_value(&value) {
        return Err(crate::launch_cmd::FollowRefusal::NotAFlagValue.why(observed));
    }
    let text = crate::launch_cmd::replace_model_flag(seat.command.as_str(), tool, &value)?;
    Ok((text, value))
}

/// Honor a recorded manual model and effort on a resumed seat, or say why it
/// cannot be: [`resume_pair`] decides, this retires a stale record under the
/// seat's own launch guard and rewrites the command.
///
/// Returns the line printed before the exec, and the clause a refusal is
/// journaled with once this start runs; `None` means nothing to say.
fn apply_observed_model(
    dir: &Path,
    slot: &str,
    seat: &mut Seat,
) -> (Option<String>, Option<String>) {
    match resume_pair(slot, seat) {
        ResumePair::Nothing => (None, None),
        ResumePair::Retire(notice) => {
            // Under the tool the META records: the writer reads `agent_bin` to
            // prove the slot has not moved to another seat.
            let _ = crate::meta::rewrite_observed(
                dir,
                slot,
                &seat.agent,
                seat.recorded_tool,
                &seat.launch_id,
                |_| crate::meta::ObservedEdit::Retire {
                    drop_launched: false,
                },
            );
            (Some(notice), None)
        }
        ResumePair::Refused(why, notice) => (Some(notice), Some(why)),
        ResumePair::Apply(text, notice) => {
            seat.command = seat.command.with_text(text);
            (Some(notice), None)
        }
    }
}

/// Why this seat's observed record would NOT be applied by its next resume,
/// for `ae list` — the same decision, read only.
pub(crate) fn observed_not_applied(dir: &Path, slot: &str) -> Option<String> {
    let seat = read_seat(dir, slot, None).ok()?;
    match resume_pair(slot, &seat) {
        ResumePair::Refused(why, _) => Some(why),
        _ => None,
    }
}

/// Why an AUTOMATIC move must not replace this seat's observed choice (#269):
/// the resume's own judgement of the record, typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ObservedHold {
    /// The next resume would apply it: the choice as the notice shows it.
    Standing { shown: String },
    /// The record stands, but the resume would not apply it, and why.
    ReportOnly { shown: String, why: String },
    /// The rows are damaged: uncertainty, never a choice ae claims to know.
    Damaged(&'static str),
    /// Rows exist, but the seat could not be read to judge them.
    Unjudged(String),
}

/// The hold [`resume_pair`] implies for `seat`; `None` when nothing stands, the
/// profile already launches it, or a profile edit or another tool retired it.
pub(crate) fn observed_hold(slot: &str, seat: &Seat) -> Option<ObservedHold> {
    let crate::meta::Rows::Valid(pair) = &seat.observed else {
        return match seat.observed {
            crate::meta::Rows::Damaged(why) => Some(ObservedHold::Damaged(why)),
            _ => None,
        };
    };
    let shown = pair.effort.map_or_else(
        || pair.model.clone(),
        |(drawn, _)| format!("{} ({})", pair.model, drawn.word()),
    );
    match resume_pair(slot, seat) {
        ResumePair::Nothing | ResumePair::Retire(_) => None,
        ResumePair::Refused(why, _) => Some(ObservedHold::ReportOnly { shown, why }),
        ResumePair::Apply(..) => Some(ObservedHold::Standing { shown }),
    }
}

/// [`observed_hold`] over the records in `dir`. A seat with no observed rows is
/// never resolved, so the common case reads no config.
pub(crate) fn observed_standing(dir: &Path, slot: &str) -> Option<ObservedHold> {
    let bytes = crate::meta::read_bytes(dir).unwrap_or_default();
    if crate::meta::observed_pair(&bytes, slot) == crate::meta::Rows::Absent {
        return None;
    }
    match read_seat(dir, slot, None) {
        Ok(seat) => observed_hold(slot, &seat),
        Err(why) => Some(ObservedHold::Unjudged(why)),
    }
}

/// The launch baseline this start publishes, and who it is guarded by.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LaunchBaseline {
    session: String,
    agent: String,
    tool: ToolKind,
    launch_id: String,
    model: Option<String>,
    effort: Option<crate::effort::Level>,
}

/// The journal action of a start that resumed WITHOUT the observed record.
pub const FOLLOW_REFUSED: &str = "model-follow-refused";
/// The journal action of a start whose launch baseline could not be written.
pub const BASELINE_FAILED: &str = "launch-baseline-failed";

/// Publish this start's launch baseline and journal a refused record, both
/// keyed by the start, BEFORE the exec — and never in its way: a write that
/// fails is said and journaled, and the seat launches anyway.
fn record_launch(dir: &Path, slot: &str, plan: &Plan, err: &mut impl Write) -> std::io::Result<()> {
    let Some(base) = &plan.launch else {
        return Ok(());
    };
    // `_run` execs in place, so this pid IS the tool's.
    let start = format!("{slot}:{}:{}", base.launch_id, std::process::id());
    let written =
        crate::meta::rewrite_observed(dir, slot, &base.agent, base.tool, &base.launch_id, |_| {
            crate::meta::ObservedEdit::Launch(crate::meta::Launched {
                start: start.clone(),
                model: base.model.clone(),
                effort: base.effort,
            })
        });
    let session_id = meta_session_id(dir);
    let seat = crate::effort::DiscardSeat {
        session: &base.session,
        session_id: &session_id,
        slot,
        agent: &base.agent,
    };
    let now = crate::time::Timestamp::now();
    let mut lines = Vec::new();
    if let Err(why) = written {
        let why = why.cause().to_string();
        writeln!(
            err,
            "ae: seat {slot}: could not record this start's launch baseline ({why}) — launching anyway"
        )?;
        err.flush()?;
        lines.push(crate::effort::line(
            now,
            &seat,
            BASELINE_FAILED,
            &start,
            &why,
        ));
    }
    if let Some(why) = &plan.refusal {
        lines.push(crate::effort::line(now, &seat, FOLLOW_REFUSED, &start, why));
    }
    for line in lines {
        let _ = crate::store::open(dir).append_event(&format!("{line}\n"));
    }
    Ok(())
}

/// What this start learned of its harness's release, as the row records it.
/// Only a program whose binary ae classifies as a harness is asked, with the
/// one fixed argument `--version`, at argv word `at`, and only the `set` and
/// `more` assignments reach it; a wrapper such as `cc` or `codex-work` is
/// never run and never believed. Every failure is a reason, never a guess.
/// NAMED RESIDUAL: the profile's `env -i` (`plan.clear`) and `env -u`
/// (`plan.unset`) are not applied to the question, so the answer is the
/// binary's own in ae's environment plus the assignments, not the start's one.
fn measure_version(plan: &Plan, at: usize, more: &[(String, String)]) -> crate::toolversion::Seen {
    use crate::toolversion::{Seen, Why};
    use crate::transport::VersionRun;

    if !plan.tool.is_known() {
        return Seen::Unknown(Why::Unclassified);
    }
    let Some(program) = plan.argv.get(at) else {
        return Seen::Unknown(Why::Failed);
    };
    let envs: Vec<(&str, &str)> = plan
        .set
        .iter()
        .chain(more)
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    match crate::transport::run_tool_version(program, &envs) {
        VersionRun::Answer(bytes) => {
            crate::toolversion::parse_answer(&bytes).map_or_else(Seen::Unknown, Seen::Release)
        }
        VersionRun::Absent => Seen::Unknown(Why::Absent),
        VersionRun::TimedOut => Seen::Unknown(Why::Timeout),
        VersionRun::Failed => Seen::Unknown(Why::Failed),
        VersionRun::Over => Seen::Unknown(Why::Oversize),
    }
}

/// The release of the client that `plan` starts. Behind a profile's own `env` the client is not the
/// first word: it is asked there, with the assignments of that `env`. The question cannot run under
/// its `-i` or `-u`, so then no answer of it names the release.
fn client_release(plan: &Plan) -> crate::toolversion::Seen {
    match nested_env_prefix(&plan.argv) {
        Some((inner, _)) if inner.clear || !inner.unset.is_empty() => {
            crate::toolversion::Seen::Unknown(crate::toolversion::Why::Failed)
        }
        Some((inner, at)) => measure_version(plan, at, &inner.assign),
        None => measure_version(plan, 0, &[]),
    }
}

/// Measure this start's harness and publish `version.<slot>` BEFORE the exec,
/// under `[workspace] version_probe = on` of the global config, and never in
/// the start's way: a write that fails is said and the seat launches anyway.
/// With the key absent or anything but `on`, nothing is run, and a row an
/// earlier start wrote (the probe was on then) is taken back, because it no
/// longer describes this start.
///
/// The orchestrator's main codex seat always asks, whatever the key says: its
/// busy steer needs the release ([`steer`]). The same rewrite records whether
/// both steer pins go into this start's argv, and only a record the guard
/// wrote puts them there.
///
/// An exact Claude resume of conversation `id` may need the release too ([`renew_prompt`]).
fn record_version(
    dir: &Path,
    slot: &str,
    id: &str,
    plan: &mut Plan,
    err: &mut impl Write,
) -> std::io::Result<()> {
    // The global config the watchdog reads: the state root's, or with no root
    // to name, the one two levels above the session directory.
    let global = crate::doors::state_root(crate::shape::current())
        .or_else(|| dir.parent().and_then(Path::parent).map(Path::to_path_buf))
        .map(|root| crate::doors::config_file(crate::shape::current(), &root));
    let probe = crate::config::global_version_probe(global.as_deref());
    let meta = crate::meta::read_bytes(dir).ok();
    let steers = meta
        .as_deref()
        .is_some_and(|bytes| steer::applies(bytes, slot, plan.tool));
    // The version transport cannot unset inherited values. Do not start a
    // composed probe under an account or effort the real child must clear.
    let restricted = !plan.unset.is_empty()
        && meta
            .as_deref()
            .is_some_and(|bytes| !matches!(crate::meta::raw_composed_seat(bytes, slot), Ok(None)));
    // One read and one scan of the global config answer both switches.
    let carrier = plan.tool == ToolKind::carrier();
    let switches = global
        .as_deref()
        .filter(|_| carrier)
        .and_then(|path| crate::features::load(path).ok())
        .unwrap_or_default();
    let direct = carrier
        && switches.value(crate::features::Feature::Direct).0
        && meta
            .as_deref()
            .is_some_and(|bytes| matches!(crate::meta::raw_composed_seat(bytes, slot), Ok(None)));
    let hooked = carrier && switches.value(crate::features::Feature::Hookstate).0;
    let seen = (probe.asks() || steers || direct || hooked).then(|| {
        if restricted {
            crate::toolversion::Seen::Unknown(crate::toolversion::Why::Failed)
        } else {
            client_release(plan)
        }
    });
    // A mod goes after the client word, which a profile's own `env` can precede.
    let client = nested_env_prefix(&plan.argv).map_or(1, |(_, at)| at + 1);
    if direct
        && let Some(crate::toolversion::Seen::Release(release)) = &seen
        && crate::deliver::direct::supported(release)
        && let Some((plugin, folder)) =
            crate::deliver::direct::prepare(dir, slot, &plan.context_stamp.launch_id)
    {
        plan.set.push(("AE_DIRECT_DIR".to_owned(), folder));
        plan.argv
            .splice(client..client, ["--plugin-dir".to_owned(), plugin]);
    }
    if hooked
        && let Some(crate::toolversion::Seen::Release(release)) = &seen
        && crate::hookfile::supported(release)
        && let Some((plugin, folder)) =
            crate::hookfile::prepare(dir, slot, &plan.context_stamp.launch_id)
    {
        plan.set.push(("AE_HOOKSTATE_DIR".to_owned(), folder));
        plan.argv
            .splice(client..client, ["--plugin-dir".to_owned(), plugin]);
    }
    // A composed seat that was not asked above is asked for its prompt.
    renew_prompt(dir, slot, id, plan, seen.as_ref().filter(|_| !restricted));
    let seen = seen.filter(|_| probe.asks() || steers);
    if seen.is_none() {
        let stale = meta.as_deref().is_some_and(|bytes| {
            crate::meta::tool_version(bytes, slot) != crate::meta::Rows::Absent
                || crate::meta::steer_claimed(bytes, slot)
        });
        if !stale {
            return Ok(());
        }
    }
    let launch_id = plan.context_stamp.launch_id.clone();
    // The interrupt pin's proof is the probe's own: a steer that asked the
    // version alone records none.
    let start = seen
        .as_ref()
        .filter(|_| probe.asks())
        .and_then(|seen| proof_start(slot, &launch_id, plan, seen));
    let named = steers
        .then(|| steer_start(slot, &launch_id, plan))
        .flatten();
    let steer = seen
        .as_ref()
        .filter(|_| steers)
        .map(|seen| steer::decide(seen, named.clone(), &plan_layers(plan)));
    let row = steer.as_ref().map(|steer| steer.row(named.as_deref()));
    match crate::meta::set_version(dir, slot, &launch_id, seen.as_ref(), start.as_deref(), row) {
        Ok(true) if matches!(steer, Some(steer::Steer::Pinned(_))) => {
            let resume_dir = plan.resume_dir.clone();
            steer::pin(&mut plan.argv, plan.tool, resume_dir.as_deref());
        }
        Ok(_) => {}
        Err(why) => {
            writeln!(
                err,
                "ae: seat {slot}: could not record version.{slot} ({}) — launching anyway",
                why.cause()
            )?;
            err.flush()?;
        }
    }
    Ok(())
}

/// The Codex queue serves a seat only while its pane title names the recorded thread
/// ([`crate::deliver::direct`]), so a start pins that title while the queue is on. A title the
/// person set stays theirs, and the steer's pin, which holds it, is not repeated.
fn pin_queue_title(dir: &Path, plan: &mut Plan) {
    let queued = plan.tool == ToolKind::queued()
        && crate::config::global_config_of(dir)
            .is_some_and(|global| crate::features::on(&global, crate::features::Feature::Direct));
    if queued && !plan_layers(plan).titled() {
        steer::pin_title(&mut plan.argv, plan.tool);
    }
}

/// Claude sends the system prompt of a conversation's first request again on each resume, whatever
/// the argv appends. This option set to `off` renders the prompt of the start.
const SNAPSHOT_FLAG: &str = "--system-prompt-snapshot";
/// The release that added the option and that record (Claude Code CHANGELOG, 2.1.267).
const SNAPSHOT_SINCE: [u32; 4] = [2, 1, 267, 0];

/// The value of [`SNAPSHOT_FLAG`] on `argv`, where the last one counts.
fn snapshot_setting(argv: &[String]) -> Option<&str> {
    argv.iter()
        .enumerate()
        .rev()
        .find_map(|(at, word)| match word.strip_prefix(SNAPSHOT_FLAG)? {
            "" => Some(argv.get(at + 1).map_or("", String::as_str)),
            rest => rest.strip_prefix('='),
        })
}

/// Give an exact Claude resume the prompt of this start, when its conversation
/// may hold another one and the argv does not decide it. A release that ae
/// cannot name drops the row, so the resume turn carries the text.
fn renew_prompt(
    dir: &Path,
    slot: &str,
    id: &str,
    plan: &mut Plan,
    asked: Option<&crate::toolversion::Seen>,
) {
    use crate::policy::files::{OnDisk, read_proof};
    use crate::toolversion::Seen;

    let Some(render) = plan.context_stamp.instructions.as_deref() else {
        return;
    };
    let launch = &plan.context_stamp.launch_id;
    // Only a tool that takes its context as an appended system prompt records it.
    let ContextChannel::SystemPromptFlag(flag) = plan.tool.adapter().launch.context else {
        return;
    };
    if plan.resume_dir.is_none()
        || snapshot_setting(&plan.argv).is_some()
        || matches!(read_proof(dir, slot), OnDisk::Proof(proof) if proof.only(launch, id, render))
    {
        return;
    }
    let seen = asked.cloned().unwrap_or_else(|| client_release(plan));
    match seen {
        Seen::Release(word) if crate::toolversion::release_parts(&word) < SNAPSHOT_SINCE => {}
        Seen::Release(_) => {
            let prompt = plan.argv.iter().position(|w| w == flag);
            let at = prompt.unwrap_or(plan.argv.len());
            plan.argv
                .splice(at..at, [SNAPSHOT_FLAG.to_owned(), "off".to_owned()]);
        }
        Seen::Unknown(_) => plan.context_stamp.instructions = None,
    }
}

/// The layers a codex start reads its config from: its argv, the environment
/// the exec gets (`_run`'s own, then the profile's `env -i`, `env -u` and
/// assignments), the pane's working directory, and on an exact resume the
/// work directory ae recorded for the seat, where `-C` makes codex reload them.
fn plan_layers(plan: &Plan) -> steer::Layers<'_> {
    steer::Layers {
        argv: &plan.argv,
        env: Box::new(move |name: &str| {
            plan.set
                .iter()
                .rev()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
                .or_else(|| {
                    (!plan.clear && !plan.unset.iter().any(|unset| unset == name))
                        .then(|| env_lookup(name))
                        .flatten()
                })
        }),
        cwd: working_dir(),
        resume_dir: plan.resume_dir.clone(),
    }
}

/// The start a busy steer binds its pins to, as `steer_start.<slot>` records
/// it after the release: `None` when the launch id is empty, the version
/// question did not run in the exec's environment ([`exact_question`]), or
/// `ps` could not say.
fn steer_start(slot: &str, launch_id: &str, plan: &Plan) -> Option<String> {
    if launch_id.is_empty() || !exact_question(plan, env_lookup("AE_VERSION").is_some()) {
        return None;
    }
    own_start(slot, launch_id)
}

/// Whether the version question ran in the exec's own environment: no
/// `env -i`, no `env -u`, and no `AE_VERSION`, which the question never gets
/// (`transport::command_for` removes it) while the exec keeps an inherited
/// (`inherited`, present even when empty or not UTF-8) or a profile-set value.
fn exact_question(plan: &Plan, inherited: bool) -> bool {
    !plan.clear
        && plan.unset.is_empty()
        && !inherited
        && !plan.set.iter().any(|(name, _)| name == "AE_VERSION")
}

/// The start a measured release is proof for, as `version_start.<slot>`
/// records it: `<slot>:<launch_id>:<pid>:<identity>`, where `_run`'s own pid
/// and `ps` start identity ARE the tool's, because it execs in place and an
/// exec keeps both. `None`, so the release proves nothing, for a harness whose
/// frames no release gates (`harness_state::reads_release`: codex alone, so no
/// other seat pays a `ps`), when the owner's argv does not bind codex's interrupt
/// key itself (`harness_state::codex_interrupt_bound`), when nothing was
/// released, the launch id is empty,
/// the question did not run in the exec's environment ([`exact_question`]), or
/// `ps` could not say.
fn proof_start(
    slot: &str,
    launch_id: &str,
    plan: &Plan,
    seen: &crate::toolversion::Seen,
) -> Option<String> {
    if !crate::harness_state::reads_release(plan.tool)
        || !crate::harness_state::codex_interrupt_bound(&plan.argv)
        || !exact_question(plan, env_lookup("AE_VERSION").is_some())
        || launch_id.is_empty()
        || !matches!(seen, crate::toolversion::Seen::Release(_))
    {
        return None;
    }
    own_start(slot, launch_id)
}

/// This start as `<slot>:<launch_id>:<pid>:<identity>`: `_run`'s own pid and
/// `ps` start identity, which ARE the tool's because it execs in place.
/// `None` when `ps` could not say.
fn own_start(slot: &str, launch_id: &str) -> Option<String> {
    let pid = std::process::id();
    let identity = match crate::transport::run_ps_observed(&crate::procs::PsArgv::lstart_of(pid)) {
        Some((true, printed)) => crate::procs::start_identity(&printed)?,
        _ => return None,
    };
    Some(format!("{slot}:{launch_id}:{pid}:{identity}"))
}

struct ConfigHomeIdentity {
    current: crate::launch_cmd::Resolved,
    recorded: crate::meta::RecordedConfigHome,
    effective: crate::launch_cmd::Resolved,
    current_base: crate::launch_cmd::Resolved,
    recorded_base: crate::meta::RecordedConfigHomeBase,
    new_row: Option<String>,
    new_base_row: Option<String>,
}

type StartingSeat = (Seat, Option<composed::Admission>, Option<Seat>);

fn starting_seat(
    dir: &Path,
    slot: &str,
    snapshot: Option<&str>,
    picked: bool,
) -> Result<StartingSeat, String> {
    let (seat, proof) = authorized_seat(dir, slot, snapshot)?;
    if picked && matches!(slot, "main" | "worker.0") {
        let bytes = crate::meta::read_bytes(dir)
            .map_err(|_| format!("{} account proof unreadable", seat.agent))?;
        if crate::meta::sole_value(&bytes, "setup").is_some() {
            check_setup(dir, slot, &seat)?;
            // Keep the original facts before slim and tier rewrite the command.
            return Ok((seat.clone(), proof, Some(seat)));
        }
    }
    Ok((seat, proof, None))
}

/// As at automatic selection, only HOME comes from the environment. The
/// caller and the pane can inherit different client account variables.
pub(crate) fn setup_account(
    command: &crate::config::ResolvedCommand,
    tool: ToolKind,
) -> Option<composed::Account> {
    composed::account(command, tool, &|key| {
        (key == "HOME").then(|| env_lookup(key))?
    })
}

// Check the live client resolution as well as the transported snapshot. The
// recorded canonical target alone cannot detect a symlink redirected at login.
fn check_setup(dir: &Path, slot: &str, seat: &Seat) -> Result<(), String> {
    let changed = || {
        format!(
            "{} command or account changed after setup selection",
            seat.agent
        )
    };
    let (fresh, _) = authorized_seat(dir, slot, None).map_err(|_| changed())?;
    let store = setup_account(&fresh.command, fresh.tool);
    if fresh.command.as_str() != seat.command.as_str()
        || store.as_ref().map(|account| account.row.as_str())
            != seat.config_home.record_value().as_deref()
        || store.and_then(|account| account.base) != seat.config_home_base.record_value()
    {
        return Err(changed());
    }
    Ok(())
}

fn check_pick(seat: &Seat, id: Option<&ConfigHomeIdentity>, manual: bool) -> Result<(), String> {
    use crate::launch_cmd::Resolved;
    let Some(id) = id else { return Ok(()) };
    if manual {
        return Err("invalid automatic first launch".to_owned());
    }
    if seat.tool.adapter().config_home_env.is_some() {
        if id.new_row.is_some() || !matches!(id.effective, Resolved::Path(_)) {
            return Err("missing automatic config_home proof".to_owned());
        }
        check_path(&id.effective)?;
        if let crate::meta::RecordedConfigHomeBase::Path(home) = &id.recorded_base {
            check_path(&Resolved::Path(home.clone()))?;
        }
    }
    Ok(())
}

fn check_path(path: &crate::launch_cmd::Resolved) -> Result<(), String> {
    if canonical_config_home(path)? != *path {
        return Err(format!("picked config_home changed at {path:?}"));
    }
    Ok(())
}

fn launch_store(
    slot: &str,
    seat: &Seat,
) -> Result<(crate::launch_cmd::ConfigHomeResolution, ConfigHomeIdentity), String> {
    let current = crate::launch_cmd::config_home_resolution(&seat.command, seat.tool, &env_lookup);
    let canonical_current = canonical_config_home(&current.home);
    let canonical_base = canonical_config_home(&current.base);
    let identity = config_home_identity(
        slot,
        &seat.config_home,
        &seat.config_home_base,
        current.explicit,
        canonical_current,
        canonical_base,
    )?;
    prove_implicit_store(slot, seat.tool, &identity.recorded, &identity.recorded_base)?;
    Ok((current, identity))
}

/// Before refresh stops the tool, check the store the restart will select
/// from the retained rows, even if the profile now names another home.
pub(crate) fn prove_retained_store(slot: &str, seat: &Seat) -> Result<(), String> {
    prove_implicit_store(slot, seat.tool, &seat.config_home, &seat.config_home_base)
}

/// What a resume says when the config home the profile now names is not the
/// one its retained conversation lives in.
fn config_home_notice(
    slot: &str,
    seat: &Seat,
    mode: Mode,
    identity: &ConfigHomeIdentity,
) -> Option<String> {
    (mode == Mode::Resume
        && seat.config_home != crate::meta::RecordedConfigHome::Missing
        && identity.current != identity.effective)
        .then(|| {
            format!(
                "ae: seat {slot}: config now points {} at {}; the retained conversation lives in {}, resuming there — end the session (ae end <name> --keep-history) to adopt {}",
                seat.tool.as_str(),
                identity.current.shown(),
                identity.effective.shown(),
                identity.current.shown()
            )
        })
}

fn config_home_identity(
    slot: &str,
    stored: &crate::meta::RecordedConfigHome,
    stored_base: &crate::meta::RecordedConfigHomeBase,
    current_explicit: bool,
    canonical_current: Result<crate::launch_cmd::Resolved, String>,
    canonical_base: Result<crate::launch_cmd::Resolved, String>,
) -> Result<ConfigHomeIdentity, String> {
    let was_missing = stored == &crate::meta::RecordedConfigHome::Missing;
    let current = if was_missing {
        canonical_current?
    } else {
        current_notice(canonical_current)
    };
    let recorded = match stored {
        crate::meta::RecordedConfigHome::Missing => match &current {
            crate::launch_cmd::Resolved::Path(path) if current_explicit => {
                crate::meta::RecordedConfigHome::Path(path.clone())
            }
            crate::launch_cmd::Resolved::Path(path) => {
                crate::meta::RecordedConfigHome::Implicit(path.clone())
            }
            crate::launch_cmd::Resolved::Absent => crate::meta::RecordedConfigHome::Absent,
            crate::launch_cmd::Resolved::Unknown(_) => crate::meta::RecordedConfigHome::Unknown,
        },
        crate::meta::RecordedConfigHome::Invalid => {
            return Err(format!(
                "seat '{slot}' has malformed or duplicate config_home metadata"
            ));
        }
        other => other.clone(),
    };
    let needs_base = matches!(recorded, crate::meta::RecordedConfigHome::Implicit(_));
    let current_base = if was_missing && needs_base {
        canonical_base?
    } else {
        current_notice(canonical_base)
    };
    let recorded_base = if was_missing && needs_base {
        match &current_base {
            crate::launch_cmd::Resolved::Path(path) => {
                crate::meta::RecordedConfigHomeBase::Path(path.clone())
            }
            _ => {
                return Err(format!(
                    "seat '{slot}' has no usable HOME for its implicit config home"
                ));
            }
        }
    } else {
        stored_base.clone()
    };
    let base_is_valid = matches!(
        (&recorded, &recorded_base),
        (
            crate::meta::RecordedConfigHome::Implicit(_),
            crate::meta::RecordedConfigHomeBase::Path(_)
        ) | (
            crate::meta::RecordedConfigHome::Path(_)
                | crate::meta::RecordedConfigHome::Absent
                | crate::meta::RecordedConfigHome::Unknown,
            crate::meta::RecordedConfigHomeBase::Missing
        )
    );
    if !base_is_valid {
        return Err(format!(
            "seat '{slot}' has malformed or inconsistent config_home_base metadata"
        ));
    }
    let effective = match &recorded {
        crate::meta::RecordedConfigHome::Path(path)
        | crate::meta::RecordedConfigHome::Implicit(path) => {
            crate::launch_cmd::Resolved::Path(path.clone())
        }
        crate::meta::RecordedConfigHome::Absent => crate::launch_cmd::Resolved::Absent,
        crate::meta::RecordedConfigHome::Unknown => {
            crate::launch_cmd::Resolved::Unknown("recorded as unknown".to_owned())
        }
        crate::meta::RecordedConfigHome::Missing | crate::meta::RecordedConfigHome::Invalid => {
            return Err(format!("seat '{slot}' has unusable config_home metadata"));
        }
    };
    let new_row = was_missing.then(|| recorded.record_value()).flatten();
    let new_base_row = was_missing.then(|| recorded_base.record_value()).flatten();
    Ok(ConfigHomeIdentity {
        current,
        recorded,
        effective,
        current_base,
        recorded_base,
        new_row,
        new_base_row,
    })
}

fn current_notice(
    canonical: Result<crate::launch_cmd::Resolved, String>,
) -> crate::launch_cmd::Resolved {
    canonical.unwrap_or_else(|why| {
        crate::launch_cmd::Resolved::Unknown(format!("current config unresolvable: {why}"))
    })
}

/// Prove that a retained implicit environment still selects its recorded
/// conversation store. The store path alone cannot prove this because the
/// default directory below `HOME` may be a retargeted symbolic link.
fn prove_implicit_store(
    slot: &str,
    tool: ToolKind,
    home: &crate::meta::RecordedConfigHome,
    home_base: &crate::meta::RecordedConfigHomeBase,
) -> Result<(), String> {
    let (
        crate::meta::RecordedConfigHome::Implicit(recorded),
        crate::meta::RecordedConfigHomeBase::Path(base),
    ) = (home, home_base)
    else {
        return Ok(());
    };
    let Some(default) = tool.adapter().config_home_default else {
        return Err(format!(
            "seat {slot}: {} has no implicit config-home default",
            tool.as_str()
        ));
    };
    let selected_path = base.join(default);
    let selected = canonical_config_home(&crate::launch_cmd::Resolved::Path(selected_path.clone()))
        .map_err(|why| {
            format!(
                "seat {slot}: could not resolve {} against the retained conversation store {} ({why}) — restore the link or end the session (ae end <name> --keep-history)",
                selected_path.display(),
                recorded.display()
            )
        })?;
    let crate::launch_cmd::Resolved::Path(selected) = selected else {
        return Err(format!(
            "seat {slot}: could not resolve {} against the retained conversation store {} — restore the link or end the session (ae end <name> --keep-history)",
            selected_path.display(),
            recorded.display()
        ));
    };
    if selected == *recorded {
        return Ok(());
    }
    Err(format!(
        "seat {slot}: {} now resolves to {}; the retained conversation lives in {} — restore the link or end the session (ae end <name> --keep-history)",
        selected_path.display(),
        selected.display(),
        recorded.display()
    ))
}

/// What a compose decided: the command line, what a resume FALLBACK records,
/// and what the operator is told about it.
struct Composed {
    cmd: String,
    fresh: Option<FreshRecord>,
}

/// Drop the `--session-id` pair a fallback composed, for a seat whose fresh
/// id could not be recorded: it launches unnamed rather than with an id no
/// row records. The pair is unique by construction — the composer strips the
/// session grammar before appending it — and every match is dropped, so a
/// second one could only ever make the launch more unnamed, never less.
fn drop_recorded_mint(argv: &[String]) -> Vec<String> {
    let mut dropped = Vec::with_capacity(argv.len());
    let mut skip = 0;
    for word in argv {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        if word == "--session-id" {
            skip = 1;
            continue;
        }
        dropped.push(word.clone());
    }
    dropped
}

/// The composed shell command line, in builder order — and the conversation a
/// resume FALLBACK abandons: a recorded, probeable id it starts away from.
fn compose(
    dir: &Path,
    slot: &str,
    seat: &Seat,
    ctx: &str,
    mode: Mode,
    exact: bool,
) -> Result<Composed, String> {
    if mode == Mode::Resume {
        // DECIDE, THEN INJECT.
        // A fallback names the fresh conversation it is about to open
        // when the tool takes a launch session id; the exec records the mint
        // before it becomes the tool.
        let minted = (!exact && launch::takes_launch_session_id(seat.tool))
            .then(crate::launch::generate_uuid);
        let fresh_arg = minted.as_deref().unwrap_or(crate::launch::PENDING);
        let (resume_form, fallback_form) = resume_forms(
            seat.command.as_str(),
            seat.tool,
            &seat.harness_session,
            fresh_arg,
        );
        let form = if exact { resume_form } else { fallback_form };
        let cmd = if resume_keeps_context(seat.tool, exact) {
            let injected =
                launch::inject_resume_context(&form, dir, slot, ctx, &seat.launch_id, &seat.agent);
            if let Some(why) = injected.refusal {
                return Err(format!("seat {slot}: {why}"));
            }
            injected.cmd
        } else {
            form
        };
        // The guard compares the RECORDED binary's tool, not the profile's:
        // a seat whose profile changed names a different tool than its rows,
        // and that is the writer's business, not this compose's.
        let fresh = (!exact).then(|| FreshRecord {
            agent: seat.agent.clone(),
            tool: seat.recorded_tool,
            launch_id: seat.launch_id.clone(),
            read_id: seat.harness_session.clone(),
            minted: minted.clone(),
        });
        // A resume carries no inline first message: codex's is delivered once
        // its UI returns, and no other tool has one.
        return Ok(Composed {
            cmd: launch::build_launch_command(&cmd, ""),
            fresh,
        });
    }
    let pre = launch::inject_session_id(seat.command.as_str(), &seat.harness_session);
    let prompt = read_prompt(dir, slot);
    // A recorded first message folds into the SAME turn on the UserTurn
    // channel; everywhere else it rides the second positional as before.
    let folded = prompt.is_some()
        && matches!(
            seat.tool.adapter().launch.context,
            ContextChannel::UserTurn { .. }
        );
    if folded
        && let Some(framed) = prompt.as_deref()
        && framed.contains('\0')
    {
        // A NUL cannot ride exec argv. Spawn's own briefs never carry one
        // (argv is NUL-terminated), so this is a hand-edited prompt file:
        // REFUSE, loud and before the start marker, the file kept and the
        // pane re-runnable. No paste fallback exists here — `spawn` is gone.
        return Err(format!(
            "seat {slot}: the recorded first message contains a NUL byte, which cannot ride the launch turn — refusing to launch (prompt file kept, pane re-runnable)"
        ));
    }
    let injected = if folded {
        launch::inject_ae_context_with_brief(
            &pre,
            dir,
            slot,
            ctx,
            &seat.launch_id,
            prompt.as_deref(),
        )
    } else {
        launch::inject_ae_context(&pre, dir, slot, ctx, &seat.launch_id)
    };
    if let Some(why) = injected.refusal {
        return Err(format!("seat {slot}: {why}"));
    }
    let prompt_text = if folded {
        // Folded: no second positional, or the brief ships twice.
        String::new()
    } else {
        prompt.unwrap_or_else(|| launch::initial_prompt_for(seat.tool, dir, slot))
    };
    Ok(Composed {
        cmd: launch::build_launch_command(&injected.cmd, &prompt_text),
        fresh: None,
    })
}

/// Which starts can give the seat a new context turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContextRoute {
    /// A stop and a resume keeps the conversation and hands it the context turn.
    Resume,
    /// The tool has a context channel but its exact resume carries no turn
    /// ([`resume_keeps_context`]): only a fresh conversation records a stamp.
    FreshOnly,
    /// The tool has no context channel: no restart records a stamp.
    NoChannel,
}

/// The [`ContextRoute`] of `tool` for instruction recovery and upgrade notices.
pub(crate) fn context_route(tool: ToolKind) -> ContextRoute {
    if matches!(tool.adapter().launch.context, ContextChannel::None) {
        ContextRoute::NoChannel
    } else if resume_keeps_context(tool, true) {
        ContextRoute::Resume
    } else {
        ContextRoute::FreshOnly
    }
}

/// Whether an EXACT resume may keep the inline context turn.
///
/// A `Subcommand` resume puts the recorded id behind a subcommand word — Muse's
/// `resume <uuid>` — and that subcommand parses no positional argument: an
/// appended context turn is read as one and the harness falls back to its TUI
/// parser, refusing the launch. The retained conversation already received the
/// turn when it was created, so an exact resume of a positionally-contexted
/// seat carries none. Every other exact resume keeps it, and so does every
/// fallback, which starts a FRESH conversation that needs the binding.
fn resume_keeps_context(tool: ToolKind, exact: bool) -> bool {
    if !exact {
        return true;
    }
    !matches!(
        (tool.adapter().resume.form, tool.adapter().launch.context),
        (
            ResumeForm::Subcommand { .. },
            ContextChannel::UserTurn { flag: None }
        )
    )
}

/// Should this seat be resumed with the id its meta records? Asked from the
/// pane's own working directory.
#[cfg(test)]
fn resumable(tool: ToolKind, id: &str, config_home: &crate::launch_cmd::Resolved) -> bool {
    resumable_in(tool, id, config_home, working_dir().as_deref())
}

/// [`probe_in`] as the yes/no a resume composes from: an unprobed store is
/// resumed on trust, as before.
pub(crate) fn resumable_in(
    tool: ToolKind,
    id: &str,
    config_home: &crate::launch_cmd::Resolved,
    work_dir: Option<&Path>,
) -> bool {
    matches!(
        probe_in(tool, id, config_home, work_dir),
        Probe::Found | Probe::Unprobed
    )
}

/// The ONE store probe, keyed by `work_dir`, which `ae reseat` asks with the
/// seat's RECORDED working copy before it keeps a conversation. A read error
/// is [`Probe::Unreadable`], never proof the conversation is gone.
pub(crate) fn probe_in(
    tool: ToolKind,
    id: &str,
    config_home: &crate::launch_cmd::Resolved,
    work_dir: Option<&Path>,
) -> Probe {
    if !launch::id_probeable(id) {
        return Probe::NoId;
    }
    match tool.adapter().resume.probe {
        // Claude keeps a transcript per conversation at a path derived from the
        // working directory, so the file's existence IS the answer.
        StoreProbe::ProjectTranscript => {
            let crate::launch_cmd::Resolved::Path(home) = config_home else {
                return Probe::Unprobed;
            };
            let Some(cwd) = work_dir else {
                return Probe::Unreadable;
            };
            regular_file(&claude_transcript(home, cwd, id))
        }
        // Codex records under dated directories, so the id is searched for.
        StoreProbe::DatedRollouts => {
            let crate::launch_cmd::Resolved::Path(home) = config_home else {
                return Probe::Unprobed;
            };
            scan(&home.join("sessions"), id, 4, true)
        }
        // agy keeps ONE SQLite file per conversation, named for the id, in one
        // flat directory (measured 2026-09-04) — so the file's existence is the
        // answer, with no walk and no guess.
        StoreProbe::ConversationDatabase => {
            let Some(home) = env_lookup("HOME") else {
                return Probe::Unreadable;
            };
            regular_file(
                &Path::new(&home)
                    .join(crate::session_launch::capture::AGY_CONVERSATIONS)
                    .join(format!("{id}.db")),
            )
        }
        StoreProbe::RecordedId => Probe::Unprobed,
    }
}

/// A store node proves a conversation only as a REGULAR file, links followed:
/// a directory or a dangling link at its name holds none.
fn regular_file(path: &Path) -> Probe {
    match crate::lifecycle::path_metadata(path) {
        Ok(meta) if meta.is_file() => Probe::Found,
        Ok(_) => Probe::NotFound,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Probe::NotFound,
        Err(_) => Probe::Unreadable,
    }
}

/// The ONE file in the store under `home` that holds conversation `id` of
/// `tool`, whose starts run in `work_dir`: what [`probe_in`] looks for, but with
/// every match counted.
pub(crate) fn conversation_file(
    tool: ToolKind,
    id: &str,
    home: &Path,
    work_dir: &Path,
) -> Result<PathBuf, String> {
    let mut hits = Vec::new();
    let found = match tool.adapter().resume.probe {
        StoreProbe::ProjectTranscript => {
            let path = claude_transcript(home, work_dir, id);
            let found = regular_file(&path);
            hits.push(path);
            found
        }
        StoreProbe::DatedRollouts => {
            let mut parts = std::collections::BTreeMap::new();
            let found = walk(&home.join("sessions"), id, 4, true, &mut |path| {
                if let Some(part) = crate::quota::rollout_segment(&path, id)
                    && let Some(other) = parts.insert(part.to_owned(), path)
                {
                    hits.push(other);
                    return ControlFlow::Break(());
                }
                ControlFlow::Continue(())
            });
            hits.extend(parts.pop_last().map(|(_, path)| path));
            found.continue_value().unwrap_or(Probe::Found)
        }
        StoreProbe::ConversationDatabase | StoreProbe::RecordedId => Probe::Unprobed,
    };
    match (found, hits.pop(), hits.is_empty()) {
        (Probe::Found, Some(path), true) => Ok(path),
        (Probe::Found, ..) => Err("more than one file holds its conversation".to_owned()),
        (Probe::NotFound, ..) => Err("no file holds its conversation".to_owned()),
        _ => Err("ae cannot read where its conversation is kept".to_owned()),
    }
}

/// Where Claude keeps the transcript of conversation `id` started in `work_dir`.
pub(crate) fn claude_transcript(home: &Path, work_dir: &Path, id: &str) -> PathBuf {
    home.join("projects")
        .join(crate::carry::project_key(work_dir))
        .join(format!("{id}.jsonl"))
}

/// Is there a regular `*<id>*.jsonl` file within `depth` levels of `root`? A
/// missing top `root` is an empty store; any other failed read, at any level,
/// is [`Probe::Unreadable`] unless a match turns up elsewhere.
fn scan(root: &Path, id: &str, depth: usize, top: bool) -> Probe {
    match walk(root, id, depth, top, &mut |_| ControlFlow::Break(())) {
        ControlFlow::Break(()) => Probe::Found,
        ControlFlow::Continue(probe) => probe,
    }
}

/// The walk of [`scan`], which hands each match to `on`. One that goes on past
/// a match and meets a failed read is [`Probe::Unreadable`] whatever it found,
/// because it cannot name every match.
fn walk(
    root: &Path,
    id: &str,
    depth: usize,
    top: bool,
    on: &mut dyn FnMut(PathBuf) -> ControlFlow<()>,
) -> ControlFlow<(), Probe> {
    if depth == 0 {
        return ControlFlow::Continue(Probe::NotFound);
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the resume probe reads the TOOL's own session store, which is the only evidence that a conversation exists"
    )]
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(why) if top && why.kind() == std::io::ErrorKind::NotFound => {
            return ControlFlow::Continue(Probe::NotFound);
        }
        Err(_) => return ControlFlow::Continue(Probe::Unreadable),
    };
    let mut found = Probe::NotFound;
    for entry in entries {
        let Ok(entry) = entry else {
            found = Probe::Unreadable;
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let log = Path::new(&name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("jsonl"));
        let here = if log && name.contains(id) {
            regular_file(&entry.path())
        } else {
            Probe::NotFound
        };
        if here == Probe::Found {
            on(entry.path())?;
        }
        let below = match entry.file_type() {
            Ok(kind) if kind.is_dir() => walk(&entry.path(), id, depth - 1, false, on)?,
            Ok(_) => Probe::NotFound,
            Err(_) => Probe::Unreadable,
        };
        match (here, below) {
            (Probe::Unreadable, _) | (_, Probe::Unreadable) => found = Probe::Unreadable,
            (Probe::Found, _) | (_, Probe::Found) if found == Probe::NotFound => {
                found = Probe::Found;
            }
            _ => {}
        }
    }
    ControlFlow::Continue(found)
}

/// Canonicalize a config home before it becomes or is compared with seat
/// identity.
///
/// A tool may create its account directory on first launch. In that case the
/// longest existing ancestor is canonicalized and the still-missing tail is
/// appended without following anything in that tail.
pub(crate) fn canonical_config_home(
    resolved: &crate::launch_cmd::Resolved,
) -> Result<crate::launch_cmd::Resolved, String> {
    let crate::launch_cmd::Resolved::Path(path) = resolved else {
        return Ok(resolved.clone());
    };
    let mut probe = path.as_path();
    let mut tail = Vec::new();
    loop {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: launch pins or proves the tool store's longest existing canonical ancestor before exec"
        )]
        match std::fs::canonicalize(probe) {
            Ok(mut canonical) => {
                for component in tail.iter().rev() {
                    canonical.push(component);
                }
                return Ok(crate::launch_cmd::Resolved::Path(canonical));
            }
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
            Err(why) => {
                return Err(format!(
                    "could not canonicalize config home {} ({why})",
                    path.display()
                ));
            }
        }
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: a dangling link in a future config-home tail must be refused rather than recorded lexically"
        )]
        match std::fs::symlink_metadata(probe) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!(
                    "config home {} has a symbolic link in its non-existing tail",
                    path.display()
                ));
            }
            Ok(_) => {}
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
            Err(why) => {
                return Err(format!(
                    "could not inspect config home {} ({why})",
                    path.display()
                ));
            }
        }
        match probe.components().next_back() {
            Some(std::path::Component::Normal(component)) => tail.push(component.to_os_string()),
            Some(std::path::Component::ParentDir) => {
                return Err(format!(
                    "config home {} has '..' in its non-existing tail",
                    path.display()
                ));
            }
            _ => {
                return Err(format!(
                    "config home {} has no existing ancestor",
                    path.display()
                ));
            }
        }
        let Some(parent) = probe.parent() else {
            return Err(format!(
                "config home {} has no existing ancestor",
                path.display()
            ));
        };
        probe = parent;
    }
}

/// The resume form of a profile's command, and the fresh start to use when
/// the conversation cannot be found: every fallback is Create's own composer
/// naming the fresh conversation (`fresh`: the mint, or `pending` for the
/// stripped bare command), never another seat's newest.
#[must_use]
pub fn resume_forms(cmd: &str, tool: ToolKind, session_id: &str, fresh: &str) -> (String, String) {
    let fallback = launch::inject_session_id(cmd, fresh);
    match tool.adapter().resume.form {
        ResumeForm::StrippedExact { grammar, exact } => {
            let clean = launch::strip_session_grammar(cmd, grammar);
            (format!("{clean} {exact} {session_id}"), fallback)
        }
        ResumeForm::Subcommand {
            grammar,
            command,
            after,
        } => {
            let (head, moved) = crate::launch_cmd::split_flag_pairs(cmd, after);
            let clean = launch::strip_session_grammar(&head, grammar);
            let moved = if moved.is_empty() {
                moved
            } else {
                format!(" {moved}")
            };
            (format!("{clean} {command} {session_id}{moved}"), fallback)
        }
        ResumeForm::ExactOnly { exact } => (format!("{cmd} {exact} {session_id}"), fallback),
        ResumeForm::None => (cmd.to_owned(), fallback),
    }
}

/// An `env` prefix, split into what it clears, removes and assigns.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct EnvPrefix {
    /// `env -i`: start from an empty environment.
    pub(crate) clear: bool,
    /// Names `env -u` removes.
    pub(crate) unset: Vec<String>,
    /// `NAME=value` assignments, in order.
    pub(crate) assign: Vec<(String, String)>,
}

impl EnvPrefix {
    fn effective(&self, name: &str, inherited: Option<String>) -> Option<String> {
        if let Some((_, value)) = self.assign.iter().rev().find(|(key, _)| key == name) {
            return Some(value.clone());
        }
        if self.clear || self.unset.iter().any(|key| key == name) {
            return None;
        }
        inherited
    }

    /// An explicit `env -u NAME` is a choice just like `NAME=value`, even an
    /// empty value. A blanket `env -i` only cuts off the inherited environment.
    fn apply_default(&mut self, (name, value): (&str, &str), outer: Option<&Self>) {
        let chosen = |env: &Self, inherited: bool| {
            env.assign.iter().any(|(key, _)| key == name)
                || env.unset.iter().any(|key| key == name)
                || (!env.clear && inherited)
        };
        let pane = env_lookup(name).is_some();
        let inherited = outer.map_or(pane, |env| chosen(env, pane));
        if !chosen(self, inherited) {
            self.assign.push((name.to_owned(), value.to_owned()));
        }
    }
}

/// Peel the environment prefix off a split command line.
///
/// # Errors
///
/// A command line that is nothing but an environment prefix — there is no
/// binary to exec, and guessing one is how a mis-shaped command reaches a live
/// pane.
pub(crate) fn peel_env(words: Vec<crate::words::Word>) -> Result<(EnvPrefix, Vec<String>), String> {
    let mut prefix = EnvPrefix::default();
    let mut rest = words.into_iter().peekable();
    // A shell's own prefix: assignments up to the command word, decided AS
    // WRITTEN.
    while rest.peek().is_some_and(|word| word.assignment) {
        let Some(word) = rest.next() else { break };
        let Some((name, value)) = word.value.split_once('=') else {
            break;
        };
        prefix.assign.push((name.to_owned(), value.to_owned()));
    }
    // EXACTLY ONE `env`, because `launch_binary` peels exactly one. A second is
    // a COMMAND WORD to the classifier, so a loop here would run a tool the
    // classifier had typed as something else. Widen both or neither.
    if rest.peek().is_some_and(|word| word.value == "env") {
        rest.next();
        // `env`'s own operands.
        while let Some(word) = rest.peek() {
            match word.value.as_str() {
                "-i" => {
                    prefix.clear = true;
                    // `env` consumes a shell prefix's assignments, and its `-i` discards them.
                    prefix.assign.clear();
                    rest.next();
                }
                "-u" => {
                    rest.next();
                    match rest.next() {
                        Some(name) => prefix.unset.push(name.value),
                        None => {
                            return Err("an `env -u` with no name in a launch command".to_owned());
                        }
                    }
                    prefix.assign.retain(|a| prefix.unset.last() != Some(&a.0));
                }
                // On the VALUE, because `env` reads its own argv after the
                // shell has unquoted it — and because `launch_binary` does.
                value if crate::launch_cmd::is_assignment(value) => {
                    let Some(word) = rest.next() else { break };
                    if let Some((name, value)) = word.value.split_once('=') {
                        prefix.assign.push((name.to_owned(), value.to_owned()));
                    }
                }
                _ => break,
            }
        }
    }
    let argv: Vec<String> = rest.map(|word| word.value).collect();
    if argv.is_empty() {
        return Err("a launch command with no binary to run".to_owned());
    }
    Ok((prefix, argv))
}

/// Read the original command's `env` prefix when ae's own injected prefix has
/// become the outer layer. Reconciliation must happen in the innermost layer:
/// an inner `env -i` would otherwise discard the recorded HOME override.
fn nested_env_prefix(argv: &[String]) -> Option<(EnvPrefix, usize)> {
    if argv.first().is_none_or(|word| word != "env") {
        return None;
    }
    let mut prefix = EnvPrefix::default();
    let mut index = 1;
    while let Some(word) = argv.get(index) {
        match word.as_str() {
            "-i" => {
                prefix.clear = true;
                index += 1;
            }
            "-u" => {
                let name = argv.get(index + 1)?;
                prefix.unset.push(name.clone());
                index += 2;
            }
            value if crate::launch_cmd::is_assignment(value) => {
                if let Some((name, value)) = value.split_once('=') {
                    prefix.assign.push((name.to_owned(), value.to_owned()));
                }
                index += 1;
            }
            _ => break,
        }
    }
    (index < argv.len()).then_some((prefix, index))
}

fn rebuild_nested_env(argv: &mut Vec<String>, prefix: EnvPrefix, binary_at: usize) {
    let command = argv.split_off(binary_at);
    argv.clear();
    argv.push("env".to_owned());
    if prefix.clear {
        argv.push("-i".to_owned());
    }
    for name in prefix.unset {
        argv.push("-u".to_owned());
        argv.push(name);
    }
    for (name, value) in prefix.assign {
        argv.push(format!("{name}={value}"));
    }
    argv.extend(command);
}

/// Reconcile mutable config with the store identity recorded by the seat.
fn reconcile_config_home(
    prefix: &mut EnvPrefix,
    tool: ToolKind,
    current: &crate::launch_cmd::ConfigHomeResolution,
    identity: &ConfigHomeIdentity,
    picked: bool,
) {
    match &identity.recorded {
        crate::meta::RecordedConfigHome::Implicit(_) => {
            if picked || current.explicit {
                use_default_config_home(prefix, tool);
            }
            if let crate::meta::RecordedConfigHomeBase::Path(base) = &identity.recorded_base
                && (picked
                    || identity.current_base != crate::launch_cmd::Resolved::Path(base.clone()))
            {
                apply_recorded_home(prefix, base);
            }
        }
        crate::meta::RecordedConfigHome::Path(path) => {
            let effective = crate::launch_cmd::Resolved::Path(path.clone());
            if picked || !current.explicit || current.home != effective {
                apply_config_home(prefix, tool, &effective);
            }
        }
        crate::meta::RecordedConfigHome::Missing
        | crate::meta::RecordedConfigHome::Absent
        | crate::meta::RecordedConfigHome::Unknown
        | crate::meta::RecordedConfigHome::Invalid => {}
    }
}

/// Restore the HOME recorded alongside a retained implicit store.
fn apply_recorded_home(prefix: &mut EnvPrefix, home: &Path) {
    prefix.unset.retain(|name| name != "HOME");
    prefix.assign.retain(|(name, _)| name != "HOME");
    prefix
        .assign
        .push(("HOME".to_owned(), home.display().to_string()));
}

/// Select a recorded default store without relocating the harness into it.
fn use_default_config_home(prefix: &mut EnvPrefix, tool: ToolKind) {
    let Some(variable) = tool.adapter().config_home_env else {
        return;
    };
    prefix.assign.retain(|(name, _)| name != variable);
    if !prefix.unset.iter().any(|name| name == variable) {
        prefix.unset.push(variable.to_owned());
    }
}

/// Make a recorded concrete store override mutable profile/environment state.
fn apply_config_home(
    prefix: &mut EnvPrefix,
    tool: ToolKind,
    resolved: &crate::launch_cmd::Resolved,
) {
    let (Some(variable), crate::launch_cmd::Resolved::Path(path)) =
        (tool.adapter().config_home_env, resolved)
    else {
        return;
    };
    prefix.unset.retain(|name| name != variable);
    prefix.assign.retain(|(name, _)| name != variable);
    prefix
        .assign
        .push((variable.to_owned(), path.display().to_string()));
}

/// One seat, read back out of the session's own state.
#[derive(Clone)]
pub(crate) struct Seat {
    pub(crate) session: String,
    work_dir: String,
    dir_source: crate::meta::SeatProvenance,
    config_files: Vec<PathBuf>,
    /// The resolved command, carried to `_run` as its `--command-snapshot` by
    /// a caller that resolves the seat once and pastes the line itself.
    pub(crate) command: crate::config::ResolvedCommand,
    /// The tool class the command resolves to — what decides capture, the
    /// launch turn and the identity to observe.
    pub(crate) tool: ToolKind,
    pub(crate) harness_session: String,
    pub(crate) launch_id: String,
    config_home: crate::meta::RecordedConfigHome,
    config_home_base: crate::meta::RecordedConfigHomeBase,
    /// The agent's NAME — the identity the meta guard compares.
    pub(crate) agent: String,
    /// The model (and effort) this seat was positively observed running, with
    /// the profile's pins beside it, as the retained rows record it.
    observed: crate::meta::Rows<crate::meta::ObservedPair>,
    /// The EXACT config pair this read handed [`crate::config::read_identity`],
    /// so the FOLLOW lookup asks the one config owner the same question this
    /// seat's own command was resolved by. Not `config_files`, which keeps the
    /// orchestrator-seat overlay [`identity_config_pair`] drops. The effort leg
    /// reads its second step's twin from the same pair.
    pub(crate) identity_global: Option<PathBuf>,
    pub(crate) identity_local: Option<PathBuf>,
    /// The tool class the RECORDED `agent_bin.<slot>` names — the observation's
    /// only provenance, because a recorded model says what ran and never which
    /// harness ran it.
    pub(crate) recorded_tool: ToolKind,
    /// The `tier.<slot>` row, read from the same byte snapshot as the rest of
    /// the seat; a damaged row refused the read.
    pub(crate) tier: Option<crate::meta::Tier>,
    /// A reduced context travels with this seat through every start.
    slim: Option<crate::meta::SlimSeat>,
}

/// Read the seat `slot` names, refusing anything that is not launchable.
/// Resolve a snapshot-less `_run` command: the recorded label through the
/// override substitution when one is recorded, else the legacy default. The
/// launch preflight owns the adapter gate and the store re-take — this read
/// trusts the meta it refuses to launch from, exactly as it already trusts
/// the profile row.
pub(crate) fn read_seat_command(
    cfg: &crate::config::IdentityConfig,
    profile: &str,
    name: &str,
    slot: &str,
    recorded_client: &crate::meta::RecordedClient,
    home: Option<&Path>,
) -> Result<crate::config::ResolvedCommand, String> {
    match recorded_client {
        crate::meta::RecordedClient::Missing => {
            let command = cfg.command(profile, home).map_err(|why| why.to_string())?;
            let Some(command) = command.filter(|cmd| !cmd.as_str().trim().is_empty()) else {
                return Err(format!(
                    "profile '{profile}' is not configured on this machine — '{name}' cannot be launched"
                ));
            };
            Ok(command)
        }
        crate::meta::RecordedClient::Label(label) => {
            match cfg.command_with_client(profile, label, home) {
                Ok(resolved) => Ok(resolved.command),
                Err(crate::config::OverrideError::UnknownClient) => Err(format!(
                    "seat '{slot}' recorded client override '{label}' but no [clients] row names it now — \
                     restore the '{label}' client, or end the session (ae end <name> --keep-history)"
                )),
                Err(crate::config::OverrideError::UnknownProfile) => Err(format!(
                    "profile '{profile}' is not configured on this machine — '{name}' cannot be launched"
                )),
                Err(crate::config::OverrideError::ProfileNotSimple(why)) => Err(format!(
                    "profile '{profile}' is not one simple command — {why} — '{name}' cannot be launched"
                )),
                Err(crate::config::OverrideError::Refused(why)) => Err(why.to_string()),
            }
        }
        crate::meta::RecordedClient::Invalid => Err(unusable_client(slot)),
    }
}

/// What a seat whose `client.<slot>` row ae cannot read is refused with: the
/// wording a seat's launch read and a pair reseat share.
pub(crate) fn unusable_client(slot: &str) -> String {
    format!(
        "seat '{slot}' records an unusable client (client.{slot} is empty, duplicated or malformed) — \
         fix the meta row, or end the session (ae end <name> --keep-history)"
    )
}

/// The config pair a seat's profiles resolve against: the global file the record
/// names, plus the local overlay UNLESS this session is the dedicated
/// orchestrator, whose seat overlay carries legacy identity rows a launch must
/// not read.
///
/// ONE owner with ONE caller today (`read_seat`), extracted because the rule is
/// what a REPORTING surface must ask too: the deferred `modelfollow-list` slice
/// renders the follow before a restart, and a reader that included the overlay
/// would promise one the next start refuses. Deliberately NOT `config_files`,
/// which is the context document's list and keeps the overlay on purpose.
///
/// The overlay is taken ALREADY RESOLVED rather than resolved here: its caller
/// needs the same path for `config_files`, and a second `local_overlay` read
/// would let the context document and the launch disagree about a file that
/// changed between the two reads.
pub(crate) fn identity_config_pair(
    dir: &Path,
    local: Option<&Path>,
    global: &str,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let orchestrator_seat = local.is_some_and(|path| {
        dir.parent()
            .and_then(Path::parent)
            .is_some_and(|home| crate::meta::is_seat_overlay(path, home))
    });
    (
        (!global.is_empty()).then(|| PathBuf::from(global)),
        if orchestrator_seat {
            None
        } else {
            local.map(Path::to_path_buf)
        },
    )
}

pub(crate) fn read_seat(
    dir: &Path,
    slot: &str,
    command_snapshot: Option<&str>,
) -> Result<Seat, String> {
    let (seat, _) = authorized_seat(dir, slot, command_snapshot)?;
    if let Some(form) = &seat.slim {
        if seat.tool.adapter().launch.slim == crate::tool::SlimSpec::Codex {
            let (_, identity) = launch_store(slot, &seat)?;
            let command = crate::launch_cmd::lex_simple_command(seat.command.as_str())
                .map_err(|why| why.to_string())?;
            slim::check_destination(
                &command,
                form,
                slim::account_path(&identity.effective),
                Path::new(&seat.work_dir),
            )?;
        }
        slim::rules()?;
    }
    Ok(seat)
}

fn checked_tool(
    command: &str,
    name: &str,
    profile: &str,
    recorded: Option<ToolKind>,
    slim: bool,
) -> Result<ToolKind, String> {
    // An ordinary/manual `_run` reads the profile fresh, so it re-asks the same
    // validator. A launch-provided snapshot already passed that validator, but
    // validating the transported bytes again keeps this entry safe on its own.
    let parsed = crate::launch_cmd::lex_simple_command(command).map_err(|why| {
        format!(
            "profile '{profile}' is not one simple command — {why} — '{name}' cannot be launched"
        )
    })?;
    let tool = parsed.tool();
    if let Some(recorded_tool) = recorded
        && recorded_tool != tool
    {
        return Err(format!(
            "profile '{profile}' command snapshot changed tool kind from {} to {} — '{name}' cannot be launched",
            recorded_tool.as_str(),
            tool.as_str()
        ));
    }

    if slim {
        slim::check(&parsed)?;
    }
    Ok(tool)
}

fn authorized_seat(
    dir: &Path,
    slot: &str,
    command_snapshot: Option<&str>,
) -> Result<(Seat, Option<composed::Admission>), String> {
    if !crate::lifecycle::dir_exists(dir) {
        return Err(format!("no session state at {}", dir.display()));
    }
    let bytes = crate::meta::read_bytes(dir)
        .map_err(|why| format!("could not read the session meta ({why})"))?;
    let parsed_meta = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let value = |key: &str| crate::lifecycle::meta_value(&bytes, key);
    let name = value(&format!("seat.{slot}"));
    if name.is_empty() {
        return Err(format!("no seat '{slot}' in {}", dir.display()));
    }
    // Judged before anything of the start is decided: a damaged row refuses
    // the start by name.
    let tier =
        crate::meta::raw_seat_tier(&bytes, slot).map_err(|why| format!("seat {slot}: {why}"))?;
    let slim = crate::meta::raw_seat_slim(&bytes, slot)?;
    let roster_entry = parsed_meta.roster().iter().find(|entry| entry.slot == slot);
    let (config_home, config_home_base, recorded_client) = roster_entry
        .map(|entry| {
            (
                entry.config_home.clone(),
                entry.config_home_base.clone(),
                entry.client.clone(),
            )
        })
        .unwrap_or_default();
    let profile = value(&format!("profile.{slot}"));
    if profile.is_empty() {
        return Err(format!("seat '{slot}' has no profile recorded"));
    }
    let seat_dir_source = match crate::meta::raw_seat_work_dir(&bytes, slot) {
        Ok(None) => crate::meta::SeatProvenance::Inherited,
        Ok(Some(_)) => crate::meta::SeatProvenance::Explicit,
        Err(refusal) => return Err(refusal),
    };
    let session_dir = value("work_dir");
    let session_canonical = crate::doors::canonical_strict_dir(Path::new(&session_dir))
        .map_err(|error| crate::meta::inherited_dir_refusal(&session_dir, &error))?;
    let work_dir =
        crate::meta::checked_pane_start_dir(&parsed_meta, slot, &session_dir, session_canonical)?;
    let origin = value("origin");
    let global = value("config");
    let local = crate::config::local_overlay(dir, &origin);
    let config_files = crate::config::ctx_config_files(
        (!global.is_empty()).then(|| Path::new(&global)),
        local.as_deref(),
    );
    // A LABELED spawned seat is judged on the global config alone: no overlay is
    // read for it, here or by the follow and effort-twin lookups of this pair.
    let labeled = roster_entry.filter(|entry| pair_judge::is_labeled_spawned(entry));
    let (identity_global, identity_local) = if labeled.is_some() {
        ((!global.is_empty()).then(|| PathBuf::from(&global)), None)
    } else {
        identity_config_pair(dir, local.as_deref(), &global)
    };
    let home = crate::doors::home();
    let admission = composed::recover(&bytes, slot, home.as_deref())?;
    let command = if let Some(proof) = &admission {
        proof.fresh_command(command_snapshot)?
    } else if let Some(command) = command_snapshot {
        crate::config::IdentityConfig::resolved_snapshot(command)
    } else if let Some(entry) = labeled {
        pair_judge::labeled_spawned_command(&bytes, entry, home.as_deref())?
    } else {
        let cfg =
            crate::config::read_identity(identity_global.as_deref(), identity_local.as_deref())
                .map_err(|why| why.to_string())?;
        read_seat_command(
            &cfg,
            &profile,
            &name,
            slot,
            &recorded_client,
            home.as_deref(),
        )?
    };
    let recorded_tool = ToolKind::from_binary_name(&value(&format!("agent_bin.{slot}")));
    let expected = command_snapshot.map(|_| recorded_tool);
    let tool = checked_tool(command.as_str(), &name, &profile, expected, slim.is_some())?;
    Ok((
        Seat {
            session: value("session"),
            slim,
            work_dir,
            dir_source: seat_dir_source,
            config_files,
            tool,
            command,
            harness_session: value(&format!("harness_session.{slot}")),
            launch_id: value(&format!("launch_id.{slot}")),
            config_home,
            config_home_base,
            agent: name,
            observed: crate::meta::observed_pair(&bytes, slot),
            identity_global,
            identity_local,
            recorded_tool,
            tier,
        },
        admission,
    ))
}

/// The first user message a spawn recorded for this seat, if it recorded one.
fn read_prompt(dir: &Path, slot: &str) -> Option<String> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the spawn's own recorded first message, published beside the session meta"
    )]
    let text = std::fs::read_to_string(prompt_file(dir, slot));
    text.ok().filter(|body| !body.is_empty())
}

/// One environment variable of the process this run inherits.
pub(crate) fn env_lookup(name: &str) -> Option<String> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the pane's own environment is what `bash -lc` expanded a profile command against"
    )]
    let value = std::env::var_os(name);
    value.map(|value| value.to_string_lossy().into_owned())
}

/// The pane's working directory — what claude derives its transcript path from.
fn working_dir() -> Option<PathBuf> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the resume probe's `$PWD`, read at run time exactly as the frozen shell test read it"
    )]
    let cwd = std::env::current_dir();
    cwd.ok()
}

#[cfg(test)]
mod autochoice_spec;

#[cfg(test)]
mod labeled_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_between_the_two_renders_declines_the_short_line() {
        // The first render reads "A" and every later one "B".
        let text = std::cell::Cell::new("A");
        let read = |_: Option<&str>| Some(text.replace("B").to_owned());
        assert_eq!(proven("A", "sold", read), None);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test fixture creates and inspects the complete artifact set"
    )]
    fn a_conversation_file_is_named_only_when_it_is_the_one() {
        let id = "11111111-1111-4111-8111-111111111111";
        let home = std::env::temp_dir().join(format!("ae-one-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let work = Path::new("/w/project");
        let find = |tool| conversation_file(tool, id, &home, work);

        assert!(find(ToolKind::Codex).is_err(), "an empty store");
        let day = home.join("sessions/2026/12/23");
        std::fs::create_dir_all(&day).expect("a dated directory");
        let first = day.join(format!("rollout-a-{id}.jsonl"));
        std::fs::write(&first, "{}\n").expect("a rollout");
        std::fs::write(day.join("rollout-b-other.jsonl"), "{}\n").expect("another one");
        assert_eq!(find(ToolKind::Codex), Ok(first));
        let other = home.join("sessions/2026/12/22");
        std::fs::create_dir_all(&other).expect("another day");
        std::fs::write(other.join(format!("rollout-c-{id}.jsonl")), "{}\n").expect("a copy");
        assert!(find(ToolKind::Codex).is_err(), "two files hold it");
        assert_eq!(
            scan(&home.join("sessions"), id, 4, true),
            Probe::Found,
            "a start still finds it"
        );

        assert!(find(ToolKind::Claude).is_err());
        let path = claude_transcript(&home, work, id);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a project");
        std::fs::write(&path, "{}\n").expect("a transcript");
        assert_eq!(find(ToolKind::Claude), Ok(path));
        assert!(find(ToolKind::Grok).is_err(), "no file ae knows");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test fixture creates and inspects the complete artifact set"
    )]
    fn clearing_a_slot_removes_every_launch_artifact() {
        let dir = std::env::temp_dir().join(format!("ae-clear-slot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let artifacts = [
            "launch.spawned.7.started",
            "launch.spawned.7.prompt",
            "launch.spawned.7.sh",
            "codex.spawned.7.sid",
            "opencode.spawned.7.md",
            "opencode.spawned.7.json",
        ];
        for name in artifacts {
            std::fs::write(dir.join(name), "stale").expect("a stale artifact");
        }

        clear_slot(&dir, "spawned.7").expect("the slot clears");

        for name in artifacts {
            assert!(
                !dir.join(name).exists(),
                "a future occupant could inherit {name}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test plants a prompt through the product publish path, then reads it back"
    )]
    fn a_cleared_slot_reads_no_first_message_for_its_successor() {
        let dir = std::env::temp_dir().join(format!("ae-clear-prompt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        publish_prompt(&dir, "spawned.3", "framed brief").expect("the publish");
        assert!(read_prompt(&dir, "spawned.3").is_some(), "the plant reads");

        clear_slot(&dir, "spawned.3").expect("the slot clears");

        assert!(
            read_prompt(&dir, "spawned.3").is_none(),
            "no stale brief folds into the successor's launch turn"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "test fixture resolves the meta path the product reads"
    )]
    fn b2a_meta_path(dir: &std::path::Path) -> std::path::PathBuf {
        crate::store::open(dir).meta_path()
    }

    fn b2a_base_meta(dir: &std::path::Path) -> Vec<u8> {
        format!(
            "session=b2a\nwork_dir={}\nseat.main=lead\nprofile.main=cl\nagent_bin.main=claude\n",
            dir.display()
        )
        .into_bytes()
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "test fixture snapshots the dir listing for identity asserts"
    )]
    fn b2a_listing(dir: &std::path::Path) -> Vec<std::ffi::OsString> {
        let mut names: Vec<std::ffi::OsString> = std::fs::read_dir(dir)
            .expect("a listing")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        names.sort();
        names
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes a hostile meta, then proves byte-identity"
    )]
    fn b2a_t1a_lossy_decoy_row_refuses_before_typed_resolution() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t1a-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        std::fs::create_dir_all(dir.join("\u{fffd}")).expect("the decoy dir");
        let mut meta = b2a_base_meta(&dir);
        meta.extend_from_slice(format!("work_dir.main={}/", dir.display()).as_bytes());
        meta.push(0xff);
        meta.push(b'\n');
        let path = b2a_meta_path(&dir);
        std::fs::write(&path, &meta).expect("the hostile meta");
        let before = std::fs::read(&path).expect("pre bytes");
        let listing = b2a_listing(&dir);
        let err = read_seat(&dir, "main", Some("claude"))
            .err()
            .expect("hostile row refuses");
        assert!(
            err.contains("work_dir.main") && err.contains("not UTF-8"),
            "named refusal: {err}"
        );
        assert_eq!(
            std::fs::read(&path).expect("post bytes"),
            before,
            "meta identical"
        );
        assert_eq!(b2a_listing(&dir), listing, "listing identical");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes a hostile meta, then proves byte-identity"
    )]
    fn b2a_t1b_duplicate_row_refuses_before_typed_resolution() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t1b-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let seat = dir.join("seat");
        std::fs::create_dir_all(&seat).expect("the seat dir");
        let mut meta = b2a_base_meta(&dir);
        meta.extend_from_slice(
            format!(
                "work_dir.main={}\nwork_dir.main={}\n",
                seat.display(),
                dir.display()
            )
            .as_bytes(),
        );
        let path = b2a_meta_path(&dir);
        std::fs::write(&path, &meta).expect("the hostile meta");
        let before = std::fs::read(&path).expect("pre bytes");
        let listing = b2a_listing(&dir);
        let err = read_seat(&dir, "main", Some("claude"))
            .err()
            .expect("duplicate refuses");
        assert!(
            err.contains("work_dir.main") && err.contains("named more than once"),
            "named refusal: {err}"
        );
        assert_eq!(
            std::fs::read(&path).expect("post bytes"),
            before,
            "meta identical"
        );
        assert_eq!(b2a_listing(&dir), listing, "listing identical");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes hostile metas, then proves byte-identity"
    )]
    fn b2a_t1c_bare_and_control_rows_refuse_before_typed_resolution() {
        for (tag, row) in [
            ("bare", b"work_dir.main\n".as_slice()),
            ("bel", b"work_dir.main=/x/\x07/y\n".as_slice()),
        ] {
            let dir = std::env::temp_dir().join(format!("ae-b2a-t1c-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a fixture dir");
            let mut meta = b2a_base_meta(&dir);
            meta.extend_from_slice(row);
            let path = b2a_meta_path(&dir);
            std::fs::write(&path, &meta).expect("the hostile meta");
            let before = std::fs::read(&path).expect("pre bytes");
            let listing = b2a_listing(&dir);
            let err = read_seat(&dir, "main", Some("claude"))
                .err()
                .expect("hostile row refuses");
            assert!(err.contains("work_dir.main"), "{tag} names the row: {err}");
            assert_eq!(
                std::fs::read(&path).expect("post bytes"),
                before,
                "meta identical"
            );
            assert_eq!(b2a_listing(&dir), listing, "listing identical");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture writes a hostile meta to prove presence wins"
    )]
    fn b2a_t1d_presence_precedes_the_raw_gate() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t1d-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let path = b2a_meta_path(&dir);
        std::fs::write(
            &path,
            format!(
                "session=b2a\nwork_dir={}\nprofile.main=cl\nagent_bin.main=claude\nwork_dir.main=/x/\x07/y\n",
                dir.display()
            ),
        )
        .expect("no-seat meta");
        let err = read_seat(&dir, "main", Some("claude"))
            .err()
            .expect("unknown seat refuses");
        assert!(err.contains("no seat"), "presence first: {err}");
        std::fs::write(
            &path,
            format!(
                "session=b2a\nwork_dir={}\nseat.main=lead\nagent_bin.main=claude\nwork_dir.main=/x/\x07/y\n",
                dir.display()
            ),
        )
        .expect("no-profile meta");
        let err = read_seat(&dir, "main", Some("claude"))
            .err()
            .expect("missing profile refuses");
        assert!(err.contains("has no profile"), "presence first: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture points a row at a missing dir"
    )]
    fn b2a_t2c_removed_row_dir_refuses() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t2c-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let mut meta = b2a_base_meta(&dir);
        meta.extend_from_slice(format!("work_dir.main={}/gone\n", dir.display()).as_bytes());
        let path = b2a_meta_path(&dir);
        std::fs::write(&path, &meta).expect("the fixture meta");
        let before = std::fs::read(&path).expect("pre bytes");
        let err = read_seat(&dir, "main", Some("claude"))
            .err()
            .expect("removed dir refuses");
        assert!(err.contains("work_dir.main"), "row-named refusal: {err}");
        assert_eq!(
            std::fs::read(&path).expect("post bytes"),
            before,
            "meta identical"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture points rows at a file and a non-canonical dir"
    )]
    fn b2a_t2d_file_and_noncanonical_rows_refuse() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t2d-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).expect("sub dir");
        std::fs::create_dir_all(dir.join("seat")).expect("seat dir");
        std::fs::write(dir.join("file"), "not a dir").expect("the file");
        for (tag, value) in [
            ("file", format!("{}/file", dir.display())),
            ("legs", format!("{}/sub/../seat", dir.display())),
        ] {
            let mut meta = b2a_base_meta(&dir);
            meta.extend_from_slice(format!("work_dir.main={value}\n").as_bytes());
            let path = b2a_meta_path(&dir);
            std::fs::write(&path, &meta).expect("the fixture meta");
            let before = std::fs::read(&path).expect("pre bytes");
            let err = read_seat(&dir, "main", Some("claude"))
                .err()
                .expect("unusable row refuses");
            assert!(
                err.contains("work_dir.main"),
                "{tag} row-named refusal: {err}"
            );
            assert_eq!(
                std::fs::read(&path).expect("post bytes"),
                before,
                "meta identical"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture breaks the dir and the identity at once"
    )]
    fn b2a_t2e_dir_refusal_beats_identity() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let meta = format!(
            "session=b2a\nwork_dir={0}\nseat.main=lead\nprofile.main=cl\nwork_dir.main={0}/gone\n",
            dir.display()
        );
        let path = b2a_meta_path(&dir);
        std::fs::write(&path, meta).expect("the fixture meta");
        let err = read_seat(&dir, "main", Some("claude"))
            .err()
            .expect("dir refuses first");
        assert!(err.contains("work_dir.main"), "dir wins: {err}");
        assert!(
            !err.contains("changed tool kind"),
            "no identity leak: {err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture removes the inherited session dir"
    )]
    fn b2a_t2f_gone_session_dir_refuses_without_row_language() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t2f-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let gone = dir.join("gone");
        let meta = format!(
            "session=b2a\nwork_dir={}\nseat.main=lead\nprofile.main=cl\nagent_bin.main=claude\n",
            gone.display()
        );
        let path = b2a_meta_path(&dir);
        std::fs::write(&path, meta).expect("the fixture meta");
        let before = std::fs::read(&path).expect("pre bytes");
        let err = read_seat(&dir, "main", Some("claude"))
            .err()
            .expect("gone session refuses");
        assert!(err.contains("is gone"), "gone wording: {err}");
        assert!(!err.contains("work_dir."), "no row language: {err}");
        assert_eq!(
            std::fs::read(&path).expect("post bytes"),
            before,
            "meta identical"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture stages an explicit row, then proves byte-identity"
    )]
    fn b2a_t2a_explicit_row_resolves_canonical_with_provenance() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t2a-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("seat")).expect("the seat dir");
        let canon = std::fs::canonicalize(dir.join("seat")).expect("canonical seat");
        let mut meta = b2a_base_meta(&dir);
        meta.extend_from_slice(format!("work_dir.main={}\n", canon.display()).as_bytes());
        let path = b2a_meta_path(&dir);
        std::fs::write(&path, &meta).expect("the fixture meta");
        let before = std::fs::read(&path).expect("pre bytes");
        let seat_out = read_seat(&dir, "main", Some("claude")).expect("explicit resolves");
        assert_eq!(
            seat_out.work_dir,
            canon.display().to_string(),
            "canonical value"
        );
        assert_eq!(
            seat_out.dir_source,
            crate::meta::SeatProvenance::Explicit,
            "provenance carried"
        );
        assert_eq!(
            std::fs::read(&path).expect("post bytes"),
            before,
            "meta identical"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture stages an inheriting seat, then proves byte-identity"
    )]
    fn b2a_t2b_missing_row_inherits_session_spelling() {
        let dir = std::env::temp_dir().join(format!("ae-b2a-t2b-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let path = b2a_meta_path(&dir);
        std::fs::write(&path, b2a_base_meta(&dir)).expect("the fixture meta");
        let before = std::fs::read(&path).expect("pre bytes");
        let seat_out = read_seat(&dir, "main", Some("claude")).expect("inherited resolves");
        assert_eq!(
            seat_out.work_dir,
            dir.display().to_string(),
            "session spelling kept"
        );
        assert_eq!(
            seat_out.dir_source,
            crate::meta::SeatProvenance::Inherited,
            "provenance carried"
        );
        assert_eq!(
            std::fs::read(&path).expect("post bytes"),
            before,
            "meta identical"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "RED1 fixture stages two CREATE seats and builds both"
    )]
    fn b2a_t4_build_threads_explicit_dir_into_context() {
        let uuid = "12345678-90ab-cdef-1234-567890abcdef";
        let root = std::env::temp_dir().join(format!("ae-b2a-t4-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = root.join("store");
        std::fs::create_dir_all(&store).expect("a store");
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).expect("a bin dir");
        std::fs::write(bin.join("claude"), "").expect("a binary");
        let cfg = root.join("config");
        std::fs::write(
            &cfg,
            format!(
                "[clients]\nclaude = {}/bin/claude\n\n[profiles]\nfablex = \"claude --model fable\"\n\n[roster]\nlead = fablex\n\n[workspace]\nmain = lead\n",
                root.display()
            ),
        )
        .expect("a config");
        let target = root.join("target");
        std::fs::create_dir_all(&target).expect("a target");
        let target = std::fs::canonicalize(&target).expect("canonical target");
        let write_meta = |dir: &std::path::Path, row: &str| {
            std::fs::create_dir_all(dir).expect("a session dir");
            std::fs::write(
                dir.join("meta"),
                format!(
                    "session=t4\nwork_dir={}\n{}seat.main=lead\nprofile.main=fablex\nagent_bin.main=claude\nharness_session.main={}\nlaunch_id.main=L1\nmode=local\nconfig={}\n",
                    dir.display(),
                    row,
                    uuid,
                    cfg.display()
                ),
            )
            .expect("a meta");
        };
        let exp = root.join("exp");
        write_meta(&exp, &format!("work_dir.main={}\n", target.display()));
        let ctl = root.join("ctl");
        write_meta(&ctl, "");
        let before = std::fs::read(exp.join("meta")).expect("pre bytes");
        let eplan = super::build(&exp, "main").expect("explicit builds");
        let cplan = super::build(&ctl, "main").expect("control builds");
        let flag = "--append-system-prompt";
        let at = |argv: &[String]| {
            argv.iter()
                .position(|w| w == flag)
                .map(|i| i + 1)
                .expect("the flag")
        };
        let (ei, ci) = (at(&eplan.argv), at(&cplan.argv));
        let ectx = &eplan.argv[ei];
        assert!(
            ectx.contains(&format!("Directory: {}.", target.display())),
            "Directory names the resolved target: {ectx}"
        );
        assert!(
            ectx.contains(&format!("EXTERNAL SEAT: this seat uses the caller-prepared directory {}. It is user-managed; ae records this arrangement but does not own, sandbox, delete, commit, or push it.", target.display())),
            "full external literal present: {ectx}"
        );
        assert!(
            !ectx.contains("WORKING TREE"),
            "no TREE block for explicit: {ectx}"
        );
        for plan in [&eplan, &cplan] {
            let si = plan
                .argv
                .iter()
                .position(|w| w == "--session-id")
                .expect("session id");
            assert_eq!(plan.argv[si + 1], uuid, "exact staged UUID retained");
        }
        let non_ctx = |argv: &[String], i: usize| {
            argv.iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, w)| w.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            non_ctx(&eplan.argv, ei),
            non_ctx(&cplan.argv, ci),
            "sole argv difference is context"
        );
        assert_eq!(
            std::fs::read(exp.join("meta")).expect("post bytes"),
            before,
            "meta identical"
        );
        assert!(
            !super::started_marker(&exp, "main").exists(),
            "no marker published"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_env_prefix_becomes_environment_deltas_and_the_tool_becomes_argv() {
        let words = crate::words::split_words(
            "env -u CLAUDECODE -u CLAUDE_CODE_SESSION CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=0 claude --session-id x",
            &|_| None,
        )
        .expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert_eq!(prefix.unset, ["CLAUDECODE", "CLAUDE_CODE_SESSION"]);
        assert_eq!(
            prefix.assign,
            [(
                "CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION".to_owned(),
                "0".to_owned()
            )]
        );
        assert_eq!(argv, ["claude", "--session-id", "x"]);
    }

    #[test]
    fn env_options_apply_before_later_explicit_assignments() {
        let mut failures = Vec::new();
        for (cmd, clear, unset, assigned) in [
            ("A=1 B=2 opencode", false, "", "A=1 B=2"),
            ("A=1 env -u UNUSED B=2 opencode", false, "UNUSED", "A=1 B=2"),
            ("A=1 env A=2 B=3 opencode", false, "", "A=1 A=2 B=3"),
            ("A=1 env -i B=2 opencode", true, "", "B=2"),
            ("A=1 env -u A B=2 opencode", false, "A", "B=2"),
            ("A=1 env -u A A=2 B=3 opencode", false, "A", "A=2 B=3"),
            ("A=1 env -i -u A A=2 B=3 opencode", true, "A", "A=2 B=3"),
        ] {
            let words = crate::words::split_words(cmd, &|_| None).expect("valid prefix");
            let (prefix, argv) = peel_env(words).expect("real environment delta");
            let values: Vec<_> = prefix
                .assign
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            if values.join(" ") != assigned {
                failures.push((cmd, values, assigned));
            }
            assert_eq!(prefix.clear, clear, "{cmd}");
            assert_eq!(prefix.unset.join(" "), unset, "{cmd}");
            assert_eq!(argv, ["opencode"], "{cmd}");
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn a_command_line_that_is_only_a_prefix_has_no_binary_to_exec() {
        let words = crate::words::split_words("env -u A", &|_| None).expect("splits");
        assert!(peel_env(words).is_err());
    }

    /// The one exec refuses an empty argv with an error, never a panic, and
    /// never replaces this process.
    #[test]
    fn an_empty_argv_is_an_error_and_no_exec() {
        let why = exec_unchanged(&[]);
        assert_eq!(why.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_plain_command_keeps_its_whole_argv_and_touches_no_environment() {
        let words = crate::words::split_words("codex --yolo", &|_| None).expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert_eq!(prefix, EnvPrefix::default());
        assert_eq!(argv, ["codex", "--yolo"]);
    }

    #[test]
    fn the_printed_plan_is_one_decodable_json_line() {
        let plan = Plan {
            mode: Mode::Resume,
            tool: ToolKind::Claude,
            clear: false,
            unset: vec!["CLAUDECODE".to_owned()],
            set: vec![("K".to_owned(), "0".to_owned())],
            argv: vec!["claude".to_owned(), "a\nb".to_owned()],
            config_home_row: None,
            config_home_base_row: None,
            config_home_notice: None,
            model_notice: None,
            resume_notice: None,
            fresh: None,
            resume_dir: None,
            effort: None,
            effort_notice: None,
            variant_notice: None,
            launch: None,
            refusal: None,
            reference: None,
            birth: None,
            context_stamp: ContextStart::default(),
        };
        let line = plan.render();
        assert!(!line.contains('\n'), "{line}");
        assert!(line.contains(r#""mode":"resume""#), "{line}");
        assert!(line.contains(r#""tool":"claude""#), "{line}");
        assert!(line.contains(r#""argv":["claude","a\nb"]"#), "{line}");
    }

    #[test]
    fn a_bare_leading_assignment_is_an_environment_delta_not_the_binary() {
        // Colead Z2 BLOCKER-1: `A=1 codex --yolo` classified as codex and then
        // `exec`ed a binary literally named `A=1`.
        let words = crate::words::split_words("A=1 B=2 codex --yolo", &|_| None).expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert!(!prefix.clear);
        assert_eq!(
            prefix.assign,
            [
                ("A".to_owned(), "1".to_owned()),
                ("B".to_owned(), "2".to_owned())
            ]
        );
        assert_eq!(argv, ["codex", "--yolo"]);
        // …and the two forms compose, in the order a shell applies them.
        let words =
            crate::words::split_words("A=1 env -u KEEPOUT B=2 claude", &|_| None).expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert_eq!(prefix.unset, ["KEEPOUT"]);
        assert_eq!(
            prefix.assign,
            [
                ("A".to_owned(), "1".to_owned()),
                ("B".to_owned(), "2".to_owned())
            ]
        );
        assert_eq!(argv, ["claude"]);
        // The env vocabulary is the CLASSIFIER's, down to what it does not
        // know: `--` is a command word to `launch_binary`, so it is one here.
        let words = crate::words::split_words("env -- claude", &|_| None).expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert_eq!(prefix.assign, []);
        assert_eq!(argv, ["--", "claude"]);
    }

    #[test]
    fn a_quoted_leading_assignment_is_the_command_word_not_an_assignment() {
        // The B3 defect pointed at B1: `words::split` erased quoting, so
        // peel_env re-derived assignment-shape from the DECODED value and
        // called `'A=1'` an assignment where the validator calls it the binary.
        let words = crate::words::split_words("'A=1' codex --yolo", &|_| None).expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert_eq!(prefix.assign, [], "a quoted word assigns nothing");
        assert_eq!(argv, ["A=1", "codex", "--yolo"]);

        let words = crate::words::split_words("A=1 codex --yolo", &|_| None).expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert_eq!(prefix.assign, [("A".to_owned(), "1".to_owned())]);
        assert_eq!(argv, ["codex", "--yolo"]);

        // Every spelling that quotes the `=` itself is the command word too…
        for cmd in [r"A\=1 codex", "A'='1 codex", "\"A=1\" codex"] {
            let words = crate::words::split_words(cmd, &|_| None).expect("splits");
            let (prefix, argv) = peel_env(words).expect("peels");
            assert_eq!(prefix.assign, [], "{cmd:?}");
            assert_eq!(argv[0], "A=1", "{cmd:?}");
        }
        // …while quoting only the VALUE leaves an ordinary assignment.
        let words = crate::words::split_words("A=\"1 2\" codex", &|_| None).expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert_eq!(prefix.assign, [("A".to_owned(), "1 2".to_owned())]);
        assert_eq!(argv, ["codex"]);

        // `env`'s OWN operands are the other rule: env parses an argv the shell
        // has already unquoted, so a quoted one does assign — and that is what
        // `launch_binary` says too.
        let words = crate::words::split_words("env 'A=1' codex", &|_| None).expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert_eq!(prefix.assign, [("A".to_owned(), "1".to_owned())]);
        assert_eq!(argv, ["codex"]);
    }

    #[test]
    fn an_env_dash_i_clears_the_environment_instead_of_being_consumed() {
        // Colead Z2 BLOCKER-1, the other half: `-i` was peeled and dropped, so
        // the pane's whole environment reached a tool asked to start clean.
        let words = crate::words::split_words("env -i claude", &|_| None).expect("splits");
        let (prefix, argv) = peel_env(words).expect("peels");
        assert!(prefix.clear);
        assert_eq!(argv, ["claude"]);
        let words = crate::words::split_words("claude", &|_| None).expect("splits");
        let (prefix, _) = peel_env(words).expect("peels");
        assert!(!prefix.clear, "a plain command clears nothing");
    }

    #[test]
    fn the_binary_this_peel_leaves_is_the_one_the_classifier_named() {
        // The classifier decides `agent_bin` and the tool kind; this peel
        // decides what is `exec`ed.
        for cmd in [
            "claude",
            "/usr/bin/claude --flag",
            "A=1 codex --yolo",
            "A=1 B=2 codex",
            "env -u CLAUDECODE claude",
            "env -i claude",
            "env -i -u A B=2 claude",
            "A=1 env -u B C=3 claude",
            "env -- claude",
            "env --ignore-environment claude",
            "--flag=x claude",
            // Quoting decides assignment-shape, and both modules read it off
            // the word AS WRITTEN.
            "'A=1' codex --yolo",
            r"A\=1 codex",
            "A'='1 codex",
            "\"A=1\" codex",
            "A=\"1 2\" codex",
            "env 'A=1' codex",
            // A SECOND `env` is a command word, not a second prefix.
            "env env claude",
            "A=1 env env claude",
            "env -i env -u B claude",
        ] {
            let named = crate::launch_cmd::lex_simple_command(cmd)
                .map(|parsed| parsed.binary)
                .unwrap_or_default();
            let words = crate::words::split_words(cmd, &|_| None).expect("splits");
            let (_, argv) = peel_env(words).expect("peels");
            let run = argv[0].rsplit('/').next().unwrap_or(&argv[0]).to_owned();
            assert_eq!(named, run, "{cmd:?}: classified one way, exec'ed another");
        }
    }

    #[test]
    fn the_printed_plan_reports_whether_the_environment_is_cleared() {
        let plan = Plan {
            mode: Mode::Create,
            tool: ToolKind::Unknown,
            clear: true,
            unset: Vec::new(),
            set: Vec::new(),
            argv: vec!["/usr/bin/env".to_owned()],
            config_home_row: None,
            config_home_base_row: None,
            config_home_notice: None,
            model_notice: None,
            resume_notice: None,
            fresh: None,
            resume_dir: None,
            effort: None,
            effort_notice: None,
            variant_notice: None,
            launch: None,
            refusal: None,
            reference: None,
            birth: None,
            context_stamp: ContextStart::default(),
        };
        assert!(
            plan.render().contains(r#""env_clear":true"#),
            "{}",
            plan.render()
        );
    }

    /// Whether a start goes on after its context row was written, in either
    /// shape the writer may answer: an optional refusal, or none at all.
    trait GoesOn {
        fn goes_on(self) -> bool;
    }

    impl GoesOn for std::io::Result<Option<String>> {
        fn goes_on(self) -> bool {
            matches!(self, Ok(None))
        }
    }

    impl GoesOn for std::io::Result<()> {
        fn goes_on(self) -> bool {
            self.is_ok()
        }
    }

    /// A resume that hands its conversation no new context turn says so. That
    /// is news about the instructions the seat holds, never about a relay.
    #[test]
    fn a_resume_without_a_context_turn_says_so_and_names_no_relay() {
        let plan = |proof| Plan {
            mode: Mode::Create,
            tool: ToolKind::Unknown,
            clear: false,
            unset: Vec::new(),
            set: Vec::new(),
            argv: vec!["/usr/bin/env".to_owned()],
            config_home_row: None,
            config_home_base_row: None,
            config_home_notice: None,
            model_notice: None,
            resume_notice: None,
            fresh: None,
            resume_dir: None,
            effort: None,
            effort_notice: None,
            variant_notice: None,
            launch: None,
            refusal: None,
            reference: None,
            birth: None,
            context_stamp: ContextStart {
                proof,
                ..ContextStart::default()
            },
        };
        let said = |proof| {
            let mut err = Vec::new();
            withheld_notice("main", &plan(proof), &mut err).expect("a notice");
            String::from_utf8(err).expect("utf-8")
        };
        let withheld = said(ContextProof::Withheld);
        assert_eq!(withheld.lines().count(), 1, "{withheld}");
        assert!(
            withheld.contains("seat main") && withheld.contains("no new context turn"),
            "{withheld}"
        );
        assert!(!withheld.contains("relay"), "{withheld}");
        for proof in [ContextProof::Unstamped, ContextProof::Stamp(1)] {
            assert_eq!(said(proof), "", "{proof:?}");
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds and inspects a real session directory"
    )]
    fn a_start_stamps_or_clears_its_own_seat_and_no_replacement_launch() {
        let dir = std::env::temp_dir().join(format!("ae-run-context-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let meta = |rows: &str| {
            std::fs::write(
                dir.join("meta"),
                format!(
                    "schema=2\nsession_id=11111111-1111-4111-8111-111111111111\nseat.main=lead\nprofile.main=base\nagent_bin.main=claude\nlaunch_id.main=L1\n{rows}"
                ),
            )
            .expect("meta");
        };
        let rows = || -> Vec<String> {
            std::fs::read_to_string(dir.join("meta"))
                .expect("meta")
                .lines()
                .filter(|line| line.starts_with("context."))
                .map(str::to_owned)
                .collect()
        };
        let start = |launch_id: &str, proof| ContextStart {
            launch_id: launch_id.to_owned(),
            proof,
            charter: None,
            voice: false,
            voice_added: false,
            rules: None,
            rules_notice: None,
            instructions: None,
            chat_style: false,
        };
        let go = |start: ContextStart| {
            let mut err = Vec::new();
            assert!(
                stamp_context(&dir, "main", &start, &mut err).goes_on(),
                "a healthy meta never refuses a start"
            );
            String::from_utf8(err).expect("utf-8")
        };

        // A start that hands the context stamps it, once, over any old claims.
        meta("context.main=0\ncontext.main=9\n");
        assert_eq!(go(start("L1", ContextProof::Stamp(1))), "");
        assert_eq!(rows(), ["context.main=1"]);
        meta("");
        go(start("L1", ContextProof::Stamp(1)));
        assert_eq!(rows(), ["context.main=1"]);

        // A start that hands none — a tool with no channel, a resume that
        // sends no turn — takes an old stamp away, whatever it said.
        for proof in [ContextProof::Unstamped, ContextProof::Withheld] {
            meta("context.main=1\n");
            assert_eq!(go(start("L1", proof)), "");
            assert_eq!(rows(), Vec::<String>::new(), "{proof:?}");
            meta("context.main=1\ncontext.main=1\n");
            go(start("L1", proof));
            assert_eq!(rows(), Vec::<String>::new(), "{proof:?}");
        }

        // An older start cannot touch the seat a later launch replaced, and a
        // stamp it cannot write is said.
        meta("context.main=1\n");
        assert_eq!(go(start("L0", ContextProof::Unstamped)), "");
        assert_eq!(rows(), ["context.main=1"]);
        meta("");
        let said = go(start("L0", ContextProof::Stamp(1)));
        assert!(said.contains("no longer owns the seat"), "{said}");
        assert_eq!(rows(), Vec::<String>::new());
        // No launch id guards nothing, so nothing is written.
        meta("context.main=1\n");
        assert_eq!(go(start("", ContextProof::Unstamped)), "");
        assert_eq!(rows(), ["context.main=1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds and inspects a real session directory"
    )]
    fn a_context_row_that_cannot_be_cleared_is_said_once_and_the_start_goes_on() {
        let dir = std::env::temp_dir().join(format!("ae-run-context-ro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let base = "schema=2\nsession_id=11111111-1111-4111-8111-111111111111\nseat.main=lead\nprofile.main=base\nagent_bin.main=claude\nlaunch_id.main=L1\n";
        let start = |proof| ContextStart {
            launch_id: "L1".to_owned(),
            proof,
            charter: None,
            voice: false,
            voice_added: false,
            rules: None,
            rules_notice: None,
            instructions: None,
            chat_style: false,
        };
        // The meta lock is a directory, so opening it fails for any user: the
        // clear cannot happen while the meta stays readable.
        let held = crate::store::open(&dir).meta_lock();
        std::fs::create_dir(&held).expect("a lock that cannot be opened");
        // Whatever the row says, the start goes on with one plain line about it.
        let goes_on = |proof, state: &str| {
            let mut err = Vec::new();
            let went = stamp_context(&dir, "main", &start(proof), &mut err).goes_on();
            let said = String::from_utf8(err).expect("utf-8");
            assert!(went, "{state} stopped the start: {said}");
            assert_eq!(said.lines().count(), 1, "{state}: one notice: {said}");
            assert!(
                said.contains("context.main") && said.contains("launching anyway"),
                "{state}: {said}"
            );
            assert!(!said.contains("relay"), "{state}: {said}");
        };
        for rows in [
            "context.main=1\n",
            "context.main=2\n",
            "context.main=\n",
            "context.main=0\n",
            "context.main=bogus\n",
            "context.main=1\ncontext.main=1\n",
            "context.main\n",
            "",
        ] {
            let meta = format!("{base}{rows}");
            for proof in [
                ContextProof::Withheld,
                ContextProof::Unstamped,
                ContextProof::Stamp(1),
            ] {
                std::fs::write(dir.join("meta"), &meta).expect("meta");
                goes_on(proof, &format!("{proof:?} over {rows:?}"));
                assert_eq!(
                    std::fs::read_to_string(dir.join("meta")).expect("meta"),
                    meta
                );
            }
        }
        // So does a start whose meta cannot be read to say.
        std::fs::remove_file(dir.join("meta")).expect("remove");
        std::fs::create_dir(dir.join("meta")).expect("a meta that cannot be read");
        goes_on(ContextProof::Unstamped, "an unreadable meta");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds and inspects a real session directory"
    )]
    fn a_start_records_its_instructions_for_its_launch_and_a_miss_never_stops_it() {
        let dir = std::env::temp_dir().join(format!("ae-run-instructions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let base = "schema=2\nsession_id=11111111-1111-4111-8111-111111111111\nseat.main=lead\nlaunch_id.main=L1\n";
        let wanted = instructions_fingerprint("the rendered instructions");
        let start = |launch: &str| ContextStart {
            launch_id: launch.to_owned(),
            proof: ContextProof::Unstamped,
            charter: None,
            voice: false,
            voice_added: false,
            rules: None,
            rules_notice: None,
            instructions: Some(wanted.clone()),
            chat_style: false,
        };
        std::fs::write(dir.join("meta"), base).expect("meta");
        let mut err = Vec::new();
        stamp_instructions(&dir, "main", &start("L1"), &mut err).expect("io");
        assert_eq!(String::from_utf8_lossy(&err), "");
        let meta = std::fs::read(dir.join("meta")).expect("meta");
        assert_eq!(
            crate::meta::instructions_held(&meta, "main", "L1"),
            Some(wanted.as_str())
        );
        // A start without a launch id records nothing.
        std::fs::write(dir.join("meta"), base).expect("meta");
        stamp_instructions(&dir, "main", &start(""), &mut err).expect("io");
        assert_eq!(String::from_utf8_lossy(&err), "");
        assert_eq!(
            std::fs::read_to_string(dir.join("meta")).expect("meta"),
            base
        );
        // A meta lock that cannot be opened: said, and the start goes on. The
        // first write left the lock file, so a directory takes its place.
        let lock = crate::store::open(&dir).meta_lock();
        let _ = std::fs::remove_file(&lock);
        std::fs::create_dir(&lock).expect("a lock that cannot be opened");
        stamp_instructions(&dir, "main", &start("L1"), &mut err).expect("io");
        let said = String::from_utf8(err).expect("utf-8");
        assert!(
            said.contains("could not record instructions.main"),
            "{said}"
        );
        assert!(said.contains("launching anyway"), "{said}");
        assert_eq!(
            std::fs::read_to_string(dir.join("meta")).expect("meta"),
            base
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stderr that takes nothing, and counts how often it was asked to.
    struct Rejecting(usize);

    impl Write for Rejecting {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            self.0 += 1;
            Err(std::io::Error::other("closed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("closed"))
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds and inspects a real session directory"
    )]
    fn a_chat_style_row_that_cannot_be_written_or_cleared_never_stops_the_start() {
        let dir = std::env::temp_dir().join(format!("ae-run-chat-style-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let base = "schema=2\nsession_id=11111111-1111-4111-8111-111111111111\nseat.main=lead\nlaunch_id.main=L1\n";
        let start = |launch: &str, chat_style| ContextStart {
            launch_id: launch.to_owned(),
            chat_style,
            ..ContextStart::default()
        };
        let meta = || std::fs::read(dir.join("meta")).expect("meta");
        let go = |start: ContextStart| {
            let mut err = Vec::new();
            stamp_chat_style(&dir, "main", &start, &mut err);
            String::from_utf8(err).expect("utf-8")
        };

        std::fs::write(dir.join("meta"), base).expect("meta");
        assert_eq!(go(start("L1", true)), "");
        let (style, own) = crate::meta::chat_style_proof(&meta(), "main").expect("the proof row");
        // Judged against ae's other SHA-256, not the function that wrote it.
        assert_eq!(
            style,
            crate::install::sha256_hex(crate::tracked::CHAT_REPLY_STYLE.as_bytes())
        );
        assert_eq!(
            (own.launch_id.as_str(), own.pid),
            ("L1", std::process::id())
        );
        // A start a later launch replaced changes nothing; a start that hands
        // no style takes the row away.
        let written = meta();
        assert_eq!(go(start("L0", false)), "");
        assert_eq!(meta(), written);
        assert_eq!(go(start("L1", false)), "");
        assert_eq!(meta(), base.as_bytes());

        // A meta lock that cannot be opened: said, and the start goes on,
        // whether the row was to be written or cleared.
        let lock = crate::store::open(&dir).meta_lock();
        let _ = std::fs::remove_file(&lock);
        std::fs::create_dir(&lock).expect("a lock that cannot be opened");
        for chat_style in [true, false] {
            let said = go(start("L1", chat_style));
            assert!(said.contains("could not record chat_style.main"), "{said}");
            assert!(said.contains("launching anyway"), "{said}");
            assert_eq!(meta(), base.as_bytes());
        }
        // Nor does a warning that cannot be said: the step returns.
        let mut closed = Rejecting(0);
        stamp_chat_style(&dir, "main", &start("L1", true), &mut closed);
        assert!(closed.0 > 0, "the warning was tried");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds a real session directory"
    )]
    fn only_a_start_that_hands_a_context_with_the_chat_style_plans_its_proof() {
        let root = std::env::temp_dir().join(format!("ae-run-chat-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("session");
        std::fs::create_dir_all(&dir).expect("scratch");
        let cfg = root.join("config");
        std::fs::write(
            &cfg,
            "[profiles]\nbase = \"claude\"\n\n[roster]\nlead = base\n\n[workspace]\nmain = lead\n",
        )
        .expect("a config");
        std::fs::write(
            dir.join("meta"),
            format!(
                "schema=2\nsession=chatplan\nwork_dir={}\nmode=local\nconfig={}\n\
                 seat.main=lead\nprofile.main=base\nagent_bin.main=claude\nlaunch_id.main=L1\n\
                 harness_session.main=11111111-1111-4111-8111-111111111111\n\
                 seat.spawned.0=scout\nprofile.spawned.0=base\nagent_bin.spawned.0=claude\nlaunch_id.spawned.0=L2\n\
                 harness_session.spawned.0=22222222-2222-4222-8222-222222222222\n",
                root.display(),
                cfg.display()
            ),
        )
        .expect("a meta");
        let planned = |slot: &str| {
            super::build(&dir, slot)
                .expect("the seat builds")
                .context_stamp
                .chat_style
        };
        assert!(planned("main"), "a lead's context has the chat turns block");
        assert!(!planned("spawned.0"), "a worker's context has none");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_a_release_asked_in_the_exec_environment_names_its_start() {
        use crate::toolversion::{Seen, Why};
        let plan = |clear: bool, unset: &[&str]| Plan {
            mode: Mode::Resume,
            tool: ToolKind::Codex,
            clear,
            unset: unset.iter().map(|name| (*name).to_owned()).collect(),
            set: vec![("CODEX_HOME".to_owned(), "/h".to_owned())],
            argv: ["codex", "-c", "tui.keymap.chat.interrupt_turn=esc"]
                .map(str::to_owned)
                .to_vec(),
            config_home_row: None,
            config_home_base_row: None,
            config_home_notice: None,
            model_notice: None,
            resume_notice: None,
            fresh: None,
            resume_dir: None,
            effort: None,
            effort_notice: None,
            variant_notice: None,
            launch: None,
            refusal: None,
            reference: None,
            birth: None,
            context_stamp: ContextStart::default(),
        };
        let release = Seen::Release("0.174.0".to_owned());
        // Every refusal is decided before `ps` is asked.
        for (plan, launch, seen) in [
            (plan(true, &[]), "L1", &release),
            (plan(false, &["PATH"]), "L1", &release),
            (plan(false, &[]), "", &release),
            (plan(false, &[]), "L1", &Seen::Unknown(Why::Timeout)),
            (
                Plan {
                    tool: ToolKind::Claude,
                    ..plan(false, &[])
                },
                "L1",
                &release,
            ),
            (
                Plan {
                    set: vec![("AE_VERSION".to_owned(), "v1".to_owned())],
                    ..plan(false, &[])
                },
                "L1",
                &release,
            ),
            (
                Plan {
                    argv: vec!["codex".to_owned()],
                    ..plan(false, &[])
                },
                "L1",
                &release,
            ),
        ] {
            assert_eq!(
                proof_start("worker.1", launch, &plan, seen),
                None,
                "{plan:?}"
            );
        }
        // An inherited `AE_VERSION` the question never gets is no exact question.
        assert!(exact_question(&plan(false, &[]), false));
        assert!(!exact_question(&plan(false, &[]), true));
        if env_lookup("AE_VERSION").is_some() {
            return;
        }
        // The exact environment names this process: `_run`'s pid is the tool's.
        let start = proof_start("worker.1", "L1", &plan(false, &[]), &release)
            .expect("ps names this process");
        let prefix = format!("worker.1:L1:{}:", std::process::id());
        let identity = start.strip_prefix(&prefix).unwrap_or_default();
        assert_eq!(
            crate::procs::start_identity(identity).as_deref(),
            Some(identity),
            "{start}"
        );
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds and inspects a real session directory"
    )]
    fn a_failed_launch_baseline_write_is_said_journaled_and_never_blocks_the_start() {
        let dir = std::env::temp_dir().join(format!("ae-run-baseline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        // A FOLLOWED start: the saved pair, and the previous start's baseline.
        let meta = "schema=2\nsession_id=11111111-1111-4111-8111-111111111111\nseat.main=lead\nprofile.main=base\nagent_bin.main=claude\nlaunch_id.main=L1\n\
                    observed_model.main=Opus 5.5\nobserved_model_pin.main=fable\nobserved_effort.main=high\nobserved_effort_pin.main=xhigh\n\
                    launched.main=main:L1:1\nlaunched_model.main=fable\nlaunched_effort.main=xhigh\n";
        std::fs::write(dir.join("meta"), meta).expect("meta");
        let followed = ["claude", "--model", "claude-opus-5-5", "--effort", "high"];
        let plan = |launch_id: &str| Plan {
            mode: Mode::Resume,
            tool: ToolKind::Claude,
            clear: false,
            unset: Vec::new(),
            set: Vec::new(),
            argv: followed.map(str::to_owned).to_vec(),
            config_home_row: None,
            config_home_base_row: None,
            config_home_notice: None,
            model_notice: None,
            resume_notice: None,
            fresh: None,
            resume_dir: None,
            effort: None,
            effort_notice: None,
            variant_notice: None,
            launch: Some(LaunchBaseline {
                session: "s".to_owned(),
                agent: "lead".to_owned(),
                tool: ToolKind::Claude,
                launch_id: launch_id.to_owned(),
                model: Some("claude-opus-5-5".to_owned()),
                effort: Some(crate::effort::Level::High),
            }),
            refusal: None,
            reference: None,
            birth: None,
            context_stamp: ContextStart::default(),
        };
        // A guard that no longer holds is the failure: said, journaled ONCE,
        // and Ok, so `run` goes on to exec the plan it built.
        let failing = plan("L2");
        let mut err = Vec::new();
        record_launch(&dir, "main", &failing, &mut err).expect("never in the start's way");
        assert_eq!(failing.argv, followed, "the followed pair still launches");
        let said = String::from_utf8(err).expect("utf-8");
        assert!(said.contains("launching anyway"), "{said}");
        assert_eq!(
            std::fs::read_to_string(dir.join("meta")).expect("meta"),
            meta
        );
        let journal = std::fs::read_to_string(dir.join("events.jsonl")).expect("journal");
        let events: Vec<_> = journal
            .lines()
            .map(|line| crate::events::Event::parse_line(line).expect("event"))
            .collect();
        assert_eq!(events.len(), 1, "{journal}");
        assert_eq!(events[0].action, BASELINE_FAILED);
        assert_eq!(events[0].actor, crate::watchdog::WATCHDOG_ACTOR);
        let start = format!("main:L2:{}", std::process::id());
        assert_eq!(events[0].reference.as_deref(), Some(start.as_str()));
        // The next cycle sees the followed pair under the OLD baseline: the
        // saved pair stands.
        let border = "─".repeat(64);
        let frame = format!("{border}\n❯\n{border}\n  🧠 Opus 5.5 (high)  📁 ae\n");
        let pins = crate::model_drift::Pins {
            model: Some("fable".to_owned()),
            effort: Some(crate::effort::Level::Xhigh),
        };
        crate::model_drift::observe(
            &dir,
            ("main", "lead"),
            ToolKind::Claude,
            &frame,
            "L1",
            &pins,
        )
        .expect("one cycle");
        let after = std::fs::read(dir.join("meta")).expect("meta");
        assert!(
            matches!(crate::meta::observed_pair(&after, "main"), crate::meta::Rows::Valid(pair) if pair.model == "Opus 5.5"),
            "{}",
            String::from_utf8_lossy(&after)
        );
        // The seat's own guard publishes all three rows, and says nothing.
        let mut err = Vec::new();
        record_launch(&dir, "main", &plan("L1"), &mut err).expect("published");
        assert!(err.is_empty());
        let text = std::fs::read(dir.join("meta")).expect("meta");
        let baseline = crate::meta::launched(&text, "main");
        assert!(
            matches!(&baseline, crate::meta::Rows::Valid(row) if row.start == format!("main:L1:{}", std::process::id())),
            "{baseline:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_future_config_home_refuses_parent_segments_and_dangling_links() {
        use std::os::unix::fs::symlink;

        let root =
            std::env::temp_dir().join(format!("ae-future-config-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("existing ancestor");
        let parent = crate::launch_cmd::Resolved::Path(root.join("missing/../account"));
        assert!(
            canonical_config_home(&parent)
                .expect_err("a parent segment in the missing tail refuses")
                .contains("'..'")
        );

        let dangling = root.join("dangling");
        symlink(root.join("absent-target"), &dangling).expect("dangling link");
        let linked = crate::launch_cmd::Resolved::Path(dangling.join("account"));
        assert!(
            canonical_config_home(&linked)
                .expect_err("a dangling link in the missing tail refuses")
                .contains("symbolic link")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_start_marker_that_cannot_be_published_is_an_error_not_a_shrug() {
        // Colead Z2 BLOCKER-2: the marker is the create-once discriminator, so
        // a failure to write it has to reach the caller rather than be shrugged
        // off into a seat that re-creates on its next run.
        use std::os::unix::fs::PermissionsExt as _;

        let dir = PathBuf::from(format!("/tmp/aemarker.{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        assert!(publish_marker(&started_marker(&dir, "main")).is_ok());
        std::fs::remove_file(started_marker(&dir, "main")).expect("the marker is there");

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555))
            .expect("a read-only fixture dir");
        let refused = publish_marker(&started_marker(&dir, "main"));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
            .expect("restored so the fixture can be removed");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(refused.is_err(), "an unwritable session directory refuses");
    }

    #[test]
    fn agy_resumes_by_conversation_and_falls_back_to_a_fresh_start() {
        // The pair, read directly rather than through a launch: agy has no
        // `--resume` at all, and its operator-facing session flags are stripped
        // off BOTH forms so nothing an operator pinned can stack with, or be
        // read instead of, the id ae is putting on. The fallback names
        // no conversation at all.
        let (exact, fallback) = resume_forms(
            "agy --conversation OLD -c --dangerously-skip-permissions",
            ToolKind::Agy,
            "u-9",
            crate::launch::PENDING,
        );
        assert_eq!(
            exact,
            "agy --dangerously-skip-permissions --conversation u-9"
        );
        assert_eq!(fallback, "agy --dangerously-skip-permissions");
        assert!(!exact.contains("OLD") && !fallback.contains("OLD"));
        assert!(!exact.contains("--resume"), "agy has no --resume: {exact}");
    }

    #[test]
    fn only_an_exact_resume_names_its_work_directory() {
        assert_eq!(
            super::resume_dir(Mode::Resume, true, "/w"),
            Some("/w".to_owned())
        );
        assert_eq!(super::resume_dir(Mode::Resume, false, "/w"), None);
        assert_eq!(super::resume_dir(Mode::Create, true, "/w"), None);
        assert_eq!(super::resume_dir(Mode::Create, false, "/w"), None);
    }

    #[test]
    fn a_fresh_or_fallback_plan_whose_profile_selects_a_conversation_holds_both_pins() {
        use crate::toolversion::Seen;
        let plan = |mode: Mode, argv: &[&str]| Plan {
            mode,
            tool: ToolKind::Codex,
            clear: false,
            unset: Vec::new(),
            set: vec![("CODEX_HOME".to_owned(), "/nonexistent-ae-home".to_owned())],
            argv: argv.iter().map(|word| (*word).to_owned()).collect(),
            config_home_row: None,
            config_home_base_row: None,
            config_home_notice: None,
            model_notice: None,
            resume_notice: None,
            fresh: None,
            resume_dir: None,
            effort: None,
            effort_notice: None,
            variant_notice: None,
            launch: None,
            refusal: None,
            reference: None,
            birth: None,
            context_stamp: ContextStart::default(),
        };
        let release = Seen::Release("0.177.4".to_owned());
        for (mode, argv) in [
            (Mode::Create, &["codex", "fork", "--last"][..]),
            (
                Mode::Create,
                &["codex", "-a", "never", "resume", "--last", "go on"][..],
            ),
            (Mode::Resume, &["codex", "resume", "--last"][..]),
            (Mode::Create, &["codex", "agents"][..]),
        ] {
            assert_eq!(
                steer::decide(
                    &release,
                    Some("main:L1:1:X".to_owned()),
                    &plan_layers(&plan(mode, argv))
                ),
                steer::Steer::Off("directory"),
                "{mode:?} {argv:?}"
            );
        }
    }

    #[test]
    fn a_codex_exact_resume_carries_its_config_overrides_after_the_resume_id() {
        // Measured on codex-cli 0.159.2 (`.local/batch-0930/effortkeep/`,
        // exec and TUI alike): a `-c key=value` written BEFORE `resume <id>` is
        // dropped when the conversation is resumed — the seat runs at
        // config.toml's `model_reasoning_effort`, not the profile's — while the
        // same word AFTER `resume <id>` is honored. The profile's `-c` words
        // therefore ride behind the id on the exact form; the fresh-start
        // fallback is a plain launch, where the root position works.
        let cmd = "codex --yolo -m gpt-6-astra -c model_reasoning_effort=xhigh";
        let (exact, fallback) = resume_forms(cmd, ToolKind::Codex, "u-9", crate::launch::PENDING);
        let (head, tail) = exact
            .split_once(" resume u-9")
            .expect("the exact form names the subcommand and the id");
        assert!(
            !head.contains("model_reasoning_effort"),
            "an effort override before `resume` is lost on resume: {exact}"
        );
        assert!(
            tail.contains("-c model_reasoning_effort=xhigh"),
            "the effort override must ride after `resume <id>`: {exact}"
        );
        assert_eq!(fallback, cmd, "a fresh start keeps the profile as written");
    }

    #[test]
    fn a_codex_resume_moves_every_config_pair_in_order_and_keeps_the_other_flags() {
        let cmd = "codex --yolo -m gpt-6-astra -c model_reasoning_effort=xhigh -c 'x=\"a  b\"' --config=y=1";
        let (exact, _) = resume_forms(cmd, ToolKind::Codex, "u-9", crate::launch::PENDING);
        assert_eq!(
            exact,
            "codex --yolo -m gpt-6-astra resume u-9 -c model_reasoning_effort=xhigh -c 'x=\"a  b\"' --config=y=1",
            "the pairs keep their order and their quoting, -m and --yolo keep their place"
        );
        let muse = "muse --provider meta --model muse-spark-1.3 --reasoning-effort max --yolo";
        let (exact, _) = resume_forms(muse, ToolKind::Muse, "u-9", crate::launch::PENDING);
        assert_eq!(
            exact,
            format!("{muse} resume u-9"),
            "muse honors either side"
        );
    }

    #[test]
    fn the_composed_codex_resume_puts_the_context_last_behind_the_overrides() {
        // `_run` composes the argv of every first resume and every relaunch, and
        // this is its only composer.
        let dir = std::env::temp_dir().join(format!("ae-run-resume-order-{}", std::process::id()));
        let seat = model_seat(
            "codex --yolo -m gpt-6-astra -c model_reasoning_effort=xhigh",
            ToolKind::Codex,
            None,
            None,
        );
        let composed = compose(&dir, "main", &seat, "ctx", Mode::Resume, true).expect("a line");
        let at = |needle: &str| composed.cmd.find(needle).expect(needle);
        assert!(at("-m gpt-6-astra") < at("resume sid"), "{}", composed.cmd);
        assert!(
            at("resume sid") < at("model_reasoning_effort=xhigh"),
            "{}",
            composed.cmd
        );
        assert!(
            at("model_reasoning_effort=xhigh") < at("developer_instructions="),
            "{}",
            composed.cmd
        );
    }

    #[test]
    fn an_unknown_tool_falls_back_to_the_stripped_command() {
        // The None form preserves the command for the exact half, but its
        // fallback is the stripped fresh start like every other tool's —
        // nothing an operator pinned is resumed from.
        let (exact, fallback) = resume_forms(
            "mystery --resume OLD --continue --flag",
            ToolKind::Unknown,
            "u-9",
            crate::launch::PENDING,
        );
        assert_eq!(exact, "mystery --resume OLD --continue --flag");
        assert_eq!(fallback, "mystery --flag");
    }

    #[test]
    fn dropping_the_recorded_mint_leaves_an_unnamed_command() {
        let words = |list: &[&str]| {
            list.iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>()
        };
        let argv = words(&[
            "/bin/claude",
            "--flag",
            "--session-id",
            "0199c0de-aaaa-4890-abcd-ef0123456789",
            "--append-system-prompt",
            "ctx",
        ]);
        assert_eq!(
            drop_recorded_mint(&argv),
            words(&["/bin/claude", "--flag", "--append-system-prompt", "ctx"]),
            "the mint pair is gone, the rest untouched"
        );
        let bare = words(&["/bin/agy", "--flag"]);
        assert_eq!(drop_recorded_mint(&bare), bare, "no mint, no change");
    }

    #[test]
    fn the_context_route_names_what_a_restart_can_record() {
        for tool in [
            ToolKind::Claude,
            ToolKind::Codex,
            ToolKind::Gemini,
            ToolKind::Grok,
        ] {
            assert_eq!(
                context_route(tool),
                ContextRoute::Resume,
                "{}",
                tool.as_str()
            );
        }
        assert_eq!(context_route(ToolKind::Muse), ContextRoute::FreshOnly);
        assert_eq!(context_route(ToolKind::Unknown), ContextRoute::NoChannel);
    }

    #[test]
    fn a_subcommand_exact_resume_keeps_no_positional_context_turn() {
        // Muse's `resume <uuid>` parses no positional: its exact resume drops
        // the turn, while its fallback starts a FRESH conversation and keeps
        // it. Every other tool's exact resume keeps its own turn.
        assert!(!resume_keeps_context(ToolKind::Muse, true));
        assert!(resume_keeps_context(ToolKind::Muse, false));
        for tool in [
            ToolKind::Claude,
            ToolKind::Codex,
            ToolKind::Gemini,
            ToolKind::Agy,
            ToolKind::Grok,
            ToolKind::OpenCode,
            ToolKind::Unknown,
        ] {
            assert!(resume_keeps_context(tool, true), "{}", tool.as_str());
            assert!(resume_keeps_context(tool, false), "{}", tool.as_str());
        }
    }

    #[test]
    fn a_missing_id_is_the_only_thing_that_makes_a_seat_unresumable_without_a_probe() {
        // No probe exists for these three, and that is not evidence of
        // absence: the recorded id is still this seat's own conversation.
        for tool in [ToolKind::Gemini, ToolKind::Grok, ToolKind::OpenCode] {
            assert!(
                resumable(tool, "3f2a-1", &crate::launch_cmd::Resolved::Absent),
                "{}",
                tool.as_str()
            );
            assert!(
                !resumable(tool, "pending", &crate::launch_cmd::Resolved::Absent),
                "{}",
                tool.as_str()
            );
            assert!(
                !resumable(tool, "", &crate::launch_cmd::Resolved::Absent),
                "{}",
                tool.as_str()
            );
        }
        // A tool ae CAN probe still has to pass it, and a `pending` id never
        // reaches the probe at all.
        assert!(!resumable(
            ToolKind::Claude,
            "pending",
            &crate::launch_cmd::Resolved::Absent
        ));
        assert!(!resumable(
            ToolKind::Codex,
            "",
            &crate::launch_cmd::Resolved::Absent
        ));
    }

    fn model_seat(
        command: &str,
        tool: ToolKind,
        observed: Option<&str>,
        pin: Option<&str>,
    ) -> Seat {
        Seat {
            session: "s".to_owned(),
            work_dir: "/w".to_owned(),
            dir_source: crate::meta::SeatProvenance::Inherited,
            config_files: Vec::new(),
            command: crate::config::IdentityConfig::resolved_snapshot(command),
            tool,
            harness_session: "sid".to_owned(),
            launch_id: "L1".to_owned(),
            config_home: crate::meta::RecordedConfigHome::Missing,
            tier: None,
            slim: None,
            config_home_base: crate::meta::RecordedConfigHomeBase::Missing,
            agent: "lead".to_owned(),
            observed: observed.map_or(crate::meta::Rows::Absent, |model| {
                crate::meta::Rows::Valid(crate::meta::ObservedPair {
                    model: model.to_owned(),
                    model_pin: pin.map(str::to_owned),
                    effort: None,
                })
            }),
            identity_global: None,
            identity_local: None,
            recorded_tool: tool,
        }
    }

    /// A store the probe could not look into leaves the resumed conversation
    /// unnamed: only a conversation this start opened itself is a fresh one.
    #[test]
    fn a_start_names_its_conversation_only_as_far_as_the_probe_saw_it() {
        let seat = model_seat("claude", ToolKind::Claude, None, None);
        for (probe, conversation) in [
            (None, proof::Conversation::Fresh),
            (Some(Probe::NotFound), proof::Conversation::Fresh),
            (Some(Probe::Found), proof::Conversation::Found),
            (Some(Probe::Unprobed), proof::Conversation::Unnamed),
        ] {
            let start = instructions_start(
                &seat,
                "S".to_owned(),
                &crate::meta::RecordedConfigHome::Missing,
                ("sid", probe),
                (None, None),
            );
            assert_eq!(start.conversation, conversation, "{probe:?}");
        }
    }

    /// A strict resume record binds ONE conversation to the two launches a move
    /// named. A later start of the same conversation under any other launch is
    /// an ordinary start, so a record left behind never turns it strict.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture publishes the very record the strict resume reads"
    )]
    fn a_strict_record_for_other_launches_leaves_a_normal_start_alone() {
        let dir = std::env::temp_dir().join(format!("ae-must-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let seat = model_seat("claude", ToolKind::Claude, None, None);
        let marker = must_resume_marker(&dir, "main");
        std::fs::write(&marker, "sid L0\nsid L9\n").expect("a record for other launches");
        assert_eq!(
            must_resume(&dir, "main", &seat, Mode::Create, None),
            Ok(()),
            "launch L1 is named by no line"
        );
        assert_eq!(
            must_resume(&dir, "main", &seat, Mode::Resume, Some(Probe::NotFound)),
            Ok(()),
            "nor does a failed resume of L1 turn strict"
        );
        std::fs::write(&marker, "sid L0\nsid L1\n").expect("a record naming this launch");
        let refused = must_resume(&dir, "main", &seat, Mode::Create, None)
            .expect_err("the launch a move named starts only on its conversation");
        assert!(refused.contains("refusing a fresh start"), "{refused}");
        // A profile edited to another harness probes another store for the
        // same id: even a proven resume there is no resume of this conversation.
        let edited = Seat {
            recorded_tool: ToolKind::Codex,
            ..model_seat("claude", ToolKind::Claude, None, None)
        };
        let refused = must_resume(&dir, "main", &edited, Mode::Resume, Some(Probe::Found))
            .expect_err("a changed harness never satisfies the record");
        assert!(refused.contains("not the recorded codex"), "{refused}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The identity config a follow case reads, published under a name of its
    /// own so the cases cannot collide.
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture publishes the very config file the lookup must read"
    )]
    fn follow_config(tag: &str, text: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("ae-follow-{tag}-{}.config", std::process::id()));
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, text).expect("a config fixture");
        path
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds the state root shape the exclusion is decided from"
    )]
    fn the_identity_pair_is_what_read_seat_always_computed() {
        // The ONE owner must answer exactly what read_seat's own inline
        // computation answered: the global file only when the row is non-empty,
        // and the local overlay dropped ONLY for the dedicated orchestrator's
        // seat overlay. A reporting surface asks this same function, so it
        // cannot promise a follow from a file the next start will not read.
        let root = std::env::temp_dir().join(format!("ae-idpair-{}", std::process::id()));
        let dir = root.join("sessions").join("s");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        let overlay = root.join("orchestrator.config");
        let ordinary = root.join("workspace.config");
        for (local_row, keeps) in [(&overlay, false), (&ordinary, true)] {
            std::fs::write(
                dir.join("meta"),
                format!("schema=2\nlocal_config={}\n", local_row.display()),
            )
            .expect("meta");
            let resolved = crate::config::local_overlay(&dir, "");
            let (global, local) = identity_config_pair(&dir, resolved.as_deref(), "/etc/ae.config");
            assert_eq!(global.as_deref(), Some(Path::new("/etc/ae.config")));
            assert_eq!(
                local.is_some(),
                keeps,
                "{}: the orchestrator seat overlay is the ONE exclusion",
                local_row.display()
            );
        }
        let (global, _) = identity_config_pair(&dir, None, "");
        assert_eq!(
            global, None,
            "an empty config row is no file, never a guess"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    const FOLLOW_SEAT: &str =
        "claude --permission-mode bypassPermissions --model fable --effort xhigh";

    fn following_seat(tag: &str, text: &str, observed: &str) -> Seat {
        let mut seat = model_seat(FOLLOW_SEAT, ToolKind::Claude, Some(observed), Some("fable"));
        seat.identity_global = Some(follow_config(tag, text));
        seat
    }

    #[test]
    fn a_recorded_manual_model_is_rewritten_into_the_resume_command() {
        let dir = std::env::temp_dir().join(format!("ae-run-model-{}", std::process::id()));
        let mut seat = model_seat(
            "codex --yolo -m gpt-5.6-sol -c model_reasoning_effort=xhigh",
            ToolKind::Codex,
            Some("gpt-6-astra"),
            Some("gpt-5.6-sol"),
        );
        let notice = apply_observed_model(&dir, "main", &mut seat)
            .0
            .expect("a notice");
        assert!(notice.contains("preserved"), "{notice}");
        assert_eq!(
            seat.command.as_str(),
            "codex --yolo -m gpt-6-astra -c model_reasoning_effort=xhigh"
        );
    }

    /// An inventory with no Opus row: the follow has nothing to answer with.
    const FOLLOW_NONE: &str = "[clients]\nclaude = claude\n\n[profiles]\nfablex = \"claude --permission-mode bypassPermissions --model fable --effort xhigh\"\n";
    /// The same inventory plus the row whose pin `Opus 5 (1M context)` satisfies.
    const FOLLOW_ONE: &str = "[clients]\nclaude = claude\n\n[profiles]\nfablex = \"claude --permission-mode bypassPermissions --model fable --effort xhigh\"\nopus5x = \"claude --permission-mode bypassPermissions --model claude-opus-5 --effort xhigh\"\nopus5 = \"claude --permission-mode bypassPermissions --model claude-opus-5 --effort xhigh\"\n";
    /// Two spellings of that model: ae refuses rather than choose.
    const FOLLOW_TWO: &str = "[clients]\nclaude = claude\n\n[profiles]\nfablex = \"claude --permission-mode bypassPermissions --model fable --effort xhigh\"\nopus5x = \"claude --permission-mode bypassPermissions --model claude-opus-5 --effort xhigh\"\nopusalt = \"claude --permission-mode bypassPermissions --model opus-5 --effort xhigh\"\n";

    #[test]
    fn a_claude_label_follows_the_configured_pin_that_label_satisfies() {
        // The Claude footer yields a DISPLAY label ("Opus 5 (1M context)"), never
        // a value `--model` takes — so the LABEL never becomes an argv word. The
        // operator's own `[profiles]` block spells that model as
        // `claude-opus-5`, and THAT is what the resume runs.
        let dir = std::env::temp_dir().join(format!("ae-run-model-follow-{}", std::process::id()));
        let mut seat = following_seat("one", FOLLOW_ONE, "Opus 5 (1M context)");
        let notice = apply_observed_model(&dir, "main", &mut seat)
            .0
            .expect("a notice");
        assert!(notice.contains("preserved"), "{notice}");
        assert!(notice.contains("claude-opus-5"), "{notice}");
        assert_eq!(
            seat.command.as_str(),
            "claude --permission-mode bypassPermissions --model claude-opus-5 --effort xhigh",
            "only the model VALUE moves — the account, the mode and the effort are kept"
        );
        assert!(
            !seat.command.as_str().contains("Opus 5"),
            "the display label must never become an argv word: {}",
            seat.command.as_str()
        );
    }

    /// "was retired" is a claim about the meta, so it is pinned against one: the
    /// rows must be GONE. A retirement naming the wrong tool is refused by the
    /// guarded writer, and no nonexistent-directory fixture can see that.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds the meta the guarded writer proves itself against"
    )]
    fn a_retired_pair_is_actually_removed_from_the_meta() {
        let dir = std::env::temp_dir().join(format!("ae-run-model-retire-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture dir");
        std::fs::write(
            dir.join("meta"),
            "meta_version=3\nseat.main=lead\nagent_bin.main=codex\nlaunch_id.main=L1\n\
             observed_model.main=gpt-6-astra\nobserved_model_pin.main=fable\n",
        )
        .expect("a meta");
        // The profile was edited codex -> claude and kept its pin, so the flip arm
        // fires while `agent_bin` still names codex.
        let mut seat = Seat {
            recorded_tool: ToolKind::Codex,
            ..model_seat(
                "claude --model fable",
                ToolKind::Claude,
                Some("gpt-6-astra"),
                Some("fable"),
            )
        };
        let notice = apply_observed_model(&dir, "main", &mut seat)
            .0
            .expect("a notice");
        assert!(notice.contains("was retired"), "{notice}");
        let after = std::fs::read_to_string(dir.join("meta")).expect("the meta");
        assert!(
            !after.contains("observed_model"),
            "the notice claimed a retirement the meta did not get: {after}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The rebuild behind `ae start` can leave the recorded-binary comparison
    /// SATISFIED — both sides say claude — while the value is still the flipped
    /// tool's. `claude-opus-5` is a pin spelling, never a label claude's footer
    /// draws, and a configured profile pins exactly it, so the lookup would
    /// succeed and the bare-id guard would wave it through.
    #[test]
    fn a_rebuild_that_erases_the_recorded_flip_cannot_smuggle_the_value_through() {
        let dir = std::env::temp_dir().join(format!("ae-run-model-erased-{}", std::process::id()));
        let mut seat = following_seat("erased", FOLLOW_ONE, "claude-opus-5");
        assert_eq!(
            seat.recorded_tool, seat.tool,
            "the rebuild left them agreeing"
        );
        let notice = apply_observed_model(&dir, "main", &mut seat)
            .0
            .expect("a notice");
        assert!(notice.contains("was retired"), "{notice}");
        assert!(
            notice.contains("observed under another harness"),
            "{notice}"
        );
        assert_eq!(
            seat.command.as_str(),
            FOLLOW_SEAT,
            "a value from another harness never reaches this one's argv"
        );
    }

    #[test]
    fn a_claude_label_no_profile_pins_stays_report_only_and_says_which_refusal() {
        // EXPECTATION UPDATE of the old
        // `a_recorded_claude_label_is_reported_but_never_reaches_the_resume_command`:
        // report-only is now the REFUSAL arm, not the whole story, and each
        // refusal names itself.
        let dir = std::env::temp_dir().join(format!("ae-run-model-label-{}", std::process::id()));
        for (tag, config, want) in [
            ("none", FOLLOW_NONE, "no profile for Opus 5 (1M context)"),
            ("two", FOLLOW_TWO, "ambiguous (claude-opus-5, opus-5)"),
        ] {
            let mut seat = following_seat(tag, config, "Opus 5 (1M context)");
            let notice = apply_observed_model(&dir, "main", &mut seat)
                .0
                .expect("a notice");
            assert!(notice.contains("REPORT ONLY"), "{notice}");
            assert!(notice.contains(want), "{notice}");
            assert!(!notice.contains("preserved"), "{notice}");
            assert_eq!(
                seat.command.as_str(),
                FOLLOW_SEAT,
                "a refusal leaves the resume byte-identical to what it always was"
            );
        }
    }

    /// The recorded observation is stale and its provenance still names the
    /// PREDECESSOR tool: the pair is retired and the profile wins. This is the
    /// structural half of the tool-flip guard — the value is a bare id that no
    /// vocabulary check could reject, so only `agent_bin` can settle it.
    #[test]
    fn a_replayable_observation_never_crosses_a_tool_flip() {
        let dir = std::env::temp_dir().join(format!("ae-run-model-prov-{}", std::process::id()));
        // The navigator's case: codex -> grok keeping the pin. `gpt-6-astra` is a
        // bare word, so the value guard cannot see it; grok's empty flag set is a
        // SECOND independent refusal, which is why provenance is pinned here
        // rather than left to the adapter table that happens to stop it today.
        let mut seat = Seat {
            recorded_tool: ToolKind::Codex,
            ..model_seat(
                "grok --model grok-4.6",
                ToolKind::Grok,
                Some("gpt-6-astra"),
                Some("grok-4.6"),
            )
        };
        let notice = apply_observed_model(&dir, "main", &mut seat)
            .0
            .expect("a notice");
        assert!(notice.contains("was retired"), "{notice}");
        assert!(notice.contains("observed under codex"), "{notice}");
        assert!(notice.contains("now launches grok"), "{notice}");
        assert_eq!(seat.command.as_str(), "grok --model grok-4.6");
        // And the flip INTO a replayable adapter, where the recency gate passes
        // and the injection would otherwise happen.
        let mut seat = Seat {
            recorded_tool: ToolKind::Claude,
            ..model_seat(
                "codex --yolo -m fable",
                ToolKind::Codex,
                Some("fable-5-1"),
                Some("fable"),
            )
        };
        let notice = apply_observed_model(&dir, "main", &mut seat)
            .0
            .expect("a notice");
        assert!(notice.contains("was retired"), "{notice}");
        assert_eq!(
            seat.command.as_str(),
            "codex --yolo -m fable",
            "a model observed under another harness is never replayed into this one"
        );
    }

    #[test]
    fn a_value_no_adapter_could_take_is_refused_even_when_no_guard_can_place_it() {
        // The LAST backstop. A value that is neither one of claude's closed
        // labels nor a bare harness id cannot be attributed to any harness, so
        // neither provenance nor vocabulary can retire it — and it must still
        // never be quoted into an argv word.
        let dir = std::env::temp_dir().join(format!("ae-run-model-opaque-{}", std::process::id()));
        let mut seat = model_seat(
            "codex --yolo -m fable",
            ToolKind::Codex,
            Some("Sonnet 9 (preview)"),
            Some("fable"),
        );
        let notice = apply_observed_model(&dir, "main", &mut seat)
            .0
            .expect("a notice");
        assert!(notice.contains("REPORT ONLY"), "{notice}");
        assert!(notice.contains("display label"), "{notice}");
        assert_eq!(
            seat.command.as_str(),
            "codex --yolo -m fable",
            "no adapter takes a value its own flag could not spell"
        );
    }

    #[test]
    fn a_changed_profile_pin_retires_the_observation_and_wins() {
        let dir = std::env::temp_dir().join(format!("ae-run-model-pin-{}", std::process::id()));
        let mut seat = model_seat(
            "codex --yolo -m gpt-5.6-terra -c model_reasoning_effort=xhigh",
            ToolKind::Codex,
            Some("gpt-6-astra"),
            Some("gpt-5.6-sol"),
        );
        let notice = apply_observed_model(&dir, "main", &mut seat)
            .0
            .expect("a notice");
        assert!(notice.contains("retired"), "{notice}");
        assert_eq!(
            seat.command.as_str(),
            "codex --yolo -m gpt-5.6-terra -c model_reasoning_effort=xhigh",
            "the newer profile edit is what runs"
        );
    }

    #[test]
    fn a_pinless_profile_reports_the_observation_without_appending_a_flag() {
        let dir = std::env::temp_dir().join(format!("ae-run-model-pinless-{}", std::process::id()));
        let mut seat = model_seat("codex --yolo", ToolKind::Codex, Some("gpt-6-astra"), None);
        let notice = apply_observed_model(&dir, "main", &mut seat)
            .0
            .expect("a notice");
        assert!(notice.contains("REPORT ONLY"), "{notice}");
        assert_eq!(seat.command.as_str(), "codex --yolo");
    }

    #[test]
    fn an_observation_equal_to_the_pin_says_nothing_and_touches_nothing() {
        let dir = std::env::temp_dir().join(format!("ae-run-model-equal-{}", std::process::id()));
        let mut seat = model_seat(
            "codex --yolo -m gpt-5.6-sol -c model_reasoning_effort=xhigh",
            ToolKind::Codex,
            Some("gpt-5.6-sol"),
            Some("gpt-5.6-sol"),
        );
        assert!(apply_observed_model(&dir, "main", &mut seat).0.is_none());
        assert_eq!(
            seat.command.as_str(),
            "codex --yolo -m gpt-5.6-sol -c model_reasoning_effort=xhigh"
        );
    }

    /// The next start of a Codex seat that ran before on `profile`, once its pane
    /// was seen on `observed` while that profile pinned `gpt-5.6-sol`.
    fn resumed_plan(tag: &str, profile: &str, observed: &str) -> std::io::Result<Plan> {
        let root = std::env::temp_dir().join(format!("ae-observed-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, store) = (root.join("s"), root.join("store/sessions"));
        std::fs::create_dir_all(&dir)?;
        std::fs::create_dir_all(&store)?;
        std::fs::write(store.join("rollout-u-1.jsonl"), "{}\n")?;
        let at = std::fs::canonicalize(&root)?.display().to_string();
        std::fs::write(super::started_marker(&dir, "main"), "1")?;
        let config = format!(
            "[clients]\nwork = codex config_home={at}/store\n[profiles]\np = \"{profile}\"\n"
        );
        std::fs::write(root.join("config"), config)?;
        let meta = format!(
            "session=s\nwork_dir={at}\norigin={at}\nconfig={at}/config\nseat.main=lead\n\
             profile.main=p\nagent_bin.main=codex\nharness_session.main=u-1\n\
             config_home.main={at}/store\nobserved_model.main={observed}\n\
             observed_model_pin.main=gpt-5.6-sol\n"
        );
        std::fs::write(dir.join("meta"), meta)?;
        let plan = super::build(&dir, "main").map_err(std::io::Error::other);
        let _ = std::fs::remove_dir_all(&root);
        plan
    }

    /// A model switched by hand moves the model alone, whichever way the profile spells its flag.
    #[test]
    fn a_resume_on_an_observed_model_keeps_what_the_profile_assigns() {
        let note = format!("{}/a  b", env_lookup("HOME").unwrap_or_default());
        let kept = Some(("NOTE".to_owned(), note));
        let seen = ["-m gpt-5.6-sol", "--model=gpt-5.6-sol"].map(|flag| {
            let profile = format!("NOTE=\"$HOME/a  b\" work {flag} -c 'x=\"c  d\"'");
            let plan = resumed_plan("moved", &profile, "gpt-6-astra").expect("setup: a plan");
            let words = ["gpt-6-astra", "resume", "u-1", "-c", "x=\"c  d\""];
            assert_eq!(plan.argv[2..7], words, "setup: {flag}");
            let found = plan.set.into_iter().find(|(name, _)| name == "NOTE");
            (found, plan.config_home_notice.is_none())
        });
        assert_eq!(seen, [(kept.clone(), true), (kept, true)]);
    }

    /// Two resumes that keep it already: an `env` head, and a model that never moved.
    #[test]
    fn an_env_head_and_an_unmoved_model_keep_what_the_profile_assigns() {
        let note = format!("{}/a  b", env_lookup("HOME").unwrap_or_default());
        for (head, observed) in [("env ", "gpt-6-astra"), ("", "gpt-5.6-sol")] {
            let profile = format!("{head}NOTE=\"$HOME/a  b\" work -m gpt-5.6-sol");
            let plan = resumed_plan("kept", &profile, observed).expect("setup: a plan");
            assert_eq!(plan.argv[2..5], [observed, "resume", "u-1"], "{head}");
            assert_eq!(plan.set[0], ("NOTE".to_owned(), note.clone()), "{head}");
            assert_eq!(plan.config_home_notice, None, "{head}");
        }
    }

    /// A snapshot-less `_run` honors the recorded label: the composed argv
    /// runs the override binary, and a healthy override seat says nothing —
    /// the retention notice fires only when the current config genuinely
    /// points elsewhere.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test fixture stages a session dir, a config and a store"
    )]
    fn a_snapshot_less_run_honors_the_recorded_client_silently() {
        let root = std::env::temp_dir().join(format!("ae-run-client-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("sessions").join("noted");
        let store = root.join("store");
        std::fs::create_dir_all(&dir).expect("a session dir");
        std::fs::create_dir_all(root.join("work")).expect("a recorded work dir");
        std::fs::create_dir_all(&store).expect("an override store");
        // `_run` canonicalizes before it compares (`/tmp` is a symlink on
        // macOS), so the fixture records the canonical spelling too.
        let store = std::fs::canonicalize(&store).expect("a canonical store");
        // Two paths, one known basename: the argv tells which side composed.
        for side in ["a", "b"] {
            let side_dir = root.join(side);
            std::fs::create_dir_all(&side_dir).expect("a side dir");
            std::fs::write(side_dir.join("claude"), "").expect("a side binary");
        }
        let cfg = root.join("config");
        std::fs::write(
            &cfg,
            format!(
                "[clients]\n\
                 claude = {}/a/claude\n\
                 cc-work = {}/b/claude config_home={}\n\
                 \n\
                 [profiles]\n\
                 fablex = \"claude --model fable\"\n\
                 \n\
                 [roster]\n\
                 lead = fablex\n\
                 \n\
                 [workspace]\n\
                 main = lead\n",
                root.display(),
                root.display(),
                store.display()
            ),
        )
        .expect("a config");
        std::fs::write(
            dir.join("meta"),
            format!(
                "schema=2\n\
                 session=noted\n\
                 work_dir={}/work\n\
                 origin={}/origin\n\
                 config={}\n\
                 seat.main=lead\n\
                 profile.main=fablex\n\
                 client.main=cc-work\n\
                 agent_bin.main=claude\n\
                 config_home.main={}\n",
                root.display(),
                root.display(),
                cfg.display(),
                store.display()
            ),
        )
        .expect("a meta");
        std::fs::write(dir.join("launch.main.started"), "1").expect("a start marker");
        let plan = super::build(&dir, "main").expect("the seat builds");
        let b = root.join("b").join("claude").display().to_string();
        let a = root.join("a").join("claude").display().to_string();
        assert!(
            plan.argv.iter().any(|word| word == &b),
            "the override binary is execed: {:?}",
            plan.argv
        );
        assert!(
            !plan.argv.iter().any(|word| word == &a),
            "the default binary is gone: {:?}",
            plan.argv
        );
        assert_eq!(
            plan.config_home_notice, None,
            "a healthy override seat says nothing"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // ---- the pane line's head (#131) ---------------------------------------

    #[test]
    fn pane_head_names_the_link_only_when_installed_and_present() {
        use crate::shape::Shape;
        // A FILE stands in for the link: presence is the property (`path_exists` follows links).
        let root = |tag: &str, with_link: bool| {
            let root = std::env::temp_dir().join(format!("ae-head-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            if with_link {
                let link = root.join(".local/bin/ae");
                std::fs::create_dir_all(link.parent().expect("parent")).expect("bin");
                std::fs::write(&link, "link").expect("link");
            }
            root
        };
        let r0 = root("plain", true);
        let r1 = root("nolink", false);
        let r2 = root("a b", true);
        let installed = |r: &Path| Shape::Installed {
            home: r.join(".ae"),
            version_dir: r.join(".ae/versions/2026.9.100"),
            version: "2026.9.100".to_owned(),
        };
        let core = |r: &Path| r.join(".ae/versions/2026.9.100/ae-core");
        let link = |r: &Path| r.join(".local/bin/ae");
        let dir = Path::new("/s/tg1");
        // (shape, core, head): the link when installed AND present, else the core;
        // `Displaced` is shape arithmetic, the spaced HOME proves quoting.
        let displaced = Shape::Displaced {
            home: r0.join(".ae"),
            declared: "/elsewhere".into(),
        };
        for (shape, core, head, uses_installed_head) in [
            (installed(&r0), core(&r0), link(&r0), true),
            (installed(&r1), core(&r1), core(&r1), false),
            (Shape::Checkout, core(&r1), core(&r1), false),
            (displaced, core(&r0), link(&r0), false),
            (installed(&r2), core(&r2), link(&r2), true),
        ] {
            assert_eq!(has_installed_pane_head_for(&shape), uses_installed_head);
            let got = pane_command_for(&shape, &core, dir, "spawned.0");
            let want = format!("'{}' _run '/s/tg1' 'spawned.0'", head.display());
            assert_eq!(got, want);
        }
        // The snapshot carries the same head: one owner serves both variants.
        let s0 = installed(&r0);
        let c0 = core(&r0);
        let head0 = format!("'{}' _run ", link(&r0).display());
        let snap = pane_command_with_snapshot_for(&s0, &c0, dir, "spawned.0", "x");
        assert!(snap.starts_with(&head0), "{snap}");
        // The installed name the launch wait compares against. (A real checkout
        // launches as `ae` too, so the checkout wait is unchanged.)
        let launched = pane_head_for(&s0, &c0);
        assert_eq!(launched.file_name(), Some(std::ffi::OsStr::new("ae")));
        for r in [&r0, &r1, &r2] {
            let _ = std::fs::remove_dir_all(r);
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds and inspects a real session directory"
    )]
    fn only_the_settings_pair_ae_appended_proves_the_voice_launch() {
        let dir = std::env::temp_dir().join(format!("ae-run-voice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let base = "schema=2\nsession_id=11111111-1111-4111-8111-111111111111\nseat.main=lead\nprofile.main=base\nagent_bin.main=claude\nlaunch_id.main=L1\n";
        let plan = |argv: Vec<String>, context_stamp: ContextStart| Plan {
            mode: Mode::Create,
            tool: ToolKind::Claude,
            clear: false,
            unset: Vec::new(),
            set: Vec::new(),
            argv,
            config_home_row: None,
            config_home_base_row: None,
            config_home_notice: None,
            model_notice: None,
            resume_notice: None,
            fresh: None,
            resume_dir: None,
            effort: None,
            effort_notice: None,
            variant_notice: None,
            launch: None,
            refusal: None,
            reference: None,
            birth: None,
            context_stamp,
        };
        let proved = |plan: &Plan| {
            std::fs::write(dir.join("meta"), base).expect("meta");
            let mut err = Vec::new();
            stamp_voice(&dir, "main", plan, &mut err).expect("never in the start's way");
            crate::meta::voice_proved(&std::fs::read(dir.join("meta")).expect("meta"), "main")
        };
        // The profile already passes ae's exact bytes: ae appends nothing, so
        // the argv alone looks like ae's layer, and it still proves nothing.
        let user = vec![
            "claude".to_owned(),
            "--settings".to_owned(),
            VOICE_SETTINGS.to_owned(),
        ];
        let unadded = ContextStart {
            launch_id: "L1".to_owned(),
            voice: true,
            ..ContextStart::default()
        };
        assert!(voice_settings_held(&user));
        assert!(!proved(&plan(user, unadded)), "a user's copy of ae's bytes");
        // The pair ae appends proves the launch; the same pair on another
        // tool does not.
        let mut ours = vec!["claude".to_owned()];
        let added = ContextStart {
            launch_id: "L1".to_owned(),
            voice: true,
            voice_added: add_voice_settings(&mut ours, true),
            ..ContextStart::default()
        };
        assert!(proved(&plan(ours.clone(), added.clone())), "ae's own pair");
        let codex = Plan {
            tool: ToolKind::Codex,
            ..plan(ours, added)
        };
        assert!(!proved(&codex), "only a Claude start");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_voice_settings_ride_only_an_argv_without_its_own_settings_layer() {
        let words = |list: &[&str]| {
            list.iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>()
        };
        let mut plain = words(&["claude", "--model", "m"]);
        assert!(add_voice_settings(&mut plain, true));
        assert_eq!(
            plain,
            words(&["claude", "--model", "m", "--settings", VOICE_SETTINGS])
        );
        assert!(voice_settings_held(&plain));
        for own in [
            words(&["claude", "--settings", "/u/s.json"]),
            words(&["claude", "--settings=/u/s.json"]),
        ] {
            let mut argv = own.clone();
            assert!(!add_voice_settings(&mut argv, true));
            assert_eq!(argv, own, "the user's settings layer stays alone");
            assert!(!voice_settings_held(&argv), "and proves no voice launch");
        }
        let twice = words(&["claude", "--settings", VOICE_SETTINGS, "--settings", "{}"]);
        assert!(!voice_settings_held(&twice), "a later layer would win");
        assert!(!voice_settings_held(&words(&["claude", "--settings"])));
        assert!(!voice_settings_held(&words(&[
            "claude",
            "--settings",
            "{}"
        ])));
        assert!(
            !settings_flag("--settingsx") && settings_flag("--settings=x"),
            "only the flag itself counts"
        );
    }
}
