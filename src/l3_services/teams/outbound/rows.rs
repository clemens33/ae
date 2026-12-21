//! The row pump of one session: the lines of its event log that a human reads,
//! each sent as one post, the cursor moving past a line only when its post is
//! settled.

use std::collections::BTreeMap;
use std::io::{self, BufRead as _, BufReader, Read, Seek as _, SeekFrom};
use std::os::unix::fs::MetadataExt as _;
use std::path::PathBuf;

use super::echo;
use super::files;
use super::seam::{PostOutcome, PostRequest, RowOccurrence, RowSettlement, Settlement};
use super::state::{self, Cursor, CursorRead, Settled};
use super::{CURSOR_FILE, OutboundNotice};
use crate::teams::Worker;
use crate::telegram::routing::RunningSession;
use crate::telegram::{Echoes, Outbound, Wanted, Watch, backoff_delay, open_regular};

/// The most characters one post holds, the cut marker included.
const POST_CHARS: usize = 4000;
const MARKER: &str = "…(truncated)";
const MARKER_CHARS: usize = 12;
/// The most bytes of one log one pass reads from its position.
const TAIL_CAP: u64 = 4 * 1024 * 1024;
/// The most bytes one log line may hold when a log is scanned whole: a longer
/// line makes the proof of that scan impossible, and the scan refuses.
const LINE_CAP: usize = 1024 * 1024;

/// One session's failure streak.
#[derive(Debug, Clone, Copy, Default)]
struct Streak {
    failures: u32,
    retry_at: i64,
}

/// What the row pumps remember between passes.
#[derive(Debug, Default)]
pub(super) struct Memory {
    streaks: BTreeMap<PathBuf, Streak>,
}

/// What a pass knows before it reads a session.
#[derive(Debug)]
pub(super) struct Shared<'a> {
    pub(super) digest: &'a str,
    pub(super) generation: u64,
    pub(super) since: i64,
    pub(super) now: i64,
    pub(super) replies: crate::config::RelayReplies,
    pub(super) echoes: &'a Echoes,
    /// False reads only: the rate hold forbids any send, any write.
    pub(super) send: bool,
}

impl<'a> Shared<'a> {
    /// The same pass, reading only.
    pub(super) fn reading(&self) -> Shared<'a> {
        Shared {
            digest: self.digest,
            generation: self.generation,
            since: self.since,
            now: self.now,
            replies: self.replies,
            echoes: self.echoes,
            send: false,
        }
    }
}

/// What the pump of one pass made of its sessions.
#[derive(Debug, Default)]
pub(super) struct Tally {
    pub(super) delivered: usize,
    pub(super) skipped: usize,
    pub(super) stale: usize,
    pub(super) owed: usize,
    pub(super) notices: Vec<OutboundNotice>,
    pub(super) waiting: usize,
    pub(super) ambiguous: u64,
    /// Seconds until the earliest moment a stopped session may go on.
    pub(super) next_due: Option<u64>,
    /// No send may go out this pass.
    pub(super) stopped: bool,
}

impl Tally {
    fn due(&mut self, seconds: u64) {
        self.next_due = Some(self.next_due.map_or(seconds, |old| old.min(seconds)));
    }
}

/// The text of one post: whole, or cut once with its marker, never split.
pub(in crate::l3_services::teams) fn cut(text: &str) -> String {
    if text.chars().count() <= POST_CHARS {
        return text.to_owned();
    }
    let kept: String = text.chars().take(POST_CHARS - MARKER_CHARS).collect();
    format!("{kept}{MARKER}")
}

/// The complete lines in `bytes`, each with its newline.
fn complete_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    crate::event_text::complete_prefix(bytes).split_inclusive(|byte| *byte == b'\n')
}

