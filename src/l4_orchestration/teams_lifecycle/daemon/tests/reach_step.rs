//! The schedule of an open connectivity episode: the proof cycle runs one
//! backoff step after a failed call and proves with the profile, while the
//! inbound list keeps its own due time.

#![allow(
    clippy::disallowed_methods,
    reason = "test code serves a loopback gateway and plants scratch state"
)]

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::super::super::tests::{FAKE_ACCOUNT, LIST_TOOL, ScratchDir, plant_settings_files};
use super::super::Timers;
use crate::json::{self, Value};
use crate::teams::gateway_fixture::accept_goes_on;
use crate::teams::{Client, Effects, Unreadable, Worker, load_settings};
use crate::telegram::inbound::{Origin, Submit, Submitted};
use crate::telegram::routing::{RunningSession, Seat, Target, World};

const T: i64 = 1_797_768_000;
const PROFILE_TOOL: &str = "example__profile__me";

struct Nobody;

impl World for Nobody {
    fn running(&self) -> Vec<RunningSession> {
        Vec::new()
    }

    fn seat(&self) -> Seat {
        Seat::Vacant
    }
}

impl Submit for Nobody {
    fn submit(&self, _target: &Target, _text: &str, _origin: &Origin) -> Submitted {
        panic!("nothing is routed: no message is listed")
    }
}

impl Effects for Nobody {
    fn replayed(&self, _dir: &Path, _sid: &str, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }

    fn claimed(&self, _dir: &Path, _id: &str) -> Result<bool, Unreadable> {
        Ok(false)
    }

    fn quota(&self, _now: i64) -> String {
        String::new()
    }
}

/// A loopback gateway that answers the profile and an empty list, or
/// 503 to every call while it is down, and records each call's tool
/// and the content of a post. `posts` keeps the arguments of each answered post.
pub(super) struct Gateway {
    pub(super) endpoint: String,
    seen: Arc<Mutex<Vec<String>>>,
    posts: Arc<Mutex<Vec<String>>>,
    down: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Gateway {
    pub(super) fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let port = listener.local_addr().expect("address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let down = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let posts = Arc::new(Mutex::new(Vec::new()));
        let posts_bg = Arc::clone(&posts);
        let (seen_bg, down_bg, stop_bg) = (Arc::clone(&seen), Arc::clone(&down), Arc::clone(&stop));
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let calls = [&*seen_bg, &*posts_bg];
                        answer(stream, calls, down_bg.load(Ordering::Relaxed));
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
            posts,
            down,
            stop,
            handle: Some(handle),
        }
    }

    pub(super) fn seen(&self) -> Vec<String> {
        self.seen.lock().expect("seen").clone()
    }

    pub(super) fn posts(&self) -> Vec<String> {
        self.posts.lock().expect("posts").clone()
    }

