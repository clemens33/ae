//! S1c wire, durable retry, role changes and send queue with real pane input.

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ae::json::{self, Value};
use ae::web::claim::{Claims, Lookup};
use ae::web::clock::Clock;
use ae::web::send::{Flow, Hooks, Point, Sends};
use ae::web::server::{self, Followed, NoProbe, Options, Running};
use ae::web::state::LiveSource;

use super::{Rig, await_evidence};
use crate::cli;

#[path = "busy_send_spec.rs"]
mod busy_send_spec;

const SOCKET_WAIT: Duration = Duration::from_secs(15);
/// One connect attempt to a listener that is already bound. A loopback
/// connect that works takes microseconds, so an attempt that is still silent
/// after this long was lost, not slow.
const CONNECT_TRY: Duration = Duration::from_secs(2);
/// How many listeners [`start_listener`] starts at most.
const START_TRIES: usize = 3;
const CARRY_WAIT: Duration = Duration::from_secs(50);
const DAY: u64 = 86_400;
const EPOCH: i64 = 1_795_000_000;
const TEXT: &str = "the owner asks exactly once";
const BODY_HASH: &str = "6d5fe0b4fc3f2bcac7b285ac9a7a04cab2b39cc6bd10e8d52ab2a3f8c207931e";
const UNKNOWN: &str = "unknown: may have landed, not resent";
const EXPIRED: &str = "expired draft id: send it as a new message";
const MISMATCH: &str = "this draft id was sent with other text or route";
const CHANGED: &str = "the orchestrator changed, reload";

fn role_rig(tag: &str) -> Rig {
    let rig = Rig::compact(tag);
    configure_role(&rig);
    rig
}

pub(super) fn framed_role_rig(tag: &str, frame: &str) -> Rig {
    let rig = Rig::with_frame(tag, "claude", frame);
    let uuid = super::COMPACT_UUID;
    assert!(
        rig.tmux(&["set-option", "-t", &rig.session, "@ae_session_uuid", uuid,])
            .0,
        "publish the session identity"
    );
    let path = rig.dir.join("meta");
    let meta = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read framed role meta: {error}"));
    std::fs::write(path, format!("{meta}session_id={uuid}\n"))
        .unwrap_or_else(|error| panic!("write framed role identity: {error}"));
    rig.restamp("1789000000");
    std::fs::write(rig.scratch.join("control.show-overview-paste"), [])
        .unwrap_or_else(|error| panic!("show the actual pasted bytes: {error}"));
    configure_role(&rig);
    rig
}

fn configure_role(rig: &Rig) {
    let overlay = rig.scratch.join("orchestrator.config");
    std::fs::write(&overlay, "[workspace]\norchestrator = true\n")
        .unwrap_or_else(|error| panic!("write role overlay: {error}"));
    let meta_path = rig.dir.join("meta");
    let meta =
        std::fs::read_to_string(&meta_path).unwrap_or_else(|error| panic!("read meta: {error}"));
    std::fs::write(
        meta_path,
        format!(
            "{meta}schema=2\nlayout=lead-pair\nmeta_agent=true\nlocal_config={}\n\
         main_pane={}\nseat.worker.0=side-old\nlaunch_id.worker.0=worker-launch\n",
            overlay.display(),
            rig.pane,
        ),
    )
    .unwrap_or_else(|error| panic!("write role meta: {error}"));
    std::fs::write(rig.scratch.join("config"), "[workspace]\n")
        .unwrap_or_else(|error| panic!("write global fixture config: {error}"));
}

fn change_meta(rig: &Rig, before: &str, after: &str) {
    let path = rig.dir.join("meta");
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("read meta: {error}"));
    assert_eq!(raw.matches(before).count(), 1);
    let temp = rig.dir.join("fixture-meta-next");
    std::fs::write(&temp, raw.replacen(before, after, 1))
        .unwrap_or_else(|error| panic!("write fixture meta: {error}"));
    std::fs::rename(temp, path).unwrap_or_else(|error| panic!("publish fixture meta: {error}"));
}

/// The wall and monotonic readings are independent, as on a real host.
struct TestClock {
    base: Instant,
    elapsed: AtomicU64,
    wall: AtomicI64,
}

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            base: Instant::now(),
            elapsed: AtomicU64::new(0),
            wall: AtomicI64::new(EPOCH),
        })
    }

    fn advance(&self, seconds: u64) {
        self.elapsed.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Instant {
        self.base + Duration::from_secs(self.elapsed.load(Ordering::SeqCst))
    }

    fn epoch(&self) -> i64 {
        self.wall.load(Ordering::SeqCst)
    }
}

struct Reply {
    status: u16,
    value: Value,
}

impl Reply {
    fn expect(&self, status: u16, key: &str, word: &str) {
        assert_eq!(self.status, status, "{}", self.value.render());
        assert_eq!(
            self.value.get_str(key),
            Some(word),
            "{}",
            self.value.render()
        );
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value
        .get_str(key)
        .unwrap_or_else(|| panic!("missing {key} in {}", value.render()))
}

/// A connection to the listener `host`, which `Running` bound before it
/// returned, so the kernel completes every handshake. A connect that still
/// times out lost its SYN or its SYN-ACK on the way: on a host with a
/// per-port loopback filter, a client port in the filter's list does that.
/// Nothing was sent then, so a fresh connect (a fresh client port) is safe;
/// the attempts together stay within [`SOCKET_WAIT`]. Each lost attempt
/// prints one line, so the cost stays visible in the log.
fn connect(host: SocketAddr) -> TcpStream {
    let end = Instant::now() + SOCKET_WAIT;
    let mut attempt = 1;
    loop {
        match TcpStream::connect_timeout(&host, CONNECT_TRY) {
            Ok(tcp) => return tcp,
            Err(error)
                if error.kind() == std::io::ErrorKind::TimedOut
                    && Instant::now() + CONNECT_TRY <= end =>
            {
                eprintln!(
                    "connect lost, trying again: {}, port {}, attempt {attempt}: {error}",
                    thread_name(),
                    host.port()
                );
                attempt += 1;
            }
            Err(error) => panic!("connect to {host}: {error}"),
        }
    }
}

/// The running test's name: nextest names each test's thread after it.
fn thread_name() -> String {
    std::thread::current()
        .name()
        .unwrap_or("an unnamed thread")
        .to_owned()
}

fn send_wire(host: SocketAddr, wire: &str) -> Reply {
    let mut tcp = connect(host);
    tcp.set_read_timeout(Some(SOCKET_WAIT))
        .unwrap_or_else(|error| panic!("set read deadline: {error}"));
    tcp.set_write_timeout(Some(SOCKET_WAIT))
        .unwrap_or_else(|error| panic!("set write deadline: {error}"));
    tcp.write_all(wire.as_bytes())
        .unwrap_or_else(|error| panic!("write request: {error}"));
    let mut reply = String::new();
    tcp.read_to_string(&mut reply)
        .unwrap_or_else(|error| panic!("read response: {error}"));
    let (header, body) = reply
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("HTTP framing: {reply}"));
    let status = header
        .split_ascii_whitespace()
        .nth(1)
        .and_then(|word| word.parse().ok())
        .unwrap_or_else(|| panic!("status: {header}"));
    Reply {
        status,
        value: json::parse(body).unwrap_or_else(|error| panic!("{header}: {error}: {body}")),
    }
}