/// Walk the complete lines of `reader`, at most `limit` bytes of it, calling
/// `each` with every line and the offset its newline ends at. A line that
/// ends the input without a newline is not complete and is never given. The
/// whole input is read in chunks, so no log size makes a proof partial.
/// Returns how many bytes were read, an incomplete last line included.
///
/// # Errors
/// A read failed, or a line is longer than [`LINE_CAP`]: no line past the cap
/// is ever given.
fn scan_lines<R: Read>(reader: R, limit: u64, mut each: impl FnMut(&[u8], u64)) -> io::Result<u64> {
    let mut buffered = BufReader::with_capacity(64 * 1024, reader.take(limit));
    let mut line: Vec<u8> = Vec::new();
    let mut offset = 0_u64;
    let mut read = 0_u64;
    loop {
        let chunk = buffered.fill_buf()?;
        if chunk.is_empty() {
            return Ok(read);
        }
        let used = chunk
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(chunk.len(), |at| at + 1);
        let ends = chunk[used - 1] == b'\n';
        line.extend_from_slice(&chunk[..used]);
        buffered.consume(used);
        read += used as u64;
        if line.len() > LINE_CAP {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        if ends {
            offset += line.len() as u64;
            each(&line, offset);
            line.clear();
        }
    }
}

/// [`scan_lines`] over a snapshot of exactly `length` bytes: a log that gives
/// fewer is an incomplete proof, as an incomplete last line is not.
///
/// # Errors
/// As [`scan_lines`], or the input ended before `length` bytes.
fn scan_exact<R: Read>(reader: R, length: u64, each: impl FnMut(&[u8], u64)) -> io::Result<()> {
    if scan_lines(reader, length, each)? == length {
        Ok(())
    } else {
        Err(io::Error::from(io::ErrorKind::UnexpectedEof))
    }
}

/// The end offset of the single line of `reader` (a snapshot of `length`
/// bytes) that hashes to `anchor`: `None` when there is none or more than one.
///
/// # Errors
/// The scan could not be completed.
fn find_anchor<R: Read>(reader: R, length: u64, anchor: &str) -> io::Result<Option<u64>> {
    let mut found = None;
    let mut twice = false;
    scan_exact(reader, length, |line, end| {
        if files::line_hash(line) == anchor {
            twice |= found.is_some();
            found = Some(end);
        }
    })?;
    Ok(found.filter(|_| !twice))
}

/// Where a session's scan begins in a log whose cursor does not apply: after
/// the one line the anchor names, or at the start. `None` when the log could
/// not be read through, so nothing may be proved from it.
fn reposition(file: &mut std::fs::File, length: u64, anchor: Option<&str>) -> Option<u64> {
    let Some(anchor) = anchor else {
        return Some(0);
    };
    file.seek(SeekFrom::Start(0)).ok()?;
    let found = find_anchor(&mut *file, length, anchor).ok()?;
    Some(found.unwrap_or(0))
}

/// Whether a walk goes on to the next line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Go,
    Stop,
}

/// What one session's walk shares with its helpers.
struct Run<'a, 'b> {
    memory: &'a mut Memory,
    worker: &'a mut Worker,
    shared: &'a Shared<'b>,
    tally: &'a mut Tally,
    outbound: &'a Outbound,
    session: &'a RunningSession,
    streak: Streak,
}

/// One session's position while its lines are walked.
struct Walk {
    cursor_path: PathBuf,
    session_id: String,
    inode: u64,
    start: u64,
    anchor: Option<String>,
    settled: Vec<Settled>,
    written: Option<Cursor>,
    owners: Vec<RowSettlement>,
    /// Where the lines this walk reads end, and where the log ends.
    window_end: u64,
    length: u64,
    log: PathBuf,
}

impl Walk {
    fn passed(&mut self, hash: String, end: u64) {
        self.anchor = Some(hash);
        self.start = end;
    }

    /// How many lines equal to `hash` the log holds beyond the lines this walk
    /// read. `None` when the log cannot be read through, which proves nothing.
    fn equal_past_window(&self, hash: &str) -> Option<usize> {
        if self.window_end >= self.length {
            return Some(0);
        }
        let (mut file, meta) = open_regular(&self.log).ok()?;
        if meta.ino() != self.inode {
            return None;
        }
        file.seek(SeekFrom::Start(self.window_end)).ok()?;
        let mut equal = 0;
        scan_exact(file, self.length - self.window_end, |line, _| {
            equal += usize::from(files::line_hash(line) == hash);
        })
        .ok()?;
        Some(equal)
    }

    /// A stopped walk owes its session once, when a row remains in `lines`.
    fn owe(run: &mut Run<'_, '_>, lines: &[&[u8]]) {
        run.tally.owed += owes(run.outbound, lines);
    }

