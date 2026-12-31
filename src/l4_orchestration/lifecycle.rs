//! `_end`, `_stop` and `_compact`: the three destructive lifecycle operations,
//! whole, in the core.
//!
//! Each STEP is its own core entry (`_end-local-teardown`, `_archive-publish`,
//! `_compact-freeze` and the rest); this module owns the ORDER, and the order
//! is the whole contract:
//!
//! 1. the per-session **lifecycle lock** is taken before the target is
//!    classified and held through the last removal, so a start or resume can
//!    never land inside an end;
//! 2. the session is **positively identified on its own recorded server** and
//!    its kill is **verified** — an unverifiable kill returns before anything
//!    is snapshotted, let alone deleted;
//! 3. git has its say (commit, then push) on a tree nothing is writing to any
//!    more;
//! 4. the **archive is published** — mandatory on a keep, after the verified
//!    stop and after git, and BEFORE any live state is removed, so a failed
//!    archive fails the end with the whole session still on disk;
//! 5. only then is the live state removed.

pub(crate) mod aliases;
pub(crate) mod bound;
pub(crate) mod claims;
pub(crate) mod compaction;
pub(crate) mod end;
mod fleet;

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::conversation::{CUT_WORDS, TURN_CUT};
use crate::error::with_status;
use crate::inventory::ServerId;
use crate::meta::{self, Selector, ServerSelector};
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::tmux::StopProbe;
use crate::transport;

/// How long a lifecycle operation waits for the per-session lock.
const LIFECYCLE_WAIT: Duration = Duration::from_secs(15);

/// `<AE_HOME>/sessions`.
pub(crate) fn sessions_dir(root: &Path) -> PathBuf {
    crate::inventory::Roots::under(root).sessions().to_owned()
}

/// `<AE_HOME>/worktrees`.
pub(crate) fn worktrees_dir(root: &Path) -> PathBuf {
    crate::inventory::Roots::under(root).worktrees().to_owned()
}

/// Take the per-session lifecycle lock — `<sessions>/.lifecycle.<name>.lock`.
pub(crate) fn lock(root: &Path, name: &str) -> io::Result<fs::File> {
    let sessions = sessions_dir(root);
    fs::create_dir_all(&sessions)?;
    lock_in(&sessions, name, LIFECYCLE_WAIT)
}

/// The same lock, in the session directory `sessions` that holds it, waited
/// for at most `wait`: the watchdog's own writers take it without waiting.
pub(crate) fn lock_in(sessions: &Path, name: &str, wait: Duration) -> io::Result<fs::File> {
    crate::store::lock(&sessions.join(format!(".lifecycle.{name}.lock")), wait)
}

/// The session-name grammar — `^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$`.
pub(crate) fn name_is_valid(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    name.len() <= 128 && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether `name` may be used to reach an EXISTING session.
pub(crate) fn name_is_usable(root: &Path, name: &str) -> bool {
    if name_is_valid(name) {
        return true;
    }
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return false;
    }
    // The pre-grammar arm.
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the frozen legacy-name arm — an existing direct-child session directory is usable even when its name predates the grammar"
    )]
    let meta = fs::symlink_metadata(sessions_dir(root).join(name));
    meta.is_ok_and(|m| m.is_dir())
}

/// The tmux server a session's own meta records, or the refusal to guess.
pub(crate) fn server_of(bytes: &[u8]) -> ServerSelector {
    meta::Meta::parse(&String::from_utf8_lossy(bytes)).server_selector()
}

/// A meta value as an owned lossy string, empty when the key is absent.
pub(crate) fn meta_value(bytes: &[u8], key: &str) -> String {
    meta::first_value(bytes, key).map_or_else(String::new, |value| {
        String::from_utf8_lossy(value).into_owned()
    })
}

/// Older launches could leave two exact tmux names sharing one state directory.
/// Permit stopping the extra one only with its own matching session stamp.
fn live_twin(dir: &Path, name: &str) -> bool {
    let Some(bytes) = aliases::plain_bytes(dir, crate::store::META) else {
        return false;
    };
    let ServerSelector::Positive(selector) = server_of(&bytes) else {
        return false;
    };
    let server = ServerId::Selected(selector);
    let id = meta::session_id_of(&bytes);
    crate::archive::is_canonical_uuid(&id)
        && transport::observe_session_stamp(&server, name).is_some_and(|stamp| stamp.uuid == id)
}

/// The EXACT live session id for `name` on `server`, or `None` when it is not
/// live there.
pub(crate) fn live_id(server: &ServerId, name: &str) -> Option<String> {
    transport::observe_session_id(server, name)
}

/// Kill an exactly-identified session on its recorded server and VERIFY it
/// died — the ONE answer to "is it gone" that `stop`, `end` and `compact`
/// share so the three cannot drift into
/// disagreeing.
pub(crate) fn kill_verified(
    server: &ServerId,
    name: &str,
    retry: &str,
    session_id: &str,
    err: &mut impl Write,
) -> io::Result<bool> {
    kill_verified_with(server, name, retry, session_id, None, err)
}

/// [`kill_verified`], with every kill fenced to `fence` when the caller proved
/// one: the server then kills only the incarnation that proof named. `retry`
/// is the whole command a refusal tells the caller to run again.
fn kill_verified_with(
    server: &ServerId,
    name: &str,
    retry: &str,
    session_id: &str,
    fence: Option<&crate::tmux::SessionStamp>,
    err: &mut impl Write,
) -> io::Result<bool> {
    let views = match fence {
        None => transport::stop_views(server, session_id),
        Some(stamp) => transport::stop_views_fenced(server, stamp),
    };
    let mut probe = transport::verify_session_absent(server, name);
    if probe == StopProbe::Unknown {
        // The kill may have removed the last session, so the server can be
        // mid-exit while the verify asks — and a client that connected
        // before the exit finished reads `server exited unexpectedly`,
        // which proves nothing. Re-ask ONCE past a breath: the re-read
        // crosses the same strict proof, so a still-unreachable server
        // refuses exactly as before.
        std::thread::sleep(transport::KILL_VERIFY_SETTLE);
        probe = transport::verify_session_absent(server, name);
    }
    match probe {
        StopProbe::Absent => views_refusal(name, retry, &views, err),
        StopProbe::Present => {
            writeln!(
                err,
                "Error: could not kill session '{name}' — still alive; state preserved. Retry '{retry}'."
            )?;
            Ok(false)
        }
        StopProbe::Unknown => {
            writeln!(
                err,
                "Error: cannot verify '{name}' was killed (its tmux server is unreachable) — state preserved."
            )?;
            Ok(false)
        }
    }
}

/// Whether a session whose tmux session is gone left no pane view holding its
/// windows — a view of it would keep its harnesses running — saying on `err`
/// why not, with the whole command `retry` to run again. State is preserved
/// either way.
fn views_refusal(
    name: &str,
    retry: &str,
    views: &transport::StopViews,
    err: &mut impl Write,
) -> io::Result<bool> {
    match views {
        transport::StopViews::Clear => Ok(true),
        transport::StopViews::Held(held) => {
            writeln!(
                err,
                "Error: session '{name}' is gone, but pane view session(s) {} still hold its windows, so its agents still run — state preserved. Retry '{retry}'.",
                held.join(", ")
            )?;
            Ok(false)
        }
        transport::StopViews::Unreadable => {
            writeln!(
                err,
                "Error: cannot verify that no pane view of '{name}' still holds its windows — state preserved. Retry '{retry}'."
            )?;
            Ok(false)
        }
    }
}

/// For a session whose tmux session is already gone: kill the pane views
/// recorded as views of it on its recorded server, and whether none is left.
pub(crate) fn views_gone(
    server: &ServerId,
    dir: &Path,
    name: &str,
    retry: &str,
    err: &mut impl Write,
) -> io::Result<bool> {
    let views = transport::orphan_views(server, &meta::session_id_in(dir));
    views_refusal(name, retry, &views, err)
}

/// Every ae session the state root knows about, live or stopped — the union
/// `end all` and `stop all` enumerate, in directory order made deterministic by
/// a sort.
pub(crate) fn all_sessions(root: &Path) -> Vec<String> {
    census(root).ok().flatten().unwrap_or_default()
}

/// [`all_sessions`], but a census that could not be TAKEN says so.
///
/// The difference is not cosmetic, and it is why this exists. `end all` and
/// `stop all` may treat an unreadable sessions root as nothing to do: they act
/// on what they found, and finding nothing means doing nothing. The upgrade
/// sweep may NOT. It decides which version directories no session records any
/// more, and an empty answer there authorises DELETING the core a session is
/// running on — measured: with the sessions root at mode 000 the publish
/// returned success, removed the old version, and left every meta naming a file
/// that was gone. A census that failed and a census that found nothing must
/// therefore be different values.
///
/// An entry whose `file_type` cannot be read is a failure too, for the same
/// reason: skipping it silently drops a session from the keep-set. That is why
/// a missing sessions ROOT is `Ok(None)` rather than an empty list: it is the
/// one reading where "found nothing" and "could not look" genuinely coincide,
/// and it must not be spelled the same way as a `NotFound` raised by an entry
/// that vanished mid-walk — that one is a partial reading like any other.
///
/// # Errors
///
/// The underlying [`io::Error`] — the root could not be enumerated for any
/// reason but its absence, or one of its entries could not be classified.
pub(crate) fn census(root: &Path) -> io::Result<Option<Vec<String>>> {
    let Some(entries) = session_entries(root)? else {
        return Ok(None);
    };
    let mut names: Vec<String> = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if entry.file_type()?.is_dir() {
            names.push(name);
        }
    }
    names.sort();
    Ok(Some(names))
}

/// The census's directory read, shared with alias maintenance. Classification
/// stays with the caller: the census includes real directories only.
pub(super) fn session_entries(root: &Path) -> io::Result<Option<fs::ReadDir>> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: `end all` / `stop all` enumerate the sessions root — the frozen list_ae_sessions + iter_stopped_sessions union"
    )]
    match fs::read_dir(sessions_dir(root)) {
        Ok(entries) => Ok(Some(entries)),
        // A state root that has never had a session. Not a failure to look.
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(why) => Err(why),
    }
}

/// Every session under `root` whose meta records `id` as its `session_id`:
/// where a request pinned by that id lives now, whatever it is called.
///
/// # Errors
///
/// As [`census`]: the sessions could not all be enumerated.
pub(crate) fn sessions_with_id(root: &Path, id: &str) -> io::Result<Vec<String>> {
    let sessions = sessions_dir(root);
    Ok(census(root)?
        .unwrap_or_default()
        .into_iter()
        .filter(|name| crate::meta::session_id_in(&sessions.join(name)) == id)
        .collect())
}

/// Whether the canonical session id `id` still has a live state directory
/// under the same state root as `dir`.
///
/// `Gone` is the proof that the session no longer exists. `dir` must sit in an
/// ae sessions layout ([`crate::inventory::Roots::home_of`]). Every live
/// session directory under that root must yield exactly one canonical
/// `session_id`, and `id` must be none of them. A removed directory and an
/// archived session are the same proof: an archive is not a live session
/// directory. A non-canonical id, a directory outside that layout, an
/// unreadable sessions root, or any live directory whose id is missing,
/// duplicated or unreadable is [`SessionLife::Unknown`]. Callers keep their
/// hold then (fail closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionLife {
    /// One live session directory records `id`.
    Live,
    /// The census was complete and no live directory records `id`.
    Gone,
    /// Absence could not be proved.
    Unknown,
}

/// [`SessionLife`] for the session `dir` belongs to and the canonical id `id`.
#[must_use]
pub(crate) fn session_life(dir: &Path, id: &str) -> SessionLife {
    if !crate::archive::is_canonical_uuid(id) {
        return SessionLife::Unknown;
    }
    let Some(home) = crate::inventory::Roots::home_of(dir) else {
        return SessionLife::Unknown;
    };
    let Ok(Some(names)) = census(home) else {
        return SessionLife::Unknown;
    };
    let sessions = sessions_dir(home);
    let mut hits = 0usize;
    for name in names {
        match one_live_id(&sessions.join(name)) {
            Ok(found) if found == id => hits += 1,
            Ok(_) => {}
            Err(()) => return SessionLife::Unknown,
        }
    }
    match hits {
        0 => SessionLife::Gone,
        1 => SessionLife::Live,
        _ => SessionLife::Unknown,
    }
}

/// The one canonical `session_id` of the session at `dir`.
///
/// `Err` when the meta cannot be read or does not say exactly one canonical id.
fn one_live_id(dir: &Path) -> Result<String, ()> {
    let bytes = meta::read_bytes(dir).map_err(|_| ())?;
    let Some(raw) = meta::sole_value(&bytes, "session_id") else {
        return Err(());
    };
    let Ok(text) = std::str::from_utf8(raw) else {
        return Err(());
    };
    let id = crate::archive::canonical_uuid(text);
    if crate::archive::is_canonical_uuid(&id) {
        Ok(id)
    } else {
        Err(())
    }
}

/// Whether `path` is a directory, following symlinks.
pub(crate) fn dir_exists(path: &Path) -> bool {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the lifecycle paths must know whether a recorded work dir, origin or session dir is there before acting on it"
    )]
    let meta = fs::metadata(path);
    meta.is_ok_and(|m| m.is_dir())
}

/// Whether `path` exists at all, following symlinks.
pub(crate) fn path_exists(path: &Path) -> bool {
    path_metadata(path).is_ok()
}

/// [`path_exists`] with its error kept: a resume probe must tell an absent
/// conversation from one it could not look for.
pub(crate) fn path_metadata(path: &Path) -> std::io::Result<fs::Metadata> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the archive plan asks whether a session's memory files are present before calling a target unarchivable, and a resume probe whether a tool's conversation is"
    )]
    fs::metadata(path)
}

// ---- `_stop` ---------------------------------------------------------------

/// The `ae stop` usage.
const STOP_USAGE: &str = "Usage: _stop <session-name|all> [-y] [--self] [--reason <text>]";

