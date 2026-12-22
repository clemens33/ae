//! Shared loopback gateway, scratch fixtures, synthetic items, and fake world/effects.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::json::{self, Value};
use crate::teams::{Client, Effects, Settings, Unreadable, load_settings};
use crate::telegram::inbound::{Origin, Submit, Submitted};
use crate::telegram::routing::{RunningSession, Seat, Target, World};
use crate::time::Timestamp;

pub(super) const FAKE_KEY: &str =
    "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef";
pub(super) const ROTATED_KEY: &str =
    "FAKE_ROTATED_KEY_fedcba9876543210fedcba9876543210fedcba987654321";
pub(super) const FAKE_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000001";
pub(super) const OTHER_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000999";
pub(super) const FOREIGN_USER: &str = "acct-00000000-0000-0000-0000-000000000777";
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
pub(super) const OTHER_SID: &str = "0199c0de-2222-4890-abcd-ef0123456789";
pub(super) const THIRD_SID: &str = "0199c0de-3333-4890-abcd-ef0123456789";

// Verified FNV-1a 64 collisions: low-32 match (99d70262) with distinct 64-bit hashes.
pub(super) const COLLIDE_32_A: &str = "msg-255081";
pub(super) const COLLIDE_32_B: &str = "msg-481190";
// Verified full 64-bit FNV-1a collision (both hash to 184ade9a961953a2).
pub(super) const COLLIDE_64_A: &str = "7mohtcOFVz";
pub(super) const COLLIDE_64_B: &str = "c1E51sSEyx";

static SCRATCH_SEQ: AtomicUsize = AtomicUsize::new(0);

pub(super) fn fnv64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(super) fn fnv64_hex(text: &str) -> String {
    format!("{:016x}", fnv64(text.as_bytes()))
}

pub(super) fn iso_time(epoch: i64) -> String {
    Timestamp::from_epoch(epoch).to_string()
}

pub(super) fn cursor_for(team: &str, channel: &str, page_tag: &str) -> String {
    format!("https://graph.example.test/v1.0/teams/{team}/channels/{channel}/messages?p={page_tag}")
}

pub(super) fn extract_nonce(sent_body: &str) -> Option<String> {
    let rest = sent_body.strip_prefix("[ae ")?;
    let (nonce, _) = rest.split_once("] ")?;
    Some(nonce.to_owned())
}

pub(super) fn strip_nonce_prefix(sent_body: &str) -> Option<&str> {
    let rest = sent_body.strip_prefix("[ae ")?;
    let (_, body) = rest.split_once("] ")?;
    Some(body)
}

pub(super) fn is_valid_nonce(nonce: &str) -> bool {
    let Some((epoch, seq)) = nonce.split_once('-') else {
        return false;
    };
    let is_b32 = |byte: u8| matches!(byte, b'a'..=b'z' | b'2'..=b'7');
    epoch.len() == 8
        && epoch.bytes().all(is_b32)
        && !seq.is_empty()
        && seq.bytes().all(is_b32)
        && (seq == "a" || !seq.starts_with('a'))
}

pub(super) fn nonce_seq(nonce: &str) -> u64 {
    assert!(is_valid_nonce(nonce), "invalid nonce: {nonce}");
    let (_, seq) = nonce.split_once('-').expect("valid nonce");
    let mut value = 0_u64;
    for byte in seq.bytes() {
        let digit = match byte {
            b'a'..=b'z' => u64::from(byte - b'a'),
            b'2'..=b'7' => u64::from(byte - b'2') + 26,
            _ => panic!("non-base32 byte in nonce seq: {nonce}"),
        };
        value = value
            .checked_mul(32)
            .and_then(|v| v.checked_add(digit))
            .expect("nonce seq fits u64");
    }
    value
}

// ─── scratch directory & settings ────────────────────────────────────────

pub(super) struct Scratch {
    pub(super) root: PathBuf,
    pub(super) home: PathBuf,
    pub(super) state: PathBuf,
}

