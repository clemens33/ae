//! Slice S acceptance through the CLI and the real loopback wire.
//! Fixtures build durable records from the published format. They keep every
//! credential in memory or in a private scratch tree and print only statuses.

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ae::json::{self, Value};
use ring::{hmac, rand};

use crate::cli::{self, OwnedChild, Runner};
use crate::web_run::{FOLLOW_DEADLINE, NEXT, WAIT, free_port, lines, relink, version_dir};

const HEADER: &str = "ae-web-sessions 1\n";
const FILE: &str = "web/sessions";
const LOAD: &str = "ae web: kept sign-ins not used:";
const FORGOT: &str = "ae web: every kept sign-in is forgotten";

pub(crate) struct Listener {
    child: OwnedChild,
    out: mpsc::Receiver<String>,
    err: mpsc::Receiver<String>,
    pub(crate) port: u16,
    code: String,
}

impl Listener {
    pub(crate) fn start(root: &Path, port: u16, socket: Option<&Path>, forget: bool) -> Self {
        let mut runner = cli::ae();
        runner.env("AE_HOME", root);
        if let Some(socket) = socket {
            runner
                .env("AE_TMUX_SERVER_KIND", "socket")
                .env("AE_TMUX_SERVER", socket);
        }
        Self::start_with(runner, port, forget)
    }

    fn start_with(mut runner: Runner, port: u16, forget: bool) -> Self {
        command(&mut runner, port, forget);
        let mut child = runner
            .spawn()
            .unwrap_or_else(|error| panic!("spawn the fixture listener: {error}"));
        let out = lines(child.stdout.take());
        let err = lines(child.stderr.take());
        let code = startup_code(&out, port, WAIT, "listener starts");
        Self {
            child,
            out,
            err,
            port,
            code,
        }
    }

    pub(crate) fn link(&self) -> String {
        format!("http://127.0.0.1:{}/#c={}", self.port, self.code)
    }

    pub(crate) fn stop(self) -> (Vec<String>, Vec<String>) {
        drop(self.child);
        (finished_lines(&self.out), finished_lines(&self.err))
    }

    fn redeem(&self) -> String {
        redeem(self.port, &self.code)
    }
}

fn finished_lines(lines: &mpsc::Receiver<String>) -> Vec<String> {
    let mut captured = Vec::new();
    loop {
        match lines.recv_timeout(WAIT) {
            Ok(line) => captured.push(line),
            Err(mpsc::RecvTimeoutError::Disconnected) => return captured,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                panic!("the stopped listener pipe did not close")
            }
        }
    }
}

