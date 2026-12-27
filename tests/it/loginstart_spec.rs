//! Acceptance of `ae login-start on|off|status` and its internal runner
//! `_login-start`, written before the implementation from the rulings L1 to L8
//! with L3a and L7a.
//!
//! Every test plants an INSTALLED core in a private HOME and calls it through
//! the command link, as a login would. No test touches the real `~/Library`,
//! starts a launchd job or reaches the human's tmux server: the installed shape
//! launches on the server `ae` beneath a private `TMUX_TMPDIR`.
//!
//! The public command is macOS only, so its file tests are too. The runner is
//! portable, so its tests run on every gate host.

#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "acceptance fixtures own their private HOME, config and tmux server, and a scenario stays in one piece"
)]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

use super::cli::{OwnedScratch, Runner, ae, bounded, helper, keep_pane_path};
use super::phase2::capture_tmux;
use super::support::{PANE_WAIT, seat_recorded};
use ae::time::Timestamp;

const ORCH: &str = "orchestrator";
const RESULT: &str = "login-start.last";
const LIMIT: Duration = Duration::from_mins(2);
const CONFIG: &str = "[profiles]\nidle = /bin/sleep 600\n\
    [roster]\nlead = idle\norchestrator = idle\n\
    [workspace]\nmain = lead\nlayout = vertical\nchat = off\nwatchdog = false\n\
    quota = off\nauto_upgrade = off\n";

/// An installed ae in a private HOME, with its own tmux socket directory.
struct Install {
    scratch: OwnedScratch,
    home: PathBuf,
    project: PathBuf,
    socket: PathBuf,
}

impl Install {
    fn new(tag: &str) -> Self {
        Self::in_home(tag, "home")
    }

    fn in_home(tag: &str, name: &str) -> Self {
        let mut scratch = OwnedScratch::root("login", tag);
        // One spelling everywhere: macOS reaches /tmp through a link.
        let root = fs::canonicalize(scratch.path()).expect("private root");
        let home = root.join(name);
        let project = home.join("secret-project");
        let version = home.join(".ae/versions").join(ae::VERSION);
        let bin = home.join(".local/bin");
        for dir in [&project, &version, &bin] {
            fs::create_dir_all(dir).expect("private directories");
        }
        let core = version.join("ae-core");
        fs::copy(env!("CARGO_BIN_EXE_ae"), &core).expect("the installed core");
        let installer = version.join("install");
        fs::write(&installer, "#!/bin/sh\nexit 1\n").expect("the installer member");
        fs::set_permissions(&installer, fs::Permissions::from_mode(0o755)).expect("its mode");
        fs::write(
            version.join("SHA256SUMS"),
            format!("{0}  ae-core\n{0}  install\n", "0".repeat(64)),
        )
        .expect("the manifest");
        symlink(&core, bin.join("ae")).expect("the command link");
        keep_pane_path(&home);
        fs::write(home.join(".ae/config"), CONFIG).expect("the config");
        let uid = fs::metadata(&root).expect("the root's owner").uid();
        let socket = scratch.join(format!("tmux-{uid}")).join("ae");
        scratch.add_tmux_server(socket.clone());
        Self {
            scratch,
            home,
            project,
            socket,
        }
    }

    fn link(&self) -> PathBuf {
        self.home.join(".local/bin/ae")
    }

    fn state(&self) -> PathBuf {
        self.home.join(".ae")
    }

    /// `program` as this user would run it, outside tmux and without a terminal.
    fn command(&self, program: &Path, args: &[&str]) -> Runner {
        let mut command = helper(program);
        self.pin(&mut command);
        command.args(args);
        command
    }

    fn pin(&self, command: &mut Runner) {
        command
            .env_remove("AE_HOME")
            .env_remove("AE_TMUX_SERVER")
            .env_remove("AE_TMUX_SERVER_KIND")
            .env_remove("AE_NO_AUTOSTART")
            .env("HOME", &self.home)
            .env("TMUX_TMPDIR", self.scratch.path())
            .current_dir(&self.home);
    }

    fn login(&self) -> Output {
        finish(&mut self.command(&self.link(), &["_login-start"]))
    }

    /// The last result, proven to be the one line of ruling L7a:
    /// `(started, failed)`.
    fn result(&self) -> (usize, usize) {
        let text = fs::read_to_string(self.state().join(RESULT)).expect("the last result");
        let line = text.strip_suffix('\n').expect("one whole line");
        assert!(!line.contains('\n'), "exactly one line: {text:?}");
        let words = line.split(' ').collect::<Vec<_>>();
        let [time, started, failed] = words.as_slice() else {
            panic!("time, started and failed, nothing else: {line:?}");
        };
        let stamp = time.strip_prefix("time=").expect("the time first");
        let at = Timestamp::parse(stamp).expect("a UTC stamp").epoch();
        let age = Timestamp::now().epoch() - at;
        assert!((0..300).contains(&age), "the time of this run: {line:?}");
        let number = |word: &str, key: &str| {
            word.strip_prefix(key)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or_else(|| panic!("{key}<number>: {line:?}"))
        };
        (number(started, "started="), number(failed, "failed="))
    }

