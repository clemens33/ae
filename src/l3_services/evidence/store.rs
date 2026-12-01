//! The evidence store (#257 P2a): `<state root>/evidence/models.dev.json`, one normalised result
//! and the ledger of attempts, and the ONE refresh transaction over it.
//!
//! An attempt is RESERVED before its GET: the record with `reserved` is written, synced, renamed
//! into place and its directory synced, or no request is made. A worker that dies leaves the
//! reservation, which counts as a spent attempt for every later process. A GET is handed to the
//! client at most [`SEND_LIMIT`] after its reservation or not at all, so that it starts within
//! [`SEND_WINDOW`], and the ledger counts each attempt from its end, rounded up, or while reserved
//! from the end of that window: the count is by reservation. A failed attempt
//! rewrites the attempt's fields alone, so the last good result stays.
//!
//! THE RECORD IS HOSTILE: decoding is strict, every cell passes the adapter's own rules again,
//! and one fault refuses the whole record, for the picture and for the refresh alike. A refused
//! record is never replaced.
//!
//! The ledger belongs to the state root and the source. A result belongs to the endpoint it came
//! from: another endpoint's result is kept, shows no cell and lends no validator.
//!
//! Residual, the one [`crate::store`] names: proving the directory and using a path under it are
//! two steps, inside a 0700 directory of the same user. A staged file that a killed writer left
//! stops only a later writer of the same pid.
//!
//! NAMED LIMITATION (ruled, #257): [`SEND_WINDOW`] holds from the hand-over to the client on, under
//! the client's timeouts, and those bound each read of a TLS handshake, not the whole of it. A
//! pathological handshake stall, or a process stopped after the hand-over, may extend it.

use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::time::Duration;

use super::fetch::{self, Answer, Failure, Refused};
use super::modelsdev::{self, Cell};
use crate::json::Value;

/// The evidence directory under the state root, its one lock and the models.dev record.
const DIR: &str = "evidence";
const LOCK: &str = ".evidence.lock";
const RECORD: &str = "models.dev.json";

/// The most serialized bytes a write or a read takes.
const CAP: usize = 2 * 1024 * 1024;
/// The most an accepted result takes: it leaves 4 KiB for the envelope of a later reservation.
const RESULT_CAP: usize = CAP - 4096;

const SCHEMA: i64 = 1;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// After a 200 or a valid 304.
const TTL: i64 = DAY;
/// After any other end.
const RETRY: i64 = 6 * HOUR;
/// The longest a 429 is believed.
const THROTTLE_MAX: i64 = 48 * HOUR;
/// The longest a GET starts after its reservation.
const SEND_WINDOW: i64 = 60;
/// The longest after its reservation a GET is handed to the client, which holds it at most its
/// whole-call ceiling before it ends.
const SEND_LIMIT: Duration =
    Duration::from_secs(SEND_WINDOW.unsigned_abs()).saturating_sub(fetch::TIMEOUT_GLOBAL);
/// Attempts in any half-open 24 h window.
const ATTEMPTS_MAX: usize = 4;
/// A result older than this is marked stale.
pub(super) const STALE_AFTER: i64 = 72 * HOUR;
/// The last second of year 9999, the latest time a record may name.
const TIME_MAX: i64 = 253_402_300_799;

const LICENCE: &str = "quoted";
const LICENCE_TEXT: &str = "numbers quoted by the MIT-licensed models.dev repository from the pages \
                            it cites; rights in the numbers are not established; not exported";

/// How the latest attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Spent, with no result yet or ever.
    Reserved,
    /// A 200 that landed.
    Ok,
    /// A 304 for the result held.
    NotModified,
    Failed(Failure),
}

impl Outcome {
    /// The one word the record and every report say.
    pub(super) fn slug(self) -> String {
        match self {
            Self::Reserved => "reserved",
            Self::Ok => "ok",
            Self::NotModified => "not-modified",
            Self::Failed(Failure::Throttled) => "throttled",
            Self::Failed(Failure::Status(code)) => return format!("status-{code:03}"),
            Self::Failed(Failure::Timeout) => "timeout",
            Self::Failed(Failure::Redirected) => "redirected",
            Self::Failed(Failure::Transport) => "transport",
            Self::Failed(Failure::TooLarge) => "too-large",
            Self::Failed(Failure::Malformed) => "malformed",
        }
        .to_owned()
    }

