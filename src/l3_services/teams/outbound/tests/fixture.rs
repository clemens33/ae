//! Shared loopback gateway, scratch fixtures, canonical session meta, synthetic
//! events, and real-sensor effects for the T4 outbound unit acceptance tests.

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

use crate::deliver;
use crate::desk::parse_input;
use crate::deskstore;
use crate::json::{self, Value};
use crate::reply;
use crate::store;
use crate::teams::gateway_fixture::accept_goes_on;
use crate::teams::{
    Client, Effects, OutboundNotice, OutboundPass, Pumps, Settings, Unreadable, Worker,
    journal_claimed, journal_replayed, load_settings,
};
use crate::telegram::inbound::{Origin, Refusal, Submit, Submitted};
use crate::telegram::routing::{RunningSession, Seat, Target, World};
use crate::time::Timestamp;
use crate::tracked::{CONSOLE_SINK, EventFields, chat_line_for, event_line};

pub(super) const FAKE_KEY: &str =
    "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef";
pub(super) const FAKE_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000001";
pub(super) const FAKE_TEAM: &str = "team-synthetic-alpha-001";
pub(super) const FAKE_CHANNEL: &str = "19:synthetic-channel-001@thread.example";
pub(super) const OTHER_CHANNEL: &str = "19:synthetic-channel-002@thread.example";
pub(super) const CALL_TOOL: &str = "example__call_tool";
pub(super) const PROFILE_TOOL: &str = "example__profile__me";
pub(super) const LIST_TOOL: &str = "example__channel__list";
pub(super) const SEND_TOOL: &str = "example__channel__post";
pub(super) const SELF_MARKER: &str = "[example-bridge-marker]";
pub(super) const BASE_TIME: i64 = 1_797_768_000;
pub(super) const ORCH_SID: &str = "0199c0de-1111-4890-abcd-ef0123456789";
pub(super) const ALPHA_SID: &str = "0199c0de-2222-4890-abcd-ef0123456789";
pub(super) const BETA_SID: &str = "0199c0de-3333-4890-abcd-ef0123456789";
pub(super) const REUSED_SID: &str = "0199c0de-4444-4890-abcd-ef0123456789";
pub(super) const TRUNC_MARKER: &str = "…(truncated)";

static SCRATCH_SEQ: AtomicUsize = AtomicUsize::new(0);

pub(super) fn iso_time(epoch: i64) -> String {
    Timestamp::from_epoch(epoch).to_string()
}

pub(super) fn fnv64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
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
    pub(super) delivered: usize,
    pub(super) decided: usize,
    pub(super) skipped: usize,
    pub(super) stale: usize,
    pub(super) last_owed: usize,
    pub(super) notices: Vec<OutboundNotice>,
}

