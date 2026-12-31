//! `_end`, `_stop` and `_compact` — the whole lifecycle operations, against a
//! REAL tmux server on its own socket.
//!
//! The ORDER is what is proven here, because the order is the contract:
//!
//! * an end that keeps its history ARCHIVES the session and only then removes
//!   it;
//! * an end whose archive cannot be published leaves EVERYTHING on disk — the
//!   session dir, its meta, its memory — even though the session was already
//!   stopped by then. ae never deletes a session it could not capture;
//! * `--purge-history` writes no archive at all;
//! * `stop` destroys nothing: the session dir and its meta survive;
//! * `compact` crosses the boundary and hands the relaunch the FROZEN roster,
//!   not a config re-read after the fact.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "fixtures build and inspect real directories and tmux servers; the \
              capability boundary is about what PRODUCT code may reach"
)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::cli::{OwnedScratch, ae, bounded};
use super::parity::{Invocation, capture::ExitOutcome, capture::raw};
use super::phase2::{capture_tmux, run_tmux};
use super::support::{SETUP_WAIT, WITNESS_WAIT, evidence, first_pane, observe};
#[path = "bcrash_stop_spec.rs"]
mod bcrash_stop_spec;
#[path = "lifecycle_compactrun_fresh_spec.rs"]
mod compactrun_fresh_spec;
#[path = "lifecycle_compactrun_spec.rs"]
mod compactrun_spec;
#[path = "lifecycle_endlocked_spec.rs"]
mod endlocked_spec;
#[path = "lifecycle_endown_spec.rs"]
mod endown_spec;
#[path = "lifecycle_endrecord_spec.rs"]
mod endrecord_spec;
#[path = "lifecycle_endrun_spec.rs"]
mod endrun_spec;
#[path = "lifecycle_guard_spec.rs"]
mod guard_spec;
#[path = "lifefeed_rename_spec.rs"]
mod lifefeed_rename_spec;
#[path = "lifecycle_purgeguard_spec.rs"]
mod purgeguard_spec;
#[path = "lifecycle_rebootkeep_spec.rs"]
mod rebootkeep_spec;
#[path = "renamelocked_live_spec.rs"]
mod renamelocked_live_spec;
#[path = "lifecycle_retain_spec.rs"]
mod retain_spec;
#[path = "lifecycle_runstop_census_spec.rs"]
mod runstop_census_spec;
#[path = "lifecycle_runstop_orphan_spec.rs"]
mod runstop_orphan_spec;
#[path = "lifecycle_runstop_pipe_spec.rs"]
mod runstop_pipe_spec;
#[path = "lifecycle_runstop_spec.rs"]
mod runstop_spec;
#[path = "lifecycle_stop_sole_uuid_spec.rs"]
mod stop_sole_uuid;
#[path = "lifecycle_transact_spec.rs"]
mod transact_spec;

const UUID: &str = "33333333-3333-3333-3333-333333333333";

/// What a bare `stop` prints when no caller resolves: the cause ae found on one
/// line, then the unchanged usage.
fn stop_gap(cause: &str) -> String {
    format!(
        "Error: with no session name, ae stop needs a pane ae can resolve (--pane <id>); {cause}.\n\
         Usage: _stop <session-name|all> [-y] [--self] [--reason <text>]\n"
    )
}

/// One isolated `AE_HOME` with its own tmux server and one live local session.
struct Rig {
    home: PathBuf,
    sock: PathBuf,
    name: String,
    dir: PathBuf,
    pane: String,
}

impl Rig {
    /// A live session named `lc<tag>` whose meta points at this rig's socket.
    fn new(tag: &str) -> Self {
        let home = OwnedScratch::root("lc", tag).keep();
        let name = format!("lc{tag}");
        let dir = home.join("sessions").join(&name);
        std::fs::create_dir_all(&dir).expect("a session dir");
        let config = home.join("config");
        std::fs::write(
            &config,
            "[profiles]\nfake = \"sh\"\n\n[roster]\nfake = fake\n\n[workspace]\nmain = fake\nlayout = vertical\n",
        )
        .expect("a config");
        let mut rig = Self {
            home: home.clone(),
            sock: home.join("s"),
            name: name.clone(),
            dir: dir.clone(),
            pane: String::new(),
        };
        assert!(
            rig.tmux(&["-f", "/dev/null", "new-session", "-d", "-s", &name, "sh"])
                .0,
            "the session starts"
        );
        let main_pane = first_pane(
            |args| rig.tmux(args),
            &["-s", "-t", &name],
            Instant::now() + SETUP_WAIT,
        );
        assert!(
            rig.tmux(&["set-option", "-p", "-t", &main_pane, "@ae_agent", "lead"])
                .0
        );
        assert!(
            rig.tmux(&[
                "set-environment",
                "-g",
                "AE_HOME",
                &home.display().to_string(),
            ])
            .0,
            "the server-owned continuation inherits the isolated state root"
        );
        std::fs::write(
            dir.join("meta"),
            format!(
                "session={name}\nsession_id={UUID}\nsession_id_origin=session\nwork_dir={}\n\
                 origin={}\nmode=local\nlayout=vertical\nconfig={}\nmain_pane={main_pane}\n\
                 tmux_server_kind=socket\ntmux_server={}\nschema=2\nseat.main=lead\n\
                 profile.main=fake\nagent_bin.main=sh\n",
                home.display(),
                home.display(),
                config.display(),
                rig.sock.display(),
            ),
        )
        .expect("a v2 meta");
        rig.pane = main_pane;
        rig
    }

    fn tmux(&self, tail: &[&str]) -> (bool, String) {
        self.tmux_at(&self.sock, tail)
    }