    fn parse(slug: &str) -> Option<Self> {
        Some(match slug {
            "reserved" => Self::Reserved,
            "ok" => Self::Ok,
            "not-modified" => Self::NotModified,
            "throttled" => Self::Failed(Failure::Throttled),
            "timeout" => Self::Failed(Failure::Timeout),
            "redirected" => Self::Failed(Failure::Redirected),
            "transport" => Self::Failed(Failure::Transport),
            "too-large" => Self::Failed(Failure::TooLarge),
            "malformed" => Self::Failed(Failure::Malformed),
            _ => {
                let code = slug.strip_prefix("status-")?;
                let digits = code.len() == 3 && code.bytes().all(|b| b.is_ascii_digit());
                Self::Failed(Failure::Status(code.parse().ok().filter(|_| digits)?))
            }
        })
    }

    const fn landed(self) -> bool {
        matches!(self, Self::Ok | Self::NotModified)
    }
}

/// The latest accepted result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Good {
    /// The endpoint it came from.
    pub(super) url: String,
    etag: Option<String>,
    /// SHA-256 of the body, lower-case hex.
    sha256: String,
    pub(super) fetched_at: i64,
    pub(super) cells: Vec<Cell>,
}

/// One whole record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The reservation's time: the ledger's clock.
    attempt_at: i64,
    /// When the attempt ended, `None` while reserved.
    completed_at: Option<i64>,
    pub(super) outcome: Outcome,
    /// What a 429 asked for.
    not_before: Option<i64>,
    /// The attempts of the last 24 h, oldest first, the latest included: for each the latest
    /// second its GET can have started, rounded up: its end, or while reserved the end of its
    /// [`SEND_WINDOW`].
    attempts: Vec<i64>,
    good: Option<Good>,
}

/// Why bytes are no record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Damage {
    /// A schema this core does not know.
    Newer,
    Malformed,
}

impl Record {
    /// The good result of `endpoint`, or none.
    pub(super) fn good_of(&self, endpoint: &str) -> Option<&Good> {
        self.good.as_ref().filter(|good| good.url == endpoint)
    }

    /// The first second another attempt may be reserved.
    pub(super) fn next_due(&self) -> i64 {
        let last = self.attempts.last().copied().unwrap_or(self.attempt_at);
        let ended = match self.completed_at {
            Some(_) => last,
            None => last.saturating_sub(SEND_WINDOW),
        };
        let wait = if self.outcome.landed() { TTL } else { RETRY };
        let mut due = ended.saturating_add(wait);
        if let Some(not_before) = self.not_before {
            due = due.max(not_before);
        }
        if self.attempts.len() >= ATTEMPTS_MAX
            && let Some(oldest) = self.attempts.first()
        {
            due = due.max(oldest.saturating_add(DAY));
        }
        due
    }

    /// Read a record.
    ///
    /// # Errors
    ///
    /// The bytes are not one whole valid record of this schema.
    pub fn parse(bytes: &[u8]) -> Result<Self, Damage> {
        let root = std::str::from_utf8(bytes)
            .ok()
            .and_then(modelsdev::strict)
            .ok_or(Damage::Malformed)?;
        match integer(&root, "schema") {
            Some(SCHEMA) => {}
            Some(newer) if newer > SCHEMA => return Err(Damage::Newer),
            _ => return Err(Damage::Malformed),
        }
        decode(&root).ok_or(Damage::Malformed)
    }

