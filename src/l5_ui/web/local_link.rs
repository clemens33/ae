//! The app's way to a signed-in browser: a socket in the state root's private
//! `web` directory, on which an asker tells the running `ae web` to open its
//! web view. The listener makes the one-time code and hands the link to the
//! operating system's browser opener itself.
//!
//! The asker reads one word, so no link and no code ever leave the listener on
//! the socket, and the code reaches no file, argument list, journal or
//! terminal. A signed-in browser speaks as the owner, while any process of the
//! user may connect here. The directory is mode 0700 and the socket 0600, so no
//! other user reaches it.
//!
//! Only macOS has an opener: `osascript` reads the link on its standard input.
//! Elsewhere the opener takes it as an argument, which others can read, so the
//! listener opens nothing and prints a fresh link in its own terminal.
//!
//! On macOS the app also starts `ae web` when none listens: `ae web
//! --from-app` in a tmux session of its own, which prints no link anywhere and
//! answers `quiet` where another listener would print one. The app waits for
//! its socket without connecting, then asks once.

use std::ffi::OsString;
use std::fs::Permissions;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use super::server::Running;
use crate::store::private::PrivateDir;

/// The socket's name in the `web` directory.
const SOCKET: &str = "link.sock";
/// How long the listener waits on a write, and after a failed accept.
const WAIT: Duration = Duration::from_secs(2);
/// How long the opener is waited for.
const OPENER_WAIT: Duration = Duration::from_secs(5);
/// How long the asker waits for the answer: longer than the opener is.
const ANSWER_WAIT: Duration = Duration::from_secs(8);
/// The answer once a browser was handed the link.
const ANSWER_OPENED: &[u8] = b"opened\n";
/// The answer when nothing was opened.
const ANSWER_REFUSED: &[u8] = b"refused\n";
/// The answer of a listener the app started when nothing was opened: it
/// printed no link either.
const ANSWER_QUIET: &[u8] = b"quiet\n";
/// The most of an answer that is read: one byte past [`ANSWER_OPENED`], so a
/// longer one is never taken for it.
const ANSWER_CAP: u64 = 8;
/// What the hint row says once a browser was handed the link.
const OPENED: &str = "ae web opened in your browser";

/// The channel while it is served; dropping it stops it and removes it.
pub(crate) struct Serving {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Serve `running` on a socket in `dir`, opening with this system's browser
/// opener where it has one that may be handed a link. A `quiet` listener, one
/// the app started, prints no link when it opens nothing.
///
/// # Errors
///
/// As [`serve_with`].
pub(crate) fn serve(dir: &PrivateDir, running: Arc<Running>, quiet: bool) -> io::Result<Serving> {
    let opener = cfg!(target_os = "macos").then_some(system_opener);
    if quiet {
        serve_on(dir, running, opener, true)
    } else {
        serve_with(dir, running, opener)
    }
}

fn system_opener(program: &Path, args: &[OsString], stdin: &[u8]) -> io::Result<()> {
    crate::transport::run_browser_opener(program, args, stdin, OPENER_WAIT)
}

/// Serve `running` on a socket in `dir`. `opener` is called with the program,
/// arguments and standard input that open a link; with `None` nothing is ever
/// opened. The caller holds the state root's web lock, so a socket already
/// there is a leftover and goes.
///
/// # Errors
///
/// When the leftover socket cannot be removed, the socket cannot be bound or
/// made private (a path too long for a socket address among them), the
/// directory is no longer the one held, or no thread starts.
pub(crate) fn serve_with<F>(
    dir: &PrivateDir,
    running: Arc<Running>,
    opener: Option<F>,
) -> io::Result<Serving>
where
    F: Fn(&Path, &[OsString], &[u8]) -> io::Result<()> + Send + 'static,
{
    serve_on(dir, running, opener, false)
}

/// [`serve_with`], `quiet` as for [`serve`].
fn serve_on<F>(
    dir: &PrivateDir,
    running: Arc<Running>,
    opener: Option<F>,
    quiet: bool,
) -> io::Result<Serving>
where
    F: Fn(&Path, &[OsString], &[u8]) -> io::Result<()> + Send + 'static,
{
    dir.remove(SOCKET).map_err(|why| said(&why))?;
    let socket = dir.file(SOCKET);
    let listener = UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
    dir.prove().map_err(|why| said(&why))?;
    let stop = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&stop);
    let thread = std::thread::Builder::new()
        .name("ae-web-link".to_owned())
        .spawn(move || answer(&listener, &running, opener.as_ref(), &seen, quiet))?;
    Ok(Serving {
        socket,
        stop,
        thread: Some(thread),
    })
}

