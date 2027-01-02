//! Frozen T5a acceptance tests (black-box binary, private tmux sockets, and loopback listener).
//!
//! Oracle: `plan-r3.md` §6 I1-I9 + Addenda 1-3, `interface-r3.md`, and design §2.11 / AT18.

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests manage private scratch files, sockets, FIFOs, and loopback listeners"
)]

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read as _};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::cli::{OwnedScratch, bounded};
use super::parity::Invocation;
use super::parity::capture::raw;
use super::phase2::{run_tmux, tmux_present};

const FAKE_KEY: &str = "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef";
const FAKE_ACCOUNT: &str = "acct-00000000-0000-0000-0000-000000000001";
const FAKE_TEAM: &str = "team-synthetic-alpha-001";
const FAKE_CHANNEL: &str = "19:synthetic-channel-001@thread.example";
const STAMP_ONE: &str = "0199c0de-1111-4890-abcd-ef0123456789";
const CHILD_BOUND: Duration = Duration::from_secs(15);

struct ProbeListener {
    port: u16,
    accepts: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

#[allow(
    clippy::expect_used,
    reason = "integration test fixture helper fails fast on setup/IO errors"
)]
impl ProbeListener {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().expect("listener addr").port();
        listener.set_nonblocking(true).expect("set nonblocking");
        let accepts = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let accepts_bg = Arc::clone(&accepts);
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        accepts_bg.fetch_add(1, Ordering::SeqCst);
                        drop(stream);
                    }
                    Err(why) if why.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            accepts,
            stop,
            handle: Some(handle),
        }
    }

    fn endpoint(&self) -> String {
        format!("https://127.0.0.1:{}/mcp", self.port)
    }

    fn accepts(&self) -> usize {
        self.accepts.load(Ordering::SeqCst)
    }

    fn wait_accept(&self, limit: Duration) -> bool {
        let started = Instant::now();
        while started.elapsed() <= limit {
            if self.accepts() >= 1 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        false
    }
}

impl Drop for ProbeListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct Rig {
    scratch: OwnedScratch,
    home: PathBuf,
    ae_home: PathBuf,
    config: PathBuf,
    key_file: PathBuf,
    target_file: PathBuf,
    sock1: PathBuf,
    sock2: PathBuf,
    listener: ProbeListener,
}

#[allow(
    clippy::expect_used,
    reason = "integration test fixture helper fails fast on setup/IO errors"
)]
impl Rig {
    fn new(tag: &str) -> Self {
        let scratch = OwnedScratch::root("t5a", tag);
        assert!(
            tmux_present(scratch.path()),
            "tmux is not runnable here, so Teams lifecycle tests cannot run"
        );
        let root = scratch.path().to_path_buf();
        let home = root.join("h");
        let ae_home = root.join("ae");
        fs::create_dir(&home).expect("create home");
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("chmod home");
        fs::create_dir(&ae_home).expect("create ae_home");
        let key_file = home.join("gateway.key");
        fs::write(&key_file, format!("{FAKE_KEY}\n")).expect("write key");
        fs::set_permissions(&key_file, fs::Permissions::from_mode(0o600)).expect("chmod key");
        let target_file = home.join("teams-target.env");
        fs::write(
            &target_file,
            format!("TEAMS_TEAM_ID={FAKE_TEAM}\nTEAMS_CHANNEL_ID={FAKE_CHANNEL}\n"),
        )
        .expect("write target");
        fs::set_permissions(&target_file, fs::Permissions::from_mode(0o600)).expect("chmod target");
        let config = ae_home.join("config");
        let sock1 = root.join("s1");
        let sock2 = root.join("s2");
        Self {
            scratch,
            home,
            ae_home,
            config,
            key_file,
            target_file,
            sock1,
            sock2,
            listener: ProbeListener::start(),
        }
    }

