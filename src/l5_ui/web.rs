//! `ae web`: the orchestrator chat in a browser tab on this machine. A
//! foreground listener on 127.0.0.1 only; Ctrl-C stops it, and its key and
//! codes die with it. The sessions of its tabs are kept across a restart in
//! the state root's `web/sessions`; `--sign-out` forgets them. One `ae web` per
//! state root.

pub mod assets;
pub mod auth;
pub mod chat;
pub mod choice;
pub mod claim;
pub mod clock;
pub mod files;
pub mod fleet;
pub mod http;
pub(crate) mod local_link;
pub mod nonce;
pub mod paste;
mod rich;
pub mod send;
pub mod server;
pub mod sessions;
pub mod state;
pub mod topics;

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use self::clock::SystemClock;
use self::send::Sends;
use self::server::{Followed, KeptSessions, NoProbe, Options, Running};
use self::sessions::Store;
use self::state::LiveSource;
use crate::store;
use crate::store::private::{Failed, PrivateDir, Refusal};

/// The port `ae web` listens on without `--port`.
pub const DEFAULT_PORT: u16 = 7480;

const USAGE: &str = "usage: ae web [--port N] [--sign-out]   (N in 1..=65535; default 7480)\n";
/// Told beside [`HELD`] to a start that asked for `--sign-out`.
const NOT_FORGOTTEN: &str = "ae web: no kept sign-in was forgotten: stop that ae web first";
const CANNOT_FORGET: &str = "ae web: cannot forget the kept sign-ins";
const FORGOTTEN: &str = "ae web: every kept sign-in is forgotten";
const HELD: &str = "ae web: another ae web runs for this state root";
const OPEN: &str = "ae web: open it in a browser on this machine; Ctrl-C stops it";
/// The terminal lines a worker may have waiting for the main thread.
const LINES_QUEUED: usize = 8;
/// How often `ae web` looks at the command link for another core.
const FOLLOW_EVERY: Duration = Duration::from_secs(5);
/// How long a follow waits for the sends in flight before it looks again later.
const FOLLOW_WAIT: Duration = Duration::from_secs(30);

/// A line for the terminal `ae web` runs in.
enum Line {
    /// For stdout: a fresh link.
    Out(String),
    /// For stderr: why the listener did not follow a new core.
    Err(String),
}

/// What `ae web` was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Args {
    /// The loopback port to listen on.
    pub port: u16,
    /// Whether every kept sign-in is forgotten first.
    pub sign_out: bool,
}

/// A command line `ae web` does not take: the offending token, if one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage(pub Option<String>);

impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(token) => write!(f, "ae web: unexpected {token}\n{USAGE}"),
            None => f.write_str(USAGE),
        }
    }
}

/// Read `tail`, everything after the word `web`: `--port N` and `--sign-out`,
/// each at most once and in either order.
///
/// # Errors
///
/// [`Usage`] for any other token, a missing or out-of-range port, or a second
/// `--port` or `--sign-out`.
pub fn parse(tail: &[String]) -> Result<Args, Usage> {
    let mut port = None;
    let mut sign_out = false;
    let mut tokens = tail.iter();
    while let Some(token) = tokens.next() {
        if token == "--sign-out" && !sign_out {
            sign_out = true;
            continue;
        }
        if token != "--port" || port.is_some() {
            return Err(Usage(Some(token.clone())));
        }
        let value = tokens.next().ok_or(Usage(None))?;
        let number = value
            .parse::<u16>()
            .ok()
            .filter(|number| *number != 0)
            .ok_or_else(|| Usage(Some(value.clone())))?;
        port = Some(number);
    }
    Ok(Args {
        port: port.unwrap_or(DEFAULT_PORT),
        sign_out,
    })
}

