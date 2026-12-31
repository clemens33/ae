//! A live session's files, and the only writes to them.
//!
//! The path/lock invariant is structural. Write ownership lives in this
//! facade and is defended by a conservative source tripwire rather than
//! convention:
//!
//! * **one spelling.** A session file's name, and the `.lock` beside it, are
//!   written HERE and nowhere else. A second spelling of a lock is how one
//!   mutual exclusion silently becomes two, so `tests/it/doors.rs` trips when
//!   production code names one of these files in one of its guarded forms.
//! * **one locked append, one retention transaction.**
//!   [`SessionStore::append_event`], [`SessionStore::append_event_decided`]
//!   and [`SessionStore::append_memo`] are the only appenders of a session
//!   file, and [`SessionStore::retain_events`] is
//!   the only replacement of the event container. The primitives under them
//!   are private, so the owned append and replacement paths stay explicit.
//!   Each append is one transaction: take `<file>.lock`, append, `fdatasync`,
//!   and on any failure cut the file back to the length it had. A caller is
//!   told "recorded" only once the bytes are durable, which is what lets
//!   [`crate::telegram`] read the ledger by offset between the explicit
//!   resume-time retention replacements.
//!
//! [`open`] does no IO. It is a directory, so holding a store commits a caller
//! to nothing and costs nothing.
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub(crate) mod binding;
pub(crate) mod private;

/// The event container's file name, kept across every flip.
pub const EVENTS: &str = "events.jsonl";

/// The event log's resume-time retention, in lines.
pub const EVENTS_KEEP: usize = 1000;

/// The memo container.
pub const MEMO: &str = "memo.tsv";

/// The session's own record — roster, mode, origin, goal.
pub const META: &str = "meta";

/// What the console's composer holds and has not had delivered.
pub const CONSOLE_DRAFT: &str = "console.draft";

/// The most a console draft may be.
pub const CONSOLE_DRAFT_CAP: u64 = 65_536;

/// The instance in a recovery record's name: one canonical lowercase UUID,
/// with no suffix, path component or lock spelling accepted. Legacy records
/// have no instance and are handled separately by their exact name.
///
/// This pure grammar is the hostile-state boundary exercised by the
/// `console_draft_name` fuzz target before any consumer discovers these files.
#[must_use]
pub fn console_draft_instance(name: &str) -> Option<&str> {
    let instance = name.strip_prefix(CONSOLE_DRAFT)?.strip_prefix('.')?;
    crate::archive::is_canonical_uuid(instance).then_some(instance)
}

/// The console's admission lock, beside the journal's and never it.
const CONSOLE_ADMISSION: &str = ".console-admission.lock";

/// The lease an `ae app` holds while it writes to the session.
const CONSOLE_WRITER: &str = ".console-writer.lock";
/// The pane-view lock: held by the one `ae app` showing this session's pane
/// for as long as its terminal is handed to that pane.
const PANE_VIEW: &str = ".pane-view.lock";

/// The goal setters' lock, beside the meta's and the journal's.
const GOAL_SETTER: &str = ".goal-setter.lock";

/// Serializes short draft mutations, independently of lifetime ownership.
const DRAFT_MUTATION: &str = ".console-draft-mutation.lock";

/// Admission, the in-flight delivery and its diagnostic target, per watchdog.
const WATCHDOG_ADMISSION: &str = ".watchdog.admission.lock";
const WATCHDOG_DELIVERY: &str = ".watchdog.delivery.lock";
/// A timeout hint, meaningful only while the dispatch lock is held.
pub(crate) const WATCHDOG_TARGET: &str = ".watchdog.delivery";

/// Closed registration-file names for End's snapshot inventory. Unknown locks
/// and publication temps remain user data, rather than suffix-based garbage.
pub(crate) fn registration_file(name: &str) -> bool {
    if [
        CONSOLE_ADMISSION,
        CONSOLE_WRITER,
        PANE_VIEW,
        GOAL_SETTER,
        DRAFT_MUTATION,
        WATCHDOG_ADMISSION,
        WATCHDOG_DELIVERY,
        WATCHDOG_TARGET,
        LAUNCH_ATTEMPT,
    ]
    .contains(&name)
        || [
            META,
            MEMO,
            EVENTS,
            crate::telegram::CURSOR_FILE,
            crate::teams::CURSOR_FILE,
        ]
        .iter()
        .any(|file| lock_path(Path::new(file)).as_os_str() == name)
    {
        return true;
    }
    name.strip_suffix(".lock")
        .is_some_and(|draft| console_draft_instance(draft).is_some())
}

/// The LAUNCH-ATTEMPT stamp: when ae last tried to put this session on a tmux
/// server.
///
/// Written BEFORE the create it is about: launch and resume stamp under the
/// lifecycle lock; spawn stamps before creating its window without that lock.
/// Every tool and seat owes a checked stamp: failure refuses the tmux create.
/// An attempt that then died between the create and the meta publication has
/// still left the moment behind. That is what makes it the evidence
/// [`crate::tmux::classify_absence`] can weigh against the host's boot time:
/// nothing else ae writes is both universal (every tool, every seat) and
/// earlier than the tmux session it describes.
pub const LAUNCH_ATTEMPT: &str = ".launch-attempt";

/// The most a launch-attempt stamp may be: one epoch and a newline. A larger
/// file at that name is damage, and reading it would let whoever planted it
/// size an allocation on the resume and listing paths.
pub const LAUNCH_ATTEMPT_CAP: u64 = 64;

/// What a launch-attempt stamp's BYTES say — the pure half of
/// [`SessionStore::launch_attempt`], and the one the fuzz lane drives.
///
/// The stamp is MANDATORY and carries no sentinel: it is written only when a
/// launch is about to happen, so the only thing it may say is a strictly
/// positive moment. A present stamp spelling anything else is damage.
///
/// ```
/// use ae::store::parse_launch_attempt;
/// use ae::tmux::Evidence;
/// assert_eq!(parse_launch_attempt(b"1789105855\n"), Evidence::At(1_789_105_855));
/// assert_eq!(parse_launch_attempt(b""), Evidence::Unreadable);
/// assert_eq!(parse_launch_attempt(b"\xff\xfe"), Evidence::Unreadable);
/// assert_eq!(parse_launch_attempt(b"0\n"), Evidence::Unreadable);
/// assert_eq!(parse_launch_attempt(b"-1\n"), Evidence::Unreadable);
/// ```
#[must_use]
pub fn parse_launch_attempt(body: &[u8]) -> crate::tmux::Evidence {
    use crate::tmux::Evidence;
    if body.len() as u64 > LAUNCH_ATTEMPT_CAP {
        return Evidence::Unreadable;
    }
    match std::str::from_utf8(body) {
        Ok(text) => Evidence::claim(text),
        Err(_) => Evidence::Unreadable,
    }
}

/// What a file's lock is called: its own name plus this. Appending it by hand
/// is how two writers end up on two different locks.
pub const LOCK_SUFFIX: &str = ".lock";

/// How long a locked append waits for the lock.
pub const LOCK_WAIT: Duration = Duration::from_secs(5);

/// How often the lock is retried while waiting.
const LOCK_POLL: Duration = Duration::from_millis(20);

/// The lock file beside `path`.
#[must_use]
pub fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(LOCK_SUFFIX);
    PathBuf::from(name)
}

/// Why a locked append did not happen: which step, on which path.
#[derive(Debug)]
pub enum Error {
    /// The lock could not be proved, opened or acquired.
    Lock(String, io::Error),
    /// The append itself failed (and was rolled back where it could be).
    Append(String, io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lock(path, cause) => write!(out, "could not lock {path}: {cause}"),
            Self::Append(path, cause) => write!(out, "could not append to {path}: {cause}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<Error> for io::Error {
    fn from(why: Error) -> Self {
        let kind = match &why {
            Error::Lock(_, cause) | Error::Append(_, cause) => cause.kind(),
        };
        Self::new(kind, why.to_string())
    }
}

/// One session file's classification — four states, never a bool.
///
/// Mirrors `tmux::Evidence` and `session::MetaRead`: a node that is not there,
/// a node that is there and readable, a node OBSERVED in a shape this reader
/// refuses before opening, and a regular node that exists and could not be
/// read. The difference between the last two is the whole reason this is not a
/// bool: an unreadable container is damage, and rendering it as an empty one is
/// the failure this type exists to prevent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceRead {
    /// Positive `NotFound`: nothing is at this path.
    Absent,
    /// A regular file, read whole.
    Ready(Vec<u8>),
    /// A node OBSERVED non-regular — directory, FIFO, socket, symlink, device.
    /// Rejected before any open: never followed, never blocking. Honest
    /// residual: a concurrent replacement between this observation and a read
    /// is not atomic, so the claim is "observed non-regular rejected before
    /// open", never atomicity.
    Invalid(String),
    /// A regular file that exists and could not be read.
    Unreadable(String),
}

impl SourceRead {
    /// A journal read as a reader that holds no journal lock takes it: ready
    /// bytes cut to their [`crate::event_text::complete_prefix`], every other
    /// classification as it is.
    #[must_use]
    pub fn complete(self) -> Self {
        match self {
            Self::Ready(mut bytes) => {
                bytes.truncate(crate::event_text::complete_prefix(&bytes).len());
                Self::Ready(bytes)
            }
            other => other,
        }
    }

    /// Whether [`Self::complete`] leaves bytes out: ready bytes with an
    /// [`crate::event_text::unterminated`] line.
    #[must_use]
    pub fn unterminated(&self) -> bool {
        matches!(self, Self::Ready(bytes) if crate::event_text::unterminated(bytes))
    }
}

/// Which non-regular leg a node's OWN file type is, in the one spelling every
/// gate in this module refuses by. `None` is returned EXACTLY for a regular
/// file — the only shape these gates open, because a FIFO write-open BLOCKS
/// until a reader appears and an open with `create(true)` FOLLOWS a symlink.
/// The proceed arm is the positive `is_file` test, never the FALLTHROUGH: a
/// node whose kind nobody enumerated is refused as "an unrecognized node"
/// rather than opened, because a fallback that proceeds is how a node no gate
/// classified still gets opened.
pub(crate) fn nonregular_leg(kind: std::fs::FileType) -> Option<&'static str> {
    use std::os::unix::fs::FileTypeExt as _;
    if kind.is_file() {
        None
    } else if kind.is_symlink() {
        Some("a symlink")
    } else if kind.is_dir() {
        Some("a directory")
    } else if kind.is_fifo() {
        Some("a fifo")
    } else if kind.is_socket() {
        Some("a socket")
    } else if kind.is_block_device() || kind.is_char_device() {
        Some("a device")
    } else {
        Some("an unrecognized node")
    }
}

/// Classify the node at `path` without ever opening a non-regular one.
#[must_use]
pub fn read_source(path: &Path) -> SourceRead {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: classifies the node itself WITHOUT following a link, before any open — see clippy.toml"
    )]
    let observed = std::fs::symlink_metadata(path);
    let shape = match observed {
        Ok(meta) => meta,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return SourceRead::Absent,
        Err(why) => return SourceRead::Unreadable(why.to_string()),
    };
    if let Some(what) = nonregular_leg(shape.file_type()) {
        return SourceRead::Invalid(what.to_owned());
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the classified read of a session source a human asked about — see clippy.toml"
    )]
    let read = std::fs::read(path);
    match read {
        Ok(bytes) => SourceRead::Ready(bytes),
        Err(why) if why.kind() == io::ErrorKind::NotFound => SourceRead::Absent,
        Err(why) => SourceRead::Unreadable(why.to_string()),
    }
}

/// A node over the cap a capped read was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Oversized;

/// [`read_source`] with a ceiling: the same classification, never opening a
/// non-regular node, and never reading past `cap` bytes — one byte more is
/// [`Oversized`], checked on the read itself because the size a stat saw was
/// a different moment.
///
/// # Errors
///
/// [`Oversized`] for a regular file longer than `cap`.
pub fn read_capped(path: &Path, cap: u64) -> Result<SourceRead, Oversized> {
    read_capped_identified(path, cap).read
}

/// One [`read_capped_identified`]: the read, the identity of the file it
/// opened, taken from the open handle BEFORE its bytes were read (`None` when
/// nothing was opened, or the handle's status failed), and the node status
/// (lstat) that classified the path before any open, or that status's
/// error kind.
#[derive(Debug)]
pub(crate) struct CappedRead {
    pub(crate) read: Result<SourceRead, Oversized>,
    pub(crate) opened: Option<Identity>,
    pub(crate) node: Result<std::fs::Metadata, io::ErrorKind>,
}

/// [`read_capped`], also naming the identity of the handle the bytes came
/// from, so a later status equal to it proves the same bytes (the in-place
/// same-length rewrite inside one timestamp tick excepted).
pub(crate) fn read_capped_identified(path: &Path, cap: u64) -> CappedRead {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: classifies the node itself WITHOUT following a link, before any open — see clippy.toml"
    )]
    let observed = std::fs::symlink_metadata(path);
    let shape = match observed {
        Ok(meta) => meta,
        Err(why) => {
            let read = if why.kind() == io::ErrorKind::NotFound {
                SourceRead::Absent
            } else {
                SourceRead::Unreadable(why.to_string())
            };
            return CappedRead {
                read: Ok(read),
                opened: None,
                node: Err(why.kind()),
            };
        }
    };
    let read = |read| CappedRead {
        read,
        opened: None,
        node: Ok(shape.clone()),
    };
    if let Some(what) = nonregular_leg(shape.file_type()) {
        return read(Ok(SourceRead::Invalid(what.to_owned())));
    }
    #[cfg(test)]
    {
        classified_hook::run(path);
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the classified, capped read of a file ae keeps for the console — see clippy.toml"
    )]
    let opened = File::open(path);
    let file = match opened {
        Ok(file) => file,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return read(Ok(SourceRead::Absent)),
        Err(why) => return read(Ok(SourceRead::Unreadable(why.to_string()))),
    };
    let identity = file
        .metadata()
        .ok()
        .and_then(|meta| Identity::from_meta(&meta));
    let done = |result| CappedRead {
        read: result,
        opened: identity,
        node: Ok(shape.clone()),
    };
    let mut body = Vec::new();
    if let Err(why) =
        io::Read::read_to_end(&mut io::Read::take(file, cap.saturating_add(1)), &mut body)
    {
        return done(Ok(SourceRead::Unreadable(why.to_string())));
    }
    if body.len() as u64 > cap {
        return done(Err(Oversized));
    }
    done(Ok(SourceRead::Ready(body)))
}

/// [`read_capped`] for a file whose node must never be followed, at the price
/// of one more guarantee: the OPEN itself refuses a link and never waits, so a
/// symlink or a FIFO swapped in between the classification and the open is
/// refused instead of followed or blocked on. The open carries `O_NOFOLLOW |
/// O_NONBLOCK` ([`HOLD_FLAGS`], through [`open_held`], the open the stamp hold
/// shares) and the handle's own status must say regular before one byte is
/// read. A target with no spelled flag pair reads
/// `Unreadable` and never opens anything: the caller loses only what it was
/// reading.
///
/// # Errors
///
/// [`Oversized`] for a regular file longer than `cap`.
pub(crate) fn read_nofollow_capped(path: &Path, cap: u64) -> Result<SourceRead, Oversized> {
    let Some(flags) = HOLD_FLAGS else {
        return Ok(SourceRead::Unreadable(
            "no spelled O_NOFOLLOW flag on this target".to_owned(),
        ));
    };
    match node_meta(path) {
        Ok(meta) => {
            if let Some(what) = nonregular_leg(meta.file_type()) {
                return Ok(SourceRead::Invalid(what.to_owned()));
            }
        }
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(SourceRead::Absent),
        Err(why) => return Ok(SourceRead::Unreadable(why.to_string())),
    }
    #[cfg(test)]
    {
        classified_hook::run(path);
    }
    let file = match open_held(path, flags) {
        Ok(file) => file,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(SourceRead::Absent),
        Err(why) => return Ok(SourceRead::Unreadable(why.to_string())),
    };
    let shape = match file.metadata() {
        Ok(meta) => meta.file_type(),
        Err(why) => return Ok(SourceRead::Unreadable(why.to_string())),
    };
    if let Some(what) = nonregular_leg(shape) {
        return Ok(SourceRead::Invalid(what.to_owned()));
    }
    let mut body = Vec::new();
    if let Err(why) =
        io::Read::read_to_end(&mut io::Read::take(file, cap.saturating_add(1)), &mut body)
    {
        return Ok(SourceRead::Unreadable(why.to_string()));
    }
    if body.len() as u64 > cap {
        return Err(Oversized);
    }
    Ok(SourceRead::Ready(body))
}

/// A one-shot hook between the classification and the open of
/// [`read_capped_identified`] (`cfg(test)` only): the instant a file seen as
/// regular can still vanish before it is opened.
#[cfg(test)]
pub(crate) mod classified_hook {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    type Hook = Box<dyn FnOnce()>;

    thread_local! {
        static ARMED: RefCell<Option<(PathBuf, Hook)>> = const { RefCell::new(None) };
    }

    /// The next classified read of `path` on this thread runs `hook` once,
    /// after the classification and before the open. A read of another path
    /// leaves it armed.
    pub(crate) fn arm(path: &Path, hook: impl FnOnce() + 'static) {
        ARMED.with(|armed| *armed.borrow_mut() = Some((path.to_owned(), Box::new(hook))));
    }

    /// Run and disarm the hook when `path` is the armed one. The hook runs
    /// after the cell is released, so it may read through the door itself.
    pub(super) fn run(path: &Path) {
        let hook = ARMED.with(|armed| {
            let mut armed = armed.borrow_mut();
            match armed.take() {
                Some((at, hook)) if at == path => Some(hook),
                other => {
                    *armed = other;
                    None
                }
            }
        });
        if let Some(hook) = hook {
            hook();
        }
    }
}

/// [`read_capped`] of the one file `name` directly inside `dir`, where `dir`
/// must itself be a directory — a link there is refused, never followed — and
/// `name` one plain file name. Checking `dir` and opening under it are two
/// steps: the residual is the one [`refuse_nonregular_lock_path`] names.
///
/// # Errors
///
/// [`Oversized`] for a regular file longer than `cap`.
pub fn read_capped_in(dir: &Path, name: &str, cap: u64) -> Result<SourceRead, Oversized> {
    if !plain_file_name(name) {
        return Ok(SourceRead::Invalid(format!(
            "{name:?} is not one file name"
        )));
    }
    if let Err(source) = body_directory(dir) {
        return Ok(source);
    }
    read_capped(&dir.join(name), cap)
}

fn plain_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/')
}

fn body_directory(dir: &Path) -> Result<(), SourceRead> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: classifies the directory itself WITHOUT following a link, before any open under it — see clippy.toml"
    )]
    let observed = std::fs::symlink_metadata(dir);
    match observed {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(meta) => {
            let what = nonregular_leg(meta.file_type()).unwrap_or("a regular file");
            Err(SourceRead::Invalid(format!("its directory is {what}")))
        }
        Err(why) if why.kind() == io::ErrorKind::NotFound => Err(SourceRead::Absent),
        Err(why) => Err(SourceRead::Unreadable(why.to_string())),
    }
}

/// A memo hit must admit exactly the directory and node the capped read does.
pub(crate) fn body_identity(dir: &Path, name: &str) -> Option<Identity> {
    if !plain_file_name(name) {
        return None;
    }
    body_directory(dir).ok()?;
    Identity::of(&dir.join(name), false)
}

/// Publish `bytes` at `path`, mode 0600, whole or not at all: an exclusive
/// temp beside it, `fsync`, rename — the shape
/// [`Store::stamp_launch_attempt`] uses. A failure anywhere leaves what was
/// at `path` untouched.
///
/// # Errors
///
/// A temp name that is taken, or the write, the `fsync` or the rename.
pub fn publish_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    publish_private_with(path, bytes, |from, to| std::fs::rename(from, to))
}

/// [`publish_private`] of the one file `name` directly inside `dir`, where
/// `dir` must itself be a directory — a link there is refused, never written
/// through — and `name` one plain file name. The residual between the check
/// and the publish is the one [`read_capped_in`] names.
///
/// # Errors
///
/// A name or directory refused, or the publish itself.
pub fn publish_private_in(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not one file name",
        ));
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: classifies the directory itself WITHOUT following a link, before any write under it — see clippy.toml"
    )]
    let observed = std::fs::symlink_metadata(dir)?;
    if !observed.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the directory is not a real directory",
        ));
    }
    publish_private(&dir.join(name), bytes)
}

/// Prove `dir` is a real directory — a link there is refused, never written
/// through — without writing anything under it.
///
/// # Errors
///
/// A directory that is absent, a link or not a directory, or one whose
/// metadata cannot be read.
pub fn prove_real_directory(dir: &Path) -> io::Result<()> {
    body_directory(dir).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the directory is not a real directory",
        )
    })
}