/// Run bounded `Pumps::pass` iterations until no work is owed or no progress
/// is made, without asserting a single-pass multi-row cardinality.
pub(super) fn drain_passes(
    pumps: &mut Pumps,
    worker: &mut Worker,
    now: i64,
    world: &dyn World,
    config: &Path,
    max_passes: usize,
) -> DrainSummary {
    let mut total = DrainSummary {
        delivered: 0,
        decided: 0,
        skipped: 0,
        stale: 0,
        last_owed: 0,
        notices: Vec::new(),
    };
    for step in 0..max_passes {
        let pass: OutboundPass = pumps.pass(
            worker,
            now + i64::try_from(step).unwrap_or(0),
            world,
            config,
        );
        total.delivered += pass.delivered;
        total.decided += pass.decided;
        total.skipped += pass.skipped;
        total.stale += pass.stale;
        total.last_owed = pass.owed;
        total.notices.extend(pass.notices);
        if pass.owed == 0 && pass.delivered == 0 && pass.decided == 0 {
            break;
        }
        if step > 0 && pass.delivered == 0 && pass.decided == 0 {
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
        let root =
            std::env::temp_dir().join(format!("ae-teamst4-{}-{seq}-{tag}", std::process::id()));
        let home = root.join("home");
        let state = root.join("teams");
        fs::create_dir_all(&home).expect("create scratch home");
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod scratch home");
        let scratch = Self { root, home, state };
        scratch.write_key(&format!("{FAKE_KEY}\n"));
        scratch.write_target(FAKE_TEAM, FAKE_CHANNEL);
        scratch
    }

    pub(super) fn config_path(&self) -> PathBuf {
        self.root.join("config")
    }

    pub(super) fn write_key(&self, content: &str) {
        let path = self.home.join("gateway.key");
        let _ = fs::remove_file(&path);
        fs::write(&path, content).expect("write key");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("chmod key");
    }

    pub(super) fn write_target(&self, team: &str, channel: &str) {
        let path = self.home.join("teams-target.env");
        let _ = fs::remove_file(&path);
        fs::write(
            &path,
            format!("TEAMS_TEAM_ID={team}\nTEAMS_CHANNEL_ID={channel}\n"),
        )
        .expect("write target");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("chmod target");
    }

    pub(super) fn load_settings_full(
        &self,
        endpoint: &str,
        allowed: &[&str],
        scope: &str,
        also: &[&str],
        poll_secs: u64,
    ) -> Settings {
        let mut text = String::new();
        let _ = writeln!(text, "[teams]");
        let _ = writeln!(text, "enabled = true");
        let _ = writeln!(text, "endpoint = {endpoint}");
        let _ = writeln!(text, "key_file = ~/gateway.key");
        let _ = writeln!(text, "target_file = ~/teams-target.env");
        let _ = writeln!(text, "account_id = {FAKE_ACCOUNT}");
        let _ = writeln!(text, "call_tool = {CALL_TOOL}");
        let _ = writeln!(text, "tool_arg = tool");
        let _ = writeln!(text, "args_arg = args");
        let _ = writeln!(text, "query_arg = query_note");
        let _ = writeln!(text, "context_arg = call_note");
        let _ = writeln!(text, "profile_tool = {PROFILE_TOOL}");
        let _ = writeln!(text, "send_tool = {SEND_TOOL}");
        if !allowed.is_empty() {
            let _ = writeln!(text, "allowed_user_ids = {}", allowed.join(","));
            let _ = writeln!(text, "list_tool = {LIST_TOOL}");
            let _ = writeln!(text, "self_marker = {SELF_MARKER}");
        }
        let _ = writeln!(text, "poll_secs = {poll_secs}");
        let _ = writeln!(text, "scope = {scope}");
        if !also.is_empty() {
            let _ = writeln!(text, "also = {}", also.join(","));
        }
        let cfg = self.config_path();
        fs::write(&cfg, text).expect("write config");
        load_settings(&cfg, &self.home)
            .expect("valid settings")
            .expect("teams present")
    }

    pub(super) fn settings_all(&self, endpoint: &str) -> Settings {
        self.load_settings_full(endpoint, &[FAKE_ACCOUNT], "all", &[], 60)
    }

    pub(super) fn settings_outbound_all(&self, endpoint: &str) -> Settings {
        self.load_settings_full(endpoint, &[], "all", &[], 60)
    }

    pub(super) fn settings_orch(&self, endpoint: &str, also: &[&str]) -> Settings {
        self.load_settings_full(endpoint, &[FAKE_ACCOUNT], "orchestrator", also, 60)
    }

    pub(super) fn client(settings: &Settings) -> Client {
        Client::new(settings.clone())
    }

    pub(super) fn target_dir(&self, settings: &Settings) -> PathBuf {
        self.state.join("targets").join(settings.binding_digest())
    }

    pub(super) fn collect_text_tree(dir: &Path) -> String {
        fn walk(dir: &Path, out: &mut String) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            paths.sort();
            for path in paths {
                if path.is_dir() {
                    walk(&path, out);
                } else if let Ok(text) = fs::read_to_string(&path) {
                    out.push_str(&text);
                    out.push('\n');
                }
            }
        }
        let mut combined = String::new();
        walk(dir, &mut combined);
        combined
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fn restore_writable(dir: &Path) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
                    restore_writable(&path);
                } else {
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
                }
            }
        }
        restore_writable(&self.root);
        let _ = fs::remove_dir_all(&self.root);
    }
}

