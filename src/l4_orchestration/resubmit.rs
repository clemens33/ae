//! The `resubmit` helper: press the submit key ONCE in a seat whose composer
//! still holds, whole and alone, text ae itself pasted there and never saw
//! submitted. It types, clears and edits nothing.
//!
//! It acts only on a paste receipt ([`crate::events::PasteReceipt`]) that the
//! pasting delivery left in the seat's journal, and spends that receipt before
//! the key: an attempt with no outcome spends it too. A paste from before
//! receipts has none and is refused.
//!
//! Every gate but the last two reads before the receipt is spent, so a refusal
//! changes nothing. The seat and its frame are read again after the spend,
//! right before the key.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::autotrust::{self, SampleSeat};
use crate::deliver::receipt::{self, SeatStart, Unseen};
use crate::deliver::resubmit::{self as pane, Bar};
use crate::deliver::{self, Stage, SubmitState, notice};
use crate::events::{self, Event, PasteReceipt, RoutingMember};
use crate::harness_state::Release;
use crate::inventory::ServerId;
use crate::state::{EXIT_FAILED, EXIT_USAGE};
use crate::store::{self, SourceRead};
use crate::time::Timestamp;
use crate::tool::{InputModel, ToolKind};
use crate::tracked::{
    self, ABANDONED_ACTION, AddressGuard, AddressMode, CrossSession, EventFields, RECEIPT_ACTION,
    RESUBMIT_ACTION, Resolved,
};
use crate::watchdog::{WATCHDOG_ACTOR, event_is_addressed_to};

/// The usage text.
pub const USAGE: &str = "Usage: resubmit [--cross-session] <agent-name|pane-id|@session:agent>\n  Presses the submit key once on text ae pasted into that seat and never saw submitted.\n  Example: resubmit reviewer\n";

/// What the argv said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// Whether the caller states that the human explicitly authorized a
    /// cross-session key.
    pub cross_session: bool,
    /// The target as typed.
    pub target: String,
}

/// A refused argv: [`USAGE`] to stderr, the usage exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage;

/// Parse the argv after the meta directory: the flag, then exactly one target.
///
/// # Errors
///
/// [`Usage`] for no target, an empty one, or a word after it.
pub fn parse(tail: &[String]) -> Result<Parsed, Usage> {
    let (cross_session, tail) = tracked::split_cross_session_flag(tail);
    match tail {
        [target] if !target.is_empty() && !target.starts_with("--") => Ok(Parsed {
            cross_session,
            target: target.clone(),
        }),
        _ => Err(Usage),
    }
}

/// The seat a resubmit addresses.
struct Seat<'a> {
    server: &'a ServerId,
    pane: &'a str,
    /// The seat's session directory: its meta and its journal.
    dir: PathBuf,
    session: &'a str,
    slot: &'a str,
    /// The seat's name without its session spelling, or empty.
    agent: &'a str,
}

/// The one receipt the ledgers let a key rest on.
struct Claim {
    paste: PasteReceipt,
    /// The pasting delivery's `ref`.
    reference: String,
    /// The stored body, spelled as the receipt row spells it.
    body_file: String,
    /// The session whose delivery pasted, and its directory.
    sender: String,
    sender_dir: PathBuf,
    /// The pasting delivery's own row, as written.
    record: (String, Event),
}

