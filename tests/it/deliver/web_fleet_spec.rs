//! Compare the live app sidebar and authenticated web response on the same
//! private tmux fleet. Hold the fleet read after a poll and prove the next
//! conditional poll answers before releasing it.

#![allow(
    clippy::disallowed_methods,
    reason = "the acceptance rig owns its filesystem and loopback sockets"
)]

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, TcpListener};
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

use ae::json::{self, Value};

use super::{Rig, await_evidence};
use crate::cli::{self, OwnedChild};

#[path = "topiclive_spec.rs"]
pub(super) mod topiclive_spec;
#[path = "web_fleet_clock_spec.rs"]
mod web_fleet_clock_spec;

const WAIT: Duration = Duration::from_secs(20);
const HTTP_WAIT: Duration = Duration::from_secs(4);
const UNKNOWN: &str = "unpublished";
const ORCH: &str = "orchestrator";
const STOPPED: &str = "saved";

fn write(path: &Path, text: &str) {
    fs::write(path, text).unwrap_or_else(|error| panic!("fixture {}: {error}", path.display()));
}

fn tmux(rig: &Rig, args: &[&str]) -> String {
    let (ok, out) = rig.tmux(args);
    assert!(ok, "private tmux {args:?}: {out}");
    out.trim().to_owned()
}

fn uuid(index: u8) -> String {
    format!("0199c0de-4200-4890-abcd-ef01234567{index:02x}")
}

fn record(rig: &Rig, name: &str, index: u8, roster: &[(&str, &str)], role: &str) {
    let dir = rig.scratch.join("sessions").join(name);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("record {name}: {error}"));
    let mut meta = format!(
        "session={name}\nmode=local\nsession_id={}\ntmux_server_kind=socket\ntmux_server={}\n{role}",
        uuid(index),
        rig.sock.display()
    );
    for (slot, agent) in roster {
        let _ = writeln!(
            meta,
            "seat.{slot}={agent}\nagent_bin.{slot}=codex\nlaunch_id.{slot}=launch-{agent}"
        );
    }
    write(&dir.join("meta"), &meta);
    write(&dir.join("events.jsonl"), "");
    ae::watchdog_glue::touch_beat(&dir)
        .unwrap_or_else(|error| panic!("fixture beat for {name}: {error}"));
}

fn live(rig: &Rig, name: &str, index: u8) {
    tmux(rig, &["set-environment", "-t", name, "AE_SESSION", "1"]);
    let id = uuid(index);
    for (option, value) in [
        ("@ae_session_uuid", id.as_str()),
        ("@ae_attn_rank", "0"),
        ("@ae_look", "off"),
    ] {
        tmux(rig, &["set-option", "-t", name, option, value]);
    }
}

fn pane(rig: &Rig, first: bool, session: &str, slot: &str) -> String {
    let mut args = vec![if first { "new-session" } else { "new-window" }];
    args.extend(["-d", "-P", "-F", "#{pane_id}"]);
    args.extend([if first { "-s" } else { "-t" }, session, "sleep", "600"]);
    let pane = tmux(rig, &args);
    tmux(rig, &["set-option", "-p", "-t", &pane, "@ae_slot", slot]);
    pane
}

fn publish(rig: &Rig, name: &str, agents: &[(&str, &str, &str, &str)]) {
    let mut fact = format!("v3;{};3600", ae::time::Timestamp::now().epoch());
    for (agent, state, pane, task) in agents {
        fact.push(';');
        fact.push_str(&[*agent, "fixture", *state, *pane, "", "", "", "", *task].join(":"));
    }
    tmux(rig, &["set-option", "-t", name, "@ae_agents", &fact]);
}

