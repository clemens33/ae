//! `ae <name> --solo` on a recorded lead pair: the one owner-run action that
//! drops the colead.
//!
//! Two stages, because a prompt must never be held under the lifecycle lock.
//! [`prepare`] runs BEFORE the lock: it proves the roster may lose its colead,
//! classifies the caller, reads what the colead owes and how idle it is, asks
//! whoever has to be asked, and arms one drop. [`execute`] runs UNDER the lock:
//! it re-proves the incarnation it was armed with (a replaced colead is never
//! dropped), takes the pane, and removes the rows in the fenced hold the
//! retire machinery already uses. A session whose record has no fixed worker
//! is no business of either: it takes the ordinary `--solo` launch.
//!
//! The rules, each with the stage that keeps it:
//!
//! - inside an ae session (a complete `TMUX` and `TMUX_PANE`), the drop ALWAYS
//!   asks the attached human through the tmux client, `-y` or not, and the
//!   process that asked exits at once; the human's `y` runs the continuation,
//!   which reads as the owner's own terminal ([`prepare`]);
//! - a caller with any of `TMUX`, `TMUX_PANE` or `AE_SESSION` but not a
//!   complete readable pair refuses before anything changes ([`asker`]);
//! - outside every ae session a colead with a positive idle proof drops
//!   without a prompt, even from a non-tty; any other colead needs the
//!   terminal confirmation or `-y` ([`prepare`]);
//! - a colead that owes tracked replies needs the interactive terminal prompt
//!   that lists them, and `-y` never covers it ([`prepare`]);
//! - the removal is fenced on the incarnation proven before the prompt, so a
//!   colead replaced while the human decided is left alone ([`execute`]).

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;

use super::{
    OwedReply, ProvenSeat, RemovalRefusal, RetireOptions, RetireRecord, copy_retirement_closures,
    drop_launch_artifacts, facts, record_local_retirement, retire_ledger, retire_line,
    retire_owed_guard,
};
use crate::events::{RoutingMember, SessionKey};
use crate::lifecycle::ClientPrompt;
use crate::meta;
use crate::state::EXIT_FAILED;
use crate::time::Timestamp;
use crate::transport;
use crate::watchdog_glue;

/// The reason the retire record and every closed request carry.
const REASON: &str = "colead dropped";

/// The slot the colead of a lead pair runs in.
const SLOT: &str = "worker.0";

/// The closing line of every refusal that changed nothing.
const NOTHING: &str = "Nothing was dropped.";

/// What the launch hands the drop.
pub(crate) struct Request<'a> {
    /// The session's meta directory.
    pub(crate) dir: &'a Path,
    /// The session name, as typed.
    pub(crate) session: &'a str,
    /// `-y`: the human answered the idle question in advance. It never covers
    /// an owed reply and never replaces the client prompt inside a session.
    pub(crate) yes: bool,
    /// When the drop is asked.
    pub(crate) now: Timestamp,
    /// Whether the caller is a human's own act: the owner's terminal or a
    /// pane of tmux. The orchestrator seat, its restart and a reboot's child
    /// are not, and none of them drops a colead.
    pub(crate) human: bool,
}

/// What [`prepare`] decided.
pub(crate) enum Verdict {
    /// The record has no fixed worker: an ordinary `--solo` launch.
    Ordinary,
    /// A refusal, a declined prompt or the client prompt itself was said: the
    /// launch ends with this code and has changed nothing.
    Exit(u8),
    /// The drop is agreed: run [`execute`] under the lifecycle lock.
    Drop(Armed),
}

/// One agreed drop: the incarnation it may take and the owed replies the human
/// saw before agreeing.
pub(crate) struct Armed {
    name: String,
    proven: ProvenSeat,
    accepted: Vec<Vec<u8>>,
}

/// Who asks, as the caller's own markers say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// No marker: the owner's own terminal.
    Outside,
    /// A complete readable `TMUX` and `TMUX_PANE`: a pane of tmux, whose
    /// human the attached client reaches.
    Client,
}

