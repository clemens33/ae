//! What a session directory holds besides its meta: the helper LINKS and the
//! workspace manifest.
//!
//! A helper is a SYMLINK to the core binary, and the dispatch behind it lives
//! in [`crate::shim`], which reads the helper's identity and its session
//! directory off `argv[0]`. Helper names and argv are the compatibility
//! contract that matters — every agent in a live workspace calls them by name.
//! There is no shell file in a session directory.
//!
//! Each artifact is published temp + rename: a writer that dies mid-publish leaves
//! the previous artifact whole rather than a half-made one a session would then
//! run.

use crate::watchdog_lifecycle::Starts;
use std::io;
use std::path::Path;

/// Publish a non-executable artifact atomically, mode 0600.
///
/// # Errors
///
/// The underlying [`io::Error`].
pub(crate) fn publish_document(dest: &Path, body: &str) -> io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;

    let (dir, name) = split_dest(dest)?;
    let temp = dir.join(format!(".{name}.tmp.{}", std::process::id()));
    {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&temp, dest)
}

/// A destination split into the directory it is published in and its name.
fn split_dest(dest: &Path) -> io::Result<(&Path, &str)> {
    let Some(dir) = dest.parent() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an artifact path with no directory",
        ));
    };
    let Some(name) = dest.file_name().and_then(|n| n.to_str()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an artifact path with no name",
        ));
    };
    Ok((dir, name))
}

/// Publish one helper link: symlink a temp beside the destination, then rename
/// it over.
fn link(dest: &Path, core: &Path) -> io::Result<()> {
    let (dir, name) = split_dest(dest)?;
    let temp = dir.join(format!(".{name}.tmp.{}", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    std::os::unix::fs::symlink(core, &temp)?;
    match std::fs::rename(&temp, dest) {
        Ok(()) => Ok(()),
        Err(why) => {
            let _ = std::fs::remove_file(&temp);
            Err(why)
        }
    }
}

/// Link every helper of a session into `dir`, pointing at `core`. The caller
/// holds the session's watchdog `starts`: a watchdog that starts late runs what
/// its helper names then, and an `ae refresh` relies on that.
///
/// # Errors
///
/// The first artifact that could not be published, with its path — a session
/// missing a helper is not a session, so the caller rolls back rather than
/// starting agents that cannot talk to each other. Or `starts` is not that of
/// the session at `dir`.
pub(crate) fn write_helpers(dir: &Path, core: &Path, starts: &Starts) -> Result<(), String> {
    if !starts.cover(dir) {
        return Err(format!(
            "could not link the helpers in {} (another session took its place)",
            dir.display()
        ));
    }
    for helper in crate::shim::HELPERS {
        let dest = dir.join(helper.name);
        link(&dest, core).map_err(|why| format!("could not link {} ({why})", dest.display()))?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "tests read back what the door wrote; the boundary is on product code — see clippy.toml"
)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn every_named_helper_is_a_link_to_the_core() {
        let dir = tempdir();
        let core = dir.join("ae-core");
        std::fs::write(&core, b"#!/bin/sh\n").unwrap();
        write_helpers(&dir, &core, &starts(&dir)).unwrap();
        for helper in crate::shim::HELPERS {
            let path = dir.join(helper.name);
            let meta = std::fs::symlink_metadata(&path)
                .unwrap_or_else(|why| panic!("{} was not published ({why})", helper.name));
            assert!(meta.file_type().is_symlink(), "{}", helper.name);
            assert_eq!(
                std::fs::read_link(&path).unwrap(),
                core,
                "{} points at the core",
                helper.name
            );
        }
    }

    #[test]
    fn a_republish_replaces_a_link_that_is_already_there() {
        let dir = tempdir();
        let old = dir.join("old-core");
        let new = dir.join("new-core");
        write_helpers(&dir, &old, &starts(&dir)).unwrap();
        write_helpers(&dir, &new, &starts(&dir)).unwrap();
        assert_eq!(std::fs::read_link(dir.join("send")).unwrap(), new);
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().contains(".tmp.")),
            "no temp survives a publish"
        );
    }

    #[test]
    fn a_destination_that_cannot_be_replaced_names_itself() {
        let dir = tempdir();
        std::fs::create_dir(dir.join("peek")).unwrap();
        std::fs::write(dir.join("peek").join("occupied"), b"x").unwrap();
        let why = write_helpers(&dir, Path::new("/c"), &starts(&dir))
            .expect_err("a non-empty dir cannot be replaced");
        assert!(why.contains("peek"), "{why}");
    }

    #[test]
    fn the_starts_of_another_session_link_nothing() {
        let (dir, other) = (tempdir(), tempdir());
        let own = starts(&dir);
        let why = write_helpers(&dir, Path::new("/c"), &starts(&other)).expect_err("not its own");
        assert!(why.contains("another session"), "{why}");
        assert!(!dir.join("send").is_symlink());
        drop(own);
    }

    fn starts(dir: &Path) -> Starts {
        crate::watchdog_lifecycle::hold_starts(dir, std::time::Duration::ZERO).unwrap()
    }

    fn tempdir() -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "ae-assets-{}-{}",
            std::process::id(),
            crate::launch::generate_uuid()
        ));
        std::fs::create_dir_all(&base).unwrap();
        base
    }
}
