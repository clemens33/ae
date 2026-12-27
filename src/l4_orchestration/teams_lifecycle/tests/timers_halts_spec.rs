//! Plan items U7 (`Timers::step` and addenda 1-2) and U8 (`Worker::release_halts`, `read_halts`, command wiring).

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::inventory::ServerId;
use crate::json::{self, Value};
use crate::meta::Selector;
use crate::teams::gateway_fixture::accept_goes_on;
use crate::teams::{
    Client, Effects, Halt, Resolution, Unreadable, Worker, load_settings, read_halts,
};
use crate::telegram::inbound::{Origin, Submit, Submitted};
use crate::telegram::routing::{RunningSession, Seat, Target, World};
use crate::time::Timestamp;

use super::super::{TMUX_SESSION, Timers, run, start_with};
use super::lifecycle_spec::{
    TmuxGuard, plant_proven_running_owner, server_tail, start_sleep_session,
};
use super::{
    BASE_TIME, FAKE_ACCOUNT, LIST_TOOL, OTHER_ACCOUNT, SEND_TOOL, ScratchDir, plant_settings_files,
    read_text,
};

struct StubWorld {
    sessions: Vec<RunningSession>,
    seat: Seat,
}

impl StubWorld {
    fn orch(root: &Path) -> Self {
        let dir = root.join("sessions").join("orch");
        let _ = fs::create_dir_all(&dir);
        Self {
            sessions: vec![RunningSession {
                name: "orch".to_owned(),
                dir: dir.clone(),
                session_id: "0199c0de-1111-4890-abcd-ef0123456789".to_owned(),
                meta_agent: true,
                main: Some("claude:lead".to_owned()),
                agents: vec!["claude:lead".to_owned()],
                pair: vec!["lead".to_owned()],
                last_active: None,
            }],
            seat: Seat::Held {
                name: "orch".to_owned(),
                dir,
            },
        }
    }
}

impl World for StubWorld {
    fn running(&self) -> Vec<RunningSession> {
        self.sessions.clone()
    }

    fn seat(&self) -> Seat {
        self.seat.clone()
    }
}

struct StubEffects;

impl Submit for StubEffects {
    fn submit(&self, target: &Target, _text: &str, origin: &Origin) -> Submitted {
        Submitted::Sent {
            id: origin.request_id(),
            seat: target.seat.clone().unwrap_or_else(|| "lead".to_owned()),
            note: None,
        }
    }
}

impl Effects for StubEffects {
    fn replayed(&self, _dir: &Path, _session_id: &str, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }

    fn claimed(&self, _dir: &Path, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }

    fn quota(&self, _now: i64) -> String {
        "quota: 10%".to_owned()
    }
}

#[derive(Clone)]
enum Reply {
    Sse(String),
    Http401,
}

fn reply_profile(account: &str) -> Reply {
    Reply::Sse(Value::obj([("id", Value::str(account))]).render())
}

fn reply_list(items: Vec<Value>) -> Reply {
    Reply::Sse(
        Value::obj([
            ("items", Value::Arr(items)),
            ("truncated", Value::Bool(false)),
            ("cursor", Value::Null),
        ])
        .render(),
    )
}

fn reply_tool_error(tool: &str, msg: &str) -> Reply {
    Reply::Sse(format!("Tool '{tool}' returned an error:\n{msg}"))
}

fn root_msg(id: &str, body: &str) -> Value {
    Value::obj([
        ("id", Value::str(id)),
        (
            "createdDateTime",
            Value::str(Timestamp::from_epoch(BASE_TIME).to_string()),
        ),
        ("replyToId", Value::Null),
        ("messageType", Value::str("message")),
        (
            "from",
            Value::obj([("user", Value::obj([("id", Value::str(FAKE_ACCOUNT))]))]),
        ),
        ("body", Value::str(body)),
    ])
}