/// How a caller reads. A caller that carries a marker without a complete
/// readable pair is refused; it is neither the owner's terminal nor a pane.
fn asker(err: &mut impl Write) -> io::Result<Result<Asker, u8>> {
    let tmux = crate::doors::tmux_env().is_some();
    let pane = crate::doors::calling_pane_id().is_some();
    let session = crate::doors::ae_session_env().is_some();
    if !(tmux || pane || session) {
        return Ok(Ok(Asker::Outside));
    }
    let readable = matches!(
        crate::doors::caller_server_reading(),
        crate::doors::CallerServer::Resolved(_)
    );
    if tmux && pane && readable {
        return Ok(Ok(Asker::Client));
    }
    writeln!(
        err,
        "Error: this caller carries an incomplete or unreadable tmux or ae marker (TMUX, TMUX_PANE, AE_SESSION), so ae cannot tell whom to ask. Run 'ae <name> --solo' from your own terminal outside tmux or from a pane of tmux itself; the colead stays."
    )?;
    Ok(Err(EXIT_FAILED))
}

/// One request the colead owes a reply to, as a prompt or a refusal lists it.
struct OwedAsk {
    id: Vec<u8>,
    kind: String,
    from: String,
    age: i64,
}

impl OwedAsk {
    fn line(&self) -> String {
        format!(
            "  {} {} from {} ({}s ago)",
            String::from_utf8_lossy(&self.id),
            self.kind,
            self.from,
            self.age
        )
    }
}

/// The requests the seat in `slot` owes, from the whole ledger, or why ae
/// cannot prove what is owed: an unreadable ledger or one that ends in an
/// unterminated line.
fn owed_asks(
    dir: &Path,
    key: SessionKey<'_>,
    slot: &str,
    now: Timestamp,
) -> Result<Vec<OwedAsk>, String> {
    let bytes = retire_ledger(crate::store::open(dir).events_source())
        .map_err(|why| format!("cannot read the request ledger ({why})"))?;
    if crate::event_text::unterminated(&bytes) {
        return Err(
            "the request ledger ends in an unterminated line, so ae cannot prove what the colead owes"
                .to_owned(),
        );
    }
    let cell = |text: &[u8]| crate::event_text::sanitize_menu_text(&String::from_utf8_lossy(text));
    Ok(
        crate::requests::states_in(crate::event_text::complete_prefix(&bytes), key)
            .into_iter()
            .filter(|request| request.owed_by(key, slot))
            .map(|request| OwedAsk {
                age: Timestamp::parse(&String::from_utf8_lossy(&request.at))
                    .map_or(0, |sent| sent.seconds_until(now).max(0)),
                kind: cell(&request.kind),
                from: cell(&request.from),
                id: request.id,
            })
            .collect(),
    )
}

/// How the colead reads to the idle rule: the declaration and the frame the
/// watchdog's charter turn also asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Idle {
    /// No pane to interrupt: the session is stopped, or the pane is already
    /// dead. Dropping the rows takes nothing from anyone.
    NoPane,
    /// The newest declaration since the last reseat is `done` or
    /// `waiting-user`, and one fresh capture shows an empty composer and no
    /// running turn or prompt.
    Proven,
    /// Anything else, with the first reason it does not hold.
    Unproven(&'static str),
}

/// The newest declaration the seat at `slot` made AFTER the newest reseat of
/// that slot, in journal order: a `done` of a previous incarnation says
/// nothing about the one that runs now.
fn declared_since_reseat(
    dir: &Path,
    key: SessionKey<'_>,
    slot: &str,
    agent: &str,
) -> Option<String> {
    let events = crate::watchdog_daemon::read_events(dir);
    let reseated = events.iter().rposition(|event| {
        event.action == "reseat"
            && matches!(&event.target_slot, RoutingMember::Value(value) if value == slot)
    });
    let after = reseated.map_or(0, |at| at + 1);
    events
        .iter()
        .skip(after)
        .rev()
        .find(|event| {
            event.declared_state().is_some()
                && crate::watchdog::event_is_actor_in(event, key, slot, agent)
        })
        .and_then(crate::events::Event::declared_state)
        .map(str::to_owned)
}