/// The rows of a journal read STRICTLY ([`autotrust::ledger`]), each with its
/// line, in order: one damaged line is doubt about a spend or a later delivery,
/// and doubt presses nothing.
fn rows(source: SourceRead) -> Result<Vec<(String, Event)>, Bar> {
    let text = match &source {
        SourceRead::Ready(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        _ => String::new(),
    };
    let events = autotrust::ledger(source).map_err(|why| Bar::new("journal", why))?;
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    Ok(lines.map(ToOwned::to_owned).zip(events).collect())
}

/// The journal of the session in `dir`, through the classified no-follow door;
/// one not written yet holds nothing.
fn journal(dir: &Path) -> Result<Vec<(String, Event)>, Bar> {
    match store::read_capped_in(dir, store::EVENTS, u64::MAX) {
        Ok(SourceRead::Absent) => Ok(Vec::new()),
        Ok(source) => rows(source),
        Err(_) => Err(Bar::new("journal", "a journal cannot be read")),
    }
}

/// Whether `event` spent the receipt of the stored body `body_file`: any
/// attempt row about it, whatever it says came of the attempt.
fn spends(event: &Event, body_file: &str) -> bool {
    event.action == RESUBMIT_ACTION && event.body_file.as_deref() == Some(body_file)
}

/// Whether `event` may be a turn pasted into its target and submitted. This
/// gate must not miss one, and a summary a caller typed can begin like an
/// unconfirmed marker: only the watchdog's own rows, whose summaries ae writes,
/// are believed when they say unconfirmed.
fn may_have_landed(event: &Event) -> bool {
    (events::pasted_turn(event) || event.action == events::ASSIGN)
        && !(event.actor == WATCHDOG_ACTOR
            && tracked::summary_is_unconfirmed(event.summary.as_deref()))
}

/// Where `held`, the seat's journal, has the newest paste receipt of the seat.
fn newest_receipt(held: &[(String, Event)], seat: &Seat<'_>) -> Option<usize> {
    held.iter().rposition(|(_, event)| {
        event.action == RECEIPT_ACTION && event_is_addressed_to(event, seat.session, seat.slot, "")
    })
}

/// Whether `held` records, after its row `at`, a turn into the seat under
/// another body than `body_file` that may have been submitted.
fn followed(held: &[(String, Event)], at: usize, seat: &Seat<'_>, body_file: &str) -> bool {
    held.iter().skip(at + 1).any(|(_, event)| {
        event.body_file.as_deref() != Some(body_file)
            && may_have_landed(event)
            && event_is_addressed_to(event, seat.session, seat.slot, seat.agent)
    })
}

/// A later turn into the seat: the receipt no longer says what the box holds.
fn superseded() -> Bar {
    Bar::new(
        "superseded",
        "a later delivery into this seat may have been submitted",
    )
}

/// What the ledgers say: the newest receipt of the seat, unspent, backed by the
/// pasting delivery's own record, with no later delivery that may have been
/// submitted into the seat, recorded or only marked on its pane.
fn claim(dir: &Path, seat: &Seat<'_>) -> Result<Claim, Bar> {
    let held = journal(&seat.dir)?;
    let Some(at) = newest_receipt(&held, seat) else {
        return Err(Bar::new(
            "no-receipt",
            "the seat records no paste ae did not see submitted (a paste made before ae kept receipts has none)",
        ));
    };
    let row = &held[at].1;
    let damaged = || {
        Bar::new(
            "no-receipt",
            "the newest paste receipt of this seat is damaged",
        )
    };
    let paste = row.paste.clone().ok_or_else(damaged)?;
    let body_file = row.body_file.clone().ok_or_else(damaged)?;
    let RoutingMember::Value(sender) = &row.actor_session else {
        return Err(damaged());
    };
    if Path::new(&body_file).file_name() != Some(paste.body.as_ref()) {
        return Err(damaged());
    }
    if held.iter().any(|(_, event)| spends(event, &body_file)) {
        return Err(Bar::new(
            "spent",
            "an attempt on this paste is already recorded",
        ));
    }
    let unbacked = || {
        Bar::new(
            "record",
            "the pasting delivery's own record of this paste is not in its session's journal",
        )
    };
    let sender_dir = tracked::participant_dir(dir, sender).map_err(|_| unbacked())?;
    let theirs = journal(&sender_dir)?;
    // A cross-session row also lands in the seat's journal.
    let record = [&theirs, &held]
        .into_iter()
        .find_map(|rows| {
            rows.iter().rev().find(|(_, event)| {
                event.reference == row.reference
                    && tracked::records_paste(
                        event,
                        &body_file,
                        &paste.action,
                        paste.pointer.is_some(),
                    )
            })
        })
        .cloned()
        .ok_or_else(unbacked)?;
    if followed(&held, at, seat, &body_file) {
        return Err(superseded());
    }
    // A later delivery can have pasted and let the lock go before it wrote.
    if receipt::marked(dir, seat.pane).as_deref() != Some(paste.mark.as_str()) {
        return Err(Bar::new(
            "superseded",
            "ae pasted into this pane again after this paste, or its mark cannot be read",
        ));
    }
    Ok(Claim {
        reference: row.reference.clone().unwrap_or_default(),
        sender: sender.clone(),
        paste,
        body_file,
        sender_dir,
        record,
    })
}

/// The seat's own look now, held against what the receipt says took the paste.
fn witness(seat: &Seat<'_>, paste: &PasteReceipt) -> Result<SeatStart, Bar> {
    if paste.pane != seat.pane {
        return Err(Bar::new(
            "seat",
            format!(
                "the paste went into pane {}, the seat is {}",
                paste.pane, seat.pane
            ),
        ));
    }
    let seen = receipt::look(receipt::Seat {
        server: seat.server,
        pane: seat.pane,
        dir: &seat.dir,
        session: seat.session,
        slot: seat.slot,
    })
    .map_err(|unseen| match unseen {
        Unseen::Seat(why) => Bar::new("seat", why),
        Unseen::Start(why) => Bar::new("tool-start", why),
    })?;
    if seen.server != paste.server || seen.session_uuid != paste.session_uuid {
        return Err(Bar::new(
            "seat",
            "the paste went to another tmux server or session incarnation",
        ));
    }
    if seen.start != paste.start || seen.identity != paste.identity {
        return Err(Bar::new(
            "tool-start",
            "the tool in the seat was started again since the paste",
        ));
    }
    Ok(seen)
}

/// Whether the receipt names what a delivery of this body pastes: the
/// delivery's own mode decision taken again ([`notice::prepare`]) from a stored
/// body of `bytes`, the seat's composer and the pasting delivery's own row. A
/// direct turn is its own text and takes no pointer. A context update or long turn is
/// exactly the pointer ae composes. The receipt's copy alone never chooses.
fn names_its_paste(seat: &Seat<'_>, claim: &Claim, model: InputModel, body: &[u8]) -> bool {
    let bytes = body.len();
    let (_, record) = &claim.record;
    let body_file = Path::new(&claim.body_file);
    // The helper directory the body was stored under, as the delivery spelled it.
    let Some(reply_dir) = body_file.parent().and_then(Path::parent) else {
        return false;
    };
    // The pointer is byte for byte the one digested in memory at the paste.
    let digest = claim
        .paste
        .pointer
        .as_deref()
        .map(|text| crate::install::sha256_hex(text.as_bytes()));
    if digest != claim.paste.pointer_sha256 {
        return false;
    }
    // The names the delivery can have framed its sender as, each from its own
    // row: the stored actor, the console or dispatcher name that actor reads as,
    // and, for an unbound caller whose row says `human`, unverified.
    let shown = tracked::display_for(
        &record.actor,
        record.relay_origin.as_deref(),
        record.relay_mode.as_deref(),
    );
    let unbound = (record.actor == "human").then_some(deliver::UNVERIFIED);
    // The pane can belong to A while helper B stored the body for C.
    // Only the delivery row supplies A. The path still comes from B.
    let qualified = route(record)
        .filter(|cross| cross.target == seat.session)
        .filter(|_| notice::peer_action(&claim.paste.action))
        .and_then(|cross| tracked::qualified_sender(&record.actor, cross.caller, cross.target));
    [record.actor.as_str(), shown]
        .into_iter()
        .chain(unbound)
        .chain(qualified.as_deref())
        .any(|actor| {
            let mode = notice::prepare(
                model,
                &claim.paste.action,
                record.reference.as_deref().unwrap_or_default(),
                actor,
                seat.session,
                &claim.sender,
                body_file,
                bytes as u64,
                reply_dir,
            );
            if mode == Ok(notice::Mode::Direct) {
                return claim.paste.pointer.is_none();
            }
            let Some(pointer) = claim.paste.pointer.as_ref() else {
                return false;
            };
            if let Ok(notice::Mode::Notice(text)) = mode {
                if crate::watchdog::context_update(&claim.paste.action) {
                    // The stored body has already passed its digest check.
                    let heading = match claim.paste.action.as_str() {
                        crate::watchdog::CHARTER_UPDATE_ACTION => "CHARTER",
                        crate::watchdog::INSTRUCTIONS_UPDATE_ACTION => "INSTRUCTIONS",
                        crate::watchdog::RULES_UPDATE_ACTION => "RULES",
                        _ => return false,
                    };
                    return body
                        .split(|byte| *byte == b'\n')
                        .nth(1)
                        .and_then(|line| std::str::from_utf8(line).ok())
                        .and_then(|line| line.strip_prefix(heading))
                        .filter(|tail| tail.starts_with(" UPDATE (ae "))
                        .and_then(notice::update_release)
                        .is_some_and(|version| {
                            notice::at_release(&text, version) == pointer.as_str()
                        });
                }
                if &text == pointer
                    || (actor == record.actor
                        && actor.starts_with('@')
                        && notice::peer_action(&claim.paste.action)
                        && notice::prior_remote(&text).as_ref() == Some(pointer))
                {
                    return true;
                }
            }
            if qualified.as_deref() == Some(actor) {
                return false;
            }
            let old = notice::previous(
                &claim.paste.action,
                record.reference.as_deref().unwrap_or_default(),
                actor,
                body_file,
                bytes as u64,
                !claim.sender.is_empty() && claim.sender == seat.session,
            );
            old.as_ref() == Some(pointer)
        })
}

/// The bytes the composer must show: the pointer where the delivery pasted one,
/// else the stored body. Either way the stored body must still carry the
/// receipt's digest, and which of the two it is follows from that body.
fn pasted(seat: &Seat<'_>, claim: &Claim, model: InputModel) -> Result<String, Bar> {
    let messages = claim.sender_dir.join("messages");
    let Ok(SourceRead::Ready(bytes)) =
        store::read_capped_in(&messages, &claim.paste.body, u64::MAX)
    else {
        return Err(Bar::new(
            "body",
            "the stored body is gone or not a regular file",
        ));
    };
    if crate::install::sha256_hex(&bytes) != claim.paste.sha256 {
        return Err(Bar::new("body", "the stored body changed since the paste"));
    }
    if !names_its_paste(seat, claim, model, &bytes) {
        return Err(Bar::new(
            "body",
            "the receipt does not name the text a delivery of this body pastes",
        ));
    }
    match &claim.paste.pointer {
        Some(pointer) => Ok(pointer.clone()),
        None => {
            String::from_utf8(bytes).map_err(|_| Bar::new("body", "the stored body is not text"))
        }
    }
}

/// One fresh frame of the seat under its release proof, and what bars the key
/// on it.
fn framed(seat: &Seat<'_>, tool: ToolKind, text: &str) -> Option<Bar> {
    let at = pane::Pane {
        server: seat.server,
        id: seat.pane,
        dir: &seat.dir,
        slot: seat.slot,
        tool,
    };
    let sample = SampleSeat {
        server: seat.server,
        pane: seat.pane,
        dir: &seat.dir,
        session: seat.session,
        slot: seat.slot,
        tool,
    };
    let taken = autotrust::seat_sample(&sample, || pane::capture(at));
    let (frame, release) = match &taken {
        Some((frame, release)) => (Some(frame), release),
        None => (None, &Release::Unproven),
    };
    pane::barred(at, frame, release, text)
}

/// Every gate that reads, in order: the ledgers, the seat and its tool start,
/// the stored body, then one frame.
fn proven(dir: &Path, seat: &Seat<'_>) -> Result<(Claim, SeatStart, String), Bar> {
    let claim = claim(dir, seat)?;
    let start = witness(seat, &claim.paste)?;
    let text = pasted(seat, &claim, start.tool.input_model())?;
    match framed(seat, start.tool, &text) {
        Some(bar) => Err(bar),
        None => Ok((claim, start, text)),
    }
}

/// Who presses, for the rows.
#[derive(Clone, Copy)]
struct Presser<'a> {
    actor: &'a str,
    session: &'a str,
    /// The target as it is named in lines and rows.
    target: &'a str,
}