impl Scratch {
    pub(super) fn new(tag: &str) -> Self {
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("ae-teamst3-{}-{seq}-{tag}", std::process::id()));
        let home = root.join("home");
        let state = root.join("teams");
        fs::create_dir_all(&home).expect("create scratch home");
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod scratch home");
        let scratch = Self { root, home, state };
        scratch.write_default_secrets();
        scratch
    }

    pub(super) fn key_path(&self) -> PathBuf {
        self.home.join("gateway.key")
    }

    pub(super) fn target_path(&self) -> PathBuf {
        self.home.join("teams-target.env")
    }

    pub(super) fn config_path(&self) -> PathBuf {
        self.root.join("config")
    }

    pub(super) fn write_key(&self, content: &str, mode: u32) {
        let path = self.key_path();
        if let Err(err) = fs::remove_file(&path) {
            assert_eq!(err.kind(), io::ErrorKind::NotFound, "remove prior key");
        }
        fs::write(&path, content).expect("write key");
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("chmod key");
    }

    pub(super) fn overwrite_key_in_place(&self, content: &str) {
        let path = self.key_path();
        let before = fs::metadata(&path).expect("meta before").ino();
        fs::write(&path, content).expect("overwrite key");
        let after = fs::metadata(&path).expect("meta after").ino();
        assert_eq!(before, after, "in-place overwrite keeps inode");
    }

    pub(super) fn write_target(&self, team: &str, channel: &str) {
        let path = self.target_path();
        if let Err(err) = fs::remove_file(&path) {
            assert_eq!(err.kind(), io::ErrorKind::NotFound, "remove prior target");
        }
        fs::write(
            &path,
            format!("TEAMS_TEAM_ID={team}\nTEAMS_CHANNEL_ID={channel}\n"),
        )
        .expect("write target");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("chmod target");
    }

    pub(super) fn write_default_secrets(&self) {
        self.write_key(&format!("{FAKE_KEY}\n"), 0o600);
        self.write_target(FAKE_TEAM, FAKE_CHANNEL);
    }

    pub(super) fn load_settings_for(&self, endpoint: &str, allowed: &[&str]) -> Settings {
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
        let _ = writeln!(text, "poll_secs = 60");
        let _ = writeln!(text, "scope = orchestrator");
        let cfg = self.config_path();
        fs::write(&cfg, text).expect("write config");
        load_settings(&cfg, &self.home)
            .expect("valid settings")
            .expect("teams present")
    }

    pub(super) fn client(&self, endpoint: &str) -> Client {
        Client::new(self.load_settings_for(endpoint, &[FAKE_ACCOUNT]))
    }

    pub(super) fn client_outbound_only(&self, endpoint: &str) -> Client {
        Client::new(self.load_settings_for(endpoint, &[]))
    }

    pub(super) fn target_dir(&self, settings: &Settings) -> PathBuf {
        self.state.join("targets").join(settings.binding_digest())
    }

    pub(super) fn alerts_text(&self) -> String {
        fs::read_to_string(self.state.join("alerts")).unwrap_or_default()
    }

    pub(super) fn stale_text(&self) -> String {
        fs::read_to_string(self.state.join("stale-inbound.jsonl")).unwrap_or_default()
    }

    pub(super) fn all_state_text(&self) -> String {
        fn walk(dir: &Path, out: &mut String) {
            let mut entries: Vec<PathBuf> = fs::read_dir(dir)
                .unwrap_or_else(|err| panic!("read_dir {}: {err}", dir.display()))
                .map(|entry| entry.expect("dir entry").path())
                .collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    let bytes = fs::read(&path)
                        .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
                    let _ = writeln!(out, "--- {} ---", path.display());
                    out.push_str(&String::from_utf8_lossy(&bytes));
                    out.push('\n');
                }
            }
        }
        let mut combined = String::new();
        walk(&self.state, &mut combined);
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

// ─── synthetic channel message builders ──────────────────────────────────

pub(super) fn root_item(id: &str, created: i64, user_id: &str, body: &str) -> Value {
    root_item_ts(id, &iso_time(created), user_id, body)
}