/// The idle reading of the colead in `dir`'s session. `pane` is its pane and
/// stamp when it runs.
fn idle_of(
    dir: &Path,
    session: &str,
    server: &crate::inventory::ServerId,
    name: &str,
    pane: Option<&(String, String)>,
) -> Idle {
    let Some((pane_id, _)) = pane else {
        return Idle::NoPane;
    };
    let id = meta::session_id_in(dir);
    let key = SessionKey::new(session, &id);
    let declared = declared_since_reseat(dir, key, SLOT, name);
    if !matches!(declared.as_deref(), Some("done" | "waiting-user")) {
        return Idle::Unproven("its newest declaration is not done or waiting-user");
    }
    let binary = meta_value(dir, &format!("agent_bin.{SLOT}")).unwrap_or_default();
    if crate::watchdog_daemon::pane_frame_is_idle(
        dir,
        session,
        server,
        (SLOT, name, pane_id),
        &binary,
    ) {
        Idle::Proven
    } else {
        Idle::Unproven("its composer is not shown empty, or its frame cannot be read")
    }
}

/// One `key=value` row of the session meta, or `None`.
fn meta_value(dir: &Path, key: &str) -> Option<String> {
    crate::meta::read_bytes(dir)
        .ok()
        .and_then(|bytes| {
            meta::first_value(&bytes, key).map(|v| String::from_utf8_lossy(v).into_owned())
        })
        .filter(|value| !value.is_empty())
}

/// The prompt tmux shows the attached human.
fn client_prompt(name: &str, session: &str) -> String {
    format!(
        "Drop the colead '{name}' of '{session}'? Its pane is killed; the lead and every spawned seat stay. (y/n)"
    )
}

/// The question a terminal is asked: what is dropped, why it needs asking and
/// what it owes.
fn terminal_question((session, name): (&str, &str), idle: &Idle, owed: &[OwedAsk]) -> String {
    let mut text = format!("Drop the colead of '{session}' ('{name}', {SLOT})?\n");
    match idle {
        Idle::Unproven(why) => {
            text.push_str(&format!(
                "  It is not proven idle: {why}. Its pane is killed in the middle of whatever it does.\n"
            ));
        }
        Idle::Proven | Idle::NoPane => text.push_str("  It is idle.\n"),
    }
    if !owed.is_empty() {
        text.push_str("  It owes tracked replies; dropping it closes them as retired:\n");
        for ask in owed {
            text.push_str(&ask.line());
            text.push('\n');
        }
    }
    text.push_str(
        "  The lead and every spawned seat stay; the session keeps running.\nContinue? [y/N] ",
    );
    text
}

/// Ask the terminal one question and read one line: whether it starts with
/// `y` or `Y`.
fn terminal_yes(question: &str, out: &mut impl Write) -> io::Result<bool> {
    write!(out, "{question}")?;
    out.flush()?;
    let mut reply = String::new();
    let answered = io::stdin()
        .lock()
        .read_line(&mut reply)
        .is_ok_and(|read| read > 0);
    let reply = reply.trim_start();
    Ok(answered && (reply.starts_with('y') || reply.starts_with('Y')))
}

/// The refusal for a colead that owes tracked replies without a terminal that
/// could list them to a human.
fn owed_refusal(name: &str, owed: &[OwedAsk]) -> String {
    let mut text = format!(
        "Error: '{name}' owes tracked replies; terminal confirmation required. {NOTHING}\n"
    );
    for ask in owed {
        text.push_str(&ask.line());
        text.push('\n');
    }
    text.push_str(
        "Have the colead reply, ask the senders to withdraw their requests, or run 'ae <name> --solo' in a terminal and confirm; -y never covers owed replies.",
    );
    text
}

/// What [`prepare`] reads of the session before it decides anything.
struct Gathered {
    name: String,
    proven: ProvenSeat,
    facts: super::Facts,
    /// The colead's pane and `@ae_agent` stamp, when it runs.
    pane: Option<(String, String)>,
    owed: Vec<OwedAsk>,
}

/// The refusal line of a step that read nothing it could judge.
fn unreadable(err: &mut impl Write, why: &str) -> io::Result<Verdict> {
    writeln!(err, "Error: {why}. {NOTHING}")?;
    Ok(Verdict::Exit(EXIT_FAILED))
}

