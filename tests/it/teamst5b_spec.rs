//! T5b P1 acceptance through the real binary and private tmux servers.

#![allow(
    clippy::disallowed_methods,
    reason = "integration fixtures read and write scratch state and run private tmux sessions"
)]

use ae::teams_lifecycle::owner::{Owner, parse};
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Barrier;
use std::time::{Duration, Instant};

use super::cli::{OwnedScratch, Runner, bounded};
use super::phase2::run_tmux;

const CORE: &str = env!("CARGO_BIN_EXE_ae");
const WAIT: Duration = Duration::from_secs(15);
const CONFIG: &str = "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n\n[teams]\nenabled = true\nendpoint = https://127.0.0.1:9/mcp\nkey_file = ~/gateway.key\ntarget_file = ~/teams-target.env\naccount_id = acct-00000000-0000-0000-0000-000000000001\nallowed_user_ids = acct-00000000-0000-0000-0000-000000000001\ncall_tool = example__call_tool\ntool_arg = tool\nargs_arg = args\nquery_arg = query_note\ncontext_arg = call_note\nprofile_tool = example__profile__me\nlist_tool = example__channel__list\nsend_tool = example__channel__post\nself_marker = [example-bridge-marker]\npoll_secs = 30\nscope = orchestrator\n";

struct Rig {
    scratch: OwnedScratch,
    root: PathBuf,
    home: PathBuf,
    config: PathBuf,
    other: PathBuf,
    first: PathBuf,
    second: PathBuf,
}

#[allow(
    clippy::expect_used,
    reason = "fixture construction and commands must fail on IO errors"
)]
impl Rig {
    fn new(tag: &str) -> Self {
        let mut scratch = OwnedScratch::root("t5b", tag);
        let root = scratch.join("ae");
        let home = scratch.join("h");
        fs::create_dir_all(&root).expect("state root");
        fs::create_dir(&home).expect("user home");
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("private home");
        for (name, value) in [
            (
                "gateway.key",
                "FAKE_OPAQUE_KEY_0123456789abcdef0123456789abcdef0123456789abcdef\n",
            ),
            (
                "teams-target.env",
                "TEAMS_TEAM_ID=team-synthetic-alpha-001\nTEAMS_CHANNEL_ID=19:synthetic-channel-001@thread.example\n",
            ),
        ] {
            let path = home.join(name);
            fs::write(&path, value).expect("fake credentials");
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                .expect("private credential");
        }
        let config = scratch.join("config-x");
        let other = scratch.join("config-y");
        fs::write(&config, CONFIG).expect("config X");
        fs::write(&other, CONFIG).expect("config Y");
        let first = scratch.join("s1");
        let second = scratch.join("s2");
        scratch.add_tmux_server(first.clone());
        scratch.add_tmux_server(second.clone());
        Self {
            scratch,
            root,
            home,
            config,
            other,
            first,
            second,
        }
    }

    fn state(&self) -> PathBuf {
        self.root.join("teams")
    }

    fn runner(&self, config: &Path) -> Runner {
        let mut runner = super::cli::ae();
        runner
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("AE_TMUX_SERVER_KIND")
            .env_remove("AE_TMUX_SERVER")
            .env_remove("AE_NO_AUTOSTART")
            .env("HOME", &self.home)
            .env("AE_HOME", &self.root)
            .env("TMUX_TMPDIR", self.scratch.path())
            .env("CONFIG_FILE", config)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        runner
    }

