//! The one listener of `ae web`: 127.0.0.1 only, one acceptor, a bounded
//! queue and a fixed pool of read workers, each request and each response
//! under its own monotonic deadline.
//!
//! The acceptor never reads: it queues a connection or, with the queue full,
//! writes the 503 itself. A worker reads one request under [`REQUEST_LIFE`],
//! answers it under [`RESPONSE_LIFE`] and closes; a slow client costs at most
//! one worker for that long.

use std::io::{self, Read as _, Write as _};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ring::rand::{SecureRandom as _, SystemRandom};

use super::assets;
use super::auth::{self, Auth};
use super::clock::Clock;
use super::files;
use super::http::{self, Csp, Head, Method, Parsed, Response};
use super::paste::Pastes;
use super::send::{self, Epoch, Sending, Sends};
use super::sessions::{self, Commit, Record};
use super::state::{self, Source};
use crate::json::Value;
use crate::time::Timestamp;

/// The read workers.
pub const WORKERS: usize = 4;
/// The connections the acceptor queues while every worker is busy.
pub const QUEUE: usize = 16;
/// The whole time a request may take to arrive, from its worker's take.
pub const REQUEST_LIFE: Duration = Duration::from_secs(10);
/// The whole time a response may take to leave, from its first write.
pub const RESPONSE_LIFE: Duration = Duration::from_secs(10);
/// The longest single socket wait, so the clock is asked at least this often.
const POLL: Duration = Duration::from_secs(1);
/// How often a shutdown looks whether its wake ended the acceptor, and for how
/// many looks, before it wakes again.
const WAKE_LOOK: Duration = Duration::from_millis(5);
const WAKE_LOOKS: usize = 40;
/// The bytes one write hands the socket.
const CHUNK: usize = 16 * 1024;
/// The longest wait for each drain read of a lingering close.
const LINGER_POLL: Duration = Duration::from_millis(250);
/// The most drain reads of a lingering close.
const LINGER_READS: usize = 8;
/// The least time between two fresh links printed for pages without a session.
pub const LINK_GAP: Duration = Duration::from_secs(10);
/// The listener seconds between two writes of the session record file that
/// only move the uses. A restart ends a session at most 5 minutes early, so
/// this leaves room for the rounding of the stamps.
pub const CHECKPOINT: Duration = Duration::from_secs(290);
/// The least time between two tries to write the record file after one failed.
const RETRY: Duration = Duration::from_secs(10);
/// The refusal words of a code whose session could not be recorded.
const UNRECORDED: &str = "the sign-in cannot be recorded, retry";
/// The refusal words a page without a session shows.
pub const NO_SESSION: &str = "no session: open the newest link from ae web";

/// What the server saw, told to a [`Probe`] at the moment it happens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// The acceptor took a connection.
    Accepted,
    /// The acceptor queued it; `depth` connections now wait.
    Queued {
        /// The connections waiting, this one included.
        depth: usize,
    },
    /// The queue was full: the acceptor wrote the 503 itself.
    Refused503 {
        /// The connections waiting in the queue.
        depth: usize,
        /// The read workers busy with a connection.
        busy: usize,
    },
    /// Worker `worker` took a queued connection.
    Taken {
        /// The worker's index.
        worker: usize,
    },
    /// The first bytes of the request arrived.
    FirstByte {
        /// The worker's index.
        worker: usize,
    },
    /// A later read landed; `bytes` arrived on this connection in all.
    ReadProgress {
        /// The worker's index.
        worker: usize,
        /// The bytes received on this connection so far.
        bytes: usize,
    },
    /// The connection was cut before an answer.
    Cut {
        /// The worker's index.
        worker: usize,
        /// Why.
        why: Cut,
    },
    /// An answer left whole.
    Answered {
        /// The worker's index.
        worker: usize,
        /// Its status.
        status: u16,
    },
}

/// Why a connection was cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// The request did not arrive whole within [`REQUEST_LIFE`].
    RequestDeadline,
    /// The response did not leave whole within [`RESPONSE_LIFE`].
    ResponseDeadline,
    /// The peer closed or the socket failed.
    Closed,
}

/// Who hears what the server saw: a test orders its steps by it.
pub trait Probe: Send + Sync {
    /// The server saw `seen`.
    fn saw(&self, seen: Seen);
}

/// The probe of a server nobody watches.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoProbe;

impl Probe for NoProbe {
    fn saw(&self, _seen: Seen) {}
}

/// The least time between two lines about refused connections.
pub const NOTE_GAP: Duration = Duration::from_secs(10);
/// The words of the 503 the acceptor writes while its queue is full.
const OVERLOADED: &str = "ae web is overloaded";

/// The line the listener writes on its own terminal when the acceptor refuses a
/// connection for a full queue, at most one per [`NOTE_GAP`]: the time, how
/// many connections wait and how many read workers are busy. The refusal
/// itself leaves no other trace, so without this line a stall that ended
/// before anyone looked could not be told from a listener that never stalled.
pub struct RefusalNote {
    clock: Arc<dyn Clock>,
    note: Arc<dyn Fn(&str) + Send + Sync>,
    last: Mutex<Option<Instant>>,
}

impl RefusalNote {
    /// A note that tells `note` the lines, timed by `clock`.
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>, note: Arc<dyn Fn(&str) + Send + Sync>) -> Self {
        Self {
            clock,
            note,
            last: Mutex::new(None),
        }
    }
}

impl Probe for RefusalNote {
    fn saw(&self, seen: Seen) {
        let Seen::Refused503 { depth, busy } = seen else {
            return;
        };
        let now = self.clock.now();
        {
            let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
            if last.is_some_and(|at| now.saturating_duration_since(at) < NOTE_GAP) {
                return;
            }
            *last = Some(now);
        }
        let at = Timestamp::from_epoch(self.clock.epoch());
        (self.note)(&format!(
            "ae web: refused a connection at {at}: {depth} waiting, {busy} of {WORKERS} workers busy"
        ));
    }
}

/// How to start a server.
pub struct Options {
    /// The port; 0 asks the system for a free one.
    pub port: u16,
    /// The clock every deadline and expiry reads.
    pub clock: Arc<dyn Clock>,
    /// What `/api/state` shows.
    pub source: Arc<dyn Source>,
    /// Who hears what the server saw.
    pub probe: Arc<dyn Probe>,
    /// Where a fresh link line goes: the terminal `ae web` runs in.
    pub links: Arc<dyn Fn(&str) + Send + Sync>,
    /// The core version `/api/state` names.
    pub version: String,
}