/// `ae web [--port N] [--sign-out]`: take the state root's web lock, forget or
/// read the kept sign-ins, listen, print the link, then serve until the process
/// is stopped. A send carried to a busy seat defers after `defer`, the helpers'
/// own setting.
///
/// # Errors
///
/// [`crate::error::Error::Io`] when `out` or `err` cannot be written.
pub fn run(
    tail: &[String],
    defer: Duration,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let args = match parse(tail) {
        Ok(args) => args,
        Err(usage) => {
            write!(err, "{usage}")?;
            return Ok(crate::state::EXIT_USAGE);
        }
    };
    let shape = crate::shape::current();
    let Some(root) = crate::doors::state_root(shape) else {
        writeln!(err, "ae web: {}", crate::shape::NO_STATE_ROOT)?;
        return Ok(crate::state::EXIT_FAILED);
    };
    // Held for the whole run: the kernel lets go when the process ends.
    let Some((_lock, private)) = take(&root, args.sign_out, err)? else {
        return Ok(crate::state::EXIT_FAILED);
    };
    // The app's channel serves from the directory proven under that lock, on a
    // handle of its own held for the whole run. With no such proof there is no
    // channel: that directory keeps no sign-in either, and is told of below.
    let channel_dir = private.as_ref().ok().map(PrivateDir::share);
    let (say, said) = mpsc::sync_channel::<Line>(LINES_QUEUED);
    let kept = match kept_sessions(args.sign_out, private, &say, err)? {
        Kept::Serve(kept) => kept,
        Kept::Stop => return Ok(crate::state::EXIT_FAILED),
    };
    let global = crate::doors::config_file(shape, &root);
    // The binary holds the stdout lock for the whole command, so a read
    // worker never writes the terminal: it hands its line to this thread,
    // and a full queue drops the line rather than holding up an answer.
    let links = say.clone();
    let source = LiveSource::new(root.clone(), global);
    // The app's server: the declared checkout override, or ae's own.
    let seats_on = crate::doors::launch_target(crate::doors::declared_server(shape).as_ref());
    let counted = root.clone();
    let source = match fleet::Watch::start(Arc::new(SystemClock), move || {
        fleet::read(&counted, seats_on.as_ref())
    }) {
        Ok(watch) => source.counting(watch),
        Err(why) => {
            writeln!(err, "ae web: cannot count the fleet: {why}")?;
            source
        }
    };
    let options = Options {
        port: args.port,
        clock: Arc::new(SystemClock),
        source: Arc::new(source),
        probe: Arc::new(NoProbe),
        links: Arc::new(move |line: &str| drop(links.try_send(Line::Out(line.to_owned())))),
        version: crate::shape::VERSION.to_owned(),
    };
    let sends = Sends::live_with(root, defer);
    let running = match kept {
        Some(kept) => server::start_keeping(options, sends, kept),
        None => server::start_with(options, sends),
    };
    let running = match running {
        Ok(running) => Arc::new(running),
        Err(why) => {
            writeln!(err, "ae web: {why}")?;
            return Ok(crate::state::EXIT_FAILED);
        }
    };
    // Served before the startup line, so the line witnesses it, and held until
    // the process ends.
    let channel = channel_dir.as_ref().map(|dir| match dir {
        Ok(dir) => local_link::serve(dir, Arc::clone(&running)),
        Err(why) => Err(std::io::Error::new(why.kind(), why.to_string())),
    });
    if let Some(Err(why)) = &channel {
        writeln!(
            err,
            "ae web: the app cannot ask it to open a browser: {why}"
        )?;
    }
    // The first look at the command link, taken before the startup line so the
    // line witnesses it: the version the link names now is never followed.
    let first = first_look(shape, linked_version);
    writeln!(out, "ae web: {}", running.link())?;
    writeln!(out, "{OPEN}")?;
    out.flush()?;
    let following = Arc::clone(&running);
    let spawned = std::thread::Builder::new()
        .name("ae-web-follow".to_owned())
        .spawn(move || follow(&following, &say, first));
    if let Err(why) = spawned {
        writeln!(err, "ae web: cannot follow new versions: {why}")?;
    }
    // Serve until a signal ends the process: the listener keeps the sending
    // side, so this loop writes every handed line and never ends while it runs.
    for line in said {
        match line {
            Line::Out(line) => {
                drop(writeln!(out, "{line}"));
                drop(out.flush());
            }
            Line::Err(line) => drop(writeln!(err, "{line}")),
        }
    }
    loop {
        std::thread::park();
    }
}

/// The held web lock, and the held web directory or why that one is not held.
type Taken = (File, Result<PrivateDir, Refusal>);

/// The state root's `web` directory, held open and proven, or why it is not.
fn held(root: &Path) -> Result<PrivateDir, Refusal> {
    PrivateDir::open(root, "web").and_then(proven)
}

