//! A private terminal and a real ae web process share this fixture's state
//! root. Only the external browser is substituted.

use super::*;
use crate::{cli, web_run};
use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpStream};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Stdio;

fn web_control(screen: &str) -> bool {
    panel_text(screen)
        .lines()
        .next()
        .is_some_and(|header| header.contains("ae web"))
}

fn program(rig: &Rig, parent: &str) -> PathBuf {
    let path = rig.scratch.join(format!("{parent}-opener"));
    let argv = quote(
        &rig.scratch
            .join(format!("{parent}-argv"))
            .display()
            .to_string(),
    );
    let payload = quote(
        &rig.scratch
            .join(format!("{parent}-payload"))
            .display()
            .to_string(),
    );
    let done = quote(
        &rig.scratch
            .join(format!("{parent}-done"))
            .display()
            .to_string(),
    );
    let script = format!(
        "#!/bin/sh\nset -eu\numask 077\n\
         printf '%s\\n' \"$#\" \"${{1-}}\" > {argv}\n\
         cat > {payload}\n\
         printf '%s\\n' 'apporch-opener-stdout'\n\
         printf '%s\\n' 'apporch-opener-stderr' >&2\n\
         : > {done}\n"
    );
    std::fs::write(&path, script).expect("private browser stub");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
        .expect("executable browser stub");
    crate::warm::script(&path);
    path
}

fn redeem(port: u16, code: &str) -> bool {
    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("live listener");
    client.set_read_timeout(Some(WAIT)).expect("read limit");
    client.set_write_timeout(Some(WAIT)).expect("write limit");
    let body = format!(r#"{{"code":"{code}"}}"#);
    write!(
        client,
        "POST /api/session HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
         Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .expect("browser submits its code");
    let mut reply = String::new();
    client.read_to_string(&mut reply).expect("session response");
    reply.starts_with("HTTP/1.1 200 ") && reply.contains("\"session\":")
}

/// Check the entire state root, including the web directory and journals.
/// Read only real fixture files and never disclose bytes from them on failure.
fn assert_no_code(dir: &Path, code: &str) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => panic!("read scratch records: {error}"),
    };
    for entry in entries {
        let entry = entry.expect("record entry");
        let kind = entry.file_type().expect("record type");
        if kind.is_dir() {
            assert_no_code(&entry.path(), code);
        } else if kind.is_file() {
            let bytes = match std::fs::read(entry.path()) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => panic!("read scratch record: {error}"),
            };
            assert!(
                !bytes
                    .windows(code.len())
                    .any(|part| part == code.as_bytes()),
                "browser code appeared in a state-root file"
            );
        }
    }
}

fn code_at<'a>(line: &'a str, prefix: &str, suffix: &str) -> &'a str {
    let code = line
        .strip_prefix(prefix)
        .and_then(|tail| tail.strip_suffix(suffix))
        .expect("exact credential framing");
    assert!(
        code.len() == 32 && code.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "expected a 32-digit lowercase hexadecimal code"
    );
    code
}

fn assert_no_credential_leak(rig: &Rig, pane: &str, socket: &Path, code: &str, start_code: &str) {
    let (ok, captured) = rig.pane_tmux(&["capture-pane", "-p", "-S", "-", "-t", pane]);
    assert!(ok, "read the private app's frame and history");
    assert!(
        !captured.contains(code) && !captured.contains(start_code),
        "no code in the frame or scrollback"
    );
    assert!(
        !captured.contains("apporch-opener-std"),
        "opener streams stay private"
    );
    assert_no_code(&rig.home, start_code);
    assert_no_code(&rig.home, code);

    let client = UnixStream::connect(socket).expect("the real binary owns the socket");
    // macOS may reject a timeout once the peer has closed the stream.
    drop(client.set_read_timeout(Some(WAIT)));
    let mut reply = Vec::new();
    client
        .take(64)
        .read_to_end(&mut reply)
        .expect("complete socket reply");
    assert!(
        reply.as_slice() == b"refused\n"
            || (cfg!(target_os = "macos") && reply.as_slice() == b"opened\n"),
        "the real binary returns only a status line"
    );
}

