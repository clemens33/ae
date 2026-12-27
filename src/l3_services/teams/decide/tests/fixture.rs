//! Shared loopback gateway (with body-keyed send rules), scratch fixtures,
//! canonical session meta, and real `deskstore::set` / retention helpers for
//! the T4 DECIDE unit acceptance tests.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::desk::{self, Desk, parse_input};
use crate::deskstore;
use crate::json::{self, Value};
use crate::store;
use crate::teams::gateway_fixture::accept_goes_on;
use crate::teams::{Client, OutboundNotice, OutboundPass, Pumps, Settings, Worker, load_settings};
use crate::telegram::routing::{RunningSession, Seat, World};
use crate::time::Timestamp;

pub(super) const FAKE_KEY: &str =
    "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef";
pub(super) const FAKE_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000001";
pub(super) const FAKE_TEAM: &str = "team-synthetic-alpha-001";
pub(super) const FAKE_CHANNEL: &str = "19:synthetic-channel-001@thread.example";
pub(super) const CALL_TOOL: &str = "example__call_tool";
pub(super) const PROFILE_TOOL: &str = "example__profile__me";
pub(super) const LIST_TOOL: &str = "example__channel__list";
pub(super) const SEND_TOOL: &str = "example__channel__post";
pub(super) const SELF_MARKER: &str = "[example-bridge-marker]";
pub(super) const BASE_TIME: i64 = 1_797_768_000;
pub(super) const ORCH_SID_A: &str = "0199c0de-1111-4890-abcd-ef0123456789";
pub(super) const ORCH_SID_B: &str = "0199c0de-5555-4890-abcd-ef0123456789";

static SCRATCH_SEQ: AtomicUsize = AtomicUsize::new(0);

pub(super) fn iso_time(epoch: i64) -> String {
    Timestamp::from_epoch(epoch).to_string()
}

pub(super) fn extract_nonce(sent_body: &str) -> Option<String> {
    let rest = sent_body.strip_prefix("[ae ")?;
    let (nonce, _) = rest.split_once("] ")?;
    Some(nonce.to_owned())
}

pub(super) fn strip_nonce(sent_body: &str) -> Option<&str> {
    let rest = sent_body.strip_prefix("[ae ")?;
    let (_, body) = rest.split_once("] ")?;
    Some(body)
}

pub(super) struct DrainSummary {
    pub(super) decided: usize,
    pub(super) notices: Vec<OutboundNotice>,
}

pub(super) fn drain_passes(
    pumps: &mut Pumps,
    worker: &mut Worker,
    now: i64,
    world: &dyn World,
    config: &Path,
    max_passes: usize,
) -> DrainSummary {
    let mut total = DrainSummary {
        decided: 0,
        notices: Vec::new(),
    };
    for step in 0..max_passes {
        let pass: OutboundPass = pumps.pass(
            worker,
            now + i64::try_from(step).unwrap_or(0),
            world,
            config,
        );
        total.decided += pass.decided;
        total.notices.extend(pass.notices);
        if pass.decided == 0 && pass.delivered == 0 {
            break;
        }
    }
    total
}

pub(super) struct Scratch {
    pub(super) root: PathBuf,
    pub(super) home: PathBuf,
    pub(super) state: PathBuf,
}