/// Read the colead's incarnation, its pane and what it owes.
fn gather(req: &Request<'_>, err: &mut impl Write) -> io::Result<Result<Gathered, Verdict>> {
    let session = req.session;
    let (name, proven) = match crate::identity::prove_colead(req.dir) {
        Ok(found) => found,
        Err(why) => {
            let line = format!("'{session}' cannot drop its colead: {why}");
            return Ok(Err(unreadable(err, &line)?));
        }
    };
    let facts = match facts(req.dir) {
        Ok(facts) => facts,
        Err(why) => return Ok(Err(unreadable(err, &why)?)),
    };
    let pane = if transport::session_exists(&facts.server, &facts.session) {
        let Some(rows) = transport::observe_slots(&facts.server, &facts.session) else {
            let line = format!(
                "could not enumerate the panes of '{session}', so ae cannot tell whether its colead runs"
            );
            return Ok(Err(unreadable(err, &line)?));
        };
        rows.into_iter()
            .find(|row| row.slot == SLOT)
            .map(|row| (row.pane, row.agent))
    } else {
        None
    };
    let id = meta::session_id_in(req.dir);
    let key = SessionKey::new(&facts.session, &id);
    let owed = match owed_asks(req.dir, key, &proven.slot, req.now) {
        Ok(owed) => owed,
        Err(why) => return Ok(Err(unreadable(err, &why)?)),
    };
    Ok(Ok(Gathered {
        name,
        proven,
        facts,
        pane,
        owed,
    }))
}

/// Prove, classify, ask: the stage before the lifecycle lock. Nothing is
/// changed by it; a prompt it shows is answered before any lock is taken.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
pub(crate) fn prepare(
    req: &Request<'_>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Verdict> {
    let Ok(bytes) = meta::read_bytes(req.dir) else {
        return Ok(Verdict::Ordinary);
    };
    let parsed = crate::meta::Meta::parse(&String::from_utf8_lossy(&bytes));
    if !parsed
        .roster()
        .iter()
        .any(|entry| entry.slot.starts_with("worker."))
    {
        return Ok(Verdict::Ordinary);
    }
    if !req.human {
        writeln!(
            err,
            "Error: dropping the colead of '{}' is the owner's own act: run 'ae {} --solo' in a terminal or from a pane of the session. {NOTHING}",
            req.session, req.session
        )?;
        return Ok(Verdict::Exit(EXIT_FAILED));
    }
    let gathered = match gather(req, err)? {
        Ok(gathered) => gathered,
        Err(verdict) => return Ok(verdict),
    };
    let asker = match asker(err)? {
        Ok(asker) => asker,
        Err(code) => return Ok(Verdict::Exit(code)),
    };
    decide(req, &gathered, asker, out, err)
}

