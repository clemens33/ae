//! Only the sender holding the message lock can return to typing on a proved refusal.
//! The watchdog and the next start take abandoned locks and never submit anything.
use super::{
    DeliveryVerification as Proof, EventFields, Request, Target, Unverifiable, V, carrier, json,
    only, only_str, receipt,
};
use crate::board::claude::proof;
use crate::events::{Cursor, Event, EventLog, SessionKey};
use crate::store::{self, SourceRead};
use crate::tracked::event_line;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn read(dir: &Path, name: &str, limit: u64) -> Option<String> {
    let SourceRead::Ready(bytes) = store::read_capped_in(dir, name, limit).ok()? else {
        return None;
    };
    String::from_utf8(bytes).ok()
}

fn number(value: &V, key: &str) -> Option<i64> {
    match only(value, key)? {
        V::Num(n) if *n > 0 => Some(*n),
        _ => None,
    }
}

fn current(root: &Path, slot: &str, start: &str) -> Option<String> {
    let record = read(root, slot, 256)?;
    let (own, launch) = record.split_once('\n')?;
    (own == start).then(|| launch.to_owned())
}

fn ready(door: &Path, target: &Target, start: &str) -> Option<i64> {
    let value = json::parse(&read(door, "ready", 4096)?).ok()?;
    let pid = u32::try_from(number(&value, "pid")?).ok()?;
    (carrier::binding(&target.entry.slot, &target.launch, pid) == start
        && only_str(&value, "session")? == target.thread
        && carrier::supported(only_str(&value, "version")?))
    .then(|| number(&value, "generation"))?
}

#[derive(PartialEq, Eq)]
enum Refusal {
    Stale,
    Drop,
}

fn refusal(door: &Path, id: &str) -> Option<Refusal> {
    let receipt = read(&door.join("receipts"), id, 4096)?;
    if receipt.trim_end() == "stale" {
        return Some(Refusal::Stale);
    }
    (!receipt.strip_prefix("drop ")?.trim().is_empty()).then_some(Refusal::Drop)
}

