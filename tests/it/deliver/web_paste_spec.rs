//! Web image paste on the real listener. The TUI store is the oracle:
//! PNG magic, 20 MiB, mode 0600, `<session>/messages/img-<epoch>-<16 hex>.png`,
//! and the refusal words in `src/l5_ui/clipboard.rs` and `transport.rs`.
//! A route that skips the bearer, the magic check, the owned-path drop, or
//! leaves the body cap at 64 KiB fails here. History collapse is the lane's
//! (`console/lane.rs`); the browser spec reads the bubble.

use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ae::json::{self, Value};
use ae::web::clock::SystemClock;
use ae::web::send::Sends;
use ae::web::server::{self, NoProbe, Options, Running};
use ae::web::state::LiveSource;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const IMAGE_MAX: usize = 20 * 1024 * 1024;
const BODY_MAX: usize = 65_536;
const NOT_PNG: &str = "clipboard image is not a PNG";
const EMPTY: &str = "no image on the clipboard";
const NO_SESSION: &str = "no session: open the newest link from ae web";
const WRONG_ORIGIN: &str = "wrong origin";
const WRONG_HOST: &str = "wrong host";
const TOO_LARGE: &str = "Content Too Large";
const NO_ROUTE: &str = "no orchestrator route";
const NOT_PASTED: &str = "not an image pasted here";
/// Exactly 20 MiB: a legal paste length, so the gate must answer before it is read.
const EXACT_CAP: usize = 20_971_520;

struct Reply {
    status: u16,
    body: Vec<u8>,
}

struct Web {
    listen: Option<Running>,
    addr: SocketAddr,
    token: String,
}

impl Web {
    fn open(root: &Path, sends: bool) -> Self {
        let clock = Arc::new(SystemClock);
        let options = Options {
            port: 0,
            clock,
            source: Arc::new(LiveSource::new(root.to_path_buf(), root.join("config"))),
            probe: Arc::new(NoProbe),
            links: Arc::new(|_| {}),
            version: "web-paste-spec".to_owned(),
        };
        let run = if sends {
            server::start_with(options, Sends::live(root.to_path_buf()))
        } else {
            server::start(options)
        }
        .unwrap_or_else(|error| panic!("start listener: {error}"));
        let addr = run.addr();
        let token = login(addr, &run.link());
        Self {
            listen: Some(run),
            addr,
            token,
        }
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        if let Some(run) = self.listen.take() {
            run.shutdown();
        }
    }
}

