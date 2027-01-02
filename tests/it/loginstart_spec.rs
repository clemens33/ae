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

    /// The last result of a pass that has nobody to name, proven to be the one
    /// line of ruling L7a: `(started, failed)`.
    fn result(&self) -> (usize, usize) {
        let (counts, lines) = self.report();
        assert_eq!(lines, Vec::<String>::new(), "exactly one line");
        counts
    }

    /// The last result: `(started, failed)` from its first line, which always
    /// has the form of ruling L7a, and the lines after it, each of which names
    /// an agent or a session that does not run (ruling R1 of loginreport).
    fn report(&self) -> ((usize, usize), Vec<String>) {
        let text = fs::read_to_string(self.state().join(RESULT)).expect("the last result");
        let whole = text.strip_suffix('\n').expect("whole lines");
        let mut lines = whole.split('\n');
        let line = lines.next().expect("the first line");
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
        let counts = (number(started, "started="), number(failed, "failed="));
        (counts, lines.map(str::to_owned).collect())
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

/// Each fixture here copies the whole ae into its scratch, and the server of an
/// installed ae refuses `kill-server`. A fixture that ends must still take both
/// away, or the copies of one run fill a small scratch file system.
#[test]
fn a_fixture_that_ends_leaves_no_server_and_no_copy_of_ae() {
    use super::parity::capture::raw::process_identity;

    let rig = Install::new("teardown");
    rig.launch_orchestrator();
    let (ended, _, refusal) = rig.tmux(&["kill-server"]);
    assert!(!ended, "the fixture: the server refuses: {refusal}");
    let (ok, pid, err) = rig.tmux(&["display-message", "-p", "#{pid}"]);
    assert!(ok, "the server still answers: {err}");
    let pid = pid.trim().parse::<u32>().expect("the server's pid");
    let probe = OwnedScratch::root("login", "probe");
    let started = process_identity(pid, probe.path());
    assert!(started.is_some(), "it runs");
    let root = rig.scratch.path().to_path_buf();

    drop(rig);
    assert!(!root.exists(), "the copy of ae is gone");
    super::relay_chat_spec::wait_for("the server is gone", || {
        // A pid can have a new owner already.
        process_identity(pid, probe.path()) != started
    });
}

// ---- the runner -----------------------------------------------------------

#[test]
fn a_login_starts_the_crashed_session_and_the_orchestrator_and_a_second_one_changes_nothing() {
    let rig = Install::new("both");
    rig.launch("saved");
    rig.launch_orchestrator();
    let (saved, orch) = (rig.identity("saved"), rig.identity(ORCH));
    rig.crash(&["saved", ORCH]);
    let dir = rig.session("saved");
    let own = (Timestamp::now().epoch() - 600).to_string();
    ae::meta::rewrite(&dir, "started", Some(&own)).expect("session launch");
    let spawn = Timestamp::now().epoch();
    fs::write(dir.join(".launch-attempt"), format!("{spawn}\n")).expect("late spawn");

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

    refuses(&rig.login());
    let (counts, lines) = rig.report();
    assert_eq!(counts, (2, 1));
    let [line] = lines.as_slice() else {
        panic!("one line for the session: {lines:?}");
    };
    // Its refusal names the folder that is gone. The command starts the session
    // when the folder is back.
    let gone = folder.display().to_string();
    for part in ["ae absent", "cannot use its recorded folder", &gone] {
        assert!(line.contains(part), "{part:?} in {line:?}");
    }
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

    refuses(&rig.login());
    assert!(rig.runs("saved") && rig.runs(ORCH) && !rig.runs("broken"));
    let (counts, lines) = rig.report();
    assert_eq!(counts, (2, 1));
    let [line] = lines.as_slice() else {
        panic!("one line for the session: {lines:?}");
    };
    // Its refusal names the profile, and the command starts it again.
    for part in ["ae broken", "unavailable"] {
        assert!(line.contains(part), "{part:?} in {line:?}");
    }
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
    refuses(&rig.login());
    assert!(rig.runs("saved") && rig.runs(ORCH) && !rig.runs("unread"));
    let (counts, lines) = rig.report();
    assert_eq!(counts, (2, 1), "a damaged stop record");
    assert!(
        matches!(lines.as_slice(), [line] if line.contains("unread")),
        "the session is named: {lines:?}"
    );

    let rig = Install::new("unproven");
    rig.launch("saved");
    rig.crash(&["saved"]);
    // Without its socket, and with activity after the boot of this host,
    // nothing proves that the server is gone.
    fs::remove_file(&rig.socket).expect("the stale socket goes");
    refuses(&rig.login());
    assert!(rig.runs(ORCH) && !rig.runs("saved"));
    let (counts, lines) = rig.report();
    assert_eq!(counts, (1, 1), "an unproven server");
    assert!(
        matches!(lines.as_slice(), [line] if line.contains("saved")),
        "the session is named: {lines:?}"
    );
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
    fn keptline158_doctor_names_the_limit_of_the_installed_login_item_for_another_root() {
        let rig = Install::new("otherroot");
        succeeds(&rig.login_start("on"));
        let report = |root: &Path| {
            let mut command = rig.command(&rig.link(), &["doctor"]);
            command.env("AE_HOME", root);
            words(&finish(&mut command))
        };
        let default = report(&rig.state());
        assert!(state_line(&default).contains(HONEST), "{default}");
        let other = rig.home.join("private");
        fs::create_dir(&other).expect("another root");
        fs::write(other.join("config"), CONFIG).expect("private config");
        let private = report(&other);
        let row = state_line(&private);
        assert!(
            row.contains("covers only the default state root ~/.ae"),
            "{private}"
        );
        assert!(!row.contains("starts at your next login"), "{row}");
    }

    #[test]
    fn doctor_tells_on_off_or_refused_and_the_limit() {
        let rig = Install::new("doctor");
        let report = rig.doctor();
        assert_eq!(doctor_state(&report), "off", "{report}");
        // firstrun212, F7: nothing starts at the next login while it is off.
        assert!(!state_line(&report).contains("starts at"), "{report}");
        assert!(!report.contains(HONEST), "{report}");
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

// ---- the report of what does not run (slice loginreport) ----------------------

mod report {
    //! Acceptance of the login report: a login start names each agent that does not
    //! run, with the reason and the command that helps. Written before the
    //! implementation from the rulings R1 to R7 of the slice.
    //!
    //! The first line of `login-start.last` keeps its form. A further line stands
    //! only for an agent that does not run, or for a session that did not start.
    //! One chat row tells the same without the reasons, where the chat bridge
    //! forwards it.

    use std::cell::RefCell;

    use ae::events::Event;
    use ae::telegram::{Deliver, Echoes, Outbound, Row, Watch};

    use super::super::cli::mkfifo;
    use super::*;

    const SLEEP: &str = "/bin/sleep 600";
    /// What the dying tool prints: a harness's own words belong in no report.
    const TOOL_WORDS: &str = "TOOL-WORDS-NOT-FOR-A-REPORT";
    const STATUS: &str = "ae login-start status";
    /// The least time that a pass which started something waits before it reads.
    const FIRST_READ: Duration = Duration::from_secs(3);
    /// The most that a pass waits for an agent that is not ready.
    const DEADLINE: Duration = Duration::from_secs(10);
    /// What a loaded host may add to the end of the last launch.
    const HOST: Duration = Duration::from_secs(8);
    /// Words that label a seat or introduce a command, and explain nothing.
    const LEAD_IN: [&str; 17] = [
        "session", "agent", "seat", "run", "start", "relaunch", "restart", "with", "use", "it",
        "by", "hand", "to", "then", "try", "again", "command",
    ];

    /// The profiles behind the lead, the workers and the orchestrator.
    struct Tools<'a> {
        boss: &'a str,
        crew: &'a str,
        orch: &'a str,
    }

    const HEALTHY: Tools<'static> = Tools {
        boss: SLEEP,
        crew: SLEEP,
        orch: SLEEP,
    };

    /// A pane of a live session: its seat slot (empty when it is no seat), its id
    /// and the command in its foreground.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Pane {
        slot: String,
        id: String,
        command: String,
    }

    impl Install {
        /// An installed ae whose sessions have a lead and `workers`.
        fn crewed(tag: &str, workers: &str) -> Self {
            let rig = Self::new(tag);
            rig.configure(workers, &HEALTHY);
            rig
        }

        fn configure(&self, workers: &str, tools: &Tools<'_>) {
            let workers = if workers.is_empty() {
                String::new()
            } else {
                format!("workers = {workers}\n")
            };
            let Tools { boss, crew, orch } = tools;
            let text = format!(
                "[profiles]\nboss = {boss}\ncrew = {crew}\nchief = {orch}\n\
             [roster]\nlead = boss\nscout = crew\nguard = crew\norchestrator = chief\n\
             [workspace]\nmain = lead\n{workers}layout = vertical\nchat = off\nwatchdog = false\n\
             quota = off\nauto_upgrade = off\n"
            );
            fs::write(self.state().join("config"), text).expect("the config");
        }

        /// Launch `name` and see each of its `seats` run its tool.
        fn launch_all(&self, name: &str, seats: usize) {
            self.launch(name);
            self.all_run(name, seats);
        }

        fn all_run(&self, name: &str, seats: usize) {
            until(&format!("{name} runs {seats} tools"), || {
                let running = self
                    .panes(name)
                    .iter()
                    .filter(|pane| !pane.slot.is_empty() && pane.command == "sleep")
                    .count();
                running == seats
            });
        }

        fn panes(&self, name: &str) -> Vec<Pane> {
            let (ok, rows, _) = self.tmux(&[
                "list-panes",
                "-s",
                "-t",
                &format!("={name}"),
                "-F",
                "#{@ae_slot}|#{pane_id}|#{pane_current_command}",
            ]);
            if !ok {
                return Vec::new();
            }
            rows.lines()
                .map(|row| {
                    let cells = row.split('|').collect::<Vec<_>>();
                    let [slot, id, command] = cells.as_slice() else {
                        panic!("three cells: {row}");
                    };
                    Pane {
                        slot: (*slot).to_owned(),
                        id: (*id).to_owned(),
                        command: (*command).to_owned(),
                    }
                })
                .collect()
        }

        /// The slot that the record of `session` gives `agent`.
        fn slot(&self, session: &str, agent: &str) -> String {
            let meta = fs::read_to_string(self.session(session).join("meta")).expect("the record");
            meta.lines()
                .find_map(|row| {
                    let (key, name) = row.split_once('=')?;
                    (name == agent).then(|| key.strip_prefix("seat."))?
                })
                .unwrap_or_else(|| panic!("{agent} has a seat: {meta}"))
                .to_owned()
        }

        fn seat(&self, session: &str, agent: &str) -> Pane {
            let slot = self.slot(session, agent);
            self.panes(session)
                .into_iter()
                .find(|pane| pane.slot == slot)
                .unwrap_or_else(|| panic!("{session} has a pane for {agent}"))
        }

        /// The last line that ae itself wrote in the pane of `agent`, without the
        /// notice of an ordinary resume: the words that the report must quote.
        fn refusal(&self, session: &str, agent: &str) -> String {
            let pane = self.seat(session, agent).id;
            let (ok, text, err) = self.tmux(&["capture-pane", "-p", "-J", "-S", "-", "-t", &pane]);
            assert!(ok, "the pane is readable: {err}");
            text.lines()
                .map(str::trim_end)
                .rfind(|line| line.starts_with("ae: ") && *line != ae::run::RESUMING)
                .unwrap_or_else(|| panic!("ae refused in the pane: {text}"))
                .to_owned()
        }

        /// The chat rows that a login wrote into the journal of `session`.
        fn told(&self, session: &str) -> Vec<String> {
            let journal = self.session(session).join("events.jsonl");
            let text = match fs::read_to_string(&journal) {
                Ok(text) => text,
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(why) => panic!("the journal of {session}: {why}"),
            };
            text.lines()
                .map(|line| Event::parse_line(line).expect("a journal row"))
                .filter(|event| event.actor == "ae:login-start" && event.action == "chat")
                .map(|event| event.summary.expect("the words of the row"))
                .collect()
        }

        /// A tool that starts, prints, lives one second and dies.
        fn dying_tool(&self) -> String {
            self.program(
                "flash",
                &format!(
                    "case \"$*\" in *--version*) exit 0 ;; esac\n\
                     echo started >> \"$HOME/starts\"\necho {TOOL_WORDS}\nsleep 1\nexit 3\n"
                ),
            )
        }

        /// Replace `old` in the config.
        fn amend(&self, old: &str, new: &str) {
            let config = self.state().join("config");
            let text = fs::read_to_string(&config).expect("the config");
            assert!(text.contains(old), "{old:?} in {text}");
            fs::write(&config, text.replace(old, new)).expect("the changed config");
        }

        /// Make the saved record of `session` name a profile that is not there.
        fn break_record(&self, session: &str) {
            let meta = self.session(session).join("meta");
            let text = fs::read_to_string(&meta).expect("the saved record");
            let damaged = text.replace("profile.main=boss\n", "profile.main=unavailable\n");
            assert_ne!(damaged, text, "the fixture names a missing profile");
            fs::write(&meta, damaged).expect("a session that cannot start");
        }

        fn program(&self, name: &str, body: &str) -> String {
            let tool = self.home.join(name);
            fs::write(&tool, format!("#!/bin/sh\n{body}")).expect("the tool");
            fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).expect("its mode");
            tool.display().to_string()
        }

        /// A tool with the name of a harness that ae knows. With the file `ask` in
        /// HOME it draws that frame first.
        fn harness(&self) -> String {
            self.program(
                "claude",
                "if [ -e \"$HOME/ask\" ]; then printf '\\033[H\\033[2J'; cat \"$HOME/ask\"; fi\n\
                 exec /bin/sleep 600\n",
            )
        }

        /// A script that runs the real tool of the same name as its child and
        /// waits. The shell keeps the foreground, and only the process tree shows
        /// the tool.
        fn wrapped_tool(&self) -> String {
            let real = self.home.join("real");
            fs::create_dir_all(&real).expect("the directory of the real tool");
            symlink("/bin/bash", real.join("runner")).expect("the real tool");
            self.program(
                "runner",
                "\"$HOME/real/runner\" -c 'echo started >> \"$HOME/starts\"; sleep 600; exit 0'\nexit 0\n",
            )
        }

        /// How often the dying or the wrapped tool was started.
        fn starts(&self) -> usize {
            fs::read_to_string(self.home.join("starts")).map_or(0, |text| text.lines().count())
        }

        /// Hold the shell of each new pane in the project directory in its login
        /// profile, before it reads a command, until somebody writes to the gate.
        /// The shell itself waits, so tmux shows a shell and no tool. A window that
        /// changes its size interrupts the open of the gate, and the shell of macOS
        /// gives up then, so the profile opens it again until it has read the word.
        fn hold_project_shells(&self) -> PathBuf {
            let gate = self.home.join("gate");
            mkfifo(&gate);
            let profile = self.home.join(".profile");
            let mut text = fs::read_to_string(&profile).expect("the pane profile");
            text.push_str(
                "case \"$PWD\" in */secret-project)\n\
             while [ -p \"$HOME/gate\" ] && ! read -r opened < \"$HOME/gate\"; do :; done ;;\n\
             esac\n",
            );
            fs::write(&profile, text).expect("a slow profile");
            gate
        }

        /// The one chat row that a pass wrote into the journal of `session`. It
        /// names the status command, and each of `seats` once with its command.
        fn one_row(&self, session: &str, seats: &[(&str, &str)]) -> String {
            let told = self.told(session);
            let [row] = told.as_slice() else {
                panic!("one chat row for one pass: {told:?}");
            };
            assert!(row.contains(STATUS), "{row:?}");
            for (name, agent) in seats {
                assert_eq!(listed(row, name, agent), 1, "{name}/{agent} in {row:?}");
            }
            row.clone()
        }

        /// Run the login, and `act` once the tool of the orchestrator runs. Its
        /// launch is the last one, so the time from there to the end of the login
        /// is the wait of the report and the end of that launch.
        fn login_beside<T>(&self, act: impl FnOnce() -> T) -> (Output, T, Duration) {
            let mut command = self.command(&self.link(), &["_login-start"]);
            let child = command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the login starts");
            self.all_run(ORCH, 1);
            let launched = Instant::now();
            let done = act();
            let output = bounded(child, LIMIT).expect("the login ends by itself");
            (output, done, launched.elapsed())
        }
    }

    /// `pass` takes less than `limit`. A loaded host slows one run and a wait in
    /// the product slows each one, so one run of three is enough.
    fn in_time(limit: Duration, mut pass: impl FnMut() -> Duration) {
        let mut slow = Vec::new();
        while slow.len() < 3 {
            let took = pass();
            if took < limit {
                return;
            }
            slow.push(took);
        }
        panic!("each run took {limit:?} or more: {slow:?}");
    }

    /// A wait with the budget of a pane start, long enough for a loaded host.
    fn until(why: &str, met: impl Fn() -> bool) {
        let end = Instant::now() + PANE_WAIT;
        while !met() {
            assert!(Instant::now() < end, "never reached: {why}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Let the held shells go on. The handle stays open until they have read.
    fn open_gate(gate: &Path) -> fs::File {
        // Open for both directions, so that the open itself never blocks.
        let mut writer = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(gate)
            .expect("the gate");
        std::io::Write::write_all(&mut writer, b"go\n").expect("the gate opens");
        writer
    }

    fn is_shell(command: &str) -> bool {
        matches!(command, "sh" | "bash" | "dash")
    }

    fn relaunch(session: &str, agent: &str) -> String {
        format!("ae @{session} relaunch {agent}")
    }

    /// The one line of the report that carries `command`.
    fn line_with<'a>(lines: &'a [String], command: &str) -> &'a str {
        let found = lines
            .iter()
            .filter(|line| line.contains(command))
            .collect::<Vec<_>>();
        assert_eq!(found.len(), 1, "one line with {command:?}: {lines:?}");
        found[0]
    }

    /// `line` quotes `words`. The report may cap a long refusal, so only its
    /// beginning counts.
    fn quotes(line: &str, words: &str) {
        let start = words.chars().take(200).collect::<String>();
        assert!(line.contains(&start), "{line:?} quotes {start:?}");
    }

    /// The words of `text`, without punctuation.
    fn plain_words(text: &str) -> impl Iterator<Item = &str> {
        text.split(|ch: char| !ch.is_alphabetic())
            .filter(|word| word.chars().count() > 1)
    }

    /// `line` says why the agent does not run. The wording is free, but the seat,
    /// its command and the words that introduce a command are no reason.
    fn explains(line: &str, session: &str, agent: &str) {
        let rest = line.replace(&relaunch(session, agent), " ");
        let reason = plain_words(&rest)
            .filter(|word| *word != session && *word != agent)
            .filter(|word| !LEAD_IN.contains(&word.to_lowercase().as_str()))
            .count();
        assert!(reason >= 2, "a reason, not only the seat: {line:?}");
    }

    /// How often `row` lists the seat. Its label and its command go together.
    fn listed(row: &str, session: &str, agent: &str) -> usize {
        let labels = row.matches(&format!("{session}/{agent}")).count();
        let commands = row.matches(&relaunch(session, agent)).count();
        assert_eq!(labels, commands, "{session}/{agent} in {row:?}");
        labels
    }

    /// `text` holds no three words in a row of `refusal`, also when the paths are
    /// taken out: the reason stays in the private file.
    fn keeps_private(text: &str, refusal: &str) {
        let text = plain_words(text).collect::<Vec<_>>().join(" ");
        for part in refusal
            .split_whitespace()
            .collect::<Vec<_>>()
            .split(|word| word.contains('/'))
        {
            let part = part.join(" ");
            for three in plain_words(&part).collect::<Vec<_>>().windows(3) {
                let three = three.join(" ");
                assert!(!text.contains(&three), "{three:?} in {text:?}");
            }
        }
    }

    /// A chat bridge that accepts every row.
    #[derive(Default)]
    struct Phone(RefCell<Vec<String>>);

    impl Deliver for Phone {
        type Failure = ();

        fn deliver(&self, row: &Row<'_>) -> Result<(), ()> {
            self.0.borrow_mut().push(row.text.to_owned());
            Ok(())
        }
    }

    // ---- an agent that does not run ----------------------------------------------

    /// One refused agent of several: its line quotes the refusal, the chat of the
    /// orchestrator tells it once, and the bridge forwards that row.
    #[test]
    fn a_refused_agent_is_named_with_its_refusal_and_command_and_told_once() {
        let rig = Install::crewed("refused", "scout");
        rig.launch_all("saved", 2);
        rig.launch_orchestrator();
        rig.crash(&["saved", ORCH]);
        // Longer than any strict resume record: the seat refuses to start.
        let record =
            ae::run::must_resume_marker(&rig.session("saved"), &rig.slot("saved", "scout"));
        fs::write(&record, "x".repeat(600)).expect("an unusable strict resume record");

        refuses(&rig.login());
        assert!(is_shell(&rig.seat("saved", "scout").command), "it refused");
        let (counts, lines) = rig.report();
        assert_eq!(counts, (2, 0), "both sessions started");
        assert_eq!(
            lines.len(),
            1,
            "the lead and the orchestrator run: {lines:?}"
        );
        let command = relaunch("saved", "scout");
        let refusal = rig.refusal("saved", "scout");
        quotes(line_with(&lines, &command), &refusal);

        let row = rig.one_row(ORCH, &[("saved", "scout")]);
        keeps_private(&row, &refusal);
        for private in [
            rig.home.to_str().expect("a path"),
            "must_resume",
            "saved/lead",
        ] {
            assert!(!row.contains(private), "{private:?} in {row:?}");
        }
        assert_eq!(rig.told("saved"), Vec::<String>::new());

        let watch = Watch {
            pair: vec![ORCH.to_owned()],
            since: Timestamp::now().epoch() - 600,
            echoes: Echoes::default(),
        };
        let phone = Phone::default();
        let pass = Outbound::watching(&rig.session(ORCH), ORCH, watch).pump_with(&phone);
        assert!(pass.failure.is_none(), "the bridge reads the journal");
        let sent = phone.0.into_inner();
        let rows = sent.iter().filter(|text| text.contains(&command)).count();
        assert_eq!(rows, 1, "the phone gets the row: {sent:?}");
        keeps_private(&sent.join("\n"), &refusal);

        // The next pass starts nothing, so it names and tells nothing.
        succeeds(&rig.login());
        assert_eq!(rig.result(), (0, 0));
        assert_eq!(rig.told(ORCH), [row]);
    }

    #[test]
    fn a_missing_program_is_named_with_the_last_words_of_ae() {
        let rig = Install::crewed("missing", "");
        rig.launch_all("saved", 1);
        rig.crash(&["saved"]);
        let gone = rig.home.join("gone-tool").display().to_string();
        rig.configure(
            "",
            &Tools {
                boss: &gone,
                ..HEALTHY
            },
        );

        refuses(&rig.login());
        let (counts, lines) = rig.report();
        assert_eq!(counts, (2, 0));
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = line_with(&lines, &relaunch("saved", "lead"));
        let words = rig.refusal("saved", "lead");
        assert!(words.contains(&gone), "the fixture: {words}");
        quotes(line, &words);
        let row = rig.one_row(ORCH, &[("saved", "lead")]);
        keeps_private(&row, "No such file or directory");
        assert!(!row.contains("gone-tool"), "{row:?}");
    }

    /// The tool did start, so only a later look at the pane shows that it died.
    /// Its own words stay in the pane, and nothing starts it again.
    #[test]
    fn a_tool_that_dies_after_one_second_is_named_without_its_own_words() {
        let rig = Install::crewed("dies", "scout");
        rig.launch_all("saved", 2);
        rig.launch_orchestrator();
        rig.crash(&["saved", ORCH]);
        let flash = rig.dying_tool();
        rig.configure(
            "scout",
            &Tools {
                crew: &flash,
                ..HEALTHY
            },
        );

        refuses(&rig.login());
        let (counts, lines) = rig.report();
        assert_eq!(counts, (2, 0));
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = line_with(&lines, &relaunch("saved", "scout"));
        for wrong in [TOOL_WORDS, ae::run::RESUMING] {
            assert!(!line.contains(wrong), "{wrong:?} is no reason: {line:?}");
        }
        explains(line, "saved", "scout");
        let row = rig.one_row(ORCH, &[("saved", "scout")]);
        assert!(!row.contains(TOOL_WORDS), "{row:?}");
        assert_eq!(rig.starts(), 1, "started once");
    }

    #[test]
    fn six_missing_agents_have_six_lines_and_one_row_that_lists_five() {
        let rig = Install::crewed("six", "scout,guard");
        for name in ["alpha", "beta"] {
            rig.launch_all(name, 3);
        }
        rig.launch_orchestrator();
        rig.crash(&["alpha", "beta", ORCH]);
        let flash = rig.dying_tool();
        let tools = Tools {
            boss: &flash,
            crew: &flash,
            ..HEALTHY
        };
        rig.configure("scout,guard", &tools);

        refuses(&rig.login());
        let (counts, lines) = rig.report();
        assert_eq!(counts, (3, 0));
        assert_eq!(lines.len(), 6, "{lines:?}");
        let row = rig.one_row(ORCH, &[]);
        let mut entries = Vec::new();
        for name in ["alpha", "beta"] {
            for agent in ["lead", "scout", "guard"] {
                explains(line_with(&lines, &relaunch(name, agent)), name, agent);
                entries.push(listed(&row, name, agent));
            }
        }
        entries.sort_unstable();
        assert_eq!(entries, [0, 1, 1, 1, 1, 1], "five, each once: {row:?}");
        assert!(row.contains("and 1 more"), "{row:?}");
        assert_eq!(rig.starts(), 6, "each started once");
    }

    // ---- where the row goes --------------------------------------------------------

    #[test]
    fn a_missing_orchestrator_is_told_in_its_own_session() {
        let rig = Install::crewed("orch", "");
        let gone = rig.home.join("gone-tool").display().to_string();
        rig.configure(
            "",
            &Tools {
                orch: &gone,
                ..HEALTHY
            },
        );

        refuses(&rig.login());
        let (counts, lines) = rig.report();
        assert_eq!(counts, (1, 0), "its session is there");
        assert_eq!(lines.len(), 1, "{lines:?}");
        let command = relaunch(ORCH, ORCH);
        quotes(line_with(&lines, &command), &rig.refusal(ORCH, ORCH));
        rig.one_row(ORCH, &[(ORCH, ORCH)]);
    }

    #[test]
    fn without_an_orchestrator_the_first_affected_session_has_the_one_row() {
        let rig = Install::crewed("no-orch", "");
        let gone = rig.home.join("gone-tool").display().to_string();
        for name in ["alpha", "beta"] {
            rig.launch_all(name, 1);
        }
        rig.crash(&["alpha", "beta"]);
        rig.configure(
            "",
            &Tools {
                boss: &gone,
                ..HEALTHY
            },
        );
        rig.amend("orchestrator = chief\n", "");

        refuses(&rig.login());
        assert_eq!(rig.report().0, (2, 0));
        rig.one_row("alpha", &[("alpha", "lead"), ("beta", "lead")]);
        assert_eq!(rig.told("beta"), Vec::<String>::new());
    }

    /// The bridge reads running sessions only, so a row in a stopped orchestrator
    /// session would be seen nowhere.
    #[test]
    fn a_stopped_orchestrator_leaves_the_row_to_the_affected_session() {
        let rig = Install::crewed("orch-down", "");
        rig.launch_all("saved", 1);
        rig.launch_orchestrator();
        rig.stop(ORCH);
        rig.crash(&["saved"]);
        let gone = rig.home.join("gone-tool").display().to_string();
        rig.configure(
            "",
            &Tools {
                boss: &gone,
                ..HEALTHY
            },
        );

        refuses(&rig.login());
        assert!(!rig.runs(ORCH), "the owner's stop holds");
        assert_eq!(rig.report().0, (1, 0));
        rig.one_row("saved", &[("saved", "lead")]);
        assert_eq!(rig.told(ORCH), Vec::<String>::new());
    }

    /// A session that did not start is seen nowhere either, so the row goes to the
    /// first affected session that runs.
    #[test]
    fn the_row_skips_an_affected_session_that_does_not_run() {
        let rig = Install::crewed("skips", "");
        for name in ["alpha", "beta"] {
            rig.launch_all(name, 1);
        }
        rig.crash(&["alpha", "beta"]);
        rig.break_record("alpha");
        let gone = rig.home.join("gone-tool").display().to_string();
        rig.configure(
            "",
            &Tools {
                boss: &gone,
                ..HEALTHY
            },
        );
        rig.amend("orchestrator = chief\n", "");

        refuses(&rig.login());
        assert!(!rig.runs("alpha") && rig.runs("beta"));
        let (counts, lines) = rig.report();
        assert_eq!(counts, (1, 1));
        assert_eq!(lines.len(), 2, "{lines:?}");
        let row = rig.one_row("beta", &[("beta", "lead")]);
        assert_eq!(row.matches("ae alpha").count(), 1, "{row:?}");
        assert_eq!(rig.told("alpha"), Vec::<String>::new());
    }

    #[test]
    fn without_a_running_session_only_the_private_report_names_the_failure() {
        let rig = Install::crewed("no-row", "");
        rig.launch_all("alpha", 1);
        rig.crash(&["alpha"]);
        rig.break_record("alpha");
        rig.amend("orchestrator = chief\n", "");

        refuses(&rig.login());
        assert!(!rig.runs("alpha"));
        let (counts, lines) = rig.report();
        assert_eq!(counts, (0, 1));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(line_with(&lines, "ae alpha").contains("unavailable"));
        assert_eq!(rig.told("alpha"), Vec::<String>::new());
    }

    // ---- a session that did not start ------------------------------------------------

    #[test]
    fn a_session_whose_working_copy_is_gone_is_named_with_its_refusal() {
        let rig = Install::crewed("copy", "");
        let mut command = rig.command(&rig.link(), &["copied", "--copy", "--no-attach"]);
        command
            .env("AE_NO_AUTOSTART", "1")
            .current_dir(&rig.project);
        succeeds(&finish(&mut command));
        rig.all_run("copied", 1);
        rig.launch_orchestrator();
        rig.crash(&["copied", ORCH]);
        fs::remove_dir_all(rig.state().join("worktrees/copied")).expect("the copy goes");

        refuses(&rig.login());
        assert!(!rig.runs("copied"));
        let (counts, lines) = rig.report();
        assert_eq!(counts, (1, 1));
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = line_with(&lines, "ae copied");
        assert!(line.contains("records its working copy at"), "{line:?}");
        let row = rig.one_row(ORCH, &[]);
        assert_eq!(row.matches("ae copied").count(), 1, "{row:?}");
        assert!(!row.contains("worktrees"), "no path: {row:?}");
        let refusal = "records its working copy at / but it is gone — restore that folder, then retry. ae end refuses too while it is gone";
        keeps_private(&row, refusal);
    }

    // ---- what is not proven ------------------------------------------------------------

    /// A tool that is itself a shell looks like a pane without a tool.
    #[test]
    fn an_agent_that_ae_cannot_prove_is_never_called_dead() {
        let rig = Install::crewed("unproven", "scout");
        rig.launch_all("saved", 2);
        rig.crash(&["saved"]);
        rig.configure(
            "scout",
            &Tools {
                crew: "/bin/sh",
                ..HEALTHY
            },
        );

        refuses(&rig.login());
        let (counts, lines) = rig.report();
        assert_eq!(counts, (2, 0));
        assert_eq!(lines.len(), 1, "{lines:?}");
        let line = line_with(&lines, &relaunch("saved", "scout"));
        assert!(line.contains("not proven"), "{line:?}");
        let row = rig.one_row(ORCH, &[("saved", "scout")]);
        for text in [line, row.as_str()] {
            assert!(!text.to_lowercase().contains("dead"), "{text:?}");
        }
    }

    /// A shell that never reads its command: the wait ends, and the agent is named.
    #[test]
    fn an_agent_whose_shell_never_gets_ready_is_named_after_a_bounded_wait() {
        let rig = Install::crewed("never", "");
        rig.launch_all("saved", 1);
        rig.launch_orchestrator();
        rig.hold_project_shells();
        in_time(DEADLINE + HOST, || {
            rig.crash(&["saved", ORCH]);
            let (output, (), waited) = rig.login_beside(|| ());
            refuses(&output);
            let (counts, lines) = rig.report();
            assert_eq!(counts, (2, 0));
            assert_eq!(lines.len(), 1, "{lines:?}");
            let line = line_with(&lines, &relaunch("saved", "lead"));
            explains(line, "saved", "lead");
            waited
        });
    }

    /// ae itself still holds the pane while the report looks, and refuses after
    /// that. Its process is no shell and no tool. On macOS tmux names it `ae-core`,
    /// the target of the command link, and only there can this cell catch a report
    /// that knows ae by the name of the link alone. Linux shows the link, `ae`.
    #[test]
    fn an_agent_whose_pane_still_runs_ae_and_then_refuses_is_named() {
        let rig = Install::crewed("late", "");
        rig.launch_all("saved", 1);
        rig.launch_orchestrator();
        rig.crash(&["saved", ORCH]);
        let gone = rig.home.join("gone-tool").display().to_string();
        rig.configure(
            "",
            &Tools {
                boss: &gone,
                ..HEALTHY
            },
        );
        let gate = rig.hold_project_shells();
        let ae_holds_the_pane = || {
            let command = rig.seat("saved", "lead").command;
            command == "ae-core" || (!cfg!(target_os = "macos") && command == "ae")
        };

        let (output, writer, _) = rig.login_beside(|| {
            // ae journals the start before it starts the tool, and waits at most
            // five seconds for this lock. So it holds the pane from before the
            // first look, three seconds after the last launch, until second seven.
            let begun = Instant::now();
            let journal = ae::store::open(&rig.session("saved")).events_path();
            let held = ae::store::lock(&ae::store::lock_path(&journal), FIRST_READ)
                .expect("the lock of the journal");
            std::thread::sleep(Duration::from_millis(2500).saturating_sub(begun.elapsed()));
            let writer = open_gate(&gate);
            until("ae itself holds the pane", ae_holds_the_pane);
            std::thread::sleep(Duration::from_secs(7).saturating_sub(begun.elapsed()));
            assert!(ae_holds_the_pane(), "still, over several looks");
            drop(held);
            writer
        });
        refuses(&output);
        let (counts, lines) = rig.report();
        assert_eq!(counts, (2, 0));
        assert_eq!(lines.len(), 1, "{lines:?}");
        let words = rig.refusal("saved", "lead");
        assert!(words.contains(&gone), "the fixture: {words}");
        quotes(line_with(&lines, &relaunch("saved", "lead")), &words);
        rig.one_row(ORCH, &[("saved", "lead")]);
        drop(writer);
    }

    // ---- an agent that waits for a person ------------------------------------------------

    /// `text` holds a command that attaches to exactly `session`.
    fn attaches(text: &str, session: &str) -> bool {
        let ends =
            |rest: &str| !rest.starts_with(|ch: char| ch.is_alphanumeric() || "-_\"'".contains(ch));
        let targets = ['"', '\''].map(|quote| format!("{quote}={session}{quote}"));
        let exact = |rest: &str| {
            targets
                .iter()
                .chain([&format!("={session}")])
                .any(|target| rest.strip_prefix(target.as_str()).is_some_and(ends))
        };
        text.contains(&format!("ae {session} --tmux"))
            || (text.contains("tmux ") && text.split("attach -t ").skip(1).any(exact))
    }

    /// `text` says that a person must act, and calls nothing failed.
    fn waits_for_a_person(text: &str) {
        let said = text.to_lowercase();
        assert!(
            said.contains("person") || said.contains("human"),
            "{text:?}"
        );
        assert!(!said.contains("fail"), "{text:?}");
    }

    /// One agent stands at the account consent dialog and another one is missing:
    /// the first waits for a person and did not fail, and the second is still found.
    #[test]
    fn a_session_at_the_consent_dialog_waits_for_a_person_and_its_other_agents_are_checked() {
        let rig = Install::crewed("consent", "scout");
        let tool = rig.harness();
        let configure = |crew: &str| {
            rig.configure(
                "scout",
                &Tools {
                    boss: &tool,
                    crew,
                    ..HEALTHY
                },
            );
            // The lead has a window of its own, as wide as the measured frame.
            rig.amend("layout = vertical\n", "layout = lead-solo\n");
            rig.amend("quota = off\n", "quota = off\nauto_trust = off\n");
        };
        configure(SLEEP);
        rig.launch_all("saved", 2);
        rig.launch_orchestrator();
        rig.crash(&["saved", ORCH]);
        let frame =
            include_str!("../fixtures/claude-copy-session/claude-2.1.354-account-team-80x24.txt");
        fs::write(rig.home.join("ask"), frame).expect("the measured dialog");
        let gone = rig.home.join("gone-tool").display().to_string();
        configure(&gone);

        refuses(&rig.login());
        let (counts, lines) = rig.report();
        assert_eq!(counts, (2, 0), "a session that waits did not fail");
        assert_eq!(lines.len(), 2, "{lines:?}");
        let missing = line_with(&lines, &relaunch("saved", "scout"));
        quotes(missing, &rig.refusal("saved", "scout"));
        let held = lines
            .iter()
            .find(|line| line.as_str() != missing)
            .expect("the line of the dialog");
        assert!(held.contains("saved"), "{held:?}");
        // The entry of the scout has its label and its command. Without them the
        // row must still tell the wait, and nothing in it may be called failed.
        let row = rig.one_row(ORCH, &[("saved", "scout")]);
        let rest = row
            .replace(&relaunch("saved", "scout"), "")
            .replace("saved/scout", "");
        for text in [held, &rest] {
            waits_for_a_person(text);
            assert!(attaches(text, "saved"), "{text:?}");
            assert!(!text.contains(&relaunch("saved", "lead")), "{text:?}");
            assert!(!text.contains("@example.com"), "no login: {text:?}");
        }
    }

    // ---- controls: nobody is named -------------------------------------------------------

    fn nobody_named(rig: &Install, output: &Output, started: usize, sessions: &[&str]) {
        succeeds(output);
        assert_eq!(rig.result(), (started, 0), "one line, nobody named");
        for name in sessions {
            assert_eq!(rig.told(name), Vec::<String>::new(), "{name}");
        }
    }

    #[test]
    fn a_good_start_keeps_its_one_line_and_tells_nothing() {
        let rig = Install::crewed("good", "scout");
        rig.launch_all("saved", 2);
        rig.launch_orchestrator();
        // It ends when all agents run, and not at the deadline.
        in_time(DEADLINE, || {
            rig.crash(&["saved", ORCH]);
            let (output, (), waited) = rig.login_beside(|| ());
            nobody_named(&rig, &output, 2, &["saved", ORCH]);
            rig.all_run("saved", 2);
            waited
        });
    }

    #[test]
    fn a_slow_but_good_start_is_not_named() {
        let rig = Install::crewed("slow", "");
        rig.launch_all("saved", 1);
        rig.crash(&["saved"]);
        let gate = rig.hold_project_shells();
        let (output, writer, waited) = rig.login_beside(|| {
            // Past the first look at the panes, well inside the ten seconds.
            std::thread::sleep(FIRST_READ * 2);
            assert!(is_shell(&rig.seat("saved", "lead").command), "still held");
            open_gate(&gate)
        });
        nobody_named(&rig, &output, 2, &["saved", ORCH]);
        assert!(waited < DEADLINE + HOST, "{waited:?}");
        rig.all_run("saved", 1);
        drop(writer);
    }

    /// The wrapper keeps the foreground, and its child proves the tool.
    #[test]
    fn an_agent_behind_a_shell_wrapper_is_not_named() {
        let rig = Install::crewed("wrapped", "scout");
        rig.launch_all("saved", 2);
        rig.launch_orchestrator();
        rig.crash(&["saved", ORCH]);
        let tool = rig.wrapped_tool();
        rig.configure(
            "scout",
            &Tools {
                crew: &tool,
                ..HEALTHY
            },
        );
        let output = rig.login();
        until("the wrapped tool runs", || rig.starts() == 1);
        assert!(is_shell(&rig.seat("saved", "scout").command), "the fixture");
        nobody_named(&rig, &output, 2, &["saved", ORCH]);
    }

    #[test]
    fn a_pane_of_the_user_at_a_shell_is_not_named() {
        let rig = Install::crewed("own-pane", "");
        rig.launch_all("saved", 1);
        rig.crash(&["saved"]);
        let (output, own, _) = rig.login_beside(|| {
            let (ok, id, err) = rig.tmux(&[
                "split-window",
                "-d",
                "-P",
                "-F",
                "#{pane_id}",
                "-t",
                "=saved:",
            ]);
            assert!(ok, "the user opens a pane: {err}");
            id.trim().to_owned()
        });
        nobody_named(&rig, &output, 2, &["saved", ORCH]);
        let panes = rig.panes("saved");
        let own = panes
            .iter()
            .find(|pane| pane.id == own)
            .expect("the pane of the user stays");
        assert!(own.slot.is_empty() && is_shell(&own.command), "{own:?}");
    }

    /// The user ended the tool of a running session before the pass. The pass did
    /// not start that session, so it neither names nor starts the tool.
    #[test]
    fn a_tool_that_the_user_ended_before_the_pass_is_not_named() {
        let rig = Install::crewed("ended", "");
        rig.launch_all("saved", 1);
        rig.crash(&["saved"]);
        rig.launch_all("open", 1);
        let pane = rig.seat("open", "lead").id;
        let (ok, _, err) = rig.tmux(&["send-keys", "-t", &pane, "C-c"]);
        assert!(ok, "the user ends the tool: {err}");
        until("the shell is back", || {
            is_shell(&rig.seat("open", "lead").command)
        });
        let output = rig.login();
        nobody_named(&rig, &output, 2, &["saved", "open", ORCH]);
        assert!(is_shell(&rig.seat("open", "lead").command), "left alone");
    }

    #[test]
    fn a_stopped_session_and_a_retired_agent_are_not_named() {
        let rig = Install::crewed("on-purpose", "");
        rig.launch_all("saved", 1);
        rig.launch_all("ended", 1);
        // Only a spawned agent can retire. Its tool reads no brief, so the spawn
        // itself reports an unconfirmed brief: the pane proves the agent.
        let words = ["@saved", "spawn", "scout", "--using", "crew"];
        let _ = finish(&mut rig.command(&rig.link(), &words));
        rig.all_run("saved", 2);
        assert_eq!(rig.slot("saved", "scout"), "spawned.0");
        let mut retire = rig.command(&rig.link(), &["@saved", "retire", "scout"]);
        succeeds(&finish(&mut retire));
        rig.all_run("saved", 1);
        rig.stop("ended");
        rig.crash(&["saved"]);
        let output = rig.login();
        nobody_named(&rig, &output, 2, &["saved", "ended", ORCH]);
        assert!(!rig.runs("ended"));
    }

    #[test]
    fn a_pass_that_starts_nothing_does_not_wait() {
        let rig = Install::crewed("no-wait", "");
        succeeds(&rig.login());
        in_time(FIRST_READ, || {
            let begun = Instant::now();
            succeeds(&rig.login());
            assert_eq!(rig.result(), (0, 0));
            begun.elapsed()
        });
    }

    // ---- the status command ----------------------------------------------------------------

    #[cfg(target_os = "macos")]
    mod status {
        use super::*;

        fn status(rig: &Install) -> String {
            let output = finish(&mut rig.command(&rig.link(), &["login-start", "status"]));
            succeeds(&output);
            String::from_utf8(output.stdout).expect("text")
        }

        #[test]
        fn status_prints_every_line_of_the_report() {
            let rig = Install::crewed("status", "scout,guard");
            rig.launch_all("saved", 3);
            rig.crash(&["saved"]);
            let gone = rig.home.join("gone-tool").display().to_string();
            rig.configure(
                "scout,guard",
                &Tools {
                    crew: &gone,
                    ..HEALTHY
                },
            );
            refuses(&rig.login());
            let file = fs::read_to_string(rig.state().join(RESULT)).expect("the report");
            assert_eq!(file.lines().count(), 3, "{file}");
            let shown = status(&rig);
            for line in file.lines() {
                assert!(shown.lines().any(|row| row == line), "{line:?} in {shown}");
            }
        }

        #[test]
        fn status_sends_no_control_byte_of_the_file_to_the_terminal() {
            let rig = Install::crewed("hostile", "");
            let text =
                "time=2026-12-27T00:00:00Z started=1 failed=0\nsaved/lead \x1b]0;x\x07\x1b[2J\n";
            fs::write(rig.state().join(RESULT), text).expect("a planted report");
            let shown = status(&rig);
            let raw = |ch: char| ch.is_control() && ch != '\n';
            assert!(!shown.contains(raw), "{shown:?}");
        }
    }
}