#[test]
fn w_uses_the_running_web_binary_and_never_puts_the_sign_in_code_in_tmux() {
    let rig = configured("aoweb");
    launch_seat(&rig);
    let web = rig.home.join("web");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&web)
        .expect("private web directory");
    let socket = web.join("link.sock");
    let stale = UnixListener::bind(&socket).expect("fixture's stale socket");
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
        .expect("private socket mode");
    drop(stale);

    let rc = rig.scratch.join("rc-opener");
    let app_stub = quote(&program(&rig, "app").display().to_string());
    let line = format!("AE_TEST_WEB_OPENER={app_stub} {}", command(&[], &rc, true));
    let pane = rig.pane("host", &line);
    rig.wait(&pane, "ordinary session is loaded", |s| lands(s, "one"));
    send(&rig, &pane, "O");
    rig.wait(&pane, "the live panel has a web control", web_control);
    if !cfg!(target_os = "macos") {
        send(&rig, &pane, "W");
        rig.wait(&pane, "the stale socket is no listener", |s| {
            s.contains("ae web is not running") && s.contains("start it with `ae web`")
        });
        assert!(!rig.scratch.join("app-argv").exists(), "no browser was run");
        assert!(!web.join("lock").exists(), "Linux never starts ae web");
    }

    let port = web_run::free_port();
    let mut served = cli::ae()
        .env("AE_HOME", &rig.home)
        .env("CONFIG_FILE", rig.home.join("config"))
        .env("AE_TEST_WEB_OPENER", program(&rig, "listener"))
        .args(["web", "--port", &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the real web binary on this state root");
    let out = web_run::lines(served.stdout.take());
    let startup = out
        .recv_timeout(WAIT)
        .expect("web printed its startup link");
    let hint = out
        .recv_timeout(WAIT)
        .expect("web printed its startup hint");
    let prefix = format!("http://127.0.0.1:{port}/#c=");
    let start_code = code_at(&startup, &format!("ae web: {prefix}"), "");
    assert!(hint.starts_with("ae web: open it in a browser"));

    send(&rig, &pane, "W");
    let code = if cfg!(target_os = "macos") {
        rig.wait(&pane, "the listener opened a browser", |s| {
            s.contains("ae web opened in your browser")
        });
        bounded("the listener stub recorded its input", || {
            rig.scratch.join("listener-done").exists()
        });
        let argv = std::fs::read_to_string(rig.scratch.join("listener-argv")).expect("opener argv");
        assert!(argv.as_bytes() == b"1\n-\n", "argv is a single dash");
        let payload = std::fs::read_to_string(rig.scratch.join("listener-payload"))
            .expect("listener opener input");
        let code = code_at(&payload, &format!("open location \"{prefix}"), "\"\n");
        assert!(
            matches!(
                out.recv_timeout(Duration::from_millis(100)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ),
            "a successful browser handoff writes nothing else to web stdout"
        );
        code.to_owned()
    } else {
        rig.wait(&pane, "the app points to the ae web terminal", |s| {
            s.contains("open the newest link from the ae web terminal")
        });
        assert!(
            !rig.scratch.join("listener-argv").exists(),
            "Linux opens nothing"
        );
        let fresh = out
            .recv_timeout(WAIT)
            .expect("the web terminal gets the link");
        code_at(&fresh, &format!("ae web: new link {prefix}"), "").to_owned()
    };
    assert!(
        !rig.scratch.join("app-argv").exists(),
        "the app never runs the opener"
    );
    assert!(start_code != code, "W provides a different code");
    assert!(redeem(port, &code), "the new link signs in");
    assert_no_credential_leak(&rig, &pane, &socket, &code, start_code);
    quit(&rig, &pane, &rc);
}

/// A tmux shim delays the external start command without delaying the app's other tmux reads.
/// Its count includes failed spawn attempts. Every other command goes to the same real server.
#[cfg(target_os = "macos")]
fn delayed_web_start(rig: &Rig) -> PathBuf {
    let bin = rig.scratch.join("web-bin");
    std::fs::create_dir(&bin).expect("owned external command directory");
    let path = bin.join("tmux");
    let starts = quote(&rig.scratch.join("web-starts").display().to_string());
    let release = quote(&rig.scratch.join("web-release").display().to_string());
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nset -eu\n\
             case \" $* \" in\n\
                *\" new-session \"*\" web --from-app \"*)\n\
                     printf '%s\\n' start >> {starts}\n\
                     n=0\n\
                     while [ ! -e {release} ]; do\n\
                         n=$((n + 1))\n\
                         [ \"$n\" -lt 300 ] || exit 1\n\
                         sleep 0.05\n\
                     done ;;\n\
             esac\n\
             export PATH=\"${{PATH#*:}}\"\n\
             exec tmux \"$@\"\n"
        ),
    )
    .expect("owned tmux shim");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
        .expect("executable tmux shim");
    crate::warm::script(&path);
    bin
}