fn command(runner: &mut Runner, port: u16, forget: bool) {
    runner
        .args(["web", "--port", &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if forget {
        runner.arg("--sign-out");
    }
}

fn startup_code(out: &mpsc::Receiver<String>, port: u16, wait: Duration, check: &str) -> String {
    let line = out
        .recv_timeout(wait)
        .unwrap_or_else(|error| panic!("{check}: no startup line: {error}"));
    let prefix = format!("ae web: http://127.0.0.1:{port}/#c=");
    let code = line
        .strip_prefix(&prefix)
        .filter(|code| lower_hex(code, 32))
        .unwrap_or_else(|| panic!("{check}: startup does not carry a one-use code"));
    let hint = out
        .recv_timeout(wait)
        .unwrap_or_else(|error| panic!("{check}: no startup hint: {error}"));
    assert!(
        hint.starts_with("ae web: open it in a browser"),
        "{check}: missing startup hint"
    );
    code.to_owned()
}

fn lower_hex(text: &str, size: usize) -> bool {
    text.len() == size
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

pub(crate) struct Reply {
    pub(crate) status: u16,
    body: String,
}

impl Reply {
    pub(crate) fn field(&self, key: &str) -> String {
        json::parse(&self.body)
            .ok()
            .and_then(|value| value.get_str(key).map(ToOwned::to_owned))
            .unwrap_or_else(|| panic!("the response must contain the string field {key}"))
    }

    pub(crate) fn says(&self, text: &str) -> bool {
        self.body.contains(text)
    }
}

pub(crate) fn request(
    port: u16,
    method: &str,
    target: &str,
    bearer: Option<&str>,
    body: &str,
) -> Reply {
    let host = format!("127.0.0.1:{port}");
    let mut wire = format!("{method} {target} HTTP/1.1\r\nHost: {host}\r\n");
    if let Some(bearer) = bearer {
        write!(wire, "Authorization: Bearer {bearer}\r\n")
            .unwrap_or_else(|_| panic!("format the authorization header"));
    }
    if method == "POST" {
        write!(
            wire,
            "Origin: http://{host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )
        .unwrap_or_else(|_| panic!("format the request headers"));
    }
    wire.push_str("\r\n");
    wire.push_str(body);
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .unwrap_or_else(|error| panic!("connect to the fixture listener: {error}"));
    socket
        .set_read_timeout(Some(WAIT))
        .and_then(|()| socket.set_write_timeout(Some(WAIT)))
        .and_then(|()| socket.write_all(wire.as_bytes()))
        .and_then(|()| socket.shutdown(Shutdown::Write))
        .unwrap_or_else(|error| panic!("make the fixture HTTP request: {error}"));
    let mut reply = String::new();
    socket
        .read_to_string(&mut reply)
        .unwrap_or_else(|error| panic!("read the fixture HTTP response: {error}"));
    let (head, body) = reply
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("the fixture response has complete framing"));
    let status = head
        .strip_prefix("HTTP/1.1 ")
        .and_then(|status| status.split_ascii_whitespace().next())
        .and_then(|status| status.parse().ok())
        .unwrap_or_else(|| panic!("the fixture response has an HTTP status"));
    Reply {
        status,
        body: body.to_owned(),
    }
}

fn exchange(port: u16, code: &str) -> Reply {
    let body = Value::obj([("code", Value::str(code))]).render();
    request(port, "POST", "/api/session", None, &body)
}

pub(crate) fn redeem(port: u16, code: &str) -> String {
    let reply = exchange(port, code);
    assert_eq!(reply.status, 200, "the newly printed code is redeemable");
    let bearer = reply.field("session");
    assert!(lower_hex(&bearer, 64), "the bearer has the expected shape");
    bearer
}

fn state(port: u16, bearer: &str) -> u16 {
    request(port, "GET", "/api/state", Some(bearer), "").status
}

fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|error| panic!("fixture time since the epoch: {error}"))
        .as_secs()
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").unwrap_or_else(|_| panic!("format fixture hex"));
    }
    text
}

fn fresh_bearer() -> String {
    let mut bytes = [0_u8; 32];
    rand::SecureRandom::fill(&rand::SystemRandom::new(), &mut bytes)
        .unwrap_or_else(|_| panic!("fresh bytes for a scratch credential"));
    hex(&bytes)
}

fn record(bearer: &str, stamp: u64) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"ae-web session 1");
    let verifier = hex(hmac::sign(&key, bearer.as_bytes()).as_ref());
    format!("{verifier} {stamp:010}\n")
}

fn file(root: &Path) -> PathBuf {
    root.join(FILE)
}

fn write_private(path: &Path, bytes: &[u8]) {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .unwrap_or_else(|error| panic!("create private fixture file: {error}"));
    mode(path, 0o600);
}

fn mode(path: &Path, bits: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits))
        .unwrap_or_else(|error| panic!("set fixture mode: {error}"));
}

fn private_web(root: &Path) {
    let dir = root.join("web");
    std::fs::create_dir(&dir).unwrap_or_else(|error| panic!("create fixture web: {error}"));
    mode(&dir, 0o700);
}

fn kept(root: &Path, records: &str) {
    write_private(&file(root), format!("{HEADER}{records}").as_bytes());
}

#[allow(
    clippy::disallowed_methods,
    reason = "read evidence only from this test's owned scratch tree"
)]
fn read_kept(root: &Path, check: &str) -> String {
    std::fs::read_to_string(file(root))
        .unwrap_or_else(|error| panic!("{check}: cannot read the sessions file: {error}"))
}

fn refusal(root: &Path, port: u16) -> Output {
    let mut runner = cli::ae();
    runner.env("AE_HOME", root);
    command(&mut runner, port, true);
    let child = runner
        .spawn()
        .unwrap_or_else(|error| panic!("start the revoke command: {error}"));
    cli::bounded(child, WAIT).unwrap_or_else(|| panic!("revoke refusal must finish"))
}