/// [`prove_real_directory`]'s verdict with its reason kept: `Ok` for a real
/// directory, [`SourceRead::Absent`], [`SourceRead::Invalid`] for a link or a
/// non-directory, and [`SourceRead::Unreadable`] when its metadata cannot be
/// read, which proves nothing either way.
///
/// # Errors
///
/// Every verdict but a real directory.
pub(crate) fn classify_directory(dir: &Path) -> Result<(), SourceRead> {
    body_directory(dir)
}

/// Prove a file can be created in the real directory `dir` and leave nothing
/// behind: the permission [`publish_private_in`] needs, shown BEFORE a caller
/// does something it could not afford to repeat. A name another writer holds
/// proves nothing, so this belongs under the lock that serializes them.
///
/// # Errors
///
/// A directory [`prove_real_directory`] refuses, a temp the directory will not
/// take, or one that could not be removed again.
pub fn prove_publishable(dir: &Path) -> io::Result<()> {
    prove_real_directory(dir)?;
    let probe = dir.join(format!(".probe.{}", std::process::id()));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&probe)?;
    std::fs::remove_file(&probe)
}

/// [`publish_private`] with its last step handed in, so a test can fail the
/// rename itself.
pub(crate) fn publish_private_with(
    path: &Path,
    bytes: &[u8],
    finish: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    publish_private_steps(path, bytes, sync_staged, finish)
}

/// Make a staged file durable before its rename.
fn sync_staged(file: &File) -> io::Result<()> {
    let synced = file.sync_all();
    #[cfg(test)]
    if synced.is_ok() {
        STAGED_SYNCS.with(|syncs| syncs.set(syncs.get() + 1));
    }
    synced
}

#[cfg(test)]
thread_local! {
    /// Staged files synced by [`sync_staged`] on this thread.
    static STAGED_SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`publish_private_with`] with the staged file's sync handed in too.
pub(crate) fn publish_private_steps(
    path: &Path,
    bytes: &[u8],
    sync: impl FnOnce(&File) -> io::Result<()>,
    finish: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(format!(".tmp.{}", std::process::id()));
    let temp = PathBuf::from(temp);
    // EXCLUSIVE, for the reason the launch stamp gives: `create_new` never
    // follows a link planted at the predictable name, and what is behind a
    // taken name may not be ours to remove.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let publish = file
        .write_all(bytes)
        .and_then(|()| sync(&file))
        .and_then(|()| finish(&temp, path));
    if let Err(why) = publish {
        let _ = std::fs::remove_file(&temp);
        return Err(why);
    }
    Ok(())
}

/// Whether a node is at a path, from its own metadata alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourcePresence {
    /// Positive `NotFound`: nothing is at this path.
    Absent,
    /// A regular file.
    Regular,
    /// A node OBSERVED non-regular, or one whose metadata could not be read:
    /// something is there, or cannot be proven not to be.
    Irregular(String),
}

/// Classify the node at `path` without following a link and without opening
/// it, so a caller that only asks whether something is there reads no bytes.
#[must_use]
pub fn source_presence(path: &Path) -> SourcePresence {
    match node_meta(path) {
        Ok(meta) => match nonregular_leg(meta.file_type()) {
            None => SourcePresence::Regular,
            Some(what) => SourcePresence::Irregular(what.to_owned()),
        },
        Err(why) if why.kind() == io::ErrorKind::NotFound => SourcePresence::Absent,
        Err(why) => SourcePresence::Irregular(why.to_string()),
    }
}

/// The node at `path` by its own metadata: never followed, never opened. The
/// statistics store validates what it read before its lock by this status
/// alone while it holds the lock.
///
/// # Errors
///
/// The status read's own failure, `NotFound` included.
pub(crate) fn node_meta(path: &Path) -> io::Result<std::fs::Metadata> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: whether a session source is there, by its own metadata alone — never followed, never opened — see clippy.toml"
    )]
    let observed = std::fs::symlink_metadata(path);
    observed
}

/// A journal's [`Identity`], read through a link as the journal readers open
/// it: `None` for anything but a regular file.
pub(crate) fn followed_identity(path: &Path) -> Option<Identity> {
    Identity::of(path, true)
}

/// What a regular file's own metadata says it is, read through a link as the
/// readers open it: device, inode, length, modification and change times to
/// the nanosecond, and its type and mode. A write, truncation, replacement,
/// `chmod` or `touch` changes at least one field, EXCEPT an in-place rewrite
/// of the same length inside one filesystem timestamp tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Identity {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    mode: u32,
}

impl Identity {
    /// The identity of the regular file at `path`; `None` for anything else,
    /// a dangling link or a metadata read that failed.
    fn of(path: &Path, follow: bool) -> Option<Self> {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: identifies the followed journal file or the body file itself without following a link, matching each reader's admission — see clippy.toml"
        )]
        let meta = if follow {
            std::fs::metadata(path)
        } else {
            std::fs::symlink_metadata(path)
        }
        .ok()?;
        Self::from_meta(&meta)
    }

    pub(crate) fn from_meta(meta: &std::fs::Metadata) -> Option<Self> {
        meta.is_file().then(|| Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
            mode: meta.mode(),
        })
    }

    pub(crate) const fn file_key(self) -> (u64, u64) {
        (self.dev, self.ino)
    }

    /// Device, inode, length, and modification and change times.
    pub(crate) const fn status(self) -> (u64, u64, u64, (i64, i64), (i64, i64)) {
        (self.dev, self.ino, self.len, self.mtime, self.ctime)
    }

    /// The file's length in bytes.
    #[cfg(test)]
    pub(crate) fn bytes(self) -> u64 {
        self.len
    }
}

/// One session's files, addressed by its meta directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStore {
    dir: PathBuf,
}

/// The event container's lock, held by one owner until dropped
/// ([`SessionStore::hold_events`]).
pub struct EventsHold {
    _publication: Option<binding::Publication>,
    _held: File,
    path: PathBuf,
}

impl EventsHold {
    /// The event container's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The container, read under this hold with [`read_source`]'s
    /// classification.
    #[must_use]
    pub fn read(&self) -> SourceRead {
        read_source(&self.path)
    }

    /// Append one event line under this hold, stamped as
    /// [`SessionStore::append_event`] stamps it.
    ///
    /// # Errors
    ///
    /// [`Error::Append`] when the append failed.
    pub fn append_event(&self, line: &str) -> Result<(), Error> {
        append(&self.path, stamp_event_records(line).as_bytes())
            .map_err(|why| Error::Append(self.path.display().to_string(), why))
    }
}

/// The store for the session whose meta directory is `dir`. No IO.
#[must_use]
pub fn open(dir: &Path) -> SessionStore {
    SessionStore {
        dir: dir.to_owned(),
    }
}

/// One writing process's recovery record in a session. The lifetime hold is
/// opened before any publication and outlives browse mode and delivery threads.
/// A lock file is unlinked only under the draft mutation guard, by the holder
/// of that lock: by [`DraftRecord::retire`] for its own, and by
/// [`DraftRecord::claim_next`] for the orphan it renamed away. Every taker of a
/// draft lock holds that guard first, so none can open the old inode and a new
/// one at the same time.
#[derive(Debug)]
pub struct DraftRecord {
    path: PathBuf,
    incarnation: DraftIncarnation,
    lifetime: File,
    /// The generation the latest [`Claim`] carries; 0 when none is open.
    claimed: AtomicU64,
}

/// The last claim generation handed out in this process: unique across every
/// [`DraftRecord`], so a claim from an earlier record at the same path never
/// matches a later one.
static CLAIM_GENERATIONS: AtomicU64 = AtomicU64::new(0);

/// The step a test runs inside [`DraftRecord::claim_next`] between the
/// unlink of the source's lock file and the rename: test builds only.
#[cfg(test)]
type BeforeRename = Box<dyn FnMut(&Path, &Path)>;

#[cfg(test)]
thread_local! {
    static BEFORE_RENAME: std::cell::RefCell<Option<BeforeRename>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `run` with `hook` called by every [`DraftRecord::claim_next`] on this
/// thread just before its rename, with the source and the destination; the
/// hook is gone again when `run` returns.
#[cfg(test)]
pub(crate) fn with_before_rename<R>(
    hook: impl FnMut(&Path, &Path) + 'static,
    run: impl FnOnce() -> R,
) -> R {
    BEFORE_RENAME.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    let result = run();
    BEFORE_RENAME.with(|slot| *slot.borrow_mut() = None);
    result
}

/// The test step [`with_before_rename`] installed, if any.
#[cfg(test)]
fn before_rename(source: &Path, destination: &Path) {
    let hook = BEFORE_RENAME.with(|slot| slot.borrow_mut().take());
    if let Some(mut hook) = hook {
        hook(source, destination);
        BEFORE_RENAME.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_none() {
                *slot = Some(hook);
            }
        });
    }
}

/// The step a test runs inside [`DraftRecord::scan`] for each candidate,
/// before its lifetime hold is tried: test builds only.
#[cfg(test)]
type BeforeHold = Box<dyn FnMut(&Path)>;

#[cfg(test)]
thread_local! {
    static BEFORE_HOLD: std::cell::RefCell<Option<BeforeHold>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `run` with `hook` called on this thread for every candidate an orphan
/// scan selects, before its hold; the hook is gone again when `run` returns.
#[cfg(test)]
pub(crate) fn with_before_hold<R>(hook: impl FnMut(&Path) + 'static, run: impl FnOnce() -> R) -> R {
    BEFORE_HOLD.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    let result = run();
    BEFORE_HOLD.with(|slot| *slot.borrow_mut() = None);
    result
}

/// The test step [`with_before_hold`] installed, if any.
#[cfg(test)]
fn before_hold(source: &Path) {
    let hook = BEFORE_HOLD.with(|slot| slot.borrow_mut().take());
    if let Some(mut hook) = hook {
        hook(source);
        BEFORE_HOLD.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_none() {
                *slot = Some(hook);
            }
        });
    }
}

/// What a recovery read says of a record whose line a busy steer may have
/// typed: it is never restored or offered.
pub(crate) const HELD_LINE: &str = "held: it may have landed in the running turn";

/// What one orphan scan ([`DraftRecord::scan`]) did.
enum Scan {
    /// No candidate was taken.
    Nothing,
    /// The legacy record's read, which neither caller passes over.
    Legacy(Result<SourceRead, Oversized>),
    /// A candidate is now this record: the bytes as read under its hold.
    Moved(Vec<u8>, bool),
    /// The other legacy claimant won the rename.
    Lost,
    /// The lock file's removal or the rename failed.
    Failed(io::Error),
}

/// An orphan's bytes, renamed onto the claiming writer's own record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// The claiming writer's own record, where the bytes now are.
    pub(crate) record: PathBuf,
    /// Which claim of that writer this is: two claims of equal bytes differ.
    pub(crate) generation: u64,
    /// The bytes as claimed.
    pub(crate) bytes: Vec<u8>,
}

/// What [`DraftRecord::consume`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consumed {
    /// The claimed bytes were still the record's; the record is removed.
    Done,
    /// Another writer, a later claim or an edit owns the record; nothing removed.
    Stale,
}

/// Directory identity plus the session UUID, when this is a real session.
/// UUID-less scratch directories retain only the directory identity proof.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DraftIncarnation {
    directory: (u64, u64),
    session_id: Option<String>,
}

impl DraftIncarnation {
    pub(crate) fn read(dir: &Path) -> io::Result<Self> {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: binds a draft to its real directory without following a replacement link"
        )]
        let node = std::fs::symlink_metadata(dir)?;
        if !node.is_dir() {
            return Err(io::Error::other("draft directory is not a real directory"));
        }
        let session_id = match read_source(&dir.join(META)) {
            SourceRead::Absent => None,
            SourceRead::Ready(bytes) => {
                let text = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
                crate::meta::Meta::parse(text)
                    .session_id()
                    .map(str::to_owned)
            }
            SourceRead::Invalid(why) | SourceRead::Unreadable(why) => {
                return Err(io::Error::other(why));
            }
        };
        Ok(Self {
            directory: (node.dev(), node.ino()),
            session_id,
        })
    }
}

// App writer UUIDs use version 8 so a rename onto a writer preserves the
// warning even for a plain legacy line after a crash. Unsent composers
// keep version 4. Both are ordinary draft names for older readers.
const UUID_VERSION: std::ops::Range<usize> = 14..15;
const WRITER_VERSION: &str = "8";

impl DraftRecord {
    pub(crate) fn writer_instance(mut uuid: String) -> String {
        uuid.replace_range(UUID_VERSION, WRITER_VERSION);
        uuid
    }

