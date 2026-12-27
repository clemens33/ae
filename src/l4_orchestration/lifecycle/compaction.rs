//! `_compact`: the whole reboot operation, in order.
//!
//! Each STEP is its own core entry (`_compact-freeze`, `-revalidate`,
//! `-memo-baseline`, `-find-outstanding`, `-cancel`, `-wait`, `-archive`,
//! `-teardown`); this module owns the sequence and the two lock regions:
//!
//! * **(a) freeze** — one coherent, read-only observation of the source, which
//!   every later phase is held to. NOT taken under the lifecycle lock;
//!   revalidation is what protects identity, not the freeze.
//! * **(1) confirm** — on stderr. THE PROMPT IS NOT THE CONTRACT: stdout stays
//!   empty unless the boundary is actually crossed.
//! * **(b) handover** — under the lifecycle lock, so a replacement is never
//!   MESSAGED. The lock is RELEASED before the wait, which polls append-only
//!   records and needs none.
//! * **(c) the bounded wait** — a timeout leaves the request as it found it; a
//!   normal timeout is a resumable pause.
//! * **(d) revalidate, stop, archive, teardown** — under ONE lock. The
//!   recovery command is proven and printed BEFORE the teardown removes the
//!   source.
//! * **(e) the boundary** — the four stdout lines, then the exec plan for the
//!   relaunch.