    fn line(&mut self, run: &mut Run<'_, '_>, lines: &[&[u8]], index: usize) -> Flow {
        let line = lines[index];
        let end = self.start + line.len() as u64;
        let hash = files::line_hash(line);
        match run.outbound.wanted(line) {
            Wanted::Skip => {
                run.tally.skipped += 1;
                self.passed(hash, end);
                Flow::Go
            }
            Wanted::Stale => {
                run.tally.stale += 1;
                self.passed(hash, end);
                Flow::Go
            }
            Wanted::Send(text) => self.row(run, lines, index, &text),
        }
    }

    /// One row a human reads: skipped when its settled twin proves it was
    /// posted, otherwise posted and settled.
    fn row(&mut self, run: &mut Run<'_, '_>, lines: &[&[u8]], index: usize, text: &str) -> Flow {
        let end = self.start + lines[index].len() as u64;
        let hash = files::line_hash(lines[index]);
        if let Some(at) = self.settled.iter().position(|row| row.hash == hash) {
            self.settled.remove(at);
            let here = lines[index..]
                .iter()
                .filter(|other| files::line_hash(other) == hash)
                .count();
            // The proof covers the whole log: an equal line beyond the lines
            // read counts, and a log that cannot be read through proves nothing.
            if here == 1 && self.equal_past_window(&hash) == Some(0) {
                run.tally.skipped += 1;
                self.passed(hash, end);
                return Flow::Go;
            }
            run.tally.ambiguous += 1;
            run.tally.notices.push(OutboundNotice::RowAmbiguous {
                session: run.session.name.clone(),
            });
        }
        let old = self
            .owners
            .iter()
            .find(|owner| owner.line_hash == hash && owner.occurrence.inode != self.inode)
            .cloned();
        let row = old.clone().unwrap_or_else(|| RowSettlement {
            occurrence: RowOccurrence {
                meta_dir: run.session.dir.clone(),
                session_id: self.session_id.clone(),
                generation: run.shared.generation,
                inode: self.inode,
                start: self.start,
                end,
            },
            line_hash: hash.clone(),
        });
        if !self.write_header(run) {
            Self::owe(run, &lines[index..]);
            return Flow::Stop;
        }
        let request = PostRequest {
            text: cut(text),
            settlement: Settlement::Row(row),
        };
        match run.worker.post(run.shared.now, request) {
            PostOutcome::Created => self.created(run, lines, index, old.as_ref()),
            PostOutcome::Waiting { resend_in } => {
                run.tally.notices.push(OutboundNotice::RowWaiting {
                    session: run.session.name.clone(),
                });
                run.tally.waiting += 1;
                if let Some(seconds) = resend_in {
                    run.tally.due(seconds);
                }
                Self::owe(run, &lines[index..]);
                Flow::Stop
            }
            outcome @ (PostOutcome::NotSent | PostOutcome::Ambiguous) => {
                let failures = run.streak.failures.saturating_add(1);
                let delay = backoff_delay(failures).as_secs().max(1);
                let retry_at = run
                    .shared
                    .now
                    .saturating_add(i64::try_from(delay).unwrap_or(1));
                run.memory
                    .streaks
                    .insert(run.session.dir.clone(), Streak { failures, retry_at });
                run.tally.waiting += usize::from(outcome == PostOutcome::Ambiguous);
                run.tally.due(delay);
                Self::owe(run, &lines[index..]);
                Flow::Stop
            }
            PostOutcome::Blocked { retry_in } => {
                run.tally.stopped = true;
                if let Some(seconds) = retry_in {
                    run.tally.due(seconds);
                }
                Self::owe(run, &lines[index..]);
                Flow::Stop
            }
        }
    }

    /// Write the cursor at the start of the row about to be posted. `false`
    /// when it could not be written: nothing may be posted then.
    fn write_header(&mut self, run: &Run<'_, '_>) -> bool {
        let header = Cursor {
            generation: run.shared.generation,
            inode: self.inode,
            offset: self.start,
            anchor: self.anchor.clone(),
            settled: self.settled.clone(),
        };
        if self.written.as_ref() == Some(&header) {
            return true;
        }
        // Compared under the lock: a cursor that is not the one this walk last
        // saw belongs to another writer and stays.
        let swapped = state::swap_cursor(
            &self.cursor_path,
            run.shared.digest,
            self.written.as_ref(),
            &header,
        );
        if !matches!(swapped, Ok(true)) {
            return false;
        }
        self.written = Some(header);
        true
    }

