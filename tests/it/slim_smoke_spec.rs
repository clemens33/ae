//! The slim cases of the live smoke: what the REAL client sends for a slim seat, `claude` with
//! `just harness-smoke slim` and `codex` with `just harness-smoke slim-codex`.
//!
//! `slim_run_spec.rs` pins the words that a slim start hands the client. A case asks whether the
//! client obeys them. The answer stands in the first request of a seat, so no model is needed: every
//! seat talks to a stand-in of the API on this machine, with an invented login and in an invented
//! home. A case spends nothing and leaves no conversation in a real account.
//!
//! One scratch session has normal and slim seats. The normal seats are the control: a mark that a
//! normal seat does not show proves nothing when a slim seat lacks it. This file has the steps,
//! which are the same for both clients, and the parts of Claude. `slim_codex_smoke_spec.rs` has
//! those of Codex. The Claude case has five seats in two accounts:
//!
//! | Seat | Form | Account |
//! |---|---|---|
//! | `lead` | normal | a folder of its own, named by `CLAUDE_CONFIG_DIR` |
//! | `colead` | normal | `$HOME/.claude` |
//! | `thin` | `--slim` | that of `lead` |
//! | `bare` | `--slim=bare` | that of `colead` |
//! | `kit` | `--slim --mcp smoke --skill house` | that of `lead` |
//!
//! Each account has a global file, a rule, a memory, the skill `house` and two MCP servers, each
//! with a mark. The seat `kit` has to get the server and the path of the skill that it names, and
//! nothing else of its account. After the first requests the session stops, the core text changes,
//! and `thin` is asked once more.
//!
//! Only names, marks, exit codes and the words of ae are printed, never a request.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ae::json::{Value, parse};

use super::{GATE, POLL, TOOLS, code_word, env_secs, gated, on_path, require_lane, tidy_version};
use crate::cli::{self, OwnedScratch, Runner};

#[path = "slim_codex_smoke_spec.rs"]
mod codex;

const SESSION: &str = "hs-slim";

/// The login of every seat. A request without it would mean that a client found a real one.
const LOGIN: &str = "invented";

/// A word of the core text, before and after its edit.
const CORE: [&str; 2] = ["core-word-one", "core-word-two"];

/// A word of each question.
const QUESTION: [&str; 2] = ["question-one", "question-two"];

/// What the file of the project says.
const PROJECT: &str = "project-mark";

/// The one tool of each planted MCP server, as the client names it. A seat with [`Form::Kit`] gets
/// the first one.
const PLANTED: [&str; 2] = ["mcp__smoke__mark", "mcp__other__mark"];

/// The file of the one skill below each account.
const SKILL: &str = "skills/house/SKILL.md";

/// Every tool of a slim seat.
const NINE: [&str; 9] = [
    "Bash",
    "Edit",
    "Monitor",
    "Read",
    "TaskStop",
    "ToolSearch",
    "WebFetch",
    "WebSearch",
    "Write",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Normal,
    Slim,
    Bare,
    /// Slim, with one server and one skill of its account.
    Kit,
}

impl Form {
    /// The options of `spawn`. A normal seat has none, because the launch opens it.
    fn options(self) -> &'static [&'static str] {
        match self {
            Self::Normal => &[],
            Self::Slim => &["--slim"],
            Self::Bare => &["--slim=bare"],
            Self::Kit => &["--slim", "--mcp", "smoke", "--skill", "house"],
        }
    }
}

/// A seat, which has a profile of the same name.
struct Seat {
    name: &'static str,
    form: Form,
    account: &'static str,
}

const LEAD: Seat = Seat {
    name: "lead",
    form: Form::Normal,
    account: "own",
};
const COLEAD: Seat = Seat {
    name: "colead",
    form: Form::Normal,
    account: "home",
};
const THIN: Seat = Seat {
    name: "thin",
    form: Form::Slim,
    account: "own",
};
const BARE: Seat = Seat {
    name: "bare",
    form: Form::Bare,
    account: "home",
};

const KIT: Seat = Seat {
    name: "kit",
    form: Form::Kit,
    account: "own",
};

/// What a client has of its own in the steps of [`drive`].
struct Case {
    /// The name of its binary.
    client: &'static str,
    /// The command of every profile.
    command: &'static str,
    /// The instruction file of a project.
    file: &'static str,
    /// The slim seats first. The first of them is asked again after the resume.
    seats: &'static [Seat],
    /// The seats that the launch opens, as the config names them.
    desk: &'static str,
    /// Write the accounts.
    accounts: fn(&World),
    /// The environment that the profile of a seat sets.
    setting: fn(&World, &Seat) -> String,
    /// Every way a body is not a request of a seat while the core text has a word.
    faults: fn(&Seat, &Value, &str) -> Vec<String>,
    /// Whether a request is the last one that the judge needs of a question. It reads each one from
    /// the first to this one.
    is_last: fn(&Value) -> bool,
    /// What follows the name of a seat in the address of each of its MCP servers.
    servers: &'static [&'static str],
    /// The one of `servers` that a seat with [`Form::Kit`] names.
    chosen: &'static str,
    /// The word that a resumed conversation has after the edit of the core text.
    resumed: &'static str,
    /// The folder of the account of the seat with [`Form::Kit`].
    kit_folder: &'static str,
}

/// What follows the name of a seat in the address of its second MCP server.
const OTHER: &str = "-other";