    fn launch(&self, name: &str) {
        let mut command = self.command(&self.link(), &[name, "--local", "--no-attach"]);
        command
            .env("AE_NO_AUTOSTART", "1")
            .current_dir(&self.project);
        succeeds(&finish(&mut command));
        let dir = self.session(name);
        seat_recorded(
            |file| fs::read_to_string(dir.join(file)),
            Instant::now() + PANE_WAIT,
        );
    }

    fn launch_orchestrator(&self) {
        let mut command = self.command(&self.link(), &[ORCH, "--no-attach"]);
        command.env("AE_NO_AUTOSTART", "1");
        succeeds(&finish(&mut command));
        assert!(self.runs(ORCH), "the orchestrator runs");
    }

    fn session(&self, name: &str) -> PathBuf {
        self.state().join("sessions").join(name)
    }

    fn stop(&self, name: &str) {
        succeeds(&finish(&mut self.command(&self.link(), &["stop", name])));
        assert!(!self.runs(name), "{name} is stopped");
    }

    fn tmux(&self, words: &[&str]) -> (bool, String, String) {
        let mut args = vec!["-S".to_owned(), self.socket.display().to_string()];
        args.extend(words.iter().map(|word| (*word).to_owned()));
        let output = capture_tmux(&args, self.scratch.path());
        (output.succeeded, output.stdout, output.stderr)
    }

    fn runs(&self, name: &str) -> bool {
        self.tmux(&["has-session", "-t", &format!("={name}")]).0
    }

    /// The tmux id, ae's session id and the attached clients of a live session.
    fn identity(&self, name: &str) -> (String, String, String) {
        let (ok, rows, err) = self.tmux(&[
            "list-sessions",
            "-F",
            "#{session_name}|#{session_id}#{session_created}|#{@ae_session_uuid}|#{session_attached}",
        ]);
        assert!(ok, "the private server answers: {err}");
        let row = rows
            .lines()
            .find_map(|row| row.strip_prefix(&format!("{name}|")))
            .unwrap_or_else(|| panic!("{name} runs: {rows}"));
        let cells = row.split('|').collect::<Vec<_>>();
        let [id, uuid, attached] = cells.as_slice() else {
            panic!("three cells: {row}");
        };
        assert!(!uuid.is_empty(), "{name} is stamped: {row}");
        ((*id).to_owned(), (*uuid).to_owned(), (*attached).to_owned())
    }

    /// What a restart leaves: sessions that were alive a minute ago, and a
    /// server that is gone. The stale socket proves the absence.
    fn crash(&self, alive: &[&str]) {
        let now = Timestamp::now().epoch();
        for name in alive {
            let dir = self.session(name);
            fs::write(dir.join(".launch-attempt"), format!("{}\n", now - 600))
                .expect("a launch ten minutes ago");
            let beat = fs::File::create(dir.join(".watchdog-beat")).expect("the last beat");
            let at = u64::try_from(now - 60).expect("a positive epoch");
            beat.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at))
                .expect("a beat one minute ago");
        }
        let (ok, pid, _) = self.tmux(&["display-message", "-p", "#{pid}"]);
        let pid = pid.trim().parse::<u32>().expect("the private server's pid");
        assert!(ok && pid > 1, "a proven private server");
        let _ = self.tmux(&["run-shell", &format!("kill -KILL {pid}")]);
        super::relay_chat_spec::wait_for("the private server is gone", || {
            let (ok, _, err) = self.tmux(&["list-sessions"]);
            !ok && err.starts_with("no server running on ")
        });
    }
}

fn finish(command: &mut Runner) -> Output {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ae starts");
    bounded(child, LIMIT).expect("ae returns by itself")
}