    /// Under the mutation guard, wait up to 250 ms for this instance's lifetime
    /// lock. A child can inherit the previous hold briefly between fork and exec.
    ///
    /// # Errors
    ///
    /// An invalid instance, unreadable incarnation, or either lock's failure.
    pub fn open(dir: &Path, instance: &str) -> io::Result<Self> {
        let name = format!("{CONSOLE_DRAFT}.{instance}");
        if console_draft_instance(&name).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid draft instance",
            ));
        }
        let _mutation = open(dir).draft_mutation(LOCK_WAIT)?;
        let incarnation = DraftIncarnation::read(dir).map_err(|why| {
            io::Error::new(
                why.kind(),
                format!("draft session {}: {why}", dir.display()),
            )
        })?;
        let path = dir.join(name);
        let lifetime_path = lock_path(&path);
        let lifetime = lock(&lifetime_path, Duration::from_millis(250)).map_err(|why| {
            let what = if why.kind() == io::ErrorKind::WouldBlock {
                "the draft lifetime lock is not free"
            } else {
                "the draft lifetime lock is not usable"
            };
            io::Error::new(
                why.kind(),
                format!("{what} ({}: {why})", lifetime_path.display()),
            )
        })?;
        Ok(Self {
            path,
            incarnation,
            lifetime,
            claimed: AtomicU64::new(0),
        })
    }

    /// Keep the lifetime hold and outstanding claim when the session moves.
    /// Mutation still proves the directory and session under the guard.
    pub(crate) fn follow(&mut self, dir: &Path) -> bool {
        if DraftIncarnation::read(dir).as_ref().ok() != Some(&self.incarnation) {
            return false;
        }
        let Some(name) = self.path.file_name() else {
            return false;
        };
        self.path = dir.join(name);
        true
    }

    pub(crate) fn incarnation(&self) -> &DraftIncarnation {
        &self.incarnation
    }

    /// Read-only cache proof: an unavailable UUID or directory is unknown.
    /// Mutation still rechecks the complete incarnation under its guard.
    pub(crate) fn is_current(&self) -> Option<bool> {
        let now = DraftIncarnation::read(self.path.parent()?).ok()?;
        if now.directory != self.incarnation.directory {
            return Some(false);
        }
        match (&now.session_id, &self.incarnation.session_id) {
            (Some(now), Some(original)) => Some(now == original),
            (None, None) => Some(true),
            _ => None,
        }
    }

    /// Publish this instance's draft bytes.
    ///
    /// # Errors
    ///
    /// A draft over the cap, a busy guard, a stale incarnation, or publication failure.
    pub fn publish(&self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 > CONSOLE_DRAFT_CAP {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a draft over {CONSOLE_DRAFT_CAP} bytes"),
            ));
        }
        let _mutation = self.mutation()?;
        publish_private(&self.path, bytes)
    }

    /// One edit may combine several returned asks and the text typed since.
    /// Write under the same provenance as the next delivery and remove the
    /// superseded copies only once the combined line is safe. A checkpoint
    /// or takeover never queues behind a delivery's guard.
    pub(crate) fn checkpoint(
        &self,
        mut bytes: Vec<u8>,
        claim: Option<(&Self, &mut Claim)>,
        returned: &[&Self],
        wait: Duration,
    ) -> io::Result<()> {
        let _mutation = self.mutation_for(wait)?;
        let owner = claim
            .as_ref()
            .map(|(writer, _)| *writer)
            .or_else(|| returned.first().copied())
            .unwrap_or(self);
        if returned.iter().copied().chain([owner]).any(|file| {
            file.incarnation != self.incarnation || file.path.parent() != self.path.parent()
        }) {
            return Err(io::Error::other("the session changed"));
        }
        if let Some((_, proof)) = &claim {
            let old = read_capped(&owner.path, CONSOLE_DRAFT_CAP);
            if proof.record != owner.path
                || proof.generation != owner.claimed.load(Ordering::SeqCst)
                || !match old {
                    Ok(SourceRead::Ready(line)) => line == proof.bytes,
                    Ok(SourceRead::Absent) => proof.bytes.is_empty(),
                    _ => false,
                }
            {
                return Err(io::Error::other("the kept line changed"));
            }
        }
        if !returned.is_empty()
            && !bytes.is_empty()
            && !bytes.starts_with(b"@")
            && let Ok(SourceRead::Ready(raw)) = read_capped(&owner.path, CONSOLE_DRAFT_CAP)
            && let Some(prefix) = raw
                .split(u8::is_ascii_whitespace)
                .next()
                .filter(|head| head.starts_with(b"@"))
        {
            bytes = [prefix, b" ", &bytes].concat();
        }
        if bytes.len() as u64 > CONSOLE_DRAFT_CAP {
            return Err(io::Error::other("the edited line is over the draft limit"));
        }
        if bytes.is_empty() {
            remove_record(&owner.path)?;
        } else {
            publish_private(&owner.path, &bytes)?;
        }
        if let Some((_, proof)) = claim {
            proof.bytes = bytes;
        }
        for file in returned.iter().copied().chain([self]) {
            if file.path != owner.path {
                remove_record(&file.path)?;
            }
        }
        Ok(())
    }

    /// A positive fleet read dropped the composer. Its session id can
    /// already have changed in place. Only remove our own checkpoint in
    /// the original directory, while its name still has our lifetime lock.
    pub(crate) fn discard_checkpoint(self) -> io::Result<()> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        let _mutation = open(dir).draft_mutation(Duration::from_millis(200))?;
        let lock = lock_path(&self.path);
        if DraftIncarnation::read(dir)?.directory == self.incarnation.directory
            && names_file(&lock, &self.lifetime)?
        {
            remove_record(&self.path)?;
            remove_if_present(&lock)?;
        }
        Ok(())
    }

    /// Retire an empty checkpoint only if the guard is immediately free.
    pub(crate) fn release_empty(self) {
        if let Ok(_mutation) = self.mutation_for(Duration::ZERO) {
            let _ = remove_if_present(&lock_path(&self.path));
        }
    }

    /// Stand `proof` beside the waiting line this record now holds: ae saved
    /// it as queued and typed no byte of it. A proof that cannot be written
    /// only leaves the careful words.
    pub(crate) fn mark_queued(&self, proof: &[u8]) {
        let _ = publish_private(&queued_mark(&self.path), proof);
    }

    /// The session directory this record lives in.
    #[must_use]
    pub fn dir(&self) -> Option<PathBuf> {
        self.path.parent().map(Path::to_path_buf)
    }

    /// Publish `bytes` only while this instance's own record is absent or
    /// empty, under one guard; whether they were published.
    ///
    /// # Errors
    ///
    /// A draft over the cap, a busy guard, a stale incarnation, an own record
    /// that cannot be read, or publication failure.
    pub fn publish_if_empty(&self, bytes: &[u8]) -> io::Result<bool> {
        if bytes.len() as u64 > CONSOLE_DRAFT_CAP {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("a draft over {CONSOLE_DRAFT_CAP} bytes"),
            ));
        }
        let _mutation = self.mutation()?;
        match read_capped(&self.path, CONSOLE_DRAFT_CAP) {
            Ok(SourceRead::Absent) => {}
            Ok(SourceRead::Ready(own)) if own.is_empty() => {}
            Ok(SourceRead::Ready(_)) => return Ok(false),
            Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why)) => {
                return Err(io::Error::other(why));
            }
            Err(Oversized) => return Err(io::Error::other("own draft over the cap")),
        }
        publish_private(&self.path, bytes).map(|()| true)
    }

    /// Drop this instance's draft; none there is no failure.
    ///
    /// # Errors
    ///
    /// A busy guard, a stale incarnation, or the removal's failure.
    pub fn clear(&self) -> io::Result<()> {
        let _mutation = self.mutation()?;
        remove_record(&self.path)
    }

    /// This record's own line as a claim of its own: the Send that carries
    /// the restored line removes it once verified. Its latest claim is kept;
    /// a record with none gets a fresh one. `None` while it holds no line.
    ///
    /// # Errors
    ///
    /// A busy guard or a stale incarnation.
    pub fn claim_own(&self) -> io::Result<Option<Claim>> {
        self.claim_own_where(&|_| true)
    }

    /// [`Self::claim_own`] of a line `keep` accepts: one it refuses is never
    /// claimed, and stays where it is.
    ///
    /// # Errors
    ///
    /// A busy guard or a stale incarnation.
    pub(crate) fn claim_own_where(
        &self,
        keep: &dyn Fn(&[u8]) -> bool,
    ) -> io::Result<Option<Claim>> {
        let _mutation = self.mutation()?;
        let bytes = match read_capped(&self.path, CONSOLE_DRAFT_CAP) {
            Ok(SourceRead::Ready(bytes)) if !bytes.is_empty() && keep(&bytes) => bytes,
            _ => return Ok(None),
        };
        let mut generation = self.claimed.load(Ordering::SeqCst);
        if generation == 0 {
            generation = CLAIM_GENERATIONS.fetch_add(1, Ordering::SeqCst) + 1;
            self.claimed.store(generation, Ordering::SeqCst);
        }
        Ok(Some(Claim {
            record: self.path.clone(),
            generation,
            bytes,
        }))
    }

    /// This record's own bytes, read under the mutation guard; no orphan is
    /// ever claimed.
    ///
    /// # Errors
    ///
    /// [`Oversized`] for a record over the cap.
    pub fn own(&self) -> Result<SourceRead, Oversized> {
        let _mutation = match self.mutation() {
            Ok(held) => held,
            Err(why) => return Ok(SourceRead::Unreadable(why.to_string())),
        };
        read_capped(&self.path, CONSOLE_DRAFT_CAP)
    }

    /// Own bytes take precedence. Otherwise claim at most one orphan by
    /// renaming it under this lifetime hold; the bytes remain on disk until a
    /// confirmed send or an explicit discard. The boolean distinguishes an
    /// orphan offer from an own-instance restore.
    pub fn recover(&self) -> (Result<SourceRead, Oversized>, bool) {
        self.recover_where(&|_| true)
    }

    /// [`Self::recover`] of lines `keep` accepts. Own bytes it refuses read as
    /// unreadable and claim nothing; an orphan it refuses is skipped where it
    /// is, never renamed, read back or offered.
    pub(crate) fn recover_where(
        &self,
        keep: &dyn Fn(&[u8]) -> bool,
    ) -> (Result<SourceRead, Oversized>, bool) {
        let _mutation = match self.mutation() {
            Ok(held) => held,
            Err(why) => return (Ok(SourceRead::Unreadable(why.to_string())), false),
        };
        let own = read_capped(&self.path, CONSOLE_DRAFT_CAP);
        match &own {
            Ok(SourceRead::Absent) => {}
            Ok(SourceRead::Ready(bytes)) if bytes.is_empty() => {}
            Ok(SourceRead::Ready(bytes)) if !keep(bytes) => {
                return (Ok(SourceRead::Unreadable(HELD_LINE.to_owned())), false);
            }
            _ => return (own, false),
        }
        match self.scan(keep, false) {
            Ok(Scan::Moved(..)) => (read_capped(&self.path, CONSOLE_DRAFT_CAP), true),
            // The other legacy claimant won. Never rescan or manufacture
            // a new record from the stale read; this acquisition is done.
            Ok(Scan::Lost) => (read_capped(&self.path, CONSOLE_DRAFT_CAP), false),
            Ok(Scan::Legacy(read)) => (read, false),
            Ok(Scan::Failed(why)) => (Ok(SourceRead::Unreadable(why.to_string())), false),
            Ok(Scan::Nothing) | Err(_) => (own, false),
        }
    }

    /// Claim the oldest orphan for a new send: [`Self::recover`]'s choice, the
    /// unlink of that orphan's lock file while its hold is still taken, then
    /// the rename. A failed unlink leaves the orphan where it was. While this
    /// record holds bytes of its own, nothing is claimed, so one offer stands
    /// at a time.
    ///
    /// # Errors
    ///
    /// A busy guard, a stale incarnation, an own or legacy record that cannot
    /// be read, or a failed listing, rename or unlink.
    pub fn claim_next(&self) -> io::Result<Option<Claim>> {
        Ok(self.claim_next_where(&|_| true)?.map(|(claim, _)| claim))
    }

    /// [`Self::claim_next`] of an orphan `keep` accepts: one it refuses is
    /// skipped where it is, and the next is tried.
    ///
    /// # Errors
    ///
    /// As [`Self::claim_next`].
    /// The flag marks a legacy line, including a claim by a previous writer.
    pub(crate) fn claim_next_where(
        &self,
        keep: &dyn Fn(&[u8]) -> bool,
    ) -> io::Result<Option<(Claim, bool)>> {
        let _mutation = self.mutation()?;
        match read_capped(&self.path, CONSOLE_DRAFT_CAP) {
            Ok(SourceRead::Absent) => {}
            Ok(SourceRead::Ready(bytes)) if bytes.is_empty() => {}
            Ok(SourceRead::Ready(_)) => return Ok(None),
            Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why)) => {
                return Err(io::Error::other(why));
            }
            Err(Oversized) => return Err(io::Error::other("own draft over the cap")),
        }
        let (bytes, legacy) = match self.scan(keep, true)? {
            Scan::Moved(bytes, legacy) => (bytes, legacy),
            Scan::Nothing | Scan::Lost => return Ok(None),
            Scan::Legacy(Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why))) => {
                return Err(io::Error::other(why));
            }
            Scan::Legacy(_) => return Err(io::Error::other("legacy draft over the cap")),
            Scan::Failed(why) => return Err(why),
        };
        let generation = CLAIM_GENERATIONS.fetch_add(1, Ordering::SeqCst) + 1;
        self.claimed.store(generation, Ordering::SeqCst);
        let claim = Claim {
            record: self.path.clone(),
            generation,
            bytes,
        };
        Ok(Some((claim, legacy)))
    }

    /// Move a recovered composer onto its own fresh lifetime hold before
    /// any delivery can borrow the claiming writer. Both holds must belong
    /// to the same incarnation and the exact claim must still stand.
    pub(crate) fn separate(&self, claim: &Claim, target: &Self) -> io::Result<()> {
        let _mutation = self.mutation()?;
        if self.incarnation != target.incarnation
            || self.path.parent() != target.path.parent()
            || !matches!(
                read_capped(&target.path, CONSOLE_DRAFT_CAP),
                Ok(SourceRead::Absent)
            )
            || claim.record != self.path
            || claim.generation != self.claimed.load(Ordering::SeqCst)
            || !matches!(read_capped(&self.path, CONSOLE_DRAFT_CAP), Ok(SourceRead::Ready(bytes)) if bytes == claim.bytes)
        {
            return Err(io::Error::other("the recovered draft changed"));
        }
        std::fs::rename(&self.path, &target.path)?;
        self.claimed.store(0, Ordering::SeqCst);
        Ok(())
    }

    /// The one orphan walk of [`Self::recover_where`] and
    /// [`Self::claim_next_where`], under the caller's mutation guard: for each
    /// candidate the test seam, its zero-wait lifetime hold (legacy has none:
    /// rename itself chooses its one winner, and every lock error means unknown
    /// or live, so skip), its bytes read AFTER that hold (another claimant may
    /// have moved it since discovery), `keep` on those bytes, and only then,
    /// with `unlink` the removal of its lock file while the hold is taken, the
    /// rename onto this record.
    ///
    /// # Errors
    ///
    /// The listing's failure.
    fn scan(&self, keep: &dyn Fn(&[u8]) -> bool, unlink: bool) -> io::Result<Scan> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        for name in draft_names(dir)? {
            let source = dir.join(&name);
            if source == self.path {
                continue;
            }
            #[cfg(test)]
            {
                before_hold(&source);
            }
            let legacy = name == CONSOLE_DRAFT;
            let source_hold = if legacy {
                None
            } else {
                match lock(&lock_path(&source), Duration::ZERO) {
                    Ok(held) => Some(held),
                    Err(_) => continue,
                }
            };
            let bytes = match read_capped(&source, CONSOLE_DRAFT_CAP) {
                Ok(SourceRead::Ready(bytes)) if !bytes.is_empty() => bytes,
                Ok(SourceRead::Absent | SourceRead::Ready(_)) => continue,
                read if legacy => return Ok(Scan::Legacy(read)),
                // An instance's unreadable record.
                _ => continue,
            };
            if !keep(&bytes) {
                continue;
            }
            // Every taker of a lifetime lock takes it under the mutation
            // guard held here, so nobody locks a new file at this path before
            // the rename.
            if unlink
                && source_hold.is_some()
                && let Err(why) = remove_if_present(&lock_path(&source))
            {
                return Ok(Scan::Failed(why));
            }
            #[cfg(test)]
            if unlink {
                before_rename(&source, &self.path);
            }
            // A proof left at this path must never speak for the claimed line.
            if let Err(why) = drop_queued_mark(&self.path) {
                return Ok(Scan::Failed(why));
            }
            return Ok(match std::fs::rename(&source, &self.path) {
                Ok(()) => {
                    // Lost on the way, the proof only leaves the careful words.
                    let _ = std::fs::rename(queued_mark(&source), queued_mark(&self.path));
                    let writer = console_draft_instance(&name)
                        .is_some_and(|id| id.get(UUID_VERSION) == Some(WRITER_VERSION));
                    Scan::Moved(bytes, legacy || writer)
                }
                Err(why) if why.kind() == io::ErrorKind::NotFound => Scan::Lost,
                Err(why) => Scan::Failed(why),
            });
        }
        Ok(Scan::Nothing)
    }

    /// Remove the claimed bytes after their send was verified: only this
    /// writer's latest claim, and only while the record still holds exactly
    /// those bytes.
    ///
    /// # Errors
    ///
    /// A busy guard, a stale incarnation, or the removal's failure.
    pub fn consume(&self, claim: &Claim) -> io::Result<Consumed> {
        let _mutation = self.mutation()?;
        if claim.record != self.path || claim.generation != self.claimed.load(Ordering::SeqCst) {
            return Ok(Consumed::Stale);
        }
        match read_capped(&self.path, CONSOLE_DRAFT_CAP) {
            Ok(SourceRead::Ready(bytes)) if bytes == claim.bytes => {}
            _ => return Ok(Consumed::Stale),
        }
        remove_record(&self.path)?;
        self.claimed.store(0, Ordering::SeqCst);
        Ok(Consumed::Done)
    }

    /// End this instance: remove its record, then its lock file while the
    /// lifetime lock is still held, so a delivered or discarded draft leaves
    /// no file behind.
    ///
    /// # Errors
    ///
    /// A busy guard, a stale incarnation, or either removal's failure.
    pub fn retire(self) -> io::Result<()> {
        let _mutation = self.mutation()?;
        remove_record(&self.path)?;
        remove_if_present(&lock_path(&self.path))
    }

    fn mutation(&self) -> io::Result<File> {
        self.mutation_for(LOCK_WAIT)
    }

    fn mutation_for(&self, wait: Duration) -> io::Result<File> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        let held = open(dir).draft_mutation(wait)?;
        if DraftIncarnation::read(dir)? != self.incarnation {
            return Err(io::Error::other(format!(
                "{}: draft belongs to a different session incarnation",
                dir.display()
            )));
        }
        Ok(held)
    }
}

/// The recovery records in `dir`, legacy and instance names only, sorted.
///
/// # Errors
///
/// The directory's listing failure.
pub(crate) fn draft_names(dir: &Path) -> io::Result<Vec<String>> {
    let mut names: Vec<_> = stream_entries(dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| draft_name(&entry))
        .collect();
    names.sort();
    Ok(names)
}

/// Every line a recovery record of `dir` holds, and whether a live process
/// holds that record.
pub(crate) fn draft_lines(dir: &Path) -> Vec<(Vec<u8>, bool)> {
    let line = |name: String| {
        let path = dir.join(&name);
        let Ok(SourceRead::Ready(bytes)) = read_capped(&path, CONSOLE_DRAFT_CAP) else {
            return None;
        };
        // The legacy record has no holder, and no lock file means no holder.
        let lifetime = lock_path(&path);
        let held = name != CONSOLE_DRAFT
            && source_presence(&lifetime) != SourcePresence::Absent
            && lock(&lifetime, Duration::ZERO).is_err();
        (!bytes.is_empty()).then_some((bytes, held))
    };
    let names = draft_names(dir).unwrap_or_default();
    names.into_iter().filter_map(line).collect()
}

/// Where the record of writer `instance` in session `dir` stands.
pub(crate) fn draft_path(dir: &Path, instance: &str) -> PathBuf {
    dir.join(format!("{CONSOLE_DRAFT}.{instance}"))
}

/// Beside a waiting line's record, the proof that no byte of it was typed.
fn queued_mark(record: &Path) -> PathBuf {
    // Outside `console.draft*`, where each file is a record or its lock.
    let mut name = std::ffi::OsString::from(".queued.");
    name.push(record.file_name().unwrap_or_default());
    record.with_file_name(name)
}

/// What stands as the proof beside `record`, if anything readable does.
pub(crate) fn queued_proof(record: &Path) -> Option<Vec<u8>> {
    match read_capped(&queued_mark(record), 64) {
        Ok(SourceRead::Ready(proof)) => Some(proof),
        _ => None,
    }
}

/// Take the proof of `record` away, durably: a byte of its line may be typed
/// only after this returned.
///
/// # Errors
///
/// The proof could not be removed for good.
pub(crate) fn drop_queued_mark(record: &Path) -> io::Result<()> {
    match std::fs::remove_file(queued_mark(record)) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(()),
        done => {
            done.and_then(|()| crate::archive::fsync_dir(record.parent().unwrap_or(Path::new("."))))
        }
    }
}

/// Remove a record and, with it, its proof.
fn remove_record(path: &Path) -> io::Result<()> {
    let _ = drop_queued_mark(path);
    remove_if_present(path)
}

/// Stream recovery records or ignored worktree entries without buffering a directory.
pub(crate) fn stream_entries(dir: &Path) -> io::Result<std::fs::ReadDir> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: stream raw names for recovery or bounded worktree sizing"
    )]
    std::fs::read_dir(dir)
}

/// The name of `entry` when it is a recovery record's, legacy or instance.
fn draft_name(entry: &std::fs::DirEntry) -> Option<String> {
    let name = entry.file_name().into_string().ok()?;
    (name == CONSOLE_DRAFT || console_draft_instance(&name).is_some()).then_some(name)
}

/// Remove `path`; none there is no failure.
///
/// # Errors
///
/// The removal's failure.
fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

impl SessionStore {
    /// The meta directory this store was opened on.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The event container's path.
    #[must_use]
    pub fn events_path(&self) -> PathBuf {
        self.dir.join(EVENTS)
    }

    /// The memo container's path.
    #[must_use]
    pub fn memo_path(&self) -> PathBuf {
        self.dir.join(MEMO)
    }

    /// The event container's [`Identity`], `None` unless it is a regular file.
    pub(crate) fn events_identity(&self) -> Option<Identity> {
        Identity::of(&self.events_path(), true)
    }

    /// The meta file's path.
    #[must_use]
    pub fn meta_path(&self) -> PathBuf {
        self.dir.join(META)
    }

    /// The meta file's lock, derived from its name like every other.
    #[must_use]
    pub fn meta_lock(&self) -> PathBuf {
        lock_path(&self.meta_path())
    }

    /// The launch-attempt stamp's path.
    #[must_use]
    pub fn launch_attempt_path(&self) -> PathBuf {
        self.dir.join(LAUNCH_ATTEMPT)
    }

    /// The staged sibling [`Self::stamp_launch_attempt`] publishes from.
    fn launch_attempt_temp(&self) -> PathBuf {
        self.dir
            .join(format!("{LAUNCH_ATTEMPT}.tmp.{}", std::process::id()))
    }

    /// Record `epoch` as this session's newest launch attempt, DURABLY.
    ///
    /// Temp, `fsync`, rename — the shape [`crate::run`]'s start marker uses,
    /// for the same reason: the caller is about to do something it cannot take
    /// back, and a stamp that is still in a page cache when the machine stops
    /// is a stamp that was never written. A caller that cannot write this must
    /// REFUSE to create the tmux session, so the error is returned rather than
    /// swallowed.
    ///
    /// # Errors
    ///
    /// A temp name that is already taken — which is never overwritten, because
    /// what is behind it may not be this session's — or the write, the `fsync`
    /// or the rename, whichever failed.
    pub fn stamp_launch_attempt(&self, epoch: i64) -> io::Result<()> {
        let path = self.launch_attempt_path();
        let temp = self.launch_attempt_temp();
        // EXCLUSIVE, and that is not a detail. The name is predictable and it
        // sits in session state a human edits, so `File::create` would FOLLOW a
        // link planted there and truncate whatever it points at — a file
        // outside this session entirely. `create_new` refuses a name that is
        // taken, whatever is behind it, and refusing is the right answer: a
        // stamp that cannot be written already means the launch is refused.
        let created = OpenOptions::new().write(true).create_new(true).open(&temp);
        let mut file = match created {
            Ok(file) => file,
            Err(why) => {
                // NOT ours, so NOT ours to remove. Say where it is instead.
                return Err(io::Error::new(
                    why.kind(),
                    format!(
                        "{}: {why} — nothing was overwritten; remove that file if it is stale",
                        temp.display()
                    ),
                ));
            }
        };
        // From here the temp is one this process made, which is what makes the
        // cleanup below safe.
        let publish = file
            .write_all(format!("{epoch}\n").as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| std::fs::rename(&temp, &path));
        if let Err(why) = publish {
            let _ = std::fs::remove_file(&temp);
            return Err(why);
        }
        Ok(())
    }