/// Why a server did not start.
#[derive(Debug)]
pub enum StartError {
    /// Something listens on the port already.
    Busy(u16),
    /// The bind failed otherwise.
    Bind(String),
    /// The system's random source failed.
    Random,
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy(port) => write!(f, "port {port} in use; not starting"),
            Self::Bind(why) => write!(f, "cannot listen: {why}"),
            Self::Random => f.write_str("the system random source failed"),
        }
    }
}

/// A running server.
pub struct Running {
    addr: SocketAddr,
    link: String,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    sending: Option<Arc<Sending>>,
    shared: Arc<Shared>,
}

/// What a [`Running::follow`] that returned did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Followed {
    /// A send waits or is paused (admission was never closed), or the carry in
    /// flight did not end within the wait: nothing was replaced and sends are
    /// admitted.
    Busy,
    /// The exec failed, and why: sends are admitted again.
    Failed(String),
}

/// The sign-in link of the listener on `port` for `code`.
fn link_of(port: u16, code: &str) -> String {
    format!("http://127.0.0.1:{port}/#c={code}")
}

impl Running {
    /// Where it listens.
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The link with the code minted at start.
    #[must_use]
    pub fn link(&self) -> String {
        self.link.clone()
    }

    /// A link with a code of its own for the browser the listener opens, good
    /// for one exchange within the same time as the code printed at start.
    /// `None` within [`LINK_GAP`] of the one before, or when the random source
    /// failed.
    pub(crate) fn app_link(&self) -> Option<String> {
        let code = self.shared.mint_app()?;
        Some(link_of(self.addr.port(), &code))
    }

    /// Print a fresh link in the listener's terminal, under the same limits as
    /// for a page that has no session.
    pub(crate) fn print_fresh_link(&self) {
        self.shared.fresh_link();
    }

    /// Replace this process with `argv` once no send is queued, paused or
    /// carrying. A send that waits or is paused answers [`Followed::Busy`] at
    /// once and admission stays open, so a seat that stays busy never turns
    /// new posts away. With only a carry in flight, close send admission (a
    /// send while closed is 503) and wait at most `wait` for it to end. Returns
    /// only when it did not: the sends still in flight, or the exec's error;
    /// admission is open again either way.
    #[must_use]
    pub fn follow(&self, argv: &[String], wait: Duration) -> Followed {
        let Some(sending) = &self.sending else {
            return Followed::Failed("this listener sends nothing".to_owned());
        };
        if !sending.drain(wait) {
            sending.reopen();
            return Followed::Busy;
        }
        // Try to record the uses as of now before the process is replaced. The
        // lock is not held through the exec, which a reader would wait for: a
        // sign-in or use in that gap may be lost, but none regains authority.
        {
            let (mut auth, at) = self.shared.locked_now();
            self.shared.record_uses(&mut auth, at);
        }
        let why = sending.exec(argv);
        sending.reopen();
        Followed::Failed(why.to_string())
    }

    /// Stop accepting, let every worker finish and join every thread. The
    /// listener's key and codes end with it; kept sessions stay on disk.
    pub fn shutdown(self) {
        let mut workers = self.threads;
        // A successful start puts the acceptor last.
        if let Some(acceptor) = workers.pop() {
            shutdown_with(&self.stop, acceptor, workers, |_| {
                drop(TcpStream::connect_timeout(&self.addr, POLL));
            });
        }
    }
}

/// Set `stop`, wake `acceptor` out of its accept until it has ended, and join
/// every thread. One wake is no proof: a connect can be refused or lost while
/// the acceptor still waits, so each wake is followed by a short look and, if
/// the acceptor has not ended, by another one. The workers end once it is gone.
fn shutdown_with(
    stop: &AtomicBool,
    acceptor: JoinHandle<()>,
    workers: Vec<JoinHandle<()>>,
    mut wake: impl FnMut(&JoinHandle<()>),
) {
    stop.store(true, Ordering::SeqCst);
    while !acceptor.is_finished() {
        wake(&acceptor);
        for _ in 0..WAKE_LOOKS {
            if acceptor.is_finished() {
                break;
            }
            std::thread::sleep(WAKE_LOOK);
        }
    }
    drop(acceptor.join());
    for thread in workers {
        drop(thread.join());
    }
}

/// One reading of both clocks ([`Shared::locked_now`]).
#[derive(Debug, Clone, Copy)]
struct Moment {
    /// The wall-clock second, for what is recorded.
    wall: u64,
    /// The monotonic now, for every expiry.
    now: Instant,
}

/// What every thread of one server shares.
struct Shared {
    port: u16,
    clock: Arc<dyn Clock>,
    source: Arc<dyn Source>,
    probe: Arc<dyn Probe>,
    links: Arc<dyn Fn(&str) + Send + Sync>,
    version: String,
    auth: Mutex<Auth>,
    /// The record file of the sessions, when this listener keeps them. Written
    /// only under the auth lock.
    kept: Option<sessions::Store>,
    /// When the next write of moved uses is due: read and moved only under the
    /// auth lock.
    due: Mutex<Instant>,
    /// The listener key: it signs codes, routes and nonces.
    key: [u8; 32],
    random: SystemRandom,
    cache: state::Cache,
    /// The send half, when this listener sends.
    sending: Option<Arc<Sending>>,
    /// The paste routes, when this listener sends.
    pastes: Option<Pastes>,
    last_link: Mutex<Option<Instant>>,
    /// When the code for the browser the listener opens was last minted.
    last_open: Mutex<Option<Instant>>,
    waiting: AtomicUsize,
    /// The read workers that hold a connection now.
    busy: AtomicUsize,
    stop: Arc<AtomicBool>,
}

/// Bind 127.0.0.1:`port` and start the acceptor and the workers, with no send
/// route: `/api/nonce` and `/api/send` answer 404. The server is ready when
/// this returns.
///
/// # Errors
///
/// [`StartError::Busy`] when the port is taken, [`StartError::Bind`] for any
/// other bind failure, [`StartError::Random`] when no key could be made.
pub fn start(options: Options) -> Result<Running, StartError> {
    start_inner(options, None, None)
}

/// [`start`] with the send route and its one send worker, carrying to the
/// orchestrator of `sends.root`.
///
/// # Errors
///
/// [`start`]'s.
pub fn start_with(options: Options, sends: Sends) -> Result<Running, StartError> {
    start_inner(options, Some(sends), None)
}

/// Where a listener keeps its sessions: the record file and what it holds
/// already, oldest use first.
pub(crate) struct KeptSessions {
    /// The record file.
    pub(crate) store: sessions::Store,
    /// The records read from it.
    pub(crate) records: Vec<Record>,
}

/// [`start_with`] for a listener that keeps its sessions in `kept` across its
/// own end.
///
/// # Errors
///
/// [`start`]'s.
pub(crate) fn start_keeping(
    options: Options,
    sends: Sends,
    kept: KeptSessions,
) -> Result<Running, StartError> {
    start_inner(options, Some(sends), Some(kept))
}

