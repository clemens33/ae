//! The scan: pages in created order, every root disposed once or held, the
//! horizon, the self filter, the nonce reconciliation and the episodes.

use std::collections::BTreeSet;

use super::cycle::{Call, Ctx, owed};
use super::store::{
    CLEAN_NEEDED, Clean, Damage, Effect, Episode, IntentState, MINT_TRIES, Owner, Pinned, Post,
    Record, STALE_CAP, SeenRow, append_capped, mint_id, occupied, parse_selection, read_with,
    record_name, render_held, render_seen, sync_dir,
};
use super::{Crash, Cycle, Notice, Step, Stop, Worker, texts};
use crate::json::Value;
use crate::teams::{Failure, FailureKind, Halt, LIST_TOPS, Op};
use crate::telegram::routing::{self, Inbound, Route, Sticky, Target};
use crate::time::Timestamp;

/// List calls one cycle may make.
const PAGE_BUDGET: u64 = 20;
/// A body at or above this many characters is refused.
const BODY_CHARS: usize = 20_000;
/// The last scan number an intent's `next` can hold: a JSON count.
const LAST_WINDOW: u64 = i64::MAX.unsigned_abs();

/// The local classes a scan tells once per episode.
const CLASSES: [&str; 7] = [
    "stale",
    "foreign",
    "application",
    "malformed",
    "mint",
    "cursor",
    "collision",
];

/// One listed item, as far as disposal reads it.
struct Item {
    id: String,
    created: Option<i64>,
    /// A root of type `message`: the only kind ae may ask.
    message_root: bool,
    /// Its `messageType`, when it names one.
    kind: Option<String>,
    app: App,
    /// The id it answers, when that is a non-empty string: well-formed proof
    /// that it is no copy of an outbound post.
    reply_to: Option<String>,
    sender: Option<String>,
    body: Option<String>,
    extras: bool,
}

impl Item {
    fn read(value: &Value) -> Option<Self> {
        let id = value.get_str("id").filter(|id| !id.is_empty())?.to_owned();
        let from = value.get("from");
        let present = |field: Option<&Value>| !matches!(field, None | Some(Value::Null));
        let nonempty = |key: &str| match value.get(key) {
            None | Some(Value::Null) => false,
            Some(Value::Arr(items)) => !items.is_empty(),
            Some(_) => true,
        };
        let reply = present(value.get("replyToId"));
        let kind = value.get_str("messageType").map(ToOwned::to_owned);
        let application = from.and_then(|from| from.get("application"));
        Some(Self {
            id,
            created: value
                .get_str("createdDateTime")
                .and_then(Timestamp::parse_micros),
            message_root: !reply && kind.as_deref() == Some("message"),
            kind,
            reply_to: value
                .get_str("replyToId")
                .filter(|id| !id.is_empty())
                .map(ToOwned::to_owned),
            app: match application {
                None | Some(Value::Null) => App::No,
                Some(Value::Obj(_)) => App::Object,
                Some(_) => App::Odd,
            },
            sender: from
                .and_then(|from| from.get("user"))
                .and_then(|user| user.get_str("id"))
                .map(ToOwned::to_owned),
            body: value.get_str("body").map(ToOwned::to_owned),
            extras: nonempty("attachments")
                || nonempty("hostedContents")
                || nonempty("grafanaAlerts")
                || !matches!(
                    value.get("grafanaAlertsTruncated"),
                    None | Some(Value::Null | Value::Bool(false))
                ),
        })
    }

    fn nonplain(&self, body: &str) -> bool {
        self.extras
            || body.contains(['\n', '\r'])
            || body.chars().count() >= BODY_CHARS
            || body.trim().is_empty()
    }
}

/// What an item's `from.application` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum App {
    /// Absent or null: no application sent it.
    No,
    /// An application object.
    Object,
    /// Another value: an application field of the wrong shape.
    Odd,
}

/// What disposing one item did.
enum Disposal {
    /// Disposed: the id joins the seen set.
    Seen,
    /// Held behind an unresolved intent, or not disposable yet.
    Kept,
}