// ─── canonical session meta & event helpers ──────────────────────────────

pub(super) fn write_session_meta(dir: &Path, name: &str, sid: &str, meta_agent: bool) {
    let mut text = format!(
        "schema=2\nsession={name}\nsession_id={sid}\nlayout=lead-pair\n\
         seat.main=lead\nseat.worker.0=colead\nlaunch_id.main=fixture-launch\n"
    );
    if meta_agent {
        text.push_str("meta_agent=true\n");
    }
    fs::write(dir.join("meta"), text).expect("write canonical session meta");
}

pub(super) fn make_session(root: &Path, name: &str, sid: &str, meta_agent: bool) -> RunningSession {
    let dir = root.join("sessions").join(name);
    fs::create_dir_all(&dir).expect("create session dir");
    write_session_meta(&dir, name, sid, meta_agent);
    RunningSession {
        name: name.to_owned(),
        dir,
        session_id: sid.to_owned(),
        meta_agent,
        main: Some("lead".to_owned()),
        agents: vec!["lead".to_owned(), "colead".to_owned()],
        pair: vec!["lead".to_owned(), "colead".to_owned()],
        last_active: Some(BASE_TIME),
    }
}

pub(super) fn append_chat(dir: &Path, epoch: i64, actor: &str, text: &str) {
    let line = chat_line_for(Timestamp::from_epoch(epoch), actor, "main", "", text);
    store::open(dir).append_event(&line).expect("append chat");
}

pub(super) fn append_console_ask(dir: &Path, epoch: i64, req_id: &str, sid: &str, text: &str) {
    let line = event_line(&EventFields {
        ts: Timestamp::from_epoch(epoch),
        actor: CONSOLE_SINK,
        action: "ask",
        target: "lead",
        reference: req_id,
        actor_slot: "",
        actor_session: "",
        target_slot: "main",
        target_session: "",
        actor_session_id: "",
        target_session_id: sid,
        target_server: "",
        target_pane: "",
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: text,
        body_file: "",
    });
    store::open(dir).append_event(&line).expect("append ask");
}

pub(super) fn append_console_reply(dir: &Path, epoch: i64, actor: &str, req_id: &str, text: &str) {
    let line = event_line(&EventFields {
        ts: Timestamp::from_epoch(epoch),
        actor,
        action: reply::ACTION,
        target: CONSOLE_SINK,
        reference: req_id,
        actor_slot: "main",
        actor_session: "",
        target_slot: "",
        target_session: "",
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: "",
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: text,
        body_file: "",
    });
    store::open(dir).append_event(&line).expect("append reply");
}

pub(super) fn append_stored_console_reply(
    dir: &Path,
    epoch: i64,
    actor: &str,
    req_id: &str,
    full_body: &str,
) -> PathBuf {
    let stored = deliver::store_body(dir, req_id, reply::ACTION, full_body)
        .expect("store canonical reply body");
    let body_rel = format!(
        "messages/{}",
        stored
            .file_name()
            .expect("body file name")
            .to_string_lossy()
    );
    let line = event_line(&EventFields {
        ts: Timestamp::from_epoch(epoch),
        actor,
        action: reply::ACTION,
        target: CONSOLE_SINK,
        reference: req_id,
        actor_slot: "main",
        actor_session: "",
        target_slot: "",
        target_session: "",
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: "",
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: "short summary",
        body_file: &body_rel,
    });
    store::open(dir)
        .append_event(&line)
        .expect("append stored reply");
    stored
}

