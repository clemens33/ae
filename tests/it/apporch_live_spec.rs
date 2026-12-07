//! A private terminal and a real ae web process share this fixture's state
//! root. Only the external browser is substituted.

use super::*;
use crate::{cli, web_run};
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpStream};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::UnixListener;
use std::process::Stdio;

fn web_control(screen: &str) -> bool {
    panel_text(screen)
        .lines()
        .next()
        .is_some_and(|header| header.contains("ae web"))
}

fn program(rig: &Rig) -> PathBuf {
    let path = rig.scratch.join("opener");
    let argv = quote(&rig.scratch.join("argv").display().to_string());
    let payload = quote(&rig.scratch.join("payload").display().to_string());
    let done = quote(&rig.scratch.join("opener-done").display().to_string());
    let script = format!(
        "#!/bin/sh\nset -eu\numask 077\n\
         printf '%s\\n' \"$#\" \"$1\" > {argv}\n\
         if [ \"$1\" = - ]; then cat > {payload}; else cat \"$1\" > {payload}; fi\n\
         printf '%s\\n' 'apporch-opener-stdout'\n\
         printf '%s\\n' 'apporch-opener-stderr' >&2\n\
         : > {done}\n"
    );
    std::fs::write(&path, script).expect("private browser stub");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
        .expect("executable browser stub");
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

/// Check the ordinary app and orchestrator records, including their journals.
/// Read only real fixture files and never disclose bytes from them on failure.
fn assert_no_code(dir: &Path, code: &str) {
    for entry in std::fs::read_dir(dir).expect("scratch records") {
        let entry = entry.expect("record entry");
        let kind = entry.file_type().expect("record type");
        if kind.is_dir() {
            assert_no_code(&entry.path(), code);
        } else if kind.is_file() {
            let bytes = std::fs::read(entry.path()).expect("scratch record");
            assert!(
                !bytes
                    .windows(code.len())
                    .any(|part| part == code.as_bytes()),
                "browser code appeared in a session record"
            );
        }
    }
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
    let opener = quote(&program(&rig).display().to_string());
    let line = format!("AE_TEST_WEB_OPENER={opener} {}", command(&[], &rc, true));
    let pane = rig.pane("host", &line);
    rig.wait(&pane, "ordinary session is loaded", |s| lands(s, "one"));
    send(&rig, &pane, "O");
    rig.wait(&pane, "the live panel has a web control", web_control);
    send(&rig, &pane, "W");
    rig.wait(&pane, "the stale socket is no listener", |s| {
        s.contains("ae web is not running") && s.contains("start it with `ae web`")
    });
    assert!(!rig.scratch.join("argv").exists(), "no browser was run");
    assert!(!web.join("lock").exists(), "the app never starts ae web");

    let port = web_run::free_port();
    let mut served = cli::ae()
        .env("AE_HOME", &rig.home)
        .env("CONFIG_FILE", rig.home.join("config"))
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
    assert!(startup.starts_with(&format!("ae web: http://127.0.0.1:{port}/#c=")));
    assert!(hint.starts_with("ae web: open it in a browser"));

    send(&rig, &pane, "W");
    rig.wait(&pane, "the loader and opener completed", |s| {
        s.contains("ae web opened in your browser")
    });
    bounded("the stub recorded its input", || {
        rig.scratch.join("opener-done").exists()
    });
    let argv = std::fs::read_to_string(rig.scratch.join("argv")).expect("opener argv");
    let (arity, arg) = argv
        .trim_end_matches('\n')
        .split_once('\n')
        .expect("one argv line");
    assert_eq!(arity, "1");
    let payload = std::fs::read_to_string(rig.scratch.join("payload")).expect("opener input");
    let prefix = format!("http://127.0.0.1:{port}/#c=");
    let code = payload
        .split_once(&prefix)
        .and_then(|(_, tail)| tail.get(..32))
        .expect("a sign-in code for the running listener");
    assert!(code.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    if cfg!(target_os = "macos") {
        assert!(arg == "-" && payload == format!("open location \"{prefix}{code}\"\n"));
    } else {
        assert_eq!(Path::new(arg).parent(), Some(web.as_path()));
    }
    assert!(!arg.contains(code), "opener argv carries no sign-in code");
    assert!(!startup.ends_with(code), "W mints a different code");
    assert!(redeem(port, code), "browser can sign in with the app link");
    assert!(
        matches!(
            out.recv_timeout(Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ),
        "the app link produced no additional line in web's stdout"
    );
    let (ok, captured) = rig.pane_tmux(&["capture-pane", "-p", "-S", "-", "-t", &pane]);
    assert!(ok, "read the private app's frame and history");
    assert!(
        !captured.contains(code),
        "no code in the frame or scrollback"
    );
    assert!(
        !captured.contains("apporch-opener-std"),
        "opener streams stay private"
    );
    assert_no_code(&rig.home.join("sessions"), code);
    quit(&rig, &pane, &rc);
}
