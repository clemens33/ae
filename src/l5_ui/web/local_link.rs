//! The app's way to a signed-in browser: a socket in the state root's private
//! `web` directory, on which the running `ae web` answers each connection with
//! a link that carries a one-time code of its own, and the one hand-over of
//! that link to the operating system's browser opener.
//!
//! The code never reaches an argument list, a journal or a terminal. The
//! directory is mode 0700, so no other user reaches the socket, and the socket
//! is mode 0600. On macOS the link goes to `osascript` on its standard input.
//! On Linux `xdg-open` takes an argument, so it gets the path of a 0600 page
//! in that directory which sends the browser on.

use std::ffi::OsString;
use std::fs::{File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use super::auth::is_hex;
use super::server::Running;
use crate::store::private::PrivateDir;

/// The socket's name in the `web` directory.
const SOCKET: &str = "link.sock";
/// How long either end waits on the other.
const WAIT: Duration = Duration::from_secs(2);
/// The most of a reply that is read: a link line is far shorter.
const REPLY_CAP: u64 = 128;
/// The redirect pages that may stand at once: few enough to be named one by
/// one, so none is ever looked for.
const PAGES: usize = 64;
/// How long a redirect page stays for the browser to read it.
const PAGE_LIFE: Duration = Duration::from_mins(1);
/// A page this old was left by a launch that ended before it removed it.
const PAGE_STALE: Duration = Duration::from_mins(2);
/// The lock beside the pages. A page is made or removed only under it, so no
/// process removes a page another one has just made under the same name.
const PAGE_LOCK: &str = "open.lock";
/// How long the opener is waited for.
const OPENER_WAIT: Duration = Duration::from_secs(5);
/// What the hint row says once a browser was handed the link.
const OPENED: &str = "ae web opened in your browser";

/// The channel while it is served; dropping it stops it and removes it.
pub(crate) struct Serving {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Serve `running`'s links on a socket in `dir`. The caller holds the state
/// root's web lock, so a socket already there is a leftover and goes, as the
/// redirect pages left by ended launches do.
///
/// # Errors
///
/// When the leftover socket cannot be removed, the socket cannot be bound or
/// made private (a path too long for a socket address among them), the
/// directory is no longer the one held, or no thread starts.
pub(crate) fn serve(dir: &PrivateDir, running: Arc<Running>) -> io::Result<Serving> {
    if let Ok(_held) = pages_held(&dir.file(SOCKET)) {
        sweep(dir);
    }
    dir.remove(SOCKET).map_err(|why| said(&why))?;
    let socket = dir.file(SOCKET);
    let listener = UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
    dir.prove().map_err(|why| said(&why))?;
    let stop = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&stop);
    let thread = std::thread::Builder::new()
        .name("ae-web-link".to_owned())
        .spawn(move || hand_out(&listener, &running, &seen))?;
    Ok(Serving {
        socket,
        stop,
        thread: Some(thread),
    })
}

/// One link per connection, until the channel stops.
fn hand_out(listener: &UnixListener, running: &Running, stop: &AtomicBool) {
    for client in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut client) = client else {
            // A failed accept, as with no descriptor left, must not spin.
            std::thread::sleep(WAIT);
            continue;
        };
        if let Some(link) = running.app_link() {
            // macOS refuses the limit once the peer is gone, when the write
            // cannot block either.
            drop(client.set_write_timeout(Some(WAIT)));
            drop(client.write_all(format!("{link}\n").as_bytes()));
        }
    }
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

/// Why no browser was opened. Its words carry nothing of any link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// No `ae web` of this state root listens.
    NotRunning,
    /// Something is there and it gave no usable link.
    NoLink,
    /// The link reached no browser.
    NotOpened,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotRunning => "ae web is not running · start it with `ae web`",
            Self::NoLink => "ae web gave no link",
            Self::NotOpened => "ae web: no browser opened",
        })
    }
}

/// Open the web view of state root `root` in the owner's browser, signed in,
/// and say how that went. Nothing is started.
pub(crate) fn open(root: &Path) -> String {
    let opened = open_with(root, |program, args, stdin| {
        crate::transport::run_browser_opener(program, args, stdin, OPENER_WAIT)
    });
    opened.map_or_else(|why| why.to_string(), |()| OPENED.to_owned())
}

/// Ask the listener of `root` for a link and call `opener` with the program,
/// arguments and standard input that open it on this operating system.
///
/// # Errors
///
/// [`Failure`]. The opener is called only for a link of the one exact form.
pub(crate) fn open_with(
    root: &Path,
    opener: impl FnOnce(&Path, &[OsString], &[u8]) -> io::Result<()>,
) -> Result<(), Failure> {
    // Looked at before it is held: with no `web` directory there is no
    // listener, and none is made here.
    let looked = crate::store::node_meta(&root.join("web"));
    if looked.is_err_and(|why| why.kind() == io::ErrorKind::NotFound) {
        return Err(Failure::NotRunning);
    }
    let dir = super::held(root).map_err(|_| Failure::NoLink)?;
    let link = ask(&dir)?;
    if cfg!(target_os = "macos") {
        let script = format!("open location \"{link}\"\n");
        let program = Path::new("/usr/bin/osascript");
        return opener(program, &[OsString::from("-")], script.as_bytes())
            .map_err(|_| Failure::NotOpened);
    }
    let page = Page::new(&dir, redirect(&link).as_bytes()).map_err(|_| Failure::NotOpened)?;
    let program = Path::new("/usr/bin/xdg-open");
    let argument = page.path.clone().into_os_string();
    if opener(program, &[argument], b"").is_err() {
        page.remove();
        return Err(Failure::NotOpened);
    }
    page.remove_after(PAGE_LIFE);
    Ok(())
}