/// The row saying `outcome` of the attempt on `claim`.
fn row(by: Presser<'_>, seat: &Seat<'_>, claim: &Claim, outcome: &str) -> String {
    let summary = format!("{outcome} {}", claim.paste.body);
    tracked::resubmit_line(
        &EventFields::new(
            Timestamp::now(),
            if by.actor.is_empty() {
                "human"
            } else {
                by.actor
            },
            RESUBMIT_ACTION,
            by.target,
            &claim.reference,
            "",
            by.session,
            seat.slot,
            seat.session,
            &summary,
            &claim.body_file,
        ),
        outcome,
        &claim.paste.body,
    )
}

/// Spend the receipt: the attempt row, judged and appended under one hold of
/// the seat journal's lock, so it stands alone and is readable before the key,
/// or there is no key. The claim is judged again on that same read: rows can
/// have landed since.
fn spend(seat: &Seat<'_>, claim: &Claim, line: String) -> Result<(), Bar> {
    let decided = store::open(&seat.dir).append_event_decided(|source| {
        if !matches!(&source, SourceRead::Ready(bytes) if bytes.ends_with(b"\n")) {
            return Err(Bar::new(
                "journal",
                "the seat's journal cannot be read to a record boundary",
            ));
        }
        let held = rows(source)?;
        if held
            .iter()
            .any(|(_, event)| spends(event, &claim.body_file))
        {
            return Err(Bar::new(
                "spent",
                "an attempt on this paste is already recorded",
            ));
        }
        let stands = newest_receipt(&held, seat).is_some_and(|at| {
            held[at].1.body_file.as_deref() == Some(claim.body_file.as_str())
                && !followed(&held, at, seat, &claim.body_file)
        });
        if !stands {
            return Err(superseded());
        }
        Ok(line)
    });
    decided.unwrap_or_else(|why| {
        Err(Bar::new(
            "journal",
            format!("the attempt cannot be recorded ({why})"),
        ))
    })
}

/// A refusal's line: nothing was pressed.
fn refused(target: &str, bar: &Bar, after: &str, err: &mut impl Write) -> io::Result<u8> {
    writeln!(
        err,
        "ae: resubmit to {target} REFUSED — {}: {}; nothing was pressed.{after}",
        bar.class, bar.why
    )?;
    Ok(EXIT_FAILED)
}

/// Record what came of a spent attempt; a row that cannot be written is said,
/// and answered `false`.
fn outcome(
    by: Presser<'_>,
    seat: &Seat<'_>,
    claim: &Claim,
    word: &str,
    err: &mut impl Write,
) -> io::Result<bool> {
    let Err(why) = store::open(&seat.dir).append_event(&row(by, seat, claim, word)) else {
        return Ok(true);
    };
    writeln!(
        err,
        "ae: resubmit to {}: the outcome {word} was not recorded ({why}); the receipt stays spent.",
        by.target
    )?;
    Ok(false)
}