fn post(host: SocketAddr, path: &str, value: &Value, bearer: &str) -> Reply {
    send_wire(host, &post_wire(host, path, value, bearer))
}

fn post_wire(host: SocketAddr, path: &str, value: &Value, bearer: &str) -> String {
    let token = if bearer.is_empty() {
        String::new()
    } else {
        format!("Authorization: Bearer {bearer}\r\n")
    };
    let body = value.render();
    let len = body.len();
    format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n{token}\
         Content-Type: application/json\r\nContent-Length: {len}\r\n\r\n{body}",
    )
}

#[derive(Clone)]
struct Draft {
    nonce: String,
    route: String,
    body: String,
}

impl Draft {
    fn json(&self) -> Value {
        Value::obj([
            ("nonce", Value::str(self.nonce.as_str())),
            ("route", Value::str(self.route.as_str())),
            ("text", Value::str(self.body.as_str())),
        ])
    }

    fn claim_name(&self) -> String {
        ae::install::sha256_hex(self.nonce.as_bytes())
    }
}

struct Web {
    listen: Option<Running>,
    addr: SocketAddr,
    token: String,
}

impl Web {
    fn live(rig: &Rig, time: &Arc<TestClock>, port: u16) -> Self {
        Self::start(rig, time, port, Sends::live(rig.scratch.clone()))
    }

    fn with_hook(rig: &Rig, time: &Arc<TestClock>, hooks: Arc<dyn Hooks>) -> Self {
        Self::start(
            rig,
            time,
            0,
            Sends {
                root: rig.scratch.clone(),
                hooks,
            },
        )
    }

    fn start(rig: &Rig, time: &Arc<TestClock>, port: u16, sends: Sends) -> Self {
        let run = start_listener(&rig.scratch, time, port, sends);
        let mut web = Self::login(run.addr(), &run.link());
        web.listen = Some(run);
        web
    }

    fn login(addr: SocketAddr, link: &str) -> Self {
        let (_, code) = link
            .split_once("#c=")
            .unwrap_or_else(|| panic!("missing one-time code"));
        let reply = post(
            addr,
            "/api/session",
            &Value::obj([("code", Value::str(code))]),
            "",
        );
        assert_eq!(reply.status, 200);
        Self {
            listen: None,
            addr,
            token: text(&reply.value, "session").to_owned(),
        }
    }

    fn handle(&self) -> &Running {
        self.listen
            .as_ref()
            .unwrap_or_else(|| panic!("running listener"))
    }

    fn get(&self, path: &str) -> Reply {
        let host = self.addr;
        let token = &self.token;
        send_wire(
            host,
            &format!(
                "GET {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n"
            ),
        )
    }

    fn nonce(&self) -> String {
        let reply = self.get("/api/nonce");
        assert_eq!(reply.status, 200);
        let nonce = text(&reply.value, "nonce");
        assert!(is_hex(nonce, 112));
        nonce.to_owned()
    }

    fn route(&self, rig: &Rig) -> String {
        let reply = self.get("/api/state");
        assert_eq!(reply.status, 200);
        let route = reply
            .value
            .get("route")
            .unwrap_or_else(|| panic!("missing route key: {}", reply.value.render()));
        assert_eq!(text(route, "to"), rig.session);
        assert_eq!(text(route, "seat"), "tui");
        let id = text(route, "id");
        assert!(is_hex(id, 64));
        id.to_owned()
    }

    fn draft(&self, route: &str, body: &str) -> Draft {
        Draft {
            nonce: self.nonce(),
            route: route.to_owned(),
            body: body.to_owned(),
        }
    }

    fn submit(&self, draft: &Draft) -> Reply {
        post(self.addr, "/api/send", &draft.json(), &self.token)
    }

    fn wait_outcome(&self, draft: &Draft) -> Reply {
        await_evidence(CARRY_WAIT, || {
            let reply = self.submit(draft);
            if reply.status == 202 {
                assert!(matches!(
                    reply.value.get_str("state"),
                    Some("queued" | "sending")
                ));
                None
            } else {
                Some(reply)
            }
        })
        .unwrap_or_else(|| panic!("send never settled within {CARRY_WAIT:?}"))
    }

    fn send(&self, draft: &Draft) -> Reply {
        self.submit(draft).expect(202, "state", "queued");
        self.wait_outcome(draft)
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        if let Some(run) = self.listen.take() {
            run.shutdown();
        }
    }
}

/// A listener on `port`. With port 0 the system picks the port, and the host's
/// loopback filter may refuse the one it picked (see [`connect`]): then no
/// connect ever reaches the listener. So a listener of port 0 must answer one
/// connect of its own before it is returned; if it does not, it is shut down
/// and another starts, [`START_TRIES`] starts at most. A fixed port is kept.
fn start_listener(root: &Path, time: &Arc<TestClock>, port: u16, sends: Sends) -> Running {
    let Sends {
        root: sends_root,
        hooks,
    } = sends;
    let mut left = START_TRIES;
    loop {
        let run = server::start_with(
            Options {
                port: if port == 0 && FORCE_BLOCKED.swap(false, Ordering::SeqCst) {
                    eprintln!("[DEBUG-fx] first listener forced onto 55604");
                    55604
                } else {
                    port
                },
                clock: time.clone(),
                source: Arc::new(LiveSource::new(root.to_path_buf(), root.join("config"))),
                probe: Arc::new(NoProbe),
                links: Arc::new(|_| {}),
                version: "web-send-test".to_owned(),
            },
            Sends {
                root: sends_root.clone(),
                hooks: Arc::clone(&hooks),
            },
        )
        .unwrap_or_else(|error| panic!("start listener: {error}"));
        left -= 1;
        eprintln!(
            "[DEBUG-fx] listener on {} start {}",
            run.addr(),
            START_TRIES - left
        );
        if port != 0 || left == 0 || TcpStream::connect_timeout(&run.addr(), CONNECT_TRY).is_ok() {
            return run;
        }
        eprintln!(
            "listener restarted: {}, port {} did not answer its own connect, start {} of {START_TRIES}",
            thread_name(),
            run.addr().port(),
            START_TRIES - left
        );
        run.shutdown();
    }
}