    fn run(&self, config: &Path, args: &[&str]) -> (i32, String, String) {
        let child = self.runner(config).args(args).spawn().expect("spawn ae");
        let result = bounded(child, WAIT).expect("ae command within bound");
        (
            result.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&result.stdout).into_owned(),
            String::from_utf8_lossy(&result.stderr).into_owned(),
        )
    }

    fn teams(
        &self,
        config: &Path,
        socket: &Path,
        verb: &str,
        extra: &[&str],
    ) -> (i32, String, String) {
        let socket = socket.to_str().expect("socket path");
        let mut args = vec!["teams", verb, "--server-kind", "socket", "--server", socket];
        args.extend_from_slice(extra);
        self.run(config, &args)
    }

    fn start(&self) {
        let (code, _, err) = self.teams(
            &self.config,
            &self.first,
            "start",
            &[
                "--config",
                self.config.to_str().expect("config"),
                "--home",
                self.home.to_str().expect("home"),
            ],
        );
        assert_eq!(code, 0, "{err}");
    }

    fn tmux(&self, socket: &Path, args: &[&str]) -> (bool, String) {
        let mut command_words = vec!["-S".to_owned(), socket.display().to_string()];
        command_words.extend(args.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&command_words, self.scratch.path())
    }

    fn running(&self, socket: &Path) -> bool {
        let (ok, listed) = self.tmux(socket, &["list-sessions", "-F", "#{session_name}"]);
        ok && listed.lines().any(|name| name == "ae-teams")
    }

    fn owner(&self) -> Owner {
        parse(&fs::read(self.state().join("owner")).expect("owner file")).expect("canonical owner")
    }

    fn source_text(&self, config: &Path) -> String {
        format!("v1\t{}\t{}\n", config.display(), self.home.display())
    }

    fn plant_source(&self, config: &Path) {
        fs::create_dir_all(self.state()).expect("state");
        fs::write(self.state().join("source"), self.source_text(config)).expect("source");
    }

    fn plant_halted_binding(&self) -> String {
        self.plant_source(&self.config);
        let settings = ae::teams::load_settings(&self.config, &self.home)
            .expect("settings")
            .expect("present");
        drop(
            ae::teams::Worker::open(
                ae::teams::Client::new(settings),
                &self.state(),
                1_797_768_000,
            )
            .expect("binding"),
        );
        // Target prevents gateway activity while a revive or upgrade
        // preserves the send halt.
        let halted = format!(
            "{{\"halts\":[{{\"kind\":\"send\",\"at\":{0},\"checked\":{0}}},{{\"kind\":\"target\",\"at\":{0},\"checked\":{0}}}],\"not_before\":null,\"streaks\":[],\"told\":[],\"episode_seq\":0,\"episodes\":[],\"growth_step\":0}}\n",
            1_797_768_000
        );
        fs::write(self.state().join("halt"), &halted).expect("halt fixture");
        halted
    }

    fn launch(&self, config: &Path, socket: &Path, name: &str, suppressed: bool) {
        let mut args = vec![
            "_launch",
            "--home",
            self.root.to_str().expect("root"),
            "--cwd",
            self.scratch.path().to_str().expect("cwd"),
            "--global",
            config.to_str().expect("config"),
            "--server-kind",
            "socket",
            "--server",
            socket.to_str().expect("socket"),
            "--no-attach",
        ];
        if suppressed {
            args.push("--no-autostart");
        }
        args.extend(["--", "--local", name]);
        let (code, _, err) = self.run(config, &args);
        assert_eq!(code, 0, "launch: {err}");
    }

    fn wait_owner(&self, socket: &Path, prior_stamp: Option<&str>) -> Owner {
        let until = Instant::now() + WAIT;
        while Instant::now() < until {
            if let Ok(bytes) = fs::read(self.state().join("owner"))
                && let Some(owner) = parse(&bytes)
                && prior_stamp != Some(owner.stamp.as_str())
                && self.running(socket)
                && owner.socket == socket.display().to_string()
                && ae::store::lock(&self.state().join("owner.lock"), Duration::ZERO).is_err()
            {
                return owner;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("no acknowledged owner at {}", socket.display());
    }
}

#[test]
fn first_activation_is_explicit_and_preamble_does_not_move_recorded_source() {
    let rig = Rig::new("activate");
    rig.launch(&rig.other, &rig.first, "before", false);
    assert!(!rig.running(&rig.first));
    assert!(
        !rig.state().exists(),
        "enabled is insufficient for first activation"
    );
    rig.start();
    assert_eq!(
        fs::read_to_string(rig.state().join("source")).expect("source"),
        rig.source_text(&rig.config)
    );
    let before = rig.owner();
    let (code, _, err) = rig.teams(&rig.other, &rig.second, "start", &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(rig.owner(), before);
    assert!(!rig.running(&rig.second));

    let old_x = fs::read(&rig.config).expect("X");
    let old_y = fs::read(&rig.other).expect("Y");
    let (code, _, _) = rig.teams(
        &rig.other,
        &rig.second,
        "stop",
        &["--config", rig.other.to_str().expect("Y")],
    );
    assert_ne!(code, 0);
    assert_eq!(fs::read(&rig.config).expect("X"), old_x);
    assert_eq!(fs::read(&rig.other).expect("Y"), old_y);
    assert_eq!(rig.owner(), before);

    let (code, _, err) = rig.teams(&rig.other, &rig.second, "stop", &[]);
    assert_eq!(code, 0, "{err}");
    assert!(
        fs::read_to_string(&rig.config)
            .expect("X")
            .contains("enabled = false")
    );
    assert_eq!(fs::read(&rig.other).expect("Y"), old_y);
    assert!(!rig.running(&rig.first));
    rig.launch(&rig.other, &rig.second, "after", false);
    assert!(
        !rig.running(&rig.second),
        "recorded disabled X overrides enabled preamble Y"
    );
}

#[test]
fn legacy_stop_without_source_does_not_allow_a_different_config_to_first_activate() {
    let rig = Rig::new("legacy-stop");
    let (code, _, err) = rig.teams(
        &rig.config,
        &rig.first,
        "stop",
        &[
            "--config",
            rig.config.to_str().expect("X"),
            "--home",
            rig.home.to_str().expect("home"),
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert!(!rig.state().join("source").exists());
    rig.launch(&rig.other, &rig.second, "legacy", false);
    assert!(!rig.running(&rig.second));
    assert!(!rig.state().join("source").exists());
    assert!(
        fs::read_to_string(&rig.config)
            .expect("X")
            .contains("enabled = false")
    );
}

#[test]
fn failed_move_persists_new_source_and_launch_uses_it_after_refusal() {
    let rig = Rig::new("move");
    rig.start();
    let before = rig.owner();
    assert_eq!(rig.teams(&rig.config, &rig.first, "stop", &[]).0, 0);
    assert!(
        rig.tmux(
            &rig.second,
            &["new-session", "-d", "-s", "ae-teams", "exec sleep 60"]
        )
        .0
    );
    let code = rig
        .teams(
            &rig.config,
            &rig.second,
            "start",
            &["--config", rig.other.to_str().expect("Y")],
        )
        .0;
    assert_ne!(code, 0, "foreign session cannot acknowledge a start");
    assert_eq!(
        fs::read_to_string(rig.state().join("source")).expect("source"),
        rig.source_text(&rig.other)
    );
    assert!(
        fs::read_to_string(&rig.other)
            .expect("Y")
            .contains("enabled = true")
    );
    assert!(
        rig.tmux(&rig.second, &["kill-session", "-t", "=ae-teams"])
            .0
    );
    rig.launch(&rig.config, &rig.first, "move-revive", false);
    let _ = rig.wait_owner(&rig.first, Some(&before.stamp));
    assert_eq!(rig.teams(&rig.config, &rig.first, "stop", &[]).0, 0);
    assert!(
        fs::read_to_string(&rig.other)
            .expect("Y")
            .contains("enabled = false")
    );
}

#[test]
fn suppressed_launch_and_watchdog_tick_do_not_revive_but_a_normal_launch_does() {
    let rig = Rig::new("suppressed");
    rig.plant_source(&rig.config);
    rig.launch(&rig.other, &rig.first, "suppressed", true);
    assert!(!rig.running(&rig.first));
    let dir = rig.root.join("sessions/suppressed");
    let mut child = rig
        .runner(&rig.other)
        .env("AE_NO_AUTOSTART", "1")
        .arg("_watchdog-run")
        .arg(&dir)
        .args(["--interval", "1", "--tg-supervise-secs", "1"])
        .spawn()
        .expect("suppressed watchdog");
    // Its own beat establishes that the real watchdog ran.
    let until = Instant::now() + WAIT;
    while !ae::watchdog_glue::beat_path(&dir).exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        ae::watchdog_glue::beat_path(&dir).exists(),
        "watchdog ticked"
    );
    assert!(!rig.running(&rig.first));
    let _ = child.kill();
    let _ = child.wait();
    let mut revived = rig
        .runner(&rig.other)
        .arg("_watchdog-run")
        .arg(&dir)
        .args(["--interval", "1", "--tg-supervise-secs", "1"])
        .spawn()
        .expect("unsuppressed watchdog");
    let owner = rig.wait_owner(&rig.first, None);
    let _ = revived.kill();
    let _ = revived.wait();
    assert!(rig.tmux(&rig.first, &["kill-session", "-t", "=ae-teams"]).0);
    rig.launch(&rig.other, &rig.first, "normal", false);
    let _ = rig.wait_owner(&rig.first, Some(&owner.stamp));
}

#[test]
fn upgrade_with_no_registered_session_replaces_recorded_owner_and_keeps_source_and_halts() {
    let rig = Rig::new("upgrade");
    let halted = rig.plant_halted_binding();
    let halt_path = rig.state().join("halt");
    assert!(
        rig.tmux(
            &rig.first,
            &[
                "new-session",
                "-d",
                "-s",
                "ae-teams",
                CORE,
                "_teams-run",
                rig.root.to_str().expect("root"),
                "--config",
                rig.config.to_str().expect("config"),
                "--home",
                rig.home.to_str().expect("home"),
                "--server-kind",
                "socket",
                "--server",
                rig.first.to_str().expect("server"),
                "--stamp",
                "0199c0de-4444-4890-abcd-ef0123456789"
            ]
        )
        .0
    );
    let before = rig.wait_owner(&rig.first, None);
    let new_core = rig.scratch.join("new-core");
    symlink(CORE, &new_core).expect("new executable path");
    let notes = ae::migrate::onto(&rig.root, &new_core, "2026.12.21").expect("upgrade sweep");
    assert_eq!(
        notes
            .iter()
            .filter(|line| line.contains("restarted the teams bridge"))
            .count(),
        1,
        "{notes:?}"
    );
    let after = rig.wait_owner(&rig.first, Some(&before.stamp));
    assert_ne!(after.pid, before.pid);
    assert_ne!(after.stamp, before.stamp);
    assert_eq!(after.socket, before.socket);
    assert_eq!(
        fs::read_to_string(&halt_path).expect("halts retained"),
        halted
    );
    assert_eq!(
        fs::read_to_string(rig.state().join("source")).expect("source retained"),
        rig.source_text(&rig.config)
    );
    let (ok, command) = rig.tmux(
        &rig.first,
        &[
            "list-panes",
            "-t",
            "=ae-teams",
            "-F",
            "#{pane_start_command}",
        ],
    );
    assert!(
        ok && command.contains(new_core.to_str().expect("core path")),
        "{command}"
    );
    assert!(
        command.contains(rig.config.to_str().expect("recorded config")),
        "{command}"
    );
    assert!(
        command.contains(rig.home.to_str().expect("recorded home")),
        "{command}"
    );
    assert!(!rig.running(&rig.second));
}

#[test]
fn two_revives_on_different_servers_start_one_bridge_then_sweep_restarts_it_once() {
    let rig = Rig::new("two-revives");
    let halted = rig.plant_halted_binding();
    rig.launch(&rig.other, &rig.first, "sweep-a", false);
    let before = rig.wait_owner(&rig.first, None);
    rig.launch(&rig.other, &rig.second, "sweep-b", false);
    assert_eq!(rig.owner(), before);
    assert!(rig.running(&rig.first));
    assert!(!rig.running(&rig.second));
    for (name, server) in [("sweep-a", &rig.first), ("sweep-b", &rig.second)] {
        let meta = fs::read_to_string(rig.root.join("sessions").join(name).join("meta"))
            .expect("registered session in the sweep");
        assert!(
            meta.contains(&format!("tmux_server={}\n", server.display())),
            "{meta}"
        );
        assert!(rig.tmux(server, &["has-session", "-t", name]).0);
    }
    let new_core = rig.scratch.join("new-core");
    symlink(CORE, &new_core).expect("new executable path");
    let notes = ae::migrate::onto(&rig.root, &new_core, "2026.12.21").expect("two-server sweep");
    assert_eq!(
        notes
            .iter()
            .filter(|line| line.contains("restarted the teams bridge"))
            .count(),
        1,
        "{notes:?}"
    );
    for name in ["sweep-a", "sweep-b"] {
        let meta = fs::read_to_string(rig.root.join("sessions").join(name).join("meta"))
            .expect("relinked session");
        assert!(
            meta.contains(&format!("ae_core={}\n", new_core.display())),
            "{meta}"
        );
    }
    let after = rig.wait_owner(&rig.first, Some(&before.stamp));
    assert_ne!(after.pid, before.pid);
    assert_ne!(after.stamp, before.stamp);
    assert_eq!(after.socket, before.socket);
    assert!(!rig.running(&rig.second));
    assert_eq!(
        fs::read_to_string(rig.state().join("halt")).expect("halt"),
        halted
    );
    assert_eq!(
        fs::read_to_string(rig.state().join("source")).expect("source"),
        rig.source_text(&rig.config)
    );
    let (ok, command) = rig.tmux(
        &rig.first,
        &[
            "list-panes",
            "-t",
            "=ae-teams",
            "-F",
            "#{pane_start_command}",
        ],
    );
    assert!(
        ok && command.contains(new_core.to_str().expect("core path")),
        "{command}"
    );
    assert!(
        command.contains(rig.config.to_str().expect("recorded config")),
        "{command}"
    );
    assert!(
        command.contains(rig.home.to_str().expect("recorded home")),
        "{command}"
    );
}

#[test]
fn stop_racing_launch_revive_leaves_no_daemon_and_disabled_source_wins() {
    let rig = Rig::new("revive-stop");
    let _ = rig.plant_halted_binding();
    let barrier = Barrier::new(2);
    std::thread::scope(|scope| {
        let revive = scope.spawn(|| {
            barrier.wait();
            rig.launch(&rig.other, &rig.first, "racing", false);
        });
        let stop = scope.spawn(|| {
            barrier.wait();
            rig.teams(&rig.other, &rig.second, "stop", &[])
        });
        let (code, _, err) = stop.join().expect("stop result");
        revive.join().expect("revive result");
        assert!(code == 0 || err.contains("no kill:"), "stop: {err}");
    });
    assert!(
        fs::read_to_string(&rig.config)
            .expect("recorded intent")
            .contains("enabled = false")
    );
    assert!(
        fs::read_to_string(&rig.other)
            .expect("preamble intent")
            .contains("enabled = true")
    );
    let until = Instant::now() + WAIT;
    while (rig.running(&rig.first) || rig.running(&rig.second)) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!rig.running(&rig.first));
    assert!(!rig.running(&rig.second));
    let lock =
        ae::store::lock(&rig.state().join("owner.lock"), Duration::ZERO).expect("owner free");
    drop(lock);
    // A later revive tick cannot resurrect the bridge from enabled preamble Y.
    rig.launch(&rig.other, &rig.second, "later", false);
    assert!(!rig.running(&rig.second));
    assert_eq!(
        fs::read_to_string(rig.state().join("source")).expect("source unchanged"),
        rig.source_text(&rig.config)
    );
}

#[test]
fn dead_worker_exits_and_releases_owner_lock_for_the_next_launch() {
    let rig = Rig::new("dead");
    rig.start();
    let before = rig.owner();
    let failure_deadline = Instant::now() + WAIT;
    while !rig.state().join("halt").exists() && Instant::now() < failure_deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        rig.state().join("halt").exists(),
        "first worker failure persisted"
    );
    std::thread::sleep(Duration::from_millis(100));
    // The next cycle must die while renewing its durable state.
    let halt_path = rig.state().join("halt");
    let temp = rig.state().join("halt-fixture");
    fs::write(&temp, b"not a canonical halt\n").expect("damaged state");
    fs::rename(&temp, &halt_path).expect("inject damage");
    let until = Instant::now() + Duration::from_secs(45);
    while rig.running(&rig.first) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!rig.running(&rig.first), "a dead worker must exit");
    let lock =
        ae::store::lock(&rig.state().join("owner.lock"), Duration::ZERO).expect("owner lock freed");
    drop(lock);
    let (code, out, err) = rig.teams(&rig.other, &rig.first, "status", &[]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("stopped") && out.contains("reach: unknown"),
        "{out}"
    );
    fs::remove_file(halt_path).expect("repair injected damage");
    rig.launch(&rig.other, &rig.second, "recovered", false);
    let _ = rig.wait_owner(&rig.second, Some(&before.stamp));
}
