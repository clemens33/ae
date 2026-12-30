//! File damage observed by readers. Keep the rendering decision out of the parsers.
use std::fmt::Write as _;
use std::path::Path;

use crate::events::{Drain, EventLog};

pub(crate) const ENCODING: &str = "not UTF-8 text";
pub(crate) const BAD_ID: &str = "session_id is not a UUID";
pub(crate) const ID_CR: &str = "session_id ends with a carriage return";

/// Only the first reason is shown, regardless of how many rows failed.
#[derive(Default)]
pub(crate) struct Damage {
    count: usize,
    line: usize,
    reason: String,
}

impl Damage {
    pub(crate) fn note(&mut self, line: usize, reason: &str) {
        if self.count == 0 {
            self.line = line;
            reason.clone_into(&mut self.reason);
        }
        self.count += 1;
    }

    /// The requests table needs only a count and the first line.
    pub(crate) fn unreadable(&mut self, line: usize) {
        self.note(line, "");
    }

    pub(crate) fn present(&self) -> bool {
        self.count > 0
    }

    pub(crate) fn warning(&self, path: &Path, unknown: bool) -> Option<String> {
        if !self.present() {
            return None;
        }
        let path = display_path(path);
        let effect = if unknown {
            "so states are unknown"
        } else {
            "the rest is used"
        };
        let place = if self.count == 1 {
            format!("1 damaged line in {path}:{}", self.line)
        } else {
            format!(
                "{} damaged lines in {path}:{} and later",
                self.count, self.line
            )
        };
        Some(format!("ae: warning: {place}, {effect}; run 'ae doctor'"))
    }

    pub(crate) fn detail(&self, path: &Path, last_start: Option<&str>) -> Option<String> {
        if !self.present() {
            return None;
        }
        let mut why = crate::event_text::display_cell(&self.reason, 120);
        if self.reason == ID_CR {
            why.push_str("; save the file with LF line endings");
        } else if self.reason == BAD_ID
            && let Some(id) = last_start
        {
            let _ = write!(why, "; the last start recorded {id}");
        }
        if self.count > 1 {
            let _ = write!(why, " (1 of {} damaged lines)", self.count);
        }
        Some(format!("{}:{}: {why}", display_path(path), self.line))
    }
}

/// Keep ordinary paths usable as printed, including quotes and backslashes.
pub(crate) fn display_path(path: &Path) -> String {
    let mut shown = String::new();
    for ch in path.to_string_lossy().chars() {
        if ch.is_control() {
            shown.extend(ch.escape_debug());
        } else {
            shown.push(ch);
        }
    }
    shown
}

pub(crate) fn memo(bytes: &[u8]) -> Damage {
    let mut damage = Damage::default();
    for (at, row) in crate::event_text::read_lines(bytes).into_iter().enumerate() {
        let Ok(line) = std::str::from_utf8(row) else {
            damage.note(at + 1, ENCODING);
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        let count = crate::memo::Record::fields(row).count();
        if count != 4 {
            damage.note(at + 1, &format!("{count} fields, not 4"));
        }
    }
    damage
}

/// The skipped offsets refer to these very bytes. Only damage pays to locate a line.
pub(crate) fn journal(bytes: &[u8], drain: &Drain) -> Damage {
    let mut damage = Damage::default();
    if let Some(first) = drain.skipped.first()
        && let Ok(offset) = usize::try_from(first.offset)
    {
        let above = bytes[..offset].split(|byte| *byte == b'\n').count();
        let row = bytes[offset..]
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap_or_default();
        damage.count = drain.skipped.len();
        damage.line = above;
        damage.reason = if std::str::from_utf8(row).is_ok() {
            first.reason.to_string()
        } else {
            ENCODING.to_owned()
        };
    }
    damage
}

/// A later skipped record can hide a newer start. A newer start with no
/// provable id also supersedes any older evidence.
pub(crate) fn inspect(bytes: &[u8], name: &str) -> (Damage, Option<String>) {
    let (drain, ends) = EventLog::positioned(bytes);
    let id = drain
        .events
        .iter()
        .zip(ends)
        .rev()
        .find(|(event, _)| {
            event.action == "session-start" && event.target_session.value() == Some(name)
        })
        .filter(|(_, end)| {
            drain
                .skipped
                .last()
                .is_none_or(|skip| skip.offset < end.offset)
        })
        .and_then(|(event, _)| event.target_session_id.value())
        .filter(|id| crate::archive::is_canonical_uuid(id))
        .map(str::to_owned);
    (journal(bytes, &drain), id)
}