    fn tmux_at(&self, socket: &Path, tail: &[&str]) -> (bool, String) {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Socket(socket.to_path_buf()),
        ));
        args.extend(tail.iter().map(|arg| (*arg).to_owned()));
        run_tmux(&args, &self.home)
    }

    /// Run one core subcommand under this rig's `AE_HOME`, bounded.
    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        self.run_from(args, None)
    }

    /// Run the human-facing binary as if it were invoked in this rig's pane.
    fn run_inside(&self, args: &[&str]) -> (Option<i32>, String, String) {
        self.run_from(args, Some((&self.sock, &self.pane)))
    }

    /// Run as a caller pane on an explicitly chosen server.
    fn run_from(
        &self,
        args: &[&str],
        caller: Option<(&Path, &str)>,
    ) -> (Option<i32>, String, String) {
        let mut cmd = ae();
        cmd.env("AE_HOME", &self.home);
        if let Some((socket, pane)) = caller {
            cmd.env("TMUX", format!("{},fixture,0", socket.display()));
            cmd.env("TMUX_PANE", pane);
            cmd.env("AE_TMUX_SERVER_KIND", "socket");
            cmd.env("AE_TMUX_SERVER", &self.sock);
        } else {
            cmd.env_remove("TMUX");
            cmd.env_remove("TMUX_PANE");
        }
        for arg in args {
            cmd.arg(arg);
        }
        let out = bounded(
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("the ae binary should run"),
            Duration::from_secs(30),
        )
        .expect("the core returned");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Run one core subcommand under this rig's `AE_HOME`, bounded, with extra
    /// environment — the boot-proof seam's `AE_TEST_BOOT_TIME`.
    fn run_with_env(&self, extra: &[(&str, &str)], args: &[&str]) -> (Option<i32>, String, String) {
        let mut cmd = ae();
        cmd.env("AE_HOME", &self.home);
        cmd.env_remove("TMUX");
        cmd.env_remove("TMUX_PANE");
        for (key, value) in extra {
            cmd.env(key, value);
        }
        for arg in args {
            cmd.arg(arg);
        }
        let out = bounded(
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("the ae binary should run"),
            Duration::from_secs(30),
        )
        .expect("the core returned");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Keep one real client attached to the target, hosted in another detached
    /// pane on the same isolated server. Keys sent to that host pane are raw
    /// client input, including the single-key confirmation answer.
    fn attach_client(&self) -> (String, String) {
        let controller = format!("ctl{}", self.name);
        assert!(
            self.tmux(&["set-option", "-t", &self.name, "detach-on-destroy", "off",])
                .0,
            "the client remains attached after the target is destroyed"
        );
        let command = format!(
            "exec env TMUX= tmux -S {} attach -t ={}",
            self.sock.display(),
            self.name
        );
        assert!(
            self.tmux(&["new-session", "-d", "-s", &controller, &command])
                .0,
            "the controller pane starts"
        );
        let controller_pane = first_pane(
            |args| self.tmux(args),
            &["-t", &format!("={controller}")],
            Instant::now() + SETUP_WAIT,
        );
        let (client, _) = self.client_on(&self.name);
        (controller_pane, client)
    }

    /// The name and the process of a client on `session`, once there is one.
    #[track_caller]
    fn client_on(&self, session: &str) -> (String, String) {
        evidence(&format!("a client on {session}"), || {
            let (_, clients) = self.tmux(&[
                "list-clients",
                "-F",
                "#{client_name}|#{client_pid}|#{client_session}",
            ]);
            let found = clients.lines().find_map(|line| {
                let mut fields = line.split('|');
                let (name, pid, on) = (fields.next()?, fields.next()?, fields.next()?);
                (on == session && !name.is_empty() && !pid.is_empty())
                    .then(|| (name.to_owned(), pid.to_owned()))
            });
            found.ok_or(clients)
        })
    }

    /// The screen of `pane`, once it shows `text`.
    #[track_caller]
    fn shown(&self, pane: &str, text: &str) -> String {
        observe(
            |args| self.tmux(args),
            &["capture-pane", "-p", "-t", pane],
            Instant::now() + WITNESS_WAIT,
            |screen| screen.contains(text),
        )
    }

    fn journal(&self) -> String {
        std::fs::read_to_string(self.dir.join("events.jsonl")).unwrap_or_default()
    }

    /// The journal, once it holds a row of `action`.
    #[track_caller]
    fn journal_with(&self, action: &str) -> String {
        evidence(&format!("a {action} row"), || {
            let events = self.journal();
            if events.contains(&format!("\"action\":\"{action}\"")) {
                Ok(events)
            } else {
                Err(events)
            }
        })
    }

    /// The journal, once the end is over: it failed and recorded that, or it
    /// removed the session's state and the journal with it.
    #[track_caller]
    fn end_outcome(&self) -> String {
        evidence("the outcome of the end", || {
            let events = self.journal();
            if !exists(&self.dir) || events.contains("\"action\":\"end-result\"") {
                Ok(events)
            } else {
                Err(events)
            }
        })
    }

    /// What a complete end still lacks: the archive published, the live state
    /// and the tmux session gone.
    #[track_caller]
    fn end_gap(&self) -> Option<String> {
        let (archive, state) = (exists(&self.archive()), exists(&self.dir));
        let live = self.still_listed();
        (!archive || state || live)
            .then(|| format!("archive {archive}, live state {state}, tmux session {live}"))
    }

    /// Wait until an end is complete.
    #[track_caller]
    fn ended(&self) {
        evidence("the completed end", || self.end_gap().map_or(Ok(()), Err));
    }

    /// Whether tmux still lists the session, by a read that answered. A failed
    /// read proves nothing, unless it says that there is no server.
    #[track_caller]
    fn still_listed(&self) -> bool {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Socket(self.sock.clone()),
        ));
        args.extend(["list-sessions", "-F", "#{session_name}"].map(str::to_owned));
        evidence("an answer about the tmux sessions", || {
            let read = capture_tmux(&args, &self.home);
            if read.succeeded {
                Ok(read.stdout.lines().any(|line| line == self.name))
            } else if read.stderr.starts_with("no server running on ") {
                Ok(false)
            } else {
                Err(read.stderr)
            }
        })
    }

    fn session_is_live(&self) -> bool {
        let (_, listed) = self.tmux(&["list-sessions", "-F", "#{session_name}"]);
        listed.lines().any(|line| line == self.name)
    }

    /// A non-ae session with the same name on another isolated server.
    fn foreign_namesake(&self, tag: &str) -> ForeignServer {
        let socket = self.home.join(format!("foreign-{tag}.sock"));
        let (created, panes) = self.tmux_at(
            &socket,
            &[
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-s",
                &self.name,
                "sleep",
                "60",
            ],
        );
        assert!(created, "the foreign namesake starts: {panes}");
        let pane = panes.lines().next().unwrap_or_default().to_owned();
        assert!(!pane.is_empty(), "the foreign namesake has a pane: {panes}");
        ForeignServer {
            home: self.home.clone(),
            socket,
            pane,
        }
    }

    fn archive(&self) -> PathBuf {
        self.home.join("archive").join(UUID)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = self.tmux(&["kill-server"]);
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// A foreign server must die before [`Rig`] removes the socket directory on
/// an assertion panic. Its declaration follows the rig, so Rust drops it first.
struct ForeignServer {
    home: PathBuf,
    socket: PathBuf,
    pane: String,
}

impl Drop for ForeignServer {
    fn drop(&mut self) {
        let mut args = ae::tmux::server_args(&ae::inventory::ServerId::Selected(
            ae::meta::Selector::Socket(self.socket.clone()),
        ));
        args.push("kill-server".to_owned());
        let _ = run_tmux(&args, &self.home);
    }
}

/// A no-server scratch directory still belongs to the test if an assertion
/// unwinds before its ordinary cleanup statement.
struct Scratch {
    home: PathBuf,
}

impl Scratch {
    fn new(home: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("sessions")).expect("a scratch AE_HOME");
        Self { home }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[test]
fn sigkill_fixture_leaves_a_server_for_the_next_test_process_to_reap() {
    if std::env::var_os("AE_LIFECYCLE_SIGKILL_CHILD").is_none() {
        return;
    }
    let tag =
        std::env::var("AE_LIFECYCLE_SIGKILL_TAG").unwrap_or_else(|_| "sigkillfixture".to_owned());
    let rig = Rig::new(&tag);
    report_killed_fixture_home(&rig.home);
    let out = rig.home.join("sigkill-out");
    let err = rig.home.join("sigkill-err");
    let _ = raw::run(
        &Invocation::new("kill")
            .arg("-KILL")
            .arg(std::process::id().to_string()),
        &rig.home,
        &out,
        &err,
    );
    panic!("SIGKILL must end this fixture process");
}

fn report_killed_fixture_home(home: &Path) {
    if let Some(report) = std::env::var_os("AE_LIFECYCLE_SIGKILL_REPORT") {
        std::fs::write(report, home.as_os_str().as_encoded_bytes())
            .expect("the fixture home report");
    }
}

fn killed_fixture_home(probe: &Path) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;

    let home = std::fs::read(probe.join("child-home")).expect("the killed fixture home");
    PathBuf::from(std::ffi::OsString::from_vec(home))
}

fn sigkill_fixture(probe: &Path, lane: &Path, base: &Path, tag: &str) -> PathBuf {
    let child = std::env::current_exe().expect("the integration test binary");
    let child_status = raw::run(
        &Invocation::new(child)
            .arg("--exact")
            .arg("lifecycle::sigkill_fixture_leaves_a_server_for_the_next_test_process_to_reap")
            .env("AE_LIFECYCLE_SIGKILL_CHILD", "1")
            .env("AE_LIFECYCLE_SIGKILL_TAG", tag)
            .env("AE_LIFECYCLE_SIGKILL_REPORT", probe.join("child-home"))
            .env("AE_TEST_TMPDIR", base)
            .env("TMUX_TMPDIR", lane),
        probe,
        &probe.join("child-out"),
        &probe.join("child-err"),
    )
    .expect("the SIGKILL fixture starts");
    assert!(
        matches!(child_status.outcome(), ExitOutcome::Signalled),
        "the fixture must die to SIGKILL"
    );
    killed_fixture_home(probe)
}

fn reap_from_fresh_test_process(
    probe: &Path,
    lane: &Path,
    base: &Path,
    path: Option<&str>,
) -> ExitOutcome {
    let mut invocation =
        Invocation::new(std::env::current_exe().expect("the integration test binary"))
            .arg("--exact")
            .arg("lifecycle::reaper_liveness_probe_child")
            .env("AE_LIFECYCLE_REAPER_PROBE_CHILD", "1")
            .env("AE_TEST_TMPDIR", base)
            .env("TMUX_TMPDIR", lane);
    if let Some(path) = path {
        invocation = invocation.env("PATH", path);
    }
    raw::run(
        &invocation,
        probe,
        &probe.join("reaper-child-out"),
        &probe.join("reaper-child-err"),
    )
    .expect("the reaper child runs")
    .outcome()
}

#[test]
fn the_next_tmux_call_reaps_a_server_left_by_sigkill() {
    let probe = OwnedScratch::root("lc", "reap-probe");
    let lane = probe.join("lane");
    std::fs::create_dir_all(&lane).expect("a private reaper lane");
    let home = sigkill_fixture(&probe, &lane, &crate::scratch::base(), "sigkillfixture");
    let socket = home.join("s");
    assert!(socket.exists(), "the killed fixture leaves its tmux socket");

    assert!(
        matches!(
            reap_from_fresh_test_process(&probe, &lane, &crate::scratch::base(), None),
            ExitOutcome::Code(0)
        ),
        "the next tmux call must first reap the dead owner's server"
    );
    assert!(!socket.exists(), "the stale socket is removed");
    assert!(!home.exists(), "the stale scratch root is removed");
    let _ = std::fs::remove_dir_all(&probe);
}

#[test]
fn parity_reaps_a_sealed_version_only_for_its_dead_owner() {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let probe = OwnedScratch::root("lc", "sealed");
    let lane = probe.join("lane");
    fs::create_dir(&lane).unwrap();
    // Both children own scratch below base, so its sibling is genuinely external.
    let base = probe.join("b");
    fs::create_dir(&base).unwrap();
    let home = sigkill_fixture(&probe, &lane, &base, "sealed");
    let registry = lane.join(".ae-parity-fixtures");
    let mut owners = fs::read_dir(&registry).unwrap();
    let owner = owners.next().unwrap().unwrap().path();
    let live = base
        .join(crate::scratch::own_dir().file_name().unwrap())
        .join("live");
    fs::create_dir_all(&live).unwrap();
    raw::remember_fixture_in(&lane, &live, raw::own_identity(&lane)).unwrap();
    let outside = probe.join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, owner.join("external")).unwrap();

    let version = home.join("versions/core");
    fs::create_dir_all(&version).unwrap();
    let core = outside.join("core");
    fs::write(&core, "installed").unwrap();
    fs::set_permissions(&core, Permissions::from_mode(0o444)).unwrap();
    fs::hard_link(&core, version.join("ae")).unwrap();
    symlink(&outside, version.join("link")).unwrap();
    for dir in [&version, &outside, &live] {
        fs::set_permissions(dir, Permissions::from_mode(0o555)).unwrap();
    }

    let result = reap_from_fresh_test_process(&probe, &lane, &base, None);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    for dir in [&outside, &live] {
        assert_eq!(mode(dir), 0o555);
        fs::set_permissions(dir, Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(mode(&core), 0o444);
    assert_eq!(fs::read_to_string(core).unwrap(), "installed");
    assert!(matches!(result, ExitOutcome::Code(0)));
    let removed = !home.exists();
    if !removed {
        let _ = fs::set_permissions(&version, Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&home);
    }
    assert!(removed, "the sealed fixture must be removed");
    assert!(!owner.exists(), "the dead registry entry must be removed");
}

#[test]
fn reaper_liveness_probe_child() {
    if std::env::var_os("AE_LIFECYCLE_REAPER_PROBE_CHILD").is_none() {
        return;
    }
    let scratch = OwnedScratch::root("lc", "rc");
    let _ = raw::run(
        &Invocation::new("tmux").arg("-V"),
        &scratch,
        &scratch.join("out"),
        &scratch.join("err"),
    );
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn reaper_liveness_checks_never_write_to_a_live_fixture() {
    let rig = Rig::new("liveprobe");
    let probe = OwnedScratch::root("lc", "reap-live");
    let status = raw::run(
        &Invocation::new(std::env::current_exe().expect("the integration test binary"))
            .arg("--exact")
            .arg("lifecycle::reaper_liveness_probe_child")
            .env("AE_LIFECYCLE_REAPER_PROBE_CHILD", "1"),
        &probe,
        &probe.join("child-out"),
        &probe.join("child-err"),
    )
    .expect("the liveness probe child runs");
    assert!(matches!(status.outcome(), ExitOutcome::Code(0)));
    assert!(
        !rig.home.join(".reap-owner-out").exists(),
        "liveness probes must not write in another live fixture"
    );
    assert!(
        !rig.home.join(".reap-owner-err").exists(),
        "liveness probes must not write in another live fixture"
    );
    assert!(rig.home.exists(), "a live foreign fixture must survive");
    let _ = std::fs::remove_dir_all(&probe);
}

#[test]
fn an_ambiguous_owner_probe_leaves_the_fixture_untouched() {
    let probe = OwnedScratch::root("lc", "reap-ambiguous");
    std::fs::create_dir_all(probe.join("bin")).expect("an ambiguous-probe directory");
    let lane = probe.join("lane");
    std::fs::create_dir_all(&lane).expect("a private reaper lane");
    let home = sigkill_fixture(&probe, &lane, &crate::scratch::base(), "ambiguousowner");
    let socket = home.join("s");
    assert!(socket.exists(), "the killed fixture leaves its tmux socket");
    std::os::unix::fs::symlink("/usr/bin/false", probe.join("bin/kill"))
        .expect("a liveness probe that fails ambiguously");
    let path = format!(
        "{}:{}",
        probe.join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    assert!(matches!(
        reap_from_fresh_test_process(&probe, &lane, &crate::scratch::base(), Some(&path)),
        ExitOutcome::Code(0)
    ));
    assert!(
        socket.exists() && home.exists(),
        "an inconclusive kill -0 must be treated as owner alive"
    );
    assert!(matches!(
        reap_from_fresh_test_process(&probe, &lane, &crate::scratch::base(), None),
        ExitOutcome::Code(0)
    ));
    assert!(!home.exists(), "the known-dead fixture is finally reaped");
    let _ = std::fs::remove_dir_all(&probe);
}

#[test]
fn write_ahead_fixture_leaves_a_server_for_the_next_test_process_to_reap() {
    if std::env::var_os("AE_LIFECYCLE_WRITE_AHEAD_CHILD").is_none() {
        return;
    }
    let tag = "writeahead";
    let home = OwnedScratch::root("lc", tag).keep();
    report_killed_fixture_home(&home);
    let _ = raw::run(
        &Invocation::new("tmux")
            .arg("-S")
            .arg(home.join("s"))
            .arg("new-session")
            .arg("-d")
            .arg("-s")
            .arg("writeahead")
            .env("AE_PARITY_KILL_AFTER_TMUX_CREATE", "1"),
        &home,
        &home.join("out"),
        &home.join("err"),
    );
    panic!("the write-ahead SIGKILL must end this fixture process");
}

#[test]
fn a_write_ahead_registry_survives_sigkill_between_creation_and_return() {
    let probe = OwnedScratch::root("lc", "reap-write-ahead");
    let lane = probe.join("lane");
    std::fs::create_dir_all(&lane).expect("a private reaper lane");
    let child = std::env::current_exe().expect("the integration test binary");
    let status = raw::run(
        &Invocation::new(child)
            .arg("--exact")
            .arg("lifecycle::write_ahead_fixture_leaves_a_server_for_the_next_test_process_to_reap")
            .env("AE_LIFECYCLE_WRITE_AHEAD_CHILD", "1")
            .env("AE_LIFECYCLE_SIGKILL_REPORT", probe.join("child-home"))
            .env("TMUX_TMPDIR", &lane),
        &probe,
        &probe.join("child-out"),
        &probe.join("child-err"),
    )
    .expect("the write-ahead fixture starts");
    assert!(matches!(status.outcome(), ExitOutcome::Signalled));
    let home = killed_fixture_home(&probe);
    let socket = home.join("s");
    assert!(
        socket.exists(),
        "the child creates its tmux socket before SIGKILL"
    );
    assert!(matches!(
        reap_from_fresh_test_process(&probe, &lane, &crate::scratch::base(), None),
        ExitOutcome::Code(0)
    ));
    assert!(!home.exists(), "the write-ahead fixture is reaped");
    let _ = std::fs::remove_dir_all(&probe);
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// A monitor helper whose watchdog registers, then stays alive only while the
/// session directory its argv[0] named still exists. This models the real
/// watchdog's dependence on that directory while keeping the fixture small.
const RENAME_MONITOR_CORE: &str = "#!/bin/sh\n\
    d=$(cd \"$(dirname \"$0\")\" && pwd)\n\
    if [ \"$(basename \"$0\")\" = watchdog ]; then\n\
      printf '%s\\n' \"$$\" > \"$d/.watchdog.pid.staged\"\n\
      mv \"$d/.watchdog.pid.staged\" \"$d/.watchdog.pid\"\n\
      while [ -d \"$d\" ]; do sleep 0.1; done\n\
      sleep 1\n\
      exit 0\n\
    fi\n\
    exec sleep 60\n";

fn write_exec(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt as _;

    let _ = std::fs::remove_file(path);
    std::fs::write(path, text).expect("an executable fixture");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .expect("executable mode");
}

#[test]
fn rename_respawns_both_monitor_panes_against_the_new_session_directory() {
    let rig = Rig::new("renamemon");
    let monitor_core = rig.home.join("monitor-core");
    write_exec(&monitor_core, RENAME_MONITOR_CORE);
    for helper in ["watchdog", "events-tail"] {
        std::os::unix::fs::symlink(&monitor_core, rig.dir.join(helper)).expect("a monitor helper");
    }
    let (mut start_out, mut start_err) = (Vec::new(), Vec::new());
    let started = ae::watchdog_lifecycle::run(
        &rig.home,
        &["start".to_owned(), rig.name.clone()],
        &mut start_out,
        &mut start_err,
    )
    .expect("the watchdog entry writes to buffers");
    assert_eq!(
        started,
        0,
        "watchdog start: {}",
        String::from_utf8_lossy(&start_err)
    );
    let old_pid = ae::watchdog_glue::read_pid(&rig.dir).expect("the old watchdog registered");
    let (_, before) = rig.tmux(&[
        "list-panes",
        "-t",
        &format!("={}:99", rig.name),
        "-F",
        "#{@ae_agent}|#{pane_id}|#{pane_top}|#{pane_height}",
    ]);

    let new = format!("{}new", rig.name);
    let (code, out, err) = rig.run(&["rename", &rig.name, &new]);

    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    let new_dir = rig.home.join("sessions").join(&new);
    let (_, after) = rig.tmux(&[
        "list-panes",
        "-t",
        &format!("={new}:99"),
        "-F",
        "#{@ae_agent}|#{pane_id}|#{pane_top}|#{pane_height}",
    ]);
    assert_eq!(after, before, "respawn preserves pane ids and layout");
    let (_, commands) = rig.tmux(&[
        "list-panes",
        "-t",
        &format!("={new}:99"),
        "-F",
        "#{@ae_agent}|#{pane_start_command}",
    ]);
    for (agent, helper) in [("_watchdog", "watchdog"), ("_events", "events-tail")] {
        assert!(
            commands.lines().any(|line| {
                line.starts_with(&format!("{agent}|"))
                    && line.contains(&new_dir.join(helper).display().to_string())
            }),
            "{helper} did not move to the new session helper: {commands:?}"
        );
    }
    assert!(
        !commands.contains(&format!("{}/", rig.dir.display())),
        "an old session helper survived: {commands:?}"
    );
    let new_pid = ae::watchdog_glue::read_pid(&new_dir).expect("the new watchdog registered");
    assert_ne!(new_pid, old_pid, "the old watchdog process survived rename");
    assert!(matches!(
        ae::watchdog_lifecycle::presence(
            &ae::inventory::ServerId::Selected(ae::meta::Selector::Socket(rig.sock.clone())),
            &new,
            &new_dir,
        ),
        ae::watchdog_lifecycle::Presence::Running(pid) if pid == new_pid
    ));
}

#[test]
fn rename_reports_a_missing_watchdog_instead_of_claiming_success() {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let rig = Rig::new("renamefail");
    let new = format!("{}new", rig.name);
    // An events pane that stays up and a watchdog that exits, so the rename
    // reaches the watchdog's own start and that start fails. With no helpers
    // the outcome is a race: the events pane's death has to beat the split that
    // would start a real daemon, and a slow pane start loses it (#267).
    for (helper, script) in [
        ("events-tail", "#!/bin/sh\nexec sleep 60\n"),
        ("watchdog", "#!/bin/sh\nexit 1\n"),
    ] {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o755)
            .open(rig.dir.join(helper))
            .and_then(|mut file| file.write_all(script.as_bytes()))
            .expect("a monitor helper, at a path nothing holds");
    }

    let (code, out, err) = rig.run(&["rename", &rig.name, &new]);

    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(out.is_empty(), "rename must not report success: {out}");
    assert!(err.contains("NO verified watchdog"), "{err}");
    assert!(err.contains(&format!("ae watchdog start {new}")), "{err}");
    let (_, names) = rig.tmux(&["list-sessions", "-F", "#{session_name}"]);
    assert!(
        names.lines().any(|name| name == new),
        "the diagnostic names the actual post-rename state: {names:?}"
    );
}

#[test]
fn an_end_that_keeps_its_history_archives_before_it_removes() {
    let rig = Rig::new("keep");
    let (code, out, err) = rig.run(&["_end", "-f", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.contains(&format!("Archived {UUID}")), "{out}");
    assert!(
        out.contains(&format!("Ended local session {}", rig.name)),
        "{out}"
    );
    assert!(exists(&rig.archive()), "the archive is published");
    assert!(
        exists(&rig.archive().join("meta")),
        "the archive carries the session's meta"
    );
    assert!(!exists(&rig.dir), "the live session state is gone");
    assert!(!rig.session_is_live(), "the tmux session is gone");
}

#[test]
fn an_end_whose_archive_cannot_be_published_leaves_the_whole_session() {
    let rig = Rig::new("noarch");
    // A regular FILE where the archive directory would go.
    std::fs::create_dir_all(rig.home.join("archive")).expect("an archive root");
    std::fs::write(rig.archive(), b"not a directory\n").expect("the obstruction");
    std::fs::write(rig.dir.join("memo.tsv"), b"x\tkeep me\n").expect("some memory");

    let (code, out, err) = rig.run(&["_end", "-f", &rig.name]);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("NOTHING was deleted"),
        "the refusal says nothing was deleted: {err}"
    );
    assert!(exists(&rig.dir), "the session dir survives");
    assert!(exists(&rig.dir.join("meta")), "its meta survives");
    assert!(exists(&rig.dir.join("memo.tsv")), "its memory survives");
    // The stop happens BEFORE the snapshot, so the session is legitimately
    // down by now — what must not have happened is a deletion.
    assert!(
        std::fs::read(rig.archive()).expect("the obstruction is untouched") == b"not a directory\n",
        "the obstruction was not overwritten"
    );
}

#[test]
fn purge_history_writes_no_archive_at_all() {
    let rig = Rig::new("purge");
    let (code, out, err) = rig.run(&["_end", "-f", "--purge-history", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(
        out.contains("No archive written (--purge-history)"),
        "{out}"
    );
    assert!(!exists(&rig.archive()), "no archive was written");
    assert!(!exists(&rig.dir), "the live session state is gone");
}

/// The history purge removes a seat's PREDECESSOR conversations too: same
/// UUID proof, same `left in place` note for a row that names nothing.
#[test]
fn the_history_purge_removes_predecessor_conversations_and_notes_unusable_ones() {
    let rig = Rig::new("purgeprior");
    let prior = "0199c0de-1234-4890-abcd-ef0123456789";
    let project = rig.home.join(".claude/projects/work");
    std::fs::create_dir_all(&project).expect("a project store");
    let file = project.join(format!("{prior}.jsonl"));
    std::fs::write(&file, "conversation").expect("a predecessor's conversation");
    // A claude seat whose current id is pending and whose predecessor row names
    // one purgable conversation and one that is not a UUID at all.
    let canonical = std::fs::canonicalize(rig.home.join(".claude"))
        .expect("the canonical store")
        .display()
        .to_string();
    let prior_row = format!("{prior},not-a-uuid");
    for (key, value) in [
        ("agent_bin.main", "claude"),
        ("config_home.main", canonical.as_str()),
        ("harness_session.main", "pending"),
        ("harness_session_prior.main", prior_row.as_str()),
    ] {
        ae::meta::rewrite(&rig.dir, key, Some(value)).expect("a fixture row");
    }

    let (code, out, err) = rig.run(&["_end", "-f", "--purge-history", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(!exists(&file), "the predecessor's file is purged: {out}");
    assert!(out.contains("removed claude conversation"), "{out}");
    assert!(
        err.contains("left in place") && err.contains("not a UUID"),
        "a predecessor that names nothing is reported: {err}"
    );
    assert!(!exists(&rig.dir), "the live session state is gone");
}

/// A predecessor says which TOOL owns it, and the purge acts on that: the one
/// its own tag matches is removed, and the one from before a reseat is REPORTED
/// rather than hunted for in a store this meta no longer records.
#[test]
fn the_history_purge_acts_on_the_tool_a_predecessor_names_and_names_the_rest() {
    let rig = Rig::new("purgetagged");
    let mine = "0199c0de-2222-4890-abcd-ef0123456789";
    let foreign = "0199c0de-3333-4890-abcd-ef0123456789";
    let project = rig.home.join(".claude/projects/work");
    std::fs::create_dir_all(&project).expect("a project store");
    let kept = project.join(format!("{mine}.jsonl"));
    std::fs::write(&kept, "conversation").expect("this tool's predecessor");
    // The FOREIGN one planted in claude's store too, so the only thing that can
    // decide its fate is its tag: a purge that read the tag as decoration would
    // delete this file.
    let trap = project.join(format!("{foreign}.jsonl"));
    std::fs::write(&trap, "another tool's conversation").expect("the trap");
    let canonical = std::fs::canonicalize(rig.home.join(".claude"))
        .expect("the canonical store")
        .display()
        .to_string();
    let prior_row = format!("codex:{foreign},claude:{mine}");
    for (key, value) in [
        ("agent_bin.main", "claude"),
        ("config_home.main", canonical.as_str()),
        ("harness_session.main", "pending"),
        ("harness_session_prior.main", prior_row.as_str()),
    ] {
        ae::meta::rewrite(&rig.dir, key, Some(value)).expect("a fixture row");
    }

    let (code, out, err) = rig.run(&["_end", "-f", "--purge-history", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(
        !exists(&kept),
        "the seat's own predecessor is purged: {out}"
    );
    assert!(
        exists(&trap),
        "a predecessor tagged for another tool was deleted from this store"
    );
    assert!(
        err.contains("codex conversation file") && err.contains("predates a reseat"),
        "the foreign predecessor is reported as a loss: {err}"
    );
    assert!(!exists(&rig.dir), "the live session state is gone");
}

/// The reboot that makes a STOPPED session immortal: the recorded server is
/// gone and its socket can never answer again, while the session's own last
/// sign of life is planted before any boot a test will claim. Returns that
/// epoch — the boot is placed around it with `AE_TEST_BOOT_TIME`.
fn immortal_fixture(rig: &Rig) -> i64 {
    assert!(
        rig.tmux(&["kill-server"]).0,
        "the recorded server stops, as a reboot stops it"
    );
    let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
    let dead = meta.replace(
        &rig.sock.display().to_string(),
        &rig.home.join("never.sock").display().to_string(),
    );
    assert_ne!(dead, meta, "the record named the rig socket");
    assert!(std::fs::write(rig.dir.join("meta"), dead).is_ok());
    // The session's own last sign of life. This hand-built fixture has no
    // `started` rows, no watchdog pidfile and no `launch.<slot>.started`
    // markers, so the launch-attempt stamp is the whole of `last_live`.
    let last_live = 1_700_000_000;
    assert!(
        std::fs::write(
            rig.dir.join(ae::store::LAUNCH_ATTEMPT),
            format!("{last_live}\n"),
        )
        .is_ok(),
        "the planted last sign of life"
    );
    last_live
}

/// R1/M1, the dangerous direction: `--assume-stopped` must NOT reach the
/// Positive arm without the boot-time proof. The recorded server is
/// unreachable, so the human's word alone still refuses and the state
/// survives. Smallest defeating mutation: drop the `boot_proved_stopped`
/// requirement from the Positive arm's gate.
#[test]
fn an_end_with_assume_stopped_still_refuses_without_the_boot_proof() {
    let rig = Rig::new("bootless");
    let last_live = immortal_fixture(&rig);
    let boot = (last_live - 3600).to_string();
    let (code, out, err) = rig.run_with_env(
        &[("AE_TEST_BOOT_TIME", &boot)],
        &["end", "-f", "--assume-stopped", "--keep-history", &rig.name],
    );
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("cannot verify") && err.contains("state preserved"),
        "{err}"
    );
    assert!(exists(&rig.dir), "the session dir survives");
    assert!(exists(&rig.dir.join("meta")), "its meta survives");
    assert!(!exists(&rig.archive()), "no archive was written");
}

mod goneserver156 {
    use super::*;

    fn refusal(rig: &Rig, boot: &str, args: &[&str]) -> String {
        ae::migrate::session(&rig.dir).expect("current record");
        let before = endlocked_spec::meta_bytes(rig);
        let (code, out, err) = rig.run_with_env(&[("AE_TEST_BOOT_TIME", boot)], args);
        assert_eq!(code, Some(1), "{args:?} {out}{err}");
        assert_eq!(endlocked_spec::meta_bytes(rig), before, "{err}");
        assert!(!exists(&rig.archive()), "{err}");
        err
    }

    #[test]
    fn no_proof_names_the_missing_socket_and_a_path_back_without_a_false_command() {
        let rig = Rig::new("gonedoubt");
        let last = immortal_fixture(&rig).to_string();
        let name = rig.name.as_str();
        for args in [
            &["stop", name][..],
            &["_stop", name, "--expect-uuid", UUID],
            &["end", "-f", name],
            &["_end", name, "--keep-history", "--expect-uuid", UUID],
        ] {
            let said = refusal(&rig, &last, args);
            assert!(!said.contains("--assume-stopped"), "{args:?} {said}");
            assert!(!said.contains("resumes it"), "{said}");
            assert!(
                said.contains("socket missing") && said.contains("must answer first"),
                "{said}"
            );
        }
    }

    #[test]
    fn the_bound_end_names_a_working_human_command_that_keeps_history() {
        let rig = Rig::new("gonebound");
        let boot = (immortal_fixture(&rig) + 1).to_string();
        let name = rig.name.as_str();
        let stop = refusal(&rig, &boot, &["stop", name]);
        assert!(stop.contains("nothing was stopped"), "{stop}");
        let advice = endlocked_spec::restart_advice(name);
        assert!(stop.contains(&advice), "{stop}");
        let purge = refusal(&rig, &boot, &["end", "-f", "--purge-history", name]);
        let hint = format!("ae end {name} --assume-stopped --purge-history");
        assert!(purge.contains(&hint), "{purge}");
        let bound = ["_end", name, "--keep-history", "--expect-uuid", UUID];
        let said = refusal(&rig, &boot, &bound);
        let retry = |s: &&str| s.starts_with("ae end ");
        let command = said.split('\'').find(retry).expect("retry");
        let want = format!("ae end {name} --assume-stopped --keep-history");
        assert_eq!(command, want);
        let mut args = command.split_whitespace().skip(1).collect::<Vec<_>>();
        args.insert(1, "-f");
        let (code, out, err) = rig.run_with_env(&[("AE_TEST_BOOT_TIME", &boot)], &args);
        assert_eq!(code, Some(0), "{out}{err}");
        assert!(exists(&rig.archive().join("meta")) && !exists(&rig.dir));
    }

    #[test]
    fn stop_all_counts_the_unanswered_record_apart() {
        let rig = Rig::new("goneall");
        let boot = (immortal_fixture(&rig) + 1).to_string();
        let (code, out, err) = rig.run_with_env(&[("AE_TEST_BOOT_TIME", &boot)], &["stop", "all"]);
        assert_eq!(code, Some(0), "{out}{err}");
        assert!(out.contains("No running ae sessions."), "{out}{err}");
        let count = format!("1 session(s) down since the restart: {}.", rig.name);
        assert!(err.contains(&count), "{err}");
        assert!(exists(&rig.dir.join("meta")) && !exists(&rig.archive()));
    }

    #[test]
    fn end_help_gives_the_condition_for_the_acknowledgement() {
        let (code, out, err) = Rig::new("gonehelp").run(&["end", "--help"]);
        assert_eq!(code, Some(0), "{out}{err}");
        assert!(out.contains("--assume-stopped"), "{out}");
        assert!(out.contains("only after a restart of this machine"));
    }
}

/// Even with the boot proof the owner must acknowledge the stop.
#[test]
fn an_end_with_the_boot_proof_still_refuses_without_assume_stopped() {
    let rig = Rig::new("noboflag");
    let last_live = immortal_fixture(&rig);
    let boot = (last_live + 3600).to_string();
    let (code, out, err) = rig.run_with_env(
        &[("AE_TEST_BOOT_TIME", &boot)],
        &["end", "-f", "--keep-history", &rig.name],
    );
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("cannot verify") && err.contains("state preserved"),
        "{err}"
    );
    assert!(exists(&rig.dir), "the session dir survives");
    assert!(!exists(&rig.archive()), "no archive was written");
}

/// R1: the PAIN case, reproduced with a fixture — a stopped session whose
/// recorded server is permanently gone, ended by the human's
/// `--assume-stopped` PLUS the independent boot-time proof. The archive is
/// published, then the state is removed.
#[test]
fn an_end_with_assume_stopped_and_the_boot_proof_ends_the_immortal_session() {
    let rig = Rig::new("immort");
    let last_live = immortal_fixture(&rig);
    let boot = (last_live + 3600).to_string();
    let (code, out, err) = rig.run_with_env(
        &[("AE_TEST_BOOT_TIME", &boot)],
        &["end", "-f", "--assume-stopped", "--keep-history", &rig.name],
    );
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.contains("boot-time proof"), "{out}");
    assert!(out.contains(&format!("Archived {UUID}")), "{out}");
    assert!(
        out.contains(&format!("Ended local session {}", rig.name)),
        "{out}"
    );
    assert!(exists(&rig.archive()), "the archive is published");
    assert!(
        exists(&rig.archive().join("meta")),
        "the archive carries the session's meta"
    );
    assert!(!exists(&rig.dir), "the immortal session's state is gone");
    assert!(!rig.session_is_live(), "its tmux session was already gone");
}

/// R3: a rename deletes no state, so the boot proof alone — no acknowledgement
/// flag, `rename` has none — must let a vanished server's stopped session
/// converge. The rename must not stay stricter than the verb that erases it.
/// Smallest defeating mutation: keep the unconditional refusal in the
/// preflight's Unknown arm.
#[test]
fn a_stopped_rename_crosses_the_boot_proof_of_a_vanished_server() {
    let rig = Rig::new("immrename");
    let last_live = immortal_fixture(&rig);
    let boot = (last_live + 3600).to_string();
    let (code, out, err) = rig.run_with_env(
        &[("AE_TEST_BOOT_TIME", &boot)],
        &["rename", &rig.name, "immfresh"],
    );
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(
        out.contains(&format!("Renamed '{}' → 'immfresh' (stopped;", rig.name)),
        "{out}"
    );
    assert!(!exists(&rig.dir), "the old address is gone");
    assert!(
        exists(&rig.home.join("sessions").join("immfresh")),
        "the new address holds the state"
    );
}

/// The proof is POSITIVE or it refuses: an unreachable server whose session
/// was live after the claimed boot stays unliftable, so the rename never
/// treats a merely unreachable server as stopped.
#[test]
fn a_stopped_rename_without_the_boot_proof_still_refuses() {
    let rig = Rig::new("immnoproof");
    let last_live = immortal_fixture(&rig);
    let boot = (last_live - 3600).to_string();
    let (code, out, err) = rig.run_with_env(
        &[("AE_TEST_BOOT_TIME", &boot)],
        &["rename", &rig.name, "nopfresh"],
    );
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("cannot prove") && err.contains("Nothing was renamed"),
        "{err}"
    );
    assert!(exists(&rig.dir), "the state stays put");
    assert!(
        !exists(&rig.home.join("sessions").join("nopfresh")),
        "nothing moved"
    );
}

#[test]
fn stop_destroys_nothing() {
    let rig = Rig::new("stop");
    let (code, out, err) = rig.run(&["_stop", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.contains(&format!("Stopped {}", rig.name)), "{out}");
    assert!(!rig.session_is_live(), "the tmux session is gone");
    assert!(exists(&rig.dir), "the session dir stays");
    assert!(exists(&rig.dir.join("meta")), "its meta stays");
    assert!(!exists(&rig.archive()), "stop archives nothing");

    // A second stop is a refusal, not a silent success: the session is not
    // running, and `stop` says so rather than reporting it stopped one.
    let (code, _, err) = rig.run(&["_stop", &rig.name]);
    assert_eq!(code, Some(1));
    assert!(err.contains("is not running"), "{err}");
}

/// A `tmux` that answers the FIRST verify-shaped `list-sessions` with tmux's
/// own mid-exit diagnostic (measured on 3.4 and 3.7b), then proxies every
/// later call to the real binary with its own directory stripped from PATH.
const FAKE_TMUX_MID_EXIT: &str = "#!/bin/sh\n\
    arm='__ARM__'\n\
    list=0\n\
    fmt=0\n\
    for a in \"$@\"; do\n\
      case \"$a\" in\n\
        list-sessions) list=1;;\n\
        '#{session_name}') fmt=1;;\n\
      esac\n\
    done\n\
    if [ -f \"$arm\" ] && [ \"$list\" = 1 ] && [ \"$fmt\" = 1 ]; then\n\
      rm -f \"$arm\"\n\
      echo 'server exited unexpectedly' >&2\n\
      exit 1\n\
    fi\n\
    d=$(dirname \"$0\")\n\
    PATH=$(printf '%s' \"$PATH\" | tr ':' '\\n' | grep -v -x \"$d\" | paste -sd: -)\n\
    export PATH\n\
    exec tmux \"$@\"\n";

/// A stop whose verify lands while its own kill's server is mid-exit re-asks
/// once instead of failing: the first read is tmux's real mid-exit answer,
/// the re-read crosses the same strict proof. Smallest defeating mutation:
/// drop the re-read (the stop exits 1).
#[test]
fn stop_reasks_once_when_its_verify_lands_mid_exit() {
    let rig = Rig::new("midexit");
    let bin = rig.home.join("bin");
    std::fs::create_dir_all(&bin).expect("a fixture bin");
    let arm = bin.join("armed");
    std::fs::write(&arm, "1").expect("the arm file");
    write_exec(
        &bin.join("tmux"),
        &FAKE_TMUX_MID_EXIT.replace("__ARM__", &arm.display().to_string()),
    );
    let pathed = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let (code, out, err) = rig.run_with_env(&[("PATH", pathed.as_str())], &["_stop", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(!exists(&arm), "the mid-exit answer fired exactly once");
    assert!(!rig.session_is_live(), "the tmux session is gone");
}

/// Stopping the last RANKED session hands its viewer to a rankless live
/// session on the same ae-owned server instead of detaching it. The survivor
/// published no rank (a pre-watchdog leftover, or a crashed-watchdog corner);
/// the dying session is the only ranked row, so the strip's "next" is empty
/// and only the rankless-keeping listing names a destination. Smallest
/// defeating mutation: drop the fallback branch of the handoff destination.
#[test]
fn stop_hands_its_viewer_to_the_rankless_survivor() {
    let rig = Rig::new("handof");
    let survivor = format!("{}sv", rig.name);
    assert!(
        rig.tmux(&["new-session", "-d", "-s", &survivor, "sh"]).0,
        "the survivor starts"
    );
    assert!(
        rig.tmux(&["set-option", "-t", &rig.name, "@ae_attn_rank", "0"])
            .0,
        "the dying session is the only ranked row"
    );
    assert!(
        rig.tmux(&["set-option", "-t", &survivor, "@ae_attn_rank", "2"])
            .0,
        "the survivor first publishes a rank"
    );
    assert!(
        rig.tmux(&["set-option", "-u", "-t", &survivor, "@ae_attn_rank"])
            .0,
        "then stops publishing it"
    );
    let (_controller_pane, client) = rig.attach_client();
    // `attach_client` leaves `detach-on-destroy` off so a destroyed target
    // keeps its client for the confirmation suites; here a detach IS the
    // failure signal, so the default goes back on before the stop.
    assert!(
        rig.tmux(&["set-option", "-t", &rig.name, "detach-on-destroy", "on"])
            .0,
        "a viewer with nowhere to go detaches"
    );
    let (code, out, err) = rig.run(&["_stop", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.contains(&format!("Stopped {}", rig.name)), "{out}");
    assert!(!rig.session_is_live(), "the dying session is gone");
    let (_, clients) = rig.tmux(&["list-clients", "-F", "#{client_name} | #{session_name}"]);
    assert!(
        clients
            .lines()
            .any(|line| line == format!("{client} | {survivor}")),
        "the viewer lands on the survivor, not detached: {clients}"
    );
}

/// The Claude frame a stop must read off a live pane: the same bounded
/// grammar `harness_state::current_identity` proves.
const CLAUDE_FRAME: &str = "\
────────────────────────────────────────────────────────────────\n\
❯\n\
────────────────────────────────────────────────────────────────\n\
  🧠 Opus 5 (xhigh)  📁 ae\n\
  ⏵⏵ bypass permissions on\n";

/// A `Rig` reseated to a claude profile that pins `fable`, with the frame
/// drawn by its live main pane. `launch_id` records the CAS guard row, or
/// omits it to model a seat the guard cannot protect.
fn model_rig(tag: &str, launch_id: Option<&str>) -> Rig {
    let rig = Rig::new(tag);
    let frame = rig.home.join("frame");
    assert!(
        std::fs::write(&frame, CLAUDE_FRAME).is_ok(),
        "the claude frame"
    );
    let config = rig.home.join("model-config");
    assert!(
        std::fs::write(
            &config,
            "[profiles]\n\
             claudefix = \"claude --permission-mode bypassPermissions --model fable\"\n\
             \n[roster]\nlead = claudefix\n\n[workspace]\nmain = lead\nlayout = vertical\n",
        )
        .is_ok(),
        "a config whose profile pins a model"
    );
    let launch_row = launch_id.map_or(String::new(), |id| format!("launch_id.main={id}\n"));
    assert!(
        std::fs::write(
            rig.dir.join("meta"),
            format!(
                "session={}\nsession_id={UUID}\nsession_id_origin=session\nwork_dir={}\n\
                 origin={}\nmode=local\nlayout=vertical\nconfig={}\nmain_pane={}\n\
                 tmux_server_kind=socket\ntmux_server={}\nschema=2\nseat.main=lead\n\
                 profile.main=claudefix\nagent_bin.main=claude\nharness_session.main=sid\n\
                 {launch_row}",
                rig.name,
                rig.home.display(),
                rig.home.display(),
                config.display(),
                rig.pane,
                rig.sock.display(),
            ),
        )
        .is_ok(),
        "the model meta"
    );
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &rig.pane, "@ae_slot", "main"])
            .0,
        "the seat slot is stamped"
    );
    assert!(
        rig.tmux(&[
            "respawn-pane",
            "-k",
            "-t",
            &rig.pane,
            &format!("cat {}; sleep 120", frame.display()),
        ])
        .0,
        "the pane draws the frame"
    );
    rig.shown(&rig.pane, "🧠 Opus 5");
    rig
}

/// B1, THE DURABLE CUT: a manual model change is recorded at stop, while the
/// pane is still alive and the lifecycle lock is held — not merely on the
/// watchdog cadence. Delete the `observe_models_before_stop` call at
/// `src/l4_orchestration/lifecycle.rs` and this goes RED.
#[test]
fn stop_records_the_observed_model_before_the_kill() {
    let rig = model_rig("modeldrift", Some("L1"));
    let (code, out, err) = rig.run(&["_stop", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.contains(&format!("Stopped {}", rig.name)), "{out}");
    let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta survives the stop");
    assert!(meta.contains("observed_model.main=Opus 5\n"), "{meta}");
    assert!(meta.contains("observed_model_pin.main=fable\n"), "{meta}");
    assert!(!rig.session_is_live(), "the session is gone");
    assert!(!exists(&rig.archive()), "stop archives nothing");
}

/// A seat the durable cut cannot cover says so BY NAME; the stop still
/// succeeds.
#[test]
fn a_stop_skip_names_the_seat_and_the_reason() {
    let rig = model_rig("modelskip", None);
    let (code, out, err) = rig.run(&["_stop", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.contains(&format!("Stopped {}", rig.name)), "{out}");
    assert!(
        err.contains(&format!(
            "Warning: could not observe the seat models before stopping '{}': \
             seat main records no launch id",
            rig.name
        )),
        "{err}"
    );
    let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta survives the stop");
    assert!(!meta.contains("observed_model"), "{meta}");
}

#[test]
fn a_bare_stop_from_a_foreign_namesake_never_targets_the_recorded_session() {
    let rig = Rig::new("foreignbarestop");
    let foreign = rig.foreign_namesake("stop");

    let (code, out, err) = rig.run_from(&["stop", "-y"], Some((&foreign.socket, &foreign.pane)));

    assert_eq!(code, Some(2), "stdout: {out}\nstderr: {err}");
    assert_eq!(
        err,
        stop_gap(&format!(
            "pane {:?} is in session {:?}, whose recorded tmux server cannot be proved to be this one",
            foreign.pane, rig.name
        ))
    );
    assert!(rig.session_is_live(), "the recorded session stays live");
    assert!(exists(&rig.dir), "the recorded state stays intact");
}

#[test]
fn self_stop_from_a_foreign_namesake_refuses_instead_of_supervising_it() {
    let rig = Rig::new("foreignselfstop");
    let foreign = rig.foreign_namesake("self-stop");

    let (code, out, err) = rig.run_from(
        &["stop", "--self", "-y"],
        Some((&foreign.socket, &foreign.pane)),
    );

    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert_eq!(
        err,
        "Error: --self with no session name needs a pane ae can resolve (--pane <id>); this one is not an ae agent pane.\n"
    );
    assert!(rig.session_is_live(), "the recorded session stays live");
    assert!(exists(&rig.dir), "the recorded state stays intact");
}

#[test]
fn a_bare_end_from_a_foreign_namesake_never_targets_the_recorded_session() {
    let rig = Rig::new("foreignbareend");
    let foreign = rig.foreign_namesake("end");

    let (code, out, err) = rig.run_from(&["end", "-f"], Some((&foreign.socket, &foreign.pane)));

    assert_eq!(code, Some(2), "stdout: {out}\nstderr: {err}");
    assert_eq!(
        err,
        "Usage: _end [-f] [--purge-history|--keep-history] [--assume-stopped] [--reason <text>] <session-name|all>\n"
    );
    assert!(rig.session_is_live(), "the recorded session stays live");
    assert!(exists(&rig.dir), "the recorded state stays intact");
}

#[test]
fn bare_watchdog_status_from_a_foreign_namesake_has_no_inferred_target() {
    let rig = Rig::new("foreignwatchdog");
    let foreign = rig.foreign_namesake("watchdog");
    let meta = rig.dir.join("meta");
    let before = std::fs::read(&meta).expect("the recorded meta");

    // Naming the target remains valid from another server and addresses the
    // server the target records.
    let (code, out, err) = rig.run_from(
        &["watchdog", "status", &rig.name],
        Some((&foreign.socket, &foreign.pane)),
    );
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert_eq!(out, "Watchdog is not running.\n");
    assert!(err.is_empty(), "{err}");

    let (code, out, err) = rig.run_from(
        &["watchdog", "status"],
        Some((&foreign.socket, &foreign.pane)),
    );

    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(out.is_empty(), "{out}");
    assert_eq!(
        err,
        "Error: no session name given and not inside an ae tmux session\n"
    );
    assert!(rig.session_is_live(), "the recorded session stays live");
    assert_eq!(
        std::fs::read(meta).expect("the recorded meta after refusal"),
        before,
        "the recorded watchdog state stays untouched"
    );
}

#[test]
fn a_self_stop_returns_from_the_pane_it_kills() {
    // THE SHAPE THAT NEEDS THE SUPERVISOR, driven the way it actually happens:
    // the command runs in a shell INSIDE the target's own pane, so the process
    // asking for the stop is the one the stop destroys.
    let rig = Rig::new("self");
    let caller_out = rig.home.join("selfout");
    let command = format!(
        "AE_HOME={} {} _stop --self -y {} > {} 2>&1",
        rig.home.display(),
        env!("CARGO_BIN_EXE_ae"),
        rig.name,
        caller_out.display(),
    );
    // Let the pane's shell reach a prompt before typing at it.
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        rig.tmux(&["send-keys", "-t", &rig.name, &command, "Enter"])
            .0,
        "the command is typed into the target's own pane"
    );

    let mut returned = false;
    let mut gone = false;
    for _ in 0..200 {
        if !returned {
            returned = std::fs::read_to_string(&caller_out)
                .unwrap_or_default()
                .contains(&format!("Stopping '{}' out of pane", rig.name));
        }
        if !gone {
            gone = !rig.session_is_live();
        }
        if returned && gone {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let said = std::fs::read_to_string(&caller_out).unwrap_or_default();
    assert!(returned, "the caller reached its last line: {said:?}");
    assert!(
        said.contains("events.jsonl (action: stop-result)"),
        "it names where the outcome lands: {said:?}"
    );
    assert!(gone, "the session is gone");

    // The supervisor — not the dead caller — recorded the outcome, and the
    // request that preceded it.
    let mut events = String::new();
    for _ in 0..100 {
        events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
        if events.contains("stop-result") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(events.contains("\"action\":\"stop-request\""), "{events}");
    assert!(events.contains("\"action\":\"stop-result\""), "{events}");
    assert!(
        events.contains("verified gone on its recorded server"),
        "{events}"
    );
    // Stop destroys nothing, self-stop included.
    assert!(exists(&rig.dir), "the session dir stays");
    assert!(!exists(&rig.archive()), "a stop archives nothing");
}

#[test]
fn a_self_stop_with_no_terminal_and_no_client_refuses_in_one_line() {
    // A non-interactive caller inside a detached session has nobody who can
    // answer a tmux confirmation prompt.
    let rig = Rig::new("selfnotty");
    let (code, out, err) = rig.run_inside(&["_stop", "--self", &rig.name]);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert_eq!(err, "Error: nobody attached to confirm; pass -y.\n");
    assert!(rig.session_is_live(), "nothing was stopped");
}

#[test]
fn an_end_with_no_terminal_and_no_client_refuses_in_one_line() {
    let rig = Rig::new("endnotty");
    let (code, out, err) = rig.run_inside(&["end"]);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert_eq!(err, "Error: nobody attached to confirm; pass -f.\n");
    assert!(rig.session_is_live(), "nothing was ended");
    assert!(exists(&rig.dir), "state stays intact");
}

#[test]
fn a_no_tty_stop_inside_prompts_the_attached_client_then_runs_the_continuation() {
    let rig = Rig::new("clientstop");
    let (controller_pane, _client) = rig.attach_client();

    let (code, out, err) = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| rig.run_inside(&["stop"]));
        rig.shown(&controller_pane, "Kills the session you are in. (y/n)");
        assert!(rig.session_is_live(), "nothing happens before confirmation");
        assert!(
            rig.tmux(&["send-keys", "-t", &controller_pane, "y"]).0,
            "the attached client answers yes"
        );
        waiting.join().expect("the invoking thread")
    });
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.is_empty(), "the prompt is on the tmux client: {out}");
    assert!(err.is_empty(), "{err}");
    // The client is told last, so by now all of it has to be done: no wait.
    let screen = rig.shown(&controller_pane, &format!("Stopped {}", rig.name));
    let events = rig.journal();
    assert!(
        !rig.still_listed(),
        "the confirmed continuation stopped it; screen: {screen:?}; events: {events}"
    );
    assert!(events.contains("\"action\":\"stop-request\""), "{events}");
    assert!(events.contains("\"action\":\"stop-result\""), "{events}");
    assert!(!events.contains("\"action\":\"chat\""), "{events}");
}

#[test]
fn naming_the_session_already_owning_the_caller_is_a_noop() {
    let rig = Rig::new("own");
    let (code, out, err) = rig.run_inside(&[&rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert_eq!(out, format!("you are in '{}'\n", rig.name));
    assert!(err.is_empty(), "{err}");
    assert!(rig.session_is_live(), "the session remains live");
}

#[test]
fn an_end_handoff_returns_then_its_supervisor_archives_and_removes() {
    let rig = Rig::new("selfend");
    let (code, out, err) = rig.run(&["_end", "--handoff", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.is_empty(), "the handoff is silent: {out}");
    assert!(err.is_empty(), "{err}");
    rig.ended();
    let events = std::fs::read_to_string(rig.archive().join("events.jsonl"))
        .expect("the archived request event");
    assert!(events.contains("\"action\":\"end-request\""), "{events}");
    assert!(
        !events.contains("\"action\":\"end-result\""),
        "a successful archive is the durable result: {events}"
    );
}

#[test]
fn a_stop_handoff_is_silent_then_its_supervisor_records_the_result() {
    let rig = Rig::new("stophand");
    let (code, out, err) = rig.run(&["_stop", "--handoff", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.is_empty(), "the hidden handoff is silent: {out}");
    assert!(err.is_empty(), "{err}");

    let events = rig.journal_with("stop-result");
    assert!(!rig.still_listed(), "the tmux session is gone");
    assert!(events.contains("\"action\":\"stop-request\""), "{events}");
}

#[test]
fn a_bare_forced_end_inside_targets_the_caller_and_finishes_out_of_pane() {
    let rig = Rig::new("bareend");
    let (code, out, err) = rig.run_inside(&["end", "-f"]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.contains("out of pane"), "{out}");

    rig.ended();
    let events = std::fs::read_to_string(rig.archive().join("events.jsonl"))
        .expect("the archived request event");
    assert!(events.contains("\"action\":\"end-request\""), "{events}");
}

#[test]
fn a_failed_end_supervisor_records_its_result_in_the_preserved_session() {
    let rig = Rig::new("selfendfail");
    std::fs::create_dir_all(rig.home.join("archive")).expect("an archive root");
    std::fs::write(rig.archive(), b"not a directory\n").expect("the obstruction");

    let (code, out, err) = rig.run(&["_end", "--handoff", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    let events = rig.journal_with("end-result");
    assert!(exists(&rig.dir), "failed end preserves live state");
    assert!(events.contains("\"action\":\"end-request\""), "{events}");
    assert!(events.contains("FAILED:"), "{events}");
}

#[test]
fn a_no_tty_end_inside_prompts_the_attached_client_then_archives() {
    let rig = Rig::new("clientend");
    let (controller_pane, _client) = rig.attach_client();

    let (code, out, err) = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| rig.run_inside(&["end"]));
        rig.shown(&controller_pane, "Archives, then deletes its state. (y/n)");
        assert!(rig.session_is_live(), "nothing happens before confirmation");
        assert!(
            rig.tmux(&["send-keys", "-t", &controller_pane, "y"]).0,
            "the attached client answers yes"
        );
        waiting.join().expect("the invoking thread")
    });
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.is_empty(), "the prompt is on the tmux client: {out}");
    assert!(err.is_empty(), "{err}");

    // The client is told last, so by now all of it has to be done: no wait.
    rig.shown(
        &controller_pane,
        &format!("Ended {} — archived {UUID}", rig.name),
    );
    assert_eq!(rig.end_gap(), None, "the client was told of a complete end");
    let events = std::fs::read_to_string(rig.archive().join("events.jsonl"))
        .expect("the archived request event");
    assert!(events.contains("\"action\":\"end-request\""), "{events}");
    assert!(
        events.contains(&format!("end requested from inside by lead/{}", rig.pane)),
        "{events}"
    );
    assert!(!events.contains("\"action\":\"end-result\""), "{events}");
}

#[test]
fn review_end_confirmation_must_not_silently_change_keep_to_purge() {
    let rig = Rig::new("reviewcontract");
    let (controller_pane, _client) = rig.attach_client();
    let (code, out, err) = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| rig.run_inside(&["end"]));
        // The human is offered KEEP, not PURGE.
        rig.shown(&controller_pane, "Archives, then deletes its state. (y/n)");
        let config = rig.home.join("config");
        let before = std::fs::read_to_string(&config).expect("fixture config");
        std::fs::write(&config, format!("{before}purge_agent_history = on\n"))
            .expect("operator changes policy while confirmation is open");
        assert!(rig.tmux(&["send-keys", "-t", &controller_pane, "y"]).0);
        waiting.join().expect("caller")
    });
    assert_eq!(code, Some(0), "{out} {err}");
    let events = rig.end_outcome();
    assert!(
        exists(&rig.dir) && rig.session_is_live(),
        "confirmed KEEP was discarded: session_dir_exists={}, archive_exists={}, live={}",
        exists(&rig.dir),
        exists(&rig.archive()),
        rig.session_is_live()
    );
    assert!(!exists(&rig.archive()), "no unconfirmed plan was archived");
    assert!(events.contains("\"action\":\"end-result\""), "{events}");
    assert!(
        events
            .contains("what 'lcreviewcontract' would do changed between the confirmation and now"),
        "the lock-time changed-plan refusal is the cause: {events}"
    );
}

#[test]
fn an_end_refuses_a_target_renamed_while_its_confirmation_was_open() {
    let rig = Rig::new("renwin");
    let (controller_pane, _client) = rig.attach_client();
    let moved = format!("{}moved", rig.name);
    let (code, out, err) = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| rig.run_inside(&["end"]));
        rig.shown(&controller_pane, "Archives, then deletes its state. (y/n)");
        assert!(
            rig.tmux(&["rename-session", "-t", &format!("={}", rig.name), &moved])
                .0,
            "the rename lands while the prompt waits"
        );
        assert!(rig.tmux(&["send-keys", "-t", &controller_pane, "y"]).0);
        waiting.join().expect("caller")
    });
    assert_eq!(code, Some(0), "{out} {err}");
    let events = rig.end_outcome();
    let (_, names) = rig.tmux(&["list-sessions", "-F", "#{session_name}"]);
    assert!(
        names.lines().any(|name| name == moved),
        "the renamed session lives: {names:?}"
    );
    assert!(exists(&rig.dir), "a refused end preserves live state");
    assert!(!exists(&rig.archive()), "no archive for a refused end");
    assert!(events.contains("\"action\":\"end-result\""), "{events}");
    assert!(
        events.contains(&format!(
            "the tmux session confirmed for '{}' is gone",
            rig.name
        )),
        "the lock-time identity refusal is the cause: {events}"
    );
}

#[test]
fn a_terminal_end_refuses_a_target_renamed_between_answer_and_lock() {
    let rig = Rig::new("termren");
    let moved = format!("{}moved", rig.name);
    let lock = rig
        .home
        .join("sessions")
        .join(format!(".lifecycle.{}.lock", rig.name));
    let held = ae::store::lock(&lock, Duration::ZERO).expect("the fixture holds the lock");
    // NOT `stderr`: run_tmux writes its own stdout/stderr pair into the rig
    // home and would truncate the child's stream mid-run.
    let stdin_path = rig.home.join("prompt-stdin");
    let stderr_path = rig.home.join("prompt-stderr");
    std::fs::write(&stdin_path, b"y\n").expect("the answer");
    let mut cmd = ae();
    cmd.env("AE_HOME", &rig.home);
    cmd.env_remove("TMUX");
    cmd.env_remove("TMUX_PANE");
    cmd.args(["_end", rig.name.as_str()]);
    cmd.stdin(std::fs::File::open(&stdin_path).expect("the answer file"));
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::fs::File::create(&stderr_path).expect("the stderr file"));
    let child = cmd.spawn().expect("the ae binary should run");
    let mut prompted = false;
    for _ in 0..400 {
        let seen = std::fs::read_to_string(&stderr_path).unwrap_or_default();
        if seen.contains("Continue? [y/N]") {
            prompted = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(prompted, "the prompt is printed before the lock");
    assert!(
        rig.tmux(&["rename-session", "-t", &format!("={}", rig.name), &moved])
            .0,
        "the rename lands between the answer and the lock"
    );
    drop(held);
    let out = bounded(child, Duration::from_secs(30)).expect("the core returned");
    // The child's stderr went to the file, so the reaped output carries none.
    let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
    let (_, names) = rig.tmux(&["list-sessions", "-F", "#{session_name}"]);
    assert!(
        names.lines().any(|name| name == moved),
        "the renamed session lives: {names:?}"
    );
    assert!(exists(&rig.dir), "a refused end preserves live state");
    assert!(!exists(&rig.archive()), "no archive for a refused end");
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "the tmux session confirmed for '{}' is gone",
            rig.name
        )),
        "the lock-time identity refusal is the cause: {stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "  Now:       no session '{}' on its recorded server",
            rig.name
        )),
        "{stderr}"
    );
    assert!(
        stderr.contains("This will END the session:"),
        "the prompt names the question: {stderr}"
    );
    assert!(
        stderr.contains(&format!("  - {}: archive -> ", rig.name)),
        "the prompt names the plan: {stderr}"
    );
}

