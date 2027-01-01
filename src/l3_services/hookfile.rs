//! The files of the hook state. The module writes its record to
//! `<session>/hookstate/<slot>.<launch>/state`, which belongs to the start that was given that
//! folder. The watchdog publishes `<session>/hookstate.json`, which `ae list` and doctor read.

use crate::board::filestate;
use crate::digest::AgentEntry;
use crate::hookstate::{
    ASK_AFTER_MS, Class, Held, Memory, Pair, Phase, RECORD_CAP, Record, Screen, Source, State,
    decide,
};
use crate::inventory::ServerId;
use crate::json::Value as V;
use crate::meta::{Meta, RecordedConfigHome, RosterEntry};
use crate::store::SourceRead;
use crate::tool::ToolKind;
use crate::watchdog::HumanPrompt;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const ROOT: &str = "hookstate";
const FILE: &str = "state";
const MANIFEST: &str = r#"{"name":"ae-state","version":"1.0.0"}"#;
const SCRIPT: &str = include_str!("hookfile.js");
const SNAPSHOT: &str = "hookstate.json";
const SNAPSHOT_CAP: u64 = 64 * 1024;
/// The sources that a count names, in the order of their rank.
const SOURCES: [&str; 3] = ["hook", "file", "screen"];

/// Whether a release has what the module asks of the client.
pub(crate) fn supported(release: &str) -> bool {
    crate::toolversion::is_release(release)
        && crate::toolversion::release_parts(release) >= [2, 1, 335, 0]
}

/// The plugin folder of the module and the record folder of the start `launch` of `slot`.
/// A record that an earlier process left there goes first.
pub(crate) fn prepare(session_dir: &Path, slot: &str, launch: &str) -> Option<(String, String)> {
    let folder = folder(session_dir, slot, launch)?;
    let base = session_dir.parent()?.parent()?;
    let plugin = crate::deliver::direct::materialize(base, MANIFEST, SCRIPT, "No state module.")?;
    crate::deliver::direct::private(&session_dir.join(ROOT))?;
    crate::deliver::direct::private(&folder)?;
    let _ = std::fs::remove_file(folder.join(FILE));
    Some((plugin, folder.to_str()?.to_owned()))
}

/// The seat that a record must be of.
pub(crate) struct Seat<'a> {
    pub slot: &'a str,
    pub launch: &'a str,
    /// The proven pid of the client process.
    pub pid: u32,
    /// The conversation that ae records.
    pub recorded: &'a str,
    /// The Claude config home of the seat.
    pub store: Option<&'a Path>,
}

pub(crate) fn folder(session_dir: &Path, slot: &str, launch: &str) -> Option<PathBuf> {
    (crate::requests::is_slot(slot) && crate::archive::is_canonical_uuid(launch))
        .then(|| session_dir.join(ROOT).join(format!("{slot}.{launch}")))
}

/// The record of `seat`, read without a link and capped. It counts only for the seat's process
/// and for the recorded conversation or the one that the client's own pid record names.
pub(crate) fn read(session_dir: &Path, seat: &Seat<'_>) -> Option<Record> {
    let folder = folder(session_dir, seat.slot, seat.launch)?;
    crate::store::prove_real_directory(&session_dir.join(ROOT)).ok()?;
    crate::store::prove_real_directory(&folder).ok()?;
    let cap = u64::try_from(RECORD_CAP).ok()?;
    let SourceRead::Ready(bytes) =
        crate::store::read_nofollow_capped(&folder.join(FILE), cap).ok()?
    else {
        return None;
    };
    let record = crate::hookstate::parse(&bytes)?;
    let mine = record.pid == seat.pid
        && (record.session == seat.recorded
            || seat.store.is_some_and(|store| {
                crate::forkid::still_in(store, record.pid, &record.session).is_some()
            }));
    mine.then_some(record)
}