fn fleet() -> Rig {
    let rig = Rig::new("wp3", "codex", 0);
    let name = &rig.session;
    record(
        &rig,
        name,
        1,
        &[
            ("main", "tui"),
            ("worker.0", "background"),
            ("spawned.0", "quiet"),
            ("spawned.1", "deadone"),
            ("spawned.2", "deadtwo"),
        ],
        "",
    );
    live(&rig, name, 1);
    let background = pane(&rig, false, name, "worker.0");
    let quiet = pane(&rig, false, name, "spawned.0");
    publish(
        &rig,
        name,
        &[
            ("tui", "working", &rig.pane, ""),
            ("background", "idle", &background, "1"),
            ("quiet", "done", &quiet, ""),
            ("deadone", "dead", "", ""),
            ("deadtwo", "dead", "", ""),
        ],
    );

    let _ = pane(&rig, true, UNKNOWN, "main");
    record(&rig, UNKNOWN, 2, &[("main", "unpublished-agent")], "");
    live(&rig, UNKNOWN, 2);

    let orch = pane(&rig, true, ORCH, "main");
    let orch_pair = pane(&rig, false, ORCH, "worker.0");
    let overlay = rig.scratch.join("orchestrator.config");
    write(&overlay, "[workspace]\norchestrator = true\n");
    record(
        &rig,
        ORCH,
        3,
        &[("main", "excluded"), ("worker.0", "excluded-pair")],
        &format!(
            "schema=2\nlayout=lead-pair\nmeta_agent=true\nlocal_config={}\nmain_pane={orch}\n",
            overlay.display()
        ),
    );
    live(&rig, ORCH, 3);
    tmux(&rig, &["set-option", "-t", ORCH, "@ae_main_pane", &orch]);
    publish(
        &rig,
        ORCH,
        &[
            ("excluded", "working", &orch, ""),
            ("excluded-pair", "done", &orch_pair, ""),
        ],
    );
    record(&rig, STOPPED, 4, &[("main", "saved-agent")], "");
    write(&rig.scratch.join("config"), "[workspace]\n");
    rig
}

fn app_counts(rig: &Rig) -> String {
    let home = format!("AE_HOME={}", rig.scratch.display());
    let config = format!("CONFIG_FILE={}/config", rig.scratch.display());
    let server = format!("AE_TMUX_SERVER={}", rig.sock.display());
    let pane = tmux(
        rig,
        &[
            "new-window",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            UNKNOWN,
            "env",
            &home,
            &config,
            "AE_TMUX_SERVER_KIND=socket",
            &server,
            env!("CARGO_BIN_EXE_ae"),
            "app",
            "--new",
        ],
    );
    tmux(
        rig,
        &["resize-window", "-t", &pane, "-x", "160", "-y", "45"],
    );
    await_evidence(WAIT, || {
        let screen = tmux(rig, &["capture-pane", "-p", "-t", &pane]);
        if !screen.contains(&rig.session) || !screen.contains(UNKNOWN) {
            return None;
        }
        screen
            .lines()
            .find(|row| {
                ["◈ ", "@ ", "Agents "]
                    .iter()
                    .any(|count| row.trim_start().starts_with(count))
            })
            .map(|row| row.split('│').next().unwrap_or_default().trim().to_owned())
    })
    .unwrap_or_else(|| panic!("app sidebar did not load the fixture fleet"))
}

struct Reply {
    head: String,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value.trim()))
    }

    fn json(&self) -> Value {
        assert!(self.head.starts_with("HTTP/1.1 200 "), "{}", self.head);
        json::parse(&self.body).unwrap_or_else(|error| panic!("invalid JSON response: {error}"))
    }
}

struct Web {
    port: u16,
    bearer: String,
}

impl Web {
    fn start(root: &Path, socket: &Path, gates: &Path) -> (OwnedChild, Self) {
        let (child, port, link) = Self::listen(root, socket, gates, None);
        let (_, code) = link
            .split_once("#c=")
            .unwrap_or_else(|| panic!("no startup code"));
        (child, Self::login(port, code))
    }

