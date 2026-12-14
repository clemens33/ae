//! `ae web`: the orchestrator chat in a browser tab on this machine. A
//! foreground listener on 127.0.0.1 only; Ctrl-C stops it, and its key and
//! codes die with it. The sessions of its tabs are kept across a restart in
//! the state root's `web/sessions`; `--sign-out` forgets them. One `ae web` per
//! state root.

pub mod assets;
pub mod auth;
pub mod chat;
pub use crate::choice;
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
use self::server::{Followed, KeptSessions, Options, RefusalNote, Running};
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
/// The startup line of a listener the app started, before its address: no link.
const APP_OPEN: &str = "serving for ae app on";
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
    /// For stderr: why the listener did not follow a new core, or that it
    /// refused connections.
    Err(String),
}

/// What `ae web` was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Args {
    /// The loopback port to listen on.
    pub port: u16,
    /// Whether every kept sign-in is forgotten first.
    pub sign_out: bool,
    /// The app's start attempt, when `ae app` started this listener: it then
    /// prints no link and no code anywhere, and a start that fails leaves its
    /// reason for that attempt alone.
    pub from_app: Option<Attempt>,
}

/// One start of `ae web` by the app: 16 lowercase hex digits, so it is safe in
/// a file name and carries no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attempt([u8; ATTEMPT_LEN]);

/// The digits of an [`Attempt`].
const ATTEMPT_LEN: usize = 16;

impl Attempt {
    /// The attempt `word` spells, or `None` for anything but 16 lowercase hex
    /// digits.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        let bytes: [u8; ATTEMPT_LEN] = word.as_bytes().try_into().ok()?;
        bytes
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            .then_some(Self(bytes))
    }

    /// The attempt made of `bits`, as 16 lowercase hex digits.
    #[must_use]
    pub fn of(bits: u64) -> Self {
        let text = format!("{bits:016x}");
        let mut bytes = [b'0'; ATTEMPT_LEN];
        bytes.copy_from_slice(text.as_bytes());
        Self(bytes)
    }

    /// The digits.
    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }

    /// The name of the file in the state root's `web` directory where a start
    /// of this attempt that failed leaves its reason.
    #[must_use]
    pub fn verdict_file(&self) -> String {
        format!("{VERDICT_PREFIX}{}", self.as_str())
    }
}

/// The flag `ae app` starts `ae web` with, followed by an [`Attempt`].
pub const FROM_APP: &str = "--from-app";
/// The file name of a failed app start's reason, before its attempt.
const VERDICT_PREFIX: &str = "app-start-";
/// The most of a verdict that is kept or read.
pub(crate) const VERDICT_CAP: u64 = 512;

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

/// Read `tail`, everything after the word `web`: `--port N`, `--sign-out` and
/// the app's `--from-app <attempt>`, each at most once and in any order.
///
/// # Errors
///
/// [`Usage`] for any other token, a missing or out-of-range port, an attempt
/// that is not 16 lowercase hex digits, or a second `--port`, `--sign-out` or
/// `--from-app`.
pub fn parse(tail: &[String]) -> Result<Args, Usage> {
    let mut port = None;
    let mut sign_out = false;
    let mut from_app = None;
    let mut tokens = tail.iter();
    while let Some(token) = tokens.next() {
        if token == "--sign-out" && !sign_out {
            sign_out = true;
            continue;
        }
        if token == FROM_APP && from_app.is_none() {
            let value = tokens.next().ok_or(Usage(None))?;
            from_app = Some(Attempt::parse(value).ok_or_else(|| Usage(Some(value.clone())))?);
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
        from_app,
    })
}

/// `ae web [--port N] [--sign-out]`: take the state root's web lock, forget or
/// read the kept sign-ins, listen, print the link, then serve until the process
/// is stopped. A send carried to a busy seat defers after `defer`, the helpers'
/// own setting. Started by the app (`--from-app <attempt>`) it prints no link,
/// and a start that fails leaves its last line for that attempt.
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
    let Some(attempt) = args.from_app else {
        return serve(&root, args, defer, out, err);
    };
    let mut told = Told::new(err);
    let ended = serve(&root, args, defer, out, &mut told)?;
    leave_verdict(&root, attempt, &told.last_line());
    Ok(ended)
}