/// What a judged seat showed in a cycle: its slot, the proven start `slot:launch:pid` of a seat
/// that runs the module, its screen, whether another conversation is visible, client and early pair.
pub(crate) type Shown = (String, Option<String>, Screen, bool, ToolKind, Option<Pair>);
/// What the decision keeps of each slot.
pub(crate) type Memories = BTreeMap<String, (Memory, Option<Pair>, bool)>;

/// The screen for the decision: a question outranks what the frame says.
pub(crate) fn screen(asks: bool, frame: &str) -> Screen {
    match frame {
        _ if asks => Screen::Asks,
        "busy" => Screen::Busy,
        "idle" => Screen::Idle,
        "failed" => Screen::Failed,
        _ => Screen::Unknown,
    }
}

/// `at` in milliseconds since the epoch.
pub(crate) fn millis(at: SystemTime) -> Option<u64> {
    u64::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
}

/// The record of the seat whose proven start is `slot:launch:pid`.
fn bound(dir: &Path, entry: &RosterEntry, start: &str) -> Option<Record> {
    let (head, pid) = start.rsplit_once(':')?;
    let (slot, launch) = head.split_once(':')?;
    let store = match &entry.config_home {
        RecordedConfigHome::Path(home) | RecordedConfigHome::Implicit(home) => Some(home.as_path()),
        _ => None,
    };
    let seat = Seat {
        slot,
        launch,
        pid: pid.parse().ok()?,
        recorded: entry.harness_session.as_deref().unwrap_or_default(),
        store,
    };
    read(dir, &seat)
}

pub(crate) struct Ask {
    pub prompt: HumanPrompt,
    pub at: u64,
    /// Record number and whether Claude's own two-minute check has had a minute to spare.
    pub bypass: Option<(u64, bool)>,
}

fn bypass_due(age_ms: u64) -> bool {
    age_ms >= 180_000
}

/// The question that the module of the seat holds open for the proven start, once it is old
/// enough to be one.
pub(crate) fn asking(dir: &Path, entry: &RosterEntry, start: &str) -> Option<Ask> {
    let record = bound(dir, entry, start)?;
    let age = millis(SystemTime::now())?.saturating_sub(record.at);
    (record.phase == Phase::Asks && age >= ASK_AFTER_MS).then(|| Ask {
        prompt: HumanPrompt::held_ask(record.class),
        at: record.at,
        bypass: (record.class == Class::Bypass).then_some((record.n, bypass_due(age))),
    })
}

/// What is held from the seat now, the limit or expired login that its record or session file
/// names, and the end of its newest done turn in ms. Read fresh and decided on a copy of the
/// memory of [`publish`].
pub(crate) fn held(
    dir: &Path,
    raw: &[u8],
    (slot, start, tool): (&str, &str, ToolKind),
    (server, pane): (&ServerId, &str),
    (screen, files, memories): (Screen, &mut filestate::Carry, Option<&Memories>),
) -> (Held, Option<Class>, Option<u64>, Option<Pair>) {
    let meta = Meta::parse(&String::from_utf8_lossy(raw));
    let Some(entry) = meta.roster().iter().find(|entry| entry.slot == slot) else {
        return (Held::Free, None, None, None);
    };
    // A Codex hold needs a matching title. Observation alone can also use an ordinary title.
    let shows = || {
        let title = crate::transport::observe_pane_title(server, pane);
        let thread = entry.harness_session.as_deref();
        thread.is_some_and(|thread| crate::deliver::direct::names(title.as_deref(), thread))
    };
    let mut file = filestate::fact_now(files, dir, &meta, entry, tool, start);
    let rollout = file.take_if(|_| tool == ToolKind::steered() && !shows());
    let record = bound(dir, entry, start);
    let (record, file) = (record.as_ref(), file.as_ref());
    let mut memory = memories
        .and_then(|m| m.get(slot))
        .map(|(memory, ..)| memory.clone())
        .unwrap_or_default();
    let now = millis(SystemTime::now()).unwrap_or_default();
    let launch = meta.launch_id(slot).unwrap_or_default();
    let verdict = decide(launch, record, file, screen, now, &mut memory);
    let failed = (verdict.state == State::Failed)
        .then_some(verdict.class)
        .filter(|class| matches!(class, Class::Limit | Class::Login));
    let ended = match (verdict.state, verdict.source) {
        // A session start writes `ended` with no prompt: that ends no turn.
        (State::Ended, Source::Hook) => record.filter(|r| !r.prompt.is_empty()).map(|r| r.at),
        (State::Ended, Source::File) => file.map(|row| row.row_at),
        _ => None,
    };
    let held = crate::hookstate::held(verdict.state, record, file, screen, now);
    (held, failed, ended, memory.pair(rollout))
}