    fn write_teams_config(&self, enabled: bool) {
        let mut text = String::new();
        let _ = writeln!(text, "[workspace]\nmain = lead\n\n[teams]");
        let _ = writeln!(text, "enabled = {enabled}");
        let _ = writeln!(text, "endpoint = {}", self.listener.endpoint());
        let _ = writeln!(text, "key_file = {}", self.key_file.display());
        let _ = writeln!(text, "target_file = {}", self.target_file.display());
        let _ = writeln!(text, "account_id = {FAKE_ACCOUNT}");
        let _ = writeln!(text, "allowed_user_ids = {FAKE_ACCOUNT}");
        let _ = writeln!(text, "call_tool = example__call_tool");
        let _ = writeln!(text, "tool_arg = tool");
        let _ = writeln!(text, "args_arg = args");
        let _ = writeln!(text, "query_arg = query_note");
        let _ = writeln!(text, "context_arg = call_note");
        let _ = writeln!(text, "profile_tool = example__profile__me");
        let _ = writeln!(text, "list_tool = example__channel__list");
        let _ = writeln!(text, "send_tool = example__channel__post");
        let _ = writeln!(text, "self_marker = [example-bridge-marker]");
        let _ = writeln!(text, "poll_secs = 60");
        let _ = writeln!(text, "scope = orchestrator");
        fs::write(&self.config, text).expect("write config");
    }

    fn teams_dir(&self) -> PathBuf {
        self.ae_home.join("teams")
    }

    fn raw_runner(&self, args: &[&str]) -> super::cli::Runner {
        let mut runner = super::cli::ae();
        runner
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_TMUX_SERVER_KIND")
            .env_remove("AE_TMUX_SERVER")
            .env("HOME", &self.home)
            .env("AE_HOME", &self.ae_home)
            .env("CONFIG_FILE", &self.config)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .args(args);
        runner
    }

    fn teams_runner(&self, sock: &Path, sub: &[&str]) -> super::cli::Runner {
        let cfg = self.config.display().to_string();
        let home = self.home.display().to_string();
        let sock_str = sock.display().to_string();
        let mut args: Vec<&str> = Vec::with_capacity(sub.len() + 8);
        args.extend_from_slice(sub);
        args.extend_from_slice(&[
            "--config",
            &cfg,
            "--home",
            &home,
            "--server-kind",
            "socket",
            "--server",
            &sock_str,
        ]);
        self.raw_runner(&args)
    }

    fn run_teams(&self, sock: &Path, sub: &[&str]) -> (i32, String, String) {
        let child = self
            .teams_runner(sock, sub)
            .spawn()
            .expect("spawn ae teams");
        let output = bounded(child, CHILD_BOUND).expect("ae teams exceeded 15s bound");
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn run_daemon_direct(&self, sock: &Path, config: &Path, stamp: &str) -> (i32, String, String) {
        let ae_home = self.ae_home.display().to_string();
        let cfg = config.display().to_string();
        let home = self.home.display().to_string();
        let sock_str = sock.display().to_string();
        let child = self
            .raw_runner(&[
                "_teams-run",
                &ae_home,
                "--config",
                &cfg,
                "--home",
                &home,
                "--server-kind",
                "socket",
                "--server",
                &sock_str,
                "--stamp",
                stamp,
            ])
            .spawn()
            .expect("spawn _teams-run");
        let output = bounded(child, CHILD_BOUND).expect("_teams-run exceeded 15s bound");
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        for sock in [&self.sock1, &self.sock2] {
            let out = self.scratch.path().join("clean-out");
            let err = self.scratch.path().join("clean-err");
            let inv = Invocation::new("tmux")
                .arg("-S")
                .arg(sock)
                .arg("kill-server");
            let _ = raw::run(&inv, self.scratch.path(), &out, &err);
        }
    }
}

#[allow(
    clippy::expect_used,
    reason = "integration test fixture helper fails fast on setup/IO errors"
)]
fn read_text(path: &Path) -> String {
    let mut file = fs::File::open(path).expect("open text file");
    let mut text = String::new();
    file.read_to_string(&mut text).expect("read text file");
    text
}

