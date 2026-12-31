//! The board record in a session directory: read it and replace it.
//!
//! The pure grammar is [`crate::desk`]. This module owns the file
//! `desk-record` beside the session's other records. A reader never blocks and
//! never follows a link: the read goes through the capped, kind-checking read
//! of [`crate::store`], so a FIFO, a symlink, a directory or an oversize file
//! is refused by name. A set replaces the whole record under the
//! `desk-record.lock` writer lock, publishes it whole or not at all, and
//! journals exactly one `desk` event for a change: the ids it touched, never an
//! item's text. A set that changes nothing writes nothing and journals
//! nothing.

use std::fmt;
use std::io;
use std::path::Path;

use crate::desk::backlog::{self, Backlog};
use crate::desk::{self as record, Delta, Desk, Item, ParseError, RECORD_FILE, STORED_CAP};
use crate::relay::{Grant, Observed};
use crate::store::{self, SourceRead};
use crate::time::Timestamp;
use crate::tracked::{EventFields, event_line};

#[cfg(test)]
#[path = "desk/backlog_store_tests.rs"]
mod backlog_store_tests;
#[cfg(test)]
#[path = "desk/desk_admission_spec.rs"]
mod desk_admission_spec;
#[cfg(test)]
#[path = "desk/desk_empty_input_spec.rs"]
mod desk_empty_input_spec;
#[cfg(test)]
#[path = "desk/desk_store_repair_spec.rs"]
mod desk_store_repair_spec;
#[cfg(test)]
#[path = "desk/desk_store_spec.rs"]
mod desk_store_spec;
#[cfg(test)]
#[path = "desk/desk_sync_spec.rs"]
mod desk_sync_spec;
#[cfg(test)]
#[path = "desk/deskbl_backlog_store_spec.rs"]
mod deskbl_backlog_store_spec;
#[cfg(test)]
#[path = "desk/deskbl_store_pin_spec.rs"]
mod deskbl_store_pin_spec;
#[cfg(test)]
#[path = "desk/render_tests.rs"]
mod render_tests;
#[cfg(test)]
#[path = "desk/update_tests.rs"]
mod update_tests;

/// Why the record could not be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// Something other than a regular file stands at the record's path.
    NotRegular,
    /// The file is longer than the stored cap.
    TooLarge,
    /// The file exists and could not be read.
    Io(String),
    /// The file is no canonical record.
    Parse(ParseError),
}

impl fmt::Display for ReadError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRegular => out.write_str("not a regular file"),
            Self::TooLarge => write!(out, "larger than {STORED_CAP} bytes"),
            Self::Io(why) => write!(out, "unreadable: {why}"),
            Self::Parse(why) => write!(out, "{why}"),
        }
    }
}

/// The record in `dir`, or `None` when there is none. The file is opened only
/// when it is a regular file no longer than the stored cap.
///
/// # Errors
///
/// [`ReadError`]: a node of another kind, a file over the cap, a file that
/// could not be read, or text that is no canonical record. A damaged record
/// is never `None`: "no board" and "a damaged board" are different answers.
pub fn read(dir: &Path) -> Result<Option<Desk>, ReadError> {
    match store::read_capped_in(dir, RECORD_FILE, STORED_CAP as u64) {
        Err(store::Oversized) => Err(ReadError::TooLarge),
        Ok(SourceRead::Absent) => Ok(None),
        Ok(SourceRead::Invalid(_)) => Err(ReadError::NotRegular),
        Ok(SourceRead::Unreadable(why)) => Err(ReadError::Io(why)),
        Ok(SourceRead::Ready(bytes)) => record::parse(&bytes).map(Some).map_err(ReadError::Parse),
    }
}