use std::io::{self, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::compact;
use crate::inventory::ServerId;
use crate::meta::{self, ServerSelector};
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::time::Timestamp;
use crate::tracked;
use crate::transport;

use super::{kill_verified, live_id, lock, name_is_usable, server_of, sessions_dir};

/// The usage line.
const USAGE: &str =
    "Usage: _compact [-f] [--keep-history] [--digest-only] <session-name> [--exec-plan <path>]";

/// The default handover budget, in seconds.
const DEFAULT_HANDOVER_SECS: u64 = 300;

/// What the argv said.
struct Args {
    name: String,
    force: bool,
    keep_history: bool,
    digest_only: bool,
    /// Where to write the [`ExecPlan`] the caller relaunches from.
    exec_plan: Option<PathBuf>,
}

/// `_compact [-f] [--keep-history] [--digest-only] <name> [--exec-plan <path>]`.
///
/// The five phases and their two lock regions ARE the contract, so they stay
/// here, in order: each phase's work is one named step, and both lock
/// acquisitions and both revalidations stay in this body.
pub(crate) fn run(
    root: &Path,
    tail: &[String],
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let args = match parse(tail) {
        Ok(args) => args,
        Err(message) => {
            writeln!(err, "{message}")?;
            return Ok(EXIT_USAGE);
        }
    };
    let name = args.name.clone();
    if !name_is_usable(root, &name) {
        writeln!(err, "ae: '{name}' is not a usable session name.")?;
        return Ok(EXIT_FAILED);
    }
    // FIRST, before a mint, an event, a prompt or an archive read.
    if transport::observe_current_session(&ServerId::Ambient).as_deref() == Some(name.as_str()) {
        writeln!(
            err,
            "Error: cannot reboot the current session. Detach, then run: ae reboot {name}"
        )?;
        return Ok(EXIT_FAILED);
    }
    let dir = sessions_dir(root).join(&name);

    // ── phase (a): freeze ───────────────────────────────────────────────────
    let (tuple, frozen) = match freeze_tuple(&dir, args.keep_history, err)? {
        ControlFlow::Continue(frozen) => frozen,
        ControlFlow::Break(code) => return Ok(code),
    };
    // The server the SOURCE ran on, read HERE — while its meta is still on
    // disk.
    let child_server = recorded_server(&dir);
    report_frozen(&frozen, err)?;

    // ── phase (1): confirm ──────────────────────────────────────────────────
    if !args.force
        && let ControlFlow::Break(code) = confirm(&frozen, args.digest_only, err)?
    {
        return Ok(code);
    }

    // ── phase (b): the semantic handover ────────────────────────────────────
    // Under the lifecycle lock so a replacement is never MESSAGED.
    let reference;
    {
        let Ok(_guard) = lock(root, &frozen.name) else {
            return lock_busy(&frozen.name, err);
        };
        if compact::revalidate_step(&dir, &tuple, args.keep_history, "after confirmation", err)?
            != 0
        {
            return Ok(EXIT_FAILED);
        }
        reference = match handover(&dir, &frozen, args.digest_only, err)? {
            ControlFlow::Continue(reference) => reference,
            ControlFlow::Break(code) => return Ok(code),
        };
    }

    // ── phase (c): the bounded wait ─────────────────────────────────────────
    // On timeout the wait leaves the request as it found it — a normal timeout
    // is a resumable pause, not a withdrawal.
    if !args.digest_only && compact::wait_step(&dir, &reference, handover_secs(err)?, err)? != 0 {
        return Ok(EXIT_FAILED);
    }

    // ── phase (d): revalidate, stop, archive, teardown — under ONE lock ─────
    let plan_line;
    {
        let Ok(_guard) = lock(root, &frozen.name) else {
            return lock_busy(&frozen.name, err);
        };
        if compact::revalidate_step(
            &dir,
            &tuple,
            args.keep_history,
            "after the handover wait",
            err,
        )? != 0
        {
            return Ok(EXIT_FAILED);
        }
        plan_line = match stop_archive_teardown(&dir, &tuple, &frozen, args.keep_history, err)? {
            ControlFlow::Continue(plan_line) => plan_line,
            ControlFlow::Break(code) => return Ok(code),
        };
    }

    // ── phase (e): the boundary ─────────────────────────────────────────────
    boundary(root, &args, &frozen, &plan_line, &child_server, out, err)
}

/// Phase (a): the core resolves and freezes the authorization tuple, or
/// refuses a session it cannot classify. CLEAN CUT.
fn freeze_tuple(
    dir: &Path,
    keep_history: bool,
    err: &mut impl Write,
) -> io::Result<ControlFlow<u8, (String, Frozen)>> {
    let mut tuple = Vec::new();
    if compact::freeze(dir, keep_history, &mut tuple, err)? != 0 {
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    let tuple = String::from_utf8_lossy(&tuple).trim_end().to_owned();
    let Some(frozen) = Frozen::parse(&tuple) else {
        writeln!(
            err,
            "reboot: internal error — the frozen tuple did not parse (expected ten fields)."
        )?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    };
    Ok(ControlFlow::Continue((tuple, frozen)))
}

/// The frozen facts. STDERR: reboot's STDOUT is a contract — the four
/// boundary lines, in order, and nothing else.
fn report_frozen(frozen: &Frozen, err: &mut impl Write) -> io::Result<()> {
    writeln!(
        err,
        "reboot: {} ({}) resolved and frozen.",
        frozen.name, frozen.mode
    )?;
    writeln!(err, "session: {}", frozen.name)?;
    writeln!(err, "uuid: {} ({})", frozen.uuid, frozen.uuid_origin)?;
    writeln!(err, "mode: {}", frozen.mode)?;
    writeln!(err, "origin: {}", frozen.origin)?;
    writeln!(
        err,
        "config: {}",
        if frozen.config.is_empty() {
            "-"
        } else {
            &frozen.config
        }
    )?;
    writeln!(
        err,
        "conversation files: {}",
        if frozen.purge { "DELETED" } else { "kept" }
    )?;
    writeln!(err, "archive: {}", frozen.archive)
}

/// Phase (1): the prompt on stderr and one line of stdin.
fn confirm(
    frozen: &Frozen,
    digest_only: bool,
    err: &mut impl Write,
) -> io::Result<ControlFlow<u8>> {
    confirm_body(frozen, digest_only, err)?;
    write!(err, "Continue? [y/N] ")?;
    err.flush()?;
    match answer(read_reply().as_deref()) {
        Answer::Go => Ok(ControlFlow::Continue(())),
        Answer::Declined => {
            writeln!(err, "Aborted.")?;
            Ok(ControlFlow::Break(0))
        }
        // EOF IS NOT CONSENT — AND NOT A CRASH.
        Answer::NoInput => {
            writeln!(
                err,
                "Error: could not obtain confirmation — no input on stdin."
            )?;
            writeln!(
                err,
                "  Nothing was stopped, archived or changed. Run it from a terminal, or"
            )?;
            writeln!(err, "  pass -f if you mean to proceed without being asked.")?;
            Ok(ControlFlow::Break(EXIT_FAILED))
        }
    }
}

/// The refusal when the lifecycle lock is held elsewhere, at either region.
fn lock_busy(name: &str, err: &mut impl Write) -> io::Result<u8> {
    writeln!(
        err,
        "Error: another lifecycle operation is in progress for '{name}' — retry shortly. Nothing was changed."
    )?;
    Ok(EXIT_FAILED)
}

/// Phase (b), under the caller's lock: withdraw, request or reuse — the
/// reference the wait polls.
fn handover(
    dir: &Path,
    frozen: &Frozen,
    digest_only: bool,
    err: &mut impl Write,
) -> io::Result<ControlFlow<u8, String>> {
    // A retry reuses an outstanding request (and, through its stored body,
    // its baseline) rather than delivering a duplicate. Every route from here
    // may append, so the answer needs a whole journal.
    let Ok(mut pending) = outstanding(dir) else {
        writeln!(
            err,
            "Error: {} — refusing to send, reuse or withdraw a handover. Retry once the line is complete.",
            compact::UNPROVEN
        )?;
        writeln!(
            err,
            "  Nothing was stopped and nothing was archived; the session is untouched."
        )?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    };
    match handover_route(digest_only, !pending.is_empty()) {
        // The ONLY degradation, and it is explicit.
        Handover::Skip { withdraw } => {
            if withdraw {
                if compact::cancel_step(dir, &pending, err)? != 0 {
                    return Ok(ControlFlow::Break(EXIT_FAILED));
                }
                writeln!(err, "reboot: withdrew {pending} (--digest-only).")?;
                pending.clear();
            }
            writeln!(
                err,
                "reboot: semantic handover skipped (--digest-only); the digest is the handover."
            )?;
        }
        Handover::Request => return request_handover(dir, frozen, err),
        Handover::Reuse => {
            writeln!(
                err,
                "reboot: reusing the outstanding handover request {pending}."
            )?;
        }
    }
    Ok(ControlFlow::Continue(pending))
}

/// Deliver the handover request to the main agent and prove it was recorded.
fn request_handover(
    dir: &Path,
    frozen: &Frozen,
    err: &mut impl Write,
) -> io::Result<ControlFlow<u8, String>> {
    let mut baseline = Vec::new();
    let baseline = if compact::memo_baseline_step(dir, &mut baseline)? == 0 {
        String::from_utf8_lossy(&baseline).trim().to_owned()
    } else {
        "0".to_owned()
    };
    let body = request_text(dir, &baseline);
    let sender = tracked::Sender {
        display: format!("ae:reboot:{}", frozen.uuid),
        slot: String::new(),
        session: String::new(),
    };
    let mut delivered = Vec::new();
    let code = tracked::run(
        tracked::Kind::Ask,
        dir,
        &[frozen.main_ref.clone(), body],
        Some(&sender),
        &frozen.name,
        Timestamp::now(),
        entropy(),
        std::time::Duration::from_millis(0),
        &mut delivered,
        err,
    )?;
    if code != 0 {
        writeln!(
            err,
            "Error: could not deliver the handover request to '{}'.",
            frozen.main_ref
        )?;
        writeln!(
            err,
            "  Nothing was stopped and nothing was archived; the session is untouched."
        )?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    // The read-back of what was just delivered: its record is evidence
    // whatever follows it, and nothing is appended on it.
    let ledger = crate::store::open(dir).complete_records();
    let pending = ref_text(compact::pending_handover(dir, &ledger));
    if pending.is_empty() {
        writeln!(
            err,
            "Error: the handover request was delivered but not recorded — refusing to wait on a request ae cannot see."
        )?;
        return Ok(ControlFlow::Break(EXIT_FAILED));
    }
    writeln!(
        err,
        "reboot: handover requested as {pending}; waiting for the reply AND a new handover memo."
    )?;
    Ok(ControlFlow::Continue(pending))
}

/// Phase (d) after its revalidation, under the caller's lock: stop, archive,
/// show the recovery point, tear down — the plan line teardown printed.
fn stop_archive_teardown(
    dir: &Path,
    tuple: &str,
    frozen: &Frozen,
    keep_history: bool,
    err: &mut impl Write,
) -> io::Result<ControlFlow<u8, String>> {
    // STOP on the recorded server, by EXACT id.
    let bytes = meta::read_bytes(dir).unwrap_or_default();
    if let ServerSelector::Positive(selector) = server_of(&bytes) {
        let server = ServerId::Selected(selector);
        if let Some(id) = live_id(&server, &frozen.name)
            && !kill_verified(
                &server,
                &frozen.name,
                &format!("ae reboot {}", frozen.name),
                &id,
                err,
            )?
        {
            return Ok(ControlFlow::Break(EXIT_FAILED));
        }
    }
    // ARCHIVE: revalidate + PROVE stopped + publish + print the recovery
    // command.
    let archived_at = Timestamp::now().to_string();
    let mut recovery = Vec::new();
    let code = compact::archive_step(
        dir,
        tuple,
        keep_history,
        &archived_at,
        "not-managed",
        "-",
        "-",
        "",
        &mut recovery,
        err,
    )?;
    if code != 0 {
        return Ok(ControlFlow::Break(code));
    }
    // The recovery point is durable and proven — SHOW it before anything is
    // torn down.
    err.write_all(&recovery)?;
    // TEARDOWN: revalidate + PROVE stopped + re-preflight the archive +
    // remove the live session + print the exec plan.
    let mut plan = Vec::new();
    let code = compact::teardown_step(dir, tuple, keep_history, &mut plan, err)?;
    if code != 0 {
        return Ok(ControlFlow::Break(code));
    }
    Ok(ControlFlow::Continue(
        String::from_utf8_lossy(&plan).trim_end().to_owned(),
    ))
}

/// Phase (e). THE ARCHIVE IS PUBLISHED AND THE SOURCE IS GONE: prove it
/// inheritable, publish the exec plan, print the contract, relaunch.
fn boundary(
    root: &Path,
    args: &Args,
    frozen: &Frozen,
    plan_line: &str,
    child_server: &(String, String),
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (plan_name, plan_uuid) = plan_line
        .split_once('\u{1f}')
        .unwrap_or((frozen.name.as_str(), frozen.uuid.as_str()));
    let archive_root = root.join("archive");
    let mut proof = Vec::new();
    if crate::archive::from::run(&archive_root, &frozen.uuid, &mut proof, err)? != 0 {
        writeln!(
            err,
            "Error: the archive {} was published but does not validate for inheritance.",
            frozen.uuid
        )?;
        writeln!(
            err,
            "  The archive is intact and the source session is gone; start the fresh session by hand:"
        )?;
        writeln!(err, "      {}", recovery_command(frozen))?;
        return Ok(EXIT_FAILED);
    }
    let proof = String::from_utf8_lossy(&proof).trim_end().to_owned();
    let recovery = recovery_command(frozen);

    // The exec plan the relaunch is driven from.
    if let Some(path) = args.exec_plan.as_ref() {
        let record = [
            plan_name,
            plan_uuid,
            frozen.origin.as_str(),
            frozen.config.as_str(),
            proof.as_str(),
            frozen.roster.as_str(),
        ]
        .join("\u{1f}");
        if let Err(why) = write_plan(path, &record) {
            writeln!(
                err,
                "Error: the archive is published and the source session is gone, but the exec plan could not be written to {}: {why}",
                path.display()
            )?;
            writeln!(err, "  Start the fresh session by hand:")?;
            writeln!(err, "      {recovery}")?;
            return Ok(EXIT_FAILED);
        }
    }

    // The four stdout contract lines, in order, and nothing else.
    epipe_ok(writeln!(out, "Archived {}", frozen.uuid))?;
    epipe_ok(writeln!(out, "Archive: {}", frozen.archive))?;
    epipe_ok(writeln!(out, "Digest: {}/digest.md", frozen.archive))?;
    epipe_ok(writeln!(out, "Recovery: {recovery}"))?;
    // The recovery information ALSO goes to stderr, so a broken stdout cannot
    // destroy the only route back.
    epipe_ok(writeln!(err, "Recovery: {recovery}"))?;
    writeln!(
        err,
        "kept agent conversation files (claude/codex/agy token history; purge: ae end --purge-history)"
    )?;
    writeln!(
        err,
        "Starting fresh session {plan_name} from archive {plan_uuid}..."
    )?;
    // THE RELAUNCH, in this process.
    if args.exec_plan.is_some() {
        return Ok(0);
    }
    let child = crate::session_launch::Relaunch {
        home: root,
        name: plan_name,
        mode: &frozen.mode,
        origin: &frozen.origin,
        config: &frozen.config,
        uuid: plan_uuid,
        proof: &proof,
        roster: &frozen.roster,
        server_kind: &child_server.0,
        server_value: &child_server.1,
    };
    // A child that will not start is NOT a failed reboot: the archive is
    // published and proven, and the recovery command above is the route back.
    let mut sink = Vec::new();
    if !matches!(
        crate::session_launch::relaunch(&child, &mut sink, err),
        Ok(0)
    ) {
        writeln!(
            err,
            "ae: the fresh session did not start. The archive is intact — start it by hand:"
        )?;
        writeln!(err, "      {recovery}")?;
    }
    err.write_all(&sink)?;
    Ok(0)
}

/// The tmux server a session's meta records, as the launch entry's two flags
/// spell it.
fn recorded_server(dir: &Path) -> (String, String) {
    let bytes = meta::read_bytes(dir).unwrap_or_default();
    match server_of(&bytes) {
        ServerSelector::Positive(crate::meta::Selector::Socket(path)) => {
            ("socket".to_owned(), path.display().to_string())
        }
        ServerSelector::Positive(crate::meta::Selector::Name(name)) => ("name".to_owned(), name),
        ServerSelector::Missing | ServerSelector::Ambiguous => (String::new(), String::new()),
    }
}

/// The argv echo budget for the tripwire and unknown-flag lines.
const FLAG_CELLS: usize = 64;

/// Every flag spelling the destructive parser accepts, in one place. `parse`
/// dispatches accepted spellings through this list, the tripwire reads it,
/// and the battery below reads it — a spelling added to or dropped from the
/// parser moves all three, and a const entry with no parse arm errors loudly.
const ACCEPTED_FLAGS: &[&str] = &[
    "-f",
    "--force",
    "--keep-history",
    "--digest-only",
    "--exec-plan",
];

/// `ae compact ...` — the R9 tripwire over the destructive parser's
/// ACCEPTED set, answered BEFORE any state is read, so it fires without a
/// state root.
///
/// The first dash-led token decides, in argv order: on [`ACCEPTED_FLAGS`] it
/// trips, otherwise it errors — the tripwire list IS the parser's list, never
/// a copy. A bare `ae compact [name]` answers `None`: the caller falls through
/// to the stateful verb.
pub(crate) fn compact_tripwire(tail: &[String], err: &mut impl Write) -> io::Result<Option<u8>> {
    for arg in tail {
        if !arg.starts_with('-') {
            continue;
        }
        let shown = crate::event_text::display_cell(arg, FLAG_CELLS);
        if ACCEPTED_FLAGS.contains(&arg.as_str()) {
            writeln!(
                err,
                "ae: '{shown}' belongs to the destructive verb, which is now 'ae reboot'. Run: ae reboot {shown} [name]"
            )?;
        } else {
            writeln!(err, "Error: unknown flag '{shown}'.")?;
        }
        return Ok(Some(EXIT_USAGE));
    }
    Ok(None)
}

fn parse(tail: &[String]) -> Result<Args, String> {
    let mut args = Args {
        name: String::new(),
        force: false,
        keep_history: false,
        digest_only: false,
        exec_plan: None,
    };
    let mut rest = tail;
    while let [arg, tail @ ..] = rest {
        rest = tail;
        let word = arg.as_str();
        if ACCEPTED_FLAGS.contains(&word) {
            match word {
                "-f" | "--force" => args.force = true,
                "--keep-history" => args.keep_history = true,
                "--digest-only" => args.digest_only = true,
                "--exec-plan" => match rest {
                    [path, tail @ ..] => {
                        args.exec_plan = Some(PathBuf::from(path));
                        rest = tail;
                    }
                    [] => return Err("Error: --exec-plan needs a path.".to_owned()),
                },
                other => {
                    return Err(format!(
                        "Error: internal error — accepted flag '{other}' is not implemented."
                    ));
                }
            }
            continue;
        }
        match word {
            "--purge-history" => {
                return Err(
                    "Error: --purge-history contradicts reboot, which exists to keep the archive.\n  To end a session and delete its archive: ae end --purge-history <name>"
                        .to_owned(),
                );
            }
            "--assume-stopped" => {
                return Err(
                    "Error: --assume-stopped is an 'ae end' acknowledgement; reboot stops the session itself."
                        .to_owned(),
                );
            }
            flag if flag.starts_with("--from") => {
                return Err(
                    "Error: --from is not a reboot flag — reboot inherits from the archive it just wrote."
                        .to_owned(),
                );
            }
            flag @ ("--local" | "--copy" | "--worktree") => {
                return Err(format!(
                    "Error: '{flag}' is not a reboot flag — the fresh session keeps the mode the archived one had."
                ));
            }
            "all" => {
                return Err(
                    "Error: reboot takes one session name; 'all' has no meaning for it.".to_owned(),
                );
            }
            "use" => {
                return Err(
                    "Error: 'use' is not a reboot argument — the fresh session starts the roster your config names now."
                        .to_owned(),
                );
            }
            flag if flag.starts_with('-') => {
                return Err(format!("Error: unknown flag '{flag}'.\n{USAGE}"));
            }
            name if args.name.is_empty() => name.clone_into(&mut args.name),
            extra => {
                return Err(format!(
                    "Error: unexpected extra argument '{extra}' — reboot takes one session name."
                ));
            }
        }
    }
    if args.name.is_empty() {
        return Err(USAGE.to_owned());
    }
    Ok(args)
}

/// The fields of the frozen tuple this ORCHESTRATION reads.
struct Frozen {
    name: String,
    uuid: String,
    uuid_origin: String,
    mode: String,
    origin: String,
    config: String,
    purge: bool,
    archive: String,
    main_ref: String,
    /// `main=<alias> workers=<a,b|->` — the roster the fresh session was
    /// PROMISED to start, as shown at the prompt.
    roster: String,
}

impl Frozen {
    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.split('\u{1f}').collect();
        let [
            name,
            uuid,
            uuid_origin,
            mode,
            origin,
            config,
            purge,
            archive,
            main_ref,
            roster,
        ] = fields.as_slice()
        else {
            return None;
        };
        Some(Self {
            name: (*name).to_owned(),
            uuid: (*uuid).to_owned(),
            uuid_origin: (*uuid_origin).to_owned(),
            mode: (*mode).to_owned(),
            origin: (*origin).to_owned(),
            config: (*config).to_owned(),
            purge: *purge == "true",
            archive: (*archive).to_owned(),
            main_ref: (*main_ref).to_owned(),
            roster: (*roster).to_owned(),
        })
    }
}

/// The confirmation body, on stderr.
fn confirm_body(frozen: &Frozen, digest_only: bool, err: &mut impl Write) -> io::Result<()> {
    writeln!(err, "Reboot session '{}'?", frozen.name)?;
    writeln!(
        err,
        "  - Session id: {} ({}), mode: {}",
        frozen.uuid, frozen.uuid_origin, frozen.mode
    )?;
    writeln!(err, "  - Origin:     {}", frozen.origin)?;
    writeln!(
        err,
        "  - ARCHIVES its memory to {}/, then ENDS it.",
        frozen.archive
    )?;
    writeln!(
        err,
        "  - Then starts a FRESH session '{}' that inherits that archive's digest.",
        frozen.name
    )?;
    writeln!(
        err,
        "  - The fresh session starts the roster your config names now: {}",
        frozen.roster
    )?;
    writeln!(
        err,
        "  - NOT carried over: provider conversations, panes, spawned agents, launch scratch."
    )?;
    writeln!(
        err,
        "  - KEPT: the archive, and the claude/codex/agy conversation files on disk."
    )?;
    if digest_only {
        writeln!(
            err,
            "  - No handover will be requested (--digest-only); the digest is the handover."
        )?;
    } else {
        writeln!(
            err,
            "  - Your main agent will be asked to hand over first, and must reply AND write a handover memo."
        )?;
    }
    Ok(())
}

/// The single command a human can paste to redo the relaunch by hand.
fn recovery_command(frozen: &Frozen) -> String {
    let mode_flag = match frozen.mode.as_str() {
        "git" => "--worktree",
        "full" => "--copy",
        _ => "--local",
    };
    format!(
        "cd {} && ae {mode_flag} {} --from {}",
        shell_quote(&frozen.origin),
        shell_quote(&frozen.name),
        frozen.uuid
    )
}

/// Single-quote a word for a shell.
fn shell_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The ref of the still-pending handover request this session's reboot actor
/// opened, or empty ([`compact::outstanding_request`]).
fn outstanding(dir: &Path) -> Result<String, compact::Unproven> {
    compact::outstanding_request(dir).map(ref_text)
}

/// A found request ref as text, empty when none was found.
fn ref_text(found: Option<Vec<u8>>) -> String {
    found.map_or_else(String::new, |id| {
        String::from_utf8_lossy(&id).trim().to_owned()
    })
}

/// The handover budget — `AE_COMPACT_HANDOVER_SECS` when it is a positive
/// number of seconds, else the default 300.
fn handover_secs(err: &mut impl Write) -> io::Result<u64> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the frozen AE_COMPACT_HANDOVER_SECS knob — see clippy.toml"
    )]
    let raw = std::env::var_os("AE_COMPACT_HANDOVER_SECS");
    let Some(raw) = raw.filter(|value| !value.is_empty()) else {
        return Ok(DEFAULT_HANDOVER_SECS);
    };
    let text = raw.to_string_lossy().into_owned();
    match text.parse::<u64>() {
        Ok(secs) if secs > 0 => Ok(secs),
        _ => {
            writeln!(
                err,
                "note: AE_COMPACT_HANDOVER_SECS='{text}' is not a positive number of seconds — using {DEFAULT_HANDOVER_SECS}."
            )?;
            Ok(DEFAULT_HANDOVER_SECS)
        }
    }
}

