//! One directory of the state root that only its owner may enter, held by an
//! open handle, and the private files directly inside it.
//!
//! [`PrivateDir::open`] proves the directory on its own handle and keeps that
//! handle; every later operation proves, before and after its path call, that
//! the path still names the directory it holds. `std` has no `openat`, so the
//! calls themselves go by path: a writer of the state root or of an ancestor
//! of it can still swap the directory between two proofs, and is trusted as it
//! is for `config` and the helper links. Inside the directory no other user
//! can create, rename or remove anything, because it is mode 0700 and owned by
//! the state root's owner.
//!
//! A file here has one exact mode, 0600, set on its open handle before its
//! first byte, so no umask widens or narrows it. Nothing of a file's content
//! is in any message.

use std::fs::{File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{HOLD_FLAGS, Identity, node_meta, nonregular_leg, open_held};

/// The exact mode of a private file.
const FILE_MODE: u32 = 0o600;
/// The mode of the directory itself.
const DIR_MODE: u32 = 0o700;
/// The bits a mode is compared by.
const MODE_BITS: u32 = 0o7777;

/// Tells two temps of one process apart.
static TEMP: AtomicU64 = AtomicU64::new(0);

/// Why a file or the directory is not trusted: the path and the reason, and
/// never any byte of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) path: PathBuf,
    pub(crate) why: String,
}

impl Refusal {
    pub(crate) fn new(path: &Path, why: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            why: why.into(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.path.display(), self.why)
    }
}

/// The step that failed, where and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failed {
    pub(crate) operation: &'static str,
    pub(crate) path: PathBuf,
    pub(crate) why: String,
}

impl Failed {
    pub(crate) fn new(operation: &'static str, path: &Path, why: impl std::fmt::Display) -> Self {
        Self {
            operation,
            path: path.to_owned(),
            why: why.to_string(),
        }
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            operation,
            path,
            why,
        } = self;
        write!(f, "{operation}: {}: {why}", path.display())
    }
}

/// The directory, held open.
#[derive(Debug)]
pub(crate) struct PrivateDir {
    path: PathBuf,
    handle: File,
    id: (u64, u64),
    owner: u32,
}

impl PrivateDir {
    /// Hold the directory `name` of state root `root`: a real directory (a
    /// link is refused, never followed) owned by the root's owner, made 0700
    /// on its handle when its mode is wider. A root that others may write is
    /// refused, because anyone can replace what is in it. The root is synced,
    /// so a directory made just before this is as durable as what goes in it.
    ///
    /// # Errors
    ///
    /// [`Refusal`] for a root or directory that cannot be proven.
    pub(crate) fn open(root: &Path, name: &str) -> Result<Self, Refusal> {
        let Some(flags) = HOLD_FLAGS else {
            return Err(unopenable(root));
        };
        // A trailing dot resolves a link at the root itself: the directory it
        // leads to is what owns the state, and `open` judges that one.
        let home = open_held(&root.join("."), flags).map_err(|why| unreadable(root, &why))?;
        let node = home.metadata().map_err(|why| unreadable(root, &why))?;
        if node.mode() & 0o002 != 0 {
            return Err(Refusal::new(root, "may be written by others"));
        }
        let held = Self::hold(root.join(name), node.uid())?;
        home.sync_all()
            .map_err(|why| Refusal::new(root, format!("cannot be synced: {why}")))?;
        Ok(held)
    }

