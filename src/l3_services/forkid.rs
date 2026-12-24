//! Which conversation a live Claude seat works in. Claude's own answer to its
//! account question makes a copy with an id of its own, and the record ae
//! keeps would still name the conversation before the copy. The record Claude
//! keeps of its running process names the one it works in now, and the rows of
//! a copy name the conversation it came from.

use crate::inventory::ServerId;
use std::path::Path;

/// The seat's proven tool process: its pid and its birth in unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub born: i64,
}

/// The conversation that `record`, Claude's own record of a running process,
/// names for `process` in `work_dir`. `None` proves nothing.
#[must_use]
pub fn named(record: &[u8], process: Process, work_dir: &Path) -> Option<String> {
    let _ = (record, process, work_dir);
    None
}

/// What the first conversation row of a conversation file says of its origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parent {
    /// It began on its own.
    None,
    /// It is a copy of this conversation.
    Of(String),
    /// The rows read do not say.
    Unclear,
}

/// The origin of the conversation `id`, from `head`, the first rows of its file.
#[must_use]
pub fn parent(id: &str, head: &[u8]) -> Parent {
    let _ = (id, head);
    Parent::Unclear
}

/// Where the live process works, against the conversation ae records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// In the recorded one.
    Same,
    /// In this copy of it, or in a copy of a copy.
    Moved(String),
    /// In this one, which does not lead back to the recorded one.
    Other(String),
    /// Nothing proves where.
    Unknown,
}

/// The verdict on a process that names `named`, whose copies are followed back
/// to `recorded` through `parent`.
pub(crate) fn judge(recorded: &str, named: &str, parent: impl FnMut(&str) -> Parent) -> Verdict {
    let _ = (recorded, named, parent);
    Verdict::Unknown
}

/// What the verdict reads of the world around a seat.
pub(crate) trait World {
    /// The tool's process, proven under the seat's pane at this moment.
    fn process(&self) -> Option<Process>;
    /// Claude's record of the process `pid`.
    fn record(&self, pid: u32) -> Option<Vec<u8>>;
    /// The first rows of the file that holds the conversation `id`.
    fn head(&self, id: &str) -> Option<Vec<u8>>;
}

/// The seat as its caller found it. Every field is compared again under the
/// meta lock before anything is published.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Seat<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) session_id: &'a str,
    pub(crate) slot: &'a str,
    pub(crate) agent: &'a str,
    pub(crate) launch: &'a str,
    pub(crate) binary: &'a str,
    pub(crate) store: &'a str,
    pub(crate) work_dir: &'a Path,
    pub(crate) conversation: &'a str,
}

/// Find where the live process of `seat` works, and record a copy it moved to.
pub(crate) fn settle(seat: &Seat<'_>, world: &impl World) -> Verdict {
    let _ = (seat, world);
    Verdict::Unknown
}

/// [`settle`] for the seat in `slot`, read from the session's own records and
/// the pane it runs in.
pub(crate) fn settle_pane(dir: &Path, server: &ServerId, pane: &str, slot: &str) -> Verdict {
    let _ = (dir, server, pane, slot);
    Verdict::Unknown
}

/// What a command may say of the conversation its start opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Opened {
    /// The one it asked for.
    Expected,
    /// This copy of it.
    Copied(String),
    /// ae could not check.
    Unchecked,
}

/// The report on a start whose tool is `ready` and was `seen` to work there.
pub(crate) fn opened(ready: bool, seen: &Verdict) -> Opened {
    let _ = (ready, seen);
    Opened::Unchecked
}

#[cfg(test)]
mod tests;