    /// The listener process alone: its port and its unspent startup link.
    /// `front` is a directory the process searches before its own PATH.
    fn listen(
        root: &Path,
        socket: &Path,
        gates: &Path,
        front: Option<&Path>,
    ) -> (OwnedChild, u16, String) {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .map_or_else(
                |error| panic!("bind fixture port: {error}"),
                |addr| addr.port(),
            );
        let mut command = cli::ae();
        if let Some(front) = front {
            let path = command
                .get_envs()
                .find_map(|(name, value)| (name == "PATH").then_some(value?))
                .map_or_else(
                    || panic!("the runner sets a PATH"),
                    |path| format!("{}:{}", front.display(), path.to_string_lossy()),
                );
            command.env("PATH", path);
        }
        let mut child = command
            .env("AE_HOME", root)
            .env("CONFIG_FILE", root.join("config"))
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", socket)
            .env("AE_TEST_APP_READ_GATE", gates)
            .args(["web", "--port", &port.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|error| panic!("start fixture listener: {error}"));
        let stdout = child
            .stdout
            .take()
            .unwrap_or_else(|| panic!("listener output"));
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let mut first = String::new();
            let mut output = BufReader::new(stdout);
            let _ = output.read_line(&mut first);
            let _ = send.send(first);
            let _ = std::io::copy(&mut output, &mut std::io::sink());
        });
        let link = receive
            .recv_timeout(WAIT)
            .unwrap_or_else(|error| panic!("listener link: {error}"));
        (child, port, link.trim().to_owned())
    }

    fn login(port: u16, code: &str) -> Self {
        let mut web = Self {
            port,
            bearer: String::new(),
        };
        let body = format!(r#"{{"code":"{code}"}}"#);
        let reply = web.request(
            "POST",
            "/api/session",
            &format!("Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\n"),
            &body,
        );
        reply
            .json()
            .get_str("session")
            .unwrap_or_else(|| panic!("page bearer"))
            .clone_into(&mut web.bearer);
        web
    }

    fn request(&self, verb: &str, path: &str, fields: &str, body: &str) -> Reply {
        let mut client = crate::web_run::connect((Ipv4Addr::LOCALHOST, self.port))
            .unwrap_or_else(|error| panic!("connect to fixture listener: {error}"));
        client
            .set_read_timeout(Some(HTTP_WAIT))
            .unwrap_or_else(|error| panic!("poll deadline: {error}"));
        write!(client,
            "{verb} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{fields}Content-Length: {}\r\n\r\n{body}",
            self.port, body.len(),
        ).and_then(|()| client.shutdown(Shutdown::Write))
            .unwrap_or_else(|error| panic!("send fixture request: {error}"));
        let mut answer = String::new();
        client
            .read_to_string(&mut answer)
            .unwrap_or_else(|error| panic!("answer while the fleet read can be held: {error}"));
        let (head, body) = answer
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("HTTP framing"));
        Reply {
            head: head.to_owned(),
            body: body.to_owned(),
        }
    }

    fn authenticated(&self, path: &str, etag: Option<&str>) -> Reply {
        let mut fields = format!("Authorization: Bearer {}\r\n", self.bearer);
        if let Some(etag) = etag {
            let _ = write!(fields, "If-None-Match: {etag}\r\n");
        }
        self.request("GET", path, &fields, "")
    }

    fn state(&self, etag: Option<&str>) -> Reply {
        self.authenticated("/api/state", etag)
    }
}

#[test]
fn web_fleet_distinguishes_a_complete_empty_read_from_a_source_failure() {
    let rig = cli::OwnedScratch::root("wp3", "loss");
    let sessions = rig.join("sessions");
    fs::create_dir(&sessions).unwrap_or_else(|error| panic!("empty fleet root: {error}"));
    let (_child, web) = Web::start(rig.path(), &rig.join("absent-socket"), &rig.join("no-gate"));
    assert!(
        web.state(None).json().get("fleet").is_some(),
        "missing fleet field"
    );
    let zero = Value::obj([
        ("sessions", Value::Num(0)),
        ("agents", Value::Num(0)),
        ("working", Value::Num(0)),
        ("background", Value::Num(0)),
        ("needy", Value::Num(0)),
        ("partial", Value::Bool(false)),
        ("dead", Value::Arr(vec![])),
        ("dead_total", Value::Num(0)),
    ]);
    await_evidence(WAIT, || {
        (web.state(None).json().get("fleet") == Some(&zero)).then_some(())
    })
    .unwrap_or_else(|| panic!("complete empty read did not publish a known zero"));
    fs::remove_dir(&sessions).unwrap_or_else(|error| panic!("replace the empty root: {error}"));
    write(
        &sessions,
        "regular file where the fleet expects a directory",
    );
    // The cached zero is less than two cadences old here. Seeing null before
    // it can expire proves the next completed read reported the loss.
    await_evidence(Duration::from_secs(9), || {
        (web.state(None).json().get("fleet") == Some(&Value::Null)).then_some(())
    })
    .unwrap_or_else(|| panic!("completed fleet source failure did not publish null"));
}