impl Worker {
    /// Read pages until the scan completes or the budget is spent.
    pub(super) fn scan_pages(&mut self, cx: Ctx<'_>, out: &mut Cycle) -> Step {
        // A window whose last page was checkpointed before its completion
        // completes first, with the candidates it collected.
        if self.scan.cursor.is_none() && self.scan.pages > 0 {
            self.complete_scan(cx, out)?;
        }
        for _ in 0..PAGE_BUDGET {
            if !self.gate(cx.now, Call::List)? {
                return Err(Stop::Calls);
            }
            let cursor = self.scan.cursor.clone();
            let page = match self.client.list_top(cursor.as_deref(), self.scan.top) {
                Ok(page) => page,
                Err(failure) => {
                    self.list_failed(failure, cursor.is_some(), cx.now, out)?;
                    continue;
                }
            };
            self.succeeded()?;
            self.proved(cx.now, cx.effects, out)?;
            let next = page.cursor.filter(|_| page.truncated);
            self.page(&page.items, next, cx, out)?;
            if self.scan.cursor.is_none() {
                return self.complete_scan(cx, out);
            }
        }
        let step = self.scan.pages / PAGE_BUDGET;
        if step > self.halt.growth_step {
            self.halt.growth_step = step;
            self.save_halt()?;
            let pages = usize::try_from(self.scan.pages).unwrap_or(usize::MAX);
            self.notice(Notice::Growth { pages }, cx.now, out);
        }
        Ok(())
    }

    /// R-T3-1: a refused first page or a refused cursor halts the target; a
    /// refused continuation restarts the window once. A cut page restarts it
    /// at a smaller page size.
    fn list_failed(
        &mut self,
        failure: Failure,
        continuation: bool,
        now: i64,
        out: &mut Cycle,
    ) -> Step {
        if failure.kind == FailureKind::Cut {
            return self.cut_page(now, out);
        }
        let refused = failure.kind == FailureKind::InvalidArgument && failure.phase == Op::List;
        if !refused && failure.kind != FailureKind::HostileCursor {
            self.failed(failure, now, out)?;
            return Err(Stop::Calls);
        }
        if refused && continuation && !self.scan.restart_used {
            self.forfeit_open_credit()?;
            self.scan.cursor = None;
            self.scan.pages = 0;
            self.scan.restart_used = true;
            self.scan.candidates.clear();
            self.scan.listed.clear();
            self.class("cursor", now, out)?;
            self.save_scan()?;
            return self.restart_credit();
        }
        self.set_halt(Halt::Target, now, out)?;
        Err(Stop::Calls)
    }

    /// A page the gateway cut: the window restarts at page one at the next
    /// smaller page size, durable before the next call, and keeps its
    /// `restart_used` bound. A root that does not fit a page alone halts the
    /// target: the window never completes past it.
    fn cut_page(&mut self, now: i64, out: &mut Cycle) -> Step {
        let restarts = self.scan.cut_restarts.saturating_add(1);
        let Some(&top) = LIST_TOPS.get(usize::from(restarts)) else {
            self.set_halt(Halt::Target, now, out)?;
            let note = texts::ROOT_TOO_LARGE;
            self.notice(Notice::RootTooLarge { note }, now, out);
            return Err(Stop::Calls);
        };
        self.forfeit_open_credit()?;
        self.scan.cursor = None;
        self.scan.pages = 0;
        self.scan.top = top;
        self.scan.cut_restarts = restarts;
        self.scan.candidates.clear();
        self.scan.listed.clear();
        self.save_scan()?;
        self.restart_credit()
    }

    /// A restart drops the candidates of the open window: every intent with
    /// a fresh one loses its clean count first, durably, so the evidence the
    /// restart forgets can never leave an earlier count standing.
    fn forfeit_open_credit(&mut self) -> Step {
        let fresh: Vec<u64> = self
            .intents
            .iter()
            .filter(|(_, intent)| {
                intent.state == IntentState::Dispatched
                    && intent.clean.is_some_and(|clean| clean.count > 0)
                    && self.scan.candidates.iter().any(|(nonce, ids)| {
                        *nonce == intent.nonce && ids.iter().any(|id| !self.sent_ids.contains(id))
                    })
            })
            .map(|(seq, _)| *seq)
            .collect();
        for seq in fresh {
            if let Some(clean) = self.intents.get_mut(&seq).and_then(|i| i.clean.as_mut()) {
                clean.count = 0;
            }
            self.save_intent(seq)?;
        }
        Ok(())
    }

