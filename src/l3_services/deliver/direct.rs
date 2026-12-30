//! Agent messages to a live Codex conversation. Only the pre-add phase may
//! return to the pane path. A lost answer cannot authorize a second submit.

use super::{DeliveryVerification, Request, Unverifiable, receipt};
use crate::board::{self, LineBody};
use crate::json::{self, Value as V};
use crate::meta::{RecordedConfigHome, RosterEntry};
use crate::refresh_facts::{only, only_str};
use crate::tool::ToolKind;
use crate::tracked::EventFields;
use crate::transport::QueueServer;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Queue {
    server: QueueServer,
    until: Instant,
    id: i64,
}

impl Queue {
    fn connect(binary: &str, home: &Path) -> Option<Self> {
        let mut queue = Self {
            server: QueueServer::open(binary, home).ok()?,
            until: Instant::now() + Duration::from_secs(5),
            id: 0,
        };
        let hello = V::obj([
            (
                "clientInfo",
                V::obj([
                    ("name", V::str("ae")),
                    ("version", V::str(env!("CARGO_PKG_VERSION"))),
                ]),
            ),
            ("capabilities", V::obj([("experimentalApi", V::Bool(true))])),
        ]);
        let answer = queue.call("initialize", hello)?;
        only_str(&answer, "userAgent")?;
        if Path::new(only_str(&answer, "codexHome")?) != home {
            return None;
        }
        queue
            .server
            .write("{\"method\":\"initialized\"}\n", queue.until)?;
        Some(queue)
    }

    fn call(&mut self, method: &str, params: V) -> Option<V> {
        self.id += 1;
        let id = V::Num(self.id);
        let request = V::obj([
            ("id", id.clone()),
            ("method", V::str(method)),
            ("params", params),
        ]);
        self.server.write(&format!("{request}\n"), self.until)?;
        loop {
            let answer = json::parse(&self.server.read(self.until)?).ok()?;
            if only(&answer, "id") == Some(&id) {
                if answer.get("error").is_some() || answer.get("method").is_some() {
                    return None;
                }
                return only(&answer, "result").cloned();
            }
        }
    }

    fn list(&mut self, thread: &str) -> Option<BTreeMap<String, Option<String>>> {
        let result = self.call("thread/queue/list", V::obj([("threadId", V::str(thread))]))?;
        let V::Arr(rows) = only(&result, "data")? else {
            return None;
        };
        let mut clients = BTreeMap::new();
        let mut ids = BTreeSet::new();
        for row in rows {
            let (id, client) = submission(row)?;
            // Client ids from other tools can repeat. Never choose between
            // two submissions claiming the same client id.
            clients
                .entry(client.to_owned())
                .and_modify(|previous| *previous = None)
                .or_insert_with(|| Some(id.to_owned()));
            if !ids.insert(id) {
                return None;
            }
        }
        if only(&result, "nextCursor") != Some(&V::Null) {
            return None;
        }
        Some(clients)
    }

    fn add(&mut self, thread: &str, client: &str, text: &str) -> Option<()> {
        let input = V::obj([
            ("type", V::str("text")),
            ("text", V::str(text)),
            ("text_elements", V::Arr(vec![])),
        ]);
        let result = self.call(
            "thread/queue/add",
            V::obj([
                ("threadId", V::str(thread)),
                ("clientUserMessageId", V::str(client)),
                ("input", V::Arr(vec![input])),
            ]),
        )?;
        let row = only(&result, "queuedSubmission")?;
        let (_, own) = submission(row)?;
        let V::Arr(parts) = only(row, "input")? else {
            return None;
        };
        let [part] = parts.as_slice() else {
            return None;
        };
        (own == client && only_str(part, "type")? == "text" && only_str(part, "text")? == text)
            .then_some(())
    }

    fn delete(&mut self, thread: &str, id: &str) -> bool {
        self.call(
            "thread/queue/delete",
            V::obj([
                ("threadId", V::str(thread)),
                ("queuedSubmissionId", V::str(id)),
            ]),
        )
        .is_some_and(|result| only(&result, "deleted") == Some(&V::Bool(true)))
    }
}