    /// The bytes [`Record::parse`] reads back.
    #[must_use]
    pub fn render(&self) -> String {
        let mut fields = vec![
            ("schema", Value::Num(SCHEMA)),
            ("source", Value::str("models.dev")),
            ("licence", Value::str(LICENCE)),
            ("licence_text", Value::str(LICENCE_TEXT)),
            ("attempt_at", Value::Num(self.attempt_at)),
            ("outcome", Value::str(self.outcome.slug())),
            (
                "attempts",
                Value::Arr(self.attempts.iter().copied().map(Value::Num).collect()),
            ),
        ];
        if let Some(at) = self.completed_at {
            fields.push(("completed_at", Value::Num(at)));
        }
        if let Some(at) = self.not_before {
            fields.push(("not_before", Value::Num(at)));
        }
        if let Some(good) = &self.good {
            fields.push(("result", good.value()));
        }
        Value::obj(fields).render()
    }
}

impl Good {
    fn value(&self) -> Value {
        let mut fields = vec![
            ("url", Value::str(&*self.url)),
            ("sha256", Value::str(&*self.sha256)),
            ("fetched_at", Value::Num(self.fetched_at)),
            (
                "cells",
                Value::Arr(self.cells.iter().map(cell_value).collect()),
            ),
        ];
        if let Some(etag) = &self.etag {
            fields.push(("etag", Value::str(&**etag)));
        }
        Value::obj(fields)
    }
}

fn cell_value(cell: &Cell) -> Value {
    let mut fields = vec![("model", Value::str(&*cell.model))];
    let mut put = |key: &'static str, text: Option<&String>| {
        if let Some(text) = text {
            fields.push((key, Value::str(&**text)));
        }
    };
    put("effort", cell.effort.as_ref());
    put("name", Some(&cell.name));
    put("version", cell.version.as_ref());
    put("dataset", cell.dataset.as_ref());
    put("value", Some(&cell.value));
    put("unit", cell.unit.as_ref());
    put("harness", cell.harness.as_ref());
    put("source", Some(&cell.source));
    put("measured", cell.measured.as_ref());
    if !cell.conditions.is_empty() {
        fields.push((
            "conditions",
            Value::Arr(
                cell.conditions
                    .iter()
                    .map(|text| Value::str(&**text))
                    .collect(),
            ),
        ));
    }
    Value::obj(fields)
}

/// Whether every field of `value`, an object, is one of `keys`.
fn only(value: &Value, keys: &[&str]) -> bool {
    matches!(value, Value::Obj(fields) if fields.iter().all(|(key, _)| keys.contains(&key.as_str())))
}

fn integer(value: &Value, key: &str) -> Option<i64> {
    match value.get(key)? {
        Value::Raw(number) => whole(number),
        _ => None,
    }
}

fn whole(number: &str) -> Option<i64> {
    number.parse().ok()
}

fn time(value: &Value, key: &str) -> Option<i64> {
    integer(value, key).filter(|at| (0..=TIME_MAX).contains(at))
}

/// An optional field: absent is `None`, present and unreadable is damage.
fn optional<T>(
    value: &Value,
    key: &str,
    read: impl FnOnce(&Value, &str) -> Option<T>,
) -> Result<Option<T>, Damage> {
    match value.get(key) {
        None => Ok(None),
        Some(_) => read(value, key).map(Some).ok_or(Damage::Malformed),
    }
}

fn string(value: &Value, key: &str) -> Option<String> {
    value.get_str(key).map(str::to_owned)
}

fn decode(root: &Value) -> Option<Record> {
    let known = only(
        root,
        &[
            "schema",
            "source",
            "licence",
            "licence_text",
            "attempt_at",
            "outcome",
            "attempts",
            "completed_at",
            "not_before",
            "result",
        ],
    );
    let named = root.get_str("source") == Some("models.dev")
        && root.get_str("licence") == Some(LICENCE)
        && root.get_str("licence_text") == Some(LICENCE_TEXT);
    let Some(Value::Arr(attempts)) = root.get("attempts") else {
        return None;
    };
    let attempts: Option<Vec<i64>> = attempts
        .iter()
        .map(|at| match at {
            Value::Raw(number) => whole(number).filter(|at| (0..=TIME_MAX).contains(at)),
            _ => None,
        })
        .collect();
    let good = match root.get("result") {
        None => None,
        Some(result) => Some(decode_good(result)?),
    };
    let record = Record {
        attempt_at: time(root, "attempt_at")?,
        completed_at: optional(root, "completed_at", time).ok()?,
        outcome: Outcome::parse(root.get_str("outcome")?)?,
        not_before: optional(root, "not_before", time).ok()?,
        attempts: attempts?,
        good,
    };
    (known && named && record.coherent()).then_some(record)
}

