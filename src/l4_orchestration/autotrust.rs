//! `auto_trust`: the ONE prompt ae may answer — a tool's MEASURED folder-trust
//! block, for the seat's own recorded folder, at most once per tool start.
//!
//! [`crate::watchdog::human_prompt_class`] sees the block and
//! [`crate::deliver::answer_trust`] presses the keys. This module owns what
//! both rest on: the proof that the pane is the seat's and the folder its own,
//! the episode, the strict journal read and the records. An episode is one
//! tool start, `<slot>:<launch_id>:<tool pid>`: `_run` execs the tool, so its
//! pid is the start, and two live starts never share one.

use std::path::{Path, PathBuf};

use crate::attention::Reason;
use crate::events::{AlertMeaning, Event};
use crate::inventory::ServerId;
use crate::procs::{Proc, outer_tool as tool_pid};
use crate::store::SourceRead;
use crate::time::Timestamp;
use crate::tmux::{ObservedViewer, OptionReading};
use crate::watchdog::{TrustSighting, TrustVariant, WATCHDOG_ACTOR};

/// Reserves one tool start before its first key. The reservation ALONE spends
/// the start: whatever follows, no second attempt is made for it.
pub const RESERVED: &str = "auto-trust-reserved";
/// One key sent, or refused by tmux.
pub const KEY: &str = "auto-trust-key";
/// The trust modal is gone after the Enter.
pub const TRUSTED: &str = "auto-trust";
/// A reserved start that stopped before the modal was gone.
pub const FAILED: &str = "auto-trust-failed";
/// Reserves one measured info-panel run of one tool start before its Escape;
/// like [`RESERVED`], the reservation ALONE spends it.
pub const DISMISS_RESERVED: &str = "auto-dismiss-reserved";
/// The one Escape sent, or refused by tmux.
pub const DISMISS_KEY: &str = "auto-dismiss-key";
/// The panel is gone after the Escape.
pub const DISMISSED: &str = "auto-dismiss";
/// A reserved panel run that stopped before the panel was gone.
pub const DISMISS_FAILED: &str = "auto-dismiss-failed";
/// Both quiet gates of a dismissal, in seconds: since the panel run's durable
/// first sight, and since the newest input a client viewing the pane gave.
pub(crate) const DISMISS_QUIET_SECS: i64 = 60;

/// The seat an answer is for, as its caller placed it. Every field is proven
/// again against the meta, tmux and the process table before each key.
pub(crate) struct Seat<'a> {
    /// The session's meta directory: journal, meta and send-lock root.
    pub(crate) dir: &'a Path,
    /// The recorded server the keys go to.
    pub(crate) server: &'a ServerId,
    pub(crate) session: &'a str,
    pub(crate) slot: &'a str,
    pub(crate) pane: &'a str,
    /// The recorded binary, `agent_bin.<slot>`.
    pub(crate) tool: &'a str,
}

/// The facts every key re-proves; two proofs must be EQUAL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Proof {
    name: String,
    episode: String,
    /// The tool process of the proven start.
    pid: u32,
    folder: PathBuf,
    /// The block drew no folder row, so the proof rests on the seat's folder
    /// being HOME with the tool standing in it ([`TrustSighting::folderless`]).
    folderless: bool,
    kind: Kind,
    /// The measured block variant this proof covers.
    variant: TrustVariant,
    /// The raw settings warnings or repository layout this proof covers.
    block: String,
    /// The refusal of a joined folder this proof lifted by finding the tool
    /// standing in it (`TrustSighting::wrapped`).
    wrapped: Option<String>,
}

impl Proof {
    /// The tool start the proof names, as [`start_of`] spells it.
    pub(crate) fn episode(&self) -> &str {
        &self.episode
    }

    /// A proof that names only `episode`, for tests of the journal rows a
    /// start's reference keys.
    #[cfg(test)]
    pub(crate) fn sample(episode: &str) -> Self {
        Self {
            name: String::new(),
            episode: episode.to_owned(),
            pid: 0,
            folder: PathBuf::new(),
            folderless: false,
            kind: Kind::Trust,
            variant: TrustVariant::Plain,
            block: String::new(),
            wrapped: None,
        }
    }

    /// Whether `sighting` is the block this proof was made for: the same
    /// variant, a folder drawn the same way (or no folder row, as before) and,
    /// for a settings or repository block, the same text and layout.
    pub(crate) fn covers(&self, sighting: &TrustSighting) -> bool {
        self.variant == sighting.variant
            && self.block == sighting.block
            && self.wrapped == sighting.wrapped
            && self.folderless == sighting.folderless()
    }
}

/// Which answer an episode is, and so which four records it writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The folder-trust block: one tool start.
    Trust,
    /// The same episode, with the registered worktree paths at the first key.
    Repository(Vec<String>),
    /// The measured info panel: one panel run of one tool start, keyed
    /// `<start>@<first sight>`.
    Dismiss,
}

impl Kind {
    /// The reservation, key, completion and failure actions, in that order.
    const fn actions(&self) -> [&'static str; 4] {
        match self {
            Self::Trust | Self::Repository(_) => [RESERVED, KEY, TRUSTED, FAILED],
            Self::Dismiss => [DISMISS_RESERVED, DISMISS_KEY, DISMISSED, DISMISS_FAILED],
        }
    }
}

/// Whether a drawn trust block is this seat's to answer now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Due {
    /// Proven, and the journal holds no reservation for this start.
    Yes,
    /// Not ae's to answer, and nothing worth telling: a panel whose quiet
    /// gates have not passed, or whose run is spent.
    No,
    /// A drawn trust block that is not ae's to answer: another folder, an
    /// unproven pane, a spent start, a home folder ae may not trust; the why,
    /// in plain words, for the naming.
    Declined(String),
    /// The journal cannot be read strictly, so nothing is answered; the why.
    Doubt(String),
}

/// Whether `sighting` is this seat's to answer. It reads the pane's identity,
/// the process table and the journal; it presses nothing and waits for nothing.
pub(crate) fn due(seat: &Seat<'_>, sighting: &TrustSighting) -> Due {
    match prove(seat, sighting) {
        Ok(proof) => owed(crate::store::open(seat.dir).events_source(), &proof.episode),
        Err(why) => Due::Declined(why),
    }
}

/// The journal's verdict on a proven start: doubt, spent, or owed an answer.
fn owed(source: SourceRead, episode: &str) -> Due {
    match ledger(source) {
        Err(why) => Due::Doubt(why),
        Ok(events) if spent(&events, episode) => {
            Due::Declined("this tool start was already tried once".to_owned())
        }
        Ok(_) => Due::Yes,
    }
}

