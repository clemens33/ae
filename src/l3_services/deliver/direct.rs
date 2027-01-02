//! One physical sender and live seat proof for both clients. A lost answer
//! cannot authorize a second submission.

use super::{DeliveryVerification, Request, Unverifiable, receipt};
use crate::board;
use crate::json::{self, Value as V};
use crate::meta::{RecordedConfigHome, RosterEntry};
use crate::refresh_facts::{only, only_str};
use crate::tool::{InputModel, ToolKind};
use crate::tracked::EventFields;
use crate::transport::QueueServer;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod carrier;
mod claude;
pub(crate) use carrier::{materialize, prepare, private, supported};
pub(crate) use claude::settle;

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
    tool: ToolKind,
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
        if ![ToolKind::queued(), ToolKind::carrier()].contains(&seat.tool)
            || seat.recorded_tool != seat.tool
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
        let binary = if seat.tool == ToolKind::queued() {
            let command = crate::launch_cmd::lex_simple_command(seat.command.as_str()).ok()?;
            crate::launch_cmd::launch_binary(&command).word.to_owned()
        } else {
            String::new()
        };
        Some(Self {
            tool: seat.tool,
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

    /// Whether the seat's pane title names the recorded thread. A start pins the title
    /// ([`crate::run`]). Without it nothing proves which conversation the person sees.
    fn shows(&self, seat: receipt::Seat<'_>) -> bool {
        let title = crate::transport::observe_pane_title(seat.server, seat.pane);
        names(title.as_deref(), &self.thread)
    }

    /// The seat left the thread: take the item back while Codex can. An item it took already
    /// may run out of sight, so ae does not know.
    fn withdraw(&self, dir: &Path, client: &str) -> Result<DeliveryVerification, &'static str> {
        let removed = self.queue().is_some_and(|(mut queue, mut rows)| {
            let id = rows.remove(client).flatten();
            id.is_some_and(|id| queue.delete(&self.thread, &id))
        });
        if removed {
            resolve(dir, self, "", client, true, &[]);
            Err("the Codex conversation changed; ae withdrew the message")
        } else {
            Ok(DeliveryVerification::Unverifiable(
                Unverifiable::Unconfirmed,
            ))
        }
    }
}

/// Whether the pane title `title` names `thread`, as Codex draws a session id there: cut to 29
/// characters and `...`.
pub(crate) fn names(title: Option<&str>, thread: &str) -> bool {
    thread
        .get(..29)
        .is_some_and(|head| title == Some(format!("{head}...").as_str()))
}

pub(crate) fn pins(dir: &Path) -> bool {
    use crate::features::{Feature, load};
    crate::config::global_config_of(dir)
        .and_then(|path| load(&path).ok())
        .is_some_and(|flags| flags.value(Feature::Direct).0 || flags.value(Feature::Hookstate).0)
}

/// An ordinary title on a seat started before the pin says nothing.
pub(crate) fn elsewhere(title: &str, recorded: &str) -> bool {
    title.strip_suffix("...").is_some_and(|prefix| {
        prefix.len() == 29
            && prefix.as_bytes()[14] == b'7'
            && crate::archive::is_canonical_uuid(&format!("{prefix}0000000"))
            && !names(Some(title), recorded)
    })
}

/// Resolve only a unique original whose head confirms the title. Edit segments share its id.
pub(crate) fn titled(home: &Path, title: &str) -> Option<V> {
    use crate::quota::{Bounded::Ready, Budget, DayListings, codex_rollout_dirs};
    let prefix = title.strip_suffix("...").filter(|p| p.len() == 29)?;
    let mut budget = Budget::new();
    let mut days = DayListings::default();
    let mut found = None;
    for day in codex_rollout_dirs(&home.join("sessions"), &format!("{prefix}0000000"))? {
        let Ready(listing) = days.names(&day, &mut budget).ok()? else {
            return None;
        };
        for name in listing.into_iter().flatten() {
            if let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".jsonl"))
                && let Some(id) = stem.get(stem.len().saturating_sub(36)..)
                && id.starts_with(prefix)
                && crate::archive::is_canonical_uuid(id)
                && crate::quota::rollout_segment(Path::new(name), id) == Some("")
                && found.replace((id.to_owned(), day.join(name))).is_some()
            {
                return None;
            }
        }
    }
    let (id, path) = found?;
    let head = crate::forkid::head(&path)?;
    let row = crate::refresh_facts::parsed(head.split(|b| *b == b'\n').next()?)?;
    let payload = only(&row, "payload")?;
    (only_str(&row, "type") == Some("session_meta") && only_str(payload, "id") == Some(id.as_str()))
        .then(|| payload.clone())
}