/// `_stop <name|all> [-y] [--self|--handoff|--supervise]` — the whole stop
/// operation, in one order: the argv, the caller's own session, the target,
/// then the route.
pub(crate) fn run_stop(
    root: &Path,
    tail: &[String],
    observed: Option<&crate::rename::Entry>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    // `--reason <text>` first: it is the caller's own words, whatever else the tail says, and the bound
    // grammar below never sees them.
    let (who, tail) = match lift_who(tail, || {
        observed.map_or_else(|| HUMAN_ACTOR.to_owned(), crate::rename::Entry::actor)
    }) {
        Ok(lifted) => lifted,
        Err(why) => {
            writeln!(err, "Error: {why}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let tail = tail.as_slice();
    // `--pane <id>`: the caller's own pane (the shim passes `$TMUX_PANE`, or
    // the operator's explicit `--pane=<id>` from a run-shell child, where the
    // inherited $TMUX_PANE names a FOREIGN pane).
    let (pane, words) = split_pane_flag(tail);
    // `--expect-*`: the identity a menu confirmation proved, which only the
    // detached supervisor re-proves under the target's lifecycle lock.
    let (expect, words) = match split_expectation(&words) {
        Ok((Expectation::Bound(name, uuid, owner_input), _)) => {
            let bound = bound::Request {
                name: &name,
                uuid: &uuid,
                owner_input: owner_input.as_deref(),
                reason: &who.reason,
            };
            return bound::run(root, &bound, (&pane_words(tail), &who.actor), out, err);
        }
        Ok((Expectation::Confirmed(expect), words)) => (Some(expect), words),
        Ok((Expectation::None, words)) => (None, words),
        Err(reason) => {
            writeln!(err, "Error: {reason}")?;
            return Ok(EXIT_USAGE);
        }
    };
    // Only a client handoff can carry refused names, validated before any event.
    if let [mode, all, payload, extra @ ..] = words.as_slice()
        && all == "all"
        && matches!(mode.as_str(), "--handoff" | "--supervise")
        && expect.is_none()
    {
        let Some(fleet) = fleet::Frozen::parse(payload, extra, mode == "--handoff") else {
            writeln!(err, "Error: invalid frozen fleet. Nothing was stopped.")?;
            return Ok(EXIT_USAGE);
        };
        if mode == "--handoff" {
            fleet.record(root, &who, err);
            return start_stop_supervisor(root, all, &who, Some(payload), err);
        }
        return fleet.supervise(root, &who, out, err);
    }
    let args = match stop_words(&words) {
        Ok(args) => args,
        Err(line) => {
            writeln!(err, "{line}")?;
            return Ok(EXIT_USAGE);
        }
    };
    // The caller's own session is read for EVERY form, an explicit target and
    // the internal modes included, and only after the argv is known good.
    let caller_server = crate::doors::caller_server();
    let resolution = caller_resolution(root, caller_server.as_ref(), &pane);
    let caller_session = resolution.as_ref().ok().cloned();
    let aim = match stop_target(&args, caller_session.as_deref()) {
        Ok(aim) => aim,
        Err(why) => return no_aim(why, &resolution, &pane, err),
    };
    if let Some(line) = stop_refusal(root, &aim.target) {
        writeln!(err, "{line}")?;
        return Ok(EXIT_FAILED);
    }
    match early_route(&aim, &args, expect.is_some()) {
        Early::SelfAll => {
            writeln!(
                err,
                "Error: --self names the session you are in — it cannot be combined with 'all'."
            )?;
            return Ok(EXIT_USAGE);
        }
        Early::Supervise | Early::Handoff if aim.target == "all" && expect.is_none() => {
            writeln!(err, "Error: missing frozen fleet. Nothing was stopped.")?;
            return Ok(EXIT_USAGE);
        }
        Early::Supervise => {
            let proof = Proof::Single(expect.as_ref());
            return supervise_one(root, &aim.target, proof, &who, out, err);
        }
        Early::ExpectPublic => {
            writeln!(
                err,
                "Error: --expect-* describes one supervised stop and belongs with --supervise."
            )?;
            return Ok(EXIT_USAGE);
        }
        Early::Handoff => return start_stop_supervisor(root, &aim.target, &who, None, err),
        Early::Public => {}
    }
    let own = caller_session.as_deref();
    let names = if aim.target == "all" {
        stop_all_names(root, err)?
    } else {
        Vec::new()
    };
    let own_in_census = own.is_some_and(|own| names.iter().any(|name| name == own));
    match late_route(&aim, own, own_in_census) {
        Late::Fleet(own) => fleet_supervised((root, names), own, args.yes, &who, out, err),
        Late::SelfStop => self_supervised(root, &aim.target, args.yes, &who, out, err),
        Late::All => stop_public_all(root, names, args.yes, &who, out, err),
        Late::One => stop_public_one(root, &aim.target, &who, out, err),
    }
}

fn stop_refusal(root: &Path, target: &str) -> Option<String> {
    if target == "all" || !name_is_usable(root, target) {
        return None;
    }
    aliases::refusal(root, target, aliases::Request::Stop)
}

/// A stop with no session to be about: the line that says why, and its exit.
fn no_aim(
    why: NoAim,
    resolution: &std::result::Result<String, CallerGap>,
    pane: &str,
    err: &mut impl Write,
) -> io::Result<u8> {
    match why {
        NoAim::SelfWithoutCaller => {
            writeln!(
                err,
                "Error: --self with no session name {NEEDS_PANE}; this one is not an ae agent pane."
            )?;
            Ok(EXIT_FAILED)
        }
        NoAim::Usage => {
            if let Err(gap) = resolution {
                writeln!(
                    err,
                    "Error: with no session name, ae stop {NEEDS_PANE}; {}.",
                    gap.cause(pane)
                )?;
            }
            writeln!(err, "{STOP_USAGE}")?;
            Ok(EXIT_USAGE)
        }
    }
}

/// The census of `stop all`: sessions down since a restart are named apart.
fn stop_all_names(root: &Path, err: &mut impl Write) -> io::Result<Vec<String>> {
    let (gone, names): (Vec<_>, Vec<_>) = all_sessions(root).into_iter().partition(|name| {
        end::gone_words(&sessions_dir(root).join(name), name, "").is_some_and(|words| words.0)
    });
    if !gone.is_empty() {
        let (count, list) = (gone.len(), gone.join(", "));
        writeln!(err, "{count} session(s) down since the restart: {list}.")?;
    }
    Ok(names)
}

/// `_stop all` from outside the fleet: confirm, then stop each recorded
/// session in census order and count every failure.
fn stop_public_all(
    root: &Path,
    names: Vec<String>,
    yes: bool,
    who: &Stopper,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    if names.is_empty() {
        writeln!(out, "No running ae sessions.")?;
        return Ok(0);
    }
    if !yes && !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        confirm_fleet_stop(names.len(), out, err)?;
        return Ok(EXIT_FAILED);
    }
    let count = names.len();
    let fleet = fleet::Frozen::capture(root, names, err)?;
    if !yes && !confirm_fleet_stop(count, out, err)? {
        return Ok(EXIT_FAILED);
    }
    fleet.record(root, who, err);
    let mut failures = fleet.skipped;
    for (index, (name, id)) in fleet.members.iter().enumerate() {
        let carry = u8::from(failures > 0 || index + 1 < fleet.members.len());
        // A stopped session in the roster is not a failure of `stop all`:
        // the fleet form's job is that nothing is left running, and one
        // already down satisfies it.
        match stop_recorded(root, name, Proof::Fleet(id), carry, who, out, err)? {
            StopOutcome::Stopped(_) => {}
            // Down, but a pane view of it may still run its agents.
            StopOutcome::AlreadyStopped => {
                if !orphans_gone(root, name, err)? {
                    failures += 1;
                }
            }
            // `Refused` belongs to a confirmed stop, which the fleet form
            // never is; it is counted as a failure rather than ignored.
            StopOutcome::Failed | StopOutcome::Refused(_) => failures += 1,
        }
    }
    if failures > 0 {
        writeln!(
            err,
            "{failures} session(s) failed to stop. See errors above."
        )?;
        return Ok(EXIT_FAILED);
    }
    Ok(0)
}

/// `_stop <name>` of one session the caller is not known to be inside.
fn stop_public_one(
    root: &Path,
    target: &str,
    who: &Stopper,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    if !name_is_usable(root, target) {
        writeln!(err, "ae: '{target}' is not a usable session name.")?;
        return Ok(EXIT_FAILED);
    }
    match stop_recorded(root, target, Proof::Single(None), 0, who, out, err)? {
        StopOutcome::Stopped(_) => Ok(0),
        StopOutcome::AlreadyStopped | StopOutcome::Failed | StopOutcome::Refused(_) => {
            Ok(EXIT_FAILED)
        }
    }
}

/// The words of a `_stop` tail once the pane pair and the expectation are
/// lifted.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct StopArgs {
    /// The first plain word, empty when none was given.
    target: String,
    yes: bool,
    /// The caller asserts it is running INSIDE the target.
    is_self: bool,
    worker: Worker,
}

/// Which internal stop the tail asks for. Ordered: `--supervise` wins over
/// `--handoff` whichever comes first.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Worker {
    /// The public forms.
    #[default]
    None,
    /// `--handoff`: a tmux `run-shell` job starts this, then exits before the
    /// detached supervisor kills the job's target session.
    Handoff,
    /// `--supervise`: the detached worker `--self` starts.
    Supervise,
}

/// The flags, left to right; the first unknown flag or extra word is the
/// refusal line.
fn stop_words(words: &[String]) -> std::result::Result<StopArgs, String> {
    let mut args = StopArgs::default();
    for arg in words {
        match arg.as_str() {
            "-y" | "--yes" => args.yes = true,
            "--self" => args.is_self = true,
            "--supervise" => args.worker = Worker::Supervise,
            "--handoff" => args.worker = args.worker.max(Worker::Handoff),
            flag if flag.starts_with('-') => {
                return Err(format!(
                    "Error: unknown flag '{flag}'. Use -y/--yes or --self."
                ));
            }
            name if args.target.is_empty() => name.clone_into(&mut args.target),
            extra => {
                return Err(format!(
                    "Error: unexpected extra argument '{extra}' — _stop takes one session name (or 'all')."
                ));
            }
        }
    }
    Ok(args)
}

/// The session a stop is about, decided ONCE: every later route reads this.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Aim {
    target: String,
    /// Asserted by `--self`, or inferred from a bare stop inside a session.
    is_self: bool,
}

/// Why a stop has no session to be about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoAim {
    /// `--self` with no name, from a caller ae could not place.
    SelfWithoutCaller,
    /// No name and nothing to infer one from.
    Usage,
}

/// A named target is taken as given; a bare stop is about the caller's own
/// session, which it then stops as `--self`.
fn stop_target(args: &StopArgs, own: Option<&str>) -> std::result::Result<Aim, NoAim> {
    let aim = match own {
        _ if !args.target.is_empty() => Aim {
            target: args.target.clone(),
            is_self: args.is_self,
        },
        Some(own) => Aim {
            target: own.to_owned(),
            is_self: true,
        },
        None if args.is_self => return Err(NoAim::SelfWithoutCaller),
        None => return Err(NoAim::Usage),
    };
    if aim.target.is_empty() {
        return Err(NoAim::Usage);
    }
    Ok(aim)
}

/// The routes decided before the caller's own session counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Early {
    /// `--self` is a claim about ONE session.
    SelfAll,
    Supervise,
    /// `--expect-*` belongs with `--supervise` only.
    ExpectPublic,
    Handoff,
    /// None of the above: the public forms.
    Public,
}

fn early_route(aim: &Aim, args: &StopArgs, expecting: bool) -> Early {
    if aim.is_self && aim.target == "all" {
        Early::SelfAll
    } else if args.worker == Worker::Supervise {
        Early::Supervise
    } else if expecting {
        Early::ExpectPublic
    } else if args.worker == Worker::Handoff {
        Early::Handoff
    } else {
        Early::Public
    }
}

/// The public forms, once the caller's own session is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Late<'a> {
    /// `all` from inside a session the fleet holds: the caller's own session
    /// is among the targets.
    Fleet(&'a str),
    /// The caller's own session, named or asserted.
    SelfStop,
    /// `all` from outside the fleet.
    All,
    /// One other session.
    One,
}

/// `own_in_census`: whether the census holds the caller's own session, asked
/// only for `all`.
fn late_route<'a>(aim: &Aim, own: Option<&'a str>, own_in_census: bool) -> Late<'a> {
    if let Some(own) = own {
        if aim.target == "all" && own_in_census {
            return Late::Fleet(own);
        }
        if aim.target == own {
            return Late::SelfStop;
        }
    }
    if aim.is_self {
        Late::SelfStop
    } else if aim.target == "all" {
        Late::All
    } else {
        Late::One
    }
}

/// `stop all`'s check on a session it found already down: no pane view of it
/// is left on its recorded server. A session with no positive record had no
/// server a view could be made on.
fn orphans_gone(root: &Path, name: &str, err: &mut impl Write) -> io::Result<bool> {
    let dir = sessions_dir(root).join(name);
    let Ok(bytes) = meta::read_bytes(&dir) else {
        return Ok(true);
    };
    let ServerSelector::Positive(selector) = server_of(&bytes) else {
        return Ok(true);
    };
    views_gone(
        &ServerId::Selected(selector),
        &dir,
        name,
        &format!("ae stop {name}"),
        err,
    )
}

/// What a CONFIRMED stop expects to find when it finally runs.
///
/// The session menu proves these when it builds the confirmation and again
/// when the human answers, but neither moment holds the target's lifecycle
/// lock. They travel with the operation so the one place that does hold that
/// lock can prove them a last time, immediately before the kill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StopExpectation {
    /// The tmux session id the human was shown.
    pub(crate) session_id: String,
    /// ae's own identity for that session's state directory.
    pub(crate) uuid: String,
    /// The tmux server process the click happened on.
    pub(crate) server_pid: String,
    /// The epoch second that server started.
    pub(crate) server_start: String,
    /// The epoch second after which the confirmation is stale. Carried, never
    /// renewed: a supervisor that starts late is as stale as its answer.
    pub(crate) deadline: i64,
    /// The client that asked, for the one-line outcome.
    pub(crate) client: String,
    /// That client's process. A tty path is reused, so the name alone cannot
    /// tell the attachment that answered from the next one to take its place.
    pub(crate) client_pid: String,
    /// The server the click happened on, carried explicitly.
    ///
    /// NOT read back from the target's metadata: that file is mutable, can
    /// lose its selector and can disappear, and the human waiting for an
    /// answer is on this server whatever the target's directory says.
    pub(crate) server: ServerId,
    /// Settings Pause requires the raw target role to remain exact under lock.
    pub(crate) require_meta_agent: bool,
}

impl StopExpectation {
    /// The expectation of a confirmation nobody attached to tmux answered:
    /// `ae app` outside tmux asks in its own modal, so there is no client to
    /// name or to tell. Both client fields are empty; every other identity is
    /// proven under the lock as for a client's.
    pub(crate) fn unattended(
        session_id: String,
        uuid: String,
        identity: crate::tmux::ServerIdentity,
        deadline: i64,
        server: ServerId,
    ) -> Self {
        Self {
            session_id,
            uuid,
            server_pid: identity.pid,
            server_start: identity.start,
            deadline,
            client: String::new(),
            client_pid: String::new(),
            server,
            require_meta_agent: false,
        }
    }

    /// Whether a tmux client answered; not when both its fields are empty.
    pub(crate) fn is_attended(&self) -> bool {
        !self.client.is_empty()
    }

    /// The `--expect-*` words a supervisor argv carries.
    fn argv_words(&self) -> Vec<String> {
        vec![
            "--expect-session-id".to_owned(),
            self.session_id.clone(),
            "--expect-uuid".to_owned(),
            self.uuid.clone(),
            "--expect-server-pid".to_owned(),
            self.server_pid.clone(),
            "--expect-server-start".to_owned(),
            self.server_start.clone(),
            "--expect-deadline".to_owned(),
            self.deadline.to_string(),
            "--expect-client".to_owned(),
            self.client.clone(),
            "--expect-client-pid".to_owned(),
            self.client_pid.clone(),
            "--expect-server-kind".to_owned(),
            server_kind_word(&self.server).to_owned(),
            "--expect-server".to_owned(),
            server_value_word(&self.server),
            "--expect-meta-agent".to_owned(),
            self.require_meta_agent.to_string(),
        ]
    }

    /// Whether the captured server is still the one that was clicked on.
    fn server_survives(&self) -> bool {
        transport::observe_server_identity(&self.server)
            .is_some_and(|found| found.pid == self.server_pid && found.start == self.server_start)
    }

    /// Whether the attachment that answered is still the one attached.
    fn clicker_survives(&self) -> bool {
        transport::observe_menu_client(&self.server, &self.client)
            .is_some_and(|client| client.pid == self.client_pid)
    }

    /// Say `text` to the clicker, and only to it.
    ///
    /// The route is the CAPTURED server and the CAPTURED attachment, both
    /// re-proven here. Nothing falls back to another client, and nothing is
    /// said at all when the human who asked is no longer there to hear it.
    fn tell_clicker(&self, text: &str) {
        // No client answered: nobody here to hear it, and an empty name would
        // address whichever client tmux calls current.
        if self.is_attended() && self.server_survives() && self.clicker_survives() {
            let _ = transport::display_client_message(&self.server, &self.client, text);
        }
    }