/// Whose ledgers the pasting delivery's `record` belongs in: both participants
/// where it routes a caller of another session than its target, which is not
/// always the session whose helper stored the body.
fn route(record: &Event) -> Option<CrossSession<'_>> {
    match (&record.actor_session, &record.target_session) {
        (RoutingMember::Value(caller), RoutingMember::Value(target)) if caller != target => {
            Some(CrossSession { caller, target })
        }
        _ => None,
    }
}

/// A notice never proven on screen was recorded as not delivered. Its pointer
/// is submitted now, so its own row is written as the action it was.
fn delivered_notice(claim: &Claim, target: &str, err: &mut impl Write) -> io::Result<u8> {
    let (line, record) = &claim.record;
    if record.action != ABANDONED_ACTION {
        return Ok(0);
    }
    let cross = route(record);
    let written = tracked::submitted_notice_line(
        line,
        &claim.paste.action,
        Timestamp::now(),
        cross.is_some(),
    )
    .ok_or_else(|| io::Error::other("its record is not readable"))
    .and_then(|row| tracked::append_delivery_event(&claim.sender_dir, &row, cross));
    if let Err(why) = written {
        writeln!(
            err,
            "ae: resubmit to {target} submitted the notice, but its {} event was not emitted: {why}",
            claim.paste.action
        )?;
        return Ok(EXIT_FAILED);
    }
    Ok(0)
}

/// Spend the proven claim and press once: the seat and its frame are read
/// again after the spend, right before the key.
fn press(
    by: Presser<'_>,
    seat: &Seat<'_>,
    guard: &AddressGuard<'_>,
    (claim, start, text): &(Claim, SeatStart, String),
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    if let Err(bar) = spend(seat, claim, row(by, seat, claim, "attempt")) {
        return refused(by.target, &bar, "", err);
    }
    let again = witness(seat, &claim.paste).and_then(|now| {
        if now != *start {
            return Err(Bar::new("seat", "the seat changed under the attempt"));
        }
        framed(seat, now.tool, text).map_or(Ok(()), Err)
    });
    if let Err(bar) = again {
        outcome(by, seat, claim, "not-pressed", err)?;
        return refused(by.target, &bar, " This receipt is spent.", err);
    }
    if !guard.check_at(Stage::Pasted, err)? {
        outcome(by, seat, claim, "not-pressed", err)?;
        return Ok(EXIT_FAILED);
    }
    let word = match pane::press(seat.server, seat.pane, start.tool) {
        None => "enter-failed",
        Some(SubmitState::Submitted) => "submitted",
        Some(SubmitState::StillStaged) => "still-staged",
        Some(SubmitState::Unknown(_)) => "unreadable",
    };
    let recorded = outcome(by, seat, claim, word, err)?;
    if word != "submitted" {
        let what = if word == "enter-failed" {
            "tmux did not confirm the one Enter"
        } else {
            "one Enter sent"
        };
        writeln!(
            err,
            "ae: resubmit to {} UNCONFIRMED — {what}, {word}; this receipt is spent.",
            by.target
        )?;
        return Ok(EXIT_FAILED);
    }
    let code = delivered_notice(claim, by.target, err)?;
    // A submit ae could not record is not a clean success.
    if !recorded {
        writeln!(
            err,
            "ae: resubmit to {} UNRECORDED — one Enter sent and the box took it, but the journal does not say so; this receipt is spent.",
            by.target
        )?;
        return Ok(EXIT_FAILED);
    }
    writeln!(
        out,
        "resubmit {}: submitted ({})",
        by.target, claim.paste.body
    )?;
    Ok(code)
}

/// Result of one watchdog look. Only a busy seat or a contended lock
/// can defer the look to a later cycle.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recovery {
    Wait,
    Stopped,
    Submitted,
}

/// Reuse the helper's proof, journal spend and last look, but admit only
/// this exact local update and the watchdog's already identified launch.
pub(crate) fn update(
    dir: &Path,
    server: &ServerId,
    target: &Resolved,
    launch: &str,
    update: &Event,
    err: &mut impl Write,
) -> io::Result<Recovery> {
    let seat = Seat {
        server,
        pane: &target.pane,
        dir: dir.to_owned(),
        session: &target.session,
        slot: &target.slot,
        agent: &target.agent,
    };
    let Some(_lock) = deliver::lock_target(dir, seat.pane, Duration::ZERO) else {
        return Ok(Recovery::Wait);
    };
    let proof = match proven(dir, &seat) {
        Ok(proof) => proof,
        Err(bar) if bar.busy => return Ok(Recovery::Wait),
        Err(bar) => {
            writeln!(
                err,
                "ae: watchdog: resubmit to {} refused — {}: {}",
                seat.agent, bar.class, bar.why
            )?;
            return Ok(Recovery::Stopped);
        }
    };
    let held = &proof.0;
    if !crate::watchdog::pending_update(update)
        || held.sender.as_str() != seat.session
        || held.paste.action != update.action
        || update.body_file.as_deref() != Some(held.body_file.as_str())
        || held.record.1.actor != WATCHDOG_ACTOR
    {
        return Ok(Recovery::Stopped);
    }
    let Ok(guard) =
        tracked::admit_agent_address(dir, server, target, AddressMode::Leg(seat.slot, launch))
    else {
        return Ok(Recovery::Stopped);
    };
    let by = Presser {
        actor: WATCHDOG_ACTOR,
        session: seat.session,
        target: seat.agent,
    };
    let code = press(
        by,
        &seat,
        &guard.acting(WATCHDOG_ACTOR),
        &proof,
        &mut io::sink(),
        err,
    )?;
    Ok(if code == 0 {
        Recovery::Submitted
    } else {
        Recovery::Stopped
    })
}

/// The seat's name as its own session's rows spell it.
fn bare(resolved: &Resolved) -> &str {
    resolved
        .agent
        .strip_prefix('@')
        .and_then(|rest| rest.strip_prefix(&resolved.session)?.strip_prefix(':'))
        .unwrap_or(&resolved.agent)
}

