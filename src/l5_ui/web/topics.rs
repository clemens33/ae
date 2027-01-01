//! The desk column: the topic cards of the orchestrator's memo incarnations
//! and the owner waits that join them by `#slug` tag.
//!
//! Sources: the live role holder's session, proven by [`crate::meta::is_seat`],
//! and each kept archive that validates and whose meta proves it was published
//! from that seat (`source_meta_agent` plus `source_local_config`, read by the
//! same predicate). Waits: the orchestrator board's DECIDE items and the
//! owner's own console asks still open and not retired.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::events::{Event, SessionKey};
use crate::store::SourceRead;
use crate::topic::{self, Card, Group};

pub use crate::topic::{MEMO_MAX, decide_tags, without_legacy_marker};

/// What kind of owner action a wait is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitKind {
    /// A DECIDE item on the orchestrator's board.
    Decide,
    /// The owner's own console ask, still open.
    Ask,
}

impl WaitKind {
    /// The kind's word on the wire.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Decide => "decide",
            Self::Ask => "ask",
        }
    }
}

/// One owner action a topic waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    pub kind: WaitKind,
    pub text: String,
    /// The ask's request id; a DECIDE item has none.
    pub id: Option<String>,
    /// The board id of a DECIDE item, `D67`; an ask has none.
    pub item: Option<crate::desk::Id>,
}

/// One DECIDE item of the board as the page may answer it: its id, the stored
/// text a `bind` signs, and the topics its text tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecideItem {
    pub item: crate::desk::Id,
    /// The item's text as the board stores it, never a rendered form.
    pub text: String,
    pub tags: Vec<String>,
    pub links: Vec<String>,
    /// The console request that proves the current choice.
    pub ask: Option<String>,
    /// The option the journal proves the owner chose, and its words.
    pub answered: Option<(usize, String)>,
    /// Whether the person still has to answer: no proved choice, or one whose
    /// line never reached the seat.
    pub needs_you: bool,
    /// Since when the unanswered question waits, as far as the journal proves it.
    pub since: Option<crate::time::Timestamp>,
}

/// The archives left out, by reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Skipped {
    /// A publisher or a purge holds its claim.
    pub claimed: usize,
    /// No proof it was published from the orchestrator seat.
    pub unproven: usize,
    /// Its tree does not validate.
    pub invalid: usize,
}

/// The desk column.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Column {
    /// All six groups in [`Group::ALL`] order, empty ones kept; cards by slug.
    pub groups: Vec<(Group, Vec<Card>)>,
    /// The waits of each tagged slug.
    pub waits: BTreeMap<String, Vec<Wait>>,
    /// DECIDE items without a tag.
    pub untagged: Vec<Wait>,
    /// Every DECIDE item once, in board order, tagged or not.
    pub decide: Vec<DecideItem>,
    /// What could not be read, one line each.
    pub gaps: Vec<String>,
    pub skipped: Skipped,
    /// Where each slug's highest-ranked record came from: the record a card
    /// names in its header.
    pub newest: BTreeMap<String, topic::Origin>,
}

/// What lives as long as the listener: the memos once seen over
/// [`MEMO_MAX`], by session uuid, with their gap line, and each kept
/// archive's verdict with the tree identity it was judged at.
#[derive(Debug, Default)]
pub struct Sticky {
    over: BTreeMap<String, String>,
    judged: BTreeMap<String, (String, Judged)>,
}

/// What one kept archive proved when its whole tree was validated.
#[derive(Debug, Clone)]
enum Judged {
    /// Its tree does not validate.
    Invalid,
    /// A valid archive and the meta facts the column reads.
    Valid {
        source_id: String,
        archived_at: String,
        session: String,
        /// Whether its meta proves it was published from the seat.
        proven: bool,
    },
}

/// The live seat as the collector reads it.
struct Seat {
    name: String,
    dir: PathBuf,
    uuid: String,
}

/// The desk column of state root `root`, grouped as the page and the app show
/// it.
pub fn collect(root: &Path, sticky: &mut Sticky) -> Column {
    gather(root, sticky, live_seat).0
}

/// [`collect`] and the `session_id` of the live seat it read: the incarnation
/// the column is of. `None` when no proven seat was read, its meta records no
/// `session_id`, or the seat proof no longer names that incarnation once the
/// reads are done.
pub fn collect_seated(root: &Path, sticky: &mut Sticky) -> (Column, Option<String>) {
    seated(root, sticky, live_seat)
}

/// [`collect_seated`] over `seat_of`, the seat proof it takes before its reads
/// and again after them. The reads went through the seat's directory, which
/// its next incarnation reuses: the column is of the incarnation proven first
/// only while the proof still names it after them, and otherwise of none.
fn seated(
    root: &Path,
    sticky: &mut Sticky,
    mut seat_of: impl FnMut(&Path, &mut Vec<String>) -> Option<Seat>,
) -> (Column, Option<String>) {
    let (column, seat) = gather(root, sticky, &mut seat_of);
    let still = seat_of(root, &mut Vec::new());
    let uuid = seat
        .filter(|first| {
            still
                .as_ref()
                .is_some_and(|now| now.dir == first.dir && now.uuid == first.uuid)
        })
        .map(|seat| seat.uuid)
        .filter(|uuid| !uuid.is_empty());
    (column, uuid)
}