    /// Prove the expectation against the world, under the caller's lock.
    ///
    /// Nothing here writes, reads a migrated meta or trusts a second lookup:
    /// a target this cannot prove must come out of the operation byte for byte
    /// as it went in, and the id it returns is the ONLY one authorised to die.
    fn check(&self, dir: &Path, name: &str, now: i64) -> ExpectCheck {
        if now > self.deadline {
            return ExpectCheck::Refused(format!(
                "the confirmation for '{name}' expired before it could be applied"
            ));
        }
        if now < self.deadline - crate::session_menu::CONFIRM_WINDOW_SECS {
            return ExpectCheck::Refused(format!(
                "the confirmation for '{name}' is stamped in the future"
            ));
        }
        // THE RAW META, never a migrated one: proving the identity is what
        // earns the right to rewrite this directory, so it cannot come after.
        let Ok(bytes) = meta::read_bytes(dir) else {
            return ExpectCheck::Refused(format!("ae cannot read the metadata of '{name}'"));
        };
        if self.require_meta_agent && meta::meta_agent_role(&bytes) != meta::MetaAgentRole::Role {
            return ExpectCheck::Refused(format!(
                "'{name}' no longer proves the orchestrator role"
            ));
        }
        // EXACTLY ONE row: a doubled identity does not say which was confirmed.
        let uuid = meta::sole_value(&bytes, "session_id")
            .map(|value| crate::archive::canonical_uuid(&String::from_utf8_lossy(value)));
        if uuid.as_deref() != Some(self.uuid.as_str()) {
            return ExpectCheck::Refused(format!(
                "the state directory of '{name}' was replaced since it was confirmed"
            ));
        }
        // ae's OWN record must still name the server the click happened on.
        // The captured one is the authority; this only refuses a target that
        // has since been re-recorded somewhere else.
        let ServerSelector::Positive(selector) = server_of(&bytes) else {
            return ExpectCheck::Refused(format!(
                "'{name}' has no positive server record, so ae cannot prove what was confirmed"
            ));
        };
        let recorded = ServerId::Selected(selector);
        let mut sockets = crate::fleet_read::SocketPaths::live();
        if !sockets.proven_same(&self.server, &recorded) {
            return ExpectCheck::Refused(format!(
                "'{name}' is recorded on a different tmux server than the one it was confirmed on"
            ));
        }
        if !self.server_survives() {
            return ExpectCheck::Refused(format!(
                "the tmux server was replaced since '{name}' was confirmed"
            ));
        }
        // THE HUMAN WHO ANSWERED must still be there to be told what happened,
        // and must be the same attachment: a tty path outlives its client.
        if self.is_attended() && !self.clicker_survives() {
            return ExpectCheck::Refused(format!(
                "the client that confirmed '{name}' is gone, so ae will not apply its answer"
            ));
        }
        match live_id(&self.server, name) {
            // The ONE id this operation may kill. Nothing downstream looks the
            // name up again: tmux is not under ae's lifecycle lock, so a second
            // answer could name a session nobody confirmed.
            Some(live) if live == self.session_id => ExpectCheck::Proven {
                server: self.server.clone(),
                id: self.session_id.clone(),
            },
            Some(_) => ExpectCheck::Refused(format!(
                "'{name}' is a different tmux session than the one confirmed"
            )),
            // An absent session is not an unmet expectation: it is what a
            // duplicate application of one confirmation must be.
            None => ExpectCheck::Absent,
        }
    }
}

/// The `--expect-server-kind` word for one server.
fn server_kind_word(server: &ServerId) -> &'static str {
    match server {
        ServerId::Selected(Selector::Name(_)) => "name",
        ServerId::Selected(Selector::Socket(_)) => "socket",
        ServerId::Ambient => "ambient",
    }
}

/// The `--expect-server` word for one server.
fn server_value_word(server: &ServerId) -> String {
    match server {
        ServerId::Selected(Selector::Name(name)) => name.clone(),
        ServerId::Selected(Selector::Socket(path)) => path.display().to_string(),
        ServerId::Ambient => String::new(),
    }
}

/// The server an `--expect-server-kind` and `--expect-server` pair names. An
/// ambient server is whichever one the caller happened to be in, so it names
/// nothing a later process can prove.
fn server_from_words(kind: &str, value: &str) -> Option<ServerId> {
    match (kind, value) {
        ("name", name) if !name.is_empty() => {
            Some(ServerId::Selected(Selector::Name(name.to_owned())))
        }
        ("socket", path) if Path::new(path).is_absolute() => {
            Some(ServerId::Selected(Selector::Socket(PathBuf::from(path))))
        }
        _ => None,
    }
}

/// What proving a [`StopExpectation`] under the lifecycle lock found.
enum ExpectCheck {
    /// The target is the confirmed one, and this is the id it answers to.
    Proven { server: ServerId, id: String },
    /// The target is provably ae's and provably already gone.
    Absent,
    /// Something did not match. NOTHING may be written to the target.
    Refused(String),
}

/// `_session-menu apply` — the human confirmed; detach the ONE existing stop
/// supervisor, carrying the identity it must prove under the lock.
///
/// This writes NOTHING to the target. It has not held the target's lifecycle
/// lock, so it cannot yet know the directory is the one that was confirmed,
/// and an audit line in a stranger's directory is exactly the unauthorised
/// write the identity proof exists to prevent. The supervisor records the
/// human's answer once that proof has passed.
pub(crate) fn stop_confirmed(
    root: &Path,
    expect: &StopExpectation,
    name: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    stop_confirmed_via(root, expect, name, detach, out, err)
}

/// The existing detached door: what [`stop_confirmed`] starts a supervisor with.
/// A menu's confirmation is the owner's: its argv is minted for the owner, so
/// the door starts a supervisor that reads no calling pane.
fn detach(argv: &DetachedArgv) -> bool {
    crate::transport::run_detached(argv)
}

/// [`stop_confirmed`] with the detached start in the caller's hands: whether
/// `detach` started the supervisor.
pub(crate) fn stop_confirmed_via(
    root: &Path,
    expect: &StopExpectation,
    name: &str,
    detach: impl FnOnce(&DetachedArgv) -> bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    if !name_is_usable(root, name) {
        writeln!(err, "ae: '{name}' is not a usable session name.")?;
        return Ok(EXIT_FAILED);
    }
    let Some(argv) = supervisor_argv_expecting(name, Some(expect), &Stopper::owner()) else {
        writeln!(
            err,
            "Error: ae cannot name its own executable, so it cannot hand '{name}' to a supervisor — nothing was stopped."
        )?;
        return Ok(EXIT_FAILED);
    };
    if !detach(&argv) {
        writeln!(
            err,
            "Error: could not start the supervisor for '{name}' — nothing was stopped."
        )?;
        return Ok(EXIT_FAILED);
    }
    writeln!(out, "Stopping '{name}'.")?;
    Ok(0)
}

/// `stop all` without `-y`: ask on a terminal, refuse without one.
fn confirm_fleet_stop(
    count: usize,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<bool> {
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        writeln!(
            err,
            "Error: 'stop all' stops every running ae session ({count}), and there is no terminal to confirm on."
        )?;
        writeln!(err, "  Re-run with -y: ae stop all -y")?;
        writeln!(err, "  Nothing was stopped.")?;
        return Ok(false);
    }
    with_status(
        EXIT_FAILED,
        write!(out, "Stop all {count} running ae session(s)? [y/N] "),
    )?;
    with_status(EXIT_FAILED, out.flush())?;
    let mut reply = String::new();
    let answered = std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut reply)
        .is_ok_and(|read| read > 0);
    let reply = reply.trim_start();
    if !answered || !(reply.starts_with('y') || reply.starts_with('Y')) {
        with_status(EXIT_FAILED, writeln!(out, "Nothing was stopped."))?;
        return Ok(false);
    }
    Ok(true)
}

#[derive(Clone, Copy)]
enum Proof<'a> {
    Single(Option<&'a StopExpectation>),
    Fleet(&'a str),
}

impl<'a> Proof<'a> {
    fn menu(self) -> Option<&'a StopExpectation> {
        match self {
            Self::Single(expect) => expect,
            Self::Fleet(_) => None,
        }
    }
}

/// One target's stop, RECORDED in that target's own events log whatever the
/// caller's streams were: the request before, the outcome after.
fn stop_recorded(
    root: &Path,
    name: &str,
    proof: Proof<'_>,
    carry: u8,
    who: &Stopper,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<StopOutcome> {
    let expect = proof.menu();
    let dir = sessions_dir(root).join(name);
    // An ORDINARY stop owns its target by construction, so it brackets the
    // operation from out here. A CONFIRMED one does not own anything yet:
    // BOTH of its lines are written by `stop_one`, inside the lock it proved
    // the identity under, so no window exists in which this process has
    // written to a directory it never proved was the confirmed one.
    if expect.is_some() {
        return stop_one(root, name, proof, who, out, err);
    }
    emit_stop_event(
        who,
        &dir,
        name,
        STOP_REQUEST_ACTION,
        &with_reason("stop requested", &who.reason),
    );
    let mut captured_out = Vec::new();
    let mut captured_err = Vec::new();
    let outcome = stop_one(root, name, proof, who, &mut captured_out, &mut captured_err)?;
    emit_stop_event(
        who,
        &dir,
        name,
        STOP_RESULT_ACTION,
        &stop_summary(&outcome, &captured_err),
    );
    let code = if matches!(outcome, StopOutcome::Failed | StopOutcome::Refused(_)) {
        EXIT_FAILED
    } else {
        carry
    };
    let output = with_status(code, out.write_all(&captured_out));
    err.write_all(&captured_err)?;
    output?;
    Ok(outcome)
}

/// The durable one-line result of one stop.
fn stop_summary(outcome: &StopOutcome, captured_err: &[u8]) -> String {
    match outcome {
        StopOutcome::Stopped(_) => {
            // A successful stop may still carry migration or client-handoff
            // warnings; retain every captured warning in the durable result.
            let warning = String::from_utf8_lossy(captured_err).trim().to_owned();
            if warning.is_empty() {
                STOPPED_SUMMARY.to_owned()
            } else {
                format!("{STOPPED_SUMMARY}; {warning}")
            }
        }
        StopOutcome::AlreadyStopped => ALREADY_STOPPED_SUMMARY.to_owned(),
        StopOutcome::Failed => format!("FAILED: {}", String::from_utf8_lossy(captured_err).trim()),
        // NOT OURS TO WRITE TO. A refused identity leaves the directory alone,
        // and this summary is never emitted for it.
        StopOutcome::Refused(_) => String::new(),
    }
}

/// The journal spelling of the owner at their own terminal.
const HUMAN_ACTOR: &str = "human";

/// Who stops a session and why. `actor` is the spelling the lifecycle
/// journals use ([`crate::fleetfeed::actor_word`] turns it into the feed's
/// word) and `reason` the owner's words, already one clean capped line, or
/// empty. No identity rides an argv: a detached supervisor started by the
/// asking seat inherits that seat's pane and reads it as any command does,
/// and one that carries the owner's confirmation is the owner's.
#[derive(Debug, Clone, Default)]
pub(crate) struct Stopper {
    pub(crate) actor: String,
    pub(crate) reason: String,
}

impl Stopper {
    /// The owner at their own terminal, with no reason.
    pub(crate) fn owner() -> Self {
        Self {
            actor: HUMAN_ACTOR.to_owned(),
            reason: String::new(),
        }
    }

    /// Whether the owner is the actor: an empty actor, `human`, or any pane
    /// that is not an agent seat.
    fn is_owner(&self) -> bool {
        self.actor.is_empty() || crate::fleetfeed::actor_word(&self.actor) == "owner"
    }

    /// The origin of a supervisor this actor starts: the owner's act reads no
    /// calling pane, a seat's keeps the seat that started it.
    pub(crate) fn origin(&self) -> Origin {
        if self.is_owner() {
            Origin::Owner
        } else {
            Origin::Inherited
        }
    }

    /// The actor a stop or end row of the session's own journal names: the
    /// seat or the orchestrator that ran it, else `human`.
    pub(crate) fn journal_actor(&self) -> &str {
        if self.is_owner() {
            HUMAN_ACTOR
        } else {
            &self.actor
        }
    }

    /// The words that carry this stopper across a detached argv: the reason,
    /// when there is one. `joined` spells `--reason=text` for the end.
    pub(crate) fn carried(&self, joined: bool) -> Vec<String> {
        match (self.reason.is_empty(), joined) {
            (true, _) => Vec::new(),
            (false, true) => vec![format!("--reason={}", self.reason)],
            (false, false) => vec!["--reason".to_owned(), self.reason.clone()],
        }
    }
}

/// Who runs a `_stop` or `_end` and why, lifted out of `tail` FIRST: the
/// reason, then the actor, which is what `observed` reads of the calling pane
/// and nothing a word of the argv says. A seat that is proved at the entry
/// stays that seat whatever mode word it passes; the supervisors ae starts
/// for an owner's own act (a menu click, a tmux prompt's handoff) run with no
/// calling pane, so they read as the owner.
///
/// # Errors
///
/// The refusal line, without its `Error:` lead.
pub(crate) fn lift_who(
    tail: &[String],
    observed: impl FnOnce() -> String,
) -> std::result::Result<(Stopper, Vec<String>), String> {
    let (reason, tail) = split_reason(tail)?;
    Ok((
        Stopper {
            actor: observed(),
            reason,
        },
        tail,
    ))
}

/// `--reason <text>` out of a `_stop` or `_end` tail: the text as the feed
/// keeps it (one clean line, capped), and the tail without the two words.
/// Given twice, without a text or with a text that is empty once cleaned is
/// the refusal.
///
/// # Errors
///
/// The refusal line, without its `Error:` lead.
pub(crate) fn split_reason(tail: &[String]) -> std::result::Result<(String, Vec<String>), String> {
    let mut reason: Option<String> = None;
    let mut words = Vec::with_capacity(tail.len());
    let mut rest = tail.iter();
    while let Some(arg) = rest.next() {
        let value = if arg == "--reason" {
            let Some(text) = rest.next() else {
                return Err("--reason requires a text.".to_owned());
            };
            text.as_str()
        } else if let Some(text) = arg.strip_prefix("--reason=") {
            text
        } else {
            words.push(arg.clone());
            continue;
        };
        if reason.is_some() {
            return Err("--reason may be given only once.".to_owned());
        }
        let text = crate::fleetfeed::clean(value, crate::fleetfeed::TEXT_CAP);
        if text.is_empty() {
            return Err("--reason requires a text.".to_owned());
        }
        reason = Some(text);
    }
    Ok((reason.unwrap_or_default(), words))
}

/// `base`, and the reason when there is one, as a stop row's summary.
pub(crate) fn with_reason(base: &str, reason: &str) -> String {
    if reason.is_empty() {
        base.to_owned()
    } else {
        format!("{base} (reason: {reason})")
    }
}

/// The fleet feed's `stopped` row of a session a stop just proved gone.
pub(crate) fn feed_stopped(
    root: &Path,
    dir: &Path,
    name: &str,
    who: &Stopper,
    err: &mut impl Write,
) {
    let uuid = meta::session_id_in(dir);
    crate::fleetfeed::record_or_warn(
        root,
        &crate::fleetfeed::Fact {
            what: crate::fleetfeed::What::Stopped,
            session: name,
            uuid: &uuid,
            actor: &who.actor,
            note: &who.reason,
        },
        err,
    );
}

/// What one target's stop did — kept distinct so the fleet form can treat an
/// already-stopped session as satisfied while the singular form still reports
/// it as the `Session 'x' is not running.` failure.
enum StopOutcome {
    Stopped(String),
    AlreadyStopped,
    Failed,
    /// A CONFIRMED stop whose identity did not hold under the lock. Distinct
    /// from `Failed` because the target is not provably ae's to write to: a
    /// refusal leaves the directory byte for byte as it found it.
    Refused(String),
}

// ---- `--self`: the stop that cannot run in the process asking for it -------

/// The event a self-stop records before it hands over, and the one the
/// supervisor records when it is done.
pub(crate) const STOP_REQUEST_ACTION: &str = "stop-request";
pub(crate) use crate::watchdog_state::{
    ALREADY_STOPPED_SUMMARY, STOP_RESULT_ACTION, STOPPED_SUMMARY,
};

/// A `nohup` argv minted ONLY by this module and `end`, with the policy the
/// detached door applies to the process it starts.
pub(crate) struct DetachedArgv(Vec<String>, Origin);

/// Whose act a [`DetachedArgv`] continues. It decides what the process the
/// door starts reads as its calling pane, so the owner is never named by a
/// word of the argv: the minting site derives it from who asked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Origin {
    /// A seat's or an ordinary caller's act: the process inherits the pane of
    /// the process that starts it, so a seat's own supervisor reads that seat.
    Inherited,
    /// The owner's own act (a menu or app click, a tmux prompt's job that read
    /// no seat): the process reads no calling pane, whatever pane tmux ran the
    /// click or the job in.
    Owner,
}

