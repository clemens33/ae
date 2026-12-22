//! The bridge's persisted state: every file's strict format and its durable
//! write. Each reader accepts only the exact text its renderer writes, so a
//! hand edit, a torn write or a plant is damage, never a guess.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use super::super::outbound::{RowOccurrence, RowSettlement};
use crate::json::{self, Value};
use crate::store::{self, SourceRead};
use crate::teams::LIST_TOPS;

/// The most bytes a single state file may hold before it is damage.
pub(super) const FILE_CAP: u64 = 64 * 1024 * 1024;

/// A state file that exists and is not what its writer writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Damage;

/// Read one state file: `Ok(None)` when absent, `Err` when it is irregular,
/// unreadable, oversized or not UTF-8.
pub(super) fn read_text(path: &Path) -> Result<Option<String>, Damage> {
    match store::read_capped(path, FILE_CAP) {
        Ok(SourceRead::Absent) => Ok(None),
        Ok(SourceRead::Ready(bytes)) => String::from_utf8(bytes).map(Some).map_err(|_| Damage),
        Ok(SourceRead::Invalid(_) | SourceRead::Unreadable(_)) | Err(_) => Err(Damage),
    }
}

/// Read and strictly parse one state file.
pub(super) fn read_with<T>(path: &Path, parse: fn(&str) -> Option<T>) -> Result<Option<T>, Damage> {
    match read_text(path)? {
        None => Ok(None),
        Some(text) => parse(&text).map(Some).ok_or(Damage),
    }
}

/// Whether anything at all is at `path`, a link or a directory included.
pub(super) fn occupied(path: &Path) -> bool {
    !matches!(store::node_meta(path), Err(why) if why.kind() == io::ErrorKind::NotFound)
}

/// Whether `path` is a real directory (never a link to one).
pub(super) fn is_dir(path: &Path) -> bool {
    store::node_meta(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// Whether `path` is absent or a real directory: a link, a file or a node
/// whose status cannot be read refuses.
pub(super) fn absent_or_dir(path: &Path) -> bool {
    match store::node_meta(path) {
        Ok(meta) => meta.file_type().is_dir(),
        Err(why) => why.kind() == io::ErrorKind::NotFound,
    }
}

/// Create `path` as one private directory, never through a node already
/// there: a link at `path` fails the create.
pub(super) fn make_one_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(path)
}

/// Create `path` as a private directory, parents included.
pub(super) fn make_dir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

/// Write `text` durably: temp file, fsync, rename, fsync the directory.
pub(super) fn write(path: &Path, text: &str) -> io::Result<()> {
    crate::telegram::durable_write(path, text)
}

/// Publish `text` at `path` whole and exclusively, durably: a synced temp
/// file is hard-linked to its name, so an existing node at `path`, a link
/// included, refuses the publication and is never replaced, and a crash
/// leaves no partial file there.
pub(super) fn create_new(path: &Path, text: &str) -> io::Result<()> {
    store::publish_private_with(path, text.as_bytes(), |temp, to| {
        fs::hard_link(temp, to)?;
        fs::remove_file(temp)
    })?;
    match path.parent() {
        Some(dir) => sync_dir(dir),
        None => Ok(()),
    }
}

/// fsync a directory after a rename or a removal inside it.
pub(super) fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::OpenOptions::new()
        .read(true)
        .open(dir)
        .and_then(|handle| handle.sync_all())
}

/// Append one line to a write-only private log (`0600`), never read back.
pub(super) fn append_log(path: &Path, line: &str) -> io::Result<()> {
    crate::telegram::append_private(path, line)
}

/// The most bytes the stale log and its one archive each hold.
pub(super) const STALE_CAP: u64 = 64 * 1024;

/// Append one line to a private log that stays within `cap` bytes, with one
/// archive beside it. A regular log or archive already over the cap is
/// removed first, never kept. A line longer than the cap is not written. A
/// line that would overflow the log moves the log to `<name>.1`, replacing
/// the archive. A link or any other node wearing either name is never
/// followed, moved or counted as a log: an append that would need it is
/// refused.
pub(super) fn append_capped(path: &Path, line: &str, cap: u64) -> io::Result<()> {
    let mut archive = path.as_os_str().to_owned();
    archive.push(".1");
    let archive = PathBuf::from(archive);
    let archived = log_size(&archive)?;
    if archived.is_some_and(|bytes| bytes > cap) {
        fs::remove_file(&archive)?;
    }
    let Some(mut held) = log_size(path)? else {
        return Err(not_a_log());
    };
    if held > cap {
        fs::remove_file(path)?;
        held = 0;
    }
    let len = u64::try_from(line.len()).unwrap_or(u64::MAX);
    if len > cap {
        return Ok(());
    }
    if held.saturating_add(len) > cap {
        if archived.is_none() {
            return Err(not_a_log());
        }
        fs::rename(path, &archive)?;
    }
    append_log(path, line)
}

/// The bytes of the regular log at `path`: 0 when nothing is there, none
/// when another node wears the name.
fn log_size(path: &Path) -> io::Result<Option<u64>> {
    match store::node_meta(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(Some(meta.len())),
        Ok(_) => Ok(None),
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(Some(0)),
        Err(why) => Err(why),
    }
}

fn not_a_log() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "the log is not a regular file")
}

// ─── canonical JSON ──────────────────────────────────────────────────────

fn one_object<T>(text: &str, from: fn(&Value) -> Option<T>, to: fn(&T) -> Value) -> Option<T> {
    let body = text.strip_suffix('\n')?;
    let value = from(&json::parse(body).ok()?)?;
    (to(&value).render() == body).then_some(value)
}

fn object_text(value: &Value) -> String {
    let mut text = value.render();
    text.push('\n');
    text
}

fn lines<T>(text: &str, from: fn(&Value) -> Option<T>, to: fn(&T) -> Value) -> Option<Vec<T>> {
    if !text.is_empty() && !text.ends_with('\n') {
        return None;
    }
    text.split_terminator('\n')
        .map(|line| {
            let value = from(&json::parse(line).ok()?)?;
            (to(&value).render() == line).then_some(value)
        })
        .collect()
}

fn lines_text<T>(rows: &[T], to: fn(&T) -> Value) -> String {
    rows.iter().map(|row| object_text(&to(row))).collect()
}

fn num(value: &Value, key: &str) -> Option<i64> {
    match value.get(key)? {
        Value::Num(n) => Some(*n),
        _ => None,
    }
}

fn count(value: &Value, key: &str) -> Option<u64> {
    u64::try_from(num(value, key)?).ok()
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get_str(key).map(ToOwned::to_owned)
}

fn flag(value: &Value, key: &str) -> Option<bool> {
    match value.get(key)? {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

/// A required field that is missing or of another type.
struct Missing;

/// A required field that is a string or `null`.
fn opt_text(value: &Value, key: &str) -> Result<Option<String>, Missing> {
    match value.get(key) {
        Some(Value::Null) => Ok(None),
        Some(Value::Str(s)) => Ok(Some(s.clone())),
        _ => Err(Missing),
    }
}

/// A required field that is a number or `null`.
fn opt_num(value: &Value, key: &str) -> Result<Option<i64>, Missing> {
    match value.get(key) {
        Some(Value::Null) => Ok(None),
        Some(Value::Num(n)) => Ok(Some(*n)),
        _ => Err(Missing),
    }
}

fn texts(value: &Value, key: &str) -> Option<Vec<String>> {
    match value.get(key)? {
        Value::Arr(items) => items
            .iter()
            .map(|v| v.as_str().map(ToOwned::to_owned))
            .collect(),
        _ => None,
    }
}

fn str_arr(items: &[String]) -> Value {
    Value::Arr(items.iter().map(|s| Value::str(s.as_str())).collect())
}

fn num_u(n: u64) -> Value {
    Value::Num(i64::try_from(n).unwrap_or(i64::MAX))
}

fn opt_str(item: Option<&str>) -> Value {
    item.map_or(Value::Null, Value::str)
}

// ─── binding ─────────────────────────────────────────────────────────────

/// The binding file: exactly the 64-hex digest and a newline.
#[doc(hidden)]
#[must_use]
pub fn parse_binding(text: &str) -> Option<String> {
    let digest = text.strip_suffix('\n')?;
    is_digest(digest).then(|| digest.to_owned())
}

/// A SHA-256 digest in lowercase hex.
fn is_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The binding file's text.
#[doc(hidden)]
#[must_use]
pub fn render_binding(digest: &str) -> String {
    format!("{digest}\n")
}

// ─── current_target ──────────────────────────────────────────────────────

/// The Teams `/use` selection: exactly one rendered sticky line, else corrupt.
#[doc(hidden)]
#[must_use]
pub fn parse_selection(text: &str) -> Option<(String, String)> {
    match crate::telegram::routing::parse_sticky(text) {
        crate::telegram::routing::Sticky::Set { session, agent }
            if crate::telegram::routing::render_sticky(&session, &agent) == text =>
        {
            Some((session, agent))
        }
        _ => None,
    }
}

// ─── seen ────────────────────────────────────────────────────────────────

/// One disposed Teams id and its created instant (microseconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenRow {
    pub id: String,
    pub created: i64,
}

fn seen_from(value: &Value) -> Option<SeenRow> {
    Some(SeenRow {
        id: text(value, "id").filter(|id| !id.is_empty())?,
        created: num(value, "created")?,
    })
}

fn seen_to(row: &SeenRow) -> Value {
    Value::obj([
        ("id", Value::str(row.id.as_str())),
        ("created", Value::Num(row.created)),
    ])
}

/// The seen set, one row per line, no id twice.
#[doc(hidden)]
#[must_use]
pub fn parse_seen(text: &str) -> Option<Vec<SeenRow>> {
    let rows = lines(text, seen_from, seen_to)?;
    unique(rows.iter().map(|row| row.id.as_str())).then_some(rows)
}

/// The seen set's text.
#[doc(hidden)]
#[must_use]
pub fn render_seen(rows: &[SeenRow]) -> String {
    lines_text(rows, seen_to)
}

fn unique<'a>(ids: impl Iterator<Item = &'a str>) -> bool {
    let mut set = std::collections::BTreeSet::new();
    ids.into_iter().all(|id| set.insert(id))
}

// ─── sent-ids ────────────────────────────────────────────────────────────