/// The column of `root` and the seat `seat_of` proved before its reads.
fn gather(
    root: &Path,
    sticky: &mut Sticky,
    seat_of: impl FnOnce(&Path, &mut Vec<String>) -> Option<Seat>,
) -> (Column, Option<Seat>) {
    let mut column = Column::default();
    let seat = seat_of(root, &mut column.gaps);
    let mut sources = archived(root, seat.as_ref(), sticky, &mut column);
    if let Some(seat) = &seat {
        sources.push((
            seat.name.clone(),
            seat.uuid.clone(),
            seat.dir.join(crate::store::MEMO),
        ));
    }
    let mut memos = Vec::new();
    for (incarnation, (session, uuid, path)) in sources.into_iter().enumerate() {
        if let Some(memo) = memo(&session, &uuid, &path, sticky, &mut column.gaps) {
            memos.push(topic::Source {
                session,
                uuid,
                incarnation,
                memo,
            });
        }
    }
    column.gaps.extend(sticky.over.values().cloned());
    // The waits read which slugs a record files, so the records come first.
    column.newest = newest(&memos);
    if let Some(seat) = &seat {
        let (records, events) = journal(&seat.dir);
        // A row that cannot be read may hold a change of the board: it proves no age.
        let rows = records.split(|byte| *byte == b'\n');
        let whole = rows.filter(|row| !row.is_empty()).count() == events.len();
        decide_waits(seat, (&events, whole), &mut column);
        ask_waits(seat, (&records, &events), &mut column);
    }
    column.groups = arrange(topic::cards(&memos), &column.waits, &column.decide);
    (column, seat)
}

/// One record seen by [`newest`]: its rank, its memo and its timestamp.
struct Ranked<'a> {
    rank: (usize, usize),
    source: &'a topic::Source,
    ts: &'a [u8],
}

/// The origin of each slug's highest-ranked record of `sources`, ranked as
/// [`topic::entries`] ranks: a later incarnation above an earlier one and,
/// within one memo, a later record above an earlier one, whatever their
/// timestamps say. One pass that keeps no record text.
fn newest(sources: &[topic::Source]) -> BTreeMap<String, topic::Origin> {
    let mut found: BTreeMap<String, Ranked<'_>> = BTreeMap::new();
    for source in sources {
        for (place, record) in crate::memo::records(&source.memo).enumerate() {
            let Some(slug) = std::str::from_utf8(record.topic)
                .ok()
                .and_then(topic::slug_of)
            else {
                continue;
            };
            let seen = Ranked {
                rank: (source.incarnation, place),
                source,
                ts: record.ts,
            };
            match found.get_mut(slug) {
                Some(kept) if kept.rank < seen.rank => *kept = seen,
                Some(_) => {}
                None => {
                    found.insert(slug.to_owned(), seen);
                }
            }
        }
    }
    found
        .into_iter()
        .map(|(slug, Ranked { source, ts, .. })| {
            let origin = topic::Origin {
                session: source.session.clone(),
                uuid: source.uuid.clone(),
                at: String::from_utf8_lossy(ts).into_owned(),
            };
            (slug, origin)
        })
        .collect()
}

/// The six groups in [`Group::ALL`] order, each with its cards by slug but
/// the Quiet group, which is by review ([`topic::review_order`]): the memo
/// cards of `cards`, sorted by slug as [`topic::cards`] returns them, and one
/// bare card for each slug a wait tags that no memo files, inserted at its
/// place so the order the search needs holds for the next slug.
///
/// Needs You holds what is the person's: a card in the `needs` state, or one a
/// decision still open for them tags; never their own unanswered line, nor an
/// answer that reached the seat. A bare card it leaves out is Quiet, as no
/// record makes it unreadable.
fn arrange(
    mut cards: Vec<Card>,
    waits: &BTreeMap<String, Vec<Wait>>,
    decide: &[DecideItem],
) -> Vec<(Group, Vec<Card>)> {
    for slug in waits.keys() {
        if let Err(at) = cards.binary_search_by(|card| card.slug.as_str().cmp(slug)) {
            cards.insert(at, Card::bare(slug));
        }
    }
    let mut groups: Vec<(Group, Vec<Card>)> = Group::ALL
        .iter()
        .map(|group| (*group, Vec::new()))
        .collect();
    for card in cards {
        let owed = decide
            .iter()
            .any(|item| item.needs_you && item.tags.contains(&card.slug));
        let group = match topic::group(&card, owed) {
            Group::Unreadable if card == Card::bare(&card.slug) => Group::Quiet,
            group => group,
        };
        if let Some((_, list)) = groups.iter_mut().find(|(each, _)| *each == group) {
            list.push(card);
        }
    }
    // Quiet topics come the oldest review first: that order is the Revisit
    // cycle's. The other groups keep their slug order.
    if let Some((_, quiet)) = groups.iter_mut().find(|(each, _)| *each == Group::Quiet) {
        quiet.sort_by(topic::review_order);
    }
    groups
}

/// The role holder's session when its meta proves the seat.
fn live_seat(root: &Path, gaps: &mut Vec<String>) -> Option<Seat> {
    let name = match crate::settings_menu::role_holder(root) {
        Ok(name) => name?,
        Err(why) => {
            gaps.push(format!("orchestrator role: {why}"));
            return None;
        }
    };
    let dir = crate::console::locate(root, &name)?;
    let meta = crate::meta::read_bytes(&dir).ok()?;
    if !crate::meta::is_seat(&meta, root) {
        return None;
    }
    let uuid = crate::meta::sole_value(&meta, "session_id")
        .map(|value| String::from_utf8_lossy(value).into_owned())
        .unwrap_or_default();
    Some(Seat { name, dir, uuid })
}

