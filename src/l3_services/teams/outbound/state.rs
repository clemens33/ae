//! The outbound state files: the generation and rebaseline marker in a
//! target's provenance store, the tagged per-session cursor, and the durable
//! counters. Each reader accepts only the exact text its writer writes.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use super::files::{self, Damage};
use crate::store;

/// The generation counter of a target, in its provenance store.
pub(in crate::l3_services::teams) const GEN_FILE: &str = "outbound-gen";
/// The marker an interrupted rebaseline leaves in the provenance store.
pub(in crate::l3_services::teams) const PENDING_FILE: &str = "rebaseline-pending";
/// The durable counters, under the bridge state root.
pub(in crate::l3_services::teams) const STATUS_FILE: &str = "outbound-status";

const GEN_TAG: &str = "ae-teams-outbound-gen-v1";
const PENDING_TAG: &str = "ae-teams-rebaseline-v1";
const CURSOR_TAG: &str = "ae-teams-outbound-v1";
const STATUS_TAG: &str = "ae-teams-outbound-status-v1";

/// The most `settled` lines a cursor keeps.
pub(in crate::l3_services::teams) const MAX_SETTLED: usize = 16;

/// The provenance store of one target.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    dir: PathBuf,
}

impl Target {
    /// The store of `digest` under the bridge state root `state`.
    pub(crate) fn new(state: &Path, digest: &str) -> Self {
        Self {
            dir: state.join("targets").join(digest),
        }
    }

    pub(in crate::l3_services::teams) fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub(in crate::l3_services::teams) fn exists(&self) -> bool {
        files::is_dir(&self.dir)
    }

    /// Whether an interrupted rebaseline left its marker.
    pub(crate) fn pending(&self) -> bool {
        files::occupied(&self.file(PENDING_FILE))
    }

    /// The generation on disk: `None` when absent. Zero is never a generation.
    pub(in crate::l3_services::teams) fn read_generation(&self) -> Result<Option<u64>, Damage> {
        match files::read_text(&self.file(GEN_FILE))? {
            None => Ok(None),
            Some(text) => parse_counter(&text, GEN_TAG)
                .filter(|generation| *generation >= 1)
                .map(Some)
                .ok_or(Damage),
        }
    }

    /// The generation the rebaseline marker names: `None` when there is none.
    pub(in crate::l3_services::teams) fn read_pending(&self) -> Result<Option<u64>, Damage> {
        match files::read_text(&self.file(PENDING_FILE))? {
            None => Ok(None),
            Some(text) => parse_counter(&text, PENDING_TAG)
                .filter(|generation| *generation >= 1)
                .map(Some)
                .ok_or(Damage),
        }
    }

    /// The current generation, proving the store sound: refused while a
    /// rebaseline is interrupted, and an absent file is damage once any
    /// progress exists.
    pub(in crate::l3_services::teams) fn current(&self, progress: bool) -> Result<u64, Damage> {
        if self.pending() {
            return Err(Damage);
        }
        match self.read_generation()? {
            Some(generation) => Ok(generation),
            None if progress => Err(Damage),
            None => Ok(1),
        }
    }

    /// The current generation, making the file when none exists yet.
    pub(in crate::l3_services::teams) fn ensure(&self, progress: bool) -> Result<u64, EnsureError> {
        let generation = self
            .current(progress)
            .map_err(|Damage| EnsureError::Damaged)?;
        if self
            .read_generation()
            .map_err(|Damage| EnsureError::Damaged)?
            .is_none()
        {
            if !self.exists() {
                return Err(EnsureError::Io);
            }
            files::write(&self.file(GEN_FILE), &render_counter(GEN_TAG, generation))
                .map_err(|_| EnsureError::Io)?;
        }
        Ok(generation)
    }

    /// Make `generation` the durable generation.
    pub(in crate::l3_services::teams) fn set_generation(
        &self,
        generation: u64,
    ) -> Result<(), EnsureError> {
        if !self.exists() {
            return Err(EnsureError::Io);
        }
        files::write(&self.file(GEN_FILE), &render_counter(GEN_TAG, generation))
            .map_err(|_| EnsureError::Io)
    }

    /// Write the rebaseline marker.
    pub(in crate::l3_services::teams) fn mark_pending(&self, generation: u64) -> io::Result<()> {
        files::write(
            &self.file(PENDING_FILE),
            &render_counter(PENDING_TAG, generation),
        )
    }