#[allow(
    clippy::expect_used,
    reason = "integration test fixture helper fails fast on setup/IO errors"
)]
fn read_bytes(path: &Path) -> Vec<u8> {
    let mut file = fs::File::open(path).expect("open byte file");
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).expect("read byte file");
    bytes
}

fn plant_session(sock: &Path, name: &str, scratch: &Path) {
    let (ok, out) = run_tmux(
        &[
            "-S".to_owned(),
            sock.display().to_string(),
            "new-session".to_owned(),
            "-d".to_owned(),
            "-s".to_owned(),
            name.to_owned(),
            "exec sleep 60".to_owned(),
        ],
        scratch,
    );
    assert!(ok, "plant session {name}: {out}");
}

fn exact_tmux_sessions(sock: &Path, scratch: &Path) -> Vec<String> {
    let args = [
        "-S".to_owned(),
        sock.display().to_string(),
        "list-sessions".to_owned(),
        "-F".to_owned(),
        "#{session_name}".to_owned(),
    ];
    let (ok, out) = run_tmux(&args, scratch);
    assert!(ok, "list-sessions failed on {}: {out}", sock.display());
    out.lines().map(ToOwned::to_owned).collect()
}

fn tmux_pane_pid(sock: &Path, session: &str, scratch: &Path) -> Option<u32> {
    let args = [
        "-S".to_owned(),
        sock.display().to_string(),
        "list-panes".to_owned(),
        "-t".to_owned(),
        session.to_owned(),
        "-F".to_owned(),
        "#{pane_pid}".to_owned(),
    ];
    let (ok, out) = run_tmux(&args, scratch);
    ok.then(|| out.trim().parse().ok()).flatten()
}

#[allow(
    clippy::expect_used,
    reason = "integration test fixture helper fails fast on setup/IO errors"
)]
fn parse_owner(text: &str) -> (String, u32, String) {
    let row = text.strip_suffix('\n').expect("owner ends with LF");
    let fields: Vec<&str> = row.split('\t').collect();
    assert_eq!(fields.len(), 8, "owner must hold 8 tab fields: {text:?}");
    assert_eq!(fields[0], "v1");
    let pid = fields[4].parse().expect("owner pid");
    (fields[1].to_owned(), pid, fields[6].to_owned())
}

/// Plan item I1 and addendum 3: default off creates no state or calls; unreadable `_teams-run` fails non-zero.
#[test]
fn i1_default_off_creates_no_state_and_distinguishes_unreadable_config() {
    let rig = Rig::new("i1");
    let initial = "[workspace]\nmain = lead\n";
    fs::write(&rig.config, initial).expect("write non-teams config");

    for sub in [vec!["teams"], vec!["teams", "status"]] {
        let (code, out, err) = rig.run_teams(&rig.sock1, &sub);
        assert_eq!(code, 0, "default-off status failed: {err}");
        assert!(out.contains("not configured"), "missing text: {out}");
    }

    let (code, _, err) = rig.run_teams(&rig.sock1, &["teams", "start"]);
    assert_ne!(code, 0, "start without [teams] must fail");
    assert!(err.contains("ae teams: not configured"), "err: {err}");

    let (code, out, err) = rig.run_teams(&rig.sock1, &["teams", "stop"]);
    assert_eq!(code, 0, "stop without [teams] failed: {err}");
    assert!(out.contains("ae teams: was not running"), "out: {out}");

    let (code, _, err) = rig.run_daemon_direct(&rig.sock1, &rig.config, STAMP_ONE);
    assert_eq!(code, 0, "disabled _teams-run must exit 0: {err}");
    assert!(!rig.teams_dir().exists(), "no teams/ dir may be created");
    assert_eq!(read_bytes(&rig.config), initial.as_bytes());
    assert_eq!(rig.listener.accepts(), 0, "zero gateway calls");

    let cfg_dir = rig.scratch.path().join("cfg-dir");
    fs::create_dir(&cfg_dir).expect("create dir at config path");
    let (code, _, _) = rig.run_daemon_direct(&rig.sock1, &cfg_dir, STAMP_ONE);
    assert_ne!(code, 0, "unreadable config _teams-run must exit non-zero");
    assert!(!rig.teams_dir().exists(), "still no teams/ dir created");
    assert_eq!(
        rig.listener.accepts(),
        0,
        "zero gateway calls on unreadable"
    );
}

