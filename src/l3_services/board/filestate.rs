//! Watchdog measurements only. No verdict leaves this module.
use super::{LineBody, ToolKind, Value as V, codex};
use crate::meta::{Meta, RosterEntry as Seat, Rows::Valid};
use crate::time::Timestamp;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

type Word = &'static str;
#[derive(Default)]
pub(crate) struct Seen {
    start: String,
    id: String,
    path: PathBuf,
    stamp: Option<std::fs::Metadata>,
    since: i64,
    turn: String,
    state: Word,
    cached: Word,
    pair: Option<(Word, Word)>,
    counted: bool,
    process: Option<(PathBuf, u32)>,
    retry: u8,
    why: Word,
    row: Word,
    offset: u64,
    header: Option<bool>,
    foreign: bool,
}

impl Seen {
    fn bind(&mut self, meta: &Meta, entry: &Seat, tool: ToolKind) -> Option<()> {
        use crate::meta::RecordedConfigHome::{Implicit, Path};
        let slot = &entry.slot;
        let Valid(launch) = meta.launch_baseline(slot) else {
            return None;
        };
        if launch.start != self.start {
            return None;
        }
        let pid = self.start.rsplit_once(':')?.1.parse().ok()?;
        self.since = meta
            .launch_epoch(slot)
            .or_else(|| crate::forkid::epoch(pid))?;
        let super::BoardSpec::Stream(stream) = tool.adapter().board else {
            return None;
        };
        let (path, _) = super::locate_seat(stream, tool, entry, None).ok()?;
        if tool.names_its_conversation() {
            let (Implicit(home) | Path(home)) = &entry.config_home else {
                return None;
            };
            let cwd = crate::meta::resolve_seat_dir(meta, slot).ok()?;
            let id = crate::forkid::at_start(home, pid, cwd.as_ref())?;
            if Some(&id) != entry.harness_session.as_ref() {
                return None;
            }
            self.process = Some((home.clone(), pid));
        }
        self.path = path;
        Some(())
    }

    fn read(&mut self, dir: &Path, meta: &Meta, entry: &Seat, tool: ToolKind) -> Option<Word> {
        let slot = &entry.slot;
        self.why = "binding";
        let id = entry.harness_session.as_deref()?;
        if crate::conversation::holder(dir, slot, id).is_some() {
            self.why = "other seat";
            return None;
        }
        if self.path.as_os_str().is_empty() {
            if self.retry > 0 {
                self.retry -= 1;
                return None;
            }
            self.retry = 8;
            self.bind(meta, entry, tool)?;
            self.retry = 0;
            self.header = None;
        } else if let Some((store, pid)) = &self.process
            && crate::forkid::still_in(store, *pid, id).is_none()
        {
            return None;
        }
        let stat = super::lstat_regular(&self.path).ok()??;
        let mut from = 0;
        if let Some(old) = &self.stamp {
            if !super::same_file(old, &stat) || stat.len() < old.len() {
                self.path.clear();
                self.stamp = None;
                return None;
            }
            if old.len() == stat.len() && old.modified().ok()? == stat.modified().ok()? {
                return Some(self.cached);
            }
            if old.len() == stat.len() {
                self.header = None;
            } else if !self.state.is_empty() {
                from = self.offset;
            }
        }
        self.stamp = Some(stat.clone());
        self.cached = "launch";
        let launch = meta.launch_id(slot)?;
        let cap = 1024 * 1024;
        let mut proved = tool.names_its_conversation() || from > 0 || self.header == Some(true);
        if !proved && self.header.is_none() && stat.len() > cap {
            proved = super::launch_cursor(entry, launch)
                .is_some_and(|c| c.path == self.path && c.identity == super::identity_of(&stat));
        }
        let at = stat.len().saturating_sub(cap).max(from);
        if at != from || from == 0 {
            self.state = "";
            self.foreign = false;
        }
        // Only a complete record can prove a boundary when the cap cuts the prefix.
        let mut skip = at != from;
        let mut clean = true;
        let path = self.path.clone();
        let mut visit = |line: super::Line| {
            if std::mem::take(&mut skip) {
                return;
            }
            let LineBody::Full(bytes) = line.body else {
                clean = false;
                return;
            };
            if line.offset == 0 && tool == ToolKind::steered() {
                clean &= codex::conversation_id(&bytes).as_deref() == Some(id);
            }
            clean &= self
                .consume(&bytes, tool, launch, id, &mut proved)
                .is_some();
        };
        let commit =
            super::stream_span(&path, &stat, at, stat.len(), super::FNV_BASIS, &mut visit).ok()?;
        // A short prefix can still grow its first developer marker.
        if proved || stat.len() > 256 * 1024 {
            self.header.get_or_insert(proved);
        }
        self.offset = commit.committed;
        self.cached = if self.foreign || !proved {
            self.state = "";
            "launch"
        } else if !clean {
            self.state = "";
            "unreadable row"
        } else if commit.ending.torn {
            "cut row"
        } else if self.state.is_empty() {
            "no start"
        } else {
            self.state
        };
        Some(self.cached)
    }

