//! The sessions a listener keeps: its own thread calls the routes' handlers,
//! so a fault armed on this thread reaches the store.
#![allow(
    clippy::disallowed_methods,
    reason = "tests read back what the listener wrote; the boundary is on product code — see clippy.toml"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::{Duration, Instant};

use super::{
    CHECKPOINT, Followed, KeptSessions, NoProbe, Options, RETRY, Running, Shared, auth, start_inner,
};
use crate::json;
use crate::store::private::{PrivateDir, fault};
use crate::web::clock::{Clock, ManualClock};
use crate::web::http::{Head, Method};
use crate::web::send::{Hooks, Sends};
use crate::web::sessions::{FILE, Record, Store};
use crate::web::state::{Read, Source};

const WALL: u64 = 1_795_000_000;

struct Empty;

impl Source for Empty {
    fn read(&self) -> Read {
        Read::default()
    }
}

/// A state root, its clock and what its listeners told; removed when it drops.
struct Rig {
    root: PathBuf,
    clock: Arc<ManualClock>,
    told: Arc<Mutex<Vec<String>>>,
}

impl Rig {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ae-kept-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("web")).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            root,
            clock: Arc::new(ManualClock::new(1_795_000_000)),
            told: Arc::default(),
        }
    }

    fn store(&self) -> Store {
        let dir = PrivateDir::open(&self.root, "web").unwrap_or_else(|why| panic!("{why}"));
        let lines = Arc::clone(&self.told);
        let say = move |line: &str| lines.lock().unwrap().push(line.to_owned());
        Store::new(dir, Arc::new(say))
    }

    fn listen(&self) -> Listening {
        self.listen_with(None)
    }

    fn listen_with(&self, sends: Option<Sends>) -> Listening {
        self.listen_by(self.clock.clone(), sends)
    }

    fn listen_by(&self, clock: Arc<dyn Clock>, sends: Option<Sends>) -> Listening {
        let store = self.store();
        let records = store.load().unwrap_or_else(|why| panic!("{why}"));
        let running = start_inner(
            Options {
                port: 0,
                clock,
                source: Arc::new(Empty),
                probe: Arc::new(NoProbe),
                links: Arc::new(|_| {}),
                version: "kept-unit".to_owned(),
            },
            sends,
            Some(KeptSessions { store, records }),
        )
        .unwrap_or_else(|why| panic!("start: {why}"));
        Listening(Some(running))
    }

    fn path(&self) -> PathBuf {
        self.root.join("web").join(FILE)
    }

    fn records(&self) -> Vec<Record> {
        self.store().load().unwrap_or_else(|why| panic!("{why}"))
    }

    /// The stamp of the one kept record.
    fn stamp(&self) -> u64 {
        match self.records().as_slice() {
            [record] => record.used,
            other => panic!("not one record: {other:?}"),
        }
    }

    fn told(&self) -> Vec<String> {
        self.told.lock().unwrap().clone()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A listener that is stopped when it drops.
struct Listening(Option<Running>);

impl Drop for Listening {
    fn drop(&mut self) {
        if let Some(running) = self.0.take() {
            running.shutdown();
        }
    }
}

impl Listening {
    fn running(&self) -> &Running {
        self.0.as_ref().expect("listening")
    }

    fn mint(&self) -> String {
        self.running().shared.mint().expect("a code")
    }

    /// The status and, for 200, the secret of one exchange of `code`.
    fn exchange(&self, code: &str) -> (u16, Option<String>) {
        let body = format!("{{\"code\":\"{code}\"}}");
        let reply = self.running().shared.session(body.as_bytes());
        let text = std::str::from_utf8(&reply.body).expect("text");
        let secret = json::parse(text)
            .ok()
            .and_then(|value| value.get_str("session").map(str::to_owned));
        (reply.status, secret)
    }

    fn sign_in(&self) -> String {
        match self.exchange(&self.mint()) {
            (200, Some(secret)) => secret,
            other => panic!("no session: {}", other.0),
        }
    }

    fn live(&self, secret: &str) -> bool {
        self.running().shared.bearer(&carrying(secret))
    }

    /// What an exec does before it replaces the process.
    fn record_uses(&self) {
        let shared = &self.running().shared;
        let (mut auth, at) = shared.locked_now();
        shared.record_uses(&mut auth, at);
    }

    /// The answer of `request`, which finds the credentials locked; the clock
    /// moves by `by` before they are free.
    fn delayed<T: Send + 'static>(
        &self,
        clock: &ManualClock,
        by: Duration,
        request: impl FnOnce(&Shared) -> T + Send + 'static,
    ) -> T {
        let shared = Arc::clone(&self.running().shared);
        let held = self.running().shared.locked();
        let (started, starts) = mpsc::channel();
        let waiting = std::thread::spawn(move || {
            started.send(()).unwrap();
            request(&shared)
        });
        starts.recv().unwrap();
        // Time for the request to reach the lock. A slower one can only pass
        // where it would have failed, never fail where it would have passed.
        std::thread::sleep(Duration::from_millis(200));
        clock.advance(by);
        drop(held);
        waiting.join().unwrap()
    }
}