fn submission(row: &V) -> Option<(&str, &str)> {
    let id = only_str(row, "id")?;
    let client = only_str(row, "clientUserMessageId")?;
    (!id.is_empty() && !client.is_empty()).then_some((id, client))
}

struct Target {
    entry: RosterEntry,
    binary: String,
    home: PathBuf,
    thread: String,
    launch: String,
    session_id: String,
}

impl Target {
    fn read(dir: &Path, slot: &str) -> Option<Self> {
        let meta = crate::session::read_meta(dir).ok()?;
        let entry = meta.roster().iter().find(|row| row.slot == slot).cloned()?;
        let seat = crate::run::read_seat(dir, slot, None).ok()?;
        let thread = entry.harness_session.clone()?;
        if seat.tool != ToolKind::queued()
            || seat.recorded_tool != ToolKind::queued()
            || thread.is_empty()
            || seat.harness_session != thread
            || seat.launch_id.is_empty()
        {
            return None;
        }
        let (RecordedConfigHome::Path(home) | RecordedConfigHome::Implicit(home)) =
            &entry.config_home
        else {
            return None;
        };
        let command = crate::launch_cmd::lex_simple_command(seat.command.as_str()).ok()?;
        let binary = crate::launch_cmd::launch_binary(&command).word.to_owned();
        Some(Self {
            binary,
            home: home.clone(),
            entry,
            thread,
            launch: seat.launch_id,
            session_id: meta.session_id()?.to_owned(),
        })
    }

    fn queue(&self) -> Option<(Queue, BTreeMap<String, Option<String>>)> {
        let mut queue = Queue::connect(&self.binary, &self.home)?;
        let rows = queue.list(&self.thread)?;
        Some((queue, rows))
    }
}

fn landed<'a>(event: &'a V, thread: &str) -> Option<&'a str> {
    let payload = only(event, "payload")?;
    let item = only(payload, "item")?;
    if only_str(event, "type")? == "event_msg"
        && only_str(payload, "type")? == "item_completed"
        && only_str(payload, "thread_id")? == thread
        && only_str(item, "type")? == "UserMessage"
    {
        only_str(item, "client_id")
    } else {
        None
    }
}

impl Target {
    fn live(&self, seat: receipt::Seat<'_>) -> Option<receipt::SeatStart> {
        let start = receipt::look(seat).ok()?;
        let meta = crate::session::read_meta(seat.dir).ok()?;
        (start.tool == ToolKind::queued()
            && start.session_uuid == self.session_id
            && meta.launch_id(seat.slot)? == self.launch
            && meta.roster().iter().find(|row| row.slot == seat.slot)? == &self.entry)
            .then_some(start)
    }

    fn cursor(&self) -> Option<board::RolloutCursor> {
        let home = crate::doors::home();
        let cursor = board::rollout_cursor(&self.entry, home.as_deref()).ok()?;
        let (path, metadata) = board::reopen(&cursor, &self.entry, home.as_deref()).ok()?;
        let marker = format!("AE_CODEX_LAUNCH_ID={}", self.launch);
        let mut proved = false;
        // The launch context is near the header. Bound the preflight even for
        // a multi-day conversation whose launch marker is missing.
        board::stream_span(
            &path,
            &metadata,
            0,
            cursor.at.min(4 * 1024 * 1024),
            board::FNV_BASIS,
            &mut |line| {
                if !proved
                    && let LineBody::Full(bytes) = line.body
                    && let Ok(text) = std::str::from_utf8(&bytes)
                {
                    proved = board::codex::developer_record_carries(text, &marker);
                }
            },
        )
        .ok()?;
        proved.then_some(cursor)
    }