/// One answer per connection, until the channel stops. Asks are answered one at
/// a time, so two openers never run at once. Whatever is not opened leaves the
/// owner a link in the listener's terminal, under that link's own limits; a
/// `quiet` listener prints none and answers that it is quiet.
fn answer<F>(
    listener: &UnixListener,
    running: &Running,
    opener: Option<&F>,
    stop: &AtomicBool,
    quiet: bool,
) where
    F: Fn(&Path, &[OsString], &[u8]) -> io::Result<()>,
{
    for client in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut client) = client else {
            // A failed accept, as with no descriptor left, must not spin.
            std::thread::sleep(WAIT);
            continue;
        };
        let word = if opener.is_some_and(|opener| handed(running, opener)) {
            ANSWER_OPENED
        } else if quiet {
            ANSWER_QUIET
        } else {
            running.print_fresh_link();
            ANSWER_REFUSED
        };
        // macOS refuses the limit once the peer is gone, when the write cannot
        // block either.
        drop(client.set_write_timeout(Some(WAIT)));
        drop(client.write_all(word));
    }
}

/// Hand a sign-in link of `running` to `opener`: `false` when none may be made
/// now or the opener failed.
fn handed<F>(running: &Running, opener: &F) -> bool
where
    F: Fn(&Path, &[OsString], &[u8]) -> io::Result<()>,
{
    running.app_link().is_some_and(|link| {
        let script = format!("open location \"{link}\"\n");
        let program = Path::new("/usr/bin/osascript");
        opener(program, &[OsString::from("-")], script.as_bytes()).is_ok()
    })
}

/// A failed step of the private directory, as an I/O error.
fn said(why: &crate::store::private::Failed) -> io::Error {
    io::Error::other(why.to_string())
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // One connection wakes the accept. Without one the thread is left to
        // the process's end rather than waited for.
        if UnixStream::connect(&self.socket).is_ok()
            && let Some(thread) = self.thread.take()
        {
            drop(thread.join());
        }
        drop(std::fs::remove_file(&self.socket));
    }
}

/// Why no browser was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// No `ae web` of this state root listens.
    NotRunning,
    /// Nothing was opened, or what answered did not say it was.
    Refused,
    /// A listener the app started opened nothing and printed no link.
    Quiet,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotRunning => "ae web is not running · start it with `ae web`",
            Self::Refused => "open the newest link from the ae web terminal",
            Self::Quiet => "ae web opened no browser · press W again in 10 s",
        })
    }
}

/// Ask for the web view of state root `root` in the owner's browser and say how
/// that went. Nothing is started.
pub(crate) fn open(root: &Path) -> String {
    ask(root).map_or_else(|why| why.to_string(), |()| OPENED.to_owned())
}

/// Ask the listener of `root` to open its web view in the browser.
///
/// # Errors
///
/// [`Failure`]. Only the one exact answer, followed by the end of the stream,
/// is success.
pub(crate) fn ask(root: &Path) -> Result<(), Failure> {
    // Looked at before it is held: with no `web` directory there is no
    // listener, and none is made here.
    let looked = crate::store::node_meta(&root.join("web"));
    if looked.is_err_and(|why| why.kind() == io::ErrorKind::NotFound) {
        return Err(Failure::NotRunning);
    }
    let dir = super::held(root).map_err(|_| Failure::Refused)?;
    let stream = UnixStream::connect(dir.file(SOCKET)).map_err(|why| match why.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Failure::NotRunning,
        _ => Failure::Refused,
    })?;
    // macOS refuses the limit once the peer has closed, when no read blocks.
    drop(stream.set_read_timeout(Some(ANSWER_WAIT)));
    let mut word = Vec::new();
    stream
        .take(ANSWER_CAP)
        .read_to_end(&mut word)
        .map_err(|_| Failure::Refused)?;
    if word == ANSWER_OPENED {
        Ok(())
    } else if word == ANSWER_QUIET {
        Err(Failure::Quiet)
    } else {
        Err(Failure::Refused)
    }
}