    /// Clear the rebaseline marker.
    pub(in crate::l3_services::teams) fn clear_pending(&self) -> io::Result<()> {
        files::remove(&self.file(PENDING_FILE))
    }
}

/// Why the generation could not be proved or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::l3_services::teams) enum EnsureError {
    Damaged,
    Io,
}

fn render_counter(tag: &str, value: u64) -> String {
    format!("{tag} {value}\n")
}

fn parse_counter(text: &str, tag: &str) -> Option<u64> {
    let line = text.strip_suffix('\n')?;
    let (head, digits) = line.split_once(' ')?;
    if head != tag {
        return None;
    }
    number(digits)
}

// ─── the durable counters ────────────────────────────────────────────────

/// The count of rows sent without a skip because equal lines were ambiguous.
pub(in crate::l3_services::teams) fn read_ambiguous(state: &Path) -> Result<u64, Damage> {
    match files::read_text(&state.join(STATUS_FILE))? {
        None => Ok(0),
        Some(text) => parse_counter(&text, STATUS_TAG).ok_or(Damage),
    }
}

/// Persist the count of ambiguous rows.
pub(in crate::l3_services::teams) fn write_ambiguous(state: &Path, count: u64) -> io::Result<()> {
    files::write(&state.join(STATUS_FILE), &render_counter(STATUS_TAG, count))
}

// ─── the tagged cursor ───────────────────────────────────────────────────

/// A row the late settlement of an old incarnation of the log recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settled {
    pub(crate) hash: String,
    pub(crate) inode: u64,
    pub(crate) start: u64,
}

/// One session's durable outbound position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) generation: u64,
    pub(crate) inode: u64,
    pub(crate) offset: u64,
    /// The hash of the last settled raw line.
    pub(crate) anchor: Option<String>,
    pub(crate) settled: Vec<Settled>,
}

/// What the cursor file of a session is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CursorRead {
    Absent,
    Valid(Cursor),
    /// Present and not this target's tagged cursor.
    Refused,
}

/// The exact text of `cursor` for the target `digest`.
pub(in crate::l3_services::teams) fn render_cursor(digest: &str, cursor: &Cursor) -> String {
    let anchor = cursor.anchor.as_deref().unwrap_or("-");
    let mut text = format!(
        "{CURSOR_TAG} {digest} {} {} {} {anchor}\n",
        cursor.generation, cursor.inode, cursor.offset
    );
    for row in &cursor.settled {
        let _ = writeln!(text, "settled {} {}:{}", row.hash, row.inode, row.start);
    }
    text
}