fn is_hex(word: &str, len: usize) -> bool {
    word.len() == len
        && word
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn confirmed(reply: &Reply, rig: &Rig) -> String {
    reply.expect(200, "outcome", "sent");
    assert_eq!(text(&reply.value, "to"), rig.session);
    assert_eq!(text(&reply.value, "seat"), "tui");
    let id = text(&reply.value, "id");
    assert!(ae::tracked::is_request_id(id));
    id.to_owned()
}

fn openings(rig: &Rig) -> Vec<String> {
    rig.events()
        .lines()
        .filter_map(|line| {
            let event =
                json::parse(line).unwrap_or_else(|error| panic!("invalid event: {line}: {error}"));
            (event.get_str("actor") == Some("console:local")
                && event.get_str("action") == Some("ask"))
            .then(|| text(&event, "ref").to_owned())
        })
        .collect()
}

fn claim_file(rig: &Rig, draft: &Draft) -> std::path::PathBuf {
    rig.scratch.join("web/claims").join(draft.claim_name())
}

fn lookup(rig: &Rig, draft: &Draft) -> Lookup {
    Claims::open(&rig.scratch).lookup(&draft.claim_name())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    Claimed,
    BeforeInput,
    Carried,
    Opened,
    ReceiptWait,
}

impl Cut {
    fn of_point(point: Point) -> Option<(Self, String)> {
        match point {
            Point::Claimed { id } => Some((Self::Claimed, id)),
            Point::BeforeInput { id } => Some((Self::BeforeInput, id)),
            Point::Carried { id } => Some((Self::Carried, id)),
            Point::Opened { id } => Some((Self::Opened, id)),
            #[allow(
                unreachable_patterns,
                reason = "the receipt-wait point is absent from the baseline used for RED"
            )]
            other => {
                let printed = format!("{other:?}");
                let id = printed
                    .strip_prefix("ReceiptWait { id: \"")?
                    .strip_suffix("\" }")?;
                ae::tracked::is_request_id(id).then(|| (Self::ReceiptWait, id.to_owned()))
            }
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Claimed => "claimed",
            Self::BeforeInput => "before-input",
            Self::Carried => "carried",
            Self::Opened => "opened",
            Self::ReceiptWait => "receipt-wait",
        }
    }
}

struct OnePause {
    chosen: Cut,
    seen: Sender<String>,
    reply: Mutex<Option<Receiver<Flow>>>,
}

impl Hooks for OnePause {
    fn at(&self, point: Point) -> Flow {
        let Some((cut, id)) = Cut::of_point(point) else {
            return Flow::Go;
        };
        if cut != self.chosen {
            return Flow::Go;
        }
        let channel = self
            .reply
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(channel) = channel else {
            return Flow::Go;
        };
        if self.seen.send(id).is_err() {
            return Flow::Halt;
        }
        channel
            .recv_timeout(Duration::from_mins(1))
            .unwrap_or(Flow::Halt)
    }
}

struct Pause {
    notice: Receiver<String>,
    respond: Option<Sender<Flow>>,
}

impl Pause {
    fn at(chosen: Cut) -> (Arc<dyn Hooks>, Self) {
        let (seen, notice) = mpsc::channel();
        let (respond, reply) = mpsc::channel();
        let hook = OnePause {
            chosen,
            seen,
            reply: Mutex::new(Some(reply)),
        };
        (
            Arc::new(hook),
            Self {
                notice,
                respond: Some(respond),
            },
        )
    }

    fn reached(&self) -> String {
        self.notice
            .recv_timeout(CARRY_WAIT)
            .unwrap_or_else(|error| panic!("send cut was not reached: {error}"))
    }

    fn finish(mut self, answer: Flow) {
        self.respond
            .take()
            .unwrap_or_else(|| panic!("unreleased cut"))
            .send(answer)
            .unwrap_or_else(|_| panic!("send worker still paused"));
    }
}

impl Drop for Pause {
    fn drop(&mut self) {
        if let Some(sender) = self.respond.take() {
            let _ = sender.send(Flow::Halt);
        }
    }
}

struct CrashPoint {
    root: PathBuf,
    cut: String,
}

fn publish_signal(root: &Path, name: &str, text: &str) {
    let temporary = root.join(format!("{name}.tmp"));
    std::fs::write(&temporary, text)
        .unwrap_or_else(|error| panic!("write witness {name}: {error}"));
    std::fs::rename(temporary, root.join(name))
        .unwrap_or_else(|error| panic!("publish witness {name}: {error}"));
}

impl Hooks for CrashPoint {
    fn at(&self, point: Point) -> Flow {
        let Some((cut, id)) = Cut::of_point(point) else {
            return Flow::Go;
        };
        if cut.word() != self.cut {
            return Flow::Go;
        }
        publish_signal(&self.root, "crash-point", &id);
        std::thread::park_timeout(Duration::from_mins(1));
        Flow::Halt
    }
}

#[test]
#[ignore = "the loss tests start and kill this listener-only child"]
fn crash_listener_child() {
    let root = PathBuf::from(
        std::env::var_os("AE_WEB_CRASH_ROOT").unwrap_or_else(|| panic!("scratch state root")),
    );
    let cut = std::env::var("AE_WEB_CRASH_POINT").unwrap_or_else(|error| panic!("cut: {error}"));
    let hooks = Arc::new(CrashPoint {
        root: root.clone(),
        cut,
    });
    let running = start_listener(
        &root,
        &TestClock::new(),
        0,
        Sends {
            root: root.clone(),
            hooks,
        },
    );
    publish_signal(&root, "crash-link", &running.link());
    std::thread::park_timeout(Duration::from_mins(1));
    running.shutdown();
    panic!("the parent did not stop this listener at the agreed cut");
}