    /// When ae last tried to launch into this session.
    ///
    /// The epoch is the file's CONTENT — the moment ae deliberately recorded,
    /// which no copy, restore or archive rewrites. Three answers, and the
    /// difference between the last two is the whole reason this is not an
    /// `Option`: a stamp that is NOT THERE is a session older than the stamp
    /// and says nothing, while a stamp that is there and unreadable is DAMAGE
    /// and must refuse the proof rather than step aside for an older row.
    ///
    /// Hostile persisted state, so the read is BOUNDED before it happens: the
    /// file holds one epoch and a newline, and anything larger is damage rather
    /// than an allocation every resume and every listing has to pay for.
    #[must_use]
    pub fn launch_attempt(&self) -> crate::tmux::Evidence {
        use crate::tmux::Evidence;
        let path = self.launch_attempt_path();
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the launch-attempt stamp is classified without following a link to it — see `LAUNCH_ATTEMPT`"
        )]
        let probe = std::fs::symlink_metadata(&path);
        let meta = match probe {
            Ok(meta) => meta,
            // The ONE benign absence.
            Err(why) if why.kind() == io::ErrorKind::NotFound => return Evidence::Silent,
            Err(_) => return Evidence::Unreadable,
        };
        if !meta.is_file() || meta.len() > LAUNCH_ATTEMPT_CAP {
            return Evidence::Unreadable;
        }
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the stamp's own epoch is the fact ae wrote — see `LAUNCH_ATTEMPT`"
        )]
        let opened = File::open(&path);
        let Ok(file) = opened else {
            return Evidence::Unreadable;
        };
        let mut body = Vec::new();
        // The cap AGAIN, on the read itself: the size above was a different
        // moment, and this one is what actually allocates.
        if io::Read::read_to_end(&mut io::Read::take(file, LAUNCH_ATTEMPT_CAP + 1), &mut body)
            .is_err()
        {
            return Evidence::Unreadable;
        }
        parse_launch_attempt(&body)
    }

    /// The session's goal — the FIRST `goal=` record in meta, which is what
    /// `ae_meta_get`'s `grep | head -1 | cut` reads and what the helper prints.
    ///
    /// `None` is a session nobody has given a goal, and so is a session with no
    /// meta at all: not having been asked is not a failure to look.
    ///
    /// # Errors
    ///
    /// A meta file that exists and could not be read — reported, never rendered
    /// as "no goal", because those are different answers.
    pub fn goal(&self) -> io::Result<Option<Vec<u8>>> {
        let text = match crate::meta::read_bytes(&self.dir) {
            Ok(text) => text,
            Err(why) if why.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(why) => return Err(why),
        };
        Ok(crate::meta::first_value(&text, crate::goal::KEY).map(<[u8]>::to_vec))
    }

    /// Whether the event container exists yet — the wait in `events-tail`,
    /// which exists because a fresh session has no container until its first
    /// event.
    #[must_use]
    pub fn has_container(&self) -> bool {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the lazily-created event container's existence test — see clippy.toml"
        )]
        let present = self.events_path().is_file();
        present
    }

    /// The event container's bytes, or none at all.
    ///
    /// The QUIET read, and deliberately not [`Self::memo_bytes`]'s louder one:
    /// anything that is not a readable regular file — absent, a directory, a
    /// FIFO, a regular file this process may not open — is no bytes and no
    /// complaint. That is the frozen `2>/dev/null` answer every event reader
    /// was built on, and a reader that started reporting it would turn a
    /// missing container into a failed `requests` table.
    #[must_use]
    pub fn container(&self) -> Vec<u8> {
        if !self.has_container() {
            return Vec::new();
        }
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the opaque event-container read shared by every read surface — see clippy.toml"
        )]
        let body = std::fs::read(self.events_path());
        body.unwrap_or_default()
    }

    /// [`Self::container`] as a reader that holds no journal lock takes it:
    /// its [`crate::event_text::complete_prefix`].
    #[must_use]
    pub fn complete_records(&self) -> Vec<u8> {
        let mut body = self.container();
        body.truncate(crate::event_text::complete_prefix(&body).len());
        body
    }

    /// The event container classified for a human read — the noisy variant
    /// [`Self::container`] deliberately is not.
    #[must_use]
    pub fn events_source(&self) -> SourceRead {
        read_source(&self.events_path())
    }

    /// The memo container classified for a human read.
    #[must_use]
    pub fn memo_source(&self) -> SourceRead {
        read_source(&self.memo_path())
    }

    /// The memo container's bytes.
    ///
    /// The `[[ -f ]]` gate comes BEFORE the open and is the whole difference
    /// between the two quiet answers and the loud one: absent, a directory, a
    /// FIFO or a socket is no bytes at all, and is never opened — a FIFO opened
    /// without the gate blocks the reader for good. Only a REGULAR file that
    /// then cannot be read is an error.
    ///
    /// # Errors
    ///
    /// A regular memo file that exists and could not be read.
    pub fn memo_bytes(&self) -> io::Result<Vec<u8>> {
        let path = self.memo_path();
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the `[[ -f \"$MEMO_FILE\" ]]` gate, before the memo file is opened — see clippy.toml"
        )]
        let regular = path.is_file();
        if !regular {
            return Ok(Vec::new());
        }
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the memo file read behind `memo read` and `memo tail` — see clippy.toml"
        )]
        let bytes = std::fs::read(&path)?;
        Ok(bytes)
    }

    /// The memo container's bytes, or none at all — the QUIET read of the same
    /// file [`Self::memo_bytes`] reads loudly.
    ///
    /// The compaction handover watches the memo file's LENGTH across a wait, so
    /// a file it cannot read has to answer "no growth yet" and keep waiting; a
    /// mid-flight compaction must not fail on a transient read. The `memo`
    /// helper wants the opposite, because a memo file that exists and cannot be
    /// read is the one thing worth saying out loud rather than rendering as an
    /// empty session memory. Same file, two callers, two answers — spelled out
    /// here so the difference stays a decision.
    #[must_use]
    pub fn memo_bytes_or_empty(&self) -> Vec<u8> {
        self.memo_bytes().unwrap_or_default()
    }

    /// Append one event line to the container under its lock. This is the only
    /// append path for the event ledger.
    ///
    /// # Errors
    ///
    /// [`Error`] — which step failed, on which path.
    pub fn append_event(&self, line: &str) -> Result<(), Error> {
        append_locked(&self.events_path(), stamp_event_records(line).as_bytes())
    }

    /// [`Self::append_event`] of `line` under the journal lock taken without
    /// waiting, when `check`, run under that same lock, asks for it: no other
    /// append lands between what `check` read and this one. `Ok(false)` when
    /// `check` asked for no row.
    ///
    /// # Errors
    ///
    /// Why nothing was appended: the lock is held (`the journal is busy`) or
    /// unusable, `check` refused, or the append failed.
    pub(crate) fn append_event_checked(
        &self,
        line: &str,
        check: impl FnOnce() -> Result<bool, String>,
    ) -> Result<bool, String> {
        let path = self.events_path();
        let lock_path = lock_path(&path);
        let _held = lock(&lock_path, Duration::ZERO).map_err(|why| match why.kind() {
            io::ErrorKind::WouldBlock => "the journal is busy".to_owned(),
            _ => Error::Lock(lock_path.display().to_string(), why).to_string(),
        })?;
        if !check()? {
            return Ok(false);
        }
        append(&path, stamp_event_records(line).as_bytes())
            .map(|()| true)
            .map_err(|why| Error::Append(path.display().to_string(), why).to_string())
    }

    /// [`Self::append_event`], then the line counted in the statistics store
    /// under the same journal lock (`stats_store::disk::counted`). `Err` only
    /// when the append failed: nothing is counted then. An append whose
    /// identity cannot be read after its commit is `Ok`, a refused count.
    ///
    /// # Errors
    ///
    /// [`Error`] — which step of the append failed, on which path.
    pub fn append_event_counted(
        &self,
        line: &str,
    ) -> Result<crate::stats_store::disk::Counted, Error> {
        #[cfg(test)]
        {
            counted_split::mark(0);
        }
        let path = self.events_path();
        let stamped = stamp_event_records(line);
        let lock_path = lock_path(&path);
        let _held = lock(&lock_path, LOCK_WAIT)
            .map_err(|why| Error::Lock(lock_path.display().to_string(), why))?;
        let (at, appended) = append_seen(&path, stamped.as_bytes())
            .map_err(|why| Error::Append(path.display().to_string(), why))?;
        #[cfg(test)]
        {
            counted_split::mark(1);
        }
        // Still under the journal lock: journal first, then stats.lock. The
        // line is durable now, so an unproved identity is a counted refusal,
        // never an append failure.
        let counted = match appended {
            Ok(appended) => self.counted(&stamped, at, &appended),
            Err(why) => crate::stats_store::disk::Counted::Refused(
                crate::stats_store::disk::Refused::Io(format!(
                    "{}: the appended journal identity is unproved: {why}",
                    path.display()
                )),
            ),
        };
        #[cfg(test)]
        {
            counted_split::mark(2);
        }
        Ok(counted)
    }

    /// The appended `stamped` line, written at `at` and seen as `appended`
    /// (the fstat of the appended handle), counted in the statistics store
    /// of this session's state root (`<root>/sessions/<name>`).
    fn counted(
        &self,
        stamped: &str,
        at: u64,
        appended: &std::fs::Metadata,
    ) -> crate::stats_store::disk::Counted {
        use crate::stats_store::disk::{self, Counted, Refused, Seen, SourceSpec, Why};
        let seen = Seen {
            dev: appended.dev(),
            ino: appended.ino(),
            len: appended.len(),
        };
        let (Some(root), Some(label)) = (
            self.dir.parent().and_then(Path::parent),
            self.dir.file_name().and_then(|name| name.to_str()),
        ) else {
            return Counted::Refused(Refused::Io(format!(
                "{}: no state root above the session",
                self.dir.display()
            )));
        };
        let mut budget = crate::quota::Budget::local(u64::MAX);
        let Ok(meta) = crate::usage::meta_bytes(&self.dir.join(META), &mut budget) else {
            return Counted::Skipped(Why::Unreadable);
        };
        let spec = SourceSpec::Live {
            id: format!("live/{label}"),
            label: label.to_owned(),
            meta,
        };
        // One record, its LF excluded.
        let line = stamped.strip_suffix('\n').unwrap_or(stamped);
        disk::counted(root, &spec, at, line.as_bytes(), seen, disk::event_wait())
    }

    /// Append the event line `decide` chooses from the container as it stands
    /// ([`read_source`]'s classification), under ONE hold of the container's
    /// lock from that read through the append; `decide`'s `Err` appends nothing.
    ///
    /// # Errors
    ///
    /// [`Error`] when the lock or the append fails; the inner `Err` is `decide`'s.
    pub fn append_event_decided<R>(
        &self,
        decide: impl FnOnce(SourceRead) -> Result<String, R>,
    ) -> Result<Result<(), R>, Error> {
        self.decided(decide, true)
    }

    /// Take the event container's lock and keep it: an [`EventsHold`] reads
    /// the container and appends to it under ONE hold, for an owner whose
    /// decision must stay true through an effect between its appends (the
    /// bound stop holds it from the declaration read through the kill).
    /// Another `store::lock` of the same file in this process would wait on
    /// this hold, so every read and append of the owner goes through it.
    ///
    /// # Errors
    ///
    /// [`Error::Lock`] when the lock is not acquired within [`LOCK_WAIT`].
    pub fn hold_events(&self) -> Result<EventsHold, Error> {
        self.hold_events_for(LOCK_WAIT)
    }

    /// A cross-session writer already holding its own ledger can opt out of waiting.
    pub(crate) fn hold_events_for(&self, wait: Duration) -> Result<EventsHold, Error> {
        let (held, publication, path) = binding::journal(&self.events_path(), wait)?;
        Ok(EventsHold {
            _publication: publication,
            _held: held,
            path,
        })
    }

    /// [`Self::append_event_decided`] without the schema stamp: a persisted
    /// original copied into another ledger keeps its bytes.
    ///
    /// # Errors
    ///
    /// As [`Self::append_event_decided`].
    pub(crate) fn append_event_decided_verbatim<R>(
        &self,
        decide: impl FnOnce(SourceRead) -> Result<String, R>,
    ) -> Result<Result<(), R>, Error> {
        self.decided(decide, false)
    }

    fn decided<R>(
        &self,
        decide: impl FnOnce(SourceRead) -> Result<String, R>,
        stamp: bool,
    ) -> Result<Result<(), R>, Error> {
        let (held, publication, path) = binding::journal(&self.events_path(), LOCK_WAIT)?;
        let read = read_source(&path);
        // A watchdog decision can forward to a different ledger. Retain the
        // source journal, never its publication, while making that decision.
        let split = binding::watching();
        if split {
            drop(publication);
        }
        match decide(read) {
            Ok(line) => {
                let resumed;
                let path = if split {
                    resumed = binding::local(&self.dir)
                        .map_err(|why| Error::Append(path.display().to_string(), why))?;
                    let dest = open(&resumed.0).events_path();
                    let lock = lock_path(&dest);
                    if !names_file(&lock, &held)
                        .map_err(|why| Error::Lock(lock.display().to_string(), why))?
                    {
                        return Err(Error::Lock(
                            lock.display().to_string(),
                            io::Error::other("journal lock changed"),
                        ));
                    }
                    dest
                } else {
                    path
                };
                let bytes = if stamp {
                    stamp_event_records(&line)
                } else {
                    std::borrow::Cow::Borrowed(line.as_str())
                };
                append(&path, bytes.as_bytes())
                    .map(Ok)
                    .map_err(|why| Error::Append(path.display().to_string(), why))
            }
            Err(refused) => Ok(Err(refused)),
        }
    }

    /// Append one memo record to `memo.tsv` under its lock.
    ///
    /// # Errors
    ///
    /// [`Error`] — which step failed, on which path.
    pub fn append_memo(&self, record: &[u8]) -> Result<(), Error> {
        append_locked(&self.memo_path(), record)
    }

    /// The console's unsent input, classified and capped like any source.
    ///
    /// # Errors
    ///
    /// [`Oversized`] past [`CONSOLE_DRAFT_CAP`].
    pub fn console_draft(&self) -> Result<SourceRead, Oversized> {
        read_capped(&self.dir.join(CONSOLE_DRAFT), CONSOLE_DRAFT_CAP)
    }

    /// Keep `bytes` as the console's draft, whole or not at all.
    ///
    /// # Errors
    ///
    /// A draft over [`CONSOLE_DRAFT_CAP`], or the publication's own failure.
    pub fn publish_console_draft(&self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 > CONSOLE_DRAFT_CAP {
            let why = format!("a draft over {CONSOLE_DRAFT_CAP} bytes");
            return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
        }
        let _mutation = self.draft_mutation(LOCK_WAIT)?;
        publish_private(&self.dir.join(CONSOLE_DRAFT), bytes)
    }

    /// Drop the console's draft; none there is no failure.
    ///
    /// # Errors
    ///
    /// The removal's own failure.
    pub fn clear_console_draft(&self) -> io::Result<()> {
        let _mutation = self.draft_mutation(LOCK_WAIT)?;
        match std::fs::remove_file(self.dir.join(CONSOLE_DRAFT)) {
            Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(()),
            done => done,
        }
    }

    /// The lock every console act that decides from the journal holds
    /// throughout: its own file, taken BEFORE the journal's, never inside it.
    ///
    /// # Errors
    ///
    /// [`lock`]'s.
    pub fn console_admission(&self) -> io::Result<File> {
        lock(&self.dir.join(CONSOLE_ADMISSION), LOCK_WAIT)
    }

    /// The bytes of every waiting copy in this session — legacy, orphan, and the
    /// records of live processes — read as they are and left where they are. An
    /// empty record is what a sent or cleared draft leaves and no copy. A caller
    /// that decides from all of them holds [`Self::draft_mutation`].
    ///
    /// # Errors
    ///
    /// A listing or a record that cannot be read whole: no copy can be said to
    /// be absent then.
    pub(crate) fn draft_copies(&self) -> io::Result<Vec<Vec<u8>>> {
        let mut copies = Vec::new();
        for entry in stream_entries(&self.dir)? {
            let Some(name) = draft_name(&entry?) else {
                continue;
            };
            match read_capped(&self.dir.join(name), CONSOLE_DRAFT_CAP) {
                Ok(SourceRead::Ready(bytes)) if !bytes.is_empty() => copies.push(bytes),
                Ok(SourceRead::Absent | SourceRead::Ready(_)) => {}
                Ok(SourceRead::Invalid(why) | SourceRead::Unreadable(why)) => {
                    return Err(io::Error::other(why));
                }
                Err(Oversized) => return Err(io::Error::other("a draft over the cap")),
            }
        }
        Ok(copies)
    }

    /// The short draft mutation guard; End takes it without waiting.
    pub(crate) fn draft_mutation(&self, wait: Duration) -> io::Result<File> {
        let path = self.dir.join(DRAFT_MUTATION);
        lock(&path, wait).map_err(|why| {
            io::Error::new(
                why.kind(),
                format!("draft mutation guard {}: {why}", path.display()),
            )
        })
    }

    /// [`Self::console_admission`] taken without waiting: an `ae app`'s
    /// submit on its loop's thread, which refuses rather than stall a frame.
    ///
    /// # Errors
    ///
    /// [`lock`]'s: `WouldBlock` while another act holds it.
    pub fn console_admission_now(&self) -> io::Result<File> {
        lock(&self.dir.join(CONSOLE_ADMISSION), Duration::ZERO)
    }

    /// The lock a goal setter holds from its unchanged check through its
    /// record, taken BEFORE the meta's and the journal's, never inside them.
    ///
    /// # Errors
    ///
    /// [`lock`]'s.
    pub fn goal_setter(&self) -> io::Result<File> {
        lock(&self.dir.join(GOAL_SETTER), LOCK_WAIT)
    }

    /// The writer lease, taken without waiting: held by one `ae app` from its
    /// submit through that ask's delivery, and tried and dropped by the owner
    /// chat's admission.
    ///
    /// # Errors
    ///
    /// [`lock`]'s: `WouldBlock` while another writer holds it.
    pub fn console_writer(&self) -> io::Result<File> {
        lock(&self.dir.join(CONSOLE_WRITER), Duration::ZERO)
    }

    /// The pane-view lock, taken without waiting and held across one pane
    /// view, so a second view of this session is refused before it attaches.
    ///
    /// # Errors
    ///
    /// [`lock`]'s: `WouldBlock` while another view holds it.
    pub fn pane_view(&self) -> io::Result<File> {
        lock(&self.dir.join(PANE_VIEW), Duration::ZERO)
    }

    /// Replace what the held lease says of its holder with `record` (empty
    /// clears it). Not atomic: a reader between cut and write sees none.
    ///
    /// # Errors
    ///
    /// The cut or the write.
    pub fn console_writer_note(mut lease: &File, record: &[u8]) -> io::Result<()> {
        lease.set_len(0)?;
        lease.write_all(record)
    }

    /// The lease file's bytes when they fit [`crate::console::holder::HOLDER_CAP`].
    #[must_use]
    pub fn console_writer_holder(&self) -> Option<Vec<u8>> {
        let cap = crate::console::holder::HOLDER_CAP;
        match read_capped_in(&self.dir, CONSOLE_WRITER, cap) {
            Ok(SourceRead::Ready(body)) => Some(body),
            _ => None,
        }
    }

    /// Cap the event container to its newest `keep` lines on resume.
    ///
    /// `pin` names a line a cut may not take: when the cut drops every one, the
    /// newest dropped is kept in front. A line of the worker birth family
    /// ([`crate::birth::durable_line`]) is kept whatever the cut, so history
    /// outlives the window; both keep their original order.
    ///
    /// The lock is held from the read through the staged sibling's rename, so
    /// an appender cannot land bytes between the snapshot and replacement. A
    /// failed lock, read, write or rename leaves the original container alone
    /// and is deliberately ignored: resume retention has always been a best
    /// effort step.
    pub fn retain_events(&self, keep: usize, pin: impl Fn(&str) -> bool) {
        let _ = self.retain_events_holding(keep, pin, |dropped, _| vec![false; dropped.len()]);
    }

    /// [`Self::retain_events`], also keeping every dropped line `hold` marks,
    /// in place: `hold` sees the lines the cut would drop and the newest `keep`
    /// it keeps, both oldest first, and answers one flag per dropped line (a
    /// missing flag keeps nothing). Answers whether a cut container was
    /// published: `false` when nothing had to be cut and on every failure, a
    /// taken staging name and a container that is not UTF-8 included. A
    /// container whose last line is unfinished is not cut either: the rewrite
    /// would end that line and make a record of it.
    pub fn retain_events_holding(
        &self,
        keep: usize,
        pin: impl Fn(&str) -> bool,
        hold: impl FnOnce(&[&str], &[&str]) -> Vec<bool>,
    ) -> bool {
        let path = self.events_path();
        let Ok(_held) = lock(&lock_path(&path), LOCK_WAIT) else {
            return false;
        };
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the resume-time event-log retention reads the log it is about to trim — see clippy.toml"
        )]
        let read = std::fs::read_to_string(&path);
        let Ok(text) = read else {
            return false;
        };
        let lines: Vec<&str> = text.lines().collect();
        if lines.len() <= keep || !text.ends_with('\n') {
            return false;
        }
        let (dropped, window) = lines.split_at(lines.len() - keep);
        let pinned = dropped
            .iter()
            .rposition(|line| pin(line))
            .filter(|_| !window.iter().any(|line| pin(line)));
        let marked = hold(dropped, window);
        let kept = dropped
            .iter()
            .enumerate()
            .filter(|(at, line)| {
                Some(*at) == pinned
                    || marked.get(*at).copied().unwrap_or(false)
                    || crate::birth::durable_line(line)
            })
            .map(|(_, line)| *line);
        let mut retained = String::new();
        for line in kept.chain(window.iter().copied()) {
            retained.push_str(line);
            retained.push('\n');
        }
        let temp = self.events_trim_path();
        // EXCLUSIVE: whatever already sits at the predictable name is neither
        // opened, so no FIFO is waited on and no link is written through, nor
        // ours to remove.
        let created = OpenOptions::new().write(true).create_new(true).open(&temp);
        let Ok(mut staged) = created else {
            return false;
        };
        let published =
            staged.write_all(retained.as_bytes()).is_ok() && std::fs::rename(&temp, &path).is_ok();
        if !published {
            let _ = std::fs::remove_file(&temp);
        }
        published
    }

    /// Append `line` and keep the container to its newest `keep` lines in ONE
    /// hold of the container's lock and ONE published file: below the bound the
    /// line is appended; at the bound a staged sibling holding the newest
    /// `keep - 1` lines plus `line` replaces the container by rename. The
    /// published container never holds more than `keep` lines, no reader sees
    /// an over-long intermediate, and nothing is truncated in place.
    ///
    /// The container is read as BYTE lines, so a line that is not UTF-8 is a
    /// line like any other and ages out of the window; an unterminated tail
    /// is ended before the new line, so a torn prior row never swallows it.
    /// Empty lines are not rows and take no place. No line is exempt from the
    /// cut: a worker-birth family line gets no special keep here.
    ///
    /// The bound is never traded for the line: a node that is not a regular
    /// file (observed before any open, so a FIFO never blocks the call), a
    /// container over [`BOUNDED_CAP`], one that cannot be read, a replacement
    /// that cannot be staged or renamed and a failed append all REFUSE the
    /// append with the container as it was. The caller warns; nothing is
    /// published past `keep`. The staged replacement is the exclusive private
    /// publication ([`publish_private`]): a name that is taken, whatever sits
    /// behind it, refuses the append, so no FIFO is waited on and no link is
    /// written through.
    ///
    /// The BYTE bound holds for the result too: the published container is
    /// never over [`BOUNDED_CAP`], the size the reader accepts. The oldest
    /// lines go until the newest ones and the new line fit; a line that alone
    /// does not fit is refused.
    ///
    /// # Errors
    ///
    /// [`Error`] — the lock was not taken in [`LOCK_WAIT`], or the container
    /// could not be read, replaced or appended as above.
    pub fn append_event_bounded(&self, line: &str, keep: usize) -> Result<(), Error> {
        let path = self.events_path();
        let lock_path = lock_path(&path);
        let _held = lock(&lock_path, LOCK_WAIT)
            .map_err(|why| Error::Lock(lock_path.display().to_string(), why))?;
        let refuse = |why: io::Error| Error::Append(path.display().to_string(), why);
        let old = match read_capped(&path, BOUNDED_CAP) {
            Ok(SourceRead::Ready(bytes)) => bytes,
            Ok(SourceRead::Absent) => Vec::new(),
            Ok(SourceRead::Invalid(what)) => {
                return Err(refuse(io::Error::other(format!("the node is {what}"))));
            }
            Ok(SourceRead::Unreadable(why)) => return Err(refuse(io::Error::other(why))),
            Err(Oversized) => {
                return Err(refuse(io::Error::other(format!(
                    "the container is over {BOUNDED_CAP} bytes"
                ))));
            }
        };
        let stamped = stamp_event_records(line);
        let row = stamped.trim_end_matches('\n');
        // The new line and its newline must fit the cap on their own: the
        // reader refuses a container over it, so no cut can make room.
        let row_bytes = row.len() as u64 + 1;
        if row_bytes > BOUNDED_CAP {
            return Err(refuse(io::Error::other(format!(
                "the row is over {BOUNDED_CAP} bytes"
            ))));
        }
        let lines: Vec<&[u8]> = old
            .split(|byte| *byte == b'\n')
            .filter(|piece| !piece.is_empty())
            .collect();
        // The newest lines that keep the line count to `keep` AND the whole
        // result to the cap, newest first: the published container is one the
        // reader accepts, whatever the old lines weigh.
        let room = keep.saturating_sub(1);
        let mut weight = row_bytes;
        let mut held = 0;
        for piece in lines.iter().rev().take(room) {
            let next = weight + piece.len() as u64 + 1;
            if next > BOUNDED_CAP {
                break;
            }
            weight = next;
            held += 1;
        }
        // What a plain append adds to the body AS IT IS: blank lines weigh
        // nothing above, but they are bytes of the file the reader caps.
        let added = u64::from(old.last().is_some_and(|last| *last != b'\n')) + row_bytes;
        if held == lines.len() && old.len() as u64 + added <= BOUNDED_CAP {
            // Nothing is cut and the whole body still fits: a plain append,
            // behind a newline when a torn tail has none.
            let mut bytes = Vec::with_capacity(row.len() + 2);
            if old.last().is_some_and(|last| *last != b'\n') {
                bytes.push(b'\n');
            }
            bytes.extend_from_slice(row.as_bytes());
            bytes.push(b'\n');
            return append(&path, &bytes).map_err(refuse);
        }
        let mut retained = Vec::with_capacity(usize::try_from(weight).unwrap_or(0));
        for kept in &lines[lines.len() - held..] {
            retained.extend_from_slice(kept);
            retained.push(b'\n');
        }
        retained.extend_from_slice(row.as_bytes());
        retained.push(b'\n');
        // The exclusive staged publication every private file uses: a name
        // that is taken, whatever is behind it, refuses the append instead of
        // being written through or waited on.
        publish_private(&path, &retained).map_err(refuse)
    }

    /// The staged sibling used by [`Self::retain_events`].
    fn events_trim_path(&self) -> PathBuf {
        self.dir
            .join(format!("{EVENTS}.trim.{}", std::process::id()))
    }
}