    /// A traversal restarted at page one after a dispatch inherits nothing
    /// from before it, so its window may count for that intent. The scan is
    /// durable first: a crash between the two writes loses the credit and
    /// never grants one.
    fn restart_credit(&mut self) -> Step {
        let after = self.scan.scan.saturating_add(1);
        let seqs: Vec<u64> = self
            .intents
            .iter()
            .filter(|(_, intent)| {
                intent.state == IntentState::Dispatched
                    && intent.clean.is_some_and(|clean| clean.next == after)
            })
            .map(|(seq, _)| *seq)
            .collect();
        for seq in seqs {
            if let Some(clean) = self.intents.get_mut(&seq).and_then(|i| i.clean.as_mut()) {
                clean.next = self.scan.scan;
            }
            self.save_intent(seq)?;
        }
        Ok(())
    }

    /// The first scan whose window may count for an intent dispatched now:
    /// the current one only while its traversal has not begun.
    pub(super) fn first_countable(&self) -> u64 {
        let begun = self.scan.pages > 0
            || self.scan.cursor.is_some()
            || !self.scan.inflight.is_empty()
            || !self.scan.listed.is_empty();
        let first = if begun {
            self.scan.scan.saturating_add(1)
        } else {
            self.scan.scan
        };
        first.min(LAST_WINDOW)
    }

    /// Dispose one page, then checkpoint it.
    pub(super) fn page(
        &mut self,
        values: &[Value],
        next: Option<String>,
        cx: Ctx<'_>,
        out: &mut Cycle,
    ) -> Step {
        let mut items: Vec<Item> = Vec::new();
        for value in values {
            match Item::read(value) {
                Some(item) => items.push(item),
                None => self.class("malformed", cx.now, out)?,
            }
        }
        items.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
        self.scan.inflight = items.iter().map(|item| item.id.clone()).collect();
        let mut listed: BTreeSet<String> = self.scan.listed.iter().cloned().collect();
        for item in &items {
            if listed.insert(item.id.clone()) {
                self.scan.listed.push(item.id.clone());
            }
        }
        self.save_scan()?;
        let mut disposed = Vec::new();
        let mut handled = BTreeSet::new();
        let watched = self.unresolved().next().is_some();
        for item in &items {
            self.candidate(item);
            // Every copy is read for a hidden post, also a repeat or a seen
            // id: a window that cannot rule one out earns no clean credit.
            if watched && self.hides_copy(item) {
                self.class("malformed", cx.now, out)?;
            }
            // A root the page repeats was disposed with its first copy.
            if !handled.insert(item.id.as_str()) {
                continue;
            }
            if let Disposal::Seen = self.dispose(item, cx, out)? {
                disposed.push((item.id.clone(), item.created));
            }
        }
        self.at(Crash::PageDisposed)?;
        let fallback = cx.now.saturating_mul(1_000_000);
        let changed = !disposed.is_empty();
        for (id, created) in disposed {
            self.seen.insert(id, created.unwrap_or(fallback));
        }
        if changed {
            self.save_seen()?;
        }
        // A seen root is disposed, also one a crash left held: only an
        // undisposed root stays held and keeps its age exemption.
        let seen = &self.seen;
        self.held.retain(|id| !seen.contains_key(id));
        let held = render_held(&self.held);
        let path = self.paths.store_file("held");
        self.persist(&path, &held)?;
        self.scan.pages = self.scan.pages.saturating_add(1);
        self.scan.cursor = next;
        self.scan.inflight.clear();
        self.save_scan()?;
        self.at(Crash::PageCheckpointed)?;
        Ok(())
    }

    pub(super) fn save_seen(&mut self) -> Step {
        let rows: Vec<SeenRow> = self
            .seen
            .iter()
            .map(|(id, created)| SeenRow {
                id: id.clone(),
                created: *created,
            })
            .collect();
        let text = render_seen(&rows);
        let path = self.paths.file("seen");
        self.persist(&path, &text)
    }