/// The handover request body.
fn request_text(dir: &Path, baseline: &str) -> String {
    format!(
        "REBOOT HANDOVER — this session is about to be archived and restarted fresh from its\n\
         digest. You are its main agent; what you write now is what the next session begins with.\n\
         \n\
         1. Stop accepting new work.\n\
         2. Quiesce your configured workers and consume their results.\n\
         3. Persist the load-bearing continuation with:\n\
         \x20      {}/memo add --topic handover \"<what the next session must know>\"\n\
         \x20  Write what cannot be re-derived from the code: decisions and their reasons, what was\n\
         \x20  ruled out, what is in flight, what will bite. Not a summary of the diff.\n\
         4. Retire every agent you spawned. reboot refuses while any spawned slot remains, and it\n\
         \x20  will not retire them for you.\n\
         5. Reply with the exact command in this message.\n\
         6. Do no further work after replying.\n\
         \n\
         AE-COMPACT-MEMO-BASELINE={baseline}\n",
        dir.display(),
    )
}

/// Publish the exec plan — temp, then rename, so a caller can never read a
/// half-written plan and relaunch from it.
fn write_plan(path: &Path, record: &str) -> io::Result<()> {
    let temp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&temp, format!("{record}\n"))?;
    std::fs::rename(&temp, path)
}

