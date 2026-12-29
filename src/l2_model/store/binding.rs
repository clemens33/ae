//! The lifetime of a send is longer than the lifetime of a session name.
//! A witness spans the command. Only the last proof and one local effect
//! share exclusion with the lifecycle transition that can invalidate it.

use super::{File, Path, PathBuf, io};
use std::cell::RefCell;
use std::os::unix::fs::MetadataExt as _;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn changed() -> io::Error {
    io::Error::other("the original session is no longer provable")
}

// A sibling survives removal. Never unlink it: even a waiter has to rendezvous
// with the next holder on the very same file.
fn key(dir: &Path) -> io::Result<PathBuf> {
    let mut name = std::ffi::OsString::from(".publish.");
    name.push(dir.file_name().ok_or_else(changed)?);
    Ok(super::lock_path(&dir.with_file_name(name)))
}

pub(crate) fn exclude(dir: &Path) -> io::Result<File> {
    super::lock(&key(dir)?, super::LOCK_WAIT)
}

pub(crate) fn movement(from: &Path, to: &Path) -> io::Result<(File, File)> {
    let [mut left, mut right] = [key(from)?, key(to)?];
    if left > right {
        std::mem::swap(&mut left, &mut right);
    }
    let started = Instant::now();
    loop {
        let first = super::lock(&left, super::LOCK_WAIT.saturating_sub(started.elapsed()))?;
        // Case-folding filesystems can give both spellings the same key.
        if super::names_file(&right, &first).unwrap_or(false) {
            return Err(changed());
        }
        match super::lock(&right, Duration::ZERO) {
            Ok(second) => return Ok((first, second)),
            Err(why)
                if why.kind() == io::ErrorKind::WouldBlock
                    && started.elapsed() < super::LOCK_WAIT =>
            {
                drop(first);
                std::thread::sleep(super::LOCK_POLL);
            }
            Err(why) => return Err(why),
        }
    }
}

// A live helper alias names exactly one sibling. The whole target must be
// spelled that way: neither a chain nor an intermediate component is followed.
fn concrete(dir: &Path) -> io::Result<PathBuf> {
    // A trailing slash would dereference the last component even at lstat.
    let root = dir.parent().ok_or_else(changed)?;
    let dir = root.join(dir.file_name().ok_or_else(changed)?);
    if !super::node_meta(&dir)?.is_symlink() {
        return Ok(dir);
    }
    let link = std::fs::read_link(&dir)?;
    let path = if link.is_absolute() {
        link
    } else {
        root.join(link)
    };
    if path.parent() != Some(root) || path == dir {
        return Err(changed());
    }
    Ok(root.join(path.file_name().ok_or_else(changed)?))
}

pub(crate) fn settled(dir: &Path) -> io::Result<(PathBuf, File)> {
    let path = concrete(dir)?;
    let held = exclude(&path)?;
    if path
        .file_name()
        .is_none_or(|name| name.as_encoded_bytes().starts_with(b".ending."))
        || concrete(dir)? != path
        || !super::node_meta(&path)?.is_dir()
    {
        return Err(changed());
    }
    Ok((path, held))
}

fn recorded(path: &Path) -> io::Result<String> {
    match super::read_source(&path.join(super::META)) {
        super::SourceRead::Absent => Ok(String::new()),
        super::SourceRead::Ready(bytes) => {
            let id = crate::meta::session_id_of(&bytes);
            if id.is_empty()
                && bytes
                    .split(|byte| *byte == b'\n')
                    .any(|line| line.starts_with(b"session_id="))
            {
                return Err(changed());
            }
            Ok(id)
        }
        super::SourceRead::Invalid(why) | super::SourceRead::Unreadable(why) => {
            Err(io::Error::other(why))
        }
    }
}

/// Keep the directory open against inode reuse, including while a child starts.
struct Origin {
    directory: File,
    id: String,
}

impl Origin {
    fn capture(dir: &Path) -> io::Result<Self> {
        let (path, _held) = settled(dir)?;
        if path
            .file_name()
            .is_none_or(|name| name.as_encoded_bytes().starts_with(b".claim."))
        {
            return Err(changed());
        }
        let directory =
            super::open_held(&path, super::HOLD_FLAGS.ok_or(io::ErrorKind::Unsupported)?)?;
        let origin = Self {
            directory,
            id: recorded(&path)?,
        };
        origin.prove(&path)?;
        Ok(origin)
    }

    fn prove(&self, path: &Path) -> io::Result<()> {
        let saved = self.directory.metadata()?;
        let now = super::node_meta(path)?;
        if now.is_dir()
            && now.dev() == saved.dev()
            && now.ino() == saved.ino()
            && self.id == recorded(path)?
        {
            Ok(())
        } else {
            Err(changed())
        }
    }

    fn stamp(&self) -> io::Result<String> {
        let node = self.directory.metadata()?;
        Ok(format!("1:{}:{}:{}", node.dev(), node.ino(), self.id))
    }