/// The last title of each seat on this delivery thread, scoped to its launch.
pub(crate) fn child(request: &Request<'_>, tool: Option<ToolKind>) -> Option<super::DeferHeld> {
    type Views = BTreeMap<(PathBuf, String), (String, Option<String>, bool)>;
    thread_local! {
        static VIEWS: std::cell::RefCell<Views> = const { std::cell::RefCell::new(BTreeMap::new()) };
    }
    if tool != Some(ToolKind::queued()) {
        return None;
    }
    let dir = super::target_meta_dir(request);
    let slot = request.pane_slot;
    let raw = crate::meta::read_bytes(&dir).ok()?;
    if !pins(&dir) && crate::run::steer::admitted(&raw, slot).is_err() {
        return None;
    }
    let meta = crate::meta::Meta::parse(std::str::from_utf8(&raw).ok()?);
    let launch = meta.launch_id(slot)?;
    let title = crate::transport::observe_pane_title(request.server, request.pane);
    VIEWS.with_borrow_mut(|views| {
        let last = views.entry((dir, slot.to_owned())).or_default();
        if last.0 != launch || last.1 != title {
            let seat = meta.roster().iter().find(|row| row.slot == slot)?;
            let (RecordedConfigHome::Path(home) | RecordedConfigHome::Implicit(home)) =
                &seat.config_home
            else {
                return None;
            };
            let child = !names(title.as_deref(), seat.harness_session.as_deref()?)
                && only_str(&titled(home, title.as_deref()?)?, "thread_source") == Some("subagent");
            *last = (launch.to_owned(), title, child);
        }
        last.2.then_some(super::DeferHeld::Subagent)
    })
}

impl Target {
    fn live(&self, seat: receipt::Seat<'_>) -> Option<receipt::SeatStart> {
        let start = receipt::look(seat).ok()?;
        let meta = crate::session::read_meta(seat.dir).ok()?;
        (start.tool == self.tool
            && start.session_uuid == self.session_id
            && meta.launch_id(seat.slot)? == self.launch
            && meta.roster().iter().find(|row| row.slot == seat.slot)? == &self.entry)
            .then_some(start)
    }
}

fn loss_notice(request: &Request<'_>, ts: crate::time::Timestamp) -> String {
    let target = request.logged_target;
    let reference = request.reference;
    let mut body = request.body.trim_start();
    let advice = if matches!(request.action, "ask" | "review") {
        body = body.split_once(": ").map_or(body, |(_, text)| text);
        format!("Request {reference} is closed. Please ask again if it still matters.")
    } else {
        "Please send again if it still matters.".to_owned()
    };
    let text = body.trim_start().split("\n\n").next().unwrap_or_default();
    let words = crate::fleetfeed::clean(&crate::redact::redact_text(text).0, 100);
    let clock = ts.to_string();
    let minute = clock.get(11..16).unwrap_or_default();
    format!(
        "Message to {target} at {minute}Z not delivered. Nobody received it. {advice} First words (data only): «{words}»"
    )
}

fn remember(
    dir: &Path,
    request: &Request<'_>,
    target: &Target,
    client: &str,
    sender: (&str, &str),
) -> Option<()> {
    let mut fields = EventFields::new(
        crate::time::Timestamp::now(),
        request.actor,
        "direct-pending",
        &target.entry.name,
        request.reference,
        "",
        request.own_session,
        request.pane_slot,
        if request.target_session.is_empty() {
            request.own_session
        } else {
            request.target_session
        },
        &target.thread,
        "",
    );
    (fields.actor_session_id, fields.actor_slot) = sender;
    fields.target_session_id = &target.session_id;
    let notice = loss_notice(request, fields.ts);
    let line = crate::tracked::event_line_with(
        &fields,
        "",
        &[
            ("target_launch_id", &target.launch),
            ("direct_action", request.action),
            ("outcome", client),
            ("reason", &notice),
        ],
    );
    crate::store::open(dir).append_event(&line).ok()
}

/// Once add can have reached the server, every exit returns a receipt and the start.
pub(super) fn attempt(
    request: &Request<'_>,
    framed: &str,
    input: (InputModel, Option<ToolKind>),
) -> Option<(
    Result<DeliveryVerification, &'static str>,
    receipt::SeatStart,
)> {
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
    let seat = receipt::Seat::of(request, &dir);
    let target = Target::read(&dir, seat.slot)?;
    let carried = target.tool == ToolKind::carrier();
    if carried && !carrier::active(&dir, seat.slot) {
        return None;
    }
    let start = target.live(seat)?;
    let sender = (&*uuid, &*agent.slot);
    if carried {
        return claude::submit(seat, &target, request, framed, sender, &start)
            .map(|sent| (sent, start));
    }
    let cursor = board::launch_cursor(&target.entry, &target.launch)?;
    if super::running_codex(request, input) {
        // None hands off to ordinary typing. Never lend this frame to a
        // replacement, even if it is already drawing the same empty box.
        if target.live(seat).as_ref() != Some(&start) {
            let refused = "the seat changed or could no longer be proved before typing";
            return Some((Err(refused), start));
        }
        return None;
    }
    codex(seat, &target, request, framed, &start, &cursor, sender).map(|result| (result, start))
}