fn signal(root: &Path, name: &str) -> String {
    let path = root.join(name);
    await_evidence(CARRY_WAIT, || std::fs::read_to_string(&path).ok())
        .unwrap_or_else(|| panic!("child did not publish {name}"))
}

fn crashing_child(rig: &Rig, point: Cut) -> cli::OwnedChild {
    let executable =
        std::env::current_exe().unwrap_or_else(|error| panic!("test executable: {error}"));
    cli::helper(&executable)
        .args([
            "--exact",
            "deliver::web_send_spec::crash_listener_child",
            "--ignored",
            "--nocapture",
        ])
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("AE_WEB_CRASH_ROOT", &rig.scratch)
        .env("AE_WEB_CRASH_POINT", point.word())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| panic!("start crash listener: {error}"))
}

fn loss_at(tag: &str, point: Cut, inputs: usize, recorded: bool) {
    let rig = role_rig(tag);
    let mut child = crashing_child(&rig, point);
    let link = signal(&rig.scratch, "crash-link");
    let addr: SocketAddr = link
        .strip_prefix("http://")
        .and_then(|tail| tail.split_once('/'))
        .and_then(|(authority, _)| authority.parse().ok())
        .unwrap_or_else(|| panic!("loopback link"));
    let first = Web::login(addr, &link);
    let draft = first.draft(&first.route(&rig), TEXT);
    first.submit(&draft).expect(202, "state", "queued");
    let id = signal(&rig.scratch, "crash-point");

    let path = claim_file(&rig, &draft);
    let raw =
        std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("durable claim: {error}"));
    assert!(
        raw.lines()
            .any(|line| line.strip_prefix("id ") == Some(id.as_str()))
    );
    assert!(
        raw.lines()
            .any(|line| line.strip_prefix("payload ") == Some(BODY_HASH))
    );
    assert!(
        raw.lines()
            .any(|line| line.strip_prefix("route ") == Some(draft.route.as_str()))
    );
    assert!(!raw.lines().any(|line| line.starts_with("outcome ")));
    assert_eq!(rig.enter_count(), inputs, "pane receipt at {point:?}");
    if inputs == 1 {
        assert!(rig.submitted().contains(TEXT));
    } else {
        assert!(!ae::deliver::input_busy(
            &rig.server(),
            &rig.pane,
            ae::tool::InputModel::BorderDelimited,
        ));
    }
    let expected_openings: Vec<String> = recorded.then(|| id.clone()).into_iter().collect();
    assert_eq!(openings(&rig), expected_openings, "journal at {point:?}");
    let active = first.submit(&draft);
    active.expect(202, "state", "sending");
    active.expect(202, "id", &id);

    child
        .kill()
        .unwrap_or_else(|error| panic!("kill owned listener child: {error}"));
    let loss = cli::bounded(child, CARRY_WAIT).unwrap_or_else(|| panic!("reap listener child"));
    assert_eq!(loss.status.signal(), Some(9), "{loss:?}");
    let second = Web::live(&rig, &TestClock::new(), addr.port());
    let retry = second.submit(&draft);
    retry.expect(200, "outcome", "unknown");
    retry.expect(200, "words", UNKNOWN);
    assert_eq!(text(&retry.value, "id"), id);
    assert_eq!(rig.enter_count(), inputs);
    assert_eq!(openings(&rig), expected_openings);

    let fresh = second.draft(&second.route(&rig), "fresh control after simulated loss");
    let control = confirmed(&second.send(&fresh), &rig);
    assert_ne!(control, id);
    assert_eq!(rig.enter_count(), inputs + 1);
    assert_eq!(openings(&rig), [expected_openings, vec![control]].concat());
}

#[test]
fn loss_after_durable_claim_never_carries_on_retry() {
    loss_at("wcclaim", Cut::Claimed, 0, false);
}

#[test]
fn loss_after_carry_and_before_opening_never_carries_on_retry() {
    loss_at("wccarry", Cut::Carried, 1, false);
}

#[test]
fn loss_after_opening_and_before_outcome_never_carries_on_retry() {
    loss_at("wcopen", Cut::Opened, 1, true);
}

#[test]
fn web_origin_is_written_with_the_console_actor_on_a_real_send() {
    let rig = role_rig("wcorigin");
    let time = TestClock::new();
    let web = Web::live(&rig, &time, 0);
    let draft = web.draft(&web.route(&rig), TEXT);
    let id = confirmed(&web.send(&draft), &rig);
    let journal = rig.events();
    let opening = journal
        .lines()
        .map(|line| {
            json::parse(line).unwrap_or_else(|error| panic!("invalid event: {line}: {error}"))
        })
        .find(|row| row.get_str("action") == Some("ask") && row.get_str("ref") == Some(id.as_str()))
        .expect("the opening the web receipt named");
    assert_eq!(opening.get_str("actor"), Some("console:local"));
    assert_eq!(opening.get_str("origin"), Some("web:local"));
}

#[test]
fn a_completed_draft_keeps_its_receipt_across_restart_and_rejects_other_input() {
    let rig = role_rig("wcreplay");
    let time = TestClock::new();
    let first = Web::live(&rig, &time, 0);
    let route = first.route(&rig);
    let draft = first.draft(&route, TEXT);
    let unused = first.draft(&route, "unused listener A draft");
    let nonce_upper = Draft {
        nonce: draft.nonce.to_uppercase(),
        ..draft.clone()
    };
    assert_eq!(first.submit(&nonce_upper).status, 400);

    let initial = first.send(&draft);
    let id = confirmed(&initial, &rig);
    let changed_body = Draft {
        body: "different text".to_owned(),
        ..draft.clone()
    };
    let changed_route = Draft {
        route: "0".repeat(64),
        ..draft.clone()
    };
    assert_ne!(draft.route, changed_route.route);
    first.submit(&changed_body).expect(409, "error", MISMATCH);
    first.submit(&changed_route).expect(409, "error", MISMATCH);
    let replayed = first.submit(&draft);
    replayed.expect(200, "outcome", "sent");
    assert_eq!(replayed.value, initial.value);
    let port = first.handle().addr().port();
    drop(first);

    let second = Web::live(&rig, &time, port);
    assert_ne!(second.route(&rig), route);
    let replayed = second.submit(&draft);
    replayed.expect(200, "outcome", "sent");
    assert_eq!(replayed.value, initial.value);
    second.submit(&changed_body).expect(409, "error", MISMATCH);
    second.submit(&changed_route).expect(409, "error", MISMATCH);
    second.submit(&unused).expect(410, "error", EXPIRED);
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(openings(&rig), [id]);
}