/// One created post id and the nonce it was created under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentRow {
    pub id: String,
    pub nonce: String,
}

fn sent_from(value: &Value) -> Option<SentRow> {
    Some(SentRow {
        id: text(value, "id").filter(|id| !id.is_empty())?,
        nonce: text(value, "nonce").filter(|n| valid_nonce(n))?,
    })
}

fn sent_to(row: &SentRow) -> Value {
    Value::obj([
        ("id", Value::str(row.id.as_str())),
        ("nonce", Value::str(row.nonce.as_str())),
    ])
}

/// The provenance store's created ids, no id twice.
#[doc(hidden)]
#[must_use]
pub fn parse_sent_ids(text: &str) -> Option<Vec<SentRow>> {
    let rows = lines(text, sent_from, sent_to)?;
    unique(rows.iter().map(|row| row.id.as_str())).then_some(rows)
}

/// The sent-ids text.
#[doc(hidden)]
#[must_use]
pub fn render_sent_ids(rows: &[SentRow]) -> String {
    lines_text(rows, sent_to)
}

// ─── held ────────────────────────────────────────────────────────────────

fn held_from(value: &Value) -> Option<String> {
    text(value, "id").filter(|id| !id.is_empty())
}

#[allow(
    clippy::ptr_arg,
    reason = "the row writer of `lines` and `lines_text` takes the row type by reference"
)]
fn held_to(id: &String) -> Value {
    Value::obj([("id", Value::str(id.as_str()))])
}

/// The roots the last scan held, for status only.
#[doc(hidden)]
#[must_use]
pub fn parse_held(text: &str) -> Option<Vec<String>> {
    let ids = lines(text, held_from, held_to)?;
    unique(ids.iter().map(String::as_str)).then_some(ids)
}

/// The held text.
#[doc(hidden)]
#[must_use]
pub fn render_held(ids: &[String]) -> String {
    lines_text(ids, held_to)
}

// ─── nonce ───────────────────────────────────────────────────────────────

const B32: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

fn base32(mut value: u64) -> String {
    let mut digits = Vec::new();
    loop {
        digits.push(B32[usize::try_from(value % 32).unwrap_or(0)]);
        value /= 32;
        if value == 0 {
            break;
        }
    }
    digits.reverse();
    String::from_utf8(digits).unwrap_or_default()
}

fn is_b32(byte: u8) -> bool {
    matches!(byte, b'a'..=b'z' | b'2'..=b'7')
}

/// `<8 base32 epoch>-<base32 seq>`, the seq without a leading zero digit.
#[must_use]
pub(super) fn valid_nonce(nonce: &str) -> bool {
    nonce.split_once('-').is_some_and(|(epoch, seq)| {
        epoch.len() == 8
            && epoch.bytes().all(is_b32)
            && !seq.is_empty()
            && seq.len() <= 13
            && seq.bytes().all(is_b32)
            && (seq == "a" || !seq.starts_with('a'))
    })
}

/// The nonce counter of one provenance store, with the seqs not yet closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NonceState {
    pub epoch: String,
    /// The last seq burned.
    pub seq: u64,
    /// A seq burned whose intent may not exist yet: always the last one.
    pub reserved: Option<u64>,
    /// Seqs whose intent exists and is not closed, ascending.
    pub open: Vec<u64>,
    /// Seqs burned without an intent, ascending. Every other seq up to `seq`
    /// has an intent record, resolved or not.
    pub gaps: Vec<u64>,
}

impl NonceState {
    /// A fresh counter under a random epoch.
    pub(super) fn fresh() -> Self {
        use std::hash::{BuildHasher as _, RandomState};
        let draw = RandomState::new().hash_one(std::process::id());
        let mut epoch = base32(draw & 0xff_ffff_ffff);
        while epoch.len() < 8 {
            epoch.insert(0, 'a');
        }
        Self {
            epoch,
            seq: 0,
            reserved: None,
            open: Vec::new(),
            gaps: Vec::new(),
        }
    }

    /// Burn and reserve the next seq, or `None` when the counter is
    /// exhausted or a reservation is still pending: a seq is stored as a
    /// JSON integer, so it never passes `i64::MAX`.
    pub(super) fn next(&mut self) -> Option<u64> {
        if self.reserved.is_some() {
            return None;
        }
        let seq = self
            .seq
            .checked_add(1)
            .filter(|seq| i64::try_from(*seq).is_ok())?;
        self.seq = seq;
        self.reserved = Some(seq);
        Some(seq)
    }

    /// The reserved seq's intent exists: the seq is open.
    pub(super) fn prepared(&mut self) {
        if let Some(seq) = self.reserved.take() {
            self.open.push(seq);
        }
    }

    /// The reserved seq has no intent and never will: it is a gap.
    pub(super) fn abandoned(&mut self) {
        if let Some(seq) = self.reserved.take() {
            self.gaps.push(seq);
        }
    }

    /// Every seq that must have an intent record, ascending.
    pub(super) fn expected(&self) -> impl Iterator<Item = u64> + '_ {
        (1..=self.seq)
            .filter(|seq| Some(*seq) != self.reserved && self.gaps.binary_search(seq).is_err())
    }

    /// The nonce text of `seq`.
    pub(super) fn nonce(&self, seq: u64) -> String {
        format!("{}-{}", self.epoch, base32(seq))
    }
}

/// A list of seqs: ascending, distinct, each in `1..=seq`.
fn seqs(value: &Value, key: &str, seq: u64) -> Option<Vec<u64>> {
    let Value::Arr(items) = value.get(key)? else {
        return None;
    };
    let list = items
        .iter()
        .map(|v| match v {
            Value::Num(n) => u64::try_from(*n).ok(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let ascending = list.windows(2).all(|w| w[0] < w[1]);
    let bounded = list.iter().all(|n| (1..=seq).contains(n));
    (ascending && bounded).then_some(list)
}

fn nonce_from(value: &Value) -> Option<NonceState> {
    let epoch = text(value, "epoch").filter(|e| e.len() == 8 && e.bytes().all(is_b32))?;
    let seq = count(value, "seq")?;
    let reserved = match value.get("reserved")? {
        Value::Null => None,
        Value::Num(n) => Some(u64::try_from(*n).ok().filter(|n| *n == seq && seq > 0)?),
        _ => return None,
    };
    let open = seqs(value, "open", seq)?;
    let gaps = seqs(value, "gaps", seq)?;
    let disjoint = open.iter().all(|n| gaps.binary_search(n).is_err())
        && reserved.is_none_or(|r| !open.contains(&r) && !gaps.contains(&r));
    disjoint.then_some(NonceState {
        epoch,
        seq,
        reserved,
        open,
        gaps,
    })
}

fn nonce_to(state: &NonceState) -> Value {
    let list = |seqs: &[u64]| Value::Arr(seqs.iter().map(|n| num_u(*n)).collect());
    Value::obj([
        ("epoch", Value::str(state.epoch.as_str())),
        ("seq", num_u(state.seq)),
        ("reserved", state.reserved.map_or(Value::Null, num_u)),
        ("open", list(&state.open)),
        ("gaps", list(&state.gaps)),
    ])
}

/// The nonce counter file.
#[doc(hidden)]
#[must_use]
pub fn parse_nonce(text: &str) -> Option<NonceState> {
    one_object(text, nonce_from, nonce_to)
}

/// The nonce counter text.
#[doc(hidden)]
#[must_use]
pub fn render_nonce(state: &NonceState) -> String {
    object_text(&nonce_to(state))
}

// ─── posts and owners ────────────────────────────────────────────────────

/// A Teams root ae owes or owed: its text, the nonces it was sent under, and
/// how many times the gateway refused it as an invalid argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Post {
    None,
    Owed {
        text: String,
        nonces: Vec<String>,
        invalid: u64,
    },
    Done,
    Skipped,
}

fn post_from(value: &Value) -> Option<Post> {
    match value.get_str("state")? {
        "none" => Some(Post::None),
        "done" => Some(Post::Done),
        "skipped" => Some(Post::Skipped),
        "owed" => Some(Post::Owed {
            text: text(value, "text")?,
            nonces: texts(value, "nonces").filter(|n| n.iter().all(|n| valid_nonce(n)))?,
            invalid: count(value, "invalid")?,
        }),
        _ => None,
    }
}

fn post_to(post: &Post) -> Value {
    match post {
        Post::None => Value::obj([("state", Value::str("none"))]),
        Post::Done => Value::obj([("state", Value::str("done"))]),
        Post::Skipped => Value::obj([("state", Value::str("skipped"))]),
        Post::Owed {
            text,
            nonces,
            invalid,
        } => Value::obj([
            ("state", Value::str("owed")),
            ("text", Value::str(text.as_str())),
            ("nonces", str_arr(nonces)),
            ("invalid", num_u(*invalid)),
        ]),
    }
}

/// Whose settlement an intent carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    Ledger(String),
    Episode(String),
    /// One log line of a running session's chat, mirrored as one post. `done`
    /// holds once some nonce of the owner was settled.
    Row {
        row: RowSettlement,
        done: bool,
    },
    /// One DECIDE opening of the orchestrator's board, posted once.
    Decide {
        key: String,
        generation: u64,
        done: bool,
    },
}

impl Owner {
    /// Whether the owner was settled through some nonce: any other nonce of it
    /// that stays unresolved holds nothing.
    #[must_use]
    pub fn is_done(&self) -> bool {
        matches!(
            self,
            Self::Row { done: true, .. } | Self::Decide { done: true, .. }
        )
    }

    /// The same owner, marked settled.
    #[must_use]
    pub fn settled(&self) -> Self {
        match self {
            Self::Row { row, .. } => Self::Row {
                row: row.clone(),
                done: true,
            },
            Self::Decide {
                key, generation, ..
            } => Self::Decide {
                key: key.clone(),
                generation: *generation,
                done: true,
            },
            other => other.clone(),
        }
    }

    /// Whether both name the same post, settled or not.
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        self.settled() == other.settled()
    }
}

// ─── intents ─────────────────────────────────────────────────────────────

/// Where one send intent stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentState {
    Prepared,
    Dispatched,
    Sent,
    NotSent,
}

/// The clean complete windows an owner's `--not-sent` needs.
pub const CLEAN_NEEDED: u8 = 2;