#[test]
fn a_live_bearer_survives_restart_but_link_codes_do_not() {
    let scratch = cli::OwnedScratch::root("web", "kept");
    let root = scratch.path();
    let port = free_port();
    let first = Listener::start(root, port, None, false);
    let bearer = first.redeem();
    let spent = first.code.clone();
    assert_eq!(exchange(port, &spent).status, 401, "a code is spent once");
    let prefix = format!("ae web: new link http://127.0.0.1:{port}/#c=");
    let fresh_line = first
        .out
        .recv_timeout(WAIT)
        .unwrap_or_else(|error| panic!("no fresh link for the spent code: {error}"));
    let unspent = fresh_line
        .strip_prefix(&prefix)
        .filter(|code| lower_hex(code, 32))
        .unwrap_or_else(|| panic!("the fresh link carries an unused code"));
    drop(first);

    let next = Listener::start(root, port, None, false);
    assert_eq!(
        state(port, &bearer),
        200,
        "restart preserves the prior bearer"
    );
    assert_eq!(
        exchange(port, &spent).status,
        401,
        "restart keeps a spent code spent"
    );
    assert_eq!(
        exchange(port, unspent).status,
        401,
        "restart retires unused codes"
    );
    assert_eq!(state(port, &next.redeem()), 200, "the new code also works");
}

#[test]
fn a_live_bearer_survives_a_real_installed_core_exec() {
    check_installed_exec(false, "kept-exec");
}

#[test]
fn an_upgrade_does_not_repeat_the_initial_sign_out() {
    check_installed_exec(true, "kept-exec-revoke");
}

// The command link advertises a different version to exercise the real follow
// and exec. The bridge starts the tested core from its matching version path.
const EXEC_BRIDGE: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> "$AE_TEST_WEB_EXEC_ARGS" || exit 1
exec "$AE_TEST_WEB_EXEC_CORE" "$@"
"#;

#[allow(
    clippy::disallowed_methods,
    reason = "read the exec arguments from this listener fixture's scratch tree"
)]
fn assert_exec_args(path: &Path, port: u16) {
    let args = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("the follow bridge records its arguments: {error}"));
    assert_eq!(
        args,
        format!("web\n--port\n{port}\n"),
        "the follow runs once with the same port and without --sign-out"
    );
}

fn check_installed_exec(initial_sign_out: bool, tag: &str) {
    let scratch = cli::OwnedScratch::root("web", tag);
    let home = scratch.path().join("home");
    let root = home.join(".ae");
    let versions = root.join("versions");
    let socket_dir = scratch.path().join("tmux");
    let exec_args = scratch.path().join("exec-args");
    let link = home.join(".local/bin/ae");
    std::fs::create_dir_all(home.join(".local/bin")).unwrap_or_else(|error| panic!("bin: {error}"));
    std::fs::create_dir(&socket_dir).unwrap_or_else(|error| panic!("tmux directory: {error}"));
    let core = version_dir(&versions, ae::VERSION);
    let next = version_dir(&versions, NEXT);
    std::fs::copy(env!("CARGO_BIN_EXE_ae"), &core)
        .unwrap_or_else(|error| panic!("copy the tested core: {error}"));
    std::fs::write(&next, EXEC_BRIDGE).unwrap_or_else(|error| panic!("write exec bridge: {error}"));
    mode(&next, 0o755);
    std::fs::write(root.join("config"), "[workspace]\nauto_upgrade = on\n")
        .unwrap_or_else(|error| panic!("enable follow in the fixture: {error}"));
    relink(&link, &core);

    let port = free_port();
    let mut runner = cli::helper(&link);
    runner
        .env("HOME", &home)
        .env("AE_HOME", &root)
        .env("TMUX_TMPDIR", &socket_dir)
        .env("AE_TEST_WEB_EXEC_ARGS", &exec_args)
        .env("AE_TEST_WEB_EXEC_CORE", &core)
        .env_remove("AE_NO_AUTOSTART");
    let first = Listener::start_with(runner, port, initial_sign_out);
    let bearer = first.redeem();
    relink(&link, &next);
    let next_code = startup_code(&first.out, port, FOLLOW_DEADLINE, "new core started");
    assert!(
        next_code != first.code,
        "the exec prints a different startup code"
    );
    assert_exec_args(&exec_args, port);
    assert_eq!(
        state(port, &bearer),
        200,
        "installed exec preserves the prior bearer"
    );
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "measure the modes and identities of the owned fixture files"
)]
fn the_listener_writes_only_a_private_verifier_even_under_umask() {
    for mask in ["0000", "0077", "0777"] {
        let scratch = cli::OwnedScratch::root("web", &format!("kept-mode-{mask}"));
        let root = scratch.path();
        private_web(root);
        let web = root.join("web");
        write_private(&web.join("lock"), b"");
        mode(&web, 0o755);
        let port = free_port();
        let mut runner = cli::helper(Path::new("/bin/sh"));
        runner.env("AE_HOME", root).args([
            "-c",
            "umask \"$1\"; shift; exec \"$@\"",
            "web-mode-fixture",
            mask,
            env!("CARGO_BIN_EXE_ae"),
        ]);
        let listener = Listener::start_with(runner, port, false);
        let code = listener.code.clone();
        let before = epoch();
        let bearer = listener.redeem();
        let after = epoch();
        let bytes = read_kept(root, "redeem publishes a canonical private verifier");
        let on_disk = std::fs::symlink_metadata(file(root))
            .unwrap_or_else(|error| panic!("sessions metadata: {error}"));
        let dir_mode = std::fs::metadata(&web)
            .unwrap_or_else(|error| panic!("web metadata: {error}"))
            .permissions()
            .mode();
        assert!(on_disk.is_file(), "sessions is a regular file");
        assert_eq!(
            on_disk.permissions().mode() & 0o7777,
            0o600,
            "sessions mode under {mask}"
        );
        assert_eq!(dir_mode & 0o7777, 0o700, "web directory is private");
        assert!(
            (before..=after).any(|stamp| bytes == format!("{HEADER}{}", record(&bearer, stamp))),
            "the canonical record contains a verifier and the last-use second"
        );
        assert!(!bytes.contains(&bearer), "the file omits the bearer");
        assert!(!bytes.contains(&code), "the file omits the one-time code");
        let (out, err) = listener.stop();
        assert!(
            err.iter().all(|line| !line.starts_with(LOAD)),
            "a missing sessions file is silent"
        );
        assert!(
            out.iter()
                .chain(&err)
                .all(|line| !line.contains(&bearer) && !line.contains(&code)),
            "no credential appears in terminal lines after the documented startup lines"
        );
    }
}