fn number(text: &str) -> Option<u64> {
    if text.is_empty() || (text.starts_with('0') && text != "0") {
        return None;
    }
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn parse_settled(line: &str) -> Option<Settled> {
    let mut words = line.split(' ');
    if words.next()? != "settled" {
        return None;
    }
    let hash = words.next()?;
    let place = words.next()?;
    if words.next().is_some() || !files::is_digest(hash) {
        return None;
    }
    let (inode, start) = place.split_once(':')?;
    Some(Settled {
        hash: hash.to_owned(),
        inode: number(inode)?,
        start: number(start)?,
    })
}

/// The cursor `text` holds for the target `digest`; `None` for any other shape.
pub(in crate::l3_services::teams) fn parse_cursor(text: &str, digest: &str) -> Option<Cursor> {
    let body = text.strip_suffix('\n')?;
    let mut lines = body.split('\n');
    let head = lines.next()?;
    let mut words = head.split(' ');
    if words.next()? != CURSOR_TAG || words.next()? != digest {
        return None;
    }
    let generation = number(words.next()?)?;
    let inode = number(words.next()?)?;
    let offset = number(words.next()?)?;
    let anchor = match words.next()? {
        "-" => None,
        hash if files::is_digest(hash) => Some(hash.to_owned()),
        _ => return None,
    };
    if words.next().is_some() || generation == 0 {
        return None;
    }
    let settled: Vec<Settled> = lines.map(parse_settled).collect::<Option<_>>()?;
    if settled.len() > MAX_SETTLED {
        return None;
    }
    Some(Cursor {
        generation,
        inode,
        offset,
        anchor,
        settled,
    })
}

/// Whether the file at `path` is, or may be, a cursor of the target `digest`:
/// a cursor of another target is not a trace of this one, and a file that
/// cannot be read is treated as one.
pub(in crate::l3_services::teams) fn cursor_is_ours(path: &Path, digest: &str) -> bool {
    match files::read_text(path) {
        Ok(None) => false,
        Ok(Some(text)) => text.starts_with(&format!("{CURSOR_TAG} {digest} ")),
        Err(Damage) => true,
    }
}

/// Read the cursor at `path` for the target `digest`.
pub(crate) fn read_cursor(path: &Path, digest: &str) -> CursorRead {
    match files::read_text(path) {
        Ok(None) => CursorRead::Absent,
        Ok(Some(text)) => {
            parse_cursor(&text, digest).map_or(CursorRead::Refused, CursorRead::Valid)
        }
        Err(Damage) => CursorRead::Refused,
    }
}

/// Write `cursor` at `path` under its lock.
///
/// # Errors
/// The lock or the durable write failed.
pub(crate) fn write_cursor(path: &Path, digest: &str, cursor: &Cursor) -> io::Result<()> {
    let _held = store::lock(&store::lock_path(path), store::LOCK_WAIT)?;
    files::write(path, &render_cursor(digest, cursor))
}

/// Write `next` at `path` only when the cursor there still is `expected`
/// (`None` for no cursor at all), compared under the lock. `Ok(false)` when it
/// is not: another writer, a settlement or a rebaseline, got there first and
/// its cursor stays.
///
/// # Errors
/// The lock or the durable write failed.
pub(crate) fn swap_cursor(
    path: &Path,
    digest: &str,
    expected: Option<&Cursor>,
    next: &Cursor,
) -> io::Result<bool> {
    modify_cursor(path, digest, |read| {
        let same = match (read, expected) {
            (CursorRead::Absent, None) => true,
            (CursorRead::Valid(found), Some(expected)) => found == expected,
            _ => false,
        };
        same.then(|| next.clone())
    })
}

/// Read the cursor at `path` under its lock and let `change` decide the new
/// one: written when `change` returns one. `Ok(true)` when a write was made.
///
/// # Errors
/// The lock or the durable write failed.
pub(crate) fn modify_cursor(
    path: &Path,
    digest: &str,
    change: impl FnOnce(&CursorRead) -> Option<Cursor>,
) -> io::Result<bool> {
    let _held = store::lock(&store::lock_path(path), store::LOCK_WAIT)?;
    let current = read_cursor(path, digest);
    match change(&current) {
        Some(next) => {
            files::write(path, &render_cursor(digest, &next))?;
            Ok(true)
        }
        None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const HASH: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    fn sample() -> Cursor {
        Cursor {
            generation: 3,
            inode: 77,
            offset: 120,
            anchor: Some(HASH.to_owned()),
            settled: vec![Settled {
                hash: HASH.to_owned(),
                inode: 76,
                start: 40,
            }],
        }
    }

    #[test]
    fn a_cursor_reads_back_exactly_what_was_written() {
        let text = render_cursor(DIGEST, &sample());
        assert_eq!(parse_cursor(&text, DIGEST), Some(sample()));
    }

    #[test]
    fn a_cursor_of_another_digest_or_shape_is_refused() {
        let text = render_cursor(DIGEST, &sample());
        let other = DIGEST.replace('0', "1");
        assert_eq!(parse_cursor(&text, &other), None);
        assert_eq!(parse_cursor(text.trim_end(), DIGEST), None);
        assert_eq!(parse_cursor("ae-telegram-outbound-v1 5 9\n", DIGEST), None);
        assert_eq!(parse_cursor(&format!("{text}junk\n"), DIGEST), None);
        assert_eq!(parse_cursor(&text.replace(" 3 77", " 03 77"), DIGEST), None);
        assert_eq!(parse_cursor(&text.replace(" 3 77", " 0 77"), DIGEST), None);
    }

    #[test]
    fn more_than_sixteen_settled_lines_are_damage() {
        let mut cursor = sample();
        cursor.settled = (0..17)
            .map(|start| Settled {
                hash: HASH.to_owned(),
                inode: 1,
                start,
            })
            .collect();
        let text = render_cursor(DIGEST, &cursor);
        assert_eq!(parse_cursor(&text, DIGEST), None);
    }

    #[test]
    fn a_counter_is_one_tagged_decimal_line() {
        assert_eq!(parse_counter("t 4\n", "t"), Some(4));
        assert_eq!(parse_counter("t 04\n", "t"), None);
        assert_eq!(parse_counter("t 4", "t"), None);
        assert_eq!(parse_counter("u 4\n", "t"), None);
        assert_eq!(parse_counter("not-a-generation\n", GEN_TAG), None);
    }
}
