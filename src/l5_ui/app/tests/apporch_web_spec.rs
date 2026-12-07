//! Web handoff acceptance for apporch. The test substitutes only the OS
//! browser launch, the clock and the web view's data source. The channel,
//! code mint, HTTP exchange and authenticated poll run on real sockets.

#![allow(
    clippy::disallowed_methods,
    reason = "this spec inspects its own short-lived private sockets and files"
)]

use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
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

fn code_from(payload: &str, addr: SocketAddr) -> String {
    let prefix = format!("http://{addr}/#c=");
    let code = payload
        .split_once(&prefix)
        .and_then(|(_, tail)| tail.get(..32))
        .expect("opener payload contains a loopback fragment for the running listener");
    assert!(
        code.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "the fragment has 32 lowercase hex digits"
    );
    code.to_owned()
}

/// Record the code seen by the browser boundary without putting any of its
/// bytes in the fixture's failure messages.
fn open(root: &Path, addr: SocketAddr) -> String {
    let mut code = None;
    local_link::open_with(root, |program, args, stdin| {
        assert!(
            args.iter()
                .all(|arg| !arg.to_string_lossy().contains("#c=")),
            "no fragment in process arguments"
        );
        let payload = if cfg!(target_os = "macos") {
            assert_eq!(program, Path::new("/usr/bin/osascript"));
            assert_eq!(args.len(), 1);
            assert_eq!(args[0], "-");
            String::from_utf8(stdin.to_vec()).expect("stdin has the AppleScript line")
        } else {
            assert_eq!(program, Path::new("/usr/bin/xdg-open"));
            assert_eq!(args.len(), 1);
            assert!(stdin.is_empty());
            let path = Path::new(&args[0]);
            assert_eq!(path.parent(), Some(root.join("web").as_path()));
            let metadata = std::fs::symlink_metadata(path).expect("browser redirect file");
            assert!(metadata.is_file());
            assert_eq!(metadata.mode() & 0o777, 0o600);
            std::fs::read_to_string(path).expect("owner-private redirect")
        };
        let captured = code_from(&payload, addr);
        if cfg!(target_os = "macos") {
            assert!(
                payload == format!("open location \"http://{addr}/#c={captured}\"\n"),
                "the opener receives exactly one open location command"
            );
        }
        code = Some(captured);
        Ok(())
    })
    .expect("running ae web opened the browser");
    code.expect("the opener was called exactly once")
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
/// The Linux redirect may contain it only below the private directory,
/// never in a journal or anywhere another user could read.
fn no_published_code(root: &Path, at: &Path, code: &str) {
    for entry in std::fs::read_dir(at).expect("scratch directory census") {
        let entry = entry.expect("directory entry");
        let path = entry.path();
        let kind = entry.file_type().expect("scratch node type");
        if kind.is_dir() {
            no_published_code(root, &path, code);
        }
        if kind.is_file() {
            let bytes = std::fs::read(&path).expect("scratch file bytes");
            if bytes
                .windows(code.len())
                .any(|part| part == code.as_bytes())
            {
                assert!(
                    cfg!(target_os = "linux")
                        && path.parent() == Some(root.join("web").as_path())
                        && path.extension().is_some_and(|ext| ext == "html")
                        && entry.metadata().expect("redirect metadata").mode() & 0o777 == 0o600,
                    "code in an unexpected file: {}",
                    path.display()
                );
            }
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
    let serving = local_link::serve(&dir, Arc::clone(&running)).expect("private channel");
    let socket = root.0.join("web/link.sock");
    let stat = std::fs::symlink_metadata(&socket).expect("private socket");
    assert!(stat.file_type().is_socket());
    assert_eq!(stat.mode() & 0o777, 0o600);
    let parent = std::fs::metadata(root.0.join("web")).expect("private directory");
    assert_eq!(parent.mode() & 0o777, 0o700);
    assert_eq!(parent.uid(), stat.uid());

    let first = open(&root.0, addr);
    let second = open(&root.0, addr);
    assert!(first != second, "each activation mints a fresh code");
    assert!(
        !running.link().contains(&first) && !running.link().contains(&second),
        "app activations never reuse the printed startup link"
    );
    no_published_code(&root.0, &root.0, &first);
    no_published_code(&root.0, &root.0, &second);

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
    clock.advance(Duration::from_secs(2));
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
    assert_eq!(
        local_link::open_with(&root.0, |_, _, _| panic!("stopped channel must not open")),
        Err(Failure::NotRunning)
    );
}

#[test]
fn another_state_roots_live_channel_does_not_count_as_this_roots_listener() {
    let other = Root::new("ao-other");
    let dir = private_web(&other.0);
    let Web { running, .. } = server();
    let _serving = local_link::serve(&dir, running).expect("other root channel");
    let here = Root::new("ao-here");
    assert_eq!(
        local_link::open_with(&here.0, |_, _, _| panic!("no opener for another root")),
        Err(Failure::NotRunning)
    );
    symlink(other.0.join("web"), here.0.join("web")).expect("linked web directory");
    assert!(
        local_link::open_with(&here.0, |_, _, _| panic!(
            "no opener through a linked directory"
        ))
        .is_err(),
        "a linked directory is not this state's held private directory"
    );
}

#[test]
fn malformed_private_replies_cannot_reach_the_opener_or_the_hint() {
    let root = Root::new("ao-malformed");
    let _dir = private_web(&root.0);
    let at = root.0.join("web/link.sock");
    let socket = UnixListener::bind(&at).expect("scratch reply socket");
    std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o600))
        .expect("private reply socket");
    socket.set_nonblocking(true).expect("bounded accepts");
    let wire = "http://127.0.0.1:8123/#c=00000000000000000000000000000000";
    let replies = [
        wire.replace("127.0.0.1", "192.0.2.1") + "\n",
        format!("{wire}\"\n"),
        format!("{wire}\nunexpected\n"),
    ];
    std::thread::scope(|scope| {
        let server = scope.spawn(|| {
            for reply in replies {
                let until = Instant::now() + WAIT;
                loop {
                    match socket.accept() {
                        Ok((mut client, _)) => {
                            client.set_write_timeout(Some(WAIT)).expect("write limit");
                            client.write_all(reply.as_bytes()).expect("fixture reply");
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
            let failure = local_link::open_with(&root.0, |_, _, _| {
                panic!("an invalid private reply cannot call the opener")
            })
            .expect_err("the invalid reply is refused");
            assert_eq!(failure, Failure::NoLink);
            assert_eq!(failure.to_string(), "ae web gave no link");
        }
        server.join().expect("all invalid replies were exercised");
    });
}