fn refused_fixture(label: &str, diagnosis: &str, prepare: impl FnOnce(&Path, &str)) {
    let scratch = cli::OwnedScratch::root("web", label);
    let root = scratch.path();
    private_web(root);
    let bearer = fresh_bearer();
    let valid = format!("{HEADER}{}", record(&bearer, epoch()));
    prepare(&file(root), &valid);
    let port = free_port();
    let listener = Listener::start(root, port, None, false);
    assert_eq!(
        state(port, &bearer),
        401,
        "{label}: the fixture bearer is refused"
    );
    let (out, err) = listener.stop();
    let diagnostics: Vec<_> = err.iter().filter(|line| line.starts_with(LOAD)).collect();
    assert_eq!(diagnostics.len(), 1, "{label}: exactly one load diagnostic");
    let line = diagnostics.first().map_or("", |line| line.as_str());
    assert!(
        line.contains(&file(root).display().to_string()) && line.contains(diagnosis),
        "{label}: diagnostic identifies the path and the refusal class"
    );
    let verifier = valid
        .lines()
        .nth(1)
        .and_then(|row| row.split_once(' '))
        .map_or("", |(verifier, _)| verifier);
    assert!(
        out.iter()
            .chain(&err)
            .all(|line| !line.contains(&bearer) && !line.contains(verifier)),
        "{label}: terminal output omits the bearer and verifier"
    );
}

macro_rules! refused {
    ($name:ident, $label:literal, $message:literal, $prepare:expr) => {
        #[test]
        fn $name() {
            refused_fixture($label, $message, $prepare);
        }
    };
}