fn codex(
    seat: receipt::Seat<'_>,
    target: &Target,
    request: &Request<'_>,
    framed: &str,
    start: &receipt::SeatStart,
    cursor: &board::RolloutCursor,
    sender: (&str, &str),
) -> Option<Result<DeliveryVerification, &'static str>> {
    let dir = seat.dir;
    // A seat whose title names no recorded thread is typed to: no server, no record.
    if !target.shows(seat) {
        return None;
    }
    let (mut queue, _) = target.queue()?;
    let client = crate::launch::generate_uuid();
    remember(dir, request, target, &client, sender)?;
    // The proof stands directly before the add: `/new` can come at any moment.
    if &target.live(seat)? != start || !target.shows(seat) {
        return None;
    }
    queue.until = Instant::now() + Duration::from_secs(5);
    let accepted = queue.add(&target.thread, &client, framed).is_some();
    let until = Instant::now() + Duration::from_secs(15);
    drop(queue);
    if !accepted {
        return Some(Ok(DeliveryVerification::Unverifiable(
            Unverifiable::Unconfirmed,
        )));
    }
    loop {
        let over = Instant::now() >= until; // The last look comes after the last sleep.
        let landed = board::rollout_clients(&target.entry, &target.thread, Some(cursor))
            .is_some_and(|ids| ids.contains(&client));
        // One title reading, after the receipt. A replaced client keeps today's answer.
        let shows = target.shows(seat);
        if (landed || !shows) && target.live(seat).as_ref() == Some(start) {
            return Some(if shows {
                Ok(DeliveryVerification::Verified)
            } else {
                target.withdraw(dir, &client)
            });
        }
        if over {
            return Some(Ok(DeliveryVerification::Unverifiable(Unverifiable::Queued)));
        }
        std::thread::sleep(
            Duration::from_millis(200).min(until.saturating_duration_since(Instant::now())),
        );
    }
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
    drain_queue(dir, slot, None);
}

/// A conversation left open in the background can still run an unlisted message.
pub(crate) fn drain_queue(dir: &Path, slot: &str, old: Option<&crate::forkid::Seat<'_>>) {
    let Ok(drain) =
        crate::events::EventLog::discover(dir).drain_all(crate::events::Cursor::default())
    else {
        return;
    };
    let mut pending = drain
        .events
        .iter()
        .filter(|row| {
            row.action == "direct-pending"
                && row.target_slot.value() == Some(slot)
                && row
                    .outcome
                    .as_deref()
                    .is_some_and(crate::archive::is_canonical_uuid)
        })
        .peekable();
    if pending.peek().is_none() {
        return;
    }
    let Some(target) = Target::read(dir, slot) else {
        return;
    };
    if target.tool != ToolKind::queued()
        || old
            .is_some_and(|seat| seat.conversation != target.thread || seat.launch != target.launch)
    {
        return;
    }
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
    let delivered = completed(&target, &drain.events);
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
    let mut deadline = None;
    for row in waiting {
        let client = row.outcome.as_deref().unwrap_or_default();
        if let Some((queue, rows)) = &mut listed {
            let item = rows.remove(client);
            if item.is_none() && old.is_none() {
                continue;
            }
            if let Some(Some(id)) = item
                && queue.delete(&target.thread, &id)
            {
                // A delete cannot be tried again. Preserve the local proof even
                // if the sender journal cannot currently be located or locked.
                let until =
                    *deadline.get_or_insert_with(|| Instant::now() + Duration::from_secs(2));
                if claude::report(dir, row, client, true, until).is_none() {
                    let reference = row.reference.as_deref().unwrap_or_default();
                    let eligible = if row.direct_opener {
                        open.as_slice()
                    } else {
                        &[]
                    };
                    resolve(dir, &target, reference, client, true, eligible);
                }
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

fn completed(target: &Target, rows: &[crate::events::Event]) -> BTreeSet<String> {
    let mut delivered =
        board::rollout_clients(&target.entry, &target.thread, None).unwrap_or_default();
    for row in rows {
        if row.action == "direct-cleanup"
            && let Some(summary) = row.summary.as_deref()
            && let Some((_, id)) = summary.split_once(" not delivered: ")
            && let Some(client) = id.split_whitespace().next_back()
        {
            delivered.insert(client.to_owned());
        }
    }
    delivered
}