/// The archived incarnations of the seat, oldest first: `(session, uuid, memo
/// path)` by `archived_at`, then archive id. Counts each archive left out.
/// An archive is judged again only when its tree identity moved: a kept
/// archive does not change, so a poll costs a metadata walk, not a read.
fn archived(
    root: &Path,
    seat: Option<&Seat>,
    sticky: &mut Sticky,
    column: &mut Column,
) -> Vec<(String, String, PathBuf)> {
    let kept = match crate::archive::kept_archives(root) {
        Ok(kept) => kept,
        Err(why) => {
            column.gaps.push(format!("archives: {why}"));
            return Vec::new();
        }
    };
    sticky
        .judged
        .retain(|id, _| kept.iter().any(|archive| archive.id == *id));
    let mut found: Vec<(String, String, String, PathBuf)> = Vec::new();
    for archive in kept {
        if archive.claimed {
            column.skipped.claimed += 1;
            continue;
        }
        // The identity is taken before the judgment, so a tree that moves
        // while it is judged is judged again at the next poll.
        let identity = crate::archive::tree_identity(&archive.path).ok();
        let judged = match (&identity, sticky.judged.get(&archive.id)) {
            (Some(now), Some((then, judged))) if now == then => judged.clone(),
            _ => {
                let judged = judge(&archive.path, &archive.id, root);
                if let Some(identity) = identity {
                    sticky
                        .judged
                        .insert(archive.id.clone(), (identity, judged.clone()));
                }
                judged
            }
        };
        match judged {
            Judged::Invalid => column.skipped.invalid += 1,
            Judged::Valid { source_id, .. } if seat.is_some_and(|seat| source_id == seat.uuid) => {}
            Judged::Valid { proven: false, .. } => column.skipped.unproven += 1,
            Judged::Valid {
                archived_at,
                session,
                ..
            } => {
                let memo = archive.path.join(crate::store::MEMO);
                found.push((archived_at, archive.id, session, memo));
            }
        }
    }
    found.sort_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));
    found
        .into_iter()
        .map(|(_, id, session, memo)| (session, id, memo))
        .collect()
}

/// Whether an archive's `meta` proves its source was the orchestrator seat
/// of `root`: its `source_meta_agent` and `source_local_config` rows read as
/// a live meta's role claim and overlay row pass [`crate::meta::is_seat`].
fn published_from_seat(meta: &[u8], root: &Path) -> bool {
    let mut view = Vec::new();
    for line in meta.split(|byte| *byte == b'\n') {
        if let Some(row) = line.strip_prefix(b"source_".as_slice())
            && (row.starts_with(b"meta_agent") || row.starts_with(b"local_config"))
        {
            view.extend_from_slice(row);
            view.push(b'\n');
        }
    }
    crate::meta::is_seat(&view, root)
}

/// The verdict on the kept archive `id` at `path`: its whole tree validated
/// by the archive's own validator, then its meta read for the column.
fn judge(path: &Path, id: &str, root: &Path) -> Judged {
    let meta = crate::archive::validated_journal(path, id, &mut whole)
        .ok()
        .and_then(|_| whole(&path.join(crate::meta::FILE)).ok());
    let Some(meta) = meta else {
        return Judged::Invalid;
    };
    let value = |key: &str| {
        crate::meta::sole_value(&meta, key)
            .map(|value| String::from_utf8_lossy(value).into_owned())
            .unwrap_or_default()
    };
    Judged::Valid {
        source_id: value("source_session_id"),
        archived_at: value("archived_at"),
        session: value("source_session"),
        proven: published_from_seat(&meta, root),
    }
}

/// A whole regular file, as the archive validator reads its members: no size
/// bound, because a valid archive's digest grows with its memo's handovers,
/// and a node that is no regular file is refused before any open.
fn whole(path: &Path) -> std::io::Result<Vec<u8>> {
    match crate::store::read_source(path) {
        SourceRead::Ready(bytes) => Ok(bytes),
        SourceRead::Absent => Err(std::io::ErrorKind::NotFound.into()),
        SourceRead::Invalid(why) | SourceRead::Unreadable(why) => Err(std::io::Error::other(why)),
    }
}

/// The memo bytes of one source, or `None` when it has none to show. A memo
/// over [`MEMO_MAX`], now or before in this listener's life, shows nothing.
fn memo(
    session: &str,
    uuid: &str,
    path: &Path,
    sticky: &mut Sticky,
    gaps: &mut Vec<String>,
) -> Option<Vec<u8>> {
    if sticky.over.contains_key(uuid) {
        return None;
    }
    match crate::store::read_capped(path, MEMO_MAX) {
        Ok(SourceRead::Ready(bytes)) => Some(bytes),
        Ok(SourceRead::Absent) => None,
        Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why)) => {
            gaps.push(format!("memo of {session} ({uuid}): {why}"));
            None
        }
        Err(crate::store::Oversized) => {
            let line =
                format!("memo of {session} ({uuid}) exceeds 8 MiB: its topics are not shown");
            sticky.over.insert(uuid.to_owned(), line);
            None
        }
    }
}

/// Add `wait` to each slug its text tags, or to the untagged list when
/// `untagged` takes them.
fn join(column: &mut Column, tags: &[&str], wait: Wait, untagged: bool) {
    if tags.is_empty() {
        if untagged {
            column.untagged.push(wait);
        }
        return;
    }
    for tag in tags {
        column
            .waits
            .entry((*tag).to_owned())
            .or_default()
            .push(wait.clone());
    }
}

/// The seat's journal at `dir`: its complete records and the events they hold.
pub(super) fn journal(dir: &Path) -> (Vec<u8>, Vec<Event>) {
    let records = crate::store::open(dir).complete_records();
    let events = records
        .split(|byte| *byte == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok())
        .filter_map(|line| Event::parse_line(line).ok())
        .collect();
    (records, events)
}

/// The proved option number and label, whether the line reached the seat,
/// and the request id of the choice.
pub(super) fn proved(
    dir: &Path,
    board: &crate::desk::Desk,
    item: &crate::desk::Item,
    events: &[Event],
) -> Option<((usize, String), bool, String)> {
    use crate::console::submit::{Outcome, read_back};

    let (n, ask) = crate::deskcheck::answered::chosen(dir, board, item, events)?;
    let label = crate::choice::parse(&item.text)?
        .options
        .into_iter()
        .nth(n - 1)?;
    // Pasted and held, or abandoned, the line never reached the seat.
    let held = matches!(
        read_back(events, &ask, ""),
        Outcome::Held(_) | Outcome::NotDelivered(_)
    );
    Some(((n, label), !held, ask))
}