pub(super) struct FakeGateway {
    pub(super) endpoint: String,
    seen: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeGateway {
    /// A reachable gateway for tests that exercise the lifecycle across polls.
    pub(super) fn empty_polls(polls: usize) -> Self {
        Self::new(
            vec![reply_profile(FAKE_ACCOUNT); polls],
            vec![reply_list(vec![]); polls],
            vec![],
        )
    }

    fn new(profile: Vec<Reply>, list: Vec<Reply>, send: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut profile_q = VecDeque::from(profile);
        let mut list_q = VecDeque::from(list);
        let mut send_q = VecDeque::from(send);
        let stop = Arc::new(AtomicBool::new(false));
        let seen_bg = Arc::clone(&seen);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        serve_conn(stream, &seen_bg, &mut profile_q, &mut list_q, &mut send_q);
                    }
                    Err(why) if why.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(why) if accept_goes_on(&why) => {}
                    Err(_) => break,
                }
            }
        });
        Self {
            endpoint: format!("http://127.0.0.1:{port}/mcp"),
            seen,
            stop,
            handle: Some(handle),
        }
    }

    fn count(&self) -> usize {
        self.seen.lock().expect("lock seen").len()
    }
}

impl Drop for FakeGateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn build_http_reply(id: i64, reply: Reply) -> (u16, &'static str, &'static str, Vec<u8>) {
    match reply {
        Reply::Http401 => (401, "Unauthorized", "text/plain", b"Unauthorized".to_vec()),
        Reply::Sse(text) => {
            let payload = Value::obj([
                ("jsonrpc", Value::str("2.0")),
                ("id", Value::Num(id)),
                (
                    "result",
                    Value::obj([
                        (
                            "content",
                            Value::Arr(vec![Value::obj([
                                ("type", Value::str("text")),
                                ("text", Value::str(&text)),
                            ])]),
                        ),
                        ("isError", Value::Bool(false)),
                        (
                            "structuredContent",
                            Value::obj([("result", Value::str(&text))]),
                        ),
                    ]),
                ),
            ])
            .render();
            (
                200,
                "OK",
                "text/event-stream",
                format!("event: message\ndata: {payload}\n\n").into_bytes(),
            )
        }
    }
}

fn serve_conn(
    mut stream: TcpStream,
    seen: &Mutex<Vec<String>>,
    profile: &mut VecDeque<Reply>,
    list: &mut VecDeque<Reply>,
    send: &mut VecDeque<Reply>,
) {
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut headers = BTreeMap::new();
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut buf = vec![0_u8; len];
    if reader.read_exact(&mut buf).is_err() {
        return;
    }
    let req = json::parse(&String::from_utf8_lossy(&buf)).ok();
    let tool = req
        .as_ref()
        .and_then(|v| v.get("params")?.get("arguments")?.get_str("tool"))
        .unwrap_or("")
        .to_owned();
    let id = req
        .as_ref()
        .and_then(|v| v.get("id"))
        .and_then(|v| match v {
            Value::Num(n) => Some(*n),
            _ => None,
        })
        .unwrap_or(1);
    seen.lock().expect("lock seen").push(tool.clone());
    let queue = if tool == LIST_TOOL {
        list
    } else if tool == SEND_TOOL {
        send
    } else {
        profile
    };
    let reply = queue
        .pop_front()
        .unwrap_or_else(|| Reply::Sse("{}".to_owned()));
    let (status, reason, ct, body) = build_http_reply(id, reply);
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ct}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

fn open_worker(
    tag: &str,
    endpoint: &str,
) -> (
    ScratchDir,
    crate::telegram::bridge::Paths,
    PathBuf,
    Worker,
    StubWorld,
) {
    let scratch = ScratchDir::new(tag);
    let paths = plant_settings_files(&scratch.root, endpoint, true);
    let state = paths.ae_home.join("teams");
    fs::create_dir_all(&state).expect("create teams state");
    let settings = load_settings(&paths.config, &paths.home)
        .expect("load settings")
        .expect("teams present");
    let worker = Worker::open(Client::new(settings), &state, BASE_TIME).expect("open worker");
    let world = StubWorld::orch(&scratch.root);
    (scratch, paths, state, worker, world)
}

