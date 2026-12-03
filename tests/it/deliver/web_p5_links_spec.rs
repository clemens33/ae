//! The file route and browser wire contract through a live state source.

#![allow(
    clippy::expect_used,
    reason = "fixture failures name the missing witness"
)]

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

use super::{Rig, Running, Value, await_evidence, cli, json, smoke_rig, start_listener};

const WAIT: Duration = Duration::from_secs(20);
/// The file route's read cap as its contract names it: 16 MiB.
const FILE_CAP: usize = 16 * 1024 * 1024;
const PLAIN: &str = "text/plain; charset=utf-8";
pub(super) const REPORT: &str = ".local/backlog1127/w1038/d21-owner-report.html";
pub(super) const HTML: &str = r#"<!doctype html>
<title>P5 owner report</title>
<style>#report { color: rgb(37, 101, 153); }</style>
<p id="report">before script</p>
<script>document.querySelector('#report').textContent = 'P5 report script ran';</script>"#;

pub(super) fn say(rig: &Rig, words: &str) {
    let line = ae::tracked::chat_line_for(ae::time::Timestamp::now(), "tui", "main", "", words);
    ae::store::open(&rig.dir)
        .append_event(&line)
        .unwrap_or_else(|error| panic!("publish report row: {error}"));
}

pub(super) fn write_file(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::write(path, bytes).unwrap_or_else(|error| panic!("fixture {}: {error}", path.display()));
}

pub(super) fn worktree(rig: &Rig) -> PathBuf {
    let here = rig.scratch.join("project");
    fs::create_dir_all(here.join(".local/backlog1127/w1038"))
        .unwrap_or_else(|error| panic!("create fixture worktree: {error}"));
    fs::create_dir_all(here.join("src"))
        .unwrap_or_else(|error| panic!("create fixture source directory: {error}"));
    ae::meta::rewrite(&rig.dir, "work_dir", here.to_str())
        .unwrap_or_else(|error| panic!("record fixture work dir: {error:?}"));
    write_file(&here.join(REPORT), HTML);
    here
}

struct Reply {
    head: String,
    body: Vec<u8>,
}

impl Reply {
    fn status(&self) -> u16 {
        self.head
            .split_ascii_whitespace()
            .nth(1)
            .and_then(|word| word.parse().ok())
            .unwrap_or_else(|| panic!("response status: {}", self.head))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value.trim()))
    }

    fn json(&self) -> Value {
        assert_eq!(self.status(), 200, "{}", self.head);
        let text = std::str::from_utf8(&self.body).expect("state response UTF-8");
        json::parse(text).unwrap_or_else(|error| panic!("state JSON: {error}"))
    }

    fn refusal(&self, context: &str) {
        assert!(self.status() >= 400, "{context}: {}", self.head);
        assert_eq!(self.header("Content-Type"), Some(PLAIN), "{context}");
        let text = std::str::from_utf8(&self.body).expect("refusal text UTF-8");
        assert!(
            !text.trim().is_empty() && text.lines().count() == 1,
            "{context}: {text:?}"
        );
    }
}

fn exchange(addr: SocketAddr, request: &str) -> Reply {
    let mut stream = TcpStream::connect_timeout(&addr, WAIT).expect("connect to file listener");
    stream.set_read_timeout(Some(WAIT)).expect("read deadline");
    stream
        .set_write_timeout(Some(WAIT))
        .expect("write deadline");
    stream.write_all(request.as_bytes()).expect("send request");
    stream.shutdown(Shutdown::Write).expect("end request");
    let mut wire = Vec::new();
    stream.read_to_end(&mut wire).expect("read response whole");
    let split = wire
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .expect("HTTP header framing");
    let body = wire.split_off(split + 4);
    wire.truncate(split);
    Reply {
        head: String::from_utf8(wire).expect("header UTF-8"),
        body,
    }
}

struct Web(Option<Running>);

impl Web {
    fn start(rig: &Rig) -> Self {
        Self(Some(start_listener(&rig.scratch)))
    }

    fn addr(&self) -> SocketAddr {
        self.0.as_ref().expect("live listener").addr()
    }

    fn get(&self, target: &str, fields: &str) -> Reply {
        let addr = self.addr();
        exchange(
            addr,
            &format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\n{fields}\r\n"),
        )
    }