/// The most bytes [`SessionStore::append_event_bounded`] reads of its container.
/// A bounded container holds at most a few hundred capped rows, so a node over
/// this is not one the bound wrote: the append refuses it.
pub(crate) const BOUNDED_CAP: u64 = 8 * 1024 * 1024;

/// `O_NONBLOCK | O_NOFOLLOW` for the stamp hold's open, spelled per target
/// because ae carries no `libc`: a FIFO swapped in is opened without waiting
/// for a writer and then refused, a link is refused instead of followed.
/// macOS aarch64: SDK `sys/fcntl.h` `0x0004`, `0x0100`. Linux `x86_64`, glibc and
/// musl alike: `asm-generic/fcntl.h` `0o4000`, `0o400000`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const HOLD_FLAGS: Option<i32> = Some(0x0004 | 0x0100);
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const HOLD_FLAGS: Option<i32> = Some(0o4000 | 0o400_000);
/// Any other target: no spelled pair, so the hold is unavailable there.
#[cfg(not(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(target_os = "linux", target_arch = "x86_64")
)))]
const HOLD_FLAGS: Option<i32> = None;

/// The one open of a node that must be neither followed nor waited on: read
/// only, with the pair [`HOLD_FLAGS`] spells. The stamp hold ([`StampNode::open`]),
/// [`read_nofollow_capped`] and [`private::PrivateDir`] (a directory and the
/// private files in it) open through this and nothing else, so the
/// black-box pin of a FIFO swapped in after the `lstat`
/// (`a_writerless_fifo_swapped_in_after_lstat_is_refused_without_blocking`,
/// tests/it/compact.rs) pins the flags of all of them, and a regular file or a swapped
/// link is told apart from them by the caller, on the handle it got.
fn open_held(path: &Path, flags: i32) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(flags).open(path)
}

/// Open the regular file at `path` for a caller that reads parts of it. A link
/// is refused and a FIFO never waited on, as [`open_held`] has it.
///
/// # Errors
///
/// The failed open, or a node that is no regular file.
pub(crate) fn open_regular(path: &Path) -> io::Result<File> {
    let flags = HOLD_FLAGS.ok_or(io::ErrorKind::Unsupported)?;
    let file = open_held(path, flags)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ))
    }
}

/// Why the launch stamp could not be held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StampGap {
    /// This target has no spelled flag pair.
    Unavailable,
    /// No stamp at the initial `lstat`: nothing to hold. It proves nothing about
    /// the session.
    Absent,
    /// Not a regular file, unreadable, replaced before the open, or not a
    /// positive epoch.
    Unreadable,
}

/// The launch stamp's node as `lstat` saw it: a regular file, by identity.
#[derive(Debug)]
pub struct StampNode {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

/// A held launch stamp. The open file keeps its inode from being reused while
/// the hold lives, so [`StampHold::matches`] can compare identities.
#[derive(Debug)]
pub struct StampHold {
    node: StampNode,
    _file: File,
}

impl SessionStore {
    /// Step 1 of the stamp hold: `lstat` the stamp and keep its identity.
    ///
    /// # Errors
    ///
    /// [`StampGap::Absent`] when the lstat finds no stamp; [`StampGap::Unreadable`]
    /// when it is unreadable or not a regular file.
    pub fn stamp_node(&self) -> Result<StampNode, StampGap> {
        let path = self.launch_attempt_path();
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the stamp's own node, never followed — see `LAUNCH_ATTEMPT`"
        )]
        let probe = std::fs::symlink_metadata(&path);
        match probe {
            Ok(meta) if meta.is_file() => Ok(StampNode {
                dev: meta.dev(),
                ino: meta.ino(),
                path,
            }),
            // The ONE benign absence, as `launch_attempt` reads it.
            Err(why) if why.kind() == io::ErrorKind::NotFound => Err(StampGap::Absent),
            _ => Err(StampGap::Unreadable),
        }
    }
}

impl StampNode {
    /// Step 2: open the SAME node without following a link or waiting on a
    /// FIFO, prove it is still that regular file, and read a positive epoch.
    ///
    /// # Errors
    ///
    /// [`StampGap::Unavailable`] on a target with no flag pair; otherwise
    /// [`StampGap::Unreadable`]: the open refused, a replacement, or bytes
    /// that are not a positive epoch.
    pub fn open(self) -> Result<StampHold, StampGap> {
        let flags = HOLD_FLAGS.ok_or(StampGap::Unavailable)?;
        let mut file = open_held(&self.path, flags).map_err(|_| StampGap::Unreadable)?;
        let meta = file.metadata().map_err(|_| StampGap::Unreadable)?;
        if !meta.is_file() || (meta.dev(), meta.ino()) != (self.dev, self.ino) {
            return Err(StampGap::Unreadable);
        }
        let mut body = Vec::new();
        io::Read::read_to_end(
            &mut io::Read::take(&mut file, LAUNCH_ATTEMPT_CAP + 1),
            &mut body,
        )
        .map_err(|_| StampGap::Unreadable)?;
        match parse_launch_attempt(&body) {
            crate::tmux::Evidence::At(_) => Ok(StampHold {
                node: self,
                _file: file,
            }),
            _ => Err(StampGap::Unreadable),
        }
    }
}

impl StampHold {
    /// Whether the stamp path still names the held regular file. `lstat`, so a
    /// link swapped in over it does not match, and a restamp is a new inode.
    #[must_use]
    pub fn matches(&self) -> bool {
        #[allow(
            clippy::disallowed_methods,
            reason = "a door: the stamp's own node, never followed — see `LAUNCH_ATTEMPT`"
        )]
        let probe = std::fs::symlink_metadata(&self.node.path);
        probe.is_ok_and(|meta| {
            meta.is_file() && (meta.dev(), meta.ino()) == (self.node.dev, self.node.ino)
        })
    }
}

/// Stamp every COMPLETE (LF-terminated) record of `body` that is one JSON
/// object without a `schema_version` member, by inserting `"schema_version":1`
/// before its closing brace. Every other byte — separators, blank lines, an
/// unterminated tail, a record that is not an object, one already stamped —
/// passes through unchanged.
#[doc(hidden)]
#[must_use]
pub fn stamp_event_records(body: &str) -> std::borrow::Cow<'_, str> {
    let mut out: Option<String> = None;
    let mut done = 0;
    for segment in body.split_inclusive('\n') {
        let end = done + segment.len();
        if let Some(record) = segment.strip_suffix('\n')
            && let Some((close, comma)) = stamp_point(record)
        {
            let copy = out.get_or_insert_with(|| body[..done].to_owned());
            copy.push_str(&record[..close]);
            copy.push_str(if comma { "," } else { "" });
            copy.push_str("\"schema_version\":1");
            copy.push_str(&record[close..]);
            copy.push('\n');
        } else if let Some(copy) = out.as_mut() {
            copy.push_str(segment);
        }
        done = end;
    }
    out.map_or(std::borrow::Cow::Borrowed(body), std::borrow::Cow::Owned)
}

/// Where `"schema_version":1` goes in `record` (one LF-less line): the byte
/// offset of the object's closing brace, and whether a comma must precede the
/// member. `None` for anything but one JSON object that has no such member
/// once its keys are decoded.
fn stamp_point(record: &str) -> Option<(usize, bool)> {
    const BLANKS: [char; 4] = [' ', '\t', '\r', '\n'];
    let crate::json::Value::Obj(fields) = crate::json::parse(record).ok()? else {
        return None;
    };
    if fields.iter().any(|(key, _)| key == "schema_version") {
        return None;
    }
    let core = record.trim_end_matches(BLANKS);
    core.ends_with('}')
        .then(|| (core.len() - 1, !fields.is_empty()))
}

/// Append `bytes` to `path` under `<path>.lock`: the lock is the file's own
/// `.lock` sibling, taken as the exclusive advisory lock bounded by
/// [`LOCK_WAIT`] and held through the append.
///
/// PRIVATE on purpose. Every session-ledger append goes through one of the two
/// methods above; the explicit retention replacement is the only other
/// producer-owned mutation.
fn append_locked(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let (_held, _publication, concrete) = binding::journal(path, LOCK_WAIT)?;
    let path = concrete.as_path();
    let result = append(path, bytes).map_err(|why| Error::Append(path.display().to_string(), why));
    #[cfg(test)]
    if let Some(observer) = APPEND_OBSERVER.with(std::cell::RefCell::take) {
        let mut observer = observer;
        observer(path, result.is_ok());
        APPEND_OBSERVER.with(|slot| *slot.borrow_mut() = Some(observer));
    }
    result
}

// A scoped observation of the real append, after sync and while its journal
// guard still lives. The callback never replaces or delays the append.
#[cfg(test)]
type AppendObserver = Box<dyn FnMut(&Path, bool)>;

#[cfg(test)]
thread_local! {
    static APPEND_OBSERVER: std::cell::RefCell<Option<AppendObserver>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn observe_appends<T>(
    observer: impl FnMut(&Path, bool) + 'static,
    run: impl FnOnce() -> T,
) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            APPEND_OBSERVER.with(|slot| *slot.borrow_mut() = None);
        }
    }
    let _reset = Reset;
    APPEND_OBSERVER.with(|slot| {
        assert!(slot.borrow().is_none());
        *slot.borrow_mut() = Some(Box::new(observer));
    });
    run()
}

/// Refuse a lock path whose OWN node is not absent or a regular file, BEFORE
/// the open — the one gate every [`lock`] caller inherits.
///
/// `open(2)` is where both defects live: a write-open on a FIFO BLOCKS until a
/// reader appears, so no caller's `wait` would ever be reached, and
/// `create(true).append(true)` FOLLOWS a symlink, taking the lock wherever the
/// link points — and creating the target when the link dangles. [`lock`] never
/// writes a byte to that File, so "appended through" would overstate the
/// damage; "opened and locked through" is what the gate prevents. The classification is `symlink_metadata`, so the
/// node's own shape is read without following it; absent is the create case the
/// caller asked for and proceeds, a regular file proceeds, every other leg is
/// refused by name.
///
/// The TOCTOU residual is REAL and named, never papered over: a node can be
/// swapped between this observation and the open below, so the check is not
/// atomic. ae's threat model is cooperative agents on one host, and a lock path
/// lives under ae's own state directory — whoever can win that race can already
/// write that state directly. The atomic form is `OpenOptionsExt::custom_flags`
/// with `O_NOFOLLOW` and `O_NONBLOCK`; it needs the raw platform flag
/// integers, which differ between macOS and Linux and which ae, carrying no
/// `libc`, cannot assert at compile time. `HOLD_FLAGS` spells that pair for the
/// stamp hold; reusing it here is the upgrade path if the threat model changes.
fn refuse_nonregular_lock_path(path: &Path) -> io::Result<()> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: classifies the lock node itself WITHOUT following a link, before any open — see clippy.toml"
    )]
    let observed = std::fs::symlink_metadata(path);
    let kind = match observed {
        Ok(meta) => meta.file_type(),
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(why) => return Err(why),
    };
    let Some(what) = nonregular_leg(kind) else {
        return Ok(());
    };
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "{}: the lock path is {what} — refused before any open",
            path.display()
        ),
    ))
}

/// Take the exclusive advisory lock on `path`, retrying for up to `wait`.
///
/// The path's own node is classified before it is opened; anything but an
/// absent or regular node is refused by name. `wait` bounds only the poll for a
/// lock another writer holds — a refused path never reaches the open, let alone
/// the poll.
///
/// # Errors
///
/// The lock path being anything but absent or a regular file, the lock file not
/// being openable, or the lock still held at `wait`.
pub fn lock(path: &Path, wait: Duration) -> io::Result<File> {
    lock_timed(path, wait).map(|(file, _)| file)
}

/// Close admission before draining the one active dispatch. Keep admission
/// closed even if the wait expires, so the daemon cannot send again before
/// its pane is killed.
pub(crate) fn drain_watchdog(dir: &Path, wait: Duration) -> io::Result<(File, Option<String>)> {
    let since = Instant::now();
    let closed = lock(&dir.join(WATCHDOG_ADMISSION), wait)?;
    let remaining = wait.saturating_sub(since.elapsed());
    match lock(&dir.join(WATCHDOG_DELIVERY), remaining) {
        Ok(_) => Ok((closed, None)),
        Err(why) if why.kind() == io::ErrorKind::WouldBlock => {
            // Only contention makes this hint relevant. A crash leaves old
            // bytes but releases the lock. Never echo arbitrary state.
            let seat = match read_nofollow_capped(&dir.join(WATCHDOG_TARGET), 128 + 1 + 64) {
                Ok(SourceRead::Ready(bytes)) => String::from_utf8(bytes).ok().filter(|name| {
                    name.split_once(':').is_some_and(|(session, agent)| {
                        crate::config::is_session_name(session)
                            && crate::config::is_agent_name(agent)
                    })
                }),
                _ => None,
            };
            Ok((closed, Some(seat.unwrap_or_else(|| "unknown".to_owned()))))
        }
        Err(why) => Err(why),
    }
}

/// The daemon holds the returned lock across the synchronous helper or
/// in-process submit. Admission is nonblocking and ends before either runs.
pub(crate) fn watchdog_delivery(dir: &Path, seat: &str) -> io::Result<File> {
    // A failed proof is a refused admission, never an unprotected send.
    let (real, _publication) =
        binding::local(dir).map_err(|why| io::Error::new(io::ErrorKind::NotFound, why))?;
    let dir = real.as_path();
    let _admitted = lock(&dir.join(WATCHDOG_ADMISSION), Duration::ZERO)?;
    let delivery = lock(&dir.join(WATCHDOG_DELIVERY), Duration::ZERO)?;
    // The target is diagnostic only. Discard a stale hint on write failure.
    if publish_private_in(dir, WATCHDOG_TARGET, seat.as_bytes()).is_err() {
        let _ = remove_if_present(&dir.join(WATCHDOG_TARGET));
    }
    Ok(delivery)
}

/// The lock file at `path`, made when absent, NOT locked: a writer that must
/// see its directory settled before it takes the lock makes it first.
///
/// # Errors
///
/// The lock path being anything but absent or a regular file, or the lock
/// file not being openable.
pub(crate) fn lock_file(path: &Path) -> io::Result<File> {
    refuse_nonregular_lock_path(path)?;
    OpenOptions::new().append(true).create(true).open(path)
}

/// [`lock`], with the instant `flock` was acquired: the identity proof after
/// it runs under the lock, so a hold is timed from that instant.
///
/// # Errors
///
/// As [`lock`].
pub(crate) fn lock_timed(path: &Path, wait: Duration) -> io::Result<(File, Instant)> {
    let file = lock_file(path)?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => {
                let acquired = Instant::now();
                let names = names_file(path, &file).map_err(|why| {
                    io::Error::new(
                        why.kind(),
                        format!("{}: acquired lock path unavailable: {why}", path.display()),
                    )
                })?;
                if !names {
                    return Err(io::Error::other(format!(
                        "{}: acquired lock no longer names the same regular file",
                        path.display()
                    )));
                }
                return Ok((file, acquired));
            }
            Err(TryLockError::WouldBlock) => {
                if started.elapsed() >= wait {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "another writer holds the lock",
                    ));
                }
                std::thread::sleep(LOCK_POLL);
            }
            Err(TryLockError::Error(why)) => return Err(why),
        }
    }
}

/// Whether `path` is the open regular `file` itself, never followed: a lock
/// whose directory was removed and made again names another file there.
///
/// # Errors
///
/// Either one's metadata not being readable.
pub(crate) fn names_file(path: &Path, file: &File) -> io::Result<bool> {
    let observed = node_meta(path)?;
    let held = file.metadata()?;
    Ok(observed.is_file() && (observed.dev(), observed.ino()) == (held.dev(), held.ino()))
}

/// The node at a path itself, a link included: every publication by a rename
/// makes another one, also when it brings an earlier target back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NodeId {
    file: (u64, u64),
    changed: (i64, i64),
}

/// The node at `path`, never followed; `None` when there is none or its
/// metadata cannot be read.
pub(crate) fn node_id(path: &Path) -> Option<NodeId> {
    let meta = node_meta(path).ok()?;
    Some(NodeId {
        file: (meta.dev(), meta.ino()),
        changed: (meta.ctime(), meta.ctime_nsec()),
    })
}

/// The last counted append's split on this thread (`cfg(test)` only, for the
/// profile): the journal append (lock, write, sync) and the count it added.
#[cfg(test)]
pub(crate) mod counted_split {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    thread_local! {
        static MARKS: Cell<[Option<Instant>; 3]> = const { Cell::new([None; 3]) };
    }

    /// Mark point `at` (0 call, 1 appended, 2 counted) now; a call (0)
    /// clears the marks a previous call left.
    pub(crate) fn mark(at: usize) {
        MARKS.with(|marks| {
            let mut now = if at == 0 { [None; 3] } else { marks.get() };
            if let Some(slot) = now.get_mut(at) {
                *slot = Some(Instant::now());
            }
            marks.set(now);
        });
    }

    /// `(append, added)` of the last complete counted append, then cleared.
    pub(crate) fn take() -> Option<(Duration, Duration)> {
        let [call, appended, counted] = MARKS.with(|marks| marks.replace([None; 3]));
        Some((appended? - call?, counted? - appended?))
    }
}

/// [`append`], with where the bytes start and the appended handle's status
/// after the write: the offset and identity an event-time count needs. The
/// outer `Err` is an append failure; the inner one, read after the commit,
/// leaves the bytes appended.
fn append_seen(path: &Path, bytes: &[u8]) -> io::Result<(u64, io::Result<std::fs::Metadata>)> {
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    let at = Sink::len(&mut file)?;
    commit(&mut file, bytes)?;
    Ok((at, appended_identity(&file)))
}

/// The appended handle's status, read after the commit: the event-time
/// count's identity of the journal it wrote.
fn appended_identity(file: &File) -> io::Result<std::fs::Metadata> {
    #[cfg(test)]
    {
        if identity_fault::take() {
            return Err(io::Error::other("injected post-append identity fault"));
        }
    }
    file.metadata()
}

/// A one-shot fault on the post-append identity read (`cfg(test)` only):
/// the journal bytes are already committed when it fires.
#[cfg(test)]
pub(crate) mod identity_fault {
    use std::cell::Cell;

    thread_local! {
        static ARMED: Cell<bool> = const { Cell::new(false) };
    }