fn start_inner(
    options: Options,
    sends: Option<Sends>,
    kept: Option<KeptSessions>,
) -> Result<Running, StartError> {
    let random = SystemRandom::new();
    let mut key = [0_u8; 32];
    random.fill(&mut key).map_err(|_| StartError::Random)?;
    let listener = listen(options.port)?;
    let addr = listener
        .local_addr()
        .map_err(|why| StartError::Bind(why.to_string()))?;
    let stop = Arc::new(AtomicBool::new(false));
    let now = options.clock.now();
    let wall = u64::try_from(options.clock.epoch()).unwrap_or(0);
    let mut auth = Auth::new(key);
    let kept = kept.map(|kept| {
        auth.restore(sessions::restore(kept.records, wall), now);
        kept.store
    });
    let epoch = Epoch::new(Arc::clone(&options.clock));
    let pastes = sends.as_ref().map(|sends| Pastes::new(sends.root.clone()));
    let sending = sends.map(|sends| Sending::new(sends, key, epoch));
    let shared = Arc::new(Shared {
        port: addr.port(),
        clock: options.clock,
        source: options.source,
        probe: options.probe,
        links: options.links,
        version: options.version,
        auth: Mutex::new(auth),
        kept,
        due: Mutex::new(now),
        key,
        random,
        cache: state::Cache::default(),
        sending: sending.clone(),
        pastes,
        last_link: Mutex::new(None),
        last_open: Mutex::new(None),
        waiting: AtomicUsize::new(0),
        busy: AtomicUsize::new(0),
        stop: Arc::clone(&stop),
    });
    let code = shared.mint().ok_or(StartError::Random)?;
    let link = link_of(addr.port(), &code);
    let mut threads = Vec::with_capacity(WORKERS + 2);
    if let Err(why) = start_threads(&shared, listener, sending.clone(), &mut threads) {
        // A partial start: the failed spawn dropped the queue's sender, so
        // the read workers end on their next take, and the send worker ends
        // on `stop` within its poll. Nothing outlives this error.
        stop.store(true, Ordering::SeqCst);
        for thread in threads {
            drop(thread.join());
        }
        return Err(why);
    }
    Ok(Running {
        addr,
        link,
        stop,
        threads,
        sending,
        shared,
    })
}

/// Start the read workers, the send worker when `sending` is given, and the
/// acceptor last, pushing each handle onto `threads` as it starts. The queue's
/// sender lives only in this call or the acceptor, so a failed spawn leaves it
/// dropped by the time this returns.
fn start_threads(
    shared: &Arc<Shared>,
    listener: TcpListener,
    sending: Option<Arc<Sending>>,
    threads: &mut Vec<JoinHandle<()>>,
) -> Result<(), StartError> {
    let (queue, taken) = std::sync::mpsc::sync_channel::<TcpStream>(QUEUE);
    let taken = Arc::new(Mutex::new(taken));
    for worker in 0..WORKERS {
        let (shared, taken) = (Arc::clone(shared), Arc::clone(&taken));
        threads.push(spawn(&format!("ae-web-read-{worker}"), move || {
            work(worker, &shared, &taken);
        })?);
    }
    if let Some(sending) = sending {
        let body = send::worker(sending, Arc::clone(&shared.stop));
        threads.push(spawn("ae-web-send", body)?);
    }
    let accepting = Arc::clone(shared);
    threads.push(spawn("ae-web-accept", move || {
        accept(&listener, &accepting, &queue);
    })?);
    Ok(())
}

/// The one listener door: 127.0.0.1 only.
fn listen(port: u16) -> Result<TcpListener, StartError> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a door: the one ae web listener, loopback 127.0.0.1 only — see clippy.toml"
    )]
    let bound = TcpListener::bind(("127.0.0.1", port));
    bound.map_err(|why| match why.kind() {
        io::ErrorKind::AddrInUse => StartError::Busy(port),
        _ => StartError::Bind(why.to_string()),
    })
}

fn spawn(name: &str, run: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>, StartError> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(run)
        .map_err(|why| StartError::Bind(why.to_string()))
}

/// Queue each accepted connection, or answer 503 when the queue is full.
fn accept(listener: &TcpListener, shared: &Shared, queue: &SyncSender<TcpStream>) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else { continue };
        shared.probe.saw(Seen::Accepted);
        let depth = shared.waiting.fetch_add(1, Ordering::SeqCst) + 1;
        match queue.try_send(stream) {
            Ok(()) => shared.probe.saw(Seen::Queued { depth }),
            Err(TrySendError::Full(mut stream)) => {
                shared.waiting.fetch_sub(1, Ordering::SeqCst);
                // Told before the answer is written, so its time and the busy
                // workers are those of the refusal and not of a slow client. A
                // full queue holds exactly QUEUE connections: the counter may
                // still count one a worker has taken and not yet left.
                shared.probe.saw(Seen::Refused503 {
                    depth: QUEUE,
                    busy: shared.busy.load(Ordering::SeqCst),
                });
                let busy = Response::json(
                    503,
                    &Value::obj([
                        ("error", Value::str(send::BUSY)),
                        ("why", Value::str(OVERLOADED)),
                    ]),
                );
                drop(stream.set_write_timeout(Some(POLL)));
                drop(stream.write_all(&http::head(&busy)));
                drop(stream.write_all(http::body(&busy)));
                drop(stream.shutdown(Shutdown::Both));
            }
            Err(TrySendError::Disconnected(_)) => return,
        }
    }
}