/// What the hint row says while the app starts `ae web`.
const STARTING: &str = "starting ae web…";
/// The head of every line about a start that did not come to serve.
const NOT_STARTED: &str = "ae web did not start";
/// The tmux session an app-started `ae web` runs in, on the app's server.
pub(crate) const SESSION: &str = "ae-web";
/// How long the app waits for a started `ae web` to serve its socket.
pub(crate) const READY_WAIT: Duration = Duration::from_secs(10);
/// How often the wait looks at the socket and the started process.
const READY_POLL: Duration = Duration::from_millis(50);
/// How long the busy-port check waits for a connection.
const PORT_PROBE: Duration = Duration::from_millis(300);

/// The port the app starts `ae web` on: [`super::DEFAULT_PORT`], or a
/// checkout's test seam.
pub(crate) fn app_port() -> u16 {
    crate::transport::test_web_port().unwrap_or(super::DEFAULT_PORT)
}

/// A way to start `ae web` for the app, outside the app's own process.
pub(crate) trait Starter {
    /// Start `ae web` on loopback `port`: `Err` is the start command's own
    /// error text.
    ///
    /// # Errors
    ///
    /// Why nothing was started.
    fn start(&self, port: u16) -> Result<(), String>;

    /// Whether what was started may still be running.
    fn alive(&self) -> bool;

    /// The attempt the start was given, whose reason a failed start leaves.
    fn attempt(&self) -> Option<super::Attempt> {
        None
    }
}

/// Ask for the web view of state root `root` as [`open`] does; on macOS, when
/// no `ae web` listens, first start one on `port` through `starter` and wait
/// at most `wait` for it to serve. `progress` hears the line the hint row
/// shows while that runs. The answer is one line.
pub(crate) fn open_or_start(
    root: &Path,
    port: u16,
    wait: Duration,
    starter: &dyn Starter,
    progress: &dyn Fn(&str),
) -> String {
    match ask(root) {
        Ok(()) => return OPENED.to_owned(),
        Err(Failure::NotRunning) if cfg!(target_os = "macos") => {}
        Err(why) => return why.to_string(),
    }
    if let Err(why) = preflight(root, port) {
        return format!("{NOT_STARTED}: {why}");
    }
    let before = socket_identity(root);
    progress(STARTING);
    if let Err(why) = starter.start(port) {
        return format!("{NOT_STARTED}: {}", one_line(&why));
    }
    let begun = std::time::Instant::now();
    loop {
        let now = socket_identity(root);
        if now.is_some() && now != before {
            forget_verdict(root, starter.attempt());
            return open(root);
        }
        if !starter.alive() {
            return match take_verdict(root, starter.attempt()) {
                Some(why) => format!("{NOT_STARTED}: {why}"),
                None => "ae web stopped during its start".to_owned(),
            };
        }
        if begun.elapsed() >= wait {
            let seconds = wait.as_millis().div_ceil(1000);
            return format!("ae web did not become ready in {seconds} s");
        }
        std::thread::sleep(READY_POLL);
    }
}

/// Why a start now would fail, told before anything is started: another
/// `ae web` holds the state root's lock, or something listens on `port`.
fn preflight(root: &Path, port: u16) -> Result<(), String> {
    let web = root.join("web");
    if crate::store::node_meta(&web).is_ok() {
        // Taken and let go at once, before any start: a start racing this
        // probe would refuse itself, so nothing is started while it is held.
        let probe = crate::store::lock(&web.join("lock"), Duration::ZERO);
        if probe.is_err_and(|why| why.kind() == io::ErrorKind::WouldBlock) {
            return Err("another ae web runs for this state root".to_owned());
        }
    }
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    if std::net::TcpStream::connect_timeout(&address, PORT_PROBE).is_ok() {
        return Err(format!("port {port} in use"));
    }
    Ok(())
}

/// The socket at the state root's channel path as one node: device, inode
/// and change time, or `None` when nothing is there.
fn socket_identity(root: &Path) -> Option<(u64, u64, i64, i64)> {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
    let node = crate::store::node_meta(&root.join("web").join(SOCKET)).ok()?;
    node.file_type()
        .is_socket()
        .then(|| (node.dev(), node.ino(), node.ctime(), node.ctime_nsec()))
}