    /// The next post-append identity read on this thread fails, once.
    pub(crate) fn arm() {
        ARMED.with(|armed| armed.set(true));
    }

    /// Whether a fault was armed; disarms it.
    pub(super) fn take() -> bool {
        ARMED.with(Cell::take)
    }
}

/// Append `bytes` to `path`, creating it, as one transaction under the lock
/// the caller holds.
fn append(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    commit(&mut file, bytes)
}

/// What a transactional append needs from its container.
trait Sink {
    /// The current length — the point to roll back to.
    fn len(&mut self) -> io::Result<u64>;
    /// Write all of `bytes`, possibly failing after a prefix.
    fn put(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// Make what was written durable — `fdatasync`.
    fn sync(&mut self) -> io::Result<()>;
    /// Cut the container back to `len`.
    fn truncate(&mut self, len: u64) -> io::Result<()>;
}

impl Sink for File {
    fn len(&mut self) -> io::Result<u64> {
        self.metadata().map(|meta| meta.len())
    }
    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write_all(bytes)
    }
    fn sync(&mut self) -> io::Result<()> {
        self.sync_data()
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.set_len(len)
    }
}

/// Write `bytes` so that afterwards the container holds either all of them,
/// durably, or none of them.
fn commit(sink: &mut impl Sink, bytes: &[u8]) -> io::Result<()> {
    let before = sink.len()?;
    match sink.put(bytes).and_then(|()| sink.sync()) {
        Ok(()) => Ok(()),
        Err(failed) => match sink.truncate(before).and_then(|()| sink.sync()) {
            Ok(()) => Err(failed),
            Err(rollback) => Err(io::Error::new(
                rollback.kind(),
                format!(
                    "{failed}; and rolling the container back to {before} bytes failed: {rollback} \
                     — the container's state is UNKNOWN"
                ),
            )),
        },
    }
}

#[cfg(test)]
#[path = "store/tests/custody_spec.rs"]
mod custody_spec;

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "tests read back what the door wrote; the boundary is on product code — see clippy.toml"
)]
mod tests {
    mod chatq1_spec;
    mod chatq2_spec;

