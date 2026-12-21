//! Strict reads and durable writes of the outbound state files.

use std::fs;
use std::io;
use std::path::Path;

use crate::store::{self, SourceRead};

/// The most bytes an outbound state file may hold before it is damage.
const FILE_CAP: u64 = 8 * 1024 * 1024;

/// A state file that exists and is not what its writer writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::l3_services::teams) struct Damage;

/// Read one state file: `Ok(None)` when absent, `Err` when it is irregular,
/// unreadable, oversized or not UTF-8.
pub(in crate::l3_services::teams) fn read_text(path: &Path) -> Result<Option<String>, Damage> {
    match store::read_capped(path, FILE_CAP) {
        Ok(SourceRead::Absent) => Ok(None),
        Ok(SourceRead::Ready(bytes)) => String::from_utf8(bytes).map(Some).map_err(|_| Damage),
        Ok(SourceRead::Invalid(_) | SourceRead::Unreadable(_)) | Err(_) => Err(Damage),
    }
}

/// Whether anything at all is at `path`, a link or a directory included.
pub(in crate::l3_services::teams) fn occupied(path: &Path) -> bool {
    !matches!(store::node_meta(path), Err(why) if why.kind() == io::ErrorKind::NotFound)
}

/// Whether `path` is a real directory, never a link to one.
pub(in crate::l3_services::teams) fn is_dir(path: &Path) -> bool {
    store::node_meta(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// Write `text` durably: temp file, fsync, rename, fsync the directory.
pub(in crate::l3_services::teams) fn write(path: &Path, text: &str) -> io::Result<()> {
    crate::telegram::durable_write(path, text)
}

/// Remove the file at `path` and make the removal durable. Absent is done.
pub(in crate::l3_services::teams) fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(why) => return Err(why),
    }
    match path.parent() {
        Some(dir) => fs::OpenOptions::new()
            .read(true)
            .open(dir)
            .and_then(|handle| handle.sync_all()),
        None => Ok(()),
    }
}

/// The lowercase SHA-256 of `bytes`, the identity of one raw log line.
pub(in crate::l3_services::teams) fn line_hash(bytes: &[u8]) -> String {
    crate::install::sha256_hex(bytes)
}

/// Whether `text` is exactly one lowercase 64-digit hex digest.
pub(in crate::l3_services::teams) fn is_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
