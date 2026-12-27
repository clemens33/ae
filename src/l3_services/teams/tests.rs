//! Frozen T2 acceptance tests r5 (unit-level): settings and custody, envelope/SSE reader,
//! single-id client, failure classifier, account proof/key rotation, and zero-leak pins.
//!
//! Oracle: the Teams bridge design, slice T2, and its acceptance tests 11, 14, 15, 17 and 19.
//! All names, keys, URLs and identifiers here are synthetic.
//!
//! Declared gaps and carry-over notes:
//! * `FailureKind::Timeout` is pinned in the pure §2.9 matrix rather than over a live loopback
//!   socket because the client timeout exceeds the 30 s connector bound.
//! * `Page` derives `Debug` and its cursor carries both configured target ids; later slices
//!   must never log or display `Page` to user-visible output.

#![allow(
    clippy::disallowed_methods,
    reason = "unit acceptance owns private scratch files, reads files and serves loopback HTTP"
)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs::{self, FileTimes, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::json::{self, Value};

use super::gateway_fixture::accept_goes_on;
use super::{
    Client, Failure, FailureKind, Halt, Op, Page, Settings, SettingsError, load_settings,
    parse_target, read_envelope,
};

const FAKE_KEY: &str = "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef";
const SAME_SIZE_KEY: &str = "FAKE_OPAQUE_KEY_fedcba9876543210fedcba9876543210fedcba9876543210";
const ROTATED_KEY: &str = "FAKE_ROTATED_KEY_fedcba9876543210fedcba9876543210fedcba987654321";
const RESIZED_KEY: &str =
    "FAKE_RESIZED_KEY_00112233445566778899aabbccddeeff00112233445566778899aabb";
const FAKE_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000001";
const OTHER_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000999";
const FAKE_TEAM: &str = "team-synthetic-alpha-001";
const FAKE_CHANNEL: &str = "19:synthetic-channel-001@thread.example";
const OTHER_TEAM: &str = "team-other-beta-999";
const OTHER_CHANNEL: &str = "19:other-channel-999@thread.example";
const CALL_TOOL: &str = "example__call_tool";
const PROFILE_TOOL: &str = "example__profile__me";
const LIST_TOOL: &str = "example__channel__list";
const SEND_TOOL: &str = "example__channel__post";
const SELF_MARKER: &str = "[example-bridge-marker]";
const RESPONSE_CAP: usize = 32 * 1024 * 1024;
const STREAM_CHUNK_BYTES: usize = 8 * 1024;
const CAP_CHUNKS_MIN: usize = RESPONSE_CAP / STREAM_CHUNK_BYTES - 1;
const CAP_CHUNKS_MAX: usize = (RESPONSE_CAP + 24 * 1024 * 1024) / STREAM_CHUNK_BYTES;

static SCRATCH_SEQ: AtomicUsize = AtomicUsize::new(0);

// ─── scratch fixtures ────────────────────────────────────────────────────

struct Scratch {
    root: PathBuf,
    home: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let seq = SCRATCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("ae-teamst2-{}-{seq}-{tag}", std::process::id()));
        let home = root.join("home");
        fs::create_dir_all(&home).expect("create scratch home");
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod scratch home");
        Self { root, home }
    }

    fn key_path(&self) -> PathBuf {
        self.home.join("gateway.key")
    }

    fn target_path(&self) -> PathBuf {
        self.home.join("teams-target.env")
    }

    fn config_path(&self) -> PathBuf {
        self.root.join("config")
    }

    fn write_key(&self, content: &str, mode: u32) {
        let path = self.key_path();
        if let Err(err) = fs::remove_file(&path) {
            assert_eq!(err.kind(), io::ErrorKind::NotFound, "remove prior key file");
        }
        fs::write(&path, content).expect("write key file");
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("chmod key file");
    }

    fn overwrite_key_in_place(&self, content: &str) {
        let path = self.key_path();
        let before = fs::metadata(&path).expect("key metadata before").ino();
        fs::write(&path, content).expect("overwrite key in place");
        let after = fs::metadata(&path).expect("key metadata after").ino();
        assert_eq!(before, after, "in-place rewrite must keep the same inode");
    }

    fn write_target(&self, content: &str, mode: u32) {
        let path = self.target_path();
        if let Err(err) = fs::remove_file(&path) {
            assert_eq!(
                err.kind(),
                io::ErrorKind::NotFound,
                "remove prior target file"
            );
        }
        fs::write(&path, content).expect("write target file");
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("chmod target file");
    }

    fn write_default_secrets(&self) {
        self.write_key(&format!("{FAKE_KEY}\n"), 0o600);
        self.write_target(
            &format!(
                "# synthetic target fixture\nTEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"
            ),
            0o600,
        );
    }

    fn write_config(&self, text: &str) -> PathBuf {
        let path = self.config_path();
        fs::write(&path, text).expect("write config file");
        path
    }

    fn load(&self, config_text: &str) -> Result<Option<Settings>, SettingsError> {
        let path = self.write_config(config_text);
        load_settings(&path, &self.home)
    }

    fn load_client(&self, endpoint: &str, inbound: bool) -> Client {
        let cfg = base_config(endpoint, inbound);
        let settings: Settings = self
            .load(&cfg)
            .expect("valid test config")
            .expect("teams section present");
        Client::new(settings)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn base_config(endpoint: &str, inbound: bool) -> String {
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
    if inbound {
        let _ = writeln!(text, "allowed_user_ids = user-owner-001");
        let _ = writeln!(text, "list_tool = {LIST_TOOL}");
        let _ = writeln!(text, "self_marker = {SELF_MARKER}");
    }
    let _ = writeln!(text, "poll_secs = 45");
    let _ = writeln!(text, "scope = orchestrator");
    text
}

fn remove_key_line(config: &str, key: &str) -> String {
    let prefix = format!("{key} =");
    config
        .lines()
        .filter(|line| !line.trim_start().starts_with(&prefix))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn replace_key_line(config: &str, key: &str, value: &str) -> String {
    let prefix = format!("{key} =");
    config
        .lines()
        .map(|line| {
            if line.trim_start().starts_with(&prefix) {
                format!("{key} = {value}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn object_keys(value: &Value) -> BTreeSet<&str> {
    match value {
        Value::Obj(fields) => fields.iter().map(|(k, _)| k.as_str()).collect(),
        other => panic!("expected JSON object, got {other:?}"),
    }
}

fn fifty_max_items() -> Vec<Value> {
    let body_text = "\"\x01".repeat(10_000);
    assert_eq!(body_text.chars().count(), 20_000);
    (0..50)
        .map(|idx| {
            Value::obj([
                ("id", Value::str(format!("root-{idx:02}"))),
                ("createdDateTime", Value::str("2026-12-20T21:00:00Z")),
                ("body", Value::obj([("content", Value::str(&body_text))])),
            ])
        })
        .collect()
}

// ─── loopback fake gateway ───────────────────────────────────────────────

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    json: Option<Value>,
}

impl RecordedRequest {
    fn arguments(&self) -> Option<&Value> {
        self.json.as_ref()?.get("params")?.get("arguments")
    }

    fn inner_tool(&self) -> Option<&str> {
        self.arguments()?.get_str("tool")
    }

    fn inner_args(&self) -> Option<&Value> {
        self.arguments()?.get("args")
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

enum ScriptedReply {
    SseResult {
        text: String,
        chunked: bool,
        id_override: Option<i64>,
        is_error: bool,
    },
    JsonResult {
        text: String,
    },
    SseRpcError {
        code: i64,
        message: String,
        chunked: bool,
    },
    RawHttp {
        status: u16,
        reason: &'static str,
        content_type: &'static str,
        extra_headers: Vec<(String, String)>,
        body: Vec<u8>,
        chunked: bool,
    },
    DropAfterRead,
    OversizedSseChunked {
        chunks: usize,
        written: Arc<AtomicUsize>,
    },
    WithHook {
        hook: Box<dyn FnOnce() + Send>,
        reply: Box<Self>,
    },
}

fn reply_profile(account_id: &str, chunked: bool) -> ScriptedReply {
    let inner = Value::obj([
        ("id", Value::str(account_id)),
        ("displayName", Value::str("Synthetic User")),
        ("mail", Value::str("user@example.test")),
    ])
    .render();
    ScriptedReply::SseResult {
        text: inner,
        chunked,
        id_override: None,
        is_error: false,
    }
}

fn reply_list(
    items: Vec<Value>,
    truncated: bool,
    cursor: Option<&str>,
    chunked: bool,
) -> ScriptedReply {
    let fields = vec![
        ("items", Value::Arr(items)),
        ("truncated", Value::Bool(truncated)),
        ("cursor", cursor.map_or(Value::Null, Value::str)),
    ];
    ScriptedReply::SseResult {
        text: Value::obj(fields).render(),
        chunked,
        id_override: None,
        is_error: false,
    }
}

fn reply_send(created_id: &str, chunked: bool) -> ScriptedReply {
    let inner = Value::obj([
        ("id", Value::str(created_id)),
        ("createdDateTime", Value::str("2026-12-20T21:00:00Z")),
    ])
    .render();
    ScriptedReply::SseResult {
        text: inner,
        chunked,
        id_override: None,
        is_error: false,
    }
}

fn reply_tool_error(tool: &str, body: &str, is_error: bool, chunked: bool) -> ScriptedReply {
    ScriptedReply::SseResult {
        text: format!("Tool '{tool}' returned an error:\n{body}"),
        chunked,
        id_override: None,
        is_error,
    }
}

fn reply_plain_refusal(text: &str, chunked: bool) -> ScriptedReply {
    ScriptedReply::SseResult {
        text: text.to_owned(),
        chunked,
        id_override: None,
        is_error: false,
    }
}

fn reply_mismatched_id(text: &str) -> ScriptedReply {
    ScriptedReply::SseResult {
        text: text.to_owned(),
        chunked: false,
        id_override: Some(999),
        is_error: false,
    }
}

fn reply_401() -> ScriptedReply {
    ScriptedReply::RawHttp {
        status: 401,
        reason: "Unauthorized",
        content_type: "text/plain; charset=utf-8",
        extra_headers: Vec::new(),
        body: b"Unauthorized".to_vec(),
        chunked: false,
    }
}

fn reply_http_status(status: u16, reason: &'static str, body: &[u8]) -> ScriptedReply {
    ScriptedReply::RawHttp {
        status,
        reason,
        content_type: "text/plain; charset=utf-8",
        extra_headers: Vec::new(),
        body: body.to_vec(),
        chunked: false,
    }
}

fn rpc_result_json(id: i64, text: &str, is_error: bool) -> String {
    Value::obj([
        ("jsonrpc", Value::str("2.0")),
        ("id", Value::Num(id)),
        (
            "result",
            Value::obj([
                (
                    "_meta",
                    Value::obj([("fastmcp", Value::obj([("wrap_result", Value::Bool(true))]))]),
                ),
                (
                    "content",
                    Value::Arr(vec![Value::obj([
                        ("type", Value::str("text")),
                        ("text", Value::str(text)),
                    ])]),
                ),
                ("isError", Value::Bool(is_error)),
                (
                    "structuredContent",
                    Value::obj([("result", Value::str(text))]),
                ),
            ]),
        ),
    ])
    .render()
}

fn sse_envelope(id: i64, text: &str, is_error: bool) -> Vec<u8> {
    let payload = rpc_result_json(id, text, is_error);
    format!("event: message\ndata: {payload}\n\n").into_bytes()
}

fn sse_rpc_error(id: i64, code: i64, message: &str) -> Vec<u8> {
    let payload = Value::obj([
        ("jsonrpc", Value::str("2.0")),
        ("id", Value::Num(id)),
        (
            "error",
            Value::obj([("code", Value::Num(code)), ("message", Value::str(message))]),
        ),
    ])
    .render();
    format!("event: message\ndata: {payload}\n\n").into_bytes()
}

struct FakeGateway {
    endpoint: String,
    seen: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeGateway {
    fn start(replies: Vec<ScriptedReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback gateway");
        let port = listener.local_addr().expect("gateway addr").port();
        listener
            .set_nonblocking(true)
            .expect("nonblocking gateway listener");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let queue_bg = Arc::new(Mutex::new(VecDeque::from(replies)));
        let stop = Arc::new(AtomicBool::new(false));
        let seen_bg = Arc::clone(&seen);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).expect("blocking stream");
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        serve_one(stream, &seen_bg, &queue_bg);
                    }
                    Err(why) if why.kind() == std::io::ErrorKind::WouldBlock => {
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

    fn requests(&self) -> Vec<RecordedRequest> {
        self.seen.lock().expect("lock seen").clone()
    }

    fn tool_names(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .map(|r| r.inner_tool().expect("inner tool").to_owned())
            .collect()
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for FakeGateway {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn read_http_request(stream: &TcpStream) -> Option<RecordedRequest> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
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
    let body_bytes = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        read_chunked_body(&mut reader)?
    } else {
        let len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut buf = vec![0_u8; len];
        reader.read_exact(&mut buf).ok()?;
        buf
    };
    let body = String::from_utf8_lossy(&body_bytes);
    let parsed = json::parse(&body).ok();
    Some(RecordedRequest {
        method,
        path,
        headers,
        json: parsed,
    })
}

fn read_chunked_body<R: std::io::BufRead>(reader: &mut R) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line).ok()? == 0 {
            return None;
        }
        let hex = size_line.trim().split(';').next().unwrap_or("");
        let size = usize::from_str_radix(hex, 16).ok()?;
        if size == 0 {
            let mut trailer = String::new();
            let _ = reader.read_line(&mut trailer);
            break;
        }
        let mut chunk = vec![0_u8; size];
        reader.read_exact(&mut chunk).ok()?;
        out.extend_from_slice(&chunk);
        let mut crlf = [0_u8; 2];
        reader.read_exact(&mut crlf).ok()?;
    }
    Some(out)
}

fn write_chunked(stream: &mut TcpStream, body: &[u8]) {
    let chunk_size = if body.len() > 64 * 1024 { 4096 } else { 23 };
    for slice in body.chunks(chunk_size) {
        if write!(stream, "{:x}\r\n", slice.len()).is_err()
            || stream.write_all(slice).is_err()
            || stream.write_all(b"\r\n").is_err()
        {
            return;
        }
    }
    let _ = stream.write_all(b"0\r\n\r\n");
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    extra: &[(String, String)],
    body: &[u8],
    chunked: bool,
) {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nConnection: close\r\n"
    );
    for (name, val) in extra {
        let _ = write!(head, "{name}: {val}\r\n");
    }
    if chunked {
        head.push_str("Transfer-Encoding: chunked\r\n\r\n");
        if stream.write_all(head.as_bytes()).is_ok() {
            write_chunked(stream, body);
        }
    } else {
        let _ = write!(head, "Content-Length: {}\r\n\r\n", body.len());
        if stream.write_all(head.as_bytes()).is_ok() {
            let _ = stream.write_all(body);
        }
    }
    let _ = stream.flush();
}

fn dispatch_reply(stream: &mut TcpStream, req_id: i64, reply: ScriptedReply) {
    match reply {
        ScriptedReply::WithHook { hook, reply } => {
            hook();
            dispatch_reply(stream, req_id, *reply);
        }
        ScriptedReply::SseResult {
            text,
            chunked,
            id_override,
            is_error,
        } => {
            let body = sse_envelope(id_override.unwrap_or(req_id), &text, is_error);
            write_http_response(stream, 200, "OK", "text/event-stream", &[], &body, chunked);
        }
        ScriptedReply::JsonResult { text } => {
            let body = rpc_result_json(req_id, &text, false).into_bytes();
            write_http_response(stream, 200, "OK", "application/json", &[], &body, false);
        }
        ScriptedReply::SseRpcError {
            code,
            message,
            chunked,
        } => {
            let body = sse_rpc_error(req_id, code, &message);
            write_http_response(stream, 200, "OK", "text/event-stream", &[], &body, chunked);
        }
        ScriptedReply::RawHttp {
            status,
            reason,
            content_type,
            extra_headers,
            body,
            chunked,
        } => {
            write_http_response(
                stream,
                status,
                reason,
                content_type,
                &extra_headers,
                &body,
                chunked,
            );
        }
        ScriptedReply::DropAfterRead => {}
        ScriptedReply::OversizedSseChunked { chunks, written } => {
            let head = concat!(
                "HTTP/1.1 200 OK\r\n",
                "Content-Type: text/event-stream\r\n",
                "Transfer-Encoding: chunked\r\n",
                "Connection: close\r\n\r\n"
            );
            let prefix = format!(
                "event: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":{req_id},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\""
            );
            let prefix_frame = format!("{:x}\r\n{prefix}\r\n", prefix.len());
            if stream.write_all(head.as_bytes()).is_err()
                || stream.write_all(prefix_frame.as_bytes()).is_err()
            {
                return;
            }
            let block = "x".repeat(STREAM_CHUNK_BYTES);
            let frame = format!("{:x}\r\n{block}\r\n", block.len());
            for _ in 0..chunks {
                if stream.write_all(frame.as_bytes()).is_err() {
                    break;
                }
                written.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

fn serve_one(
    mut stream: TcpStream,
    seen: &Mutex<Vec<RecordedRequest>>,
    replies: &Mutex<VecDeque<ScriptedReply>>,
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
    seen.lock().expect("record request").push(req);
    if let Some(reply) = replies.lock().expect("pop reply").pop_front() {
        dispatch_reply(&mut stream, req_id, reply);
    }
}

fn closed_loopback_endpoint() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().expect("ephemeral addr").port();
    drop(listener);
    format!("http://127.0.0.1:{port}/mcp")
}

// ─── Group A: AT17 — settings, target file, key custody ──────────────────

#[test]
fn absent_teams_section_returns_none() {
    let scratch = Scratch::new("absent");
    let loaded = scratch
        .load("[workspace]\nmain = lead\n")
        .expect("config without [teams] must succeed");
    assert!(
        loaded.is_none(),
        "absent [teams] must be default off (None)"
    );
}

#[test]
fn target_file_parser_accepts_strict_two_keys_and_refuses_hostile_shapes() {
    let valid = format!(
        "# leading comment\n\nTEAMS_TEAM_ID={FAKE_TEAM}\n# middle comment\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"
    );
    assert_eq!(
        parse_target(&valid),
        Some((FAKE_TEAM.to_owned(), FAKE_CHANNEL.to_owned()))
    );
    let reversed = format!("TEAMS_CHANNEL_ID={FAKE_CHANNEL}\nTEAMS_TEAM_ID={FAKE_TEAM}\n");
    assert_eq!(
        parse_target(&reversed),
        Some((FAKE_TEAM.to_owned(), FAKE_CHANNEL.to_owned()))
    );
    for bad in [
        "",
        "# comments only\n",
        &format!("TEAMS_TEAM_ID={FAKE_TEAM}\n"),
        &format!("TEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"),
        &format!(
            "TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"
        ),
        &format!(
            "TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"
        ),
        &format!("TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\nEXTRA=1\n"),
        &format!("TEAMS_TEAM_ID=\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"),
        &format!("TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID=\n"),
        &format!("TEAMS_TEAM_ID={FAKE_TEAM}\x00x\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"),
        &format!("TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\x1b[31m\n"),
        &format!(
            "TEAMS_TEAM_ID={FAKE_TEAM}\nnot-a-key-value-line\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"
        ),
    ] {
        assert!(
            parse_target(bad).is_none(),
            "hostile target file must be refused: {bad:?}"
        );
    }
}

#[test]
fn config_refuses_missing_required_keys_legacy_chat_id_and_unknown_keys() {
    let scratch = Scratch::new("missing");
    scratch.write_default_secrets();
    let full = base_config("https://gateway.example.test/mcp", true);
    assert!(scratch.load(&full).expect("valid config").is_some());

    for required in [
        "endpoint",
        "key_file",
        "target_file",
        "account_id",
        "call_tool",
        "tool_arg",
        "args_arg",
        "profile_tool",
        "send_tool",
        "list_tool",
        "self_marker",
    ] {
        let stripped = remove_key_line(&full, required);
        assert!(
            scratch.load(&stripped).is_err(),
            "missing required key `{required}` must be refused"
        );
    }

    let with_chat_id = format!("{full}chat_id = legacy-chat-id\n");
    assert!(
        scratch.load(&with_chat_id).is_err(),
        "removed chat_id key must be refused under §7.2"
    );

    let with_unknown = format!("{full}surprise_key = yes\n");
    assert!(
        scratch.load(&with_unknown).is_err(),
        "unknown key in [teams] must be refused"
    );

    let without_optional = remove_key_line(
        &remove_key_line(&remove_key_line(&full, "query_arg"), "context_arg"),
        "poll_secs",
    );
    assert!(
        scratch
            .load(&without_optional)
            .expect("query_arg, context_arg and poll_secs are optional")
            .is_some()
    );
}

#[test]
fn config_refuses_duplicates_second_section_collisions_and_non_https() {
    let scratch = Scratch::new("grammar");
    scratch.write_default_secrets();
    let full = base_config("https://gateway.example.test/mcp", true);
    let cfg_path = scratch.config_path();

    let dup_same = format!("{full}poll_secs = 60\n");
    let err = scratch
        .load(&dup_same)
        .expect_err("duplicate key in section");
    assert!(
        err.to_string()
            .contains(&format!("{}:", cfg_path.display())),
        "refusal should cite file:line: {err}"
    );

    let second_section = format!("{full}\n[workspace]\nmain = lead\n\n[teams]\n");
    assert!(
        scratch.load(&second_section).is_err(),
        "a second [teams] section header must be refused"
    );

    for (key, value) in [
        ("args_arg", "tool"),
        ("query_arg", "tool"),
        ("query_arg", "args"),
        ("context_arg", "tool"),
        ("context_arg", "args"),
        ("context_arg", "query_note"),
        ("send_tool", PROFILE_TOOL),
        ("list_tool", SEND_TOOL),
        ("call_tool", PROFILE_TOOL),
        ("call_tool", LIST_TOOL),
        ("call_tool", SEND_TOOL),
        ("poll_secs", "29"),
        ("poll_secs", "301"),
        ("poll_secs", "fast"),
        ("enabled", "maybe"),
        ("scope", "everything"),
        ("endpoint", "http://gateway.example.test/mcp"),
        ("endpoint", "http://localhost:8080/mcp"),
        ("endpoint", "https://user:pass@gateway.example.test/mcp"),
        ("endpoint", r#""https://gateway.example.test/mcp#frag""#),
    ] {
        let bad = replace_key_line(&full, key, value);
        assert!(
            scratch.load(&bad).is_err(),
            "bad `{key} = {value}` must be refused"
        );
    }

    for boundary in ["30", "300"] {
        let ok = replace_key_line(&full, "poll_secs", boundary);
        assert!(
            scratch
                .load(&ok)
                .expect("valid poll_secs boundary")
                .is_some(),
            "poll_secs = {boundary} must be accepted"
        );
    }
}

#[test]
fn key_and_target_custody_refuse_insecure_modes_symlinks_dirs_and_bad_keys() {
    let scratch = Scratch::new("custody");
    let cfg = base_config("https://gateway.example.test/mcp", true);

    for mode in [0o644_u32, 0o640, 0o604, 0o700, 0o200] {
        scratch.write_default_secrets();
        scratch.write_key(&format!("{FAKE_KEY}\n"), mode);
        assert!(
            scratch.load(&cfg).is_err(),
            "key file mode {mode:04o} must be refused (exact 0400 or 0600 required)"
        );
    }

    for mode in [0o644_u32, 0o640, 0o604, 0o700, 0o400, 0o200] {
        scratch.write_default_secrets();
        scratch.write_target(
            &format!("TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"),
            mode,
        );
        assert!(
            scratch.load(&cfg).is_err(),
            "target file mode {mode:04o} must be refused (exact 0600 required)"
        );
    }

    // CRLF and bare key without trailing newline are accepted; interior controls refused.
    for ok_key in [format!("{FAKE_KEY}\r\n"), FAKE_KEY.to_owned()] {
        scratch.write_default_secrets();
        scratch.write_key(&ok_key, 0o600);
        assert!(
            scratch.load(&cfg).expect("valid key ending").is_some(),
            "key ending {ok_key:?} must be accepted"
        );
    }
    for bad_key in [
        "",
        "   \n\t\n",
        "line1\nline2\n",
        "bad\x00key\n",
        "bad\rkey\n",
    ] {
        scratch.write_default_secrets();
        scratch.write_key(bad_key, 0o600);
        assert!(
            scratch.load(&cfg).is_err(),
            "malformed key {bad_key:?} must be refused"
        );
    }

    scratch.write_default_secrets();
    fs::remove_file(scratch.key_path()).expect("remove key");
    fs::create_dir(scratch.key_path()).expect("dir at key path");
    assert!(
        scratch.load(&cfg).is_err(),
        "directory key path must be refused"
    );
    fs::remove_dir(scratch.key_path()).expect("remove key dir");

    scratch.write_default_secrets();
    let real_key = scratch.home.join("real.key");
    fs::write(&real_key, format!("{FAKE_KEY}\n")).expect("write real key");
    fs::set_permissions(&real_key, fs::Permissions::from_mode(0o600)).expect("chmod real key");
    fs::remove_file(scratch.key_path()).expect("remove key");
    symlink(&real_key, scratch.key_path()).expect("symlink key");
    assert!(
        scratch.load(&cfg).is_err(),
        "symlink key file must be refused"
    );

    scratch.write_default_secrets();
    let real_target = scratch.home.join("real.env");
    fs::write(
        &real_target,
        format!("TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"),
    )
    .expect("write real target");
    fs::set_permissions(&real_target, fs::Permissions::from_mode(0o600))
        .expect("chmod real target");
    fs::remove_file(scratch.target_path()).expect("remove target");
    symlink(&real_target, scratch.target_path()).expect("symlink target");
    assert!(
        scratch.load(&cfg).is_err(),
        "symlink target file must be refused"
    );
}

#[test]
fn key_file_at_0400_is_accepted_and_completes_profile_check() {
    let scratch = Scratch::new("key-0400");
    scratch.write_default_secrets();
    scratch.write_key(&format!("{FAKE_KEY}\n"), 0o400);
    let fake = FakeGateway::start(vec![reply_profile(FAKE_ACCOUNT, false)]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    client
        .check_account()
        .expect("0400 key file must load and pass live profile check");
    assert_eq!(fake.tool_names(), vec![PROFILE_TOOL]);
    assert_eq!(fake.requests()[0].header("x-api-key"), Some(FAKE_KEY));
}

// ─── Group B: Envelope & SSE reader + 32 MiB cap ─────────────────────────

#[test]
fn read_envelope_accepts_t0a_crlf_max_page_and_refuses_over_cap() {
    let ok_sse = sse_envelope(1, r#"{"id":"msg-1"}"#, false);
    assert_eq!(
        read_envelope(&ok_sse, true),
        Ok(r#"{"id":"msg-1"}"#.to_owned())
    );

    let json_only = rpc_result_json(1, r#"{"id":"ok"}"#, false);
    assert_eq!(
        read_envelope(json_only.as_bytes(), false),
        Ok(r#"{"id":"ok"}"#.to_owned())
    );

    let crlf_sse = format!("event: message\r\ndata: {json_only}\r\n\r\n");
    assert_eq!(
        read_envelope(crlf_sse.as_bytes(), true),
        Ok(r#"{"id":"ok"}"#.to_owned())
    );

    let no_space_sse = format!("event:message\ndata:{json_only}\n\n");
    assert_eq!(
        read_envelope(no_space_sse.as_bytes(), true),
        Ok(r#"{"id":"ok"}"#.to_owned())
    );

    let ok_is_error_true = sse_envelope(1, "Tool 'x' returned an error:\nnot_found", true);
    assert_eq!(
        read_envelope(&ok_is_error_true, true),
        Ok("Tool 'x' returned an error:\nnot_found".to_owned())
    );

    let no_structured =
        r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"plain"}]}}"#;
    assert_eq!(
        read_envelope(no_structured.as_bytes(), false),
        Ok("plain".to_owned())
    );

    let rpc_err = sse_rpc_error(1, -32603, "internal error");
    assert_eq!(read_envelope(&rpc_err, true), Err(FailureKind::Rpc));

    // Legitimate maximum 50x20000 worst-case ensure_ascii page (~28 MB, <32 MiB) must parse:
    // each non-BMP surrogate pair `\ud83d\ude00` is 12 bytes in the inner JSON and 14 bytes
    // once escaped inside both `content[0].text` and `structuredContent.result`.
    let surrogate_body = r"\ud83d\ude00".repeat(20_000);
    let mut max_inner = String::from(r#"{"items":["#);
    for idx in 0..50 {
        if idx > 0 {
            max_inner.push(',');
        }
        let _ = write!(
            max_inner,
            r#"{{"id":"root-{idx:02}","body":{{"content":"{surrogate_body}"}}}}"#
        );
    }
    max_inner.push_str(r#"],"truncated":false,"cursor":null}"#);
    let max_sse = sse_envelope(1, &max_inner, false);
    assert!(
        max_sse.len() >= 28_000_000 && max_sse.len() < RESPONSE_CAP,
        "worst-case max-page SSE must reach ~28 MB and fit in 32 MiB: {}",
        max_sse.len()
    );
    assert_eq!(read_envelope(&max_sse, true), Ok(max_inner));

    let over_cap = vec![b'a'; RESPONSE_CAP + 1];
    assert_eq!(
        read_envelope(&over_cap, true),
        Err(FailureKind::TooLarge),
        "one byte over 32 MiB cap must fail TooLarge"
    );
}

#[test]
fn read_envelope_refuses_hostile_sse_and_jsonrpc_shapes() {
    let json_only = rpc_result_json(1, r#"{"id":"ok"}"#, false);
    let wrong_id = sse_envelope(2, r#"{"id":"msg-1"}"#, false);
    assert_eq!(read_envelope(&wrong_id, true), Err(FailureKind::Malformed));

    let no_blank_end = format!("event: message\ndata: {json_only}\n");
    let two_data = format!("event: message\ndata: {json_only}\ndata: {json_only}\n\n");
    let two_events =
        format!("event: message\ndata: {json_only}\n\nevent: message\ndata: {json_only}\n\n");
    let wrong_event = format!("event: ping\ndata: {json_only}\n\n");
    let missing_event = format!("data: {json_only}\n\n");
    let extra_id_field = format!("id: 7\nevent: message\ndata: {json_only}\n\n");
    let extra_retry_field = format!("retry: 1000\nevent: message\ndata: {json_only}\n\n");
    let deep_json = format!(
        "event: message\ndata: {}{}{}\n\n",
        "{\"a\":".repeat(200),
        "1",
        "}".repeat(200)
    );

    for bad in [
        no_blank_end.as_bytes(),
        two_data.as_bytes(),
        two_events.as_bytes(),
        wrong_event.as_bytes(),
        missing_event.as_bytes(),
        extra_id_field.as_bytes(),
        extra_retry_field.as_bytes(),
        deep_json.as_bytes(),
        b"event: message\ndata: not-json\n\n",
        b"event: message\ndata: {\"jsonrpc\":\"1.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"x\"}]}}\n\n",
        b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[]}}\n\n",
        b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"a\"},{\"type\":\"text\",\"text\":\"b\"}]}}\n\n",
        b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"image\",\"text\":\"a\"}]}}\n\n",
        b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"a\"}],\"structuredContent\":{\"result\":\"b\"}}}\n\n",
        b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"a\"}]},\"error\":{\"code\":-1,\"message\":\"x\"}}\n\n",
        b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"a\"}]}}\n\n",
        b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"a\"}]},\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"a\"}]}}\n\n",
        b"\xff\xfe\xfd",
    ] {
        assert_eq!(
            read_envelope(bad, true),
            Err(FailureKind::Malformed),
            "hostile SSE/JSON-RPC body must fail Malformed: {:?}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn chunked_http11_sse_json_content_type_and_large_50_item_page_round_trip() {
    let scratch = Scratch::new("chunked");
    scratch.write_default_secrets();
    let fifty_items = fifty_max_items();
    let next_cursor = format!(
        "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages?$skiptoken=p2"
    );
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, true),
        reply_list(fifty_items.clone(), true, Some(&next_cursor), true),
        ScriptedReply::JsonResult {
            text: Value::obj([("id", Value::str("created-json-200"))]).render(),
        },
        ScriptedReply::RawHttp {
            status: 200,
            reason: "OK",
            content_type: "text/html; charset=utf-8",
            extra_headers: Vec::new(),
            body: b"<html>proxy page</html>".to_vec(),
            chunked: false,
        },
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    let page: Page = client
        .list(None)
        .expect("50-item max-text >10 MiB chunked SSE list");
    assert_eq!(page.items.len(), 50);
    assert_eq!(page.items, fifty_items);
    assert!(page.truncated);
    assert_eq!(page.cursor.as_deref(), Some(next_cursor.as_str()));

    let created = client
        .send("bridge post text")
        .expect("application/json send");
    assert_eq!(created, "created-json-200");

    let bad_ct = client.send("html reply").expect_err("text/html must fail");
    assert_eq!(bad_ct.kind, FailureKind::Malformed);
    assert_eq!(bad_ct.phase, Op::Send);
    assert!(!bad_ct.is_not_sent());

    let seen = fake.requests();
    assert_eq!(seen.len(), 4);
    for req in &seen {
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/mcp");
        assert_eq!(req.header("x-api-key"), Some(FAKE_KEY));
        let accept = req.header("accept").unwrap_or("");
        assert!(accept.contains("application/json") && accept.contains("text/event-stream"));
        assert_eq!(
            req.json.as_ref().and_then(|v| v.get_str("method")),
            Some("tools/call")
        );
    }
}

#[test]
fn inconsistent_list_page_truncated_cursor_and_items_shapes_fail_malformed() {
    let scratch = Scratch::new("page-shape");
    scratch.write_default_secrets();
    let valid_cursor = format!(
        "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages?$skiptoken=p2"
    );
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_list(vec![], true, None, false),
        ScriptedReply::SseResult {
            text: Value::obj([
                ("items", Value::Arr(vec![])),
                ("truncated", Value::Bool(true)),
            ])
            .render(),
            chunked: false,
            id_override: None,
            is_error: false,
        },
        reply_list(vec![], true, Some(""), false),
        reply_list(vec![], false, Some(&valid_cursor), false),
        ScriptedReply::SseResult {
            text: Value::obj([
                ("items", Value::Obj(vec![])),
                ("truncated", Value::Bool(false)),
            ])
            .render(),
            chunked: false,
            id_override: None,
            is_error: false,
        },
        ScriptedReply::SseResult {
            text: Value::obj([
                ("items", Value::Arr(vec![])),
                ("truncated", Value::Bool(false)),
            ])
            .render(),
            chunked: false,
            id_override: None,
            is_error: false,
        },
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    for label in [
        "truncated=true with null cursor",
        "truncated=true with absent cursor",
        "truncated=true with empty cursor",
        "truncated=false with cursor present",
        "items not an array",
    ] {
        let err = client.list(None).expect_err(label);
        assert_eq!(err.kind, FailureKind::Malformed, "{label}");
        assert_eq!(err.phase, Op::List, "{label}");
    }

    let ok_absent = client
        .list(None)
        .expect("truncated=false with absent cursor is valid");
    assert!(!ok_absent.truncated);
    assert!(ok_absent.cursor.is_none());
}

// ─── Group C: AT11 — T-single-id, exact arg sets, cursors, outbound-only ─

#[test]
fn t_single_id_pins_exact_wrapper_and_inner_arg_key_sets_and_clean_context() {
    let scratch = Scratch::new("singleid");
    scratch.write_default_secrets();
    let valid_cursor = format!(
        "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages?$skiptoken=p2"
    );
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_list(vec![], true, Some(&valid_cursor), false),
        reply_list(vec![], false, None, false),
        reply_send("created-root-300", false),
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    let first = client.list(None).expect("page 1");
    let second = client.list(first.cursor.as_deref()).expect("page 2");
    assert!(!second.truncated);

    let hostile_body = format!(
        r#"{{"team_id":"{OTHER_TEAM}","channel_id":"{OTHER_CHANNEL}","chat_id":"48:notes","tool":"evil_tool"}}"#
    );
    assert_eq!(
        client.send(&hostile_body).expect("send"),
        "created-root-300"
    );

    let seen = fake.requests();
    assert_eq!(
        fake.tool_names(),
        vec![PROFILE_TOOL, LIST_TOOL, LIST_TOOL, SEND_TOOL]
    );
    let want_wrapper = BTreeSet::from(["args", "call_note", "query_note", "tool"]);
    for req in &seen {
        let params = req
            .json
            .as_ref()
            .and_then(|v| v.get("params"))
            .expect("params");
        assert_eq!(params.get_str("name"), Some(CALL_TOOL));
        let arguments = params.get("arguments").expect("arguments");
        assert_eq!(object_keys(arguments), want_wrapper);
        let query_text = arguments.get_str("query_note").unwrap_or("");
        let ctx_text = arguments.get_str("call_note").unwrap_or("");
        assert!(!query_text.trim().is_empty() && !ctx_text.trim().is_empty());
        for secret in [
            FAKE_TEAM,
            FAKE_CHANNEL,
            FAKE_ACCOUNT,
            FAKE_KEY,
            fake.endpoint.as_str(),
        ] {
            assert!(!query_text.contains(secret), "query_arg leaks {secret}");
            assert!(!ctx_text.contains(secret), "context_arg leaks {secret}");
        }
    }

    assert_eq!(
        object_keys(seen[0].inner_args().expect("profile")),
        BTreeSet::new()
    );

    let p1 = seen[1].inner_args().expect("list page 1");
    assert_eq!(
        object_keys(p1),
        BTreeSet::from(["channel_id", "team_id", "top"])
    );
    assert_eq!(p1.get_str("team_id"), Some(FAKE_TEAM));
    assert_eq!(p1.get_str("channel_id"), Some(FAKE_CHANNEL));
    assert_eq!(p1.get("top"), Some(&Value::Num(10)));

    let p2 = seen[2].inner_args().expect("list page 2");
    assert_eq!(
        object_keys(p2),
        BTreeSet::from(["channel_id", "cursor", "team_id", "top"])
    );
    assert_eq!(p2.get("top"), Some(&Value::Num(10)));
    assert_eq!(p2.get_str("cursor"), Some(valid_cursor.as_str()));

    let send_inner = seen[3].inner_args().expect("send args");
    assert_eq!(
        object_keys(send_inner),
        BTreeSet::from(["channel_id", "content", "content_type", "team_id"])
    );
    assert_eq!(send_inner.get_str("team_id"), Some(FAKE_TEAM));
    assert_eq!(send_inner.get_str("channel_id"), Some(FAKE_CHANNEL));
    assert_eq!(send_inner.get_str("content"), Some(hostile_body.as_str()));
    assert_eq!(send_inner.get_str("content_type"), Some("text"));
}

#[test]
fn custom_wrapper_arg_names_and_omitted_optional_args_work_on_wire() {
    let scratch = Scratch::new("custom-args");
    scratch.write_default_secrets();
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_send("custom-post-1", false),
    ]);
    let cfg = remove_key_line(
        &remove_key_line(
            &replace_key_line(
                &replace_key_line(
                    &base_config(&fake.endpoint, false),
                    "tool_arg",
                    "inner_name",
                ),
                "args_arg",
                "payload",
            ),
            "query_arg",
        ),
        "context_arg",
    );
    let settings = scratch.load(&cfg).expect("load").expect("some");
    let mut client = Client::new(settings);
    assert_eq!(client.send("hello custom").expect("send"), "custom-post-1");

    let seen = fake.requests();
    assert_eq!(seen.len(), 2);
    let send_args = seen[1].arguments().expect("wrapper arguments");
    assert_eq!(
        object_keys(send_args),
        BTreeSet::from(["inner_name", "payload"])
    );
    assert_eq!(send_args.get_str("inner_name"), Some(SEND_TOOL));
    let payload = send_args.get("payload").expect("custom args_arg payload");
    assert_eq!(
        object_keys(payload),
        BTreeSet::from(["channel_id", "content", "content_type", "team_id"])
    );
    assert_eq!(payload.get_str("team_id"), Some(FAKE_TEAM));
    assert_eq!(payload.get_str("channel_id"), Some(FAKE_CHANNEL));
}

#[test]
fn hostile_cursors_incl_dots_encoded_dots_dups_and_tails_refuse_preflight() {
    let scratch = Scratch::new("cursors");
    scratch.write_default_secrets();
    let fake = FakeGateway::start(vec![]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    let oversize_query = "a".repeat(4097);
    let hostile = [
        format!(
            "https://graph.example.test/v1.0/teams/{OTHER_TEAM}/channels/{FAKE_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{OTHER_CHANNEL}/messages"
        ),
        format!(
            "http://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages?x=1\r\nEvil: 1"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages?x=\x00"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages?q={oversize_query}"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/extra/channels/{FAKE_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}%2Fextra/channels/{FAKE_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}%5Cextra/channels/{FAKE_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}%00/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}%0A/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}%zz/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}%3/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages/../../../../teams/{OTHER_TEAM}/channels/{OTHER_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages/%2e%2e/%2e%2e/%2e%2e/%2e%2e/teams/{OTHER_TEAM}/channels/{OTHER_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages/./x"
        ),
        format!(
            "https://graph.example.test/v1.0//teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{OTHER_TEAM}/channels/{OTHER_CHANNEL}/messages/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages/teams/{OTHER_TEAM}/channels/{OTHER_CHANNEL}/messages"
        ),
        format!("https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}"),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/members"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}x/channels/{FAKE_CHANNEL}/messages"
        ),
        format!(
            "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}x/messages"
        ),
    ];
    for cursor in &hostile {
        let err = client
            .list(Some(cursor))
            .expect_err("hostile cursor must be refused");
        assert_eq!(err.kind, FailureKind::HostileCursor, "cursor: {cursor}");
        assert_eq!(err.phase, Op::Preflight, "cursor: {cursor}");
        assert!(err.is_not_sent());
        assert_eq!(err.halt_for(), Some(Halt::Target));
    }
    assert!(
        fake.requests().is_empty(),
        "hostile cursor must never trigger profile or list call"
    );
}

#[test]
fn encoded_cursors_pass_verbatim_and_other_host_hits_connector() {
    let scratch = Scratch::new("cursors-ok");
    scratch.write_default_secrets();
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_list(vec![], false, None, false),
        reply_list(vec![], false, None, false),
        reply_list(vec![], false, None, false),
        reply_tool_error(
            LIST_TOOL,
            "invalid_argument cursor origin mismatch",
            false,
            false,
        ),
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    let upper_chan = FAKE_CHANNEL.replace(':', "%3A").replace('@', "%40");
    let lower_chan = FAKE_CHANNEL.replace(':', "%3a").replace('@', "%40");
    let enc_team = FAKE_TEAM.replacen('-', "%2D", 1).replace('-', "%2d");
    let cursor_upper = format!(
        "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{upper_chan}/messages?$skiptoken=u"
    );
    let cursor_lower = format!(
        "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{lower_chan}/messages?$skiptoken=l"
    );
    let cursor_team = format!(
        "https://graph.example.test/v1.0/teams/{enc_team}/channels/{lower_chan}/messages?$skiptoken=t"
    );
    let other_host = format!(
        "https://other-origin.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages"
    );

    assert!(client.list(Some(&cursor_upper)).is_ok());
    assert!(client.list(Some(&cursor_lower)).is_ok());
    assert!(client.list(Some(&cursor_team)).is_ok());

    let seen_before = fake.requests();
    assert_eq!(
        seen_before[1]
            .inner_args()
            .and_then(|a| a.get_str("cursor")),
        Some(cursor_upper.as_str()),
        "forwarded cursor must stay byte-equal"
    );
    assert_eq!(
        seen_before[2]
            .inner_args()
            .and_then(|a| a.get_str("cursor")),
        Some(cursor_lower.as_str()),
        "forwarded lowercase-hex cursor must stay byte-equal"
    );
    assert_eq!(
        seen_before[3]
            .inner_args()
            .and_then(|a| a.get_str("cursor")),
        Some(cursor_team.as_str()),
        "forwarded encoded-team cursor must stay byte-equal"
    );

    let late_dot = format!(
        "https://graph.example.test/v1.0/teams/{FAKE_TEAM}/channels/{FAKE_CHANNEL}/messages/../../channels/{OTHER_CHANNEL}/messages"
    );
    let dot_err = client
        .list(Some(&late_dot))
        .expect_err("dot traversal after scan");
    assert_eq!(dot_err.kind, FailureKind::HostileCursor);
    assert_eq!(dot_err.phase, Op::Preflight);
    assert_eq!(fake.requests().len(), 4, "no call made for dot cursor");

    let host_err = client
        .list(Some(&other_host))
        .expect_err("other-host cursor hits connector");
    assert_eq!(host_err.kind, FailureKind::InvalidArgument);
    assert_eq!(host_err.phase, Op::List);
    assert!(host_err.is_not_sent());
    assert_eq!(host_err.halt_for(), Some(Halt::Target));
    assert_eq!(fake.requests().len(), 5);
}

#[test]
fn outbound_only_mode_incl_empty_allowlist_refuses_list_with_zero_calls() {
    let scratch = Scratch::new("outbound");
    scratch.write_default_secrets();
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_send("outbound-post-1", false),
    ]);
    let cfg = format!("{}allowed_user_ids =\n", base_config(&fake.endpoint, false));
    let settings = scratch
        .load(&cfg)
        .expect("empty allowed_user_ids is valid outbound-only")
        .expect("some");
    let mut client = Client::new(settings);

    let err = client
        .list(None)
        .expect_err("outbound-only mode must refuse list");
    assert_eq!(err.kind, FailureKind::OutboundOnly);
    assert_eq!(err.phase, Op::Preflight);
    assert!(err.is_not_sent());
    assert_eq!(err.halt_for(), None);
    assert!(
        fake.requests().is_empty(),
        "outbound-only list refusal must make zero wire calls"
    );

    assert_eq!(
        client.send("hello outbound").expect("send"),
        "outbound-post-1"
    );
    assert_eq!(fake.tool_names(), vec![PROFILE_TOOL, SEND_TOOL]);
}

// ─── Group D: AT14 — §2.9 classification, certainty, rate limit ──────────

#[test]
fn classifier_pins_pre_dispatch_and_graph_refused_not_sent_classes() {
    let scratch = Scratch::new("not-sent");
    scratch.write_default_secrets();
    let mut fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_401(),
        reply_tool_error(SEND_TOOL, "credential_missing no grant", false, false),
        reply_tool_error(SEND_TOOL, "upstream_auth_failed expired", false, false),
        reply_tool_error(SEND_TOOL, "not_found channel missing", false, false),
        reply_tool_error(SEND_TOOL, "permission_denied forbidden", false, false),
        reply_tool_error(
            SEND_TOOL,
            "rate_limited Slow down. Retry after 7200 seconds.",
            false,
            false,
        ),
        reply_tool_error(
            SEND_TOOL,
            "rate_limited Too fast. Retry after 120000 seconds.",
            false,
            false,
        ),
        reply_tool_error(SEND_TOOL, "rate_limited Busy now.", false, false),
        reply_tool_error(
            SEND_TOOL,
            "rate_limited Retry after 0 seconds.",
            false,
            false,
        ),
        reply_tool_error(
            SEND_TOOL,
            "rate_limited Retry after soon seconds.",
            false,
            false,
        ),
        reply_tool_error(SEND_TOOL, "invalid_argument body too long", false, false),
        reply_tool_error(LIST_TOOL, "invalid_argument bad top", false, false),
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    let expected_send = [
        (FailureKind::Auth, Some(Halt::Auth)),
        (FailureKind::Auth, Some(Halt::Auth)),
        (FailureKind::Auth, Some(Halt::Auth)),
        (FailureKind::Target, Some(Halt::Target)),
        (FailureKind::Target, Some(Halt::Target)),
        (FailureKind::RateLimited(7200), Some(Halt::Rate(7200))),
        (FailureKind::RateLimited(86_400), Some(Halt::Rate(86_400))),
        (FailureKind::RateLimited(60), Some(Halt::Rate(60))),
        (FailureKind::RateLimited(60), Some(Halt::Rate(60))),
        (FailureKind::RateLimited(60), Some(Halt::Rate(60))),
        (FailureKind::InvalidArgument, None),
    ];
    for (want_kind, want_halt) in expected_send {
        let err: Failure = client.send("probe").expect_err("classified failure");
        assert_eq!(err.kind, want_kind);
        assert_eq!(err.phase, Op::Send);
        assert!(err.is_not_sent(), "{want_kind:?} must be proven not-sent");
        assert_eq!(err.halt_for(), want_halt);
    }

    let list_inv = client.list(None).expect_err("invalid_argument on list");
    assert_eq!(list_inv.kind, FailureKind::InvalidArgument);
    assert_eq!(list_inv.phase, Op::List);
    assert!(list_inv.is_not_sent());
    assert_eq!(list_inv.halt_for(), Some(Halt::Target));

    // Closed port: ureq raises Io(ConnectionRefused) only in the connect loop, which maps
    // to FailureKind::Connect (proven not-sent) on both cold Profile and warm Send phases.
    let closed = closed_loopback_endpoint();
    let mut cold = scratch.load_client(&closed, true);
    let cold_err = cold.send("cold-closed").expect_err("cold closed connect");
    assert_eq!(cold_err.kind, FailureKind::Connect);
    assert_eq!(cold_err.phase, Op::Profile);
    assert!(cold_err.is_not_sent());
    assert_eq!(cold_err.halt_for(), None);

    fake.shutdown();
    let warm_err = client.send("warm-closed").expect_err("warm closed connect");
    assert_eq!(warm_err.kind, FailureKind::Connect);
    assert_eq!(warm_err.phase, Op::Send);
    assert!(warm_err.is_not_sent());
    assert_eq!(warm_err.halt_for(), None);
}

#[test]
fn classifier_pins_ambiguous_http_rpc_transport_and_32mib_cap() {
    let scratch = Scratch::new("ambig");
    scratch.write_default_secrets();
    let written = Arc::new(AtomicUsize::new(0));
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        ScriptedReply::SseRpcError {
            code: -32603,
            message: "internal server error".to_owned(),
            chunked: false,
        },
        reply_http_status(500, "Internal Server Error", b"boom"),
        reply_http_status(503, "Service Unavailable", b"down"),
        reply_http_status(400, "Bad Request", b"bad"),
        reply_http_status(403, "Forbidden", b"no"),
        reply_http_status(429, "Too Many Requests", b"slow"),
        ScriptedReply::RawHttp {
            status: 302,
            reason: "Found",
            content_type: "text/plain",
            extra_headers: vec![(
                "Location".to_owned(),
                "http://127.0.0.1:9/elsewhere".to_owned(),
            )],
            body: Vec::new(),
            chunked: false,
        },
        reply_tool_error(SEND_TOOL, "upstream_error 502 from graph", false, false),
        ScriptedReply::DropAfterRead,
        ScriptedReply::SseResult {
            text: r#"{"id":""}"#.to_owned(),
            chunked: false,
            id_override: None,
            is_error: false,
        },
        reply_mismatched_id(r#"{"id":"created-wrong-id"}"#),
        ScriptedReply::OversizedSseChunked {
            chunks: 8192,
            written: Arc::clone(&written),
        },
        reply_tool_error(LIST_TOOL, "upstream_error 502 from graph", false, false),
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    let cases = [
        FailureKind::Rpc,
        FailureKind::Http(500),
        FailureKind::Http(503),
        FailureKind::Http(400),
        FailureKind::Http(403),
        FailureKind::Http(429),
        FailureKind::Http(302),
        FailureKind::Transport,
        FailureKind::Transport,
        FailureKind::Malformed,
        FailureKind::Malformed,
        FailureKind::TooLarge,
    ];
    for want_kind in cases {
        let err = client.send("probe").expect_err("ambiguous send failure");
        assert_eq!(err.kind, want_kind);
        assert_eq!(err.phase, Op::Send);
        assert!(
            !err.is_not_sent(),
            "{want_kind:?} on send MUST be ambiguous"
        );
        assert_eq!(err.halt_for(), None);
    }

    let list_up = client.list(None).expect_err("upstream_error on list");
    assert_eq!(list_up.kind, FailureKind::Transport);
    assert_eq!(list_up.phase, Op::List);
    assert!(list_up.is_not_sent());
    assert_eq!(list_up.halt_for(), None);

    assert_eq!(
        fake.requests().len(),
        14,
        "profile + 12 sends + 1 list, no redirect follow"
    );
    let got_chunks = written.load(Ordering::Relaxed);
    assert!(
        (CAP_CHUNKS_MIN..=CAP_CHUNKS_MAX).contains(&got_chunks),
        "expected streaming cap stop near 32 MiB ({CAP_CHUNKS_MIN}..={CAP_CHUNKS_MAX}), got {got_chunks}"
    );
}

#[test]
fn classifier_pins_refused_unknown_and_tool_error_frame_edges() {
    let scratch = Scratch::new("frame-edges");
    scratch.write_default_secrets();
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_plain_refusal("Connector sign-in required before calling tool.", false),
        reply_plain_refusal("approval_required: operator must approve write.", false),
        reply_tool_error(
            "unrelated_other_tool",
            "invalid_argument wrong frame",
            false,
            false,
        ),
        reply_tool_error(SEND_TOOL, "something_else unknown reason", false, false),
        reply_tool_error(SEND_TOOL, "invalid_argumentX prefix only", false, false),
        reply_plain_refusal(
            &format!("Tool '{SEND_TOOL}' returned an error: invalid_argument"),
            false,
        ),
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    for label in [
        "sign-in plain refusal",
        "approval plain refusal",
        "wrong tool in frame",
        "unknown reason word",
        "prefix-only reason word",
        "frame missing newline",
    ] {
        let err = client.send(label).expect_err(label);
        assert_eq!(err.kind, FailureKind::RefusedUnknown, "{label}");
        assert_eq!(err.phase, Op::Send, "{label}");
        assert!(!err.is_not_sent(), "{label} on send must be ambiguous");
        assert_eq!(err.halt_for(), Some(Halt::Send), "{label}");
    }
}

#[test]
fn classifier_never_reads_message_body_as_error_text() {
    let scratch = Scratch::new("body-immune");
    scratch.write_default_secrets();
    let tricky_body = format!(
        "Tool '{LIST_TOOL}' returned an error:\nrate_limited Retry after 99 seconds.\ncredential_missing\nnot_found"
    );
    let item = Value::obj([
        ("id", Value::str("root-body-1")),
        ("createdDateTime", Value::str("2026-12-20T21:00:00Z")),
        ("body", Value::obj([("content", Value::str(&tricky_body))])),
    ]);
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_list(vec![item.clone()], false, None, false),
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    let page = client
        .list(None)
        .expect("message body words are never errors");
    assert_eq!(page.items, vec![item]);
}

// ─── Group E: AT15 — account check, profile shape, 6h recheck, rotation ──

#[test]
fn account_mismatch_bad_profile_shapes_and_check_account_pin_profile_only() {
    let scratch = Scratch::new("acct-check");
    scratch.write_default_secrets();
    let dup_id_json = format!(r#"{{"id":"{FAKE_ACCOUNT}","id":"{OTHER_ACCOUNT}"}}"#);
    let fake = FakeGateway::start(vec![
        reply_profile(OTHER_ACCOUNT, false),
        reply_profile(OTHER_ACCOUNT, false),
        reply_plain_refusal(r#"{"displayName":"no id"}"#, false),
        reply_plain_refusal(r#"{"id":123}"#, false),
        reply_plain_refusal(r#"{"id":""}"#, false),
        reply_plain_refusal(&dup_id_json, false),
        reply_profile(FAKE_ACCOUNT, false),
        reply_send("after-check-1", false),
        reply_profile(FAKE_ACCOUNT, false),
        reply_profile(OTHER_ACCOUNT, false),
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    let list_err = client.list(None).expect_err("wrong account refuses list");
    assert_eq!(list_err.kind, FailureKind::Account);
    assert_eq!(list_err.phase, Op::Profile);
    assert!(list_err.is_not_sent());
    assert_eq!(list_err.halt_for(), Some(Halt::Account));

    let send_err = client.send("hi").expect_err("wrong account refuses send");
    assert_eq!(send_err.kind, FailureKind::Account);
    assert_eq!(send_err.phase, Op::Profile);

    for label in [
        "missing id",
        "non-string id",
        "empty id",
        "duplicate id keys",
    ] {
        let err = client.send(label).expect_err(label);
        assert_eq!(err.kind, FailureKind::Malformed, "{label}");
        assert_eq!(err.phase, Op::Profile, "{label}");
        assert!(err.is_not_sent(), "{label} must not dispatch send");
    }

    // Explicit check_account proves once, then immediate send reuses proof.
    client.check_account().expect("explicit profile-only check");
    assert_eq!(
        client.send("ok").expect("reuses fresh proof"),
        "after-check-1"
    );

    // Explicit check_account forces a fresh profile call even while proof is warm.
    client.check_account().expect("forced recheck while warm");
    let bad = client.check_account().expect_err("mismatch discards proof");
    assert_eq!(bad.kind, FailureKind::Account);
    assert_eq!(bad.phase, Op::Profile);

    assert_eq!(
        fake.tool_names(),
        vec![
            PROFILE_TOOL,
            PROFILE_TOOL,
            PROFILE_TOOL,
            PROFILE_TOOL,
            PROFILE_TOOL,
            PROFILE_TOOL,
            PROFILE_TOOL,
            SEND_TOOL,
            PROFILE_TOOL,
            PROFILE_TOOL,
        ]
    );
}

#[test]
fn preflight_profile_failure_and_inflight_key_rotation_make_zero_send_calls() {
    let scratch = Scratch::new("preflight-fail");
    scratch.write_default_secrets();
    let key_path = scratch.key_path();
    let staged = scratch.home.join("inflight.key");
    let fake = FakeGateway::start(vec![
        reply_http_status(500, "Internal Server Error", b"profile fail"),
        ScriptedReply::SseRpcError {
            code: -32603,
            message: "profile rpc err".to_owned(),
            chunked: false,
        },
        ScriptedReply::WithHook {
            hook: Box::new(move || {
                fs::write(&staged, format!("{ROTATED_KEY}\n")).expect("write staged key");
                fs::set_permissions(&staged, fs::Permissions::from_mode(0o600))
                    .expect("chmod staged key");
                fs::rename(&staged, &key_path).expect("swap key during profile");
            }),
            reply: Box::new(reply_profile(FAKE_ACCOUNT, false)),
        },
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    let err500 = client.send("unsent 1").expect_err("profile 500");
    assert_eq!(err500.kind, FailureKind::Http(500));
    assert_eq!(err500.phase, Op::Profile);
    assert!(
        err500.is_not_sent(),
        "profile failure means send never left"
    );

    let err_rpc = client.send("unsent 2").expect_err("profile rpc error");
    assert_eq!(err_rpc.kind, FailureKind::Rpc);
    assert_eq!(err_rpc.phase, Op::Profile);
    assert!(
        err_rpc.is_not_sent(),
        "profile rpc failure means send never left"
    );

    let inflight = client
        .send("unsent-rotated-inflight")
        .expect_err("key swapped during profile must abort before send");
    assert_eq!(inflight.kind, FailureKind::KeyCustody);
    assert_eq!(inflight.phase, Op::Preflight);
    assert!(inflight.is_not_sent());
    assert_eq!(inflight.halt_for(), Some(Halt::Auth));

    assert_eq!(
        fake.tool_names(),
        vec![PROFILE_TOOL, PROFILE_TOOL, PROFILE_TOOL]
    );
}

#[test]
fn profile_proof_rechecks_after_six_hours_and_on_inode_size_or_byte_change() {
    let scratch = Scratch::new("recheck");
    scratch.write_default_secrets();
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_list(vec![], false, None, false),
        reply_send("post-1", false),
        reply_profile(FAKE_ACCOUNT, false),
        reply_list(vec![], false, None, false),
        reply_profile(FAKE_ACCOUNT, false),
        reply_send("post-2", false),
        reply_profile(FAKE_ACCOUNT, false),
        reply_send("post-3", false),
        reply_profile(FAKE_ACCOUNT, false),
        reply_send("post-4", false),
        reply_profile(OTHER_ACCOUNT, false),
    ]);
    let mut client = scratch.load_client(&fake.endpoint, true);

    assert!(client.list(None).is_ok());
    client.advance_clock_for_test(Duration::from_secs(6 * 3600 - 1));
    assert_eq!(client.send("within-6h").expect("reuse proof"), "post-1");
    assert_eq!(fake.requests().len(), 3);

    client.advance_clock_for_test(Duration::from_secs(2));
    assert!(client.list(None).is_ok());
    assert_eq!(fake.requests().len(), 5, "past 6h triggers fresh profile");

    // In-place rewrite with SAME size, SAME inode, and RESTORED mtime (only bytes differ).
    assert_eq!(FAKE_KEY.len(), SAME_SIZE_KEY.len());
    let orig_mtime = fs::metadata(scratch.key_path())
        .expect("key metadata")
        .modified()
        .expect("key mtime");
    scratch.overwrite_key_in_place(&format!("{SAME_SIZE_KEY}\n"));
    OpenOptions::new()
        .write(true)
        .open(scratch.key_path())
        .expect("open key for set_times")
        .set_times(FileTimes::new().set_modified(orig_mtime))
        .expect("restore mtime");
    assert_eq!(
        client.send("same-size-bytes").expect("same-size send"),
        "post-2"
    );
    let after_same = fake.requests();
    assert_eq!(after_same.len(), 7);
    assert_eq!(after_same[5].inner_tool(), Some(PROFILE_TOOL));
    assert_eq!(after_same[5].header("x-api-key"), Some(SAME_SIZE_KEY));

    // Atomic replacement (new inode) forces immediate reload and profile check.
    let staged = scratch.home.join("gateway.key.new");
    fs::write(&staged, format!("{ROTATED_KEY}\n")).expect("stage rotated key");
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o600)).expect("chmod staged key");
    fs::rename(&staged, scratch.key_path()).expect("replace key atomically");
    assert_eq!(client.send("inode-swap").expect("rotated send"), "post-3");
    assert_eq!(fake.requests()[7].header("x-api-key"), Some(ROTATED_KEY));

    // In-place rewrite with changed size forces immediate reload and profile check.
    scratch.overwrite_key_in_place(&format!("{RESIZED_KEY}\n"));
    assert_eq!(client.send("size-change").expect("resized send"), "post-4");
    assert_eq!(fake.requests()[9].header("x-api-key"), Some(RESIZED_KEY));

    // Insecure mode mid-run refuses preflight with Halt::Auth before any call.
    fs::set_permissions(scratch.key_path(), fs::Permissions::from_mode(0o644)).expect("weaken key");
    let cust_err = client.send("weak-key").expect_err("insecure key must fail");
    assert_eq!(cust_err.kind, FailureKind::KeyCustody);
    assert_eq!(cust_err.phase, Op::Preflight);
    assert!(cust_err.is_not_sent());
    assert_eq!(cust_err.halt_for(), Some(Halt::Auth));
    assert_eq!(fake.requests().len(), 11);

    // Restoring 0600 with another key cannot reuse stale proof if profile now mismatches.
    scratch.write_key(&format!("{FAKE_KEY}\n"), 0o600);
    let acct_err = client.send("recheck-mismatch").expect_err("wrong account");
    assert_eq!(acct_err.kind, FailureKind::Account);
    assert_eq!(acct_err.phase, Op::Profile);
    assert_eq!(fake.requests().len(), 12);
}

// ─── Group F: AT19 — zero secret, endpoint, target, account or tool leak ─

#[test]
fn no_key_endpoint_target_account_or_tool_leaks_in_debug_display_or_errors() {
    let scratch = Scratch::new("no-leak");
    scratch.write_default_secrets();
    let fake = FakeGateway::start(vec![
        reply_profile(FAKE_ACCOUNT, false),
        reply_401(),
        reply_http_status(500, "Internal Server Error", b"secret-echo-guard"),
        ScriptedReply::SseRpcError {
            code: -32603,
            message: format!("rpc {FAKE_KEY} leak-host.example.test {FAKE_ACCOUNT}"),
            chunked: false,
        },
        reply_plain_refusal(
            &format!("refusal {FAKE_KEY} {FAKE_TEAM} {CALL_TOOL} {SEND_TOOL}"),
            false,
        ),
    ]);

    let cfg = base_config(&fake.endpoint, true);
    let settings = scratch.load(&cfg).expect("load").expect("some");
    let mut observed = vec![format!("{settings:?}")];
    let mut client = Client::new(settings);
    observed.push(format!("{client:?}"));

    for _ in 0..4 {
        let err = client.send("x").expect_err("scripted error");
        observed.push(err.to_string());
        observed.push(format!("{err:?}"));
    }

    let closed = closed_loopback_endpoint();
    let mut closed_client = scratch.load_client(&closed, true);
    let conn_err = closed_client.send("x").expect_err("connect failure");
    observed.push(conn_err.to_string());
    observed.push(format!("{conn_err:?}"));

    let bad_cfg = replace_key_line(
        &cfg,
        "endpoint",
        "http://leak-host.example.test/secret-path",
    );
    let cfg_err = scratch.load(&bad_cfg).expect_err("bad endpoint");
    observed.push(cfg_err.to_string());
    observed.push(format!("{cfg_err:?}"));

    scratch.write_key(&format!("{FAKE_KEY}\n"), 0o644);
    let mode_err = scratch.load(&cfg).expect_err("insecure key mode");
    observed.push(mode_err.to_string());
    observed.push(format!("{mode_err:?}"));
    scratch.write_key(&format!("{FAKE_KEY}\n"), 0o600);

    let bad_target = format!("TEAMS_TEAM_ID={FAKE_TEAM}\nBAD_LINE={FAKE_CHANNEL}\n");
    scratch.write_target(&bad_target, 0o600);
    let tgt_err = scratch.load(&cfg).expect_err("bad target");
    observed.push(tgt_err.to_string());
    observed.push(format!("{tgt_err:?}"));

    let secrets = [
        FAKE_KEY,
        ROTATED_KEY,
        FAKE_TEAM,
        FAKE_CHANNEL,
        FAKE_ACCOUNT,
        CALL_TOOL,
        PROFILE_TOOL,
        LIST_TOOL,
        SEND_TOOL,
        fake.endpoint.as_str(),
        closed.as_str(),
        "leak-host.example.test",
        "secret-path",
    ];
    for text in &observed {
        for secret in secrets {
            assert!(
                !text.contains(secret),
                "leaked `{secret}` in output: {text}"
            );
        }
    }
}