/// The reason a failed start of `attempt` left, read once and removed.
fn take_verdict(root: &Path, attempt: Option<super::Attempt>) -> Option<String> {
    let attempt = attempt?;
    let dir = super::held(root).ok()?;
    let name = attempt.verdict_file();
    let bytes = dir.read(&name, super::VERDICT_CAP).ok().flatten();
    drop(dir.remove(&name));
    let text = one_line(&String::from_utf8_lossy(&bytes?));
    (!text.is_empty()).then_some(text)
}

/// Remove whatever `attempt` left, once its `ae web` serves.
fn forget_verdict(root: &Path, attempt: Option<super::Attempt>) {
    if let (Some(attempt), Ok(dir)) = (attempt, super::held(root)) {
        drop(dir.remove(&attempt.verdict_file()));
    }
}

/// The first line of `text` that holds more than blanks, trimmed, with no
/// control character, so the hint row stays one line.
fn one_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(256)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

/// The environment an app-started `ae web` is given, so it selects the app's
/// own state root, config and tmux server rather than whatever the tmux
/// server inherited. Paths and names only: no link, code or secret.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Carried {
    /// `HOME`, when the app has one.
    pub(crate) home: Option<String>,
    /// For a checkout core only: the variables it honours, each with the
    /// app's value, or `None` to unset what the server may have.
    pub(crate) checkout: Option<Vec<(&'static str, Option<String>)>>,
}

/// The variables a checkout core honours for its selection and its seams.
const CHECKOUT_CARRIED: [&str; 5] = [
    "AE_HOME",
    "CONFIG_FILE",
    "AE_TMUX_SERVER",
    "AE_TMUX_SERVER_KIND",
    "AE_TEST_WEB_OPENER",
];

impl Carried {
    /// What this app carries for state root `root`.
    pub(crate) fn of_this_app(root: &Path) -> Self {
        let shape = crate::shape::current();
        let home = crate::doors::home().map(|home| home.display().to_string());
        let checkout = shape.honours_environment().then(|| {
            let declared = crate::doors::declared_server(shape);
            let values = [
                Some(root.display().to_string()),
                crate::doors::declared_config_file(shape).map(|file| file.display().to_string()),
                declared.as_ref().map(|server| server.value.clone()),
                declared.map(|server| server.kind),
                crate::transport::test_web_opener(),
            ];
            CHECKOUT_CARRIED.into_iter().zip(values).collect()
        });
        Self { home, checkout }
    }
}

/// The command the app's tmux session runs: `/usr/bin/env` with the carried
/// environment, then `core web --from-app <attempt> --port <port>`.
pub(crate) fn start_command(
    core: &Path,
    attempt: super::Attempt,
    port: u16,
    carried: &Carried,
) -> Vec<String> {
    let mut command = vec!["/usr/bin/env".to_owned()];
    let mut set = Vec::new();
    if let Some(home) = &carried.home {
        set.push(format!("HOME={home}"));
    }
    for (name, value) in carried.checkout.iter().flatten() {
        match value {
            Some(value) => set.push(format!("{name}={value}")),
            None => command.extend(["-u".to_owned(), (*name).to_owned()]),
        }
    }
    command.extend(set);
    command.extend([
        core.display().to_string(),
        "web".to_owned(),
        super::FROM_APP.to_owned(),
        attempt.as_str().to_owned(),
        "--port".to_owned(),
        port.to_string(),
    ]);
    command
}

/// A fresh attempt: random where the system's random source answers.
pub(crate) fn new_attempt() -> super::Attempt {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0_u8; 8];
    if ring::rand::SystemRandom::new().fill(&mut bytes).is_ok() {
        return super::Attempt::of(u64::from_be_bytes(bytes));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    attempt_of(std::process::id(), nanos)
}

/// The attempt without a random source: this process and the moment, each in
/// its own half, so two apps or two moments never share one.
fn attempt_of(pid: u32, nanos: u32) -> super::Attempt {
    super::Attempt::of(u64::from(pid) << 32 | u64::from(nanos))
}

/// The app's starter: `ae web --from-app` in its own detached tmux session
/// [`SESSION`] on `server`, through the one tmux door.
pub(crate) struct TmuxStarter {
    server: crate::inventory::ServerId,
    root: PathBuf,
    attempt: super::Attempt,
    /// The session's id once it was made: the one it is judged by.
    id: std::sync::Mutex<Option<String>>,
}

impl TmuxStarter {
    /// A starter for state root `root` on `server`, with a fresh attempt.
    pub(crate) fn new(server: crate::inventory::ServerId, root: &Path) -> Self {
        Self {
            server,
            root: root.to_path_buf(),
            attempt: new_attempt(),
            id: std::sync::Mutex::new(None),
        }
    }
}

