//! What the outbound pumps hand the send path, and how a settled post moves
//! the durable position. The send path owns the wire and the intent; this
//! module owns what a created post means for a row.

use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use super::files;
use super::state::{self, Cursor, CursorRead, MAX_SETTLED, Settled, Target};
use crate::telegram::open_regular;

/// The one occurrence of a log line a row post stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowOccurrence {
    /// The session meta directory that holds the log and the cursor.
    pub(crate) meta_dir: PathBuf,
    /// The incarnation the log belongs to, lowercase.
    pub(crate) session_id: String,
    /// The outbound generation the post was made under.
    pub(crate) generation: u64,
    /// The inode of the log the line was read from.
    pub(crate) inode: u64,
    /// The first byte of the line.
    pub(crate) start: u64,
    /// The byte after the line's newline.
    pub(crate) end: u64,
}

/// A row post's identity: where the line was and what it said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowSettlement {
    pub(crate) occurrence: RowOccurrence,
    /// The SHA-256 of the raw line, newline included.
    pub(crate) line_hash: String,
}

/// What a created post settles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Settlement {
    /// One log line of one session: the cursor moves past it.
    Row(RowSettlement),
    /// One DECIDE opening: its key joins the told set.
    Decide { key: String, generation: u64 },
}

/// One post the pumps ask the send path to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PostRequest {
    /// The text, already cut to what one post holds.
    pub(crate) text: String,
    pub(crate) settlement: Settlement,
}

/// What the send path made of one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PostOutcome {
    /// The post was created and settled.
    Created,
    /// An earlier post of this owner is unresolved. `resend_in` is the time
    /// left before the outbound-only resend, when there is one.
    Waiting { resend_in: Option<u64> },
    /// The gateway refused the post for good this time: nothing was created.
    NotSent,
    /// The post may or may not have been created.
    Ambiguous,
    /// No send may go out now. `retry_in` is the time left, when known.
    Blocked { retry_in: Option<u64> },
}

/// What settling one row did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowSettled {
    /// The cursor moved past the line.
    Advanced,
    /// The line was recorded for the ordered skip of a replaced log.
    Recorded,
    /// Nothing is left to settle, and the state proves it: another
    /// generation or incarnation, a cursor already past the line, a line
    /// that is not the row any more, a marker already recorded.
    Done,
    /// The state cannot prove either way: an unfinished rebaseline, an
    /// unreadable cursor or log, an unproven incarnation. The settlement is
    /// tried again.
    Retry,
}

/// The raw bytes `[start, end)` of the log at `path`, with the log's inode.
/// `None` when the log cannot be read.
fn read_span(path: &Path, start: u64, end: u64) -> Option<(u64, Vec<u8>)> {
    let (mut file, meta) = open_regular(path).ok()?;
    let inode = meta.ino();
    if end <= start || end > meta.len() {
        return Some((inode, Vec::new()));
    }
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    (&mut file).take(end - start).read_to_end(&mut bytes).ok()?;
    Some((inode, bytes))
}

/// The inode of the log of the session meta directory `meta_dir`, if there is one.
fn log_inode(meta_dir: &Path) -> Option<u64> {
    crate::store::node_meta(&meta_dir.join(crate::store::EVENTS))
        .ok()
        .filter(std::fs::Metadata::is_file)
        .map(|meta| meta.ino())
}

/// Whether `meta_dir` still holds the incarnation `wanted`.
enum Incarnation {
    Same,
    Other,
    Unknown,
}

fn incarnation(meta_dir: &Path, wanted: &str) -> Incarnation {
    match crate::store::node_meta(meta_dir) {
        Ok(_) => {}
        // Nothing of the incarnation is left to settle.
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Incarnation::Other,
        Err(_) => return Incarnation::Unknown,
    }
    let found = crate::meta::session_id_in(meta_dir).to_ascii_lowercase();
    if found.is_empty() {
        Incarnation::Unknown
    } else if found == wanted {
        Incarnation::Same
    } else {
        Incarnation::Other
    }
}

/// Settle one created row post against the cursor of its session.
///
/// The cursor moves only when this occurrence is the one it waits at, on the
/// log that is still there, and the bytes still hash to the row. A late
/// settlement of another log is recorded, never applied as a position. An
/// absent cursor is never made, and nothing is written for another
/// generation or another incarnation of the session directory.
///
/// # Errors
/// The cursor could not be locked or written.
pub(crate) fn settle_row(
    state: &Path,
    digest: &str,
    row: &RowSettlement,
) -> io::Result<RowSettled> {
    let Ok(generation) = Target::new(state, digest).current(true) else {
        return Ok(RowSettled::Retry);
    };
    let occurrence = &row.occurrence;
    if generation != occurrence.generation {
        return Ok(RowSettled::Done);
    }
    match incarnation(&occurrence.meta_dir, &occurrence.session_id) {
        Incarnation::Same => {}
        Incarnation::Other => return Ok(RowSettled::Done),
        Incarnation::Unknown => return Ok(RowSettled::Retry),
    }
    let path = occurrence.meta_dir.join(super::CURSOR_FILE);
    let current_inode = log_inode(&occurrence.meta_dir);
    let mut result = RowSettled::Retry;
    state::modify_cursor(&path, digest, |read| {
        // An absent cursor is neither made here nor proof of anything: the
        // settlement stays open until the pump or a rebaseline writes one.
        let CursorRead::Valid(cursor) = read else {
            return None;
        };
        if cursor.generation != generation {
            return None;
        }
        // The durable cursor itself may prove the row passed, whatever
        // became of the log since.
        if cursor.inode == occurrence.inode && cursor.offset >= occurrence.end {
            result = RowSettled::Done;
            return None;
        }
        let inode = current_inode?;
        if inode == occurrence.inode {
            if cursor.inode != occurrence.inode {
                return None;
            }
            if cursor.offset != occurrence.start {
                return None;
            }
            let log = occurrence.meta_dir.join(crate::store::EVENTS);
            let (opened, bytes) = read_span(&log, occurrence.start, occurrence.end)?;
            if opened != occurrence.inode {
                return None;
            }
            if files::line_hash(&bytes) != row.line_hash {
                result = RowSettled::Done;
                return None;
            }
            result = RowSettled::Advanced;
            return Some(Cursor {
                offset: occurrence.end,
                anchor: Some(row.line_hash.clone()),
                ..cursor.clone()
            });
        }
        let entry = Settled {
            hash: row.line_hash.clone(),
            inode: occurrence.inode,
            start: occurrence.start,
        };
        if cursor.settled.contains(&entry) {
            result = RowSettled::Done;
            return None;
        }
        let mut next = cursor.clone();
        next.settled.push(entry);
        if next.settled.len() > MAX_SETTLED {
            next.settled.remove(0);
        }
        result = RowSettled::Recorded;
        Some(next)
    })?;
    Ok(result)
}