/// Randomness for the tracked request's id.
fn entropy() -> u64 {
    use std::hash::{BuildHasher as _, RandomState};
    RandomState::new().hash_one(std::process::id())
}

/// What the confirmation line said.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// A line that starts with `y` or `Y`: proceed.
    Go,
    /// Any other line, an empty one included: a typed decline.
    Declined,
    /// No line at all: end of input is not an answer.
    NoInput,
}

/// Classify the line [`read_reply`] read, already trimmed at its start.
fn answer(reply: Option<&str>) -> Answer {
    match reply {
        Some(reply) if reply.starts_with('y') || reply.starts_with('Y') => Answer::Go,
        Some(_) => Answer::Declined,
        None => Answer::NoInput,
    }
}

/// How phase (b) hands over, from the flag and whether a request is open.
#[derive(Debug, PartialEq, Eq)]
enum Handover {
    /// `--digest-only`: no request; withdraw the open one first, if any.
    Skip { withdraw: bool },
    /// Nothing open: deliver a new request.
    Request,
    /// A retry: wait on the request already open, never a duplicate.
    Reuse,
}

fn handover_route(digest_only: bool, outstanding: bool) -> Handover {
    if digest_only {
        Handover::Skip {
            withdraw: outstanding,
        }
    } else if outstanding {
        Handover::Reuse
    } else {
        Handover::Request
    }
}