/// Take queued connections until the acceptor is gone.
fn work(worker: usize, shared: &Shared, taken: &Mutex<Receiver<TcpStream>>) {
    loop {
        let next = taken.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok(stream) = next else { return };
        shared.waiting.fetch_sub(1, Ordering::SeqCst);
        shared.busy.fetch_add(1, Ordering::SeqCst);
        shared.probe.saw(Seen::Taken { worker });
        serve(worker, shared, stream);
        shared.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Why a request was not read whole.
enum Stop {
    /// It broke the subset: answer this status.
    Refuse(u16),
    /// Its head is refused before its body is read: answer this.
    Answer(Response),
    /// The connection was cut.
    Cut(Cut),
    /// The server stops: close without a word.
    Quiet,
}

/// One connection: read its request, answer it, close.
fn serve(worker: usize, shared: &Shared, mut stream: TcpStream) {
    let (response, csp) = match read_request(worker, shared, &mut stream) {
        Ok((head, body)) => answer(shared, &head, &body),
        Err(Stop::Refuse(status)) => (Response::refusal(status, http::reason(status)), Csp::Pinned),
        Err(Stop::Answer(response)) => (response, Csp::Pinned),
        Err(Stop::Cut(why)) => {
            shared.probe.saw(Seen::Cut { worker, why });
            if why == Cut::RequestDeadline {
                // A courtesy the deadline does not wait for: one bounded try.
                let late = Response::refusal(408, http::reason(408));
                drop(stream.set_write_timeout(Some(POLL)));
                drop(stream.write_all(&http::head(&late)));
                drop(stream.write_all(http::body(&late)));
                linger(&mut stream);
            }
            drop(stream.shutdown(Shutdown::Both));
            return;
        }
        Err(Stop::Quiet) => {
            drop(stream.shutdown(Shutdown::Both));
            return;
        }
    };
    let status = response.status;
    match write_response(shared, &mut stream, &response, csp) {
        Ok(()) => {
            shared.probe.saw(Seen::Answered { worker, status });
            linger(&mut stream);
        }
        Err(why) => shared.probe.saw(Seen::Cut { worker, why }),
    }
    drop(stream.shutdown(Shutdown::Both));
}

/// Close the write side and drain what the client still sends, briefly, so
/// unread request bytes do not turn the close into a reset that destroys the
/// answer before the client reads it. At most [`LINGER_READS`] reads of
/// 4 KiB, 32 KiB in all, so the drain stays under [`http::BODY_MAX`].
fn linger(stream: &mut TcpStream) {
    drop(stream.shutdown(Shutdown::Write));
    drop(stream.set_read_timeout(Some(LINGER_POLL)));
    let mut sink = [0_u8; 4096];
    for _ in 0..LINGER_READS {
        if let Ok(0) | Err(_) = stream.read(&mut sink) {
            return;
        }
    }
}

/// The request head and body, or why there is none to answer.
fn read_request(
    worker: usize,
    shared: &Shared,
    stream: &mut TcpStream,
) -> Result<(Head, Vec<u8>), Stop> {
    let deadline = shared.clock.now() + REQUEST_LIFE;
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    let mut want: Option<(Head, usize, usize)> = None;
    loop {
        if let Some((_, _, total)) = &want
            && buf.len() >= *total
        {
            break;
        }
        if want.is_none() {
            match http::parse_head(&buf) {
                Ok(Parsed::Done {
                    head,
                    head_len,
                    body_len,
                }) => {
                    // Only a pasted image may be this long: it is read only
                    // after its head passed every check an API body needs.
                    if body_len > http::BODY_MAX
                        && let Some(refused) =
                            host_origin(shared, &head).or_else(|| bearer_gate(shared, &head))
                    {
                        return Err(Stop::Answer(refused));
                    }
                    want = Some((head, head_len, head_len + body_len));
                    continue;
                }
                Ok(Parsed::Partial) => {}
                Err(status) => return Err(Stop::Refuse(status)),
            }
        }
        // `left` is never zero here, so the wait it sets is never "none".
        let left = deadline.saturating_duration_since(shared.clock.now());
        if left.is_zero() {
            return Err(Stop::Cut(Cut::RequestDeadline));
        }
        drop(stream.set_read_timeout(Some(left.min(POLL))));
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Stop::Cut(Cut::Closed)),
            Ok(read) => {
                buf.extend_from_slice(chunk.get(..read).unwrap_or_default());
                shared.probe.saw(if buf.len() == read {
                    Seen::FirstByte { worker }
                } else {
                    Seen::ReadProgress {
                        worker,
                        bytes: buf.len(),
                    }
                });
            }
            Err(why) if waited(&why) => {}
            Err(_) => return Err(Stop::Cut(Cut::Closed)),
        }
        if shared.stop.load(Ordering::SeqCst) {
            return Err(Stop::Quiet);
        }
        // A read that lands at or after the deadline completes nothing.
        if deadline
            .saturating_duration_since(shared.clock.now())
            .is_zero()
        {
            return Err(Stop::Cut(Cut::RequestDeadline));
        }
    }
    let Some((head, head_len, total)) = want else {
        return Err(Stop::Refuse(400));
    };
    let body = buf
        .get(head_len..total)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    Ok((head, body))
}