/// The clean-scan evidence of one dispatched intent: how many consecutive
/// complete windows found no candidate for its nonce, and the first scan
/// number whose window may still count. A window counts once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clean {
    pub count: u8,
    pub next: u64,
}

/// One send intent of the provenance store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub nonce: String,
    /// The SHA-256 of the exact content sent, in lowercase hex.
    pub hash: String,
    pub state: IntentState,
    pub owner: Owner,
    pub at: i64,
    /// `None` for an intent written before the count existed.
    pub clean: Option<Clean>,
}

fn intent_from(value: &Value) -> Option<Intent> {
    let state = match value.get_str("state")? {
        "prepared" => IntentState::Prepared,
        "dispatched" => IntentState::Dispatched,
        "sent" => IntentState::Sent,
        "not-sent" => IntentState::NotSent,
        _ => return None,
    };
    let key = text(value, "owner").filter(|k| !k.is_empty())?;
    let owner = match value.get_str("kind")? {
        "ledger" => Owner::Ledger(key),
        "episode" => Owner::Episode(key),
        "row" => Owner::Row {
            row: row_from(value, key)?,
            done: flag(value, "done")?,
        },
        "decide" => Owner::Decide {
            key: Some(key).filter(|key| super::super::decide::is_key(key))?,
            generation: count(value, "gen").filter(|generation| *generation >= 1)?,
            done: flag(value, "done")?,
        },
        _ => return None,
    };
    // A prepared intent is written before any sibling can settle: never done.
    if state == IntentState::Prepared && owner.is_done() {
        return None;
    }
    // Both evidence fields or neither: a legacy intent has none.
    let clean = match (value.get("clean"), value.get("next")) {
        (None, None) => None,
        (Some(_), Some(_)) => Some(Clean {
            count: count(value, "clean")
                .and_then(|n| u8::try_from(n).ok())
                .filter(|n| *n <= CLEAN_NEEDED)?,
            next: count(value, "next")?,
        }),
        _ => return None,
    };
    Some(Intent {
        nonce: text(value, "nonce").filter(|n| valid_nonce(n))?,
        hash: text(value, "hash").filter(|h| is_digest(h))?,
        state,
        owner,
        at: num(value, "at")?,
        clean,
    })
}

fn intent_to(intent: &Intent) -> Value {
    let state = match intent.state {
        IntentState::Prepared => "prepared",
        IntentState::Dispatched => "dispatched",
        IntentState::Sent => "sent",
        IntentState::NotSent => "not-sent",
    };
    let (kind, key) = match &intent.owner {
        Owner::Ledger(id) => ("ledger", id.as_str()),
        Owner::Episode(key) => ("episode", key.as_str()),
        Owner::Row { row, .. } => ("row", row.line_hash.as_str()),
        Owner::Decide { key, .. } => ("decide", key.as_str()),
    };
    let mut fields = vec![
        ("nonce", Value::str(intent.nonce.as_str())),
        ("hash", Value::str(intent.hash.as_str())),
        ("state", Value::str(state)),
        ("kind", Value::str(kind)),
        ("owner", Value::str(key)),
        ("at", Value::Num(intent.at)),
    ];
    if let Some(clean) = intent.clean {
        fields.extend([
            ("clean", num_u(u64::from(clean.count))),
            ("next", num_u(clean.next)),
        ]);
    }
    match &intent.owner {
        Owner::Ledger(_) | Owner::Episode(_) => {}
        Owner::Row { row, done } => {
            let place = &row.occurrence;
            fields.extend([
                (
                    "dir",
                    Value::str(place.meta_dir.to_string_lossy().into_owned()),
                ),
                ("sid", Value::str(place.session_id.as_str())),
                ("gen", num_u(place.generation)),
                ("inode", num_u(place.inode)),
                ("start", num_u(place.start)),
                ("end", num_u(place.end)),
                ("done", Value::Bool(*done)),
            ]);
        }
        Owner::Decide {
            generation, done, ..
        } => fields.extend([("gen", num_u(*generation)), ("done", Value::Bool(*done))]),
    }
    Value::obj(fields)
}

/// Whether the target `digest` under the bridge state `root` ever held a row
/// or DECIDE intent, closed or open: the intent records are read through as
/// the worker's own load reads them, each under its own nonce. `Some(false)`
/// when the target has no store yet, `None` when a store that exists cannot
/// be read through.
pub(in crate::l3_services::teams) fn outbound_history(root: &Path, digest: &str) -> Option<bool> {
    let paths = Paths::new(root, digest);
    let manifest = match read_with(&paths.store_file("nonce"), parse_nonce) {
        Ok(Some(manifest)) => manifest,
        // A store that exists was bootstrapped with its manifest: a missing
        // one is damage, not a store without history.
        Ok(None) => {
            return if is_dir(&paths.store) {
                None
            } else {
                Some(false)
            };
        }
        Err(Damage) => return None,
    };
    let outbound = |seq: u64| match read_with(&paths.intent(&manifest.nonce(seq)), parse_intent) {
        Ok(Some(intent)) if intent.nonce == manifest.nonce(seq) => Some(matches!(
            intent.owner,
            Owner::Row { .. } | Owner::Decide { .. }
        )),
        _ => None,
    };
    for seq in manifest.expected() {
        if outbound(seq)? {
            return Some(true);
        }
    }
    // The reserved seq may or may not have its record.
    if let Some(seq) = manifest.reserved
        && let Some(intent) = read_with(&paths.intent(&manifest.nonce(seq)), parse_intent).ok()?
    {
        if intent.nonce != manifest.nonce(seq) {
            return None;
        }
        if matches!(intent.owner, Owner::Row { .. } | Owner::Decide { .. }) {
            return Some(true);
        }
    }
    Some(false)
}

/// Where the owner of one unresolved intent lives, content-free.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerPlace {
    /// A chat row of the session whose meta at `dir` carries `session_id`.
    Row { dir: PathBuf, session_id: String },
    /// A DECIDE opening of the session `session_id`.
    Decide { session_id: String },
    /// An inbound root's answer; a chat pin names its session.
    Ledger {
        chat: Option<(String, PathBuf, String)>,
    },
    /// A bridge notice: no session.
    Notice,
}

/// What the scans say so far about one unresolved intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A created id is durable; its settlement is pending.
    Proved,
    /// The open scan found one candidate.
    OpenOne,
    /// The open scan found more than one.
    OpenMany,
    /// The last complete window found none.
    Clean,
    /// A complete window found more than one.
    Duplicate,
    /// No complete window after the dispatch was counted yet.
    NotScanned,
}

/// One unresolved intent as `ae teams status` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedView {
    pub nonce: String,
    pub at: i64,
    pub owner: OwnerPlace,
    pub clean: u8,
    pub verdict: Verdict,
}

/// The open intents of a store, checked as an open checks them. Every
/// expected seq holds an intent that names its own nonce, a closed seq a
/// closed one, the reserved seq at most a prepared one. The created ids
/// agree: one row per sent intent, at most one per dispatched one (a crash
/// before its settlement), none for any other seq and none for a nonce the
/// store never prepared. A done owner needs a sibling with a created id.
pub(super) fn coherent_intents(
    paths: &Paths,
    manifest: &NonceState,
    sent: &[SentRow],
) -> Result<BTreeMap<u64, Intent>, Damage> {
    if !is_dir(&paths.store_file("intents")) {
        return Err(Damage);
    }
    let read = |seq: u64| -> Result<Option<Intent>, Damage> {
        let nonce = manifest.nonce(seq);
        match read_with(&paths.intent(&nonce), parse_intent)? {
            Some(intent) if intent.nonce != nonce => Err(Damage),
            read => Ok(read),
        }
    };
    let mut rows: BTreeMap<&str, usize> = BTreeMap::new();
    for row in sent {
        *rows.entry(row.nonce.as_str()).or_default() += 1;
    }
    let mut open = BTreeMap::new();
    // What proves a done owner: another record of it with a created id.
    let mut done: Vec<Owner> = Vec::new();
    let mut proofs: Vec<Owner> = Vec::new();
    for seq in manifest.expected() {
        let intent = read(seq)?.ok_or(Damage)?;
        let count = rows.remove(intent.nonce.as_str()).unwrap_or(0);
        if matches!(intent.owner, Owner::Row { .. } | Owner::Decide { .. }) {
            if intent.owner.is_done() {
                done.push(intent.owner.settled());
            } else if count == 1 {
                proofs.push(intent.owner.settled());
            }
        }
        let agrees = match intent.state {
            IntentState::Sent => count == 1,
            IntentState::Dispatched => count <= 1,
            IntentState::Prepared | IntentState::NotSent => count == 0,
        };
        if !agrees {
            return Err(Damage);
        }
        let closed = matches!(intent.state, IntentState::Sent | IntentState::NotSent);
        if manifest.open.binary_search(&seq).is_ok() {
            open.insert(seq, intent);
        } else if !closed {
            return Err(Damage);
        }
    }
    // The reserved seq's intent may or may not have been written.
    if let Some(seq) = manifest.reserved
        && let Some(intent) = read(seq)?
    {
        if intent.state != IntentState::Prepared {
            return Err(Damage);
        }
        open.insert(seq, intent);
    }
    // A done owner without a sibling that holds a created id would
    // suppress every settlement of its post without proof.
    if done.iter().any(|owner| !proofs.contains(owner)) || !rows.is_empty() {
        return Err(Damage);
    }
    Ok(open)
}