refused!(
    group_readable,
    "group-read",
    "its mode is 0640, not 0600",
    |path: &Path, valid: &str| {
        write_private(path, valid.as_bytes());
        mode(path, 0o640);
    }
);
refused!(
    other_readable,
    "other-read",
    "its mode is 0604, not 0600",
    |path: &Path, valid: &str| {
        write_private(path, valid.as_bytes());
        mode(path, 0o604);
    }
);
refused!(
    no_owner_access,
    "no-read",
    "its mode is 0000, not 0600",
    |path: &Path, valid: &str| {
        write_private(path, valid.as_bytes());
        mode(path, 0);
    }
);
refused!(
    symlink_is_not_followed,
    "symlink",
    "is a symlink",
    |path: &Path, valid: &str| {
        let target = path.with_file_name("target");
        write_private(&target, valid.as_bytes());
        symlink(&target, path).unwrap_or_else(|error| panic!("create fixture symlink: {error}"));
    }
);
refused!(
    directory_is_not_a_session_file,
    "directory",
    "a directory",
    |path: &Path, _: &str| {
        std::fs::create_dir(path).unwrap_or_else(|error| panic!("fixture directory: {error}"));
    }
);
refused!(
    writerless_fifo_is_refused_without_waiting,
    "fifo",
    "a fifo",
    |path: &Path, _: &str| {
        cli::mkfifo(path);
    }
);
refused!(
    socket_is_not_a_session_file,
    "socket",
    "a socket",
    |path: &Path, _: &str| {
        let _bound = UnixListener::bind(path)
            .unwrap_or_else(|error| panic!("bind private fixture socket: {error}"));
    }
);
refused!(
    empty_file_is_refused,
    "empty",
    "has no header",
    |path: &Path, _: &str| {
        write_private(path, b"");
    }
);
refused!(
    truncated_file_is_refused,
    "truncated",
    "its last line is not whole",
    |path: &Path, valid: &str| {
        write_private(path, valid.trim_end_matches('\n').as_bytes());
    }
);
refused!(
    extra_byte_is_refused,
    "extra",
    "has a record out of shape",
    |path: &Path, valid: &str| {
        let row = valid.trim_end_matches('\n');
        write_private(path, format!("{row}0\n").as_bytes());
    }
);
refused!(
    uppercase_digit_is_refused,
    "uppercase",
    "has a record out of shape",
    |path: &Path, valid: &str| {
        let mut wrong = valid.to_owned();
        wrong.replace_range(HEADER.len()..=HEADER.len(), "A");
        write_private(path, wrong.as_bytes());
    }
);
refused!(
    non_decimal_timestamp_is_refused,
    "timestamp",
    "has a record out of shape",
    |path: &Path, valid: &str| {
        let mut wrong = valid.to_owned();
        let first_digit = HEADER.len() + 65;
        wrong.replace_range(first_digit..=first_digit, "x");
        write_private(path, wrong.as_bytes());
    }
);
refused!(
    repeated_record_is_refused,
    "repeated",
    "has a repeated record",
    |path: &Path, valid: &str| {
        let row = valid
            .strip_prefix(HEADER)
            .unwrap_or_else(|| panic!("fixture header"));
        write_private(path, format!("{valid}{row}").as_bytes());
    }
);
refused!(
    wrong_header_is_refused,
    "other-header",
    "has no header",
    |path: &Path, valid: &str| {
        write_private(
            path,
            valid.replacen(HEADER, "ae-web-sessions 9\n", 1).as_bytes(),
        );
    }
);
refused!(
    over_cap_is_refused,
    "over-cap",
    "is over 626 bytes",
    |path: &Path, valid: &str| {
        let mut wrong = valid.to_owned();
        while wrong.len() <= 626 {
            wrong.push_str(&record(&fresh_bearer(), epoch()));
        }
        write_private(path, wrong.as_bytes());
    }
);

#[test]
fn a_valid_file_keeps_each_live_tab_and_drops_idle_and_future_records() {
    let scratch = cli::OwnedScratch::root("web", "kept-age");
    let root = scratch.path();
    private_web(root);
    let age = epoch();
    let first_tab = fresh_bearer();
    let second_tab = fresh_bearer();
    let idle_tab = fresh_bearer();
    let future_tab = fresh_bearer();
    let mut records = String::new();
    for (bearer, stamp) in [
        (&first_tab, age - 43_140),
        (&idle_tab, age - 43_200),
        (&second_tab, age),
        (&future_tab, age + 600),
    ] {
        records.push_str(&record(bearer, stamp));
    }
    kept(root, &records);
    let port = free_port();
    let listener = Listener::start(root, port, None, false);
    for bearer in [&first_tab, &second_tab] {
        assert_eq!(
            state(port, bearer),
            200,
            "the valid file restores both active tabs"
        );
    }
    assert_eq!(
        state(port, &idle_tab),
        401,
        "12 idle hours end the older tab"
    );
    assert_eq!(
        state(port, &future_tab),
        401,
        "a future stamp cannot extend a tab"
    );
    let (_, err) = listener.stop();
    assert!(
        err.iter().all(|line| !line.starts_with(LOAD)),
        "lapse is not file damage"
    );
}

fn eight(root: &Path) -> Vec<String> {
    let now = epoch();
    let bearers: Vec<_> = (0..8).map(|_| fresh_bearer()).collect();
    let mut records = String::new();
    for bearer in &bearers {
        records.push_str(&record(bearer, now));
    }
    assert_eq!(
        HEADER.len() + records.len(),
        626,
        "fixture fills the byte cap"
    );
    kept(root, &records);
    bearers
}