pub(super) fn append_non_human_event(
    dir: &Path,
    epoch: i64,
    actor: &str,
    action: &str,
    text: &str,
) {
    let line = event_line(&EventFields {
        ts: Timestamp::from_epoch(epoch),
        actor,
        action,
        target: "colead",
        reference: "ae-internal-01",
        actor_slot: "main",
        actor_session: "",
        target_slot: "colead",
        target_session: "",
        actor_session_id: "",
        target_session_id: "",
        target_server: "",
        target_pane: "",
        target_session_uuid: "",
        caller_server: "",
        caller_pane: "",
        caller_session_uuid: "",
        identity_gap: "",
        summary: text,
        body_file: "",
    });
    store::open(dir)
        .append_event(&line)
        .expect("append internal event");
}

pub(super) fn set_board(dir: &Path, epoch: i64, input: &str) {
    let items = parse_input(input.as_bytes()).expect("valid board input");
    deskstore::set(dir, items, Timestamp::from_epoch(epoch), "lead").expect("set board");
}

pub(super) fn retain_strict(dir: &Path, keep: usize) -> bool {
    store::open(dir).retain_events_holding(keep, |_| false, |dropped, _| vec![false; dropped.len()])
}

// ─── synthetic Teams inbound item builder ────────────────────────────────

pub(super) fn root_item(id: &str, created: i64, user_id: &str, body: &str) -> Value {
    Value::obj([
        ("id", Value::str(id)),
        ("createdDateTime", Value::str(iso_time(created))),
        ("replyToId", Value::Null),
        ("webUrl", Value::str("https://teams.example.test/m/1")),
        ("messageType", Value::str("message")),
        (
            "from",
            Value::obj([(
                "user",
                Value::obj([
                    ("id", Value::str(user_id)),
                    ("displayName", Value::str("Owner")),
                ]),
            )]),
        ),
        ("body", Value::str(body)),
    ])
}

// ─── loopback fake gateway ───────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(super) struct RecordedRequest {
    pub(super) json: Option<Value>,
}

impl RecordedRequest {
    pub(super) fn arguments(&self) -> Option<&Value> {
        self.json.as_ref()?.get("params")?.get("arguments")
    }

    pub(super) fn inner_tool(&self) -> Option<&str> {
        self.arguments()?.get_str("tool")
    }

    pub(super) fn inner_args(&self) -> Option<&Value> {
        self.arguments()?.get("args")
    }

    pub(super) fn sent_content(&self) -> Option<&str> {
        (self.inner_tool() == Some(SEND_TOOL))
            .then(|| self.inner_args()?.get_str("content"))
            .flatten()
    }
}