/// The DECIDE items of the seat's board.
fn decide_waits(seat: &Seat, (events, whole): (&[Event], bool), column: &mut Column) {
    let desk = match crate::deskstore::read(&seat.dir) {
        Ok(desk) => desk,
        Err(why) => {
            column.gaps.push(format!("board of {}: {why}", seat.name));
            return;
        }
    };
    let Some(desk) = desk else {
        return;
    };
    for item in &desk.items {
        if item.id.section != crate::desk::Section::Decide {
            continue;
        }
        let tags = decide_tags(&item.text);
        let wait = Wait {
            kind: WaitKind::Decide,
            text: item.text.clone(),
            id: None,
            item: Some(item.id),
        };
        let proof = proved(&seat.dir, &desk, item, events);
        column.decide.push(DecideItem {
            item: item.id,
            text: item.text.clone(),
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
            links: item.links.clone(),
            needs_you: !matches!(proof, Some((_, true, _))),
            since: (whole && proof.is_none())
                .then(|| crate::deskcheck::answered::waits_since(&desk, events, item.id))
                .flatten(),
            ask: proof.as_ref().map(|(_, _, ask)| ask.clone()),
            answered: proof.map(|(answered, _, _)| answered),
        });
        join(column, &tags, wait, true);
    }
}

/// The owner's console asks of the seat still open and not retired.
fn ask_waits(seat: &Seat, (container, events): (&[u8], &[Event]), column: &mut Column) {
    let key = SessionKey::new(&seat.name, &seat.uuid);
    let requests = crate::requests::states_in(container, key);
    let open: BTreeSet<&str> = crate::console::lane::open_asks(events, &seat.name)
        .into_iter()
        .collect();
    for id in open {
        let Some(opening) = events.iter().rev().find(|event| {
            event.reference.as_deref() == Some(id)
                && event.actor == crate::tracked::CONSOLE_SINK
                && event.action == crate::tracked::Kind::Ask.action()
        }) else {
            continue;
        };
        if opening.relay_mode.is_some() {
            continue;
        }
        let retired = requests
            .iter()
            .find(|request| request.id.as_slice() == id.as_bytes())
            .is_some_and(|request| {
                matches!(
                    request.lifetime_in(container, key),
                    crate::requests::Lifetime::Retired(_)
                )
            });
        if retired {
            continue;
        }
        let text = match crate::console::ask_body(&seat.dir, opening) {
            crate::console::lane::Body::Whole(text) => text,
            _ => opening.summary.clone().unwrap_or_default(),
        };
        let tags = topic::tags(&text);
        let wait = Wait {
            kind: WaitKind::Ask,
            text: text.lines().next().unwrap_or_default().to_owned(),
            id: Some(id.to_owned()),
            item: None,
        };
        join(column, &tags, wait, false);
    }
}