/// The one link the listener in `dir` answers a connection with.
fn ask(dir: &PrivateDir) -> Result<String, Failure> {
    let stream = UnixStream::connect(dir.file(SOCKET)).map_err(|why| match why.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Failure::NotRunning,
        _ => Failure::NoLink,
    })?;
    // macOS refuses the limit once the peer has closed, when no read blocks.
    drop(stream.set_read_timeout(Some(WAIT)));
    let mut reply = Vec::new();
    stream
        .take(REPLY_CAP)
        .read_to_end(&mut reply)
        .map_err(|_| Failure::NoLink)?;
    link_in(&reply).map(str::to_owned).ok_or(Failure::NoLink)
}

/// The link in a reply that is exactly one sign-in link of this machine and a
/// newline.
fn link_in(reply: &[u8]) -> Option<&str> {
    let line = std::str::from_utf8(reply).ok()?.strip_suffix('\n')?;
    let (port, code) = line.strip_prefix("http://127.0.0.1:")?.split_once("/#c=")?;
    let digits = port.bytes().all(|byte| byte.is_ascii_digit());
    let listens = port.parse::<u16>().is_ok_and(|port| port != 0);
    (digits && listens && is_hex(code, 32)).then_some(line)
}

/// The name of redirect page `turn`.
fn page_name(turn: usize) -> String {
    format!("open-{turn}.html")
}

/// A failed step of the private directory, as an I/O error.
fn said(why: &crate::store::private::Failed) -> io::Error {
    io::Error::other(why.to_string())
}

/// What tells a page from a later one under the same name.
fn made(node: &Metadata) -> (u64, i64, i64) {
    (node.ino(), node.mtime(), node.mtime_nsec())
}

/// The lock of the pages beside `file`, held until it is dropped.
fn pages_held(file: &Path) -> io::Result<File> {
    crate::store::lock(&file.with_file_name(PAGE_LOCK), WAIT)
}

/// Remove the pages whose launches ended without removing them. The caller
/// holds the pages' lock.
fn sweep(dir: &PrivateDir) {
    for name in (0..PAGES).map(page_name) {
        let written = crate::store::node_meta(&dir.file(&name)).and_then(|node| node.modified());
        if written.is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= PAGE_STALE)) {
            drop(dir.remove(&name));
        }
    }
}

/// The redirect page of one launch.
struct Page {
    path: PathBuf,
    made: (u64, i64, i64),
}

impl Page {
    /// A page holding `bytes` under the first name no page stands under,
    /// created and never replaced, mode 0600: no other launch writes it or is
    /// handed its path while it stands.
    fn new(dir: &PrivateDir, bytes: &[u8]) -> io::Result<Self> {
        dir.prove().map_err(|why| said(&why))?;
        let _held = pages_held(&dir.file(PAGE_LOCK))?;
        sweep(dir);
        for turn in 0..PAGES {
            let path = dir.file(&page_name(turn));
            let created = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path);
            let mut file = match created {
                Ok(file) => file,
                Err(why) if why.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(why) => return Err(why),
            };
            let written = file
                .set_permissions(Permissions::from_mode(0o600))
                .and_then(|()| file.write_all(bytes))
                .and_then(|()| file.metadata());
            return match written {
                Ok(node) => Ok(Self {
                    made: made(&node),
                    path,
                }),
                Err(why) => {
                    drop(std::fs::remove_file(&path));
                    Err(why)
                }
            };
        }
        Err(io::Error::other("every redirect page is in use"))
    }

    /// Remove this launch's page. One made since under the same name is
    /// another launch's and stays.
    fn remove(&self) {
        let Ok(_held) = pages_held(&self.path) else {
            return;
        };
        if crate::store::node_meta(&self.path).is_ok_and(|node| made(&node) == self.made) {
            drop(std::fs::remove_file(&self.path));
        }
    }

    /// Remove the page after `life`, the time the browser has to read it. A
    /// process that ends sooner leaves it for a later sweep.
    fn remove_after(self, life: Duration) {
        drop(
            std::thread::Builder::new()
                .name("ae-app-web-page".to_owned())
                .spawn(move || {
                    std::thread::sleep(life);
                    self.remove();
                }),
        );
    }
}