/// Read the confirmation.
fn read_reply() -> Option<String> {
    let mut buffer = String::new();
    // A LINE, not to EOF: a human at a terminal answers and presses Enter, and
    // reading to EOF there would block forever waiting for a ^D they were never
    // asked for.
    match std::io::stdin().read_line(&mut buffer) {
        Ok(read) if read > 0 => Some(buffer.trim_start().to_owned()),
        _ => None,
    }
}

/// A write to a stream the reader already closed is not a failure of the
/// operation: the contract lines are a courtesy to a reader who is gone.
fn epipe_ok(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(why) if why.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::{Frozen, recovery_command, shell_quote};

    fn tuple() -> String {
        [
            "proj",
            "11111111-2222-3333-4444-555555555555",
            "session",
            "local",
            "/o",
            "/c",
            "false",
            "/a/archive/11111111-2222-3333-4444-555555555555",
            "lead",
            "main=cl workers=-",
        ]
        .join("\u{1f}")
    }

    #[test]
    fn the_frozen_tuple_round_trips_all_ten_fields() {
        let frozen = Frozen::parse(&tuple()).expect("ten fields parse");
        assert_eq!(frozen.name, "proj");
        assert_eq!(frozen.mode, "local");
        assert_eq!(frozen.main_ref, "lead");
        assert_eq!(frozen.roster, "main=cl workers=-");
        assert!(!frozen.purge);
        assert!(Frozen::parse("too\u{1f}few").is_none());
    }

    #[test]
    fn the_recovery_command_names_the_mode_and_the_archive() {
        let frozen = Frozen::parse(&tuple()).expect("ten fields parse");
        assert_eq!(
            recovery_command(&frozen),
            "cd '/o' && ae --local 'proj' --from 11111111-2222-3333-4444-555555555555"
        );
    }

    /// commands.md §ae reboot: a typed `n` is an answer, end of input is not,
    /// and the prompt's `[y/N]` makes an empty line the default no.
    #[test]
    fn only_a_y_line_proceeds_and_end_of_input_is_not_an_answer() {
        use super::{Answer, answer};
        for go in ["y", "Y", "yes\n", "YES\n"] {
            assert_eq!(answer(Some(go)), Answer::Go, "{go:?}");
        }
        for no in ["n\n", "N", "", "\n", "not yes\n", "ok"] {
            assert_eq!(answer(Some(no)), Answer::Declined, "{no:?}");
        }
        assert_eq!(answer(None), Answer::NoInput);
    }

    /// commands.md §ae reboot: `--digest-only` skips the handover explicitly,
    /// and re-running after a timeout keeps waiting on the same request rather
    /// than sending a second.
    #[test]
    fn digest_only_never_requests_and_a_retry_reuses_the_open_request() {
        use super::{Handover, handover_route};
        assert_eq!(
            handover_route(true, true),
            Handover::Skip { withdraw: true }
        );
        assert_eq!(
            handover_route(true, false),
            Handover::Skip { withdraw: false }
        );
        assert_eq!(handover_route(false, true), Handover::Reuse);
        assert_eq!(handover_route(false, false), Handover::Request);
    }

    /// An unfinished journal line may open or settle a handover request, and
    /// every route of this step may append, so nothing is sent, reused or
    /// withdrawn on it — also behind a recorded request. A whole journal goes
    /// on.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the fixture builds and inspects a real journal"
    )]
    fn an_unterminated_journal_holds_every_handover_route() {
        let dir = std::env::temp_dir().join(format!("ae-compaction-torn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let frozen = Frozen::parse(&tuple()).expect("ten fields parse");
        let meta = format!("session_id={}\nmode=local\n", frozen.uuid);
        std::fs::write(dir.join("meta"), meta).expect("meta");
        let events = dir.join("events.jsonl");
        let step = |journal: &str, digest_only: bool| {
            std::fs::write(&events, journal).expect("journal");
            let mut err = Vec::new();
            let step = super::handover(&dir, &frozen, digest_only, &mut err).expect("answers");
            let kept = std::fs::read(&events).expect("journal");
            assert_eq!(kept, journal.as_bytes(), "nothing is appended");
            (step, String::from_utf8_lossy(&err).into_owned())
        };
        let id = "ae-20260829T000000Z-abcd1234";
        let ask = format!(
            "{{\"ts\":\"2026-08-29T00:00:00Z\",\"actor\":\"ae:reboot:{}\",\"action\":\"ask\",\
             \"target\":\"lead\",\"ref\":\"{id}\",\"actor_session\":\"proj\",\
             \"target_slot\":\"main\",\"target_session\":\"proj\"}}\n",
            frozen.uuid
        );
        for recorded in ["", ask.as_str()] {
            for digest_only in [true, false] {
                let journal = format!("{recorded}{{\"ts\":");
                let (held, said) = step(&journal, digest_only);
                assert_eq!(
                    held,
                    std::ops::ControlFlow::Break(crate::state::EXIT_FAILED),
                    "{digest_only} {journal}: {said}"
                );
                assert!(
                    said.contains("cannot prove which handover request is outstanding"),
                    "{digest_only} {journal}: {said}"
                );
            }
        }
        let (skipped, said) = step("", true);
        assert_eq!(
            skipped,
            std::ops::ControlFlow::Continue(String::new()),
            "a whole journal proves none: {said}"
        );
        let (reused, said) = step(&ask, false);
        assert_eq!(
            reused,
            std::ops::ControlFlow::Continue(id.to_owned()),
            "a whole journal names the request: {said}"
        );
        std::fs::remove_dir_all(&dir).expect("remove scratch");
    }

    #[test]
    fn a_quote_in_a_word_cannot_end_the_quoting() {
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    }

    /// The R9 tripwire list IS the parser's accepted set: the battery reads
    /// the parser-owned [`super::ACCEPTED_FLAGS`], every entry trips with the
    /// exact text, and every entry parses `Ok` — so a spelling added to the
    /// const without a parse arm fails here, and one dropped from it fails
    /// the black-box battery (which enumerates the five spellings literally).
    #[test]
    fn the_tripwire_trips_exactly_the_parser_accepted_set() {
        for flag in super::ACCEPTED_FLAGS {
            let tail: Vec<String> = if *flag == "--exec-plan" {
                vec![flag.to_string(), "p".to_owned(), "n".to_owned()]
            } else {
                vec![flag.to_string(), "n".to_owned()]
            };
            assert!(super::parse(&tail).is_ok(), "{flag} parses");
            let mut err = Vec::new();
            let code =
                super::compact_tripwire(&[flag.to_string(), "sess".to_owned()], &mut err).unwrap();
            assert_eq!(code, Some(crate::state::EXIT_USAGE), "{flag}");
            assert_eq!(
                String::from_utf8_lossy(&err),
                format!(
                    "ae: '{flag}' belongs to the destructive verb, which is now 'ae reboot'. Run: ae reboot {flag} [name]\n"
                )
            );
        }
        // Named-but-refused and unknown spellings get the generic error.
        for flag in [
            "--purge-history",
            "--assume-stopped",
            "--from",
            "--local",
            "--copy",
            "--worktree",
            "--bogus",
        ] {
            assert!(!super::ACCEPTED_FLAGS.contains(&flag), "{flag} errors");
            let mut err = Vec::new();
            let code = super::compact_tripwire(&[flag.to_owned()], &mut err).unwrap();
            assert_eq!(code, Some(crate::state::EXIT_USAGE), "{flag}");
            assert_eq!(
                String::from_utf8_lossy(&err),
                format!("Error: unknown flag '{flag}'.\n")
            );
        }
    }

    #[test]
    fn bare_compact_falls_through_to_the_stateful_verb() {
        // No dash-led token: no answer, no output — the caller runs the verb.
        for tail in [vec![], vec!["sess".to_owned()]] {
            let mut err = Vec::new();
            let code = super::compact_tripwire(&tail, &mut err).unwrap();
            assert_eq!(code, None);
            assert!(err.is_empty());
        }
        // The first dash-led token decides, in argv order, wherever it sits.
        let mut err = Vec::new();
        let code =
            super::compact_tripwire(&["sess".to_owned(), "--force".to_owned()], &mut err).unwrap();
        assert_eq!(code, Some(crate::state::EXIT_USAGE));
        assert!(String::from_utf8_lossy(&err).starts_with("ae: '--force' belongs"));
        // A control-byte flag is projected, never echoed raw.
        let mut err = Vec::new();
        super::compact_tripwire(&["--bogus\u{1b}[31m".to_owned()], &mut err).unwrap();
        let msg = String::from_utf8_lossy(&err).into_owned();
        assert!(!msg.contains('\u{1b}'), "{msg:?}");
        assert!(msg.starts_with("Error: unknown flag '--bogus?"), "{msg:?}");
    }
}