fn role_rig(tag: &str) -> super::Rig {
    let rig = super::Rig::compact(tag);
    let overlay = rig.scratch.join("orchestrator.config");
    std::fs::write(&overlay, "[workspace]\norchestrator = true\n")
        .unwrap_or_else(|error| panic!("write role overlay: {error}"));
    let meta_path = rig.dir.join("meta");
    let meta =
        std::fs::read_to_string(&meta_path).unwrap_or_else(|error| panic!("read meta: {error}"));
    std::fs::write(
        &meta_path,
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
    rig
}

fn login(addr: SocketAddr, link: &str) -> String {
    let code = link
        .split_once("#c=")
        .map(|(_, code)| code)
        .unwrap_or_else(|| panic!("missing one-time code in {link}"));
    let body = Value::obj([("code", Value::str(code))]).render();
    let reply = exchange(
        addr,
        "/api/session",
        "",
        true,
        "",
        "application/json",
        body.as_bytes(),
        true,
        Duration::from_secs(5),
    );
    assert_eq!(reply.status, 200, "{}", show(&reply.body));
    words_key(&reply.body, "session")
}

fn words_key(body: &[u8], key: &str) -> String {
    let text = std::str::from_utf8(body).unwrap_or_default();
    json::parse(text)
        .ok()
        .and_then(|value| value.get_str(key).map(str::to_owned))
        .unwrap_or_default()
}

fn show(body: &[u8]) -> String {
    String::from_utf8_lossy(body).chars().take(400).collect()
}

#[allow(
    clippy::too_many_arguments,
    reason = "one exchange keeps every refusal on the same wire shape"
)]
fn exchange(
    addr: SocketAddr,
    path: &str,
    token: &str,
    origin: bool,
    host: &str,
    content_type: &str,
    body: &[u8],
    send_body: bool,
    wait: Duration,
) -> Reply {
    let host = if host.is_empty() {
        addr.to_string()
    } else {
        host.to_owned()
    };
    let declared = body.len();
    let mut head = format!("POST {path} HTTP/1.1\r\nHost: {host}\r\n");
    if origin {
        head.push_str(&format!("Origin: http://{host}\r\n"));
    }
    if !token.is_empty() {
        head.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    head.push_str(&format!(
        "Content-Type: {content_type}\r\nContent-Length: {declared}\r\n\r\n"
    ));
    let mut tcp = crate::web_run::connect(addr).unwrap_or_else(|error| panic!("connect: {error}"));
    tcp.set_write_timeout(Some(wait))
        .unwrap_or_else(|error| panic!("write timeout: {error}"));
    tcp.write_all(head.as_bytes())
        .unwrap_or_else(|error| panic!("write head: {error}"));
    if send_body {
        tcp.write_all(body)
            .unwrap_or_else(|error| panic!("write body: {error}"));
    }
    read_reply(&mut tcp, wait)
}

fn exchange_len(
    addr: SocketAddr,
    path: &str,
    token: &str,
    origin: bool,
    host: &str,
    declared: usize,
    wait: Duration,
) -> Reply {
    let host = if host.is_empty() {
        addr.to_string()
    } else {
        host.to_owned()
    };
    let mut head = format!("POST {path} HTTP/1.1\r\nHost: {host}\r\n");
    if origin {
        head.push_str(&format!("Origin: http://{host}\r\n"));
    }
    if !token.is_empty() {
        head.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    head.push_str(&format!(
        "Content-Type: image/png\r\nContent-Length: {declared}\r\n\r\n"
    ));
    let mut tcp = crate::web_run::connect(addr).unwrap_or_else(|error| panic!("connect: {error}"));
    tcp.set_write_timeout(Some(wait))
        .unwrap_or_else(|error| panic!("write timeout: {error}"));
    tcp.write_all(head.as_bytes())
        .unwrap_or_else(|error| panic!("write head: {error}"));
    read_reply(&mut tcp, wait)
}

/// A `/api/paste` head and no body. `origin` is `same`, `wrong`, or `omit`.
fn cap_head(addr: SocketAddr, token: &str, origin: &str, declared: usize) -> Reply {
    let host = addr.to_string();
    let mut head = format!("POST /api/paste HTTP/1.1\r\nHost: {host}\r\n");
    match origin {
        "same" => head.push_str(&format!("Origin: http://{host}\r\n")),
        "wrong" => head.push_str("Origin: http://evil.example\r\n"),
        _ => {}
    }
    if !token.is_empty() {
        head.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    head.push_str(&format!(
        "Content-Type: image/png\r\nContent-Length: {declared}\r\n\r\n"
    ));
    let mut tcp = crate::web_run::connect(addr).unwrap_or_else(|error| panic!("connect: {error}"));
    tcp.set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap_or_else(|error| panic!("write timeout: {error}"));
    tcp.write_all(head.as_bytes())
        .unwrap_or_else(|error| panic!("write head: {error}"));
    read_reply(&mut tcp, Duration::from_secs(3))
}

fn read_reply(tcp: &mut TcpStream, wait: Duration) -> Reply {
    tcp.set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap_or_else(|error| panic!("read timeout: {error}"));
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 8192];
    let deadline = Instant::now() + wait;
    loop {
        if let Some(reply) = split_http(&buf) {
            return reply;
        }
        if Instant::now() >= deadline {
            panic!(
                "no complete response within {wait:?}; so far {}",
                String::from_utf8_lossy(&buf[..buf.len().min(400)])
            );
        }
        match tcp.read(&mut chunk) {
            Ok(0) => panic!(
                "closed before a complete response: {}",
                String::from_utf8_lossy(&buf[..buf.len().min(400)])
            ),
            Ok(read) => buf.extend_from_slice(&chunk[..read]),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(error) => panic!("read: {error}"),
        }
    }
}

fn split_http(buf: &[u8]) -> Option<Reply> {
    let end = buf.windows(4).position(|row| row == b"\r\n\r\n")?;
    let head = std::str::from_utf8(buf.get(..end)?).ok()?;
    let status = head.split_ascii_whitespace().nth(1)?.parse().ok()?;
    let mut length = 0_usize;
    let mut saw_length = false;
    for line in head.split("\r\n").skip(1) {
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().ok()?;
            saw_length = true;
        }
    }
    if !saw_length {
        return Some(Reply {
            status,
            body: Vec::new(),
        });
    }
    let body = buf.get(end + 4..end + 4 + length)?.to_vec();
    Some(Reply { status, body })
}

fn dropped_flag(body: &[u8]) -> bool {
    let text = std::str::from_utf8(body).unwrap_or_default();
    let Ok(value) = json::parse(text) else {
        return false;
    };
    matches!(value.get("dropped"), Some(&Value::Bool(true)))
}

fn expect(reply: &Reply, status: u16, error: &str) {
    assert_eq!(reply.status, status, "{}", show(&reply.body));
    if !error.is_empty() {
        assert_eq!(
            words_key(&reply.body, "error"),
            error,
            "{}",
            show(&reply.body)
        );
    }
}

fn image_files(dir: &Path) -> Vec<PathBuf> {
    let messages = dir.join("messages");
    let Ok(read) = std::fs::read_dir(&messages) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in read {
        let Ok(entry) = entry else { continue };
        if entry.path().extension().and_then(|ext| ext.to_str()) == Some("png") {
            found.push(entry.path());
        }
    }
    found.sort();
    found
}

fn added(before: &[PathBuf], dir: &Path) -> PathBuf {
    let mut fresh: Vec<_> = image_files(dir)
        .into_iter()
        .filter(|path| !before.contains(path))
        .collect();
    assert_eq!(fresh.len(), 1, "new images: {fresh:?}");
    fresh.remove(0)
}

fn image_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("img-") else {
        return false;
    };
    let Some((epoch, tail)) = rest.split_once('-') else {
        return false;
    };
    let Some(hex) = tail.strip_suffix(".png") else {
        return false;
    };
    !epoch.is_empty()
        && epoch.bytes().all(|byte| byte.is_ascii_digit())
        && hex.len() == 16
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn assert_stored(path: &Path, dir: &Path, body: &[u8]) {
    assert!(path.is_absolute(), "{}", path.display());
    assert_eq!(
        path.parent().map(Path::to_path_buf),
        Some(dir.join("messages")),
        "{}",
        path.display()
    );
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    assert!(image_name(name), "{name}");
    let mode = std::fs::metadata(path)
        .unwrap_or_else(|error| panic!("stat {}: {error}", path.display()))
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "{}", path.display());
    let read =
        std::fs::read(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    assert_eq!(read.len(), body.len(), "stored length");
    assert!(read == body, "stored bytes differ");
}

fn post_png(web: &Web, body: &[u8], content_type: &str) -> Reply {
    exchange(
        web.addr,
        "/api/paste",
        &web.token,
        true,
        "",
        content_type,
        body,
        true,
        Duration::from_secs(30),
    )
}

fn drop_path(web: &Web, path: &str) -> Reply {
    let body = Value::obj([("path", Value::str(path))]).render();
    exchange(
        web.addr,
        "/api/paste/drop",
        &web.token,
        true,
        "",
        "application/json",
        body.as_bytes(),
        true,
        Duration::from_secs(5),
    )
}

fn prove_route(web: &Web, rig: &super::Rig) {
    let mut tcp =
        crate::web_run::connect(web.addr).unwrap_or_else(|error| panic!("connect: {error}"));
    tcp.set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap_or_else(|error| panic!("write timeout: {error}"));
    let head = format!(
        "GET /api/state HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n",
        addr = web.addr,
        token = web.token,
    );
    tcp.write_all(head.as_bytes())
        .unwrap_or_else(|error| panic!("write state: {error}"));
    let reply = read_reply(&mut tcp, Duration::from_secs(5));
    assert_eq!(reply.status, 200, "{}", show(&reply.body));
    let text = std::str::from_utf8(&reply.body).unwrap_or_default();
    let value = json::parse(text).unwrap_or_else(|error| panic!("state json: {error}"));
    let route = value
        .get("route")
        .unwrap_or_else(|| panic!("no route in {}", show(&reply.body)));
    assert_eq!(route.get_str("to"), Some(rig.session.as_str()));
    assert_eq!(route.get_str("seat"), Some("tui"));
}

#[test]
fn web_paste_matches_the_tui_store_and_refuses_the_rest() {
    let rig = role_rig("p6paste");
    let web = Web::open(&rig.scratch, true);
    prove_route(&web, &rig);
    assert!(
        image_files(&rig.dir).is_empty(),
        "fixture started with an image"
    );
    refuse_unauthenticated(&web, &rig);
    refuse_large_heads(&web);
    refuse_bad_bytes(&web, &rig);
    let saved = store_small(&web, &rig);
    drop_rules(&web, &rig, &saved);
    store_over_body_max(&web, &rig);
    store_at_cap(&web, &rig);
}

fn refuse_unauthenticated(web: &Web, rig: &super::Rig) {
    let before = image_files(&rig.dir);
    let reply = exchange(
        web.addr,
        "/api/paste",
        "",
        true,
        "",
        "image/png",
        PNG,
        true,
        Duration::from_secs(5),
    );
    expect(&reply, 401, NO_SESSION);
    assert_eq!(image_files(&rig.dir), before, "a 401 wrote a file");
}

fn refuse_large_heads(web: &Web) {
    let over_body = BODY_MAX + 1;
    let missing = exchange_len(
        web.addr,
        "/api/paste",
        "",
        true,
        "",
        over_body,
        Duration::from_secs(3),
    );
    expect(&missing, 401, NO_SESSION);
    let origin = exchange_len(
        web.addr,
        "/api/paste",
        &web.token,
        false,
        "",
        over_body,
        Duration::from_secs(3),
    );
    expect(&origin, 403, WRONG_ORIGIN);
    let host = exchange_len(
        web.addr,
        "/api/paste",
        &web.token,
        true,
        "evil",
        over_body,
        Duration::from_secs(3),
    );
    expect(&host, 421, WRONG_HOST);
    let cap = exchange_len(
        web.addr,
        "/api/paste",
        &web.token,
        true,
        "",
        IMAGE_MAX + 1,
        Duration::from_secs(3),
    );
    expect(&cap, 413, TOO_LARGE);
    // Exactly 20 MiB is still a legal paste. The answer comes from the head.
    assert_eq!(EXACT_CAP, IMAGE_MAX);
    let no_bearer = cap_head(web.addr, "", "same", EXACT_CAP);
    expect(&no_bearer, 401, NO_SESSION);
    let wrong_origin = cap_head(web.addr, &web.token, "wrong", EXACT_CAP);
    expect(&wrong_origin, 403, WRONG_ORIGIN);
}

fn refuse_bad_bytes(web: &Web, rig: &super::Rig) {
    let before = image_files(&rig.dir);
    let empty = exchange(
        web.addr,
        "/api/paste",
        &web.token,
        true,
        "",
        "image/png",
        b"",
        true,
        Duration::from_secs(5),
    );
    expect(&empty, 400, EMPTY);
    let jpeg = post_png(web, b"\xff\xd8\xff\xd9", "image/png");
    expect(&jpeg, 400, NOT_PNG);
    assert_eq!(image_files(&rig.dir), before, "a refusal wrote a file");
    assert!(
        !rig.dir.join("messages").exists() || image_files(&rig.dir).is_empty(),
        "a refusal left an image"
    );
}

fn store_small(web: &Web, rig: &super::Rig) -> PathBuf {
    let before = image_files(&rig.dir);
    let reply = post_png(web, PNG, "text/plain");
    expect(&reply, 200, "");
    let path = PathBuf::from(words_key(&reply.body, "path"));
    assert_stored(&path, &rig.dir, PNG);
    assert_eq!(added(&before, &rig.dir), path);
    path
}

fn drop_rules(web: &Web, rig: &super::Rig, saved: &Path) {
    let meta = rig.dir.join("meta");
    let meta_before = std::fs::read(&meta).unwrap_or_else(|error| panic!("read meta: {error}"));
    let planted = rig.dir.join("messages").join("img-0-0000000000000001.png");
    std::fs::write(&planted, b"not ours").unwrap_or_else(|error| panic!("plant: {error}"));
    let dropped = drop_path(web, &saved.to_string_lossy());
    expect(&dropped, 200, "");
    assert!(
        dropped_flag(&dropped.body),
        "drop body {}",
        show(&dropped.body)
    );
    assert!(
        matches!(std::fs::metadata(saved), Err(error) if error.kind() == ErrorKind::NotFound),
        "drop left {}",
        saved.display()
    );
    let again = drop_path(web, &saved.to_string_lossy());
    expect(&again, 404, NOT_PASTED);
    let foreign = drop_path(web, &planted.to_string_lossy());
    expect(&foreign, 404, NOT_PASTED);
    assert_eq!(std::fs::read(&planted).unwrap_or_default(), b"not ours");
    let sneak = format!("{}/messages/../meta", rig.dir.display());
    let traversed = drop_path(web, &sneak);
    expect(&traversed, 404, NOT_PASTED);
    let direct = drop_path(web, &meta.to_string_lossy());
    expect(&direct, 404, NOT_PASTED);
    assert_eq!(std::fs::read(&meta).unwrap_or_default(), meta_before);
    let _ = std::fs::remove_file(&planted);
}

fn store_over_body_max(web: &Web, rig: &super::Rig) {
    let before = image_files(&rig.dir);
    let mut body = vec![0x11_u8; BODY_MAX + 1];
    body[..PNG.len()].copy_from_slice(PNG);
    let reply = post_png(web, &body, "image/png");
    expect(&reply, 200, "");
    let path = PathBuf::from(words_key(&reply.body, "path"));
    assert_stored(&path, &rig.dir, &body);
    assert_eq!(added(&before, &rig.dir), path);
}

fn store_at_cap(web: &Web, rig: &super::Rig) {
    let before = image_files(&rig.dir);
    let mut body = vec![0x22_u8; IMAGE_MAX];
    body[..PNG.len()].copy_from_slice(PNG);
    let reply = post_png(web, &body, "image/png");
    expect(&reply, 200, "");
    let path = PathBuf::from(words_key(&reply.body, "path"));
    assert_stored(&path, &rig.dir, &body);
    assert_eq!(added(&before, &rig.dir), path);
}

#[test]
fn a_listener_that_does_not_send_has_no_paste_route() {
    let root = crate::cli::OwnedScratch::root("dlv", "p6nosend").keep();
    std::fs::write(root.join("config"), "[workspace]\n")
        .unwrap_or_else(|error| panic!("config: {error}"));
    let web = Web::open(&root, false);
    let reply = post_png(&web, PNG, "image/png");
    expect(&reply, 404, "");
    assert!(image_files(&root).is_empty());
}

#[test]
fn paste_without_an_orchestrator_route_is_refused() {
    let root = crate::cli::OwnedScratch::root("dlv", "p6noroute").keep();
    std::fs::write(root.join("config"), "[workspace]\n")
        .unwrap_or_else(|error| panic!("config: {error}"));
    let web = Web::open(&root, true);
    let reply = post_png(&web, PNG, "image/png");
    expect(&reply, 409, NO_ROUTE);
    assert!(!root.join("messages").exists(), "a 409 created messages/");
    assert!(image_files(&root).is_empty());
}
