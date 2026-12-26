//! Frozen bridgeguard acceptance, the timer (ruling G2b of 26 Dec 2026): the guard's check and its
//! send wait for no tmux call. The real `pump`, the loopback Telegram and a real `tmux` client that
//! hangs: the recorded server is a socket that takes the connection and never answers.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real scratch files; the boundary is about PRODUCT code"
)]

use super::{Knobs, Paths, Relay};
use crate::telegram::tests::{CHAT, FAKE_TOKEN, Fake, Reply};
use crate::time::Timestamp;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const UUID: &str = "01950000-0000-7000-8000-0000000000c3";
const PATIENCE: Duration = Duration::from_secs(20);

/// A new private directory in the lane's own `TMUX_TMPDIR`, as `quietwd_spec`'s rig makes it. The
/// lane sweep removes it when a killed test could not, and an existing directory is never taken.
fn lane_root(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let lane = std::env::var_os("TMUX_TMPDIR")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .expect("run the bridgeguard acceptance through the test lane");
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = lane.join(format!("bgp-{}-{next}-{tag}", std::process::id()));
    std::fs::create_dir(&root).expect("exclusive fixture directory");
    root
}

struct Root(PathBuf);

impl Root {
    /// A state root whose orchestrator seat is recorded on the socket `s` under it.
    fn new(tag: &str) -> Self {
        let root = lane_root(tag);
        assert!(
            root.join("s").as_os_str().len() < 100,
            "private socket path too long"
        );
        let dir = root.join("sessions/orchestrator");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(root.join("telegram")).unwrap();
        let token = root.join("token");
        std::fs::write(&token, FAKE_TOKEN).unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(
            root.join("config"),
            format!(
                "[telegram]\nenabled = true\ntoken_file = \"{}\"\nchat_id = \"{CHAT}\"\n",
                token.display()
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("meta"),
            format!(
                "schema=2\nsession=orchestrator\nsession_id={UUID}\nseat.main=lead\n\
                 profile.main=claude\nagent_bin.main=claude\nlaunch_id.main=launch-1\n\
                 meta_agent=true\nlocal_config={root}/orchestrator.config\n\
                 tmux_server_kind=socket\ntmux_server={root}/s\n",
                root = root.display()
            ),
        )
        .unwrap();
        Self(root)
    }

    /// An automatic restart failed a minute ago and left the seat down: owed at once.
    fn failed_restart(&self) {
        let row = |ago: i64, actor: &str, action: &str, reference: &str, more: &str| {
            let line = format!(
                r#"{{"ts":"{}","actor":"{actor}","action":"{action}","target":"orchestrator","ref":"{reference}","target_session":"orchestrator","target_session_id":"{UUID}"{more}}}"#,
                Timestamp::from_epoch(Timestamp::now().epoch() - ago)
            );
            crate::events::Event::parse_line(&line).expect("fixture: a readable journal row");
            line + "\n"
        };
        let journal = [
            row(600, "human", "session-start", "start:1", ""),
            row(62, "watchdog", "orchestrator-restart", "watchdog:1", ""),
            row(
                60,
                "watchdog",
                "orchestrator-restart-result",
                "watchdog:1",
                r#","summary":"The seat was gone. ae: restart FAILED — the orchestrator is stopped. A second call can start it at once. The start failed because the profile is gone.""#,
            ),
        ]
        .concat();
        let events = self
            .0
            .join("sessions/orchestrator")
            .join(crate::store::EVENTS);
        std::fs::write(events, journal).unwrap();
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Ends the pump and the hanging client when dropped, so a failed assertion leaves neither.
struct Halt<'a> {
    stop: &'a AtomicBool,
    listener: Option<UnixListener>,
    held: Vec<UnixStream>,
}

impl Halt<'_> {
    /// Hold every client that connected so far, unanswered.
    fn hold(&mut self) {
        while let Some(Ok((client, _))) = self.listener.as_ref().map(UnixListener::accept) {
            self.held.push(client);
        }
    }
}

impl Drop for Halt<'_> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.listener = None;
        self.held.clear();
    }
}

fn relay(root: &Root) -> Relay {
    Relay::new(
        i64::MIN,
        root.0.join("config"),
        crate::telegram::scope::Scope::default(),
        crate::settings_menu::role_holder,
    )
}

fn notices(fake: &Fake) -> Vec<String> {
    fake.requests()
        .iter()
        .filter(|seen| seen.path.ends_with("/sendMessage"))
        .map(|seen| crate::json::parse(&seen.body).expect("a JSON body"))
        .map(|body| body.get_str("text").unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn a_tmux_listing_that_never_returns_does_not_silence_the_guard() {
    // Wrong implementations caught: the check after `forward` in the pump's own loop, and a check
    // that asks tmux itself.
    let root = Root::new("hang");
    root.failed_restart();
    let listener = UnixListener::bind(root.0.join("s")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let fake = Fake::start(vec![Reply::ok()]);
    let api = fake.api();
    let paths = Paths::under(&root.0);
    let knobs = Knobs {
        guard_interval: Duration::from_millis(100),
        ..Knobs::default()
    };
    let relay = relay(&root);
    let stop = AtomicBool::new(false);
    let returned = AtomicBool::new(false);

    std::thread::scope(|scope| {
        let mut halt = Halt {
            stop: &stop,
            listener: Some(listener),
            held: Vec::new(),
        };
        let pumping = scope.spawn(|| {
            let outcome = super::pump(
                &api,
                &paths,
                knobs,
                &relay,
                None,
                &stop,
                &mut Vec::<u8>::new(),
            );
            returned.store(true, Ordering::Relaxed);
            outcome
        });
        let until = Instant::now() + PATIENCE;
        while halt.held.is_empty() || notices(&fake).is_empty() {
            halt.hold();
            assert!(
                Instant::now() < until,
                "clients that wait for tmux: {}, notices: {:?}",
                halt.held.len(),
                notices(&fake)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // The first listing still hangs, and many checks later there is still one notice.
        std::thread::sleep(Duration::from_secs(1));
        halt.hold();
        assert_eq!(halt.held.len(), 1, "the first listing never returned");
        assert!(!returned.load(Ordering::Relaxed));
        let told = notices(&fake);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].to_lowercase().contains("orchestrator"), "{told:?}");
        drop(halt);
        assert_eq!(pumping.join().unwrap().unwrap(), 0);
    });
}

#[test]
fn the_guard_checks_each_minute_and_does_not_hold_up_the_end_of_the_bridge() {
    let root = Root::new("end");
    std::fs::remove_dir_all(root.0.join("sessions/orchestrator")).unwrap();
    let fake = Fake::start(vec![Reply::ok()]);
    let api = fake.api();
    let paths = Paths::under(&root.0);
    let relay = relay(&root);
    let stop = AtomicBool::new(false);
    assert_eq!(Knobs::default().guard_interval, Duration::from_mins(1));

    std::thread::scope(|scope| {
        let halt = Halt {
            stop: &stop,
            listener: None,
            held: Vec::new(),
        };
        let pumping = scope.spawn(|| {
            super::pump(
                &api,
                &paths,
                Knobs::default(),
                &relay,
                None,
                &stop,
                &mut Vec::<u8>::new(),
            )
        });
        std::thread::sleep(Duration::from_millis(500));
        drop(halt);
        let asked = Instant::now();
        assert_eq!(pumping.join().unwrap().unwrap(), 0);
        assert!(
            asked.elapsed() < Duration::from_secs(10),
            "the pump waited for the guard's next minute: {:?}",
            asked.elapsed()
        );
    });
    assert_eq!(notices(&fake), Vec::<String>::new());
}