/// Make the state root's `web` directory and take its lock: the lock and the
/// directory held open, or why that is not held, or `None` when `ae web` cannot
/// run here, already told. The directory is opened before the lock and proven
/// before and after it, so the lock and every later step are in that one
/// directory. A start keeps no sign-in in a directory that is not held, and it
/// still takes the lock there, through a link at `web` too, so one `ae web`
/// runs per state root. A start that asked for `--sign-out` ends on such a
/// directory before it takes the lock.
fn take(root: &Path, sign_out: bool, err: &mut impl Write) -> crate::error::Result<Option<Taken>> {
    let dir = root.join("web");
    let made = std::fs::create_dir_all(&dir);
    let private = held(root);
    if sign_out && let Err(why) = &private {
        let failed = Failed::new("open the directory", &why.path, &why.why);
        writeln!(err, "{CANNOT_FORGET}: {failed}")?;
        return Ok(None);
    }
    if let Err(why) = made {
        writeln!(err, "ae web: {}: {why}", dir.display())?;
        return Ok(None);
    }
    let path = dir.join("lock");
    let lock = match store::lock(&path, Duration::ZERO) {
        Ok(lock) => lock,
        Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => {
            writeln!(err, "{HELD}")?;
            if sign_out {
                writeln!(err, "{NOT_FORGOTTEN}")?;
            }
            return Ok(None);
        }
        Err(why) if sign_out => {
            let failed = Failed::new("take the lock", &path, why);
            writeln!(err, "{CANNOT_FORGET}: {failed}")?;
            return Ok(None);
        }
        Err(why) => {
            writeln!(err, "ae web: {}: {why}", path.display())?;
            return Ok(None);
        }
    };
    Ok(Some((lock, private.and_then(proven))))
}

/// `held`, when its path still names it.
fn proven(held: PrivateDir) -> Result<PrivateDir, Refusal> {
    match held.prove() {
        Ok(()) => Ok(held),
        Err(failed) => Err(Refusal::new(&failed.path, failed.why)),
    }
}

/// What becomes of the sign-ins kept for the next start.
enum Kept {
    /// Serve, and keep the sessions in this store when there is one.
    Serve(Option<KeptSessions>),
    /// `--sign-out` could not be proven: serve nothing.
    Stop,
}

/// Forget the kept sessions when `sign_out` asks for it, else read them, in
/// `private`, the held directory or why it is not held. A file that is not
/// trusted is said once, without a byte of it, and nothing is restored; a file
/// that is not there says nothing.
fn kept_sessions(
    sign_out: bool,
    private: Result<PrivateDir, Refusal>,
    say: &mpsc::SyncSender<Line>,
    err: &mut impl Write,
) -> crate::error::Result<Kept> {
    let dir = match private {
        Ok(dir) => dir,
        Err(why) if sign_out => {
            let failed = Failed::new("open the directory", &why.path, &why.why);
            writeln!(err, "{CANNOT_FORGET}: {failed}")?;
            return Ok(Kept::Stop);
        }
        Err(why) => {
            writeln!(err, "ae web: kept sign-ins not used: {why}")?;
            return Ok(Kept::Serve(None));
        }
    };
    let told = say.clone();
    let store = Store::new(
        dir,
        Arc::new(move |line: &str| drop(told.try_send(Line::Err(line.to_owned())))),
    );
    if sign_out {
        if let Err(why) = store.forget() {
            writeln!(err, "{CANNOT_FORGET}: {why}")?;
            return Ok(Kept::Stop);
        }
        writeln!(err, "{FORGOTTEN}")?;
    }
    let records = match store.load() {
        Ok(records) => records,
        Err(why) => {
            writeln!(err, "ae web: kept sign-ins not used: {why}")?;
            Vec::new()
        }
    };
    Ok(Kept::Serve(Some(KeptSessions { store, records })))
}