/// Whether the global `auto_trust` switch the session's watchdog reads is on.
pub(crate) fn on(dir: &Path) -> bool {
    crate::config::global_auto_trust(crate::global_config_of(dir).as_deref()).answers()
}

/// What an in-wait answer did, for the wait it ran in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InWait {
    /// Nothing was tried, or not yet: a later chunk may try again.
    Again,
    /// The modal is gone after the Enter.
    Trusted,
    /// Tried and not answered, said on `err`: this wait tries no more.
    Stop,
}

/// Answer a trust block drawn on a seat's pane INSIDE a caller's own wait — a
/// spawn's brief, a launch turn — where no watchdog may be running. Nothing is
/// tried with `auto_trust` off, a seat whose records name no tool, or no
/// measured trust block drawn.
pub(crate) fn in_wait(
    dir: &Path,
    server: &ServerId,
    slot: &str,
    pane: &str,
    err: &mut impl std::io::Write,
) -> InWait {
    let answer = on(dir)
        .then(|| try_in_wait(dir, server, slot, pane, &mut *err))
        .flatten();
    match answer {
        None | Some(crate::deliver::TrustAnswer::NotYet(_)) => InWait::Again,
        Some(crate::deliver::TrustAnswer::Trusted(_)) => InWait::Trusted,
        Some(
            crate::deliver::TrustAnswer::Declined(why) | crate::deliver::TrustAnswer::Failed(why),
        ) => {
            let _ = writeln!(err, "ae: auto_trust did not answer the trust prompt: {why}");
            InWait::Stop
        }
    }
}

fn try_in_wait(
    dir: &Path,
    server: &ServerId,
    slot: &str,
    pane: &str,
    err: &mut impl std::io::Write,
) -> Option<crate::deliver::TrustAnswer> {
    let session = dir.file_name()?.to_str()?;
    let meta = meta(dir).ok()?;
    let tool = meta
        .roster()
        .iter()
        .find(|entry| entry.slot == slot)?
        .binary
        .clone()?;
    let frame = crate::transport::capture_pane(server, pane)?;
    crate::watchdog::answer_prompt(&frame, &tool)?.trust?;
    let seat = Seat {
        dir,
        server,
        session,
        slot,
        pane,
        tool: &tool,
    };
    Some(crate::deliver::answer_trust(
        &seat,
        crate::deliver::Ask::Trust,
        err,
    ))
}

/// The seat, proven from its records and its pane as [`start`] proves it, and
/// the seat's folder equal to the one `sighting` names, both canonical. A
/// folder joined from wrapped rows is the seat's only while the proven tool
/// [`stands_in`] it, and is otherwise refused as the rows alone are. Every
/// repository question also needs the session root and the registered
/// worktree. The proof keeps what was drawn so a key never lands on a block
/// that changed shape between the reads.
pub(crate) fn prove(seat: &Seat<'_>, sighting: &TrustSighting) -> Result<Proof, String> {
    let (meta, proof) = start(seat)?;
    let recorded = crate::meta::resolve_seat_dir(&meta, seat.slot)?;
    if !Path::new(&recorded).is_absolute() {
        return Err("the seat records no folder".to_owned());
    }
    let folder = crate::doors::canonical_strict_dir(Path::new(&recorded))
        .map_err(|why| format!("the seat's folder {}", place(&why)))?;
    let drawn = &sighting.folder;
    if sighting.variant == TrustVariant::Repository {
        if *drawn != recorded || folder.to_str() != Some(drawn.as_str()) {
            return Err(format!("the modal names {drawn}, not the seat's folder"));
        }
        let (project, _) = sighting.block.split_once('\n').ok_or("no project folder")?;
        let paths = linked_folders(&meta, seat.slot, &proof.name, project, drawn)
            .ok_or_else(|| crate::watchdog::startup::project_scope(project))?;
        return Ok(Proof {
            folder: PathBuf::from(project),
            kind: Kind::Repository(paths),
            variant: sighting.variant,
            block: sighting.block.clone(),
            ..proof
        });
    }
    match (sighting.folderless(), &sighting.wrapped) {
        (true, _) => nameless_home(seat, proof.pid, &folder, sighting.variant)?,
        (false, None) => {
            let shown = crate::doors::canonical_strict_dir(Path::new(drawn))
                .map_err(|why| format!("the drawn folder {}", place(&why)))?;
            if folder != shown {
                return Err(format!("the modal names {drawn}, not the seat's folder"));
            }
        }
        // Rows that are the seat's folder exactly as claude would draw it, and
        // the tool standing in it: the rows alone cannot tell it from a folder
        // with a space at a cut.
        (false, Some(refusal)) => {
            if folder.to_str() != Some(drawn.as_str()) || !stands_in(seat, proof.pid, &folder) {
                return Err(refusal.clone());
            }
        }
    }
    Ok(Proof {
        folder,
        folderless: sighting.folderless(),
        variant: sighting.variant,
        block: sighting.block.clone(),
        wrapped: sighting.wrapped.clone(),
        ..proof
    })
}

/// A yes saves trust for the main checkout. Ask Git from the recorded
/// session root only. A subfolder can return its parent's listing too.
/// Compare the folders across keys, so a commit alone cannot stop the answer.
fn linked_folders(
    meta: &crate::meta::Meta,
    slot: &str,
    name: &str,
    project: &str,
    worker: &str,
) -> Option<Vec<String>> {
    // The session keeps the caller's spelling of PWD. Git names the real checkout.
    let origin = Path::new(meta.work_dir()?);
    if meta.mode() != Some("local")
        || !slot.starts_with("spawned.")
        || !crate::requests::is_slot(slot)
        || !crate::config::is_agent_name(name)
        || !origin.is_absolute()
        || worker != format!("{project}-wt/{name}")
        || crate::doors::canonical_strict_dir(origin).ok()?.to_str()? != project
    {
        return None;
    }
    let listed = crate::git::checkout_list(project.as_bytes(), true)?;
    let entries = crate::git::parse_worktree_porcelain(&listed);
    let (main, linked) = entries.split_first()?;
    if !listed.ends_with("\n\n")
        || main.path != project
        || main.bare
        || main.prunable
        || entries.iter().any(|entry| entry.unknown)
        || !linked
            .iter()
            .any(|entry| entry.path == worker && !entry.bare && !entry.prunable)
    {
        return None;
    }
    let mut paths: Vec<_> = entries.into_iter().map(|entry| entry.path).collect();
    paths.sort_unstable();
    Some(paths)
}