fn reopen_halts(state: &Path, scratch: &ScratchDir, now: i64) -> Worker {
    let settings = load_settings(&scratch.root.join("ae/config"), &scratch.root.join("h"))
        .expect("reload")
        .expect("teams");
    Worker::open(Client::new(settings), state, now).expect("reopen worker")
}

/// Plan item U7 and addenda 1-2: `Timers::step` drives independent schedules and clamps backwards clocks.
#[test]
fn u7_timers_step_independent_due_times_and_backwards_clock() {
    let gw = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![]),
            reply_tool_error(LIST_TOOL, "rate_limited Retry after 180 seconds."),
        ],
        vec![],
    );
    let (_scratch, _paths, _state, mut worker, world) = open_worker("u7", &gw.endpoint);
    let mut timers = Timers::new(BASE_TIME, Duration::from_mins(1));
    let mut out_times = Vec::new();
    let mut next_outs = VecDeque::from([
        Some(Duration::from_secs(15)),
        None,
        Some(Duration::from_hours(1)),
    ]);

    let w1 = timers.step(
        &mut worker,
        BASE_TIME,
        &world,
        &StubEffects,
        &mut |_, now| {
            assert_eq!(gw.count(), 2, "cycle runs before outbound when both due");
            out_times.push(now);
            next_outs.pop_front().flatten()
        },
    );
    assert_eq!(w1, BASE_TIME + 15);

    let w2 = timers.step(
        &mut worker,
        BASE_TIME + 15,
        &world,
        &StubEffects,
        &mut |_, now| {
            out_times.push(now);
            next_outs.pop_front().flatten()
        },
    );
    assert_eq!(gw.count(), 2, "inbound stays at T+60");
    assert_eq!(w2, BASE_TIME + 60);

    let w3 = timers.step(
        &mut worker,
        BASE_TIME + 60,
        &world,
        &StubEffects,
        &mut |_, now| {
            out_times.push(now);
            next_outs.pop_front().flatten()
        },
    );
    assert_eq!(gw.count(), 3, "inbound ran at T+60");
    assert_eq!(worker.status().not_before, Some(BASE_TIME + 240));
    assert_eq!(timers.inbound_due, BASE_TIME + 240);
    assert_eq!(w3, BASE_TIME + 75, "rate retry only delays inbound");

    let w4 = timers.step(
        &mut worker,
        BASE_TIME + 75,
        &world,
        &StubEffects,
        &mut |_, now| {
            out_times.push(now);
            next_outs.pop_front().flatten()
        },
    );
    assert_eq!(timers.outbound_due, BASE_TIME + 135);
    assert_eq!(w4, BASE_TIME + 135);
    assert_eq!(out_times, vec![BASE_TIME, BASE_TIME + 15, BASE_TIME + 75]);

    let back = BASE_TIME + 75 - 3600;
    let w5 = timers.step(&mut worker, back, &world, &StubEffects, &mut |_, _| {
        panic!("backwards clock must not run undue outbound");
    });
    assert_eq!(gw.count(), 3, "backwards clock must not run undue inbound");
    assert!(w5 <= back + 60, "backwards clock wake {w5} > {}", back + 60);
}

