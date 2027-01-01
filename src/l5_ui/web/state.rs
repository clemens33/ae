//! What `/api/state` shows: the orchestrator's standing, its chat, read
//! through the same staged console read as the app's panel, and the desk
//! column of its topics, rendered at most once per second into one snapshot
//! that every page and every `/api/topic/<slug>` answer shares.
//!
//! The render is the outbound boundary: whatever a [`Source`] returns, the
//! document carries at most [`chat::ROWS_MAX`] turns, the messages that stand
//! paused below them, and each text within its cap, control characters removed. A
//! topic document carries the chat of its
//! topic through the same boundary: at most [`chat::ROWS_MAX`] turns that tag
//! it, older ones than the state's rows included.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::chat::{self, Chat};
use super::choice::{self, Choices};
use super::clock::Clock;
use super::files::{self, Places};
use super::fleet;
use super::rich;
use super::topics::{self, Sticky, Wait};
use crate::console::lane::Seat;
use crate::console::link;
use crate::console::{Console, Reach};
use crate::events::Held;
use crate::inventory::ServerId;
use crate::meta::Selector;
use crate::session::RecordSnapshot;
use crate::topic::{Card, Field, Group, Running, State};

/// The most stages one read drives a fresh console through: the journal, the
/// current conversations, their predecessors and the follow.
const STAGES_MAX: usize = 8;

/// Where the state document comes from.
pub trait Source: Send + Sync {
    /// The orchestrator and its chat as they are now.
    fn read(&self) -> Read;

    /// A page session polled `/api/state`: an authenticated poll, a 304
    /// included. A source that reads the fleet keeps reading it while pages
    /// poll; the default does nothing.
    fn polled(&self) {}

    /// Where the file route may read: the work dirs of the placed sessions
    /// and the home. The default names none, so it serves no file.
    fn places(&self) -> Places {
        Places::default()
    }
}

/// One read of the orchestrator.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Read {
    /// Who holds the orchestrator role and whether it is proven live.
    pub orchestrator: Orchestrator,
    /// Its chat.
    pub chat: Chat,
    /// The desk column: its topics and the owner actions they wait on.
    pub desk: topics::Column,
    /// What a send would be bound to: present only while the orchestrator is
    /// proven live and its main seat names a launch.
    pub route: Option<RouteFacts>,
    /// The fleet's counts, `None` when no fresh fleet read holds them.
    pub fleet: Option<fleet::Count>,
    /// Where a chat path that is not absolute resolves: the followed
    /// session's recorded work dir and the home, as the app's lane has it.
    pub base: link::Base,
}

/// The target a page's send is bound to, as one read proved it: the
/// orchestrator's incarnation, its lead pair with each seat's launch, and the
/// role-proof facts. The listener tags it with its key at render, so the page
/// never sees these facts as a secret it could forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteFacts {
    /// The orchestrator session's uuid.
    pub uuid: String,
    /// The orchestrator session's name.
    pub to: String,
    /// The seat an ask goes to: the main seat.
    pub seat: String,
    /// Every lead-pair seat in order, main first: slot, name and launch id
    /// (empty for a seat that records none).
    pub seats: Vec<(String, String, String)>,
    /// The session's state directory.
    pub dir: PathBuf,
    /// The tmux server the role proof found the session on.
    pub server: ServerId,
}

/// What signs a route before its facts.
const ROUTE_DOMAIN: &[u8] = b"ae-web route 1\0";

/// The route id of `facts` under listener key `key`: HMAC-SHA256 over the
/// domain, then every fact, each ended by a NUL, as 64 lowercase hex.
#[must_use]
pub fn route_id(key: &[u8; 32], facts: &RouteFacts) -> String {
    let mut message = ROUTE_DOMAIN.to_vec();
    let server = server_words(&facts.server);
    let dir = facts.dir.to_string_lossy();
    let mut fact = |text: &str| {
        message.extend_from_slice(text.as_bytes());
        message.push(0);
    };
    for text in [facts.uuid.as_str(), &facts.to, &facts.seat, &dir, &server] {
        fact(text);
    }
    for (slot, name, launch) in &facts.seats {
        for text in [slot, name, launch] {
            fact(text);
        }
    }
    let signer = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    super::auth::hex(ring::hmac::sign(&signer, &message).as_ref())
}

/// The server's identity as words a route signs.
fn server_words(server: &ServerId) -> String {
    match server {
        ServerId::Ambient => "ambient".to_owned(),
        ServerId::Selected(Selector::Name(name)) => format!("name:{name}"),
        ServerId::Selected(Selector::Socket(path)) => format!("socket:{}", path.display()),
    }
}

/// The route of the orchestrator under `root` as it stands now: the role
/// holder, its directory and a fresh role proof, or `None` when any of them
/// fails or the main seat names no launch.
#[must_use]
pub fn current_route(root: &Path) -> Option<RouteFacts> {
    current_route_pair(root).map(|(facts, _)| facts)
}

/// [`current_route`] with the lead pair its facts were taken from, main
/// first: one roster read for both, so a carry binds the very pair the
/// route id names.
pub(crate) fn current_route_pair(root: &Path) -> Option<(RouteFacts, Vec<Seat>)> {
    let name = crate::settings_menu::role_holder(root).ok()??;
    let dir = crate::console::locate(root, &name)?;
    let (uuid, server) = crate::console::target::prove_role(root, &name, &dir).ok()?;
    route_of(name, dir, uuid, server)
}

/// The route of the proven seat `name` at `dir` and the lead pair it was
/// taken from, from one roster read.
fn route_of(
    name: String,
    dir: PathBuf,
    uuid: String,
    server: ServerId,
) -> Option<(RouteFacts, Vec<Seat>)> {
    let console = Console::bound(name.clone(), dir.clone(), uuid.clone());
    let pair = crate::console::term::pair_of(console.seats().ok()?).ok()?;
    let facts = route_facts(name, dir, uuid, server, &pair)?;
    Some((facts, pair))
}

/// The route of the proven seat `name` at `dir` with lead pair `pair`, main
/// first, each with the launch its meta records for this incarnation.
fn route_facts(
    name: String,
    dir: PathBuf,
    uuid: String,
    server: ServerId,
    pair: &[Seat],
) -> Option<RouteFacts> {
    let seats: Vec<(String, String, String)> = pair
        .iter()
        .map(|seat| {
            let launch = crate::tracked::launch_id_at(&dir, &seat.slot, &uuid);
            (seat.slot.clone(), seat.name.clone(), launch)
        })
        .collect();
    let (_, seat, launch) = seats.first().filter(|(slot, ..)| slot == "main")?;
    if launch.is_empty() {
        return None;
    }
    Some(RouteFacts {
        seat: seat.clone(),
        uuid,
        to: name,
        seats,
        dir,
        server,
    })
}

/// The orchestrator seat as one read found it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Orchestrator {
    /// The session holding the role, when one does.
    pub name: Option<String>,
    /// Whether it is proven live.
    pub state: Standing,
    /// Why it is not proven, empty when it is.
    pub why: String,
}

/// The orchestrator's standing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Standing {
    /// One session holds the role and its tmux session proves its identity.
    Proven,
    /// One session holds the role but is not proven live.
    Stopped,
    /// No session holds the role.
    #[default]
    Absent,
    /// The role or its session could not be read.
    Gap,
}

impl Standing {
    /// The word the state document carries.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Proven => "proven",
            Self::Stopped => "stopped",
            Self::Absent => "absent",
            Self::Gap => "gap",
        }
    }
}

/// One rendered state document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The JSON bytes.
    pub body: Arc<[u8]>,
    /// Its entity tag, quotes included.
    pub etag: String,
    /// The clock second of the read it renders.
    pub read_at: i64,
    /// The read it renders, which the topic route answers from.
    pub read: Arc<Read>,
    /// The path of every file link its chat rows carry.
    pub files: BTreeSet<String>,
    /// [`files`](Self::files) and every file link of the turns of each topic's
    /// chat, found on the first use ([`linked`](Self::linked)).
    linked: OnceLock<BTreeSet<String>>,
}

impl Snapshot {
    /// The path of every file link of a turn the pages are served from this
    /// snapshot, in its rows or in the chat of a topic: all the file route may
    /// serve.
    #[must_use]
    pub fn linked(&self) -> &BTreeSet<String> {
        self.linked.get_or_init(|| {
            let known = known(&self.read.desk);
            let mut linked = self.files.clone();
            for topic in topic_chats(&self.read.chat, &known).into_values() {
                linked.append(&mut census(topic.rows, &self.read.base));
            }
            linked
        })
    }
}

/// How often the source may be read: once per this span of the monotonic
/// clock.
const CADENCE: Duration = Duration::from_secs(1);

/// The one snapshot every page shares: the source is read at most once per
/// [`CADENCE`] of the monotonic clock, and a read equal to the last keeps its
/// snapshot whole, so an unchanged poll keeps its entity tag.
#[derive(Default)]
pub struct Cache {
    held: Mutex<Option<Kept>>,
}

struct Kept {
    /// When the source was last read, on the monotonic clock.
    at: Instant,
    snapshot: Arc<Snapshot>,
}

impl Cache {
    /// The kept snapshot while its read is younger than [`CADENCE`], else a
    /// fresh read's. The time is sampled under the lock, so a worker that
    /// waited for it never reads again after a newer snapshot; the wall clock
    /// only stamps `read_at`.
    pub fn get(
        &self,
        clock: &dyn Clock,
        source: &dyn Source,
        version: &str,
        key: &[u8; 32],
    ) -> Arc<Snapshot> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let now = clock.now();
        if let Some(kept) = held.as_ref()
            && now.saturating_duration_since(kept.at) < CADENCE
        {
            return Arc::clone(&kept.snapshot);
        }
        let read_at = clock.epoch();
        let read = source.read();
        if let Some(kept) = held.as_mut()
            && *kept.snapshot.read == read
        {
            kept.at = now;
            return Arc::clone(&kept.snapshot);
        }
        let snapshot = Arc::new(render(Arc::new(read), version, read_at, key));
        *held = Some(Kept {
            at: now,
            snapshot: Arc::clone(&snapshot),
        });
        snapshot
    }
}