#[cfg(target_os = "macos")]
fn web_app(rig: &Rig, port: u16) -> (String, PathBuf) {
    let bin = quote(&delayed_web_start(rig).display().to_string());
    let opener = quote(&program(rig, "from-app").display().to_string());
    let fallback = program(rig, "fallback");
    for (name, value) in [
        ("AE_TEST_WEB_OPENER", fallback.as_path()),
        ("AE_HOME", rig.home.as_path()),
        ("HOME", rig.scratch.path()),
    ] {
        assert!(
            rig.pane_tmux(&[
                "set-environment",
                "-g",
                name,
                value.to_str().expect("fixture path")
            ])
            .0,
            "keep even an incorrectly inherited child on the fixture"
        );
    }
    let rc = rig.scratch.join("rc-web-app");
    let line = format!(
        "PATH={bin}:\"$PATH\" AE_TEST_WEB_OPENER={opener} AE_TEST_WEB_PORT={port} {}",
        command(&[], &rc, true)
    );
    let pane = rig.pane("host", &line);
    rig.wait(&pane, "ordinary session is loaded", |s| lands(s, "one"));
    send(rig, &pane, "O");
    rig.wait(&pane, "the live panel has a web control", web_control);
    (pane, rc)
}

#[cfg(target_os = "macos")]
fn wait_for_web_start(rig: &Rig, pane: &str) {
    send(rig, pane, "W");
    rig.wait(
        pane,
        "the app shows progress before the child starts",
        |s| s.contains("starting ae web"),
    );
    bounded("the external start command ran", || {
        rig.scratch.join("web-starts").exists()
    });
}

#[cfg(target_os = "macos")]
fn release_web_start(rig: &Rig) {
    std::fs::write(rig.scratch.join("web-release"), b"").expect("release owned tmux shim");
}

