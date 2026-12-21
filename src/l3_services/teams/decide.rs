//! The DECIDE openings of the orchestrator's board: which opening is new, the
//! durable told set that makes each post once, and the proof that the board
//! history is whole enough to say so.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io;
use std::path::Path;

use super::Worker;
use super::outbound::{OutboundNotice, PostOutcome, PostRequest, Settlement, Target};
use crate::desk::{Id, Section};
use crate::deskcheck::answered::{self, Audit};
use crate::telegram::routing::{RunningSession, Seat};

/// The told set of DECIDE keys, under the bridge state root.
pub(super) const TOLD_NAME: &str = "decide-told";

const TOLD_TAG: &str = "ae-teams-decide-told-v1";

/// A state file that exists and is not what its writer writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Damage;

/// The keys already posted, under one generation of one target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Told {
    pub(crate) generation: u64,
    pub(crate) keys: BTreeSet<String>,
}

/// The exact text of `told` for the target `digest`.
pub(super) fn render_told(digest: &str, told: &Told) -> String {
    let mut text = format!("{TOLD_TAG} {digest} {}\n", told.generation);
    for key in &told.keys {
        let _ = writeln!(text, "{key}");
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

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether `key` is exactly `<session id>:<item>:<second>:<hash>:<ordinal>`.
pub(super) fn is_key(key: &str) -> bool {
    let parts: Vec<&str> = key.split(':').collect();
    let [session, item, second, hash, ordinal] = parts.as_slice() else {
        return false;
    };
    let session_ok = !session.is_empty()
        && session
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) || byte == b'-');
    let item_ok = item
        .strip_prefix('D')
        .is_some_and(|rest| number(rest).is_some_and(|n| (1..=99).contains(&n)));
    session_ok
        && item_ok
        && number(second).is_some()
        && is_hex(hash, 16)
        && number(ordinal).is_some()
}

/// The told set `text` holds for the target `digest`; `None` for any other shape.
pub(super) fn parse_told(text: &str, digest: &str) -> Option<Told> {
    let body = text.strip_suffix('\n')?;
    let mut lines = body.split('\n');
    let mut head = lines.next()?.split(' ');
    if head.next()? != TOLD_TAG || head.next()? != digest {
        return None;
    }
    let generation = number(head.next()?)?;
    if head.next().is_some() || generation == 0 {
        return None;
    }
    let mut keys = BTreeSet::new();
    for line in lines {
        if !is_key(line) || !keys.insert(line.to_owned()) {
            return None;
        }
    }
    Some(Told { generation, keys })
}

/// Read the told set: `Ok(None)` when absent.
pub(super) fn read_told(state: &Path, digest: &str) -> Result<Option<Told>, Damage> {
    match super::outbound::read_text(&state.join(TOLD_NAME)) {
        Ok(None) => Ok(None),
        Ok(Some(text)) => parse_told(&text, digest).map(Some).ok_or(Damage),
        Err(_) => Err(Damage),
    }
}

/// Write the told set.
///
/// # Errors
/// The durable write failed.
pub(super) fn write_told(state: &Path, digest: &str, told: &Told) -> io::Result<()> {
    super::outbound::write_text(&state.join(TOLD_NAME), &render_told(digest, told))
}

/// What settling one DECIDE intent did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DecideSettled {
    /// The key joined the told set.
    Told,
    /// Nothing is left to settle, and the state proves it: the key was told
    /// already, or the intent belongs to an older generation.
    Done,
    /// The state cannot prove either: an unfinished rebaseline, a missing or
    /// unreadable generation or told set. The settlement is tried again.
    Retry,
}

/// Settle one DECIDE intent: the key joins the told set, once, and only
/// while the intent's generation is the store's current one.
///
/// # Errors
/// The told set could not be written.
pub(crate) fn settle_decide(
    state: &Path,
    digest: &str,
    key: &str,
    generation: u64,
) -> io::Result<DecideSettled> {
    let Ok(current) = Target::new(state, digest).current(true) else {
        return Ok(DecideSettled::Retry);
    };
    if generation != current {
        return Ok(DecideSettled::Done);
    }
    let mut told = match read_told(state, digest) {
        Ok(Some(told)) => told,
        Ok(None) => Told {
            generation: current,
            keys: BTreeSet::new(),
        },
        Err(Damage) => return Ok(DecideSettled::Retry),
    };
    if told.generation != current {
        return Ok(DecideSettled::Retry);
    }
    if !told.keys.insert(key.to_owned()) {
        return Ok(DecideSettled::Done);
    }
    write_told(state, digest, &told)?;
    Ok(DecideSettled::Told)
}