/// Plan item I2: cold-socket start is acknowledged, owner names its socket, and sequential starts defer.
#[test]
fn i2_cold_start_acknowledged_and_sequential_starts_keep_one_daemon() {
    let rig = Rig::new("i2");
    rig.write_teams_config(false);

    let (code, out, err) = rig.run_teams(&rig.sock1, &["teams", "start"]);
    assert_eq!(code, 0, "cold start failed: {err}");
    assert!(
        out.contains("ae teams: started (tmux session ae-teams)"),
        "unexpected start stdout: {out}"
    );
    assert!(
        rig.listener.wait_accept(Duration::from_secs(10)),
        "live daemon must enter loop and attempt a gateway call"
    );

    let (socket_str, pid1, stamp1) = parse_owner(&read_text(&rig.teams_dir().join("owner")));
    assert_eq!(
        fs::canonicalize(&socket_str).expect("recorded socket canonical"),
        fs::canonicalize(&rig.sock1).expect("sock1 canonical"),
        "owner record must name the physical socket of sock1"
    );

    let (code, out, _) = rig.run_teams(&rig.sock1, &["teams", "status"]);
    assert_eq!(code, 0);
    assert!(
        out.contains(&format!("daemon running (pid {pid1})")),
        "{out}"
    );

    for sock in [&rig.sock1, &rig.sock2] {
        let (code, out, err) = rig.run_teams(sock, &["teams", "start"]);
        assert_eq!(code, 0, "sequential start failed: {err}");
        assert!(
            out.contains(&format!("ae teams: already running (pid {pid1})")),
            "second start did not defer: {out}"
        );
    }

    assert_eq!(
        exact_tmux_sessions(&rig.sock1, rig.scratch.path()),
        vec!["ae-teams"]
    );
    assert!(!rig.sock2.exists(), "cold sock2 must remain absent");
    let (_, pid_after, stamp_after) = parse_owner(&read_text(&rig.teams_dir().join("owner")));
    assert_eq!((pid_after, stamp_after), (pid1, stamp1));
    assert_eq!(
        tmux_pane_pid(&rig.sock1, "ae-teams", rig.scratch.path()),
        Some(pid1)
    );
}