    fn set_down(&self, down: bool) {
        self.down.store(down, Ordering::Relaxed);
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn answer(mut stream: TcpStream, [seen, posts]: [&Mutex<Vec<String>>; 2], down: bool) {
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut line = String::new();
    let mut len = 0_usize;
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let header = line.trim_end_matches(['\r', '\n']);
        if header.is_empty() {
            break;
        }
        if let Some((key, value)) = header.split_once(':')
            && key.trim().eq_ignore_ascii_case("content-length")
        {
            len = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0_u8; len];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let request = json::parse(&String::from_utf8_lossy(&body)).ok();
    let call = request
        .as_ref()
        .and_then(|v| v.get("params")?.get("arguments"));
    let tool = call
        .and_then(|v| v.get_str("tool"))
        .unwrap_or("")
        .to_owned();
    let args = call.and_then(|v| v.get("args"));
    let content = args.and_then(|v| v.get_str("content"));
    let id = match request.as_ref().and_then(|v| v.get("id")) {
        Some(Value::Num(id)) => *id,
        _ => 1,
    };
    seen.lock()
        .expect("seen")
        .push(tool.clone() + content.unwrap_or(""));
    let head = |status: &str, kind: &str, len: usize| {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nConnection: close\r\nContent-Length: {len}\r\n\r\n"
        )
    };
    if down {
        let _ = stream.write_all(head("503 Service Unavailable", "text/plain", 0).as_bytes());
        return;
    }
    let text = if tool == LIST_TOOL {
        Value::obj([
            ("items", Value::Arr(Vec::new())),
            ("truncated", Value::Bool(false)),
            ("cursor", Value::Null),
        ])
        .render()
    } else {
        Value::obj([("id", Value::str(FAKE_ACCOUNT))]).render()
    };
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
    let reply = format!("event: message\ndata: {payload}\n\n");
    let _ = stream.write_all(head("200 OK", "text/event-stream", reply.len()).as_bytes());
    if stream.write_all(reply.as_bytes()).is_ok() && content.is_some() {
        posts.lock().expect("posts").extend(args.map(Value::render));
    }
}

#[test]
fn an_episode_the_outbound_pass_opens_is_proved_by_the_profile_per_backoff_step() {
    let gateway = Gateway::new();
    let scratch = ScratchDir::new("drv-reach-step");
    let paths = plant_settings_files(&scratch.root, &gateway.endpoint, true);
    let state = paths.ae_home.join("teams");
    fs::create_dir_all(&state).expect("state");
    let settings = load_settings(&paths.config, &paths.home)
        .expect("settings")
        .expect("present");
    let mut worker = Worker::open(Client::new(settings), &state, T).expect("worker");
    let mut timers = Timers::new(T, Duration::from_mins(1));
    let wake = timers.step(&mut worker, T, &Nobody, &Nobody, &mut |worker, now| {
        // A send of the pass cannot connect: the gateway is gone.
        gateway.set_down(true);
        worker.lose_reach(now);
        // The pass is due again before the second proof.
        Some(Duration::from_secs(2))
    });
    let healthy = gateway.seen();
    assert!(
        healthy.last().is_some_and(|tool| tool == LIST_TOOL),
        "the inbound cycle listed first: {healthy:?}"
    );
    assert_eq!(worker.reach_retry(), Some(Duration::from_secs(1)));
    assert_eq!(wake, T + 1, "the proof is due one backoff step on");
    assert_eq!(
        timers.inbound_due,
        T + 60,
        "the list keeps its own due time"
    );
    let mut passes = Vec::new();
    // The pass is held while the episode is open: it calls nothing.
    let mut held = |_: &mut Worker, now: i64| -> Option<Duration> {
        passes.push(now);
        None
    };
    let wake = timers.step(&mut worker, T + 1, &Nobody, &Nobody, &mut held);
    assert_eq!(wake, T + 2, "the pass is due first");
    let wake = timers.step(&mut worker, T + 2, &Nobody, &Nobody, &mut held);
    assert_eq!(
        wake,
        T + 3,
        "a held pass keeps the proof one backoff step after the last call"
    );
    let mut no_pass =
        |_: &mut Worker, _: i64| -> Option<Duration> { panic!("the outbound pass is not due") };
    let wake = timers.step(&mut worker, T + 3, &Nobody, &Nobody, &mut no_pass);
    assert_eq!(wake, T + 7);
    gateway.set_down(false);
    let wake = timers.step(&mut worker, T + 7, &Nobody, &Nobody, &mut no_pass);
    assert_eq!(worker.reach_retry(), None, "the profile proved the gateway");
    assert_eq!(wake, T + 60, "no proof is due once the episode closed");
    assert_eq!(timers.inbound_due, T + 60);
    assert_eq!(passes, vec![T + 2], "the pass ran once between the proofs");
    let seen = gateway.seen();
    assert_eq!(
        seen[healthy.len()..],
        [PROFILE_TOOL, PROFILE_TOOL, PROFILE_TOOL],
        "each proof was the profile, never the list: {seen:?}"
    );
}

/// A stop recorded while the loop sleeps toward a far wake ends the loop
/// within about one slice, not at the wake.
#[test]
fn a_stop_during_the_sleep_ends_the_loop_within_a_slice() {
    let gateway = Gateway::new();
    let scratch = ScratchDir::new("drv-serve-stop");
    let paths = plant_settings_files(&scratch.root, &gateway.endpoint, true);
    let state = paths.ae_home.join("teams");
    fs::create_dir_all(&state).expect("state");
    let config = paths.config.clone();
    let (done, finished) = std::sync::mpsc::channel();
    let worker_loop = std::thread::spawn(move || {
        let settings = load_settings(&paths.config, &paths.home)
            .expect("settings")
            .expect("present");
        let now = crate::time::Timestamp::now().epoch();
        let mut worker = Worker::open(Client::new(settings.clone()), &state, now).expect("worker");
        let mut pumps = crate::teams::Pumps::new(&state, &settings, now - 600).expect("pumps");
        // A healthy gateway: the next wake is a whole poll away.
        let timers = Timers::new(now, Duration::from_mins(10));
        let code = super::super::serve(
            timers,
            (&mut worker, &mut pumps),
            (&Nobody, &Nobody, &paths),
            &mut Vec::new(),
        );
        let _ = done.send(code);
    });
    // The loop passed its admission and ran a turn once the gateway saw a list.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !gateway.seen().iter().any(|tool| tool == LIST_TOOL) {
        assert!(std::time::Instant::now() < deadline, "the loop ran no turn");
        std::thread::sleep(Duration::from_millis(20));
    }
    let off = fs::read_to_string(&config)
        .expect("config")
        .replace("enabled = true", "enabled = false");
    let staged = config.with_extension("stop");
    fs::write(&staged, off).expect("stage stop");
    fs::rename(&staged, &config).expect("publish stop");
    assert_eq!(
        finished.recv_timeout(Duration::from_secs(20)),
        Ok(0),
        "the loop ended at the next slice after the stop"
    );
    worker_loop.join().expect("loop joined");
}