// ─── reading the board ───────────────────────────────────────────────────

/// One DECIDE opening that may be posted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Opening {
    pub(super) key: String,
    pub(super) text: String,
}

/// What the board and its journal say of the DECIDE openings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Reading {
    /// The openings that may be posted, in board order.
    pub(super) openings: Vec<Opening>,
    /// The board changed without an audit event that explains it.
    pub(super) unexplained: bool,
    /// Openings (or the whole board) stay silent for trim evidence.
    pub(super) ambiguous: bool,
    /// When the board last changed, to tell a new condition from a repeat.
    pub(super) stamp: i64,
}

/// The journal or the board cannot be read whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Unreadable;

fn same_audit(left: &Audit, right: &Audit) -> bool {
    left.ts.epoch() == right.ts.epoch()
        && left.added == right.added
        && left.removed == right.removed
        && left.changed == right.changed
}

fn summary_hash(audit: &Audit) -> String {
    let mut words = String::new();
    for (sign, ids) in [
        ('+', &audit.added),
        ('-', &audit.removed),
        ('~', &audit.changed),
    ] {
        for id in ids {
            let _ = write!(words, "{sign}{id} ");
        }
    }
    super::outbound::line_hash(words.as_bytes())[..16].to_owned()
}

/// The key of the opening `audit` of `id` in the session `session_id`.
fn key_of(session_id: &str, id: Id, audit: &Audit, audits: &[Audit]) -> String {
    let ordinal = audits
        .iter()
        .take_while(|other| other.at < audit.at)
        .filter(|other| same_audit(other, audit))
        .count();
    format!(
        "{}:{id}:{}:{}:{ordinal}",
        session_id.to_ascii_lowercase(),
        audit.ts.epoch(),
        summary_hash(audit)
    )
}

fn trimmed(board: &crate::desk::Desk, audits: &[Audit]) -> bool {
    let missing_add = board
        .items
        .iter()
        .any(|item| !audits.iter().any(|audit| audit.added.contains(&item.id)));
    let cut_first = audits
        .first()
        .is_some_and(|first| !first.removed.is_empty() || !first.changed.is_empty());
    missing_add || cut_first
}

/// Read the DECIDE openings of the orchestrator session at `dir`, whose
/// incarnation is `session_id`.
///
/// # Errors
/// The journal is not whole, or the board is damaged.
pub(super) fn read(dir: &Path, session_id: &str) -> Result<Reading, Unreadable> {
    let (_, events) = crate::relay::strict_journal(dir).map_err(|_| Unreadable)?;
    let board = match crate::deskstore::read(dir) {
        Ok(Some(board)) => board,
        Ok(None) => return Ok(Reading::default()),
        Err(_) => return Err(Unreadable),
    };
    let stamp = board.updated.epoch();
    let audits = answered::audits(&events);
    let mut reading = Reading {
        stamp,
        ..Reading::default()
    };
    if answered::unexplained(&board, &audits).is_some() {
        reading.unexplained = true;
        return Ok(reading);
    }
    if audits
        .windows(2)
        .any(|pair| pair[1].ts.epoch() < pair[0].ts.epoch())
    {
        reading.ambiguous = true;
        return Ok(reading);
    }
    let trim = trimmed(&board, &audits);
    let oldest = audits.first().map(|audit| audit.ts.epoch());
    for item in board
        .items
        .iter()
        .filter(|item| item.id.section == Section::Decide)
    {
        let Some(opening) = answered::opening(&audits, item.id) else {
            reading.ambiguous = true;
            continue;
        };
        let removed_later = audits
            .iter()
            .any(|audit| audit.at > opening.at && audit.removed.contains(&item.id));
        if removed_later {
            continue;
        }
        if trim && Some(opening.ts.epoch()) <= oldest {
            reading.ambiguous = true;
            continue;
        }
        reading.openings.push(Opening {
            key: key_of(session_id, item.id, opening, &audits),
            text: format!("Decision {}: {}", item.id, item.text),
        });
    }
    Ok(reading)
}

/// The keys of every opening the board of the session at `dir` shows, for a
/// rebaseline: what is already open when the bridge starts anew is told.
///
/// # Errors
/// The journal is not whole, or the board is damaged.
pub(super) fn standing_keys(dir: &Path, session_id: &str) -> Result<BTreeSet<String>, Unreadable> {
    let (_, events) = crate::relay::strict_journal(dir).map_err(|_| Unreadable)?;
    let board = match crate::deskstore::read(dir) {
        Ok(Some(board)) => board,
        Ok(None) => return Ok(BTreeSet::new()),
        Err(_) => return Err(Unreadable),
    };
    let audits = answered::audits(&events);
    Ok(board
        .items
        .iter()
        .filter(|item| item.id.section == Section::Decide)
        .filter_map(|item| {
            answered::opening(&audits, item.id)
                .map(|opening| key_of(session_id, item.id, opening, &audits))
        })
        .collect())
}