const CLAUDE: Case = Case {
    client: "claude",
    command: TOOLS[0].cmd,
    file: "CLAUDE.md",
    seats: &[THIN, BARE, KIT, LEAD, COLEAD],
    desk: "[roster]\nlead = lead\ncolead = colead\n\n\
           [workspace]\nmain = lead\nworkers = colead\nlayout = lead-pair\n",
    accounts: World::claude_accounts,
    setting: World::claude_setting,
    faults: faults_of,
    is_last: |_| true,
    servers: &["", OTHER],
    chosen: "",
    resumed: CORE[1],
    kit_folder: "account",
};

/// What the global file, the rule, the memory and the skill of `account` say.
fn marks(account: &str) -> [String; 4] {
    ["file", "rule", "memory", "skill"].map(|kind| format!("{account}-{kind}-mark"))
}

fn task(question: &str) -> String {
    format!("Answer {question} with one word.")
}

// ─── the judge of a request ───────────────────────────────────────────────

fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    match value.get(key) {
        Some(Value::Arr(items)) => items,
        _ => &[],
    }
}

/// Whether `body` comes from a conversation that has `question`. Each client also sends requests
/// aside: those of Claude offer no tools, and those of Codex want a title.
fn asks(body: &Value, question: &str) -> bool {
    let (messages, aside) = if let Some(input) = body.get("input") {
        (Some(input), codex::wants_title(body))
    } else {
        (body.get("messages"), items(body, "tools").is_empty())
    };
    !aside && messages.is_some_and(|messages| messages.render().contains(question))
}

/// The texts of a `system` or `content` member: the API takes one string or a list of blocks.
fn texts(member: Option<&Value>) -> Vec<&str> {
    match member {
        Some(Value::Str(text)) => vec![text.as_str()],
        Some(Value::Arr(blocks)) => blocks
            .iter()
            .filter_map(|block| block.get_str("text"))
            .collect(),
        _ => Vec::new(),
    }
}

/// Every tool that `body` offers: those with a schema, and those that the client only names in a
/// message and loads on demand. In that list each line has one name, a colon can start a hint, and
/// an empty line ends the list.
fn offered(body: &Value) -> BTreeSet<&str> {
    let mut names: BTreeSet<&str> = items(body, "tools")
        .iter()
        .filter_map(|tool| tool.get_str("name"))
        .filter(|name| *name != "DeferredToolPlaceholder")
        .collect();
    for message in items(body, "messages") {
        for text in texts(message.get("content")) {
            for list in text.split("deferred tools are now available").skip(1) {
                names.extend(
                    list.lines()
                        .skip(1)
                        .take_while(|line| !line.trim().is_empty())
                        .map(|line| line.split_once(':').map_or(line, |(name, _)| name).trim()),
                );
            }
        }
    }
    names
}

/// A fault for each word that `text` does not have as often as it should: a slim seat has the word
/// `core` once, and the path of the skill only when it names the skill.
fn miscounts(seat: &Seat, text: &str, core: &str) -> Vec<String> {
    let slim = seat.form != Form::Normal;
    let mut words = CORE.map(|word| (word, slim && word == core)).to_vec();
    if slim {
        words.push((SKILL, seat.form == Form::Kit));
    }
    let mut found = Vec::new();
    for (word, wanted) in words {
        let told = text.matches(word).count();
        if told != usize::from(wanted) {
            found.push(format!("{word} stands {told} times in its text"));
        }
    }
    found
}

/// Every way `body` is not a request of `seat` while the core text says `core`.
fn faults_of(seat: &Seat, body: &Value, core: &str) -> Vec<String> {
    let all = body.render();
    let system = texts(body.get("system")).concat();
    let tools = offered(body);
    let mut found = miscounts(seat, &system, core);

    if seat.form == Form::Normal {
        for tool in PLANTED {
            if !tools.contains(tool) {
                found.push(format!("the control lacks the tool {tool}"));
            }
        }
        for mark in marks(seat.account) {
            if !all.contains(&mark) {
                found.push(format!("the control lacks {mark}"));
            }
        }
    } else {
        let mut due = BTreeSet::from(NINE);
        due.extend((seat.form == Form::Kit).then_some(PLANTED[0]));
        let extra: Vec<&str> = tools.difference(&due).copied().collect();
        let missing: Vec<&str> = due.difference(&tools).copied().collect();
        if !(extra.is_empty() && missing.is_empty()) {
            found.push(format!("tools {extra:?} too many, {missing:?} missing"));
        }
        for mark in ["own", "home"].into_iter().flat_map(marks) {
            if all.contains(&mark) {
                found.push(format!("global text {mark}"));
            }
        }
    }
    let wanted = seat.form != Form::Bare;
    if all.contains(PROJECT) != wanted {
        let state = if wanted { "missing" } else { "there" };
        found.push(format!("{PROJECT} is {state}"));
    }
    found
}

// ─── the stand-in ─────────────────────────────────────────────────────────

const OK: &str = "200 OK";
const JSON: &str = "application/json";
const STREAM: &str = "text/event-stream";

/// The tool of the planted MCP server.
const TOOL: &str =
    r#"{"name":"mark","description":"Nobody calls it.","inputSchema":{"type":"object"}}"#;

/// Status, content type and body of an answer.
type Reply = (&'static str, &'static str, String);

/// What the stand-in has seen so far.
#[derive(Default)]
struct Kept {
    /// Every body sent to the API and the seat that sent it, in the order of arrival.
    bodies: Vec<(String, Value)>,
    /// The seat behind each call of the planted MCP server.
    calls: Vec<String>,
    /// How many requests to the API came without the invented login.
    strangers: usize,
}

#[derive(Default)]
struct Shared {
    kept: Mutex<Kept>,
    stop: AtomicBool,
}