fn keep_bearer_through(web: &Web, time: &TestClock, mut seconds: u64) {
    const HOP: u64 = 10 * 60 * 60;
    while seconds > HOP {
        time.advance(HOP);
        assert_eq!(web.get("/api/nonce").status, 200);
        seconds -= HOP;
    }
    time.advance(seconds);
}

#[test]
fn nonce_age_advances_despite_a_wall_clock_rollback_and_a_pruned_retry_is_gone() {
    let rig = role_rig("wcage");
    let time = TestClock::new();
    let web = Web::live(&rig, &time, 0);
    let route = web.route(&rig);
    let boundary = web.draft(&route, "the 24-hour edge is still current");
    let expired = web.draft(&route, "this untouched nonce expires");
    let completed = web.draft(&route, TEXT);
    let first_id = confirmed(&web.send(&completed), &rig);

    time.wall.store(EPOCH - 3600, Ordering::SeqCst);
    keep_bearer_through(&web, &time, DAY);
    let edge_id = confirmed(&web.send(&boundary), &rig);
    time.advance(1);
    web.submit(&expired).expect(410, "error", EXPIRED);
    assert_eq!(rig.enter_count(), 2);
    assert_eq!(openings(&rig), [first_id.clone(), edge_id.clone()]);

    keep_bearer_through(&web, &time, 6 * DAY);
    let claims = Claims::open(&rig.scratch);
    if let Lookup::Known(initial) = claims.lookup(&completed.claim_name()) {
        claims.prune(initial.created + 7 * DAY + 1);
    }
    assert!(matches!(
        claims.lookup(&completed.claim_name()),
        Lookup::Absent
    ));
    web.submit(&completed).expect(410, "error", EXPIRED);
    assert_eq!(rig.enter_count(), 2);
    assert_eq!(openings(&rig), [first_id, edge_id]);
}

#[test]
fn an_unreadable_existing_claim_blocks_fresh_input_even_for_a_valid_nonce() {
    let rig = role_rig("wcdamage");
    let time = TestClock::new();
    let web = Web::live(&rig, &time, 0);
    let route = web.route(&rig);
    let badly_written = web.draft(&route, TEXT);
    let not_a_file = web.draft(&route, TEXT);
    std::fs::create_dir_all(rig.scratch.join("web/claims"))
        .unwrap_or_else(|error| panic!("claim fixture directory: {error}"));
    std::fs::write(claim_file(&rig, &badly_written), "ae-web-claim 1\npartial")
        .unwrap_or_else(|error| panic!("claim fixture bytes: {error}"));
    std::fs::create_dir(claim_file(&rig, &not_a_file))
        .unwrap_or_else(|error| panic!("claim fixture node: {error}"));
    for draft in [&badly_written, &not_a_file] {
        let reply = web.submit(draft);
        reply.expect(200, "outcome", "unknown");
        reply.expect(200, "words", UNKNOWN);
    }
    assert_eq!(rig.enter_count(), 0);
    assert!(openings(&rig).is_empty());
    let control = confirmed(
        &web.send(&web.draft(&route, "control on an unclaimed nonce")),
        &rig,
    );
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(openings(&rig), [control]);
}

#[test]
fn a_same_uuid_pair_change_refuses_the_route_both_before_queue_and_before_claim() {
    const BUSY: &str = include_str!("../../fixtures/harness-state/claude-busy-167x40.txt");
    const IDLE: &str = include_str!("../../fixtures/harness-state/claude-idle-167x40.txt");
    let rig = framed_role_rig("wcpair", BUSY);
    let time = TestClock::new();
    let web = Web::live(&rig, &time, 0);
    let shown = web.route(&rig);
    let stale = web.draft(&shown, TEXT);
    change_meta(&rig, "seat.worker.0=side-old", "seat.worker.0=side-new");
    web.submit(&stale).expect(409, "error", CHANGED);
    assert!(matches!(lookup(&rig, &stale), Lookup::Absent));

    time.advance(1);
    let current = web.route(&rig);
    assert_ne!(current, shown);
    let waiting = web.draft(&current, "pair changes between enqueue and admission");
    web.submit(&waiting).expect(202, "state", "queued");
    assert!(matches!(lookup(&rig, &waiting), Lookup::Absent));
    change_meta(&rig, "seat.worker.0=side-new", "seat.worker.0=side-again");
    std::fs::write(rig.scratch.join("control"), IDLE)
        .unwrap_or_else(|error| panic!("draw idle after changing the pair: {error}"));
    rig.frame_barrier();
    time.advance(10);
    web.wait_outcome(&waiting).expect(409, "error", CHANGED);
    assert!(matches!(lookup(&rig, &waiting), Lookup::Absent));
    assert_eq!(rig.enter_count(), 0);
    assert!(rig.wire().is_empty());
    assert!(openings(&rig).is_empty());

    time.advance(1);
    let fresh = web.route(&rig);
    assert_ne!(fresh, current);
    let control = confirmed(&web.send(&web.draft(&fresh, TEXT)), &rig);
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(openings(&rig), [control]);
    web.submit(&waiting).expect(409, "error", CHANGED);
}

#[test]
fn a_same_seat_launch_change_after_admission_refuses_before_any_input() {
    let rig = role_rig("wclaunch");
    let time = TestClock::new();
    let (hooks, pause) = Pause::at(Cut::BeforeInput);
    let web = Web::with_hook(&rig, &time, hooks);
    let cut = pause;
    let route = web.route(&rig);
    let draft = web.draft(&route, TEXT);
    web.submit(&draft).expect(202, "state", "queued");
    let claimed_id = cut.reached();
    change_meta(&rig, "launch_id.main=tok-rig", "launch_id.main=tok-new");
    cut.finish(Flow::Go);

    let refused = web.wait_outcome(&draft);
    refused.expect(200, "outcome", "refused");
    assert_eq!(text(&refused.value, "id"), claimed_id);
    assert!(!text(&refused.value, "words").is_empty());
    assert_eq!(rig.enter_count(), 0);
    assert!(!ae::deliver::input_busy(
        &rig.server(),
        &rig.pane,
        ae::tool::InputModel::BorderDelimited
    ));
    assert!(openings(&rig).is_empty());

    time.advance(1);
    let fresh = web.route(&rig);
    assert_ne!(fresh, route);
    let control = confirmed(&web.send(&web.draft(&fresh, TEXT)), &rig);
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(openings(&rig), [control]);
}