/// The state document of `read`, bounded at this boundary: the newest
/// [`chat::ROWS_MAX`] rows and every paused message that closes them
/// ([`chat::PAUSED`]), the rest counted in `cut`, every text made plain
/// and capped, each row's links as [`link::found`] reads its served text, and
/// the route tagged under listener key `key`. Written in one pass, because a
/// legitimate snapshot reaches tens of MiB and is rendered while a page waits
/// for its first byte.
#[must_use]
pub fn render(read: Arc<Read>, version: &str, read_at: i64, key: &[u8; 32]) -> Snapshot {
    use std::fmt::Write as _;

    let seat = &read.orchestrator;
    let chat = &read.chat;
    let last = chat.rows.iter().rev();
    let paused = last.take_while(|row| row.kind == chat::PAUSED).count();
    let over = (chat.rows.len() - paused).saturating_sub(chat::ROWS_MAX);
    let rows = chat.rows.get(over..).unwrap_or_default();
    let known = known(&read.desk);
    // A tab or a quote doubles on the wire; reserve for the worst case.
    let texts: usize = rows
        .iter()
        .map(|row| row.body.len().min(chat::BODY_MAX))
        .sum();
    let mut out = String::with_capacity(texts.saturating_mul(2).saturating_add(4096));
    out.push_str("{\"v\":1,\"version\":");
    string(&mut out, &chat::words(version));
    let _ = write!(out, ",\"read_at\":{read_at},\"orchestrator\":{{\"name\":");
    match seat.name.as_deref() {
        Some(name) => string(&mut out, &chat::words(name)),
        None => out.push_str("null"),
    }
    out.push_str(",\"state\":");
    string(&mut out, seat.state.word());
    out.push_str(",\"why\":");
    string(&mut out, &chat::plain(&seat.why, chat::BODY_MAX));
    out.push_str("},\"chat\":{\"rows\":[");
    let files = chat_rows(&mut out, rows, &known, &read.base);
    out.push_str("],\"coverage\":[");
    for (at, gap) in chat.coverage.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        string(&mut out, &chat::plain(gap, chat::BODY_MAX));
    }
    out.push_str("],\"steer\":");
    match chat.steer.as_deref() {
        Some(line) => string(&mut out, &chat::plain(line, chat::BODY_MAX)),
        None => out.push_str("null"),
    }
    let cut = chat.cut.saturating_add(over);
    let _ = write!(out, ",\"cut\":{cut}}},\"desk\":");
    desk(&mut out, &read, key);
    out.push_str(",\"route\":");
    match &read.route {
        Some(facts) => {
            out.push_str("{\"id\":");
            string(&mut out, &route_id(key, facts));
            out.push_str(",\"to\":");
            label(&mut out, &facts.to);
            out.push_str(",\"seat\":");
            label(&mut out, &facts.seat);
            out.push('}');
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"fleet\":");
    push_fleet(&mut out, read.fleet.as_ref());
    out.push('}');
    let body: Arc<[u8]> = out.into_bytes().into();
    let etag = etag(&body);
    Snapshot {
        body,
        etag,
        read_at,
        read,
        files,
        linked: OnceLock::new(),
    }
}

/// Write the fleet counters and relay evidence, independently available.
fn push_fleet(out: &mut String, fleet: Option<&fleet::Count>) {
    use std::fmt::Write as _;
    match fleet {
        Some(count) => {
            if count.unavailable {
                out.push_str("{\"unavailable\":true");
            } else {
                let _ = write!(
                    out,
                    "{{\"sessions\":{},\"agents\":{},\"working\":{},\"background\":{},\"needy\":{},\"partial\":{}",
                    count.sessions,
                    count.agents,
                    count.working,
                    count.background,
                    count.needy,
                    count.partial
                );
                push_dead(out, count);
            }
            match &count.unread_relays {
                Some(crate::digest::UnreadRelayCount::Known {
                    count: unread,
                    incomplete,
                }) => {
                    let _ = write!(
                        out,
                        ",\"unread_relays\":{unread},\"unread_relays_partial\":{incomplete}"
                    );
                }
                Some(crate::digest::UnreadRelayCount::Unknown(reason)) => {
                    out.push_str(",\"unread_relays_unknown\":");
                    string(out, reason);
                }
                None => {}
            }
            out.push('}');
        }
        None => out.push_str("null"),
    }
}

/// The named dead seats and how many there are.
fn push_dead(out: &mut String, count: &fleet::Count) {
    use std::fmt::Write as _;
    out.push_str(",\"dead\":[");
    for (at, (session, seat)) in count.dead.iter().enumerate() {
        out.push_str(if at > 0 {
            ",{\"session\":"
        } else {
            "{\"session\":"
        });
        string(out, session);
        out.push_str(",\"seat\":");
        string(out, seat);
        out.push('}');
    }
    let _ = write!(out, "],\"dead_total\":{}", count.dead_total);
}

/// The topics a row may tag: every card of the desk.
fn known(desk: &topics::Column) -> BTreeSet<&str> {
    desk.groups
        .iter()
        .flat_map(|(_, cards)| cards)
        .map(|card| card.slug.as_str())
        .collect()
}

/// The chat of one topic: its turns, oldest first, and how many older turns
/// that tag the topic it leaves out.
#[derive(Default)]
struct TopicChat<'a> {
    rows: Vec<&'a chat::Row>,
    cut: usize,
}

/// The chat of every topic of `known` that a turn of `chat` tags: its newest
/// [`chat::ROWS_MAX`] tagged turns among the older turns and the rows. A turn
/// that tags two topics is in both. The topic document serves these turns and
/// the file route serves the files they link.
fn topic_chats<'a>(chat: &'a Chat, known: &BTreeSet<&str>) -> BTreeMap<&'a str, TopicChat<'a>> {
    let mut chats: BTreeMap<&str, TopicChat<'_>> = BTreeMap::new();
    for row in chat.rows.iter().rev().chain(chat.older.iter().rev()) {
        for slug in chat::row_tags(&row.body, known) {
            let topic = chats.entry(slug).or_default();
            if topic.rows.len() < chat::ROWS_MAX {
                topic.rows.push(row);
            } else {
                topic.cut += 1;
            }
        }
    }
    for topic in chats.values_mut() {
        topic.rows.reverse();
    }
    chats
}

/// A turn's text as the pages are served it.
fn served(row: &chat::Row) -> Cow<'_, str> {
    chat::plain(&row.body, chat::BODY_MAX)
}

/// The path of every file link the served texts of `rows` hold: what
/// [`chat_rows`] returns for them, for turns that are not written out here.
/// Their Markdown is not read.
fn census<'a>(
    rows: impl IntoIterator<Item = &'a chat::Row>,
    base: &link::Base,
) -> BTreeSet<String> {
    let mut files = BTreeSet::new();
    for row in rows {
        scan(&served(row), base, &mut files);
    }
    files
}

/// The chat rows as JSON objects, comma-separated: each row's key, time, header
/// words, served text, links, the `md` value of an agent's formatted turn
/// ([`rich`]) and the topics of `known` it tags. Returns the path of every file
/// link the served texts hold.
fn chat_rows<'a>(
    out: &mut String,
    rows: impl IntoIterator<Item = &'a chat::Row>,
    known: &BTreeSet<&str>,
    base: &link::Base,
) -> BTreeSet<String> {
    use std::fmt::Write as _;

    let mut files = BTreeSet::new();
    let rows: Vec<&chat::Row> = rows.into_iter().collect();
    let texts: Vec<_> = rows.iter().map(|row| served(row)).collect();
    let forms = rich::forms(&rows, &texts);
    for (at, ((row, text), form)) in rows.iter().zip(&texts).zip(&forms).enumerate() {
        if at > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            "{{\"key\":\"{:016x}\",\"micros\":{}",
            row.key, row.micros
        );
        for (name, text) in [
            ("kind", &row.kind),
            ("who", &row.who),
            ("what", &row.what),
            ("voice", &row.voice),
        ] {
            let _ = write!(out, ",\"{name}\":");
            string(out, &chat::words(text));
        }
        out.push_str(",\"body\":");
        string(out, text);
        if let Some(choice) = &row.choice {
            out.push_str(",\"choice\":");
            body(out, choice);
        }
        out.push_str(",\"links\":");
        let mut offered = scan(text, base, &mut files);
        offered.retain(|link| form.offers(&link.range));
        links(out, text, &offered);
        if let Some(md) = form.md(text, &offered, base) {
            out.push_str(",\"md\":");
            out.push_str(&md);
        }
        // Read from the turn's own text, as the board reads an item's: removing
        // a control character must not make a tag.
        out.push_str(",\"tags\":");
        slugs(out, chat::row_tags(&row.body, known));
        out.push('}');
    }
    files
}

/// The links of the served row text `text`, in order, each with what the page
/// opens: the file route for a file link, the URL for a web one. Every file
/// link's path goes into `linked`. A text without a slash holds no link and is
/// not scanned.
fn scan(text: &str, base: &link::Base, linked: &mut BTreeSet<String>) -> Vec<rich::Offered> {
    if !text.as_bytes().contains(&b'/') {
        return Vec::new();
    }
    (link::found(text, base).into_iter())
        .filter_map(|(found, file)| {
            let range = found.start..found.end;
            let Some(file) = file else {
                return Some(rich::Offered {
                    range,
                    href: found.url,
                    file: false,
                });
            };
            let href = files::href(&found.url)?;
            linked.insert(file.path);
            Some(rich::Offered {
                range,
                href,
                file: true,
            })
        })
        .collect()
}

/// `offered` as a JSON array, each link with its UTF-16 range in `text`
/// (`from`, `to`) and its `href`. One cursor walks the ranges in order, so a
/// row of many links stays linear.
fn links(out: &mut String, text: &str, offered: &[rich::Offered]) {
    use std::fmt::Write as _;

    let units = |piece: Option<&str>| piece.map_or(0, |piece| piece.encode_utf16().count());
    out.push('[');
    let (mut byte, mut unit) = (0, 0);
    for (at, link) in offered.iter().enumerate() {
        let from = unit + units(text.get(byte..link.range.start));
        let to = from + units(text.get(link.range.clone()));
        (byte, unit) = (link.range.end, to);
        if at > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"from\":{from},\"to\":{to},\"href\":");
        string(out, &link.href);
        out.push('}');
    }
    out.push(']');
}

/// The entity tag of `body`, quotes included.
fn etag(body: &[u8]) -> String {
    let digest = crate::install::sha256_hex(body);
    format!("\"{}\"", digest.get(..16).unwrap_or_default())
}

/// `text` as a label: one line, every control character removed, at most
/// [`chat::WORDS_MAX`] characters.
fn label(out: &mut String, text: &str) {
    string(out, &chat::words(text));
}

