//! The authenticated state handler drives the actual watch. Manual time
//! isolates the 5 s cadence, 15 s freshness and 60 s idle bound from scheduling.

use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use ae::json::Value;
use ae::web::clock::{Clock as _, ManualClock};
use ae::web::fleet::{Count, Watch};
use ae::web::server::{self, NoProbe, Options, Running};
use ae::web::state::LiveSource;

use super::{WAIT, Web, await_evidence, cli};

// Longer than multiple idle-watcher ticks. This is also the scheduling margin
// for a negative arm, with the clock itself staying at the chosen instant.
const QUIET: Duration = Duration::from_millis(850);

struct Listener(Option<Running>);

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(running) = self.0.take() {
            running.shutdown();
        }
    }
}

fn listener(root: &Path, clock: Arc<ManualClock>, watch: Watch) -> (Listener, Web) {
    let running = Listener(Some(
        server::start(Options {
            port: 0,
            clock,
            source: Arc::new(
                LiveSource::new(root.to_path_buf(), root.join("config")).counting(watch),
            ),
            probe: Arc::new(NoProbe),
            links: Arc::new(|_| {}),
            version: "web-fleet-clock".into(),
        })
        .unwrap_or_else(|error| panic!("start fixture listener: {error}")),
    ));
    let listener = running.0.as_ref().unwrap_or_else(|| panic!("listener"));
    let link = listener.link();
    let (_, code) = link
        .split_once("#c=")
        .unwrap_or_else(|| panic!("fixture link"));
    let client = Web::login(listener.addr().port(), code);
    (running, client)
}

#[test]
fn only_authenticated_state_polls_keep_the_fleet_watch_active() {
    let root = cli::OwnedScratch::root("wp3", "clock");
    let clock = Arc::new(ManualClock::new(1_795_000_000));
    let base = clock.now();
    let seen_clock = Arc::clone(&clock);
    let (send, received) = mpsc::channel();
    let watch = Watch::start(clock.clone(), move || {
        let _ = send.send(seen_clock.now().duration_since(base).as_millis());
        None
    })
    .unwrap_or_else(|error| panic!("start fixture watch: {error}"));
    let (_running, client) = listener(root.path(), clock.clone(), watch);
    let quiet = |why| {
        assert_eq!(
            received.recv_timeout(QUIET),
            Err(mpsc::RecvTimeoutError::Timeout),
            "{why}"
        );
    };
    let read = |at| {
        assert_eq!(
            received.recv_timeout(WAIT),
            Ok(at),
            "expected a fleet read at {at} ms"
        );
    };

    quiet("a listener with no page polls reads no fleet");
    let first = client.state(None);
    let etag = first
        .header("etag")
        .unwrap_or_else(|| panic!("initial ETag"));
    read(0);
    quiet("a single poll cannot start two reads at one instant");

    // Still inside the state cache's 1 s cadence: this 304 cannot reread it.
    clock.advance(Duration::from_millis(500));
    let cached = client.state(Some(etag));
    assert!(cached.head.starts_with("HTTP/1.1 304 "));
    clock.advance(Duration::from_secs(4));
    quiet("another poll cannot start a read before five seconds");
    clock.advance(Duration::from_millis(500));
    read(5_000);
    quiet("a completed read waits at least one cadence");

    // The initial 200 has expired. Only the 304 is younger than 60 s.
    clock.advance(Duration::from_millis(55_250));
    read(60_250);
    quiet("only one read is due after a large clock step");

    clock.advance(Duration::from_secs(5));
    let denied = client.request("GET", "/api/state", "", "");
    assert!(denied.head.starts_with("HTTP/1.1 401 "));
    let topic = client.authenticated("/api/topic/missing", None);
    assert!(topic.head.starts_with("HTTP/1.1 404 "));
    quiet("after 60 seconds neither a denied state poll nor a topic GET renews the watch");

    clock.advance(Duration::from_millis(4_750));
    assert!(client.state(Some(etag)).head.starts_with("HTTP/1.1 304 "));
    read(70_000);
}

#[test]
fn a_held_refresh_keeps_a_fresh_count_and_expires_a_stale_count() {
    let root = cli::OwnedScratch::root("wp3", "stale");
    let clock = Arc::new(ManualClock::new(1_795_000_000));
    let known = Count {
        sessions: 1,
        agents: 4,
        working: 2,
        background: 0,
        needy: 1,
        partial: false,
        unavailable: false,
        unread_relays: None,
        dead: Vec::new(),
        dead_total: 0,
    };
    let (entered, witnessed) = mpsc::channel();
    let (release, held) = mpsc::channel::<()>();
    let mut first = Some(known.clone());
    let watch = Watch::start(clock.clone(), move || {
        if let Some(count) = first.take() {
            return Some(count);
        }
        let _ = entered.send(());
        let _ = held.recv_timeout(WAIT);
        None
    })
    .unwrap_or_else(|error| panic!("start fixture watch: {error}"));
    watch.ask();
    await_evidence(WAIT, || watch.count().filter(|count| *count == known))
        .unwrap_or_else(|| panic!("initial fleet count did not finish"));
    let (_running, client) = listener(root.path(), clock.clone(), watch);

    clock.advance(Duration::from_secs(14));
    witnessed
        .recv_timeout(WAIT)
        .unwrap_or_else(|error| panic!("second read was not held: {error}"));
    assert_eq!(
        client
            .state(None)
            .json()
            .get("fleet")
            .and_then(|v| v.get("agents")),
        Some(&Value::Num(4)),
        "a 14-second-old count stays visible during a held refresh"
    );
    clock.advance(Duration::from_secs(2));
    assert_eq!(
        client.state(None).json().get("fleet"),
        Some(&Value::Null),
        "a 16-second-old count expires during a held refresh"
    );
    drop(release);
}
