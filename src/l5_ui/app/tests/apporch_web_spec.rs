//! Web handoff acceptance for apporch. The test substitutes only the OS
//! browser launch, the clock and the web view's data source. The channel,
//! code mint, HTTP exchange and authenticated poll run on real sockets.

#![allow(
    clippy::disallowed_methods,
    reason = "this spec inspects its own short-lived private sockets and files"
)]

use std::ffi::OsString;
use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::Root;
use crate::store::private::PrivateDir;
use crate::web::{
    clock::ManualClock,
    local_link::{self, Failure},
    server::{self, NoProbe, Options, Running},
    state::{Read, Source},
};

const WAIT: Duration = Duration::from_secs(5);
type Opener = fn(&Path, &[OsString], &[u8]) -> io::Result<()>;

#[cfg(target_os = "macos")]
struct StubStart {
    ports: std::cell::RefCell<Vec<u16>>,
    error: Option<&'static str>,
}

#[cfg(target_os = "macos")]
impl local_link::Starter for StubStart {
    fn start(&self, port: u16) -> Result<(), String> {
        self.ports.borrow_mut().push(port);
        self.error.map_or(Ok(()), |text| Err(text.to_owned()))
    }

    fn alive(&self) -> bool {
        true
    }
}

#[cfg(target_os = "macos")]
fn owned_port() -> std::net::TcpListener {
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("owned loopback port")
}