/// Plan item I3: simultaneous starts on two live servers yield one `ae-teams` session and one owner pid.
#[test]
fn i3_concurrent_starts_across_two_servers_yield_one_daemon() {
    let rig = Rig::new("i3");
    rig.write_teams_config(false);
    plant_session(&rig.sock1, "anchor1", rig.scratch.path());
    plant_session(&rig.sock2, "anchor2", rig.scratch.path());
    let barrier = Arc::new(Barrier::new(2));

    let mut r1 = rig.teams_runner(&rig.sock1, &["teams", "start"]);
    let mut r2 = rig.teams_runner(&rig.sock2, &["teams", "start"]);
    let b1 = Arc::clone(&barrier);
    let b2 = Arc::clone(&barrier);

    let h1 = std::thread::spawn(move || {
        b1.wait();
        let child = r1.spawn().expect("spawn start 1");
        bounded(child, CHILD_BOUND).expect("start 1 exceeded 15s bound")
    });
    let h2 = std::thread::spawn(move || {
        b2.wait();
        let child = r2.spawn().expect("spawn start 2");
        bounded(child, CHILD_BOUND).expect("start 2 exceeded 15s bound")
    });

    let o1 = h1.join().expect("join start 1");
    let o2 = h2.join().expect("join start 2");
    let (_, owner_pid, _) = parse_owner(&read_text(&rig.teams_dir().join("owner")));

    let pairs: Vec<(bool, String, String)> = [o1, o2]
        .into_iter()
        .map(|o| {
            (
                o.status.success(),
                String::from_utf8_lossy(&o.stdout).into_owned(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
            )
        })
        .collect();
    let started = pairs
        .iter()
        .filter(|(ok, out, _)| *ok && out.contains("ae teams: started (tmux session ae-teams)"))
        .count();
    let loser_ok = pairs.iter().filter(|(ok, out, err)| {
        (*ok && out.contains(&format!("ae teams: already running (pid {owner_pid})")))
            || (!*ok && err.contains("ae teams: busy"))
    });
    assert_eq!(started, 1, "expected one starter: {pairs:?}");
    assert_eq!(loser_ok.count(), 1, "expected one valid loser: {pairs:?}");

    let s1 = exact_tmux_sessions(&rig.sock1, rig.scratch.path());
    let s2 = exact_tmux_sessions(&rig.sock2, rig.scratch.path());
    assert!(s1.iter().any(|s| s == "anchor1"));
    assert!(s2.iter().any(|s| s == "anchor2"));
    let teams_count = s1
        .iter()
        .chain(s2.iter())
        .filter(|s| *s == "ae-teams")
        .count();
    assert_eq!(teams_count, 1, "exactly one ae-teams across both servers");
    let live_pid = tmux_pane_pid(&rig.sock1, "ae-teams", rig.scratch.path())
        .or_else(|| tmux_pane_pid(&rig.sock2, "ae-teams", rig.scratch.path()));
    assert_eq!(live_pid, Some(owner_pid));
}

/// Plan item I4: `_teams-run` refuses with zero gateway calls when `owner.lock` is held.
#[test]
fn i4_teams_run_while_owner_lock_held_refuses_with_zero_calls() {
    let rig = Rig::new("i4");
    rig.write_teams_config(true);
    fs::create_dir_all(rig.teams_dir()).expect("create teams dir");
    let _held = ae::store::lock(&rig.teams_dir().join("owner.lock"), Duration::ZERO)
        .expect("hold owner lock");

    let (code, _, err) = rig.run_daemon_direct(&rig.sock1, &rig.config, STAMP_ONE);
    assert_ne!(code, 0, "daemon must refuse when owner.lock is held");
    assert!(
        err.contains("teams: another bridge owns this state root"),
        "unexpected stderr: {err}"
    );
    assert_eq!(rig.listener.accepts(), 0, "zero gateway calls");
}

/// Plan item I5: stop from another server with a same-name decoy kills the recorded daemon and disables intent.
#[test]
fn i5_stop_from_another_server_kills_recorded_daemon_and_disables_intent() {
    let rig = Rig::new("i5");
    rig.write_teams_config(false);
    plant_session(&rig.sock1, "anchor", rig.scratch.path());
    let (code, _, err) = rig.run_teams(&rig.sock1, &["teams", "start"]);
    assert_eq!(code, 0, "start failed: {err}");

    plant_session(&rig.sock2, "ae-teams", rig.scratch.path());
    plant_session(&rig.sock2, "unrelated", rig.scratch.path());

    let (code, out, err) = rig.run_teams(&rig.sock2, &["teams", "stop"]);
    assert_eq!(code, 0, "cross-server stop failed: {err}");
    assert!(out.contains("ae teams: stopped"), "stdout: {out}");

    let cfg_text = read_text(&rig.config);
    assert!(cfg_text.contains("enabled = false"), "config: {cfg_text}");
    assert!(!cfg_text.contains("enabled = true"), "config: {cfg_text}");
    assert_eq!(
        exact_tmux_sessions(&rig.sock1, rig.scratch.path()),
        vec!["anchor"],
        "ae-teams must be gone on sock1 while anchor remains"
    );
    let s2 = exact_tmux_sessions(&rig.sock2, rig.scratch.path());
    assert!(
        s2.iter().any(|s| s == "ae-teams") && s2.iter().any(|s| s == "unrelated"),
        "foreign same-name ae-teams decoy on sock2 must remain untouched: {s2:?}"
    );

    let (code, out, _) = rig.run_teams(&rig.sock1, &["teams", "status"]);
    assert_eq!(code, 0);
    assert!(out.contains("stopped"), "status after stop: {out}");
    assert!(!out.contains("daemon running"), "status: {out}");
    assert!(
        ae::store::lock(&rig.teams_dir().join("owner.lock"), Duration::ZERO).is_ok(),
        "owner.lock must be free after stop"
    );
}

/// Plan item I6: held `owner.lock` with deleted, garbled, or FIFO owner reports unknown and refuses kill.
#[test]
fn i6_lock_held_without_proven_record_reports_unknown_and_refuses_kill() {
    let rig = Rig::new("i6");
    rig.write_teams_config(false);
    let (code, _, err) = rig.run_teams(&rig.sock1, &["teams", "start"]);
    assert_eq!(code, 0, "start failed: {err}");
    let owner_path = rig.teams_dir().join("owner");
    let (_, pid1, _) = parse_owner(&read_text(&owner_path));

    fs::remove_file(&owner_path).expect("delete owner");
    let (code, out, _) = rig.run_teams(&rig.sock1, &["teams", "status"]);
    assert_eq!(code, 0);
    assert!(out.contains("unknown ("), "status deleted: {out}");
    let (code, _, err) = rig.run_teams(&rig.sock2, &["teams", "start"]);
    assert_ne!(code, 0);
    assert!(err.contains("ae teams: state unknown"), "start: {err}");
    assert!(!rig.sock2.exists(), "cold sock2 must remain absent");

    fs::write(&owner_path, "garbled-owner-record\n").expect("garble owner");
    let (code, _, err) = rig.run_teams(&rig.sock1, &["teams", "start"]);
    assert_ne!(code, 0);
    assert!(err.contains("ae teams: state unknown"), "garbled: {err}");

    let fifo = rig.scratch.path().join("owner.fifo");
    super::cli::mkfifo(&fifo);
    fs::rename(&fifo, &owner_path).expect("plant fifo at owner");
    let (code, out, _) = rig.run_teams(&rig.sock1, &["teams", "status"]);
    assert_eq!(code, 0);
    assert!(out.contains("unknown ("), "fifo status: {out}");

    let (code, _, err) = rig.run_teams(&rig.sock1, &["teams", "stop"]);
    assert_ne!(code, 0, "stop with unproven record must fail");
    assert!(err.contains("no kill:"), "stop err: {err}");
    assert!(read_text(&rig.config).contains("enabled = false"));
    assert_eq!(
        tmux_pane_pid(&rig.sock1, "ae-teams", rig.scratch.path()),
        Some(pid1),
        "daemon must stay alive when stop refuses"
    );
}

/// Plan item I7: `_teams-run` with `enabled = false` exits 0 with zero calls and creates no `teams/` directory.
#[test]
fn i7_teams_run_with_enabled_false_exits_zero_with_zero_calls() {
    let rig = Rig::new("i7");
    rig.write_teams_config(false);

    let (code, _, err) = rig.run_daemon_direct(&rig.sock1, &rig.config, STAMP_ONE);
    assert_eq!(code, 0, "disabled _teams-run must exit 0: {err}");
    assert_eq!(rig.listener.accepts(), 0, "zero gateway calls");
    assert!(
        !rig.teams_dir().exists(),
        "disabled _teams-run must create no teams/ directory"
    );
}

/// Plan item I8: direct `_teams-run` outside an `ae-teams` pane fails pane proof with zero calls and no record.
#[test]
fn i8_teams_run_outside_ae_teams_pane_refuses_without_record_or_calls() {
    let rig = Rig::new("i8");
    rig.write_teams_config(true);
    plant_session(&rig.sock1, "other", rig.scratch.path());

    let (code, _, err) = rig.run_daemon_direct(&rig.sock1, &rig.config, STAMP_ONE);
    assert_ne!(code, 0, "_teams-run outside ae-teams pane must fail");
    assert!(
        err.contains("teams: cannot prove own tmux pane"),
        "stderr: {err}"
    );
    assert_eq!(rig.listener.accepts(), 0, "zero gateway calls");
    assert!(!rig.teams_dir().join("owner").exists(), "no owner record");
    let lock_path = rig.teams_dir().join("owner.lock");
    if lock_path.exists() {
        assert!(
            ae::store::lock(&lock_path, Duration::ZERO).is_ok(),
            "owner.lock must be free after refusal"
        );
    }
}

/// Plan item I9: stop refuses busy without changing intent while `control.lock` is held, then stops on release.
#[test]
fn i9_stop_busy_while_control_lock_held_then_succeeds_on_release() {
    let rig = Rig::new("i9");
    rig.write_teams_config(false);
    plant_session(&rig.sock1, "anchor", rig.scratch.path());
    let (code, _, err) = rig.run_teams(&rig.sock1, &["teams", "start"]);
    assert_eq!(code, 0, "start failed: {err}");
    assert!(read_text(&rig.config).contains("enabled = true"));

    let held = ae::store::lock(&rig.teams_dir().join("control.lock"), Duration::ZERO)
        .expect("hold control.lock");
    let (code, _, err) = rig.run_teams(&rig.sock1, &["teams", "stop"]);
    assert_ne!(code, 0, "stop must fail while control.lock is held");
    assert!(err.contains("ae teams: busy"), "stderr: {err}");
    assert!(
        read_text(&rig.config).contains("enabled = true"),
        "busy stop must leave intent unchanged"
    );
    assert!(
        exact_tmux_sessions(&rig.sock1, rig.scratch.path())
            .iter()
            .any(|s| s == "ae-teams"),
        "daemon must stay alive on busy stop"
    );

    drop(held);
    let (code, out, err) = rig.run_teams(&rig.sock1, &["teams", "stop"]);
    assert_eq!(code, 0, "stop after lock release failed: {err}");
    assert!(out.contains("ae teams: stopped"), "stdout: {out}");
    assert!(read_text(&rig.config).contains("enabled = false"));
    assert_eq!(
        exact_tmux_sessions(&rig.sock1, rig.scratch.path()),
        vec!["anchor"],
        "daemon must be stopped after release"
    );
}

#[test]
#[allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "private Teams fixture"
)]
fn cardgaps206_teams_alone_supplies_the_doctor_publisher() {
    let rig = Rig::new("cardteams");
    rig.write_teams_config(false);
    let config = read_text(&rig.config);
    fs::write(
        &rig.config,
        format!(
            "{config}\n[features]\ncards = on\n[cards]\nname = alpha\nrepo = owner/cards\n\
         instances = alpha:12\nawake = 08:00-20:00\ngh = /nonexistent/gh\n"
        ),
    )
    .expect("enable cards");
    let doctor = || {
        let child = rig.raw_runner(&["doctor"]).spawn().expect("start doctor");
        let output = bounded(child, CHILD_BOUND).expect("doctor exceeded 15s");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let before = doctor();
    assert!(
        before
            .lines()
            .any(|row| row.contains(" cards ") && row.contains("no running publisher found")),
        "{before}"
    );
    let (code, _, err) = rig.run_teams(&rig.sock1, &["teams", "start"]);
    assert_eq!(code, 0, "start failed: {err}");
    let after = doctor();
    let (code, _, err) = rig.run_teams(&rig.sock1, &["teams", "stop"]);
    assert_eq!(code, 0, "stop failed: {err}");
    assert!(
        after
            .lines()
            .any(|row| row.contains(" cards ") && row.ends_with("no confirmed own card yet")),
        "{after}"
    );
}