/// Decide the state of each judged seat of a cycle and publish it with the counts of each source.
/// Display takes the reread. Counts compare the earlier pair once per run.
pub(crate) fn publish(
    dir: &Path,
    raw: &[u8],
    shown: &[Shown],
    files: &filestate::Carry,
    memories: &mut Memories,
    every: u64,
    mut report: impl FnMut(&str),
) -> Option<()> {
    let meta = Meta::parse(std::str::from_utf8(raw).ok()?);
    let now = millis(SystemTime::now())?;
    let before = stored(dir);
    let mut counts = SOURCES.map(|source| tally(before.as_ref(), source));
    // A time carries over only from a document that is still current.
    let held = before.filter(current);
    let mut seats = Vec::new();
    let mut prior = std::mem::take(memories);
    for (slot, start, screen, elsewhere, tool, pair) in shown {
        let Some(entry) = meta.roster().iter().find(|entry| entry.slot == *slot) else {
            continue;
        };
        let record = start.as_deref().and_then(|start| bound(dir, entry, start));
        let file = filestate::fact(files, slot).filter(|_| !*elsewhere);
        let launch = meta.launch_id(slot).unwrap_or_default();
        let (mut memory, mut previous, mut lasted) = prior.remove(slot).unwrap_or_default();
        let (hook, file) = (record.as_ref(), file.as_ref());
        let verdict = decide(launch, hook, file, *screen, now, &mut memory);
        if let Some(pair) = pair.as_ref().filter(|_| !*elsewhere) {
            let same = Some(pair) == previous.as_ref();
            let source = pair.source.as_str();
            if !same {
                let at = SOURCES.iter().position(|&s| s == source)?;
                let count = &mut counts[at][usize::from(pair.conflict)];
                *count = count.saturating_add(1);
            } else if pair.conflict && !lasted && crate::requests::is_slot(slot) {
                let (client, word, frame) = (tool.as_str(), pair.word, pair.screen);
                report(&format!("{slot} {client} {source} {word} screen {frame}"));
            }
            previous = Some(pair.clone());
            lasted = same;
        }
        memories.insert(slot.clone(), (memory, previous, lasted));
        let mut seat = vec![
            ("state", V::str(verdict.state.as_str())),
            ("source", V::str(verdict.source.as_str())),
        ];
        // Only a seat with a proven start can have a record of its module.
        if start.is_some() {
            seat.push(("record", V::Bool(record.is_some())));
        }
        // A turn runs by the file and the screen says nothing, as at a question of the client
        // that ae does not read: doctor names a seat that stays so for a minute.
        if (verdict.state, verdict.source) == (State::Running, Source::File)
            && *screen == Screen::Unknown
        {
            let since = held
                .as_ref()
                .and_then(|document| number(document.get("seats")?.get(slot)?, "unseen_since"))
                .unwrap_or(now);
            seat.push(("unseen_since", V::Num(i64::try_from(since).ok()?)));
        }
        seats.push((slot.clone(), V::obj(seat)));
    }
    let counts = counts.map(|[agree, disagree]| {
        V::obj([("agree", V::Num(agree)), ("disagree", V::Num(disagree))])
    });
    let document = V::obj([
        ("v", V::Num(2)),
        ("at", V::Num(i64::try_from(now).ok()?)),
        ("every", V::Num(i64::try_from(every).ok()?)),
        ("seats", V::Obj(seats)),
        ("counts", V::obj(SOURCES.into_iter().zip(counts))),
    ]);
    if crate::store::binding::same_watch_origin(dir) {
        crate::store::publish_private_in(dir, SNAPSHOT, document.render().as_bytes()).ok()?;
    }
    Some(())
}