pub(super) enum ScriptedReply {
    SseResult {
        text: String,
    },
    RawHttp {
        status: u16,
        reason: &'static str,
        body: Vec<u8>,
    },
    DropAfterRead,
    WithHook {
        hook: Box<dyn FnOnce() + Send>,
        reply: Box<Self>,
    },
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

pub(super) fn reply_list(items: Vec<Value>) -> ScriptedReply {
    let fields = vec![
        ("items", Value::Arr(items)),
        ("truncated", Value::Bool(false)),
        ("cursor", Value::Null),
    ];
    ScriptedReply::SseResult {
        text: Value::obj(fields).render(),
    }
}

pub(super) fn reply_send(created_id: &str) -> ScriptedReply {
    let inner = Value::obj([
        ("id", Value::str(created_id)),
        ("createdDateTime", Value::str(iso_time(BASE_TIME))),
    ])
    .render();
    ScriptedReply::SseResult { text: inner }
}

pub(super) fn reply_tool_error(tool: &str, body: &str) -> ScriptedReply {
    ScriptedReply::SseResult {
        text: format!("Tool '{tool}' returned an error:\n{body}"),
    }
}

pub(super) fn reply_plain_refusal(text: &str) -> ScriptedReply {
    ScriptedReply::SseResult {
        text: text.to_owned(),
    }
}

pub(super) fn reply_401() -> ScriptedReply {
    ScriptedReply::RawHttp {
        status: 401,
        reason: "Unauthorized",
        body: b"Unauthorized".to_vec(),
    }
}

struct ToolQueues {
    profile: VecDeque<ScriptedReply>,
    list: VecDeque<ScriptedReply>,
    send: VecDeque<ScriptedReply>,
    send_rules: Vec<(String, VecDeque<ScriptedReply>)>,
}

pub(super) struct FakeGateway {
    pub(super) endpoint: String,
    seen: Arc<Mutex<Vec<RecordedRequest>>>,
    queues: Arc<Mutex<ToolQueues>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeGateway {
    pub(super) fn by_tool(
        profile: Vec<ScriptedReply>,
        list: Vec<ScriptedReply>,
        send: Vec<ScriptedReply>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback gateway");
        let port = listener.local_addr().expect("gateway addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let queues = Arc::new(Mutex::new(ToolQueues {
            profile: VecDeque::from(profile),
            list: VecDeque::from(list),
            send: VecDeque::from(send),
            send_rules: Vec::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let seen_bg = Arc::clone(&seen);
        let queues_bg = Arc::clone(&queues);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        serve_one(stream, &seen_bg, &queues_bg);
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
            queues,
            stop,
            handle: Some(handle),
        }
    }

    pub(super) fn push_list(&self, reply: ScriptedReply) {
        self.queues.lock().expect("lock").list.push_back(reply);
    }

    pub(super) fn push_send(&self, reply: ScriptedReply) {
        self.queues.lock().expect("lock").send.push_back(reply);
    }

    pub(super) fn push_send_for(&self, needle: &str, replies: Vec<ScriptedReply>) {
        self.queues
            .lock()
            .expect("lock")
            .send_rules
            .push((needle.to_owned(), VecDeque::from(replies)));
    }

    pub(super) fn sent_bodies(&self) -> Vec<String> {
        self.seen
            .lock()
            .expect("lock seen")
            .iter()
            .filter_map(|req| req.sent_content().map(ToOwned::to_owned))
            .collect()
    }

    pub(super) fn tool_names(&self) -> Vec<String> {
        self.seen
            .lock()
            .expect("lock seen")
            .iter()
            .filter_map(|req| req.inner_tool().map(ToOwned::to_owned))
            .collect()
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

fn read_http_body(stream: &TcpStream) -> Option<String> {
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let mut content_len = 0_usize;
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
            content_len = val.trim().parse().unwrap_or(0);
        }
    }
    let mut buf = vec![0_u8; content_len];
    reader.read_exact(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn write_http(stream: &mut TcpStream, status: u16, reason: &str, ctype: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn dispatch_reply(stream: &mut TcpStream, req_id: i64, reply: ScriptedReply) {
    match reply {
        ScriptedReply::SseResult { text } => {
            let envelope = Value::obj([
                ("jsonrpc", Value::str("2.0")),
                ("id", Value::Num(req_id)),
                (
                    "result",
                    Value::obj([(
                        "content",
                        Value::Arr(vec![Value::obj([
                            ("type", Value::str("text")),
                            ("text", Value::str(text)),
                        ])]),
                    )]),
                ),
            ])
            .render();
            let sse = format!("event: message\ndata: {envelope}\n\n");
            write_http(stream, 200, "OK", "text/event-stream", sse.as_bytes());
        }
        ScriptedReply::RawHttp {
            status,
            reason,
            body,
        } => write_http(stream, status, reason, "text/plain", &body),
        ScriptedReply::DropAfterRead => {}
        ScriptedReply::WithHook { hook, reply } => {
            hook();
            dispatch_reply(stream, req_id, *reply);
        }
    }
}

fn serve_one(
    mut stream: TcpStream,
    seen: &Arc<Mutex<Vec<RecordedRequest>>>,
    queues: &Arc<Mutex<ToolQueues>>,
) {
    let Some(body) = read_http_body(&stream) else {
        return;
    };
    let parsed = json::parse(&body).ok();
    let req_id = match parsed.as_ref().and_then(|val| val.get("id")) {
        Some(Value::Num(num)) => *num,
        _ => 1,
    };
    let rec = RecordedRequest { json: parsed };
    let tool = rec.inner_tool().map(ToOwned::to_owned);
    let content = rec.sent_content().map(ToOwned::to_owned);
    seen.lock().expect("lock seen").push(rec);

    let chosen = {
        let mut locked = queues.lock().expect("lock queues");
        match tool.as_deref() {
            Some(PROFILE_TOOL) => locked.profile.pop_front(),
            Some(LIST_TOOL) => locked.list.pop_front(),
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
    if let Some(reply) = chosen {
        dispatch_reply(&mut stream, req_id, reply);
    }
}

// ─── fake World & real-sensor Effects ────────────────────────────────────

#[derive(Clone)]
pub(super) struct FakeWorld {
    pub(super) sessions: Vec<RunningSession>,
    pub(super) seat: Seat,
}

impl FakeWorld {
    pub(super) fn with_orch(root: &Path) -> Self {
        let orch = make_session(root, "orch", ORCH_SID, true);
        let seat = Seat::Held {
            name: orch.name.clone(),
            dir: orch.dir.clone(),
        };
        Self {
            sessions: vec![orch],
            seat,
        }
    }

    pub(super) fn with_sessions(sessions: Vec<RunningSession>, seat: Seat) -> Self {
        Self { sessions, seat }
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

#[derive(Debug, Clone, Copy)]
pub(super) enum SubmitOutcome {
    Sent,
    Unconfirmed,
    Transient,
}

/// Submit stub paired with the REAL strict T3 journal sensors (`journal_replayed`
/// and `journal_claimed`), so echo and pending recovery tests run against actual
/// persisted `events.jsonl` bytes rather than mocked sensor flags.
pub(super) struct RealSensorEffects {
    ask_ids: Mutex<Vec<String>>,
    outcomes: Mutex<VecDeque<SubmitOutcome>>,
}

impl RealSensorEffects {
    pub(super) fn new() -> Self {
        Self {
            ask_ids: Mutex::new(Vec::new()),
            outcomes: Mutex::new(VecDeque::new()),
        }
    }

    pub(super) fn ask_ids(&self) -> Vec<String> {
        self.ask_ids.lock().expect("lock asks").clone()
    }

    pub(super) fn push_outcome(&self, outcome: SubmitOutcome) {
        self.outcomes
            .lock()
            .expect("lock outcomes")
            .push_back(outcome);
    }
}

impl Submit for RealSensorEffects {
    fn submit(&self, target: &Target, _text: &str, origin: &Origin) -> Submitted {
        let id = origin.request_id();
        self.ask_ids.lock().expect("lock asks").push(id.clone());
        let seat = target.seat.clone().unwrap_or_else(|| "lead".to_owned());
        match self.outcomes.lock().expect("lock outcomes").pop_front() {
            Some(SubmitOutcome::Unconfirmed) => Submitted::Unconfirmed { id, seat },
            Some(SubmitOutcome::Transient) => Submitted::No(Refusal::Transient, "busy".to_owned()),
            Some(SubmitOutcome::Sent) | None => Submitted::Sent {
                id,
                seat,
                note: None,
            },
        }
    }
}

impl Effects for RealSensorEffects {
    fn replayed(&self, dir: &Path, session_id: &str, id: &str) -> Result<bool, Unreadable> {
        journal_replayed(dir, session_id, id)
    }

    fn claimed(&self, dir: &Path, id: &str) -> Result<bool, Unreadable> {
        journal_claimed(dir, id)
    }

    fn quota(&self, _now: i64) -> String {
        "quota: synthetic 10% used".to_owned()
    }
}
