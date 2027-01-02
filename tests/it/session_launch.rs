//! `_launch` against a REAL tmux server: the whole session, built or resumed.
//!
//! The operation runs end to end — the working copy, the tmux session, its
//! panes and their stamps, the meta, the helper links, and the paste that hands
//! each pane the core command which becomes its agent. The Perl fakes carry
//! the tool's name. Codex also echoes a resume paste and takes the turn.

#![allow(
    clippy::disallowed_methods,
    reason = "fixtures build and inspect real directories; the boundary is about what \
              PRODUCT code may reach"
)]

use std::fmt::Write as _;
use std::io::BufRead as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ae::json::Value;

use super::cli::{OwnedChild, OwnedScratch, Runner, ae, git_in, helper, tmux_signalled};
use super::phase2::run_tmux;
use super::support::{PANE_WAIT, WITNESS_WAIT, has_execed, observe, pane_command, seat_recorded};

#[path = "renamerecover_crash_spec.rs"]
mod renamerecover_crash_spec;

#[path = "presetreseat_resume_spec.rs"]
mod presetreseat_resume_spec;

#[path = "seatspawn_spec.rs"]
mod seatspawn_spec;

#[path = "orchprof_spec.rs"]
mod orchprof_spec;

#[path = "orchauto_spec.rs"]
mod orchauto_spec;

#[path = "orchexec_lifecycle_spec.rs"]
mod orchexec_lifecycle_spec;

#[path = "orchexec_blocked_spec.rs"]
mod orchexec_blocked_spec;

#[path = "orchexec_driver.rs"]
mod orchexec_driver;

#[path = "seatguard_spec.rs"]
mod seatguard_spec;

#[path = "seatguard_driver.rs"]
mod seatguard_driver;

#[path = "safeend_refusals_spec.rs"]
mod safeend_refusals_spec;

#[path = "profile_successor_spec.rs"]
mod profile_successor_spec;

#[path = "freshpack_spec.rs"]
mod freshpack_spec;

#[path = "freeteam_launch_spec.rs"]
mod freeteam_launch_spec;

#[path = "seatwt_spec.rs"]
mod seatwt_spec;

#[path = "heldlaunch_spec.rs"]
mod heldlaunch_spec;

#[path = "seatwait_launch_spec.rs"]
mod seatwait_launch_spec;

/// An exact resume can ask for the release before exec. The probe must leave no launch receipt.
fn claude_probe(tool: &str) -> &'static str {
    if tool == "claude" {
        r#"if (@ARGV == 1 && $ARGV[0] eq '--version') { print "2.1.358 (Claude Code)\n"; exit 0; }"#
    } else {
        ""
    }
}

/// A TUI-shaped fake agent: it records its argv, then sits there drawing the
/// ornament the input sensor reads.
const FAKE_AGENT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
# __PROBE__
system("stty raw -echo 2>/dev/null");
binmode(STDIN, ':raw');
binmode(STDOUT, ':raw');
$| = 1;
open(my $log, '>>', "__LAUNCHED__") or die;
print $log join(" ", @ARGV), "\n";
print $log "CLAUDE_CONFIG_DIR=", ($ENV{CLAUDE_CONFIG_DIR} // "<unset>"), "\n";
close($log);
if (length("__SID__")) {
    open(my $sid, '>', "__SID__") or die; print $sid "cafe-1234\n"; close($sid);
}
print "\e[?2004h";
my $border = "\xe2\x94\x80" x 400;
my $codex = $0 =~ /codex\z/;
my $ornament = $codex ? "\xe2\x80\xba" : "\xe2\x9d\xaf";
my $nbsp = "\xc2\xa0";
print "\e[H\e[2J";
print "fake agent transcript\r\n";
print "$border\r\n" if $0 =~ /claude\z/;
print "\e[1m$ornament\e[0m$nbsp\r\n";
if ($codex) { print "\r\n"; } else { print "$border\r\n"; }
print "  fake-model  ~/x\r\n";
while (1) { sleep 1; }
"#;

/// A roster whose agent does nothing but stay in its pane.
const IDLE_CONFIG: &str = "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n\
     [workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n";

/// A fake agent that never draws: input readiness never arrives, so a resume
/// of its seat blocks the full 45 s delivery wait. Named for the tool it
/// classifies as, like [`FAKE_AGENT`].
const SILENT_AGENT: &str = r#"#!/usr/bin/perl
use strict;
use warnings;
open(my $log, '>>', "__LAUNCHED__") or die;
print $log join(" ", @ARGV), "\n";
close($log);
while (1) { sleep 1; }
"#;

const SOLO_OVERRIDE_CONFIG: &str = "[profiles]\nidle = \"sleep 600\"\nsolx = \"tail -f /dev/null\"\n\n\
     [roster]\nlead = idle\ncolead = idle\nbuilder = idle\n\n\
     [workspace]\nmain = lead\nworkers = colead, builder\nlayout = lead-pair\nwatchdog = false\n";

/// One isolated ae home, one project directory, one tmux server.
struct Rig {
    scratch: OwnedScratch,
    sock: PathBuf,
    home: PathBuf,
    project: PathBuf,
    config: PathBuf,
    bin: PathBuf,
    launched: PathBuf,
}

impl Rig {
    /// `tools` names each fake agent to install, and whether it writes a
    /// `codex.<slot>.sid` handshake file into the session directory.
    fn new(tag: &str, tools: &[&str], sid_for: Option<&str>) -> Self {
        let mut scratch = OwnedScratch::root("ln", tag);
        let home = scratch.join("aehome");
        let project = scratch.join("project");
        assert!(std::fs::create_dir_all(&project).is_ok(), "a project dir");
        for path in [scratch.join(".claude"), scratch.join(".codex")] {
            assert!(std::fs::create_dir_all(path).is_ok(), "a config home");
        }
        let launched = scratch.join("launched");
        let bin_dir = scratch.join("bin");
        assert!(std::fs::create_dir_all(&bin_dir).is_ok(), "a bin dir");
        let mut profiles = String::from("[profiles]\n");
        for tool in tools {
            let bin = bin_dir.join(tool);
            let sid = sid_for.map_or_else(String::new, |slot| {
                home.join("sessions")
                    .join(tag)
                    .join(format!("codex.{slot}.sid"))
                    .display()
                    .to_string()
            });
            let agent = if *tool == "codex" {
                // Keep the argv/config log and SID handshake on every exec.
                let Some((receipt, _)) = FAKE_AGENT.split_once(r#"print "\e[?2004h";"#) else {
                    panic!("the launch receipt before the first draw");
                };
                format!("{receipt}{}", crate::codexfake::ready(&scratch))
            } else {
                FAKE_AGENT.to_owned()
            };
            let body = agent
                .replace("# __PROBE__", claude_probe(tool))
                .replace("__LAUNCHED__", &launched.display().to_string())
                .replace("__SID__", if *tool == "codex" { &sid } else { "" });
            assert!(std::fs::write(&bin, body).is_ok(), "the fake {tool}");
            assert!(
                std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).is_ok(),
                "an executable fake {tool}"
            );
            crate::warm::script(&bin);
            let _ = writeln!(profiles, "{tool} = \"{}\"", bin.display());
        }
        let config = scratch.join("config");
        let main_tool = tools.first().copied().unwrap_or("claude");
        assert!(
            std::fs::write(
                &config,
                format!(
                    "{profiles}\n[roster]\nlead = {main_tool}\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n"
                ),
            )
            .is_ok(),
            "a config"
        );
        let sock = scratch.join("sock");
        scratch.add_tmux_server(sock.clone());
        let uid = std::fs::metadata(&scratch).map_or(0, |metadata| metadata.uid());
        scratch.add_tmux_server(scratch.join(format!("tmux-{uid}")).join("default"));
        Self {
            scratch,
            sock,
            home,
            project,
            config,
            bin: bin_dir,
            launched,
        }
    }

    /// The same rig with a bare sleeper as its agent.
    fn idle(tag: &str) -> Self {
        let rig = Self::new(tag, &[], None);
        assert!(
            std::fs::write(&rig.config, IDLE_CONFIG).is_ok(),
            "an idle config"
        );
        rig
    }

    /// The config as written, plus `chat = off`: every config here ends in its
    /// `[workspace]` section. For a test that pins the seats' own layout or
    /// reads the session's current window.
    fn without_chat(&self) {
        let config = std::fs::read_to_string(&self.config).unwrap_or_default();
        assert!(
            std::fs::write(&self.config, format!("{config}chat = off\n")).is_ok(),
            "a chat-off config"
        );
    }

    fn tmux(&self, tail: &[&str]) -> (bool, String) {
        self.tmux_on(&self.sock, tail)
    }

    fn tmux_on(&self, socket: &Path, tail: &[&str]) -> (bool, String) {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Socket(socket.to_path_buf()),
        ));
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &self.scratch)
    }

    fn tmux_named(&self, name: &str, tail: &[&str]) -> (bool, String) {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Name(name.to_owned()),
        ));
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &self.scratch)
    }

    /// [`Rig::tmux_on`] for a command that may START the server: the keeper.
    fn keeper_on(&self, socket: &Path, tail: &[&str]) -> (bool, String) {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Socket(socket.to_path_buf()),
        ));
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        keeper_tmux(&args, &self.scratch)
    }

    /// [`Rig::tmux_named`] for a command that may START the server: the keeper.
    fn keeper_named(&self, name: &str, tail: &[&str]) -> (bool, String) {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Name(name.to_owned()),
        ));
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        keeper_tmux(&args, &self.scratch)
    }

    /// Run `_launch` with the preamble this rig implies.
    fn launch(&self, tail: &[&str]) -> (Option<i32>, String, String) {
        self.launch_with_server("socket", &self.sock.display().to_string(), tail)
    }

    /// The same launch with an ARBITRARY server pair — what the flag-validation
    /// arms need.
    fn launch_with_server(
        &self,
        kind: &str,
        value: &str,
        tail: &[&str],
    ) -> (Option<i32>, String, String) {
        let out = self
            .launch_command_with_server(kind, value, tail)
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn launch_command_with_server(&self, kind: &str, value: &str, tail: &[&str]) -> Runner {
        self.launch_command_with_server_options(kind, value, tail, &[])
    }

    /// The same launch with the internal `--no-autostart` flag: the public
    /// entry turns the operator's `AE_NO_AUTOSTART=1` into this flag, and
    /// `_launch` itself never reads the variable.
    fn launch_command_no_autostart(&self, tail: &[&str]) -> Runner {
        self.launch_command_with_server_options(
            "socket",
            &self.sock.display().to_string(),
            tail,
            &["--no-autostart"],
        )
    }

    fn launch_command_with_server_options(
        &self,
        kind: &str,
        value: &str,
        tail: &[&str],
        extra_flags: &[&str],
    ) -> Runner {
        let mut command = ae();
        command
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            // THE RIG'S OWN HOME, not the runner's per-call one: `launch` and
            // `plan` must agree about where an agent tool keeps its
            // conversation store, and neither may be the developer's.
            .env("HOME", &self.scratch)
            .env("TMUX_TMPDIR", &self.scratch)
            .arg(ae::cli::LAUNCH)
            .args([
                "--home",
                &self.home.display().to_string(),
                "--cwd",
                &self.project.display().to_string(),
                "--global",
                &self.config.display().to_string(),
                "--server-kind",
                kind,
                "--server",
                value,
                "--no-attach",
            ]);
        for flag in extra_flags {
            command.arg(*flag);
        }
        command.arg("--").args(tail);
        command
    }

    fn launch_child(&self, tail: &[&str]) -> OwnedChild {
        let mut command =
            self.launch_command_with_server("socket", &self.sock.display().to_string(), tail);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|why| panic!("the ae binary should start: {why}"))
    }

    fn launch_child_with_pre_lock_marker(&self, tail: &[&str]) -> OwnedChild {
        let mut command = self.launch_command_with_server_options(
            "socket",
            &self.sock.display().to_string(),
            tail,
            &["--test-pre-lock-marker"],
        );
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|why| panic!("the ae binary should start: {why}"))
    }

    fn wait_for_pre_lock_marker(&self) {
        let marker = self.home.join(ae::session_launch::TEST_PRE_LOCK_MARKER);
        for _ in 0..1_000 {
            if marker.is_file() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "launch did not finish preflight within 10s: {}",
            marker.display()
        );
    }

    /// Launch with attach enabled and an optional real caller pane/socket.
    fn launch_attaching(
        &self,
        destination: &Path,
        caller: Option<(&Path, &str)>,
        tail: &[&str],
    ) -> (Option<i32>, String, String) {
        let mut command = ae();
        command
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("HOME", &self.scratch)
            .env("TMUX_TMPDIR", &self.scratch)
            .arg(ae::cli::LAUNCH)
            .args([
                "--home",
                &self.home.display().to_string(),
                "--cwd",
                &self.project.display().to_string(),
                "--global",
                &self.config.display().to_string(),
                "--server-kind",
                "socket",
                "--server",
                &destination.display().to_string(),
            ]);
        if let Some((socket, pane)) = caller {
            command
                .arg("--caller-socket")
                .arg(socket)
                .arg("--inside-tmux")
                .env("TMUX", format!("{},1,0", socket.display()))
                .env("TMUX_PANE", pane);
        }
        let out = command
            .args(["--attach", "--"])
            .args(tail)
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// The sessions on a server addressed the way `tmux` itself would be — with
    /// the operator's environment dropped, so `TMUX_TMPDIR` decides the default
    /// socket instead of an inherited `TMUX`.
    fn sessions_on(&self, server_args: &[&str]) -> Vec<String> {
        let mut invocation = super::parity::Invocation::new("tmux")
            .env_cleared()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.scratch)
            .env("TMUX_TMPDIR", &self.scratch);
        for arg in server_args {
            invocation = invocation.arg(arg);
        }
        for arg in ["list-sessions", "-F", "#{session_name}"] {
            invocation = invocation.arg(arg);
        }
        let out = self.scratch.join("amb-out");
        let err = self.scratch.join("amb-err");
        let _ = super::parity::capture::raw::run(&invocation, &self.scratch, &out, &err);
        std::fs::read_to_string(&out)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Kill a server this rig addressed by `server_args`, so a named one does
    /// not outlive the test.
    fn kill_server_at(&self, server_args: &[&str]) {
        let mut invocation = super::parity::Invocation::new("tmux")
            .env_cleared()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.scratch)
            .env("TMUX_TMPDIR", &self.scratch);
        for arg in server_args {
            invocation = invocation.arg(arg);
        }
        invocation = invocation.arg("kill-server");
        let out = self.scratch.join("kill-out");
        let err = self.scratch.join("kill-err");
        let _ = super::parity::capture::raw::run(&invocation, &self.scratch, &out, &err);
    }

    fn dir(&self, session: &str) -> PathBuf {
        self.home.join("sessions").join(session)
    }

    /// `_run --print` for one seat: the JSON plan the pane's own command would
    /// exec, without execing it.
    fn plan(&self, session: &str, slot: &str) -> String {
        let out = ae()
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env("HOME", &self.scratch)
            .current_dir(&self.project)
            .arg(ae::cli::RUN)
            .arg("--print")
            .arg(self.dir(session))
            .arg(slot)
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        assert!(
            out.status.success(),
            "_run --print {slot}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The session names the rig's server holds right now.
    fn sessions(&self) -> Vec<String> {
        let (_, listed) = self.tmux(&["list-sessions", "-F", "#{session_name}"]);
        listed.lines().map(str::to_owned).collect()
    }

    fn meta(&self, session: &str) -> String {
        std::fs::read_to_string(self.dir(session).join("meta")).unwrap_or_default()
    }

    /// Every AGENT window of `session` as `(index, name, pane count)`, in tmux
    /// order.
    fn windows(&self, session: &str) -> Vec<(String, String, usize)> {
        let (_, listed) = self.tmux(&[
            "list-windows",
            "-t",
            session,
            "-F",
            "#{window_index}|#{window_name}|#{window_panes}",
        ]);
        listed
            .lines()
            .map(|line| {
                let mut fields = line.splitn(3, '|');
                (
                    fields.next().unwrap_or_default().to_owned(),
                    fields.next().unwrap_or_default().to_owned(),
                    fields
                        .next()
                        .unwrap_or_default()
                        .parse::<usize>()
                        .unwrap_or_default(),
                )
            })
            .filter(|window| window.1 != "ae-monitor")
            .collect()
    }

    /// Wait until the pane of `slot` runs `command`: a launch may answer before
    /// the pane's child has exec'd.
    #[track_caller]
    fn wait_for_pane_command(&self, session: &str, slot: &str, command: &str) {
        let runs = format!("{slot}|{command}");
        observe(
            |args| self.tmux(args),
            &[
                "list-panes",
                "-s",
                "-t",
                &format!("={session}"),
                "-F",
                "#{@ae_slot}|#{pane_current_command}",
            ],
            Instant::now() + WITNESS_WAIT,
            |listed| listed.lines().any(|line| line == runs),
        );
    }

    fn panes(&self, session: &str) -> Vec<(String, String, String)> {
        let (_, listed) = self.tmux(&[
            "list-panes",
            "-s",
            "-t",
            session,
            "-F",
            "#{pane_id}|#{@ae_slot}|#{@ae_agent}",
        ]);
        listed
            .lines()
            .map(|line| {
                let mut fields = line.splitn(3, '|');
                (
                    fields.next().unwrap_or_default().to_owned(),
                    fields.next().unwrap_or_default().to_owned(),
                    fields.next().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    }

    /// Wait briefly for the fake agent to record that it started.
    fn launch_argv(&self) -> String {
        // 20s, not 5.
        for _ in 0..800 {
            let seen = std::fs::read_to_string(&self.launched).unwrap_or_default();
            if !seen.is_empty() {
                return seen;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        std::fs::read_to_string(&self.launched).unwrap_or_default()
    }
}

fn tmux_present(scratch: &Path) -> bool {
    super::phase2::tmux_present(scratch)
}

/// Guard: without tmux none of this proves anything.
fn skip() -> bool {
    let present = tmux_present(&super::cli::OwnedScratch::root("ln", "probe"));
    !present
}

/// Add an ordinary profile row to a rig's config without changing its roster.
fn add_profile(rig: &Rig, name: &str, command: &str) {
    let mut config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    let _ = writeln!(config, "\n[profiles]\n{name} = \"{command}\"");
    assert!(std::fs::write(&rig.config, config).is_ok(), "a profile");
}

#[test]
fn quota_cadence_is_validated_before_launch_and_persisted_for_the_daemon() {
    if skip() {
        return;
    }
    let rig = Rig::new("quota-cadence", &["claude"], None);
    let base = std::fs::read_to_string(&rig.config).expect("the rig config");
    for (index, value) in ["", "-1", "soon", "18446744073709551616"]
        .into_iter()
        .enumerate()
    {
        let config = base.replace(
            "watchdog = false\n",
            &format!("watchdog = false\nquota_every_secs = {value}\n"),
        );
        assert!(std::fs::write(&rig.config, config).is_ok(), "bad config");
        let session = format!("badquota{index}");
        let (code, stdout, stderr) = rig.launch(&["--local", &session]);
        assert_eq!(code, Some(2), "stdout: {stdout}\nstderr: {stderr}");
        assert!(
            stderr.contains("[workspace] quota_every_secs")
                && stderr.contains(&format!("got '{value}'.")),
            "{stderr}"
        );
        assert!(
            !rig.dir(&session).exists(),
            "invalid cadence created a session directory"
        );
    }

    let config = base.replace(
        "watchdog = false\n",
        "watchdog = false\nquota_every_secs = 420\n",
    );
    assert!(std::fs::write(&rig.config, config).is_ok(), "valid config");
    let (code, stdout, stderr) = rig.launch(&["--local", "goodquota"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("goodquota").contains("quota_every_secs=420\n"),
        "the daemon's persisted input is missing"
    );
    assert!(
        rig.tmux(&["kill-session", "-t", "=goodquota"]).0,
        "stop the first runtime without removing its state"
    );
    let changed = base.replace(
        "watchdog = false\n",
        "watchdog = false\nquota_every_secs = 7\n",
    );
    assert!(
        std::fs::write(&rig.config, changed).is_ok(),
        "changed config"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "goodquota"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("goodquota").contains("quota_every_secs=420\n"),
        "resume replaced the persisted cadence from changed config"
    );
    rig.kill_server_at(&["-S", &rig.sock.display().to_string()]);
}

#[test]
fn idle_nudge_cadence_defaults_validates_and_survives_resume() {
    if skip() {
        return;
    }
    let rig = Rig::new("idle-nudge-cadence", &["claude"], None);
    let base = std::fs::read_to_string(&rig.config).expect("the rig config");

    let (code, stdout, stderr) = rig.launch(&["--local", "defaultidle"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("defaultidle").contains("idle_nudge_secs=300\n"),
        "the default cadence is a durable launch fact"
    );

    let invalid = base.replace(
        "watchdog = false\n",
        "watchdog = false\nidle_nudge_secs = soon\n",
    );
    assert!(std::fs::write(&rig.config, invalid).is_ok(), "bad config");
    let (code, stdout, stderr) = rig.launch(&["--local", "badidle"]);
    assert_eq!(code, Some(2), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("[workspace] idle_nudge_secs") && stderr.contains("got 'soon'."),
        "{stderr}"
    );
    assert!(!rig.dir("badidle").exists());

    let configured = base.replace(
        "watchdog = false\n",
        "watchdog = false\nidle_nudge_secs = 420\n",
    );
    assert!(
        std::fs::write(&rig.config, configured).is_ok(),
        "valid config"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "goodidle"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(rig.meta("goodidle").contains("idle_nudge_secs=420\n"));
    assert!(
        rig.tmux(&["kill-session", "-t", "=goodidle"]).0,
        "stop runtime without removing state"
    );
    let changed = base.replace(
        "watchdog = false\n",
        "watchdog = false\nidle_nudge_secs = 7\n",
    );
    assert!(std::fs::write(&rig.config, changed).is_ok());
    let (code, stdout, stderr) = rig.launch(&["--local", "goodidle"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("goodidle").contains("idle_nudge_secs=420\n"),
        "resume replaced persisted cadence"
    );
    rig.kill_server_at(&["-S", &rig.sock.display().to_string()]);
}

#[test]
fn quota_awareness_defaults_on_pins_off_and_survives_resume() {
    if skip() {
        return;
    }
    let rig = Rig::new("quota-aware", &["claude"], None);
    let base = std::fs::read_to_string(&rig.config).expect("the rig config");

    let (code, stdout, stderr) = rig.launch(&["--local", "defaultaware"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("defaultaware").contains("quota=on\n"),
        "absent means ON, pinned as a durable launch fact"
    );

    let off = base.replace("watchdog = false\n", "watchdog = false\nquota = off\n");
    assert!(std::fs::write(&rig.config, off).is_ok(), "off config");
    let (code, stdout, stderr) = rig.launch(&["--local", "offaware"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("offaware").contains("quota=off\n"),
        "the daemon's persisted awareness is missing"
    );
    assert!(
        rig.tmux(&["kill-session", "-t", "=offaware"]).0,
        "stop the first runtime without removing its state"
    );
    assert!(std::fs::write(&rig.config, base).is_ok(), "changed config");
    let (code, stdout, stderr) = rig.launch(&["--local", "offaware"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("offaware").contains("quota=off\n"),
        "resume replaced the persisted awareness from changed config"
    );
    rig.kill_server_at(&["-S", &rig.sock.display().to_string()]);
}

#[test]
#[allow(clippy::too_many_lines, reason = "one end-to-end retained-store story")]
fn a_client_profile_launches_the_configured_executable_and_home() {
    if skip() {
        return;
    }
    let rig = Rig::new("client-profile", &["claude"], None);
    let executable = rig.bin.join("claude");
    let first_home = rig.scratch.join(".claude-work");
    let second_home = rig.scratch.join(".claude-other");
    assert!(std::fs::create_dir_all(&first_home).is_ok(), "first store");
    assert!(
        std::fs::create_dir_all(&second_home).is_ok(),
        "second store"
    );
    let first_home = std::fs::canonicalize(first_home).expect("canonical first store");
    let second_home = std::fs::canonicalize(second_home).expect("canonical second store");
    assert!(
        std::fs::write(
            &rig.config,
            format!(
                "[clients]\ncc = {} config_home=$HOME/.claude-work\n\
                 [profiles]\nfable = cc --served client\n\
                 [roster]\nlead = fable\n\
                 [workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n",
                executable.display()
            )
        )
        .is_ok(),
        "a client-based config"
    );

    let (code, stdout, stderr) = rig.launch(&["--local", "lnclientprofile"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let evidence = rig.launch_argv();
    assert!(
        evidence.contains("--served client"),
        "argv evidence: {evidence}"
    );
    assert!(
        evidence.contains(&format!("CLAUDE_CONFIG_DIR={}", first_home.display())),
        "env evidence: {evidence}"
    );
    let plan = rig.plan("lnclientprofile", "main");
    assert!(
        plan.contains(&format!(r#""argv":["{}""#, executable.display())),
        "{plan}"
    );
    assert!(
        plan.contains(&format!(
            r#""CLAUDE_CONFIG_DIR":"{}""#,
            first_home.display()
        )),
        "{plan}"
    );
    let first_meta = rig.meta("lnclientprofile");
    assert!(
        first_meta.contains(&format!("config_home.main={}\n", first_home.display())),
        "{first_meta}"
    );

    let sid = first_meta
        .lines()
        .find_map(|line| line.strip_prefix("harness_session.main="))
        .unwrap_or_default();
    let key = ae::carry::project_key(
        &std::fs::canonicalize(&rig.project).unwrap_or_else(|_| rig.project.clone()),
    );
    let transcript = first_home
        .join("projects")
        .join(key)
        .join(format!("{sid}.jsonl"));
    assert!(
        std::fs::create_dir_all(transcript.parent().unwrap_or(&first_home)).is_ok()
            && std::fs::write(&transcript, "{}\n").is_ok(),
        "a retained transcript"
    );
    assert!(
        rig.tmux(&["kill-session", "-t", "=lnclientprofile"]).0,
        "the session stops"
    );
    let changed = std::fs::read_to_string(&rig.config)
        .unwrap_or_default()
        .replace(".claude-work", ".claude-other");
    assert!(std::fs::write(&rig.config, changed).is_ok(), "config moves");
    let _ = std::fs::remove_file(&rig.launched);

    let (code, stdout, stderr) = rig.launch(&["--local", "lnclientprofile"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let resumed = rig.launch_argv();
    assert!(
        resumed.contains(&format!("--resume {sid}"))
            && resumed.contains(&format!("CLAUDE_CONFIG_DIR={}", first_home.display())),
        "recorded row controls probe and exec: {resumed}"
    );
    assert!(
        !resumed.contains(&format!("CLAUDE_CONFIG_DIR={}", second_home.display())),
        "changed config does not move retained conversation: {resumed}"
    );
    let rebuilt = rig.meta("lnclientprofile");
    assert!(
        rebuilt.contains(&format!("config_home.main={}\n", first_home.display())),
        "full resume carries recorded home: {rebuilt}"
    );
}

/// Run `tmux` where it may be the process that STARTS a server. A pane inherits
/// its server's environment, not its client's, so the first command decides
/// what every pane under that server can see. The environment is dropped and
/// `HOME` and `TMUX_TMPDIR` are the scratch's own, so no keeper server or pane
/// reaches the developer's HOME. `PATH` is the test's, as the tmux binary needs it.
fn keeper_tmux(args: &[String], scratch: &Path) -> (bool, String) {
    let path = std::env::var_os("PATH").unwrap_or_else(|| panic!("test PATH"));
    let mut invocation = super::parity::Invocation::new("tmux")
        .env_cleared()
        .env("HOME", scratch)
        .env("PATH", path)
        .env("TMUX_TMPDIR", scratch)
        .arg("-u");
    for arg in args {
        invocation = invocation.arg(arg);
    }
    let out = scratch.join("keeper-out");
    let err = scratch.join("keeper-err");
    let status = super::parity::capture::raw::run(&invocation, scratch, &out, &err)
        .unwrap_or_else(|why| panic!("tmux must be runnable for a keeper: {why}"));
    (
        matches!(
            status.outcome(),
            super::parity::capture::ExitOutcome::Code(0)
        ),
        std::fs::read_to_string(&out).unwrap_or_default(),
    )
}

fn bare_session(rig: &Rig, socket: &Path, name: &str) -> String {
    let (created, pane) = rig.keeper_on(
        socket,
        &[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-s",
            name,
        ],
    );
    assert!(created, "a bare session named {name}");
    pane.trim().to_owned()
}

fn bare_named_session(rig: &Rig, server: &str, name: &str) -> String {
    let (created, pane) = rig.keeper_named(
        server,
        &[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{pane_id}",
            "-s",
            name,
        ],
    );
    assert!(created, "a bare session named {name}");
    pane.trim().to_owned()
}

fn set_named_session_env(rig: &Rig, server: &str, session: &str, key: &str, value: &str) {
    assert!(
        rig.tmux_named(
            server,
            &["set-environment", "-t", &format!("={session}"), key, value]
        )
        .0,
        "set {key} on {session}"
    );
}

/// What `$HOME` a window the SERVER opens reports: a pane inherits the server's
/// environment, not the client's, so this reads what the keeper handed down.
fn keeper_pane_home(rig: &Rig, server: Option<&str>, label: &str) -> PathBuf {
    let report = rig.scratch.join(format!("home-report-{label}"));
    let command = format!("printf '%s' \"$HOME\" > '{}'", report.display());
    let tail = ["new-window", "-d", "-t", "=keeper:", &command];
    let (opened, why) = server.map_or_else(|| rig.tmux(&tail), |name| rig.tmux_named(name, &tail));
    assert!(opened, "a window on the {label} keeper: {why}");
    let deadline = Instant::now() + PANE_WAIT;
    loop {
        if let Ok(home) = std::fs::read_to_string(&report)
            && !home.is_empty()
        {
            return PathBuf::from(home);
        }
        assert!(
            Instant::now() < deadline,
            "the {label} keeper pane reported no HOME"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Every keeper server a test starts hands its panes the rig's scratch HOME,
/// never the runner's: a pane that reads the human's HOME can reach their real
/// tool store. Both keeper doors, the socket one and the named one.
#[test]
fn a_keeper_started_pane_never_sees_the_runners_home() {
    if skip() {
        return;
    }
    let rig = Rig::idle("keeper-home");
    let scratch = std::fs::canonicalize(&rig.scratch).expect("canonical scratch");
    // The check below passes a HOME inside the scratch, so the runner's own
    // must lie outside it or the guard proves nothing.
    let runner_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    assert!(
        !std::fs::canonicalize(&runner_home).is_ok_and(|home| home.starts_with(&scratch)),
        "the guard needs a runner HOME outside the scratch: {}",
        runner_home.display()
    );
    let _socket = bare_session(&rig, &rig.sock, "keeper");
    let _named = bare_named_session(&rig, "default", "keeper");
    for (label, server) in [("socket", None), ("named", Some("default"))] {
        let home = keeper_pane_home(&rig, server, label);
        let resolved = std::fs::canonicalize(&home).unwrap_or_else(|_| home.clone());
        assert!(
            resolved.starts_with(&scratch),
            "the {label} keeper pane reports HOME {} outside the scratch {}",
            home.display(),
            scratch.display()
        );
    }
}

#[test]
fn a_verified_stopped_session_repairs_to_the_proposed_server_only_after_build() {
    if skip() {
        return;
    }
    let rig = Rig::idle("repair-stopped");
    let first = rig.launch(&["--local", "repair-stopped"]);
    assert_eq!(first.0, Some(0), "{first:?}");
    let _keep = bare_session(&rig, &rig.sock, "keep-old-server");
    assert!(
        rig.tmux(&["kill-session", "-t", "=repair-stopped"]).0,
        "stop the recorded session while its server remains queryable"
    );
    let old_meta = rig.meta("repair-stopped");
    let destination = rig.scratch.join("repair-destination.sock");

    let resumed = rig.launch_with_server(
        "socket",
        &destination.display().to_string(),
        &["--local", "repair-stopped"],
    );
    let new_meta = rig.meta("repair-stopped");

    assert_eq!(resumed.0, Some(0), "{resumed:?}");
    assert!(!rig.sessions().contains(&"repair-stopped".to_owned()));
    assert!(
        rig.sessions_on(&["-S", &destination.display().to_string()])
            .contains(&"repair-stopped".to_owned())
    );
    assert_ne!(
        new_meta, old_meta,
        "the successful build publishes the move"
    );
    assert!(
        new_meta.contains(&format!("tmux_server={}\n", destination.display())),
        "{new_meta}"
    );
    rig.kill_server_at(&["-S", &destination.display().to_string()]);
}

#[test]
fn a_failed_creation_keeps_the_old_pair_and_the_next_resume_can_repair_it() {
    if skip() {
        return;
    }
    let rig = Rig::idle("repair-retry");
    let first = rig.launch(&["--local", "repair-retry"]);
    assert_eq!(first.0, Some(0), "{first:?}");
    let _keep = bare_session(&rig, &rig.sock, "keep-retry-source");
    assert!(
        rig.tmux(&["kill-session", "-t", "=repair-retry"]).0,
        "stop the recorded session while its server remains queryable"
    );
    let before = rig.meta("repair-retry");
    let parent = rig.scratch.join("late-socket-dir");
    let destination = parent.join("sock");

    let failed = rig.launch_with_server(
        "socket",
        &destination.display().to_string(),
        &["--local", "repair-retry"],
    );
    assert_eq!(failed.0, Some(1), "{failed:?}");
    assert_eq!(rig.meta("repair-retry"), before);

    assert!(std::fs::create_dir_all(&parent).is_ok(), "socket parent");
    let retried = rig.launch_with_server(
        "socket",
        &destination.display().to_string(),
        &["--local", "repair-retry"],
    );
    assert_eq!(retried.0, Some(0), "{retried:?}");
    assert!(
        rig.meta("repair-retry")
            .contains(&format!("tmux_server={}\n", destination.display()))
    );
    rig.kill_server_at(&["-S", &destination.display().to_string()]);
}

#[test]
fn a_running_session_keeps_its_recorded_server_and_pair() {
    if skip() {
        return;
    }
    let rig = Rig::idle("repair-running");
    let first = rig.launch(&["--local", "repair-running"]);
    assert_eq!(first.0, Some(0), "{first:?}");
    let before = rig.meta("repair-running");
    let other = rig.scratch.join("unused-destination.sock");

    let resumed = rig.launch_with_server(
        "socket",
        &other.display().to_string(),
        &["--local", "repair-running"],
    );

    assert_eq!(resumed.0, Some(0), "{resumed:?}");
    assert!(rig.sessions().contains(&"repair-running".to_owned()));
    assert!(
        rig.sessions_on(&["-S", &other.display().to_string()])
            .is_empty(),
        "the proposed server stays cold"
    );
    assert_eq!(rig.meta("repair-running"), before);
}

#[test]
fn an_unknown_recorded_server_refuses_without_changing_meta() {
    if skip() {
        return;
    }
    let rig = Rig::idle("repair-unknown");
    let first = rig.launch(&["--local", "repair-unknown"]);
    assert_eq!(first.0, Some(0), "{first:?}");
    let before = rig.meta("repair-unknown");
    let other = rig.scratch.join("unknown-destination.sock");

    assert!(
        std::fs::set_permissions(&rig.sock, std::fs::Permissions::from_mode(0o000)).is_ok(),
        "make the recorded server unreachable, not absent"
    );

    let refused = rig.launch_with_server(
        "socket",
        &other.display().to_string(),
        &["--local", "repair-unknown"],
    );
    assert!(
        std::fs::set_permissions(&rig.sock, std::fs::Permissions::from_mode(0o600)).is_ok(),
        "restore the socket for rig cleanup"
    );

    assert_eq!(refused.0, Some(1), "{refused:?}");
    assert!(refused.2.contains("cannot verify"), "{refused:?}");
    assert_eq!(rig.meta("repair-unknown"), before);
}

#[test]
fn a_destination_namesake_refuses_before_the_old_pair_changes() {
    if skip() {
        return;
    }
    let rig = Rig::idle("repair-namesake");
    let first = rig.launch(&["--local", "repair-namesake"]);
    assert_eq!(first.0, Some(0), "{first:?}");
    let _keep = bare_session(&rig, &rig.sock, "keep-namesake-source");
    assert!(
        rig.tmux(&["kill-session", "-t", "=repair-namesake"]).0,
        "stop the recorded session"
    );
    let before = rig.meta("repair-namesake");
    let destination = rig.scratch.join("namesake-destination.sock");
    let _foreign = bare_session(&rig, &destination, "repair-namesake");

    let refused = rig.launch_with_server(
        "socket",
        &destination.display().to_string(),
        &["--local", "repair-namesake"],
    );

    assert_eq!(refused.0, Some(1), "{refused:?}");
    assert!(refused.2.contains("exists but is not an ae session"));
    assert_eq!(rig.meta("repair-namesake"), before);
    rig.kill_server_at(&["-S", &destination.display().to_string()]);
}

#[test]
fn an_owned_pre_pair_session_is_backfilled_on_historical_default() {
    if skip() {
        return;
    }
    let rig = Rig::idle("legacy-owned");
    let pane = bare_named_session(&rig, "default", "legacy-owned");
    let historical_socket = rig
        .tmux_named("default", &["display-message", "-p", "#{socket_path}"])
        .1
        .trim()
        .to_owned();
    set_named_session_env(&rig, "default", "legacy-owned", "AE_SESSION", "1");
    set_named_session_env(
        &rig,
        "default",
        "legacy-owned",
        "AE_HOME",
        &rig.home.display().to_string(),
    );
    let dir = rig.dir("legacy-owned");
    std::fs::create_dir_all(&dir).expect("legacy session dir");
    std::fs::write(
        dir.join("meta"),
        format!("schema=2\nsession=legacy-owned\nmain_pane={pane}\nmode=local\n"),
    )
    .expect("legacy meta");
    let proposed = rig.scratch.join("legacy-unused.sock");

    let resumed = rig.launch_with_server(
        "socket",
        &proposed.display().to_string(),
        &["--local", "legacy-owned"],
    );
    let meta = rig.meta("legacy-owned");

    assert_eq!(resumed.0, Some(0), "{resumed:?}");
    assert!(meta.contains("tmux_server_kind=socket\n"), "{meta}");
    assert!(
        meta.contains(&format!("tmux_server={historical_socket}\n")),
        "the backfill records the historical server's proven socket: {meta}"
    );
    assert!(
        rig.sessions_on(&["-S", &proposed.display().to_string()])
            .is_empty(),
        "the caller/proposed server gets no duplicate"
    );
    rig.kill_server_at(&["-L", "default"]);
}

#[test]
fn a_pre_pair_lookalike_from_another_home_is_refused_byte_for_byte() {
    if skip() {
        return;
    }
    let rig = Rig::idle("legacy-foreign");
    let pane = bare_named_session(&rig, "default", "legacy-foreign");
    let other_home = rig.scratch.join("other-home");
    std::fs::create_dir_all(&other_home).expect("foreign home");
    set_named_session_env(&rig, "default", "legacy-foreign", "AE_SESSION", "1");
    set_named_session_env(
        &rig,
        "default",
        "legacy-foreign",
        "AE_HOME",
        &other_home.display().to_string(),
    );
    let dir = rig.dir("legacy-foreign");
    std::fs::create_dir_all(&dir).expect("legacy session dir");
    let before = format!("schema=2\nsession=legacy-foreign\nmain_pane={pane}\nmode=local\n");
    std::fs::write(dir.join("meta"), &before).expect("legacy meta");

    let refused = rig.launch_with_server(
        "socket",
        &rig.scratch.join("unused.sock").display().to_string(),
        &["--local", "legacy-foreign"],
    );

    assert_eq!(refused.0, Some(1), "{refused:?}");
    assert!(refused.2.contains("could not prove"), "{refused:?}");
    assert_eq!(rig.meta("legacy-foreign"), before);
    rig.kill_server_at(&["-L", "default"]);
}

#[test]
fn attach_outside_tmux_uses_the_destination_server() {
    if skip() {
        return;
    }
    let rig = Rig::idle("attach-outside");
    let first = rig.launch(&["--local", "attach-outside"]);
    assert_eq!(first.0, Some(0), "{first:?}");

    let attached = rig.launch_attaching(&rig.sock, None, &["--local", "attach-outside"]);

    assert_ne!(
        attached.0,
        Some(0),
        "a non-terminal cannot attach: {attached:?}"
    );
    assert!(
        attached.1.is_empty(),
        "no foreign-server hint: {attached:?}"
    );
    assert!(
        !attached.2.contains("no sessions") && !attached.2.contains("can't find session"),
        "the attach reached the recorded destination: {attached:?}"
    );
}

#[test]
fn attach_inside_the_same_server_uses_switch_client() {
    if skip() {
        return;
    }
    let rig = Rig::idle("attach-same");
    let first = rig.launch(&["--local", "attach-same"]);
    assert_eq!(first.0, Some(0), "{first:?}");
    let caller = bare_session(&rig, &rig.sock, "same-server-caller");

    let switched = rig.launch_attaching(
        &rig.sock,
        Some((&rig.sock, &caller)),
        &["--local", "attach-same"],
    );

    assert!(
        switched.1.is_empty(),
        "no foreign-server hint: {switched:?}"
    );
    assert!(
        !switched.2.contains("can't find session") && !switched.2.contains("no sessions"),
        "switch-client reached the recorded destination: {switched:?}"
    );
}

#[test]
fn attach_inside_a_foreign_server_prints_the_destination_command() {
    if skip() {
        return;
    }
    let rig = Rig::idle("attach-foreign");
    let first = rig.launch(&["--local", "attach-foreign"]);
    assert_eq!(first.0, Some(0), "{first:?}");
    let foreign = rig.scratch.join("foreign.sock");
    let caller = bare_session(&rig, &foreign, "foreign-caller");

    let hinted = rig.launch_attaching(
        &rig.sock,
        Some((&foreign, &caller)),
        &["--local", "attach-foreign"],
    );

    assert_eq!(hinted.0, Some(0), "{hinted:?}");
    assert_eq!(
        hinted.1,
        format!(
            "Session 'attach-foreign' is on another tmux server. Attach with: tmux -S {} attach -t \"=attach-foreign\"\n",
            rig.sock.display()
        )
    );
    assert!(hinted.2.is_empty(), "{hinted:?}");
    rig.kill_server_at(&["-S", &foreign.display().to_string()]);
}

/// The whole local launch: session, pane, stamps, meta, helpers, launch script,
/// and an agent that actually started from the pasted script.
#[test]
fn a_local_launch_builds_the_whole_session() {
    if skip() {
        return;
    }
    let rig = Rig::new("local", &["claude"], None);
    let (code, stdout, stderr) = rig.launch(&["--local", "lnlocal"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    // The hint names a command that EXISTS.
    assert!(!stdout.contains("orchestrator --attach"), "{stdout}");

    // The SESSION and its stamped pane.
    let panes = rig.panes("lnlocal");
    let lead = panes
        .iter()
        .find(|(_, slot, _)| slot == "main")
        .unwrap_or_else(|| panic!("a stamped main pane: {panes:?}"));
    assert_eq!(lead.2, "lead", "the pane carries the bare v2 name");

    // The META, published as one v2 document.
    let meta = rig.meta("lnlocal");
    for row in [
        "session=lnlocal",
        "mode=local",
        "schema=2",
        "seat.main=lead",
        "profile.main=claude",
        "tmux_server_kind=socket",
    ] {
        assert!(meta.contains(row), "meta is missing {row}:\n{meta}");
    }
    // THE SHAPE ROW, asserted on a meta a real launch published. A unit test
    // over the chain's own parser cannot see this: delete the row's emission
    // and every such test stays green while every new session becomes
    // unresumable, because a missing row IS the refusal. Written against the
    // chain's OWN current version, so a bump moves this pin with it instead of
    // leaving a literal behind that pins the shape ae no longer writes.
    let shape = format!("{}={}", ae::migrate::KEY, ae::migrate::CURRENT);
    assert!(meta.contains(&shape), "meta is missing {shape}:\n{meta}");
    assert!(
        meta.contains(&format!("work_dir={}", rig.project.display())),
        "local mode works in the caller's own directory:\n{meta}"
    );
    assert!(
        meta.contains("ae_core="),
        "the core is pinned per session:\n{meta}"
    );
    // The row the launch writes IS the version this core migrates to — spelled
    // from the module rather than from the literal above, so a bump to the
    // chain that forgets the writer fails here.
    assert!(
        meta.contains(&format!("meta_version={}", ae::migrate::CURRENT)),
        "the launch wrote a shape row this ae does not read:\n{meta}"
    );

    // The HELPERS, every one a LINK to the core this session is pinned to.
    let dir = rig.dir("lnlocal");
    let pinned = meta
        .lines()
        .find_map(|line| line.strip_prefix("ae_core="))
        .unwrap_or_default();
    assert!(!pinned.is_empty(), "the core pin is written:\n{meta}");
    for helper in ae::shim::HELPERS {
        let path = dir.join(helper.name);
        let kind = std::fs::symlink_metadata(&path)
            .unwrap_or_else(|why| panic!("the {} helper should exist: {why}", helper.name));
        assert!(kind.file_type().is_symlink(), "{} is a link", helper.name);
        assert_eq!(
            std::fs::read_link(&path).unwrap_or_default(),
            Path::new(pinned),
            "{} points at the pinned core",
            helper.name
        );
    }
    assert!(
        std::fs::read_to_string(dir.join("workspace.md"))
            .unwrap_or_default()
            .contains("lead"),
        "the manifest names the roster"
    );

    // NO LAUNCH SCRIPT: the pane's command is the core, and no shell file is
    // written into the session directory.
    assert!(
        !dir.join("launch.main.sh").exists(),
        "slice Z2 writes no bash into a session directory"
    );
    // The ARGV the agent actually got, and the same argv reported without a
    // pane.
    let argv = rig.launch_argv();
    assert!(
        dir.join("launch.main.started").is_file(),
        "`_run` marked the seat launched before becoming the tool"
    );
    assert!(
        argv.contains("--session-id"),
        "a fresh claude bakes its id: {argv}"
    );
    assert!(
        argv.contains("--append-system-prompt"),
        "the context rides claude's own channel: {argv}"
    );
    let plan = rig.plan("lnlocal", "main");
    assert!(
        plan.contains(r#""mode":"resume""#),
        "the seat has run once: {plan}"
    );
    assert!(plan.contains(r#""tool":"claude""#), "{plan}");
    assert!(
        plan.contains(r#""env_unset":["CLAUDECODE","CLAUDE_CODE_SESSION"]"#),
        "the nesting guard is an ENV delta now, not an `env` word in a shell string: {plan}"
    );
    assert!(
        plan.contains(r#""CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION":"0""#),
        "{plan}"
    );
}

/// A Claude seat needs a launch id for the observed-model CAS even though it
/// receives its harness session id at launch and needs no post-launch capture.
/// The observation is REPORTED (the rows survive the stop), but the display
/// label is never replayed: the resume stays on the profile pin.
#[test]
fn a_claude_launch_records_its_identity_and_reports_without_replaying_its_model() {
    if skip() {
        return;
    }
    let rig = Rig::new("claude-launch-id", &["claude"], None);
    let fake = rig.bin.join("claude");
    let body = std::fs::read_to_string(&fake)
        .unwrap_or_else(|why| panic!("the claude fake should read: {why}"));
    let body = super::support::edit_once(
        &body,
        r#"print "fake agent transcript\r\n";
print "$border\r\n" if $0 =~ /claude\z/;
print "\e[1m$ornament\e[0m$nbsp\r\n";
if ($codex) { print "\r\n"; } else { print "$border\r\n"; }
print "  fake-model  ~/x\r\n";"#,
        r#"print "$border\r\n";
print "\e[1m$ornament\e[0m$nbsp\r\n";
print "$border\r\n";
print "  🧠 Opus 5 (xhigh)  📁 ae\r\n";
print "  ⏵⏵ bypass permissions on\r\n";"#,
    );
    assert!(
        std::fs::write(&fake, body).is_ok(),
        "the real Claude footer"
    );
    add_profile(
        &rig,
        "claudefix",
        &format!("{} --model fable", fake.display()),
    );

    let session = "lnclaudeidentity";
    let (code, stdout, stderr) = rig.launch(&["--local", session, "--lead", "claudefix"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let meta = rig.meta(session);
    let launch_id = meta
        .lines()
        .find_map(|line| line.strip_prefix("launch_id.main="))
        .unwrap_or_else(|| panic!("the Claude seat needs a launch id:\n{meta}"));
    assert!(!launch_id.is_empty(), "the launch id is non-empty: {meta}");
    assert!(
        !meta.contains("capture_floor.main="),
        "Claude does not start post-launch capture: {meta}"
    );
    let argv = rig.launch_argv();
    assert!(
        !argv.contains("LAUNCH_ID"),
        "the meta-only id must not enter Claude's context: {argv}"
    );

    // The lead's own pane: a session target names the active one, the chat.
    let lead = rig
        .panes(session)
        .into_iter()
        .find(|(_, slot, _)| slot == "main")
        .map_or_else(|| panic!("a stamped main pane"), |(pane, _, _)| pane);
    observe(
        |args| rig.tmux(args),
        &["capture-pane", "-p", "-t", &lead],
        Instant::now() + WITNESS_WAIT,
        |frame| frame.contains("🧠 Opus 5 (xhigh)"),
    );
    let (code, stdout, stderr) = public(&rig, &["stop", session]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let stopped = rig.meta(session);
    assert!(
        stopped.contains("observed_model.main=Opus 5\n"),
        "{stopped}"
    );
    assert!(
        stopped.contains("observed_model_pin.main=fable\n"),
        "{stopped}"
    );
    let plan = rig.plan(session, "main");
    assert!(
        plan.contains("\"--model\",\"fable\""),
        "the resume stays on the profile pin: {plan}"
    );
    assert!(
        !plan.contains("\"--model\",\"Opus 5\""),
        "the observed display label is never replayed as a flag value: {plan}"
    );
}

/// A helper LINK really is the core: `state` writes the caller's declaration,
/// and `peek` reads a pane back — both through a file that is nothing but a
/// symlink to the binary answering.
#[test]
fn a_helper_link_is_the_core_with_its_own_session() {
    if skip() {
        return;
    }
    let rig = Rig::new("link", &["claude"], None);
    let (code, stdout, stderr) = rig.launch(&["--local", "lnlink"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let dir = rig.dir("lnlink");
    let lead = rig
        .panes("lnlink")
        .into_iter()
        .find(|(_, slot, _)| slot == "main")
        .map(|(pane, _, _)| pane)
        .unwrap_or_default();

    let out = helper(&dir.join("state"))
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", &lead)
        .args(["working", "proving the link"])
        .output()
        .unwrap_or_else(|why| panic!("the state link should run: {why}"));
    assert!(
        out.status.success(),
        "state link: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        std::fs::read_to_string(dir.join("events.jsonl"))
            .unwrap_or_default()
            .contains("proving the link"),
        "the core wrote the declaration through the link"
    );

    // The agent draws its transcript when its own process gets there, which is
    // not when the launch returns.
    let mut seen = String::new();
    for _ in 0..200 {
        let out = helper(&dir.join("peek"))
            .env("TMUX", format!("{},0,0", rig.sock.display()))
            .env("TMUX_PANE", &lead)
            .args(["lead", "20"])
            .output()
            .unwrap_or_else(|why| panic!("the peek link should run: {why}"));
        assert!(
            out.status.success(),
            "peek link: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        seen = String::from_utf8_lossy(&out.stdout).into_owned();
        if seen.contains("fake agent transcript") {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("peek never read the pane back: {seen}");
}

/// A resume re-runs the SAME session with the resume variant, and does not
/// rebuild it.
#[test]
#[allow(clippy::too_many_lines, reason = "one end-to-end resume story")]
fn a_resume_reruns_with_the_resume_variant() {
    if skip() {
        return;
    }
    let rig = Rig::new("resume", &["claude"], None);
    let (code, stdout, stderr) = rig.launch(&["--local", "lnres"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    // Wait for the agent to actually be running before killing its session:
    // the seat is only "launched once" after `_run` has become the tool.
    assert!(
        !rig.launch_argv().is_empty(),
        "the pasted command started the agent"
    );
    assert!(
        rig.dir("lnres").join("launch.main.started").is_file(),
        "the first run marked the seat"
    );
    let fresh = rig.meta("lnres");
    let created = fresh
        .lines()
        .find_map(|line| line.strip_prefix("created="))
        .unwrap_or_default()
        .to_owned();
    let started = fresh
        .lines()
        .find_map(|line| line.strip_prefix("started="))
        .unwrap_or_default()
        .to_owned();
    assert!(
        created.parse::<i64>().is_ok_and(|epoch| epoch > 0),
        "fresh launch records created: {fresh}"
    );
    assert_eq!(started, created, "one instant owns both first-launch rows");
    let sid = fresh
        .lines()
        .find_map(|line| line.strip_prefix("harness_session.main="))
        .unwrap_or_default()
        .to_owned();
    assert!(!sid.is_empty(), "claude's id is known upfront:\n{fresh}");
    let config_home_row = fresh
        .lines()
        .find_map(|line| line.strip_prefix("config_home.main="))
        .unwrap_or_default()
        .to_owned();
    let config_home = config_home_row
        .strip_prefix("implicit:")
        .unwrap_or_default()
        .to_owned();
    let config_home_base_row = fresh
        .lines()
        .find_map(|line| line.strip_prefix("config_home_base.main="))
        .unwrap_or_default()
        .to_owned();
    assert_eq!(
        Path::new(&config_home),
        std::fs::canonicalize(rig.scratch.join(".claude"))
            .expect("canonical default")
            .as_path(),
        "first start pins its canonical store: {fresh}"
    );
    assert_eq!(
        Path::new(&config_home_base_row),
        std::fs::canonicalize(&rig.scratch)
            .expect("canonical HOME")
            .as_path(),
        "first start pins the HOME that selected its implicit store: {fresh}"
    );

    // The session stops; its state stays.
    assert!(
        rig.tmux(&["kill-session", "-t", "lnres"]).0,
        "the kill lands"
    );
    ae::meta::rewrite(&rig.dir("lnres"), "started", Some("1"))
        .expect("fixture makes the prior started value observable");

    let (code, stdout, stderr) = rig.launch(&["--local", "lnres"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("Resuming session lnres"),
        "the resume announces itself: {stdout}"
    );
    let resumed_meta = rig.meta("lnres");
    assert!(
        resumed_meta.contains(&format!("created={created}\n")),
        "resume preserves first creation: {resumed_meta}"
    );
    assert!(
        resumed_meta
            .lines()
            .find_map(|line| line.strip_prefix("started="))
            .is_some_and(|value| value != "1" && value.parse::<i64>().is_ok_and(|epoch| epoch > 1)),
        "resume refreshes started: {resumed_meta}"
    );
    // THE RESUME DECISION IS THE CORE'S NOW, and it is the start marker plus a
    // probe rather than a shell `if` in a generated script.
    let plan = rig.plan("lnres", "main");
    assert!(plan.contains(r#""mode":"resume""#), "{plan}");
    assert!(
        plan.contains(r#""--session-id""#)
            && !plan.contains(r#""--continue""#)
            && !plan.contains(&format!(r#""--resume","{sid}""#)),
        "no transcript for this id, so the fresh-start fallback: {plan}"
    );

    // The resumed pane's `_run` minted the fresh conversation's id
    // and recorded it BEFORE its exec — so once the second argv lands, the
    // meta row equals the argv's `--session-id` and the passed-over id is the
    // predecessor.
    let minted = last_session_id(&rig);
    let resumed_meta = rig.meta("lnres");
    assert!(
        resumed_meta.contains(&format!("harness_session.main={minted}\n")),
        "the argv id is the recorded id: {resumed_meta}"
    );
    assert!(
        resumed_meta.contains(&format!("harness_session_prior.main=claude:{sid}\n")),
        "the passed-over id is the tagged predecessor: {resumed_meta}"
    );

    // Plant the transcript claude would have written, and the same seat resumes
    // the SAME conversation. The fallback above MINTED a new recorded id, so
    // the fixture restores the old one: what is proven here is the transcript
    // probe.
    ae::meta::rewrite(&rig.dir("lnres"), "harness_session.main", Some(&sid))
        .expect("the fixture restores the recorded id");
    let home = rig.scratch.display().to_string();
    // The PHYSICAL path, because the probe asks `getcwd(2)` — which is what
    // claude's own `process.cwd()` asks, and on macOS `/tmp` is a symlink.
    let key = ae::carry::project_key(
        &std::fs::canonicalize(&rig.project).unwrap_or_else(|_| rig.project.clone()),
    );
    let transcripts = Path::new(&home).join(".claude/projects").join(key);
    assert!(
        std::fs::create_dir_all(&transcripts).is_ok(),
        "a transcript dir"
    );
    let transcript = transcripts.join(format!("{sid}.jsonl"));
    assert!(std::fs::write(&transcript, "{}\n").is_ok(), "a transcript");
    let plan = rig.plan("lnres", "main");
    let _ = std::fs::remove_file(&transcript);
    assert!(
        plan.contains(&format!(r#""--resume","{sid}""#)),
        "the resume asks for the SAME conversation: {plan}"
    );

    assert!(
        rig.meta("lnres")
            .contains(&format!("harness_session.main={sid}")),
        "the id survives the resume"
    );
    assert!(
        rig.meta("lnres")
            .contains(&format!("config_home.main={config_home_row}\n")),
        "the recorded config home survives the full meta rebuild"
    );
    assert!(
        rig.meta("lnres")
            .contains(&format!("config_home_base.main={config_home_base_row}\n")),
        "the recorded implicit HOME survives the full meta rebuild"
    );
    assert!(
        !rig.dir("lnres").join("launch.main.sh").exists(),
        "and no bash was written to decide any of it"
    );
}

const OWN_WORKER_ID: &str = "22222222-2222-4222-8222-222222222222";

/// A stopped session with a Claude worker `scout`, as `spawn --dir` records it.
fn stopped_with_own_worker(rig: &Rig, name: &str) -> (OwnedScratch, PathBuf) {
    let (code, out, err) = rig.launch(&["--local", name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(rig.tmux(&["kill-session", "-t", name]).0, "the kill lands");
    let root = OwnedScratch::root("own", name);
    assert!(std::fs::create_dir_all(root.join("tree")).is_ok());
    let folder = std::fs::canonicalize(root.join("tree"))
        .unwrap_or_else(|why| panic!("the worker's folder: {why}"));
    let meta = rig.meta(name);
    let mut rows = format!(
        "{meta}seat.spawned.0=scout\nprofile.spawned.0=claude\nagent_bin.spawned.0=claude\n\
         work_dir.spawned.0={}\nharness_session.spawned.0={OWN_WORKER_ID}\n",
        folder.display()
    );
    for line in meta.lines().filter(|line| line.starts_with("config_home")) {
        let _ = writeln!(rows, "{}", line.replacen(".main=", ".spawned.0=", 1));
    }
    assert!(std::fs::write(rig.dir(name).join("meta"), rows).is_ok());
    assert!(std::fs::write(rig.dir(name).join("launch.spawned.0.started"), "").is_ok());
    let key = ae::carry::project_key(&folder);
    let project = rig.scratch.join(".claude/projects").join(key);
    assert!(std::fs::create_dir_all(&project).is_ok());
    let transcript = project.join(format!("{OWN_WORKER_ID}.jsonl"));
    assert!(std::fs::write(transcript, "{}\n").is_ok());
    (root, folder)
}

/// The fake's log, once it holds `starts` starts.
fn log_after(rig: &Rig, starts: usize) -> String {
    let mut log = String::new();
    for _ in 0..800 {
        log = std::fs::read_to_string(&rig.launched).unwrap_or_default();
        if log.matches("CLAUDE_CONFIG_DIR=").count() >= starts {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    log
}

/// Every seat pane as `name|folder`.
fn agent_folders(rig: &Rig, session: &str) -> String {
    let format = "#{@ae_agent}|#{pane_current_path}";
    rig.tmux(&["list-panes", "-s", "-t", session, "-F", format])
        .1
}

/// `alive` of the seat `name` in `ae list --json`.
fn listed_alive(rig: &Rig, session: &str, name: &str) -> Option<bool> {
    let (_, digest, _) = public(rig, &["list", "--json"]);
    let document = ae::json::parse(digest.trim_end());
    let document = document.unwrap_or_else(|why| panic!("{why:?}: {digest}"));
    let named = |list: Option<&Value>, name: &str| match list {
        Some(Value::Arr(entries)) => entries
            .iter()
            .find(|entry| entry.get_str("name") == Some(name))
            .cloned(),
        _ => None,
    };
    let own = named(document.get("sessions"), session)?;
    match named(own.get("agents"), name)?.get("alive") {
        Some(Value::Bool(alive)) => Some(*alive),
        _ => None,
    }
}

#[test]
fn a_resumed_worker_with_its_own_folder_returns_to_it_and_its_conversation() {
    if skip() {
        return;
    }
    let rig = Rig::new("ownres", &["claude"], None);
    let (_root, folder) = stopped_with_own_worker(&rig, "ownres");

    let (code, out, err) = rig.launch(&["--local", "ownres"]);

    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    // Three starts: the first main, the resumed main and the resumed worker.
    let log = log_after(&rig, 3);
    let panes = agent_folders(&rig, "ownres");
    let home = format!("scout|{}\n", folder.display());
    assert!(panes.contains(&home), "{home}: {panes}");
    assert!(log.contains(&format!("--resume {OWN_WORKER_ID}")), "{log}");
    let kept = format!("harness_session.spawned.0={OWN_WORKER_ID}\n");
    assert!(rig.meta("ownres").contains(&kept), "{log}");
}

#[test]
fn a_resume_with_a_vanished_worker_folder_leaves_only_that_worker_down() {
    if skip() {
        return;
    }
    let rig = Rig::new("owngone", &["claude"], None);
    let (_root, folder) = stopped_with_own_worker(&rig, "owngone");
    assert!(std::fs::remove_dir_all(&folder).is_ok());

    let (code, out, err) = rig.launch(&["--local", "owngone"]);

    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    let gone = folder.display().to_string();
    let said = format!("{out}{err}");
    assert!(err.contains(&gone), "{said}");
    assert!(err.contains("relaunch scout"), "{said}");
    assert!(err.contains("create") || err.contains("restore"), "{said}");
    assert_eq!(said.matches("relaunch scout").count(), 1, "{said}");
    // The main seat started. The worker got no tool and no new conversation.
    let log = log_after(&rig, 2);
    assert_eq!(log.matches("CLAUDE_CONFIG_DIR=").count(), 2, "{log}");
    let meta = rig.meta("owngone");
    let folder_row = format!("work_dir.spawned.0={gone}\n");
    let id_row = format!("harness_session.spawned.0={OWN_WORKER_ID}\n");
    let held = meta.contains(&folder_row) && meta.contains(&id_row);
    assert!(held, "{meta}");
    // Down is a stamped pane without a tool, not a pane that is missing.
    let panes = agent_folders(&rig, "owngone");
    assert!(panes.lines().any(|p| p.starts_with("scout|")), "{panes}");
    for _ in 0..200 {
        if listed_alive(&rig, "owngone", "scout") == Some(false) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(listed_alive(&rig, "owngone", "scout"), Some(false));
    assert_eq!(listed_alive(&rig, "owngone", "lead"), Some(true));
    let (_, listed, _) = public(&rig, &["list"]);
    let down = |row: &&str| row.split_whitespace().any(|word| word == "!");
    let marked: Vec<&str> = listed.lines().filter(down).collect();
    let named = marked.first().and_then(|row| row.split_whitespace().next());
    assert!(marked.len() == 1 && named == Some("scout"), "{listed}");
    // The folder returns. No exit code check: this fake runs as `perl`.
    assert!(std::fs::create_dir_all(&folder).is_ok());
    let (_, out, err) = public(&rig, &["@owngone", "relaunch", "scout"]);
    let log = log_after(&rig, 3);
    let resume = format!("--resume {OWN_WORKER_ID}");
    assert!(log.contains(&resume), "{out}{err}\n{log}");
    let panes = agent_folders(&rig, "owngone");
    assert!(panes.contains(&format!("scout|{gone}\n")), "{panes}");
    assert_eq!(listed_alive(&rig, "owngone", "scout"), Some(true));
}

#[test]
fn a_resume_with_a_file_at_the_worker_folder_leaves_only_that_worker_down() {
    if skip() {
        return;
    }
    let rig = Rig::new("ownblk", &["claude"], None);
    let (_root, folder) = stopped_with_own_worker(&rig, "ownblk");
    assert!(std::fs::remove_dir_all(&folder).is_ok());
    assert!(std::fs::write(&folder, "").is_ok());

    let (code, out, err) = rig.launch(&["--local", "ownblk"]);

    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    let gone = folder.display().to_string();
    assert!(err.contains(&gone), "{out}{err}");
    let why = ["directory", "a file", "not a folder"];
    assert!(why.iter().any(|why| err.contains(why)), "{err}");
    assert_eq!(err.matches("relaunch scout").count(), 1, "{out}{err}");
    let log = log_after(&rig, 2);
    assert_eq!(log.matches("CLAUDE_CONFIG_DIR=").count(), 2, "{log}");
    let meta = rig.meta("ownblk");
    let folder_row = format!("work_dir.spawned.0={gone}\n");
    assert!(meta.contains(&folder_row), "{meta}");
    let id_row = format!("harness_session.spawned.0={OWN_WORKER_ID}\n");
    assert!(meta.contains(&id_row), "{meta}");
    assert_eq!(listed_alive(&rig, "ownblk", "scout"), Some(false));
    assert_eq!(listed_alive(&rig, "ownblk", "lead"), Some(true));
    // The started seat shows the line that ran it; the down one never got one.
    let panes = rig.panes("ownblk");
    let [lead, scout] = ["lead", "scout"].map(|name| {
        let found = panes.iter().find(|pane| pane.2 == name);
        let pane = found.unwrap_or_else(|| panic!("no pane {name}"));
        let ask = ["capture-pane", "-p", "-S", "-", "-t", &pane.0];
        rig.tmux(&ask).1.replace('\n', "")
    });
    assert!(lead.contains(ae::cli::RUN), "{lead}");
    assert!(!scout.contains(ae::cli::RUN), "{scout}");
}

/// The words of a DETACHED resume (`<name> --no-attach --resume`, what a restart
/// without a terminal runs) hand the client in its own pane the value that keeps
/// Claude Code's resume question away; the first start hands it nothing.
#[test]
fn resumeask_a_detached_resume_hands_the_variable_to_the_client_in_its_pane() {
    const VARIABLE: &str = "CLAUDE_CODE_RESUME_THRESHOLD_MINUTES";
    if skip() {
        return;
    }
    let rig = Rig::new("resumeask", &["claude"], None);
    let fake = rig.bin.join("claude");
    let config_home = r#"print $log "CLAUDE_CONFIG_DIR="#;
    let body = std::fs::read_to_string(&fake)
        .unwrap_or_else(|why| panic!("the claude fake should read: {why}"));
    assert_eq!(body.matches(config_home).count(), 1, "one report row");
    let body = body.replace(
        config_home,
        &format!(
            "print $log \"RESUME_AGE=\", ($ENV{{{VARIABLE}}} // \"<unset>\"), \"\\n\";\n{config_home}"
        ),
    );
    assert!(std::fs::write(&fake, body).is_ok(), "a reporting fake");
    let start = |tail: &[&str]| {
        let out = rig
            .launch_command_with_server("socket", &rig.sock.display().to_string(), tail)
            .env_remove(VARIABLE)
            .output()
            .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
        assert!(
            out.status.success(),
            "{tail:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    // The report of start number `starts`: its argv row and its value.
    let report = |starts: usize| {
        for _ in 0..800 {
            let seen = std::fs::read_to_string(&rig.launched).unwrap_or_default();
            if seen.matches("CLAUDE_CONFIG_DIR=").count() >= starts {
                let value = seen
                    .lines()
                    .filter_map(|line| line.strip_prefix("RESUME_AGE="))
                    .nth(starts - 1)
                    .map_or_else(
                        || panic!("start {starts} reports the variable: {seen}"),
                        str::to_owned,
                    );
                return (seen, value);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("start {starts} never became the client")
    };

    start(&["--local", "lnask"]);
    let (_, first) = report(1);
    assert_eq!(first, "<unset>", "a fresh start gets nothing new");

    let meta = rig.meta("lnask");
    let sid = meta
        .lines()
        .find_map(|line| line.strip_prefix("harness_session.main="))
        .unwrap_or_else(|| panic!("claude's id is known upfront:\n{meta}"));
    let key = ae::carry::project_key(
        &std::fs::canonicalize(&rig.project).unwrap_or_else(|_| rig.project.clone()),
    );
    let transcripts = rig.scratch.join(".claude/projects").join(key);
    assert!(
        std::fs::create_dir_all(&transcripts).is_ok()
            && std::fs::write(transcripts.join(format!("{sid}.jsonl")), "{}\n").is_ok(),
        "a transcript"
    );
    assert!(
        rig.tmux(&["kill-session", "-t", "lnask"]).0,
        "the kill lands"
    );

    start(&["lnask", "--resume"]);
    let (seen, resumed) = report(2);
    assert!(
        seen.contains(&format!("--resume {sid}")),
        "the same conversation: {seen}"
    );
    assert_eq!(resumed, "99999999", "{seen}");
}

/// What a resume leaves on a flag tool's meta rows: the predecessor row it
/// CARRIES through the rebuild (a row the rebuild does not enumerate is
/// deleted) — and the resumed pane's `_run` then MINTS the fresh
/// conversation's id and records it, so the meta row equals the argv's
/// `--session-id`. (The REBUILD still never mints; that boundary is pinned at
/// the id choice in `src/l4_orchestration/session_launch.rs`.)
#[test]
fn a_resume_carries_the_predecessor_row_and_mints_the_fresh_one() {
    if skip() {
        return;
    }
    let rig = Rig::new("resume-rows", &["claude"], None);
    let (code, stdout, stderr) = rig.launch(&["--local", "lnrows"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        !rig.launch_argv().is_empty(),
        "the pasted command started the agent"
    );
    stop(&rig, "lnrows");
    let prior = "0199c0de-1234-4890-abcd-ef0123456789";
    for (key, value) in [
        ("harness_session_prior.main", prior),
        ("harness_session.main", "pending"),
    ] {
        ae::meta::rewrite(&rig.dir("lnrows"), key, Some(value)).expect("a fixture row");
    }

    let (code, stdout, stderr) = rig.launch(&["--local", "lnrows"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    // Wait for the resumed pane's exec, then the meta is settled.
    let minted = last_session_id(&rig);
    let resumed = rig.meta("lnrows");
    assert!(
        resumed.contains(&format!("harness_session_prior.main={prior}\n")),
        "the predecessor row survives the rebuilt meta: {resumed}"
    );
    assert!(
        resumed.contains(&format!("harness_session.main={minted}\n")),
        "the argv id is the recorded id: {resumed}"
    );
    // And the pane takes the fresh-start fallback: there is no id to resume
    // by, and it names the new conversation rather than joining another's.
    let plan = rig.plan("lnrows", "main");
    assert!(
        plan.contains(r#""--session-id""#)
            && !plan.contains("--resume")
            && !plan.contains("--continue"),
        "the fresh-start fallback: {plan}"
    );
}

#[test]
fn a_legacy_resume_promotes_the_main_marker_to_created() {
    if skip() {
        return;
    }
    let rig = Rig::new("legacy-created", &["claude"], None);
    let (code, stdout, stderr) = rig.launch(&["--local", "lnlegacycreated"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.launch_argv().is_empty(), "the agent started");
    let marker_created = std::fs::metadata(rig.dir("lnlegacycreated").join("launch.main.started"))
        .expect("the original marker remains")
        .mtime();
    assert!(
        rig.tmux(&["kill-session", "-t", "lnlegacycreated"]).0,
        "the kill lands"
    );
    ae::meta::rewrite(&rig.dir("lnlegacycreated"), "created", None)
        .expect("fixture makes this a legacy meta");

    let (code, stdout, stderr) = rig.launch(&["--local", "lnlegacycreated"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let promoted = rig
        .meta("lnlegacycreated")
        .lines()
        .find_map(|line| line.strip_prefix("created="))
        .and_then(|epoch| epoch.parse::<i64>().ok());
    assert_eq!(promoted, Some(marker_created), "legacy marker is promoted");
}

#[test]
fn seat_profile_flags_refuse_unknown_words_before_session_state_is_written() {
    if skip() {
        return;
    }
    let rig = Rig::new("seat-unknown", &["claude", "codex"], None);

    let (code, stdout, stderr) = rig.launch(&["--local", "lnbadagent", "--seat", "ghost=claude"]);
    assert_eq!(code, Some(2), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("unknown launch agent 'ghost'") && stderr.contains("Known agents: lead"),
        "{stderr}"
    );
    assert!(
        !rig.dir("lnbadagent").exists(),
        "unknown agent wrote session state"
    );
    assert!(!rig.home.exists(), "unknown agent wrote under AE_HOME");

    let (code, stdout, stderr) = rig.launch(&["--local", "lnbadprofile", "--lead", "missing"]);
    assert_eq!(code, Some(2), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("unknown profile 'missing'")
            && stderr.contains("Known profiles: claude, codex"),
        "{stderr}"
    );
    assert!(
        !rig.dir("lnbadprofile").exists(),
        "unknown profile wrote session state"
    );
    assert!(!rig.home.exists(), "unknown profile wrote under AE_HOME");
}

#[test]
fn a_fresh_home_validates_seat_profiles_against_the_config_before_it_writes_state() {
    if skip() {
        return;
    }
    let rig = Rig::new("seat-fresh-default", &["claude", "codex"], None);
    let kept = || std::fs::read_to_string(&rig.config).unwrap_or_default();
    std::fs::write(&rig.config, ae::entry::DEFAULT_CONFIG).expect("the sample config");

    let (code, stdout, stderr) = rig.launch(&["--local", "lnfreshbad", "--lead", "missing"]);
    assert_eq!(code, Some(2), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("unknown profile 'missing'")
            && stderr.contains("Known profiles:")
            && stderr.contains("fable52h"),
        "the sample config decides the refusal: {stderr}"
    );
    assert!(!rig.home.exists(), "an invalid override writes no state");
    assert_eq!(
        kept(),
        ae::entry::DEFAULT_CONFIG,
        "an invalid override changes no config"
    );

    let mut command = rig.launch_command_with_server(
        "socket",
        &rig.sock.display().to_string(),
        &["--local", "lnfreshgood", "--lead", "fable52h"],
    );
    command.env(
        "PATH",
        format!(
            "{}:{}",
            rig.bin.display(),
            std::env::var("PATH").unwrap_or_default()
        ),
    );
    let output = command
        .output()
        .unwrap_or_else(|why| panic!("the fresh launch should run: {why}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    assert_eq!(
        kept(),
        ae::entry::DEFAULT_CONFIG,
        "a launch changes no config"
    );
    assert!(
        rig.meta("lnfreshgood").contains("profile.main=fable52h\n"),
        "the validated override reaches meta"
    );
}

#[test]
fn a_seat_profile_override_is_persisted_and_restored() {
    if skip() {
        return;
    }
    let rig = Rig::new("seat-roundtrip", &["claude"], None);
    let binary = rig.scratch.join("bin/claude");
    add_profile(
        &rig,
        "altclaude",
        &format!("{} --served alt", binary.display()),
    );

    let (code, stdout, stderr) = rig.launch(&["--local", "lnseatround", "--lead", "altclaude"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.launch_argv().is_empty(), "the first agent started");
    let fresh = rig.meta("lnseatround");
    assert!(fresh.contains("profile.main=altclaude\n"), "{fresh}");
    assert!(fresh.contains("agent_bin.main=claude\n"), "{fresh}");
    assert!(
        rig.plan("lnseatround", "main")
            .contains(r#""--served","alt""#)
    );

    assert!(
        rig.tmux(&["kill-session", "-t", "=lnseatround"]).0,
        "the session stops"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnseatround"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let resumed = rig.meta("lnseatround");
    assert!(resumed.contains("profile.main=altclaude\n"), "{resumed}");
    assert!(
        rig.plan("lnseatround", "main")
            .contains(r#""--served","alt""#),
        "the stored profile chooses the resumed command"
    );
}

/// A rig whose config selects accounts through `[clients]`: `claude` is the
/// default login, `cc-work` the same binary on another config home.
fn client_rig(tag: &str) -> Rig {
    let rig = Rig::new(tag, &["claude", "codex"], None);
    assert!(
        std::fs::create_dir_all(rig.scratch.join(".claude-work")).is_ok(),
        "an override store"
    );
    let bin = rig.bin.display().to_string();
    let config = format!(
        "[clients]\nclaude = {bin}/claude\ncc-work = {bin}/claude config_home=$HOME/.claude-work\ncodex = {bin}/codex\n\n\
         [profiles]\nfablex = \"claude --model fable\"\nsolx = \"codex -m sol\"\n\n\
         [roster]\nlead = fablex\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n"
    );
    assert!(
        std::fs::write(&rig.config, config).is_ok(),
        "a client config"
    );
    rig
}

fn stop(rig: &Rig, session: &str) {
    assert!(
        rig.tmux(&["kill-session", "-t", &format!("={session}")]).0,
        "the session stops"
    );
}

/// The LAST `--session-id` value the fake agent was execed with.
/// Each exec appends one `CLAUDE_CONFIG_DIR=` line (the argv blob itself may
/// hold newlines from the context turn), so two execs are awaited by counting
/// those markers — and `_run` records its mint BEFORE the exec, so once the
/// argv lands the meta is settled.
fn last_session_id(rig: &Rig) -> String {
    for _ in 0..800 {
        let seen = std::fs::read_to_string(&rig.launched).unwrap_or_default();
        if seen.matches("CLAUDE_CONFIG_DIR=").count() >= 2 {
            return seen
                .rfind("--session-id ")
                .and_then(|at| {
                    seen[at + "--session-id ".len()..]
                        .split_whitespace()
                        .next()
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| panic!("a --session-id in the resumed argv: {seen}"));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("the resumed pane never execed the agent")
}

/// A rig whose default and override clients run DIFFERENT binaries of one
/// harness: honoring the override then shows in `_run --print`'s argv, where a
/// default composition with retention would show the other path. Each fake
/// also signs its launch record, so the record tells which binary ran.
fn split_binary_rig(tag: &str) -> Rig {
    let rig = Rig::new(tag, &["claude", "codex"], None);
    assert!(
        std::fs::create_dir_all(rig.scratch.join(".claude-work")).is_ok(),
        "an override store"
    );
    let fake = std::fs::read_to_string(rig.bin.join("claude")).unwrap_or_default();
    assert!(fake.contains("close($log);"), "the served claude");
    for side in ["a", "b"] {
        let dir = rig.bin.join(side);
        assert!(std::fs::create_dir_all(&dir).is_ok(), "a {side} dir");
        let signed = fake.replacen(
            "close($log);",
            &format!("print $log \"side={side}\\n\";\nclose($log);"),
            1,
        );
        let bin = dir.join("claude");
        assert!(std::fs::write(&bin, signed).is_ok(), "a {side} claude");
        assert!(
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).is_ok(),
            "an executable {side} claude"
        );
        crate::warm::script(&bin);
    }
    let bin = rig.bin.display().to_string();
    let config = format!(
        "[clients]\nclaude = {bin}/a/claude\ncc-work = {bin}/b/claude config_home=$HOME/.claude-work\ncodex = {bin}/codex\n\n\
         [profiles]\nfablex = \"claude --model fable\"\nsolx = \"codex -m sol\"\n\n\
         [roster]\nlead = fablex\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n"
    );
    assert!(
        std::fs::write(&rig.config, config).is_ok(),
        "a split config"
    );
    rig
}

/// S1: `--lead fablex@cc-work` launches the seat against the override store.
/// `profile.<slot>` keeps the bare label, `client.<slot>` carries the
/// client, and the pane's environment proves the account moved.
#[test]
fn client_override_launches_the_seat_against_the_override_store() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnclient", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let meta = rig.meta("lnclient");
    assert!(meta.contains("profile.main=fablex\n"), "{meta}");
    assert!(meta.contains("client.main=cc-work\n"), "{meta}");
    assert!(meta.contains("agent_bin.main=claude\n"), "{meta}");
    assert!(!meta.contains('@'), "no @ spelling reaches meta: {meta}");
    // The pane environment carries the CANONICAL store (`_run` canonicalizes
    // before it records or exports), so the expectation canonicalizes too —
    // `/tmp` is a symlink on macOS and the lexical scratch would mismatch.
    let store = std::fs::canonicalize(rig.scratch.join(".claude-work")).expect("a store");
    assert!(
        rig.launch_argv()
            .contains(&format!("CLAUDE_CONFIG_DIR={}", store.display())),
        "the pane ran on the override store"
    );
    assert!(
        rig.plan("lnclient", "main").contains(".claude-work"),
        "the retained store survives a fresh _run resolution"
    );
}

/// R1 + unknown-client + malformed `@`: every refusal lands before any
/// session state exists, and each names what was wrong.
#[test]
fn client_override_refusals_name_both_sides_before_state_is_written() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-refuse");
    for (index, (value, expected)) in [
        ("fablex@codex", "never the harness adapter"),
        ("fablex@ghost", "unknown client 'ghost'"),
        ("fablex@", "not <profile> or <profile>@<client>"),
        ("fablex@cc@work", "not <profile> or <profile>@<client>"),
        ("@cc-work", "not <profile> or <profile>@<client>"),
    ]
    .into_iter()
    .enumerate()
    {
        let session = format!("lnclientbad{index}");
        let (code, stdout, stderr) = rig.launch(&["--local", &session, "--lead", value]);
        assert_eq!(code, Some(2), "{value}: stdout: {stdout}\nstderr: {stderr}");
        assert!(stderr.contains(expected), "{value}: {stderr}");
        assert!(!rig.dir(&session).exists(), "{value} wrote session state");
    }
    let (_, _, stderr) = rig.launch(&["--local", "lnclientbad9", "--lead", "fablex@codex"]);
    assert!(
        stderr.contains("fablex@codex")
            && stderr.contains("claude")
            && stderr.contains("codex")
            && stderr.contains("duplicate profile"),
        "cross-adapter names both sides and the way out: {stderr}"
    );
    let (_, _, stderr) = rig.launch(&["--local", "lnclientbad8", "--lead", "fablex@ghost"]);
    assert!(
        stderr.contains("Known clients: claude, cc-work, codex"),
        "unknown client lists known clients: {stderr}"
    );
}

/// R1 with no escape hatch: two unrecognized binaries refuse even when they
/// are the SAME binary — `from_binary_name` would call them equal.
#[test]
fn two_unknown_clients_refuse_the_override() {
    if skip() {
        return;
    }
    let rig = Rig::new("seat-unknown2", &["zzz1", "zzz2"], None);
    let bin = rig.bin.display().to_string();
    let config = format!(
        "[clients]\nu1 = {bin}/zzz1\nu2 = {bin}/zzz2\n\n\
         [profiles]\nw1 = \"zzz1 --x\"\n\n\
         [roster]\nlead = w1\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n"
    );
    assert!(
        std::fs::write(&rig.config, config).is_ok(),
        "unknown clients"
    );
    for (index, value) in ["w1@u2", "w1@u1"].into_iter().enumerate() {
        let session = format!("lnunknown{index}");
        let (code, stdout, stderr) = rig.launch(&["--local", &session, "--lead", value]);
        assert_eq!(code, Some(2), "{value}: stdout: {stdout}\nstderr: {stderr}");
        assert!(
            stderr.contains("unrecognized binary"),
            "{value} names the unknown side: {stderr}"
        );
        assert!(!rig.dir(&session).exists(), "{value} wrote session state");
    }
}

/// Ruling 10: a launch without an override leaves the row ABSENT — recording
/// the resolved label would manufacture evidence nobody requested.
#[test]
fn no_override_launch_leaves_the_client_row_absent() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-absent");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnbare", "--lead", "fablex"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let meta = rig.meta("lnbare");
    assert!(!meta.contains("client."), "{meta}");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnplain"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        !rig.meta("lnplain").contains("client."),
        "{}",
        rig.meta("lnplain")
    );
}

/// R2 compat: a meta with no `client.<slot>` resumes exactly as today — the
/// absence adds no behaviour, so no `meta_version` chain step exists.
#[test]
fn legacy_meta_without_client_row_resumes_unchanged() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-legacy");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnlegacy"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.meta("lnlegacy").contains("client."), "no row recorded");
    stop(&rig, "lnlegacy");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnlegacy"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let resumed = rig.meta("lnlegacy");
    assert!(!resumed.contains("client."), "{resumed}");
    assert!(
        resumed.contains("config_home.main=implicit:"),
        "the conversation store is still pinned: {resumed}"
    );
}

/// R4b, first half: the exact recorded label resumes, and the row is carried
/// forward byte-identical.
#[test]
fn resume_with_same_label_proceeds_and_carries_the_row() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-same");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnsame", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lnsame");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnsame", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let resumed = rig.meta("lnsame");
    assert!(resumed.contains("client.main=cc-work\n"), "{resumed}");
    assert!(
        rig.plan("lnsame", "main").contains(".claude-work"),
        "the override store is retained"
    );
}

/// R4b, second half: any different label refuses, whatever its facts — and
/// the refusal lands before the meta rewrite, so the recorded row survives it.
#[test]
fn resume_with_different_label_refuses_naming_both() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-diff");
    let mut config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    let _ = writeln!(
        config,
        "\n[clients]\ncc-other = {}/claude config_home=$HOME/.claude-other",
        rig.bin.display()
    );
    assert!(std::fs::write(&rig.config, config).is_ok(), "a twin client");
    assert!(
        std::fs::create_dir_all(rig.scratch.join(".claude-other")).is_ok(),
        "a twin store"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lndiff", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lndiff");
    let before = rig.meta("lndiff");
    let (code, _, stderr) = rig.launch(&["--local", "lndiff", "--lead", "fablex@cc-other"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains("'cc-work'")
            && stderr.contains("'cc-other'")
            && stderr.contains("write-once")
            && stderr.contains("fablex@cc-work"),
        "{stderr}"
    );
    assert_eq!(rig.meta("lndiff"), before, "the refusal rewrote nothing");
}

/// A bare profile cannot drop a recorded client by saying nothing — but the
/// refusal's own remedy (name the label) proceeds.
#[test]
fn resume_with_bare_profile_on_recorded_label_refuses_then_explicit_repair_proceeds() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-bare");
    add_profile(&rig, "fabley", "claude --model fable-alt");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnbarepair", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lnbarepair");
    let (code, _, stderr) = rig.launch(&["--local", "lnbarepair", "--lead", "fabley"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains("'cc-work'") && stderr.contains("fabley@cc-work"),
        "the refusal suggests the explicit repair: {stderr}"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnbarepair", "--lead", "fabley@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let resumed = rig.meta("lnbarepair");
    assert!(resumed.contains("profile.main=fabley\n"), "{resumed}");
    assert!(resumed.contains("client.main=cc-work\n"), "{resumed}");
}

/// R4d: removing the recorded label strands the session, and restoring the
/// label — not only `ae end` — recovers it. Both the bare resume and the
/// `@`-spelled resume refuse on the RECORDED damage first.
#[test]
fn resume_after_label_removal_refuses_and_restore_recovers() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-restore");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnrestore", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lnrestore");
    let full = std::fs::read_to_string(&rig.config).unwrap_or_default();
    let stripped = full
        .lines()
        .filter(|line| !line.starts_with("cc-work = "))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    assert!(
        std::fs::write(&rig.config, &stripped).is_ok(),
        "label removed"
    );
    for tail in [
        &["--local", "lnrestore"][..],
        &["--local", "lnrestore", "--lead", "fablex@cc-work"][..],
    ] {
        let (code, _, stderr) = rig.launch(tail);
        assert_eq!(code, Some(1), "{tail:?}: {stderr}");
        assert!(
            stderr.contains("'cc-work'")
                && stderr.contains("restore the 'cc-work' client")
                && stderr.contains("ae end lnrestore"),
            "{tail:?}: {stderr}"
        );
    }
    assert!(std::fs::write(&rig.config, &full).is_ok(), "label restored");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnrestore"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("lnrestore").contains("client.main=cc-work\n"),
        "the row reads Label again with its identity unchanged"
    );
    assert!(
        rig.plan("lnrestore", "main").contains(".claude-work"),
        "the resumed plan runs on the restored override store"
    );
}

/// R4 re-taken: the same label whose DEFINITION moved under it refuses,
/// naming the recorded store and the current resolution.
#[test]
fn resume_after_definition_move_refuses_naming_both_stores() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-moved");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnmoved", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lnmoved");
    assert!(
        std::fs::create_dir_all(rig.scratch.join(".claude-moved")).is_ok(),
        "a moved store"
    );
    let config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    let moved = config.replace("$HOME/.claude-work", "$HOME/.claude-moved");
    assert!(
        std::fs::write(&rig.config, moved).is_ok(),
        "definition moved"
    );
    // Both resume shapes re-take the check: the flagless resume honors the
    // recorded label through the same resolve + re-take as the spelled one.
    for tail in [
        &["--local", "lnmoved"][..],
        &["--local", "lnmoved", "--lead", "fablex@cc-work"][..],
    ] {
        let (code, _, stderr) = rig.launch(tail);
        assert_eq!(code, Some(2), "{tail:?}: {stderr}");
        assert!(
            stderr.contains(".claude-work")
                && stderr.contains(".claude-moved")
                && stderr.contains("cannot move a retained conversation"),
            "{tail:?}: {stderr}"
        );
    }
}

/// R2b end to end: an empty, duplicated or malformed row refuses with the
/// fix-the-row remedy — and the refusal precedes the rewrite, so the damage
/// is still there to fix.
#[test]
fn resume_with_invalid_client_shape_refuses_before_any_rewrite() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-invalid");
    let (code, stdout, stderr) = rig.launch(&["--local", "lninvalid", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lninvalid");
    let path = rig.dir("lninvalid").join("meta");
    let good = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(good.contains("client.main=cc-work\n"), "{good}");
    for bad in [
        good.replace("client.main=cc-work\n", "client.main=\n"),
        good.replace("client.main=cc-work\n", "client.main=   \n"),
        good.replace("client.main=cc-work\n", "client.main=cc alt\n"),
        good.replace("client.main=cc-work\n", "client.main=cc-work \n"),
        good.replace(
            "client.main=cc-work\n",
            "client.main=cc-work\nclient.main=cc-other\n",
        ),
    ] {
        assert!(std::fs::write(&path, &bad).is_ok(), "damage planted");
        let (code, _, stderr) = rig.launch(&["--local", "lninvalid"]);
        assert_eq!(code, Some(1), "{stderr}");
        assert!(
            stderr.contains("client.main") && stderr.contains("fix the meta row"),
            "{stderr}"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap_or_default(),
            bad,
            "the refusal rewrote nothing"
        );
    }
}

/// First override on a seat that never recorded one: a MATCHING store
/// proceeds and the row is recorded from then on.
#[test]
fn matching_override_on_missing_row_is_recorded() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-first");
    let mut config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    let _ = writeln!(
        config,
        "\n[clients]\ncc-alias = {}/claude",
        rig.bin.display()
    );
    assert!(
        std::fs::write(&rig.config, config).is_ok(),
        "an alias client"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnfirst"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.meta("lnfirst").contains("client."), "no row yet");
    stop(&rig, "lnfirst");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnfirst", "--lead", "fablex@cc-alias"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("lnfirst").contains("client.main=cc-alias\n"),
        "the honored override is recorded: {}",
        rig.meta("lnfirst")
    );
}

/// F1: a flagless resume honors the recorded label — the pane is composed
/// from the override, not the default. The rig's two clients run different
/// binaries of one harness, so `_run --print`'s argv tells honor (`/b/claude`)
/// from default-plus-retention (`/a/claude`); the signed launch record tells
/// which binary the resumed pane actually ran.
#[test]
fn flagless_resume_honors_the_recorded_client() {
    if skip() {
        return;
    }
    let rig = split_binary_rig("seat-client-honor");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnhonor", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.launch_argv().contains("side=b"),
        "the first pane ran the override binary"
    );
    stop(&rig, "lnhonor");
    assert!(
        std::fs::write(&rig.launched, "").is_ok(),
        "a clean launch record for the resume"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnhonor"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let meta = rig.meta("lnhonor");
    assert!(meta.contains("client.main=cc-work\n"), "{meta}");
    assert!(!meta.contains('@'), "no @ spelling reaches meta: {meta}");
    let plan = rig.plan("lnhonor", "main");
    assert!(
        plan.contains("/b/claude"),
        "the resumed plan honors the override: {plan}"
    );
    assert!(
        !plan.contains("/a/claude"),
        "no default binary leaks into the plan: {plan}"
    );
    let resumed = rig.launch_argv();
    assert!(
        resumed.contains("side=b") && !resumed.contains("side=a"),
        "the resumed pane ran the override binary: {resumed}"
    );
}

/// F5: `workspace.md`'s agent table names the effective seat — `profile@client`
/// for an override seat, so the quota guidance's "every profile on its client
/// scope" stays applicable to it.
#[test]
fn workspace_manifest_names_the_effective_seat() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-manifest");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnmanifest", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let doc =
        std::fs::read_to_string(rig.dir("lnmanifest").join("workspace.md")).unwrap_or_default();
    assert!(
        doc.contains("| lead | fablex@cc-work |"),
        "the agent row names the effective seat: {doc}"
    );
}

/// The roster lists SEATS, never monitor panes. A pane enters the table
/// only when its `@ae_agent` stamp is a valid agent name — the ONE grammar
/// `config::is_agent_name`, which forbids the leading `_` the `_watchdog` and
/// `_events` monitor panes carry — while every real seat row is untouched.
#[test]
fn workspace_manifest_lists_no_monitor_panes() {
    if skip() {
        return;
    }
    let rig = Rig::idle("manifest-monitors");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnmonitors"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let live = rig.panes("lnmonitors");
    let main_pane = live.iter().find(|(_, slot, _)| slot == "main").map_or_else(
        || panic!("the lead pane: {live:?}"),
        |(pane, _, _)| pane.clone(),
    );
    assert!(
        live.iter().any(|(_, _, agent)| agent == "_events"),
        "the launch created its events monitor pane: {live:?}"
    );
    // A `_watchdog`-stamped pane beside it: the second monitor shape the fleet
    // carries, stamped exactly as the product stamps its own.
    let (split, watchdog) = rig.tmux(&[
        "split-window",
        "-d",
        "-t",
        "lnmonitors",
        "-P",
        "-F",
        "#{pane_id}",
    ]);
    assert!(split, "a pane to stamp: {watchdog}");
    assert!(
        rig.tmux(&[
            "set-option",
            "-p",
            "-t",
            watchdog.trim(),
            "@ae_agent",
            "_watchdog",
        ])
        .0,
        "the watchdog stamp"
    );
    // Re-render from the live panes the way spawn and doctor do.
    let dir = rig.dir("lnmonitors");
    let dir_arg = dir.display().to_string();
    let project_arg = rig.project.display().to_string();
    let out = ae()
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .arg(ae::cli::MANIFEST_RENDER)
        .args([dir_arg.as_str(), "lnmonitors", project_arg.as_str()])
        .args(["/nowhere", "local", main_pane.as_str(), "--out", "-"])
        .output()
        .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc = String::from_utf8_lossy(&out.stdout);
    assert!(doc.contains("| lead |"), "the seat row stands: {doc}");
    for shadow in ["_watchdog", "_events"] {
        assert!(!doc.contains(shadow), "a monitor pane is no seat: {doc}");
    }
}

/// F2: a recorded label naming ANOTHER harness refuses on the read path — the
/// recorded label gets the same adapter gate as a spelled one. The fixture
/// records an IMPLICIT override store EQUAL to the default's, so the store
/// re-take would pass a swapped-in default composition: ONLY the read-path
/// adapter gate stands between this label and a silent wrong-harness seat.
/// (With a distinct recorded store the re-take backstops the gate, and the
/// test would kill a dropped gate for the wrong reason.)
#[test]
fn recorded_cross_harness_label_refuses_on_a_flagless_resume() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-xharness");
    let mut config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    let _ = writeln!(
        config,
        "\n[clients]\ncc-plain = {}/claude",
        rig.bin.display()
    );
    assert!(
        std::fs::write(&rig.config, config).is_ok(),
        "a plain client"
    );
    assert!(
        std::fs::create_dir_all(rig.scratch.join(".claude")).is_ok(),
        "a default store"
    );
    let (code, stdout, stderr) =
        rig.launch(&["--local", "lnxharness", "--lead", "fablex@cc-plain"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lnxharness");
    let path = rig.dir("lnxharness").join("meta");
    let good = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(good.contains("client.main=cc-plain\n"), "{good}");
    let bad = good.replace("client.main=cc-plain\n", "client.main=codex\n");
    assert!(std::fs::write(&path, &bad).is_ok(), "damage planted");
    let (code, _, stderr) = rig.launch(&["--local", "lnxharness"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains("never the harness adapter") && stderr.contains("fablex@codex"),
        "the read path gates the recorded label: {stderr}"
    );
}

/// F6 over F3: an override the current resolution cannot prove REFUSES on a
/// first start — proceeding would ignore an explicit flag while recording
/// nothing recoverable, and nothing is stranded. The same blindness on a
/// RESUME proceeds on the retained store and republishes an already-proven
/// identical row unchanged: that is not a new fact. The blindness is a
/// RELATIVE account path in the profile prefix: unresolvable anywhere, with
/// no environment dependence.
#[test]
fn unknown_resolution_refuses_a_first_start_but_spares_a_resume() {
    if skip() {
        return;
    }
    let rig = split_binary_rig("seat-client-unproven");
    let bin = rig.bin.display().to_string();
    // `cvar` is implicit and `varp` hides the account variable behind a
    // relative path: the controlled preflight lookup resolves `Unknown`.
    let config = format!(
        "[clients]\nclaude = {bin}/a/claude\ncc-work = {bin}/b/claude config_home=$HOME/.claude-work\ncvar = {bin}/b/claude\n\n\
         [profiles]\nfablex = \"claude --model fable\"\nvarp = \"CLAUDE_CONFIG_DIR=rel/store claude --model fable\"\n\n\
         [roster]\nlead = fablex\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n"
    );
    assert!(std::fs::write(&rig.config, config).is_ok(), "a var config");
    let (code, _, stderr) = rig.launch(&["--local", "lnfresh", "--lead", "varp@cvar"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains("varp@cvar")
            && stderr.contains("unknown conversation store")
            && stderr.contains("not an absolute path"),
        "the refusal names the override and why: {stderr}"
    );
    assert!(
        rig.meta("lnfresh").is_empty(),
        "the refused first start publishes nothing"
    );

    let (code, stdout, stderr) = rig.launch(&["--local", "lncarried", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lncarried");
    // The label goes implicit and the profile hides behind the relative
    // path: the carried row's re-take now resolves `Unknown`.
    let flipped = format!(
        "[clients]\nclaude = {bin}/a/claude\ncc-work = {bin}/b/claude\ncvar = {bin}/b/claude\n\n\
         [profiles]\nfablex = \"CLAUDE_CONFIG_DIR=rel/store claude --model fable\"\nvarp = \"CLAUDE_CONFIG_DIR=rel/store claude --model fable\"\n\n\
         [roster]\nlead = fablex\n\n[workspace]\nmain = lead\nlayout = vertical\nwatchdog = false\n"
    );
    assert!(std::fs::write(&rig.config, flipped).is_ok(), "the flip");
    assert!(
        std::fs::write(&rig.launched, "").is_ok(),
        "a clean launch record for the resume"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lncarried"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.meta("lncarried").contains("client.main=cc-work\n"),
        "the proven row survives an unproven re-take: {}",
        rig.meta("lncarried")
    );
    let plan = rig.plan("lncarried", "main");
    assert!(
        plan.contains("/b/claude"),
        "the resumed plan still honors the carried label: {plan}"
    );
    let resumed = rig.launch_argv();
    assert!(
        resumed.contains("side=b") && !resumed.contains("side=a"),
        "the resumed pane ran the carried override: {resumed}"
    );
}

/// The store refusal keys on the recorded store, not on the start marker: a
/// seat that never started (the pending/fallback shape) with a conflicting
/// recorded store still refuses.
#[test]
fn conflict_refuses_for_a_seat_that_never_started() {
    if skip() {
        return;
    }
    let rig = client_rig("seat-client-pending");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnpending", "--lead", "fablex@cc-work"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lnpending");
    let marker = rig.dir("lnpending").join("launch.main.started");
    assert!(marker.exists(), "the seat started once");
    assert!(std::fs::remove_file(&marker).is_ok(), "unstarted again");
    assert!(
        std::fs::create_dir_all(rig.scratch.join(".claude-moved")).is_ok(),
        "a moved store"
    );
    let config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    let moved = config.replace("$HOME/.claude-work", "$HOME/.claude-moved");
    assert!(
        std::fs::write(&rig.config, moved).is_ok(),
        "definition moved"
    );
    let (code, _, stderr) = rig.launch(&["--local", "lnpending"]);
    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.contains(".claude-work")
            && stderr.contains(".claude-moved")
            && stderr.contains("cannot move a retained conversation"),
        "the pending seat refuses on its recorded store: {stderr}"
    );
}

#[test]
fn solo_overrides_configured_workers_and_the_frozen_roster_stays_solo() {
    if skip() {
        return;
    }
    let rig = Rig::new("solo-override", &[], None);
    assert!(
        std::fs::write(&rig.config, SOLO_OVERRIDE_CONFIG).is_ok(),
        "a configured lead pair"
    );
    rig.without_chat();

    let (code, stdout, stderr) =
        rig.launch(&["--local", "lnsolooverride", "--solo", "--lead", "solx"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let fresh = rig.meta("lnsolooverride");
    assert!(fresh.contains("seat.main=lead\n"), "{fresh}");
    assert!(fresh.contains("profile.main=solx\n"), "{fresh}");
    assert!(!fresh.contains("seat.worker."), "{fresh}");
    assert_eq!(
        rig.windows("lnsolooverride"),
        vec![("0".to_owned(), "lead".to_owned(), 1)]
    );

    let dir = rig.dir("lnsolooverride");
    let context = ae::render::context_document(
        &dir,
        "lnsolooverride",
        &rig.project.display().to_string(),
        "main",
        std::slice::from_ref(&rig.config),
    );
    assert!(context.contains("LEAD ROLE"), "{context}");
    assert!(!context.contains("LEADERSHIP PEER"), "{context}");
    assert!(!context.contains("one of two EQUAL leads"), "{context}");
    let manifest = std::fs::read_to_string(dir.join("workspace.md")).unwrap_or_default();
    assert!(
        manifest.contains("| lead | solx | tail | lead |"),
        "{manifest}"
    );
    assert!(!manifest.contains("| colead |"), "{manifest}");
    assert!(!manifest.contains("| builder |"), "{manifest}");

    assert!(
        rig.tmux(&["kill-session", "-t", "=lnsolooverride"]).0,
        "the solo session stops"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnsolooverride"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let resumed = rig.meta("lnsolooverride");
    assert!(resumed.contains("seat.main=lead\n"), "{resumed}");
    assert!(resumed.contains("profile.main=solx\n"), "{resumed}");
    assert!(!resumed.contains("seat.worker."), "{resumed}");
    assert_eq!(
        rig.windows("lnsolooverride"),
        vec![("0".to_owned(), "lead".to_owned(), 1)]
    );
    rig.wait_for_pane_command("lnsolooverride", "main", "tail");
}

/// A lead pair whose configured profiles are `claude` (lead) and `codex`
/// (colead): a workerful session, whose roster a resume does NOT freeze to the
/// recorded profiles the way a solo one does.
fn pair_rig(tag: &str) -> Rig {
    let rig = Rig::new(tag, &["claude", "codex"], None);
    let config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    let profiles = config.split("\n[roster]").next().unwrap_or_default();
    assert!(
        std::fs::write(
            &rig.config,
            format!(
                "{profiles}\n[roster]\nlead = claude\ncolead = codex\n\n\
                 [workspace]\nmain = lead\nworkers = colead\nlayout = lead-pair\nwatchdog = false\n"
            ),
        )
        .is_ok(),
        "a lead pair"
    );
    rig
}

/// A flagless resume restores the roster it saved, and a seat's binary row is
/// part of that identity: it names the tool the RESTORED profile launches, never
/// the tool the config binds to the slot. Metas whose seats carry binary rows
/// naming the wrong tool — what a resume before the restore re-resolved the
/// seats wrote — heal on the next resume without touching what the seats
/// legitimately hold. The colead (recorded claude, exactly resumable, valid manual model)
/// keeps its conversation, store, launch id, empty predecessor list and model
/// pair; the lead (recorded codex) has a claude-vocabulary observation, which
/// is foreign to it and is retired.
#[test]
fn a_resume_heals_a_stale_binary_row_and_keeps_what_the_seat_holds() {
    if skip() {
        return;
    }
    let rig = pair_rig("selfheal");
    let fake = rig.bin.join("claude");
    add_profile(
        &rig,
        "claudefix",
        &format!("{} --model fable", fake.display()),
    );
    // Each fake signals a per-pane tmux channel once it has exec'd, so the
    // resumed seats are AWAITED rather than polled for their effects.
    let signal = format!(
        "close($log);\nsystem('tmux', '-S', '{}', 'wait-for', '-S', \"ae-up-$ENV{{TMUX_PANE}}\");",
        rig.sock.display()
    );
    for tool in ["claude", "codex"] {
        let path = rig.bin.join(tool);
        let body = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(std::fs::write(&path, body.replacen("close($log);", &signal, 1)).is_ok());
    }
    let (code, stdout, stderr) = rig.launch(&[
        "--local",
        "lnheal",
        "--lead",
        "codex",
        "--colead",
        "claudefix",
    ]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lnheal");
    let work = std::fs::canonicalize(&rig.project).unwrap_or_default();
    let home = rig.scratch.join("tool-home");
    let id = "e795c9e9-1234-4890-abcd-ef0123456789";
    plant_transcript(&home, &work, id);
    let store = home.display().to_string();
    for (key, value) in [
        ("agent_bin.main", Some("claude")),
        ("agent_bin.worker.0", Some("codex")),
        ("config_home.worker.0", Some(store.as_str())),
        ("config_home_base.worker.0", None),
        ("harness_session.worker.0", Some(id)),
        ("observed_model.worker.0", Some("Opus 5")),
        ("observed_model_pin.worker.0", Some("fable")),
        ("observed_model.main", Some("Opus 5")),
    ] {
        assert!(ae::meta::rewrite(&rig.dir("lnheal"), key, value).is_ok());
    }
    let launch_ids: Vec<String> = rig
        .meta("lnheal")
        .lines()
        .filter(|line| line.starts_with("launch_id."))
        .map(|line| format!("{line}\n"))
        .collect();
    assert_eq!(launch_ids.len(), 2, "both seats record a launch id");

    let (code, stdout, stderr) = rig.launch(&["--local", "lnheal"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    for (pane, _, _) in rig
        .panes("lnheal")
        .iter()
        .filter(|(_, slot, _)| !slot.is_empty())
    {
        let channel = format!("ae-up-{pane}");
        let limit = std::time::Duration::from_secs(30);
        assert!(
            tmux_signalled(&rig.sock, &channel, limit),
            "{pane} never exec'd"
        );
    }
    let argv = rig.launch_argv();
    assert!(
        argv.contains(&format!("--resume {id}")),
        "the repaired colead resumed its conversation exactly: {argv}"
    );
    let healed = rig.meta("lnheal");
    for row in [
        "profile.main=codex\n",
        "profile.worker.0=claudefix\n",
        "agent_bin.main=codex\n",
        "agent_bin.worker.0=claude\n",
        &format!("harness_session.worker.0={id}\n"),
        "observed_model.worker.0=Opus 5\n",
        "observed_model_pin.worker.0=fable\n",
    ] {
        assert!(healed.contains(row), "the resume keeps {row:?}:\n{healed}");
    }
    for row in &launch_ids {
        assert!(healed.contains(row), "the resume keeps {row:?}:\n{healed}");
    }
    assert!(
        healed
            .lines()
            .any(|line| line.starts_with("config_home.worker.0=") && line.ends_with("/tool-home")),
        "the colead keeps its store: {healed}"
    );
    assert!(!healed.contains("harness_session_prior."), "{healed}");
    assert!(!healed.contains("observed_model.main="), "{healed}");
}

/// A recorded client label on ONE seat makes every seat's command a snapshot
/// (`command_snapshot`), so a seat whose recorded profile is not the one the
/// config binds must be restored BEFORE that snapshot is taken: the colead
/// here still runs the recorded profile's binary.
#[test]
fn a_recorded_client_label_on_one_seat_does_not_freeze_another_seats_configured_binary() {
    if skip() {
        return;
    }
    let rig = split_binary_rig("seat-client-peer");
    let pair = std::fs::read_to_string(&rig.config)
        .unwrap_or_default()
        .replace("lead = fablex\n", "lead = fablex\ncolead = fablex\n")
        .replace("main = lead\n", "main = lead\nworkers = colead\n");
    assert!(std::fs::write(&rig.config, pair).is_ok(), "a lead pair");
    let (code, stdout, stderr) = rig.launch(&[
        "--local",
        "lnpeer",
        "--lead",
        "fablex@cc-work",
        "--colead",
        "solx",
    ]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lnpeer");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnpeer"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let meta = rig.meta("lnpeer");
    assert!(meta.contains("agent_bin.worker.0=codex\n"), "{meta}");
    let plan = rig.plan("lnpeer", "worker.0");
    assert!(
        plan.contains("/codex") && !plan.contains("/a/claude"),
        "the colead's plan runs its recorded profile: {plan}"
    );
}

/// A resume whose recorded profile the config no longer defines refuses before
/// any write, migration included, and names both ways out; the explicit
/// override it names proceeds.
#[test]
fn a_resume_refuses_before_any_write_and_the_named_override_proceeds() {
    if skip() {
        return;
    }
    let rig = pair_rig("profile-gone");
    let (code, stdout, stderr) = rig.launch(&["--local", "lngone"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, "lngone");
    // What a reseat leaves: a recorded profile the config never defined, on a
    // meta the migration chain would still write (v3 steps to v4).
    for (key, value) in [("profile.worker.0", "retired"), ("meta_version", "3")] {
        assert!(ae::meta::rewrite(&rig.dir("lngone"), key, Some(value)).is_ok());
    }
    let before = rig.meta("lngone");
    let (code, _, stderr) = rig.launch(&["--local", "lngone"]);
    assert_eq!(code, Some(1), "{stderr}");
    for word in [
        "'retired'",
        "(worker.0)",
        "Restore the profile",
        "--seat colead=",
    ] {
        assert!(stderr.contains(word), "{word:?} in: {stderr}");
    }
    assert_eq!(
        rig.meta("lngone"),
        before,
        "the refusal wrote nothing, migration included"
    );
    assert!(!rig.sessions().contains(&"lngone".to_owned()));
    let (code, stdout, stderr) = rig.launch(&["--local", "lngone", "--colead", "codex"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(rig.meta("lngone").contains("profile.worker.0=codex\n"));

    // A roster that names a profile the config no longer defines refuses the
    // same way, with the launch's own text, on a meta that would still migrate.
    stop(&rig, "lngone");
    assert!(ae::meta::rewrite(&rig.dir("lngone"), "meta_version", Some("3")).is_ok());
    let config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    let removed: Vec<&str> = config
        .lines()
        .filter(|line| !line.starts_with("codex = "))
        .collect();
    assert!(std::fs::write(&rig.config, removed.join("\n") + "\n").is_ok());
    let before = rig.meta("lngone");
    let (code, _, stderr) = rig.launch(&["--local", "lngone"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("not launchable") && stderr.contains("'codex'"));
    assert_eq!(rig.meta("lngone"), before, "the refusal wrote nothing");
}

#[test]
fn solo_refuses_worker_overrides_and_a_workerful_resume() {
    if skip() {
        return;
    }
    let rig = Rig::new("solo-refusals", &[], None);
    assert!(
        std::fs::write(&rig.config, SOLO_OVERRIDE_CONFIG).is_ok(),
        "a configured lead pair"
    );
    for (name, flag, value) in [
        ("lnsolocolead", "--colead", "solx"),
        ("lnsoloseat", "--seat", "colead=solx"),
        ("lnsolobuilder", "--seat", "builder=solx"),
    ] {
        let (code, stdout, stderr) = rig.launch(&["--local", name, "--solo", flag, value]);
        assert_eq!(code, Some(2), "stdout: {stdout}\nstderr: {stderr}");
        assert_eq!(
            stderr,
            "Error: '--solo' starts the lead alone; drop --colead/--seat <worker>.\n"
        );
        assert!(!rig.dir(name).exists(), "a refused launch wrote state");
    }

    let (code, stdout, stderr) = rig.launch(&[
        "--local",
        "lnsolouse",
        "use",
        "colead",
        "--solo",
        "--seat",
        "colead=solx",
    ]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let selected_main = rig.meta("lnsolouse");
    assert!(
        selected_main.contains("seat.main=colead\n"),
        "{selected_main}"
    );
    assert!(
        selected_main.contains("profile.main=solx\n"),
        "{selected_main}"
    );
    assert!(!selected_main.contains("seat.worker."), "{selected_main}");

    let (code, stdout, stderr) = rig.launch(&["--local", "lnsoloresume"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.tmux(&["kill-session", "-t", "=lnsoloresume"]).0,
        "the lead pair stops"
    );
    let before = rig.meta("lnsoloresume");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnsoloresume", "--solo"]);
    assert!(
        matches!(code, Some(1 | 2)),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stderr.contains("Error:") && stderr.contains("builder"),
        "refusal names the non-peer worker: {stderr}"
    );
    assert_eq!(rig.meta("lnsoloresume"), before, "meta is untouched");
    assert!(
        !rig.sessions().contains(&"lnsoloresume".to_owned()),
        "nothing resumed"
    );
}

#[test]
fn doubtful_solo_meta_refuses_before_configured_workers_can_grow_the_roster() {
    if skip() {
        return;
    }
    let rig = Rig::new("solo-doubtful", &[], None);
    assert!(
        std::fs::write(&rig.config, SOLO_OVERRIDE_CONFIG).is_ok(),
        "a config whose workers must not repair doubtful meta"
    );

    for (name, damage, reason) in [
        ("lnsolomalformed", "malformed", "malformed meta line"),
        ("lnsolomissing", "missing-profile", "missing profile.main"),
    ] {
        let (code, stdout, stderr) = rig.launch(&["--local", name, "--solo"]);
        assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
        // The idle seat's launch returned before its pane recorded the seat.
        let dir = rig.dir(name);
        seat_recorded(
            |file| std::fs::read_to_string(dir.join(file)),
            Instant::now() + PANE_WAIT,
        );
        assert!(
            rig.tmux(&["kill-session", "-t", &format!("={name}")]).0,
            "the solo session stops"
        );

        let meta_path = rig.dir(name).join("meta");
        let original = std::fs::read_to_string(&meta_path).unwrap_or_default();
        let damaged = if damage == "malformed" {
            format!("{original}not-a-meta-row\n")
        } else {
            original.replace("profile.main=idle\n", "")
        };
        assert_ne!(damaged, original, "the fixture damage is real");
        assert!(
            std::fs::write(&meta_path, &damaged).is_ok(),
            "publish the doubtful meta"
        );

        let (code, stdout, stderr) = rig.launch(&["--local", name]);
        assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
        assert!(stderr.contains(reason), "{stderr}");
        assert!(stderr.contains("ae doctor"), "{stderr}");
        assert_eq!(
            std::fs::read_to_string(&meta_path).unwrap_or_default(),
            damaged,
            "a refusal preserves the doubtful bytes"
        );
        assert!(rig.windows(name).is_empty(), "no windows were recreated");
        assert!(rig.panes(name).is_empty(), "no panes were recreated");
    }
}

#[test]
fn a_hostile_config_home_row_refuses_a_stopped_resume_without_rewriting_meta() {
    if skip() {
        return;
    }
    for (tag, session, damage) in [
        ("bad-config-home", "lnbadconfighome", "relative"),
        ("dup-config-home", "lndupconfighome", "duplicate"),
        (
            "missing-config-home-base",
            "lnmissconfighome",
            "missing-base",
        ),
    ] {
        let rig = Rig::new(tag, &["claude"], None);
        let (code, stdout, stderr) = rig.launch(&["--local", session]);
        assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
        assert!(!rig.launch_argv().is_empty(), "the first agent started");
        assert!(
            rig.tmux(&["kill-session", "-t", &format!("={session}")]).0,
            "the session stops"
        );
        let path = rig.dir(session).join("meta");
        let original = std::fs::read_to_string(&path).expect("meta");
        let damaged = if damage == "duplicate" {
            format!("{original}config_home.main=/second\n")
        } else {
            original
                .lines()
                .map(|line| {
                    if damage == "relative" && line.starts_with("config_home.main=") {
                        "config_home.main=relative"
                    } else if damage == "missing-base" && line.starts_with("config_home_base.main=")
                    {
                        ""
                    } else {
                        line
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
                + "\n"
        };
        std::fs::write(&path, &damaged).expect("hostile meta");
        let (code, stdout, stderr) = rig.launch(&["--local", session]);
        assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
        assert!(
            stderr.contains("doubtful roster metadata")
                && stderr.contains("config_home.main")
                && stderr.contains("ae doctor"),
            "{stderr}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), damaged);
        assert!(!rig.sessions().contains(&session.to_owned()));
    }
}

#[test]
fn a_stopped_seat_can_repair_within_its_tool_kind_and_keeps_its_conversation() {
    if skip() {
        return;
    }
    let rig = Rig::new("seat-repair", &["claude"], None);
    let binary = rig.scratch.join("bin/claude");
    add_profile(
        &rig,
        "otherclaude",
        &format!("{} --model other", binary.display()),
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnseatrepair"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.launch_argv().is_empty(), "the first agent started");
    let before = rig.meta("lnseatrepair");
    let sid = before
        .lines()
        .find_map(|line| line.strip_prefix("harness_session.main="))
        .unwrap_or_default()
        .to_owned();
    assert!(!sid.is_empty(), "{before}");
    assert!(
        rig.tmux(&["kill-session", "-t", "=lnseatrepair"]).0,
        "the session stops"
    );
    // The conversation must be PROVABLE for a resume to keep it: claude's own
    // transcript, where its store derives it from the pane's cwd.
    let key = ae::carry::project_key(
        &std::fs::canonicalize(&rig.project).unwrap_or_else(|_| rig.project.clone()),
    );
    let store = rig.scratch.join(".claude/projects").join(key);
    assert!(
        std::fs::create_dir_all(&store).is_ok(),
        "a transcript store"
    );
    assert!(std::fs::write(store.join(format!("{sid}.jsonl")), "{}\n").is_ok());
    assert!(
        std::fs::write(store.join(format!("{sid}.jsonl")), "{}\n").is_ok(),
        "the recorded conversation"
    );

    let (code, stdout, stderr) =
        rig.launch(&["--local", "lnseatrepair", "--seat", "lead=otherclaude"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let resumed = rig.meta("lnseatrepair");
    assert!(resumed.contains("profile.main=otherclaude\n"), "{resumed}");
    assert!(resumed.contains("agent_bin.main=claude\n"), "{resumed}");
    assert!(
        resumed.contains(&format!("harness_session.main={sid}\n")),
        "the recorded conversation follows the same harness: {resumed}"
    );
    assert!(
        rig.plan("lnseatrepair", "main")
            .contains(r#""--model","other""#),
        "the resumed command uses the replacement profile"
    );
}

#[test]
fn a_stopped_seat_refuses_a_profile_from_another_tool_kind() {
    if skip() {
        return;
    }
    let rig = Rig::new("seat-cross-tool", &["claude", "codex"], None);
    let (code, stdout, stderr) = rig.launch(&["--local", "lnseatcross"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.launch_argv().is_empty(), "the first agent started");
    assert!(
        rig.tmux(&["kill-session", "-t", "=lnseatcross"]).0,
        "the session stops"
    );
    let before = rig.meta("lnseatcross");

    let (code, stdout, stderr) = rig.launch(&["--local", "lnseatcross", "--lead", "codex"]);
    assert_eq!(code, Some(2), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("cannot change agent 'lead' from claude to codex")
            && stderr.contains("cannot cross tool kinds"),
        "{stderr}"
    );
    assert_eq!(rig.meta("lnseatcross"), before, "meta is untouched");
    assert!(
        !rig.sessions().contains(&"lnseatcross".to_owned()),
        "nothing resumed"
    );
}

#[test]
fn a_running_session_refuses_seat_profile_flags_and_tells_the_user_to_stop() {
    if skip() {
        return;
    }
    let rig = Rig::new("seat-running", &["claude"], None);
    let binary = rig.scratch.join("bin/claude");
    add_profile(
        &rig,
        "otherclaude",
        &format!("{} --model other", binary.display()),
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnseatrunning"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let before = rig.meta("lnseatrunning");

    let (code, stdout, stderr) =
        rig.launch(&["--local", "lnseatrunning", "--seat", "lead=otherclaude"]);
    assert_eq!(code, Some(2), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains("is running; stop it before"), "{stderr}");
    assert_eq!(rig.meta("lnseatrunning"), before, "meta is untouched");
    assert!(
        rig.sessions().contains(&"lnseatrunning".to_owned()),
        "the running session remains"
    );
}

#[test]
fn concurrent_resume_loser_refuses_instead_of_dropping_its_override() {
    if skip() {
        return;
    }
    let rig = Rig::new("seat-concurrent", &["claude"], None);
    let binary = rig.scratch.join("bin/claude");
    add_profile(
        &rig,
        "otherclaude",
        &format!("{} --model other", binary.display()),
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnseatconcurrent"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.launch_argv().is_empty(), "the first agent started");
    assert!(
        rig.tmux(&["kill-session", "-t", "=lnseatconcurrent"]).0,
        "the session stops"
    );

    let lock_path = rig
        .home
        .join("sessions")
        .join(".lifecycle.lnseatconcurrent.lock");
    let held = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&lock_path)
        .expect("the lifecycle lock opens");
    held.try_lock()
        .expect("the fixture holds the lifecycle lock");
    let mut first = rig.launch_child(&["--local", "lnseatconcurrent", "--lead", "otherclaude"]);
    let mut second = rig.launch_child(&["--local", "lnseatconcurrent", "--lead", "otherclaude"]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        matches!(first.try_wait(), Ok(None)) && matches!(second.try_wait(), Ok(None)),
        "both resumes wait behind the fixture lock"
    );
    drop(held);

    let outputs = [first, second].map(|child| {
        child
            .wait_with_output()
            .unwrap_or_else(|why| panic!("the resume should finish: {why}"))
    });
    let mut codes = outputs
        .iter()
        .map(|output| output.status.code())
        .collect::<Vec<_>>();
    codes.sort_unstable();
    assert_eq!(codes, [Some(0), Some(2)], "one resume wins: {codes:?}");
    let loser = outputs
        .iter()
        .find(|output| output.status.code() == Some(2))
        .expect("one loser");
    let stderr = String::from_utf8_lossy(&loser.stderr);
    assert!(
        stderr.contains(
            "session 'lnseatconcurrent' is running; stop it before changing a seat profile"
        ),
        "the loser refuses the override explicitly: {stderr}"
    );
}

#[test]
fn a_config_swap_while_resume_waits_cannot_change_the_preflighted_command() {
    if skip() {
        return;
    }
    let rig = Rig::new("seat-config-swap", &["claude", "codex"], None);
    let claude = rig.scratch.join("bin/claude");
    let codex = rig.scratch.join("bin/codex");
    let old_command = format!("{} --model old", claude.display());
    let swapped_command = format!("{} --model swapped", codex.display());
    add_profile(&rig, "repair", &old_command);
    let (code, stdout, stderr) = rig.launch(&["--local", "lnseatcfgswap"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.launch_argv().is_empty(), "the first agent started");
    assert!(
        rig.tmux(&["kill-session", "-t", "=lnseatcfgswap"]).0,
        "the session stops"
    );
    let _ = std::fs::remove_file(&rig.launched);

    let lock_path = rig
        .home
        .join("sessions")
        .join(".lifecycle.lnseatcfgswap.lock");
    let held = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&lock_path)
        .expect("the lifecycle lock opens");
    held.try_lock()
        .expect("the fixture holds the lifecycle lock");
    let mut child =
        rig.launch_child_with_pre_lock_marker(&["--local", "lnseatcfgswap", "--lead", "repair"]);
    rig.wait_for_pre_lock_marker();
    assert!(
        matches!(child.try_wait(), Ok(None)),
        "the resume waits after preflight"
    );
    let config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    assert!(
        std::fs::write(&rig.config, config.replace(&old_command, &swapped_command)).is_ok(),
        "the config swaps while the launch waits"
    );
    drop(held);

    let output = child
        .wait_with_output()
        .unwrap_or_else(|why| panic!("the resume should finish: {why}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    let launched = rig.launch_argv();
    assert!(launched.contains("--model old"), "{launched}");
    assert!(!launched.contains("swapped"), "{launched}");
    assert!(
        rig.meta("lnseatcfgswap")
            .contains("agent_bin.main=claude\n"),
        "the validated tool kind reaches meta"
    );
}

#[test]
fn a_spawned_seat_launches_its_preflighted_command_after_a_config_swap() {
    if skip() {
        return;
    }
    let rig = Rig::new("spawned-config-swap", &["claude"], None);
    let claude = rig.scratch.join("bin/claude");
    let repair_command = format!("{} --model repaired", claude.display());
    let old_command = format!("{} --model spawned-old", claude.display());
    let swapped_command = format!("{} --model spawned-swapped", claude.display());
    add_profile(&rig, "repair", &repair_command);
    add_profile(&rig, "spawned", &old_command);

    let session = "lnspawnedcfgswap";
    let _keep = bare_session(&rig, &rig.sock, &format!("keep-{session}"));
    let dir = rig.dir(session);
    assert!(std::fs::create_dir_all(&dir).is_ok(), "a session dir");
    assert!(
        std::fs::write(
            dir.join("meta"),
            format!(
                "meta_version={version}\nsession={session}\ntmux_server_kind=socket\n\
                 tmux_server={server}\nmode=local\nlayout=vertical\n\
                 work_dir={project}\norigin={project}\nschema=2\nseat.main=lead\n\
                 profile.main=claude\nagent_bin.main=claude\nseat.spawned.0=helper\n\
                 profile.spawned.0=spawned\nagent_bin.spawned.0=claude\n",
                version = ae::migrate::CURRENT,
                server = rig.sock.display(),
                project = rig.project.display(),
            ),
        )
        .is_ok(),
        "a stopped session with a spawned seat"
    );

    let lock_path = rig
        .home
        .join("sessions")
        .join(format!(".lifecycle.{session}.lock"));
    let held = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&lock_path)
        .expect("the lifecycle lock opens");
    held.try_lock()
        .expect("the fixture holds the lifecycle lock");
    let mut child =
        rig.launch_child_with_pre_lock_marker(&["--local", session, "--lead", "repair"]);
    rig.wait_for_pre_lock_marker();
    assert!(
        matches!(child.try_wait(), Ok(None)),
        "the resume waits after preflight"
    );
    let config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    assert!(
        std::fs::write(&rig.config, config.replace(&old_command, &swapped_command)).is_ok(),
        "the spawned profile swaps while the launch waits"
    );
    drop(held);

    let output = child
        .wait_with_output()
        .unwrap_or_else(|why| panic!("the resume should finish: {why}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    let launched = rig.launch_argv();
    assert!(launched.contains("--model spawned-old"), "{launched}");
    assert!(!launched.contains("spawned-swapped"), "{launched}");
}

#[allow(
    clippy::too_many_lines,
    reason = "one live assertion of the capability-canonical server binding set"
)]
fn assert_ae_status_bindings(rig: &Rig) {
    let (ok, keys) = rig.tmux(&["list-keys", "-T", "root"]);
    // The product parser, not a spacing prefix: tmux 3.4 prints one space
    // after `bind-key` where 3.7 prints two. Negatives and positives read
    // this one parse, so an empty read fails at the finds below.
    let bindings = ae::tmux::interpret_list_keys(ok, &keys).unwrap_or_default();
    let has = |key: &str| bindings.iter().any(|binding| binding.key == key);
    for key in [
        "MouseDown3Pane",
        "M-MouseDown3Pane",
        "MouseDown3StatusLeft",
        "M-MouseDown3Status",
        "M-MouseDown3StatusLeft",
    ] {
        assert!(
            !has(key),
            "the ae-owned server removes tmux's stock right-click menu for {key}: {keys}"
        );
    }
    let binding = |key: &str| {
        bindings
            .iter()
            .find(|binding| binding.key == key)
            .unwrap_or_else(|| panic!("one {key} binding: {keys}"))
            .command
            .clone()
    };
    let server = ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(rig.sock.clone()));
    let menu_mouse = ae::transport::observe_tmux_floor(&server).menu_mouse();
    let down_click = binding("MouseDown1Status");
    assert!(
        down_click.contains("run-shell -C")
            && down_click.contains("#{||:#{==:#{mouse_status_range},ae}")
            && down_click.contains("#{==:#{mouse_status_range},ae-more}")
            && down_click.contains("mouse_status_range},window")
            && down_click.contains("mouse_status_range},session")
            && down_click.contains("select-window -t #{window_id}")
            && down_click.contains("switch-client -c #{q:client_name} -t #{session_id}"),
        "MouseDown1Status keeps strip navigation: {down_click}"
    );
    let picker_click = if menu_mouse {
        assert!(
            !has("MouseUp1Status") && !has("MouseUp3Status"),
            "mouse-aware servers clear stale Up bindings: {keys}"
        );
        down_click
    } else {
        assert!(
            !down_click.contains("orchestrator"),
            "tmux 3.4 must not open twice: {down_click}"
        );
        binding("MouseUp1Status")
    };
    assert!(
        picker_click.contains("orchestrator")
            && picker_click.contains("--popup")
            && picker_click.contains("--client")
            && picker_click.contains("#{q:client_name}")
            && picker_click.contains(&format!("AE_HOME={}", rig.home.display()))
            && picker_click.contains(&format!("CONFIG_FILE={}", rig.config.display()))
            && picker_click.contains(&format!("AE_TMUX_SERVER={}", rig.sock.display()))
            && picker_click.contains("AE_TMUX_SERVER_KIND=socket")
            && picker_click.contains(env!("CARGO_BIN_EXE_ae")),
        "the capability-selected picker binding carries its checkout namespace: {picker_click}"
    );
    let down_menu = binding("MouseDown3Status");
    let menu = if menu_mouse {
        down_menu
    } else {
        assert!(
            !down_menu.contains("orchestrator") && !down_menu.contains("_session-menu"),
            "tmux 3.4 MouseDown3Status must be a no-op: {down_menu}"
        );
        binding("MouseUp3Status")
    };
    for needle in [
        "#{||:#{==:#{mouse_status_range},ae}",
        "mouse_status_range},ae-more",
        "orchestrator",
        "--client",
        "'_session-menu' 'show'",
        "--session-id",
        "--server-start",
        "{mouse}",
    ] {
        assert!(menu.contains(needle), "missing {needle:?}: {menu}");
    }
    assert_eq!(
        bindings
            .iter()
            .filter(|binding| matches!(
                binding.key.as_str(),
                "MouseDown1Status" | "MouseDown3Status" | "MouseUp1Status" | "MouseUp3Status"
            ))
            .count(),
        if menu_mouse { 2 } else { 4 },
        "one canonical binding set for the server capability: {keys}"
    );
    let (_, prefix) = rig.tmux(&["list-keys", "-T", "prefix"]);
    let hotkey = prefix
        .lines()
        .find(|line| line.contains("-T prefix a "))
        .unwrap_or_else(|| panic!("one prefix a binding: {prefix}"));
    assert!(
        hotkey.contains("run-shell -b")
            && hotkey.contains("orchestrator")
            && hotkey.contains("--popup")
            && hotkey.contains("--client")
            && hotkey.contains("#{q:client_name}")
            && hotkey.contains(&format!("AE_HOME={}", rig.home.display()))
            && hotkey.contains(&format!("CONFIG_FILE={}", rig.config.display())),
        "the hotkey carries the checkout picker namespace: {hotkey}"
    );
}

/// Every entry into a session returns the client to its lead pane. The hook is
/// session-scoped through the lead pane id, so a resume installs the new id and
/// a rename keeps the old one.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one launch-reattach-resume-rename focus contract"
)]
fn the_session_focus_hook_follows_the_lead_through_resume_and_rename() {
    if skip() {
        return;
    }
    let rig = Rig::idle("focus");
    rig.without_chat();
    let (code, stdout, stderr) = rig.launch(&["--local", "lnfocus"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    assert_ae_status_bindings(&rig);

    let main_pane = || {
        rig.panes("lnfocus")
            .into_iter()
            .find(|(_, slot, _)| slot == "main")
            .map_or_else(|| panic!("a stamped main pane"), |(pane, _, _)| pane)
    };
    let assert_hook = |name: &str, pane: &str| {
        let target = format!("={name}:");
        let (_, hooks) = rig.tmux(&["show-hooks", "-t", &target]);
        let (_, session_id) = rig.tmux(&["display-message", "-p", "-t", &target, "#{session_id}"]);
        let command = format!("select-window -t {pane} ; select-pane -t {pane}");
        let predicate = format!("#{{==:#{{session_id}},{}}}", session_id.trim());
        assert_eq!(
            hooks
                .lines()
                .filter(|line| {
                    line.starts_with("client-session-changed[0] ")
                        && line.contains(&predicate)
                        && line.contains(&command)
                })
                .count(),
            1,
            "one lead focus hook on {name}: {hooks}"
        );
        let (_, global) = rig.tmux(&["show-hooks", "-g"]);
        assert!(
            !global.lines().any(|line| line.contains(&command)),
            "the lead focus hook is not global: {global}"
        );
    };

    let first_pane = main_pane();
    assert_hook("lnfocus", &first_pane);
    let (_, published) = rig.tmux(&[
        "show-options",
        "-v",
        "-t",
        "=lnfocus:",
        ae::theme::MAIN_PANE_OPTION,
    ]);
    assert_eq!(
        published.trim(),
        first_pane,
        "the launch publishes its lead"
    );

    assert!(
        rig.tmux(&[
            "set-hook",
            "-t",
            &first_pane,
            "client-session-changed",
            &format!("select-window -t {first_pane} ; select-pane -t {first_pane}"),
        ])
        .0,
        "plant the unguarded pre-release focus hook"
    );
    assert!(
        rig.tmux(&[
            "bind-key",
            "-T",
            "root",
            "MouseDown1Status",
            "switch-client",
            "-t",
            "="
        ])
        .0,
        "restore tmux's default to model a server launched before this release"
    );
    assert!(
        rig.tmux(&[
            "bind-key",
            "-T",
            "root",
            "MouseDown3Status",
            "display-message",
            "pre-release"
        ])
        .0,
        "plant a pre-release right-click binding"
    );
    for key in ["MouseUp1Status", "MouseUp3Status"] {
        assert!(
            rig.tmux(&[
                "bind-key",
                "-T",
                "root",
                key,
                "display-message",
                "stale-release"
            ])
            .0,
            "plant stale {key} binding"
        );
    }
    let (code, stdout, stderr) = rig.launch(&["--local", "lnfocus"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("is running"),
        "the live reattach branch: {stdout}"
    );
    assert_hook("lnfocus", &first_pane);
    assert_ae_status_bindings(&rig);

    assert!(
        rig.tmux(&["kill-session", "-t", "=lnfocus"]).0,
        "stop the session before resume"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnfocus"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let resumed_pane = main_pane();
    assert_hook("lnfocus", &resumed_pane);
    let (_, published) = rig.tmux(&[
        "show-options",
        "-v",
        "-t",
        "=lnfocus:",
        ae::theme::MAIN_PANE_OPTION,
    ]);
    assert_eq!(
        published.trim(),
        resumed_pane,
        "the resume republishes its proven lead"
    );
    assert_ae_status_bindings(&rig);

    let renamed = ae()
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.home)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args([ae::cli::RENAME, "lnfocus", "lnrenamed"])
        .output()
        .unwrap_or_else(|why| panic!("the rename should run: {why}"));
    assert_eq!(renamed.status.code(), Some(0), "rename failed: {renamed:?}");
    assert_hook("lnrenamed", &resumed_pane);
}

/// An ambient server may carry the user's own root table. A launch there keeps
/// tmux's default status click instead of replacing a server-global binding.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one ambient server owns both Down and Up status bindings plus the hotkey"
)]
fn an_ambient_launch_does_not_replace_mouse_down_status() {
    if skip() {
        return;
    }
    let rig = Rig::idle("focus-ambient");
    let ambient = |words: &[&str]| {
        keeper_tmux(
            &words
                .iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>(),
            &rig.scratch,
        )
    };
    assert!(
        ambient(&["new-session", "-d", "-s", "ambient-owner", "sleep", "600"]).0,
        "the user's ambient server starts"
    );
    let (listed, stock_keys) = ambient(&["list-keys", "-T", "root"]);
    assert!(listed, "the user's untouched root table: {stock_keys}");
    let assert_stock_menus = |ok: bool, keys: &str| {
        let bindings = ae::tmux::interpret_list_keys(ok, keys).unwrap_or_default();
        for key in [
            "MouseDown3Pane",
            "M-MouseDown3Pane",
            "MouseDown3StatusLeft",
            "M-MouseDown3Status",
            "M-MouseDown3StatusLeft",
        ] {
            let stock = bindings
                .iter()
                .find(|binding| binding.key == *key)
                .unwrap_or_else(|| panic!("tmux's stock right-click binding for {key}: {keys}"));
            assert!(
                stock.command.contains("display-menu"),
                "tmux's stock right-click binding still opens its menu: {}",
                stock.command
            );
        }
    };
    assert_stock_menus(listed, &stock_keys);
    let (code, stdout, stderr) =
        rig.launch_with_server("", "", &["--local", "lnfocus-ambient-stock"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (listed, post_launch_stock_keys) = ambient(&["list-keys", "-T", "root"]);
    assert!(
        listed,
        "the ambient root table after launch: {post_launch_stock_keys}"
    );
    assert_stock_menus(listed, &post_launch_stock_keys);
    assert!(
        ambient(&[
            "bind-key",
            "-T",
            "root",
            "MouseDown1Status",
            "display-message",
            "ambient-owned"
        ])
        .0,
        "the user owns the ambient binding"
    );
    assert!(
        ambient(&[
            "bind-key",
            "-T",
            "root",
            "MouseDown3Status",
            "display-message",
            "ambient-menu"
        ])
        .0,
        "the user owns the ambient context-menu binding"
    );
    for (key, message) in [
        ("MouseUp1Status", "ambient-up-click"),
        ("MouseUp3Status", "ambient-up-menu"),
    ] {
        assert!(
            ambient(&["bind-key", "-T", "root", key, "display-message", message]).0,
            "the user owns ambient {key}"
        );
    }
    assert!(
        ambient(&[
            "bind-key",
            "-T",
            "prefix",
            "a",
            "display-message",
            "ambient-hotkey"
        ])
        .0,
        "the user owns the ambient prefix binding"
    );
    let (code, stdout, stderr) = rig.launch_with_server("", "", &["--local", "lnfocus-ambient"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (listed, keys) = ambient(&["list-keys", "-T", "root"]);
    assert!(listed, "the ambient server's root table: {keys}");
    let bindings = ae::tmux::interpret_list_keys(listed, &keys).unwrap_or_default();
    let binding = |key: &str| {
        bindings
            .iter()
            .find(|binding| binding.key == key)
            .unwrap_or_else(|| panic!("ambient {key} remains: {keys}"))
            .command
            .clone()
    };
    let click = binding("MouseDown1Status");
    assert!(
        click.contains("display-message ambient-owned") && !click.contains("if-shell"),
        "an ambient launch leaves the server-global click binding alone: {click}"
    );
    let menu = binding("MouseDown3Status");
    assert!(
        menu.contains("display-message ambient-menu") && !menu.contains("display-menu"),
        "an ambient launch leaves the server-global menu binding alone: {menu}"
    );
    for (key, message) in [
        ("MouseUp1Status", "ambient-up-click"),
        ("MouseUp3Status", "ambient-up-menu"),
    ] {
        let line = binding(key);
        assert!(
            line.contains(&format!("display-message {message}")),
            "ambient {key} changed: {line}"
        );
    }
    let (_, prefix) = ambient(&["list-keys", "-T", "prefix"]);
    let hotkey = prefix
        .lines()
        .find(|line| line.contains("-T prefix a "))
        .unwrap_or_default();
    assert!(
        hotkey.contains("display-message ambient-hotkey") && !hotkey.contains("orchestrator"),
        "an ambient launch leaves the server-global hotkey alone: {hotkey}"
    );
}

/// `--worktree` creates a real git worktree; a launch that cannot build its
/// session directory tears the tmux session down again.
#[test]
fn worktree_mode_creates_its_copy_and_a_failed_launch_rolls_back() {
    if skip() {
        return;
    }
    let rig = Rig::new("wt", &["claude"], None);
    // A real repository, so `worktree add` has something to detach from.
    git_in(&rig.project, &["init", "-q"]);
    assert!(std::fs::write(rig.project.join("f"), "x").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);

    let (code, stdout, stderr) = rig.launch(&["--worktree", "lnwt"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let work = rig.home.join("worktrees").join("lnwt");
    assert!(work.join("f").is_file(), "the worktree carries the commit");
    let meta = rig.meta("lnwt");
    assert!(meta.contains("mode=git"), "{meta}");
    assert!(
        meta.contains(&format!("work_dir={}", work.display())),
        "agents run in the worktree:\n{meta}"
    );
    assert!(
        meta.contains("git_base_commit="),
        "the base commit is recorded once, at birth:\n{meta}"
    );

    // ROLLBACK: a session directory that cannot be created (its path is a
    // FILE) fails after the tmux session exists, and the session must not
    // survive as debris the next launch would read as healthy.
    let sessions = rig.home.join("sessions");
    assert!(std::fs::write(sessions.join("lnbad"), "not a directory").is_ok());
    let (code, stdout, stderr) = rig.launch(&["--local", "lnbad"]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    let (_, alive) = rig.tmux(&["list-sessions", "-F", "#{session_name}"]);
    assert!(
        !alive.lines().any(|line| line == "lnbad"),
        "the failed launch took its tmux session with it: {alive}"
    );
}

/// LIVE-rename production history: a live rename changes session identity,
/// not the working copy's identity — the managed path deliberately stays put
/// (stopped renames move it; see the Slice-A stopped tests). A renamed live
/// session resumes from the recorded directory and replaces its existing meta
/// instead of taking the new name's worktree path as proof that this is a
/// fresh launch.
#[test]
fn a_renamed_worktree_resume_uses_its_recorded_dir_and_existing_meta() {
    if skip() {
        return;
    }
    let rig = Rig::idle("renamed-worktree-resume");
    rig.without_chat();
    git_in(&rig.project, &["init", "-q"]);
    assert!(std::fs::write(rig.project.join("f"), "x").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);

    let old = "lnwtold";
    let new = "lnwtnew";
    let (code, stdout, stderr) = rig.launch(&["--worktree", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let recorded_work = rig.home.join("worktrees").join(old);
    assert!(recorded_work.join("f").is_file(), "the original worktree");

    let renamed = ae()
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.home)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args([ae::cli::RENAME, old, new])
        .output()
        .unwrap_or_else(|why| panic!("the rename should run: {why}"));
    assert_eq!(renamed.status.code(), Some(0), "rename failed: {renamed:?}");
    assert!(
        rig.tmux(&["kill-session", "-t", &format!("={new}")]).0,
        "stop the renamed session"
    );

    let before = rig.meta(new);
    let new_work = rig.home.join("worktrees").join(new);
    assert!(!new_work.exists(), "rename does not move the working copy");
    let (code, stdout, stderr) = rig.launch(&[new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("Resuming session lnwtnew"), "{stdout}");
    assert!(!stdout.contains("Creating git worktree"), "{stdout}");
    assert!(
        !new_work.exists(),
        "resume must not create a second name-derived worktree"
    );
    let after = rig.meta(new);
    assert!(
        before.contains(&format!("work_dir={}", recorded_work.display()))
            && after.contains(&format!("work_dir={}", recorded_work.display())),
        "the stored working directory survives replacement:\n{after}"
    );
    // An idle seat's launch returns before its pane execs, and until then the
    // pane's cwd is the server's.
    let pane = format!("={new}:0.0");
    pane_command(
        |args| rig.tmux(args),
        &pane,
        Instant::now() + PANE_WAIT,
        has_execed,
    );
    let (_, pane_dir) = rig.tmux(&["display-message", "-p", "-t", &pane, "#{pane_current_path}"]);
    let actual = std::fs::canonicalize(pane_dir.trim()).unwrap_or_default();
    let expected = std::fs::canonicalize(&recorded_work).unwrap_or(recorded_work);
    assert_eq!(actual, expected, "the resumed agent's cwd");
}

/// Legacy compatibility: a resume whose recorded copy is gone refuses rather
/// than adopting a name-derived copy. Kept as the production-history case
/// for the retained-path era; stopped renames move the recorded copy instead
/// of stranding it (see the Slice-A stopped tests).
#[test]
fn a_resume_with_a_recorded_missing_copy_never_adopts_a_name_derived_copy() {
    if skip() {
        return;
    }
    let rig = Rig::idle("missing-renamed-copy");
    assert!(std::fs::write(rig.project.join("f"), "x").is_ok());

    let old = "lncopyold";
    let new = "lncopynew";
    let (code, stdout, stderr) = rig.launch(&["--copy", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let recorded_work = rig.home.join("worktrees").join(old);

    let renamed = ae()
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.home)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args([ae::cli::RENAME, old, new])
        .output()
        .unwrap_or_else(|why| panic!("the rename should run: {why}"));
    assert_eq!(renamed.status.code(), Some(0), "rename failed: {renamed:?}");
    assert!(
        rig.tmux(&["kill-session", "-t", &format!("={new}")]).0,
        "stop the renamed session"
    );
    assert!(
        std::fs::remove_dir_all(&recorded_work).is_ok(),
        "remove the recorded copy"
    );
    let name_derived = rig.home.join("worktrees").join(new);
    assert!(
        std::fs::create_dir_all(&name_derived).is_ok(),
        "plant an unrelated name-derived copy"
    );
    let unrelated = name_derived.join("unrelated");
    assert!(
        std::fs::write(&unrelated, "not this session").is_ok(),
        "mark the unrelated copy"
    );
    let before = rig.meta(new);

    let (code, stdout, stderr) = rig.launch(&[new]);

    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        stderr,
        format!(
            "Error: '{new}' records its working copy at {} but it is gone — restore that folder, then retry. ae end refuses too while it is gone\n",
            recorded_work.display()
        )
    );
    assert!(
        !rig.sessions().iter().any(|session| session == new),
        "the refusal must precede tmux creation"
    );
    assert_eq!(
        rig.meta(new),
        before,
        "the refusal leaves meta byte-identical"
    );
    assert_eq!(
        std::fs::read_to_string(unrelated).unwrap_or_default(),
        "not this session",
        "the refusal leaves the namesake copy untouched"
    );
}

/// Run one PUBLIC command (`stop`, `rename`, `end`) against the rig's home
/// with no calling pane — the operator outside every session.
fn public(rig: &Rig, args: &[&str]) -> (Option<i32>, String, String) {
    let out = ae()
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.home)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args(args)
        .output()
        .unwrap_or_else(|why| panic!("the public command should run: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A1: a stopped local rename converges to the new name and stays stopped —
/// no live session, no monitor start — preserving the UUID, every other meta
/// row byte for byte, the event log and the helper links. A same-command
/// retry reads the durable result instead of duplicating it. Smallest
/// defeating mutation: keep the stopped refusal in `locked`.
#[test]
fn a_stopped_local_rename_converges_to_the_new_name() {
    if skip() {
        return;
    }
    let rig = Rig::idle("stopped-local");
    let old = "slocold";
    let new = "slocnew";
    let (code, stdout, stderr) = rig.launch(&["--local", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        !rig.sessions().iter().any(|session| session == old),
        "the session is stopped"
    );

    let uuid = rig
        .meta(old)
        .lines()
        .find_map(|line| line.strip_prefix("session_id="))
        .unwrap_or_default()
        .to_owned();
    assert!(!uuid.is_empty(), "the launch recorded a UUID");
    let meta_before = rig.meta(old);
    let events_before = std::fs::read(rig.dir(old).join("events.jsonl")).unwrap_or_default();
    let send_before = std::fs::read_link(rig.dir(old).join("send")).unwrap_or_default();

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!("Renamed '{old}' → '{new}' (stopped;")),
        "one stopped-state result: {stdout}"
    );
    // Local mode keeps the caller-owned cwd: no provider-portability warning.
    assert!(stderr.is_empty(), "no warning on a local rename: {stderr}");

    // Stays stopped: no live session, no monitor start.
    assert!(
        !rig.sessions().iter().any(|session| session == new),
        "no live session under either name"
    );
    assert!(!rig.dir(old).exists(), "the old address is gone");
    assert!(rig.dir(new).is_dir(), "the new address holds the state");

    // Identity: the UUID survives; every meta row but `session` is identical.
    let meta_after = rig.meta(new);
    let row = |meta: &str, key: &str| {
        meta.lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(row(&meta_after, "session"), new, "{meta_after}");
    assert_eq!(row(&meta_after, "session_id"), uuid, "{meta_after}");
    let kept_before: Vec<&str> = meta_before
        .lines()
        .filter(|line| !line.starts_with("session="))
        .collect();
    let kept_after: Vec<&str> = meta_after
        .lines()
        .filter(|line| !line.starts_with("session="))
        .collect();
    assert_eq!(
        kept_after, kept_before,
        "every other meta row is byte-identical"
    );
    assert_eq!(
        std::fs::read(rig.dir(new).join("events.jsonl")).unwrap_or_default(),
        events_before,
        "the event log survives byte-identical"
    );
    assert_eq!(
        std::fs::read_link(rig.dir(new).join("send")).unwrap_or_default(),
        send_before,
        "helper links still point at the same core"
    );
    let workspace = std::fs::read_to_string(rig.dir(new).join("workspace.md")).unwrap_or_default();
    assert!(
        workspace.contains(new),
        "the manifest names the new session"
    );
    assert!(
        workspace.contains(&rig.dir(new).display().to_string()),
        "the manifest names the new address"
    );

    // The durable result: a same-command retry succeeds without duplicating.
    let intent = rig
        .home
        .join("sessions")
        .join(format!(".rename.{old}.{new}.intent"));
    let intent_body = std::fs::read_to_string(&intent).unwrap_or_default();
    assert!(
        intent_body.contains("phase=complete"),
        "the completed intent is the durable result: {intent_body}"
    );
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!("Renamed '{old}' → '{new}' (stopped;")),
        "the retry prints the same result: {stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(&intent).unwrap_or_default(),
        intent_body,
        "the retry appends no duplicate result"
    );
}

/// Git canonicalizes symlinked ancestors when it prints a registration
/// (a symlinked TMPDIR prints resolved) while the meta records the launch
/// spelling: either spelling proves the spot.
fn porcelain_has(porcelain: &str, work: &Path) -> bool {
    if porcelain.contains(&work.display().to_string()) {
        return true;
    }
    std::fs::canonicalize(work)
        .is_ok_and(|canonical| porcelain.contains(&canonical.display().to_string()))
}

/// Capture the identity witnesses a managed move must preserve: marker
/// bytes, `(device, inode)` for the work dir and every marker, HEAD, the
/// porcelain registration, the worktree-side `.git` pointer (byte-stable:
/// `git worktree move` keeps the admin dir name) and the admin-side `gitdir`
/// file (which the move repoints). Measured against git 2.55.0.
struct WorkWitness {
    work_dev: u64,
    work_ino: u64,
    markers: Vec<(String, u64, u64, Vec<u8>)>,
    head: String,
    status: String,
    porcelain: String,
    git_pointer: String,
    admin_gitdir: String,
    uuid: String,
}

#[allow(
    clippy::expect_used,
    reason = "fixture setup: a witness that cannot be read must fail loudly, like the #[test] caller it feeds"
)]
fn capture_work_witness(
    rig: &Rig,
    session: &str,
    work: &Path,
    origin: &Path,
    admin: &str,
) -> WorkWitness {
    let meta = std::fs::metadata(work).expect("the work dir");
    let mut markers = Vec::new();
    for name in ["untracked", "dirty", "ignored"] {
        let path = work.join(format!("witness_{name}"));
        let file = std::fs::metadata(&path).expect("a witness file");
        markers.push((
            name.to_owned(),
            file.dev(),
            file.ino(),
            std::fs::read(&path).unwrap_or_default(),
        ));
    }
    let link = std::fs::symlink_metadata(work.join("witness_link")).expect("a witness link");
    assert!(link.file_type().is_symlink(), "the link stays a link");
    WorkWitness {
        work_dev: meta.dev(),
        work_ino: meta.ino(),
        markers,
        head: git_in(work, &["rev-parse", "HEAD"]),
        status: git_in(work, &["status", "--porcelain"]),
        porcelain: git_in(origin, &["worktree", "list", "--porcelain"]),
        git_pointer: std::fs::read_to_string(work.join(".git")).unwrap_or_default(),
        admin_gitdir: std::fs::read_to_string(
            origin.join(".git/worktrees").join(admin).join("gitdir"),
        )
        .unwrap_or_default(),
        uuid: rig
            .meta(session)
            .lines()
            .find_map(|line| line.strip_prefix("session_id="))
            .unwrap_or_default()
            .to_owned(),
    }
}

/// A1: a stopped git rename moves the managed worktree — never recreating
/// it — preserving marker bytes, device/inode identity, HEAD/status, the
/// administrative registration and the UUID; production-launch resume reuses
/// the moved worktree; private end tears it down coherently. Smallest
/// defeating mutations: skip the worktree move but rewrite the session
/// (registration/end fails); recreate the worktree or copy bytes into fresh
/// files at the same HEAD (the device/inode/admin witness fails).
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one ordered move/resume/teardown proof across launch, stop, rename, resume and end"
)]
fn a_stopped_git_rename_moves_the_managed_worktree() {
    if skip() {
        return;
    }
    let rig = Rig::idle("stopped-git");
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);
    assert!(std::fs::write(rig.project.join(".gitignore"), "witness_ignored\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "ignore"]);

    let old = "sgitold";
    let new = "sgitnew";
    let (code, stdout, stderr) = rig.launch(&["--worktree", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join(old);
    let new_work = rig.home.join("worktrees").join(new);

    // Markers the move must carry as the SAME files, not the same bytes.
    let tag = std::process::id().to_string();
    assert!(
        std::fs::write(
            old_work.join("witness_untracked"),
            format!("untracked-{tag}\n")
        )
        .is_ok()
    );
    assert!(std::fs::write(old_work.join("witness_dirty"), "dirty\n").is_ok());
    git_in(&old_work, &["add", "-A"]);
    assert!(std::fs::write(old_work.join("f"), "dirty-worktree\n").is_ok());
    assert!(std::fs::write(old_work.join("witness_ignored"), format!("ignored-{tag}\n")).is_ok());
    std::os::unix::fs::symlink("f", old_work.join("witness_link")).expect("a witness link");
    let before = capture_work_witness(&rig, old, &old_work, &rig.project, old);
    assert!(!before.uuid.is_empty(), "the launch recorded a UUID");
    assert!(
        porcelain_has(&before.porcelain, &old_work) && !porcelain_has(&before.porcelain, &new_work),
        "old registered, new absent: {}",
        before.porcelain
    );

    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let meta_before = rig.meta(old);
    let events_before = std::fs::read(rig.dir(old).join("events.jsonl")).unwrap_or_default();
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!(
            "Renamed '{old}' → '{new}' (stopped; managed work moved to '{}')",
            new_work.display()
        )),
        "{stdout}"
    );
    // Implicit config homes move with a warning, not a provider probe: the
    // later resume re-proves the conversation.
    assert!(
        stderr.contains("implicit or unclassified config homes"),
        "the implicit warning separates rename from resume: {stderr}"
    );
    assert!(!old_work.exists(), "the old work path is gone");
    assert!(new_work.is_dir(), "the new work path holds the move");
    // I6: the success path cleans the witness (a mutant deleting the cleanup
    // leaves it behind).
    assert!(
        !new_work.join(WITNESS_NAME).exists(),
        "the completed rename leaves no witness"
    );
    let status = git_in(&new_work, &["status", "--porcelain"]);
    assert!(
        !status.contains(WITNESS_NAME),
        "git status stays clean of the witness: {status}"
    );

    // The SAME files: device/inode and bytes for the work dir and markers.
    let after = capture_work_witness(&rig, new, &new_work, &rig.project, old);
    assert_eq!(
        (after.work_dev, after.work_ino),
        (before.work_dev, before.work_ino)
    );
    assert_eq!(after.markers, before.markers, "markers are the same files");
    assert_eq!(after.head, before.head, "HEAD survives");
    assert_eq!(
        after.status, before.status,
        "dirty/untracked/ignored state survives"
    );
    assert_eq!(after.uuid, before.uuid, "the UUID survives");
    assert!(
        porcelain_has(&after.porcelain, &new_work) && !porcelain_has(&after.porcelain, &old_work),
        "registration moved exactly once: {}",
        after.porcelain
    );
    assert_eq!(
        after.git_pointer, before.git_pointer,
        "the same admin, not a recreated worktree"
    );
    assert!(
        after.admin_gitdir.contains(&new_work.display().to_string())
            || std::fs::canonicalize(&new_work).is_ok_and(|canonical| {
                after
                    .admin_gitdir
                    .contains(&canonical.display().to_string())
            }),
        "the admin gitdir file follows the move: {}",
        after.admin_gitdir
    );
    let meta_after = rig.meta(new);
    assert!(
        meta_after.contains(&format!("work_dir={}", new_work.display()))
            && meta_after.contains(&format!("session={new}\n")),
        "{meta_after}"
    );
    let kept_before: Vec<&str> = meta_before
        .lines()
        .filter(|line| !line.starts_with("session=") && !line.starts_with("work_dir="))
        .collect();
    let kept_after: Vec<&str> = meta_after
        .lines()
        .filter(|line| !line.starts_with("session=") && !line.starts_with("work_dir="))
        .collect();
    assert_eq!(
        kept_after, kept_before,
        "every other meta row is byte-identical"
    );
    assert_eq!(
        std::fs::read(rig.dir(new).join("events.jsonl")).unwrap_or_default(),
        events_before,
        "the event log survives byte-identical"
    );

    // Production-launch resume reuses the moved worktree — address checks
    // alone (path/HEAD equality) never prove this; the witness does.
    let (code, stdout, stderr) = rig.launch(&[new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!("Resuming session {new}")),
        "{stdout}"
    );
    assert!(!stdout.contains("Creating git worktree"), "{stdout}");
    let resumed = capture_work_witness(&rig, new, &new_work, &rig.project, old);
    assert_eq!(
        (resumed.work_dev, resumed.work_ino),
        (before.work_dev, before.work_ino)
    );
    assert_eq!(
        resumed.markers, before.markers,
        "resume keeps the same files"
    );
    assert!(
        porcelain_has(&resumed.porcelain, &new_work),
        "{}",
        resumed.porcelain
    );

    // Private end stays coherent with the moved registration: with no origin
    // remote the worktree is committed and preserved (B3 durability), and the
    // teardown's worktrees/<name> containment accepts the moved address.
    let (code, stdout, stderr) = public(&rig, &["end", new, "-f", "--keep-history"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!("Directory preserved: {}", new_work.display())),
        "{stdout}"
    );
    assert!(
        new_work.is_dir()
            && porcelain_has(
                &git_in(&rig.project, &["worktree", "list", "--porcelain"]),
                &new_work
            ),
        "the moved worktree is preserved and still registered"
    );
    assert!(!rig.dir(new).exists(), "teardown removed the state");
}

/// A1: a stopped full-copy rename moves the managed copy as the same
/// directory (same device/inode, symlinks intact), preserves the recorded
/// quota pin (OFF stays OFF through rename and the later resume), and resumes
/// through the production launcher. Smallest defeating mutation: copy bytes
/// into fresh files instead of moving the directory (inode witness fails).
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one ordered copy/preserve/resume proof across launch, stop, rename and resume"
)]
fn a_stopped_full_rename_moves_the_managed_copy() {
    if skip() {
        return;
    }
    let rig = Rig::idle("stopped-full");
    assert!(
        std::fs::write(&rig.config, format!("{IDLE_CONFIG}quota = off\n")).is_ok(),
        "a quota-off idle config"
    );
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());

    let old = "sfullold";
    let new = "sfullnew";
    let (code, stdout, stderr) = rig.launch(&["--copy", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join(old);
    let new_work = rig.home.join("worktrees").join(new);
    assert!(
        rig.meta(old).contains("quota=off"),
        "the launch pinned quota off: {}",
        rig.meta(old)
    );

    let tag = std::process::id().to_string();
    assert!(std::fs::write(old_work.join("witness_untracked"), format!("u-{tag}\n")).is_ok());
    assert!(std::fs::write(old_work.join("f"), "dirty-copy\n").is_ok());
    std::os::unix::fs::symlink("f", old_work.join("witness_link")).expect("a witness link");
    let id_of =
        |path: &Path| std::fs::metadata(path).map_or((0, 0), |meta| (meta.dev(), meta.ino()));
    let work_id_before = id_of(&old_work);
    let untracked_before = (
        id_of(&old_work.join("witness_untracked")),
        std::fs::read(old_work.join("witness_untracked")).unwrap_or_default(),
    );

    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!(
            "Renamed '{old}' → '{new}' (stopped; managed work moved to '{}')",
            new_work.display()
        )),
        "{stdout}"
    );
    assert!(!old_work.exists(), "the old copy path is gone");
    // I6: the success path cleans the witness (a mutant deleting the cleanup
    // leaves it behind).
    assert!(
        !new_work.join(WITNESS_NAME).exists(),
        "the completed rename leaves no witness"
    );
    assert_eq!(
        id_of(&new_work),
        work_id_before,
        "the same directory, moved"
    );
    assert_eq!(
        (
            id_of(&new_work.join("witness_untracked")),
            std::fs::read(new_work.join("witness_untracked")).unwrap_or_default()
        ),
        untracked_before,
        "markers are the same files"
    );
    assert_eq!(
        std::fs::read(new_work.join("f")).unwrap_or_default(),
        b"dirty-copy\n",
        "dirty bytes survive"
    );
    assert_eq!(
        std::fs::read_link(new_work.join("witness_link")).unwrap_or_default(),
        PathBuf::from("f"),
        "the symlink survives with its target"
    );
    assert!(
        rig.meta(new).contains("quota=off"),
        "the quota pin survives the rename: {}",
        rig.meta(new)
    );
    let workspace = std::fs::read_to_string(rig.dir(new).join("workspace.md")).unwrap_or_default();
    assert!(
        !workspace.to_lowercase().contains("quota"),
        "OFF removes quota words from the republished manifest"
    );

    // Production-launch resume reuses the moved copy and keeps the pin.
    let (code, stdout, stderr) = rig.launch(&[new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!("Resuming session {new}")),
        "{stdout}"
    );
    assert!(!stdout.contains("Creating full copy"), "{stdout}");
    assert_eq!(
        id_of(&new_work),
        work_id_before,
        "resume keeps the same files"
    );
    assert!(
        rig.meta(new).contains("quota=off"),
        "ordinary resume keeps the rename-preserved pin: {}",
        rig.meta(new)
    );
}

/// Spawn `ae rename old new` with the crash seam armed and read stderr lines
/// on a thread. Returns the child and the line receiver; the caller waits for
/// the attestation, then kills or lets the ceiling expire.
#[allow(
    clippy::expect_used,
    reason = "fixture setup: a child that cannot start or pipe must fail loudly, like the #[test] caller it feeds"
)]
fn crash_child(
    rig: &Rig,
    old: &str,
    new: &str,
    boundary: &str,
) -> (OwnedChild, mpsc::Receiver<Option<String>>) {
    let mut command = ae();
    command
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.home)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env("AE_TEST_RENAME_CRASH_AT", boundary)
        .arg(ae::cli::RENAME)
        .arg(old)
        .arg(new);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|why| panic!("the ae binary should start: {why}"));
    let stderr = child.stderr.take().expect("piped stderr");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stderr);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => {
                    let _ = tx.send(None);
                    break;
                }
                Ok(_) => {
                    if tx.send(Some(line)).is_err() {
                        break;
                    }
                }
            }
        }
    });
    (child, rx)
}

/// Wait for the exact crash attestation, then SIGKILL the parked child.
/// Returns stderr through the attestation line. The kill models process death
/// past committed facts; elapsed time never selects an early cut.
#[allow(
    clippy::expect_used,
    reason = "fixture setup: a child that cannot be killed must fail loudly, like the #[test] caller it feeds"
)]
fn kill_at_boundary(rig: &Rig, old: &str, new: &str, boundary: &str) -> String {
    let (mut child, rx) = crash_child(rig, old, new, boundary);
    let wanted = format!("rename-crash-boundary: {boundary}\n");
    let mut captured = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Some(line)) => {
                captured.push_str(&line);
                if line == wanted {
                    break;
                }
            }
            Ok(None) => panic!("the child exited before attesting {boundary}: {captured}"),
            Err(_) => {
                assert!(
                    std::time::Instant::now() <= deadline,
                    "no attestation for {boundary} within 30s: {captured}"
                );
                assert!(
                    child.try_wait().is_ok_and(|exited| exited.is_none()),
                    "the child exited before attesting {boundary}: {captured}"
                );
            }
        }
    }
    child.kill().expect("the parked child dies on SIGKILL");
    let _ = child.wait();
    captured
}

/// Retry the same rename unarmed: the recorded transaction must converge to
/// the one stopped-state success line.
fn retry_rename(rig: &Rig, old: &str, new: &str) -> (String, String) {
    let (code, stdout, stderr) = public(rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!("Renamed '{old}' → '{new}' (stopped;")),
        "the retry converges: {stdout}"
    );
    (stdout, stderr)
}

/// Launch an idle local session and publicly stop it: the standard stopped
/// source every crash cut starts from.
fn stopped_local_source(tag: &str, old: &str) -> Rig {
    let rig = Rig::idle(tag);
    let (code, stdout, stderr) = rig.launch(&["--local", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    rig
}

/// A2: killing past the intent attestation leaves the durable intent and no
/// move; the retry converges. Smallest defeating mutation: publish the first
/// move before the intent (no recoverable record at the cut).
#[test]
fn crash_after_intent_recovers_from_the_durable_record() {
    if skip() {
        return;
    }
    let old = "cintold";
    let new = "cintnew";
    let rig = stopped_local_source("crash-intent", old);
    let uuid = rig
        .meta(old)
        .lines()
        .find_map(|line| line.strip_prefix("session_id="))
        .unwrap_or_default()
        .to_owned();

    kill_at_boundary(&rig, old, new, "after-intent");
    let intent = std::fs::read_to_string(
        rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent")),
    )
    .unwrap_or_default();
    assert!(intent.contains("phase=prepared"), "{intent}");
    assert!(intent.contains(&format!("session_id={uuid}")), "{intent}");
    assert!(rig.dir(old).is_dir(), "no state move yet");
    assert!(!rig.dir(new).exists(), "no state move yet");

    retry_rename(&rig, old, new);
    assert!(!rig.dir(old).exists());
    assert_eq!(
        rig.meta(new)
            .lines()
            .find_map(|line| line.strip_prefix("session_id="))
            .unwrap_or_default(),
        uuid
    );
}

/// A2: killing past the state-move attestation leaves the state moved with
/// the old meta rows; the retry publishes coherence without touching work.
/// Smallest defeating mutation: advance the phase before the directory lands.
#[test]
fn crash_after_state_move_recovers_coherence() {
    if skip() {
        return;
    }
    let old = "cstold";
    let new = "cstnew";
    let rig = stopped_local_source("crash-state", old);

    kill_at_boundary(&rig, old, new, "after-state-move");
    assert!(!rig.dir(old).exists(), "the state moved");
    assert!(rig.dir(new).is_dir(), "the state landed");
    let meta = rig.meta(new);
    assert!(
        meta.contains(&format!("session={old}\n")),
        "meta still old:\n{meta}"
    );
    let intent = std::fs::read_to_string(
        rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent")),
    )
    .unwrap_or_default();
    assert!(intent.contains("phase=state-moved"), "{intent}");

    retry_rename(&rig, old, new);
    assert!(rig.meta(new).contains(&format!("session={new}\n")));
}

/// A2: killing past the meta attestation leaves coherent meta with unchecked
/// assets; the retry finishes assets and the result. Smallest defeating
/// mutation: attest the meta cut before the replacement reads back.
#[test]
fn crash_after_meta_recovers_assets_and_result() {
    if skip() {
        return;
    }
    let old = "cmetaold";
    let new = "cmetanew";
    let rig = stopped_local_source("crash-meta", old);

    kill_at_boundary(&rig, old, new, "after-meta");
    let meta = rig.meta(new);
    assert!(
        meta.contains(&format!("session={new}\n")),
        "meta coherent:\n{meta}"
    );
    let intent = std::fs::read_to_string(
        rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent")),
    )
    .unwrap_or_default();
    assert!(intent.contains("phase=meta-published"), "{intent}");

    retry_rename(&rig, old, new);
    let workspace = std::fs::read_to_string(rig.dir(new).join("workspace.md")).unwrap_or_default();
    assert!(workspace.contains(new), "assets published on retry");
}

/// A2: killing past the assets attestation leaves everything but the result;
/// the retry publishes the result once. Smallest defeating mutation: append
/// the completion before the assets verify.
#[test]
fn crash_after_assets_recovers_only_the_result() {
    if skip() {
        return;
    }
    let old = "cassetsold";
    let new = "cassetsnew";
    let rig = stopped_local_source("crash-assets", old);

    kill_at_boundary(&rig, old, new, "after-assets");
    let intent = std::fs::read_to_string(
        rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent")),
    )
    .unwrap_or_default();
    assert!(intent.contains("phase=assets-published"), "{intent}");
    let workspace = std::fs::read_to_string(rig.dir(new).join("workspace.md")).unwrap_or_default();
    assert!(workspace.contains(new), "assets already published");

    retry_rename(&rig, old, new);
    let intent = std::fs::read_to_string(
        rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent")),
    )
    .unwrap_or_default();
    assert!(intent.contains("phase=complete"), "{intent}");
}

/// A2: killing past the result attestation leaves the durable completion;
/// the retry reads the same result and appends no duplicate. This is a
/// durability receipt, not a sixth recovery case. Smallest defeating
/// mutation: publish (or duplicate) the completion on retry.
#[test]
fn crash_after_result_is_durable_and_idempotent() {
    if skip() {
        return;
    }
    let old = "cresold";
    let new = "cresnew";
    let rig = stopped_local_source("crash-result", old);

    kill_at_boundary(&rig, old, new, "after-result");
    let intent_path = rig
        .home
        .join("sessions")
        .join(format!(".rename.{old}.{new}.intent"));
    let intent_body = std::fs::read_to_string(&intent_path).unwrap_or_default();
    assert!(intent_body.contains("phase=complete"), "{intent_body}");

    let (stdout, _) = retry_rename(&rig, old, new);
    assert_eq!(
        std::fs::read_to_string(&intent_path).unwrap_or_default(),
        intent_body,
        "the retry appends no duplicate result"
    );
    let (stdout2, _) = retry_rename(&rig, old, new);
    assert_eq!(stdout2, stdout, "completions read identical");
}

/// A2: killing past the work-move attestation leaves the managed work moved
/// with the state still old; the retry moves the state and converges.
/// Smallest defeating mutation: emit the work-move boundary before the
/// supported move reports completion.
#[test]
fn crash_after_work_move_recovers_state_and_meta() {
    if skip() {
        return;
    }
    let rig = Rig::idle("crash-work");
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);

    let old = "cworkold";
    let new = "cworknew";
    let (code, stdout, stderr) = rig.launch(&["--worktree", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join(old);
    let new_work = rig.home.join("worktrees").join(new);
    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, old, new, "after-work-move");
    assert!(!old_work.exists(), "the managed work moved");
    assert!(new_work.is_dir(), "the managed work landed");
    assert!(rig.dir(old).is_dir(), "the state has not moved yet");
    assert!(!rig.dir(new).exists(), "the state has not moved yet");
    let listed = git_in(&rig.project, &["worktree", "list", "--porcelain"]);
    assert!(
        porcelain_has(&listed, &new_work) && !porcelain_has(&listed, &old_work),
        "registration coherent at the cut: {listed}"
    );
    let intent = std::fs::read_to_string(
        rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent")),
    )
    .unwrap_or_default();
    assert!(intent.contains("phase=work-moved"), "{intent}");

    retry_rename(&rig, old, new);
    assert!(!rig.dir(old).exists());
    assert!(
        rig.meta(new)
            .contains(&format!("work_dir={}", new_work.display()))
    );
}

// NOTE (review I8): the former 60-second live-timeout proof lived here and
// passed (exit 1, exact diagnostic, byte-identical state, lock release); it
// now costs every gate ~62s, so the ceiling, the terminal branch, and the
// pass-through are proved deterministically at unit level while production
// keeps its real 60-second park.

/// Run one agent-addressed core subcommand (`ask`, `reply`) from `pane`:
/// the caller's tmux marker plus the session directory, as the helpers do.
fn agent_cmd(
    rig: &Rig,
    pane: &str,
    sub: &str,
    dir: &Path,
    tail: &[&str],
) -> (Option<i32>, String, String) {
    let mut args = vec![sub.to_owned(), dir.to_string_lossy().into_owned()];
    args.extend(tail.iter().map(|arg| (*arg).to_owned()));
    let out = ae()
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("TMUX", format!("{},0,0", rig.sock.display()))
        .env("TMUX_PANE", pane)
        .env("HOME", &rig.scratch)
        .env("TMUX_TMPDIR", &rig.scratch)
        .args(&args)
        .output()
        .unwrap_or_else(|why| panic!("the core command should run: {why}"));
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// One pane per slot for a production-launched session: `(slot, pane id)`.
fn slot_panes(rig: &Rig, session: &str) -> Vec<(String, String)> {
    let (_, listed) = rig.tmux(&[
        "list-panes",
        "-t",
        &format!("={session}"),
        "-F",
        "#{@ae_slot} #{pane_id}",
    ]);
    listed
        .lines()
        .filter_map(|line| {
            line.split_once(' ')
                .map(|(slot, pane)| (slot.to_owned(), pane.to_owned()))
        })
        .collect()
}

/// The pending ask/review ids in a session's event log.
fn pending_ids(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|line| {
            line.contains("\"action\":\"ask\"") || line.contains("\"action\":\"review\"")
        })
        .map(|line| {
            line.split("\"ref\":\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .unwrap_or_default()
                .to_owned()
        })
        .filter(|id| !id.is_empty())
        .collect()
}

/// A session's event log as a writer before session-id pins left it: every
/// `actor_session_id` / `target_session_id` member removed, so each request
/// is a LEGACY row a rename would strand.
fn legacy_ledger(dir: &Path) {
    let path = dir.join("events.jsonl");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    for key in ["actor_session_id", "target_session_id"] {
        let needle = format!(",\"{key}\":\"");
        while let Some(at) = text.find(&needle) {
            let value = at + needle.len();
            let end = text[value..]
                .find('"')
                .map_or(text.len(), |n| value + n + 1);
            text.replace_range(at..end, "");
        }
    }
    assert!(std::fs::write(&path, text).is_ok(), "legacy ledger");
}

/// A1: a pending same-session LEGACY request refuses the stopped rename before
/// any write, naming its id; the authorized close (reply) unblocks the retry.
/// The ask travels the production helper while live, then loses its
/// session-id pins: a pinned request survives a rename instead. Smallest
/// defeating mutation: skip the pending legacy guard.
#[test]
fn a_pending_same_session_request_refuses_the_stopped_rename() {
    if skip() {
        return;
    }
    let rig = Rig::new("pendsame", &["claude"], None);
    let config = format!(
        "[profiles]\nclaude = \"{}\"\n\n[roster]\nlead = claude\nworker = claude\n\n\
         [workspace]\nmain = lead\nworkers = worker\nlayout = vertical\nwatchdog = false\n",
        rig.bin.join("claude").display()
    );
    assert!(std::fs::write(&rig.config, config).is_ok());
    rig.without_chat();
    let (code, stdout, stderr) = rig.launch(&["psess"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let panes = slot_panes(&rig, "psess");
    let have = format!("a lead pane: {panes:?}");
    let lead = panes
        .iter()
        .find_map(|(slot, pane)| (slot == "main").then(|| pane.clone()))
        .expect(&have);
    let (code, stdout, stderr) = agent_cmd(
        &rig,
        &lead,
        ae::cli::ASK,
        &rig.dir("psess"),
        &["worker", "the", "pending", "question"],
    );
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let ids = pending_ids(&rig.dir("psess"));
    assert_eq!(ids.len(), 1, "one real pending ask");
    let id = ids[0].clone();

    let (code, stdout, stderr) = public(&rig, &["stop", "psess"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    legacy_ledger(&rig.dir("psess"));

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "psess", "pmoved"]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("pending request") && stderr.contains(&id),
        "the refusal names the stranded id: {stderr}"
    );
    assert!(stderr.contains("Nothing was renamed"), "{stderr}");
    assert!(
        !rig.home
            .join("sessions")
            .join(".rename.psess.pmoved.intent")
            .exists(),
        "the refusal precedes every write"
    );
    assert!(rig.dir("psess").is_dir() && !rig.dir("pmoved").exists());

    // The authorized remedy: resume, reply from the target seat, stop, retry.
    let (code, stdout, stderr) = rig.launch(&["psess"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let panes = slot_panes(&rig, "psess");
    let have = format!("a worker pane: {panes:?}");
    let worker = panes
        .iter()
        .find_map(|(slot, pane)| (slot == "worker.0").then(|| pane.clone()))
        .expect(&have);
    let (code, stdout, stderr) = agent_cmd(
        &rig,
        &worker,
        ae::cli::REPLY,
        &rig.dir("psess"),
        &["--as", "worker", &id, "done"],
    );
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "psess"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "psess", "pmoved"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("Renamed 'psess' → 'pmoved' (stopped;"),
        "{stdout}"
    );
}

/// A1: a pending cross-session LEGACY request refuses the rename of EITHER
/// participant — the peer ledger, not just the source, is read. Smallest
/// defeating mutation: check only the source ledger.
#[test]
fn a_pending_cross_session_request_refuses_either_rename() {
    if skip() {
        return;
    }
    let rig = Rig::new("pendcross", &["claude"], None);
    rig.without_chat();
    for session in ["pxa", "pxb"] {
        let (code, stdout, stderr) = rig.launch(&["--local", session]);
        assert_eq!(
            code,
            Some(0),
            "{session}: stdout: {stdout}\nstderr: {stderr}"
        );
    }
    let panes_a = slot_panes(&rig, "pxa");
    let have_a = format!("a lead pane in pxa: {panes_a:?}");
    let lead_a = panes_a
        .iter()
        .find_map(|(slot, pane)| (slot == "main").then(|| pane.clone()))
        .expect(&have_a);
    let (code, stdout, stderr) = agent_cmd(
        &rig,
        &lead_a,
        ae::cli::ASK,
        &rig.dir("pxa"),
        &["--cross-session", "@pxb:lead", "the", "cross", "question"],
    );
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let ids = pending_ids(&rig.dir("pxa"));
    assert_eq!(ids.len(), 1, "one real pending cross ask");
    let id = ids[0].clone();

    for session in ["pxa", "pxb"] {
        let (code, stdout, stderr) = public(&rig, &["stop", session]);
        assert_eq!(
            code,
            Some(0),
            "{session}: stdout: {stdout}\nstderr: {stderr}"
        );
        legacy_ledger(&rig.dir(session));
    }
    // The target side: its own log mirrors the pending request.
    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "pxb", "pxb2"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("pending request") && stderr.contains(&id),
        "the peer refusal names the id: {stderr}"
    );
    // The caller side: its own log holds the pending ask.
    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "pxa", "pxa2"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("pending request") && stderr.contains(&id),
        "the caller refusal names the id: {stderr}"
    );
    assert!(!rig.dir("pxa2").exists() && !rig.dir("pxb2").exists());
}

/// A2: unreadable peer evidence refuses the rename rather than inventing a
/// binding — even when the source log is clean. Smallest defeating mutation:
/// check only the source ledger (the corrupt peer goes unread).
#[test]
fn an_unreadable_peer_log_refuses_the_stopped_rename() {
    if skip() {
        return;
    }
    let rig = Rig::idle("unreadable-peer");
    for session in ["upmain", "uppeer"] {
        let (code, stdout, stderr) = rig.launch(&["--local", session]);
        assert_eq!(
            code,
            Some(0),
            "{session}: stdout: {stdout}\nstderr: {stderr}"
        );
    }
    for session in ["upmain", "uppeer"] {
        let (code, stdout, stderr) = public(&rig, &["stop", session]);
        assert_eq!(
            code,
            Some(0),
            "{session}: stdout: {stdout}\nstderr: {stderr}"
        );
    }
    // Corrupt the peer's ledger the only hermetic way: permissions the
    // existing reader errors on rather than skips.
    let peer_log = rig.dir("uppeer").join("events.jsonl");
    assert!(peer_log.is_file(), "the peer holds a ledger");
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert!(
            std::fs::set_permissions(&peer_log, std::fs::Permissions::from_mode(0o000)).is_ok()
        );
    }
    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "upmain", "upmoved"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("uppeer") && stderr.contains("Nothing was renamed"),
        "the refusal names the unreadable ledger: {stderr}"
    );
    assert!(
        !rig.dir("upmoved").exists(),
        "no write past corrupt evidence"
    );
    // Repair unblocks: the guard is evidence, not a latch.
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert!(
            std::fs::set_permissions(&peer_log, std::fs::Permissions::from_mode(0o644)).is_ok()
        );
    }
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "upmain", "upmoved"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
}

/// A2: a manifest the publisher cannot write fails the rename with the
/// proved retry — never success over an unpublished manifest. A chmod of the
/// old file alone cannot defeat the sibling-temp writer, so the receipt uses
/// an incompatible directory at the destination. Smallest defeating mutation:
/// discard the manifest publish error.
#[test]
fn a_stopped_manifest_failure_is_checked_and_retryable() {
    if skip() {
        return;
    }
    let old = "smanold";
    let new = "smannew";
    let rig = stopped_local_source("manifest-fail", old);
    assert!(std::fs::remove_file(rig.dir(old).join("workspace.md")).is_ok());
    assert!(std::fs::create_dir(rig.dir(old).join("workspace.md")).is_ok());

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("could not publish")
            && stderr.contains("workspace.md")
            && stderr.contains(&format!("ae rename {old} {new}")),
        "checked failure with the proved retry: {stderr}"
    );
    // Partial failure converges forward: intent at meta-published, the state
    // already moved (assets come after), the coherent meta naming the new
    // session intact.
    let intent = std::fs::read_to_string(
        rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent")),
    )
    .unwrap_or_default();
    assert!(intent.contains("phase=meta-published"), "{intent}");
    assert!(!rig.dir(old).exists() && rig.dir(new).is_dir());
    assert!(rig.meta(new).contains(&format!("session={new}\n")));

    // The blocker moved with the state directory; removing it unblocks.
    assert!(std::fs::remove_dir(rig.dir(new).join("workspace.md")).is_ok());
    retry_rename(&rig, old, new);
    let workspace = std::fs::read_to_string(rig.dir(new).join("workspace.md")).unwrap_or_default();
    assert!(workspace.contains(new));
}

/// A2: a locked managed worktree refuses before any write, with the unlock
/// remedy; unlocking unblocks the retry. Smallest defeating mutation: skip
/// the registration proof and let git fail mid-transaction.
#[test]
fn a_locked_worktree_refuses_before_side_effects() {
    if skip() {
        return;
    }
    let rig = Rig::idle("locked-wt");
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);

    let old = "slockold";
    let new = "slocknew";
    let (code, stdout, stderr) = rig.launch(&["--worktree", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join(old);
    git_in(
        &rig.project,
        &["worktree", "lock", &old_work.display().to_string()],
    );
    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("locked worktree") && stderr.contains("Nothing was renamed"),
        "{stderr}"
    );
    assert!(
        !rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent"))
            .exists(),
        "no intent past the refusal"
    );
    assert!(old_work.is_dir() && rig.dir(old).is_dir(), "zero mutation");

    git_in(
        &rig.project,
        &["worktree", "unlock", &old_work.display().to_string()],
    );
    retry_rename(&rig, old, new);
    assert!(!old_work.exists() && rig.home.join("worktrees").join(new).is_dir());
}

/// A1: occupied destinations refuse before writes — a live namesake on the
/// recorded server, and an occupant state directory alike. Smallest defeating
/// mutation: drop either destination check.
#[test]
fn occupied_destinations_refuse_before_writes() {
    if skip() {
        return;
    }
    let rig = Rig::idle("occupied-dest");
    for session in ["soccold", "soccbusy"] {
        let (code, stdout, stderr) = rig.launch(&["--local", session]);
        assert_eq!(
            code,
            Some(0),
            "{session}: stdout: {stdout}\nstderr: {stderr}"
        );
    }
    let (code, stdout, stderr) = public(&rig, &["stop", "soccold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "soccold", "soccbusy"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("already exists") && stderr.contains("Nothing was renamed"),
        "{stderr}"
    );

    assert!(std::fs::create_dir(rig.dir("soccplant")).is_ok());
    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "soccold", "soccplant"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("already exists") && stderr.contains("Nothing was renamed"),
        "{stderr}"
    );
    assert!(
        rig.dir("soccold").is_dir(),
        "the source survives both refusals"
    );
}

/// Pin an explicit config home and a probeable conversation through the
/// production meta publisher, then plant the tool-store transcript for the
/// OLD cwd only. Returns the home and id.
fn pin_explicit_home(rig: &Rig, session: &str, old_work: &Path) -> (PathBuf, String) {
    let home = rig.scratch.join("tool-home");
    assert!(std::fs::create_dir_all(home.join("projects")).is_ok());
    let id = "e795c9e9-1234-4890-abcd-ef0123456789".to_owned();
    let key = ae::carry::project_key(old_work);
    assert!(
        std::fs::create_dir_all(home.join("projects").join(&key)).is_ok()
            && std::fs::write(
                home.join("projects").join(&key).join(format!("{id}.jsonl")),
                "{}\n"
            )
            .is_ok()
    );
    assert!(
        ae::meta::rewrite(
            &rig.dir(session),
            "config_home.main",
            Some(&home.display().to_string())
        )
        .is_ok()
    );
    assert!(ae::meta::rewrite(&rig.dir(session), "config_home_base.main", None).is_ok());
    assert!(ae::meta::rewrite(&rig.dir(session), "harness_session.main", Some(&id)).is_ok());
    (home, id)
}

/// Plant the tool-store transcript for one cwd under an explicit home.
fn plant_transcript(home: &Path, cwd: &Path, id: &str) {
    let key = ae::carry::project_key(cwd);
    assert!(std::fs::create_dir_all(home.join("projects").join(&key)).is_ok());
    assert!(
        std::fs::write(
            home.join("projects").join(&key).join(format!("{id}.jsonl")),
            "{}\n"
        )
        .is_ok()
    );
}

/// A1: a Claude explicit home whose conversation ae resumes exactly at the
/// old cwd but not at the candidate one refuses before any write; proving
/// the candidate keeps the probe unblocks the retry. Smallest defeating
/// mutation: skip the explicit-home candidate probe.
#[test]
fn a_claude_explicit_home_fallback_refuses_and_its_proof_unblocks() {
    if skip() {
        return;
    }
    let rig = Rig::new("expclaude", &["claude"], None);
    let old = "sexpold";
    let new = "sexpnew";
    let (code, stdout, stderr) = rig.launch(&["--copy", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join(old);
    let new_work = rig.home.join("worktrees").join(new);
    let (home, id) = pin_explicit_home(&rig, old, &old_work);

    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("explicit config home")
            && stderr.contains(&id)
            && stderr.contains("Nothing was renamed"),
        "the refusal names the seat, store and conversation: {stderr}"
    );
    assert!(
        !rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent"))
            .exists(),
        "no intent past the refusal"
    );

    // Proving the candidate keeps exact resume unblocks the same rename.
    plant_transcript(&home, &new_work, &id);
    retry_rename(&rig, old, new);
}

/// A1: a Codex explicit home is never refused over a Claude-shaped store —
/// its dated-rollout probe is not cwd-keyed, so the move cannot newly break
/// ae-side exact resume. Smallest defeating mutation: apply the transcript
/// probe to every tool (this rename refuses).
#[test]
fn a_codex_explicit_home_moves_without_a_transcript_probe() {
    if skip() {
        return;
    }
    let rig = Rig::new("expcodex", &["codex"], None);
    let old = "scdxold";
    let new = "scdxnew";
    let (code, stdout, stderr) = rig.launch(&["--copy", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join(old);
    let (_home, _id) = pin_explicit_home(&rig, old, &old_work);

    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    // The Claude-shaped transcript exists for the old cwd only — and must
    // not matter to a Codex seat.
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!("Renamed '{old}' → '{new}' (stopped;")),
        "{stdout}"
    );
}

/// A1: an unclassifiable tool with an explicit home warns rather than
/// refuses — unknown provider behavior is a later resume concern, and the
/// later resume re-proves it. Smallest defeating mutation: refuse every
/// explicit home the probe cannot classify.
#[test]
fn an_unknown_tool_explicit_home_warns_and_moves() {
    if skip() {
        return;
    }
    let rig = Rig::idle("expunknown");
    let old = "sunkold";
    let new = "sunknew";
    let (code, stdout, stderr) = rig.launch(&["--copy", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join(old);
    let (_home, _id) = pin_explicit_home(&rig, old, &old_work);

    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!("Renamed '{old}' → '{new}' (stopped;")),
        "{stdout}"
    );
    assert!(
        stderr.contains("implicit or unclassified config homes"),
        "the unclassified home warns: {stderr}"
    );
}

/// A3: while a transaction is pending, launch/resume/end stand aside with
/// the proved retry instead of reading or mutating a mixed generation;
/// doctor reports the phase. The retry converges and the guards clear.
/// Smallest defeating mutation: drop the intent check from any one reader.
#[test]
fn readers_stand_aside_for_a_pending_transaction() {
    if skip() {
        return;
    }
    let old = "sblkold";
    let new = "sblknew";
    let rig = stopped_local_source("blocked-readers", old);
    kill_at_boundary(&rig, old, new, "after-intent");

    let retry = format!("ae rename {old} {new}");
    let (code, stdout, stderr) = rig.launch(&[new]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains(&retry), "resume stands aside: {stderr}");
    let (code, stdout, stderr) = rig.launch(&[old]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains(&retry), "relaunch stands aside: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["end", old, "-f", "--keep-history"]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.contains(&retry), "end stands aside: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["doctor"]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    let report = format!("{stdout}{stderr}");
    assert!(
        report.contains(&retry) && report.contains("prepared"),
        "doctor reports the pending phase: {report}"
    );

    retry_rename(&rig, old, new);
    let (code, stdout, stderr) = rig.launch(&[new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(&format!("Resuming session {new}")),
        "{stdout}"
    );
}

/// A3: after a stopped rename, the read-only fleet surface resolves the new
/// address — list shows it, archive preview renders it, doctor is clean —
/// and the old name resolves to nothing.
#[test]
fn renamed_surface_resolves_to_the_new_address() {
    if skip() {
        return;
    }
    let old = "srfold";
    let new = "srfnew";
    let rig = stopped_local_source("renamed-surface", old);
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = public(&rig, &["list"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains(new), "list shows the new name: {stdout}");
    assert!(
        !stdout.lines().any(|line| line.contains(old)),
        "list shows no old name: {stdout}"
    );

    let (code, stdout, stderr) = public(&rig, &["archive", "preview", new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains(new),
        "preview renders the new address: {stdout}"
    );

    let (code, _, stderr) = public(&rig, &["archive", "preview", old]);
    assert_eq!(code, Some(1), "the old address previews nothing: {stderr}");

    // Doctor is read-only over the new address: no pending-rename row once
    // the transaction completed (a fresh scratch rig fails unrelated
    // environment rows, so the assertion is scoped to rename rows).
    let (code, stdout, stderr) = public(&rig, &["doctor"]);
    let _ = code;
    let report = format!("{stdout}{stderr}");
    assert!(
        !report.contains("rename:"),
        "no pending rename rows: {report}"
    );
}

/// BLOCKER B1: the carrier must name the command's own pair. A valid C→D
/// payload under an A→B filename refuses before any of the three sessions is
/// touched — recovery under A/B locks must never mutate C/D. Smallest
/// defeating mutation: drop the filename/argv/payload equality.
#[test]
fn a_mismatched_carrier_refuses_before_touching_either_pair() {
    if skip() {
        return;
    }
    let rig = Rig::idle("mismatch-carrier");
    for session in ["mcA", "mcC", "mcD"] {
        let (code, stdout, stderr) = rig.launch(&["--local", session]);
        assert_eq!(
            code,
            Some(0),
            "{session}: stdout: {stdout}\nstderr: {stderr}"
        );
        let (code, stdout, stderr) = public(&rig, &["stop", session]);
        assert_eq!(
            code,
            Some(0),
            "{session}: stdout: {stdout}\nstderr: {stderr}"
        );
    }
    let row = |session: &str, key: &str| {
        rig.meta(session)
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .to_owned()
    };
    // A well-formed C→D carrier (C's own UUID, server, origin, work) filed
    // under the A→B filename: hostile input, valid signature, wrong scope.
    let carrier = format!(
        "rename_intent=1\nsession_id={}\nold=mcC\nnew=mcD\nmode=local\nold_work={work}\nnew_work={work}\norigin={work}\nserver_kind={kind}\nserver_value={value}\nphase=prepared\nwork_dev=0\nwork_ino=0\nadmin_dev=0\nadmin_ino=0\n",
        row("mcC", "session_id"),
        work = row("mcC", "work_dir"),
        kind = row("mcC", "tmux_server_kind"),
        value = row("mcC", "tmux_server"),
    );
    assert!(carrier.lines().count() == 15, "a parsable carrier");
    let carrier_path = rig.home.join("sessions").join(".rename.mcA.mcB.intent");
    assert!(std::fs::write(&carrier_path, &carrier).is_ok());
    let snapshot = |session: &str| {
        (
            rig.meta(session),
            std::fs::read(rig.dir(session).join("events.jsonl")).unwrap_or_default(),
        )
    };
    let (before_a, before_c, before_d) = (snapshot("mcA"), snapshot("mcC"), snapshot("mcD"));

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "mcA", "mcB"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("does not match its filename") && stderr.contains("Nothing was renamed"),
        "the correlation refusal: {stderr}"
    );
    assert_eq!(snapshot("mcA"), before_a, "A untouched");
    assert_eq!(snapshot("mcC"), before_c, "C untouched");
    assert_eq!(snapshot("mcD"), before_d, "D untouched");
    assert!(!rig.dir("mcB").exists(), "B never created");
    // The mismatch is damage everywhere, not just at the rename: every
    // lifecycle reader stands aside with the same named gap.
    let (code, _, stderr) = rig.launch(&["mcA"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("damaged rename carrier"), "{stderr}");
    let (code, _, stderr) = public(&rig, &["end", "mcA", "-f", "--keep-history"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("damaged rename carrier"), "{stderr}");
}

/// BLOCKER B2: recovery binds mode/origin/work to the located meta. A forged
/// full-mode carrier over a stopped LOCAL session refuses before either path
/// moves — the unrelated managed path stays, the local meta stays coherent.
/// Smallest defeating mutation: skip the payload binding.
#[test]
fn a_forged_mode_carrier_refuses_before_either_path_moves() {
    if skip() {
        return;
    }
    let rig = Rig::idle("forged-mode");
    let (code, stdout, stderr) = rig.launch(&["--local", "flocal"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    // An unrelated managed path the forged carrier points at. Its real
    // fingerprint goes into the carrier so the refusal comes from the mode
    // binding, not the witness shape.
    let stray = rig.home.join("worktrees").join("flocal");
    assert!(std::fs::create_dir_all(&stray).is_ok());
    assert!(std::fs::write(stray.join("unrelated"), "not this session\n").is_ok());
    let (stray_dev, stray_ino) = {
        let meta = std::fs::metadata(&stray).expect("the stray dir");
        (meta.dev(), meta.ino())
    };
    let row = |key: &str| {
        rig.meta("flocal")
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .to_owned()
    };
    let forged = format!(
        "rename_intent=1\nsession_id={}\nold=flocal\nnew=fnew\nmode=full\nold_work={}\nnew_work={}\norigin={}\nserver_kind={}\nserver_value={}\nphase=prepared\nwork_dev={stray_dev}\nwork_ino={stray_ino}\nadmin_dev=0\nadmin_ino=0\n",
        row("session_id"),
        stray.display(),
        rig.home.join("worktrees").join("fnew").display(),
        row("origin"),
        row("tmux_server_kind"),
        row("tmux_server"),
    );
    assert!(
        std::fs::write(
            rig.home.join("sessions").join(".rename.flocal.fnew.intent"),
            &forged
        )
        .is_ok()
    );
    let (code, stdout, stderr) = public(&rig, &["stop", "flocal"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let meta_before = rig.meta("flocal");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "flocal", "fnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("records mode 'local' but the transaction is 'full'"),
        "the binding refusal: {stderr}"
    );
    assert_eq!(
        std::fs::read(stray.join("unrelated")).unwrap_or_default(),
        b"not this session\n",
        "the unrelated path never moves"
    );
    assert!(!rig.home.join("worktrees").join("fnew").exists());
    assert_eq!(
        rig.meta("flocal"),
        meta_before,
        "the local meta stays coherent"
    );
    assert!(!rig.dir("fnew").exists(), "no state move");
}

/// BLOCKER B3: a damaged carrier blocks every reader with the named gap —
/// the rename itself, a launch of either named session, an end, and doctor —
/// instead of reading absence. Smallest defeating mutation: restore
/// ok().flatten (readers proceed over the mixed generation).
#[test]
fn a_damaged_carrier_blocks_every_reader() {
    if skip() {
        return;
    }
    let rig = Rig::idle("damaged-carrier");
    let (code, stdout, stderr) = rig.launch(&["--local", "dgA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "dgA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        std::fs::write(
            rig.home.join("sessions").join(".rename.dgA.dgB.intent"),
            "rename_intent=1\nthis line has no equals\n"
        )
        .is_ok()
    );

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "dgA", "dgB"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("not a valid rename intent"), "{stderr}");

    let (code, _, stderr) = rig.launch(&["dgA"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("damaged rename carrier"),
        "launch stands aside: {stderr}"
    );
    // The filename scope covers the far endpoint too: dgB was never created,
    // and a fresh launch must not materialize over the damage.
    let (code, _, stderr) = rig.launch(&["dgB"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("damaged rename carrier"),
        "far endpoint stands aside: {stderr}"
    );
    let (code, _, stderr) = public(&rig, &["end", "dgA", "-f", "--keep-history"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("damaged rename carrier"),
        "end stands aside: {stderr}"
    );
    let (code, stdout, stderr) = public(&rig, &["doctor"]);
    let _ = code;
    let report = format!("{stdout}{stderr}");
    assert!(
        report.contains("damaged rename carrier") && report.contains("dgA"),
        "doctor fails the damaged pair: {report}"
    );

    // Removing the damage unblocks: the block is evidence, not a latch.
    assert!(std::fs::remove_file(rig.home.join("sessions").join(".rename.dgA.dgB.intent")).is_ok());
    retry_rename(&rig, "dgA", "dgB");
}

/// BLOCKER B4: a prefix pair (pfoobar→pfoo) converges exact bytes end to
/// end — the manifest carries exact new lines, and a launch-shaped opencode
/// pair is republished to the exact new pointer. (Substring traps are pinned
/// at unit level; this proves the converged bytes.)
#[test]
fn a_prefix_rename_converges_exact_bytes() {
    if skip() {
        return;
    }
    let rig = Rig::idle("prefix-bytes");
    let (code, stdout, stderr) = rig.launch(&["--local", "pfoobar"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    // The seat classifies opencode by its recorded binary, so the planted
    // pair below is a required asset (not a stray) with a stale pointer.
    assert!(
        ae::meta::rewrite(
            &rig.dir("pfoobar"),
            "agent_bin.main",
            Some("/tmp/fake-bin/opencode")
        )
        .is_ok()
    );
    // A launch-shaped opencode pair pointing at the old address, plus a
    // stray pair no roster seat requires (removed, never verified).
    let old_ctx = format!("{}/opencode.main.md", rig.dir("pfoobar").display());
    assert!(
        std::fs::write(
            rig.dir("pfoobar").join("opencode.main.md"),
            "You are in an ae multi-agent workspace. Session: pfoobar. Directory: /proj.\n"
        )
        .is_ok()
    );
    assert!(
        std::fs::write(
            rig.dir("pfoobar").join("opencode.main.json"),
            format!("{{\"instructions\":[\"{old_ctx}\"]}}\n")
        )
        .is_ok()
    );
    assert!(
        std::fs::write(
            rig.dir("pfoobar").join("opencode.gone.md"),
            "orphaned generated context\n"
        )
        .is_ok()
    );
    let (code, stdout, stderr) = public(&rig, &["stop", "pfoobar"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "pfoobar", "pfoo"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let manifest =
        std::fs::read_to_string(rig.dir("pfoo").join("workspace.md")).unwrap_or_default();
    let lines: Vec<&str> = manifest.lines().collect();
    assert!(lines.contains(&"Session: pfoo"), "{manifest}");
    assert!(
        !lines.contains(&"Session: pfoobar"),
        "no stale session line: {manifest}"
    );
    assert!(
        manifest.contains(&format!("{}/send", rig.dir("pfoo").display())),
        "new helper address: {manifest}"
    );
    let new_ctx = format!("{}/opencode.main.md", rig.dir("pfoo").display());
    let json =
        std::fs::read_to_string(rig.dir("pfoo").join("opencode.main.json")).unwrap_or_default();
    assert!(
        json.contains(&format!("\"{new_ctx}\"")),
        "exact new pointer: {json}"
    );
    let md = std::fs::read_to_string(rig.dir("pfoo").join("opencode.main.md")).unwrap_or_default();
    assert!(md.contains("Session: pfoo."), "exact new sentence: {md}");
    assert!(
        !rig.dir("pfoo").join("opencode.gone.md").exists()
            && !rig.dir("pfoo").join("opencode.gone.json").exists(),
        "stray pairs are removed, never verified"
    );
}

/// IMPORTANT I7: a dangling helper link is repaired to the proven core, not
/// completed over. Smallest defeating mutation: type-only helper checks.
#[test]
fn a_dangling_helper_link_is_repaired_not_completed() {
    if skip() {
        return;
    }
    let rig = Rig::idle("dangling-helper");
    let (code, stdout, stderr) = rig.launch(&["--local", "dold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let pinned = std::fs::read_link(rig.dir("dold").join("ask")).unwrap_or_default();
    assert!(!pinned.as_os_str().is_empty(), "a recorded target");
    let (code, stdout, stderr) = public(&rig, &["stop", "dold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    // Never write through a helper path: remove, then plant the damage.
    assert!(std::fs::remove_file(rig.dir("dold").join("send")).is_ok());
    std::os::unix::fs::symlink("/nonexistent-core-under-test", rig.dir("dold").join("send"))
        .expect("a dangling link");
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "dold", "dnew"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        std::fs::read_link(rig.dir("dnew").join("send")).unwrap_or_default(),
        pinned,
        "repaired to the proven core"
    );
}

/// IMPORTANT I7: a repointed helper link — even at an existing binary — is
/// repaired to the proven core, not completed over. Smallest defeating
/// mutation: existence-only helper checks.
#[test]
fn a_repointed_helper_link_is_repaired_not_completed() {
    if skip() {
        return;
    }
    let rig = Rig::idle("repointed-helper");
    let (code, stdout, stderr) = rig.launch(&["--local", "rold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let pinned = std::fs::read_link(rig.dir("rold").join("ask")).unwrap_or_default();
    let (code, stdout, stderr) = public(&rig, &["stop", "rold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    assert!(std::fs::remove_file(rig.dir("rold").join("send")).is_ok());
    std::os::unix::fs::symlink("/bin/sh", rig.dir("rold").join("send")).expect("a repointed link");
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "rold", "rnew"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        std::fs::read_link(rig.dir("rnew").join("send")).unwrap_or_default(),
        pinned,
        "repaired to the proven core, not the planted binary"
    );
}

/// BLOCKER (r2-1): a carrier claiming phases its facts never reached
/// normalizes down instead of skipping into success. A local carrier at
/// assets-published with the state still home still moves everything; the
/// same-command retry then reads the durable result. Smallest defeating
/// mutation: trust the recorded phase as the skip boundary (the old address
/// stays put under a printed success).
#[test]
fn a_phase_ahead_carrier_reproves_instead_of_skipping() {
    if skip() {
        return;
    }
    let rig = Rig::idle("phase-ahead");
    let (code, stdout, stderr) = rig.launch(&["--local", "paold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "paold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let row = |key: &str| {
        rig.meta("paold")
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .to_owned()
    };
    // A well-formed carrier whose facts stop at prepared, but whose record
    // claims assets-published.
    let ahead = format!(
        "rename_intent=1\nsession_id={}\nold=paold\nnew=panew\nmode=local\nold_work={work}\nnew_work={work}\norigin={work}\nserver_kind={kind}\nserver_value={value}\nphase=assets-published\nwork_dev=0\nwork_ino=0\nadmin_dev=0\nadmin_ino=0\n",
        row("session_id"),
        work = row("work_dir"),
        kind = row("tmux_server_kind"),
        value = row("tmux_server"),
    );
    assert!(
        std::fs::write(
            rig.home.join("sessions").join(".rename.paold.panew.intent"),
            &ahead
        )
        .is_ok()
    );
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "paold", "panew"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("Renamed 'paold' → 'panew' (stopped;"),
        "{stdout}"
    );
    // Converged, not skipped: the old address is gone and the new meta is
    // coherent — a skip would have left the state home with old rows.
    assert!(!rig.dir("paold").exists(), "the state moved");
    assert!(rig.dir("panew").is_dir(), "the state landed");
    let meta = rig.meta("panew");
    assert!(meta.contains("session=panew\n"), "{meta}");
    let intent =
        std::fs::read_to_string(rig.home.join("sessions").join(".rename.paold.panew.intent"))
            .unwrap_or_default();
    assert!(intent.contains("phase=complete"), "{intent}");
}

/// BLOCKER (r2-1, managed): a work-moved claim with the work still home
/// still moves the work. Smallest defeating mutation: trust the recorded
/// phase (the meta would point at a nonexistent destination).
#[test]
fn a_phase_ahead_managed_carrier_still_moves_the_work() {
    if skip() {
        return;
    }
    let rig = Rig::idle("phase-ahead-managed");
    let (code, stdout, stderr) = rig.launch(&["--copy", "pmold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join("pmold");
    let new_work = rig.home.join("worktrees").join("pmnew");
    assert!(std::fs::write(old_work.join("marker"), "mine\n").is_ok());
    // A truthful identity witness with a lying phase: the attack is the
    // phase claim, not a forged fingerprint (fingerprints are public).
    let (work_dev, work_ino) = {
        let meta = std::fs::metadata(&old_work).expect("the work dir");
        (meta.dev(), meta.ino())
    };
    let row = |key: &str| {
        rig.meta("pmold")
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .to_owned()
    };
    let ahead = format!(
        "rename_intent=1\nsession_id={}\nold=pmold\nnew=pmnew\nmode=full\nold_work={}\nnew_work={}\norigin={}\nserver_kind={}\nserver_value={}\nphase=work-moved\nwork_dev={work_dev}\nwork_ino={work_ino}\nadmin_dev=0\nadmin_ino=0\n",
        row("session_id"),
        old_work.display(),
        new_work.display(),
        row("origin"),
        row("tmux_server_kind"),
        row("tmux_server"),
    );
    assert!(
        std::fs::write(
            rig.home.join("sessions").join(".rename.pmold.pmnew.intent"),
            &ahead
        )
        .is_ok()
    );
    let (code, stdout, stderr) = public(&rig, &["stop", "pmold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "pmold", "pmnew"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        std::fs::read(new_work.join("marker")).unwrap_or_default(),
        b"mine\n",
        "the work moved instead of being skipped"
    );
    assert!(!old_work.exists(), "the old path is gone");
    // I8: the legacy carrier converges and rests in its own v1 shape (F8:
    // advancing it never mints the row it never had).
    let resting = std::fs::read(rig.home.join("sessions").join(".rename.pmold.pmnew.intent"))
        .unwrap_or_default();
    let resting = String::from_utf8_lossy(&resting);
    assert!(
        resting.contains("rename_intent=1\n") && !resting.contains("work_nonce"),
        "the legacy carrier rests in its own v1 shape: {resting}"
    );
}

/// BLOCKER (r2-2): replacing the moved work after the cut refuses the retry
/// instead of binding the session to the replacement — before any state or
/// meta publication, with the planted entry preserved. Smallest defeating
/// mutation: path-only work verification.
#[test]
fn a_replaced_managed_work_refuses_the_retry() {
    if skip() {
        return;
    }
    let rig = Rig::idle("replaced-work");
    let old = "rtold";
    let new = "rtnew";
    let (code, stdout, stderr) = rig.launch(&["--copy", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let new_work = rig.home.join("worktrees").join(new);
    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, old, new, "after-work-move");
    // Swap the moved tree for a same-spelling replacement. The replacement is
    // built as a sibling while the original lives, so its identity provably
    // differs: two live directories under one parent, never one (dev, ino).
    // (#191: the (dev, ino) witness itself is recyclable on Linux once the
    // original is gone, so a remove-then-create plants no certain replacement.)
    let spare = rig.home.join("worktrees").join(format!("{new}-spare"));
    assert!(std::fs::create_dir_all(&spare).is_ok());
    assert!(std::fs::write(spare.join("replacement"), "not the session\n").is_ok());
    let moved = std::fs::metadata(&new_work).expect("the moved work stats");
    let replacement = std::fs::metadata(&spare).expect("the replacement stats");
    assert_eq!(moved.dev(), replacement.dev(), "same parent, same device");
    assert_ne!(
        moved.ino(),
        replacement.ino(),
        "the replacement is a distinct directory"
    );
    assert!(std::fs::remove_dir_all(&new_work).is_ok());
    assert!(std::fs::rename(&spare, &new_work).is_ok());

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("does not match the recorded identity")
            && stderr.contains("refusing to move an unproved directory"),
        "{stderr}"
    );
    assert!(
        !rig.dir(new).exists(),
        "no state publication past the refusal"
    );
    assert_eq!(
        std::fs::read(new_work.join("replacement")).unwrap_or_default(),
        b"not the session\n",
        "the planted entry is preserved"
    );
}

/// The rename identity witness file (#191): ae writes it into the managed work
/// root on the fresh path and re-proves it on every retry. Test-local spelling
/// (the product owns the real constant); b1 compiles against main, where no
/// witness exists yet.
const WITNESS_NAME: &str = ".ae-rename-witness";

/// Remove every child of `dir`, keeping the dir itself — and therefore its
/// `(device, inode)` — while its content becomes foreign. The deterministic
/// stand-in for Linux inode reuse: emptying keeps the dir inode on every
/// filesystem, so the retry observes exactly what a same-path recreation
/// observes there. `keep` names children (e.g. `.git`) that survive. Self-checks
/// the identity it preserves: the test would be vacuous otherwise.
#[allow(
    clippy::expect_used,
    reason = "fixture setup: a gutting that cannot read or remove must fail loudly, like the #[test] caller it feeds"
)]
fn gut_work_dir(dir: &Path, keep: &[&str]) {
    let before = std::fs::metadata(dir).expect("the work dir stats");
    let entries: Vec<_> = std::fs::read_dir(dir)
        .expect("read the work dir")
        .collect::<Result<_, _>>()
        .expect("read every child");
    for entry in entries {
        if keep.iter().any(|name| entry.file_name() == **name) {
            continue;
        }
        // DirEntry::file_type never follows: a symlink to a dir is not a dir.
        let kind = entry.file_type().expect("a child type");
        if kind.is_dir() {
            std::fs::remove_dir_all(entry.path()).expect("remove a child dir");
        } else {
            // Plain files, symlinks, FIFOs: remove_file takes the name itself.
            std::fs::remove_file(entry.path()).expect("remove a child");
        }
    }
    let after = std::fs::metadata(dir).expect("the gutted dir stats");
    assert_eq!(
        (before.dev(), before.ino()),
        (after.dev(), after.ino()),
        "emptying keeps the dir identity: this IS the reuse observation"
    );
}

/// The identity refusal every #191 retry pins: exit 1 naming the unproved
/// directory. Byte-identical to the pre-fix text (the fix adds a conjunct, not
/// a message).
fn assert_identity_refusal(code: Option<i32>, stderr: &str) {
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("does not match the recorded identity")
            && stderr.contains("refusing to move an unproved directory"),
        "{stderr}"
    );
}

/// A committed one-file origin for the #191 git tests.
fn committed_origin(rig: &Rig) {
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);
}

/// Launch a managed session and stop it: the stopped source every #191 test
/// starts from. Beside `stopped_local_source`, which covers local mode.
fn launch_and_stop(rig: &Rig, flag: &str, old: &str) {
    let (code, stdout, stderr) = rig.launch(&[flag, old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
}

/// No intent carrier past a refusal that fires before the publish.
fn assert_no_carrier(rig: &Rig, old: &str, new: &str) {
    assert!(
        !rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent"))
            .exists(),
        "no carrier past a pre-write refusal"
    );
}

/// #191 T1: gutting the moved work in place refuses the retry instead of
/// binding the replacement — same `(device, inode)` by construction, foreign
/// content. RED on main (it converges, exit 0); the nonce refuses after the fix.
#[test]
fn a_gutted_managed_work_refuses_the_retry() {
    if skip() {
        return;
    }
    let rig = Rig::idle("gutted-work");
    let old = "gwold";
    let new = "gwnew";
    launch_and_stop(&rig, "--copy", old);
    let new_work = rig.home.join("worktrees").join(new);

    kill_at_boundary(&rig, old, new, "after-work-move");
    gut_work_dir(&new_work, &[]);
    assert!(std::fs::write(new_work.join("replacement"), "not the session\n").is_ok());

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_identity_refusal(code, &stderr);
    assert!(
        !rig.dir(new).exists(),
        "no state publication past the refusal"
    );
    assert_eq!(
        std::fs::read(new_work.join("replacement")).unwrap_or_default(),
        b"not the session\n",
        "the planted entry is preserved"
    );
}

/// #191 T2: gutting the managed source in place refuses BEFORE the move — the
/// `do_work_move` pre-move re-proof sees the same `(device, inode)` with
/// foreign content. RED on main (it moves the gutted dir, exit 0).
#[test]
fn a_gutted_managed_source_refuses_before_the_move() {
    if skip() {
        return;
    }
    let rig = Rig::idle("gutted-source");
    let old = "gsold";
    let new = "gsnew";
    launch_and_stop(&rig, "--copy", old);
    let old_work = rig.home.join("worktrees").join(old);
    let new_work = rig.home.join("worktrees").join(new);

    kill_at_boundary(&rig, old, new, "after-intent");
    gut_work_dir(&old_work, &[]);
    assert!(std::fs::write(old_work.join("replacement"), "not the session\n").is_ok());

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_identity_refusal(code, &stderr);
    assert_eq!(
        std::fs::read(old_work.join("replacement")).unwrap_or_default(),
        b"not the session\n",
        "the source never moved"
    );
    assert!(!new_work.exists(), "no destination past a pre-move refusal");
    assert!(
        !rig.dir(new).exists(),
        "no state publication past the refusal"
    );
}

/// #191 T4: the witness alone decides — deleting ONLY it from a genuine moved
/// tree refuses the retry (fail-closed). RED on main (it converges: no witness
/// exists yet, so the deletion is a no-op).
#[test]
fn a_missing_witness_refuses_the_retry() {
    if skip() {
        return;
    }
    let rig = Rig::idle("missing-witness");
    let old = "mwold";
    let new = "mwnew";
    launch_and_stop(&rig, "--copy", old);
    let new_work = rig.home.join("worktrees").join(new);

    kill_at_boundary(&rig, old, new, "after-work-move");
    assert!(std::fs::write(new_work.join("marker"), "mine\n").is_ok());
    std::fs::remove_file(new_work.join(WITNESS_NAME)).expect("the fresh path writes the witness");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_identity_refusal(code, &stderr);
    assert!(
        !rig.dir(new).exists(),
        "no state publication past the refusal"
    );
    assert_eq!(
        std::fs::read(new_work.join("marker")).unwrap_or_default(),
        b"mine\n",
        "the rest of the tree is intact: only the witness is missing"
    );
}

/// #191 T5 (git): gutting the moved worktree in place refuses the retry. The
/// worktree-side `.git` pointer stays (I5: the realistic restored-link shape),
/// so the refusal attributes to the nonce leg alone. RED on main (exit 0).
#[test]
fn a_gutted_git_worktree_refuses_the_retry() {
    if skip() {
        return;
    }
    let rig = Rig::idle("gutted-git");
    committed_origin(&rig);

    let old = "gtold";
    let new = "gtnew";
    launch_and_stop(&rig, "--worktree", old);
    let new_work = rig.home.join("worktrees").join(new);

    kill_at_boundary(&rig, old, new, "after-work-move");
    gut_work_dir(&new_work, &[".git"]);
    assert!(std::fs::write(new_work.join("replacement"), "not the session\n").is_ok());
    let canonical_new = std::fs::canonicalize(&new_work).expect("canonical new work");
    let porcelain = git_in(&rig.project, &["worktree", "list", "--porcelain"]);
    let registered = porcelain
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .filter(|path| std::fs::canonicalize(path).is_ok_and(|listed| listed == canonical_new))
        .count();
    assert_eq!(
        registered, 1,
        "the gutted tree stays registered once: {porcelain}"
    );

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_identity_refusal(code, &stderr);
    assert!(
        !rig.dir(new).exists(),
        "no state publication past the refusal"
    );
    assert_eq!(
        std::fs::read(new_work.join("replacement")).unwrap_or_default(),
        b"not the session\n",
        "the planted entry is preserved"
    );
}

/// #191 T3 CONTROL (green on main and after the fix): foreign content with an
/// intact witness still converges — content is not the witness. Guards a future
/// content-hash "fix".
#[test]
fn foreign_content_with_an_intact_witness_still_converges() {
    if skip() {
        return;
    }
    let rig = Rig::idle("foreign-content");
    let old = "fcold";
    let new = "fcnew";
    launch_and_stop(&rig, "--copy", old);
    let new_work = rig.home.join("worktrees").join(new);

    kill_at_boundary(&rig, old, new, "after-work-move");
    assert!(std::fs::write(new_work.join("foreign"), "someone else\n").is_ok());

    retry_rename(&rig, old, new);
    assert_eq!(
        std::fs::read(new_work.join("foreign")).unwrap_or_default(),
        b"someone else\n",
        "the foreign file rides the converged move"
    );
}

/// #191 I2 (git): a completed rename leaves no witness behind — not even when
/// the completing drive died at `after-result`. Kill there: the witness is
/// still present (removal runs after the cut); the re-run converges AND cleans
/// it, so `git status` stays clean. RED on main (no witness is ever written).
#[test]
fn a_completed_rename_cleans_the_witness_on_rerun() {
    if skip() {
        return;
    }
    let rig = Rig::idle("completed-witness");
    committed_origin(&rig);

    let old = "cwold";
    let new = "cwnew";
    launch_and_stop(&rig, "--worktree", old);
    let new_work = rig.home.join("worktrees").join(new);

    kill_at_boundary(&rig, old, new, "after-result");
    assert!(
        new_work.join(WITNESS_NAME).is_file(),
        "the witness survives the parked completing drive"
    );

    retry_rename(&rig, old, new);
    assert!(
        !new_work.join(WITNESS_NAME).exists(),
        "the re-run of a completion cleans the witness"
    );
    let status = git_in(&new_work, &["status", "--porcelain"]);
    assert!(
        !status.contains(WITNESS_NAME),
        "git status stays clean of the witness: {status}"
    );
}

/// #191 I4 (git): a symlinked managed source refuses BEFORE any write — the
/// witness gate lstats `old_work` itself in preflight (rename.rs:1589 covers
/// every managed mode). Main's RED splits by environment: on Linux the intent
/// publishes first and the move refuses, so it is RED on "no carrier"; on mac
/// the symlinked TMPDIR makes registration miss first, so the RED is
/// message-only. Nothing is ever written through the link.
#[test]
fn a_symlinked_managed_source_refuses_before_any_write() {
    if skip() {
        return;
    }
    let rig = Rig::idle("linked-source");
    committed_origin(&rig);

    let old = "swold";
    let new = "swnew";
    launch_and_stop(&rig, "--worktree", old);
    let old_work = rig.home.join("worktrees").join(old);

    let target = rig.home.join("link-target");
    assert!(std::fs::create_dir_all(&target).is_ok());
    assert!(std::fs::write(target.join("marker"), "mine\n").is_ok());
    assert!(std::fs::remove_dir_all(&old_work).is_ok());
    std::os::unix::fs::symlink(&target, &old_work).expect("a symlinked source");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("symlink"), "{stderr}");
    assert_no_carrier(&rig, old, new);
    assert!(
        !target.join(WITNESS_NAME).exists(),
        "nothing written through the link"
    );
    assert_eq!(
        std::fs::read(target.join("marker")).unwrap_or_default(),
        b"mine\n",
        "the link target is untouched"
    );
}

/// #191 I7 (full): a read-only managed copy refuses the rename with a named
/// remedy — the witness cannot be written. NEW user-visible refusal. RED on
/// main (it renames: nothing needs the write there).
#[test]
fn a_read_only_managed_copy_refuses_the_rename() {
    if skip() {
        return;
    }
    let rig = Rig::idle("read-only");
    let old = "roold";
    let new = "ronew";
    launch_and_stop(&rig, "--copy", old);
    let old_work = rig.home.join("worktrees").join(old);

    assert!(std::fs::write(old_work.join("marker"), "mine\n").is_ok());
    let mut perms = std::fs::metadata(&old_work)
        .expect("the source stats")
        .permissions();
    perms.set_mode(0o555);
    std::fs::set_permissions(&old_work, perms).expect("a read-only source");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, old, new]);
    // Restore before any assert: a 0555 root would leak the scratch (the
    // reaper cannot unlink children inside it). Suite idiom.
    let mut perms = std::fs::metadata(&old_work)
        .expect("the refused root stats")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&old_work, perms).expect("the root back to 0755");
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("witness") && stderr.contains("make the directory writable and retry"),
        "{stderr}"
    );
    assert_no_carrier(&rig, old, new);
    assert!(
        !old_work.join(WITNESS_NAME).exists(),
        "no witness in a directory that refuses the write"
    );
    assert_eq!(
        std::fs::read(old_work.join("marker")).unwrap_or_default(),
        b"mine\n",
        "the refused root is untouched"
    );
}

/// BLOCKER (r2-2): a dangling symlink at the managed destination refuses
/// before any write — it is an occupant entry, and `rename(2)` would
/// overwrite it. The link itself is preserved.
#[test]
fn a_dangling_destination_symlink_refuses_before_writes() {
    if skip() {
        return;
    }
    let rig = Rig::idle("dangling-dest");
    let (code, stdout, stderr) = rig.launch(&["--copy", "ddold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "ddold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let dest = rig.home.join("worktrees").join("ddnew");
    std::os::unix::fs::symlink("/nonexistent-target-under-test", &dest)
        .expect("a dangling destination link");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "ddold", "ddnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("is a symlink") && stderr.contains("Nothing was renamed"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read_link(&dest).unwrap_or_default(),
        PathBuf::from("/nonexistent-target-under-test"),
        "the planted link is preserved"
    );
    assert!(
        !rig.home
            .join("sessions")
            .join(".rename.ddold.ddnew.intent")
            .exists(),
        "no intent past the refusal"
    );
}

/// IMPORTANT (r2-4): 128-byte legal names hash the carrier instead of
/// overflowing the directory entry; the rename still converges and no
/// overlong file appears. Smallest defeating mutation: literal filenames
/// for every pair (publication fails past `NAME_MAX`).
#[test]
fn max_length_names_hash_the_carrier() {
    if skip() {
        return;
    }
    let rig = Rig::idle("max-names");
    let old: String = std::iter::repeat_n('o', 128).collect();
    let new: String = std::iter::repeat_n('n', 128).collect();
    let (code, stdout, stderr) = rig.launch(&["--local", &old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", &old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, &old, &new]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let mut carriers = Vec::new();
    for entry in std::fs::read_dir(rig.home.join("sessions")).unwrap_or_else(|_| panic!("sessions"))
    {
        let path = entry.unwrap_or_else(|_| panic!("entry")).path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(".rename."))
        {
            carriers.push(path);
        }
    }
    assert_eq!(carriers.len(), 1, "{carriers:?}");
    let name = carriers[0]
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    assert!(
        name.len() < 200 && name.ends_with(".intent"),
        "a bounded digest carrier, not a 272-byte literal: {name}"
    );
    assert!(rig.meta(&new).contains(&format!("session={new}\n")));
}

/// IMPORTANT (r2-4): same-pair reuse by a fresh UUID rotates the old result
/// aside byte-identical and starts a new transaction instead of refusing on
/// the stale completion.
#[test]
fn same_pair_reuse_rotates_the_old_result() {
    if skip() {
        return;
    }
    let rig = Rig::idle("pair-reuse");
    let (code, stdout, stderr) = rig.launch(&["--local", "rsA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "rsA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "rsA", "rsB"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let first_uuid = rig
        .meta("rsB")
        .lines()
        .find_map(|line| line.strip_prefix("session_id="))
        .unwrap_or_default()
        .to_owned();
    let first_intent =
        std::fs::read(rig.home.join("sessions").join(".rename.rsA.rsB.intent")).unwrap_or_default();

    let (code, stdout, stderr) = public(&rig, &["end", "rsB", "-f", "--keep-history"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = rig.launch(&["--local", "rsA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let second_uuid = rig
        .meta("rsA")
        .lines()
        .find_map(|line| line.strip_prefix("session_id="))
        .unwrap_or_default()
        .to_owned();
    assert_ne!(second_uuid, first_uuid, "a fresh incarnation");

    let (code, stdout, stderr) = public(&rig, &["stop", "rsA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "rsA", "rsB"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("Renamed 'rsA' → 'rsB' (stopped;"),
        "{stdout}"
    );
    // The old result survives byte-identical under history; the live carrier
    // carries the fresh UUID to completion.
    let rotated = rig
        .home
        .join("sessions")
        .join(".rename.rsA.rsB.intent.complete");
    assert_eq!(
        std::fs::read(&rotated).unwrap_or_default(),
        first_intent,
        "the old result is preserved, not overwritten"
    );
    assert_eq!(
        rig.meta("rsB")
            .lines()
            .find_map(|line| line.strip_prefix("session_id="))
            .unwrap_or_default(),
        second_uuid
    );
}

/// IMPORTANT (r2-5): an unrelated malformed carrier never blocks a fresh
/// pair — filename relevance filters before any read — while the exact pair
/// still refuses. Smallest defeating mutation: parse every carrier before
/// filtering by filename.
#[test]
fn an_unrelated_damaged_carrier_never_blocks_a_fresh_pair() {
    if skip() {
        return;
    }
    let rig = Rig::idle("unrelated-damage");
    let (code, stdout, stderr) = rig.launch(&["--local", "uxA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "uxA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        std::fs::write(
            rig.home.join("sessions").join(".rename.uxC.uxD.intent"),
            "rename_intent=1\nthis line has no equals\n"
        )
        .is_ok()
    );
    // The fresh pair converges despite the unrelated damage...
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "uxA", "uxB"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    // ...while the damaged pair itself is still reported globally.
    let (code, stdout, stderr) = public(&rig, &["doctor"]);
    let _ = code;
    let report = format!("{stdout}{stderr}");
    assert!(
        report.contains("damaged rename carrier") && report.contains("uxC"),
        "{report}"
    );
}

/// IMPORTANT (r2-8): `list` surfaces a pending transaction on stderr with
/// its phase and retry instead of reading as settled. Smallest defeating
/// mutation: drop the pending warning from the list dispatch.
#[test]
fn list_surfaces_a_pending_transaction() {
    if skip() {
        return;
    }
    let rig = Rig::idle("list-pending");
    let (code, stdout, stderr) = rig.launch(&["--local", "lpA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "lpA"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    kill_at_boundary(&rig, "lpA", "lpB", "after-intent");

    let (code, stdout, stderr) = public(&rig, &["list"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("rename 'lpA' → 'lpB' is in progress at phase 'prepared'")
            && stderr.contains("ae rename lpA lpB"),
        "the pending state reads on stderr, not as a normal row: {stderr}"
    );
    retry_rename(&rig, "lpA", "lpB");
    let (code, stdout, stderr) = public(&rig, &["list"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        !stderr.contains("in progress"),
        "the warning clears with the transaction: {stdout}{stderr}"
    );
}

/// IMPORTANT (r2-7): an opencode seat with no generated pair forces
/// republication — absence is never ready. Required pairs derive from the
/// seat tool, not from whatever files happen to be present. Smallest
/// defeating mutation: presence-based opencode checks (the pair stays
/// missing).
#[test]
fn a_missing_opencode_pair_is_generated_not_skipped() {
    if skip() {
        return;
    }
    let rig = Rig::idle("opencode-required");
    let (code, stdout, stderr) = rig.launch(&["--local", "oqold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    // The idle seat runs `sleep`, but the recorded binary is what classifies
    // the seat: point it at an opencode binary name.
    assert!(
        ae::meta::rewrite(
            &rig.dir("oqold"),
            "agent_bin.main",
            Some("/tmp/fake-bin/opencode")
        )
        .is_ok()
    );
    let (code, stdout, stderr) = public(&rig, &["stop", "oqold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "oqold", "oqnew"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let new_ctx = format!("{}/opencode.main.md", rig.dir("oqnew").display());
    assert_eq!(
        std::fs::read_to_string(rig.dir("oqnew").join("opencode.main.json")).unwrap_or_default(),
        format!("{{\"instructions\":[\"{new_ctx}\"]}}\n"),
        "the required pair is generated byte-exact"
    );
    assert!(
        std::fs::read_to_string(rig.dir("oqnew").join("opencode.main.md"))
            .unwrap_or_default()
            .contains("Session: oqnew."),
        "with the new session sentence"
    );
}

/// BLOCKER (r4-B1): a carrier whose witness does not describe the directory
/// standing at the old address refuses BEFORE the move — a forged or stale
/// fingerprint never strands real work. Smallest defeating mutation: move
/// first, verify after (the old path is gone under a failure).
#[test]
fn a_mismatched_witness_refuses_before_the_move() {
    if skip() {
        return;
    }
    let rig = Rig::idle("witness-mismatch");
    let (code, stdout, stderr) = rig.launch(&["--copy", "wmold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join("wmold");
    assert!(std::fs::write(old_work.join("marker"), "mine\n").is_ok());
    let row = |key: &str| {
        rig.meta("wmold")
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .to_owned()
    };
    // Shape-valid carrier (full with a work witness) naming a fingerprint
    // no directory here has.
    let forged = format!(
        "rename_intent=1\nsession_id={}\nold=wmold\nnew=wmnew\nmode=full\nold_work={}\nnew_work={}\norigin={}\nserver_kind={}\nserver_value={}\nphase=prepared\nwork_dev=4242\nwork_ino=4242\nadmin_dev=0\nadmin_ino=0\n",
        row("session_id"),
        old_work.display(),
        rig.home.join("worktrees").join("wmnew").display(),
        row("origin"),
        row("tmux_server_kind"),
        row("tmux_server"),
    );
    assert!(
        std::fs::write(
            rig.home.join("sessions").join(".rename.wmold.wmnew.intent"),
            &forged
        )
        .is_ok()
    );
    let (code, stdout, stderr) = public(&rig, &["stop", "wmold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "wmold", "wmnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("does not match the recorded identity")
            && stderr.contains("refusing to move an unproved directory"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read(old_work.join("marker")).unwrap_or_default(),
        b"mine\n",
        "the old path is intact"
    );
    assert!(
        !rig.home.join("worktrees").join("wmnew").exists(),
        "no destination appears"
    );
    assert!(!rig.dir("wmnew").exists(), "no state move");
}

/// BLOCKER (r4-B1, git): a carrier whose admin fingerprint does not describe
/// the registered worktree refuses BEFORE the move. Smallest defeating
/// mutation: move first, verify after.
#[test]
fn a_mismatched_admin_witness_refuses_before_the_move() {
    if skip() {
        return;
    }
    let rig = Rig::idle("admin-mismatch");
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);
    let (code, stdout, stderr) = rig.launch(&["--worktree", "waold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join("waold");
    let row = |key: &str| {
        rig.meta("waold")
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .to_owned()
    };
    let (work_dev, work_ino) = {
        let meta = std::fs::metadata(&old_work).expect("the work dir");
        (meta.dev(), meta.ino())
    };
    // True work witness, foreign admin witness: the move must still refuse.
    let forged = format!(
        "rename_intent=1\nsession_id={}\nold=waold\nnew=wanew\nmode=git\nold_work={}\nnew_work={}\norigin={}\nserver_kind={}\nserver_value={}\nphase=prepared\nwork_dev={work_dev}\nwork_ino={work_ino}\nadmin_dev=4242\nadmin_ino=4242\n",
        row("session_id"),
        old_work.display(),
        rig.home.join("worktrees").join("wanew").display(),
        row("origin"),
        row("tmux_server_kind"),
        row("tmux_server"),
    );
    assert!(
        std::fs::write(
            rig.home.join("sessions").join(".rename.waold.wanew.intent"),
            &forged
        )
        .is_ok()
    );
    let (code, stdout, stderr) = public(&rig, &["stop", "waold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "waold", "wanew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("does not match the recorded identity")
            && stderr.contains("refusing to move an unproved worktree"),
        "{stderr}"
    );
    assert!(old_work.is_dir(), "the old path is intact");
    assert!(
        !rig.home.join("worktrees").join("wanew").exists(),
        "no destination appears"
    );
    assert!(!rig.dir("wanew").exists(), "no state move");
}

/// A stopped `--worktree` source whose admin id git SUFFIXED: a same-basename
/// worktree exists before the launch, so the session owns `<old>1` while the
/// leaf names the foreign `<old>`. Both admin dirs stay live, so their
/// (device, inode) provably differ on every filesystem.
fn suffixed_git_source(tag: &str, old: &str) -> Rig {
    let rig = Rig::idle(tag);
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);
    git_in(
        &rig.project,
        &[
            "worktree",
            "add",
            "--detach",
            &format!("other/{old}"),
            "HEAD",
        ],
    );
    let (code, stdout, stderr) = rig.launch(&["--worktree", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", old]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    rig
}

/// One `u64` row out of a rename intent document.
fn intent_row(intent: &str, key: &str) -> u64 {
    intent
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{key}=")))
        .unwrap_or_default()
        .parse()
        .unwrap_or_default()
}

/// #196 T1: the plan-time fingerprint names the session's OWN admin dir, not
/// the foreign one the leaf spells when git suffixed the id. Smallest
/// defeating mutation: derive the admin dir from the leaf.
#[test]
fn a_suffixed_rename_fingerprints_its_own_admin_dir() {
    if skip() {
        return;
    }
    let old = "s1old";
    let new = "s1new";
    let rig = suffixed_git_source("suffixed-own", old);
    let admins = rig.project.join(".git").join("worktrees");
    let own = admins.join(format!("{old}1"));
    let foreign = admins.join(old);
    assert!(own.is_dir() && foreign.is_dir(), "the id is suffixed");

    kill_at_boundary(&rig, old, new, "after-intent");
    let intent = std::fs::read_to_string(
        rig.home
            .join("sessions")
            .join(format!(".rename.{old}.{new}.intent")),
    )
    .unwrap_or_default();
    let recorded = (
        intent_row(&intent, "admin_dev"),
        intent_row(&intent, "admin_ino"),
    );
    let id_of = |dir: &std::path::Path| {
        let meta = std::fs::metadata(dir).expect("a live admin dir");
        (meta.dev(), meta.ino())
    };
    assert_ne!(id_of(&own), id_of(&foreign), "both admin dirs are live");
    assert_eq!(
        recorded,
        id_of(&own),
        "the intent fingerprints the own admin dir: {intent}"
    );
}

/// #196 T2: removing the FOREIGN same-basename worktree between intent and
/// retry does not refuse the healthy pre-move retry. Smallest defeating
/// mutation: derive the admin dir from the leaf.
#[test]
fn a_suffixed_rename_retries_past_a_removed_foreign_worktree() {
    if skip() {
        return;
    }
    let old = "s2old";
    let new = "s2new";
    let rig = suffixed_git_source("suffixed-retry", old);

    kill_at_boundary(&rig, old, new, "after-intent");
    git_in(
        &rig.project,
        &["worktree", "remove", "--force", &format!("other/{old}")],
    );
    retry_rename(&rig, old, new);
}

/// #196 T3: the post-move leg re-proves the own admin dir through the new
/// work address, so a foreign removal past the move does not refuse the
/// retry either. Smallest defeating mutation: derive the admin dir from the
/// leaf at the post-move site.
#[test]
fn a_suffixed_rename_retries_past_a_removed_foreign_worktree_after_the_move() {
    if skip() {
        return;
    }
    let old = "s3old";
    let new = "s3new";
    let rig = suffixed_git_source("suffixed-moved", old);

    kill_at_boundary(&rig, old, new, "after-work-move");
    git_in(
        &rig.project,
        &["worktree", "remove", "--force", &format!("other/{old}")],
    );
    retry_rename(&rig, old, new);
}

/// Rewrite one `u64` row of a rename intent document.
fn rewrite_intent_row(intent: &str, key: &str, value: u64) -> String {
    intent
        .lines()
        .map(|line| {
            if line.starts_with(&format!("{key}=")) {
                format!("{key}={value}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// #196 I5: a repo-selecting `GIT_DIR` in the environment is ignored — the
/// plan-time fingerprint reads the `-C` repository, the rename succeeds, and
/// the foreign repo is untouched. Smallest defeating mutation: let the caller
/// environment reach the query.
#[test]
fn a_git_dir_env_cannot_smuggle_a_foreign_git_dir_into_the_fingerprint() {
    if skip() {
        return;
    }
    let rig = Rig::idle("gitdir-env");
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);
    let (code, stdout, stderr) = rig.launch(&["--worktree", "gdold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join("gdold");
    let new_work = rig.home.join("worktrees").join("gdnew");
    let (code, stdout, stderr) = public(&rig, &["stop", "gdold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    // A truly foreign repo the smuggled `GIT_DIR` names.
    let foreign = rig.scratch.join("foreign");
    assert!(
        std::fs::create_dir_all(&foreign).is_ok(),
        "a foreign repo dir"
    );
    git_in(&foreign, &["init", "-q"]);
    git_in(&foreign, &["config", "user.email", "t@t"]);
    git_in(&foreign, &["config", "user.name", "t"]);
    assert!(std::fs::write(foreign.join("f"), "foreign\n").is_ok());
    git_in(&foreign, &["add", "-A"]);
    git_in(&foreign, &["commit", "-qm", "base"]);
    let foreign_head = git_in(&foreign, &["rev-parse", "HEAD"]);
    let foreign_list = git_in(&foreign, &["worktree", "list", "--porcelain"]);

    let out = ae()
        .env("HOME", &rig.scratch)
        .env("AE_HOME", &rig.home)
        .env("TMUX_TMPDIR", &rig.scratch)
        .env("GIT_DIR", foreign.join(".git"))
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .args([ae::cli::RENAME, "gdold", "gdnew"])
        .output()
        .unwrap_or_else(|why| panic!("the rename should run: {why}"));
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(!old_work.exists(), "the old work path is gone");
    assert!(new_work.is_dir(), "the new work path holds the move");
    assert!(rig.dir("gdnew").exists(), "the state moved");
    let porcelain = git_in(&rig.project, &["worktree", "list", "--porcelain"]);
    assert!(
        !porcelain_has(&porcelain, &old_work) && porcelain_has(&porcelain, &new_work),
        "new registered, old gone: {porcelain}"
    );
    assert_eq!(
        git_in(&foreign, &["rev-parse", "HEAD"]),
        foreign_head,
        "the foreign HEAD is untouched"
    );
    assert_eq!(
        git_in(&foreign, &["worktree", "list", "--porcelain"]),
        foreign_list,
        "the foreign registration is untouched"
    );
}

/// #196 I6: the POST-move leg discriminates — a carrier whose admin
/// fingerprint no longer describes the moved worktree refuses the retry.
/// Smallest defeating mutation: `admin_holds -> true` at the post-move site.
#[test]
fn a_post_move_admin_mismatch_refuses_the_retry() {
    if skip() {
        return;
    }
    let rig = Rig::idle("admin-postmove");
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);
    let (code, stdout, stderr) = rig.launch(&["--worktree", "apold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "apold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, "apold", "apnew", "after-work-move");
    let intent_path = rig.home.join("sessions").join(".rename.apold.apnew.intent");
    let intent = std::fs::read_to_string(&intent_path).unwrap_or_default();
    let real = intent_row(&intent, "admin_ino");
    assert!(real != 0, "the carrier records a whole admin witness");
    assert!(
        std::fs::write(
            &intent_path,
            rewrite_intent_row(&intent, "admin_ino", real + 1)
        )
        .is_ok()
    );

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "apold", "apnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("does not match the recorded identity"),
        "{stderr}"
    );
    assert!(!rig.dir("apnew").exists(), "no state move past the refusal");
}

/// #196 I7: a .175-shaped carrier — own nonce and witness, FOREIGN admin
/// recording — still converges. Built from a real suffixed run, so the
/// bytes are exactly what the old core published. Not RED on main (main
/// converges here too); it kills a mutant dropping the legacy arm.
#[test]
fn a_legacy_suffixed_carrier_converges() {
    if skip() {
        return;
    }
    let old = "s4old";
    let new = "s4new";
    let rig = suffixed_git_source("suffixed-legacy", old);

    kill_at_boundary(&rig, old, new, "after-intent");
    let intent_path = rig
        .home
        .join("sessions")
        .join(format!(".rename.{old}.{new}.intent"));
    let intent = std::fs::read_to_string(&intent_path).unwrap_or_default();
    let foreign = std::fs::metadata(rig.project.join(".git").join("worktrees").join(old))
        .expect("the live foreign admin dir");
    let backdated = rewrite_intent_row(&intent, "admin_dev", foreign.dev());
    let backdated = rewrite_intent_row(&backdated, "admin_ino", foreign.ino());
    assert!(std::fs::write(&intent_path, &backdated).is_ok());
    retry_rename(&rig, old, new);
}

/// Sweep ADD: a link planted at the new state address during the cut refuses
/// the retry — at the under-lock recheck — before `rename(2)` can overwrite
/// the unowned entry. The link and the old state are preserved. Smallest
/// defeating mutation: follow links at the destination (the link is
/// replaced). (`do_state_move` carries the same guard for the residual race
/// past the recheck; pinned at unit level.)
#[test]
fn a_planted_state_link_refuses_the_retry() {
    if skip() {
        return;
    }
    let rig = Rig::idle("planted-state-link");
    let (code, stdout, stderr) = rig.launch(&["--local", "psold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "psold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, "psold", "psnew", "after-intent");
    std::os::unix::fs::symlink("/nonexistent-target-under-test", rig.dir("psnew"))
        .expect("a planted destination link");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "psold", "psnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("is a symlink"), "{stderr}");
    assert_eq!(
        std::fs::read_link(rig.dir("psnew")).unwrap_or_default(),
        PathBuf::from("/nonexistent-target-under-test"),
        "the planted link is preserved"
    );
    assert!(rig.dir("psold").is_dir(), "the old state is intact");
}

/// Sweep: recovery re-takes the strict absence proof — an unreachable
/// recorded server at retry refuses over unknown liveness instead of
/// converging blind. Smallest defeating mutation: skip the absence
/// re-proof (the retry converges).
#[test]
fn a_retry_over_an_unreachable_server_refuses_unknown_liveness() {
    if skip() {
        return;
    }
    let rig = Rig::idle("retry-unreachable");
    let (code, stdout, stderr) = rig.launch(&["--local", "ruold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "ruold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, "ruold", "runew", "after-intent");
    // The stale server socket is the only absence witness; unlink it.
    assert!(std::fs::remove_file(&rig.sock).is_ok());

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "ruold", "runew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("cannot prove") && stderr.contains("unreachable"),
        "{stderr}"
    );
    assert!(rig.dir("ruold").is_dir() && !rig.dir("runew").exists());
}

/// Sweep: recovery re-checks the destination name — a live namesake created
/// mid-transaction refuses the retry. Smallest defeating mutation: skip the
/// destination re-check (the retry collides).
#[test]
fn a_retry_over_an_occupied_name_refuses() {
    if skip() {
        return;
    }
    let rig = Rig::idle("retry-occupied");
    let (code, stdout, stderr) = rig.launch(&["--local", "roold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "roold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, "roold", "ronew", "after-intent");
    assert!(
        rig.keeper_on(
            &rig.sock,
            &[
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-s",
                "ronew",
                "sleep",
                "60"
            ]
        )
        .0,
        "a live namesake appears mid-transaction"
    );
    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "roold", "ronew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("already exists"), "{stderr}");
    assert!(rig.dir("roold").is_dir() && !rig.dir("ronew").exists());
}

/// Sweep: recovery re-takes worktrees-root authority — a swapped root
/// refuses the retry. Smallest defeating mutation: carry the root proof
/// from preflight (the retry moves through a link).
#[test]
fn a_retry_over_a_swapped_worktrees_root_refuses() {
    if skip() {
        return;
    }
    let rig = Rig::idle("retry-root");
    let (code, stdout, stderr) = rig.launch(&["--copy", "rwold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "rwold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, "rwold", "rwnew", "after-intent");
    let worktrees = rig.home.join("worktrees");
    let shadow = rig.scratch.join("shadow-trees");
    assert!(std::fs::create_dir_all(&shadow).is_ok());
    assert!(std::fs::remove_dir_all(&worktrees).is_ok());
    std::os::unix::fs::symlink(&shadow, &worktrees).expect("a swapped root");

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "rwold", "rwnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("not a real directory"), "{stderr}");
    // Restore for a clean rig teardown (rm -rf follows nothing here, but
    // leave no trap behind).
    assert!(std::fs::remove_file(&worktrees).is_ok());
    assert!(std::fs::create_dir_all(&worktrees).is_ok());
}

/// Sweep: recovery re-scans work sharing — a peer claiming the path
/// mid-transaction refuses the retry. Smallest defeating mutation: carry
/// the sharing proof from preflight.
#[test]
fn a_retry_over_shared_work_refuses() {
    if skip() {
        return;
    }
    let rig = Rig::idle("retry-shared");
    let (code, stdout, stderr) = rig.launch(&["--copy", "rshold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "rshold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, "rshold", "rshnew", "after-intent");
    // A peer session recording the same working copy (adversarial scanner
    // fixture: the scan input, not the renamed session's path).
    let peer = rig.home.join("sessions").join("rshpeer");
    assert!(std::fs::create_dir_all(&peer).is_ok());
    assert!(
        std::fs::write(
            peer.join("meta"),
            format!(
                "session=rshpeer\nmode=full\norigin=/x\nwork_dir={}\n",
                rig.home.join("worktrees").join("rshold").display()
            )
        )
        .is_ok()
    );
    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "rshold", "rshnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("records the same working copy"), "{stderr}");
    assert!(rig.dir("rshold").is_dir() && !rig.dir("rshnew").exists());
}

/// Sweep: recovery re-proves git registration — a lock placed
/// mid-transaction refuses the retry before any move. Smallest defeating
/// mutation: carry the registration proof from preflight.
#[test]
fn a_retry_over_a_locked_worktree_refuses() {
    if skip() {
        return;
    }
    let rig = Rig::idle("retry-locked");
    git_in(&rig.project, &["init", "-q"]);
    git_in(&rig.project, &["config", "user.email", "t@t"]);
    git_in(&rig.project, &["config", "user.name", "t"]);
    assert!(std::fs::write(rig.project.join("f"), "x\n").is_ok());
    git_in(&rig.project, &["add", "-A"]);
    git_in(&rig.project, &["commit", "-qm", "base"]);
    let (code, stdout, stderr) = rig.launch(&["--worktree", "rlold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let (code, stdout, stderr) = public(&rig, &["stop", "rlold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, "rlold", "rlnew", "after-intent");
    let old_work = rig.home.join("worktrees").join("rlold");
    git_in(
        &rig.project,
        &["worktree", "lock", &old_work.display().to_string()],
    );

    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "rlold", "rlnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("locked worktree"), "{stderr}");
    assert!(old_work.is_dir() && rig.dir("rlold").is_dir());
    git_in(
        &rig.project,
        &["worktree", "unlock", &old_work.display().to_string()],
    );
}

/// Sweep: recovery re-probes explicit homes while the state sits home — a
/// transcript layout that changed under the handoff refuses like a fresh
/// one. Smallest defeating mutation: probe once at preflight (the retry
/// newly breaks exact resume).
#[test]
fn a_retry_over_a_changed_transcript_layout_refuses() {
    if skip() {
        return;
    }
    let rig = Rig::new("retry-home", &["claude"], None);
    let (code, stdout, stderr) = rig.launch(&["--copy", "rhole"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join("rhole");
    let new_work = rig.home.join("worktrees").join("rhnew");
    let (home, id) = pin_explicit_home(&rig, "rhole", &old_work);
    // Both transcripts exist: the fresh decision would allow the move.
    plant_transcript(&home, &new_work, &id);
    let (code, stdout, stderr) = public(&rig, &["stop", "rhole"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, "rhole", "rhnew", "after-intent");
    // The candidate transcript vanishes mid-transaction: the retry must see
    // the newly-broken probe, not the preflight's green one.
    assert!(
        std::fs::remove_file(
            home.join("projects")
                .join(ae::carry::project_key(&new_work))
                .join(format!("{id}.jsonl"))
        )
        .is_ok()
    );
    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "rhole", "rhnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("explicit config home"), "{stderr}");
    assert!(rig.dir("rhole").is_dir() && !rig.dir("rhnew").exists());
}

/// BLOCKER (r6): attributed digest damage blocks only its endpoints. A
/// valid A→B payload under a foreign digest stem refuses A-side lifecycle
/// loudly, while an unrelated fresh launch and an unrelated stopped rename
/// proceed. Smallest defeating mutation: drop the attributed-Err endpoint
/// filter (unrelated lifecycle/rename go red).
#[test]
fn a_wrong_digest_carrier_blocks_endpoints_only() {
    if skip() {
        return;
    }
    let rig = Rig::idle("wrong-digest");
    for session in ["wdA", "wdC"] {
        let (code, stdout, stderr) = rig.launch(&["--local", session]);
        assert_eq!(
            code,
            Some(0),
            "{session}: stdout: {stdout}\nstderr: {stderr}"
        );
        let (code, stdout, stderr) = public(&rig, &["stop", session]);
        assert_eq!(
            code,
            Some(0),
            "{session}: stdout: {stdout}\nstderr: {stderr}"
        );
    }
    let row = |session: &str, key: &str| {
        rig.meta(session)
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_default()
            .to_owned()
    };
    // A well-formed wdA→wdB carrier (wdA's own UUID, server, origin, work)
    // filed under a foreign digest stem: hostile input, valid signature,
    // wrong address.
    let ghost = format!(
        "rename_intent=1\nsession_id={}\nold=wdA\nnew=wdB\nmode=local\nold_work={work}\nnew_work={work}\norigin={work}\nserver_kind={kind}\nserver_value={value}\nphase=prepared\nwork_dev=0\nwork_ino=0\nadmin_dev=0\nadmin_ino=0\n",
        row("wdA", "session_id"),
        work = row("wdA", "work_dir"),
        kind = row("wdA", "tmux_server_kind"),
        value = row("wdA", "tmux_server"),
    );
    assert!(
        std::fs::write(
            rig.home
                .join("sessions")
                .join(".rename.ffffffffffffffff.intent"),
            &ghost
        )
        .is_ok()
    );
    // Endpoints block loudly with the attributed damage...
    let (code, _, stderr) = rig.launch(&["wdA"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("damaged rename carrier") && stderr.contains("wdA"),
        "{stderr}"
    );
    let (code, _, stderr) = public(&rig, &["end", "wdA", "-f", "--keep-history"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("damaged rename carrier"), "{stderr}");
    // ...while unrelated lifecycle and rename proceed.
    let (code, stdout, stderr) = rig.launch(&["--local", "wdX"]);
    assert_eq!(
        code,
        Some(0),
        "unrelated launch: stdout: {stdout}\nstderr: {stderr}"
    );
    let (code, stdout, stderr) = public(&rig, &[ae::cli::RENAME, "wdC", "wdD"]);
    assert_eq!(
        code,
        Some(0),
        "unrelated rename: stdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("Renamed 'wdC' → 'wdD' (stopped;"),
        "{stdout}"
    );
}

/// IMPORTANT (r6): after an `after-intent` cut, a planted managed-work
/// destination refuses the retry before `rename(2)` — symlink and existing
/// directory alike — with old work, planted entry, and old state intact.
/// Smallest defeating mutation: drop the point-of-use destination recheck
/// (the retry overwrites).
#[test]
fn a_planted_work_destination_refuses_the_retry() {
    if skip() {
        return;
    }
    let rig = Rig::idle("planted-work-dest");
    let (code, stdout, stderr) = rig.launch(&["--copy", "pwold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let old_work = rig.home.join("worktrees").join("pwold");
    let new_work = rig.home.join("worktrees").join("pwnew");
    assert!(std::fs::write(old_work.join("marker"), "mine\n").is_ok());
    let (code, stdout, stderr) = public(&rig, &["stop", "pwold"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    kill_at_boundary(&rig, "pwold", "pwnew", "after-intent");
    // Case 1: a dangling symlink at the destination.
    std::os::unix::fs::symlink("/nonexistent-target-under-test", &new_work)
        .expect("a planted destination link");
    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "pwold", "pwnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(
        stderr.contains("became a symlink mid-transaction"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read(old_work.join("marker")).unwrap_or_default(),
        b"mine\n",
        "old work intact"
    );
    assert_eq!(
        std::fs::read_link(&new_work).unwrap_or_default(),
        PathBuf::from("/nonexistent-target-under-test"),
        "planted link intact"
    );
    assert!(rig.dir("pwold").is_dir() && !rig.dir("pwnew").exists());
    // Case 2: an existing directory at the destination.
    assert!(std::fs::remove_file(&new_work).is_ok());
    assert!(std::fs::create_dir_all(&new_work).is_ok());
    assert!(std::fs::write(new_work.join("planted"), "not the session\n").is_ok());
    let (code, _, stderr) = public(&rig, &[ae::cli::RENAME, "pwold", "pwnew"]);
    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("appeared mid-transaction"), "{stderr}");
    assert_eq!(
        std::fs::read(old_work.join("marker")).unwrap_or_default(),
        b"mine\n",
        "old work intact"
    );
    assert_eq!(
        std::fs::read(new_work.join("planted")).unwrap_or_default(),
        b"not the session\n",
        "planted entry intact"
    );
    assert!(rig.dir("pwold").is_dir() && !rig.dir("pwnew").exists());
    // Clearing the plant unblocks: the block is evidence, not a latch.
    assert!(std::fs::remove_dir_all(&new_work).is_ok());
    retry_rename(&rig, "pwold", "pwnew");
    assert_eq!(
        std::fs::read(new_work.join("marker")).unwrap_or_default(),
        b"mine\n",
        "the work converges once the plant is gone"
    );
}

/// A durable intent only reserves a saved old name. Its owner keeps it until the state moves there.
#[test]
fn a_stopped_rename_takes_a_saved_old_name_only_when_it_moves() {
    if skip() {
        return;
    }
    let rig = Rig::idle("saved-name");
    rig.without_chat();
    launch_and_stop(&rig, "--copy", "svold");
    assert_eq!(rig.launch(&["--local", "svnew"]).0, Some(0));
    rig.wait_for_pane_command("svnew", "main", "sleep");
    assert_eq!(public(&rig, &["rename", "svnew", "svlive"]).0, Some(0));
    let [source, owner] = ["svold", "svlive"].map(|name| rig.meta(name));
    let refused = |text: &str| {
        std::fs::create_dir(rig.home.join("worktrees/svnew")).expect("a planted copy");
        let said = public(&rig, &["rename", "svold", "svnew"]);
        std::fs::remove_dir(rig.home.join("worktrees/svnew")).expect("the plant is intact");
        assert!(said.0 == Some(1) && said.2.contains(text), "{said:?}");
        let sent = helper(&rig.dir("svnew/send")).args(["lead", text]).output();
        let (_, pane) = rig.tmux(&["capture-pane", "-p", "-t", "=svlive:"]);
        assert!(pane.contains(text), "{sent:?}\n{pane}");
        assert_eq!(rig.dir("svnew").read_link().ok(), Some(rig.dir("svlive")));
    };
    refused("already exists");
    let busy = |pending: bool, text: &str| {
        let _held = ae::store::lock(&rig.dir(".lifecycle.svlive.lock"), Duration::ZERO)
            .expect("the fixture holds the owner");
        let said = public(&rig, &["rename", "svold", "svnew"]);
        assert!(said.0 == Some(1) && said.2.contains(text), "{said:?}");
        assert!(said.2.contains("svlive"), "the busy owner: {said:?}");
        assert_eq!(rig.dir(".rename.svold.svnew.intent").exists(), pending);
        assert_eq!(rig.dir("svnew").read_link().ok(), Some(rig.dir("svlive")));
    };
    busy(false, "Nothing was renamed.");
    kill_at_boundary(&rig, "svold", "svnew", "after-intent");
    assert_eq!(rig.dir("svnew").read_link().ok(), Some(rig.dir("svlive")));
    refused("appeared mid-transaction");
    kill_at_boundary(&rig, "svold", "svnew", "after-work-move");
    busy(true, "ae rename svold svnew");
    // No lock name fits this link, so the sweep refuses. The owner keeps its path.
    let odd = rig.dir("svodd");
    std::os::unix::fs::symlink(rig.dir(&"x".repeat(250)), &odd).expect("no link of ae");
    let record = rig.dir(".rename.svold.svnew.intent");
    let before = std::fs::read(&record).expect("the record");
    let said = public(&rig, &["rename", "svold", "svnew"]);
    let got = (said.0, rig.dir("svnew").read_link().ok());
    assert_eq!(got, (Some(1), Some(rig.dir("svlive"))), "{said:?}");
    assert!(said.2.contains("Remaining: state-dir move"), "{said:?}");
    let after = std::fs::read(&record).expect("the record stays");
    assert_eq!((rig.meta("svold"), after), (source.clone(), before));
    std::fs::remove_file(&odd).expect("the odd link goes");
    retry_rename(&rig, "svold", "svnew");
    assert_eq!(rig.meta("svnew"), source.replace("svold", "svnew"));
    assert_eq!(rig.meta("svlive"), owner, "the owner is untouched");
}

/// The codex handshake: the tool writes `codex.<slot>.sid`, and the capture
/// pass turns it into the roster's `harness_session.main`.
#[test]
fn a_codex_launch_captures_the_session_id_it_registers() {
    if skip() {
        return;
    }
    let rig = Rig::new("cap", &["codex"], None);
    let (code, stdout, stderr) = rig.launch(&["--local", "cap"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let meta = rig.meta("cap");
    assert!(meta.contains("harness_session.main=pending"), "{meta}");
    let launch_id = meta
        .lines()
        .find_map(|line| line.strip_prefix("launch_id.main="))
        .expect("the codex launch token");
    let id = "0199c0de-1234-4890-abcd-ef0123456789";
    let day = ae::time::Timestamp::now().to_string()[..10].replace('-', "/");
    let started = ae::time::Timestamp::now();
    let logs = rig.scratch.join(".codex").join("sessions").join(day);
    assert!(
        std::fs::create_dir_all(&logs).is_ok(),
        "a rollout directory"
    );
    assert!(
        std::fs::write(
            logs.join(format!("rollout-{id}.jsonl")),
            format!(
                "{{\"timestamp\":\"{started}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{}\"}}}}\n\
                 {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={launch_id}\"}}]}}}}\n",
                rig.project.display()
            )
        )
        .is_ok(),
        "the launch's rollout"
    );
    let registered = helper(&rig.dir("cap").join("_register-sid"))
        .arg("main")
        .env("HOME", &rig.scratch)
        .output()
        .unwrap_or_else(|why| panic!("the handshake should run: {why}"));
    assert!(
        registered.status.success(),
        "the launch-token handshake: {}",
        String::from_utf8_lossy(&registered.stderr)
    );
    // The handshake commits immediately; tolerate scheduling around the shim.
    for _ in 0..80 {
        if rig
            .meta("cap")
            .contains(&format!("harness_session.main={id}"))
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    panic!("the capture never registered the id:\n{}", rig.meta("cap"));
}

/// A rollout can be created as soon as codex takes the pane, before ae's
/// post-exec process observation finishes. Its immutable birth must still be
/// on or after the floor published before exec.
#[test]
fn a_fresh_codex_rollout_born_before_the_post_exec_stamp_is_captured() {
    if skip() {
        return;
    }
    let rig = Rig::new("capture-floor-fresh", &["codex"], None);
    let (code, stdout, stderr) = rig.launch(&["--local", "lncapfloor"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let meta = rig.meta("lncapfloor");
    let floor = meta
        .lines()
        .find_map(|line| line.strip_prefix("capture_floor.main="))
        .and_then(|value| value.parse::<i64>().ok())
        .expect("a pre-exec capture floor");
    let launch_time = meta
        .lines()
        .find_map(|line| line.strip_prefix("launch_time.main="))
        .and_then(|value| value.parse::<i64>().ok())
        .expect("the post-exec launch stamp");
    assert!(
        floor <= launch_time,
        "floor={floor}, launch_time={launch_time}"
    );
    ae::meta::rewrite(
        &rig.dir("lncapfloor"),
        "launch_time.main",
        Some(&(floor + 1).to_string()),
    )
    .expect("make the post-exec ordering observable");

    let launch_id = meta
        .lines()
        .find_map(|line| line.strip_prefix("launch_id.main="))
        .expect("the launch token");
    let id = "0199c0de-1111-4890-abcd-ef0123456789";
    let day = ae::time::Timestamp::from_epoch(floor).to_string()[..10].replace('-', "/");
    let rollout = rig
        .scratch
        .join(".codex")
        .join("sessions")
        .join(day)
        .join(format!("rollout-{id}.jsonl"));
    assert!(
        std::fs::create_dir_all(rollout.parent().unwrap_or(&rig.scratch)).is_ok(),
        "a rollout directory"
    );
    assert!(
        std::fs::write(
            &rollout,
            format!(
                "{{\"timestamp\":\"{}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{}\"}}}}\n\
                 {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={launch_id}\"}}]}}}}\n",
                ae::time::Timestamp::from_epoch(floor),
                rig.project.display()
            )
        )
        .is_ok(),
        "the launch's rollout"
    );
    let registered = helper(&rig.dir("lncapfloor").join("_register-sid"))
        .args(["main", id])
        .env("HOME", &rig.scratch)
        .output()
        .unwrap_or_else(|why| panic!("the handshake should run: {why}"));
    assert!(
        registered.status.success(),
        "the pre-exec floor admits the rollout: {}",
        String::from_utf8_lossy(&registered.stderr)
    );
}

/// An exact resume reopens the already-proved rollout. A later lifecycle stamp
/// must not move the lower bound beyond that conversation's immutable birth.
#[test]
fn an_exact_codex_resume_keeps_the_original_capture_floor() {
    if skip() {
        return;
    }
    let rig = Rig::new("capture-floor-resume", &["codex"], None);
    let (code, stdout, stderr) = rig.launch(&["--local", "lncapresume"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let first = rig.meta("lncapresume");
    let floor = first
        .lines()
        .find_map(|line| line.strip_prefix("capture_floor.main="))
        .and_then(|value| value.parse::<i64>().ok())
        .expect("the original capture floor");
    let launch_id = first
        .lines()
        .find_map(|line| line.strip_prefix("launch_id.main="))
        .expect("the launch token");
    let id = "0199c0de-2222-4890-abcd-ef0123456789";
    let day = ae::time::Timestamp::from_epoch(floor).to_string()[..10].replace('-', "/");
    let rollout = rig
        .scratch
        .join(".codex")
        .join("sessions")
        .join(day)
        .join(format!("rollout-{id}.jsonl"));
    assert!(
        std::fs::create_dir_all(rollout.parent().unwrap_or(&rig.scratch)).is_ok(),
        "a rollout directory"
    );
    assert!(
        std::fs::write(
            &rollout,
            format!(
                "{{\"timestamp\":\"{}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{}\"}}}}\n\
                 {{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"AE_CODEX_LAUNCH_ID={launch_id}\"}}]}}}}\n",
                ae::time::Timestamp::from_epoch(floor),
                rig.project.display()
            )
        )
        .is_ok(),
        "the original rollout"
    );
    let first_registration = helper(&rig.dir("lncapresume").join("_register-sid"))
        .args(["main", id])
        .env("HOME", &rig.scratch)
        .output()
        .unwrap_or_else(|why| panic!("the first handshake should run: {why}"));
    assert!(
        first_registration.status.success(),
        "{first_registration:?}"
    );
    assert!(
        rig.tmux(&["kill-session", "-t", "=lncapresume"]).0,
        "stop before exact resume"
    );

    // The resumed seat gets its first message by paste, which waits for the
    // model footer and is entered only once the box shows it: the frames are
    // as wide as the window of a new session.
    crate::codexfake::install(
        &rig.bin.join("codex"),
        &rig.scratch,
        crate::codexfake::Plan::KNOWN,
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lncapresume"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let resumed = rig.meta("lncapresume");
    assert!(
        resumed.contains(&format!("capture_floor.main={floor}\n")),
        "exact resume moved or dropped the proved origin: {resumed}"
    );
    let registered = helper(&rig.dir("lncapresume").join("_register-sid"))
        .args(["main", id])
        .env("HOME", &rig.scratch)
        .output()
        .unwrap_or_else(|why| panic!("the resumed handshake should run: {why}"));
    assert!(
        registered.status.success(),
        "the retained rollout remains admissible: {}",
        String::from_utf8_lossy(&registered.stderr)
    );
}

/// `--glue` is GONE, and an unknown flag is refused exactly as before.
#[test]
fn the_retired_glue_flag_is_refused_before_any_side_effect() {
    let out = ae()
        .arg(ae::cli::LAUNCH)
        .args([
            "--home",
            "/nonexistent",
            "--cwd",
            "/nonexistent",
            "--glue",
            "/bin/ae",
        ])
        .output()
        .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
    assert_eq!(out.status.code(), Some(2), "a usage refusal");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("offending word: --glue"),
        "the refusal names the word: {stderr}"
    );
}

/// A resume whose spawned seat names a profile the CURRENT config defines as
/// two commands.
fn resumable_rig(tag: &str, session: &str, profile: &str) -> (Rig, PathBuf) {
    let rig = Rig::idle(tag);
    let _keep = bare_session(&rig, &rig.sock, &format!("keep-{session}"));
    let marker = rig.home.join("MARKER");
    let mut config = std::fs::read_to_string(&rig.config).unwrap_or_default();
    // A SECOND `[profiles]` header: the rig's config ends inside `[workspace]`,
    // and a bare `key = value` appended there is a workspace key, not a profile.
    config.push_str("\n[profiles]\n");
    config.push_str(&profile.replace("__MARKER__", &marker.display().to_string()));
    assert!(std::fs::write(&rig.config, config).is_ok(), "a bad profile");
    // A STOPPED session: meta on disk, nothing running.
    let dir = rig.dir(session);
    assert!(std::fs::create_dir_all(&dir).is_ok(), "a session dir");
    assert!(
        std::fs::write(
            dir.join("meta"),
            format!(
                "meta_version={version}\nsession={session}\ntmux_server_kind=socket\n\
                 tmux_server={server}\nmode=local\nlayout=vertical\n\
                 work_dir={home}\norigin={home}\nschema=2\nseat.main=lead\n\
                 profile.main=idle\nagent_bin.main=sleep\nconfig_home.main=absent\n\
                 seat.spawned.0=helper\nprofile.spawned.0=bad\nagent_bin.spawned.0=sleep\n\
                 config_home.spawned.0=implicit:{home}/.agent\nconfig_home_base.spawned.0={home}\n",
                version = ae::migrate::CURRENT,
                server = rig.sock.display(),
                home = rig.project.display(),
            ),
        )
        .is_ok(),
        "a v2 meta with a spawned seat"
    );
    (rig, marker)
}

#[test]
fn a_restored_spawned_seat_whose_profile_is_two_commands_refuses_the_whole_resume() {
    if skip() {
        return;
    }
    let (rig, marker) = resumable_rig(
        "spwbad",
        "lnspwb",
        "bad = \"/usr/bin/touch __MARKER__ ; sleep 600\"\n",
    );

    let (code, stdout, stderr) = rig.launch(&["--local", "lnspwb"]);
    assert_eq!(code, Some(1), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains("profile 'bad' refused") && stderr.contains("Nothing was resumed"),
        "the refusal names the profile and the seat: {stderr}"
    );
    assert!(stderr.contains("helper"), "and the seat: {stderr}");
    assert!(
        !marker.exists(),
        "the second command must never have run: {}",
        marker.display()
    );
    // BEFORE ANY EFFECT: no session, and no pane for the seat.
    let live = rig.sessions();
    assert!(
        !live.iter().any(|name| name == "lnspwb"),
        "nothing was started: {live:?}"
    );
}

/// The control: a restored seat whose profile is ONE command still resumes, and
/// still gets its pane.
#[test]
fn a_restored_spawned_seat_with_a_valid_profile_still_resumes() {
    if skip() {
        return;
    }
    let (rig, marker) = resumable_rig("spwok", "lnspwo", "bad = \"sleep 600\"\n");

    let (code, stdout, stderr) = rig.launch(&["--local", "lnspwo"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!marker.exists(), "nothing ran a second command");
    let panes = rig.panes("lnspwo");
    assert!(
        panes.iter().any(|(_, slot, _)| slot == "spawned.0"),
        "the restored seat gets its pane back: {panes:?}"
    );
    let rebuilt = rig.meta("lnspwo");
    assert!(rebuilt.contains("config_home.main=absent\n"), "{rebuilt}");
    assert!(
        rebuilt.contains(&format!(
            "config_home.spawned.0=implicit:{}/.agent\n",
            rig.project.display()
        )),
        "restored spawned seats carry the named row: {rebuilt}"
    );
    assert!(
        rebuilt.contains(&format!(
            "config_home_base.spawned.0={}\n",
            rig.project.display()
        )),
        "restored spawned seats carry the implicit HOME row: {rebuilt}"
    );
}

/// #296 part A (frozen presetspawn spec): a stopped session whose spawned
/// seat records a client override — the rows a correct `spawn --using
/// scoutx@cc-work` plus its first start leave behind. Split binaries sign
/// each exec, because the retained store would mask a wrong-account exec
/// in the environment alone. The config carries NO `[client_pairs]`:
/// resume is not a new admission.
fn presetspawn_stopped_rig(tag: &str, session: &str) -> Rig {
    let rig = split_binary_rig(tag);
    add_profile(&rig, "scoutx", "claude --model scout");
    add_profile(&rig, "leadx", "claude --model leadx");
    let (code, stdout, stderr) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    stop(&rig, session);
    let store = std::fs::canonicalize(rig.scratch.join(".claude-work"))
        .unwrap_or_else(|why| panic!("a canonical store: {why}"));
    let mut meta = rig.meta(session);
    assert!(!meta.contains("spawned."), "a fresh meta: {meta}");
    let _ = write!(
        meta,
        "seat.spawned.0=helper\nprofile.spawned.0=scoutx\nclient.spawned.0=cc-work\n\
         agent_bin.spawned.0=claude\nharness_session.spawned.0=33333333-3333-4333-8333-333333333333\n\
         config_home.spawned.0={}\n",
        store.display()
    );
    assert!(
        std::fs::write(rig.dir(session).join("meta"), meta).is_ok(),
        "a stopped meta with an override spawned seat"
    );
    assert!(
        std::fs::write(&rig.launched, "").is_ok(),
        "a clean exec log for the resume"
    );
    rig
}

/// The resumed execs settled: the scout argv plus exactly one side-a and
/// one side-b signed exec (main on the default binary, spawned on the
/// override binary).
fn presetspawn_assert_resumed_account(rig: &Rig, session: &str, main_model: &str) {
    let launched = rig.launch_argv();
    assert!(
        launched.contains("--model scout")
            && launched.contains(main_model)
            && launched.matches("side=a").count() == 1
            && launched.matches("side=b").count() == 1,
        "main on side a, the spawned seat on its recorded side b: {launched}"
    );
    let rebuilt = rig.meta(session);
    assert!(rebuilt.contains("profile.spawned.0=scoutx\n"), "{rebuilt}");
    assert!(
        rebuilt.contains("client.spawned.0=cc-work\n"),
        "republication keeps the client row: {rebuilt}"
    );
    assert!(!rebuilt.contains('@'), "no @ reaches meta: {rebuilt}");
}

#[test]
fn presetspawn_resumed_spawned_seat_keeps_override_account_flagless() {
    if skip() {
        return;
    }
    let rig = presetspawn_stopped_rig("psresumeflagless", "lnpsflagless");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnpsflagless"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    presetspawn_assert_resumed_account(&rig, "lnpsflagless", "--model fable");
}

#[test]
fn presetspawn_resumed_spawned_seat_keeps_override_account_with_seat_flag() {
    if skip() {
        return;
    }
    // The snapshot arm: a resume carrying ANY seat override used to hand
    // the restored spawned seat a BARE command snapshot, silently moving
    // it to the profile's default account (side a).
    let rig = presetspawn_stopped_rig("psresumeseatflag", "lnpsseatflag");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnpsseatflag", "--lead", "leadx"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    presetspawn_assert_resumed_account(&rig, "lnpsseatflag", "--model leadx");
}

/// A seat name a human typed into the meta reaches a pane border, and the
/// border reads an option VALUE, which tmux takes styles out of.
///
/// The RESUME is where this bites: a name in the config passed
/// `config::is_agent_name` on the way in, and a name read back off the meta
/// never did. So the identity and the drawn name are two options, and only the
/// second is rewritten.
#[test]
fn a_hostile_seat_name_in_a_resumed_meta_cannot_style_a_pane_border() {
    if skip() {
        return;
    }
    let rig = Rig::idle("hostile");
    rig.without_chat();
    let session = "lnhost";
    let _keep = bare_session(&rig, &rig.sock, "keep-ln-host");
    let dir = rig.dir(session);
    assert!(std::fs::create_dir_all(&dir).is_ok(), "a session dir");
    let hostile = "evil#[bg=red]";
    assert!(
        std::fs::write(
            dir.join("meta"),
            format!(
                "meta_version={version}\nsession={session}\ntmux_server_kind=socket\n\
                 tmux_server={server}\nmode=local\nlayout=vertical\n\
                 work_dir={home}\norigin={home}\nschema=2\nseat.main={hostile}\n\
                 profile.main=idle\nagent_bin.main=sleep\n",
                version = ae::migrate::CURRENT,
                server = rig.sock.display(),
                home = rig.project.display(),
            ),
        )
        .is_ok(),
        "a meta somebody edited by hand"
    );

    let (code, stdout, stderr) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let pane = |name: &str| {
        rig.tmux(&[
            "display-message",
            "-p",
            "-t",
            &format!("{session}:0.0"),
            &format!("#{{{name}}}"),
        ])
        .1
        .trim_end_matches('\n')
        .to_owned()
    };
    // The IDENTITY is verbatim — the roster, the monitor and every lookup match
    // on it, and rewriting it would break the session rather than protect it.
    assert_eq!(pane("@ae_agent"), hostile);
    // The DRAWN name cannot carry a directive.
    let label = pane(ae::theme::AGENT_LABEL_OPTION);
    assert!(!label.contains('#'), "the label is inert: {label}");
    assert!(label.contains("evil"), "and still names the seat: {label}");
    // And the border reads the label, not the identity.
    let format = rig
        .tmux(&["show-options", "-wv", "-t", session, "pane-border-format"])
        .1;
    assert!(
        format.contains(ae::theme::AGENT_LABEL_OPTION),
        "the border draws the label: {format}"
    );
    assert!(
        !format.contains("#{@ae_agent}"),
        "and never the raw identity: {format}"
    );
}

/// An unusable `--server-kind` is refused before anything is built.
#[test]
fn an_unusable_server_pair_is_refused_before_the_session_is_built() {
    if skip() {
        return;
    }
    let rig = Rig::idle("kindbad");
    for (kind, value, expected) in [
        ("ambiguous", "work", "'ambiguous' is not a tmux server kind"),
        ("bogus", "work", "'bogus' is not a tmux server kind"),
        ("socket", "", "--server-kind socket needs a --server value"),
        ("name", "", "--server-kind name needs a --server value"),
        ("", "work", "--server was given without a --server-kind"),
    ] {
        let (code, stdout, stderr) = rig.launch_with_server(kind, value, &["--local", "lnkind"]);
        assert_eq!(
            code,
            Some(2),
            "kind '{kind}' value '{value}': stdout: {stdout}\nstderr: {stderr}"
        );
        assert!(
            stderr.contains(expected) && stderr.contains("ambient"),
            "kind '{kind}': the refusal names what it could not use and says it did not \
             fall back: {stderr}"
        );
        // BEFORE ANY EFFECT: no state directory, and nothing on the server the
        // fallback would have used.
        assert!(
            !rig.dir("lnkind").exists(),
            "kind '{kind}': no session state was written"
        );
        let ambient = rig.sessions_on(&[]);
        assert!(
            !ambient.iter().any(|name| name == "lnkind"),
            "kind '{kind}': nothing was built on the ambient server: {ambient:?}"
        );
    }
}

/// The control: both typed kinds still reach their own server.
#[test]
fn a_typed_server_pair_still_reaches_its_own_server() {
    if skip() {
        return;
    }
    let rig = Rig::idle("kindok");

    // Socket: the rig's own, which every other arm here already depends on.
    let (code, stdout, stderr) = rig.launch_with_server(
        "socket",
        &rig.sock.display().to_string(),
        &["--local", "lnsock"],
    );
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.sessions().iter().any(|name| name == "lnsock"),
        "the socket server holds it"
    );
    // And the hint names that server, because a session on one is invisible to
    // a bare `tmux attach`.
    assert!(
        stdout.contains(&format!(
            "Attach with: tmux -S {} attach -t \"=lnsock\"",
            rig.sock.display()
        )),
        "{stdout}"
    );

    // Name: a `-L` server, which nothing else here exercises.
    let named = format!("aeln{}", std::process::id());
    let (code, stdout, stderr) = rig.launch_with_server("name", &named, &["--local", "lnnamed"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let held = rig.sessions_on(&["-L", &named]);
    rig.kill_server_at(&["-L", &named]);
    assert!(
        held.iter().any(|name| name == "lnnamed"),
        "the named server holds it: {held:?}"
    );
    assert!(
        stdout.contains(&format!(
            "Attach with: tmux -L {named} attach -t \"=lnnamed\""
        )),
        "{stdout}"
    );
}

/// The roster + workspace a LEAD layout needs: one sleeper profile, `count`
/// workers beside the lead, and the layout under test.
fn lead_config(layout: &str, workers: &[&str]) -> String {
    let mut cfg = String::from("[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n");
    for worker in workers {
        let _ = writeln!(cfg, "{worker} = idle");
    }
    let _ = write!(
        cfg,
        "\n[workspace]\nmain = lead\nworkers = {}\nlayout = {layout}\nwatchdog = false\n",
        workers.join(", ")
    );
    cfg
}

fn assert_equal_widths(rig: &Rig, target: &str) {
    let (_, listed) = rig.tmux(&["list-panes", "-t", target, "-F", "#{pane_width}"]);
    let widths = listed
        .lines()
        .filter_map(|width| width.parse::<usize>().ok())
        .collect::<Vec<_>>();
    assert_eq!(widths.len(), 2, "two lead-pair panes: {listed}");
    assert!(
        widths[0].abs_diff(widths[1]) <= 1,
        "lead panes differ by more than one cell: {listed}"
    );
}

fn assert_resize_preserves_colead_zoom(rig: &Rig, session: &str) {
    let colead_pane = rig
        .panes(session)
        .into_iter()
        .find(|(_, slot, _)| slot == "worker.0")
        .map_or_else(|| panic!("a colead pane"), |(pane, _, _)| pane);
    assert!(
        rig.tmux(&["resize-pane", "-Z", "-t", &colead_pane]).0,
        "zoom the colead"
    );
    assert!(
        rig.tmux(&["resize-window", "-t", session, "-x", "150", "-y", "40"])
            .0,
        "resize the zoomed lead-pair window"
    );
    let (_, zoomed) = rig.tmux(&[
        "display-message",
        "-p",
        "-t",
        &colead_pane,
        "#{window_zoomed_flag}",
    ]);
    assert_eq!(zoomed.trim(), "1", "a resize must not unzoom the colead");
}

/// The two LEAD layouts seat each agent together and keep each window's first
/// agent as its stable routing name.
#[test]
fn the_lead_layouts_seat_each_agent_in_the_window_their_layout_names() {
    if skip() {
        return;
    }

    // ── lead-solo: the lead is alone in window 0, both workers share window 1.
    let solo = Rig::new("solo", &[], None);
    assert!(
        std::fs::write(&solo.config, lead_config("lead-solo", &["w1", "w2"])).is_ok(),
        "a lead-solo config"
    );
    solo.without_chat();
    let (code, stdout, stderr) = solo.launch(&["--local", "lsolo"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        solo.windows("lsolo"),
        vec![
            ("0".to_owned(), "lead".to_owned(), 1),
            ("1".to_owned(), "w1".to_owned(), 2),
        ],
        "each window keeps the name of the first agent placed in it"
    );
    let (_, automatic) = solo.tmux(&[
        "show-window-options",
        "-v",
        "-t",
        "lsolo:0",
        "automatic-rename",
    ]);
    assert_eq!(automatic.trim(), "off", "the singleton name stays stable");
    assert!(
        solo.meta("lsolo").contains("layout=lead-solo"),
        "the layout is pinned, so a resume keeps this shape:\n{}",
        solo.meta("lsolo")
    );

    // ── lead-pair: the colead joins the lead in window 0 as an equal seat.
    let pair = Rig::new("pair", &[], None);
    assert!(
        std::fs::write(
            &pair.config,
            lead_config("lead-pair", &["colead", "builder", "reviewer"]),
        )
        .is_ok(),
        "a lead-pair config"
    );
    pair.without_chat();
    let (code, stdout, stderr) = pair.launch(&["--local", "lpair"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        pair.windows("lpair"),
        vec![
            ("0".to_owned(), "lead".to_owned(), 2),
            ("1".to_owned(), "builder".to_owned(), 2),
        ],
        "a later split does not rename either window"
    );
    // The colead really is the FIRST worker slot, and it really is in the
    // lead's window — a shape assertion alone would pass if the panes were
    // stamped the other way round.
    let (_, colead) = pair.tmux(&[
        "list-panes",
        "-t",
        "lpair:0",
        "-F",
        "#{@ae_slot}|#{@ae_agent}",
    ]);
    assert!(
        colead.lines().any(|row| row == "worker.0|colead"),
        "the colead seat is in window 0: {colead}"
    );
    let (_, main_width) = pair.tmux(&[
        "show-window-options",
        "-v",
        "-t",
        "lpair:0",
        "main-pane-width",
    ]);
    assert_eq!(
        main_width.trim(),
        "50%",
        "the lead-pair width stays percentage-based across resizes"
    );
    let (_, resize_hook) = pair.tmux(&["show-hooks", "-w", "-t", "lpair:0", "window-resized"]);
    assert!(
        resize_hook.contains("select-layout -t") && resize_hook.contains("main-vertical"),
        "the lead-pair window reapplies its percentage after a resize: {resize_hook}"
    );
    assert_resize_preserves_colead_zoom(&pair, "lpair:0");
    assert!(
        pair.meta("lpair").contains("layout=lead-pair"),
        "the layout is pinned:\n{}",
        pair.meta("lpair")
    );
}

#[test]
fn a_running_lead_pair_reasserts_the_resize_policy_without_a_restart() {
    if skip() {
        return;
    }
    let pair = Rig::new("pair-reattach", &[], None);
    assert!(
        std::fs::write(&pair.config, lead_config("lead-pair", &["colead"])).is_ok(),
        "a lead-pair config"
    );
    pair.without_chat();
    let (code, stdout, stderr) = pair.launch(&["--local", "lpairlive"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    let main_pane = pair
        .panes("lpairlive")
        .into_iter()
        .find(|(_, slot, _)| slot == "main")
        .map_or_else(|| panic!("a lead pane"), |(pane, _, _)| pane);

    assert!(
        pair.tmux(&["set-hook", "-wu", "-t", &main_pane, "window-resized"])
            .0,
        "remove the new policy to model a pre-upgrade session"
    );
    assert!(
        pair.tmux(&[
            "set-window-option",
            "-t",
            &main_pane,
            "main-pane-width",
            "50%"
        ])
        .0,
        "restore the old equal width"
    );
    assert!(
        pair.tmux(&["select-layout", "-t", &main_pane, "even-horizontal"])
            .0,
        "restore the old equal layout"
    );

    let (code, stdout, stderr) = pair.launch(&["--local", "lpairlive"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("is running"),
        "the live reattach path: {stdout}"
    );
    let (_, main_width) = pair.tmux(&[
        "show-window-options",
        "-v",
        "-t",
        &main_pane,
        "main-pane-width",
    ]);
    assert_eq!(main_width.trim(), "50%", "reattach restores pair width");
    let (_, resize_hook) = pair.tmux(&["show-hooks", "-w", "-t", &main_pane, "window-resized"]);
    assert!(
        resize_hook.contains("window_zoomed_flag") && resize_hook.contains("main-vertical"),
        "reattach restores the guarded resize hook: {resize_hook}"
    );
    assert!(
        pair.tmux(&[
            "resize-window",
            "-t",
            "lpairlive:0",
            "-x",
            "150",
            "-y",
            "40"
        ])
        .0,
        "resize the repaired window"
    );
    assert_equal_widths(&pair, "lpairlive:0");
}

/// `[workspace] theme = off` writes the FACTS and NONE of the layout.
///
/// The opt-out is only worth having if it is total: a session that still gets
/// `pane-border-status` or a `status-format` has taken the user's own look away
/// while claiming not to. Every option ae would have written is asserted absent
/// at the scope ae would have written it.
#[test]
fn a_session_with_the_theme_off_keeps_the_users_own_look() {
    if skip() {
        return;
    }
    let rig = Rig::idle("themeoff");
    assert!(
        std::fs::write(&rig.config, format!("{IDLE_CONFIG}theme = off\n")).is_ok(),
        "a config with the look turned off"
    );
    let (code, stdout, stderr) = rig.launch(&["--local", "lnoff"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    // `show-options -v` with no session-scoped value prints nothing at all.
    let session = |name: &str| {
        rig.tmux(&["show-options", "-v", "-t", "lnoff", name])
            .1
            .trim_end_matches('\n')
            .to_owned()
    };
    for name in ae::theme::LAYOUT_OPTIONS {
        assert!(
            session(name).is_empty(),
            "{name} was written on a session whose look is off"
        );
    }
    // Every window, the monitor window included — that one was dressed by hand
    // before the look existed, and it is the regression this test names. The
    // plumbing identity is not a look option and remains present so a custom
    // status line can distinguish that window without relying on its name.
    let (_, windows) = rig.tmux(&["list-windows", "-t", "lnoff", "-F", "#{window_name}"]);
    assert!(
        windows.lines().any(|name| name == "ae-monitor"),
        "the monitor window is part of the scene: {windows}"
    );
    for window in ["lnoff:0", "lnoff:ae-monitor"] {
        for name in ae::theme::window_option_names() {
            let (_, value) = rig.tmux(&["show-options", "-wv", "-t", window, name.as_str()]);
            assert!(
                value.trim().is_empty(),
                "{name} was written on {window} with the look off: {value}"
            );
        }
    }
    let (_, plumbing) = rig.tmux(&[
        "show-options",
        "-wv",
        "-t",
        "lnoff:ae-monitor",
        ae::theme::WINDOW_PLUMBING_OPTION,
    ]);
    assert_eq!(plumbing.trim(), "1");
    // And the FACTS are all there, so a hand-written status line can read them.
    assert_eq!(session(ae::theme::LOOK_OPTION), "off");
    assert_eq!(session(ae::theme::PALETTE_OPTION), "darcula");
    assert!(!session(ae::theme::ATTENTION_GLYPH_OPTION).is_empty());
    assert!(!session(ae::theme::PATHS_OPTION).is_empty());

    // Input policy is not part of the look: the capability-selected status
    // bindings and picker hotkey remain.
    assert_ae_status_bindings(&rig);
}

/// A launch that starts NO watchdog says so where the health segment goes.
///
/// `watchdog = false` used to leave that cell blank forever, which reads like a
/// bar still filling in rather than a deliberate setting — the session looked
/// broken and nothing on it said why.
#[test]
fn a_launch_with_no_watchdog_says_nothing_is_watching_the_session() {
    if skip() {
        return;
    }
    // `IDLE_CONFIG` carries `watchdog = false`, which is the case under test.
    let rig = Rig::idle("wdoff");
    let (code, stdout, stderr) = rig.launch(&["--local", "wdoff"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let session = |name: &str| {
        rig.tmux(&["show-options", "-v", "-t", "wdoff", name])
            .1
            .trim()
            .to_owned()
    };
    let look = ae::theme::Look::DEFAULT;
    assert_eq!(
        session(ae::tmux::WATCHDOG_STATUS_OPTION),
        ae::theme::watchdog_off_segment(&look),
        "the cell a health segment would fill says nothing is measuring this session"
    );
    // And the launch seed is on it, so the session is a row on every strip from
    // the moment it exists — there is no daemon coming to write one.
    for (option, value) in ae::theme::seed_options(&look) {
        assert_eq!(
            session(&option),
            value,
            "{option} must carry the launch seed"
        );
    }
}

/// `AE_NO_AUTOSTART=1` is ENV-SCOPED: it suppresses the watchdog for the launch
/// that carries it and is never persisted, so the next build of the same
/// session starts the watchdog its settings ask for.
///
/// And the suppressed launch, back against the NOW-running session, must not
/// paint the off mark over the live daemon — that is a false observable, and
/// the pane a daemon already owns keeps its verdicts.
#[test]
fn a_resume_without_autostart_starts_the_watchdog_the_settings_ask_for() {
    if skip() {
        return;
    }
    let rig = Rig::idle("lnnoautoresume");
    assert!(
        std::fs::write(
            &rig.config,
            "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nlead = idle\n\n\
             [workspace]\nmain = lead\nlayout = vertical\nwatchdog = true\n",
        )
        .is_ok(),
        "a config that ASKS for the watchdog"
    );
    let dir = rig.home.join("sessions").join("lnnoautoresume");

    // The launch the operator suppressed: no watchdog pane, no daemon.
    let mut suppressed = rig.launch_command_no_autostart(&["--local", "lnnoautoresume"]);
    let out = suppressed
        .output()
        .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !rig.panes("lnnoautoresume")
            .iter()
            .any(|(_, _, agent)| agent == "_watchdog"),
        "setup: the suppressed launch starts no watchdog"
    );

    // A stopped session is what a resume REBUILDS; a running one reattaches.
    stop(&rig, "lnnoautoresume");

    // The same launch, without the variable: the settings decide again.
    let (code, stdout, stderr) = rig.launch(&["--local", "lnnoautoresume"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        rig.panes("lnnoautoresume")
            .iter()
            .any(|(_, _, agent)| agent == "_watchdog"),
        "a resume without the variable starts the watchdog the settings ask for"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while ae::watchdog_glue::read_pid(&dir).is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        ae::watchdog_glue::read_pid(&dir).is_some(),
        "the watchdog daemon published its pid"
    );

    // Back WITH the suppression against the running session: the live daemon
    // keeps its verdicts.
    let mut again = rig.launch_command_no_autostart(&["--local", "lnnoautoresume"]);
    let out = again
        .output()
        .unwrap_or_else(|why| panic!("the ae binary should run: {why}"));
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (ok, status) = rig.tmux(&[
        "show-options",
        "-v",
        "-t",
        "lnnoautoresume",
        ae::tmux::WATCHDOG_STATUS_OPTION,
    ]);
    assert!(ok, "{status}");
    assert_ne!(
        status.trim(),
        ae::theme::watchdog_off_segment(&ae::theme::Look::DEFAULT),
        "a suppressed re-launch must not claim a live watchdog is off: {status}"
    );
}

#[test]
fn an_agent_named_ae_monitor_keeps_its_window_while_the_plumbing_window_stays_hidden() {
    if skip() {
        return;
    }
    let rig = Rig::idle("monitor-name");
    let config = "[profiles]\nidle = \"sleep 600\"\n\n[roster]\nae-monitor = idle\n\n\
                  [workspace]\nmain = ae-monitor\nlayout = vertical\nwatchdog = false\n";
    assert!(
        std::fs::write(&rig.config, config).is_ok(),
        "a valid agent name that matches the plumbing window"
    );
    rig.without_chat();
    let (code, stdout, stderr) = rig.launch(&["--local", "monitor-name"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let (_, windows) = rig.tmux(&[
        "list-windows",
        "-t",
        "monitor-name",
        "-F",
        "#{window_index}|#{window_name}|#{@ae_window_plumbing}",
    ]);
    assert!(
        windows.lines().any(|line| line == "0|ae-monitor|"),
        "{windows}"
    );
    assert!(
        windows.lines().any(|line| line == "99|ae-monitor|1"),
        "{windows}"
    );

    let (_, format) = rig.tmux(&[
        "show-options",
        "-v",
        "-t",
        "monitor-name",
        "status-format[0]",
    ]);
    let (_, drawn) = rig.tmux(&[
        "display-message",
        "-p",
        "-t",
        "monitor-name:0",
        "-F",
        format.trim_end(),
    ]);
    assert!(
        drawn.contains("0:ae-monitor"),
        "agent window missing: {drawn}"
    );
    assert!(!drawn.contains("99:ae-monitor"), "plumbing leaked: {drawn}");
}

/// The status bar is AE-OWNED, SESSION-SCOPED, and its first line still
/// RENDERS.
#[test]
fn the_status_bar_is_ae_owned_and_its_first_line_still_renders() {
    if skip() {
        return;
    }
    let rig = Rig::idle("bar");
    rig.without_chat();
    let (code, stdout, stderr) = rig.launch(&["--local", "lnbar"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let option = |name: &str| {
        rig.tmux(&["show-options", "-v", "-t", "lnbar", name])
            .1
            .trim_end_matches('\n')
            .to_owned()
    };
    // Line 0 is ae's own: the windows and the right-hand facts. The session
    // NAME is not on it — the fleet strip on line 1 names
    // every session and raises this one — so the format depends on the look
    // alone. The watch segment is a user option at the END, referenced exactly
    // once, so a watchdog restart cannot double it.
    let zero = option("status-format[0]");
    assert!(zero.starts_with("#[align=left]#[nobold"), "{zero}");
    assert!(!zero.contains("#{@ae_attn_style}"), "{zero}");
    assert!(!zero.contains("#{@ae_attn_glyph}"), "{zero}");
    assert!(!zero.contains("lnbar"), "{zero}");
    assert!(zero.contains("#{window_name}"), "{zero}");
    assert!(zero.contains("#{@ae_window_agents}"), "{zero}");
    assert!(zero.contains("#{@ae_branch_status}"), "{zero}");
    assert_eq!(
        zero.matches("#{@ae_watchdog_status}").count(),
        1,
        "exactly one watch reference: {zero}"
    );
    assert!(!zero.contains("#("), "no format ever shells out: {zero}");
    // Line 1 is the fleet strip and the core version. Agents live in their
    // window entries on line 0.
    let one = option("status-format[1]");
    assert!(one.contains("#{@ae_fleet_strip}"), "{one}");
    assert!(!one.contains(concat!("@ae_agents_", "status")), "{one}");
    // PRESENT is not RENDERED. Both lines are drawn and read back, because a
    // format that tmux cannot expand does not fail — it prints the source text,
    // and a bar with `#{` still in it is a broken bar that a "contains the
    // session name" assertion would happily pass.
    let render = |index: u8| {
        rig.tmux(&[
            "display-message",
            "-p",
            "-t",
            "lnbar:0",
            &format!("#{{T:status-format[{index}]}}"),
        ])
        .1
    };
    let drawn = render(0);
    assert!(
        !drawn.contains("#{"),
        "line 0 left a format unexpanded: {drawn:?}"
    );
    assert!(
        drawn.contains("lead"),
        "line 0 draws the window's agent rather than a blank line: {drawn:?}"
    );
    assert!(
        drawn.contains("0:lead"),
        "the fallback window name is its single agent: {drawn:?}"
    );
    assert!(
        drawn.contains("range=window|0"),
        "the window entry is a click target: {drawn:?}"
    );
    // The attention seed remains published for borders, menus, and fleet
    // strip, but line 0 starts directly with the window list.
    // Both watchdog-owned surfaces render their option values. The rig runs no
    // watchdog, so seed them directly.
    let (set, why) = rig.tmux(&[
        "set-option",
        "-t",
        "lnbar",
        ae::theme::FLEET_STRIP_OPTION,
        "FLEETMARK lnbar",
    ]);
    assert!(set, "seeding fleet strip: {why}");
    let (set, why) = rig.tmux(&[
        "set-option",
        "-w",
        "-t",
        "lnbar:0",
        ae::theme::WINDOW_AGENTS_OPTION,
        "AGENTMARK lead",
    ]);
    assert!(set, "seeding window agents: {why}");
    let agents = render(0);
    assert!(agents.contains("0:AGENTMARK lead"), "{agents:?}");
    let strip = render(1);
    assert!(
        !strip.contains("#{"),
        "line 1 left a format unexpanded: {strip:?}"
    );
    assert!(
        strip.contains("FLEETMARK lnbar"),
        "line 1 draws the fleet strip: {strip:?}"
    );
}

/// The per-window half of the look, and the tables ae must never write.
#[test]
fn the_window_half_of_the_look_is_stamped_per_window_and_never_globally() {
    if skip() {
        return;
    }
    let rig = Rig::idle("winlook");
    let (code, stdout, stderr) = rig.launch(&["--local", "lnwin"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");

    let option = |name: &str| {
        rig.tmux(&["show-options", "-v", "-t", "lnwin", name])
            .1
            .trim_end_matches('\n')
            .to_owned()
    };
    // Stamped on the WINDOW, because tmux keeps pane-border and menu styles
    // there — and a `set -t <session>` would reach only the current window.
    let window = |name: &str| {
        rig.tmux(&["show-options", "-wv", "-t", "lnwin:0", name])
            .1
            .trim_end_matches('\n')
            .to_owned()
    };
    assert_eq!(window("pane-border-status"), "top");
    assert_eq!(window("pane-border-lines"), "heavy");
    assert!(
        window("pane-border-format").contains("#{@ae_agent_label}")
            && !window("pane-border-format").contains("#{@ae_profile}"),
        "the border names the agent and its state, never the profile: {}",
        window("pane-border-format")
    );
    assert_eq!(
        window("@ae_theme"),
        ae::theme::window_stamp(&ae::theme::Look::DEFAULT),
        "the stamp names the LOOK the window was dressed in, not just that it was"
    );
    assert!(!window("menu-style").is_empty(), "the picker is themed too");
    // The MONITOR window is stamped like every other one — it is the window a
    // caller once dressed by hand, and the look owns those options now.
    let monitor = rig
        .tmux(&["show-options", "-wv", "-t", "lnwin:ae-monitor", "@ae_theme"])
        .1
        .trim_end_matches('\n')
        .to_owned();
    assert_eq!(
        monitor,
        ae::theme::window_stamp(&ae::theme::Look::DEFAULT),
        "the monitor window too"
    );
    // The LOOK STAMP says what the layout was written for, which is what the
    // watchdog compares against to notice a knob turned on a live session.
    assert_eq!(option(ae::theme::LOOK_STAMP_OPTION), "23:darcula:on:on");
    // The GLOBAL tables stay the operator's — every ae option is written at
    // session or window scope, never at `-g`.
    for (flags, name) in [
        (["show-options", "-gv"], "status-format[0]"),
        (["show-options", "-gwv"], "pane-border-format"),
        (["show-options", "-gwv"], "menu-style"),
    ] {
        let (_, global) = rig.tmux(&[flags[0], flags[1], name]);
        assert!(
            !global.contains("@ae_"),
            "ae does not theme the global table: {name} = {global}"
        );
    }
}

#[test]
fn the_watchdog_pane_starts_before_a_blocked_launch_delivery_ends() {
    if skip() {
        return;
    }
    let rig = Rig::new("wdfirst", &["codex"], None);
    // The seat never draws: its resume delivery blocks the full 45 s wait.
    let silent = SILENT_AGENT.replace("__LAUNCHED__", &rig.launched.display().to_string());
    assert!(
        std::fs::write(rig.bin.join("codex"), silent).is_ok(),
        "a silent codex"
    );
    // The rig disables the watchdog; the pin needs the watchdog pane, which
    // is on by default.
    let config = format!(
        "[profiles]\ncodex = \"{}\"\n\n[roster]\nlead = codex\n\n[workspace]\nmain = lead\nlayout = vertical\n",
        rig.bin.join("codex").display()
    );
    assert!(
        std::fs::write(&rig.config, config).is_ok(),
        "a watchdog-on config"
    );

    let (code, stdout, stderr) = rig.launch(&["--local", "lnwdfirst"]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.launch_argv().is_empty(), "the first agent started");
    assert!(
        rig.tmux(&["kill-session", "-t", "=lnwdfirst"]).0,
        "the session stops"
    );

    // The resume blocks up to 45 s in the seat's readiness wait; the pin
    // watches for the watchdog pane well inside that wait, then kills the
    // child rather than serving the full 45 s. Capture starts only after
    // the deliveries, so the killed child leaks no detached `_capture-sid`.
    let mut child = rig.launch_child(&["--local", "lnwdfirst"]);
    let deadline = std::time::Instant::now() + Duration::from_secs(25);
    let mut seen = false;
    let mut alive_at_see = false;
    while std::time::Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        let (_, panes) = rig.tmux(&[
            "list-panes",
            "-s",
            "-t",
            "=lnwdfirst",
            "-F",
            "#{pane_id} #{@ae_agent}",
        ]);
        if panes.lines().any(|line| line.ends_with(" _watchdog")) {
            seen = true;
            alive_at_see = matches!(child.try_wait(), Ok(None));
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    assert!(
        seen,
        "the watchdog pane starts while the resume is still blocked in the delivery wait"
    );
    assert!(
        alive_at_see,
        "the launch was still inside the delivery wait when the watchdog pane appeared"
    );
    drop(child);
    let _ = rig.tmux(&["kill-session", "-t", "=lnwdfirst"]);
}

#[path = "startreseat_spec.rs"]
mod startreseat_spec;
// launchx characterization pins: observable launch behavior at 8f15cb91.
// Installed byte-identically at the end of tests/it/session_launch.rs.

#[test]
fn launchx_teardown_tombstones_refuse_before_lock_or_config_seed() {
    if skip() {
        return;
    }
    for (root_name, note) in [
        ("sessions", "the session state is parked under it"),
        ("worktrees", "a working copy is parked under it"),
    ] {
        let rig = Rig::idle("launchx-tombstone");
        let session = "lxTomb";
        let tombstone = rig.home.join(root_name).join(format!(".ending.{session}"));
        std::fs::create_dir_all(&tombstone).expect("parked teardown");
        std::fs::write(tombstone.join("preserved"), b"human work").expect("parked work");
        std::fs::remove_file(&rig.config).expect("unseeded global config");

        let (code, stdout, stderr) = rig.launch(&["--local", session]);
        assert_eq!(code, Some(1), "{stdout}{stderr}");
        assert!(stdout.is_empty(), "{stdout}");
        assert_eq!(
            stderr,
            format!(
                "Error: a previous teardown of '{session}' did not complete.\n       {} is standing — {note}, not under '{session}'.\n       Inspect it, then remove it by hand and retry:\n           rm -rf {}\n",
                tombstone.display(),
                tombstone.display()
            )
        );
        assert!(!rig.config.exists(), "refusal seeded config");
        assert!(!rig.dir(session).exists(), "refusal created session state");
        assert!(
            !rig.home
                .join(format!("sessions/.lifecycle.{session}.lock"))
                .exists()
        );
        assert_eq!(
            std::fs::read(tombstone.join("preserved")).expect("kept work"),
            b"human work"
        );
        assert!(!rig.sessions().contains(&session.to_owned()));
    }
}

#[test]
fn launchx_unreadable_meta_refuses_before_lock_or_seed() {
    if skip() {
        return;
    }
    let rig = Rig::idle("launchx-unreadable");
    let session = "lxUnreadable";
    std::fs::create_dir_all(rig.dir(session).join("meta")).expect("unreadable metadata node");
    std::fs::remove_file(&rig.config).expect("unseeded global config");

    let (code, stdout, stderr) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert_eq!(
        stderr,
        format!("Error: could not read metadata for '{session}'.\n")
    );
    assert!(stdout.is_empty(), "{stdout}");
    assert!(!rig.config.exists(), "refusal seeded config");
    assert!(
        !rig.home
            .join(format!("sessions/.lifecycle.{session}.lock"))
            .exists()
    );
    assert!(rig.dir(session).join("meta").is_dir());
    assert!(!rig.dir(session).join("events.jsonl").exists());
    assert!(!rig.sessions().contains(&session.to_owned()));
}

#[test]
fn launchx_ambiguous_saved_server_refuses_without_migration_or_seed() {
    if skip() {
        return;
    }
    let rig = Rig::idle("launchx-ambiguous");
    let session = "lxAmbiguous";
    std::fs::create_dir_all(rig.dir(session)).expect("saved state");
    // Partial server pair is hostile but supported input, not an absent selector.
    let before = "schema=2\nsession=lxAmbiguous\ntmux_server_kind=socket\n";
    std::fs::write(rig.dir(session).join("meta"), before).expect("partial server pair");
    std::fs::remove_file(&rig.config).expect("unseeded global config");

    let (code, stdout, stderr) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert_eq!(
        stderr,
        "Error: 'lxAmbiguous' records a tmux server ae cannot resolve — its meta rows 'tmux_server_kind' / 'tmux_server' do not name exactly one server; run 'ae doctor'.\n"
    );
    assert!(stdout.is_empty(), "{stdout}");
    assert_eq!(
        rig.meta(session),
        before,
        "refusal migrated or rewrote meta"
    );
    assert!(!rig.config.exists(), "refusal seeded config");
    assert!(
        !rig.home
            .join(format!("sessions/.lifecycle.{session}.lock"))
            .exists()
    );
    assert!(!rig.dir(session).join("events.jsonl").exists());
    assert!(!rig.sessions().contains(&session.to_owned()));
}

#[test]
fn launchx_recorded_seconds_survive_malformed_config_but_fresh_launch_refuses() {
    if skip() {
        return;
    }
    let rig = Rig::idle("launchx-seconds");
    rig.without_chat();
    let base = std::fs::read_to_string(&rig.config).expect("private config");
    std::fs::write(
        &rig.config,
        format!("{base}quota_every_secs = 420\nidle_nudge_secs = 421\n"),
    )
    .expect("valid initial knobs");
    let session = "lxSeconds";
    let first = rig.launch(&["--local", session]);
    assert_eq!(first.0, Some(0), "{first:?}");
    assert!(rig.tmux(&["kill-session", "-t", "=lxSeconds"]).0);
    std::fs::write(
        &rig.config,
        format!("{base}quota_every_secs = broken\nidle_nudge_secs = broken\n"),
    )
    .expect("malformed current knobs");

    let resumed = rig.launch(&["--local", session]);
    assert_eq!(resumed.0, Some(0), "{resumed:?}");
    assert!(!resumed.2.contains("unsigned integer"), "{resumed:?}");
    let meta = rig.meta(session);
    assert!(
        meta.lines().any(|line| line == "quota_every_secs=420"),
        "{meta}"
    );
    assert!(
        meta.lines().any(|line| line == "idle_nudge_secs=421"),
        "{meta}"
    );

    let fresh = rig.launch(&["--local", "lxFreshSeconds"]);
    assert_eq!(fresh.0, Some(2), "{fresh:?}");
    assert_eq!(
        fresh.2,
        "Error: [workspace] quota_every_secs must be an unsigned integer in seconds; got 'broken'.\n"
    );
    assert!(!rig.dir("lxFreshSeconds").exists());
}

#[test]
fn launchx_existing_workdirs_refuse_without_overwriting_preserved_content() {
    if skip() {
        return;
    }
    for mode in ["--local", "--copy"] {
        let rig = Rig::idle("launchx-preserved-work");
        let session = "lxPreserved";
        let work = rig.home.join("worktrees").join(session);
        std::fs::create_dir_all(&work).expect("preserved working copy");
        std::fs::write(work.join("kept"), b"human work").expect("preserved content");

        let (code, stdout, stderr) = rig.launch(&[mode, session]);
        assert_eq!(code, Some(1), "{stdout}{stderr}");
        assert!(stdout.is_empty(), "{stdout}");
        let expected = if mode == "--local" {
            format!(
                "Error: working copy for '{session}' exists without session metadata — choose a new name or move that folder aside yourself.\n"
            )
        } else {
            format!(
                "Error: working copy '{}' exists without session metadata; refusing to overwrite it — choose a fresh name or remove/relocate the preserved workdir yourself.\n",
                work.display()
            )
        };
        assert_eq!(stderr, expected);
        assert_eq!(
            std::fs::read(work.join("kept")).expect("kept content"),
            b"human work"
        );
        assert!(!rig.dir(session).exists());
        assert!(!rig.sessions().contains(&session.to_owned()));
    }
}

#[test]
fn launchx_git_fallback_copies_then_resume_uses_recorded_mode_until_flag_overrides() {
    if skip() {
        return;
    }
    let rig = Rig::idle("launchx-fallback");
    rig.without_chat();
    let base = std::fs::read_to_string(&rig.config).expect("private config");
    std::fs::write(&rig.config, format!("{base}copy = local\n")).expect("local config mode");
    std::fs::write(rig.project.join("payload"), b"project bytes").expect("project content");
    let session = "lxFallback";
    let work = rig.home.join("worktrees").join(session);

    let first = rig.launch(&["--worktree", session]);
    assert_eq!(first.0, Some(0), "{first:?}");
    assert!(
        first
            .1
            .starts_with("Creating full copy...\nWorking copy ready.\n"),
        "{first:?}"
    );
    assert!(
        first
            .2
            .contains("Warning: not a git repo, falling back to full copy.\n"),
        "{first:?}"
    );
    assert_eq!(
        std::fs::read(work.join("payload")).expect("copied content"),
        b"project bytes"
    );
    assert!(rig.meta(session).lines().any(|line| line == "mode=full"));
    assert!(rig.tmux(&["kill-session", "-t", "=lxFallback"]).0);

    let resumed = rig.launch(&[session]);
    assert_eq!(resumed.0, Some(0), "{resumed:?}");
    assert!(
        resumed.1.starts_with(&format!(
            "Resuming session {session} (dir: {})...\n",
            work.display()
        )),
        "{resumed:?}"
    );
    assert!(!resumed.1.contains("Creating full copy"), "{resumed:?}");
    assert!(rig.meta(session).lines().any(|line| line == "mode=full"));
    assert!(rig.tmux(&["kill-session", "-t", "=lxFallback"]).0);
    let before = rig.meta(session);

    let overridden = rig.launch(&["--local", session]);
    assert_eq!(overridden.0, Some(1), "{overridden:?}");
    assert_eq!(
        overridden.2,
        format!(
            "Error: stopped session '{session}' exists as worktree/copy. End it first (ae end {session} --keep-history), or use a different name.\n"
        )
    );
    assert_eq!(rig.meta(session), before);
    assert_eq!(
        std::fs::read(work.join("payload")).expect("kept content"),
        b"project bytes"
    );
    assert!(!rig.sessions().contains(&session.to_owned()));
}

#[test]
fn launchx_git_worktree_failure_removes_only_new_workdir_and_never_builds() {
    if skip() {
        return;
    }
    let rig = Rig::idle("launchx-git-failure");
    git_in(&rig.project, &["init", "-q"]);
    // A real repository with unborn HEAD cannot supply a detached worktree.
    std::fs::write(rig.project.join("kept"), b"uncommitted work").expect("source content");
    let session = "lxGitFailure";
    let work = rig.home.join("worktrees").join(session);

    let (code, stdout, stderr) = rig.launch(&["--worktree", session]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert_eq!(stdout, "Creating git worktree...\n");
    assert!(
        stderr.ends_with(&format!(
            "Error: could not create a git worktree at {}\n",
            work.display()
        )),
        "{stderr}"
    );
    assert!(!stdout.contains("Working copy ready"));
    assert!(!work.exists(), "failed new working copy was left behind");
    assert!(!rig.dir(session).exists(), "build ran after copy failure");
    assert_eq!(
        std::fs::read(rig.project.join("kept")).expect("source kept"),
        b"uncommitted work"
    );
    assert!(!rig.sessions().contains(&session.to_owned()));
}
// Historical characterization of launch tmux argv at 8f15cb91; not a desired-behavior contract.
pub(super) fn launchx_trace_command(command: &mut Runner, scratch: &Path) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_else(|| panic!("test PATH"));
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("tmux"))
        .find(|file| file.is_file())
        .unwrap_or_else(|| panic!("real tmux executable"));
    let bin = scratch.join("trace-bin");
    std::fs::create_dir_all(&bin).unwrap_or_else(|why| panic!("wrapper directory: {why}"));
    let wrapper = bin.join("tmux");
    std::fs::write(
        &wrapper,
        r#"#!/usr/bin/perl
use strict;
use warnings;
use Fcntl qw(:flock);
my $log = $ENV{AE_LAUNCHX_LOG};
open(my $out, '>>', $log) or die "trace log: $!";
flock($out, LOCK_EX) or die "trace lock: $!";
my @escaped = map { my $v = $_; $v =~ s/\\/\\\\/g; $v =~ s/\t/\\t/g; $v =~ s/\n/\\n/g; $v } @ARGV;
print $out join("\t", @escaped), "\n";
close($out) or die "close trace: $!";
if ($ENV{AE_LAUNCHX_RESTAMP} && grep { $_ eq 'list-sessions' } @ARGV) {
    my $countfile = "$log.count";
    my $count = 0;
    if (open(my $old, '<', $countfile)) { $count = <$old> || 0; close($old); }
    $count++;
    open(my $new, '>', $countfile) or die "count: $!";
    print $new $count; close($new);
    if ($count == 2) {
        open(my $stamp, '>', $ENV{AE_LAUNCHX_RESTAMP}) or die "restamp: $!";
        print $stamp "1\n"; close($stamp);
    }
}
# Controlled version input selects the 3.4 and 3.5+ binding branches; all
# other calls execute real tmux on the fixture's explicit private socket.
if ($ENV{AE_LAUNCHX_VERSION} && grep { $_ eq '#{version}' } @ARGV) {
    print $ENV{AE_LAUNCHX_VERSION}, "\n";
    exit 0;
}
exec {$ENV{AE_LAUNCHX_REAL_TMUX}} $ENV{AE_LAUNCHX_REAL_TMUX}, @ARGV;
die "exec real tmux: $!";
"#,
    )
    .unwrap_or_else(|why| panic!("tmux argv wrapper: {why}"));
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
        .unwrap_or_else(|why| panic!("executable wrapper: {why}"));
    let combined = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path)))
        .unwrap_or_else(|why| panic!("wrapper PATH: {why}"));
    let log = scratch.join("launchx-trace");
    std::fs::write(&log, b"").unwrap_or_else(|why| panic!("empty trace: {why}"));
    command
        .env("PATH", combined)
        .env("AE_LAUNCHX_REAL_TMUX", real)
        .env("AE_LAUNCHX_LOG", &log);
    log
}

pub(super) fn launchx_trace_text(log: &Path, scratch: &Path, before_build: bool) -> String {
    let trace =
        std::fs::read_to_string(log).unwrap_or_else(|why| panic!("argv trace exists: {why}"));
    let core = Path::new(env!("CARGO_BIN_EXE_ae"));
    let resolved_core =
        std::fs::canonicalize(core).unwrap_or_else(|why| panic!("canonical trace core: {why}"));
    let resolved_scratch = std::fs::canonicalize(scratch)
        .unwrap_or_else(|why| panic!("canonical trace scratch: {why}"));
    let mut paths = [
        (core.display().to_string(), "<core>"),
        (resolved_core.display().to_string(), "<core>"),
        (scratch.display().to_string(), "<scratch>"),
        (resolved_scratch.display().to_string(), "<scratch>"),
    ];
    // Replace the longest spelling first: /tmp may be an alias of /private/tmp,
    // and a core path may itself be inside the fixture root.
    paths.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    if before_build {
        assert!(
            trace
                .lines()
                .any(|line| line.split('\t').any(|arg| arg == "new-session")),
            "successful create/resume never handed over to build: {trace}"
        );
    }
    let mut output = String::new();
    for line in trace.lines() {
        if before_build && line.split('\t').any(|arg| arg == "new-session") {
            break;
        }
        let mut line = line.to_owned();
        for (path, placeholder) in &paths {
            line = line.replace(path, placeholder);
        }
        // tmux ids occur both as stand-alone arguments and inside hook text.
        for mark in ['%', '$', '@'] {
            let chars: Vec<char> = line.chars().collect();
            let mut normalized = String::new();
            let mut index = 0;
            while index < chars.len() {
                if chars[index] == mark && chars.get(index + 1).is_some_and(char::is_ascii_digit) {
                    normalized.push(mark);
                    normalized.push_str("<id>");
                    index += 1;
                    while chars.get(index).is_some_and(char::is_ascii_digit) {
                        index += 1;
                    }
                } else {
                    normalized.push(chars[index]);
                    index += 1;
                }
            }
            line = normalized;
        }
        output.push_str(&line);
        output.push('\n');
    }
    output
}

#[test]
fn launchx_trace_normalizes_raw_and_resolved_fixture_paths() {
    let scratch = OwnedScratch::root("ln", "launchx-trace-paths");
    let actual_scratch = scratch.join("actual");
    std::fs::create_dir(&actual_scratch).expect("real trace scratch");
    let alias_scratch = scratch.join("alias");
    std::os::unix::fs::symlink(&actual_scratch, &alias_scratch).expect("trace scratch alias");
    let resolved_scratch = std::fs::canonicalize(&alias_scratch).expect("resolved trace scratch");
    let core = Path::new(env!("CARGO_BIN_EXE_ae"));
    let resolved_core = std::fs::canonicalize(core).expect("resolved trace core");
    let log = scratch.join("trace-paths");
    std::fs::write(
        &log,
        format!(
            "{}\t{}\t{}/sock\t{}/sock\tunchanged\n",
            core.display(),
            resolved_core.display(),
            alias_scratch.display(),
            resolved_scratch.display()
        ),
    )
    .expect("raw and resolved paths in one trace");
    assert_eq!(
        launchx_trace_text(&log, &alias_scratch, false),
        "<core>\t<core>\t<scratch>/sock\t<scratch>/sock\tunchanged\n"
    );
}

#[test]
fn launchx_trace_create_resume_and_running_reattach_match_frozen_order() {
    if skip() {
        return;
    }
    for version in ["3.4", "3.5"] {
        let rig = Rig::idle("launchx-trace");
        rig.without_chat();
        let _keeper = bare_session(&rig, &rig.sock, "keeper");
        for (label, stopped) in [("create", false), ("resume", true), ("reattach", false)] {
            if stopped {
                assert!(rig.tmux(&["kill-session", "-t", "=lxTrace"]).0);
            }
            let mut command = rig.launch_command_with_server(
                "socket",
                &rig.sock.display().to_string(),
                &["--local", "lxTrace"],
            );
            let log = launchx_trace_command(&mut command, &rig.scratch);
            command.env("AE_LAUNCHX_VERSION", version);
            let out = command.output().expect("traced launch");
            assert!(out.status.success(), "{out:?}");
            let actual = launchx_trace_text(&log, &rig.scratch, label != "reattach");
            let expected = match (label, version) {
                ("create", _) => include_str!("../fixtures/launchx/create.txt"),
                ("resume", _) => include_str!("../fixtures/launchx/resume.txt"),
                ("reattach", "3.4") => include_str!("../fixtures/launchx/reattach-3.4.txt"),
                ("reattach", "3.5") => include_str!("../fixtures/launchx/reattach-3.5.txt"),
                _ => unreachable!("closed fixture cases"),
            };
            assert_eq!(actual, expected, "{label}, controlled version {version}");
            assert!(!actual.is_empty(), "wrapper never ran");
        }
    }
}
// Legacy adoption requires the recorded main pane to belong to that session.
#[test]
fn launchx_legacy_owned_session_refuses_a_recorded_pane_from_another_session() {
    if skip() {
        return;
    }
    let rig = Rig::idle("lx-legacy-pane");
    let session = "lxLegacyPane";
    let actual_pane = bare_named_session(&rig, "default", session);
    let foreign_pane = bare_named_session(&rig, "default", "lxOtherPane");
    assert_ne!(actual_pane, foreign_pane, "distinct live panes");
    set_named_session_env(&rig, "default", session, "AE_SESSION", "1");
    set_named_session_env(
        &rig,
        "default",
        session,
        "AE_HOME",
        &rig.home.display().to_string(),
    );
    let (ok, live_before) = rig.tmux_named(
        "default",
        &[
            "list-panes",
            "-s",
            "-t",
            &format!("={session}"),
            "-F",
            "#{pane_id}",
        ],
    );
    assert!(ok, "private historical server answers");
    assert!(live_before.lines().any(|pane| pane == actual_pane));
    assert!(!live_before.lines().any(|pane| pane == foreign_pane));
    let dir = rig.dir(session);
    std::fs::create_dir_all(&dir).expect("legacy saved record");
    let before = format!("schema=2\nsession={session}\nmain_pane={foreign_pane}\nmode=local\n");
    std::fs::write(dir.join("meta"), &before).expect("wrong live pane recorded");
    std::fs::write(dir.join("preserved"), b"legacy payload").expect("saved payload");
    let config_before = std::fs::read(&rig.config).expect("existing config");
    let proposed = rig.scratch.join("uncreated-destination.sock");
    let refused = rig.launch_with_server(
        "socket",
        &proposed.display().to_string(),
        &["--local", session],
    );
    assert_eq!(refused.0, Some(1), "{refused:?}");
    assert!(refused.1.is_empty(), "{refused:?}");
    assert_eq!(
        refused.2,
        format!(
            "Error: tmux session '{session}' exists on the historical default server, but ae could not prove it belongs to this state root. Metadata was not changed.\n"
        )
    );
    assert_eq!(
        rig.meta(session),
        before,
        "refusal backfilled legacy metadata"
    );
    assert_eq!(
        std::fs::read(&rig.config).expect("config retained"),
        config_before
    );
    assert_eq!(
        std::fs::read(dir.join("preserved")).expect("payload retained"),
        b"legacy payload"
    );
    assert!(
        !dir.join("events.jsonl").exists(),
        "refusal wrote a journal"
    );
    assert!(
        !dir.join(".launch-attempt").exists(),
        "refusal stamped a launch"
    );
    assert!(!proposed.exists(), "refusal started the destination server");
    let (ok, live_after) = rig.tmux_named(
        "default",
        &[
            "list-panes",
            "-s",
            "-t",
            &format!("={session}"),
            "-F",
            "#{pane_id}",
        ],
    );
    assert!(ok);
    assert_eq!(
        live_after, live_before,
        "refusal replaced the original pane"
    );
    let (ok, other_after) = rig.tmux_named(
        "default",
        &["list-panes", "-s", "-t", "=lxOtherPane", "-F", "#{pane_id}"],
    );
    assert!(ok && other_after.lines().any(|pane| pane == foreign_pane));
}
// A config layout change applies to fresh sessions; a resume keeps its saved layout.
#[test]
fn launchx_resume_keeps_recorded_layout_when_config_changes_but_fresh_uses_config() {
    if skip() {
        return;
    }
    let rig = Rig::idle("lx-layout");
    rig.without_chat();
    let session = "lxSavedLayout";
    std::fs::write(
        &rig.config,
        format!("{}chat = off\n", lead_config("vertical", &["worker"])),
    )
    .expect("initial two-seat vertical layout");
    let first = rig.launch(&["--local", session]);
    assert_eq!(first.0, Some(0), "{first:?}");
    assert!(
        rig.meta(session)
            .lines()
            .any(|line| line == "layout=vertical")
    );
    rig.wait_for_pane_command(session, "main", "sleep");
    rig.wait_for_pane_command(session, "worker.0", "sleep");
    let _keeper = bare_session(&rig, &rig.sock, "lxLayoutKeeper");
    stop(&rig, session);
    std::fs::write(
        &rig.config,
        format!("{}chat = off\n", lead_config("horizontal", &["worker"])),
    )
    .expect("different valid layout for future sessions");
    for (name, layout, side_by_side) in [
        (session, "vertical", true),
        ("lxFreshLayout", "horizontal", false),
    ] {
        let launched = rig.launch(&["--local", name]);
        assert_eq!(launched.0, Some(0), "{launched:?}");
        let meta = rig.meta(name);
        assert!(
            meta.lines().any(|line| line == format!("layout={layout}")),
            "{name} must record {layout}: {meta}"
        );
        let (ok, geometry) = rig.tmux(&[
            "list-panes",
            "-t",
            &format!("={name}:0"),
            "-F",
            "#{pane_left}|#{pane_top}",
        ]);
        assert!(ok, "real pane geometry of {name}");
        let panes = geometry
            .lines()
            .map(|line| line.split_once('|').expect("left and top coordinates"))
            .collect::<Vec<_>>();
        assert_eq!(panes.len(), 2, "two real seats: {geometry}");
        if side_by_side {
            assert_eq!(panes[0].1, panes[1].1, "equal tops: {geometry}");
            assert_ne!(panes[0].0, panes[1].0, "recorded vertical: {geometry}");
        } else {
            assert_eq!(panes[0].0, panes[1].0, "equal left edges: {geometry}");
            assert_ne!(panes[0].1, panes[1].1, "fresh horizontal: {geometry}");
        }
    }
}
fn stopped_local(tag: &str) -> Rig {
    let mut rig = Rig::idle(tag);
    rig.without_chat();
    let first = rig.launch(&["--local", "parked"]);
    assert_eq!(first.0, Some(0), "{first:?}");
    rig.wait_for_pane_command("parked", "main", "sleep");
    let _keeper = bare_session(&rig, &rig.sock, "folderKeeper");
    stop(&rig, "parked");
    rig.project = rig.scratch.join("caller");
    std::fs::create_dir(&rig.project)
        .unwrap_or_else(|why| panic!("a distinct caller folder: {why}"));
    rig
}

fn assert_folder_refusal(rig: &Rig, detail: &str) {
    let meta = rig.dir("parked").join("meta");
    let before = std::fs::read(&meta).unwrap_or_else(|why| panic!("the original record: {why}"));
    let journal = rig.dir("parked").join("events.jsonl");
    let events =
        std::fs::read(&journal).unwrap_or_else(|why| panic!("the original journal: {why}"));
    let (code, out, err) = rig.launch(&["parked"]);
    assert_eq!(code, Some(1), "{out} {err}");
    assert!(
        err.contains("parked")
            && err.contains(detail)
            && err.contains("ae end parked --keep-history"),
        "{err}"
    );
    assert!(!rig.sessions().iter().any(|name| name == "parked"));
    assert_eq!(
        std::fs::read(meta).unwrap_or_else(|why| panic!("the retained record: {why}")),
        before
    );
    assert_eq!(
        std::fs::read(&journal).unwrap_or_else(|why| panic!("the retained journal: {why}")),
        events
    );
}

#[test]
fn foldergone_missing() {
    if skip() {
        return;
    }
    let rig = stopped_local("gone");
    let folder = rig.scratch.join("project");
    let moved = rig.scratch.join("moved");
    std::fs::rename(&folder, &moved).expect("move the folder");
    assert_folder_refusal(&rig, &folder.display().to_string());
    std::fs::rename(moved, &folder).expect("restore the folder");
    let resumed = rig.launch(&["parked"]);
    assert_eq!(resumed.0, Some(0), "{resumed:?}");
    let expected = format!("work_dir={}", folder.display());
    assert!(rig.meta("parked").lines().any(|line| line == expected));
}

#[test]
fn foldergone_file() {
    if skip() {
        return;
    }
    let rig = stopped_local("file");
    let folder = rig.scratch.join("project");
    std::fs::rename(&folder, rig.scratch.join("moved")).expect("move the folder");
    std::fs::write(&folder, "a file").expect("replace with a file");
    assert_folder_refusal(&rig, &folder.display().to_string());
}

#[test]
fn foldergone_dangling_link() {
    if skip() {
        return;
    }
    let rig = stopped_local("dangling");
    let folder = rig.scratch.join("project");
    std::fs::rename(&folder, rig.scratch.join("moved")).expect("move the folder");
    std::os::unix::fs::symlink("missing", &folder).expect("a dangling link");
    assert_folder_refusal(&rig, &folder.display().to_string());
}

#[test]
fn foldergone_no_record() {
    if skip() {
        return;
    }
    for replacement in [b"".as_slice(), b"work_dir=\n", b"work_dir=/\nwork_dir=/\n"] {
        let rig = stopped_local("damaged");
        let before = rig.meta("parked");
        let row = format!("work_dir={}\n", rig.scratch.join("project").display());
        let (head, tail) = before.split_once(&row).expect("a recorded folder");
        let damaged = [head.as_bytes(), replacement, tail.as_bytes()].concat();
        std::fs::write(rig.dir("parked").join("meta"), damaged).expect("damage the record");
        assert_folder_refusal(&rig, "records no folder");
    }
}

#[test]
fn foldergone_relative_record() {
    if skip() {
        return;
    }
    let rig = stopped_local("relative");
    let row = format!("work_dir={}\n", rig.scratch.join("project").display());
    let before = rig.meta("parked");
    let damaged = before.replace(&row, "work_dir=.\n");
    assert_ne!(before, damaged);
    std::fs::write(rig.dir("parked").join("meta"), damaged).expect("a caller-relative folder");
    assert_folder_refusal(&rig, "relative");
}

#[test]
fn foldergone_present_and_linked() {
    if skip() {
        return;
    }
    let rig = stopped_local("present");
    let folder = rig.scratch.join("project");
    let moved = rig.scratch.join("moved");
    for linked in [false, true] {
        if linked {
            std::fs::rename(&folder, &moved).expect("move the folder");
            std::os::unix::fs::symlink(&moved, &folder).expect("link the folder");
        }
        let resumed = rig.launch(&["parked"]);
        assert_eq!(resumed.0, Some(0), "{resumed:?}");
        let expected = format!("work_dir={}", folder.display());
        assert!(rig.meta("parked").lines().any(|line| line == expected));
        rig.wait_for_pane_command("parked", "main", "sleep");
        let (ok, cwd) = rig.tmux(&[
            "display-message",
            "-p",
            "-t",
            "=parked:0.0",
            "#{pane_current_path}",
        ]);
        assert!(ok, "{cwd}");
        assert_eq!(
            std::fs::canonicalize(cwd.trim()).expect("agent cwd"),
            std::fs::canonicalize(&folder).expect("recorded folder")
        );
        stop(&rig, "parked");
    }
}

// Local and managed-copy resumes preserve saved origins; empty origins use this cwd.
#[test]
fn launchx_resume_preserves_saved_origin_and_empty_origin_uses_cwd() {
    if skip() {
        return;
    }
    for (mode, stored_origin) in [
        ("--local", true),
        ("--local", false),
        ("--copy", true),
        ("--copy", false),
    ] {
        let rig = Rig::idle("lx-origin");
        rig.without_chat();
        let session = "lxSavedOrigin";
        let first = rig.launch(&[mode, session]);
        assert_eq!(first.0, Some(0), "{first:?}");
        rig.wait_for_pane_command(session, "main", "sleep");
        let _keeper = bare_session(&rig, &rig.sock, "lxOriginKeeper");
        stop(&rig, session);

        let saved_origin = rig.scratch.join("saved-origin");
        std::fs::create_dir_all(&saved_origin).expect("a distinct saved origin");
        let before = rig.meta(session);
        let work_dir = before
            .lines()
            .find(|line| line.starts_with("work_dir="))
            .expect("initial saved working directory")
            .to_owned();
        assert_eq!(
            before
                .lines()
                .filter(|line| line.starts_with("origin="))
                .count(),
            1,
            "one origin row in the initial record"
        );
        let recorded = if stored_origin {
            saved_origin.display().to_string()
        } else {
            String::new()
        };
        let changed = before.lines().fold(String::new(), |mut text, line| {
            if line.starts_with("origin=") {
                text.push_str("origin=");
                text.push_str(&recorded);
            } else {
                text.push_str(line);
            }
            text.push('\n');
            text
        });
        std::fs::write(rig.dir(session).join("meta"), changed)
            .expect("saved origin fixture, all other metadata retained");

        let resumed = rig.launch(&[mode, session]);
        assert_eq!(resumed.0, Some(0), "{resumed:?}");
        let expected = if stored_origin {
            &saved_origin
        } else {
            &rig.project
        };
        let after = rig.meta(session);
        assert!(
            after
                .lines()
                .any(|line| line == format!("origin={}", expected.display())),
            "mode={mode}, stored_origin={stored_origin}: expected origin {}; metadata: {after}",
            expected.display()
        );
        assert!(
            after.lines().any(|line| line == work_dir),
            "resume retains its saved working directory: {after}"
        );
        rig.wait_for_pane_command(session, "main", "sleep");
    }
}
// Legacy copy records without a usable work_dir reuse only an existing managed copy.
#[test]
fn launchx_legacy_copy_resume_reuses_existing_copy_and_refuses_missing_copy() {
    if skip() {
        return;
    }
    for (copy_exists, empty_row) in [(true, false), (true, true), (false, false), (false, true)] {
        let rig = Rig::idle("lx-legacy-copy");
        rig.without_chat();
        let session = "lxLegacyCopy";
        std::fs::write(rig.project.join("payload"), b"saved project bytes")
            .expect("source content");
        let first = rig.launch(&["--copy", session]);
        assert_eq!(first.0, Some(0), "{first:?}");
        rig.wait_for_pane_command(session, "main", "sleep");
        let _keeper = bare_session(&rig, &rig.sock, "lxCopyKeeper");
        stop(&rig, session);
        let work = rig.home.join("worktrees").join(session);
        assert_eq!(
            std::fs::read(work.join("payload")).expect("managed copy payload"),
            b"saved project bytes"
        );
        let before = rig.meta(session);
        assert_eq!(
            before
                .lines()
                .filter(|line| line.starts_with("work_dir="))
                .count(),
            1
        );
        let legacy = before.lines().fold(String::new(), |mut text, line| {
            if line.starts_with("work_dir=") {
                if empty_row {
                    text.push_str("work_dir=\n");
                }
            } else {
                text.push_str(line);
                text.push('\n');
            }
            text
        });
        std::fs::write(rig.dir(session).join("meta"), &legacy).expect("legacy copy record");
        if !copy_exists {
            std::fs::remove_dir_all(&work).expect("remove this fixture's managed copy");
        }
        let journal = rig.dir(session).join("events.jsonl");
        let journal_before = std::fs::read(&journal).ok();
        let resumed = rig.launch(&[session]);
        if copy_exists {
            assert_eq!(resumed.0, Some(0), "empty_row={empty_row}: {resumed:?}");
            assert!(
                resumed.1.starts_with(&format!(
                    "Resuming session {session} (dir: {})...\n",
                    work.display()
                )),
                "{resumed:?}"
            );
            assert!(!resumed.1.contains("Creating full copy"), "{resumed:?}");
            assert_eq!(
                std::fs::read(work.join("payload")).expect("preserved payload"),
                b"saved project bytes"
            );
            rig.wait_for_pane_command(session, "main", "sleep");
            let (_, cwd) = rig.tmux(&[
                "display-message",
                "-p",
                "-t",
                &format!("={session}:0.0"),
                "#{pane_current_path}",
            ]);
            assert_eq!(
                std::fs::canonicalize(cwd.trim()).expect("agent cwd"),
                std::fs::canonicalize(&work).expect("managed copy")
            );
        } else {
            assert_eq!(resumed.0, Some(1), "empty_row={empty_row}: {resumed:?}");
            assert_eq!(
                resumed.2,
                format!(
                    "Error: '{session}' records its working copy at {} but it is gone — restore that folder, then retry. ae end refuses too while it is gone\n",
                    work.display()
                )
            );
            assert!(resumed.1.is_empty(), "{resumed:?}");
            assert_eq!(rig.meta(session), legacy, "refusal preserves metadata");
            assert_eq!(
                std::fs::read(&journal).ok(),
                journal_before,
                "refusal preserves journal"
            );
            assert!(!work.exists(), "refusal never recreates the copy");
            assert!(
                !rig.sessions().contains(&session.to_owned()),
                "refusal never builds tmux session"
            );
        }
    }
}

#[path = "buildx_spec.rs"]
mod buildx_spec;

#[path = "launchx2_spec.rs"]
mod launchx2_spec;

#[path = "startlock.rs"]
mod startlock;

#[path = "launchsplit_spec.rs"]
mod launchsplit_spec;

#[path = "orch_s3a_spec.rs"]
mod orch_s3a_spec;

#[path = "launchsplit_lock_spec.rs"]
mod launchsplit_lock_spec;

#[path = "launchsplit_repair_spec.rs"]
mod launchsplit_repair_spec;

/// `--from` into a NEW name takes the archive's goal as the child's own `goal=` and says so
/// (#72). The archive is a REAL one the publisher wrote from a session that held a goal. The
/// seed journals no `goal` event: `session_notice::due` reads a seat with no `launch_time`
/// (a tool that stamps none) as older than any goal record, so such an event would be told
/// to the seat as a change.
#[test]
fn from_into_a_new_name_takes_the_archives_goal_and_says_so() {
    const AID: &str = "e795c9e9-1111-2222-3333-444455556677";
    const GOAL: &str = "ship the --from goal fix";
    if skip() {
        return;
    }
    let rig = Rig::new("fromgoal", &["claude"], None);
    let source = rig.home.join("sessions").join("fromold");
    assert!(
        std::fs::create_dir_all(source.join("messages")).is_ok()
            && std::fs::create_dir_all(rig.home.join("archive")).is_ok(),
        "a source session and an archive root"
    );
    assert!(
        std::fs::write(
            source.join("meta"),
            format!(
                "session=fromold\nsession_id={AID}\nsession_id_origin=session\nmode=worktree\n\
                 origin=/some/origin\nlayout=vertical\nae_version=0.2.13\nparent_archive_id=-\n\
                 goal={GOAL}\nagent.main=cl:lead:sid-xyz\nagent_bin.main=claude\n"
            ),
        )
        .is_ok(),
        "the source meta"
    );
    assert!(
        std::fs::write(
            source.join("memo.tsv"),
            "ts1\tcl:lead\thandover\tpicking up\n"
        )
        .is_ok(),
        "a memo"
    );
    assert!(
        std::fs::write(source.join("events.jsonl"), "").is_ok(),
        "an events file"
    );
    let published = ae()
        .arg("_archive-publish")
        .arg(&source)
        .args(["not-managed", "-", "-", "-", "2026-08-28T10:00:00Z"])
        .output()
        .unwrap_or_else(|why| panic!("the publisher should run: {why}"));
    assert_eq!(
        published.status.code(),
        Some(0),
        "setup publish: {}",
        String::from_utf8_lossy(&published.stderr)
    );

    let (code, stdout, stderr) = rig.launch(&["--local", "fromchild", "--from", AID]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stderr.contains(&format!(
            "goal inherited from archive {AID}; use goal --clear to drop"
        )),
        "the launch says where the goal came from:\n{stderr}"
    );
    let meta = rig.meta("fromchild");
    assert!(
        meta.lines().any(|line| line == format!("goal={GOAL}")),
        "the child holds the archive's goal:\n{meta}"
    );
    let events =
        std::fs::read_to_string(rig.dir("fromchild").join("events.jsonl")).unwrap_or_default();
    assert!(
        !events.contains("\"action\":\"goal\""),
        "the seed journals no goal event:\n{events}"
    );
}

#[path = "codexfast_spec.rs"]
mod codexfast_spec;

#[path = "deadresume_spec.rs"]
mod deadresume_spec;

#[path = "claude_direct_spec.rs"]
mod claude_direct_spec;

#[path = "direct_spec.rs"]
mod direct_spec;

#[path = "bcrash_start_spec.rs"]
mod bcrash_start_spec;

#[path = "bdoctor_start_spec.rs"]
mod bdoctor_start_spec;

#[test]
fn consent2354_session_resume_reports_the_held_exact_conversation() {
    if skip() {
        return;
    }
    for listed in [false, true] {
        consent_session_resume(listed);
    }
}

#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
fn consent_session_client(rig: &Rig) {
    let store = rig.scratch.join("consent-client-home");
    std::fs::create_dir_all(&store).expect("test-only account store");
    let input = std::fs::read_to_string(&rig.config).expect("fixture config");
    let command = format!("claude = \"{}\"", rig.bin.join("claude").display());
    assert!(input.contains(&command));
    let config = input.replace(&command, "claude = copy-same-client");
    std::fs::write(&rig.config, format!("{config}account_copy = copy-same-client\n[clients]\ncopy-same-client = {} config_home={}\n", rig.bin.join("claude").display(), store.display())).expect("allow-listed unchanged client");
}

#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
fn consent_session_playback(rig: &Rig) -> PathBuf {
    let frame = rig.scratch.join("consent-frame");
    let receipt = rig.scratch.join("consent-input");
    std::fs::write(
        &frame,
        include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-team-80x24.txt"),
    )
    .expect("measured frame");
    let fake = rig.bin.join("claude");
    let original = std::fs::read_to_string(&fake).expect("launch fake");
    let draw = format!(
        r#"if (grep {{ $_ eq '--resume' }} @ARGV) {{
    open(my $input, '>', '{}') or die;
    open(my $frame, '<:raw', '{}') or die;
    print "\e[H\e[2J";
    while (my $row = <$frame>) {{ $row =~ s/\n\z//; print "$row\r\n"; }}
    close($frame);
    while (1) {{
        my $ready = ''; vec($ready, fileno(STDIN), 1) = 1;
        if (select($ready, undef, undef, 0.05) > 0) {{
            last unless sysread(STDIN, my $chunk, 4096);
            syswrite($input, $chunk);
        }}
        if (-e '{}') {{ unlink '{}'; open(my $done, '>', '{}') or die; close($done); }}
    }}
    exit 0;
}}"#,
        receipt.display(),
        frame.display(),
        receipt.with_extension("drain").display(),
        receipt.with_extension("drain").display(),
        receipt.with_extension("drained").display(),
    );
    let changed = original.replacen("my $border =", &format!("{draw}\nmy $border ="), 1);
    assert_ne!(changed, original);
    std::fs::write(&fake, changed).expect("modal-on-exact-resume fake");

    receipt
}

/// Launch `session`, keep its conversation and stop it. Its next launch resumes that conversation
/// and is held at the account-consent dialog. Answers the conversation, its store and the receipt.
#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
fn consent_session_held(rig: &Rig, session: &str) -> (String, String, PathBuf) {
    let (code, out, err) = rig.launch(&["--local", session]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    let meta = rig.meta(session);
    let sid = meta
        .lines()
        .find_map(|line| line.strip_prefix("harness_session.main="))
        .expect("recorded claude conversation");
    let recorded_home = meta
        .lines()
        .find_map(|line| line.strip_prefix("config_home.main="))
        .expect("recorded tool store");
    let home = recorded_home
        .strip_prefix("implicit:")
        .unwrap_or(recorded_home);
    let work = std::fs::canonicalize(&rig.project).expect("physical work dir");
    let project = Path::new(home)
        .join("projects")
        .join(ae::carry::project_key(&work));
    std::fs::create_dir_all(&project).expect("transcript dir");
    std::fs::write(project.join(format!("{sid}.jsonl")), b"{}\n").expect("transcript");
    stop(rig, session);

    let receipt = consent_session_playback(rig);
    (sid.to_owned(), home.to_owned(), receipt)
}

#[allow(
    clippy::expect_used,
    reason = "fixture setup and observation failures must fail the test"
)]
fn consent_session_resume(listed: bool) {
    let rig = Rig::new(
        if listed {
            "consentresume-listed"
        } else {
            "consentresume"
        },
        &["claude"],
        None,
    );
    if listed {
        consent_session_client(&rig);
    }
    let session = "lnconsentresume";
    let (sid, home, receipt) = consent_session_held(&rig, session);

    let (code, out, err) = rig.launch(&["--local", session]);
    let report = format!("{out}\n{err}");
    assert_eq!(code, Some(3), "{report}");
    for part in [
        "stopped at the account-consent dialog",
        "lead",
        "claude",
        "answer",
        "pane",
        "undo",
    ] {
        assert!(report.contains(part), "missing {part:?}: {report}");
    }
    assert!(
        report.contains(&home) || (listed && report.contains("copy-same-client")),
        "recorded origin is known: {report}"
    );
    assert!(!report.contains("@example.com"));
    let journal =
        std::fs::read_to_string(rig.dir(session).join("events.jsonl")).expect("session journal");
    assert!(!journal.contains("account-copy-reserved"));
    assert!(!journal.contains("@example.com"));
    assert!(!out.contains("Session 'lnconsentresume' started."), "{out}");
    assert!(
        rig.sessions().iter().any(|name| name == session),
        "session remains up"
    );
    assert!(
        rig.meta(session)
            .contains(&format!("harness_session.main={sid}\n"))
    );
    assert!(rig.launch_argv().contains(&format!("--resume {sid}")));
    let capture = crate::support::observe(
        |args| rig.tmux(args),
        &["capture-pane", "-p", "-t", session],
        std::time::Instant::now() + crate::support::SETUP_WAIT,
        |frame| frame.contains("This session belongs to another account"),
    );
    assert!(capture.contains("❯ Exit Claude Code"));
    super::reseat_carry::assert_consent_receipt_empty(&receipt);
}

const COPY_CLAIM: &str = "@work-copy-claim";

type Ended = (Option<i32>, String, String);

/// Make `dir` a project holding `files`, committed when `flag` asks for a git worktree.
fn copy_source(dir: &Path, flag: &str, files: &[(&str, &str)]) {
    std::fs::create_dir_all(dir).unwrap_or_else(|why| panic!("{}: {why}", dir.display()));
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap_or_else(|why| panic!("{name}: {why}"));
    }
    if flag == "--worktree" {
        git_in(dir, &["init", "-q"]);
        git_in(dir, &["add", "-A"]);
        git_in(dir, &["commit", "-qm", "base"]);
    }
}

/// Launch `session` from `source` and hold it after it saw no working copy at its
/// destination and before it creates one. Run `meanwhile`, then let the launch end.
fn late_claim<T>(
    rig: &Rig,
    flag: &str,
    session: &str,
    source: &Path,
    meanwhile: impl FnOnce(&Path) -> T,
) -> (T, Ended) {
    let gate = rig.scratch.join("read-gate");
    copy_source(&gate, "", &[(COPY_CLAIM, "")]);
    let source = source.display().to_string();
    let server = rig.sock.display().to_string();
    let armed = Instant::now();
    let mut child = rig
        .launch_command_with_server("socket", &server, &[flag, session, "--dir", &source])
        .env("AE_TEST_APP_READ_GATE", &gate)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|why| panic!("the late launch should start: {why}"));
    let line = format!("held {COPY_CLAIM}\n");
    while std::fs::read_to_string(gate.join("trace")).unwrap_or_default() != line {
        assert!(
            matches!(child.try_wait(), Ok(None)) && armed.elapsed() < Duration::from_secs(20),
            "fixture: the late launch never reached its claim"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let work = rig.home.join("worktrees").join(session);
    assert!(!work.exists(), "fixture: the late launch saw a free name");
    let seen = meanwhile(&work);
    let held = matches!(child.try_wait(), Ok(None));
    std::fs::remove_file(gate.join(COPY_CLAIM)).unwrap_or_else(|why| panic!("release: {why}"));
    // The product's gate lets go by itself after 60 s: a slower fixture proves nothing.
    assert!(
        held && armed.elapsed() < Duration::from_secs(55),
        "fixture: the late launch was not held until its release"
    );
    let out = super::cli::bounded(child, Duration::from_mins(1))
        .unwrap_or_else(|| panic!("the late launch never ended"));
    let [said, warned] =
        [out.stdout, out.stderr].map(|text| String::from_utf8_lossy(&text).into_owned());
    (seen, (out.status.code(), said, warned))
}

/// The late launch refused at the occupied `work`, which its error names.
fn assert_claim_refused(late: &Ended, work: &Path) {
    assert_eq!(late.0, Some(1), "{late:?}");
    assert!(late.2.contains("Error: "), "{late:?}");
    assert!(late.2.contains(&work.display().to_string()), "{late:?}");
    assert!(!late.1.contains("Working copy ready"), "{late:?}");
}

/// Two real launches of one new name from two projects. The second one takes the name,
/// runs and holds an edit nobody committed; then the first one, which saw the name free,
/// goes on with `late_files`.
fn late_claim_spares_the_winner(flag: &str, session: &str, late_files: &[(&str, &str)]) {
    let rig = Rig::idle(session);
    rig.without_chat();
    let work = rig.home.join("worktrees").join(session);
    let late_source = rig.scratch.join("late-source");
    copy_source(&rig.project, flag, &[("payload", "winner source")]);
    copy_source(&late_source, flag, late_files);
    let format = "#{session_name}|#{session_created}|#{pane_id}|#{pane_pid}";
    let panes = || rig.tmux(&["list-panes", "-a", "-F", format]);
    let (before, late) = late_claim(&rig, flag, session, &late_source, |work| {
        let won = rig.launch(&[flag, session]);
        assert_eq!(won.0, Some(0), "fixture: the winner starts: {won:?}");
        rig.wait_for_pane_command(session, "main", "sleep");
        copy_source(work, "", &[("payload", "winner edit")]);
        copy_source(&work.join("notes"), "", &[("kept", "winner notes")]);
        (super::cli::byte_tree(work), rig.meta(session), panes())
    });

    let payload = std::fs::read_to_string(work.join("payload")).ok();
    assert_eq!(payload.as_deref(), Some("winner edit"), "{flag}: {late:?}");
    assert_eq!(super::cli::byte_tree(&work), before.0, "{flag}: {late:?}");
    assert_claim_refused(&late, &work);
    assert_eq!(rig.meta(session), before.1, "the winner's record");
    assert_eq!(panes(), before.2, "the winner's seats and no other session");
}

#[test]
fn a_late_full_copy_never_overwrites_the_copy_that_won_its_name() {
    if !skip() {
        let files = [("late-only", "late source"), ("payload", "late source")];
        late_claim_spares_the_winner("--copy", "lxLateOver", &files);
    }
}

/// The late source holds a file where the winner has a directory, so its copy fails.
#[test]
fn a_late_full_copy_that_fails_never_removes_the_copy_that_won_its_name() {
    if !skip() {
        late_claim_spares_the_winner("--copy", "lxLateFail", &[("notes", "late source")]);
    }
}

#[test]
fn a_late_git_worktree_never_removes_the_copy_that_won_its_name() {
    if !skip() {
        late_claim_spares_the_winner("--worktree", "lxLateGit", &[("payload", "late source")]);
    }
}

/// A winner that has only just created its directory owns it already.
#[test]
fn a_late_copy_refuses_a_claim_that_is_still_empty() {
    if !skip() {
        let rig = Rig::idle("lxLateEmpty");
        copy_source(&rig.project, "", &[("payload", "late source")]);
        let (work, late) = late_claim(&rig, "--copy", "lxLateEmpty", &rig.project, |work| {
            copy_source(work, "", &[]);
            work.to_path_buf()
        });
        let found = super::cli::byte_tree(&work);
        assert!(found.is_empty(), "{found:?} {late:?}");
        assert_claim_refused(&late, &work);
        assert!(!rig.dir("lxLateEmpty").exists() && rig.sessions().is_empty());
    }
}

/// CONTROL: with nobody else there, the same held launch makes its copy and starts.
#[test]
fn a_held_copy_takes_a_name_that_stays_free() {
    if !skip() {
        let rig = Rig::idle("lxLateFree");
        copy_source(&rig.project, "", &[("payload", "late source")]);
        let (work, late) = late_claim(
            &rig,
            "--copy",
            "lxLateFree",
            &rig.project,
            Path::to_path_buf,
        );
        assert_eq!(late.0, Some(0), "{late:?}");
        assert!(work.join("payload").is_file() && rig.sessions() == ["lxLateFree"]);
    }
}