/// A request that carries `secret`.
fn carrying(secret: &str) -> Head {
    Head {
        method: Method::Get,
        target: "/api/state".to_owned(),
        headers: vec![("authorization".to_owned(), format!("Bearer {secret}"))],
    }
}

#[test]
fn a_session_and_its_last_use_outlive_the_listener_and_a_code_does_not() {
    let rig = Rig::new("restart");
    let first = rig.listen();
    let secret = first.sign_in();
    let unspent = first.mint();
    drop(first);
    let next = rig.listen();
    assert!(next.live(&secret));
    assert!(!next.live(&"0".repeat(64)), "control: another bearer");
    assert_eq!(next.exchange(&unspent), (401, None), "a code ends");
    drop(next);
    rig.clock.advance(Duration::from_secs(43_199));
    assert!(!rig.listen().live(&secret), "12 h rounded up");
}

#[test]
fn uses_are_recorded_at_most_every_290_seconds_and_at_the_exec() {
    let rig = Rig::new("cadence");
    let first = rig.listen();
    let secret = first.sign_in();
    assert_eq!(rig.stamp(), WALL);
    rig.clock
        .advance(CHECKPOINT.saturating_sub(Duration::from_secs(1)));
    assert!(first.live(&secret));
    assert_eq!(rig.stamp(), WALL, "289 s: not due");
    rig.clock.advance(Duration::from_secs(1));
    assert!(!first.live(&"0".repeat(64)));
    assert_eq!(rig.stamp(), WALL, "a refused bearer writes nothing");
    assert!(first.live(&secret));
    assert_eq!(rig.stamp(), WALL + 290);
    rig.clock.advance(Duration::from_secs(100));
    assert!(first.live(&secret));
    assert_eq!(rig.stamp(), WALL + 290, "due again 290 s after that write");
    first.record_uses();
    assert_eq!(rig.stamp(), WALL + 390, "the exec records the last use");
    rig.clock.advance(Duration::from_secs(100));
    first.record_uses();
    assert_eq!(
        rig.stamp(),
        WALL + 390,
        "which is not the time of the write"
    );
    drop(first);
    rig.clock.advance(Duration::from_secs(50));
    let next = rig.listen();
    assert!(next.live(&secret));
    assert_eq!(
        rig.stamp(),
        WALL + 540,
        "the first use of a listener is due"
    );
}

#[test]
fn a_request_that_waited_for_the_lock_is_judged_by_the_time_it_got_it() {
    let rig = Rig::new("waited");
    let first = rig.listen();
    let secret = first.sign_in();
    let carried = carrying(&secret);
    rig.clock
        .advance(auth::IDLE.saturating_sub(Duration::from_secs(10)));
    let live = first.delayed(&rig.clock, Duration::from_secs(20), move |shared| {
        shared.bearer(&carried)
    });
    assert!(!live, "the session lapsed while its request waited");
    let code = first.mint();
    rig.clock
        .advance(auth::CODE_LIFE.saturating_sub(Duration::from_secs(1)));
    let body = format!("{{\"code\":\"{code}\"}}");
    let status = first.delayed(&rig.clock, Duration::from_secs(2), move |shared| {
        shared.session(body.as_bytes()).status
    });
    assert_eq!(status, 401, "so did the code");
}

#[test]
fn a_write_that_waited_for_the_lock_moves_no_other_stamp() {
    let rig = Rig::new("stamps");
    let first = rig.listen();
    let idle = first.sign_in();
    let carried = carrying(&first.sign_in());
    rig.clock.advance(CHECKPOINT);
    let live = first.delayed(&rig.clock, Duration::from_secs(50), move |shared| {
        shared.bearer(&carried)
    });
    assert!(live);
    let stamps: Vec<u64> = rig.records().iter().map(|record| record.used).collect();
    assert_eq!(stamps, [WALL, WALL + 340]);
    rig.clock
        .advance(auth::IDLE.saturating_sub(CHECKPOINT + Duration::from_secs(50)));
    assert!(!rig.listen().live(&idle), "12 h after its own last use");
}