fn seed_unaccepted_asks(rig: &Rig, count: u32) -> Vec<String> {
    let mut expected_ids = Vec::new();
    for number in 1..=count {
        let id = format!("ae-20261122T200000Z-{number:08x}");
        let opening = Value::obj([
            ("ts", Value::str("2026-11-22T20:00:00Z")),
            ("actor", Value::str("console:local")),
            ("action", Value::str("ask")),
            ("target", Value::str("tui")),
            ("actor_session", Value::str(rig.session.as_str())),
            ("target_session", Value::str(rig.session.as_str())),
            ("target_slot", Value::str("main")),
            ("ref", Value::str(id.as_str())),
        ]);
        ae::store::open(&rig.dir)
            .append_event(&format!("{}\n", opening.render()))
            .unwrap_or_else(|error| panic!("seed an open console ask: {error}"));
        expected_ids.push(id);
    }
    expected_ids
}

#[test]
fn owner_can_use_the_tenth_slot_and_the_eleventh_waits_at_the_cap() {
    let rig = role_rig("wccap");
    let time = TestClock::new();
    let web = Web::live(&rig, &time, 0);
    let route = web.route(&rig);
    let mut expected_ids = seed_unaccepted_asks(&rig, 9);
    let tenth = confirmed(&web.send(&web.draft(&route, TEXT)), &rig);
    expected_ids.push(tenth);
    let draft = web.draft(&route, "the eleventh open owner ask");
    web.submit(&draft).expect(202, "state", "queued");
    let held = await_evidence(CARRY_WAIT, || {
        let reply = web.submit(&draft);
        assert_eq!(reply.status, 202, "{}", reply.value.render());
        (reply.value.get_str("words") == Some("queued (0 ahead, waiting: cap-full)"))
            .then_some(reply)
    })
    .unwrap_or_else(|| panic!("the draft did not wait for space under the cap"));
    held.expect(202, "state", "queued");
    assert!(matches!(lookup(&rig, &draft), Lookup::Absent));
    assert_eq!(rig.enter_count(), 1);
    assert_eq!(openings(&rig), expected_ids);
}

#[test]
fn telegram_opens_the_tenth_ask_and_explains_the_eleventh_refusal() {
    use ae::telegram::Echoes;
    use ae::telegram::bridge::SharedChat;
    use ae::telegram::inbound::{Origin, Refusal, Submit as _, Submitted};
    use ae::telegram::routing::Target;

    let rig = Rig::compact("tgcap");
    let chat = SharedChat {
        root: rig.scratch.clone(),
        echoes: Echoes::default(),
    };
    let target = Target {
        session: rig.session.clone(),
        dir: rig.dir.clone(),
        session_id: super::COMPACT_UUID.to_owned(),
        pair: vec!["tui".to_owned()],
        seat: Some("tui".to_owned()),
    };
    let origin = Origin {
        update_id: 7,
        date: 1_800_000_000,
        from_id: "42".to_owned(),
    };
    let mut expected_ids = seed_unaccepted_asks(&rig, 9);
    expected_ids.push(origin.request_id());
    assert_eq!(
        chat.submit(&target, "tenth phone ask", &origin),
        Submitted::Sent {
            id: origin.request_id(),
            seat: "tui".to_owned(),
            note: None,
        }
    );

    let next = Origin {
        update_id: 8,
        ..origin
    };
    let refusal = chat.submit(&target, "eleventh phone ask", &next);
    let Submitted::No(Refusal::Transient, words) = refusal else {
        panic!("eleventh phone ask was not refused: {refusal:?}");
    };
    assert!(words.contains("cap-full: 10/10"), "{words}");
    for id in &expected_ids {
        assert!(words.contains(id), "missing open id {id}: {words}");
    }
    assert_eq!(openings(&rig), expected_ids);
    assert_eq!(rig.enter_count(), 1);
}

struct ExecFailure {
    delivery_hook: Arc<dyn Hooks>,
    called: Sender<Vec<String>>,
    release: Mutex<Receiver<()>>,
}

impl Hooks for ExecFailure {
    fn at(&self, point: Point) -> Flow {
        self.delivery_hook.at(point)
    }

    fn exec(&self, argv: &[String]) -> std::io::Error {
        let _ = self.called.send(argv.to_vec());
        let _ = self
            .release
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .recv_timeout(Duration::from_mins(1));
        std::io::Error::other("exec fixture refusal")
    }
}