/// `text` as a body: newline and tab kept, every other control character
/// removed, at most [`chat::BODY_MAX`] bytes.
fn body(out: &mut String, text: &str) {
    string(out, &chat::plain(text, chat::BODY_MAX));
}

/// The desk column: all six groups in their fixed order, each with its cards,
/// then the untagged waits, every DECIDE item with its bind and the limits of
/// what the page may compose, the gaps and the archive counts left out.
fn desk(out: &mut String, read: &Read, key: &[u8; 32]) {
    use std::fmt::Write as _;

    let desk = &read.desk;
    out.push_str("{\"groups\":[");
    for (at, group) in Group::ALL.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        out.push_str("{\"group\":");
        string(out, group.word());
        out.push_str(",\"rows\":[");
        let cards = desk
            .groups
            .iter()
            .filter(|(each, _)| each == group)
            .flat_map(|(_, cards)| cards);
        for (at, card) in cards.enumerate() {
            if at > 0 {
                out.push(',');
            }
            row(out, card, read);
        }
        out.push_str("]}");
    }
    out.push_str("],\"untagged\":");
    waits(out, &desk.untagged);
    out.push_str(",\"decide\":");
    decisions(out, &desk.decide, key);
    let _ = write!(
        out,
        ",\"compose\":{{\"slug_max\":{},\"title_max\":{TITLE_MAX},\"answer_max\":{}}}",
        crate::topic::SLUG_MAX,
        super::send::ANSWER_MAX,
    );
    out.push_str(",\"revisit\":");
    revisit(out, desk);
    out.push_str(",\"gaps\":[");
    for (at, gap) in desk.gaps.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        body(out, gap);
    }
    let skipped = desk.skipped;
    let _ = write!(
        out,
        "],\"skipped\":{{\"claimed\":{},\"unproven\":{},\"invalid\":{}}}}}",
        skipped.claimed, skipped.unproven, skipped.invalid
    );
}

/// The Revisit ring as a JSON array: one entry for each Quiet card, in the
/// Quiet group's order, with its slug, title, one line, review time and the
/// slug of the entry that follows it.
fn revisit(out: &mut String, desk: &topics::Column) {
    let quiet: Vec<&Card> = desk
        .groups
        .iter()
        .filter(|(each, _)| *each == Group::Quiet)
        .flat_map(|(_, cards)| cards)
        // A topic that still waits, as for your own line, is not for the walk.
        .filter(|card| !desk.waits.contains_key(&card.slug))
        .collect();
    out.push('[');
    for (at, entry) in crate::topic::revisit(&quiet).iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        out.push_str("{\"slug\":");
        label(out, &entry.slug);
        for (name, text) in [("title", &entry.title), ("line", &entry.line)] {
            out.push_str(",\"");
            out.push_str(name);
            out.push_str("\":");
            match text {
                Some(text) => label(out, text),
                None => out.push_str("null"),
            }
        }
        out.push_str(",\"reviewed\":");
        label(out, &entry.reviewed);
        out.push_str(",\"next\":");
        label(out, &entry.next);
        out.push('}');
    }
    out.push(']');
}

/// One desk row: the card's slug, title, state word, review time and waits.
fn row(out: &mut String, card: &Card, read: &Read) {
    out.push_str("{\"slug\":");
    label(out, &card.slug);
    out.push_str(",\"title\":");
    match &card.title {
        Some(title) => label(out, &title.value),
        None => out.push_str("null"),
    }
    out.push_str(",\"state\":");
    match card
        .state
        .as_ref()
        .and_then(|state| State::parse(&state.value))
    {
        Some(state) => string(out, state.word()),
        None => out.push_str("null"),
    }
    out.push_str(",\"reviewed\":");
    label(out, &card.reviewed);
    out.push_str(",\"progress\":");
    percent(out, card.progress.as_ref(), false);
    out.push_str(",\"running\":");
    running(out, card.running.as_ref(), Some(read));
    out.push_str(",\"waits\":");
    waits(
        out,
        read.desk.waits.get(&card.slug).map_or(&[], Vec::as_slice),
    );
    out.push('}');
}

/// A card's progress as `{"value":<0 to 100>,"at":<time>}`, or `null`; `whole`
/// names the record's session and uuid beside its time, as a field does.
fn percent(out: &mut String, shown: Option<&Field<u8>>, whole: bool) {
    use std::fmt::Write as _;

    let Some(shown) = shown else {
        out.push_str("null");
        return;
    };
    let _ = write!(out, "{{\"value\":{}", shown.value);
    origin_of(out, &shown.origin, whole);
    out.push('}');
}

/// What runs for a card as `{"items":[<labels>],"more":<count>,"at":<time>}`,
/// or `null`. Only the desk supplies the watch read.
fn running(out: &mut String, shown: Option<&Field<Running>>, desk: Option<&Read>) {
    use std::fmt::Write as _;

    let Some(shown) = shown else {
        out.push_str("null");
        return;
    };
    out.push_str("{\"items\":[");
    for (at, item) in shown.value.items.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        label(out, item);
    }
    let _ = write!(out, "],\"more\":{}", shown.value.more);
    if let Some(read) = desk {
        out.push_str(",\"sessions\":[");
        for (i, (name, id)) in shown.value.sessions.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"name\":");
            label(out, name);
            out.push_str(",\"state\":");
            if let Some((uuid, word, at)) = read.fleet.as_ref().and_then(|f| f.live.get(name))
                && id.as_ref() == Some(uuid)
            {
                string(out, word);
                let epoch = at.map_or_else(|| "null".to_owned(), |v| v.to_string());
                let _ = write!(out, ",\"at\":{epoch}");
            } else {
                out.push_str("null,\"at\":null");
            }
            out.push('}');
        }
        let _ = write!(out, "],\"sessions_more\":{}", shown.value.sessions_more);
    }
    origin_of(out, &shown.origin, desk.is_none());
    out.push('}');
}

/// The record time of a progress or running object, behind a comma: its
/// `at`, and with `whole` its session and uuid first.
fn origin_of(out: &mut String, from: &crate::topic::Origin, whole: bool) {
    out.push(',');
    if whole {
        origin(out, from);
    } else {
        out.push_str("\"at\":");
        label(out, &from.at);
    }
}

/// The longest title the page composes for a new topic, in Unicode scalar
/// values. The server names it; the page owns the rule.
const TITLE_MAX: usize = 80;

/// What signs a decision's bind before its facts.
const DECIDE_DOMAIN: &[u8] = b"ae-web decide 1\0";

/// The bind of DECIDE item `item` whose stored text is `text` under listener
/// key `key`: HMAC-SHA256 over the domain, the id, a NUL and the text, as 64
/// lowercase hex. A decision replaced under the same id has another bind, and
/// another listener has its own.
#[must_use]
pub(crate) fn decide_bind(key: &[u8; 32], item: &str, text: &str) -> String {
    let signer = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    super::auth::hex(ring::hmac::sign(&signer, &decide_message(item, text)).as_ref())
}

/// Whether `bind` is [`decide_bind`] of `item` and `text`: the hex is decoded
/// and the tag verified by the HMAC itself, as a nonce is, so no comparison of
/// secret bytes is written here. Anything that is not 64 lowercase hex digits
/// fails.
#[must_use]
pub(crate) fn decide_bind_holds(key: &[u8; 32], item: &str, text: &str, bind: &str) -> bool {
    let Some(tag) = super::nonce::unhex(bind) else {
        return false;
    };
    let signer = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    ring::hmac::verify(&signer, &decide_message(item, text), &tag).is_ok()
}

/// The bytes a bind signs: the domain, the item, a NUL and the stored text.
fn decide_message(item: &str, text: &str) -> Vec<u8> {
    let mut message = DECIDE_DOMAIN.to_vec();
    message.extend_from_slice(item.as_bytes());
    message.push(0);
    message.extend_from_slice(text.as_bytes());
    message
}

/// The DECIDE items as a JSON array in board order: the id, the text, the
/// topics it tags, the choices its text offers and the bind the page sends back
/// with its answer.
fn decisions(out: &mut String, items: &[topics::DecideItem], key: &[u8; 32]) {
    use std::fmt::Write as _;

    out.push('[');
    for (at, each) in items.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        let id = each.item.to_string();
        out.push_str("{\"item\":");
        string(out, &id);
        out.push_str(",\"text\":");
        body(out, &each.text);
        out.push_str(",\"links\":[");
        for (index, link) in each.links.iter().take(crate::desk::MAX_LINKS).enumerate() {
            if index > 0 {
                out.push(',');
            }
            body(out, link);
        }
        out.push_str("],\"tags\":");
        slugs(out, each.tags.iter().map(String::as_str));
        out.push_str(",\"choices\":");
        choices(out, choice::parse(&each.text).as_ref());
        out.push_str(",\"answered\":");
        if let Some((n, label)) = &each.answered {
            let _ = write!(out, "{{\"n\":{n},\"label\":");
            body(out, label);
            out.push('}');
        } else {
            out.push_str("null");
        }
        let _ = write!(out, ",\"needs_you\":{}", each.needs_you);
        if let Some(since) = each.since {
            let _ = write!(out, ",\"since\":{}", since.epoch());
        }
        out.push_str(",\"bind\":");
        string(out, &decide_bind(key, &id, &each.text));
        out.push('}');
    }
    out.push(']');
}

/// `names` as a JSON array of strings.
fn slugs<'a>(out: &mut String, names: impl IntoIterator<Item = &'a str>) {
    out.push('[');
    for (at, name) in names.into_iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        string(out, name);
    }
    out.push(']');
}

/// The choices of a DECIDE text as the page offers them, or `null`.
fn choices(out: &mut String, choices: Option<&Choices>) {
    use std::fmt::Write as _;

    let Some(choices) = choices else {
        out.push_str("null");
        return;
    };
    out.push_str("{\"question\":");
    body(out, &choices.question);
    out.push_str(",\"options\":[");
    for (at, text) in choices.options.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"n\":{},\"label\":", at + 1);
        body(out, text);
        out.push('}');
    }
    out.push_str("],\"recommend\":");
    match choices.recommend {
        Some(number) => {
            let _ = write!(out, "{number}");
        }
        None => out.push_str("null"),
    }
    out.push('}');
}

/// The waits as a JSON array: kind, text, the ask's id and the DECIDE item's.
fn waits(out: &mut String, waits: &[Wait]) {
    out.push('[');
    for (at, wait) in waits.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        out.push_str("{\"kind\":");
        string(out, wait.kind.word());
        out.push_str(",\"text\":");
        body(out, &wait.text);
        out.push_str(",\"id\":");
        match &wait.id {
            Some(id) => label(out, id),
            None => out.push_str("null"),
        }
        if let Some(item) = wait.item {
            out.push_str(",\"item\":");
            string(out, &item.to_string());
        }
        out.push('}');
    }
    out.push(']');
}