/// Resubmit end to end. Exit 0 only when the box was seen to take the Enter.
///
/// # Errors
///
/// Only a failure to write `out` or `err`.
#[allow(
    clippy::too_many_arguments,
    reason = "the helper's inputs plus the proved seat's dispatch"
)]
pub fn run(
    dir: &Path,
    tail: &[String],
    actor: &str,
    caller_session: &str,
    own_session: &str,
    now: Timestamp,
    dispatch: Option<&mut tracked::Dispatch>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let Ok(parsed) = parse(tail) else {
        write!(err, "{USAGE}")?;
        return Ok(EXIT_USAGE);
    };
    let caller_session = if caller_session.is_empty() {
        own_session
    } else {
        caller_session
    };
    let (resolved, server) = match tracked::resolve_on(&parsed.target, own_session, dir) {
        Ok(resolved) => resolved,
        Err(why) => {
            writeln!(err, "{}", why.message())?;
            return Ok(EXIT_FAILED);
        }
    };
    if tracked::refuse_cross_session(
        dir,
        RESUBMIT_ACTION,
        parsed.cross_session || dispatch.is_some(),
        &parsed.target,
        "",
        &resolved,
        actor,
        "",
        caller_session,
        now,
        err,
    )? {
        return Ok(EXIT_FAILED);
    }
    let mut dispatch = dispatch;
    if let Some(dispatch) = dispatch.as_deref_mut() {
        dispatch.bind(&parsed.target, &resolved.session);
    }
    let target = if resolved.agent.is_empty() {
        parsed.target.as_str()
    } else {
        resolved.agent.as_str()
    };
    let no_seat = || Bar::new("target", "the pane is not a seat ae stamped");
    if resolved.slot.is_empty() {
        return refused(target, &no_seat(), "", err);
    }
    let Ok(seat_dir) = tracked::participant_dir(dir, &resolved.session) else {
        return refused(target, &no_seat(), "", err);
    };
    let seat = Seat {
        server: &server,
        pane: &resolved.pane,
        dir: seat_dir,
        session: &resolved.session,
        slot: &resolved.slot,
        agent: bare(&resolved),
    };
    let Some(_lock) = deliver::lock_target(dir, seat.pane, Duration::ZERO) else {
        let bar = Bar::new(
            "locked",
            "a delivery or another resubmit holds this seat's send lock",
        );
        return refused(target, &bar, "", err);
    };
    let proof = match proven(dir, &seat) {
        Ok(proof) => proof,
        Err(bar) => return refused(target, &bar, "", err),
    };
    let guard = match tracked::admit_agent_address(dir, &server, &resolved, AddressMode::Initiate) {
        Ok(guard) => guard.acting(actor),
        Err(why) => {
            tracked::refuse_as(dir, actor, &why, Stage::BeforeInput, err)?;
            return Ok(EXIT_FAILED);
        }
    };
    // The orchestrator seat's request names the snapshot this guard proved,
    // before any key.
    if let Some(dispatch) = dispatch
        && let Err(why) = dispatch.request_admitted(&guard)
    {
        dispatch.refuse(&why, err)?;
        return Ok(EXIT_FAILED);
    }
    let by = Presser {
        actor,
        session: caller_session,
        target,
    };
    press(by, &seat, &guard, &proof, out, err)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        Claim, Parsed, Presser, Seat, Usage, claim, delivered_notice, journal, may_have_landed,
        names_its_paste, outcome, parse, pasted, refused, route, row, rows, spend, spends,
        superseded,
    };
    use crate::deliver::{self, notice, receipt};
    use crate::events::{Event, PasteReceipt};
    use crate::inventory::ServerId;
    use crate::store::SourceRead;
    use crate::time::Timestamp;
    use crate::tool::InputModel;
    use crate::tracked::{self, CONSOLE_DISPLAY, CONSOLE_SINK, EventFields, ORCHESTRATOR_DISPLAY};

    fn event(line: &str) -> Event {
        Event::parse_line(line).expect("a journal row")
    }

    #[test]
    fn the_argv_is_the_flag_and_exactly_one_target() {
        let of = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            parse(&words)
        };
        let to = |cross_session: bool, target: &str| -> Result<Parsed, Usage> {
            Ok(Parsed {
                cross_session,
                target: target.to_owned(),
            })
        };
        assert_eq!(of(&["lead"]), to(false, "lead"));
        assert_eq!(of(&["--cross-session", "@s:lead"]), to(true, "@s:lead"));
        for bad in [
            &[][..],
            &["--cross-session"],
            &[""],
            &["lead", "now"],
            &["lead", "--cross-session"],
            &["--force"],
        ] {
            assert_eq!(of(bad), Err(Usage), "{bad:?}");
        }
    }

    #[test]
    fn a_turn_that_may_have_landed_is_any_pasted_turn_but_the_watchdogs_own_unconfirmed() {
        let marked = r#","summary":"[unconfirmed] x""#;
        for (actor, action, extra, expected) in [
            ("lead", "send", "", true),
            ("lead", "ask", marked, true),
            ("lead", "review", marked, true),
            ("watchdog", "nudge", "", true),
            ("watchdog", "done-challenge", marked, false),
            ("lead", "assign", "", true),
            ("lead", "interrupt", "", false),
            ("lead", "interrupt", r#","body_file":"/m/a.txt""#, true),
            ("lead", "delivery-abandoned", "", false),
            ("lead", "state", "", false),
        ] {
            let row = event(&format!(
                r#"{{"ts":"2026-12-05T00:00:00Z","actor":"{actor}","action":"{action}"{extra}}}"#
            ));
            assert_eq!(may_have_landed(&row), expected, "{actor} {action} {extra}");
        }
    }

    #[test]
    fn a_journal_with_any_damaged_line_is_doubt() {
        let good = "{\"ts\":\"2026-12-05T00:00:00Z\",\"actor\":\"lead\",\"action\":\"send\"}\n";
        let ready = |text: String| rows(SourceRead::Ready(text.into_bytes()));
        let read = ready(format!("{good}\n{good}")).expect("a whole journal");
        assert_eq!(read.len(), 2);
        assert!(
            read.iter()
                .all(|(line, event)| line.contains(&event.action))
        );
        for damaged in [
            format!("{good}not a row\n"),
            format!("{{\"ts\":\n{good}"),
            format!("{good}{{\"ts\""),
        ] {
            let bar = ready(damaged.clone()).expect_err("doubt");
            assert_eq!(bar.class, "journal", "{damaged}");
        }
        let absent = rows(SourceRead::Absent).expect_err("nothing to spend in");
        assert_eq!(absent.class, "journal");
    }

    #[test]
    fn only_a_resubmit_row_about_the_body_spends_its_receipt() {
        let row = |action: &str, body: &str| {
            event(&format!(
                r#"{{"ts":"2026-12-05T00:00:00Z","actor":"lead","action":"{action}","body_file":"{body}"}}"#
            ))
        };
        assert!(spends(&row("resubmit", "/m/a.txt"), "/m/a.txt"));
        for (action, body) in [
            ("resubmit", "/m/b.txt"),
            ("send", "/m/a.txt"),
            ("paste-receipt", "/m/a.txt"),
            ("send", "/m/b.txt"),
        ] {
            assert!(!spends(&row(action, body), "/m/a.txt"), "{action} {body}");
        }
    }

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "the test writes and reads its isolated event ledger"
    )]
    fn a_sessions_journal_is_read_whole_and_one_never_written_holds_nothing() {
        let dir = std::env::temp_dir().join(format!("ae-resubmit-journal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("an isolated state directory");
        let unwritten = journal(&dir).expect("nothing written yet");
        assert!(unwritten.is_empty());
        let line = r#"{"ts":"2026-12-05T00:00:00Z","actor":"lead","action":"send"}"#;
        std::fs::write(dir.join("events.jsonl"), format!("{line}\n")).expect("a ledger");
        let read = journal(&dir).expect("a whole journal");
        let _ = std::fs::remove_dir_all(&dir);
        let [(held, row)] = read.as_slice() else {
            panic!("one row: {}", read.len());
        };
        assert_eq!((held.as_str(), row.action.as_str()), (line, "send"));
    }

    const STORED: &str = "msg-1.send.00abcd.txt";
    const WORDS: &str = "hello";

    /// A session `s` under a scratch sessions root: a stored body, the receipt
    /// of its paste into pane `%7` with the pane's own mark, and its journal.
    struct Ledger {
        root: PathBuf,
        body: String,
        paste: PasteReceipt,
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "the tests write and read their isolated session directory"
    )]
    impl Ledger {
        fn new(tag: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("ae-resubmit-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("s/messages")).expect("a session");
            std::fs::create_dir_all(root.join(".locks")).expect("a lock directory");
            std::fs::write(root.join("s/messages").join(STORED), WORDS).expect("a body");
            receipt::mark(&root.join("s"), "%7").expect("a mark");
            let paste = PasteReceipt {
                pane: "%7".to_owned(),
                server: "/tmp/tmux-1/ae".to_owned(),
                session_uuid: "0199c0de-3333-4890-abcd-ef0123456789".to_owned(),
                start: "main:0199c0de-3333-4890-abcd-ef0123456789:4242".to_owned(),
                identity: "SatDec51200002026".to_owned(),
                body: STORED.to_owned(),
                sha256: crate::install::sha256_hex(WORDS.as_bytes()),
                action: "send".to_owned(),
                pointer: None,
                pointer_sha256: None,
                mark: receipt::marked(&root.join("s"), "%7").expect("the mark"),
            };
            let body = root.join("s/messages").join(STORED).display().to_string();
            Self { root, body, paste }
        }

        fn dir(&self) -> PathBuf {
            self.root.join("s")
        }

        fn seat(&self) -> Seat<'static> {
            Seat {
                server: &ServerId::Ambient,
                pane: "%7",
                dir: self.dir(),
                session: "s",
                slot: "main",
                agent: "tui",
            }
        }

        /// A row into `slot` naming `body`.
        fn turn(action: &str, slot: &str, body: &str, summary: &str) -> String {
            format!(
                r#"{{"ts":"2026-12-05T00:00:00Z","actor":"lead","action":"{action}","target":"tui","actor_session":"s","target_slot":"{slot}","target_session":"s","summary":"{summary}","body_file":"{body}"}}"#
            )
        }

        fn record(&self) -> String {
            Self::turn("send", "main", &self.body, "[unconfirmed] hello")
        }

        fn receipt_row(slot: &str, body_file: &str, paste: &PasteReceipt) -> String {
            let fields = EventFields::new(
                Timestamp::now(),
                "lead",
                tracked::RECEIPT_ACTION,
                "tui",
                "",
                "",
                "s",
                slot,
                "s",
                "",
                body_file,
            );
            tracked::paste_receipt_line(&fields, paste)
                .trim_end()
                .to_owned()
        }

        /// The journal as the delivery leaves it, then `more`.
        fn left(&self, more: &[String]) -> Vec<String> {
            let mut rows = vec![
                Ledger::receipt_row("main", &self.body, &self.paste),
                self.record(),
            ];
            rows.extend_from_slice(more);
            rows
        }

        fn write(&self, rows: &[String]) {
            let mut text = rows.join("\n");
            text.push('\n');
            std::fs::write(self.dir().join("events.jsonl"), text).expect("a ledger");
        }

        fn journal(&self) -> String {
            std::fs::read_to_string(self.dir().join("events.jsonl")).expect("the ledger")
        }

        /// The class `claim` refuses `rows` with, or `ok`.
        fn judged(&self, rows: &[String]) -> &'static str {
            self.write(rows);
            claim(&self.dir(), &self.seat()).map_or_else(|bar| bar.class, |_| "ok")
        }

        fn claimed(&self) -> Claim {
            self.write(&self.left(&[]));
            claim(&self.dir(), &self.seat()).unwrap_or_else(|bar| panic!("{}", bar.why))
        }
    }

    impl Drop for Ledger {
        #[allow(
            clippy::disallowed_methods,
            reason = "the tests remove their isolated session directory"
        )]
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn the_claim_rests_on_the_seats_newest_receipt_and_its_own_record() {
        let ledger = Ledger::new("claim");
        let other = ledger.body.replace("00abcd", "00ffff");
        let earlier = Ledger::turn("send", "main", &other, "delivered before");
        assert_eq!(ledger.judged(&ledger.left(&[])), "ok");
        let mut after = vec![earlier];
        after.extend(ledger.left(&[]));
        assert_eq!(ledger.judged(&after), "ok", "an earlier turn");
        // Another seat's receipt, and rows that are no turn into this seat.
        let quiet = [
            Ledger::receipt_row("worker.0", &other, &ledger.paste),
            Ledger::turn("send", "worker.0", &other, "another seat"),
            Ledger::turn("delivery-abandoned", "main", &other, "refused: x"),
            Ledger::turn("send", "main", &ledger.body, "this body again"),
        ];
        assert_eq!(ledger.judged(&ledger.left(&quiet)), "ok", "no later turn");
        assert_eq!(ledger.judged(&[ledger.record()]), "no-receipt");
        let spent = Ledger::turn("resubmit", "main", &ledger.body, "attempt");
        assert_eq!(ledger.judged(&ledger.left(&[spent])), "spent");
        let later = Ledger::turn("send", "main", &other, "a later turn");
        assert_eq!(ledger.judged(&ledger.left(&[later])), "superseded");
        let lone = [Ledger::receipt_row("main", &ledger.body, &ledger.paste)];
        assert_eq!(ledger.judged(&lone), "record");
        let unrecorded = [
            lone[0].clone(),
            Ledger::turn("send", "main", &other, "[unconfirmed] another body"),
        ];
        assert_eq!(
            ledger.judged(&unrecorded),
            "record",
            "another body's record"
        );
        let renamed = [
            Ledger::receipt_row("main", &other, &ledger.paste),
            Ledger::turn("send", "main", &other, "[unconfirmed] hello"),
        ];
        assert_eq!(
            ledger.judged(&renamed),
            "no-receipt",
            "the receipt is damaged"
        );
        let newer = [
            Ledger::receipt_row("main", &ledger.body, &ledger.paste),
            ledger.record(),
            Ledger::receipt_row("main", &other, &ledger.paste),
        ];
        assert_eq!(ledger.judged(&newer), "no-receipt", "the newest one counts");
        receipt::mark(&ledger.dir(), "%7").expect("a later paste's mark");
        assert_eq!(ledger.judged(&ledger.left(&[])), "superseded");
    }

    #[test]
    fn the_text_is_the_stored_body_the_receipt_digested() {
        let ledger = Ledger::new("text");
        let mut claim = ledger.claimed();
        let text = |claim: &Claim| {
            pasted(&ledger.seat(), claim, InputModel::BorderDelimited).map_err(|bar| bar.class)
        };
        assert_eq!(text(&claim), Ok(WORDS.to_owned()));
        claim.paste.pointer = Some("LONG BODY".to_owned());
        claim.paste.pointer_sha256 = Some(crate::install::sha256_hex(b"LONG BODY"));
        assert_eq!(text(&claim), Err("body"), "no pointer for a short body");
        claim.paste.pointer = None;
        claim.paste.pointer_sha256 = None;
        claim.paste.sha256 = crate::install::sha256_hex(b"other words");
        assert_eq!(text(&claim), Err("body"), "another digest");
    }

    #[test]
    fn a_receipt_is_spent_once_and_only_while_it_still_stands() {
        let ledger = Ledger::new("spend");
        let claim = ledger.claimed();
        let by = Presser {
            actor: "",
            session: "s",
            target: "tui",
        };
        let seat = ledger.seat();
        let line = row(by, &seat, &claim, "attempt");
        let event = event(line.trim_end());
        assert_eq!(
            (event.actor.as_str(), event.action.as_str()),
            ("human", "resubmit")
        );
        assert_eq!(event.body_file.as_deref(), Some(ledger.body.as_str()));
        assert!(line.contains("\"outcome\":\"attempt\""), "{line}");
        let tried = |rows: &[String]| {
            ledger.write(rows);
            spend(&seat, &claim, line.clone()).map_err(|bar| bar.class)
        };
        assert_eq!(tried(&ledger.left(&[])), Ok(()));
        let written = ledger.journal();
        assert!(
            written.contains("\"outcome\":\"attempt\""),
            "readable: {written}"
        );
        let spent = Ledger::turn("resubmit", "main", &ledger.body, "attempt");
        assert_eq!(tried(&ledger.left(&[spent])), Err("spent"));
        let other = ledger.body.replace("00abcd", "00ffff");
        let later = Ledger::turn("send", "main", &other, "a later turn");
        assert_eq!(tried(&ledger.left(&[later])), Err("superseded"));
        let newer = Ledger::receipt_row("main", &other, &ledger.paste);
        assert_eq!(tried(&ledger.left(&[newer])), Err("superseded"));
        assert_eq!(tried(&[ledger.record()]), Err("superseded"), "no receipt");
        let mut torn = ledger.left(&[]);
        torn.push("not a row".to_owned());
        assert_eq!(tried(&torn), Err("journal"));
        assert!(!ledger.journal().contains("\"outcome\":\"attempt\""));
    }

    #[test]
    fn a_refusal_and_an_unwritable_outcome_are_said() {
        let ledger = Ledger::new("said");
        let claim = ledger.claimed();
        let by = Presser {
            actor: "lead",
            session: "s",
            target: "tui",
        };
        let mut err = Vec::new();
        let code = refused("tui", &superseded(), " After.", &mut err).expect("written");
        assert_eq!(code, crate::state::EXIT_FAILED);
        let said = String::from_utf8(err).expect("text");
        assert!(
            said.starts_with("ae: resubmit to tui REFUSED — superseded: ")
                && said.ends_with("; nothing was pressed. After.\n"),
            "{said}"
        );
        let mut err = Vec::new();
        assert!(outcome(by, &ledger.seat(), &claim, "submitted", &mut err).expect("written"));
        assert!(err.is_empty());
        assert!(ledger.journal().contains("\"outcome\":\"submitted\""));
        let mut gone = ledger.seat();
        gone.dir = ledger.root.join("absent");
        assert!(!outcome(by, &gone, &claim, "submitted", &mut err).expect("said"));
        let said = String::from_utf8(err).expect("text");
        assert!(said.contains("was not recorded"), "{said}");
    }

    #[test]
    fn a_submitted_notices_record_is_written_as_the_action_it_was() {
        let ledger = Ledger::new("notice");
        let mut claim = ledger.claimed();
        let written = |claim: &Claim| {
            let mut err = Vec::new();
            let code = delivered_notice(claim, "tui", &mut err).expect("written");
            (
                code,
                String::from_utf8(err).expect("text"),
                ledger.journal(),
            )
        };
        let before = ledger.journal();
        // An unconfirmed row already says the action.
        assert_eq!(written(&claim), (0, String::new(), before.clone()));
        let unproven = Ledger::turn(
            "delivery-abandoned",
            "main",
            &ledger.body,
            "refused: notice not proven on screen, nothing submitted (pointer may remain staged in the pane); hello",
        );
        claim.record = (unproven.clone(), event(&unproven));
        let (code, said, after) = written(&claim);
        assert_eq!((code, said), (0, String::new()));
        let added = after.strip_prefix(&before).expect("appended");
        assert!(
            added.contains("\"action\":\"send\"") && added.contains("\"summary\":\"hello\""),
            "{added}"
        );
        claim.record.0 = "not a row".to_owned();
        let (code, said, unchanged) = written(&claim);
        assert_eq!((code, unchanged), (crate::state::EXIT_FAILED, after));
        assert!(said.contains("its send event was not emitted"), "{said}");
    }

    /// Whether a receipt of a stored body of `bytes`, with `pointer`, names what
    /// the delivery recorded as `actor` (and `extra` members) pastes.
    fn named(actor: &str, extra: &str, bytes: usize, pointer: Option<String>) -> bool {
        named_as(actor, extra, bytes, pointer.clone(), pointer)
    }

    /// [`named`], where `pasted` is the pointer ae digested at the paste.
    fn named_as(
        actor: &str,
        extra: &str,
        bytes: usize,
        pointer: Option<String>,
        pasted: Option<String>,
    ) -> bool {
        let body_file = "/s/messages/m.ask.x.txt";
        let record = event(&format!(
            r#"{{"ts":"2026-12-05T00:00:00Z","actor":"{actor}","action":"ask","ref":"ae-1"{extra}}}"#
        ));
        let seat = Seat {
            server: &ServerId::Ambient,
            pane: "%1",
            dir: PathBuf::new(),
            session: record.target_session.value().unwrap_or("s"),
            slot: "main",
            agent: "lead",
        };
        let claim = Claim {
            paste: PasteReceipt {
                pane: "%1".to_owned(),
                server: "/s".to_owned(),
                session_uuid: String::new(),
                start: String::new(),
                identity: String::new(),
                body: "m.ask.x.txt".to_owned(),
                sha256: String::new(),
                action: "ask".to_owned(),
                pointer,
                pointer_sha256: pasted.map(|text| crate::install::sha256_hex(text.as_bytes())),
                mark: String::new(),
            },
            reference: "ae-1".to_owned(),
            body_file: body_file.to_owned(),
            sender: "s".to_owned(),
            sender_dir: PathBuf::from("/s"),
            record: (String::new(), record.clone()),
        };
        names_its_paste(
            &seat,
            &claim,
            InputModel::BorderDelimited,
            &vec![b'x'; bytes],
        )
    }

    #[test]
    fn a_pointer_is_proved_under_the_name_the_delivery_framed_its_sender_as() {
        const LONG: usize = 100_000;
        let composed = |actor: &str| {
            let body_file = Path::new("/s/messages/m.ask.x.txt");
            let dir = Path::new("/s");
            notice::compose("ask", "ae-1", actor, body_file, LONG as u64, "s", "s", dir)
        };
        let relay = r#","relay_origin":"console:local","relay_mode":"ask""#;
        for (actor, extra, framed) in [
            ("tui", "", "tui"),
            (CONSOLE_SINK, "", CONSOLE_DISPLAY),
            (CONSOLE_SINK, relay, ORCHESTRATOR_DISPLAY),
            ("human", "", deliver::UNVERIFIED),
        ] {
            assert!(
                named(actor, extra, LONG, composed(framed)),
                "{actor}{extra}"
            );
            assert!(
                !named(actor, extra, LONG, composed("other")),
                "{actor}{extra}"
            );
            assert!(
                !named(actor, extra, LONG, None),
                "{actor}{extra}: no pointer"
            );
            assert!(named(actor, extra, 8, None), "{actor}{extra}: its own text");
            assert!(!named(actor, extra, 8, composed(framed)), "{actor}{extra}");
        }
        // A pane-less row says `human` where its envelope said unverified: the
        // other canonical pointer is not the one pasted.
        let framed = composed(deliver::UNVERIFIED);
        assert!(!named_as(
            "human",
            "",
            LONG,
            composed("human"),
            framed.clone()
        ));
        assert!(named_as("human", "", LONG, framed.clone(), framed));
        assert!(!named("tui", "", LONG, composed(deliver::UNVERIFIED)));
        assert!(!named(
            CONSOLE_SINK,
            "",
            LONG,
            composed(ORCHESTRATOR_DISPLAY)
        ));
    }

    // Kills: the session of the helper or the target, one at home, another seat or body, `lead` lost.
    #[test]
    fn a_pointer_across_sessions_is_proved_under_the_session_its_row_was_sent_from() {
        const SLOT: &str = r#","actor_slot":"main""#;
        let got = [
            ("lead", "@s:lead", "m", "s", "far"),
            ("lead", "@far:lead", "m", "far", "s"),
            ("lead", "lead", "m", "s", "far"),
            ("@far:lead", "@far:lead", "m", "far", "s"),
            ("lead", "@far:lead", "m", "s", "far"),
            ("lead", "@s:lead", "m", "s", "s"),
            ("lead", "@s:colead", "m", "s", "far"),
            ("lead", "@s:lead", "n", "s", "far"),
        ]
        .map(|(row, name, stem, by, to)| {
            let route = format!(r#"{SLOT},"actor_session":"{by}","target_session":"{to}""#);
            let file = PathBuf::from(format!("/s/messages/{stem}.ask.x.txt"));
            let text = notice::compose("ask", "ae-1", name, &file, 9000, to, "s", Path::new("/s"));
            named(row, &route, 9000, Some(text.expect("SETUP")))
        });
        assert_eq!(got, [true, true, true, true, false, false, false, false]);
    }

    #[test]
    fn a_submitted_notice_is_routed_as_the_deliverys_own_row_routes_it() {
        let routed = |extra: &str| {
            let row = event(&format!(
                r#"{{"ts":"2026-12-05T00:00:00Z","actor":"lead","action":"delivery-abandoned"{extra}}}"#
            ));
            route(&row).map(|cross| (cross.caller.to_owned(), cross.target.to_owned()))
        };
        assert_eq!(
            routed(r#","actor_session":"a","target_session":"b""#),
            Some(("a".to_owned(), "b".to_owned()))
        );
        for within in [
            r#","actor_session":"b","target_session":"b""#,
            r#","actor_session":"a""#,
            r#","target_session":"b""#,
            "",
        ] {
            assert_eq!(routed(within), None, "{within}");
        }
    }
}