pub(super) fn root_item_ts(id: &str, created_iso: &str, user_id: &str, body: &str) -> Value {
    Value::obj([
        ("id", Value::str(id)),
        ("createdDateTime", Value::str(created_iso)),
        ("replyToId", Value::Null),
        (
            "webUrl",
            Value::str(format!("https://teams.example.test/m/{id}")),
        ),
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

pub(super) fn user_and_app_item(id: &str, created: i64, user_id: &str, body: &str) -> Value {
    with_field(
        root_item(id, created, user_id, body),
        "from",
        Value::obj([
            (
                "user",
                Value::obj([
                    ("id", Value::str(user_id)),
                    ("displayName", Value::str("Owner")),
                ]),
            ),
            (
                "application",
                Value::obj([("displayName", Value::str("Synthetic Bot"))]),
            ),
        ]),
    )
}

pub(super) fn reply_item(id: &str, created: i64, user_id: &str, body: &str) -> Value {
    with_field(
        root_item(id, created, user_id, body),
        "replyToId",
        Value::str("parent-root-001"),
    )
}

pub(super) fn app_item(id: &str, created: i64, body: &str) -> Value {
    Value::obj([
        ("id", Value::str(id)),
        ("createdDateTime", Value::str(iso_time(created))),
        ("replyToId", Value::Null),
        ("messageType", Value::str("message")),
        (
            "from",
            Value::obj([(
                "application",
                Value::obj([("displayName", Value::str("Synthetic Bot"))]),
            )]),
        ),
        ("body", Value::str(body)),
    ])
}

pub(super) fn system_item(id: &str, created: i64) -> Value {
    with_field(
        root_item(id, created, FAKE_ACCOUNT, "member joined"),
        "messageType",
        Value::str("systemEventMessage"),
    )
}

pub(super) fn with_field(item: Value, key: &str, val: Value) -> Value {
    let Value::Obj(mut fields) = item else {
        panic!("expected JSON object item");
    };
    if let Some((_, slot)) = fields.iter_mut().find(|(k, _)| k == key) {
        *slot = val;
    } else {
        fields.push((key.to_owned(), val));
    }
    Value::Obj(fields)
}

// ─── loopback fake gateway ───────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(super) struct RecordedRequest {
    pub(super) headers: BTreeMap<String, String>,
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

    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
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
    SseRpcError {
        code: i64,
        message: String,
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
    WithRequest {
        reply: Box<dyn FnOnce(&RecordedRequest) -> Self + Send>,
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

pub(super) fn reply_list(
    items: Vec<Value>,
    truncated: bool,
    cursor: Option<&str>,
) -> ScriptedReply {
    let fields = vec![
        ("items", Value::Arr(items)),
        ("truncated", Value::Bool(truncated)),
        ("cursor", cursor.map_or(Value::Null, Value::str)),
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

pub(super) fn reply_http_status(status: u16, reason: &'static str, body: &[u8]) -> ScriptedReply {
    ScriptedReply::RawHttp {
        status,
        reason,
        body: body.to_vec(),
    }
}

pub(super) fn reply_rpc_error(code: i64, message: &str) -> ScriptedReply {
    ScriptedReply::SseRpcError {
        code,
        message: message.to_owned(),
    }
}

enum GatewayReplies {
    Fifo(VecDeque<ScriptedReply>),
    ByTool {
        profile: VecDeque<ScriptedReply>,
        list: VecDeque<ScriptedReply>,
        send: VecDeque<ScriptedReply>,
    },
}

pub(super) struct FakeGateway {
    pub(super) endpoint: String,
    seen: Arc<Mutex<Vec<RecordedRequest>>>,
    replies: Arc<Mutex<GatewayReplies>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeGateway {
    pub(super) fn start(replies: Vec<ScriptedReply>) -> Self {
        Self::spawn(GatewayReplies::Fifo(VecDeque::from(replies)))
    }

    pub(super) fn by_tool(
        profile: Vec<ScriptedReply>,
        list: Vec<ScriptedReply>,
        send: Vec<ScriptedReply>,
    ) -> Self {
        Self::spawn(GatewayReplies::ByTool {
            profile: VecDeque::from(profile),
            list: VecDeque::from(list),
            send: VecDeque::from(send),
        })
    }

    fn spawn(initial: GatewayReplies) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback gateway");
        let port = listener.local_addr().expect("gateway addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(initial));
        let stop = Arc::new(AtomicBool::new(false));
        let seen_bg = Arc::clone(&seen);
        let replies_bg = Arc::clone(&replies);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        serve_one(stream, &seen_bg, &replies_bg);
                    }
                    Err(why) if why.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(why)
                        if matches!(
                            why.kind(),
                            io::ErrorKind::ConnectionAborted | io::ErrorKind::Interrupted
                        ) => {}
                    Err(why) => {
                        eprintln!("fake gateway accept failed: {why}");
                        break;
                    }
                }
            }
        });
        Self {
            endpoint: format!("http://127.0.0.1:{port}/mcp"),
            seen,
            replies,
            stop,
            handle: Some(handle),
        }
    }

    pub(super) fn push_list(&self, reply: ScriptedReply) {
        if let GatewayReplies::ByTool { list, .. } = &mut *self.replies.lock().expect("lock") {
            list.push_back(reply);
        }
    }

    pub(super) fn push_send(&self, reply: ScriptedReply) {
        if let GatewayReplies::ByTool { send, .. } = &mut *self.replies.lock().expect("lock") {
            send.push_back(reply);
        }
    }

    pub(super) fn push_profile(&self, reply: ScriptedReply) {
        if let GatewayReplies::ByTool { profile, .. } = &mut *self.replies.lock().expect("lock") {
            profile.push_back(reply);
        }
    }

    pub(super) fn requests(&self) -> Vec<RecordedRequest> {
        self.seen.lock().expect("lock seen").clone()
    }

    pub(super) fn tool_names(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .filter_map(|req| req.inner_tool().map(ToOwned::to_owned))
            .collect()
    }

    pub(super) fn sent_bodies(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .filter_map(|req| req.sent_content().map(ToOwned::to_owned))
            .collect()
    }

    pub(super) fn list_cursors(&self) -> Vec<Option<String>> {
        self.requests()
            .into_iter()
            .filter(|req| req.inner_tool() == Some(LIST_TOOL))
            .map(|req| {
                req.inner_args()
                    .and_then(|args| args.get_str("cursor"))
                    .map(ToOwned::to_owned)
            })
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

pub(super) fn closed_loopback_endpoint() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    let port = listener.local_addr().expect("ephemeral addr").port();
    drop(listener);
    format!("http://127.0.0.1:{port}/mcp")
}

fn read_http_request(stream: &TcpStream) -> Option<RecordedRequest> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut buf = vec![0_u8; len];
    reader.read_exact(&mut buf).ok()?;
    let parsed = json::parse(&String::from_utf8_lossy(&buf)).ok();
    Some(RecordedRequest {
        headers,
        json: parsed,
    })
}

fn write_http(stream: &mut TcpStream, status: u16, reason: &str, content_type: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n\
         Connection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    // A reply may be partially written. Do not replay a consumed script:
    // report the I/O error and let the client observe the failed response.
    if let Err(why) = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(body))
        .and_then(|()| stream.flush())
    {
        eprintln!("fake gateway HTTP reply write failed: {why}");
    }
}

fn dispatch_reply(
    stream: &mut TcpStream,
    req: &RecordedRequest,
    req_id: i64,
    reply: ScriptedReply,
) {
    match reply {
        ScriptedReply::WithHook { hook, reply } => {
            hook();
            dispatch_reply(stream, req, req_id, *reply);
        }
        ScriptedReply::WithRequest { reply } => {
            dispatch_reply(stream, req, req_id, reply(req));
        }
        ScriptedReply::SseResult { text } => {
            let payload = Value::obj([
                ("jsonrpc", Value::str("2.0")),
                ("id", Value::Num(req_id)),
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
            let body = format!("event: message\ndata: {payload}\n\n").into_bytes();
            write_http(stream, 200, "OK", "text/event-stream", &body);
        }
        ScriptedReply::SseRpcError { code, message } => {
            let payload = Value::obj([
                ("jsonrpc", Value::str("2.0")),
                ("id", Value::Num(req_id)),
                (
                    "error",
                    Value::obj([("code", Value::Num(code)), ("message", Value::str(message))]),
                ),
            ])
            .render();
            let body = format!("event: message\ndata: {payload}\n\n").into_bytes();
            write_http(stream, 200, "OK", "text/event-stream", &body);
        }
        ScriptedReply::RawHttp {
            status,
            reason,
            body,
        } => {
            write_http(stream, status, reason, "text/plain; charset=utf-8", &body);
        }
        ScriptedReply::DropAfterRead => {}
    }
}

fn serve_one(
    mut stream: TcpStream,
    seen: &Mutex<Vec<RecordedRequest>>,
    replies: &Mutex<GatewayReplies>,
) {
    let Some(req) = read_http_request(&stream) else {
        return;
    };
    let req_id = req
        .json
        .as_ref()
        .and_then(|v| v.get("id"))
        .and_then(|v| match v {
            Value::Num(n) => Some(*n),
            _ => None,
        })
        .unwrap_or(1);
    let tool = req.inner_tool().map(ToOwned::to_owned);
    seen.lock().expect("record request").push(req.clone());
    let next = match &mut *replies.lock().expect("pop reply") {
        GatewayReplies::Fifo(queue) => queue.pop_front(),
        GatewayReplies::ByTool {
            profile,
            list,
            send,
        } => match tool.as_deref() {
            Some(PROFILE_TOOL) => profile.pop_front(),
            Some(LIST_TOOL) => list.pop_front(),
            Some(SEND_TOOL) => send.pop_front(),
            _ => None,
        },
    };
    if let Some(reply) = next {
        dispatch_reply(&mut stream, &req, req_id, reply);
    }
}

// ─── fake World & Effects ────────────────────────────────────────────────

pub(super) fn session(root: &Path, name: &str, sid: &str, meta_agent: bool) -> RunningSession {
    let dir = root.join("sessions").join(name);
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

#[derive(Clone)]
pub(super) struct FakeWorld {
    pub(super) sessions: Vec<RunningSession>,
    pub(super) seat: Seat,
}

impl FakeWorld {
    pub(super) fn with_orch(root: &Path) -> Self {
        let orch = session(root, "orch", ORCH_SID, true);
        let seat = Seat::Held {
            name: orch.name.clone(),
            dir: orch.dir.clone(),
        };
        Self {
            sessions: vec![orch],
            seat,
        }
    }

    pub(super) fn vacant(sessions: Vec<RunningSession>) -> Self {
        Self {
            sessions,
            seat: Seat::Vacant,
        }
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

#[derive(Debug, Clone)]
pub(super) struct RecordedAsk {
    pub(super) target: Target,
    pub(super) text: String,
    pub(super) id: String,
}

pub(super) struct FakeEffects {
    pub(super) asks: Mutex<Vec<RecordedAsk>>,
    pub(super) submits: Mutex<VecDeque<Submitted>>,
    pub(super) replayed: Mutex<BTreeMap<(PathBuf, String, String), bool>>,
    pub(super) replayed_err: Mutex<bool>,
    pub(super) claimed: Mutex<BTreeSet<String>>,
    pub(super) claimed_err: Mutex<bool>,
    pub(super) quota_text: Mutex<String>,
}

impl FakeEffects {
    pub(super) fn new() -> Self {
        Self {
            asks: Mutex::new(Vec::new()),
            submits: Mutex::new(VecDeque::new()),
            replayed: Mutex::new(BTreeMap::new()),
            replayed_err: Mutex::new(false),
            claimed: Mutex::new(BTreeSet::new()),
            claimed_err: Mutex::new(false),
            quota_text: Mutex::new("quota: synthetic 10% used".to_owned()),
        }
    }

    pub(super) fn asks(&self) -> Vec<RecordedAsk> {
        self.asks.lock().expect("lock asks").clone()
    }

    pub(super) fn push_submit(&self, outcome: Submitted) {
        self.submits
            .lock()
            .expect("lock submits")
            .push_back(outcome);
    }

    pub(super) fn set_quota(&self, text: &str) {
        *self.quota_text.lock().expect("lock quota") = text.to_owned();
    }
}

impl Submit for FakeEffects {
    fn submit(&self, target: &Target, text: &str, origin: &Origin) -> Submitted {
        let id = origin.request_id();
        self.asks.lock().expect("lock asks").push(RecordedAsk {
            target: target.clone(),
            text: text.to_owned(),
            id: id.clone(),
        });
        if let Some(next) = self.submits.lock().expect("lock submits").pop_front() {
            return next;
        }
        Submitted::Sent {
            id,
            seat: target.seat.clone().unwrap_or_else(|| "lead".to_owned()),
            note: None,
        }
    }
}

impl Effects for FakeEffects {
    fn replayed(&self, dir: &Path, session_id: &str, id: &str) -> Result<bool, Unreadable> {
        if *self.replayed_err.lock().expect("lock replayed_err") {
            return Err(Unreadable);
        }
        Ok(self
            .replayed
            .lock()
            .expect("lock replayed")
            .get(&(dir.to_path_buf(), session_id.to_owned(), id.to_owned()))
            .copied()
            .unwrap_or(false))
    }

    fn claimed(&self, _dir: &Path, id: &str) -> Result<bool, Unreadable> {
        if *self.claimed_err.lock().expect("lock claimed_err") {
            return Err(Unreadable);
        }
        Ok(self.claimed.lock().expect("lock claimed").contains(id))
    }

    fn quota(&self, _now: i64) -> String {
        self.quota_text.lock().expect("lock quota").clone()
    }
}