    /// Hold the directory at `path`, which must be `owner`'s.
    fn hold(path: PathBuf, owner: u32) -> Result<Self, Refusal> {
        let Some(flags) = HOLD_FLAGS else {
            return Err(unopenable(&path));
        };
        let node = node_meta(&path).map_err(|why| unreadable(&path, &why))?;
        if !node.is_dir() {
            return Err(not_a_dir(&path, &node));
        }
        let handle = open_held(&path, flags).map_err(|why| unreadable(&path, &why))?;
        let mut held = handle.metadata().map_err(|why| unreadable(&path, &why))?;
        if !held.is_dir() {
            return Err(not_a_dir(&path, &held));
        }
        if held.uid() != owner {
            return Err(Refusal::new(&path, "is owned by another user"));
        }
        if held.mode() & 0o077 != 0 {
            handle
                .set_permissions(Permissions::from_mode(DIR_MODE))
                .map_err(|why| Refusal::new(&path, format!("cannot be made private: {why}")))?;
            held = handle.metadata().map_err(|why| unreadable(&path, &why))?;
            if held.mode() & 0o077 != 0 {
                return Err(Refusal::new(&path, "cannot be made private"));
            }
        }
        Ok(Self {
            id: (held.dev(), held.ino()),
            owner,
            path,
            handle,
        })
    }

    /// The path of the file `name` in it.
    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    /// This same held directory for a second owner, on a duplicate of the
    /// handle: it holds the directory that was proven, whatever the path names
    /// by now.
    ///
    /// # Errors
    ///
    /// When the handle cannot be duplicated.
    pub(crate) fn share(&self) -> io::Result<Self> {
        Ok(Self {
            path: self.path.clone(),
            handle: self.handle.try_clone()?,
            id: self.id,
            owner: self.owner,
        })
    }

    /// The bytes of the private file `name` of at most `cap` bytes, or `None`
    /// when nothing is there. The node is judged by its own status before any
    /// open, and again on the opened handle, which neither follows a link nor
    /// waits on a FIFO.
    ///
    /// # Errors
    ///
    /// [`Refusal`] for anything but a regular 0600 file of the owner.
    pub(crate) fn read(&self, name: &str, cap: u64) -> Result<Option<Vec<u8>>, Refusal> {
        let path = self.file(name);
        self.proven().map_err(|why| Refusal::new(&self.path, why))?;
        let bytes = self.read_in(&path, cap)?;
        self.proven().map_err(|why| Refusal::new(&self.path, why))?;
        Ok(bytes)
    }

    fn read_in(&self, path: &Path, cap: u64) -> Result<Option<Vec<u8>>, Refusal> {
        hold_file(path, self.owner, FileMode::ReadWrite)?
            .map(|(file, _)| read_capped(&file, path, cap))
            .transpose()
    }

    /// Publish `bytes` at `name`, mode 0600, whole or not at all, and make it
    /// durable: an exclusive temp with a name no other publish has, its mode
    /// set on the handle before the first byte, `fsync`, rename, then the
    /// directory's `fsync`. Only the temp this call created is ever removed.
    ///
    /// # Errors
    ///
    /// [`Failed`] for the first step that failed. A step after the rename
    /// leaves the new content at `name`, or the old one after a power loss.
    pub(crate) fn publish(&self, name: &str, bytes: &[u8]) -> Result<(), Failed> {
        let path = self.file(name);
        self.prove()?;
        let (temp, mut file) = self.temp(name)?;
        if let Err(why) = fill(&mut file, &temp, bytes) {
            let _ = std::fs::remove_file(&temp);
            return Err(why);
        }
        #[cfg(test)]
        {
            if let Err(why) = fault::at(fault::Point::BeforeRename) {
                let _ = std::fs::remove_file(&temp);
                return Err(Failed::new("rename", &path, why));
            }
        }
        if let Err(why) = std::fs::rename(&temp, &path) {
            let _ = std::fs::remove_file(&temp);
            return Err(Failed::new("rename", &path, why));
        }
        #[cfg(test)]
        {
            if let Err(why) = fault::at(fault::Point::AfterRename) {
                return Err(Failed::new("sync the directory", &self.path, why));
            }
        }
        self.prove()?;
        self.sync()
    }

