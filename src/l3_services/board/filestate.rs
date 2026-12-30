//! Watchdog measurements only. No verdict leaves this module.
use super::{ToolKind, Value as V, codex};
use crate::meta::{Meta, RosterEntry as Seat, Rows::Valid};
use crate::time::Timestamp;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read, Seek, SeekFrom};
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
        self.retry = 0;
        self.header = None;
        self.offset = 0;
        Some(())
    }

    fn read(&mut self, dir: &Path, meta: &Meta, entry: &Seat, tool: ToolKind) -> Option<Word> {
        self.why = "binding";
        let id = entry.harness_session.as_deref()?;
        if crate::conversation::holder(dir, &entry.slot, id).is_some() {
            self.why = "other seat";
            return None;
        }
        self.retry = self.retry.saturating_sub(1);
        if self.retry > 0 {
            return None;
        }
        if self.path.as_os_str().is_empty() {
            self.retry = 8;
            self.bind(meta, entry, tool)?;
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
            if old.len() == stat.len() && self.cached != "prefix" {
                if old.modified().ok()? == stat.modified().ok()? {
                    return Some(self.cached);
                }
                self.header = None;
            } else if self.header == Some(true) {
                from = self.offset;
            }
        }
        let launch = meta.launch_id(&entry.slot)?;
        let cap = super::LINE_CAP as u64;
        let mut proved = tool.names_its_conversation() || self.header == Some(true);
        if self.header == Some(false) {
            return Some("launch");
        }
        // On first contact fold the Codex launch prefix into this read. Never ask a
        // delivery cursor for proof: an incomplete last record disqualifies it.
        let tail = stat.len().saturating_sub(cap).max(from);
        let at = if proved { tail } else { 0 };
        let until = stat.len().min(at.saturating_add(4 * cap));
        if at != from || from == 0 {
            self.state = "";
        }
        let mut file = super::open_located(&self.path, &stat).ok()?;
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut data = vec![0; usize::try_from(until - at).ok()?];
        file.read_exact(&mut data).ok()?;
        let mut rows = data.as_slice();
        if at != from {
            rows = &rows[rows.iter().position(|b| *b == b'\n')? + 1..];
        }
        let count = rows.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let text = std::str::from_utf8(&rows[..count]).ok()?;
        let mut clean = true;
        // Consecutive identical records repeat the same transition.
        let mut prev = "";
        let mut pos = until - rows.len() as u64;
        for row in text.split_terminator('\n') {
            let row_at = pos;
            pos += row.len() as u64 + 1;
            if row.len() > super::LINE_CAP {
                clean = false;
            } else if row_at == 0 && tool == ToolKind::steered() {
                clean &= codex::conversation_id(row.as_bytes()).as_deref() == Some(id);
            } else if row != prev && (row_at >= tail || row.contains("AE_CODEX_LAUNCH_ID=")) {
                clean &= self.consume(row, tool, launch, id, &mut proved).is_some();
            }
            prev = row;
        }
        let torn = count != rows.len();
        if clean && (proved || !torn && until > 256 * 1024) {
            self.header = Some(proved);
        }
        let more = until < stat.len();
        self.stamp = Some(stat);
        if more {
            self.cached = "prefix";
            self.retry = if self.header.is_none() { 8 } else { 0 };
            self.offset = 0;
            return None;
        }
        self.offset = pos;
        self.cached = if !proved {
            self.state = "";
            "launch"
        } else if !clean {
            self.state = "";
            "unreadable row"
        } else if torn {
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
        text: &str,
        tool: ToolKind,
        launch: &str,
        id: &str,
        proved: &mut bool,
    ) -> Option<()> {
        use codex::Boundary::{Ended, Started, Unreadable};
        if !deciding(text, tool) {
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
            if codex::carries(&row, "AE_CODEX_LAUNCH_ID=") {
                let mine = codex::carries(&row, &format!("AE_CODEX_LAUNCH_ID={launch}"));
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

// Substrings admit candidates only. A JSON escape can spell a deciding key.
fn deciding(text: &str, tool: ToolKind) -> bool {
    let markers = if tool == ToolKind::steered() {
        ["task_", "turn_", "AE_CODEX_LAUNCH_ID="]
    } else {
        [r#""user""#, r#""assistant""#, "isApiErrorMessage"]
    };
    let mut keys = markers.into_iter().chain([r"\u", "_version"]);
    keys.any(|key| text.contains(key))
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
    let end = items.len();
    let index = items.iter().position(|f| f.0 == name).unwrap_or(end);
    if index == end {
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
pub(crate) fn observe(dir: &Path, prior: &mut Carry, frames: Vec<Frame>, raw: &[u8]) -> Option<()> {
    let meta = Meta::parse(std::str::from_utf8(raw).ok()?);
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
    for row in std::str::from_utf8(bytes).unwrap_or_default().lines() {
        let _ = seen.consume(row, tool, "launch", "dummy", &mut proved);
    }
}