#[cfg(target_os = "macos")]
fn unauthenticated_poll(port: u16) {
    let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("daemon listens");
    client.set_read_timeout(Some(WAIT)).expect("read limit");
    client.set_write_timeout(Some(WAIT)).expect("write limit");
    write!(
        client,
        "GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    )
    .expect("send poll without a bearer");
    let mut reply = String::new();
    client
        .read_to_string(&mut reply)
        .expect("read 401 response");
    assert!(reply.starts_with("HTTP/1.1 401 "));
    assert!(reply.contains("no session: open the newest link from ae web"));
}

#[cfg(target_os = "macos")]
#[test]
fn w_starts_one_quiet_daemon_then_reuses_it_and_leaves_it_running() {
    let rig = configured("aowebstart");
    launch_seat(&rig);
    let port = web_run::free_port();
    let (pane, rc) = web_app(&rig, port);
    wait_for_web_start(&rig, &pane);

    send(&rig, &pane, "W");
    rig.wait(&pane, "the repeat W is handled during startup", |s| {
        s.contains("ae web is starting")
    });
    release_web_start(&rig);
    rig.wait(&pane, "the daemon opened a signed-in browser", |s| {
        s.contains("ae web opened in your browser")
    });
    bounded("the listener's fake opener ran", || {
        rig.scratch.join("from-app-done").exists()
    });
    let argv = std::fs::read_to_string(rig.scratch.join("from-app-argv")).expect("opener argv");
    assert!(
        argv.as_bytes() == b"1\n-\n",
        "the opener gets its input on stdin"
    );
    let payload = std::fs::read_to_string(rig.scratch.join("from-app-payload"))
        .expect("listener opener input");
    let prefix = format!("open location \"http://127.0.0.1:{port}/#c=");
    let code = code_at(&payload, &prefix, "\"\n");
    assert!(redeem(port, code), "the opener received a usable code");

    unauthenticated_poll(port);
    let (ok, identity) = rig.tmux(&[
        "display-message",
        "-p",
        "-t",
        "=ae-web:",
        "#{pane_id} #{pane_pid}",
    ]);
    assert!(ok, "the daemon has its own visible pane");
    let (daemon_pane, _) = identity.trim().split_once(' ').expect("pane and PID");

    rig.wait(&pane, "the first open hint expires", |s| {
        !s.contains("ae web opened in your browser")
    });
    send(&rig, &pane, "W");
    rig.wait(
        &pane,
        "reuse opens the browser or offers a retry during cooldown",
        |s| s.contains("ae web opened in your browser") || s.contains("press W again"),
    );
    let (ok, same) = rig.tmux(&[
        "display-message",
        "-p",
        "-t",
        daemon_pane,
        "#{pane_id} #{pane_pid}",
    ]);
    assert!(ok, "the same pane survives reuse");
    assert_eq!(identity, same, "reuse keeps the same process");
    let starts = std::fs::read_to_string(rig.scratch.join("web-starts")).expect("start attempts");
    assert_eq!(starts, "start\n", "repeat W and reuse both keep one start");
    for target in [&pane, daemon_pane] {
        let (ok, history) = rig.pane_tmux(&["capture-pane", "-p", "-S", "-", "-t", target]);
        assert!(ok, "capture owned terminal history");
        assert!(
            !history.contains("#c="),
            "no startup or fresh link in a terminal"
        );
        assert!(!history.contains(code), "no opener code in a terminal");
        assert!(
            !history.contains("apporch-opener-std"),
            "opener streams stay private"
        );
    }
    assert_no_code(&rig.home, code);
    assert_no_code(&rig.home, "#c=");
    assert!(
        !rig.scratch.join("fallback-done").exists(),
        "the child got the app's opener"
    );

    quit(&rig, &pane, &rc);
    unauthenticated_poll(port);
    assert!(
        rig.tmux(&["display-message", "-p", "-t", daemon_pane, "#{pane_pid}"])
            .0
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_port_taken_after_the_start_began_is_reported_by_the_app() {
    let rig = configured("aowebrace");
    launch_seat(&rig);
    let port = web_run::free_port();
    let (pane, rc) = web_app(&rig, port);
    wait_for_web_start(&rig, &pane);
    let busy = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .expect("the fixture takes the port after app preflight");
    release_web_start(&rig);
    rig.wait(&pane, "the hint reports the actual child bind error", |s| {
        s.contains(&format!("port {port} in use"))
    });
    assert!(
        !rig.scratch.join("from-app-done").exists(),
        "no browser was opened"
    );
    assert!(
        !rig.scratch.join("fallback-done").exists(),
        "no fallback opener was run"
    );
    drop(busy);
    quit(&rig, &pane, &rc);
}
