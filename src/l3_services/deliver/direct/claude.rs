//! Only the sender holding the message lock can return to typing on a proved refusal.
//! The watchdog and the next start take abandoned locks and never submit anything.
use super::{
    DeliveryVerification as Proof, EventFields, Request, Target, Unverifiable, V, carrier, json,
    only, only_str, receipt,
};
use crate::board::claude::proof;
use crate::events::{Cursor, Event, EventLog, SessionKey};
use crate::inventory::{self, MetaRead, Roots};
use crate::store::{self, SourceRead};
use crate::tracked::event_line;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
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

#[derive(Clone, Copy, PartialEq, Eq)]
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

/// The mod takes a message when it moves it to `held`. A stale refusal follows
/// that move at once, so only a claim that stood one second is the client's.
fn taken(door: &Path, file: &str, since: &mut Option<Instant>) -> bool {
    if since.is_none() && read(&door.join("held"), file, 1 << 22).is_some() {
        *since = Some(Instant::now());
    }
    since.is_some_and(|at| at.elapsed() >= Duration::from_secs(1))
}

pub(super) fn submit(
    seat: receipt::Seat<'_>,
    target: &Target,
    request: &Request<'_>,
    framed: &str,
    sender: (&str, &str),
    start: &receipt::SeatStart,
) -> Option<Result<Proof, &'static str>> {
    let root = seat.dir.join("direct");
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
        || target.live(seat).as_ref() != Some(start)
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
    let mut entered = || proof(home, thread, &door, &mut offset, Some(&text), false) == Some(true);
    let until = Instant::now() + Duration::from_secs(15);
    let mut since = None;
    while Instant::now() < until {
        if entered() {
            let _ = finish();
            return Some(Ok(Proof::Verified));
        }
        let refused = refusal(&door, &id);
        if let Some(reason) = refused
            && finish().is_some()
            && std::fs::remove_file(door.join("receipts").join(&id)).is_ok()
        {
            if target.live(seat).as_ref() == Some(start)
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
        // Leave early only when the client holds the text and will read it: the
        // same start runs a turn now. The row stays pending for the watchdog.
        if refused.is_none()
            && taken(&door, &file, &mut since)
            && super::super::running_claude(request)
            && target.live(seat).as_ref() == Some(start)
        {
            // The text can have entered or been refused while the screen was read.
            if entered() {
                let _ = finish();
                return Some(Ok(Proof::Verified));
            } else if refusal(&door, &id).is_none() {
                return Some(Ok(Proof::Unverifiable(Unverifiable::Held)));
            }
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
        report(dir, row, id, lost, Instant::now())?;
        store::publish_private_in(&door, id, b"done").ok()?;
    }
    Some(())
}

// A rename moves the directory before it publishes the old name as an alias.
// Only a complete inventory can prove that the original sender is gone.
fn sender_path(dir: &Path, old: &str, uuid: &str) -> io::Result<Option<PathBuf>> {
    let named = dir.with_file_name(old);
    if store::prove_real_directory(&named).is_ok() {
        match crate::session::read_meta(&named) {
            Ok(meta) if meta.session_id() == Some(uuid) => return Ok(Some(named)),
            Err(why) if why.kind() != ErrorKind::NotFound => return Err(why),
            _ => {}
        }
    }
    let home = Roots::home_of(dir).ok_or(ErrorKind::InvalidInput)?;
    let scan = inventory::durable_meta_records(&Roots::under(home));
    let mut complete = scan.incomplete.is_empty();
    for record in scan.records {
        if let Some(meta) = record.snapshot.meta
            && meta.session_id() == Some(uuid)
        {
            return Ok(Some(record.path));
        }
        complete &= record.meta_read != MetaRead::Unreadable;
    }
    if complete {
        Ok(None)
    } else {
        Err(ErrorKind::WouldBlock.into())
    }
}

fn cleanup_line(
    row: &Event,
    prior: &[Event],
    fields: &EventFields<'_>,
    id: &str,
    owed: bool,
) -> String {
    let slot = fields.target_slot;
    let reason = if owed
        && row.actor_slot.value() == Some(slot)
        && row.actor.rsplit(':').next() == Some(fields.target)
        && !prior
            .iter()
            .any(|e| e.action == "retire" && e.target_slot.value() == Some(slot) && e.ts >= row.ts)
    {
        row.reason.as_deref().unwrap_or_default()
    } else {
        ""
    };
    crate::tracked::event_line_with(fields, "", &[("outcome", id), ("reason", reason)])
}

pub(super) fn report(dir: &Path, row: &Event, id: &str, lost: bool, until: Instant) -> Option<()> {
    let old = row
        .actor_session
        .value()
        .filter(|s| crate::config::is_session_name(s))?;
    let uuid = row.actor_session_id.value()?;
    let local = uuid == row.target_session_id.value()?;
    let sender = if local {
        Some(dir.to_path_buf())
    } else {
        sender_path(dir, old, uuid).ok()?
    };
    let _peer = sender.as_deref().and_then(store::binding::peer);
    let meta;
    let (session, name, slot) = if let Some(path) = &sender {
        meta = crate::session::read_meta(path).ok()?;
        if meta.session_id()? != uuid {
            return None;
        }
        let roster = meta.roster();
        let agent = roster
            .iter()
            .find(|e| Some(e.slot.as_str()) == row.actor_slot.value())
            .or_else(|| roster.iter().find(|e| e.slot == "main"))?;
        (
            path.file_name()?.to_str()?,
            agent.name.as_str(),
            agent.slot.as_str(),
        )
    } else {
        (old, "", "")
    };
    let reference = row.reference.as_deref().unwrap_or_default();
    let deleted = row.outcome.as_deref() == Some(id);
    let result = if lost { "not delivered" } else { "uncertain" };
    let summary = if deleted {
        format!("{} {result}: {reference} {id}", row.target.as_deref()?)
    } else {
        format!("{result}: {reference} {id}")
    };
    let mut fields = EventFields::new(
        crate::time::Timestamp::now(),
        "ae",
        "direct-cleanup",
        name,
        reference,
        "",
        session,
        slot,
        session,
        &summary,
        "",
    );
    fields.target_session_id = uuid;
    let source = SessionKey::new(session, fields.target_session_id);
    let target = SessionKey::new(row.target_session.value()?, row.target_session_id.value()?);
    // Release one journal before taking the next. On retry each fold sees its own closure.
    let notify = (sender.as_deref().unwrap_or(dir), source, true);
    // A Codex delete leaves no inbox file for the next drain. Keep the
    // recipient's proof as well, even for an untracked cross-session send.
    let retire = (lost && !local && (deleted && sender.is_some() || !reference.is_empty()))
        .then_some((dir, target, deleted));
    for (path, key, announce) in std::iter::once(notify).chain(retire) {
        let wait = until.saturating_duration_since(Instant::now());
        let journal = store::open(path).hold_events_for(wait).ok()?;
        let SourceRead::Ready(bytes) = journal.read() else {
            return None;
        };
        let prior = EventLog::parse_bytes(&bytes, Cursor::default()).events;
        if announce
            && !prior
                .iter()
                .any(|e| e.action == "direct-cleanup" && e.summary.as_deref() == Some(&summary))
        {
            let owed = lost && sender.as_deref() == Some(path);
            let line = cleanup_line(row, &prior, &fields, id, owed);
            journal.append_event(&line).ok()?;
        }
        if !lost || !row.direct_opener || reference.is_empty() {
            continue;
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
    }
    Some(())
}
