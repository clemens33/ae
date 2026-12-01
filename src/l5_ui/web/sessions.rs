//! The sign-ins one state root keeps across a restart of `ae web`:
//! `<root>/web/sessions`, one line of header and at most
//! [`super::auth::SESSIONS_MAX`] fixed-width records, least recently used
//! first.
//!
//! A record names a browser session by its verifier, the HMAC of the session
//! secret under a constant domain key ([`super::auth::Auth`] makes and checks
//! it), and the wall second of its last use. The secret has 256 random bits,
//! so nothing here lets a reader sign in: no bearer and no listener key is
//! ever stored. [`decode`] fails closed: one byte out of shape refuses the
//! whole file, and no message carries a byte of it.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::auth::{self, Session, hex};
use super::nonce::unhex;
use crate::store::private::{Failed, PrivateDir, Refusal};

/// The file's name in the state root's `web` directory.
pub(crate) const FILE: &str = "sessions";
/// The first line of every file.
const HEADER: &[u8] = b"ae-web-sessions 1\n";
/// The bytes of a record: a verifier, one space, ten digits and a newline.
const RECORD: usize = 64 + 1 + 10 + 1;
/// The most bytes a file takes: the header and eight records.
pub const CAP: usize = HEADER.len() + auth::SESSIONS_MAX * RECORD;
/// The latest wall second ten digits spell.
const LATEST: u64 = 9_999_999_999;

/// One kept session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The verifier of the session secret: 32 bytes.
    pub verifier: Vec<u8>,
    /// The wall second of its last use, rounded down.
    pub used: u64,
}

/// Why bytes are no record file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused(pub &'static str);

/// The sessions `bytes` record, least recently used first.
///
/// # Errors
///
/// [`Refused`] for anything but one whole, well-formed file of at most [`CAP`]
/// bytes.
pub fn decode(bytes: &[u8]) -> Result<Vec<Record>, Refused> {
    if bytes.len() > CAP {
        return Err(Refused("is over 626 bytes"));
    }
    let body = bytes.strip_prefix(HEADER).ok_or(Refused("has no header"))?;
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let lines = body
        .strip_suffix(b"\n")
        .ok_or(Refused("its last line is not whole"))?;
    let mut seen = BTreeSet::new();
    let mut records = Vec::new();
    for line in lines.split(|byte| *byte == b'\n') {
        let record = record(line).ok_or(Refused("has a record out of shape"))?;
        if !seen.insert(record.verifier.clone()) {
            return Err(Refused("has a repeated record"));
        }
        records.push(record);
    }
    Ok(records)
}

/// The record on one line: 64 lowercase hex digits, one space and ten digits.
fn record(line: &[u8]) -> Option<Record> {
    let line = std::str::from_utf8(line).ok()?;
    let (verifier, used) = line.split_once(' ')?;
    if !auth::is_hex(verifier, 64)
        || used.len() != 10
        || !used.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some(Record {
        verifier: unhex(verifier)?,
        used: used.parse().ok()?,
    })
}

/// The file of `records`: what [`decode`] reads back, given at most eight of
/// them with 32-byte verifiers that differ.
#[must_use]
pub fn encode(records: &[Record]) -> Vec<u8> {
    let mut out = HEADER.to_vec();
    for record in records {
        let used = record.used.min(LATEST);
        out.extend_from_slice(format!("{} {used:010}\n", hex(&record.verifier)).as_bytes());
    }
    out
}

/// The sessions as the listener restores them: a record used 12 hours ago or
/// more is gone, and one from the future is dropped. Ages are rounded up, so
/// a restored session never outlives its own last use.
#[must_use]
pub(crate) fn restore(records: Vec<Record>, now: u64) -> Vec<Session> {
    records
        .into_iter()
        .filter(|record| record.used <= now)
        .map(|record| Session {
            tag: record.verifier,
            idle: Duration::from_secs((now - record.used).saturating_add(1)),
        })
        .filter(|session| session.idle < auth::IDLE)
        .collect()
}

/// The records of `sessions` at wall second `now`: each stamp rounded down, so
/// the reloaded session never outlives its last use.
fn records(sessions: &[Session], now: u64) -> Vec<Record> {
    sessions
        .iter()
        .map(|session| {
            let idle = session.idle.as_secs() + u64::from(session.idle.subsec_nanos() > 0);
            Record {
                verifier: session.tag.clone(),
                used: now.saturating_sub(idle),
            }
        })
        .collect()
}

/// Whether a set of sessions was recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Commit {
    /// On disk, durable.
    Kept,
    /// Not recorded, and the old file is proven gone, so nothing old comes
    /// back: the sessions live in memory until the listener ends.
    MemoryOnly,
}

/// The record file of one running listener.
pub(crate) struct Store {
    dir: PrivateDir,
    /// Where a line for the terminal goes.
    say: Arc<dyn Fn(&str) + Send + Sync>,
    /// Whether this process said that sign-ins are not kept.
    told: AtomicBool,
}

impl Store {
    pub(crate) fn new(dir: PrivateDir, say: Arc<dyn Fn(&str) + Send + Sync>) -> Self {
        Self {
            dir,
            say,
            told: AtomicBool::new(false),
        }
    }

    /// The kept records, oldest use first; none when no file is there.
    ///
    /// # Errors
    ///
    /// [`Refusal`] for a file that is not trusted or not whole.
    pub(crate) fn load(&self) -> Result<Vec<Record>, Refusal> {
        let cap = u64::try_from(CAP).unwrap_or(u64::MAX);
        let Some(bytes) = self.dir.read(FILE, cap)? else {
            return Ok(Vec::new());
        };
        decode(&bytes).map_err(|why| Refusal::new(&self.dir.file(FILE), why.0))
    }

    /// Forget every kept session, proven.
    ///
    /// # Errors
    ///
    /// [`Failed`] for the step that failed; the file may be gone.
    pub(crate) fn forget(&self) -> Result<(), Failed> {
        self.dir.remove(FILE)
    }

    /// Record exactly `sessions`. A file that cannot be written must not stay
    /// behind with sessions that are no longer these: it is removed, and only
    /// a proven removal lets the sessions live in memory.
    ///
    /// # Errors
    ///
    /// The failed write when the old file cannot be proven gone either.
    pub(crate) fn commit(&self, sessions: &[Session], now: u64) -> Result<Commit, Failed> {
        let Err(failed) = self.dir.publish(FILE, &encode(&records(sessions, now))) else {
            return Ok(Commit::Kept);
        };
        if self.forget().is_err() {
            (self.say)(&format!("ae web: sign-in refused: {failed}"));
            return Err(failed);
        }
        self.not_kept(&failed);
        Ok(Commit::MemoryOnly)
    }

    /// Record the uses of `sessions`. Only uses moved since the last proven
    /// write, so a failed one leaves earlier stamps at worst, and none of the
    /// sessions on disk is one that a proven eviction removed.
    ///
    /// # Errors
    ///
    /// The failed write, told once per process.
    pub(crate) fn checkpoint(&self, sessions: &[Session], now: u64) -> Result<(), Failed> {
        self.dir
            .publish(FILE, &encode(&records(sessions, now)))
            .inspect_err(|failed| self.not_kept(failed))
    }

    fn not_kept(&self, failed: &Failed) {
        if !self.told.swap(true, Ordering::SeqCst) {
            (self.say)(&format!("ae web: sign-ins are not kept: {failed}"));
        }
    }
}

#[cfg(test)]
mod tests;