/// The proof of a block that draws no folder row: the frame names no folder,
/// so three facts stand in for the row. The block says it is the HOME folder's,
/// which only `Home` and `HomeSettings` do. The seat's recorded folder, the one
/// ae chose for it, is the user's HOME, both canonical. And the proven tool
/// [`stands_in`] that folder, so the folder the block is about is the tool's own
/// working directory. Any doubt names its own reason.
fn nameless_home(
    seat: &Seat<'_>,
    pid: u32,
    folder: &Path,
    variant: TrustVariant,
) -> Result<(), String> {
    if !matches!(variant, TrustVariant::Home | TrustVariant::HomeSettings) {
        return Err("the dialog draws no folder row and is not the home folder's".to_owned());
    }
    let home = crate::doors::home()
        .and_then(|home| crate::doors::canonical_strict_dir(&home).ok())
        .ok_or("the dialog draws no folder row and the home folder is unreadable")?;
    if home != folder {
        return Err("the dialog draws no folder row and the seat's folder is not HOME".to_owned());
    }
    if stands_in(seat, pid, folder) {
        Ok(())
    } else {
        Err("the dialog draws no folder row and claude is not provably standing in HOME".to_owned())
    }
}

/// Whether the proven tool `pid` stands in `folder`. tmux names a pane's
/// working directory from the leader of its terminal's foreground process
/// group, so the tool must lead that group on this pane's terminal before and
/// after the read, and the directory named must be `folder`, both canonical.
/// On Linux the kernel must name `folder` for `pid` as well
/// ([`crate::procs::proc_cwd`]), because tmux there answers with the session
/// leader's directory when it cannot read the tool's. Anything unread, unknown
/// or changed is `false` (lead ruling 2026-12-05, option P, under the owner
/// rule that `auto_trust` answers only for a directory ae chose).
fn stands_in(seat: &Seat<'_>, pid: u32, folder: &Path) -> bool {
    let leads = || {
        let argv = crate::procs::PsArgv::foreground_of(pid);
        let Some((true, printed)) = crate::transport::run_ps_observed(&argv) else {
            return false;
        };
        crate::procs::foreground_tty(&printed, pid).is_some_and(|tty| {
            crate::transport::observe_pane_tty(seat.server, seat.pane)
                .is_some_and(|pane| crate::tmux::tty_is_a_pane(tty, &[pane]))
        })
    };
    leads()
        && (!cfg!(target_os = "linux")
            || crate::procs::proc_cwd(pid).is_some_and(|cwd| cwd == folder))
        && crate::transport::observe_pane_current_path(seat.server, seat.pane)
            .and_then(|cwd| crate::doors::canonical_strict_dir(Path::new(&cwd)).ok())
            .is_some_and(|cwd| cwd == folder)
        && leads()
}

/// The seat's tool START, proven from its records and its pane: the recorded
/// server and binary, the pane stamped as this slot of this session
/// incarnation and the only pane of the slot, one live tool process under it.
pub(crate) fn start(seat: &Seat<'_>) -> Result<(crate::meta::Meta, Proof), String> {
    let meta = meta(seat.dir)?;
    match meta.server_selector() {
        crate::meta::ServerSelector::Positive(named)
            if ServerId::Selected(named.clone()) == *seat.server => {}
        _ => return Err("the pane is not on the recorded server".to_owned()),
    }
    let entry = meta
        .roster()
        .iter()
        .find(|entry| entry.slot == seat.slot)
        .ok_or("the slot is not a roster seat")?;
    if entry.binary.as_deref() != Some(seat.tool) {
        return Err("the seat's recorded binary changed".to_owned());
    }
    let launch = meta
        .launch_id(seat.slot)
        .filter(|id| !id.is_empty())
        .ok_or("the seat has no launch id")?;
    let session_id = meta
        .session_id()
        .filter(|id| !id.is_empty())
        .ok_or("the session has no id")?;
    let viewer =
        crate::transport::observe_viewer(seat.server, seat.pane).ok_or("pane unreadable")?;
    if !is_seat(&viewer, seat.slot, seat.session, session_id) {
        return Err("the pane is not this seat's".to_owned());
    }
    let slots =
        crate::transport::observe_slots(seat.server, seat.session).ok_or("slots unreadable")?;
    if !slots
        .iter()
        .filter(|pane| pane.slot == seat.slot)
        .map(|pane| pane.pane.as_str())
        .eq([seat.pane])
    {
        return Err("the slot is not on exactly this one pane".to_owned());
    }
    let pane_pid = crate::transport::observe_pane_probe(seat.server, seat.pane)
        .and_then(|probe| probe.pid)
        .ok_or("pane pid unreadable")?;
    let table = crate::procs::snapshot().ok_or("process table unreadable")?;
    let pid = tool_pid(&table, pane_pid, seat.tool)?;
    let proof = Proof {
        name: entry.name.clone(),
        episode: format!("{}:{launch}:{pid}", seat.slot),
        pid,
        folder: PathBuf::new(),
        folderless: false,
        kind: Kind::Trust,
        variant: TrustVariant::Plain,
        block: String::new(),
        wrapped: None,
    };
    Ok((meta, proof))
}

/// The tool start a cycle's own process table shows under the pane, spelled
/// as [`start`] spells it: what a panel's naming is keyed to. `None` when the
/// table names no one start.
pub(crate) fn start_of(
    table: &[Proc],
    pane_pid: u32,
    (slot, launch): (&str, &str),
    tool: &str,
) -> Option<String> {
    let pid = tool_pid(table, pane_pid, tool).ok()?;
    (!launch.is_empty()).then(|| format!("{slot}:{launch}:{pid}"))
}

/// The seat one release-gated frame reading is for: the pane on its server,
/// the session directory, the session's name, and the slot.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SampleSeat<'a> {
    pub server: &'a ServerId,
    pub pane: &'a str,
    pub dir: &'a Path,
    pub session: &'a str,
    pub slot: &'a str,
    /// The tool the caller reads the frame as: only a tool whose frame a
    /// release gates (`harness_state::reads_release`) costs a meta read.
    pub tool: crate::tool::ToolKind,
}

/// What one look at the live seat names: the pane's root, the one recorded
/// tool start under it with its `ps` start identity, and the pane's own seat
/// stamps. Two looks that agree saw the same process in the same seat.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Witness {
    pane_pid: u32,
    pid: u32,
    identity: String,
    viewer: ObservedViewer,
}

/// The seat's release proof as its meta records it: the measured release,
/// the start that measured it, and the seat facts it is checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Recorded {
    release: String,
    start: crate::meta::ProvenStart,
    session_id: String,
    agent_bin: String,
}