#[test]
fn reads_and_duplicate_retries_continue_during_a_send_and_follow_reopens_after_failure() {
    let rig = role_rig("wcqueue");
    let time = TestClock::new();
    let (delivery_hook, pause) = Pause::at(Cut::BeforeInput);
    let (called, watched) = mpsc::channel();
    let (unblock_exec, release) = mpsc::channel();
    let hooks = Arc::new(ExecFailure {
        delivery_hook,
        called,
        release: Mutex::new(release),
    });
    let web = Web::with_hook(&rig, &time, hooks);
    let cut = pause;
    let route = web.route(&rig);
    let first = web.draft(&route, "carrying one");
    let second = web.draft(&route, "queued two");
    let third = web.draft(&route, "queued three");
    let fourth = web.draft(&route, "queued four");
    let fifth = web.draft(&route, "cannot enter the closed gate");
    web.submit(&first).expect(202, "state", "queued");
    let first_id = cut.reached();

    assert!(matches!(
        web.handle().follow(&[], Duration::ZERO),
        Followed::Busy
    ));
    assert!(matches!(watched.try_recv(), Err(mpsc::TryRecvError::Empty)));
    web.submit(&second).expect(202, "state", "queued");
    assert!(matches!(lookup(&rig, &second), Lookup::Absent));
    web.submit(&second).expect(202, "state", "queued");
    let conflict = Draft {
        body: "other pending text".to_owned(),
        ..second.clone()
    };
    web.submit(&conflict).expect(409, "error", MISMATCH);
    web.submit(&third).expect(202, "state", "queued");
    web.submit(&fourth).expect(202, "state", "queued");
    assert!(matches!(lookup(&rig, &fourth), Lookup::Absent));
    time.advance(1);
    assert_eq!(web.get("/api/state").status, 200);
    assert_eq!(web.get("/api/nonce").status, 200);
    assert_eq!(rig.enter_count(), 0);

    let argv = vec!["/fixture/ae-successor".to_owned(), "web".to_owned()];
    // The carry ends and the queue behind it delivers in order. Only then is
    // nothing queued, paused or carried, and only then does a follow replace
    // the process.
    cut.finish(Flow::Go);
    confirmed(&web.wait_outcome(&fourth), &rig);
    std::thread::scope(|scope| {
        let unblock = unblock_exec;
        let follow = scope.spawn(|| web.handle().follow(&argv, CARRY_WAIT));
        let actual_argv = watched
            .recv_timeout(CARRY_WAIT)
            .unwrap_or_else(|error| panic!("quiescent exec: {error}"));
        assert_eq!(actual_argv, argv);
        assert_eq!(rig.enter_count(), 4);
        let ids = openings(&rig);
        assert_eq!(ids.len(), 4);
        assert_eq!(ids[0], first_id);
        for expected in ["carrying one", "queued two", "queued three", "queued four"] {
            assert_eq!(rig.submitted().matches(expected).count(), 1);
        }
        assert_eq!(web.get("/api/state").status, 200);
        let closed = web.submit(&fifth);
        closed.expect(503, "error", "busy, retry");
        // The stable `error` word stays; `why` names the closed gate, so the
        // page can tell the owner the draft was not accepted and why.
        assert_eq!(
            closed.value.get_str("why"),
            Some("ae web is switching to a new version"),
            "{}",
            closed.value.render()
        );
        assert!(matches!(lookup(&rig, &fifth), Lookup::Absent));
        unblock
            .send(())
            .unwrap_or_else(|_| panic!("exec fixture was still blocked"));
        let result = follow
            .join()
            .unwrap_or_else(|_| panic!("follow test thread"));
        assert!(matches!(result, Followed::Failed(why) if why == "exec fixture refusal"));
    });

    let fresh = confirmed(&web.send(&fifth), &rig);
    assert_eq!(rig.enter_count(), 5);
    assert_eq!(openings(&rig).last(), Some(&fresh));
}

/// A draft held by a busy seat keeps a pending follow from closing admission:
/// each follow of the watcher, repeated as it is every few seconds, answers busy
/// at once, a new post is still accepted and named, and nothing is replaced.
#[test]
fn a_pending_follow_never_closes_admission_while_a_draft_waits() {
    const ROUNDS: usize = 3;
    let rig = role_rig("wcfollowopen");
    let time = TestClock::new();
    let (delivery_hook, cut) = Pause::at(Cut::BeforeInput);
    let (called, watched) = mpsc::channel();
    let (_unblock_exec, release) = mpsc::channel();
    let hooks = Arc::new(ExecFailure {
        delivery_hook,
        called,
        release: Mutex::new(release),
    });
    let web = Web::with_hook(&rig, &time, hooks);
    let route = web.route(&rig);
    let held = web.draft(&route, "carrying at the busy seat");
    web.submit(&held).expect(202, "state", "queued");
    let _carrying = cut.reached();
    let argv = vec!["/fixture/ae-successor".to_owned(), "web".to_owned()];
    let mut later = vec![web.draft(&route, "waits behind the carry")];
    for round in 0..ROUNDS {
        later.push(web.draft(&route, &format!("posted beside follow {round}")));
    }
    web.submit(&later[0]).expect(202, "state", "queued");
    for post in &later[1..] {
        // The follow waits as long as the real one: it must return before that.
        let (done, answered) = mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _ = done.send(web.handle().follow(&argv, Duration::from_secs(20)));
            });
            let followed = answered.recv_timeout(Duration::from_secs(5));
            assert!(
                matches!(followed, Ok(Followed::Busy)),
                "a follow with a draft waiting answers busy at once: {followed:?}"
            );
        });
        let reply = web.submit(post);
        reply.expect(202, "state", "queued");
        assert!(
            !text(&reply.value, "id").is_empty() && !text(&reply.value, "words").is_empty(),
            "a named 202: {}",
            reply.value.render()
        );
    }
    assert!(matches!(watched.try_recv(), Err(mpsc::TryRecvError::Empty)));
    assert_eq!(rig.enter_count(), 0, "nothing was typed while it waited");

    cut.finish(Flow::Go);
    let last = later.last().unwrap_or_else(|| panic!("posted drafts"));
    confirmed(&web.wait_outcome(last), &rig);
    assert_eq!(rig.enter_count(), 1 + later.len());
}

/// With only a carry in flight, a follow that may wait does not replace the
/// process early. It replaces it once the carry settles, and admission is
/// closed from then until the exec fails and the listener reopens it.
#[test]
fn a_follow_replaces_the_process_once_the_only_carry_in_flight_settles() {
    let rig = role_rig("wcfollowcarry");
    let time = TestClock::new();
    let (delivery_hook, cut) = Pause::at(Cut::BeforeInput);
    let (called, watched) = mpsc::channel();
    let (unblock_exec, release) = mpsc::channel();
    let hooks = Arc::new(ExecFailure {
        delivery_hook,
        called,
        release: Mutex::new(release),
    });
    let web = Web::with_hook(&rig, &time, hooks);
    let route = web.route(&rig);
    let carrying = web.draft(&route, "the only carry");
    let after = web.draft(&route, "cannot enter the closed gate");
    web.submit(&carrying).expect(202, "state", "queued");
    let _id = cut.reached();
    let argv = vec!["/fixture/ae-successor".to_owned(), "web".to_owned()];
    std::thread::scope(|scope| {
        let follow = scope.spawn(|| web.handle().follow(&argv, CARRY_WAIT));
        assert!(
            watched.recv_timeout(Duration::from_millis(500)).is_err(),
            "no exec while the carry is in flight"
        );
        cut.finish(Flow::Go);
        let actual_argv = watched
            .recv_timeout(CARRY_WAIT)
            .unwrap_or_else(|error| panic!("exec once the carry settled: {error}"));
        assert_eq!(actual_argv, argv);
        assert_eq!(rig.enter_count(), 1);
        let closed = web.submit(&after);
        closed.expect(503, "error", "busy, retry");
        assert_eq!(
            closed.value.get_str("why"),
            Some("ae web is switching to a new version")
        );
        unblock_exec
            .send(())
            .unwrap_or_else(|_| panic!("exec fixture was still blocked"));
        let result = follow
            .join()
            .unwrap_or_else(|_| panic!("follow test thread"));
        assert!(matches!(result, Followed::Failed(why) if why == "exec fixture refusal"));
    });
    confirmed(&web.send(&after), &rig);
    assert_eq!(rig.enter_count(), 2);
}