/// [`run`] once its root is known: it returns only when the start failed.
fn serve(
    root: &Path,
    args: Args,
    defer: Duration,
    out: &mut impl Write,
    err: &mut impl Write,
) -> crate::error::Result<u8> {
    let shape = crate::shape::current();
    let root = root.to_path_buf();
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
        probe: Arc::new(refusal_note(&say)),
        links: if args.from_app.is_some() {
            // Started by the app, the terminal is one seats can read: no link.
            Arc::new(|_: &str| {})
        } else {
            Arc::new(move |line: &str| drop(links.try_send(Line::Out(line.to_owned()))))
        },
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
        Ok(dir) => local_link::serve(dir, Arc::clone(&running), args.from_app.is_some()),
        Err(why) => Err(std::io::Error::new(why.kind(), why.to_string())),
    });
    if let Some(line) = socket_complaint(args.from_app.is_some(), channel.as_ref()) {
        writeln!(err, "{line}")?;
    }
    if stops_without_socket(args.from_app.is_some(), matches!(channel, Some(Ok(_)))) {
        return Ok(crate::state::EXIT_FAILED);
    }
    // The first look at the command link, taken before the startup line so the
    // line witnesses it: the version the link names now is never followed.
    let first = first_look(shape, linked_version);
    if args.from_app.is_some() {
        writeln!(
            out,
            "ae web: {APP_OPEN} {}; Ctrl-C stops it",
            running.addr()
        )?;
    } else {
        writeln!(out, "ae web: {}", running.link())?;
        writeln!(out, "{OPEN}")?;
    }
    out.flush()?;
    let following = Arc::clone(&running);
    let spawned = std::thread::Builder::new()
        .name("ae-web-follow".to_owned())
        .spawn(move || follow(&following, &say, first, args.from_app));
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

/// The standard error of a listener the app started: what is written passes
/// through, and the last line is kept, so a start that fails can leave it for
/// the app.
struct Told<'a, W: Write> {
    inner: &'a mut W,
    /// The bytes since the last line was ended, at most [`VERDICT_CAP`].
    open: Vec<u8>,
    /// The last ended line that held more than blanks.
    last: Vec<u8>,
}

impl<'a, W: Write> Told<'a, W> {
    fn new(inner: &'a mut W) -> Self {
        Self {
            inner,
            open: Vec::new(),
            last: Vec::new(),
        }
    }

    /// The last line written, without the `ae web: ` every line starts with.
    fn last_line(&self) -> String {
        let line = if self.open.iter().all(u8::is_ascii_whitespace) {
            &self.last
        } else {
            &self.open
        };
        let line = String::from_utf8_lossy(line);
        let line = line.trim();
        line.strip_prefix("ae web: ").unwrap_or(line).to_owned()
    }
}