/// The unresolved intents of the store for `digest`, oldest seq first, and
/// the held root count; read only, every file strictly.
pub(in crate::l3_services::teams) fn unresolved_view(
    root: &Path,
    digest: &str,
) -> Result<(Vec<UnresolvedView>, usize), Damage> {
    let paths = Paths::new(root, digest);
    let manifest = read_with(&paths.store_file("nonce"), parse_nonce)?.ok_or(Damage)?;
    let sent = read_with(&paths.store_file("sent-ids"), parse_sent_ids)?.ok_or(Damage)?;
    let held = read_with(&paths.store_file("held"), parse_held)?.ok_or(Damage)?;
    let scan = read_with(&paths.file("scan"), parse_scan)?;
    // Without the scan file every clean count is void: the next open resets
    // it (see `Worker::open`), and status shows that already.
    let scanless = scan.is_none();
    let scan = scan.unwrap_or_default();
    let halt = read_with(&paths.file("halt"), parse_halt)?.unwrap_or_default();
    let mut views = Vec::new();
    for intent in coherent_intents(&paths, &manifest, &sent)?.into_values() {
        if intent.state != IntentState::Dispatched {
            continue;
        }
        let nonce = intent.nonce.clone();
        let owner = match &intent.owner {
            Owner::Row { row, .. } => OwnerPlace::Row {
                dir: row.occurrence.meta_dir.clone(),
                session_id: row.occurrence.session_id.clone(),
            },
            Owner::Decide { key, .. } => OwnerPlace::Decide {
                session_id: key.split(':').next().unwrap_or_default().to_owned(),
            },
            Owner::Ledger(id) => {
                let record = read_with(&paths.record(id), parse_record)?;
                // The file at the id's name may hold a colliding id's record,
                // never one copied from elsewhere; only the id's own names it.
                if record
                    .as_ref()
                    .is_some_and(|record| record_name(&record.id) != record_name(id))
                {
                    return Err(Damage);
                }
                let own = record.filter(|record| record.id == *id);
                let chat = match own.map(|record| record.pinned) {
                    Some(Pinned::Chat {
                        session,
                        dir,
                        session_id,
                        ..
                    }) => Some((session, PathBuf::from(dir), session_id)),
                    _ => None,
                };
                OwnerPlace::Ledger { chat }
            }
            Owner::Episode(_) => OwnerPlace::Notice,
        };
        let fresh: std::collections::BTreeSet<&str> = scan
            .candidates
            .iter()
            .filter(|(candidate, _)| *candidate == nonce)
            .flat_map(|(_, ids)| ids.iter())
            .filter(|id| !sent.iter().any(|row| row.id == **id))
            .map(String::as_str)
            .collect();
        let clean = intent
            .clean
            .filter(|_| !scanless)
            .map_or(0, |clean| clean.count);
        let verdict = if sent.iter().any(|row| row.nonce == nonce) {
            Verdict::Proved
        } else if fresh.len() == 1 {
            Verdict::OpenOne
        } else if fresh.len() > 1 {
            Verdict::OpenMany
        } else if clean >= 1 {
            Verdict::Clean
        } else if halt.told.iter().any(|key| *key == format!("dup:{nonce}")) {
            Verdict::Duplicate
        } else {
            Verdict::NotScanned
        };
        views.push(UnresolvedView {
            nonce,
            at: intent.at,
            owner,
            clean,
            verdict,
        });
    }
    Ok((views, held.len()))
}

/// The row an intent names: its line hash is the intent's owner key.
fn row_from(value: &Value, line_hash: String) -> Option<RowSettlement> {
    let start = count(value, "start")?;
    let occurrence = RowOccurrence {
        meta_dir: PathBuf::from(text(value, "dir").filter(|dir| dir.starts_with('/'))?),
        session_id: text(value, "sid").filter(|sid| !sid.is_empty())?,
        generation: count(value, "gen").filter(|generation| *generation >= 1)?,
        inode: count(value, "inode")?,
        start,
        end: count(value, "end").filter(|end| *end > start)?,
    };
    is_digest(&line_hash).then_some(RowSettlement {
        occurrence,
        line_hash,
    })
}

/// One intent file.
#[doc(hidden)]
#[must_use]
pub fn parse_intent(text: &str) -> Option<Intent> {
    one_object(text, intent_from, intent_to)
}

/// One intent file's text.
#[doc(hidden)]
#[must_use]
pub fn render_intent(intent: &Intent) -> String {
    object_text(&intent_to(intent))
}

// ─── ingress ledger ──────────────────────────────────────────────────────

/// What a pinned root does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pinned {
    /// An ask of one running session's shared chat, pinned to its incarnation.
    Chat {
        session: String,
        dir: String,
        session_id: String,
        pair: Vec<String>,
        seat: Option<String>,
        minted: String,
        mint: u64,
        /// The text routing handed the chat: the body without its selector.
        text: String,
    },
    /// A `/use` (`Some`) or `/use clear` (`None`) selection.
    Select(Option<(String, String)>),
    /// A route whose only effect is its answer.
    Reply,
    /// A body ae refuses to ask: it posts per episode, not per root.
    Nonplain,
}

/// Where a pinned root's effect stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Pending { transient: u64, hard: u64 },
    OwedNo { transient: u64, hard: u64 },
    Sent,
    Replayed,
    Uncertain,
    Refused,
    Nonplain,
    SelectionPending,
    Answered,
}

impl Effect {
    /// Whether nothing more is ever carried for this root.
    pub(super) const fn is_final(self) -> bool {
        !matches!(
            self,
            Self::Pending { .. } | Self::OwedNo { .. } | Self::SelectionPending
        )
    }
}

/// One ingress ledger record: one Teams root, pinned on first read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    pub created: i64,
    pub body: String,
    pub pinned: Pinned,
    pub effect: Effect,
    pub post: Post,
}

fn pinned_from(value: &Value) -> Option<Pinned> {
    match value.get_str("kind")? {
        "chat" => Some(Pinned::Chat {
            session: text(value, "session")?,
            dir: text(value, "dir")?,
            session_id: text(value, "session_id")?,
            pair: texts(value, "pair")?,
            seat: opt_text(value, "seat").ok()?,
            minted: text(value, "minted")?,
            mint: count(value, "mint").filter(|mint| *mint < MINT_TRIES)?,
            text: text(value, "text")?,
        }),
        "select" => match (
            opt_text(value, "session").ok()?,
            opt_text(value, "agent").ok()?,
        ) {
            (Some(session), Some(agent)) => Some(Pinned::Select(Some((session, agent)))),
            (None, None) => Some(Pinned::Select(None)),
            _ => None,
        },
        "reply" => Some(Pinned::Reply),
        "nonplain" => Some(Pinned::Nonplain),
        _ => None,
    }
}

fn pinned_to(pinned: &Pinned) -> Value {
    match pinned {
        Pinned::Chat {
            session,
            dir,
            session_id,
            pair,
            seat,
            minted,
            mint,
            text,
        } => Value::obj([
            ("kind", Value::str("chat")),
            ("session", Value::str(session.as_str())),
            ("dir", Value::str(dir.as_str())),
            ("session_id", Value::str(session_id.as_str())),
            ("pair", str_arr(pair)),
            ("seat", opt_str(seat.as_deref())),
            ("minted", Value::str(minted.as_str())),
            ("mint", num_u(*mint)),
            ("text", Value::str(text.as_str())),
        ]),
        Pinned::Select(selection) => Value::obj([
            ("kind", Value::str("select")),
            ("session", opt_str(selection.as_ref().map(|s| s.0.as_str()))),
            ("agent", opt_str(selection.as_ref().map(|s| s.1.as_str()))),
        ]),
        Pinned::Reply => Value::obj([("kind", Value::str("reply"))]),
        Pinned::Nonplain => Value::obj([("kind", Value::str("nonplain"))]),
    }
}

fn effect_from(value: &Value) -> Option<Effect> {
    Some(match value.get_str("state")? {
        "pending" => Effect::Pending {
            transient: count(value, "transient")?,
            hard: count(value, "hard")?,
        },
        "owed-no" => Effect::OwedNo {
            transient: count(value, "transient")?,
            hard: count(value, "hard")?,
        },
        "sent" => Effect::Sent,
        "replayed" => Effect::Replayed,
        "uncertain" => Effect::Uncertain,
        "refused" => Effect::Refused,
        "nonplain" => Effect::Nonplain,
        "selection-pending" => Effect::SelectionPending,
        "answered" => Effect::Answered,
        _ => return None,
    })
}

fn effect_to(effect: Effect) -> Value {
    let word = |w: &str| Value::obj([("state", Value::str(w))]);
    match effect {
        Effect::Pending { transient, hard } => Value::obj([
            ("state", Value::str("pending")),
            ("transient", num_u(transient)),
            ("hard", num_u(hard)),
        ]),
        Effect::OwedNo { transient, hard } => Value::obj([
            ("state", Value::str("owed-no")),
            ("transient", num_u(transient)),
            ("hard", num_u(hard)),
        ]),
        Effect::Sent => word("sent"),
        Effect::Replayed => word("replayed"),
        Effect::Uncertain => word("uncertain"),
        Effect::Refused => word("refused"),
        Effect::Nonplain => word("nonplain"),
        Effect::SelectionPending => word("selection-pending"),
        Effect::Answered => word("answered"),
    }
}

fn record_from(value: &Value) -> Option<Record> {
    let record = Record {
        id: text(value, "id").filter(|id| !id.is_empty())?,
        created: num(value, "created")?,
        body: text(value, "body")?,
        pinned: pinned_from(value.get("pinned")?)?,
        effect: effect_from(value.get("effect")?)?,
        post: post_from(value.get("post")?)?,
    };
    coherent(&record).then_some(record)
}

/// Whether a record is one its writer can leave: the effect belongs to the
/// route, the post to the effect, the counters stay inside their bounds and
/// a Chat record's request id is the one its root mints.
fn coherent(record: &Record) -> bool {
    let knobs = crate::telegram::inbound::Knobs::default();
    let below = |transient: u64, hard: u64| {
        transient < u64::from(knobs.retry_max) && hard < u64::from(knobs.hard_retry_max)
    };
    let posted = !matches!(record.post, Post::None);
    let invalid_ok = !matches!(record.post, Post::Owed { invalid, .. } if invalid >= 2);
    let fits = match (&record.pinned, record.effect) {
        (
            Pinned::Chat { .. },
            Effect::Pending { transient, hard } | Effect::OwedNo { transient, hard },
        ) => below(transient, hard) && !posted,
        (Pinned::Chat { .. }, Effect::Sent | Effect::Replayed)
        | (Pinned::Nonplain, Effect::Nonplain) => !posted,
        (Pinned::Chat { .. }, Effect::Uncertain | Effect::Refused)
        | (Pinned::Select(_), Effect::SelectionPending | Effect::Answered)
        | (Pinned::Reply, Effect::Answered) => posted,
        _ => false,
    };
    let minted = match &record.pinned {
        Pinned::Chat { minted, mint, .. } => *minted == mint_id(&record.id, record.created, *mint),
        _ => true,
    };
    fits && invalid_ok && minted
}