impl Record {
    /// Whether the fields state one history: what [`refresh_with`] writes and nothing else.
    fn coherent(&self) -> bool {
        let Some(&last) = self.attempts.last() else {
            return false;
        };
        let sent = self
            .completed_at
            .unwrap_or_else(|| self.attempt_at.saturating_add(SEND_WINDOW));
        let ledger = self.attempts.len() <= ATTEMPTS_MAX
            // The other times drop a fraction of a second; the ledger rounds it up.
            && (0..=1).contains(&last.saturating_sub(sent))
            && self.attempts.windows(2).all(|pair| pair[0] < pair[1]);
        let ended = match self.completed_at {
            None => self.outcome == Outcome::Reserved,
            Some(at) => self.outcome != Outcome::Reserved && at >= self.attempt_at,
        };
        let held = match self.not_before {
            None => self.outcome != Outcome::Failed(Failure::Throttled),
            Some(at) => {
                self.outcome == Outcome::Failed(Failure::Throttled)
                    && (RETRY..=THROTTLE_MAX).contains(&at.saturating_sub(last))
            }
        };
        let fetched = self.good.as_ref().map(|good| good.fetched_at);
        let landed = if self.outcome.landed() {
            fetched == self.completed_at
        } else {
            // The result an attempt found was there a whole TTL before it.
            fetched.is_none_or(|at| at.saturating_add(TTL) <= self.attempt_at)
        };
        // A 304 answers a validator, so the result it renewed has one.
        let tagged = self.good.as_ref().is_some_and(|good| good.etag.is_some());
        let renewed = self.outcome != Outcome::NotModified || tagged;
        ledger && ended && held && landed && renewed
    }
}

fn decode_good(value: &Value) -> Option<Good> {
    let known = only(value, &["url", "etag", "sha256", "fetched_at", "cells"]);
    let Some(Value::Arr(cells)) = value.get("cells") else {
        return None;
    };
    if cells.len() > modelsdev::CELLS_MAX {
        return None;
    }
    let good = Good {
        url: string(value, "url").filter(|url| fetch::is_endpoint(url))?,
        etag: optional(value, "etag", |value, key| {
            string(value, key).filter(|etag| fetch::is_etag(etag))
        })
        .ok()?,
        sha256: string(value, "sha256").filter(|hex| {
            hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })?,
        fetched_at: time(value, "fetched_at")?,
        cells: cells.iter().map(decode_cell).collect::<Option<_>>()?,
    };
    known.then_some(good)
}