/// Follow the command link as `ae app` does: when it names another core and
/// automatic upgrades are on, replace this listener with that core once no
/// send is in flight. A version the link named when this listener started is
/// never followed: `first` is that look, which `run` takes before it prints
/// the startup link. A failed exec is told once per version.
fn follow(running: &Running, say: &mpsc::SyncSender<Line>, first: Option<String>) {
    let shape = crate::shape::current();
    let crate::shape::Shape::Installed { version, .. } = shape else {
        return;
    };
    let home = crate::doors::home();
    let paths = || {
        let home = home.as_deref().ok_or("HOME is not set")?;
        crate::install::fixed_paths(home)
    };
    let other = |linked: &str| {
        matches!(
            crate::install::compare_versions(linked, version),
            Some(Ordering::Less | Ordering::Greater)
        )
    };
    let unlinked = first.filter(|first| other(first));
    let mut told = BTreeSet::new();
    loop {
        std::thread::sleep(FOLLOW_EVERY);
        let Ok(now) = linked_version() else { continue };
        let automatic = || crate::autoupgrade::automatic(shape, crate::doors::no_autostart());
        if !due(other(&now), &now, unlinked.as_deref(), &told, automatic) {
            continue;
        }
        let Some(link) = paths()
            .ok()
            .and_then(|paths| paths.link.to_str().map(str::to_owned))
        else {
            continue;
        };
        let port = running.addr().port().to_string();
        let argv = [link, "web".to_owned(), "--port".to_owned(), port];
        if let Followed::Failed(why) = running.follow(&argv, FOLLOW_WAIT) {
            let words =
                format!("ae web: cannot follow version {now}: {why}; still serving {version}");
            drop(say.try_send(Line::Err(words)));
            told.insert(now);
        }
    }
}

/// The first look at the command link for a listener of `shape`: only an
/// installed core follows the link, so only it reads the link through `look`.
/// A checkout or displaced core reads nothing.
fn first_look(
    shape: &crate::shape::Shape,
    look: impl FnOnce() -> Result<String, String>,
) -> Option<String> {
    match shape {
        crate::shape::Shape::Installed { .. } => look().ok(),
        crate::shape::Shape::Displaced { .. } | crate::shape::Shape::Checkout => None,
    }
}

/// The version the command link names, the link spelled from `$HOME` as a
/// publish spells it, or why it cannot be read.
fn linked_version() -> Result<String, String> {
    let home = crate::doors::home();
    let home = home.as_deref().ok_or("HOME is not set")?;
    crate::install::current_public_version(&crate::install::fixed_paths(home)?)
}