/// Collision indices a Chat mint tries before it gives up for this scan.
pub(super) const MINT_TRIES: u64 = 64;

/// The request id the `mint`-th collision index of a Teams root mints.
pub(super) fn mint_id(id: &str, created_micros: i64, mint: u64) -> String {
    origin(id, created_micros, mint).request_id()
}

/// The Origin a Teams root mints its request id from: its created second and
/// its collision-indexed hash.
pub(super) fn origin(id: &str, created_micros: i64, mint: u64) -> crate::telegram::inbound::Origin {
    let entropy = if mint == 0 {
        fnv64(id.as_bytes())
    } else {
        fnv64(format!("{id}#{mint}").as_bytes())
    };
    crate::telegram::inbound::Origin {
        update_id: i64::from_ne_bytes(entropy.to_ne_bytes()),
        date: created_micros.div_euclid(1_000_000),
        from_id: String::new(),
    }
}

fn record_to(record: &Record) -> Value {
    Value::obj([
        ("id", Value::str(record.id.as_str())),
        ("created", Value::Num(record.created)),
        ("body", Value::str(record.body.as_str())),
        ("pinned", pinned_to(&record.pinned)),
        ("effect", effect_to(record.effect)),
        ("post", post_to(&record.post)),
    ])
}

/// One ingress ledger record.
#[doc(hidden)]
#[must_use]
pub fn parse_record(text: &str) -> Option<Record> {
    one_object(text, record_from, record_to)
}

/// One ingress ledger record's text.
#[doc(hidden)]
#[must_use]
pub fn render_record(record: &Record) -> String {
    object_text(&record_to(record))
}

// ─── halt ────────────────────────────────────────────────────────────────

/// One durable halt: its kind, when it was set and when auth was last checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HaltRow {
    pub kind: String,
    pub at: i64,
    pub checked: i64,
}

/// One notice episode that owes or owed a Teams root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    pub key: String,
    pub open: bool,
    pub post: Post,
}

/// One failure streak: its class, its start and whether it was told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Streak {
    pub class: String,
    pub start: i64,
    pub told: bool,
}

/// The halt file: halts, the rate hold, streaks, told local episodes, the
/// episodes that owe a Teams root, the open outage and the last success.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HaltState {
    pub halts: Vec<HaltRow>,
    pub not_before: Option<i64>,
    pub streaks: Vec<Streak>,
    pub told: Vec<String>,
    pub episode_seq: u64,
    pub episodes: Vec<Episode>,
    pub growth_step: u64,
    /// The open connectivity episode, if any.
    pub reach: Option<Reach>,
    /// The time of the last successful worker operation.
    pub last_ok: Option<i64>,
}

const HALT_KINDS: [&str; 4] = ["auth", "send", "target", "account"];

fn halt_row_from(value: &Value) -> Option<HaltRow> {
    Some(HaltRow {
        kind: text(value, "kind").filter(|k| HALT_KINDS.contains(&k.as_str()))?,
        at: num(value, "at")?,
        checked: num(value, "checked")?,
    })
}

fn halt_row_to(row: &HaltRow) -> Value {
    Value::obj([
        ("kind", Value::str(row.kind.as_str())),
        ("at", Value::Num(row.at)),
        ("checked", Value::Num(row.checked)),
    ])
}

fn streak_from(value: &Value) -> Option<Streak> {
    Some(Streak {
        class: text(value, "class").filter(|c| !c.is_empty())?,
        start: num(value, "start")?,
        told: flag(value, "told")?,
    })
}

fn streak_to(streak: &Streak) -> Value {
    Value::obj([
        ("class", Value::str(streak.class.as_str())),
        ("start", Value::Num(streak.start)),
        ("told", Value::Bool(streak.told)),
    ])
}

fn episode_from(value: &Value) -> Option<Episode> {
    Some(Episode {
        key: text(value, "key").filter(|k| !k.is_empty())?,
        open: flag(value, "open")?,
        post: post_from(value.get("post")?)?,
    })
}

fn episode_to(episode: &Episode) -> Value {
    Value::obj([
        ("key", Value::str(episode.key.as_str())),
        ("open", Value::Bool(episode.open)),
        ("post", post_to(&episode.post)),
    ])
}

/// The orchestrator seat an outage row is pinned to when it is reserved: the
/// session's directory and incarnation, and the seat. It is never retargeted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalTarget {
    pub session_dir: PathBuf,
    pub session_id: String,
    pub seat: String,
}

/// The phase of the one local outage row of an open episode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Local {
    /// Not due yet, or no seat was proven.
    None,
    /// Pinned, and no input can have happened: `attempt` (1 to 3) is next.
    Reserved {
        id: String,
        target: LocalTarget,
        attempt: u32,
    },
    /// Input may have happened from here on: only the journal proves it.
    Delivering {
        id: String,
        target: LocalTarget,
        attempt: u32,
    },
    /// Delivered.
    Done,
    /// It may or may not have been delivered.
    Uncertain,
    /// The episode closed before it was delivered.
    Undelivered,
}

/// One open connectivity episode: its start and its local row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reach {
    pub start: i64,
    /// True exactly when `local` is not [`Local::None`].
    pub told_local: bool,
    pub local: Local,
}

/// The most attempts of one local row.
pub(super) const LOCAL_ATTEMPTS: u32 = 3;

fn local_target_from(value: &Value) -> Option<LocalTarget> {
    let dir = text(value, "session_dir").filter(|dir| dir.starts_with('/'))?;
    Some(LocalTarget {
        session_dir: PathBuf::from(dir),
        session_id: text(value, "session_id").filter(|id| !id.is_empty())?,
        seat: text(value, "seat").filter(|seat| !seat.is_empty())?,
    })
}

fn local_from(value: &Value) -> Option<Local> {
    let phase = value.get_str("phase")?;
    let pinned = || -> Option<(String, LocalTarget, u32)> {
        let id = text(value, "id").filter(|id| !id.is_empty())?;
        let attempt = u32::try_from(count(value, "attempt")?).ok()?;
        (1..=LOCAL_ATTEMPTS)
            .contains(&attempt)
            .then_some((id, local_target_from(value)?, attempt))
    };
    match phase {
        "none" => Some(Local::None),
        "reserved" => pinned().map(|(id, target, attempt)| Local::Reserved {
            id,
            target,
            attempt,
        }),
        "delivering" => pinned().map(|(id, target, attempt)| Local::Delivering {
            id,
            target,
            attempt,
        }),
        "done" => Some(Local::Done),
        "uncertain" => Some(Local::Uncertain),
        "undelivered" => Some(Local::Undelivered),
        _ => None,
    }
}

fn local_to(local: &Local) -> Value {
    let pinned = |phase: &str, id: &str, target: &LocalTarget, attempt: u32| {
        Value::obj([
            ("phase", Value::str(phase)),
            ("id", Value::str(id)),
            (
                "session_dir",
                Value::str(target.session_dir.to_string_lossy().into_owned()),
            ),
            ("session_id", Value::str(target.session_id.as_str())),
            ("seat", Value::str(target.seat.as_str())),
            ("attempt", Value::Num(i64::from(attempt))),
        ])
    };
    match local {
        Local::None => Value::obj([("phase", Value::str("none"))]),
        Local::Reserved {
            id,
            target,
            attempt,
        } => pinned("reserved", id, target, *attempt),
        Local::Delivering {
            id,
            target,
            attempt,
        } => pinned("delivering", id, target, *attempt),
        Local::Done => Value::obj([("phase", Value::str("done"))]),
        Local::Uncertain => Value::obj([("phase", Value::str("uncertain"))]),
        Local::Undelivered => Value::obj([("phase", Value::str("undelivered"))]),
    }
}

fn reach_from(value: &Value) -> Option<Reach> {
    let reach = Reach {
        start: num(value, "start")?,
        told_local: flag(value, "told_local")?,
        local: local_from(value.get("local")?)?,
    };
    (reach.told_local == (reach.local != Local::None)).then_some(reach)
}

fn reach_to(reach: &Reach) -> Value {
    Value::obj([
        ("start", Value::Num(reach.start)),
        ("told_local", Value::Bool(reach.told_local)),
        ("local", local_to(&reach.local)),
    ])
}

/// Whether `key` is `<class>#<seq>` of an episode class, with a canonical
/// seq in `1..=seq_max`.
fn episode_key(key: &str, seq_max: u64) -> bool {
    ["nonplain#", "outage#"].iter().any(|class| {
        key.strip_prefix(class)
            .and_then(|seq| seq.parse::<u64>().ok())
            .is_some_and(|seq| (1..=seq_max).contains(&seq) && key == format!("{class}{seq}"))
    })
}

fn rows<T>(value: &Value, key: &str, from: fn(&Value) -> Option<T>) -> Option<Vec<T>> {
    match value.get(key)? {
        Value::Arr(items) => items.iter().map(from).collect(),
        _ => None,
    }
}

fn halt_from(value: &Value) -> Option<HaltState> {
    let state = HaltState {
        halts: rows(value, "halts", halt_row_from)?,
        not_before: opt_num(value, "not_before").ok()?,
        streaks: rows(value, "streaks", streak_from)?,
        told: texts(value, "told")?,
        episode_seq: count(value, "episode_seq")?,
        episodes: rows(value, "episodes", episode_from)?,
        growth_step: count(value, "growth_step")?,
        // Each is absent or whole: `null` and a wrong type are damage.
        reach: match value.get("reach") {
            None => None,
            Some(reach) => Some(reach_from(reach)?),
        },
        last_ok: match value.get("last_ok") {
            None => None,
            Some(Value::Num(at)) => Some(*at),
            Some(_) => return None,
        },
    };
    let keyed = state
        .episodes
        .iter()
        .all(|episode| episode_key(&episode.key, state.episode_seq));
    let distinct = keyed
        && unique(state.halts.iter().map(|h| h.kind.as_str()))
        && unique(state.streaks.iter().map(|s| s.class.as_str()))
        && unique(state.told.iter().map(String::as_str))
        && unique(state.episodes.iter().map(|e| e.key.as_str()));
    distinct.then_some(state)
}