/// The release proof `bytes` records for `slot`, only when a release-gated
/// reading could use it: a whole `version.<slot>`/`version_start.<slot>` pair
/// naming a release at or above the floor, of the seat's CURRENT launch, with
/// a session id and a recorded binary. Pure: no process and no pane is asked,
/// so an unproved seat costs one meta read.
fn recorded_proof(bytes: &[u8], slot: &str) -> Option<Recorded> {
    let crate::meta::Rows::Valid(proof) = crate::meta::version_proof(bytes, slot) else {
        return None;
    };
    let crate::toolversion::Seen::Release(release) = proof.seen else {
        return None;
    };
    if !crate::harness_state::Release::Current(release.clone()).blank_idle_proven() {
        return None;
    }
    let meta = crate::meta::Meta::parse(&String::from_utf8_lossy(bytes));
    let launch = crate::meta::sole_value(bytes, &format!("launch_id.{slot}"))?;
    if launch != proof.start.launch_id.as_bytes() {
        return None;
    }
    let agent_bin = meta
        .roster()
        .iter()
        .find(|entry| entry.slot == slot)?
        .binary
        .clone()
        .filter(|bin| {
            crate::harness_state::reads_release(crate::tool::ToolKind::from_binary_name(bin))
        })?;
    let session_id = meta.session_id().filter(|id| !id.is_empty())?.to_owned();
    Some(Recorded {
        release,
        start: proof.start,
        session_id,
        agent_bin,
    })
}

/// One look at the live seat, or `None` when any part of it cannot be read.
fn witness(seat: &SampleSeat<'_>, tool: &str) -> Option<Witness> {
    let viewer = crate::transport::observe_viewer(seat.server, seat.pane)?;
    let pane_pid = crate::transport::observe_pane_probe(seat.server, seat.pane)?.pid?;
    let table = crate::procs::snapshot()?;
    let pid = tool_pid(&table, pane_pid, tool).ok()?;
    let identity = match crate::transport::run_ps_observed(&crate::procs::PsArgv::lstart_of(pid)) {
        Some((true, printed)) => crate::procs::start_identity(&printed)?,
        _ => return None,
    };
    Some(Witness {
        pane_pid,
        pid,
        identity,
        viewer,
    })
}

/// Whether the record and the two looks around one capture prove that the
/// capture came from the start that measured the record's release: both looks
/// agree, name the recorded pid and start identity, and stamp the pane as this
/// slot of this session incarnation; and the meta read again after the second
/// look still records the same proof.
fn proven(
    recorded: &Recorded,
    seat: &SampleSeat<'_>,
    looks: (Option<&Witness>, Option<&Witness>),
    again: Option<&Recorded>,
) -> bool {
    let (Some(before), Some(after)) = looks else {
        return false;
    };
    before == after
        && before.pid == recorded.start.pid
        && before.identity == recorded.start.identity
        && is_seat(
            &before.viewer,
            seat.slot,
            seat.session,
            &recorded.session_id,
        )
        && again == Some(recorded)
}

/// ONE release-gated sample of a seat's frame: `capture` runs exactly once,
/// and its result comes back with the [`crate::harness_state::Release`] that
/// holds for THOSE bytes, so every judgment a caller makes on the frame reads
/// one capture under one proof.
///
/// A seat whose meta records no usable proof (`recorded_proof`) is captured
/// with no process read at all and is `Unproven`. Otherwise the live seat is
/// looked at before and after the capture (`witness`: pane stamps, pane pid,
/// process table, `ps` start identity) and the meta is read again; the
/// release is `Current` only when everything agrees (`proven`). A start
/// replaced between the looks, a reused pid with another start identity, a
/// pane re-stamped or moved, or a record rewritten under the capture is
/// `Unproven`. NAMED RESIDUAL: a start identity is `ps` local time to the
/// second; two starts of one pid in one second under one pane are not told
/// apart.
pub(crate) fn seat_sample<T>(
    seat: &SampleSeat<'_>,
    capture: impl FnOnce() -> Option<T>,
) -> Option<(T, crate::harness_state::Release)> {
    use crate::harness_state::Release;
    if !crate::harness_state::reads_release(seat.tool) {
        return capture().map(|taken| (taken, Release::Unproven));
    }
    let recorded = crate::meta::read_bytes(seat.dir)
        .ok()
        .and_then(|bytes| recorded_proof(&bytes, seat.slot));
    let Some(recorded) = recorded else {
        return capture().map(|taken| (taken, Release::Unproven));
    };
    let before = witness(seat, &recorded.agent_bin);
    let taken = capture()?;
    let after = before
        .as_ref()
        .and_then(|_| witness(seat, &recorded.agent_bin));
    let again = after.as_ref().and_then(|_| {
        crate::meta::read_bytes(seat.dir)
            .ok()
            .and_then(|bytes| recorded_proof(&bytes, seat.slot))
    });
    let release = if proven(
        &recorded,
        seat,
        (before.as_ref(), after.as_ref()),
        again.as_ref(),
    ) {
        Release::Current(recorded.release)
    } else {
        Release::Unproven
    };
    Some((taken, release))
}

/// Prove `proof`'s seat again before a key: `Ok(false)` when it changed.
pub(crate) fn again(seat: &Seat<'_>, proof: &Proof, drawn: &str) -> Result<bool, String> {
    match proof.kind {
        Kind::Trust | Kind::Repository(_) => {
            let sighting = TrustSighting {
                folder: drawn.to_owned(),
                wrapped: proof.wrapped.clone(),
                toward_yes: None,
                variant: proof.variant,
                block: proof.block.clone(),
            };
            prove(seat, &sighting).map(|again| again == *proof)
        }
        Kind::Dismiss => start(seat).map(|(_, again)| {
            again.name == proof.name
                && proof.episode.rsplit_once('@').map(|(start, _)| start)
                    == Some(again.episode.as_str())
        }),
    }
}

/// The pane's own readings name `slot` of `session`, in the incarnation
/// `session_id`: every one must hold, each on its own.
fn is_seat(viewer: &ObservedViewer, slot: &str, session: &str, session_id: &str) -> bool {
    viewer.slot.as_deref() == Some(slot)
        && viewer.session.as_deref() == Some(session)
        && viewer.session_uuid == OptionReading::Set(session_id.to_owned())
}

/// The session's meta, read whole and strictly UTF-8.
fn meta(dir: &Path) -> Result<crate::meta::Meta, String> {
    let bytes = crate::meta::read_bytes(dir).map_err(|why| format!("meta: {why}"))?;
    let text = String::from_utf8(bytes).map_err(|_| "meta: not UTF-8".to_owned())?;
    Ok(crate::meta::Meta::parse(&text))
}

/// Why a folder is not one, in words.
fn place(why: &crate::doors::StrictDirError) -> &'static str {
    match why {
        crate::doors::StrictDirError::Absent { .. } => "is gone",
        crate::doors::StrictDirError::Unreadable { .. } => "is unreadable",
        crate::doors::StrictDirError::NotDirectory { .. } => "is not a directory",
    }
}

