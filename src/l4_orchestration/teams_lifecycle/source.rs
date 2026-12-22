//! The recorded source of a state root's Teams bridge, and the revive dedupe.
//!
//! `~/.ae/teams/source` names the config and the home the bridge was started
//! from. Only a human `ae teams start` writes it. Autostart, revive and the
//! upgrade restart read it and do nothing without it, so a bridge is never
//! started from paths a human did not choose. `revive-told` holds the closed
//! words of refusals the revive already told, so a lasting refusal is told
//! once. `spawning` holds the second a revive spawned a daemon, so a second
//! revive does not spawn another before the first takes the owner lock. All
//! three files are hostile persisted state: strict grammar, capped, never
//! followed.

use std::path::{Path, PathBuf};

use crate::store;

/// The file that names the bridge's config and home.
pub const SOURCE_FILE: &str = "source";

/// The file of refusals the revive already told.
pub const REVIVE_TOLD_FILE: &str = "revive-told";

/// The longest path the source holds, in bytes.
const PATH_CAP: usize = 1024;

/// The longest file either reader opens, in bytes.
const FILE_CAP: u64 = 4096;

/// The config and the home a bridge runs from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The ae config holding the `[teams]` section.
    pub config: PathBuf,
    /// The user's home, for a `~`-prefixed key file.
    pub home: PathBuf,
}

/// The source file as found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceRead {
    /// No source file: no human start recorded one.
    Absent,
    /// A valid record.
    Recorded(Source),
    /// Unreadable, irregular, a link, oversize or a bad grammar.
    Damaged,
}

/// One path as the source holds it: absolute UTF-8, at most [`PATH_CAP`]
/// bytes, no control character (so no tab and no newline).
fn path_text(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    valid_path(text).then_some(text)
}

fn valid_path(text: &str) -> bool {
    text.starts_with('/') && text.len() <= PATH_CAP && !text.chars().any(char::is_control)
}

/// The source `bytes` hold, or `None` for anything but exactly one v1 row.
#[must_use]
pub fn parse(bytes: &[u8]) -> Option<Source> {
    let text = std::str::from_utf8(bytes).ok()?;
    let row = text.strip_suffix('\n')?;
    let mut fields = row.split('\t');
    let (Some("v1"), Some(config), Some(home), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return None;
    };
    (valid_path(config) && valid_path(home)).then(|| Source {
        config: PathBuf::from(config),
        home: PathBuf::from(home),
    })
}

/// The one row that records `source`, or `None` when a path breaks the
/// grammar.
#[must_use]
pub fn render(source: &Source) -> Option<String> {
    let config = path_text(&source.config)?;
    let home = path_text(&source.home)?;
    Some(format!("v1\t{config}\t{home}\n"))
}

/// Read the source under `state_dir`. An absent directory is an absent
/// source; nothing is created.
#[must_use]
pub fn read(state_dir: &Path) -> SourceRead {
    match store::source_presence(state_dir) {
        store::SourcePresence::Absent => return SourceRead::Absent,
        _ if store::prove_real_directory(state_dir).is_err() => return SourceRead::Damaged,
        _ => {}
    }
    match store::read_nofollow_capped(&state_dir.join(SOURCE_FILE), FILE_CAP) {
        Ok(store::SourceRead::Absent) => SourceRead::Absent,
        Ok(store::SourceRead::Ready(bytes)) => {
            parse(&bytes).map_or(SourceRead::Damaged, SourceRead::Recorded)
        }
        Ok(_) | Err(store::Oversized) => SourceRead::Damaged,
    }
}

/// Why [`write`] did not durably record a source.
#[derive(Debug)]
pub enum WriteFailed {
    /// Nothing was published: the earlier row, or none, still stands.
    Unwritten(std::io::Error),
    /// The new row was renamed into place, but the directory could not be
    /// synced: after a crash either row may stand.
    Unsynced(std::io::Error),
}

impl std::fmt::Display for WriteFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unwritten(why) => write!(f, "{why}"),
            Self::Unsynced(why) => write!(
                f,
                "the source was renamed into place, but its directory could not be synced ({why})"
            ),
        }
    }
}

/// Record `source` under the real directory `state_dir`: refused before any
/// write when a path breaks the grammar; otherwise a private temp, `fsync`,
/// rename and a directory `fsync`, so a reader sees the old row or the new
/// one and a crash after success keeps the new one.
///
/// # Errors
///
/// A path the grammar refuses, a directory that is not real or the publish
/// ([`WriteFailed::Unwritten`]); the directory sync after the rename
/// ([`WriteFailed::Unsynced`]).
pub fn write(state_dir: &Path, source: &Source) -> Result<(), WriteFailed> {
    let Some(row) = render(source) else {
        return Err(WriteFailed::Unwritten(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "a source path is not absolute UTF-8 of at most 1024 bytes without control characters",
        )));
    };
    store::publish_private_in(state_dir, SOURCE_FILE, row.as_bytes())
        .map_err(WriteFailed::Unwritten)?;
    sync_dir(state_dir).map_err(WriteFailed::Unsynced)
}

/// `fsync` the directory `dir` after a rename inside it. A start or a
/// spawn from a record calls it too: a rename that stood while its sync
/// failed is made durable before any daemon acts on it.
///
/// # Errors
///
/// The directory cannot be opened or synced.
pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .read(true)
        .open(dir)
        .and_then(|handle| handle.sync_all())
}

/// A refusal the revive tells once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Told {
    /// The owner lock could not be probed.
    Unprobed,
    /// The recorded config's settings do not load.
    Settings,
    /// The state path is not a real directory.
    Irregular,
    /// The source file is damaged.
    Source,
    /// The recorded config's `[teams]` intent cannot be read.
    Intent,
    /// The daemon session could not be started.
    Spawn,
}