/// A page that sends the browser to `link`, which [`link_in`] has proven to
/// hold nothing that HTML reads.
fn redirect(link: &str) -> String {
    format!(
        "<!doctype html>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"refresh\" content=\"0;url={link}\">\n\
         <title>ae web</title>\n<a href=\"{link}\">open ae web</a>\n"
    )
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime};

    use super::{PAGE_LOCK, PAGE_STALE, PAGES, Page, link_in, redirect, sweep};
    use crate::store::private::PrivateDir;

    const CODE: &str = "0123456789abcdef0123456789abcdef";

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let name = format!("ae-link-{tag}-{}", std::process::id());
            let root = std::env::temp_dir().join(name);
            std::fs::create_dir_all(root.join("web")).expect("scratch web directory");
            Self(root)
        }

        fn web(&self) -> PrivateDir {
            PrivateDir::open(&self.0, "web").expect("held scratch directory")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }

    fn stands(page: &std::path::Path) -> bool {
        crate::store::node_meta(page).is_ok()
    }

    fn aged(page: &std::path::Path, age: Duration) {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(page)
            .expect("the page");
        let then = SystemTime::now().checked_sub(age).expect("an earlier time");
        file.set_modified(then).expect("an older page");
    }

    #[test]
    fn a_page_goes_once_its_time_is_up() {
        let scratch = Scratch::new("after");
        let dir = scratch.web();
        let page = Page::new(&dir, b"link").expect("a page");
        let path = page.path.clone();
        page.remove_after(Duration::from_millis(20));
        let end = Instant::now() + Duration::from_secs(10);
        while stands(&path) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!stands(&path), "the page with the link stayed");
    }

    #[test]
    fn each_launch_has_a_page_of_its_own_and_removes_only_that_one() {
        let scratch = Scratch::new("own");
        let dir = scratch.web();
        let first = Page::new(&dir, b"first").expect("first page");
        let second = Page::new(&dir, b"second").expect("second page");
        assert_ne!(first.path, second.path);
        // The later page under the first one's name is not the first launch's.
        let stale = Page {
            path: first.path.clone(),
            made: second.made,
        };
        stale.remove();
        assert!(stands(&first.path) && stands(&second.path));
        first.remove();
        assert!(!stands(&first.path) && stands(&second.path));
    }

    #[test]
    fn a_sweep_takes_only_the_pages_ended_launches_left() {
        let scratch = Scratch::new("sweep");
        let dir = scratch.web();
        let left = Page::new(&dir, b"left").expect("first page");
        let live = Page::new(&dir, b"live").expect("second page");
        aged(&left.path, PAGE_STALE);
        aged(&live.path, Duration::from_secs(90));
        sweep(&dir);
        assert!(!stands(&left.path), "a stale page goes");
        assert!(
            stands(&live.path),
            "a page the browser may still read stays"
        );
    }

    #[test]
    fn a_page_is_made_or_removed_only_under_the_pages_lock() {
        let scratch = Scratch::new("lock");
        let dir = scratch.web();
        let page = Page::new(&dir, b"page").expect("a page");
        let other = crate::store::lock(&dir.file(PAGE_LOCK), Duration::ZERO).expect("the lock");
        assert!(Page::new(&dir, b"second").is_err(), "no page is made");
        page.remove();
        assert!(stands(&page.path), "no page is removed");
        drop(other);
        page.remove();
        assert!(!stands(&page.path));
    }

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

    #[test]
    fn the_pages_that_may_stand_at_once_are_bounded() {
        let scratch = Scratch::new("full");
        let dir = scratch.web();
        for _ in 0..PAGES {
            Page::new(&dir, b"page").expect("a free name");
        }
        assert!(Page::new(&dir, b"page").is_err());
    }

    #[test]
    fn only_one_loopback_link_with_a_whole_code_is_a_link() {
        let link = format!("http://127.0.0.1:7480/#c={CODE}");
        assert_eq!(link_in(format!("{link}\n").as_bytes()), Some(link.as_str()));
        for reply in [
            link.clone(),
            format!("{link}\n\n"),
            format!("{link} \n"),
            format!("https://127.0.0.1:7480/#c={CODE}\n"),
            format!("http://localhost:7480/#c={CODE}\n"),
            format!("http://127.0.0.1:0/#c={CODE}\n"),
            format!("http://127.0.0.1:/#c={CODE}\n"),
            format!("http://127.0.0.1:+80/#c={CODE}\n"),
            format!("http://127.0.0.1:65536/#c={CODE}\n"),
            format!("http://127.0.0.1:7480/x#c={CODE}\n"),
            format!("http://127.0.0.1:7480/#c={}\n", &CODE[1..]),
            format!("http://127.0.0.1:7480/#c={}\n", CODE.to_uppercase()),
        ] {
            assert_eq!(link_in(reply.as_bytes()), None, "{reply:?}");
        }
    }

    #[test]
    fn the_redirect_page_sends_the_browser_to_the_link() {
        let link = format!("http://127.0.0.1:7480/#c={CODE}");
        let page = redirect(&link);
        assert!(
            page.contains(&format!("content=\"0;url={link}\"")),
            "{page}"
        );
        assert!(page.contains(&format!("href=\"{link}\"")), "{page}");
    }
}