    /// A root that carries an unresolved nonce from the bridge's own account
    /// is a candidate for that nonce, unless its id is already known.
    fn candidate(&mut self, item: &Item) {
        if !item.message_root
            || item.app != App::No
            || item.sender.as_deref() != Some(self.client.settings().account_id())
            || self.sent_ids.contains(&item.id)
        {
            return;
        }
        let Some(body) = &item.body else { return };
        let unresolved: Vec<String> = self.unresolved().map(|(_, nonce)| nonce).collect();
        for nonce in unresolved {
            if !body.starts_with(&format!("[ae {nonce}]")) {
                continue;
            }
            match self.scan.candidates.iter_mut().find(|(n, _)| *n == nonce) {
                Some((_, ids)) => {
                    if !ids.contains(&item.id) {
                        ids.push(item.id.clone());
                    }
                }
                None => self.scan.candidates.push((nonce, vec![item.id.clone()])),
            }
        }
    }

    /// Whether `item` may be a copy of an outbound post that its fields do
    /// not show. Only a well-formed field excludes a copy: a reply id, an
    /// application object, another non-empty type or sender, a body without
    /// the `[ae ` mark, or a known id. Everything else is either a readable
    /// candidate shape, which [`Self::candidate`] weighs, or hides one.
    fn hides_copy(&self, item: &Item) -> bool {
        let account = self.client.settings().account_id();
        let other = |field: Option<&str>, own: &str| {
            field.is_some_and(|field| !field.is_empty() && field != own)
        };
        let excluded = item.reply_to.is_some()
            || item.app == App::Object
            || other(item.kind.as_deref(), "message")
            || other(item.sender.as_deref(), account)
            || item
                .body
                .as_deref()
                .is_some_and(|body| !body.starts_with("[ae "))
            || self.sent_ids.contains(&item.id);
        let readable = item.message_root
            && item.app == App::No
            && item.sender.as_deref() == Some(account)
            && item.body.is_some();
        !excluded && !readable
    }

    /// Dispose one item once, or keep it for a later scan.
    fn dispose(&mut self, item: &Item, cx: Ctx<'_>, out: &mut Cycle) -> Step<Disposal> {
        if self.seen.contains_key(&item.id) {
            return Ok(Disposal::Kept);
        }
        let (Some(created), Some(body)) = (item.created, item.body.as_deref()) else {
            self.class("malformed", cx.now, out)?;
            return Ok(Disposal::Seen);
        };
        if !item.message_root || self.sent_ids.contains(&item.id) {
            return Ok(Disposal::Seen);
        }
        if self.known(&item.id).map_err(|Damage| self.die())? {
            return Ok(Disposal::Seen);
        }
        if self.names.contains_key(&record_name(&item.id)) {
            self.class("collision", cx.now, out)?;
            self.hold(&item.id, out);
            return Ok(Disposal::Kept);
        }
        if let Some(class) = self.ineligible(item, body) {
            if class != "self" {
                self.class(class, cx.now, out)?;
            }
            return Ok(Disposal::Seen);
        }
        // A root held behind an unresolved intent is never dropped for age.
        if created < cx.floor() && !self.held.contains(&item.id) {
            let line = Value::obj([
                ("id", Value::str(item.id.as_str())),
                ("created", Value::Num(created)),
            ])
            .render();
            let path = self.paths.file("stale-inbound.jsonl");
            let _ = append_capped(&path, &format!("{line}\n"), STALE_CAP);
            self.class("stale", cx.now, out)?;
            return Ok(Disposal::Seen);
        }
        if self.unresolved().next().is_some() {
            self.hold(&item.id, out);
            return Ok(Disposal::Kept);
        }
        if item.nonplain(body) {
            self.nonplain(item, created, body)?;
            return Ok(Disposal::Seen);
        }
        self.route(item, created, body, cx, out)
    }

    /// Count a root this scan keeps undisposed.
    fn hold(&mut self, id: &str, out: &mut Cycle) {
        if !self.held.iter().any(|held| held == id) {
            self.held.push(id.to_owned());
        }
        out.held += 1;
    }

    /// Whether `id` already has a ledger record, loading one an interrupted
    /// page left.
    pub(super) fn known(&mut self, id: &str) -> Result<bool, Damage> {
        if self.records.contains_key(id) {
            return Ok(true);
        }
        self.load_record(id)?;
        Ok(self.records.contains_key(id))
    }

