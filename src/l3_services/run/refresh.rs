//! The inexpensive resume checks shared by recovery advice and refresh admission.
//! Only the command searches a dated store or reads the conversation itself.

use crate::conversation::Probe;
use crate::refresh_facts::{Refusal, Refused};
use crate::store::SourceRead;
use crate::tool::{StoreProbe, ToolKind};
use crate::{meta, store};
use std::path::{Path, PathBuf};

/// More than any start marker holds.
const MARKER_CAP: u64 = 4096;

/// A reason to refuse. A failed read gives advice no evidence of absence.
pub(crate) enum Gap {
    NoId,
    Directory(String),
    Unreadable(String),
    NoMarker,
    BadMarker,
    NoHome,
    NoFile,
}

impl Gap {
    pub(crate) fn refusal(self) -> Refused {
        match self {
            Self::NoId => Refused::new(
                Refusal::NoConversation,
                "it records no conversation that ae could resume",
            ),
            Self::Directory(why) | Self::Unreadable(why) => Refused::new(Refusal::WorkDir, why),
            Self::BadMarker => {
                Refused::new(Refusal::StartMarker, "ae cannot read its start marker")
            }
            Self::NoMarker => Refused::new(
                Refusal::StartMarker,
                "its start marker is gone, so a start would open a fresh conversation",
            ),
            Self::NoHome => Refused::new(
                Refusal::Store,
                "it records no directory that holds its conversation",
            ),
            Self::NoFile => Refused::new(Refusal::Store, "no file holds its conversation"),
        }
    }
}

/// A restart runs in the session directory. A different spelling can still name it.
pub(crate) fn work_dir(bytes: &[u8], slot: &str, session: &str) -> Result<PathBuf, Gap> {
    let canonical = |dir: &str| {
        crate::doors::canonical_strict_dir(Path::new(dir))
            .map_err(|_| Gap::Unreadable(format!("{dir} is not a directory that ae can read")))
    };
    let session = canonical(session)?;
    match meta::raw_seat_work_dir(bytes, slot).map_err(Gap::Unreadable)? {
        Some(own) if canonical(&own)? != session => Err(Gap::Directory(format!(
            "it works in {own}, and a restart runs in {}",
            session.display()
        ))),
        _ => Ok(session),
    }
}

/// An id that a start can look for in its store.
pub(crate) fn conversation(id: &str) -> Result<(), Gap> {
    crate::launch::id_probeable(id)
        .then_some(())
        .ok_or(Gap::NoId)
}

/// The store that this launch recorded, including an implicit home.
pub(crate) fn home(bytes: &[u8], slot: &str) -> Result<PathBuf, Gap> {
    let parsed = meta::Meta::parse(&String::from_utf8_lossy(bytes));
    let seat = parsed.roster().iter().find(|entry| entry.slot == slot);
    match seat.map(|entry| &entry.config_home) {
        Some(meta::RecordedConfigHome::Path(path) | meta::RecordedConfigHome::Implicit(path)) => {
            Ok(path.clone())
        }
        _ => Err(Gap::NoHome),
    }
}

/// The one transcript when its path is known. A rollout search or an inconclusive
/// probe stays with the command, which checks the store again before the stop.
pub(crate) fn records(
    dir: &Path,
    bytes: &[u8],
    slot: &str,
    tool: ToolKind,
    id: &str,
    project: &Path,
) -> Result<Option<PathBuf>, Gap> {
    let marker = super::started_marker(dir, slot);
    match store::read_nofollow_capped(&marker, MARKER_CAP) {
        Ok(SourceRead::Ready(_)) => {}
        Ok(SourceRead::Absent) => return Err(Gap::NoMarker),
        _ => return Err(Gap::BadMarker),
    }
    let root = home(bytes, slot)?;
    if tool.adapter().resume.probe != StoreProbe::ProjectTranscript {
        return Ok(None);
    }
    let file = super::claude_transcript(&root, project, id);
    match super::regular_file(&file) {
        Probe::Found => Ok(Some(file)),
        Probe::NotFound => Err(Gap::NoFile),
        _ => Ok(None),
    }
}

/// A move may bind a resume to this exact conversation and launch. An unreadable
/// record leaves the decision to the command.
pub(super) fn strict(dir: &Path, bytes: &[u8], slot: &str, id: &str) -> Option<bool> {
    let held = crate::refresh_facts::strict_record(dir, slot).ok()?;
    let crate::tracked::LaunchRow::Token(launch) = crate::tracked::launch_row(bytes, slot) else {
        return held.is_empty().then_some(false);
    };
    Some(super::strict_line(&held, id, launch))
}