    use super::{
        EVENTS, LOCK_WAIT, MEMO, META, Sink, SourcePresence, StampGap, commit, lock, lock_path,
        open, source_presence,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// Refused with `Unreadable` where `HOLD_FLAGS` spells a pair, else `Unavailable`.
    const REFUSED: StampGap = match super::HOLD_FLAGS {
        Some(_) => StampGap::Unreadable,
        None => StampGap::Unavailable,
    };

    fn scratch(tag: &str) -> PathBuf {
        let dir = PathBuf::from(format!("/tmp/ae-store-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // Only a proven NotFound is absent: a directory, a link and a node whose
    // metadata cannot be read all answer that something may be there.
    #[test]
    fn a_presence_is_absent_only_on_a_proven_not_found() {
        use super::{SourcePresence, source_presence};
        let dir = scratch("presence");
        std::fs::write(dir.join("file"), b"x").unwrap();
        std::fs::create_dir(dir.join("dir")).unwrap();
        std::os::unix::fs::symlink(dir.join("file"), dir.join("link")).unwrap();
        let sealed = dir.join("sealed");
        std::fs::create_dir(&sealed).unwrap();
        std::fs::write(sealed.join("inside"), b"x").unwrap();
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let hidden = source_presence(&sealed.join("inside"));
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o755)).unwrap();
        let answers =
            ["absent", "file", "dir", "link"].map(|name| source_presence(&dir.join(name)));
        let _ = std::fs::remove_dir_all(&dir);
        let irregular = |what: &str| SourcePresence::Irregular(what.to_owned());
        assert_eq!(
            answers,
            [
                SourcePresence::Absent,
                SourcePresence::Regular,
                irregular("a directory"),
                irregular("a symlink"),
            ]
        );
        // A host that ignores the mode (root) reads through to the file; skip
        // that arm. Never Absent: something IS there.
        assert!(
            matches!(
                hidden,
                SourcePresence::Irregular(_) | SourcePresence::Regular
            ),
            "{hidden:?}"
        );
        if hidden == SourcePresence::Regular {
            eprintln!("SKIP: this host searched a 0000 directory");
        }
    }

    #[test]
    fn a_stamp_never_writes_through_a_name_it_did_not_create() {
        // I-1. The temp name is PREDICTABLE, and it sits in session state a
        // human edits. `File::create` would follow a link planted there and
        // truncate whatever it points at — a file outside this session — and
        // the error cleanup would then unlink a name this process never owned.
        let dir = scratch("exclusive");
        let store = open(&dir);
        let victim = dir.join("someone-elses-file");
        let bytes = b"THIS MUST SURVIVE\n";

        for (shape, plant) in [
            ("a regular file", false),
            ("a symlink to a file outside the session", true),
        ] {
            std::fs::write(&victim, bytes).unwrap();
            let temp = store.launch_attempt_temp();
            let _ = std::fs::remove_file(&temp);
            let _ = std::fs::remove_file(store.launch_attempt_path());
            if plant {
                std::os::unix::fs::symlink(&victim, &temp).unwrap();
            } else {
                std::fs::write(&temp, bytes).unwrap();
            }

            let refused = store.stamp_launch_attempt(1_789_105_855);
            assert!(refused.is_err(), "{shape}: the stamp must refuse");
            assert_eq!(
                std::fs::read(&victim).unwrap(),
                bytes,
                "{shape}: the foreign target was written through"
            );
            assert!(
                !store.launch_attempt_path().exists(),
                "{shape}: a refused stamp published itself anyway"
            );
            assert!(
                std::fs::symlink_metadata(&temp).is_ok(),
                "{shape}: the collision was removed, and it was never ours to remove"
            );
            if !plant {
                // The collision is the victim here: a regular file already at
                // the temp name is someone else's too, and refusing it is only
                // half the promise if its bytes moved.
                assert_eq!(
                    std::fs::read(&temp).unwrap(),
                    bytes,
                    "{shape}: the file already at the temp name was written through"
                );
            }
            let _ = std::fs::remove_file(&temp);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_store_is_the_one_place_the_file_names_are_spelled() {
        let store = open(Path::new("/sessions/demo"));
        assert_eq!(
            store.events_path(),
            Path::new("/sessions/demo/events.jsonl")
        );
        assert_eq!(store.memo_path(), Path::new("/sessions/demo/memo.tsv"));
        assert_eq!(
            lock_path(&store.events_path()),
            Path::new("/sessions/demo/events.jsonl.lock"),
            "the lock is the file's own name plus .lock — the spelling bash took"
        );
        assert_eq!(
            lock_path(&store.memo_path()).file_name().unwrap(),
            "memo.tsv.lock"
        );
        // The data file and the lock beside it derive from ONE name, so
        // neither can move without the other. Equal strings would not say that:
        // the lock is asserted to BE the derived path, not to look like it.
        assert_eq!(store.meta_path(), Path::new("/sessions/demo/meta"));
        assert_eq!(store.meta_lock(), lock_path(&store.meta_path()));
        assert_eq!(store.meta_lock().file_name().unwrap(), "meta.lock");
        assert_eq!(crate::meta::FILE, META, "one spelling, re-exported");
        assert_eq!((EVENTS, MEMO, META), ("events.jsonl", "memo.tsv", "meta"));
    }

    #[test]
    fn both_appends_go_through_one_locked_transaction() {
        let dir = scratch("append");
        let store = open(&dir);
        store
            .append_event("{\"ts\":\"t1\",\"action\":\"state\"}\n")
            .unwrap();
        store
            .append_event("{\"ts\":\"t2\",\"action\":\"state\"}\n")
            .unwrap();
        store.append_memo(b"t1\tcl:lead\tgeneral\tnote\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(store.events_path())
                .unwrap()
                .lines()
                .count(),
            2,
            "the second event APPENDS; the first is untouched"
        );
        assert_eq!(
            std::fs::read_to_string(store.memo_path()).unwrap(),
            "t1\tcl:lead\tgeneral\tnote\n"
        );
        for path in [store.events_path(), store.memo_path()] {
            assert!(lock_path(&path).exists(), "each file took its own lock");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A bool could not carry this: a node that is NOT THERE and a node that
    /// exists but is a directory, a socket or a link must read differently, and
    /// none of the non-regular shapes may ever be opened — a FIFO open without
    /// a gate blocks the reader for good.
    #[test]
    fn a_nonregular_events_node_is_invalid_not_absent_and_is_never_opened() {
        use super::SourceRead;
        let dir = scratch("source");
        let store = open(&dir);
        let events = store.events_path();
        assert_eq!(store.events_source(), SourceRead::Absent, "no node yet");
        std::fs::write(&events, b"{\"a\":1}\n").unwrap();
        assert_eq!(
            store.events_source(),
            SourceRead::Ready(b"{\"a\":1}\n".to_vec()),
            "a regular file is read whole"
        );
        std::fs::remove_file(&events).unwrap();
        std::fs::create_dir_all(&events).unwrap();
        assert!(
            matches!(store.events_source(), SourceRead::Invalid(reason) if reason.contains("directory")),
            "a directory is rejected before any open"
        );
        std::fs::remove_dir_all(&events).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(&events).unwrap();
        assert!(
            matches!(store.events_source(), SourceRead::Invalid(reason) if reason.contains("socket")),
            "a socket is rejected before any open"
        );
        drop(socket);
        std::fs::remove_file(&events).unwrap();
        // A SYMLINK, even when it points at a readable regular file, is
        // classified by its own node: nothing is followed.
        let target = dir.join("outside");
        std::fs::write(&target, b"secret\n").unwrap();
        std::os::unix::fs::symlink(&target, &events).unwrap();
        assert!(
            matches!(store.events_source(), SourceRead::Invalid(reason) if reason.contains("symlink")),
            "a symlink is never followed"
        );
        std::fs::remove_file(&events).unwrap();
        // A REGULAR file that exists and cannot be read is the one reported case.
        std::fs::write(&events, b"x").unwrap();
        std::fs::set_permissions(&events, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&events).is_err() {
            assert!(
                matches!(store.events_source(), SourceRead::Unreadable(_)),
                "a regular file that cannot be read is UNREADABLE, not absent"
            );
        }
        std::fs::set_permissions(&events, std::fs::Permissions::from_mode(0o644)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_memo_gate_answers_quietly_for_anything_that_is_not_a_regular_file() {
        let dir = scratch("memo");
        let store = open(&dir);
        assert_eq!(store.memo_bytes().unwrap(), b"", "no memo file yet");
        std::fs::write(store.memo_path(), b"t1\tcl:lead\tgeneral\tnote\n").unwrap();
        assert_eq!(
            store.memo_bytes().unwrap(),
            b"t1\tcl:lead\tgeneral\tnote\n",
            "a regular file is read whole"
        );
        // Anything that is not a regular file is the empty answer, never
        // opened: a directory, a socket (bound here from safe std — the FIFO
        // that would BLOCK an ungated open needs mkfifo and is covered
        // black-box).
        std::fs::remove_file(store.memo_path()).unwrap();
        std::fs::create_dir_all(store.memo_path()).unwrap();
        assert_eq!(store.memo_bytes().unwrap(), b"", "a directory");
        std::fs::remove_dir_all(store.memo_path()).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(store.memo_path()).unwrap();
        assert_eq!(store.memo_bytes().unwrap(), b"", "a socket");
        drop(socket);
        std::fs::remove_file(store.memo_path()).unwrap();
        // A REGULAR file that cannot be read is the one reported case.
        std::fs::write(store.memo_path(), b"x").unwrap();
        std::fs::set_permissions(store.memo_path(), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        if std::fs::read(store.memo_path()).is_err() {
            assert!(
                store.memo_bytes().is_err(),
                "a regular memo file that exists but cannot be read is reported"
            );
        }
        std::fs::set_permissions(store.memo_path(), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Only a regular file has an identity, read through a link; it holds while
    // nothing changes and moves with a `chmod`.
    #[test]
    fn an_identity_belongs_to_a_regular_file_and_moves_with_its_mode() {
        let dir = scratch("identity");
        let store = open(&dir);
        assert_eq!(store.events_identity(), None, "absent");
        std::fs::create_dir(store.events_path()).unwrap();
        assert_eq!(store.events_identity(), None, "a directory");
        std::fs::remove_dir(store.events_path()).unwrap();
        std::os::unix::fs::symlink(dir.join("target"), store.events_path()).unwrap();
        assert_eq!(store.events_identity(), None, "a dangling link");
        std::fs::write(dir.join("target"), b"memo\n").unwrap();
        let linked = store.events_identity().expect("a link to a regular file");
        assert_eq!(linked.bytes(), 5, "the target's length");
        std::fs::remove_file(store.events_path()).unwrap();
        std::fs::write(store.events_path(), b"{}\n").unwrap();
        let before = store.events_identity().expect("a regular file");
        assert_eq!(store.events_identity(), Some(before), "nothing changed");
        assert_ne!(before, linked, "another file");
        let mode = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(store.events_path(), mode).unwrap();
        assert_ne!(store.events_identity(), Some(before), "a chmod");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_held_lock_is_refused_at_the_bound_with_no_bytes_written() {
        let dir = scratch("held");
        let store = open(&dir);
        let held = lock_path(&store.events_path());
        // Another open file description holding the same flock.
        let holder = lock(&held, Duration::from_millis(10)).unwrap();
        let started = std::time::Instant::now();
        let waited = lock(&held, Duration::from_millis(150));
        assert!(waited.is_err(), "the lock is held");
        assert!(
            started.elapsed() >= Duration::from_millis(150),
            "the bound was honoured"
        );
        drop(holder);
        assert!(lock(&held, Duration::from_millis(10)).is_ok(), "released");
        // The real path uses the real bound: 5s.
        assert_eq!(LOCK_WAIT, Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The lock path's OWN node decides, before any open: a link is refused and
    /// its target is never created or locked through, a directory, a socket
    /// and a DEVICE are refused by name, and absent and regular are the two
    /// shapes that proceed.
    ///
    /// The refusals are asserted by the WHOLE message — the leg, the path and
    /// "refused before any open" — because a bare substring like "directory"
    /// also matches the kernel's own `EISDIR`, which is the very answer this
    /// gate exists to pre-empt. A `contains` there would stay green with the
    /// gate deleted.
    #[test]
    fn a_nonregular_lock_path_is_refused_by_name_before_any_open() {
        let dir = scratch("lockpath");
        let refuse = |path: &Path, leg: &str| {
            let refused = lock(path, Duration::ZERO)
                .expect_err(&format!("a {leg} lock path must refuse before any open"));
            assert_eq!(
                refused.to_string(),
                format!(
                    "{}: the lock path is {leg} — refused before any open",
                    path.display()
                ),
                "the refusal names the leg and the path, and comes from the gate"
            );
        };

        let link_target = dir.join("outside");
        std::fs::write(&link_target, b"THIS MUST SURVIVE\n").unwrap();
        let link = dir.join("existing.lock");
        std::os::unix::fs::symlink(&link_target, &link).unwrap();
        refuse(&link, "a symlink");
        assert_eq!(
            std::fs::read(&link_target).unwrap(),
            b"THIS MUST SURVIVE\n",
            "the gate was defeated: the lock was taken through the symlink"
        );

        let absent_target = dir.join("never-created");
        let dangling = dir.join("dangling.lock");
        std::os::unix::fs::symlink(&absent_target, &dangling).unwrap();
        refuse(&dangling, "a symlink");
        assert!(
            !absent_target.exists(),
            "the gate was defeated: the link target was created through the link"
        );

        let as_dir = dir.join("dir.lock");
        std::fs::create_dir_all(&as_dir).unwrap();
        refuse(&as_dir, "a directory");

        let as_socket = dir.join("socket.lock");
        let listener = std::os::unix::net::UnixListener::bind(&as_socket).unwrap();
        refuse(&as_socket, "a socket");
        drop(listener);

        // A CHARACTER DEVICE every host this suite runs on carries. Its open
        // with `create(true).append(true)` SUCCEEDS, so the gate is the only
        // thing standing between a lock path and writing into a device node.
        refuse(Path::new("/dev/null"), "a device");

        let fresh = dir.join("fresh.lock");
        assert!(!fresh.exists(), "the fixture starts absent");
        let held = lock(&fresh, Duration::ZERO).expect("an absent lock path is created and locked");
        assert!(fresh.is_file(), "the lock file was created");
        drop(held);
        let held = lock(&fresh, Duration::ZERO).expect("a regular lock file locks again");
        drop(held);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A container that fails on demand: after `fail_after` bytes of a put, or
    /// at sync, or at truncate.
    #[derive(Default)]
    struct Flaky {
        held: Vec<u8>,
        fail_put_after: Option<usize>,
        /// Per sync call, in order: `true` fails that call.
        fail_syncs: Vec<bool>,
        /// How many syncs were asked for.
        syncs: usize,
        fail_truncate: bool,
        truncated_to: Vec<u64>,
    }

    impl Sink for Flaky {
        fn len(&mut self) -> std::io::Result<u64> {
            Ok(self.held.len() as u64)
        }
        fn put(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            if let Some(prefix) = self.fail_put_after {
                self.held
                    .extend_from_slice(&bytes[..prefix.min(bytes.len())]);
                return Err(std::io::Error::other("disk full after a prefix"));
            }
            self.held.extend_from_slice(bytes);
            Ok(())
        }
        fn sync(&mut self) -> std::io::Result<()> {
            let call = self.syncs;
            self.syncs += 1;
            if self.fail_syncs.get(call).copied().unwrap_or(false) {
                return Err(std::io::Error::other(format!("sync {} failed", call + 1)));
            }
            Ok(())
        }
        fn truncate(&mut self, len: u64) -> std::io::Result<()> {
            self.truncated_to.push(len);
            if self.fail_truncate {
                return Err(std::io::Error::other("truncate failed"));
            }
            self.held.truncate(usize::try_from(len).unwrap());
            Ok(())
        }
    }

    #[test]
    fn a_write_that_fails_after_a_prefix_rolls_the_container_back() {
        let mut sink = Flaky {
            held: b"{\"ts\":\"earlier\"}\n".to_vec(),
            fail_put_after: Some(7),
            ..Flaky::default()
        };
        let before = sink.held.clone();
        let result = commit(&mut sink, b"{\"ts\":\"now\",\"action\":\"state\"}\n");
        assert!(result.is_err());
        assert_eq!(
            sink.held, before,
            "not one byte of the failed record survives"
        );
        assert_eq!(sink.truncated_to, vec![before.len() as u64]);
    }

    #[test]
    fn a_sync_that_fails_after_a_complete_write_rolls_the_container_back_too() {
        // The subtler arm: the bytes are all there, the caller is told "not
        // recorded", and without the rollback the next reader would find a
        // state nobody acknowledged.
        let mut sink = Flaky {
            fail_syncs: vec![true],
            ..Flaky::default()
        };
        let result = commit(&mut sink, b"{\"action\":\"state\"}\n");
        assert_eq!(
            result.unwrap_err().to_string(),
            "sync 1 failed",
            "the write's error"
        );
        assert!(sink.held.is_empty());
        assert_eq!(sink.truncated_to, vec![0]);
        assert_eq!(sink.syncs, 2, "the rollback was synced too");
    }

    #[test]
    fn a_rollback_whose_own_sync_fails_is_reported_as_an_unknown_state() {
        // The body reached durable storage, the sync after it failed, the cut
        // back succeeded in the page cache — and THAT sync failed.
        let mut sink = Flaky {
            fail_syncs: vec![true, true],
            ..Flaky::default()
        };
        let why = commit(&mut sink, b"{\"action\":\"state\"}\n")
            .unwrap_err()
            .to_string();
        assert!(why.contains("sync 1 failed"), "{why}");
        assert!(
            why.contains("rolling the container back to 0 bytes failed: sync 2 failed"),
            "{why}"
        );
        assert!(why.contains("UNKNOWN"), "{why}");
        assert_eq!(sink.syncs, 2);
    }

    #[test]
    fn a_rollback_that_fails_is_what_gets_reported() {
        let mut sink = Flaky {
            fail_put_after: Some(2),
            fail_truncate: true,
            ..Flaky::default()
        };
        let why = commit(&mut sink, b"abcdef").unwrap_err().to_string();
        assert!(why.contains("disk full after a prefix"), "{why}");
        assert!(
            why.contains("rolling the container back to 0 bytes failed"),
            "{why}"
        );
        assert!(why.contains("UNKNOWN"), "{why}");
        assert_eq!(sink.syncs, 0, "a failed truncate is not followed by a sync");
    }

    #[test]
    fn a_successful_commit_never_truncates() {
        let mut sink = Flaky::default();
        commit(&mut sink, b"line\n").unwrap();
        assert_eq!(sink.held, b"line\n");
        assert!(sink.truncated_to.is_empty());
        assert_eq!(sink.syncs, 1, "one sync, for the write");
    }

    #[test]
    fn the_stamp_hold_refuses_what_its_lstat_did_not_see() {
        let dir = scratch("hold-open");
        let store = open(&dir);
        let path = store.launch_attempt_path();
        let aside = dir.join("aside");
        // A regular replacement with the SAME bytes: identity, not content.
        store.stamp_launch_attempt(1_789_105_855).unwrap();
        let node = store.stamp_node().unwrap();
        store.stamp_launch_attempt(1_789_105_855).unwrap();
        assert_eq!(node.open().err(), Some(REFUSED), "a replacement");
        // A link to the SAME inode: only O_NOFOLLOW refuses it.
        let node = store.stamp_node().unwrap();
        std::fs::rename(&path, &aside).unwrap();
        std::os::unix::fs::symlink(&aside, &path).unwrap();
        assert_eq!(node.open().err(), Some(REFUSED), "a link");
        std::fs::remove_file(&path).unwrap();
        // No stamp at the lstat is nothing to hold; a link or a directory is no
        // node at all.
        assert_eq!(store.stamp_node().err(), Some(StampGap::Absent), "absent");
        std::os::unix::fs::symlink(&aside, &path).unwrap();
        assert_eq!(
            store.stamp_node().err(),
            Some(StampGap::Unreadable),
            "a link"
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(
            store.stamp_node().err(),
            Some(StampGap::Unreadable),
            "a directory"
        );
        std::fs::remove_dir(&path).unwrap();
        // Present at the lstat, gone by the open: damage, never an absence.
        store.stamp_launch_attempt(1_789_105_855).unwrap();
        let node = store.stamp_node().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(node.open().err(), Some(REFUSED), "gone by the open");
        // A parent that is not a directory: damage, never an absence.
        let file = dir.join("not-a-dir");
        std::fs::write(&file, b"").unwrap();
        assert_eq!(
            open(&file).stamp_node().err(),
            Some(StampGap::Unreadable),
            "ENOTDIR"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_stamp_hold_takes_only_a_positive_epoch() {
        let dir = scratch("hold-bytes");
        let store = open(&dir);
        for body in [&b"0\n"[..], b"-5\n", &[b'1'; 65], b"\xff\xfe", b"soon\n"] {
            std::fs::write(store.launch_attempt_path(), body).unwrap();
            let node = store.stamp_node().unwrap();
            assert_eq!(node.open().err(), Some(REFUSED), "{body:?}");
        }
        let padded = format!("{:<65}", 1_789_105_855);
        std::fs::write(store.launch_attempt_path(), &padded).unwrap();
        let node = store.stamp_node().unwrap();
        assert_eq!(node.open().err(), Some(REFUSED), "{padded:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_held_stamp_matches_until_its_path_names_another_node() {
        let dir = scratch("hold-matches");
        let store = open(&dir);
        let path = store.launch_attempt_path();
        let aside = dir.join("aside");
        if super::HOLD_FLAGS.is_none() {
            // No flag pair here: the hold cannot be taken at all.
            store.stamp_launch_attempt(1_789_105_855).unwrap();
            let open = store.stamp_node().unwrap().open();
            assert_eq!(open.err(), Some(REFUSED), "no hold");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let acquire = |store: &super::SessionStore| {
            store.stamp_launch_attempt(1_789_105_855).unwrap();
            store.stamp_node().unwrap().open().unwrap()
        };
        let held = acquire(&store);
        for _ in 0..3 {
            assert!(held.matches(), "untouched");
        }
        store.stamp_launch_attempt(1_789_105_855).unwrap();
        assert!(!held.matches(), "a restamp with the same epoch");
        let held = acquire(&store);
        std::fs::rename(&path, &aside).unwrap();
        std::os::unix::fs::symlink(&aside, &path).unwrap();
        assert!(!held.matches(), "a link to the same inode");
        std::fs::remove_file(&path).unwrap();
        let held = acquire(&store);
        std::fs::remove_file(&path).unwrap();
        assert!(!held.matches(), "unlinked");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The capped read never opens a non-regular node and never allocates past
    /// its cap: exactly the cap is read, one byte more is `Oversized`.
    #[test]
    fn a_capped_read_names_every_refusal_and_stops_at_its_cap() {
        use super::{Oversized, SourceRead, read_capped};
        let dir = scratch("capped");
        let path = dir.join("draft");
        assert_eq!(read_capped(&path, 4), Ok(SourceRead::Absent));
        std::fs::write(&path, b"abcd").unwrap();
        assert_eq!(
            read_capped(&path, 4),
            Ok(SourceRead::Ready(b"abcd".to_vec()))
        );
        std::fs::write(&path, b"abcde").unwrap();
        assert_eq!(read_capped(&path, 4), Err(Oversized));
        assert_eq!(
            read_capped(&path, u64::MAX),
            Ok(SourceRead::Ready(b"abcde".to_vec())),
            "the largest cap cannot overflow"
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unread = |read| matches!(read, Ok(SourceRead::Unreadable(_)));
        let x = path.join("x");
        assert!(unread(read_capped(&path, 4)) && unread(read_capped(&x, 4)));
        assert!(unread(super::read_capped_in(&x, "a", 4)));
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), &path).unwrap();
        assert_eq!(
            read_capped(&path, 4),
            Ok(SourceRead::Invalid("a symlink".to_owned()))
        );
        std::fs::remove_file(&path).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert_eq!(
            read_capped(&path, 4),
            Ok(SourceRead::Invalid("a socket".to_owned()))
        );
        drop(socket);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(
            read_capped(&path, 4),
            Ok(SourceRead::Invalid("a directory".to_owned()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The read-door contract for a regular file that is removed after it was
    /// classified and before it is opened (#316): the node is gone, so the read
    /// is `Absent` — never `Unreadable`, never an empty or stale `Ready` — nothing
    /// was opened, and `node` still carries the status that classified it.
    #[test]
    fn a_file_removed_between_classification_and_open_reads_absent() {
        use super::{SourceRead, classified_hook, read_capped_identified};
        let dir = scratch("removed-at-open");
        let (path, other) = (dir.join("draft"), dir.join("other"));
        std::fs::write(&path, b"abcd").unwrap();
        std::fs::write(&other, b"zz").unwrap();

        // The hook belongs to `path` alone: a read of another file leaves it
        // armed, and the file it would remove is still read whole.
        let victim = path.clone();
        classified_hook::arm(&path, move || std::fs::remove_file(&victim).unwrap());
        let unrelated = read_capped_identified(&other, 4);
        assert_eq!(unrelated.read, Ok(SourceRead::Ready(b"zz".to_vec())));
        assert!(path.exists(), "a read of another path ran the hook");

        // The read of `path` classifies it as a regular file of 4 bytes, then
        // the hook removes it, then the open finds nothing.
        let seen = read_capped_identified(&path, 4);
        assert!(!path.exists(), "the hook did not run between the two steps");
        assert_eq!(seen.read, Ok(SourceRead::Absent));
        assert!(
            seen.opened.is_none(),
            "nothing was opened: {:?}",
            seen.opened
        );
        let node = seen
            .node
            .expect("the classification came before the removal");
        assert!(node.is_file() && node.len() == 4, "{node:?}");

        // One shot: with the file back, the next read is a plain read.
        std::fs::write(&path, b"abcd").unwrap();
        let again = read_capped_identified(&path, 4);
        assert_eq!(again.read, Ok(SourceRead::Ready(b"abcd".to_vec())));
        assert!(again.opened.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The no-follow read refuses a link that replaces the classified file
    /// between the classification and the open, and a link or directory that
    /// stood there from the start, without reading a byte through either. The
    /// FIFO that would block an ungated open needs mkfifo and is covered
    /// black-box (`tests/it/app_view_file_spec.rs`).
    #[test]
    fn a_nofollow_read_refuses_a_link_swapped_in_at_the_open() {
        use super::{Oversized, SourceRead, classified_hook, read_nofollow_capped};
        if super::HOLD_FLAGS.is_none() {
            // An unshipped target reads nothing: there is nothing to refuse.
            return;
        }
        let dir = scratch("nofollow");
        let (path, target) = (dir.join("view"), dir.join("target"));
        std::fs::write(&path, b"abcd").unwrap();
        std::fs::write(&target, b"zzzz").unwrap();
        assert_eq!(
            read_nofollow_capped(&path, 4),
            Ok(SourceRead::Ready(b"abcd".to_vec())),
            "a regular file reads whole"
        );
        assert_eq!(read_nofollow_capped(&path, 3), Err(Oversized), "over cap");

        // The classification sees a regular file; the hook then swaps a link
        // to other valid bytes in; the open must refuse it.
        let (victim, aim) = (path.clone(), target.clone());
        classified_hook::arm(&path, move || {
            std::fs::remove_file(&victim).unwrap();
            std::os::unix::fs::symlink(&aim, &victim).unwrap();
        });
        let swapped = read_nofollow_capped(&path, 4);
        assert!(
            std::fs::symlink_metadata(&path).unwrap().is_symlink(),
            "the hook did not run between the two steps"
        );
        assert!(
            matches!(swapped, Ok(SourceRead::Unreadable(_))),
            "a swapped-in link must not be followed: {swapped:?}"
        );

        // A link or a directory that stands there from the start is Invalid.
        assert_eq!(
            read_nofollow_capped(&path, 4),
            Ok(SourceRead::Invalid("a symlink".to_owned()))
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(
            read_nofollow_capped(&path, 4),
            Ok(SourceRead::Invalid("a directory".to_owned()))
        );
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(read_nofollow_capped(&path, 4), Ok(SourceRead::Absent));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A node that is not there reads `Absent`, whether it was never there or
    /// went between the classification and the open; a node that cannot even be
    /// looked at is `Unreadable`: damage is never read as an empty container.
    #[test]
    fn a_nofollow_read_tells_a_vanished_file_from_one_that_cannot_be_looked_at() {
        use super::{SourceRead, classified_hook, read_nofollow_capped};
        if super::HOLD_FLAGS.is_none() {
            return;
        }
        let dir = scratch("nofollow-gone");
        let path = dir.join("view");
        std::fs::write(dir.join("plain"), b"x").unwrap();
        let below = dir.join("plain").join("view");
        assert!(
            matches!(
                read_nofollow_capped(&below, 4),
                Ok(SourceRead::Unreadable(_))
            ),
            "a path below a file cannot be looked at: not absent"
        );
        std::fs::write(&path, b"abcd").unwrap();
        let victim = path.clone();
        classified_hook::arm(&path, move || std::fs::remove_file(&victim).unwrap());
        assert_eq!(
            read_nofollow_capped(&path, 4),
            Ok(SourceRead::Absent),
            "gone between the classification and the open"
        );
        assert_eq!(read_nofollow_capped(&path, 4), Ok(SourceRead::Absent));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A decided append is one transaction: another holder of the journal lock
    /// is refused while the decision runs, an append racing it lands after the
    /// decided line, and a refusal writes nothing.
    #[test]
    fn a_decided_append_holds_the_journal_lock_from_its_read_through_its_write() {
        let dir = scratch("decided");
        let store = open(&dir);
        store.append_event("first\n").unwrap();
        let (events, (ready, go)) = (store.events_path(), std::sync::mpsc::channel());
        let racer = open(&dir);
        let racer = std::thread::spawn(move || {
            go.recv_timeout(Duration::from_secs(30))
                .map(|()| racer.append_event("racer\n"))
        });
        let mut competing = None;
        let decided = store.append_event_decided(|journal| {
            let fd = std::fs::File::options()
                .append(true)
                .open(lock_path(&events));
            competing = Some(fd.map(|fd| fd.try_lock()));
            ready.send(()).unwrap();
            match journal {
                super::SourceRead::Ready(bytes) if bytes == b"first\n" => {
                    Ok("decided\n".to_owned())
                }
                _ => Err("not the journal as it stood"),
            }
        });
        let landed = racer.join().unwrap();
        assert!(matches!(decided, Ok(Ok(()))), "{decided:?}");
        assert!(matches!(landed, Ok(Ok(()))), "{landed:?}");
        assert!(
            matches!(competing, Some(Ok(Err(std::fs::TryLockError::WouldBlock)))),
            "another fd took the journal lock while the decision ran: {competing:?}"
        );
        assert_eq!(std::fs::read(&events).unwrap(), b"first\ndecided\nracer\n");
        let refused = store.append_event_decided(|_| Err::<String, _>("no"));
        assert!(matches!(refused, Ok(Err("no"))), "{refused:?}");
        assert_eq!(std::fs::read(&events).unwrap(), b"first\ndecided\nracer\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A read inside a directory refuses a linked directory and any name that
    /// is not one plain file name, before it opens anything.
    #[test]
    fn a_capped_read_inside_a_directory_never_follows_it_or_leaves_it() {
        use super::{SourceRead, read_capped_in};
        let root = scratch("capped-in");
        let (real, linked) = (root.join("messages"), root.join("linked"));
        assert_eq!(read_capped_in(&real, "a", 4), Ok(SourceRead::Absent));
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("a"), b"abc").unwrap();
        std::fs::write(root.join("b"), b"out").unwrap();
        assert_eq!(
            read_capped_in(&real, "a", 4),
            Ok(SourceRead::Ready(b"abc".to_vec()))
        );
        std::os::unix::fs::symlink(&real, &linked).unwrap();
        let refused = |what: &str| Ok(SourceRead::Invalid(what.to_owned()));
        assert_eq!(
            read_capped_in(&linked, "a", 4),
            refused("its directory is a symlink")
        );
        assert_eq!(
            read_capped_in(&root.join("b"), "a", 4),
            refused("its directory is a regular file")
        );
        for name in ["", ".", "..", "../b", "x/a"] {
            let why = format!("{name:?} is not one file name");
            assert_eq!(read_capped_in(&real, name, 4), refused(&why), "{name}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A private publish into a directory takes one plain file name inside a
    /// real directory, and writes nothing anywhere for anything else.
    #[test]
    fn a_private_publish_into_a_directory_takes_one_plain_file_name_only() {
        let root = scratch("publish-in");
        let dir = root.join("dir");
        std::fs::create_dir(&dir).unwrap();
        for name in ["", ".", "..", "../b", "x/a"] {
            let refused =
                super::publish_private_in(&dir, name, b"x").map_err(|why| why.to_string());
            assert_eq!(refused, Err("not one file name".to_owned()), "{name:?}");
        }
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        let (file, linked) = (root.join("file"), root.join("linked"));
        std::fs::write(&file, b"").unwrap();
        std::os::unix::fs::symlink(&dir, &linked).unwrap();
        for not_dir in [&file, &linked] {
            let refused =
                super::publish_private_in(not_dir, "a", b"x").map_err(|why| why.to_string());
            let why = "the directory is not a real directory".to_owned();
            assert_eq!(refused, Err(why), "{not_dir:?}");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert_eq!(std::fs::read(&file).unwrap(), b"");
        super::publish_private_in(&dir, "a", b"x").unwrap();
        assert_eq!(std::fs::read(dir.join("a")).unwrap(), b"x");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A private publish is 0600, replaces whole, and a failed replacement —
    /// at the temp or at the rename — leaves the old bytes and no temp.
    #[test]
    fn a_private_publish_replaces_whole_or_keeps_the_old_bytes() {
        use super::{publish_private, publish_private_with};
        let dir = scratch("private");
        let path = dir.join("console.draft");
        publish_private(&path, b"first").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        publish_private(&path, b"second, longer").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second, longer");
        let refused = publish_private_with(&path, b"third", |_, _| {
            Err(std::io::Error::other("rename refused"))
        });
        assert!(refused.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"second, longer");
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "no temp is left behind: {left:?}");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let sealed = publish_private(&path, b"fourth");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(sealed.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"second, longer");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every public private publish syncs its staged file once, before the rename; a sync that
    /// fails leaves the old bytes and no temp.
    #[test]
    fn every_private_publish_syncs_the_staged_file_before_the_rename() {
        use super::{
            STAGED_SYNCS, publish_private, publish_private_in, publish_private_steps,
            publish_private_with,
        };
        let syncs = || STAGED_SYNCS.with(std::cell::Cell::get);
        let dir = scratch("staged-sync");
        let path = dir.join("record");
        let before = syncs();
        publish_private(&path, b"one").unwrap();
        assert_eq!(syncs(), before + 1);
        publish_private_in(&dir, "record", b"two").unwrap();
        assert_eq!(syncs(), before + 2);
        publish_private_with(&path, b"three", |from, to| {
            assert_eq!(syncs(), before + 3, "synced before the rename");
            std::fs::rename(from, to)
        })
        .unwrap();
        let refused = publish_private_steps(
            &path,
            b"four",
            |_| Err(std::io::Error::other("sync refused")),
            |_, _| panic!("no rename after a failed sync"),
        );
        assert_eq!(refused.unwrap_err().to_string(), "sync refused");
        assert_eq!(std::fs::read(&path).unwrap(), b"three");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The console draft round-trips whole, is never kept past what reads back,
    /// keeps the old bytes on a failed replacement, clears quietly, and names
    /// every node it will not read.
    #[test]
    fn a_console_draft_round_trips_and_names_every_refusal() {
        use super::{CONSOLE_DRAFT, CONSOLE_DRAFT_CAP, Oversized, SourceRead};
        let dir = scratch("draft");
        let (store, path) = (open(&dir), dir.join(CONSOLE_DRAFT));
        let kept = || Ok(SourceRead::Ready(b"@colead two\nlines".to_vec()));
        assert_eq!(store.console_draft(), Ok(SourceRead::Absent));
        store.publish_console_draft(b"@colead two\nlines").unwrap();
        assert_eq!(store.console_draft(), kept());
        let over = vec![b'x'; usize::try_from(CONSOLE_DRAFT_CAP).unwrap() + 1];
        assert!(store.publish_console_draft(&over).is_err());
        assert_eq!(store.console_draft(), kept());
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let sealed = store.publish_console_draft(b"new");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(sealed.is_err());
        assert_eq!(store.console_draft(), kept());
        store.publish_console_draft(&over[1..]).unwrap();
        store.clear_console_draft().unwrap();
        store.clear_console_draft().unwrap();
        assert_eq!(store.console_draft(), Ok(SourceRead::Absent));
        std::fs::write(&path, &over).unwrap();
        assert_eq!(store.console_draft(), Err(Oversized));
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), &path).unwrap();
        let link = Ok(SourceRead::Invalid("a symlink".to_owned()));
        assert_eq!(store.console_draft(), link);
        std::fs::remove_file(&path).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let socket_read = Ok(SourceRead::Invalid("a socket".to_owned()));
        assert_eq!(store.console_draft(), socket_read);
        drop(socket);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_counted_append_records_its_append_and_added_split_once() {
        let root = scratch("counted-split");
        let dir = root.join("sessions").join("alpha");
        assert!(std::fs::create_dir_all(&dir).is_ok(), "fixture session");
        assert!(
            std::fs::write(
                dir.join(META),
                "session_id=11111111-1111-4111-8111-111111111111\n"
            )
            .is_ok(),
            "fixture meta"
        );
        let _ = super::counted_split::take();
        let counted = open(&dir).append_event_counted("{\"action\":\"send\"}\n");
        assert!(counted.is_ok(), "the journal append itself succeeds");
        assert!(super::counted_split::take().is_some(), "both halves marked");
        assert!(super::counted_split::take().is_none(), "taken once");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn row(tag: &str) -> String {
        format!(
            "{{\"ts\":\"2026-11-21T07:00:00Z\",\"actor\":\"t\",\"action\":\"x\",\"ref\":\"{tag}\"}}\n"
        )
    }

    fn refs(dir: &Path) -> Vec<String> {
        let text = std::fs::read_to_string(dir.join(EVENTS)).unwrap_or_default();
        assert!(
            text.is_empty() || text.ends_with('\n'),
            "a torn tail: {text:?}"
        );
        text.lines()
            .map(|line| {
                let at = line.find("\"ref\":\"").expect("a whole row") + 7;
                let end = line[at..].find('"').expect("a closed ref") + at;
                line[at..end].to_owned()
            })
            .collect()
    }

    // The fleet journal's bound: a line appended below the bound is a plain
    // append; at the bound ONE replacement drops the oldest and adds the line,
    // so the published container is never longer than `keep`.
    #[test]
    fn a_bounded_append_never_publishes_more_than_its_bound() {
        let dir = scratch("bounded-bound");
        let store = open(&dir);
        for n in 0..12 {
            store
                .append_event_bounded(&row(&format!("r{n}")), 5)
                .unwrap();
            let seen = refs(&dir);
            assert!(seen.len() <= 5, "after r{n}: {seen:?}");
            assert_eq!(
                seen.last().map(String::as_str),
                Some(format!("r{n}").as_str())
            );
        }
        assert_eq!(refs(&dir), ["r7", "r8", "r9", "r10", "r11"]);
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".trim."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "a staged sibling stayed: {leftovers:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bounded_append_below_the_bound_only_appends() {
        let dir = scratch("bounded-below");
        let store = open(&dir);
        for n in 0..3 {
            store
                .append_event_bounded(&row(&format!("b{n}")), 5)
                .unwrap();
        }
        assert_eq!(refs(&dir), ["b0", "b1", "b2"]);
        // The record is stamped like any journal line.
        let text = std::fs::read_to_string(dir.join(EVENTS)).unwrap();
        assert!(
            text.lines()
                .all(|line| line.contains("\"schema_version\":1"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A line that is not UTF-8 is a line like any other: it takes one place of
    // the bound and ages out of the window, so it never blocks a later cut.
    #[test]
    fn a_bounded_append_cuts_through_a_line_that_is_not_text() {
        let dir = scratch("bounded-bytes");
        let mut start = vec![0xff_u8, 0xfe, b'\n'];
        start.extend_from_slice(row("a").as_bytes());
        start.extend_from_slice(row("b").as_bytes());
        std::fs::write(dir.join(EVENTS), start).unwrap();
        let store = open(&dir);
        store.append_event_bounded(&row("c"), 4).unwrap();
        let held = std::fs::read(dir.join(EVENTS)).unwrap();
        assert_eq!(
            held.split(|byte| *byte == b'\n').count(),
            5,
            "four lines, newline-ended"
        );
        assert!(held.starts_with(&[0xff, 0xfe, b'\n']), "{held:?}");
        store.append_event_bounded(&row("d"), 4).unwrap();
        // The bad line left the window; the container is whole text again.
        assert_eq!(refs(&dir), ["a", "b", "c", "d"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A torn tail (a prior write that stopped before its newline) is ended on
    // its own line: the new row never joins it, below the bound or at it.
    #[test]
    fn a_bounded_append_never_lets_a_torn_tail_swallow_the_new_row() {
        for keep in [10_usize, 2] {
            let dir = scratch(&format!("bounded-torn-{keep}"));
            let mut start = row("a").into_bytes();
            start.extend_from_slice(b"{\"ts\":\"2026-11-21T07:0");
            std::fs::write(dir.join(EVENTS), start).unwrap();
            open(&dir).append_event_bounded(&row("z"), keep).unwrap();
            let text = std::fs::read_to_string(dir.join(EVENTS)).unwrap();
            assert!(
                text.ends_with('\n') && text.lines().count() <= keep,
                "{text:?}"
            );
            let last = text.lines().last().unwrap();
            assert!(
                last.starts_with('{') && last.contains("\"ref\":\"z\"") && last.ends_with('}'),
                "{last:?}"
            );
            assert_eq!(text.matches("\"ref\":\"z\"").count(), 1);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    // The bound is never traded for the line: whatever keeps the container
    // from being replaced refuses the append and leaves the container as it was.
    #[test]
    fn a_bounded_append_refuses_instead_of_publishing_past_its_bound() {
        let dir = scratch("bounded-refuse");
        let store = open(&dir);
        for n in 0..3 {
            store
                .append_event_bounded(&row(&format!("k{n}")), 3)
                .unwrap();
        }
        // A replacement that cannot be staged: the exclusive name is taken by
        // a directory, a socket and a link. None is written through, waited on
        // or removed, and the container stays as it was.
        let staged = dir.join(format!("{EVENTS}.tmp.{}", std::process::id()));
        let outside = dir.join("outside");
        std::fs::create_dir(&staged).unwrap();
        assert!(store.append_event_bounded(&row("over"), 3).is_err());
        assert_eq!(refs(&dir), ["k0", "k1", "k2"]);
        std::fs::remove_dir(&staged).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(&staged).unwrap();
        assert!(store.append_event_bounded(&row("over"), 3).is_err());
        assert_eq!(refs(&dir), ["k0", "k1", "k2"]);
        assert!(
            source_presence(&staged) != SourcePresence::Absent,
            "not removed"
        );
        drop(socket);
        std::fs::remove_file(&staged).unwrap();
        std::os::unix::fs::symlink(&outside, &staged).unwrap();
        assert!(store.append_event_bounded(&row("over"), 3).is_err());
        assert_eq!(refs(&dir), ["k0", "k1", "k2"]);
        assert_eq!(
            source_presence(&outside),
            SourcePresence::Absent,
            "a link is not written through"
        );
        std::fs::remove_file(&staged).unwrap();
        store.append_event_bounded(&row("over"), 3).unwrap();
        assert_eq!(refs(&dir), ["k1", "k2", "over"]);
        assert_eq!(
            source_presence(&staged),
            SourcePresence::Absent,
            "a published cut leaves no staged file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The byte bound holds for the result as for the input: a container just
    // under the cap gets the oldest lines cut until the new line fits, so the
    // reader (which refuses a container over the cap) never loses the journal.
    #[test]
    fn a_bounded_append_never_publishes_a_container_over_the_byte_cap() {
        let dir = scratch("bounded-bytes");
        let store = open(&dir);
        let cap = usize::try_from(super::BOUNDED_CAP).unwrap();
        let wide = |tag: &str, len: usize| {
            let mut line = format!(r#"{{"ref":"{tag}","pad":""#);
            line.push_str(&"p".repeat(len));
            line.push_str("\"}\n");
            line
        };
        // Two lines of `pad + 21` bytes fill the cap but ten bytes.
        let first = wide("a", (cap - 52) / 2);
        let second = wide("b", (cap - 52) / 2);
        std::fs::write(dir.join(EVENTS), format!("{first}{second}")).unwrap();
        assert!(std::fs::metadata(dir.join(EVENTS)).unwrap().len() < super::BOUNDED_CAP);
        // Keep is generous: only the bytes cut.
        store.append_event_bounded(&row("c"), 400).unwrap();
        let size = std::fs::metadata(dir.join(EVENTS)).unwrap().len();
        assert!(size <= super::BOUNDED_CAP, "{size}");
        assert_eq!(refs(&dir), ["b", "c"]);
        // Blank lines are bytes of the file: padding the body to the cap gets
        // compacted by the append, never appended onto.
        std::fs::write(
            dir.join(EVENTS),
            format!("{}{}", row("a"), "\n".repeat(cap - row("a").len() - 10)),
        )
        .unwrap();
        store.append_event_bounded(&row("p"), 400).unwrap();
        let size = std::fs::metadata(dir.join(EVENTS)).unwrap().len();
        assert!(size < 4096, "{size}");
        assert_eq!(refs(&dir), ["a", "p"]);
        // A line that alone is over the cap is refused, and the journal stays.
        let giant = wide("g", cap);
        assert!(store.append_event_bounded(&giant, 400).is_err());
        assert_eq!(refs(&dir), ["a", "p"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A node that is not a regular file is observed before any open: a FIFO
    // would block the call, a link would redirect it. A directory and a socket
    // stand for every such leg (the FIFO itself is the black-box test).
    #[test]
    fn a_bounded_append_refuses_a_node_that_is_not_a_regular_file() {
        let dir = scratch("bounded-node");
        let store = open(&dir);
        std::fs::create_dir(dir.join(EVENTS)).unwrap();
        assert!(store.append_event_bounded(&row("x"), 3).is_err());
        assert!(dir.join(EVENTS).is_dir());
        std::fs::remove_dir(dir.join(EVENTS)).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(dir.join(EVENTS)).unwrap();
        assert!(store.append_event_bounded(&row("x"), 3).is_err());
        drop(socket);
        std::fs::remove_file(dir.join(EVENTS)).unwrap();
        let elsewhere = dir.join("elsewhere");
        std::fs::write(&elsewhere, row("keep")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join(EVENTS)).unwrap();
        assert!(store.append_event_bounded(&row("x"), 3).is_err());
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), row("keep"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A container over the cap is not one the bound wrote: refused, untouched.
    #[test]
    fn a_bounded_append_refuses_a_container_over_its_cap() {
        let dir = scratch("bounded-cap");
        let big = vec![b'x'; usize::try_from(super::BOUNDED_CAP).unwrap() + 1];
        std::fs::write(dir.join(EVENTS), &big).unwrap();
        assert!(open(&dir).append_event_bounded(&row("x"), 3).is_err());
        assert_eq!(
            std::fs::metadata(dir.join(EVENTS)).unwrap().len(),
            big.len() as u64
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A worker-birth family line is exempt from `retain_events` and from
    // nothing else: the bounded append gives it no place beyond the bound.
    #[test]
    fn a_bounded_append_gives_no_line_a_place_beyond_the_bound() {
        let dir = scratch("bounded-durable");
        let birth = "{\"ts\":\"2026-11-21T07:00:00Z\",\"actor\":\"t\",\"action\":\"worker-birth\",\"ref\":\"birth\"}\n";
        let store = open(&dir);
        store.append_event_bounded(birth, 2).unwrap();
        for n in 0..4 {
            store
                .append_event_bounded(&row(&format!("p{n}")), 2)
                .unwrap();
        }
        assert_eq!(refs(&dir), ["p2", "p3"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Many processes append to one fleet journal: threads each take their own
    // lock handle, so this is the same exclusion. Every reader sees a whole,
    // bounded container; no appender's rows are torn or reordered; the final
    // container is exactly the bound and holds each writer's newest rows.
    #[test]
    fn concurrent_bounded_appenders_lose_no_row_and_tear_none() {
        let dir = scratch("bounded-threads");
        let (writers, per, keep) = (4_usize, 40_usize, 50_usize);
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let mut reads = 0_u32;
                while !done.load(std::sync::atomic::Ordering::SeqCst) {
                    let text = std::fs::read_to_string(dir.join(EVENTS)).unwrap_or_default();
                    let held = text.lines().count();
                    assert!(held <= keep, "over the bound: {held}");
                    reads += 1;
                }
                reads
            });
            let handles: Vec<_> = (0..writers)
                .map(|writer| {
                    let dir = dir.clone();
                    scope.spawn(move || {
                        let store = open(&dir);
                        for n in 0..per {
                            store
                                .append_event_bounded(&row(&format!("w{writer}-{n:03}")), keep)
                                .expect("a bounded append");
                        }
                    })
                })
                .collect();
            for handle in handles {
                handle.join().unwrap();
            }
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(reader.join().unwrap() > 0, "the reader never read");
        });
        let seen = refs(&dir);
        assert_eq!(seen.len(), keep, "{seen:?}");
        let mut distinct = seen.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), keep, "a row repeated: {seen:?}");
        for writer in 0..writers {
            let mine: Vec<&String> = seen
                .iter()
                .filter(|tag| tag.starts_with(&format!("w{writer}-")))
                .collect();
            assert!(
                mine.windows(2).all(|pair| pair[0] < pair[1]),
                "reordered: {mine:?}"
            );
        }
        // The very last row of every writer is among the newest `keep` rows
        // only when it was not overtaken; the newest row overall is a last row.
        assert!(
            (0..writers).any(|writer| seen.contains(&format!("w{writer}-{:03}", per - 1))),
            "{seen:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The waiting copies are the records that hold a text: the empty one that a
    /// sent or cleared draft leaves is none, of a live window or of a gone one.
    #[test]
    fn an_empty_draft_record_is_no_waiting_copy() {
        let dir = scratch("draft-copies");
        let store = super::open(&dir);
        assert_eq!(store.draft_copies().unwrap(), Vec::<Vec<u8>>::new());
        std::fs::write(dir.join(super::CONSOLE_DRAFT), b"").unwrap();
        let live = "0199c0de-aaaa-4890-abcd-ef0123456789";
        let live = super::DraftRecord::open(&dir, live).unwrap();
        live.publish(b"").unwrap();
        assert_eq!(store.draft_copies().unwrap(), Vec::<Vec<u8>>::new());
        live.publish(b"typed").unwrap();
        assert_eq!(store.draft_copies().unwrap(), [b"typed".to_vec()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Two sessions `one` and `two` below one private parent directory.
    fn sibling_sessions(tag: &str) -> (PathBuf, [PathBuf; 2]) {
        let root = scratch(tag);
        let dirs = ["one", "two"].map(|name| {
            let dir = root.join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join(META), format!("session={name}\n")).unwrap();
            dir
        });
        (root, dirs)
    }

    /// The exclusive hold of an independent mover on the sessions directory.
    fn mover_enters(parent: &Path) -> std::fs::File {
        let mover = std::fs::File::options().read(true).open(parent).unwrap();
        let since = std::time::Instant::now();
        while mover.try_lock().is_err() {
            assert!(since.elapsed() < 2 * LOCK_WAIT, "the mover never enters");
            std::thread::sleep(Duration::from_millis(5));
        }
        mover
    }

    #[test]
    fn writers_of_two_sessions_hold_their_proofs_together_and_keep_a_mover_out() {
        use std::sync::mpsc::channel;
        let (root, [one, two]) = sibling_sessions("writers-together");
        let _scope = super::binding::begin(&one);
        let first = open(&one).hold_events().unwrap();
        let (tell, proved) = channel();
        let (release, released) = channel::<()>();
        let peer = std::thread::spawn(move || {
            let _scope = super::binding::begin(&two);
            let second = open(&two).hold_events();
            tell.send(second.is_ok()).unwrap();
            let _ = released.recv_timeout(4 * LOCK_WAIT);
            second.is_ok_and(|held| held.append_event("{}\n").is_ok())
        });
        assert_eq!(proved.recv_timeout(3 * LOCK_WAIT), Ok(true));
        let mover = std::fs::File::options().read(true).open(&root).unwrap();
        let kept_out = || matches!(mover.try_lock(), Err(std::fs::TryLockError::WouldBlock));
        assert!(kept_out(), "both writers hold their proof");
        drop(first);
        assert!(kept_out(), "the second writer still holds its proof");
        release.send(()).unwrap();
        assert!(peer.join().unwrap(), "the second writer finishes");
        drop(mover_enters(&root));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The wait for the mover is the publication's own: a caller that will not
    /// wait for the journal still waits here.
    #[test]
    fn a_pinned_writer_waits_out_a_held_name_movement_and_then_succeeds() {
        use std::sync::mpsc::{RecvTimeoutError, channel};
        type Effect = fn(&Path) -> bool;
        let effects: [Effect; 3] = [
            |dir| open(dir).append_event("{}\n").is_ok(),
            |dir| {
                (open(dir).hold_events_for(Duration::ZERO))
                    .is_ok_and(|held| held.append_event("{}\n").is_ok())
            },
            |dir| crate::meta::rewrite(dir, "goal", Some("kept")).is_ok(),
        ];
        let written = |dir: &Path| [META, EVENTS].map(|name| std::fs::read(dir.join(name)).ok());
        for (case, effect) in effects.into_iter().enumerate() {
            let (root, [dir, _]) = sibling_sessions("writer-waits");
            let before = written(&dir);
            let (tell, progress) = channel();
            let (go, begun) = channel::<()>();
            let session = dir.clone();
            let writer = std::thread::spawn(move || {
                let _scope = super::binding::begin(&session);
                tell.send(true).unwrap();
                begun.recv().unwrap();
                tell.send(true).unwrap();
                tell.send(effect(&session)).unwrap();
            });
            assert_eq!(progress.recv_timeout(2 * LOCK_WAIT), Ok(true), "pinned");
            let mover = mover_enters(&root);
            go.send(()).unwrap();
            assert_eq!(progress.recv_timeout(2 * LOCK_WAIT), Ok(true), "begun");
            let early = progress.recv_timeout(Duration::from_millis(300));
            assert_eq!(early, Err(RecvTimeoutError::Timeout), "{case} waits");
            assert_eq!(written(&dir), before, "{case} wrote nothing yet");
            drop(mover);
            assert_eq!(progress.recv_timeout(2 * LOCK_WAIT), Ok(true), "{case}");
            assert_ne!(written(&dir), before, "{case} landed");
            writer.join().unwrap();
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    /// `claim_next`'s custody: what an own record, an orphan and the legacy
    /// record allow it to claim, and that a consumed claim stays spent.
    mod claim_custody {
        use std::os::unix::fs::PermissionsExt;

        use super::super::{
            CONSOLE_DRAFT, CONSOLE_DRAFT_CAP, Consumed, DraftRecord, SourceRead, remove_if_present,
        };
        use super::scratch;

        const FIRST: &str = "00000000-0064-7000-8000-000000000001";
        const SECOND: &str = "00000000-0064-7001-8000-000000000001";
        const WRITER: &str = "00000000-0065-7000-8000-000000000001";

        fn orphan(dir: &std::path::Path, id: &str, bytes: &[u8]) {
            DraftRecord::open(dir, id).unwrap().publish(bytes).unwrap();
        }

        fn oversized() -> Vec<u8> {
            vec![b'x'; usize::try_from(CONSOLE_DRAFT_CAP).unwrap() + 1]
        }

        /// A consumed claim stays spent: the same bytes published again are
        /// not the claim's, so the old claim is stale and the bytes stay.
        #[test]
        fn a_consumed_claim_stays_spent_when_the_same_bytes_return() {
            let dir = scratch("claim-spent");
            orphan(&dir, FIRST, b"@lead words");
            let writer = DraftRecord::open(&dir, WRITER).unwrap();
            let claim = writer.claim_next().unwrap().unwrap();
            assert_eq!(writer.consume(&claim).unwrap(), Consumed::Done);
            writer.publish(b"@lead words").unwrap();
            assert_eq!(writer.consume(&claim).unwrap(), Consumed::Stale);
            assert!(
                matches!(writer.recover(), (Ok(SourceRead::Ready(bytes)), false) if bytes == b"@lead words"),
                "the published bytes stay"
            );
            writer.retire().unwrap();
            std::fs::remove_dir_all(dir).unwrap();
        }

        /// An empty own record offers nothing, so it does not block a claim;
        /// an empty orphan is never claimed.
        #[test]
        fn only_bytes_block_a_claim_and_only_bytes_are_claimed() {
            let dir = scratch("claim-empty");
            orphan(&dir, FIRST, b"");
            let writer = DraftRecord::open(&dir, WRITER).unwrap();
            assert!(writer.claim_next().unwrap().is_none(), "an empty orphan");
            orphan(&dir, SECOND, b"@lead orphan");
            writer.publish(b"").unwrap();
            let claim = writer.claim_next().unwrap().unwrap();
            assert_eq!(claim.bytes, b"@lead orphan");
            writer.retire().unwrap();
            std::fs::remove_dir_all(dir).unwrap();
        }

        /// An instance's record that is no regular file, or over the cap, is
        /// skipped for the next orphan; the legacy record's refuses the claim.
        #[test]
        fn a_bad_instance_record_is_skipped_but_a_bad_legacy_record_refuses() {
            let dir = scratch("claim-bad-instance");
            std::fs::create_dir(dir.join(format!("{CONSOLE_DRAFT}.{FIRST}"))).unwrap();
            orphan(&dir, SECOND, b"@lead after a directory");
            let writer = DraftRecord::open(&dir, WRITER).unwrap();
            let claim = writer.claim_next().unwrap().unwrap();
            assert_eq!(claim.bytes, b"@lead after a directory");
            assert_eq!(writer.consume(&claim).unwrap(), Consumed::Done);
            std::fs::remove_dir(dir.join(format!("{CONSOLE_DRAFT}.{FIRST}"))).unwrap();
            std::fs::write(dir.join(format!("{CONSOLE_DRAFT}.{FIRST}")), oversized()).unwrap();
            orphan(&dir, SECOND, b"@lead after an oversized one");
            let claim = writer.claim_next().unwrap().unwrap();
            assert_eq!(claim.bytes, b"@lead after an oversized one");
            assert_eq!(writer.consume(&claim).unwrap(), Consumed::Done);
            std::fs::create_dir(dir.join(CONSOLE_DRAFT)).unwrap();
            orphan(&dir, SECOND, b"@lead behind a legacy directory");
            assert!(writer.claim_next().is_err(), "a legacy directory");
            std::fs::remove_dir(dir.join(CONSOLE_DRAFT)).unwrap();
            std::fs::write(dir.join(CONSOLE_DRAFT), oversized()).unwrap();
            assert!(writer.claim_next().is_err(), "an oversized legacy record");
            writer.retire().unwrap();
            std::fs::remove_dir_all(dir).unwrap();
        }

        /// A rename that fails for any reason but a vanished source is an
        /// error, never an empty answer.
        #[test]
        fn a_failed_rename_of_the_legacy_record_is_an_error() {
            let dir = scratch("claim-rename");
            let writer = DraftRecord::open(&dir, WRITER).unwrap();
            writer.clear().unwrap();
            std::fs::write(dir.join(CONSOLE_DRAFT), b"@lead legacy").unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
            // A user who may still write here (root) cannot see the refusal.
            let writable = std::fs::write(dir.join("probe"), b"").is_ok();
            let claimed = writer.claim_next();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            if !writable {
                assert!(claimed.is_err(), "{claimed:?}");
            }
            writer.retire().unwrap();
            std::fs::remove_dir_all(dir).unwrap();
        }

        /// Removing an absent path is no failure; any other failure is one.
        #[test]
        fn removing_is_quiet_only_about_an_absent_path() {
            let dir = scratch("remove-if-present");
            assert!(remove_if_present(&dir.join("absent")).is_ok());
            std::fs::create_dir(dir.join("node")).unwrap();
            assert!(remove_if_present(&dir.join("node")).is_err());
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