#[test]
fn a_use_breaks_same_second_lru_order_and_the_ninth_eviction_survives_restart() {
    let scratch = cli::OwnedScratch::root("web", "kept-lru");
    let root = scratch.path();
    private_web(root);
    let bearers = eight(root);
    let [oldest, second, others @ ..] = bearers.as_slice() else {
        panic!("fixture has two disputed positions");
    };
    let port = free_port();
    let first = Listener::start(root, port, None, false);
    assert_eq!(
        state(port, oldest),
        200,
        "using the oldest valid tab refreshes its position"
    );
    let ninth = first.redeem();
    assert_eq!(
        state(port, second),
        401,
        "the untouched second tab is now least recent"
    );
    drop(first);
    let _next = Listener::start(root, port, None, false);
    assert_eq!(
        state(port, second),
        401,
        "the evicted bearer stays out across restart"
    );
    for bearer in std::iter::once(oldest).chain(others).chain([&ninth]) {
        assert_eq!(state(port, bearer), 200, "each of the kept eight survives");
    }
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "measure the existence of the owned sessions fixture"
)]
fn sign_out_removes_every_kept_bearer_and_accepts_a_new_link() {
    let scratch = cli::OwnedScratch::root("web", "kept-revoke");
    let root = scratch.path();
    private_web(root);
    let old = eight(root);
    let port = free_port();
    let listener = Listener::start(root, port, None, true);
    assert!(
        matches!(std::fs::symlink_metadata(file(root)), Err(why) if why.kind() == std::io::ErrorKind::NotFound),
        "sign out removes the file before serving"
    );
    for bearer in old {
        assert_eq!(
            state(port, &bearer),
            401,
            "sign out revokes every old bearer"
        );
    }
    assert_eq!(
        state(port, &listener.redeem()),
        200,
        "a fresh link signs in"
    );
    let (_, err) = listener.stop();
    assert_eq!(
        err.iter().filter(|line| line.as_str() == FORGOT).count(),
        1,
        "sign out reports one success"
    );
}

#[test]
fn unprovable_revocation_refuses_before_listening() {
    let scratch = cli::OwnedScratch::root("web", "kept-revoke-fail");
    let root = scratch.path();
    private_web(root);
    std::fs::create_dir(file(root)).unwrap_or_else(|error| panic!("obstruct unlink: {error}"));
    let port = free_port();
    let output = refusal(root, port);
    assert_eq!(
        output.status.code(),
        Some(1),
        "unprovable removal is an operational refusal"
    );
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(
        err.contains("cannot forget the kept sign-ins:") && err.contains("unlink"),
        "revocation names the failed unlink"
    );
    assert!(
        output.stdout.is_empty(),
        "no startup link escaped the refusal"
    );
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "hold the isolated loopback port independently of the fixture command"
)]
fn revocation_reports_success_even_if_the_port_cannot_bind() {
    let scratch = cli::OwnedScratch::root("web", "kept-revoke-busy");
    let root = scratch.path();
    private_web(root);
    kept(root, &record(&fresh_bearer(), epoch()));
    let holder = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap_or_else(|error| panic!("occupy the fixture port: {error}"));
    let port = holder
        .local_addr()
        .unwrap_or_else(|error| panic!("fixture port: {error}"))
        .port();
    let output = refusal(root, port);
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "busy port is an operational refusal"
    );
    assert!(
        err.lines().any(|line| line == FORGOT),
        "successful revocation is stated"
    );
    assert!(
        err.contains(&format!("port {port} in use; not starting")),
        "bind refusal is stated"
    );
    assert!(!file(root).exists(), "a busy port does not undo revocation");
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "measure the existence of the owned sessions fixture"
)]
fn a_running_listener_blocks_revocation_and_keeps_its_bearer() {
    let scratch = cli::OwnedScratch::root("web", "kept-revoke-held");
    let root = scratch.path();
    let port = free_port();
    let listener = Listener::start(root, port, None, false);
    let bearer = listener.redeem();
    let output = refusal(root, port);
    assert_eq!(
        output.status.code(),
        Some(1),
        "the held state-root lock refuses sign out"
    );
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(
        err.contains("another ae web runs for this state root"),
        "the lock holder is named"
    );
    assert!(
        err.contains("no kept sign-in was forgotten"),
        "revocation had no effect"
    );
    assert_eq!(
        state(port, &bearer),
        200,
        "the running listener retains its session"
    );
    assert!(
        std::fs::symlink_metadata(file(root)).is_ok_and(|meta| meta.is_file()),
        "the lock also protects the durable file"
    );
}