/// Which clock was read, and whether the credentials were locked then.
type Reading = (&'static str, bool);

/// A clock that tells each reading of it.
struct Watched {
    clock: ManualClock,
    shared: Mutex<Weak<Shared>>,
    seen: Mutex<Vec<Reading>>,
}

impl Watched {
    fn tell(&self, which: &'static str) {
        let shared = self.shared.lock().unwrap().upgrade();
        let locked = shared.is_some_and(|shared| shared.auth.try_lock().is_err());
        self.seen.lock().unwrap().push((which, locked));
    }

    fn take(&self) -> Vec<Reading> {
        std::mem::take(&mut self.seen.lock().unwrap())
    }
}

impl Clock for Watched {
    fn now(&self) -> Instant {
        self.tell("now");
        self.clock.now()
    }

    fn epoch(&self) -> i64 {
        self.tell("wall");
        self.clock.epoch()
    }
}

#[test]
fn both_clocks_are_read_under_the_lock_the_wall_first() {
    let rig = Rig::new("clocks");
    let clock = Arc::new(Watched {
        clock: ManualClock::new(1_795_000_000),
        shared: Mutex::default(),
        seen: Mutex::default(),
    });
    let first = rig.listen_by(clock.clone(), None);
    *clock.shared.lock().unwrap() = Arc::downgrade(&first.running().shared);
    let code = first.mint();
    let under = [("wall", true), ("now", true)];
    clock.take();
    let (status, secret) = first.exchange(&code);
    assert_eq!(status, 200);
    assert_eq!(clock.take(), under, "a sign-in");
    clock.clock.advance(CHECKPOINT);
    assert!(first.live(&secret.unwrap()));
    assert_eq!(clock.take(), under, "a use");
    first.record_uses();
    assert_eq!(clock.take(), under, "an exec");
}

/// What the file held when an exec was asked for, and whether the credentials
/// were locked then.
type Seen = Vec<(Vec<u8>, bool)>;

/// An exec that fails, and what it saw.
struct Exec {
    path: PathBuf,
    shared: Mutex<Weak<Shared>>,
    seen: Mutex<Seen>,
}

impl Hooks for Exec {
    fn exec(&self, _: &[String]) -> std::io::Error {
        let shared = self.shared.lock().unwrap().upgrade().expect("a listener");
        let locked = shared.auth.try_lock().is_err();
        self.seen
            .lock()
            .unwrap()
            .push((fs::read(&self.path).unwrap(), locked));
        std::io::Error::other("a test made the exec fail")
    }
}

#[test]
fn an_exec_finds_the_last_use_recorded_and_a_failed_one_serves_on() {
    let rig = Rig::new("exec");
    let exec = Arc::new(Exec {
        path: rig.path(),
        shared: Mutex::default(),
        seen: Mutex::default(),
    });
    let first = rig.listen_with(Some(Sends {
        root: rig.root.clone(),
        hooks: exec.clone(),
    }));
    *exec.shared.lock().unwrap() = Arc::downgrade(&first.running().shared);
    let secret = first.sign_in();
    let signed_in = fs::read(rig.path()).unwrap();
    rig.clock.advance(Duration::from_secs(100));
    assert!(first.live(&secret));
    assert_eq!(fs::read(rig.path()).unwrap(), signed_in, "not due yet");
    let followed = first
        .running()
        .follow(&["ae".to_owned()], Duration::from_secs(30));
    assert_eq!(
        followed,
        Followed::Failed("a test made the exec fail".to_owned())
    );
    assert_eq!(rig.stamp(), WALL + 100);
    let seen = exec.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        [(fs::read(rig.path()).unwrap(), false)],
        "no lock held"
    );
    assert!(first.live(&secret), "it serves on");
}

/// Eight signed-in sessions, least recently used first.
fn eight(listening: &Listening) -> Vec<String> {
    (0..8).map(|_| listening.sign_in()).collect()
}

#[test]
fn a_refused_write_is_503_with_the_code_good_and_every_session_live() {
    for (tag, point) in [
        ("before", fault::Point::BeforeRename),
        ("after", fault::Point::AfterRename),
    ] {
        let rig = Rig::new(tag);
        let first = rig.listen();
        let secrets = eight(&first);
        let old = fs::read(rig.path()).unwrap();
        let code = first.mint();
        fault::arm(point);
        fault::arm(fault::Point::Remove);
        assert_eq!(first.exchange(&code), (503, None), "{tag}");
        assert_eq!(
            fs::read(rig.path()).unwrap() == old,
            tag == "before",
            "{tag}"
        );
        assert!(secrets.iter().all(|secret| first.live(secret)), "{tag}");
        assert_eq!(
            rig.told().len(),
            1,
            "{tag}: the refused sign-in and nothing else"
        );
        assert!(
            rig.told()[0].starts_with("ae web: sign-in refused: "),
            "{tag}"
        );
        rig.clock.advance(RETRY);
        assert!(first.live(&secrets[0]), "{tag}");
        let kept = rig.records();
        assert_eq!(kept.len(), 8, "{tag}");
        assert!(rig.listen().live(&secrets[1]), "{tag}: the old set is back");
        let (status, ninth) = first.exchange(&code);
        assert_eq!(status, 200, "{tag}: the code stayed good");
        assert!(first.live(&ninth.unwrap()), "{tag}");
        assert!(!first.live(&secrets[1]), "{tag}: now the oldest is gone");
        assert!(
            !rig.listen().live(&secrets[1]),
            "{tag}: after a restart too"
        );
    }
}