/// `nohup <this binary> <name> --no-attach --resume` — a stopped session
/// resumed with nothing attached, the session name its own argv element (no
/// shell, so nothing to inject). What `ae app` outside tmux starts a session
/// with: `--resume` is its explicit intent, which a session named like an ae
/// command needs and which never creates a session whose record is gone.
pub(crate) fn resume_argv(name: &str) -> Option<DetachedArgv> {
    own_argv(&[], [name, "--no-attach", "--resume"], Origin::Inherited)
}

/// The app owner's menu action. Names occupy distinct arguments.
pub(crate) fn relaunch_argv(name: &str, seat: &str) -> Option<DetachedArgv> {
    if !crate::config::is_session_name(name) || !crate::config::is_agent_name(seat) {
        return None;
    }
    own_argv(&[], [&format!("@{name}"), "relaunch", seat], Origin::Owner)
}

/// `env -u TMUX -u TMUX_PANE -u AE_SESSION <this binary> <name> --solo
/// -y=<token> --no-attach` — the job tmux runs once the attached human has
/// answered `y` to the drop of a colead. It starts with no caller marker, so it
/// reads as the owner's own terminal: the human's `y` is its `-y`. The token
/// names the session, colead launch, pane and server the prompt was about, so
/// a changed one refuses; a reply the colead came to owe meanwhile still
/// refuses it, because no `-y` covers one.
pub(crate) fn drop_colead_argv(name: &str, token: &str) -> Option<DetachedArgv> {
    own_argv(
        &["env", "-u", "TMUX", "-u", "TMUX_PANE", "-u", "AE_SESSION"],
        [name, "--solo", &format!("-y={token}"), "--no-attach"],
        Origin::Owner,
    )
}

/// This binary, with the words `before` it and the words `after` it, as the
/// argv of one detached job of `origin`: the one place a job of the lifecycle
/// names its own executable.
fn own_argv<const N: usize>(
    before: &[&str],
    after: [&str; N],
    origin: Origin,
) -> Option<DetachedArgv> {
    let own = crate::shape::resolved_exe()?;
    let mut words: Vec<String> = before.iter().map(|word| (*word).to_owned()).collect();
    words.push(own.to_string_lossy().into_owned());
    words.extend(after.into_iter().map(str::to_owned));
    Some(DetachedArgv(words, origin))
}

impl DetachedArgv {
    /// The argv for the transport door to spawn.
    pub(crate) fn as_args(&self) -> &[String] {
        &self.0
    }

    /// Whether the process it starts must read no calling pane: the owner's
    /// own act. The transport door empties `TMUX_PANE` for it.
    pub(crate) fn ownerless(&self) -> bool {
        self.1 == Origin::Owner
    }
}

/// What asking an attached tmux client did.
pub(crate) enum ClientPrompt {
    /// Tmux displayed the question and retained the continuation.
    Shown,
    /// No client is attached to the caller's session.
    Nobody,
    /// A client existed, but tmux refused the prompt.
    Failed,
}

/// Ask the most recently active client viewing `session`.
///
/// One prompt has one continuation. Prompting every attached client would let
/// two `y` answers start the destructive operation twice, so the active client
/// is the deterministic owner of this confirmation.
pub(crate) fn confirm_on_client(
    server: &ServerId,
    session: &str,
    prompt: &str,
    argv: &DetachedArgv,
) -> ClientPrompt {
    let Some(clients) = transport::observe_clients(server) else {
        return ClientPrompt::Nobody;
    };
    let Some(client) = clients
        .iter()
        .filter(|client| client.session == session && !client.name.is_empty())
        .max_by(|one, other| {
            one.activity
                .unwrap_or_default()
                .cmp(&other.activity.unwrap_or_default())
                .then_with(|| one.name.cmp(&other.name))
        })
    else {
        return ClientPrompt::Nobody;
    };
    let continuation = crate::tmux::run_shell_background_command(argv.as_args());
    if transport::confirm_before(server, &client.name, prompt, &continuation) {
        ClientPrompt::Shown
    } else {
        ClientPrompt::Failed
    }
}

/// Display one outcome on every client still attached to `server`.
pub(crate) fn announce_to_clients(server: &ServerId, text: &str) {
    let Some(clients) = transport::observe_clients(server) else {
        return;
    };
    for client in clients {
        if !client.name.is_empty() {
            let _ = transport::display_client_message(server, &client.name, text);
        }
    }
}

/// Move clients watching `name` before its session is killed. The destination
/// follows the same pinned/chosen/creation ordering the fleet strip draws,
/// including the human's own `[workspace] fleet_order` — a handoff that landed
/// somewhere the strip does not call "next" would teach the bar wrong. When
/// the dying session is the only ranked one, the one fleet listing that keeps
/// rankless rows still names a destination on an ae-owned server, so a viewer
/// is detached only when its session is the last one there.
pub(crate) fn handoff_clients_before_kill(server: &ServerId, name: &str) -> Option<String> {
    handoff_clients(server, name, None)
}

/// [`handoff_clients_before_kill`], with every switch fenced to `fence` when
/// the caller proved one.
fn handoff_clients(
    server: &ServerId,
    name: &str,
    fence: Option<&crate::tmux::SessionStamp>,
) -> Option<String> {
    let order = crate::fleet_order();
    let sessions = transport::observe_fleet_sessions(server).unwrap_or_default();
    let rows: Vec<crate::theme::FleetRow> = sessions
        .iter()
        .map(|session| crate::theme::FleetRow {
            name: session.name.clone(),
            id: session.id.clone(),
            mark: crate::theme::Mark::from_rank(&session.rank),
            current: session.name == name,
        })
        .collect();
    // The listing is read at most ONCE, and only when the ranked answer is
    // empty on an ae-owned server: the hot path keeps today's single
    // three-field read, byte-identical, and the ambient server is never asked
    // for a destination ae would refuse to use.
    let listing = if crate::theme::next_fleet_session(&rows, name, &order).is_none()
        && matches!(server, ServerId::Selected(_))
    {
        transport::observe_fleet_listing(server)
    } else {
        None
    };
    let next = handoff_destination(server, name, &order, &rows, listing.as_deref())?;
    // A fenced handoff lists only the clients attached to the stamped `$<n>`,
    // from the stamped incarnation, so no session-name field selects them.
    let attached: Vec<String> = match fence {
        None => transport::observe_clients(server)?
            .into_iter()
            .filter(|client| client.session == name)
            .map(|client| client.name)
            .collect(),
        Some(stamp) => transport::observe_stamped_clients(server, stamp)?,
    };
    if attached.is_empty() {
        return None;
    }
    let failed = attached
        .iter()
        .filter(|client| match fence {
            None => !transport::switch_client(server, client, &next),
            Some(stamp) => !transport::switch_client_fenced(server, stamp, client, &next),
        })
        .count();
    (failed > 0).then(|| {
        format!(
            "client handoff failed: {failed} client(s) could not switch from '{name}' to '{next}'"
        )
    })
}

/// The session a client watching `dying` is handed to before the kill, or
/// `None` when the client is detached instead. PURE: the reads happened
/// before, so this is the whole preference rule in one testable place.
///
/// (1) is today's answer — the strip's "next" among ranked rows, in the
/// shared [`crate::theme::FleetOrder`]. (2), only when (1) is empty and only
/// on an ae-owned server ([`ServerId::Selected`]), is the first OTHER live
/// session of the one fleet listing that keeps rankless rows, by the same
/// order comparator and then creation id, with the orchestrator sunk to last:
/// it is a control seat, not a work session — no strip draws a row or a button
/// for it for the same reason (human ruling 1a). On the ambient
/// server ae never hands a client to a session it cannot call its own, and a
/// dying session with no company detaches.
fn handoff_destination(
    server: &ServerId,
    dying: &str,
    order: &crate::theme::FleetOrder,
    ranked: &[crate::theme::FleetRow],
    listing: Option<&[crate::tmux::FleetListingRow]>,
) -> Option<String> {
    if let Some(next) = crate::theme::next_fleet_session(ranked, dying, order) {
        return Some(next);
    }
    if !matches!(server, ServerId::Selected(_)) {
        return None;
    }
    let mut candidates: Vec<&crate::tmux::FleetListingRow> = listing
        .unwrap_or_default()
        .iter()
        .filter(|row| row.name != dying)
        .collect();
    candidates.sort_by(|left, right| {
        orchestrator_sinks(&left.name)
            .cmp(&orchestrator_sinks(&right.name))
            .then_with(|| {
                crate::theme::fleet_tail_cmp(
                    order,
                    (&left.name, handoff_created(&left.id)),
                    (&right.name, handoff_created(&right.id)),
                )
            })
    });
    candidates.first().map(|row| row.name.clone())
}

/// Whether `name` is the control seat, which sinks below every work session
/// as a handoff destination — valid only when nothing else is live.
fn orchestrator_sinks(name: &str) -> bool {
    name == crate::orchestrator::ORCHESTRATOR_SESSION
}

/// The creation order of one listing row: the number in its `$<n>` id, or
/// last for an id that is not one — the same rule
/// [`crate::theme::FleetRow::created`] reads.
fn handoff_created(id: &str) -> u64 {
    id.strip_prefix('$')
        .and_then(|digits| digits.parse().ok())
        .unwrap_or(u64::MAX)
}

/// The positive server record of one session.
pub(crate) fn recorded_server(root: &Path, name: &str) -> Option<ServerId> {
    let bytes = meta::read_bytes(&sessions_dir(root).join(name)).ok()?;
    match server_of(&bytes) {
        ServerSelector::Positive(selector) => Some(ServerId::Selected(selector)),
        ServerSelector::Missing | ServerSelector::Ambiguous => None,
    }
}

/// The caller's session only when its recorded server is the actual caller.
///
/// Pane ids and session names repeat across tmux servers. Observing a pane on
/// the server `$TMUX` names establishes its name, but that name becomes an ae
/// self-target only after the session's durable selector answers with the same
/// socket identity.
pub(crate) fn recorded_caller_session(
    root: &Path,
    caller_server: Option<&ServerId>,
    pane: &str,
) -> Option<String> {
    caller_resolution(root, caller_server, pane).ok()
}

/// What a route with no session name needs, said once for every route.
const NEEDS_PANE: &str = "needs a pane ae can resolve (--pane <id>)";

/// Why the caller's own session could not be recorded — the one place each
/// reading of [`caller_resolution`] is worded.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CallerGap {
    /// `$TMUX` is unset or names no absolute socket.
    NotInTmux,
    /// The pane id is empty: no `--pane` value and no `$TMUX_PANE` reached the core.
    NoPane,
    /// tmux reported no owner for the pane.
    PaneUnreadable,
    /// The pane's session has an unusable name or no recorded tmux server.
    NotAnAeSession(String),
    /// The recorded tmux server is not proved to be the caller's: another
    /// socket, or a socket that did not answer.
    ServerUnproved(String),
}

impl CallerGap {
    fn cause(&self, pane: &str) -> String {
        match self {
            Self::NotInTmux => {
                "no usable tmux socket marker ($TMUX is unset or names no socket)".to_owned()
            }
            Self::NoPane => "no usable pane id was given".to_owned(),
            Self::PaneUnreadable => format!("tmux did not report pane {pane:?}"),
            Self::NotAnAeSession(session) => format!(
                "pane {pane:?} is in session {session:?}, which has no usable recorded tmux server"
            ),
            Self::ServerUnproved(session) => format!(
                "pane {pane:?} is in session {session:?}, whose recorded tmux server cannot be proved to be this one"
            ),
        }
    }
}

/// [`recorded_caller_session`], naming the reading that refused.
fn caller_resolution(
    root: &Path,
    caller_server: Option<&ServerId>,
    pane: &str,
) -> Result<String, CallerGap> {
    let caller_server = caller_server.ok_or(CallerGap::NotInTmux)?;
    if pane.is_empty() {
        return Err(CallerGap::NoPane);
    }
    let owner =
        transport::observe_pane_owner(caller_server, pane).ok_or(CallerGap::PaneUnreadable)?;
    caller_correlation(root, caller_server, owner.session)
}

/// Whether `session`, the session ONE observation found the caller's pane in,
/// is an ae session whose recorded tmux server is proved to be `caller_server`.
/// No tmux read: the caller's own observation supplies the session.
fn caller_correlation(
    root: &Path,
    caller_server: &ServerId,
    session: String,
) -> Result<String, CallerGap> {
    let recorded = name_is_usable(root, &session)
        .then(|| recorded_server(root, &session))
        .flatten();
    let Some(recorded) = recorded else {
        return Err(CallerGap::NotAnAeSession(session));
    };
    let mut sockets = crate::fleet_read::SocketPaths::live();
    if sockets.proven_same(caller_server, &recorded) {
        Ok(session)
    } else {
        Err(CallerGap::ServerUnproved(session))
    }
}

/// `nohup <this binary> _stop --supervise <name>` — the ONE shape this module
/// can mint, with the session name as its own argv element (no shell, so
/// nothing to inject) and nothing else settable by a caller.
fn supervisor_argv(name: &str, who: &Stopper) -> Option<DetachedArgv> {
    supervisor_argv_expecting(name, None, who)
}

/// The same argv, plus the identity a CONFIRMED stop must still find.
fn supervisor_argv_expecting(
    name: &str,
    expect: Option<&StopExpectation>,
    who: &Stopper,
) -> Option<DetachedArgv> {
    let own = crate::shape::resolved_exe()?;
    let mut argv = vec![
        own.to_string_lossy().into_owned(),
        crate::cli::STOP.to_owned(),
        "--supervise".to_owned(),
        name.to_owned(),
    ];
    if let Some(expect) = expect {
        argv.extend(expect.argv_words());
    }
    argv.extend(who.carried(false));
    Some(DetachedArgv(argv, who.origin()))
}

/// `env -u TMUX -u TMUX_PANE [AE_HOME=<root> CONFIG_FILE=<file>] <core> quota
/// clear <stem> -y` — the tmux job the human's `y` on their own client runs. It
/// enters with both tmux markers removed, so it reads as the owner at their own
/// terminal and never as the pane tmux ran it in. `checkout` is the global
/// config of a checkout, which reads `AE_HOME` and `CONFIG_FILE`: the job then
/// clears in the state root and config the asking command resolved, whatever
/// the tmux server's environment names. A published core is `$HOME`-pinned
/// and gets neither.
pub(crate) fn quota_clear_argv(
    stem: &str,
    root: &Path,
    checkout: Option<&Path>,
) -> Option<DetachedArgv> {
    let own = crate::shape::resolved_exe()?;
    let mut argv = ["env", "-u", "TMUX", "-u", "TMUX_PANE"]
        .map(ToOwned::to_owned)
        .to_vec();
    if let Some(config) = checkout {
        argv.push(format!("AE_HOME={}", root.display()));
        argv.push(format!("CONFIG_FILE={}", config.display()));
    }
    argv.extend([
        own.to_string_lossy().into_owned(),
        "quota".to_owned(),
        "clear".to_owned(),
        stem.to_owned(),
        "-y".to_owned(),
    ]);
    // Tmux runs this job, not the detached door: no policy applies to it.
    Some(DetachedArgv(argv, Origin::Owner))
}

/// `<core> _stop --handoff <name>` — the short-lived tmux job which starts
/// [`supervisor_argv`] and exits before the target session is killed.
fn handoff_argv(name: &str, who: &Stopper) -> Option<DetachedArgv> {
    let own = crate::shape::resolved_exe()?;
    let mut argv = vec![
        own.to_string_lossy().into_owned(),
        crate::cli::STOP.to_owned(),
        "--handoff".to_owned(),
        name.to_owned(),
    ];
    argv.extend(who.carried(false));
    // Tmux runs this job, not the detached door: no policy applies to it.
    Some(DetachedArgv(argv, Origin::Inherited))
}