impl Scratch {
    pub(super) fn new(tag: &str) -> Self {
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ae-teamst4-decide-{}-{seq}-{tag}",
            std::process::id()
        ));
        let home = root.join("home");
        let state = root.join("teams");
        fs::create_dir_all(&home).expect("create scratch home");
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod home");
        let key_path = home.join("gateway.key");
        fs::write(&key_path, format!("{FAKE_KEY}\n")).expect("write key");
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600)).expect("chmod key");
        let target_path = home.join("teams-target.env");
        fs::write(
            &target_path,
            format!("TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"),
        )
        .expect("write target");
        fs::set_permissions(&target_path, fs::Permissions::from_mode(0o600)).expect("chmod target");
        Self { root, home, state }
    }

    pub(super) fn config_path(&self) -> PathBuf {
        self.root.join("config")
    }

    pub(super) fn settings(&self, endpoint: &str) -> Settings {
        let mut text = String::new();
        let _ = writeln!(text, "[teams]");
        let _ = writeln!(text, "enabled = true");
        let _ = writeln!(text, "endpoint = {endpoint}");
        let _ = writeln!(text, "key_file = ~/gateway.key");
        let _ = writeln!(text, "target_file = ~/teams-target.env");
        let _ = writeln!(text, "account_id = {FAKE_ACCOUNT}");
        let _ = writeln!(text, "allowed_user_ids = {FAKE_ACCOUNT}");
        let _ = writeln!(text, "call_tool = {CALL_TOOL}");
        let _ = writeln!(text, "tool_arg = tool");
        let _ = writeln!(text, "args_arg = args");
        let _ = writeln!(text, "query_arg = query_note");
        let _ = writeln!(text, "context_arg = call_note");
        let _ = writeln!(text, "profile_tool = {PROFILE_TOOL}");
        let _ = writeln!(text, "list_tool = {LIST_TOOL}");
        let _ = writeln!(text, "send_tool = {SEND_TOOL}");
        let _ = writeln!(text, "self_marker = {SELF_MARKER}");
        let _ = writeln!(text, "poll_secs = 60");
        let _ = writeln!(text, "scope = orchestrator");
        let cfg = self.config_path();
        fs::write(&cfg, text).expect("write config");
        load_settings(&cfg, &self.home)
            .expect("valid settings")
            .expect("teams present")
    }

    pub(super) fn client(settings: &Settings) -> Client {
        Client::new(settings.clone())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// ─── real deskstore & retention helpers ──────────────────────────────────

pub(super) fn set_board(dir: &Path, epoch: i64, input: &str) {
    let items = parse_input(input.as_bytes()).expect("valid board input");
    deskstore::set(dir, items, Timestamp::from_epoch(epoch), "lead").expect("deskstore::set");
}

pub(super) fn clear_board(dir: &Path, epoch: i64) {
    deskstore::set(dir, Vec::new(), Timestamp::from_epoch(epoch), "lead")
        .expect("deskstore::set empty");
}

pub(super) fn write_unaudited_board_record(dir: &Path, updated: i64, input: &str) {
    let items = parse_input(input.as_bytes()).expect("valid board input");
    let record = Desk {
        updated: Timestamp::from_epoch(updated),
        items,
    };
    fs::write(dir.join(desk::RECORD_FILE), desk::encode(&record)).expect("write desk-record");
}

pub(super) fn retain_strict(dir: &Path, keep: usize) -> bool {
    store::open(dir).retain_events_holding(keep, |_| false, |dropped, _| vec![false; dropped.len()])
}

// ─── fake World with canonical session meta ──────────────────────────────

#[derive(Clone)]
pub(super) struct FakeWorld {
    pub(super) sessions: Vec<RunningSession>,
    pub(super) seat: Seat,
}

impl FakeWorld {
    pub(super) fn orch(root: &Path, name: &str, sid: &str) -> Self {
        let dir = root.join("sessions").join(name);
        fs::create_dir_all(&dir).expect("create orch dir");
        fs::write(
            dir.join("meta"),
            format!(
                "schema=2\nsession={name}\nsession_id={sid}\nlayout=lead-pair\n\
                 seat.main=lead\nseat.worker.0=colead\nlaunch_id.main=fixture-launch\n\
                 meta_agent=true\n"
            ),
        )
        .expect("write canonical orch meta");
        let session = RunningSession {
            name: name.to_owned(),
            dir: dir.clone(),
            session_id: sid.to_owned(),
            meta_agent: true,
            main: Some("lead".to_owned()),
            agents: vec!["lead".to_owned(), "colead".to_owned()],
            pair: vec!["lead".to_owned(), "colead".to_owned()],
            last_active: Some(BASE_TIME),
        };
        Self {
            sessions: vec![session],
            seat: Seat::Held {
                name: name.to_owned(),
                dir,
            },
        }
    }

    pub(super) fn orch_dir(&self) -> &Path {
        &self.sessions[0].dir
    }
}

impl World for FakeWorld {
    fn running(&self) -> Vec<RunningSession> {
        self.sessions.clone()
    }

    fn seat(&self) -> Seat {
        self.seat.clone()
    }
}

// ─── loopback fake gateway ───────────────────────────────────────────────

pub(super) enum ScriptedReply {
    SseResult { text: String },
    DropAfterRead,
}

pub(super) fn reply_profile(account_id: &str) -> ScriptedReply {
    let inner = Value::obj([
        ("id", Value::str(account_id)),
        ("displayName", Value::str("Synthetic User")),
        ("mail", Value::str("user@example.test")),
    ])
    .render();
    ScriptedReply::SseResult { text: inner }
}

pub(super) fn reply_send(created_id: &str) -> ScriptedReply {
    let inner = Value::obj([
        ("id", Value::str(created_id)),
        ("createdDateTime", Value::str(iso_time(BASE_TIME))),
    ])
    .render();
    ScriptedReply::SseResult { text: inner }
}

struct Queues {
    profile: VecDeque<ScriptedReply>,
    send: VecDeque<ScriptedReply>,
    send_rules: Vec<(String, VecDeque<ScriptedReply>)>,
}

pub(super) struct FakeGateway {
    pub(super) endpoint: String,
    posted: Arc<Mutex<Vec<String>>>,
    queues: Arc<Mutex<Queues>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeGateway {
    pub(super) fn new(profile: Vec<ScriptedReply>, send: Vec<ScriptedReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback gateway");
        let port = listener.local_addr().expect("gateway addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
        let posted = Arc::new(Mutex::new(Vec::new()));
        let queues = Arc::new(Mutex::new(Queues {
            profile: VecDeque::from(profile),
            send: VecDeque::from(send),
            send_rules: Vec::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let posted_bg = Arc::clone(&posted);
        let queues_bg = Arc::clone(&queues);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        serve_one(stream, &posted_bg, &queues_bg);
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
            posted,
            queues,
            stop,
            handle: Some(handle),
        }
    }

    pub(super) fn push_send_for(&self, needle: &str, replies: Vec<ScriptedReply>) {
        self.queues
            .lock()
            .expect("lock")
            .send_rules
            .push((needle.to_owned(), VecDeque::from(replies)));
    }

    pub(super) fn sent_bodies(&self) -> Vec<String> {
        self.posted.lock().expect("lock posted").clone()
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

fn read_body(stream: &TcpStream) -> Option<String> {
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let mut len = 0_usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            len = val.trim().parse().unwrap_or(0);
        }
    }
    let mut buf = vec![0_u8; len];
    reader.read_exact(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn serve_one(mut stream: TcpStream, sent: &Arc<Mutex<Vec<String>>>, queues: &Arc<Mutex<Queues>>) {
    let Some(body) = read_body(&stream) else {
        return;
    };
    let parsed = json::parse(&body).ok();
    let req_id = match parsed.as_ref().and_then(|val| val.get("id")) {
        Some(Value::Num(num)) => *num,
        _ => 1,
    };
    let args = parsed
        .as_ref()
        .and_then(|val| val.get("params"))
        .and_then(|val| val.get("arguments"));
    let tool = args.and_then(|val| val.get_str("tool"));
    let content = if tool == Some(SEND_TOOL) {
        args.and_then(|val| val.get("args"))
            .and_then(|val| val.get_str("content"))
            .map(ToOwned::to_owned)
    } else {
        None
    };
    if let Some(text) = &content {
        sent.lock().expect("lock sent").push(text.clone());
    }
    let chosen = {
        let mut locked = queues.lock().expect("lock queues");
        match tool {
            Some(PROFILE_TOOL) => locked.profile.pop_front(),
            Some(SEND_TOOL) => {
                let matched = content.as_deref().and_then(|msg| {
                    locked
                        .send_rules
                        .iter_mut()
                        .find(|(needle, q)| msg.contains(needle.as_str()) && !q.is_empty())
                        .and_then(|(_, q)| q.pop_front())
                });
                matched.or_else(|| locked.send.pop_front())
            }
            _ => None,
        }
    };
    if let Some(ScriptedReply::SseResult { text: payload }) = chosen {
        let envelope = Value::obj([
            ("jsonrpc", Value::str("2.0")),
            ("id", Value::Num(req_id)),
            (
                "result",
                Value::obj([(
                    "content",
                    Value::Arr(vec![Value::obj([
                        ("type", Value::str("text")),
                        ("text", Value::str(payload)),
                    ])]),
                )]),
            ),
        ])
        .render();
        let sse = format!("event: message\ndata: {envelope}\n\n");
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            sse.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(sse.as_bytes());
        let _ = stream.flush();
    }
}