impl<W: Write> Write for Told<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buf)?;
        for &byte in buf.iter().take(written) {
            if byte == b'\n' {
                if !self.open.iter().all(u8::is_ascii_whitespace) {
                    self.last = std::mem::take(&mut self.open);
                }
                self.open.clear();
            } else if u64::try_from(self.open.len()).is_ok_and(|len| len < VERDICT_CAP) {
                self.open.push(byte);
            }
        }
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Leave `line`, why the app's start `attempt` ended, in the state root's held
/// `web` directory, for that attempt alone. Nothing is left when the directory
/// cannot be held or the line is empty: the app then says the start stopped.
fn leave_verdict(root: &Path, attempt: Attempt, line: &str) {
    if line.is_empty() {
        return;
    }
    if let Ok(dir) = held(root) {
        drop(dir.publish(&attempt.verdict_file(), line.as_bytes()));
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

/// What a listener says about the app's socket when it has none: why the
/// socket failed, or, for one the app started, that its web directory is not
/// private. One you started without a private directory was told so already.
fn socket_complaint<T, E: std::fmt::Display>(
    from_app: bool,
    channel: Option<&Result<T, E>>,
) -> Option<String> {
    const HEAD: &str = "ae web: the app cannot ask it to open a browser";
    match channel {
        Some(Err(why)) => Some(format!("{HEAD}: {why}")),
        // The app asks only through the socket: a listener it started serves
        // nobody without one, so it stops and says why.
        None if from_app => Some(format!("{HEAD}: its web directory is not private")),
        _ => None,
    }
}

/// Whether a listener stops for want of its socket: only one the app started,
/// which the app reaches through nothing else. One you started serves on and
/// prints its links.
fn stops_without_socket(from_app: bool, socket: bool) -> bool {
    from_app && !socket
}

/// The probe that tells the terminal `ae web` runs in about refused
/// connections: one error line per gap through `say`, as every other line the
/// listener has, so a read worker never writes the terminal itself.
fn refusal_note(say: &mpsc::SyncSender<Line>) -> RefusalNote {
    let said = say.clone();
    RefusalNote::new(
        Arc::new(SystemClock),
        Arc::new(move |line: &str| drop(said.try_send(Line::Err(line.to_owned())))),
    )
}

/// Follow the command link as `ae app` does: when it names another core and
/// automatic upgrades are on, replace this listener with that core once no
/// send is in flight. A version the link named when this listener started is
/// never followed: `first` is that look, which `run` takes before it prints
/// the startup link. A failed exec is told once per version. A listener the
/// app started comes back as one: `from_app` rides in the new argv.
fn follow(
    running: &Running,
    say: &mpsc::SyncSender<Line>,
    first: Option<String>,
    from_app: Option<Attempt>,
) {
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
        let argv = follow_argv(link, running.addr().port(), from_app);
        if let Followed::Failed(why) = running.follow(&argv, FOLLOW_WAIT) {
            let words =
                format!("ae web: cannot follow version {now}: {why}; still serving {version}");
            drop(say.try_send(Line::Err(words)));
            told.insert(now);
        }
    }
}

/// The argv that replaces a listener on `port` with the core the command link
/// `link` names, keeping the app's attempt when the app started it.
fn follow_argv(link: String, port: u16, from_app: Option<Attempt>) -> Vec<String> {
    let mut argv = vec![
        link,
        "web".to_owned(),
        "--port".to_owned(),
        port.to_string(),
    ];
    if let Some(attempt) = from_app {
        argv.extend([FROM_APP.to_owned(), attempt.as_str().to_owned()]);
    }
    argv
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

    use super::server::{Probe as _, Seen};
    use super::{
        CANNOT_FORGET, FORGOTTEN, HELD, Kept, Line, due, first_look, kept_sessions, proven,
        refusal_note, take,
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

    /// A refused connection reaches the listener's terminal as one error line
    /// through the channel its terminal thread writes, also when the app
    /// started the listener and shows no link.
    #[test]
    fn a_refused_connection_is_told_on_the_terminal_channel() {
        let (say, said) = mpsc::sync_channel::<Line>(4);
        let note = refusal_note(&say);
        note.saw(Seen::Refused503 { depth: 16, busy: 4 });
        let Ok(Line::Err(line)) = said.try_recv() else {
            panic!("no error line for a refused connection");
        };
        assert!(
            line.starts_with("ae web: refused a connection at 20")
                && line.ends_with("Z: 16 waiting, 4 of 4 workers busy"),
            "{line}"
        );
        assert!(said.try_recv().is_err(), "one line");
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

    #[test]
    fn the_app_flag_takes_one_hex_attempt_once() {
        let words = |list: &[&str]| {
            list.iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>()
        };
        let parsed = super::parse(&words(&["--from-app", "00000000000000ff", "--port", "9"]))
            .unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(parsed.port, 9);
        assert_eq!(parsed.from_app, Some(super::Attempt::of(0xff)));
        assert_eq!(super::parse(&[]).map(|args| args.from_app), Ok(None));
        for refused in [
            &["--from-app"][..],
            &["--from-app", "00000000000000FF"],
            &["--from-app", "0000000000000ff"],
            &["--from-app", "../../../etc/pwd"],
            &[
                "--from-app",
                "00000000000000ff",
                "--from-app",
                "00000000000000ff",
            ],
        ] {
            assert!(super::parse(&words(refused)).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn an_attempt_names_its_own_verdict_file() {
        let attempt = super::Attempt::of(0x0123_4567_89ab_cdef);
        assert_eq!(attempt.as_str(), "0123456789abcdef");
        assert_eq!(super::Attempt::parse("0123456789abcdef"), Some(attempt));
        assert_eq!(attempt.verdict_file(), "app-start-0123456789abcdef");
    }

    #[test]
    fn a_followed_listener_keeps_the_apps_attempt() {
        let link = "/h/.local/bin/ae".to_owned();
        assert_eq!(
            super::follow_argv(link.clone(), 7480, None),
            ["/h/.local/bin/ae", "web", "--port", "7480"]
        );
        let attempt = super::Attempt::of(0xabc);
        assert_eq!(
            super::follow_argv(link, 7481, Some(attempt)),
            [
                "/h/.local/bin/ae",
                "web",
                "--port",
                "7481",
                "--from-app",
                "0000000000000abc"
            ]
        );
    }

    /// A listener the app started whose socket cannot serve (a state root too
    /// long for a socket address) stops rather than listen unreachable, and its
    /// reason is left for its own attempt.
    #[test]
    fn an_app_started_listener_without_its_socket_stops_and_says_why() {
        let root = Root::new(&format!("long-{}", "x".repeat(120)));
        let attempt = super::Attempt::of(0x5eed);
        let args = super::Args {
            port: 0,
            sign_out: false,
            from_app: Some(attempt),
        };
        let (mut out, mut sink) = (Vec::new(), Vec::new());
        let mut told = super::Told::new(&mut sink);
        let ended = super::serve(
            &root.0,
            args,
            std::time::Duration::from_secs(1),
            &mut out,
            &mut told,
        )
        .unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(ended, crate::state::EXIT_FAILED);
        let reason = told.last_line();
        assert!(
            reason.starts_with("the app cannot ask it to open a browser: "),
            "{reason}"
        );
        assert!(out.is_empty(), "no startup line, so no link");
        super::leave_verdict(&root.0, attempt, &reason);
        let dir = PrivateDir::open(&root.0, "web").unwrap_or_else(|why| panic!("{why}"));
        let left = dir
            .read(&attempt.verdict_file(), super::VERDICT_CAP)
            .unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(left.as_deref(), Some(reason.as_bytes()));
    }

    /// A listener the app started whose web directory is a link keeps no
    /// socket either: it stops, and its reason names the directory.
    #[test]
    fn an_app_started_listener_with_a_linked_web_directory_stops_and_says_why() {
        let root = Root::new("app-link");
        std::fs::create_dir(root.0.join("outside")).unwrap_or_else(|error| panic!("{error}"));
        symlink(root.0.join("outside"), root.0.join("web"))
            .unwrap_or_else(|error| panic!("{error}"));
        let args = super::Args {
            port: 0,
            sign_out: false,
            from_app: Some(super::Attempt::of(0x11)),
        };
        let (mut out, mut sink) = (Vec::new(), Vec::new());
        let mut told = super::Told::new(&mut sink);
        let ended = super::serve(
            &root.0,
            args,
            std::time::Duration::from_secs(1),
            &mut out,
            &mut told,
        )
        .unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(ended, crate::state::EXIT_FAILED);
        assert_eq!(
            told.last_line(),
            "the app cannot ask it to open a browser: its web directory is not private"
        );
        assert!(out.is_empty(), "no startup line, so no link");
    }

    #[test]
    fn a_listener_you_started_without_a_private_directory_is_told_once() {
        let none: Option<&Result<(), String>> = None;
        assert_eq!(
            super::socket_complaint(false, none),
            None,
            "told by its keeper"
        );
        assert_eq!(
            super::socket_complaint(true, none).as_deref(),
            Some(
                "ae web: the app cannot ask it to open a browser: its web directory is not private"
            )
        );
        let failed: Result<(), String> = Err("path too long".to_owned());
        for from_app in [false, true] {
            assert_eq!(
                super::socket_complaint(from_app, Some(&failed)).as_deref(),
                Some("ae web: the app cannot ask it to open a browser: path too long")
            );
        }
        assert_eq!(
            super::socket_complaint(true, Some(&Ok::<(), String>(()))),
            None
        );
    }

    #[test]
    fn only_an_app_started_listener_stops_without_its_socket() {
        assert!(super::stops_without_socket(true, false));
        assert!(!super::stops_without_socket(true, true));
        assert!(
            !super::stops_without_socket(false, false),
            "yours serves on"
        );
        assert!(!super::stops_without_socket(false, true));
    }

    #[test]
    fn the_told_reason_is_the_last_line_without_its_head() {
        use std::io::Write as _;
        let mut sink = Vec::new();
        let mut told = super::Told::new(&mut sink);
        assert_eq!(told.last_line(), "");
        drop(writeln!(told, "ae web: kept sign-ins not used: x"));
        drop(write!(told, "ae web: port 7480 in use; not "));
        assert_eq!(
            told.last_line(),
            "port 7480 in use; not",
            "an open line counts"
        );
        drop(writeln!(told, "starting"));
        drop(writeln!(told, "   "));
        assert_eq!(told.last_line(), "port 7480 in use; not starting");
        drop(writeln!(told, "{}", "y".repeat(900)));
        assert_eq!(told.last_line().len(), 512, "capped");
        drop(told);
        assert!(
            sink.starts_with(b"ae web: kept sign-ins"),
            "everything passes through"
        );
    }
}