impl Starter for TmuxStarter {
    fn start(&self, port: u16) -> Result<(), String> {
        // RESOLVED, never raw: the command is direct argv, and an unresolved
        // macOS answer would hand tmux whichever link started the app.
        let core = crate::shape::resolved_exe().ok_or("ae cannot name its own binary")?;
        let command = start_command(&core, self.attempt, port, &Carried::of_this_app(&self.root));
        let work_dir = crate::doors::home()
            .map(|home| home.display().to_string())
            .unwrap_or_default();
        let (started, why) = crate::transport::run_tmux_op(&crate::session_tmux::argv(
            &self.server,
            &crate::session_tmux::Op::NewDaemonSession {
                name: SESSION,
                work_dir: &work_dir,
                command: &command,
            },
        ));
        if !started {
            return Err(why);
        }
        let id = crate::transport::observe_session_id(&self.server, SESSION);
        *self
            .id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = id;
        Ok(())
    }

    fn alive(&self) -> bool {
        let id = self
            .id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        id.is_some() && crate::transport::observe_session_id(&self.server, SESSION) == id
    }

    fn attempt(&self) -> Option<super::Attempt> {
        Some(self.attempt)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    #[test]
    fn an_opener_that_ends_well_or_stays_counts_and_any_other_does_not() {
        let run = |program: &str, args: &[&str], wait: Duration| {
            let args: Vec<_> = args.iter().map(std::ffi::OsString::from).collect();
            crate::transport::run_browser_opener(Path::new(program), &args, b"", wait)
        };
        let long = Duration::from_secs(20);
        assert!(run("/usr/bin/true", &[], long).is_ok());
        assert!(run("/usr/bin/false", &[], long).is_err());
        assert!(run("/no/such/opener", &[], long).is_err());
        let started = Instant::now();
        assert!(run("/bin/sleep", &["3"], Duration::from_millis(100)).is_ok());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "an opener that stays is not waited for"
        );
    }

    /// A state root of these tests with a private `web` directory.
    struct Root(std::path::PathBuf);

    impl Root {
        fn new(tag: &str) -> Self {
            use std::os::unix::fs::DirBuilderExt as _;
            let root = std::env::temp_dir().join(format!("ae-ll-{tag}-{}", std::process::id()));
            drop(std::fs::remove_dir_all(&root));
            std::fs::create_dir_all(&root).unwrap_or_else(|why| panic!("root: {why}"));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(root.join("web"))
                .unwrap_or_else(|why| panic!("web: {why}"));
            Self(root)
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }

    /// A listener on the root's socket that answers `asks` asks with `word`
    /// and ends: joined, it says how many it answered.
    fn answering(root: &Path, word: &'static [u8], asks: usize) -> std::thread::JoinHandle<usize> {
        use std::io::Write as _;
        let listener = std::os::unix::net::UnixListener::bind(root.join("web").join(super::SOCKET))
            .unwrap_or_else(|why| panic!("socket: {why}"));
        std::thread::spawn(move || {
            let mut answered = 0;
            for client in listener.incoming().take(asks) {
                let Ok(mut client) = client else { break };
                drop(client.write_all(word));
                answered += 1;
            }
            answered
        })
    }

    /// The asks a stub answered, once it ended.
    fn answered(stub: std::thread::JoinHandle<usize>) -> usize {
        stub.join()
            .unwrap_or_else(|_| panic!("the socket stub panicked"))
    }

    /// A starter that counts its starts and does what `on_start` says.
    struct Fake<F: Fn(u16)> {
        starts: std::cell::Cell<u32>,
        on_start: F,
        alive: bool,
        attempt: Option<crate::web::Attempt>,
    }

    impl<F: Fn(u16)> super::Starter for Fake<F> {
        fn start(&self, port: u16) -> Result<(), String> {
            self.starts.set(self.starts.get() + 1);
            (self.on_start)(port);
            Ok(())
        }

        fn alive(&self) -> bool {
            self.alive
        }

        fn attempt(&self) -> Option<crate::web::Attempt> {
            self.attempt
        }
    }

    fn fake<F: Fn(u16)>(on_start: F, alive: bool) -> Fake<F> {
        Fake {
            starts: std::cell::Cell::new(0),
            on_start,
            alive,
            attempt: None,
        }
    }

