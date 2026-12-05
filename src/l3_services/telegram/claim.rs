//! Recovery claims: one file per owner input that ordered a restart, created
//! before any effect, so that input acts at most once. Its content is what the
//! act came to; an empty or unreadable claim is an act ae cannot answer for,
//! and it never acts again.

use std::io;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use super::{durable_write, read_regular_file};

/// The claims directory, inside the telegram state directory.
const DIR: &str = "recovery";

/// What claiming a key found.
#[derive(Debug)]
pub(crate) enum Claim {
    /// This call made the claim: the act is the caller's to run.
    Fresh(Claimed),
    /// The key was claimed before: what that act came to, when it was recorded.
    Used(Option<String>),
}

/// A claim this call made.
#[derive(Debug)]
pub(crate) struct Claimed(PathBuf);

impl Claimed {
    /// Record what the act came to.
    pub(crate) fn record(&self, outcome: &str) -> io::Result<()> {
        durable_write(&self.0, outcome)
    }
}

/// Claim `key` under the telegram state directory `state`, durably.
///
/// # Errors
///
/// The claim could not be made or made durable, so nothing may act on it.
pub(crate) fn claim(state: &Path, key: &str) -> io::Result<Claim> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.';
    if key.is_empty() || key.starts_with('.') || !key.bytes().all(plain) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the claim key is not a plain name",
        ));
    }
    let claims = state.join(DIR);
    std::fs::create_dir_all(&claims)?;
    let path = claims.join(key);
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path);
    match made {
        Ok(file) => {
            file.sync_all()?;
            // The name is durable only with its directory.
            sync_directory(&claims)?;
            sync_directory(state)?;
            Ok(Claim::Fresh(Claimed(path)))
        }
        Err(why) if why.kind() == io::ErrorKind::AlreadyExists => {
            let recorded = read_regular_file(&path).ok().map(|(text, _)| text);
            Ok(Claim::Used(recorded.filter(|text| !text.trim().is_empty())))
        }
        Err(why) => Err(why),
    }
}

fn sync_directory(path: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .read(true)
        .open(path)
        .and_then(|directory| directory.sync_all())
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "fixtures build and inspect real files; the boundary is about what PRODUCT \
                  code may reach"
    )]

    use super::{Claim, claim};

    #[test]
    fn a_key_is_claimed_once_and_a_claim_without_an_outcome_stays_unanswered() {
        let state = std::env::temp_dir().join(format!("ae-tg-claim-{}", std::process::id()));
        std::fs::create_dir_all(&state).unwrap();
        let Claim::Fresh(claimed) = claim(&state, "ae-1.2").unwrap() else {
            panic!("a first claim is fresh");
        };
        assert!(matches!(
            claim(&state, "ae-1.2").unwrap(),
            Claim::Used(None)
        ));
        claimed.record("done").unwrap();
        let Claim::Used(Some(outcome)) = claim(&state, "ae-1.2").unwrap() else {
            panic!("a recorded claim names its outcome");
        };
        assert_eq!(outcome, "done");
        for hostile in ["", "..", ".x", "a/b", "a b"] {
            assert!(claim(&state, hostile).is_err(), "{hostile:?}");
        }
        // A claim that cannot be made is an error, never a spent key.
        crate::telegram::tests::with_unwritable_dir(&state.join(super::DIR), || {
            assert!(claim(&state, "ae-3").is_err());
        });
        std::fs::remove_dir_all(&state).ok();
    }
}