    /// A post exists: learn what the settlement did to the cursor, and go on
    /// only when it proves this very row settled. A row posted for an owner of
    /// an earlier log (`old`) is proved by the marker the settlement recorded,
    /// and the walk consumes that marker here, once.
    fn created(
        &mut self,
        run: &mut Run<'_, '_>,
        lines: &[&[u8]],
        index: usize,
        old: Option<&RowSettlement>,
    ) -> Flow {
        run.memory.streaks.remove(&run.session.dir);
        run.tally.delivered += 1;
        let end = self.start + lines[index].len() as u64;
        let hash = files::line_hash(lines[index]);
        let cursor = match state::read_cursor(&self.cursor_path, run.shared.digest) {
            CursorRead::Valid(cursor) if cursor.generation == run.shared.generation => cursor,
            CursorRead::Valid(_) | CursorRead::Absent | CursorRead::Refused => {
                run.tally.owed += 1;
                return Flow::Stop;
            }
        };
        if let Some(old) = old {
            let marker = Settled {
                hash: old.line_hash.clone(),
                inode: old.occurrence.inode,
                start: old.occurrence.start,
            };
            // The settlement leaves the header the walk wrote as it was and adds
            // the marker: anything else is not the settlement of this row.
            let at_header = cursor.inode == self.inode
                && cursor.offset == self.start
                && cursor.anchor == self.anchor;
            let found = cursor.settled.iter().position(|row| *row == marker);
            let Some(at) = found.filter(|_| at_header) else {
                run.tally.owed += 1;
                return Flow::Stop;
            };
            self.settled.clone_from(&cursor.settled);
            self.settled.remove(at);
            // The owner is spent: a later equal line is a row of its own.
            self.owners.retain(|owner| owner != old);
        } else {
            if cursor.inode != self.inode
                || cursor.offset != end
                || cursor.anchor.as_deref() != Some(hash.as_str())
            {
                run.tally.owed += 1;
                return Flow::Stop;
            }
            self.settled.clone_from(&cursor.settled);
            self.anchor.clone_from(&cursor.anchor);
        }
        self.written = Some(cursor);
        self.passed(hash, end);
        Flow::Go
    }

    /// Write the position the walk reached, when it moved.
    fn finish(&self, run: &mut Run<'_, '_>, first_sight: bool) {
        let header = Cursor {
            generation: run.shared.generation,
            inode: self.inode,
            offset: self.start,
            anchor: self.anchor.clone(),
            settled: self.settled.clone(),
        };
        if self.written.as_ref() == Some(&header) || (first_sight && self.start == 0) {
            return;
        }
        let swapped = state::swap_cursor(
            &self.cursor_path,
            run.shared.digest,
            self.written.as_ref(),
            &header,
        );
        if !matches!(swapped, Ok(true)) {
            run.tally.owed += 1;
        }
    }
}

/// Whether a row post of the session waits for its resolution.
fn has_waiting(worker: &Worker, session: &RunningSession, shared: &Shared<'_>) -> bool {
    let id = session.session_id.to_ascii_lowercase();
    worker
        .row_owners(&session.dir, &id)
        .iter()
        .any(|owner| owner.occurrence.generation == shared.generation)
}

/// One when a row a human reads remains in `lines`, else none: a session owes
/// its next row, never each row behind it.
fn owes(outbound: &Outbound, lines: &[&[u8]]) -> usize {
    usize::from(
        lines
            .iter()
            .any(|line| matches!(outbound.wanted(line), Wanted::Send(_))),
    )
}

/// The open log of one session and the cursor that goes with it.
struct Opened {
    durable: Option<Cursor>,
    file: std::fs::File,
    inode: u64,
    length: u64,
}

fn open_session(
    session: &RunningSession,
    shared: &Shared<'_>,
    tally: &mut Tally,
) -> Option<Opened> {
    let durable = match state::read_cursor(&session.dir.join(CURSOR_FILE), shared.digest) {
        CursorRead::Absent => None,
        CursorRead::Valid(cursor) if cursor.generation == shared.generation => Some(cursor),
        CursorRead::Valid(_) | CursorRead::Refused => {
            tally.notices.push(OutboundNotice::CursorRefused {
                session: session.name.clone(),
            });
            return None;
        }
    };
    let (file, meta) = open_regular(&session.dir.join(crate::store::EVENTS)).ok()?;
    Some(Opened {
        durable,
        file,
        inode: meta.ino(),
        length: meta.len(),
    })
}