    fn consume(
        &mut self,
        bytes: &[u8],
        tool: ToolKind,
        launch: &str,
        id: &str,
        proved: &mut bool,
    ) -> Option<()> {
        use codex::Boundary::{Ended, Started, Unreadable};
        let text = std::str::from_utf8(bytes).ok()?;
        let keys = ["message", "event_msg", r"\u", "_version"];
        if !keys.iter().any(|key| text.contains(*key)) {
            return Some(());
        }
        let row = crate::json::parse(text).ok()?;
        if row.get("schema_version").is_some() || row.get("row_version").is_some() {
            return None;
        }
        let fresh = || {
            let at = Timestamp::parse_micros(row.get_str("timestamp")?)?;
            (at / 1_000_000 >= self.since).then_some(())
        };
        if tool == ToolKind::steered() {
            if codex::developer_record_carries(text, "AE_CODEX_LAUNCH_ID=") {
                let mine =
                    codex::developer_record_carries(text, &format!("AE_CODEX_LAUNCH_ID={launch}"));
                self.foreign = !mine;
                *proved = mine;
                self.state = "";
            }
            let kind = || match row.get("payload")?.get_str("type")? {
                "task_started" => Some("task_started"),
                "turn_started" => Some("turn_started"),
                "turn_complete" => Some("turn_complete"),
                "task_complete" => Some("task_complete"),
                "turn_aborted" => Some("turn_aborted"),
                _ => None,
            };
            match codex::boundary_of(&row).ok()? {
                Some(Started {
                    root: true,
                    turn_id,
                }) => {
                    self.turn = turn_id;
                    self.row = kind()?;
                    self.state = fresh().map_or("", |()| "running");
                }
                Some(Ended { turn_id })
                    if self.state == "running"
                        && turn_id.as_deref().is_none_or(|t| t == self.turn) =>
                {
                    self.state = "ended";
                    self.row = kind()?;
                }
                Some(Unreadable) => return None,
                _ => {}
            }
        } else if matches!(row.get_str("type"), Some("user" | "assistant")) {
            if row.get_str("sessionId") != Some(id) {
                return None;
            }
            if row.get("isSidechain") == Some(&V::Bool(true))
                || row.get("isCompactSummary") == Some(&V::Bool(true))
            {
                return Some(());
            }
            let message = row.get("message")?;
            let content = match message.get("content")? {
                V::Str(s) => s.as_str(),
                V::Arr(parts) => parts
                    .iter()
                    .find_map(|p| p.get_str("text"))
                    .unwrap_or_default(),
                _ => return None,
            };
            let role = message.get_str("role")?;
            if role == "user" {
                if content.starts_with("[Request interrupted") {
                    self.state = fresh().map_or("", |()| "ended");
                    self.row = "interrupt";
                    return Some(());
                }
                if super::claude::is_tool_result(&row)
                    || content.starts_with("<bash-")
                    || super::claude::is_plumbing(&row, content, false)
                {
                    return Some(());
                }
            }
            self.row = if role == "user" { "user" } else { "assistant" };
            self.state = match role {
                "user" => fresh().map_or("", |()| "running"),
                "assistant" if self.state.is_empty() => "",
                "assistant" if row.get("isApiErrorMessage") == Some(&V::Bool(true)) => "failed",
                "assistant" => match message.get_str("stop_reason") {
                    Some("end_turn" | "stop_sequence" | "max_tokens") => "ended",
                    Some("tool_use") | None => "running",
                    _ => "",
                },
                _ => return None,
            };
        }
        Some(())
    }
}