    /// One pass for the entire backlog, even when the queue server cannot list.
    fn delivered(&self) -> BTreeSet<String> {
        let home = crate::doors::home();
        let mut seen = BTreeSet::new();
        if let Ok(cursor) = board::rollout_cursor(&self.entry, home.as_deref())
            && let Ok((path, metadata)) = board::reopen(&cursor, &self.entry, home.as_deref())
        {
            let _ = board::stream_transcript(&path, &metadata, 0, board::FNV_BASIS, &mut |line| {
                if let LineBody::Full(bytes) = line.body
                    && let Ok(text) = std::str::from_utf8(&bytes)
                    && text.contains("client_id")
                    && let Ok(event) = json::parse(text)
                    && let Some(client) = landed(&event, &self.thread)
                {
                    seen.insert(client.to_owned());
                }
            });
        }
        seen
    }

    fn arrived(&self, cursor: &board::RolloutCursor, client: &str) -> Option<bool> {
        let home = crate::doors::home();
        let (path, metadata) = board::reopen(cursor, &self.entry, home.as_deref()).ok()?;
        let mut found = false;
        board::stream_transcript(&path, &metadata, cursor.at, board::FNV_BASIS, &mut |line| {
            if let LineBody::Full(bytes) = line.body
                && let Ok(text) = std::str::from_utf8(&bytes)
            {
                found |= json::parse(text)
                    .ok()
                    .is_some_and(|event| landed(&event, &self.thread) == Some(client));
            }
        })
        .ok()?;
        Some(found)
    }
}

fn remember(dir: &Path, request: &Request<'_>, target: &Target, client: &str) -> Option<()> {
    let mut fields = EventFields::new(
        crate::time::Timestamp::now(),
        request.actor,
        "direct-pending",
        &target.entry.name,
        request.reference,
        "",
        request.own_session,
        request.pane_slot,
        request.target_session,
        &target.thread,
        "",
    );
    fields.target_session_id = &target.session_id;
    let line = crate::tracked::event_line_with(
        &fields,
        "",
        &[("target_launch_id", &target.launch), ("outcome", client)],
    );
    crate::store::open(dir).append_event(&line).ok()
}

/// Once add can have reached the server, every exit returns a receipt.
pub(super) fn attempt(request: &Request<'_>, framed: &str) -> Option<DeliveryVerification> {
    let dir = super::target_meta_dir(request);
    let global = crate::config::global_config_of(&dir)?;
    if !crate::features::on(&global, crate::features::Feature::Direct) {
        return None;
    }
    // A named automation also opens asks. Only a physical seat may use the queue.
    let (viewer, _, caller_dir, uuid) = crate::tracked::proven_caller(request.dir).ok()?;
    let caller = crate::session::read_meta(&caller_dir).ok()?;
    if caller.session_id()? != uuid {
        return None;
    }
    let agent = caller
        .roster()
        .iter()
        .find(|row| Some(row.slot.as_str()) == viewer.slot.as_deref())?;
    let sender = crate::tracked::qualified_sender(
        &agent.name,
        viewer.session.as_deref()?,
        request.target_session,
    );
    if request.actor != sender.as_deref().unwrap_or(&agent.name) {
        return None;
    }
    let seat = receipt::Seat {
        server: request.server,
        pane: request.pane,
        dir: &dir,
        session: if request.target_session.is_empty() {
            request.own_session
        } else {
            request.target_session
        },
        slot: request.pane_slot,
    };
    let target = Target::read(&dir, seat.slot)?;
    let start = target.live(seat)?;
    let cursor = target.cursor()?;
    let (mut queue, _) = target.queue()?;
    let client = crate::launch::generate_uuid();
    remember(&dir, request, &target, &client)?;
    if target.live(seat)? != start {
        return None;
    }
    queue.until = Instant::now() + Duration::from_secs(5);
    let accepted = queue.add(&target.thread, &client, framed).is_some();
    let until = Instant::now() + Duration::from_secs(15);
    drop(queue);
    if !accepted {
        return Some(DeliveryVerification::Unverifiable(
            Unverifiable::Unconfirmed,
        ));
    }
    while Instant::now() < until {
        if target.arrived(&cursor, &client) == Some(true)
            && target.live(seat).as_ref() == Some(&start)
        {
            return Some(DeliveryVerification::Verified);
        }
        std::thread::sleep(
            Duration::from_millis(200).min(until.saturating_duration_since(Instant::now())),
        );
    }
    Some(DeliveryVerification::Unverifiable(Unverifiable::Queued))
}

