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

fn busy() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "session publication is busy")
}

fn retry<T>(wait: Duration, mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let start = Instant::now();
    loop {
        match attempt() {
            Err(why) if why.kind() == io::ErrorKind::WouldBlock => {
                let left = wait.saturating_sub(start.elapsed());
                if left.is_zero() {
                    return Err(busy());
                }
                std::thread::sleep(left.min(super::LOCK_POLL));
            }
            result => return result,
        }
    }
}

fn directory(path: &Path, file: File, exclusive: bool) -> io::Result<File> {
    if exclusive {
        file.try_lock()?;
    } else {
        file.try_lock_shared()?;
    }
    let held = file.metadata()?;
    let named = super::node_meta(path)?;
    if !named.is_dir() || (held.dev(), held.ino()) != (named.dev(), named.ino()) {
        return Err(changed());
    }
    Ok(file)
}

// A bare name gives "." and /tmp/name gives /tmp/., so a linked parent
// stays intermediate even with no-follow. Never create a key for a gap.
fn parent(dir: &Path, exclusive: bool) -> io::Result<File> {
    dir.file_name().ok_or_else(changed)?;
    let path = dir.parent().ok_or_else(changed)?.join(".");
    let file = super::open_held(&path, super::HOLD_FLAGS.unwrap_or_default())?;
    directory(&path, file, exclusive)
}

pub(crate) fn exclude(dir: &Path) -> io::Result<File> {
    retry(super::LOCK_WAIT, || parent(dir, true))
}

pub(crate) fn movement(from: &Path, to: &Path) -> io::Result<File> {
    if from.parent() != to.parent() || to.file_name().is_none() || from == to {
        return Err(changed());
    }
    let held = exclude(from)?;
    // A case-folded destination can already name the source.
    if let (Ok(left), Ok(right)) = (super::node_meta(from), super::node_meta(to))
        && (left.dev(), left.ino()) == (right.dev(), right.ino())
    {
        return Err(changed());
    }
    Ok(held)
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

// Each attempt opens independent descriptions, never the long-lived
// witness. A busy child releases the shared parent before any retry.
pub(crate) struct Publication {
    _child: Option<File>,
    _parent: File,
}

fn reserved(path: &Path, prefix: &[u8]) -> bool {
    path.file_name().is_none_or(|name| {
        let bytes = name.as_encoded_bytes();
        bytes
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    })
}

fn settled(dir: &Path, replacement: Option<&[u8]>) -> io::Result<(PathBuf, Publication)> {
    retry(super::LOCK_WAIT, || {
        let root = parent(dir, false)?;
        let path = concrete(dir)?;
        if reserved(&path, b".ending.") || !super::node_meta(&path)?.is_dir() {
            return Err(changed());
        }
        let child = match super::open_held(&path, super::HOLD_FLAGS.unwrap_or_default()) {
            Ok(file) => Some(directory(&path, file, replacement.is_some())?),
            Err(why) if why.raw_os_error() == Some(13) => {
                preserve_identity(&path, replacement.ok_or(why)?)?;
                None
            }
            Err(why) => return Err(why),
        };
        if concrete(dir)? != path {
            return Err(changed());
        }
        let held = Publication {
            _child: child,
            _parent: root,
        };
        Ok((path, held))
    })
}

// A record swap can change the ID without moving the directory. A watch
// must prove its admission under an exclusive child from the outset.
pub(crate) fn replacement(dir: &Path, bytes: &[u8]) -> io::Result<(PathBuf, Publication)> {
    let (path, held) = settled(dir, Some(bytes))?;
    if watching() {
        bound(dir)?.ok_or_else(changed)?.prove(&path)?;
    }
    Ok((path, held))
}

// A write/search-only directory denies the child open (EACCES on both
// hosts). Only an unbound meta writer holding meta.lock can proceed.
// The shared parent fixes the directory and meta.lock serializes the two
// records. Both must prove the same UUID or both prove legacy absence.
fn preserve_identity(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if watching()
        || ROUTE.with_borrow(|route| !route.is_empty())
        || PRODUCER.with_borrow(Option::is_some)
    {
        return Err(changed());
    }
    let (id, _) = read_record(path)?.ok_or_else(changed)?;
    (id == record_id(bytes)?).then_some(()).ok_or_else(changed)
}

fn record_id(bytes: &[u8]) -> io::Result<String> {
    let id = crate::meta::session_id_of(bytes);
    if id.is_empty()
        && bytes
            .split(|byte| *byte == b'\n')
            .any(|line| line.starts_with(b"session_id="))
    {
        return Err(changed());
    }
    Ok(id)
}

fn recorded(path: &Path) -> io::Result<String> {
    Ok(read_record(path)?.map_or_else(String::new, |(id, _)| id))
}

fn read_record(path: &Path) -> io::Result<Option<(String, Vec<u8>)>> {
    match super::read_source(&path.join(super::META)) {
        super::SourceRead::Absent => Ok(None),
        super::SourceRead::Ready(bytes) => Ok(Some((record_id(&bytes)?, bytes))),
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
        let (path, _held) = settled(dir, None)?;
        if reserved(&path, b".claim.") {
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

    fn owns_directory(&self, path: &Path) -> io::Result<bool> {
        let saved = self.directory.metadata()?;
        let now = super::node_meta(path)?;
        Ok(now.is_dir() && now.dev() == saved.dev() && now.ino() == saved.ino())
    }

    fn prove(&self, path: &Path) -> io::Result<()> {
        if self.owns_directory(path)? && self.id == recorded(path)? {
            Ok(())
        } else {
            Err(changed())
        }
    }

    fn stamp(&self) -> io::Result<String> {
        let node = self.directory.metadata()?;
        Ok(format!("1:{}:{}:{}", node.dev(), node.ino(), self.id))
    }

    fn current(&self, dir: &Path) -> io::Result<(PathBuf, Publication)> {
        let (path, held) = settled(dir, None)?;
        self.prove(&path)?;
        Ok((path, held))
    }
}

// One synchronous helper invocation has several independently entered
// layers (shell, seat audit, service, delivery callbacks). Keep the first
// observation of each participant, including a failure, until the outer
// command returns. No lock is kept by this scope.
type Pin = Result<Rc<Origin>, io::ErrorKind>;
type Participant = (PathBuf, Pin);

fn capture_pin(dir: &Path) -> Pin {
    Origin::capture(dir).map(Rc::new).map_err(|why| why.kind())
}

fn admitted(pin: &Pin) -> io::Result<Rc<Origin>> {
    pin.clone().map_err(|kind| match kind {
        io::ErrorKind::WouldBlock => busy(),
        _ => changed(),
    })
}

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
            route.push((
                dir.to_owned(),
                watched(dir).map_or_else(|| capture_pin(dir), |(_, pin)| pin),
            ));
        }
    });
}