#[cfg(test)]
mod deskbl_web_spec;
#[cfg(test)]
mod web_topics_waits_spec;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{
        Column, DecideItem, Sticky, Wait, WaitKind, arrange, collect, decide_tags,
        without_legacy_marker,
    };
    use crate::json::Value;
    use crate::topic::{self, Group};

    /// docs/web.md: a card's header names its highest-ranked record. A later
    /// incarnation ranks above an earlier one at the same timestamp, and within
    /// one memo a later record ranks above an earlier one with a newer
    /// timestamp. The sources' order does not matter, and the result is the
    /// first record `topic::entries` ranks for every slug.
    #[test]
    fn newest_ranks_by_incarnation_and_place_not_by_timestamp() {
        let source = |session: &str, incarnation: usize, memo: &str| topic::Source {
            session: session.to_owned(),
            uuid: format!("uuid-{session}"),
            incarnation,
            memo: memo.as_bytes().to_vec(),
        };
        let sources = [
            source(
                "archive",
                0,
                "2026-11-24T10:00:00Z\tlead\ttopic-tie\tstate: quiet\n\
                 2026-11-24T12:00:00Z\tlead\ttopic-order\tstate: moving\n",
            ),
            source(
                "live",
                1,
                "2026-11-24T10:00:00Z\tlead\ttopic-tie\tstate: moving\n\
                 2026-11-24T11:00:00Z\tlead\ttopic-order\ttitle: First\n\
                 2026-11-24T09:00:00Z\tlead\ttopic-order\taudit: later line, older time\n\
                 2026-11-24T13:00:00Z\tlead\ttopic-other\tstate: quiet\n",
            ),
        ];
        let newest = super::newest(&sources);
        let at = |slug: &str| {
            newest
                .get(slug)
                .map(|origin| (origin.session.as_str(), origin.at.as_str()))
        };
        assert_eq!(at("tie"), Some(("live", "2026-11-24T10:00:00Z")));
        assert_eq!(at("order"), Some(("live", "2026-11-24T09:00:00Z")));
        assert_eq!(at("other"), Some(("live", "2026-11-24T13:00:00Z")));
        assert_eq!(newest.len(), 3);
        let [archive, live] = sources.clone();
        assert_eq!(super::newest(&[live, archive]), newest);
        let entries = topic::entries(&sources);
        for (slug, origin) in &newest {
            let first = entries.get(slug).and_then(|list| list.first());
            assert_eq!(first.map(|entry| &entry.origin), Some(origin), "{slug}");
        }
    }

    /// `newest` ranks as `topic::entries` ranks, ties included: on an equal
    /// rank, which `collect` never builds, the record read first stays first.
    #[test]
    fn newest_keeps_the_first_of_equal_ranks_as_entries_does() {
        let source = |session: &str| topic::Source {
            session: session.to_owned(),
            uuid: format!("uuid-{session}"),
            incarnation: 0,
            memo: b"2026-11-24T10:00:00Z\tlead\ttopic-twin\tstate: quiet\n".to_vec(),
        };
        let sources = [source("first"), source("second")];
        let entries = topic::entries(&sources);
        let first = entries
            .get("twin")
            .and_then(|list| list.first())
            .map(|entry| &entry.origin);
        assert_eq!(first.map(|origin| origin.session.as_str()), Some("first"));
        assert_eq!(super::newest(&sources).get("twin"), first);
    }

    /// A scratch state root removed when it drops.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new() -> Self {
            static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
            let sequence = SEQUENCE.fetch_add(1, Ordering::SeqCst);
            let root = std::env::temp_dir()
                .join(format!("ae-web-topics-{}-{sequence}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("archive"))
                .unwrap_or_else(|error| panic!("scratch: {error}"));
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write(path: &std::path::Path, bytes: impl AsRef<[u8]>) {
        std::fs::write(path, bytes).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    }

    /// [`super::seated`] in `root` over two seat proofs: the one before the
    /// reads and the one after them, each `(session_id, seat directory)`.
    fn seated_over(
        root: &std::path::Path,
        proofs: [Option<(&str, &std::path::Path)>; 2],
    ) -> (Column, Option<String>) {
        let mut proofs = proofs.into_iter().map(|proof| {
            proof.map(|(uuid, dir)| super::Seat {
                name: "orchestrator".to_owned(),
                dir: dir.to_path_buf(),
                uuid: uuid.to_owned(),
            })
        });
        super::seated(root, &mut Sticky::default(), |_, _| proofs.next().flatten())
    }

    /// A new incarnation reuses the seat's directory, so reads that went
    /// through it are of the incarnation proven first only while the proof
    /// still names it after them. Otherwise the column names no incarnation,
    /// and the column itself stays the one read.
    #[test]
    fn a_seat_replaced_during_the_reads_names_no_incarnation() {
        let scratch = Scratch::new();
        let dir = scratch.0.join("sessions").join("orchestrator");
        let other = scratch.0.join("sessions").join("orchestrator-2");
        std::fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("seat: {error}"));
        write(
            &dir.join(crate::store::MEMO),
            "2026-11-29T10:00:00Z\tlead\ttopic-fresh\tstate: moving\n",
        );
        let (kept, uuid) = seated_over(&scratch.0, [Some(("A", &dir)), Some(("A", &dir))]);
        assert_eq!(uuid.as_deref(), Some("A"), "control: an unmoved seat");
        assert!(
            (kept.groups.iter())
                .flat_map(|(_, cards)| cards)
                .any(|card| card.slug == "fresh"),
            "control: the live memo was read: {kept:?}"
        );
        for (why, after) in [
            ("a new incarnation", Some(("B", dir.as_path()))),
            ("no seat any more", None),
            ("another directory", Some(("A", other.as_path()))),
        ] {
            let (column, uuid) = seated_over(&scratch.0, [Some(("A", &dir)), after]);
            assert_eq!(uuid, None, "{why}");
            assert_eq!(column, kept, "{why}: the column is unchanged");
        }
        assert_eq!(seated_over(&scratch.0, [None, Some(("A", &dir))]).1, None);
    }

    /// Only a `#reserved` that is the LAST word of a DECIDE text is the retired
    /// marker: it names no topic and is not shown. Anywhere else it is an
    /// ordinary tag, and a longer word is its own tag.
    #[test]
    fn only_a_terminal_reserved_word_is_the_inert_legacy_marker() {
        assert_eq!(decide_tags("Go? #ship #reserved"), ["ship"]);
        assert_eq!(decide_tags("Confirm it #reserved"), Vec::<&str>::new());
        assert_eq!(decide_tags("Go? #reserved #ship"), ["reserved", "ship"]);
        assert_eq!(
            decide_tags("#reserved talk. Later #ship #reserved"),
            ["reserved", "ship"]
        );
        assert_eq!(decide_tags("#reserved first, then prose"), ["reserved"]);
        assert_eq!(
            decide_tags("Go? #reserved-too #ship"),
            ["reserved-too", "ship"]
        );
        assert_eq!(decide_tags("Go? #reserved-too"), ["reserved-too"]);
        assert_eq!(decide_tags("Go? #reserved_extra #ship"), ["ship"]);
        assert_eq!(decide_tags("Go? #a- #a--b #reserved"), ["a-", "a--b"]);
        assert_eq!(without_legacy_marker("Go? #ship #reserved"), "Go? #ship");
        assert_eq!(without_legacy_marker("Confirm it #reserved"), "Confirm it");
        assert_eq!(
            without_legacy_marker("Spaced   question   #reserved  "),
            "Spaced   question"
        );
        assert_eq!(
            without_legacy_marker("Go? #reserved #ship"),
            "Go? #reserved #ship"
        );
        assert_eq!(without_legacy_marker("#reserved first"), "#reserved first");
        assert_eq!(
            without_legacy_marker("Go? #reserved-too"),
            "Go? #reserved-too"
        );
        assert_eq!(without_legacy_marker("Go?#reserved"), "Go?#reserved");
        // White space is Rust's: U+FEFF is none, U+0085 is one.
        assert_eq!(
            without_legacy_marker("Go?\u{feff}#reserved"),
            "Go?\u{feff}#reserved"
        );
        assert_eq!(
            without_legacy_marker("Go? #reserved\u{feff}"),
            "Go? #reserved\u{feff}"
        );
        assert_eq!(without_legacy_marker("Go?\u{85}#reserved"), "Go?");
        assert_eq!(without_legacy_marker("#reserved"), "");
        assert_eq!(without_legacy_marker("  #reserved  "), "");
        assert_eq!(decide_tags("#reserved"), Vec::<&str>::new());
        assert_eq!(
            without_legacy_marker("Wait #reserved #reserved"),
            "Wait #reserved"
        );
        assert_eq!(
            decide_tags("Wait #reserved #reserved"),
            ["reserved"],
            "the first one is an ordinary tag"
        );
        assert_eq!(without_legacy_marker("Plain question"), "Plain question");
    }

    #[test]
    fn a_valid_archive_whose_digest_outgrows_four_mib_still_shows_its_topics() {
        const UUID: &str = "0199c0de-4321-4890-abcd-ef0123456789";
        let scratch = Scratch::new();
        let root = &scratch.0;
        write(
            &root.join("orchestrator.config"),
            "[workspace]\norchestrator = true\n",
        );
        let dir = root.join("sessions").join("long-handovers");
        std::fs::create_dir_all(dir.join("messages"))
            .unwrap_or_else(|error| panic!("session: {error}"));
        write(
            &dir.join("meta"),
            format!(
                "schema=2\nsession=long-handovers\nsession_id={UUID}\nsession_id_origin=session\n\
                 mode=worktree\nlayout=lead-pair\nseat.main=lead\n\
                 tmux_server_kind=socket\ntmux_server={}\nmeta_agent=true\nlocal_config={}\n",
                root.join("no-server").display(),
                root.join("orchestrator.config").display(),
            ),
        );
        write(&dir.join("events.jsonl"), "");
        // 5 MiB of handover in a memo well under its 8 MiB cap: the digest
        // renders it whole and indented, so it passes 4 MiB.
        let mut memo = b"2026-08-01T10:00:00Z\tlead\thandover\t".to_vec();
        memo.resize(memo.len() + 5 * 1024 * 1024, b'h');
        memo.extend_from_slice(b"\n2026-08-01T11:00:00Z\tlead\ttopic-kept\tstate: quiet\n");
        write(&dir.join("memo.tsv"), &memo);
        let ops = crate::archive::publish::Ops {
            reason: crate::archive::publish::Reason::End,
            push_outcome: "not-managed",
            push_ref: "-",
            preserved: "-",
            workdir: "-",
            archived_at: "2026-08-01T12:00:00Z",
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::archive::publish::run(&dir, &ops, &mut out, &mut err)
            .unwrap_or_else(|error| panic!("publish: {error}"));
        assert_eq!(code, 0, "publish: {}", String::from_utf8_lossy(&err));
        std::fs::remove_dir_all(&dir).unwrap_or_else(|error| panic!("retire source: {error}"));
        let crate::store::SourceRead::Ready(digest) =
            crate::store::read_source(&root.join("archive").join(UUID).join("digest.md"))
        else {
            panic!("the published digest");
        };
        assert!(digest.len() > 4 << 20, "digest of {} bytes", digest.len());

        let column = collect(root, &mut Sticky::default());
        assert_eq!(column.skipped.invalid, 0);
        let kept = column
            .groups
            .iter()
            .flat_map(|(_, cards)| cards)
            .find(|card| card.slug == "kept")
            .unwrap_or_else(|| panic!("the archived topic: {:?}", column.skipped));
        assert_eq!(
            kept.state.as_ref().map(|state| state.origin.uuid.as_str()),
            Some(UUID)
        );
    }

    #[test]
    fn a_wait_on_a_filed_slug_joins_its_card_and_an_unfiled_slug_gets_one_bare_card() {
        let cards = topic::cards(&[topic::Source {
            session: "seat".to_owned(),
            uuid: "0199c0de-1234-4890-abcd-ef0123456789".to_owned(),
            incarnation: 0,
            memo: b"2026-01-01T00:00:00Z\tlead\ttopic-m\tstate: quiet\n\
                    2026-01-02T00:00:00Z\tlead\ttopic-z\tstate: moving | title: full z\n"
                .to_vec(),
        }]);
        let waits: BTreeMap<String, Vec<Wait>> = ["a", "b", "z"]
            .into_iter()
            .map(|slug| {
                let wait = Wait {
                    kind: WaitKind::Decide,
                    text: format!("decide #{slug}"),
                    id: None,
                    item: None,
                };
                (slug.to_owned(), vec![wait])
            })
            .collect();
        let decide: Vec<DecideItem> = ["a", "b", "z"]
            .into_iter()
            .map(|slug| DecideItem {
                item: crate::desk::Id {
                    section: crate::desk::Section::Decide,
                    number: 1,
                },
                text: format!("decide #{slug}"),
                tags: vec![slug.to_owned()],
                links: Vec::new(),
                ask: None,
                answered: None,
                needs_you: true,
                since: None,
            })
            .collect();
        let groups = arrange(cards, &waits, &decide);
        let words: Vec<(Group, Vec<&str>)> = groups
            .iter()
            .map(|(group, cards)| {
                (
                    *group,
                    cards.iter().map(|card| card.slug.as_str()).collect(),
                )
            })
            .collect();
        assert_eq!(
            words,
            [
                (Group::NeedsYou, vec!["a", "b", "z"]),
                (Group::Moving, vec![]),
                (Group::Quiet, vec!["m"]),
                (Group::Parked, vec![]),
                (Group::Closed, vec![]),
                (Group::Unreadable, vec![]),
            ]
        );
        let needs = &groups[0].1;
        assert!(needs[0].title.is_none() && needs[0].reviewed.is_empty());
        assert_eq!(
            needs[2].title.as_ref().map(|title| title.value.as_str()),
            Some("full z")
        );
    }

    const FIRST: &str = "0199c0de-5551-4890-abcd-ef0123456789";
    const SECOND: &str = "0199c0de-5552-4890-abcd-ef0123456789";

    /// The orchestrator seat `name` of incarnation `uuid` under `root`, with an
    /// empty journal; its directory.
    fn seat(root: &std::path::Path, name: &str, uuid: &str) -> std::path::PathBuf {
        write(
            &root.join("orchestrator.config"),
            "[workspace]\norchestrator = true\n",
        );
        let dir = root.join("sessions").join(name);
        std::fs::create_dir_all(dir.join("messages"))
            .unwrap_or_else(|error| panic!("session: {error}"));
        write(
            &dir.join("meta"),
            format!(
                "schema=2\nsession={name}\nsession_id={uuid}\nsession_id_origin=session\n\
                 mode=worktree\nlayout=lead-pair\nseat.main=lead\n\
                 tmux_server_kind=socket\ntmux_server={}\nmeta_agent=true\nlocal_config={}\n",
                root.join("no-server").display(),
                root.join("orchestrator.config").display(),
            ),
        );
        write(&dir.join("events.jsonl"), "");
        dir
    }

    /// The seat `name` of incarnation `uuid` with the one topic `slug`,
    /// published to the archive at `at` as an end publishes it and then
    /// removed; its archive.
    fn published(
        root: &std::path::Path,
        name: &str,
        uuid: &str,
        slug: &str,
        at: &str,
    ) -> std::path::PathBuf {
        let dir = seat(root, name, uuid);
        write(
            &dir.join("memo.tsv"),
            format!("2026-08-01T11:00:00Z\tlead\ttopic-{slug}\tstate: quiet\n"),
        );
        let ops = crate::archive::publish::Ops {
            reason: crate::archive::publish::Reason::End,
            push_outcome: "not-managed",
            push_ref: "-",
            preserved: "-",
            workdir: "-",
            archived_at: at,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::archive::publish::run(&dir, &ops, &mut out, &mut err)
            .unwrap_or_else(|error| panic!("publish: {error}"));
        assert_eq!(code, 0, "publish: {}", String::from_utf8_lossy(&err));
        std::fs::remove_dir_all(&dir).unwrap_or_else(|error| panic!("retire source: {error}"));
        root.join("archive").join(uuid)
    }

    /// The slug of every card in the column.
    fn slugs(column: &Column) -> Vec<&str> {
        column
            .groups
            .iter()
            .flat_map(|(_, cards)| cards)
            .map(|card| card.slug.as_str())
            .collect()
    }

    /// The doc of `archived`: an archive is judged again when its tree
    /// identity moved. An archive whose meta goes away between two polls of
    /// one listener no longer validates, so its topic leaves the column.
    #[test]
    fn a_kept_archive_whose_tree_moves_is_judged_again() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let archive = published(root, "first-seat", FIRST, "kept", "2026-08-01T12:00:00Z");
        let mut sticky = Sticky::default();
        let before = collect(root, &mut sticky);
        assert_eq!(before.skipped.invalid, 0, "{:?}", before.gaps);
        assert_eq!(slugs(&before), ["kept"], "{:?}", before.skipped);

        std::fs::remove_file(archive.join(crate::meta::FILE))
            .unwrap_or_else(|error| panic!("remove the archive's meta: {error}"));
        let after = collect(root, &mut sticky);
        assert_eq!(after.skipped.invalid, 1, "{:?}", after.gaps);
        assert!(slugs(&after).is_empty(), "{:?}", slugs(&after));
    }

    /// The doc of `archived`: a kept archive is judged once per tree identity,
    /// so a later poll at the same identity reads metadata only. A content
    /// read that fails on such a poll (a transient I/O error) cannot reach
    /// the verdict: the archive keeps its card and the column its skipped
    /// counts. A test cannot fail a read without moving the tree's lstat
    /// facts, so it fails the meta read by removing the meta and then holds
    /// the verdict at the moved identity: the state a transient failure at
    /// an unchanged identity leaves.
    #[test]
    fn a_kept_archive_at_its_held_identity_keeps_its_verdict() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let archive = published(root, "first-seat", FIRST, "kept", "2026-08-01T12:00:00Z");
        let mut sticky = Sticky::default();
        let before = collect(root, &mut sticky);
        assert_eq!(before.skipped.invalid, 0, "{:?}", before.gaps);
        assert_eq!(slugs(&before), ["kept"], "{:?}", before.skipped);

        std::fs::remove_file(archive.join(crate::meta::FILE))
            .unwrap_or_else(|error| panic!("remove the archive's meta: {error}"));
        let unchanged = crate::archive::tree_identity(&archive)
            .unwrap_or_else(|error| panic!("tree identity: {error}"));
        let held = sticky
            .judged
            .get_mut(FIRST)
            .unwrap_or_else(|| panic!("no verdict held for {FIRST}"));
        held.0 = unchanged;
        let after = collect(root, &mut sticky);
        assert_eq!(after, before);
    }

    /// The verdicts live as long as the listener, so they are held for the
    /// archives kept now and for no other: the memory of a long-running
    /// listener is bound by the archives it keeps, not by every archive it
    /// ever saw.
    #[test]
    fn the_verdicts_held_are_those_of_the_kept_archives() {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let gone = published(root, "first-seat", FIRST, "first", "2026-08-01T12:00:00Z");
        published(
            root,
            "second-seat",
            SECOND,
            "second",
            "2026-08-01T13:00:00Z",
        );
        let held = |sticky: &Sticky| sticky.judged.keys().cloned().collect::<Vec<_>>();
        let mut sticky = Sticky::default();
        let both = collect(root, &mut sticky);
        assert_eq!(slugs(&both), ["first", "second"], "{:?}", both.skipped);
        assert_eq!(held(&sticky), [FIRST, SECOND]);

        std::fs::remove_dir_all(&gone)
            .unwrap_or_else(|error| panic!("remove the first archive: {error}"));
        let one = collect(root, &mut sticky);
        assert_eq!(slugs(&one), ["second"], "{:?}", one.skipped);
        assert_eq!(held(&sticky), [SECOND]);
    }

    /// Each open ask waits by its own lifetime: in a seat retired with one ask
    /// open that took a new ask after the retire, the retired ask waits no
    /// more and the new one waits.
    #[test]
    fn a_retired_ask_and_a_later_live_ask_each_keep_their_own_lifetime() {
        const RETIRED: &str = "ae-20261016T090000Z-00000001";
        const LIVE: &str = "ae-20261016T090200Z-00000002";
        let scratch = Scratch::new();
        let root = &scratch.0;
        let dir = seat(root, "owner-seat", FIRST);
        let store = crate::store::open(&dir);
        let append = |fields: &[(&str, &str)]| {
            let event = Value::obj(fields.iter().map(|(key, value)| (*key, Value::str(*value))));
            store
                .append_event(&format!("{}\n", event.render()))
                .unwrap_or_else(|error| panic!("append: {error}"));
        };
        let ask = |ts: &str, id: &str, summary: &str| {
            append(&[
                ("ts", ts),
                ("actor", crate::tracked::CONSOLE_SINK),
                ("action", "ask"),
                ("target", "lead"),
                ("target_slot", "main"),
                ("target_session", "owner-seat"),
                ("ref", id),
                ("summary", summary),
            ]);
        };
        ask("2026-10-16T09:00:00Z", RETIRED, "#first-ask waits");
        append(&[
            ("ts", "2026-10-16T09:01:00Z"),
            ("actor", "lead"),
            ("action", "retire"),
            ("target", "lead"),
            ("target_slot", "main"),
            ("target_session", "owner-seat"),
            ("target_session_id", FIRST),
        ]);
        ask("2026-10-16T09:02:00Z", LIVE, "#second-ask waits");

        let column = collect(root, &mut Sticky::default());
        let waiting = |slug: &str| {
            column
                .waits
                .get(slug)
                .into_iter()
                .flatten()
                .filter_map(|wait| wait.id.as_deref())
                .collect::<Vec<_>>()
        };
        assert_eq!(waiting("second-ask"), [LIVE], "{:?}", column.waits);
        assert!(waiting("first-ask").is_empty(), "{:?}", column.waits);
    }

    /// The texts of the waits on `slug`.
    fn wait_texts<'a>(column: &'a Column, slug: &str) -> Vec<&'a str> {
        column
            .waits
            .get(slug)
            .into_iter()
            .flatten()
            .map(|wait| wait.text.as_str())
            .collect()
    }

    /// The slugs of the Needs You cards.
    fn needs(column: &Column) -> Vec<&str> {
        column
            .groups
            .iter()
            .filter(|(group, _)| *group == Group::NeedsYou)
            .flat_map(|(_, cards)| cards)
            .map(|card| card.slug.as_str())
            .collect()
    }

    /// The owner's report of 2026-11-28: a draft on the topic `ci-speed` went
    /// out as the owner ask `#ci-speed: #1 no go for it`, and the page showed a
    /// topic `#1`. A tag of digits only is an option or an issue number: while
    /// no record files `topic-1`, no card and no wait names it, so the ask
    /// waits on `ci-speed` alone and a DECIDE item tagged only `#2` is answered
    /// on All, as an untagged item is. A slug that is more than digits keeps
    /// its bare card. A tag of digits only is never a topic, not even once a
    /// record files `topic-1`: the filed card stays, but no wait names it.
    #[test]
    fn a_number_tag_without_a_topic_record_makes_no_card_and_no_wait() {
        const ASK: &str = "ae-20261128T184200Z-00000001";
        let scratch = Scratch::new();
        let root = &scratch.0;
        let dir = seat(root, "owner-seat", FIRST);
        let memo = dir.join(crate::store::MEMO);
        let filed = "2026-11-28T18:00:00Z\tlead\ttopic-ci-speed\ttitle: CI speed | state: moving\n";
        write(&memo, filed);
        let event = Value::obj(
            [
                ("ts", "2026-11-28T18:42:00Z"),
                ("actor", crate::tracked::CONSOLE_SINK),
                ("action", "ask"),
                ("target", "lead"),
                ("target_slot", "main"),
                ("target_session", "owner-seat"),
                ("ref", ASK),
                ("summary", "#ci-speed: #1 no go for it"),
            ]
            .into_iter()
            .map(|(key, value)| (key, Value::str(value))),
        );
        crate::store::open(&dir)
            .append_event(&format!("{}\n", event.render()))
            .unwrap_or_else(|error| panic!("append: {error}"));
        let items = crate::desk::parse_input(
            b"DECIDE\nD1 | Which lane? 1) m2 2) hp #2\nD2 | Gate it now? #ci-speed\n\
              D3 | Plan it? #2026-plan\n",
        )
        .unwrap_or_else(|error| panic!("board: {error:?}"));
        crate::deskstore::set(
            &dir,
            items,
            crate::time::Timestamp::from_epoch(1_795_000_000),
            "lead",
        )
        .unwrap_or_else(|error| panic!("publish board: {error}"));

        let column = collect(root, &mut Sticky::default());
        assert_eq!(
            slugs(&column),
            ["2026-plan", "ci-speed"],
            "{:?}",
            column.waits
        );
        assert_eq!(needs(&column), ["2026-plan", "ci-speed"]);
        let waited: Vec<&str> = column.waits.keys().map(String::as_str).collect();
        assert_eq!(waited, ["2026-plan", "ci-speed"]);
        assert_eq!(
            wait_texts(&column, "ci-speed"),
            ["Gate it now? #ci-speed", "#ci-speed: #1 no go for it"]
        );
        assert_eq!(wait_texts(&column, "2026-plan"), ["Plan it? #2026-plan"]);
        let untagged: Vec<&str> = column
            .untagged
            .iter()
            .map(|wait| wait.text.as_str())
            .collect();
        assert_eq!(untagged, ["Which lane? 1) m2 2) hp #2"]);
        let tags: Vec<Vec<&str>> = column
            .decide
            .iter()
            .map(|item| item.tags.iter().map(String::as_str).collect())
            .collect();
        assert_eq!(tags, [vec![], vec!["ci-speed"], vec!["2026-plan"]]);

        write(
            &memo,
            format!("{filed}2026-11-28T18:50:00Z\tlead\ttopic-1\tstate: closed\n"),
        );
        let column = collect(root, &mut Sticky::default());
        assert_eq!(
            slugs(&column),
            ["2026-plan", "ci-speed", "1"],
            "{:?}",
            column.waits
        );
        assert_eq!(needs(&column), ["2026-plan", "ci-speed"]);
        assert!(!column.waits.contains_key("1"));
    }
}