/// A carry in flight that ends paused (its outcome is not proven) is a draft
/// that can stay: a follow that may wait 50 s answers busy within seconds and
/// replaces nothing, and a new post is accepted behind it.
#[test]
fn a_follow_answers_busy_at_once_when_the_carry_in_flight_pauses() {
    let rig = role_rig("wcfollowpause");
    let time = TestClock::new();
    let (delivery_hook, cut) = Pause::at(Cut::BeforeInput);
    let (called, watched) = mpsc::channel();
    let (_unblock_exec, release) = mpsc::channel();
    let hooks = Arc::new(ExecFailure {
        delivery_hook,
        called,
        release: Mutex::new(release),
    });
    let web = Web::with_hook(&rig, &time, hooks);
    let route = web.route(&rig);
    let carrying = web.draft(&route, "the carry that pauses");
    let behind = web.draft(&route, "posted after the pause");
    web.submit(&carrying).expect(202, "state", "queued");
    let _id = cut.reached();
    let argv = vec!["/fixture/ae-successor".to_owned(), "web".to_owned()];
    let (done, answered) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _ = done.send(web.handle().follow(&argv, CARRY_WAIT));
        });
        cut.finish(Flow::Halt);
        let followed = answered.recv_timeout(Duration::from_secs(10));
        assert!(
            matches!(followed, Ok(Followed::Busy)),
            "a follow whose carry paused answers busy at once: {followed:?}"
        );
    });
    assert!(matches!(watched.try_recv(), Err(mpsc::TryRecvError::Empty)));
    assert_eq!(rig.enter_count(), 0, "the halted carry typed nothing");
    web.submit(&behind).expect(202, "state", "queued");
}

#[allow(
    clippy::expect_used,
    reason = "the frozen spec uses expect in its fixtures and its bytes stay as nav froze them"
)]
#[path = "web_verdict_spec.rs"]
mod web_verdict_spec;

#[allow(
    clippy::expect_used,
    clippy::items_after_statements,
    reason = "the frozen spec uses expect and a late use in its fixtures and its bytes stay as nav froze them"
)]
#[path = "web_decide_spec.rs"]
mod web_decide_spec;

#[path = "web_queue_spec.rs"]
mod web_queue_spec;

// SCRATCH [DEBUG-fx]
static FORCE_BLOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[test]
fn flakefix_blocked_listener_restart() {
    FORCE_BLOCKED.store(true, Ordering::SeqCst);
    let rig = role_rig("fxblocked");
    let web = Web::live(&rig, &TestClock::new(), 0);
    assert_ne!(web.addr.port(), 55604, "the refused port was kept");
    assert_eq!(web.get("/api/nonce").status, 200);
    panic!(
        "[DEBUG-fx] GREEN: a listener forced onto 55604 was restarted on {}",
        web.addr
    );
}

#[test]
fn flakefix_census() {
    use std::sync::atomic::{AtomicU32, AtomicUsize};
    let mut addrs = Vec::new();
    for _ in 0..16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        addrs.push(listener.local_addr().expect("addr"));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                drop(stream);
            }
        });
    }
    let addrs = Arc::new(addrs);
    let total: usize = 300_000;
    let seen: Arc<Vec<AtomicU32>> = Arc::new((0..65536).map(|_| AtomicU32::new(0)).collect());
    let fails = Arc::new(Mutex::new(Vec::new()));
    let next = Arc::new(AtomicUsize::new(0));
    let started = Instant::now();
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let (addrs, seen, fails, next) =
                (addrs.clone(), seen.clone(), fails.clone(), next.clone());
            std::thread::spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= total {
                        break;
                    }
                    let begun = Instant::now();
                    match TcpStream::connect_timeout(&addrs[i % 16], SOCKET_WAIT) {
                        Ok(tcp) => {
                            if let Ok(local) = tcp.local_addr() {
                                seen[usize::from(local.port())].fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        Err(error) => fails
                            .lock()
                            .expect("lock")
                            .push(format!("{error} after {:?}", begun.elapsed())),
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("join");
    }
    let missing: Vec<usize> = (49152..=65535)
        .filter(|port| seen[*port].load(Ordering::SeqCst) == 0)
        .collect();
    let counts: Vec<u32> = (49152..=65535)
        .map(|p| seen[p].load(Ordering::SeqCst))
        .collect();
    eprintln!(
        "[DEBUG-fx] CENSUS old call: {total} connects in {:?}, failed {}: {:?}; ephemeral ports never seen as a client port: {missing:?}; per-port count min {:?} max {:?}",
        started.elapsed(),
        fails.lock().expect("lock").len(),
        fails.lock().expect("lock"),
        counts.iter().filter(|c| **c > 0).min(),
        counts.iter().max(),
    );
    let slow = Arc::new(Mutex::new(Vec::new()));
    let died = Arc::new(AtomicUsize::new(0));
    let next = Arc::new(AtomicUsize::new(0));
    let started = Instant::now();
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let (addrs, slow, died, next) =
                (addrs.clone(), slow.clone(), died.clone(), next.clone());
            std::thread::spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= total {
                        break;
                    }
                    let begun = Instant::now();
                    let addr = addrs[i % 16];
                    match std::panic::catch_unwind(|| connect(addr)) {
                        Ok(_) => {
                            if begun.elapsed() > Duration::from_millis(1500) {
                                slow.lock().expect("lock").push(begun.elapsed());
                            }
                        }
                        Err(_) => {
                            died.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("join");
    }
    panic!(
        "[DEBUG-fx] CENSUS connect(): {total} connects in {:?}, panicked {}, slower than 1.5 s (a retry happened) {}: {:?}",
        started.elapsed(),
        died.load(Ordering::SeqCst),
        slow.lock().expect("lock").len(),
        slow.lock().expect("lock"),
    );
}