/// Whether the watcher follows `now`, the version the command link names: it
/// names another core than this one (`other`), not the version it named when
/// this listener started (`unlinked`), not one whose follow already failed and
/// was told (`told`), and automatic upgrades are on. `automatic` reads the
/// config, so it is read only when every other condition holds.
fn due(
    other: bool,
    now: &str,
    unlinked: Option<&str>,
    told: &BTreeSet<String>,
    automatic: impl FnOnce() -> bool,
) -> bool {
    if !other || unlinked == Some(now) || told.contains(now) {
        return false;
    }
    if !automatic() {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeSet;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;

    use super::{
        CANNOT_FORGET, FORGOTTEN, HELD, Kept, due, first_look, kept_sessions, proven, take,
    };
    use crate::shape::Shape;
    use crate::store::private::{PrivateDir, fault};
    use crate::store::{SourcePresence, source_presence};

    const NOW: &str = "2026.11.200";

    /// A state root of this test; removed when it drops.
    struct Root(PathBuf);

    impl Root {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!("ae-web-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap_or_else(|error| panic!("root: {error}"));
            Self(root)
        }

        fn mode(&self, mode: u32) {
            std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(mode))
                .unwrap_or_else(|error| panic!("mode: {error}"));
        }

        /// `take` here: whether the directory is held, or `None` when it
        /// refused, and what it told.
        fn take(&self, sign_out: bool) -> (Option<bool>, String) {
            let mut err = Vec::new();
            let taken =
                take(&self.0, sign_out, &mut err).unwrap_or_else(|error| panic!("take: {error}"));
            let held = taken.map(|(_lock, private)| private.is_ok());
            (held, String::from_utf8_lossy(&err).into_owned())
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn file(path: &Path) {
        std::fs::write(path, b"").unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    }

    #[test]
    fn a_web_that_is_a_link_is_locked_as_before_and_a_sign_out_does_not_enter_it() {
        let root = Root::new("link");
        std::fs::create_dir(root.0.join("outside")).unwrap_or_else(|error| panic!("{error}"));
        symlink(root.0.join("outside"), root.0.join("web"))
            .unwrap_or_else(|error| panic!("{error}"));
        let lock = root.0.join("outside").join("lock");
        let (refused, told) = root.take(true);
        assert_eq!(refused, None);
        let path = root.0.join("web");
        assert_eq!(
            told,
            format!(
                "{CANNOT_FORGET}: open the directory: {}: is a symlink\n",
                path.display()
            )
        );
        assert_eq!(
            source_presence(&lock),
            SourcePresence::Absent,
            "a sign-out makes no lock outside"
        );
        let mut err = Vec::new();
        let taken = take(&root.0, false, &mut err).unwrap_or_else(|error| panic!("{error}"));
        let Some((_lock, Err(why))) = taken else {
            panic!("a link is no held directory")
        };
        assert_eq!(why.why, "is a symlink");
        assert_eq!(err, b"");
        assert_eq!(source_presence(&lock), SourcePresence::Regular);
        assert_eq!(
            root.take(false),
            (None, format!("{HELD}\n")),
            "one listener"
        );
    }

    #[test]
    fn a_web_that_is_no_directory_ends_the_start_and_a_sign_out_says_so() {
        let root = Root::new("file");
        let path = root.0.join("web");
        file(&path);
        let (refused, told) = root.take(false);
        assert_eq!(refused, None);
        assert!(
            told.starts_with(&format!("ae web: {}: ", path.display())),
            "{told}"
        );
        assert_eq!(
            root.take(true),
            (
                None,
                format!(
                    "{CANNOT_FORGET}: open the directory: {}: is a regular file\n",
                    path.display()
                )
            )
        );
    }

    #[test]
    fn a_lock_that_cannot_be_taken_refuses_a_sign_out_by_name() {
        let root = Root::new("lock");
        let path = root.0.join("web").join("lock");
        std::fs::create_dir_all(&path).unwrap_or_else(|error| panic!("{error}"));
        let (refused, told) = root.take(true);
        assert_eq!(refused, None);
        let words = format!("{CANNOT_FORGET}: take the lock: {}: ", path.display());
        assert!(told.starts_with(&words), "{told}");
        let (refused, told) = root.take(false);
        assert_eq!(refused, None);
        let words = format!("ae web: {}: ", path.display());
        assert!(told.starts_with(&words), "{told}");
    }

    #[test]
    fn a_real_web_directory_is_locked_held_or_not() {
        for (tag, mode, held) in [("open", 0o755, true), ("wide", 0o777, false)] {
            let root = Root::new(tag);
            root.mode(mode);
            let mut err = Vec::new();
            let taken =
                take(&root.0, false, &mut err).unwrap_or_else(|error| panic!("take: {error}"));
            let Some((_lock, private)) = taken else {
                panic!("{tag}: not locked")
            };
            assert_eq!(private.is_ok(), held, "{tag}");
            assert_eq!(err, b"", "{tag}");
            assert_eq!(root.take(false), (None, format!("{HELD}\n")), "{tag}");
            drop(private);
        }
    }

    #[test]
    fn a_held_directory_that_was_replaced_is_not_proven() {
        let root = Root::new("replaced");
        std::fs::create_dir(root.0.join("web")).unwrap_or_else(|error| panic!("{error}"));
        let open = || PrivateDir::open(&root.0, "web").unwrap_or_else(|why| panic!("{why}"));
        proven(open()).unwrap_or_else(|why| panic!("control: {why}"));
        let held = open();
        std::fs::rename(root.0.join("web"), root.0.join("aside"))
            .unwrap_or_else(|error| panic!("{error}"));
        std::fs::create_dir(root.0.join("web")).unwrap_or_else(|error| panic!("{error}"));
        let refused = proven(held).map(drop).unwrap_err();
        assert_eq!(refused.path, root.0.join("web"));
        assert_eq!(refused.why, "was replaced while ae web runs");
    }

    /// What `kept_sessions` made of a sign-out, and what it told.
    fn sign_out(root: &Root) -> (bool, String) {
        let (say, _said) = mpsc::sync_channel(1);
        let mut err = Vec::new();
        let kept = kept_sessions(true, PrivateDir::open(&root.0, "web"), &say, &mut err)
            .unwrap_or_else(|error| panic!("kept: {error}"));
        let serves = matches!(kept, Kept::Serve(_));
        (serves, String::from_utf8_lossy(&err).into_owned())
    }

    #[test]
    fn a_sign_out_that_is_not_proven_serves_nothing() {
        let root = Root::new("unsynced");
        root.mode(0o755);
        let web = root.0.join("web");
        let (serves, told) = sign_out(&root);
        assert!(!serves, "no directory");
        let words = format!("{CANNOT_FORGET}: open the directory: {}: ", web.display());
        assert!(told.starts_with(&words), "{told}");
        std::fs::create_dir(&web).unwrap_or_else(|error| panic!("{error}"));
        for (point, operation, path) in [
            (fault::Point::Remove, "unlink", web.join("sessions")),
            (fault::Point::AfterRemove, "sync the directory", web.clone()),
        ] {
            file(&web.join("sessions"));
            fault::arm(point);
            let (serves, told) = sign_out(&root);
            assert!(!serves, "{point:?}");
            let words = format!("{CANNOT_FORGET}: {operation}: {}: ", path.display());
            assert!(told.starts_with(&words), "{point:?}: {told}");
        }
        assert_eq!(sign_out(&root), (true, format!("{FORGOTTEN}\n")), "control");
    }

    /// `due` for `now` = [`NOW`]: whether a follow is due, and whether the
    /// config was read.
    fn check(other: bool, unlinked: Option<&str>, told: &[&str], automatic: bool) -> (bool, bool) {
        let told: BTreeSet<String> = told.iter().map(|version| (*version).to_owned()).collect();
        let read = Cell::new(false);
        let got = due(other, NOW, unlinked, &told, || {
            read.set(true);
            automatic
        });
        (got, read.get())
    }

    /// docs/web.md and `follow`: the link is followed when it names another
    /// core, not the version it named at the first look, not a version already
    /// told as failed, and automatic upgrades are on; the config is read last.
    #[test]
    fn a_follow_is_due_only_for_another_untold_version_with_automatic_upgrades_on() {
        let skipped = (false, false);
        assert_eq!(
            check(false, None, &[], true),
            skipped,
            "this core's own version"
        );
        assert_eq!(
            check(true, Some(NOW), &[], true),
            skipped,
            "named at the first look"
        );
        assert_eq!(check(true, None, &[NOW], true), skipped, "already told");
        assert_eq!(
            check(true, None, &[], false),
            (false, true),
            "automatic upgrades off"
        );
        assert_eq!(
            check(true, None, &[], true),
            (true, true),
            "another version"
        );
        assert_eq!(
            check(true, Some("2026.11.199"), &["2026.11.198"], true),
            (true, true),
            "another than the first look and the told ones"
        );
    }

    /// `first_look` for `shape` when the link reads `linked`: the version it
    /// keeps, and whether the link was read.
    fn look(shape: &Shape, linked: Result<&str, &str>) -> (Option<String>, bool) {
        let read = Cell::new(false);
        let got = first_look(shape, || {
            read.set(true);
            linked.map(str::to_owned).map_err(str::to_owned)
        });
        (got, read.get())
    }

    /// `follow` and docs/web.md: only an installed listener follows the link,
    /// so only it takes the first look; a checkout or displaced listener reads
    /// no install path before it prints the startup link.
    #[test]
    fn only_an_installed_listener_takes_the_first_link_look() {
        let installed = Shape::Installed {
            home: PathBuf::from("/home/u/.ae"),
            version_dir: PathBuf::from("/home/u/.ae/versions/2026.11.1"),
            version: "2026.11.1".to_owned(),
        };
        assert_eq!(
            look(&installed, Ok(NOW)),
            (Some(NOW.to_owned()), true),
            "an installed listener keeps the linked version"
        );
        assert_eq!(
            look(&installed, Err("no link")),
            (None, true),
            "an unreadable link names no version"
        );
        let displaced = Shape::Displaced {
            home: PathBuf::from("/opt/root/.ae"),
            declared: PathBuf::from("/home/u"),
        };
        assert_eq!(look(&displaced, Ok(NOW)), (None, false), "displaced");
        assert_eq!(look(&Shape::Checkout, Ok(NOW)), (None, false), "checkout");
    }
}