#[test]
fn a_repeat_sign_out_flag_is_an_invalid_argument() {
    let output = cli::ae()
        .args(["web", "--sign-out", "--sign-out"])
        .output()
        .unwrap_or_else(|error| panic!("run the flag-grammar fixture: {error}"));
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "a repeated flag is invalid");
    assert!(
        err.contains("usage: ae web [--port N] [--sign-out]"),
        "usage names the flag"
    );
    assert!(
        output.stdout.is_empty(),
        "invalid flags do not start a listener"
    );
}

struct ReadOnlyDirectory<'a>(&'a Path);

impl Drop for ReadOnlyDirectory<'_> {
    fn drop(&mut self) {
        drop(std::fs::set_permissions(
            self.0,
            std::fs::Permissions::from_mode(0o700),
        ));
    }
}

#[test]
fn a_failed_ninth_redemption_leaves_the_old_eight_and_keeps_the_code_unspent() {
    let scratch = cli::OwnedScratch::root("web", "kept-writefail");
    let root = scratch.path();
    private_web(root);
    let old = eight(root);
    let port = free_port();
    let listener = Listener::start(root, port, None, false);
    let web = root.join("web");
    mode(&web, 0o500);
    let writable_on_drop = ReadOnlyDirectory(&web);
    let probe = web.join("probe");
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            eprintln!(
                "web sessions: write-failure fixture skipped because the runner bypasses mode bits"
            );
            return;
        }
        Err(why) if why.kind() == std::io::ErrorKind::PermissionDenied => {}
        Err(why) => {
            panic!("the fixture write probe failed for another reason: {why}");
        }
    }
    let denied = exchange(port, &listener.code);
    assert_eq!(
        denied.status, 503,
        "an unprovable durable commit refuses the ninth sign-in"
    );
    assert!(
        !denied.says("\"session\""),
        "a failed commit sends no bearer"
    );
    assert_eq!(
        exchange(port, &listener.code).status,
        503,
        "the failed commit did not spend the code"
    );
    assert!(
        denied.says("the sign-in cannot be recorded, retry"),
        "the failed commit gives the retry reason"
    );
    for bearer in &old {
        assert_eq!(
            state(port, bearer),
            200,
            "all eight remain live before restart"
        );
    }
    drop(writable_on_drop);
    let first_line = listener
        .err
        .recv_timeout(WAIT)
        .unwrap_or_else(|error| panic!("missing sign-in refusal diagnostic: {error}"));
    assert!(
        first_line.contains("sign-in refused:"),
        "the failed commit is diagnosed"
    );
    drop(listener);
    let next = Listener::start(root, port, None, false);
    for bearer in old {
        assert_eq!(
            state(port, &bearer),
            200,
            "all prior tabs survive the failed commit"
        );
    }
    assert_eq!(
        state(port, &next.redeem()),
        200,
        "redeem works after storage recovers"
    );
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "read evidence only from this test's owned scratch tree"
)]
fn replacing_the_held_web_directory_does_not_publish_inside_the_replacement() {
    let scratch = cli::OwnedScratch::root("web", "kept-dir-move");
    let root = scratch.path();
    let listener = Listener::start(root, free_port(), None, false);
    let web = root.join("web");
    std::fs::rename(&web, root.join("prior-web"))
        .unwrap_or_else(|error| panic!("rename the fixture directory: {error}"));
    private_web(root);
    assert_eq!(
        exchange(listener.port, &listener.code).status,
        503,
        "a replacement directory does not prove a durable publish or removal"
    );
    assert_eq!(
        std::fs::read_dir(&web)
            .unwrap_or_else(|error| panic!("inspect replacement fixture directory: {error}"))
            .count(),
        0,
        "the replacement directory receives no publication"
    );
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "read evidence only from this test's owned scratch tree"
)]
fn publishing_a_new_session_replaces_a_symlink_without_writing_its_target() {
    let scratch = cli::OwnedScratch::root("web", "kept-link-write");
    let root = scratch.path();
    private_web(root);
    let target = root.join("untouched");
    write_private(&target, b"independent scratch bytes");
    symlink(&target, file(root)).unwrap_or_else(|error| panic!("plant fixture symlink: {error}"));
    let listener = Listener::start(root, free_port(), None, false);
    let bearer = listener.redeem();
    assert!(
        std::fs::read_link(file(root)).is_err(),
        "publication replaces the sessions symlink"
    );
    assert!(
        std::fs::read(&target).is_ok_and(|bytes| bytes == b"independent scratch bytes"),
        "publication leaves the symlink target intact"
    );
    let port = listener.port;
    drop(listener);
    let _next = Listener::start(root, port, None, false);
    assert_eq!(
        state(port, &bearer),
        200,
        "the replacement is a real session record"
    );
}

