//! `ae reboot`'s freeze/resolve step, in the pinned core.
//!
//! `_compact-freeze <session-dir> [--keep-history]` resolves everything the reboot
//! boundary is authorized against — BEFORE anything is messaged, stopped or archived —
//! and emits it as one frozen tuple. It is PURE READ-ONLY: it reads meta and config
//! and resolves paths, and writes nothing.
//!
//! CLEAN CUT. reboot is local-mode only, and a session ae cannot cleanly classify —
//! a managed mode, an unknown mode, no origin, an unresolvable origin, an unreadable
//! config, or NO VALID SESSION ID — is refused with a clear reason rather than
//! emulated or migrated on the fly. In particular a session with no parseable
//! `session_id` is unsupported old state: it is refused with a refresh/migrate
//! instruction, never minted a new id.
//!
//! The tuple's ten `0x1f`-separated fields, in order: `name`, `uuid`, `uuid_origin`,
//! `mode`, `origin` (the recorded path, verified to be a directory — not
//! canonicalized), `config`, `purge` (`true`/`false`), `archive_path`, `main_ref`
//! (`alias:name`), `roster` (`main=<alias> workers=<a,b|->`).

use std::ffi::OsStr;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::archive::{ConfigNode, classify_config_node};
use crate::config::{Workspace, read_workspace, render_violations, roster_name_violations};
use crate::inventory::ServerId;
use crate::state::EXIT_FAILED;
use crate::store;
use crate::transport;
use crate::{event_text, meta, requests};

/// `_compact-freeze` core entry.
#[allow(
    clippy::too_many_lines,
    reason = "a linear resolve-or-refuse sequence; each step's refusal reads best beside the check that raises it"
)]
pub(crate) fn freeze(
    dir: &Path,
    keep_history: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned();

    if name == "setups" {
        writeln!(
            err,
            "reboot: use ae rename setups NAME before rebooting this session."
        )?;
        return Ok(EXIT_FAILED);
    }
    let Ok(bytes) = meta::read_bytes(dir) else {
        writeln!(
            err,
            "reboot: no ae session state for '{name}' — nothing to reboot."
        )?;
        return Ok(EXIT_FAILED);
    };

    if meta_str(&bytes, "setup").is_some() {
        writeln!(err, "reboot: recorded setup, resume this session instead.")?;
        return Ok(EXIT_FAILED);
    }
    // Mode: local only.
    let mode = meta_str(&bytes, "mode").unwrap_or_default();
    match mode.as_str() {
        "local" => {}
        "git" | "full" => {
            writeln!(
                err,
                "reboot: '{name}' is {mode} mode; reboot is local-mode only. A fresh {mode} workspace would be based on the canonical origin's HEAD, which normally lags the session's own branch — you would get a session missing the code it just archived. Use: ae end {name} --keep-history, then start a new session yourself."
            )?;
            return Ok(EXIT_FAILED);
        }
        "" => {
            writeln!(
                err,
                "reboot: session '{name}' records no mode — refusing to reboot a session ae cannot classify."
            )?;
            return Ok(EXIT_FAILED);
        }
        other => {
            writeln!(
                err,
                "reboot: session '{name}' records an unknown mode '{other}'."
            )?;
            return Ok(EXIT_FAILED);
        }
    }

    // Origin: recorded, and it must resolve to a directory.
    let origin = meta_str(&bytes, "origin").unwrap_or_default();
    if origin.is_empty() {
        writeln!(
            err,
            "reboot: session '{name}' records no origin — the fresh session would have nowhere to start."
        )?;
        return Ok(EXIT_FAILED);
    }
    if !dir_exists(Path::new(&origin)) {
        writeln!(
            err,
            "reboot: session '{name}' records origin '{origin}', which does not resolve to a directory."
        )?;
        return Ok(EXIT_FAILED);
    }

    // Config: the recorded config layered UNDER the origin's local
    // `.ae/config`, resolved once here and again, identically, at each
    // revalidation gate (see `resolve_workspace`).
    let config = meta_str(&bytes, "config").unwrap_or_default();
    let workspace = match resolve_workspace(&name, &config, &origin) {
        Ok(w) => w,
        Err(reason) => {
            writeln!(err, "{reason}")?;
            return Ok(EXIT_FAILED);
        }
    };

    // Session id: a valid recorded UUID.
    let raw_uuid = meta_str(&bytes, "session_id").unwrap_or_default();
    let uuid = crate::archive::canonical_uuid(&raw_uuid);
    if uuid.is_empty() {
        writeln!(
            err,
            "reboot: session '{name}' records no valid session id — refresh or migrate the session, then retry."
        )?;
        return Ok(EXIT_FAILED);
    }
    let uuid_origin = meta_str(&bytes, "session_id_origin").unwrap_or_else(|| "session".to_owned());

    // reboot keeps the archive and the history by definition; a config that opts into
    // purge is a contradiction the human resolves explicitly with --keep-history.
    let purge = !keep_history && workspace.purge_agent_history;
    if purge {
        writeln!(
            err,
            "reboot: session '{name}' has purge_agent_history enabled, which contradicts reboot. To proceed: ae reboot --keep-history {name}."
        )?;
        return Ok(EXIT_FAILED);
    }

    // The main agent to hand over from, taken from the TYPED roster grammar
    // rather than string-sliced.
    let meta_text = String::from_utf8_lossy(&bytes);
    let parsed = meta::Meta::parse(&meta_text);
    let Some(main_ref) = parsed
        .roster()
        .iter()
        .find(|entry| entry.slot == "main")
        .map(meta::RosterEntry::reference)
    else {
        writeln!(
            err,
            "reboot: session '{name}' records no main agent to hand over from."
        )?;
        return Ok(EXIT_FAILED);
    };

    // The roster the fresh session is PROMISED to start. One a fresh launch refuses (no main,
    // an empty worker entry, a name outside the grammar or held by two seats) is refused HERE,
    // with the launch's own text, while the source is still intact.
    let violations =
        roster_name_violations(workspace.main.as_deref(), workspace.workers.as_deref());
    if !violations.is_empty() {
        write!(err, "{}", render_violations(&violations))?;
        return Ok(EXIT_FAILED);
    }
    let roster = roster_string(
        workspace.main.as_deref().unwrap_or_default(),
        workspace.workers.as_deref(),
    );

    let Some(root) = crate::doors::state_root(crate::shape::current()) else {
        writeln!(err, "reboot: cannot resolve the ae state root.")?;
        return Ok(EXIT_FAILED);
    };
    let archive_path = root.join("archive").join(&uuid);

    let fields = [
        name,
        uuid,
        uuid_origin,
        mode,
        origin,
        config,
        // Always false: reboot keeps the history, and a purge config was already
        // refused above (or overridden by --keep-history), so the boundary that
        // consumes this tuple never sees purge=true.
        "false".to_owned(),
        archive_path.to_string_lossy().into_owned(),
        main_ref,
        roster,
    ];
    // Framing guard: the tuple is ONE `0x1f`-separated line.
    if let Some(bad) = fields
        .iter()
        .find(|f| f.contains('\u{1f}') || f.contains('\n'))
    {
        writeln!(
            err,
            "reboot: a resolved value contains a control byte (U+001F or newline) that would corrupt the frozen tuple: {bad:?}"
        )?;
        return Ok(EXIT_FAILED);
    }
    writeln!(out, "{}", fields.join("\u{1f}"))?;
    Ok(0)
}

/// How `ae reboot` would bring `agent` back in `slot` of the session at `dir`,
/// whose meta reads `bytes`: `Some(false)` for a plain reboot, `Some(true)`
/// when the session's purge config makes it need `--keep-history`, and `None`
/// when the reboot refuses or its `[workspace]` roster does not start that
/// agent in that slot (`main` as the resolved main, `worker.<n>` as its
/// `n`-th worker). It runs the reboot's own read-only [`freeze`] gates and
/// writes nothing.
pub(crate) fn reboot_keeps(dir: &Path, bytes: &[u8], slot: &str, agent: &str) -> Option<bool> {
    let passes = |keep_history: bool| {
        freeze(dir, keep_history, &mut io::sink(), &mut io::sink()).is_ok_and(|code| code == 0)
    };
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let origin = meta_str(bytes, "origin").unwrap_or_default();
    if agent.is_empty()
        || meta_str(bytes, "mode").as_deref() != Some("local")
        || origin.is_empty()
        || !passes(true)
    {
        return None;
    }
    let config = meta_str(bytes, "config").unwrap_or_default();
    let workspace = resolve_workspace(name, &config, &origin).ok()?;
    let seated = if slot == "main" {
        workspace.main.as_deref().map(str::trim) == Some(agent)
    } else {
        let index = slot.strip_prefix("worker.")?.parse::<usize>().ok()?;
        workspace
            .workers
            .as_deref()
            .and_then(|workers| workers.split(',').map(str::trim).nth(index))
            == Some(agent)
    };
    seated.then(|| !passes(false))
}

/// A meta value as an owned lossy string, or `None` when the key is absent.
fn meta_str(bytes: &[u8], key: &str) -> Option<String> {
    meta::first_value(bytes, key).map(|value| String::from_utf8_lossy(value).into_owned())
}

/// Whether `path` resolves (following symlinks) to a directory — the origin's
/// existence-and-kind gate, and the archive-dir presence check.
fn dir_exists(path: &Path) -> bool {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: proves the recorded origin (a fresh-session cwd) or the archive dir exists and is a directory — see clippy.toml"
    )]
    let meta = std::fs::metadata(path);
    meta.is_ok_and(|m| m.is_dir())
}

/// Resolve the `[workspace]` values from the recorded config layered UNDER the
/// origin's local `.ae/config`.
fn resolve_workspace(name: &str, config: &str, origin: &str) -> Result<Workspace, String> {
    // Global config, when recorded and not /dev/null, is REQUIRED to be a regular file:
    // absent, a non-regular node, or an unprovable existence all refuse (none are opened).
    let global_cfg = if config.is_empty() || config == "/dev/null" {
        None
    } else {
        match classify_config_node(Path::new(config)) {
            ConfigNode::Regular => Some(PathBuf::from(config)),
            ConfigNode::Absent | ConfigNode::Other => {
                return Err(format!(
                    "reboot: session '{name}' records config '{config}', which is not a readable regular file (absent, a directory/FIFO/special node, or unreadable). The fresh session's roster comes from that config; reboot will not guess it."
                ));
            }
        }
    };
    // The local overlay is OPTIONAL only when truly absent.
    let local_cfg_path = Path::new(origin).join(".ae").join("config");
    let local_cfg = match classify_config_node(&local_cfg_path) {
        ConfigNode::Absent => None,
        ConfigNode::Regular => Some(local_cfg_path),
        ConfigNode::Other => {
            return Err(format!(
                "reboot: session '{name}' has a local .ae/config that exists but is not a readable regular file (a directory/FIFO/special node, or unreadable); refusing rather than silently ignoring it."
            ));
        }
    };
    // Both are confirmed regular files, so the read cannot block; a decode or permission
    // error still refuses.
    read_workspace(global_cfg.as_deref(), local_cfg.as_deref()).map_err(|path| {
        format!(
            "reboot: session '{name}' records config '{}', which cannot be read. The fresh session's roster comes from that config; reboot will not guess it.",
            path.display()
        )
    })
}

/// The fields of the frozen tuple the destructive gates revalidate
/// against — identity (`uuid`), stability (`mode`/`origin`/`config`), and the
/// sealed history policy (`purge`).
pub(crate) struct FrozenTuple {
    pub(crate) name: String,
    pub(crate) uuid: String,
    pub(crate) mode: String,
    pub(crate) origin: String,
    pub(crate) config: String,
    pub(crate) purge: bool,
    /// The roster the fresh session was PROMISED to start (`main=<alias>
    /// workers=<a,b|->`), as SHOWN at the prompt.
    pub(crate) roster: String,
}

