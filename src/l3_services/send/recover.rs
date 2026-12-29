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
use crate::store::{self, SourceRead};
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
    String::from_utf8(bytes)
        .ok()
        .filter(|body| !body.is_empty())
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
    let journal = store::open(dir).container();
    let events = parsed(&journal);
    let name = staged(&events, (agent, launch, summary))?;
    let body = stored(dir, &name)?;
    Some((name, body))
}

/// The rows of `journal` that read as events.
fn parsed(journal: &[u8]) -> Vec<Event> {
    crate::event_text::read_lines(journal)
        .into_iter()
        .filter_map(|line| Event::parse_line(&String::from_utf8_lossy(line)).ok())
        .collect()
}

/// Why the row that spends the one Enter was not written.
enum Unspent {
    /// The journal cannot take a row that stands alone now: ask again.
    Journal(&'static str),
    /// The paste `name` is no longer the recoverable one.
    Moved,
}

/// Whether `journal`, read under its own lock, still names the paste `name` as
/// the recoverable one, and ends where the next row starts.
fn spendable(
    journal: SourceRead,
    (agent, launch, summary): (&str, &str, &str),
    name: &str,
) -> Result<(), Unspent> {
    let SourceRead::Ready(bytes) = journal else {
        return Err(Unspent::Journal("could not be read"));
    };
    if !bytes.ends_with(b"\n") {
        return Err(Unspent::Journal("does not end at a record boundary"));
    }
    if staged(&parsed(&bytes), (agent, launch, summary)).as_deref() == Some(name) {
        Ok(())
    } else {
        Err(Unspent::Moved)
    }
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

/// Spend the one Enter on `event`'s row: read, judged and appended under one
/// hold, so the row stands alone and is readable before the key, or there is
/// no key.
fn spend(
    dir: &Path,
    event: &EventFields<'_>,
    claim: (&str, &str, &str),
    name: &str,
) -> Result<(), Unspent> {
    let line = tracked::event_line(event);
    store::open(dir)
        .append_event_decided(|journal| spendable(journal, claim, name).map(|()| line))
        .unwrap_or(Err(Unspent::Journal("could not be written")))
}

fn admission(dir: &Path, err: &mut impl Write) -> io::Result<Option<store::binding::Scope>> {
    let scope = store::binding::begin(dir);
    if !store::binding::received() || !store::binding::matches_origin(dir) {
        writeln!(
            err,
            "ae: {AUTO_RESEAT_RECOVER_ACTION} refused because the producer session changed before recovery"
        )?;
        return Ok(None);
    }
    Ok(Some(scope))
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
    let Some(_scope) = admission(dir, err)? else {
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
        target_session: &resolved.session,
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
    let path = dir.join("messages").join(&name);
    let body_file = path.display().to_string();
    let spent = (
        AUTO_RESEAT_RECOVER_ACTION,
        "one Enter for the continuation in the composer",
    );
    let event = row(now, (target, launch), spent, &body_file);
    let mut unspent = None;
    let record = || {
        if !store::binding::matches_origin(dir) {
            return Err(Recovery::Lost);
        }
        spend(dir, &event, (target, launch, summary), &name).map_err(|why| match why {
            Unspent::Moved => Recovery::Lost,
            Unspent::Journal(why) => {
                unspent = Some(why);
                Recovery::Held
            }
        })
    };
    let stored = (path.as_path(), body.as_str());
    let recovered = deliver::recover_staged(
        &request,
        AUTO_RESEAT_NOTICE_ACTION,
        stored,
        &guard,
        record,
        err,
    )?;
    finish(
        dir,
        &row(
            now,
            (target, launch),
            (AUTO_RESEAT_NOTICE_ACTION, summary),
            &body_file,
        ),
        recovered,
        unspent,
        out,
        err,
    )
}

fn finish(
    dir: &Path,
    landed: &EventFields<'_>,
    recovered: Recovery,
    unspent: Option<&str>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<u8> {
    let target = landed.target;
    if matches!(recovered, Recovery::Held | Recovery::Lost) && !store::binding::matches_origin(dir)
    {
        writeln!(
            err,
            "ae: {AUTO_RESEAT_RECOVER_ACTION} stopped because the original session could not be proved, so no Enter was sent"
        )?;
        return Ok(EXIT_FAILED);
    }
    let submitted = match recovered {
        Recovery::Held => {
            if let Some(why) = unspent {
                writeln!(
                    err,
                    "ae: {AUTO_RESEAT_RECOVER_ACTION} of {target} HELD — its journal {why}; no Enter was sent. The next cycle asks again."
                )?;
            }
            writeln!(out, "{RECOVERY_HELD_MARKER}")?;
            return Ok(EXIT_FAILED);
        }
        Recovery::Pressed(SubmitState::Submitted) => deliver::DeliveryVerification::Verified,
        Recovery::Pressed(SubmitState::Unknown(why)) => {
            deliver::DeliveryVerification::Unverifiable(why)
        }
        Recovery::Lost | Recovery::Pressed(SubmitState::StillStaged) => return Ok(EXIT_FAILED),
    };
    record_landed(dir, landed, submitted, err)
}

/// The row of a submitted continuation, and the leg's exit.
fn record_landed(
    dir: &Path,
    event: &EventFields<'_>,
    submitted: deliver::DeliveryVerification,
    err: &mut impl Write,
) -> io::Result<u8> {
    let line = tracked::delivery_event_line(event, submitted, false);
    if let Err(why) = store::open(dir).append_event(&line) {
        writeln!(
            err,
            "ae: {AUTO_RESEAT_NOTICE_ACTION} to {} was submitted but its event was not emitted: {why}",
            event.target
        )?;
        return Ok(EXIT_FAILED);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::{Unspent, spendable, staged};
    use crate::events::Event;
    use crate::store::SourceRead;
    use crate::time::Timestamp;
    use crate::tracked;
    use crate::watchdog::{AUTO_RESEAT_NOTICE_ACTION, AUTO_RESEAT_RECOVER_ACTION};

    const LAUNCH: &str = "11111111-1111-4111-8111-111111111111";

    fn event(target: &str, action: &str, summary: &str) -> Event {
        let fields = super::row(
            Timestamp::from_epoch(1),
            (target, LAUNCH),
            (action, summary),
            "/any/where/messages/body.txt",
        );
        Event::parse_line(tracked::event_line(&fields).trim_end()).expect("a written row parses")
    }

    #[test]
    fn chatlag_the_one_enter_is_spent_only_in_a_journal_that_takes_a_row_of_its_own() {
        let notice = tracked::event_line(&super::row(
            Timestamp::from_epoch(1),
            ("lead", LAUNCH),
            (
                AUTO_RESEAT_NOTICE_ACTION,
                &tracked::unconfirmed_summary("moved"),
            ),
            "/any/where/messages/body.txt",
        ));
        let ready = |text: &str| SourceRead::Ready(text.as_bytes().to_vec());
        let of = |read| spendable(read, ("lead", LAUNCH, "moved"), "body.txt");
        assert!(of(ready(&notice)).is_ok());
        for torn in [format!("{notice}{{\"ts\":"), notice.trim_end().to_owned()] {
            assert!(matches!(
                of(ready(&torn)),
                Err(Unspent::Journal("does not end at a record boundary"))
            ));
        }
        for unread in [
            SourceRead::Absent,
            SourceRead::Invalid("a FIFO".to_owned()),
            SourceRead::Unreadable("denied".to_owned()),
        ] {
            assert!(matches!(
                of(unread),
                Err(Unspent::Journal("could not be read"))
            ));
        }
        let spent = tracked::event_line(&super::row(
            Timestamp::from_epoch(2),
            ("lead", LAUNCH),
            (AUTO_RESEAT_RECOVER_ACTION, "one Enter"),
            "/any/where/messages/body.txt",
        ));
        assert!(matches!(
            of(ready(&format!("{notice}{spent}"))),
            Err(Unspent::Moved)
        ));
        let other = spendable(ready(&notice), ("lead", LAUNCH, "moved"), "another.txt");
        assert!(matches!(other, Err(Unspent::Moved)));
    }

    #[test]
    fn only_the_newest_unconfirmed_paste_of_this_launch_names_a_body() {
        let pasted = tracked::unconfirmed_summary("moved");
        let notice = |summary: &str| event("lead", AUTO_RESEAT_NOTICE_ACTION, summary);
        let spent = || event("lead", AUTO_RESEAT_RECOVER_ACTION, "one Enter");
        let body = Some("body.txt".to_owned());
        let of = |events: &[Event]| staged(events, ("lead", LAUNCH, "moved"));
        assert_eq!(of(&[notice(&pasted)]), body);
        assert_eq!(of(&[notice("moved"), notice(&pasted)]), body);
        assert_eq!(
            of(&[
                notice(&pasted),
                event("other", AUTO_RESEAT_NOTICE_ACTION, "moved")
            ]),
            body
        );
        for events in [
            vec![],
            vec![notice("moved")],
            vec![notice(&pasted), notice("moved")],
            vec![notice(&pasted), spent()],
            vec![notice(&tracked::unconfirmed_summary("[unproved] moved"))],
            vec![spent()],
            vec![notice(&tracked::unconfirmed_summary("another"))],
            vec![event("other", AUTO_RESEAT_NOTICE_ACTION, &pasted)],
        ] {
            assert_eq!(of(&events), None, "{events:?}");
        }
        let other = "22222222-2222-4222-8222-222222222222";
        assert_eq!(staged(&[notice(&pasted)], ("lead", other, "moved")), None);
        let mut foreign = notice(&pasted);
        "human".clone_into(&mut foreign.actor);
        assert_eq!(of(&[foreign]), None);
        let mut unread = notice(&pasted);
        unread.unverifiable = Some("unreadable".to_owned());
        assert_eq!(of(&[unread]), None);
        let mut bodyless = notice(&pasted);
        bodyless.body_file = None;
        assert_eq!(of(&[bodyless]), None);
    }
}