const CELLS: [&str; 6] = ["ts", "slot", "client", "file", "screen", "row"];
const FILE: &str = "filestate.json";
const CAP: u64 = 64 * 1024;
const KINDS: [&str; 4] = [
    "file running/screen idle",
    "file ended/screen busy",
    "file failed/screen none",
    "file none/screen failed",
];

fn members(node: &V) -> Option<&[(String, V)]> {
    let V::Obj(items) = node else { return None };
    Some(items)
}

fn load(dir: &Path) -> Option<V> {
    use crate::store::{SourceRead::Ready, read_nofollow_capped};
    let Ready(bytes) = read_nofollow_capped(&dir.join(FILE), CAP).ok()? else {
        return None;
    };
    decode(&bytes)
}

fn decode(bytes: &[u8]) -> Option<V> {
    let book = crate::json::parse(std::str::from_utf8(bytes).ok()?).ok()?;
    for (client, versions) in members(book.get("clients")?)? {
        if !matches!(client.as_str(), "codex" | "claude") {
            return None;
        }
        for (version, counts) in members(versions)? {
            if version != "unknown" && !crate::toolversion::is_release(version) {
                return None;
            }
            for (key, n) in members(counts)? {
                match (key.as_str(), n) {
                    ("agree" | "blind", V::Num(0..)) => {}
                    ("unknown" | "disagree", V::Obj(fields))
                        if fields.iter().all(|(_, n)| matches!(n, V::Num(0..))) => {}
                    _ => return None,
                }
            }
        }
    }
    let V::Arr(rows) = book.get("last")? else {
        return None;
    };
    for row in rows {
        let V::Obj(fields) = row else { return None };
        if fields.len() != 6
            || !CELLS.iter().all(|key| {
                row.get_str(key)
                    .is_some_and(|s| (1..=40).contains(&s.len()))
            })
        {
            return None;
        }
    }
    (book.get("version") == Some(&V::Num(1)) && rows.len() <= 50).then_some(book)
}

fn field<'a>(value: &'a mut V, name: &str, default: V) -> Option<&'a mut V> {
    let V::Obj(items) = value else { return None };
    let index = items
        .iter()
        .position(|(key, _)| key == name)
        .unwrap_or(items.len());
    if index == items.len() {
        items.push((name.to_owned(), default));
    }
    items.get_mut(index).map(|(_, v)| v)
}
fn add(node: &mut V, key: &str) -> Option<()> {
    let V::Num(n) = field(node, key, V::Num(0))? else {
        return None;
    };
    *n = n.saturating_add(1);
    Some(())
}

fn count(
    book: &mut V,
    client: &str,
    version: &str,
    slot: &str,
    (file, screen): (Word, Word),
    row: Word,
) -> Option<()> {
    let empty = || V::Obj(vec![]);
    let clients = field(book, "clients", empty())?;
    let versions = field(clients, client, empty())?;
    let totals = field(versions, version, empty())?;
    match (file, screen) {
        (_, "") => return add(field(totals, "unknown", empty())?, "screen"),
        ("running" | "ended" | "failed", _) => {}
        _ => return add(field(totals, "unknown", empty())?, file),
    }
    let kind = match (file, screen) {
        (_, "failed") if client == "codex" => return add(totals, "blind"),
        ("running", "idle") => 0,
        ("ended", "busy") => 1,
        ("failed", "idle" | "busy") => 2,
        (_, "failed") if file != "failed" => 3,
        _ => return add(totals, "agree"),
    };
    add(field(totals, "disagree", empty())?, KINDS[kind])?;
    let V::Arr(last) = field(book, "last", V::Arr(vec![]))? else {
        return None;
    };
    let ts = Timestamp::now().to_string();
    let values = [ts.as_str(), slot, client, file, screen, row].map(V::str);
    last.push(V::obj(CELLS.into_iter().zip(values)));
    drop(last.drain(..last.len().saturating_sub(50)));
    Some(())
}