fn halt_to(state: &HaltState) -> Value {
    let mut fields = vec![
        (
            "halts",
            Value::Arr(state.halts.iter().map(halt_row_to).collect()),
        ),
        (
            "not_before",
            state.not_before.map_or(Value::Null, Value::Num),
        ),
        (
            "streaks",
            Value::Arr(state.streaks.iter().map(streak_to).collect()),
        ),
        ("told", str_arr(&state.told)),
        ("episode_seq", num_u(state.episode_seq)),
        (
            "episodes",
            Value::Arr(state.episodes.iter().map(episode_to).collect()),
        ),
        ("growth_step", num_u(state.growth_step)),
    ];
    // Absent in the shape before outages were recorded, so it renders the
    // same bytes.
    if let Some(reach) = &state.reach {
        fields.push(("reach", reach_to(reach)));
    }
    if let Some(at) = state.last_ok {
        fields.push(("last_ok", Value::Num(at)));
    }
    Value::obj(fields)
}

/// The halt file.
#[doc(hidden)]
#[must_use]
pub fn parse_halt(text: &str) -> Option<HaltState> {
    one_object(text, halt_from, halt_to)
}

/// The halt file's text.
#[doc(hidden)]
#[must_use]
pub fn render_halt(state: &HaltState) -> String {
    object_text(&halt_to(state))
}

// ─── scan ────────────────────────────────────────────────────────────────

/// The open scan window and the horizon and clock it persisted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanState {
    pub scan: u64,
    pub cursor: Option<String>,
    pub pages: u64,
    pub restart_used: bool,
    /// The window's list page size: `LIST_TOPS[cut_restarts]`.
    pub top: u8,
    /// How often the gateway cut a page of this window.
    pub cut_restarts: u8,
    pub candidates: Vec<(String, Vec<String>)>,
    pub horizon: i64,
    pub last_now: i64,
    pub inflight: Vec<String>,
    pub classes: Vec<String>,
    /// The distinct ids this window listed so far: a root it listed stays in
    /// the seen set below the floor.
    pub listed: Vec<String>,
}

impl Default for ScanState {
    fn default() -> Self {
        Self {
            scan: 0,
            cursor: None,
            pages: 0,
            restart_used: false,
            top: LIST_TOPS[0],
            cut_restarts: 0,
            candidates: Vec::new(),
            horizon: 0,
            last_now: 0,
            inflight: Vec::new(),
            classes: Vec::new(),
            listed: Vec::new(),
        }
    }
}

fn candidate_from(value: &Value) -> Option<(String, Vec<String>)> {
    let nonce = text(value, "nonce").filter(|n| valid_nonce(n))?;
    let ids = texts(value, "ids")?;
    unique(ids.iter().map(String::as_str)).then_some((nonce, ids))
}

fn candidate_to(row: &(String, Vec<String>)) -> Value {
    Value::obj([
        ("nonce", Value::str(row.0.as_str())),
        ("ids", str_arr(&row.1)),
    ])
}

fn small(value: &Value, key: &str) -> Option<u8> {
    u8::try_from(count(value, key)?).ok()
}

fn scan_from(value: &Value) -> Option<ScanState> {
    let listed = texts(value, "listed")?;
    let distinct =
        unique(listed.iter().map(String::as_str)) && listed.iter().all(|id| !id.is_empty());
    let state = ScanState {
        listed,
        ..sized_from(value)?
    };
    distinct.then_some(state)
}

fn scan_to(state: &ScanState) -> Value {
    let mut value = sized_to(state);
    if let Value::Obj(fields) = &mut value {
        fields.push(("listed".to_owned(), str_arr(&state.listed)));
    }
    value
}

/// The scan file as v2026.12.94 wrote it, without the listed ids.
fn sized_from(value: &Value) -> Option<ScanState> {
    let top = small(value, "top")?;
    let cut_restarts = small(value, "cut_restarts")?;
    let state = ScanState {
        top,
        cut_restarts,
        ..legacy_from(value)?
    };
    (LIST_TOPS.get(usize::from(cut_restarts)) == Some(&top)).then_some(state)
}

fn sized_to(state: &ScanState) -> Value {
    let mut value = legacy_to(state);
    if let Value::Obj(fields) = &mut value {
        fields.push(("top".to_owned(), num_u(u64::from(state.top))));
        let restarts = num_u(u64::from(state.cut_restarts));
        fields.push(("cut_restarts".to_owned(), restarts));
    }
    value
}

/// The scan file as v2026.12.93 wrote it, without the page size.
fn legacy_from(value: &Value) -> Option<ScanState> {
    let state = ScanState {
        scan: count(value, "scan")?,
        cursor: opt_text(value, "cursor").ok()?,
        pages: count(value, "pages")?,
        restart_used: flag(value, "restart_used")?,
        top: LIST_TOPS[0],
        cut_restarts: 0,
        candidates: rows(value, "candidates", candidate_from)?,
        horizon: num(value, "horizon")?,
        last_now: num(value, "last_now")?,
        inflight: texts(value, "inflight")?,
        classes: texts(value, "classes")?,
        listed: Vec::new(),
    };
    let distinct = unique(state.candidates.iter().map(|c| c.0.as_str()))
        && unique(state.classes.iter().map(String::as_str));
    distinct.then_some(state)
}

fn legacy_to(state: &ScanState) -> Value {
    Value::obj([
        ("scan", num_u(state.scan)),
        ("cursor", opt_str(state.cursor.as_deref())),
        ("pages", num_u(state.pages)),
        ("restart_used", Value::Bool(state.restart_used)),
        (
            "candidates",
            Value::Arr(state.candidates.iter().map(candidate_to).collect()),
        ),
        ("horizon", Value::Num(state.horizon)),
        ("last_now", Value::Num(state.last_now)),
        ("inflight", str_arr(&state.inflight)),
        ("classes", str_arr(&state.classes)),
    ])
}

/// An older scan file never recorded the ids its window listed, so no prefix
/// of a window it left open completes, its last page included: the same
/// window restarts at page one at the page size it had and drops the
/// candidates it collected. The restart bound, the cut count, the in-flight
/// page, the horizon and the clock stay.
fn legacy_restarted(mut state: ScanState) -> ScanState {
    if state.cursor.take().is_some() || state.pages > 0 {
        state.pages = 0;
        state.candidates.clear();
    }
    state
}

/// The scan file, or exactly the scan file of v2026.12.94 or v2026.12.93.
#[doc(hidden)]
#[must_use]
pub fn parse_scan(text: &str) -> Option<ScanState> {
    one_object(text, scan_from, scan_to)
        .or_else(|| one_object(text, sized_from, sized_to).map(legacy_restarted))
        .or_else(|| one_object(text, legacy_from, legacy_to).map(legacy_restarted))
}

/// The scan file's text.
#[doc(hidden)]
#[must_use]
pub fn render_scan(state: &ScanState) -> String {
    object_text(&scan_to(state))
}

// ─── paths ───────────────────────────────────────────────────────────────

/// Every path under the bridge's state directory.
#[derive(Debug, Clone)]
pub(super) struct Paths {
    pub(super) root: PathBuf,
    pub(super) store: PathBuf,
}

impl Paths {
    pub(super) fn new(root: &Path, digest: &str) -> Self {
        Self {
            root: root.to_path_buf(),
            store: root.join("targets").join(digest),
        }
    }

    pub(super) fn file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub(super) fn ingress_dir(&self) -> PathBuf {
        self.root.join("ingress")
    }

    pub(super) fn record(&self, id: &str) -> PathBuf {
        self.ingress_dir().join(record_name(id))
    }

    pub(super) fn store_file(&self, name: &str) -> PathBuf {
        self.store.join(name)
    }

    pub(super) fn intent(&self, nonce: &str) -> PathBuf {
        self.store.join("intents").join(nonce)
    }
}

/// The ledger file name of a Teams id: its FNV-1a 64 hash in hex.
pub(super) fn record_name(id: &str) -> String {
    format!("{:016x}", fnv64(id.as_bytes()))
}