pub(crate) fn check() -> io::Result<()> {
    WATCH.with_borrow(|slot| {
        if let Some((dir, pin)) = slot {
            drop(admitted(pin)?.current(dir)?);
        }
        Ok::<_, io::Error>(())
    })?;
    ROUTE.with_borrow(|route| {
        for (dir, witness) in route {
            drop(admitted(witness)?.current(dir)?);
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
    let pid = std::process::id();
    let stamp = |pin: &Rc<Origin>| Some(format!("{pid}/{}/{}", start(pid)?, pin.stamp().ok()?));
    WATCH
        .with_borrow(|slot| match slot {
            Some((_, pin)) => pin.as_ref().ok().and_then(stamp),
            None => {
                PRODUCER.with_borrow(|producer| producer.as_ref().and_then(|(pin, _)| stamp(pin)))
            }
        })
        .unwrap_or_default()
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

pub(crate) fn command(dir: &Path) -> io::Result<Scope> {
    let Some(origin) = PRODUCER.with_borrow(|slot| slot.as_ref().map(|(pin, _)| Rc::clone(pin)))
    else {
        let scope = begin(dir);
        if let Err(why) = bound(dir)
            && why.kind() == io::ErrorKind::WouldBlock
        {
            return Err(why);
        }
        return Ok(scope);
    };
    Ok(ROUTE.with_borrow_mut(|route| {
        let mark = route.len();
        route.push((dir.to_owned(), Ok(origin)));
        Scope(mark, std::marker::PhantomData)
    }))
}

// Keep the daemon admission outside the send route. A peer can leave
// that route without releasing or replacing the daemon's first observation.
thread_local! {
    static WATCH: RefCell<Option<Participant>> = const { RefCell::new(None) };
}

#[must_use]
pub(crate) struct Watch(Option<Participant>);

impl Drop for Watch {
    fn drop(&mut self) {
        WATCH.with_borrow_mut(|slot| *slot = self.0.take());
    }
}

pub(crate) fn watch(dir: &Path) -> Watch {
    let pin = WATCH.with_borrow(|slot| match slot {
        Some((home, original)) if home == dir => original.clone(),
        Some(_) => Err(io::ErrorKind::Other),
        None => PRODUCER.with_borrow(|producer| match producer {
            Some((origin, _)) => Ok(origin.clone()),
            None => capture_pin(dir),
        }),
    });
    Watch(WATCH.with_borrow_mut(|slot| slot.replace((dir.to_owned(), pin))))
}

/// Only the watchdog adds this leg. Detached completion notices retain
/// their independent route and their original wait budget.
pub(crate) fn peer(dir: &Path) -> Option<Scope> {
    watching().then(|| begin(dir))
}

/// An owner that is now the same directory through a live alias
/// cannot be a second journal under the first one.
pub(crate) fn same_watch_origin(dir: &Path) -> bool {
    WATCH.with_borrow(|slot| {
        slot.as_ref()
            .and_then(|(_, pin)| pin.as_ref().ok())
            .is_some_and(|origin| origin.current(dir).is_ok())
    })
}

pub(crate) fn watching() -> bool {
    WATCH.with_borrow(Option::is_some)
}

// An unsuccessful admission is itself a remembered observation.
fn watched(dir: &Path) -> Option<Participant> {
    WATCH.with_borrow(|slot| slot.as_ref().filter(|(home, _)| home == dir).cloned())
}

/// A successor cannot authorize cleanup by the old session name.
pub(crate) enum WatchRecord {
    Departed,
    Missing,
    Ready(Vec<u8>),
}

/// Use one settled observation for both identity and the cycle input.
/// Only an absent meta in the original legacy directory permits the
/// ordinary stop cleanup. Uncertain reads retain the same admission.
pub(crate) fn watch_record(dir: &Path) -> io::Result<WatchRecord> {
    let (_, witness) = watched(dir).ok_or_else(changed)?;
    let pin = admitted(&witness)?;
    let (path, _held) = match settled(dir, None) {
        Err(why) if why.kind() == io::ErrorKind::NotFound => {
            // Recheck the original spelling under its own exclusion.
            // If an alias has appeared, resolve it afresh next cycle.
            let _guard = retry(Duration::ZERO, || parent(dir, false))?;
            if super::node_meta(dir).is_err_and(|cause| cause.kind() == io::ErrorKind::NotFound) {
                return Ok(WatchRecord::Departed);
            }
            return Err(why);
        }
        result => result?,
    };
    match pin.owns_directory(&path) {
        Ok(false) => return Ok(WatchRecord::Departed),
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(WatchRecord::Departed),
        Err(why) => return Err(why),
        Ok(true) => {}
    }
    match read_record(&path)? {
        None if pin.id.is_empty() => Ok(WatchRecord::Missing),
        Some((id, bytes)) if id == pin.id => Ok(WatchRecord::Ready(bytes)),
        Some((id, _)) if id.is_empty() => Err(changed()),
        _ => Ok(WatchRecord::Departed),
    }
}

pub(crate) fn local(dir: &Path) -> io::Result<(PathBuf, Option<Publication>)> {
    if !watching() {
        return Ok((dir.to_owned(), None));
    }
    let (real, held) = bound(dir)?.ok_or_else(changed)?.current(dir)?;
    Ok((real, Some(held)))
}

fn bound(dir: &Path) -> io::Result<Option<Rc<Origin>>> {
    if let Some((_, pin)) = watched(dir) {
        return admitted(&pin).map(Some);
    }
    ROUTE.with_borrow(|route| {
        if route.is_empty() && !watching() {
            return Ok(None);
        }
        route
            .iter()
            .find(|(path, _)| path == dir)
            .ok_or_else(changed)
            .and_then(|(_, origin)| admitted(origin).map(Some))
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
) -> Result<(File, Option<Publication>, PathBuf), super::Error> {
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
    if watching() && watched(dir).is_none() {
        check().map_err(error)?;
    }
    acquire(&origin, &super::lock_path(path), wait)
        .map(|(lock, fence, real)| (lock, Some(fence), super::open(&real).events_path()))
        .map_err(|why| super::Error::Lock(super::lock_path(path).display().to_string(), why))
}

/// Exclude movement for the complete state transaction. Resource locks
/// precede publication, so a publisher never queues behind a resource.
pub(crate) struct LocalLock {
    pub(crate) dir: PathBuf,
    held: File,
    _publication: Option<Publication>,
}

pub(crate) fn locked(path: &Path, wait: Duration) -> io::Result<LocalLock> {
    let dir = path.parent().ok_or_else(changed)?;
    if !watching() {
        return Ok(LocalLock {
            dir: dir.to_owned(),
            held: super::lock(path, wait)?,
            _publication: None,
        });
    }
    let pin = bound(dir)?.ok_or_else(changed)?;
    let (held, publication, dir) = acquire(&pin, path, wait)?;
    Ok(LocalLock {
        dir,
        held,
        _publication: Some(publication),
    })
}

/// Keep only the resource lock across a decision, wait or input. Each
/// actual publication must prove the session again under its own fence.
pub(crate) fn watch_lock(path: &Path, wait: Duration) -> io::Result<File> {
    Ok(locked(path, wait)?.held)
}

fn acquire(
    origin: &Origin,
    path: &Path,
    wait: Duration,
) -> io::Result<(File, Publication, PathBuf)> {
    let dir = path.parent().ok_or_else(changed)?;
    let name = path.file_name().ok_or_else(changed)?;
    let forward = watching() && watched(dir).is_none();
    let start = Instant::now();
    loop {
        let file = {
            let (real, _fence) = origin.current(dir)?;
            super::lock_file(&real.join(name))?
        };
        match file.try_lock() {
            Ok(()) => {
                if forward {
                    check()?;
                }
                let (real, fence) = origin.current(dir)?;
                if !super::names_file(&real.join(name), &file)? {
                    return Err(changed());
                }
                return Ok((file, fence, real));
            }
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < wait => {
                drop(file);
                std::thread::sleep(super::LOCK_POLL);
            }
            Err(why) => return Err(why.into()),
        }
    }
}