impl FrozenTuple {
    /// Parse the tuple line.
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let line = line.strip_suffix('\n').unwrap_or(line);
        let fields: Vec<&str> = line.split('\u{1f}').collect();
        let [
            name,
            uuid,
            _uuid_origin,
            mode,
            origin,
            config,
            purge,
            _archive_path,
            _main_ref,
            roster,
        ] = fields.as_slice()
        else {
            return None;
        };
        Some(Self {
            name: (*name).to_owned(),
            uuid: (*uuid).to_owned(),
            mode: (*mode).to_owned(),
            origin: (*origin).to_owned(),
            config: (*config).to_owned(),
            purge: *purge == "true",
            roster: (*roster).to_owned(),
        })
    }
}

/// The result of asking a session's RECORDED tmux server whether it is still there.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StopState {
    /// The recorded server ANSWERED and the session is not among its sessions.
    Stopped,
    /// The recorded server answered and the session is STILL present.
    Alive,
    /// The server could not be asked, or the record does not name one server
    /// unambiguously (a Missing/Ambiguous selector, or an enumeration error).
    Unknown,
}

/// Ask the session's OWN recorded tmux server (the selector) whether `name` is
/// still live.
pub(crate) fn verify_stopped(meta_bytes: &[u8], name: &str) -> StopState {
    let selector = meta::Meta::parse(&String::from_utf8_lossy(meta_bytes)).server_selector();
    let meta::ServerSelector::Positive(sel) = selector else {
        // Missing / Ambiguous (or any other non-positive shape): fail closed, as `end`
        // does — an unidentified server is never proven empty.
        return StopState::Unknown;
    };
    // The RECORDED server's stop verdict, including the clean-dead case the generic
    // enumeration cannot see: killing the last session exits the server, and its
    // stale-socket diagnostic PROVES the session gone (frozen `_end_verify_gone`).
    match transport::verify_session_absent(&ServerId::Selected(sel), name) {
        crate::tmux::StopProbe::Present => StopState::Alive,
        crate::tmux::StopProbe::Absent => StopState::Stopped,
        crate::tmux::StopProbe::Unknown => StopState::Unknown,
    }
}

/// Compare the LIVE session to the frozen authorization.
fn roster_string(main: &str, workers: Option<&str>) -> String {
    let workers = workers.filter(|w| !w.is_empty()).unwrap_or("-");
    format!("main={main} workers={workers}")
}

fn revalidate(
    dir: &Path,
    frozen: &FrozenTuple,
    keep_history: bool,
    when: &str,
) -> Result<(), String> {
    // Bind the authorization's name to the operand itself.
    let basename = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if frozen.name != basename {
        return Err(format!(
            "reboot: the authorization names '{}' but the session directory is '{basename}' ({when}); refusing — the frozen tuple does not point at this session.",
            frozen.name
        ));
    }
    let Ok(bytes) = meta::read_bytes(dir) else {
        return Err(format!(
            "reboot: session '{}' no longer has ae state ({when}).",
            frozen.name
        ));
    };
    let now_uuid =
        crate::archive::canonical_uuid(&meta_str(&bytes, "session_id").unwrap_or_default());
    if now_uuid != frozen.uuid {
        let shown = if now_uuid.is_empty() {
            "<none>"
        } else {
            &now_uuid
        };
        return Err(format!(
            "reboot: '{}' is not the session that was authorized ({when}) — authorized id {}, on disk now {shown}. Nothing was stopped and nothing was archived.",
            frozen.name, frozen.uuid
        ));
    }
    let now_mode = meta_str(&bytes, "mode").unwrap_or_default();
    if now_mode != frozen.mode {
        return Err(format!(
            "reboot: '{}' changed mode from {} to {now_mode} ({when}); refusing.",
            frozen.name, frozen.mode
        ));
    }
    let now_origin = meta_str(&bytes, "origin").unwrap_or_default();
    if now_origin != frozen.origin {
        return Err(format!(
            "reboot: '{}' changed origin from {} to {now_origin} ({when}); refusing.",
            frozen.name, frozen.origin
        ));
    }
    let now_config = meta_str(&bytes, "config").unwrap_or_default();
    if now_config != frozen.config {
        return Err(format!(
            "reboot: '{}' changed its recorded config from '{}' to '{now_config}' ({when}); refusing.",
            frozen.name, frozen.config
        ));
    }
    // History policy re-read: a flip to purge is a DIFFERENT operation than authorized.
    let workspace = resolve_workspace(&frozen.name, &now_config, &now_origin)?;
    if !frozen.purge && workspace.purge_agent_history && !keep_history {
        return Err(format!(
            "reboot: '{}' now has purge_agent_history enabled ({when}), which contradicts the authorized reboot. Re-run with --keep-history if that is what you want.",
            frozen.name
        ));
    }
    // The roster is an AUTHORIZED FACT, not merely a resolvable one: it was PRINTED at the
    // prompt as what the child will start, so a config rewritten during the window that now
    // resolves to a DIFFERENT roster must refuse — proving merely that SOME roster resolves
    // would let a child start agents nobody approved. Edits made BEFORE reboot are adopted;
    // only a change DURING the window is caught here. The current roster is read from the
    // same config `resolve_workspace` did.
    let now_main = workspace.main.as_deref().unwrap_or_default();
    let now_roster = roster_string(now_main, workspace.workers.as_deref());
    if now_roster != frozen.roster {
        return Err(format!(
            "reboot: '{}' would now start a different roster than the one shown ({when}); refusing. Shown: {}. Now: {now_roster}. Nothing was stopped and nothing was archived.",
            frozen.name, frozen.roster
        ));
    }
    // Spawn closure: reboot never retires someone else's worker, so a spawned agent must
    // be gone before the fresh roster (main + workers) replaces the session.
    let parsed = meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    let spawned: Vec<String> = parsed
        .roster()
        .iter()
        .filter(|entry| entry.slot.starts_with("spawned."))
        .map(meta::RosterEntry::reference)
        .collect();
    if !spawned.is_empty() {
        return Err(format!(
            "reboot: '{}' still has spawned agents ({when}): {}. reboot never retires someone else's worker — retire them, then re-run.",
            frozen.name,
            spawned.join(", ")
        ));
    }
    Ok(())
}

/// `_compact-revalidate` core entry — the authorization gate crossed at BOTH
/// lifecycle points: after confirmation (before anything is messaged) and
/// after the handover wait (before anything is stopped).
pub(crate) fn revalidate_step(
    dir: &Path,
    tuple: &str,
    keep_history: bool,
    when: &str,
    err: &mut impl Write,
) -> io::Result<u8> {
    let Some(frozen) = FrozenTuple::parse(tuple) else {
        writeln!(
            err,
            "reboot: internal error — the frozen tuple did not parse (expected ten fields)."
        )?;
        return Ok(EXIT_FAILED);
    };
    match revalidate(dir, &frozen, keep_history, when) {
        Ok(()) => Ok(0),
        Err(reason) => {
            writeln!(err, "{reason}")?;
            Ok(EXIT_FAILED)
        }
    }
}

/// The two gates every destructive stage crosses: the session is still the one
/// authorized (`revalidate`), AND it is PROVEN stopped on its recorded server
/// (`verify_stopped`).
fn gate_revalidate_and_stopped(
    dir: &Path,
    frozen: &FrozenTuple,
    keep_history: bool,
    when: &str,
    err: &mut impl Write,
) -> io::Result<Result<(), u8>> {
    if let Err(reason) = revalidate(dir, frozen, keep_history, when) {
        writeln!(err, "{reason}")?;
        return Ok(Err(EXIT_FAILED));
    }
    let Ok(bytes) = meta::read_bytes(dir) else {
        writeln!(
            err,
            "reboot: session '{}' state vanished at the stop check ({when}).",
            frozen.name
        )?;
        return Ok(Err(EXIT_FAILED));
    };
    match verify_stopped(&bytes, &frozen.name) {
        StopState::Stopped => Ok(Ok(())),
        StopState::Alive => {
            writeln!(
                err,
                "reboot: '{}' is still running on its recorded tmux server ({when}) — refusing to cross the destructive boundary on a live session.",
                frozen.name
            )?;
            Ok(Err(EXIT_FAILED))
        }
        StopState::Unknown => {
            writeln!(
                err,
                "reboot: could not PROVE '{}' is stopped on its recorded tmux server ({when}) — the server did not answer, or none is recorded. Refusing rather than act on a session that may still be live.",
                frozen.name
            )?;
            Ok(Err(EXIT_FAILED))
        }
    }
}

/// `_compact-archive` core entry — the FIRST stage of the two-stage destructive
/// protocol.
#[allow(
    clippy::too_many_arguments,
    reason = "the archive volatiles bash supplies at the boundary — git push facts, preserved/workdir, and the UTC instant std cannot format — are each a distinct field"
)]
pub(crate) fn archive_step(
    dir: &Path,
    tuple: &str,
    keep_history: bool,
    archived_at: &str,
    push_outcome: &str,
    push_ref: &str,
    preserved: &str,
    workdir: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let Some(frozen) = FrozenTuple::parse(tuple) else {
        writeln!(
            err,
            "reboot: internal error — the frozen tuple did not parse (expected ten fields)."
        )?;
        return Ok(EXIT_FAILED);
    };
    if let Err(code) =
        gate_revalidate_and_stopped(dir, &frozen, keep_history, "before archive", err)?
    {
        return Ok(code);
    }
    let Some(root) = crate::doors::state_root(crate::shape::current()) else {
        writeln!(err, "reboot: cannot resolve the ae state root.")?;
        return Ok(EXIT_FAILED);
    };
    let archive_root = root.join("archive");
    let ops = crate::archive::publish::Ops {
        reason: crate::archive::publish::Reason::Reboot,
        push_outcome,
        push_ref,
        preserved,
        workdir,
        archived_at,
    };
    // The same complete candidate and unchanged-reuse proof End uses, under
    // the same writer holds. Existing archives are immutable, including old
    // archives without retained/: none can be silently supplemented.
    let Some(_held) = retention_snapshot(dir, &frozen.name, &ops, err).map_err(io::Error::other)?
    else {
        return Ok(EXIT_FAILED);
    };
    // Preflight the recovery command itself: `--from` must accept this archive.
    let mut sink = Vec::new();
    let code = crate::archive::from::run(&archive_root, &frozen.uuid, &mut sink, err)?;
    if code != 0 {
        writeln!(
            err,
            "reboot: the archive was published but is not inheritable — refusing to tear down against a recovery point that would not restore."
        )?;
        return Ok(code);
    }
    // The recovery point, now durable and proven — printed BEFORE any teardown runs.
    writeln!(out, "recover: ae {} --from {}", frozen.name, frozen.uuid)?;
    Ok(0)
}

/// Return writer holds with the complete snapshot proof. Teardown keeps them
/// through canonical unregister; `archive_step` releases them on return.
fn retention_snapshot(
    dir: &Path,
    name: &str,
    ops: &crate::archive::publish::Ops,
    err: &mut impl Write,
) -> crate::error::Result<Option<crate::archive::publish::SourceGuards>> {
    let held = match crate::archive::publish::hold_retained_sources(dir) {
        Ok(held) => Some(held),
        Err(why) => {
            writeln!(err, "reboot: {why}")?;
            None
        }
    };
    if let Some(held) = held
        && crate::archive::publish::retained_snapshot(dir, ops, &held, &mut io::sink(), err)? == 0
    {
        return Ok(Some(held));
    }
    writeln!(
        err,
        "reboot: retention failed; the stopped live directory {} remains registered. For a capture failure, fix the cause above, then run: ae reboot {name}. For a differing or incomplete archive, follow the recovery steps above instead. To resume the kept session, run: ae {name}.",
        dir.display()
    )?;
    Ok(None)
}

/// Re-validate the durable archive as an inheritable recovery point,
/// immediately before teardown.
fn archive_recovery_point_valid(
    archive_root: &Path,
    uuid: &str,
    err: &mut impl Write,
) -> io::Result<bool> {
    let mut sink = Vec::new();
    Ok(crate::archive::from::run(archive_root, uuid, &mut sink, err)? == 0)
}