pub(super) fn submit(
    seat: receipt::Seat<'_>,
    target: &Target,
    request: &Request<'_>,
    framed: &str,
    sender: (&str, &str),
) -> Option<Result<Proof, &'static str>> {
    let root = seat.dir.join("direct");
    let start = target.live(seat)?;
    let launch = current(&root, seat.slot, &start.start)?;
    let door = carrier::folder(&root, seat.slot, &launch)?;
    store::prove_real_directory(&door).ok()?;
    let generation = ready(&door, target, &start.start)?;
    let (home, thread) = (&target.home, &target.thread);
    let mut offset = 0;
    if !proof(home, thread, &door, &mut offset, None, false)? {
        return None;
    }
    let head = V::obj([
        ("launch", V::str(&launch)),
        ("conversation", V::str(thread)),
        ("generation", V::Num(generation)),
    ]);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let id = format!("{stamp:020}-{}", crate::launch::generate_uuid());
    let text = format!("{framed}\n⟦ae:direct {id}⟧");
    let _writer = store::lock(&door.join(format!("{id}.lock")), Duration::ZERO).ok()?;
    let key = format!("{launch}:{id}:{offset}:{}", home.to_str()?);
    super::remember(seat.dir, request, target, &key, sender)?;
    let finish = || store::publish_private_in(&door, &id, b"done").ok();
    if ready(&door, target, &start.start) != Some(generation)
        || target.live(seat).as_ref() != Some(&start)
        || current(&root, seat.slot, &start.start).as_ref() != Some(&launch)
    {
        finish()?;
        return Some(Err("the seat or readiness check failed before submission"));
    }
    let file = format!("{id}.msg");
    if store::publish_private_in(
        &door.join("inbox"),
        &file,
        format!("{}\n{text}", head.render()).as_bytes(),
    )
    .is_err()
    {
        finish()?;
        return None;
    }
    let until = Instant::now() + Duration::from_secs(15);
    while Instant::now() < until {
        if proof(home, thread, &door, &mut offset, Some(&text), false) == Some(true) {
            let _ = finish();
            return Some(Ok(Proof::Verified));
        }
        if let Some(reason) = refusal(&door, &id)
            && finish().is_some()
            && std::fs::remove_file(door.join("receipts").join(&id)).is_ok()
        {
            if target.live(seat).as_ref() == Some(&start)
                && current(&root, seat.slot, &start.start).as_ref() == Some(&launch)
                && ready(&door, target, &start.start)
                    .is_some_and(|now| reason == Refusal::Drop || now > generation)
            {
                return None;
            }
            return Some(Err(
                "the conversation changed or the seat could no longer be proved",
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Some(Ok(Proof::Unverifiable(Unverifiable::Queued)))
}

pub(crate) fn settle(dir: &Path, closing: Option<&str>, events: &[Event]) {
    let root = dir.join("direct");
    if store::prove_real_directory(&root).is_err() {
        return;
    }
    let snapshot;
    let rows = if let Some(slot) = closing {
        if !carrier::active(dir, slot) {
            return;
        }
        if store::publish_private_in(&root, slot, b"closed").is_err() {
            return;
        }
        let Ok(all) = EventLog::discover(dir).drain_all(Cursor::default()) else {
            return;
        };
        snapshot = all.events;
        &snapshot
    } else {
        events
    };
    for row in rows {
        if row.action == "direct-pending"
            && closing.is_none_or(|slot| row.target_slot.value() == Some(slot))
        {
            let _ = resolve(dir, &root, row);
        }
    }
}

fn resolve(dir: &Path, root: &Path, row: &Event) -> Option<()> {
    let slot = row.target_slot.value()?;
    let (launch, rest) = row.outcome.as_deref()?.split_once(':')?;
    let (id, anchor) = rest.split_once(':')?;
    let (offset, home) = anchor.split_once(':')?;
    let (stamp, uuid) = id.split_once('-')?;
    if stamp.len() != 20
        || !stamp.bytes().all(|b| b.is_ascii_digit())
        || !crate::archive::is_canonical_uuid(uuid)
    {
        return None;
    }
    let door = carrier::folder(root, slot, launch)?;
    store::prove_real_directory(&door).ok()?;
    let pending = || matches!(store::read_capped_in(&door, id, 8), Ok(SourceRead::Absent));
    if !pending() {
        return None;
    }
    let _writer = store::lock(&door.join(format!("{id}.lock")), Duration::ZERO).ok()?;
    if !pending() {
        return None;
    }
    let meta = crate::session::read_meta(dir).ok()?;
    if meta.session_id()? != row.target_session_id.value()? {
        return None;
    }
    let record = read(root, slot, 256)?;
    let gone = record == "closed" || record.split_once('\n')?.1 != launch;
    let file = format!("{id}.msg");
    let held = read(&door.join("held"), &file, 1 << 22);
    if let Some((_, text)) = held.as_deref().and_then(|body| body.split_once('\n')) {
        let account = Path::new(home);
        if account.is_absolute()
            && text.ends_with(&format!("⟦ae:direct {id}⟧"))
            && proof(
                account,
                row.summary.as_deref()?,
                &door,
                &mut offset.parse().ok()?,
                Some(text),
                true,
            ) == Some(true)
        {
            return store::publish_private_in(&door, id, b"done").ok();
        }
    }
    let untouched = gone && read(&door.join("inbox"), &file, 1 << 22).is_some();
    let lost = untouched || refusal(&door, id).is_some();
    if gone || lost {
        report(dir, row, id, lost)?;
        store::publish_private_in(&door, id, b"done").ok()?;
    }
    Some(())
}

fn report(dir: &Path, row: &Event, id: &str, lost: bool) -> Option<()> {
    let session = row
        .actor_session
        .value()
        .filter(|s| crate::config::is_session_name(s))?;
    let sender = dir.parent()?.join(session);
    let _peer = store::binding::peer(&sender);
    let meta = crate::session::read_meta(&sender).ok()?;
    if meta.session_id()? != row.actor_session_id.value()? {
        return None;
    }
    let agent = meta
        .roster()
        .iter()
        .find(|e| Some(e.slot.as_str()) == row.actor_slot.value())
        .or_else(|| meta.roster().iter().find(|e| e.slot == "main"))?;
    let result = if lost { "not delivered" } else { "uncertain" };
    let reference = row.reference.as_deref().unwrap_or_default();
    let summary = format!("{result}: {reference} {id}");
    let mut fields = EventFields::new(
        crate::time::Timestamp::now(),
        "ae",
        "direct-cleanup",
        &agent.name,
        reference,
        "",
        session,
        &agent.slot,
        session,
        &summary,
        "",
    );
    fields.target_session_id = meta.session_id()?;
    let source = SessionKey::new(session, fields.target_session_id);
    let target = SessionKey::new(row.target_session.value()?, row.target_session_id.value()?);
    // Release one journal before taking the next. On retry each fold sees its own closure.
    for (path, key) in [(sender.as_path(), source), (dir, target)] {
        let journal = store::open(path).hold_events_for(Duration::ZERO).ok()?;
        let SourceRead::Ready(bytes) = journal.read() else {
            return None;
        };
        let prior = EventLog::parse_bytes(&bytes, Cursor::default()).events;
        if path == sender
            && !prior
                .iter()
                .any(|e| e.action == "direct-cleanup" && e.summary.as_deref() == Some(&summary))
        {
            journal.append_event(&event_line(&fields)).ok()?;
        }
        if !lost || reference.is_empty() {
            break;
        }
        if let Some(open) = crate::requests::ledger::open_requests(&prior, key)
            .into_iter()
            .find(|ask| {
                ask.reference.as_deref() == Some(reference)
                    && crate::requests::ledger::dropped_by_retire(ask, row)
            })
        {
            let close = EventFields {
                action: crate::events::RETIRE_REQUEST,
                target: open.target.as_deref()?,
                target_slot: open.target_slot.value()?,
                target_session: open.target_session.value().unwrap_or(key.name),
                target_session_id: open.target_session_id.value().unwrap_or_default(),
                ..fields
            };
            journal.append_event(&event_line(&close)).ok()?;
        }
        if path == dir {
            break;
        }
    }
    Some(())
}