/// FNV-1a, 64 bits.
pub(super) fn fnv64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn outbound_owners() -> [Owner; 2] {
        let place = RowOccurrence {
            meta_dir: PathBuf::from("/tmp/example/sessions/alpha"),
            session_id: "0199c0de-2222-4890-abcd-ef0123456789".to_owned(),
            generation: 1,
            inode: 77,
            start: 0,
            end: 120,
        };
        [
            Owner::Row {
                row: RowSettlement {
                    occurrence: place,
                    line_hash: DIGEST.to_owned(),
                },
                done: false,
            },
            Owner::Decide {
                key: "0199c0de-1111-4890-abcd-ef0123456789:D1:1767225600:0123456789abcdef:0"
                    .to_owned(),
                generation: 2,
                done: false,
            },
        ]
    }

    fn intent_of(owner: Owner) -> Intent {
        Intent {
            nonce: "abcdefgh-e".to_owned(),
            hash: DIGEST.to_owned(),
            state: IntentState::Dispatched,
            owner,
            at: 1_767_225_600,
            clean: None,
        }
    }

    #[test]
    fn a_row_or_decide_intent_reads_back_with_its_done_flag() {
        for owner in outbound_owners() {
            for owner in [owner.clone(), owner.settled()] {
                let intent = intent_of(owner);
                assert_eq!(parse_intent(&render_intent(&intent)), Some(intent));
            }
        }
    }

    #[test]
    fn a_prepared_intent_is_never_done() {
        for owner in outbound_owners() {
            let mut intent = intent_of(owner.settled());
            intent.state = IntentState::Prepared;
            assert_eq!(parse_intent(&render_intent(&intent)), None);
            intent.owner = owner;
            assert_eq!(parse_intent(&render_intent(&intent)), Some(intent));
        }
    }

    #[test]
    fn a_decide_intent_with_a_key_the_told_set_refuses_is_damage() {
        let bad = Owner::Decide {
            key: "not a key".to_owned(),
            generation: 2,
            done: false,
        };
        assert_eq!(parse_intent(&render_intent(&intent_of(bad))), None);
    }

    #[test]
    fn a_settled_owner_is_the_same_owner_and_a_ledger_owner_never_settles() {
        for owner in outbound_owners() {
            assert!(!owner.is_done());
            assert!(owner.settled().is_done());
            assert!(owner.same(&owner.settled()));
            assert_ne!(owner, owner.settled());
        }
        let [row, decide] = outbound_owners();
        assert!(!row.same(&decide));
        let ledger = Owner::Ledger("a".to_owned());
        assert!(!ledger.settled().is_done());
        assert_eq!(ledger.settled(), ledger);
    }

    #[test]
    fn binding_is_exactly_one_lowercase_digest_line() {
        let text = format!("{DIGEST}\n");
        assert_eq!(parse_binding(&text).as_deref(), Some(DIGEST));
        assert_eq!(render_binding(DIGEST), text);
        for bad in [
            DIGEST.to_owned(),
            format!("{DIGEST}\n\n"),
            format!("{}\n", DIGEST.to_uppercase()),
            format!("{}\n", &DIGEST[1..]),
            format!("{DIGEST}0\n"),
            format!("{}g\n", &DIGEST[1..]),
        ] {
            assert_eq!(parse_binding(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn selection_is_exactly_one_rendered_line() {
        assert_eq!(
            parse_selection("demo\t*\n"),
            Some(("demo".to_owned(), "*".to_owned()))
        );
        for bad in ["", "demo\t*", "demo\t*\n\n", "demo\n", "\t*\n"] {
            assert_eq!(parse_selection(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn line_files_are_canonical_unique_and_newline_terminated() {
        let seen = "{\"id\":\"r-1\",\"created\":5}\n{\"id\":\"r-2\",\"created\":-1}\n";
        let rows = parse_seen(seen).expect("canonical rows");
        assert_eq!(
            rows,
            vec![
                SeenRow {
                    id: "r-1".to_owned(),
                    created: 5
                },
                SeenRow {
                    id: "r-2".to_owned(),
                    created: -1
                },
            ]
        );
        assert_eq!(render_seen(&rows), seen);
        assert_eq!(parse_seen(""), Some(Vec::new()));
        for bad in [
            "{\"id\":\"r-1\",\"created\":5}",
            "{\"id\":\"r-1\",\"created\":5}\r\n",
            "{\"id\":\"r-1\", \"created\":5}\n",
            "{\"created\":5,\"id\":\"r-1\"}\n",
            "{\"id\":\"\",\"created\":5}\n",
            "{\"id\":\"r-1\",\"created\":\"5\"}\n",
            "\n",
            "{\"id\":\"r-1\",\"created\":5}\n{\"id\":\"r-1\",\"created\":6}\n",
        ] {
            assert_eq!(parse_seen(bad), None, "{bad:?}");
        }
        let held = "{\"id\":\"r-1\"}\n{\"id\":\"r-2\"}\n";
        let ids = parse_held(held).expect("held rows");
        assert_eq!(ids, vec!["r-1".to_owned(), "r-2".to_owned()]);
        assert_eq!(render_held(&ids), held);
        assert_eq!(parse_held("{\"id\":\"\"}\n"), None);
    }

    #[test]
    fn sent_ids_need_valid_nonces_and_distinct_ids() {
        let text = "{\"id\":\"c-1\",\"nonce\":\"abcdefgh-a\"}\n{\"id\":\"c-2\",\"nonce\":\"abcdefgh-b7\"}\n";
        let rows = parse_sent_ids(text).expect("canonical rows");
        assert_eq!(rows.len(), 2);
        assert_eq!(render_sent_ids(&rows), text);
        let dup = "{\"id\":\"c-1\",\"nonce\":\"abcdefgh-b\"}\n{\"id\":\"c-1\",\"nonce\":\"abcdefgh-c\"}\n";
        assert_eq!(parse_sent_ids(dup), None);
        let empty_id = "{\"id\":\"\",\"nonce\":\"abcdefgh-b\"}\n";
        assert_eq!(parse_sent_ids(empty_id), None);
        for good in [
            "abcdefgh-a",
            "abcdefgh-b",
            "abcd2345-zz",
            "abcdefgh-bbbbbbbbbbbbb",
        ] {
            assert!(valid_nonce(good), "{good}");
        }
        for bad in [
            "abcdefgh-ab",
            "abcdefgh-",
            "abcdefg-b",
            "abcdefghi-b",
            "ABCDEFGH-b",
            "abcdefgh-B",
            "abcdefgh-b1",
            "abcd1efg-b",
            "abcdefgh-bbbbbbbbbbbbbb",
            "abcdefghb",
        ] {
            assert!(!valid_nonce(bad), "{bad}");
        }
    }

    #[test]
    fn nonce_counter_keeps_open_seqs_ascending_and_bounded() {
        let text =
            "{\"epoch\":\"abcdefgh\",\"seq\":4,\"reserved\":4,\"open\":[1,3],\"gaps\":[2]}\n";
        let state = parse_nonce(text).expect("counter");
        assert_eq!(
            state,
            NonceState {
                epoch: "abcdefgh".to_owned(),
                seq: 4,
                reserved: Some(4),
                open: vec![1, 3],
                gaps: vec![2],
            }
        );
        assert_eq!(state.expected().collect::<Vec<_>>(), vec![1, 3]);
        assert_eq!(render_nonce(&state), text);
        assert_eq!(state.nonce(0), "abcdefgh-a");
        assert_eq!(state.nonce(1), "abcdefgh-b");
        assert_eq!(state.nonce(31), "abcdefgh-7");
        assert_eq!(state.nonce(32), "abcdefgh-ba");
        assert_eq!(state.nonce(33), "abcdefgh-bb");
        let good =
            "{\"epoch\":\"abcdefgh\",\"seq\":3,\"reserved\":null,\"open\":[1,3],\"gaps\":[2]}\n";
        assert!(parse_nonce(good).is_some());
        let free = "{\"epoch\":\"abcdefgh\",\"seq\":4,\"reserved\":4,\"open\":[1],\"gaps\":[2]}\n";
        assert!(parse_nonce(free).is_some(), "seq 3 closed, seq 4 reserved");
        for bad in [
            good.replace("[1,3]", "[3,1]"),
            good.replace("[1,3]", "[1,1]"),
            good.replace("[1,3]", "[0]"),
            good.replace("[1,3]", "[4]"),
            good.replace("[1,3]", "[1,2]"),
            good.replace("[2]", "[3]"),
            good.replace("\"reserved\":null", "\"reserved\":2"),
            good.replace("\"reserved\":null", "\"reserved\":3"),
            good.replace("\"reserved\":null", "\"reserved\":\"3\""),
            good.replace("\"reserved\":null,", ""),
            good.replace(",\"gaps\":[2]", ""),
            good.replace("\"seq\":3", "\"seq\":-1"),
            good.replace("abcdefgh", "abcdefg"),
            good.replace("abcdefgh", "abcdefg1"),
            good.replace("[1,3]", "{}"),
            good.replace("[1,3]", "[\"1\"]"),
            // A reservation is the counter's own seq, never a closed seq
            // below it, one beyond it or seq 0.
            free.replace("\"reserved\":4", "\"reserved\":3"),
            free.replace("\"reserved\":4", "\"reserved\":5"),
            "{\"epoch\":\"abcdefgh\",\"seq\":0,\"reserved\":0,\"open\":[],\"gaps\":[]}\n"
                .to_owned(),
        ] {
            assert_eq!(parse_nonce(&bad), None, "{bad:?}");
        }
        let mut gap = parse_nonce(good).expect("counter");
        assert_eq!(gap.next(), Some(4));
        assert_eq!(gap.next(), None, "one reservation at a time");
        gap.abandoned();
        assert_eq!((gap.reserved, gap.gaps.clone()), (None, vec![2, 4]));
        assert_eq!(gap.next(), Some(5));
        gap.prepared();
        assert_eq!((gap.reserved, gap.open.clone()), (None, vec![1, 3, 5]));
        assert_eq!(gap.expected().collect::<Vec<_>>(), vec![1, 3, 5]);
        assert_eq!(parse_nonce(&render_nonce(&gap)), Some(gap));
        let mut last = NonceState {
            epoch: "abcdefgh".to_owned(),
            seq: (1_u64 << 63) - 2,
            reserved: None,
            open: Vec::new(),
            gaps: Vec::new(),
        };
        assert_eq!(last.next(), Some(last.seq));
        last.prepared();
        assert_eq!(last.open, vec![last.seq]);
        assert_eq!(last.next(), None, "a seq past i64::MAX cannot be stored");
        assert_eq!(parse_nonce(&render_nonce(&last)), Some(last));
        let fresh = NonceState::fresh();
        assert_eq!(fresh.epoch.len(), 8);
        assert!(fresh.epoch.bytes().all(is_b32));
        assert_eq!((fresh.seq, fresh.open.len()), (0, 0));
        assert!(valid_nonce(&fresh.nonce(1)));
    }

    #[test]
    fn intents_round_trip_every_state_and_owner_kind() {
        for (state, word) in [
            (IntentState::Prepared, "prepared"),
            (IntentState::Dispatched, "dispatched"),
            (IntentState::Sent, "sent"),
            (IntentState::NotSent, "not-sent"),
        ] {
            for (owner, kind, key) in [
                (Owner::Ledger("r-1".to_owned()), "ledger", "r-1"),
                (
                    Owner::Episode("nonplain#2".to_owned()),
                    "episode",
                    "nonplain#2",
                ),
            ] {
                let intent = Intent {
                    nonce: "abcdefgh-c".to_owned(),
                    hash: HASH.to_owned(),
                    state,
                    owner,
                    at: 77,
                    clean: None,
                };
                let text = format!(
                    "{{\"nonce\":\"abcdefgh-c\",\"hash\":\"{HASH}\",\"state\":\"{word}\",\"kind\":\"{kind}\",\"owner\":\"{key}\",\"at\":77}}\n"
                );
                assert_eq!(render_intent(&intent), text);
                assert_eq!(parse_intent(&text), Some(intent));
            }
        }
        let good = format!(
            "{{\"nonce\":\"abcdefgh-c\",\"hash\":\"{HASH}\",\"state\":\"sent\",\"kind\":\"ledger\",\"owner\":\"r\",\"at\":1}}\n"
        );
        assert!(parse_intent(&good).is_some());
        for bad in [
            good.replace("\"sent\"", "\"maybe\""),
            good.replace("\"ledger\"", "\"row\""),
            good.replace("\"owner\":\"r\"", "\"owner\":\"\""),
            good.replace("abcdefgh-c", "abcdefgh-ac"),
            good.replace(HASH, &HASH[1..]),
            good.replace(HASH, &HASH.to_uppercase()),
            good.replace(&format!("\"hash\":\"{HASH}\","), ""),
            good.trim_end().to_owned(),
        ] {
            assert_eq!(parse_intent(&bad), None, "{bad:?}");
        }
    }

    /// A content hash in the shape the intent stores.
    const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn record(pinned: Pinned, effect: Effect, post: Post) -> Record {
        Record {
            id: "r-1".to_owned(),
            created: 1_000_000,
            body: "ask \"quoted\"".to_owned(),
            pinned,
            effect,
            post,
        }
    }

    fn chat(mint: u64) -> Pinned {
        Pinned::Chat {
            session: "demo".to_owned(),
            dir: "/state/sessions/demo".to_owned(),
            session_id: "sid-1".to_owned(),
            pair: vec!["lead".to_owned(), "second".to_owned()],
            seat: Some("lead".to_owned()),
            minted: mint_id("r-1", 1_000_000, mint),
            mint,
            text: "ask without its selector".to_owned(),
        }
    }

    fn owed_post(invalid: u64) -> Post {
        Post::Owed {
            text: "answer".to_owned(),
            nonces: vec!["abcdefgh-b".to_owned()],
            invalid,
        }
    }

    #[test]
    fn records_round_trip_every_state_the_worker_writes() {
        let posted = [Post::Done, Post::Skipped, owed_post(1)];
        let select = Pinned::Select(Some(("demo".to_owned(), "*".to_owned())));
        let mut valid = vec![
            (
                chat(2),
                Effect::Pending {
                    transient: 5,
                    hard: 1,
                },
                Post::None,
            ),
            (
                chat(0),
                Effect::OwedNo {
                    transient: 3,
                    hard: 0,
                },
                Post::None,
            ),
            (chat(63), Effect::Sent, Post::None),
            (chat(2), Effect::Replayed, Post::None),
            (Pinned::Nonplain, Effect::Nonplain, Post::None),
        ];
        for post in &posted {
            valid.push((chat(2), Effect::Uncertain, post.clone()));
            valid.push((chat(2), Effect::Refused, post.clone()));
            valid.push((select.clone(), Effect::SelectionPending, post.clone()));
            valid.push((Pinned::Select(None), Effect::Answered, post.clone()));
            valid.push((Pinned::Reply, Effect::Answered, post.clone()));
        }
        for (pinned, effect, post) in valid {
            let record = record(pinned, effect, post);
            let text = render_record(&record);
            assert!(text.ends_with("}\n") && !text[..text.len() - 1].contains('\n'));
            assert_eq!(parse_record(&text), Some(record));
        }
    }

    #[test]
    fn records_no_writer_leaves_are_damage() {
        let refused = [
            (chat(2), Effect::Answered, owed_post(0)),
            (chat(2), Effect::Nonplain, Post::None),
            (chat(2), Effect::Sent, Post::Done),
            (chat(2), Effect::Uncertain, Post::None),
            (
                chat(2),
                Effect::Pending {
                    transient: 0,
                    hard: 0,
                },
                owed_post(0),
            ),
            (
                chat(2),
                Effect::Pending {
                    transient: 6,
                    hard: 0,
                },
                Post::None,
            ),
            (
                chat(2),
                Effect::OwedNo {
                    transient: 0,
                    hard: 2,
                },
                Post::None,
            ),
            (chat(64), Effect::Sent, Post::None),
            (chat(2), Effect::Refused, owed_post(2)),
            (Pinned::Reply, Effect::Sent, Post::None),
            (Pinned::Reply, Effect::Answered, Post::None),
            (Pinned::Select(None), Effect::SelectionPending, Post::None),
            (Pinned::Nonplain, Effect::Nonplain, Post::Done),
            (Pinned::Nonplain, Effect::Answered, owed_post(0)),
        ];
        for (pinned, effect, post) in refused {
            let text = render_record(&record(pinned, effect, post));
            assert_eq!(parse_record(&text), None, "{text}");
        }
        let sent = render_record(&record(chat(2), Effect::Sent, Post::None));
        let other = mint_id("r-1", 1_000_000, 3);
        assert_ne!(mint_id("r-1", 1_000_000, 2), other);
        assert_eq!(
            parse_record(&sent.replace(&mint_id("r-1", 1_000_000, 2), &other)),
            None
        );
        assert_eq!(parse_record(&sent.replace("1000000", "2000000")), None);
        let half = render_record(&record(
            Pinned::Select(Some(("demo".to_owned(), "*".to_owned()))),
            Effect::Answered,
            Post::Done,
        ))
        .replace("\"agent\":\"*\"", "\"agent\":null");
        assert_eq!(parse_record(&half), None);
        let owed = render_record(&record(Pinned::Reply, Effect::Answered, owed_post(1)));
        assert!(parse_record(&owed).is_some());
        assert_eq!(
            parse_record(&owed.replace("abcdefgh-b", "abcdefgh-ab")),
            None
        );
        assert_eq!(parse_record(&owed.replace("answered", "landed")), None);
        assert_eq!(parse_record(&owed.replace("\"reply\"", "\"other\"")), None);
        assert_eq!(parse_record(&owed.replace("\"owed\"", "\"later\"")), None);
        assert_eq!(
            parse_record(&owed.replace("\"id\":\"r-1\"", "\"id\":\"\"")),
            None
        );
    }

    #[test]
    fn only_carried_or_owed_effects_are_unfinished() {
        let open = [
            Effect::Pending {
                transient: 0,
                hard: 0,
            },
            Effect::OwedNo {
                transient: 0,
                hard: 0,
            },
            Effect::SelectionPending,
        ];
        let done = [
            Effect::Sent,
            Effect::Replayed,
            Effect::Uncertain,
            Effect::Refused,
            Effect::Nonplain,
            Effect::Answered,
        ];
        assert!(open.iter().all(|effect| !effect.is_final()));
        assert!(done.iter().all(|effect| effect.is_final()));
    }

    #[test]
    fn halt_state_round_trips_and_refuses_repeats() {
        let state = HaltState {
            halts: vec![HaltRow {
                kind: "send".to_owned(),
                at: 5,
                checked: 6,
            }],
            not_before: Some(9),
            streaks: vec![Streak {
                class: "slow".to_owned(),
                start: 3,
                told: true,
            }],
            told: vec!["stale".to_owned(), "held:abcdefgh-b".to_owned()],
            episode_seq: 4,
            episodes: vec![Episode {
                key: "nonplain#4".to_owned(),
                open: false,
                post: Post::Done,
            }],
            growth_step: 2,
            reach: None,
            last_ok: None,
        };
        let text = render_halt(&state);
        assert_eq!(parse_halt(&text), Some(state.clone()));
        let empty = render_halt(&HaltState::default());
        assert_eq!(
            empty,
            "{\"halts\":[],\"not_before\":null,\"streaks\":[],\"told\":[],\"episode_seq\":0,\"episodes\":[],\"growth_step\":0}\n"
        );
        assert_eq!(parse_halt(&empty), Some(HaltState::default()));
        let mut twice = state.clone();
        twice.halts.push(twice.halts[0].clone());
        assert_eq!(parse_halt(&render_halt(&twice)), None);
        let mut twice = state.clone();
        twice.streaks.push(twice.streaks[0].clone());
        assert_eq!(parse_halt(&render_halt(&twice)), None);
        let mut twice = state.clone();
        twice.told.push("stale".to_owned());
        assert_eq!(parse_halt(&render_halt(&twice)), None);
        let mut twice = state.clone();
        twice.episodes.push(twice.episodes[0].clone());
        assert_eq!(parse_halt(&render_halt(&twice)), None);
        let mut unknown = state;
        unknown.halts[0].kind = "rate".to_owned();
        assert_eq!(parse_halt(&render_halt(&unknown)), None);
        for kind in HALT_KINDS {
            let mut known = HaltState::default();
            known.halts.push(HaltRow {
                kind: kind.to_owned(),
                at: 1,
                checked: 1,
            });
            assert!(parse_halt(&render_halt(&known)).is_some(), "{kind}");
        }
    }

    #[test]
    fn scan_state_round_trips_and_refuses_repeats() {
        let state = ScanState {
            scan: 2,
            cursor: Some("cursor-1".to_owned()),
            pages: 1,
            restart_used: true,
            top: 5,
            cut_restarts: 1,
            candidates: vec![(
                "abcdefgh-b".to_owned(),
                vec!["r-1".to_owned(), "r-2".to_owned()],
            )],
            horizon: 10,
            last_now: 20,
            inflight: vec!["r-3".to_owned()],
            classes: vec!["stale".to_owned()],
            listed: vec!["r-1".to_owned()],
        };
        let text = render_scan(&state);
        assert_eq!(parse_scan(&text), Some(state.clone()));
        assert_eq!(
            parse_scan(&render_scan(&ScanState::default())),
            Some(ScanState::default())
        );
        let mut twice = state.clone();
        twice.candidates.push(twice.candidates[0].clone());
        assert_eq!(parse_scan(&render_scan(&twice)), None);
        let mut twice = state.clone();
        twice.candidates[0].1.push("r-1".to_owned());
        assert_eq!(parse_scan(&render_scan(&twice)), None);
        let mut twice = state.clone();
        twice.classes.push("stale".to_owned());
        assert_eq!(parse_scan(&render_scan(&twice)), None);
        let mut bad = state;
        bad.candidates[0].0 = "abcdefgh-ab".to_owned();
        assert_eq!(parse_scan(&render_scan(&bad)), None);
    }

    #[test]
    fn ledger_names_are_the_fnv1a_64_hash_in_hex() {
        // Reference vectors of the published FNV-1a 64 test suite.
        assert_eq!(fnv64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv64(b"foobar"), 0x8594_4171_f739_67e8);
        assert_eq!(record_name("a"), "af63dc4c8601ec8c");
        let paths = Paths::new(Path::new("/state"), DIGEST);
        assert_eq!(
            paths.record("a"),
            Path::new("/state/ingress/af63dc4c8601ec8c")
        );
        assert_eq!(
            paths.intent("abcdefgh-b"),
            Path::new("/state/targets")
                .join(DIGEST)
                .join("intents/abcdefgh-b")
        );
    }
}