    fn current(&self, dir: &Path) -> io::Result<(PathBuf, File)> {
        let (path, held) = settled(dir)?;
        self.prove(&path)?;
        Ok((path, held))
    }
}

// One synchronous helper invocation has several independently entered
// layers (shell, seat audit, service, delivery callbacks). Keep the first
// observation of each participant, including a failure, until the outer
// command returns. No lock is kept by this scope.
type Participant = (PathBuf, Option<Rc<Origin>>);
thread_local! {
    static ROUTE: RefCell<Vec<Participant>> = const { RefCell::new(Vec::new()) };
}

#[must_use]
pub(crate) struct Scope(usize, std::marker::PhantomData<Rc<()>>);

impl Drop for Scope {
    fn drop(&mut self) {
        ROUTE.with_borrow_mut(|route| route.truncate(self.0));
    }
}

pub(crate) fn begin(dir: &Path) -> Scope {
    let mark = ROUTE.with_borrow(Vec::len);
    remember(dir);
    Scope(mark, std::marker::PhantomData)
}

pub(crate) fn include(dir: &Path) {
    if ROUTE.with_borrow(|route| !route.is_empty()) {
        remember(dir);
    }
}

/// After a live rename the local side of a cross-session row can use
/// the session name from meta. It must inherit the helper's first pin.
pub(crate) fn include_local(dir: &Path, named: &Path) {
    ROUTE.with_borrow_mut(|route| {
        if route.iter().any(|(path, _)| path == named) {
            return;
        }
        if let Some((_, pin)) = route.iter().find(|(path, _)| path == dir)
            && concrete(dir).is_ok_and(|real| real == named)
        {
            let pin = pin.clone();
            route.push((named.to_owned(), pin));
        }
    });
}

fn remember(dir: &Path) {
    ROUTE.with_borrow_mut(|route| {
        if !route.iter().any(|(path, _)| path == dir) {
            route.push((dir.to_owned(), Origin::capture(dir).ok().map(Rc::new)));
        }
    });
}

pub(crate) fn check() -> io::Result<()> {
    ROUTE.with_borrow(|route| {
        for (dir, witness) in route {
            drop(witness.as_ref().ok_or_else(changed)?.current(dir)?);
        }
        Ok(())
    })
}

/// Read only the original session at an input boundary.
pub(crate) fn matches_origin(dir: &Path) -> bool {
    bound(dir).is_ok_and(|origin| origin.is_none_or(|pin| pin.current(dir).is_ok()))
}

pub(crate) use crate::transport::ORIGIN_MEMBER as MEMBER;

type Holder = (Rc<Origin>, Option<String>);

// The daemon and detached producers also perform independent work. Keep
// their open witness separate from the bounded synchronous send route.
thread_local! {
    static PRODUCER: RefCell<Option<Holder>> = const { RefCell::new(None) };
}

#[must_use]
pub(crate) struct Producer(Option<Holder>);

impl Drop for Producer {
    fn drop(&mut self) {
        PRODUCER.with_borrow_mut(|producer| *producer = self.0.take());
    }
}

fn start(pid: u32) -> Option<String> {
    let (true, printed) = crate::transport::run_ps_observed(&crate::procs::PsArgv::lstart_of(pid))?
    else {
        return None;
    };
    crate::procs::start_identity(&printed)
}

pub(crate) fn producer(dir: &Path, inherited: Option<&std::ffi::OsStr>) -> io::Result<Producer> {
    // Open FIRST. Once the original holder is proved alive these two holds
    // overlapped, and this process can take responsibility for the next hop.
    let origin = Origin::capture(dir)?;
    if let Some(raw) = inherited {
        let stamp = raw.to_str().ok_or_else(changed)?;
        let (pid, rest) = stamp.split_once('/').ok_or_else(changed)?;
        let (identity, proof) = rest.split_once('/').ok_or_else(changed)?;
        let digits = pid;
        let pid = pid.parse::<u32>().map_err(|_| changed())?;
        if digits != pid.to_string() {
            return Err(changed());
        }
        if pid == 0 || proof != origin.stamp()? || start(pid).as_deref() != Some(identity) {
            return Err(changed());
        }
        drop(origin.current(dir)?);
    }
    Ok(install(
        origin,
        inherited.and_then(|raw| raw.to_str()).map(str::to_owned),
    ))
}

fn install(origin: Origin, inherited: Option<String>) -> Producer {
    Producer(PRODUCER.with_borrow_mut(|slot| slot.replace((Rc::new(origin), inherited))))
}

/// Only a directly triggered automatic move can transfer its directory on
/// stdin. Open our own witness while that file description still pins the
/// inode. Both the descriptor and the current name must match the stamp.
pub(crate) fn auto_leg(dir: &Path, inherited: Option<&std::ffi::OsStr>) -> io::Result<Producer> {
    use std::os::fd::AsFd as _;

    let Some(proof) = inherited
        .and_then(|raw| raw.to_str())
        .and_then(|s| s.strip_prefix("stdin/"))
    else {
        return producer(dir, inherited);
    };
    let inherited_dir = File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    let held = inherited_dir.metadata()?;
    let origin = Origin::capture(dir)?;
    let local = origin.directory.metadata()?;
    if !held.is_dir()
        || held.dev() != local.dev()
        || held.ino() != local.ino()
        || proof != origin.stamp()?
    {
        return Err(changed());
    }
    drop(origin.current(dir)?);
    Ok(install(origin, None))
}

