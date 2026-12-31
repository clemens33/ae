//! The record files of the Claude state module: where each one is, and the one bound read.
//! `<session>/hookstate/<slot>.<launch>/state` belongs to the start that was given that folder.

use crate::hookstate::{RECORD_CAP, Record};
use crate::store::SourceRead;
use std::path::{Path, PathBuf};

const ROOT: &str = "hookstate";
const FILE: &str = "state";
const MANIFEST: &str = r#"{"name":"ae-state","version":"1.0.0"}"#;
const SCRIPT: &str = include_str!("hookfile.js");

/// Whether a release has what the module asks of the client.
pub(crate) fn supported(release: &str) -> bool {
    crate::toolversion::is_release(release)
        && crate::toolversion::release_parts(release) >= [2, 1, 335, 0]
}

/// The plugin folder of the module and the record folder of the start `launch` of `slot`.
/// A record that an earlier process left there goes first.
pub(crate) fn prepare(session_dir: &Path, slot: &str, launch: &str) -> Option<(String, String)> {
    let folder = folder(session_dir, slot, launch)?;
    let base = session_dir.parent()?.parent()?;
    let plugin = crate::deliver::direct::materialize(base, MANIFEST, SCRIPT, "No state module.")?;
    crate::deliver::direct::private(&session_dir.join(ROOT))?;
    crate::deliver::direct::private(&folder)?;
    let _ = std::fs::remove_file(folder.join(FILE));
    Some((plugin, folder.to_str()?.to_owned()))
}

/// The seat that a record must be of.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the watchdog reads in the next slice")
)]
pub(crate) struct Seat<'a> {
    pub slot: &'a str,
    pub launch: &'a str,
    /// The proven pid of the client process.
    pub pid: u32,
    /// The conversation that ae records.
    pub recorded: &'a str,
    /// The Claude config home of the seat.
    pub store: Option<&'a Path>,
}

pub(crate) fn folder(session_dir: &Path, slot: &str, launch: &str) -> Option<PathBuf> {
    (crate::requests::is_slot(slot) && crate::archive::is_canonical_uuid(launch))
        .then(|| session_dir.join(ROOT).join(format!("{slot}.{launch}")))
}

/// The record of `seat`, read without a link and capped. It counts only for the seat's process
/// and for the recorded conversation or the one that the client's own pid record names.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the watchdog reads in the next slice")
)]
pub(crate) fn read(session_dir: &Path, seat: &Seat<'_>) -> Option<Record> {
    let folder = folder(session_dir, seat.slot, seat.launch)?;
    crate::store::prove_real_directory(&session_dir.join(ROOT)).ok()?;
    crate::store::prove_real_directory(&folder).ok()?;
    let cap = u64::try_from(RECORD_CAP).ok()?;
    let SourceRead::Ready(bytes) =
        crate::store::read_nofollow_capped(&folder.join(FILE), cap).ok()?
    else {
        return None;
    };
    let record = crate::hookstate::parse(&bytes)?;
    let mine = record.pid == seat.pid
        && (record.session == seat.recorded
            || seat.store.is_some_and(|store| {
                crate::forkid::still_in(store, record.pid, &record.session).is_some()
            }));
    mine.then_some(record)
}

#[cfg(test)]
#[path = "hookfile_spec.rs"]
mod spec;