impl Told {
    const ALL: [Self; 6] = [
        Self::Unprobed,
        Self::Settings,
        Self::Irregular,
        Self::Source,
        Self::Intent,
        Self::Spawn,
    ];

    fn word(self) -> &'static str {
        match self {
            Self::Unprobed => "unprobed",
            Self::Settings => "settings",
            Self::Irregular => "irregular",
            Self::Source => "source",
            Self::Intent => "intent",
            Self::Spawn => "spawn",
        }
    }
}

/// The told refusals `bytes` hold: known words, one per line, in their fixed
/// order, each at most once. Anything else is `None`.
#[must_use]
pub fn parse_told(bytes: &[u8]) -> Option<Vec<Told>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut told: Vec<Told> = Vec::new();
    if text.is_empty() {
        return Some(told);
    }
    for line in text.strip_suffix('\n')?.split('\n') {
        let word = Told::ALL.into_iter().find(|known| known.word() == line)?;
        if told.last().is_some_and(|last| *last >= word) {
            return None;
        }
        told.push(word);
    }
    Some(told)
}

/// The file text of `told`, in the fixed order, each word once.
#[must_use]
pub fn render_told(told: &[Told]) -> String {
    let mut words: Vec<Told> = told.to_vec();
    words.sort_unstable();
    words.dedup();
    let mut text = String::new();
    for word in words {
        text.push_str(word.word());
        text.push('\n');
    }
    text
}

/// The told refusals under `state_dir`; anything unreadable is none told, so
/// a damaged file can only cost one repeated line.
#[must_use]
pub fn read_told(state_dir: &Path) -> Vec<Told> {
    match store::read_nofollow_capped(&state_dir.join(REVIVE_TOLD_FILE), FILE_CAP) {
        Ok(store::SourceRead::Ready(bytes)) => parse_told(&bytes).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Record `told` under the real directory `state_dir`.
///
/// # Errors
///
/// The publish.
pub fn write_told(state_dir: &Path, told: &[Told]) -> std::io::Result<()> {
    store::publish_private_in(state_dir, REVIVE_TOLD_FILE, render_told(told).as_bytes())
}

/// The file whose row reserves a revive's spawn for a few seconds.
pub const SPAWNING_FILE: &str = "spawning";

/// The epoch second a spawning reservation `bytes` holds: exactly
/// `v1\t<decimal>\n`, the decimal without sign or leading zero. Anything else
/// is `None`, which reserves nothing.
#[must_use]
pub fn parse_spawning(bytes: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(bytes).ok()?;
    let digits = text.strip_prefix("v1\t")?.strip_suffix('\n')?;
    let canonical = !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'));
    if !canonical {
        return None;
    }
    digits.parse().ok()
}

/// The reservation row for the epoch second `at` (never negative).
#[must_use]
pub fn render_spawning(at: i64) -> String {
    format!("v1\t{}\n", at.max(0))
}

/// The reservation under `state_dir`, if one parses.
#[must_use]
pub fn read_spawning(state_dir: &Path) -> Option<i64> {
    match store::read_nofollow_capped(&state_dir.join(SPAWNING_FILE), FILE_CAP) {
        Ok(store::SourceRead::Ready(bytes)) => parse_spawning(&bytes),
        _ => None,
    }
}

/// Reserve a spawn at `at` under the real directory `state_dir`.
///
/// # Errors
///
/// The publish.
pub fn write_spawning(state_dir: &Path, at: i64) -> std::io::Result<()> {
    store::publish_private_in(state_dir, SPAWNING_FILE, render_spawning(at).as_bytes())
}

/// Void the reservation under the real directory `state_dir`: an empty row,
/// which reserves nothing.
///
/// # Errors
///
/// The publish.
pub fn void_spawning(state_dir: &Path) -> std::io::Result<()> {
    store::publish_private_in(state_dir, SPAWNING_FILE, b"")
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "test code plants its scratch state directly"
    )]

    use std::fs;
    use std::os::unix::fs::symlink;

    use super::{Source, SourceRead, read};

    #[test]
    fn a_state_directory_reached_through_a_link_is_damaged_not_read() {
        let root = std::env::temp_dir().join(format!("ae-source-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let real = root.join("real");
        fs::create_dir_all(&real).expect("real state");
        fs::write(real.join("source"), b"v1\t/config\t/home\n").expect("valid record");
        let state = root.join("teams");
        symlink(&real, &state).expect("linked state");
        let through_link = read(&state);
        let direct = read(&real);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(through_link, SourceRead::Damaged);
        assert_eq!(
            direct,
            SourceRead::Recorded(Source {
                config: "/config".into(),
                home: "/home".into(),
            })
        );
    }

    #[test]
    fn a_failed_write_says_whether_the_row_was_renamed_into_place() {
        let why = || std::io::Error::other("disk full");
        assert_eq!(
            super::WriteFailed::Unwritten(why()).to_string(),
            "disk full"
        );
        assert_eq!(
            super::WriteFailed::Unsynced(why()).to_string(),
            "the source was renamed into place, but its directory could not be synced (disk full)"
        );
    }

    #[test]
    fn a_spawning_row_holds_only_a_canonical_decimal() {
        let parse = |text: &str| super::parse_spawning(text.as_bytes());
        assert_eq!(parse("v1\t0\n"), Some(0));
        assert_eq!(parse("v1\t1797768000\n"), Some(1_797_768_000));
        for damaged in [
            "v1\t\n",
            "v1\t00\n",
            "v1\t012\n",
            "v1\t-1\n",
            "v1\t+1\n",
            "v1\t1",
        ] {
            assert_eq!(parse(damaged), None, "{damaged:?}");
        }
    }
}