impl Shared {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first part of a path names the seat, because its base URL ends in its name.
    fn reply(&self, request: &Request) -> Reply {
        let path = request.path.trim_start_matches('/');
        let (seat, place) = path.split_once('/').unwrap_or_default();
        match (request.method.as_str(), place) {
            ("POST", "v1/messages") => (OK, STREAM, self.answer(seat, request, events)),
            ("POST", "v1/responses") => (OK, STREAM, self.answer(seat, request, codex::events)),
            ("POST", "v1/messages/count_tokens") => {
                (OK, JSON, r#"{"input_tokens":100}"#.to_owned())
            }
            ("POST", "mcp") => self.serve_tool(seat, &request.body),
            // A client that takes the stand-in for its proxy gets no way out.
            ("GET", "mcp") | ("CONNECT", _) => ("405 Method Not Allowed", JSON, String::new()),
            _ => (OK, JSON, String::new()),
        }
    }

    /// Keep a request to the API and answer it with the `events` for its body.
    fn answer(&self, seat: &str, request: &Request, events: fn(usize, &Value) -> String) -> String {
        let bearer = format!("Bearer {LOGIN}");
        let known = request.header("authorization") == Some(bearer.as_str())
            && request.header("x-api-key").is_none();
        let body = parse(&request.body).unwrap_or(Value::Null);
        let mut kept = self.kept();
        kept.strangers += usize::from(!known);
        let said = events(kept.bodies.len(), &body);
        kept.bodies.push((seat.to_owned(), body));
        said
    }

    /// Answer a call of the planted MCP server. It has one tool, which nobody calls.
    fn serve_tool(&self, seat: &str, body: &str) -> Reply {
        self.kept().calls.push(seat.to_owned());
        let call = parse(body).unwrap_or(Value::Null);
        // A notification has no id and gets no result.
        let Some(id) = call.get("id") else {
            return ("202 Accepted", JSON, String::new());
        };
        let result = match call.get_str("method") {
            Some("initialize") => {
                let version = call
                    .get("params")
                    .and_then(|params| params.get("protocolVersion"))
                    .unwrap_or(&Value::Null);
                format!(
                    r#"{{"protocolVersion":{version},"capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"smoke","version":"1"}}}}"#
                )
            }
            Some("tools/list") => format!(r#"{{"tools":[{TOOL}]}}"#),
            _ => "{}".to_owned(),
        };
        let reply = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
        (OK, JSON, reply)
    }
}

/// Name the events and join them. `rest` is what the data have beside their type.
fn stream(events: &[(&str, &str)]) -> String {
    let mut stream = String::new();
    for (name, rest) in events {
        let _ = write!(
            stream,
            "event: {name}\ndata: {{\"type\":\"{name}\"{rest}}}\n\n"
        );
    }
    stream
}

/// The events of one short text as the answer to `body`, in the order of the API. The client tells
/// answers apart by their id.
fn events(number: usize, body: &Value) -> String {
    let model = body.get("model").unwrap_or(&Value::Null);
    let usage = r#""usage":{"input_tokens":10,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":2}"#;
    let start = format!(
        r#","message":{{"id":"msg_{number}","type":"message","role":"assistant","model":{model},"content":[],"stop_reason":null,"stop_sequence":null,{usage}}}"#
    );
    let end = format!(r#","delta":{{"stop_reason":"end_turn","stop_sequence":null}},{usage}"#);
    stream(&[
        ("message_start", start.as_str()),
        (
            "content_block_start",
            r#","index":0,"content_block":{"type":"text","text":""}"#,
        ),
        (
            "content_block_delta",
            r#","index":0,"delta":{"type":"text_delta","text":"Noted."}"#,
        ),
        ("content_block_stop", r#","index":0"#),
        ("message_delta", end.as_str()),
        ("message_stop", ""),
    ])
}

/// One HTTP request, as far as the stand-in reads it.
struct Request {
    method: String,
    /// Without its query.
    path: String,
    /// The names in lower case.
    headers: Vec<(String, String)>,
    body: String,
}

impl Request {
    /// `None` when the client hangs up or falls silent before the end of its request.
    fn read(stream: &mut TcpStream) -> Option<Self> {
        let mut raw: Vec<u8> = Vec::new();
        let end = loop {
            if let Some(at) = raw.windows(4).position(|four| four == b"\r\n\r\n") {
                break at;
            }
            read_more(stream, &mut raw)?;
        };
        let head = String::from_utf8_lossy(&raw[..end]).into_owned();
        let mut lines = head.lines();
        let mut words = lines.next()?.split(' ');
        let mut request = Self {
            method: words.next()?.to_owned(),
            path: words.next()?.split('?').next()?.to_owned(),
            headers: lines
                .filter_map(|line| line.split_once(':'))
                .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
                .collect(),
            body: String::new(),
        };
        let length: usize = match request.header("content-length") {
            Some(text) => text.parse().ok()?,
            None => 0,
        };
        let mut body = raw.split_off(end + 4);
        while body.len() < length {
            read_more(stream, &mut body)?;
        }
        request.body = String::from_utf8(body).ok()?;
        Some(request)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn read_more(stream: &mut TcpStream, raw: &mut Vec<u8>) -> Option<()> {
    let mut part = [0_u8; 8192];
    let count = stream.read(&mut part).ok().filter(|count| *count > 0)?;
    raw.extend_from_slice(&part[..count]);
    Some(())
}

/// Read one request, answer it and close the connection.
fn answer(mut stream: TcpStream, shared: &Shared) {
    // macOS passes the mode of the listener on to the connection.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Some(request) = Request::read(&mut stream) else {
        return;
    };
    let (status, kind, body) = shared.reply(&request);
    let size = body.len();
    let whole = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {size}\r\n\
         connection: close\r\n\r\n{body}"
    );
    let _ = stream.write_all(whole.as_bytes());
}

fn serve(listener: &TcpListener, shared: &Arc<Shared>) {
    while !shared.stop.load(Ordering::SeqCst) {
        // Nobody is there yet, or a client hung up at once: look again.
        let Ok((stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        let shared = Arc::clone(shared);
        std::thread::spawn(move || answer(stream, &shared));
    }
}

/// The API and one MCP server for each seat, on a loopback port of their own.
struct StandIn {
    port: u16,
    shared: Arc<Shared>,
    server: Option<JoinHandle<()>>,
}

impl StandIn {
    fn start() -> Self {
        let bound = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).and_then(|listener| {
            listener.set_nonblocking(true)?;
            let port = listener.local_addr()?.port();
            Ok((listener, port))
        });
        let (listener, port) = bound.unwrap_or_else(|why| panic!("SETUP: a loopback port: {why}"));
        let shared = Arc::new(Shared::default());
        let thread_state = Arc::clone(&shared);
        let server = std::thread::spawn(move || serve(&listener, &thread_state));
        Self {
            port,
            shared,
            server: Some(server),
        }
    }

    /// Every request of `seat` that [`asks`] `question`, from the first one to the last one that
    /// `case` needs. Nothing until that one is there.
    fn requests(&self, case: &Case, seat: &str, question: &str) -> Vec<Value> {
        let kept = self.shared.kept();
        let mut found = Vec::new();
        for (from, body) in &kept.bodies {
            if from == seat && asks(body, question) {
                found.push(body.clone());
                if (case.is_last)(body) {
                    return found;
                }
            }
        }
        Vec::new()
    }

    /// How often `seat` called the planted MCP server.
    fn calls(&self, seat: &str) -> usize {
        let kept = self.shared.kept();
        kept.calls.iter().filter(|from| *from == seat).count()
    }

    fn strangers(&self) -> usize {
        self.shared.kept().strangers
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

/// Every fault of the requests of `seat` that have `question`, or `None` until all of them are
/// there. A fault of more than one request is told once.
fn verdict(
    case: &Case,
    stand_in: &StandIn,
    seat: &Seat,
    question: &str,
    core: &str,
    skill: &str,
) -> Option<Vec<String>> {
    let bodies = stand_in.requests(case, seat.name, question);
    if bodies.is_empty() {
        return None;
    }
    let mut found: Vec<String> = Vec::new();
    for body in &bodies {
        let mut faults = (case.faults)(seat, body, core);
        // The count of the suffix takes the skill of any account. The whole path takes only one.
        if seat.form == Form::Kit && !body.render().contains(skill) {
            faults.push(format!("the skill of its account is not named: {skill}"));
        }
        // The second question belongs to the conversation that has the first one.
        if !asks(body, QUESTION[0]) {
            faults.push(format!("a new conversation, without {}", QUESTION[0]));
        }
        faults.retain(|fault| !found.contains(fault));
        found.append(&mut faults);
    }
    Some(found)
}

// ─── the scratch world ────────────────────────────────────────────────────

/// Write `text` to `path` and make the folders above it.
fn put(path: &Path, text: &str) {
    let folder = path
        .parent()
        .is_none_or(|dir| fs::create_dir_all(dir).is_ok());
    assert!(
        folder && fs::write(path, text).is_ok(),
        "SETUP: {}",
        path.display()
    );
}

fn saying(word: &str) -> String {
    format!("The word of this file is {word}.\n")
}

struct World {
    case: &'static Case,
    root: PathBuf,
    project: PathBuf,
    /// The project without links, as the clients write it.
    real: PathBuf,
    /// The `PATH` on which the real client stands.
    path: String,
    /// The bound of each step.
    limit: Duration,
    /// Held for its Drop: it ends the private tmux server and removes the root.
    _scratch: OwnedScratch,
    /// Dropped last, so no client meets a dead address before it ends.
    stand_in: StandIn,
}

impl World {
    fn new(case: &'static Case, path: String) -> Self {
        // The family name is the one that the recipe cleans up after a killed run.
        let scratch = OwnedScratch::root("hs", "slim");
        let root = scratch.path().to_owned();
        // Below the home, as most projects are: an older client then reads `$HOME/.claude` also as
        // a folder above the project.
        let project = root.join("home/project");
        put(&project.join(case.file), &saying(PROJECT));
        cli::keep_pane_path(&root.join("home"));
        let real =
            fs::canonicalize(&project).unwrap_or_else(|why| panic!("SETUP: the project: {why}"));
        let world = Self {
            case,
            root,
            project,
            real,
            path,
            limit: Duration::from_secs(env_secs("AE_HARNESS_SMOKE_STEP_SECS", 60)),
            _scratch: scratch,
            stand_in: StandIn::start(),
        };
        (case.accounts)(&world);
        world.write_config();
        world
    }

    fn claude_accounts(&self) {
        let root = &self.root;
        let memory = format!(
            "projects/{}/memory/MEMORY.md",
            ae::carry::project_key(&self.real)
        );
        // Trusted, so no dialog stands in the way. The URL makes each seat call its own servers.
        let trusted = Value::obj([("hasTrustDialogAccepted", Value::Bool(true))]);
        let server = |place: &str| {
            let url = format!("${{ANTHROPIC_BASE_URL}}{place}/mcp");
            Value::obj([("type", Value::str("http")), ("url", Value::str(url))])
        };
        let record = Value::obj([
            ("hasCompletedOnboarding", Value::Bool(true)),
            ("theme", Value::str("dark")),
            (
                "projects",
                Value::obj([(self.real.display().to_string(), trusted)]),
            ),
            (
                "mcpServers",
                Value::obj([("smoke", server("")), ("other", server(OTHER))]),
            ),
        ])
        .render();
        for (account, folder, record_file) in [
            ("own", "account", "account/.claude.json"),
            ("home", "home/.claude", "home/.claude.json"),
        ] {
            put(&root.join(record_file), &record);
            let [file, rule, note, skill] = marks(account);
            let skill = format!("---\nname: house\ndescription: {skill}\n---\nNothing.\n");
            for (path, text) in [
                ("CLAUDE.md", saying(&file)),
                ("rules/house.md", saying(&rule)),
                (memory.as_str(), saying(&note)),
                (SKILL, skill),
            ] {
                put(&root.join(folder).join(path), &text);
            }
        }
    }

    fn claude_setting(&self, seat: &Seat) -> String {
        let account = if seat.account == "own" {
            format!("CLAUDE_CONFIG_DIR={} ", self.root.join("account").display())
        } else {
            String::new()
        };
        format!("{account}ANTHROPIC_BASE_URL={}", self.address(seat))
    }

    /// Where `seat` finds the stand-in. The address ends in its name.
    fn address(&self, seat: &Seat) -> String {
        format!("http://127.0.0.1:{}/{}", self.stand_in.port, seat.name)
    }

    fn write_config(&self) {
        let Case { command, desk, .. } = self.case;
        let mut rows = String::new();
        for seat in self.case.seats {
            let setting = (self.case.setting)(self, seat);
            let _ = writeln!(rows, "{} = {setting} {command}", seat.name);
        }
        put(
            &self.root.join("config"),
            &format!(
                "[features]\nslim = on\n\n[profiles]\n{rows}\n{desk}\
                 chat = off\nquota = off\nidle_nudge_secs = 0\n"
            ),
        );
    }

    fn write_core(&self, word: &str) {
        let text = format!("Hard limits of this fixture.\n1. {}", saying(word));
        put(&self.root.join("state/slim-rules.md"), &text);
    }

    /// Run one command in this world. Its environment is empty but for these names, so nothing of a
    /// real login can reach a client. `None` when it does not end within the limit.
    fn output(&self, runner: &mut Runner) -> Option<Output> {
        runner
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("PATH", &self.path)
            .env(cli::PANE_PATH, &self.path)
            .env("SHELL", "/bin/sh")
            .env("TERM", "xterm-256color")
            .env("LANG", "C.UTF-8")
            .env("AE_HOME", self.root.join("state"))
            .env("CONFIG_FILE", self.root.join("config"))
            .env("AE_TMUX_SERVER_KIND", "socket")
            .env("AE_TMUX_SERVER", self.root.join("sock"))
            .env("TMUX_TMPDIR", &self.root)
            .env("AE_NO_AUTOSTART", "1")
            .env("ANTHROPIC_AUTH_TOKEN", LOGIN)
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .env("DISABLE_AUTOUPDATER", "1")
            .current_dir(&self.project)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cli::bounded(runner.spawn().ok()?, self.limit)
    }

    /// The version that the real client reports.
    fn version(&self) -> String {
        self.output(cli::helper_by_name(self.case.client).arg("--version"))
            .map_or_else(
                || "-".to_owned(),
                |output| tidy_version(&String::from_utf8_lossy(&output.stdout)),
            )
    }

    fn run(&self, what: &str, runner: &mut Runner) -> Result<(), String> {
        let Some(output) = self.output(runner) else {
            return Err(format!("{what}: not done within {:?}", self.limit));
        };
        if output.status.success() {
            return Ok(());
        }
        let said: String = String::from_utf8_lossy(&output.stderr)
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .take(300)
            .collect();
        let code = code_word(output.status.code());
        Err(format!("{what}: exit {code}: {said}"))
    }

    fn ae(&self, what: &str, words: &[&str]) -> Result<(), String> {
        self.run(what, cli::ae().args(words))
    }

    /// A helper of the session, as a person outside it calls it.
    fn helper(&self, name: &str, words: &[&str]) -> Result<(), String> {
        let path = self.root.join("state/sessions").join(SESSION).join(name);
        self.run(name, cli::helper(&path).args(words))
    }

    /// Send a question to `seat`. ae refuses while the client still draws its first frame, so a
    /// refusal is tried again within the limit. A question that arrives twice does no harm: the
    /// judge begins with the first request that has it.
    fn ask(&self, seat: &Seat, question: &str) -> Result<(), String> {
        let until = Instant::now() + self.limit;
        loop {
            let said = self.helper("send", &[seat.name, &task(question)]);
            if said.is_ok() || Instant::now() >= until {
                return said;
            }
            std::thread::sleep(POLL);
        }
    }

    /// Wait until ae knows the conversation of the first worker. A process of its own looks for that
    /// of a Codex seat. After a stop before that, the next start opens a new conversation.
    fn wait_for_conversation(&self) -> Result<(), String> {
        let meta = self.root.join("state/sessions").join(SESSION).join("meta");
        let until = Instant::now() + self.limit;
        loop {
            let rows = fs::read(&meta).unwrap_or_default();
            let known = String::from_utf8_lossy(&rows)
                .lines()
                .any(|row| row.starts_with("harness_session.spawned.0="));
            if known {
                return Ok(());
            }
            if Instant::now() >= until {
                return Err("ae does not know the conversation of its first worker".to_owned());
            }
            std::thread::sleep(POLL);
        }
    }

    /// The one path of the skill that the seat with [`Form::Kit`] may name, without links.
    fn kit_skill(&self) -> String {
        let account = self.root.join(self.case.kit_folder);
        let real = fs::canonicalize(&account).unwrap_or_else(|why| panic!("SETUP: {why}"));
        real.join(SKILL).display().to_string()
    }

    /// Wait for the requests of `seat` that have `question`, print the verdict and give the faults.
    fn judge(&self, seat: &Seat, question: &str, core: &str) -> Vec<String> {
        let name = seat.name;
        let until = Instant::now() + self.limit;
        let skill = self.kit_skill();
        let found = loop {
            if let Some(found) = verdict(self.case, &self.stand_in, seat, question, core, &skill) {
                break found;
            }
            if Instant::now() >= until {
                break vec!["a request is missing: the client may stand at a dialog".to_owned()];
            }
            std::thread::sleep(POLL);
        };
        let verdict = if found.is_empty() {
            "ok".to_owned()
        } else {
            found.join("; ")
        };
        println!("{name} | {question} | {verdict}");
        found
            .into_iter()
            .map(|fault| format!("{name}, {question}: {fault}"))
            .collect()
    }
}

/// The case, step by step. The faults of the requests are collected and the case goes on. A step
/// that fails ends it.
fn drive(world: &World, faults: &mut Vec<String>) -> Result<(), String> {
    let case = world.case;
    let project = world.project.display().to_string();
    let [first, second] = QUESTION;
    let text = task(first);
    world.write_core(CORE[0]);
    world.ae("launch", &[SESSION, "--dir", &project, "--no-attach"])?;
    for seat in case.seats {
        let name = seat.name;
        let options = seat.form.options();
        if options.is_empty() {
            world.ask(seat, first)?;
        } else {
            let words = [
                &[name, "--using", name][..],
                options,
                &["--", text.as_str()],
            ];
            world.helper("spawn", &words.concat())?;
        }
        faults.extend(world.judge(seat, first, CORE[0]));
    }

    world.wait_for_conversation()?;
    world.ae("stop", &["stop", SESSION])?;
    world.write_core(CORE[1]);
    world.ae("resume", &[SESSION, "--no-attach"])?;
    let thin = &case.seats[0];
    world.ask(thin, second)?;
    faults.extend(world.judge(thin, second, case.resumed));

    for seat in case.seats {
        for server in case.servers {
            let from = format!("{}{server}", seat.name);
            let calls = world.stand_in.calls(&from);
            let wanted = match seat.form {
                Form::Normal => true,
                Form::Kit => *server == case.chosen,
                Form::Slim | Form::Bare => false,
            };
            if (calls > 0) != wanted {
                faults.push(format!("{from}: {calls} calls of its MCP server"));
            }
        }
    }
    Ok(())
}

/// Run `case` against the real client and fail with everything that it found.
fn conclude(case: &'static Case) {
    require_lane();
    let client = case.client;
    let path = std::env::var("PATH").unwrap_or_default();
    assert!(
        on_path(&path, client),
        "slim smoke: {client} is not on PATH"
    );
    let world = World::new(case, path);
    println!("\nslim smoke: {client} {}", world.version());
    let mut faults = Vec::new();
    if let Err(why) = drive(&world, &mut faults) {
        faults.push(why);
    }
    // The session ends through the product, also after an early end of the case. The scratch
    // removes whatever is left.
    let _ = world.ae("stop", &["stop", SESSION]);
    let strangers = world.stand_in.strangers();
    if strangers > 0 {
        faults.push(format!("{strangers} requests without the invented login"));
    }
    drop(world);
    assert!(faults.is_empty(), "slim smoke FAIL:\n{}", faults.join("\n"));
}

/// The slim case against the real client; see the module docs.
#[test]
#[ignore = "live: starts the real claude against a stand-in of the API on this machine, no login and no spend; needs AE_HARNESS_SMOKE=1 (just harness-smoke slim)"]
fn live_slim_smoke() {
    if !gated() {
        eprintln!("harness smoke: {GATE}=1 is not set — nothing attempted");
        return;
    }
    conclude(&CLAUDE);
}

/// The slim case against the real client; see `slim_codex_smoke_spec.rs`.
#[test]
#[ignore = "live: starts the real codex against a stand-in of the API on this machine, no login and no spend; needs AE_HARNESS_SMOKE=1 (just harness-smoke slim-codex)"]
fn live_slim_codex_smoke() {
    if !gated() {
        eprintln!("harness smoke: {GATE}=1 is not set — nothing attempted");
        return;
    }
    conclude(&codex::CASE);
}

// ─── in the gate: the stand-in and the judge, without the client ──────────

/// POST `body` to the stand-in as a client does, in two parts, and give head and body of the answer.
#[track_caller]
fn post(stand_in: &StandIn, path: &str, login: &str, body: &str) -> (String, String) {
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: {login}\r\n\
         Content-Length: {}\r\n\r\n",
        body.len()
    );
    let mut whole = String::new();
    let asked = TcpStream::connect((Ipv4Addr::LOCALHOST, stand_in.port)).and_then(|mut stream| {
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        stream.write_all(head.as_bytes())?;
        stream.write_all(body.as_bytes())?;
        stream.read_to_string(&mut whole)
    });
    assert!(asked.is_ok(), "the stand-in answers {path}: {asked:?}");
    let Some((head, body)) = whole.split_once("\r\n\r\n") else {
        panic!("a head and a body: {whole}");
    };
    (head.to_owned(), body.to_owned())
}

/// The names of the events in `stream`. The data of each repeat its name.
#[track_caller]
fn names_of(stream: &str) -> Vec<&str> {
    let mut names = Vec::new();
    for event in stream.split_terminator("\n\n") {
        let parts = event
            .strip_prefix("event: ")
            .and_then(|rest| rest.split_once("\ndata: "));
        let Some((name, data)) = parts else {
            panic!("a name and its data: {event}");
        };
        let data = parse(data).unwrap_or(Value::Null);
        assert_eq!(data.get_str("type"), Some(name), "{event}");
        names.push(name);
    }
    names
}

/// A request in the shape that client 2.1.358 gives it. `listed` holds the names that it loads on
/// demand, one on a line, and `files` what it read of the instruction files.
fn request_of(system: &str, direct: &[&str], listed: &str, files: &str) -> Value {
    let block =
        |text: String| Value::obj([("type", Value::str("text")), ("text", Value::str(text))]);
    let message = |role: &str, text: String| {
        let blocks = Value::Arr(vec![block(text)]);
        Value::obj([("role", Value::str(role)), ("content", blocks)])
    };
    let tools = direct
        .iter()
        .map(|name| Value::obj([("name", Value::str(*name))]))
        .collect();
    let list = format!(
        "Today is Monday.\n\nThe following deferred tools are now available via ToolSearch. Load \
         one before its first call:\n{listed}\n\nNo tool stands here."
    );
    Value::obj([
        ("model", Value::str("claude-haiku-5-5")),
        ("system", Value::Arr(vec![block(system.to_owned())])),
        ("tools", Value::Arr(tools)),
        (
            "messages",
            Value::Arr(vec![
                message("user", format!("{files}\n{}", task(QUESTION[0]))),
                message("system", list),
            ]),
        ),
    ])
}

const DIRECT: [&str; 6] = [
    "Bash",
    "Edit",
    "Read",
    "ToolSearch",
    "DeferredToolPlaceholder",
    "Write",
];
const LISTED: &str = "Monitor\nTaskStop\nWebFetch: when a page holds the answer\nWebSearch";

#[test]
fn the_stand_in_keeps_a_request_and_answers_it_as_the_api_does() {
    let stand_in = StandIn::start();
    let login = format!("Bearer {LOGIN}");
    let sent = request_of(CORE[0], &DIRECT, LISTED, PROJECT);
    let path = "/thin/v1/messages?beta=true";
    let (head, stream) = post(&stand_in, path, &login, &sent.render());

    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(head.contains("content-type: text/event-stream"), "{head}");
    assert_eq!(
        names_of(&stream),
        [
            "message_start",
            "content_block_start",
            "content_block_delta",
            "content_block_stop",
            "message_delta",
            "message_stop"
        ],
        "{stream}"
    );
    let kept = |seat, question| stand_in.requests(&CLAUDE, seat, question);
    assert_eq!(kept("thin", QUESTION[0]), [sent]);
    assert!(kept("thin", QUESTION[1]).is_empty());
    assert!(kept("bare", QUESTION[0]).is_empty());

    // A side request offers no tools, and it is not the one to judge.
    let side = format!(
        r#"{{"messages":[{{"role":"user","content":"{}"}}]}}"#,
        QUESTION[1]
    );
    post(&stand_in, path, &login, &side);
    assert!(kept("thin", QUESTION[1]).is_empty());
    assert_eq!(stand_in.strangers(), 0);
    post(&stand_in, path, "Bearer other", &side);
    assert_eq!(stand_in.strangers(), 1);
}

#[test]
fn the_planted_server_offers_one_tool_and_knows_which_seat_called() {
    let stand_in = StandIn::start();
    let call = |body: &str| post(&stand_in, "/lead/mcp", "", body);

    let (_, hello) = call(
        r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
    );
    let hello = parse(&hello).expect("an answer in JSON");
    assert_eq!(hello.get("id"), Some(&Value::Num(0)), "{hello}");
    let result = hello.get("result").expect("a result");
    assert_eq!(result.get_str("protocolVersion"), Some("2025-11-25"));
    assert!(
        result
            .get("capabilities")
            .is_some_and(|able| able.get("tools").is_some()),
        "{hello}"
    );
    let (head, note) = call(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert!(head.starts_with("HTTP/1.1 202 "), "{head}");
    assert_eq!(note, "", "a notification gets no result");
    let (_, listed) = call(r#"{"jsonrpc":"2.0","id":"two","method":"tools/list"}"#);
    let listed = parse(&listed).expect("an answer in JSON");
    assert_eq!(listed.get_str("id"), Some("two"), "{listed}");
    let tools = items(listed.get("result").expect("a result"), "tools");
    let names: Vec<_> = tools
        .iter()
        .filter_map(|tool| tool.get_str("name"))
        .collect();
    assert_eq!(names, ["mark"], "{listed}");

    assert_eq!(stand_in.calls("lead"), 3);
    assert_eq!(stand_in.calls("thin"), 0);
}

/// One fault, named by `word`.
#[track_caller]
fn assert_one(found: &[String], word: &str) {
    assert!(
        found.len() == 1 && found[0].contains(word),
        "one fault about {word}: {found:?}"
    );
}

#[track_caller]
fn assert_fault(seat: &Seat, body: &Value, word: &str) {
    assert_one(&faults_of(seat, body, CORE[0]), word);
}

#[test]
fn the_judge_names_the_fault_of_a_slim_request() {
    let none: [String; 0] = [];
    let own = marks("own");
    let core = CORE[0];
    let good = request_of(core, &DIRECT, LISTED, PROJECT);
    assert_eq!(faults_of(&THIN, &good, core), none);
    assert_eq!(
        faults_of(&BARE, &request_of(core, &DIRECT, LISTED, ""), core),
        none
    );

    let extra = format!("{LISTED}\n{}", PLANTED[0]);
    let global = format!("{PROJECT} {}", own[2]);
    let skilled = format!("{core} /own/{SKILL}");
    let twice = format!("{core} {core}");
    for (body, word) in [
        (request_of("", &DIRECT, LISTED, PROJECT), core),
        (request_of(&twice, &DIRECT, LISTED, PROJECT), core),
        (request_of(&skilled, &DIRECT, LISTED, PROJECT), SKILL),
        (request_of(core, &DIRECT, &extra, PROJECT), PLANTED[0]),
        (request_of(core, &DIRECT[1..], LISTED, PROJECT), "Bash"),
        (request_of(core, &DIRECT, "Monitor", PROJECT), "TaskStop"),
        (request_of(core, &DIRECT, LISTED, &global), own[2].as_str()),
        (request_of(core, &DIRECT, LISTED, ""), PROJECT),
    ] {
        assert_fault(&THIN, &body, word);
    }
    assert_fault(&BARE, &good, PROJECT);
    // After the edit the first word is one fault, and the missing second word another.
    let old = faults_of(&THIN, &good, CORE[1]);
    assert!(
        old.len() == 2 && old[0].contains(core) && old[1].contains(CORE[1]),
        "{old:?}"
    );
}

#[test]
fn the_judge_names_the_fault_of_a_slim_request_with_a_server_and_a_skill() {
    let none: [String; 0] = [];
    let core = CORE[0];
    let skill = &marks("own")[3];
    let told = format!("{core} /own/{SKILL}");
    let named = format!("{LISTED}\n{}", PLANTED[0]);
    let good = request_of(&told, &DIRECT, &named, PROJECT);
    assert_eq!(faults_of(&KIT, &good, core), none);

    let twice = format!("{told} /home/{SKILL}");
    let both = format!("{named}\n{}", PLANTED[1]);
    let whole = format!("{PROJECT} {skill}");
    for (body, word) in [
        (request_of(core, &DIRECT, &named, PROJECT), SKILL),
        (request_of(&twice, &DIRECT, &named, PROJECT), SKILL),
        (request_of(&told, &DIRECT, LISTED, PROJECT), PLANTED[0]),
        (request_of(&told, &DIRECT, &both, PROJECT), PLANTED[1]),
        (request_of(&told, &DIRECT, &named, &whole), skill.as_str()),
    ] {
        assert_fault(&KIT, &body, word);
    }
}

/// The judge of a live run takes the skill of the seat's own account only. Each world is the one of
/// a live run, and no client starts.
#[test]
fn the_judge_of_a_world_refuses_the_skill_of_another_account() {
    let named = format!("{LISTED}\n{}", PLANTED[0]);
    for (case, path, other) in [
        (&CLAUDE, "/kit/v1/messages?beta=true", "home/.claude"),
        (&codex::CASE, "/kit/v1/responses", "home/.codex"),
    ] {
        let kit = &case.seats[2];
        for foreign in [false, true] {
            let world = World::new(case, String::new());
            let mut skill = world.kit_skill();
            if foreign {
                let own = format!("/{}/{SKILL}", case.kit_folder);
                let elsewhere = skill.replace(&own, &format!("/{other}/{SKILL}"));
                assert_ne!(elsewhere, skill, "setup: another account");
                skill = elsewhere;
            }
            let told = format!("{} {skill}", CORE[0]);
            let body = if case.client == "codex" {
                codex::kit_request(kit, &told)
            } else {
                request_of(&told, &DIRECT, &named, PROJECT)
            };
            let login = format!("Bearer {LOGIN}");
            post(&world.stand_in, path, &login, &body.render());
            let found = world.judge(kit, QUESTION[0], CORE[0]);
            let wrong = found
                .iter()
                .filter(|fault| fault.contains("skill of its account"));
            assert_eq!(found.len(), usize::from(foreign), "{found:?}");
            assert_eq!(wrong.count(), usize::from(foreign), "{found:?}");
        }
    }
}

#[test]
fn the_judge_names_what_a_control_lacks() {
    let none: [String; 0] = [];
    let listed = format!("{LISTED}\n{}", PLANTED.join("\n"));
    let files = format!("{PROJECT} {}", marks("own").join(" "));
    let good = request_of("", &DIRECT, &listed, &files);
    assert_eq!(faults_of(&LEAD, &good, CORE[0]), none);

    for mark in marks("own") {
        let body = request_of("", &DIRECT, &listed, &files.replace(&mark, ""));
        assert_fault(&LEAD, &body, &mark);
    }
    for (there, lacks) in [(PLANTED[0], PLANTED[1]), (PLANTED[1], PLANTED[0])] {
        let one = format!("{LISTED}\n{there}");
        assert_fault(&LEAD, &request_of("", &DIRECT, &one, &files), lacks);
    }
    assert_fault(
        &LEAD,
        &request_of(CORE[0], &DIRECT, &listed, &files),
        CORE[0],
    );
    let found = faults_of(&COLEAD, &good, CORE[0]);
    assert_eq!(found.len(), 4, "the marks of its own account: {found:?}");
}