#[cfg(target_os = "macos")]
#[test]
fn the_app_reports_a_held_state_root_and_an_occupied_port_without_launching() {
    let root = Root::new("awbusy");
    let web = root.0.join("web");
    std::fs::create_dir(&web).expect("owned web directory");
    let lock = crate::store::lock(&web.join("lock"), Duration::ZERO).expect("owned lock");
    let listener = owned_port();
    let port = listener.local_addr().expect("owned address").port();
    let starter = StubStart {
        ports: std::cell::RefCell::new(Vec::new()),
        error: None,
    };
    let open = || local_link::open_or_start(&root.0, port, WAIT, &starter, &|_| {});
    let held = open();
    assert!(held.contains("another ae web runs for this state root"));
    assert!(starter.ports.borrow().is_empty());

    drop(lock);
    let busy = open();
    assert!(busy.contains(&format!("port {port} in use")));
    assert!(starter.ports.borrow().is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn the_app_reports_command_error_text_and_bounds_the_readiness_wait() {
    let root = Root::new("awwait");
    let listener = owned_port();
    let port = listener.local_addr().expect("owned address").port();
    drop(listener);
    let failure = StubStart {
        ports: std::cell::RefCell::new(Vec::new()),
        error: Some("fixture tmux cannot create the session"),
    };
    let line = local_link::open_or_start(&root.0, port, WAIT, &failure, &|_| {});
    assert!(line.contains("fixture tmux cannot create the session"));
    assert_eq!(line.lines().count(), 1);
    assert_eq!(*failure.ports.borrow(), [port]);

    let silent = StubStart {
        ports: std::cell::RefCell::new(Vec::new()),
        error: None,
    };
    let before = Instant::now();
    let line =
        local_link::open_or_start(&root.0, port, Duration::from_millis(100), &silent, &|_| {});
    assert!(line.contains("did not become ready"));
    assert!(
        before.elapsed() < WAIT,
        "the supplied readiness bound applies"
    );
    assert_eq!(*silent.ports.borrow(), [port]);
}

struct NoChat;
impl Source for NoChat {
    fn read(&self) -> Read {
        Read::default()
    }
}

fn request(addr: SocketAddr, wire: &str) -> String {
    let mut stream = TcpStream::connect_timeout(&addr, WAIT).expect("scratch web");
    stream.set_read_timeout(Some(WAIT)).expect("read limit");
    stream.set_write_timeout(Some(WAIT)).expect("write limit");
    stream.write_all(wire.as_bytes()).expect("wire request");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("HTTP response");
    response
}

fn redeem(addr: SocketAddr, code: &str) -> String {
    let body = format!(r#"{{"code":"{code}"}}"#);
    request(
        addr,
        &format!(
            "POST /api/session HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

fn code_from(payload: &str, prefix: &str, suffix: &str) -> String {
    let code = payload
        .strip_prefix(prefix)
        .and_then(|tail| tail.strip_suffix(suffix))
        .expect("exact credential framing");
    assert!(
        code.len() == 32
            && code
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "the fragment has 32 lowercase hex digits"
    );
    code.to_owned()
}

fn record_opener(
    root: PathBuf,
    addr: SocketAddr,
    codes: Arc<Mutex<Vec<String>>>,
) -> impl Fn(&Path, &[OsString], &[u8]) -> io::Result<()> {
    move |program, args, stdin| {
        assert!(
            program == Path::new("/usr/bin/osascript") && args.len() == 1 && args[0] == "-",
            "osascript consumes stdin and its only argument is a dash"
        );
        let payload = std::str::from_utf8(stdin).expect("stdin has the AppleScript line");
        let code = code_from(
            payload,
            &format!("open location \"http://{addr}/#c="),
            "\"\n",
        );
        no_published_code(&root, &code);
        codes.lock().expect("browser boundary").push(code);
        Ok(())
    }
}

fn code_at(codes: &Mutex<Vec<String>>, index: usize) -> String {
    codes.lock().expect("browser boundary")[index].clone()
}

fn assert_socket_reply(socket: &Path, expected: &[u8]) {
    let client = UnixStream::connect(socket).expect("the live socket");
    // macOS may reject a timeout once the peer has closed the stream.
    drop(client.set_read_timeout(Some(WAIT)));
    let mut bytes = Vec::new();
    client
        .take(64)
        .read_to_end(&mut bytes)
        .expect("complete socket reply");
    assert!(bytes == expected, "the socket returns only its status line");
}

struct Web {
    running: Arc<Running>,
    clock: Arc<ManualClock>,
    printed: Arc<Mutex<Vec<String>>>,
}

fn server() -> Web {
    let clock = Arc::new(ManualClock::new(1_795_000_000));
    let printed = Arc::new(Mutex::new(Vec::new()));
    let lines = Arc::clone(&printed);
    let running = server::start(Options {
        port: 0,
        clock: clock.clone(),
        source: Arc::new(NoChat),
        probe: Arc::new(NoProbe),
        links: Arc::new(move |line| {
            lines
                .lock()
                .expect("fixture terminal")
                .push(line.to_owned());
        }),
        version: "apporch-fixture".to_owned(),
    })
    .expect("start the real web listener");
    Web {
        running: Arc::new(running),
        clock,
        printed,
    }
}

fn private_web(root: &Path) -> PrivateDir {
    std::fs::create_dir(root.join("web")).expect("scratch web directory");
    PrivateDir::open(root, "web").expect("held private web directory")
}

/// Look for a credential in every regular file in this small scratch root.
fn no_published_code(at: &Path, code: &str) {
    for entry in std::fs::read_dir(at).expect("scratch directory census") {
        let entry = entry.expect("directory entry");
        let path = entry.path();
        let kind = entry.file_type().expect("scratch node type");
        if kind.is_dir() {
            no_published_code(&path, code);
        }
        if kind.is_file() {
            let bytes = std::fs::read(&path).expect("scratch file bytes");
            assert!(
                !bytes
                    .windows(code.len())
                    .any(|part| part == code.as_bytes()),
                "code in a state-root file"
            );
        }
    }
}

#[test]
fn the_private_listener_hands_the_browser_a_fresh_single_use_sign_in() {
    let root = Root::new("ao-web");
    let dir = private_web(&root.0);
    let Web {
        running,
        clock,
        printed,
    } = server();
    let addr = running.addr();
    assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);
    let codes = Arc::new(Mutex::new(Vec::new()));
    let serving = local_link::serve_with(
        &dir,
        Arc::clone(&running),
        Some(record_opener(root.0.clone(), addr, Arc::clone(&codes))),
    )
    .expect("private channel");
    let socket = root.0.join("web/link.sock");
    let stat = std::fs::symlink_metadata(&socket).expect("private socket");
    assert!(stat.file_type().is_socket());
    assert_eq!(stat.mode() & 0o777, 0o600);
    let parent = std::fs::metadata(root.0.join("web")).expect("private directory");
    assert_eq!(parent.mode() & 0o777, 0o700);
    assert_eq!(parent.uid(), stat.uid());

    assert_socket_reply(&socket, b"opened\n");
    let first = code_at(&codes, 0);
    assert!(
        !running.link().contains(&first),
        "the opener gets its own code"
    );
    let startup = code_from(&running.link(), &format!("http://{addr}/#c="), "");
    no_published_code(&root.0, &startup);
    no_published_code(&root.0, &first);

    clock.advance(Duration::from_secs(599));
    let reply = redeem(addr, &first);
    assert!(
        reply.starts_with("HTTP/1.1 200 "),
        "the 599 s code signs in"
    );
    let (_, body) = reply.split_once("\r\n\r\n").expect("response body");
    let auth = crate::json::parse(body).expect("session response");
    let bearer = auth.get_str("session").expect("session secret");
    let poll = request(
        addr,
        &format!(
            "GET /api/state HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {bearer}\r\n\r\n"
        ),
    );
    assert!(
        poll.starts_with("HTTP/1.1 200 "),
        "the browser is signed in"
    );
    assert!(
        printed.lock().expect("fixture terminal").is_empty(),
        "opening and signing in never writes to the web terminal"
    );
    assert!(
        !redeem(addr, &first).starts_with("HTTP/1.1 200 "),
        "the used code is spent"
    );
    assert_eq!(local_link::ask(&root.0), Ok(()));
    let second = code_at(&codes, 1);
    assert!(
        first != second && startup != second,
        "fresh code for the new open"
    );
    no_published_code(&root.0, &second);
    clock.advance(Duration::from_secs(601));
    assert!(
        !redeem(addr, &second).starts_with("HTTP/1.1 200 "),
        "the unused 601 s code has expired"
    );
    assert!(
        printed
            .lock()
            .expect("fixture terminal")
            .iter()
            .all(|line| !line.contains(&first) && !line.contains(&second)),
        "the web terminal never receives a code minted for the app"
    );
    drop(serving);
    assert!(!socket.exists(), "stopping the channel removes its socket");
    assert_eq!(local_link::ask(&root.0), Err(Failure::NotRunning));
}

fn printed_code(printed: &Mutex<Vec<String>>, addr: SocketAddr) -> String {
    let lines = printed.lock().expect("fixture terminal");
    let [line] = lines.as_slice() else {
        panic!("the terminal gets exactly one fresh link");
    };
    code_from(line, &format!("ae web: new link http://{addr}/#c="), "")
}

#[test]
fn app_open_requests_have_a_ten_second_gap_and_keep_one_app_code() {
    let root = Root::new("ao-limited");
    let dir = private_web(&root.0);
    let Web {
        running,
        clock,
        printed,
    } = server();
    let addr = running.addr();
    let codes = Arc::new(Mutex::new(Vec::new()));
    let _serving = local_link::serve_with(
        &dir,
        Arc::clone(&running),
        Some(record_opener(root.0.clone(), addr, Arc::clone(&codes))),
    )
    .expect("private channel");
    let socket = root.0.join("web/link.sock");
    assert_socket_reply(&socket, b"opened\n");
    let first = code_at(&codes, 0);
    clock.advance(Duration::from_secs(9));
    assert_socket_reply(&socket, b"refused\n");
    assert_eq!(codes.lock().expect("browser boundary").len(), 1);
    let terminal = printed_code(&printed, addr);
    no_published_code(&root.0, &terminal);

    clock.advance(Duration::from_secs(1));
    assert_socket_reply(&socket, b"opened\n");
    let second = code_at(&codes, 1);
    assert!(first != second, "a later open gets a different code");
    assert!(redeem(addr, &second).starts_with("HTTP/1.1 200 "));
    assert!(redeem(addr, &terminal).starts_with("HTTP/1.1 200 "));
    let startup = code_from(&running.link(), &format!("http://{addr}/#c="), "");
    assert!(redeem(addr, &startup).starts_with("HTTP/1.1 200 "));
    assert!(
        !redeem(addr, &first).starts_with("HTTP/1.1 200 "),
        "the latest app code replaces the earlier app code only"
    );
}

#[test]
fn without_an_opener_the_terminal_gets_the_link_and_the_socket_only_refuses() {
    let root = Root::new("ao-manual");
    let dir = private_web(&root.0);
    let Web {
        running, printed, ..
    } = server();
    let addr = running.addr();
    let _serving = local_link::serve_with(&dir, running, None::<Opener>).expect("private channel");
    assert_socket_reply(&root.0.join("web/link.sock"), b"refused\n");
    assert_eq!(
        local_link::open(&root.0),
        "open the newest link from the ae web terminal"
    );
    let terminal = printed_code(&printed, addr);
    no_published_code(&root.0, &terminal);
    assert!(redeem(addr, &terminal).starts_with("HTTP/1.1 200 "));
}

#[test]
fn a_failed_opener_refuses_requests_a_terminal_link_and_counts_for_the_gap() {
    let root = Root::new("ao-failed");
    let dir = private_web(&root.0);
    let Web {
        running,
        clock,
        printed,
    } = server();
    let addr = running.addr();
    let codes = Arc::new(Mutex::new(Vec::new()));
    let record = record_opener(root.0.clone(), addr, Arc::clone(&codes));
    let fail = move |program: &Path, args: &[OsString], stdin: &[u8]| {
        record(program, args, stdin)?;
        Err(io::Error::other("the fixture opener failed"))
    };
    let _serving = local_link::serve_with(&dir, running, Some(fail)).expect("private channel");
    let socket = root.0.join("web/link.sock");
    assert_socket_reply(&socket, b"refused\n");
    let terminal = printed_code(&printed, addr);
    no_published_code(&root.0, &terminal);
    clock.advance(Duration::from_secs(9));
    assert_socket_reply(&socket, b"refused\n");
    assert_eq!(codes.lock().expect("browser boundary").len(), 1);
    assert!(redeem(addr, &terminal).starts_with("HTTP/1.1 200 "));
}

#[test]
fn another_state_roots_live_channel_does_not_count_as_this_roots_listener() {
    let other = Root::new("ao-other");
    let dir = private_web(&other.0);
    let Web { running, .. } = server();
    let codes = Arc::new(Mutex::new(Vec::new()));
    let opener = record_opener(other.0.clone(), running.addr(), Arc::clone(&codes));
    let _serving = local_link::serve_with(&dir, running, Some(opener)).expect("other root channel");
    let here = Root::new("ao-here");
    assert_eq!(local_link::ask(&here.0), Err(Failure::NotRunning));
    symlink(other.0.join("web"), here.0.join("web")).expect("linked web directory");
    assert!(
        local_link::ask(&here.0).is_err(),
        "a linked directory is not this state's held private directory"
    );
    assert!(codes.lock().expect("browser boundary").is_empty());
}

#[test]
fn malformed_private_replies_only_give_the_fixed_refusal() {
    let root = Root::new("ao-malformed");
    let _dir = private_web(&root.0);
    let at = root.0.join("web/link.sock");
    let socket = UnixListener::bind(&at).expect("scratch reply socket");
    std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600))
        .expect("private reply socket");
    socket.set_nonblocking(true).expect("bounded accepts");
    let replies = [
        b"http://127.0.0.1:8123/#c=00000000000000000000000000000000\n".as_slice(),
        b"opened\nunexpected\n",
        b"opened",
    ];
    std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            for reply in replies {
                let until = Instant::now() + WAIT;
                loop {
                    match socket.accept() {
                        Ok((mut client, _)) => {
                            client.set_write_timeout(Some(WAIT)).expect("write limit");
                            client.write_all(reply).expect("fixture reply");
                            break;
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < until, "no local channel connection");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("fixture accept: {e}"),
                    }
                }
            }
        });
        for _ in 0..3 {
            let failure = local_link::ask(&root.0).expect_err("the invalid reply is refused");
            assert_eq!(failure, Failure::Refused);
            assert_eq!(
                failure.to_string(),
                "open the newest link from the ae web terminal"
            );
        }
        server.join().expect("all invalid replies were exercised");
    });
}
