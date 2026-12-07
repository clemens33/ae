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
/// opener where it has one that may be handed a link.
///
/// # Errors
///
/// As [`serve_with`].
pub(crate) fn serve(dir: &PrivateDir, running: Arc<Running>) -> io::Result<Serving> {
    serve_with(
        dir,
        running,
        cfg!(target_os = "macos").then_some(system_opener),
    )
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
    dir.remove(SOCKET).map_err(|why| said(&why))?;
    let socket = dir.file(SOCKET);
    let listener = UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
    dir.prove().map_err(|why| said(&why))?;
    let stop = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&stop);
    let thread = std::thread::Builder::new()
        .name("ae-web-link".to_owned())
        .spawn(move || answer(&listener, &running, opener.as_ref(), &seen))?;
    Ok(Serving {
        socket,
        stop,
        thread: Some(thread),
    })
}

/// One answer per connection, until the channel stops. Asks are answered one at
/// a time, so two openers never run at once. Whatever is not opened leaves the
/// owner a link in the listener's terminal, under that link's own limits.
fn answer<F>(listener: &UnixListener, running: &Running, opener: Option<&F>, stop: &AtomicBool)
where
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
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotRunning => "ae web is not running · start it with `ae web`",
            Self::Refused => "open the newest link from the ae web terminal",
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
    } else {
        Err(Failure::Refused)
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
}