/// The switch is off: the watchdog of this directory takes the published file away.
pub(crate) fn remove(dir: &Path) {
    if crate::store::binding::same_watch_origin(dir) {
        let _ = std::fs::remove_file(dir.join(SNAPSHOT));
    }
}

/// The published document, whatever its age.
fn stored(dir: &Path) -> Option<V> {
    let SourceRead::Ready(bytes) =
        crate::store::read_nofollow_capped(&dir.join(SNAPSHOT), SNAPSHOT_CAP).ok()?
    else {
        return None;
    };
    let document = crate::json::parse(std::str::from_utf8(&bytes).ok()?).ok()?;
    (document.get("v") == Some(&V::Num(2))).then_some(document)
}

/// The published document, unless it is stale.
fn published(dir: &Path) -> Option<V> {
    stored(dir).filter(current)
}

/// Whether a published document is current: not older than three cycles of its watchdog, or not
/// older than a minute.
fn current(document: &V) -> bool {
    let (Some(every), Some(at), Some(now)) = (
        number(document, "every"),
        number(document, "at"),
        millis(SystemTime::now()),
    ) else {
        return false;
    };
    now.saturating_sub(at) <= every.saturating_mul(3).max(60).saturating_mul(1000)
}

/// The member `key` of `object`, when it is a count or a time.
fn number(object: &V, key: &str) -> Option<u64> {
    match object.get(key) {
        Some(&V::Num(n)) => u64::try_from(n).ok(),
        _ => None,
    }
}

/// The agreements and disagreements of `source` in a published document.
fn tally(document: Option<&V>, source: &str) -> [i64; 2] {
    ["agree", "disagree"].map(|key| {
        match document.and_then(|held| held.get("counts")?.get(source)?.get(key)) {
            Some(&V::Num(n)) => n.max(0),
            _ => 0,
        }
    })
}

/// What `ae doctor` says of a session: the counts of each source, each seat without a record, and
/// each seat whose screen stays unknown while its file says that a turn runs.
pub(crate) fn lines(dir: &Path) -> Vec<String> {
    let Some(document) = published(dir) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for source in SOURCES {
        let [agree, disagree] = tally(Some(&document), source);
        if agree > 0 || disagree > 0 {
            lines.push(format!(
                "hook state {source}: agree {agree}, disagree {disagree}"
            ));
        }
    }
    if let Some(V::Obj(seats)) = document.get("seats") {
        let at = number(&document, "at").unwrap_or_default();
        for (slot, seat) in seats {
            if !crate::requests::is_slot(slot) {
                continue;
            }
            if seat.get("record") == Some(&V::Bool(false)) {
                lines.push(format!("hook state: {slot} has no record of its module"));
            }
            if number(seat, "unseen_since").is_some_and(|since| at.saturating_sub(since) > 60_000) {
                lines.push(format!(
                    "hook state: {slot} reads running from its file and its screen is unknown"
                ));
            }
        }
    }
    lines
}

/// Give each listed seat the source of its published state. The caller asks for the switch first.
pub(crate) fn name_sources(dir: &Path, agents: &mut [AgentEntry]) {
    let Some(document) = published(dir) else {
        return;
    };
    for agent in agents {
        let said = agent
            .slot
            .as_deref()
            .and_then(|slot| document.get("seats")?.get(slot)?.get_str("source"));
        agent.state_source = SOURCES
            .into_iter()
            .find(|&known| said == Some(known))
            .map(ToOwned::to_owned);
    }
}

#[cfg(test)]
#[path = "hookfile_spec.rs"]
mod spec;