#[test]
fn an_end_refuses_when_the_prompt_could_not_see_tmux_and_the_name_is_absent() {
    let rig = Rig::new("sightun");
    assert!(
        rig.tmux(&["kill-server"]).0,
        "the recorded server goes away"
    );
    std::fs::remove_file(&rig.sock).ok();
    let lock = rig
        .home
        .join("sessions")
        .join(format!(".lifecycle.{}.lock", rig.name));
    let held = ae::store::lock(&lock, Duration::ZERO).expect("the fixture holds the lock");
    let (code, out, err) = rig.run(&["_end", "--handoff", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(
        rig.tmux(&["-f", "/dev/null", "new-session", "-d", "-s", "other", "sh"])
            .0,
        "a new server answers at the same socket path"
    );
    drop(held);
    let events = rig.end_outcome();
    assert!(exists(&rig.dir), "a refused end preserves live state");
    assert!(!exists(&rig.archive()), "no archive for a refused end");
    assert!(events.contains("\"action\":\"end-result\""), "{events}");
    assert!(
        events.contains("could not see its tmux server when it was confirmed"),
        "the lock-time unobservable refusal is the cause: {events}"
    );
}

/// Hand-built carried plans: the supervisor's own inner shape (`-f` plus the
/// confirmed flags), for pinning the re-proof matrix deterministically.
fn confirmed_argv(name: &str, detail: &str, tmux: &str) -> Vec<String> {
    vec![
        "_end".to_owned(),
        "-f".to_owned(),
        name.to_owned(),
        format!("--confirmed-target={name}"),
        "--confirmed-action=keep".to_owned(),
        format!("--confirmed-detail={detail}"),
        "--confirmed-purge=off".to_owned(),
        "--confirmed-source=explicit".to_owned(),
        format!("--confirmed-tmux={tmux}"),
        "--keep-history".to_owned(),
    ]
}

fn live_identity(rig: &Rig) -> (String, String) {
    let (_, listed) = rig.tmux(&[
        "list-sessions",
        "-F",
        "#{session_id} | #{session_created} | #{session_name}",
    ]);
    listed
        .lines()
        .find_map(|line| {
            let mut fields = line.split(" | ");
            let id = fields.next()?;
            let created = fields.next()?;
            let held = fields.next()?;
            (held == rig.name).then(|| (id.to_owned(), created.to_owned()))
        })
        .expect("the live identity")
}

#[test]
fn an_end_of_a_stopped_session_keeps_the_confirmed_absence() {
    let rig = Rig::new("stopabs");
    let (code, _, err) = rig.run(&["_stop", &rig.name]);
    assert_eq!(code, Some(0), "{err}");
    assert!(!rig.session_is_live());

    let (code, out, err) = rig.run(&["_end", "--handoff", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    rig.ended();
}

#[test]
fn an_end_refuses_when_the_name_now_holds_another_session() {
    let rig = Rig::new("stranger");
    let before = live_identity(&rig);
    assert!(
        rig.tmux(&["kill-session", "-t", &format!("={}", rig.name)])
            .0,
        "the confirmed session dies"
    );
    // Any 1.1 s interval crosses an epoch-second boundary, so `created`
    // differs deterministically.
    std::thread::sleep(Duration::from_millis(1100));
    assert!(
        rig.tmux(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            &rig.name,
            "sh"
        ])
        .0,
        "a stranger takes the name"
    );
    let after = live_identity(&rig);
    assert_eq!(
        before.0, after.0,
        "the $id is reused, so created carries the proof"
    );
    assert_ne!(before.1, after.1, "created differs");
    let detail = rig.archive().display().to_string();
    let argv = confirmed_argv(&rig.name, &detail, &format!("{}|{}", before.0, before.1));
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();

    let (code, out, err) = rig.run(&refs);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("is a different tmux session than the one confirmed"),
        "{err}"
    );
    assert!(
        err.contains(&format!(
            "  Confirmed: tmux {} (created {})",
            before.0, before.1
        )),
        "{err}"
    );
    assert!(
        err.contains(&format!(
            "  Now:       tmux {} (created {})",
            after.0, after.1
        )),
        "{err}"
    );
    assert!(rig.session_is_live(), "the stranger survives");
    assert!(exists(&rig.dir), "live state preserved");
    assert!(!exists(&rig.archive()), "no archive for a refused end");
}

#[test]
fn an_end_refuses_when_the_server_record_is_lost_after_confirmation() {
    let rig = Rig::new("reclost");
    let (id, created) = live_identity(&rig);
    let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("meta");
    let kept: Vec<&str> = meta
        .lines()
        .filter(|line| !line.starts_with("tmux_server"))
        .collect();
    std::fs::write(rig.dir.join("meta"), kept.join("\n") + "\n").expect("record removed");
    let detail = rig.archive().display().to_string();
    let argv = confirmed_argv(&rig.name, &detail, &format!("{id}|{created}"));
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();

    let (code, out, err) = rig.run(&refs);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("has no positive server record, so ae cannot prove what was confirmed"),
        "{err}"
    );
    assert!(
        err.contains(&format!("  Confirmed: tmux {id} (created {created})")),
        "{err}"
    );
    assert!(rig.session_is_live(), "the session survives");
    assert!(exists(&rig.dir), "live state preserved");
    assert!(!exists(&rig.archive()), "no archive for a refused end");
}

#[test]
fn self_is_a_claim_about_one_session_and_cannot_be_combined_with_all() {
    let mut cmd = ae();
    cmd.env("AE_HOME", "/tmp");
    let out = bounded(
        cmd.args(["_stop", "-y", "--self", "all"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the ae binary should run"),
        Duration::from_secs(10),
    )
    .expect("the core returned");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("cannot be combined with 'all'"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_stopped_session_still_ends_the_ordinary_way() {
    // The stop-now-end-later flow, and the reason it needs no acknowledgement:
    // the target's POSITIVE record names a server that verifiably lacks the
    // session, which is clause (c) of the invariant.
    let rig = Rig::new("later");
    let (code, _, err) = rig.run(&["_stop", &rig.name]);
    assert_eq!(code, Some(0), "{err}");
    assert!(!rig.session_is_live());

    let (code, out, err) = rig.run(&["_end", "-f", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.contains(&format!("Archived {UUID}")), "{out}");
    assert!(exists(&rig.archive()), "the archive is published");
    assert!(!exists(&rig.dir), "the live session state is gone");
}

#[test]
fn compact_hands_the_relaunch_the_frozen_roster() {
    let rig = Rig::new("compact");
    let plan = rig.home.join("plan");
    // `--digest-only` is the one explicit degradation: it skips the semantic
    // handover, which needs a live agent to answer.
    let (code, out, err) = rig.run(&[
        "_compact",
        "-f",
        "--digest-only",
        &rig.name,
        "--exec-plan",
        plan.to_str().unwrap(),
    ]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");

    // The four stdout contract lines, in order, and nothing else.
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    assert_eq!(lines[0], format!("Archived {UUID}"));
    assert!(lines[1].starts_with("Archive: "), "{out}");
    assert!(lines[2].ends_with("/digest.md"), "{out}");
    assert!(lines[3].starts_with("Recovery: "), "{out}");

    assert!(exists(&rig.archive()), "the archive is published");
    assert!(!exists(&rig.dir), "the source session is gone");
    assert!(!rig.session_is_live(), "the tmux session is gone");

    // THE FROZEN ROSTER, not a config re-read.
    let record = std::fs::read_to_string(&plan).expect("the exec plan is published");
    let fields: Vec<&str> = record.trim_end().split('\u{1f}').collect();
    assert_eq!(fields.len(), 6, "{record:?}");
    assert_eq!(fields[0], rig.name, "the child's name");
    assert_eq!(fields[1], UUID, "the archive it inherits");
    assert_eq!(fields[5], "main=fake workers=-", "the FROZEN roster");
    assert!(
        fields[4].starts_with(UUID),
        "the --from proof: {:?}",
        fields[4]
    );
}

#[test]
fn compact_reads_the_roster_from_the_freeze_and_not_from_a_later_config() {
    let rig = Rig::new("frozen");
    // Rewrite the config to name a DIFFERENT main between the rig's creation
    // and the compact: the freeze runs first inside the operation, so what the
    // plan must carry is whatever the freeze saw — never a second read.
    let plan = rig.home.join("plan");
    let (code, out, err) = rig.run(&[
        "_compact",
        "-f",
        "--digest-only",
        &rig.name,
        "--exec-plan",
        plan.to_str().unwrap(),
    ]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    let record = std::fs::read_to_string(&plan).expect("the exec plan is published");
    let roster = record.trim_end().split('\u{1f}').nth(5).unwrap_or_default();
    assert_eq!(roster, "main=fake workers=-");
    // And the plan is the ONLY place the relaunch needs to look: it also
    // carries the origin and the config the frozen session recorded.
    let fields: Vec<&str> = record.trim_end().split('\u{1f}').collect();
    assert_eq!(fields[2], rig.home.display().to_string(), "the origin");
    assert_eq!(
        fields[3],
        rig.home.join("config").display().to_string(),
        "the config"
    );
}

#[test]
fn end_refuses_a_target_it_does_not_know() {
    let scratch = Scratch::new(OwnedScratch::root("lc", "missing").keep());
    let home = &scratch.home;
    let mut cmd = ae();
    cmd.env("AE_HOME", home);
    let out = bounded(
        cmd.args(["_end", "-f", "nosuch"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the ae binary should run"),
        Duration::from_secs(10),
    )
    .expect("the core returned");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Session 'nosuch' not found."),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn end_all_never_accepts_the_per_target_acknowledgement() {
    let mut cmd = ae();
    cmd.env("AE_HOME", "/tmp");
    let out = bounded(
        cmd.args(["_end", "-f", "--assume-stopped", "all"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the ae binary should run"),
        Duration::from_secs(10),
    )
    .expect("the core returned");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("--assume-stopped is per-target only"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Without `--exec-plan`, compact starts the child ITSELF — in this process,
/// from the frozen roster, on the server its parent ran on.
#[test]
fn compact_relaunches_the_child_in_process() {
    let rig = Rig::new("relaunch");
    // The child is a REAL launch, so its main must be an agent NAME bound in
    // `[roster]` — the shared fixture's config names a profile directly, which
    // the v2 grammar refuses.
    std::fs::write(
        rig.home.join("config"),
        "[profiles]\nfake = \"sh\"\n\n[roster]\nfake = fake\n\n[workspace]\nmain = fake\nlayout = vertical\nwatchdog = false\n",
    )
    .expect("a v2 config");
    let (code, out, err) = rig.run(&["_compact", "-f", "--digest-only", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");

    // STDOUT IS STILL THE CONTRACT: four lines, in order, and nothing else.
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 4, "{out}");
    assert_eq!(lines[0], format!("Archived {UUID}"));
    assert!(lines[3].starts_with("Recovery: "), "{out}");

    assert!(exists(&rig.archive()), "the archive is published");
    // The CHILD: a live session of the same name, on the parent's own server.
    assert!(
        rig.session_is_live(),
        "the relaunched child is running: {err}"
    );
    let meta = std::fs::read_to_string(rig.dir.join("meta")).unwrap_or_default();
    assert!(
        meta.contains(&format!("parent_archive_id={UUID}")),
        "the child records its lineage:\n{meta}"
    );
    assert!(
        meta.contains("seat.main=fake"),
        "the child starts the FROZEN roster:\n{meta}"
    );
}

/// The child compact starts under the same name takes the SOURCE session's goal (#72): the
/// archive carries it as `source_goal` and the digest prints it, so ae transports the fact
/// instead of making the successor re-derive it. Under the same name it is the same session
/// carried on, so the launch says nothing about it (only `--from` into a new name does) and
/// journals no `goal` event: a seat whose tool stamps no `launch_time` would be told such an
/// event as a change of goal.
#[test]
fn compact_hands_the_child_the_source_goal() {
    const GOAL: &str = "ship the compact goal fix";
    let rig = Rig::new("goal");
    std::fs::write(
        rig.home.join("config"),
        "[profiles]\nfake = \"sh\"\n\n[roster]\nfake = fake\n\n[workspace]\nmain = fake\nlayout = vertical\nwatchdog = false\n",
    )
    .expect("a v2 config");
    let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("the source meta");
    std::fs::write(rig.dir.join("meta"), format!("{meta}goal={GOAL}\n"))
        .expect("the source meta with a goal");

    let (code, out, err) = rig.run(&["_compact", "-f", "--digest-only", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(
        rig.session_is_live(),
        "the relaunched child is running: {err}"
    );

    let meta = std::fs::read_to_string(rig.dir.join("meta")).unwrap_or_default();
    let goals: Vec<&str> = meta.lines().filter(|l| l.starts_with("goal=")).collect();
    assert_eq!(
        goals,
        [format!("goal={GOAL}")],
        "the child starts with the source's goal:\n{meta}"
    );
    assert!(
        !err.contains("goal inherited"),
        "a child under the source's own name says nothing about its goal:\n{err}"
    );
    let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
    assert!(
        !events.contains("\"action\":\"goal\""),
        "the seed journals no goal event:\n{events}"
    );
}

// ---------------------------------------------------------------------------
// the AMBIENT server, isolated
// ---------------------------------------------------------------------------

/// A rig whose "ambient" tmux server is nobody else's.
struct AmbientRig {
    home: PathBuf,
}

impl AmbientRig {
    fn new(tag: &str) -> Self {
        let home = OwnedScratch::root("amb", tag).keep();
        std::fs::create_dir_all(home.join("sessions")).expect("a scratch AE_HOME");
        Self { home }
    }

    /// tmux with the OPERATOR'S ENVIRONMENT DROPPED.
    fn tmux(&self, tail: &[&str]) -> (bool, String) {
        let mut invocation = super::parity::Invocation::new("tmux")
            .env_cleared()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("TMUX_TMPDIR", &self.home)
            .arg("-f")
            .arg("/dev/null");
        for arg in tail {
            invocation = invocation.arg(arg);
        }
        let out = self.home.join("t-out");
        let err = self.home.join("t-err");
        let ran = super::parity::capture::raw::run(&invocation, &self.home, &out, &err);
        let succeeded = ran.is_ok_and(|status| {
            matches!(
                status.outcome(),
                super::parity::capture::ExitOutcome::Code(0)
            )
        });
        (succeeded, std::fs::read_to_string(&out).unwrap_or_default())
    }

    /// One core subcommand, with this rig's home AND its ambient server.
    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        self.run_env(&[], args)
    }

    /// [`Self::run`] with `TMUX` and `TMUX_PANE` dropped, then `env` applied.
    fn run_env(&self, env: &[(&str, &str)], args: &[&str]) -> (Option<i32>, String, String) {
        let mut cmd = ae();
        cmd.env("AE_HOME", &self.home);
        cmd.env("TMUX_TMPDIR", &self.home);
        cmd.env_remove("TMUX");
        cmd.env_remove("TMUX_PANE");
        cmd.envs(env.iter().copied());
        for arg in args {
            cmd.arg(arg);
        }
        let out = bounded(
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("the ae binary should run"),
            Duration::from_secs(30),
        )
        .expect("the core returned");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// One public command as if a shell inside `pane` invoked it.
    fn run_inside(&self, pane: &str, args: &[&str]) -> (Option<i32>, String, String) {
        let (_, identity) = self.tmux(&["display-message", "-p", "#{socket_path} | #{pid}"]);
        let (socket, pid) = identity
            .trim()
            .split_once(" | ")
            .expect("the isolated server identity");
        let mut cmd = ae();
        cmd.env("AE_HOME", &self.home);
        cmd.env("TMUX_TMPDIR", &self.home);
        cmd.env("TMUX", format!("{socket},{pid},0"));
        cmd.env("TMUX_PANE", pane);
        for arg in args {
            cmd.arg(arg);
        }
        let out = bounded(
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("the ae binary should run"),
            Duration::from_secs(30),
        )
        .expect("the core returned");
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// A live session on the ambient server, plus the state directory that
    /// makes it one of ae's — with `server_rows` verbatim in its meta.
    fn plant(&self, name: &str, server_rows: &str) -> PathBuf {
        assert!(
            self.tmux(&["new-session", "-d", "-s", name, "sh"]).0,
            "the ambient session '{name}' starts"
        );
        // THE ISOLATION GUARD, checked before anything acts.
        let live = self.sessions();
        assert_eq!(
            live,
            vec![name.to_owned()],
            "the ambient server must be this rig's alone"
        );
        let dir = self.home.join("sessions").join(name);
        std::fs::create_dir_all(&dir).expect("a session dir");
        std::fs::write(
            dir.join("meta"),
            format!(
                "session={name}\nsession_id={UUID}\nmode=local\nlayout=vertical\n\
                 work_dir={home}\norigin={home}\nmain_pane=%0\nschema=2\n\
                 seat.main=lead\nprofile.main=fake\nagent_bin.main=sh\n{server_rows}",
                home = self.home.display(),
            ),
        )
        .expect("a v2 meta");
        dir
    }

    fn sessions(&self) -> Vec<String> {
        let (_, listed) = self.tmux(&["list-sessions", "-F", "#{session_name}"]);
        listed.lines().map(str::to_owned).collect()
    }
}

impl Drop for AmbientRig {
    fn drop(&mut self) {
        let _ = self.tmux(&["kill-server"]);
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[test]
fn a_bare_stop_from_a_non_ae_tmux_pane_has_no_inferred_target() {
    let rig = AmbientRig::new("foreignstop");
    assert!(
        rig.tmux(&["new-session", "-d", "-s", "foreign", "sh"]).0,
        "the non-ae session starts"
    );
    let pane = first_pane(
        |args| rig.tmux(args),
        &["-t", "=foreign"],
        Instant::now() + SETUP_WAIT,
    );
    let pane = pane.as_str();

    let (code, out, err) = rig.run_inside(pane, &["stop"]);

    assert_eq!(code, Some(2), "stdout: {out}\nstderr: {err}");
    assert_eq!(
        err,
        stop_gap(&format!(
            "pane {pane:?} is in session \"foreign\", which has no usable recorded tmux server"
        ))
    );
    assert_eq!(rig.sessions(), vec!["foreign"], "nothing was killed");
}

#[test]
fn a_bare_stop_without_a_usable_tmux_marker_does_not_claim_it_is_outside_tmux() {
    let rig = AmbientRig::new("stopnotmux");
    assert!(rig.tmux(&["new-session", "-d", "-s", "foreign", "sh"]).0);
    let pane = first_pane(
        |args| rig.tmux(args),
        &["-t", "=foreign"],
        Instant::now() + SETUP_WAIT,
    );
    let pane = pane.as_str();

    // The marker is absent, or names no socket, while a real pane is inherited.
    for marker in [&[][..], &[("TMUX", "relative,1,0")][..]] {
        let env = [marker, &[("TMUX_PANE", pane)]].concat();
        let (code, out, err) = rig.run_env(&env, &["stop"]);

        assert_eq!(code, Some(2), "stdout: {out}\nstderr: {err}");
        assert_eq!(
            err,
            stop_gap("no usable tmux socket marker ($TMUX is unset or names no socket)")
        );
    }
    assert_eq!(rig.sessions(), vec!["foreign"], "nothing was killed");
}

#[test]
fn a_bare_stop_with_no_pane_id_names_that_before_the_usage() {
    let rig = AmbientRig::new("stopnopane");
    assert!(rig.tmux(&["new-session", "-d", "-s", "foreign", "sh"]).0);

    let (code, out, err) = rig.run_inside("", &["stop"]);

    assert_eq!(code, Some(2), "stdout: {out}\nstderr: {err}");
    assert_eq!(err, stop_gap("no usable pane id was given"));
    assert_eq!(rig.sessions(), vec!["foreign"], "nothing was killed");
}

#[test]
fn an_empty_pane_flag_is_not_blamed_on_the_environment() {
    let rig = AmbientRig::new("stopemptyflag");
    assert!(rig.tmux(&["new-session", "-d", "-s", "foreign", "sh"]).0);
    let pane = first_pane(
        |args| rig.tmux(args),
        &["-t", "=foreign"],
        Instant::now() + SETUP_WAIT,
    );

    let (code, out, err) = rig.run_inside(&pane, &["stop", "--pane="]);

    assert_eq!(code, Some(2), "stdout: {out}\nstderr: {err}");
    assert_eq!(err, stop_gap("no usable pane id was given"));
    assert_eq!(rig.sessions(), vec!["foreign"], "nothing was killed");
}

#[test]
fn a_bare_stop_from_a_session_with_an_unusable_server_record_says_so() {
    let rig = AmbientRig::new("stopbadrec");
    rig.plant("ambold", "tmux_server_kind=ambiguous\ntmux_server=work\n");
    let pane = first_pane(
        |args| rig.tmux(args),
        &["-t", "=ambold"],
        Instant::now() + SETUP_WAIT,
    );
    let pane = pane.as_str();

    let (code, out, err) = rig.run_inside(pane, &["stop"]);

    assert_eq!(code, Some(2), "stdout: {out}\nstderr: {err}");
    assert_eq!(
        err,
        stop_gap(&format!(
            "pane {pane:?} is in session \"ambold\", which has no usable recorded tmux server"
        ))
    );
    assert_eq!(rig.sessions(), vec!["ambold"], "nothing was killed");
}

#[test]
fn a_bare_stop_whose_recorded_server_does_not_answer_claims_no_mismatch() {
    let rig = Rig::new("stopdeadrec");
    let foreign = rig.foreign_namesake("dead");
    assert!(
        rig.tmux(&["kill-server"]).0,
        "the recorded server goes away"
    );

    let (code, out, err) = rig.run_from(&["stop"], Some((&foreign.socket, &foreign.pane)));

    assert_eq!(code, Some(2), "stdout: {out}\nstderr: {err}");
    assert_eq!(
        err,
        stop_gap(&format!(
            "pane {:?} is in session {:?}, whose recorded tmux server cannot be proved to be this one",
            foreign.pane, rig.name
        ))
    );
    assert!(exists(&rig.dir), "the recorded state stays intact");
}

#[test]
fn a_bare_stop_from_a_pane_tmux_cannot_read_names_that_before_the_usage() {
    let rig = Rig::new("stopunread");

    let (code, out, err) = rig.run_from(&["stop"], Some((&rig.sock, "%9999")));

    assert_eq!(code, Some(2), "stdout: {out}\nstderr: {err}");
    assert_eq!(err, stop_gap("tmux did not report pane \"%9999\""));
    assert!(rig.session_is_live(), "the recorded session stays live");
}

/// B2: an unresolvable server record must not be answered with the ambient one.
#[test]
fn an_ambiguous_server_record_refuses_the_rename_rather_than_taking_an_ambient_session() {
    let rig = AmbientRig::new("ambrn");
    let dir = rig.plant("ambold", "tmux_server_kind=ambiguous\ntmux_server=work\n");

    let (code, out, err) = rig.run(&["rename", "ambold", "ambnew"]);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("tmux_server_kind") && err.contains("tmux_server"),
        "the refusal names the rows an operator has to fix: {err}"
    );
    assert!(err.contains("Nothing was renamed"), "{err}");

    // THE POINT.
    let live = rig.sessions();
    assert!(
        live.iter().any(|name| name == "ambold"),
        "the ambient session must be untouched: {live:?}"
    );
    assert!(
        !live.iter().any(|name| name == "ambnew"),
        "nothing was renamed: {live:?}"
    );
    assert!(exists(&dir), "the state directory stays put");
    assert!(!exists(&rig.home.join("sessions").join("ambnew")));
}

/// The control: a record with NO server rows is not the same defect.
#[test]
fn a_session_that_records_no_server_still_renames_on_the_ambient_one() {
    let rig = AmbientRig::new("ambok");
    // This fixture has no helper links or monitor panes; disable the watchdog
    // explicitly so the test stays scoped to ambient-server resolution.
    rig.plant("ambplain", "watchdog=false\n");

    let (code, out, err) = rig.run(&["rename", "ambplain", "ambmoved"]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(out.contains("Renamed 'ambplain' → 'ambmoved'"), "{out}");
    let live = rig.sessions();
    assert!(
        live.iter().any(|name| name == "ambmoved"),
        "the ambient session was renamed: {live:?}"
    );
    assert!(exists(&rig.home.join("sessions").join("ambmoved")));
}

/// A0: renaming a session to its own name is a validated immediate no-op, not
/// a second lock on the same lifecycle file (which waits out the lock bound
/// and then blames another operation). Smallest defeating mutation: acquire
/// the second old/new lock when the names are equal.
#[test]
fn rename_with_the_same_name_is_an_immediate_validated_no_op() {
    let rig = Rig::new("samen");
    let before = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
    let (code, out, err) = rig.run(&["rename", &rig.name, &rig.name]);
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(
        out.contains(&format!("already named '{}'", rig.name)),
        "an explicit no-op, not a lifecycle error: {out}"
    );
    assert!(err.is_empty(), "no warning on a clean no-op: {err}");
    assert!(rig.session_is_live(), "the session keeps running");
    assert_eq!(
        std::fs::read_to_string(rig.dir.join("meta")).expect("the meta"),
        before,
        "the no-op writes nothing"
    );
}

/// A0: the same-name no-op needs no live session, and an armed crash seam
/// stays silent on a no-op — a no-op performs no transaction and emits no
/// fabricated boundary. Smallest defeating mutation: attest the armed value
/// without performing its named publication.
#[test]
fn rename_with_the_same_name_is_a_no_op_stopped_and_armed() {
    let rig = Rig::new("samenstop");
    assert!(
        rig.tmux(&["kill-session", "-t", &format!("={}", rig.name)])
            .0,
        "stop the session outside ae"
    );
    let mut cmd = ae();
    cmd.env("AE_HOME", &rig.home);
    cmd.env("AE_TEST_RENAME_CRASH_AT", "after-intent");
    cmd.env_remove("TMUX");
    cmd.env_remove("TMUX_PANE");
    for arg in ["rename", &rig.name, &rig.name] {
        cmd.arg(arg);
    }
    let out = bounded(
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the ae binary should run"),
        Duration::from_secs(30),
    )
    .expect("the core returned");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains(&format!("already named '{}'", rig.name)),
        "{stdout}"
    );
    assert!(
        !stderr.contains("rename-crash-boundary"),
        "a no-op emits no boundary: {stderr}"
    );
}

/// A0: the same-name no-op still validates its source — an unknown name is a
/// refusal, not a success.
#[test]
fn rename_with_the_same_name_refuses_a_missing_source() {
    let rig = Rig::new("samenmiss");
    let (code, out, err) = rig.run(&["rename", "nosuch", "nosuch"]);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(out.is_empty(), "nothing was renamed: {out}");
    assert!(err.contains("Nothing was renamed"), "{err}");
}

/// Run `rename` with extra environment (the crash seam lives in it).
fn rename_with_env(
    rig: &Rig,
    extra: &[(&str, &str)],
    old: &str,
    new: &str,
) -> (Option<i32>, String, String) {
    rename_with_env_bounded(rig, extra, old, new, Duration::from_secs(30))
}

/// [`rename_with_env`] under an explicit bound: an armed crash cut parks up to
/// 60 seconds past its committed facts, so a crash fixture kills the parked
/// process instead of waiting it out. `None` is the kill.
fn rename_with_env_bounded(
    rig: &Rig,
    extra: &[(&str, &str)],
    old: &str,
    new: &str,
    limit: Duration,
) -> (Option<i32>, String, String) {
    let mut cmd = ae();
    cmd.env("AE_HOME", &rig.home);
    cmd.env_remove("TMUX");
    cmd.env_remove("TMUX_PANE");
    for (key, value) in extra {
        cmd.env(key, value);
    }
    for arg in ["rename", old, new] {
        cmd.arg(arg);
    }
    let Some(out) = bounded(
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the ae binary should run"),
        limit,
    ) else {
        return (None, String::new(), String::new());
    };
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// IMPORTANT 3 / the RETRY half of the fix: a rename that crashed at
/// `after-intent` over a vanished server must CONVERGE when the boot proof
/// holds — `recover`'s Unknown arm crosses the same gate as the fresh
/// preflight. Smallest defeating mutation: restore the unconditional refusal
/// in `recover` alone (the fresh preflight test stays green, this one goes
/// RED).
#[test]
fn a_crashed_rename_retry_crosses_the_boot_proof() {
    let rig = Rig::new("immrecov");
    let last_live = immortal_fixture(&rig);
    let boot = (last_live + 3600).to_string();
    let (code, out, err) = rename_with_env_bounded(
        &rig,
        &[
            ("AE_TEST_RENAME_CRASH_AT", "after-intent"),
            ("AE_TEST_BOOT_TIME", &boot),
        ],
        &rig.name,
        "recfresh",
        Duration::from_secs(5),
    );
    assert_eq!(
        code, None,
        "the armed rename is killed while parked: {out}{err}"
    );
    let intent = rig
        .home
        .join("sessions")
        .join(format!(".rename.{}.recfresh.intent", rig.name));
    let body = std::fs::read_to_string(&intent).unwrap_or_default();
    assert!(
        body.contains("phase=prepared"),
        "the crash left the durable intent: {body}"
    );

    // The retry reads the pending carrier; its liveness proof is `recover`'s.
    let (code, out, err) = rig.run_with_env(
        &[("AE_TEST_BOOT_TIME", &boot)],
        &["rename", &rig.name, "recfresh"],
    );
    assert_eq!(code, Some(0), "stdout: {out}\nstderr: {err}");
    assert!(
        out.contains(&format!("Renamed '{}' → 'recfresh'", rig.name)),
        "{out}"
    );
    assert!(!exists(&rig.dir), "the old address is gone");
    assert!(
        exists(&rig.home.join("sessions").join("recfresh")),
        "the retry converged at the new address"
    );
}

/// The retry refuses when the boot proof does NOT hold: `recover` must not
/// treat a merely unreachable server as stopped either. The crash fixture is
/// identical; only the claimed boot moves before the session's last activity.
#[test]
fn a_crashed_rename_retry_without_the_boot_proof_refuses() {
    let rig = Rig::new("immnoresc");
    let last_live = immortal_fixture(&rig);
    let passing = (last_live + 3600).to_string();
    let (code, out, err) = rename_with_env_bounded(
        &rig,
        &[
            ("AE_TEST_RENAME_CRASH_AT", "after-intent"),
            ("AE_TEST_BOOT_TIME", &passing),
        ],
        &rig.name,
        "noresfresh",
        Duration::from_secs(5),
    );
    assert_eq!(
        code, None,
        "the armed rename is killed while parked: {out}{err}"
    );
    let intent = rig
        .home
        .join("sessions")
        .join(format!(".rename.{}.noresfresh.intent", rig.name));
    assert!(
        std::fs::read_to_string(&intent)
            .unwrap_or_default()
            .contains("phase=prepared"),
        "the crash left the durable intent"
    );

    let failing = (last_live - 3600).to_string();
    let (code, out, err) = rig.run_with_env(
        &[("AE_TEST_BOOT_TIME", &failing)],
        &["rename", &rig.name, "noresfresh"],
    );
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("cannot prove")
            && err.contains("refusing a retry")
            && err.contains("Nothing was renamed"),
        "{err}"
    );
    assert!(exists(&rig.dir), "the state stays put");
    assert!(
        !exists(&rig.home.join("sessions").join("noresfresh")),
        "nothing converged"
    );
}

/// A2: an unknown, empty or combined crash value refuses before rename side
/// effects in CHECKOUT. Smallest defeating mutation: accept any nonempty
/// value as armed.
#[test]
fn rename_with_a_malformed_crash_value_refuses_before_side_effects() {
    let rig = Rig::new("badseam");
    let meta_before = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
    for value in ["bogus", "", "after-intent,after-meta", "after-intent "] {
        let (code, out, err) = rename_with_env(
            &rig,
            &[("AE_TEST_RENAME_CRASH_AT", value)],
            &rig.name,
            "fresh",
        );
        assert_eq!(
            code,
            Some(1),
            "value {value:?}: stdout: {out}\nstderr: {err}"
        );
        assert!(
            err.contains("is not a rename crash boundary") && err.contains("Nothing was renamed"),
            "value {value:?}: {err}"
        );
        assert!(out.is_empty(), "value {value:?}: {out}");
    }
    assert!(rig.session_is_live(), "the live session survives");
    assert_eq!(
        std::fs::read_to_string(rig.dir.join("meta")).expect("the meta"),
        meta_before,
        "no write past a malformed seam"
    );
    assert!(
        !rig.home
            .join("sessions")
            .join(format!(".rename.{}.fresh.intent", rig.name))
            .exists(),
        "no intent past a malformed seam"
    );
}

/// A2: an armed seam over a LIVE source refuses before mutation — the cuts
/// name stopped facts only, and a live rename no cut covers must not run
/// armed. Smallest defeating mutation: ignore the armed value on the live
/// path.
#[test]
fn rename_armed_over_a_live_source_refuses_before_mutation() {
    let rig = Rig::new("liveseam");
    let meta_before = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
    let (code, out, err) = rename_with_env(
        &rig,
        &[("AE_TEST_RENAME_CRASH_AT", "after-intent")],
        &rig.name,
        "fresh",
    );
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("is live") && err.contains("Nothing was renamed"),
        "{err}"
    );
    assert!(
        !err.contains("rename-crash-boundary"),
        "no cut fires: {err}"
    );
    assert!(rig.session_is_live(), "the live session survives");
    assert_eq!(
        std::fs::read_to_string(rig.dir.join("meta")).expect("the meta"),
        meta_before
    );
}

/// A2: `after-work-move` arms nothing committable in local mode, so it
/// refuses before side effects. Smallest defeating mutation: let a local
/// rename arm the work-move cut and hang waiting for its attestation.
#[test]
fn rename_armed_for_a_work_move_refuses_a_local_mode_before_side_effects() {
    let rig = Rig::new("localseam");
    assert!(
        rig.tmux(&["kill-session", "-t", &format!("={}", rig.name)])
            .0,
        "stop the session outside ae"
    );
    let (code, out, err) = rename_with_env(
        &rig,
        &[("AE_TEST_RENAME_CRASH_AT", "after-work-move")],
        &rig.name,
        "fresh",
    );
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("names a work move") && err.contains("mode=local"),
        "{err}"
    );
    assert!(
        !rig.home
            .join("sessions")
            .join(format!(".rename.{}.fresh.intent", rig.name))
            .exists(),
        "no intent past the refusal"
    );
}

/// A1: an unreachable recorded server is unknown liveness, not stopped — the
/// rename refuses before mutation. Smallest defeating mutation: treat a
/// failed tmux query as absence.
#[test]
fn rename_with_an_unreachable_server_refuses_unknown_liveness() {
    let rig = Rig::new("noserver");
    assert!(
        rig.tmux(&["kill-session", "-t", &format!("={}", rig.name)])
            .0,
        "stop the session outside ae"
    );
    // Re-point the record at a socket that can never answer.
    let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
    let dead = meta.replace(
        &rig.sock.display().to_string(),
        "/tmp/ae-rename-noserver/dead.sock",
    );
    assert_ne!(dead, meta, "the record named the rig socket");
    assert!(std::fs::write(rig.dir.join("meta"), dead).is_ok());
    let (code, out, err) = rig.run(&["rename", &rig.name, "fresh"]);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(
        err.contains("cannot prove")
            && err.contains("stopped")
            && err.contains("Nothing was renamed"),
        "{err}"
    );
    assert!(rig.dir.is_dir(), "the state stays put");
    assert!(!rig.home.join("sessions").join("fresh").exists());
}

/// A1: a missing source directory refuses before mutation.
#[test]
fn rename_with_a_missing_source_directory_refuses() {
    let rig = Rig::new("nosource");
    let (code, out, err) = rig.run(&["rename", "nosuch", "fresh"]);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert!(err.contains("has no state directory"), "{err}");
}

/// IMPORTANT (r2-6): duplicated `origin` rows — equal or differing — refuse
/// before intent or work publication: the row drives git operations and
/// config discovery. Smallest defeating mutation: drop `origin` from the
/// exact-one set.
#[test]
fn rename_with_duplicated_origin_rows_refuses() {
    for (tag, extra) in [
        ("dupeqorg", "origin=/tmp/ae-rename-dupeqorg\n"),
        ("dupdifforg", "origin=/elsewhere\n"),
    ] {
        let rig = Rig::new(tag);
        assert!(
            rig.tmux(&["kill-session", "-t", &format!("={}", rig.name)])
                .0,
            "stop the session outside ae"
        );
        let meta_before = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
        assert!(std::fs::write(rig.dir.join("meta"), format!("{meta_before}{extra}")).is_ok());
        let (code, out, err) = rig.run(&["rename", &rig.name, "fresh"]);
        assert_eq!(code, Some(1), "{tag}: stdout: {out}\nstderr: {err}");
        assert!(
            err.contains("duplicated 'origin'") && err.contains("Nothing was renamed"),
            "{tag}: {err}"
        );
        assert!(
            !rig.home.join("sessions").join("fresh").exists(),
            "{tag}: no move"
        );
    }
}

/// IMPORTANT I5: duplicated `session_id` rows — equal or differing — refuse
/// without mutation. Stable identity with two UUID claims is unknown, not
/// the first claim. Smallest defeating mutation: first-row-wins identity.
#[test]
fn rename_with_duplicated_session_id_rows_refuses() {
    for (tag, extra) in [
        (
            "dupeq",
            "session_id=e795c9e9-1234-4890-abcd-ef0123456789\nsession_id=e795c9e9-1234-4890-abcd-ef0123456789\n",
        ),
        (
            "dupdiff",
            "session_id=e795c9e9-1234-4890-abcd-ef0123456789\nsession_id=0199c0de-1234-4890-abcd-ef0123456789\n",
        ),
    ] {
        let rig = Rig::new(tag);
        assert!(
            rig.tmux(&["kill-session", "-t", &format!("={}", rig.name)])
                .0,
            "stop the session outside ae"
        );
        let meta_before = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
        assert!(std::fs::write(rig.dir.join("meta"), format!("{meta_before}{extra}")).is_ok());
        let (code, out, err) = rig.run(&["rename", &rig.name, "fresh"]);
        assert_eq!(code, Some(1), "{tag}: stdout: {out}\nstderr: {err}");
        assert!(
            err.contains("duplicated 'session_id'") && err.contains("Nothing was renamed"),
            "{tag}: {err}"
        );
        assert_eq!(
            std::fs::read_to_string(rig.dir.join("meta")).expect("the meta"),
            format!("{meta_before}{extra}"),
            "{tag}: the damaged meta is reported, not rewritten"
        );
        assert!(
            !rig.home.join("sessions").join("fresh").exists(),
            "{tag}: no move"
        );
    }
}

/// B2, the watchdog half: start, stop and status all address the session by
/// name on the server the record names, so an unresolvable record has to stop
/// them too.
#[test]
fn an_ambiguous_server_record_refuses_every_watchdog_command() {
    let rig = AmbientRig::new("ambwd");
    rig.plant("ambwd1", "tmux_server_kind=ambiguous\ntmux_server=work\n");

    for verb in ["status", "start", "stop"] {
        let (code, out, err) = rig.run(&["_watchdog", verb, "ambwd1"]);
        assert_eq!(code, Some(1), "{verb}: stdout: {out}\nstderr: {err}");
        assert!(
            err.contains("tmux_server_kind") && err.contains("The watchdog was not touched"),
            "{verb}: {err}"
        );
    }
}

/// I1: a handover that never happened is RECORDED as not having happened.
#[test]
fn a_supervisor_that_never_started_is_recorded_as_a_failed_stop() {
    let rig = Rig::new("nosuper");
    let mut cmd = ae();
    cmd.env("AE_HOME", &rig.home);
    cmd.env("PATH", "");
    cmd.env_remove("TMUX");
    cmd.env_remove("TMUX_PANE");
    let out = bounded(
        cmd.args(["_stop", "--self", &rig.name, "-y"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the ae binary should run"),
        Duration::from_secs(30),
    )
    .expect("the core returned");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("could not start the supervisor"),
        "{stderr}"
    );

    let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
    assert!(
        events.contains("\"action\":\"stop-request\""),
        "the intent was recorded: {events}"
    );
    assert!(
        events.contains("\"action\":\"stop-result\""),
        "and so must the outcome be — a request with no result reads as a stop still running: {events}"
    );
    assert!(
        events.contains("FAILED: supervisor did not start"),
        "the result says what failed: {events}"
    );
    assert!(rig.session_is_live(), "nothing was stopped");
}

/// I2: `stop all` from inside a target ASKS, when there is a terminal to ask on.
#[test]
fn stop_all_from_inside_a_target_prompts_on_a_terminal() {
    let rig = AmbientRig::new("stpall");
    rig.plant("stpone", "");
    let pane = first_pane(
        |args| rig.tmux(args),
        &["-t", "stpone"],
        Instant::now() + SETUP_WAIT,
    );
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "lead"])
            .0
    );

    // The command runs as a PANE's process, so its stdin is a tty.
    let script = rig.home.join("runner.sh");
    let log = rig.home.join("stop-out");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nAE_HOME={home} {ae} _stop all --pane {pane} > {log} 2>&1\n\
             echo \"EXIT:$?\" >> {log}\nsleep 30\n",
            home = rig.home.display(),
            ae = env!("CARGO_BIN_EXE_ae"),
            log = log.display(),
        ),
    )
    .expect("the runner");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("an executable runner");
    }
    assert!(
        rig.tmux(&[
            "new-session",
            "-d",
            "-s",
            "runner",
            &script.display().to_string()
        ])
        .0,
        "the runner pane starts"
    );

    let read = || std::fs::read_to_string(&log).unwrap_or_default();
    let mut said = String::new();
    for _ in 0..200 {
        said = read();
        if said.contains("Stop all") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        said.contains("Stop all") && said.contains("[y/N]"),
        "the fleet stop must ASK before it detaches: {said:?}"
    );

    // Answering no stops nothing — and proves the process was really waiting on
    // that terminal rather than having printed and moved on.
    assert!(rig.tmux(&["send-keys", "-t", "runner", "n", "Enter"]).0);
    for _ in 0..200 {
        said = read();
        if said.contains("EXIT:") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(said.contains("Nothing was stopped."), "{said:?}");
    assert!(said.contains("EXIT:1"), "{said:?}");
    let live = rig.sessions();
    assert!(
        live.iter().any(|name| name == "stpone"),
        "the fleet is untouched: {live:?}"
    );
}

/// An unpaired target cannot prove that it owns the caller. With no terminal,
/// the ordinary fleet confirmation refuses and names its authorization flag.
#[test]
fn stop_all_from_inside_a_target_with_no_terminal_still_needs_the_flag() {
    let rig = AmbientRig::new("stpntty");
    rig.plant("stptwo", "");
    let pane = first_pane(
        |args| rig.tmux(args),
        &["-t", "stptwo"],
        Instant::now() + SETUP_WAIT,
    );
    assert!(
        rig.tmux(&["set-option", "-p", "-t", &pane, "@ae_agent", "lead"])
            .0
    );

    let (code, out, err) = rig.run_inside(&pane, &["_stop", "all", "--pane", &pane]);
    assert_eq!(code, Some(1), "stdout: {out}\nstderr: {err}");
    assert_eq!(
        err,
        "Error: 'stop all' stops every running ae session (1), and there is no terminal to confirm on.\n  Re-run with -y: ae stop all -y\n  Nothing was stopped.\n"
    );
    let live = rig.sessions();
    assert!(
        live.iter().any(|name| name == "stptwo"),
        "nothing was stopped: {live:?}"
    );
}

/// The identity a fleet member records when its name is first confirmed.
const CONFIRMED_UUID: &str = "55555555-5555-5555-5555-555555555555";
/// The identity of the session which takes that name during the question.
const REPLACEMENT_UUID: &str = "44444444-4444-4444-4444-444444444444";

/// Who asks: a terminal outside ae, a terminal in a pane of a target, or the
/// tmux client of a target whose command has no terminal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FleetAsk {
    Outside,
    Inside,
    Client,
}

/// One more live session of this rig's fleet, recording `id` if it has one.
fn fleet_member(rig: &Rig, name: &str, id: Option<&str>) -> PathBuf {
    let open = ["new-session", "-d", "-P", "-F", "#{pane_id}", "-s", name];
    let (started, pane) = rig.tmux(&[open.as_slice(), &["sh"]].concat());
    assert!(started, "{name} starts");
    let identity = id.map_or_else(String::new, |id| {
        format!("session_id={id}\nsession_id_origin=session\n")
    });
    let meta = format!(
        "session={name}\n{identity}work_dir={home}\norigin={home}\nmode=local\n\
         layout=vertical\nconfig={home}/config\nmain_pane={pane}\ntmux_server_kind=socket\n\
         tmux_server={sock}\nschema=2\nseat.main=lead\nprofile.main=fake\nagent_bin.main=sh\n",
        home = rig.home.display(),
        pane = pane.trim(),
        sock = rig.sock.display(),
    );
    let dir = rig.home.join("sessions").join(name);
    let recorded =
        std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join("meta"), meta));
    assert!(recorded.is_ok(), "{name} is recorded: {recorded:?}");
    dir
}

/// Ask `stop all` on a terminal of its own, in a session no record owns. The
/// pane stays after the command, with its exit status on the screen.
fn fleet_asking_pane(rig: &Rig, ask: FleetAsk) -> String {
    let home = rig.home.display();
    let (caller, flag) = if ask == FleetAsk::Inside {
        let sock = rig.sock.display();
        let caller = format!(
            "TMUX='{sock},fixture,0' TMUX_PANE='{pane}' AE_TMUX_SERVER_KIND=socket \
             AE_TMUX_SERVER='{sock}'",
            pane = rig.pane,
        );
        (caller, format!(" --pane '{}'", rig.pane))
    } else {
        ("-u TMUX -u TMUX_PANE".to_owned(), String::new())
    };
    let line = format!(
        "env {caller} HOME='{home}' AE_HOME='{home}' CONFIG_FILE='{home}/config' \
         '{ae}' _stop all{flag}; echo EXIT:$?:END; exec cat",
        ae = env!("CARGO_BIN_EXE_ae"),
    );
    let open = ["new-session", "-d", "-P", "-F", "#{pane_id}", "-s", "asker"];
    let (started, pane) = rig.tmux(&[open.as_slice(), &["sh", "-c", &line]].concat());
    assert!(started, "the asking pane starts");
    pane.trim().to_owned()
}

/// F9 and F10 of `docs/internals/stop-identity-contract.md` on one route. While
/// the question is open `aanew` appears, and `bswap` is ended and started again
/// under its name. `lc<tag>` is the caller of the inside routes and sorts last,
/// so its stop result says that the sweep is past all the others.
fn fleet_changed_while_asked(tag: &str, ask: FleetAsk, identified: bool) {
    let rig = Rig::new(tag);
    let confirmed = identified.then_some(CONFIRMED_UUID);
    let swapped = fleet_member(&rig, "bswap", confirmed);
    fleet_member(&rig, "kleg", None);
    let (keys, question) = if ask == FleetAsk::Client {
        (rig.attach_client().0, "the session you are in. (y/n)")
    } else {
        (fleet_asking_pane(&rig, ask), "[y/N]")
    };
    // The command of the client route returns only once its question is answered.
    let newcomer = std::thread::scope(|scope| {
        let waiting = (ask == FleetAsk::Client)
            .then(|| scope.spawn(|| rig.run_inside(&["_stop", "all", "--pane", &rig.pane])));
        rig.shown(&keys, question);

        assert!(rig.tmux(&["kill-session", "-t", "=bswap"]).0);
        assert!(std::fs::remove_dir_all(&swapped).is_ok(), "bswap is ended");
        fleet_member(&rig, "bswap", identified.then_some(REPLACEMENT_UUID));
        let newcomer = fleet_member(&rig, "aanew", None);
        let mut answer = vec!["send-keys", "-t", &keys, "y"];
        if ask != FleetAsk::Client {
            answer.push("Enter");
        }
        assert!(rig.tmux(&answer).0, "the question is answered");
        if let Some(waiting) = waiting {
            let done = waiting.join();
            assert!(matches!(done, Ok((Some(0), ..))), "the client: {done:?}");
        }
        newcomer
    });

    let screen = (ask == FleetAsk::Outside).then(|| rig.shown(&keys, ":END"));
    rig.journal_with("stop-result");
    let report = evidence("the stop result under the reused name", || {
        let journal = std::fs::read_to_string(swapped.join("events.jsonl")).unwrap_or_default();
        let result = journal.lines().find(|row| row.contains("\"stop-result\""));
        result.map(str::to_owned).ok_or(journal)
    });
    let live = ["aanew", "bswap", "kleg", &rig.name]
        .map(|name| rig.tmux(&["has-session", "-t", &format!("={name}")]).0);
    assert_eq!(
        live,
        [true, true, false, false],
        "live: newcomer, replacement, stable legacy, stable caller; {report}"
    );
    assert!(report.contains("FAILED"), "a named failure: {report}");
    let failed = screen.is_none_or(|screen| screen.contains("EXIT:1:"));
    assert!(failed, "a refused member fails the command");
    if let Some(confirmed) = confirmed {
        assert!(
            report.contains(confirmed) && report.contains(REPLACEMENT_UUID),
            "both instances are named: {report}"
        );
    }
    let untouched = std::fs::read_to_string(newcomer.join("events.jsonl")).unwrap_or_default();
    assert!(!untouched.contains("\"stop-"), "no newcomer: {untouched}");
}

#[test]
fn stop_all_asked_outside_stops_only_the_instances_it_asked_about() {
    fleet_changed_while_asked("fleetout", FleetAsk::Outside, true);
}

#[test]
fn stop_all_asked_inside_on_a_terminal_stops_only_the_instances_it_asked_about() {
    fleet_changed_while_asked("fleetin", FleetAsk::Inside, true);
}

#[test]
fn stop_all_asked_on_a_client_stops_only_the_instances_it_asked_about() {
    fleet_changed_while_asked("fleetcl", FleetAsk::Client, true);
}

/// Neither instance under the reused name records an identity: the absence they
/// share never authorizes the kill, and a legacy session is still stopped.
#[test]
fn stop_all_never_takes_a_missing_identity_for_the_confirmed_one() {
    fleet_changed_while_asked("fleetleg", FleetAsk::Outside, false);
}

/// F11: a fleet worker takes its whole payload or stops nothing. The producer
/// sends a count, a skipped count, then `<hex name>:<session id>,` per member.
#[test]
fn a_fleet_worker_stops_nothing_unless_it_takes_the_whole_payload() {
    use std::fmt::Write as _;
    let rig = Rig::new("fleetpay");
    guard_spec::keepalive(&rig);
    fleet_member(&rig, "kleg", Some(REPLACEMENT_UUID));
    let pair = |name: &str, id: &str| {
        let hex = name.bytes().fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        });
        format!("{hex}:{id},")
    };
    let first = pair(&rig.name, UUID);
    let whole = format!("--fleet=2:0:{first}{}", pair("kleg", REPLACEMENT_UUID));
    let short = format!("--fleet=2:0:{first}");
    let repeated = format!("--fleet=2:0:{first}{first}");
    let sentinel = format!("--fleet=2:0:{first}{}", pair("kleg", "-"));
    let dangling = format!("--fleet=1:0:{first}6b6c6567,");
    let refused: [&[&str]; 7] = [
        &["--supervise", "all"],
        &["--supervise", "all", &short],
        &["--supervise", "all", &repeated],
        &["--supervise", "all", &sentinel],
        &["--supervise", "all", &dangling],
        // Outer syntax: a word too many, and a payload with no worker word.
        &["--supervise", "all", &whole, "-y"],
        &["all", &whole],
    ];
    let live = || {
        [rig.name.as_str(), "kleg"]
            .map(|name| rig.tmux(&["has-session", "-t", &format!("={name}")]).0)
    };
    for tail in refused {
        let mut argv = vec!["_stop"];
        argv.extend_from_slice(tail);
        let (code, _, err) = rig.run(&argv);
        assert_ne!(code, Some(0), "{tail:?}: {err}");
        assert_eq!(live(), [true, true], "{tail:?}: {err}");
        assert!(!rig.journal().contains("\"stop-"), "{tail:?}: no row");
    }
    // The grammar above is real: the whole payload stops both members.
    let (code, _, err) = rig.run(&["_stop", "--supervise", "all", &whole]);
    assert_eq!((code, live()), (Some(0), [false, false]), "{err}");
}

/// A refused member's journal records it, and only after consent. The `-` id is
/// the one thing wrong with `bref`, and `kleg` shows whether the sweep ran.
#[test]
fn stop_all_journals_a_refused_member_only_after_consent() {
    for (index, answer) in ["n", "y", "n", "y"].into_iter().enumerate() {
        let ask = [FleetAsk::Outside, FleetAsk::Client][index / 2];
        let rig = Rig::new(&format!("fleetrow{index}"));
        let refused = fleet_member(&rig, "bref", Some("-"));
        fleet_member(&rig, "kleg", None);
        let journaled =
            || std::fs::read_to_string(refused.join("events.jsonl")).unwrap_or_default();
        let (keys, question) = if ask == FleetAsk::Client {
            (rig.attach_client().0, "the session you are in. (y/n)")
        } else {
            (fleet_asking_pane(&rig, ask), "[y/N]")
        };
        assert_eq!(journaled(), "", "no row precedes the action");
        std::thread::scope(|scope| {
            let waiting = (ask == FleetAsk::Client)
                .then(|| scope.spawn(|| rig.run_inside(&["_stop", "all", "--pane", &rig.pane])));
            rig.shown(&keys, question);
            assert!(std::fs::write(refused.join("unrelated"), "").is_ok());
            assert_eq!(journaled(), "", "no row while the question is open");
            let mut reply = vec!["send-keys", "-t", &keys, answer];
            if ask != FleetAsk::Client {
                reply.push("Enter");
            }
            assert!(rig.tmux(&reply).0, "the question is answered");
            assert!(waiting.is_none_or(|run| run.join().is_ok()));
        });
        if ask == FleetAsk::Outside {
            rig.shown(&keys, ":END");
        }
        let consented = answer == "y";
        if consented {
            rig.journal_with("stop-result");
        }
        let live = ["bref", "kleg", &rig.name]
            .map(|name| rig.tmux(&["has-session", "-t", &format!("={name}")]).0);
        let journal = journaled();
        assert_eq!(live, [true, !consented, !consented], "{index}: {journal}");
        let written = journal.lines().count();
        assert_eq!(written, 2 * usize::from(consented), "{index}: {journal}");
        let named = journal.lines().any(|row| {
            row.contains("\"stop-result\"") && row.contains("FAILED") && row.contains("session id")
        });
        let requested = journal.contains("\"stop-request\"");
        assert_eq!(
            (requested, named),
            (consented, consented),
            "{index}: {journal}"
        );
    }
}

/// The lifecycle lock EXCLUDES an end from a concurrent start or resume.
#[test]
fn a_held_lifecycle_lock_refuses_the_end_and_preserves_the_whole_session() {
    let rig = Rig::new("lock");
    let lock_path = rig
        .home
        .join("sessions")
        .join(format!(".lifecycle.{}.lock", rig.name));
    let held = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&lock_path)
        .expect("the lock file opens");
    held.try_lock().expect("this test takes the lock first");

    let (code, _, stderr) = rig.run(&["_end", "-f", &rig.name]);
    assert_eq!(code, Some(1), "the end fails rather than waiting forever");
    assert!(
        stderr.contains("another lifecycle operation (start/resume/end) is in progress")
            && stderr.contains("State preserved."),
        "the refusal says why and what it kept: {stderr}"
    );
    assert!(rig.dir.join("meta").is_file(), "the meta is still there");
    assert!(rig.session_is_live(), "and the session was never stopped");

    // Released, the very same end goes through — so the refusal was the lock
    // and not some other property of this session.
    drop(held);
    let (code, stdout, stderr) = rig.run(&["_end", "-f", &rig.name]);
    assert_eq!(code, Some(0), "stdout: {stdout}\nstderr: {stderr}");
    assert!(!rig.dir.exists(), "the uncontended end removed the session");
}

/// Attach a REAL client to `rig`'s session and return its name and process.
///
/// A confirmed stop answers the human who confirmed it, so from this round on
/// it refuses when that attachment is gone. Every positive control therefore
/// needs one.
fn attach_client(rig: &Rig, viewer: &str) -> (String, String) {
    attach_client_to(rig, &rig.name, viewer)
}

/// [`attach_client`] for a `session` that no longer has the rig's name.
fn attach_client_to(rig: &Rig, session: &str, viewer: &str) -> (String, String) {
    let attach = format!(
        "env -u TMUX tmux -S {} attach -t {session}",
        rig.sock.display()
    );
    assert!(
        rig.tmux(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            viewer,
            "-x",
            "200",
            "-y",
            "50",
            &attach,
        ])
        .0,
        "the nested client starts"
    );
    rig.client_on(session)
}

/// The `--expect-*` identity a menu confirmation proved, as the supervisor
/// receives it.
fn expectation(rig: &Rig, deadline: i64, client: (&str, &str)) -> Vec<String> {
    let (_, id) = rig.tmux(&["display-message", "-p", "-t", &rig.name, "#{session_id}"]);
    let (_, identity) = rig.tmux(&["display-message", "-p", "#{pid} | #{start_time}"]);
    let (pid, start) = identity
        .trim()
        .split_once(" | ")
        .unwrap_or_else(|| panic!("the server identity pair: {identity:?}"));
    [
        "--expect-session-id",
        id.trim(),
        "--expect-uuid",
        UUID,
        "--expect-server-pid",
        pid,
        "--expect-server-start",
        start,
        "--expect-deadline",
        &deadline.to_string(),
        "--expect-client",
        client.0,
        "--expect-client-pid",
        client.1,
        "--expect-server-kind",
        "socket",
        "--expect-server",
        &rig.sock.display().to_string(),
        "--expect-meta-agent",
        "false",
    ]
    .iter()
    .map(|word| (*word).to_owned())
    .collect()
}

/// Pause adds one role proof to the existing confirmation identity. A missing
/// role earns no writes; the same captured identity succeeds once the exact
/// role row is present and still preserves the state directory.
#[test]
fn orchestrator_pause_requires_role_under_lock_then_reaches_existing_stop() {
    let rig = Rig::new("pause-role");
    let client = attach_client(&rig, "vpause-role");
    std::fs::write(rig.dir.join("events.jsonl"), "sentinel\n").expect("a sentinel log");
    let before_meta = std::fs::read(rig.dir.join("meta")).expect("the meta bytes");
    let before_events = std::fs::read(rig.dir.join("events.jsonl")).expect("the event bytes");
    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
    let role_at = argv
        .iter()
        .position(|word| word == "--expect-meta-agent")
        .expect("the role flag");
    argv[role_at + 1] = "true".to_owned();
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();

    let (code, _, err) = rig.run(&borrowed);
    assert_ne!(code, Some(0), "{err}");
    assert!(
        err.contains("no longer proves the orchestrator role"),
        "{err}"
    );
    assert!(rig.session_is_live(), "missing role stopped the target");
    assert_eq!(std::fs::read(rig.dir.join("meta")).unwrap(), before_meta);
    assert_eq!(
        std::fs::read(rig.dir.join("events.jsonl")).unwrap(),
        before_events
    );

    let mut role_meta = String::from_utf8(before_meta).expect("text meta");
    role_meta.push_str("meta_agent=true\n");
    std::fs::write(rig.dir.join("meta"), role_meta).expect("the exact role row");
    let (code, out, err) = rig.run(&borrowed);
    assert_eq!(code, Some(0), "stdout={out} stderr={err}");
    assert!(!rig.session_is_live(), "the proven role remains live");
    assert!(exists(&rig.dir.join("meta")), "Pause preserves state");
}

fn now() -> i64 {
    ae::time::Timestamp::now().epoch()
}

/// The supervisor is the only step that holds the target's lifecycle lock, so
/// it is the only step whose answer is still true when the kill happens. Every
/// identity it was given has to be re-proven THERE, not just at the menu.
#[test]
fn a_confirmed_stop_proves_its_identity_again_under_the_lifecycle_lock() {
    for (tag, break_it, reason) in [
        ("expired", -1_i64, "expired"),
        ("future", 10_000_i64, "stamped in the future"),
    ] {
        let rig = Rig::new(&format!("expect{tag}"));
        let client = attach_client(&rig, &format!("v{tag}"));
        let mut argv = vec![
            "_stop".to_owned(),
            "--supervise".to_owned(),
            rig.name.clone(),
        ];
        argv.extend(expectation(&rig, now() + break_it, (&client.0, &client.1)));
        let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
        let (code, out, err) = rig.run(&borrowed);
        assert_ne!(code, Some(0), "{tag}: stdout={out} stderr={err}");
        assert!(
            err.contains(reason),
            "{tag}: the refusal must name the deadline, not a generic argv error: {err}"
        );
        assert!(
            rig.session_is_live(),
            "{tag}: a stale confirmation stopped the session anyway"
        );
    }

    for (tag, flag, value, reason) in [
        (
            "otherid",
            "--expect-session-id",
            "$999",
            "different tmux session",
        ),
        (
            "otheruuid",
            "--expect-uuid",
            "44444444-4444-4444-4444-444444444444",
            "state directory",
        ),
        (
            "otherserver",
            "--expect-server-pid",
            "1",
            "server was replaced",
        ),
        (
            "otherstart",
            "--expect-server-start",
            "1",
            "server was replaced",
        ),
    ] {
        let rig = Rig::new(&format!("expect{tag}"));
        let client = attach_client(&rig, &format!("v{tag}"));
        let mut argv = vec![
            "_stop".to_owned(),
            "--supervise".to_owned(),
            rig.name.clone(),
        ];
        argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
        let at = argv
            .iter()
            .position(|word| word == flag)
            .expect("the flag is in the expectation");
        argv[at + 1] = value.to_owned();
        let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
        let (code, out, err) = rig.run(&borrowed);
        assert_ne!(code, Some(0), "{tag}: stdout={out} stderr={err}");
        assert!(
            err.contains(reason),
            "{tag}: the refusal must name the identity that did not match: {err}"
        );
        assert!(
            rig.session_is_live(),
            "{tag}: a mismatched identity stopped the session anyway"
        );
        let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
        assert!(
            !events.contains("\"action\":\"stop-result\"") || events.contains("FAILED"),
            "{tag}: a refusal must never read as a completed stop: {events}"
        );
    }
}

/// The same expectation, matching, still stops the session: the lock-time
/// proof is a gate, not a wall.
#[test]
fn a_matching_confirmation_reaches_the_existing_stop_and_preserves_the_state() {
    let rig = Rig::new("expectok");
    let client = attach_client(&rig, "vok");
    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    let (code, out, err) = rig.run(&borrowed);
    assert_eq!(code, Some(0), "stdout={out} stderr={err}");
    assert!(!rig.session_is_live(), "the confirmed session is gone");
    assert!(exists(&rig.dir.join("meta")), "a stop preserves its state");
}

/// `ae app` outside tmux confirms in its own modal and has no tmux client to
/// name: an expectation whose client and client pid are both empty is that
/// answer. Everything else it carries is proven under the lock as before.
fn unattended(rig: &Rig, deadline: i64) -> Vec<String> {
    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    argv.extend(expectation(rig, deadline, ("", "")));
    argv
}

#[test]
fn an_unattended_confirmation_stops_the_session_it_proved_and_keeps_the_state() {
    let rig = Rig::new("unattendedok");
    let argv = unattended(&rig, now() + 60);
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    let (code, out, err) = rig.run(&borrowed);
    assert_eq!(code, Some(0), "stdout={out} stderr={err}");
    assert!(!rig.session_is_live(), "the confirmed session is gone");
    assert!(exists(&rig.dir.join("meta")), "a stop preserves its state");
    let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
    assert!(
        events.contains("no tmux client"),
        "the record says nobody was attached to answer: {events}"
    );
}

/// No client does not mean no proof: a stale, substituted or elsewhere-recorded
/// target is refused unattended exactly as it is with a client, and untouched.
#[test]
fn an_unattended_confirmation_proves_every_other_identity_under_the_lock() {
    for (tag, flag, value, reason) in [
        ("expired", "--expect-deadline", "1", "expired"),
        (
            "otherid",
            "--expect-session-id",
            "$999",
            "different tmux session",
        ),
        (
            "otheruuid",
            "--expect-uuid",
            "44444444-4444-4444-4444-444444444444",
            "state directory",
        ),
        (
            "otherpid",
            "--expect-server-pid",
            "1",
            "server was replaced",
        ),
        (
            "otherstart",
            "--expect-server-start",
            "1",
            "server was replaced",
        ),
        (
            "otherrecord",
            "--expect-server",
            "/nonexistent/other.sock",
            "different tmux server",
        ),
    ] {
        let rig = Rig::new(&format!("unattended{tag}"));
        let mut argv = unattended(&rig, now() + 60);
        let at = argv
            .iter()
            .position(|word| word == flag)
            .expect("the flag is in the expectation");
        argv[at + 1] = value.to_owned();
        let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
        let (code, out, err) = rig.run(&borrowed);
        assert_ne!(code, Some(0), "{tag}: stdout={out} stderr={err}");
        assert!(err.contains(reason), "{tag}: {err}");
        assert!(rig.session_is_live(), "{tag}: stopped anyway");
    }
}

/// Unattended is both fields empty or neither: half a client is no weaker
/// proof, it is a usage error that stops nothing.
#[test]
fn half_a_client_is_a_usage_error_not_an_unattended_confirmation() {
    for (tag, client, pid) in [("pidonly", "", "999999"), ("nameonly", "/dev/ttys999", "")] {
        let rig = Rig::new(&format!("unattended{tag}"));
        let mut argv = vec![
            "_stop".to_owned(),
            "--supervise".to_owned(),
            rig.name.clone(),
        ];
        argv.extend(expectation(&rig, now() + 60, (client, pid)));
        let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
        let (code, out, err) = rig.run(&borrowed);
        assert_eq!(code, Some(2), "{tag}: stdout={out} stderr={err}");
        assert!(err.contains("travel together"), "{tag}: {err}");
        assert!(rig.session_is_live(), "{tag}: stopped anyway");
    }
}

/// Applying one confirmation twice must not stop a session a second time: the
/// second run finds the target already gone and says so.
#[test]
fn applying_one_confirmation_twice_has_no_second_effect() {
    let rig = Rig::new("expecttwice");
    let client = attach_client(&rig, "vtwice");
    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    assert_eq!(rig.run(&borrowed).0, Some(0));
    assert!(!rig.session_is_live());
    let (code, _, err) = rig.run(&borrowed);
    assert_ne!(code, Some(0), "a repeat is not a second stop");
    assert!(exists(&rig.dir.join("meta")), "and it destroys nothing");
    assert!(!err.contains("panicked"), "{err}");
}

/// A partial identity is a caller that lost a field, and proving only part of
/// the captured identity before a kill is not the contract.
#[test]
fn an_incomplete_expectation_is_a_usage_error_not_a_weaker_proof() {
    let rig = Rig::new("expectpartial");
    let (code, out, err) = rig.run(&[
        "_stop",
        "--supervise",
        &rig.name,
        "--expect-session-id",
        "$1",
    ]);
    assert_eq!(code, Some(2), "stdout={out} stderr={err}");
    assert!(rig.session_is_live(), "nothing was stopped");
    assert!(err.contains("incomplete"), "{err}");
}

/// `--expect-*` describes one supervised stop; the public forms never take it.
#[test]
fn the_public_stop_forms_refuse_an_expectation() {
    let rig = Rig::new("expectpublic");
    let client = attach_client(&rig, "vpublic");
    let mut argv = vec!["_stop".to_owned(), rig.name.clone()];
    argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    let (code, out, err) = rig.run(&borrowed);
    assert_eq!(code, Some(2), "stdout={out} stderr={err}");
    assert!(rig.session_is_live(), "nothing was stopped");
}

/// The apply step answers a question the human was asked. An answer given
/// after the window closed is about a world that may have moved, so it is
/// refused before any effect — and the refusal is SHOWN to the human who gave
/// it, not left in a `run-shell` job's stderr where nobody will ever read it.
#[test]
fn an_expired_menu_answer_is_refused_visibly_and_before_any_effect() {
    let rig = Rig::new("menuexpired");
    let client = attach_client(&rig, "vexpired");
    let (_, id) = rig.tmux(&["display-message", "-p", "-t", &rig.name, "#{session_id}"]);
    let (_, identity) = rig.tmux(&["display-message", "-p", "#{pid} | #{start_time}"]);
    let (pid, start) = identity
        .trim()
        .split_once(" | ")
        .expect("the identity pair");
    let before_events = std::fs::read(rig.dir.join("events.jsonl")).unwrap_or_default();
    let (code, out, err) = rig.run_inside(&[
        "_session-menu",
        "apply",
        "--action",
        "stop",
        "--client",
        &client.0,
        "--client-pid",
        &client.1,
        "--session",
        &rig.name,
        "--session-id",
        id.trim(),
        "--pane",
        &rig.pane,
        "--server-pid",
        pid,
        "--server-start",
        start,
        "--uuid",
        UUID,
        "--deadline",
        &(now() - 1).to_string(),
    ]);
    assert_ne!(code, Some(0), "stdout={out} stderr={err}");
    assert!(err.contains("expired"), "{err}");
    assert!(rig.session_is_live(), "nothing was stopped");
    assert_eq!(
        std::fs::read(rig.dir.join("events.jsonl")).unwrap_or_default(),
        before_events,
        "an expired answer writes nothing to the target"
    );
    // The human who answered must SEE that their answer was too late.
    rig.shown("vexpired", "expired");
}

/// Every field of the chain is an allowlist, and a refused field never becomes
/// a lookup.
#[test]
fn a_menu_step_refuses_a_field_that_is_not_its_grammar() {
    let rig = Rig::new("menugrammar");
    let (code, _, err) = rig.run(&[
        "_session-menu",
        "confirm",
        "--action",
        "stop",
        "--client",
        "/dev/tty; rm -rf /",
        "--client-pid",
        "1",
        "--session",
        &rig.name,
        "--session-id",
        "$1",
        "--pane",
        "%1",
        "--server-pid",
        "1",
        "--server-start",
        "1",
    ]);
    assert_ne!(code, Some(0));
    assert!(err.contains("tmux client name"), "{err}");
    assert!(rig.session_is_live());
}

/// `all` is a legal session name. A confirmation names ONE session, so a
/// session that happens to be called `all` must not turn a confirmed stop into
/// a fleet stop, and must not drop the identity that authorised it.
#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one staged witness: a real session called 'all', a bystander the fleet form would take, and a real client to answer"
)]
fn a_confirmed_stop_of_a_session_named_all_never_becomes_a_fleet_stop() {
    let rig = Rig::new("allname");
    // A second ae session in the same state root: the fleet form would take it.
    let bystander = rig.home.join("sessions").join("bystander");
    std::fs::create_dir_all(&bystander).expect("the bystander's dir");
    assert!(
        rig.tmux(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            "bystander",
            "sh"
        ])
        .0
    );
    std::fs::write(
        bystander.join("meta"),
        std::fs::read(rig.dir.join("meta"))
            .expect("the rig meta")
            .iter()
            .map(|byte| *byte as char)
            .collect::<String>()
            .replace(&format!("session={}", rig.name), "session=bystander"),
    )
    .expect("the bystander meta");
    // Rename the rig's own session to the reserved-looking name.
    assert!(rig.tmux(&["rename-session", "-t", &rig.name, "all"]).0);
    let renamed = rig.home.join("sessions").join("all");
    std::fs::rename(&rig.dir, &renamed).expect("the session dir follows the name");
    std::fs::write(
        renamed.join("meta"),
        std::fs::read_to_string(renamed.join("meta"))
            .expect("the meta")
            .replace(&format!("session={}", rig.name), "session=all"),
    )
    .expect("the renamed meta");

    let client = attach_client_to(&rig, "all", "vall");

    let (_, id) = rig.tmux(&["display-message", "-p", "-t", "all", "#{session_id}"]);
    let (_, identity) = rig.tmux(&["display-message", "-p", "#{pid} | #{start_time}"]);
    let (pid, start) = identity
        .trim()
        .split_once(" | ")
        .expect("the identity pair");
    let deadline = (now() + 60).to_string();
    let (code, out, err) = rig.run(&[
        "_stop",
        "--supervise",
        "all",
        "--expect-session-id",
        id.trim(),
        "--expect-uuid",
        UUID,
        "--expect-server-pid",
        pid,
        "--expect-server-start",
        start,
        "--expect-deadline",
        &deadline,
        "--expect-client",
        &client.0,
        "--expect-client-pid",
        &client.1,
        "--expect-server-kind",
        "socket",
        "--expect-server",
        &rig.sock.display().to_string(),
        "--expect-meta-agent",
        "false",
    ]);
    assert_eq!(code, Some(0), "stdout={out} stderr={err}");
    let (_, listed) = rig.tmux(&["list-sessions", "-F", "#{session_name}"]);
    assert!(
        !listed.lines().any(|line| line == "all"),
        "the ONE confirmed session is stopped: {listed}"
    );
    assert!(
        listed.lines().any(|line| line == "bystander"),
        "a session called 'all' must never widen the scope to the fleet: {listed}"
    );
    assert!(
        exists(&bystander.join("meta")),
        "and the bystander's state is untouched"
    );
}

/// A target whose identity does not hold is not ae's to write to. It must come
/// out of a refused stop byte for byte as it went in — no audit line, and no
/// migration of its metadata either.
#[test]
fn a_refused_confirmation_leaves_the_target_byte_identical() {
    let rig = Rig::new("refusedbytes");
    let client = attach_client(&rig, "vrefused");
    // A DELIBERATELY UNMIGRATED meta: if the refusal came after the migration
    // chain, this legacy shape would have been rewritten on the way.
    let legacy = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
    assert!(legacy.contains("schema=2"), "the fixture is pre-chain");
    std::fs::write(rig.dir.join("events.jsonl"), "sentinel\n").expect("a sentinel log");
    let before_meta = std::fs::read(rig.dir.join("meta")).expect("the meta bytes");
    let before_events = std::fs::read(rig.dir.join("events.jsonl")).expect("the log bytes");

    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
    let at = argv
        .iter()
        .position(|word| word == "--expect-uuid")
        .expect("the uuid flag");
    argv[at + 1] = "44444444-4444-4444-4444-444444444444".to_owned();
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    let (code, _, err) = rig.run(&borrowed);
    assert_ne!(code, Some(0), "{err}");
    assert!(rig.session_is_live(), "nothing was stopped");
    assert_eq!(
        std::fs::read(rig.dir.join("meta")).expect("the meta bytes"),
        before_meta,
        "a refused target must not be migrated"
    );
    assert_eq!(
        std::fs::read(rig.dir.join("events.jsonl")).expect("the log bytes"),
        before_events,
        "a refused target must not be audited"
    );
}

/// The human who confirmed is the one owed the answer. When that attachment is
/// gone — or replaced by another on the same tty — the answer is not applied.
#[test]
fn a_confirmed_stop_refuses_once_the_client_that_confirmed_it_is_gone() {
    let rig = Rig::new("clickergone");
    let client = attach_client(&rig, "vgone");
    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
    // The attachment answers to the same name, with a different process.
    let at = argv
        .iter()
        .position(|word| word == "--expect-client-pid")
        .expect("the client pid flag");
    argv[at + 1] = "999999".to_owned();
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    let (code, _, err) = rig.run(&borrowed);
    assert_ne!(code, Some(0), "{err}");
    assert!(err.contains("client that confirmed"), "{err}");
    assert!(rig.session_is_live(), "nothing was stopped");

    // And with the client truly gone.
    assert!(rig.tmux(&["kill-session", "-t", "vgone"]).0);
    std::thread::sleep(Duration::from_millis(300));
    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    let (code, _, err) = rig.run(&borrowed);
    assert_ne!(code, Some(0), "{err}");
    assert!(rig.session_is_live(), "nothing was stopped");
}

/// ae's lifecycle lock does not lock tmux. A session renamed away and replaced
/// by a namesake must not inherit the authority the human gave the original,
/// and the original must not be killed under its new name either.
///
/// This stages the substitution BEFORE the locked check, so what it proves is
/// that a stale capture refuses. The narrower window it cannot reach — a
/// substitution between the proof and the kill — is closed by construction
/// rather than by this test: the confirmed branch of `stop_one` kills the id
/// `ExpectCheck::Proven` returned and never looks the name up a second time.
#[test]
fn a_namesake_created_after_the_confirmation_inherits_no_authority() {
    let rig = Rig::new("namesake");
    let client = attach_client(&rig, "vnamesake");
    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
    let (_, confirmed_id) = rig.tmux(&["display-message", "-p", "-t", &rig.name, "#{session_id}"]);
    let confirmed_id = confirmed_id.trim().to_owned();

    // Deterministic, not a race: move the confirmed session aside and put a
    // different session under the name the confirmation carries.
    let moved = format!("{}-moved", rig.name);
    assert!(rig.tmux(&["rename-session", "-t", &rig.name, &moved]).0);
    assert!(
        rig.tmux(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            &rig.name,
            "sh"
        ])
        .0
    );
    let (_, namesake_id) = rig.tmux(&["display-message", "-p", "-t", &rig.name, "#{session_id}"]);
    assert_ne!(namesake_id.trim(), confirmed_id, "a genuinely new session");

    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    let (code, _, err) = rig.run(&borrowed);
    assert_ne!(code, Some(0), "{err}");
    assert!(err.contains("different tmux session"), "{err}");
    let (_, listed) = rig.tmux(&["list-sessions", "-F", "#{session_name}|#{session_id}"]);
    assert!(
        listed
            .lines()
            .any(|line| line == format!("{moved}|{confirmed_id}")),
        "the confirmed session must survive under its new name: {listed}"
    );
    assert!(
        listed
            .lines()
            .any(|line| line.starts_with(&format!("{}|", rig.name))),
        "and the namesake must survive too: {listed}"
    );
}

/// The lifecycle lock IS the proof. A confirmed stop that could not take it
/// has learnt nothing about the directory in front of it, so it must not write
/// its own failure there either — that directory may be a replacement.
#[test]
fn a_confirmed_stop_that_cannot_take_the_lock_writes_nothing_to_the_target() {
    let rig = Rig::new("expectlocked");
    let client = attach_client(&rig, "vlocked");
    std::fs::write(rig.dir.join("events.jsonl"), "sentinel\n").expect("a sentinel log");
    let before_meta = std::fs::read(rig.dir.join("meta")).expect("the meta bytes");
    let before_events = std::fs::read(rig.dir.join("events.jsonl")).expect("the log bytes");

    // Hold the lock the way any other lifecycle operation would.
    let held = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(
            rig.home
                .join("sessions")
                .join(format!(".lifecycle.{}.lock", rig.name)),
        )
        .expect("the lock file opens");
    held.try_lock().expect("this test takes the lock first");

    let mut argv = vec![
        "_stop".to_owned(),
        "--supervise".to_owned(),
        rig.name.clone(),
    ];
    argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));
    let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
    let (code, _, err) = rig.run(&borrowed);
    assert_ne!(code, Some(0), "{err}");
    assert!(rig.session_is_live(), "nothing was stopped");
    assert_eq!(
        std::fs::read(rig.dir.join("meta")).expect("the meta bytes"),
        before_meta,
        "a stop that never held the lock must not migrate the target"
    );
    assert_eq!(
        std::fs::read(rig.dir.join("events.jsonl")).expect("the log bytes"),
        before_events,
        "a stop that never held the lock must not append a result to the target"
    );
    drop(held);

    // The positive control: with the lock free, the SAME argv records both its
    // request and its result in the target it proved.
    let (code, out, err) = rig.run(&borrowed);
    assert_eq!(code, Some(0), "stdout={out} stderr={err}");
    let events = std::fs::read_to_string(rig.dir.join("events.jsonl")).unwrap_or_default();
    assert!(events.contains("stop confirmed by client"), "{events}");
    assert!(events.contains("\"action\":\"stop-result\""), "{events}");
}