/// The classifier of one session: the Telegram row filter, tuned to the
/// session and to what this pass knows of the shared chat.
fn classifier(session: &RunningSession, replies_only: bool, shared: &Shared<'_>) -> Outbound {
    let mut outbound = Outbound::named(
        &session.dir,
        session.name.clone(),
        Watch {
            pair: session.pair.clone(),
            since: shared.since,
            echoes: std::sync::Arc::clone(shared.echoes),
        },
        CURSOR_FILE,
    );
    let replies = if session.meta_agent {
        shared.replies
    } else {
        crate::config::RelayReplies::Shown
    };
    outbound.tune(&session.pair, &session.session_id, replies_only, replies);
    outbound
}

/// Where this pass starts reading a session's log and the lines from there,
/// at most [`TAIL_CAP`] bytes: the start, the bytes, and where they end in the
/// log. `None` when nothing can be proved from the log (the session is owed).
fn window(opened: &mut Opened, tally: &mut Tally) -> Option<(u64, Vec<u8>, u64)> {
    let start = match &opened.durable {
        Some(cursor) if cursor.inode == opened.inode && cursor.offset <= opened.length => {
            cursor.offset
        }
        Some(cursor) => {
            let at = reposition(&mut opened.file, opened.length, cursor.anchor.as_deref());
            if at.is_none() {
                tally.owed += 1;
            }
            at?
        }
        None => 0,
    };
    let tail_end = opened.length.min(start.saturating_add(TAIL_CAP));
    let mut bytes = Vec::new();
    opened.file.seek(SeekFrom::Start(start)).ok()?;
    (&mut opened.file)
        .take(tail_end.saturating_sub(start))
        .read_to_end(&mut bytes)
        .ok()?;
    Some((start, bytes, tail_end))
}

/// One session's pump for one pass.
pub(super) fn pump(
    memory: &mut Memory,
    session: &RunningSession,
    replies_only: bool,
    worker: &mut Worker,
    shared: &Shared<'_>,
    tally: &mut Tally,
) {
    let streak = memory
        .streaks
        .get(&session.dir)
        .copied()
        .unwrap_or_default();
    if shared.send && streak.retry_at > shared.now {
        tally.owed += 1;
        tally.waiting += usize::from(has_waiting(worker, session, shared));
        tally.due(u64::try_from(streak.retry_at - shared.now).unwrap_or(1));
        return;
    }
    let Some(mut opened) = open_session(session, shared, tally) else {
        return;
    };
    let outbound = classifier(session, replies_only, shared);
    // The log length is fixed: any carried ask that landed before it is an
    // echo from here on, and one that cannot be looked up holds the session.
    let echo_ok = echo::observe(shared.echoes, session, &worker.carried()).is_ok();
    if !echo_ok {
        tally.notices.push(OutboundNotice::EchoUnreadable {
            session: session.name.clone(),
        });
    }
    let Some((start, bytes, tail_end)) = window(&mut opened, tally) else {
        return;
    };
    let lines: Vec<&[u8]> = complete_lines(&bytes).collect();
    let window_end = start + crate::event_text::complete_prefix(&bytes).len() as u64;
    if !echo_ok || !shared.send {
        // Lines past the window are unread: a session that shows no row in the
        // window may still owe one beyond it.
        let owed = owes(&outbound, &lines);
        tally.owed += if owed == 0 && opened.length > tail_end {
            1
        } else {
            owed
        };
        tally.waiting += usize::from(has_waiting(worker, session, shared));
        return;
    }
    let session_id = session.session_id.to_ascii_lowercase();
    let durable = opened.durable.as_ref();
    let mut walk = Walk {
        cursor_path: session.dir.join(CURSOR_FILE),
        owners: worker
            .row_owners(&session.dir, &session_id)
            .into_iter()
            .filter(|owner| owner.occurrence.generation == shared.generation)
            .collect(),
        session_id,
        inode: opened.inode,
        start,
        anchor: durable.and_then(|cursor| cursor.anchor.clone()),
        settled: durable
            .map(|cursor| cursor.settled.clone())
            .unwrap_or_default(),
        written: opened.durable.clone(),
        window_end,
        length: opened.length,
        log: session.dir.join(crate::store::EVENTS),
    };
    let mut run = Run {
        memory,
        worker,
        shared,
        tally,
        outbound: &outbound,
        session,
        streak,
    };
    for index in 0..lines.len() {
        if walk.line(&mut run, &lines, index) == Flow::Stop {
            return;
        }
    }
    walk.finish(&mut run, opened.durable.is_none());
    if opened.length > tail_end {
        run.tally.owed += 1;
    }
}