/// `_compact-teardown` core entry — the SECOND stage.
pub(crate) fn teardown_step(
    dir: &Path,
    tuple: &str,
    keep_history: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let Some(frozen) = FrozenTuple::parse(tuple) else {
        writeln!(
            err,
            "reboot: internal error — the frozen tuple did not parse (expected ten fields)."
        )?;
        return Ok(EXIT_FAILED);
    };
    if let Err(code) =
        gate_revalidate_and_stopped(dir, &frozen, keep_history, "before teardown", err)?
    {
        return Ok(code);
    }
    let Some(root) = crate::doors::state_root(crate::shape::current()) else {
        writeln!(err, "reboot: cannot resolve the ae state root.")?;
        return Ok(EXIT_FAILED);
    };
    let archive_root = root.join("archive");
    // C2's separate-stage boundary: teardown is its OWN invocation, so it must
    // not trust that the archive the archive step proved is still the same tree
    // now.
    if !archive_recovery_point_valid(&archive_root, &frozen.uuid, err)? {
        writeln!(
            err,
            "reboot: refusing teardown — no durable, inheritable archive at {} to recover from. The live session is retained.",
            archive_root.join(&frozen.uuid).display()
        )?;
        return Ok(EXIT_FAILED);
    }
    // This stage is independently callable: prove the complete live payload
    // still matches its recovery point, and hold every writer out until the
    // canonical state is gone. Inheritability alone cannot prove retention.
    let archived_at = crate::time::Timestamp::now().to_string();
    let ops = crate::archive::publish::Ops {
        reason: crate::archive::publish::Reason::Reboot,
        push_outcome: "not-managed",
        push_ref: "-",
        preserved: "-",
        workdir: "",
        archived_at: &archived_at,
    };
    let Some(_held) = retention_snapshot(dir, &frozen.name, &ops, err).map_err(io::Error::other)?
    else {
        return Ok(EXIT_FAILED);
    };
    let code = crate::teardown::run(dir, out, err)?;
    if code != 0 {
        return Ok(code);
    }
    // The exec plan: the driver relaunches `ae <name> --from <uuid>` (reboot is local-only, so
    // the fresh session is the default local mode).
    writeln!(out, "{}\u{1f}{}", frozen.name, frozen.uuid)?;
    Ok(0)
}

// ── The semantic handover: wait for BOTH facts, or withdraw ──────────────────────
//
// The handover is delivered through the session's own `ask` as a tracked request from the
// reserved reboot actor `ae:reboot:<uuid>`, carrying a memo BASELINE in its body. These
// two cores own the WAIT and the WITHDRAWAL, reading the ledger and the memo; the caller
// branches on the exit code alone. The pre-rename `ae:compact:<uuid>` opener is
// legacy-only, never written again, and matched permanently beside the new one.

/// The poll interval between reads while waiting.
const HANDOVER_POLL: Duration = Duration::from_secs(2);

/// The default handover bound when the caller passes no `--timeout`. The
/// `AE_COMPACT_HANDOVER_SECS` override is resolved by the driver, which passes the value
/// through.
pub(crate) const DEFAULT_HANDOVER_SECS: u64 = 300;

/// One flat member of an event line equals `want` — present AND equal, distinguishing an
/// absent key (which never matches) from one present and equal.
fn field_eq(line: &[u8], key: &str, want: &[u8]) -> bool {
    event_text::member(line, key).value() == Some(want)
}

/// The pre-delivery memo boundary embedded in the request body
/// (`AE-COMPACT-MEMO-BASELINE=<n>`).
fn baseline_from_body(body: &[u8]) -> Option<usize> {
    for line in body.split(|&b| b == b'\n') {
        if let Some(rest) = line.strip_prefix(b"AE-COMPACT-MEMO-BASELINE=") {
            // The marker is authoritative once found: a malformed value is a
            // corrupt request, NOT a reason to fall back to 0.
            return std::str::from_utf8(rest)
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok());
        }
    }
    None
}

/// The stored request body IF it is a readable regular file, else `None`.
pub(crate) fn read_body_regular(path_bytes: &[u8]) -> Option<Vec<u8>> {
    let path = Path::new(OsStr::from_bytes(path_bytes));
    if !crate::archive::regular_file(path) {
        return None;
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the stored request body a handover reply names, read after its \
                  regular-file gate — see clippy.toml"
    )]
    let body = std::fs::read(path);
    Some(body.unwrap_or_default())
}

/// A `reply` for the EXACT ref, from the `main` slot of the FROZEN session.
fn reply_seen(events: &[u8], reference: &str, session: &str) -> bool {
    event_text::read_lines(events).into_iter().any(|line| {
        event_text::event_line(line).is_some_and(|line| {
            field_eq(line, "action", b"reply")
                && field_eq(line, "ref", reference.as_bytes())
                && field_eq(line, "actor_slot", b"main")
                && field_eq(line, "actor_session", session.as_bytes())
        })
    })
}

/// Authors of valid handover rows appended after this request's baseline.
fn handover_authors_after(memo: &[u8], baseline: usize) -> impl Iterator<Item = &[u8]> {
    let tail = memo.get(baseline..).unwrap_or(&[]);
    tail.split(|&b| b == b'\n').filter_map(|row| {
        let mut cols = row.splitn(4, |&b| b == b'\t');
        let ts = cols.next()?;
        let author = cols.next()?;
        let topic = cols.next()?;
        let text = cols.next()?;
        (!ts.is_empty() && !author.is_empty() && topic == b"handover" && !text.is_empty())
            .then_some(author)
    })
}

/// The request `reference` names among `ledger`'s rows, or `None` if they hold no such
/// request.
fn request_in(ledger: &[u8], reference: &str) -> Option<requests::Request> {
    requests::states(ledger)
        .into_iter()
        .find(|r| r.id == reference.as_bytes())
}

/// A pinned ask moves with its session. The recorded directory is only text:
/// even if another session took that name, read only the current session's file.
fn handover_body(dir: &Path, req: &requests::Request) -> Option<Vec<u8>> {
    use requests::Pin;
    use store::SourceRead;

    let dir = dir.parent()?.join(dir.file_name()?);
    store::prove_real_directory(&dir).ok()?;
    let messages = dir.join("messages");
    let actor = std::str::from_utf8(&req.from).ok()?;
    let compact = actor.strip_prefix("ae:compact:");
    let uuid = compact.or_else(|| actor.strip_prefix("ae:reboot:"))?;
    if !req.ledger_valid
        || req.kind != b"ask"
        || req.to_slot.value() != Some(b"main")
        || !crate::archive::is_canonical_uuid(uuid)
    {
        return None;
    }
    let path = std::str::from_utf8(&req.body_file).ok()?;
    let (parent, file) = path.rsplit_once('/')?;
    let pinned = match req.to_session_id.pin() {
        Pin::Id(id) if id == uuid => true,
        Pin::None if Path::new(parent) == messages => false,
        _ => return None,
    };
    // Older unpinned asks in place can have plain names. A writer id
    // always binds the file to its own ask, even without a .txt suffix.
    let (stem, _) = file.split_once(".ask.")?;
    if stem.as_bytes() != req.id && (pinned || crate::tracked::is_request_id(stem)) {
        return None;
    }
    match store::read_capped_in(&dir, store::META, 1 << 20).ok()? {
        SourceRead::Ready(bytes) if meta::session_id_of(&bytes) == uuid => {}
        SourceRead::Absent if !pinned && compact.is_some() => {}
        _ => return None,
    }
    match store::read_capped_in(&messages, file, 65_536) {
        Ok(SourceRead::Ready(bytes)) => Some(bytes),
        _ => None,
    }
}