#[test]
fn a_removal_that_is_not_proven_to_last_is_503_with_the_code_good_and_every_session_live() {
    let rig = Rig::new("unsynced");
    let first = rig.listen();
    let secrets = eight(&first);
    let code = first.mint();
    fault::arm(fault::Point::BeforeRename);
    fault::arm(fault::Point::AfterRemove);
    assert_eq!(first.exchange(&code), (503, None));
    assert!(!rig.path().exists(), "the unlink took effect");
    assert!(secrets.iter().all(|secret| first.live(secret)));
    assert_eq!(
        rig.records(),
        Vec::new(),
        "nothing is written before the retry"
    );
    let (status, ninth) = first.exchange(&code);
    assert_eq!(status, 200, "the code stayed good");
    assert!(first.live(&ninth.unwrap()));
    assert!(!first.live(&secrets[0]), "now the oldest is gone");
    assert_eq!(rig.records().len(), 8);
}

#[test]
fn a_refused_set_is_written_again_no_sooner_than_ten_seconds_later() {
    let rig = Rig::new("retry");
    let first = rig.listen();
    let secrets = eight(&first);
    let old = rig.records();
    let code = first.mint();
    fault::arm(fault::Point::AfterRename);
    fault::arm(fault::Point::Remove);
    assert_eq!(first.exchange(&code).0, 503);
    let candidate = rig.records();
    assert_ne!(candidate, old);
    rig.clock
        .advance(RETRY.saturating_sub(Duration::from_secs(1)));
    assert!(first.live(&secrets[0]));
    assert_eq!(rig.records(), candidate, "9 s");
    rig.clock.advance(Duration::from_secs(1));
    fault::arm(fault::Point::BeforeRename);
    assert!(first.live(&secrets[0]));
    assert_eq!(rig.records(), candidate, "a failed retry");
    rig.clock
        .advance(RETRY.saturating_sub(Duration::from_secs(1)));
    assert!(first.live(&secrets[0]));
    assert_eq!(rig.records(), candidate, "9 s after that");
    rig.clock.advance(Duration::from_secs(1));
    assert!(first.live(&secrets[0]));
    let verifiers = |records: Vec<Record>| {
        let mut all: Vec<Vec<u8>> = records.into_iter().map(|record| record.verifier).collect();
        all.sort();
        all
    };
    assert_eq!(verifiers(rig.records()), verifiers(old));
}

#[test]
fn a_write_that_fails_with_the_old_file_gone_signs_in_for_this_process_only() {
    let rig = Rig::new("memory");
    let first = rig.listen();
    let old = first.sign_in();
    let code = first.mint();
    fault::arm(fault::Point::BeforeRename);
    let (status, secret) = first.exchange(&code);
    assert_eq!(status, 200);
    let secret = secret.unwrap();
    assert!(!rig.path().exists(), "nothing old can come back");
    assert!(first.live(&secret) && first.live(&old));
    assert_eq!(first.exchange(&code), (401, None), "the code is spent");
    assert!(!rig.listen().live(&secret), "not kept");
    let told = rig.told();
    assert_eq!(told.len(), 1);
    assert!(told[0].starts_with("ae web: sign-ins are not kept: rename: "));
    rig.clock.advance(RETRY);
    assert!(first.live(&secret));
    assert!(
        rig.listen().live(&secret),
        "kept again once a write succeeds"
    );
}

#[test]
fn a_listener_without_a_store_signs_in_and_writes_nothing() {
    let rig = Rig::new("none");
    let running = start_inner(
        Options {
            port: 0,
            clock: rig.clock.clone(),
            source: Arc::new(Empty),
            probe: Arc::new(NoProbe),
            links: Arc::new(|_| {}),
            version: "kept-unit".to_owned(),
        },
        None,
        None,
    )
    .unwrap_or_else(|why| panic!("start: {why}"));
    let first = Listening(Some(running));
    let secret = first.sign_in();
    rig.clock.advance(CHECKPOINT);
    assert!(first.live(&secret));
    assert!(!rig.path().exists());
}