/// The human waiting for an answer is on the server they clicked, and that is
/// where the answer goes — whatever has happened to the target's own metadata
/// since, including its disappearance.
#[test]
fn a_confirmed_refusal_reaches_the_clicker_without_the_targets_metadata() {
    for (tag, damage) in [("gonedir", true), ("nodeselector", false)] {
        let rig = Rig::new(&format!("route{tag}"));
        let client = attach_client(&rig, &format!("v{tag}"));
        // A bystander client on the same server, which must never be told.
        let bystander = format!("b{tag}");
        assert!(
            rig.tmux(&[
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-s",
                &bystander,
                "-x",
                "200",
                "-y",
                "50",
                &format!(
                    "env -u TMUX tmux -S {} attach -t {}",
                    rig.sock.display(),
                    rig.name
                ),
            ])
            .0
        );
        // Only an attached bystander can be told.
        observe(
            |args| rig.tmux(args),
            &["list-clients", "-F", "#{client_session}"],
            Instant::now() + WITNESS_WAIT,
            |clients| clients.lines().filter(|on| *on == rig.name).count() == 2,
        );
        let mut argv = vec![
            "_stop".to_owned(),
            "--supervise".to_owned(),
            rig.name.clone(),
        ];
        argv.extend(expectation(&rig, now() + 60, (&client.0, &client.1)));

        if damage {
            // The state directory is GONE: `recorded_server` can answer nothing
            // at all, and the old route home died with it.
            std::fs::remove_dir_all(&rig.dir).expect("remove the session dir");
        } else {
            // The metadata survives but has lost its server selector.
            let meta = std::fs::read_to_string(rig.dir.join("meta")).expect("the meta");
            let mut stripped = String::new();
            for line in meta.lines().filter(|line| !line.starts_with("tmux_server")) {
                stripped.push_str(line);
                stripped.push('\n');
            }
            std::fs::write(rig.dir.join("meta"), stripped).expect("the stripped meta");
        }

        let borrowed: Vec<&str> = argv.iter().map(String::as_str).collect();
        let (code, _, err) = rig.run(&borrowed);
        assert_ne!(code, Some(0), "{tag}: {err}");
        assert!(rig.session_is_live(), "{tag}: nothing was stopped");

        // The refusal reaches the human who asked, and no other client: the
        // server's log names the client of every message.
        rig.shown(&format!("v{tag}"), "Not stopped");
        let log = observe(
            |args| rig.tmux(args),
            &["show-messages"],
            Instant::now() + WITNESS_WAIT,
            |log| log.contains(" message: Not stopped"),
        );
        let clicker = format!(" {} message: ", client.0);
        let told: Vec<&str> = log
            .lines()
            .filter(|line| line.contains(" message: Not stopped"))
            .collect();
        assert!(
            told.iter().all(|line| line.contains(&clicker)),
            "{tag}: another client was told about someone else's answer: {told:?}"
        );
        let other = rig.tmux(&["capture-pane", "-p", "-t", &bystander]).1;
        assert!(!other.contains("Not stopped"), "{tag}: {other}");
        if !damage {
            assert!(
                !std::fs::read_to_string(rig.dir.join("events.jsonl"))
                    .unwrap_or_default()
                    .contains("stop-result"),
                "{tag}: an unproven target was written to"
            );
        }
    }
}

#[path = "lifecycle_quarantine2_spec.rs"]
mod quarantine2_spec;
