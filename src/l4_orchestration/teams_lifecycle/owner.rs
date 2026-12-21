//! The owner record: who holds the Teams owner lock, as one strict line.
//!
//! `v1\t<socket>\t<server pid>\t<server start>\t<pid>\t<identity>\t<stamp>\t<version>\n`
//!
//! The daemon writes it after it proved its own pane and opened its state;
//! `start` reads it as the acknowledgement and `stop` as the kill target. It
//! is hostile input: a field out of grammar, a second line or a byte past
//! [`CAP`] makes the whole record damaged.

use std::path::Path;

use crate::store::{self, SourceRead};

/// The most bytes one record may hold.
pub const CAP: usize = 512;

/// The record's file name in the state directory.
pub(crate) const FILE: &str = "owner";

/// The longest socket path a record keeps.
const SOCKET_MAX: usize = 128;

/// The longest version a record keeps.
const VERSION_MAX: usize = 32;

/// One daemon that owns the Teams state root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    /// The physical socket of the tmux server the daemon's pane runs on.
    pub socket: String,
    /// That server's process id.
    pub server_pid: u32,
    /// That server's start, in epoch seconds.
    pub server_start: u64,
    /// The daemon's own process id: its pane's pid.
    pub pid: u32,
    /// The daemon's start identity (`ps -o lstart=`, letters and digits).
    pub identity: String,
    /// The `@ae_session_uuid` the daemon stamped on its own session.
    pub stamp: String,
    /// The ae version the daemon runs.
    pub version: String,
}

/// What reading the record found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// No record.
    Absent,
    /// Something that is not one whole record.
    Damaged,
    /// One whole record.
    Parsed(Owner),
}

/// The record's line, or `None` for an owner outside the grammar.
#[must_use]
pub fn render(owner: &Owner) -> Option<String> {
    let line = format!(
        "v1\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
        owner.socket,
        owner.server_pid,
        owner.server_start,
        owner.pid,
        owner.identity,
        owner.stamp,
        owner.version
    );
    (valid(owner) && line.len() <= CAP).then_some(line)
}

/// The owner one record's bytes hold, or `None` for anything else.
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<Owner> {
    if bytes.len() > CAP {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let row = text.strip_suffix('\n')?;
    if row.contains(['\n', '\r']) {
        return None;
    }
    let fields: Vec<&str> = row.split('\t').collect();
    let [
        "v1",
        socket,
        server_pid,
        server_start,
        pid,
        identity,
        stamp,
        version,
    ] = fields.as_slice()
    else {
        return None;
    };
    let owner = Owner {
        socket: (*socket).to_owned(),
        server_pid: decimal(server_pid)?,
        server_start: decimal(server_start)?,
        pid: decimal(pid)?,
        identity: (*identity).to_owned(),
        stamp: (*stamp).to_owned(),
        version: (*version).to_owned(),
    };
    valid(&owner).then_some(owner)
}

/// The record in `state_dir`, read without following a link or blocking on a
/// FIFO, and never past [`CAP`].
#[must_use]
pub fn read(state_dir: &Path) -> Record {
    match store::read_nofollow_capped(&state_dir.join(FILE), CAP as u64) {
        Ok(SourceRead::Absent) => Record::Absent,
        Ok(SourceRead::Ready(bytes)) => parse(&bytes).map_or(Record::Damaged, Record::Parsed),
        _ => Record::Damaged,
    }
}

/// Publish `owner` as the record in `state_dir`, mode 0600, whole or not at all.
///
/// # Errors
///
/// An owner outside the grammar, or the publish itself.
pub(crate) fn write(state_dir: &Path, owner: &Owner) -> std::io::Result<()> {
    let line = render(owner).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "owner outside grammar")
    })?;
    store::publish_private_in(state_dir, FILE, line.as_bytes())
}

/// Whether every field is in grammar.
fn valid(owner: &Owner) -> bool {
    socket_ok(&owner.socket)
        && owner.server_pid > 0
        && owner.pid > 0
        && identity_ok(&owner.identity)
        && stamp_ok(&owner.stamp)
        && version_ok(&owner.version)
}

/// An absolute path of printable ASCII bytes, the space included (the record
/// separates fields with tabs), at most [`SOCKET_MAX`].
pub(crate) fn socket_ok(socket: &str) -> bool {
    socket.starts_with('/')
        && socket.len() <= SOCKET_MAX
        && socket
            .bytes()
            .all(|byte| byte == b' ' || byte.is_ascii_graphic())
}

/// One to [`crate::procs::START_IDENTITY_MAX`] ASCII letters and digits.
fn identity_ok(identity: &str) -> bool {
    (1..=crate::procs::START_IDENTITY_MAX).contains(&identity.len())
        && identity.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// A lowercase hyphenated UUID.
pub(crate) fn stamp_ok(stamp: &str) -> bool {
    let bytes = stamp.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(byte),
        })
}

/// Letters, digits, `.`, `-` and `+`, at most [`VERSION_MAX`].
fn version_ok(version: &str) -> bool {
    (1..=VERSION_MAX).contains(&version.len())
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
}

/// A canonical decimal: digits only, no sign, no leading zero.
fn decimal<T: std::str::FromStr>(text: &str) -> Option<T> {
    let canonical = !text.is_empty()
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    canonical.then(|| text.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::decimal;

    #[test]
    fn a_decimal_is_canonical_digits_only() {
        assert_eq!(decimal::<u32>("0"), Some(0));
        assert_eq!(decimal::<u32>("120"), Some(120));
        assert_eq!(decimal::<u32>("05"), None, "a leading zero");
        assert_eq!(decimal::<u32>("+5"), None, "a sign parse would take");
        assert_eq!(decimal::<u32>(""), None);
        assert_eq!(decimal::<u32>("4294967296"), None, "beyond the type");
    }
}