    /// A loopback port nothing listens on (tcpmux), so the busy-port check
    /// passes: these fakes never bind it.
    fn free_port() -> u16 {
        1
    }

    #[test]
    fn a_running_listener_is_reused_and_nothing_is_started() {
        let root = Root::new("reuse");
        let stub = answering(&root.0, b"opened\n", 1);
        let starter = fake(|_| {}, true);
        let heard = std::cell::RefCell::new(Vec::new());
        let line = super::open_or_start(
            &root.0,
            free_port(),
            Duration::from_secs(2),
            &starter,
            &|line| {
                heard.borrow_mut().push(line.to_owned());
            },
        );
        assert_eq!(line, "ae web opened in your browser");
        assert_eq!(
            starter.starts.get(),
            0,
            "a running ae web is never started again"
        );
        assert!(heard.borrow().is_empty(), "no progress without a start");
        assert_eq!(
            answered(stub),
            1,
            "one ask, answered by the running listener"
        );
    }

    #[test]
    fn a_quiet_refusal_says_press_w_again_and_starts_nothing() {
        let root = Root::new("quiet");
        let stub = answering(&root.0, b"quiet\n", 2);
        assert_eq!(super::ask(&root.0), Err(super::Failure::Quiet));
        let starter = fake(|_| {}, true);
        let line = super::open_or_start(
            &root.0,
            free_port(),
            Duration::from_secs(2),
            &starter,
            &|_| {},
        );
        assert_eq!(line, "ae web opened no browser · press W again in 10 s");
        assert_eq!(starter.starts.get(), 0);
        assert_eq!(answered(stub), 2);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_started_listener_is_asked_once_its_socket_appears() {
        let root = Root::new("ready");
        let dir = root.0.clone();
        let stub = std::cell::RefCell::new(None);
        let starter = fake(
            |_| {
                stub.replace(Some(answering(&dir, b"opened\n", 1)));
            },
            true,
        );
        let heard = std::cell::RefCell::new(Vec::new());
        let line = super::open_or_start(
            &root.0,
            free_port(),
            Duration::from_secs(5),
            &starter,
            &|line| {
                heard.borrow_mut().push(line.to_owned());
            },
        );
        assert_eq!(line, "ae web opened in your browser");
        assert_eq!(starter.starts.get(), 1);
        assert_eq!(*heard.borrow(), ["starting ae web…"]);
        let stub = stub
            .take()
            .unwrap_or_else(|| panic!("the fake start made no socket"));
        assert_eq!(
            answered(stub),
            1,
            "asked exactly once, after the socket appeared"
        );
    }

    /// A listener that binds a moment after its start is still waited for and
    /// asked, and the reason an earlier run of this attempt left is removed.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_socket_that_appears_after_some_polls_is_asked_and_clears_the_reason() {
        let root = Root::new("late");
        let mine = crate::web::Attempt::of(0x1a7e);
        let dir = crate::store::private::PrivateDir::open(&root.0, "web")
            .unwrap_or_else(|why| panic!("held: {why}"));
        dir.publish(&mine.verdict_file(), b"left from before")
            .unwrap_or_else(|why| panic!("verdict: {why}"));
        let late = root.0.clone();
        let stub = std::cell::RefCell::new(None);
        let mut starter = fake(
            |_| {
                let late = late.clone();
                stub.replace(Some(std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(300));
                    answered(answering(&late, b"opened\n", 1))
                })));
            },
            true,
        );
        starter.attempt = Some(mine);
        let line = super::open_or_start(
            &root.0,
            free_port(),
            Duration::from_secs(5),
            &starter,
            &|_| {},
        );
        assert_eq!(line, "ae web opened in your browser");
        let stub = stub
            .take()
            .unwrap_or_else(|| panic!("the fake start made no socket"));
        assert_eq!(stub.join().ok(), Some(1), "asked once, once it listened");
        assert_eq!(
            dir.read(&mine.verdict_file(), 512).ok().flatten(),
            None,
            "a served attempt leaves no reason behind"
        );
    }

    /// The socket of an `ae web` that died is no sign of the new one: its
    /// removal during the start is not readiness, and the wait runs out.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_stale_socket_removed_during_the_start_is_not_taken_as_ready() {
        let root = Root::new("stale");
        let socket = root.0.join("web").join(super::SOCKET);
        drop(
            std::os::unix::net::UnixListener::bind(&socket)
                .unwrap_or_else(|why| panic!("stale socket: {why}")),
        );
        let starter = fake(
            |_| {
                std::fs::remove_file(&socket).unwrap_or_else(|why| panic!("remove: {why}"));
            },
            true,
        );
        let line = super::open_or_start(
            &root.0,
            free_port(),
            Duration::from_millis(300),
            &starter,
            &|_| {},
        );
        assert_eq!(line, "ae web did not become ready in 1 s");
        assert_eq!(starter.starts.get(), 1);
    }

    #[test]
    fn an_attempt_without_a_random_source_keeps_the_process_and_the_moment_apart() {
        assert_eq!(super::attempt_of(1, 2).as_str(), "0000000100000002");
        assert_eq!(
            super::attempt_of(0xffff_ffff, 0xffff_ffff).as_str(),
            "ffffffffffffffff"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_start_that_ends_tells_its_own_attempts_reason_and_no_other() {
        let root = Root::new("verdict");
        let mine = crate::web::Attempt::of(0xfeed);
        let other = crate::web::Attempt::of(0xbeef);
        let dir = crate::store::private::PrivateDir::open(&root.0, "web")
            .unwrap_or_else(|why| panic!("held: {why}"));
        dir.publish(&other.verdict_file(), b"an older start")
            .unwrap_or_else(|why| panic!("other: {why}"));
        let mut starter = fake(|_| {}, false);
        starter.attempt = Some(mine);
        let line = super::open_or_start(
            &root.0,
            free_port(),
            Duration::from_secs(2),
            &starter,
            &|_| {},
        );
        assert_eq!(
            line, "ae web stopped during its start",
            "another attempt's reason is not read"
        );
        dir.publish(&mine.verdict_file(), b"port 9 in use; not starting\n")
            .unwrap_or_else(|why| panic!("mine: {why}"));
        let line = super::open_or_start(
            &root.0,
            free_port(),
            Duration::from_secs(2),
            &starter,
            &|_| {},
        );
        assert_eq!(line, "ae web did not start: port 9 in use; not starting");
        assert_eq!(
            dir.read(&mine.verdict_file(), 512).ok().flatten(),
            None,
            "the reason is read once and removed"
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn linux_starts_nothing_and_keeps_the_start_hint() {
        let root = Root::new("linux");
        let starter = fake(|_| {}, true);
        let line = super::open_or_start(
            &root.0,
            free_port(),
            Duration::from_secs(2),
            &starter,
            &|_| {},
        );
        assert_eq!(line, "ae web is not running · start it with `ae web`");
        assert_eq!(starter.starts.get(), 0);
    }

    #[test]
    fn the_start_command_carries_paths_and_the_attempt_and_never_a_link() {
        let attempt = crate::web::Attempt::of(0x0123_4567_89ab_cdef);
        let carried = super::Carried {
            home: Some("/h".to_owned()),
            checkout: Some(vec![
                ("AE_HOME", Some("/h/.ae-dev".to_owned())),
                ("CONFIG_FILE", None),
                ("AE_TEST_WEB_OPENER", Some("/h/opener".to_owned())),
            ]),
        };
        let command = super::start_command(Path::new("/core/ae"), attempt, 7480, &carried);
        assert_eq!(
            command,
            [
                "/usr/bin/env",
                "-u",
                "CONFIG_FILE",
                "HOME=/h",
                "AE_HOME=/h/.ae-dev",
                "AE_TEST_WEB_OPENER=/h/opener",
                "/core/ae",
                "web",
                "--from-app",
                "0123456789abcdef",
                "--port",
                "7480",
            ]
        );
        let published = super::Carried {
            home: Some("/h".to_owned()),
            checkout: None,
        };
        let command = super::start_command(Path::new("/core/ae"), attempt, 7481, &published);
        assert_eq!(
            command,
            [
                "/usr/bin/env",
                "HOME=/h",
                "/core/ae",
                "web",
                "--from-app",
                "0123456789abcdef",
                "--port",
                "7481"
            ]
        );
        assert!(
            command
                .iter()
                .all(|word| !word.contains("#c=") && !word.contains("http"))
        );
    }

    #[test]
    fn a_reason_is_one_clean_line() {
        assert_eq!(super::one_line("\n  first\tline \nsecond"), "first line");
        assert_eq!(super::one_line(""), "");
    }
}