/// Whether a socket call only ran out its own timeout.
fn waited(why: &io::Error) -> bool {
    matches!(
        why.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

/// Write `response` whole under [`RESPONSE_LIFE`] from the first write, its
/// head with the policy `csp` says. The clock is asked after every socket
/// call, timed out or not, so a client that stops reading is cut at the
/// deadline however full its buffers are.
fn write_response(
    shared: &Shared,
    stream: &mut TcpStream,
    response: &Response,
    csp: Csp,
) -> Result<(), Cut> {
    let deadline = shared.clock.now() + RESPONSE_LIFE;
    let head = http::head_with(response, csp);
    for part in [head.as_slice(), http::body(response)] {
        let mut sent = 0;
        while sent < part.len() {
            let left = deadline.saturating_duration_since(shared.clock.now());
            if left.is_zero() {
                return Err(Cut::ResponseDeadline);
            }
            if shared.stop.load(Ordering::SeqCst) {
                return Err(Cut::Closed);
            }
            drop(stream.set_write_timeout(Some(left.min(POLL))));
            let end = sent.saturating_add(CHUNK).min(part.len());
            match stream.write(part.get(sent..end).unwrap_or_default()) {
                Ok(0) => return Err(Cut::Closed),
                Ok(wrote) => sent += wrote,
                Err(why) if waited(&why) => {}
                Err(_) => return Err(Cut::Closed),
            }
            // A write that lands at or after the deadline completes nothing.
            if deadline
                .saturating_duration_since(shared.clock.now())
                .is_zero()
            {
                return Err(Cut::ResponseDeadline);
            }
        }
    }
    Ok(())
}

/// The refusal of a request head by Host, then by Origin for a POST.
fn host_origin(shared: &Shared, head: &Head) -> Option<Response> {
    let Some(host) = head
        .header("host")
        .filter(|host| auth::host_ok(host, shared.port))
    else {
        return Some(Response::refusal(421, "wrong host"));
    };
    if head.method == Method::Post && !auth::origin_ok(head.header("origin"), host) {
        return Some(Response::refusal(403, "wrong origin"));
    }
    None
}

/// The refusal of a request head without a live bearer, on every API route
/// but the code exchange.
fn bearer_gate(shared: &Shared, head: &Head) -> Option<Response> {
    let path = head.path();
    let api = path == "/api" || path.starts_with("/api/");
    let exchange = head.method == Method::Post && path == "/api/session";
    if api && !exchange && !shared.bearer(head) {
        shared.fresh_link();
        return Some(Response::refusal(401, NO_SESSION));
    }
    None
}

/// The answer to one whole request and the policy its head carries: Host,
/// then Origin for a POST, then the file route, which needs no session, then
/// the bearer for every API route but the code exchange, then the route.
fn answer(shared: &Shared, head: &Head, body: &[u8]) -> (Response, Csp) {
    if let Some(refused) = host_origin(shared, head) {
        return (refused, Csp::Pinned);
    }
    let path = head.path();
    if let Some(encoded) = files::target(path) {
        return match head.method {
            Method::Get => shared.file(encoded),
            Method::Post => (
                Response::text(405, "ae web: only GET reads a file"),
                Csp::Pinned,
            ),
        };
    }
    (route(shared, head, path, body), Csp::Pinned)
}

/// The answer of every route but the file route, after the Host and Origin
/// checks: the bearer first, then the route.
fn route(shared: &Shared, head: &Head, path: &str, body: &[u8]) -> Response {
    if let Some(refused) = bearer_gate(shared, head) {
        return refused;
    }
    if head.method == Method::Post && path == "/api/session" {
        return shared.session(body);
    }
    if path == "/api" || path.starts_with("/api/") {
        if let Some(answer) = shared
            .pastes
            .as_ref()
            .and_then(|pastes| pastes.route(head.method, path, body))
        {
            return answer;
        }
        if let Some(slug) = path.strip_prefix("/api/topic/") {
            return match head.method {
                Method::Get => shared.topic(head, slug),
                Method::Post => Response::refusal(405, http::reason(405)),
            };
        }
        return match (head.method, path, &shared.sending) {
            (Method::Get, "/api/state", _) => shared.state(head),
            (Method::Get, "/api/nonce", Some(sending)) => sending.nonce(shared.random16()),
            (Method::Post, "/api/send", Some(sending)) => sending.post(body),
            (Method::Post, "/api/withdraw", Some(sending)) => sending.withdraw(body),
            (Method::Post, "/api/retry", Some(sending)) => sending.retry(body),
            (Method::Get, "/api/lines", Some(sending)) => sending.lines(),
            (Method::Post, "/api/clear", Some(sending)) => sending.clear(body),
            (_, "/api/state" | "/api/session", _)
            | (
                _,
                "/api/nonce" | "/api/send" | "/api/withdraw" | "/api/retry" | "/api/lines"
                | "/api/clear",
                Some(_),
            ) => Response::refusal(405, http::reason(405)),
            _ => Response::refusal(404, http::reason(404)),
        };
    }
    match assets::find(path) {
        Some(asset) if head.method == Method::Get => Response {
            status: 200,
            content_type: asset.content_type,
            body: asset.bytes.into(),
            etag: None,
        },
        Some(_) => Response::refusal(405, http::reason(405)),
        None => Response::refusal(404, http::reason(404)),
    }
}

impl Shared {
    /// The credentials, locked.
    fn locked(&self) -> MutexGuard<'_, Auth> {
        self.auth.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The credentials and the time, read once they are locked: a request that
    /// waited for the lock is judged and stamped when it holds it. The wall
    /// second is read first, so no stamp is later than the use it stands for.
    fn locked_now(&self) -> (MutexGuard<'_, Auth>, Moment) {
        let auth = self.locked();
        let wall = u64::try_from(self.clock.epoch()).unwrap_or(0);
        let now = self.clock.now();
        (auth, Moment { wall, now })
    }

    /// Set when the next write of moved uses is due.
    fn next_due(&self, at: Instant) {
        *self.due.lock().unwrap_or_else(PoisonError::into_inner) = at;
    }

    /// Record `sessions`, the set as it will stand with a new session in it,
    /// before that session is admitted. A listener that keeps none says yes.
    fn commit(&self, sessions: &[auth::Session], at: Moment) -> bool {
        let Some(store) = &self.kept else { return true };
        let done = store.commit(sessions, at.wall);
        self.next_due(match done {
            Ok(Commit::Kept) => at.now + CHECKPOINT,
            Ok(Commit::MemoryOnly) | Err(_) => at.now + RETRY,
        });
        done.is_ok()
    }

    /// Record the uses when a write of them is due.
    fn checkpoint(&self, auth: &mut Auth, at: Moment) {
        let due = *self.due.lock().unwrap_or_else(PoisonError::into_inner);
        if at.now >= due {
            self.record_uses(auth, at);
        }
    }

    /// Record the uses as they are at `at`, whenever the last write was.
    fn record_uses(&self, auth: &mut Auth, at: Moment) {
        let Some(store) = &self.kept else { return };
        let written = store.checkpoint(&auth.sessions(at.now), at.wall);
        self.next_due(at.now + if written.is_ok() { CHECKPOINT } else { RETRY });
    }

    /// Sixteen fresh random bytes, or `None` when the random source failed.
    fn random16(&self) -> Option<[u8; 16]> {
        let mut random = [0_u8; 16];
        self.random.fill(&mut random).ok()?;
        Some(random)
    }

    /// A fresh one-time code, or `None` when the random source failed.
    fn mint(&self) -> Option<String> {
        let mut random = [0_u8; 16];
        self.random.fill(&mut random).ok()?;
        let now = self.clock.now();
        Some(self.locked().mint_code(random, now))
    }

    /// The code for the browser the listener opens, at most one per
    /// [`LINK_GAP`], or `None` within it or when the random source failed.
    fn mint_app(&self) -> Option<String> {
        let now = self.clock.now();
        let mut last = self
            .last_open
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|at| now.saturating_duration_since(at) < LINK_GAP) {
            return None;
        }
        let mut random = [0_u8; 16];
        self.random.fill(&mut random).ok()?;
        *last = Some(now);
        Some(self.locked().mint_app_code(random, now))
    }

    /// A fresh one-time code for a page that has no session, or `None` when
    /// the random source failed or an earlier fresh code is still unredeemed
    /// and unexpired.
    fn mint_fresh(&self, now: Instant) -> Option<String> {
        let mut random = [0_u8; 16];
        self.random.fill(&mut random).ok()?;
        self.locked().mint_fresh_code(random, now)
    }

    /// Print a fresh link, at most once per [`LINK_GAP`] and never while the
    /// code of an earlier fresh link waits: the owner has that link already,
    /// and a client that keeps asking must not push it out of the kept codes.
    fn fresh_link(&self) {
        let now = self.clock.now();
        let mut last = self
            .last_link
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|at| now.saturating_duration_since(at) < LINK_GAP) {
            return;
        }
        if let Some(code) = self.mint_fresh(now) {
            *last = Some(now);
            (self.links)(&format!(
                "ae web: new link http://127.0.0.1:{}/#c={code}",
                self.port
            ));
        }
    }

    /// Whether the request carries a live session secret.
    fn bearer(&self, head: &Head) -> bool {
        let Some(secret) = head
            .header("authorization")
            .and_then(|value| value.strip_prefix("Bearer "))
        else {
            return false;
        };
        let (mut auth, at) = self.locked_now();
        let live = auth.check(secret, at.now);
        if live {
            self.checkpoint(&mut auth, at);
        }
        live
    }

    /// `POST /api/session`: a code for a session secret. A body without a
    /// string `code` is malformed (400); a code that does not redeem is
    /// refused (401) and a fresh link is printed for the page.
    fn session(&self, body: &[u8]) -> Response {
        let value = match http::parse_json_body(body) {
            Ok(value) => value,
            Err(status) => return Response::refusal(status, http::reason(status)),
        };
        let Some(code) = value.get("code").and_then(Value::as_str) else {
            return Response::refusal(400, http::reason(400));
        };
        let mut random = [0_u8; 32];
        if self.random.fill(&mut random).is_err() {
            return Response::refusal(503, "busy, retry");
        }
        let redeemed = {
            let (mut auth, at) = self.locked_now();
            auth.redeem_recorded(code, random, at.now, |sessions| self.commit(sessions, at))
        };
        match redeemed {
            Ok(secret) => Response::json(200, &Value::obj([("session", Value::str(secret))])),
            Err(auth::Refused::Malformed) => Response::refusal(400, http::reason(400)),
            Err(auth::Refused::Unknown) => {
                self.fresh_link();
                Response::refusal(401, NO_SESSION)
            }
            Err(auth::Refused::Unrecorded) => Response::refusal(503, UNRECORDED),
        }
    }

    /// `GET /api/state`: the shared snapshot, or 304 when the page has it.
    fn state(&self, head: &Head) -> Response {
        // Before the cache: a poll it answers from the kept snapshot, or with
        // a 304, is still a page that wants the fleet read.
        self.source.polled();
        let snapshot = self
            .cache
            .get(&*self.clock, &*self.source, &self.version, &self.key);
        let unchanged = head.header("if-none-match") == Some(snapshot.etag.as_str());
        Response {
            status: if unchanged { 304 } else { 200 },
            content_type: http::JSON,
            body: Arc::clone(&snapshot.body),
            etag: Some(snapshot.etag.clone()),
        }
    }

    /// `GET /api/topic/<slug>`: the card of `slug` from the same shared
    /// snapshot, with its own entity tag, or 404 for no such topic.
    fn topic(&self, head: &Head, slug: &str) -> Response {
        let snapshot = self
            .cache
            .get(&*self.clock, &*self.source, &self.version, &self.key);
        let Some((body, etag)) = state::topic(&snapshot.read, slug) else {
            return Response::refusal(404, "no such topic");
        };
        let unchanged = head.header("if-none-match") == Some(etag.as_str());
        Response {
            status: if unchanged { 304 } else { 200 },
            content_type: http::JSON,
            body,
            etag: Some(etag),
        }
    }

    /// `GET /file<encoded>`: the file a turn of the shared snapshot links, one
    /// of its rows or of a topic's chat, read only from the places the source
    /// names.
    fn file(&self, encoded: &str) -> (Response, Csp) {
        let snapshot = self
            .cache
            .get(&*self.clock, &*self.source, &self.version, &self.key);
        files::serve(encoded, snapshot.linked(), || self.source.places())
    }
}