/// Always override inherited state. An empty value is a positive refusal.
pub(crate) fn outgoing() -> String {
    PRODUCER.with_borrow(|slot| {
        let pid = std::process::id();
        slot.as_ref()
            .and_then(|(pin, _)| Some(format!("{pid}/{}/{}", start(pid)?, pin.stamp().ok()?)))
            .unwrap_or_default()
    })
}

/// The trigger can exit before its detached leg starts. Keep the
/// daemon's still-live witness for that hop, not the trigger's PID.
pub(crate) fn forward(dir: &Path) -> Option<String> {
    let (origin, inherited) = PRODUCER.with_borrow(Clone::clone)?;
    let stamp = inherited?;
    let (pid, rest) = stamp.split_once('/')?;
    let (identity, _) = rest.split_once('/')?;
    if start(pid.parse().ok()?).as_deref() != Some(identity) {
        return None;
    }
    drop(origin.current(dir).ok()?);
    Some(stamp)
}

/// A direct legacy auto attempt has no longer-lived daemon. Pass its open
/// directory through exec, so even a delayed child overlaps that hold.
pub(crate) fn forward_auto(dir: &Path) -> Option<(String, Option<File>)> {
    let (origin, inherited) = PRODUCER.with_borrow(Clone::clone)?;
    if inherited.is_some() {
        return Some((forward(dir)?, None));
    }
    let directory = origin.directory.try_clone().ok()?;
    let stamp = format!("stdin/{}", origin.stamp().ok()?);
    drop(origin.current(dir).ok()?);
    Some((stamp, Some(directory)))
}

pub(crate) fn received() -> bool {
    PRODUCER.with_borrow(|slot| slot.as_ref().is_some_and(|(_, stamp)| stamp.is_some()))
}

pub(crate) fn command(dir: &Path) -> Scope {
    let Some(origin) = PRODUCER.with_borrow(|slot| slot.as_ref().map(|(pin, _)| Rc::clone(pin)))
    else {
        return begin(dir);
    };
    ROUTE.with_borrow_mut(|route| {
        let mark = route.len();
        route.push((dir.to_owned(), Some(origin)));
        Scope(mark, std::marker::PhantomData)
    })
}

fn bound(dir: &Path) -> io::Result<Option<Rc<Origin>>> {
    ROUTE.with_borrow(|route| {
        if route.is_empty() {
            return Ok(None);
        }
        route
            .iter()
            .find(|(path, _)| path == dir)
            .and_then(|(_, origin)| origin.clone())
            .map(Some)
            .ok_or_else(changed)
    })
}

/// Guard one file effect, including its temp and failure cleanup.
pub(crate) fn publish<T>(
    dir: &Path,
    effect: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    check().map_err(|why| why.to_string())?;
    let held = bound(dir)
        .and_then(|origin| origin.map(|pin| pin.current(dir)).transpose())
        .map_err(|why| why.to_string())?;
    effect(held.as_ref().map_or(dir, |(path, _)| path.as_path()))
}

/// A mover can already hold the journal. Make the lock file under
/// publication, release publication, then take the journal before the
/// final proof. Neither hold crosses a ledger boundary or a retry sleep.
pub(super) fn journal(
    path: &Path,
    wait: Duration,
) -> Result<(File, Option<File>, PathBuf), super::Error> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let error = |why| super::Error::Append(path.display().to_string(), why);
    let Some(origin) = (path.file_name().is_some_and(|name| name == super::EVENTS))
        .then(|| bound(dir))
        .transpose()
        .map_err(error)?
        .flatten()
    else {
        return super::lock(&super::lock_path(path), wait)
            .map(|file| (file, None, path.to_owned()))
            .map_err(|why| super::Error::Lock(super::lock_path(path).display().to_string(), why));
    };
    let start = Instant::now();
    loop {
        let file = {
            let (real, _fence) = origin.current(dir).map_err(error)?;
            let lock = super::lock_path(&super::open(&real).events_path());
            super::lock_file(&lock)
                .map_err(|why| super::Error::Lock(lock.display().to_string(), why))?
        };
        match file.try_lock() {
            Ok(()) => {
                let (real, fence) = origin.current(dir).map_err(error)?;
                let dest = super::open(&real).events_path();
                if !super::names_file(&super::lock_path(&dest), &file).map_err(error)? {
                    return Err(error(changed()));
                }
                return Ok((file, Some(fence), dest));
            }
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < wait => {
                drop(file);
                std::thread::sleep(super::LOCK_POLL);
            }
            Err(why) => {
                return Err(super::Error::Lock(
                    super::lock_path(path).display().to_string(),
                    why.into(),
                ));
            }
        }
    }
}