    /// Remove the file `name` and prove that it is gone and stays gone: an
    /// absent file is gone already. The directory is synced either way.
    ///
    /// # Errors
    ///
    /// [`Failed`] for the first step that failed; the file may be gone.
    pub(crate) fn remove(&self, name: &str) -> Result<(), Failed> {
        let path = self.file(name);
        self.prove()?;
        #[cfg(test)]
        {
            if let Err(why) = fault::at(fault::Point::Remove) {
                return Err(Failed::new("unlink", &path, why));
            }
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(why) if why.kind() == io::ErrorKind::NotFound => {}
            Err(why) => return Err(Failed::new("unlink", &path, why)),
        }
        #[cfg(test)]
        {
            super::classified_hook::run(&path);
        }
        match node_meta(&path) {
            Err(why) if why.kind() == io::ErrorKind::NotFound => {}
            Err(why) => return Err(Failed::new("prove it gone", &path, why)),
            Ok(_) => return Err(Failed::new("prove it gone", &path, "it is there")),
        }
        #[cfg(test)]
        {
            if let Err(why) = fault::at(fault::Point::AfterRemove) {
                return Err(Failed::new("sync the directory", &self.path, why));
            }
        }
        self.prove()?;
        self.sync()
    }

    /// Whether the path still names the directory this holds: the words of
    /// why not.
    fn proven(&self) -> Result<(), String> {
        let node = node_meta(&self.path).map_err(|why| format!("unreadable: {why}"))?;
        if node.is_dir() && (node.dev(), node.ino()) == self.id {
            Ok(())
        } else {
            Err("was replaced while ae web runs".to_owned())
        }
    }

    /// [`PrivateDir::proven`] as a failed step.
    pub(crate) fn prove(&self) -> Result<(), Failed> {
        self.proven()
            .map_err(|why| Failed::new("prove the directory", &self.path, why))
    }

    fn sync(&self) -> Result<(), Failed> {
        self.handle
            .sync_all()
            .map_err(|why| Failed::new("sync the directory", &self.path, why))
    }