/// The backlog in `dir`, or `None` when there is none: the sidecar
/// `desk-backlog`, read as [`read`] reads the board and never by any path that
/// reads the board. An older core never opens this file.
///
/// # Errors
///
/// [`ReadError`], as [`read`]: a file over the stored cap is reported as a
/// damaged record, because a set replaces both the same way.
pub fn read_backlog(dir: &Path) -> Result<Option<Backlog>, ReadError> {
    match store::read_capped_in(dir, backlog::RECORD_FILE, backlog::STORED_CAP as u64) {
        Err(store::Oversized) => Err(ReadError::Parse(ParseError {
            line: 0,
            why: "the record is longer than the stored cap",
        })),
        Ok(SourceRead::Absent) => Ok(None),
        Ok(SourceRead::Invalid(_)) => Err(ReadError::NotRegular),
        Ok(SourceRead::Unreadable(why)) => Err(ReadError::Io(why)),
        Ok(SourceRead::Ready(bytes)) => backlog::parse(&bytes).map(Some).map_err(ReadError::Parse),
    }
}

/// What a backlog set did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BacklogOutcome {
    /// The new items equal the stored ones: nothing was written or journaled,
    /// and the directory entry of the stored record was synced.
    Unchanged,
    /// The record was replaced.
    Changed {
        /// What differs from the record it replaced.
        delta: backlog::Delta,
        /// The items the new record holds.
        total: usize,
    },
}

/// What a set did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetOutcome {
    /// The new items equal the stored ones: nothing was written or journaled.
    Unchanged,
    /// The record was replaced.
    Changed {
        /// What differs from the record it replaced.
        delta: Delta,
        /// The items the new record holds.
        total: usize,
    },
}

/// Why a set did not complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetError {
    /// The writer lock could not be taken.
    Lock(String),
    /// What stands at the record's path cannot be replaced: not a regular
    /// file, or unreadable. A damaged or oversize regular file is replaced.
    Blocked(ReadError),
    /// The new record was not published: the old one stands.
    Write(String),
    /// The record is published, and its `desk` event is not.
    Event(String),
    /// The record is published, but its directory entry could not be synced and
    /// no `desk` event was written.
    Unsynced(String),
    /// The caller is no longer the orchestrator seat that was proved.
    Admission(String),
}

impl SetError {
    /// The one-line reason for stderr.
    #[must_use]
    pub fn message(&self) -> String {
        self.message_of("board")
    }

    /// [`Self::message`] for the record `what` names: `board` or `backlog`.
    fn message_of(&self, what: &str) -> String {
        match self {
            Self::Lock(why) => format!("the {what} is locked by another writer: {why}"),
            Self::Blocked(why) => format!("the stored {what} cannot be replaced: {why}"),
            Self::Write(why) => format!("the {what} was not written: {why}"),
            Self::Event(why) => {
                format!("the {what} was written but its event was not recorded: {why}")
            }
            Self::Unsynced(why) => format!("the {what} was written but not synced: {why}"),
            Self::Admission(why) => why.clone(),
        }
    }
}

impl fmt::Display for SetError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.message())
    }
}

/// Replace the record in `dir` with `items` when they differ from what stands,
/// journaling one `desk` event for `actor`.
///
/// The stored `updated` is `now`, or one second on when the replaced record
/// carries that second or the next, so a change shows as a later time and the
/// shown time never goes back.
///
/// # Errors
///
/// [`SetError`]: see its variants. A damaged record is replaced, never
/// refused: that is the repair path.
pub fn set(
    dir: &Path,
    items: Vec<Item>,
    now: Timestamp,
    actor: &str,
) -> Result<SetOutcome, SetError> {
    set_with_sync(dir, items, now, actor, sync_dir)
}