fn decode_cell(value: &Value) -> Option<Cell> {
    let known = only(
        value,
        &[
            "model",
            "effort",
            "name",
            "version",
            "dataset",
            "value",
            "unit",
            "harness",
            "source",
            "measured",
            "conditions",
        ],
    );
    let conditions = match value.get("conditions") {
        None => Vec::new(),
        Some(Value::Arr(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<_>>()?,
        Some(_) => return None,
    };
    let cell = Cell {
        model: string(value, "model")?,
        effort: optional(value, "effort", string).ok()?,
        name: string(value, "name")?,
        version: optional(value, "version", string).ok()?,
        dataset: optional(value, "dataset", string).ok()?,
        value: string(value, "value")?,
        unit: optional(value, "unit", string).ok()?,
        conditions,
        harness: optional(value, "harness", string).ok()?,
        source: string(value, "source")?,
        measured: optional(value, "measured", string).ok()?,
    };
    (known && cell.admissible()).then_some(cell)
}

/// What the store holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Held {
    Absent,
    /// The directory or the record is not what ae keeps, and why.
    Refused(&'static str),
    Record(Box<Record>),
}

const NOT_PRIVATE: &str = "evidence/ is not a real directory of mode 0700";

/// Read the record under `root` without the network and without writing.
pub(super) fn read(root: &Path) -> Held {
    read_record(&root.join(DIR))
}

/// The record in `dir`, a directory proved private first. The open itself follows no link and
/// waits on no node.
fn read_record(dir: &Path) -> Held {
    use crate::store::SourceRead;
    match private(dir) {
        Ok(true) => {}
        Ok(false) => return Held::Absent,
        Err(why) => return Held::Refused(why),
    }
    match crate::store::read_nofollow_capped(&dir.join(RECORD), CAP as u64) {
        Ok(SourceRead::Absent) => Held::Absent,
        Ok(SourceRead::Ready(bytes)) => match Record::parse(&bytes) {
            Ok(record) => Held::Record(Box::new(record)),
            Err(Damage::Newer) => Held::Refused("evidence/models.dev.json has a newer schema"),
            Err(Damage::Malformed) => Held::Refused("evidence/models.dev.json is damaged"),
        },
        Ok(SourceRead::Invalid(_)) => {
            Held::Refused("evidence/models.dev.json is not a regular file")
        }
        Ok(SourceRead::Unreadable(_)) => Held::Refused("evidence/models.dev.json is unreadable"),
        Err(_) => Held::Refused("evidence/models.dev.json is over its size limit"),
    }
}

/// Whether `dir` is there, as a real directory of mode 0700: never followed, never changed.
fn private(dir: &Path) -> Result<bool, &'static str> {
    match crate::store::node_meta(dir) {
        Ok(meta) if meta.is_dir() && meta.mode() & 0o777 == 0o700 => Ok(true),
        Ok(_) => Err(NOT_PRIVATE),
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("evidence/ is unreadable"),
    }
}

/// Where one refresh stands: what a test stops it at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// `evidence/` was not there.
    Missing,
    /// `evidence/` was made by this refresh.
    Created,
    /// The unlocked read found the attempt due, or no record.
    LooksDue,
    /// The state root is synced.
    RootSynced,
    /// The lock is held.
    Locked,
    /// The reservation is durable.
    Reserved,
    /// The GET returned.
    Answered,
}

/// The effects a test observes or fails; [`Disk`] is the product's.
pub(super) trait Io {
    /// Make the entries of `dir` durable.
    fn sync_dir(&self, dir: &Path) -> io::Result<()>;

    /// Make a staged file durable.
    fn sync_file(&self, file: &File) -> io::Result<()> {
        file.sync_all()
    }

    /// Put a staged file in place.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    /// The refresh reached `step`.
    fn at(&self, _step: Step) {}
}

/// The product's effects.
pub(super) struct Disk;

impl Io for Disk {
    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        sync_dir(dir)
    }
}

/// Make the entries of `dir` durable: open the directory and `fsync` it.
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: opens evidence/ or the state root, as a directory, to fsync it before a GET — see clippy.toml"
    )]
    let handle = File::open(dir)?;
    handle.sync_all()
}

/// What one refresh did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Refresh {
    /// Refused before any GET, and why.
    Refused(&'static str),
    /// Another process holds the lock.
    Busy,
    /// Not before this second.
    NotDue(i64),
    /// The reservation outlived its [`SEND_LIMIT`]: no GET, a spent attempt, and the next one
    /// not before this second.
    Late(i64),
    /// One GET was made.
    Asked {
        outcome: Outcome,
        /// Cells held after a result landed.
        cells: usize,
        /// Rows the adapter dropped: malformed, uncited, excluded.
        dropped: [usize; 3],
        next_due: i64,
        /// Whether the result reached the disk; the reservation stands when not.
        kept: bool,
    },
}

/// The time a refresh reads.
pub(super) struct Clock<'a> {
    /// The wall clock, since the epoch.
    pub(super) wall: &'a dyn Fn() -> Duration,
    /// A clock that never goes back, from any origin.
    pub(super) steady: &'a dyn Fn() -> Duration,
}