fn resolve(
    dir: &Path,
    target: &Target,
    reference: &str,
    client: &str,
    deleted: bool,
    open: &[&crate::events::Event],
) {
    let result = if deleted {
        "not delivered"
    } else {
        "may still arrive"
    };
    let summary = format!("{} {result}: {reference} {client}", target.entry.name);
    let meta = crate::session::read_meta(dir).ok();
    let lead = meta
        .as_ref()
        .and_then(|meta| meta.roster().iter().find(|entry| entry.slot == "main"))
        .map_or("lead", |seat| seat.name.as_str());
    let session = dir
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default();
    let mut fields = EventFields::new(
        crate::time::Timestamp::now(),
        "ae",
        "direct-cleanup",
        lead,
        reference,
        "",
        session,
        "main",
        session,
        &summary,
        "",
    );
    fields.target_session_id = &target.session_id;
    let store = crate::store::open(dir);
    if store
        .append_event(&crate::tracked::event_line(&fields))
        .is_err()
    {
        eprintln!("ae: {summary}");
    }
    if deleted
        && !reference.is_empty()
        && open.iter().any(|ask| {
            ask.reference.as_deref() == Some(reference)
                && ask.target_slot.value() == Some(&target.entry.slot)
        })
    {
        fields.action = crate::events::RETIRE_REQUEST;
        fields.target_slot = &target.entry.slot;
        fields.target = &target.entry.name;
        let _ = store.append_event(&crate::tracked::event_line(&fields));
    }
}

/// A failed removal never prevents a resume. A missing row can have landed.
pub(crate) fn before_resume(dir: &Path, slot: &str) {
    let Ok(drain) =
        crate::events::EventLog::discover(dir).drain_all(crate::events::Cursor::default())
    else {
        return;
    };
    let mut pending = drain
        .events
        .iter()
        .filter(|row| row.action == "direct-pending" && row.target_slot.value() == Some(slot))
        .peekable();
    if pending.peek().is_none() {
        return;
    }
    let Some(target) = Target::read(dir, slot) else {
        return;
    };
    let mut owned = pending
        .filter(|row| {
            row.target_session_id.value() == Some(&target.session_id)
                && row
                    .target_launch_id
                    .value()
                    .is_some_and(|launch| !launch.is_empty())
                && row.summary.as_deref() == Some(&target.thread)
        })
        .peekable();
    if owned.peek().is_none() {
        return;
    }
    let Some(session) = dir.file_name().and_then(std::ffi::OsStr::to_str) else {
        return;
    };
    let key = crate::events::SessionKey::new(session, &target.session_id);
    let open = crate::requests::ledger::open_requests(&drain.events, key);
    let delivered = target.delivered();
    let mut waiting = owned
        .filter(|row| {
            row.outcome.as_deref().is_some_and(|client| {
                crate::archive::is_canonical_uuid(client) && !delivered.contains(client)
            })
        })
        .peekable();
    if waiting.peek().is_none() {
        return;
    }
    let mut listed = target.queue();
    let mut failed = Vec::new();
    for row in waiting {
        let client = row.outcome.as_deref().unwrap_or_default();
        if let Some((queue, rows)) = &mut listed {
            let Some(id) = rows.remove(client) else {
                continue;
            };
            if let Some(id) = id
                && queue.delete(&target.thread, &id)
            {
                resolve(
                    dir,
                    &target,
                    row.reference.as_deref().unwrap_or_default(),
                    client,
                    true,
                    &open,
                );
                continue;
            }
        }
        let reference = row.reference.as_deref().unwrap_or_default();
        failed.push(format!("{reference} {client}"));
    }
    if !failed.is_empty() {
        resolve(dir, &target, "", &failed.join(", "), false, &open);
    }
}