/// [`set`] with the directory sync injected: the one place a test can fail the
/// sync without a broken filesystem. `sync` runs at most once, with the
/// session directory and the writer lock held, after the new record is
/// visible and before the `desk` event.
pub(crate) fn set_with_sync(
    dir: &Path,
    items: Vec<Item>,
    now: Timestamp,
    actor: &str,
    sync: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<SetOutcome, SetError> {
    let held = lock_writer(dir)?;
    publish_locked(dir, items, now, actor, sync, &held)
}

/// Replace the backlog in `dir` with `drafts` when they differ from what
/// stands, journaling one `desk` event for `actor`, with the directory sync
/// injected. Only the seat-proved [`publish_backlog_admitted`] sets the backlog
/// in production; this is the test seam of its publish.
///
/// A backlog set takes the same writer lock as a board set and touches no
/// other file: `desk-record` is never opened, replaced or removed. An id the
/// stored backlog holds keeps its parked date, any other id gets `now`. `sync`
/// runs once with the session directory and the writer lock held, also when
/// nothing changed: an identical retry is how a writer whose first set ended
/// `UNCONFIRMED` learns the stored record is durable.
#[cfg(test)]
pub(crate) fn set_backlog_with_sync(
    dir: &Path,
    drafts: Vec<backlog::Draft>,
    now: Timestamp,
    actor: &str,
    sync: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<BacklogOutcome, SetError> {
    let held = lock_writer(dir)?;
    publish_backlog_locked(dir, drafts, now, actor, sync, &held)
}

/// The writer lock of one session's board, held until it is dropped. A
/// [`publish_locked`] takes it by reference, so no publish can run without it
/// and no path takes the lock twice.
pub(crate) struct DeskLock {
    _file: std::fs::File,
}

pub(crate) fn lock_writer(dir: &Path) -> Result<DeskLock, SetError> {
    let lock = store::lock_path(&dir.join(RECORD_FILE));
    store::lock(&lock, store::LOCK_WAIT)
        .map(|file| DeskLock { _file: file })
        .map_err(|why| SetError::Lock(why.to_string()))
}

/// Make the entry of a renamed record durable: fsync the session directory.
fn sync_dir(dir: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .read(true)
        .open(dir)
        .and_then(|directory| directory.sync_all())
}

/// The time a change is stamped with: `now`, except that a change replacing a
/// record stamped with `now` or one second ahead of it is stamped one second
/// ahead, so the first change in a second shows as later and a burst of changes
/// in that second never shows an earlier time than the one before. A replaced
/// time further ahead of the clock is not trusted: it would carry a future
/// date into the shown time. The tick is kept only while it is still a
/// canonical time.
fn next_update(now: Timestamp, replaced: Option<Timestamp>) -> Timestamp {
    let ahead = replaced.map(|at| at.epoch().saturating_sub(now.epoch()));
    if !matches!(ahead, Some(0 | 1)) {
        return now;
    }
    let tick = Timestamp::from_epoch(now.epoch().saturating_add(1));
    if Timestamp::parse(&tick.to_string()) == Some(tick) {
        tick
    } else {
        now
    }
}

/// [`set`] with the writer lock held by the caller: stage and sync the record,
/// rename it, sync the directory, then append the `desk` event. A failure
/// before the rename leaves the old record; a failed directory sync reports the
/// new record as published but unconfirmed and writes no event, so no event can
/// outlive a record that reverts on a crash.
fn publish_locked(
    dir: &Path,
    items: Vec<Item>,
    now: Timestamp,
    actor: &str,
    sync: impl FnOnce(&Path) -> io::Result<()>,
    _held: &DeskLock,
) -> Result<SetOutcome, SetError> {
    // Only a record that parses can equal the new items: a missing or
    // damaged one is replaced, an empty board included.
    let stored = read_replaceable_board(dir)?;
    let before: &[Item] = stored.as_ref().map_or(&[], |desk| desk.items.as_slice());
    let delta = record::diff(before, &items);
    if stored.is_some() && delta.is_empty() {
        return Ok(SetOutcome::Unchanged);
    }
    let updated = next_update(now, stored.as_ref().map(|desk| desk.updated));
    let total = items.len();
    let desk = Desk { updated, items };
    store::publish_private_in(dir, RECORD_FILE, &record::encode(&desk))
        .map_err(|why| SetError::Write(why.to_string()))?;
    sync(dir).map_err(|why| SetError::Unsynced(why.to_string()))?;
    let summary = record::summary(&delta, total);
    let fields = EventFields::new(
        now,
        actor,
        record::ACTION,
        "",
        "",
        "",
        "",
        "",
        "",
        &summary,
        "",
    );
    store::open(dir)
        .append_event(&event_line(&fields))
        .map_err(|why| SetError::Event(why.to_string()))?;
    Ok(SetOutcome::Changed { delta, total })
}

/// A backlog set with the writer lock held by the caller: stage and sync the
/// record, rename it, sync the directory, then append the `desk` event. A
/// failure before the rename leaves the old record. A failed directory sync
/// reports the new record as published but unconfirmed and writes no event.
/// A set that changes nothing writes nothing and journals nothing, and still
/// syncs the directory, so that an identical retry confirms the record.
fn publish_backlog_locked(
    dir: &Path,
    drafts: Vec<backlog::Draft>,
    now: Timestamp,
    actor: &str,
    sync: impl FnOnce(&Path) -> io::Result<()>,
    _held: &DeskLock,
) -> Result<BacklogOutcome, SetError> {
    // Only a record that parses can equal the new items: a missing or
    // damaged one is replaced, an empty backlog included.
    let stored = match read_backlog(dir) {
        Ok(found) => found,
        Err(ReadError::Parse(_) | ReadError::TooLarge) => None,
        Err(blocked) => return Err(SetError::Blocked(blocked)),
    };
    let before: &[backlog::Item] = stored.as_ref().map_or(&[], |kept| kept.items.as_slice());
    let items = backlog::stamp_owned(stored.as_ref(), drafts, now);
    let delta = backlog::diff(before, &items);
    if stored.is_some() && delta.is_empty() {
        sync(dir).map_err(|why| SetError::Unsynced(why.to_string()))?;
        return Ok(BacklogOutcome::Unchanged);
    }
    let total = items.len();
    let summary = backlog::summary(before, &items);
    store::publish_private_in(
        dir,
        backlog::RECORD_FILE,
        &backlog::encode(&Backlog { items }),
    )
    .map_err(|why| SetError::Write(why.to_string()))?;
    sync(dir).map_err(|why| SetError::Unsynced(why.to_string()))?;
    let fields = EventFields::new(
        now,
        actor,
        record::ACTION,
        "",
        "",
        "",
        "",
        "",
        "",
        &summary,
        "",
    );
    store::open(dir)
        .append_event(&event_line(&fields))
        .map_err(|why| SetError::Event(why.to_string()))?;
    Ok(BacklogOutcome::Changed { delta, total })
}

/// The grant of one reading of the calling pane for the board writer: the
/// helper of the caller's own session, held by that session's orchestrator
/// seat in its recorded main pane. The session is compared before the role, so
/// an ordinary caller never meets a pane fact.
fn writer_grant(dir: &Path, observed: Option<&Observed>) -> Result<Grant, &'static str> {
    let grant = Grant::of_observed(dir, observed)?;
    if grant.session_dir() != dir {
        return Err(
            "this is the desk helper of another session: run the helper of the session you are in",
        );
    }
    grant.dispatcher()?;
    Ok(grant)
}

/// A caller proved to be this session's orchestrator seat by ONE reading of
/// its pane. The helper takes it before it reads any input and hands it to
/// [`publish_admitted`], which proves the seat again under the writer lock and
/// refuses unless that is the same seat, so a launch that changes while the
/// input is read cannot publish the request made under the old one.
pub(crate) struct Admitted(Grant);

/// Prove the caller is this session's orchestrator seat, taking no lock and
/// reading no record: the helper asks it before it reads any input.
///
/// # Errors
///
/// [`SetError::Admission`] with the reason.
pub(crate) fn admit_caller(
    dir: &Path,
    observe: &mut impl FnMut() -> Option<Observed>,
) -> Result<Admitted, SetError> {
    writer_grant(dir, observe().as_ref())
        .map(Admitted)
        .map_err(|why| SetError::Admission(why.to_owned()))
}

/// A board set may repair a damaged regular record, but cannot replace an
/// unreadable record or a node of another kind.
fn read_replaceable_board(dir: &Path) -> Result<Option<Desk>, SetError> {
    match read(dir) {
        Ok(found) => Ok(found),
        Err(ReadError::Parse(_) | ReadError::TooLarge) => Ok(None),
        Err(blocked) => Err(SetError::Blocked(blocked)),
    }
}

/// Preflight the same caller and record checks as publication without taking
/// a writer lock. The real set must repeat these checks under its lock.
pub(crate) fn validate_admitted(
    dir: &Path,
    first: &Admitted,
    observe: &mut impl FnMut() -> Option<Observed>,
) -> Result<(), SetError> {
    prove_again(dir, first, observe)?;
    read_replaceable_board(dir).map(|_| ())
}

/// [`set`] for the helper: under the writer lock the caller is proved again,
/// the fresh proof must be the seat `first` proved, and the fresh proof names
/// the actor of the `desk` event.
///
/// # Errors
///
/// [`SetError`]: [`SetError::Admission`] when the fresh proof fails or the seat
/// is another since `first`, else as [`set`].
pub(crate) fn publish_admitted(
    dir: &Path,
    first: &Admitted,
    observe: &mut impl FnMut() -> Option<Observed>,
    items: Vec<Item>,
    now: Timestamp,
) -> Result<SetOutcome, SetError> {
    publish_admitted_with_sync(dir, first, observe, items, now, sync_dir)
}

/// [`publish_admitted`] with the directory sync injected, as
/// [`set_with_sync`]: the one guarded publisher the helper and the one-call
/// forms share.
pub(crate) fn publish_admitted_with_sync(
    dir: &Path,
    first: &Admitted,
    observe: &mut impl FnMut() -> Option<Observed>,
    items: Vec<Item>,
    now: Timestamp,
    sync: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<SetOutcome, SetError> {
    let held = lock_writer(dir)?;
    let second = prove_again(dir, first, observe)?;
    publish_locked(dir, items, now, second.actor(), sync, &held)
}

/// [`publish_admitted_with_sync`] for the backlog: the same two proofs and the
/// same writer lock, then [`set_backlog_with_sync`]'s publish.
pub(crate) fn publish_backlog_admitted_with_sync(
    dir: &Path,
    first: &Admitted,
    observe: &mut impl FnMut() -> Option<Observed>,
    drafts: Vec<backlog::Draft>,
    now: Timestamp,
    sync: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<BacklogOutcome, SetError> {
    let held = lock_writer(dir)?;
    let second = prove_again(dir, first, observe)?;
    publish_backlog_locked(dir, drafts, now, second.actor(), sync, &held)
}

/// [`publish_backlog_admitted_with_sync`] with the real directory sync.
pub(crate) fn publish_backlog_admitted(
    dir: &Path,
    first: &Admitted,
    observe: &mut impl FnMut() -> Option<Observed>,
    drafts: Vec<backlog::Draft>,
    now: Timestamp,
) -> Result<BacklogOutcome, SetError> {
    publish_backlog_admitted_with_sync(dir, first, observe, drafts, now, sync_dir)
}

/// The second proof of the caller, taken under the writer lock: it must be
/// the seat `first` proved.
fn prove_again(
    dir: &Path,
    first: &Admitted,
    observe: &mut impl FnMut() -> Option<Observed>,
) -> Result<Grant, SetError> {
    let second = writer_grant(dir, observe().as_ref())
        .map_err(|why| SetError::Admission(format!("the caller is unproven now: {why}")))?;
    if second != first.0 {
        return Err(SetError::Admission(String::from(
            "the seat changed while the board was set",
        )));
    }
    Ok(second)
}

/// The one-call form of [`admit_caller`] then [`publish_admitted`], for a
/// caller that already holds its input: two readings of the pane, one before
/// the lock and one under it.
///
/// # Errors
///
/// As [`publish_admitted`], or [`SetError::Admission`] when the first proof
/// fails.
#[cfg(test)]
pub(crate) fn admit_set(
    dir: &Path,
    observe: &mut impl FnMut() -> Option<Observed>,
    items: Vec<Item>,
    now: Timestamp,
) -> Result<SetOutcome, SetError> {
    admit_set_with_sync(dir, observe, items, now, sync_dir)
}

/// [`admit_set`] with the directory sync injected.
#[cfg(test)]
pub(crate) fn admit_set_with_sync(
    dir: &Path,
    observe: &mut impl FnMut() -> Option<Observed>,
    items: Vec<Item>,
    now: Timestamp,
    sync: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<SetOutcome, SetError> {
    let first = admit_caller(dir, observe)?;
    publish_admitted_with_sync(dir, &first, observe, items, now, sync)
}

/// What the helper prints and the status it exits with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// The exit status: 0 done, 1 nothing changed, 2 the board changed but the
    /// write is not whole.
    pub code: u8,
    /// What goes to stdout.
    pub stdout: String,
    /// What goes to stderr.
    pub stderr: String,
}

fn items_noun(total: usize) -> String {
    format!("{total} {}", if total == 1 { "item" } else { "items" })
}

/// What the end of a set reports: nothing changed, or the ids a change touched
/// and how many items the record now holds.
enum Done {
    Unchanged,
    Written { ids: String, total: usize },
}

/// The helper's words for the end of a set of `total` items. Every refusal
/// starts `desk set REFUSED` and changed nothing; the two exit-2 words start
/// `FAILED AFTER WRITE` and `UNCONFIRMED` and say the board DID change.
#[must_use]
pub fn render_set(result: &Result<SetOutcome, SetError>, total: usize) -> Rendered {
    let done = match result {
        Ok(SetOutcome::Unchanged) => Ok(Done::Unchanged),
        Ok(SetOutcome::Changed { delta, total }) => Ok(Done::Written {
            ids: record::change_ids(delta),
            total: *total,
        }),
        Err(error) => Err(error),
    };
    render_words(
        Words {
            word: "desk set",
            what: "board",
            unsynced: "was replaced",
        },
        done,
        total,
    )
}

/// [`render_set`] for `desk backlog set`: the same exit codes and the same
/// three words, after the helper's name `desk backlog set`. `UNCONFIRMED` also
/// answers an identical retry that wrote nothing, when its directory sync fails.
#[must_use]
pub fn render_backlog(result: &Result<BacklogOutcome, SetError>, total: usize) -> Rendered {
    let done = match result {
        Ok(BacklogOutcome::Unchanged) => Ok(Done::Unchanged),
        Ok(BacklogOutcome::Changed { delta, total }) => Ok(Done::Written {
            ids: backlog::change_ids(delta),
            total: *total,
        }),
        Err(error) => Err(error),
    };
    render_words(
        Words {
            word: "desk backlog set",
            what: "backlog",
            unsynced: "is stored",
        },
        done,
        total,
    )
}

/// The words one set verb speaks in: its helper name, the record it replaces
/// and what it says of that record when the directory sync fails. A backlog
/// retry that changes nothing can fail there too, so its record `is stored`
/// where a board set `was replaced`.
#[derive(Clone, Copy)]
struct Words<'a> {
    word: &'a str,
    what: &'a str,
    unsynced: &'a str,
}

fn render_words(words: Words<'_>, done: Result<Done, &SetError>, total: usize) -> Rendered {
    let Words {
        word,
        what,
        unsynced,
    } = words;
    let refused = |why: String| Rendered {
        code: 1,
        stdout: String::new(),
        stderr: format!("{word} REFUSED: {why}\n"),
    };
    match done {
        Ok(Done::Unchanged) => Rendered {
            code: 0,
            stdout: format!("{word}: unchanged ({})\n", items_noun(total)),
            stderr: String::new(),
        },
        Ok(Done::Written { ids, total }) => Rendered {
            code: 0,
            stdout: format!("{word}: {} written ({ids})\n", items_noun(total)),
            stderr: String::new(),
        },
        Err(error @ (SetError::Lock(_) | SetError::Blocked(_) | SetError::Write(_))) => {
            refused(error.message_of(what))
        }
        Err(SetError::Admission(why)) => refused(why.clone()),
        Err(SetError::Event(why)) => Rendered {
            code: 2,
            stdout: String::new(),
            stderr: format!(
                "{word} FAILED AFTER WRITE: the {what} was replaced ({}) and its journal event was not recorded (the detail says when the journal's state is unknown): {why}\n",
                items_noun(total)
            ),
        },
        Err(SetError::Unsynced(why)) => Rendered {
            code: 2,
            stdout: String::new(),
            stderr: format!(
                "{word} UNCONFIRMED: the {what} {unsynced} ({}) but its directory entry could not be synced, so it may not survive a crash, and no journal event was written: {why}\n",
                items_noun(total)
            ),
        },
    }
}