/// The second `at` is in.
fn second(at: Duration) -> i64 {
    i64::try_from(at.as_secs()).unwrap_or(i64::MAX)
}

/// The first whole second not before `at`.
fn second_after(at: Duration) -> i64 {
    second(at).saturating_add(i64::from(at.subsec_nanos() > 0))
}

/// Refresh the record under `root` from `endpoint` when due.
///
/// Order, each refusal before anything after it: the private directory, made when absent; the
/// unlocked record and its due time; the state root's sync; the zero-wait lock; the directory
/// again and whether it takes a file; the record and its due time again; the durable
/// reservation; the reservation's age by both clocks; `fetch`; the result.
pub(super) fn refresh_with(
    root: &Path,
    endpoint: &str,
    io: &dyn Io,
    clock: &Clock<'_>,
    fetch: impl FnOnce(Option<&str>) -> Result<Answer, Refused>,
) -> Refresh {
    let dir = root.join(DIR);
    if let Err(why) = settle_dir(&dir, io) {
        return Refresh::Refused(why);
    }
    if let Err(stop) = due_record(&dir, second((clock.wall)())) {
        return stop;
    }
    io.at(Step::LooksDue);
    // Always, not only after a creation: the name alone proves no durable entry.
    if io.sync_dir(root).is_err() {
        return Refresh::Refused("the state root could not be synced");
    }
    io.at(Step::RootSynced);
    let _lock = match crate::store::lock(&dir.join(LOCK), Duration::ZERO) {
        Ok(lock) => lock,
        Err(why) if why.kind() == io::ErrorKind::WouldBlock => return Refresh::Busy,
        Err(_) => return Refresh::Refused("the evidence lock could not be taken"),
    };
    io.at(Step::Locked);
    if private(&dir) != Ok(true) {
        return Refresh::Refused(NOT_PRIVATE);
    }
    if crate::store::prove_publishable(&dir).is_err() {
        return Refresh::Refused("evidence/ takes no new file");
    }
    let began = (clock.steady)();
    let at = (clock.wall)();
    let held = match due_record(&dir, second(at)) {
        Ok(held) => held,
        Err(stop) => return stop,
    };
    let reserved = reservation(held, at);
    if let Err(why) = reserve(&dir, &reserved, io) {
        return Refresh::Refused(why);
    }
    io.at(Step::Reserved);
    let validator = reserved
        .good_of(endpoint)
        .and_then(|good| good.etag.clone());
    // Both clocks: the wall one counts a suspended machine, the steady one survives a set-back.
    let steady = (clock.steady)().saturating_sub(began);
    let wall = (clock.wall)().saturating_sub(at);
    if wall.max(steady) > SEND_LIMIT {
        return Refresh::Late(reserved.next_due());
    }
    let answer = fetch(validator.as_deref());
    io.at(Step::Answered);
    let ended = (clock.wall)().max(at);
    let (record, dropped) = settled(reserved, endpoint, validator.as_deref(), answer, ended);
    let kept = publish(&dir, &record.render(), io).is_ok();
    Refresh::Asked {
        outcome: record.outcome,
        cells: record.good_of(endpoint).map_or(0, |good| good.cells.len()),
        dropped,
        next_due: record.next_due(),
        kept,
    }
}

/// `evidence/` as a private directory, made when absent.
fn settle_dir(dir: &Path, io: &dyn Io) -> Result<(), &'static str> {
    use std::os::unix::fs::DirBuilderExt as _;
    if private(dir)? {
        return Ok(());
    }
    io.at(Step::Missing);
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => io.at(Step::Created),
        Err(why) if why.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("evidence/ could not be made"),
    }
    private(dir)?.then_some(()).ok_or(NOT_PRIVATE)
}

