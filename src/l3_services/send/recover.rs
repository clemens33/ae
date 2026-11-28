//! The recovery of the orchestrator's reseat continuation: one Enter for the
//! exact text an earlier cycle pasted and could not submit.
//!
//! The helper call carries no authority of its own. The launch must still owe
//! the claimed continuation, the journal must name the unconfirmed paste and
//! its stored body, and the composer must show that body exactly
//! ([`deliver::recover_staged`]). The row written before the Enter makes it the
//! only one: a later cycle that finds it presses nothing.

use std::io::{self, Write};
use std::path::Path;

use super::{Env, RECOVERY_HELD_MARKER, expectation};
use crate::deliver::{self, Recovery, SubmitState};
use crate::events::Event;
use crate::meta::{self, ContinuationPhase};
use crate::state::EXIT_FAILED;
use crate::store;
use crate::time::Timestamp;
use crate::tracked::{self, EventFields};
use crate::watchdog::{AUTO_RESEAT_NOTICE_ACTION, AUTO_RESEAT_RECOVER_ACTION, WATCHDOG_ACTOR};

/// The stored body's file name of the continuation `(agent, launch, summary)`:
/// its newest row is an unconfirmed paste. `None` where no such paste exists,
/// where one was confirmed since, and where its one Enter is already spent.
fn staged(events: &[Event], (agent, launch, summary): (&str, &str, &str)) -> Option<String> {
    let newest = events.iter().rev().find(|event| {
        event.actor == WATCHDOG_ACTOR
            && event.target.as_deref() == Some(agent)
            && event.reference.as_deref() == Some(launch)
            && matches!(
                event.action.as_str(),
                AUTO_RESEAT_NOTICE_ACTION | AUTO_RESEAT_RECOVER_ACTION
            )
    })?;
    let unconfirmed = tracked::unconfirmed_summary(summary);
    if newest.action != AUTO_RESEAT_NOTICE_ACTION
        || newest.unverifiable.is_some()
        || newest.summary.as_deref() != Some(unconfirmed.as_str())
    {
        return None;
    }
    let name = Path::new(newest.body_file.as_deref()?).file_name()?;
    name.to_str().map(ToOwned::to_owned)
}

/// The stored body `name` in this session's `messages`, or `None`.
fn stored(dir: &Path, name: &str) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;

    let path = dir.join("messages").join(name);
    let bytes = crate::compact::read_body_regular(path.as_os_str().as_bytes())?;
    String::from_utf8(bytes).ok().filter(|body| {
        !body.is_empty() && u64::try_from(body.len()).is_ok_and(|len| len <= deliver::notice::LIMIT)
    })
}

/// The stored body of the continuation `launch` still owes and whose paste is
/// recoverable, with its file name.
fn claimed_body(dir: &Path, agent: &str, launch: &str, summary: &str) -> Option<(String, String)> {
    let owed = meta::read_bytes(dir)
        .ok()
        .and_then(|bytes| meta::reseat_continuation(&bytes))?;
    if owed.launch != launch || owed.phase != ContinuationPhase::Claimed {
        return None;
    }
    let events: Vec<Event> = crate::event_text::read_lines(&store::open(dir).container())
        .into_iter()
        .filter_map(|line| Event::parse_line(&String::from_utf8_lossy(line)).ok())
        .collect();
    let name = staged(&events, (agent, launch, summary))?;
    let body = stored(dir, &name)?;
    Some((name, body))
}

/// The watchdog's row `(action, summary)` about the continuation.
fn row<'a>(
    ts: Timestamp,
    (target, reference): (&'a str, &'a str),
    (action, summary): (&'a str, &'a str),
    body_file: &'a str,
) -> EventFields<'a> {
    EventFields {
        ts,
        actor: WATCHDOG_ACTOR,
        action,
        target,
        reference,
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
        body_file,
    }
}

/// The leg. Exit 0 only once the continuation is journaled as delivered; a
/// [`RECOVERY_HELD_MARKER`] line asks for another cycle, and any other end
/// leaves the composer to the human.
pub(super) fn run(
    dir: &Path,
    target: &str,
    own_session: &str,
    env: &Env,
    now: Timestamp,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let (Some(launch), Some(summary), Ok(Some(seat))) = (
        env.reference.as_deref(),
        env.summary.as_deref(),
        expectation(env),
    ) else {
        writeln!(
            err,
            "ae: {AUTO_RESEAT_RECOVER_ACTION} refused — no continuation named"
        )?;
        return Ok(EXIT_FAILED);
    };
    let (resolved, server) = match tracked::resolve_on(target, own_session, dir) {
        Ok(resolved) => resolved,
        Err(why) => {
            writeln!(err, "{}", why.message())?;
            return Ok(EXIT_FAILED);
        }
    };
    if seat != (resolved.slot.as_str(), launch)
        || !(resolved.session.is_empty() || resolved.session == own_session)
    {
        writeln!(
            err,
            "ae: {AUTO_RESEAT_RECOVER_ACTION} refused — {target} is not its seat"
        )?;
        return Ok(EXIT_FAILED);
    }
    let request = deliver::Request {
        dir,
        server: &server,
        pane: &resolved.pane,
        logged_target: target,
        target_session: own_session,
        pane_slot: &resolved.slot,
        own_session,
        action: AUTO_RESEAT_RECOVER_ACTION,
        reference: launch,
        actor: WATCHDOG_ACTOR,
        body: "",
        shape: deliver::Shape::Send,
        defer: std::time::Duration::ZERO,
        composed: crate::tool::Composed::NONE,
    };
    let Some(_held) = deliver::lock_target(dir, &resolved.pane, std::time::Duration::ZERO) else {
        writeln!(out, "{RECOVERY_HELD_MARKER}")?;
        return Ok(EXIT_FAILED);
    };
    let Some(guard) = tracked::admit_leg(&request, seat, err)? else {
        return Ok(EXIT_FAILED);
    };
    let Some((name, body)) = claimed_body(dir, target, launch, summary) else {
        return Ok(EXIT_FAILED);
    };
    let body_file = dir.join("messages").join(name).display().to_string();
    let spent = (
        AUTO_RESEAT_RECOVER_ACTION,
        "one Enter for the continuation in the composer",
    );
    let event = row(now, (target, launch), spent, &body_file);
    let record = || {
        store::open(dir)
            .append_event(&tracked::event_line(&event))
            .is_ok()
    };
    let submitted = match deliver::recover_staged(&request, &body, &guard, record, err)? {
        Recovery::Held => {
            writeln!(out, "{RECOVERY_HELD_MARKER}")?;
            return Ok(EXIT_FAILED);
        }
        Recovery::Pressed(SubmitState::Submitted) => deliver::DeliveryVerification::Verified,
        Recovery::Pressed(SubmitState::Unknown(why)) => {
            deliver::DeliveryVerification::Unverifiable(why)
        }
        Recovery::Lost | Recovery::Pressed(SubmitState::StillStaged) => return Ok(EXIT_FAILED),
    };
    let sent = (AUTO_RESEAT_NOTICE_ACTION, summary);
    let event = row(now, (target, launch), sent, &body_file);
    let line = tracked::delivery_event_line(&event, submitted, false);
    if let Err(why) = store::open(dir).append_event(&line) {
        writeln!(
            err,
            "ae: {AUTO_RESEAT_NOTICE_ACTION} to {target} was submitted but its event was not emitted: {why}"
        )?;
        return Ok(EXIT_FAILED);
    }
    Ok(0)
}