/// Append one line to the target's event log, best-effort.
pub(crate) fn emit_lifecycle_event(
    dir: &Path,
    name: &str,
    actor: &str,
    action: &str,
    summary: &str,
) {
    let _ =
        crate::store::open(dir).append_event(&lifecycle_event_line(name, actor, action, summary));
}

/// One lifecycle event of `actor` about `name`, as a journal line.
fn lifecycle_event_line(name: &str, actor: &str, action: &str, summary: &str) -> String {
    crate::tracked::event_line(&crate::tracked::EventFields {
        ts: crate::time::Timestamp::now(),
        actor,
        action,
        target: name,
        reference: "",
        actor_slot: "",
        actor_session: "",
        target_slot: "",
        target_session: "",
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: "",
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary,
        body_file: "",
    })
}

/// Append one stop event to the target's log, best-effort.
fn emit_stop_event(who: &Stopper, dir: &Path, name: &str, action: &str, summary: &str) {
    emit_lifecycle_event(dir, name, who.journal_actor(), action, summary);
}

fn stop_prompt(name: &str) -> String {
    format!("Stop '{name}'? Kills the session you are in. (y/n)")
}

/// `_stop --self <name>`: hand the whole stop to a detached supervisor and
/// return.
#[allow(
    clippy::too_many_lines,
    reason = "one ordered self-stop: refuse, record the request, detach, report"
)]
fn self_supervised(
    root: &Path,
    name: &str,
    yes: bool,
    who: &Stopper,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    if !name_is_usable(root, name) {
        writeln!(err, "ae: '{name}' is not a usable session name.")?;
        return Ok(EXIT_FAILED);
    }
    let dir = sessions_dir(root).join(name);
    if !dir_exists(&dir) {
        writeln!(
            err,
            "Error: no session state for '{name}' — refusing to self-stop something ae does not own."
        )?;
        return Ok(EXIT_FAILED);
    }
    if !yes {
        // ASK WHETHER WE CAN ASK, BEFORE ASKING.
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            let Some(argv) = handoff_argv(name, who) else {
                writeln!(
                    err,
                    "Error: ae cannot name its own executable, so it cannot hand '{name}' to a supervisor — nothing was stopped."
                )?;
                return Ok(EXIT_FAILED);
            };
            let Some(caller_server) = crate::doors::caller_server() else {
                writeln!(err, "Error: the calling tmux server is unknown; pass -y.")?;
                return Ok(EXIT_FAILED);
            };
            return match confirm_on_client(&caller_server, name, &stop_prompt(name), &argv) {
                ClientPrompt::Shown => Ok(0),
                ClientPrompt::Nobody => {
                    writeln!(err, "Error: nobody attached to confirm; pass -y.")?;
                    Ok(EXIT_FAILED)
                }
                ClientPrompt::Failed => {
                    writeln!(err, "Error: tmux refused the confirmation prompt; pass -y.")?;
                    Ok(EXIT_FAILED)
                }
            };
        }
        let prompt = (|| {
            writeln!(
                out,
                "Stop '{name}'? This kills the session you are working in."
            )?;
            writeln!(
                out,
                "  Agents may be mid-turn: active writes and partial turns can be interrupted."
            )?;
            writeln!(
                out,
                "  Your ae state, working tree and provider conversation files are PRESERVED —"
            )?;
            writeln!(
                out,
                "  the guarantee is recoverability (resume from the provider's own checkpoint),"
            )?;
            write!(out, "  not mid-write atomicity.\nContinue? [y/N] ")?;
            out.flush()
        })();
        with_status(EXIT_FAILED, prompt)?;
        let mut reply = String::new();
        let answered = std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut reply)
            .is_ok_and(|read| read > 0);
        let reply = reply.trim_start();
        if !answered || !(reply.starts_with('y') || reply.starts_with('Y')) {
            with_status(EXIT_FAILED, writeln!(out, "Not stopped."))?;
            return Ok(EXIT_FAILED);
        }
    }
    let Some(argv) = supervisor_argv(name, who) else {
        writeln!(
            err,
            "Error: ae cannot name its own executable, so it cannot hand '{name}' to a supervisor — nothing was stopped."
        )?;
        return Ok(EXIT_FAILED);
    };
    // The INTENT is recorded before the handover, so a human whose pane vanished
    // can tell "ae was asked and something went wrong" from "ae was never asked".
    emit_stop_event(
        who,
        &dir,
        name,
        STOP_REQUEST_ACTION,
        &with_reason("self-stop requested from inside the session", &who.reason),
    );
    if !crate::transport::run_detached(&argv) {
        // THE REQUEST IS ALREADY IN THE LOG, so the outcome has to be too.
        emit_stop_event(
            who,
            &dir,
            name,
            STOP_RESULT_ACTION,
            "FAILED: supervisor did not start",
        );
        writeln!(
            err,
            "Error: could not start the supervisor for '{name}' — nothing was stopped."
        )?;
        return Ok(EXIT_FAILED);
    }
    writeln!(out, "Stopping '{name}' out of pane; this pane will close.")?;
    writeln!(
        out,
        "  The outcome is recorded durably in {}/events.jsonl (action: {STOP_RESULT_ACTION}).",
        dir.display()
    )?;
    Ok(0)
}

/// Lift `--pane <id>` / `--pane=<id>` out of a stop tail; the rest stays in
/// order.
fn split_pane_flag(tail: &[String]) -> (String, Vec<String>) {
    let mut pane: Option<String> = None;
    let mut words: Vec<String> = Vec::with_capacity(tail.len());
    let mut it = tail.iter();
    while let Some(arg) = it.next() {
        if arg == "--pane" {
            pane = it.next().cloned();
        } else if let Some(value) = arg.strip_prefix("--pane=") {
            pane = Some(value.to_owned());
        } else {
            words.push(arg.clone());
        }
    }
    (pane.unwrap_or_default(), words)
}

/// Every `--pane` word of a stop tail, in order: its value, or `None` for a
/// trailing `--pane` with none. The bound stop counts them.
fn pane_words(tail: &[String]) -> Vec<Option<String>> {
    let mut panes = Vec::new();
    let mut it = tail.iter();
    while let Some(arg) = it.next() {
        if arg == "--pane" {
            panes.push(it.next().cloned());
        } else if let Some(value) = arg.strip_prefix("--pane=") {
            panes.push(Some(value.to_owned()));
        }
    }
    panes
}

/// Lift the `--expect-*` pairs out of a stop tail; the rest stays in order.
///
/// All ten or none: a partial expectation is a caller that lost a field, and
/// proving only part of the captured identity before a kill is not the contract.
#[allow(
    clippy::too_many_lines,
    reason = "one grammar: ten fields lifted, then each proven, in the order a caller reads them"
)]
fn split_expectation(tail: &[String]) -> std::result::Result<(Expectation, Vec<String>), String> {
    let mut session_id = None;
    let mut uuid = None;
    let mut server_pid = None;
    let mut server_start = None;
    let mut deadline = None;
    let mut client = None;
    let mut client_pid = None;
    let mut server_kind = None;
    let mut server_value = None;
    let mut require_meta_agent = None;
    let mut owner_input = None;
    let mut words: Vec<String> = Vec::with_capacity(tail.len());
    let mut rest = tail.iter();
    while let Some(arg) = rest.next() {
        let slot = match arg.as_str() {
            "--owner-input" => &mut owner_input,
            "--expect-session-id" => &mut session_id,
            "--expect-uuid" => &mut uuid,
            "--expect-server-pid" => &mut server_pid,
            "--expect-server-start" => &mut server_start,
            "--expect-deadline" => &mut deadline,
            "--expect-client" => &mut client,
            "--expect-client-pid" => &mut client_pid,
            "--expect-server-kind" => &mut server_kind,
            "--expect-server" => &mut server_value,
            "--expect-meta-agent" => &mut require_meta_agent,
            _ => {
                words.push(arg.clone());
                continue;
            }
        };
        if slot.is_some() {
            return Err(format!("{arg} may be given only once."));
        }
        let Some(value) = rest.next() else {
            return Err(format!("{arg} requires a value."));
        };
        *slot = Some(value.clone());
    }
    let given = [
        &session_id,
        &uuid,
        &server_pid,
        &server_start,
        &deadline,
        &client,
        &client_pid,
        &server_kind,
        &server_value,
        &require_meta_agent,
    ]
    .iter()
    .filter(|slot| slot.is_some())
    .count();
    // `--owner-input` travels only with the bound stop's one `--expect-uuid`.
    if owner_input.is_some() && (given != 1 || uuid.is_none()) {
        return Err(OWNER_INPUT_GRAMMAR.to_owned());
    }
    if given == 0 {
        return Ok((Expectation::None, words));
    }
    // `--expect-uuid` ALONE is the bound stop's word: one session name and
    // nothing else. A tail that also names a session with any other word is
    // that grammar's refusal; one with no name keeps the certificate's.
    if given == 1
        && let Some(uuid) = &uuid
    {
        let named = words.iter().any(|word| !word.starts_with('-'));
        if let [name] = words.as_slice()
            && named
        {
            let uuid = crate::archive::canonical_uuid(uuid);
            if uuid.is_empty() {
                return Err("--expect-uuid is not a session uuid.".to_owned());
            }
            return Ok((
                Expectation::Bound(name.clone(), uuid, owner_input),
                Vec::new(),
            ));
        }
        if named || owner_input.is_some() {
            return Err(BOUND_GRAMMAR.to_owned());
        }
    }
    let (
        Some(session_id),
        Some(uuid),
        Some(server_pid),
        Some(server_start),
        Some(deadline),
        Some(client),
        Some(client_pid),
        Some(server_kind),
        Some(server_value),
        Some(require_meta_agent),
    ) = (
        session_id,
        uuid,
        server_pid,
        server_start,
        deadline,
        client,
        client_pid,
        server_kind,
        server_value,
        require_meta_agent,
    )
    else {
        return Err(
            "an --expect-* identity is incomplete; all ten fields travel together.".to_owned(),
        );
    };
    let Some(server) = server_from_words(&server_kind, &server_value) else {
        return Err(
            "--expect-server-kind is 'name' with a name, or 'socket' with an absolute path."
                .to_owned(),
        );
    };
    let Ok(deadline) = deadline.parse::<i64>() else {
        return Err("--expect-deadline is not an epoch second.".to_owned());
    };
    if !crate::tmux::session_id_is_valid(&session_id) {
        return Err("--expect-session-id is not a tmux session id.".to_owned());
    }
    let uuid = crate::archive::canonical_uuid(&uuid);
    if uuid.is_empty() {
        return Err("--expect-uuid is not a session uuid.".to_owned());
    }
    // No client answered when both its fields are empty; half of one is none.
    if client.is_empty() != client_pid.is_empty() {
        return Err(
            "--expect-client and --expect-client-pid travel together: both empty (no tmux client) or both set."
                .to_owned(),
        );
    }
    let client_pid_ok = client_pid.is_empty() || crate::tmux::is_decimal(&client_pid);
    if !crate::tmux::is_decimal(&server_pid)
        || !crate::tmux::is_decimal(&server_start)
        || !client_pid_ok
    {
        return Err(
            "--expect-server-pid, --expect-server-start and --expect-client-pid are decimals."
                .to_owned(),
        );
    }
    let require_meta_agent = match require_meta_agent.as_str() {
        "true" => true,
        "false" => false,
        _ => return Err("--expect-meta-agent is not true or false.".to_owned()),
    };
    Ok((
        Expectation::Confirmed(StopExpectation {
            session_id,
            uuid,
            server_pid,
            server_start,
            deadline,
            client,
            client_pid,
            server,
            require_meta_agent,
        }),
        words,
    ))
}

/// What a `_stop` tail's `--expect-*` words ask for.
enum Expectation {
    /// No `--expect-*` word.
    None,
    /// All ten: the identity a menu confirmation proved.
    Confirmed(StopExpectation),
    /// `<name> --expect-uuid <uuid> [--owner-input <ask-id>]` and nothing
    /// else: the bound stop, with the session name, the canonical uuid and
    /// the owner input the orchestrator seat cites.
    Bound(String, String, Option<String>),
}

/// The refusal of an `--owner-input` outside the bound stop.
const OWNER_INPUT_GRAMMAR: &str = "--owner-input travels only with the bound stop: ae stop <name> --expect-uuid <uuid> --owner-input <ask-id>.";

/// The refusal of a bound stop with any word beside its name.
const BOUND_GRAMMAR: &str = "--expect-uuid alone binds one stop: ae stop <name> --expect-uuid <uuid> [--owner-input <ask-id>] [--reason <text>], with no other flag and one session name.";

/// Whether a `_stop` tail is the bound stop, read by the one parser
/// [`run_stop`] reads it with: the pane words lifted, then `--expect-uuid`
/// with exactly one session name and no other word.
pub(crate) fn is_bound_stop(tail: &[String]) -> bool {
    let Ok((_, tail)) = split_reason(tail) else {
        return false;
    };
    let (_, words) = split_pane_flag(&tail);
    matches!(split_expectation(&words), Ok((Expectation::Bound(..), _)))
}

/// `_stop --handoff`: detach the real supervisor, then let the tmux
/// `run-shell` job end while the target still exists.
fn start_stop_supervisor(
    root: &Path,
    name: &str,
    who: &Stopper,
    payload: Option<&str>,
    err: &mut impl Write,
) -> io::Result<u8> {
    let Some(mut argv) = supervisor_argv(name, who) else {
        writeln!(
            err,
            "Error: ae cannot name its own executable, so it cannot hand '{name}' to a supervisor — nothing was stopped."
        )?;
        return Ok(EXIT_FAILED);
    };
    if let Some(word) = payload {
        argv.0.push(word.to_owned());
    }
    // The handoff is run by tmux for an owner's prompt: when it reads no seat
    // at its entry, its supervisor reads as the owner too (the argv is minted
    // with that origin). A seat it does read (a caller who typed the internal
    // word) stays that seat.
    if !transport::run_detached(&argv) {
        let dir = sessions_dir(root).join(name);
        emit_stop_event(
            who,
            &dir,
            name,
            STOP_REQUEST_ACTION,
            &with_reason("stop requested from tmux", &who.reason),
        );
        emit_stop_event(
            who,
            &dir,
            name,
            STOP_RESULT_ACTION,
            "FAILED: supervisor did not start",
        );
        writeln!(
            err,
            "Error: could not start the supervisor for '{name}' — nothing was stopped."
        )?;
        return Ok(EXIT_FAILED);
    }
    Ok(0)
}