fn words(output: &Output) -> String {
    format!(
        "{:?}\nstdout={}\nstderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn succeeds(output: &Output) {
    assert_eq!(output.status.code(), Some(0), "{}", words(output));
}

fn refuses(output: &Output) {
    assert!(
        output.status.code().is_some_and(|code| code != 0),
        "a refusal: {}",
        words(output)
    );
}

/// Every path below `root`, links not followed.
fn paths(root: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut open = vec![root.to_path_buf()];
    while let Some(dir) = open.pop() {
        for entry in fs::read_dir(&dir).expect("a private directory") {
            let path = entry.expect("a private entry").path();
            if fs::symlink_metadata(&path).expect("its kind").is_dir() {
                open.push(path.clone());
            }
            found.insert(path);
        }
    }
    found
}

// ---- the runner -----------------------------------------------------------

#[test]
fn a_login_starts_the_crashed_session_and_the_orchestrator_and_a_second_one_changes_nothing() {
    let rig = Install::new("both");
    rig.launch("saved");
    rig.launch_orchestrator();
    let (saved, orch) = (rig.identity("saved"), rig.identity(ORCH));
    rig.crash(&["saved", ORCH]);

    succeeds(&rig.login());
    assert_eq!(rig.result(), (2, 0));
    let (saved_now, orch_now) = (rig.identity("saved"), rig.identity(ORCH));
    assert_eq!(saved_now.1, saved.1, "the same session came back");
    assert_eq!(orch_now.1, orch.1, "the same orchestrator came back");
    assert_eq!((saved_now.2.as_str(), orch_now.2.as_str()), ("0", "0"));

    succeeds(&rig.login());
    assert_eq!(rig.result(), (0, 0), "a running session is not started");
    assert_eq!(rig.identity("saved"), saved_now);
    assert_eq!(rig.identity(ORCH), orch_now);
}

#[test]
fn a_login_starts_the_configured_orchestrator_when_no_session_is_saved() {
    let rig = Install::new("cold");
    succeeds(&rig.login());
    assert_eq!(rig.identity(ORCH).2, "0", "detached");
    assert_eq!(rig.result(), (1, 0));
}

#[test]
fn a_login_with_nothing_to_start_succeeds_and_starts_no_server() {
    let rig = Install::new("empty");
    let config = CONFIG.replace("orchestrator = idle\n", "");
    fs::write(rig.state().join("config"), config).expect("no orchestrator");
    succeeds(&rig.login());
    assert_eq!(rig.result(), (0, 0));
    assert!(!rig.tmux(&["list-sessions"]).0, "no server was started");
}

#[test]
fn sessions_that_somebody_stopped_stay_stopped_and_the_orchestrator_too() {
    let rig = Install::new("stopped");
    rig.launch("saved");
    rig.launch("ended");
    rig.launch_orchestrator();
    rig.stop("ended");
    rig.stop(ORCH);
    // Launched before the stop, with a fresh beat: only the stop record can
    // hold these two back.
    let at = SystemTime::now() - Duration::from_mins(1);
    rig.crash(&["saved"]);
    for name in ["ended", ORCH] {
        let stamp = rig.session(name).join(".launch-attempt");
        let old = Timestamp::now().epoch() - 600;
        fs::write(stamp, format!("{old}\n")).expect("launched before the stop");
        let beat = fs::File::create(rig.session(name).join(".watchdog-beat")).expect("a beat");
        beat.set_modified(at).expect("a fresh beat");
    }

    succeeds(&rig.login());
    assert!(rig.runs("saved"));
    assert!(!rig.runs("ended"), "an ordinary stop holds");
    assert!(!rig.runs(ORCH), "a stop of the orchestrator holds at login");
    assert_eq!(rig.result(), (1, 0), "a stop is no failure");

    // Only the login asks the stop record: a person still starts it by hand.
    rig.launch_orchestrator();
    assert!(rig.runs(ORCH));
}

#[test]
fn a_login_obeys_the_switches_that_bare_ae_obeys() {
    for (tag, setting, suppress, saved, orch) in [
        ("sw-restore", "restore = off\n", "0", false, true),
        (
            "sw-orch",
            "orchestrator_autostart = off\n",
            "0",
            true,
            false,
        ),
        ("sw-env", "", "1", true, false),
    ] {
        let rig = Install::new(tag);
        rig.launch("saved");
        rig.launch_orchestrator();
        rig.crash(&["saved", ORCH]);
        fs::write(rig.state().join("config"), format!("{CONFIG}{setting}")).expect("a switch");
        let mut command = rig.command(&rig.link(), &["_login-start"]);
        command.env("AE_NO_AUTOSTART", suppress);
        succeeds(&finish(&mut command));
        assert_eq!(rig.runs("saved"), saved, "{tag}: the session");
        assert_eq!(rig.runs(ORCH), orch, "{tag}: the orchestrator");
        assert_eq!(rig.result(), (1, 0), "{tag}");
    }
}

#[test]
fn foldergone_login_counts_the_refusal_and_starts_the_next_session() {
    let mut rig = Install::new("gone");
    rig.launch("absent");
    let folder = rig.project.clone();
    rig.project = rig.home.join("available");
    fs::create_dir(&rig.project).expect("another project");
    rig.launch("saved");
    rig.crash(&["absent", "saved"]);
    fs::rename(&folder, rig.home.join("moved")).expect("the first project moved");
    let meta = rig.session("absent").join("meta");
    let before = fs::read(&meta).expect("the saved record");

    let _ = rig.login();
    assert_eq!(rig.result(), (2, 1));
    assert!(rig.runs("saved") && rig.runs(ORCH) && !rig.runs("absent"));
    assert_eq!(fs::read(meta).expect("the retained record"), before);
}

#[test]
fn a_session_that_cannot_start_is_counted_and_does_not_hold_the_others() {
    let rig = Install::new("broken");
    rig.launch("saved");
    rig.launch("broken");
    rig.crash(&["saved", "broken"]);
    let meta = rig.session("broken").join("meta");
    let text = fs::read_to_string(&meta).expect("the saved record");
    let damaged = text.replace("profile.main=idle\n", "profile.main=unavailable\n");
    assert_ne!(damaged, text, "the fixture names a missing profile");
    fs::write(&meta, damaged).expect("a session that cannot start");

    let _ = rig.login();
    assert!(rig.runs("saved") && rig.runs(ORCH) && !rig.runs("broken"));
    // `result` allows two numbers and a time: no name and no path fits in.
    assert_eq!(rig.result(), (2, 1));
}

/// L7b: a session that ae cannot judge stays down, and the result says so.
#[test]
fn a_session_that_ae_cannot_judge_stays_down_and_counts_as_failed() {
    let rig = Install::new("damaged");
    rig.launch("saved");
    rig.launch("unread");
    rig.crash(&["saved", "unread"]);
    // The line that ae cannot read may have been the stop.
    let ledger = rig.session("unread").join("events.jsonl");
    let mut text = fs::read_to_string(&ledger).expect("the stop record");
    text.push_str("not an event\n");
    fs::write(&ledger, text).expect("a damaged stop record");
    let _ = rig.login();
    assert!(rig.runs("saved") && rig.runs(ORCH) && !rig.runs("unread"));
    assert_eq!(rig.result(), (2, 1), "a damaged stop record");

    let rig = Install::new("unproven");
    rig.launch("saved");
    rig.crash(&["saved"]);
    // Without its socket, and with activity after the boot of this host,
    // nothing proves that the server is gone.
    fs::remove_file(&rig.socket).expect("the stale socket goes");
    let _ = rig.login();
    assert!(rig.runs(ORCH) && !rig.runs("saved"));
    assert_eq!(rig.result(), (1, 1), "an unproven server");
}

// ---- the command, on every system -------------------------------------------

#[test]
fn help_names_the_command_and_a_wrong_word_writes_nothing() {
    let rig = Install::new("words");
    let help = finish(&mut rig.command(&rig.link(), &["help"]));
    succeeds(&help);
    assert!(String::from_utf8_lossy(&help.stdout).contains("login-start"));
    let before = paths(&rig.home);
    for args in [
        &["login-start"][..],
        &["login-start", "maybe"],
        &["login-start", "on", "now"],
    ] {
        refuses(&finish(&mut rig.command(&rig.link(), args)));
        assert_eq!(paths(&rig.home), before, "{args:?} wrote something");
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn another_system_refuses_with_one_sentence_and_writes_nothing() {
    let rig = Install::new("other-os");
    let before = paths(&rig.home);
    for word in ["on", "off", "status"] {
        let output = finish(&mut rig.command(&rig.link(), &["login-start", word]));
        refuses(&output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(stderr.lines().count(), 1, "{}", words(&output));
        assert!(stderr.contains("macOS"), "{}", words(&output));
        assert_eq!(paths(&rig.home), before, "{word} wrote something");
    }
}

#[test]
fn a_checkout_and_a_displaced_core_cannot_turn_it_on() {
    let installed = Install::new("shapes");
    let other = installed.scratch.join("other");
    fs::create_dir_all(&other).expect("another HOME");

    let mut checkout = ae();
    installed.pin(&mut checkout);
    checkout.args(["login-start", "on"]);
    refuses(&finish(&mut checkout));

    let mut displaced = installed.command(&installed.link(), &["login-start", "on"]);
    displaced.env("HOME", &other);
    refuses(&finish(&mut displaced));

    assert!(!installed.home.join("Library").exists());
    assert_eq!(paths(&other), BTreeSet::new());
}

// ---- the file, on macOS ------------------------------------------------------

#[cfg(target_os = "macos")]
mod mac {
    use std::os::unix::process::CommandExt as _;

    use super::super::parity::{
        Invocation,
        capture::{ExitOutcome, raw},
    };
    use super::*;
    use ae::json::{self, Value};

    const PLIST: &str = "Library/LaunchAgents/io.ae.login-start.plist";
    const MARKER: &str = "<!-- Managed by ae login-start -->";
    const HONEST: &str = "It starts at your next login. After a restart with FileVault on, \
                          somebody must unlock the disk first.";
    const SYSTEM: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
    const FOREIGN: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n\
                           <dict><key>Label</key><string>io.ae.login-start</string></dict>\n\
                           </plist>\n";
    /// The marker counts in the second line only.
    const LATE: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n\
                        <!-- Managed by ae login-start -->\n<dict/>\n</plist>\n";

    impl Install {
        fn plist(&self) -> PathBuf {
            self.home.join(PLIST)
        }

        fn login_start(&self, word: &str) -> Output {
            finish(&mut self.command(&self.link(), &["login-start", word]))
        }

        fn status(&self) -> String {
            let output = self.login_start("status");
            String::from_utf8_lossy(&output.stdout).into_owned()
        }

        fn doctor(&self) -> String {
            let output = finish(&mut self.command(&self.link(), &["doctor"]));
            words(&output)
        }

        /// A directory with links to real programs or a fake tool, the way
        /// Homebrew lays out its bin directory.
        fn tools(&self, name: &str, tools: &[(&str, &Path)]) -> PathBuf {
            linked(self.home.join(name), tools)
        }

        fn plant(&self, text: &str) {
            let plist = self.plist();
            fs::create_dir_all(plist.parent().expect("its directory")).expect("LaunchAgents");
            fs::write(&plist, text).expect("a planted file");
        }

        /// The property list as Apple's own tool reads it.
        fn job(&self) -> Value {
            let (out, err) = (self.scratch.join("job.json"), self.scratch.join("job.err"));
            let convert = Invocation::new("/usr/bin/plutil")
                .arg("-convert")
                .arg("json")
                .arg("-o")
                .arg("-")
                .arg(self.plist());
            let status = raw::run(&convert, self.scratch.path(), &out, &err).expect("plutil");
            assert!(
                matches!(status.outcome(), ExitOutcome::Code(0)),
                "a valid property list: {}",
                fs::read_to_string(&err).unwrap_or_default()
            );
            json::parse(&fs::read_to_string(&out).expect("the job")).expect("its JSON")
        }

        /// The job, proven to stay inside this fixture: the private command
        /// link, the private HOME, and a PATH of exactly `own` and the system
        /// directories. Nothing may run a job that this has not passed.
        fn private_job(&self, own: &[&PathBuf]) -> Value {
            let job = self.job();
            let home = self.home.display().to_string();
            assert_eq!(
                strings(job.get("ProgramArguments")),
                [self.link().display().to_string(), "_login-start".to_owned()]
            );
            assert_eq!(job.get_str("WorkingDirectory"), Some(home.as_str()));
            let Some(Value::Obj(environment)) = job.get("EnvironmentVariables") else {
                panic!("an environment: {job:?}");
            };
            let names = environment
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>();
            assert_eq!(names.len(), 2, "HOME and PATH, nothing else: {names:?}");
            assert_eq!(value(&job, "HOME"), home);
            let literal = value(&job, "PATH");
            let dirs = literal.split(':').collect::<Vec<_>>();
            assert!(
                dirs.ends_with(&SYSTEM),
                "the system directories last: {literal}"
            );
            let found = dirs[..dirs.len() - SYSTEM.len()]
                .iter()
                .filter(|dir| !SYSTEM.contains(dir))
                .map(PathBuf::from)
                .collect::<BTreeSet<_>>();
            // A link's own directory, never its target, and no unrelated entry.
            let own = own
                .iter()
                .map(|dir| (*dir).clone())
                .collect::<BTreeSet<_>>();
            assert_eq!(found, own, "{literal}");
            job
        }
    }

    /// A value of the job's environment.
    fn value<'a>(job: &'a Value, name: &str) -> &'a str {
        job.get("EnvironmentVariables")
            .and_then(|environment| environment.get_str(name))
            .unwrap_or_else(|| panic!("{name} in {job:?}"))
    }

    /// Whether the process group still has a member. Any answer of the tool
    /// other than yes or no fails the test.
    fn has_members(rig: &Install, group: u32) -> bool {
        let (out, err) = (rig.scratch.join("find.out"), rig.scratch.join("find.err"));
        let find = Invocation::new("/usr/bin/pgrep")
            .arg("-g")
            .arg(group.to_string())
            .arg(".");
        let status = raw::run(&find, rig.scratch.path(), &out, &err).expect("pgrep runs");
        match status.outcome() {
            ExitOutcome::Code(0) => true,
            ExitOutcome::Code(1) => false,
            _ => panic!("pgrep: {}", fs::read_to_string(&err).unwrap_or_default()),
        }
    }

    /// Kill what is left of the group. An empty group is an error to `kill`,
    /// so [`has_members`] judges the effect, not this exit.
    fn kill_group(rig: &Install, group: u32) {
        assert!(group > 1, "a group of its own");
        let (out, err) = (rig.scratch.join("kill.out"), rig.scratch.join("kill.err"));
        let kill = Invocation::new("/bin/kill")
            .arg("-KILL")
            .arg("--")
            .arg(format!("-{group}"));
        assert!(
            raw::run(&kill, rig.scratch.path(), &out, &err).is_ok(),
            "kill runs"
        );
    }

    fn linked(dir: PathBuf, tools: &[(&str, &Path)]) -> PathBuf {
        fs::create_dir_all(&dir).expect("a tool directory");
        for (tool, target) in tools {
            symlink(target, dir.join(tool)).expect("a tool link");
        }
        dir
    }

    /// Where `program` is on this test's own PATH.
    fn found(program: &str) -> PathBuf {
        let path = std::env::var_os("PATH").expect("a PATH");
        std::env::split_paths(&path)
            .map(|dir| dir.join(program))
            .find(|file| file.is_file())
            .unwrap_or_else(|| panic!("{program} is installed"))
    }

    fn state_line(report: &str) -> &str {
        report
            .lines()
            .find(|line| line.contains("login-start"))
            .unwrap_or_else(|| panic!("a login-start line: {report}"))
    }

    /// The first word after the command's name, in whatever column layout.
    fn doctor_state(report: &str) -> &str {
        let (_, rest) = state_line(report)
            .split_once("login-start")
            .expect("the row's name");
        rest.split(|ch: char| !ch.is_ascii_alphabetic())
            .find(|word| !word.is_empty())
            .unwrap_or_default()
    }

    fn strings(value: Option<&Value>) -> Vec<String> {
        let Some(Value::Arr(items)) = value else {
            panic!("an array: {value:?}");
        };
        items
            .iter()
            .map(|item| match item {
                Value::Str(text) => text.clone(),
                other => panic!("a string: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn on_writes_one_private_file_that_names_the_command_link_and_a_literal_path() {
        // The HOME needs escaping in XML.
        let rig = Install::in_home("file", "ho&me");
        let deps = rig.tools("deps", &[("tmux", &found("tmux"))]);
        let gits = rig.tools("gits", &[("git", &found("git"))]);
        let agents = rig.tools("agents", &[("fakeagent", Path::new("/bin/sleep"))]);
        let root = rig.home.parent().expect("the private root");
        let direct = linked(root.join("direct"), &[("other", Path::new("/bin/sleep"))]);
        let trap = rig.tools("trap", &[]);
        let called = rig.home.join("launchctl-was-called");
        let script = format!("#!/bin/sh\n: > '{}'\n", called.display());
        fs::write(trap.join("launchctl"), script).expect("a launchctl trap");
        fs::set_permissions(trap.join("launchctl"), fs::Permissions::from_mode(0o755))
            .expect("its mode");
        let config = CONFIG.replace(
            "[profiles]\n",
            &format!(
                "[profiles]\nnamed = \"env API_KEY=profile-secret fakeagent 600\"\n\
                 direct = {}/other 600\n",
                direct.display()
            ),
        );
        fs::write(rig.state().join("config"), config).expect("profiles with tools");

        let before = paths(&rig.home);
        let mut command = rig.command(&rig.link(), &["login-start", "on"]);
        let path = [&trap, &deps, &gits, &agents]
            .map(|dir| dir.display().to_string())
            .join(":");
        command
            .env("PATH", format!("relative:{path}:/usr/bin:/bin"))
            .env("API_KEY", "ambient-secret")
            .env("SOME_TOKEN", "ambient-secret");
        succeeds(&finish(&mut command));

        let written = paths(&rig.home)
            .difference(&before)
            .filter(|path| !path.is_dir())
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(written, [rig.plist()], "exactly one file, and no launchctl");
        let mode = fs::metadata(rig.plist()).expect("the file").permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);

        let text = fs::read_to_string(rig.plist()).expect("the file");
        assert_eq!(text.lines().nth(1), Some(MARKER), "{text}");
        for absent in ["profile-secret", "ambient-secret", ae::VERSION, "versions"] {
            assert!(!text.contains(absent), "{absent} in {text}");
        }

        let job = rig.private_job(&[&deps, &gits, &agents, &direct]);
        assert_eq!(job.get_str("Label"), Some("io.ae.login-start"));
        assert_eq!(job.get("RunAtLoad"), Some(&Value::Bool(true)));
        assert_eq!(job.get_str("LimitLoadToSessionType"), Some("Aqua"));
        // The detached helpers of ae share the group of the job (L8b).
        assert_eq!(job.get("AbandonProcessGroup"), Some(&Value::Bool(true)));
        // No KeepAlive and no other key.
        let Value::Obj(fields) = &job else {
            panic!("a dictionary: {job:?}");
        };
        let keys = fields
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            keys,
            BTreeSet::from([
                "Label",
                "RunAtLoad",
                "LimitLoadToSessionType",
                "ProgramArguments",
                "WorkingDirectory",
                "EnvironmentVariables",
                "AbandonProcessGroup",
            ])
        );
    }

    #[test]
    fn a_second_on_follows_the_tools_and_off_removes_only_its_own_file() {
        let rig = Install::new("rewrite");
        let deps = rig.tools("deps", &[("tmux", &found("tmux")), ("git", &found("git"))]);
        let moved = rig.tools("moved", &[("tmux", &found("tmux")), ("git", &found("git"))]);
        let on = |dir: &Path| {
            let mut command = rig.command(&rig.link(), &["login-start", "on"]);
            command.env("PATH", format!("{}:/usr/bin:/bin", dir.display()));
            succeeds(&finish(&mut command));
            fs::read_to_string(rig.plist()).expect("the file")
        };
        let first = on(&deps);
        assert_eq!(on(&deps), first, "nothing moved, nothing changes");
        let second = on(&moved);
        assert!(first.contains(&deps.display().to_string()));
        assert!(second.contains(&moved.display().to_string()));
        assert!(!second.contains(&deps.display().to_string()), "{second}");

        let neighbour = rig
            .home
            .join("Library/LaunchAgents/com.example.other.plist");
        fs::write(&neighbour, FOREIGN).expect("a neighbour");
        succeeds(&rig.login_start("off"));
        assert!(fs::symlink_metadata(rig.plist()).is_err(), "removed");
        assert_eq!(fs::read_to_string(&neighbour).expect("kept"), FOREIGN);
        succeeds(&rig.login_start("off"));
    }

    #[test]
    fn a_file_with_the_marker_is_ours_whatever_else_it_holds() {
        let rig = Install::new("marker");
        let edited = format!("<?xml version=\"1.0\"?>\n{MARKER}\nedited by hand\n");
        rig.plant(&edited);
        succeeds(&rig.login_start("on"));
        assert_eq!(rig.job().get_str("Label"), Some("io.ae.login-start"));
        rig.plant(&edited);
        succeeds(&rig.login_start("off"));
        assert!(fs::symlink_metadata(rig.plist()).is_err());
    }

    #[test]
    fn a_foreign_file_a_link_and_a_directory_are_refused_named_and_left_alone() {
        for kind in ["file", "late", "link", "dangling", "directory"] {
            let rig = Install::new(&format!("foreign-{kind}"));
            let plist = rig.plist();
            let target = rig.home.join("elsewhere");
            let ours = format!("<?xml version=\"1.0\"?>\n{MARKER}\n");
            let text = if kind == "late" { LATE } else { FOREIGN };
            rig.plant(text);
            if !matches!(kind, "file" | "late") {
                fs::remove_file(&plist).expect("make room");
            }
            match kind {
                "link" => {
                    fs::write(&target, &ours).expect("a marked target");
                    symlink(&target, &plist).expect("a link");
                }
                "dangling" => symlink(&target, &plist).expect("a dangling link"),
                "directory" => fs::create_dir(&plist).expect("a directory"),
                _ => {}
            }
            let before = paths(&rig.home);
            for word in ["on", "off"] {
                let output = rig.login_start(word);
                refuses(&output);
                assert!(
                    String::from_utf8_lossy(&output.stderr).contains(PLIST),
                    "{kind}, {word}: {}",
                    words(&output)
                );
                assert_eq!(paths(&rig.home), before, "{kind}, {word}");
            }
            match kind {
                "file" | "late" => assert_eq!(fs::read_to_string(&plist).expect("kept"), text),
                "directory" => assert!(plist.is_dir()),
                _ => assert_eq!(fs::read_link(&plist).expect("kept"), target),
            }
            if kind == "link" {
                assert_eq!(fs::read_to_string(&target).expect("kept"), ours);
            }
            let status = rig.status();
            let line = state_line(&status);
            assert!(
                line.contains("login-start: foreign file"),
                "{kind}: {status}"
            );
            assert!(line.contains(PLIST), "{kind}: {status}");
        }
    }

    #[test]
    fn a_directory_that_others_can_write_is_refused() {
        let rig = Install::new("shared-dir");
        let dir = rig.home.join("Library/LaunchAgents");
        fs::create_dir_all(&dir).expect("LaunchAgents");
        let open = || {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).expect("open to all");
        };
        let refused = |word: &str| {
            let output = rig.login_start(word);
            refuses(&output);
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("Library/LaunchAgents"),
                "{word}: {}",
                words(&output)
            );
        };
        open();
        refused("on");
        assert_eq!(paths(&dir), BTreeSet::new());

        let ours = format!("<?xml version=\"1.0\"?>\n{MARKER}\n");
        rig.plant(&ours);
        for word in ["on", "off"] {
            refused(word);
            assert_eq!(fs::read_to_string(rig.plist()).expect("kept"), ours);
        }
    }

    #[test]
    fn status_tells_the_state_the_last_result_and_the_limit_and_writes_nothing() {
        let rig = Install::new("status");
        let config = CONFIG.replace("orchestrator = idle\n", "");
        fs::write(rig.state().join("config"), config).expect("no orchestrator");
        let status = rig.status();
        assert!(state_line(&status).contains("login-start: off"), "{status}");

        succeeds(&rig.login_start("on"));
        succeeds(&rig.login());
        let last = fs::read_to_string(rig.state().join(RESULT)).expect("the last result");
        let before = paths(&rig.home);
        let status = rig.status();
        assert!(state_line(&status).contains("login-start: on"), "{status}");
        assert!(status.contains(last.trim_end()), "{status}");
        assert!(status.contains(HONEST), "{status}");
        assert_eq!(paths(&rig.home), before);

        let core = fs::read_link(rig.link()).expect("the installed core");
        for other in [Some("/bin/sleep"), None] {
            fs::remove_file(rig.link()).expect("take the command link away");
            if let Some(other) = other {
                symlink(other, rig.link()).expect("a link to another program");
            }
            let output = finish(&mut rig.command(&core, &["login-start", "status"]));
            let status = String::from_utf8_lossy(&output.stdout).into_owned();
            assert!(
                state_line(&status).contains("login-start: broken link"),
                "{other:?}: {status}"
            );
        }
    }

    #[test]
    fn doctor_tells_on_off_or_refused_and_the_limit() {
        let rig = Install::new("doctor");
        let report = rig.doctor();
        assert_eq!(doctor_state(&report), "off", "{report}");
        succeeds(&rig.login_start("on"));
        let report = rig.doctor();
        assert_eq!(doctor_state(&report), "on", "{report}");
        assert!(report.contains(HONEST), "{report}");
        rig.plant(FOREIGN);
        let report = rig.doctor();
        assert_eq!(doctor_state(&report), "refused", "{report}");
    }

    /// The written job itself, run with nothing but its own arguments, working
    /// directory and environment. Two additions keep it private: `TMUX_TMPDIR`
    /// for the server and `SHELL` for the panes. The job asks launchd to leave
    /// its process group alone (L8b). The sessions do not depend on that: this
    /// test ends the group, and they stay (L8).
    #[test]
    fn the_written_job_restores_the_session_which_outlives_the_job_and_off() {
        let rig = Install::new("job");
        rig.launch("saved");
        rig.crash(&["saved"]);
        let deps = rig.tools("deps", &[("tmux", &found("tmux"))]);
        let gits = rig.tools("gits", &[("git", &found("git"))]);
        let mut command = rig.command(&rig.link(), &["login-start", "on"]);
        let path = format!("{}:{}:/usr/bin:/bin", deps.display(), gits.display());
        command.env("PATH", path);
        succeeds(&finish(&mut command));
        // Proven private BEFORE anything runs it.
        let job = rig.private_job(&[&deps, &gits]);

        // The control: the kill below ends a group, and the search sees one.
        let mut sleeper = helper(Path::new("/bin/sleep"));
        sleeper.arg("600").process_group(0);
        let sleeper = sleeper.spawn().expect("a disposable process");
        let group = sleeper.id();
        assert!(has_members(&rig, group), "the search sees a live group");
        kill_group(&rig, group);
        let ended = bounded(sleeper, Duration::from_secs(10)).expect("the kill works");
        assert_eq!(ended.status.code(), None, "ended by a signal");
        assert!(!has_members(&rig, group), "the search sees an empty group");

        let mut command = helper(&rig.link());
        command.env_clear();
        for name in ["HOME", "PATH"] {
            command.env(name, value(&job, name));
        }
        command
            .env("TMUX_TMPDIR", rig.scratch.path())
            .env("SHELL", "/bin/sh")
            .arg("_login-start")
            .current_dir(&rig.home)
            .process_group(0);
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the job starts");
        let group = child.id();
        succeeds(&bounded(child, LIMIT).expect("the job ends by itself"));
        kill_group(&rig, group);
        super::super::relay_chat_spec::wait_for("the job's group is empty", || {
            !has_members(&rig, group)
        });
        assert_eq!(rig.result(), (2, 0));
        let (saved, orch) = (rig.identity("saved"), rig.identity(ORCH));

        succeeds(&rig.login_start("off"));
        assert_eq!(rig.identity("saved"), saved, "off touches no session");
        assert_eq!(rig.identity(ORCH), orch);
    }
}