#[test]
fn web_fleet_matches_the_live_sidebar_and_polls_during_a_held_read() {
    let rig = fleet();
    let sidebar = app_counts(&rig);
    // Three live seats: working, background, done. Two dead seats in the
    // same session make one needy session. The unpublished running session
    // lowers coverage. The saved seats and the proved role holder add none.
    assert!(
        sidebar.starts_with("◈ 3+? ● 1+? ◉ 1+? ⚠ 1")
            || sidebar.starts_with("@ 3+? * 1+? & 1+? ! 1"),
        "app oracle: {sidebar:?}"
    );

    let gates = rig.scratch.join("read-gates");
    fs::create_dir(&gates).unwrap_or_else(|error| panic!("private read gate: {error}"));
    let hold = gates.join("@world");
    write(&hold, "");
    let (_child, web) = Web::start(&rig.scratch, &rig.sock, &gates);
    let first = web.state(None);
    assert_eq!(
        first.json().get("fleet"),
        Some(&Value::Null),
        "fleet unavailable before the held read finishes"
    );
    let tag = first
        .header("etag")
        .unwrap_or_else(|| panic!("initial ETag"));
    await_evidence(WAIT, || {
        fs::read_to_string(gates.join("trace"))
            .ok()
            .filter(|trace| trace.contains("held @world"))
    })
    .unwrap_or_else(|| panic!("the web fleet read never reached the held gate"));
    let conditional = web.state(Some(tag));
    assert!(
        conditional.head.starts_with("HTTP/1.1 304 "),
        "{}",
        conditional.head
    );
    assert_eq!(conditional.header("etag"), Some(tag));
    assert!(conditional.body.is_empty());
    fs::remove_file(hold).unwrap_or_else(|error| panic!("release private read gate: {error}"));

    let ready = await_evidence(WAIT, || {
        let reply = web.state(Some(tag));
        reply.head.starts_with("HTTP/1.1 200 ").then_some(reply)
    })
    .unwrap_or_else(|| panic!("released web fleet snapshot keeps answering 304"));
    let value = ready.json();
    let Some(Value::Obj(count)) = value.get("fleet") else {
        panic!("web fleet count against app sidebar {sidebar:?}");
    };
    assert_eq!(count.len(), 8);

    let facts = value.get("fleet").expect("fleet");
    let Some(Value::Arr(dead)) = facts.get("dead") else {
        panic!("{facts}")
    };
    assert_eq!(facts.get("dead_total"), Some(&Value::Num(2)));
    assert_eq!(dead.len(), 2);
    for seat in ["deadone", "deadtwo"] {
        assert!(
            dead.iter().any(
                |entry| entry.get_str("session") == Some(rig.session.as_str())
                    && entry.get_str("seat") == Some(seat)
            ),
            "{dead:?}"
        );
    }
    for (key, expected) in [
        ("sessions", Value::Num(2)),
        ("agents", Value::Num(3)),
        ("working", Value::Num(1)),
        ("background", Value::Num(1)),
        ("needy", Value::Num(1)),
        ("partial", Value::Bool(true)),
    ] {
        assert_eq!(
            value.get("fleet").and_then(|count| count.get(key)),
            Some(&expected),
            "{key} against app sidebar {sidebar:?}"
        );
    }
    let changed = ready.header("etag").unwrap_or_else(|| panic!("fleet ETag"));
    assert_ne!(tag, changed, "the published fleet uses a new entity tag");
    let repeated = web.state(Some(changed));
    assert!(
        repeated.head.starts_with("HTTP/1.1 304 "),
        "{}",
        repeated.head
    );
    assert_eq!(repeated.header("etag"), Some(changed));
}

#[test]
fn webneeds166_a_long_dead_list_keeps_the_true_count() {
    let rig = Rig::new("capdead", "codex", 0);
    let name = &rig.session;
    let names = (0..21)
        .map(|i| (format!("spawned.{i}"), format!("gone{i}")))
        .collect::<Vec<_>>();
    let mut roster = vec![("main", "tui")];
    let mut agents = vec![("tui", "working", rig.pane.as_str(), "")];
    for (slot, seat) in &names {
        roster.push((slot.as_str(), seat.as_str()));
        agents.push((seat.as_str(), "dead", "", ""));
    }
    record(&rig, name, 5, &roster, "");
    live(&rig, name, 5);
    publish(&rig, name, &agents);
    write(&rig.scratch.join("config"), "[workspace]\n");
    let (_child, web) = Web::start(&rig.scratch, &rig.sock, &rig.scratch.join("no-gate"));
    let facts = await_evidence(WAIT, || {
        web.state(None)
            .json()
            .get("fleet")
            .filter(|row| !matches!(row, Value::Null))
            .cloned()
    })
    .expect("published fleet");
    assert_eq!(facts.get("dead_total"), Some(&Value::Num(21)), "{facts}");
    let Some(Value::Arr(dead)) = facts.get("dead") else {
        panic!("{facts}")
    };
    assert_eq!(dead.len(), 20);
}