/// The journal, read strictly: absent, unreadable, not a regular file, not
/// UTF-8, or ANY non-blank line [`Event::parse_line`] refuses is doubt, and
/// doubt never answers.
pub(crate) fn ledger(source: SourceRead) -> Result<Vec<Event>, String> {
    let bytes = match source {
        SourceRead::Ready(bytes) => bytes,
        SourceRead::Absent => return Err("the journal does not exist yet".to_owned()),
        SourceRead::Invalid(what) => return Err(format!("the journal is {what}")),
        SourceRead::Unreadable(why) => return Err(format!("the journal is unreadable: {why}")),
    };
    let text = String::from_utf8(bytes).map_err(|_| "the journal is not UTF-8".to_owned())?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            Event::parse_line(line).map_err(|_| "the journal holds a damaged line".to_owned())
        })
        .collect()
}

/// Whether `episode` is already reserved.
fn spent(events: &[Event], episode: &str) -> bool {
    events
        .iter()
        .any(|event| event.action == RESERVED && event.reference.as_deref() == Some(episode))
}

/// Append the reservation only to a journal that reads strictly and holds none
/// for this start.
pub(crate) fn reserve(seat: &Seat<'_>, proof: &Proof, yes: bool) -> Result<(), String> {
    let selected = if yes { "yes" } else { "no" };
    let summary = format!(
        "{} {} selected {selected}",
        seat.tool,
        proof.folder.display()
    );
    book(seat, proof, &summary, |events| {
        if spent(events, &proof.episode) {
            Err(format!("{} is already spent", proof.episode))
        } else {
            Ok(())
        }
    })
}

/// Append `proof`'s reservation only to a journal that reads strictly and
/// that `owed` accepts, under one hold of its lock; then read it back once.
fn book(
    seat: &Seat<'_>,
    proof: &Proof,
    summary: &str,
    owed: impl FnOnce(&[Event]) -> Result<(), String>,
) -> Result<(), String> {
    let [reserved, ..] = proof.kind.actions();
    let line = line(seat, proof, reserved, summary);
    let store = crate::store::open(seat.dir);
    match store.append_event_decided(|source| {
        ledger(source)
            .and_then(|events| owed(&events))
            .map(|()| line)
    }) {
        Err(why) => return Err(format!("reservation not written: {why}")),
        Ok(Err(why)) => return Err(why),
        Ok(Ok(())) => {}
    }
    // Read back without the lock: another writer's unfinished line is not yet
    // written, and the committed row is whole.
    let events = ledger(store.events_source().complete())?;
    let count = events
        .iter()
        .filter(|event| {
            event.action == reserved && event.reference.as_deref() == Some(&proof.episode)
        })
        .count();
    if count == 1 {
        Ok(())
    } else {
        Err("the reservation did not read back exactly once".to_owned())
    }
}

/// Whether a `human-prompt` summary names a measured info panel: its title,
/// then its hint — the one reading both the naming's key and its age use.
pub(crate) fn panel_named(summary: &str) -> bool {
    crate::tool::panels().any(|panel| {
        summary.starts_with(panel.title) && summary.ends_with(&format!("— press: {}", panel.hint))
    })
}

/// The epoch this tool start's panel run was FIRST named: the oldest panel
/// naming keyed to `start` since the run's last end. A clear, any other
/// naming, and a dead alert end a run.
fn first_sight(
    events: &[Event],
    (session, slot, agent): (&str, &str, &str),
    start: &str,
) -> Option<i64> {
    let mut first = None;
    for event in events
        .iter()
        .filter(|event| crate::watchdog::event_is_addressed_to(event, session, slot, agent))
    {
        let ended = event.action == "human-prompt-cleared"
            || event.alert_meaning() == AlertMeaning::Raised(Reason::Dead);
        let summary = event.summary.as_deref().unwrap_or_default();
        if event.action == "human-prompt"
            && panel_named(summary)
            && event.reference.as_deref() == Some(start)
        {
            first.get_or_insert(event.ts.epoch());
        } else if ended || event.action == "human-prompt" {
            first = None;
        }
    }
    first
}

/// Whether the panel run named for `start` is owed its ONE Escape at `now`:
/// first seen at least [`DISMISS_QUIET_SECS`] ago, no client input inside the
/// same span (a future stamp holds), and no reservation for the run yet.
/// Public for the `panel_episode` fuzz target only.
#[doc(hidden)]
#[must_use]
pub fn dismiss_due_at(
    events: &[Event],
    session: &str,
    slot: &str,
    agent: &str,
    start: &str,
    now: i64,
    input: Option<i64>,
) -> Due {
    let quiet = |at: i64| {
        now.checked_sub(at)
            .is_some_and(|age| age >= DISMISS_QUIET_SECS)
    };
    let Some(first) = first_sight(events, (session, slot, agent), start) else {
        return Due::No;
    };
    let episode = format!("{start}@{first}");
    let spent = events.iter().any(|event| {
        event.action == DISMISS_RESERVED && event.reference.as_deref() == Some(&episode)
    });
    if quiet(first) && input.is_none_or(quiet) && !spent {
        Due::Yes
    } else {
        Due::No
    }
}

/// [`dismiss_due_at`] for the seat's proven start, now, over the strict
/// journal: an unproven seat is not owed, a doubtful journal is doubt.
pub(crate) fn dismiss_due(seat: &Seat<'_>, input: Option<i64>) -> Due {
    let Ok((_, proof)) = start(seat) else {
        return Due::No;
    };
    match ledger(crate::store::open(seat.dir).events_source()) {
        Err(why) => Due::Doubt(why),
        Ok(events) => dismiss_due_at(
            &events,
            seat.session,
            seat.slot,
            &proof.name,
            &proof.episode,
            Timestamp::now().epoch(),
            input,
        ),
    }
}

/// Reserve the panel run `start` names, re-judged under the journal's lock:
/// the dismissal's own proof, keyed `<start>@<first sight>`.
pub(crate) fn reserve_dismissal(
    seat: &Seat<'_>,
    start: &Proof,
    question: &str,
    input: Option<i64>,
) -> Result<Proof, String> {
    let at = (seat.session, seat.slot, start.name.as_str());
    let events = ledger(crate::store::open(seat.dir).events_source().complete())?;
    let first = first_sight(&events, at, &start.episode).ok_or("the panel has no first sight")?;
    let proof = Proof {
        episode: format!("{}@{first}", start.episode),
        kind: Kind::Dismiss,
        ..start.clone()
    };
    let now = Timestamp::now().epoch();
    book(
        seat,
        &proof,
        &format!("{} {question}", seat.tool),
        |events| {
            let due = dismiss_due_at(events, at.0, at.1, at.2, &start.episode, now, input);
            if due == Due::Yes && first_sight(events, at, &start.episode) == Some(first) {
                Ok(())
            } else {
                Err(format!("{} is not owed a dismissal", proof.episode))
            }
        },
    )?;
    Ok(proof)
}