/// Where the log at `path` ends: its inode, the end of its last complete line and
/// that line's hash. `None` when there is no log yet.
///
/// # Errors
/// [`super::OutboundError::Io`] when the log is not a readable regular file.
pub(in crate::l3_services::teams) fn journal_end(
    path: &std::path::Path,
) -> Result<Option<(u64, u64, Option<String>)>, super::OutboundError> {
    let (mut file, meta) = match open_regular(path) {
        Ok(opened) => opened,
        Err(crate::telegram::NotRegular::Absent) => return Ok(None),
        Err(_) => return Err(super::OutboundError::Io),
    };
    let mut complete = 0;
    let mut anchor = None;
    scan_exact(&mut file, meta.len(), |line, end| {
        complete = end;
        anchor = Some(files::line_hash(line));
    })
    .map_err(|_| super::OutboundError::Io)?;
    Ok(Some((meta.ino(), complete, anchor)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_text_is_whole_and_a_long_one_is_cut_once_with_its_marker() {
        assert_eq!(cut("short"), "short");
        let exact: String = "a".repeat(POST_CHARS);
        assert_eq!(cut(&exact), exact);
        let long: String = "é".repeat(POST_CHARS + 50);
        let cut_text = cut(&long);
        assert_eq!(cut_text.chars().count(), POST_CHARS);
        assert!(cut_text.ends_with(MARKER));
        assert_eq!(MARKER.chars().count(), MARKER_CHARS);
    }

    #[test]
    fn an_anchor_resumes_only_after_exactly_one_matching_line() {
        let one = b"one\n";
        let two = b"two\n";
        let mut log = Vec::new();
        log.extend_from_slice(one);
        log.extend_from_slice(two);
        let hash = files::line_hash(two);
        let found =
            |log: &[u8], hash: &str| find_anchor(log, log.len() as u64, hash).expect("scan");
        assert_eq!(found(&log, &hash), Some(8));
        log.extend_from_slice(two);
        assert_eq!(found(&log, &hash), None);
        assert_eq!(found(&log, &files::line_hash(b"three\n")), None);
    }

    fn scanned(bytes: &[u8], limit: u64) -> io::Result<(Vec<u64>, usize)> {
        let mut ends = Vec::new();
        scan_lines(bytes, limit, |_, end| ends.push(end))?;
        let count = ends.len();
        Ok((ends, count))
    }

    #[test]
    fn a_scan_gives_complete_lines_only_and_stops_at_its_limit() {
        assert_eq!(scanned(b"a\nbb\nccc", u64::MAX).expect("scan").0, [2, 5]);
        assert_eq!(scanned(b"a\nbb\nccc\n", 5).expect("scan").0, [2, 5]);
        assert_eq!(scanned(b"a\nbb\nccc\n", 4).expect("scan").0, [2]);
        assert_eq!(scanned(b"", u64::MAX).expect("scan").1, 0);
    }

    #[test]
    fn a_scan_refuses_a_line_longer_than_the_cap_whole_or_not() {
        let long = vec![b'x'; LINE_CAP + 1];
        assert!(scanned(&long, u64::MAX).is_err());
        let mut ended = long;
        ended.push(b'\n');
        assert!(scanned(&ended, u64::MAX).is_err());
        let mut fits = vec![b'x'; LINE_CAP - 1];
        fits.push(b'\n');
        assert_eq!(scanned(&fits, u64::MAX).expect("scan").1, 1);
    }

    #[test]
    fn an_exact_scan_refuses_input_shorter_than_its_snapshot() {
        assert!(scan_exact(&b"a\nb\n"[..], 6, |_, _| {}).is_err());
        assert!(scan_exact(&b"a\nb\n"[..], 4, |_, _| {}).is_ok());
        // An unfinished last line is read whole and is not a short read.
        assert!(scan_exact(&b"a\nb"[..], 3, |_, _| {}).is_ok());
    }
}