/// Plan item U8: `release_halts` clears `Send`, `Target` and `Account` without gateway calls.
#[test]
fn u8_release_halts_clears_send_target_account_without_gateway_calls() {
    let gw1 = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![root_msg("m1", "/list")]),
            reply_tool_error(LIST_TOOL, "not_found channel missing"),
        ],
        vec![Reply::Sse("approval needed".to_owned())],
    );
    let (s1, _p1, st1, mut w1, world1) = open_worker("u8a", &gw1.endpoint);
    assert_eq!(w1.release_halts(), Ok(vec![]));
    let _ = w1.cycle(BASE_TIME + 5, &world1, &StubEffects);
    let n1 = w1.status().unresolved[0].clone();
    w1.resolve(&n1, Resolution::NotSent).expect("resolve");
    let _ = w1.cycle(BASE_TIME + 65, &world1, &StubEffects);
    assert_eq!(read_halts(&st1), Ok(vec![Halt::Send, Halt::Target]));
    assert_eq!(w1.status().halts, vec![Halt::Send, Halt::Target]);
    let reqs = gw1.count();
    let alerts_before = read_text(&st1.join("alerts"));
    assert_eq!(w1.release_halts(), Ok(vec![Halt::Send, Halt::Target]));
    assert_eq!(gw1.count(), reqs, "zero requests during release_halts");
    assert!(read_text(&st1.join("alerts")).len() > alerts_before.len());
    assert_eq!(read_halts(&st1), Ok(vec![]));
    drop(w1);
    assert!(
        reopen_halts(&st1, &s1, BASE_TIME + 70)
            .status()
            .halts
            .is_empty()
    );

    let gw2 = FakeGateway::new(vec![reply_profile(OTHER_ACCOUNT)], vec![], vec![]);
    let (s2, _p2, st2, mut w2, world2) = open_worker("u8b", &gw2.endpoint);
    let _ = w2.cycle(BASE_TIME + 5, &world2, &StubEffects);
    assert_eq!(read_halts(&st2), Ok(vec![Halt::Account]));
    let reqs2 = gw2.count();
    assert_eq!(w2.release_halts(), Ok(vec![Halt::Account]));
    assert_eq!(gw2.count(), reqs2);
    drop(w2);
    assert!(
        reopen_halts(&st2, &s2, BASE_TIME + 10)
            .status()
            .halts
            .is_empty()
    );
}

/// Plan item U8: `release_halts` leaves `Auth` and rate `not_before` intact across reopen and next cycle.
#[test]
fn u8_release_halts_preserves_auth_and_rate_not_before_across_reopen() {
    let gw_auth = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![root_msg("m2", "/list")]), Reply::Http401],
        vec![Reply::Sse("approval needed".to_owned())],
    );
    let (dir_auth, _p_auth, state_auth, mut worker_auth, world_auth) =
        open_worker("u8c", &gw_auth.endpoint);
    let _ = worker_auth.cycle(BASE_TIME + 5, &world_auth, &StubEffects);
    let nonce_auth = worker_auth.status().unresolved[0].clone();
    worker_auth
        .resolve(&nonce_auth, Resolution::NotSent)
        .expect("resolve");
    let _ = worker_auth.cycle(BASE_TIME + 65, &world_auth, &StubEffects);
    assert_eq!(read_halts(&state_auth), Ok(vec![Halt::Auth, Halt::Send]));
    let reqs = gw_auth.count();
    assert_eq!(worker_auth.release_halts(), Ok(vec![Halt::Send]));
    assert_eq!(gw_auth.count(), reqs);
    assert_eq!(read_halts(&state_auth), Ok(vec![Halt::Auth]));
    drop(worker_auth);
    let mut reopened_auth = reopen_halts(&state_auth, &dir_auth, BASE_TIME + 70);
    assert_eq!(reopened_auth.status().halts, vec![Halt::Auth]);
    let _ = reopened_auth.cycle(BASE_TIME + 300, &world_auth, &StubEffects);
    assert_eq!(gw_auth.count(), reqs, "Auth still blocks calls");

    let gw_rate = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![root_msg("m3", "/list")]),
            reply_tool_error(LIST_TOOL, "rate_limited Retry after 7200 seconds."),
        ],
        vec![Reply::Sse("approval needed".to_owned())],
    );
    let (dir_rate, _p_rate, state_rate, mut worker_rate, world_rate) =
        open_worker("u8d", &gw_rate.endpoint);
    let _ = worker_rate.cycle(BASE_TIME + 5, &world_rate, &StubEffects);
    let nonce_rate = worker_rate.status().unresolved[0].clone();
    worker_rate
        .resolve(&nonce_rate, Resolution::NotSent)
        .expect("resolve");
    let _ = worker_rate.cycle(BASE_TIME + 65, &world_rate, &StubEffects);
    let nb = worker_rate.status().not_before.expect("rate not_before");
    assert_eq!(read_halts(&state_rate), Ok(vec![Halt::Send]));
    let reqs_r = gw_rate.count();
    assert_eq!(worker_rate.release_halts(), Ok(vec![Halt::Send]));
    assert_eq!(gw_rate.count(), reqs_r);
    drop(worker_rate);
    let mut reopened_rate = reopen_halts(&state_rate, &dir_rate, BASE_TIME + 70);
    assert_eq!(reopened_rate.status().not_before, Some(nb));
    let _ = reopened_rate.cycle(BASE_TIME + 3600, &world_rate, &StubEffects);
    assert_eq!(gw_rate.count(), reqs_r, "rate hold still blocks calls");
}