/// The modal or panel `drawn` is gone: record it, then tell the chat in the
/// record's words. The summary, or why its record failed.
pub(crate) fn finished(
    seat: &Seat<'_>,
    proof: &Proof,
    drawn: &str,
    err: &mut impl std::io::Write,
) -> Result<String, String> {
    let summary = match proof.kind {
        Kind::Trust | Kind::Repository(_) => format!("trusted {}", proof.folder.display()),
        Kind::Dismiss => format!("dismissed {drawn}"),
    };
    let summary = format!("{summary} for {} ({})", proof.name, seat.tool);
    let [.., done, _] = proof.kind.actions();
    if let Err(why) = record(seat, proof, done, &summary) {
        let _ = writeln!(err, "ae: auto_trust: {summary}; record failed: {why}");
        return Err(format!("journal: {why}"));
    }
    let chat = crate::chat_line(Timestamp::now(), WATCHDOG_ACTOR, "", &summary);
    if let Err(why) = crate::store::open(seat.dir).append_event(&chat) {
        let _ = writeln!(err, "ae: auto_trust: {summary}; chat failed: {why}");
    }
    Ok(summary)
}

/// Record a spent start's stop, `<step>: <why>`, and say so where the record
/// could not.
pub(crate) fn fail(
    seat: &Seat<'_>,
    proof: &Proof,
    (step, why): (&str, &str),
    err: &mut impl std::io::Write,
) -> crate::deliver::TrustAnswer {
    let summary = format!("{step}: {why}");
    let [.., failed] = proof.kind.actions();
    if let Err(failed) = record(seat, proof, failed, &summary) {
        let _ = writeln!(
            err,
            "ae: auto_trust stopped ({summary}); record failed: {failed}"
        );
    }
    crate::deliver::TrustAnswer::Failed(summary)
}

/// Record one key of `proof`'s answer, sent or refused.
pub(crate) fn record_key(
    seat: &Seat<'_>,
    proof: &Proof,
    summary: &str,
) -> Result<(), crate::store::Error> {
    let [_, key, ..] = proof.kind.actions();
    record(seat, proof, key, summary)
}

/// Append one record of `action` for this start.
pub(crate) fn record(
    seat: &Seat<'_>,
    proof: &Proof,
    action: &str,
    summary: &str,
) -> Result<(), crate::store::Error> {
    crate::store::open(seat.dir).append_event(&line(seat, proof, action, summary))
}

/// One record by the watchdog actor, addressed to the seat, keyed by episode.
fn line(seat: &Seat<'_>, proof: &Proof, action: &str, summary: &str) -> String {
    crate::tracked::event_line(&crate::tracked::EventFields::new(
        Timestamp::now(),
        WATCHDOG_ACTOR,
        action,
        &proof.name,
        &proof.episode,
        "",
        "",
        seat.slot,
        seat.session,
        summary,
        "",
    ))
}

#[cfg(test)]
include!("../../tests/unit/unreach_clock.rs");
#[cfg(test)]
include!("../../tests/unit/unreach_clock_a2.rs");

#[cfg(test)]
mod tests {
    use super::{
        Due, Kind, Proof, RESERVED, Seat, is_seat, ledger, owed, place, prove, reserve, spent,
        tool_pid,
    };
    use crate::inventory::ServerId;
    use crate::meta::Selector;
    use crate::procs::Proc;
    use crate::store::SourceRead;
    use crate::tmux::{ObservedViewer, OptionReading};
    use crate::watchdog::{TrustSighting, TrustVariant};
    use std::path::PathBuf;

    const RESERVATION: &str = r#"{"ts":"2026-10-11T00:00:00Z","actor":"watchdog","action":"auto-trust-reserved","target":"lead","target_slot":"main","ref":"main:start:7"}"#;

    fn proc(id: u32, parent: u32, comm: &str) -> Proc {
        Proc {
            pid: id,
            ppid: parent,
            comm: comm.to_owned(),
        }
    }