    fn bearer(&self) -> String {
        let addr = self.addr();
        let link = self.0.as_ref().expect("live listener").link();
        let (_, code) = link.split_once("#c=").expect("startup code");
        let body = format!(r#"{{"code":"{code}"}}"#);
        exchange(
            addr,
            &format!(
                "POST /api/session HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
        .json()
        .get_str("session")
        .expect("web session bearer")
        .to_owned()
    }

    fn state(&self, bearer: &str) -> Value {
        self.get("/api/state", &format!("Authorization: Bearer {bearer}\r\n"))
            .json()
    }

    fn file(&self, path: &Path) -> Reply {
        self.get(&format!("/file{}", path.display()), "")
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        if let Some(running) = self.0.take() {
            running.shutdown();
        }
    }
}

fn rows(state: &Value) -> &[Value] {
    let Some(Value::Arr(rows)) = state.get("chat").and_then(|chat| chat.get("rows")) else {
        panic!("the served state has chat rows");
    };
    rows
}

fn name(rig: &Rig, path: &Path) {
    say(rig, &format!("Fixture artifact {}", path.display()));
}

fn record_worktree(rig: &Rig, session: &str, path: &Path, schema: bool) {
    let dir = rig.scratch.join("sessions").join(session);
    fs::create_dir(&dir).expect("fixture session record directory");
    let schema = if schema { "schema=2\n" } else { "" };
    write_file(
        &dir.join("meta"),
        format!(
            "{schema}session={session}\nsession_id=0199c0de-4200-4890-abcd-ef0123456789\nwork_dir={}\nseat.main=lead\n",
            path.display()
        ),
    );
}

#[test]
fn web_p5_wire_ranges_follow_visible_utf16_and_strip_the_line_suffix() {
    let rig = smoke_rig();
    let here = worktree(&rig);
    let report = here.join(REPORT);
    let body = format!(
        "P5 ü🙂 report [{}:12:3] src/example.rs; HTTPS://example.invalid/read /open memo-key",
        report.display()
    );
    say(&rig, &body);
    let web = Web::start(&rig);
    let state = web.state(&web.bearer());
    let row = rows(&state)
        .iter()
        .find(|row| row.get_str("body") == Some(body.as_str()))
        .expect("real say event reached served chat");
    let Some(Value::Arr(links)) = row.get("links") else {
        panic!("served chat row has no file links");
    };
    assert_eq!(links.len(), 3, "the command and memo name stay text");
    let utf16: Vec<u16> = body.encode_utf16().collect();
    for (actual, (label, href)) in links.iter().zip([
        (
            format!("{}:12:3", report.display()),
            format!("/file{}", report.display()),
        ),
        (
            "src/example.rs".to_owned(),
            format!("/file{}/src/example.rs", here.display()),
        ),
        (
            "HTTPS://example.invalid/read".to_owned(),
            "HTTPS://example.invalid/read".to_owned(),
        ),
    ]) {
        let index = |name| match actual.get(name) {
            Some(Value::Num(n)) => usize::try_from(*n).expect("nonnegative offset"),
            _ => panic!("the link has offset {name}"),
        };
        let part = String::from_utf16(&utf16[index("from")..index("to")]).expect("UTF-16 slice");
        assert_eq!(part, label);
        assert_eq!(actual.get_str("href"), Some(href.as_str()));
    }
}

#[test]
fn web_p5_file_types_preserve_bytes_and_only_html_releases_csp() {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde\x00\x00\x00\x0cIDAT\x08\xd7c\xf8\xcf\xc0\x00\x00\x03\x01\x01\x00\xc9\xfe\x92\xef\x00\x00\x00\x00IEND\xaeB`\x82";
    let rig = smoke_rig();
    let here = worktree(&rig);
    let report = here.join(REPORT);
    say(&rig, &format!("Owner report {}", report.display()));
    let cases = [
        ("other.HTM", "text/html; charset=utf-8", HTML.as_bytes()),
        (
            "notes.md",
            PLAIN,
            b"# notes\n<script>literal text</script>\n".as_slice(),
        ),
        ("output.log", PLAIN, "ready ü🙂\n".as_bytes()),
        ("picture.png", "image/png", PNG),
    ];
    for (filename, _, bytes) in cases {
        let path = here.join(filename);
        write_file(&path, bytes);
        name(&rig, &path);
    }
    say(&rig, "Encoded report .local/résumé#100%.md");
    write_file(&here.join(".local/résumé#100%.md"), "literal filename\n");
    let web = Web::start(&rig);
    let html = web.file(&report);
    assert_eq!(html.status(), 200, "bearerless HTML navigation");
    assert_eq!(
        html.header("Content-Type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(html.body, HTML.as_bytes());
    assert!(html.header("Content-Security-Policy").is_none());
    for (field, value) in [
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("Cross-Origin-Opener-Policy", "same-origin"),
    ] {
        assert_eq!(html.header(field), Some(value), "{field}");
    }
    for (name, mime, bytes) in cases {
        let reply = web.file(&here.join(name));
        assert_eq!(reply.status(), 200, "{name}");
        assert_eq!(reply.header("Content-Type"), Some(mime), "{name}");
        assert_eq!(reply.body, bytes, "{name}");
        assert_eq!(
            reply.header("Content-Security-Policy").is_none(),
            mime.starts_with("text/html"),
            "{name}"
        );
    }
    let encoded = web.get(
        &format!(
            "/file{}/.local/r%C3%A9sum%C3%A9%23100%25.md",
            here.display()
        ),
        "",
    );
    assert_eq!(encoded.status(), 200, "decode a UTF-8 name once");
    assert_eq!(encoded.body, b"literal filename\n");
    assert_eq!(web.get("/api/state", "").status(), 401);
    let addr = web.addr();
    assert_eq!(
        exchange(
            addr,
            &format!(
                "GET /file{} HTTP/1.1\r\nHost: unrelated.invalid\r\n\r\n",
                report.display()
            )
        )
        .status(),
        421
    );
    assert_eq!(exchange(addr, &format!("POST /file{} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nContent-Length: 0\r\n\r\n", report.display())).status(), 405);
}

#[test]
fn web_p5_file_needs_the_exact_current_link_and_a_placed_work_dir() {
    let rig = smoke_rig();
    let here = worktree(&rig);
    let shown = here.join(REPORT);
    let unmentioned = here.join("unmentioned.md");
    let outside = rig.scratch.join("project-sibling");
    fs::create_dir_all(outside.join("deeper")).expect("fixture outside directory");
    let outside_file = outside.join("deeper/outside.md");
    let linked = here.join("linked");
    symlink(&outside, &linked).expect("fixture directory alias");
    let through_parent = linked.join("deeper/outside.md");
    let other = rig.scratch.join("other-worktree");
    fs::create_dir(&other).expect("other worktree directory");
    let other_file = other.join("other.md");
    record_worktree(&rig, "other", &other, true);
    record_worktree(&rig, "unplaced", &outside, false);
    for path in [&unmentioned, &outside_file, &other_file] {
        write_file(path, "fixture contents\n");
    }
    for path in [&shown, &outside_file, &through_parent, &other_file] {
        name(&rig, path);
    }
    let web = Web::start(&rig);
    assert_eq!(web.file(&shown).status(), 200, "the linked in-root control");
    assert_eq!(
        web.file(&other_file).status(),
        200,
        "the linked file of another placed session"
    );
    for (path, reason) in [
        (&unmentioned, "in a work dir but missing from chat"),
        (
            &outside_file,
            "in chat but only under an unplaced record's work dir",
        ),
        (
            &through_parent,
            "in chat but resolves outside through a directory alias",
        ),
    ] {
        web.file(path).refusal(reason);
    }
    // Keep the on-disk file and its work dir, and remove only its occurrence.
    write_file(&rig.dir.join("events.jsonl"), "");
    say(&rig, "P5 replacement reached the chat");
    let bearer = web.bearer();
    assert!(
        await_evidence(WAIT, || {
            let state = web.state(&bearer);
            let rows = rows(&state);
            (rows
                .iter()
                .any(|row| row.get_str("body") == Some("P5 replacement reached the chat"))
                && !rows.iter().any(|row| {
                    row.get_str("body")
                        .is_some_and(|body| body.contains(REPORT))
                }))
            .then_some(())
        })
        .is_some(),
        "replacement is the current served chat"
    );
    web.file(&shown)
        .refusal("the former link is no longer in the current chat");
}

#[test]
fn web_p5_topic_file_needs_a_turn_in_a_served_window() {
    let rig = smoke_rig();
    let here = worktree(&rig);
    let shown = here.join("older-shown.txt");
    let cut = here.join("older-cut.txt");
    let unlinked = here.join("older-unlinked.txt");
    for path in [&shown, &cut, &unlinked] {
        write_file(path, "historical file fixture\n");
    }
    let journal: String = (0_i64..1001)
        .map(|i| {
            let words = match i {
                0 => format!("#smoke Cut file {}", cut.display()),
                500 => format!("#smoke Shown file {}", shown.display()),
                1..=499 => format!("#smoke Other historical turn {i}"),
                _ => format!("Recent untagged turn {i}"),
            };
            let at = ae::time::Timestamp::from_epoch(1_800_000_000 + i);
            ae::tracked::chat_line_for(at, "tui", "main", "", &words)
        })
        .collect();
    ae::store::open(&rig.dir)
        .append_event(&journal)
        .expect("publish historical file fixture");

    let web = Web::start(&rig);
    let bearer = web.bearer();
    let state = web.state(&bearer);
    assert_eq!(rows(&state).len(), 500, "All retains its original window");
    assert!(rows(&state).iter().all(|row| {
        row.get_str("body")
            .is_some_and(|body| body.starts_with("Recent untagged turn "))
    }));
    let topic = web.get(
        "/api/topic/smoke",
        &format!("Authorization: Bearer {bearer}\r\n"),
    );
    assert_eq!(topic.status(), 200, "the topic is selectable");
    assert_eq!(
        web.file(&cut).status(),
        404,
        "linked only before both windows"
    );
    assert_eq!(
        web.file(&unlinked).status(),
        404,
        "unlinked under the same work dir"
    );
    let reply = web.file(&shown);
    assert_eq!(reply.status(), 200, "linked in the topic window only");
    assert_eq!(reply.body, b"historical file fixture\n");
}

#[test]
fn web_p5_a_placed_home_work_dir_does_not_authorize_the_home() {
    let rig = smoke_rig();
    let project = worktree(&rig);
    let home = rig.scratch.join("viewer-home");
    fs::create_dir(&home).expect("fixture viewer home");
    record_worktree(&rig, "home-root", &home, true);
    record_worktree(&rig, "above-home", &rig.scratch, true);
    let home_file = home.join("fixture-secret.txt");
    write_file(&home_file, "a fixture file under home\n");
    let report = project.join(REPORT);
    name(&rig, &report);
    name(&rig, &home_file);

    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .expect("reserve a listener port")
        .local_addr()
        .expect("listener address")
        .port();
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut child = cli::ae()
        .env("HOME", &home)
        .env("AE_HOME", &rig.scratch)
        .env("CONFIG_FILE", rig.scratch.join("config"))
        .env("AE_TMUX_SERVER_KIND", "socket")
        .env("AE_TMUX_SERVER", &rig.sock)
        .args(["web", "--port", &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the listener with a private HOME");
    let stdout = child.stdout.take().expect("fixture listener stdout");
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut output = BufReader::new(stdout);
        let mut line = String::new();
        let _ = output.read_line(&mut line);
        let _ = tx.send(line.starts_with("ae web:") && line.contains("/#c="));
        let _ = std::io::copy(&mut output, &mut std::io::sink());
    });
    let startup = rx.recv_timeout(WAIT);
    let result = || {
        assert_eq!(
            startup,
            Ok(true),
            "fixture listener accepted the private port"
        );
        let get = |path: &Path| {
            exchange(
                addr,
                &format!(
                    "GET /file{} HTTP/1.1\r\nHost: {addr}\r\n\r\n",
                    path.display()
                ),
            )
        };
        assert_eq!(
            get(&report).status(),
            200,
            "its separately recorded worktree serves the linked report"
        );
        get(&home_file).refusal("a record naming HOME or its ancestor cannot authorize it");
    };
    let outcome = std::panic::catch_unwind(result);
    drop(child);
    reader.join().expect("fixture listener stdout closed");
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn web_p5_file_refuses_unreadable_or_unsupported_targets_as_plain_text() {
    let rig = smoke_rig();
    let here = worktree(&rig);
    let missing = here.join("missing.md");
    let folder = here.join("folder.html");
    let bad_utf8 = here.join("invalid.txt");
    let with_nul = here.join("binary.bin");
    let pdf = here.join("plain.pdf");
    let too_large = here.join("oversized.txt");
    let at_cap = here.join("at-cap.txt");
    let here_pdf = b"%PDF-1.4\n%%EOF\n";
    fs::create_dir(&folder).expect("fixture folder");
    write_file(&bad_utf8, [0xff, b'\n']);
    write_file(&with_nul, b"\x00binary\n");
    write_file(&pdf, here_pdf);
    // Plain text the route serves whole, so only the cap can refuse the larger.
    write_file(&too_large, vec![b'a'; FILE_CAP + 1]);
    write_file(&at_cap, vec![b'a'; FILE_CAP]);
    let alias = here.join("alias.html");
    symlink(here.join(REPORT), &alias).expect("fixture leaf alias");
    let paths = [&missing, &folder, &bad_utf8, &with_nul, &pdf, &alias];
    let report = here.join(REPORT);
    name(&rig, &report);
    say(&rig, &format!("Folder spelling {}/", report.display()));
    for path in paths.into_iter().chain([&too_large, &at_cap]) {
        name(&rig, path);
    }
    let web = Web::start(&rig);
    assert_eq!(
        web.file(&report).status(),
        200,
        "same-root positive control"
    );
    let over = web.file(&too_large);
    assert_eq!(over.status(), 413, "one byte over the cap: {}", over.head);
    over.refusal("one byte over the 16 MiB cap");
    let whole = web.file(&at_cap);
    assert_eq!(whole.status(), 200, "exactly the cap: {}", whole.head);
    assert_eq!(
        whole.body.len(),
        FILE_CAP,
        "the file at the cap is served whole"
    );
    for path in paths {
        web.file(path).refusal(&path.display().to_string());
    }
    web.get("/file/bad%QZ/name.md", "")
        .refusal("malformed percent escape");
    web.get(&format!("/file{}/", report.display()), "")
        .refusal("a trailing slash requires a directory");
}