/// Hand `stop all` to the detached supervisor because the caller is inside
/// `own`, one of the targets; print the same two lines the single self-stop
/// prints and return.
fn fleet_supervised(
    census: (&Path, Vec<String>),
    own: &str,
    yes: bool,
    who: &Stopper,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (root, names) = census;
    let count = names.len();
    let mut fleet = fleet::Frozen::capture(root, names, err)?;
    let caller = fleet.members.iter().position(|(name, _)| name == own);
    if let Some(index) = caller {
        fleet.members[index..].rotate_left(1);
    }
    let Some(payload) = fleet.payload() else {
        writeln!(err, "Error: fleet too large to detach. No stops.")?;
        return Ok(EXIT_FAILED);
    };
    if !yes {
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            if caller.is_none() {
                writeln!(err, "Error: cannot prove caller '{own}'.")?;
                return Ok(EXIT_FAILED);
            }
            let Some(mut argv) = handoff_argv("all", who) else {
                writeln!(err, "Error: cannot find the fleet handoff binary.")?;
                return Ok(EXIT_FAILED);
            };
            argv.0.push(payload);
            if fleet.skipped > 0 {
                let Some(rows) = fleet.refusals() else {
                    writeln!(err, "Error: refusal list too large to detach.")?;
                    return Ok(EXIT_FAILED);
                };
                argv.0.push(rows);
            }
            let prompt =
                format!("Stop all {count} sessions? Kills '{own}', the session you are in. (y/n)");
            let command = crate::tmux::run_shell_background_command(argv.as_args());
            if command.len() + prompt.len() >= 12 * 1024 {
                writeln!(err, "Error: fleet too large for a tmux question. Pass -y.")?;
                return Ok(EXIT_FAILED);
            }
            let Some(caller_server) = crate::doors::caller_server() else {
                writeln!(err, "Error: the calling tmux server is unknown; pass -y.")?;
                return Ok(EXIT_FAILED);
            };
            return match confirm_on_client(&caller_server, own, &prompt, &argv) {
                ClientPrompt::Shown => Ok(0),
                ClientPrompt::Nobody => {
                    writeln!(err, "Error: nobody attached to confirm; pass -y.")?;
                    Ok(EXIT_FAILED)
                }
                ClientPrompt::Failed => {
                    writeln!(err, "Error: tmux refused the confirmation prompt; pass -y.")?;
                    Ok(EXIT_FAILED)
                }
            };
        }
        if !confirm_fleet_stop(count, out, err)? {
            return Ok(EXIT_FAILED);
        }
    }
    fleet.record(root, who, err);
    if caller.is_none() {
        writeln!(err, "Error: cannot prove caller '{own}'.")?;
        return Ok(EXIT_FAILED);
    }
    let Some(mut argv) = supervisor_argv("all", who) else {
        writeln!(
            err,
            "Error: could not locate this binary to detach the fleet stop."
        )?;
        return Ok(EXIT_FAILED);
    };
    argv.0.push(payload);
    let dir = sessions_dir(root).join(own);
    emit_stop_event(
        who,
        &dir,
        own,
        STOP_REQUEST_ACTION,
        &with_reason("stop all requested from inside", &who.reason),
    );
    if !crate::transport::run_detached(&argv) {
        // Same reason as the single self-stop: a request already recorded and
        // no result is a stop that reads as still running.
        emit_stop_event(
            who,
            &dir,
            own,
            STOP_RESULT_ACTION,
            "FAILED: supervisor did not start",
        );
        writeln!(
            err,
            "Error: could not start the detached supervisor for 'stop all'."
        )?;
        return Ok(EXIT_FAILED);
    }
    writeln!(
        out,
        "Stopping all ae sessions out of pane (this one included)."
    )?;
    writeln!(out, "  outcome: {}/events.jsonl", dir.display())?;
    Ok(0)
}

fn supervise_one(
    root: &Path,
    name: &str,
    proof: Proof<'_>,
    who: &Stopper,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let expect = proof.menu();
    // A CONFIRMED stop has its own route home: the server the click happened
    // on, carried with it. Every early refusal below reaches the human that
    // way, including the ones where the target's own directory is gone and
    // `recorded_server` could answer nothing at all.
    let refuse = |reason: &str, err: &mut dyn Write| -> io::Result<u8> {
        if let Some(expect) = expect {
            expect.tell_clicker(&format!("Not stopped: {reason}."));
        }
        writeln!(
            err,
            "Error: {reason} — nothing was stopped, state preserved."
        )?;
        Ok(EXIT_FAILED)
    };
    if !name_is_usable(root, name) {
        return refuse(&format!("'{name}' is not a usable session name"), err);
    }
    if !dir_exists(&sessions_dir(root).join(name)) {
        return refuse(&format!("ae has no state for '{name}' any more"), err);
    }
    // This process has no streams a human can read; the record written by the
    // stop itself is the durable outcome. A menu-origin stop answers the ONE
    // client that asked for it; only an ordinary supervisor announces to every
    // client, because only it has no particular human to answer.
    match stop_recorded(root, name, proof, 0, who, out, err)? {
        StopOutcome::Stopped(drafts) => {
            let line = if drafts.is_empty() {
                format!("Stopped {name}")
            } else {
                format!("Stopped {name} with unsent text in: {drafts}")
            };
            match expect {
                Some(expect) => expect.tell_clicker(&line),
                None => {
                    if let Some(server) = recorded_server(root, name) {
                        announce_to_clients(&server, &line);
                    }
                }
            }
            Ok(0)
        }
        // The target was NOT proven to be the confirmed one, so nothing was
        // written to it. The answer goes to the human who asked, and nowhere.
        StopOutcome::Refused(reason) => refuse(&reason, err),
        StopOutcome::AlreadyStopped | StopOutcome::Failed => {
            if let Some(expect) = expect {
                expect.tell_clicker(&format!("'{name}' was not stopped."));
            }
            Ok(EXIT_FAILED)
        }
    }
}

/// One session's stop, under its own lifecycle lock.
/// Capture each measurable seat's live model and publish it, so a manual
/// choice survives this stop.
///
/// Runs under the caller's lifecycle lock and BEFORE any kill: the panes are
/// still alive, which is exactly what the watchdog's cadence cannot promise.
/// Deliberately best-effort — a session whose meta or panes cannot be read
/// still stops, with warnings from the caller.
///
/// Returns one line per seat the durable cut could NOT cover: a missing pane,
/// a missing launch guard, or a refused write. A tool whose live model ae
/// cannot observe is the expected case, so it is silent.
fn observe_models_before_stop(
    dir: &Path,
    server: &ServerId,
    name: &str,
    drafts: &mut Vec<String>,
    ends: &mut Vec<End>,
) -> Result<Vec<String>, String> {
    let (captures, mut uncovered) = capture_models(dir, server, name, drafts, ends)?;
    uncovered.extend(publish_models(dir, captures));
    Ok(uncovered)
}

/// One seat's model evidence, read while its pane is alive: what
/// [`publish_models`] needs once the pane may be gone.
struct SeatCapture {
    slot: String,
    agent: String,
    tool: crate::tool::ToolKind,
    text: String,
    launch_id: String,
    pins: crate::model_drift::Pins,
}

/// A seat whose work a stop ends: slot, name, and whether a turn runs in its pane (else
/// only its background work).
type End = (String, String, bool);

/// Journal a stop's cut turns as one batch: under the bound stop's hold, else without waiting.
fn record_cuts(
    (dir, name): (&Path, &str),
    ends: &[End],
    hold: Option<&crate::store::EventsHold>,
    err: &mut impl Write,
) {
    let (now, id) = (crate::time::Timestamp::now(), meta::session_id_in(dir));
    let row = |(slot, agent, _): &End| {
        let seat = crate::effort_journal::DiscardSeat {
            session: name,
            session_id: &id,
            slot,
            agent,
        };
        crate::effort_journal::line(now, &seat, TURN_CUT, "", CUT_WORDS) + "\n"
    };
    let rows: String = ends.iter().filter(|end| end.2).map(row).collect();
    let written = match hold {
        _ if rows.is_empty() => Ok(()),
        Some(hold) => hold.append_event(&rows),
        None => crate::store::open(dir)
            .hold_events_for(Duration::ZERO)
            .and_then(|hold| hold.append_event(&rows)),
    };
    if let Err(why) = written {
        let _ = writeln!(
            err,
            "Warning: {name}: the cut turns were not recorded ({why})"
        );
    }
}

/// After a proven kill, say whose work it ended.
fn report_ends(name: &str, ends: &[End], out: &mut impl Write) -> io::Result<()> {
    for (_, agent, turn) in ends {
        if *turn {
            writeln!(
                out,
                "{name}: stopped while {agent} was working; that turn was cut, and any command it ran ended with it."
            )?;
        } else {
            writeln!(out, "{name}: a background shell of {agent} ended too.")?;
        }
    }
    Ok(())
}

/// Record the copy each Claude seat of the live session `name` went on in, while
/// its tool still proves it. One that ae cannot record is named.
pub(crate) fn settle_seats(
    dir: &Path,
    server: &ServerId,
    name: &str,
    err: &mut impl Write,
) -> io::Result<()> {
    settle_for_stop(dir, server, name, err).map(drop)
}

/// A restart also needs the live main conversation that settlement could
/// not put in the record. A successfully recorded copy is read from meta.
fn settle_for_stop(
    dir: &Path,
    server: &ServerId,
    name: &str,
    err: &mut impl Write,
) -> io::Result<Option<String>> {
    use crate::forkid::Verdict;
    let mut other = None;
    for pane in transport::observe_watch_panes(server, name).unwrap_or_default() {
        let Some(slot) = pane.slot.as_deref() else {
            continue;
        };
        let verdict = crate::forkid::settle_pane(dir, server, &pane.pane_id, slot);
        if let Verdict::Unsettled(id) = &verdict {
            writeln!(
                err,
                "warning: seat {slot} works in conversation {id}, which ae could not record — \
                 its next start opens the one before."
            )?;
        }
        if slot == "main"
            && let Verdict::Unsettled(id) | Verdict::Other(id) = verdict
        {
            other = Some(id);
        }
    }
    Ok(other)
}

/// Read every observable seat's pane text and launch guard. Writes nothing.
/// The second list names each seat the cut cannot cover: a missing pane or a
/// missing launch guard. A tool whose live model ae cannot observe is the
/// expected case, so it is silent.
fn capture_models(
    dir: &Path,
    server: &ServerId,
    name: &str,
    drafts: &mut Vec<String>,
    ends: &mut Vec<End>,
) -> Result<(Vec<SeatCapture>, Vec<String>), String> {
    let bytes = meta::read_bytes(dir).map_err(|why| why.to_string())?;
    let parsed = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let panes = transport::observe_watch_panes(server, name)
        .ok_or_else(|| "pane enumeration failed".to_owned())?;
    let global = meta_value(&bytes, "config");
    let local = crate::config::local_overlay(dir, &meta_value(&bytes, "origin"));
    let mut captures = Vec::new();
    let mut uncovered: Vec<String> = Vec::new();
    for entry in parsed.roster() {
        let binary = entry.binary.as_deref().unwrap_or_default();
        let tool = crate::tool::ToolKind::from_binary_name(binary);
        let observes = tool.adapter().model.observes();
        let Some(pane) = panes
            .iter()
            .find(|pane| pane.slot.as_deref() == Some(entry.slot.as_str()))
        else {
            if observes {
                uncovered.push(format!("seat {} has no live pane", entry.slot));
            }
            continue;
        };
        let styled =
            transport::capture_screen(server, &pane.pane_id, crate::tmux::Styling::Escapes)
                .unwrap_or_default();
        let text = crate::deliver::region::plain_text(&styled);
        // The same read says whose work ends; only a named shell or terminal counts.
        let turn = crate::harness_state::running_turn(&text, binary);
        let shell = |work: String| work.contains("shell") || work.contains("terminal");
        if turn || crate::harness_state::background_work(&text, tool).is_some_and(shell) {
            ends.push((entry.slot.clone(), entry.name.clone(), turn));
        }
        if !observes {
            continue;
        }
        if crate::config::is_agent_name(&entry.name)
            && !text.contains(char::REPLACEMENT_CHARACTER)
            && crate::orchestrator::idle::visible_draft(&styled, &text, tool)
        {
            drafts.push(entry.name.clone());
        }
        let launch_key = format!("launch_id.{}", entry.slot);
        let launch_id = meta::sole_value(&bytes, &launch_key)
            .map(|value| String::from_utf8_lossy(value).into_owned())
            .unwrap_or_default();
        if launch_id.is_empty() {
            uncovered.push(format!(
                "seat {} records no launch id to guard the write",
                entry.slot
            ));
            continue;
        }
        let pins = entry
            .profile
            .as_deref()
            .map_or_else(Default::default, |profile| {
                crate::launch_cmd::profile_pins(
                    (!global.is_empty()).then(|| Path::new(&global)),
                    local.as_deref(),
                    profile,
                    tool,
                )
            });
        captures.push(SeatCapture {
            slot: entry.slot.clone(),
            agent: entry.name.clone(),
            tool,
            text,
            launch_id,
            pins,
        });
    }
    let uuid = meta_value(&bytes, "session_id");
    if !uuid.is_empty()
        && transport::observe_window_panes(server, name).is_some_and(|windows| {
            windows.iter().any(|pane| {
                !pane.dead
                    && pane.console.as_deref() == Some(&uuid)
                    && transport::observe_pane_option(
                        server,
                        &pane.pane_id,
                        crate::tmux::CHAT_IDLE_OPTION,
                    )
                    .as_deref()
                        == Some("draft")
            })
        })
    {
        drafts.push("chat window".to_owned());
    }
    Ok((captures, uncovered))
}

/// Publish each capture through [`crate::model_drift::observe`], which
/// re-reads the meta under its own lock and writes only when the captured
/// launch id still guards the seat. One line per refused write.
fn publish_models(dir: &Path, captures: Vec<SeatCapture>) -> Vec<String> {
    let mut uncovered = Vec::new();
    for capture in captures {
        if let Err(why) = crate::model_drift::observe(
            dir,
            (&capture.slot, &capture.agent),
            capture.tool,
            &capture.text,
            &capture.launch_id,
            &capture.pins,
        ) {
            uncovered.push(format!("seat {}: {why}", capture.slot));
        }
    }
    uncovered
}