    /// Only a regular, UTF-8 journal whose every non-blank line parses is a
    /// ledger; anything else is doubt, and doubt never answers.
    #[test]
    fn the_ledger_is_strict_and_every_doubt_fails_closed() {
        let ready = |text: &str| ledger(SourceRead::Ready(text.as_bytes().to_vec()));
        let read = ready(&format!("\n{RESERVATION}\n  \n")).expect("an intact journal reads");
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].action, RESERVED);
        for doubt in [
            SourceRead::Absent,
            SourceRead::Invalid("a directory".to_owned()),
            SourceRead::Unreadable("permission denied".to_owned()),
            SourceRead::Ready(vec![0xff, b'\n']),
        ] {
            assert!(ledger(doubt).is_err());
        }
        for damaged in [
            "an unrelated damaged event",
            r#"{"ts":"bad","actor":"watchdog","action" : "auto-trust-reserved","ref":"main:start:7"}"#,
        ] {
            let journal = format!("{RESERVATION}\n{damaged}\n");
            assert!(ready(&journal).is_err(), "{damaged}");
        }
    }

    /// The reservation of THIS start spends it; another start's, or another
    /// record carrying the same ref, does not. Only an unspent start of a
    /// strict journal is owed an answer.
    #[test]
    fn only_a_reservation_of_the_same_start_spends_it() {
        let journal = || SourceRead::Ready(RESERVATION.as_bytes().to_vec());
        assert!(
            matches!(owed(journal(), "main:start:7"), Due::Declined(_)),
            "spent"
        );
        assert_eq!(owed(journal(), "main:start:8"), Due::Yes, "unspent");
        assert!(matches!(
            owed(SourceRead::Absent, "main:start:8"),
            Due::Doubt(_)
        ));
        let events = ledger(journal()).expect("ledger");
        assert!(spent(&events, "main:start:7"));
        assert!(!spent(&events, "main:start:8"));
        let key = RESERVATION.replace("auto-trust-reserved", "auto-trust-key");
        let other = ledger(SourceRead::Ready(key.into_bytes())).expect("ledger");
        assert!(!spent(&other, "main:start:7"));
    }

    /// The first proof: keys go only to the server the record names. Another
    /// name, no selector or a doubled one is refused by that rule, while the
    /// recorded server passes it and is judged by the next one.
    #[test]
    fn only_the_recorded_server_passes_the_first_proof() {
        let dir =
            std::path::PathBuf::from(format!("/tmp/ae-autotrust-server-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let refusal = |meta: &str, server: &str| {
            std::fs::write(crate::store::open(&dir).meta_path(), meta).expect("meta");
            let server = ServerId::Selected(Selector::Name(server.to_owned()));
            let seat = Seat {
                dir: &dir,
                server: &server,
                session: "s",
                slot: "main",
                pane: "%0",
                tool: "claude",
            };
            prove(&seat, &sighting(TrustVariant::Plain, "")).expect_err("no live pane to prove")
        };
        let roster = "seat.main=lead\nagent_bin.main=claude\n";
        let named = format!("tmux_server=ae-a\n{roster}");
        let refused = "the pane is not on the recorded server";
        assert_eq!(refusal(&named, "ae-b"), refused);
        assert_eq!(refusal(roster, "ae-a"), refused, "no selector");
        let doubled = format!("tmux_server=ae-a\ntmux_server=ae-a\n{roster}");
        assert_eq!(refusal(&doubled, "ae-a"), refused, "doubled");
        assert_eq!(refusal(&named, "ae-a"), "the seat has no launch id");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The pane's readings prove the seat only when slot, session and uuid
    /// all hold: each one wrong, alone, refuses, an unset or unread uuid too.
    #[test]
    fn the_pane_is_the_seat_only_when_slot_session_and_uuid_all_hold() {
        type Edit = fn(&mut ObservedViewer);
        let right = ObservedViewer {
            slot: Some("main".to_owned()),
            session: Some("s".to_owned()),
            session_uuid: OptionReading::Set("u-1".to_owned()),
            ..ObservedViewer::default()
        };
        assert!(is_seat(&right, "main", "s", "u-1"));
        let wrong: [(&str, Edit); 7] = [
            ("slot", |viewer| viewer.slot = Some("w1".to_owned())),
            ("no slot", |viewer| viewer.slot = None),
            ("session", |viewer| viewer.session = Some("t".to_owned())),
            ("no session", |viewer| viewer.session = None),
            ("uuid", |viewer| {
                viewer.session_uuid = OptionReading::Set("u-2".to_owned());
            }),
            ("uuid unset", |viewer| {
                viewer.session_uuid = OptionReading::Vacant;
            }),
            ("uuid unread", |viewer| {
                viewer.session_uuid = OptionReading::Unknown;
            }),
        ];
        for (what, edit) in wrong {
            let mut viewer = right.clone();
            edit(&mut viewer);
            assert!(!is_seat(&viewer, "main", "s", "u-1"), "{what}");
        }
    }

    /// A start already reserved is refused BEFORE anything is appended: an
    /// in-wait answer asks no `due`, so this is its only spent check.
    #[test]
    fn a_reserved_start_is_refused_without_a_second_reservation() {
        let dir =
            std::path::PathBuf::from(format!("/tmp/ae-autotrust-spent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let journal = crate::store::open(&dir).events_path();
        std::fs::write(&journal, format!("{RESERVATION}\n")).expect("journal");
        let server = ServerId::Selected(Selector::Name("ae-a".to_owned()));
        let seat = Seat {
            dir: &dir,
            server: &server,
            session: "s",
            slot: "main",
            pane: "%0",
            tool: "claude",
        };
        let proof = Proof {
            name: "lead".to_owned(),
            episode: "main:start:7".to_owned(),
            pid: 7,
            folder: std::path::PathBuf::from("/tmp"),
            folderless: false,
            kind: super::Kind::Trust,
            variant: crate::watchdog::TrustVariant::Plain,
            block: String::new(),
            wrapped: None,
        };
        let refused = reserve(&seat, &proof, true).expect_err("already spent");
        assert_eq!(refused, "main:start:7 is already spent");
        assert!(
            matches!(crate::store::open(&dir).events_source(),
                SourceRead::Ready(bytes) if bytes == format!("{RESERVATION}\n").into_bytes()),
            "nothing appended"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The episode's pid is the ONE outermost tool row under the pane; none,
    /// two, or a row ae cannot place is no episode.
    #[test]
    fn the_start_is_the_one_outermost_tool_process_under_the_pane() {
        let pane = 100;
        assert_eq!(
            tool_pid(&[proc(pane, 1, "claude")], pane, "claude"),
            Ok(pane)
        );
        let nested = [
            proc(pane, 1, "zsh"),
            proc(200, pane, "claude"),
            proc(300, 200, "claude"),
        ];
        assert_eq!(tool_pid(&nested, pane, "claude"), Ok(200));
        let elsewhere = [
            proc(pane, 1, "zsh"),
            proc(200, pane, "claude"),
            proc(400, 1, "claude"),
        ];
        assert_eq!(
            tool_pid(&elsewhere, pane, "claude"),
            Ok(200),
            "outside the pane"
        );
        for (table, why) in [
            (vec![proc(pane, 1, "zsh")], "no live claude"),
            (
                vec![
                    proc(pane, 1, "zsh"),
                    proc(200, pane, "claude"),
                    proc(201, pane, "claude"),
                ],
                "more than one",
            ),
            (
                vec![
                    proc(pane, 1, "zsh"),
                    proc(200, pane, "claude"),
                    proc(500, 600, "claude"),
                ],
                "cannot place",
            ),
            (
                vec![proc(pane, 1, "zsh"), proc(200, pane, "agy")],
                "no live claude",
            ),
        ] {
            let refused = tool_pid(&table, pane, "claude").expect_err(why);
            assert!(refused.contains(why), "{refused}");
        }
        assert!(tool_pid(&[proc(pane, 1, "claude")], pane, "vim").is_err());
    }

    #[test]
    fn a_folder_that_is_not_one_is_said_in_words() {
        use crate::doors::StrictDirError::{Absent, NotDirectory, Unreadable};
        let path = std::path::PathBuf::from("/x");
        assert_eq!(place(&Absent { path: path.clone() }), "is gone");
        assert_eq!(
            place(&Unreadable {
                path: path.clone(),
                kind: std::io::ErrorKind::PermissionDenied,
            }),
            "is unreadable"
        );
        assert_eq!(place(&NotDirectory { path }), "is not a directory");
    }

    fn sighting(variant: TrustVariant, block: &str) -> TrustSighting {
        TrustSighting {
            folder: "/work/project".to_owned(),
            wrapped: None,
            toward_yes: None,
            variant,
            block: block.to_owned(),
        }
    }

    /// trustfix survivors: a proof covers only the block it was made for, the
    /// same variant AND the same raw warning text, so the read after the arrow
    /// cannot swap in another measured block before Enter.
    #[test]
    fn a_proof_covers_only_its_own_variant_and_block() {
        let proof = Proof {
            name: "helper".to_owned(),
            episode: "start-one".to_owned(),
            pid: 7,
            folder: PathBuf::from("/work/project"),
            folderless: false,
            kind: Kind::Trust,
            variant: TrustVariant::Settings,
            block: "warning".to_owned(),
            wrapped: None,
        };
        assert!(proof.covers(&sighting(TrustVariant::Settings, "warning")));
        assert!(!proof.covers(&sighting(TrustVariant::Settings, "other warning")));
        assert!(!proof.covers(&sighting(TrustVariant::HomeSettings, "warning")));
        assert!(!proof.covers(&sighting(TrustVariant::Plain, "")));
        let joined = TrustSighting {
            wrapped: Some("the folder row is not one row".to_owned()),
            ..sighting(TrustVariant::Settings, "warning")
        };
        assert!(
            !proof.covers(&joined),
            "one row never covers a joined folder"
        );
        let nameless = TrustSighting {
            folder: String::new(),
            ..sighting(TrustVariant::Settings, "warning")
        };
        assert!(
            !proof.covers(&nameless),
            "a folder row never covers a block that drew none"
        );
        let none_drawn = Proof {
            folderless: true,
            ..proof
        };
        assert!(
            none_drawn.covers(&nameless),
            "a block that drew no folder row is covered by its own proof"
        );
        assert!(
            !none_drawn.covers(&sighting(TrustVariant::Settings, "warning")),
            "a block that drew no folder row never covers one that drew it"
        );
    }

    mod seat_sample {
        use super::super::{Recorded, SampleSeat, Witness, proven, recorded_proof};
        use crate::inventory::ServerId;
        use crate::tmux::{ObservedViewer, OptionReading};
        use std::path::Path;

        const META: &str = "session=s\nsession_id=11111111-2222-4333-8444-555555555555\nprofile.worker.1=p\nagent_bin.worker.1=codex\nseat.worker.1=w1\nlaunch_id.worker.1=L1\n";

        fn rows(release: &str, start: &str) -> String {
            format!("{META}version.worker.1={release}\nversion_start.worker.1={start}\n")
        }

        #[test]
        fn only_a_whole_current_codex_record_at_the_floor_asks_the_live_seat() {
            let ok = recorded_proof(
                rows("0.174.0", "worker.1:L1:77:Sat5").as_bytes(),
                "worker.1",
            )
            .expect("a usable record");
            assert_eq!(
                (
                    ok.release.as_str(),
                    ok.start.pid,
                    ok.session_id.as_str(),
                    ok.agent_bin.as_str()
                ),
                (
                    "0.174.0",
                    77,
                    "11111111-2222-4333-8444-555555555555",
                    "codex"
                )
            );
            for (why, text) in [
                ("below the floor", rows("0.173.0", "worker.1:L1:77:Sat5")),
                (
                    "a prerelease of the floor",
                    rows("0.174.0-rc.1", "worker.1:L1:77:Sat5"),
                ),
                ("no release", rows("unknown timeout", "worker.1:L1:77:Sat5")),
                ("another launch", rows("0.174.0", "worker.1:L0:77:Sat5")),
                ("no start row", format!("{META}version.worker.1=0.174.0\n")),
                (
                    "a duplicated launch id",
                    format!(
                        "{}launch_id.worker.1=L1\n",
                        rows("0.174.0", "worker.1:L1:77:Sat5")
                    ),
                ),
                (
                    "a claude seat",
                    rows("2.1.330", "worker.1:L1:77:Sat5")
                        .replace("agent_bin.worker.1=codex", "agent_bin.worker.1=claude"),
                ),
                (
                    "no session id",
                    rows("0.174.0", "worker.1:L1:77:Sat5")
                        .replace("session_id=11111111-2222-4333-8444-555555555555\n", ""),
                ),
                ("no record", META.to_owned()),
            ] {
                assert_eq!(recorded_proof(text.as_bytes(), "worker.1"), None, "{why}");
            }
        }

        #[test]
        fn the_capture_is_proven_only_between_two_agreeing_looks_at_the_recorded_start() {
            type Edit = fn(&mut Witness);
            let server = ServerId::Ambient;
            let seat = SampleSeat {
                server: &server,
                pane: "%3",
                dir: Path::new("/nonexistent"),
                session: "s",
                slot: "worker.1",
                tool: crate::tool::ToolKind::Codex,
            };
            let recorded = recorded_proof(
                rows("0.174.0", "worker.1:L1:77:Sat5").as_bytes(),
                "worker.1",
            )
            .expect("a usable record");
            let look = Witness {
                pane_pid: 70,
                pid: 77,
                identity: "Sat5".to_owned(),
                viewer: ObservedViewer {
                    slot: Some("worker.1".to_owned()),
                    session: Some("s".to_owned()),
                    session_uuid: OptionReading::Set(
                        "11111111-2222-4333-8444-555555555555".to_owned(),
                    ),
                    ..ObservedViewer::default()
                },
            };
            let same = Some(&recorded);
            assert!(proven(&recorded, &seat, (Some(&look), Some(&look)), same));
            let edits: [(&str, Edit); 6] = [
                ("another pid", |w| {
                    w.pid = 78;
                }),
                ("a reused pid, another start", |w| {
                    w.identity = "Sat6".to_owned();
                }),
                ("a respawned pane", |w| {
                    w.pane_pid = 71;
                }),
                ("another slot", |w| {
                    w.viewer.slot = Some("worker.2".to_owned());
                }),
                ("another session", |w| {
                    w.viewer.session = Some("t".to_owned());
                }),
                ("another incarnation", |w| {
                    w.viewer.session_uuid = OptionReading::Set("u-2".to_owned());
                }),
            ];
            for (why, edit) in edits {
                let mut changed = look.clone();
                edit(&mut changed);
                assert!(
                    !proven(&recorded, &seat, (Some(&look), Some(&changed)), same),
                    "after: {why}"
                );
                assert!(
                    !proven(&recorded, &seat, (Some(&changed), Some(&look)), same),
                    "before: {why}"
                );
                if why != "a respawned pane" {
                    assert!(
                        !proven(&recorded, &seat, (Some(&changed), Some(&changed)), same),
                        "both: {why}"
                    );
                }
            }
            assert!(!proven(&recorded, &seat, (None, Some(&look)), same));
            assert!(!proven(&recorded, &seat, (Some(&look), None), same));
            assert!(!proven(&recorded, &seat, (Some(&look), Some(&look)), None));
            let rewritten = Recorded {
                release: "0.175.0".to_owned(),
                ..recorded.clone()
            };
            assert!(
                !proven(
                    &recorded,
                    &seat,
                    (Some(&look), Some(&look)),
                    Some(&rewritten)
                ),
                "a record rewritten under the capture"
            );
        }
    }
}