#[test]
fn a_prior_listener_nonce_dies_even_though_its_bearer_survives() {
    let scratch = cli::OwnedScratch::root("web", "kept-nonce");
    let root = scratch.path();
    let port = free_port();
    let first = Listener::start(root, port, None, false);
    let bearer = first.redeem();
    let nonce = request(port, "GET", "/api/nonce", Some(&bearer), "").field("nonce");
    drop(first);
    let _next = Listener::start(root, port, None, false);
    let test = |nonce: &str| {
        let body = Value::obj([
            ("text", Value::str("scratch draft")),
            ("route", Value::str("a".repeat(64))),
            ("nonce", Value::str(nonce)),
        ])
        .render();
        request(port, "POST", "/api/send", Some(&bearer), &body)
    };
    let old = test(&nonce);
    assert_eq!(
        old.status, 410,
        "the first listener nonce refuses independently of the bearer"
    );
    assert!(
        old.says("expired draft id"),
        "the nonce rule neither checks nor trusts the route"
    );
    let fresh = request(port, "GET", "/api/nonce", Some(&bearer), "").field("nonce");
    assert_eq!(
        test(&fresh).status,
        409,
        "a current nonce reaches the separate route guard"
    );
}

fn root_link(root: &Path, bearer: &str) -> PathBuf {
    let target = root.join("web-target");
    std::fs::create_dir(&target)
        .unwrap_or_else(|error| panic!("create the private scratch target: {error}"));
    mode(&target, 0o700);
    let kept = target.join("sessions");
    write_private(
        &kept,
        format!("{HEADER}{}", record(bearer, epoch())).as_bytes(),
    );
    symlink(&target, root.join("web"))
        .unwrap_or_else(|error| panic!("place the scratch directory symlink: {error}"));
    kept
}

fn directory_diagnostic(listener: Listener, path: &Path, reason: &str) {
    let (_, err) = listener.stop();
    let mut notices = err.iter().filter(|line| line.starts_with(LOAD));
    assert!(
        notices.next().is_some_and(|line| {
            line.contains(&path.display().to_string()) && line.contains(reason)
        }),
        "the rejected directory has a diagnostic with its path and reason"
    );
    assert!(
        notices.next().is_none(),
        "the directory refusal is said once"
    );
}

#[test]
fn a_symlinked_web_directory_does_not_restore_sign_ins() {
    let scratch = cli::OwnedScratch::root("web", "kept-dir-link");
    let root = scratch.path();
    let bearer = fresh_bearer();
    root_link(root, &bearer);
    let port = free_port();
    let listener = Listener::start(root, port, None, false);
    assert_eq!(
        state(port, &bearer),
        401,
        "no session is restored through a directory symlink"
    );
    directory_diagnostic(listener, &root.join("web"), "is a symlink");
}

#[test]
fn revocation_refuses_to_act_through_a_symlinked_web_directory() {
    let scratch = cli::OwnedScratch::root("web", "kept-dir-revoke");
    let root = scratch.path();
    let target = root_link(root, &fresh_bearer());
    let output = refusal(root, free_port());
    let err = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "revocation refuses an unverified directory"
    );
    assert!(
        err.contains("cannot forget the kept sign-ins: open the directory:"),
        "revocation names the failed operation"
    );
    assert!(
        output.stdout.is_empty(),
        "revocation did not start through a symlink"
    );
    assert!(
        ae::store::source_presence(&target) == ae::store::SourcePresence::Regular,
        "revocation did not remove the target"
    );
}

#[test]
fn persistence_accepts_the_trusted_group_and_refuses_other_writers() {
    let scratch = cli::OwnedScratch::root("web", "kept-root-mode");
    let root = scratch.path();
    private_web(root);
    let bearer = fresh_bearer();
    kept(root, &record(&bearer, epoch()));
    let restore = ReadOnlyDirectory(root);
    let port = free_port();
    mode(root, 0o777);
    let refused = Listener::start(root, port, None, false);
    assert_eq!(
        state(port, &bearer),
        401,
        "a root writable by others is refused"
    );
    directory_diagnostic(refused, root, "may be written by others");

    mode(root, 0o775);
    let control = Listener::start(root, port, None, false);
    assert_eq!(
        state(port, &bearer),
        200,
        "the trusted group-writable root loads its sessions"
    );
    drop(control);
    drop(restore);
}