    /// A new temp beside `name`, created exclusively: a name that is taken is
    /// skipped and never removed, so what is behind it stays.
    fn temp(&self, name: &str) -> Result<(PathBuf, File), Failed> {
        loop {
            let temp = self.file(&format!(
                "{name}.{}.{}.new",
                std::process::id(),
                TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(FILE_MODE)
                .open(&temp)
            {
                Ok(file) => return Ok((temp, file)),
                Err(why) if why.kind() == io::ErrorKind::AlreadyExists => {}
                Err(why) => return Err(Failed::new("create a temporary file", &temp, why)),
            }
        }
    }
}

/// Set the exact mode of a new temp on its handle, prove it, then write it
/// whole and sync it.
fn fill(file: &mut File, temp: &Path, bytes: &[u8]) -> Result<(), Failed> {
    let set = file
        .set_permissions(Permissions::from_mode(FILE_MODE))
        .and_then(|()| file.metadata())
        .map_err(|why| Failed::new("set the mode", temp, why))?;
    if set.mode() & MODE_BITS != FILE_MODE {
        return Err(Failed::new("set the mode", temp, "it is not 0600"));
    }
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|why| Failed::new("write", temp, why))
}

/// Custody of a regular file. Only a read-only credential may also be 0400.
#[derive(Clone, Copy)]
pub(crate) enum FileMode {
    ReadWrite,
    Credential,
}

fn prove_file(path: &Path, meta: &Metadata, owner: u32, mode: FileMode) -> Result<(), Refusal> {
    if let Some(what) = nonregular_leg(meta.file_type()) {
        return Err(Refusal::new(path, format!("is {what}")));
    }
    let bits = meta.mode() & MODE_BITS;
    match (mode, bits) {
        (_, FILE_MODE) | (FileMode::Credential, 0o400) => {}
        (FileMode::ReadWrite, _) => {
            return Err(Refusal::new(
                path,
                format!("its mode is {bits:04o}, not 0600"),
            ));
        }
        (FileMode::Credential, _) => {
            return Err(Refusal::new(path, "its mode must be 0400 or 0600"));
        }
    }
    if meta.uid() != owner {
        return Err(Refusal::new(path, "is owned by another user"));
    }
    Ok(())
}

fn hold_file(path: &Path, owner: u32, mode: FileMode) -> Result<Option<(File, Metadata)>, Refusal> {
    let Some(flags) = HOLD_FLAGS else {
        return Err(unopenable(path));
    };
    let node = match node_meta(path) {
        Ok(node) => node,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(why) => return Err(unreadable(path, &why)),
    };
    prove_file(path, &node, owner, mode)?;
    #[cfg(test)]
    {
        super::classified_hook::run(path);
    }
    let file = open_held(path, flags).map_err(|why| unreadable(path, &why))?;
    let held = file.metadata().map_err(|why| unreadable(path, &why))?;
    prove_file(path, &held, owner, mode)?;
    Ok(Some((file, held)))
}

fn read_capped(file: &File, path: &Path, cap: u64) -> Result<Vec<u8>, Refusal> {
    let mut body = Vec::new();
    file.take(cap.saturating_add(1))
        .read_to_end(&mut body)
        .map_err(|why| unreadable(path, &why))?;
    if body.len() as u64 > cap {
        return Err(Refusal::new(path, format!("is over {cap} bytes")));
    }
    Ok(body)
}

/// Read a configured private file under the custody of the real home owner's
/// UID. The bytes and identity come from the same held file. No directory is
/// created or chmodded; a changed file during the read is refused.
pub(crate) fn read_owned_file(
    home: &Path,
    path: &Path,
    mode: FileMode,
    cap: u64,
) -> Result<(Vec<u8>, Identity), Refusal> {
    let flags = HOLD_FLAGS.ok_or_else(|| unopenable(home))?;
    let root = open_held(&home.join("."), flags).map_err(|why| unreadable(home, &why))?;
    let owner = root.metadata().map_err(|why| unreadable(home, &why))?.uid();
    let (file, held) =
        hold_file(path, owner, mode)?.ok_or_else(|| Refusal::new(path, "is absent"))?;
    let identity =
        Identity::from_meta(&held).ok_or_else(|| Refusal::new(path, "is not regular"))?;
    let bytes = read_capped(&file, path, cap)?;
    let after = file.metadata().map_err(|why| unreadable(path, &why))?;
    let named = node_meta(path).map_err(|why| unreadable(path, &why))?;
    for meta in [&after, &named] {
        prove_file(path, meta, owner, mode)?;
        if Identity::from_meta(meta) != Some(identity) {
            return Err(Refusal::new(path, "changed during the read"));
        }
    }
    Ok((bytes, identity))
}

/// For a target without a spelled flag pair ([`HOLD_FLAGS`]).
fn unopenable(path: &Path) -> Refusal {
    Refusal::new(
        path,
        "cannot be opened without following a link on this system",
    )
}

fn unreadable(path: &Path, why: &io::Error) -> Refusal {
    Refusal::new(path, format!("unreadable: {why}"))
}

/// Why a node is no directory.
fn not_a_dir(path: &Path, meta: &Metadata) -> Refusal {
    let what = nonregular_leg(meta.file_type()).unwrap_or("a regular file");
    Refusal::new(path, format!("is {what}"))
}

/// A step of [`PrivateDir`] that a test makes fail, once, on this thread.
#[cfg(test)]
pub(crate) mod fault {
    use std::cell::RefCell;
    use std::io;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Point {
        BeforeRename,
        AfterRename,
        Remove,
        AfterRemove,
    }

    thread_local! {
        static ARMED: RefCell<Vec<Point>> = const { RefCell::new(Vec::new()) };
    }

    /// The next pass of `point` fails on this thread.
    pub(crate) fn arm(point: Point) {
        ARMED.with_borrow_mut(|armed| armed.push(point));
    }

    /// Fail when `point` is armed, and disarm it once.
    pub(super) fn at(point: Point) -> io::Result<()> {
        ARMED.with_borrow_mut(
            |armed| match armed.iter().position(|armed| *armed == point) {
                Some(at) => {
                    armed.remove(at);
                    Err(io::Error::other("a test made this step fail"))
                }
                None => Ok(()),
            },
        )
    }
}

#[cfg(test)]
mod tests;
