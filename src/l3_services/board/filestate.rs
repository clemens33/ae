//! Watchdog measurements, whose verdicts never leave this module, and two readings of a seat's
//! file: its last turn for the hook state, and whether a resumed conversation ends inside a turn.
use super::{ToolKind, Value as V, codex};
use crate::hookstate::Class;
use crate::meta::{Meta, RosterEntry as Seat, Rows::Valid};
use crate::time::Timestamp;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[doc(hidden)]
pub mod grok;

type Word = &'static str;
#[derive(Default, PartialEq, Eq)]
enum Header {
    #[default]
    Unseen,
    Mine,
    Foreign,
    Missing,
}

#[derive(Default)]
pub(crate) struct Seen {
    rollouts: super::Rollouts,
    start: String,
    id: String,
    path: PathBuf,
    stamp: Option<std::fs::Metadata>,
    since: i64,
    /// Process birth for an exact Codex resume, proved once for this binding.
    resumed: Option<i64>,
    /// The id of the last turn: Codex's turn, or the prompt of Claude's last user row.
    turn: String,
    /// The time of the last Claude row that decided, in milliseconds.
    row_at: u64,
    state: Word,
    cached: Word,
    pair: Option<(Word, Word)>,
    counted: bool,
    process: Option<(PathBuf, u32)>,
    retry: u8,
    why: Word,
    row: Word,
    offset: u64,
    header: Header,
    history: Option<bool>,
    /// The last row of a Claude conversation is a local command or a harness note.
    local_last: bool,
    /// Codex supplies the hook state with a class even for ends without a start.
    /// A Grok failure stays with the measurement.
    end: Option<Class>,
}

/// ps flattens arguments. Accept only the measured prefix: ae moves config pairs
/// behind the id, and a prompt or a config value can itself say "resume <id>".
fn resume_args(args: &str, id: &str) -> bool {
    let mut words = args.split_ascii_whitespace();
    let Some(program) = words.next() else {
        return false;
    };
    if program.rsplit('/').next() != Some("codex") || !crate::archive::is_canonical_uuid(id) {
        return false;
    }
    loop {
        match words.next() {
            Some("--yolo" | "--dangerously-bypass-approvals-and-sandbox") => {}
            Some("-m" | "--model" | "-a" | "--ask-for-approval" | "-s" | "--sandbox")
                if words.next().is_some_and(|value| !value.starts_with('-')) => {}
            Some(flag) if flag.strip_prefix("--model=").is_some_and(|m| !m.is_empty()) => {}
            Some("resume") => {
                return words.next() == Some(id)
                    && words.next().is_none_or(|w| {
                        matches!(w, "-c" | "--config" | "-C") || w.starts_with("--config=")
                    });
            }
            _ => return false,
        }
    }
}

fn resume_birth(pid: u32, stamp: i64, id: &str) -> Option<i64> {
    let (true, raw) = crate::transport::run_ps_observed(&crate::procs::PsArgv::args_of(&[pid]))?
    else {
        return None;
    };
    // The injected instructions can span lines. Only the first line names the subcommand.
    let table = crate::procs::parse_stat_table(raw.lines().next()?)?;
    let [(process, state)] = table.as_slice() else {
        return None;
    };
    if process.pid != pid || state.starts_with(['Z', 'X']) || !resume_args(&process.comm, id) {
        return None;
    }
    // ae stamps the launch after observing exec. ps can round the birth up one second.
    let born = crate::forkid::epoch(pid)?;
    (born <= stamp.saturating_add(1)).then_some(born.min(stamp))
}