/// The `/api/topic/<slug>` document of `slug` in `read`, and its entity tag:
/// the card's group, review time, the origin of its highest-ranked record
/// (`null` for a card no record files), unreadable text, each shown field with
/// the record it came from, its waits, the records that show no field, each
/// with its raw text and its parts ([`record_fields`]), and the topic's chat:
/// its newest [`chat::ROWS_MAX`] tagged turns as state rows and the count of
/// the older ones left out. `None` for a text that is no slug and for a slug no
/// card has.
#[must_use]
pub fn topic(read: &Read, slug: &str) -> Option<(Arc<[u8]>, String)> {
    use std::fmt::Write as _;

    if !crate::topic::is_slug(slug) {
        return None;
    }
    let (group, card) = read.desk.groups.iter().find_map(|(group, cards)| {
        cards
            .iter()
            .find(|card| card.slug == slug)
            .map(|card| (group, card))
    })?;
    let mut out = String::with_capacity(4096);
    out.push_str("{\"slug\":");
    label(&mut out, &card.slug);
    out.push_str(",\"group\":");
    string(&mut out, group.word());
    out.push_str(",\"reviewed\":");
    label(&mut out, &card.reviewed);
    out.push_str(",\"origin\":");
    match read.desk.newest.get(slug) {
        Some(newest) => {
            out.push('{');
            origin(&mut out, newest);
            out.push('}');
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"verdict\":");
    // An open wait holds the topic: it cannot be closed or walked.
    let held = read.desk.waits.contains_key(&card.slug);
    match crate::topic::verdicts(&card.slug, *group).filter(|_| !held) {
        Some(lines) => {
            out.push_str("{\"keep\":");
            label(&mut out, &lines.keep);
            out.push_str(",\"ask\":");
            label(&mut out, &lines.ask);
            out.push_str(",\"close\":");
            // The closing line's start ends in a space the page completes.
            string(&mut out, &lines.close);
            let _ = write!(out, ",\"reason_max\":{}}}", crate::topic::REASON_MAX);
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"unreadable\":");
    match &card.unreadable {
        Some(text) => body(&mut out, text),
        None => out.push_str("null"),
    }
    out.push_str(",\"fields\":{");
    for (at, (name, shown, short)) in [
        ("title", &card.title, true),
        ("state", &card.state, true),
        ("what", &card.what, false),
        ("last", &card.last, false),
        ("next", &card.next, false),
        ("src", &card.src, false),
        ("close", &card.close, false),
    ]
    .into_iter()
    .enumerate()
    {
        if at > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(name);
        out.push_str("\":");
        field(&mut out, shown.as_ref(), short);
    }
    out.push_str(",\"progress\":");
    percent(&mut out, card.progress.as_ref(), true);
    out.push_str(",\"running\":");
    running(&mut out, card.running.as_ref(), None);
    out.push_str("},\"waits\":");
    waits(
        &mut out,
        read.desk.waits.get(slug).map_or(&[], Vec::as_slice),
    );
    out.push_str(",\"history\":[");
    for (at, entry) in card.history.iter().enumerate() {
        if at > 0 {
            out.push(',');
        }
        out.push('{');
        origin(&mut out, &entry.origin);
        out.push_str(",\"text\":");
        body(&mut out, &entry.text);
        out.push_str(",\"fields\":");
        record_fields(&mut out, &entry.text);
        out.push('}');
    }
    out.push_str("],\"turns\":{\"rows\":[");
    let known = known(&read.desk);
    let turns = topic_chats(&read.chat, &known)
        .remove(slug)
        .unwrap_or_default();
    chat_rows(&mut out, turns.rows, &known, &read.base);
    let _ = write!(out, "],\"cut\":{}}}}}", turns.cut);
    let bytes: Arc<[u8]> = out.into_bytes().into();
    let tag = etag(&bytes);
    Some((bytes, tag))
}

/// One shown field: its value, a label when `short`, else a body, and the
/// record it came from; `null` when no record carries it.
fn field(out: &mut String, shown: Option<&Field>, short: bool) {
    let Some(shown) = shown else {
        out.push_str("null");
        return;
    };
    out.push_str("{\"value\":");
    if short {
        label(out, &shown.value);
    } else {
        body(out, &shown.value);
    }
    out.push(',');
    origin(out, &shown.origin);
    out.push('}');
}

/// The parts of checkpoint record `text` as a JSON array of `[name, value]`
/// pairs, a name as a label and a value as a body: the record split at each
/// unescaped `|` as the card reads it ([`record_parts`]), each part at its first
/// `:`, both sides trimmed of ASCII whitespace. An empty part is left out, a
/// part without `:` has the name `""`, and every name is kept, also one the card
/// does not read, such as `review`.
fn record_fields(out: &mut String, text: &str) {
    let trim = |text: &str| {
        text.trim_matches(|ch: char| ch.is_ascii_whitespace())
            .to_owned()
    };
    out.push('[');
    let mut first = true;
    for part in record_parts(text) {
        let (name, value) = match part.split_once(':') {
            Some((name, value)) => (trim(name), trim(value)),
            None => (String::new(), trim(&part)),
        };
        if name.is_empty() && value.is_empty() {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        out.push('[');
        label(out, &name);
        out.push(',');
        body(out, &value);
        out.push(']');
    }
    out.push(']');
}

/// The parts of `text` split at each unescaped `|`, with `\|` read as `|` and
/// `\\` as `\`; any other backslash stays as it is. The card's own split is
/// private to the topic model; `record_parts_split_as_the_card_reads` pins
/// this one to it.
fn record_parts(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '|' => parts.push(std::mem::take(&mut part)),
            '\\' => match chars.clone().next() {
                Some(next @ ('|' | '\\')) => {
                    part.push(next);
                    chars.next();
                }
                _ => part.push('\\'),
            },
            _ => part.push(ch),
        }
    }
    parts.push(part);
    parts
}

/// A record's source session, its uuid and its time, as three labels.
fn origin(out: &mut String, origin: &crate::topic::Origin) {
    out.push_str("\"session\":");
    label(out, &origin.session);
    out.push_str(",\"uuid\":");
    label(out, &origin.uuid);
    out.push_str(",\"at\":");
    label(out, &origin.at);
}

/// `text` as a JSON string: quote, backslash and every ASCII control escaped.
/// An indexed loop, not an iterator chain, so an unoptimized build escapes a
/// full chat within the first-byte budget: the runs that need no escape are
/// copied whole, and a run of one escaped byte is written by doubling.
pub(super) fn string(out: &mut String, text: &str) {
    out.push('"');
    let bytes = text.as_bytes();
    let (mut run, mut at) = (0, 0);
    while at < bytes.len() {
        let byte = bytes[at];
        if byte >= 0x20 && byte != b'"' && byte != b'\\' && byte != 0x7f {
            at += 1;
            continue;
        }
        out.push_str(text.get(run..at).unwrap_or_default());
        let mut end = at + 1;
        while end < bytes.len() && bytes[end] == byte {
            end += 1;
        }
        escapes(out, byte, end - at);
        run = end;
        at = end;
    }
    out.push_str(text.get(run..).unwrap_or_default());
    out.push('"');
}

/// `count` copies of the JSON escape of ASCII byte `byte`, the first written
/// once and the rest copied from it in doubling steps.
fn escapes(out: &mut String, byte: u8, count: usize) {
    use std::fmt::Write as _;

    let start = out.len();
    match byte {
        b'"' => out.push_str("\\\""),
        b'\\' => out.push_str("\\\\"),
        b'\n' => out.push_str("\\n"),
        b'\t' => out.push_str("\\t"),
        b'\r' => out.push_str("\\r"),
        _ => {
            let _ = write!(out, "\\u{byte:04x}");
        }
    }
    let total = (out.len() - start) * count;
    while out.len() - start < total {
        let have = out.len() - start;
        out.extend_from_within(start..start + have.min(total - have));
    }
}

/// The live orchestrator under one state root, read the way the app's panel
/// reads it: one standing console per incarnation, driven through every
/// stage, the journal's proven prefix kept between reads.
pub struct LiveSource {
    root: PathBuf,
    global: PathBuf,
    followed: Mutex<Option<Followed>>,
    /// What the desk keeps for the listener's life.
    sticky: Mutex<Sticky>,
    /// The fleet counter, when this source counts the fleet.
    watch: Option<fleet::Watch>,
}

struct Followed {
    name: String,
    dir: PathBuf,
    uuid: Option<String>,
    console: Console,
    records: Held,
    /// Where the chat's paths resolve, read once for this incarnation.
    base: link::Base,
}

impl LiveSource {
    /// The source for state root `root` whose global config is `global`.
    #[must_use]
    pub fn new(root: PathBuf, global: PathBuf) -> Self {
        Self {
            root,
            global,
            followed: Mutex::new(None),
            sticky: Mutex::new(Sticky::default()),
            watch: None,
        }
    }

    /// This source with the fleet counted by `watch`.
    #[must_use]
    pub fn counting(mut self, watch: fleet::Watch) -> Self {
        self.watch = Some(watch);
        self
    }
}

impl Source for LiveSource {
    fn polled(&self) {
        if let Some(watch) = &self.watch {
            watch.ask();
        }
    }

    /// The recorded work dir of every placed session of the state root, its
    /// meta read and only the meta, and the home.
    fn places(&self) -> Places {
        let scan =
            crate::inventory::durable_meta_records(&crate::inventory::Roots::under(&self.root));
        let work_dirs = scan
            .records
            .iter()
            .filter(|record| record.meta_read == crate::inventory::MetaRead::Parsed)
            .filter_map(|record| record.snapshot.meta.as_ref())
            .filter(|meta| crate::migrate::placed(meta.meta_version(), meta.schema()).is_some())
            .filter_map(|meta| meta.work_dir())
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .collect();
        Places {
            work_dirs,
            home: crate::doors::home(),
        }
    }

    fn read(&self) -> Read {
        let fleet = self.watch.as_ref().and_then(fleet::Watch::count);
        let desk = {
            let mut sticky = self.sticky.lock().unwrap_or_else(PoisonError::into_inner);
            topics::collect(&self.root, &mut sticky)
        };
        let (orchestrator, found, route) = orchestrator(&self.root);
        let mut followed = self.followed.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((name, dir, uuid)) = found else {
            *followed = None;
            return Read {
                orchestrator,
                chat: Chat::default(),
                desk,
                route,
                fleet,
                base: link::Base::default(),
            };
        };
        // Any change of name, place or incarnation opens a fresh console; an
        // unknown incarnation never matches a known one.
        let stale = followed
            .as_ref()
            .is_none_or(|kept| kept.name != name || kept.dir != dir || kept.uuid != uuid);
        if stale {
            *followed = Some(Followed {
                console: Console::open_standing(name.clone(), dir.clone()),
                base: base_of(&dir),
                name,
                dir,
                uuid,
                records: Held::default(),
            });
        }
        let Some(kept) = followed.as_mut() else {
            return Read {
                orchestrator,
                chat: Chat::default(),
                desk,
                route,
                fleet,
                base: link::Base::default(),
            };
        };
        Read {
            orchestrator,
            chat: kept.chat(&self.global, &desk.decide),
            desk,
            route,
            fleet,
            base: kept.base.clone(),
        }
    }
}

/// The link base of the session at state dir `dir`, as the app's lane has it
/// (`app::overview::of`): the work dir its meta records and the home. Nothing
/// is guessed: no recorded work dir, no base dir.
fn base_of(dir: &Path) -> link::Base {
    let work = crate::meta::read_bytes(dir)
        .ok()
        .map(|meta| crate::lifecycle::meta_value(&meta, "work_dir"))
        .filter(|work| !work.is_empty());
    link::Base {
        dir: work,
        home: crate::doors::home().and_then(|home| home.to_str().map(str::to_owned)),
    }
}

impl Followed {
    /// The chat, the console driven through every stage it has left.
    fn chat(&mut self, global: &Path, decisions: &[topics::DecideItem]) -> Chat {
        let records = &mut self.records;
        let mut snapshot = |dir: &Path| RecordSnapshot::read_with(dir, || records.session(dir));
        let mut read =
            crate::app::read_lane(&mut self.console, Reach::Every, global, &mut snapshot);
        for _ in 1..STAGES_MAX {
            if !read.read || !self.console.staging(Reach::Every) {
                break;
            }
            read = crate::app::read_lane(&mut self.console, Reach::Every, global, &mut snapshot);
        }
        let main = self.console.seats().ok().and_then(|seats| {
            let named = seats.iter().find(|seat| seat.slot == "main");
            named
                .or_else(|| seats.first())
                .map(|seat| seat.name.clone())
        });
        Chat {
            steer: read.steer,
            ..chat::rows(&read.lane, main.as_deref().unwrap_or_default(), decisions)
        }
    }
}

/// The session a read follows: its name, directory and incarnation.
type Found = Option<(String, PathBuf, Option<String>)>;

/// The orchestrator's standing under `root`, and the session to read when
/// one holds the role: its name, its directory and the incarnation to follow
/// (proven live, or recorded by a meta that still proves the seat).
fn orchestrator(root: &Path) -> (Orchestrator, Found, Option<RouteFacts>) {
    let name = match crate::settings_menu::role_holder(root) {
        Ok(Some(name)) => name,
        Ok(None) => return (Orchestrator::default(), None, None),
        Err(why) => {
            let seat = Orchestrator {
                name: None,
                state: Standing::Gap,
                why,
            };
            return (seat, None, None);
        }
    };
    let Some(dir) = crate::console::locate(root, &name) else {
        let seat = Orchestrator {
            name: Some(name),
            state: Standing::Gap,
            why: "no session directory holds the role's session".to_owned(),
        };
        return (seat, None, None);
    };
    match crate::console::target::prove_role(root, &name, &dir) {
        Ok((uuid, server)) => {
            let seat = Orchestrator {
                name: Some(name.clone()),
                state: Standing::Proven,
                why: String::new(),
            };
            let route =
                route_of(name.clone(), dir.clone(), uuid.clone(), server).map(|(facts, _)| facts);
            (seat, Some((name, dir, Some(uuid))), route)
        }
        Err(why) => {
            // Not proven live: the directory still has to prove the seat by
            // its own meta, read again now, and that meta's incarnation is the
            // one to follow, so a stopped seat replaced in place is followed.
            let meta = crate::meta::read_bytes(&dir)
                .ok()
                .filter(|meta| crate::meta::is_seat(meta, root));
            let Some(meta) = meta else {
                let seat = Orchestrator {
                    name: Some(name),
                    state: Standing::Gap,
                    why: "the role's session no longer proves the orchestrator seat".to_owned(),
                };
                return (seat, None, None);
            };
            let uuid =
                crate::archive::canonical_uuid(&crate::lifecycle::meta_value(&meta, "session_id"));
            let seat = Orchestrator {
                name: Some(name.clone()),
                state: Standing::Stopped,
                why,
            };
            (
                seat,
                Some((name, dir, (!uuid.is_empty()).then_some(uuid))),
                None,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use super::{
        Cache, Card, Group, LiveSource, Read, RouteFacts, Source, Standing, Wait, chat, decisions,
        desk, render, route_id, string, topic, topics,
    };
    use crate::inventory::ServerId;
    use crate::json::{self, Value};
    use crate::meta::Selector;
    use crate::topic::{Entry, Origin};
    use crate::web::clock::Clock;
    use crate::web::topics::WaitKind;

    /// One monotonic instant for every thread; the wall second a thread
    /// named `late` reads is one behind every other thread's, and its first
    /// wall reading is reported.
    struct Split {
        at: Instant,
        sampled: Mutex<Option<Sender<()>>>,
    }

    impl Clock for Split {
        fn now(&self) -> Instant {
            self.at
        }

        fn epoch(&self) -> i64 {
            if std::thread::current().name() != Some("late") {
                return 101;
            }
            let taken = self
                .sampled
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(sampled) = taken {
                let _ = sampled.send(());
            }
            100
        }
    }

    /// A source whose first read waits for its gate.
    struct Gated {
        reads: AtomicUsize,
        gate: Mutex<Option<Receiver<()>>>,
    }

    impl Source for Gated {
        fn read(&self) -> Read {
            if self.reads.fetch_add(1, Ordering::SeqCst) == 0 {
                let gate = self
                    .gate
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(gate) = gate {
                    let _ = gate.recv();
                }
            }
            Read::default()
        }
    }

    #[test]
    fn a_worker_that_waited_for_the_cache_never_reads_again_within_the_second() {
        let (sampled_tx, sampled) = mpsc::channel();
        let (open, gate) = mpsc::channel::<()>();
        let clock = Arc::new(Split {
            at: Instant::now(),
            sampled: Mutex::new(Some(sampled_tx)),
        });
        let source = Arc::new(Gated {
            reads: AtomicUsize::new(0),
            gate: Mutex::new(Some(gate)),
        });
        let cache = Arc::new(Cache::default());
        let first = {
            let (cache, clock, source) = (cache.clone(), clock.clone(), source.clone());
            std::thread::spawn(move || cache.get(&*clock, &*source, "v", &[0; 32]))
        };
        let started = Instant::now();
        while source.reads.load(Ordering::SeqCst) == 0 && started.elapsed() < Duration::from_secs(5)
        {
            std::thread::yield_now();
        }
        let late = {
            let (cache, clock, source) = (cache.clone(), clock.clone(), source.clone());
            std::thread::Builder::new()
                .name("late".to_owned())
                .spawn(move || cache.get(&*clock, &*source, "v", &[0; 32]))
                .unwrap_or_else(|error| panic!("spawn: {error}"))
        };
        // A reader that samples its second before the lock does so now.
        let _ = sampled.recv_timeout(Duration::from_millis(300));
        drop(open);
        let first = first.join().unwrap_or_else(|_| panic!("first reader"));
        let late = late.join().unwrap_or_else(|_| panic!("late reader"));
        assert_eq!(source.reads.load(Ordering::SeqCst), 1);
        assert_eq!(first.read_at, 101);
        assert_eq!(late.read_at, 101);
    }

    fn escaped(text: &str) -> String {
        let mut out = String::new();
        string(&mut out, text);
        out
    }

    #[test]
    fn runs_of_one_escape_and_mixed_escapes_write_every_byte() {
        assert_eq!(escaped(""), r#""""#);
        assert_eq!(escaped("plain é"), r#""plain é""#);
        assert_eq!(escaped("\t"), r#""\t""#);
        assert_eq!(escaped(&"\t".repeat(7)), format!("\"{}\"", r"\t".repeat(7)));
        assert_eq!(
            escaped("a\t\t\tb\"\"\\\u{1}\u{1}\u{7f}\r\nz"),
            r#""a\t\t\tb\"\"\\\u0001\u0001\u007f\r\nz""#
        );
        assert_eq!(escaped("\n\t\n\t"), r#""\n\t\n\t""#);
    }

    /// A scratch state root removed when it drops.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new() -> Self {
            static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
            let sequence = SEQUENCE.fetch_add(1, Ordering::SeqCst);
            let root =
                std::env::temp_dir().join(format!("ae-web-live-{}-{sequence}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap_or_else(|error| panic!("scratch: {error}"));
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn seat_meta(root: &std::path::Path, dir: &std::path::Path, uuid: &str) {
        seat_meta_and(root, dir, uuid, "");
    }

    /// [`seat_meta`] with the meta lines `more` after the seat's own.
    fn seat_meta_and(root: &std::path::Path, dir: &std::path::Path, uuid: &str, more: &str) {
        let meta = format!(
            "schema=2\nsession=stopped-seat\nsession_id={uuid}\nlayout=lead-pair\nseat.main=lead\n\
             meta_agent=true\nlocal_config={}\ntmux_server_kind=socket\ntmux_server={}\n{more}",
            root.join("orchestrator.config").display(),
            root.join("no-server").display(),
        );
        std::fs::write(dir.join("meta"), meta).unwrap_or_else(|error| panic!("meta: {error}"));
    }

    fn replaced(read: &Read) -> bool {
        read.chat
            .coverage
            .iter()
            .any(|line| line.contains("replaced or renamed"))
    }

    #[test]
    fn a_stopped_role_replaced_in_place_is_followed_to_its_new_incarnation() {
        let scratch = Scratch::new();
        let root = scratch.0.clone();
        std::fs::write(
            root.join("orchestrator.config"),
            "[workspace]\norchestrator = true\n",
        )
        .unwrap_or_else(|error| panic!("overlay: {error}"));
        let dir = root.join("sessions").join("stopped-seat");
        std::fs::create_dir_all(dir.join("messages"))
            .unwrap_or_else(|error| panic!("session: {error}"));
        std::fs::write(dir.join("events.jsonl"), "")
            .unwrap_or_else(|error| panic!("journal: {error}"));
        seat_meta(&root, &dir, "0199c0de-1111-4890-abcd-ef0123456789");
        let source = LiveSource::new(root.clone(), root.join("config"));
        let first = source.read();
        assert_eq!(first.orchestrator.state, Standing::Stopped, "{first:?}");
        assert!(!replaced(&first), "{:?}", first.chat.coverage);

        seat_meta(&root, &dir, "0199c0de-2222-4890-abcd-ef0123456789");
        let second = source.read();
        assert_eq!(second.orchestrator.state, Standing::Stopped, "{second:?}");
        assert!(!replaced(&second), "{:?}", second.chat.coverage);
    }

    /// The plan's route binding (plan-final.md, "Route binding"): the route id
    /// is an HMAC over the target the page shows, its role-proof facts among
    /// it, and the tmux server the role proof found the session on is one of
    /// them. Facts that differ only in that server sign different ids, so a
    /// draft written against a session on one server is never carried to a
    /// same-named session on another.
    #[test]
    fn the_route_id_changes_when_only_the_tmux_server_changes() {
        let key = [7_u8; 32];
        let on = |server: ServerId| {
            route_id(
                &key,
                &RouteFacts {
                    uuid: "0b6f6a43-1f4e-4c1e-9a52-3d2b8c1e7f00".to_owned(),
                    to: "orch".to_owned(),
                    seat: "lead".to_owned(),
                    seats: vec![("main".to_owned(), "lead".to_owned(), "l-1".to_owned())],
                    dir: PathBuf::from("/state/orch"),
                    server,
                },
            )
        };
        let ambient = on(ServerId::Ambient);
        let named = on(ServerId::Selected(Selector::Name("work".to_owned())));
        let socket = on(ServerId::Selected(Selector::Socket(PathBuf::from(
            "/tmp/tmux-501/work",
        ))));
        assert_ne!(ambient, named, "ambient and a named server");
        assert_ne!(ambient, socket, "ambient and a socket");
        assert_ne!(named, socket, "a named server and a socket");
    }

    /// The members of the JSON array `value`.
    fn array(value: Option<&Value>) -> &[Value] {
        match value {
            Some(Value::Arr(members)) => members,
            other => panic!("no array: {other:?}"),
        }
    }

    /// RFC 8259 §5: the values of an array are separated by commas. `desk`
    /// writes the rows of each group, the waits of each card, the untagged
    /// waits and the gaps as arrays; with two members in each, the column is
    /// still one JSON value to ae's own parser.
    #[test]
    fn every_desk_array_of_two_members_parses_as_json() {
        let wait = |text: &str| Wait {
            kind: WaitKind::Ask,
            text: text.to_owned(),
            id: Some(format!("r-{text}")),
            item: None,
        };
        let mut column = topics::Column {
            groups: Group::ALL
                .iter()
                .map(|group| (*group, Vec::new()))
                .collect(),
            untagged: vec![wait("three"), wait("four")],
            decide: [1, 2]
                .into_iter()
                .map(|number| topics::DecideItem {
                    item: crate::desk::Id {
                        section: crate::desk::Section::Decide,
                        number,
                    },
                    text: format!("choose #a #b {number}"),
                    tags: vec!["a".to_owned(), "b".to_owned()],
                    links: Vec::new(),
                    ask: None,
                    answered: None,
                    needs_you: true,
                    since: None,
                })
                .collect(),
            gaps: vec!["the first gap".to_owned(), "the second gap".to_owned()],
            ..topics::Column::default()
        };
        if let Some((_, cards)) = column.groups.first_mut() {
            cards.extend([Card::bare("alpha"), Card::bare("beta")]);
        }
        column
            .waits
            .insert("alpha".to_owned(), vec![wait("one"), wait("two")]);
        let mut out = String::new();
        let read = Read {
            desk: column,
            ..Read::default()
        };
        desk(&mut out, &read, &[7; 32]);
        let parsed = json::parse(&out).unwrap_or_else(|error| panic!("{error}: {out}"));
        let groups = array(parsed.get("groups"));
        let rows = array(groups.first().and_then(|each| each.get("rows")));
        assert_eq!(rows.len(), 2, "the rows of one group: {out}");
        let waits = array(rows.first().and_then(|each| each.get("waits")));
        assert_eq!(waits.len(), 2, "the waits of one card: {out}");
        assert_eq!(array(parsed.get("untagged")).len(), 2, "untagged: {out}");
        let decide = array(parsed.get("decide"));
        assert_eq!(decide.len(), 2, "decide: {out}");
        assert_eq!(
            array(decide.first().and_then(|each| each.get("tags"))).len(),
            2,
            "the tags of one decision: {out}"
        );
        assert_eq!(array(parsed.get("gaps")).len(), 2, "gaps: {out}");
    }

    /// A card's progress and running list ride its desk row and its card
    /// read, each with the time of the record that carried it, so a write of
    /// either changes the state bytes; a card without them says `null`, an
    /// item is cut to one line, and the card read names the record's session.
    #[test]
    fn progress_and_running_ride_the_row_and_the_card_read() {
        use crate::topic::{Field, Running};
        let origin = |at: &str| Origin {
            session: "orch".to_owned(),
            uuid: "0b6f6a43-1f4e-4c1e-9a52-3d2b8c1e7f00".to_owned(),
            at: at.to_owned(),
        };
        let mut card = Card::bare("alpha");
        card.progress = Some(Field {
            value: 42,
            origin: origin("2026-12-06T10:00:00Z"),
        });
        card.running = Some(Field {
            value: Running {
                items: ["build", "a\nb", "c", "d", "e", "f"]
                    .map(str::to_owned)
                    .to_vec(),
                more: 3,
                ..Running::default()
            },
            origin: origin("2026-12-06T10:01:00Z"),
        });
        let mut read = Read::default();
        read.desk.groups = vec![(Group::Moving, vec![card, Card::bare("bare")])];
        let mut out = String::new();
        desk(&mut out, &read, &[7; 32]);
        let parsed = json::parse(&out).unwrap_or_else(|error| panic!("{error}: {out}"));
        let groups = array(parsed.get("groups"));
        let rows = array(groups.get(1).and_then(|each| each.get("rows")));
        let number = |value: Option<&Value>, name: &str| match value.and_then(|each| each.get(name))
        {
            Some(Value::Num(number)) => Some(*number),
            _ => None,
        };
        let alpha = rows.first();
        let progress = alpha.and_then(|each| each.get("progress"));
        assert_eq!(number(progress, "value"), Some(42), "{out}");
        assert_eq!(
            progress.and_then(|each| each.get_str("at")),
            Some("2026-12-06T10:00:00Z"),
            "{out}"
        );
        let running = alpha.and_then(|each| each.get("running"));
        let items: Vec<&str> = array(running.and_then(|each| each.get("items")))
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(items, ["build", "ab", "c", "d", "e", "f"], "{out}");
        assert_eq!(number(running, "more"), Some(3), "{out}");
        assert_eq!(
            running.and_then(|each| each.get_str("at")),
            Some("2026-12-06T10:01:00Z"),
            "{out}"
        );
        let bare = rows.get(1);
        assert!(
            matches!(
                bare.and_then(|each| each.get("progress")),
                Some(Value::Null)
            ),
            "{out}"
        );
        assert!(
            matches!(bare.and_then(|each| each.get("running")), Some(Value::Null)),
            "{out}"
        );

        let (bytes, _) = topic(&read, "alpha").unwrap_or_else(|| panic!("no topic alpha"));
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let card = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        let fields = card.get("fields");
        let progress = fields.and_then(|each| each.get("progress"));
        assert_eq!(number(progress, "value"), Some(42), "{text}");
        assert_eq!(
            progress.and_then(|each| each.get_str("session")),
            Some("orch"),
            "{text}"
        );
        assert_eq!(
            progress.and_then(|each| each.get_str("at")),
            Some("2026-12-06T10:00:00Z"),
            "{text}"
        );
        let running = fields.and_then(|each| each.get("running"));
        assert_eq!(number(running, "more"), Some(3), "{text}");
        assert_eq!(
            running.and_then(|each| each.get_str("uuid")),
            Some("0b6f6a43-1f4e-4c1e-9a52-3d2b8c1e7f00"),
            "{text}"
        );
    }

    /// A turn's tags come from its own text: removing a control character for
    /// the page makes no tag.
    #[test]
    fn removing_a_control_character_makes_no_tag() {
        let mut read = Read::default();
        read.desk.groups = vec![(Group::Moving, vec![Card::bare("smoke")])];
        read.chat.rows = vec![chat::Row {
            body: "#smo\u{1}ke".to_owned(),
            ..chat::Row::default()
        }];
        let snapshot = render(Arc::new(read), "v", 0, &[7; 32]);
        let text = String::from_utf8_lossy(&snapshot.body).into_owned();
        let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        let rows = array(parsed.get("chat").and_then(|each| each.get("rows")));
        let row = rows.first().unwrap_or_else(|| panic!("no row: {text}"));
        assert_eq!(row.get_str("body"), Some("#smoke"), "{text}");
        assert!(array(row.get("tags")).is_empty(), "{text}");
    }

    #[test]
    fn rw_the_fleet_object_carries_a_known_unread_relay_count() {
        let read = Read {
            fleet: Some(super::fleet::Count {
                unread_relays: Some(crate::digest::UnreadRelayCount::Known {
                    count: 3,
                    incomplete: true,
                }),
                ..super::fleet::Count::default()
            }),
            ..Read::default()
        };
        let snapshot = render(Arc::new(read), "v", 0, &[7; 32]);
        let text = String::from_utf8_lossy(&snapshot.body);
        let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        let fleet = parsed
            .get("fleet")
            .unwrap_or_else(|| panic!("no fleet: {text}"));
        assert_eq!(
            fleet.get("unread_relays").map(Value::render).as_deref(),
            Some("3")
        );
        assert_eq!(fleet.get("unread_relays_partial"), Some(&Value::Bool(true)));
    }

    #[test]
    fn rw_the_fleet_wire_keeps_unknown_relay_evidence_when_ordinary_counts_are_unavailable() {
        use crate::digest::UnreadRelayCount;
        let reason = "meta unreadable: lost";
        for unavailable in [false, true] {
            let read = Read {
                fleet: Some(super::fleet::Count {
                    unavailable,
                    unread_relays: Some(UnreadRelayCount::Unknown(reason.to_owned())),
                    ..super::fleet::Count::default()
                }),
                ..Read::default()
            };
            let snapshot = render(Arc::new(read), "v", 0, &[7; 32]);
            let text = String::from_utf8_lossy(&snapshot.body);
            let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
            let fleet = parsed
                .get("fleet")
                .unwrap_or_else(|| panic!("no fleet: {text}"));
            assert_eq!(fleet.get_str("unread_relays_unknown"), Some(reason));
            assert!(fleet.get("unread_relays").is_none());
            assert_eq!(fleet.get("sessions").is_none(), unavailable);
            assert_eq!(
                fleet.get("unavailable"),
                unavailable.then_some(&Value::Bool(true))
            );
        }
    }

    /// The wire keeps working and background separate, with sessions first.
    #[test]
    fn the_fleet_object_carries_the_session_count_first() {
        let read = Read {
            fleet: Some(super::fleet::Count {
                sessions: 5,
                agents: 28,
                working: 9,
                background: 2,
                needy: 2,
                partial: true,
                unavailable: false,
                unread_relays: None,
                dead: vec![("review".to_owned(), "gate".to_owned())],
                dead_total: 21,
                live: std::collections::BTreeMap::new(),
            }),
            ..Read::default()
        };
        let snapshot = render(Arc::new(read), "v", 0, &[7; 32]);
        let text = String::from_utf8_lossy(&snapshot.body).into_owned();
        let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        let Some(Value::Obj(fleet)) = parsed.get("fleet") else {
            panic!("no fleet object: {text}");
        };
        let seen: Vec<(&str, String)> = fleet
            .iter()
            .map(|(key, value)| (key.as_str(), value.render()))
            .collect();
        assert_eq!(
            seen,
            [
                ("sessions", "5".to_owned()),
                ("agents", "28".to_owned()),
                ("working", "9".to_owned()),
                ("background", "2".to_owned()),
                ("needy", "2".to_owned()),
                ("partial", "true".to_owned()),
                ("dead", r#"[{"session":"review","seat":"gate"}]"#.to_owned()),
                ("dead_total", "21".to_owned()),
            ],
            "{text}"
        );
        let read = Read::default();
        let snapshot = render(Arc::new(read), "v", 0, &[7; 32]);
        let text = String::from_utf8_lossy(&snapshot.body).into_owned();
        let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        assert_eq!(parsed.get("fleet"), Some(&Value::Null), "{text}");
    }

    /// docs/web.md "Links": a row's links carry UTF-16 ranges of its served
    /// text, a file link the route's href without its `:line`, a web link its
    /// URL; the snapshot names every file path, and a one-segment path stays
    /// text.
    #[test]
    fn a_row_carries_its_links_in_utf16_ranges_and_the_snapshot_its_file_paths() {
        let mut read = Read::default();
        read.base.dir = Some("/w".to_owned());
        read.chat.rows = vec![chat::Row {
            body: "\u{fc}\u{1f600} /a/b.md:3 src/x.rs https://e.x/y /open".to_owned(),
            ..chat::Row::default()
        }];
        let snapshot = render(Arc::new(read), "v", 0, &[7; 32]);
        let text = String::from_utf8_lossy(&snapshot.body).into_owned();
        let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        let rows = array(parsed.get("chat").and_then(|each| each.get("rows")));
        let row = rows.first().unwrap_or_else(|| panic!("no row: {text}"));
        let links: Vec<(Option<i64>, Option<i64>, Option<&str>)> = array(row.get("links"))
            .iter()
            .map(|link| {
                let number = |key| match link.get(key) {
                    Some(Value::Num(number)) => Some(*number),
                    _ => None,
                };
                (number("from"), number("to"), link.get_str("href"))
            })
            .collect();
        assert_eq!(
            links,
            [
                (Some(4), Some(13), Some("/file/a/b.md")),
                (Some(14), Some(22), Some("/file/w/src/x.rs")),
                (Some(23), Some(36), Some("https://e.x/y")),
            ],
            "{text}"
        );
        let files: Vec<&str> = snapshot.files.iter().map(String::as_str).collect();
        assert_eq!(files, ["/a/b.md", "/w/src/x.rs"]);
    }

    /// T1 wire: a DECIDE item offers the choices its text reads as, `null`
    /// when it reads as none, and carries no `reserved` field: the retired
    /// marker is inert text and the row keeps the board's own bytes.
    #[test]
    fn a_decision_carries_its_choices_and_no_reserved_field() {
        let item = |number, text: &str| topics::DecideItem {
            item: crate::desk::Id {
                section: crate::desk::Section::Decide,
                number,
            },
            text: text.to_owned(),
            tags: Vec::new(),
            links: Vec::new(),
            ask: None,
            answered: None,
            needs_you: true,
            since: None,
        };
        let mut out = String::new();
        decisions(
            &mut out,
            &[
                item(1, "Ship? 1) Yes 2) No (recommend 2) #reserved"),
                item(2, "Wait? 1) Now 2) Later #reserved_x"),
                item(3, "Prose only #reserved"),
            ],
            &[7; 32],
        );
        let parsed = json::parse(&out).unwrap_or_else(|error| panic!("{error}: {out}"));
        let seen: Vec<(bool, String, String)> = array(Some(&parsed))
            .iter()
            .map(|each| {
                let field = |key| each.get(key).map(Value::render).unwrap_or_default();
                (
                    each.get("reserved").is_some(),
                    field("text"),
                    field("choices"),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                (
                    false,
                    r#""Ship? 1) Yes 2) No (recommend 2) #reserved""#.to_owned(),
                    r#"{"question":"Ship?","options":[{"n":1,"label":"Yes"},{"n":2,"label":"No"}],"recommend":2}"#.to_owned(),
                ),
                (
                    false,
                    r#""Wait? 1) Now 2) Later #reserved_x""#.to_owned(),
                    r#"{"question":"Wait?","options":[{"n":1,"label":"Now"},{"n":2,"label":"Later #reserved_x"}],"recommend":null}"#.to_owned(),
                ),
                (
                    false,
                    r#""Prose only #reserved""#.to_owned(),
                    "null".to_owned(),
                ),
            ],
            "{out}"
        );
    }

    /// RFC 8259 §5 for the topic document: a card with two history entries
    /// answers a `history` array of two members in one JSON value.
    #[test]
    fn a_topic_with_two_history_entries_parses_as_json() {
        let entry = |at: usize, text: &str| Entry {
            origin: Origin {
                session: "orch".to_owned(),
                uuid: "0b6f6a43-1f4e-4c1e-9a52-3d2b8c1e7f00".to_owned(),
                at: format!("2026-11-23T10:0{at}:00Z"),
            },
            rank: (0, at),
            text: text.to_owned(),
        };
        let mut card = Card::bare("alpha");
        card.history = vec![entry(1, "the first record"), entry(2, "the second record")];
        let mut read = Read::default();
        read.desk.groups = vec![(Group::NeedsYou, vec![card])];
        let (bytes, _) = topic(&read, "alpha").unwrap_or_else(|| panic!("no topic alpha"));
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        assert_eq!(array(parsed.get("history")).len(), 2, "{text}");
    }

    /// The page's split of a record reads every known field as the card does
    /// (`topic::parse_record`): escaped pipes and backslashes, a name given
    /// twice, an empty value, a part without `:` and space around both sides.
    #[test]
    fn record_parts_split_as_the_card_reads() {
        let records = [
            r"title: A \| B | state: quiet | what: a\\b\x | audit: kept",
            r" next :  later  | next: latest | last: | src: c:\path | plain words",
            r"close: done\| | | state:moving|title:x\\|y",
        ];
        for text in records {
            let mut found = crate::topic::Fields::default();
            for part in super::record_parts(text) {
                let Some((name, value)) = part.split_once(':') else {
                    continue;
                };
                let value = value.trim_matches(|ch: char| ch.is_ascii_whitespace());
                let slot = match name.trim_matches(|ch: char| ch.is_ascii_whitespace()) {
                    "title" => &mut found.title,
                    "state" => &mut found.state,
                    "what" => &mut found.what,
                    "last" => &mut found.last,
                    "next" => &mut found.next,
                    "src" => &mut found.src,
                    "close" => &mut found.close,
                    _ => continue,
                };
                if !value.is_empty() {
                    *slot = Some(value.to_owned());
                }
            }
            assert_eq!(found, crate::topic::parse_record(text), "{text}");
        }
    }

    /// docs/web.md: a card names the origin of its highest-ranked record, and
    /// each earlier record carries its parts as `[name, value]` pairs: every
    /// name kept, a part without `:` nameless, an empty part left out.
    #[test]
    fn a_topic_names_its_newest_origin_and_splits_each_earlier_record() {
        fn pair(value: &Value) -> Vec<&str> {
            match value {
                Value::Arr(both) => both.iter().filter_map(Value::as_str).collect(),
                other => panic!("no pair: {other:?}"),
            }
        }
        let newest = Origin {
            session: "orch".to_owned(),
            uuid: "0b6f6a43-1f4e-4c1e-9a52-3d2b8c1e7f00".to_owned(),
            at: "2026-11-23T10:09:00Z".to_owned(),
        };
        let mut card = Card::bare("alpha");
        card.history = vec![Entry {
            origin: newest.clone(),
            rank: (0, 1),
            text: r"title: A \| B |  | review: keep | loose words | audit: a\\b".to_owned(),
        }];
        let mut read = Read::default();
        read.desk.groups = vec![(Group::Quiet, vec![card, Card::bare("bare")])];
        read.desk.newest.insert("alpha".to_owned(), newest);
        let (bytes, _) = topic(&read, "alpha").unwrap_or_else(|| panic!("no topic alpha"));
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        let origin = parsed.get("origin");
        let word = |name: &str| origin.and_then(|value| value.get_str(name));
        assert_eq!(word("session"), Some("orch"), "{text}");
        assert_eq!(
            word("uuid"),
            Some("0b6f6a43-1f4e-4c1e-9a52-3d2b8c1e7f00"),
            "{text}"
        );
        assert_eq!(word("at"), Some("2026-11-23T10:09:00Z"), "{text}");
        let history = array(parsed.get("history"));
        let fields = array(history.first().and_then(|each| each.get("fields")));
        let pairs: Vec<Vec<&str>> = fields.iter().map(pair).collect();
        let want = [
            ["title", "A | B"],
            ["review", "keep"],
            ["", "loose words"],
            ["audit", r"a\b"],
        ];
        assert_eq!(pairs, want, "{text}");
        let (bytes, _) = topic(&read, "bare").unwrap_or_else(|| panic!("no topic bare"));
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        assert!(matches!(parsed.get("origin"), Some(Value::Null)), "{text}");
    }

    /// docs/web.md "Formatting" and "Links": a topic's chat is written as the
    /// state rows are, its Markdown read. The file route's census of it reads
    /// the served text alone, so it holds a refused destination as well.
    #[test]
    fn a_topic_chat_is_formatted_and_its_census_reads_the_served_text() {
        let mut read = Read::default();
        read.desk.groups = vec![(Group::Moving, vec![Card::bare("alpha")])];
        read.chat.older = vec![chat::Row {
            kind: "answer".to_owned(),
            who: "lead".to_owned(),
            body: "#alpha **k** [x](/w/refused.md)".to_owned(),
            ..chat::Row::default()
        }];
        let (bytes, _) = topic(&read, "alpha").unwrap_or_else(|| panic!("no topic"));
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(text.contains(r#""links":[],"md":"#), "{text}");
        let snapshot = render(Arc::new(read), "v", 0, &[7; 32]);
        assert!(snapshot.files.is_empty(), "{:?}", snapshot.files);
        let linked: Vec<&str> = snapshot.linked().iter().map(String::as_str).collect();
        assert_eq!(linked, ["/w/refused.md"]);
    }

    /// docs/web.md: the state document carries the newest [`chat::ROWS_MAX`] turns
    /// and, outside that count, every paused message below them.
    #[test]
    fn the_state_rows_keep_every_paused_message_outside_the_cap() {
        let row = |kind: &str, at: usize| chat::Row {
            kind: kind.to_owned(),
            body: format!("{kind} {at}"),
            ..chat::Row::default()
        };
        let mut read = Read::default();
        read.chat.rows = (0..=chat::ROWS_MAX).map(|at| row("fleet", at)).collect();
        let standing = (0..=chat::ROWS_MAX).map(|at| row(chat::PAUSED, at));
        read.chat.rows.extend(standing);
        let snapshot = render(Arc::new(read), "v", 0, &[7; 32]);
        let text = String::from_utf8_lossy(&snapshot.body).into_owned();
        let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
        let chat = parsed.get("chat");
        let rows = array(chat.and_then(|chat| chat.get("rows")));
        let bodies: Vec<&str> = rows.iter().filter_map(|row| row.get_str("body")).collect();
        assert_eq!(bodies.len(), chat::ROWS_MAX + chat::ROWS_MAX + 1);
        assert_eq!(bodies.first(), Some(&"fleet 1"), "the oldest turn is cut");
        assert_eq!(bodies.get(chat::ROWS_MAX), Some(&"paused 0"));
        assert!(text.contains(r#""cut":1}"#), "the cut turn is counted");
    }

    /// docs/web.md "Topic tags": a topic document carries the newest
    /// [`chat::ROWS_MAX`] turns that tag the topic, older ones than the state's
    /// rows included, oldest first, and counts the rest; a turn that tags two
    /// topics is in both. The file route may serve the files that the state rows
    /// and the topic chats link, and no file of a turn that no page is served.
    #[test]
    fn a_topic_chat_reaches_past_the_state_rows_and_admits_only_what_it_serves() {
        let turn = |body: String| chat::Row {
            body,
            ..chat::Row::default()
        };
        let mut read = Read::default();
        read.desk.groups = vec![(Group::Moving, vec![Card::bare("alpha"), Card::bare("beta")])];
        read.chat.older = (0..=chat::ROWS_MAX)
            .map(|at| turn(format!("#alpha /w/old{at}.md")))
            .collect();
        read.chat.rows = vec![
            turn("#alpha #beta /w/both.md".to_owned()),
            turn("/w/plain.md".to_owned()),
        ];
        let turns = |read: &Read, slug: &str| {
            let (bytes, _) = topic(read, slug).unwrap_or_else(|| panic!("no topic {slug}"));
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let parsed = json::parse(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
            let turns = parsed.get("turns");
            let bodies: Vec<String> = array(turns.and_then(|each| each.get("rows")))
                .iter()
                .filter_map(|row| row.get_str("body").map(str::to_owned))
                .collect();
            let cut = match turns.and_then(|each| each.get("cut")) {
                Some(Value::Num(number)) => *number,
                other => panic!("no cut: {other:?}"),
            };
            (bodies, cut)
        };
        let (alpha, cut) = turns(&read, "alpha");
        assert_eq!((alpha.len(), cut), (chat::ROWS_MAX, 2));
        assert_eq!(alpha.first().map(String::as_str), Some("#alpha /w/old2.md"));
        assert_eq!(
            alpha.last().map(String::as_str),
            Some("#alpha #beta /w/both.md")
        );
        assert_eq!(
            turns(&read, "beta"),
            (vec!["#alpha #beta /w/both.md".to_owned()], 0)
        );
        let snapshot = render(Arc::new(read), "v", 0, &[7; 32]);
        let state: Vec<&str> = snapshot.files.iter().map(String::as_str).collect();
        assert_eq!(state, ["/w/both.md", "/w/plain.md"]);
        let linked = snapshot.linked();
        assert_eq!(linked.len(), chat::ROWS_MAX + 1, "{linked:?}");
        for served in ["/w/both.md", "/w/plain.md", "/w/old2.md", "/w/old500.md"] {
            assert!(linked.contains(served), "{served}");
        }
        for cut in ["/w/old0.md", "/w/old1.md"] {
            assert!(!linked.contains(cut), "{cut}");
        }
    }

    /// Any change of place opens a fresh console, even with the same name and
    /// incarnation. Only a raced read reaches that in a real tree: the role's
    /// `sessions/<name>` vanishes between the role census and the session
    /// lookup while a nested record of the same name and incarnation exists.
    /// The test seeds the state such a raced read leaves, the kept console at
    /// the nested place, and the next read must follow the seat's own place.
    #[test]
    fn a_seat_followed_at_another_place_is_followed_at_its_own_place_again() {
        let scratch = Scratch::new();
        let root = scratch.0.clone();
        std::fs::write(
            root.join("orchestrator.config"),
            "[workspace]\norchestrator = true\n",
        )
        .unwrap_or_else(|error| panic!("overlay: {error}"));
        let dir = root.join("sessions").join("stopped-seat");
        std::fs::create_dir_all(dir.join("messages"))
            .unwrap_or_else(|error| panic!("session: {error}"));
        std::fs::write(dir.join("events.jsonl"), "")
            .unwrap_or_else(|error| panic!("journal: {error}"));
        seat_meta(&root, &dir, "0199c0de-1111-4890-abcd-ef0123456789");
        let source = LiveSource::new(root.clone(), root.join("config"));
        let place = || {
            let followed = source
                .followed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            followed.as_ref().map(|kept| kept.dir.clone())
        };
        let first = source.read();
        assert_eq!(first.orchestrator.state, Standing::Stopped, "{first:?}");
        assert_eq!(place(), Some(dir.clone()), "the first read");

        let nested = root
            .join("worktrees")
            .join("wt")
            .join(".ae")
            .join("stopped-seat");
        if let Some(kept) = source
            .followed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            kept.dir = nested;
        }
        let second = source.read();
        assert_eq!(second.orchestrator.state, Standing::Stopped, "{second:?}");
        assert_eq!(place(), Some(dir), "the read after a raced one");
    }

    /// Read parity with the app panel, which keeps one console for the seat
    /// it follows. A kept console's rescan of a shrunk transcript replaces
    /// only the rows it reads again and keeps the others (console.rs,
    /// `read_through`), so after the lead's transcript shrinks the chat still
    /// shows every row it showed before. The read that rescans also shows the
    /// one-read coverage line the app panel shows for it (board/follow.rs
    /// `step`): a read that drives a staged console further lets a later
    /// poll replace that lane.
    #[test]
    fn a_shrunk_lead_transcript_keeps_the_rows_the_chat_showed() {
        const CONVERSATION: &str = "0199c0de-3333-4890-abcd-ef0123456789";
        let scratch = Scratch::new();
        let root = scratch.0.clone();
        std::fs::write(
            root.join("orchestrator.config"),
            "[workspace]\norchestrator = true\n",
        )
        .unwrap_or_else(|error| panic!("overlay: {error}"));
        let dir = root.join("sessions").join("stopped-seat");
        std::fs::create_dir_all(dir.join("messages"))
            .unwrap_or_else(|error| panic!("session: {error}"));
        std::fs::write(dir.join("events.jsonl"), "")
            .unwrap_or_else(|error| panic!("journal: {error}"));
        let store = root.join("claude");
        let claude = format!(
            "agent_bin.main=claude\nharness_session.main={CONVERSATION}\nconfig_home.main={}\n",
            store.display()
        );
        seat_meta_and(&root, &dir, "0199c0de-1111-4890-abcd-ef0123456789", &claude);
        let project = store.join("projects").join("w");
        std::fs::create_dir_all(&project).unwrap_or_else(|error| panic!("project: {error}"));
        let transcript = project.join(format!("{CONVERSATION}.jsonl"));
        let lines = |words: &[&str]| {
            words
                .iter()
                .enumerate()
                .map(|(minute, said)| {
                    format!(
                        r#"{{"type":"user","timestamp":"2026-11-23T10:0{minute}:00Z","message":{{"role":"user","content":"{said}"}}}}"#
                    ) + "\n"
                })
                .collect::<Vec<_>>()
                .concat()
        };
        let bodies = |read: &Read| {
            read.chat
                .rows
                .iter()
                .map(|row| row.body.clone())
                .collect::<Vec<_>>()
        };
        std::fs::write(&transcript, lines(&["one", "two", "three"]))
            .unwrap_or_else(|error| panic!("transcript: {error}"));
        let source = LiveSource::new(root.clone(), root.join("config"));
        let first = source.read();
        assert_eq!(bodies(&first), ["one", "two", "three"], "{:?}", first.chat);

        std::fs::write(&transcript, lines(&["one"]))
            .unwrap_or_else(|error| panic!("transcript: {error}"));
        let second = source.read();
        assert_eq!(second.chat.rows, first.chat.rows, "{:?}", second.chat);
        assert!(
            second
                .chat
                .coverage
                .iter()
                .any(|line| line.contains("transcript replaced — rescanned")),
            "{:?}",
            second.chat.coverage
        );
    }
}