/// The decision tree, on what was read: who must be asked, and whether `-y`
/// or a positive idle proof stands in for the asking.
fn decide(
    req: &Request<'_>,
    read: &Gathered,
    asker: Asker,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Verdict> {
    let (session, name) = (req.session, read.name.as_str());
    let armed = || {
        Verdict::Drop(Armed {
            name: read.name.clone(),
            proven: read.proven.clone(),
            accepted: read.owed.iter().map(|ask| ask.id.clone()).collect(),
        })
    };
    if asker == Asker::Client {
        if !read.owed.is_empty() {
            writeln!(err, "{}", owed_refusal(name, &read.owed))?;
            return Ok(Verdict::Exit(EXIT_FAILED));
        }
        return ask_client(&read.facts, session, name, out, err);
    }
    let idle = idle_of(
        req.dir,
        session,
        &read.facts.server,
        name,
        read.pane.as_ref(),
    );
    let tty = io::stdin().is_terminal();
    if !read.owed.is_empty() {
        if !tty {
            writeln!(err, "{}", owed_refusal(name, &read.owed))?;
            return Ok(Verdict::Exit(EXIT_FAILED));
        }
        let question = terminal_question((session, name), &idle, &read.owed);
        return confirmed(terminal_yes(&question, out)?, out, armed);
    }
    let Idle::Unproven(why) = idle else {
        return Ok(armed());
    };
    if req.yes {
        return Ok(armed());
    }
    if !tty {
        writeln!(
            err,
            "Error: the colead '{name}' of '{session}' is not proven idle ({why}), and there is no terminal to confirm on; pass -y to drop it anyway. {NOTHING}"
        )?;
        return Ok(Verdict::Exit(EXIT_FAILED));
    }
    let question = terminal_question((session, name), &Idle::Unproven(why), &read.owed);
    confirmed(terminal_yes(&question, out)?, out, armed)
}

/// The verdict of one answered terminal question.
fn confirmed(
    yes: bool,
    out: &mut impl Write,
    armed: impl FnOnce() -> Verdict,
) -> io::Result<Verdict> {
    if yes {
        return Ok(armed());
    }
    writeln!(out, "{NOTHING}")?;
    Ok(Verdict::Exit(EXIT_FAILED))
}

/// Inside a session the human behind the attached client decides, always.
fn ask_client(
    facts: &super::Facts,
    session: &str,
    name: &str,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Verdict> {
    let Some(argv) = crate::lifecycle::drop_colead_argv(session) else {
        writeln!(
            err,
            "Error: ae cannot name its own executable, so it cannot hand the drop to the confirmation. {NOTHING}"
        )?;
        return Ok(Verdict::Exit(EXIT_FAILED));
    };
    match crate::lifecycle::confirm_on_client(
        &facts.server,
        session,
        &client_prompt(name, session),
        &argv,
    ) {
        ClientPrompt::Shown => {
            writeln!(
                out,
                "Asked the attached client to confirm dropping the colead '{name}' of '{session}'; nothing is dropped until it answers y."
            )?;
            Ok(Verdict::Exit(0))
        }
        ClientPrompt::Nobody => {
            writeln!(
                err,
                "Error: nobody is attached to '{session}' to confirm; run 'ae {session} --solo' in a terminal outside tmux, or attach and retry. {NOTHING}"
            )?;
            Ok(Verdict::Exit(EXIT_FAILED))
        }
        ClientPrompt::Failed => {
            writeln!(
                err,
                "Error: tmux refused the confirmation prompt; run 'ae {session} --solo' in a terminal outside tmux. {NOTHING}"
            )?;
            Ok(Verdict::Exit(EXIT_FAILED))
        }
    }
}

/// The line when the pane was taken but the rows stayed: the reader must know
/// the colead is gone from tmux, that its seat record is not, and how to
/// finish.
fn removal_failure(session: &str, name: &str, pane_gone: bool, refusal: &RemovalRefusal) -> String {
    let why = match refusal {
        RemovalRefusal::Refused(why) => why.clone(),
        RemovalRefusal::Moved { now, proven } => format!(
            "the colead now resolves to slot '{now}', not the proven '{proven}'; nothing more was removed"
        ),
        RemovalRefusal::Replaced { slot } => format!(
            "slot '{slot}' now holds a new colead, not the one this drop proved; nothing more was removed"
        ),
    };
    if pane_gone {
        format!(
            "Error: the pane of the colead '{name}' was removed but its seat record in '{session}' was not ({why}). Partial outcome: run 'ae {session} --solo' again to finish; a dead colead pane counts as idle."
        )
    } else {
        format!("Error: the colead '{name}' of '{session}' was not dropped ({why}). {NOTHING}")
    }
}

/// Drop the armed colead: re-prove its incarnation, take its pane, remove its
/// rows and record the retirement, all under the lifecycle lock the caller
/// holds. Returns the exit code of a failure, or `Ok(0)` once the colead is
/// gone and the launch may go on as a solo one.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
pub(crate) fn execute(
    req: &Request<'_>,
    armed: &Armed,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (dir, session) = (req.dir, req.session);
    let facts = match facts(dir) {
        Ok(facts) => facts,
        Err(why) => {
            writeln!(err, "Error: {why}. {NOTHING}")?;
            return Ok(EXIT_FAILED);
        }
    };
    match crate::identity::prove_colead(dir) {
        Ok((name, proven)) if name == armed.name && proven == armed.proven => {}
        _ => {
            writeln!(
                err,
                "Error: the colead of '{session}' changed while the drop waited for its answer. {NOTHING} Run 'ae {session} --solo' again."
            )?;
            return Ok(EXIT_FAILED);
        }
    }
    let id = meta::session_id_in(dir);
    let key = SessionKey::new(&facts.session, &id);
    let current = match owed_asks(dir, key, &armed.proven.slot, req.now) {
        Ok(current) => current,
        Err(why) => {
            writeln!(err, "Error: {why}. {NOTHING}")?;
            return Ok(EXIT_FAILED);
        }
    };
    if current.iter().any(|ask| !armed.accepted.contains(&ask.id)) {
        writeln!(err, "{}", owed_refusal(&armed.name, &current))?;
        return Ok(EXIT_FAILED);
    }
    let options = RetireOptions {
        keep_worktree: false,
        drop_owed: true,
        reason: REASON.to_owned(),
        now: req.now,
    };
    let Some(owed) = retire_owed_guard(dir, key, &armed.proven.slot, &armed.name, &options, err)?
    else {
        return Ok(EXIT_FAILED);
    };
    let pane_gone = match take_pane(&facts, session, err)? {
        Ok(gone) => gone,
        Err(code) => return Ok(code),
    };
    Ok(remove_rows(
        (req, armed),
        (&facts, key),
        (owed, pane_gone),
        out,
        err,
    )?)
}

/// Kill the colead's pane when one runs: `Ok(true)` once it is gone, `Ok(false)`
/// when there was none to take.
fn take_pane(
    facts: &super::Facts,
    session: &str,
    err: &mut impl Write,
) -> io::Result<Result<bool, u8>> {
    if !transport::session_exists(&facts.server, &facts.session) {
        return Ok(Ok(false));
    }
    let Some(rows) = transport::observe_slots(&facts.server, &facts.session) else {
        writeln!(
            err,
            "Error: could not enumerate the panes of '{session}', so the colead pane was left alone. {NOTHING}"
        )?;
        return Ok(Err(EXIT_FAILED));
    };
    let Some(row) = rows.into_iter().find(|row| row.slot == SLOT) else {
        return Ok(Ok(false));
    };
    let outcome = watchdog_glue::kill_owned_pane(
        &facts.server,
        &row.pane,
        &facts.session,
        Some(&row.agent),
        err,
    )
    .map_err(|why| io::Error::other(why.to_string()))?;
    if let Some(short) = watchdog_glue::refusal_short(&outcome, &facts.session, Some(&row.agent)) {
        writeln!(
            err,
            "Error: could not remove the colead pane {} ({short}); the colead stays. {NOTHING} Run 'ae {session} --solo' again.",
            row.pane
        )?;
        return Ok(Err(EXIT_FAILED));
    }
    Ok(Ok(true))
}

/// Remove the colead's rows in the fenced hold, with the retire record
/// written inside it, then close what it owed and redraw the manifest.
fn remove_rows(
    (req, armed): (&Request<'_>, &Armed),
    (facts, key): (&super::Facts, SessionKey<'_>),
    (owed, pane_gone): (Vec<OwedReply>, bool),
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (dir, session) = (req.dir, req.session);
    let slot = armed.proven.slot.as_str();
    let identity = crate::session::read_meta(dir).ok().and_then(|meta| {
        meta.roster()
            .iter()
            .find(|entry| entry.slot == slot)
            .cloned()
    });
    let record = RetireRecord::new(req.now, "human", &armed.name, slot, identity.as_ref());
    let mut local = None;
    let cleanup = || {
        drop_launch_artifacts(dir, slot);
        let fields = record.fields();
        let line = retire_line(&fields, REASON, "");
        local = Some(record_local_retirement(
            dir, key, owed, &fields, REASON, &line,
        ));
    };
    if let Err(refusal) =
        crate::identity::remove_proven_colead(dir, &armed.name, &armed.proven, cleanup)
    {
        writeln!(
            err,
            "{}",
            removal_failure(session, &armed.name, pane_gone, &refusal)
        )?;
        return Ok(EXIT_FAILED);
    }
    facts.regenerate_manifest(dir);
    let recorded = match local {
        Some(Ok(copies)) => copy_retirement_closures(copies),
        Some(Err(why)) => Err(why),
        None => Err("the retire record was not written".to_owned()),
    };
    writeln!(
        out,
        "Dropped the colead '{}' ({slot}) of '{session}'; the lead and every spawned seat stay.",
        armed.name
    )?;
    if let Err(why) = recorded {
        writeln!(
            err,
            "Error: the colead '{}' was dropped, but its request closures could not all be recorded:\n{why}",
            armed.name
        )?;
        return Ok(EXIT_FAILED);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::{
        Idle, OwedAsk, RemovalRefusal, client_prompt, owed_refusal, removal_failure,
        terminal_question,
    };

    fn ask() -> OwedAsk {
        OwedAsk {
            id: b"ae-20261221T090000Z-deadbeef".to_vec(),
            kind: "ask".to_owned(),
            from: "lead".to_owned(),
            age: 7,
        }
    }

    /// A kill that landed before the rows failed to go says so, names the
    /// session, and tells the reader to run the same command again.
    #[test]
    fn a_publish_failure_after_the_kill_reports_a_partial_outcome_with_the_retry() {
        let refused = RemovalRefusal::Refused("cannot take the meta lock: busy".to_owned());
        let said = removal_failure("pairs", "colead", true, &refused);
        for word in [
            "pane of the colead 'colead' was removed",
            "was not (cannot take the meta lock: busy)",
            "Partial outcome",
            "ae pairs --solo",
            "dead colead pane counts as idle",
        ] {
            assert!(said.contains(word), "{word}: {said}");
        }
        assert!(!said.contains("Nothing was dropped."), "{said}");
    }

    /// A failure before any kill claims nothing partial and says nothing was
    /// dropped; a moved or replaced incarnation names the successor.
    #[test]
    fn a_failure_before_the_kill_says_nothing_was_dropped() {
        let refused = RemovalRefusal::Refused("cannot take the meta lock: busy".to_owned());
        let said = removal_failure("pairs", "colead", false, &refused);
        assert!(said.contains("Nothing was dropped."), "{said}");
        assert!(!said.contains("Partial outcome"), "{said}");
        let moved = RemovalRefusal::Moved {
            now: "worker.1".to_owned(),
            proven: "worker.0".to_owned(),
        };
        let said = removal_failure("pairs", "colead", true, &moved);
        assert!(
            said.contains("worker.1") && said.contains("worker.0"),
            "{said}"
        );
        let replaced = RemovalRefusal::Replaced {
            slot: "worker.0".to_owned(),
        };
        let said = removal_failure("pairs", "colead", true, &replaced);
        assert!(said.contains("new colead"), "{said}");
    }

    /// The owed refusal names every request id and its asker, never offers
    /// `-y` as the way out, and ends with the closing line a script greps.
    #[test]
    fn the_owed_refusal_lists_ids_and_never_offers_y() {
        let said = owed_refusal("colead", &[ask()]);
        assert!(said.contains("owes tracked replies"), "{said}");
        assert!(
            said.contains("ae-20261221T090000Z-deadbeef ask from lead (7s ago)"),
            "{said}"
        );
        assert!(said.contains("Nothing was dropped."), "{said}");
        assert!(said.contains("-y never covers owed replies"), "{said}");
    }

    /// The terminal question names the session and slot, the idle reading and
    /// every owed request, and ends on the `[y/N]` the prompt reads.
    #[test]
    fn the_terminal_question_names_the_session_slot_idle_reading_and_owed_asks() {
        let busy = Idle::Unproven("its composer is not shown empty");
        let said = terminal_question(("pairs", "colead"), &busy, &[ask()]);
        for word in [
            "'pairs'",
            "'colead'",
            "worker.0",
            "not proven idle",
            "ae-20261221T090000Z-deadbeef",
        ] {
            assert!(said.contains(word), "{word}: {said}");
        }
        assert!(said.ends_with("Continue? [y/N] "), "{said}");
        let idle = terminal_question(("pairs", "colead"), &Idle::Proven, &[]);
        assert!(idle.contains("It is idle."), "{idle}");
        assert!(!idle.contains("owes"), "{idle}");
    }

    /// The client prompt ends on the `(y/n)` tmux's confirm shows.
    #[test]
    fn the_client_prompt_asks_y_or_n() {
        let said = client_prompt("colead", "pairs");
        assert!(
            said.contains("'colead'") && said.contains("'pairs'"),
            "{said}"
        );
        assert!(said.ends_with("(y/n)"), "{said}");
    }
}