/// The record held, when another attempt is due at `now`.
fn due_record(dir: &Path, now: i64) -> Result<Option<Record>, Refresh> {
    match read_record(dir) {
        Held::Absent => Ok(None),
        Held::Refused(why) => Err(Refresh::Refused(why)),
        Held::Record(record) if now < record.next_due() => Err(Refresh::NotDue(record.next_due())),
        Held::Record(record) => Ok(Some(*record)),
    }
}

/// `held` with one more attempt, spent at `at`.
fn reservation(held: Option<Record>, at: Duration) -> Record {
    let now = second(at);
    let (mut attempts, good) = held.map_or_else(
        || (Vec::new(), None),
        |record| (record.attempts, record.good),
    );
    attempts.retain(|at| now.saturating_sub(*at) < DAY);
    attempts.push(second_after(at).saturating_add(SEND_WINDOW));
    Record {
        attempt_at: now,
        completed_at: None,
        outcome: Outcome::Reserved,
        not_before: None,
        attempts,
        good,
    }
}

/// Make `record` durable, or authorize nothing.
fn reserve(dir: &Path, record: &Record, io: &dyn Io) -> Result<(), &'static str> {
    publish(dir, &record.render(), io)
        .map_err(|_| "the attempt could not be reserved in evidence/")?;
    io.sync_dir(dir)
        .map_err(|_| "evidence/ could not be synced, so the attempt is spent without a request")
}

/// Write the record: at most [`CAP`] bytes, 0600, whole, in a directory proved private again.
fn publish(dir: &Path, text: &str, io: &dyn Io) -> io::Result<()> {
    if text.len() > CAP || private(dir) != Ok(true) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    crate::store::publish_private_steps(
        &dir.join(RECORD),
        text.as_bytes(),
        |file| io.sync_file(file),
        |from, to| io.rename(from, to),
    )
}

/// `reserved` with its attempt ended at `ended` by `answer`, and the rows the adapter dropped.
fn settled(
    mut reserved: Record,
    endpoint: &str,
    validator: Option<&str>,
    answer: Result<Answer, Refused>,
    ended: Duration,
) -> (Record, [usize; 3]) {
    let last = second_after(ended);
    let ended = second(ended);
    reserved.completed_at = Some(ended);
    if let Some(sent) = reserved.attempts.last_mut() {
        *sent = last;
    }
    let mut record = reserved.clone();
    let failed = |failure, retry_after: Option<String>| {
        let mut record = reserved;
        record.outcome = Outcome::Failed(failure);
        if failure == Failure::Throttled {
            let asked = retry_after.and_then(|text| fetch::delay(&text, last));
            let wait = asked.unwrap_or(RETRY).clamp(RETRY, THROTTLE_MAX);
            record.not_before = Some(last.saturating_add(wait));
        }
        (record, [0; 3])
    };
    match answer {
        Err(refused) => failed(refused.failure, refused.retry_after),
        Ok(Answer::NotModified { etag }) => {
            let (Some(sent), Some(good)) = (validator, record.good.as_mut()) else {
                return failed(Failure::Status(304), None);
            };
            if etag.is_some_and(|etag| !fetch::same_etag(&etag, sent)) {
                return failed(Failure::Malformed, None);
            }
            good.fetched_at = ended;
            record.outcome = Outcome::NotModified;
            (record, [0; 3])
        }
        Ok(Answer::Body { body, etag }) => {
            let parsed = match modelsdev::parse(&body) {
                Ok(parsed) => parsed,
                Err(modelsdev::Refusal::Malformed) => return failed(Failure::Malformed, None),
                Err(modelsdev::Refusal::TooLarge) => return failed(Failure::TooLarge, None),
            };
            record.outcome = Outcome::Ok;
            record.good = Some(Good {
                url: endpoint.to_owned(),
                etag,
                sha256: crate::install::sha256_hex(&body),
                fetched_at: ended,
                cells: parsed.cells,
            });
            if record.render().len() > RESULT_CAP {
                return failed(Failure::TooLarge, None);
            }
            (record, [parsed.malformed, parsed.uncited, parsed.excluded])
        }
    }
}

#[cfg(test)]
mod driver_tests;