/// Print one warning for every seat the durable cut could not cover, and for
/// the pre-loop failure when there is one. The stop always proceeds.
fn warn_uncovered_models(
    name: &str,
    outcome: Result<Vec<String>, String>,
    err: &mut impl Write,
) -> io::Result<()> {
    match outcome {
        Ok(uncovered) => {
            for line in uncovered {
                writeln!(
                    err,
                    "Warning: could not observe the seat models before stopping '{name}': {line}"
                )?;
            }
        }
        Err(why) => {
            writeln!(
                err,
                "Warning: could not observe the seat models before stopping '{name}': {why}"
            )?;
        }
    }
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "one ordered stop: proof, request rows, kill, feed row and result row read top to bottom"
)]
fn stop_one(
    root: &Path,
    name: &str,
    proof: Proof<'_>,
    who: &Stopper,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<StopOutcome> {
    let expect = proof.menu();
    let busy =
        format!("another lifecycle operation (start/resume/end) is in progress for '{name}'");
    let Ok(_guard) = lock(root, name) else {
        // WITHOUT THE LOCK THERE IS NO PROOF. A confirmed stop that cannot
        // reach the critical section has learnt nothing about this directory,
        // so it must not write its failure into it either.
        if expect.is_some() {
            return Ok(StopOutcome::Refused(busy));
        }
        writeln!(err, "Error: {busy} — retry shortly. Nothing was stopped.")?;
        return Ok(StopOutcome::Failed);
    };
    let dir = sessions_dir(root).join(name);
    if let Some(line) = aliases::refusal(root, name, aliases::Request::Stop) {
        writeln!(err, "{line}")?;
        return Ok(StopOutcome::Failed);
    }
    if let Proof::Fleet(frozen) = proof {
        let current = one_live_id(&dir);
        if current.as_deref() != Ok(frozen) || !crate::archive::is_canonical_uuid(frozen) {
            let detail = match current {
                Ok(found) => format!("changed hands: expected {frozen}, found {found}"),
                Err(()) => {
                    format!("lost its identity proof: expected {frozen}, found no reliable id")
                }
            };
            writeln!(err, "Session '{name}' {detail}. Nothing was stopped.")?;
            return Ok(StopOutcome::Failed);
        }
    }
    // THE AUTHORITATIVE POINT, and it comes FIRST. A confirmed stop proves the
    // target is the one the human was shown before this operation reads a
    // migrated meta, rewrites a legacy one or appends a single line to the
    // directory: proving the identity is what earns the right to touch it.
    let confirmed = match expect {
        Some(expect) => match expect.check(&dir, name, crate::time::Timestamp::now().epoch()) {
            ExpectCheck::Refused(reason) => return Ok(StopOutcome::Refused(reason)),
            ExpectCheck::Absent => {
                // Proven ae's and proven already gone: this directory IS the
                // confirmed one, so the durable result belongs in it.
                emit_stop_event(who, &dir, name, STOP_RESULT_ACTION, ALREADY_STOPPED_SUMMARY);
                writeln!(err, "Session '{name}' is not running.")?;
                return Ok(StopOutcome::AlreadyStopped);
            }
            ExpectCheck::Proven { server, id } => {
                // The human's answer, recorded with its provenance, now that
                // the directory has proven it is the one that was confirmed.
                let by = if expect.is_attended() {
                    format!("client {}", expect.client)
                } else {
                    "ae app with no tmux client".to_owned()
                };
                emit_stop_event(
                    who,
                    &dir,
                    name,
                    STOP_REQUEST_ACTION,
                    &format!("stop confirmed by {by} ({id})"),
                );
                Some((server, id))
            }
        },
        None => None,
    };
    // The chain, under the lifecycle lock this stop already holds. A refusal is
    // REPORTED, never fatal: a session whose shape ae cannot place is exactly
    // the one an operator needs to be able to stop.
    if !matches!(path_metadata(&dir), Err(why) if why.kind() == io::ErrorKind::NotFound)
        && let Some(note) = crate::migrate::session_noted(&dir, name)
    {
        writeln!(err, "{note}")?;
    }
    // The id a confirmed stop proved is the ONLY one it may kill. Looking the
    // name up a second time would hand a rename or a recreate between the two
    // answers the authority the human never gave: ae's lifecycle lock does not
    // lock tmux.
    let (server, session_id) = if let Some(proven) = confirmed {
        proven
    } else {
        {
            let Ok(bytes) = meta::read_bytes(&dir) else {
                writeln!(err, "Session '{name}' not found.")?;
                return Ok(StopOutcome::Failed);
            };
            let ServerSelector::Positive(selector) = server_of(&bytes) else {
                writeln!(
                    err,
                    "Error: session '{name}' has no positive server record — ae cannot tell which tmux server owns it, and will not guess."
                )?;
                writeln!(err, "  Resolve: 'ae doctor --refresh {name}'.")?;
                writeln!(err, "  Nothing was stopped; state preserved.")?;
                return Ok(StopOutcome::Failed);
            };
            let server = ServerId::Selected(selector);
            let Some(session_id) = live_id(&server, name) else {
                // "Empty answer" and "server unreachable" look identical from
                // here, and only one of them means stopped.
                if transport::verify_session_absent(&server, name) == StopProbe::Unknown {
                    writeln!(
                        err,
                        "Error: cannot verify session '{name}' (its recorded tmux server is unreachable) — nothing was stopped, state preserved."
                    )?;
                    if let Some((_, words)) = end::gone_words(&dir, name, " --keep-history") {
                        writeln!(err, "  {words}.")?;
                    }
                    return Ok(StopOutcome::Failed);
                }
                writeln!(err, "Session '{name}' is not running.")?;
                return Ok(StopOutcome::AlreadyStopped);
            };
            (server, session_id)
        }
    };
    // THE DURABLE CUT. The watchdog observes on its cadence; a stop can arrive
    // between the human's model change and the next cycle, so the final
    // observation happens HERE, with the panes still alive and the lifecycle
    // lock held. Best-effort: every uncovered seat and every failure warns and
    // the stop proceeds.
    settle_seats(&dir, &server, name, err)?;
    let (mut drafts, mut ends) = (Vec::new(), Vec::new());
    let observed = observe_models_before_stop(&dir, &server, name, &mut drafts, &mut ends);
    warn_uncovered_models(name, observed, err)?;
    let drafts = draft_warning(name, &drafts, err);
    let at = (dir.as_path(), name);
    if expect.is_none() {
        let outcome = kill_under_lock(&server, name, &session_id, None, drafts, out, err)?;
        if matches!(outcome, StopOutcome::Stopped(_)) {
            record_cuts(at, &ends, None, err);
            report_ends(name, &ends, out)?;
            report_kept(name, kept_lines(&dir).len(), OFFERED_LATER, out)?;
            feed_stopped(root, &dir, name, who, err);
        }
        return Ok(outcome);
    }
    // The confirmed path keeps its own streams so it can write the durable
    // result BEFORE `_guard` drops: the request line, the kill and the result
    // are ONE critical section over ONE proven identity.
    let mut confirmed_out = Vec::new();
    let mut confirmed_err = Vec::new();
    let outcome = kill_under_lock(
        &server,
        name,
        &session_id,
        None,
        drafts,
        &mut confirmed_out,
        &mut confirmed_err,
    )?;
    if matches!(outcome, StopOutcome::Stopped(_)) {
        record_cuts(at, &ends, None, &mut confirmed_err);
        report_ends(name, &ends, &mut confirmed_out)?;
        report_kept(
            name,
            kept_lines(&dir).len(),
            OFFERED_LATER,
            &mut confirmed_out,
        )?;
        feed_stopped(root, &dir, name, who, &mut confirmed_err);
    }
    emit_stop_event(
        who,
        &dir,
        name,
        STOP_RESULT_ACTION,
        &stop_summary(&outcome, &confirmed_err),
    );
    let code = u8::from(!matches!(outcome, StopOutcome::Stopped(_)));
    let output = with_status(code, out.write_all(&confirmed_out));
    err.write_all(&confirmed_err)?;
    output?;
    Ok(outcome)
}

/// The fate of a kept line that a stop leaves, one and several.
const OFFERED_LATER: [&str; 2] = [
    "kept; ae offers it at the next start",
    "kept; ae offers them at the next start",
];

/// How many kept lines of `dir` no window holds; `None` while a claim works,
/// whose records the lock probe would then skip.
pub(crate) fn waiting_lines(dir: &Path) -> Option<usize> {
    if crate::store::draft_names(dir).is_ok_and(|names| names.is_empty()) {
        return Some(0);
    }
    let claims = crate::store::open(dir).draft_mutation(std::time::Duration::ZERO);
    let claims = claims.ok()?;
    let mut lines = crate::store::draft_lines(dir);
    // The journal read needs no lock, and an app's save does not wait for one.
    drop(claims);
    lines.retain(|(_, held)| !held);
    Some(offerable(dir, lines).len())
}

/// The lines of the person that `dir`'s records keep and would offer again (no
/// busy steer may have typed one), each with whether a live process holds it.
pub(crate) fn kept_lines(dir: &Path) -> Vec<(Vec<u8>, bool)> {
    offerable(dir, crate::store::draft_lines(dir))
}

/// `lines` without each one that a busy steer may have typed.
fn offerable(dir: &Path, mut lines: Vec<(Vec<u8>, bool)>) -> Vec<(Vec<u8>, bool)> {
    // The journal is read only for a session that keeps a record.
    if lines.is_empty() {
        return lines;
    }
    let Some(steers) = crate::tracked::console_steers(dir) else {
        return Vec::new();
    };
    lines.retain(|(line, _)| !steers.holds(&crate::install::sha256_hex(line)));
    lines
}

/// Say what happens to the person's unsent lines; `fate` words one and several.
pub(crate) fn report_kept(
    name: &str,
    count: usize,
    fate: [&str; 2],
    out: &mut impl Write,
) -> io::Result<()> {
    match count {
        0 => Ok(()),
        1 => writeln!(out, "{name}: 1 unsent line is {}.", fate[0]),
        _ => writeln!(out, "{name}: {count} unsent lines are {}.", fate[1]),
    }
}

/// Keep only names. A failed warning must not prevent a confirmed stop.
fn draft_warning(name: &str, places: &[String], err: &mut impl Write) -> String {
    let drafts = places.join(", ");
    if !drafts.is_empty() {
        let _ = writeln!(
            err,
            "Warning: stopping '{name}' drops unsent text in: {drafts}"
        );
    }
    drafts
}

/// Hand the clients over and kill one exactly-identified session. The caller
/// holds the lifecycle lock and has already decided which id may die; with a
/// `fence`, every handoff and kill is also fenced to that proved incarnation.
fn kill_under_lock(
    server: &ServerId,
    name: &str,
    session_id: &str,
    fence: Option<&crate::tmux::SessionStamp>,
    drafts: String,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<StopOutcome> {
    if let Some(note) = handoff_clients(server, name, fence) {
        writeln!(err, "Warning: {note}")?;
    }
    let retry = match fence {
        None => format!("ae stop {name}"),
        Some(stamp) => format!("ae stop {name} --expect-uuid {}", stamp.uuid),
    };
    if !kill_verified_with(server, name, &retry, session_id, fence, err)? {
        return Ok(StopOutcome::Failed);
    }
    writeln!(out, "Stopped {name}")?;
    Ok(StopOutcome::Stopped(drafts))
}

#[cfg(test)]
mod tests {
    use super::{
        Aim, Early, Late, NoAim, StopArgs, Worker, early_route, late_route, name_is_valid,
        resume_argv, sessions_dir, stop_prompt, stop_target, stop_words, worktrees_dir,
    };
    use std::path::Path;

    fn words(tail: &[&str]) -> Vec<String> {
        tail.iter().map(|word| (*word).to_owned()).collect()
    }

    /// The mode flags as an argv gives them, `--handoff` first.
    fn flags(supervise: bool, handoff: bool) -> StopArgs {
        let tail = [(handoff, "--handoff"), (supervise, "--supervise")];
        let tail: Vec<String> = (tail.iter())
            .filter(|(given, _)| *given)
            .map(|(_, flag)| (*flag).to_owned())
            .collect();
        stop_words(&tail).expect("mode flags parse")
    }

    fn aim(target: &str, is_self: bool) -> Aim {
        Aim {
            target: target.to_owned(),
            is_self,
        }
    }

    #[test]
    fn the_reason_is_lifted_first_cleaned_and_its_text_stays_data() {
        use super::{is_bound_stop, split_reason};
        let uuid = "0b6c8f5e-1d2a-4c3b-9e8f-7a6b5c4d3e2f";
        let lifted = |tail: &[&str]| split_reason(&words(tail));
        // No reason: the words pass through untouched.
        assert_eq!(
            lifted(&["t", "-y"]),
            Ok((String::new(), words(&["t", "-y"])))
        );
        // Both spellings, anywhere in the tail, leave the other words in order.
        assert_eq!(
            lifted(&["--reason", "parked", "t"]),
            Ok(("parked".to_owned(), words(&["t"])))
        );
        assert_eq!(
            lifted(&["t", "--reason=parked work", "-y"]),
            Ok(("parked work".to_owned(), words(&["t", "-y"])))
        );
        // The operand is text even when it spells a flag the later passes read.
        assert_eq!(
            lifted(&["t", "--reason", "--pane", "--expect-uuid"]),
            Ok(("--pane".to_owned(), words(&["t", "--expect-uuid"])))
        );
        assert_eq!(
            lifted(&["t", "--reason", "--expect-uuid"]),
            Ok(("--expect-uuid".to_owned(), words(&["t"])))
        );
        // One line, bounded: white space and control characters become one space.
        assert_eq!(
            lifted(&["--reason", " a\n\tb\u{7}c ", "t"]),
            Ok(("a b c".to_owned(), words(&["t"])))
        );
        let long = "x".repeat(500);
        let Ok((text, _)) = lifted(&["--reason", &long]) else {
            panic!("a long reason is capped, not refused");
        };
        assert_eq!(text.chars().count(), crate::fleetfeed::TEXT_CAP);
        assert!(text.ends_with('…'));
        // Missing, repeated and empty reasons refuse.
        for tail in [
            &["t", "--reason"][..],
            &["--reason", "a", "--reason=b", "t"][..],
            &["--reason", "", "t"][..],
            &["--reason=", "t"][..],
            &["--reason", " \n ", "t"][..],
        ] {
            assert!(lifted(tail).is_err(), "{tail:?}");
        }
        // A bound stop is recognised with the reason before, after or inside its words.
        for tail in [
            vec!["t", "--expect-uuid", uuid, "--reason", "why"],
            vec!["--reason", "why", "t", "--expect-uuid", uuid],
            vec!["t", "--reason=--pane", "--expect-uuid", uuid],
        ] {
            assert!(is_bound_stop(&words(&tail)), "{tail:?}");
        }
        // A reason that only spells the expectation does not make a bound stop.
        assert!(!is_bound_stop(&words(&["t", "--reason", "--expect-uuid"])));
        assert!(!is_bound_stop(&words(&["t", "--reason=--expect-uuid"])));
        // A reason the lift refuses is no bound stop.
        assert!(!is_bound_stop(&words(&[
            "t",
            "--expect-uuid",
            uuid,
            "--reason"
        ])));
    }

    /// The owner is never a word of an argv: the minting site derives the
    /// origin from who asked, and only the owner's supervisor is ownerless.
    #[test]
    fn only_the_owners_supervisor_is_minted_ownerless() {
        use super::{Stopper, handoff_argv, supervisor_argv, supervisor_argv_expecting};
        let seat = Stopper {
            actor: "lead".to_owned(),
            ..Stopper::default()
        };
        for owner in [Stopper::owner(), Stopper::default()] {
            let argv = supervisor_argv("t", &owner).expect("ae names its own executable");
            assert!(argv.ownerless(), "{:?}", argv.as_args());
            let argv = supervisor_argv_expecting("t", None, &owner).expect("own executable");
            assert!(argv.ownerless(), "{:?}", argv.as_args());
        }
        let argv = supervisor_argv("t", &seat).expect("ae names its own executable");
        assert!(!argv.ownerless(), "a seat's supervisor inherits that seat");
        // The handoff job is run by tmux and a resume by the app: the door's
        // owner policy applies to neither.
        let handoff = handoff_argv("t", &Stopper::owner()).expect("own executable");
        assert!(!handoff.ownerless());
        assert!(!resume_argv("t").expect("own executable").ownerless());
    }

    #[test]
    fn the_actor_is_what_the_calling_pane_reads_and_no_mode_word_changes_it() {
        use super::{Stopper, lift_who};
        let seat = || "lead".to_owned();
        let actor = |tail: &[&str]| lift_who(&words(tail), seat).map(|(who, _)| who.actor);
        // A proved seat stays that seat in every form, the internal mode words
        // and an expectation included: none of them proves an owner.
        for tail in [
            &["t"][..],
            &["--supervise", "t"][..],
            &["--supervise", "all"][..],
            &["--handoff", "t"][..],
            &["--supervise", "t", "--expect-session-id", "$1"][..],
            &["t", "--expect-uuid", "u"][..],
        ] {
            assert_eq!(actor(tail).as_deref(), Ok("lead"), "{tail:?}");
        }
        // The reason is lifted first, so a reason that spells a mode is text.
        let (who, rest) = lift_who(&words(&["t", "--reason", "--handoff"]), seat).expect("lifted");
        assert_eq!(
            (who.actor.as_str(), who.reason.as_str()),
            ("lead", "--handoff")
        );
        assert_eq!(rest, words(&["t"]));
        // `--actor` and `--actor-pane` are no flags: nothing is believed from
        // the argv, so they stay for the parser to refuse.
        let tail = words(&["--supervise", "t", "--actor=lead", "--actor-pane=%1"]);
        let (_, rest) = lift_who(&tail, seat).expect("lifted");
        assert_eq!(rest, tail);
        // Who the journal names: an owner as `human`, a seat as itself.
        for (actor, journal) in [
            ("", "human"),
            ("human", "human"),
            ("ae:stop", "human"),
            ("lead", "lead"),
            ("slot:2", "slot:2"),
            ("ae/orchestrator", "ae/orchestrator"),
        ] {
            let who = Stopper {
                actor: actor.to_owned(),
                ..Stopper::default()
            };
            assert_eq!(who.journal_actor(), journal, "{actor:?}");
        }
    }

    #[test]
    fn a_stop_row_names_the_actor_that_asked() {
        use super::{Stopper, emit_stop_event};
        let dir = std::env::temp_dir().join(format!("ae-stoprow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a dir");
        for actor in ["human", "lead", "ae/orchestrator"] {
            let who = Stopper {
                actor: actor.to_owned(),
                ..Stopper::default()
            };
            emit_stop_event(&who, &dir, "alpha", "stop-request", "stop requested");
        }
        #[allow(
            clippy::disallowed_methods,
            reason = "test: reads the journal this test wrote"
        )]
        let text = std::fs::read_to_string(dir.join(crate::store::EVENTS)).expect("journal");
        let actors: Vec<&str> = text
            .lines()
            .map(|line| {
                let at = line.find("\"actor\":\"").expect("an actor") + 9;
                &line[at..at + line[at..].find('"').expect("closed")]
            })
            .collect();
        assert_eq!(actors, ["human", "lead", "ae/orchestrator"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_detached_stop_carries_its_reason_and_an_empty_reason_adds_nothing() {
        use super::{Stopper, with_reason};
        let stopper = |actor: &str, reason: &str| Stopper {
            actor: actor.to_owned(),
            reason: reason.to_owned(),
        };
        assert!(stopper("human", "").carried(false).is_empty());
        assert!(Stopper::owner().carried(true).is_empty());
        assert_eq!(
            stopper("lead", "pause").carried(false),
            words(&["--reason", "pause"])
        );
        // No identity rides an argv, whoever asked.
        assert_eq!(stopper("slot:2", "x").carried(true), words(&["--reason=x"]));
        assert!(stopper("lead", "").carried(true).is_empty());
        assert_eq!(with_reason("stop requested", ""), "stop requested");
        assert_eq!(
            with_reason("stop requested", "why"),
            "stop requested (reason: why)"
        );
    }

    #[test]
    fn stop_words_read_the_flags_and_refuse_the_first_bad_word_left_to_right() {
        assert_eq!(stop_words(&[]), Ok(StopArgs::default()));
        assert_eq!(
            stop_words(&words(&[
                "-y",
                "--self",
                "proj",
                "--supervise",
                "--handoff"
            ])),
            Ok(StopArgs {
                target: "proj".to_owned(),
                yes: true,
                is_self: true,
                worker: Worker::Supervise,
            })
        );
        // `--supervise` wins over `--handoff` in either order.
        for tail in [
            &["--supervise", "--handoff"][..],
            &["--handoff", "--supervise"][..],
            &["--handoff", "--supervise", "--handoff"][..],
        ] {
            assert_eq!(
                stop_words(&words(tail)).map(|args| args.worker),
                Ok(Worker::Supervise)
            );
        }
        assert_eq!(
            stop_words(&words(&["--handoff", "--handoff"])).map(|args| args.worker),
            Ok(Worker::Handoff)
        );
        // Repeats are accepted; `--yes` is `-y`.
        assert_eq!(
            stop_words(&words(&["--yes", "-y", "--yes", "proj"])),
            Ok(StopArgs {
                target: "proj".to_owned(),
                yes: true,
                ..StopArgs::default()
            })
        );
        let unknown = "Error: unknown flag '--bogus'. Use -y/--yes or --self.";
        let extra =
            "Error: unexpected extra argument 'extra' — _stop takes one session name (or 'all').";
        assert_eq!(
            stop_words(&words(&["--bogus", "proj", "extra"])),
            Err(unknown.to_owned())
        );
        assert_eq!(
            stop_words(&words(&["proj", "extra", "--bogus"])),
            Err(extra.to_owned())
        );
        assert_eq!(
            stop_words(&words(&["-"])),
            Err("Error: unknown flag '-'. Use -y/--yes or --self.".to_owned())
        );
    }

    #[test]
    fn a_named_target_is_taken_as_given_and_a_bare_stop_is_the_callers_own_session() {
        let named = |target: &str, is_self: bool| StopArgs {
            target: target.to_owned(),
            is_self,
            ..StopArgs::default()
        };
        // A name wins over the caller, and its self flag is the argv's: naming
        // one's own session is not yet a self stop here (late_route decides).
        assert_eq!(
            stop_target(&named("proj", false), Some("proj")),
            Ok(aim("proj", false))
        );
        assert_eq!(
            stop_target(&named("other", true), Some("proj")),
            Ok(aim("other", true))
        );
        assert_eq!(
            stop_target(&named("all", false), Some("all")),
            Ok(aim("all", false))
        );
        assert_eq!(
            stop_target(&named("proj", false), None),
            Ok(aim("proj", false))
        );
        // Bare: the caller's own session, as --self.
        assert_eq!(
            stop_target(&named("", false), Some("proj")),
            Ok(aim("proj", true))
        );
        assert_eq!(
            stop_target(&named("", true), Some("all")),
            Ok(aim("all", true))
        );
        // An own session with no name is no session to stop (as before the split).
        assert_eq!(stop_target(&named("", true), Some("")), Err(NoAim::Usage));
        // Bare with no caller.
        assert_eq!(
            stop_target(&named("", true), None),
            Err(NoAim::SelfWithoutCaller)
        );
        assert_eq!(stop_target(&named("", false), None), Err(NoAim::Usage));
    }

    #[test]
    fn the_early_routes_rank_self_all_then_supervise_then_expectation_then_handoff() {
        let modes = |supervise: bool, handoff: bool| flags(supervise, handoff);
        let every = [(false, false), (true, false), (false, true), (true, true)];
        for (supervise, handoff) in every {
            for expecting in [false, true] {
                assert_eq!(
                    early_route(&aim("all", true), &modes(supervise, handoff), expecting),
                    Early::SelfAll
                );
            }
        }
        for target in [aim("proj", true), aim("proj", false), aim("all", false)] {
            for handoff in [false, true] {
                for expecting in [false, true] {
                    assert_eq!(
                        early_route(&target, &modes(true, handoff), expecting),
                        Early::Supervise
                    );
                }
                assert_eq!(
                    early_route(&target, &modes(false, handoff), true),
                    Early::ExpectPublic
                );
            }
            assert_eq!(
                early_route(&target, &modes(false, true), false),
                Early::Handoff
            );
            assert_eq!(
                early_route(&target, &modes(false, false), false),
                Early::Public
            );
        }
    }

    #[test]
    fn an_inferred_target_reaches_the_internal_modes_as_the_callers_own_session() {
        let bare = flags;
        for (args, route) in [
            (bare(true, false), Early::Supervise),
            (bare(false, true), Early::Handoff),
            (bare(true, true), Early::Supervise),
        ] {
            let own = stop_target(&args, Some("proj")).expect("inferred");
            assert_eq!(own, aim("proj", true));
            assert_eq!(early_route(&own, &args, false), route);
            // An inferred `all` is a self claim about `all`; a named one is not.
            let inferred = stop_target(&args, Some("all")).expect("inferred");
            assert_eq!(early_route(&inferred, &args, false), Early::SelfAll);
            let named = StopArgs {
                target: "all".to_owned(),
                ..args.clone()
            };
            let named = stop_target(&named, Some("all")).expect("named");
            assert_eq!(early_route(&named, &args, false), route);
        }
    }

    #[test]
    fn the_late_routes_send_own_sessions_to_the_supervised_forms() {
        // `all` from inside the fleet, and only when the census holds the caller.
        assert_eq!(
            late_route(&aim("all", false), Some("proj"), true),
            Late::Fleet("proj")
        );
        assert_eq!(
            late_route(&aim("all", false), Some("proj"), false),
            Late::All
        );
        assert_eq!(late_route(&aim("all", false), None, false), Late::All);
        // A session named `all`, missing from the census, is the caller's own.
        assert_eq!(
            late_route(&aim("all", false), Some("all"), false),
            Late::SelfStop
        );
        assert_eq!(
            late_route(&aim("all", false), Some("all"), true),
            Late::Fleet("all")
        );
        // Naming one's own session, or asserting --self.
        assert_eq!(
            late_route(&aim("proj", false), Some("proj"), false),
            Late::SelfStop
        );
        assert_eq!(
            late_route(&aim("proj", true), Some("other"), false),
            Late::SelfStop
        );
        assert_eq!(late_route(&aim("proj", true), None, false), Late::SelfStop);
        // Anything else is one other session.
        assert_eq!(
            late_route(&aim("proj", false), Some("other"), false),
            Late::One
        );
        assert_eq!(late_route(&aim("proj", false), None, false), Late::One);
    }

    #[test]
    fn a_resume_argv_is_exactly_this_binary_the_session_no_attach_and_resume() {
        let own = crate::shape::resolved_exe().expect("own executable");
        let own = own.to_string_lossy().into_owned();
        for name in ["api", "a b; rm -rf ~", "--stop"] {
            let argv = resume_argv(name).expect("own executable");
            assert_eq!(
                argv.as_args(),
                [own.as_str(), name, "--no-attach", "--resume"],
                "one element per word: the name is never split or joined"
            );
        }
    }

    #[test]
    fn the_session_name_grammar_is_the_frozen_one() {
        assert!(name_is_valid("proj"));
        assert!(name_is_valid("a"));
        assert!(name_is_valid("A1_b-c"));
        assert!(!name_is_valid(""));
        assert!(!name_is_valid("_leading"));
        assert!(!name_is_valid("-leading"));
        assert!(!name_is_valid("has/slash"));
        assert!(!name_is_valid(".."));
        assert!(!name_is_valid("has space"));
        assert!(name_is_valid(&format!("a{}", "b".repeat(127))));
        assert!(!name_is_valid(&format!("a{}", "b".repeat(128))));
    }

    #[test]
    fn the_in_pane_stop_prompt_names_the_session_and_the_consequence() {
        assert_eq!(
            stop_prompt("inside"),
            "Stop 'inside'? Kills the session you are in. (y/n)"
        );
    }

    #[test]
    fn the_roots_are_the_inventory_roots() {
        assert_eq!(sessions_dir(Path::new("/x")), Path::new("/x/sessions"));
        assert_eq!(worktrees_dir(Path::new("/x")), Path::new("/x/worktrees"));
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds and re-modes a real root; the boundary is on product code"
    )]
    fn an_absent_sessions_root_is_a_different_answer_from_an_unreadable_one() {
        use std::os::unix::fs::PermissionsExt as _;

        // The distinction the version sweep spends: `None` is "this root has
        // never had a session" and is safe to treat as empty, while an error is
        // a reading that FAILED. They must not both arrive as a `NotFound`
        // error kind either — an entry that vanishes mid-walk raises that too,
        // and it is a partial reading, not an absent root.
        let root =
            std::path::PathBuf::from(format!("/tmp/ae-census-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&root);
        assert!(matches!(super::census(&root), Ok(None)), "an absent root");

        let sessions = sessions_dir(&root);
        assert!(std::fs::create_dir_all(sessions.join("one")).is_ok());
        assert_eq!(
            super::census(&root).ok().flatten(),
            Some(vec!["one".to_owned()]),
            "a root with one session"
        );

        assert!(
            std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o000)).is_ok()
        );
        let unreadable = super::census(&root);
        let _ = std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o755));
        assert!(
            unreadable.is_err(),
            "an unreadable root answered {unreadable:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn ranked_row(name: &str, id: &str) -> crate::theme::FleetRow {
        crate::theme::FleetRow {
            name: name.to_owned(),
            id: id.to_owned(),
            mark: crate::theme::Mark::Idle,
            current: false,
        }
    }

    fn listed_row(name: &str, id: &str) -> crate::tmux::FleetListingRow {
        crate::tmux::FleetListingRow {
            name: name.to_owned(),
            id: id.to_owned(),
            rank: None,
            look: crate::tmux::LookOptions::default(),
        }
    }

    fn owned_server() -> crate::inventory::ServerId {
        crate::inventory::ServerId::Selected(crate::meta::Selector::Name("ae".to_owned()))
    }

    /// PIN: when the ranked rows name a "next", the listing is not even
    /// consulted — the answer is `next_fleet_session`'s, byte for byte.
    #[test]
    fn handoff_keeps_the_ranked_next_answer_byte_identical() {
        let server = owned_server();
        let order = crate::theme::FleetOrder::EMPTY;
        let ranked = [ranked_row("dying", "$2"), ranked_row("beta", "$3")];
        let listing = [listed_row("dying", "$2"), listed_row("alpha", "$1")];
        let destination =
            super::handoff_destination(&server, "dying", &order, &ranked, Some(&listing));
        assert_eq!(
            destination,
            crate::theme::next_fleet_session(&ranked, "dying", &order),
            "today's answer, even though the listing's rankless row was created first"
        );
        assert_eq!(destination.as_deref(), Some("beta"));
    }

    /// PIN: the dying session is the only ranked row, so the fallback orders
    /// the listing's other live sessions by the human's order, then creation
    /// — rank plays no part, and the dying row itself is excluded.
    #[test]
    fn handoff_falls_back_to_fleet_order_then_creation() {
        let server = owned_server();
        let ranked = [ranked_row("dying", "$3")];
        let listing = [
            listed_row("dying", "$3"),
            listed_row("svcb", "$2"),
            listed_row("svca", "$4"),
        ];
        let order = crate::theme::FleetOrder::from_validated(vec!["svca".to_owned()]);
        assert_eq!(
            super::handoff_destination(&server, "dying", &order, &ranked, Some(&listing))
                .as_deref(),
            Some("svca"),
            "the human's order beats creation"
        );
        assert_eq!(
            super::handoff_destination(
                &server,
                "dying",
                &crate::theme::FleetOrder::EMPTY,
                &ranked,
                Some(&listing)
            )
            .as_deref(),
            Some("svcb"),
            "without a named order, creation decides"
        );
        let mixed = [
            listed_row("dying", "$3"),
            listed_row("early", "$1"),
            crate::tmux::FleetListingRow {
                rank: Some("0".to_owned()),
                ..listed_row("late", "$5")
            },
        ];
        assert_eq!(
            super::handoff_destination(
                &server,
                "dying",
                &crate::theme::FleetOrder::EMPTY,
                &ranked,
                Some(&mixed)
            )
            .as_deref(),
            Some("early"),
            "a published rank buys no priority in the fallback"
        );
    }

    /// PIN: on the ambient server ae never hands a client to a session it
    /// cannot call its own — rankless company or not, the client detaches.
    #[test]
    fn handoff_on_a_stranger_server_detaches() {
        let ranked = [ranked_row("dying", "$1")];
        let listing = [listed_row("dying", "$1"), listed_row("stranger", "$2")];
        assert_eq!(
            super::handoff_destination(
                &crate::inventory::ServerId::Ambient,
                "dying",
                &crate::theme::FleetOrder::EMPTY,
                &ranked,
                Some(&listing)
            ),
            None
        );
    }

    /// PIN: the last session on its server detaches its viewers — an empty
    /// listing and an unread one are the same absence of company.
    #[test]
    fn handoff_with_no_survivor_detaches() {
        let server = owned_server();
        let order = crate::theme::FleetOrder::EMPTY;
        let ranked = [ranked_row("dying", "$1")];
        let alone = [listed_row("dying", "$1")];
        let empty: &[crate::tmux::FleetListingRow] = &[];
        for listing in [Some(alone.as_slice()), Some(empty), None] {
            assert_eq!(
                super::handoff_destination(&server, "dying", &order, &ranked, listing),
                None,
                "no company, no destination"
            );
        }
    }

    /// PIN: the orchestrator is a control seat, not a work session — the
    /// fallback takes any other live session first, and the orchestrator only
    /// when it is the only company left.
    #[test]
    fn handoff_sinks_the_orchestrator_to_last_resort() {
        let server = owned_server();
        let order = crate::theme::FleetOrder::EMPTY;
        let ranked = [ranked_row("dying", "$2")];
        let both = [
            listed_row("dying", "$2"),
            listed_row(crate::orchestrator::ORCHESTRATOR_SESSION, "$1"),
            listed_row("work", "$9"),
        ];
        assert_eq!(
            super::handoff_destination(&server, "dying", &order, &ranked, Some(&both)).as_deref(),
            Some("work"),
            "a creation-last work session beats a creation-first control seat"
        );
        let only = [
            listed_row("dying", "$2"),
            listed_row(crate::orchestrator::ORCHESTRATOR_SESSION, "$1"),
        ];
        assert_eq!(
            super::handoff_destination(&server, "dying", &order, &ranked, Some(&only)).as_deref(),
            Some(crate::orchestrator::ORCHESTRATOR_SESSION),
            "last resort is still a destination"
        );
    }
}