fn plant_send_and_target_halts(
    tag: &str,
    endpoint: &str,
) -> (ScratchDir, crate::telegram::bridge::Paths, PathBuf) {
    let (scratch, paths, state, mut worker, world) = open_worker(tag, endpoint);
    let _ = worker.cycle(BASE_TIME + 5, &world, &StubEffects);
    let nonce = worker.status().unresolved[0].clone();
    worker
        .resolve(&nonce, Resolution::NotSent)
        .expect("resolve");
    let _ = worker.cycle(BASE_TIME + 65, &world, &StubEffects);
    drop(worker);
    (scratch, paths, state)
}

fn run_cmd(paths: &crate::telegram::bridge::Paths, sock: &Path, verb: &str) -> (u8, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &paths.ae_home,
        &server_tail(verb, paths, sock),
        &mut out,
        &mut err,
    )
    .expect("run teams command");
    (code, String::from_utf8_lossy(&out).into_owned())
}

/// Plan item U8 (lead Q1 command wiring): held start and status report/preserve halts; fresh start releases them.
#[test]
fn u8_command_wiring_status_and_held_start_preserve_halts_and_fresh_start_releases() {
    let gw = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![
            reply_list(vec![root_msg("m4", "/list")]),
            reply_tool_error(LIST_TOOL, "not_found channel missing"),
        ],
        vec![Reply::Sse("approval needed".to_owned())],
    );
    let (scratch, paths, state) = plant_send_and_target_halts("u8cmd1", &gw.endpoint);
    // This fixture represents a running bridge after an explicit T5b start.
    fs::write(
        state.join("source"),
        format!("v1\t{}\t{}\n", paths.config.display(), paths.home.display()),
    )
    .expect("record the matching bridge source");

    let sock = scratch.root.join("s");
    let server = ServerId::Selected(Selector::Socket(sock.clone()));
    let _guard = TmuxGuard(server.clone());
    start_sleep_session(&server, &scratch.root, TMUX_SESSION);
    let held = plant_proven_running_owner(&state, &server);

    let (status_code, status_text) = run_cmd(&paths, &sock, "status");
    assert_eq!(status_code, 0);
    let status_halts_row = status_text
        .lines()
        .find(|line| line.contains("halts:"))
        .expect("status halts row");
    assert!(
        status_halts_row.contains("Send")
            && status_halts_row.contains("Target")
            && !status_halts_row.contains("Account")
            && !status_halts_row.contains("Auth"),
        "status halts row: {status_halts_row}"
    );
    assert!(
        status_text
            .contains("ae teams stop, then ae teams start releases Send, Target and Account halts")
    );
    assert_eq!(read_halts(&state), Ok(vec![Halt::Send, Halt::Target]));

    let (held_code, held_text) = run_cmd(&paths, &sock, "start");
    assert_eq!(held_code, 0);
    assert!(held_text.contains("ae teams: already running (pid "));
    let held_halts_row = held_text
        .lines()
        .find(|line| {
            !line.contains("releases Send, Target and Account halts") && line.contains("Send")
        })
        .expect("held start halts row");
    assert!(
        held_halts_row.contains("Target")
            && !held_halts_row.contains("Account")
            && !held_halts_row.contains("Auth"),
        "held start halts row: {held_halts_row}"
    );
    assert!(
        held_text
            .contains("ae teams stop, then ae teams start releases Send, Target and Account halts")
    );
    assert_eq!(read_halts(&state), Ok(vec![Halt::Send, Halt::Target]));

    drop(held);
    assert_eq!(run_cmd(&paths, &sock, "stop").0, 0);

    let reqs_fresh = gw.count();
    let (mut fresh_out, mut fresh_err) = (Vec::new(), Vec::new());
    let fresh_code = start_with(
        &paths,
        &server,
        Path::new("/bin/sh"),
        Duration::from_millis(100),
        &mut fresh_out,
        &mut fresh_err,
    )
    .expect("fresh start");
    assert_ne!(fresh_code, 0);
    assert!(String::from_utf8_lossy(&fresh_err).contains("start not acknowledged"));
    assert_eq!(gw.count(), reqs_fresh, "no gateway calls during release");
    let fresh_text = String::from_utf8_lossy(&fresh_out);
    assert!(
        fresh_text.contains("ae teams: released halts:"),
        "{fresh_text}"
    );
    assert!(fresh_text.contains("Send") && fresh_text.contains("Target"));
    assert_eq!(read_halts(&state), Ok(vec![]));
}