pub(crate) type Carry = BTreeMap<String, Seen>;
type Frame = (String, Option<String>, ToolKind, Word);
pub(crate) fn observe(
    dir: &Path,
    prior: &mut Carry,
    frames: Vec<Frame>,
    bytes: &[u8],
) -> Option<()> {
    let meta = Meta::parse(std::str::from_utf8(bytes).ok()?);
    let mut next = Carry::new();
    let mut book = None;
    for (slot, start, tool, screen) in frames {
        let Some(entry) = meta.roster().iter().find(|e| e.slot == slot) else {
            continue;
        };
        let mut seen = prior.remove(&slot).unwrap_or_default();
        let start = start.unwrap_or_default();
        if start != seen.start || entry.harness_session.as_deref() != Some(seen.id.as_str()) {
            seen = Seen {
                start,
                id: entry.harness_session.clone().unwrap_or_default(),
                ..Seen::default()
            };
        }
        let file = seen.read(dir, &meta, entry, tool).unwrap_or(seen.why);
        let pair = (file, screen);
        if Some(pair) != seen.pair {
            seen.pair = Some(pair);
            seen.counted = false;
        } else if !seen.counted {
            let client = tool.as_str();
            let version = match meta.tool_version(&slot) {
                Valid(crate::toolversion::Seen::Release(v)) => v,
                _ => "unknown".to_owned(),
            };
            let data = book.get_or_insert_with(|| {
                load(dir)
                    .unwrap_or_else(|| V::obj([("version", V::Num(1)), ("last", V::Arr(vec![]))]))
            });
            count(data, client, &version, &slot, pair, seen.row)?;
            seen.counted = true;
        }
        next.insert(slot, seen);
    }
    *prior = next;
    let bytes = book?.render();
    if u64::try_from(bytes.len()).ok()? <= CAP && crate::store::binding::same_watch_origin(dir) {
        crate::store::publish_private_in(dir, FILE, bytes.as_bytes()).ok()?;
    }
    Some(())
}

pub(crate) fn lines(dir: &Path) -> Option<Vec<String>> {
    let book = load(dir)?;
    let mut lines = Vec::new();
    for (client, versions) in members(book.get("clients")?)? {
        for (version, counts) in members(versions)? {
            let number = |obj: &V, key: &str| match obj.get(key) {
                Some(V::Num(n)) => *n,
                _ => 0,
            };
            let agree = number(counts, "agree");
            let blind = number(counts, "blind");
            let mut total = agree;
            let mut tail = String::new();
            for name in KINDS {
                let n = counts.get("disagree").map_or(0, |obj| number(obj, name));
                if n > 0 {
                    total = total.saturating_add(n);
                    let _ = write!(tail, "; {n} {name}");
                }
            }
            if blind > 0 {
                let _ = write!(
                    tail,
                    "; screen failed {blind} times, which a codex file never says"
                );
            }
            lines.push(format!(
                "file and screen agree {agree} of {total} times ({client} {version}){tail}"
            ));
        }
    }
    Some(lines)
}

/// Exercise both hostile inputs through the existing board fuzz targets.
#[doc(hidden)]
pub fn fuzz(bytes: &[u8], tool: ToolKind) {
    let _ = decode(bytes);
    let mut proved = false;
    let mut seen = Seen::default();
    for row in bytes.split(|b| *b == b'\n') {
        let _ = seen.consume(row, tool, "launch", "dummy", &mut proved);
    }
}