#[cfg(test)]
mod kept_tests;

#[cfg(test)]
mod shutdown_spec;

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::{Shutdown, TcpStream};
    use std::sync::{Arc, Mutex, PoisonError, mpsc};
    use std::time::{Duration, Instant};

    use super::{Cut, NoProbe, Options, Probe, Running, Seen, start};
    use crate::web::chat;
    use crate::web::clock::ManualClock;
    use crate::web::state::{Read, Source};

    struct Empty;

    impl Source for Empty {
        fn read(&self) -> Read {
            Read::default()
        }
    }

    /// Moves the clock past the request deadline as soon as the first read
    /// lands, before the reader looks at what it read.
    struct Late(Arc<ManualClock>);

    impl Probe for Late {
        fn saw(&self, event: Seen) {
            if matches!(event, Seen::FirstByte { .. }) {
                self.0.advance(Duration::from_secs(10));
            }
        }
    }

    #[test]
    fn a_request_whose_last_read_lands_after_the_deadline_is_cut() {
        let clock = Arc::new(ManualClock::new(1_795_000_000));
        let running = start(Options {
            port: 0,
            clock: clock.clone(),
            source: Arc::new(Empty),
            probe: Arc::new(Late(clock)),
            links: Arc::new(|_| {}),
            version: "deadline-unit".to_owned(),
        })
        .unwrap_or_else(|error| panic!("start: {error}"));
        let running = Listening(Some(running));
        let host = running.addr();
        let mut client = TcpStream::connect(host).unwrap_or_else(|error| panic!("{error}"));
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap_or_else(|error| panic!("{error}"));
        client
            .write_all(format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
            .unwrap_or_else(|error| panic!("{error}"));
        let reply = read_reply(&mut client, Vec::new());
        running.shutdown();
        assert!(reply.head.starts_with("HTTP/1.1 408 "), "{}", reply.head);
    }

    /// driver-plan.md: a response leaves in writes of at most 16 KiB. A contract pin
    /// of the planned chunk size; the bytes a reader gets do not show it.
    #[test]
    fn a_response_write_hands_the_socket_at_most_16_kib() {
        assert_eq!(super::CHUNK, 16_384);
    }

    /// How long a test waits for one event or one read.
    const WAIT: Duration = Duration::from_secs(5);

    /// Hands every event to the test. With `early` set, it first moves the
    /// clock at each first byte to `early` before that request's deadline.
    struct Events {
        sender: mpsc::Sender<Seen>,
        clock: Arc<ManualClock>,
        early: Option<Duration>,
    }

    impl Probe for Events {
        fn saw(&self, seen: Seen) {
            if let (Some(early), Seen::FirstByte { .. }) = (self.early, &seen) {
                self.clock
                    .advance(super::REQUEST_LIFE.saturating_sub(early));
            }
            drop(self.sender.send(seen));
        }
    }

    /// A [`Running`] that shuts down and joins its threads when it is dropped,
    /// a panic's unwind included, so no worker of a failed test runs on.
    struct Listening(Option<Running>);

    impl Listening {
        /// Shut down now and join every thread.
        fn shutdown(self) {
            drop(self);
        }
    }

    impl std::ops::Deref for Listening {
        type Target = Running;

        fn deref(&self) -> &Running {
            self.0
                .as_ref()
                .unwrap_or_else(|| panic!("a listener used after its shutdown"))
        }
    }

    impl Drop for Listening {
        fn drop(&mut self) {
            if let Some(running) = self.0.take() {
                running.shutdown();
            }
        }
    }

    /// A listener on a test clock that moves only as [`Events`] says, and
    /// the events it saw. The listener shuts down when it is dropped.
    fn listen(
        source: Arc<dyn Source>,
        early: Option<Duration>,
    ) -> (Listening, mpsc::Receiver<Seen>) {
        let clock = Arc::new(ManualClock::new(1_795_000_000));
        let (sender, events) = mpsc::channel();
        let running = start(Options {
            port: 0,
            clock: clock.clone(),
            source,
            probe: Arc::new(Events {
                sender,
                clock,
                early,
            }),
            links: Arc::new(|_| {}),
            version: "server-unit".to_owned(),
        })
        .unwrap_or_else(|error| panic!("start: {error}"));
        (Listening(Some(running)), events)
    }

    /// The first event `wanted` takes within [`WAIT`].
    fn observe(events: &mpsc::Receiver<Seen>, what: &str, wanted: impl Fn(&Seen) -> bool) -> Seen {
        let deadline = Instant::now() + WAIT;
        loop {
            let seen = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| panic!("{what}: {error}"));
            if wanted(&seen) {
                return seen;
            }
        }
    }

    /// A client of `running` whose reads give up after [`WAIT`].
    fn client(running: &Running) -> TcpStream {
        let client =
            TcpStream::connect(running.addr()).unwrap_or_else(|error| panic!("connect: {error}"));
        client
            .set_read_timeout(Some(WAIT))
            .unwrap_or_else(|error| panic!("read timeout: {error}"));
        client
    }

    /// The most bytes a reply head may take before its empty row.
    const HEAD_MAX: usize = 64 * 1024;

    /// One reply, read whole and no further.
    struct Reply {
        /// The status line and the header rows, without the empty row.
        head: String,
        /// Exactly the bytes its `Content-Length` names.
        body: Vec<u8>,
    }

    /// The reply that `reply` begins (the bytes already read, often none),
    /// read from `client` with a bound: the head, then at most its
    /// `Content-Length` and one byte more. A server that sends past the body
    /// it named fails here at once instead of filling the test's memory. The
    /// body is exactly `Content-Length` bytes, and the connection ends after
    /// it. Every test that reads a whole reply reads it here.
    fn read_reply(client: &mut TcpStream, mut reply: Vec<u8>) -> Reply {
        let mut chunk = [0_u8; 4096];
        let end = loop {
            if let Some(end) = reply.windows(4).position(|four| four == b"\r\n\r\n") {
                break end;
            }
            assert!(
                reply.len() <= HEAD_MAX,
                "no head end in {} bytes",
                reply.len()
            );
            let read = client
                .read(&mut chunk)
                .unwrap_or_else(|error| panic!("head after {} bytes: {error}", reply.len()));
            assert!(
                read > 0,
                "the connection ended inside the head: {}",
                String::from_utf8_lossy(&reply)
            );
            reply.extend_from_slice(chunk.get(..read).unwrap_or_default());
        };
        // The last read can bring the empty row from past the bound.
        assert!(end <= HEAD_MAX, "a head of {end} bytes");
        let head = String::from_utf8_lossy(reply.get(..end).unwrap_or_default()).into_owned();
        let named: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .and_then(|length| length.parse().ok())
            .unwrap_or_else(|| panic!("no Content-Length: {head}"));
        let whole = end + 4 + named;
        // One byte past the body shows a reply that runs on.
        let more = u64::try_from((whole + 1).saturating_sub(reply.len())).unwrap_or(u64::MAX);
        let read = std::io::Read::by_ref(client)
            .take(more)
            .read_to_end(&mut reply);
        assert!(
            read.is_ok(),
            "{read:?} after {} of {whole} bytes: {head}",
            reply.len()
        );
        assert_eq!(
            reply.len(),
            whole,
            "the body is not the {named} bytes its head names: {head}"
        );
        let ended = client.read(&mut chunk);
        assert!(
            matches!(ended, Ok(0)),
            "the connection did not end after the body: {ended:?}: {head}"
        );
        let body = reply.split_off(end + 4);
        Reply { head, body }
    }

    /// `linger`: unread request bytes do not turn the close into a reset that
    /// destroys the answer. A client still sending when its 413 leaves reads
    /// the whole refusal and an orderly end, and its socket reports no reset.
    #[test]
    fn a_refusal_reaches_a_client_that_is_still_sending() {
        let (running, _events) = listen(Arc::new(Empty), None);
        let host = running.addr();
        let mut client = client(&running);
        let mut wire = format!(
            "POST /api/session HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
             Content-Type: application/json\r\nContent-Length: 70000\r\n\r\n"
        )
        .into_bytes();
        wire.resize(wire.len() + 16 * 1024, b'x');
        client
            .write_all(&wire)
            .unwrap_or_else(|error| panic!("send: {error}"));
        client
            .shutdown(Shutdown::Write)
            .unwrap_or_else(|error| panic!("half close: {error}"));
        let reply = read_reply(&mut client, Vec::new());
        assert!(reply.head.starts_with("HTTP/1.1 413 "), "{}", reply.head);
        // The worker closes on its own thread after the reply's end, so a
        // reset can land after the read: watch the socket error for a while.
        let watch = Instant::now() + Duration::from_millis(500);
        while Instant::now() < watch {
            let error = client
                .take_error()
                .unwrap_or_else(|error| panic!("socket error: {error}"));
            assert!(
                error.is_none(),
                "the server reset the connection: {error:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        running.shutdown();
    }

    /// `waited` and `read_request`: a read that only runs out its timeout is a
    /// wait, not a close. With the request deadline 50 ms away, each read times
    /// out after 50 ms, and a client that pauses past that is still answered.
    #[test]
    fn a_client_that_pauses_past_a_read_timeout_is_still_answered() {
        let early = Duration::from_millis(50);
        let (running, events) = listen(Arc::new(Empty), Some(early));
        let host = running.addr();
        let mut client = client(&running);
        client
            .write_all(b"G")
            .unwrap_or_else(|error| panic!("first byte: {error}"));
        let _ = observe(&events, "the first byte", |seen| {
            matches!(seen, Seen::FirstByte { .. })
        });
        // The pause the scenario needs: past the read timeout the deadline leaves.
        std::thread::sleep(early * 4);
        let _ = client.write_all(format!("ET / HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
        let reply = read_reply(&mut client, Vec::new());
        running.shutdown();
        assert!(reply.head.starts_with("HTTP/1.1 200 "), "{}", reply.head);
    }

    /// A chat of the most rows at the most bytes: a state reply of about
    /// 32 MiB, more than the loopback socket buffers hold.
    struct Full(Read);

    impl Source for Full {
        fn read(&self) -> Read {
            self.0.clone()
        }
    }

    /// The [`Full`] source.
    fn full() -> Arc<dyn Source> {
        let mut read = Read::default();
        read.chat.rows = (1..=500_u64)
            .map(|key| chat::Row {
                key,
                body: "x".repeat(chat::BODY_MAX),
                ..chat::Row::default()
            })
            .collect();
        Arc::new(Full(read))
    }

    /// A bearer for `running`: its link's code redeemed at /api/session.
    fn login(running: &Running) -> String {
        let link = running.link();
        let (_, code) = link.split_once("#c=").unwrap_or_else(|| panic!("{link}"));
        let host = running.addr();
        let body = format!(r#"{{"code":"{code}"}}"#);
        let mut client = client(running);
        client
            .write_all(
                format!(
                    "POST /api/session HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
                     Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .unwrap_or_else(|error| panic!("login: {error}"));
        let reply = read_reply(&mut client, Vec::new());
        let body = String::from_utf8_lossy(&reply.body);
        let (_, after) = body
            .split_once(r#""session":""#)
            .unwrap_or_else(|| panic!("{} {body}", reply.head));
        let (bearer, _) = after.split_once('"').unwrap_or_else(|| panic!("{body}"));
        bearer.to_owned()
    }

    /// A client that asked `running` for the state.
    fn ask_state(running: &Running) -> TcpStream {
        let bearer = login(running);
        let host = running.addr();
        let mut client = client(running);
        client
            .write_all(
                format!(
                    "GET /api/state HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {bearer}\r\n\r\n"
                )
                .as_bytes(),
            )
            .unwrap_or_else(|error| panic!("state request: {error}"));
        client
    }

    /// `write_response` and `waited`: a write that only runs out its timeout is
    /// a wait. A reader that pauses past a write timeout that sent nothing, on
    /// a reply larger than the socket buffers, still gets the whole body its
    /// head names.
    #[test]
    fn a_reader_that_pauses_past_a_write_timeout_gets_the_whole_state() {
        let (running, _events) = listen(full(), None);
        let mut client = ask_state(&running);
        // The first bytes show that the reply is leaving: the rest fills the
        // socket buffers at once, and the next write blocks.
        let mut first = vec![0_u8; 4096];
        client
            .read_exact(&mut first)
            .unwrap_or_else(|error| panic!("first bytes: {error}"));
        // The pause the scenario needs: the write timeout that sends nothing,
        // the timeouts before it, one spare and a margin. Measured on loopback
        // on Linux 7.0 and macOS 26: the write that fills the buffers ends at
        // its timeout with the part it sent. On Linux the ACK of the last
        // segment in flight frees space during that timeout without waking the
        // writer, so the next write also ends at its timeout with a part. Only
        // the write after that sends nothing and fails with the timeout: the
        // second blocked write on macOS, the third on Linux. Other socket
        // buffering can change the number of partial writes; the spare covers
        // one more.
        std::thread::sleep(super::POLL * 4 + Duration::from_millis(500));
        let reply = read_reply(&mut client, first);
        running.shutdown();
        assert!(reply.body.len() > 30 << 20, "{}", reply.head);
    }

    /// `write_response` and `waited`: a write that fails is a close, not a
    /// wait. A reader that goes away mid-reply is cut as closed at once; the
    /// response deadline never comes on the test clock.
    #[test]
    fn a_reader_that_goes_away_is_cut_at_once() {
        let (running, events) = listen(full(), None);
        let mut client = ask_state(&running);
        let mut first = [0_u8; 4096];
        client
            .read_exact(&mut first)
            .unwrap_or_else(|error| panic!("first bytes: {error}"));
        // Closing with reply bytes unread resets the connection.
        drop(client);
        let cut = observe(&events, "the cut of the reader that went away", |seen| {
            matches!(seen, Seen::Cut { .. })
        });
        running.shutdown();
        assert!(
            matches!(
                cut,
                Seen::Cut {
                    why: Cut::Closed,
                    ..
                }
            ),
            "{cut:?}"
        );
    }

    /// What `running` answers to `wire`, read whole and no further.
    fn reply(running: &Running, wire: &str) -> Reply {
        let mut client = client(running);
        client
            .write_all(wire.as_bytes())
            .unwrap_or_else(|error| panic!("send: {error}"));
        read_reply(&mut client, Vec::new())
    }

    /// `answer` serves a page asset to `GET` only, and RFC 9110 §15.5.6 makes a
    /// method the target does not support a 405: a POST to `/` with the right
    /// Host and Origin is refused, not answered with the page.
    #[test]
    fn a_post_to_a_page_asset_is_405_not_the_asset() {
        let (running, _events) = listen(Arc::new(Empty), None);
        let host = running.addr();
        let answer = reply(
            &running,
            &format!(
                "POST / HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
                 Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
        );
        running.shutdown();
        assert!(answer.head.starts_with("HTTP/1.1 405 "), "{}", answer.head);
    }

    /// [`super::LINK_GAP`], "the least time between two fresh links printed
    /// for pages without a session": a gap of at least `LINK_GAP` allows the
    /// next fresh link once the code of the last one is spent, so a page
    /// without a session gets one again exactly one gap after the last.
    #[test]
    fn a_fresh_link_comes_exactly_one_link_gap_after_the_last() {
        let clock = Arc::new(ManualClock::new(1_795_000_000));
        let printed = Arc::new(Mutex::new(Vec::<String>::new()));
        let links = Arc::clone(&printed);
        let running = start(Options {
            port: 0,
            clock: clock.clone(),
            source: Arc::new(Empty),
            probe: Arc::new(NoProbe),
            links: Arc::new(move |line: &str| {
                if line.starts_with("ae web: new link ") {
                    links
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(line.to_owned());
                }
            }),
            version: "server-unit".to_owned(),
        })
        .unwrap_or_else(|error| panic!("start: {error}"));
        let running = Listening(Some(running));
        let host = running.addr();
        let count = || printed.lock().unwrap_or_else(PoisonError::into_inner).len();
        let no_session = format!("GET /api/state HTTP/1.1\r\nHost: {host}\r\n\r\n");
        let first = reply(&running, &no_session);
        assert!(first.head.starts_with("HTTP/1.1 401 "), "{}", first.head);
        assert_eq!(count(), 1, "the first fresh link");
        let line = printed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .first()
            .cloned()
            .unwrap_or_default();
        let code = line.rsplit_once("#c=").map_or("", |(_, code)| code);
        let body = format!(r#"{{"code":"{code}"}}"#);
        let spent = reply(
            &running,
            &format!(
                "POST /api/session HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        assert!(spent.head.starts_with("HTTP/1.1 200 "), "{}", spent.head);
        clock.advance(super::LINK_GAP);
        let second = reply(&running, &no_session);
        running.shutdown();
        assert!(second.head.starts_with("HTTP/1.1 401 "), "{}", second.head);
        assert_eq!(count(), 2, "one more fresh link exactly one gap later");
    }
}