/// Plan item U8 (lead Q1 command wiring): fresh start releases `Account` halt and preserves `Auth`.
#[test]
fn u8_command_wiring_fresh_start_releases_account_and_keeps_auth() {
    let gw_acc = FakeGateway::new(vec![reply_profile(OTHER_ACCOUNT)], vec![], vec![]);
    let (dir_acc, paths_acc, state_acc, mut worker_acc, world_acc) =
        open_worker("u8cmd2", &gw_acc.endpoint);
    let _ = worker_acc.cycle(BASE_TIME + 5, &world_acc, &StubEffects);
    drop(worker_acc);
    let srv_acc = ServerId::Selected(Selector::Socket(dir_acc.root.join("s")));
    let _guard_acc = TmuxGuard(srv_acc.clone());
    let reqs_acc = gw_acc.count();
    let (mut acc_out, mut acc_err) = (Vec::new(), Vec::new());
    let acc_code = start_with(
        &paths_acc,
        &srv_acc,
        Path::new("/bin/sh"),
        Duration::from_millis(100),
        &mut acc_out,
        &mut acc_err,
    )
    .expect("fresh start account");
    assert_ne!(acc_code, 0);
    assert!(String::from_utf8_lossy(&acc_err).contains("start not acknowledged"));
    assert_eq!(gw_acc.count(), reqs_acc, "no gateway calls during release");
    let acc_text = String::from_utf8_lossy(&acc_out);
    assert!(acc_text.contains("ae teams: released halts:"));
    assert!(acc_text.contains("Account"));
    assert_eq!(read_halts(&state_acc), Ok(vec![]));

    let gw_auth = FakeGateway::new(
        vec![reply_profile(FAKE_ACCOUNT)],
        vec![reply_list(vec![root_msg("m5", "/list")]), Reply::Http401],
        vec![Reply::Sse("approval needed".to_owned())],
    );
    let (dir_auth, paths_auth, state_auth, mut worker_auth, world_auth) =
        open_worker("u8cmd3", &gw_auth.endpoint);
    let _ = worker_auth.cycle(BASE_TIME + 5, &world_auth, &StubEffects);
    let nonce_auth = worker_auth.status().unresolved[0].clone();
    worker_auth
        .resolve(&nonce_auth, Resolution::NotSent)
        .expect("resolve");
    let _ = worker_auth.cycle(BASE_TIME + 65, &world_auth, &StubEffects);
    drop(worker_auth);
    let srv_auth = ServerId::Selected(Selector::Socket(dir_auth.root.join("s")));
    let _guard_auth = TmuxGuard(srv_auth.clone());
    let reqs_auth = gw_auth.count();
    let (mut auth_out, mut auth_err) = (Vec::new(), Vec::new());
    let auth_code = start_with(
        &paths_auth,
        &srv_auth,
        Path::new("/bin/sh"),
        Duration::from_millis(100),
        &mut auth_out,
        &mut auth_err,
    )
    .expect("fresh start auth+send");
    assert_ne!(auth_code, 0);
    assert!(String::from_utf8_lossy(&auth_err).contains("start not acknowledged"));
    assert_eq!(
        gw_auth.count(),
        reqs_auth,
        "no gateway calls during release"
    );
    assert_eq!(read_halts(&state_auth), Ok(vec![Halt::Auth]));
}
