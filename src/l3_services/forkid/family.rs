//! The family of a recorded Claude conversation: the files of a project
//! directory that lead to one another through the parent their first
//! conversation row names. A person picks one of them; ae picks none.

#![allow(
    dead_code,
    reason = "seams of the named choice: its reseat is not wired yet"
)]

use super::Parent;
use crate::time::Timestamp;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One login's store, by its `[clients]` label or else its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Store {
    pub(crate) name: String,
    pub(crate) home: PathBuf,
}

/// The most one scan reads, and the longest it takes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Caps {
    pub(crate) bytes: u64,
    pub(crate) time: Duration,
}

/// One conversation file. [`Parent::Unclear`] is a file ae could not judge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct File {
    pub(crate) id: String,
    /// Its place in [`Scan::stores`].
    pub(crate) store: usize,
    pub(crate) parent: Parent,
}

/// What one look at every store found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scan {
    pub(crate) stores: Vec<Store>,
    pub(crate) files: Vec<File>,
    /// Why some files were not looked at.
    pub(crate) incomplete: Option<String>,
}

/// Why a named conversation is not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum No {
    /// It is not in the family of the recorded one.
    Stranger,
    /// Its own file, or one on its way to the recorded one, was not judged.
    Unread(String),
    /// It has a copy of its own.
    HasCopy,
    /// These stores hold it, and none was named.
    Logins(Vec<usize>),
}

/// Judge the conversation files of `work_dir` in every store.
pub(crate) fn scan(stores: Vec<Store>, work_dir: &Path, caps: &Caps) -> Scan {
    let _ = (work_dir, caps);
    Scan {
        stores,
        files: Vec::new(),
        incomplete: Some("not built".to_owned()),
    }
}

impl Scan {
    /// The files that parent links join to `recorded`, up and down.
    pub(crate) fn family(&self, recorded: &str) -> Vec<&File> {
        let _ = recorded;
        Vec::new()
    }

    /// The one file that `id`, in `login` when one is named, stands for.
    pub(crate) fn choose(
        &self,
        recorded: &str,
        id: &str,
        login: Option<&str>,
    ) -> Result<&File, No> {
        let _ = (recorded, id, login);
        Err(No::Stranger)
    }
}

/// The user and assistant rows that a conversation did not take over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Turns {
    pub(crate) first: Option<Timestamp>,
    pub(crate) last: Option<Timestamp>,
    /// Whether `first` was looked for in every row before it.
    pub(crate) whole: bool,
}

/// The own turns of the conversation file at `path`.
pub(crate) fn own_turns(path: &Path) -> io::Result<Turns> {
    let _ = path;
    Err(io::Error::other("not built"))
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    clippy::similar_names,
    reason = "the frozen fixture writes and reads its own scratch files"
)]
mod tests;