impl Seen {
    /// Start over when the start or the conversation of the seat changed; whether it did.
    fn renew(&mut self, entry: &Seat, start: &str) -> bool {
        let id = entry.harness_session.as_deref();
        let changed = start != self.start || id != Some(self.id.as_str());
        if changed {
            let id = id.unwrap_or_default().to_owned();
            let start = start.to_owned();
            *self = Self {
                start,
                id,
                ..Self::default()
            };
        }
        changed
    }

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
        let stamp = meta.launch_epoch(slot);
        self.since = stamp.or_else(|| crate::forkid::epoch(pid))?;
        let super::BoardSpec::Stream(stream) = tool.adapter().board else {
            return None;
        };
        let (path, _) = super::locate_seat(stream, tool, entry, None, &mut self.rollouts).ok()?;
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
        self.retry = 0;
        if self.path == path {
            return Some(());
        }
        if tool == ToolKind::steered() {
            self.resumed = stamp.and_then(|at| resume_birth(pid, at, &self.id));
        }
        self.stamp = None;
        self.path = path;
        self.history = None;
        self.header = Header::Unseen;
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
        if self.path.as_os_str().is_empty() || tool == ToolKind::steered() && !self.start.is_empty()
        {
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
                self.header = Header::Unseen;
            } else if self.header != Header::Unseen {
                from = self.offset;
            }
        }
        let launch = meta.launch_id(&entry.slot)?;
        let cap = super::LINE_CAP as u64;
        if tool.names_its_conversation() {
            self.header = Header::Mine;
        }
        if self.header == Header::Missing {
            return Some("launch");
        }
        // On first contact fold the Codex launch prefix into this read. Never ask a
        // delivery cursor for proof: an incomplete last record disqualifies it.
        let tail = stat.len().saturating_sub(cap).max(from);
        let at = if self.header == Header::Unseen {
            0
        } else {
            tail
        };
        let until = stat.len().min(at.saturating_add(4 * cap));
        if at != from || from == 0 {
            self.state = "";
            self.end = None;
        }
        let mut file = super::open_located(&self.path, &stat).ok()?;
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut data = vec![0; usize::try_from(until - at).ok()?];
        file.read_exact(&mut data).ok()?;
        let more = until < stat.len();
        self.stamp = Some(stat);
        self.offset = from;
        let clean = self.scan(&data, at, tail, tool, launch, id);
        if self.header == Header::Unseen
            && clean
            && let Some(file) = &self.rollouts.file
            && !file.earlier.is_empty()
            && *self
                .history
                .get_or_insert_with(|| super::launch_proved(file, id, launch))
        {
            self.header = Header::Mine;
        }
        let torn = !more && self.offset != until;
        // A short prefix may still grow a marker. Only the writer can tear the last row.
        if self.header == Header::Unseen && clean && !torn && until > 256 * 1024 {
            self.header = Header::Missing;
        }
        self.cached = if more && matches!(self.header, Header::Mine | Header::Foreign) {
            self.offset = 0;
            "prefix"
        } else if self.header != Header::Mine {
            (self.state, self.end) = ("", None);
            "launch"
        } else if !clean {
            (self.state, self.end) = ("", None);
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

    fn scan(
        &mut self,
        data: &[u8],
        at: u64,
        tail: u64,
        tool: ToolKind,
        launch: &str,
        id: &str,
    ) -> bool {
        let mut skip = at != self.offset;
        self.offset = at;
        let mut clean = true;
        for raw in records(data) {
            let Some(bytes) = raw.strip_suffix(b"\n") else {
                break;
            };
            let pos = self.offset;
            self.offset += raw.len() as u64;
            if std::mem::take(&mut skip) {
                continue;
            }
            if pos == 0 && tool == ToolKind::steered() {
                if bytes.len() > super::LINE_CAP
                    || codex::conversation_id(bytes).as_deref() != Some(id)
                {
                    return false;
                }
                if self.resumed.is_some() {
                    self.header = Header::Mine;
                }
                continue;
            }
            let Some(row) = record_text(bytes) else {
                clean &= pos < tail;
                continue;
            };
            if pos >= tail || row.contains("AE_CODEX_LAUNCH_ID=") || row.contains(r"\u") {
                clean &= self.consume(row, tool, launch, id, pos < tail).is_some() || pos < tail;
            }
        }
        clean
    }

    /// Old markers predate the resume. Appended turns cannot restore a vetoed resume.
    fn ignore_marker(&self, at: Option<i64>) -> bool {
        self.resumed.is_some_and(|birth| {
            self.header == Header::Foreign || at.is_some_and(|epoch| epoch < birth)
        })
    }

    fn consume(
        &mut self,
        text: &str,
        tool: ToolKind,
        launch: &str,
        id: &str,
        prefix: bool,
    ) -> Option<()> {
        use codex::Boundary::{Ended, Started, Unreadable};
        if !deciding(text, tool) {
            return Some(());
        }
        let row = crate::json::parse(text).ok()?;
        if row.get("schema_version").is_some() || row.get("row_version").is_some() {
            return None;
        }
        let epoch = || Some(Timestamp::parse_micros(row.get_str("timestamp")?)? / 1_000_000);
        let fresh = || (epoch()? >= self.since).then_some(());
        if tool == ToolKind::steered() {
            if codex::carries(&row, "AE_CODEX_LAUNCH_ID=") {
                let mine = codex::carries(&row, &format!("AE_CODEX_LAUNCH_ID={launch}"));
                if self.ignore_marker(epoch()) {
                    return Some(());
                }
                self.header = if mine { Header::Mine } else { Header::Foreign };
                (self.state, self.end) = ("", None);
            }
            if prefix {
                return Some(());
            }
            match codex::boundary_of(&row).ok()? {
                Some(Started {
                    root: true,
                    turn_id,
                }) => {
                    self.turn = turn_id;
                    self.row = kind(&row)?;
                    (self.state, self.end) = (fresh().map_or("", |()| "running"), None);
                }
                Some(Ended { turn_id })
                    if self.state == "running"
                        && turn_id.as_deref().is_none_or(|t| t == self.turn) =>
                {
                    self.state = "ended";
                    self.row = kind(&row)?;
                    self.end = Some(error_class(&row));
                }
                // More than a window grew since the last reading, so the start of this turn
                // was never read. An end that names its own turn as the root still counts.
                Some(Ended {
                    turn_id: Some(turn),
                }) if self.state.is_empty() && is_root(&row, &turn) && fresh().is_some() => {
                    self.turn = turn;
                    self.end = Some(error_class(&row));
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
            self.local_last = role == "user"
                && (content.starts_with("<bash-")
                    || super::claude::is_plumbing(&row, content, false));
            if role == "user" {
                if content.starts_with("[Request interrupted") {
                    self.state = fresh().map_or("", |()| "ended");
                    self.row = "interrupt";
                    self.mark(&row, true);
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
            self.mark(&row, role == "user");
        }
        Some(())
    }

    /// The time of a Claude row that decides, and of a user row the turn that it names.
    fn mark(&mut self, row: &V, user: bool) {
        if user {
            row.get_str("promptId")
                .unwrap_or_default()
                .clone_into(&mut self.turn);
        }
        let micros = row.get_str("timestamp").and_then(Timestamp::parse_micros);
        self.row_at = micros
            .and_then(|at| u64::try_from(at / 1000).ok())
            .unwrap_or_default();
    }
}

/// The last turn of the seat's file, as the last reading found it.
pub(crate) fn fact(carry: &Carry, slot: &str) -> Option<crate::hookstate::FileFact> {
    let seen = carry.get(slot)?;
    fact_of(seen.pair?.0, seen)
}

/// The same, read now for the start `start`, so that a new watchdog has it in its first cycle.
pub(crate) fn fact_now(
    carry: &mut Carry,
    dir: &Path,
    meta: &Meta,
    entry: &Seat,
    tool: ToolKind,
    start: &str,
) -> Option<crate::hookstate::FileFact> {
    let seen = carry.entry(entry.slot.clone()).or_default();
    // A binding that failed waits for the retry of `observe`.
    if !seen.renew(entry, start) && seen.path.as_os_str().is_empty() {
        return None;
    }
    let word = seen.read(dir, meta, entry, tool).unwrap_or(seen.why);
    fact_of(word, seen)
}

fn fact_of(word: Word, seen: &Seen) -> Option<crate::hookstate::FileFact> {
    use crate::hookstate::{FileFact, Turn};
    let (turn, class) = match (word, seen.end) {
        ("running", _) => (Turn::Running, Class::None),
        ("failed", _) => (Turn::Failed, Class::None),
        ("ended", None) | ("ended" | "no start", Some(Class::None)) => (Turn::Ended, Class::None),
        ("ended" | "no start", Some(class)) => (Turn::Failed, class),
        _ => return None,
    };
    Some(FileFact {
        turn,
        prompt: seen.turn.clone(),
        row_at: seen.row_at,
        grown_at: crate::hookfile::millis(seen.stamp.as_ref()?.modified().ok()?)?,
        class,
    })
}

/// The name of a Codex boundary row, as the counts book it.
fn kind(row: &V) -> Option<&'static str> {
    match row.get("payload")?.get_str("type")? {
        "task_started" => Some("task_started"),
        "turn_started" => Some("turn_started"),
        "turn_complete" => Some("turn_complete"),
        "task_complete" => Some("task_complete"),
        "turn_aborted" => Some("turn_aborted"),
        _ => None,
    }
}

/// Whether the end row `row` names `turn` as its own root, as the end of a turn without a
/// parent does.
fn is_root(row: &V, turn: &str) -> bool {
    let payload = row.get("payload");
    payload.and_then(|payload| payload.get_str("root_turn_id")) == Some(turn)
}

/// The class of the error that ended a Codex turn, or none. Only the code of the error and the
/// status of its HTTP answer are read, never its message.
fn error_class(row: &V) -> Class {
    let error = row.get("payload").and_then(|payload| payload.get("error"));
    let Some(error) = error.filter(|error| **error != V::Null) else {
        return Class::None;
    };
    match error.get("codex_error_info") {
        Some(V::Str(code)) if code == "usage_limit_exceeded" => Class::Limit,
        Some(V::Str(code)) if code == "unauthorized" => Class::Login,
        // A code with details is one object: `{"<code>":{"http_status_code":401}}`.
        Some(V::Obj(codes))
            if codes
                .iter()
                .any(|(_, detail)| detail.get("http_status_code") == Some(&V::Num(401))) =>
        {
            Class::Login
        }
        _ => Class::Api,
    }
}

/// Whether the conversation that `entry` records ends inside a turn that began at or after
/// `since`, by the watchdog's own reading, without the process that a crash took. A local
/// command after the last proof of the turn takes the proof away.
pub(crate) fn ends_mid_turn(
    (dir, meta, home): (&Path, &Meta, Option<&Path>),
    entry: &Seat,
    tool: ToolKind,
    since: i64,
) -> bool {
    let super::BoardSpec::Stream(stream) = tool.adapter().board else {
        return false;
    };
    let mut seen = Seen {
        since,
        ..Seen::default()
    };
    let Ok((path, _)) = super::locate_seat(stream, tool, entry, home, &mut seen.rollouts) else {
        return false;
    };
    seen.path = path;
    // A long Codex rollout takes two readings: its head names the launch, its tail the turn.
    let mut word = seen.read(dir, meta, entry, tool);
    if word == Some("prefix") {
        word = seen.read(dir, meta, entry, tool);
    }
    word == Some("running") && !seen.local_last
}

fn records(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|b| *b == b'\n')
}

fn record_text(bytes: &[u8]) -> Option<&str> {
    if bytes.len() > super::LINE_CAP {
        return None;
    }
    std::str::from_utf8(bytes).ok()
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
        if !matches!(client.as_str(), "codex" | "claude" | "grok") {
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
        ("failed", "idle") if client == "grok" => return add(totals, "agree"),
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
/// Read each frame's file, and with `measure` count how it agrees with the screen.
pub(crate) fn observe(
    dir: &Path,
    prior: &mut Carry,
    frames: Vec<Frame>,
    raw: &[u8],
    measure: bool,
    local: Option<&Path>,
) -> Option<()> {
    let meta = Meta::parse(std::str::from_utf8(raw).ok()?);
    let mut next = Carry::new();
    let mut book = None;
    for (slot, start, tool, screen) in frames {
        let Some(entry) = meta.roster().iter().find(|e| e.slot == slot) else {
            continue;
        };
        let mut seen = prior.remove(&slot).unwrap_or_default();
        let start = start.unwrap_or_default();
        let file = if tool.titles_its_turn() {
            if seen.start != start {
                seen.start = start;
                seen.pair = None;
            }
            grok::read(dir, local, &meta, entry, &mut seen).unwrap_or("binding")
        } else {
            seen.renew(entry, &start);
            seen.read(dir, &meta, entry, tool).unwrap_or(seen.why)
        };
        let pair = (file, screen);
        if Some(pair) != seen.pair {
            seen.pair = Some(pair);
            seen.counted = false;
        } else if measure && !seen.counted {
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
    let mut seen = Seen::default();
    for raw in records(bytes) {
        if let Some(row) = record_text(raw.strip_suffix(b"\n").unwrap_or(raw)) {
            let _ = seen.consume(row, tool, "launch", "dummy", false);
        }
    }
}

#[cfg(test)]
#[path = "filestate_spec.rs"]
mod spec;

#[cfg(test)]
mod tests {
    use super::{super::LINE_CAP, Header, Meta, Seen, ToolKind, Word};
    const FIRST: &[u8] = b"{\"type\":\"session_meta\",\"payload\":{\"id\":\"sid\"}}\n";
    const MINE: &[u8] = br#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"text":"AE_CODEX_LAUNCH_ID=token"}]}}
"#;
    fn check(tag: &str, data: &[u8], expected: Word) -> Seen {
        let dir = std::env::temp_dir().join(format!("ae-filestate-{tag}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("session");
        std::fs::write(&path, data).unwrap();
        let meta = Meta::parse("seat.main=lead\nharness_session.main=sid\nlaunch_id.main=token\n");
        let read = |s: &mut Seen| s.read(&dir, &meta, &meta.roster()[0], ToolKind::steered());
        let mut seen = Seen {
            path,
            ..Seen::default()
        };
        assert_eq!(read(&mut seen), Some(expected));
        seen.cached = "cache hit";
        assert_eq!(read(&mut seen), Some("cache hit"));
        std::fs::remove_file(&seen.path).unwrap();
        std::fs::remove_dir(dir).unwrap();
        seen
    }

    #[test]
    fn bad_bytes_consume_one_row_and_cache_the_result() {
        let data = [FIRST, MINE, b"\xff\n{}\n"].concat();
        let seen = check("bad", &data, "unreadable row");
        assert_eq!(seen.offset, data.len() as u64);
    }
    #[test]
    fn a_long_prefix_row_preserves_the_marker() {
        let data = [FIRST, MINE, &vec![b'x'; LINE_CAP + 1], b"\n{}\n"].concat();
        let seen = check("long", &data, "no start");
        assert!(matches!(seen.header, Header::Mine));
    }
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a fixture reads the meta it wrote"
    )]
    fn launched169_the_rollout_is_still_read_after_the_drift_check() {
        // The time inside this conversation id names its day folder, 2027-01-01.
        const ID: &str = "01a2ce8b-d400-7000-8000-000000000169";
        let dir = std::env::temp_dir().join(format!("ae-cx-launched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let day = dir.join("sessions/2027/01/01");
        std::fs::create_dir_all(&day).unwrap();
        let event = |body: &str| {
            format!(
                r#"{{"timestamp":"2027-01-01T00:00:01.000Z","type":"event_msg","payload":{{{body}}}}}"#
            )
        };
        let rows = [
            format!(r#"{{"type":"session_meta","payload":{{"id":"{ID}"}}}}"#),
            String::from_utf8_lossy(MINE).trim_end().to_owned(),
            event(
                r#""type":"task_started","turn_id":"a","turn_attribution":{"turn_id":"a","root_turn_id":"a","parent_turn_id":null}"#,
            ),
            event(r#""type":"task_complete","turn_id":"a""#),
        ];
        let rollout = day.join(format!("rollout-2027-01-01T00-00-00-{ID}.jsonl"));
        std::fs::write(rollout, rows.join("\n") + "\n").unwrap();
        // The start of a seat whose profile pins no model.
        let meta = format!(
            "schema=2\nseat.main=lead\nagent_bin.main=codex\nlaunch_id.main=token\n\
             harness_session.main={ID}\nconfig_home.main={}\nlaunch_time.main=1798761600\n\
             launched.main=main:token:7\nlaunched_model.main=-\nlaunched_effort.main=-\n",
            dir.display()
        );
        std::fs::write(dir.join("meta"), meta).unwrap();
        let screen = include_str!("../../../tests/fixtures/harness-state/codex-idle-112x40.txt");
        let pins = crate::model_drift::Pins::default();
        let tool = ToolKind::steered();
        crate::model_drift::observe(&dir, ("main", "lead"), tool, screen, "token", &pins).unwrap();
        let text = std::fs::read_to_string(dir.join("meta")).unwrap();
        assert!(text.contains("observed_model.main=gpt-6-astra\n"), "{text}");
        let meta = Meta::parse(&text);
        let mut seen = Seen {
            start: "main:token:7".to_owned(),
            ..Seen::default()
        };
        let word = seen.read(&dir, &meta, &meta.roster()[0], tool);
        assert_eq!(word, Some("ended"), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_prefix_cut_keeps_a_clean_miss() {
        let data = [FIRST, &vec![b'x'; 4 * LINE_CAP]].concat();
        let seen = check("cut", &data, "launch");
        assert!(matches!(seen.header, Header::Missing));
    }
}