    /// The class of an item that is not an owner's root, if any.
    fn ineligible(&self, item: &Item, body: &str) -> Option<&'static str> {
        let settings = self.client.settings();
        if item.app != App::No {
            return Some("application");
        }
        let allowed = item
            .sender
            .as_deref()
            .is_some_and(|sender| settings.allowed_user_ids().iter().any(|id| id == sender));
        if !allowed {
            return Some("foreign");
        }
        let marked = settings
            .self_marker()
            .is_some_and(|marker| body.trim_end().ends_with(marker));
        (marked || body.starts_with("[ae ")).then_some("self")
    }

    /// A local scan class: told once per episode, kept open by this scan.
    fn class(&mut self, class: &str, now: i64, out: &mut Cycle) -> Step {
        if !self.scan.classes.iter().any(|known| known == class) {
            self.scan.classes.push(class.to_owned());
        }
        if self.tell(class) {
            self.save_halt()?;
            let notice = match class {
                "stale" => Notice::Stale,
                "foreign" => Notice::Foreign,
                "application" => Notice::Application,
                "collision" => Notice::Collision,
                "mint" => Notice::MintUnreadable,
                "cursor" => Notice::CursorRestart,
                _ => Notice::Malformed,
            };
            self.notice(notice, now, out);
        }
        Ok(())
    }

    /// A body ae refuses: one record, and one Teams root per episode.
    fn nonplain(&mut self, item: &Item, created: i64, body: &str) -> Step {
        if !self.scan.classes.iter().any(|known| known == "nonplain") {
            self.scan.classes.push("nonplain".to_owned());
        }
        let open = self
            .halt
            .episodes
            .iter()
            .any(|episode| episode.open && episode.key.starts_with("nonplain#"));
        if !open {
            self.halt.episode_seq = self.halt.episode_seq.saturating_add(1);
            self.halt.episodes.push(Episode {
                key: format!("nonplain#{}", self.halt.episode_seq),
                open: true,
                post: owed(texts::nonplain()),
            });
            self.save_halt()?;
        }
        self.pin(Record {
            id: item.id.clone(),
            created,
            body: body.to_owned(),
            pinned: Pinned::Nonplain,
            effect: Effect::Nonplain,
            post: Post::None,
        })
    }

    /// Write a new record and index it.
    fn pin(&mut self, record: Record) -> Step {
        let id = record.id.clone();
        if self.index(record).is_err() {
            return Err(self.die());
        }
        self.save_record(&id)
    }

    /// Decide and perform one owner root's route.
    fn route(
        &mut self,
        item: &Item,
        created: i64,
        body: &str,
        cx: Ctx<'_>,
        out: &mut Cycle,
    ) -> Step<Disposal> {
        let sticky = match read_with(&self.paths.file("current_target"), parse_selection) {
            Ok(None) => Sticky::Unset,
            Ok(Some((session, agent))) => Sticky::Set { session, agent },
            Err(Damage) => Sticky::Corrupt,
        };
        let inbound = Inbound {
            text: body,
            reply_to: None,
        };
        let route = routing::decide(
            inbound,
            &cx.world.running(),
            &sticky,
            &cx.world.seat(),
            cx.now,
        );
        let record = |pinned, effect, text: String| Record {
            id: item.id.clone(),
            created,
            body: body.to_owned(),
            pinned,
            effect,
            post: owed(text),
        };
        let reply = match route {
            Route::Chat { target, text, .. } => {
                return self.chat(item, created, (body, &text), &target, cx, out);
            }
            Route::Use { session, agent } => {
                let text = texts::selected(&session, &agent);
                let pinned = Pinned::Select(Some((session, agent)));
                return self.select(record(pinned, Effect::SelectionPending, text));
            }
            Route::Unuse => {
                let pinned = Pinned::Select(None);
                return self.select(record(pinned, Effect::SelectionPending, texts::cleared()));
            }
            Route::Quota => cx.effects.quota(cx.now),
            Route::Board { .. } => texts::translate("Unknown command: /board — try /help"),
            Route::Answer(text) | Route::Refused { notice: text, .. } => texts::translate(&text),
            Route::Restart => texts::RESTART.to_owned(),
        };
        self.pin(record(Pinned::Reply, Effect::Answered, reply))?;
        Ok(Disposal::Seen)
    }

    /// Steps n1 to n3 of a selection.
    fn select(&mut self, record: Record) -> Step<Disposal> {
        let id = record.id.clone();
        self.pin(record)?;
        self.at(Crash::SelectionPinned)?;
        self.apply_selection(&id)?;
        Ok(Disposal::Seen)
    }

    /// Steps n2 and n3: write the pinned selection, then mark it answered.
    pub(super) fn apply_selection(&mut self, id: &str) -> Step {
        let Some(Pinned::Select(selection)) =
            self.records.get(id).map(|record| record.pinned.clone())
        else {
            return Ok(());
        };
        let path = self.paths.file("current_target");
        match &selection {
            Some((session, agent)) => {
                self.persist(&path, &routing::render_sticky(session, agent))?;
            }
            None if occupied(&path) => {
                let root = self.paths.root.clone();
                if std::fs::remove_file(&path)
                    .and_then(|()| sync_dir(&root))
                    .is_err()
                {
                    return Err(self.die());
                }
            }
            None => {}
        }
        self.at(Crash::SelectionWritten)?;
        if let Some(record) = self.records.get_mut(id) {
            record.effect = Effect::Answered;
        }
        self.save_record(id)?;
        self.at(Crash::Answered)?;
        Ok(())
    }

    /// Step 1 of a Chat route: mint a stable request id, pin the record,
    /// then carry it.
    fn chat(
        &mut self,
        item: &Item,
        created: i64,
        (body, text): (&str, &str),
        target: &Target,
        cx: Ctx<'_>,
        out: &mut Cycle,
    ) -> Step<Disposal> {
        let Some(dir) = target.dir.to_str().map(ToOwned::to_owned) else {
            return Ok(Disposal::Kept);
        };
        let mut minted = None;
        for mint in 0..MINT_TRIES {
            let candidate = mint_id(&item.id, created, mint);
            if self.minted.contains(&candidate) {
                continue;
            }
            match cx.effects.claimed(&target.dir, &candidate) {
                Ok(true) => {}
                Ok(false) => {
                    minted = Some((candidate, mint));
                    break;
                }
                Err(_) => {
                    self.class("mint", cx.now, out)?;
                    return Ok(Disposal::Kept);
                }
            }
        }
        let Some((minted, mint)) = minted else {
            self.class("collision", cx.now, out)?;
            return Ok(Disposal::Kept);
        };
        self.pin(Record {
            id: item.id.clone(),
            created,
            body: body.to_owned(),
            pinned: Pinned::Chat {
                session: target.session.clone(),
                dir,
                session_id: target.session_id.clone(),
                pair: target.pair.clone(),
                seat: target.seat.clone(),
                minted,
                mint,
                text: text.to_owned(),
            },
            effect: Effect::Pending {
                transient: 0,
                hard: 0,
            },
            post: Post::None,
        })?;
        self.at(Crash::ChatPinned)?;
        self.submit_pinned(&item.id, cx.effects, out)?;
        Ok(Disposal::Seen)
    }

    /// A complete scan: reconcile nonces, tell holds, close episodes, evict
    /// below the horizon, and open the next window.
    fn complete_scan(&mut self, cx: Ctx<'_>, out: &mut Cycle) -> Step {
        self.reconcile(cx.now, out)?;
        let classes: BTreeSet<String> = self.scan.classes.iter().cloned().collect();
        let mut changed = false;
        for class in CLASSES {
            if !classes.contains(class) {
                changed |= self.untell(class);
            }
        }
        if !classes.contains("nonplain") {
            for episode in &mut self.halt.episodes {
                if episode.open && episode.key.starts_with("nonplain#") {
                    episode.open = false;
                    changed = true;
                }
            }
            self.halt
                .episodes
                .retain(|episode| episode.open || matches!(episode.post, Post::Owed { .. }));
        }
        if changed {
            self.save_halt()?;
        }
        self.evict(cx.floor())?;
        // A held root this complete traversal did not list is gone.
        let listed: BTreeSet<&str> = self.scan.listed.iter().map(String::as_str).collect();
        let before = self.held.len();
        self.held.retain(|id| listed.contains(id.as_str()));
        if self.held.len() != before {
            let held = render_held(&self.held);
            let path = self.paths.store_file("held");
            self.persist(&path, &held)?;
        }
        self.scan.scan = self.scan.scan.saturating_add(1);
        self.scan.cursor = None;
        self.scan.pages = 0;
        self.scan.restart_used = false;
        self.scan.top = LIST_TOPS[0];
        self.scan.cut_restarts = 0;
        self.scan.candidates.clear();
        self.scan.classes.clear();
        self.scan.listed.clear();
        self.save_scan()
    }

    /// Exactly one distinct candidate settles its nonce; two or more are told.
    fn reconcile(&mut self, now: i64, out: &mut Cycle) -> Step {
        let unresolved: Vec<(u64, String)> = self.unresolved().collect();
        let held = self.held.len();
        // A window with an unreadable item cannot rule out a hidden copy.
        let malformed = self.scan.classes.iter().any(|class| class == "malformed");
        for (seq, nonce) in unresolved {
            let fresh: Vec<String> = self
                .scan
                .candidates
                .iter()
                .filter(|(candidate, _)| *candidate == nonce)
                .flat_map(|(_, ids)| ids.iter())
                .filter(|id| !self.sent_ids.contains(*id))
                .cloned()
                .collect();
            if let [id] = fresh.as_slice() {
                self.created(seq, id.clone())?;
                continue;
            }
            self.count_clean(seq, fresh.is_empty() && !malformed)?;
            if fresh.len() > 1 && self.tell(&format!("dup:{nonce}")) {
                self.save_halt()?;
                let nonce = nonce.clone();
                self.notice(Notice::DuplicateNonce { nonce }, now, out);
            }
            if self.tell(&format!("held:{nonce}")) {
                self.save_halt()?;
                self.notice(Notice::Held { nonce, count: held }, now, out);
            }
        }
        Ok(())
    }

    /// Credit or reset the clean count of one unresolved intent for the
    /// complete window `self.scan.scan`. A window counts once: a replayed
    /// completion finds `next` past it. A legacy intent, written before the
    /// count existed, starts its count with the next window.
    fn count_clean(&mut self, seq: u64, clean: bool) -> Step {
        let scan = self.scan.scan;
        let Some(intent) = self.intents.get_mut(&seq) else {
            return Ok(());
        };
        // Past the last window an intent can name, no window can be marked
        // as counted: the count fails closed.
        let Some(next) = scan.checked_add(1).filter(|next| *next <= LAST_WINDOW) else {
            return match intent.clean.as_mut() {
                Some(evidence) if evidence.count != 0 => {
                    evidence.count = 0;
                    self.save_intent(seq)
                }
                _ => Ok(()),
            };
        };
        // A legacy intent counts from the next window on.
        let Some(evidence) = intent.clean.as_mut() else {
            intent.clean = Some(Clean { count: 0, next });
            return self.save_intent(seq);
        };
        if scan < evidence.next {
            return Ok(());
        }
        evidence.count = if clean {
            evidence.count.saturating_add(1).min(CLEAN_NEEDED)
        } else {
            0
        };
        evidence.next = next;
        self.save_intent(seq)
    }

    /// Evict seen ids and prune ledger records that fell below the horizon.
    pub(super) fn evict(&mut self, floor: i64) -> Step {
        let named: BTreeSet<String> = self
            .intents
            .values()
            .filter_map(|intent| match &intent.owner {
                Owner::Ledger(id) => Some(id.clone()),
                Owner::Episode(_) | Owner::Row { .. } | Owner::Decide { .. } => None,
            })
            .collect();
        let prune: Vec<String> = self
            .records
            .values()
            .filter(|record| {
                record.created < floor
                    && record.effect.is_final()
                    && matches!(record.post, Post::None | Post::Done | Post::Skipped)
                    && !named.contains(&record.id)
            })
            .map(|record| record.id.clone())
            .collect();
        for id in &prune {
            if let Some(record) = self.records.remove(id) {
                self.names.remove(&record_name(id));
                if let Pinned::Chat { minted, .. } = &record.pinned {
                    self.minted.remove(minted);
                }
            }
            if std::fs::remove_file(self.paths.record(id)).is_err() {
                return Err(self.die());
            }
        }
        let before = self.seen.len();
        let records = &self.records;
        let listed: BTreeSet<&str> = self.scan.listed.iter().map(String::as_str).collect();
        self.seen.retain(|id, created| {
            *created >= floor || records.contains_key(id) || listed.contains(id.as_str())
        });
        if before != self.seen.len() {
            self.save_seen()?;
        }
        if !prune.is_empty() && sync_dir(&self.paths.ingress_dir()).is_err() {
            return Err(self.die());
        }
        Ok(())
    }
}