/// `_compact-wait <session-dir> <ref> [--timeout <secs>]` core — the bounded
/// wait for the TWO handover facts.
pub(crate) fn wait_step(
    dir: &Path,
    reference: &str,
    timeout_secs: u64,
    err: &mut impl Write,
) -> io::Result<u8> {
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned();
    let store = store::open(dir);
    let Some(req) = request_in(&store.complete_records(), reference) else {
        writeln!(
            err,
            "reboot: cannot wait on {reference} — the ledger has no such request. Nothing was stopped and nothing was archived."
        )?;
        return Ok(EXIT_FAILED);
    };
    // The memo baseline is REQUIRED evidence: without it the "new handover
    // memo" fact cannot be told from a memo that predates this request.
    let Some(baseline) = handover_body(dir, &req).and_then(|b| baseline_from_body(&b)) else {
        writeln!(
            err,
            "reboot: cannot establish the handover memo baseline for {reference} — its request body is missing, not a regular file, or carries no valid AE-COMPACT-MEMO-BASELINE marker. Refusing the wait; nothing was stopped and nothing was archived."
        )?;
        return Ok(EXIT_FAILED);
    };
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut saw_reply;
    let mut saw_memo;
    loop {
        saw_reply = reply_seen(&store.container(), reference, &name);
        // The ask names main. The reply's display name can be changed with --as.
        saw_memo = handover_authors_after(&store.memo_bytes_or_empty(), baseline)
            .any(|author| author == req.to.as_slice());
        if saw_reply && saw_memo {
            writeln!(
                err,
                "reboot: handover complete (reply {reference} and a new handover memo)."
            )?;
            return Ok(0);
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep(HANDOVER_POLL.min(deadline - now));
    }

    writeln!(
        err,
        "reboot: no complete handover within {timeout_secs}s — a reply AND a new handover memo are both required."
    )?;
    if saw_reply {
        // The reply CLOSED the request, so there is nothing left to keep waiting on and a
        // re-run asks again from scratch.
        writeln!(
            err,
            "  The reply arrived; the handover memo did not. {reference} is answered and closed, so a re-run sends a FRESH request. Ask your main agent to write the memo first (memo add --topic handover ...), or run ae reboot --digest-only {name} to archive the digest as it stands."
        )?;
    } else if saw_memo {
        writeln!(
            err,
            "  The handover memo was written; the reply did not arrive. The request stays open: re-run ae reboot {name} to keep waiting on it, or ae reboot --digest-only {name} to archive the digest as it stands."
        )?;
    } else {
        writeln!(
            err,
            "  The request stays open: re-run ae reboot {name} to keep waiting on it, or ae reboot --digest-only {name} to archive the digest as it stands."
        )?;
    }
    Ok(EXIT_FAILED)
}

/// `_compact-cancel <session-dir> <ref>` core — withdraw an outstanding reboot
/// handover request, the `--digest-only` degradation.
pub(crate) fn cancel_step(dir: &Path, reference: &str, err: &mut impl Write) -> io::Result<u8> {
    // Read raw: the withdrawal is appended on what is found here, and an unfinished line
    // would take it.
    let Some(req) = request_in(&store::open(dir).container(), reference) else {
        writeln!(
            err,
            "reboot: cannot withdraw {reference} — the ledger has no such request."
        )?;
        return Ok(EXIT_FAILED);
    };
    let actor = String::from_utf8_lossy(&req.from).into_owned();
    let ours = reboot_actor(dir);
    let legacy = legacy_compact_actor(dir);
    if ours.is_empty() || (req.from != ours.as_bytes() && req.from != legacy.as_bytes()) {
        writeln!(
            err,
            "reboot: refusing to withdraw {reference} — it was not opened by reboot (opener '{actor}')."
        )?;
        return Ok(EXIT_FAILED);
    }
    if req.status != requests::Status::Pending {
        // Already replied or already withdrawn — nothing to take back.
        return Ok(0);
    }
    let line = crate::state::event_line(
        crate::time::Timestamp::now(),
        &actor,
        "cancel",
        reference,
        "withdrawn: --digest-only, semantic handover skipped",
    );
    crate::store::open(dir).append_event(&line)?;
    Ok(0)
}

/// The session uuid the handover binds to, or empty when the meta names
/// none valid.
fn handover_uuid(dir: &Path) -> String {
    meta::read_bytes(dir)
        .ok()
        .and_then(|b| meta_str(&b, "session_id"))
        .map(|raw| crate::archive::canonical_uuid(&raw))
        .unwrap_or_default()
}

/// The reserved reboot actor for the session at `dir` —
/// `ae:reboot:<session-uuid>`, the sender the handover is delivered as and the
/// opener a withdrawal must match.
fn reboot_actor(dir: &Path) -> String {
    let uuid = handover_uuid(dir);
    if uuid.is_empty() {
        String::new()
    } else {
        format!("ae:reboot:{uuid}")
    }
}

/// The pre-rename writer — `ae:compact:<session-uuid>`, legacy-only, never
/// written again, matched permanently beside [`reboot_actor`].
fn legacy_compact_actor(dir: &Path) -> String {
    let uuid = handover_uuid(dir);
    if uuid.is_empty() {
        String::new()
    } else {
        format!("ae:compact:{uuid}")
    }
}

/// `_compact-memo-baseline <dir>` core — print the current `memo.tsv` byte
/// size, the pre-delivery boundary the driver embeds in the handover request
/// body.
pub(crate) fn memo_baseline_step(dir: &Path, out: &mut impl Write) -> io::Result<u8> {
    let memo = store::open(dir).memo_bytes_or_empty();
    write!(out, "{}", memo.len())?;
    Ok(0)
}

/// The journal ends in an unterminated line: it may open or settle a handover
/// request, and a handover step appends on the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unproven;

/// What an [`Unproven`] lookup says.
pub(crate) const UNPROVEN: &str = "the journal ends in an unterminated line, so ae cannot prove \
     which handover request is outstanding";

/// The ref of the outstanding handover request ([`pending_handover`]), asked
/// before a handover is sent, reused or withdrawn: each of those leads to an
/// append, so only a whole journal answers.
///
/// # Errors
///
/// [`Unproven`].
pub(crate) fn outstanding_request(dir: &Path) -> Result<Option<Vec<u8>>, Unproven> {
    let container = store::open(dir).container();
    if crate::event_text::unterminated(&container) {
        return Err(Unproven);
    }
    Ok(pending_handover(dir, &container))
}

/// The ref of the FIRST still-pending handover request among `ledger`'s rows
/// opened by this session's reboot actor — or its legacy pre-rename actor.
pub(crate) fn pending_handover(dir: &Path, ledger: &[u8]) -> Option<Vec<u8>> {
    let actor = reboot_actor(dir);
    let legacy = legacy_compact_actor(dir);
    if actor.is_empty() {
        return None;
    }
    requests::states(ledger)
        .into_iter()
        .find(|r| {
            r.status == requests::Status::Pending
                && (r.from == actor.as_bytes() || r.from == legacy.as_bytes())
        })
        .map(|r| r.id)
}

/// `_compact-find-outstanding <dir>` core — print [`outstanding_request`]'s
/// ref, or nothing; an [`Unproven`] lookup is refused.
pub(crate) fn find_outstanding_step(
    dir: &Path,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let Ok(found) = outstanding_request(dir) else {
        writeln!(err, "reboot: {UNPROVEN}.")?;
        return Ok(EXIT_FAILED);
    };
    out.write_all(&found.unwrap_or_default())?;
    Ok(0)
}

#[cfg(test)]
fn memo_after(memo: &[u8], baseline: usize) -> bool {
    handover_authors_after(memo, baseline).next().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temp session dir under a scratch root that doubles as `AE_HOME`.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ae-compact-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch");
            Self(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const UUID: &str = "11111111-1111-1111-1111-111111111111";

    /// Build a session dir with `meta` lines and a `[workspace]` config,
    /// returning the session dir.
    fn session(s: &Scratch, extra_meta: &str, config_body: Option<&str>) -> PathBuf {
        let dir = s.0.join("sess");
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = s.0.join("config");
        let config_line = if let Some(body) = config_body {
            std::fs::write(&config_path, body).unwrap();
            format!("config={}\n", config_path.display())
        } else {
            String::new()
        };
        let meta = format!(
            "session_id={UUID}\nmode=local\norigin={}\nseat.main=main\nprofile.main=cl\nharness_session.main={UUID}\n{config_line}{extra_meta}",
            s.0.display()
        );
        std::fs::write(dir.join("meta"), meta).unwrap();
        dir
    }

    fn run(dir: &Path, keep_history: bool) -> (u8, String, String) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = freeze(dir, keep_history, &mut out, &mut err).expect("freeze ran");
        (
            code,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )
    }

    #[test]
    fn a_local_session_emits_the_ten_field_tuple() {
        let s = Scratch::new("ok");
        let dir = session(&s, "", Some("[workspace]\nmain = cl\nworkers = a, b\n"));
        let (code, out, err) = run(&dir, false);
        assert_eq!(code, 0, "{err}");
        let fields: Vec<&str> = out.trim_end().split('\u{1f}').collect();
        assert_eq!(fields.len(), 10, "ten fields: {out:?}");
        assert_eq!(fields[0], "sess");
        assert_eq!(fields[1], UUID);
        assert_eq!(fields[3], "local");
        assert_eq!(fields[6], "false", "purge false without a purge config");
        assert_eq!(fields[8], "main", "the seat name is the handover ref");
        assert_eq!(fields[9], "main=cl workers=a, b");
    }

    #[test]
    fn a_managed_mode_is_refused_local_only() {
        let s = Scratch::new("git");
        let dir = session(&s, "", Some("[workspace]\nmain = cl\n"));
        std::fs::write(
            dir.join("meta"),
            format!(
                "session_id={UUID}\nmode=git\norigin={}\nseat.main=main\nprofile.main=cl\n",
                s.0.display()
            ),
        )
        .unwrap();
        let (code, _out, err) = run(&dir, false);
        assert_eq!(code, 1);
        assert!(err.contains("local-mode only"), "{err}");
    }

    /// Identity v2 (P1, read side).
    #[test]
    fn identity_v2_only_meta_hands_over_from_the_named_seat() {
        let s = Scratch::new("v2only");
        let dir = session(&s, "", Some("[workspace]\nmain = lead\n"));
        std::fs::write(
            dir.join("meta"),
            format!(
                "session_id={UUID}\nmode=local\norigin={}\nconfig={}\nschema=2\nseat.main=lead\nprofile.main=fable5\n",
                s.0.display(),
                s.0.join("config").display()
            ),
        )
        .unwrap();
        let (code, out, err) = run(&dir, false);
        assert_eq!(code, 0, "{err}");
        let fields: Vec<&str> = out.trim_end().split('\u{1f}').collect();
        assert_eq!(fields[8], "lead", "the handover ref is the seat's name");
    }

    #[test]
    fn no_valid_session_id_is_refused_with_refresh_migrate() {
        let s = Scratch::new("nouuid");
        let dir = session(&s, "", Some("[workspace]\nmain = cl\n"));
        std::fs::write(
            dir.join("meta"),
            format!(
                "session_id=not-a-uuid\nmode=local\norigin={}\nseat.main=main\nprofile.main=cl\n",
                s.0.display()
            ),
        )
        .unwrap();
        let (code, _out, err) = run(&dir, false);
        assert_eq!(code, 1);
        assert!(
            err.contains("no valid session id") && err.contains("refresh"),
            "{err}"
        );
    }

    #[test]
    fn a_missing_origin_is_refused() {
        let s = Scratch::new("noorigin");
        let dir = s.0.join("sess");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta"),
            format!("session_id={UUID}\nmode=local\nseat.main=main\nprofile.main=cl\n"),
        )
        .unwrap();
        let (code, _out, err) = run(&dir, false);
        assert_eq!(code, 1);
        assert!(err.contains("records no origin"), "{err}");
    }

    #[test]
    fn an_unresolvable_origin_is_refused() {
        let s = Scratch::new("badorigin");
        let dir = s.0.join("sess");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta"),
            format!(
                "session_id={UUID}\nmode=local\norigin=/no/such/place/xyz\nseat.main=main\nprofile.main=cl\n"
            ),
        )
        .unwrap();
        let (code, _out, err) = run(&dir, false);
        assert_eq!(code, 1);
        assert!(err.contains("does not resolve"), "{err}");
    }

    #[test]
    fn no_main_agent_is_refused() {
        let s = Scratch::new("nomain");
        let dir = s.0.join("sess");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta"),
            format!("session_id={UUID}\nmode=local\norigin={}\n", s.0.display()),
        )
        .unwrap();
        let (code, _out, err) = run(&dir, false);
        assert_eq!(code, 1);
        assert!(err.contains("no main agent"), "{err}");
    }

    #[test]
    fn a_config_naming_no_workspace_main_is_refused() {
        let s = Scratch::new("nowsmain");
        let dir = session(&s, "", Some("[agents]\ncl = claude\n"));
        let (code, _out, err) = run(&dir, false);
        assert_eq!(code, 1);
        assert_eq!(
            err,
            "Error: the workspace roster is not launchable:\n  - workspace.main is not set — name the standing main seat.\n",
            "the launch's own refusal"
        );
    }

    #[test]
    fn a_purge_config_is_refused_unless_keep_history() {
        let s = Scratch::new("purge");
        let dir = session(
            &s,
            "",
            Some("[workspace]\nmain = cl\npurge_agent_history = true\n"),
        );
        let (code, _out, err) = run(&dir, false);
        assert_eq!(code, 1);
        assert!(
            err.contains("purge_agent_history") && err.contains("--keep-history"),
            "{err}"
        );
        // keep_history overrides the contradiction and succeeds.
        let (code2, out2, err2) = run(&dir, true);
        assert_eq!(code2, 0, "{err2}");
        assert_eq!(out2.trim_end().split('\u{1f}').nth(6), Some("false"));
    }

    #[test]
    fn a_present_but_undecodable_config_is_refused() {
        // The purge-bypass regression: a config that is a REAL regular file (so
        // the old is_file gate passed) but whose bytes cannot be decoded must
        // refuse — not read as empty and let a purge=true setting slip through.
        let s = Scratch::new("badcfg");
        let dir = s.0.join("sess");
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = s.0.join("bad-config");
        std::fs::write(&cfg, [0xff, 0xfe, 0x00, 0x9c]).unwrap();
        std::fs::write(
            dir.join("meta"),
            format!(
                "session_id={UUID}\nmode=local\norigin={}\nseat.main=main\nprofile.main=cl\nconfig={}\n",
                s.0.display(),
                cfg.display()
            ),
        )
        .unwrap();
        let (code, _out, err) = run(&dir, false);
        assert_eq!(code, 1);
        assert!(err.contains("cannot be read"), "{err}");
    }

    #[test]
    fn a_field_carrying_the_separator_byte_is_refused() {
        // A resolved value with a 0x1f would forge extra tuple fields; the
        // framing guard refuses rather than emit a tuple that does not
        // round-trip. The recorded config path carries it here: a roster name
        // with the byte never gets this far, the launch grammar refuses it first.
        let s = Scratch::new("framing");
        let config = s.0.join("config\u{1f}x");
        std::fs::write(&config, "[workspace]\nmain = cl\n").unwrap();
        let dir = session(&s, &format!("config={}\n", config.display()), None);
        let (code, out, err) = run(&dir, false);
        assert_eq!(code, 1, "{err}");
        assert!(
            err.contains("U+001F") || err.contains("control byte"),
            "{err}"
        );
        assert!(out.is_empty(), "no tuple emitted on refusal: {out:?}");
    }

    #[test]
    fn a_meta_with_no_main_seat_is_refused_not_emitted() {
        // An empty `seat.main`, a slot named twice, and a bare v1 `agent.` row
        // each leave no `main` entry — freeze refuses rather than emitting a
        // handover ref with nowhere to deliver. A v1 meta is refused at the same
        // gate as a doubtful roster, and never mistaken for a session with no
        // agents.
        for bad in [
            "seat.main=",
            "seat.main=a\nseat.main=b",
            "agent.main=cl:main",
        ] {
            let s = Scratch::new("malformedmain");
            let dir = s.0.join("sess");
            std::fs::create_dir_all(&dir).unwrap();
            let cfg = s.0.join("config");
            std::fs::write(&cfg, "[workspace]\nmain = cl\n").unwrap();
            std::fs::write(
                dir.join("meta"),
                format!(
                    "session_id={UUID}\nmode=local\norigin={}\n{bad}\nconfig={}\n",
                    s.0.display(),
                    cfg.display()
                ),
            )
            .unwrap();
            let (code, out, err) = run(&dir, false);
            assert_eq!(code, 1, "{bad:?}: {err}");
            assert!(err.contains("no main agent"), "{bad:?}: {err}");
            assert!(out.is_empty(), "{bad:?} emitted a tuple: {out:?}");
        }
    }

    // The FIFO global regression lives in the black-box `tests/it/compact.rs`:
    // creating a FIFO needs `mkfifo(1)`, and `std::process::Command` is a
    // crate-wide disallowed type whose only sanctioned doors are in the
    // it-target (`crate::cli::mkfifo`).

    #[test]
    fn a_present_nonregular_local_config_is_refused_not_ignored() {
        // The origin's local `.ae/config` exists but is a DIRECTORY (a present,
        // non- regular node).
        let s = Scratch::new("nonreglocal");
        std::fs::create_dir_all(s.0.join(".ae").join("config")).unwrap();
        let dir = session(&s, "", Some("[workspace]\nmain = cl\n"));
        let (code, out, err) = run(&dir, false);
        assert_eq!(code, 1, "{err}");
        assert!(
            err.contains("local .ae/config") && err.contains("not a readable regular file"),
            "{err}"
        );
        assert!(out.is_empty(), "no tuple emitted on refusal: {out:?}");
    }

    #[test]
    fn an_untraversable_local_config_is_refused_not_ignored() {
        // The local override EXISTS but its parent `.ae` is untraversable, so
        // lstat on it fails with a permission error — NOT NotFound.
        use std::os::unix::fs::PermissionsExt as _;
        let s = Scratch::new("untraversable");
        let dotae = s.0.join(".ae");
        std::fs::create_dir_all(&dotae).unwrap();
        std::fs::write(dotae.join("config"), "[workspace]\nmain = local\n").unwrap();
        std::fs::set_permissions(&dotae, std::fs::Permissions::from_mode(0o000)).unwrap();
        // If this process can still traverse `.ae` (e.g. it runs as root), the premise
        // does not hold — restore and skip rather than assert a false negative.
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: this test's own premise check — that `.ae` really is \
                      untraversable for this process — see clippy.toml"
        )]
        let probe = std::fs::symlink_metadata(dotae.join("config"));
        let denied = probe.is_err();
        if !denied {
            let _ = std::fs::set_permissions(&dotae, std::fs::Permissions::from_mode(0o755));
            eprintln!("`.ae` traversal not denied (root?); skipping untraversable regression");
            return;
        }
        let dir = session(&s, "", Some("[workspace]\nmain = cl\n"));
        let (code, out, err) = run(&dir, false);
        // Restore before asserting so the scratch dir can always be cleaned up on drop.
        let _ = std::fs::set_permissions(&dotae, std::fs::Permissions::from_mode(0o755));
        assert_eq!(code, 1, "{err}");
        assert!(err.contains("local .ae/config"), "{err}");
        assert!(out.is_empty(), "no tuple emitted on refusal: {out:?}");
    }

    // ---- FrozenTuple ----

    fn tuple10(
        name: &str,
        uuid: &str,
        mode: &str,
        origin: &str,
        config: &str,
        purge: bool,
    ) -> String {
        [
            name,
            uuid,
            "session",
            mode,
            origin,
            config,
            if purge { "true" } else { "false" },
            "/arch",
            "cl:main",
            "main=cl workers=-",
        ]
        .join("\u{1f}")
    }

    #[test]
    fn frozen_tuple_parses_ten_fields_and_keeps_the_seven_rust_uses() {
        let f = FrozenTuple::parse(&tuple10("sess", UUID, "local", "/o", "/c", true))
            .expect("ten fields parse");
        assert_eq!(f.name, "sess");
        assert_eq!(f.uuid, UUID);
        assert_eq!(f.mode, "local");
        assert_eq!(f.origin, "/o");
        assert_eq!(f.config, "/c");
        assert!(f.purge);
        // The roster (10th field) is now kept too — the revalidate roster-drift gate reads it.
        assert_eq!(f.roster, "main=cl workers=-");
    }

    #[test]
    fn frozen_tuple_rejects_wrong_arity() {
        assert!(FrozenTuple::parse("only-one").is_none());
        assert!(FrozenTuple::parse("a\u{1f}b\u{1f}c").is_none());
        let eleven = "x\u{1f}".repeat(10) + "extra";
        assert!(FrozenTuple::parse(&eleven).is_none(), "eleven fields");
        // A trailing newline is tolerated (the tuple is one line).
        assert!(
            FrozenTuple::parse(&format!(
                "{}\n",
                tuple10("s", UUID, "local", "/o", "/c", false)
            ))
            .is_some()
        );
    }

    // ---- verify_stopped selector guard (C1) ----
    //
    // The recorded-server QUERY tri-state (present → Alive, answered-absent and
    // clean-dead → Stopped, any other failure → Unknown) is the pure
    // `crate::tmux::interpret_stopped`, unit-tested at its own site. Here we cover
    // only what `verify_stopped` itself decides BEFORE any query: a non-positive
    // selector fails closed without asking a server at all.

    #[test]
    fn stop_missing_or_ambiguous_selector_is_unknown() {
        // No selector recorded → Missing → Unknown, before any server is queried.
        assert_eq!(verify_stopped(b"mode=local\n", "sess"), StopState::Unknown);
        // Two selector keys → Ambiguous → Unknown.
        let ambiguous = b"tmux_server=a\ntmux_server=b\ntmux_server_kind=name\n";
        assert_eq!(verify_stopped(ambiguous, "sess"), StopState::Unknown);
    }

    // ---- revalidate (the authorization gate) ----

    fn frozen(origin: &Path, config: &Path) -> FrozenTuple {
        FrozenTuple {
            name: "sess".to_owned(),
            uuid: UUID.to_owned(),
            mode: "local".to_owned(),
            origin: origin.display().to_string(),
            config: config.display().to_string(),
            purge: false,
            // Every revalidate fixture's config is `[workspace] main = cl` (no workers), so
            // this is the roster it resolves to — a match, so the drift gate passes and each
            // test exercises the check it targets rather than tripping the roster gate first.
            roster: "main=cl workers=-".to_owned(),
        }
    }

    #[test]
    fn revalidate_accepts_the_unchanged_session() {
        let s = Scratch::new("reval-ok");
        let dir = session(&s, "", Some("[workspace]\nmain = cl\n"));
        let f = frozen(&s.0, &s.0.join("config"));
        assert!(revalidate(&dir, &f, false, "test").is_ok());
    }

    #[test]
    fn revalidate_refuses_an_altered_name_binding_it_to_the_operand() {
        // The altered-tuple attack: field 1 is rewritten from the real session
        // name to some other (absent) name.
        let s = Scratch::new("reval-name");
        let dir = session(&s, "", Some("[workspace]\nmain = cl\n"));
        let mut f = frozen(&s.0, &s.0.join("config"));
        f.name = "ghost".to_owned(); // the real session dir basename is "sess"
        let e = revalidate(&dir, &f, false, "test").unwrap_err();
        assert!(
            e.contains("the session directory is 'sess'")
                && e.contains("does not point at this session"),
            "{e}"
        );
    }

    #[test]
    fn revalidate_refuses_a_replacement_uuid() {
        let s = Scratch::new("reval-repl");
        let dir = session(&s, "", Some("[workspace]\nmain = cl\n"));
        let mut f = frozen(&s.0, &s.0.join("config"));
        f.uuid = "99999999-9999-9999-9999-999999999999".to_owned();
        let e = revalidate(&dir, &f, false, "test").unwrap_err();
        assert!(e.contains("not the session that was authorized"), "{e}");
    }

    #[test]
    fn revalidate_refuses_a_changed_origin() {
        let s = Scratch::new("reval-origin");
        let dir = session(&s, "", Some("[workspace]\nmain = cl\n"));
        let mut f = frozen(&s.0, &s.0.join("config"));
        f.origin = "/somewhere/else".to_owned();
        assert!(
            revalidate(&dir, &f, false, "test")
                .unwrap_err()
                .contains("changed origin")
        );
    }

    #[test]
    fn revalidate_refuses_a_purge_flip_unless_keep_history() {
        let s = Scratch::new("reval-purge");
        let dir = session(
            &s,
            "",
            Some("[workspace]\nmain = cl\npurge_agent_history = true\n"),
        );
        let f = frozen(&s.0, &s.0.join("config"));
        // Frozen.purge is false, but the live config now purges → refuse.
        assert!(
            revalidate(&dir, &f, false, "test")
                .unwrap_err()
                .contains("purge_agent_history")
        );
        // --keep-history authorizes it.
        assert!(revalidate(&dir, &f, true, "test").is_ok());
    }

    #[test]
    fn revalidate_refuses_a_roster_rewritten_under_the_window() {
        let s = Scratch::new("reval-roster");
        let dir = session(&s, "", Some("[workspace]\nmain = cl\n"));
        let f = frozen(&s.0, &s.0.join("config"));
        // Unchanged config → the shown roster still resolves → accepted.
        assert!(revalidate(&dir, &f, false, "test").is_ok());
        // Rewritten DURING the window to start a different main.
        std::fs::write(s.0.join("config"), "[workspace]\nmain = other\n").unwrap();
        let err = revalidate(&dir, &f, false, "after confirmation").unwrap_err();
        assert!(
            err.contains("would now start a different roster than the one shown"),
            "{err}"
        );
        assert!(err.contains("after confirmation"), "{err}"); // the gate label threads through
        assert!(err.contains("main=cl"), "{err}"); // names what was shown
        assert!(err.contains("main=other"), "{err}"); // and what would start now
    }

    #[test]
    fn revalidate_refuses_a_surviving_spawned_agent() {
        let s = Scratch::new("reval-spawn");
        let dir = s.0.join("sess");
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = s.0.join("config");
        std::fs::write(&cfg, "[workspace]\nmain = cl\n").unwrap();
        std::fs::write(
            dir.join("meta"),
            format!(
                "session_id={UUID}\nmode=local\norigin={}\nseat.main=main\nprofile.main=cl\nharness_session.main={UUID}\nseat.spawned.0=helper\nprofile.spawned.0=gpt\nconfig={}\n",
                s.0.display(),
                cfg.display()
            ),
        )
        .unwrap();
        let f = frozen(&s.0, &cfg);
        let e = revalidate(&dir, &f, false, "test").unwrap_err();
        assert!(
            e.contains("still has spawned agents") && e.contains("helper"),
            "{e}"
        );
    }

    // ---- teardown's archive re-preflight (BLOCKER 2 / C2 separate-stage boundary) ----

    /// Publish a real archive from a session under `<home>/sessions/sess`,
    /// returning the archive root.
    fn published(s: &Scratch) -> PathBuf {
        let dir = s.0.join("sessions").join("sess");
        std::fs::create_dir_all(dir.join("messages")).unwrap();
        let archive_root = s.0.join("archive");
        std::fs::create_dir_all(&archive_root).unwrap();
        std::fs::write(
            dir.join("meta"),
            format!(
                "session=sess\nsession_id={UUID}\nsession_id_origin=session\nmode=local\norigin=/o\nagent.main=cl:lead:sid\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("memo.tsv"), "ts1\tcl:lead\thandover\thi\n").unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            "{\"ts\":\"2026-08-01T00:00:00Z\",\"actor\":\"cl:lead\",\"action\":\"ask\"}\n",
        )
        .unwrap();
        std::fs::write(dir.join("messages").join("m1.txt"), "hello\n").unwrap();
        let ops = crate::archive::publish::Ops {
            reason: crate::archive::publish::Reason::Reboot,
            push_outcome: "-",
            push_ref: "-",
            preserved: "-",
            workdir: "-",
            archived_at: "2026-08-01T00:00:00Z",
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code =
            crate::archive::publish::run(&dir, &ops, &mut out, &mut err).expect("publish ran");
        assert_eq!(code, 0, "publish: {}", String::from_utf8_lossy(&err));
        archive_root
    }

    #[test]
    fn teardown_preflight_accepts_a_real_archive_and_rejects_every_bad_shape() {
        let s = Scratch::new("td-archive");
        let archive_root = published(&s);
        let archive = archive_root.join(UUID);

        // A real, freshly published archive is an inheritable recovery point.
        let mut err = Vec::new();
        assert!(
            archive_recovery_point_valid(&archive_root, UUID, &mut err).unwrap(),
            "a valid archive must be accepted: {}",
            String::from_utf8_lossy(&err)
        );

        // Emptied after the archive step proved it (an empty dir is not an archive).
        let stash = s.0.join("stash");
        std::fs::rename(&archive, &stash).unwrap();
        std::fs::create_dir_all(&archive).unwrap();
        let mut err2 = Vec::new();
        assert!(
            !archive_recovery_point_valid(&archive_root, UUID, &mut err2).unwrap(),
            "an emptied archive dir must be rejected"
        );

        // Replaced by a symlink to the valid tree elsewhere (never followed out of root).
        std::fs::remove_dir(&archive).unwrap();
        std::os::unix::fs::symlink(&stash, &archive).unwrap();
        let mut err3 = Vec::new();
        assert!(
            !archive_recovery_point_valid(&archive_root, UUID, &mut err3).unwrap(),
            "a symlinked archive must be rejected"
        );

        // Vanished entirely.
        std::fs::remove_file(&archive).unwrap(); // remove the symlink
        let mut err4 = Vec::new();
        assert!(
            !archive_recovery_point_valid(&archive_root, UUID, &mut err4).unwrap(),
            "a missing archive must be rejected"
        );
    }

    // ---- the semantic handover wait + cancel (slice B) ----

    const REF: &str = "ae-20260829T000000Z-abcd1234";

    /// A bare session dir named `sess` under the scratch root — the basename `wait_step`
    /// and the reply/session checks bind to.
    fn handover_dir(s: &Scratch) -> PathBuf {
        let dir = s.0.join("sess");
        std::fs::create_dir_all(dir.join("messages")).unwrap();
        dir
    }

    /// Seed a handover ask opening from the LEGACY pre-rename actor —
    /// SLOTLESS sender (`actor_session` present, no `actor_slot`), addressed to
    /// main, with a stored body carrying the memo baseline. Every wait/cancel/
    /// find test built on this seeder pins the permanent legacy acceptance.
    fn seed_handover(dir: &Path, baseline: usize) {
        seed_handover_as(dir, baseline, &format!("ae:compact:{UUID}"));
    }

    /// Seed the same handover ask from an explicit opener actor.
    fn seed_handover_as(dir: &Path, baseline: usize, actor: &str) {
        let body = dir.join("messages").join("handover.ask.txt");
        std::fs::write(
            &body,
            format!("REBOOT HANDOVER ...\nAE-COMPACT-MEMO-BASELINE={baseline}\n"),
        )
        .unwrap();
        let ask = format!(
            "{{\"ts\":\"2026-08-29T00:00:00Z\",\"actor\":\"{actor}\",\"action\":\"ask\",\"target\":\"cl:main\",\"ref\":\"{REF}\",\"body_file\":\"{}\",\"actor_session\":\"sess\",\"target_slot\":\"main\",\"target_session\":\"sess\"}}\n",
            body.display()
        );
        std::fs::write(dir.join("events.jsonl"), ask).unwrap();
    }

    fn append_reply(dir: &Path) {
        use std::io::Write as _;
        let reply = format!(
            "{{\"ts\":\"2026-08-29T00:01:00Z\",\"actor\":\"cl:main\",\"action\":\"reply\",\"ref\":\"{REF}\",\"actor_slot\":\"main\",\"actor_session\":\"sess\",\"target\":\"ae:compact:{UUID}\"}}\n"
        );
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("events.jsonl"))
            .unwrap();
        f.write_all(reply.as_bytes()).unwrap();
    }

    fn status_of(dir: &Path) -> requests::Status {
        let container = store::open(dir).container();
        requests::states(&container)
            .into_iter()
            .find(|r| r.id == REF.as_bytes())
            .expect("the seeded request")
            .status
    }

    // ---- pure predicates ----

    #[test]
    fn baseline_reads_the_body_marker() {
        assert_eq!(
            baseline_from_body(b"intro\nAE-COMPACT-MEMO-BASELINE=42\nmore\n"),
            Some(42)
        );
        // A legitimate zero (empty memo at request time) is NOT the same as no evidence.
        assert_eq!(
            baseline_from_body(b"AE-COMPACT-MEMO-BASELINE=0\n"),
            Some(0),
            "a real 0 baseline is valid"
        );
        // Absent or malformed is UNAVAILABLE EVIDENCE — None, never a silent 0.
        assert_eq!(
            baseline_from_body(b"no marker here\n"),
            None,
            "absent -> None"
        );
        assert_eq!(
            baseline_from_body(b"AE-COMPACT-MEMO-BASELINE=notanumber\n"),
            None,
            "malformed -> None, never a fallback 0"
        );
    }

    #[test]
    fn memo_after_requires_a_handover_row_past_the_offset() {
        let memo = b"a\tcl\thandover\told\n";
        assert!(!memo_after(memo, memo.len()), "nothing past the end");
        assert!(memo_after(memo, 0), "a valid handover row from offset 0");
        assert!(!memo_after(b"a\tcl\tchat\thi\n", 0), "wrong topic");
        assert!(!memo_after(b"a\tcl\thandover\t\n", 0), "empty text");
        assert!(!memo_after(b"\t\thandover\ttext\n", 0), "no ts/author");
    }

    #[test]
    fn reply_seen_matches_ref_slot_and_session_exactly() {
        let ev = format!(
            "{{\"ts\":\"t\",\"actor\":\"cl:main\",\"action\":\"reply\",\"ref\":\"{REF}\",\"actor_slot\":\"main\",\"actor_session\":\"sess\"}}\n"
        );
        assert!(reply_seen(ev.as_bytes(), REF, "sess"));
        assert!(!reply_seen(ev.as_bytes(), "other-ref", "sess"), "wrong ref");
        assert!(!reply_seen(ev.as_bytes(), REF, "other"), "wrong session");
        let worker = ev.replace("\"actor_slot\":\"main\"", "\"actor_slot\":\"worker.0\"");
        assert!(!reply_seen(worker.as_bytes(), REF, "sess"), "wrong slot");
    }

    // ---- wait_step (timeout 0 => a single poll then the timeout branch) ----

    #[test]
    fn wait_succeeds_when_both_facts_are_present() {
        let s = Scratch::new("wait-both");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        seed_handover(&dir, 0);
        append_reply(&dir);
        std::fs::write(
            dir.join("memo.tsv"),
            "2026-08-29T00:01:00Z\tcl:main\thandover\tpicking up\n",
        )
        .unwrap();
        let mut err = Vec::new();
        let code = wait_step(&dir, REF, 0, &mut err).unwrap();
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&err));
        assert!(String::from_utf8_lossy(&err).contains("handover complete"));
    }

    #[test]
    fn wait_times_out_and_leaves_the_request_pending_when_only_the_memo_arrived() {
        let s = Scratch::new("wait-memo");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        seed_handover(&dir, 0);
        std::fs::write(
            dir.join("memo.tsv"),
            "2026-08-29T00:01:00Z\tcl:main\thandover\tpicking up\n",
        )
        .unwrap();
        let mut err = Vec::new();
        let code = wait_step(&dir, REF, 0, &mut err).unwrap();
        assert_eq!(code, EXIT_FAILED);
        let msg = String::from_utf8_lossy(&err);
        // The guidance names the session, as the integration arms assert, and points
        // at the two ways forward.
        assert!(
            msg.contains("stays open") && msg.contains("ae reboot --digest-only sess"),
            "{msg}"
        );
        // Ruling A: a normal timeout writes NOTHING to the ledger — the request is reusable.
        assert_eq!(status_of(&dir), requests::Status::Pending);
    }

    #[test]
    fn wait_reports_the_reply_closed_case() {
        // The reply arrived, the memo did not: the reply already closed the ref, so a
        // re-run must send a fresh request — the guidance says so.
        let s = Scratch::new("wait-reply");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        seed_handover(&dir, 0);
        append_reply(&dir);
        let mut err = Vec::new();
        let code = wait_step(&dir, REF, 0, &mut err).unwrap();
        assert_eq!(code, EXIT_FAILED);
        let msg = String::from_utf8_lossy(&err);
        assert!(
            msg.contains("answered and closed") && msg.contains("FRESH"),
            "{msg}"
        );
    }

    /// What the wait answers once main `lead`, asked by that name, has replied beside the
    /// configured worker `colead`: `old` and `new` author the handover memos before and
    /// after the request.
    fn waited(tag: &str, old: &[&str], new: &[&str]) -> (u8, String) {
        let s = Scratch::new(tag);
        let dir = handover_dir(&s);
        let meta = format!(
            "session_id={UUID}\nmode=local\nschema=2\nseat.main=lead\nprofile.main=cl\nseat.worker.0=colead\nprofile.worker.0=cl\n"
        );
        let parsed = meta::Meta::parse(&meta);
        assert_eq!(parsed.roster()[1].slot, "worker.0", "colead is configured");
        std::fs::write(dir.join("meta"), meta).unwrap();
        let rows = |ts: &str, authors: &[&str]| {
            let row = |author: &&str| format!("{ts}\t{author}\thandover\tresume here\n");
            authors.iter().map(row).collect::<Vec<_>>().concat()
        };
        let before = rows("2026-08-28T23:00:00Z", old);
        let after = rows("2026-08-29T00:00:30Z", new);
        std::fs::write(dir.join("memo.tsv"), format!("{before}{after}")).unwrap();
        seed_handover(&dir, before.len());
        let ask = String::from_utf8(store::open(&dir).container()).unwrap();
        std::fs::write(dir.join("events.jsonl"), ask.replace("cl:main", "lead")).unwrap();
        // Main's slot replies under another `--as` name, which is display only.
        append_reply(&dir);
        let mut err = Vec::new();
        let code = wait_step(&dir, REF, 0, &mut err).unwrap();
        (code, String::from_utf8_lossy(&err).into_owned())
    }

    /// The prompt promises that MAIN writes the handover. Its reply beside another agent's
    /// memo ends the wait as a reply without a memo does, so nothing is stopped.
    #[test]
    fn another_agents_handover_memo_does_not_complete_the_main_reply() {
        let answers = [
            waited("wait-worker", &[], &["colead"]),
            // Main wrote before the request, only the worker wrote since.
            waited("wait-stale", &["lead"], &["colead"]),
            // A spawned helper that main retired: no seat names it any more.
            waited("wait-retired", &[], &["helper"]),
        ];
        let open = |(code, said): &(u8, String)| {
            *code == EXIT_FAILED && said.contains("answered and closed")
        };
        assert!(answers.iter().all(open), "wrong author: {answers:#?}");
    }

    #[test]
    fn the_requested_mains_handover_memo_completes_its_reply() {
        for new in [&["lead"][..], &["colead", "lead", "colead"]] {
            let (code, said) = waited("wait-main", &[], new);
            assert_eq!(code, 0, "{new:?}: {said}");
            assert!(said.contains("handover complete"), "{new:?}: {said}");
        }
    }

    #[test]
    fn wait_refuses_an_unknown_ref() {
        let s = Scratch::new("wait-unknown");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("events.jsonl"), "").unwrap();
        let mut err = Vec::new();
        let code = wait_step(&dir, REF, 0, &mut err).unwrap();
        assert_eq!(code, EXIT_FAILED);
        assert!(String::from_utf8_lossy(&err).contains("no such request"));
    }

    #[test]
    fn wait_fails_closed_when_the_baseline_evidence_is_unavailable() {
        // The BLOCKER (p4runner review dc59b178): a memo written BEFORE the request PLUS a
        // reply must NOT satisfy the two-fact gate when the baseline cannot be established.
        let old_memo = "2026-08-29T00:00:00Z\tcl:main\thandover\twritten BEFORE the request\n";
        let body = |dir: &Path| dir.join("messages").join("handover.ask.txt");

        // (a) body present but carries NO valid marker.
        {
            let s = Scratch::new("wait-nomark");
            let dir = handover_dir(&s);
            seed_handover(&dir, 0);
            std::fs::write(body(&dir), "COMPACT HANDOVER but no baseline marker\n").unwrap();
            append_reply(&dir);
            std::fs::write(dir.join("memo.tsv"), old_memo).unwrap();
            let before = store::open(&dir).container();
            let mut err = Vec::new();
            let code = wait_step(&dir, REF, 0, &mut err).unwrap();
            let msg = String::from_utf8_lossy(&err);
            assert_eq!(code, EXIT_FAILED, "{msg}");
            assert!(
                msg.contains("cannot establish the handover memo baseline"),
                "{msg}"
            );
            // Fail-closed writes NOTHING to the ledger.
            assert_eq!(
                store::open(&dir).container(),
                before,
                "fail-closed appended nothing"
            );
            assert_eq!(
                status_of(&dir),
                requests::Status::Replied,
                "the appended reply closed it (slotless ae-asker arm); fail-closed itself wrote nothing"
            );
        }

        // (b) body MISSING entirely — the same old memo + reply still fails closed.
        {
            let s = Scratch::new("wait-nobody");
            let dir = handover_dir(&s);
            seed_handover(&dir, 0);
            std::fs::remove_file(body(&dir)).unwrap();
            append_reply(&dir);
            std::fs::write(dir.join("memo.tsv"), old_memo).unwrap();
            let mut err = Vec::new();
            let code = wait_step(&dir, REF, 0, &mut err).unwrap();
            let msg = String::from_utf8_lossy(&err);
            assert_eq!(code, EXIT_FAILED, "{msg}");
            assert!(
                msg.contains("cannot establish the handover memo baseline"),
                "{msg}"
            );
        }
        // The legitimate-zero control (a real `AE-COMPACT-MEMO-BASELINE=0` proceeds) is
        // `wait_succeeds_when_both_facts_are_present`, which seeds baseline 0 and succeeds.
    }

    /// The resume path's own view of the same two facts: a memo-only handover
    /// stays outstanding, and the target's reply closes it (the slotless
    /// ae-asker arm), so a re-run opens a FRESH request instead of resuming.
    #[test]
    fn find_outstanding_keeps_a_memo_only_handover_and_drops_an_answered_one() {
        let s = Scratch::new("find-answered");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        seed_handover(&dir, 0);
        std::fs::write(
            dir.join("memo.tsv"),
            "2026-08-29T00:01:00Z\tcl:main\thandover\tpicking up\n",
        )
        .unwrap();
        let mut out = Vec::new();
        find_outstanding_step(&dir, &mut out, &mut Vec::new()).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out),
            REF,
            "memo-only and no reply: still outstanding"
        );
        append_reply(&dir);
        let mut out = Vec::new();
        find_outstanding_step(&dir, &mut out, &mut Vec::new()).unwrap();
        assert!(
            out.is_empty(),
            "answered: {:?}",
            String::from_utf8_lossy(&out)
        );
    }

    /// The codes of the next run's wait after a stopped rename moved the whole session `former` to
    /// `sess` under a pending ask: first with a worker's new handover memo alone, then with main's.
    /// Main has replied, and its old memo is from before the ask. `text` says what became of the
    /// stored text. `reused` puts another session, whose text of that name marks 0, at `former`.
    fn retried(text: &str, reused: bool) -> io::Result<([u8; 2], String)> {
        const OTHER: &str = "22222222-2222-2222-2222-222222222222";
        let s = Scratch::new(&format!("retry-{text}-{reused}"));
        let (old, dir) = (s.0.join("former"), s.0.join("sess"));
        let memo = |day: u8, by: &str| format!("2026-08-{day}T00:01:00Z\t{by}\thandover\tnext\n");
        let mark = format!("AE-COMPACT-MEMO-BASELINE={}\n", memo(28, "lead").len());
        let id = if text == "other-ask" { OTHER } else { REF };
        let body = crate::deliver::store_body(&old, id, "ask", &mark).map_err(io::Error::other)?;
        store::open(&old).append_event(&format!(
            "{{\"ts\":\"2026-08-29T00:00:00Z\",\"actor\":\"ae:reboot:{UUID}\",\"action\":\"ask\",\"target\":\"lead\",\"ref\":\"{REF}\",\"actor_session\":\"former\",\"target_slot\":\"main\",\"target_session\":\"former\",\"target_session_id\":\"{UUID}\",\"summary\":\"REBOOT HANDOVER\",\"body_file\":\"{}\"}}\n",
            body.display()
        ))?;
        std::fs::write(old.join("memo.tsv"), memo(28, "lead"))?;
        std::fs::write(old.join("meta"), format!("session_id={UUID}\n"))?;
        let up = ["link", "dir-link"].iter().position(|link| *link == text);
        if let Some(node) = up.and_then(|up| body.ancestors().nth(up)) {
            std::fs::rename(node, s.0.join("aside"))?;
            std::os::unix::fs::symlink(s.0.join("aside"), node)?;
        }
        std::fs::rename(&old, &dir)?;
        assert_eq!(outstanding_request(&dir), Ok(Some(REF.into())));
        if reused {
            std::fs::create_dir_all(old.join("messages"))?;
            std::fs::write(old.join("meta"), format!("session_id={OTHER}\n"))?;
            std::fs::write(&body, "AE-COMPACT-MEMO-BASELINE=0\n")?;
        }
        store::open(&dir).append_event(&format!(
            "{{\"ts\":\"2026-08-29T00:02:00Z\",\"actor\":\"lead\",\"action\":\"reply\",\"target\":\"ae:reboot:{UUID}\",\"ref\":\"{REF}\",\"actor_slot\":\"main\",\"actor_session\":\"sess\",\"actor_session_id\":\"{UUID}\"}}\n"
        ))?;
        let mut said = Vec::new();
        store::open(&dir).append_memo(memo(29, "colead").as_bytes())?;
        let worker = wait_step(&dir, REF, 0, &mut said)?;
        store::open(&dir).append_memo(memo(29, "lead").as_bytes())?;
        let main = wait_step(&dir, REF, 0, &mut said)?;
        assert_eq!(requests::states(&store::open(&dir).container()).len(), 1);
        Ok(([worker, main], String::from_utf8_lossy(&said).into_owned()))
    }

    /// A timeout promises that the next run keeps waiting on the same ask.
    #[test]
    fn a_reboot_retry_after_a_stopped_rename_finishes_the_same_ask() {
        let (codes, said) = retried("moved", false).expect("setup");
        assert_eq!(codes, [EXIT_FAILED, 0], "{said}");
    }

    #[test]
    fn a_reboot_retry_takes_no_proof_from_the_session_that_reused_the_old_name() {
        for (text, want) in [("moved", [EXIT_FAILED, 0]), ("link", [EXIT_FAILED; 2])] {
            let (codes, said) = retried(text, true).expect("setup");
            assert_eq!(codes, want, "{text}: {said}");
        }
    }

    #[test]
    fn a_reboot_retry_refuses_a_linked_text_and_the_text_of_another_ask() {
        for text in ["link", "dir-link", "other-ask"] {
            let (codes, said) = retried(text, false).expect("setup");
            assert_eq!(codes, [EXIT_FAILED; 2], "{text}: {said}");
        }
    }

    /// What the wait answers for a complete handover whose ask was recorded at `place`: `actor` is
    /// the session that asked, `pin` and `slot` the asked seat, `own` the id that `sess` has now.
    /// The name `former` is taken again, and the text there marks a longer memo.
    /// The `pin` "old" is an ask from before pins and launch tokens, the `own` "gone" a lost meta.
    fn judged(case: &str, place: &str, [actor, pin, own, slot]: [&str; 4]) -> io::Result<String> {
        const OTHER: &str = "ae-20260829T000001Z-abcd1234";
        let s = Scratch::new("retry-identity");
        let (dir, was) = (s.0.join("sess"), place.trim_start_matches("alias/"));
        // The shell writer left a text without `.txt` where its own rename of it failed.
        let (verb, action, id, tail) = match case {
            "compact" => ("compact", "ask", REF, "0a1b2c.txt"),
            "shell text" => ("compact", "ask", REF, "Ab3dEf"),
            "other shell" => ("compact", "ask", OTHER, "Ab3dEf"),
            "other text" => ("reboot", "ask", OTHER, "0a1b2c.txt"),
            "review" => ("reboot", "review", REF, "0a1b2c.txt"),
            _ => ("reboot", "ask", REF, "0a1b2c.txt"),
        };
        let file = format!("messages/{id}.ask.{tail}");
        for (name, size) in [("sess", 0), ("former", 99)] {
            std::fs::create_dir_all(s.0.join(name).join("messages"))?;
            let text = format!("AE-COMPACT-MEMO-BASELINE={size}\n");
            std::fs::write(s.0.join(name).join(&file), text)?;
        }
        std::os::unix::fs::symlink(&s.0, s.0.join("alias"))?;
        let ask = format!(
            "{{\"ts\":\"2026-08-29T00:00:00Z\",\"actor\":\"ae:{verb}:{actor}\",\"action\":\"{action}\",\"target\":\"cl:main\",\"ref\":\"{REF}\",\"actor_session\":\"{was}\",\"target_slot\":\"{slot}\",\"target_session\":\"{was}\",\"target_session_id\":\"{pin}\",\"target_launch_id\":\"tok-old\",\"body_file\":\"{}/{place}/{file}\"}}\n",
            s.0.display()
        );
        let ask = ask.replace("\"old\",\"target_launch_id\":\"tok-old\"", "\"\"");
        store::open(&dir).append_event(&ask.replace(",\"target_session_id\":\"\"", ""))?;
        store::open(&dir).append_event(&format!(
            "{{\"ts\":\"2026-08-29T00:01:00Z\",\"actor\":\"cl:main\",\"action\":\"reply\",\"target\":\"ae:{verb}:{actor}\",\"ref\":\"{REF}\",\"actor_slot\":\"main\",\"actor_session\":\"sess\",\"actor_session_id\":\"{UUID}\"}}\n"
        ))?;
        // The ledger must take the reply as the answer to this very ask, if it asked this main.
        let replied = status_of(&dir) == requests::Status::Replied;
        let asked = slot == "main" && (pin == UUID || place == "sess");
        assert_eq!(replied, asked, "setup: {case}");
        store::open(&dir).append_memo(b"2026-08-29T00:01:00Z\tcl:main\thandover\tnext\n")?;
        std::fs::write(dir.join("meta"), format!("session_id={own}\n"))?;
        if own == "gone" {
            std::fs::remove_file(dir.join("meta"))?;
        }
        let mut said = Vec::new();
        let code = wait_step(&dir, REF, 0, &mut said)?;
        Ok(format!("{code} {}", String::from_utf8_lossy(&said)))
    }

    /// The wait takes any ref, so the row it finds must prove that the ask is this session's own.
    #[test]
    fn a_reboot_retry_takes_only_an_ask_that_names_this_session() {
        const OTHER: &str = "22222222-2222-2222-2222-222222222222";
        let (done, refused) = ("0 reboot: handover complete", "1 reboot: cannot establish");
        let moved = "alias/former";
        let said = [
            ("own ask", moved, [UUID, UUID, UUID, "main"], done),
            ("foreign pin", moved, [UUID, OTHER, UUID, "main"], refused),
            ("no pin", moved, [UUID, "", UUID, "main"], refused),
            ("no own id", moved, [UUID, UUID, "", "main"], refused),
            ("foreign asker", moved, [OTHER, UUID, UUID, "main"], refused),
            ("to worker", moved, [UUID, UUID, UUID, "worker.0"], refused),
            ("in place", "sess", [OTHER, UUID, UUID, "main"], refused),
            ("compact", moved, [UUID, UUID, "gone", "main"], refused),
            ("shell text", "sess", [UUID, "old", UUID, "main"], done),
            ("other shell", "sess", [UUID, "old", UUID, "main"], refused),
            ("old ask", "sess", [UUID, "old", UUID, "main"], done),
            ("other text", "sess", [UUID, "old", UUID, "main"], refused),
            ("no meta", "sess", [UUID, "old", "gone", "main"], refused),
            ("no ids", "sess", ["", "old", "", "main"], refused),
            ("review", moved, [UUID, UUID, UUID, "main"], refused),
        ]
        .map(|(case, place, ids, want)| (case, want, judged(case, place, ids).expect("setup")));
        let right = |(_, want, text): &(&str, &str, String)| text.starts_with(*want);
        assert!(said.iter().all(right), "{said:#?}");
    }

    // ---- cancel_step (--digest-only withdrawal), pinned in the request VIEW ----

    #[test]
    fn cancel_withdraws_a_reboot_handover_and_pins_it_cancelled() {
        let s = Scratch::new("cancel-ok");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        seed_handover_as(&dir, 0, &format!("ae:reboot:{UUID}"));
        assert_eq!(status_of(&dir), requests::Status::Pending, "precondition");
        let mut err = Vec::new();
        assert_eq!(
            cancel_step(&dir, REF, &mut err).unwrap(),
            0,
            "{}",
            String::from_utf8_lossy(&err)
        );
        // The PIN: requests reads it as cancelled, not merely that a cancel byte was written.
        assert_eq!(status_of(&dir), requests::Status::Cancelled);
    }

    #[test]
    fn cancel_withdraws_a_legacy_compact_handover_and_keeps_its_actor_bytes() {
        let s = Scratch::new("cancel-legacy");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        seed_handover(&dir, 0);
        let mut err = Vec::new();
        assert_eq!(
            cancel_step(&dir, REF, &mut err).unwrap(),
            0,
            "{}",
            String::from_utf8_lossy(&err)
        );
        assert_eq!(status_of(&dir), requests::Status::Cancelled);
        // The cancel record preserves the OPENING actor bytes, never rewritten.
        let container = String::from_utf8_lossy(&store::open(&dir).container()).into_owned();
        let cancel = container
            .lines()
            .find(|line| line.contains("\"action\":\"cancel\""))
            .expect("a cancel record");
        assert!(
            cancel.contains(&format!("\"actor\":\"ae:compact:{UUID}\"")),
            "{cancel}"
        );
    }

    #[test]
    fn cancel_refuses_an_ae_seats_opener() {
        let s = Scratch::new("cancel-seats");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        seed_handover_as(&dir, 0, &format!("ae:seats:{UUID}"));
        let mut err = Vec::new();
        assert_eq!(cancel_step(&dir, REF, &mut err).unwrap(), EXIT_FAILED);
        assert!(String::from_utf8_lossy(&err).contains("not opened by reboot"));
        assert_eq!(status_of(&dir), requests::Status::Pending);
    }

    #[test]
    fn cancel_refuses_a_request_not_opened_by_reboot() {
        let s = Scratch::new("cancel-foreign");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        // A normal pane-to-pane ask, not a reserved handover actor.
        let ask = format!(
            "{{\"ts\":\"2026-08-29T00:00:00Z\",\"actor\":\"cl:lead\",\"action\":\"ask\",\"target\":\"cl:main\",\"ref\":\"{REF}\",\"actor_slot\":\"main\",\"actor_session\":\"sess\",\"target_slot\":\"worker.0\",\"target_session\":\"sess\"}}\n"
        );
        std::fs::write(dir.join("events.jsonl"), ask).unwrap();
        let mut err = Vec::new();
        assert_eq!(cancel_step(&dir, REF, &mut err).unwrap(), EXIT_FAILED);
        assert!(String::from_utf8_lossy(&err).contains("not opened by reboot"));
    }

    #[test]
    fn cancel_refuses_a_handover_opened_under_a_foreign_uuid() {
        let s = Scratch::new("cancel-foreign-uuid");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        for prefix in ["ae:reboot", "ae:compact"] {
            seed_handover_as(
                &dir,
                0,
                &format!("{prefix}:99999999-9999-9999-9999-999999999999"),
            );
            let mut err = Vec::new();
            assert_eq!(
                cancel_step(&dir, REF, &mut err).unwrap(),
                EXIT_FAILED,
                "{prefix}"
            );
            assert!(
                String::from_utf8_lossy(&err).contains("not opened by reboot"),
                "{prefix}"
            );
            assert_eq!(status_of(&dir), requests::Status::Pending);
        }
    }

    #[test]
    fn cancel_is_idempotent_once_withdrawn() {
        // The already-closed no-op: a second withdrawal finds the request no longer
        // Pending and writes nothing — no duplicate cancel event, still Cancelled.
        let s = Scratch::new("cancel-twice");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        seed_handover(&dir, 0);
        let mut err = Vec::new();
        assert_eq!(cancel_step(&dir, REF, &mut err).unwrap(), 0);
        assert_eq!(status_of(&dir), requests::Status::Cancelled);
        let before = store::open(&dir).container();
        let mut err2 = Vec::new();
        assert_eq!(cancel_step(&dir, REF, &mut err2).unwrap(), 0);
        let after = store::open(&dir).container();
        assert_eq!(before, after, "no second cancel event appended");
        assert_eq!(status_of(&dir), requests::Status::Cancelled);
    }

    #[test]
    fn cancel_refuses_an_unknown_ref() {
        let s = Scratch::new("cancel-unknown");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("events.jsonl"), "").unwrap();
        let mut err = Vec::new();
        assert_eq!(cancel_step(&dir, REF, &mut err).unwrap(), EXIT_FAILED);
        assert!(String::from_utf8_lossy(&err).contains("no such request"));
    }

    // ---- memo baseline + find-outstanding (the driver's state reads) ----

    #[test]
    fn memo_baseline_is_the_file_byte_size() {
        let s = Scratch::new("memo-baseline");
        let dir = handover_dir(&s);
        // No memo yet → 0.
        let mut out = Vec::new();
        memo_baseline_step(&dir, &mut out).unwrap();
        assert_eq!(out, b"0");
        // With content → its byte length, printed without a trailing newline.
        let body = "2026-08-29T00:00:00Z\tcl:main\thandover\thi\n";
        std::fs::write(dir.join("memo.tsv"), body).unwrap();
        let mut out2 = Vec::new();
        memo_baseline_step(&dir, &mut out2).unwrap();
        assert_eq!(out2, body.len().to_string().into_bytes());
    }

    #[test]
    fn find_outstanding_prints_a_pending_reboot_ref_only() {
        let s = Scratch::new("find-outstanding");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        // No events → nothing outstanding.
        std::fs::write(dir.join("events.jsonl"), "").unwrap();
        let mut out = Vec::new();
        find_outstanding_step(&dir, &mut out, &mut Vec::new()).unwrap();
        assert!(out.is_empty(), "no request → no ref");
        // A pending reboot handover → its ref.
        seed_handover_as(&dir, 0, &format!("ae:reboot:{UUID}"));
        let mut out2 = Vec::new();
        find_outstanding_step(&dir, &mut out2, &mut Vec::new()).unwrap();
        assert_eq!(out2, REF.as_bytes());
        // Once withdrawn it is no longer outstanding.
        let mut e = Vec::new();
        cancel_step(&dir, REF, &mut e).unwrap();
        let mut out3 = Vec::new();
        find_outstanding_step(&dir, &mut out3, &mut Vec::new()).unwrap();
        assert!(out3.is_empty(), "a cancelled request is not outstanding");
        // A pending LEGACY handover → its ref too, permanently.
        seed_handover(&dir, 0);
        let mut out4 = Vec::new();
        find_outstanding_step(&dir, &mut out4, &mut Vec::new()).unwrap();
        assert_eq!(out4, REF.as_bytes());
    }

    #[test]
    fn find_outstanding_ignores_a_non_reboot_pending_request() {
        let s = Scratch::new("find-foreign");
        let dir = handover_dir(&s);
        std::fs::write(dir.join("meta"), format!("session_id={UUID}\nmode=local\n")).unwrap();
        // A normal pane-to-pane ask is pending but NOT a reboot request.
        let ask = format!(
            "{{\"ts\":\"t\",\"actor\":\"cl:lead\",\"action\":\"ask\",\"target\":\"cl:main\",\"ref\":\"{REF}\",\"actor_slot\":\"main\",\"actor_session\":\"sess\"}}\n"
        );
        std::fs::write(dir.join("events.jsonl"), ask).unwrap();
        let mut out = Vec::new();
        find_outstanding_step(&dir, &mut out, &mut Vec::new()).unwrap();
        assert!(out.is_empty(), "only a handover-actor request counts");
    }

    #[test]
    fn a_reboot_keeps_a_seat_only_when_its_roster_starts_the_same_agent_in_the_same_slot() {
        let s = Scratch::new("keeps");
        let dir = session(
            &s,
            "",
            Some("[workspace]\nmain = lead\nworkers = colead, worker\n"),
        );
        let bytes = crate::meta::read_bytes(&dir).expect("meta");
        assert_eq!(reboot_keeps(&dir, &bytes, "main", "lead"), Some(false));
        assert_eq!(
            reboot_keeps(&dir, &bytes, "worker.0", "colead"),
            Some(false)
        );
        assert_eq!(
            reboot_keeps(&dir, &bytes, "worker.1", "worker"),
            Some(false)
        );
        for (slot, agent, why) in [
            ("main", "colead", "another main"),
            ("worker.1", "colead", "another worker in that slot"),
            ("worker.2", "worker", "a slot past the roster"),
            ("worker.x", "worker", "a slot without an index"),
            ("spawned.0", "worker", "a spawned slot"),
            ("main", "", "no agent"),
        ] {
            assert_eq!(reboot_keeps(&dir, &bytes, slot, agent), None, "{why}");
        }
        let git = String::from_utf8_lossy(&bytes).replace("mode=local", "mode=git");
        assert_eq!(
            reboot_keeps(&dir, git.as_bytes(), "main", "lead"),
            None,
            "git mode"
        );
        // The reboot's own gates: a session id it cannot use refuses it.
        let meta = dir.join("meta");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        std::fs::write(&meta, text.replace(UUID, "not-a-uuid")).expect("damaged id");
        assert_eq!(
            reboot_keeps(&dir, &bytes, "main", "lead"),
            None,
            "no session id"
        );
        std::fs::write(&meta, &text).expect("restored meta");
        // A purge config needs the history kept.
        let purge = session(
            &s,
            "",
            Some("[workspace]\nmain = lead\nworkers = colead\npurge_agent_history = true\n"),
        );
        let purge_bytes = crate::meta::read_bytes(&purge).expect("meta");
        assert_eq!(
            reboot_keeps(&purge, &purge_bytes, "main", "lead"),
            Some(true)
        );
        let bad = session(
            &s,
            "",
            Some("[workspace]\nmain = lead\nworkers = colead, colead\n"),
        );
        let bad = crate::meta::read_bytes(&bad).expect("meta");
        assert_eq!(
            reboot_keeps(&dir, &bad, "main", "lead"),
            None,
            "a roster a launch refuses"
        );
    }
}