// ─── posting ─────────────────────────────────────────────────────────────

/// What the DECIDE pump remembers between passes.
#[derive(Debug, Default)]
pub(super) struct Memory {
    streaks: BTreeMap<String, (u32, i64)>,
    unexplained_stamp: Option<i64>,
    ambiguous_stamp: Option<i64>,
}

/// What one DECIDE pass did.
#[derive(Debug, Default)]
pub(super) struct Report {
    pub(super) decided: usize,
    pub(super) owed: usize,
    pub(super) notices: Vec<OutboundNotice>,
    pub(super) ambiguous: u64,
    pub(super) unexplained: u64,
    pub(super) stopped: bool,
    pub(super) next_due: Option<u64>,
}

impl Report {
    fn due(&mut self, seconds: u64) {
        self.next_due = Some(self.next_due.map_or(seconds, |old| old.min(seconds)));
    }
}

/// What a DECIDE pass reads and writes.
#[derive(Debug)]
pub(super) struct Context<'a> {
    pub(super) state: &'a Path,
    pub(super) digest: &'a str,
    pub(super) generation: u64,
    pub(super) now: i64,
    pub(super) seat: &'a Seat,
    pub(super) running: &'a [RunningSession],
}

/// Post every DECIDE opening of the held orchestrator seat that the told set
/// does not hold, each once.
pub(super) fn pass(memory: &mut Memory, worker: &mut Worker, context: &Context<'_>) -> Report {
    let mut report = Report::default();
    let Seat::Held { dir, .. } = context.seat else {
        return report;
    };
    let Some(session) = context.running.iter().find(|session| &session.dir == dir) else {
        return report;
    };
    let told = match read_told(context.state, context.digest) {
        Ok(Some(told)) if told.generation == context.generation => told.keys,
        Ok(None) => BTreeSet::new(),
        Ok(Some(_)) | Err(Damage) => return report,
    };
    let Ok(reading) = read(dir, &session.session_id) else {
        return report;
    };
    if reading.unexplained {
        if memory.unexplained_stamp != Some(reading.stamp) {
            memory.unexplained_stamp = Some(reading.stamp);
            report.unexplained += 1;
            report.notices.push(OutboundNotice::DecideUnexplained);
        }
        return report;
    }
    if reading.ambiguous && memory.ambiguous_stamp != Some(reading.stamp) {
        memory.ambiguous_stamp = Some(reading.stamp);
        report.ambiguous += 1;
        report.notices.push(OutboundNotice::DecideAmbiguous);
    }
    for opening in reading
        .openings
        .iter()
        .filter(|opening| !told.contains(&opening.key))
    {
        let streak = memory
            .streaks
            .get(&opening.key)
            .copied()
            .unwrap_or_default();
        if streak.1 > context.now {
            report.owed += 1;
            report.due(u64::try_from(streak.1 - context.now).unwrap_or(1));
            continue;
        }
        let request = PostRequest {
            text: super::outbound::cut(&opening.text),
            settlement: Settlement::Decide {
                key: opening.key.clone(),
                generation: context.generation,
            },
        };
        match worker.post(context.now, request) {
            PostOutcome::Created => {
                memory.streaks.remove(&opening.key);
                report.decided += 1;
            }
            PostOutcome::Waiting { resend_in } => {
                report.owed += 1;
                if let Some(seconds) = resend_in {
                    report.due(seconds);
                }
            }
            PostOutcome::NotSent | PostOutcome::Ambiguous => {
                let failures = streak.0.saturating_add(1);
                let delay = crate::telegram::backoff_delay(failures).as_secs().max(1);
                let retry = context
                    .now
                    .saturating_add(i64::try_from(delay).unwrap_or(1));
                memory
                    .streaks
                    .insert(opening.key.clone(), (failures, retry));
                report.owed += 1;
                report.due(delay);
            }
            PostOutcome::Blocked { retry_in } => {
                report.stopped = true;
                report.owed += 1;
                if let Some(seconds) = retry_in {
                    report.due(seconds);
                }
                break;
            }
        }
    }
    report
}

#[cfg(test)]
mod tests;
